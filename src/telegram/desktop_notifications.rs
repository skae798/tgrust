use std::collections::HashMap;
use std::future::Future;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use grammers_client::peer::Peer;
use grammers_session::Session;

use super::{
    PeerId, PeerKind, PeerRef, Telegram, TelegramMessage, chat_kind, enums, is_muted, types,
};
use crate::model::{ChatKind, IncomingMessage};

pub(crate) struct PendingNotification {
    pub(super) message: IncomingMessage,
    channel: Option<ChannelHint>,
    reply_root: Option<i32>,
    addressed: bool,
}

#[derive(Clone, Copy)]
struct ChannelHint {
    member: Option<bool>,
    linked_group: bool,
    forum: bool,
}

impl ChannelHint {
    fn from_channel(channel: &types::Channel) -> Self {
        Self {
            // A minimal record does not carry reliable membership information.
            member: (!channel.min).then_some(!channel.left),
            linked_group: channel.megagroup && channel.has_link,
            forum: channel.megagroup && channel.forum && !channel.monoforum,
        }
    }
}

#[derive(Clone, Copy)]
struct ChannelAudience {
    member: bool,
    source: Option<i64>,
    forum: bool,
}

#[derive(Default)]
pub(crate) struct NotificationFilter {
    channels: HashMap<i64, (Instant, ChannelAudience)>,
    // The origin of an existing thread does not change. Mute settings are checked separately.
    origins: HashMap<(i64, i32), Option<i64>>,
}

pub(super) fn notification_for(
    _telegram: &Telegram,
    message: &TelegramMessage,
    started: SystemTime,
) -> Option<PendingNotification> {
    let enums::Message::Message(raw) = &message.raw else {
        return None;
    };
    let timestamp = UNIX_EPOCH + Duration::from_secs(u64::try_from(raw.date).ok()?);
    if raw.out
        || raw.silent
        || raw.ttl_period.is_some()
        || matches!(&raw.media, Some(enums::MessageMedia::Photo(photo)) if photo.ttl_seconds.is_some())
        || matches!(&raw.media, Some(enums::MessageMedia::Document(document)) if document.ttl_seconds.is_some())
        || timestamp.duration_since(UNIX_EPOCH).ok()?.as_secs()
            < started.duration_since(UNIX_EPOCH).ok()?.as_secs()
        || SystemTime::now()
            .duration_since(timestamp)
            .is_ok_and(|age| age > Duration::from_secs(60))
    {
        return None;
    }
    let peer = message.peer()?;
    let channel = match peer {
        Peer::User(user) if user.is_self() => return None,
        Peer::Group(group) => match &group.raw {
            enums::Chat::Channel(raw) => Some(ChannelHint::from_channel(raw)),
            enums::Chat::Chat(raw) if !raw.left && !raw.deactivated => None,
            _ => return None,
        },
        Peer::Channel(channel) => Some(ChannelHint::from_channel(&channel.raw)),
        _ => None,
    };
    let pending = candidate(
        raw,
        message.peer_id().bot_api_dialog_id()?,
        peer.name().unwrap_or("Telegram"),
        chat_kind(peer),
        channel,
    )?;
    #[cfg(windows)]
    let pending = {
        let mut pending = pending;
        let author = _telegram.message_author(message, None);
        let content = &mut pending.message.content;
        if let Some(author) = author {
            content.sender = author.name;
            content.avatar = author.avatar;
        } else {
            content.sender = pending.message.title.clone();
            content.avatar = super::peer_avatar(peer);
        }
        if !raw.noforwards {
            content.preview = notice_preview(
                message.text(),
                &super::message_styles(message),
                raw.media.is_some(),
            );
        }
        pending
    };
    Some(pending)
}

#[cfg(windows)]
fn notice_preview(text: &str, spans: &[crate::model::TextSpan], media: bool) -> String {
    let safe = crate::model::redact_spoilers(text, spans);
    let line = safe.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() && media {
        return "Вложение".into();
    }
    let mut chars = line.chars();
    let mut preview: String = chars.by_ref().take(160).collect();
    if chars.next().is_some() {
        preview.push('…')
    }
    preview
}

fn candidate(
    raw: &types::Message,
    chat: i64,
    title: &str,
    kind: ChatKind,
    channel: Option<ChannelHint>,
) -> Option<PendingNotification> {
    // A channel post has its own notification. Its automatic copy is only the thread root.
    if kind == ChatKind::Group
        && channel.is_some_and(|hint| discussion_origin(raw, chat, hint.linked_group).is_some())
    {
        return None;
    }
    let reply_root = match &raw.reply_to {
        Some(enums::MessageReplyHeader::Header(reply))
            if kind == ChatKind::Group
                && !reply.forum_topic
                && reply
                    .reply_to_peer_id
                    .as_ref()
                    .is_none_or(|peer| channel_dialog_id(peer) == Some(chat)) =>
        {
            reply
                .reply_to_top_id
                .or(reply.reply_to_msg_id)
                .filter(|&root| root > 0 && root != raw.id)
        }
        _ => None,
    };
    // Telegram includes replies to the current account in the mention flag.
    let addressed = raw.mentioned;
    if channel.is_some_and(|hint| {
        hint.member == Some(false) && (!hint.linked_group || !addressed || reply_root.is_none())
    }) {
        return None;
    }
    Some(PendingNotification {
        message: IncomingMessage {
            #[cfg(windows)]
            content: Default::default(),
            chat,
            topic: super::forum_topics::reply_topic(raw.reply_to.as_ref()).or_else(|| {
                channel
                    .is_some_and(|hint| hint.forum)
                    .then_some(crate::model::GENERAL_TOPIC)
            }),
            origin_channel: None,
            message: raw.id,
            title: title.to_owned(),
            kind,
        },
        channel,
        reply_root,
        addressed,
    })
}

fn channel_dialog_id(peer: &enums::Peer) -> Option<i64> {
    let enums::Peer::Channel(peer) = peer else {
        return None;
    };
    PeerId::channel(peer.channel_id)?.bot_api_dialog_id()
}

fn discussion_origin(raw: &types::Message, chat: i64, linked: bool) -> Option<i64> {
    let enums::MessageFwdHeader::Header(forward) = raw.fwd_from.as_ref()?;
    if forward.imported || channel_dialog_id(&raw.peer_id) != Some(chat) {
        return None;
    }
    if forward.saved_from_msg_id.is_some_and(|id| id > 0)
        && let Some(channel) = forward.saved_from_peer.as_ref().and_then(channel_dialog_id)
        && channel != chat
    {
        return Some(channel);
    }
    let channel = raw.from_id.as_ref().and_then(channel_dialog_id)?;
    // Some auto-forwards only carry the original channel post and the channel as sender.
    (linked
        && channel != chat
        && forward.channel_post.is_some_and(|id| id > 0)
        && forward.from_id.as_ref().and_then(channel_dialog_id) == Some(channel))
    .then_some(channel)
}

impl Telegram {
    pub(crate) async fn desktop_notification(
        &self,
        filter: &mut NotificationFilter,
        pending: PendingNotification,
    ) -> Result<Option<IncomingMessage>> {
        filter
            .resolve(
                pending,
                |chat| self.notification_audience(chat),
                |chat, root| async move {
                    let peer = self.notification_peer(chat).await?;
                    Ok(self
                        .message_by_id(peer, root)
                        .await?
                        .map(|message| message.raw))
                },
                |chat, kind, root, topic| self.notification_enabled(chat, kind, root, topic),
            )
            .await
    }

    async fn notification_audience(&self, chat: i64) -> Result<ChannelAudience> {
        let peer = self.notification_peer(chat).await?;
        let full = self.full_chat(peer).await?;
        let enums::ChatFull::ChannelFull(details) = full.full_chat else {
            anyhow::bail!("Telegram вернул другой тип чата");
        };
        let raw = full
            .chats
            .iter()
            .find_map(|chat| match chat {
                enums::Chat::Channel(raw) if Some(raw.id) == peer.id.bare_id() && !raw.min => {
                    Some(raw)
                }
                _ => None,
            })
            .context("Telegram не подтвердил участие в чате")?;
        let member = !raw.left;
        let forum = raw.megagroup && raw.forum && !raw.monoforum;
        let linked = if raw.megagroup {
            details.linked_chat_id.and_then(PeerId::channel)
        } else {
            None
        };
        if let Some(linked) = linked
            && let Some(source) = full.chats.into_iter().find_map(|chat| match chat {
                enums::Chat::Channel(channel)
                    if Some(channel.id) == linked.bare_id()
                        && channel.broadcast
                        && !channel.min =>
                {
                    Some(channel)
                }
                _ => None,
            })
            && let (Some(id), Some(auth)) = (linked.bot_api_dialog_id(), source.access_hash)
        {
            self.peers.write().await.insert(
                id,
                PeerRef {
                    id: linked,
                    auth: grammers_session::types::PeerAuth::from_hash(auth),
                },
            );
        }
        Ok(ChannelAudience {
            member,
            source: linked.and_then(PeerId::bot_api_dialog_id),
            forum,
        })
    }

    async fn notification_peer(&self, chat: i64) -> Result<PeerRef> {
        let id = PeerId::from_bot_api_dialog_id(chat).context("Чат не найден")?;
        if let Some(peer) = self.session.peer_ref(id).await? {
            return Ok(peer);
        }
        self.peer(chat).await
    }

    async fn notification_enabled(
        &self,
        chat: i64,
        kind: ChatKind,
        discussion_root: Option<(i64, i32)>,
        topic: Option<i32>,
    ) -> Result<(bool, bool)> {
        use grammers_client::tl::functions::account::GetNotifySettings;

        let peer: enums::InputPeer = match self.notification_peer(chat).await {
            Ok(peer) => peer.into(),
            Err(error) => {
                let Some((group, msg_id)) = discussion_root else {
                    return Err(error);
                };
                let channel_id = PeerId::from_bot_api_dialog_id(chat)
                    .filter(|id| id.kind() == PeerKind::Channel)
                    .and_then(PeerId::bare_id)
                    .context("Исходный канал недоступен")?;
                types::InputPeerChannelFromMessage {
                    peer: self.notification_peer(group).await?.into(),
                    msg_id,
                    channel_id,
                }
                .into()
            }
        };
        let (mute_until, preview) = resolve_settings(
            topic,
            |topic| {
                let peer = peer.clone();
                async move {
                    let peer = match topic {
                        Some(top_msg_id) => {
                            types::InputNotifyForumTopic { peer, top_msg_id }.into()
                        }
                        None => types::InputNotifyPeer { peer }.into(),
                    };
                    let enums::PeerNotifySettings::Settings(settings) =
                        self.client.invoke(&GetNotifySettings { peer }).await?;
                    Ok((
                        settings.mute_until,
                        if cfg!(windows) {
                            settings.show_previews
                        } else {
                            Some(false)
                        },
                    ))
                }
            },
            || async {
                let defaults = self.default_notifications(kind).await?;
                Ok((
                    defaults.mute_until.unwrap_or_default(),
                    defaults.show_previews.unwrap_or(true),
                ))
            },
        )
        .await?;
        Ok((!is_muted(mute_until, SystemTime::now()), preview))
    }
}

// Topic and chat overrides inherit independently for sound/mute and text.
async fn resolve_settings<Lookup, Default>(
    topic: Option<i32>,
    mut lookup: impl FnMut(Option<i32>) -> Lookup,
    default: impl FnOnce() -> Default,
) -> Result<(i32, bool)>
where
    Lookup: Future<Output = Result<(Option<i32>, Option<bool>)>>,
    Default: Future<Output = Result<(i32, bool)>>,
{
    let (mut until, mut preview) = if topic.is_some() {
        lookup(topic).await?
    } else {
        (None, None)
    };
    if until.is_none() || preview.is_none() {
        let parent = lookup(None).await?;
        until = until.or(parent.0);
        preview = preview.or(parent.1);
    }
    if let (Some(until), Some(preview)) = (until, preview) {
        return Ok((until, preview));
    }
    let fallback = default().await?;
    Ok((until.unwrap_or(fallback.0), preview.unwrap_or(fallback.1)))
}

impl NotificationFilter {
    async fn resolve<Audience, Fetch, Enabled>(
        &mut self,
        pending: PendingNotification,
        mut lookup_audience: impl FnMut(i64) -> Audience,
        mut fetch_root: impl FnMut(i64, i32) -> Fetch,
        mut enabled: impl FnMut(i64, ChatKind, Option<(i64, i32)>, Option<i32>) -> Enabled,
    ) -> Result<Option<IncomingMessage>>
    where
        Audience: Future<Output = Result<ChannelAudience>>,
        Fetch: Future<Output = Result<Option<enums::Message>>>,
        Enabled: Future<Output = Result<(bool, bool)>>,
    {
        let mut message = pending.message;
        if let Some(hint) = pending.channel
            && (hint.member.is_none() || hint.linked_group)
        {
            let audience = match self.channels.get(&message.chat) {
                Some((checked, audience)) if checked.elapsed() < Duration::from_secs(60) => {
                    *audience
                }
                _ => {
                    let audience = lookup_audience(message.chat).await?;
                    if self.channels.len() >= 256 {
                        self.channels.clear();
                    }
                    self.channels
                        .insert(message.chat, (Instant::now(), audience));
                    audience
                }
            };
            if audience.forum && message.topic.is_none() {
                message.topic = Some(crate::model::GENERAL_TOPIC);
            }
            if !audience.member
                && (audience.source.is_none() || !pending.addressed || pending.reply_root.is_none())
            {
                return Ok(None);
            }
            let mut source = audience.source;
            let mut source_context = None;
            if (audience.source.is_some() || hint.linked_group)
                && let Some(root) = pending.reply_root
            {
                let key = (message.chat, root);
                let origin = if let Some(origin) = self.origins.get(&key) {
                    *origin
                } else {
                    let Some(message_root) = fetch_root(key.0, key.1).await? else {
                        return Ok(None);
                    };
                    if message_root.id() != root {
                        return Ok(None);
                    }
                    let origin = match message_root {
                        enums::Message::Message(raw)
                            if channel_dialog_id(&raw.peer_id) == Some(message.chat) =>
                        {
                            discussion_origin(&raw, message.chat, true)
                        }
                        enums::Message::Service(raw)
                            if channel_dialog_id(&raw.peer_id) == Some(message.chat) =>
                        {
                            None
                        }
                        _ => return Ok(None),
                    };
                    if self.origins.len() >= 256 {
                        self.origins.clear();
                    }
                    self.origins.insert(key, origin);
                    origin
                };
                if let Some(origin) = origin {
                    if !pending.addressed {
                        return Ok(None);
                    }
                    source = Some(origin);
                    source_context = Some(key);
                }
            }
            if let Some(source) = source {
                let (allowed, _preview) =
                    enabled(source, ChatKind::Broadcast, source_context, None).await?;
                #[cfg(windows)]
                if !_preview {
                    message.content.preview.clear();
                }
                if !allowed {
                    return Ok(None);
                }
                message.origin_channel = Some(source);
            }
        }
        let (allowed, _preview) = enabled(message.chat, message.kind, None, message.topic).await?;
        #[cfg(windows)]
        if !_preview {
            message.content.preview.clear();
        }
        Ok(allowed.then_some(message))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use grammers_client::Client;
    use grammers_client::message::InputMessage;
    use grammers_client::sender::SenderPool;
    use grammers_session::storages::MemorySession;

    use super::*;

    const GROUP: i64 = -1000000000140;
    const SOURCE: i64 = -1000000000120;
    const ROOT: i32 = 18;

    #[tokio::test]
    async fn topic_preview_inherits_independently_from_mute() {
        let settings = resolve_settings(
            Some(18),
            |scope| async move {
                Ok(if scope.is_some() {
                    (Some(0), None)
                } else {
                    (Some(i32::MAX), Some(false))
                })
            },
            || async { panic!("unneeded default") },
        )
        .await
        .unwrap();
        assert_eq!(settings, (0, false));
        let settings = resolve_settings(
            None,
            |_| async { Ok((Some(0), None)) },
            || async { Ok((123, false)) },
        )
        .await
        .unwrap();
        assert_eq!(settings, (0, false));
    }

    #[cfg(windows)]
    #[test]
    fn preview_redacts_before_truncation() {
        use crate::model::{TextSpan, TextStyle};
        let text = "🌿 Привет  секрет\nмир";
        let start = text.find("секрет").unwrap();
        let spans = [TextSpan {
            range: start..start + "секрет".len(),
            style: TextStyle::Spoiler,
        }];
        let preview = notice_preview(text, &spans, false);
        assert!(!preview.contains("секрет") && !preview.contains('\n'));
        assert!(preview.starts_with("🌿 Привет") && preview.ends_with("мир"));
        assert_eq!(notice_preview("", &[], true), "Вложение");
        assert_eq!(
            notice_preview(&"🦊".repeat(200), &[], false)
                .chars()
                .count(),
            161
        );
    }

    #[tokio::test]
    async fn topic_mute_overrides_parent_and_missing_values_inherit_lazily() {
        use std::cell::{Cell, RefCell};
        for (topic, specific, parent, default, expected, scopes) in [
            (
                Some(100),
                Some(0),
                Some(i32::MAX),
                i32::MAX,
                0,
                vec![Some(100)],
            ),
            (
                Some(100),
                Some(i32::MAX),
                Some(0),
                0,
                i32::MAX,
                vec![Some(100)],
            ),
            (Some(100), None, Some(0), i32::MAX, 0, vec![Some(100), None]),
            (Some(100), None, None, 123, 123, vec![Some(100), None]),
            (None, Some(i32::MAX), Some(0), i32::MAX, 0, vec![None]),
        ] {
            let calls = RefCell::new(Vec::new());
            let used_default = Cell::new(false);
            let until = resolve_settings(
                topic,
                |scope| {
                    calls.borrow_mut().push(scope);
                    std::future::ready(Ok((
                        if scope.is_some() { specific } else { parent },
                        Some(true),
                    )))
                },
                || {
                    used_default.set(true);
                    std::future::ready(Ok((default, true)))
                },
            )
            .await
            .unwrap();
            assert_eq!(until.0, expected);
            assert_eq!(*calls.borrow(), scopes);
            assert_eq!(
                used_default.get(),
                parent.is_none() && (topic.is_none() || specific.is_none())
            );
        }
        let failure = resolve_settings(
            Some(100),
            |scope| async move {
                assert_eq!(scope, Some(100));
                anyhow::bail!("Synthetic unavailable topic settings")
            },
            || async { panic!("Unknown topic settings must not allow a notification") },
        )
        .await;
        assert!(failure.is_err());
    }

    #[test]
    fn forum_notices_keep_explicit_and_general_topics_distinct_from_discussions() {
        let mut raw = reply(false, true);
        if let Some(enums::MessageReplyHeader::Header(header)) = &mut raw.reply_to {
            header.forum_topic = true;
        }
        let explicit = pending(&raw).unwrap();
        assert_eq!(explicit.message.topic, Some(ROOT));
        assert!(explicit.reply_root.is_none());
        assert!(
            pending(&reply(false, false))
                .unwrap()
                .message
                .topic
                .is_none()
        );
        let raw = raw_message(23);
        let general = candidate(
            &raw,
            GROUP,
            "Вымышленный форум",
            ChatKind::Group,
            Some(ChannelHint {
                member: Some(true),
                linked_group: false,
                forum: true,
            }),
        )
        .unwrap();
        assert_eq!(general.message.topic, Some(crate::model::GENERAL_TOPIC));
    }

    #[tokio::test]
    async fn a_resolved_minimal_forum_uses_general_topic_notification_settings() {
        let notice = NotificationFilter::default()
            .resolve(
                group_pending(&raw_message(23), None, false).unwrap(),
                |_| async {
                    Ok(ChannelAudience {
                        member: true,
                        source: None,
                        forum: true,
                    })
                },
                |_, _| async { panic!("General forum messages have no discussion root") },
                |chat, _, root, topic| async move {
                    assert_eq!(chat, GROUP);
                    assert!(root.is_none());
                    assert_eq!(topic, Some(crate::model::GENERAL_TOPIC));
                    Ok((true, true))
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(notice.topic, Some(crate::model::GENERAL_TOPIC));
    }

    fn raw_message(id: i32) -> types::Message {
        let client = Client::new(SenderPool::new(Arc::new(MemorySession::default()), 12345).handle);
        let peer = PeerRef {
            id: PeerId::from_bot_api_dialog_id(GROUP).unwrap(),
            auth: Default::default(),
        };
        let enums::Message::Message(raw) = TelegramMessage::from_raw_short_updates(
            &client,
            types::UpdateShortSentMessage {
                out: false,
                id,
                pts: 1,
                pts_count: 1,
                date: 1,
                media: None,
                entities: None,
                ttl_period: None,
            },
            InputMessage::new(),
            peer,
        )
        .raw
        else {
            unreachable!()
        };
        raw
    }

    fn automatic_post() -> types::Message {
        let mut raw = raw_message(ROOT);
        let channel: enums::Peer = PeerId::from_bot_api_dialog_id(SOURCE).unwrap().into();
        raw.from_id = Some(channel.clone());
        raw.fwd_from = Some(
            types::MessageFwdHeader {
                imported: false,
                saved_out: false,
                from_id: Some(channel.clone()),
                from_name: None,
                date: 1,
                channel_post: Some(5),
                post_author: None,
                saved_from_peer: Some(channel),
                saved_from_msg_id: Some(5),
                saved_from_id: None,
                saved_from_name: None,
                saved_date: None,
                psa_type: None,
            }
            .into(),
        );
        raw
    }

    fn reply(addressed: bool, nested: bool) -> types::Message {
        let mut raw = raw_message(23);
        raw.mentioned = addressed;
        raw.reply_to = Some(
            types::MessageReplyHeader {
                reply_to_scheduled: false,
                forum_topic: false,
                quote: false,
                reply_to_ephemeral: false,
                reply_to_msg_id: Some(if nested { 21 } else { ROOT }),
                reply_to_peer_id: None,
                reply_from: None,
                reply_media: None,
                reply_to_top_id: nested.then_some(ROOT),
                quote_text: None,
                quote_entities: None,
                quote_offset: None,
                todo_item_id: None,
                poll_option: None,
                quote_rich: None,
            }
            .into(),
        );
        raw
    }

    fn pending(raw: &types::Message) -> Option<PendingNotification> {
        group_pending(raw, Some(true), true)
    }

    fn group_pending(
        raw: &types::Message,
        member: Option<bool>,
        linked_group: bool,
    ) -> Option<PendingNotification> {
        candidate(
            raw,
            GROUP,
            "Группа обсуждения",
            ChatKind::Group,
            Some(ChannelHint {
                member,
                linked_group,
                forum: false,
            }),
        )
    }

    async fn linked_audience(chat: i64) -> Result<ChannelAudience> {
        assert_eq!(chat, GROUP);
        Ok(ChannelAudience {
            member: true,
            source: Some(SOURCE),
            forum: false,
        })
    }

    #[tokio::test]
    async fn muted_channel_blocks_comment_despite_unmuted_discussion() {
        let notification = NotificationFilter::default()
            .resolve(
                pending(&reply(true, true)).unwrap(),
                linked_audience,
                |chat, root| async move {
                    assert_eq!((chat, root), (GROUP, ROOT));
                    Ok(Some(automatic_post().into()))
                },
                |chat, kind, root, _| async move {
                    assert_eq!(chat, SOURCE);
                    assert!(kind == ChatKind::Broadcast);
                    assert_eq!(root, Some((GROUP, ROOT)));
                    Ok((false, true))
                },
            )
            .await
            .unwrap();
        assert!(
            notification.is_none(),
            "включённая группа обошла отключение канала"
        );
    }

    #[tokio::test]
    async fn unrelated_comments_are_skipped_but_ordinary_group_replies_are_allowed() {
        let mut filter = NotificationFilter::default();
        let comment = filter
            .resolve(
                pending(&reply(false, false)).unwrap(),
                linked_audience,
                |_, root| async move {
                    assert_eq!(root, ROOT);
                    Ok(Some(automatic_post().into()))
                },
                |_, _, _, _| async { panic!("a comment to another user needs no mute lookup") },
            )
            .await
            .unwrap();
        assert!(comment.is_none());

        let normal_reply = NotificationFilter::default()
            .resolve(
                pending(&reply(false, false)).unwrap(),
                linked_audience,
                |_, root| async move { Ok(Some(raw_message(root).into())) },
                |chat, kind, context, _| async move {
                    assert!(
                        (chat == GROUP && kind == ChatKind::Group)
                            || (chat == SOURCE && kind == ChatKind::Broadcast)
                    );
                    assert_eq!(context, None);
                    Ok((true, true))
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(normal_reply.chat, GROUP);
        assert_eq!(normal_reply.origin_channel, Some(SOURCE));
    }

    #[tokio::test]
    async fn linked_channel_mute_also_covers_messages_without_a_post_root() {
        for raw in [raw_message(23), reply(false, false)] {
            let notification = NotificationFilter::default()
                .resolve(
                    pending(&raw).unwrap(),
                    linked_audience,
                    |_, root| async move {
                        Ok(Some(
                            types::MessageService {
                                out: false,
                                mentioned: false,
                                media_unread: false,
                                reactions_are_possible: false,
                                silent: false,
                                post: false,
                                legacy: false,
                                id: root,
                                from_id: None,
                                peer_id: PeerId::from_bot_api_dialog_id(GROUP).unwrap().into(),
                                saved_peer_id: None,
                                reply_to: None,
                                date: 1,
                                action: enums::MessageAction::Empty,
                                reactions: None,
                                ttl_period: None,
                            }
                            .into(),
                        ))
                    },
                    |chat, _, _, _| async move { Ok((chat != SOURCE, true)) },
                )
                .await
                .unwrap();
            assert!(
                notification.is_none(),
                "мута связанного канала недостаточно без корня поста"
            );
        }
    }

    #[tokio::test]
    async fn personal_comment_requires_both_settings_even_when_origin_is_cached() {
        let mut filter = NotificationFilter::default();
        let mut fetches = 0;
        for muted in [None, Some(GROUP), Some(SOURCE)] {
            let result = filter
                .resolve(
                    pending(&reply(true, false)).unwrap(),
                    linked_audience,
                    |_, _| {
                        fetches += 1;
                        async { Ok(Some(automatic_post().into())) }
                    },
                    |chat, _, _, _| async move { Ok((muted != Some(chat), true)) },
                )
                .await
                .unwrap();
            assert_eq!(
                result.map(|notice| (notice.chat, notice.origin_channel)),
                muted.is_none().then_some((GROUP, Some(SOURCE)))
            );
        }
        assert_eq!(fetches, 1);
    }

    #[tokio::test]
    async fn nonmember_and_partial_group_records_do_not_emit_unaddressed_updates() {
        for raw in [raw_message(23), reply(false, false), reply(false, true)] {
            assert!(group_pending(&raw, Some(false), true).is_none());
            let result = NotificationFilter::default()
                .resolve(
                    group_pending(&raw, None, false).unwrap(),
                    |_| async {
                        Ok(ChannelAudience {
                            member: false,
                            source: Some(SOURCE),
                            forum: false,
                        })
                    },
                    |_, _| async { panic!("unaddressed updates need no thread lookup") },
                    |_, _, _, _| async { panic!("unaddressed updates need no mute lookup") },
                )
                .await
                .unwrap();
            assert!(result.is_none());
        }
    }

    #[tokio::test]
    async fn a_member_in_a_regular_supergroup_keeps_group_notifications() {
        let result = NotificationFilter::default()
            .resolve(
                group_pending(&reply(false, false), Some(true), false).unwrap(),
                |_| async { panic!("a full unlinked group needs no audience lookup") },
                |_, _| async { panic!("ordinary groups need no thread lookup") },
                |chat, kind, context, _| async move {
                    assert_eq!(chat, GROUP);
                    assert!(kind == ChatKind::Group);
                    assert_eq!(context, None);
                    Ok((true, true))
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.origin_channel, None);
    }

    #[test]
    fn only_the_original_channel_post_and_manual_forward_can_notify() {
        let mut raw = automatic_post();
        assert!(pending(&raw).is_none());
        let Some(enums::MessageFwdHeader::Header(forward)) = &mut raw.fwd_from else {
            unreachable!()
        };
        forward.saved_from_peer = None;
        forward.saved_from_msg_id = None;
        assert!(pending(&raw).is_none());
        raw.from_id = Some(PeerId::user(999).unwrap().into());
        assert!(pending(&raw).is_some());
        raw.peer_id = PeerId::from_bot_api_dialog_id(SOURCE).unwrap().into();
        raw.post = true;
        assert!(candidate(&raw, SOURCE, "Канал", ChatKind::Broadcast, None).is_some());
    }
}
