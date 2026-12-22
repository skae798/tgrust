use super::*;
use crate::model::ReceivedChange;
use crate::telegram::history_updates::State;

fn source(ui: &Ui) -> Arc<std::sync::Mutex<State>> {
    let state = Arc::new(std::sync::Mutex::new(State::default()));
    let stamps = state.clone();
    let events = state.clone();
    ui.received_source
        .replace(Some(super::live_history::TestSource {
            stamp: Box::new(move |chat| stamps.lock().unwrap().stamp(chat)),
            events: Box::new(move |chat, from| events.lock().unwrap().since(chat, from)),
        }));
    state
}

fn settle(label: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(6);
    while !ready() && Instant::now() < deadline {
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(ready(), "Received scene did not settle: {label}");
}

fn publish(state: &std::sync::Mutex<State>, chat: i64, message: Message, new: bool) -> u64 {
    state.lock().unwrap().invalidate(
        Some(chat),
        !new,
        ReceivedChange::Message {
            chat,
            message: Box::new(message),
            is_new: new,
            preserve_reactions: false,
        },
    )
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn already_received_bot_reply_is_visible_while_history_rpc_is_held() {
    gtk::test_synced(|| {
        let (window, ui) =
            super::history_queue_tests::scene("io.github.skae798.tgrust.ReceivedBotWithoutHistory");
        let state = source(&ui);
        // This scenario starts in an already painted conversation, as when replying
        // to a bot. Initial window mapping/transition is outside receive latency.
        let clock = ui.history.frame_clock().unwrap();
        let frames = Rc::new(Cell::new(0));
        let ready = clock.connect_after_paint({
            let frames = frames.clone();
            move |_| frames.set(frames.get() + 1)
        });
        settle("initial painted conversation", || {
            ui.history.queue_draw();
            frames.get() >= 5 && ui.history_scroll.get().is_none()
        });
        clock.disconnect(ready);
        let (release, gate) = oneshot::channel();
        ui.history_response_gate.replace(Some(gate));
        ui.load_history(None);
        assert!(ui.history_refresh.get());
        let mut message = ui.messages.borrow().last_key_value().unwrap().1.clone();
        message.id = 121;
        message.text = "Готово: вымышленный ответ бота".into();
        message.outgoing = false;
        message.self_authored = false;
        ui.demo_messages
            .borrow_mut()
            .get_mut(&1)
            .unwrap()
            .push(message.clone());
        let clock = ui.history.frame_clock().unwrap();
        let painted = Rc::new(Cell::new(None::<Instant>));
        let handler = clock.connect_after_paint({
            let weak = Rc::downgrade(&ui);
            let painted = painted.clone();
            move |_| {
                if let Some(ui) = weak.upgrade()
                    && let Some(bubble) = ui.message_bubble(121)
                    && let Some(text) = named_child(&bubble, "message-text-121")
                        .and_then(|widget| widget.downcast::<gtk::Label>().ok())
                    && text.text().contains("Вымышленный ответ бота")
                    && let Some(bounds) = text.compute_bounds(&ui.scroll)
                    && bounds.height() > 0.0
                    && bounds.y() < ui.scroll.height() as f32
                    && bounds.y() + bounds.height() > 0.0
                    && painted.get().is_none()
                {
                    painted.set(Some(Instant::now()));
                }
            }
        });
        // Include the real bounded update bridge, rather than calling the UI directly.
        let (changes, receive) = tokio::sync::watch::channel(UpdateStatus::default());
        let (stop, stopping) = tokio::sync::watch::channel(false);
        let (notify, mut notifications) = tokio::sync::mpsc::channel(1);
        let task = ui
            .runtime
            .spawn(super::update_delivery::forward(receive, stopping, notify));
        let weak = Rc::downgrade(&ui);
        glib::spawn_future_local(async move {
            while notifications.recv().await.is_some() {
                let Some(ui) = weak.upgrade() else { break };
                ui.refresh_received_history();
            }
        });
        message.text = "Вымышленный ответ бота".into();
        {
            let mut chats = ui.chats.borrow_mut();
            let chat = chats.iter_mut().find(|chat| chat.id == 1).unwrap();
            chat.last_message_id = 120;
            chat.read_inbox_max_id = 120;
        }
        let mut stale = ui.chats.borrow().clone();
        let cursor = publish(&state, 1, message, true);
        let started = Instant::now();
        changes.send_modify(|status| status.events_revision = cursor);
        let deadline = started + Duration::from_millis(250);
        while painted.get().is_none() && Instant::now() < deadline {
            ui.history.queue_draw();
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(2));
        }
        let elapsed = painted.get().map(|painted| painted.duration_since(started));
        let delivered = elapsed.is_some_and(|elapsed| elapsed <= Duration::from_millis(250));
        clock.disconnect(handler);
        stop.send(true).unwrap();
        ui.runtime.block_on(task).unwrap();
        let rpc_held = ui.history_refresh.get();
        let preview = ui.chat_view(1).unwrap();
        assert_eq!(preview.last_message_id, 121);
        assert_eq!(preview.preview, "Вымышленный ответ бота");
        let batch = ui.received_since(0, 0).unwrap();
        ui.project_dialog_updates(&mut stale, &batch);
        ui.project_dialog_updates(&mut stale, &batch);
        let dialog = stale.iter().find(|chat| chat.id == 1).unwrap();
        assert_eq!(dialog.unread, 1);
        assert_eq!(dialog.preview, preview.preview);
        let still_owned = release.send(()).is_ok();
        settle("stale snapshot replay and hydration", || {
            !ui.history_refresh.get() && ui.history_refreshed.get().is_some()
        });
        let replayed = ui.messages.borrow().contains_key(&121);
        window.close();
        assert!(
            delivered,
            "An already received bot reply was not painted within 250 ms: {elapsed:?}"
        );
        assert!(
            rpc_held && still_owned,
            "The regression must hold the background history RPC until after delivery"
        );
        assert!(
            replayed,
            "The late history response erased the received reply"
        );
        eprintln!("Synthetic received event to painted reply: {elapsed:?}");
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn bot_edit_survives_an_old_history_response_with_its_buttons_and_draft() {
    gtk::test_synced(|| {
        let (window, ui) =
            super::history_queue_tests::scene("io.github.skae798.tgrust.ReceivedBotEdit");
        let state = source(&ui);
        let (release, gate) = oneshot::channel();
        ui.history_response_gate.replace(Some(gate));
        ui.load_history(None);
        ui.input.buffer().set_text("Вымышленный черновик");
        let mut edited = ui.messages.borrow()[&120].clone();
        edited.text = "Изменённый ответ".into();
        edited.bot_markup = demo::history(7).remove(0).bot_markup;
        edited.edited = true;
        for message in ui.demo_messages.borrow_mut().get_mut(&1).unwrap() {
            if message.id == 120 {
                *message = edited.clone();
            }
        }
        publish(&state, 1, edited.clone(), false);
        ui.refresh_received_history();
        assert_eq!(ui.messages.borrow()[&120].text, edited.text);
        assert_eq!(ui.messages.borrow()[&120].bot_markup, edited.bot_markup);
        let old_rpc = ui.history_request.borrow().as_ref().unwrap().token.clone();
        assert!(release.send(()).is_ok());
        settle("edited snapshot replay", || {
            !ui.history_refresh.get() && ui.history_refreshed.get().is_some()
        });
        assert_eq!(ui.messages.borrow()[&120].text, edited.text);
        assert_eq!(ui.messages.borrow()[&120].bot_markup, edited.bot_markup);
        assert_eq!(editor_text(&ui.input.buffer()).text, "Вымышленный черновик");
        assert!(
            ui.history_request
                .borrow()
                .as_ref()
                .is_none_or(|request| !Rc::ptr_eq(&old_rpc, &request.token))
        );
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn returning_to_cached_chat_replays_updates_before_a_held_refresh() {
    gtk::test_synced(|| {
        let (window, ui) =
            super::history_queue_tests::scene("io.github.skae798.tgrust.ReceivedCachedChat");
        let state = source(&ui);
        ui.show_chat(2, None);
        settle("other chat", || ui.history_scroll.get().is_none());
        let mut message = ui.demo_messages.borrow()[&1].last().unwrap().clone();
        message.id = 121;
        message.text = "Новое в другом чате".into();
        ui.demo_messages
            .borrow_mut()
            .get_mut(&1)
            .unwrap()
            .push(message.clone());
        publish(&state, 1, message, true);
        let other: Vec<_> = ui.messages.borrow().keys().copied().collect();
        ui.refresh_received_history();
        assert_eq!(
            ui.messages.borrow().keys().copied().collect::<Vec<_>>(),
            other
        );
        let (release, gate) = oneshot::channel();
        ui.history_response_gate.replace(Some(gate));
        ui.show_chat(1, None);
        assert!(ui.messages.borrow().contains_key(&121));
        assert_eq!(ui.unread_boundary.get(), Some(120));
        assert!(ui.history_refresh.get());
        assert!(release.send(()).is_ok());
        settle("cached refresh", || !ui.history_refresh.get());
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn evicted_received_events_reconcile_instead_of_retrying_an_unusable_cursor() {
    gtk::test_synced(|| {
        let (window, ui) =
            super::history_queue_tests::scene("io.github.skae798.tgrust.ReceivedGap");
        let state = source(&ui);
        let (release, gate) = oneshot::channel();
        ui.history_response_gate.replace(Some(gate));
        ui.load_history(None);
        ui.demo_messages
            .borrow_mut()
            .get_mut(&1)
            .unwrap()
            .retain(|message| message.id != 120);
        for _ in 0..140 {
            state.lock().unwrap().publish(ReceivedChange::Poll(
                PollUpdate {
                    solution_media: None,
                    id: -1,
                    target: None,
                    definition: None,
                    results: None,
                    total: Some(1),
                    solution: None,
                    partial: true,
                }
                .into(),
            ));
        }
        ui.refresh_received_history();
        assert!(ui.received_gap.get());
        assert!(release.send(()).is_ok());
        settle("gap recovery", || {
            !ui.history_refresh.get() && !ui.received_gap.get()
        });
        assert!(!ui.messages.borrow().contains_key(&120));
        assert_eq!(ui.history_received_cursor.get(), 140);
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn incoming_message_preserves_scrolling_during_both_history_updates() {
    gtk::test_synced(|| {
        let (window, ui) = super::history_tests::scene("io.github.skae798.tgrust.LiveScroll", 0);
        let state = source(&ui);
        let before = *ui.messages.borrow().first_key_value().unwrap().0;
        ui.load_history(Some(before));
        settle("older page", || {
            !ui.history_refresh.get() && ui.history_scroll.get().is_none()
        });
        let adjustment = ui.scroll.vadjustment();
        adjustment.set_value(adjustment.upper() * 0.32);
        let HistoryScroll::Message { id, offset } = ui.history_position() else {
            panic!("Missing older anchor")
        };
        let reading = ui.message_bubble(id).unwrap();
        let last = ui.message_bubble(240).unwrap();
        assert!(id < before);
        let (release, gate) = oneshot::channel();
        ui.history_response_gate.replace(Some(gate));
        let mut incoming = ui.messages.borrow()[&240].clone();
        incoming.id = 241;
        ui.demo_messages
            .borrow_mut()
            .get_mut(&1)
            .unwrap()
            .push(incoming.clone());
        publish(&state, 1, incoming, true);
        ui.refresh_received_history();
        assert!(ui.history_scroll.get().is_some());
        let start = adjustment.value();
        let clock = ui.history.frame_clock().unwrap();
        let positions = Rc::new(RefCell::new(Vec::new()));
        let handler = clock.connect_after_paint({
            let positions = positions.clone();
            let weak = Rc::downgrade(&ui);
            move |_| {
                if let Some(ui) = weak.upgrade() {
                    let y = ui
                        .message_bubble(id)
                        .and_then(|row| row.compute_bounds(&ui.scroll))
                        .map(|bounds| bounds.y());
                    positions.borrow_mut().push(y);
                }
            }
        });
        // The reader keeps scrolling while the pushed message is being laid out.
        adjustment.set_value(start + 430.0);
        settle("live paint", || ui.history_scroll.get().is_none());
        assert_eq!(ui.message_bubble(id).unwrap(), reading);
        assert_eq!(ui.message_bubble(240).unwrap(), last);
        assert!(
            (adjustment.value() - start - 430.0).abs() <= 1.0,
            "Live paint moved the viewport by {}",
            adjustment.value() - start - 430.0
        );
        let split = positions.borrow().len();
        assert!(split > 0);
        release.send(()).unwrap();
        settle("metadata response", || !ui.history_refresh.get());
        assert!(ui.history_scroll.get().is_some());
        adjustment.set_value(adjustment.value() - 210.0);
        settle("metadata paint", || ui.history_scroll.get().is_none());
        assert_eq!(ui.message_bubble(id).unwrap(), reading);
        assert_eq!(ui.message_bubble(240).unwrap(), last);
        clock.disconnect(handler);
        let positions = positions.borrow();
        assert!(positions.len() > split);
        let final_y = positions.last().unwrap().unwrap();
        assert!(
            positions.iter().all(|y| y
                .is_some_and(|y| (y - final_y).abs() <= 1.0 || (y - final_y + 210.0).abs() <= 1.0)),
            "unexpected jump: {positions:?}"
        );
        let y = ui
            .message_bubble(id)
            .unwrap()
            .compute_bounds(&ui.history)
            .unwrap()
            .y();
        assert!((f64::from(y) - adjustment.value() - offset + 220.0).abs() <= 1.0);
        assert!(ui.messages.borrow().contains_key(&241));
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn received_updates_keep_the_unread_window_and_visible_anchor() {
    gtk::test_synced(|| {
        let (window, ui) =
            super::history_tests::scene("io.github.skae798.tgrust.ReceivedUnread", 160);
        let state = source(&ui);
        assert!(ui.has_newer.get());
        let through = *ui.messages.borrow().last_key_value().unwrap().0;
        let HistoryScroll::Message { id, offset } = ui.history_position() else {
            panic!("Missing unread anchor")
        };
        let (release, gate) = oneshot::channel();
        ui.history_response_gate.replace(Some(gate));
        ui.load_history(None);
        let mut edited = ui.messages.borrow()[&id].clone();
        edited.text = "Вымышленная правка в непрочитанной истории".into();
        for message in ui.demo_messages.borrow_mut().get_mut(&1).unwrap() {
            if message.id == id {
                *message = edited.clone();
            }
        }
        publish(&state, 1, edited.clone(), false);
        let mut incoming = edited.clone();
        incoming.id = 241;
        ui.demo_messages
            .borrow_mut()
            .get_mut(&1)
            .unwrap()
            .push(incoming.clone());
        publish(&state, 1, incoming, true);
        ui.refresh_received_history();
        assert_eq!(ui.messages.borrow()[&id].text, edited.text);
        assert!(!ui.messages.borrow().contains_key(&241));
        assert_eq!(*ui.messages.borrow().last_key_value().unwrap().0, through);
        settle("unread repaint", || ui.history_scroll.get().is_none());
        let HistoryScroll::Message {
            id: after,
            offset: after_offset,
        } = ui.history_position()
        else {
            panic!("Missing preserved anchor")
        };
        assert_eq!(after, id);
        assert!((after_offset - offset).abs() < 1.0);
        assert!(ui.has_newer.get());
        assert!(ui.chat_view(1).unwrap().unread > 100);
        assert!(release.send(()).is_ok());
        settle("unread reconciliation", || !ui.history_refresh.get());
        assert!(!ui.messages.borrow().contains_key(&241));
        assert!(ui.has_newer.get());
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn received_models_paint_when_a_hidden_narrow_conversation_is_reopened() {
    gtk::test_synced(|| {
        let (window, ui) = super::history_tests::scene_with_count_at_width(
            "io.github.skae798.tgrust.ReceivedHidden",
            0,
            120,
            360,
        );
        let state = source(&ui);
        settle("collapsed layout", || ui.split.is_collapsed());
        assert!(window.width() <= 360);
        ui.split.set_show_content(false);
        let mut message = ui.messages.borrow()[&120].clone();
        message.id = 121;
        message.text = "Ответ в скрытом чате".into();
        ui.demo_messages
            .borrow_mut()
            .get_mut(&1)
            .unwrap()
            .push(message.clone());
        publish(&state, 1, message, true);
        ui.refresh_received_history();
        assert!(ui.received_render_pending.get());
        ui.show_chat(1, None);
        settle("reopened conversation", || {
            ui.message_bubble(121).is_some() && ui.history_scroll.get().is_none()
        });
        assert!(!ui.received_render_pending.get());
        assert!(ui.split.shows_content());
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn reopening_hidden_chat_follows_last_message_after_edits() {
    gtk::test_synced(|| {
        let (window, ui) = super::history_tests::scene_with_count_at_width(
            "io.github.skae798.tgrust.HiddenEdit",
            0,
            120,
            360,
        );
        let state = source(&ui);
        assert!(ui.history_at_bottom());
        ui.split.set_show_content(false);
        let mut edited = ui.messages.borrow()[&120].clone();
        edited.text = "Последнее сообщение после правки. ".repeat(12);
        publish(&state, 1, edited, false);
        ui.refresh_received_history();
        assert!(ui.received_render_pending.get());
        ui.show_chat(1, None);
        settle("edit visible", || {
            ui.scroll.is_mapped() && ui.history_scroll.get().is_none()
        });
        assert!(ui.history_at_bottom(), "lost bottom after edit");
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn missing_unread_target_does_not_inherit_previous_scroll() {
    gtk::test_synced(|| {
        let (window, ui) = super::history_tests::scene("io.github.skae798.tgrust.MissingUnread", 0);
        ui.show_chat(2, None);
        settle("other chat", || ui.history_scroll.get().is_none());
        ui.history_cache.borrow_mut().remove(1);
        // A dialog snapshot may still count a message deleted before the page arrives.
        {
            let mut chats = ui.chats.borrow_mut();
            let chat = chats.iter_mut().find(|c| c.id == 1).unwrap();
            chat.unread = 1;
            chat.read_inbox_max_id = 240;
            chat.last_message_id = 241;
        }
        ui.show_chat(1, None);
        settle("stale unread", || {
            ui.history_scroll.get().is_none() && !ui.history_refresh.get()
        });
        assert!(ui.history_at_bottom(), "unread message no longer exists");
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn hidden_chat_returns_to_first_incoming_after_multiple_updates() {
    check_hidden_batch(false);
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn hidden_chat_keeps_first_incoming_when_cached_via_another_chat() {
    check_hidden_batch(true);
}

fn check_hidden_batch(via_cache: bool) {
    gtk::test_synced(move || {
        let (window, ui) = super::history_tests::scene_with_count_at_width(
            "io.github.skae798.tgrust.HiddenBatch",
            0,
            120,
            360,
        );
        let state = source(&ui);
        ui.split.set_show_content(false);
        let mut message = ui.messages.borrow()[&120].clone();
        message.outgoing = false;
        for id in 121..=133 {
            message.id = id;
            message.text = format!("Новое сообщение {id}");
            ui.demo_messages
                .borrow_mut()
                .get_mut(&1)
                .unwrap()
                .push(message.clone());
            publish(&state, 1, message.clone(), true);
            ui.refresh_received_history();
        }
        if via_cache {
            ui.show_chat(2, None);
            settle("cache previous chat", || ui.history_scroll.get().is_none());
        }
        ui.show_chat(1, None);
        settle("new messages", || {
            ui.scroll.is_mapped() && ui.history_scroll.get().is_none()
        });
        let row = ui
            .message_bubble(121)
            .unwrap()
            .compute_bounds(&ui.history)
            .unwrap();
        let offset = f64::from(row.y()) - ui.scroll.vadjustment().value();
        assert!(
            (offset - 40.0).abs() <= 1.0,
            "first incoming offset {offset}"
        );
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn hidden_chat_keeps_reading_offset_after_incoming() {
    gtk::test_synced(|| {
        let (window, ui) = super::history_tests::scene_with_count_at_width(
            "io.github.skae798.tgrust.HiddenReading",
            0,
            120,
            360,
        );
        let state = source(&ui);
        let adjustment = ui.scroll.vadjustment();
        adjustment.set_value(adjustment.upper() * 0.55);
        let HistoryScroll::Message { id, offset } = ui.history_position() else {
            panic!("no visible row")
        };
        ui.split.set_show_content(false);
        let mut message = ui.messages.borrow()[&120].clone();
        message.id = 121;
        message.outgoing = false;
        publish(&state, 1, message, true);
        ui.refresh_received_history();
        ui.show_chat(1, None);
        settle("restored reader", || {
            ui.scroll.is_mapped() && ui.history_scroll.get().is_none()
        });
        let row = ui
            .message_bubble(id)
            .unwrap()
            .compute_bounds(&ui.history)
            .unwrap();
        assert!((f64::from(row.y()) - adjustment.value() - offset).abs() <= 1.0);
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn incoming_message_during_last_forward_page_appears_without_reopening() {
    gtk::test_synced(|| {
        let (window, ui) = super::history_tests::scene("io.github.skae798.tgrust.LastPagePush", 60);
        let state = source(&ui);
        assert!(ui.has_newer.get());
        let adjustment = ui.scroll.vadjustment();
        adjustment.set_value(adjustment.upper() - adjustment.page_size() - 300.);
        assert!(ui.history_refresh.get());
        let mut incoming = ui.demo_messages.borrow()[&1].last().unwrap().clone();
        incoming.id = 241;
        incoming.text = "Сообщение во время подгрузки".into();
        // The page in flight took a snapshot before the push. The subsequent
        // metadata request will see it, but must not gate the first paint.
        ui.demo_messages
            .borrow_mut()
            .get_mut(&1)
            .unwrap()
            .push(incoming.clone());
        let (release, gate) = oneshot::channel();
        ui.history_response_gate.replace(Some(gate));
        publish(&state, 1, incoming.clone(), true);
        ui.refresh_received_history();
        assert!(!ui.messages.borrow().contains_key(&241));
        settle("visible before metadata", || {
            ui.message_bubble(241).is_some()
        });
        assert!(release.send(()).is_ok());
        settle("last forward page", || {
            !ui.history_refresh.get() && ui.history_scroll.get().is_none()
        });
        assert!(!ui.has_newer.get());
        assert_eq!(ui.messages.borrow()[&241].text, incoming.text);
        assert!(ui.message_bubble(241).is_some());
        assert!(!ui.history_at_bottom());
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn dialog_ahead_and_delayed_push_update_open_history_once() {
    gtk::test_synced(|| {
        let (window, ui) = super::history_tests::scene("io.github.skae798.tgrust.DialogAhead", 0);
        let state = source(&ui);
        let target = Conversation::from(1);
        assert!(ui.at_live_tail(target));
        let mut message = ui.messages.borrow()[&240].clone();
        message.id = 241;
        message.text = "Новая строка из истории".into();
        ui.demo_messages
            .borrow_mut()
            .get_mut(&1)
            .unwrap()
            .push(message.clone());
        let mut chat = ui.chat_view(1).unwrap();
        chat.last_message_id = 241;
        ui.reconcile_dialog_tail(&chat);
        settle("dialog ahead", || {
            ui.message_bubble(241).is_some()
                && !ui.history_refresh.get()
                && ui.history_scroll.get().is_none()
        });
        let mut next = message.clone();
        next.id = 242;
        next.text = "Восстановлено до события".into();
        ui.demo_messages
            .borrow_mut()
            .get_mut(&1)
            .unwrap()
            .push(next.clone());
        let revision = ui.history_revision.get();
        assert!(
            state
                .lock()
                .unwrap()
                .append_tail(1, revision, vec![next.clone()])
        );
        ui.refresh_received_history();
        settle("recovered row", || {
            ui.message_bubble(242).is_some() && ui.history_scroll.get().is_none()
        });
        let unread = ui.chat_view(1).unwrap().unread;
        let count = ui.messages.borrow().len();
        publish(&state, 1, next, true);
        ui.refresh_received_history();
        assert_eq!(ui.messages.borrow().len(), count);
        assert_eq!(ui.chat_view(1).unwrap().unread, unread);
        ui.show_chat(2, None);
        assert!(!ui.at_live_tail(target));
        ui.reconcile_dialog_tail(&chat);
        assert!(!ui.messages.borrow().contains_key(&242));
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn narrow_sidebar_updates_without_entering_a_chat_or_waiting_for_full_refresh() {
    gtk::test_synced(|| {
        let (window, ui) = super::history_tests::scene_with_count_at_width(
            "io.github.skae798.tgrust.SidebarPreview",
            0,
            120,
            360,
        );
        let state = source(&ui);
        settle("collapsed layout", || ui.split.is_collapsed());
        ui.split.set_show_content(false);
        settle("sidebar only", || {
            ui.list.is_mapped() && !ui.scroll.is_mapped()
        });
        let mut other = ui.chat_view(5).unwrap();
        other.last_message_id += 1;
        other.last_activity = 1_999_999_999;
        other.preview = "Свежие новости".into();
        let events = ui.received_since(0, 0).unwrap();
        ui.merge_dialog_previews(&ui.dialog_heads(), vec![other], &events);
        assert_eq!(ui.list.row_at_index(0).unwrap().widget_name(), "5");
        assert_eq!(ui.selection.get(), Some(1));
        let before = ui.dialog_heads();
        let mut next = ui.chat_view(1).unwrap();
        next.last_message_id = 121;
        next.last_activity = 2_000_000_000;
        next.preview = "Ответ в списке чатов".into();
        next.preview_outgoing = false;
        next.unread = 1;
        ui.chat_refresh.set(true);
        let events = ui.received_since(0, 0).unwrap();
        ui.merge_dialog_previews(&before, vec![next.clone()], &events);
        let chat = ui.chat_view(1).unwrap();
        assert_eq!(chat.preview, next.preview);
        assert_eq!(chat.unread, 1);
        assert_eq!(chat.last_activity, next.last_activity);
        let row = (0..)
            .map_while(|i| ui.list.row_at_index(i))
            .find(|row| row.widget_name() == "1")
            .unwrap();
        assert_eq!(row.index(), 0);
        assert_eq!(ui.selection.get(), Some(1));
        assert!(row.has_css_class("has-unread"));
        assert!(!ui.split.shows_content());
        assert!(ui.chat_refresh.get());
        ui.chat_refresh.set(false);
        let mut message = ui.messages.borrow()[&120].clone();
        message.id = 121;
        message.text = next.preview;
        ui.demo_messages
            .borrow_mut()
            .get_mut(&1)
            .unwrap()
            .push(message.clone());
        publish(&state, 1, message, true);
        ui.refresh_received_history();
        assert_eq!(ui.chat_view(1).unwrap().unread, 1);
        assert!(!ui.split.shows_content());
        ui.show_chat(1, None);
        settle("opened latest", || {
            ui.message_bubble(121).is_some() && ui.history_scroll.get().is_none()
        });
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn open_history_queues_live_activity_before_server_refresh() {
    gtk::test_synced(|| {
        let (window, ui) =
            super::history_queue_tests::scene("io.github.skae798.tgrust.LiveActivity");
        let target = ui.conversation().unwrap();
        let state = source(&ui);
        let mut reply = ui.messages.borrow()[&95].clone();
        reply.unread_mention = true;
        reply.reply_to = Some(90);
        let (release, gate) = oneshot::channel();
        ui.history_response_gate.replace(Some(gate));
        publish(&state, 1, reply, false);
        for id in [90, 120] {
            state.lock().unwrap().invalidate(
                Some(1),
                true,
                ReceivedChange::Reactions {
                    chat: 1,
                    message: id,
                    reactions: vec![],
                    unread: true,
                    minimal: false,
                },
            );
        }
        ui.refresh_received_history();
        assert!(ui.activity.buttons.iter().all(|b| b.get_visible()));
        settle("live activity layout", || ui.history_scroll.get().is_none());
        ui.read_visible_activity(target);
        assert!(!ui.messages.borrow()[&120].unread_reaction);
        assert!(ui.messages.borrow()[&90].unread_reaction);
        assert!(ui.messages.borrow()[&95].unread_mention);
        ui.activity.buttons[1].emit_clicked();
        settle("reacted row", || ui.history_scroll.get().is_none());
        ui.read_visible_activity(target);
        assert!(!ui.activity.buttons[1].get_visible());
        if ui.activity.buttons[0].get_visible() {
            ui.activity.buttons[0].emit_clicked();
            settle("mentioned row", || ui.history_scroll.get().is_none());
            ui.read_visible_activity(target);
        }
        assert!(!ui.messages.borrow()[&95].unread_mention);
        let _ = release.send(());
        window.close();
    });
}
