//! Owner-scoped media capabilities. Sources stay native; a loopback HTTP/1
//! transport streams bounded binary chunks to WebKit/GStreamer with backpressure.
use crate::{api, uploads::Owner};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU16, Ordering},
    },
    time::Duration,
};
use tgrust::{
    media_stream::StreamReader,
    model::{PlaybackProgress, PlaybackSource},
};
use tokio::{
    runtime::Handle,
    sync::{OwnedSemaphorePermit, Semaphore, watch},
};

mod http;
pub use http::Server;

const MAX_SOURCES: usize = 4;
const CHUNK: usize = 256 * 1024;
#[derive(Default)]
struct State {
    entries: HashMap<String, Arc<Entry>>,
    pending: HashMap<Owner, Pending>,
    cancelled: HashSet<(Owner, String)>,
}
struct Pending {
    id: String,
    message: i32,
    connection: u64,
    stop: watch::Sender<bool>,
    progress: watch::Sender<PlaybackProgress>,
}
struct Inner {
    state: Mutex<State>,
    preparations: Arc<Semaphore>,
    files: Arc<Semaphore>,
    port: AtomicU16,
}
#[derive(Clone)]
pub struct Playback(Arc<Inner>);
impl Default for Playback {
    fn default() -> Self {
        Self(Arc::new(Inner {
            state: Mutex::default(),
            preparations: Arc::new(Semaphore::new(2)),
            files: Arc::new(Semaphore::new(4)),
            port: AtomicU16::new(0),
        }))
    }
}
pub struct Preparation {
    finished: AtomicBool,
    store: Playback,
    owner: Owner,
    id: String,
    stop: watch::Sender<bool>,
    pub progress: watch::Sender<PlaybackProgress>,
    _permit: OwnedSemaphorePermit,
}
impl Drop for Preparation {
    fn drop(&mut self) {
        if self.finished.load(Ordering::Acquire) {
            return;
        }
        self.stop.send_replace(true);
        let mut state = self.store.0.state.lock().unwrap_or_else(|e| e.into_inner());
        if state
            .pending
            .get(&self.owner)
            .is_some_and(|p| p.id == self.id && p.stop.same_channel(&self.stop))
        {
            state.pending.remove(&self.owner);
        }
    }
}
struct Entry {
    owner: Owner,
    connection: u64,
    message: i32,
    request: String,
    source: PlaybackSource,
    reader: Option<StreamReader>,
    size: u64,
    mime: &'static str,
    stop: watch::Sender<bool>,
    connection_stop: watch::Receiver<bool>,
    files: Arc<Semaphore>,
}
impl Entry {
    fn revoke(&self) {
        self.stop.send_replace(true);
        if let PlaybackSource::Stream(_, source) = &self.source {
            source.cancel();
        }
    }
    async fn read(self: &Arc<Self>, offset: u64, count: usize) -> Result<Vec<u8>> {
        ensure!(
            offset <= self.size && count <= CHUNK,
            "Неверный диапазон медиа"
        );
        ensure!(
            !*self.stop.borrow() && !*self.connection_stop.borrow(),
            "Медиа закрыто"
        );
        let mut stop = self.stop.subscribe();
        let mut connection = self.connection_stop.clone();
        let work = async {
            if let Some(reader) = &self.reader {
                return reader.read_range(offset, count).await;
            }
            let permit = self
                .files
                .clone()
                .try_acquire_owned()
                .context("Чтение файлов занято")?;
            let entry = self.clone();
            tokio::task::spawn_blocking(move || -> Result<_> {
                let _permit = permit;
                use std::os::unix::fs::FileExt;
                let PlaybackSource::File(file) = &entry.source else {
                    anyhow::bail!("Нет файла")
                };
                let mut result = vec![0; count.min((entry.size - offset) as usize)];
                let mut read = 0;
                while read < result.len() {
                    ensure!(
                        !*entry.stop.borrow() && !*entry.connection_stop.borrow(),
                        "Чтение отменено"
                    );
                    let got = file
                        .file
                        .read_at(&mut result[read..], offset + read as u64)?;
                    ensure!(got > 0, "Неполный файл медиа");
                    read += got;
                }
                Ok(result)
            })
            .await?
        };
        tokio::select! {
            biased;
            _ = stop.changed() => anyhow::bail!("Медиа закрыто"),
            _ = connection.changed() => anyhow::bail!("Соединение закрыто"),
            result = tokio::time::timeout(Duration::from_secs(30), work) => result.context("Медиа не ответило вовремя")?,
        }
    }
}
impl Drop for Entry {
    fn drop(&mut self) {
        self.revoke();
    }
}
impl Playback {
    pub fn is_running(&self) -> bool {
        self.0.port.load(Ordering::Acquire) != 0
    }
    pub fn begin(
        &self,
        owner: Owner,
        id: String,
        message: i32,
        connection: u64,
    ) -> Result<Preparation> {
        ensure!(
            !id.is_empty()
                && id.len() <= 64
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-:".contains(&b)),
            "Некорректный запрос медиа"
        );
        let permit = self
            .0
            .preparations
            .clone()
            .try_acquire_owned()
            .context("Слишком много загрузок медиа")?;
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(
            state.entries.len() + state.pending.len() < MAX_SOURCES,
            "Закройте открытое медиа"
        );
        ensure!(
            !state.cancelled.contains(&(owner.clone(), id.clone())),
            "Загрузка медиа отменена"
        );
        let (stop, _) = watch::channel(false);
        let (progress, _) = watch::channel(PlaybackProgress::default());
        if let Some(previous) = state.pending.insert(
            owner.clone(),
            Pending {
                id: id.clone(),
                message,
                connection,
                stop: stop.clone(),
                progress: progress.clone(),
            },
        ) {
            previous.stop.send_replace(true);
        }
        Ok(Preparation {
            finished: AtomicBool::new(false),
            store: self.clone(),
            owner,
            id,
            stop,
            progress,
            _permit: permit,
        })
    }
    pub fn cancel(&self, owner: &Owner, id: &str) -> Result<()> {
        ensure!(
            !id.is_empty() && id.len() <= 64,
            "Некорректный запрос медиа"
        );
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.pending.get(owner).is_some_and(|p| p.id == id) {
            if let Some(pending) = state.pending.remove(owner) {
                pending.stop.send_replace(true);
            }
            return Ok(());
        }
        let mut removed = false;
        state.entries.retain(|_, entry| {
            if &entry.owner == owner && entry.request == id {
                entry.revoke();
                removed = true;
                false
            } else {
                true
            }
        });
        if !removed {
            let key = (owner.clone(), id.to_owned());
            ensure!(
                state.cancelled.contains(&key) || state.cancelled.len() < 128,
                "Лимит отмен медиа: перезапустите Preview"
            );
            state.cancelled.insert(key);
        }
        Ok(())
    }
    pub fn release(&self, owner: &Owner, token: &str) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        if state
            .entries
            .get(token)
            .is_some_and(|entry| &entry.owner == owner)
            && let Some(entry) = state.entries.remove(token)
        {
            entry.revoke();
        }
    }
    fn clear(
        &self,
        account: &str,
        connection: Option<u64>,
        target: Option<tgrust::model::Conversation>,
        message: Option<i32>,
    ) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        let matches = |owner: &Owner, generation: u64, id: i32| {
            owner.account == account
                && connection.is_none_or(|c| c == generation)
                && target.is_none_or(|t| t == owner.target)
                && message.is_none_or(|m| m == id)
        };
        state.entries.retain(|_, entry| {
            let keep = !matches(&entry.owner, entry.connection, entry.message);
            if !keep {
                entry.revoke();
            }
            keep
        });
        state.pending.retain(|owner, pending| {
            let keep = !matches(owner, pending.connection, pending.message);
            if !keep {
                pending.stop.send_replace(true);
            }
            keep
        });
        if message.is_none() {
            state.cancelled.retain(|(owner, _)| {
                !(owner.account == account && target.is_none_or(|t| t == owner.target))
            });
        }
    }
    pub fn clear_account(&self, account: &str) {
        self.clear(account, None, None, None);
    }
    pub fn clear_connection(&self, account: &str, connection: u64) {
        self.clear(account, Some(connection), None, None);
    }
    pub fn clear_target(&self, owner: &Owner, message: Option<i32>) {
        self.clear(&owner.account, None, Some(owner.target), message);
    }
    pub fn progress(&self, owner: &Owner, id: &str) -> Option<api::PlaybackProgress> {
        self.0
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending
            .get(owner)
            .filter(|p| p.id == id)
            .map(|p| {
                let progress = *p.progress.borrow();
                api::PlaybackProgress {
                    received: progress.received as f64,
                    total: progress.total as f64,
                }
            })
    }
}

impl Preparation {
    pub async fn cancelled(&self) {
        let mut stop = self.stop.subscribe();
        if !*stop.borrow_and_update() {
            let _ = stop.changed().await;
        }
    }
    pub async fn finish(
        &self,
        source: PlaybackSource,
        connection_stop: watch::Receiver<bool>,
    ) -> Result<api::Playback> {
        let kind: api::PlaybackKind = source.media().into();
        let streaming = matches!(&source, PlaybackSource::Stream(_, _));
        let reader = if let PlaybackSource::Stream(_, stream) = &source {
            Some(stream.reader(Handle::current()))
        } else {
            None
        };
        let size = match &source {
            PlaybackSource::Stream(_, _) => reader.as_ref().unwrap().size(),
            PlaybackSource::File(file) => file.file.metadata()?.len(),
        };
        ensure!(
            (1..=4 * 1024_u64.pow(3)).contains(&size),
            "Неверный размер медиа"
        );
        let mut entry = Arc::new(Entry {
            owner: self.owner.clone(),
            connection: 0,
            message: 0,
            request: self.id.clone(),
            source,
            reader,
            size,
            mime: "application/octet-stream",
            stop: self.stop.clone(),
            connection_stop,
            files: self.store.0.files.clone(),
        });
        let probe = entry.read(0, 512).await?;
        let mime = mime(&probe, &kind);
        let mut random = [0; 24];
        getrandom::fill(&mut random)
            .map_err(|_| anyhow::anyhow!("Нет случайных идентификаторов"))?;
        let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut state = self.store.0.state.lock().unwrap_or_else(|e| e.into_inner());
        let pending = state
            .pending
            .get(&self.owner)
            .filter(|p| p.id == self.id && p.stop.same_channel(&self.stop))
            .context("Загрузка медиа отменена")?;
        ensure!(
            !*pending.stop.borrow() && !*entry.connection_stop.borrow(),
            "Загрузка медиа отменена"
        );
        let mutable = Arc::get_mut(&mut entry).context("Медиа ещё читается")?;
        mutable.connection = pending.connection;
        mutable.message = pending.message;
        mutable.mime = mime;
        let port = self.store.0.port.load(Ordering::Acquire);
        ensure!(port != 0, "Медиасервер не запущен");
        state.pending.remove(&self.owner);
        state.entries.insert(token.clone(), entry);
        self.finished.store(true, Ordering::Release);
        // The ready entry owns cancellation from now on, rather than this guard.
        Ok(api::Playback {
            streaming,
            url: format!("http://127.0.0.1:{port}/play/{token}"),
            token,
            kind,
            size: size as f64,
            mime: mime.into(),
        })
    }
}
fn mime(probe: &[u8], kind: &api::PlaybackKind) -> &'static str {
    if probe.starts_with(b"\x1a\x45\xdf\xa3") {
        if *kind == api::PlaybackKind::Video {
            "video/webm"
        } else {
            "audio/webm"
        }
    } else if probe.starts_with(b"OggS") {
        "audio/ogg"
    } else if probe.starts_with(b"RIFF") && probe.get(8..12) == Some(b"WAVE") {
        "audio/wav"
    } else if probe.get(4..8) == Some(b"ftyp") {
        if *kind == api::PlaybackKind::Video {
            "video/mp4"
        } else {
            "audio/mp4"
        }
    } else if probe.starts_with(b"ID3")
        || (probe.len() >= 2 && probe[0] == 255 && probe[1] & 0xe0 == 0xe0)
    {
        "audio/mpeg"
    } else {
        "application/octet-stream"
    }
}

#[cfg(test)]
pub(crate) mod tests;
