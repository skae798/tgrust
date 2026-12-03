use super::*;
use crate::model::{
    BotCallbackAnswer, BotCallbackRequest, BotMarkup, BotPasswordHint, CloudPassword,
};
use std::pin::Pin;

type Work<T> = Pin<Box<dyn Future<Output = Result<T>> + Send>>;
#[cfg(test)]
pub(super) type HintHook = Rc<dyn Fn(BotCallbackRequest) -> Work<BotPasswordHint>>;
#[cfg(test)]
pub(super) type SendHook = Rc<dyn Fn(BotCallbackRequest, CloudPassword) -> Work<BotCallbackAnswer>>;

pub(super) struct Prompt {
    request: BotCallbackRequest,
    token: Rc<()>,
    generation: u64,
    view: Conversation,
}

fn password_button(request: &BotCallbackRequest) -> bool {
    let BotMarkup::Inline { rows, .. } = &request.keyboard else {
        return false;
    };
    request.message > 0
        && rows
            .get(request.row)
            .and_then(|row| row.get(request.column))
            .is_some_and(|button| {
                matches!(
                    button.action,
                    crate::model::BotButtonAction::Callback {
                        requires_password: true,
                        ..
                    }
                )
            })
}

impl Ui {
    fn password_context_matches(&self, request: &BotCallbackRequest, token: &Rc<()>) -> bool {
        self.bot_password_prompt
            .borrow()
            .as_ref()
            .is_some_and(|prompt| {
                Rc::ptr_eq(&prompt.token, token)
                    && prompt.request.target == request.target
                    && prompt.request.message == request.message
                    && prompt.request.row == request.row
                    && prompt.request.column == request.column
                    && prompt.request.keyboard == request.keyboard
            })
    }

    fn password_current(&self, request: &BotCallbackRequest, token: &Rc<()>) -> bool {
        if !password_button(request) || !self.password_context_matches(request, token) {
            return false;
        }
        let prompt = self.bot_password_prompt.borrow();
        let Some(prompt) = prompt.as_ref() else {
            return false;
        };
        self.window.upgrade().is_some()
            && !self.logging_out.get()
            && self.generation.get() == prompt.generation
            && self.conversation() == Some(prompt.view)
            && self
                .bot_requests
                .borrow()
                .get(&(request.target, request.message))
                .is_some_and(|pending| Rc::ptr_eq(&pending.token, token))
            && self
                .messages
                .borrow()
                .get(&request.message)
                .is_some_and(|message| {
                    message.topic == request.target.topic
                        && message.bot_markup.as_ref() == Some(&request.keyboard)
                })
    }

    pub(super) fn cancel_bot_password(&self) -> Option<gtk::Box> {
        let context = self.bot_password_prompt.take();
        let dialog = self.bot_password_dialog.upgrade();
        self.bot_password_dialog.set(None);
        let keyboard = context.and_then(|context| {
            let key = (context.request.target, context.request.message);
            let pending = {
                let mut pending = self.bot_requests.borrow_mut();
                if pending
                    .get(&key)
                    .is_some_and(|item| Rc::ptr_eq(&item.token, &context.token))
                {
                    pending.remove(&key)
                } else {
                    None
                }
            };
            pending.and_then(|pending| pending.keyboard.upgrade())
        });
        if let Some(keyboard) = &keyboard {
            keyboard.set_sensitive(true);
        }
        if let Some(dialog) = dialog.filter(|dialog| dialog.root().is_some()) {
            dialog.force_close();
        }
        keyboard
    }

    fn cancel_password_source(&self, request: &BotCallbackRequest, token: &Rc<()>) {
        if self.password_context_matches(request, token) {
            self.cancel_bot_password();
        }
    }

    pub(super) fn retain_bot_password_prompt(&self) {
        let stale = self
            .bot_password_prompt
            .borrow()
            .as_ref()
            .is_some_and(|prompt| !self.password_current(&prompt.request, &prompt.token));
        if stale {
            self.cancel_bot_password();
        }
    }

    fn demo_password_source(&self, request: &BotCallbackRequest) -> Result<()> {
        ensure_password_button(request)?;
        let histories = self.demo_messages.borrow();
        let fallback;
        let history = if let Some(history) = histories.get(&request.target.chat) {
            history
        } else {
            fallback = demo::history(request.target.chat);
            &fallback
        };
        anyhow::ensure!(
            history.iter().any(|message| message.id == request.message
                && message.topic == request.target.topic
                && message.bot_markup.as_ref() == Some(&request.keyboard)),
            "Кнопки сообщения изменились"
        );
        Ok(())
    }

    fn password_hint_fetch(&self, request: BotCallbackRequest) -> Work<BotPasswordHint> {
        #[cfg(test)]
        if let Some(hook) = self.bot_password_hint_hook.borrow().clone() {
            return hook(request);
        }
        if self.is_demo.get() {
            let result = self
                .demo_password_source(&request)
                .map(|_| BotPasswordHint {
                    hint: Some("Для деморежима используйте вымышленный пароль demo-pass".into()),
                });
            return Box::pin(async move { result });
        }
        let client = self.client.borrow().clone();
        Box::pin(async move {
            client
                .context("Нет подключения к Telegram")?
                .bot_callback_password_hint(&request)
                .await
        })
    }

    fn password_send_fetch(
        &self,
        request: BotCallbackRequest,
        password: CloudPassword,
    ) -> Work<BotCallbackAnswer> {
        #[cfg(test)]
        if let Some(hook) = self.bot_password_send_hook.borrow().clone() {
            return hook(request, password);
        }
        if self.is_demo.get() {
            let result = self.demo_password_source(&request).and_then(|()| {
                anyhow::ensure!(
                    password.bytes() == b"demo-pass",
                    "Неверный демонстрационный пароль"
                );
                self.demo_bot_callback_count
                    .set(self.demo_bot_callback_count.get().wrapping_add(1));
                Ok(BotCallbackAnswer {
                    message: Some("Демонстрационное действие подтверждено".into()),
                    alert: false,
                    url: None,
                })
            });
            return Box::pin(async move {
                let _password = password;
                result
            });
        }
        let client = self.client.borrow().clone();
        Box::pin(async move {
            client
                .context("Нет подключения к Telegram")?
                .bot_callback_with_password(request, password)
                .await
        })
    }

    pub(super) fn prompt_bot_password(
        self: &Rc<Self>,
        keyboard: &gtk::Box,
        request: BotCallbackRequest,
    ) {
        if self.chat_dialog_open()
            || self.bot_password_prompt.borrow().is_some()
            || !password_button(&request)
        {
            return;
        }
        let Some(view) = self.conversation() else {
            return;
        };
        let key = (request.target, request.message);
        if self.bot_requests.borrow().contains_key(&key) {
            return;
        }
        let (cancel, cancelled) = oneshot::channel();
        let token = Rc::new(());
        self.bot_requests.borrow_mut().insert(
            key,
            super::bot_controls::Pending {
                token: token.clone(),
                request: request.clone(),
                keyboard: keyboard.downgrade(),
                cancel: Some(cancel),
            },
        );
        self.bot_password_prompt.replace(Some(Prompt {
            request: request.clone(),
            token: token.clone(),
            generation: self.generation.get(),
            view,
        }));
        keyboard.set_sensitive(false);
        let fetch = self.password_hint_fetch(request.clone());
        self.job(async move {
            tokio::select! { biased;
                _ = cancelled => anyhow::bail!("Подтверждение отменено"),
                result = tokio::time::timeout(Duration::from_secs(15), fetch) => result.context("Подготовка подтверждения заняла слишком много времени")?,
            }
        }, move |ui, result| {
            if !ui.password_current(&request, &token) {
                ui.cancel_password_source(&request, &token); return;
            }
            match result {
                Ok(hint) => ui.present_bot_password(request, token, hint),
                Err(error) => { ui.cancel_password_source(&request, &token); ui.toast(&format!("Не удалось подготовить подтверждение. {error}")); }
            }
        });
    }

    fn present_bot_password(
        self: &Rc<Self>,
        request: BotCallbackRequest,
        token: Rc<()>,
        hint: BotPasswordHint,
    ) {
        let Some(window) = self.window.upgrade() else {
            self.cancel_bot_password();
            return;
        };
        let dialog = adw::Dialog::builder()
            .title("Подтверждение Telegram")
            .content_width(340)
            .build();
        dialog.set_widget_name("bot-password-dialog");
        let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
        body.set_margin_start(16);
        body.set_margin_end(16);
        body.set_margin_top(16);
        body.set_margin_bottom(16);
        let details = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let caption = |text: &str| {
            gtk::Label::builder()
                .label(text)
                .use_markup(false)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .max_width_chars(32)
                .xalign(0.0)
                .build()
        };
        details.append(&caption(
            "Введите облачный пароль Telegram для этой кнопки. Сам пароль не передаётся боту.",
        ));
        let BotMarkup::Inline { rows, .. } = &request.keyboard else {
            return;
        };
        let name = &rows[request.row][request.column].text;
        let chat = self
            .chat_view(request.target.chat)
            .map(|chat| chat.title)
            .unwrap_or_default();
        details.append(&caption(&format!("Чат: {chat}\nКнопка: {name}")));
        if let Some(hint) = hint.hint.filter(|hint| !hint.is_empty()) {
            details.append(&caption(&format!("Подсказка: {hint}")));
        }
        let scroll = gtk::ScrolledWindow::builder()
            .child(&details)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(240)
            .build();
        body.append(&scroll);
        let entry = gtk::PasswordEntry::builder()
            .show_peek_icon(true)
            .placeholder_text("Облачный пароль")
            .build();
        entry.set_widget_name("bot-password-entry");
        entry.update_property(&[gtk::accessible::Property::Label("Облачный пароль Telegram")]);
        body.append(&entry);
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        actions.set_halign(gtk::Align::End);
        let cancel = gtk::Button::with_label("Отмена");
        cancel.set_widget_name("bot-password-cancel");
        let confirm = gtk::Button::with_label("Подтвердить");
        confirm.set_widget_name("bot-password-confirm");
        confirm.add_css_class("suggested-action");
        confirm.set_sensitive(false);
        actions.append(&cancel);
        actions.append(&confirm);
        body.append(&actions);
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&body));
        dialog.set_child(Some(&view));
        dialog.set_default_widget(Some(&cancel));
        dialog.set_focus(Some(&entry));
        entry.connect_changed(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            #[weak]
            confirm,
            #[strong]
            request,
            #[strong]
            token,
            move |entry| confirm
                .set_sensitive(!entry.text().is_empty() && ui.password_current(&request, &token))
        ));
        entry.connect_activate(glib::clone!(
            #[weak]
            confirm,
            move |_| {
                if confirm.is_sensitive() {
                    confirm.emit_clicked();
                }
            }
        ));
        cancel.connect_clicked(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            #[strong]
            request,
            #[strong]
            token,
            move |_| ui.cancel_password_source(&request, &token)
        ));
        confirm.connect_clicked(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            #[weak]
            entry,
            #[strong]
            request,
            #[strong]
            token,
            move |button| {
                if !button.is_mapped()
                    || !ui.password_current(&request, &token)
                    || entry.text().is_empty()
                {
                    return;
                }
                let password = CloudPassword::new(entry.text().to_string());
                entry.set_text("");
                let Some(keyboard) = ui.cancel_bot_password() else {
                    return;
                };
                let fetch = ui.password_send_fetch(request.clone(), password);
                ui.run_bot_callback_with(request.clone(), &keyboard, fetch);
            }
        ));
        dialog.connect_closed(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            #[weak]
            entry,
            #[strong]
            request,
            #[strong]
            token,
            move |closed| {
                entry.set_text("");
                if ui.bot_password_dialog.upgrade().as_ref() == Some(closed) {
                    ui.bot_password_dialog.set(None);
                }
                ui.cancel_password_source(&request, &token);
            }
        ));
        self.bot_password_dialog.set(Some(&dialog));
        dialog.present(Some(&window));
    }
}

fn ensure_password_button(request: &BotCallbackRequest) -> Result<()> {
    anyhow::ensure!(
        password_button(request),
        "Это не кнопка с подтверждением паролем"
    );
    Ok(())
}

#[cfg(test)]
mod tests;
