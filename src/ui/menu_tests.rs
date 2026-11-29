use super::*;

#[track_caller]
fn settle(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !ready() && Instant::now() < deadline {
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(ready(), "Menu did not settle");
}

fn widgets(root: &impl IsA<gtk::Widget>) -> Vec<gtk::Widget> {
    fn visit(widget: &gtk::Widget, result: &mut Vec<gtk::Widget>) {
        result.push(widget.clone());
        let mut child = widget.first_child();
        while let Some(widget) = child {
            visit(&widget, result);
            child = widget.next_sibling();
        }
    }
    let mut result = Vec::new();
    visit(root.as_ref(), &mut result);
    result
}

fn find_button(root: &impl IsA<gtk::Widget>, label: &str) -> Option<gtk::Button> {
    widgets(root)
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
        .find(|button| {
            button.tooltip_text().as_deref() == Some(label)
                || widgets(button).into_iter().any(|widget| {
                    widget
                        .downcast::<gtk::Label>()
                        .is_ok_and(|text| text.text() == label)
                })
        })
}

fn button(root: &impl IsA<gtk::Widget>, label: &str) -> gtk::Button {
    find_button(root, label).unwrap_or_else(|| panic!("Missing action: {label}"))
}

fn menu(root: &impl IsA<gtk::Widget>, label: &str) -> Option<gtk::MenuButton> {
    widgets(root)
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::MenuButton>().ok())
        .find(|button| button.tooltip_text().as_deref() == Some(label))
}

fn press(popover: &gtk::Popover, key: gtk::gdk::Key) {
    let controller = popover
        .observe_controllers()
        .iter::<glib::Object>()
        .filter_map(|controller| controller.ok()?.downcast::<gtk::EventControllerKey>().ok())
        .find(|controller| controller.name().as_deref() == Some("action-menu-navigation"))
        .expect("Missing menu keyboard navigation");
    assert!(controller.emit_by_name::<bool>(
        "key-pressed",
        &[&key, &0u32, &gtk::gdk::ModifierType::empty()]
    ));
}

fn snapshot(widget: &impl IsA<gtk::Widget>, name: &str) {
    let Ok(directory) = std::env::var("TGRUST_UI_SCREENSHOT_DIR") else {
        return;
    };
    let widget = widget.as_ref();
    let paintable = gtk::WidgetPaintable::new(Some(widget));
    let deadline = Instant::now() + Duration::from_secs(2);
    let node = loop {
        let snapshot = gtk::Snapshot::new();
        paintable.snapshot(
            &snapshot,
            f64::from(widget.width()),
            f64::from(widget.height()),
        );
        if let Some(node) = snapshot.to_node() {
            break node;
        }
        assert!(Instant::now() < deadline, "Empty UI snapshot");
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(10));
    };
    let renderer = widget.native().unwrap().renderer().unwrap();
    let texture = renderer.render_texture(
        &node,
        Some(&gtk::graphene::Rect::new(
            0.0,
            0.0,
            widget.width() as f32,
            widget.height() as f32,
        )),
    );
    texture
        .save_to_png(std::path::Path::new(&directory).join(format!("{name}.png")))
        .unwrap();
}

#[test]
#[ignore = "requires a graphical display"]
fn profile_and_member_menus_keep_actions_readable_and_keyboard_accessible() {
    gtk::test_synced(|| {
        let app = crate::application(true);
        app.set_application_id(Some("io.github.skae798.tgrust.ProfileMenuTest"));
        app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
        app.register(None::<&gtk::gio::Cancellable>).unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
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
        window.set_default_size(360, 720);
        ui.show_chat(1, None);
        settle(|| ui.input.is_mapped() && window.width() > 0);
        assert!(window.width() <= 360);
        ui.open_chat_profile();
        let profile = ui.profile_dialog.upgrade().unwrap();
        settle(|| menu(&profile, "Действия группы").is_some_and(|menu| menu.is_visible()));
        let actions = menu(&profile, "Действия группы").unwrap();
        settle(|| actions.is_mapped() && actions.width() > 0);
        assert!(actions.grab_focus());
        assert!(actions.activate());
        let popover = actions.popover().unwrap();
        settle(|| popover.is_mapped() && popover.width() > 0);
        assert!(popover.width() <= window.width());
        let theme = gtk::IconTheme::for_display(&gtk::prelude::WidgetExt::display(&window));
        for image in widgets(&popover)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Image>().ok())
        {
            assert!(
                theme.has_icon(&image.icon_name().unwrap()),
                "Missing symbolic icon"
            );
        }
        snapshot(&window, "profile-group");
        snapshot(&popover, "profile-group-menu");
        let edit = button(&popover, "Изменить группу");
        assert!(edit.grab_focus());
        press(&popover, gtk::gdk::Key::Down);
        assert_eq!(
            gtk::prelude::RootExt::focus(&window),
            Some(button(&popover, "Пригласительные ссылки").upcast())
        );
        press(&popover, gtk::gdk::Key::End);
        assert_eq!(
            gtk::prelude::RootExt::focus(&window),
            Some(button(&popover, "Разрешения группы").upcast())
        );
        press(&popover, gtk::gdk::Key::Home);
        assert_eq!(
            gtk::prelude::RootExt::focus(&window),
            Some(edit.clone().upcast())
        );
        assert!(edit.activate());
        settle(|| {
            window
                .visible_dialog()
                .is_some_and(|dialog| dialog != profile)
        });
        assert!(!popover.is_visible());
        window.visible_dialog().unwrap().close();
        settle(|| window.visible_dialog() == Some(profile.clone()));
        let members = button(&profile, "Участники");
        let member_row = members.ancestor(adw::ActionRow::static_type()).unwrap();
        assert!(member_row.activate());
        settle(|| {
            window
                .visible_dialog()
                .is_some_and(|dialog| dialog != profile)
        });
        let member_dialog = window.visible_dialog().unwrap();
        settle(|| {
            widgets(&member_dialog)
                .into_iter()
                .filter_map(|widget| widget.downcast::<gtk::MenuButton>().ok())
                .any(|menu| {
                    menu.tooltip_text()
                        .is_some_and(|label| label.starts_with("Действия — "))
                })
        });
        let member_menu = widgets(&member_dialog)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::MenuButton>().ok())
            .find(|menu| {
                menu.popover()
                    .is_some_and(|popover| find_button(&popover, "Исключить").is_some())
            })
            .unwrap();
        member_menu.popup();
        let member_popover = member_menu.popover().unwrap();
        settle(|| member_popover.is_mapped() && member_popover.width() > 0);
        assert!(member_popover.width() <= window.width());
        snapshot(&window, "group-members");
        snapshot(&member_popover, "group-member-menu");
        let remove = button(&member_popover, "Исключить");
        assert!(remove.grab_focus());
        assert!(remove.activate());
        settle(|| {
            window
                .visible_dialog()
                .is_some_and(|dialog| dialog != member_dialog)
        });
        let confirmation = window
            .visible_dialog()
            .unwrap()
            .downcast::<adw::AlertDialog>()
            .unwrap();
        assert_eq!(confirmation.default_response().as_deref(), Some("cancel"));
        let cancel = confirmation
            .default_widget()
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        assert_eq!(cancel.label().as_deref(), Some("Отмена"));
        settle(|| cancel.is_mapped() && cancel.width() > 0);
        assert!(cancel.grab_focus());
        assert!(cancel.activate());
        settle(|| window.visible_dialog() == Some(member_dialog.clone()));
        member_dialog.close();
        settle(|| window.visible_dialog() == Some(profile.clone()));
        profile.close();
        settle(|| window.visible_dialog().is_none() && profile.root().is_none());
        assert!(
            !ui.chat_dialog_open(),
            "A retained closed dialog blocked the next profile"
        );
        // Opening another chat's profile does not consume the active draft.
        ui.input.buffer().set_text("Сохранить черновик");
        ui.split.set_show_content(false);
        ui.archive.set_active(true);
        let channel_row = widgets(&ui.list)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::ListBoxRow>().ok())
            .find(|row| row.widget_name() == "3")
            .unwrap();
        settle(|| channel_row.is_mapped());
        assert!(channel_row.grab_focus());
        ui.open_chat_menu(&channel_row, 3, 2.0, 2.0);
        settle(|| ui.chat_menu.is_mapped());
        let open_profile = button(&ui.chat_menu, "Открыть профиль");
        press(&ui.chat_menu, gtk::gdk::Key::Home);
        assert_eq!(
            gtk::prelude::RootExt::focus(&window),
            Some(open_profile.clone().upcast())
        );
        assert!(open_profile.activate());
        settle(|| {
            ui.profile_dialog
                .upgrade()
                .is_some_and(|dialog| dialog != profile && dialog.is_visible())
        });
        let channel = ui.profile_dialog.upgrade().unwrap();
        settle(|| menu(&channel, "Действия канала").is_some_and(|menu| menu.is_visible()));
        let channel_menu = menu(&channel, "Действия канала").unwrap();
        settle(|| channel_menu.is_mapped() && channel_menu.width() > 0);
        channel_menu.popup();
        let channel_popover = channel_menu.popover().unwrap();
        settle(|| channel_popover.is_mapped() && channel_popover.width() > 0);
        for label in [
            "Публичные адреса",
            "Недавние действия",
            "Пригласительные ссылки",
            "Заявки на вступление",
            "Заблокировать",
        ] {
            let action = button(&channel_popover, label);
            assert!(action.is_sensitive());
        }
        snapshot(&channel_popover, "profile-channel-menu");
        assert_eq!(ui.selection.get(), Some(1));
        assert_eq!(editor_text(&ui.input.buffer()).text, "Сохранить черновик");
        channel.close();
        settle(|| window.visible_dialog().is_none() && channel.root().is_none());
        settle(|| gtk::prelude::RootExt::focus(&window) == Some(channel_row.clone().upcast()));
        ui.open_profile(2);
        let own = ui.profile_dialog.upgrade().unwrap();
        settle(|| menu(&own, "Действия профиля").is_some_and(|menu| menu.is_mapped()));
        menu(&own, "Действия профиля").unwrap().popup();
        let own_popover = menu(&own, "Действия профиля").unwrap().popover().unwrap();
        settle(|| own_popover.is_mapped());
        assert!(button(&own_popover, "Редактировать профиль").is_sensitive());
        assert!(find_button(&own_popover, "Заблокировать").is_none());
        assert!(find_button(&own_popover, "Разрешения группы").is_none());
        own.close();
        settle(|| window.visible_dialog().is_none() && own.root().is_none());
        ui.open_profile(7);
        let bot = ui.profile_dialog.upgrade().unwrap();
        let command = demo::peer_profile(7).unwrap().bot_commands[0].name.clone();
        settle(|| find_button(&bot, &command).is_some());
        button(&bot, &command).emit_clicked();
        settle(|| ui.selection.get() == Some(7) && editor_text(&ui.input.buffer()).text == command);
        ui.show_chat(1, None);
        assert_eq!(editor_text(&ui.input.buffer()).text, "Сохранить черновик");
        window.close();
    });
}

#[test]
#[ignore = "requires a graphical display"]
fn application_menu_groups_actions_and_preserves_safe_keyboard_navigation() {
    gtk::test_synced(|| {
        let app = crate::application(true);
        app.set_application_id(Some("io.github.skae798.tgrust.ApplicationMenuTest"));
        app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
        app.register(None::<&gtk::gio::Cancellable>).unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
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
        window.set_default_size(360, 720);
        ui.split.set_show_content(false);
        let app_menu = menu(&window, "Меню приложения (F10)").unwrap();
        settle(|| app_menu.is_mapped() && app_menu.width() > 0);
        assert!(app_menu.grab_focus());
        assert!(app_menu.activate());
        let popover = app_menu.popover().unwrap();
        settle(|| popover.is_mapped() && popover.width() > 0);
        assert!(popover.width() <= window.width());
        let theme = gtk::IconTheme::for_display(&gtk::prelude::WidgetExt::display(&window));
        for image in widgets(&popover)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Image>().ok())
        {
            assert!(theme.has_icon(&image.icon_name().unwrap()));
        }
        let profile = button(&popover, "Мой профиль");
        assert_eq!(popover.default_widget(), Some(profile.clone().upcast()));
        press(&popover, gtk::gdk::Key::Home);
        assert_eq!(
            gtk::prelude::RootExt::focus(&window),
            Some(profile.clone().upcast())
        );
        press(&popover, gtk::gdk::Key::End);
        let logout = button(&popover, "Выйти из аккаунта");
        assert_eq!(
            gtk::prelude::RootExt::focus(&window),
            Some(logout.clone().upcast())
        );
        assert!(logout.has_css_class("destructive-action"));
        settle(|| {
            logout.compute_bounds(&popover).is_some_and(|bounds| {
                bounds.y() >= 0.0 && bounds.y() + bounds.height() <= popover.height() as f32
            })
        });
        snapshot(&popover, "application-menu");
        press(&popover, gtk::gdk::Key::Home);
        assert!(profile.activate());
        settle(|| window.visible_dialog().is_some());
        assert!(!popover.is_visible());
        let dialog = window.visible_dialog().unwrap();
        assert_eq!(dialog.title(), "Мой профиль");
        dialog.close();
        settle(|| dialog.root().is_none());
        app_menu.popup();
        settle(|| popover.is_mapped());
        let devices = button(&popover, "Устройства");
        assert!(devices.grab_focus());
        assert!(devices.activate());
        settle(|| {
            ui.devices_dialog
                .upgrade()
                .is_some_and(|dialog| dialog.root().is_some())
        });
        assert!(!popover.is_visible());
        let devices = ui.devices_dialog.upgrade().unwrap();
        assert_eq!(devices.title(), "Устройства");
        devices.close();
        window.close();
    });
}
