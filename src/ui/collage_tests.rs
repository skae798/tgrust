use super::*;

#[track_caller]
fn settle(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() && Instant::now() < deadline {
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(ready(), "Collage scene did not settle");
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

#[test]
#[ignore = "requires an isolated graphical display"]
fn album_tiles_fill_a_cohesive_rectangle() {
    for narrow in [false, true] {
        gtk::test_synced(move || {
            let app = crate::application(true);
            app.set_application_id(Some(&format!(
                "io.github.skae798.tgrust.CollageGeometryN{}",
                u8::from(narrow)
            )));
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
            window.set_default_size(if narrow { 360 } else { 900 }, 700);
            ui.show_chat(3, None);
            let template = demo::history(3).remove(0);
            let root = window.clone().upcast::<gtk::Widget>();
            settle(|| ui.history.is_mapped() && window.width() > 0);
            assert!(
                !narrow || window.width() <= 360,
                "Narrow scene width={}, maximized={}, minimum={:?}",
                window.width(),
                window.is_maximized(),
                window.measure(gtk::Orientation::Horizontal, -1)
            );
            for count in 2..=10 {
                ui.messages.replace(
                    (1..=count)
                        .map(|id| {
                            (
                                id,
                                Message {
                                    id,
                                    album: Some(123),
                                    text: if id <= 2 {
                                        format!("Подпись {id}")
                                    } else {
                                        String::new()
                                    },
                                    photo_preview: id != 2,
                                    media_dimensions: Some(if id % 3 == 0 || (narrow && id == 1) {
                                        (1600, 900)
                                    } else {
                                        (600, 1000)
                                    }),
                                    playback: (id == 2).then_some(PlayableMedia::Video {
                                        width: 600,
                                        height: 1000,
                                        duration: Some(8),
                                        size: 12345,
                                    }),
                                    thumbnail: None,
                                    attachment: Some(format!("synthetic-{id}.png")),
                                    ..template.clone()
                                },
                            )
                        })
                        .collect(),
                );
                ui.render_history(true);
                settle(|| {
                    named(&root, &format!("attachment-{count}"))
                        .is_some_and(|tile| tile.width() > 0)
                });
                let tiles: Vec<_> = (1..=count)
                    .map(|id| named(&root, &format!("attachment-{id}")).unwrap())
                    .collect();
                let bounds: Vec<_> = tiles
                    .iter()
                    .map(|tile| tile.compute_bounds(&ui.history).unwrap())
                    .collect();
                let left = bounds.iter().map(|b| b.x()).fold(f32::INFINITY, f32::min);
                let top = bounds.iter().map(|b| b.y()).fold(f32::INFINITY, f32::min);
                let right = bounds.iter().map(|b| b.x() + b.width()).fold(0.0, f32::max);
                let bottom = bounds
                    .iter()
                    .map(|b| b.y() + b.height())
                    .fold(0.0, f32::max);
                let filled: f32 = bounds.iter().map(|b| b.width() * b.height()).sum();
                let coverage = filled / ((right - left) * (bottom - top));
                assert!(
                    coverage >= 0.95,
                    "Album leaves unused cells: count={count}, narrow={narrow}, coverage={coverage}, bounds={bounds:?}"
                );
                assert!(
                    right <= ui.history.width() as f32,
                    "Album overflows the conversation"
                );
                assert!(
                    named(&root, "message-text-1").is_some()
                        && named(&root, "message-text-2").is_some(),
                    "Multiple captions were discarded"
                );
                for (index, tile) in tiles.iter().enumerate() {
                    let point = tile.compute_bounds(&ui.history).unwrap();
                    let hit = ui.history.pick(
                        f64::from(point.x() + point.width() / 2.0),
                        f64::from(point.y() + point.height() / 2.0),
                        gtk::PickFlags::DEFAULT,
                    );
                    assert_eq!(bubble_item_id(hit), Some(index as i32 + 1));
                }
                let collage = named(&root, "media-collage").unwrap();
                let initial = (collage.width(), collage.height());
                // Deliver an intrinsic image size very different from the
                // placeholder, just as the asynchronous image callback does.
                for tile in &tiles {
                    let mut stack = None;
                    let mut picture = None;
                    fn visit(
                        widget: &gtk::Widget,
                        stack: &mut Option<gtk::Stack>,
                        picture: &mut Option<gtk::Picture>,
                    ) {
                        if let Some(value) = widget.downcast_ref::<gtk::Stack>() {
                            *stack = Some(value.clone());
                        }
                        if let Some(value) = widget.downcast_ref::<gtk::Picture>() {
                            *picture = Some(value.clone());
                        }
                        let mut child = widget.first_child();
                        while let Some(widget) = child {
                            visit(&widget, stack, picture);
                            child = widget.next_sibling();
                        }
                    }
                    visit(tile, &mut stack, &mut picture);
                    let picture = picture.unwrap();
                    picture.set_paintable(Some(&demo_texture()));
                    stack.unwrap().set_visible_child(&picture);
                }
                let frames = Rc::new(Cell::new(0));
                let clock = collage.frame_clock().unwrap();
                let handler = clock.connect_after_paint({
                    let frames = frames.clone();
                    move |_| frames.set(frames.get() + 1)
                });
                settle(|| {
                    collage.queue_draw();
                    frames.get() >= 3
                });
                clock.disconnect(handler);
                assert_eq!(
                    (collage.width(), collage.height()),
                    initial,
                    "Late images changed album geometry"
                );
                if count == 3 {
                    super::menu_tests::snapshot(
                        &window,
                        if narrow {
                            "collage-narrow"
                        } else {
                            "collage-wide"
                        },
                    );
                    assert!(tiles[0].grab_focus());
                    assert!(collage.child_focus(gtk::DirectionType::TabForward));
                    assert_eq!(
                        bubble_item_id(gtk::prelude::RootExt::focus(&window)),
                        Some(2),
                        "Tab did not reach the next collage item"
                    );
                    assert!(collage.child_focus(gtk::DirectionType::TabBackward));
                    assert_eq!(
                        bubble_item_id(gtk::prelude::RootExt::focus(&window)),
                        Some(1)
                    );
                    assert!(
                        !collage.child_focus(gtk::DirectionType::TabBackward),
                        "Tab backwards must leave the collage at its first item"
                    );
                    let tile = tiles
                        .last()
                        .unwrap()
                        .clone()
                        .downcast::<gtk::Button>()
                        .unwrap();
                    assert!(tile.grab_focus());
                    let bubble = ui
                        .message_bubble(1)
                        .unwrap()
                        .downcast::<gtk::Box>()
                        .unwrap();
                    let keys = bubble
                        .observe_controllers()
                        .iter::<glib::Object>()
                        .filter_map(|object| {
                            object.ok()?.downcast::<gtk::EventControllerKey>().ok()
                        })
                        .next()
                        .unwrap();
                    assert!(keys.emit_by_name::<bool>(
                        "key-pressed",
                        &[
                            &gtk::gdk::Key::F10,
                            &0u32,
                            &gtk::gdk::ModifierType::SHIFT_MASK
                        ]
                    ));
                    assert_eq!(
                        ui.menu_message.get(),
                        Some(3),
                        "Keyboard menu targets the first album item"
                    );
                    ui.message_menu.popdown();
                    tile.emit_clicked();
                    settle(|| {
                        ui.media_viewer
                            .upgrade()
                            .is_some_and(|viewer| viewer.is_mapped())
                    });
                    ui.media_viewer.upgrade().unwrap().close();
                }
            }
            let complete = ui.messages.borrow().clone();
            ui.messages.borrow_mut().retain(|id, _| *id >= 3);
            ui.render_history(true);
            settle(|| ui.history_scroll.get().is_none());
            let old = named(&root, "media-collage").unwrap();
            ui.messages.replace(complete);
            let adjustment = ui.scroll.vadjustment();
            ui.prepend_scroll
                .set(Some((adjustment.upper(), adjustment.value())));
            ui.render_history(false);
            settle(|| ui.history_scroll.get().is_none());
            assert!(
                old.parent().is_none(),
                "A partial album survived alongside its completed row"
            );
            assert!(ui.message_bubble(1).is_some());
            for id in 1..=10 {
                assert!(
                    named(&root, &format!("attachment-{id}")).is_some(),
                    "Pagination lost album item {id}"
                );
            }
            {
                let mut messages = ui.messages.borrow_mut();
                let message = messages.get_mut(&2).unwrap();
                message.media_spoiler = Some(AttachmentThumbnail::Document(222));
                message.thumbnail = Some(AttachmentThumbnail::Document(222));
            }
            ui.render_history(true);
            settle(|| ui.history_scroll.get().is_none());
            let collage = named(&root, "media-collage").unwrap();
            let initial = (collage.width(), collage.height());
            assert!(
                named(&root, "attachment-2").is_none(),
                "Spoiler was exposed before explicit reveal"
            );
            let hidden = named(&root, "media-spoiler-2").unwrap();
            hidden
                .first_child()
                .unwrap()
                .downcast::<gtk::Button>()
                .unwrap()
                .emit_clicked();
            settle(|| named(&root, "attachment-2").is_some_and(|widget| widget.width() > 0));
            assert_eq!(
                (collage.width(), collage.height()),
                initial,
                "Spoiler reveal changed collage geometry"
            );
            window.close();
        });
    }
}
