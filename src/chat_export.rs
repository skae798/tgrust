mod demo;
mod render;
pub(crate) use demo::export_demo;
#[cfg(test)]
mod tests;

use std::fs::{File, OpenOptions};
use std::future::Future;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::watch;

use crate::model::ChatExportCounts;
use crate::model::{
    ChatExportOptions, ChatExportPhase, ChatExportProgress, ChatExportReport, ChatExportScope,
};
use crate::storage::PendingSave;

const PAGE_MESSAGES: u64 = 500;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Metadata {
    pub chat_id: i64,
    pub title: String,
    pub exported_at: i64,
    pub telegram_layer: i32,
    pub participants: Value,
    pub source: String,
    pub upper_message_id: Option<i32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Entry {
    pub id: i32,
    pub timestamp: i64,
    pub date_utc: String,
    pub sender_id: Option<i64>,
    pub sender: String,
    pub outgoing: bool,
    pub text: String,
    pub reply_to: Option<i32>,
    pub edited: bool,
    pub album: Option<i64>,
    pub summary: Vec<String>,
    pub omitted: Option<String>,
    pub telegram: Option<Value>,
    pub media: Vec<MediaFile>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct MediaFile {
    pub kind: String,
    pub telegram_id: Option<i64>,
    pub original_name: String,
    pub mime_type: String,
    pub expected_size: Option<u64>,
    pub path: Option<String>,
    pub bytes: Option<u64>,
    pub sha256: Option<String>,
    pub status: MediaStatus,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MediaStatus {
    NotRequested,
    Saved,
    Unavailable,
}

pub(crate) struct Row<M> {
    pub entry: Entry,
    pub downloads: Vec<M>,
}

pub(crate) struct Downloaded {
    pub bytes: u64,
    pub expected: Option<usize>,
    pub sha256: String,
}

pub(crate) trait Source: Send {
    type Media: Send + Sync;
    fn next(&mut self) -> impl Future<Output = Result<Option<Row<Self::Media>>>> + Send;
    fn download(
        &mut self,
        media: &Self::Media,
        output: &mut PendingSave,
        progress: &watch::Sender<ChatExportProgress>,
        counts: ChatExportCounts,
    ) -> impl Future<Output = Result<Downloaded>> + Send;
}

pub(crate) struct Cancellation {
    receiver: watch::Receiver<bool>,
    flag: Arc<AtomicBool>,
}

impl Cancellation {
    pub(crate) fn new(receiver: watch::Receiver<bool>) -> Self {
        Self {
            receiver,
            flag: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(crate) async fn wait<T>(&mut self, future: impl Future<Output = Result<T>>) -> Result<T> {
        if *self.receiver.borrow() {
            self.flag.store(true, Ordering::Release);
            bail!("Экспорт отменён");
        }
        tokio::select! {
            biased;
            _ = self.receiver.changed() => {
                self.flag.store(true, Ordering::Release);
                bail!("Экспорт отменён");
            }
            result = future => result,
        }
    }

    fn check(&self) -> Result<()> {
        check_cancelled(&self.flag)
    }
}

impl Drop for Cancellation {
    fn drop(&mut self) {
        self.flag.store(true, Ordering::Release);
    }
}

fn check_cancelled(flag: &AtomicBool) -> Result<()> {
    ensure!(!flag.load(Ordering::Acquire), "Экспорт отменён");
    Ok(())
}

#[derive(Clone, Copy)]
struct Page {
    newest: i32,
    oldest: i32,
}

struct Bundle {
    root: tempfile::TempDir,
    destination: PathBuf,
    spool: File,
    count: u64,
    pages: Vec<Page>,
}

impl Bundle {
    fn new(destination: PathBuf) -> Result<Self> {
        ensure!(!destination.try_exists()?, "Каталог архива уже существует");
        // symlink_metadata also rejects a dangling symlink at the destination.
        match std::fs::symlink_metadata(&destination) {
            Ok(_) => bail!("Путь архива уже существует"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let parent = destination
            .parent()
            .context("У архива нет родительского каталога")?;
        let root = tempfile::Builder::new()
            .prefix(".tgrust-export-")
            .tempdir_in(parent)?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
        std::fs::create_dir(root.path().join("media"))?;
        std::fs::set_permissions(
            root.path().join("media"),
            std::fs::Permissions::from_mode(0o700),
        )?;
        let spool = tempfile::tempfile_in(root.path())?;
        Ok(Self {
            root,
            destination,
            spool,
            count: 0,
            pages: Vec::new(),
        })
    }

    fn append(&mut self, entry: &Entry) -> Result<()> {
        let bytes = serde_json::to_vec(entry)?;
        self.spool.write_all(&bytes)?;
        let length = u64::try_from(bytes.len())?;
        self.spool.write_all(&length.to_le_bytes())?;
        if self.count.is_multiple_of(PAGE_MESSAGES) {
            self.pages.push(Page {
                newest: entry.id,
                oldest: entry.id,
            });
        } else {
            self.pages
                .last_mut()
                .context("Отсутствует страница архива")?
                .oldest = entry.id;
        }
        self.count += 1;
        Ok(())
    }

    fn finish(
        mut self,
        metadata: Metadata,
        options: ChatExportOptions,
        counts: ChatExportCounts,
        flag: Arc<AtomicBool>,
        progress: watch::Sender<ChatExportProgress>,
    ) -> Result<ChatExportReport> {
        check_cancelled(&flag)?;
        self.spool.flush()?;
        let mut end = self.spool.seek(SeekFrom::End(0))?;
        let mut json = BufWriter::new(create_file(&self.root.path().join("messages.json"))?);
        let header = serde_json::json!({"format":"tgrust_chat_export", "version":1,
            "order":"oldest_first", "selection_complete":true, "media_complete":options.include_media && counts.unavailable_media == 0,
            "metadata":metadata, "options":options, "counts":counts});
        let mut header = serde_json::to_vec(&header)?;
        ensure!(
            header.pop() == Some(b'}'),
            "Не удалось записать заголовок архива"
        );
        json.write_all(&header)?;
        json.write_all(b",\"messages\":[")?;
        let mut html: Option<BufWriter<File>> = None;
        let mut previous_page = None;
        for position in (0..self.count).rev() {
            check_cancelled(&flag)?;
            ensure!(end >= 8, "Повреждён временный журнал экспорта");
            self.spool.seek(SeekFrom::Start(end - 8))?;
            let mut suffix = [0; 8];
            self.spool.read_exact(&mut suffix)?;
            let length = u64::from_le_bytes(suffix);
            let start = (end - 8)
                .checked_sub(length)
                .context("Некорректная длина записи")?;
            self.spool.seek(SeekFrom::Start(start))?;
            let size = usize::try_from(length).context("Слишком большая запись экспорта")?;
            let mut bytes = Vec::new();
            bytes
                .try_reserve_exact(size)
                .context("Недостаточно памяти для сообщения")?;
            bytes.resize(size, 0);
            self.spool.read_exact(&mut bytes)?;
            let entry: Entry = serde_json::from_slice(&bytes)?;
            if position != self.count - 1 {
                json.write_all(b",")?;
            }
            json.write_all(&bytes)?;
            let page = position / PAGE_MESSAGES + 1;
            if previous_page != Some(page) {
                if let Some(mut file) = html.take() {
                    render::footer(&mut file)?;
                    file.flush()?;
                    file.get_ref().sync_all()?;
                }
                let mut file =
                    BufWriter::new(create_file(&self.root.path().join(page_name(page)))?);
                render::header(&mut file, &metadata, page, self.pages.len() as u64)?;
                html = Some(file);
                previous_page = Some(page);
            }
            render::entry(
                html.as_mut().context("Не открыта страница HTML")?,
                &entry,
                &self.pages,
            )?;
            end = start;
            if position.is_multiple_of(100) {
                progress.send_replace(ChatExportProgress {
                    phase: ChatExportPhase::Finalizing,
                    counts,
                    rendered: self.count - position,
                });
            }
        }
        ensure!(end == 0, "Некорректное число записей экспорта");
        if let Some(mut file) = html {
            render::footer(&mut file)?;
            file.flush()?;
            file.get_ref().sync_all()?;
        }
        json.write_all(b"]}\n")?;
        json.flush()?;
        json.get_ref().sync_all()?;
        let mut index = BufWriter::new(create_file(&self.root.path().join("index.html"))?);
        render::index(
            &mut index,
            &metadata,
            options,
            counts,
            self.pages.len() as u64,
        )?;
        index.flush()?;
        index.get_ref().sync_all()?;
        check_cancelled(&flag)?;
        rustix::fs::renameat_with(
            rustix::fs::CWD,
            self.root.path(),
            rustix::fs::CWD,
            &self.destination,
            rustix::fs::RenameFlags::NOREPLACE,
        )
        .context("Не удалось сохранить архив без перезаписи существующего пути")?;
        let _ = self.root.keep();
        Ok(ChatExportReport {
            directory: self.destination,
            counts,
        })
    }
}

fn create_file(path: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?)
}

fn page_name(page: u64) -> String {
    format!("messages-{page:06}.html")
}

fn media_extension(file: &MediaFile) -> String {
    let known = match file.mime_type.as_str() {
        "image/jpeg" => Some("jpg"),
        "image/png" => Some("png"),
        "image/webp" => Some("webp"),
        "image/gif" => Some("gif"),
        "image/avif" => Some("avif"),
        "video/mp4" => Some("mp4"),
        "video/webm" => Some("webm"),
        "audio/ogg" => Some("ogg"),
        "audio/mpeg" => Some("mp3"),
        "application/x-tgsticker" => Some("tgs"),
        "application/pdf" => Some("pdf"),
        _ => None,
    };
    known
        .map(str::to_owned)
        .or_else(|| {
            Path::new(&file.original_name)
                .extension()?
                .to_str()
                .filter(|extension| {
                    !extension.is_empty()
                        && extension.len() <= 10
                        && extension.bytes().all(|c| c.is_ascii_alphanumeric())
                })
                .map(str::to_ascii_lowercase)
        })
        .unwrap_or_else(|| "bin".into())
}

pub(crate) async fn run<S: Source>(
    mut source: S,
    mut metadata: Metadata,
    options: ChatExportOptions,
    destination: PathBuf,
    mut cancel: Cancellation,
    progress: watch::Sender<ChatExportProgress>,
) -> Result<ChatExportReport> {
    options.validate()?;
    cancel.check()?;
    let mut bundle = tokio::task::spawn_blocking(move || Bundle::new(destination)).await??;
    let mut counts = ChatExportCounts::default();
    let mut previous = None;
    let mut repeated = 0u32;
    let cutoff = match options.scope {
        ChatExportScope::LastDays { days } => {
            Some(metadata.exported_at.saturating_sub(i64::from(days) * 86400))
        }
        _ => None,
    };
    loop {
        cancel.check()?;
        if matches!(options.scope, ChatExportScope::LastMessages {count} if counts.messages >= count)
        {
            break;
        }
        let Some(mut row) = cancel.wait(source.next()).await? else {
            break;
        };
        if row.entry.id <= 0 || previous.is_some_and(|id| row.entry.id >= id) {
            repeated += 1;
            ensure!(repeated <= 1000, "История Telegram не продвигается");
            continue;
        }
        repeated = 0;
        previous = Some(row.entry.id);
        metadata.upper_message_id.get_or_insert(row.entry.id);
        if cutoff.is_some_and(|cutoff| row.entry.timestamp < cutoff) {
            break;
        }
        ensure!(
            row.entry.media.len() == row.downloads.len(),
            "Некорректное описание вложений"
        );
        if row.entry.omitted.is_some() {
            ensure!(
                row.entry.telegram.is_none()
                    && row.entry.text.is_empty()
                    && row.entry.media.is_empty(),
                "Временное содержимое попало в архив"
            );
            counts.omitted_timed_messages += 1;
        }
        if options.include_media {
            for (index, (file, media)) in row.entry.media.iter_mut().zip(&row.downloads).enumerate()
            {
                cancel.check()?;
                let relative = format!("media/{}-{index}.{}", row.entry.id, media_extension(file));
                let path = bundle.root.path().join(&relative);
                let mut output = PendingSave::new(path)?;
                progress.send_replace(ChatExportProgress {
                    phase: ChatExportPhase::Media,
                    counts,
                    rendered: 0,
                });
                let result = cancel
                    .wait(source.download(media, &mut output, &progress, counts))
                    .await;
                cancel.check()?;
                match result {
                    Ok(saved) => match cancel.wait(output.finish(saved.expected)).await {
                        Ok(()) => {
                            file.path = Some(relative);
                            file.bytes = Some(saved.bytes);
                            file.sha256 = Some(saved.sha256);
                            file.status = MediaStatus::Saved;
                            counts.media_files += 1;
                            counts.media_bytes = counts
                                .media_bytes
                                .checked_add(saved.bytes)
                                .context("Слишком большой архив")?;
                        }
                        Err(error) => {
                            file.status = MediaStatus::Unavailable;
                            file.error = Some(error.to_string());
                            counts.unavailable_media += 1;
                        }
                    },
                    Err(error) => {
                        file.status = MediaStatus::Unavailable;
                        file.error = Some(error.to_string());
                        counts.unavailable_media += 1;
                    }
                }
            }
        }
        bundle = cancel
            .wait(async move {
                tokio::task::spawn_blocking(move || {
                    bundle.append(&row.entry)?;
                    Ok(bundle)
                })
                .await?
            })
            .await?;
        counts.messages += 1;
        progress.send_replace(ChatExportProgress {
            phase: ChatExportPhase::Messages,
            counts,
            rendered: 0,
        });
    }
    progress.send_replace(ChatExportProgress {
        phase: ChatExportPhase::Finalizing,
        counts,
        rendered: 0,
    });
    let flag = cancel.flag.clone();
    cancel
        .wait(async move {
            tokio::task::spawn_blocking(move || {
                bundle.finish(metadata, options, counts, flag, progress)
            })
            .await?
        })
        .await
}
