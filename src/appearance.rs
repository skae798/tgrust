use adw::prelude::*;
use gtk::{gio, glib};

// Transient banners and quick replies are not GtkApplication windows and
// therefore do not receive the application window-added signal.
pub(crate) fn apply_pult(window: &impl IsA<gtk::Window>) {
    crate::pult_emoji::enable(window.as_ref());
    window.as_ref().add_css_class("tgrust-pult");
}

pub fn register(app: &adw::Application, demo: bool) {
    let directory = glib::user_config_dir().join("tgrust");
    let enabled = !cfg!(test) && crate::storage::load_pult(&directory, demo);
    let action = gio::SimpleAction::new_stateful("pult", None, &enabled.to_variant());
    // Dialogs share their parent's widget tree. Media viewers are independent
    // application windows and must pick up the same state before first paint.
    app.connect_window_added(glib::clone!(
        #[strong]
        action,
        move |_, window| {
            // GTK can call g_object_ref(NULL) when clearing a custom font map.
            // Restore this window's actual map instead, including on viewers.
            if let Some(original) = window.pango_context().font_map() {
                window.connect_css_classes_notify(move |window| {
                    if window.has_css_class("tgrust-pult") {
                        crate::pult_emoji::enable(window);
                    } else if window.font_map().is_some() {
                        window.set_font_map(Some(&original));
                    }
                });
            }
            if action.state().and_then(|value| value.get::<bool>()) == Some(true) {
                window.add_css_class("tgrust-pult");
            }
        }
    ));
    action.connect_activate(glib::clone!(
        #[weak]
        app,
        move |action, _| {
            let enabled = action.state().and_then(|v| v.get::<bool>()) != Some(true);
            action.set_state(&enabled.to_variant());
            for window in app.windows() {
                if enabled {
                    window.add_css_class("tgrust-pult");
                } else {
                    window.remove_css_class("tgrust-pult");
                }
            }
            if !cfg!(test)
                && crate::storage::save_pult(&directory, demo, enabled).is_err()
                && let Some(toasts) = app
                    .active_window()
                    .and_downcast::<adw::ApplicationWindow>()
                    .and_then(|window| window.content())
                    .and_downcast::<adw::ToastOverlay>()
            {
                toasts.add_toast(adw::Toast::new(
                    "Не удалось сохранить тему. Выбор действует до выхода.",
                ));
            }
        }
    ));
    app.add_action(&action);
}

pub fn menu_button() -> gtk::ToggleButton {
    let button = gtk::ToggleButton::builder().css_classes(["flat"]).build();
    let title = "Тема «Пульт»";
    crate::action_menu::set_button(button.upcast_ref(), title, "preferences-color-symbolic");
    button.connect_toggled(move |button| {
        let icon = if button.is_active() {
            "object-select-symbolic"
        } else {
            "preferences-color-symbolic"
        };
        crate::action_menu::set_button(button.upcast_ref(), title, icon);
    });
    button.set_action_name(Some("app.pult"));
    button
}

#[test]
fn pult_is_opt_in_and_demo_has_independent_private_settings() {
    use crate::storage::{load_pult, save_pult};
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("config");
    assert!(!load_pult(&dir, false));
    save_pult(&dir, true, true).unwrap();
    assert!(load_pult(&dir, true));
    assert!(!load_pult(&dir, false));
    save_pult(&dir, false, true).unwrap();
    assert!(load_pult(&dir, false));
    save_pult(&dir, false, false).unwrap();
    assert!(!load_pult(&dir, false));
    assert!(load_pult(&dir, true));
}
