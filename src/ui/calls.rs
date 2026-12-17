use super::*;
use crate::model::{CallAction, CallPhase, CallView, ChatKind};

pub(super) struct Bar {
    pub root: gtk::Box,
    pub dial: gtk::Button,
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
impl Bar {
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
        for b in [&answer, &mute, &record, &end] {
            b.set_valign(gtk::Align::Center);
            b.add_css_class("circular");
            root.append(b);
        }
        Self {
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
        for button in [&bar.answer, &bar.end, &bar.mute, &bar.record] {
            button.connect_clicked(glib::clone!(
                #[weak(rename_to=ui)]
                self,
                move |button| {
                    let bar = &ui.call_bar;
                    let v = bar.view.borrow().clone();
                    let action = if button == &bar.end {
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
        let Some(window) = self.window.upgrade() else {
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
                b.status.set_tooltip_text(Some(&format!(
                    "Сверьте эмодзи с собеседником — {}",
                    v.emojis
                )));
            }
        }
    }
    fn render_call(self: &Rc<Self>, v: CallView) {
        use CallPhase::*;
        let b = &self.call_bar;
        let prev = b.view.replace(v.clone());
        let ended = v.phase == Ended;
        let active = v.phase == Active;
        b.dial.set_sensitive(matches!(v.phase, Idle | Ended));
        b.root.set_visible(v.phase != Idle);
        if !active {
            b.started.set(None)
        }
        if v.phase == Idle {
            return;
        }
        if v.phase == Incoming
            && prev.phase != Incoming
            && let Some(window) = self.window.upgrade()
        {
            #[cfg(windows)]
            self.accounts.alerts.incoming_call();
            window.present()
        }
        if active && b.started.get().is_none() {
            self.stop_audio();
            b.started.set(Some(Instant::now()))
        }
        let title = self
            .chat_view(v.user)
            .map(|c| c.title)
            .unwrap_or_else(|| format!("Пользователь {}", v.user));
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
        assert!(b.record.is_visible());
        settle(|| !ui.root.is_transition_running() && !menu.is_mapped());
        super::appearance_tests::paint(&window);
        super::menu_tests::snapshot(&window, "voice-call");
        gtk::prelude::ActionGroupExt::activate_action(&window.application().unwrap(), "pult", None);
        super::appearance_tests::paint(&window);
        super::menu_tests::snapshot(&window, "voice-pult");
        ui.show_chat(1, None);
        b.mute.emit_clicked();
        assert!(b.view.borrow().muted);
        assert_eq!(b.view.borrow().user, 5);
        b.end.emit_clicked();
        assert!(!b.root.is_visible());
        ui.render_call(CallView {
            user: 5,
            serial: 2,
            phase: CallPhase::Incoming,
            ..Default::default()
        });
        ui.call_control(1, CallAction::End);
        assert!(b.answer.is_visible());
        b.answer.emit_clicked();
        assert_eq!(b.view.borrow().phase, CallPhase::Active);
        b.end.emit_clicked();
        window.close();
    })
}
