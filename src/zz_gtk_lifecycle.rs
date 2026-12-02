//! Full-suite postcondition: libtest sorts this module after the GUI fixture modules.

use gtk::prelude::*;

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn gui_fixtures_release_native_windows() {
    gtk::test_synced(|| {
        let windows = gtk::Window::toplevels();
        let retained: Vec<_> = (0..windows.n_items())
            .map(|index| {
                let window = windows
                    .item(index)
                    .unwrap()
                    .downcast::<gtk::Window>()
                    .unwrap();
                format!(
                    "{} app={:?} visible={} mapped={}",
                    window.type_().name(),
                    window.application().and_then(|app| app.application_id()),
                    window.is_visible(),
                    window.is_mapped(),
                )
            })
            .collect();
        assert!(
            retained.is_empty(),
            "GUI fixtures retained native windows: {retained:#?}"
        );
    });
}
