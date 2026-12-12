use std::fs::File;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use crate::model::{Upload, UploadKind};

const MAX_BYTES: u64 = 4 * 1024_u64.pow(3);
static PREPARATIONS: Semaphore = Semaphore::const_new(2);

/// No directory entry survives a crash. Readers never reopen the selected path.
pub(crate) struct Snapshot {
    file: File,
    size: usize,
    digest: [u8; 32],
}

#[derive(PartialEq, Eq)]
pub(crate) struct Identity {
    name: String,
    kind: UploadKind,
    size: usize,
    digest: [u8; 32],
}

impl PartialEq for Upload {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.kind == other.kind
            && self.data.size == other.data.size
            && self.data.digest == other.data.digest
    }
}
impl Eq for Upload {}

impl Upload {
    pub(crate) fn identity(&self) -> Identity {
        Identity {
            name: self.name.clone(),
            kind: self.kind,
            size: self.data.size,
            digest: self.data.digest,
        }
    }

    pub async fn load(path: PathBuf, kind: UploadKind, cancelled: Arc<AtomicBool>) -> Result<Self> {
        ensure!(!cancelled.load(Ordering::Relaxed), "Подготовка отменена");
        let permit = PREPARATIONS.acquire().await?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            ensure!(!cancelled.load(Ordering::Relaxed), "Подготовка отменена");
            let metadata = std::fs::metadata(&path).context("Не удалось открыть выбранный файл")?;
            ensure!(metadata.is_file(), "Выберите обычный файл");
            let file = File::open(&path)?;
            let before = file.metadata()?;
            ensure!(before.is_file(), "Выберите обычный файл");
            let name = crate::storage::attachment_name(
                &path.file_name().unwrap_or_default().to_string_lossy(),
                "Вложение",
            );
            let upload = snapshot(name, kind, &mut &file, before.len(), &cancelled)?;
            let after = file.metadata()?;
            ensure!(
                before.len() == after.len() && before.modified()? == after.modified()?,
                "Файл изменился во время подготовки. Выберите его заново"
            );
            Ok(upload)
        })
        .await?
    }

    pub async fn from_image(
        texture: gtk::gdk::Texture,
        index: usize,
        cancelled: Arc<AtomicBool>,
    ) -> Result<Self> {
        use gtk::gdk::prelude::TextureExt;
        let permit = PREPARATIONS.acquire().await?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            ensure!(!cancelled.load(Ordering::Relaxed), "Подготовка отменена");
            let bytes = texture.save_to_png_bytes();
            prepare_photo(
                format!("Изображение-{index}.jpg"),
                bytes.to_vec(),
                &cancelled,
            )
        })
        .await?
    }

    pub async fn detect(self, cancelled: Arc<AtomicBool>) -> Result<Self> {
        let permit = PREPARATIONS.acquire().await?;
        let mut file = self.stream().await?.into_std().await;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            ensure!(!cancelled.load(Ordering::Relaxed), "Подготовка отменена");
            let mut upload = self;
            let mut header = [0; 64];
            let len = file.read(&mut header)?;
            let head = &header[..len];
            let ext = upload
                .name
                .rsplit_once('.')
                .map(|(_, ext)| ext.to_ascii_lowercase())
                .unwrap_or_default();
            if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
                upload.kind = UploadKind::Gif;
            } else if matches!(
                image::guess_format(head),
                Ok(image::ImageFormat::Jpeg | image::ImageFormat::Png | image::ImageFormat::WebP)
            ) && upload.size() <= 20 * 1024 * 1024
                && !(head.get(12..16) == Some(b"VP8X")
                    && head.get(20).is_some_and(|flags| flags & 2 != 0))
                && !head.windows(4).any(|part| part == b"acTL")
            {
                let mut bytes = head.to_vec();
                file.read_to_end(&mut bytes)?;
                let stem = upload
                    .name
                    .rsplit_once('.')
                    .map_or(upload.name.as_str(), |(stem, _)| stem);
                if let Ok(photo) = prepare_photo(format!("{stem}.jpg"), bytes, &cancelled) {
                    return Ok(photo);
                }
            } else if let Some(mime) = media_mime(&ext, head) {
                use std::io::Seek;
                file.rewind()?;
                if mime.starts_with("audio/") {
                    if let Ok(duration) = crate::poll_video::audio_duration(&file, &cancelled) {
                        upload.kind = UploadKind::Audio { duration, mime };
                    }
                } else if let Ok(video) =
                    crate::poll_video::inspect(upload.clone(), file, &cancelled)
                {
                    let (width, height) = video.dimensions();
                    upload.kind = UploadKind::Video {
                        width,
                        height,
                        duration: std::time::Duration::from_secs_f64(
                            video.duration().unwrap_or_default(),
                        ),
                        audio: video.has_audio(),
                        streaming: video.supports_streaming(),
                        mime,
                    };
                    upload.preview = video.preview().map(Arc::from);
                }
            }
            ensure!(!cancelled.load(Ordering::Relaxed), "Подготовка отменена");
            Ok(upload)
        })
        .await?
    }

    pub fn size(&self) -> usize {
        self.data.size
    }

    pub async fn stream(&self) -> Result<tokio::fs::File> {
        // Opening procfs creates an independent offset; try_clone would share
        // the offset with simultaneous readers/retries of this snapshot.
        Ok(tokio::fs::File::from_std(
            crate::platform::reopen(&self.data.file)
                .context("Не удалось прочитать подготовленный файл")?,
        ))
    }
}

fn media_mime(ext: &str, head: &[u8]) -> Option<&'static str> {
    let mp4 = head.get(4..8) == Some(b"ftyp");
    let matroska = head.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]);
    match ext {
        "mp4" | "m4v" if mp4 => Some("video/mp4"),
        "mov" if mp4 || head.get(4..8) == Some(b"moov") => Some("video/quicktime"),
        "webm" if matroska => Some("video/webm"),
        "mkv" if matroska => Some("video/x-matroska"),
        "avi" if head.get(8..12) == Some(b"AVI ") => Some("video/x-msvideo"),
        "mp3" if head.starts_with(b"ID3") || matches!(head, [0xff, b, ..] if b & 0xe0 == 0xe0) => {
            Some("audio/mpeg")
        }
        "m4a" if mp4 => Some("audio/mp4"),
        "flac" if head.starts_with(b"fLaC") => Some("audio/flac"),
        "ogg" | "opus" | "oga" if head.starts_with(b"OggS") => Some("audio/ogg"),
        "wav" if head.get(8..12) == Some(b"WAVE") => Some("audio/wav"),
        _ => None,
    }
}

fn prepare_photo(name: String, bytes: Vec<u8>, cancelled: &AtomicBool) -> Result<Upload> {
    let photo = crate::poll_photo::prepare(name, bytes)?;
    let mut upload = snapshot(
        photo.name().into(),
        UploadKind::Photo,
        &mut photo.bytes(),
        photo.bytes().len() as u64,
        cancelled,
    )?;
    upload.preview = Some(photo.preview().into());
    Ok(upload)
}

fn snapshot(
    name: String,
    kind: UploadKind,
    source: &mut impl Read,
    size: u64,
    cancelled: &AtomicBool,
) -> Result<Upload> {
    ensure!(!cancelled.load(Ordering::Relaxed), "Подготовка отменена");
    ensure!(size > 0, "Нельзя отправить пустой файл");
    ensure!(size <= MAX_BYTES, "Файл больше 4 ГиБ");
    let mut file = crate::storage::temporary_file("outgoing")?;
    let mut digest = Sha256::new();
    let mut remaining = size;
    let mut buffer = [0; 64 * 1024];
    while remaining > 0 {
        ensure!(!cancelled.load(Ordering::Relaxed), "Подготовка отменена");
        let limit = usize::try_from(remaining.min(buffer.len() as u64))?;
        let read = source.read(&mut buffer[..limit])?;
        ensure!(read > 0, "Размер файла изменился во время подготовки");
        file.write_all(&buffer[..read])
            .context("Не удалось подготовить временную копию вложения")?;
        digest.update(&buffer[..read]);
        remaining -= read as u64;
    }
    ensure!(
        source.read(&mut buffer[..1])? == 0,
        "Размер файла изменился во время подготовки"
    );
    Ok(Upload {
        name,
        kind,
        preview: None,
        data: Arc::new(Snapshot {
            file,
            size: usize::try_from(size)?,
            digest: digest.finalize().into(),
        }),
    })
}

#[cfg(test)]
pub(crate) fn fixture(name: &str, kind: UploadKind, bytes: &[u8]) -> Upload {
    snapshot(
        name.into(),
        kind,
        &mut &bytes[..],
        bytes.len() as u64,
        &AtomicBool::new(false),
    )
    .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn detected_photos_use_snapshot_content_and_misleading_names_stay_files() {
        let original = fixture(
            "test.bin",
            UploadKind::File,
            include_bytes!("../data/demo-sticker.png"),
        );
        let photo = original.clone().detect(Default::default()).await.unwrap();
        assert!(original.kind == UploadKind::File && photo.kind == UploadKind::Photo);
        assert!(photo.preview.is_some());
        assert_eq!(photo.name, "test.jpg");
        for name in ["notes.jpg", "notes.mp4", "notes.mp3", "notes.txt"] {
            let upload = fixture(name, UploadKind::File, b"notes")
                .detect(Default::default())
                .await
                .unwrap();
            assert!(upload.kind == UploadKind::File);
            assert!(!photo.kind.album_compatible(upload.kind));
        }
    }

    #[tokio::test]
    #[ignore = "requires GStreamer codecs"]
    async fn detected_media_include_stream_attributes() {
        let audio = fixture(
            "music.WAV",
            UploadKind::File,
            include_bytes!("../data/demo-audio.wav"),
        )
        .detect(Default::default())
        .await
        .unwrap();
        assert!(
            matches!(audio.kind, UploadKind::Audio { duration, mime: "audio/wav" } if duration.as_secs() > 0)
        );
        let video = fixture(
            "clip.webm",
            UploadKind::File,
            include_bytes!("../data/demo-video.webm"),
        )
        .detect(Default::default())
        .await
        .unwrap();
        assert!(matches!(
            video.kind,
            UploadKind::Video {
                width: 960,
                height: 540,
                mime: "video/webm",
                ..
            }
        ));
        assert!(video.preview.is_some());
        assert!(video.kind.album_compatible(UploadKind::Photo));
        assert!(!audio.kind.album_compatible(video.kind));
    }

    #[test]
    fn cancellation_stops_before_reading_or_between_bounded_blocks() {
        struct Cancelling<'a> {
            flag: &'a AtomicBool,
            reads: usize,
        }
        impl Read for Cancelling<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                self.reads += 1;
                buffer.fill(b'X');
                self.flag.store(true, Ordering::Relaxed);
                Ok(buffer.len())
            }
        }
        let flag = AtomicBool::new(true);
        let mut source = Cancelling {
            flag: &flag,
            reads: 0,
        };
        assert!(
            snapshot(
                "x.txt".into(),
                UploadKind::File,
                &mut source,
                128 * 1024,
                &flag
            )
            .is_err()
        );
        assert_eq!(source.reads, 0);
        flag.store(false, Ordering::Relaxed);
        let error = snapshot(
            "x.txt".into(),
            UploadKind::File,
            &mut source,
            128 * 1024,
            &flag,
        )
        .err()
        .unwrap();
        assert_eq!(source.reads, 1);
        assert_eq!(error.to_string(), "Подготовка отменена");
    }

    #[test]
    fn selected_files_are_private_snapshots_with_independent_repeatable_readers() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join("notes.txt");
                std::fs::write(&path, b"Synthetic original bytes").unwrap();
                let upload = Upload::load(path.clone(), UploadKind::File, Default::default())
                    .await
                    .unwrap();
                let same = Upload::load(path.clone(), UploadKind::File, Default::default())
                    .await
                    .unwrap();
                assert!(upload == same);
                #[cfg(unix)]
                {
                    assert_eq!(upload.data.file.metadata().unwrap().nlink(), 0);
                    assert_eq!(
                        upload.data.file.metadata().unwrap().permissions().mode() & 0o777,
                        0o600
                    );
                }
                std::fs::write(&path, b"Changed source contents").unwrap();
                let changed = Upload::load(path.clone(), UploadKind::File, Default::default())
                    .await
                    .unwrap();
                assert!(upload != changed);
                let photo = Upload::load(path.clone(), UploadKind::Photo, Default::default())
                    .await
                    .unwrap();
                assert!(changed != photo);
                std::fs::rename(&path, dir.path().join("renamed.txt")).unwrap();
                let renamed = Upload::load(
                    dir.path().join("renamed.txt"),
                    UploadKind::File,
                    Default::default(),
                )
                .await
                .unwrap();
                assert!(changed != renamed);
                let mut first = upload.stream().await.unwrap();
                let mut second = upload.stream().await.unwrap();
                let mut prefix = [0; 4];
                first.read_exact(&mut prefix).await.unwrap();
                let mut bytes = Vec::new();
                second.read_to_end(&mut bytes).await.unwrap();
                assert_eq!(bytes, b"Synthetic original bytes");
                bytes.clear();
                first.read_to_end(&mut bytes).await.unwrap();
                assert_eq!(bytes, b"hetic original bytes");
                std::fs::write(&path, b"").unwrap();
                assert!(
                    Upload::load(path, UploadKind::File, Default::default())
                        .await
                        .is_err()
                );
                assert!(
                    Upload::load(dir.path().into(), UploadKind::File, Default::default())
                        .await
                        .is_err()
                );
            });
    }

    #[test]
    fn rejects_empty_oversized_truncated_and_growing_inputs() {
        assert!(
            snapshot(
                "x".into(),
                UploadKind::File,
                &mut &b""[..],
                0,
                &AtomicBool::new(false)
            )
            .is_err()
        );
        assert!(
            snapshot(
                "x".into(),
                UploadKind::File,
                &mut &b""[..],
                MAX_BYTES + 1,
                &AtomicBool::new(false)
            )
            .is_err()
        );
        assert!(
            snapshot(
                "x".into(),
                UploadKind::File,
                &mut &b"short"[..],
                100,
                &AtomicBool::new(false)
            )
            .is_err()
        );
        assert!(
            snapshot(
                "x".into(),
                UploadKind::File,
                &mut &b"longer"[..],
                2,
                &AtomicBool::new(false)
            )
            .is_err()
        );
    }
}
