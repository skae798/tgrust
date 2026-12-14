use crate::{accounts::Account, alerts::handle, storage};
use adw::prelude::*;
use gtk::glib;
use std::{
    ffi::{OsString, c_void},
    fs, io,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
};

unsafe extern "C" {
    fn tgrust_geometry(hwnd: *mut c_void, values: *mut i32) -> i32;
    fn tgrust_restore(hwnd: *mut c_void, values: *const i32) -> i32;
    fn tgrust_shell_folder(startup: i32, path: *mut u16) -> i32;
}

const KEYS: [&str; 5] = ["Left", "Top", "Width", "Height", "Maximized"];

fn load(path: &Path) -> Option<([i32; 5], bool)> {
    let data = storage::read_private_settings(path).ok()??;
    let mut values = [0; 5];
    for (n, key) in values.iter_mut().zip(KEYS) {
        *n = data.integer("Window", key).ok()?
    }
    let [x, y, w, h, maximized] = values;
    (x.unsigned_abs() <= 200000
        && y.unsigned_abs() <= 200000
        && (320..=65536).contains(&w)
        && (320..=65536).contains(&h)
        && matches!(maximized, 0 | 1))
    .then_some((values, data.boolean("Window", "FrameOnly").unwrap_or(false)))
}

fn save(path: &Path, values: [i32; 5]) -> anyhow::Result<()> {
    let data = glib::KeyFile::new();
    data.set_boolean("Window", "FrameOnly", true);
    for (value, key) in values.into_iter().zip(KEYS) {
        data.set_integer("Window", key, value);
    }
    crate::platform::private_directory(path.parent().unwrap())?;
    storage::write_private_settings(path, &data)
}

fn visible_rect([x, y, w, h, maximized]: [i32; 5], insets: (f64, f64), scale: i32) -> [i32; 5] {
    let dx = (insets.0 * f64::from(scale)).round() as i32;
    let dy = (insets.1 * f64::from(scale)).round() as i32;
    [x + dx, y + dy, w - 2 * dx, h - 2 * dy, maximized]
}

fn resize_edge(
    width: i32,
    height: i32,
    x: f64,
    y: f64,
) -> Option<(gtk::gdk::SurfaceEdge, &'static str)> {
    use gtk::gdk::SurfaceEdge::*;
    // The mouse target is inside the window and does not affect its allocation.
    let axis = |p: f64, size: i32| {
        if p < 5.0 {
            -1
        } else if p >= f64::from(size) - 5.0 {
            1
        } else {
            0
        }
    };
    Some(match (axis(x, width), axis(y, height)) {
        (-1, -1) => (NorthWest, "nw-resize"),
        (0, -1) => (North, "n-resize"),
        (1, -1) => (NorthEast, "ne-resize"),
        (-1, 0) => (West, "w-resize"),
        (1, 0) => (East, "e-resize"),
        (-1, 1) => (SouthWest, "sw-resize"),
        (0, 1) => (South, "s-resize"),
        (1, 1) => (SouthEast, "se-resize"),
        _ => return None,
    })
}

pub fn frame(window: &impl IsA<gtk::Window>) {
    let w = window.as_ref();
    w.set_decorated(false);
    w.add_css_class("frame-only");
    // Clip child backgrounds to the rounded edge inside the existing surface.
    w.set_overflow(gtk::Overflow::Hidden);
    if !w.is_resizable() {
        return;
    }
    let edge = |w: &gtk::Window, x: f64, y: f64| {
        if w.is_maximized() || w.is_fullscreen() || !w.is_resizable() {
            return None;
        }
        resize_edge(w.width(), w.height(), x, y)
    };
    let motion = gtk::EventControllerMotion::new();
    motion.set_propagation_phase(gtk::PropagationPhase::Capture);
    motion.connect_motion(glib::clone!(
        #[weak]
        w,
        move |_, x, y| {
            w.set_cursor_from_name(edge(&w, x, y).map(|(_, cursor)| cursor));
        }
    ));
    motion.connect_leave(glib::clone!(
        #[weak]
        w,
        move |_| w.set_cursor_from_name(None)
    ));
    w.add_controller(motion);
    let press = gtk::GestureClick::new();
    press.set_button(1);
    press.set_propagation_phase(gtk::PropagationPhase::Capture);
    press.connect_pressed(glib::clone!(
        #[weak]
        w,
        move |gesture, _, x, y| {
            if let Some((side, _)) = edge(&w, x, y)
                && let Some(surface) = w.surface().and_downcast::<gtk::gdk::Toplevel>()
                && let Some(device) = gesture.current_event_device()
            {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                surface.begin_resize(side, Some(&device), 1, x, y, gesture.current_event_time());
            }
        }
    ));
    w.add_controller(press);
}

pub fn remember(window: &adw::ApplicationWindow, account: &Account) {
    let key = glib::compute_checksum_for_string(glib::ChecksumType::Sha256, account.key()).unwrap();
    let path = glib::user_config_dir()
        .join("tgrust")
        .join(format!("window-{key}.conf"));
    track(window, path);
}

fn track(window: &adw::ApplicationWindow, path: PathBuf) {
    // Legacy files contain the entire decorated surface. Measure the old
    // theme before removing its shadow, without ever mapping a decorated HWND.
    let legacy = window.surface_transform();
    frame(window);
    if let Some((values, frame_only)) = load(&path) {
        let once = std::cell::Cell::new(false);
        window.connect_map(move |w| {
            if once.replace(true) {
                return;
            }
            w.add_tick_callback(move |w, _| {
                let values = if frame_only {
                    values
                } else {
                    visible_rect(values, legacy, w.scale_factor())
                };
                if unsafe { tgrust_restore(handle(w), values.as_ptr()) } != 0 && values[4] == 1 {
                    w.maximize()
                }
                glib::ControlFlow::Break
            });
        });
    }
    window.connect_close_request(move |w| {
        let mut values = [0; 5];
        if unsafe { tgrust_geometry(handle(w), values.as_mut_ptr()) } != 0
            && save(&path, values).is_err()
        {
            eprintln!("Не удалось сохранить положение окна");
        }
        glib::Propagation::Proceed
    });
}

fn shell_folder(startup: bool) -> Option<PathBuf> {
    let mut path = [0u16; 260];
    if unsafe { tgrust_shell_folder(startup.into(), path.as_mut_ptr()) } == 0 {
        return None;
    }
    let end = path.iter().position(|v| *v == 0)?;
    (end > 0).then(|| PathBuf::from(OsString::from_wide(&path[..end])))
}

struct Startup {
    source: PathBuf,
    link: PathBuf,
}

impl Startup {
    fn installed() -> Option<Self> {
        let source = shell_folder(false)?.join("tgrust.lnk");
        let link = shell_folder(true)?.join("tgrust - Автозапуск.lnk");
        Some(Self { source, link })
    }

    fn set(&self, enabled: bool) -> io::Result<()> {
        if !enabled {
            if self.link.is_file() {
                fs::remove_file(&self.link)?
            }
            return Ok(());
        }
        // The installer shortcut points at the version-independent launcher.
        let mut file = tempfile::NamedTempFile::new_in(self.link.parent().unwrap())?;
        io::copy(&mut fs::File::open(&self.source)?, &mut file)?;
        file.persist_noclobber(&self.link).map_err(|e| e.error)?;
        Ok(())
    }
}

pub fn startup_button(body: &gtk::Box) -> gtk::ToggleButton {
    let button = gtk::ToggleButton::builder().css_classes(["flat"]).build();
    let render = |b: &gtk::ToggleButton| {
        crate::action_menu::set_button(
            b.upcast_ref(),
            "Автозапуск при входе",
            if b.is_active() {
                "object-select-symbolic"
            } else {
                "system-run-symbolic"
            },
        );
    };
    render(&button);
    button.connect_toggled(render);
    body.append(&button);
    button
}

pub fn connect_startup(
    button: &gtk::ToggleButton,
    menu: &gtk::Popover,
    demo: bool,
    error: impl Fn() + 'static,
) {
    if demo || cfg!(test) {
        button.set_tooltip_text(Some("В деморежиме настройка не меняет запуск Windows"));
        return;
    }
    let Some(startup) = Startup::installed() else {
        button.set_sensitive(false);
        return;
    };
    let link = startup.link.clone();
    let source = startup.source.clone();
    menu.connect_show(glib::clone!(
        #[weak]
        button,
        move |_| {
            button.set_active(link.is_file());
            button.set_sensitive(link.is_file() || source.is_file());
        }
    ));
    button.connect_clicked(move |b| {
        if startup.set(b.is_active()).is_err() {
            b.set_active(startup.link.is_file());
            error();
        }
    });
}

#[test]
fn geometry_round_trip_and_startup_only_in_temp_directory() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("settings/window.conf");
    let geometry = [-1700, 50, 1300, 840, 1];
    save(&path, geometry).unwrap();
    assert_eq!(load(&path), Some((geometry, true)));
    assert_eq!(
        visible_rect([1535, 287, 410, 770, 0], (25., 25.), 1),
        [1560, 312, 360, 720, 0]
    );
    assert_eq!(
        resize_edge(360, 720, 359., 719.).unwrap().0,
        gtk::gdk::SurfaceEdge::SouthEast
    );
    assert!(resize_edge(360, 720, 180., 30.).is_none());
    save(&path, [i32::MAX, 0, 0, 0, 0]).unwrap();
    assert!(load(&path).is_none());
    let startup = Startup {
        source: root.path().join("sample"),
        link: root.path().join("startup"),
    };
    fs::write(&startup.source, b"synthetic").unwrap();
    startup.set(true).unwrap();
    assert!(startup.set(true).is_err());
    assert_eq!(fs::read(&startup.link).unwrap(), b"synthetic");
    startup.set(false).unwrap();
    assert!(!startup.link.exists() && startup.source.exists());
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn windows_restores_position_size_and_clamps_missing_monitor() {
    gtk::test_synced(|| {
        adw::init().unwrap();
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings/window.conf");
        let app = adw::Application::builder()
            .application_id("io.github.skae798.tgrust.Geometry")
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gtk::gio::Cancellable>).unwrap();
        unsafe extern "system" {
            fn SystemParametersInfoW(action: u32, param: u32, data: *mut i32, flags: u32) -> i32;
        }
        let mut area = [0; 4];
        assert_ne!(
            unsafe { SystemParametersInfoW(0x30, 0, area.as_mut_ptr(), 0) },
            0
        );
        let bottom_right = [area[2] - 360, area[3] - 720, 360, 720, 0];
        let mut migrate = true;
        for initial in [
            [45, 52, 510, 492, 0],
            [-50000, -50000, 510, 492, 0],
            bottom_right,
            bottom_right,
        ] {
            save(&path, initial).unwrap();
            let w = adw::ApplicationWindow::builder()
                .application(&app)
                .default_width(380)
                .default_height(390)
                .build();
            if migrate && initial == bottom_right {
                migrate = false;
                let legacy = gtk::glib::KeyFile::new();
                let (dx, dy) = w.surface_transform();
                let dx = (dx * f64::from(w.scale_factor())) as i32;
                let dy = (dy * f64::from(w.scale_factor())) as i32;
                let [x, y, width, height, _] = initial;
                for (v, key) in [x - dx, y - dy, width + 2 * dx, height + 2 * dy, 0]
                    .into_iter()
                    .zip(KEYS)
                {
                    legacy.set_integer("Window", key, v);
                }
                storage::write_private_settings(&path, &legacy).unwrap();
            }
            track(&w, path.clone());
            w.present();
            let ctx = glib::MainContext::default();
            let until = std::time::Instant::now() + std::time::Duration::from_millis(550);
            while std::time::Instant::now() < until {
                ctx.iteration(false);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert_eq!(w.surface_transform(), (0., 0.));
            let surface = w.surface().unwrap();
            assert_eq!((w.width(), w.height()), (surface.width(), surface.height()));
            w.close();
            let (restored, frame_only) = load(&path).unwrap();
            assert!(frame_only);
            assert_eq!(&restored[2..], &initial[2..]);
            if initial[0] > 0 {
                assert_eq!(restored, initial)
            } else {
                assert!(restored[0] > -50000 && restored[1] > -50000)
            }
        }
    });
}
