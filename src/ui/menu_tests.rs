use super::*;

#[test]
#[ignore = "requires a graphical display"]
fn chat_search_keyboard_opens_current_results_and_preserves_drafts() {
    gtk::test_synced(|| {
        let app = crate::application(true);
        app.set_application_id(Some("io.github.skae798.tgrust.ChatSearchKeyboardTest"));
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
        settle(|| ui.input.is_mapped() && ui.loaded.get());
        ui.input.buffer().set_text("Черновик команды");
        assert!(ui.input.grab_focus());
        assert!(gtk::prelude::WidgetExt::activate_action(&window, "win.find-chat", None).is_ok());
        settle(|| {
            gtk::prelude::RootExt::focus(&window).is_some_and(|focus| focus.is_ancestor(&ui.filter))
        });
        assert!(window.width() <= 360);
        assert!(!ui.split.shows_content());
        assert_eq!(app.accels_for_action("win.find-chat"), ["<Control>l"]);

        ui.filter.set_text("Демо");
        let navigation = ui
            .filter
            .observe_controllers()
            .iter::<glib::Object>()
            .filter_map(|controller| controller.ok()?.downcast::<gtk::EventControllerKey>().ok())
            .find(|controller| controller.name().as_deref() == Some("chat-search-navigation"))
            .unwrap();
        assert!(!navigation.emit_by_name::<bool>(
            "key-pressed",
            &[
                &gtk::gdk::Key::Down,
                &0u32,
                &gtk::gdk::ModifierType::SHIFT_MASK,
            ]
        ));
        assert!(navigation.emit_by_name::<bool>(
            "key-pressed",
            &[
                &gtk::gdk::Key::Down,
                &0u32,
                &gtk::gdk::ModifierType::LOCK_MASK,
            ]
        ));
        let first = ui.list.row_at_index(0).unwrap();
        assert_eq!(
            gtk::prelude::RootExt::focus(&window),
            Some(first.clone().upcast())
        );
        assert_eq!(ui.selection.get(), Some(1), "Down opened a chat");
        // The pending search-changed signal must preserve the focused row.
        let until = Instant::now() + Duration::from_millis(250);
        while Instant::now() < until {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            gtk::prelude::RootExt::focus(&window).unwrap().widget_name(),
            first.widget_name()
        );
        gtk::prelude::WidgetExt::activate_action(&window, "win.find-chat", None).unwrap();

        // Enter must use the new text, even before SearchEntry's debounce fires.
        ui.filter.set_text("Избранное");
        ui.filter.emit_by_name::<()>("activate", &[]);
        let saved = demo::chats()
            .into_iter()
            .find(|chat| chat.saved_messages)
            .unwrap()
            .id;
        settle(|| ui.selection.get() == Some(saved) && ui.input.is_mapped() && ui.loaded.get());
        ui.input.buffer().set_text("Черновик избранного");
        gtk::prelude::WidgetExt::activate_action(&window, "win.find-chat", None).unwrap();
        settle(|| ui.filter.is_mapped());
        ui.filter.set_text("нет такого вымышленного чата");
        ui.filter.emit_by_name::<()>("activate", &[]);
        assert_eq!(ui.selection.get(), Some(saved));
        assert!(!ui.split.shows_content());
        assert_eq!(editor_text(&ui.input.buffer()).text, "Черновик избранного");

        ui.filter.set_text("Новости проекта");
        ui.filter.emit_by_name::<()>("activate", &[]);
        assert_eq!(
            ui.selection.get(),
            Some(saved),
            "Search escaped the archive filter"
        );
        ui.archive.set_active(true);
        ui.filter.emit_by_name::<()>("activate", &[]);
        settle(|| ui.selection.get() == Some(3) && ui.input.is_mapped());
        gtk::prelude::WidgetExt::activate_action(&window, "win.find-chat", None).unwrap();
        settle(|| ui.filter.is_mapped());
        ui.archive.set_active(false);

        ui.filter.emit_by_name::<()>("stop-search", &[]);
        assert!(ui.filter.text().is_empty());
        ui.filter.set_text("Дизайн-команда");
        ui.filter.emit_by_name::<()>("activate", &[]);
        settle(|| ui.selection.get() == Some(1) && ui.input.is_mapped() && ui.loaded.get());
        assert_eq!(editor_text(&ui.input.buffer()).text, "Черновик команды");
        window.set_default_size(1050, 720);
        settle(|| !ui.split.is_collapsed());
        gtk::prelude::WidgetExt::activate_action(&window, "win.find-chat", None).unwrap();
        settle(|| {
            gtk::prelude::RootExt::focus(&window).is_some_and(|focus| focus.is_ancestor(&ui.filter))
        });
        ui.filter.set_text("Избранное");
        ui.filter.emit_by_name::<()>("activate", &[]);
        settle(|| ui.selection.get() == Some(saved) && ui.loaded.get());
        assert_eq!(editor_text(&ui.input.buffer()).text, "Черновик избранного");
        ui.open_chat_profile();
        let dialog = window.visible_dialog().unwrap();
        gtk::prelude::WidgetExt::activate_action(&window, "win.find-chat", None).unwrap();
        assert!(
            ui.split.shows_content(),
            "Shortcut navigated behind a modal dialog"
        );
        dialog.close();
        settle(|| window.visible_dialog().is_none());
        ui.root.set_visible_child_name("login");
        gtk::prelude::WidgetExt::activate_action(&window, "win.find-chat", None).unwrap();
        assert_eq!(ui.root.visible_child_name().as_deref(), Some("login"));
        crate::test_windows::close_application_window(&window);
    });
}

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

pub(super) fn find_button(root: &impl IsA<gtk::Widget>, label: &str) -> Option<gtk::Button> {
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

#[track_caller]
pub(super) fn snapshot(widget: &impl IsA<gtk::Widget>, name: &str) {
    let Ok(directory) = std::env::var("TGRUST_UI_SCREENSHOT_DIR") else {
        return;
    };
    let widget = widget.as_ref();
    let paintable = gtk::WidgetPaintable::new(Some(widget));
    let deadline = Instant::now() + Duration::from_secs(2);
    let node = loop {
        assert!(widget.is_mapped(), "Snapshot source became unmapped");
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
        for command in demo::peer_profile(1).unwrap().bot_commands {
            assert!(
                find_button(&profile, &command.name).is_none(),
                "Commands are displayed in group information"
            );
        }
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
        let info = demo::peer_profile(7).unwrap();
        settle(|| {
            widgets(&bot).iter().any(|widget| {
                widget
                    .downcast_ref::<gtk::Label>()
                    .is_some_and(|label| label.text() == info.title)
            })
        });
        for command in &info.bot_commands {
            assert!(
                find_button(&bot, &command.name).is_none(),
                "Commands are displayed in bot information"
            );
        }
        assert!(!widgets(&bot).iter().any(|widget| {
            widget
                .downcast_ref::<adw::PreferencesGroup>()
                .is_some_and(|group| group.title().as_str() == "Команды бота")
        }));
        bot.close();
        settle(|| window.visible_dialog().is_none() && bot.root().is_none());
        assert_eq!(ui.selection.get(), Some(1));
        assert_eq!(editor_text(&ui.input.buffer()).text, "Сохранить черновик");
        ui.show_chat(7, None);
        ui.input.buffer().set_text("Черновик бота");
        settle(|| {
            ui.bot_menu_request.borrow().is_none() && !ui.bot_menu_commands.borrow().is_empty()
        });
        ui.bot_menu_button.popup();
        let commands = ui.bot_menu_button.popover().unwrap();
        settle(|| commands.is_mapped());
        let command = &info.bot_commands[0];
        let send = button(
            &commands,
            &format!("{} · {}", command.name, command.description),
        );
        assert!(send.grab_focus());
        send.emit_clicked();
        settle(|| {
            ui.bot_send_requests.borrow().is_empty()
                && ui
                    .messages
                    .borrow()
                    .values()
                    .any(|message| message.outgoing && message.text == command.name)
        });
        assert_eq!(editor_text(&ui.input.buffer()).text, "Черновик бота");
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

#[test]
#[ignore = "requires a graphical display"]
fn attachment_menu_end_opens_stickers_and_keeps_the_conversation_draft() {
    gtk::test_synced(|| {
        let app = crate::application(true);
        app.set_application_id(Some("io.github.skae798.tgrust.AttachmentMenuTest"));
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
        ui.input.buffer().set_text("Черновик для команды");
        let attach = menu(&window, "Добавить вложение").unwrap();
        settle(|| attach.is_mapped() && window.width() > 0);
        attach.popup();
        let popover = attach.popover().unwrap();
        settle(|| popover.is_mapped() && popover.width() > 0);
        assert_eq!(popover.position(), gtk::PositionType::Top);
        assert!(popover.width() <= window.width());
        press(&popover, gtk::gdk::Key::End);
        let stickers = button(&popover, "Стикеры");
        assert_eq!(
            gtk::prelude::RootExt::focus(&window),
            Some(stickers.clone().upcast())
        );
        assert!(stickers.activate());
        settle(|| window.visible_dialog().is_some());
        let dialog = window.visible_dialog().unwrap();
        assert_eq!(dialog.title(), "Стикеры");
        assert!(!popover.is_visible());
        dialog.close();
        settle(|| dialog.root().is_none());
        attach.popup();
        // Wayland configures the new popup asynchronously after mapping it.
        settle(|| popover.is_mapped() && popover.width() > 0 && popover.height() > 0);
        for (key, label) in [
            (gtk::gdk::Key::Home, "Файлы"),
            (gtk::gdk::Key::Down, "Фотографии"),
            (gtk::gdk::Key::Down, "Опрос"),
            (gtk::gdk::Key::Up, "Фотографии"),
            (gtk::gdk::Key::Home, "Файлы"),
            (gtk::gdk::Key::Up, "Стикеры"),
            (gtk::gdk::Key::Down, "Файлы"),
        ] {
            press(&popover, key);
            assert_eq!(
                gtk::prelude::RootExt::focus(&window),
                Some(button(&popover, label).upcast())
            );
        }
        let theme = gtk::IconTheme::for_display(&gtk::prelude::WidgetExt::display(&window));
        for image in widgets(&popover)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Image>().ok())
        {
            assert!(theme.has_icon(&image.icon_name().unwrap()));
        }
        snapshot(&popover, "attachment-menu");
        let poll = button(&popover, "Опрос");
        assert!(poll.activate());
        settle(|| window.visible_dialog().is_some());
        let dialog = window.visible_dialog().unwrap();
        assert_eq!(dialog.title(), "Новый опрос");
        assert!(!popover.is_visible());
        dialog.close();
        settle(|| dialog.root().is_none());
        assert_eq!(ui.selection.get(), Some(1));
        assert_eq!(editor_text(&ui.input.buffer()).text, "Черновик для команды");
        window.close();
    });
}

#[test]
#[ignore = "requires a graphical display"]
fn timed_media_can_be_saved_without_viewer_copy_or_forward_actions() {
    gtk::test_synced(|| {
        let app = crate::application(true);
        app.set_application_id(Some("io.github.skae798.tgrust.MediaMenuTest"));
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
        ui.show_chat(1, None);
        let mut sticker = ui.messages.borrow()[&86].clone();
        let original = ui.message_menu_content(1, &sticker, None).unwrap();
        assert!(
            find_button(&original, "Сохранить вложение").is_some(),
            "Demo sticker has bytes but no save action"
        );
        let photo = ui.messages.borrow()[&84].clone();
        assert!(
            find_button(
                &ui.message_menu_content(1, &photo, None).unwrap(),
                "Сохранить вложение"
            )
            .is_some(),
            "Demo photo has bytes but no save action"
        );
        // Even stale preview metadata must not turn a sticker into a separate viewer.
        sticker.photo_preview = true;
        let menu = ui.message_menu_content(1, &sticker, None).unwrap();
        assert!(
            find_button(&menu, "Открыть фото").is_none(),
            "Sticker exposed a separate photo viewer"
        );
        assert!(find_button(&menu, sticker.playback.unwrap().open_label()).is_none());
        let mut photo = ui.messages.borrow()[&84].clone();
        ui.is_demo.set(false); // Build the real-account menu; no transport is called.
        let normal = ui
            .message_menu_content(1, &photo, Some(("Synthetic".into(), false)))
            .unwrap();
        assert!(find_button(&normal, "Сохранить вложение").is_some());
        assert!(find_button(&normal, "Открыть фото").is_some());
        photo.ephemeral = true;
        let protected = ui
            .message_menu_content(1, &photo, Some(("Synthetic".into(), false)))
            .unwrap();
        assert!(
            find_button(&protected, "Сохранить вложение").is_some(),
            "Timed media must offer manual saving"
        );
        for forbidden in ["Открыть фото", "Копировать текст", "Переслать"]
        {
            assert!(
                find_button(&protected, forbidden).is_none(),
                "Ephemeral media exposed {forbidden}"
            );
        }
        window.close();
    });
}

#[test]
#[ignore = "requires a graphical display"]
fn message_menu_icons_reactions_and_safe_actions_work_in_a_narrow_window() {
    gtk::test_synced(|| {
        let app = crate::application(true);
        app.set_application_id(Some("io.github.skae798.tgrust.MessageMenuTest"));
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
        let mut message = ui.messages.borrow()[&82].clone();
        message.id = 10000;
        message.text = "Синтетическое сообщение для меню".into();
        message.reactions = vec![Reaction {
            emoji: "👀".into(),
            count: 1,
            chosen: false,
        }];
        ui.add_demo_messages(1.into(), vec![message]);
        ui.input.buffer().set_text("Новый черновик");
        let open = || {
            let bubble = ui
                .message_bubble(10000)
                .unwrap()
                .downcast::<gtk::Box>()
                .unwrap();
            settle(|| bubble.is_mapped() && bubble.width() > 0);
            ui.open_message_menu(&bubble, 1, 10000, 8.0, 8.0);
            settle(|| ui.message_menu.is_mapped() && ui.message_menu.width() > 0);
        };
        open();
        assert!(ui.message_menu.width() <= window.width());
        let theme = gtk::IconTheme::for_display(&gtk::prelude::WidgetExt::display(&window));
        for image in widgets(&ui.message_menu)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Image>().ok())
        {
            if let Some(icon) = image.icon_name() {
                assert!(theme.has_icon(&icon));
            }
        }
        let delete = button(&ui.message_menu, "Удалить");
        assert!(delete.has_css_class("destructive-action"));
        press(&ui.message_menu, gtk::gdk::Key::End);
        assert_eq!(
            gtk::prelude::RootExt::focus(&window),
            Some(delete.clone().upcast())
        );
        for _ in 0..3 {
            press(&ui.message_menu, gtk::gdk::Key::Up);
        }
        let reactions = widgets(&ui.message_menu)
            .into_iter()
            .find_map(|widget| widget.downcast::<gtk::Expander>().ok())
            .unwrap();
        assert_eq!(
            gtk::prelude::RootExt::focus(&window),
            Some(reactions.clone().upcast())
        );
        snapshot(&ui.message_menu, "message-menu");
        assert!(reactions.activate());
        settle(|| {
            reactions.is_expanded() && reactions.child().is_some_and(|child| child.is_mapped())
        });
        press(&ui.message_menu, gtk::gdk::Key::Down);
        let thumb = button(&ui.message_menu, "👍");
        assert_eq!(
            gtk::prelude::RootExt::focus(&window),
            Some(thumb.clone().upcast())
        );
        press(&ui.message_menu, gtk::gdk::Key::Right);
        assert_eq!(
            gtk::prelude::RootExt::focus(&window),
            Some(button(&ui.message_menu, "❤️").upcast())
        );
        press(&ui.message_menu, gtk::gdk::Key::Left);
        assert_eq!(
            gtk::prelude::RootExt::focus(&window),
            Some(thumb.clone().upcast())
        );
        press(&ui.message_menu, gtk::gdk::Key::Down);
        let eyes = button(&ui.message_menu, "👀");
        assert_eq!(
            gtk::prelude::RootExt::focus(&window),
            Some(eyes.clone().upcast())
        );
        press(&ui.message_menu, gtk::gdk::Key::Left);
        let last = button(&ui.message_menu, "😢");
        assert_eq!(
            gtk::prelude::RootExt::focus(&window),
            Some(last.clone().upcast())
        );
        press(&ui.message_menu, gtk::gdk::Key::Down);
        assert_eq!(
            gtk::prelude::RootExt::focus(&window),
            Some(eyes.clone().upcast())
        );
        press(&ui.message_menu, gtk::gdk::Key::Right);
        assert_eq!(
            gtk::prelude::RootExt::focus(&window),
            Some(button(&ui.message_menu, "Переслать").upcast())
        );
        assert!(thumb.grab_focus());
        assert!(ui.message_menu.height() <= 400);
        let steady = Instant::now() + Duration::from_millis(350);
        while Instant::now() < steady {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            ui.message_menu.is_mapped(),
            "Expanded reaction menu disappeared before a choice"
        );
        snapshot(&ui.message_menu, "message-reactions");
        assert!(thumb.activate());
        settle(|| {
            ui.messages.borrow()[&10000]
                .reactions
                .iter()
                .any(|reaction| reaction.emoji == "👍" && reaction.chosen)
        });
        settle(|| !ui.message_menu.is_mapped());
        open();
        let selected_reactions = widgets(&ui.message_menu)
            .into_iter()
            .find_map(|widget| widget.downcast::<gtk::Expander>().ok())
            .unwrap();
        assert!(selected_reactions.activate());
        settle(|| {
            selected_reactions.is_expanded()
                && selected_reactions
                    .child()
                    .is_some_and(|child| child.is_mapped())
        });
        assert!(
            button(&ui.message_menu, "👍")
                .downcast::<gtk::ToggleButton>()
                .unwrap()
                .is_active()
        );
        let reply = button(&ui.message_menu, "Ответить");
        assert!(reply.grab_focus());
        assert!(reply.activate());
        settle(|| {
            ui.replies
                .borrow()
                .get(&Conversation::from(1))
                .is_some_and(|reply| reply.id == 10000)
        });
        assert_eq!(editor_text(&ui.input.buffer()).text, "Новый черновик");
        open();
        let delete = button(&ui.message_menu, "Удалить");
        assert!(delete.grab_focus());
        assert!(delete.activate());
        settle(|| window.visible_dialog().is_some());
        let confirmation = window
            .visible_dialog()
            .unwrap()
            .downcast::<adw::AlertDialog>()
            .unwrap();
        assert_eq!(confirmation.default_response().as_deref(), Some("cancel"));
        let cancel = confirmation.default_widget().unwrap();
        settle(|| cancel.is_mapped() && cancel.width() > 0);
        assert!(cancel.grab_focus());
        assert!(cancel.activate());
        settle(|| confirmation.root().is_none());
        assert!(ui.messages.borrow().contains_key(&10000));
        assert_eq!(editor_text(&ui.input.buffer()).text, "Новый черновик");
        window.close();
    });
}
