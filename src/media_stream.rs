use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use bytes::Bytes;
use tokio::runtime::Handle;
use tokio::sync::{OnceCell, Semaphore, watch};

use crate::model::PlayableMedia;

const AUDIO_BLOCK_SIZE: i32 = 128 * 1024;
// Amortize video request latency with grammers' maximum download part size.
const VIDEO_BLOCK_SIZE: i32 = 512 * 1024;
const CACHE_BLOCKS: usize = 16;
const VIDEO_READ_AHEAD: i32 = 8;
const MAX_FETCHES: usize = 2;
type Chunk = Pin<Box<dyn Future<Output = Result<Bytes>> + Send>>;

pub struct StreamSource {
    data: Arc<Source>,
    lifetime: watch::Sender<()>,
}

struct Source {
    size: u64,
    block_size: i32,
    fetch: Box<dyn Fn(i32, i32) -> Chunk + Send + Sync>,
    cache: StdMutex<Cache>,
    fetch_slots: Semaphore,
    video: bool,
    cursor: watch::Sender<Option<i32>>,
    lifetime: watch::Receiver<()>,
    prefetch_task: StdMutex<Option<tokio::task::JoinHandle<()>>>,
}

#[derive(Default)]
struct Cache {
    ready: VecDeque<(i32, Bytes)>,
    loading: HashMap<i32, Weak<OnceCell<Bytes>>>,
}

impl StreamSource {
    // Give the fetcher the same part size used by seek offsets and the cache.
    pub fn new(
        size: u64,
        media: PlayableMedia,
        fetch: impl Fn(i32, i32) -> Chunk + Send + Sync + 'static,
    ) -> Result<Self> {
        let block_size = match media {
            PlayableMedia::Video { .. } => VIDEO_BLOCK_SIZE,
            PlayableMedia::Audio | PlayableMedia::Voice => AUDIO_BLOCK_SIZE,
        };
        ensure!(
            size > 0 && size.div_ceil(block_size as u64) <= i32::MAX as u64,
            "Неверный размер медиа"
        );
        let (lifetime, cancelled) = watch::channel(());
        Ok(Self {
            data: Arc::new(Source {
                size,
                block_size,
                fetch: Box::new(fetch),
                cache: StdMutex::new(Cache::default()),
                fetch_slots: Semaphore::new(MAX_FETCHES),
                video: matches!(media, PlayableMedia::Video { .. }),
                cursor: watch::channel(None).0,
                lifetime: cancelled,
                prefetch_task: StdMutex::new(None),
            }),
            lifetime,
        })
    }

    pub fn cancel(&self) {
        self.lifetime.send_replace(());
        if let Some(task) = self.data.prefetch_task.lock().unwrap().take() {
            task.abort();
        }
    }

    pub fn input(&self, runtime: Handle) -> gio::InputStream {
        use glib::subclass::prelude::ObjectSubclassIsExt;
        let reader = self.reader(runtime);
        let stream: MediaInput = glib::Object::new();
        stream
            .imp()
            .source
            .set(reader)
            .ok()
            .expect("new input has no source");
        glib::prelude::Cast::upcast(stream)
    }
    /// Independent-position async reader for native binary range protocols.
    /// The same cache, prefetch and cancellation contract backs the GIO stream.
    pub fn reader(&self, runtime: Handle) -> StreamReader {
        self.data.start_prefetch(&runtime);
        StreamReader {
            data: self.data.clone(),
            lifetime: self.data.lifetime.clone(),
            runtime,
        }
    }
}

pub struct StreamReader {
    data: Arc<Source>,
    lifetime: watch::Receiver<()>,
    runtime: Handle,
}

impl StreamReader {
    pub fn size(&self) -> u64 {
        self.data.size
    }
    pub async fn read_range(&self, offset: u64, count: usize) -> Result<Vec<u8>> {
        ensure!(
            offset <= self.size() && count <= 4 * 1024 * 1024,
            "Неверный диапазон медиа"
        );
        ensure!(
            !self.lifetime.has_changed().unwrap_or(true),
            "Чтение медиа отменено"
        );
        let length = count.min((self.size() - offset) as usize);
        let mut result = Vec::with_capacity(length);
        while result.len() < length {
            let cursor = offset + result.len() as u64;
            let index = (cursor / self.data.block_size as u64) as i32;
            let start = (cursor % self.data.block_size as u64) as usize;
            self.data.read_at(index);
            let mut lifetime = self.lifetime.clone();
            let bytes = tokio::select! {
                biased;
                _ = lifetime.changed() => anyhow::bail!("Чтение медиа отменено"),
                bytes = self.data.block(index) => bytes?,
            };
            ensure!(start < bytes.len(), "Неполный фрагмент медиа");
            let take = (length - result.len()).min(bytes.len() - start);
            result.extend_from_slice(&bytes[start..start + take]);
        }
        Ok(result)
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        if let Some(task) = self.prefetch_task.get_mut().unwrap().take() {
            task.abort();
        }
    }
}

impl Source {
    fn start_prefetch(self: &Arc<Self>, runtime: &Handle) {
        if !self.video || self.lifetime.has_changed().unwrap_or(true) {
            return;
        }
        let mut task = self.prefetch_task.lock().unwrap();
        if task.as_ref().is_some_and(|task| !task.is_finished()) {
            return;
        }
        let source = self.clone();
        let cursor = self.cursor.subscribe();
        let lifetime = self.lifetime.clone();
        *task = Some(runtime.spawn(source.prefetch(cursor, lifetime)));
    }

    fn read_at(&self, index: i32) {
        if self.video {
            self.cursor.send_if_modified(|cursor| {
                if *cursor == Some(index) {
                    false
                } else {
                    *cursor = Some(index);
                    true
                }
            });
        }
    }

    async fn prefetch(
        self: Arc<Self>,
        mut cursor: watch::Receiver<Option<i32>>,
        mut lifetime: watch::Receiver<()>,
    ) {
        let mut jobs = tokio::task::JoinSet::new();
        let mut pending = HashMap::<i32, Option<tokio::sync::oneshot::Sender<()>>>::new();
        let mut failed = HashSet::new();
        let mut previous = None;
        loop {
            if lifetime.has_changed().unwrap_or(true) {
                return;
            }
            let current = *cursor.borrow_and_update();
            if current != previous {
                failed.clear();
                previous = current;
            }
            if let Some(current) = current {
                let last = (self.size.div_ceil(self.block_size as u64) - 1) as i32;
                let end = current.saturating_add(VIDEO_READ_AHEAD).min(last);
                for (&index, cancel) in &mut pending {
                    if (index < current || index > end)
                        && let Some(cancel) = cancel.take()
                    {
                        let _ = cancel.send(());
                    }
                }
                let current_ready = self
                    .cache
                    .lock()
                    .unwrap()
                    .ready
                    .iter()
                    .any(|(index, _)| *index == current);
                let serving_current = pending.get(&current).is_some_and(Option::is_some);
                let limit = if current_ready || serving_current {
                    MAX_FETCHES
                } else {
                    1
                };
                if limit == 1 {
                    // Reserve admission for a new seek/demand; speculative reads
                    // must not occupy both slots while the demanded block is absent.
                    let mut future: Vec<_> = pending
                        .iter()
                        .filter_map(|(&index, cancel)| {
                            (index > current && cancel.is_some()).then_some(index)
                        })
                        .collect();
                    future.sort_unstable();
                    for index in future.into_iter().skip(1) {
                        if let Some(cancel) = pending.get_mut(&index).and_then(Option::take) {
                            let _ = cancel.send(());
                        }
                    }
                }
                for next in current.saturating_add(1)..=end {
                    if jobs.len() >= limit {
                        break;
                    }
                    if pending.contains_key(&next)
                        || failed.contains(&next)
                        || self
                            .cache
                            .lock()
                            .unwrap()
                            .ready
                            .iter()
                            .any(|(index, _)| *index == next)
                    {
                        continue;
                    }
                    let (cancel, cancelled) = tokio::sync::oneshot::channel();
                    pending.insert(next, Some(cancel));
                    let source = self.clone();
                    jobs.spawn(async move {
                        let result = tokio::select! {
                            biased;
                            _ = cancelled => None,
                            result = source.block(next) => Some(result),
                        };
                        (next, result)
                    });
                }
            }
            tokio::select! {
                biased;
                _ = lifetime.changed() => return,
                change = cursor.changed() => if change.is_err() { return; },
                result = jobs.join_next(), if !jobs.is_empty() => match result {
                    Some(Ok((index, result))) => {
                        pending.remove(&index);
                        if result.is_some_and(|result| result.is_err()) { failed.insert(index); }
                    }
                    // Dropping JoinSet aborts the remaining workers; a broken
                    // prefetch worker never leaves detached work or a retry loop.
                    Some(Err(_)) | None => return,
                },
            }
        }
    }

    async fn block(&self, index: i32) -> Result<Bytes> {
        ensure!(
            !self.lifetime.has_changed().unwrap_or(true),
            "Чтение медиа отменено"
        );
        ensure!(
            index >= 0 && (index as u64) < self.size.div_ceil(self.block_size as u64),
            "Неверный фрагмент медиа"
        );
        let loading = {
            let mut cache = self.cache.lock().unwrap();
            if let Some(position) = cache
                .ready
                .iter()
                .position(|(current, _)| *current == index)
            {
                let entry = cache.ready.remove(position).unwrap();
                let bytes = entry.1.clone();
                cache.ready.push_back(entry);
                return Ok(bytes);
            }
            cache
                .loading
                .retain(|_, loading| loading.strong_count() > 0);
            if let Some(loading) = cache.loading.get(&index).and_then(Weak::upgrade) {
                loading
            } else {
                let loading = Arc::new(OnceCell::new());
                cache.loading.insert(index, Arc::downgrade(&loading));
                loading
            }
        };
        // Neither a network wait nor joining the same download holds the cache
        // mutex: a slow read-ahead fragment must not block cached decoder reads.
        let bytes = loading
            .get_or_try_init(|| async {
                let _slot = self
                    .fetch_slots
                    .acquire()
                    .await
                    .context("Загрузка медиа закрыта")?;
                let offset = index as u64 * self.block_size as u64;
                let length = (self.size - offset).min(self.block_size as u64);
                let bytes = tokio::time::timeout(
                    Duration::from_secs(20),
                    (self.fetch)(index, self.block_size),
                )
                .await
                .context("Не удалось получить фрагмент медиа вовремя")??;
                ensure!(
                    bytes.len() as u64 == length,
                    "Telegram вернул неполный фрагмент медиа"
                );
                Ok::<_, anyhow::Error>(bytes)
            })
            .await?
            .clone();
        let mut cache = self.cache.lock().unwrap();
        if let Some(position) = cache
            .ready
            .iter()
            .position(|(current, _)| *current == index)
        {
            cache.ready.remove(position);
        } else if cache.ready.len() == CACHE_BLOCKS {
            cache.ready.pop_front();
        }
        cache.ready.push_back((index, bytes.clone()));
        drop(cache);
        // Re-evaluate the speculative budget once the current demand is ready.
        self.cursor
            .send_if_modified(|current| *current == Some(index));
        Ok(bytes)
    }
}

mod input {
    use super::*;
    use gio::prelude::*;
    use gio::subclass::prelude::*;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[derive(Default)]
    pub struct MediaInput {
        pub(super) source: OnceLock<StreamReader>,
        position: AtomicU64,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MediaInput {
        const NAME: &'static str = "TgrustMediaInput";
        type Type = super::MediaInput;
        type ParentType = gio::InputStream;
        type Interfaces = (gio::Seekable,);
    }

    impl ObjectImpl for MediaInput {}

    fn cancelled() -> glib::Error {
        glib::Error::new(gio::IOErrorEnum::Cancelled, "Чтение медиа отменено")
    }

    impl InputStreamImpl for MediaInput {
        fn read(
            &self,
            buffer: &mut [u8],
            cancellable: Option<&gio::Cancellable>,
        ) -> Result<usize, glib::Error> {
            let source = self
                .source
                .get()
                .expect("stream initialized before playback");
            let offset = self.position.load(Ordering::Relaxed);
            if buffer.is_empty() || offset >= source.size() {
                return Ok(0);
            }
            if let Some(cancellable) = cancellable {
                cancellable.set_error_if_cancelled()?;
            }
            let start = (offset % source.data.block_size as u64) as usize;
            let length = buffer.len().min(source.data.block_size as usize - start);
            let mut lifetime = source.lifetime.clone();
            let (tx, rx) = tokio::sync::oneshot::channel();
            let handler = cancellable.and_then(|cancel| {
                cancel.connect_cancelled(move |_| {
                    let _ = tx.send(());
                })
            });
            // GTK's GStreamer backend reads this input on its decoder thread.
            // The demanded block joins any read-ahead fetch for the same index.
            let data = source.runtime.block_on(async {
                tokio::select! {
                    biased;
                    _ = lifetime.changed() => Err(cancelled()),
                    _ = rx, if cancellable.is_some() => Err(cancelled()),
                    block = source.read_range(offset, length) => block.map_err(|error| {
                        glib::Error::new(gio::IOErrorEnum::Failed, &format!("{error:#}"))
                    }),
                }
            });
            if let (Some(cancellable), Some(handler)) = (cancellable, handler) {
                cancellable.disconnect_cancelled(handler);
            }
            let data = data?;
            let length = data.len();
            self.position
                .compare_exchange(
                    offset,
                    offset + length as u64,
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                )
                .map_err(|_| cancelled())?;
            buffer[..length].copy_from_slice(&data);
            Ok(length)
        }
    }

    impl SeekableImpl for MediaInput {
        fn tell(&self) -> i64 {
            self.position.load(Ordering::Relaxed) as i64
        }

        fn can_seek(&self) -> bool {
            true
        }

        fn seek(
            &self,
            offset: i64,
            type_: glib::SeekType,
            cancellable: Option<&gio::Cancellable>,
        ) -> Result<(), glib::Error> {
            if let Some(cancellable) = cancellable {
                cancellable.set_error_if_cancelled()?;
            }
            let size = self
                .source
                .get()
                .expect("stream initialized before playback")
                .data
                .size as i64;
            let origin = match type_ {
                glib::SeekType::Set => 0,
                glib::SeekType::Cur => self.tell(),
                glib::SeekType::End => size,
                _ => -1,
            };
            let position = origin
                .checked_add(offset)
                .filter(|position| origin >= 0 && (0..=size).contains(position))
                .ok_or_else(|| {
                    glib::Error::new(gio::IOErrorEnum::InvalidArgument, "Неверная позиция медиа")
                })?;
            self.position.store(position as u64, Ordering::Relaxed);
            Ok(())
        }

        fn can_truncate(&self) -> bool {
            false
        }

        fn truncate(&self, _: i64, _: Option<&gio::Cancellable>) -> Result<(), glib::Error> {
            Err(glib::Error::new(
                gio::IOErrorEnum::NotSupported,
                "Поток только для чтения",
            ))
        }
    }
}

glib::wrapper! {
    pub struct MediaInput(ObjectSubclass<input::MediaInput>) @extends gio::InputStream, @implements gio::Seekable;
}

#[cfg(test)]
mod tests {
    use super::*;
    use gio::prelude::*;

    #[tokio::test]
    async fn async_range_reader_crosses_blocks_seeks_and_cancels_without_fetching_all_media() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = calls.clone();
        let size = 8 * 128 * 1024;
        let source = StreamSource::new(size, PlayableMedia::Audio, move |index, block| {
            let counted = counted.clone();
            Box::pin(async move {
                counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok(Bytes::from(vec![index as u8; block as usize]))
            })
        })
        .unwrap();
        let reader = source.reader(Handle::current());
        let bytes = reader.read_range(128 * 1024 - 2, 4).await.unwrap();
        assert_eq!(bytes, [0, 0, 1, 1]);
        assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 2);
        assert_eq!(reader.read_range(2, 4).await.unwrap(), [0; 4]);
        assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 2);
        assert!(reader.read_range(size + 1, 1).await.is_err());
        assert!(reader.read_range(0, 4 * 1024 * 1024 + 1).await.is_err());
        source.cancel();
        assert!(reader.read_range(0, 1).await.is_err());
    }
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cached_fragments_remain_readable_while_another_fragment_is_loading() {
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, gate) = tokio::sync::oneshot::channel();
        let wait = std::sync::Mutex::new(Some((entered, gate)));
        let media = PlayableMedia::Video {
            width: 160,
            height: 90,
            duration: Some(8),
            size: 4 * VIDEO_BLOCK_SIZE as u64,
        };
        let source = StreamSource::new(
            4 * VIDEO_BLOCK_SIZE as u64,
            media,
            move |index, block_size| {
                let wait = (index == 1).then(|| wait.lock().unwrap().take().unwrap());
                Box::pin(async move {
                    if let Some((entered, gate)) = wait {
                        let _ = entered.send(());
                        let _ = gate.await;
                    }
                    Ok(Bytes::from(vec![index as u8; block_size as usize]))
                })
            },
        )
        .unwrap();
        source.data.block(0).await.unwrap();
        let loading = {
            let data = source.data.clone();
            tokio::spawn(async move { data.block(1).await })
        };
        started.await.unwrap();
        let cached = tokio::time::timeout(Duration::from_millis(100), source.data.block(0)).await;
        release.send(()).unwrap();
        loading.await.unwrap().unwrap();
        assert!(
            cached.is_ok(),
            "An unrelated network request held the mutex needed for already cached video data"
        );
        assert_eq!(cached.unwrap().unwrap()[0], 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_readers_join_the_same_fragment_download() {
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, gate) = tokio::sync::oneshot::channel();
        let wait = StdMutex::new(Some((entered, gate)));
        let calls = Arc::new(AtomicUsize::new(0));
        let fetched = calls.clone();
        let media = PlayableMedia::Video {
            width: 160,
            height: 90,
            duration: Some(8),
            size: 4 * VIDEO_BLOCK_SIZE as u64,
        };
        let source = StreamSource::new(4 * VIDEO_BLOCK_SIZE as u64, media, move |index, size| {
            let wait = if index == 1 {
                fetched.fetch_add(1, Ordering::Relaxed);
                wait.lock().unwrap().take()
            } else {
                None
            };
            Box::pin(async move {
                if let Some((entered, gate)) = wait {
                    let _ = entered.send(());
                    let _ = gate.await;
                }
                Ok(Bytes::from(vec![index as u8; size as usize]))
            })
        })
        .unwrap();
        let first = {
            let data = source.data.clone();
            tokio::spawn(async move { data.block(1).await })
        };
        started.await.unwrap();
        let joined = source.data.block(1);
        tokio::pin!(joined);
        tokio::select! {
            biased;
            result = &mut joined => panic!("A held fragment completed early: {result:?}"),
            _ = tokio::task::yield_now() => {},
        }
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        release.send(()).unwrap();
        assert_eq!(joined.await.unwrap()[0], 1);
        assert_eq!(first.await.unwrap().unwrap()[0], 1);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn network_fetch_admission_stays_bounded_with_many_waiters() {
        struct Active(Arc<AtomicUsize>);
        impl Drop for Active {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::Relaxed);
            }
        }
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(Semaphore::new(0));
        let (entered, mut count) = watch::channel(0);
        let source = StreamSource::new(32 * AUDIO_BLOCK_SIZE as u64, PlayableMedia::Audio, {
            let active = active.clone();
            let peak = peak.clone();
            let gate = gate.clone();
            move |index, size| {
                let active = active.clone();
                let peak = peak.clone();
                let gate = gate.clone();
                let entered = entered.clone();
                Box::pin(async move {
                    let current = active.fetch_add(1, Ordering::Relaxed) + 1;
                    let _active = Active(active);
                    peak.fetch_max(current, Ordering::Relaxed);
                    entered.send_modify(|count| *count += 1);
                    let _permit = gate.acquire().await.unwrap();
                    Ok(Bytes::from(vec![index as u8; size as usize]))
                })
            }
        })
        .unwrap();
        let mut readers = tokio::task::JoinSet::new();
        for index in 0..32 {
            let data = source.data.clone();
            readers.spawn(async move { data.block(index).await });
        }
        tokio::time::timeout(Duration::from_secs(1), async {
            while *count.borrow_and_update() < 2 {
                count.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        assert_eq!(active.load(Ordering::Relaxed), 2);
        gate.add_permits(32);
        while let Some(result) = readers.join_next().await {
            result.unwrap().unwrap();
        }
        assert_eq!(peak.load(Ordering::Relaxed), 2);
        assert_eq!(active.load(Ordering::Relaxed), 0);
        let cache = source.data.cache.lock().unwrap();
        assert!(
            cache
                .ready
                .iter()
                .map(|(_, bytes)| bytes.len())
                .sum::<usize>()
                <= CACHE_BLOCKS * AUDIO_BLOCK_SIZE as usize
        );
    }

    #[test]
    fn read_ahead_errors_do_not_loop_or_poison_a_later_decoder_retry() {
        for permanent in [false, true] {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap();
            let (first, started) = tokio::sync::oneshot::channel();
            let (again, retry) = tokio::sync::oneshot::channel();
            let signals = StdMutex::new((Some(first), Some(again)));
            let calls = Arc::new(AtomicUsize::new(0));
            let fetching = calls.clone();
            let media = PlayableMedia::Video {
                width: 160,
                height: 90,
                duration: Some(8),
                size: 4 * VIDEO_BLOCK_SIZE as u64,
            };
            let source =
                StreamSource::new(4 * VIDEO_BLOCK_SIZE as u64, media, move |index, size| {
                    let attempt = if index == 1 {
                        fetching.fetch_add(1, Ordering::Relaxed)
                    } else {
                        0
                    };
                    let signal = if index == 1 {
                        let mut signals = signals.lock().unwrap();
                        if attempt == 0 {
                            signals.0.take()
                        } else {
                            signals.1.take()
                        }
                    } else {
                        None
                    };
                    Box::pin(async move {
                        if let Some(signal) = signal {
                            let _ = signal.send(());
                        }
                        if index == 1 && (permanent || attempt == 0) {
                            anyhow::bail!("Synthetic fragment failure");
                        }
                        Ok(Bytes::from(vec![index as u8; size as usize]))
                    })
                })
                .unwrap();
            let stream = source.input(runtime.handle().clone());
            stream.read(&mut [0; 1], None::<&gio::Cancellable>).unwrap();
            runtime.block_on(async {
                tokio::time::timeout(Duration::from_secs(1), started)
                    .await
                    .unwrap()
                    .unwrap();
                assert!(
                    tokio::time::timeout(Duration::from_millis(100), retry)
                        .await
                        .is_err(),
                    "Failed speculative reads retried without demand or cursor progress"
                );
            });
            stream
                .dynamic_cast_ref::<gio::Seekable>()
                .unwrap()
                .seek(
                    i64::from(VIDEO_BLOCK_SIZE),
                    glib::SeekType::Set,
                    None::<&gio::Cancellable>,
                )
                .unwrap();
            let mut byte = [0; 1];
            let result = stream.read(&mut byte, None::<&gio::Cancellable>);
            source.cancel();
            assert_eq!(calls.load(Ordering::Relaxed), 2);
            if permanent {
                assert!(result.is_err());
            } else {
                assert!(result.is_ok());
                assert_eq!(byte, [1]);
            }
        }
    }

    #[test]
    fn a_new_seek_does_not_wait_for_stale_read_ahead_slots() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let gate = Arc::new(Semaphore::new(0));
        let (entered, mut count) = watch::channel(0);
        let media = PlayableMedia::Video {
            width: 160,
            height: 90,
            duration: Some(8),
            size: 32 * VIDEO_BLOCK_SIZE as u64,
        };
        let source = StreamSource::new(32 * VIDEO_BLOCK_SIZE as u64, media, move |index, size| {
            let gate = gate.clone();
            let entered = entered.clone();
            Box::pin(async move {
                if matches!(index, 1 | 2) {
                    entered.send_modify(|count| *count += 1);
                    let _permit = gate.acquire().await.unwrap();
                }
                Ok(Bytes::from(vec![index as u8; size as usize]))
            })
        })
        .unwrap();
        let stream = source.input(runtime.handle().clone());
        stream.read(&mut [0; 1], None::<&gio::Cancellable>).unwrap();
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(1), async {
                while *count.borrow_and_update() < 2 {
                    count.changed().await.unwrap();
                }
            })
            .await
            .unwrap();
        });
        stream
            .dynamic_cast_ref::<gio::Seekable>()
            .unwrap()
            .seek(
                20 * i64::from(VIDEO_BLOCK_SIZE),
                glib::SeekType::Set,
                None::<&gio::Cancellable>,
            )
            .unwrap();
        let cancel = gio::Cancellable::new();
        let deadline = runtime.spawn({
            let cancel = cancel.clone();
            async move {
                tokio::time::sleep(Duration::from_millis(250)).await;
                cancel.cancel();
            }
        });
        let mut byte = [0; 1];
        let result = stream.read(&mut byte, Some(&cancel));
        deadline.abort();
        source.cancel();
        assert!(
            result.is_ok(),
            "A seek was held behind stale speculative requests: {result:?}"
        );
        assert_eq!(byte, [20]);
    }

    #[test]
    fn closing_or_cancelling_video_stops_held_read_ahead() {
        struct Active(Arc<AtomicUsize>);
        impl Drop for Active {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::Relaxed);
            }
        }
        for drop_owner in [false, true] {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap();
            let (entered, started) = tokio::sync::oneshot::channel();
            let (release, gate) = tokio::sync::oneshot::channel();
            let wait = StdMutex::new(Some((entered, gate)));
            let active = Arc::new(AtomicUsize::new(0));
            let fetching = active.clone();
            let media = PlayableMedia::Video {
                width: 160,
                height: 90,
                duration: Some(8),
                size: 4 * VIDEO_BLOCK_SIZE as u64,
            };
            let source =
                StreamSource::new(4 * VIDEO_BLOCK_SIZE as u64, media, move |index, size| {
                    let wait = if index == 1 {
                        wait.lock().unwrap().take()
                    } else {
                        None
                    };
                    let active = fetching.clone();
                    Box::pin(async move {
                        if let Some((entered, gate)) = wait {
                            active.fetch_add(1, Ordering::Relaxed);
                            let _active = Active(active);
                            let _ = entered.send(());
                            let _ = gate.await;
                        }
                        Ok(Bytes::from(vec![index as u8; size as usize]))
                    })
                })
                .unwrap();
            let data = source.data.clone();
            let stream = source.input(runtime.handle().clone());
            stream.read(&mut [0; 1], None::<&gio::Cancellable>).unwrap();
            runtime.block_on(async {
                tokio::time::timeout(Duration::from_secs(1), started)
                    .await
                    .unwrap()
                    .unwrap();
            });
            if drop_owner {
                drop(source);
            } else {
                source.cancel();
            }
            runtime.block_on(async {
                tokio::time::timeout(Duration::from_secs(1), async {
                    loop {
                        let stopped = data
                            .prefetch_task
                            .lock()
                            .unwrap()
                            .as_ref()
                            .is_none_or(|task| task.is_finished());
                        if active.load(Ordering::Relaxed) == 0 && stopped {
                            break;
                        }
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .unwrap();
            });
            assert!(release.send(()).is_err());
            assert!(
                stream
                    .read(&mut [0; 1], None::<&gio::Cancellable>)
                    .unwrap_err()
                    .matches(gio::IOErrorEnum::Cancelled)
            );
        }
    }

    #[test]
    fn video_requests_the_next_fragment_before_the_decoder_needs_it() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (started, next) = tokio::sync::oneshot::channel();
        let started = StdMutex::new(Some(started));
        let media = PlayableMedia::Video {
            width: 160,
            height: 90,
            duration: Some(8),
            size: 4 * VIDEO_BLOCK_SIZE as u64,
        };
        let source = StreamSource::new(4 * VIDEO_BLOCK_SIZE as u64, media, move |index, size| {
            let started = if index == 1 {
                started.lock().unwrap().take()
            } else {
                None
            };
            Box::pin(async move {
                if let Some(started) = started {
                    let _ = started.send(());
                }
                Ok(Bytes::from(vec![index as u8; size as usize]))
            })
        })
        .unwrap();
        let stream = source.input(runtime.handle().clone());
        let mut first = [0; 1];
        stream.read(&mut first, None::<&gio::Cancellable>).unwrap();
        let ahead = runtime
            .block_on(async { tokio::time::timeout(Duration::from_millis(500), next).await });
        source.cancel();
        assert!(
            matches!(&ahead, Ok(Ok(()))),
            "Video waited for the decoder to exhaust its fragment before requesting the next one"
        );
    }

    #[test]
    fn fetches_only_requested_blocks_and_reuses_them_for_seeks() {
        for (media, block_size) in [
            (PlayableMedia::Audio, 128 * 1024),
            (PlayableMedia::Voice, 128 * 1024),
            (
                PlayableMedia::Video {
                    width: 1,
                    height: 1,
                    duration: None,
                    size: 3 * 512 * 1024 + 17,
                },
                512 * 1024,
            ),
        ] {
            let size = block_size as u64 * 3 + 17;
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let calls = Arc::new(AtomicUsize::new(0));
            let fetches = calls.clone();
            let source = StreamSource::new(size, media, move |index, requested_size| {
                assert_eq!(requested_size, block_size);
                fetches.fetch_add(1, Ordering::Relaxed);
                Box::pin(async move {
                    Ok(Bytes::from(vec![
                        index as u8;
                        (size - index as u64 * block_size as u64).min(block_size as u64)
                            as usize
                    ]))
                })
            })
            .unwrap();
            let stream = source.input(runtime.handle().clone());
            let seek = stream.dynamic_cast_ref::<gio::Seekable>().unwrap();
            let mut data = [0; 2];
            for _ in 0..2 {
                seek.seek(
                    i64::from(block_size) * 2 + 7,
                    glib::SeekType::Set,
                    None::<&gio::Cancellable>,
                )
                .unwrap();
                assert_eq!(
                    stream.read(&mut data, None::<&gio::Cancellable>).unwrap(),
                    2
                );
                assert_eq!(data, [2, 2]);
            }
            if matches!(media, PlayableMedia::Video { .. }) {
                assert!((1..=2).contains(&calls.load(Ordering::Relaxed)));
            } else {
                assert_eq!(calls.load(Ordering::Relaxed), 1);
            }
            assert!(
                seek.seek(1, glib::SeekType::End, None::<&gio::Cancellable>)
                    .is_err()
            );
            seek.seek(-2, glib::SeekType::End, None::<&gio::Cancellable>)
                .unwrap();
            assert_eq!(
                stream.read(&mut data, None::<&gio::Cancellable>).unwrap(),
                2
            );
            assert_eq!(data, [3, 3]);
            assert_eq!(
                stream.read(&mut data, None::<&gio::Cancellable>).unwrap(),
                0
            );
            seek.seek(0, glib::SeekType::Set, None::<&gio::Cancellable>)
                .unwrap();
            drop(source);
            assert!(
                stream
                    .read(&mut data, None::<&gio::Cancellable>)
                    .unwrap_err()
                    .matches(gio::IOErrorEnum::Cancelled)
            );
            assert_eq!(calls.load(Ordering::Relaxed), 2);
        }
    }
}
