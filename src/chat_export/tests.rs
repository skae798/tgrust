use super::*;
use std::collections::VecDeque;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::AtomicUsize;

use sha2::{Digest, Sha256};

enum Asset {
    Bytes(Vec<u8>),
    Unavailable,
}

struct Fake {
    rows: VecDeque<Row<Asset>>,
    calls: Arc<AtomicUsize>,
    gate: Option<tokio::sync::oneshot::Receiver<()>>,
    collide: Option<PathBuf>,
    fail_history: bool,
}

impl Source for Fake {
    type Media = Asset;
    async fn next(&mut self) -> Result<Option<Row<Asset>>> {
        if let Some(path) = self.collide.take() {
            std::fs::create_dir(&path)?;
            std::fs::write(path.join("keep.txt"), b"Fictitious existing content")?;
        }
        if let Some(row) = self.rows.pop_front() {
            return Ok(Some(row));
        }
        if let Some(gate) = self.gate.take() {
            let _ = gate.await;
        }
        ensure!(!self.fail_history, "Synthetic history RPC failure");
        Ok(None)
    }
    async fn download(
        &mut self,
        media: &Asset,
        output: &mut PendingSave,
        _: &watch::Sender<ChatExportProgress>,
        _: ChatExportCounts,
    ) -> Result<Downloaded> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let Asset::Bytes(bytes) = media else {
            bail!("Synthetic unavailable media")
        };
        output.write(bytes).await?;
        Ok(Downloaded {
            bytes: bytes.len() as u64,
            expected: Some(bytes.len()),
            sha256: Sha256::digest(bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        })
    }
}

fn row(id: i32, timestamp: i64) -> Row<Asset> {
    Row {
        entry: Entry {
            id,
            timestamp,
            date_utc: "2026-12-01T12:00:00Z".into(),
            sender_id: Some(42),
            sender: "Вымышленный автор <b>".into(),
            outgoing: false,
            text: format!("Вымышленное сообщение {id}: <script>bad()</script> & \"текст\""),
            reply_to: None,
            edited: false,
            album: None,
            summary: Vec::new(),
            omitted: None,
            telegram: Some(
                serde_json::json!({"message":"<script>bad()</script>", "document_id":i64::MAX}),
            ),
            media: Vec::new(),
        },
        downloads: Vec::new(),
    }
}

fn source(rows: Vec<Row<Asset>>) -> Fake {
    Fake {
        rows: rows.into(),
        calls: Arc::new(AtomicUsize::new(0)),
        gate: None,
        collide: None,
        fail_history: false,
    }
}

fn metadata() -> Metadata {
    Metadata {
        chat_id: 42,
        title: "Вымышленная переписка </title><script>bad()</script>".into(),
        exported_at: 1_800_000_000,
        telegram_layer: grammers_tl_types::LAYER,
        participants: serde_json::json!([{"id":42,"name":"Вымышленный автор"}]),
        source: "synthetic".into(),
        upper_message_id: None,
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

async fn export(
    fake: Fake,
    destination: PathBuf,
    options: ChatExportOptions,
) -> Result<ChatExportReport> {
    let (_stop, cancel) = watch::channel(false);
    let (progress, _updates) = watch::channel(ChatExportProgress::default());
    run(
        fake,
        metadata(),
        options,
        destination,
        Cancellation::new(cancel),
        progress,
    )
    .await
}

fn options(media: bool) -> ChatExportOptions {
    ChatExportOptions {
        scope: ChatExportScope::All,
        include_media: media,
    }
}
fn read_json(directory: &Path) -> Value {
    serde_json::from_reader(File::open(directory.join("messages.json")).unwrap()).unwrap()
}

fn with_media(mut row: Row<Asset>, asset: Asset) -> Row<Asset> {
    row.entry.media.push(MediaFile {
        kind: "photo".into(),
        telegram_id: Some(333),
        original_name: "../../<bad> image.png".into(),
        mime_type: "image/png".into(),
        expected_size: Some(4),
        path: None,
        bytes: None,
        sha256: None,
        status: MediaStatus::NotRequested,
        error: None,
    });
    row.downloads.push(asset);
    row
}

#[test]
fn large_selection_is_chronological_paginated_escaped_and_lossless_in_json() {
    runtime().block_on(async {
        let temporary = tempfile::tempdir().unwrap();
        let destination = temporary.path().join("archive");
        let rows = (1..=1201)
            .rev()
            .map(|id| {
                let mut entry = row(id, 1_800_000_000);
                if id == 1000 {
                    entry.entry.reply_to = Some(1);
                }
                entry
            })
            .collect();
        let report = export(source(rows), destination.clone(), options(false))
            .await
            .unwrap();
        assert_eq!(report.counts.messages, 1201);
        let json = read_json(&destination);
        let messages = json["messages"].as_array().unwrap();
        assert_eq!(messages.first().unwrap()["id"], 1);
        assert_eq!(messages.last().unwrap()["id"], 1201);
        assert_eq!(
            messages[0]["telegram"]["document_id"].as_i64(),
            Some(i64::MAX)
        );
        let first = std::fs::read_to_string(destination.join("messages-000001.html")).unwrap();
        assert!(first.contains("messages-000003.html#message-1"));
        assert!(!first.contains("<script>"));
        assert!(first.contains("&lt;script&gt;"));
        assert!(first.contains("Content-Security-Policy"));
        let index = std::fs::read_to_string(destination.join("index.html")).unwrap();
        assert!(!index.contains("</title><script>"));
        assert!(index.contains("messages-000003.html"));
        #[cfg(unix)]
        assert_eq!(
            destination.metadata().unwrap().permissions().mode() & 0o777,
            0o700
        );
        #[cfg(unix)]
        assert_eq!(
            destination
                .join("messages.json")
                .metadata()
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(std::fs::read_dir(temporary.path()).unwrap().count(), 1);
    });
}

#[test]
fn message_and_day_limits_include_the_boundary_and_deduplicate() {
    runtime().block_on(async {
        let temporary = tempfile::tempdir().unwrap();
        for (directory, scope, expected) in [
            (
                "messages",
                ChatExportScope::LastMessages { count: 2 },
                vec![2, 3],
            ),
            ("days", ChatExportScope::LastDays { days: 1 }, vec![2, 3]),
        ] {
            let destination = temporary.path().join(directory);
            let fake = source(vec![
                row(3, 1_800_000_000),
                row(3, 1_800_000_000),
                row(2, 1_800_000_000 - 86400),
                row(1, 1_800_000_000 - 86401),
            ]);
            export(
                fake,
                destination.clone(),
                ChatExportOptions {
                    scope,
                    include_media: false,
                },
            )
            .await
            .unwrap();
            assert_eq!(
                read_json(&destination)["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|row| row["id"].as_i64().unwrap() as i32)
                    .collect::<Vec<_>>(),
                expected
            );
        }
    });
}

#[test]
fn media_is_optional_and_saved_files_keep_hashes_without_using_remote_paths() {
    runtime().block_on(async {
        let temporary = tempfile::tempdir().unwrap();
        for enabled in [false, true] {
            let fake = source(vec![with_media(
                row(3, 1_800_000_000),
                Asset::Bytes(vec![1, 2, 3, 4]),
            )]);
            let calls = fake.calls.clone();
            let destination = temporary.path().join(format!("media-{enabled}"));
            let report = export(fake, destination.clone(), options(enabled))
                .await
                .unwrap();
            assert_eq!(calls.load(Ordering::Relaxed), usize::from(enabled));
            assert_eq!(report.counts.media_files, u64::from(enabled));
            let json = read_json(&destination);
            let file = &json["messages"][0]["media"][0];
            if enabled {
                assert_eq!(
                    std::fs::read(destination.join("media/3-0.png")).unwrap(),
                    vec![1, 2, 3, 4]
                );
                assert_eq!(
                    file["sha256"],
                    Sha256::digest([1, 2, 3, 4])
                        .iter()
                        .map(|byte| format!("{byte:02x}"))
                        .collect::<String>()
                );
            } else {
                assert!(file["path"].is_null());
                assert_eq!(file["status"], "not_requested");
            }
            assert_eq!(file["original_name"], "../../<bad> image.png");
        }
    });
}

#[test]
fn unavailable_media_is_reported_without_losing_the_message_or_publishing_partial_files() {
    runtime().block_on(async {
        let temporary = tempfile::tempdir().unwrap();
        let destination = temporary.path().join("archive");
        let report = export(
            source(vec![with_media(row(3, 1_800_000_000), Asset::Unavailable)]),
            destination.clone(),
            options(true),
        )
        .await
        .unwrap();
        assert_eq!(report.counts.messages, 1);
        assert_eq!(report.counts.unavailable_media, 1);
        let json = read_json(&destination);
        assert_eq!(json["media_complete"], false);
        assert_eq!(json["messages"][0]["media"][0]["status"], "unavailable");
        assert_eq!(
            std::fs::read_dir(destination.join("media"))
                .unwrap()
                .count(),
            0
        );
    });
}

#[test]
fn cancellation_during_a_held_fetch_removes_staging_and_preserves_other_files() {
    runtime().block_on(async {
        let temporary = tempfile::tempdir().unwrap();
        std::fs::write(temporary.path().join("keep"), b"Unrelated fictitious file").unwrap();
        let destination = temporary.path().join("archive");
        let (release, gate) = tokio::sync::oneshot::channel();
        let mut fake = source(vec![row(3, 1_800_000_000)]);
        fake.gate = Some(gate);
        let (stop, cancel) = watch::channel(false);
        let (progress, mut updates) = watch::channel(ChatExportProgress::default());
        let output = destination.clone();
        let task = tokio::spawn(run(
            fake,
            metadata(),
            options(false),
            output,
            Cancellation::new(cancel),
            progress,
        ));
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while updates.borrow().counts.messages == 0 {
                updates.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        stop.send_replace(true);
        assert!(task.await.unwrap().is_err());
        assert!(release.send(()).is_err());
        assert!(!destination.exists());
        assert_eq!(std::fs::read_dir(temporary.path()).unwrap().count(), 1);
    });
}

#[test]
fn an_existing_or_racing_destination_is_never_overwritten() {
    runtime().block_on(async {
        let temporary = tempfile::tempdir().unwrap();
        for race in [false, true] {
            let destination = temporary.path().join(format!("archive-{race}"));
            let mut fake = source(vec![row(3, 1_800_000_000)]);
            if race {
                fake.collide = Some(destination.clone());
            } else {
                std::fs::create_dir(&destination).unwrap();
                std::fs::write(destination.join("keep.txt"), b"Fictitious existing content")
                    .unwrap();
            }
            assert!(
                export(fake, destination.clone(), options(false))
                    .await
                    .is_err()
            );
            assert_eq!(
                std::fs::read(destination.join("keep.txt")).unwrap(),
                b"Fictitious existing content"
            );
            assert!(!destination.join("messages.json").exists());
        }
        assert_eq!(std::fs::read_dir(temporary.path()).unwrap().count(), 2);
    });
}

#[test]
fn empty_ranges_and_timed_tombstones_do_not_invent_or_retain_content() {
    runtime().block_on(async {
        let temporary = tempfile::tempdir().unwrap();
        let empty = temporary.path().join("empty");
        export(source(vec![]), empty.clone(), options(false))
            .await
            .unwrap();
        assert_eq!(read_json(&empty)["messages"], serde_json::json!([]));
        let mut timed = row(3, 1_800_000_000);
        timed.entry.omitted = Some("self_destructing".into());
        timed.entry.text.clear();
        timed.entry.telegram = None;
        let destination = temporary.path().join("timed");
        let report = export(source(vec![timed]), destination.clone(), options(true))
            .await
            .unwrap();
        assert_eq!(report.counts.omitted_timed_messages, 1);
        assert!(read_json(&destination)["messages"][0]["telegram"].is_null());
    });
}

#[test]
fn a_history_failure_discards_the_entire_unfinished_archive() {
    runtime().block_on(async {
        let temporary = tempfile::tempdir().unwrap();
        let destination = temporary.path().join("archive");
        let mut fake = source(vec![with_media(
            row(3, 1_800_000_000),
            Asset::Bytes(vec![1, 2, 3, 4]),
        )]);
        fake.fail_history = true;
        let error = export(fake, destination.clone(), options(true))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("Synthetic history RPC failure"));
        assert!(!destination.exists());
        assert_eq!(std::fs::read_dir(temporary.path()).unwrap().count(), 0);
    });
}

#[test]
#[cfg(unix)]
fn existing_and_dangling_destination_symlinks_are_not_followed() {
    runtime().block_on(async {
        let temporary = tempfile::tempdir().unwrap();
        for existing in [false, true] {
            let target = temporary.path().join(format!("target-{existing}"));
            if existing {
                std::fs::create_dir(&target).unwrap();
            }
            let destination = temporary.path().join(format!("archive-{existing}"));
            std::os::unix::fs::symlink(&target, &destination).unwrap();
            assert!(
                export(
                    source(vec![row(3, 1_800_000_000)]),
                    destination.clone(),
                    options(false)
                )
                .await
                .is_err()
            );
            assert!(destination.is_symlink());
            assert_eq!(target.exists(), existing);
            if existing {
                assert_eq!(std::fs::read_dir(target).unwrap().count(), 0);
            }
        }
    });
}
