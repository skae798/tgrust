#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod accounts;
mod action_menu;
mod admin_log;
#[cfg(windows)]
mod alerts;
mod appearance;
mod audio;
mod blocked;
mod chat_addresses;
mod chat_export;
mod chat_export_dialog;
mod chat_management;
mod contact_picker;
mod contacts;
mod countries;
mod demo;
mod devices;
mod formatting;
mod forum_mode;
mod forum_topic_editor;
mod forum_topics;
mod group_permissions;
mod inline_sticker;
mod invite_links;
mod invite_members;
mod join_requests;
mod links;
#[cfg(windows)]
mod local_stream;
#[cfg(windows)]
mod media_backend;
mod media_collage;
mod media_preview_frame;
mod media_stream;
mod media_viewer;
mod member_restrictions;
mod model;
mod new_chat;
mod own_profile;
mod platform;
mod playback_controls;
mod playback_volume;
mod poll_dialog;
mod poll_media;
mod poll_photo;
mod poll_video;
mod poll_voters;
mod privacy;
mod privacy_rules;
mod profile;
mod profile_edit;
mod profile_photo;
mod proxy;
mod proxy_dialog;
mod pult_emoji;
mod qr_login;
mod read_state;
mod search;
mod session_runner;
mod sticker_video;
mod stickers;
mod storage;
mod telegram;
#[cfg(test)]
mod test_windows;
mod tgs;
mod ui;
mod update_dialog;
#[cfg_attr(windows, path = "updater_windows.rs")]
mod updater;
mod uploads;
mod video_decoding;
#[cfg(windows)]
mod windows_session;
#[cfg(test)]
mod zz_gtk_lifecycle;

use std::env;
use std::process::ExitCode;

use adw::prelude::*;
use gtk::glib;

const APP_ID: &str = "io.github.skae798.tgrust";
const USAGE: &str =
    "Использование / Usage: tgrust [--demo] [--software-video] | --version | --help";

#[derive(Debug, Default, PartialEq)]
struct LaunchOptions {
    demo: bool,
    software_video: bool,
}

impl LaunchOptions {
    fn parse(args: &[String]) -> Option<Self> {
        let mut options = Self::default();
        for arg in args {
            match arg.as_str() {
                "--demo" if !options.demo => options.demo = true,
                "--software-video" if !options.software_video => options.software_video = true,
                _ => return None,
            }
        }
        Some(options)
    }
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        #[cfg(windows)]
        [flag] if flag == "--prepare-media" => {
            // Installer only. Avoid GTK, Telegram and the running app instance.
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(gstreamer::init().is_ok());
            });
            return match rx.recv_timeout(std::time::Duration::from_secs(30)) {
                Ok(true) => ExitCode::SUCCESS,
                _ => ExitCode::FAILURE,
            };
        }
        [flag] if flag == "--version" || flag == "-V" => {
            println!("tgrust {}", updater::version());
            return ExitCode::SUCCESS;
        }
        [flag] if flag == "--help" || flag == "-h" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    let Some(options) = LaunchOptions::parse(&args) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if options.software_video
        && let Err(error) = video_decoding::software_only()
    {
        eprintln!("Не удалось настроить декодер / Cannot configure video decoding: {error}");
        return ExitCode::FAILURE;
    }
    #[cfg(windows)]
    if !options.demo && updater::Installation::detect(false).is_ok() {
        // Match the stable shortcut instead of grouping by the versioned EXE.
        let id: Vec<u16> = APP_ID.encode_utf16().chain([0]).collect();
        unsafe {
            windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(id.as_ptr());
        }
    }
    let app = application(options.demo);
    if options.software_video {
        if let Err(error) = app.register(None::<&gtk::gio::Cancellable>) {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
        // A remote activation cannot change the primary process's decoder ranks.
        // Do not report a successful diagnostic launch that used the old mode.
        if app.is_remote() {
            eprintln!(
                "Сначала закройте все окна tgrust / Close all tgrust windows before using --software-video"
            );
            return ExitCode::FAILURE;
        }
        eprintln!("Программное декодирование видео / Software video decoding enabled");
    }
    ExitCode::from(app.run_with_args(&["tgrust"]))
}

fn application(demo: bool) -> adw::Application {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_startup(|_| {
        #[cfg(all(windows, not(test)))]
        media_backend::start();
        gtk::Window::set_default_icon_name(APP_ID);
        if let Some(display) = gtk::gdk::Display::default() {
            let provider = gtk::CssProvider::new();
            provider.load_from_string(concat!(
                include_str!("style.css"),
                "\n",
                include_str!("pult.css")
            ));
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    });
    app.connect_shutdown(move |_| playback_volume::levels(demo).flush());
    appearance::register(&app, demo);
    update_dialog::register(&app, demo);
    let accounts = accounts::Accounts::new(&app, demo);
    let target_type = <(String, i64)>::static_variant_type();
    let open_chat = gtk::gio::SimpleAction::new("open-account-chat", Some(target_type.as_ref()));
    open_chat.connect_activate({
        let accounts = accounts.clone();
        move |_, target| {
            if let Some((key, chat)) = target.and_then(glib::Variant::get::<(String, i64)>) {
                accounts.open_chat(&key, chat);
            }
        }
    });
    app.add_action(&open_chat);
    // Keep the original action for notifications delivered by older versions.
    let target_type = <(String, i64, i32)>::static_variant_type();
    let open_conversation =
        gtk::gio::SimpleAction::new("open-account-conversation", Some(target_type.as_ref()));
    open_conversation.connect_activate({
        let accounts = accounts.clone();
        move |_, target| {
            if let Some((key, chat, topic)) =
                target.and_then(glib::Variant::get::<(String, i64, i32)>)
                && topic >= 0
            {
                accounts.open_conversation(
                    &key,
                    model::Conversation {
                        chat,
                        topic: (topic > 0).then_some(topic),
                    },
                );
            }
        }
    });
    app.add_action(&open_conversation);
    app.connect_activate(move |app| {
        if let Err(error) = accounts.activate() {
            eprintln!("{error:#}");
            app.quit();
        }
    });
    app
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn software_video_launch_options_are_explicit_and_composable() {
        let parse = |args: &[&str]| {
            LaunchOptions::parse(&args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>())
        };
        assert_eq!(parse(&[]), Some(LaunchOptions::default()));
        let both = Some(LaunchOptions {
            demo: true,
            software_video: true,
        });
        assert_eq!(parse(&["--demo", "--software-video"]), both);
        assert_eq!(parse(&["--software-video", "--demo"]), both);
        assert_eq!(
            parse(&["--software-video"]),
            Some(LaunchOptions {
                demo: false,
                software_video: true
            })
        );
        for invalid in [
            vec!["--demo", "--demo"],
            vec!["--software-video", "--software-video"],
            vec!["--software-video", "--version"],
            vec!["--unknown"],
        ] {
            assert_eq!(parse(&invalid), None);
        }
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn startup_registers_ui_styles() {
        gtk::test_synced(|| {
            struct DestroyWindow(gtk::ApplicationWindow);
            impl Drop for DestroyWindow {
                fn drop(&mut self) {
                    self.0.destroy();
                }
            }

            let app = application(true);
            app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
            app.register(None::<&gtk::gio::Cancellable>).unwrap();

            let window = gtk::ApplicationWindow::new(&app);
            // GTK retains even hidden toplevels; also release this one on assertion failure.
            let cleanup = DestroyWindow(window.clone());
            let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
            window.set_child(Some(&content));
            for (class, expected_padding) in
                [("chat-row", 20), ("message-bubble", 28), ("composer", 28)]
            {
                let widget = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                widget.add_css_class(class);
                content.append(&widget);
                assert_eq!(
                    widget.measure(gtk::Orientation::Horizontal, -1).0,
                    expected_padding,
                    "startup styles for {class}"
                );
            }
            let window_weak = window.downgrade();
            drop(content);
            drop(window);
            drop(cleanup);
            assert!(
                window_weak.upgrade().is_none(),
                "The style fixture retained its hidden top-level window"
            );
        });
    }
}
