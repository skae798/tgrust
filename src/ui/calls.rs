use super::*;
use crate::model::{CallAction, CallAudio, CallDevice, CallPhase, CallView, ChatKind};

pub(super) struct Bar {
    pub root: gtk::Box,
    pub dial: gtk::Button,
    popup: RefCell<Option<gtk::Window>>,
    controls: RefCell<Option<adw::Window>>,
    toolbar: adw::ToolbarView,
    avatar: adw::Avatar,
    caller: gtk::Label,
    clock: gtk::Label,
    input: gtk::DropDown,
    output: gtk::DropDown,
    refresh: gtk::Button,
    syncing: Cell<bool>,
    demo_audio: RefCell<CallAudio>,
    note: gtk::Label,
    speaker: gtk::Scale,
    microphone: gtk::Scale,
    reopen: gtk::Button,
    hangup: gtk::Button,
    title: gtk::Label,
    status: gtk::Label,
    answer: gtk::Button,
    mute: gtk::Button,
    record: gtk::Button,
    end: gtk::Button,
    view: RefCell<CallView>,
    started: Cell<Option<Instant>>,
    closing: Cell<bool>,
}
fn volume_row(body: &gtk::Box, name: &str) -> (gtk::Scale, gtk::DropDown) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let label = gtk::Label::new(Some(name));
    label.set_hexpand(true);
    label.set_xalign(0.);
    let value = gtk::Label::new(Some("100%"));
    value.add_css_class("numeric");
    row.append(&label);
    row.append(&value);
    body.append(&row);
    let devices = gtk::DropDown::from_strings(&["Системное устройство"]);
    devices.update_property(&[gtk::accessible::Property::Label(name)]);
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, obj| {
        let Some(item) = obj.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        item.set_child(Some(
            &gtk::Label::builder()
                .xalign(0.)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(28)
                .build(),
        ));
    });
    factory.connect_bind(|_, obj| {
        let Some(item) = obj.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        if let Some(text) = item.item().and_downcast::<gtk::StringObject>()
            && let Some(label) = item.child().and_downcast::<gtk::Label>()
        {
            label.set_text(&text.string());
            label.set_tooltip_text(Some(&text.string()));
        }
    });
    devices.set_factory(Some(&factory));
    body.append(&devices);
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0., 150., 1.);
    scale.set_value(100.);
    scale.set_tooltip_text(Some(name));
    scale.update_property(&[gtk::accessible::Property::Label(name)]);
    scale.add_mark(100., gtk::PositionType::Bottom, None);
    scale.connect_value_changed(move |slider| value.set_text(&format!("{:.0}%", slider.value())));
    body.append(&scale);
    (scale, devices)
}

impl Bar {
    fn sync_audio(&self, audio: &CallAudio, initial: bool, rebuild: bool) {
        self.syncing.set(true);
        if initial {
            self.speaker.set_value(audio.settings.speaker.into());
            self.microphone.set_value(audio.settings.microphone.into());
        }
        for (input, dropdown, id) in [
            (true, &self.input, &audio.settings.input),
            (false, &self.output, &audio.settings.output),
        ] {
            let names = gtk::StringList::new(&["Системное устройство"]);
            let mut selected = 0;
            for device in audio.devices.iter().filter(|d| d.input == input) {
                if &device.id == id {
                    selected = names.n_items();
                }
                names.append(&device.name);
            }
            // Replacing a DropDown model emits a deferred selected notification.
            // A selection acknowledgement must not rebuild its own model.
            if rebuild {
                dropdown.set_model(Some(&names));
            }
            if dropdown.selected() != selected {
                dropdown.set_selected(selected);
            }
        }
        self.syncing.set(false);
    }
    fn dismiss(&self) {
        if let Some(popup) = self.popup.take() {
            popup.destroy()
        }
    }
    pub(super) fn shutdown(&self) {
        self.dismiss();
        self.close_controls();
    }
    fn close_controls(&self) {
        if let Some(window) = self.controls.take() {
            if let Some(dialog) = window.visible_dialog() {
                dialog.force_close()
            }
            window.set_content(None::<&gtk::Widget>);
            window.destroy();
        }
    }
    fn show_controls(&self, parent: &adw::ApplicationWindow) {
        self.close_controls();
        let controls = adw::Window::builder()
            .title("Голосовой звонок")
            .default_width(340)
            .hide_on_close(true)
            .build();
        controls.set_content(Some(&self.toolbar));
        controls.set_application(parent.application().as_ref());
        self.controls.replace(Some(controls.clone()));
        controls.present();
    }
    pub fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        root.add_css_class("audio-panel");
        root.set_visible(false);
        let dial = icon_button("call-start-symbolic", "Позвонить");
        dial.set_visible(false);
        let labels = gtk::Box::new(gtk::Orientation::Vertical, 1);
        labels.set_hexpand(true);
        let title = gtk::Label::new(None);
        title.add_css_class("heading");
        let status = gtk::Label::new(None);
        status.add_css_class("numeric");
        status.add_css_class("caption");
        for label in [&title, &status] {
            label.set_xalign(0.);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            labels.append(label);
        }
        root.append(&labels);
        let answer = icon_button("call-start-symbolic", "Ответить");
        answer.add_css_class("suggested-action");
        let mute = icon_button("microphone-sensitivity-high-symbolic", "Выключить микрофон");
        let record = icon_button("media-record-symbolic", "Записать звонок");
        let end = icon_button("call-stop-symbolic", "Завершить звонок");
        let reopen = gtk::Button::with_label("К звонку");
        for b in [&answer, &reopen, &end] {
            b.set_valign(gtk::Align::Center);
            root.append(b);
        }
        let toolbar = adw::ToolbarView::new();
        let header = adw::HeaderBar::new();
        let refresh = icon_button("view-refresh-symbolic", "Обновить список устройств");
        header.pack_start(&refresh);
        toolbar.add_top_bar(&header);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
        body.add_css_class("playback-controls");
        body.set_margin_start(22);
        body.set_margin_end(22);
        body.set_margin_top(12);
        body.set_margin_bottom(20);
        let avatar = adw::Avatar::new(64, None, true);
        avatar.set_halign(gtk::Align::Center);
        body.append(&avatar);
        let caller = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["title-2"])
            .build();
        body.append(&caller);
        let clock = gtk::Label::builder()
            .css_classes(["numeric"])
            .wrap(true)
            .justify(gtk::Justification::Center)
            .margin_bottom(12)
            .build();
        body.append(&clock);
        let note = gtk::Label::builder()
            .wrap(true)
            .max_width_chars(30)
            .css_classes(["caption"])
            .build();
        body.append(&note);
        let (speaker, output) = volume_row(&body, "Звук собеседника");
        let (microphone, input) = volume_row(&body, "Микрофон");
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 18);
        buttons.set_halign(gtk::Align::Center);
        buttons.set_margin_top(8);
        let hangup = icon_button("call-stop-symbolic", "Завершить звонок");
        hangup.add_css_class("destructive-action");
        for button in [&mute, &hangup, &record] {
            button.add_css_class("circular");
            button.set_size_request(46, 46);
            buttons.append(button);
        }
        body.append(&buttons);
        toolbar.set_content(Some(&body));

        Self {
            popup: Default::default(),
            controls: Default::default(),
            toolbar,
            avatar,
            caller,
            clock,
            input,
            output,
            refresh,
            syncing: Cell::new(false),
            note,
            demo_audio: RefCell::new(CallAudio {
                devices: vec![
                    CallDevice {
                        input: true,
                        id: "demo-mic".into(),
                        name: "Микрофон гарнитуры · Демо".into(),
                    },
                    CallDevice {
                        input: false,
                        id: "demo-out".into(),
                        name: "Беспроводные наушники · Демо".into(),
                    },
                ],
                ..Default::default()
            }),
            speaker,
            microphone,
            reopen,
            hangup,
            root,
            dial,
            title,
            status,
            answer,
            mute,
            record,
            end,
            view: Default::default(),
            started: Cell::new(None),
            closing: Cell::new(false),
        }
    }
}
impl Ui {
    pub(super) fn call_target(&self) -> Option<i64> {
        let chat = self.chat_view(self.selection.get()?)?;
        (!chat.saved_messages && matches!(chat.kind, ChatKind::User | ChatKind::Contact))
            .then_some(chat.id)
    }
    pub(super) fn end_call_before_close(&self) -> bool {
        let Some(tg) = self.client.borrow().clone() else {
            return false;
        };
        let v = tg.call_view();
        if matches!(v.phase, CallPhase::Idle | CallPhase::Ended) {
            return false;
        }
        if !self.call_bar.closing.replace(true) {
            tg.call_action(v.serial, CallAction::End);
            // Keep Tokio and the window alive while the worker finalizes the WAV.
            let window = self.window.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                let Some(window) = window.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let next = tg.call_view();
                if !matches!(next.phase, CallPhase::Ended | CallPhase::Idle) {
                    if next.serial != v.serial {
                        tg.call_action(next.serial, CallAction::End);
                    }
                    return glib::ControlFlow::Continue;
                }
                window.close();
                glib::ControlFlow::Break
            });
        }
        true
    }
    pub(super) fn connect_calls(self: &Rc<Self>) {
        let bar = &self.call_bar;
        bar.dial.connect_clicked(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            move |_| {
                let Some(user) = ui.call_target() else { return };
                if ui.is_demo.get() {
                    let serial = ui.call_bar.view.borrow().serial + 1;
                    ui.render_call(CallView {
                        user,
                        serial,
                        phase: CallPhase::Active,
                        emojis: "🌻 🚲 🍎 🐈".into(),
                        ..Default::default()
                    });
                } else if let Some(tg) = ui.client.borrow().as_ref()
                    && let Err(e) = tg.dial(user, &ui.runtime)
                {
                    ui.toast(&e.to_string())
                }
            }
        ));
        bar.reopen.connect_clicked(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            move |_| if let Some(w) = ui.call_bar.controls.borrow().as_ref() {
                w.present()
            }
        ));
        bar.refresh.connect_clicked(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            move |_| {
                let serial = ui.call_bar.view.borrow().serial;
                ui.call_control(serial, CallAction::RefreshDevices);
            }
        ));
        for (input, dropdown) in [(true, &bar.input), (false, &bar.output)] {
            dropdown.connect_selected_notify(glib::clone!(
                #[weak(rename_to=ui)]
                self,
                move |list| {
                    let b = &ui.call_bar;
                    if b.syncing.get() {
                        return;
                    }
                    let v = b.view.borrow().clone();
                    let Some(audio) = v.audio.as_ref() else {
                        return;
                    };
                    let index = list.selected();
                    let id = if index == 0 {
                        String::new()
                    } else {
                        let Some(device) = audio
                            .devices
                            .iter()
                            .filter(|d| d.input == input)
                            .nth((index - 1) as usize)
                        else {
                            return;
                        };
                        device.id.clone()
                    };
                    ui.call_control(v.serial, CallAction::SelectDevice { input, id });
                }
            ));
        }
        for slider in [&bar.speaker, &bar.microphone] {
            slider.connect_value_changed(glib::clone!(
                #[weak(rename_to=ui)]
                self,
                move |_| {
                    let b = &ui.call_bar;
                    let v = b.view.borrow().clone();
                    if v.phase == CallPhase::Active && !b.syncing.get() {
                        ui.call_control(
                            v.serial,
                            CallAction::Levels {
                                speaker: b.speaker.value().round() as u8,
                                microphone: b.microphone.value().round() as u8,
                            },
                        );
                    }
                }
            ));
        }
        for button in [&bar.answer, &bar.end, &bar.hangup, &bar.mute, &bar.record] {
            button.connect_clicked(glib::clone!(
                #[weak(rename_to=ui)]
                self,
                move |button| {
                    let bar = &ui.call_bar;
                    let v = bar.view.borrow().clone();
                    let action = if button == &bar.end || button == &bar.hangup {
                        CallAction::End
                    } else if button == &bar.answer {
                        CallAction::Answer
                    } else if button == &bar.mute {
                        CallAction::Mute(!v.muted)
                    } else if v.recording {
                        CallAction::StopRecording
                    } else {
                        ui.choose_recording(v.serial);
                        return;
                    };
                    ui.call_control(v.serial, action);
                }
            ));
        }
        glib::timeout_add_local(
            Duration::from_millis(200),
            glib::clone!(
                #[weak(rename_to=ui)]
                self,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    if ui.window.upgrade().is_none() {
                        return glib::ControlFlow::Break;
                    }
                    if !ui.is_demo.get() {
                        let next = ui
                            .client
                            .borrow()
                            .as_ref()
                            .map(|tg| tg.call_view())
                            .unwrap_or_default();
                        if next != *ui.call_bar.view.borrow() {
                            ui.render_call(next)
                        }
                    }
                    ui.call_clock();
                    glib::ControlFlow::Continue
                }
            ),
        );
    }
    fn call_control(self: &Rc<Self>, serial: u64, action: CallAction) {
        if self.is_demo.get() {
            let mut v = self.call_bar.view.borrow().clone();
            if serial != v.serial {
                return;
            }
            match action {
                CallAction::Levels {
                    speaker,
                    microphone,
                } => {
                    let mut demo = self.call_bar.demo_audio.borrow_mut();
                    demo.settings.microphone = microphone;
                    demo.settings.speaker = speaker;
                    return;
                }
                CallAction::SelectDevice { input, id } => {
                    let mut demo = self.call_bar.demo_audio.borrow_mut();
                    if input {
                        demo.settings.input = id
                    } else {
                        demo.settings.output = id
                    }
                    demo.revision += 1;
                }
                CallAction::RefreshDevices => self.call_bar.demo_audio.borrow_mut().revision += 1,
                CallAction::Mute(on) => v.muted = on,
                CallAction::Answer => v.phase = CallPhase::Active,
                CallAction::End => {
                    v = CallView {
                        serial,
                        ..Default::default()
                    }
                }
                _ => return,
            }
            self.render_call(v);
        } else if let Some(tg) = self.client.borrow().as_ref() {
            tg.call_action(serial, action)
        }
    }
    fn choose_recording(self: &Rc<Self>, serial: u64) {
        if self.is_demo.get() {
            self.toast("В деморежиме звук не записывается");
            return;
        }
        let Some(window) = self.call_bar.controls.borrow().clone() else {
            return;
        };
        let dialog = adw::AlertDialog::new(
            Some("Записать разговор?"),
            Some(
                "Получите согласие собеседника. Telegram не предупредит его о записи. Оба голоса сохранятся в локальном файле WAV.",
            ),
        );
        dialog.add_responses(&[("cancel", "Отмена"), ("save", "Выбрать файл")]);
        dialog.set_close_response("cancel");
        let Some(tg) = self.client.borrow().clone() else {
            return;
        };
        glib::spawn_future_local(async move {
            if dialog.choose_future(Some(&window)).await != "save" {
                return;
            }
            let picker = gtk::FileDialog::builder()
                .title("Запись звонка")
                .initial_name("Звонок.wav")
                .build();
            if let Ok(file) = picker.save_future(Some(&window)).await
                && let Some(path) = file.path()
            {
                tg.call_action(serial, CallAction::Record(path));
            }
        });
    }
    fn call_clock(&self) {
        let b = &self.call_bar;
        if let Some(start) = b.started.get() {
            let v = b.view.borrow();
            let elapsed = start.elapsed().as_secs();
            let rec = if v.recording {
                "● ЗАПИСЬ  "
            } else {
                ""
            };
            let mute = if v.muted { "Без микр.  " } else { "" };
            let text = format!(
                "{rec}{mute}{:02}:{:02}  {}",
                elapsed / 60,
                elapsed % 60,
                v.emojis
            );
            if b.status.text() != text {
                b.status.set_text(&text);
                b.clock.set_text(&text);
                b.clock
                    .set_tooltip_text(Some("Сверьте эмодзи с собеседником"));
                b.status.set_tooltip_text(Some(&format!(
                    "Сверьте эмодзи с собеседником — {}",
                    v.emojis
                )));
            }
        }
    }
    fn incoming_popup(self: &Rc<Self>, name: &str, serial: u64) {
        let Some(parent) = self.window.upgrade() else {
            return;
        };
        let popup = gtk::Window::builder()
            .title("Входящий звонок")
            .decorated(false)
            .resizable(false)
            .default_width(336)
            .build();
        if parent.has_css_class("tgrust-pult") {
            crate::appearance::apply_pult(&popup)
        }
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 10);
        panel.add_css_class("alert-banner");
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row.set_margin_start(6);
        row.append(&adw::Avatar::new(42, Some(name), true));
        let labels = gtk::Box::new(gtk::Orientation::Vertical, 2);
        labels.set_hexpand(true);
        labels.set_valign(gtk::Align::Center);
        labels.append(
            &gtk::Label::builder()
                .label("Входящий звонок")
                .xalign(0.)
                .css_classes(["caption"])
                .build(),
        );
        labels.append(
            &gtk::Label::builder()
                .label(name)
                .single_line_mode(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .xalign(0.)
                .css_classes(["heading"])
                .build(),
        );
        row.append(&labels);
        let hide = icon_button("window-close-symbolic", "Скрыть уведомление");
        hide.add_css_class("flat");
        hide.set_valign(gtk::Align::Start);
        row.append(&hide);
        panel.append(&row);
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        actions.set_homogeneous(true);
        let answer = gtk::Button::with_label("Принять");
        answer.add_css_class("suggested-action");
        let decline = gtk::Button::with_label("Отклонить");
        decline.add_css_class("destructive-action");
        actions.append(&answer);
        actions.append(&decline);
        panel.append(&actions);
        popup.set_child(Some(&panel));
        for button in [&answer, &decline, &hide] {
            button.connect_clicked(glib::clone!(
                #[weak(rename_to=ui)]
                self,
                #[weak]
                popup,
                #[weak]
                answer,
                #[weak]
                decline,
                move |button| {
                    let b = &ui.call_bar;
                    if b.popup.borrow().as_ref() != Some(&popup) {
                        return;
                    }
                    b.dismiss();
                    if button == &answer {
                        ui.call_control(serial, CallAction::Answer)
                    } else if button == &decline {
                        ui.call_control(serial, CallAction::End)
                    }
                }
            ));
        }
        self.call_bar.popup.replace(Some(popup.clone()));
        #[cfg(windows)]
        {
            popup.set_focusable(false);
            self.accounts.alerts.incoming_call(&popup, &parent);
        }
        #[cfg(not(windows))]
        popup.present();
    }
    fn render_call(self: &Rc<Self>, mut v: CallView) {
        use CallPhase::*;
        let b = &self.call_bar;
        if v.phase == Active && self.is_demo.get() {
            v.audio = Some(Arc::new(b.demo_audio.borrow().clone()));
        }
        let prev = b.view.replace(v.clone());
        let ended = v.phase == Ended;
        let active = v.phase == Active;
        b.dial.set_sensitive(matches!(v.phase, Idle | Ended));
        b.root.set_visible(v.phase != Idle);
        if !active {
            b.started.set(None)
        }
        if v.phase != Incoming || v.serial != prev.serial {
            b.dismiss();
        }
        b.reopen.set_visible(active);
        b.end.set_visible(!active);
        if !active {
            b.close_controls();
        }
        if v.phase == Idle {
            return;
        }
        if active && b.started.get().is_none() {
            self.stop_audio();
            b.started.set(Some(Instant::now()))
        }
        let title = self
            .chat_view(v.user)
            .map(|c| c.title)
            .unwrap_or_else(|| format!("Пользователь {}", v.user));
        if v.phase == Incoming && (prev.phase != Incoming || prev.serial != v.serial) {
            self.incoming_popup(&title, v.serial);
        }
        if active
            && (prev.phase != Active || prev.serial != v.serial)
            && let Some(parent) = self.window.upgrade()
        {
            b.avatar.set_text(Some(&title));
            b.caller.set_text(&title);
            b.caller.set_tooltip_text(Some(&title));

            b.show_controls(&parent);
        }
        if active {
            b.note.set_text(&v.note);
            b.note.set_visible(!v.note.is_empty());
            let initial = prev.phase != Active || prev.serial != v.serial;
            if let Some(audio) = &v.audio
                && (initial || prev.audio.as_ref().map(|a| a.revision) != Some(audio.revision))
            {
                let rebuild = initial
                    || prev
                        .audio
                        .as_ref()
                        .is_none_or(|a| a.devices != audio.devices);
                b.sync_audio(audio, initial, rebuild);
            }
        }
        b.title.set_text(&title);
        b.title.set_tooltip_text(Some(&title));
        b.answer.set_visible(v.phase == Incoming);
        b.record.set_visible(active);
        b.mute.set_visible(active);
        let (mic, hint) = if v.muted {
            ("microphone-sensitivity-muted-symbolic", "Включить микрофон")
        } else {
            ("microphone-sensitivity-high-symbolic", "Выключить микрофон")
        };
        b.microphone.set_sensitive(!v.muted);
        b.mute.set_icon_name(mic);
        b.mute.set_tooltip_text(Some(hint));
        if v.recording {
            b.record.add_css_class("destructive-action");
            b.record.set_icon_name("media-playback-stop-symbolic");
            b.record.set_tooltip_text(Some("Остановить запись"))
        } else {
            b.record.remove_css_class("destructive-action");
            b.record.set_icon_name("media-record-symbolic");
            b.record.set_tooltip_text(Some("Записать звонок"))
        }
        if ended {
            b.end.remove_css_class("destructive-action");
            b.end.set_icon_name("window-close-symbolic");
            b.end.set_tooltip_text(Some("Закрыть"))
        } else {
            b.end.add_css_class("destructive-action");
            b.end.set_icon_name("call-stop-symbolic");
            b.end.set_tooltip_text(Some(if v.phase == Incoming {
                "Отклонить"
            } else {
                "Завершить звонок"
            }))
        }
        if active {
            self.call_clock();
            if !v.note.is_empty() && v.note != prev.note {
                self.toast(&v.note)
            }
        } else {
            let text = match v.phase {
                Incoming => "Входящий звонок",
                Dialing => "Вызов…",
                Ringing => "Идут гудки…",
                Connecting => "Соединение…",
                _ => &v.note,
            };
            b.status.set_text(text);
            b.status.set_tooltip_text(Some(text));
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires an isolated graphical display"]
fn voice_controls_follow_account_across_chats() {
    use super::bot_tests::{scene_at_width, settle};
    gtk::test_synced(|| {
        let (window, ui, root) = scene_at_width("io.github.skae798.tgrust.CallTest", 360);
        let b = &ui.call_bar;
        assert!(!b.dial.get_visible());
        ui.show_chat(5, None);
        assert!(b.dial.get_visible());
        let compact = super::bot_tests::named(&root, "compact-chat-actions")
            .unwrap()
            .downcast::<gtk::MenuButton>()
            .unwrap();
        compact.popup();
        let menu = compact.popover().unwrap();
        settle(|| menu.is_mapped());
        let dial = super::menu_tests::find_button(&menu, "Позвонить").unwrap();
        assert!(dial.is_visible());
        dial.emit_clicked();
        settle(|| b.root.is_mapped() && b.root.width() > 0);
        assert!(b.root.width() <= 360);
        let controls = b.controls.borrow().clone().unwrap();
        settle(|| controls.is_mapped() && b.record.is_visible());
        b.input.set_selected(1);
        b.output.set_selected(1);
        b.refresh.emit_clicked();
        assert_eq!(b.output.selected(), 1);
        b.speaker.set_value(70.);
        b.microphone.set_value(115.);
        settle(|| !ui.root.is_transition_running() && !menu.is_mapped());
        super::appearance_tests::paint(&window);
        super::menu_tests::snapshot(&controls, "voice-call");
        gtk::prelude::ActionGroupExt::activate_action(&window.application().unwrap(), "pult", None);
        super::appearance_tests::paint(&window);
        super::menu_tests::snapshot(&controls, "voice-pult");
        ui.show_chat(1, None);
        b.mute.emit_clicked();
        assert!(b.view.borrow().muted);
        assert!(!b.microphone.is_sensitive());
        assert_eq!(b.speaker.value(), 70.);
        controls.close();
        assert!(!controls.is_visible());
        b.reopen.emit_clicked();
        settle(|| controls.is_mapped());
        assert_eq!(b.microphone.value(), 115.);
        assert_eq!(b.view.borrow().user, 5);
        b.end.emit_clicked();
        assert!(!b.root.is_visible());
        ui.render_call(CallView {
            user: 5,
            serial: 2,
            phase: CallPhase::Incoming,
            ..Default::default()
        });
        let popup = b.popup.borrow().clone().unwrap();
        settle(|| popup.is_mapped() && popup.width() > 0);
        super::appearance_tests::paint(&window);
        super::menu_tests::snapshot(&popup, "incoming");
        // Outlive the ordinary six-second message banner with the main loop running.
        let wait = glib::MainLoop::new(None, false);
        let done = wait.clone();
        glib::timeout_add_local_once(Duration::from_millis(6300), move || done.quit());
        wait.run();
        assert!(popup.is_mapped());
        super::menu_tests::find_button(&popup, "Скрыть уведомление")
            .unwrap()
            .emit_clicked();
        assert!(b.popup.borrow().is_none());
        ui.render_call(CallView {
            user: 5,
            serial: 2,
            phase: CallPhase::Incoming,
            ..Default::default()
        });
        assert!(b.popup.borrow().is_none());
        ui.call_control(1, CallAction::End);
        assert!(b.answer.is_visible());
        b.answer.emit_clicked();
        assert_eq!(b.view.borrow().phase, CallPhase::Active);
        b.end.emit_clicked();
        for (serial, label) in [(3, "Принять"), (4, "Отклонить"), (5, "")] {
            ui.render_call(CallView {
                user: 5,
                serial,
                phase: CallPhase::Incoming,
                ..Default::default()
            });
            let popup = b.popup.borrow().clone().unwrap();
            if label.is_empty() {
                ui.render_call(CallView {
                    serial,
                    phase: CallPhase::Ended,
                    ..Default::default()
                })
            } else {
                super::menu_tests::find_button(&popup, label)
                    .unwrap()
                    .emit_clicked();
            }
            assert!(b.popup.borrow().is_none());
            assert_eq!(b.controls.borrow().is_some(), serial == 3);
            if serial == 3 {
                assert_eq!(b.microphone.value(), 115.);
                assert_eq!(b.speaker.value(), 70.);
                assert_eq!(b.input.selected(), 1);
                assert_eq!(b.output.selected(), 1);
                b.hangup.emit_clicked();
            }
        }
        window.close();
    })
}
