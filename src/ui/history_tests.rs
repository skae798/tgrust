use super::*;

fn settle(label: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !ready() && Instant::now() < deadline {
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(ready(), "History did not settle: {label}");
}

pub(super) fn scene(id: &str, unread: i32) -> (adw::ApplicationWindow, Rc<Ui>) {
    scene_with_count(id, unread, 240)
}

fn scene_with_count(id: &str, unread: i32, count: i32) -> (adw::ApplicationWindow, Rc<Ui>) {
    scene_with_count_at_width(id, unread, count, 900)
}

pub(super) fn scene_with_count_at_width(
    id: &str,
    unread: i32,
    count: i32,
    width: i32,
) -> (adw::ApplicationWindow, Rc<Ui>) {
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

    let template = demo::history(1)
        .into_iter()
        .find(|message| {
            message.attachment.is_none() && message.poll.is_none() && message.sticker.is_none()
        })
        .unwrap();
    let messages = (1..=count)
        .map(|id| Message {
            id,
            text: format!(
                "Синтетическое сообщение {id}: {}",
                "строка текста ".repeat((id % 4 + 1) as usize)
            ),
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
    // build_window may already open the demo's default chat. Start a fresh
    // conversation after replacing the fixture, rather than exercising its cache.
    ui.selection.set(None);
    ui.loaded.set(false);
    ui.demo_messages.borrow_mut().insert(1, messages);
    {
        let mut chats = ui.chats.borrow_mut();
        let chat = chats.iter_mut().find(|chat| chat.id == 1).unwrap();
        chat.unread = unread;
        chat.read_inbox_max_id = count - unread;
        chat.unread_mark = false;
        chat.last_message_id = count;
    }
    ui.show_chat(1, None);
    settle("initial allocation", || {
        ui.scroll.is_mapped()
            && ui.history_scroll.get().is_none()
            && ui.scroll.vadjustment().page_size() > 0.0
    });
    (window, ui)
}

fn check_older_page_paints(count: i32, older_deleted: bool) {
    gtk::test_synced(move || {
        let id = format!(
            "io.github.skae798.tgrust.HistoryPaintAnchor{count}{}",
            u8::from(older_deleted)
        );
        let (window, ui) = scene_with_count(&id, 0, count);
        let adjustment = ui.scroll.vadjustment();
        adjustment.set_value((adjustment.page_size() * 1.5).clamp(360.0, 2400.0) + 200.0);
        let clock = ui.history.frame_clock().unwrap();
        let painted = Rc::new(Cell::new(0));
        let initial_handler = clock.connect_after_paint({
            let painted = painted.clone();
            move |_| painted.set(painted.get() + 1)
        });
        settle("the requested scroll has been painted", || {
            ui.history.queue_draw();
            painted.get() >= 5
        });
        clock.disconnect(initial_handler);
        let HistoryScroll::Message { id, .. } = ui.history_position() else {
            panic!("Missing visible anchor")
        };
        let y = ui
            .message_bubble(id)
            .unwrap()
            .compute_bounds(&ui.scroll)
            .unwrap()
            .y();
        let positions = Rc::new(RefCell::new(Vec::new()));
        let frame_clock = ui.history.frame_clock().unwrap();
        let handler = frame_clock.connect_after_paint({
            let positions = positions.clone();
            let weak = Rc::downgrade(&ui);
            move |_| {
                if let Some(ui) = weak.upgrade() {
                    positions.borrow_mut().push(
                        ui.message_bubble(id)
                            .and_then(|widget| widget.compute_bounds(&ui.scroll))
                            .map(|bounds| bounds.y()),
                    );
                }
            }
        });
        settle("unchanged viewport paints", || {
            ui.history.queue_draw();
            positions.borrow().len() >= 3
        });
        assert!(
            positions
                .borrow()
                .iter()
                .all(|position| { position.is_some_and(|position| (position - y).abs() <= 1.0) }),
            "The fixture moved before any history was inserted"
        );
        positions.borrow_mut().clear();
        let before = *ui.messages.borrow().first_key_value().unwrap().0;
        if older_deleted {
            ui.demo_messages
                .borrow_mut()
                .get_mut(&1)
                .unwrap()
                .retain(|message| message.id >= before);
        }
        ui.load_history(Some(before));
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            glib::MainContext::default().iteration(false);
            ui.history.queue_draw();
            std::thread::sleep(Duration::from_millis(5));
        }
        frame_clock.disconnect(handler);
        let positions = positions.borrow();
        assert!(!ui.history_refresh.get());
        if older_deleted {
            assert_eq!(*ui.messages.borrow().first_key_value().unwrap().0, before);
        } else {
            assert!(*ui.messages.borrow().first_key_value().unwrap().0 < before);
        }
        if count == 80 {
            assert!(!ui.has_older.get());
        }
        assert!(positions.len() >= 3);
        let worst = positions
            .iter()
            .map(|position| position.map_or(f32::INFINITY, |position| (position - y).abs()))
            .fold(0.0f32, f32::max);
        window.close();
        assert!(
            worst <= 1.0,
            "Visible history jumped by {worst:.1} px during prepend; first samples={:?}, painted frames={}, initial={y}",
            &positions[..positions.len().min(12)],
            positions.len()
        );
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn older_page_keeps_the_visible_message_fixed_on_every_painted_frame() {
    check_older_page_paints(240, false);
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn removing_the_older_loader_keeps_the_visible_message_fixed() {
    check_older_page_paints(80, false);
    check_older_page_paints(80, true);
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn older_history_starts_loading_before_the_viewport_reaches_the_top() {
    gtk::test_synced(|| {
        let (window, ui) = scene("io.github.skae798.tgrust.HistoryEarlyPage", 0);
        let adjustment = ui.scroll.vadjustment();
        let distance = adjustment.page_size().max(400.0);
        assert!(distance > 180.0);
        adjustment.set_value(distance);
        let started = ui.history_refresh.get();
        settle("early older page", || {
            !ui.history_refresh.get() && ui.history_scroll.get().is_none()
        });
        assert_eq!(ui.messages.borrow().len(), HISTORY_PAGE_SIZE * 2);
        window.close();
        assert!(
            started,
            "Older history waits until the last 180 px instead of loading a viewport in advance"
        );
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn opening_an_unread_chat_does_not_mark_the_entire_history_read() {
    gtk::test_synced(|| {
        let (window, ui) = scene("io.github.skae798.tgrust.UnreadHistoryOpening", 60);
        let unread = ui
            .chats
            .borrow()
            .iter()
            .find(|chat| chat.id == 1)
            .unwrap()
            .unread;
        let at_bottom = ui.history_at_bottom();
        window.close();
        assert!(
            unread > 0,
            "Opening a chat immediately marked all 60 unseen messages read"
        );
        assert!(!at_bottom, "Opening an unread chat jumped to its end");
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn prepending_history_keeps_existing_text_selection_and_widgets() {
    gtk::test_synced(|| {
        let (window, ui) = scene("io.github.skae798.tgrust.HistorySelection", 0);
        let id = *ui.messages.borrow().last_key_value().unwrap().0 - 3;
        let bubble = ui.message_bubble(id).unwrap();
        let label = named_child(&bubble, &format!("message-text-{id}"))
            .unwrap()
            .downcast::<gtk::Label>()
            .unwrap();
        label.select_region(0, 12);
        let previous = label.downgrade();
        drop(label);
        drop(bubble);
        let before = *ui.messages.borrow().first_key_value().unwrap().0;
        ui.load_history(Some(before));
        settle("older page", || {
            !ui.history_refresh.get() && ui.history_scroll.get().is_none()
        });
        let bubble = ui.message_bubble(id).unwrap();
        let current = named_child(&bubble, &format!("message-text-{id}"))
            .unwrap()
            .downcast::<gtk::Label>()
            .unwrap();
        let same = previous
            .upgrade()
            .is_some_and(|previous| previous == current);
        let selection = current.selection_bounds();
        window.close();
        assert!(
            same,
            "Prepending a page destroyed an unchanged message's text widget"
        );
        assert_eq!(
            selection,
            Some((0, 12)),
            "Prepending a page discarded the selected text"
        );
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn unread_view_opens_at_the_boundary_and_reads_only_visible_incoming_messages() {
    gtk::test_synced(|| {
        let (window, ui) = scene("io.github.skae798.tgrust.UnreadVisibleRange", 60);
        assert!(
            ui.has_newer.get(),
            "Large unread history must page forwards"
        );
        assert!(
            ui.messages.borrow().contains_key(&181),
            "First unread was skipped"
        );
        assert!(
            !ui.messages.borrow().contains_key(&240),
            "Opening eagerly fetched the end"
        );
        assert!(named_child(&ui.history, "unread-divider").is_some());
        let bounds = ui
            .message_bubble(181)
            .unwrap()
            .compute_bounds(&ui.history)
            .unwrap();
        let offset = f64::from(bounds.y()) - ui.scroll.vadjustment().value();
        assert!(
            (offset - 40.0).abs() <= 1.0,
            "First unread is at offset {offset}"
        );
        assert_eq!(
            ui.visible_history_max(false),
            None,
            "Inactive windows cannot read"
        );
        let through = ui
            .visible_history_max(true)
            .expect("Visible incoming messages");
        assert!(
            (181..212).contains(&through),
            "Unseen messages were read: {through}"
        );
        ui.cancel_visible_read();
        ui.acknowledge_visible_history(1.into(), through);
        let chat = ui.chat_view(1).unwrap();
        assert_eq!(chat.read_inbox_max_id, through);
        assert_eq!(chat.unread, 240 - through);
        ui.change_dialog_unread(1, true, 240);
        ui.acknowledge_visible_history(1.into(), 240);
        let chat = ui.chat_view(1).unwrap();
        assert!(
            chat.unread_mark,
            "Delayed auto-read overwrote a manual unread mark"
        );
        assert_eq!(chat.read_inbox_max_id, through);
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn returning_to_unread_history_restores_the_saved_viewport() {
    gtk::test_synced(|| {
        let (window, ui) = scene("io.github.skae798.tgrust.UnreadCachedViewport", 60);
        let HistoryScroll::Message { id, offset } = ui.history_position() else {
            panic!("Missing anchor")
        };
        let before = ui.chat_view(1).unwrap().unread;
        ui.show_chat(2, None);
        settle("other chat", || ui.history_scroll.get().is_none());
        ui.show_chat(1, None);
        settle("restored unread chat", || ui.history_scroll.get().is_none());
        assert!(ui.has_newer.get());
        let HistoryScroll::Message {
            id: restored,
            offset: restored_offset,
        } = ui.history_position()
        else {
            panic!("Missing restored anchor")
        };
        assert_eq!(restored, id);
        assert!((restored_offset - offset).abs() <= 1.0);
        assert_eq!(ui.chat_view(1).unwrap().unread, before);
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn unread_history_pages_forward_without_jumping_or_reading_ahead() {
    gtk::test_synced(|| {
        let (window, ui) = scene("io.github.skae798.tgrust.UnreadForwardPage", 160);
        let loaded_through = *ui.messages.borrow().last_key_value().unwrap().0;
        let adjustment = ui.scroll.vadjustment();
        adjustment.set_value(adjustment.upper() - adjustment.page_size() - 400.0);
        assert!(ui.history_refresh.get(), "Forward prefetch did not start");
        let position = ui.history_position();
        ui.load_newer_near_bottom(); // Must not enqueue a duplicate page.
        settle("next unread page", || {
            !ui.history_refresh.get() && ui.history_scroll.get().is_none()
        });
        assert_eq!(
            *ui.messages.borrow().last_key_value().unwrap().0,
            loaded_through + HISTORY_PAGE_SIZE as i32
        );
        assert!(ui.has_newer.get());
        let HistoryScroll::Message { id, offset } = position else {
            panic!("Missing anchor")
        };
        let HistoryScroll::Message {
            id: next_id,
            offset: next_offset,
        } = ui.history_position()
        else {
            panic!("Missing next anchor")
        };
        assert_eq!(next_id, id);
        assert!((next_offset - offset).abs() <= 1.0);
        assert!(ui.chat_view(1).unwrap().unread > 100);
        ui.jump_to_latest();
        settle("explicit jump to latest", || {
            !ui.history_refresh.get() && ui.history_scroll.get().is_none()
        });
        assert!(!ui.has_newer.get());
        assert!(ui.history_at_bottom());
        assert!(ui.messages.borrow().contains_key(&240));
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn unread_forum_topic_keeps_other_topics_unread() {
    gtk::test_synced(|| {
        let (window, ui) = scene("io.github.skae798.tgrust.UnreadTopicBoundary", 0);
        for message in ui.demo_messages.borrow_mut().get_mut(&1).unwrap() {
            message.topic = Some(if message.id % 2 == 1 { 100 } else { 200 });
        }
        {
            let mut chats = ui.chats.borrow_mut();
            let chat = chats.iter_mut().find(|chat| chat.id == 1).unwrap();
            chat.forum = true;
            chat.unread = 160;
        }
        let topic = ForumTopic {
            id: 100,
            title: "Синтетическая тема".into(),
            unread: 80,
            read_inbox_max_id: 81,
            closed: false,
            hidden: false,
            pinned: false,
            mine: false,
        };
        ui.show_conversation(ui.chat_view(1).unwrap(), Some(topic), None);
        settle("unread topic allocation", || {
            ui.history_scroll.get().is_none()
        });
        assert!(ui.has_newer.get());
        assert!(ui.messages.borrow().contains_key(&83));
        assert!(
            ui.messages
                .borrow()
                .values()
                .all(|message| message.topic == Some(100))
        );
        let through = ui.visible_history_max(true).unwrap();
        assert!((83..145).contains(&through));
        ui.cancel_visible_read();
        ui.acknowledge_visible_history(
            Conversation {
                chat: 1,
                topic: Some(100),
            },
            through,
        );
        let remaining = ui.selected_topic.borrow().as_ref().unwrap().unread;
        assert!(remaining > 0 && remaining < 80);
        assert_eq!(ui.chat_view(1).unwrap().unread, 80 + remaining);
        assert!(!ui.demo_read_topics.borrow().contains(&Conversation {
            chat: 1,
            topic: Some(200)
        }));
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn refreshing_an_unread_window_keeps_its_range_and_reconciles_edits_and_deletions() {
    gtk::test_synced(|| {
        let (window, ui) = scene("io.github.skae798.tgrust.UnreadWindowRefresh", 160);
        let position = ui.history_position();
        {
            let mut history = ui.demo_messages.borrow_mut();
            let history = history.get_mut(&1).unwrap();
            history
                .iter_mut()
                .find(|message| message.id == 83)
                .unwrap()
                .text = "Синтетическая правка".into();
            history.retain(|message| message.id != 84);
        }
        ui.load_history(None);
        settle("unread window refresh", || {
            !ui.history_refresh.get() && ui.history_scroll.get().is_none()
        });
        assert!(
            ui.messages.borrow().contains_key(&81),
            "Refreshing unread history skipped its read boundary"
        );
        assert_eq!(ui.messages.borrow()[&83].text, "Синтетическая правка");
        assert!(
            !ui.messages.borrow().contains_key(&84),
            "Deleted message remained in the refreshed window"
        );
        assert!(
            !ui.messages.borrow().contains_key(&240),
            "Refresh eagerly fetched the far end"
        );
        assert!(ui.has_newer.get());
        let HistoryScroll::Message { id, offset } = position else {
            panic!("Missing original anchor")
        };
        let HistoryScroll::Message {
            id: next_id,
            offset: next_offset,
        } = ui.history_position()
        else {
            panic!("Missing refreshed anchor")
        };
        assert_eq!(next_id, id);
        assert!((next_offset - offset).abs() <= 1.0);
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn stale_unread_cache_refreshes_its_window_without_jumping_to_latest() {
    gtk::test_synced(|| {
        let (window, ui) = scene("io.github.skae798.tgrust.UnreadStaleCache", 160);
        ui.history_refreshed
            .set(Some(Instant::now() - Duration::from_mins(16)));
        ui.show_chat(2, None);
        settle("other cached chat", || ui.history_scroll.get().is_none());
        ui.demo_messages
            .borrow_mut()
            .get_mut(&1)
            .unwrap()
            .iter_mut()
            .find(|message| message.id == 83)
            .unwrap()
            .text = "Синтетическая правка в кеше".into();
        ui.show_chat(1, None);
        settle("stale unread cache", || {
            !ui.history_refresh.get() && ui.history_scroll.get().is_none()
        });
        assert_eq!(
            ui.messages.borrow()[&83].text,
            "Синтетическая правка в кеше"
        );
        assert!(ui.messages.borrow().contains_key(&81));
        assert!(!ui.messages.borrow().contains_key(&240));
        assert!(ui.has_newer.get());
        assert!(!ui.history_at_bottom());
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn sending_from_an_unread_window_loads_a_contiguous_latest_page() {
    gtk::test_synced(|| {
        let (window, ui) = scene("io.github.skae798.tgrust.UnreadSendLatest", 160);
        let sent = Message {
            id: 241,
            text: "Синтетическая отправка".into(),
            outgoing: true,
            self_authored: true,
            ..ui.messages.borrow()[&81].clone()
        };
        ui.add_demo_messages(1.into(), vec![sent]);
        settle("send from unread history", || {
            !ui.history_refresh.get() && ui.history_scroll.get().is_none()
        });
        assert!(
            !ui.has_newer.get(),
            "Sending left a gap before the new message"
        );
        assert!(ui.history_at_bottom());
        let ids: Vec<_> = ui.messages.borrow().keys().copied().collect();
        assert_eq!(ids, (202..=241).collect::<Vec<_>>());
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn latest_navigation_during_prefetch_is_not_replaced_by_an_unread_window_refresh() {
    gtk::test_synced(|| {
        let (window, ui) = scene("io.github.skae798.tgrust.UnreadQueuedLatest", 160);
        let adjustment = ui.scroll.vadjustment();
        adjustment.set_value(adjustment.upper() - adjustment.page_size() - 400.0);
        assert!(ui.history_refresh.get());
        ui.jump_to_latest();
        settle("latest after in-flight prefetch", || {
            !ui.history_refresh.get() && ui.history_scroll.get().is_none()
        });
        assert!(!ui.has_newer.get());
        assert!(ui.messages.borrow().contains_key(&240));
        assert!(ui.history_at_bottom());
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn reopening_a_manually_marked_outgoing_only_chat_clears_only_the_marker() {
    gtk::test_synced(|| {
        let (window, ui) = scene("io.github.skae798.tgrust.UnreadOutgoingMarker", 0);
        for message in ui.demo_messages.borrow_mut().get_mut(&1).unwrap() {
            message.outgoing = true;
            message.self_authored = true;
        }
        ui.selection.set(None);
        ui.loaded.set(false);
        ui.change_dialog_unread(1, true, 240);
        ui.show_chat(1, None);
        settle("marked outgoing-only chat", || {
            ui.history_scroll.get().is_none()
        });
        assert!(ui.chat_view(1).unwrap().unread_mark);
        assert_eq!(ui.visible_history_max(false), None);
        let through = ui.visible_history_max(true).expect("A visible outgoing-only chat must clear a manual marker without reading new incoming messages");
        assert_eq!(
            through, 240,
            "Use the known read cursor, not a new receipt through outgoing messages"
        );
        ui.cancel_visible_read();
        ui.acknowledge_visible_history(1.into(), through);
        assert!(!ui.chat_view(1).unwrap().unread_mark);
        assert_eq!(ui.chat_view(1).unwrap().unread, 0);
        assert_eq!(ui.chat_view(1).unwrap().read_inbox_max_id, 240);
        window.close();
    });
}

fn check_delayed_thumbnail_anchor(
    width: i32,
    dimensions: Option<(i32, i32)>,
    texture_size: (i32, i32),
    video: bool,
    with_older_page: bool,
) {
    gtk::test_synced(move || {
        let scene_id = format!(
            "io.github.skae798.tgrust.DelayedThumbnailW{width}V{}D{}T{}x{}P{}",
            u8::from(video),
            u8::from(dimensions.is_some()),
            texture_size.0,
            texture_size.1,
            u8::from(with_older_page)
        );
        let (window, ui) =
            scene_with_count_at_width(&scene_id, 0, if with_older_page { 240 } else { 32 }, width);
        let photo = *ui.messages.borrow().first_key_value().unwrap().0 + 2;
        ui.image_response_gate.replace(Some(HashMap::new()));
        let media = AttachmentThumbnail::Photo(i64::from(photo));
        let image = ChatImage::attachment(1, photo, media);
        let mut histories = ui.demo_messages.borrow_mut();
        let message = histories
            .get_mut(&1)
            .unwrap()
            .iter_mut()
            .find(|message| message.id == photo)
            .unwrap();
        message.attachment = Some("synthetic-portrait.png".into());
        message.photo_preview = !video;
        message.playback = video.then_some(PlayableMedia::Video {
            width: texture_size.0,
            height: texture_size.1,
            duration: Some(8),
            size: 12345,
        });
        message.media_dimensions = dimensions;
        message.thumbnail = Some(media);
        drop(histories);
        ui.load_history(None);
        settle("held thumbnail and refreshed history", || {
            !ui.history_refresh.get()
                && ui.history_scroll.get().is_none()
                && ui
                    .image_response_gate
                    .borrow()
                    .as_ref()
                    .is_some_and(|gate| gate.contains_key(&image))
        });
        let older_page = with_older_page.then(|| {
            let before = *ui.messages.borrow().first_key_value().unwrap().0;
            let (release, gate) = oneshot::channel();
            ui.history_response_gate.replace(Some(gate));
            (before, release)
        });
        ui.scroll.vadjustment().set_value(900.0);
        let clock = ui.history.frame_clock().unwrap();
        let painted = Rc::new(Cell::new(0));
        let initial = clock.connect_after_paint({
            let painted = painted.clone();
            move |_| painted.set(painted.get() + 1)
        });
        settle("reading below the held image", || {
            ui.history.queue_draw();
            painted.get() >= 5 && ui.history_scroll.get().is_none()
        });
        clock.disconnect(initial);
        if let Some((before, _)) = older_page.as_ref()
            && !ui.history_refresh.get()
        {
            ui.load_history(Some(*before));
        }
        let HistoryScroll::Message { id, .. } = ui.history_position() else {
            panic!("Missing visible anchor")
        };
        assert!(id > photo, "The image must be above the visible message");
        let y = ui
            .message_bubble(id)
            .unwrap()
            .compute_bounds(&ui.scroll)
            .unwrap()
            .y();
        let photo_height = ui.message_bubble(photo).unwrap().height();
        let actual_width = window.width();
        let fits_window = width > 680 || actual_width <= width;
        let fits_viewport = ui.message_bubble(photo).unwrap().width() <= ui.scroll.width();
        let positions = Rc::new(RefCell::new(Vec::new()));
        let handler = clock.connect_after_paint({
            let positions = positions.clone();
            let weak = Rc::downgrade(&ui);
            move |_| {
                if let Some(ui) = weak.upgrade() {
                    positions.borrow_mut().push(
                        ui.message_bubble(id)
                            .and_then(|widget| widget.compute_bounds(&ui.scroll))
                            .map(|bounds| bounds.y()),
                    );
                }
            }
        });
        let bytes =
            glib::Bytes::from_owned(vec![128u8; (texture_size.0 * texture_size.1 * 3) as usize]);
        let texture = gtk::gdk::MemoryTexture::new(
            texture_size.0,
            texture_size.1,
            gtk::gdk::MemoryFormat::R8g8b8,
            &bytes,
            (texture_size.0 * 3) as usize,
        );
        let mut gate = ui.image_response_gate.take().unwrap();
        let texture = scaled_thumbnail(texture.upcast_ref()).unwrap();
        for show in gate.remove(&image).unwrap() {
            show(&texture);
        }
        let older_before = older_page.as_ref().map(|(before, _)| *before);
        if let Some((_, release)) = older_page {
            assert!(release.send(()).is_ok(), "Older-page wait was not active");
        }
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            glib::MainContext::default().iteration(false);
            ui.history.queue_draw();
            std::thread::sleep(Duration::from_millis(5));
        }
        clock.disconnect(handler);
        let positions = positions.borrow();
        let worst = positions
            .iter()
            .map(|position| position.map_or(f32::INFINITY, |position| (position - y).abs()))
            .fold(0.0f32, f32::max);
        assert!(positions.len() >= 3, "No painted frames sampled");
        let final_photo_height = ui.message_bubble(photo).unwrap().height();
        let older_loaded = older_before.is_none_or(|before| {
            !ui.history_refresh.get()
                && ui
                    .messages
                    .borrow()
                    .first_key_value()
                    .is_some_and(|(&first, _)| first < before)
        });
        if let Ok(directory) = std::env::var("TGRUST_UI_SCREENSHOT_DIR") {
            let photo_top = ui
                .message_bubble(photo)
                .unwrap()
                .compute_bounds(&ui.history)
                .unwrap()
                .y();
            ui.scroll
                .vadjustment()
                .set_value((f64::from(photo_top) - 24.0).max(0.0));
            let source = window.clone().upcast::<gtk::Widget>();
            let paintable = gtk::WidgetPaintable::new(Some(&source));
            let mut node = None;
            settle("thumbnail screenshot layout", || {
                ui.history.queue_draw();
                let snapshot = gtk::Snapshot::new();
                paintable.snapshot(
                    &snapshot,
                    f64::from(source.width()),
                    f64::from(source.height()),
                );
                node = snapshot.to_node();
                node.is_some()
            });
            window
                .renderer()
                .unwrap()
                .render_texture(node.unwrap(), None)
                .save_to_png(std::path::Path::new(&directory).join(format!(
                    "thumbnail-w{width}-v{}-d{}.png",
                    u8::from(video),
                    u8::from(dimensions.is_some())
                )))
                .unwrap();
        }
        window.close();
        assert!(
            fits_window,
            "Narrow fixture did not resize: requested={width}, actual={actual_width}"
        );
        assert!(fits_viewport, "Attachment overflows the viewport");
        assert!(
            older_loaded,
            "The held older page did not finish alongside thumbnail delivery"
        );
        assert_eq!(
            final_photo_height, photo_height,
            "The media row changed height after its thumbnail arrived"
        );
        eprintln!(
            "Late thumbnail requested_width={width}, actual_width={actual_width}, metadata={dimensions:?}, video={video}, older_page={with_older_page}: {} painted frames, worst displacement {worst:.1} px",
            positions.len()
        );
        assert!(
            worst <= 1.0,
            "Delayed thumbnail moved the visible anchor by {worst:.1} px; samples={positions:?}"
        );
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn delayed_thumbnail_above_the_viewport_keeps_the_anchor_on_every_painted_frame() {
    check_delayed_thumbnail_anchor(900, Some((260, 520)), (260, 520), false, false);
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn delayed_landscape_thumbnail_in_a_narrow_window_keeps_the_anchor() {
    check_delayed_thumbnail_anchor(360, Some((520, 260)), (520, 260), false, false);
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn delayed_video_thumbnail_in_a_narrow_window_keeps_the_anchor() {
    check_delayed_thumbnail_anchor(360, Some((260, 520)), (260, 520), true, false);
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn delayed_thumbnail_without_dimensions_keeps_the_fallback_frame_stable() {
    check_delayed_thumbnail_anchor(360, None, (260, 520), false, false);
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn delayed_thumbnail_while_an_older_page_is_held_keeps_every_painted_frame_stable() {
    check_delayed_thumbnail_anchor(900, Some((260, 520)), (260, 520), false, true);
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn latest_return_sees_new_message_and_receipts_update_in_place() {
    gtk::test_synced(|| {
        let (window, ui) = scene("io.github.skae798.tgrust.LatestReturn", 0);
        assert!(ui.history_at_bottom());
        ui.show_chat(2, None);
        settle("other chat", || ui.history_scroll.get().is_none());
        {
            let mut history = ui.demo_messages.borrow_mut();
            let messages = history.get_mut(&1).unwrap();
            let next = Message {
                id: 241,
                ..messages.last().unwrap().clone()
            };
            let last = messages.last_mut().unwrap();
            last.outgoing = true;
            last.self_authored = true;
            messages.push(next);
            let mut chats = ui.chats.borrow_mut();
            let chat = chats.iter_mut().find(|c| c.id == 1).unwrap();
            chat.unread = 1;
            chat.read_inbox_max_id = 240;
            chat.last_message_id = 241;
        }
        ui.show_chat(1, None);
        settle("new message", || {
            ui.history_scroll.get().is_none() && ui.message_bubble(241).is_some()
        });
        assert!(ui.history_at_bottom());
        let mark = ui
            .message_bubble(240)
            .unwrap()
            .last_child()
            .unwrap()
            .last_child()
            .unwrap()
            .downcast::<gtk::Label>()
            .unwrap();
        assert_eq!(mark.text(), "✓");
        ui.update_receipts(240);
        assert_eq!(mark.text(), "✓✓");
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn read_elsewhere_discards_stale_partial_history() {
    gtk::test_synced(|| {
        let (window, ui) = scene("io.github.skae798.tgrust.ReadElsewhere", 160);
        assert!(ui.has_newer.get());
        ui.show_chat(2, None);
        settle("other chat", || ui.history_scroll.get().is_none());
        {
            let mut chats = ui.chats.borrow_mut();
            let chat = chats.iter_mut().find(|c| c.id == 1).unwrap();
            chat.unread = 0;
            chat.read_inbox_max_id = 240;
        }
        ui.show_chat(1, None);
        settle("latest", || {
            ui.history_scroll.get().is_none() && ui.message_bubble(240).is_some()
        });
        assert!(ui.history_at_bottom());
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn reply_navigation_supersedes_pending_restore_and_chat_switch() {
    gtk::test_synced(|| {
        let (window, ui) =
            scene_with_count_at_width("io.github.skae798.tgrust.ReplyRestore", 0, 240, 360);
        let adjustment = ui.scroll.vadjustment();
        let target = 220;
        let check = || {
            settle("reply navigation", || ui.history_scroll.get().is_none());
            let bounds = ui
                .message_bubble(target)
                .unwrap()
                .compute_bounds(&ui.history)
                .unwrap();
            let y = f64::from(bounds.y()) - adjustment.value();
            assert!(
                (y - (adjustment.page_size() - f64::from(bounds.height())) / 2.0).abs() <= 1.0,
                "reply at {y}"
            );
        };
        ui.render_history(true);
        ui.open_reply(1, 230);
        ui.open_reply(1, target);
        check();
        ui.show_chat(2, None);
        ui.show_chat(1, None);
        ui.open_reply(1, target);
        check();
        ui.show_chat(2, None);
        settle("other chat", || ui.history_scroll.get().is_none());
        ui.show_chat(1, None);
        check();
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn deep_history_reopens_at_the_same_pixel_and_can_page_both_ways() {
    gtk::test_synced(|| {
        let (window, ui) = scene_with_count("io.github.skae798.tgrust.DeepCache", 0, 800);
        let messages = ui.demo_messages.borrow()[&1].clone();
        ui.messages
            .borrow_mut()
            .extend(messages.into_iter().map(|m| (m.id, m)));
        ui.has_older.set(false);
        ui.render_history(true);
        ui.open_reply(1, 220);
        settle("deep anchor", || ui.history_scroll.get().is_none());
        let HistoryScroll::Message { id, offset } = ui.history_position() else {
            panic!()
        };
        ui.show_chat(2, None);
        settle("chat switch", || ui.history_scroll.get().is_none());
        ui.show_chat(1, None);
        settle("deep cache", || ui.history_scroll.get().is_none());
        assert!(ui.has_older.get() && ui.has_newer.get());
        let HistoryScroll::Message {
            id: restored,
            offset: y,
        } = ui.history_position()
        else {
            panic!()
        };
        assert_eq!(id, restored);
        assert!((offset - y).abs() <= 1.0);
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn unread_cursor_advanced_inside_cached_page() {
    gtk::test_synced(|| {
        let (window, ui) = scene("io.github.skae798.tgrust.CursorInside", 160);
        assert!(ui.messages.borrow().contains_key(&110));
        ui.show_chat(2, None);
        settle("away", || ui.history_scroll.get().is_none());
        {
            let mut chats = ui.chats.borrow_mut();
            let chat = chats.iter_mut().find(|c| c.id == 1).unwrap();
            chat.read_inbox_max_id = 110;
            chat.unread = 130;
        }
        ui.show_chat(1, None);
        settle("new boundary", || ui.history_scroll.get().is_none());
        assert_eq!(ui.unread_boundary.get(), Some(110));
        let bounds = ui
            .message_bubble(111)
            .unwrap()
            .compute_bounds(&ui.scroll)
            .unwrap();
        assert!(bounds.y() >= 0. && bounds.y() < 100.);
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn activity_jumps_only_read_visible_rows() {
    gtk::test_synced(|| {
        let (window, ui) =
            scene_with_count_at_width("io.github.skae798.tgrust.ActivityJump", 0, 240, 360);
        let target = ui.conversation().unwrap();
        ui.activity.show(true, (1..=50).collect());
        ui.messages
            .borrow_mut()
            .get_mut(&240)
            .unwrap()
            .unread_reaction = true;
        ui.read_visible_activity(target);
        assert!(!ui.messages.borrow()[&240].unread_reaction);
        assert!(ui.activity.buttons[1].is_visible());
        ui.activity.show(true, vec![210, 240]);
        ui.activity.show(false, vec![220]);
        ui.read_visible_activity(target);
        assert!(ui.activity.buttons.iter().all(|b| b.is_visible()));
        ui.input.buffer().set_text("Мой черновик");
        settle("transition", || !ui.root.is_transition_running());
        super::appearance_tests::paint(&window);
        super::menu_tests::snapshot(&window, "activity-jump");
        ui.activity.buttons[1].emit_clicked();
        settle("reaction", || ui.history_scroll.get().is_none());
        ui.read_visible_activity(target);
        assert!(!ui.activity.buttons[1].is_visible());
        assert!(ui.activity.buttons[0].is_visible());
        ui.activity.buttons[0].emit_clicked();
        settle("mention", || ui.history_scroll.get().is_none());
        ui.read_visible_activity(target);
        assert!(!ui.activity.buttons[0].is_visible());
        assert_eq!(editor_text(&ui.input.buffer()).text, "Мой черновик");
        ui.activity.show(false, vec![10]);
        ui.activity.buttons[0].emit_clicked();
        settle("uncached", || {
            ui.history_scroll.get().is_none() && ui.message_bubble(10).is_some()
        });
        assert_eq!(ui.search_anchor.get(), Some(10));
        ui.show_chat(2, None);
        assert!(!ui.activity.buttons[0].is_visible());
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn cached_latest_tracks_late_layout_but_respects_manual_scroll() {
    gtk::test_synced(|| {
        let (window, ui) = scene("io.github.skae798.tgrust.LateLayout", 0);
        ui.show_chat(2, None);
        settle("away", || ui.history_scroll.get().is_none());
        ui.show_chat(1, None);
        settle("back", || ui.history_scroll.get().is_none());
        assert!(ui.history_at_bottom());
        let adjustment = ui.scroll.vadjustment();
        let old = adjustment.upper();
        let row = ui.message_bubble(239).unwrap();
        row.set_height_request(row.height() + 180);
        settle("delayed content", || adjustment.upper() > old + 100.);
        assert!(ui.history_at_bottom(), "lost tail after late allocation");
        adjustment.set_value(adjustment.value() - 450.);
        let old = adjustment.upper();
        row.set_height_request(row.height() + 120);
        settle("second allocation", || adjustment.upper() > old + 50.);
        assert!(!ui.history_at_bottom(), "returned to tail while reading");
        window.close();
    });
}
