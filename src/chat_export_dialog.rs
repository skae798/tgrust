use std::cell::{Cell, RefCell};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use anyhow::{Result, ensure};
use gtk::glib;
use tokio::sync::watch;

use crate::model::{
    ChatExportOptions, ChatExportPhase, ChatExportProgress, ChatExportReport, ChatExportScope,
};

type ExportFuture = Pin<Box<dyn Future<Output = Result<ChatExportReport>> + Send>>;
type Run = Box<
    dyn Fn(
        ChatExportOptions,
        PathBuf,
        watch::Receiver<bool>,
        watch::Sender<ChatExportProgress>,
    ) -> ExportFuture,
>;
pub struct Context {
    pub runtime: tokio::runtime::Handle,
    pub run: Run,
}

struct State {
    context: Context,
    form: gtk::Box,
    scope: adw::ComboRow,
    days: adw::SpinRow,
    messages: adw::SpinRow,
    media: adw::SwitchRow,
    name: adw::EntryRow,
    status: gtk::Label,
    start: gtk::Button,
    cancel: gtk::Button,
    spinner: gtk::Spinner,
    window: glib::WeakRef<adw::ApplicationWindow>,
    chooser: RefCell<Option<glib::JoinHandle<()>>>,
    cancellation: RefCell<Option<watch::Sender<bool>>>,
    closed: Cell<bool>,
    busy: Cell<bool>,
}

pub fn open(window: &adw::ApplicationWindow, title: &str, context: Context) -> adw::Dialog {
    let (dialog, _) = build(window, title, context);
    dialog
}

fn build(
    window: &adw::ApplicationWindow,
    title: &str,
    context: Context,
) -> (adw::Dialog, Rc<State>) {
    let dialog = adw::Dialog::builder()
        .title("Сохранить переписку")
        .content_width(440)
        .content_height(580)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.set_margin_start(12);
    body.set_margin_end(12);
    body.set_margin_top(12);
    body.set_margin_bottom(18);
    let caption = gtk::Label::builder()
        .label(title)
        .wrap(true)
        .selectable(true)
        .xalign(0.0)
        .build();
    caption.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    body.append(&caption);
    let form = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let group = adw::PreferencesGroup::new();
    let scope = adw::ComboRow::builder()
        .title("Объём истории")
        .model(&gtk::StringList::new(&[
            "За последние сутки",
            "Последние сообщения",
            "Вся доступная история",
        ]))
        .build();
    scope.set_selected(2);
    group.add(&scope);
    let days = adw::SpinRow::with_range(1.0, 36_500.0, 1.0);
    days.set_title("Число суток");
    days.set_value(30.0);
    days.set_visible(false);
    group.add(&days);
    let messages = adw::SpinRow::with_range(1.0, 1_000_000_000.0, 100.0);
    messages.set_title("Число сообщений");
    messages.set_value(1000.0);
    messages.set_visible(false);
    group.add(&messages);
    let media = adw::SwitchRow::builder()
        .title("Скачать медиа")
        .subtitle("Фото, видео, аудио и доступные файлы")
        .build();
    group.add(&media);
    let name = adw::EntryRow::builder().title("Имя новой папки").build();
    let stamp = glib::DateTime::now_local()
        .ok()
        .and_then(|time| time.format("%Y-%m-%d-%H%M%S").ok())
        .map(|value| value.to_string())
        .unwrap_or_else(|| "export".into());
    name.set_text(&format!("Переписка-{stamp}"));
    group.add(&name);
    form.append(&group);
    let hint = gtk::Label::builder().label("HTML для чтения и JSON с исходными полями Telegram сохраняются вместе. Удалённые сообщения и прежние редакции недоступны. Содержимое сообщений с таймером пропускается. Архив содержит личные данные и не зашифрован.").wrap(true).xalign(0.0).css_classes(["dim-label"]).build();
    hint.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    form.append(&hint);
    body.append(&form);
    let spinner = gtk::Spinner::new();
    spinner.set_visible(false);
    body.append(&spinner);
    let status = gtk::Label::builder()
        .wrap(true)
        .selectable(true)
        .xalign(0.0)
        .build();
    status.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    body.append(&status);
    let start = gtk::Button::with_label("Выбрать папку и сохранить");
    start.add_css_class("suggested-action");
    body.append(&start);
    let cancel = gtk::Button::with_label("Отмена");
    cancel.set_visible(false);
    body.append(&cancel);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&body)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    toolbar.set_content(Some(&scroll));
    dialog.set_child(Some(&toolbar));
    let state = Rc::new(State {
        context,
        form,
        scope,
        days,
        messages,
        media,
        name,
        status,
        start,
        cancel,
        spinner,
        window: window.downgrade(),
        chooser: RefCell::new(None),
        cancellation: RefCell::new(None),
        closed: Cell::new(false),
        busy: Cell::new(false),
    });
    state.scope.connect_selected_notify(glib::clone!(
        #[weak]
        state,
        move |_| {
            state.days.set_visible(state.scope.selected() == 0);
            state.messages.set_visible(state.scope.selected() == 1);
        }
    ));
    state.start.connect_clicked(glib::clone!(
        #[weak]
        state,
        move |_| state.choose()
    ));
    state.cancel.connect_clicked(glib::clone!(
        #[weak]
        state,
        move |_| state.cancel()
    ));
    let closed_state = state.clone();
    dialog.connect_closed(move |_| {
        let state = &closed_state;
        state.closed.set(true);
        state.cancel();
    });
    dialog.present(Some(window));
    (dialog, state)
}

fn folder_name(name: &str) -> Result<&str> {
    ensure!(
        !name.chars().any(char::is_control),
        "Имя папки содержит управляющий символ"
    );
    let name = name.trim();
    ensure!(
        !name.is_empty()
            && name != "."
            && name != ".."
            && name.len() <= 200
            && !name
                .chars()
                .any(|ch| ch == '/' || ch == '\\' || ch.is_control()),
        "Укажите имя папки без разделителей пути (до 200 байт)"
    );
    Ok(name)
}

impl State {
    fn options(&self) -> ChatExportOptions {
        ChatExportOptions {
            scope: match self.scope.selected() {
                1 => ChatExportScope::LastMessages {
                    count: self.messages.value() as u64,
                },
                2 => ChatExportScope::All,
                _ => ChatExportScope::LastDays {
                    days: self.days.value() as u32,
                },
            },
            include_media: self.media.is_active(),
        }
    }
    fn set_busy(&self, busy: bool) {
        self.busy.set(busy);
        self.form.set_sensitive(!busy);
        self.start.set_sensitive(!busy);
        self.cancel.set_visible(busy);
        self.cancel.set_sensitive(busy);
        self.spinner.set_visible(busy);
        self.spinner.set_spinning(busy);
    }
    fn choose(self: &Rc<Self>) {
        if self.closed.get() || self.busy.get() {
            return;
        }
        let name = match folder_name(&self.name.text()) {
            Ok(name) => name.to_owned(),
            Err(error) => {
                self.status.set_text(&error.to_string());
                return;
            }
        };
        let options = self.options();
        let Some(window) = self.window.upgrade() else {
            return;
        };
        self.set_busy(true);
        self.status
            .set_text("Выберите родительскую папку. Будет создана новая папка архива.");
        let picker = gtk::FileDialog::builder()
            .title("Где сохранить переписку?")
            .accept_label("Выбрать")
            .build();
        let weak = Rc::downgrade(self);
        let task = glib::MainContext::default().spawn_local(async move {
            let selected = picker.select_folder_future(Some(&window)).await;
            if let Some(state) = weak.upgrade() {
                state.chooser.take();
                if state.closed.get() {
                    return;
                }
                match selected {
                    Ok(folder) => match folder.path() {
                        Some(parent) => state.begin(options, parent.join(name)),
                        None => {
                            state.set_busy(false);
                            state.status.set_text("Выберите локальную папку.");
                        }
                    },
                    Err(_) => {
                        state.set_busy(false);
                        state.status.set_text("Выбор папки отменён.");
                    }
                }
            }
        });
        self.chooser.replace(Some(task));
    }
    fn begin(self: &Rc<Self>, options: ChatExportOptions, destination: PathBuf) {
        if self.closed.get() || self.cancellation.borrow().is_some() {
            return;
        }
        self.set_busy(true);
        let (cancel, cancellation) = watch::channel(false);
        self.cancellation.replace(Some(cancel));
        let (progress, latest) = watch::channel(ChatExportProgress::default());
        let mut task = self.context.runtime.spawn((self.context.run)(
            options,
            destination,
            cancellation,
            progress,
        ));
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = loop {
                tokio::select! {
                    result = &mut task => break result.map_err(anyhow::Error::from).and_then(|result|result),
                    _ = glib::timeout_future(Duration::from_millis(100)) => {
                        if let Some(state) = weak.upgrade().filter(|state| !state.closed.get()) {
                            state.show_progress(*latest.borrow());
                        }
                    }
                }
            };
            if let Some(state) = weak.upgrade().filter(|state|!state.closed.get()) {
                state.cancellation.take();
                state.set_busy(false);
                match result {
                    Ok(report) => {
                        state.status.set_text(&format!("Сохранено сообщений: {}. Медиа: {}. Недоступных файлов: {}. Пропущено сообщений с таймером: {}.\nОткройте index.html или messages.json в папке:\n{}",report.counts.messages,report.counts.media_files,report.counts.unavailable_media,report.counts.omitted_timed_messages,report.directory.display()));
                        state.start.set_visible(false);
                        state.form.set_sensitive(false);
                    }
                    Err(error) => state.status.set_text(&format!("Архив не сохранён. {error:#}")),
                }
            }
        });
    }
    fn show_progress(&self, progress: ChatExportProgress) {
        let phase = match progress.phase {
            ChatExportPhase::Preparing => "Подготовка",
            ChatExportPhase::Messages => "Получение истории",
            ChatExportPhase::Media => "Скачивание медиа",
            ChatExportPhase::Finalizing => "Создание HTML и JSON",
        };
        self.status.set_text(&format!(
            "{phase}…\nСообщений: {} · Файлов: {} · Байт: {}\nПодготовлено для чтения: {}",
            progress.counts.messages,
            progress.counts.media_files,
            progress.counts.media_bytes,
            progress.rendered
        ));
    }
    fn cancel(&self) {
        if let Some(task) = self.chooser.take() {
            task.abort();
            self.set_busy(false);
        }
        if let Some(cancel) = self.cancellation.borrow().as_ref() {
            cancel.send_replace(true);
            self.cancel.set_sensitive(false);
            self.status.set_text("Отмена и удаление временного архива…");
        } else if !self.closed.get() {
            self.status.set_text("Выбор папки отменён.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn export_folder_name_is_a_single_local_component() {
        for name in ["", " ", ".", "..", "../chat", "a/b", "a\\b", "a\n", "a\0b"] {
            assert!(folder_name(name).is_err(), "{name:?}");
        }
        assert!(folder_name(&"x".repeat(201)).is_err());
        assert_eq!(folder_name(" Архив 01 ").unwrap(), "Архив 01");
    }

    fn settle(mut ready: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !ready() && std::time::Instant::now() < deadline {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(ready(), "Export UI did not settle");
    }
    fn window(suffix: &str) -> (adw::Application, adw::ApplicationWindow) {
        let app = crate::application(true);
        app.set_application_id(Some(&format!(
            "io.github.skae798.tgrust.Export{suffix}Test"
        )));
        app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
        app.register(None::<&gtk::gio::Cancellable>).unwrap();
        let window = adw::ApplicationWindow::builder()
            .application(&app)
            .default_width(360)
            .default_height(720)
            .build();
        window.present();
        (app, window)
    }
    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn export_dialog_saves_selected_demo_messages_with_media_in_a_narrow_window() {
        gtk::test_synced(|| {
            let (_app, window) = window("Save");
            let runtime = runtime();
            let (dialog, state) = build(
                &window,
                "Вымышленная переписка",
                Context {
                    runtime: runtime.handle().clone(),
                    run: Box::new(|options, path, cancel, progress| {
                        Box::pin(crate::chat_export::export_demo(
                            5,
                            "Вымышленная переписка".into(),
                            crate::demo::history(5),
                            options,
                            path,
                            cancel,
                            progress,
                        ))
                    }),
                },
            );
            settle(|| state.start.is_mapped());
            assert_eq!(state.options(), ChatExportOptions::default());
            state.scope.set_selected(1);
            state.messages.set_value(2.0);
            state.media.set_active(true);
            assert!(!state.days.is_visible());
            assert!(state.messages.is_visible());
            let options = state.options();
            assert_eq!(options.scope, ChatExportScope::LastMessages { count: 2 });
            assert!(options.include_media);
            assert!(state.start.grab_focus());
            assert!(state.start.width() <= window.width());
            let temporary = tempfile::tempdir().unwrap();
            let destination = temporary.path().join("archive");
            state.begin(options, destination.clone());
            assert!(!state.form.is_sensitive());
            settle(|| !state.busy.get());
            assert!(
                state.status.text().starts_with("Сохранено сообщений: 2."),
                "{}",
                state.status.text()
            );
            let json: serde_json::Value = serde_json::from_reader(
                std::fs::File::open(destination.join("messages.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(json["metadata"]["chat_id"], 5);
            assert_eq!(json["options"]["scope"]["count"], 2);
            assert_eq!(json["messages"].as_array().unwrap().len(), 2);
            assert_eq!(json["messages"][0]["id"], 2);
            assert_eq!(json["messages"][1]["id"], 3);
            assert_eq!(json["counts"]["media_files"], 2);
            for message in json["messages"].as_array().unwrap() {
                let media = &message["media"][0];
                assert_eq!(media["status"], "saved");
                assert!(destination.join(media["path"].as_str().unwrap()).is_file());
            }
            assert!(destination.join("index.html").is_file());
            assert!(destination.join("messages-000001.html").is_file());
            assert!(!state.start.is_visible());
            dialog.force_close();
            window.close();
        });
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn export_dialog_cancels_pending_work_and_allows_retry_without_retaining_the_dialog() {
        gtk::test_synced(|| {
            use std::sync::{
                Arc,
                atomic::{AtomicUsize, Ordering},
            };
            let (_app, window) = window("Cancel");
            let runtime = runtime();
            let cancelled = Arc::new(AtomicUsize::new(0));
            let observed = cancelled.clone();
            let (dialog, state) = build(
                &window,
                "Вымышленная переписка",
                Context {
                    runtime: runtime.handle().clone(),
                    run: Box::new(move |_, _, mut cancel, progress| {
                        let observed = observed.clone();
                        Box::pin(async move {
                            progress.send_replace(ChatExportProgress {
                                phase: ChatExportPhase::Messages,
                                ..Default::default()
                            });
                            while !*cancel.borrow_and_update() {
                                if cancel.changed().await.is_err() {
                                    break;
                                }
                            }
                            observed.fetch_add(1, Ordering::SeqCst);
                            anyhow::bail!("Экспорт отменён")
                        })
                    }),
                },
            );
            settle(|| state.start.is_mapped());
            state.scope.set_selected(2);
            assert_eq!(state.options().scope, ChatExportScope::All);
            assert!(!state.messages.is_visible() && !state.days.is_visible());
            let temporary = tempfile::tempdir().unwrap();
            let destination = temporary.path().join("cancelled");
            state.begin(state.options(), destination.clone());
            state.cancel.emit_clicked();
            settle(|| !state.busy.get());
            assert_eq!(cancelled.load(Ordering::SeqCst), 1);
            assert!(state.form.is_sensitive() && state.start.is_sensitive());
            assert!(!destination.exists());
            state.begin(state.options(), destination);
            let weak = Rc::downgrade(&state);
            dialog.force_close();
            drop(state);
            drop(dialog);
            settle(|| cancelled.load(Ordering::SeqCst) == 2);
            settle(|| weak.upgrade().is_none());
            window.close();
        });
    }
}
