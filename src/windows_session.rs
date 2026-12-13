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

fn load(path: &Path) -> Option<[i32; 5]> {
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
    .then_some(values)
}

fn save(path: &Path, values: [i32; 5]) -> anyhow::Result<()> {
    let data = glib::KeyFile::new();
    for (value, key) in values.into_iter().zip(KEYS) {
        data.set_integer("Window", key, value);
    }
    crate::platform::private_directory(path.parent().unwrap())?;
    storage::write_private_settings(path, &data)
}

pub fn remember(window: &adw::ApplicationWindow, account: &Account) {
    let key = glib::compute_checksum_for_string(glib::ChecksumType::Sha256, account.key()).unwrap();
    let path = glib::user_config_dir()
        .join("tgrust")
        .join(format!("window-{key}.conf"));
    track(window, path);
}

fn track(window: &adw::ApplicationWindow, path: PathBuf) {
    if let Some(values) = load(&path) {
        let once = std::cell::Cell::new(false);
        window.connect_map(move |w| {
            if once.replace(true) {
                return;
            }
            w.add_tick_callback(move |w, _| {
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
    assert_eq!(load(&path), Some(geometry));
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
        for initial in [[45, 52, 510, 492, 0], [-50000, -50000, 510, 492, 0]] {
            save(&path, initial).unwrap();
            let w = adw::ApplicationWindow::builder()
                .application(&app)
                .default_width(380)
                .default_height(390)
                .build();
            track(&w, path.clone());
            w.present();
            let ctx = glib::MainContext::default();
            let until = std::time::Instant::now() + std::time::Duration::from_millis(550);
            while std::time::Instant::now() < until {
                ctx.iteration(false);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            w.close();
            let restored = load(&path).unwrap();
            assert_eq!(&restored[2..], &initial[2..]);
            if initial[0] > 0 {
                assert_eq!(restored, initial)
            } else {
                assert!(restored[0] > -50000 && restored[1] > -50000)
            }
        }
    });
}
