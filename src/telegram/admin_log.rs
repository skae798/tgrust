use super::Media;
use super::{
    PeerId, PeerKind, Telegram, channel_member, enums, model_admin_rights, peer_author,
    poll_question, quote_preview, raw_peer_id, types,
};
use crate::model::{
    ADMIN_LOG_PAGE_SIZE, AdminLogActor, AdminLogEntry, AdminLogFilter, AdminLogPage, AdminLogQuery,
    AdminRight, MemberRole,
};
use anyhow::{Result, ensure};
use grammers_client::tl::functions::channels::GetAdminLog;

impl Telegram {
    pub async fn admin_log(
        &self,
        chat: i64,
        query: AdminLogQuery,
        before: Option<i64>,
    ) -> Result<AdminLogPage> {
        let channel = self.peer(chat).await?;
        ensure!(
            channel.id.kind() == PeerKind::Channel && before.is_none_or(|id| id > 0),
            "Журнал действий недоступен"
        );
        let admins = if let Some(id) = query.actor {
            let actor = self.peer(id).await?;
            ensure!(actor.id.kind() == PeerKind::User, "Автор недоступен");
            Some(vec![actor.into()])
        } else {
            None
        };
        let enums::channels::AdminLogResults::Results(page) = self
            .client
            .invoke(&GetAdminLog {
                channel: channel.into(),
                q: query.text,
                events_filter: event_filter(query.filter),
                admins,
                max_id: before.unwrap_or_default(),
                min_id: 0,
                limit: ADMIN_LOG_PAGE_SIZE as i32,
            })
            .await?;
        let peers = self.peers_from_entities(page.users, page.chats);
        let mut refs = std::collections::HashMap::new();
        for (id, peer) in &peers {
            if let Some(key) = id.bot_api_dialog_id()
                && let Ok(Some(reference)) = peer.to_ref().await
            {
                refs.insert(key, reference);
            }
        }
        let entries = page
            .events
            .into_iter()
            .map(|enums::ChannelAdminLogEvent::Event(event)| {
                let id = PeerId::user(event.user_id);
                let author = id.and_then(|id| peers.get(&id)).and_then(peer_author);
                let filter_id = id
                    .and_then(PeerId::bot_api_dialog_id)
                    .filter(|key| refs.contains_key(key));
                let actor = AdminLogActor {
                    filter_id,
                    name: author
                        .as_ref()
                        .map_or_else(|| "Недоступный аккаунт".into(), |peer| peer.name.clone()),
                    avatar: author.and_then(|peer| peer.avatar),
                };
                let lookup = |id: Option<PeerId>| {
                    let author = peer_author(peers.get(&id?)?)?;
                    snippet(&author.name)
                };
                let description = describe(&event.action, &lookup);
                AdminLogEntry {
                    files: files(chat, event.id, &event.action)
                        .into_iter()
                        .map(|(f, _)| f)
                        .collect(),
                    id: event.id,
                    date: event.date,
                    actor,
                    action: description.action.into(),
                    subject: description.subject,
                    deleted_text: match &event.action {
                        enums::ChannelAdminLogEventAction::DeleteMessage(value) => {
                            super::admin_log_copy::deleted_text_copy(
                                chat,
                                event.id,
                                &value.message,
                                &lookup,
                            )
                        }
                        _ => None,
                    },
                    details: description.details,
                }
            })
            .collect();
        self.peers.write().await.extend(refs);
        Ok(AdminLogPage::new(entries, before))
    }
}

fn event_filter(filter: AdminLogFilter) -> Option<enums::ChannelAdminLogEventsFilter> {
    use AdminLogFilter as F;
    if filter == F::All {
        return None;
    }
    Some(
        types::ChannelAdminLogEventsFilter {
            join: filter == F::Members,
            leave: filter == F::Members,
            invite: filter == F::Members,
            ban: filter == F::Permissions,
            unban: filter == F::Permissions,
            kick: filter == F::Permissions,
            unkick: filter == F::Permissions,
            promote: filter == F::Permissions,
            demote: filter == F::Permissions,
            edit_rank: filter == F::Permissions,
            info: filter == F::Settings,
            settings: filter == F::Settings,
            pinned: filter == F::Messages,
            edit: filter == F::Messages,
            delete: filter == F::Messages,
            send: filter == F::Messages,
            group_call: filter == F::Calls,
            invites: filter == F::Invites,
            forums: filter == F::Topics,
            sub_extend: filter == F::Members,
        }
        .into(),
    )
}

struct Description {
    action: &'static str,
    subject: Option<String>,
    details: Option<String>,
}

fn describe(
    action: &enums::ChannelAdminLogEventAction,
    name: &impl Fn(Option<PeerId>) -> Option<String>,
) -> Description {
    use enums::ChannelAdminLogEventAction as A;
    let subject = affected_subject(action, name);
    let lookup = name;
    let name = |id: Option<PeerId>| id.map(|id| peer_name(id, lookup));
    let participant =
        |value: &enums::ChannelParticipant| name(channel_member(value).map(|(id, _)| id));
    let topic = |value: &enums::ForumTopic| match value {
        enums::ForumTopic::Topic(topic) => snippet(&topic.title),
        enums::ForumTopic::Deleted(_) => None,
    };
    let caller = |enums::GroupCallParticipant::Participant(value): &enums::GroupCallParticipant| {
        name(raw_peer_id(&value.peer))
    };
    let (action, details) = match action {
        A::ChangeTitle(change) => {
            changed("Изменено название", &change.prev_value, &change.new_value)
        }
        A::ChangeAbout(change) => {
            changed("Изменено описание", &change.prev_value, &change.new_value)
        }
        A::ChangeUsername(change) => changed(
            "Изменено публичное имя",
            &change.prev_value,
            &change.new_value,
        ),
        A::ChangeUsernames(change) => changed(
            "Изменены публичные имена",
            &change.prev_value.join(", "),
            &change.new_value.join(", "),
        ),
        A::ChangePhoto(_) => ("Изменена фотография чата", None),
        A::ToggleInvites(value) => toggle(
            value.new_value,
            "Разрешены приглашения участников",
            "Ограничены приглашения участников",
        ),
        A::ToggleSignatures(value) => toggle(
            value.new_value,
            "Включены подписи авторов",
            "Выключены подписи авторов",
        ),
        A::ToggleSignatureProfiles(value) => toggle(
            value.new_value,
            "Профили авторов показываются",
            "Профили авторов скрыты",
        ),
        A::UpdatePinned(value) => {
            let title = if matches!(&value.message, enums::Message::Message(message) if message.pinned)
            {
                "Сообщение закреплено"
            } else {
                "Сообщение откреплено"
            };
            (title, message_excerpt(&value.message))
        }
        A::EditMessage(value) => {
            let before = message_excerpt(&value.prev_message);
            let after = message_excerpt(&value.new_message);
            if before.is_none() && after.is_none() {
                ("Сообщение изменено", None)
            } else {
                changed(
                    "Сообщение изменено",
                    before.as_deref().unwrap_or(""),
                    after.as_deref().unwrap_or(""),
                )
            }
        }
        A::DeleteMessage(value) => ("Сообщение удалено", message_excerpt(&value.message)),
        A::SendMessage(value) => ("Сообщение отправлено", message_excerpt(&value.message)),
        A::StopPoll(value) => ("Опрос завершён", message_excerpt(&value.message)),
        A::ParticipantJoin => ("Участник вступил в чат", None),
        A::ParticipantLeave => ("Участник вышел из чата", None),
        A::ParticipantInvite(value) => ("Участник добавлен", participant(&value.participant)),
        A::ParticipantToggleBan(value) => {
            let role = |participant| channel_member(participant).and_then(|(_, role)| role);
            let title = match (role(&value.prev_participant), role(&value.new_participant)) {
                (Some(MemberRole::Banned), Some(MemberRole::Banned)) => {
                    "Изменены параметры блокировки"
                }
                (Some(MemberRole::Banned), _) => "Участник разблокирован",
                (_, Some(MemberRole::Banned)) => "Участник заблокирован",
                (Some(_), None) => "Участник удалён",
                _ => "Изменены ограничения участника",
            };
            (
                title,
                participant(&value.new_participant)
                    .or_else(|| participant(&value.prev_participant)),
            )
        }
        A::ParticipantToggleAdmin(value) => {
            let before = participant_rights(&value.prev_participant);
            let after = participant_rights(&value.new_participant);
            let title = match (before.is_some(), after.is_some()) {
                (false, true) => "Назначен администратор",
                (true, false) => "Сняты права администратора",
                _ => "Изменены права администратора",
            };
            let (_, rights) = changed(
                title,
                before.as_deref().unwrap_or("Участник"),
                after.as_deref().unwrap_or("Участник"),
            );
            (title, combine(participant(&value.new_participant), rights))
        }
        A::ParticipantEditRank(value) => {
            let (title, tags) = changed("Изменён тег участника", &value.prev_rank, &value.new_rank);
            (title, combine(name(PeerId::user(value.user_id)), tags))
        }
        A::ParticipantSubExtend(value) => {
            ("Продлена подписка", participant(&value.new_participant))
        }
        A::ChangeStickerSet(_) => ("Изменён набор стикеров", None),
        A::ChangeEmojiStickerSet(_) => ("Изменён набор эмодзи", None),
        A::TogglePreHistoryHidden(value) => toggle(
            value.new_value,
            "История скрыта для новых участников",
            "История видна новым участникам",
        ),
        A::DefaultBannedRights(_) => ("Изменены общие разрешения участников", None),
        A::ChangeLinkedChat(value) => changed(
            "Изменён связанный чат",
            &name(PeerId::channel(value.prev_value)).unwrap_or_default(),
            &name(PeerId::channel(value.new_value)).unwrap_or_default(),
        ),
        A::ChangeLocation(_) => ("Изменена геопозиция", None),
        A::ToggleSlowMode(value) => changed(
            "Изменён медленный режим",
            &seconds(value.prev_value),
            &seconds(value.new_value),
        ),
        A::ChangeHistoryTtl(value) => changed(
            "Изменено автоудаление сообщений",
            &seconds(value.prev_value),
            &seconds(value.new_value),
        ),
        A::ToggleNoForwards(value) => toggle(
            value.new_value,
            "Включена защита содержимого",
            "Выключена защита содержимого",
        ),
        A::ChangeAvailableReactions(_) => ("Изменены доступные реакции", None),
        A::StartGroupCall(_) => ("Начат видеочат", None),
        A::DiscardGroupCall(_) => ("Видеочат завершён", None),
        A::ParticipantMute(value) => ("Микрофон участника выключен", caller(&value.participant)),
        A::ParticipantUnmute(value) => ("Микрофон участника включён", caller(&value.participant)),
        A::ParticipantVolume(value) => ("Изменена громкость участника", caller(&value.participant)),
        A::ToggleGroupCallSetting(value) => toggle(
            value.join_muted,
            "Микрофоны новых участников выключены",
            "Новые участники могут говорить",
        ),
        A::ParticipantJoinByInvite(value) => (
            if value.via_chatlist {
                "Вступление через папку чатов"
            } else {
                "Вступление по ссылке"
            },
            invite_label(&value.invite),
        ),
        A::ParticipantJoinByRequest(value) => (
            "Вступление по одобренной заявке",
            combine(
                name(PeerId::user(value.approved_by))
                    .map(|name| format!("Одобрил заявку · {name}")),
                invite_label(&value.invite),
            ),
        ),
        A::ExportedInviteDelete(value) => (
            "Пригласительная ссылка удалена",
            invite_label(&value.invite),
        ),
        A::ExportedInviteRevoke(value) => (
            "Пригласительная ссылка отозвана",
            invite_label(&value.invite),
        ),
        A::ExportedInviteEdit(value) => changed(
            "Пригласительная ссылка изменена",
            &invite_details(&value.prev_invite),
            &invite_details(&value.new_invite),
        ),
        A::ToggleForum(value) => toggle(value.new_value, "Включены темы", "Выключены темы"),
        A::CreateTopic(value) => ("Тема создана", topic(&value.topic)),
        A::DeleteTopic(value) => ("Тема удалена", topic(&value.topic)),
        A::EditTopic(value) => {
            let before = topic(&value.prev_topic).unwrap_or_default();
            let after = topic(&value.new_topic).unwrap_or_default();
            if before == after {
                ("Тема изменена", Some(after).filter(|text| !text.is_empty()))
            } else {
                changed("Тема изменена", &before, &after)
            }
        }
        A::PinTopic(value) => {
            if let Some(new) = &value.new_topic {
                ("Тема закреплена", topic(new))
            } else {
                ("Тема откреплена", value.prev_topic.as_ref().and_then(topic))
            }
        }
        A::ToggleAntiSpam(value) => {
            toggle(value.new_value, "Включён антиспам", "Выключен антиспам")
        }
        A::ChangePeerColor(_) => ("Изменён цвет чата", None),
        A::ChangeProfilePeerColor(_) => ("Изменён цвет профиля чата", None),
        A::ChangeWallpaper(_) => ("Изменены обои чата", None),
        A::ChangeEmojiStatus(_) => ("Изменён эмодзи-статус чата", None),
        A::ToggleAutotranslation(value) => toggle(
            value.new_value,
            "Включён автоматический перевод",
            "Выключен автоматический перевод",
        ),
    };
    Description {
        action,
        subject,
        details,
    }
}

fn peer_name(id: PeerId, name: &impl Fn(Option<PeerId>) -> Option<String>) -> String {
    name(Some(id))
        .and_then(|name| snippet(&name))
        .unwrap_or_else(|| {
            let kind = match id.kind() {
                PeerKind::User => "Недоступный пользователь",
                PeerKind::Chat => "Недоступная группа",
                PeerKind::Channel => "Недоступный канал",
            };
            id.bare_id().map_or_else(
                || "Недоступный аккаунт".into(),
                |id| format!("{kind} (ID {id})"),
            )
        })
}

pub(super) fn message_sender(message: &types::Message) -> Option<PeerId> {
    message.from_id.as_ref().and_then(raw_peer_id).or_else(|| {
        message
            .post
            .then(|| raw_peer_id(&message.peer_id))
            .flatten()
    })
}

pub(super) fn message_subject(
    message: &enums::Message,
    name: &impl Fn(Option<PeerId>) -> Option<String>,
) -> String {
    let (sender, signature) = match message {
        enums::Message::Message(message) => (
            message_sender(message),
            message.post_author.as_deref().and_then(snippet),
        ),
        enums::Message::Service(message) => (message.from_id.as_ref().and_then(raw_peer_id), None),
        enums::Message::Empty(_) => (None, None),
    };
    let author = sender
        .map(|id| peer_name(id, name))
        .unwrap_or_else(|| "недоступен".into());
    let mut subject = format!("Автор сообщения: {author}");
    if let Some(signature) = signature {
        subject.push_str(&format!(" · Подпись: {signature}"));
    }
    subject
}

fn affected_subject(
    action: &enums::ChannelAdminLogEventAction,
    name: &impl Fn(Option<PeerId>) -> Option<String>,
) -> Option<String> {
    use enums::ChannelAdminLogEventAction as A;
    let participant = |value: &enums::ChannelParticipant| channel_member(value).map(|(id, _)| id);
    let id = match action {
        A::DeleteMessage(value) => return Some(message_subject(&value.message, name)),
        A::EditMessage(value) => return Some(message_subject(&value.new_message, name)),
        A::SendMessage(value) => return Some(message_subject(&value.message, name)),
        A::UpdatePinned(value) => return Some(message_subject(&value.message, name)),
        A::StopPoll(value) => return Some(message_subject(&value.message, name)),
        A::ParticipantInvite(value) => participant(&value.participant),
        A::ParticipantToggleBan(value) => {
            participant(&value.new_participant).or_else(|| participant(&value.prev_participant))
        }
        A::ParticipantToggleAdmin(value) => {
            participant(&value.new_participant).or_else(|| participant(&value.prev_participant))
        }
        A::ParticipantSubExtend(value) => {
            participant(&value.new_participant).or_else(|| participant(&value.prev_participant))
        }
        A::ParticipantEditRank(value) => PeerId::user(value.user_id),
        A::ParticipantMute(value) => {
            let enums::GroupCallParticipant::Participant(value) = &value.participant;
            raw_peer_id(&value.peer)
        }
        A::ParticipantUnmute(value) => {
            let enums::GroupCallParticipant::Participant(value) = &value.participant;
            raw_peer_id(&value.peer)
        }
        A::ParticipantVolume(value) => {
            let enums::GroupCallParticipant::Participant(value) = &value.participant;
            raw_peer_id(&value.peer)
        }
        _ => return None,
    };
    Some(format!(
        "Участник: {}",
        id.map(|id| peer_name(id, name))
            .unwrap_or_else(|| "недоступен".into())
    ))
}

fn participant_rights(participant: &enums::ChannelParticipant) -> Option<String> {
    match participant {
        enums::ChannelParticipant::Creator(_) => Some("Владелец".into()),
        enums::ChannelParticipant::Admin(admin) => {
            let rights = model_admin_rights(&admin.admin_rights);
            let items = AdminRight::OPTIONS
                .iter()
                .filter_map(|(right, label)| rights.has(*right).then_some(*label))
                .collect::<Vec<_>>();
            Some(if items.is_empty() {
                "Основные права администратора".into()
            } else {
                items.join(", ")
            })
        }
        _ => None,
    }
}

fn invite_label(invite: &enums::ExportedChatInvite) -> Option<String> {
    let enums::ExportedChatInvite::ChatInviteExported(invite) = invite else {
        return None;
    };
    snippet(invite.title.as_deref().unwrap_or("")).or_else(|| snippet(&invite.link))
}

fn invite_details(invite: &enums::ExportedChatInvite) -> String {
    let enums::ExportedChatInvite::ChatInviteExported(raw) = invite else {
        return String::new();
    };
    let mut parts = Vec::new();
    if let Some(label) = invite_label(invite) {
        parts.push(label);
    }
    parts.push(if raw.request_needed {
        "Требуется одобрение".into()
    } else {
        "Свободное вступление".into()
    });
    if let Some(limit) = raw.usage_limit.filter(|limit| *limit > 0) {
        parts.push(format!("Лимит вступлений · {limit}"));
    }
    if let Some(expires) = raw.expire_date.filter(|date| *date > 0)
        && let Ok(date) = gtk::glib::DateTime::from_unix_local(i64::from(expires))
        && let Ok(formatted) = date.format("%d.%m.%Y %H:%M")
    {
        parts.push(format!("До {formatted}"));
    }
    parts.join("\n")
}

fn toggle(enabled: bool, on: &'static str, off: &'static str) -> (&'static str, Option<String>) {
    (if enabled { on } else { off }, None)
}

fn changed(title: &'static str, before: &str, after: &str) -> (&'static str, Option<String>) {
    let before = snippet(before).unwrap_or_else(|| "—".into());
    let after = snippet(after).unwrap_or_else(|| "—".into());
    (title, Some(format!("Было\n{before}\n\nСтало\n{after}")))
}

fn combine(first: Option<String>, second: Option<String>) -> Option<String> {
    match (first, second) {
        (Some(first), Some(second)) => Some(format!("{first}\n\n{second}")),
        (first, second) => first.or(second),
    }
}

fn seconds(value: i32) -> String {
    if value > 0 {
        format!("{value} с")
    } else {
        "Выключено".into()
    }
}

fn snippet(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let mut chars = text.chars();
    let mut text: String = chars.by_ref().take(500).collect();
    if chars.next().is_some() {
        text.push('…');
    }
    Some(text)
}

pub(super) fn message_excerpt(message: &enums::Message) -> Option<String> {
    let enums::Message::Message(message) = message else {
        return None;
    };
    excerpt(
        &message.message,
        message.entities.as_deref().unwrap_or_default(),
        message.media.as_ref(),
        message.noforwards || message.ttl_period.is_some(),
    )
}

fn excerpt(
    text: &str,
    entities: &[enums::MessageEntity],
    media: Option<&enums::MessageMedia>,
    protected: bool,
) -> Option<String> {
    let ephemeral = match media {
        Some(enums::MessageMedia::Photo(photo)) => photo.ttl_seconds.is_some(),
        Some(enums::MessageMedia::Document(document)) => document.ttl_seconds.is_some(),
        _ => false,
    };
    if protected || ephemeral {
        return None;
    }
    if let Some(text) = snippet(&quote_preview(text, entities)) {
        return Some(text);
    }
    match media {
        Some(enums::MessageMedia::Poll(poll)) => {
            let enums::Poll::Poll(poll) = &poll.poll;
            snippet(&poll_question(&poll.question))
        }
        Some(enums::MessageMedia::Empty) | None => None,
        _ => Some("Вложение".into()),
    }
}

use crate::model::LogFile;
use anyhow::Context;

fn files(
    chat: i64,
    event: i64,
    action: &enums::ChannelAdminLogEventAction,
) -> Vec<(LogFile, Media)> {
    use enums::ChannelAdminLogEventAction as A;
    let file = |raw: &enums::Message, previous: bool| {
        let enums::Message::Message(m) = raw else {
            return None;
        };
        if m.id <= 0
            || m.noforwards
            || m.ttl_period.is_some()
            || raw_peer_id(&m.peer_id)?.bot_api_dialog_id() != Some(chat)
        {
            return None;
        }
        let (media, name) = super::attachment_from_raw(m.media.as_ref()?, m.id)?;
        let file = super::attachment_id(&media)?;
        let playback = super::playable_media(&media);
        let preview = super::thumbnail(&media).is_some()
            || matches!(&media, Media::Photo(p) if !p.is_spoiler());
        Some((
            LogFile {
                chat,
                event,
                message: m.id,
                previous,
                file,
                name,
                playback,
                preview,
            },
            media,
        ))
    };
    let mut result = Vec::new();
    let current = match action {
        A::ChangePhoto(change) => {
            for (previous, photo) in [(true, &change.prev_photo), (false, &change.new_photo)] {
                let enums::Photo::Photo(p) = photo else {
                    continue;
                };
                let raw = types::MessageMediaPhoto {
                    spoiler: false,
                    live_photo: false,
                    photo: Some(photo.clone()),
                    ttl_seconds: None,
                    video: None,
                };
                if let Some((media, _)) = super::attachment_from_raw(&raw.into(), 0) {
                    result.push((
                        LogFile {
                            chat,
                            event,
                            message: 0,
                            previous,
                            file: crate::model::AttachmentThumbnail::Photo(p.id),
                            name: format!("photo-{}.jpg", p.id),
                            preview: true,
                            playback: None,
                        },
                        media,
                    ));
                }
            }
            return result;
        }
        A::DeleteMessage(v) => &v.message,
        A::SendMessage(v) => &v.message,
        A::UpdatePinned(v) => &v.message,
        A::StopPoll(v) => &v.message,
        A::EditMessage(v) => {
            if let Some(before) = file(&v.prev_message, true) {
                result.push(before)
            }
            &v.new_message
        }
        _ => return result,
    };
    if let Some(after) = file(current, false) {
        if result.first().is_some_and(|(f, _)| f.file == after.0.file) {
            result.clear()
        }
        result.push(after);
    }
    result
}

impl Telegram {
    // A deleted message is not in normal history. Re-read the exact log event on
    // each operation (including expired-reference retries) with this account.
    pub(super) async fn log_media(&self, source: &LogFile) -> Result<Media> {
        let peer = self.peer(source.chat).await?;
        ensure!(
            peer.id.kind() == PeerKind::Channel
                && peer.id.bot_api_dialog_id() == Some(source.chat)
                && (1..i64::MAX).contains(&source.event),
            "Неверное событие"
        );
        let enums::channels::AdminLogResults::Results(page) = self
            .client
            .invoke(&GetAdminLog {
                channel: peer.into(),
                q: String::new(),
                events_filter: None,
                admins: None,
                max_id: source.event + 1,
                min_id: source.event - 1,
                limit: 3,
            })
            .await
            .context("Нет доступа к журналу группы")?;
        page.events
            .iter()
            .find_map(|enums::ChannelAdminLogEvent::Event(e)| {
                if e.id != source.event {
                    return None;
                }
                files(source.chat, e.id, &e.action)
                    .into_iter()
                    .find(|(f, _)| f == source)
                    .map(|(_, m)| m)
            })
            .context("Вложение больше недоступно в журнале")
    }
    pub async fn log_playback(
        self: &std::sync::Arc<Self>,
        file: LogFile,
        progress: tokio::sync::watch::Sender<crate::model::PlaybackProgress>,
        whole: bool,
    ) -> Result<crate::model::PlaybackSource> {
        self.play_origin(super::music::Origin::Journal(file), progress, whole, false)
            .await
    }
    pub async fn log_thumbnail(&self, file: &LogFile) -> Result<Vec<u8>> {
        self.media_thumbnail(self.log_media(file).await?).await
    }

    pub async fn log_photo(&self, file: &LogFile) -> Result<Vec<u8>> {
        self.photo_preview_at(file.chat, file.message, None, Some(file))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_message() -> types::Message {
        use grammers_client::tl::{Deserializable, Serializable};
        let mut bytes = Vec::new();
        let mut write = |chunk: &[u8]| bytes.extend_from_slice(chunk);
        0u32.serialize(&mut write); // flags
        0u32.serialize(&mut write); // flags2
        10i32.serialize(&mut write);
        enums::Peer::from(types::PeerChannel { channel_id: 100 }).serialize(&mut write);
        1_800_000_000i32.serialize(&mut write);
        "Вымышленный текст сообщения"
            .to_owned()
            .serialize(&mut write);
        let mut message = types::Message::from_bytes(&bytes).unwrap();
        message.from_id = Some(types::PeerUser { user_id: 7 }.into());
        message
    }

    #[test]
    fn retained_pins_keep_text_without_exposing_journal_content() {
        let mut m = synthetic_message();
        m.noforwards = true;
        m.ttl_period = Some(86400);
        m.message = "  План\n  встречи ☀️".into();
        let chat = raw_peer_id(&m.peer_id)
            .unwrap()
            .bot_api_dialog_id()
            .unwrap();
        let raw = m.into();
        assert!(message_excerpt(&raw).is_none());
        let page = super::super::chat_tools::pin_page(vec![raw], chat.into(), 0);
        assert_eq!(page.rows[0].1, "План встречи ☀️");
    }

    #[test]
    fn pinned_page_is_scoped_to_chat_and_topic() {
        let m = synthetic_message();
        let chat = raw_peer_id(&m.peer_id)
            .unwrap()
            .bot_api_dialog_id()
            .unwrap();
        let page = |id, topic, before| {
            super::super::chat_tools::pin_page(
                vec![m.clone().into()],
                crate::model::Conversation { chat: id, topic },
                before,
            )
        };
        assert_eq!(page(chat, None, 0).rows[0].0, 10);
        assert!(page(chat - 1, None, 0).rows.is_empty());
        assert!(page(chat, Some(22), 0).rows.is_empty());
        assert!(page(chat, None, 10).rows.is_empty());
    }
    #[test]
    fn journal_media_requires_the_original_group_and_available_non_timed_file() {
        let mut m = synthetic_message();
        let chat = raw_peer_id(&m.peer_id)
            .unwrap()
            .bot_api_dialog_id()
            .unwrap();
        let mut photo = types::MessageMediaPhoto {
            spoiler: false,
            live_photo: false,
            photo: Some(
                types::Photo {
                    has_stickers: false,
                    id: 111,
                    access_hash: 2,
                    file_reference: vec![3],
                    date: 0,
                    sizes: vec![
                        types::PhotoSize {
                            r#type: "m".into(),
                            w: 64,
                            h: 64,
                            size: 40,
                        }
                        .into(),
                    ],
                    video_sizes: None,
                    dc_id: 2,
                }
                .into(),
            ),
            ttl_seconds: None,
            video: None,
        };

        let deleted = |m: types::Message| {
            enums::ChannelAdminLogEventAction::from(
                types::ChannelAdminLogEventActionDeleteMessage { message: m.into() },
            )
        };
        m.media = Some(photo.clone().into());
        let entries = files(chat, 42, &deleted(m.clone()));
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0.event, 42);
        assert!(entries[0].0.preview);
        assert!(files(chat - 1, 42, &deleted(m.clone())).is_empty());
        m.noforwards = true;
        assert!(files(chat, 42, &deleted(m.clone())).is_empty());
        m.noforwards = false;
        photo.ttl_seconds = Some(3);
        m.media = Some(photo.into());
        assert!(files(chat, 42, &deleted(m)).is_empty());
    }

    #[test]
    fn affected_deleted_message_author_survives_log_conversion() {
        let action = types::ChannelAdminLogEventActionDeleteMessage {
            message: synthetic_message().into(),
        }
        .into();
        let description = describe(&action, &|id| {
            (id == PeerId::user(7)).then(|| "Анна".into())
        });
        assert_eq!(description.action, "Сообщение удалено");
        assert_eq!(
            description.subject.as_deref(),
            Some("Автор сообщения: Анна")
        );
        assert_eq!(
            description.details.as_deref(),
            Some("Вымышленный текст сообщения")
        );
    }

    #[test]
    fn affected_removed_participant_is_separate_from_the_acting_admin() {
        let action = types::ChannelAdminLogEventActionParticipantToggleBan {
            prev_participant: types::ChannelParticipant {
                user_id: 7,
                date: 100,
                subscription_until_date: None,
                rank: None,
            }
            .into(),
            new_participant: types::ChannelParticipantLeft {
                peer: types::PeerUser { user_id: 7 }.into(),
            }
            .into(),
        }
        .into();
        let description = describe(&action, &|id| {
            (id == PeerId::user(7)).then(|| "Анна".into())
        });
        assert_eq!(description.action, "Участник удалён");
        assert_eq!(description.subject.as_deref(), Some("Участник: Анна"));
    }

    #[test]
    fn affected_authors_keep_missing_peer_identity_and_channel_signatures() {
        let mut message = synthetic_message();
        let description = describe(
            &types::ChannelAdminLogEventActionDeleteMessage {
                message: message.clone().into(),
            }
            .into(),
            &|_| None,
        );
        assert_eq!(
            description.subject.as_deref(),
            Some("Автор сообщения: Недоступный пользователь (ID 7)")
        );
        message.from_id = None;
        message.post = true;
        message.post_author = Some("Редактор".into());
        let description = describe(
            &types::ChannelAdminLogEventActionDeleteMessage {
                message: message.clone().into(),
            }
            .into(),
            &|id| (id == PeerId::channel(100)).then(|| "Новости проекта".into()),
        );
        assert_eq!(
            description.subject.as_deref(),
            Some("Автор сообщения: Новости проекта · Подпись: Редактор")
        );
        message.post = false;
        message.post_author = None;
        message.ttl_period = Some(30);
        let description = describe(
            &types::ChannelAdminLogEventActionDeleteMessage {
                message: message.into(),
            }
            .into(),
            &|_| None,
        );
        assert_eq!(
            description.subject.as_deref(),
            Some("Автор сообщения: недоступен")
        );
        assert!(
            description.details.is_none(),
            "Timed message contents leaked into the log"
        );
    }

    #[test]
    fn admin_log_filters_map_to_the_matching_server_events() {
        assert!(event_filter(AdminLogFilter::All).is_none());
        let Some(enums::ChannelAdminLogEventsFilter::Filter(roles)) =
            event_filter(AdminLogFilter::Permissions)
        else {
            panic!("missing permissions filter");
        };
        assert!(roles.ban && roles.unban && roles.promote && roles.demote && roles.edit_rank);
        assert!(!roles.join && !roles.invites && !roles.pinned);
        let Some(enums::ChannelAdminLogEventsFilter::Filter(messages)) =
            event_filter(AdminLogFilter::Messages)
        else {
            panic!("missing messages filter");
        };
        assert!(messages.pinned && messages.edit && messages.delete && messages.send);
        assert!(!messages.ban && !messages.group_call && !messages.info);
    }

    #[test]
    fn journal_excerpts_hide_spoilers_and_expiring_or_protected_media_captions() {
        let text = "Тест и секрет";
        let mark = types::MessageEntitySpoiler {
            offset: 7,
            length: 6,
        }
        .into();
        let visible = excerpt(text, &[mark], None, false).unwrap();
        assert!(visible.starts_with("Тест и ") && !visible.contains("секрет"));
        assert!(excerpt(text, &[], None, true).is_none());
        let photo = types::MessageMediaPhoto {
            spoiler: false,
            live_photo: false,
            photo: None,
            ttl_seconds: Some(10),
            video: None,
        }
        .into();
        assert!(excerpt(text, &[], Some(&photo), false).is_none());
    }
}
