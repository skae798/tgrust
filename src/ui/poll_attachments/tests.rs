use super::super::bot_tests::{named, scene, settle};
use super::*;

fn find<T: IsA<gtk::Widget> + Clone>(
    root: &impl IsA<gtk::Widget>,
    predicate: &impl Fn(&T) -> bool,
) -> Option<T> {
    if let Ok(widget) = root.as_ref().clone().downcast::<T>()
        && predicate(&widget)
    {
        return Some(widget);
    }
    let mut child = root.as_ref().first_child();
    while let Some(widget) = child {
        if let Some(found) = find(&widget, predicate) {
            return Some(found);
        }
        child = widget.next_sibling();
    }
    None
}

fn setup(id: &str) -> (adw::ApplicationWindow, Rc<Ui>, gtk::Widget) {
    let (window, ui, root) = scene(id);
    ui.show_chat(6, None);
    settle(|| {
        ui.messages
            .borrow()
            .get(&demo::POLL_MEDIA_ID)
            .is_some_and(|message| message.poll.is_some())
    });
    ui.input
        .buffer()
        .set_text("Черновик перед просмотром опроса");
    (window, ui, root)
}

fn sync_demo_source(ui: &Ui) {
    let source = ui.messages.borrow()[&demo::POLL_MEDIA_ID].clone();
    let mut histories = ui.demo_messages.borrow_mut();
    let history = histories.entry(6).or_insert_with(|| demo::history(6));
    let original = history
        .iter_mut()
        .find(|message| message.id == source.id)
        .unwrap();
    *original = source;
}

fn request(ui: &Ui, slot: PollMediaSlot) -> PollMediaRequest {
    let messages = ui.messages.borrow();
    let message = &messages[&demo::POLL_MEDIA_ID];
    let poll = message.poll.as_ref().unwrap();
    PollMediaRequest {
        target: 6.into(),
        message: message.id,
        poll: poll.id,
        file: poll.media_for_slot(&slot).unwrap().identity.unwrap(),
        slot,
    }
}

fn control(root: &gtk::Widget, request: &PollMediaRequest, action: &str) -> gtk::Button {
    named(root, &format!("{}-{action}", tag(request)))
        .unwrap()
        .downcast()
        .unwrap()
}

fn close_viewer(ui: &Ui) {
    let viewer = ui.media_viewer.upgrade().unwrap();
    viewer.close();
    settle(|| !viewer.is_visible());
}

fn image(viewer: &adw::Window) -> gtk::gdk::Texture {
    find(viewer, &|picture: &gtk::Picture| {
        picture
            .paintable()
            .is_some_and(|paintable| paintable.is::<gtk::gdk::Texture>())
    })
    .unwrap()
    .paintable()
    .unwrap()
    .downcast()
    .unwrap()
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn poll_answer_and_solution_viewers_and_saves_keep_the_exact_media_source() {
    gtk::test_synced(|| {
        let (window, ui, root) = setup("io.github.skae798.tgrust.PollNestedViewers");
        let saved = Rc::new(RefCell::new(Vec::<PollMediaRequest>::new()));
        ui.poll_save_hook.replace(Some({
            let saved = saved.clone();
            Rc::new(move |request, _| saved.borrow_mut().push(request.clone()))
        }));
        let photo = request(&ui, PollMediaSlot::Choice(vec![0]));
        let solution = request(&ui, PollMediaSlot::Solution);
        let video = request(&ui, PollMediaSlot::Choice(vec![1]));
        for source in [&photo, &solution] {
            let open = control(&root, source, "open");
            assert!(open.grab_focus());
            open.emit_clicked();
            settle(|| {
                ui.media_viewer
                    .upgrade()
                    .is_some_and(|viewer| viewer.is_visible())
            });
            let viewer = ui.media_viewer.upgrade().unwrap();
            let actual = image(&viewer);
            let expected = gtk::gdk::Texture::from_bytes(&glib::Bytes::from_owned(
                ui.demo_poll_media_bytes(source).unwrap(),
            ))
            .unwrap();
            assert_eq!(
                actual.save_to_png_bytes().as_ref(),
                expected.save_to_png_bytes().as_ref()
            );
            let save = find(&viewer, &|button: &gtk::Button| {
                button.tooltip_text().as_deref() == Some("Сохранить вложение")
            })
            .unwrap();
            save.emit_clicked();
            assert_eq!(saved.borrow().last(), Some(source));
            close_viewer(&ui);
            drop(viewer);
        }
        assert_ne!(
            ui.demo_poll_media_bytes(&photo).unwrap(),
            ui.demo_poll_media_bytes(&solution).unwrap()
        );
        let open = control(&root, &video, "open");
        open.emit_clicked();
        settle(|| {
            ui.media_viewer.upgrade().is_some_and(|viewer| {
                find(&viewer, &|picture: &gtk::Picture| {
                    picture
                        .paintable()
                        .and_downcast::<gtk::MediaFile>()
                        .is_some_and(|media| media.is_prepared() && media.has_video())
                })
                .is_some()
            })
        });
        let viewer = ui.media_viewer.upgrade().unwrap();
        let picture = find(&viewer, &|picture: &gtk::Picture| {
            picture
                .paintable()
                .is_some_and(|paintable| paintable.is::<gtk::MediaFile>())
        })
        .unwrap();
        let media = picture
            .paintable()
            .and_downcast::<gtk::MediaFile>()
            .unwrap();
        settle(|| media.timestamp() > 500_000);
        assert!(media.error().is_none());
        let save = find(&viewer, &|button: &gtk::Button| {
            button.tooltip_text().as_deref() == Some("Сохранить вложение")
        })
        .unwrap();
        save.emit_clicked();
        assert_eq!(saved.borrow().last(), Some(&video));
        assert_eq!(
            ui.demo_poll_media_bytes(&video).unwrap(),
            include_bytes!("../../../data/demo-video.webm")
        );
        close_viewer(&ui);
        assert_eq!(
            editor_text(&ui.input.buffer()).text,
            "Черновик перед просмотром опроса"
        );
        assert!(window.width() <= 360);
        if std::env::var_os("TGRUST_UI_SCREENSHOT_DIR").is_some() {
            super::super::menu_tests::snapshot(&window, "poll-answer-media");
        }
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn poll_media_spoilers_late_thumbnails_and_timers_do_not_reveal_replacements() {
    gtk::test_synced(|| {
        let (window, ui, root) = setup("io.github.skae798.tgrust.PollNestedSpoilers");
        ui.image_response_gate.replace(Some(HashMap::new()));
        {
            let mut messages = ui.messages.borrow_mut();
            let poll = messages
                .get_mut(&demo::POLL_MEDIA_ID)
                .unwrap()
                .poll
                .as_mut()
                .unwrap();
            poll.closed = false;
            poll.hide_results_until_close = true;
            let media = std::sync::Arc::make_mut(poll.choices[0].media.as_mut().unwrap());
            media.spoiler = true;
            media.thumbnail = None;
        }
        ui.render_history(false);
        let photo = request(&ui, PollMediaSlot::Choice(vec![0]));
        assert!(named(&root, &format!("{}-open", tag(&photo))).is_none());
        assert!(!ui.image_response_gate.borrow().as_ref().unwrap().keys().any(|key| matches!(key, ChatImage::Attachment { message, .. } if *message == demo::POLL_MEDIA_ID)));
        let reveal = control(&root, &photo, "reveal");
        let body = named(&root, &tag(&photo)).unwrap();
        settle(|| body.height() > 0);
        let hidden_height = body.height();
        reveal.emit_clicked();
        let key = ChatImage::attachment(6, photo.message, photo.file);
        settle(|| {
            ui.image_response_gate
                .borrow()
                .as_ref()
                .unwrap()
                .contains_key(&key)
        });
        let old_picture = named(&root, &format!("{}-picture", tag(&photo)))
            .unwrap()
            .downcast::<gtk::Picture>()
            .unwrap();
        let painted = Rc::new(Cell::new(false));
        after_layout(&window, {
            let painted = painted.clone();
            move || painted.set(true)
        });
        settle(|| painted.get());
        assert_eq!(
            body.height(),
            hidden_height,
            "Revealing a spoiler resized its media frame"
        );
        {
            let mut messages = ui.messages.borrow_mut();
            let poll = messages
                .get_mut(&demo::POLL_MEDIA_ID)
                .unwrap()
                .poll
                .as_mut()
                .unwrap();
            std::sync::Arc::make_mut(poll.choices[0].media.as_mut().unwrap()).identity =
                Some(AttachmentThumbnail::Photo(7499));
        }
        ui.render_history(false);
        let replacement = request(&ui, photo.slot.clone());
        reveal.emit_clicked();
        assert!(!ui.poll_media_revealed.borrow().contains(&replacement));
        let callbacks = ui
            .image_response_gate
            .borrow_mut()
            .as_mut()
            .unwrap()
            .remove(&key)
            .unwrap();
        let texture = gtk::gdk::Texture::from_bytes(&glib::Bytes::from_owned(
            demo_bytes(photo.file).unwrap(),
        ))
        .unwrap();
        for show in callbacks {
            show(&texture);
        }
        assert!(
            old_picture.paintable().is_none(),
            "Late image painted a replaced spoiler"
        );
        assert!(named(&root, &format!("{}-open", tag(&replacement))).is_none());
        ui.messages
            .borrow_mut()
            .get_mut(&demo::POLL_MEDIA_ID)
            .unwrap()
            .ephemeral = true;
        ui.render_history(false);
        assert!(named(&root, &format!("{}-reveal", tag(&replacement))).is_none());
        assert!(named(&root, &format!("{}-open", tag(&replacement))).is_none());
        let saved = Rc::new(RefCell::new(None));
        ui.poll_save_hook.replace(Some({
            let saved = saved.clone();
            Rc::new(move |request, _| {
                saved.replace(Some(request.clone()));
            })
        }));
        control(&root, &replacement, "save").emit_clicked();
        assert_eq!(*saved.borrow(), Some(replacement));
        assert!(!ui.image_response_gate.borrow().as_ref().unwrap().keys().any(|key| matches!(key, ChatImage::Attachment { message, .. } if *message == demo::POLL_MEDIA_ID)));
        assert_eq!(
            editor_text(&ui.input.buffer()).text,
            "Черновик перед просмотром опроса"
        );
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn voting_with_media_keeps_option_identity_and_choice_when_a_viewer_closes() {
    gtk::test_synced(|| {
        let (window, ui, root) = setup("io.github.skae798.tgrust.PollNestedVote");
        {
            let mut messages = ui.messages.borrow_mut();
            let poll = messages
                .get_mut(&demo::POLL_MEDIA_ID)
                .unwrap()
                .poll
                .as_mut()
                .unwrap();
            poll.closed = false;
            poll.shuffle_answers = true;
            poll.choices[0].label.clear();
            poll.solution_media = None;
            poll.solution = None;
            for choice in &mut poll.choices {
                choice.correct = false;
            }
        }
        sync_demo_source(&ui);
        ui.render_history(false);
        let vote = named(&root, &format!("poll-vote-{}", demo::POLL_MEDIA_ID))
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        vote.emit_clicked();
        settle(|| window.visible_dialog().is_some());
        let dialog = window.visible_dialog().unwrap();
        let choice = find(&dialog, &|button: &gtk::CheckButton| {
            button
                .child()
                .and_downcast::<gtk::Label>()
                .is_some_and(|label| label.text() == "Видео")
        })
        .unwrap();
        choice.set_active(true);
        let photo = request(&ui, PollMediaSlot::Choice(vec![0]));
        let open = control(dialog.upcast_ref(), &photo, "open");
        settle(|| open.is_mapped() && open.width() > 0);
        assert!(open.grab_focus());
        open.emit_clicked();
        settle(|| {
            ui.media_viewer
                .upgrade()
                .is_some_and(|viewer| viewer.is_visible())
        });
        close_viewer(&ui);
        assert!(choice.is_active());
        assert!(window.visible_dialog().is_some());
        let send = find(&dialog, &|button: &gtk::Button| {
            button.label().as_deref() == Some("Голосовать")
        })
        .unwrap();
        send.emit_clicked();
        settle(|| {
            window.visible_dialog().is_none()
                && ui.messages.borrow()[&demo::POLL_MEDIA_ID]
                    .poll
                    .as_ref()
                    .unwrap()
                    .has_vote()
        });
        let messages = ui.messages.borrow();
        let poll = messages[&demo::POLL_MEDIA_ID].poll.as_ref().unwrap();
        let chosen: Vec<_> = poll
            .choices
            .iter()
            .filter(|choice| choice.chosen)
            .map(|choice| choice.option.clone())
            .collect();
        assert_eq!(chosen, vec![vec![1]]);
        assert_eq!(
            poll.choices[0].media.as_ref().unwrap().identity,
            Some(photo.file)
        );
        assert_eq!(
            editor_text(&ui.input.buffer()).text,
            "Черновик перед просмотром опроса"
        );
        drop(messages);
        window.close();
    });
}
