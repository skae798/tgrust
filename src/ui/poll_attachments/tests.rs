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
fn created_poll_choices_open_and_save_their_selected_photo_and_video() {
    gtk::test_synced(|| {
        let (window, ui, root) = setup("io.github.skae798.tgrust.CreatedChoiceMedia");
        struct Close(adw::ApplicationWindow);
        impl Drop for Close {
            fn drop(&mut self) {
                crate::test_windows::close_application_window(&self.0);
            }
        }
        let _close = Close(window.clone());
        let area = tempfile::tempdir().unwrap();
        let path = area.path().join("choice.png");
        image::RgbImage::from_pixel(88, 48, image::Rgb([30_u8, 190, 80]))
            .save(&path)
            .unwrap();
        let photo = ui
            .runtime
            .block_on(crate::poll_photo::load(path.clone()))
            .unwrap();
        std::fs::write(path, b"changed original image").unwrap();
        let path = area.path().join("choice.webm");
        let video_bytes = include_bytes!("../../../data/demo-video.webm");
        std::fs::write(&path, video_bytes).unwrap();
        let video = ui
            .runtime
            .block_on(crate::poll_video::load(path.clone()))
            .unwrap();
        std::fs::write(path, b"changed original video").unwrap();
        let selected = [
            crate::model::PollAttachment::Photo(photo.clone().with_spoiler(true)),
            crate::model::PollAttachment::Video(video),
        ];
        let draft = crate::model::PollDraft {
            question: "Выберите медиа".into(),
            choices: vec![
                crate::model::PollChoiceDraft {
                    label: "Фото".into(),
                    media: Some(selected[0].clone()),
                },
                crate::model::PollChoiceDraft {
                    label: " ".into(),
                    media: Some(selected[1].clone()),
                },
                crate::model::PollChoiceDraft {
                    label: "Видео".into(),
                    media: Some(selected[1].clone()),
                },
            ],
            shuffle_answers: true,
            ..crate::model::PollDraft::default()
        }
        .validate()
        .unwrap();
        let id = ui.add_demo_poll(6.into(), draft);
        settle(|| ui.messages.borrow().contains_key(&id));
        let poll = ui.messages.borrow()[&id].poll.clone().unwrap();
        assert_eq!(poll.choices.len(), 2);
        assert!(poll.choices.iter().all(|choice| !choice.chosen));
        let saved = Rc::new(RefCell::new(Vec::<PollMediaRequest>::new()));
        ui.poll_save_hook.replace(Some({
            let saved = saved.clone();
            Rc::new(move |request, _| saved.borrow_mut().push(request.clone()))
        }));
        for (index, choice) in poll.choices.iter().enumerate() {
            let request = PollMediaRequest {
                target: 6.into(),
                message: id,
                poll: poll.id,
                slot: PollMediaSlot::Choice(choice.option.clone()),
                file: choice.media.as_ref().unwrap().identity.unwrap(),
            };
            assert!(
                ui.demo_poll_slot_attachment(&request).unwrap().as_ref() == Some(&selected[index])
            );
            if index == 0 {
                assert!(!ui.poll_preview_current(&request));
                ui.open_poll_media(request.clone());
                assert!(ui.media_viewer.upgrade().is_none());
                control(&root, &request, "reveal").emit_clicked();
            }
            settle(|| ui.poll_preview_current(&request));
            control(&root, &request, "open").emit_clicked();
            settle(|| {
                ui.media_viewer
                    .upgrade()
                    .is_some_and(|viewer| viewer.is_visible())
            });
            let viewer = ui.media_viewer.upgrade().unwrap();
            if index == 0 {
                let expected =
                    gtk::gdk::Texture::from_bytes(&glib::Bytes::from(photo.bytes())).unwrap();
                assert_eq!(
                    image(&viewer).save_to_png_bytes().as_ref(),
                    expected.save_to_png_bytes().as_ref()
                );
                assert_eq!(ui.demo_poll_media_bytes(&request).unwrap(), photo.bytes());
            } else {
                settle(|| {
                    find(&viewer, &|picture: &gtk::Picture| {
                        picture
                            .paintable()
                            .and_downcast::<gtk::MediaFile>()
                            .is_some_and(|media| media.is_prepared() && media.has_video())
                    })
                    .is_some()
                });
                let destination = area.path().join("saved-choice.webm");
                ui.runtime
                    .block_on(
                        selected[index]
                            .as_video()
                            .unwrap()
                            .save(destination.clone()),
                    )
                    .unwrap();
                assert_eq!(std::fs::read(destination).unwrap(), video_bytes);
                assert!(ui.demo_poll_media_bytes(&request).is_err());
            }
            find(&viewer, &|button: &gtk::Button| {
                button.tooltip_text().as_deref() == Some("Сохранить вложение")
            })
            .unwrap()
            .emit_clicked();
            assert_eq!(saved.borrow().last(), Some(&request));
            close_viewer(&ui);
            drop(viewer);
            let mut wrong = request.clone();
            wrong.slot = PollMediaSlot::Choice(poll.choices[1 - index].option.clone());
            assert!(ui.demo_poll_slot_attachment(&wrong).is_err());
            ui.show_chat(1, None);
            ui.open_poll_media(request.clone());
            assert!(ui.media_viewer.upgrade().is_none());
            ui.show_chat(6, None);
            settle(|| ui.messages.borrow().contains_key(&id));
        }
        assert_eq!(
            editor_text(&ui.input.buffer()).text,
            "Черновик перед просмотром опроса"
        );
        assert!(window.width() <= 360);
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn created_poll_documents_keep_snapshot_saves_and_explanation_visibility() {
    gtk::test_synced(|| {
        let (window, ui, root) = setup("io.github.skae798.tgrust.CreatedPollDocuments");
        struct Close(adw::ApplicationWindow);
        impl Drop for Close {
            fn drop(&mut self) {
                crate::test_windows::close_application_window(&self.0);
            }
        }
        let _close = Close(window.clone());
        let area = tempfile::tempdir().unwrap();
        let originals: [&[u8]; 2] = [
            b"Fictitious question handout\n",
            include_bytes!("../../../data/demo-video.webm"),
        ];
        let selected: Vec<_> = ["handout.txt", "explanation-as-file.webm"]
            .into_iter()
            .zip(originals)
            .map(|(name, bytes)| {
                let path = area.path().join(name);
                std::fs::write(&path, bytes).unwrap();
                let media = ui
                    .runtime
                    .block_on(crate::poll_media::load_document(path.clone()))
                    .unwrap();
                std::fs::write(path, b"Changed original").unwrap();
                media
            })
            .collect();
        let mut draft = demo::sample_quiz();
        draft.attached_media = Some(selected[0].clone());
        draft.solution_media = Some(selected[1].clone());
        draft.quiz.as_mut().unwrap().solution.clear();
        let id = ui.add_demo_poll(6.into(), draft.validate().unwrap());
        settle(|| ui.messages.borrow().contains_key(&id));
        {
            let messages = ui.messages.borrow();
            let message = &messages[&id];
            assert_eq!(message.attachment.as_deref(), Some("handout.txt"));
            assert!(
                message.playback.is_none() && message.thumbnail.is_none() && !message.photo_preview
            );
            assert!(message.poll.as_ref().unwrap().solution_media.is_none());
        }
        let question = ui.demo_poll_attachment(6, id).unwrap();
        assert!(question == selected[0]);
        let copy = area.path().join("saved-question.txt");
        ui.runtime
            .block_on(crate::poll_media::save(&question, copy.clone()))
            .unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), originals[0]);
        assert!(
            ui.runtime
                .block_on(crate::poll_media::save(&question, copy.clone()))
                .is_err()
        );
        assert_eq!(std::fs::read(copy).unwrap(), originals[0]);
        let request = PollMediaRequest {
            target: 6.into(),
            message: id,
            poll: i64::from(id),
            slot: PollMediaSlot::Solution,
            file: AttachmentThumbnail::Document(-i64::from(id)),
        };
        assert!(ui.demo_poll_slot_attachment(&request).is_err());
        ui.vote(6, id, i64::from(id), vec![vec![1]]);
        settle(|| ui.current_poll_media(&request).is_some());
        let media = ui.current_poll_media(&request).unwrap();
        assert!(
            !media.photo && !media.spoiler && media.playback.is_none() && media.thumbnail.is_none()
        );
        assert_eq!(media.name, "explanation-as-file.webm");
        assert!(named(&root, &format!("{}-open", tag(&request))).is_none());
        let saves = Rc::new(RefCell::new(Vec::new()));
        ui.poll_save_hook.replace(Some({
            let saves = saves.clone();
            Rc::new(move |source, name| saves.borrow_mut().push((source.clone(), name.to_owned())))
        }));
        let save = control(&root, &request, "save");
        settle(|| save.is_mapped());
        save.emit_clicked();
        assert_eq!(saves.borrow().as_slice(), &[(request.clone(), media.name)]);
        let attachment = ui.demo_poll_slot_attachment(&request).unwrap().unwrap();
        assert!(attachment == selected[1]);
        let copy = area.path().join("saved-explanation.webm");
        ui.runtime
            .block_on(crate::poll_media::save(&attachment, copy.clone()))
            .unwrap();
        assert_eq!(std::fs::read(copy).unwrap(), originals[1]);
        assert!(
            ui.demo_poll_media_bytes(&request).is_err(),
            "Documents must stay streamed outside GTK"
        );
        let mut stale = request.clone();
        stale.file = AttachmentThumbnail::Document(98765);
        assert!(ui.current_poll_media(&stale).is_none());
        assert!(ui.demo_poll_slot_attachment(&stale).is_err());
        ui.show_chat(1, None);
        assert!(ui.current_poll_media(&request).is_none());
        ui.show_chat(6, None);
        settle(|| ui.messages.borrow().contains_key(&id));
        assert!(ui.current_poll_media(&request).is_some());
        assert_eq!(
            editor_text(&ui.input.buffer()).text,
            "Черновик перед просмотром опроса"
        );
        assert!(window.width() <= 360);
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn created_quiz_explanation_keeps_selected_pixels_video_and_reveal_boundaries() {
    gtk::test_synced(|| {
        let (window, ui, root) = setup("io.github.skae798.tgrust.CreatedQuizExplanation");
        struct Close(adw::ApplicationWindow);
        impl Drop for Close {
            fn drop(&mut self) {
                crate::test_windows::close_application_window(&self.0);
            }
        }
        let _close = Close(window.clone());
        let area = tempfile::tempdir().unwrap();
        let photo_path = area.path().join("explanation.png");
        image::RgbImage::from_pixel(96, 64, image::Rgb([210_u8, 20, 10]))
            .save(&photo_path)
            .unwrap();
        let photo = ui
            .runtime
            .block_on(crate::poll_photo::load(photo_path.clone()))
            .unwrap();
        std::fs::write(photo_path, b"changed original photo").unwrap();
        let video_path = area.path().join("explanation.webm");
        let video_bytes = include_bytes!("../../../data/demo-video.webm");
        std::fs::write(&video_path, video_bytes).unwrap();
        let video = ui
            .runtime
            .block_on(crate::poll_video::load(video_path.clone()))
            .unwrap();
        std::fs::write(video_path, b"changed original video").unwrap();
        let question = crate::poll_photo::prepare(
            "question.webp".into(),
            include_bytes!("../../../data/demo-sticker.webp").to_vec(),
        )
        .unwrap();
        let saved = Rc::new(RefCell::new(Vec::<PollMediaRequest>::new()));
        ui.poll_save_hook.replace(Some({
            let saved = saved.clone();
            Rc::new(move |request, _| saved.borrow_mut().push(request.clone()))
        }));
        for selected in [
            crate::model::PollAttachment::Photo(photo.clone().with_spoiler(true)),
            crate::model::PollAttachment::Video(video.clone().with_spoiler(true)),
        ] {
            let is_video = selected.as_video().is_some();
            let mut draft = demo::sample_quiz();
            draft.question = "Какой вариант выбран?".into();
            draft.attached_media = Some(question.clone().into());
            draft.solution_media = Some(selected.clone());
            draft.hide_results_until_close = true;
            draft.deadline = Some(crate::model::PollDeadline::After(60));
            if !is_video {
                draft.quiz.as_mut().unwrap().solution.clear();
            }
            let id = ui.add_demo_poll(6.into(), draft.validate().unwrap());
            settle(|| ui.messages.borrow().contains_key(&id));
            if is_video {
                // Model a participant/admin view: creators can see hidden results.
                ui.messages
                    .borrow_mut()
                    .get_mut(&id)
                    .unwrap()
                    .poll
                    .as_mut()
                    .unwrap()
                    .creator = false;
                ui.demo_messages
                    .borrow_mut()
                    .get_mut(&6)
                    .unwrap()
                    .iter_mut()
                    .find(|message| message.id == id)
                    .unwrap()
                    .poll
                    .as_mut()
                    .unwrap()
                    .creator = false;
            }
            let request = PollMediaRequest {
                target: 6.into(),
                message: id,
                poll: i64::from(id),
                slot: PollMediaSlot::Solution,
                file: if is_video {
                    AttachmentThumbnail::Document(-i64::from(id))
                } else {
                    AttachmentThumbnail::Photo(-i64::from(id))
                },
            };
            assert!(
                ui.messages.borrow()[&id]
                    .poll
                    .as_ref()
                    .unwrap()
                    .solution_media
                    .is_none()
            );
            assert!(ui.demo_poll_slot_attachment(&request).is_err());
            ui.vote(6, id, i64::from(id), vec![vec![1]]);
            if is_video {
                assert!(
                    ui.demo_poll_slot_attachment(&request).is_err(),
                    "Hidden results leaked explanation media"
                );
                ui.close_poll(6.into(), id, i64::from(id));
                let messages = ui.messages.borrow();
                let poll = messages[&id].poll.as_ref().unwrap();
                assert!(poll.closed && poll.choices[0].correct);
                assert!(poll.solution.is_some());
            } else {
                assert!(
                    ui.messages.borrow()[&id]
                        .poll
                        .as_ref()
                        .unwrap()
                        .solution
                        .is_none()
                );
            }
            settle(|| {
                ui.messages.borrow()[&id]
                    .poll
                    .as_ref()
                    .unwrap()
                    .media_for_slot(&request.slot)
                    .is_some()
            });
            assert!(ui.demo_poll_slot_attachment(&request).unwrap().as_ref() == Some(&selected));
            assert_ne!(ui.messages.borrow()[&id].thumbnail, Some(request.file));
            assert!(!ui.poll_preview_current(&request));
            ui.open_poll_media(request.clone());
            assert!(ui.media_viewer.upgrade().is_none());
            control(&root, &request, "reveal").emit_clicked();
            settle(|| ui.poll_preview_current(&request));
            control(&root, &request, "open").emit_clicked();
            settle(|| {
                ui.media_viewer
                    .upgrade()
                    .is_some_and(|viewer| viewer.is_visible())
            });
            let viewer = ui.media_viewer.upgrade().unwrap();
            if is_video {
                settle(|| {
                    find(&viewer, &|picture: &gtk::Picture| {
                        picture
                            .paintable()
                            .and_downcast::<gtk::MediaFile>()
                            .is_some_and(|media| media.is_prepared() && media.has_video())
                    })
                    .is_some()
                });
                let copy = area.path().join("saved-explanation.webm");
                let selected = ui.demo_poll_slot_attachment(&request).unwrap().unwrap();
                ui.runtime
                    .block_on(selected.as_video().unwrap().save(copy.clone()))
                    .unwrap();
                assert_eq!(std::fs::read(copy).unwrap(), video_bytes);
                assert!(
                    ui.demo_poll_media_bytes(&request).is_err(),
                    "Video must stay streamed outside the GTK thread"
                );
            } else {
                let expected =
                    gtk::gdk::Texture::from_bytes(&glib::Bytes::from(photo.bytes())).unwrap();
                assert_eq!(
                    image(&viewer).save_to_png_bytes().as_ref(),
                    expected.save_to_png_bytes().as_ref()
                );
                assert_eq!(ui.demo_poll_media_bytes(&request).unwrap(), photo.bytes());
            }
            find(&viewer, &|button: &gtk::Button| {
                button.tooltip_text().as_deref() == Some("Сохранить вложение")
            })
            .unwrap()
            .emit_clicked();
            assert_eq!(saved.borrow().last(), Some(&request));
            close_viewer(&ui);
            drop(viewer);
            let mut stale = request.clone();
            stale.file = AttachmentThumbnail::Photo(123_456);
            assert!(ui.demo_poll_slot_attachment(&stale).is_err());
            ui.show_chat(1, None);
            ui.open_poll_media(request.clone());
            assert!(ui.media_viewer.upgrade().is_none());
            ui.show_chat(6, None);
            settle(|| ui.messages.borrow().contains_key(&id));
        }
        assert_eq!(
            editor_text(&ui.input.buffer()).text,
            "Черновик перед просмотром опроса"
        );
        assert!(window.width() <= 360);
    });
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
