use super::*;
use crate::model::DownloadProgress;

struct Row {
    root: gtk::Box,
    meter: gtk::ProgressBar,
    status: gtk::Label,
    action: gtk::Button,
    icon: gtk::Image,
}

impl Row {
    fn new(name: &str, ui: &Rc<Ui>) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        root.add_css_class("composer");
        root.add_css_class("download-row");
        let icon = gtk::Image::from_icon_name("folder-download-symbolic");
        let details = gtk::Box::new(gtk::Orientation::Vertical, 2);
        details.set_hexpand(true);
        let title = label(name, "heading");
        title.set_single_line_mode(true);
        title.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        title.set_tooltip_text(Some(name));
        let status = label("Подключение…", "caption");
        status.set_ellipsize(gtk::pango::EllipsizeMode::End);
        status.set_single_line_mode(true);
        let meter = gtk::ProgressBar::new();
        meter.add_css_class("upload-meter");
        meter.set_widget_name("download-progress");
        meter.set_pulse_step(0.08);
        meter.update_property(&[gtk::accessible::Property::Label("Скачивание вложения")]);
        details.append(&title);
        details.append(&status);
        details.append(&meter);
        let action = icon_button("process-stop-symbolic", "Отменить скачивание");
        action.set_valign(gtk::Align::Center);
        action.connect_clicked(glib::clone!(
            #[weak(rename_to=ui)]
            ui,
            move |_| ui.download_action()
        ));
        root.append(&icon);
        root.append(&details);
        root.append(&action);
        Self {
            root,
            meter,
            status,
            action,
            icon,
        }
    }

    fn paint(&self, state: DownloadProgress) {
        let received = glib::format_size(state.written);
        let text = match state.total {
            Some(total) if state.written >= total => {
                self.meter.set_fraction(1.0);
                format!("Сохранение · {received}")
            }
            Some(total) => {
                let fraction = state.written as f64 / total as f64;
                self.meter.set_fraction(fraction);
                let percent = (fraction * 100.0).floor() as u32;
                format!("{percent}% · {received} из {}", glib::format_size(total))
            }
            None => {
                self.meter.pulse();
                if state.written == 0 {
                    "Подготовка скачивания…".into()
                } else {
                    format!("Скачано · {received}")
                }
            }
        };
        self.status.set_text(&text);
        self.status.set_tooltip_text(Some(&text));
    }

    fn finish(&self, result: &Result<bool>) {
        let (icon, text) = match result {
            Ok(true) => ("emblem-ok-symbolic", "Вложение сохранено".to_owned()),
            Ok(false) => ("process-stop-symbolic", "Скачивание отменено".to_owned()),
            Err(error) => {
                self.status.add_css_class("error");
                (
                    "dialog-error-symbolic",
                    format!("Ошибка скачивания · {error}"),
                )
            }
        };
        self.meter.set_visible(false);
        self.icon.set_icon_name(Some(icon));
        self.status.set_text(&text);
        self.status.set_tooltip_text(Some(&text));
        self.action.set_icon_name("window-close-symbolic");
        self.action.set_tooltip_text(Some("Закрыть"));
        self.action.set_sensitive(true);
    }
}

pub(super) struct Transfer {
    ui: std::rc::Weak<Ui>,
    name: String,
    main: Row,
    viewer: RefCell<Option<(glib::WeakRef<adw::ToolbarView>, Row)>>,
    cancel: RefCell<Option<oneshot::Sender<()>>>,
    progress: watch::Receiver<DownloadProgress>,
}

impl Transfer {
    pub(super) fn show_in(&self, toolbar: Option<&adw::ToolbarView>) {
        let (Some(toolbar), Some(ui)) = (toolbar, self.ui.upgrade()) else {
            return;
        };
        self.detach_viewer();
        let row = Row::new(&self.name, &ui);
        row.paint(*self.progress.borrow());
        toolbar.add_bottom_bar(&row.root);
        self.viewer.replace(Some((toolbar.downgrade(), row)));
    }

    fn detach_viewer(&self) {
        if let Some((weak, row)) = self.viewer.take()
            && let Some(toolbar) = weak.upgrade()
        {
            toolbar.remove(&row.root);
        }
    }

    fn rows(&self, update: impl Fn(&Row)) {
        update(&self.main);
        if let Some((_, row)) = self.viewer.borrow().as_ref() {
            update(row);
        }
    }
}

impl Ui {
    fn show_download_bar(self: &Rc<Self>, visible: bool) {
        if self.download_bar.is_visible() == visible {
            return;
        }
        // The row changes the viewport height. Keep readers at their current
        // message and keep the latest message visible when following the tail.
        if self.loaded.get() && self.scroll.is_mapped() && self.history_scroll.get().is_none() {
            self.set_history_position(if self.follow_live_history() {
                HistoryScroll::Bottom
            } else {
                self.history_position()
            });
        }
        self.download_bar.set_visible(visible);
    }

    pub(super) fn begin_download(
        self: &Rc<Self>,
        name: &str,
        viewer: Option<&adw::ToolbarView>,
    ) -> (watch::Sender<DownloadProgress>, oneshot::Receiver<()>) {
        self.clear_download();
        self.downloading.set(true);
        let (sender, progress) = watch::channel(DownloadProgress::default());
        let (cancel, cancelled) = oneshot::channel();
        let transfer = Rc::new(Transfer {
            ui: Rc::downgrade(self),
            name: name.into(),
            main: Row::new(name, self),
            viewer: RefCell::default(),
            cancel: RefCell::new(Some(cancel)),
            progress,
        });
        self.download_bar.append(&transfer.main.root);
        self.show_download_bar(true);
        transfer.show_in(viewer);
        self.download.replace(Some(transfer.clone()));
        // Sample the latest byte count at most ten times per second. No queued
        // redraw per chunk, and no old transfer can update a newer row.
        glib::timeout_add_local(
            Duration::from_millis(100),
            glib::clone!(
                #[weak]
                transfer,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    if transfer.cancel.borrow().is_none() {
                        return glib::ControlFlow::Break;
                    }
                    let state = *transfer.progress.borrow();
                    transfer.rows(|row| row.paint(state));
                    glib::ControlFlow::Continue
                }
            ),
        );
        (sender, cancelled)
    }

    fn download_action(self: &Rc<Self>) {
        if !self.downloading.get() {
            self.clear_download();
            return;
        }
        if let Some(transfer) = self.download.borrow().as_ref()
            && let Some(cancel) = transfer.cancel.take()
        {
            transfer.rows(|row| {
                row.action.set_sensitive(false);
                row.status.set_text("Отмена…");
            });
            let _ = cancel.send(());
        }
    }

    fn clear_download(self: &Rc<Self>) {
        if let Some(transfer) = self.download.take() {
            self.show_download_bar(false);
            self.download_bar.remove(&transfer.main.root);
            transfer.detach_viewer();
        }
    }

    pub(super) fn finish_download(self: &Rc<Self>, result: Result<bool>) {
        self.downloading.set(false);
        let Some(transfer) = self.download.borrow().clone() else {
            return;
        };
        transfer.cancel.take();
        transfer.rows(|row| row.finish(&result));
        if result.is_ok() {
            glib::timeout_add_local_once(
                Duration::from_secs(3),
                glib::clone!(
                    #[weak(rename_to=ui)]
                    self,
                    #[weak]
                    transfer,
                    move || {
                        if ui
                            .download
                            .borrow()
                            .as_ref()
                            .is_some_and(|current| Rc::ptr_eq(current, &transfer))
                        {
                            ui.clear_download();
                        }
                    }
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::bot_tests::{scene_at_width, settle};
    use super::super::menu_tests::snapshot;
    use super::*;

    #[test]
    #[ignore = "requires an isolated graphical display"]
    fn download_row_preserves_editor_history_and_cancel_across_chats() {
        gtk::test_synced(|| {
            let (window, ui, _) = scene_at_width("io.github.skae798.tgrust.DownloadRow", 360);
            ui.show_chat(1, None);
            ui.input.buffer().set_text("Черновик остаётся доступным");
            settle(|| ui.history_scroll.get().is_none() && ui.input.is_mapped());
            let viewer = adw::ToolbarView::new();
            let (tx, mut cancelled) =
                ui.begin_download("Архив материалов проекта — декабрь 2026.zip", Some(&viewer));
            let transfer = ui.download.borrow().clone().unwrap();
            let row = &transfer.main;
            tx.send_replace(DownloadProgress {
                written: 24 * 1024 * 1024,
                total: Some(64 * 1024 * 1024),
            });
            settle(|| {
                row.meter.is_mapped()
                    && row.meter.fraction() == 0.375
                    && ui.history_scroll.get().is_none()
            });
            assert!(row.status.text().contains("37%"));
            assert_eq!(
                transfer
                    .viewer
                    .borrow()
                    .as_ref()
                    .unwrap()
                    .1
                    .meter
                    .fraction(),
                0.375
            );
            for theme in ["default", "pult"] {
                if theme == "pult" {
                    window.add_css_class("tgrust-pult");
                }
                let ready = Rc::new(Cell::new(false));
                after_layout(&window, {
                    let ready = ready.clone();
                    move || ready.set(true)
                });
                settle(|| ready.get());
                let bar = row.root.compute_bounds(&window).unwrap();
                let scroll = ui.scroll.compute_bounds(&window).unwrap();
                let input = ui.input.compute_bounds(&window).unwrap();
                assert!(window.width() <= 360 && scroll.height() > 0.0);
                assert!(
                    scroll.y() + scroll.height() <= bar.y() && bar.y() + bar.height() <= input.y()
                );
                snapshot(&window, &format!("download-{theme}"));
            }
            ui.show_chat(7, None);
            settle(|| ui.history_scroll.get().is_none() && row.root.is_mapped());
            assert_eq!(row.meter.fraction(), 0.375);
            ui.show_chat(1, None);
            settle(|| ui.history_scroll.get().is_none());
            assert_eq!(
                editor_text(&ui.input.buffer()).text,
                "Черновик остаётся доступным"
            );
            tx.send_replace(DownloadProgress {
                written: 123,
                total: None,
            });
            settle(|| row.status.text().contains("Скачано"));
            row.action.emit_clicked();
            assert!(cancelled.try_recv().is_ok());
            ui.finish_download(Ok(false));
            assert!(row.status.text().contains("отменено"));
            let (_next, _cancel) = ui.begin_download("Следующий.zip", None);
            assert!(transfer.viewer.borrow().is_none());
            ui.finish_download(Err(anyhow::anyhow!("Нет места")));
            let next = ui.download.borrow().clone().unwrap();
            assert!(next.main.status.text().contains("Нет места"));
            next.main.action.emit_clicked();
            assert!(!ui.download_bar.is_visible());
            window.close();
        });
    }
}
