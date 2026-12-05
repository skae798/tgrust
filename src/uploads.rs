use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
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
pub struct Identity {
    name: String,
    kind: UploadKind,
    size: usize,
    digest: [u8; 32],
}

// Stable opaque retry identity for an immutable upload, independent of its IPC capability.
impl std::fmt::Display for Identity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut digest = Sha256::new();
        digest.update([match self.kind {
            UploadKind::File => 0,
            UploadKind::Photo => 1,
        }]);
        digest.update((self.name.len() as u64).to_le_bytes());
        digest.update(self.name.as_bytes());
        digest.update((self.size as u64).to_le_bytes());
        digest.update(self.digest);
        for byte in digest.finalize() {
            write!(formatter, "{byte:02x}")?;
        }
        Ok(())
    }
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
    pub fn identity(&self) -> Identity {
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

    pub fn size(&self) -> usize {
        self.data.size
    }

    pub async fn stream(&self) -> Result<tokio::fs::File> {
        // Opening procfs creates an independent offset; try_clone would share
        // the offset with simultaneous readers/retries of this snapshot.
        tokio::fs::File::open(format!("/proc/self/fd/{}", self.data.file.as_raw_fd()))
            .await
            .context("Не удалось прочитать подготовленный файл")
    }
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
        data: Arc::new(Snapshot {
            file,
            size: usize::try_from(size)?,
            digest: digest.finalize().into(),
        }),
    })
}

#[cfg(test)]
pub fn fixture(name: &str, kind: UploadKind, bytes: &[u8]) -> Upload {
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
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use tokio::io::AsyncReadExt;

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
                assert_eq!(upload.data.file.metadata().unwrap().nlink(), 0);
                assert_eq!(
                    upload.data.file.metadata().unwrap().permissions().mode() & 0o777,
                    0o600
                );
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
