use adw::prelude::*;
use gtk::{gio, glib};

pub fn register(app: &adw::Application, demo: bool) {
    let directory = glib::user_config_dir().join("tgrust");
    let enabled = !cfg!(test) && crate::storage::load_pult(&directory, demo);
    let action = gio::SimpleAction::new_stateful("pult", None, &enabled.to_variant());
    action.connect_activate(glib::clone!(
        #[weak]
        app,
        move |action, _| {
            let enabled = action.state().and_then(|v| v.get::<bool>()) != Some(true);
            action.set_state(&enabled.to_variant());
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

pub fn menu_button(split: &adw::NavigationSplitView) -> gtk::ToggleButton {
    let button = gtk::ToggleButton::builder().css_classes(["flat"]).build();
    let title = "Тема «Пульт»";
    crate::action_menu::set_button(button.upcast_ref(), title, "preferences-color-symbolic");
    button.connect_toggled(glib::clone!(
        #[weak]
        split,
        move |button| {
            let icon = if button.is_active() {
                split.add_css_class("tgrust-pult");
                "object-select-symbolic"
            } else {
                split.remove_css_class("tgrust-pult");
                "preferences-color-symbolic"
            };
            crate::action_menu::set_button(button.upcast_ref(), title, icon);
        }
    ));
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
