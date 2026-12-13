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

fn toggle(window: &adw::ApplicationWindow, ui: &Ui) {
    let was = ui.split.has_css_class("tgrust-pult");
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
    settle(|| !popup.is_mapped() && ui.split.has_css_class("tgrust-pult") != was);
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
        assert!(!ui.split.has_css_class("tgrust-pult"));
        let draft = "Проверить новый макет";
        ui.input.buffer().set_text(draft);
        assert!(ui.input.grab_focus());
        paint(&window);
        snapshot(&window, "default-wide");
        toggle(&window, &ui);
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
        let (other, second) = build_window_sized(
            &app,
            Accounts::new(&app, true),
            Account::Demo(1),
            None,
            runtime,
            900,
        );
        settle(|| second.split.has_css_class("tgrust-pult"));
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
        toggle(&window, &ui);
        assert_eq!(ui.composer_text().as_str(), draft);
        toggle(&window, &ui);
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
        toggle(&window, &ui);
        assert!(window.width() <= 360);
        snapshot(&window, "pult-sidebar");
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
        settle(|| !ui.split.has_css_class("tgrust-pult") && ui.history_scroll.get().is_none());
        paint(&window);
        assert!(
            matches!(ui.history_position(),HistoryScroll::Message{id: current,..} if current==id),
            "switching theme moved the visible message"
        );
        snapshot(&window, "default-narrow");
        gtk::prelude::ActionGroupExt::activate_action(&app, "pult", None);
        settle(|| ui.split.has_css_class("tgrust-pult") && ui.history_scroll.get().is_none());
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
