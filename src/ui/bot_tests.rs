use super::*;

#[track_caller]
fn settle(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() && Instant::now() < deadline {
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(ready(), "Bot UI did not settle");
}

fn named(widget: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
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

fn scene(id: &str) -> (adw::ApplicationWindow, Rc<Ui>, gtk::Widget) {
    let app = crate::application(true);
    app.set_application_id(Some(id));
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
        super::menu_tests::snapshot(&window, "bot-inline-controls");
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
        ui.show_chat(1, None);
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
