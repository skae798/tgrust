use super::*;
use anyhow::{bail, ensure};
use gtk::gdk::{self, FileList, Texture};
use std::path::PathBuf;

enum Incoming {
    Files(Vec<PathBuf>),
    Image(Texture),
}

fn local_files(paths: Vec<PathBuf>) -> Result<Incoming> {
    ensure!(
        (1..=MAX_ALBUM_ITEMS).contains(&paths.len()),
        "Выберите от 1 до 10 вложений"
    );
    #[cfg(windows)]
    for path in &paths {
        use std::path::{Component, Prefix};
        ensure!(
            path.is_absolute()
                && matches!(path.components().next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))),
            "Выберите файлы на локальном диске"
        );
    }
    Ok(Incoming::Files(paths))
}

// Explorer can offer only CF_HDROP, which GDK on Windows does not always
// convert to text/uri-list. Copy the UTF-16 paths before closing the clipboard.
#[cfg(windows)]
fn explorer_files() -> Option<Result<Incoming>> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::{System::DataExchange::*, UI::Shell::DragQueryFileW};
    const CF_HDROP: u32 = 15;
    struct Clipboard;
    impl Drop for Clipboard {
        fn drop(&mut self) {
            // SAFETY: the guard is created only after OpenClipboard succeeds.
            unsafe {
                CloseClipboard();
            }
        }
    }
    // SAFETY: only query the format on an explicit paste, without taking ownership.
    if unsafe { IsClipboardFormatAvailable(CF_HDROP) } == 0 {
        return None;
    }
    Some((|| {
        // SAFETY: read-only access on this thread, released by the guard.
        ensure!(
            unsafe { OpenClipboard(std::ptr::null_mut()) } != 0,
            "Буфер обмена занят"
        );
        let _guard = Clipboard;
        // SAFETY: the borrowed handle remains valid while the clipboard is open.
        let handle = unsafe { GetClipboardData(CF_HDROP) };
        ensure!(!handle.is_null(), "Не удалось прочитать список файлов");
        // SAFETY: index UINT_MAX queries the number of files without a buffer.
        let count = unsafe { DragQueryFileW(handle, u32::MAX, std::ptr::null_mut(), 0) };
        ensure!(
            (1..=MAX_ALBUM_ITEMS as u32).contains(&count),
            "Выберите от 1 до 10 вложений"
        );
        let mut paths = Vec::new();
        for i in 0..count {
            // SAFETY: query size first, then provide room for the terminating NUL.
            let len = unsafe { DragQueryFileW(handle, i, std::ptr::null_mut(), 0) };
            ensure!(
                (1..=32767).contains(&len),
                "Не удалось прочитать путь файла"
            );
            let mut buf = vec![0; len as usize + 1];
            // SAFETY: buf has len + 1 writable UTF-16 units.
            let copied = unsafe { DragQueryFileW(handle, i, buf.as_mut_ptr(), len + 1) };
            ensure!(copied == len, "Не удалось прочитать путь файла");
            paths.push(std::ffi::OsString::from_wide(&buf[..len as usize]).into());
        }
        local_files(paths)
    })())
}

fn decode(value: &glib::Value) -> Result<Incoming> {
    if let Ok(files) = value.get::<FileList>() {
        let files = files.files();
        ensure!(
            (1..=MAX_ALBUM_ITEMS).contains(&files.len()),
            "Выберите от 1 до 10 вложений"
        );
        let paths = files
            .into_iter()
            .map(|file| file.path().context("Выберите локальные файлы"))
            .collect::<Result<_>>()?;
        local_files(paths)
    } else if let Ok(texture) = value.get::<Texture>() {
        ensure!(
            i64::from(texture.width()) * i64::from(texture.height()) <= 32_000_000,
            "Изображение больше 32 мегапикселей"
        );
        Ok(Incoming::Image(texture))
    } else {
        bail!("Не удалось прочитать вложение")
    }
}

fn clipboard_type(formats: &gdk::ContentFormats) -> Option<glib::Type> {
    if formats.contains_type(FileList::static_type()) || formats.contain_mime_type("text/uri-list")
    {
        Some(FileList::static_type())
    } else if formats.contains_type(Texture::static_type())
        || formats.contain_mime_type("image/png")
        || formats.contain_mime_type("image/jpeg")
    {
        Some(Texture::static_type())
    } else {
        None
    }
}

impl Ui {
    fn attachment_target(&self) -> Option<Conversation> {
        if !self.attach.is_sensitive()
            || !self.input.is_mapped()
            || self.chat_dialog_open()
            || (self.split.is_collapsed() && !self.split.shows_content())
        {
            return None;
        }
        self.conversation()
    }

    pub(super) fn install_attachment_input(self: &Rc<Self>, window: &adw::ApplicationWindow) {
        let drop = gtk::DropTarget::new(FileList::static_type(), gdk::DragAction::COPY);
        drop.set_types(&[FileList::static_type(), Texture::static_type()]);
        drop.set_propagation_phase(gtk::PropagationPhase::Capture);
        drop.set_name(Some("attachment-drop"));
        drop.connect_enter(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            #[upgrade_or]
            gdk::DragAction::empty(),
            move |_, _, _| {
                if ui.attachment_target().is_some() {
                    ui.attach.add_css_class("suggested-action");
                    gdk::DragAction::COPY
                } else {
                    gdk::DragAction::empty()
                }
            }
        ));
        drop.connect_leave(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            move |_| ui.attach.remove_css_class("suggested-action")
        ));
        drop.connect_drop(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            #[upgrade_or]
            false,
            move |_, value, _, _| {
                ui.attach.remove_css_class("suggested-action");
                let Some(target) = ui.attachment_target() else {
                    return false;
                };
                match decode(value) {
                    Ok(input) => {
                        ui.append_attachments(target, std::future::ready(Ok(input)));
                        ui.input.grab_focus();
                        true
                    }
                    Err(err) => {
                        ui.toast(&err.to_string());
                        false
                    }
                }
            }
        ));
        window.add_controller(drop);
        self.input.connect_paste_clipboard(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            move |input| {
                let clipboard = input.clipboard();
                #[cfg(windows)]
                if !clipboard.is_local()
                    && let Some(files) = explorer_files()
                {
                    input.stop_signal_emission_by_name("paste-clipboard");
                    if let Some(target) = ui.attachment_target() {
                        ui.append_attachments(target, std::future::ready(files));
                    }
                    return;
                }
                let Some(kind) = clipboard_type(&clipboard.formats()) else {
                    return;
                };
                input.stop_signal_emission_by_name("paste-clipboard");
                let Some(target) = ui.attachment_target() else {
                    return;
                };
                let (sender, receiver) = oneshot::channel();
                ui.append_attachments(target, async move {
                    receiver.await.context("Вставка отменена")?
                });
                clipboard.read_value_async(
                    kind,
                    glib::Priority::DEFAULT,
                    None::<&gtk::gio::Cancellable>,
                    move |result| {
                        let _ = sender.send(
                            result
                                .context("Не удалось прочитать буфер обмена")
                                .and_then(|value| decode(&value)),
                        );
                    },
                );
            }
        ));
    }

    fn append_attachments(
        self: &Rc<Self>,
        target: Conversation,
        incoming: impl Future<Output = Result<Incoming>> + Send + 'static,
    ) {
        let mut items = self
            .uploads
            .borrow()
            .get(&target)
            .cloned()
            .unwrap_or_default();
        self.prepare_uploads(target, move |cancelled| async move {
            let input = incoming.await?;
            let count = match &input {
                Incoming::Files(paths) => paths.len(),
                Incoming::Image(_) => 1,
            };
            ensure!(
                items.len() + count <= MAX_ALBUM_ITEMS,
                "Можно прикрепить до 10 вложений"
            );
            match input {
                Incoming::Files(paths) => {
                    for path in paths {
                        let item = Upload::load(path, UploadKind::File, cancelled.clone())
                            .await?
                            .detect(cancelled.clone())
                            .await?;
                        items.push(item);
                    }
                }
                Incoming::Image(texture) => {
                    items.push(Upload::from_image(texture, items.len() + 1, cancelled).await?)
                }
            }
            ensure!(
                items
                    .windows(2)
                    .all(|pair| pair[0].kind.album_compatible(pair[1].kind)),
                "Фото и видео, музыку, GIF и документы отправляйте отдельными группами"
            );
            Ok(items)
        });
    }

    pub(super) fn update_attachment_summary(&self, items: Option<&[Upload]>) {
        let Some(items) = items else {
            self.upload_preview_source.take();
            self.upload_preview.clear();
            self.upload_preview.set_visible(false);
            self.upload_name.set_text("Подготавливаем вложения…");
            self.upload_name.set_tooltip_text(None);
            return;
        };
        let names = items
            .iter()
            .map(|item| match item.kind {
                UploadKind::File => item.name.clone(),
                UploadKind::Photo => format!("Фото · {}", item.name),
                UploadKind::Video { .. } => format!("Видео · {}", item.name),
                UploadKind::Audio { .. } => format!("Музыка · {}", item.name),
                UploadKind::Gif => format!("GIF · {}", item.name),
            })
            .collect::<Vec<_>>();
        let label = names.join(", ");
        let source = items.last().and_then(|item| item.preview.clone());
        if self.upload_name.text() == label
            && self.upload_preview_source.borrow().as_ref() == source.as_ref()
        {
            return;
        }
        self.upload_name.set_text(&label);
        self.upload_name.set_tooltip_text(Some(&names.join("\n")));
        self.upload_preview_source.replace(source.clone());
        let preview =
            source.and_then(|bytes| Texture::from_bytes(&glib::Bytes::from_owned(bytes)).ok());
        self.upload_preview.set_paintable(preview.as_ref());
        self.upload_preview.set_visible(preview.is_some());
    }
}

pub(super) struct Transfer {
    target: Conversation,
    total: u64,
    ends: Vec<u64>,
    accepted: watch::Receiver<u64>,
}

impl Ui {
    pub(super) fn start_upload_progress(
        self: &Rc<Self>,
        target: Conversation,
        uploads: &[Upload],
    ) -> Option<watch::Sender<u64>> {
        if uploads.is_empty() {
            return None;
        }
        let mut total = 0;
        let ends = uploads
            .iter()
            .map(|item| {
                total += item.size() as u64;
                total
            })
            .collect();
        let (tx, mut rx) = watch::channel(0);
        self.upload_transfer.replace(Some(Transfer {
            target,
            total,
            ends,
            accepted: rx.clone(),
        }));
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            while rx.changed().await.is_ok() {
                let Some(ui) = weak.upgrade() else { break };
                // Always render the current transfer. An older callback may run after retry.
                ui.update_upload_progress();
            }
        });
        Some(tx)
    }

    pub(super) fn update_upload_progress(&self) {
        let current = self.upload_transfer.borrow();
        let active = current
            .as_ref()
            .filter(|progress| Some(progress.target) == self.conversation());
        self.remove_upload.set_sensitive(active.is_none());
        self.upload_meter.set_visible(active.is_some());
        let Some(transfer) = active else { return };
        let bytes = (*transfer.accepted.borrow()).min(transfer.total);
        let total = transfer.total.max(1);
        let count = transfer.ends.len();
        let text = if bytes == total {
            "Ждём подтверждения…".to_owned()
        } else {
            let percent = bytes * 100 / total;
            if count == 1 {
                format!("Отправка · {percent}%")
            } else {
                let index = transfer.ends.partition_point(|end| *end <= bytes) + 1;
                format!("Файл {index} из {count} · {percent}%")
            }
        };
        self.upload_meter.set_fraction(bytes as f64 / total as f64);
        self.upload_meter.set_text(Some(&text));
        self.upload_meter
            .set_tooltip_text(Some(&format!("Принято Telegram: {bytes} из {total} байт")));
    }
}
