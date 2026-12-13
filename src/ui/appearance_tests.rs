use super::bot_tests::{scene_at_width, settle};
use super::menu_tests::{find_button, snapshot};
use super::*;

fn paint(window: &adw::ApplicationWindow) {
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
            assert!(mark.is_mapped() && mark.width() > 0);
        }
        snapshot(&window, "pult-receipts");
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
        let (private, _, _, avatar) =
            crate::alerts::banner("Дизайн-команда · Демо", &content, false, true);
        assert_eq!(avatar.text().as_deref(), Some(content.sender.as_str()));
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
