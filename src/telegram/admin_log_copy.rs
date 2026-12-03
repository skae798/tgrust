use grammers_client::tl::Serializable;

use super::{InputMessage, enums, raw_peer_id};
use crate::model::{Conversation, DeletedTextCopy};

pub(super) fn deleted_text_copy(
    chat: i64,
    event: i64,
    message: &enums::Message,
    name: &impl Fn(Option<super::PeerId>) -> Option<String>,
) -> Option<DeletedTextCopy> {
    let enums::Message::Message(message) = message else {
        return None;
    };
    if event <= 0
        || event == i64::MAX
        || message.id <= 0
        || message.noforwards
        || message.ttl_period.is_some()
        || message.rich_message.is_some()
        || !matches!(message.media, None | Some(enums::MessageMedia::Empty))
        || message.message.trim().is_empty()
        || message.message.chars().count() > 4096
        || raw_peer_id(&message.peer_id)?.bot_api_dialog_id()? != chat
    {
        return None;
    }
    let entities = message.entities.clone().unwrap_or_default();
    if entities.len() > 1000 {
        return None;
    }
    let serialized = entities.to_bytes();
    if serialized.len() > 64 * 1024 {
        return None;
    }
    let raw: enums::Message = message.clone().into();
    let attribution = super::admin_log::message_subject(&raw, name);
    let text = format!("{}\n\n{attribution}", message.message);
    // Appending attribution leaves all original UTF-16 entity offsets intact.
    // Never truncate the original message to make room for its author.
    if text.chars().count() > 4096 {
        return None;
    }
    Some(DeletedTextCopy {
        original_sender: super::admin_log::message_sender(message)
            .and_then(super::PeerId::bot_api_dialog_id),
        target: Conversation {
            chat,
            topic: super::forum_topics::message_topic(&raw),
        },
        event,
        message: message.id,
        date: message.date,
        preview: crate::model::redact_spoilers(
            &text,
            &super::incoming_styles(&message.message, &entities),
        )
        .into_owned(),
        text,
        entities: serialized,
    })
}

fn source_query(
    channel: enums::InputChannel,
    source: &DeletedTextCopy,
) -> anyhow::Result<grammers_client::tl::functions::channels::GetAdminLog> {
    anyhow::ensure!(
        source.event > 0 && source.event < i64::MAX && source.message > 0,
        "Некорректный источник копии"
    );
    Ok(grammers_client::tl::functions::channels::GetAdminLog {
        channel,
        q: String::new(),
        events_filter: None,
        admins: None,
        max_id: source.event + 1,
        min_id: source.event - 1,
        limit: 3,
    })
}

fn verify_source(
    source: &DeletedTextCopy,
    events: &[enums::ChannelAdminLogEvent],
    name: &impl Fn(Option<super::PeerId>) -> Option<String>,
) -> anyhow::Result<()> {
    let current = events
        .iter()
        .find_map(|enums::ChannelAdminLogEvent::Event(event)| {
            if event.id != source.event {
                return None;
            }
            let enums::ChannelAdminLogEventAction::DeleteMessage(value) = &event.action else {
                return None;
            };
            deleted_text_copy(source.target.chat, event.id, &value.message, name)
        });
    anyhow::ensure!(
        current.as_ref() == Some(source),
        "Удалённое сообщение изменилось или больше недоступно. Обновите журнал"
    );
    Ok(())
}

impl super::Telegram {
    async fn checked_deleted_text(
        &self,
        source: &DeletedTextCopy,
    ) -> anyhow::Result<super::PeerRef> {
        use anyhow::Context;
        let peer = self.peer(source.target.chat).await?;
        anyhow::ensure!(
            peer.id.kind() == super::PeerKind::Channel,
            "Копия доступна только из журнала канала или супергруппы"
        );
        let query = source_query(peer.into(), source)?;
        let full = self.full_chat(peer).await?;
        let current = full
            .chats
            .into_iter()
            .map(|chat| super::Peer::from_raw(&self.client, chat))
            .find(|current| current.id() == peer.id)
            .context("Чат больше недоступен")?;
        let profile = super::peer_profile_view(&current)?;
        anyhow::ensure!(
            profile.can_read_admin_log && super::can_write_chat(&current),
            "Нет прав для отправки копии в этот чат"
        );
        if let Some(topic) = source.target.topic {
            let topic = self.forum_topic(source.target.chat, topic).await?;
            anyhow::ensure!(!topic.closed, "Исходная тема закрыта");
        }
        let enums::channels::AdminLogResults::Results(page) = self.client.invoke(&query).await?;
        let peers = self.peers_from_entities(page.users, page.chats);
        let lookup = |id: Option<super::PeerId>| Some(super::peer_author(peers.get(&id?)?)?.name);
        verify_source(source, &page.events, &lookup)?;
        // Preserve references needed by mention-name entities in the copied text.
        let mut references = std::collections::HashMap::new();
        for (id, author) in peers {
            if let Some(id) = id.bot_api_dialog_id()
                && let Ok(Some(reference)) = author.to_ref().await
            {
                references.insert(id, reference);
            }
        }
        self.peers.write().await.extend(references);
        Ok(peer)
    }

    pub async fn prepare_deleted_text_copy(&self, source: DeletedTextCopy) -> anyhow::Result<()> {
        self.checked_deleted_text(&source).await?;
        Ok(())
    }

    pub async fn send_deleted_text_copy(
        &self,
        source: DeletedTextCopy,
        random_id: i64,
    ) -> anyhow::Result<Vec<crate::model::Message>> {
        use grammers_client::tl::{Deserializable, types};
        anyhow::ensure!(random_id != 0, "Отсутствует идентификатор копии");
        let peer = self.checked_deleted_text(&source).await?;
        let mut entities = Vec::<enums::MessageEntity>::from_bytes(&source.entities)?;
        for entity in &mut entities {
            if let enums::MessageEntity::MentionName(mention) = entity {
                let reference = self.peer(mention.user_id).await?;
                *entity = types::InputMessageEntityMentionName {
                    offset: mention.offset,
                    length: mention.length,
                    user_id: reference.into(),
                }
                .into();
            }
        }
        let own = self.self_id().await?;
        let profile = self.profile().await;
        let input = InputMessage::new()
            .text(source.text)
            .fmt_entities(entities)
            .forum_topic(source.target.topic)
            .clear_draft(false)
            .link_preview(false)
            .random_id(random_id);
        let sent = match self.client.send_message(peer, input).await {
            Ok(sent) => sent,
            Err(super::InvocationError::Rpc(error)) if error.name == "RANDOM_ID_DUPLICATE" => {
                return Ok(Vec::new());
            }
            Err(error) => return Err(error.into()),
        };
        let mut message = self.message_view(&sent, own, profile.as_deref());
        message.topic = source.target.topic;
        Ok(vec![message])
    }
}

#[cfg(test)]
mod tests {
    use super::super::PeerId;
    use super::*;
    use grammers_client::tl::{Deserializable, Serializable, types};

    fn name(_: Option<PeerId>) -> Option<String> {
        Some("Мария".into())
    }

    fn deleted_text_copy(
        chat: i64,
        event: i64,
        message: &enums::Message,
    ) -> Option<DeletedTextCopy> {
        super::deleted_text_copy(chat, event, message, &name)
    }

    fn verify_source(
        source: &DeletedTextCopy,
        events: &[enums::ChannelAdminLogEvent],
    ) -> anyhow::Result<()> {
        super::verify_source(source, events, &name)
    }

    fn message() -> types::Message {
        let mut bytes = Vec::new();
        let mut write = |chunk: &[u8]| bytes.extend_from_slice(chunk);
        0u32.serialize(&mut write);
        0u32.serialize(&mut write);
        10i32.serialize(&mut write);
        enums::Peer::from(types::PeerChannel { channel_id: 100 }).serialize(&mut write);
        1_800_000_000i32.serialize(&mut write);
        "Вымышленный текст".to_owned().serialize(&mut write);
        let mut message = types::Message::from_bytes(&bytes).unwrap();
        message.from_id = Some(types::PeerUser { user_id: 7 }.into());
        message
    }

    fn chat() -> i64 {
        PeerId::channel(100).unwrap().bot_api_dialog_id().unwrap()
    }

    #[test]
    fn available_deleted_text_keeps_the_exact_source_and_formatting() {
        let mut original = message();
        original.entities = Some(vec![
            types::MessageEntityBold {
                offset: 0,
                length: 11,
            }
            .into(),
        ]);
        let copy = deleted_text_copy(chat(), 50, &original.clone().into())
            .expect("A deleted ordinary text should offer a new copy");
        assert_eq!(copy.target.chat, chat());
        assert_eq!(copy.target.topic, None);
        assert_eq!(
            (copy.event, copy.message, copy.date),
            (50, 10, original.date)
        );
        assert_eq!(
            copy.text,
            format!("{}\n\nАвтор сообщения: Мария", original.message)
        );
        assert_eq!(copy.entities, original.entities.unwrap().to_bytes());
    }

    #[test]
    fn attribution_keeps_original_identity_signature_and_utf16_entities() {
        let mut original = message();
        original.message = "🎬 секрет".into();
        original.entities = Some(vec![
            types::MessageEntitySpoiler {
                offset: 3,
                length: 6,
            }
            .into(),
        ]);
        let source = deleted_text_copy(chat(), 50, &original.clone().into()).unwrap();
        assert_eq!(source.original_sender, Some(7));
        assert_eq!(source.preview, "🎬 ▰▰▰\n\nАвтор сообщения: Мария");
        assert_eq!(
            source.entities,
            original.entities.clone().unwrap().to_bytes()
        );
        let mut changed = original.clone();
        changed.from_id = Some(types::PeerUser { user_id: 8 }.into());
        // Equal display names must not hide a changed source author.
        assert_ne!(
            source,
            deleted_text_copy(chat(), 50, &changed.into()).unwrap()
        );
        original.from_id = None;
        original.post = true;
        original.post_author = Some("Редактор".into());
        let channel_copy =
            super::deleted_text_copy(chat(), 50, &original.into(), &|_| Some("Демоканал".into()))
                .unwrap();
        assert_eq!(channel_copy.original_sender, Some(chat()));
        assert!(
            channel_copy
                .text
                .ends_with("Автор сообщения: Демоканал · Подпись: Редактор")
        );
    }

    #[test]
    fn unavailable_author_is_explicit_and_long_text_is_never_truncated() {
        let mut original = message();
        let copy =
            super::deleted_text_copy(chat(), 50, &original.clone().into(), &|_| None).unwrap();
        assert!(
            copy.text
                .ends_with("Автор сообщения: Недоступный пользователь (ID 7)")
        );
        original.from_id = None;
        let copy = deleted_text_copy(chat(), 50, &original.clone().into()).unwrap();
        assert!(copy.text.ends_with("Автор сообщения: недоступен"));
        original.message = "a".repeat(4096);
        assert!(deleted_text_copy(chat(), 50, &original.into()).is_none());
    }

    #[test]
    fn only_the_source_chat_can_offer_its_deleted_text() {
        let original: enums::Message = message().into();
        assert!(deleted_text_copy(chat(), 50, &original).is_some());
        assert!(deleted_text_copy(123, 50, &original).is_none());
        assert!(deleted_text_copy(chat(), 0, &original).is_none());
    }
    #[test]
    fn timed_protected_media_and_empty_sources_never_offer_a_text_copy() {
        let original = message();
        for field in 0..4 {
            let mut changed = original.clone();
            match field {
                0 => changed.noforwards = true,
                1 => changed.ttl_period = Some(30),
                2 => {
                    changed.media = Some(
                        types::MessageMediaPhoto {
                            spoiler: false,
                            live_photo: false,
                            photo: None,
                            ttl_seconds: Some(10),
                            video: None,
                        }
                        .into(),
                    )
                }
                3 => changed.message.clear(),
                _ => unreachable!(),
            }
            assert!(deleted_text_copy(chat(), 50, &changed.into()).is_none());
        }
    }

    #[test]
    fn copy_preview_redacts_spoilers_while_the_frozen_source_retains_entities() {
        let mut original = message();
        original.message = "Видно секрет".into();
        original.entities = Some(vec![
            types::MessageEntitySpoiler {
                offset: 6,
                length: 6,
            }
            .into(),
        ]);
        let copy = deleted_text_copy(chat(), 50, &original.clone().into()).unwrap();
        assert_eq!(copy.preview, "Видно ▰▰▰\n\nАвтор сообщения: Мария");
        assert_eq!(
            copy.text,
            format!("{}\n\nАвтор сообщения: Мария", original.message)
        );
        let mut changed = original;
        changed.entities = Some(vec![
            types::MessageEntityBold {
                offset: 6,
                length: 6,
            }
            .into(),
        ]);
        assert_ne!(
            copy,
            deleted_text_copy(chat(), 50, &changed.into()).unwrap()
        );
    }

    #[test]
    fn source_query_bounds_the_exact_event_without_overflow() {
        let mut source = deleted_text_copy(chat(), 50, &message().into()).unwrap();
        let channel = || {
            enums::InputChannel::from(types::InputChannel {
                channel_id: 100,
                access_hash: 7,
            })
        };
        let query = source_query(channel(), &source).unwrap();
        assert_eq!((query.max_id, query.min_id, query.limit), (51, 49, 3));
        for id in [0, -1, i64::MAX] {
            source.event = id;
            assert!(source_query(channel(), &source).is_err());
        }
    }

    #[test]
    fn fresh_event_must_retain_the_confirmed_source_and_content_rules() {
        let original = message();
        let source = deleted_text_copy(chat(), 50, &original.clone().into()).unwrap();
        let event = |id, message: types::Message| {
            types::ChannelAdminLogEvent {
                id,
                date: source.date,
                user_id: 1,
                action: types::ChannelAdminLogEventActionDeleteMessage {
                    message: message.into(),
                }
                .into(),
            }
            .into()
        };
        assert!(verify_source(&source, &[event(50, original.clone())]).is_ok());
        assert!(verify_source(&source, &[event(49, original.clone())]).is_err());
        assert!(verify_source(&source, &[]).is_err());
        let mut changed = original.clone();
        changed.message.push('!');
        assert!(verify_source(&source, &[event(50, changed)]).is_err());
        let mut changed = original.clone();
        changed.from_id = Some(types::PeerUser { user_id: 8 }.into());
        assert!(verify_source(&source, &[event(50, changed)]).is_err());
        let mut changed = original;
        changed.noforwards = true;
        assert!(verify_source(&source, &[event(50, changed)]).is_err());
    }

    #[test]
    fn confirmation_preview_keeps_the_complete_available_text() {
        let mut original = message();
        original.message = "Длинный текст ".repeat(200);
        let copy = deleted_text_copy(chat(), 50, &original.clone().into()).unwrap();
        assert_eq!(
            copy.preview,
            format!("{}\n\nАвтор сообщения: Мария", original.message)
        );
    }

    #[test]
    fn a_forum_source_keeps_its_topic_without_recreating_the_deleted_reply() {
        let mut original = message();
        let mut header = types::MessageReplyHeader {
            reply_to_scheduled: false,
            forum_topic: true,
            quote: false,
            reply_to_ephemeral: false,
            reply_to_msg_id: Some(8),
            reply_to_peer_id: None,
            reply_from: None,
            reply_media: None,
            reply_to_top_id: Some(3),
            quote_text: None,
            quote_entities: None,
            quote_offset: None,
            todo_item_id: None,
            poll_option: None,
            quote_rich: None,
        };
        original.reply_to = Some(header.clone().into());
        let source = deleted_text_copy(chat(), 50, &original.clone().into()).unwrap();
        assert_eq!(source.target.topic, Some(3));
        assert_ne!(source.target.topic, Some(8));
        header.forum_topic = false;
        original.reply_to = Some(header.into());
        assert_eq!(
            deleted_text_copy(chat(), 50, &original.into())
                .unwrap()
                .target
                .topic,
            None
        );
    }
}
