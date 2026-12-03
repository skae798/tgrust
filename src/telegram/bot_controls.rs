use super::enums;
use crate::model::{BotButton, BotButtonAction, BotButtonStyle, BotMarkup};

pub(super) fn note_metadata_update(
    changes: &tokio::sync::watch::Sender<crate::model::UpdateStatus>,
    update: &enums::Update,
) {
    if matches!(
        update,
        enums::Update::BotCommands(_) | enums::Update::BotMenuButton(_)
    ) {
        // Keep a revision, rather than only the last target: coalescing updates
        // for several bots must not lose an earlier change to the current chat.
        changes.send_modify(|status| {
            status.bot_controls_revision = status.bot_controls_revision.wrapping_add(1);
        });
    }
}

fn style(raw: &Option<enums::KeyboardButtonStyle>) -> (BotButtonStyle, Option<i64>) {
    let Some(enums::KeyboardButtonStyle::Style(raw)) = raw else {
        return (BotButtonStyle::Default, None);
    };
    let style = if raw.bg_danger {
        BotButtonStyle::Danger
    } else if raw.bg_primary {
        BotButtonStyle::Primary
    } else if raw.bg_success {
        BotButtonStyle::Success
    } else {
        BotButtonStyle::Default
    };
    (style, raw.icon)
}

pub(super) fn project_markup(raw: Option<&enums::ReplyMarkup>) -> Option<BotMarkup> {
    use enums::InlineButtonType as I;
    Some(match raw? {
        enums::ReplyMarkup::ReplyInlineMarkup(raw) => BotMarkup::Inline {
            force_reply: raw.force_reply,
            rows: raw
                .rows
                .iter()
                .map(|enums::KeyboardInlineButtonRow::Row(row)| {
                    row.buttons
                        .iter()
                        .map(|enums::KeyboardInlineButton::Button(button)| {
                            let action = match &button.r#type {
                                I::Callback(value) => BotButtonAction::Callback {
                                    data: value.data.clone(),
                                    requires_password: value.requires_password,
                                },
                                I::Url(value) => BotButtonAction::Url(value.url.clone()),
                                I::Copy(value) => {
                                    BotButtonAction::CopyText(value.copy_text.clone())
                                }
                                I::Disabled => BotButtonAction::Disabled,
                                I::Game => BotButtonAction::Unsupported("Игра"),
                                I::Buy => BotButtonAction::Unsupported("Платёж"),
                                I::SwitchInline(_) => {
                                    BotButtonAction::Unsupported("Встроенный поиск бота")
                                }
                                I::WebView(_) => {
                                    BotButtonAction::Unsupported("Веб-приложение бота")
                                }
                                I::UrlAuth(_) | I::InputInlineButtonTypeUrlAuth(_) => {
                                    BotButtonAction::Unsupported("Авторизация по ссылке")
                                }
                                I::UserProfile(value) if value.user_id > 0 => {
                                    BotButtonAction::UserProfile(value.user_id)
                                }
                                I::UserProfile(_) | I::InputInlineButtonTypeUserProfile(_) => {
                                    BotButtonAction::Unsupported("Профиль пользователя")
                                }
                            };
                            let (style, icon) = style(&button.style);
                            BotButton {
                                text: button.text.clone(),
                                action,
                                style,
                                icon,
                            }
                        })
                        .collect()
                })
                .collect(),
        },
        enums::ReplyMarkup::ReplyKeyboardMarkup(raw) => BotMarkup::Reply {
            resize: raw.resize,
            single_use: raw.single_use,
            selective: raw.selective,
            persistent: raw.persistent,
            force_reply: raw.force_reply,
            placeholder: raw.placeholder.clone(),
            rows: raw
                .rows
                .iter()
                .map(|enums::KeyboardButtonRow::Row(row)| {
                    row.buttons
                        .iter()
                        .map(|enums::KeyboardButton::Button(button)| {
                            let action = match &button.r#type {
                                enums::ButtonType::Default => BotButtonAction::SendText,
                                enums::ButtonType::RequestPhone => BotButtonAction::RequestContact,
                                enums::ButtonType::RequestGeoLocation => {
                                    BotButtonAction::Unsupported("Запрос геопозиции")
                                }
                                enums::ButtonType::RequestPoll(request) => {
                                    BotButtonAction::RequestPoll { quiz: request.quiz }
                                }
                                enums::ButtonType::RequestPeer(_)
                                | enums::ButtonType::InputButtonTypeRequestPeer(_) => {
                                    BotButtonAction::Unsupported("Запрос чата или пользователя")
                                }
                                enums::ButtonType::SimpleWebView(_) => {
                                    BotButtonAction::Unsupported("Веб-приложение бота")
                                }
                            };
                            let (style, icon) = style(&button.style);
                            BotButton {
                                text: button.text.clone(),
                                action,
                                style,
                                icon,
                            }
                        })
                        .collect()
                })
                .collect(),
        },
        enums::ReplyMarkup::ReplyKeyboardHide(raw) => BotMarkup::Hide {
            selective: raw.selective,
        },
        enums::ReplyMarkup::ReplyKeyboardForceReply(raw) => BotMarkup::ForceReply {
            single_use: raw.single_use,
            selective: raw.selective,
            placeholder: raw.placeholder.clone(),
        },
    })
}

pub(super) fn menu_kind(id: i64, info: Option<&enums::BotInfo>) -> crate::model::BotMenuKind {
    use crate::model::BotMenuKind;
    let Some(enums::BotInfo::Info(info)) = info else {
        return BotMenuKind::Commands;
    };
    if info.user_id.is_some_and(|user| user != id) {
        return BotMenuKind::Commands;
    }
    match &info.menu_button {
        Some(enums::BotMenuButton::Button(button)) => BotMenuKind::WebApp {
            text: button.text.clone(),
            url: button.url.clone(),
        },
        _ => BotMenuKind::Commands,
    }
}

fn applicable_markup(
    raw: Option<&enums::ReplyMarkup>,
    private: bool,
    mentioned: bool,
) -> Option<BotMarkup> {
    let markup = project_markup(raw)?;
    let selective = match &markup {
        BotMarkup::Reply { selective, .. }
        | BotMarkup::Hide { selective }
        | BotMarkup::ForceReply { selective, .. } => *selective,
        BotMarkup::Inline { .. } => false,
    };
    (!selective || private || mentioned).then_some(markup)
}

pub(super) fn message_markup(message: &super::TelegramMessage) -> Option<BotMarkup> {
    applicable_markup(
        message.reply_markup().as_ref(),
        message.peer_id().kind() == super::PeerKind::User,
        message.mentioned(),
    )
}

fn reply_text(
    request: &crate::model::BotReplyRequest,
    current: &crate::model::Message,
) -> anyhow::Result<(String, Option<i32>)> {
    validate_reply_source(request, current)?;
    let BotMarkup::Reply {
        rows, force_reply, ..
    } = &request.keyboard
    else {
        anyhow::bail!("Это не клавиатура ответов");
    };
    let button = rows
        .get(request.row)
        .and_then(|row| row.get(request.column))
        .ok_or_else(|| anyhow::anyhow!("Кнопка больше недоступна"))?;
    anyhow::ensure!(
        button.action == BotButtonAction::SendText,
        "Для этой кнопки нужен отдельный способ ответа"
    );
    Ok((button.text.clone(), force_reply.then_some(current.id)))
}

fn validate_poll_reply(
    request: &crate::model::BotReplyRequest,
    current: &crate::model::Message,
    draft: &crate::model::PollDraft,
) -> anyhow::Result<()> {
    validate_reply_source(request, current)?;
    request.validate_poll_kind(draft)
}

pub(super) fn validate_reply_source(
    request: &crate::model::BotReplyRequest,
    current: &crate::model::Message,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        current.id == request.message
            && current.topic == request.target.topic
            && current.bot_markup.as_ref() == Some(&request.keyboard),
        "Клавиатура бота изменилась. Откройте её снова"
    );
    Ok(())
}

impl super::Telegram {
    /// Search metadata without acknowledging or replacing the displayed history.
    pub async fn bot_reply_keyboard(
        &self,
        target: crate::model::Conversation,
    ) -> anyhow::Result<Option<crate::model::Message>> {
        use anyhow::Context;
        tokio::time::timeout(
            std::time::Duration::from_secs(12),
            self.find_bot_reply_keyboard(target),
        )
        .await
        .context("Поиск клавиатуры бота занял слишком много времени")?
    }

    async fn find_bot_reply_keyboard(
        &self,
        target: crate::model::Conversation,
    ) -> anyhow::Result<Option<crate::model::Message>> {
        let peer = if target.topic.is_some() {
            self.forum_peer(target.chat).await?
        } else {
            self.peer(target.chat).await?
        };
        let active = |message: &super::TelegramMessage| {
            !message.outgoing()
                && matches!(
                    message_markup(message),
                    Some(
                        BotMarkup::Reply { .. }
                            | BotMarkup::Hide { .. }
                            | BotMarkup::ForceReply { .. }
                    )
                )
        };
        let found = if let Some(topic) = target.topic {
            anyhow::ensure!(topic > 0, "Тема недоступна");
            let mut before = 0;
            loop {
                let mut page = self
                    .client
                    .get_forum_history(peer, topic, before, 0, 100)
                    .await?;
                page.retain(|message| {
                    (before == 0 || message.id() < before)
                        && super::forum_topics::message_topic(&message.raw)
                            .unwrap_or(crate::model::GENERAL_TOPIC)
                            == topic
                });
                page.sort_unstable_by_key(|message| std::cmp::Reverse(message.id()));
                if let Some(message) = page.iter().find(|message| active(message)) {
                    break Some(message.clone());
                }
                let Some(next) = page.last().map(|message| message.id()) else {
                    break None;
                };
                if next <= 0 || before != 0 && next >= before {
                    break None;
                }
                before = next;
            }
        } else {
            let mut messages = self.client.iter_messages(peer);
            loop {
                let Some(message) = messages.next().await? else {
                    break None;
                };
                if active(&message) {
                    break Some(message);
                }
            }
        };
        let Some(message) = found else {
            return Ok(None);
        };
        let own = self.self_id().await?;
        let profile = self.profile().await;
        let mut message = self.message_view(&message, own, profile.as_deref());
        message.topic = target.topic;
        Ok(Some(message))
    }

    pub(super) async fn validate_bot_poll(
        &self,
        request: &crate::model::BotReplyRequest,
        draft: &crate::model::PollDraft,
    ) -> anyhow::Result<()> {
        let (_, _, current) = self.private_bot_reply(request).await?;
        validate_poll_reply(request, &current, draft)
    }

    pub(super) async fn private_bot_reply(
        &self,
        request: &crate::model::BotReplyRequest,
    ) -> anyhow::Result<(
        super::PeerRef,
        grammers_client::peer::User,
        crate::model::Message,
    )> {
        use anyhow::Context;
        anyhow::ensure!(
            request.message > 0 && request.target.topic.is_none(),
            "Запрос доступен только в личном чате с ботом"
        );
        let peer = self.peer(request.target.chat).await?;
        let super::Peer::User(bot) = self.client.resolve_peer(peer).await? else {
            anyhow::bail!("Запрос доступен только в личном чате с ботом");
        };
        anyhow::ensure!(
            bot.is_bot() && bot.id() == peer.id,
            "Запрос доступен только в личном чате с ботом"
        );
        let current = self
            .bot_reply_keyboard(request.target)
            .await?
            .context("Клавиатура ответов больше недоступна")?;
        validate_reply_source(request, &current)?;
        Ok((peer, bot, current))
    }

    pub async fn send_bot_poll(
        &self,
        request: crate::model::BotReplyRequest,
        draft: crate::model::PollDraft,
        random_id: i64,
    ) -> anyhow::Result<Option<crate::model::Message>> {
        anyhow::ensure!(random_id != 0, "Отсутствует идентификатор отправки");
        let draft = draft.validate()?;
        request.validate_poll_kind(&draft)?;
        self.validate_bot_poll(&request, &draft).await?;
        self.send_poll_inner(
            request.target,
            draft,
            random_id,
            Some(request.message),
            Some(&request),
        )
        .await
    }

    pub async fn bot_reply(
        &self,
        request: crate::model::BotReplyRequest,
        random_id: i64,
    ) -> anyhow::Result<Vec<crate::model::Message>> {
        use anyhow::Context;
        anyhow::ensure!(random_id != 0, "Отсутствует идентификатор отправки");
        let current = self
            .bot_reply_keyboard(request.target)
            .await?
            .context("Клавиатура ответов больше недоступна")?;
        let (text, reply_to) = reply_text(&request, &current)?;
        self.send(crate::model::OutgoingMessage {
            target: request.target,
            text: crate::model::FormattedText {
                text,
                spans: Vec::new(),
            },
            uploads: Vec::new(),
            reply_to,
            random_ids: vec![random_id],
        })
        .await
    }
}

fn callback_data(
    request: &crate::model::BotCallbackRequest,
    current: &BotMarkup,
) -> anyhow::Result<Vec<u8>> {
    callback_payload(request, current, false)
}

pub(super) fn callback_payload(
    request: &crate::model::BotCallbackRequest,
    current: &BotMarkup,
    password: bool,
) -> anyhow::Result<Vec<u8>> {
    anyhow::ensure!(
        request.message > 0 && request.keyboard == *current,
        "Кнопки сообщения изменились. Откройте сообщение снова"
    );
    let BotMarkup::Inline { rows, .. } = current else {
        anyhow::bail!("Это не callback-кнопка");
    };
    let button = rows
        .get(request.row)
        .and_then(|row| row.get(request.column))
        .ok_or_else(|| anyhow::anyhow!("Кнопка больше недоступна"))?;
    match &button.action {
        BotButtonAction::Callback {
            data,
            requires_password,
        } if *requires_password == password => Ok(data.clone()),
        BotButtonAction::Callback {
            requires_password: true,
            ..
        } => anyhow::bail!("Этой кнопке требуется проверка облачного пароля"),
        BotButtonAction::Callback { .. } => {
            anyhow::bail!("Эта кнопка не требует подтверждения паролем")
        }
        _ => anyhow::bail!("Это не callback-кнопка"),
    }
}

impl super::Telegram {
    pub(super) async fn bot_callback_source(
        &self,
        request: &crate::model::BotCallbackRequest,
        password: bool,
    ) -> anyhow::Result<(super::PeerRef, Vec<u8>)> {
        use anyhow::Context;
        let peer = self.peer(request.target.chat).await?;
        let message = self
            .message_by_id(peer, request.message)
            .await?
            .context("Сообщение с кнопками больше недоступно")?;
        anyhow::ensure!(
            message.id() == request.message && message.peer_id() == peer.id,
            "Источник кнопки изменился"
        );
        anyhow::ensure!(
            match request.target.topic {
                Some(topic) =>
                    super::forum_topics::message_topic(&message.raw)
                        .unwrap_or(crate::model::GENERAL_TOPIC)
                        == topic,
                None => super::forum_topics::message_topic(&message.raw).is_none(),
            },
            "Сообщение относится к другой теме"
        );
        let current = project_markup(message.reply_markup().as_ref())
            .context("Кнопки сообщения больше недоступны")?;
        let data = if password {
            callback_payload(request, &current, true)?
        } else {
            callback_data(request, &current)?
        };
        Ok((peer, data))
    }

    pub async fn bot_callback(
        &self,
        request: crate::model::BotCallbackRequest,
    ) -> anyhow::Result<crate::model::BotCallbackAnswer> {
        let (peer, data) = self.bot_callback_source(&request, false).await?;
        let enums::messages::BotCallbackAnswer::Answer(answer) = self
            .client
            .invoke(
                &grammers_client::tl::functions::messages::GetBotCallbackAnswer {
                    game: false,
                    peer: peer.into(),
                    msg_id: request.message,
                    data: Some(data),
                    password: None,
                },
            )
            .await?;
        Ok(crate::model::BotCallbackAnswer {
            message: answer.message,
            alert: answer.alert,
            url: answer.url,
        })
    }
}

pub(super) fn group_commands(
    infos: Vec<enums::BotInfo>,
    username: impl Fn(i64) -> Option<String>,
) -> Vec<crate::model::BotCommand> {
    let mut commands = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for info in infos {
        let enums::BotInfo::Info(raw) = &info;
        let Some((id, name)) = raw
            .user_id
            .and_then(|id| username(id).map(|name| (id, name)))
        else {
            continue;
        };
        if name.is_empty()
            || name.len() > 32
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            continue;
        }
        for mut command in super::bot_commands(id, Some(info)) {
            command.name.push('@');
            command.name.push_str(&name);
            if seen.insert(command.name.to_ascii_lowercase()) {
                commands.push(command);
            }
        }
    }
    commands
}

#[cfg(test)]
mod tests {
    use super::super::types;
    use super::*;
    use crate::model::{BotButtonAction, BotButtonStyle};

    #[test]
    fn group_commands_address_each_bot_and_skip_unknown_or_invalid_aliases() {
        let info = |id| {
            types::BotInfo {
                has_preview_medias: false,
                user_id: Some(id),
                description: None,
                description_photo: None,
                description_document: None,
                commands: Some(vec![
                    types::BotCommand {
                        command: "help".into(),
                        description: "Помощь".into(),
                        ephemeral: false,
                    }
                    .into(),
                ]),
                menu_button: None,
                privacy_policy_url: None,
                app_settings: None,
                verifier_settings: None,
            }
            .into()
        };
        let commands =
            group_commands(
                vec![info(1), info(2), info(3), info(4), info(1)],
                |id| match id {
                    1 => Some("ProjectBot".into()),
                    2 => Some("planner_bot".into()),
                    3 => Some("bad@alias".into()),
                    _ => None,
                },
            );
        assert_eq!(
            commands
                .iter()
                .map(|command| command.name.as_str())
                .collect::<Vec<_>>(),
            [
                "/start@ProjectBot",
                "/help@ProjectBot",
                "/start@planner_bot",
                "/help@planner_bot"
            ]
        );
    }

    #[test]
    fn inline_rows_keep_binary_callback_data_url_copy_and_server_disabled_state() {
        let button = |text: &str, kind| {
            types::KeyboardInlineButton {
                text: text.into(),
                r#type: kind,
                style: None,
            }
            .into()
        };
        let raw: enums::ReplyMarkup = types::ReplyInlineMarkup {
            force_reply: false,
            rows: vec![
                types::KeyboardInlineButtonRow {
                    buttons: vec![
                        button(
                            "Продолжить",
                            types::InlineButtonTypeCallback {
                                data: vec![0, 255, 7],
                                requires_password: false,
                            }
                            .into(),
                        ),
                        button(
                            "Сайт",
                            types::InlineButtonTypeUrl {
                                url: "https://example.org".into(),
                            }
                            .into(),
                        ),
                    ],
                }
                .into(),
                types::KeyboardInlineButtonRow {
                    buttons: vec![
                        button(
                            "Скопировать",
                            types::InlineButtonTypeCopy {
                                copy_text: "Вымышленный код".into(),
                            }
                            .into(),
                        ),
                        button("Недоступно", enums::InlineButtonType::Disabled),
                    ],
                }
                .into(),
            ],
        }
        .into();
        let Some(BotMarkup::Inline { rows, .. }) = project_markup(Some(&raw)) else {
            panic!("Bot keyboard disappeared from the message model");
        };
        assert_eq!(rows.iter().map(Vec::len).collect::<Vec<_>>(), [2, 2]);
        assert_eq!(
            rows[0][0].action,
            BotButtonAction::Callback {
                data: vec![0, 255, 7],
                requires_password: false
            }
        );
        assert_eq!(
            rows[0][1].action,
            BotButtonAction::Url("https://example.org".into())
        );
        assert_eq!(
            rows[1][0].action,
            BotButtonAction::CopyText("Вымышленный код".into())
        );
        assert_eq!(rows[1][1].action, BotButtonAction::Disabled);
        assert_eq!(rows[0][0].style, BotButtonStyle::Default);
    }

    #[test]
    fn reply_keyboard_flags_and_hide_are_not_confused_with_inline_callbacks() {
        let raw: enums::ReplyMarkup = types::ReplyKeyboardMarkup {
            resize: true,
            single_use: true,
            selective: true,
            persistent: false,
            force_reply: false,
            placeholder: Some("Выберите действие".into()),
            rows: vec![
                types::KeyboardButtonRow {
                    buttons: vec![
                        types::KeyboardButton {
                            text: "Помощь".into(),
                            r#type: enums::ButtonType::Default,
                            style: None,
                        }
                        .into(),
                    ],
                }
                .into(),
            ],
        }
        .into();
        let Some(BotMarkup::Reply {
            rows,
            single_use,
            selective,
            placeholder,
            ..
        }) = project_markup(Some(&raw))
        else {
            panic!("Reply keyboard disappeared from the message model");
        };
        assert_eq!(rows[0][0].action, BotButtonAction::SendText);
        assert!(single_use && selective);
        assert_eq!(placeholder.as_deref(), Some("Выберите действие"));
        let hide: enums::ReplyMarkup = types::ReplyKeyboardHide { selective: true }.into();
        assert_eq!(
            project_markup(Some(&hide)),
            Some(BotMarkup::Hide { selective: true })
        );
    }
    #[test]
    fn callbacks_reject_replaced_keyboards_other_actions_and_password_requirements() {
        use crate::model::{BotCallbackRequest, Conversation};
        let button = |action| crate::model::BotButton {
            text: "Кнопка".into(),
            action,
            style: BotButtonStyle::Default,
            icon: None,
        };
        let keyboard = BotMarkup::Inline {
            force_reply: false,
            rows: vec![vec![button(BotButtonAction::Callback {
                data: vec![0, 255],
                requires_password: false,
            })]],
        };
        let request = BotCallbackRequest {
            target: Conversation::from(7),
            message: 10,
            row: 0,
            column: 0,
            keyboard: keyboard.clone(),
        };
        assert_eq!(callback_data(&request, &keyboard).unwrap(), [0, 255]);
        for action in [
            BotButtonAction::Url("https://example.org".into()),
            BotButtonAction::Disabled,
            BotButtonAction::Callback {
                data: vec![0, 255],
                requires_password: true,
            },
        ] {
            let changed = BotMarkup::Inline {
                force_reply: false,
                rows: vec![vec![button(action)]],
            };
            assert!(callback_data(&request, &changed).is_err());
            let current = BotCallbackRequest {
                keyboard: changed.clone(),
                ..request.clone()
            };
            assert!(callback_data(&current, &changed).is_err());
        }
    }
    #[test]
    fn selective_reply_controls_apply_only_to_the_intended_group_member() {
        let raw: enums::ReplyMarkup = types::ReplyKeyboardHide { selective: true }.into();
        assert!(applicable_markup(Some(&raw), false, false).is_none());
        assert!(applicable_markup(Some(&raw), false, true).is_some());
        assert!(applicable_markup(Some(&raw), true, false).is_some());
    }

    #[test]
    fn reply_buttons_validate_the_active_source_and_never_share_contact_as_text() {
        use crate::model::{BotButton, BotReplyRequest, Conversation};
        let mut message = crate::demo::history(7).remove(0);
        let keyboard = BotMarkup::Reply {
            resize: true,
            single_use: true,
            selective: false,
            persistent: false,
            force_reply: true,
            placeholder: None,
            rows: vec![vec![BotButton {
                text: "Помощь".into(),
                action: BotButtonAction::SendText,
                style: BotButtonStyle::Default,
                icon: None,
            }]],
        };
        message.bot_markup = Some(keyboard.clone());
        let request = BotReplyRequest {
            target: Conversation::from(7),
            message: message.id,
            keyboard,
            row: 0,
            column: 0,
        };
        assert_eq!(
            reply_text(&request, &message).unwrap(),
            ("Помощь".into(), Some(message.id))
        );
        message.id += 1;
        assert!(reply_text(&request, &message).is_err());
        message.id = request.message;
        if let Some(BotMarkup::Reply { rows, .. }) = &mut message.bot_markup {
            rows[0][0].action = BotButtonAction::Unsupported("Запрос контакта");
        }
        let changed = BotReplyRequest {
            keyboard: message.bot_markup.clone().unwrap(),
            ..request
        };
        assert!(reply_text(&changed, &message).is_err());
    }

    #[test]
    fn requested_poll_buttons_preserve_all_optional_quiz_values() {
        for quiz in [None, Some(false), Some(true)] {
            let raw: enums::ReplyMarkup = types::ReplyKeyboardMarkup {
                resize: true,
                single_use: true,
                selective: false,
                persistent: false,
                force_reply: false,
                placeholder: None,
                rows: vec![
                    types::KeyboardButtonRow {
                        buttons: vec![
                            types::KeyboardButton {
                                text: "Вымышленный запрос опроса".into(),
                                style: None,
                                r#type: types::ButtonTypeRequestPoll { quiz }.into(),
                            }
                            .into(),
                        ],
                    }
                    .into(),
                ],
            }
            .into();
            let markup = project_markup(Some(&raw)).unwrap();
            let request = crate::model::BotReplyRequest {
                target: 7.into(),
                message: 77,
                row: 0,
                column: 0,
                keyboard: markup,
            };
            assert_eq!(request.poll_kind().unwrap(), quiz);
        }
    }

    #[test]
    fn requested_poll_checks_source_kind_and_quiz_without_turning_it_into_text() {
        use crate::model::{BotButton, BotReplyRequest, PollDraft, PollQuizDraft};
        for required in [None, Some(false), Some(true)] {
            let keyboard = BotMarkup::Reply {
                rows: vec![vec![BotButton {
                    text: "Создать опрос".into(),
                    action: BotButtonAction::RequestPoll { quiz: required },
                    style: Default::default(),
                    icon: None,
                }]],
                resize: true,
                single_use: true,
                selective: false,
                persistent: false,
                force_reply: false,
                placeholder: None,
            };
            let request = BotReplyRequest {
                target: 7.into(),
                message: 77,
                row: 0,
                column: 0,
                keyboard: keyboard.clone(),
            };
            let mut current = crate::demo::history(7).remove(0);
            current.id = 77;
            current.topic = None;
            current.bot_markup = Some(keyboard);
            assert!(reply_text(&request, &current).is_err());
            for quiz in [false, true] {
                let draft = PollDraft {
                    question: "Вымышленный вопрос".into(),
                    choices: vec!["Первый".into(), "Второй".into()],
                    quiz: quiz.then(|| PollQuizDraft {
                        correct: vec![0],
                        solution: String::new(),
                    }),
                    ..Default::default()
                };
                assert_eq!(
                    validate_poll_reply(&request, &current, &draft).is_ok(),
                    required.is_none_or(|expected| expected == quiz)
                );
                let mut stale = current.clone();
                stale.id += 1;
                assert!(validate_poll_reply(&request, &stale, &draft).is_err());
                stale = current.clone();
                stale.bot_markup = Some(BotMarkup::Hide { selective: false });
                assert!(validate_poll_reply(&request, &stale, &draft).is_err());
                stale = current.clone();
                stale.topic = Some(100);
                assert!(validate_poll_reply(&request, &stale, &draft).is_err());
                assert!(
                    validate_poll_reply(
                        &BotReplyRequest {
                            column: 10,
                            ..request.clone()
                        },
                        &current,
                        &draft
                    )
                    .is_err()
                );
            }
        }
    }
    #[test]
    fn metadata_changes_notify_without_invalidating_history_or_losing_other_status() {
        let initial = crate::model::UpdateStatus {
            revision: 11,
            folders_revision: 22,
            events_revision: 33,
            bot_controls_revision: u64::MAX,
            reconnecting: true,
        };
        let (changes, mut updates) = tokio::sync::watch::channel(initial);
        let commands = types::UpdateBotCommands {
            peer: types::PeerUser { user_id: 7 }.into(),
            bot_id: 7,
            commands: Vec::new(),
        }
        .into();
        let menu = types::UpdateBotMenuButton {
            bot_id: 8,
            button: types::BotMenuButtonDefault {}.into(),
        }
        .into();
        note_metadata_update(&changes, &commands);
        assert!(updates.has_changed().unwrap());
        assert_eq!(updates.borrow_and_update().bot_controls_revision, 0);
        note_metadata_update(&changes, &menu);
        assert!(updates.has_changed().unwrap());
        let current = *updates.borrow_and_update();
        assert_eq!(current.bot_controls_revision, 1);
        assert_eq!(current.revision, initial.revision);
        assert_eq!(current.folders_revision, initial.folders_revision);
        assert_eq!(current.events_revision, initial.events_revision);
        assert!(current.reconnecting);
        note_metadata_update(&changes, &types::UpdatePtsChanged {}.into());
        assert!(!updates.has_changed().unwrap());
    }
    #[test]
    fn contact_button_projects_to_an_explicit_request_and_never_to_text() {
        let raw: enums::ReplyMarkup = types::ReplyKeyboardMarkup {
            resize: true,
            single_use: true,
            selective: false,
            persistent: false,
            force_reply: false,
            placeholder: None,
            rows: vec![
                types::KeyboardButtonRow {
                    buttons: vec![
                        types::KeyboardButton {
                            text: "Поделиться вымышленным контактом".into(),
                            style: None,
                            r#type: enums::ButtonType::RequestPhone,
                        }
                        .into(),
                    ],
                }
                .into(),
            ],
        }
        .into();
        let request = crate::model::BotReplyRequest {
            target: 7.into(),
            message: 20,
            row: 0,
            column: 0,
            keyboard: project_markup(Some(&raw)).unwrap(),
        };
        assert!(request.contact_request().is_ok());
        let mut source = crate::demo::history(7).remove(0);
        source.id = 20;
        source.bot_markup = Some(request.keyboard.clone());
        assert!(validate_reply_source(&request, &source).is_ok());
        assert!(reply_text(&request, &source).is_err());
        source.id += 1;
        assert!(validate_reply_source(&request, &source).is_err());
    }
}
