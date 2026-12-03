use super::{Peer, PeerId, Telegram, enums, types};
use crate::model::{Conversation, PeerProfile};
use anyhow::{Context, Result, ensure};

fn channel_can_delete(chat: &types::Channel) -> bool {
    !chat.left && !chat.min && (chat.creator || has_delete_right(&chat.admin_rights))
}

fn has_delete_right(rights: &Option<enums::ChatAdminRights>) -> bool {
    rights
        .as_ref()
        .is_some_and(|enums::ChatAdminRights::Rights(rights)| rights.delete_messages)
}

pub(super) fn can_delete_others(chat: &enums::Chat) -> bool {
    match chat {
        enums::Chat::Channel(chat) => channel_can_delete(chat),
        enums::Chat::Chat(chat) => {
            !chat.left
                && !chat.deactivated
                && chat.migrated_to.is_none()
                && (chat.creator || has_delete_right(&chat.admin_rights))
        }
        _ => false,
    }
}

pub(super) fn peer_can_delete_others(peer: &Peer) -> bool {
    match peer {
        Peer::Group(group) => can_delete_others(&group.raw),
        Peer::Channel(channel) => channel_can_delete(&channel.raw),
        _ => false,
    }
}

pub(super) fn can_moderate_sender(message: &super::TelegramMessage, own: Option<PeerId>) -> bool {
    let Some(sender) = message
        .sender_id()
        .filter(|sender| sender.kind() == super::PeerKind::User)
    else {
        return false;
    };
    if message.outgoing() || Some(sender) == own || sender == PeerId::self_user() {
        return false;
    }
    let Some(Peer::Group(group)) = message.peer() else {
        return false;
    };
    let enums::Chat::Channel(channel) = &group.raw else {
        return false;
    };
    channel_can_moderate(channel)
}

fn channel_can_moderate(channel: &types::Channel) -> bool {
    channel.megagroup
        && !channel.broadcast
        && !channel.monoforum
        && !channel.left
        && !channel.min
        && (channel.creator
            || channel
                .admin_rights
                .as_ref()
                .is_some_and(|enums::ChatAdminRights::Rights(rights)| rights.ban_users))
}

fn sender_input(
    target: Conversation,
    message: i32,
    sender: i64,
    raw: &enums::Message,
    peer: super::PeerRef,
) -> Result<enums::InputUser> {
    let enums::Message::Message(raw) = raw else {
        anyhow::bail!("Отправитель недоступен");
    };
    ensure!(
        sender > 0
            && message > 0
            && raw.id == message
            && super::raw_peer_id(&raw.peer_id) == Some(peer.id)
            && super::raw_peer_id(&raw.peer_id).and_then(PeerId::bot_api_dialog_id)
                == Some(target.chat)
            && raw.from_id.as_ref().and_then(super::raw_peer_id) == PeerId::user(sender),
        "Отправитель сообщения изменился"
    );
    ensure!(
        target.topic.is_none_or(
            |topic| super::forum_topics::message_topic(&raw.clone().into())
                .unwrap_or(crate::model::GENERAL_TOPIC)
                == topic
        ),
        "Сообщение относится к другой теме"
    );
    Ok(types::InputUserFromMessage {
        peer: peer.into(),
        msg_id: message,
        user_id: sender,
    }
    .into())
}

impl Telegram {
    pub async fn message_sender_profile(
        &self,
        target: Conversation,
        id: i32,
        sender: i64,
    ) -> Result<PeerProfile> {
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            let peer = self.peer(target.chat).await?;
            let message = self
                .message_by_id(peer, id)
                .await?
                .context("Сообщение больше недоступно")?;
            let input = sender_input(target, id, sender, &message.raw, peer)?;
            let enums::users::UserFull::Full(result) = self
                .client
                .invoke(&grammers_client::tl::functions::users::GetFullUser { id: input })
                .await?;
            let profile = self.user_profile_result(sender, result.clone())?;
            if let Some(raw) = result.users.into_iter().find(|raw| raw.id() == sender) {
                let user = grammers_client::peer::User::from_raw(&self.client, raw);
                if let Some(reference) = user.to_ref().await.map_err(anyhow::Error::from_boxed)? {
                    self.peers.write().await.insert(sender, reference);
                }
            }
            Ok(profile)
        })
        .await
        .context("Загрузка профиля заняла слишком много времени")?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grammers_client::tl::{Deserializable, Serializable};

    fn channel() -> types::Channel {
        let mut bytes = Vec::new();
        let mut write = |chunk: &[u8]| bytes.extend_from_slice(chunk);
        0u32.serialize(&mut write);
        0u32.serialize(&mut write);
        100i64.serialize(&mut write);
        "Вымышленная группа".to_owned().serialize(&mut write);
        enums::ChatPhoto::Empty.serialize(&mut write);
        1_800_000_000i32.serialize(&mut write);
        types::Channel::from_bytes(&bytes).unwrap()
    }

    fn basic() -> types::Chat {
        let mut bytes = Vec::new();
        let mut write = |chunk: &[u8]| bytes.extend_from_slice(chunk);
        0u32.serialize(&mut write);
        100i64.serialize(&mut write);
        "Вымышленная группа".to_owned().serialize(&mut write);
        enums::ChatPhoto::Empty.serialize(&mut write);
        3i32.serialize(&mut write);
        1_800_000_000i32.serialize(&mut write);
        1i32.serialize(&mut write);
        types::Chat::from_bytes(&bytes).unwrap()
    }

    #[test]
    fn incoming_deletion_requires_delete_rights_or_ownership_in_a_current_chat() {
        let mut channel = channel();
        channel.megagroup = true;
        assert!(!can_delete_others(&channel.clone().into()));
        let rights = types::ChatAdminRights::from_bytes(&[0; 4]).unwrap();
        channel.admin_rights = Some(rights.clone().into());
        assert!(!can_delete_others(&channel.clone().into()));
        let mut deleting = rights.clone();
        deleting.delete_messages = true;
        channel.admin_rights = Some(deleting.clone().into());
        assert!(can_delete_others(&channel.clone().into()));
        channel.admin_rights = Some(rights.into());
        assert!(!can_delete_others(&channel.clone().into()));
        channel.creator = true;
        assert!(can_delete_others(&channel.clone().into()));
        channel.left = true;
        assert!(!can_delete_others(&channel.clone().into()));
        channel.left = false;
        channel.min = true;
        assert!(!can_delete_others(&channel.into()));
        let mut basic = basic();
        assert!(!can_delete_others(&basic.clone().into()));
        basic.admin_rights = Some(deleting.into());
        assert!(can_delete_others(&basic.clone().into()));
        basic.deactivated = true;
        assert!(!can_delete_others(&basic.into()));
        assert!(!can_delete_others(&types::ChatEmpty { id: 100 }.into()));
    }

    #[test]
    fn muting_and_banning_use_ban_rights_independently_of_message_deletion() {
        let mut channel = channel();
        channel.megagroup = true;
        assert!(!channel_can_moderate(&channel));
        let mut rights = types::ChatAdminRights::from_bytes(&[0; 4]).unwrap();
        rights.ban_users = true;
        channel.admin_rights = Some(rights.into());
        assert!(channel_can_moderate(&channel));
        assert!(!can_delete_others(&channel.clone().into()));
        channel.left = true;
        assert!(!channel_can_moderate(&channel));
        channel.left = false;
        channel.broadcast = true;
        assert!(!channel_can_moderate(&channel));
        channel.broadcast = false;
        channel.monoforum = true;
        assert!(!channel_can_moderate(&channel));
    }

    #[test]
    fn sender_profile_request_uses_original_message_and_rejects_replaced_authors() {
        let mut bytes = Vec::new();
        let mut write = |chunk: &[u8]| bytes.extend_from_slice(chunk);
        0u32.serialize(&mut write);
        0u32.serialize(&mut write);
        10i32.serialize(&mut write);
        enums::Peer::from(types::PeerChannel { channel_id: 100 }).serialize(&mut write);
        1_800_000_000i32.serialize(&mut write);
        "Вымышленный текст".to_owned().serialize(&mut write);
        let mut raw = types::Message::from_bytes(&bytes).unwrap();
        raw.from_id = Some(types::PeerUser { user_id: 7 }.into());
        let peer = super::super::PeerRef {
            id: PeerId::channel(100).unwrap(),
            auth: Default::default(),
        };
        let target: Conversation = peer.id.bot_api_dialog_id().unwrap().into();
        let input = sender_input(target, 10, 7, &raw.clone().into(), peer).unwrap();
        let enums::InputUser::FromMessage(input) = input else {
            panic!("Expected source-bound reference")
        };
        assert_eq!((input.msg_id, input.user_id), (10, 7));
        assert!(sender_input(target, 10, 8, &raw.clone().into(), peer).is_err());
        assert!(sender_input(target, 9, 7, &raw.clone().into(), peer).is_err());
        assert!(sender_input(123.into(), 10, 7, &raw.clone().into(), peer).is_err());
        assert!(
            sender_input(
                Conversation {
                    topic: Some(8),
                    ..target
                },
                10,
                7,
                &raw.clone().into(),
                peer
            )
            .is_err()
        );
        raw.from_id = Some(types::PeerChannel { channel_id: 100 }.into());
        assert!(sender_input(target, 10, 7, &raw.into(), peer).is_err());
    }
}
