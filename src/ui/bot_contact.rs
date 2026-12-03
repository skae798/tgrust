use super::*;
use crate::model::{BotContactOffer, BotReplyRequest, ChatKind, SharedContact};

#[cfg(test)]
mod tests;

struct Attempt {
    request: BotReplyRequest,
    contact: SharedContact,
    id: i64,
}

#[derive(Default)]
pub(super) struct Attempts(VecDeque<Attempt>);

impl Attempts {
    fn begin(
        &mut self,
        request: &BotReplyRequest,
        contact: &SharedContact,
        new_id: impl FnOnce() -> i64,
    ) -> i64 {
        if let Some(old) = self
            .0
            .iter()
            .find(|old| old.request == *request && old.contact == *contact)
        {
            return old.id;
        }
        self.0.retain(|old| old.request.target != request.target);
        let id = new_id();
        self.0.push_back(Attempt {
            request: request.clone(),
            contact: contact.clone(),
            id,
        });
        while self.0.len() > 64 {
            self.0.pop_front();
        }
        id
    }

    fn delivered(&mut self, target: Conversation, id: i64) {
        self.0
            .retain(|old| old.request.target != target || old.id != id);
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
}

impl Ui {
    fn contact_request_current(&self, request: &BotReplyRequest, generation: u64) -> bool {
        request.contact_request().is_ok()
            && self.generation.get() == generation
            && self.conversation() == Some(request.target)
            && self.window.upgrade().is_some()
            && self.input.is_sensitive()
            && !self.sending.get()
            && !self.logging_out.get()
            && self.slow_mode_remaining(request.target.chat).is_none()
            && self
                .chat_view(request.target.chat)
                .is_some_and(|chat| chat.kind == ChatKind::Bot)
            && self
                .bot_reply_source
                .borrow()
                .as_ref()
                .is_some_and(|(target, source)| {
                    *target == request.target
                        && source.id == request.message
                        && source.bot_markup.as_ref() == Some(&request.keyboard)
                })
    }

    fn demo_contact_offer(&self, request: &BotReplyRequest) -> Result<BotContactOffer> {
        request.contact_request()?;
        let source = self
            .demo_messages
            .borrow()
            .get(&request.target.chat)
            .and_then(|messages| {
                messages
                    .iter()
                    .filter(|message| {
                        !message.outgoing
                            && matches!(
                                message.bot_markup,
                                Some(
                                    crate::model::BotMarkup::Reply { .. }
                                        | crate::model::BotMarkup::Hide { .. }
                                        | crate::model::BotMarkup::ForceReply { .. }
                                )
                            )
                    })
                    .max_by_key(|message| message.id)
            })
            .cloned()
            .context("Клавиатура ответов больше недоступна")?;
        anyhow::ensure!(
            source.id == request.message && source.bot_markup.as_ref() == Some(&request.keyboard),
            "Клавиатура бота изменилась. Откройте её снова"
        );
        let bot = self
            .chat_view(request.target.chat)
            .context("Бот больше недоступен")?;
        anyhow::ensure!(
            bot.kind == ChatKind::Bot,
            "Контакт доступен только в личном чате с ботом"
        );
        let own = self.demo_profile.borrow();
        let account = match &self.account {
            Account::Demo(index) => *index,
            _ => 0,
        };
        Ok(BotContactOffer {
            recipient: request.target.chat,
            recipient_name: bot.title,
            recipient_username: None,
            contact: SharedContact {
                user: own.id,
                phone: format!("+1202555{:04}", 100 + account % 100),
                first_name: own.details.first_name.clone(),
                last_name: own.details.last_name.clone(),
            },
        })
    }

    pub(super) fn share_bot_contact(self: &Rc<Self>, request: BotReplyRequest) {
        let client = self.client.borrow().clone();
        let demo = self.is_demo.get();
        let candidate = demo.then(|| self.demo_contact_offer(&request));
        let source = request.clone();
        self.share_bot_contact_with(request, async move {
            if let Some(candidate) = candidate {
                tokio::time::sleep(Duration::from_millis(100)).await;
                candidate
            } else {
                client
                    .context("Нет подключения к Telegram")?
                    .prepare_bot_contact(&source)
                    .await
            }
        });
    }

    fn share_bot_contact_with(
        self: &Rc<Self>,
        request: BotReplyRequest,
        prepare: impl Future<Output = Result<BotContactOffer>> + Send + 'static,
    ) {
        let generation = self.generation.get();
        if !self.contact_request_current(&request, generation)
            || self.chat_dialog_open()
            || self
                .bot_send_requests
                .borrow()
                .contains_key(&request.target)
        {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let dialog = adw::AlertDialog::builder()
            .heading("Поделиться вашим контактом?")
            .body("Получаем контакт этого аккаунта для подтверждения…")
            .body_use_markup(false)
            .build();
        dialog.set_widget_name("bot-contact-confirmation");
        dialog.add_response("cancel", "Отмена");
        dialog.add_response("share", "Поделиться контактом");
        dialog.set_response_appearance("share", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        dialog.set_response_enabled("share", false);
        let offer = Rc::new(RefCell::new(None::<BotContactOffer>));
        dialog.connect_response(
            Some("share"),
            glib::clone!(
                #[weak(rename_to = ui)]
                self,
                #[strong]
                offer,
                #[strong]
                request,
                move |_, _| {
                    if !ui.contact_request_current(&request, generation) {
                        return;
                    }
                    if let Some(offer) = offer.borrow().clone() {
                        ui.send_bot_contact(request.clone(), offer);
                    }
                }
            ),
        );
        dialog.connect_closed(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            move |dialog| {
                if ui.bot_contact_dialog.upgrade().as_ref() == Some(dialog.upcast_ref()) {
                    ui.bot_contact_dialog.set(None);
                    ui.bot_contact_prepare.take();
                    ui.focus_composer();
                }
            }
        ));
        let (pending, token, cancelled) = bot_controls::Owned::start();
        self.bot_contact_prepare.replace(Some(pending));
        self.bot_contact_dialog.set(Some(dialog.upcast_ref()));
        dialog.present(Some(&window));
        let weak = dialog.downgrade();
        self.job(async move {
            tokio::select! {
                biased;
                _ = cancelled => anyhow::bail!("Подготовка контакта отменена"),
                result = tokio::time::timeout(Duration::from_secs(20), prepare) => result.context("Telegram не вернул контакт вовремя")?,
            }
        }, move |ui, result| {
            if !ui.bot_contact_prepare.borrow().as_ref().is_some_and(|pending| pending.matches(&token)) { return; }
            ui.bot_contact_prepare.take();
            let Some(dialog) = weak.upgrade() else { return };
            if !ui.contact_request_current(&request, generation) {
                dialog.force_close();
                return;
            }
            match result {
                Ok(candidate) if candidate.recipient == request.target.chat => {
                    let username = candidate.recipient_username.as_deref().map(|name| format!(" (@{name})")).unwrap_or_default();
                    dialog.set_body(&format!("Получатель: {}{username}\n\n{}\n\nБот получит имя и номер этого аккаунта.", candidate.recipient_name, candidate.contact.summary()));
                    offer.replace(Some(candidate));
                    dialog.set_response_enabled("share", true);
                }
                Ok(_) => dialog.set_body("Получатель запроса изменился. Закройте подтверждение и откройте клавиатуру снова."),
                Err(error) => dialog.set_body(&format!("Не удалось получить контакт. {error}\nЗакройте диалог для повтора.")),
            }
        });
    }

    fn send_bot_contact(self: &Rc<Self>, request: BotReplyRequest, confirmed: BotContactOffer) {
        let client = self.client.borrow().clone();
        let demo = self.is_demo.get();
        if demo {
            let validation = self.demo_contact_offer(&request).and_then(|current| {
                anyhow::ensure!(
                    current.contact == confirmed.contact
                        && current.recipient == confirmed.recipient,
                    "Контакт аккаунта изменился. Откройте подтверждение снова"
                );
                Ok(())
            });
            if let Err(error) = validation {
                self.toast(&error.to_string());
                return;
            }
        }
        let message = demo.then(|| {
            let mut message = demo::history(7).remove(0);
            message.id = self.next_demo_message();
            message.text = confirmed.contact.summary();
            message.styles.clear();
            message.links.clear();
            message.bot_markup = None;
            message.outgoing = true;
            message.self_authored = true;
            message.sender = self.demo_profile.borrow().details.display_name();
            message.reply_to = Some(request.message);
            message.reply_preview = self
                .messages
                .borrow()
                .get(&request.message)
                .map(Message::reply_preview);
            message.can_edit = false;
            message.timestamp = demo::now();
            message
        });
        let source = request.clone();
        let consent = confirmed.clone();
        self.dispatch_bot_contact_with(request, confirmed, move |id| async move {
            if let Some(message) = message {
                tokio::time::sleep(Duration::from_millis(120)).await;
                Ok(Some(message))
            } else {
                client
                    .context("Нет подключения к Telegram")?
                    .send_bot_contact(&source, &consent, id)
                    .await
            }
        });
    }

    fn dispatch_bot_contact_with<F: Future<Output = Result<Option<Message>>> + Send + 'static>(
        self: &Rc<Self>,
        request: BotReplyRequest,
        confirmed: BotContactOffer,
        send: impl FnOnce(i64) -> F,
    ) {
        if !self.contact_request_current(&request, self.generation.get())
            || self
                .bot_send_requests
                .borrow()
                .contains_key(&request.target)
        {
            return;
        }
        let id = self
            .bot_contact_attempts
            .borrow_mut()
            .begin(&request, &confirmed.contact, || {
                (i64::from(glib::random_int()) << 32) | i64::from(glib::random_int()) | 1
            });
        let (pending, token, cancelled) = bot_controls::Owned::start();
        self.bot_send_requests
            .borrow_mut()
            .insert(request.target, pending);
        self.update_send_button();
        let mut stop = self.stop.clone();
        let delivery = send(id);
        self.job(async move {
            if *stop.borrow() { anyhow::bail!("Аккаунт закрыт"); }
            tokio::select! {
                biased;
                _ = cancelled => anyhow::bail!("Отправка контакта отменена"),
                _ = stop.changed() => anyhow::bail!("Аккаунт закрыт"),
                result = tokio::time::timeout(Duration::from_secs(35), delivery) => result.context("Telegram не подтвердил отправку контакта; повторите через ту же кнопку")?,
            }
        }, move |ui, result| {
            if !ui.bot_send_requests.borrow().get(&request.target).is_some_and(|pending| pending.matches(&token)) { return; }
            ui.bot_send_requests.borrow_mut().remove(&request.target);
            if ui.conversation() == Some(request.target) { ui.update_send_button(); }
            match result {
                Ok(message) => {
                    ui.bot_contact_attempts.borrow_mut().delivered(request.target, id);
                    ui.consume_bot_reply_source(&request);
                    ui.history_cache.borrow_mut().remove_conversation(request.target);
                    if let Some(message) = message {
                        if ui.is_demo.get() {
                            let mut histories = ui.demo_messages.borrow_mut();
                            let history = histories.entry(request.target.chat).or_insert_with(|| demo::history(request.target.chat));
                            if !history.iter().any(|old| old.id == message.id) { history.push(message.clone()); }
                        }
                        if ui.conversation() == Some(request.target) && !ui.has_newer.get() && ui.search_anchor.get().is_none() {
                            ui.messages.borrow_mut().insert(message.id, message);
                            ui.render_history(false);
                        }
                    } else if ui.conversation() == Some(request.target) && !ui.has_newer.get() && ui.search_anchor.get().is_none() {
                        ui.load_history(None);
                    }
                    ui.refresh_chats();
                }
                Err(error) => ui.toast(&format!("Не удалось отправить контакт. {error}")),
            }
        });
    }
}
