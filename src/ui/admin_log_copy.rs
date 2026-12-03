use super::*;
use crate::model::DeletedTextCopy;

fn demo_source(chat: i64, source: &DeletedTextCopy, epoch: i64) -> Result<()> {
    let page = demo::admin_log(chat, Default::default(), source.event.checked_add(1), epoch);
    let current = page
        .entries
        .into_iter()
        .find(|entry| entry.id == source.event)
        .and_then(|entry| entry.deleted_text);
    anyhow::ensure!(
        current.as_ref() == Some(source),
        "Демонстрационное сообщение изменилось"
    );
    Ok(())
}

impl Ui {
    pub(super) fn admin_log_copy_context(
        self: &Rc<Self>,
        chat: i64,
        epoch: i64,
    ) -> crate::admin_log::CopyContext {
        let demo = self.is_demo.get();
        let client = self.client.borrow().clone();
        let prepare_client = client.clone();
        let weak_send = Rc::downgrade(self);
        let sent = Arc::new(std::sync::Mutex::new(HashMap::<i64, Vec<Message>>::new()));
        crate::admin_log::CopyContext {
            prepare: Box::new(move |source| {
                let client = prepare_client.clone();
                Box::pin(async move {
                    anyhow::ensure!(
                        source.target.chat == chat,
                        "Источник относится к другому чату"
                    );
                    if demo {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        demo_source(chat, &source, epoch)
                    } else {
                        client
                            .context("Нет подключения к Telegram")?
                            .prepare_deleted_text_copy(source)
                            .await
                    }
                })
            }),
            send: Box::new(move |source, id| {
                let client = client.clone();
                let sent = sent.clone();
                // Allocate UI-local demo identity before entering the Tokio future.
                let message = if demo {
                    weak_send.upgrade().map(|ui| {
                        let mut message =
                            demo::poll_message(ui.next_demo_message(), Default::default());
                        message.text = source.text.clone();
                        message.poll = None;
                        message.can_close_poll = false;
                        message.can_edit = true;
                        message.topic = source.target.topic;
                        message
                    })
                } else {
                    None
                };
                Box::pin(async move {
                    anyhow::ensure!(
                        source.target.chat == chat,
                        "Источник относится к другому чату"
                    );
                    if demo {
                        tokio::time::sleep(Duration::from_millis(120)).await;
                        demo_source(chat, &source, epoch)?;
                        let message = message.context("Демонстрационное окно закрыто")?;
                        let mut sent = sent
                            .lock()
                            .map_err(|_| anyhow::anyhow!("Демонстрационная отправка недоступна"))?;
                        Ok(sent.entry(id).or_insert_with(|| vec![message]).clone())
                    } else {
                        client
                            .context("Нет подключения к Telegram")?
                            .send_deleted_text_copy(source, id)
                            .await
                    }
                })
            }),
            delivered: Box::new(glib::clone!(
                #[weak(rename_to = ui)]
                self,
                move |target, messages| {
                    if ui.window.upgrade().is_none() {
                        return;
                    }
                    if ui.is_demo.get() {
                        let mut histories = ui.demo_messages.borrow_mut();
                        let history = histories
                            .entry(target.chat)
                            .or_insert_with(|| demo::history(target.chat));
                        for message in messages {
                            if let Some(existing) =
                                history.iter_mut().find(|current| current.id == message.id)
                            {
                                *existing = message;
                            } else {
                                history.push(message);
                            }
                        }
                    }
                    ui.history_cache.borrow_mut().remove_conversation(target);
                    if ui.conversation() == Some(target) {
                        ui.load_history(None);
                    }
                    ui.refresh_chats();
                }
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle(mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(6);
        while !ready() && Instant::now() < deadline {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(ready(), "Deleted-copy UI did not settle");
    }
    fn widgets(root: &impl IsA<gtk::Widget>) -> Vec<gtk::Widget> {
        fn visit(widget: &gtk::Widget, output: &mut Vec<gtk::Widget>) {
            output.push(widget.clone());
            let mut child = widget.first_child();
            while let Some(widget) = child {
                visit(&widget, output);
                child = widget.next_sibling();
            }
        }
        let mut output = Vec::new();
        visit(root.as_ref(), &mut output);
        output
    }

    #[test]
    #[ignore = "requires an isolated graphical display"]
    fn deleted_text_copy_preserves_unread_history_draft_reply_and_upload() {
        gtk::test_synced(|| {
            let app = crate::application(true);
            app.set_application_id(Some("io.github.skae798.tgrust.CopyUnreadDraft"));
            app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap();
            let (window, ui) = build_window(
                &app,
                Accounts::new(&app, true),
                Account::Demo(0),
                None,
                runtime,
            );
            window.set_default_size(360, 720);
            let target = Conversation::from(3);
            ui.demo_messages.borrow_mut().insert(
                3,
                (1..=160)
                    .map(|id| {
                        let mut message = demo::poll_message(id, Default::default());
                        message.poll = None;
                        message.can_close_poll = false;
                        message.outgoing = false;
                        message.self_authored = false;
                        message.sender = "Мария".into();
                        message.text = format!("Историческое сообщение {id}");
                        message
                    })
                    .collect(),
            );
            {
                let mut chats = ui.chats.borrow_mut();
                let chat = chats.iter_mut().find(|chat| chat.id == 3).unwrap();
                chat.unread = 160;
                chat.read_inbox_max_id = 0;
                chat.last_message_id = 160;
            }
            ui.show_chat(3, None);
            settle(|| {
                ui.has_newer.get() && ui.history_scroll.get().is_none() && ui.input.is_mapped()
            });
            ui.input.buffer().set_text("Черновик сохранится");
            let uploads = vec![crate::uploads::fixture(
                "draft.txt",
                UploadKind::File,
                b"Fictitious draft",
            )];
            ui.uploads.borrow_mut().insert(target, uploads.clone());
            let reply = Reply {
                id: 1,
                preview: ui.messages.borrow()[&1].reply_preview(),
            };
            ui.replies.borrow_mut().insert(target, reply.clone());
            ui.update_send_button();
            let laid_out = Rc::new(Cell::new(false));
            after_layout(&ui.history, {
                let laid_out = laid_out.clone();
                move || laid_out.set(true)
            });
            settle(|| laid_out.get());
            let before = ui.messages.borrow().keys().copied().collect::<Vec<_>>();
            let position = ui.history_position();
            ui.open_admin_log(3, &ui.profile_button);
            let log = window.visible_dialog().unwrap();
            settle(|| {
                widgets(&log)
                    .into_iter()
                    .any(|widget| widget.widget_name() == "admin-log-copy-41")
            });
            let row = widgets(&log)
                .into_iter()
                .filter_map(|widget| widget.downcast::<adw::ExpanderRow>().ok())
                .find(|row| row.title() == "Сообщение удалено")
                .unwrap();
            row.set_expanded(true);
            let copy = widgets(&log)
                .into_iter()
                .find(|widget| widget.widget_name() == "admin-log-copy-41")
                .unwrap()
                .downcast::<gtk::Button>()
                .unwrap();
            settle(|| copy.is_mapped());
            copy.emit_clicked();
            settle(|| {
                window
                    .visible_dialog()
                    .is_some_and(|dialog| dialog.widget_name() == "admin-log-copy-confirmation")
            });
            let confirmation = window.visible_dialog().unwrap();
            assert!(
                widgets(&confirmation)
                    .into_iter()
                    .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
                    .any(|label| label.text()
                        == "Черновик афиши для демонстрации\n\nАвтор сообщения: Мария")
            );
            widgets(&confirmation)
                .into_iter()
                .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
                .find(|button| button.label().as_deref() == Some("Отправить копию"))
                .unwrap()
                .emit_clicked();
            settle(|| {
                copy.label().as_deref() == Some("Копия отправлена") && !ui.history_refresh.get()
            });
            assert_eq!(editor_text(&ui.input.buffer()).text, "Черновик сохранится");
            assert!(ui.uploads.borrow().get(&target) == Some(&uploads));
            assert!(ui.replies.borrow().get(&target) == Some(&reply));
            let laid_out = Rc::new(Cell::new(false));
            after_layout(&ui.history, {
                let laid_out = laid_out.clone();
                move || laid_out.set(true)
            });
            settle(|| laid_out.get() && ui.history_scroll.get().is_none());
            let current = ui.messages.borrow();
            assert!(
                before.iter().all(|id| current.contains_key(id)),
                "Copy replaced the unread window"
            );
            assert_eq!(
                current.first_key_value().map(|(id, _)| *id),
                before.first().copied()
            );
            drop(current);
            match (position, ui.history_position()) {
                (
                    HistoryScroll::Message {
                        id: old,
                        offset: before,
                    },
                    HistoryScroll::Message {
                        id: new,
                        offset: after,
                    },
                ) => {
                    assert_eq!(old, new, "Copy changed the visible unread anchor");
                    assert!(
                        (before - after).abs() < 1.0,
                        "Copy shifted the visible unread anchor"
                    );
                }
                _ => panic!("Unread viewport has no message anchor"),
            }
            assert!(ui.has_newer.get());
            let histories = ui.demo_messages.borrow();
            let sent = histories[&3]
                .iter()
                .filter(|message| {
                    message.outgoing
                        && message.text
                            == "Черновик афиши для демонстрации\n\nАвтор сообщения: Мария"
                })
                .collect::<Vec<_>>();
            assert_eq!(sent.len(), 1);
            assert_ne!(sent[0].id, 1041);
            drop(histories);
            window.close();
            crate::test_windows::close_application_window(&window);
        });
    }
}
