// Copyright 2020 - developers of the `grammers` project.
//
// Licensed under the Apache License, Version 2.0 <LICENSE-APACHE or
// https://www.apache.org/licenses/LICENSE-2.0> or the MIT license
// <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your
// option. This file may not be copied, modified, or distributed
// except according to those terms.

//! Methods related to sending messages.

use std::collections::HashMap;

use grammers_mtsender::InvocationError;
use grammers_session::types::{PeerAuth, PeerId, PeerKind, PeerRef};
use grammers_tl_types::{self as tl, enums::InputPeer};
use jiff::Timestamp;
use tracing::{Level, enabled, warn};

use super::{Client, IterBuffer};
use crate::media::{InputMedia, Media};
use crate::message::{InputMessage, InputReactions, Message};
use crate::utils::{generate_random_id, generate_random_ids};

// Shared request construction keeps explicit retry IDs in the actual MTProto
// request while retaining the established topic/forwarding policy.
fn forward_request(
    peer: PeerRef,
    topic: Option<i32>,
    message_ids: &[i32],
    source: PeerRef,
    random_ids: &[i64],
) -> Result<tl::functions::messages::ForwardMessages, InvocationError> {
    if random_ids.len() != message_ids.len()
        || random_ids.contains(&0)
        || random_ids
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
            != random_ids.len()
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "forward IDs must match messages, be nonzero and unique",
        )
        .into());
    }
    Ok(tl::functions::messages::ForwardMessages {
        silent: false,
        background: false,
        with_my_score: false,
        drop_author: false,
        drop_media_captions: false,
        from_peer: source.into(),
        id: message_ids.to_vec(),
        random_id: random_ids.to_vec(),
        to_peer: peer.into(),
        top_msg_id: topic.filter(|&topic| topic > 1),
        reply_to: None,
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        noforwards: false,
        quick_reply_shortcut: None,
        allow_paid_floodskip: false,
        effect: None,
        video_timestamp: None,
        allow_paid_stars: None,
        suggested_post: None,
        from_ephemeral: false,
    })
}

async fn map_random_ids_to_messages(
    client: &Client,
    fetched_in: PeerRef,
    random_ids: &[i64],
    updates: tl::enums::Updates,
) -> Result<Vec<Option<Message>>, Box<dyn std::error::Error + Send + Sync>> {
    match updates {
        tl::enums::Updates::Updates(tl::types::Updates {
            updates,
            users,
            chats,
            date: _,
            seq: _,
        }) => {
            let peers = client.build_peer_map(users, chats).await;

            let rnd_to_id = updates
                .iter()
                .filter_map(|update| match update {
                    tl::enums::Update::MessageId(u) => Some((u.random_id, u.id)),
                    _ => None,
                })
                .collect::<HashMap<_, _>>();

            // TODO ideally this would use the same UpdateIter mechanism to make sure we don't
            //      accidentally miss variants
            let mut id_to_msg = updates
                .into_iter()
                .filter_map(|update| match update {
                    tl::enums::Update::NewMessage(tl::types::UpdateNewMessage {
                        message, ..
                    }) => Some(message),
                    tl::enums::Update::NewChannelMessage(tl::types::UpdateNewChannelMessage {
                        message,
                        ..
                    }) => Some(message),
                    tl::enums::Update::NewScheduledMessage(
                        tl::types::UpdateNewScheduledMessage { message, .. },
                    ) => Some(message),
                    _ => None,
                })
                .map(|message| Message::from_raw(client, message, Some(fetched_in), peers.handle()))
                .map(|message| (message.id(), message))
                .collect::<HashMap<_, _>>();

            Ok(random_ids
                .iter()
                .map(|rnd| {
                    rnd_to_id
                        .get(rnd)
                        .and_then(|id| id_to_msg.remove(id))
                        .or_else(|| {
                            if id_to_msg.len() == 1 {
                                // If there's no random_id to map from, in the common case a single message
                                // should've been produced regardless, so try to recover by returning that.
                                id_to_msg.drain().next().map(|(_, m)| m)
                            } else {
                                None
                            }
                        })
                })
                .collect())
        }
        _ => panic!("API returned something other than Updates so messages can't be mapped"),
    }
}

pub(crate) async fn parse_mention_entities(
    client: &Client,
    mut entities: Vec<tl::enums::MessageEntity>,
) -> Option<Vec<tl::enums::MessageEntity>> {
    if entities.is_empty() {
        return None;
    }

    if entities
        .iter()
        .any(|e| matches!(e, tl::enums::MessageEntity::MentionName(_)))
    {
        for entity in entities.iter_mut() {
            if let tl::enums::MessageEntity::MentionName(mention_name) = entity {
                *entity = tl::types::InputMessageEntityMentionName {
                    offset: mention_name.offset,
                    length: mention_name.length,
                    user_id: tl::enums::InputUser::User(tl::types::InputUser {
                        user_id: mention_name.user_id,
                        access_hash: client
                            .0
                            .session
                            .peer(PeerId::user_unchecked(mention_name.user_id))
                            .await
                            .unwrap_or_default()
                            .and_then(|peer| peer.auth())
                            .unwrap_or_default()
                            .hash(),
                    }),
                }
                .into()
            }
        }
    }

    Some(entities)
}

const MAX_LIMIT: usize = 100;

/// Build a reply-to a plain message by its ID, leaving all other fields unset.
fn input_reply_to(reply_to_msg_id: i32) -> tl::enums::InputReplyTo {
    tl::types::InputReplyToMessage {
        reply_to_msg_id,
        top_msg_id: None,
        reply_to_peer_id: None,
        quote_text: None,
        quote_entities: None,
        quote_offset: None,
        monoforum_peer_id: None,
        todo_item_id: None,
        poll_option: None,
        quote_rich: None,
    }
    .into()
}

fn input_forum_reply(reply_to: Option<i32>, topic: Option<i32>) -> Option<tl::enums::InputReplyTo> {
    let root = topic.filter(|&topic| topic > 1);
    let reply_to = reply_to.or(root)?;
    let tl::enums::InputReplyTo::Message(mut header) = input_reply_to(reply_to) else {
        unreachable!()
    };
    header.top_msg_id = root.filter(|root| *root != reply_to);
    Some(header.into())
}

fn retain_album_media(medias: &mut Vec<InputMedia>) -> Result<(), InvocationError> {
    // The first item carries the destination and caption. Do not send an
    // incomplete forum album or fall back to General if that item failed.
    if medias
        .first()
        .is_some_and(|media| media.forum_topic.is_some())
        && medias.iter().any(|media| media.media.is_none())
    {
        return Err(InvocationError::Dropped(
            "A forum album is missing an attachment.",
        ));
    }
    medias.retain(|media| media.media.is_some());
    Ok(())
}

fn album_random_ids(medias: &[InputMedia]) -> Vec<i64> {
    medias
        .iter()
        .map(|media| media.random_id.unwrap_or_else(generate_random_id))
        .collect()
}

/// Flatten a `messages.Messages` response into its messages, users and chats.
///
/// Panics on `NotModified`, which is only returned when a non-zero `hash` was sent.
fn unpack_messages(
    res: tl::enums::messages::Messages,
) -> (
    Vec<tl::enums::Message>,
    Vec<tl::enums::User>,
    Vec<tl::enums::Chat>,
) {
    use tl::enums::messages::Messages;

    match res {
        Messages::Messages(m) => (m.messages, m.users, m.chats),
        Messages::Slice(m) => (m.messages, m.users, m.chats),
        Messages::ChannelMessages(m) => (m.messages, m.users, m.chats),
        Messages::NotModified(_) => {
            panic!("API returned Messages::NotModified even though GetMessages was used")
        }
    }
}

fn is_last_message_page(
    messages: &[tl::enums::Message],
    limit: i32,
    reverse: bool,
    scoped: bool,
) -> bool {
    // A low ID in one chat says nothing about older results in other chats.
    messages.is_empty() || (scoped && !reverse && messages[0].id() <= limit)
}

impl<R: tl::RemoteCall<Return = tl::enums::messages::Messages>> IterBuffer<R, Message> {
    /// Fetches the total unless cached.
    ///
    /// The `request.limit` should be set to the right value before calling this method.
    async fn get_total(&mut self) -> Result<usize, InvocationError> {
        if let Some(total) = self.total {
            return Ok(total);
        }

        use tl::enums::messages::Messages;

        let total = match self.client.invoke(&self.request).await? {
            Messages::Messages(messages) => messages.messages.len(),
            Messages::Slice(messages) => messages.count as usize,
            Messages::ChannelMessages(messages) => messages.count as usize,
            Messages::NotModified(messages) => messages.count as usize,
        };
        self.total = Some(total);
        Ok(total)
    }

    /// Performs the network call, fills the buffer, and returns the `offset_rate` if any.
    ///
    /// The `request.limit` should be set to the right value before calling this method.
    async fn fill_buffer(
        &mut self,
        limit: i32,
        reverse: bool,
        peer: Option<PeerRef>,
    ) -> Result<Option<i32>, InvocationError> {
        use tl::enums::messages::Messages;

        let (mut messages, users, chats, rate) = match self.client.invoke(&self.request).await? {
            Messages::Messages(m) => {
                self.last_chunk = true;
                self.total = Some(m.messages.len());
                (m.messages, m.users, m.chats, None)
            }
            Messages::Slice(m) => {
                // Can't rely on `count(messages) < limit` as the stop condition.
                // See https://t.me/tdlibchat/57257 for discussion. As an example:
                // offset_id 132002, limit 4 => we get msg 131999 & 131998
                // offset_id 132002, limit 3 => we get msg 131999
                // offset_id 132002, limit 2 => we get msg 132000
                // offset_id 132002, limit 1 => we get msg 132001
                //
                // When iterating newest-to-oldest, the highest fetched message ID is
                // lower than or equal to the limit, there can't be more messages after
                // (highest ID - limit), because the absolute lowest message ID is 1.
                self.last_chunk = is_last_message_page(&m.messages, limit, reverse, peer.is_some());

                self.total = Some(m.count as usize);

                (m.messages, m.users, m.chats, m.next_rate)
            }
            Messages::ChannelMessages(m) => {
                self.last_chunk = is_last_message_page(&m.messages, limit, reverse, peer.is_some());
                self.total = Some(m.count as usize);
                (m.messages, m.users, m.chats, None)
            }
            Messages::NotModified(_) => {
                panic!("API returned Messages::NotModified even though hash = 0")
            }
        };

        if reverse {
            messages.reverse();
        }

        let peers = self.client.build_peer_map(users, chats).await;

        let client = self.client.clone();
        self.buffer.extend(
            messages
                .into_iter()
                .map(|message| Message::from_raw(&client, message, peer, peers.handle())),
        );

        Ok(rate)
    }
}

/// Iterator returned by [`Client::iter_messages`].
pub struct MessageIter {
    inner: IterBuffer<tl::functions::messages::GetHistory, Message>,
    reverse: bool,
}

impl MessageIter {
    fn new(client: &Client, peer: PeerRef) -> Self {
        let inner = IterBuffer::from_request(
            client,
            MAX_LIMIT,
            tl::functions::messages::GetHistory {
                peer: peer.into(),
                offset_id: 0,
                offset_date: 0,
                add_offset: 0,
                limit: 0,
                max_id: 0,
                min_id: 0,
                hash: 0,
            },
        );

        Self {
            inner,
            reverse: false,
        }
    }

    /// Changes the starting message ID (exclusive).
    pub fn offset_id(mut self, offset: i32) -> Self {
        self.inner.request.offset_id = offset;
        self
    }

    /// Changes the starting message date.
    pub fn offset_date(mut self, offset: i32) -> Self {
        self.inner.request.offset_date = offset;
        self
    }

    /// Changes the order to oldest-to-newest. (default is newest-to-oldest)
    pub fn reverse(mut self, reverse: bool) -> Self {
        self.reverse = reverse;
        self
    }

    pub fn limit(mut self, limit: usize) -> Self {
        self.inner = self.inner.limit(limit);
        self
    }

    /// Determines the total number of messages in the chat.
    ///
    /// This only performs a network call if `next` has not been called before.
    pub async fn total(&mut self) -> Result<usize, InvocationError> {
        self.inner.request.limit = 1;
        self.inner.get_total().await
    }

    /// Returns the next `Message` from the internal buffer, filling the buffer previously if it's
    /// empty.
    ///
    /// Returns `None` if the `limit` is reached or there are no messages left.
    pub async fn next(&mut self) -> Result<Option<Message>, InvocationError> {
        if let Some(result) = self.inner.next_raw() {
            return result;
        }

        self.inner.request.limit = self.inner.determine_limit(MAX_LIMIT);
        let request = &mut self.inner.request;
        if self.reverse {
            request.add_offset = -request.limit;
            request.min_id = request.offset_id;
            if request.offset_id == 0 && request.offset_date == 0 {
                // With no explicit offset, start from the oldest available page.
                request.offset_id = 1;
                request.add_offset = -request.limit + 1; // +1 to include the first message (ID=1)
            }
        }
        self.inner
            .fill_buffer(
                self.inner.request.limit,
                self.reverse,
                Some(self.inner.request.peer.clone().into()),
            )
            .await?;

        // Don't bother updating offsets if this is the last time stuff has to be fetched.
        if !self.inner.last_chunk && !self.inner.buffer.is_empty() {
            let last = &self.inner.buffer[self.inner.buffer.len() - 1];
            self.inner.request.offset_id = last.id();
            self.inner.request.offset_date = last.date_timestamp();
        }

        Ok(self.inner.pop_item())
    }
}

/// Iterator returned by [`Client::search_messages`].
pub type SearchIter = IterBuffer<tl::functions::messages::Search, Message>;

impl SearchIter {
    fn new(client: &Client, peer: PeerRef) -> Self {
        // TODO let users tweak all the options from the request
        Self::from_request(
            client,
            MAX_LIMIT,
            tl::functions::messages::Search {
                peer: peer.into(),
                q: String::new(),
                from_id: None,
                saved_peer_id: None,
                saved_reaction: None,
                top_msg_id: None,
                filter: tl::enums::MessagesFilter::InputMessagesFilterEmpty,
                min_date: 0,
                max_date: 0,
                offset_id: 0,
                add_offset: 0,
                limit: 0,
                max_id: 0,
                min_id: 0,
                hash: 0,
            },
        )
    }

    /// Changes the message identifier upper bound.
    pub fn offset_id(mut self, offset: i32) -> Self {
        self.request.offset_id = offset;
        self
    }

    /// Changes the query of the search. Telegram servers perform a somewhat fuzzy search over
    /// this query (so a word in singular may also return messages with the word in plural, for
    /// example).
    pub fn query(mut self, query: &str) -> Self {
        self.request.q = query.to_string();
        self
    }

    /// Restricts results to messages sent by the logged-in user
    pub fn sent_by_self(mut self) -> Self {
        self.request.from_id = Some(InputPeer::PeerSelf);
        self
    }

    /// Returns only messages with date bigger than date_time.
    ///
    /// ```
    /// use jiff::Timestamp;
    ///
    /// # async fn f(peer: grammers_session::types::PeerRef, client: grammers_client::Client) -> Result<(), Box<dyn std::error::Error>> {
    /// // Search messages sent after Jan 1st, 2021
    /// let min_date: Timestamp = "2022-12-25T00:00:00-00:00".parse().unwrap();
    ///
    /// let mut messages = client.search_messages(peer).min_date(min_date);
    ///
    /// # Ok(())
    /// # }
    /// ```
    pub fn min_date(mut self, date_time: Timestamp) -> Self {
        self.request.min_date = date_time.as_second() as i32;
        self
    }

    /// Returns only messages with date smaller than date_time
    ///
    /// ```
    /// use jiff::Timestamp;
    ///
    /// # async fn f(peer: grammers_session::types::PeerRef, client: grammers_client::Client) -> Result<(), Box<dyn std::error::Error>> {
    /// // Search messages sent before Dec, 25th 2022
    /// let max_date: Timestamp = "2022-12-25T00:00:00-00:00".parse().unwrap();
    ///
    /// let mut messages = client.search_messages(peer).max_date(max_date);
    ///
    /// # Ok(())
    /// # }
    /// ```
    pub fn max_date(mut self, date_time: Timestamp) -> Self {
        self.request.max_date = date_time.as_second() as i32;
        self
    }

    /// Changes the media filter. Only messages with this type of media will be fetched.
    pub fn filter(mut self, filter: tl::enums::MessagesFilter) -> Self {
        self.request.filter = filter;
        self
    }

    /// Determines how many messages there are in total.
    ///
    /// This only performs a network call if `next` has not been called before.
    pub async fn total(&mut self) -> Result<usize, InvocationError> {
        // Unlike most requests, a limit of 0 actually returns 0 and not a default amount
        // (as of layer 120).
        self.request.limit = 0;
        self.get_total().await
    }

    /// Return the next `Message` from the internal buffer, filling the buffer previously if it's
    /// empty.
    ///
    /// Returns `None` if the `limit` is reached or there are no messages left.
    pub async fn next(&mut self) -> Result<Option<Message>, InvocationError> {
        if let Some(result) = self.next_raw() {
            return result;
        }

        self.request.limit = self.determine_limit(MAX_LIMIT);
        self.fill_buffer(
            self.request.limit,
            false,
            Some(self.request.peer.clone().into()),
        )
        .await?;

        // Don't bother updating offsets if this is the last time stuff has to be fetched.
        if !self.last_chunk && !self.buffer.is_empty() {
            let last = &self.buffer[self.buffer.len() - 1];
            self.request.offset_id = last.id();
            self.request.max_date = last.date_timestamp();
        }

        Ok(self.pop_item())
    }
}

/// Iterator returned by [`Client::search_all_messages`].
pub type GlobalSearchIter = IterBuffer<tl::functions::messages::SearchGlobal, Message>;

impl GlobalSearchIter {
    fn new(client: &Client) -> Self {
        // TODO let users tweak all the options from the request
        Self::from_request(
            client,
            MAX_LIMIT,
            tl::functions::messages::SearchGlobal {
                folder_id: None,
                q: String::new(),
                filter: tl::enums::MessagesFilter::InputMessagesFilterEmpty,
                min_date: 0,
                max_date: 0,
                offset_rate: 0,
                offset_peer: tl::enums::InputPeer::Empty,
                offset_id: 0,
                limit: 0,
                broadcasts_only: false,
                groups_only: false,
                users_only: false,
                community: None,
            },
        )
    }

    /// Changes the message identifier upper bound.
    pub fn offset_id(mut self, offset: i32) -> Self {
        self.request.offset_id = offset;
        self
    }

    /// Changes the query of the search. Telegram servers perform a somewhat fuzzy search over
    /// this query (so a word in singular may also return messages with the word in plural, for
    /// example).
    pub fn query(mut self, query: &str) -> Self {
        self.request.q = query.to_string();
        self
    }

    /// Changes the media filter. Only messages with this type of media will be fetched.
    pub fn filter(mut self, filter: tl::enums::MessagesFilter) -> Self {
        self.request.filter = filter;
        self
    }

    /// Determines how many messages there are in total.
    ///
    /// This only performs a network call if `next` has not been called before.
    pub async fn total(&mut self) -> Result<usize, InvocationError> {
        self.request.limit = 1;
        self.get_total().await
    }

    /// Return the next `Message` from the internal buffer, filling the buffer previously if it's
    /// empty.
    ///
    /// Returns `None` if the `limit` is reached or there are no messages left.
    pub async fn next(&mut self) -> Result<Option<Message>, InvocationError> {
        if let Some(result) = self.next_raw() {
            return result;
        }

        self.request.limit = self.determine_limit(MAX_LIMIT);
        let offset_rate = self.fill_buffer(self.request.limit, false, None).await?;

        // Don't bother updating offsets if this is the last time stuff has to be fetched.
        if !self.last_chunk && !self.buffer.is_empty() {
            let last = &self.buffer[self.buffer.len() - 1];
            self.request.offset_rate = offset_rate.unwrap_or_else(|| last.date_timestamp());
            self.request.offset_peer = last
                .peer_ref()
                .await?
                .map(|peer| peer.into())
                .unwrap_or(tl::enums::InputPeer::Empty);
            self.request.offset_id = last.id();
        }

        Ok(self.pop_item())
    }
}

/// Method implementations related to sending, modifying or getting messages.
impl Client {
    /// Sends a message to the desired peer.
    ///
    /// This method can also be used to send media such as photos, videos, documents, polls, etc.
    ///
    /// If you want to send a local file as media, you will need to use
    /// [`Client::upload_file`] first.
    ///
    /// Refer to [`InputMessage`] to learn more formatting options, such as using markdown or
    /// adding buttons under your message (if you're logged in as a bot).
    ///
    /// See also: [`Message::respond`], [`Message::reply`].
    ///
    /// # Examples
    ///
    /// ```
    /// # async fn f(peer: grammers_session::types::PeerRef, client: grammers_client::Client) -> Result<(), Box<dyn std::error::Error>> {
    /// client.send_message(peer, "Boring text message :-(").await?;
    ///
    /// use grammers_client::message::InputMessage;
    ///
    /// client.send_message(peer, InputMessage::new().text("Sneaky message").silent(true)).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn send_message<C: Into<PeerRef>, M: Into<InputMessage>>(
        &self,
        peer: C,
        message: M,
    ) -> Result<Message, InvocationError> {
        let peer = peer.into();
        let message = message.into();
        let random_id = message.random_id.unwrap_or_else(generate_random_id);
        let entities = parse_mention_entities(self, message.entities.clone()).await;
        let updates = if let Some(media) = message.media.clone() {
            self.invoke(&tl::functions::messages::SendMedia {
                silent: message.silent,
                background: message.background,
                clear_draft: message.clear_draft,
                peer: peer.into(),
                reply_to: input_forum_reply(message.reply_to, message.forum_topic),
                media,
                message: message.text.clone(),
                random_id,
                reply_markup: message.reply_markup.clone(),
                entities,
                schedule_date: message.schedule_date,
                schedule_repeat_period: None,
                send_as: None,
                noforwards: false,
                update_stickersets_order: false,
                invert_media: message.invert_media,
                quick_reply_shortcut: None,
                effect: None,
                allow_paid_floodskip: false,
                allow_paid_stars: None,
                suggested_post: None,
            })
            .await
        } else {
            self.invoke(&tl::functions::messages::SendMessage {
                no_webpage: !message.link_preview,
                silent: message.silent,
                background: message.background,
                clear_draft: message.clear_draft,
                peer: peer.into(),
                reply_to: input_forum_reply(message.reply_to, message.forum_topic),
                message: message.text.clone(),
                random_id,
                reply_markup: message.reply_markup.clone(),
                entities,
                schedule_date: message.schedule_date,
                schedule_repeat_period: None,
                send_as: None,
                noforwards: false,
                update_stickersets_order: false,
                invert_media: message.invert_media,
                quick_reply_shortcut: None,
                effect: None,
                allow_paid_floodskip: false,
                allow_paid_stars: None,
                suggested_post: None,
                rich_message: message.rich_message.clone(),
            })
            .await
        }?;

        Ok(match updates {
            tl::enums::Updates::UpdateShortSentMessage(updates) => {
                let peer = if peer.id.bare_id().is_none() {
                    // from_raw_short_updates needs the peer ID
                    self.0.session.peer_ref(peer.id).await?.unwrap()
                } else {
                    peer
                };

                Message::from_raw_short_updates(self, updates, message, peer)
            }
            updates => {
                let updates_debug = if enabled!(Level::WARN) {
                    Some(updates.clone())
                } else {
                    None
                };

                match map_random_ids_to_messages(self, peer, &[random_id], updates)
                    .await?
                    .pop()
                    .flatten()
                {
                    Some(message) => message,
                    None => {
                        if let Some(updates) = updates_debug {
                            warn!(
                                "failed to find just-sent message in response updates; please report this:"
                            );
                            warn!("{:#?}", updates);
                        }
                        Message::from_raw(
                            self,
                            tl::enums::Message::Empty(tl::types::MessageEmpty {
                                id: 0,
                                peer_id: Some(peer.id.into()),
                            }),
                            Some(peer),
                            self.empty_peer_map(),
                        )
                    }
                }
            }
        })
    }

    /// Sends a album to the desired peer.
    ///
    /// This method can also be used to send a bunch of media such as photos, videos, documents, polls, etc.
    ///
    /// If you want to send a local file as media, you will need to use
    /// [`Client::upload_file`] first.
    ///
    /// Refer to [`InputMedia`] to learn more formatting options, such as using markdown.
    ///
    /// See also: [`Message::respond_album`], [`Message::reply_album`].
    ///
    /// Note:
    /// - Empty `InputMedia` entries will be filtered out.
    /// - If an album contains more than 10 media items, Telegram will returns RpcError `400 MULTI_MEDIA_TOO_LONG`.
    ///
    /// # Examples
    ///
    /// ```
    /// # async fn f(peer: grammers_session::types::PeerRef, client: grammers_client::Client) -> Result<(), Box<dyn std::error::Error>> {
    /// use grammers_client::media::InputMedia;
    ///
    /// client.send_album(peer, vec![InputMedia::new().caption("A album").photo_url("https://example.com/cat.jpg")]).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn send_album<C: Into<PeerRef>>(
        &self,
        peer: C,
        mut medias: Vec<InputMedia>,
    ) -> Result<Vec<Option<Message>>, InvocationError> {
        let peer = peer.into();

        // Upload external files
        use tl::enums::InputMedia as M;

        for (index, media) in medias.iter_mut().enumerate() {
            match media.media {
                Some(M::Empty) | None => {
                    warn!(index, "skipping empty media in Client::send_album");
                    media.media = None;
                }
                Some(
                    M::UploadedPhoto(_)
                    | M::PhotoExternal(_)
                    | M::UploadedDocument(_)
                    | M::DocumentExternal(_),
                ) => {
                    media.media = self
                        .upload_media(peer, media.media.take().unwrap())
                        .await?
                        .and_then(|media| media.to_raw_input_media());
                    if media.media.is_none() {
                        warn!(
                            index,
                            "upload_media produced no media in Client::send_album; skipping"
                        );
                    }
                }
                _ => {}
            }
        }

        retain_album_media(&mut medias)?;

        let first_media_reply = match medias.first() {
            Some(media) => input_forum_reply(media.reply_to, media.forum_topic),
            None => return Err(InvocationError::Dropped("No media left after filtering.")),
        };

        let len = medias.len();
        let random_ids = album_random_ids(&medias);

        let mut multi_media = Vec::with_capacity(len);
        for (input_media, random_id) in medias.into_iter().zip(random_ids.iter()) {
            let entities = parse_mention_entities(self, input_media.entities).await;
            let raw_media = input_media.media.unwrap();
            multi_media.push(tl::enums::InputSingleMedia::Media(
                tl::types::InputSingleMedia {
                    media: raw_media,
                    random_id: *random_id,
                    message: input_media.caption,
                    entities,
                },
            ))
        }

        let updates = self
            .invoke(&tl::functions::messages::SendMultiMedia {
                silent: false,
                background: false,
                clear_draft: false,
                peer: peer.into(),
                reply_to: first_media_reply,
                schedule_date: None,
                multi_media,
                send_as: None,
                noforwards: false,
                update_stickersets_order: false,
                invert_media: false,
                quick_reply_shortcut: None,
                effect: None,
                allow_paid_floodskip: false,
                allow_paid_stars: None,
            })
            .await?;

        Ok(map_random_ids_to_messages(self, peer, &random_ids, updates).await?)
    }

    /// Edits an existing message.
    ///
    /// Similar to [`Client::send_message`], advanced formatting can be achieved with the
    /// options offered by [`InputMessage`].
    ///
    /// See also: [`Message::edit`].
    ///
    /// # Note
    ///
    /// An empty message text ("") is filtered out (treated as `None`), to avoid the `RpcError 400: MESSAGE_EMPTY`
    /// error. And makes it possible to edit only the reply markup (buttons) without changing the text.
    ///
    /// # Examples
    ///
    /// ```
    /// # async fn f(
    /// #     peer: grammers_session::types::PeerRef,
    /// #     client: grammers_client::Client,
    /// # ) -> Result<(), Box<dyn std::error::Error>> {
    /// let old_message_id = 123;
    /// client.edit_message(peer, old_message_id, "New text message").await?;
    ///
    /// use grammers_client::message::{Button, InputMessage, ReplyMarkup};
    /// // Add a button to the message without editing it's text.
    /// client
    ///     .edit_message(
    ///         peer,
    ///         old_message_id,
    ///         InputMessage::new().reply_markup(ReplyMarkup::from_buttons_row(&[
    ///             Button::url("url", "https://example.com")
    ///         ]))
    ///     )
    ///     .await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn edit_message<C: Into<PeerRef>, M: Into<InputMessage>>(
        &self,
        peer: C,
        message_id: i32,
        new_message: M,
    ) -> Result<(), InvocationError> {
        let new_message = new_message.into();
        let entities = parse_mention_entities(self, new_message.entities).await;
        self.invoke(&tl::functions::messages::EditMessage {
            no_webpage: !new_message.link_preview,
            invert_media: new_message.invert_media,
            peer: peer.into().into(),
            id: message_id,
            message: Some(new_message.text).filter(|text| !text.is_empty()),
            media: new_message.media,
            reply_markup: new_message.reply_markup,
            entities,
            schedule_date: new_message.schedule_date,
            schedule_repeat_period: None,
            quick_reply_shortcut_id: None,
            rich_message: None,
        })
        .await?;

        Ok(())
    }

    /// Deletes up to 100 messages in a peer.
    ///
    /// <div class="warning">
    ///
    /// When deleting messages from small group peers or private conversations, this
    /// method cannot validate that the provided message IDs actually belong to the input peer due
    /// to the way Telegram's API works. Make sure to pass correct [`Message::id`]'s.
    ///
    /// </div>
    ///
    /// The messages are deleted for both ends.
    ///
    /// The amount of deleted messages is returned (it might be less than the amount of input
    /// message IDs if some of them were already missing). It is not possible to find out which
    /// messages were actually deleted, but if the request succeeds, none of the specified message
    /// IDs will appear in the message history from that point on.
    ///
    /// See also: [`Message::delete`].
    ///
    /// # Examples
    ///
    /// ```
    /// # async fn f(peer: grammers_session::types::PeerRef, client: grammers_client::Client) -> Result<(), Box<dyn std::error::Error>> {
    /// let message_ids = [123, 456, 789];
    ///
    /// // Careful, these messages will be gone after the method succeeds!
    /// client.delete_messages(peer, &message_ids).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn delete_messages<C: Into<PeerRef>>(
        &self,
        peer: C,
        message_ids: &[i32],
    ) -> Result<usize, InvocationError> {
        let peer = peer.into();
        let tl::enums::messages::AffectedMessages::Messages(affected) =
            if peer.id.kind() == PeerKind::Channel {
                self.invoke(&tl::functions::channels::DeleteMessages {
                    channel: peer.into(),
                    id: message_ids.to_vec(),
                })
                .await
            } else {
                self.invoke(&tl::functions::messages::DeleteMessages {
                    revoke: true,
                    id: message_ids.to_vec(),
                })
                .await
            }?;

        Ok(affected.pts_count as usize)
    }

    /// Forwards up to 100 messages from `source` into `destination`.
    ///
    /// For consistency with other methods, the peer upon which this request acts comes first
    /// (destination), and then the source peer.
    ///
    /// Returns the new forwarded messages in a list. Those messages that could not be forwarded
    /// will be `None`. The length of the resulting list is the same as the length of the input
    /// message IDs, and the indices from the list of IDs map to the indices in the result so
    /// you can find which messages were forwarded and which message they became.
    ///
    /// See also: [`Message::forward_to`].
    ///
    /// # Examples
    ///
    /// ```
    /// # async fn f(destination: grammers_session::types::PeerRef, source: grammers_session::types::PeerRef, client: grammers_client::Client) -> Result<(), Box<dyn std::error::Error>> {
    /// let message_ids = [123, 456, 789];
    ///
    /// let messages = client.forward_messages(destination, &message_ids, source).await?;
    /// let fwd_count = messages.into_iter().filter(Option::is_some).count();
    /// println!("Forwarded {} out of {} messages!", fwd_count, message_ids.len());
    /// # Ok(())
    /// # }
    /// ```
    pub async fn forward_messages<C: Into<PeerRef>, S: Into<PeerRef>>(
        &self,
        destination: C,
        message_ids: &[i32],
        source: S,
    ) -> Result<Vec<Option<Message>>, InvocationError> {
        self.forward_messages_to_topic(destination, None, message_ids, source)
            .await
    }

    /// Forward messages to a specific forum topic.
    pub async fn forward_messages_to_topic<C: Into<PeerRef>, S: Into<PeerRef>>(
        &self,
        destination: C,
        topic: Option<i32>,
        message_ids: &[i32],
        source: S,
    ) -> Result<Vec<Option<Message>>, InvocationError> {
        self.forward_messages_to_topic_with_ids(
            destination,
            topic,
            message_ids,
            source,
            &generate_random_ids(message_ids.len()),
        )
        .await
    }

    /// Forward using caller-owned retry IDs. Reuse the same IDs only for the
    /// same source messages and destination; no automatic retry is added here.
    pub async fn forward_messages_to_topic_with_ids<C: Into<PeerRef>, S: Into<PeerRef>>(
        &self,
        destination: C,
        topic: Option<i32>,
        message_ids: &[i32],
        source: S,
        random_ids: &[i64],
    ) -> Result<Vec<Option<Message>>, InvocationError> {
        let peer = destination.into();
        let request = forward_request(peer, topic, message_ids, source.into(), random_ids)?;
        let result = self.invoke(&request).await?;
        Ok(map_random_ids_to_messages(self, peer, &request.random_id, result).await?)
    }

    /// Gets the [`Message`] to which the input message is replying to.
    ///
    /// See also: [`Message::get_reply`].
    ///
    /// # Examples
    ///
    /// ```
    /// # async fn f(message: grammers_client::message::Message, client: grammers_client::Client) -> Result<(), Box<dyn std::error::Error>> {
    /// if let Some(reply) = client.get_reply_to_message(&message).await? {
    ///     println!("The reply said: {}", reply.text());
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn get_reply_to_message(
        &self,
        message: &Message,
    ) -> Result<Option<Message>, InvocationError> {
        /// Helper method to fetch a single message by its input message.
        async fn get_message(
            client: &Client,
            peer: PeerRef,
            id: tl::enums::InputMessage,
        ) -> Result<(tl::enums::messages::Messages, bool), InvocationError> {
            if peer.id.kind() == PeerKind::Channel {
                client
                    .invoke(&tl::functions::channels::GetMessages {
                        id: vec![id],
                        channel: peer.into(),
                    })
                    .await
                    .map(|res| (res, false))
            } else {
                client
                    .invoke(&tl::functions::messages::GetMessages { id: vec![id] })
                    .await
                    .map(|res| (res, true))
            }
        }

        // TODO shouldn't this method take in a message id anyway?
        let peer_id = message.peer_id();
        let peer = match peer_id.kind() {
            PeerKind::User | PeerKind::Chat => PeerRef {
                id: peer_id,
                auth: PeerAuth::default(), // unused, so no need to bother fetching it
            },
            PeerKind::Channel => message.peer_ref().await?.ok_or(InvocationError::Dropped(
                "could not obtain channel peer ref from message",
            ))?,
        };
        let reply_to_message_id = match message.reply_to_message_id() {
            Some(id) => id,
            None => return Ok(None),
        };

        let input_id =
            tl::enums::InputMessage::ReplyTo(tl::types::InputMessageReplyTo { id: message.id() });

        let (res, filter_req) = match get_message(self, peer, input_id).await {
            Ok(tup) => tup,
            Err(_) => {
                let input_id = tl::enums::InputMessage::Id(tl::types::InputMessageId {
                    id: reply_to_message_id,
                });
                get_message(self, peer, input_id).await?
            }
        };

        let (messages, users, chats) = unpack_messages(res);

        let peers = self.build_peer_map(users, chats).await;
        Ok(messages
            .into_iter()
            .map(|m| Message::from_raw(self, m, Some(peer), peers.handle()))
            .next()
            .filter(|m| !filter_req || m.peer_id() == message.peer_id()))
    }

    /// Iterate over the message history of a peer, from most recent to oldest.
    ///
    /// # Examples
    ///
    /// ```
    /// # async fn f(peer: grammers_session::types::PeerRef, client: grammers_client::Client) -> Result<(), Box<dyn std::error::Error>> {
    /// // Note we're setting a reasonable limit, or we'd print out ALL the messages in peer!
    /// let mut messages = client.iter_messages(peer).limit(100);
    ///
    /// while let Some(message) = messages.next().await? {
    ///     println!("{}", message.text());
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn iter_messages<C: Into<PeerRef>>(&self, peer: C) -> MessageIter {
        MessageIter::new(self, peer.into())
    }

    /// Iterate over the messages that match certain search criteria.
    ///
    /// This allows you to search by text within a peer or filter by media among other things.
    ///
    /// # Examples
    ///
    /// ```
    /// # async fn f(peer: grammers_session::types::PeerRef, client: grammers_client::Client) -> Result<(), Box<dyn std::error::Error>> {
    /// // Let's print all the people who think grammers is cool.
    /// let mut messages = client.search_messages(peer).query("grammers is cool");
    ///
    /// while let Some(message) = messages.next().await? {
    ///     let sender = message.sender().unwrap();
    ///     println!("{}", sender.name().unwrap_or(&sender.id().to_string()));
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn search_messages<C: Into<PeerRef>>(&self, peer: C) -> SearchIter {
        SearchIter::new(self, peer.into())
    }

    /// Iterate over the messages that match certain search criteria, without being restricted to
    /// searching in a specific peer. The downside is that this global search supports less filters.
    ///
    /// This allows you to search by text within a peer or filter by media among other things.
    ///
    /// # Examples
    ///
    /// ```
    /// # async fn f(client: grammers_client::Client) -> Result<(), Box<dyn std::error::Error>> {
    /// // Let's print all the peers were people think grammers is cool.
    /// let mut messages = client.search_all_messages().query("grammers is cool");
    ///
    /// while let Some(message) = messages.next().await? {
    ///     println!("{}", message.peer().unwrap().name().unwrap_or(&message.peer().unwrap().id().to_string()));
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn search_all_messages(&self) -> GlobalSearchIter {
        GlobalSearchIter::new(self)
    }

    /// Get up to 100 messages using their ID.
    ///
    /// Returns the new retrieved messages in a list. Those messages that could not be retrieved
    /// or do not belong to the input peer will be `None`. The length of the resulting list is the
    /// same as the length of the input message IDs, and the indices from the list of IDs map to
    /// the indices in the result so you can map them into the new list.
    ///
    /// # Examples
    ///
    /// ```
    /// # async fn f(peer: grammers_session::types::PeerRef, client: grammers_client::Client) -> Result<(), Box<dyn std::error::Error>> {
    /// let message_ids = [123, 456, 789];
    ///
    /// let messages = client.get_messages_by_id(peer, &message_ids).await?;
    /// let count = messages.into_iter().filter(Option::is_some).count();
    /// println!("{} out of {} messages were deleted!", message_ids.len() - count, message_ids.len());
    /// # Ok(())
    /// # }
    /// ```
    pub async fn get_messages_by_id<C: Into<PeerRef>>(
        &self,
        peer: C,
        message_ids: &[i32],
    ) -> Result<Vec<Option<Message>>, InvocationError> {
        let peer = peer.into();
        let id = message_ids
            .iter()
            .map(|&id| tl::enums::InputMessage::Id(tl::types::InputMessageId { id }))
            .collect();

        let result = if peer.id.kind() == PeerKind::Channel {
            self.invoke(&tl::functions::channels::GetMessages {
                channel: peer.into(),
                id,
            })
            .await
        } else {
            self.invoke(&tl::functions::messages::GetMessages { id })
                .await
        }?;

        let (messages, users, chats) = unpack_messages(result);

        let peers = self.build_peer_map(users, chats).await;
        let mut map = messages
            .into_iter()
            .map(|m| Message::from_raw(self, m, Some(peer), peers.handle()))
            .filter(|m| m.peer_id() == peer.id)
            .map(|m| (m.id(), m))
            .collect::<HashMap<_, _>>();

        Ok(message_ids.iter().map(|id| map.remove(id)).collect())
    }

    /// Fetch a page from one forum topic, resolving the peers returned with it.
    pub async fn get_forum_history(
        &self,
        peer: PeerRef,
        topic: i32,
        offset_id: i32,
        add_offset: i32,
        limit: i32,
    ) -> Result<Vec<Message>, InvocationError> {
        let response = self
            .invoke(&tl::functions::messages::GetReplies {
                peer: peer.into(),
                msg_id: topic,
                offset_id,
                offset_date: 0,
                add_offset,
                limit,
                max_id: i32::MAX,
                min_id: 0,
                hash: 0,
            })
            .await?;
        let (messages, users, chats) = unpack_messages(response);
        let peers = self.build_peer_map(users, chats).await;
        Ok(messages
            .into_iter()
            .filter(|message| !matches!(message, tl::enums::Message::Empty(_)))
            .map(|message| Message::from_raw(self, message, Some(peer), peers.handle()))
            .filter(|message| message.peer_id() == peer.id)
            .collect())
    }

    /// Get the latest pin from a peer.
    ///
    /// # Examples
    ///
    /// ```
    /// # async fn f(peer: grammers_session::types::PeerRef, client: grammers_client::Client) -> Result<(), Box<dyn std::error::Error>> {
    /// if let Some(message) = client.get_pinned_message(peer).await? {
    ///     println!("There is a message pinned: {}", message.text());
    /// } else {
    ///     println!("There are no messages pinned");
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn get_pinned_message<C: Into<PeerRef>>(
        &self,
        peer: C,
    ) -> Result<Option<Message>, InvocationError> {
        let peer = peer.into();
        // TODO return types::Message and print its text in the example
        let id = vec![tl::enums::InputMessage::Pinned];

        let result = if peer.id.kind() == PeerKind::Channel {
            self.invoke(&tl::functions::channels::GetMessages {
                channel: peer.into(),
                id,
            })
            .await
        } else {
            self.invoke(&tl::functions::messages::GetMessages { id })
                .await
        }?;

        let (messages, users, chats) = unpack_messages(result);

        let peers = self.build_peer_map(users, chats).await;
        Ok(messages
            .into_iter()
            .map(|m| Message::from_raw(self, m, Some(peer), peers.handle()))
            .find(|m| m.peer_id() == peer.id))
    }

    /// Pin a message in the peer. This will not notify any users.
    ///
    /// # Examples
    ///
    /// ```
    /// # async fn f(peer: grammers_session::types::PeerRef, client: grammers_client::Client) -> Result<(), Box<dyn std::error::Error>> {
    /// let message_id = 123;
    /// client.pin_message(peer, message_id).await?;
    /// # Ok(())
    /// # }
    /// ```
    // TODO return produced Option<service message>
    pub async fn pin_message<C: Into<PeerRef>>(
        &self,
        peer: C,
        message_id: i32,
    ) -> Result<(), InvocationError> {
        self.update_pinned(peer.into(), message_id, true).await
    }

    /// Unpin a message from the peer.
    ///
    /// # Examples
    ///
    /// ```
    /// # async fn f(peer: grammers_session::types::PeerRef, client: grammers_client::Client) -> Result<(), Box<dyn std::error::Error>> {
    /// let message_id = 123;
    /// client.unpin_message(peer, message_id).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn unpin_message<C: Into<PeerRef>>(
        &self,
        peer: C,
        message_id: i32,
    ) -> Result<(), InvocationError> {
        self.update_pinned(peer.into(), message_id, false).await
    }

    async fn update_pinned(
        &self,
        peer: PeerRef,
        id: i32,
        pin: bool,
    ) -> Result<(), InvocationError> {
        self.invoke(&tl::functions::messages::UpdatePinnedMessage {
            silent: true,
            unpin: !pin,
            pm_oneside: false,
            peer: peer.into(),
            id,
        })
        .await
        .map(drop)
    }

    /// Unpin all currently-pinned messages from the peer.
    ///
    /// # Examples
    ///
    /// ```
    /// # async fn f(peer: grammers_session::types::PeerRef, client: grammers_client::Client) -> Result<(), Box<dyn std::error::Error>> {
    /// client.unpin_all_messages(peer).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn unpin_all_messages<C: Into<PeerRef>>(
        &self,
        peer: C,
    ) -> Result<(), InvocationError> {
        self.invoke(&tl::functions::messages::UnpinAllMessages {
            peer: peer.into().into(),
            top_msg_id: None,
            saved_peer_id: None,
        })
        .await?;
        Ok(())
    }

    /// Send reaction.
    ///
    /// # Examples
    ///
    /// Via emoticon
    ///
    /// ```
    /// # async fn f(peer: grammers_session::types::PeerRef, client: grammers_client::Client) -> Result<(), Box<dyn std::error::Error>> {
    /// let message_id = 123;
    ///
    /// client.send_reactions(peer, message_id, "👍").await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Make animation big & Add to recent
    ///
    /// ```
    /// # async fn f(peer: grammers_session::types::PeerRef, client: grammers_client::Client) -> Result<(), Box<dyn std::error::Error>> {
    /// use grammers_client::message::InputReactions;
    ///
    /// let message_id = 123;
    /// let reactions = InputReactions::emoticon("🤯").big().add_to_recent();
    ///
    /// client.send_reactions(peer, message_id, reactions).await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Remove reactions
    ///
    /// ```
    /// # async fn f(peer: grammers_session::types::PeerRef, client: grammers_client::Client) -> Result<(), Box<dyn std::error::Error>> {
    /// use grammers_client::message::InputReactions;
    ///
    /// let message_id = 123;
    ///
    /// client.send_reactions(peer, message_id, InputReactions::remove()).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn send_reactions<C: Into<PeerRef>, R: Into<InputReactions>>(
        &self,
        peer: C,
        message_id: i32,
        reactions: R,
    ) -> Result<(), InvocationError> {
        let reactions = reactions.into();

        self.invoke(&tl::functions::messages::SendReaction {
            big: reactions.big,
            add_to_recent: reactions.add_to_recent,
            peer: peer.into().into(),
            msg_id: message_id,
            reaction: Some(reactions.reactions),
        })
        .await?;

        Ok(())
    }

    /// Convert `InputMedia` to [`Media`].
    pub async fn upload_media<P: Into<PeerRef>, M: Into<tl::enums::InputMedia>>(
        &self,
        peer: P,
        input_media: M,
    ) -> Result<Option<Media>, InvocationError> {
        let media = self
            .invoke(&tl::functions::messages::UploadMedia {
                business_connection_id: None,
                peer: peer.into().into(),
                media: input_media.into(),
            })
            .await?;
        Ok(Media::from_raw(media))
    }
}

#[cfg(test)]
mod pagination_tests {
    use super::*;

    #[test]
    fn forwarding_request_retains_retry_ids_topic_and_source_without_bypassing_restrictions() {
        let source = PeerRef {
            id: PeerId::chat(12).unwrap(),
            auth: PeerAuth::default(),
        };
        let destination = PeerRef {
            id: PeerId::chat(13).unwrap(),
            auth: PeerAuth::default(),
        };
        for _ in 0..2 {
            let request =
                forward_request(destination, Some(42), &[7, 8], source, &[i64::MIN, 921]).unwrap();
            assert_eq!(request.random_id, [i64::MIN, 921]);
            assert_eq!(request.id, [7, 8]);
            assert_eq!(request.from_peer, source.into());
            assert_eq!(request.to_peer, destination.into());
            assert_eq!(request.top_msg_id, Some(42));
            assert!(
                !request.from_ephemeral
                    && !request.drop_author
                    && !request.drop_media_captions
                    && !request.allow_paid_floodskip
            );
            assert!(request.allow_paid_stars.is_none());
        }
        assert!(
            forward_request(destination, Some(1), &[7], source, &[3])
                .unwrap()
                .top_msg_id
                .is_none()
        );
        assert!(forward_request(destination, None, &[7, 8], source, &[3, 3]).is_err());
        for ids in [vec![], vec![0], vec![3, 3]] {
            assert!(forward_request(destination, None, &[7], source, &ids).is_err());
        }
    }

    #[test]
    fn album_retry_ids_follow_their_items_after_filtering() {
        let media = || InputMedia::new().photo_url("https://example.invalid/sample.jpg");
        let mut album = vec![
            media().random_id(10),
            InputMedia::new().random_id(20),
            media().random_id(30),
        ];
        retain_album_media(&mut album).unwrap();
        assert_eq!(album_random_ids(&album), [10, 30]);
        assert_eq!(album_random_ids(&album), [10, 30]);
        let fresh = album_random_ids(&[media(), media()]);
        assert_eq!(fresh.len(), 2);
        assert_ne!(fresh[0], fresh[1]);
    }

    #[test]
    fn a_forum_album_with_a_missing_item_is_never_sent_to_general() {
        let media = || InputMedia::new().photo_url("https://example.invalid/sample.jpg");
        let mut missing_first = vec![InputMedia::new().forum_topic(Some(42)), media()];
        assert!(retain_album_media(&mut missing_first).is_err());
        let mut missing_later = vec![media().forum_topic(Some(42)), InputMedia::new()];
        assert!(retain_album_media(&mut missing_later).is_err());
        let mut general = vec![InputMedia::new().forum_topic(Some(1)), media()];
        assert!(retain_album_media(&mut general).is_err());

        let mut ordinary = vec![InputMedia::new(), media()];
        assert!(retain_album_media(&mut ordinary).is_ok());
        assert_eq!(ordinary.len(), 1);
        let mut complete = vec![media().forum_topic(Some(42)), media()];
        assert!(retain_album_media(&mut complete).is_ok());
        assert_eq!(complete.len(), 2);
        assert_eq!(complete[0].forum_topic, Some(42));
    }

    #[test]
    fn forum_reply_headers_distinguish_general_root_and_nested_replies() {
        assert!(input_forum_reply(None, Some(1)).is_none());
        let header = |reply, topic| {
            let tl::enums::InputReplyTo::Message(header) = input_forum_reply(reply, topic).unwrap()
            else {
                unreachable!()
            };
            (header.reply_to_msg_id, header.top_msg_id)
        };
        assert_eq!(header(None, Some(42)), (42, None));
        assert_eq!(header(Some(42), Some(42)), (42, None));
        assert_eq!(header(Some(48), Some(42)), (48, Some(42)));
        assert_eq!(header(Some(11), Some(1)), (11, None));
        assert_eq!(header(Some(11), None), (11, None));
    }

    #[test]
    fn global_search_continues_after_a_short_page_with_low_chat_local_ids() {
        let page = [tl::types::MessageEmpty {
            id: 1,
            peer_id: None,
        }
        .into()];
        assert!(!is_last_message_page(&page, 100, false, false));
        assert!(is_last_message_page(&[], 100, false, false));
    }

    #[test]
    fn scoped_history_keeps_its_existing_end_condition() {
        let page = [tl::types::MessageEmpty {
            id: 1,
            peer_id: None,
        }
        .into()];
        assert!(is_last_message_page(&page, 100, false, true));
        assert!(!is_last_message_page(&page, 100, true, true));
    }
}
