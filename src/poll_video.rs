pub(crate) mod quicktime;

use crate::platform::ReadAt;
use std::fs::File;
use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_pbutils as pbutils;
use gstreamer_pbutils::prelude::*;
use gstreamer_video::VideoFrameExt;
use tokio::sync::Semaphore;

use crate::model::{PlayableMedia, PlaybackFile, Upload, UploadKind};

static PREPARATIONS: Semaphore = Semaphore::const_new(2);
const PROBE_SECONDS: u64 = 5;
const MAX_PREVIEW_PIXELS: u64 = 32_000_000;

#[derive(Clone)]
pub struct Video {
    upload: Upload,
    width: i32,
    height: i32,
    duration: Option<f64>,
    mime: String,
    audio: bool,
    streaming: bool,
    preview: Option<Arc<[u8]>>,
    spoiler: bool,
}

impl PartialEq for Video {
    fn eq(&self, other: &Self) -> bool {
        self.upload == other.upload
            && self.width == other.width
            && self.height == other.height
            && self.duration == other.duration
            && self.mime == other.mime
            && self.audio == other.audio
            && self.streaming == other.streaming
            && self.spoiler == other.spoiler
    }
}
impl Eq for Video {}

impl Video {
    pub fn upload(&self) -> &Upload {
        &self.upload
    }

    pub fn dimensions(&self) -> (i32, i32) {
        (self.width, self.height)
    }

    pub fn duration(&self) -> Option<f64> {
        self.duration
    }

    pub fn mime(&self) -> &str {
        &self.mime
    }

    pub fn has_audio(&self) -> bool {
        self.audio
    }

    pub fn supports_streaming(&self) -> bool {
        self.streaming
    }

    pub fn preview(&self) -> Option<&[u8]> {
        self.preview.as_deref()
    }

    pub fn spoiler(&self) -> bool {
        self.spoiler
    }

    pub fn with_spoiler(mut self, spoiler: bool) -> Self {
        self.spoiler = spoiler;
        self
    }

    pub fn media(&self) -> PlayableMedia {
        PlayableMedia::Video {
            width: self.width,
            height: self.height,
            duration: self
                .duration
                .map(|value| value.ceil().min(f64::from(u32::MAX)) as u32),
            size: self.upload.size() as u64,
        }
    }

    pub async fn playback(&self) -> Result<PlaybackFile> {
        Ok(PlaybackFile {
            file: self.upload.stream().await?.into_std().await,
            media: self.media(),
        })
    }

    pub async fn save(
        &self,
        path: PathBuf,
        progress: tokio::sync::watch::Sender<crate::model::DownloadProgress>,
    ) -> Result<()> {
        use tokio::io::AsyncReadExt;

        let mut source = self.upload.stream().await?;
        let mut output = crate::storage::PendingSave::new(path)?;
        output.track(progress, Some(self.upload.size()));
        let mut buffer = vec![0; 64 * 1024];
        loop {
            let read = source.read(&mut buffer).await?;
            if read == 0 {
                break;
            }
            output.write(&buffer[..read]).await?;
        }
        output.finish(Some(self.upload.size())).await
    }
}

struct Cancel(Arc<AtomicBool>);

impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

pub async fn load(path: PathBuf) -> Result<Video> {
    // Bound native work before spawn_blocking. Dropped callers cancel queued
    // snapshots and active native polling. Metadata and cover each have their
    // own five-second deadline. No GTK object enters the worker.
    let cancelled = Cancel(Arc::new(AtomicBool::new(false)));
    let permit = PREPARATIONS.acquire().await?;
    let upload = Upload::load(path, UploadKind::File, cancelled.0.clone()).await?;
    let file = upload.stream().await?.into_std().await;
    let flag = cancelled.0.clone();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        inspect(upload, file, &flag)
    })
    .await?
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<()> {
    ensure!(
        !cancelled.load(Ordering::Acquire),
        "Подготовка видео отменена"
    );
    Ok(())
}

pub(crate) fn inspect(upload: Upload, mut file: File, cancelled: &AtomicBool) -> Result<Video> {
    check_cancelled(cancelled)?;
    gst::init()?;
    let mut header = [0; 4096];
    let count = file.read(&mut header)?;
    let (content_type, _) = gtk::gio::content_type_guess(Some(&upload.name), &header[..count]);
    let mime = gtk::gio::content_type_get_mime_type(&content_type)
        .map(String::from)
        .unwrap_or_else(|| "application/octet-stream".into());
    // A local video container is the attachment, not a playlist whose entries
    // would require the probe to fetch other files or remote streams.
    ensure!(
        mime.starts_with("video/")
            && !matches!(
                mime.as_str(),
                "video/x-mpegurl" | "video/mpegurl" | "video/vnd.mpegurl" | "video/x-ms-asx"
            ),
        "Выберите видеофайл, а не плейлист"
    );
    let streaming = streamable(&file, &mime)?;
    let uri = snapshot_uri(&file);
    let info = discover(&uri, &file, cancelled)?;
    check_cancelled(cancelled)?;
    ensure!(
        matches!(
            info.result(),
            pbutils::DiscovererResult::Ok | pbutils::DiscovererResult::MissingPlugins
        ),
        "Не удалось определить формат видео"
    );
    let video = info
        .video_streams()
        .into_iter()
        .find(|stream| !stream.is_image())
        .context("Не удалось определить параметры видео: видеопоток недоступен")?;
    let tags = video
        .tags()
        .or_else(|| info.stream_info().and_then(|stream| stream.tags()));
    let orientation = tags
        .as_ref()
        .and_then(|tags| tags.get::<gst::tags::ImageOrientation>())
        .map(|value| value.get().to_owned());
    let par = if mime == "video/quicktime" && video.par() == gst::Fraction::new(1, 1) {
        quicktime::pixel_aspect_ratio(&file, video.width(), video.height(), cancelled)
            .unwrap_or_else(|| video.par())
    } else {
        video.par()
    };
    check_cancelled(cancelled)?;
    let (width, height) =
        display_dimensions(video.width(), video.height(), par, orientation.as_deref())?;
    let duration = info
        .duration()
        .filter(|time| *time > gst::ClockTime::ZERO)
        .map(gst::ClockTime::seconds_f64);
    // Once metadata is known, a failed/oversized cover does not discard the
    // original. Missing codecs can also prevent discovery itself, in which case
    // the earlier error is shown and the editor keeps its previous attachment.
    let preview = if u64::from(video.width()) * u64::from(video.height()) <= MAX_PREVIEW_PIXELS {
        cover(&uri, &file, width, height, cancelled)
            .ok()
            .map(Arc::from)
    } else {
        None
    };
    check_cancelled(cancelled)?;
    Ok(Video {
        upload,
        width,
        height,
        duration,
        mime,
        audio: !info.audio_streams().is_empty(),
        streaming,
        preview,
        spoiler: false,
    })
}

fn snapshot_uri(_file: &File) -> String {
    #[cfg(unix)]
    let uri = {
        use std::os::fd::AsRawFd;
        format!("file:///proc/self/fd/{}", _file.as_raw_fd())
    };
    #[cfg(windows)]
    let uri = "appsrc://".to_owned();
    uri
}

pub(crate) fn audio_duration(file: &File, cancelled: &AtomicBool) -> Result<Duration> {
    gst::init()?;
    let info = discover(&snapshot_uri(file), file, cancelled)?;
    ensure!(
        !info.audio_streams().is_empty() && info.video_streams().iter().all(|s| s.is_image()),
        "Нет аудиодорожки"
    );
    let duration = info.duration().context("Нет длительности аудио")?;
    Ok(Duration::from_secs(
        duration.seconds_f64().ceil().clamp(1.0, i32::MAX as f64) as u64,
    ))
}

struct StopDiscovery(pbutils::Discoverer);

impl Drop for StopDiscovery {
    fn drop(&mut self) {
        self.0.stop();
    }
}

fn discover(uri: &str, _file: &File, cancelled: &AtomicBool) -> Result<pbutils::DiscovererInfo> {
    // The synchronous GIR binding discards the owned info when the C API returns
    // both info and GError. The signal borrows both; cloning explicitly keeps
    // ownership balanced on success and error, without application-side FFI.
    let context = gtk::glib::MainContext::new();
    context.with_thread_default(|| {
        let discoverer = pbutils::Discoverer::new(gst::ClockTime::from_seconds(PROBE_SECONDS))?;
        #[cfg(windows)]
        {
            let file = Arc::new(_file.try_clone()?);
            discoverer.connect_source_setup(move |_, source| {
                setup_source(source, file.clone(), gstreamer_app::AppStreamType::Seekable)
            });
        }
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        discoverer.connect_discovered(move |_, info, error| {
            let _ = sender.try_send((info.clone(), error.cloned()));
        });
        discoverer.start();
        let _stop = StopDiscovery(discoverer.clone());
        discoverer.discover_uri_async(uri)?;
        let deadline = Instant::now() + Duration::from_secs(PROBE_SECONDS);
        loop {
            check_cancelled(cancelled)?;
            // This worker's private context has no GTK widgets. Bound dispatch
            // batches so a busy source cannot starve cancellation or the timer.
            for _ in 0..32 {
                if !context.pending() {
                    break;
                }
                context.iteration(false);
            }
            if let Ok((info, error)) = receiver.try_recv() {
                if matches!(
                    info.result(),
                    pbutils::DiscovererResult::Ok | pbutils::DiscovererResult::MissingPlugins
                ) {
                    return Ok(info);
                }
                if let Some(error) = error {
                    return Err(anyhow::Error::from(error).context(
                        "Не удалось прочитать параметры видео; проверьте формат и доступные кодеки",
                    ));
                }
                bail!("Не удалось определить параметры видео");
            }
            ensure!(
                Instant::now() < deadline,
                "Параметры видео не определены вовремя"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    })?
}

fn streamable(file: &File, mime: &str) -> Result<bool> {
    if matches!(mime, "video/webm" | "video/x-matroska") {
        return Ok(true);
    }
    if !matches!(mime, "video/mp4" | "video/quicktime") {
        return Ok(false);
    }
    let length = file.metadata()?.len();
    let mut offset = 0;
    // Read top-level headers only. Decline the streaming hint for unusual
    // containers rather than scanning a potentially gigabyte-sized payload.
    for _ in 0..256 {
        if length.saturating_sub(offset) < 8 {
            return Ok(false);
        }
        let mut header = [0; 8];
        file.read_exact_at(&mut header, offset)?;
        let mut size = u64::from(u32::from_be_bytes(header[..4].try_into()?));
        let header_size = if size == 1 {
            if length.saturating_sub(offset) < 16 {
                return Ok(false);
            }
            let mut extended = [0; 8];
            file.read_exact_at(&mut extended, offset + 8)?;
            size = u64::from_be_bytes(extended);
            16
        } else {
            8
        };
        if size == 0 {
            size = length - offset;
        }
        if size < header_size || size > length - offset {
            return Ok(false);
        }
        match &header[4..] {
            b"moov" => return Ok(true),
            b"mdat" => return Ok(false),
            _ => offset += size,
        }
    }
    Ok(false)
}

fn display_dimensions(
    width: u32,
    height: u32,
    par: gst::Fraction,
    orientation: Option<&str>,
) -> Result<(i32, i32)> {
    ensure!(width > 0 && height > 0, "Неизвестный размер видео");
    let ratio = if par.numer() > 0 && par.denom() > 0 {
        f64::from(par.numer()) / f64::from(par.denom())
    } else {
        1.0
    };
    let width = (f64::from(width) * ratio).round();
    ensure!(
        (1.0..=f64::from(i32::MAX)).contains(&width),
        "Недопустимый размер видео"
    );
    let height = i32::try_from(height).context("Недопустимый размер видео")?;
    let width = width as i32;
    Ok(
        if matches!(
            orientation,
            Some("rotate-90" | "rotate-270" | "flip-rotate-90" | "flip-rotate-270")
        ) {
            (height, width)
        } else {
            (width, height)
        },
    )
}

struct Stop(gst::Pipeline);

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = self.0.set_state(gst::State::Null);
    }
}

fn cover(
    uri: &str,
    _file: &File,
    width: i32,
    height: i32,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>> {
    check_cancelled(cancelled)?;
    let pipeline = gst::parse::launch(r#"uridecodebin name=input caps="video/x-raw" force-sw-decoders=true ! videoconvert ! videoflip video-direction=auto ! video/x-raw,format=RGBA ! appsink name=preview sync=false max-buffers=1 drop=true enable-last-sample=false"#)?
        .downcast::<gst::Pipeline>().map_err(|_| anyhow::anyhow!("Не удалось создать предпросмотр видео"))?;
    let _stop = Stop(pipeline.clone());
    #[cfg(windows)]
    {
        let file = Arc::new(_file.try_clone()?);
        pipeline
            .by_name("input")
            .context("Источник видео отсутствует")?
            .connect("source-setup", false, move |values| {
                if let Ok(source) = values[1].get::<gst::Element>() {
                    setup_source(
                        &source,
                        file.clone(),
                        gstreamer_app::AppStreamType::Seekable,
                    );
                }
                None
            });
    }
    pipeline
        .by_name("input")
        .context("Источник видео отсутствует")?
        .set_property("uri", uri);
    let sink = pipeline
        .by_name("preview")
        .and_then(|element| element.downcast::<gstreamer_app::AppSink>().ok())
        .context("Приёмник кадра отсутствует")?;
    let bus = pipeline.bus().context("Шина видео отсутствует")?;
    pipeline.set_state(gst::State::Paused)?;
    let deadline = Instant::now() + Duration::from_secs(PROBE_SECONDS);
    let sample = loop {
        check_cancelled(cancelled)?;
        ensure!(
            Instant::now() < deadline,
            "Предпросмотр видео не ответил вовремя"
        );
        while let Some(message) = bus.pop() {
            if let gst::MessageView::Error(error) = message.view() {
                bail!("Предпросмотр видео недоступен. {}", error.error());
            }
        }
        if let Some(sample) = sink.try_pull_preroll(gst::ClockTime::from_mseconds(50)) {
            break sample;
        }
        ensure!(!sink.is_eos(), "В видео нет доступного кадра");
    };
    let info =
        gstreamer_video::VideoInfo::from_caps(sample.caps().context("Формат кадра неизвестен")?)?;
    ensure!(
        info.format() == gstreamer_video::VideoFormat::Rgba
            && u64::from(info.width()) * u64::from(info.height()) <= MAX_PREVIEW_PIXELS,
        "Кадр видео слишком большой"
    );
    let buffer = sample.buffer().context("Кадр видео отсутствует")?;
    let frame = gstreamer_video::VideoFrameRef::from_buffer_ref_readable(buffer, &info)?;
    let plane = frame.plane_data(0)?;
    let stride = usize::try_from(frame.plane_stride()[0])?;
    let row_bytes = info.width() as usize * 4;
    ensure!(
        stride >= row_bytes
            && plane.len() >= stride * info.height().saturating_sub(1) as usize + row_bytes,
        "Неполный кадр видео"
    );
    let rgb = image::RgbImage::from_fn(info.width(), info.height(), |x, y| {
        let offset = y as usize * stride + x as usize * 4;
        let pixel = &plane[offset..offset + 4];
        let alpha = u16::from(pixel[3]);
        image::Rgb([0, 1, 2].map(|index| {
            ((u16::from(pixel[index]) * alpha + 255 * (255 - alpha) + 127) / 255) as u8
        }))
    });
    let scale = (320.0 / f64::from(width))
        .min(320.0 / f64::from(height))
        .min(1.0);
    let thumb = image::imageops::resize(
        &rgb,
        (f64::from(width) * scale).round().max(1.0) as u32,
        (f64::from(height) * scale).round().max(1.0) as u32,
        image::imageops::FilterType::Triangle,
    );
    let mut encoded = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, 80).encode_image(&thumb)?;
    ensure!(
        encoded.len() <= 200 * 1024,
        "Миниатюра видео слишком большая"
    );
    Ok(encoded)
}

#[cfg(windows)]
pub(crate) fn setup_source(
    source: &gst::Element,
    file: Arc<File>,
    stream_type: gstreamer_app::AppStreamType,
) {
    use std::sync::atomic::AtomicU64;
    let Some(source) = source.downcast_ref::<gstreamer_app::AppSrc>() else {
        return;
    };
    let Ok(metadata) = file.metadata() else {
        let _ = source.end_of_stream();
        return;
    };
    let size = metadata.len();
    source.set_size(size as i64);
    source.set_format(gst::Format::Bytes);
    source.set_stream_type(stream_type);
    let position = Arc::new(AtomicU64::new(0));
    source.set_callbacks(
        gstreamer_app::AppSrcCallbacks::builder()
            .seek_data({
                let position = position.clone();
                move |_, offset| {
                    if offset > size {
                        return false;
                    }
                    position.store(offset, Ordering::Release);
                    true
                }
            })
            .need_data(move |source, requested| {
                let offset = position.load(Ordering::Acquire);
                let limit = if stream_type == gstreamer_app::AppStreamType::RandomAccess {
                    u64::from(requested)
                } else {
                    u64::from(requested).min(64 * 1024)
                };
                let length = size.saturating_sub(offset).min(limit) as usize;
                if length == 0 {
                    let _ = source.end_of_stream();
                    return;
                }
                let mut bytes = vec![0; length];
                if file.read_exact_at(&mut bytes, offset).is_err() {
                    let _ = source.end_of_stream();
                    return;
                }
                if position
                    .compare_exchange(
                        offset,
                        offset + length as u64,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    )
                    .is_ok()
                {
                    let _ = source.push_buffer(gst::Buffer::from_mut_slice(bytes));
                }
            })
            .build(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[test]
    fn streaming_hint_requires_mp4_metadata_before_payload() {
        use std::io::Write;

        fn atom(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
            let mut data = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
            data.extend_from_slice(kind);
            data.extend_from_slice(payload);
            data
        }
        let check = |bytes: &[u8]| {
            let mut file = crate::storage::temporary_file("test-fixtures").unwrap();
            file.write_all(bytes).unwrap();
            streamable(&file, "video/mp4").unwrap()
        };
        let file = |atoms: &[Vec<u8>]| atoms.concat();
        assert!(check(&file(&[
            atom(b"ftyp", b"isom"),
            atom(b"moov", b"metadata"),
            atom(b"mdat", b"payload"),
        ])));
        assert!(!check(&file(&[
            atom(b"mdat", b"payload"),
            atom(b"moov", b"metadata")
        ])));
        assert!(!check(&atom(b"free", b"unused")));
        assert!(!check(b"\0\0\0\x04moov")); // Size shorter than its header.
        assert!(!check(b"\0\0\0\x40moov")); // Truncated atom.
        assert!(!check(b"\0\0\0\x01moov")); // Missing extended size.
        let mut extended = b"\0\0\0\x01free".to_vec();
        extended.extend_from_slice(&16u64.to_be_bytes());
        extended.extend_from_slice(&atom(b"moov", b""));
        assert!(check(&extended));
        assert!(!check(b"\0\0\0\0mdatpayload")); // mdat through EOF.
        assert!(!check(b"\0\0\0"));
    }

    #[test]
    fn display_geometry_respects_rotation_and_pixel_aspect_ratio() {
        assert_eq!(
            display_dimensions(960, 540, gst::Fraction::new(1, 1), None).unwrap(),
            (960, 540)
        );
        assert_eq!(
            display_dimensions(720, 576, gst::Fraction::new(16, 15), Some("rotate-90")).unwrap(),
            (576, 768)
        );
        assert_eq!(
            display_dimensions(960, 540, gst::Fraction::new(1, 1), Some("flip-rotate-270"))
                .unwrap(),
            (540, 960)
        );
        assert!(display_dimensions(0, 1, gst::Fraction::new(1, 1), None).is_err());
        assert!(display_dimensions(u32::MAX, 1, gst::Fraction::new(1, 1), None).is_err());
    }

    #[test]
    #[ignore = "requires an isolated media runtime; scripts/test-ui.sh"]
    fn unavailable_decoders_reject_clearly_and_release_preparation_capacity() {
        gst::init().unwrap();
        // Rank changes affect only this isolated test process and are restored
        // even on panic. The media harness serializes ignored tests.
        struct Restore(Vec<(gst::ElementFactory, gst::Rank)>);
        impl Drop for Restore {
            fn drop(&mut self) {
                for (factory, rank) in &self.0 {
                    factory.set_rank(*rank);
                }
            }
        }
        let factories = gst::ElementFactory::factories_with_type(
            gst::ElementFactoryType::DECODER | gst::ElementFactoryType::MEDIA_VIDEO,
            gst::Rank::NONE,
        );
        let restore = Restore(
            factories
                .into_iter()
                .map(|factory| {
                    let rank = factory.rank();
                    factory.set_rank(gst::Rank::NONE);
                    (factory, rank)
                })
                .collect(),
        );
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("synthetic.webm");
            let original = include_bytes!("../data/demo-video.webm");
            std::fs::write(&path, original).unwrap();
            let error = load(path)
                .await
                .err()
                .expect("No video decoder is available");
            assert!(error.to_string().contains("параметры видео"));
            assert_eq!(PREPARATIONS.available_permits(), 2);
        });
        drop(restore);
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("synthetic.webm");
            std::fs::write(&path, include_bytes!("../data/demo-video.webm")).unwrap();
            assert!(load(path).await.unwrap().preview().is_some());
        });
        assert_eq!(PREPARATIONS.available_permits(), 2);
    }

    #[test]
    #[ignore = "requires an isolated media runtime; scripts/test-ui.sh"]
    fn quicktime_rotation_audio_and_faststart_are_discovered() {
        gst::init().unwrap();
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = tempfile::tempdir().unwrap();
            for (codec, encoder) in [("RGB", ""), ("JPEG", "jpegenc !")] {
                for (par, expected_width, faststart) in [
                    ("1/1", 160, false),
                    ("1/1", 160, true),
                    ("6/5", 192, false),
                    ("6/5", 192, true),
                ] {
                    let path = directory.path().join(format!("synthetic-{codec}-{expected_width}-{faststart}.mov"));
                    // Plugins are installed by the existing UI CI; this creates a real
                    // MOV with an orientation matrix and a raw audio track.
                    let pipeline = gst::parse::launch(
                        &format!("qtmux name=mux ! filesink name=output \
                         videotestsrc num-buffers=5 ! video/x-raw,format=RGB,width=160,height=96,framerate=5/1,pixel-aspect-ratio={par} \
                         ! {encoder} taginject tags=\"image-orientation=rotate-90\" ! mux. \
                         audiotestsrc num-buffers=8 samplesperbuffer=1000 ! audio/x-raw,format=S16LE,channels=1,rate=8000 ! mux.")
                    ).unwrap().downcast::<gst::Pipeline>().unwrap();
                    let stop = Stop(pipeline.clone());
                    pipeline.by_name("mux").unwrap().set_property("faststart", faststart);
                    pipeline.by_name("output").unwrap().set_property("location", path.to_str().unwrap());
                    pipeline.set_state(gst::State::Playing).unwrap();
                    let message = pipeline.bus().unwrap().timed_pop_filtered(
                        gst::ClockTime::from_seconds(5), &[gst::MessageType::Eos, gst::MessageType::Error]
                    ).expect("Synthetic movie did not finish");
                    assert!(matches!(message.view(), gst::MessageView::Eos(_)), "{message:?}");
                    let mux_caps = pipeline.by_name("mux").unwrap().static_pad("video_0").unwrap().current_caps().unwrap();
                    let mux_par = mux_caps.structure(0).unwrap().get::<gst::Fraction>("pixel-aspect-ratio").unwrap_or(gst::Fraction::new(1, 1));
                    let expected_par = if par == "6/5" { gst::Fraction::new(6, 5) } else { gst::Fraction::new(1, 1) };
                    assert_eq!(mux_par, expected_par, "Codec {codec} lost PAR before qtmux");
                    drop(stop);
                    let original = std::fs::read(&path).unwrap();
                    let video = load(path).await.unwrap();
                    let mut uploaded = Vec::new();
                    video.upload().stream().await.unwrap().read_to_end(&mut uploaded).await.unwrap();
                    assert_eq!(uploaded, original);
                    assert_eq!(video.dimensions(), (96, expected_width), "Codec {codec}, PAR {par}");
                    assert!(video.has_audio());
                    assert!((video.duration().unwrap() - 1.0).abs() < 0.1);
                    assert_eq!(video.supports_streaming(), faststart);
                    let cover = image::load_from_memory(video.preview().unwrap()).unwrap();
                    assert_eq!((cover.width(), cover.height()), (96, expected_width as u32));
                }
            }
        });
    }

    #[test]
    #[ignore = "requires an isolated media runtime; scripts/test-ui.sh"]
    fn video_metadata_cover_and_readers_use_the_immutable_snapshot() {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("synthetic.webm");
            let original = include_bytes!("../data/demo-video.webm");
            std::fs::write(&path, original).unwrap();
            let video = load(path.clone()).await.unwrap();
            assert_eq!(video.dimensions(), (960, 540));
            assert!((video.duration().unwrap() - 8.0).abs() < 0.1);
            assert_eq!(video.mime(), "video/webm");
            assert!(!video.has_audio());
            assert!(video.supports_streaming());
            let preview = image::load_from_memory(video.preview().expect("Missing decoded cover")).unwrap();
            assert_eq!((preview.width(), preview.height()), (320, 180));
            let same = load(path.clone()).await.unwrap();
            assert!(video == same);
            assert!(video != video.clone().with_spoiler(true));
            assert!(video == video.clone().with_spoiler(true).with_spoiler(false));
            std::fs::write(&path, b"Changed original file").unwrap();
            let mut bytes = Vec::new();
            video.upload().stream().await.unwrap().read_to_end(&mut bytes).await.unwrap();
            assert_eq!(bytes, original);
            let saved = directory.path().join("chosen.webm");
            video.save(saved.clone(),tokio::sync::watch::channel(Default::default()).0).await.unwrap();
            assert_eq!(std::fs::read(&saved).unwrap(), original);
            assert!(video.save(saved.clone(),tokio::sync::watch::channel(Default::default()).0).await.is_err());
            assert_eq!(std::fs::read(&saved).unwrap(), original);
            assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 2);
            let mut playback = video.playback().await.unwrap();
            bytes.clear();
            playback.file.read_to_end(&mut bytes).unwrap();
            assert_eq!(bytes, original);
            assert!(matches!(playback.media, PlayableMedia::Video { width: 960, height: 540, size, .. } if size == original.len() as u64));
            assert_eq!(PREPARATIONS.available_permits(), 2);
        });
    }

    #[test]
    #[ignore = "requires an isolated media runtime; scripts/test-ui.sh"]
    fn queued_cancellation_and_invalid_inputs_release_preparation_capacity() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let directory = tempfile::tempdir().unwrap();
                let path = directory.path().join("synthetic.webm");
                std::fs::write(&path, include_bytes!("../data/demo-video.webm")).unwrap();
                let held = PREPARATIONS.acquire_many(2).await.unwrap();
                let (started, ready) = tokio::sync::oneshot::channel();
                let queued_path = path.clone();
                let queued = tokio::spawn(async move {
                    started.send(()).unwrap();
                    load(queued_path).await
                });
                ready.await.unwrap();
                queued.abort();
                assert!(queued.await.err().unwrap().is_cancelled());
                drop(held);
                assert_eq!(PREPARATIONS.available_permits(), 2);
                for data in [
                    &b"Not a video"[..],
                    &include_bytes!("../data/demo-sticker.png")[..],
                    &include_bytes!("../data/demo-voice.ogg")[..],
                ] {
                    std::fs::write(&path, data).unwrap();
                    assert!(load(path.clone()).await.is_err());
                    assert_eq!(PREPARATIONS.available_permits(), 2);
                }
                std::fs::write(&path, include_bytes!("../data/demo-video.webm")).unwrap();
                assert!(load(path).await.is_ok());
                assert_eq!(PREPARATIONS.available_permits(), 2);
            });
    }
}
