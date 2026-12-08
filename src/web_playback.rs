//! Container adaptation for WebKit. Ogg/Opus seeking is unreliable in its media
//! backend; remux the encoded packets into seekable WebM, without decoding or
//! changing the attachment saved by the Telegram downloader.
use crate::model::PlaybackFile;
use anyhow::{Context, Result, ensure};
use gstreamer::{self as gst, prelude::*};
use std::{
    io::{Seek, SeekFrom},
    os::fd::AsRawFd,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;
static WORKERS: Semaphore = Semaphore::const_new(2);
struct Cancel(Arc<AtomicBool>);
impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}
struct Stop(gst::Pipeline);
impl Drop for Stop {
    fn drop(&mut self) {
        let _ = self.0.set_state(gst::State::Null);
    }
}

pub async fn opus_webm(source: PlaybackFile) -> Result<PlaybackFile> {
    let slot = WORKERS.try_acquire().context("Подготовка аудио занята")?;
    let cancel = Cancel(Arc::new(AtomicBool::new(false)));
    let cancelled = cancel.0.clone();
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        remux(source, &cancelled)
    })
    .await?
}
fn remux(mut source: PlaybackFile, cancelled: &AtomicBool) -> Result<PlaybackFile> {
    gst::init()?;
    let size = source.file.metadata()?.len();
    ensure!(
        size > 0 && size <= 4 * 1024_u64.pow(3),
        "Неверный размер аудио"
    );
    use std::os::unix::fs::FileExt;
    let mut probe = [0; 512];
    let got = source.file.read_at(&mut probe, 0)?;
    if !probe[..got].starts_with(b"OggS") || !probe[..got].windows(8).any(|w| w == b"OpusHead") {
        return Ok(source);
    }
    source.file.seek(SeekFrom::Start(0))?;
    let output = crate::storage::temporary_file("preview")?;
    let pipeline = gst::parse::launch("fdsrc name=input ! oggdemux ! opusparse ! webmmux streamable=false ! fdsink name=output sync=false")?
        .downcast::<gst::Pipeline>().map_err(|_| anyhow::anyhow!("Не удалось подготовить аудио"))?;
    let _stop = Stop(pipeline.clone());
    pipeline
        .by_name("input")
        .context("Нет источника аудио")?
        .set_property("fd", source.file.as_raw_fd());
    let sink = pipeline.by_name("output").context("Нет хранилища аудио")?;
    sink.set_property("fd", output.as_raw_fd());
    let written = Arc::new(AtomicU64::new(0));
    let bytes = written.clone();
    let limit = size
        .saturating_mul(2)
        .saturating_add(1024 * 1024)
        .min(4 * 1024_u64.pow(3));
    sink.static_pad("sink")
        .context("Нет выхода аудио")?
        .add_probe(
            gst::PadProbeType::BUFFER | gst::PadProbeType::BUFFER_LIST,
            move |_, probe| {
                let length = match &probe.data {
                    Some(gst::PadProbeData::Buffer(buffer)) => buffer.size() as u64,
                    Some(gst::PadProbeData::BufferList(list)) => {
                        list.iter().fold(0_u64, |sum, buffer| {
                            sum.saturating_add(buffer.size() as u64)
                        })
                    }
                    _ => 0,
                };
                if bytes
                    .fetch_add(length, Ordering::AcqRel)
                    .saturating_add(length)
                    > limit
                {
                    return gst::PadProbeReturn::Drop;
                }
                gst::PadProbeReturn::Ok
            },
        );
    pipeline.set_state(gst::State::Playing)?;
    let bus = pipeline.bus().context("Нет состояния аудио")?;
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        ensure!(
            !cancelled.load(Ordering::Acquire),
            "Подготовка аудио отменена"
        );
        ensure!(
            written.load(Ordering::Acquire) <= limit,
            "Аудиоконтейнер превысил допустимый размер"
        );
        ensure!(
            Instant::now() < deadline,
            "Подготовка аудио не завершилась вовремя"
        );
        if let Some(message) = bus.timed_pop(gst::ClockTime::from_mseconds(50)) {
            match message.view() {
                gst::MessageView::Eos(_) => break,
                gst::MessageView::Error(_) => {
                    anyhow::bail!("GStreamer не смог подготовить Opus/WebM для воспроизведения")
                }
                _ => {}
            }
        }
    }
    pipeline.set_state(gst::State::Null)?;
    ensure!(
        written.load(Ordering::Acquire) <= limit,
        "Аудиоконтейнер превысил допустимый размер"
    );
    ensure!(
        output.metadata()?.len() > 0 && output.metadata()?.len() <= limit,
        "Неполное аудио"
    );
    Ok(PlaybackFile {
        file: output,
        media: source.media,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn voice_packets_are_remuxed_to_an_anonymous_bounded_webm_file() {
        use std::os::unix::fs::{FileExt, MetadataExt, PermissionsExt};
        let source = crate::demo::playback_preview(
            crate::model::PlayableMedia::Voice,
            tokio::sync::watch::channel(crate::model::PlaybackProgress::default()).0,
            true,
        )
        .await
        .unwrap();
        let crate::model::PlaybackSource::File(source) = source else {
            panic!()
        };
        let output = opus_webm(source).await.unwrap();
        let mut magic = [0; 4];
        output.file.read_at(&mut magic, 0).unwrap();
        assert_eq!(magic, [0x1a, 0x45, 0xdf, 0xa3]);
        let metadata = output.file.metadata().unwrap();
        assert_eq!(metadata.nlink(), 0);
        assert_eq!(metadata.permissions().mode() & 0o077, 0);
        assert!(
            metadata.len()
                < 2 * include_bytes!("../data/demo-voice.ogg").len() as u64 + 1024 * 1024
        );
        assert_eq!(WORKERS.available_permits(), 2);
    }
}
