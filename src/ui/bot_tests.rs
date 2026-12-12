use super::*;

#[track_caller]
pub(super) fn settle(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() && Instant::now() < deadline {
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(ready(), "Bot UI did not settle");
}

fn capture(window: &adw::ApplicationWindow, ui: &Ui, name: &str) {
    if std::env::var_os("TGRUST_UI_SCREENSHOT_DIR").is_none() {
        return;
    }
    settle(|| !ui.root.is_transition_running());
    let painted = Rc::new(Cell::new(false));
    after_layout(window, {
        let painted = painted.clone();
        move || painted.set(true)
    });
    settle(|| painted.get());
    super::menu_tests::snapshot(window, name);
}

pub(super) fn named(widget: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
    if widget.widget_name() == name {
        return Some(widget.clone());
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if let Some(found) = named(&widget, name) {
            return Some(found);
        }
        child = widget.next_sibling();
    }
    None
}

pub(super) fn scene(id: &str) -> (adw::ApplicationWindow, Rc<Ui>, gtk::Widget) {
    scene_at_width(id, 360)
}

pub(super) fn scene_at_width(
    id: &str,
    width: i32,
) -> (adw::ApplicationWindow, Rc<Ui>, gtk::Widget) {
    let app = crate::application(true);
    app.set_application_id(Some(id));
    app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
    app.register(None::<&gtk::gio::Cancellable>).unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (window, ui) = build_window_sized(
        &app,
        Accounts::new(&app, true),
        Account::Demo(0),
        None,
        runtime,
        width,
    );
    ui.show_chat(7, None);
    ui.input.buffer().set_text("Несвязанный черновик");
    let root = window.clone().upcast::<gtk::Widget>();
    settle(|| {
        named(&root, "bot-inline-1").is_some_and(|widget| widget.is_mapped() && widget.width() > 0)
    });
    (window, ui, root)
}

fn callback_request(ui: &Ui) -> crate::model::BotCallbackRequest {
    let messages = ui.messages.borrow();
    let message = &messages[&1];
    crate::model::BotCallbackRequest {
        target: Conversation {
            chat: 7,
            topic: message.topic,
        },
        message: 1,
        row: 0,
        column: 0,
        keyboard: message.bot_markup.clone().unwrap(),
    }
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn bot_inline_buttons_are_visible_clickable_and_keep_the_draft() {
    gtk::test_synced(|| {
        let (window, ui, root) = scene("io.github.skae798.tgrust.BotInlineControls");
        let links = Rc::new(RefCell::new(Vec::new()));
        ui.bot_link_hook.replace(Some({
            let links = links.clone();
            Rc::new(move |uri| links.borrow_mut().push(uri.to_owned()))
        }));
        let callback = named(&root, "bot-button-1-0-0")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        assert!(callback.grab_focus());
        callback.emit_clicked();
        callback.emit_clicked();
        assert_eq!(ui.demo_bot_callback_count.get(), 1);
        let controls = named(&root, "bot-inline-1").unwrap();
        assert!(
            !controls.is_sensitive(),
            "The same callback can be submitted twice while pending"
        );
        settle(|| controls.is_sensitive());
        assert_eq!(editor_text(&ui.input.buffer()).text, "Несвязанный черновик");
        let copy = named(&root, "bot-button-1-1-0")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        copy.emit_clicked();
        let copied = Rc::new(RefCell::new(None));
        glib::spawn_future_local({
            let clipboard = gtk::prelude::WidgetExt::display(&window).clipboard();
            let copied = copied.clone();
            async move {
                copied.replace(Some(clipboard.read_text_future().await.unwrap()));
            }
        });
        settle(|| copied.borrow().is_some());
        assert_eq!(
            copied.borrow().as_ref().unwrap().as_deref(),
            Some("DEMO-CODE")
        );
        assert_eq!(editor_text(&ui.input.buffer()).text, "Несвязанный черновик");
        let alert = named(&root, "bot-button-1-0-1")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        alert.emit_clicked();
        settle(|| window.visible_dialog().is_some());
        window.visible_dialog().unwrap().close();
        settle(|| window.visible_dialog().is_none());
        named(&root, "bot-button-1-1-1")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap()
            .emit_clicked();
        assert_eq!(*links.borrow(), ["https://example.org/".to_owned()]);
        capture(&window, &ui, "bot-inline-controls");
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn cancelled_bot_answers_do_not_release_a_new_request_after_switching_back() {
    gtk::test_synced(|| {
        let (window, ui, root) = scene("io.github.skae798.tgrust.BotCallbackSwitch");
        let keyboard = named(&root, "bot-inline-1")
            .unwrap()
            .downcast::<gtk::Box>()
            .unwrap();
        let links = Rc::new(RefCell::new(Vec::new()));
        ui.bot_link_hook.replace(Some({
            let links = links.clone();
            Rc::new(move |uri| links.borrow_mut().push(uri.to_owned()))
        }));
        let (old_send, old_wait) = oneshot::channel::<()>();
        let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
        ui.run_bot_callback_with(callback_request(&ui), &keyboard, {
            let finished = finished.clone();
            async move {
                let _ = old_wait.await;
                finished.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(crate::model::BotCallbackAnswer {
                    message: Some("Устаревший ответ".into()),
                    alert: true,
                    url: Some("https://example.org/must-not-open".into()),
                })
            }
        });
        old_send.send(()).unwrap();
        // Let Tokio finish, deliberately leaving the GLib completion queued.
        let deadline = Instant::now() + Duration::from_secs(1);
        while !finished.load(std::sync::atomic::Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(finished.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(ui.bot_requests.borrow().len(), 1);
        ui.show_chat(1, None);
        ui.input.buffer().set_text("Другой черновик");
        assert!(ui.bot_requests.borrow().is_empty());
        ui.show_chat(7, None);
        let keyboard = named(&root, "bot-inline-1")
            .unwrap()
            .downcast::<gtk::Box>()
            .unwrap();
        let (new_send, new_wait) = oneshot::channel::<()>();
        ui.run_bot_callback_with(callback_request(&ui), &keyboard, async move {
            let _ = new_wait.await;
            Ok(crate::model::BotCallbackAnswer {
                message: None,
                alert: false,
                url: None,
            })
        });
        let drained = Rc::new(Cell::new(false));
        glib::timeout_add_local_once(Duration::from_millis(50), {
            let drained = drained.clone();
            move || drained.set(true)
        });
        settle(|| drained.get());
        assert!(
            links.borrow().is_empty(),
            "An old callback opened a link in the current view"
        );
        assert_eq!(
            ui.bot_requests.borrow().len(),
            1,
            "Old cancellation released the current callback"
        );
        assert!(!keyboard.is_sensitive());
        assert!(
            window.visible_dialog().is_none(),
            "A stale bot answer opened an alert in the new view"
        );
        new_send.send(()).unwrap();
        settle(|| ui.bot_requests.borrow().is_empty());
        assert!(keyboard.is_sensitive());
        assert_eq!(editor_text(&ui.input.buffer()).text, "Несвязанный черновик");
        ui.show_chat(1, None);
        assert_eq!(editor_text(&ui.input.buffer()).text, "Другой черновик");
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn replacing_bot_markup_cancels_old_buttons_and_error_does_not_retry() {
    gtk::test_synced(|| {
        let (window, ui, root) = scene("io.github.skae798.tgrust.BotCallbackReplace");
        let old_button = named(&root, "bot-button-1-0-0")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        let keyboard = named(&root, "bot-inline-1")
            .unwrap()
            .downcast::<gtk::Box>()
            .unwrap();
        let (old_send, old_wait) = oneshot::channel::<()>();
        ui.run_bot_callback_with(callback_request(&ui), &keyboard, async move {
            let _ = old_wait.await;
            Ok(crate::model::BotCallbackAnswer {
                message: None,
                alert: false,
                url: None,
            })
        });
        {
            let mut messages = ui.messages.borrow_mut();
            let Some(crate::model::BotMarkup::Inline { rows, .. }) =
                &mut messages.get_mut(&1).unwrap().bot_markup
            else {
                panic!("Missing inline keyboard");
            };
            rows[0][0].action = crate::model::BotButtonAction::Callback {
                data: vec![3],
                requires_password: false,
            };
        }
        ui.render_history(false);
        settle(|| old_send.is_closed());
        assert!(ui.bot_requests.borrow().is_empty());
        old_button.emit_clicked();
        assert_eq!(
            ui.demo_bot_callback_count.get(),
            0,
            "A detached old button invoked a new callback"
        );
        let keyboard = named(&root, "bot-inline-1")
            .unwrap()
            .downcast::<gtk::Box>()
            .unwrap();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let invoked = calls.clone();
        ui.run_bot_callback_with(callback_request(&ui), &keyboard, async move {
            invoked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            anyhow::bail!("BOT_RESPONSE_TIMEOUT")
        });
        settle(|| ui.bot_requests.borrow().is_empty());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(keyboard.is_sensitive());
        assert_eq!(editor_text(&ui.input.buffer()).text, "Несвязанный черновик");
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn bot_command_menu_sends_separately_and_retains_history_and_draft() {
    gtk::test_synced(|| {
        let (window, ui, _root) = scene("io.github.skae798.tgrust.BotCommandsMenu");
        settle(|| !ui.bot_menu_commands.borrow().is_empty());
        assert!(ui.bot_menu_button.is_visible());
        assert!(ui.bot_menu_button.grab_focus());
        assert!(ui.bot_menu_button.activate());
        let popover = ui.bot_menu_button.popover().unwrap();
        settle(|| popover.is_mapped() && popover.width() > 0);
        let help = named(popover.upcast_ref(), "bot-command-help")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        assert!(help.grab_focus());
        help.emit_clicked();
        assert_eq!(editor_text(&ui.input.buffer()).text, "Несвязанный черновик");
        assert!(!ui.bot_menu_button.is_sensitive());
        settle(|| {
            ui.bot_send_requests.borrow().is_empty()
                && ui
                    .messages
                    .borrow()
                    .values()
                    .any(|message| message.outgoing && message.text == "/help")
        });
        assert!(
            ui.messages
                .borrow()
                .get(&1)
                .is_some_and(|message| message.bot_markup.is_some()),
            "Sending a command replaced the bot's existing history"
        );
        assert_eq!(editor_text(&ui.input.buffer()).text, "Несвязанный черновик");
        assert_eq!(
            ui.messages
                .borrow()
                .values()
                .filter(|message| message.outgoing && message.text == "/help")
                .count(),
            1
        );
        ui.show_chat(2, None);
        assert!(!ui.bot_menu_button.is_visible());
        window.close();
    });
}

fn reply_message(id: i32, single_use: bool) -> Message {
    use crate::model::{BotButton, BotButtonAction, BotButtonStyle, BotMarkup};
    let mut message = demo::history(7).remove(0);
    message.id = id;
    message.bot_markup = Some(BotMarkup::Reply {
        rows: vec![vec![BotButton {
            text: "Продолжить".into(),
            action: BotButtonAction::SendText,
            style: BotButtonStyle::Default,
            icon: None,
        }]],
        resize: true,
        single_use,
        selective: false,
        persistent: false,
        force_reply: true,
        placeholder: Some("Выберите действие".into()),
    });
    message
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn bot_input_hint_follows_keyboard_reply_target_and_write_permissions() {
    use crate::model::BotMarkup;
    gtk::test_synced(|| {
        let (window, ui, root) = scene("io.github.skae798.tgrust.BotInputHint");
        settle(|| ui.bot_reply_request.borrow().is_none());
        let target = Conversation::from(7);
        let source = reply_message(20, true);
        ui.demo_messages
            .borrow_mut()
            .entry(7)
            .or_insert_with(|| demo::history(7))
            .push(source.clone());
        ui.messages.borrow_mut().insert(20, source.clone());
        ui.apply_bot_reply(target, source);
        ui.input.buffer().set_text("");
        ui.bot_reply_toggle.set_active(true);
        assert!(ui.input_placeholder.is_visible());
        assert_eq!(ui.input_placeholder.text(), "Выберите действие");
        ui.bot_reply_toggle.set_active(false);
        assert_eq!(ui.input_placeholder.text(), "Сообщение");
        ui.bot_reply_toggle.set_active(true);
        assert_eq!(ui.input_placeholder.text(), "Выберите действие");
        ui.input.buffer().set_text("Сохранить черновик");
        assert!(!ui.input_placeholder.is_visible());
        ui.set_chat_writability(false);
        assert_eq!(ui.input_placeholder.text(), "Канал только для чтения");
        ui.set_chat_writability(true);
        assert_eq!(ui.input_placeholder.text(), "Выберите действие");
        assert_eq!(editor_text(&ui.input.buffer()).text, "Сохранить черновик");
        ui.input.buffer().set_text("");
        named(&root, "bot-reply-20-0-0")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap()
            .emit_clicked();
        settle(|| ui.bot_send_requests.borrow().is_empty() && !ui.bot_reply_toggle.is_active());
        assert_eq!(ui.input_placeholder.text(), "Сообщение");
        ui.bot_reply_toggle.set_active(true);
        assert_eq!(ui.input_placeholder.text(), "Выберите действие");

        let mut source = reply_message(21, true);
        source.bot_markup = Some(BotMarkup::ForceReply {
            single_use: true,
            selective: false,
            placeholder: Some("Уточните ответ".into()),
        });
        ui.apply_bot_reply(target, source.clone());
        ui.replies.borrow_mut().remove(&target);
        ui.update_send_button();
        assert_eq!(ui.input_placeholder.text(), "Сообщение");
        let reply = find_control(&ui.bot_reply_panel, &|button: &gtk::Button| {
            button.label().as_deref() == Some("Ответить боту")
        })
        .unwrap();
        assert!(reply.grab_focus());
        reply.emit_clicked();
        assert_eq!(ui.replies.borrow()[&target].id, 21);
        assert_eq!(ui.input_placeholder.text(), "Уточните ответ");
        ui.replies.borrow_mut().remove(&target);
        ui.update_send_button();
        assert_eq!(ui.input_placeholder.text(), "Сообщение");

        let mut source = reply_message(22, false);
        if let Some(BotMarkup::Reply { placeholder, .. }) = &mut source.bot_markup {
            *placeholder = Some(format!("<b>Текст</b>\n{}", "Длинный".repeat(40)));
        }
        ui.demo_messages
            .borrow_mut()
            .get_mut(&7)
            .unwrap()
            .push(source.clone());
        ui.messages.borrow_mut().insert(22, source.clone());
        ui.apply_bot_reply(target, source);
        ui.update_send_button();
        assert!(ui.input_placeholder.text().starts_with("<b>Текст</b> "));
        assert!(ui.input_placeholder.text().chars().count() <= 64);
        assert_eq!(
            ui.input_placeholder.ellipsize(),
            gtk::pango::EllipsizeMode::End
        );
        let long_hint = ui.input_placeholder.text();
        ui.apply_bot_reply(target, reply_message(20, false));
        assert_eq!(ui.input_placeholder.text(), long_hint);
        ui.show_chat(1, None);
        assert_eq!(ui.input_placeholder.text(), "Сообщение");
        ui.show_chat(7, None);
        settle(|| ui.bot_reply_request.borrow().is_none());
        assert_eq!(ui.input_placeholder.text(), long_hint);
        let mut hidden = reply_message(23, false);
        hidden.bot_markup = Some(BotMarkup::Hide { selective: false });
        ui.apply_bot_reply(target, hidden);
        assert_eq!(ui.input_placeholder.text(), "Сообщение");
        assert!(window.width() <= 360);
        window.close();
    });
}

fn find_control<W: IsA<gtk::Widget> + Clone>(
    root: &impl IsA<gtk::Widget>,
    predicate: &impl Fn(&W) -> bool,
) -> Option<W> {
    if let Ok(widget) = root.as_ref().clone().downcast::<W>()
        && predicate(&widget)
    {
        return Some(widget);
    }
    let mut child = root.as_ref().first_child();
    while let Some(widget) = child {
        if let Some(found) = find_control(&widget, predicate) {
            return Some(found);
        }
        child = widget.next_sibling();
    }
    None
}

fn install_poll_request(ui: &Rc<Ui>, target: Conversation, quiz: Option<bool>) {
    settle(|| ui.bot_reply_request.borrow().is_none());
    let mut message = reply_message(20, true);
    message.topic = target.topic;
    let Some(crate::model::BotMarkup::Reply { rows, .. }) = &mut message.bot_markup else {
        unreachable!()
    };
    rows[0][0].action = crate::model::BotButtonAction::RequestPoll { quiz };
    let mut histories = ui.demo_messages.borrow_mut();
    let history = histories.entry(target.chat).or_default();
    history.retain(|message| message.id != 20);
    history.push(message.clone());
    drop(histories);
    ui.messages.borrow_mut().insert(20, message.clone());
    ui.apply_bot_reply(target, message);
    ui.bot_reply_toggle.set_active(true);
}

fn fill_requested_poll(dialog: &adw::Dialog, quiz: bool) -> gtk::Button {
    for (title, text) in [
        ("Вопрос", "Вымышленный вопрос бота"),
        ("Вариант 1", "Первый"),
        ("Вариант 2", "Второй"),
    ] {
        let row = find_control(dialog, &|row: &adw::EntryRow| row.title() == title).unwrap();
        row.set_text(text);
        if quiz && title == "Вариант 1" {
            find_control(&row, &|_: &gtk::CheckButton| true)
                .unwrap()
                .set_active(true);
        }
    }
    find_control(dialog, &|button: &gtk::Button| {
        button.label().as_deref()
            == Some(if quiz {
                "Создать викторину"
            } else {
                "Создать опрос"
            })
    })
    .unwrap()
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn bot_requested_polls_keep_the_type_source_reply_and_composer() {
    gtk::test_synced(|| {
        for (required, quiz, id) in [
            (None, true, "io.github.skae798.tgrust.BotPollAny"),
            (
                Some(false),
                false,
                "io.github.skae798.tgrust.BotPollRegular",
            ),
            (Some(true), true, "io.github.skae798.tgrust.BotPollQuiz"),
        ] {
            let (window, ui, root) = scene(id);
            let target = Conversation::from(7);
            install_poll_request(&ui, target, required);
            let reply = Reply {
                id: 1,
                preview: ui.messages.borrow()[&1].reply_preview(),
            };
            ui.replies.borrow_mut().insert(target, reply.clone());
            let upload = crate::uploads::fixture("draft.txt", UploadKind::File, b"Synthetic draft");
            ui.uploads.borrow_mut().insert(target, vec![upload.clone()]);
            let before = ui.demo_messages.borrow()[&7].len();
            settle(|| named(&root, "bot-reply-20-0-0").is_some_and(|w| w.is_mapped()));
            let button = named(&root, "bot-reply-20-0-0")
                .unwrap()
                .downcast::<gtk::Button>()
                .unwrap();
            assert!(button.grab_focus());
            button.emit_clicked();
            button.emit_clicked();
            let dialog = window.visible_dialog().unwrap();
            settle(|| dialog.is_mapped());
            assert_eq!(ui.demo_messages.borrow()[&7].len(), before);
            let switch =
                find_control(&dialog, &|row: &adw::SwitchRow| row.title() == "Викторина").unwrap();
            assert_eq!(switch.is_sensitive(), required.is_none());
            assert_eq!(switch.is_active(), required.unwrap_or(false));
            if required.is_some() {
                switch.set_active(!quiz);
                fill_requested_poll(&dialog, !quiz).emit_clicked();
                assert!(
                    find_control(&dialog, &|label: &gtk::Label| label.text()
                        == "Бот запросил другой тип опроса")
                    .unwrap()
                    .is_visible()
                );
                assert_eq!(ui.demo_messages.borrow()[&7].len(), before);
            }
            switch.set_active(quiz);
            fill_requested_poll(&dialog, quiz).emit_clicked();
            settle(|| window.visible_dialog().is_none());
            let history = ui.demo_messages.borrow();
            let sent: Vec<_> = history[&7]
                .iter()
                .filter(|m| m.outgoing && m.poll.is_some())
                .collect();
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].reply_to, Some(20));
            assert_eq!(sent[0].poll.as_ref().unwrap().quiz, quiz);
            drop(history);
            assert_eq!(editor_text(&ui.input.buffer()).text, "Несвязанный черновик");
            assert_eq!(ui.replies.borrow()[&target].id, reply.id);
            assert!(ui.uploads.borrow()[&target][0] == upload);
            assert!(!ui.bot_reply_visibility.borrow()[&target].2);
            window.close();
        }
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn bot_requested_poll_cancellation_stale_keyboard_and_group_guard() {
    gtk::test_synced(|| {
        let (window, ui, root) = scene("io.github.skae798.tgrust.BotPollStale");
        install_poll_request(&ui, 7.into(), Some(false));
        settle(|| named(&root, "bot-reply-20-0-0").is_some_and(|w| w.is_mapped()));
        let button = named(&root, "bot-reply-20-0-0")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        let before = ui.demo_messages.borrow()[&7].len();
        button.emit_clicked();
        let dialog = window.visible_dialog().unwrap();
        settle(|| dialog.is_mapped());
        dialog.close();
        settle(|| window.visible_dialog().is_none());
        assert_eq!(ui.demo_messages.borrow()[&7].len(), before);
        assert!(ui.bot_reply_visibility.borrow()[&Conversation::from(7)].2);
        button.emit_clicked();
        let dialog = window.visible_dialog().unwrap();
        settle(|| dialog.is_mapped());
        let submit = fill_requested_poll(&dialog, false);
        ui.demo_messages
            .borrow_mut()
            .get_mut(&7)
            .unwrap()
            .iter_mut()
            .find(|message| message.id == 20)
            .unwrap()
            .bot_markup = Some(crate::model::BotMarkup::Hide { selective: false });
        submit.emit_clicked();
        settle(|| submit.is_sensitive());
        assert!(
            find_control(&dialog, &|label: &gtk::Label| label
                .text()
                .contains("Клавиатура бота изменилась"))
            .unwrap()
            .is_visible()
        );
        assert_eq!(ui.demo_messages.borrow()[&7].len(), before);
        assert_eq!(
            find_control(&dialog, &|row: &adw::EntryRow| row.title() == "Вопрос")
                .unwrap()
                .text(),
            "Вымышленный вопрос бота"
        );
        dialog.close();
        settle(|| window.visible_dialog().is_none());
        ui.show_chat(1, None);
        install_poll_request(&ui, 1.into(), None);
        settle(|| named(&root, "bot-reply-20-0-0").is_some_and(|w| w.is_mapped()));
        let group_button = named(&root, "bot-reply-20-0-0")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        assert!(!group_button.is_sensitive());
        group_button.emit_clicked();
        assert!(window.visible_dialog().is_none());
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn bot_reply_keyboard_sends_source_bound_text_without_losing_the_draft() {
    gtk::test_synced(|| {
        let (window, ui, root) = scene("io.github.skae798.tgrust.BotReplyKeyboard");
        let message = reply_message(2, true);
        ui.demo_messages
            .borrow_mut()
            .entry(7)
            .or_insert_with(|| demo::history(7))
            .push(message.clone());
        ui.messages.borrow_mut().insert(2, message);
        ui.render_history(false);
        settle(|| named(&root, "bot-reply-2-0-0").is_some_and(|button| button.is_mapped()));
        let button = named(&root, "bot-reply-2-0-0")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        assert!(button.grab_focus());
        button.emit_clicked();
        button.emit_clicked();
        settle(|| {
            ui.bot_send_requests.borrow().is_empty()
                && ui
                    .messages
                    .borrow()
                    .values()
                    .any(|message| message.outgoing && message.text == "Продолжить")
        });
        assert_eq!(
            ui.messages
                .borrow()
                .values()
                .filter(|message| message.outgoing
                    && message.text == "Продолжить"
                    && message.reply_to == Some(2))
                .count(),
            1
        );
        assert_eq!(editor_text(&ui.input.buffer()).text, "Несвязанный черновик");
        assert!(
            !named(&root, "bot-reply-2-0-0").unwrap().is_mapped(),
            "single_use keyboard stayed open"
        );
        window.close();
    });
}

#[test]
fn uncertain_bot_send_identity_is_scoped_to_keyboard_source_and_button() {
    let target = Conversation::from(7);
    let mut attempts = super::bot_controls::SendAttempts::default();
    let text = FormattedText {
        text: "Продолжить".into(),
        spans: Vec::new(),
    };
    let source = |id| crate::model::BotReplyRequest {
        target,
        message: id,
        keyboard: reply_message(id, false).bot_markup.unwrap(),
        row: 0,
        column: 0,
    };
    let first = attempts.begin(target, Some(source(2)), &text, None, || 11);
    assert_eq!(
        attempts.begin(target, Some(source(2)), &text, None, || 12),
        first
    );
    assert_eq!(
        attempts.begin(target, Some(source(3)), &text, None, || 13),
        [13]
    );
    attempts.delivered(target, &first);
    assert_eq!(
        attempts.begin(target, Some(source(3)), &text, None, || 14),
        [13]
    );
    assert_eq!(attempts.begin(target, None, &text, None, || 15), [15]);
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn bot_reply_hide_replacement_and_chat_switch_do_not_resurrect_old_controls() {
    gtk::test_synced(|| {
        let (window, ui, root) = scene("io.github.skae798.tgrust.BotReplyLifetime");
        settle(|| ui.bot_reply_request.borrow().is_none());
        ui.apply_bot_reply(7.into(), reply_message(3, false));
        settle(|| named(&root, "bot-reply-3-0-0").is_some_and(|button| button.is_mapped()));
        let old = named(&root, "bot-reply-3-0-0")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        let mut hide = reply_message(4, false);
        hide.bot_markup = Some(crate::model::BotMarkup::Hide { selective: false });
        ui.apply_bot_reply(7.into(), hide);
        assert!(!ui.bot_reply_scroll.is_visible());
        assert!(!ui.bot_reply_toggle.is_visible());
        ui.apply_bot_reply(7.into(), reply_message(3, false));
        assert!(
            !ui.bot_reply_toggle.is_visible(),
            "Older pagination resurrected the hidden keyboard"
        );
        old.emit_clicked();
        assert!(ui.bot_send_requests.borrow().is_empty());
        ui.demo_messages
            .borrow_mut()
            .entry(7)
            .or_insert_with(|| demo::history(7))
            .push(reply_message(5, false));
        ui.apply_bot_reply(7.into(), reply_message(5, false));
        settle(|| named(&root, "bot-reply-5-0-0").is_some_and(|button| button.is_mapped()));
        ui.bot_reply_toggle.set_active(false);
        ui.show_chat(1, None);
        assert!(!ui.bot_reply_scroll.is_visible());
        ui.show_chat(7, None);
        ui.apply_bot_reply(7.into(), reply_message(5, false));
        assert!(
            !ui.bot_reply_scroll.is_visible(),
            "A manual hide was forgotten when reopening the chat"
        );
        assert_eq!(editor_text(&ui.input.buffer()).text, "Несвязанный черновик");
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn latest_bot_keyboard_metadata_keeps_an_older_unread_window_intact() {
    gtk::test_synced(|| {
        let (window, ui, _root) = scene("io.github.skae798.tgrust.BotReplyUnread");
        settle(|| ui.bot_reply_request.borrow().is_none());
        ui.cancel_visible_read();
        ui.has_newer.set(true);
        ui.unread_boundary.set(Some(1));
        let ids = ui.messages.borrow().keys().copied().collect::<Vec<_>>();
        let mut messages = demo::history(7);
        messages.push(reply_message(500, false));
        ui.demo_messages.borrow_mut().insert(7, messages);
        ui.load_bot_reply();
        settle(|| ui.bot_reply_request.borrow().is_none());
        assert_eq!(ui.bot_reply_source.borrow().as_ref().unwrap().1.id, 500);
        assert_eq!(
            ui.messages.borrow().keys().copied().collect::<Vec<_>>(),
            ids
        );
        assert!(ui.has_newer.get());
        assert_eq!(ui.unread_boundary.get(), Some(1));
        assert_eq!(editor_text(&ui.input.buffer()).text, "Несвязанный черновик");
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn slash_suggestions_complete_a_command_and_follow_the_current_chat() {
    gtk::test_synced(|| {
        let (window, ui, root) = scene("io.github.skae798.tgrust.BotSlashSuggestions");
        settle(|| !ui.bot_menu_commands.borrow().is_empty());
        ui.input.buffer().set_text("/he");
        settle(|| named(&root, "bot-suggestion-help").is_some_and(|button| button.is_mapped()));
        let suggestion = named(&root, "bot-suggestion-help")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        ui.input.grab_focus();
        let keys = ui
            .input
            .observe_controllers()
            .iter::<glib::Object>()
            .filter_map(|object| object.ok()?.downcast::<gtk::EventControllerKey>().ok())
            .find(|keys| keys.name().as_deref() == Some("composer-send-keys"))
            .unwrap();
        assert!(keys.emit_by_name::<bool>(
            "key-pressed",
            &[
                &gtk::gdk::Key::Down,
                &0u32,
                &gtk::gdk::ModifierType::empty()
            ]
        ));
        assert_eq!(
            gtk::prelude::RootExt::focus(&window),
            Some(suggestion.clone().upcast())
        );
        let navigation = ui
            .bot_suggestions
            .observe_controllers()
            .iter::<glib::Object>()
            .filter_map(|object| object.ok()?.downcast::<gtk::EventControllerKey>().ok())
            .find(|keys| keys.name().as_deref() == Some("bot-suggestion-navigation"))
            .unwrap();
        assert!(navigation.emit_by_name::<bool>(
            "key-pressed",
            &[&gtk::gdk::Key::Up, &0u32, &gtk::gdk::ModifierType::empty()]
        ));
        assert_eq!(
            gtk::prelude::RootExt::focus(&window),
            Some(ui.input.clone().upcast())
        );
        assert!(keys.emit_by_name::<bool>(
            "key-pressed",
            &[
                &gtk::gdk::Key::Down,
                &0u32,
                &gtk::gdk::ModifierType::empty()
            ]
        ));
        assert!(navigation.emit_by_name::<bool>(
            "key-pressed",
            &[
                &gtk::gdk::Key::Escape,
                &0u32,
                &gtk::gdk::ModifierType::empty()
            ]
        ));
        assert!(!ui.bot_suggestion_scroll.is_visible());
        assert_eq!(editor_text(&ui.input.buffer()).text, "/he");
        ui.update_bot_suggestions();
        settle(|| named(&root, "bot-suggestion-help").is_some_and(|button| button.is_mapped()));
        let suggestion = named(&root, "bot-suggestion-help")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        capture(&window, &ui, "bot-slash-commands");
        suggestion.emit_clicked();
        assert_eq!(editor_text(&ui.input.buffer()).text, "/help ");
        assert!(
            ui.bot_send_requests.borrow().is_empty(),
            "Completion sent a message before confirmation"
        );
        ui.show_chat(2, None);
        ui.input.buffer().set_text("/he");
        assert!(!suggestion.is_mapped());
        suggestion.emit_clicked();
        assert_eq!(editor_text(&ui.input.buffer()).text, "/he");
        ui.show_chat(7, None);
        assert_eq!(editor_text(&ui.input.buffer()).text, "/help ");
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn group_command_menu_sends_to_the_chosen_bot_without_consuming_a_draft() {
    gtk::test_synced(|| {
        let (window, ui, _root) = scene("io.github.skae798.tgrust.GroupBotCommands");
        ui.show_chat(1, None);
        ui.input.buffer().set_text("Черновик группы");
        settle(|| ui.bot_menu_commands.borrow().len() == 2);
        assert!(ui.bot_menu_button.is_visible());
        ui.bot_menu_button.popup();
        let popover = ui.bot_menu_button.popover().unwrap();
        settle(|| popover.is_mapped());
        let first = named(popover.upcast_ref(), "bot-command-help@project_bot")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        assert!(named(popover.upcast_ref(), "bot-command-help@planner_bot").is_some());
        first.emit_clicked();
        settle(|| {
            ui.bot_send_requests.borrow().is_empty()
                && ui
                    .messages
                    .borrow()
                    .values()
                    .any(|message| message.outgoing && message.text == "/help@project_bot")
        });
        assert!(
            !ui.messages
                .borrow()
                .values()
                .any(|message| message.outgoing && message.text == "/help@planner_bot")
        );
        assert_eq!(editor_text(&ui.input.buffer()).text, "Черновик группы");
        window.close();
    });
}

#[test]
fn slash_completion_only_accepts_a_single_command_token() {
    use super::bot_controls::command_query;
    for invalid in [
        "hello /help",
        "/help arg",
        "/help\n",
        "/помощь",
        "/help@one@two",
    ] {
        assert!(command_query(invalid).is_none());
    }
    assert_eq!(
        command_query("/He@Project_Bot").as_deref(),
        Some("/he@project_bot")
    );
    assert_eq!(command_query("/").as_deref(), Some("/"));
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn group_bot_command_stays_in_the_selected_forum_topic() {
    gtk::test_synced(|| {
        let (window, ui, _root) = scene("io.github.skae798.tgrust.TopicBotCommands");
        let chat = demo::FORUM_CHAT;
        let topic = demo::ForumTopics::for_chat(chat).topic(100).unwrap();
        ui.show_conversation(ui.chat_view(chat).unwrap(), Some(topic), None);
        ui.input.buffer().set_text("Черновик темы");
        settle(|| ui.bot_menu_commands.borrow().len() == 2);
        ui.bot_menu_button.popup();
        let popover = ui.bot_menu_button.popover().unwrap();
        settle(|| popover.is_mapped());
        named(popover.upcast_ref(), "bot-command-help@planner_bot")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap()
            .emit_clicked();
        settle(|| {
            ui.bot_send_requests.borrow().is_empty()
                && ui
                    .demo_messages
                    .borrow()
                    .get(&chat)
                    .is_some_and(|messages| {
                        messages
                            .iter()
                            .any(|message| message.outgoing && message.text == "/help@planner_bot")
                    })
        });
        let outgoing = ui
            .demo_messages
            .borrow()
            .get(&chat)
            .unwrap()
            .iter()
            .find(|message| message.outgoing && message.text == "/help@planner_bot")
            .unwrap()
            .clone();
        assert_eq!(outgoing.topic, Some(100));
        assert_eq!(
            ui.conversation(),
            Some(Conversation {
                chat,
                topic: Some(100)
            })
        );
        assert_eq!(editor_text(&ui.input.buffer()).text, "Черновик темы");
        assert!(
            ui.demo_messages
                .borrow()
                .get(&chat)
                .unwrap()
                .iter()
                .any(|message| message.topic == Some(200))
        );
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn bot_text_controls_follow_chat_write_permissions() {
    gtk::test_synced(|| {
        let (window, ui, _root) = scene("io.github.skae798.tgrust.BotWritePermissions");
        settle(|| {
            ui.bot_menu_request.borrow().is_none() && ui.bot_reply_request.borrow().is_none()
        });
        ui.input.buffer().set_text("/he");
        assert!(ui.bot_menu_button.is_sensitive());
        ui.set_chat_writability(false);
        assert!(!ui.bot_menu_button.is_sensitive());
        assert!(!ui.bot_reply_panel.is_sensitive());
        assert!(!ui.bot_suggestion_scroll.is_sensitive());
        ui.set_chat_writability(true);
        assert!(ui.bot_menu_button.is_sensitive());
        assert!(ui.bot_reply_panel.is_sensitive());
        assert_eq!(editor_text(&ui.input.buffer()).text, "/he");
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn stale_bot_menu_refresh_cannot_clear_commands_in_the_new_chat() {
    gtk::test_synced(|| {
        let (window, ui, _root) = scene("io.github.skae798.tgrust.BotMenuStaleRefresh");
        settle(|| !ui.bot_menu_commands.borrow().is_empty());
        let popover = ui.bot_menu_button.popover().unwrap();
        let old_command = named(popover.upcast_ref(), "bot-command-help").unwrap();
        let old_reload = old_command
            .parent()
            .unwrap()
            .last_child()
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        ui.show_chat(1, None);
        settle(|| ui.bot_menu_commands.borrow().len() == 2);
        assert!(
            ui.bot_menu_commands
                .borrow()
                .iter()
                .all(|command| command.name.contains('@'))
        );
        old_reload.emit_clicked();
        assert_eq!(
            ui.bot_menu_commands.borrow().len(),
            2,
            "A detached refresh cleared the new chat's commands"
        );
        assert!(
            ui.bot_menu_commands
                .borrow()
                .iter()
                .all(|command| command.name.contains('@'))
        );
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn received_bot_metadata_replaces_open_commands_without_touching_the_conversation() {
    gtk::test_synced(|| {
        let (window, ui, root) = scene("io.github.skae798.tgrust.BotMetadataUpdates");
        settle(|| ui.bot_menu_request.borrow().is_none());
        ui.load_bot_commands_with(7, async {
            Ok((
                vec![crate::model::BotCommand {
                    name: "/obsolete".into(),
                    description: "Прежняя вымышленная команда".into(),
                }],
                crate::model::BotMenuKind::Commands,
            ))
        });
        settle(|| ui.bot_menu_request.borrow().is_none());
        ui.input.buffer().set_text("/");
        settle(|| named(&root, "bot-suggestion-obsolete").is_some_and(|w| w.is_mapped()));
        let old_suggestion = named(&root, "bot-suggestion-obsolete")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        ui.bot_menu_button.popup();
        let old_menu = ui.bot_menu_button.popover().unwrap();
        settle(|| old_menu.is_mapped());
        let old_command = named(old_menu.upcast_ref(), "bot-command-obsolete")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        let target = Conversation::from(7);
        let upload =
            crate::uploads::fixture("draft.txt", UploadKind::File, b"Synthetic metadata draft");
        ui.uploads.borrow_mut().insert(target, vec![upload.clone()]);
        ui.replies.borrow_mut().insert(
            target,
            Reply {
                id: 1,
                preview: ui.messages.borrow()[&1].reply_preview(),
            },
        );
        ui.cancel_visible_read();
        ui.has_newer.set(true);
        ui.unread_boundary.set(Some(1));
        let ids = ui.messages.borrow().keys().copied().collect::<Vec<_>>();
        let count = ui.demo_messages.borrow()[&7].len();
        let (changes, received) = tokio::sync::watch::channel(UpdateStatus::default());
        let (stop, stopping) = tokio::sync::watch::channel(false);
        let (notify, mut notifications) = tokio::sync::mpsc::channel(1);
        let task = ui
            .runtime
            .spawn(super::update_delivery::forward(received, stopping, notify));
        let applied = Rc::new(Cell::new(0));
        glib::spawn_future_local({
            let weak = Rc::downgrade(&ui);
            let applied = applied.clone();
            async move {
                let mut previous = UpdateStatus::default();
                while let Some(current) = notifications.recv().await {
                    let Some(ui) = weak.upgrade() else { break };
                    ui.refresh_bot_controls(previous, current);
                    previous = current;
                    applied.set(applied.get() + 1);
                }
            }
        });
        changes.send_modify(|status| status.revision = 1);
        settle(|| applied.get() == 1);
        assert_eq!(ui.bot_menu_commands.borrow()[0].name, "/obsolete");
        changes.send_modify(|status| status.bot_controls_revision = 1);
        settle(|| {
            ui.bot_menu_commands
                .borrow()
                .iter()
                .any(|command| command.name == "/help")
        });
        settle(|| named(&root, "bot-suggestion-help").is_some_and(|w| w.is_mapped()));
        assert!(!old_menu.is_mapped());
        old_command.emit_clicked();
        old_suggestion.emit_clicked();
        assert_eq!(ui.demo_messages.borrow()[&7].len(), count);
        assert_eq!(editor_text(&ui.input.buffer()).text, "/");
        assert!(ui.uploads.borrow()[&target][0] == upload);
        assert_eq!(ui.replies.borrow()[&target].id, 1);
        assert_eq!(
            ui.messages.borrow().keys().copied().collect::<Vec<_>>(),
            ids
        );
        assert!(ui.has_newer.get());
        assert_eq!(ui.unread_boundary.get(), Some(1));
        stop.send(true).unwrap();
        ui.runtime.block_on(task).unwrap();

        let (release, held) = oneshot::channel::<()>();
        ui.load_bot_commands_with(7, async move {
            let _ = held.await;
            Ok((
                vec![crate::model::BotCommand {
                    name: "/stale".into(),
                    description: "Запоздалый вымышленный ответ".into(),
                }],
                crate::model::BotMenuKind::Commands,
            ))
        });
        ui.refresh_bot_controls(
            UpdateStatus::default(),
            UpdateStatus {
                bot_controls_revision: 2,
                ..Default::default()
            },
        );
        let _ = release.send(());
        settle(|| ui.bot_menu_request.borrow().is_none());
        assert!(
            ui.bot_menu_commands
                .borrow()
                .iter()
                .any(|command| command.name == "/help")
        );
        assert!(
            ui.bot_menu_commands
                .borrow()
                .iter()
                .all(|command| command.name != "/stale")
        );
        ui.load_bot_commands_with(7, async {
            Ok((
                Vec::new(),
                crate::model::BotMenuKind::WebApp {
                    text: "Вымышленное веб-меню".into(),
                    url: "https://example.org/".into(),
                },
            ))
        });
        settle(|| ui.bot_menu_request.borrow().is_none());
        let web_menu = ui.bot_menu_button.popover().unwrap();
        assert!(
            !super::menu_tests::find_button(&web_menu, "Вымышленное веб-меню")
                .unwrap()
                .is_sensitive()
        );
        ui.refresh_bot_controls(
            UpdateStatus::default(),
            UpdateStatus {
                bot_controls_revision: 3,
                ..Default::default()
            },
        );
        settle(|| ui.bot_menu_request.borrow().is_none());
        assert!(
            ui.bot_menu_commands
                .borrow()
                .iter()
                .any(|command| command.name == "/help")
        );
        assert!(
            super::menu_tests::find_button(
                &ui.bot_menu_button.popover().unwrap(),
                "Вымышленное веб-меню"
            )
            .is_none()
        );
        ui.show_chat(1, None);
        settle(|| ui.bot_menu_request.borrow().is_none());
        ui.load_bot_commands_with(1, async {
            Ok((Vec::new(), crate::model::BotMenuKind::Commands))
        });
        settle(|| ui.bot_menu_request.borrow().is_none());
        assert!(ui.bot_menu_commands.borrow().is_empty());
        ui.refresh_bot_controls(
            UpdateStatus::default(),
            UpdateStatus {
                bot_controls_revision: 3,
                ..Default::default()
            },
        );
        settle(|| !ui.bot_menu_commands.borrow().is_empty());
        assert!(
            ui.bot_menu_commands
                .borrow()
                .iter()
                .all(|command| command.name.contains('@'))
        );
        ui.show_chat(2, None);
        ui.refresh_bot_controls(
            UpdateStatus::default(),
            UpdateStatus {
                bot_controls_revision: 4,
                ..Default::default()
            },
        );
        assert!(ui.bot_menu_request.borrow().is_none());
        assert!(!ui.bot_menu_button.is_visible());
        ui.show_chat(demo::FORUM_CHAT, None);
        settle(|| ui.bot_menu_request.borrow().is_none());
        assert!(ui.conversation().is_none());
        ui.refresh_bot_controls(
            UpdateStatus::default(),
            UpdateStatus {
                bot_controls_revision: 5,
                ..Default::default()
            },
        );
        assert!(ui.bot_menu_request.borrow().is_none());
        // Selecting a forum without a topic leaves its chooser hosted by the window.
        assert!(window.visible_dialog().is_some());
        crate::test_windows::close_application_window(&window);
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn bot_profile_button_opens_the_user_without_changing_chat_or_sending_text() {
    gtk::test_synced(|| {
        let (window, ui, root) = scene("io.github.skae798.tgrust.BotUserProfile");
        let button = named(&root, "bot-button-1-2-0")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        settle(|| button.is_mapped());
        assert!(button.is_sensitive());
        assert!(button.grab_focus());
        let before = ui.messages.borrow().len();
        button.emit_clicked();
        settle(|| {
            ui.profile_dialog.upgrade().is_some_and(|dialog| {
                fn has_name(widget: &gtk::Widget) -> bool {
                    if widget
                        .clone()
                        .downcast::<gtk::Label>()
                        .is_ok_and(|label| label.text() == "Анна Соколова")
                    {
                        return true;
                    }
                    let mut child = widget.first_child();
                    while let Some(widget) = child {
                        if has_name(&widget) {
                            return true;
                        }
                        child = widget.next_sibling();
                    }
                    false
                }
                has_name(dialog.upcast_ref())
            })
        });
        assert_eq!(ui.conversation(), Some(7.into()));
        assert_eq!(ui.messages.borrow().len(), before);
        assert_eq!(ui.demo_bot_callback_count.get(), 0);
        assert_eq!(editor_text(&ui.input.buffer()).text, "Несвязанный черновик");
        let profile = ui.profile_dialog.upgrade().unwrap();
        profile.close();
        settle(|| profile.root().is_none());
        drop(profile);
        // A retained button cannot open a profile after its markup was replaced.
        ui.messages.borrow_mut().get_mut(&1).unwrap().bot_markup = None;
        button.emit_clicked();
        assert!(window.visible_dialog().is_none());
        ui.show_chat(1, None);
        button.emit_clicked();
        assert!(window.visible_dialog().is_none());
        assert_eq!(ui.conversation(), Some(1.into()));
        window.close();
    });
}
