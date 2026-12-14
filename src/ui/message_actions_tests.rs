use super::bot_tests::{named, scene, settle};
use super::menu_tests::find_button;
use super::*;

#[test]
#[ignore = "requires an isolated graphical display"]
fn portrait_preview_and_grouped_authors_fit_a_phone_width() {
    gtk::test_synced(|| {
        let (window, ui, root) = scene("io.github.skae798.tgrust.Portrait");
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
        ui.show_chat(1, None);
        settle(|| {
            ui.message_bubble(84).is_some()
                && !ui.history_refresh.get()
                && !ui.root.is_transition_running()
        });
        let mut photo = ui.messages.borrow()[&84].clone();
        photo.sender_peer = Some(12);
        photo.sender = "Мария".into();
        photo.self_authored = false;
        photo.outgoing = false;
        photo.media_dimensions = Some((560, 800));
        photo.text = "Расписание на завтра, подробности в чате".into();
        let mut next = photo.clone();
        next.id += 1;
        next.photo_preview = false;
        next.thumbnail = None;
        next.attachment = None;
        next.text = "Начинаем в 10:00".into();
        let key = ChatImage::attachment(1, 84, photo.thumbnail.unwrap());
        ui.image_response_gate.replace(Some(HashMap::new()));
        *ui.messages.borrow_mut() = [(84, photo), (85, next)].into();
        ui.render_history(true);
        let pixels = demo::preview_pixels()
            .as_chunks::<{ 480 * 3 }>()
            .0
            .iter()
            .flat_map(|row| row[180 * 3..390 * 3].iter().copied())
            .collect::<Vec<_>>();
        let texture = gtk::gdk::MemoryTexture::new(
            210,
            300,
            gtk::gdk::MemoryFormat::R8g8b8,
            &glib::Bytes::from_owned(pixels),
            630,
        );
        for show in ui.image_response_gate.take().unwrap().remove(&key).unwrap() {
            show(texture.upcast_ref());
        }
        let preview = named(&root, "attachment-84").unwrap();
        settle(|| preview.is_mapped() && preview.width() > 0 && ui.history_scroll.get().is_none());
        assert!(named(&root, "message-sender-84").is_some());
        assert!(named(&root, "message-sender-85").is_none());
        assert!(preview.width() <= 310 && preview.width() > 240);
        assert!((preview.width() * 10 - preview.height() * 7).abs() < 30);
        super::menu_tests::snapshot(&window, "portrait");
        window.close();
    });
}

#[test]
fn saved_document_actions_reject_launchers_and_missing_files() {
    let dir = tempfile::tempdir().unwrap();
    for name in [
        "a.exe",
        "a.cmd",
        "a.bat",
        "a.lnk",
        "a.url",
        "a.ps1",
        "a.desktop",
        "invoice.pdf.exe",
        "a.sh",
        "a.TXT",
        "a.pdf",
    ] {
        let path = dir.path().join(name);
        assert!(!safe_document(&path));
        std::fs::write(&path, b"demo").unwrap();
        assert_eq!(safe_document(&path), matches!(name, "a.TXT" | "a.pdf"));
    }
}

#[test]
#[ignore = "requires an isolated graphical display and clipboard"]
fn caption_actions_preserve_drafts_and_selection() {
    gtk::test_synced(|| {
        let (window, ui, root) = scene("io.github.skae798.tgrust.CaptionActions");
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceLight);
        ui.show_chat(1, None);
        settle(|| {
            named(&root, "message-text-83").is_some_and(|w| w.is_mapped() && w.width() > 0)
                && !ui.history_refresh.get()
        });
        let text = named(&root, "message-text-83")
            .unwrap()
            .downcast::<gtk::Label>()
            .unwrap();
        assert!(text.label().contains("href=\"/help\""));
        let card = named(&root, "attachment-83")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        #[cfg(windows)]
        {
            let sample = "ᔕᑎᗩᑭ ᗪᗴᗰᗝ 𝓐𝓫𝓬 🦊";
            let (quote, author, _) = reply_quote();
            author.set_text(sample);
            let sender = label(sample, "message-name");
            quote.append(&sender);
            ui.history.append(&quote);
            for name in [&sender, &author] {
                assert_eq!(name.layout().unknown_glyphs_count(), 0);
            }
            ui.history.remove(&quote);
        }
        assert!(card.grab_focus());
        assert!(card.tooltip_text().unwrap().contains("Сохранить"));
        settle(|| !ui.root.is_transition_running());
        assert!((340..=360).contains(&window.width()));
        assert!(card.width() < window.width() - 30);
        assert!(ui.toasts.measure(gtk::Orientation::Horizontal, -1).0 <= 360);
        super::menu_tests::snapshot(&window, "actions-narrow");
        let mut timed = ui.messages.borrow()[&83].clone();
        timed.ephemeral = true;
        timed.photo_preview = true;
        timed.can_forward = false;
        assert!(
            ui.attachment_widget(1, &timed, false)
                .unwrap()
                .is::<gtk::Button>()
        );
        timed.attachment = None;
        assert!(ui.attachment_widget(1, &timed, false).is_none());
        let buffer = ui.input.buffer();
        buffer.set_text("Черновик\nстрока");
        let activate = |uri: &str| text.emit_by_name::<bool>("activate-link", &[&uri]);
        assert!(text.grab_focus());
        text.select_region(0, 9);
        let keys = ui
            .message_bubble(83)
            .unwrap()
            .observe_controllers()
            .iter::<glib::Object>()
            .flatten()
            .filter_map(|obj| obj.downcast::<gtk::EventControllerKey>().ok())
            .find(|key| key.name().as_deref() == Some("message-shortcuts"))
            .unwrap();
        assert!(keys.emit_by_name::<bool>(
            "key-pressed",
            &[
                &gtk::gdk::Key::c,
                &0u32,
                &gtk::gdk::ModifierType::CONTROL_MASK
            ]
        ));
        let selected = glib::MainContext::default()
            .block_on(text.clipboard().read_text_future())
            .unwrap()
            .unwrap();
        assert_eq!(selected, "Отправила");
        assert!(activate("/help"));
        assert_eq!(ui.composer_text(), "Черновик\nстрока");
        text.select_region(0, 0);
        // Render just the caret to a transparent surface. A collapsed label
        // selection must not leave a mark. The editor must still draw one.
        #[allow(deprecated)]
        fn draws_caret(widget: &impl IsA<gtk::Widget>) -> bool {
            let snapshot = gtk::Snapshot::new();
            let layout = widget.create_pango_layout(Some("Пример"));
            snapshot.render_insertion_cursor(
                &widget.style_context(),
                4.,
                4.,
                &layout,
                0,
                gtk::pango::Direction::Ltr,
            );
            let Some(node) = snapshot.to_node() else {
                return false;
            };
            let mut surface =
                gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, 64, 64).unwrap();
            node.draw(&gtk::cairo::Context::new(&surface).unwrap());
            surface.data().unwrap().iter().any(|v| *v != 0)
        }
        assert!(!draws_caret(&text));
        assert!(draws_caret(&ui.input));
        assert!(activate("/help"));
        assert!(activate("/help"));
        assert_eq!(ui.composer_text(), "/help Черновик\nстрока");
        assert!(named(&root, "copy-code-83").is_none());
        assert!(text.label().contains("tgrust-copy-0"));
        assert!(activate("tgrust-copy-0"));
        let code = glib::MainContext::default()
            .block_on(text.clipboard().read_text_future())
            .unwrap()
            .unwrap();
        assert_eq!(code, "cargo run --locked -- --demo");
        let compact = named(&root, "compact-chat-actions")
            .unwrap()
            .downcast::<gtk::MenuButton>()
            .unwrap();
        compact.popup();
        let popover = compact.popover().unwrap();
        settle(|| popover.is_mapped() && find_button(&popover, "Поиск в чате").is_some());
        find_button(&popover, "Поиск в чате")
            .unwrap()
            .emit_clicked();
        settle(|| ui.message_search.upgrade().is_some());
        ui.message_search.upgrade().unwrap().force_close();
        settle(|| !ui.chat_dialog_open());
        assert!(activate("#встреча"));
        settle(|| ui.message_search.upgrade().is_some());
        ui.message_search.upgrade().unwrap().force_close();
        settle(|| !ui.chat_dialog_open());
        assert!(activate("@demo_anna"));
        settle(|| ui.profile_dialog.upgrade().is_some());
        ui.profile_dialog.upgrade().unwrap().force_close();
        settle(|| !ui.chat_dialog_open());
        ui.show_chat(2, None);
        assert!(activate("/help"));
        assert_eq!(ui.composer_text(), "");
        ui.show_chat(1, None);
        assert_eq!(ui.composer_text(), "/help Черновик\nстрока");
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn wide_document_card_in_dark_mode() {
    gtk::test_synced(|| {
        let (window, ui, root) =
            super::bot_tests::scene_at_width("io.github.skae798.tgrust.WideDocument", 1100);
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
        ui.show_chat(1, None);
        settle(|| {
            window.width() > 900
                && named(&root, "attachment-83").is_some_and(|w| w.is_mapped() && w.width() > 0)
                && !ui.root.is_transition_running()
        });
        assert_eq!(ui.list.selected_row().unwrap().widget_name(), "1");
        super::menu_tests::snapshot(&window, "actions-wide");
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn sender_name_opens_original_profile_and_group_deletion_requires_confirmation() {
    gtk::test_synced(|| {
        let (window, ui, root) = scene("io.github.skae798.tgrust.MessageSenderActions");
        ui.show_chat(demo::MODERATION_GROUP, None);
        settle(|| ui.messages.borrow().contains_key(&1) && !ui.history_refresh.get());
        ui.input.buffer().set_text("Черновик группы");
        let sender = named(&root, "message-sender-1")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        settle(|| sender.is_mapped() && sender.width() > 0);
        assert!(sender.grab_focus());
        sender.emit_clicked();
        settle(|| ui.profile_dialog.upgrade().is_some());
        let dialog = ui.profile_dialog.upgrade().unwrap();
        fn has_label(widget: &gtk::Widget, text: &str) -> bool {
            if widget
                .clone()
                .downcast::<gtk::Label>()
                .is_ok_and(|label| label.text() == text)
            {
                return true;
            }
            let mut child = widget.first_child();
            while let Some(widget) = child {
                if has_label(&widget, text) {
                    return true;
                }
                child = widget.next_sibling();
            }
            false
        }
        settle(|| has_label(dialog.upcast_ref(), "Анна Соколова"));
        // This sender has a different ID from the group and no relation to its avatar ID.
        assert_eq!(ui.messages.borrow()[&1].sender_peer, Some(10));
        dialog.force_close();
        settle(|| !ui.chat_dialog_open());
        let source = ui.messages.borrow()[&1].clone();
        assert!(!source.outgoing && source.can_delete);
        let menu = ui
            .message_menu_content(demo::MODERATION_GROUP, &source, None)
            .unwrap();
        find_button(&menu, "Удалить").unwrap().emit_clicked();
        settle(|| window.visible_dialog().is_some());
        let confirmation = window.visible_dialog().unwrap();
        find_button(&confirmation, "Отмена").unwrap().emit_clicked();
        settle(|| window.visible_dialog().is_none());
        assert!(ui.messages.borrow().contains_key(&1));
        ui.delete_message(demo::MODERATION_GROUP, 1);
        settle(|| window.visible_dialog().is_some());
        ui.demo_messages
            .borrow_mut()
            .get_mut(&demo::MODERATION_GROUP)
            .unwrap()
            .iter_mut()
            .find(|message| message.id == 1)
            .unwrap()
            .can_delete = false;
        find_button(&window.visible_dialog().unwrap(), "Удалить для всех")
            .unwrap()
            .emit_clicked();
        settle(|| window.visible_dialog().is_none());
        assert!(
            ui.messages.borrow().contains_key(&1),
            "Revoked permission allowed deletion"
        );
        ui.demo_messages
            .borrow_mut()
            .get_mut(&demo::MODERATION_GROUP)
            .unwrap()
            .iter_mut()
            .find(|message| message.id == 1)
            .unwrap()
            .can_delete = true;
        ui.delete_message(demo::MODERATION_GROUP, 1);
        settle(|| window.visible_dialog().is_some());
        find_button(&window.visible_dialog().unwrap(), "Удалить для всех")
            .unwrap()
            .emit_clicked();
        settle(|| !ui.messages.borrow().contains_key(&1));
        assert_eq!(editor_text(&ui.input.buffer()).text, "Черновик группы");
        ui.show_chat(1, None);
        settle(|| ui.messages.borrow().contains_key(&81) && !ui.history_refresh.get());
        let source = ui.messages.borrow()[&81].clone();
        assert!(!source.outgoing && !source.can_delete);
        let menu = ui.message_menu_content(1, &source, None).unwrap();
        assert!(find_button(&menu, "Удалить").is_none());
        ui.delete_message(1, 81);
        assert!(window.visible_dialog().is_none());
        window.close();
    });
}
