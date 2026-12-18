use super::*;
use crate::model::{Conversation, PinPage, contact_name};

impl Telegram {
    pub async fn add_contact(&self, id: i64, first: String, last: String) -> Result<()> {
        let (first_name, last_name) = contact_name(&first, &last)?;
        let peer = self.peer(id).await?;
        ensure!(
            peer.id.kind() == PeerKind::User && peer.id.bare_id() == Some(id),
            "Неверный контакт"
        );
        let enums::users::UserFull::Full(full) = self
            .client
            .invoke(&grammers_client::tl::functions::users::GetFullUser { id: peer.into() })
            .await?;
        let enums::UserFull::Full(details) = full.full_user;
        let available = full.users.iter().any(|raw| match raw {
            enums::User::User(user) => {
                user.id == id && !user.bot && !user.deleted && !user.is_self && !user.contact
            }
            _ => false,
        });
        ensure!(
            details.id == id && available,
            "Пользователь уже добавлен или недоступен"
        );
        self.client
            .invoke(&grammers_client::tl::functions::contacts::AddContact {
                id: peer.into(),
                first_name,
                last_name,
                phone: String::new(),
                add_phone_privacy_exception: false,
                note: None,
            })
            .await?;
        self.contacts_revision.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    pub async fn pins(&self, target: Conversation, before: i32) -> Result<PinPage> {
        let peer = self.peer(target.chat).await?;
        let result = self
            .client
            .invoke(&grammers_client::tl::functions::messages::Search {
                peer: peer.into(),
                q: String::new(),
                from_id: None,
                saved_peer_id: None,
                saved_reaction: None,
                top_msg_id: target.topic,
                filter: enums::MessagesFilter::InputMessagesFilterPinned,
                min_date: 0,
                max_date: 0,
                offset_id: before,
                add_offset: 0,
                limit: 50,
                max_id: 0,
                min_id: 0,
                hash: 0,
            })
            .await?;
        use enums::messages::Messages;
        let rows = match result {
            Messages::Messages(m) => m.messages,
            Messages::Slice(m) => m.messages,
            Messages::ChannelMessages(m) => m.messages,
            Messages::NotModified(_) => return Ok(PinPage::default()),
        };
        Ok(pin_page(rows, target, before))
    }
}
pub(super) fn pin_page(
    messages: Vec<enums::Message>,
    target: Conversation,
    before: i32,
) -> PinPage {
    let next = (messages.len() >= 50)
        .then(|| {
            messages
                .iter()
                .map(|m| m.id())
                .filter(|id| *id > 0 && (before == 0 || *id < before))
                .min()
        })
        .flatten();
    let mut rows = Vec::new();
    for raw in messages {
        let enums::Message::Message(m) = &raw else {
            continue;
        };
        if m.id <= 0
            || (before != 0 && m.id >= before)
            || raw_peer_id(&m.peer_id).and_then(PeerId::bot_api_dialog_id) != Some(target.chat)
            || target.topic.is_some_and(|topic| {
                m.id != topic && forum_topics::message_topic(&raw).unwrap_or(1) != topic
            })
        {
            continue;
        }
        rows.push((m.id, pin_text(m)));
    }
    PinPage { rows, next }
}

// Pin captions are part of the current chat. A retention period or a forwarding
// restriction does not make an accessible message a self-destructing attachment.
fn pin_text(m: &types::Message) -> String {
    use enums::MessageMedia as M;
    let media = m.media.as_ref();
    if matches!(media,Some(M::Photo(p)) if p.ttl_seconds.is_some())
        || matches!(media,Some(M::Document(d)) if d.ttl_seconds.is_some())
    {
        return "Вложение с таймером".into();
    }
    let text = quote_preview(&m.message, m.entities.as_deref().unwrap_or_default());
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if !clean.is_empty() {
        return clean.chars().take(500).collect();
    }
    match media {
        Some(M::Photo(_)) => "Фото".into(),
        Some(M::Poll(p)) => {
            let enums::Poll::Poll(poll) = &p.poll;
            poll_question(&poll.question)
        }
        Some(raw) => attachment_from_raw(raw, m.id)
            .map(|(media, name)| playable_media(&media).map_or(name, |kind| kind.title().into()))
            .unwrap_or_else(|| "Вложение".into()),
        None => "Закреплённое сообщение".into(),
    }
}
