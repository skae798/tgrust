use super::bot_tests::{scene_at_width, settle};
use super::menu_tests::{find_button, snapshot};
use super::*;

pub(super) fn paint(window: &adw::ApplicationWindow) {
    let done = Rc::new(Cell::new(false));
    after_layout(window, {
        let done = done.clone();
        move || done.set(true)
    });
    settle(|| done.get());
}

fn toggle(window: &adw::ApplicationWindow) {
    let was = window.has_css_class("tgrust-pult");
    let menu = super::menu_tests::menu(window, "Меню приложения (F10)").unwrap();
    menu.popup();
    let popup = menu.popover().unwrap();
    settle(|| popup.is_mapped() && popup.width() > 0);
    find_button(&popup, "Настройки").unwrap().emit_clicked();
    let button = find_button(&popup, "Тема «Пульт»")
        .unwrap()
        .downcast::<gtk::ToggleButton>()
        .unwrap();
    assert_eq!(button.is_active(), was);
    assert!(button.grab_focus());
    assert!(button.activate());
    settle(|| !popup.is_mapped() && window.has_css_class("tgrust-pult") != was);
    paint(window);
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn pult_menu_search_folders_draft_and_reply_in_demo() {
    gtk::test_synced(|| {
        let (window, ui, _) = scene_at_width("io.github.skae798.tgrust.PultMenu", 1100);
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceLight);
        ui.show_chat(1, None);
        settle(|| {
            ui.message_bubble(81).is_some()
                && !ui.root.is_transition_running()
                && ui.history_scroll.get().is_none()
        });
        assert!(!window.has_css_class("tgrust-pult"));
        let draft = "Проверить новый макет";
        ui.input.buffer().set_text(draft);
        assert!(ui.input.grab_focus());
        paint(&window);
        snapshot(&window, "default-wide");
        toggle(&window);
        assert_eq!(ui.composer_text().as_str(), draft);
        assert!(ui.input.grab_focus());
        paint(&window);
        snapshot(&window, "pult-wide");
        let app = window
            .application()
            .unwrap()
            .downcast::<adw::Application>()
            .unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let (other, _second) = build_window_sized(
            &app,
            Accounts::new(&app, true),
            Account::Demo(1),
            None,
            runtime,
            900,
        );
        settle(|| other.has_css_class("tgrust-pult"));
        other.close();
        window.present();
        ui.folder_picker.set_selected(1);
        assert_eq!(ui.selected_folder().unwrap().id, 2);
        ui.filter.set_text("дизайн");
        settle(|| {
            ui.list.row_at_index(1).is_none()
                && ui
                    .list
                    .row_at_index(0)
                    .is_some_and(|row| row.widget_name() == "1")
        });
        ui.filter.set_text("");
        ui.folder_picker.set_selected(0);
        settle(|| ui.list.row_at_index(1).is_some());
        ui.show_chat(2, None);
        ui.show_chat(1, None);
        settle(|| {
            ui.composer_text().as_str() == draft
                && ui
                    .message_bubble(81)
                    .is_some_and(|w| w.is_mapped() && w.width() > 0)
        });
        let bubble = ui
            .message_bubble(81)
            .unwrap()
            .downcast::<gtk::Box>()
            .unwrap();
        ui.open_message_menu(&bubble, 1, 81, 6.0, 6.0);
        settle(|| ui.message_menu.is_mapped());
        assert!(
            find_button(&ui.message_menu, "Ответить")
                .unwrap()
                .activate()
        );
        settle(|| {
            ui.replies.borrow().contains_key(&Conversation::from(1)) && !ui.message_menu.is_mapped()
        });
        toggle(&window);
        assert_eq!(ui.composer_text().as_str(), draft);
        toggle(&window);
        assert!(ui.send.activate());
        settle(|| ui.composer_text().is_empty());
        assert_eq!(
            ui.messages
                .borrow()
                .values()
                .filter(|m| m.text == draft && m.reply_to == Some(81))
                .count(),
            1
        );
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn pult_narrow_long_names_and_history_scroll() {
    gtk::test_synced(|| {
        let (window, ui) = super::history_tests::scene_with_count_at_width(
            "io.github.skae798.tgrust.PultScroll",
            0,
            480,
            360,
        );
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
        ui.split.set_show_content(false);
        let title = "Кириллица — длинное название рабочей группы ".repeat(6);
        ui.chats
            .borrow_mut()
            .iter_mut()
            .find(|c| c.id == 1)
            .unwrap()
            .title
            .clone_from(&title);
        ui.render_chats();
        settle(|| ui.list.is_mapped() && ui.list.width() > 0 && !ui.root.is_transition_running());
        toggle(&window);
        assert!(window.width() <= 360);
        snapshot(&window, "pult-sidebar");
        {
            let mut chats = ui.chats.borrow_mut();
            for c in chats.iter_mut().filter(|c| matches!(c.id, 1 | 5)) {
                c.preview_outgoing = true;
                c.last_message_id = 90;
                c.read_outbox_max_id = if c.id == 1 { 90 } else { 89 };
                c.preview_sender = None;
                c.preview = "Увидимся завтра!".into();
                c.unread = 0;
            }
        }
        ui.render_chats();
        paint(&window);
        let marks = super::menu_tests::widgets(&ui.list);
        for (name, expected) in [("chat-receipt-1", "✓✓"), ("chat-receipt-5", "✓")] {
            let mark = marks
                .iter()
                .find(|w| w.widget_name() == name)
                .unwrap()
                .downcast_ref::<gtk::Label>()
                .unwrap();
            assert_eq!(mark.text(), expected);
            let stamp = mark
                .next_sibling()
                .unwrap()
                .downcast::<gtk::Label>()
                .unwrap();
            assert_eq!(stamp.text().len(), 5);
            assert!(stamp.text().contains(':') && stamp.tooltip_text().is_some());
            assert!(mark.is_mapped() && mark.width() > 0);
        }
        snapshot(&window, "pult-receipts");
        #[cfg(windows)]
        {
            assert_eq!(window.surface_transform(), (0., 0.));
            let image = gtk::WidgetPaintable::new(Some(&window));
            let snapshot = gtk::Snapshot::new();
            let (width, height) = (window.width(), window.height());
            image.snapshot(&snapshot, f64::from(width), f64::from(height));
            let mut pixels =
                gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, width, height)
                    .unwrap();
            snapshot
                .to_node()
                .unwrap()
                .draw(&gtk::cairo::Context::new(&pixels).unwrap());
            let stride = pixels.stride() as usize;
            let data = pixels.data().unwrap();
            let alpha = |x: i32, y: i32| data[y as usize * stride + x as usize * 4 + 3];
            for x in [0, width - 1] {
                for y in [0, height - 1] {
                    assert_eq!(alpha(x, y), 0, "opaque corner at {x},{y}");
                }
                assert!(alpha(x, height / 2) > 0);
            }
        }
        ui.split.set_show_content(true);
        ui.title.set_title(&title);
        settle(|| {
            !ui.list.is_mapped()
                && ui.scroll.is_mapped()
                && ui.scroll.width() > 0
                && ui.history_scroll.get().is_none()
        });
        paint(&window);
        let scroll = ui.scroll.vadjustment();
        let first = *ui.messages.borrow().first_key_value().unwrap().0;
        if first > 1 {
            ui.load_history(Some(first));
            settle(|| {
                ui.messages
                    .borrow()
                    .first_key_value()
                    .is_some_and(|(&id, _)| id < first)
                    && !ui.history_refresh.get()
                    && ui.history_scroll.get().is_none()
            });
        }
        assert!(scroll.upper() > scroll.page_size() * 3.0);
        scroll.set_value(scroll.upper() / 2.0);
        paint(&window);
        let HistoryScroll::Message { id, .. } = ui.history_position() else {
            panic!("missing scroll anchor")
        };
        assert!(id > 0 && id < 480);
        assert!(window.width() <= 360);
        assert!(ui.message_bubble(id).unwrap().width() <= ui.scroll.width());
        snapshot(&window, "pult-narrow");
        let app = window.application().unwrap();
        gtk::prelude::ActionGroupExt::activate_action(&app, "pult", None);
        settle(|| !window.has_css_class("tgrust-pult") && ui.history_scroll.get().is_none());
        paint(&window);
        assert!(
            matches!(ui.history_position(),HistoryScroll::Message{id: current,..} if current==id),
            "switching theme moved the visible message"
        );
        snapshot(&window, "default-narrow");
        gtk::prelude::ActionGroupExt::activate_action(&app, "pult", None);
        settle(|| window.has_css_class("tgrust-pult") && ui.history_scroll.get().is_none());
        paint(&window);
        assert!(
            matches!(ui.history_position(),HistoryScroll::Message{id: current,..} if current==id)
        );
        scroll.set_value(scroll.upper() - scroll.page_size());
        settle(|| ui.history_at_bottom());
        assert!(ui.message_bubble(480).is_some());
        window.close();
    });
}

fn capture_dialog(window: &adw::ApplicationWindow, name: &str) {
    settle(|| {
        window
            .visible_dialog()
            .is_some_and(|d| d.is_mapped() && d.width() > 0)
    });
    let dialog = window.visible_dialog().unwrap();
    paint(window);
    assert!(dialog.width() <= window.width());
    snapshot(window, name);
    dialog.close();
    settle(|| window.visible_dialog().is_none() && dialog.root().is_none());
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn pult_context_menus_profiles_and_preferences() {
    gtk::test_synced(|| {
        let (window, ui, _) = scene_at_width("io.github.skae798.tgrust.PultPanels", 1050);
        gtk::Settings::default()
            .unwrap()
            .set_gtk_enable_animations(false);
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceLight);
        ui.show_chat(1, None);
        settle(|| ui.list.is_mapped() && ui.message_bubble(83).is_some_and(|w| w.width() > 0));
        toggle(&window);
        let menu = super::menu_tests::menu(&window, "Меню приложения (F10)").unwrap();
        menu.popup();
        let popup = menu.popover().unwrap();
        settle(|| popup.is_mapped() && popup.width() > 0);
        find_button(&popup, "Настройки").unwrap().emit_clicked();
        assert!(find_button(&popup, "Тема «Пульт»").unwrap().grab_focus());
        paint(&window);
        snapshot(&popup, "pult-app-menu");
        popup.popdown();
        settle(|| !popup.is_mapped());
        let row = ui.list.selected_row().unwrap();
        ui.open_chat_menu(&row, 1, 8., 8.);
        settle(|| ui.chat_menu.is_mapped() && ui.chat_menu.width() > 0);
        paint(&window);
        snapshot(&ui.chat_menu, "pult-chat-menu");
        ui.chat_menu.popdown();
        settle(|| !ui.chat_menu.is_mapped());
        let bubble = ui
            .message_bubble(83)
            .unwrap()
            .downcast::<gtk::Box>()
            .unwrap();
        ui.open_message_menu(&bubble, 1, 83, 8., 8.);
        settle(|| ui.message_menu.is_mapped() && ui.message_menu.width() > 0);
        paint(&window);
        snapshot(&ui.message_menu, "pult-message-menu");
        ui.message_menu.popdown();
        settle(|| !ui.message_menu.is_mapped());
        ui.open_profile(10);
        capture_dialog(&window, "pult-profile");
        ui.open_own_profile();
        capture_dialog(&window, "pult-own");
        ui.open_privacy();
        settle(|| {
            window
                .visible_dialog()
                .is_some_and(|dialog| dialog.is_mapped())
        });
        let dialog = window.visible_dialog().unwrap();
        let app = window.application().unwrap();
        gtk::prelude::ActionGroupExt::activate_action(&app, "pult", None);
        paint(&window);
        assert!(!window.has_css_class("tgrust-pult"));
        assert!(dialog.is_mapped());
        gtk::prelude::ActionGroupExt::activate_action(&app, "pult", None);
        assert!(window.has_css_class("tgrust-pult"));
        capture_dialog(&window, "pult-privacy");
        ui.open_proxy();
        capture_dialog(&window, "pult-proxy");
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn pult_viewer_follows_application_while_open() {
    gtk::test_synced(|| {
        let (window, ui, _) = scene_at_width("io.github.skae798.tgrust.PultViewer", 360);
        gtk::Settings::default()
            .unwrap()
            .set_gtk_enable_animations(false);
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceLight);
        ui.show_chat(1, None);
        settle(|| ui.message_bubble(84).is_some());
        let app = window.application().unwrap();
        let change = || gtk::prelude::ActionGroupExt::activate_action(&app, "pult", None);
        ui.open_photo_preview(1, 84);
        let viewer = ui.media_viewer.upgrade().unwrap();
        settle(|| viewer.is_mapped() && viewer.width() > 0);
        assert!(!viewer.has_css_class("tgrust-pult"));
        let size = viewer.default_size();
        change();
        settle(|| viewer.has_css_class("tgrust-pult"));
        paint(&window);
        snapshot(&viewer, "pult-photo");
        assert_eq!(viewer.default_size(), size);
        change();
        assert!(!viewer.has_css_class("tgrust-pult"));
        viewer.close();
        change();
        ui.open_proxy();
        capture_dialog(&window, "pult-narrow-proxy");
        ui.open_profile(10);
        capture_dialog(&window, "pult-narrow-profile");
        ui.show_chat(5, None);
        settle(|| ui.message_bubble(2).is_some());
        let video = ui.messages.borrow()[&2].playback.unwrap();
        ui.open_playback(5, 2, video);
        let player = ui.media_viewer.upgrade().unwrap();
        settle(|| player.is_mapped() && player.width() > 0);
        assert!(player.has_css_class("tgrust-pult"));
        fn playing(widget: &gtk::Widget) -> bool {
            if widget.has_css_class("playback-controls") && widget.is_mapped() {
                return true;
            }
            std::iter::successors(widget.first_child(), |w| w.next_sibling()).any(|w| playing(&w))
        }
        settle(|| playing(player.upcast_ref()));
        paint(&window);
        snapshot(&player, "pult-video");
        player.close();
        window.close();
    });
}

#[cfg(windows)]
#[test]
#[ignore = "requires an isolated graphical display"]
fn pult_alerts_and_poll_cards() {
    gtk::test_synced(|| {
        let (window, ui, _) = scene_at_width("io.github.skae798.tgrust.PultAlerts", 360);
        gtk::Settings::default()
            .unwrap()
            .set_gtk_enable_animations(false);
        toggle(&window);
        ui.show_chat(6, None);
        settle(|| ui.history_scroll.get().is_none() && !ui.root.is_transition_running());
        paint(&window);
        snapshot(&window, "pult-poll");
        ui.show_chat(7, None);
        ui.input.buffer().set_text("/");
        paint(&window);
        snapshot(&window, "pult-bot");
        ui.accounts.alerts.preferences(&window);
        paint(&window);
        snapshot(&window, "pult-audio");
        let chooser = || {
            super::menu_tests::widgets(&window.visible_dialog().unwrap())
                .into_iter()
                .find(|w| w.widget_name() == "alert-corner")
                .unwrap()
                .downcast::<adw::ComboRow>()
                .unwrap()
        };
        assert_eq!(chooser().selected(), 3);
        chooser().set_selected(1);
        super::menu_tests::widgets(&window.visible_dialog().unwrap())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Button>().ok())
            .find(|b| b.label().as_deref() == Some("Проверить уведомление"))
            .unwrap()
            .emit_clicked();
        let popup = gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Window>().ok())
            .find(|w| w.widget_name() == "alert-sample")
            .unwrap();
        settle(|| popup.is_mapped() && popup.width() > 0);
        paint(&window);
        paint(&window);
        assert_top_right(&window, &popup);
        popup.destroy();
        chooser().set_selected(0);
        super::menu_tests::widgets(&window.visible_dialog().unwrap())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Button>().ok())
            .find(|b| b.label().as_deref() == Some("Сохранить"))
            .unwrap()
            .emit_clicked();
        settle(|| window.visible_dialog().is_none());
        ui.accounts.alerts.preferences(&window);
        paint(&window);
        assert_eq!(chooser().selected(), 0);
        window.visible_dialog().unwrap().force_close();
        settle(|| window.visible_dialog().is_none());
        let content = crate::model::NoticeContent {
            sender: "Анна Соколова".into(),
            avatar: None,
            preview: "Готово! Встречаемся в 18:30 у входа в парк 🌿".into(),
        };
        let (card, _, _, _) = crate::alerts::banner("Дизайн-команда · Демо", &content, true, true);
        card.set_visible(true);
        settle(|| card.is_mapped() && card.width() > 0);
        paint(&window);
        snapshot(&card, "pult-notice");
        assert!(card.width() <= 360);
        card.destroy();
        let (private, _, _, actions) =
            crate::alerts::banner("Дизайн-команда · Демо", &content, false, true);
        assert_eq!(
            actions.avatar.text().as_deref(),
            Some(content.sender.as_str())
        );
        let labels: Vec<_> = super::menu_tests::widgets(&private)
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Label>().ok().map(|l| l.text()))
            .collect();
        assert!(labels.iter().any(|l| l == "Новое сообщение"));
        assert!(!labels.iter().any(|l| l.contains("Встречаемся")));
        private.destroy();
        window.close();
    });
}

#[cfg(windows)]
#[test]
#[ignore = "requires an isolated graphical display"]
fn pult_notice_actions_preserve_draft_and_newer_messages() {
    gtk::test_synced(|| {
        let (window, ui, _) = scene_at_width("io.github.skae798.tgrust.ReplyNotice", 360);
        toggle(&window);
        let draft = "Черновик другого чата";
        ui.input.buffer().set_text(draft);
        let target = Conversation::from(1);
        let mut messages = demo::history(1);
        let template = messages[0].clone();
        for id in [251, 252] {
            messages.push(Message {
                id,
                outgoing: false,
                self_authored: false,
                ..template.clone()
            });
        }
        ui.demo_messages.borrow_mut().insert(1, messages);
        {
            let mut chats = ui.chats.borrow_mut();
            let chat = chats.iter_mut().find(|c| c.id == 1).unwrap();
            chat.unread = 2;
            chat.last_message_id = 252;
            chat.read_inbox_max_id = 250;
        }
        let content = crate::model::NoticeContent {
            sender: "Анна Соколова".into(),
            avatar: None,
            preview: "До встречи!".into(),
        };
        let (card, _, _, actions) =
            crate::alerts::banner("Дизайн-команда · Демо", &content, true, true);
        ui.bind_notice(&actions, target, 251, "Анна · Дизайн-команда · Демо".into());
        actions.read.emit_clicked();
        assert_eq!(ui.chat_view(1).unwrap().unread, 1);
        assert_eq!(ui.chat_view(1).unwrap().read_inbox_max_id, 251);
        actions.reply.emit_clicked();
        let dialog = gtk::Window::list_toplevels()
            .into_iter()
            .find(|w| w.has_css_class("quick-reply"))
            .unwrap();
        settle(|| dialog.is_mapped() && dialog.width() > 0);
        let entry = super::menu_tests::widgets(&dialog)
            .into_iter()
            .find_map(|w| w.downcast::<gtk::Entry>().ok())
            .unwrap();
        entry.set_text("Буду в 18:30");
        paint(&window);
        snapshot(&dialog, "pult-quick-reply");
        entry.emit_activate();
        assert_eq!(ui.composer_text().as_str(), draft);
        assert_eq!(ui.conversation(), Some(7.into()));
        let history = ui.demo_messages.borrow();
        let replies: Vec<_> = history[&1]
            .iter()
            .filter(|m| m.reply_to == Some(251))
            .collect();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].text, "Буду в 18:30");
        drop(history);
        card.destroy();
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn pult_attachment_progress_stays_in_its_row_and_chat() {
    gtk::test_synced(|| {
        let (window, ui, _) = scene_at_width("io.github.skae798.tgrust.PultUpload", 360);
        gtk::Settings::default()
            .unwrap()
            .set_gtk_enable_animations(false);
        toggle(&window);
        ui.show_chat(1, None);
        settle(|| ui.history_scroll.get().is_none() && ui.input.is_mapped());
        let target = Conversation::from(1);
        for count in [1, 2] {
            let files = (0..count)
                .map(|i| {
                    crate::uploads::fixture(
                        &format!("Макет-проекта-номер-{i}.txt"),
                        UploadKind::File,
                        if i == 0 { b"abcd" } else { b"abcdefgh" },
                    )
                })
                .collect::<Vec<_>>();
            ui.uploads.borrow_mut().insert(target, files);
            ui.input.buffer().set_text("Подпись к документам");
            ui.update_send_button();
            let (finish, wait) = oneshot::channel();
            let mut reporter = None;
            ui.is_demo.set(false);
            ui.send_message_with(|request, progress| {
                assert_eq!(request.target, target);
                reporter = progress;
                async move {
                    wait.await?;
                    Ok(Vec::new())
                }
            });
            ui.is_demo.set(true);
            let reporter = reporter.unwrap();
            let total = if count == 1 { 4 } else { 12 };
            reporter.send_replace(total / 2);
            settle(|| ui.upload_meter.is_mapped() && ui.upload_meter.fraction() == 0.5);
            paint(&window);
            let meter = ui.upload_meter.compute_bounds(&window).unwrap();
            let history = ui.scroll.compute_bounds(&window).unwrap();
            let editor = ui.input.compute_bounds(&window).unwrap();
            assert!(
                history.y() + history.height() <= meter.y()
                    && meter.y() + meter.height() <= editor.y()
            );
            assert!(window.width() <= 360 && !ui.remove_upload.is_sensitive());
            if count == 2 {
                assert!(ui.upload_meter.text().unwrap().contains("2 из 2"));
                snapshot(&window, "pult-upload");
                ui.show_chat(7, None);
                assert!(!ui.upload_meter.is_visible());
                ui.show_chat(1, None);
                settle(|| ui.upload_meter.is_mapped());
                assert_eq!(ui.upload_meter.fraction(), 0.5);
            }
            reporter.send_replace(total);
            settle(|| ui.upload_meter.fraction() == 1.);
            assert!(ui.upload_meter.text().unwrap().contains("подтверждения"));
            finish.send(()).unwrap();
            settle(|| !ui.sending.get() && !ui.upload_meter.is_visible());
            assert!(ui.remove_upload.is_sensitive());
        }
        window.close();
    });
}

#[cfg(windows)]
fn assert_top_right(parent: &adw::ApplicationWindow, popup: &gtk::Window) {
    use std::ffi::c_void;
    #[repr(C)]
    #[derive(Default)]
    struct MonitorInfo {
        size: u32,
        monitor: [i32; 4],
        work: [i32; 4],
        flags: u32,
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetWindowRect(hwnd: *mut c_void, rect: *mut i32) -> i32;
        fn MonitorFromWindow(hwnd: *mut c_void, flags: u32) -> *mut c_void;
        fn GetMonitorInfoW(monitor: *mut c_void, info: *mut MonitorInfo) -> i32;
    }
    let mut info = MonitorInfo {
        size: std::mem::size_of::<MonitorInfo>() as u32,
        ..Default::default()
    };
    let mut rect = [0; 4];
    unsafe {
        let monitor = MonitorFromWindow(crate::alerts::handle(parent), 1);
        assert_ne!(GetMonitorInfoW(monitor, &mut info), 0);
        assert_ne!(
            GetWindowRect(crate::alerts::handle(popup), rect.as_mut_ptr()),
            0
        );
    }
    assert_eq!(
        (info.work[2] - rect[2], rect[1] - info.work[1]),
        (16, 16),
        "popup {rect:?}, work {:?}",
        info.work
    );
}

#[cfg(windows)]
#[test]
#[ignore = "requires an isolated display"]
fn notice_does_not_take_native_or_gtk_focus() {
    gtk::test_synced(|| {
        use std::ffi::c_void;
        unsafe extern "system" {
            fn GetActiveWindow() -> *mut c_void;
            fn GetFocus() -> *mut c_void;
        }
        let (window, ui, _) = scene_at_width("io.github.skae798.tgrust.FocusNotice", 360);
        toggle(&window);
        ui.input.buffer().set_text("Пишу сообщение");
        ui.input.grab_focus();
        paint(&window);
        let owner = crate::alerts::handle(&window);
        let target = ui.conversation();
        assert!(!owner.is_null());
        assert_eq!(unsafe { GetFocus() }, owner);
        let content = crate::model::NoticeContent {
            sender: "Демо".into(),
            avatar: None,
            preview: "Привет ☺️".into(),
        };
        for corner in 0..4 {
            let (card, open, _, actions) = crate::alerts::banner("Тест", &content, true, true);
            let activated = Rc::new(Cell::new(false));
            card.connect_is_active_notify(glib::clone!(
                #[strong]
                activated,
                move |w| {
                    if w.is_active() {
                        activated.set(true);
                    }
                }
            ));
            crate::alerts::show_banner(&card, &window, corner);
            settle(|| card.is_mapped() && card.width() > 0);
            paint(&window);
            paint(&window);
            assert!(!activated.get());
            assert_eq!(unsafe { GetActiveWindow() }, owner);
            assert_eq!(unsafe { GetFocus() }, owner);
            assert!(ui.input.has_focus());
            assert!(gtk::prelude::GtkWindowExt::focus(&card).is_none());
            assert!(!open.grab_focus());
            assert!(actions.reply.is_sensitive());
            assert_eq!(ui.conversation(), target);
            assert_eq!(ui.composer_text(), "Пишу сообщение");
            assert_eq!(
                card.pango_context().font_map(),
                window.pango_context().font_map()
            );
            card.destroy();
        }
        window.close();
    });
}
