use super::*;
use crate::model::OutgoingMessage;

impl Ui {
    pub(super) fn bind_notice(
        self: &Rc<Self>,
        actions: &crate::alerts::Actions,
        target: Conversation,
        id: i32,
        title: String,
    ) {
        let can_reply = self
            .chat_view(target.chat)
            .is_some_and(|chat| chat.can_write && !chat.broadcast);
        actions.reply.set_visible(can_reply);
        actions.reply.connect_clicked(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            move |_| {
                ui.quick_reply_window(target, id, &title);
            }
        ));
        actions.read.connect_clicked(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            move |_| {
                ui.read_notice(target, id);
            }
        ));
    }

    fn read_notice(self: &Rc<Self>, target: Conversation, id: i32) {
        if id <= 0 || self.logging_out.get() {
            return;
        }
        if self.is_demo.get() {
            self.acknowledge_visible_history(target, id);
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        let revision = client.begin_read_change(target.chat);
        let owner = Arc::downgrade(&client);
        let read = ReadRequest {
            revision,
            clear_mark: true,
        };
        self.job(
            async move {
                tokio::time::timeout(
                    Duration::from_secs(15),
                    client.mark_topic_read_through(target, id, read),
                )
                .await?
            },
            move |ui, result| {
                if !ui.client.borrow().as_ref().is_some_and(|active| {
                    owner.ptr_eq(&Arc::downgrade(active))
                        && active.read_revision(target.chat) == revision
                }) {
                    return;
                }
                match result {
                    Ok(true) => {
                        ui.unread_overrides.borrow_mut().remove(&target.chat);
                        if target.topic.is_none() {
                            ui.apply_dialog_read(target.chat, false, id);
                        }
                    }
                    Err(_) => ui.toast("Не удалось отметить сообщение прочитанным"),
                    Ok(false) => {}
                }
                ui.refresh_chats();
            },
        );
    }

    fn quick_reply_window(self: &Rc<Self>, target: Conversation, id: i32, title: &str) {
        let Some(parent) = self.window.upgrade() else {
            return;
        };
        if id <= 0 || self.logging_out.get() {
            return;
        }
        let dialog = adw::Window::builder()
            .transient_for(&parent)
            .destroy_with_parent(true)
            .default_width(352)
            .resizable(false)
            .default_height(114)
            .title("Быстрый ответ")
            .build();
        if parent.has_css_class("tgrust-pult") {
            crate::appearance::apply_pult(&dialog)
        }
        crate::windows_session::frame(&dialog);
        dialog.add_css_class("quick-reply");
        let view = adw::ToolbarView::new();
        let header = adw::HeaderBar::new();
        let name = gtk::Label::builder()
            .label(title)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(26)
            .build();
        name.add_css_class("heading");
        name.set_tooltip_text(Some(title));
        header.set_title_widget(Some(&name));
        view.add_top_bar(&header);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
        body.set_margin_top(12);
        body.set_margin_bottom(12);
        body.set_margin_start(12);
        body.set_margin_end(12);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let input = gtk::Entry::builder()
            .placeholder_text("Быстрый ответ")
            .hexpand(true)
            .max_length(4096)
            .build();
        let send = icon_button("mail-send-symbolic", "Отправить ответ");
        send.add_css_class("suggested-action");
        send.set_sensitive(false);
        let status = gtk::Label::builder().wrap(true).visible(false).build();
        status.add_css_class("error");
        row.append(&input);
        row.append(&send);
        body.append(&row);
        body.append(&status);
        view.set_content(Some(&body));
        dialog.set_content(Some(&view));
        input.connect_changed(glib::clone!(
            #[weak]
            send,
            move |entry| {
                send.set_sensitive(entry.is_sensitive() && !entry.text().trim().is_empty());
            }
        ));
        input.connect_activate(glib::clone!(
            #[weak]
            send,
            move |_| if send.is_sensitive() {
                send.emit_clicked()
            }
        ));
        let attempts = RefCell::new(send_attempts::Attempts::default());
        let owner = self.client.borrow().as_ref().map(Arc::downgrade);
        send.connect_clicked(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            #[weak]
            dialog,
            #[weak]
            input,
            move |send| {
                if !send.is_sensitive() || !input.is_sensitive() || ui.logging_out.get() {
                    return;
                }
                if !ui
                    .chat_view(target.chat)
                    .is_some_and(|chat| chat.can_write && !chat.broadcast)
                {
                    status.set_text("Отправка в этот чат недоступна");
                    status.set_visible(true);
                    return;
                }
                if let Some(wait) = ui.slow_mode_remaining(target.chat) {
                    status.set_text(&slow_mode_status(wait));
                    status.set_visible(true);
                    return;
                }
                let Some(request) =
                    reply_request(&mut attempts.borrow_mut(), target, id, &input.text())
                else {
                    return;
                };
                if ui.is_demo.get() {
                    let mut message = demo::history(7).remove(0);
                    message.id = ui.next_demo_message();
                    message.topic = target.topic;
                    message.outgoing = true;
                    message.self_authored = true;
                    message.sender = demo::OWN_NAME.into();
                    message.text = request.text.text;
                    message.reply_to = Some(id);
                    message.timestamp = demo::now();
                    message.styles.clear();
                    message.links.clear();
                    message.bot_markup = None;
                    send.set_sensitive(false);
                    message.can_edit = true;
                    message.can_delete = true;
                    message.sender_avatar = Some(demo::OWN_AVATAR);
                    ui.add_demo_messages(target, vec![message]);
                    dialog.close();
                    return;
                }
                let Some(client) = owner
                    .as_ref()
                    .and_then(std::sync::Weak::upgrade)
                    .filter(|c| {
                        ui.client
                            .borrow()
                            .as_ref()
                            .is_some_and(|active| Arc::ptr_eq(active, c))
                    })
                else {
                    status.set_text("Нет подключения к аккаунту");
                    status.set_visible(true);
                    return;
                };
                send.set_sensitive(false);
                input.set_sensitive(false);
                status.set_visible(false);
                let source = Arc::downgrade(&client);
                let status = status.clone();
                let input = input.clone();
                let send = send.clone();
                ui.job(
                    async move {
                        tokio::time::timeout(Duration::from_secs(30), client.quick_reply(request))
                            .await?
                    },
                    move |ui, result| {
                        if !ui
                            .client
                            .borrow()
                            .as_ref()
                            .is_some_and(|c| source.ptr_eq(&Arc::downgrade(c)))
                        {
                            return;
                        }
                        match result {
                            Ok(messages) => {
                                dialog.close();
                                ui.history_cache.borrow_mut().remove_conversation(target);
                                if ui.conversation() == Some(target)
                                    && ui.loaded.get()
                                    && !ui.has_newer.get()
                                    && ui.search_anchor.get().is_none()
                                {
                                    let at_end = ui.history_at_bottom();
                                    ui.messages
                                        .borrow_mut()
                                        .extend(messages.into_iter().map(|m| (m.id, m)));
                                    ui.render_history(at_end);
                                }
                                ui.refresh_chats();
                            }
                            Err(error) => {
                                let reason = ui
                                    .note_slow_mode_error(target.chat, &error)
                                    .unwrap_or_else(|| {
                                        "Нет подтверждения отправки. Проверьте чат или повторите."
                                            .into()
                                    });
                                status.set_text(&reason);
                                status.set_visible(true);
                                input.set_sensitive(true);
                                send.set_sensitive(true);
                                input.grab_focus();
                            }
                        }
                    },
                );
            }
        ));
        dialog.present();
        input.grab_focus();
    }
}

fn reply_request(
    attempts: &mut send_attempts::Attempts,
    target: Conversation,
    id: i32,
    text: &str,
) -> Option<OutgoingMessage> {
    let text = FormattedText {
        text: text.trim().to_owned(),
        spans: Vec::new(),
    };
    if id <= 0 || text.text.is_empty() {
        return None;
    }
    let random_ids = attempts.begin(target, &text, Some(id), &[], || {
        (i64::from(glib::random_int()) << 32) | i64::from(glib::random_int()) | 1
    });
    Some(OutgoingMessage {
        target,
        text,
        reply_to: Some(id),
        uploads: Vec::new(),
        random_ids,
    })
}

#[test]
fn quick_reply_preserves_topic_and_retry_identity() {
    let mut attempts = send_attempts::Attempts::default();
    let target = Conversation {
        chat: 17,
        topic: Some(42),
    };
    assert!(reply_request(&mut attempts, target, 43, "  ").is_none());
    let first = reply_request(&mut attempts, target, 43, " Ответ 🌿 ").unwrap();
    assert_eq!(first.target, target);
    assert_eq!(first.reply_to, Some(43));
    assert_eq!(
        first.random_ids,
        reply_request(&mut attempts, target, 43, "Ответ 🌿")
            .unwrap()
            .random_ids
    );
    assert_ne!(
        first.random_ids,
        reply_request(&mut attempts, target, 44, "Ответ 🌿")
            .unwrap()
            .random_ids
    );
}
