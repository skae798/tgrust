use super::*;
use crate::model::ChatKind;
use crate::model::{
    BotButtonAction, BotButtonStyle, BotCallbackAnswer, BotCallbackRequest, BotMarkup,
    BotReplyRequest,
};

#[cfg(test)]
pub(super) type LinkHook = Rc<dyn Fn(&str)>;

pub(super) struct Pending {
    pub(super) token: Rc<()>,
    pub(super) request: BotCallbackRequest,
    pub(super) keyboard: glib::WeakRef<gtk::Box>,
    pub(super) cancel: Option<oneshot::Sender<()>>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(());
        }
    }
}

pub(super) struct Owned {
    token: Rc<()>,
    cancel: Option<oneshot::Sender<()>>,
}
impl Owned {
    pub(super) fn start() -> (Self, Rc<()>, oneshot::Receiver<()>) {
        let (cancel, cancelled) = oneshot::channel();
        let token = Rc::new(());
        (
            Self {
                token: token.clone(),
                cancel: Some(cancel),
            },
            token,
            cancelled,
        )
    }

    pub(super) fn matches(&self, token: &Rc<()>) -> bool {
        Rc::ptr_eq(&self.token, token)
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(());
        }
    }
}

impl Ui {
    fn open_bot_link(self: &Rc<Self>, uri: &str) {
        let Some(uri) = crate::links::normalize(uri) else {
            return;
        };
        #[cfg(test)]
        {
            let hook = self.bot_link_hook.borrow().clone();
            if let Some(hook) = hook {
                hook(&uri);
                return;
            }
        }
        self.open_message_link(&uri);
    }

    pub(super) fn retain_bot_requests(&self) {
        let messages = self.messages.borrow();
        self.bot_requests
            .borrow_mut()
            .retain(|(target, id), pending| {
                self.selection.get() == Some(target.chat)
                    && messages.get(id).is_some_and(|message| {
                        message.bot_markup.as_ref() == Some(&pending.request.keyboard)
                    })
            });
        drop(messages);
        self.retain_bot_password_prompt();
    }

    pub(super) fn inline_bot_keyboard(
        self: &Rc<Self>,
        chat: i64,
        message: &Message,
    ) -> Option<gtk::Widget> {
        let markup = message.bot_markup.as_ref()?;
        let BotMarkup::Inline { rows, .. } = markup else {
            return None;
        };
        if rows.is_empty() {
            return None;
        }
        let keyboard = gtk::Box::new(gtk::Orientation::Vertical, 4);
        keyboard.set_widget_name(&format!("bot-inline-{}", message.id));
        keyboard.add_css_class("bot-keyboard");
        let snapshot = Rc::new(markup.clone());
        let id = message.id;
        let target = Conversation {
            chat,
            topic: message.topic,
        };
        if let Some(pending) = self.bot_requests.borrow_mut().get_mut(&(target, id)) {
            pending.keyboard.set(Some(&keyboard));
            keyboard.set_sensitive(false);
        }
        for (r, buttons) in rows.iter().enumerate() {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            row.set_homogeneous(true);
            for (c, item) in buttons.iter().enumerate() {
                let title = gtk::Label::builder()
                    .label(&item.text)
                    .wrap(true)
                    .wrap_mode(gtk::pango::WrapMode::WordChar)
                    .max_width_chars(24)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .lines(2)
                    .build();
                let button = gtk::Button::builder().child(&title).hexpand(true).build();
                button.set_widget_name(&format!("bot-button-{id}-{r}-{c}"));
                button.set_tooltip_text(Some(&item.text));
                match item.style {
                    BotButtonStyle::Primary => button.add_css_class("suggested-action"),
                    BotButtonStyle::Danger => button.add_css_class("destructive-action"),
                    BotButtonStyle::Success => button.add_css_class("success"),
                    BotButtonStyle::Default => {}
                }
                let unavailable = match &item.action {
                    BotButtonAction::Disabled => Some("Кнопка отключена ботом".to_owned()),
                    BotButtonAction::Unsupported(kind) => {
                        Some(format!("Пока не поддерживается: {kind}"))
                    }
                    BotButtonAction::RequestPoll { .. } => {
                        Some("Запрос опроса доступен в личной клавиатуре бота".into())
                    }
                    BotButtonAction::RequestContact => {
                        Some("Запрос контакта доступен в личной клавиатуре бота".into())
                    }
                    _ => None,
                };
                if let Some(reason) = unavailable {
                    button.set_sensitive(false);
                    button.set_tooltip_text(Some(&format!("{} · {reason}", item.text)));
                }
                button.connect_clicked(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    #[weak]
                    keyboard,
                    #[strong]
                    snapshot,
                    move |_| ui.activate_bot_button(&keyboard, chat, id, r, c, &snapshot)
                ));
                row.append(&button);
            }
            keyboard.append(&row);
        }
        Some(keyboard.upcast())
    }

    fn activate_bot_button(
        self: &Rc<Self>,
        keyboard: &gtk::Box,
        chat: i64,
        id: i32,
        row: usize,
        column: usize,
        snapshot: &BotMarkup,
    ) {
        if self.selection.get() != Some(chat)
            || !keyboard.is_mapped()
            || !keyboard.is_ancestor(&self.history)
        {
            return;
        }
        let target = {
            let messages = self.messages.borrow();
            let Some(message) = messages
                .get(&id)
                .filter(|message| message.bot_markup.as_ref() == Some(snapshot))
            else {
                return;
            };
            Conversation {
                chat,
                topic: message.topic,
            }
        };
        if self.bot_requests.borrow().contains_key(&(target, id)) {
            return;
        }
        let BotMarkup::Inline { rows, .. } = snapshot else {
            return;
        };
        let Some(button) = rows.get(row).and_then(|row| row.get(column)) else {
            return;
        };
        match &button.action {
            BotButtonAction::Callback {
                requires_password: true,
                ..
            } => {
                self.prompt_bot_password(
                    keyboard,
                    BotCallbackRequest {
                        target,
                        message: id,
                        row,
                        column,
                        keyboard: snapshot.clone(),
                    },
                );
            }
            BotButtonAction::Url(uri) => self.open_bot_link(uri),
            BotButtonAction::UserProfile(user) if *user > 0 => {
                self.open_bot_user_profile(
                    *user,
                    BotCallbackRequest {
                        target,
                        message: id,
                        row,
                        column,
                        keyboard: snapshot.clone(),
                    },
                );
            }
            BotButtonAction::CopyText(text) => {
                gtk::prelude::WidgetExt::display(keyboard)
                    .clipboard()
                    .set_text(text);
                self.toast("Текст кнопки скопирован");
            }
            BotButtonAction::Callback {
                requires_password: false,
                data,
            } => {
                let request = BotCallbackRequest {
                    target,
                    message: id,
                    row,
                    column,
                    keyboard: snapshot.clone(),
                };
                let client = self.client.borrow().clone();
                let demo = self.is_demo.get();
                let alert = data == &[2];
                let count = if demo {
                    self.demo_bot_callback_count.get().wrapping_add(1)
                } else {
                    0
                };
                if demo {
                    self.demo_bot_callback_count.set(count);
                }
                let fetch = {
                    let request = request.clone();
                    async move {
                        if demo {
                            tokio::time::sleep(Duration::from_millis(120)).await;
                            Ok(BotCallbackAnswer {
                                message: Some(format!("Демонстрационное действие {count}")),
                                alert,
                                url: None,
                            })
                        } else {
                            client
                                .context("Нет подключения к Telegram")?
                                .bot_callback(request)
                                .await
                        }
                    }
                };
                self.run_bot_callback_with(request, keyboard, fetch);
            }
            _ => {}
        }
    }

    pub(super) fn run_bot_callback_with<F>(
        self: &Rc<Self>,
        request: BotCallbackRequest,
        keyboard: &gtk::Box,
        fetch: F,
    ) where
        F: Future<Output = Result<BotCallbackAnswer>> + Send + 'static,
    {
        let key = (request.target, request.message);
        if self.bot_requests.borrow().contains_key(&key) {
            return;
        }
        let Some(view) = self.conversation() else {
            return;
        };
        let (cancel, cancelled) = oneshot::channel();
        let token = Rc::new(());
        self.bot_requests.borrow_mut().insert(
            key,
            Pending {
                token: token.clone(),
                request: request.clone(),
                keyboard: keyboard.downgrade(),
                cancel: Some(cancel),
            },
        );
        keyboard.set_sensitive(false);
        self.job(async move {
            tokio::select! {
                biased;
                _ = cancelled => anyhow::bail!("Запрос кнопки отменён"),
                result = tokio::time::timeout(Duration::from_secs(15), fetch) => result.context("Бот не ответил вовремя")?,
            }
        }, move |ui, result| {
            let pending = {
                let mut requests = ui.bot_requests.borrow_mut();
                if !requests.get(&key).is_some_and(|pending| Rc::ptr_eq(&pending.token, &token)) { return; }
                requests.remove(&key).unwrap()
            };
            if let Some(keyboard) = pending.keyboard.upgrade() { keyboard.set_sensitive(true); }
            if ui.conversation() != Some(view)
                || !ui.messages.borrow().get(&key.1).is_some_and(|message| message.bot_markup.as_ref() == Some(&request.keyboard)) { return; }
            match result {
                Ok(answer) => {
                    if let Some(text) = answer.message.filter(|text| !text.is_empty()) {
                        if answer.alert {
                            if let Some(window) = ui.window.upgrade() {
                                let dialog = adw::AlertDialog::builder().heading("Сообщение бота")
                                    .heading_use_markup(false)
                                    .body_use_markup(false).body(&text).build();
                                dialog.add_response("close", "Закрыть");
                                dialog.set_close_response("close");
                                dialog.set_default_response(Some("close"));
                                dialog.present(Some(&window));
                            }
                        } else { ui.toast(&text); }
                    }
                    if let Some(uri) = answer.url { ui.open_bot_link(&uri); }
                }
                Err(error) => ui.toast(&format!("Не удалось получить ответ бота. {error}")),
            }
        });
    }
    pub(super) fn load_bot_commands(self: &Rc<Self>, chat: i64) {
        let client = self.client.borrow().clone();
        let demo = self.is_demo.get();
        self.load_bot_commands_with(chat, async move {
            let profile = if demo {
                demo::peer_profile(chat).context("Бот недоступен")?
            } else {
                client
                    .context("Нет подключения к Telegram")?
                    .peer_profile(chat)
                    .await?
            };
            anyhow::ensure!(
                matches!(profile.kind, ChatKind::Bot | ChatKind::Group) && profile.id == chat,
                "Бот больше недоступен"
            );
            Ok((profile.bot_commands, profile.bot_menu_kind))
        });
    }

    pub(super) fn refresh_bot_controls(
        self: &Rc<Self>,
        previous: UpdateStatus,
        current: UpdateStatus,
    ) {
        if current.bot_controls_revision != previous.bot_controls_revision
            && let Some(target) = self.conversation()
            && self
                .chat_view(target.chat)
                .is_some_and(|chat| matches!(chat.kind, ChatKind::Bot | ChatKind::Group))
        {
            self.load_bot_commands(target.chat);
        }
    }

    pub(super) fn load_bot_commands_with(
        self: &Rc<Self>,
        chat: i64,
        fetch: impl Future<Output = Result<(Vec<crate::model::BotCommand>, crate::model::BotMenuKind)>>
        + Send
        + 'static,
    ) {
        self.bot_menu_button.popdown();
        self.bot_menu_request.take();
        self.bot_menu_commands.borrow_mut().clear();
        self.update_bot_suggestions();
        let bot = self
            .chat_view(chat)
            .is_some_and(|chat| matches!(chat.kind, ChatKind::Bot | ChatKind::Group));
        self.bot_menu_button.set_visible(bot);
        if !bot {
            self.bot_menu_button.set_popover(None::<&gtk::Popover>);
            return;
        }
        let loading = gtk::Box::new(gtk::Orientation::Vertical, 0);
        loading.append(&gtk::Label::new(Some("Загрузка команд…")));
        self.bot_menu_button
            .set_popover(Some(&crate::action_menu::popover(&loading)));
        self.update_send_button();
        let generation = self.generation.get();
        let (cancel, cancelled) = oneshot::channel();
        let token = Rc::new(());
        self.bot_menu_request.replace(Some(Owned {
            token: token.clone(),
            cancel: Some(cancel),
        }));
        self.job(async move {
            tokio::select! {
                biased;
                _ = cancelled => anyhow::bail!("Загрузка команд отменена"),
                result = tokio::time::timeout(Duration::from_secs(15), fetch) => result.context("Бот не прислал команды вовремя")?,
            }
        }, move |ui, result| {
            if ui.generation.get() != generation || ui.selection.get() != Some(chat)
                || !ui.bot_menu_request.borrow().as_ref().is_some_and(|request| Rc::ptr_eq(&request.token, &token)) { return; }
            ui.bot_menu_request.take();
            let Some(target) = ui.conversation() else {
                ui.bot_menu_button.set_popover(None::<&gtk::Popover>);
                return;
            };
            let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
            content.add_css_class("action-list");
            let popover = crate::action_menu::popover(&content);
            let mut initial = None;
            match result {
                Ok((commands, kind)) => {
                    ui.bot_menu_commands.replace(commands.clone());
                    ui.update_bot_suggestions();
                    if commands.is_empty() { content.append(&gtk::Label::new(Some("Боты не прислали команды"))); }
                    if let crate::model::BotMenuKind::WebApp { text, .. } = kind {
                        let web = crate::action_menu::button(&text, "applications-internet-symbolic");
                        web.set_sensitive(false);
                        web.set_tooltip_text(Some("Веб-приложения ботов пока не поддерживаются"));
                        content.append(&web);
                    }
                    for command in commands {
                        let label = format!("{} · {}", command.name, command.description);
                        let button = crate::action_menu::button(&label, "system-run-symbolic");
                        button.set_widget_name(&format!("bot-command-{}", command.name.trim_start_matches('/')));
                        // The menu button gates pending sends and write access.
                        // A child-level snapshot would stay disabled after ACK.
                        button.connect_clicked(glib::clone!(
                            #[weak] ui,
                            #[weak] popover,
                            move |_| {
                                if !popover.is_mapped() || ui.generation.get() != generation || ui.conversation() != Some(target) { return; }
                                popover.popdown();
                                ui.send_bot_text(target, command.name.clone(), None);
                                ui.focus_composer();
                            }
                        ));
                        if initial.is_none() { initial = Some(button.clone()); }
                        content.append(&button);
                    }
                }
                Err(error) => {
                    let message = gtk::Label::builder().label(format!("Не удалось получить команды. {error}")).wrap(true).max_width_chars(32).build();
                    content.append(&message);
                }
            }
            let reload = crate::action_menu::button("Обновить команды", "view-refresh-symbolic");
            reload.connect_clicked(glib::clone!(#[weak] ui, #[weak] popover, move |_| {
                if !popover.is_mapped() || ui.generation.get() != generation || ui.selection.get() != Some(chat) { return; }
                popover.popdown(); ui.load_bot_commands(chat);
            }));
            content.append(&reload);
            popover.set_default_widget(initial.as_ref().or(Some(&reload)));
            ui.bot_menu_button.set_popover(Some(&popover));
            ui.update_send_button();
        });
    }

    fn send_bot_text(
        self: &Rc<Self>,
        target: Conversation,
        text: String,
        source: Option<BotReplyRequest>,
    ) {
        let reply_to = source.as_ref().and_then(|request| {
            matches!(
                request.keyboard,
                BotMarkup::Reply {
                    force_reply: true,
                    ..
                }
            )
            .then_some(request.message)
        });
        if self.conversation() != Some(target)
            || !self.input.is_sensitive()
            || self.sending.get()
            || self.slow_mode_remaining(target.chat).is_some()
            || self.bot_send_requests.borrow().contains_key(&target)
        {
            return;
        }
        let content = FormattedText {
            text,
            spans: Vec::new(),
        };
        let ids = self.bot_send_attempts.borrow_mut().begin(
            target,
            source.clone(),
            &content,
            reply_to,
            || (i64::from(glib::random_int()) << 32) | i64::from(glib::random_int()) | 1,
        );
        let request = crate::model::OutgoingMessage {
            target,
            text: content.clone(),
            uploads: Vec::new(),
            reply_to,
            random_ids: ids.clone(),
        };
        let client = self.client.borrow().clone();
        let demo_message = if self.is_demo.get() {
            let mut message = demo::history(7).remove(0);
            message.id = self.next_demo_message();
            message.topic = target.topic;
            message.text = content.text;
            message.styles.clear();
            message.links.clear();
            message.bot_markup = None;
            message.outgoing = true;
            message.self_authored = true;
            message.sender = demo::OWN_NAME.into();
            message.sender_avatar = Some(demo::OWN_AVATAR);
            message.timestamp = demo::now();
            message.can_edit = true;
            message.can_delete = true;
            message.reply_to = reply_to;
            Some(message)
        } else {
            None
        };
        let (cancel, cancelled) = oneshot::channel();
        let token = Rc::new(());
        self.bot_send_requests.borrow_mut().insert(
            target,
            Owned {
                token: token.clone(),
                cancel: Some(cancel),
            },
        );
        self.history_cache.borrow_mut().remove_conversation(target);
        self.bot_menu_button.set_sensitive(false);
        self.bot_reply_panel.set_sensitive(false);
        let send_ids = ids.clone();
        self.job(async move {
            let send = async move {
                if let Some(message) = demo_message {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    Ok(vec![message])
                } else {
                    let client = client.context("Нет подключения к Telegram")?;
                    if let Some(source) = source { client.bot_reply(source, send_ids[0]).await }
                    else { client.send(request).await }
                }
            };
            tokio::select! {
                biased;
                _ = cancelled => anyhow::bail!("Отправка команды отменена"),
                result = tokio::time::timeout(Duration::from_secs(30), send) => result.context("Telegram не подтвердил отправку команды")?,
            }
        }, move |ui, result| {
            if !ui.bot_send_requests.borrow().get(&target).is_some_and(|request| Rc::ptr_eq(&request.token, &token)) { return; }
            ui.bot_send_requests.borrow_mut().remove(&target);
            if ui.conversation() == Some(target) {
                ui.update_send_button();
            }
            match result {
                Ok(messages) => {
                    ui.bot_send_attempts.borrow_mut().delivered(target, &ids);
                    ui.consume_bot_reply(target);
                    if ui.is_demo.get() {
                        ui.demo_messages.borrow_mut().entry(target.chat).or_insert_with(|| demo::history(target.chat)).extend(messages);
                    }
                    ui.history_cache.borrow_mut().remove_conversation(target);
                    if ui.conversation() == Some(target) { ui.load_history(None); }
                    ui.refresh_chats();
                }
                Err(error) => ui.toast(&format!("Не удалось отправить команду. {error}")),
            }
        });
    }
}

/// An uncertain send may reuse its random ID only for the same source keyboard.
#[derive(Default)]
pub(super) struct SendAttempts {
    attempts: send_attempts::Attempts,
    sources: HashMap<Conversation, Option<BotReplyRequest>>,
}
impl SendAttempts {
    pub(super) fn begin(
        &mut self,
        target: Conversation,
        source: Option<BotReplyRequest>,
        text: &FormattedText,
        reply: Option<i32>,
        new_id: impl FnMut() -> i64,
    ) -> Vec<i64> {
        if self.sources.get(&target) != Some(&source) {
            self.attempts.forget(target);
            self.sources.insert(target, source);
        }
        self.attempts.begin(target, text, reply, &[], new_id)
    }
    pub(super) fn delivered(&mut self, target: Conversation, ids: &[i64]) {
        self.attempts.delivered(target, ids);
    }
}

impl Ui {
    pub(super) fn bot_input_hint(&self) -> Option<String> {
        let target = self.conversation()?;
        if !self.bot_reply_toggle.is_visible() || !self.bot_reply_toggle.is_active() {
            return None;
        }
        let source = self.bot_reply_source.borrow();
        let (current, source) = source.as_ref()?;
        if *current != target {
            return None;
        }
        let placeholder = match source.bot_markup.as_ref()? {
            BotMarkup::Reply { placeholder, .. } => placeholder,
            BotMarkup::ForceReply { placeholder, .. }
                if self
                    .replies
                    .borrow()
                    .get(&target)
                    .is_some_and(|reply| reply.id == source.id) =>
            {
                placeholder
            }
            _ => return None,
        };
        let text: String = placeholder
            .as_ref()?
            .chars()
            .take(64)
            .map(|ch| {
                if ch.is_whitespace() || ch.is_control() {
                    ' '
                } else {
                    ch
                }
            })
            .collect();
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    }

    pub(super) fn load_bot_reply(self: &Rc<Self>) {
        self.bot_reply_request.take();
        self.bot_reply_source.take();
        self.bot_reply_toggle.set_visible(false);
        self.bot_reply_toggle.set_active(false);
        self.bot_reply_scroll.set_visible(false);
        self.update_composer_placeholder();
        let Some(target) = self.conversation() else {
            return;
        };
        if !self
            .chat_view(target.chat)
            .is_some_and(|chat| chat.kind == ChatKind::Bot)
        {
            return;
        }
        let client = self.client.borrow().clone();
        let demo = self.is_demo.get().then(|| {
            self.demo_messages
                .borrow()
                .get(&target.chat)
                .cloned()
                .unwrap_or_else(|| demo::history(target.chat))
        });
        let generation = self.generation.get();
        let (cancel, cancelled) = oneshot::channel();
        let token = Rc::new(());
        self.bot_reply_request.replace(Some(Owned {
            token: token.clone(),
            cancel: Some(cancel),
        }));
        self.job(async move {
            let fetch = async move {
                if let Some(messages) = demo { Ok(messages.into_iter().rev().find(|message| is_reply_source(message) && message.topic == target.topic)) }
                else { client.context("Нет подключения к Telegram")?.bot_reply_keyboard(target).await }
            };
            tokio::select! {
                biased;
                _ = cancelled => anyhow::bail!("Загрузка клавиатуры отменена"),
                result = tokio::time::timeout(Duration::from_secs(15), fetch) => result.context("Поиск клавиатуры занял слишком много времени")?,
            }
        }, move |ui, result| {
            if ui.generation.get() != generation || ui.conversation() != Some(target)
                || !ui.bot_reply_request.borrow().as_ref().is_some_and(|request| Rc::ptr_eq(&request.token, &token)) { return; }
            ui.bot_reply_request.take();
            match result {
                Ok(Some(source)) => ui.apply_bot_reply(target, source),
                Ok(None) => {},
                Err(_) => ui.toast("Не удалось загрузить клавиатуру бота. Откройте чат снова для повтора"),
            }
        });
    }

    pub(super) fn sync_bot_reply_from_messages(self: &Rc<Self>) {
        let Some(target) = self.conversation() else {
            return;
        };
        // Older unread pages cannot establish which keyboard is currently active.
        if self.has_newer.get() || self.bot_reply_request.borrow().is_some() {
            return;
        }
        let source = self
            .messages
            .borrow()
            .values()
            .rev()
            .find(|message| is_reply_source(message) && message.topic == target.topic)
            .cloned();
        if let Some(source) = source {
            self.apply_bot_reply(target, source);
        }
    }

    pub(super) fn apply_bot_reply(self: &Rc<Self>, target: Conversation, source: Message) {
        if self.conversation() != Some(target)
            || source.topic != target.topic
            || !is_reply_source(&source)
        {
            return;
        }
        if self
            .bot_reply_source
            .borrow()
            .as_ref()
            .is_some_and(|(current, previous)| {
                *current == target
                    && (previous.id > source.id
                        || (previous.id == source.id && previous.bot_markup == source.bot_markup))
            })
        {
            return;
        }
        let markup = source.bot_markup.clone().unwrap();
        let visible = !matches!(markup, BotMarkup::Hide { .. });
        let open = self
            .bot_reply_visibility
            .borrow()
            .get(&target)
            .filter(|(id, previous, _)| *id == source.id && previous == &markup)
            .map_or(visible, |(_, _, open)| *open);
        self.bot_reply_source
            .replace(Some((target, source.clone())));
        self.bot_reply_toggle.set_visible(visible);
        self.bot_reply_toggle.set_active(open);
        while let Some(child) = self.bot_reply_panel.first_child() {
            self.bot_reply_panel.remove(&child);
        }
        self.bot_reply_panel.set_sensitive(
            self.input.is_sensitive()
                && !self.sending.get()
                && self.slow_mode_remaining(target.chat).is_none()
                && !self.bot_send_requests.borrow().contains_key(&target),
        );
        if let BotMarkup::Reply { rows, .. } = &markup {
            for (r, items) in rows.iter().enumerate() {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
                row.set_homogeneous(true);
                for (c, item) in items.iter().enumerate() {
                    let label = gtk::Label::builder()
                        .label(&item.text)
                        .wrap(true)
                        .wrap_mode(gtk::pango::WrapMode::WordChar)
                        .max_width_chars(24)
                        .build();
                    let button = gtk::Button::builder().child(&label).hexpand(true).build();
                    button.set_widget_name(&format!("bot-reply-{}-{r}-{c}", source.id));
                    match item.style {
                        BotButtonStyle::Primary => button.add_css_class("suggested-action"),
                        BotButtonStyle::Danger => button.add_css_class("destructive-action"),
                        BotButtonStyle::Success => button.add_css_class("success"),
                        BotButtonStyle::Default => {}
                    }
                    if let BotButtonAction::Unsupported(kind) = &item.action {
                        button.set_sensitive(false);
                        button.set_tooltip_text(Some(&format!("Пока не поддерживается: {kind}")));
                    }
                    if matches!(
                        item.action,
                        BotButtonAction::RequestPoll { .. } | BotButtonAction::RequestContact
                    ) && !self
                        .chat_view(target.chat)
                        .is_some_and(|chat| chat.kind == ChatKind::Bot)
                    {
                        button.set_sensitive(false);
                        button
                            .set_tooltip_text(Some("Запрос доступен только в личном чате с ботом"));
                    }
                    let request = BotReplyRequest {
                        target,
                        message: source.id,
                        keyboard: markup.clone(),
                        row: r,
                        column: c,
                    };
                    button.connect_clicked(glib::clone!(
                        #[weak(rename_to = ui)]
                        self,
                        move |button| {
                            if !button.is_mapped()
                                || !button.is_ancestor(&ui.bot_reply_panel)
                                || ui.conversation() != Some(target)
                            {
                                return;
                            }
                            let current = ui.bot_reply_source.borrow().as_ref().is_some_and(
                                |(target, source)| {
                                    *target == request.target
                                        && source.id == request.message
                                        && source.bot_markup.as_ref() == Some(&request.keyboard)
                                },
                            );
                            let BotMarkup::Reply { rows, .. } = &request.keyboard else {
                                return;
                            };
                            let item = &rows[request.row][request.column];
                            if current {
                                match item.action {
                                    BotButtonAction::SendText => ui.send_bot_text(
                                        target,
                                        item.text.clone(),
                                        Some(request.clone()),
                                    ),
                                    BotButtonAction::RequestPoll { .. } => {
                                        ui.create_poll_request(Some(request.clone()))
                                    }
                                    BotButtonAction::RequestContact => {
                                        ui.share_bot_contact(request.clone())
                                    }
                                    _ => {}
                                }
                            }
                        }
                    ));
                    row.append(&button);
                }
                self.bot_reply_panel.append(&row);
            }
        } else if let BotMarkup::ForceReply { .. } = &markup {
            let button = gtk::Button::with_label("Ответить боту");
            let reply = crate::model::Reply {
                id: source.id,
                preview: source.reply_preview(),
            };
            let source_id = source.id;
            button.connect_clicked(glib::clone!(
                #[weak(rename_to = ui)]
                self,
                move |button| {
                    if !button.is_mapped()
                        || ui.conversation() != Some(target)
                        || !ui
                            .bot_reply_source
                            .borrow()
                            .as_ref()
                            .is_some_and(|(_, source)| source.id == source_id)
                    {
                        return;
                    }
                    ui.replies.borrow_mut().insert(target, reply.clone());
                    ui.update_send_button();
                    ui.input.grab_focus();
                }
            ));
            self.bot_reply_panel.append(&button);
        }
        self.bot_reply_visibility
            .borrow_mut()
            .insert(target, (source.id, markup, open));
        self.bot_reply_panel.set_visible(true);
        self.bot_reply_scroll.set_visible(visible && open);
        self.update_composer_placeholder();
    }

    pub(super) fn validate_demo_bot_poll(
        &self,
        request: &BotReplyRequest,
        draft: &crate::model::PollDraft,
    ) -> Result<()> {
        anyhow::ensure!(
            self.chat_view(request.target.chat)
                .is_some_and(|chat| chat.kind == ChatKind::Bot),
            "Опрос по кнопке доступен только в личном чате с ботом"
        );
        let histories = self.demo_messages.borrow();
        let current = histories
            .get(&request.target.chat)
            .and_then(|history| {
                history
                    .iter()
                    .filter(|message| {
                        message.topic == request.target.topic && is_reply_source(message)
                    })
                    .max_by_key(|message| message.id)
            })
            .context("Клавиатура ответов больше недоступна")?;
        anyhow::ensure!(
            current.id == request.message && current.bot_markup.as_ref() == Some(&request.keyboard),
            "Клавиатура бота изменилась. Откройте её снова"
        );
        request.validate_poll_kind(draft)
    }

    pub(super) fn consume_bot_reply_source(&self, request: &BotReplyRequest) {
        let same = self
            .bot_reply_visibility
            .borrow()
            .get(&request.target)
            .is_some_and(|(id, keyboard, _)| {
                *id == request.message && keyboard == &request.keyboard
            });
        if same {
            self.consume_bot_reply(request.target);
        }
    }

    pub(super) fn consume_bot_reply(&self, target: Conversation) {
        let single = {
            let mut visibility = self.bot_reply_visibility.borrow_mut();
            if let Some((_, markup, open)) = visibility.get_mut(&target)
                && matches!(
                    markup,
                    BotMarkup::Reply {
                        single_use: true,
                        ..
                    } | BotMarkup::ForceReply {
                        single_use: true,
                        ..
                    }
                )
            {
                *open = false;
                true
            } else {
                false
            }
        };
        if single && self.conversation() == Some(target) {
            self.bot_reply_toggle.set_active(false);
        }
    }
}

fn is_reply_source(message: &Message) -> bool {
    !message.outgoing
        && matches!(
            message.bot_markup,
            Some(BotMarkup::Reply { .. } | BotMarkup::Hide { .. } | BotMarkup::ForceReply { .. })
        )
}

pub(super) fn command_query(text: &str) -> Option<String> {
    let query = text.strip_prefix('/')?;
    (query.len() <= 65
        && query
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'@')
        && query.bytes().filter(|byte| *byte == b'@').count() <= 1)
        .then(|| text.to_ascii_lowercase())
}

impl Ui {
    pub(super) fn install_bot_suggestion_navigation(self: &Rc<Self>) {
        let keys = gtk::EventControllerKey::new();
        keys.set_name(Some("bot-suggestion-navigation"));
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| {
                use gtk::gdk::Key;
                if key == Key::Escape {
                    ui.bot_suggestion_scroll.set_visible(false);
                    ui.input.grab_focus();
                    return glib::Propagation::Stop;
                }
                if !matches!(key, Key::Up | Key::Down) {
                    return glib::Propagation::Proceed;
                }
                let row = ui
                    .bot_suggestions
                    .root()
                    .and_then(|root| root.focus())
                    .and_then(|focus| focus.ancestor(gtk::ListBoxRow::static_type()))
                    .and_downcast::<gtk::ListBoxRow>();
                let Some(row) = row else {
                    return glib::Propagation::Proceed;
                };
                if key == Key::Up && row.index() == 0 {
                    ui.input.grab_focus();
                } else {
                    let next = row.index() + if key == Key::Up { -1 } else { 1 };
                    if let Some(button) = ui
                        .bot_suggestions
                        .row_at_index(next)
                        .and_then(|row| row.child())
                    {
                        button.grab_focus();
                    }
                }
                glib::Propagation::Stop
            }
        ));
        self.bot_suggestions.add_controller(keys);
    }

    pub(super) fn focus_bot_suggestion(&self) -> bool {
        self.bot_suggestions
            .first_child()
            .and_then(|row| row.first_child())
            .is_some_and(|button| button.grab_focus())
    }

    pub(super) fn update_bot_suggestions(self: &Rc<Self>) {
        while let Some(row) = self.bot_suggestions.first_child() {
            self.bot_suggestions.remove(&row);
        }
        self.bot_suggestion_scroll.set_visible(false);
        if !self.input.is_sensitive() {
            return;
        }
        let original = editor_text(&self.input.buffer());
        let Some(query) = command_query(&original.text) else {
            return;
        };
        let Some(target) = self.conversation() else {
            return;
        };
        let generation = self.generation.get();
        for command in self
            .bot_menu_commands
            .borrow()
            .iter()
            .filter(|command| command.name.to_ascii_lowercase().starts_with(&query))
            .take(8)
        {
            let button = crate::action_menu::button(
                &format!("{} · {}", command.name, command.description),
                "system-run-symbolic",
            );
            button.set_widget_name(&format!(
                "bot-suggestion-{}",
                command.name.trim_start_matches('/')
            ));
            let row = gtk::ListBoxRow::builder()
                .child(&button)
                .activatable(false)
                .selectable(false)
                .build();
            button.connect_clicked(glib::clone!(
                #[weak(rename_to = ui)]
                self,
                #[strong]
                command,
                #[strong]
                original,
                move |button| {
                    if !button.is_mapped()
                        || !button.is_ancestor(&ui.bot_suggestions)
                        || ui.generation.get() != generation
                        || ui.conversation() != Some(target)
                        || !ui.input.is_sensitive()
                        || editor_text(&ui.input.buffer()) != original
                    {
                        return;
                    }
                    ui.input.buffer().set_text(&format!("{} ", command.name));
                    ui.input.grab_focus();
                }
            ));
            self.bot_suggestions.append(&row);
        }
        self.bot_suggestion_scroll
            .set_visible(self.bot_suggestions.first_child().is_some());
    }
}

#[cfg(test)]
mod metadata_tests {
    use super::super::bot_tests::{named, scene, settle};
    use super::*;

    #[test]
    #[ignore = "requires an isolated graphical display"]
    fn metadata_reload_during_a_send_keeps_commands_usable_after_acknowledgement() {
        gtk::test_synced(|| {
            let (window, ui, _) = scene("io.github.skae798.tgrust.BotMetadataPendingSend");
            settle(|| ui.bot_menu_request.borrow().is_none());
            let target = Conversation::from(7);
            let (cancel, _cancelled) = oneshot::channel();
            ui.bot_send_requests.borrow_mut().insert(
                target,
                Owned {
                    token: Rc::new(()),
                    cancel: Some(cancel),
                },
            );
            ui.update_send_button();
            assert!(!ui.bot_menu_button.is_sensitive());
            ui.refresh_bot_controls(
                UpdateStatus::default(),
                UpdateStatus {
                    bot_controls_revision: 1,
                    ..Default::default()
                },
            );
            settle(|| ui.bot_menu_request.borrow().is_none());
            let menu = ui.bot_menu_button.popover().unwrap();
            let command = named(menu.upcast_ref(), "bot-command-help")
                .unwrap()
                .downcast::<gtk::Button>()
                .unwrap();
            assert!(!command.is_sensitive());
            ui.bot_send_requests.borrow_mut().remove(&target);
            ui.update_send_button();
            assert!(ui.bot_menu_button.is_sensitive());
            assert!(
                command.is_sensitive(),
                "A refreshed command stayed disabled after the pending send completed"
            );
            ui.bot_menu_button.popup();
            settle(|| menu.is_mapped());
            assert!(command.grab_focus());
            command.emit_clicked();
            settle(|| {
                ui.bot_send_requests.borrow().is_empty()
                    && ui
                        .messages
                        .borrow()
                        .values()
                        .any(|message| message.outgoing && message.text == "/help")
            });
            assert_eq!(
                ui.messages
                    .borrow()
                    .values()
                    .filter(|message| message.outgoing && message.text == "/help")
                    .count(),
                1
            );
            assert_eq!(editor_text(&ui.input.buffer()).text, "Несвязанный черновик");
            window.close();
        });
    }
}
