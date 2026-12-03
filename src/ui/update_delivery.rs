use crate::model::UpdateStatus;
use std::time::Duration;
use tokio::sync::{mpsc, watch};

const CONTENT_INTERVAL: Duration = Duration::from_millis(16);
const METADATA_INTERVAL: Duration = Duration::from_millis(100);

fn content_changed(old: UpdateStatus, new: UpdateStatus) -> bool {
    old.events_revision != new.events_revision
        || old.bot_controls_revision != new.bot_controls_revision
}

fn metadata_changed(old: UpdateStatus, new: UpdateStatus) -> bool {
    old.revision != new.revision
        || old.folders_revision != new.folders_revision
        || old.reconnecting != new.reconnecting
}

pub(super) async fn forward(
    mut changes: watch::Receiver<UpdateStatus>,
    mut stop: watch::Receiver<bool>,
    notify: mpsc::Sender<UpdateStatus>,
) {
    if *stop.borrow() {
        return;
    }
    let mut delivered = UpdateStatus::default();
    let mut pending = delivered;
    let mut next_content = tokio::time::Instant::now();
    let mut next_metadata = next_content;
    let mut source_closed = false;
    loop {
        if !content_changed(delivered, pending) && !metadata_changed(delivered, pending) {
            if source_closed {
                break;
            }
            tokio::select! {
                biased;
                _ = stop.changed() => break,
                _ = notify.closed() => break,
                change = changes.changed() => match change {
                    Ok(()) => pending = *changes.borrow_and_update(),
                    Err(_) => break,
                },
            }
            continue;
        }
        // Received messages/buttons must not wait behind a dialog-list refresh.
        // Bound content delivery to one update per frame; keep metadata batched.
        let deadline = if content_changed(delivered, pending) {
            next_content
        } else {
            next_metadata.max(next_content)
        };
        if deadline > tokio::time::Instant::now() {
            tokio::select! {
                biased;
                _ = stop.changed() => break,
                _ = notify.closed() => break,
                change = changes.changed(), if !source_closed => match change {
                    Ok(()) => pending = *changes.borrow_and_update(),
                    Err(_) => source_closed = true,
                },
                _ = tokio::time::sleep_until(deadline) => {},
            }
            continue;
        }
        let permit = tokio::select! {
            biased;
            _ = stop.changed() => break,
            permit = notify.reserve() => match permit {
                Ok(permit) => permit,
                Err(_) => break,
            },
        };
        // Sample after backpressure so the queued update contains the newest data.
        pending = *changes.borrow_and_update();
        let now = tokio::time::Instant::now();
        let mut snapshot = pending;
        if now < next_metadata {
            // Keep these counters pending, including after the watch closes.
            // Advancing them on every content frame would also accelerate RPC refreshes.
            snapshot.revision = delivered.revision;
            snapshot.folders_revision = delivered.folders_revision;
            snapshot.reconnecting = delivered.reconnecting;
        }
        if !content_changed(delivered, snapshot) && !metadata_changed(delivered, snapshot) {
            continue;
        }
        if metadata_changed(delivered, snapshot) {
            next_metadata = now + METADATA_INTERVAL;
        }
        permit.send(snapshot);
        delivered = snapshot;
        next_content = now + CONTENT_INTERVAL;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .unwrap()
    }

    #[test]
    fn received_content_and_bot_controls_do_not_wait_for_metadata_batching() {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .unwrap()
            .block_on(async {
                for bot_controls in [false, true] {
                    let (changes, receive) = watch::channel(UpdateStatus::default());
                    let (stop, stopping) = watch::channel(false);
                    let (notify, mut notifications) = mpsc::channel(1);
                    let task = tokio::spawn(forward(receive, stopping, notify));
                    changes.send_modify(|status| status.revision = 1);
                    assert_eq!(notifications.recv().await.unwrap().revision, 1);
                    changes.send_modify(|status| status.revision = 2);
                    tokio::task::yield_now().await;
                    changes.send_modify(|status| {
                        if bot_controls {
                            status.bot_controls_revision = 1;
                        } else {
                            status.events_revision = 1;
                        }
                    });
                    let delivered =
                        tokio::time::timeout(Duration::from_millis(32), notifications.recv()).await;
                    stop.send(true).unwrap();
                    task.await.unwrap();
                    let status = delivered
                        .expect("Already received content waited for the 100 ms metadata batch")
                        .unwrap();
                    assert_eq!(
                        status.revision, 1,
                        "Content delivery accelerated metadata refreshes"
                    );
                    assert_eq!(
                        if bot_controls {
                            status.bot_controls_revision
                        } else {
                            status.events_revision
                        },
                        1
                    );
                }
            });
    }

    #[test]
    fn continuous_content_is_bounded_and_cannot_starve_metadata() {
        runtime().block_on(async {
            let (changes, receive) = watch::channel(UpdateStatus::default());
            let (stop, stopping) = watch::channel(false);
            let (notify, mut notifications) = mpsc::channel(1);
            let task = tokio::spawn(forward(receive, stopping, notify));
            changes.send_modify(|s| s.revision = 1);
            notifications.recv().await.unwrap();
            let mut previous = tokio::time::Instant::now();
            let mut metadata_progress = false;
            let mut last = UpdateStatus::default();
            for revision in 1..=20 {
                changes.send_modify(|s| {
                    s.events_revision = revision;
                    s.revision = revision + 1;
                    s.folders_revision = (revision + 1) * 2;
                    s.reconnecting = revision % 2 == 0;
                });
                last = notifications.recv().await.unwrap();
                assert_eq!(last.events_revision, revision);
                let now = tokio::time::Instant::now();
                assert!(now.duration_since(previous) >= CONTENT_INTERVAL);
                previous = now;
                metadata_progress |= last.revision > 1;
                assert!(notifications.try_recv().is_err());
            }
            assert!(
                metadata_progress,
                "Content traffic starved metadata refreshes"
            );
            if last.revision != 21 {
                last = tokio::time::timeout(Duration::from_millis(128), notifications.recv())
                    .await
                    .unwrap()
                    .unwrap();
            }
            assert_eq!(last.revision, 21);
            assert_eq!(last.folders_revision, 42);
            assert!(last.reconnecting);
            stop.send(true).unwrap();
            task.await.unwrap();
        });
    }

    #[test]
    fn a_slow_ui_receives_latest_content_without_early_metadata_refreshes() {
        runtime().block_on(async {
            let (changes, receive) = watch::channel(UpdateStatus::default());
            let (stop, stopping) = watch::channel(false);
            let (notify, mut notifications) = mpsc::channel(1);
            let task = tokio::spawn(forward(receive, stopping, notify));
            changes.send_modify(|s| s.revision = 1);
            while notifications.is_empty() {
                tokio::task::yield_now().await;
            }
            changes.send_modify(|s| {
                s.revision = 2;
                s.events_revision = 1;
            });
            let start = tokio::time::Instant::now();
            tokio::time::sleep(Duration::from_millis(32)).await;
            changes.send_modify(|s| {
                s.revision = 9;
                s.folders_revision = 18;
                s.events_revision = 1000;
                s.bot_controls_revision = 2;
                s.reconnecting = true;
            });
            assert_eq!(notifications.recv().await.unwrap().revision, 1);
            let content = notifications.recv().await.unwrap();
            assert_eq!(
                tokio::time::Instant::now().duration_since(start),
                Duration::from_millis(32)
            );
            assert_eq!(content.events_revision, 1000);
            assert_eq!(content.bot_controls_revision, 2);
            assert_eq!(content.revision, 1);
            assert_eq!(content.folders_revision, 0);
            assert!(!content.reconnecting);
            let metadata = notifications.recv().await.unwrap();
            assert_eq!(metadata.revision, 9);
            assert_eq!(metadata.folders_revision, 18);
            assert!(metadata.reconnecting);
            assert_eq!(metadata.events_revision, 1000);
            assert_eq!(metadata.bot_controls_revision, 2);
            stop.send(true).unwrap();
            task.await.unwrap();
        });
    }

    #[test]
    fn closing_the_source_flushes_metadata_left_after_content_delivery() {
        runtime().block_on(async {
            let (changes, receive) = watch::channel(UpdateStatus::default());
            let (_stop, stopping) = watch::channel(false);
            let (notify, mut notifications) = mpsc::channel(1);
            let task = tokio::spawn(forward(receive, stopping, notify));
            changes.send_modify(|s| s.revision = 1);
            notifications.recv().await.unwrap();
            changes.send_modify(|s| {
                s.revision = 2;
                s.events_revision = 1;
            });
            let content = notifications.recv().await.unwrap();
            assert_eq!(content.events_revision, 1);
            assert_eq!(content.revision, 1);
            drop(changes);
            let final_status =
                tokio::time::timeout(Duration::from_millis(128), notifications.recv())
                    .await
                    .unwrap()
                    .unwrap();
            assert_eq!(final_status.revision, 2);
            assert_eq!(final_status.events_revision, 1);
            task.await.unwrap();
            assert!(notifications.recv().await.is_none());
        });
    }

    #[test]
    fn first_update_reaches_the_ui_without_a_batching_delay() {
        let runtime = runtime();
        runtime.block_on(async {
            let (changes, receive) = watch::channel(UpdateStatus::default());
            let (_stop, stopping) = watch::channel(false);
            let (notify, mut notifications) = mpsc::channel(1);
            let task = tokio::spawn(forward(receive, stopping, notify));
            changes.send_modify(|status| status.revision = 1);
            let delivered =
                tokio::time::timeout(Duration::from_millis(250), notifications.recv()).await;
            task.abort();
            assert!(
                delivered.is_ok(),
                "The UI waited more than 250 ms for an already received update"
            );
            assert_eq!(delivered.unwrap().unwrap().revision, 1);
        });
    }

    #[test]
    fn bursts_coalesce_all_status_fields_and_do_not_delay_the_next_idle_update() {
        runtime().block_on(async {
            let (changes, receive) = watch::channel(UpdateStatus::default());
            let (stop, stopping) = watch::channel(false);
            let (notify, mut notifications) = mpsc::channel(1);
            let task = tokio::spawn(forward(receive, stopping, notify));
            changes.send_modify(|s| s.revision = 1);
            assert_eq!(notifications.recv().await.unwrap().revision, 1);
            for revision in 2..=1000 {
                changes.send_modify(|s| {
                    s.revision = revision;
                    s.folders_revision = revision * 2;
                    s.events_revision = revision * 3;
                    s.bot_controls_revision = revision * 4;
                    s.reconnecting = revision == 1000;
                });
            }
            let content = tokio::time::timeout(Duration::from_millis(32), notifications.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(content.events_revision, 3000);
            assert_eq!(content.bot_controls_revision, 4000);
            assert_eq!(content.revision, 1);
            assert_eq!(content.folders_revision, 0);
            assert!(!content.reconnecting);
            let latest = tokio::time::timeout(Duration::from_millis(128), notifications.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(latest.revision, 1000);
            assert_eq!(latest.folders_revision, 2000);
            assert_eq!(latest.events_revision, 3000);
            assert_eq!(latest.bot_controls_revision, 4000);
            assert!(latest.reconnecting);
            assert!(notifications.try_recv().is_err());
            tokio::time::sleep(Duration::from_millis(120)).await;
            changes.send_modify(|s| {
                s.revision = 1001;
                s.reconnecting = false;
            });
            let next = tokio::time::timeout(Duration::from_millis(250), notifications.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(next.revision, 1001);
            assert!(!next.reconnecting);
            stop.send(true).unwrap();
            task.await.unwrap();
        });
    }

    #[test]
    fn a_full_ui_queue_keeps_the_newest_snapshot_and_shutdown_stays_cancellable() {
        runtime().block_on(async {
            let (changes, receive) = watch::channel(UpdateStatus::default());
            let (stop, stopping) = watch::channel(false);
            let (notify, mut notifications) = mpsc::channel(1);
            let task = tokio::spawn(forward(receive, stopping, notify));
            changes.send_modify(|s| s.revision = 1);
            while notifications.is_empty() {
                tokio::task::yield_now().await;
            }
            changes.send_modify(|s| s.revision = 2);
            tokio::time::sleep(Duration::from_millis(120)).await;
            changes.send_modify(|s| s.revision = 999);
            assert_eq!(notifications.recv().await.unwrap().revision, 1);
            assert_eq!(notifications.recv().await.unwrap().revision, 999);
            changes.send_modify(|s| s.revision = 1000);
            tokio::time::sleep(Duration::from_millis(120)).await;
            changes.send_modify(|s| s.revision = 1001);
            tokio::time::sleep(Duration::from_millis(120)).await;
            stop.send(true).unwrap();
            tokio::time::timeout(Duration::from_millis(250), task)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(notifications.recv().await.unwrap().revision, 1000);
            assert!(notifications.recv().await.is_none());
        });
    }

    #[test]
    fn closed_ui_and_preexisting_stop_end_the_forwarder_without_another_update() {
        runtime().block_on(async {
            for stopped in [false, true] {
                let (_changes, receive) = watch::channel(UpdateStatus::default());
                let (_stop, stopping) = watch::channel(stopped);
                let (notify, notifications) = mpsc::channel(1);
                if !stopped {
                    drop(notifications);
                }
                tokio::time::timeout(
                    Duration::from_millis(250),
                    forward(receive, stopping, notify),
                )
                .await
                .unwrap();
            }
        });
    }

    #[test]
    fn shutdown_interrupts_batching_and_closed_source_delivers_its_final_revision() {
        runtime().block_on(async {
            let (changes, receive) = watch::channel(UpdateStatus::default());
            let (stop, stopping) = watch::channel(false);
            let (notify, mut notifications) = mpsc::channel(1);
            let task = tokio::spawn(forward(receive, stopping, notify));
            changes.send_modify(|s| s.revision = 1);
            assert_eq!(notifications.recv().await.unwrap().revision, 1);
            changes.send_modify(|s| s.revision = 2);
            tokio::task::yield_now().await;
            stop.send(true).unwrap();
            task.await.unwrap();
            assert!(notifications.recv().await.is_none());

            let (changes, receive) = watch::channel(UpdateStatus::default());
            let (_stop, stopping) = watch::channel(false);
            let (notify, mut notifications) = mpsc::channel(1);
            changes.send_modify(|s| {
                s.revision = 5;
                s.folders_revision = 7;
            });
            drop(changes);
            forward(receive, stopping, notify).await;
            let final_status = notifications.recv().await.unwrap();
            assert_eq!(final_status.revision, 5);
            assert_eq!(final_status.folders_revision, 7);
            assert!(notifications.recv().await.is_none());
        });
    }
}
