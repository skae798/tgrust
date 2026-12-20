use anyhow::Result;
use grammers_client::tl::enums;

use super::{Telegram, TelegramMessage};
use crate::model::{Conversation, HISTORY_PAGE_SIZE, MAX_ALBUM_ITEMS, Message, ReadRequest};

impl Telegram {
    /// A small forward slice for the visible conversation only. Do not wait
    /// on author or reply enrichment when recovering a delayed socket event.
    pub async fn live_tail(
        &self,
        target: Conversation,
        after: i32,
    ) -> Result<Option<Vec<Message>>> {
        const LIMIT: usize = MAX_ALBUM_ITEMS + 2;
        let peer = self.peer(target.chat).await?;
        let raw = if let Some(topic) = target.topic {
            self.client
                .get_forum_history(
                    peer,
                    topic,
                    after.max(1),
                    -(LIMIT as i32) + i32::from(after == 0),
                    LIMIT as i32,
                )
                .await?
        } else {
            let mut iter = self
                .client
                .iter_messages(peer)
                .offset_id(after)
                .reverse(true)
                .limit(LIMIT);
            let mut page = Vec::new();
            while let Some(item) = iter.next().await? {
                page.push(item);
            }
            page
        };
        // A full slice may end mid-album. Leave large gaps to normal pagination.
        if raw.len() >= LIMIT {
            return Ok(None);
        }
        if raw.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let own = self.self_id().await?;
        let profile = self.profile.try_read().ok().and_then(|p| p.clone());
        let mut result = Vec::new();
        for item in raw {
            if item.id() <= after
                || item.peer_id() != peer.id
                || matches!(item.raw, enums::Message::Empty(_))
            {
                continue;
            }
            let mut message = self.message_view(&item, own, profile.as_deref());
            if let Some(topic) = target.topic {
                if message.topic.is_some_and(|id| id != topic) {
                    continue;
                }
                message.topic = Some(topic);
            }
            if message.ephemeral {
                return Ok(None);
            }
            result.push(message);
        }
        result.sort_unstable_by_key(|message| message.id);
        result.dedup_by_key(|message| message.id);
        Ok(Some(result))
    }

    pub fn publish_live_tail(
        &self,
        chat: i64,
        revision: crate::model::HistoryRevision,
        messages: Vec<Message>,
    ) {
        if self
            .history_changes
            .lock()
            .unwrap()
            .append_tail(chat, revision, messages)
        {
            self.changes.send_modify(|status| {
                status.events_revision = status.events_revision.wrapping_add(1)
            });
        }
    }

    pub fn tail_retry_delay(error: &anyhow::Error) -> std::time::Duration {
        let backoff = std::time::Duration::from_secs(15);
        error
            .downcast_ref::<super::InvocationError>()
            .map_or(backoff, |error| super::update_retry_delay(error, backoff))
    }

    /// Fetching history never acknowledges it. The UI supplies a visible range separately.
    pub async fn unread_history(
        &self,
        target: Conversation,
        boundary: i32,
    ) -> Result<(Vec<Message>, bool, bool)> {
        let (mut messages, older) = if boundary > 0 {
            if let Some(topic) = target.topic {
                self.forum_history(target.chat, topic, Some(boundary.saturating_add(1)), None)
                    .await?
            } else {
                self.history(target.chat, Some(boundary.saturating_add(1)))
                    .await?
            }
        } else {
            (Vec::new(), false)
        };
        let (newer, has_newer) = self.history_after(target, boundary).await?;
        messages.extend(newer);
        Ok((messages, older, has_newer))
    }

    /// Refresh the loaded unread window, without walking all the way to the latest
    /// message. Forward lookahead may extend the last page but never skips a gap.
    pub async fn refresh_history_window(
        &self,
        target: Conversation,
        after: i32,
        through: i32,
    ) -> Result<(Vec<Message>, bool)> {
        let mut result = Vec::new();
        let mut cursor = after;
        loop {
            let (page, more) = self.history_after(target, cursor).await?;
            let next = page.last().map(|message| message.id);
            result.extend(page);
            let Some(next) = next.filter(|next| *next > cursor) else {
                return Ok((result, false));
            };
            if !more || next >= through {
                return Ok((result, more));
            }
            cursor = next;
        }
    }

    pub async fn history_after(
        &self,
        target: Conversation,
        after: i32,
    ) -> Result<(Vec<Message>, bool)> {
        let peer = self.peer(target.chat).await?;
        let mut page = Vec::<TelegramMessage>::new();
        let has_newer;
        if let Some(topic) = target.topic {
            let limit = HISTORY_PAGE_SIZE + MAX_ALBUM_ITEMS + 1;
            // Negative add_offset selects the immediately newer slice, also for sparse IDs.
            // https://core.telegram.org/api/offsets
            let mut raw = self
                .client
                .get_forum_history(
                    peer,
                    topic,
                    after.max(1),
                    -(limit as i32) + i32::from(after == 0),
                    limit as i32,
                )
                .await?;
            let full = raw.len() >= limit;
            raw.retain(|message| {
                message.id() > after
                    && super::forum_topics::message_topic(&message.raw).is_none_or(|id| id == topic)
            });
            raw.sort_unstable_by_key(TelegramMessage::id);
            raw.dedup_by_key(|message| message.id());
            let mut end = HISTORY_PAGE_SIZE.min(raw.len());
            if end > 0
                && let Some(album) = raw[end - 1].grouped_id()
            {
                while end < raw.len() && raw[end].grouped_id() == Some(album) {
                    end += 1;
                }
            }
            has_newer = raw.len() > end || full;
            raw.truncate(end);
            page = raw;
        } else {
            let mut iter = self
                .client
                .iter_messages(peer)
                .offset_id(after)
                .reverse(true);
            let mut cursor = after;
            let mut more = false;
            while let Some(message) = iter.next().await? {
                if message.id() <= cursor || matches!(message.raw, enums::Message::Empty(_)) {
                    continue;
                }
                cursor = message.id();
                let album = message.grouped_id();
                if page.len() >= HISTORY_PAGE_SIZE
                    && (album.is_none()
                        || page.last().and_then(TelegramMessage::grouped_id) != album
                        || page.len() >= HISTORY_PAGE_SIZE + MAX_ALBUM_ITEMS - 1)
                {
                    more = true;
                    break;
                }
                page.push(message);
            }
            has_newer = more;
        }
        let own = self.self_id().await?;
        let profile = self.profile().await;
        self.resolve_chat_authors(peer, page.iter()).await;
        let mut messages: Vec<_> = page
            .iter()
            .map(|message| {
                let mut result = self.message_view(message, own, profile.as_deref());
                if let Some(topic) = target.topic {
                    result.topic = Some(topic);
                }
                result
            })
            .collect();
        self.load_reply_previews(peer, &mut messages, own, profile.as_deref())
            .await;
        Ok((messages, has_newer))
    }

    pub async fn mark_topic_read_through(
        &self,
        target: Conversation,
        max_id: i32,
        read: ReadRequest,
    ) -> Result<bool> {
        let Some(topic) = target.topic else {
            return self.mark_read_through(target.chat, max_id, read).await;
        };
        let result = self
            .read_state
            .run(target.chat, read.revision, async {
                if max_id > 0 {
                    anyhow::ensure!(
                        self.read_forum_topic(target.chat, topic, max_id).await?,
                        "Telegram не подтвердил чтение темы"
                    );
                }
                if read.clear_mark || self.read_state.may_be_marked(target.chat) {
                    self.mark_dialog_unread(target.chat, false).await?;
                    self.read_state.set_may_be_marked(target.chat, false);
                }
                Ok(())
            })
            .await?;
        Ok(result.is_some())
    }
}
