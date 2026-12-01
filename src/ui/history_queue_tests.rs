use super::*;

fn settle(label: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !ready() && Instant::now() < deadline {
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(ready(), "History did not settle: {label}");
}

pub(super) fn scene(id: &str) -> (adw::ApplicationWindow, Rc<Ui>) {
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
    window.set_default_size(900, 700);
    let template = demo::history(1)
        .into_iter()
        .find(|message| {
            message.attachment.is_none() && message.poll.is_none() && message.sticker.is_none()
        })
        .unwrap();
    let history = (1..=120)
        .map(|id| Message {
            id,
            text: format!("Синтетическое сообщение {id}"),
            outgoing: false,
            self_authored: false,
            reply_to: None,
            reply_preview: None,
            styles: Vec::new(),
            links: Vec::new(),
            timestamp: 1_800_000_000,
            ..template.clone()
        })
        .collect();
    ui.selection.set(None);
    ui.loaded.set(false);
    ui.demo_messages.borrow_mut().insert(1, history);
    ui.chats
        .borrow_mut()
        .iter_mut()
        .find(|chat| chat.id == 1)
        .unwrap()
        .unread = 0;
    ui.show_chat(1, None);
    settle("initial latest page", || {
        ui.scroll.is_mapped() && ui.history_scroll.get().is_none()
    });
    assert!(ui.messages.borrow().contains_key(&120));
    (window, ui)
}

fn add_incoming(ui: &Ui, id: i32) {
    let template = ui.messages.borrow().last_key_value().unwrap().1.clone();
    ui.demo_messages
        .borrow_mut()
        .get_mut(&1)
        .unwrap()
        .push(Message {
            id,
            text: format!("Синтетическое новое сообщение {id}"),
            outgoing: false,
            self_authored: false,
            ..template
        });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn fresh_messages_are_not_blocked_by_a_slow_older_history_response() {
    gtk::test_synced(|| {
        let (window, ui) = scene("io.github.skae798.tgrust.HistoryUpdatePriority");
        let before = *ui.messages.borrow().first_key_value().unwrap().0;
        let (release, gate) = oneshot::channel();
        ui.history_response_gate.replace(Some(gate));
        ui.load_history(Some(before));
        assert!(ui.history_refresh.get());
        add_incoming(&ui, 121);
        ui.load_history(None);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !ui.messages.borrow().contains_key(&121) && Instant::now() < deadline {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(5));
        }
        let delivered = ui.messages.borrow().contains_key(&121);
        let older_cancelled = release.send(()).is_err();
        window.close();
        assert!(
            delivered,
            "A held older-page response blocked a fresh incoming message"
        );
        assert!(older_cancelled, "Superseded older request was left running");
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn a_cancelled_older_callback_cannot_release_the_current_refresh() {
    gtk::test_synced(|| {
        let (window, ui) = scene("io.github.skae798.tgrust.HistoryCancelledCallback");
        let before = *ui.messages.borrow().first_key_value().unwrap().0;
        let (old_release, old_gate) = oneshot::channel();
        ui.history_response_gate.replace(Some(old_gate));
        ui.load_history(Some(before));
        let (latest_release, latest_gate) = oneshot::channel();
        ui.history_response_gate.replace(Some(latest_gate));
        add_incoming(&ui, 121);
        ui.load_history(None);
        let deadline = Instant::now() + Duration::from_millis(200);
        while Instant::now() < deadline {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            ui.history_refresh.get(),
            "An old cancellation released a newer request's gate"
        );
        assert!(old_release.send(()).is_err());
        assert!(
            latest_release.send(()).is_ok(),
            "An old callback cancelled the new request"
        );
        settle("held latest page", || {
            !ui.history_refresh.get() && ui.history_scroll.get().is_none()
        });
        assert!(ui.messages.borrow().contains_key(&121));
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn switching_chats_cancels_held_history_without_replacing_the_new_chat() {
    gtk::test_synced(|| {
        let (window, ui) = scene("io.github.skae798.tgrust.HistorySwitchCancellation");
        let before = *ui.messages.borrow().first_key_value().unwrap().0;
        let (release, gate) = oneshot::channel();
        ui.history_response_gate.replace(Some(gate));
        ui.load_history(Some(before));
        ui.show_chat(2, None);
        let messages: Vec<_> = ui
            .messages
            .borrow()
            .values()
            .map(|message| (message.id, message.text.clone()))
            .collect();
        settle("new chat allocation", || ui.history_scroll.get().is_none());
        let deadline = Instant::now() + Duration::from_millis(200);
        while Instant::now() < deadline {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            release.send(()).is_err(),
            "Switching chats left the old fetch running"
        );
        assert_eq!(ui.conversation(), Some(2.into()));
        assert_eq!(
            ui.messages
                .borrow()
                .values()
                .map(|message| (message.id, message.text.clone()))
                .collect::<Vec<_>>(),
            messages
        );
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn received_update_reaches_history_while_an_older_page_is_held() {
    gtk::test_synced(|| {
        let (window, ui) = scene("io.github.skae798.tgrust.UpdateDelivery");
        let before = *ui.messages.borrow().first_key_value().unwrap().0;
        let (release, gate) = oneshot::channel();
        ui.history_response_gate.replace(Some(gate));
        ui.load_history(Some(before));
        add_incoming(&ui, 121);
        let buffer = ui.input.buffer();
        buffer.set_text("Несохранённый черновик");
        let (changes, receive) = tokio::sync::watch::channel(UpdateStatus::default());
        let (stop, stopping) = tokio::sync::watch::channel(false);
        let (notify, mut notifications) = tokio::sync::mpsc::channel(1);
        let task = ui
            .runtime
            .spawn(super::update_delivery::forward(receive, stopping, notify));
        let weak = Rc::downgrade(&ui);
        glib::spawn_future_local(async move {
            // The fake transport supplies history from the demo store; the bridge
            // and refresh scheduler are the same ones used for received changes.
            while notifications.recv().await.is_some() {
                let Some(ui) = weak.upgrade() else { break };
                ui.load_history(None);
            }
        });
        let started = Instant::now();
        changes.send_modify(|s| s.revision = 1);
        let deadline = started + Duration::from_millis(250);
        while !ui.messages.borrow().contains_key(&121) && Instant::now() < deadline {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(2));
        }
        let delivered = ui.messages.borrow().contains_key(&121);
        let elapsed = started.elapsed();
        stop.send(true).unwrap();
        ui.runtime.block_on(task).unwrap();
        let cancelled = release.send(()).is_err();
        assert_eq!(
            buffer.text(&buffer.start_iter(), &buffer.end_iter(), false),
            "Несохранённый черновик"
        );
        window.close();
        assert!(
            delivered,
            "Received update did not appear within 250 ms: {elapsed:?}"
        );
        assert!(
            cancelled,
            "Received update waited for the held older history"
        );
        eprintln!("Synthetic received-update to history model: {elapsed:?}");
    });
}
