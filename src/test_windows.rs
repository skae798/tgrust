//! Explicit teardown for test-owned Adwaita windows, including hosted dialogs.

use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::glib;

#[must_use]
pub(crate) struct ApplicationWindowGuard(adw::ApplicationWindow);

impl ApplicationWindowGuard {
    pub fn new(window: &adw::ApplicationWindow) -> Self {
        Self(window.clone())
    }
}

impl Drop for ApplicationWindowGuard {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // Preserve the original diagnostic if teardown also fails.
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                close_application_window(&self.0);
            }))
            .is_err()
            {
                eprintln!("Test window teardown also failed while unwinding");
            }
        } else {
            close_application_window(&self.0);
        }
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated graphical display; scripts/test-ui.sh"]
    fn scoped_window_guard_closes_hosted_dialog_and_releases_native_toplevel() {
        gtk::test_synced(|| {
            adw::init().unwrap();
            let app = adw::Application::builder()
                .application_id("io.github.skae798.tgrust.ScopedWindowGuard")
                .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
                .build();
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let window = adw::ApplicationWindow::builder()
                .application(&app)
                .default_width(360)
                .default_height(720)
                .build();
            struct Fallback(adw::ApplicationWindow);
            impl Drop for Fallback {
                fn drop(&mut self) {
                    close_application_window(&self.0);
                }
            }
            let _fallback = Fallback(window.clone());
            window.set_content(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
            window.present();
            let dialog = adw::Dialog::builder()
                .content_width(280)
                .content_height(180)
                .child(&gtk::Box::new(gtk::Orientation::Vertical, 0))
                .build();
            let guard = ApplicationWindowGuard::new(&window);
            dialog.present(Some(&window));
            let deadline = Instant::now() + Duration::from_secs(3);
            while !dialog.is_mapped() && Instant::now() < deadline {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(window.is_visible() && dialog.is_mapped());
            drop(guard);
            assert!(
                !window.is_visible(),
                "Scope exit retained the fixture window"
            );
            assert!(
                dialog.root().is_none(),
                "Scope exit retained the hosted dialog"
            );
            let windows = gtk::Window::toplevels();
            assert!(!(0..windows.n_items()).any(|index| {
                windows
                    .item(index)
                    .and_downcast::<adw::ApplicationWindow>()
                    .as_ref()
                    == Some(&window)
            }));
        });
    }
}
