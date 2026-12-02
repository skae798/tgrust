use crate::model::UpdateStatus;
use std::time::Duration;
use tokio::sync::{mpsc, watch};

pub(super) async fn forward(
    mut changes: watch::Receiver<UpdateStatus>,
    mut stop: watch::Receiver<bool>,
    notify: mpsc::Sender<UpdateStatus>,
) {
    if *stop.borrow() {
        return;
    }
    // Deliver the leading change immediately. During a burst retain only the latest
    // watch value, with at most one queued notification and one delivery per 100 ms.
    let mut next = tokio::time::Instant::now();
    loop {
        tokio::select! {
            biased;
            _ = stop.changed() => break,
            _ = notify.closed() => break,
            change = changes.changed() => if change.is_err() { break; },
        }
        if next > tokio::time::Instant::now() {
            tokio::select! {
                biased;
                _ = stop.changed() => break,
                _ = notify.closed() => break,
                _ = tokio::time::sleep_until(next) => {},
            }
        }
        let permit = tokio::select! {
            biased;
            _ = stop.changed() => break,
            permit = notify.reserve() => match permit {
                Ok(permit) => permit,
                Err(_) => break,
            },
        };
        // Snapshot only after capacity is available: a slow UI must receive the
        // newest revisions, rather than a status captured before backpressure.
        permit.send(*changes.borrow_and_update());
        next = tokio::time::Instant::now() + Duration::from_millis(100);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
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
            let latest = tokio::time::timeout(Duration::from_millis(500), notifications.recv())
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
