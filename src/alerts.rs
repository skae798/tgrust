use crate::storage::AlertSettings;
use crate::{accounts::Account, model::Chat};
use adw::prelude::*;
use gtk::{Orientation, glib};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::c_void,
    rc::Rc,
    time::{Duration, Instant},
};

unsafe extern "C" {
    fn gdk_win32_surface_get_handle(surface: *mut gtk::gdk::ffi::GdkSurface) -> *mut c_void;
    fn tgrust_badge(hwnd: *mut c_void, count: u32, amber: i32);
    fn tgrust_place_banner(hwnd: *mut c_void, parent: *mut c_void, corner: u32, first_show: i32);
    fn tgrust_can_notify() -> i32;
    fn tgrust_chime(wave: *const u8) -> i32;
}

pub(crate) fn handle(window: &impl IsA<gtk::Window>) -> *mut c_void {
    // Only called on the GTK thread with live Win32 surfaces.
    window
        .as_ref()
        .surface()
        .map_or(std::ptr::null_mut(), |s| unsafe {
            gdk_win32_surface_get_handle(s.as_ptr())
        })
}

fn unread(chats: &[Chat], counts: &mut HashMap<i64, u32>) -> u32 {
    // Live dialogs supersede the background snapshot, even when now muted
    // or read. A dialog can move into and out of the first page.
    for chat in chats {
        if !chat.muted && chat.unread > 0 {
            counts.insert(chat.id, chat.unread as u32);
        } else {
            counts.remove(&chat.id);
        }
    }
    counts.values().copied().fold(0, u32::saturating_add)
}

type Badge = (glib::WeakRef<adw::ApplicationWindow>, u32);
pub struct Actions {
    pub avatar: adw::Avatar,
    pub reply: gtk::Button,
    pub read: gtk::Button,
}

pub struct Alerts {
    demo: bool,
    counts: RefCell<HashMap<Account, HashMap<i64, u32>>>,
    badges: RefCell<HashMap<Account, Badge>>,
    popup: RefCell<Option<(String, gtk::Window)>>,
    calls: RefCell<Vec<(u32, glib::WeakRef<gtk::Window>)>>,
    settings: Cell<AlertSettings>,
    last: Cell<Option<Instant>>,
}

impl Alerts {
    pub fn new(demo: bool) -> Rc<Self> {
        let demo = demo || cfg!(test);
        let settings = if demo {
            AlertSettings {
                enabled: true,
                volume: 45,
                preview: true,
                corner: 3,
            }
        } else {
            crate::storage::load_alerts()
        };
        Rc::new(Self {
            demo,
            counts: RefCell::default(),
            badges: RefCell::default(),
            popup: RefCell::default(),
            calls: Default::default(),
            settings: Cell::new(settings),
            last: Cell::default(),
        })
    }

    fn available_corner(&self, preferred: u32) -> u32 {
        let mut calls = self.calls.borrow_mut();
        calls.retain(|(_, w)| w.upgrade().is_some_and(|p| p.is_visible()));
        [preferred, preferred ^ 2, preferred ^ 1, preferred ^ 3]
            .into_iter()
            .find(|candidate| calls.iter().all(|(corner, _)| corner != candidate))
            .unwrap_or(preferred)
    }

    pub fn incoming_call(&self, popup: &gtk::Window, parent: &adw::ApplicationWindow) {
        self.dismiss();
        let corner = self.available_corner(self.settings.get().corner);
        self.calls.borrow_mut().push((corner, popup.downgrade()));
        show_banner(popup, parent, corner);
        let settings = self.settings.get();
        if !self.demo && settings.enabled && unsafe { tgrust_can_notify() } != 0 {
            play(settings.volume);
        }
    }

    pub fn snapshot(&self, account: &Account, counts: HashMap<i64, u32>) {
        self.counts.borrow_mut().insert(account.clone(), counts);
    }

    pub fn update(&self, account: &Account, window: &adw::ApplicationWindow, chats: &[Chat]) {
        if self.demo || !matches!(account, Account::Saved(_)) {
            return;
        }
        let total = {
            let mut snapshots = self.counts.borrow_mut();
            let counts = snapshots.entry(account.clone()).or_default();
            if chats.len() < crate::telegram::Telegram::CHAT_LIMIT {
                counts.clear()
            }
            unread(chats, counts)
        };
        self.badges
            .borrow_mut()
            .insert(account.clone(), (window.downgrade(), total));
        self.refresh();
    }

    pub fn remove(&self, account: &Account) {
        self.counts.borrow_mut().remove(account);
        if self.badges.borrow_mut().remove(account).is_some() {
            self.refresh()
        }
    }

    fn refresh(&self) {
        let mut badges = self.badges.borrow_mut();
        badges.retain(|_, (w, _)| w.upgrade().is_some());
        let count = badges
            .values()
            .fold(0u32, |sum, (_, n)| sum.saturating_add(*n));
        let windows: Vec<_> = badges.values().filter_map(|(w, _)| w.upgrade()).collect();
        drop(badges);
        for window in windows {
            unsafe {
                tgrust_badge(
                    handle(&window),
                    count,
                    window.has_css_class("tgrust-pult").into(),
                )
            }
        }
    }

    pub fn withdraw(&self, id: &str) {
        if self
            .popup
            .borrow()
            .as_ref()
            .is_some_and(|(key, _)| key == id)
        {
            self.dismiss()
        }
    }

    fn dismiss(&self) {
        let popup = self.popup.take();
        if let Some((_, popup)) = popup {
            popup.destroy()
        }
    }

    pub fn notify(
        self: &Rc<Self>,
        parent: &adw::ApplicationWindow,
        id: String,
        title: &str,
        target: (i64, i32),
        content: &crate::model::NoticeContent,
    ) -> Option<Actions> {
        let AlertSettings {
            enabled,
            volume,
            preview,
            corner,
        } = self.settings.get();
        if self.demo || !enabled || unsafe { tgrust_can_notify() } == 0 {
            return None;
        }
        self.dismiss();
        let (popup, open, close, actions) =
            banner(title, content, preview, parent.has_css_class("tgrust-pult"));
        let weak = Rc::downgrade(self);
        close.connect_clicked(move |_| {
            if let Some(alerts) = weak.upgrade() {
                alerts.dismiss()
            }
        });
        open.connect_clicked(glib::clone!(
            #[weak]
            parent,
            #[weak(rename_to=alerts)]
            self,
            move |_| {
                alerts.dismiss();
                let _ = gtk::prelude::WidgetExt::activate_action(
                    &parent,
                    "win.open-conversation",
                    Some(&target.to_variant()),
                );
            }
        ));
        for button in [&actions.reply, &actions.read] {
            button.connect_clicked(glib::clone!(
                #[weak(rename_to=alerts)]
                self,
                #[weak]
                popup,
                move |_| {
                    if alerts
                        .popup
                        .borrow()
                        .as_ref()
                        .is_some_and(|(_, w)| *w == popup)
                    {
                        alerts.dismiss()
                    }
                }
            ));
        }
        self.popup.replace(Some((id, popup.clone())));
        show_banner(&popup, parent, self.available_corner(corner));
        glib::timeout_add_local_once(
            Duration::from_secs(6),
            glib::clone!(
                #[weak(rename_to=alerts)]
                self,
                #[weak]
                popup,
                move || {
                    if alerts
                        .popup
                        .borrow()
                        .as_ref()
                        .is_some_and(|(_, w)| *w == popup)
                    {
                        alerts.dismiss()
                    }
                }
            ),
        );
        if volume > 0
            && self
                .last
                .get()
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(2))
        {
            self.last.set(Some(Instant::now()));
            play(volume);
        }
        Some(actions)
    }

    pub fn preferences(self: &Rc<Self>, parent: &adw::ApplicationWindow) {
        let AlertSettings {
            enabled,
            volume,
            preview: show_preview,
            corner,
        } = self.settings.get();
        let dialog = adw::Dialog::builder()
            .title("Уведомления и звук")
            .content_width(360)
            .build();
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        let body = gtk::Box::new(Orientation::Vertical, 12);
        body.set_margin_top(12);
        body.set_margin_bottom(18);
        body.set_margin_start(16);
        body.set_margin_end(16);
        let group = adw::PreferencesGroup::new();
        let switch = adw::SwitchRow::builder()
            .title("Уведомления")
            .subtitle("Все аккаунты на этом устройстве")
            .active(enabled)
            .build();
        group.add(&switch);
        let preview = adw::SwitchRow::builder()
            .title("Предпросмотр сообщения")
            .subtitle("Показывать текст в уведомлении")
            .active(show_preview)
            .build();
        switch
            .bind_property("active", &preview, "sensitive")
            .sync_create()
            .build();
        group.add(&preview);
        let position = adw::ComboRow::builder()
            .title("Угол появления")
            .model(&gtk::StringList::new(&[
                "Слева вверху",
                "Справа вверху",
                "Слева внизу",
                "Справа внизу",
            ]))
            .build();
        position.set_selected(corner);
        position.set_widget_name("alert-corner");
        switch
            .bind_property("active", &position, "sensitive")
            .sync_create()
            .build();
        group.add(&position);
        body.append(&group);
        let label = gtk::Label::new(Some(&format!("Громкость · {volume}%")));
        let scale = gtk::Scale::with_range(Orientation::Horizontal, 0., 100., 1.);
        scale.set_value(volume.into());
        label.set_mnemonic_widget(Some(&scale));
        let test = gtk::Button::with_label("Проверить уведомление");
        let save = gtk::Button::with_label("Сохранить");
        save.add_css_class("suggested-action");
        let error = gtk::Label::new(Some("Не удалось сохранить настройки"));
        error.add_css_class("error");
        error.set_visible(false);
        body.append(&label);
        body.append(&scale);
        body.append(&test);
        body.append(&error);
        body.append(&save);
        switch
            .bind_property("active", &scale, "sensitive")
            .sync_create()
            .build();
        switch
            .bind_property("active", &test, "sensitive")
            .sync_create()
            .build();
        scale.connect_value_changed(move |s| {
            label.set_text(&format!("Громкость · {:.0}%", s.value()))
        });
        test.connect_clicked(glib::clone!(
            #[weak]
            scale,
            #[weak]
            parent,
            #[weak]
            position,
            #[weak]
            preview,
            #[weak(rename_to=alerts)]
            self,
            move |_| {
                let content = crate::model::NoticeContent {
                    sender: "tgrust".into(),
                    avatar: None,
                    preview: "Так выглядит уведомление о новом сообщении".into(),
                };
                let (popup, open, close, actions) = banner(
                    "Проверка уведомления",
                    &content,
                    preview.is_active(),
                    parent.has_css_class("tgrust-pult"),
                );
                popup.set_widget_name("alert-sample");
                actions.reply.set_visible(false);
                actions.read.set_visible(false);
                for button in [open, close] {
                    button.connect_clicked(glib::clone!(
                        #[weak]
                        popup,
                        move |_| popup.destroy()
                    ));
                }
                show_banner(&popup, &parent, position.selected());
                glib::timeout_add_local_once(
                    Duration::from_secs(4),
                    glib::clone!(
                        #[weak]
                        popup,
                        move || popup.destroy()
                    ),
                );
                if !alerts.demo {
                    play(scale.value().round() as u8);
                }
            }
        ));
        save.connect_clicked(glib::clone!(
            #[weak(rename_to=alerts)]
            self,
            #[weak]
            dialog,
            move |_| {
                let value = AlertSettings {
                    enabled: switch.is_active(),
                    volume: scale.value().round() as u8,
                    preview: preview.is_active(),
                    corner: position.selected(),
                };
                if !alerts.demo && crate::storage::save_alerts(value).is_err() {
                    error.set_visible(true);
                    return;
                }
                alerts.settings.set(value);
                if !value.enabled || !value.preview || value.corner != corner {
                    alerts.dismiss()
                }
                dialog.close();
            }
        ));
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .child(&body)
            .build();
        view.set_content(Some(&scroll));
        dialog.set_child(Some(&view));
        dialog.present(Some(parent));
    }
}

pub(crate) fn show_banner(popup: &gtk::Window, parent: &adw::ApplicationWindow, corner: u32) {
    // No implicit default button or keyboard focus, including on child
    // buttons. Explicit mouse actions can still open the quick reply editor.
    popup.set_can_focus(false);
    gtk::prelude::WidgetExt::realize(popup);
    unsafe { tgrust_place_banner(handle(popup), handle(parent), corner, 1) }
    popup.set_visible(true);
    // The first tick precedes GTK allocation. Position again with the
    // measured window size, including wrapping and the monitor scale.
    let first = Cell::new(true);
    popup.add_tick_callback(glib::clone!(
        #[weak]
        parent,
        #[upgrade_or]
        glib::ControlFlow::Break,
        move |w, _| {
            unsafe { tgrust_place_banner(handle(w), handle(&parent), corner, 0) }
            if first.replace(false) {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        }
    ));
}

pub(super) fn banner(
    title: &str,
    content: &crate::model::NoticeContent,
    preview: bool,
    pult: bool,
) -> (gtk::Window, gtk::Button, gtk::Button, Actions) {
    let popup = gtk::Window::builder()
        .decorated(false)
        .resizable(false)
        .focusable(false)
        .default_width(336)
        .title("tgrust")
        .build();
    if pult {
        crate::appearance::apply_pult(&popup)
    }
    let row = gtk::Box::new(Orientation::Horizontal, 4);
    let panel = gtk::Box::new(Orientation::Vertical, 6);
    panel.add_css_class("alert-banner");
    panel.append(&row);
    let open = gtk::Button::new();
    open.add_css_class("flat");
    open.set_hexpand(true);
    let line = gtk::Box::new(Orientation::Horizontal, 10);
    let avatar = adw::Avatar::new(40, Some(&content.sender), true);
    line.append(&avatar);
    let text = gtk::Box::new(Orientation::Vertical, 3);
    text.set_hexpand(true);
    let label = |s: &str| {
        gtk::Label::builder()
            .label(s)
            .xalign(0.)
            .single_line_mode(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(18)
            .build()
    };
    let context = label(title);
    context.add_css_class("caption");
    context.add_css_class("dim-label");
    text.append(&context);
    let heading = label(&content.sender);
    heading.add_css_class("heading");
    text.append(&heading);
    let body = gtk::Label::builder()
        .label(if preview && !content.preview.is_empty() {
            &content.preview
        } else {
            "Новое сообщение"
        })
        .xalign(0.)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .lines(2)
        .max_width_chars(18)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    body.add_css_class("alert-preview");
    text.append(&body);
    line.append(&text);
    open.set_child(Some(&line));
    row.append(&open);
    let close = gtk::Button::from_icon_name("window-close-symbolic");
    close.add_css_class("flat");
    close.set_valign(gtk::Align::Center);
    close.set_tooltip_text(Some("Закрыть"));
    row.append(&close);
    let buttons = gtk::Box::new(Orientation::Horizontal, 6);
    buttons.set_homogeneous(true);
    let reply = gtk::Button::with_label("Ответить");
    let read = gtk::Button::with_label("Прочитано");
    reply.add_css_class("notification-reply");
    buttons.append(&reply);
    buttons.append(&read);
    panel.append(&buttons);
    popup.set_child(Some(&panel));
    (
        popup,
        open,
        close,
        Actions {
            avatar,
            reply,
            read,
        },
    )
}

fn play(volume: u8) {
    if volume == 0 {
        return;
    }
    gtk::gio::spawn_blocking(move || {
        let wave = chime(volume);
        // PlaySound uses the backing bytes synchronously on this worker.
        unsafe { tgrust_chime(wave.as_ptr()) };
    });
}

fn chime(volume: u8) -> Vec<u8> {
    const RATE: u32 = 22050;
    const FRAMES: u32 = RATE * 3 / 5;
    const SIZE: u32 = FRAMES * 2;
    // A quiet D5–A5 pair. A short second harmonic softens into a sine tail.
    fn note(t: f32, hz: f32, decay: f32) -> f32 {
        if t <= 0.0 {
            return 0.0;
        }
        let phase = std::f32::consts::TAU * t * hz;
        let attack = (t / 0.014).min(1.0);
        let envelope = attack * attack * (3.0 - 2.0 * attack) * (-decay * t).exp();
        envelope * (phase.sin() + 0.16 * (-18.0 * t).exp() * (2.0 * phase).sin())
    }
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((SIZE + 36).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend([16, 0, 0, 0, 1, 0, 1, 0]);
    bytes.extend(RATE.to_le_bytes());
    bytes.extend((RATE * 2).to_le_bytes());
    bytes.extend([2, 0, 16, 0]);
    bytes.extend(b"data");
    bytes.extend(SIZE.to_le_bytes());
    for i in 0..SIZE / 2 {
        let t = i as f32 / RATE as f32;
        let pair = note(t, 587.33, 10.5) + 0.69 * note(t - 0.105, 880.0, 8.4);
        let release = ((FRAMES - 1 - i) as f32 / (0.08 * RATE as f32)).min(1.0);
        let gain = release * release * (3.0 - 2.0 * release) * 145.0 * f32::from(volume.min(100));
        bytes.extend(((pair * gain) as i16).to_le_bytes());
    }
    bytes
}

#[test]
fn chime_gain_and_duration() {
    let quiet = chime(0);
    assert_eq!(quiet.len(), 44 + 26460);
    let signal = chime(100);
    assert_eq!(&signal[44..46], &[0, 0]);
    assert_eq!(&signal[signal.len() - 2..], &[0, 0]);
    for frames in [&signal[44..4044], &signal[5344..9344]] {
        assert!(frames.iter().any(|v| *v != 0));
    }
    assert!(quiet[44..].iter().all(|b| *b == 0));
    let peak = |gain| {
        chime(gain)[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| i16::from_le_bytes([p[0], p[1]]).abs())
            .max()
            .unwrap()
    };
    assert!(peak(100) < 20000);
    assert!(peak(50) > 0 && (peak(100) - 2 * peak(50)).abs() <= 1);
}

#[test]
fn badge_counts_messages_not_marks_or_muted_chats() {
    let mut chats = crate::demo::chats();
    chats.truncate(4);
    for (c, (n, muted)) in chats
        .iter_mut()
        .zip([(3, false), (99, true), (0, false), (5, false)])
    {
        c.unread = n;
        c.muted = muted;
    }
    let mut counts = HashMap::from([(chats[0].id, 17), (chats[1].id, 99), (-8472, 2)]);
    assert_eq!(unread(&chats, &mut counts), 10);
    chats[0].muted = true;
    assert_eq!(unread(&chats, &mut counts), 7);
}
