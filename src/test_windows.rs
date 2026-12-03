//! Explicit teardown for test-owned Adwaita windows, including hosted dialogs.

use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::glib;

pub(crate) fn close_application_window(window: &adw::ApplicationWindow) {
    finish(window.upcast_ref(), || window.visible_dialog());
}

pub(crate) fn close_plain_window(window: &adw::Window) {
    finish(window.upcast_ref(), || window.visible_dialog());
}

fn finish(window: &gtk::Window, visible_dialog: impl Fn() -> Option<adw::Dialog>) {
    let deadline = Instant::now() + Duration::from_secs(6);
    while let Some(dialog) = visible_dialog() {
        dialog.force_close();
        assert!(
            Instant::now() < deadline,
            "Test dialog did not finish closing"
        );
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(2));
    }
    if window.is_visible() {
        window.close();
    }
    assert!(!window.is_visible(), "Test window close was inhibited");
    // A never-presented toplevel can retain GTK's reference after close().
    // Only drop that reference when GTK still lists this test-owned window.
    let windows = gtk::Window::toplevels();
    let retained = (0..windows.n_items())
        .any(|index| windows.item(index).and_downcast::<gtk::Window>().as_ref() == Some(window));
    if retained {
        window.destroy();
    }
}
