use super::*;

async fn fixture() -> Arc<Service> {
    let service = Arc::new(Service::new(true));
    service.connect("demo").await.unwrap();
    service.connect("demo-work").await.unwrap();
    service
}
fn snapshot(response: api::Response) -> api::DialogSnapshot {
    match response {
        api::Response::Dialogs { snapshot, .. } | api::Response::DialogChanged { snapshot, .. } => {
            snapshot
        }
        _ => panic!(),
    }
}
fn chat(snapshot: &api::DialogSnapshot, id: &str) -> api::Chat {
    snapshot
        .chats
        .iter()
        .find(|chat| chat.id == id)
        .unwrap()
        .clone()
}
fn folder(snapshot: &api::DialogSnapshot, id: i32) -> api::ChatFolder {
    snapshot
        .folders
        .as_ref()
        .unwrap()
        .iter()
        .find(|folder| folder.id == id)
        .unwrap()
        .clone()
}

#[tokio::test]
async fn settings_keep_folder_and_global_pins_independent_and_survive_transport_replacement() {
    let service = fixture().await;
    let initial = snapshot(service.dialogs("demo", None).await.unwrap());
    let work = snapshot(service.dialogs("demo-work", None).await.unwrap());
    assert_eq!(initial.revision, "1");
    assert!(!chat(&initial, "1").muted);
    let global = snapshot(
        service
            .write_dialog(
                "demo",
                1,
                api::DialogChange::Pinned {
                    pinned: false,
                    folder: None,
                },
            )
            .await
            .unwrap(),
    );
    assert!(!chat(&global, "1").pinned);
    let pinned = snapshot(
        service
            .write_dialog(
                "demo",
                1,
                api::DialogChange::Pinned {
                    pinned: true,
                    folder: Some(2),
                },
            )
            .await
            .unwrap(),
    );
    assert!(!chat(&pinned, "1").pinned);
    assert_eq!(folder(&pinned, 2).pinned[0], "1");
    let muted = snapshot(
        service
            .write_dialog("demo", 1, api::DialogChange::Muted { muted: true })
            .await
            .unwrap(),
    );
    assert!(chat(&muted, "1").muted);
    let archived = snapshot(
        service
            .write_dialog("demo", 1, api::DialogChange::Archived { archived: true })
            .await
            .unwrap(),
    );
    assert!(chat(&archived, "1").archived);
    assert!(!chat(&archived, "1").pinned);
    assert_eq!(folder(&archived, 2).pinned[0], "1");
    let unaffected = snapshot(service.dialogs("demo-work", None).await.unwrap());
    assert_eq!(chat(&unaffected, "1").archived, chat(&work, "1").archived);
    assert!(!chat(&unaffected, "1").muted);
    assert!(folder(&unaffected, 2).pinned.is_empty());
    service.demo_disconnect("demo").await.unwrap();
    service.connect("demo").await.unwrap();
    let recovered = snapshot(service.dialogs("demo", None).await.unwrap());
    assert_eq!(recovered.revision, "1");
    assert!(chat(&recovered, "1").muted && chat(&recovered, "1").archived);
    assert_eq!(folder(&recovered, 2).pinned[0], "1");
}

#[tokio::test]
async fn invalid_or_saved_message_settings_fail_before_mutation_and_preserve_folder_rules() {
    let service = fixture().await;
    service.demo_dialogs("demo", false).await.unwrap();
    let session = service.authorized("demo").await.unwrap();
    let before = snapshot(service.dialogs("demo", None).await.unwrap());
    for (id, change) in [
        (0, api::DialogChange::Muted { muted: true }),
        (99999, api::DialogChange::Muted { muted: true }),
        (2, api::DialogChange::Muted { muted: true }),
        (2, api::DialogChange::Archived { archived: true }),
        (
            1,
            api::DialogChange::Pinned {
                pinned: true,
                folder: Some(0),
            },
        ),
        (
            1,
            api::DialogChange::Pinned {
                pinned: true,
                folder: Some(999),
            },
        ),
        (
            1,
            api::DialogChange::Pinned {
                pinned: true,
                folder: Some(5),
            },
        ),
    ] {
        assert!(service.write_dialog("demo", id, change).await.is_err());
    }
    assert_eq!(
        session.dialogs.lock().await.revision,
        before.revision.parse::<u64>().unwrap()
    );
    let after = snapshot(service.dialogs("demo", None).await.unwrap());
    let rules = folder(&after, 5);
    assert_eq!(rules.excluded, vec!["1"]);
    assert_eq!(rules.included, vec!["3"]);
    assert!(rules.exclude_muted && rules.exclude_read && rules.exclude_archived);
    assert_eq!(rules.title, "<b>Synthetic rules</b>");
    assert!(!chat(&after, "2").muted && !chat(&after, "2").archived);
    assert!(
        Service::new(false)
            .demo_dialogs("unused", false)
            .await
            .is_err()
    );
    service.demo_dialogs("demo", true).await.unwrap();
    let changed = snapshot(service.dialogs("demo", None).await.unwrap());
    assert!(
        changed
            .folders
            .as_ref()
            .unwrap()
            .iter()
            .all(|folder| folder.id != 2)
    );
    assert_eq!(folder(&changed, 3).title, "Synthetic renamed folder");
}

#[tokio::test]
async fn account_snapshot_queue_is_linearizable_and_stopped_waiters_never_write() {
    let service = fixture().await;
    let mut tasks = tokio::task::JoinSet::new();
    for index in 0..16 {
        let service = service.clone();
        tasks.spawn(async move {
            if index % 2 == 0 {
                service
                    .write_dialog("demo", 1, api::DialogChange::Muted { muted: true })
                    .await
                    .unwrap()
            } else {
                service.dialogs("demo", None).await.unwrap()
            }
        });
    }
    let mut samples = Vec::new();
    let mut first_write = u64::MAX;
    while let Some(result) = tasks.join_next().await {
        let response = result.unwrap();
        let write = matches!(response, api::Response::DialogChanged { .. });
        let data = snapshot(response);
        let revision = data.revision.parse::<u64>().unwrap();
        if write {
            first_write = first_write.min(revision);
        }
        samples.push((revision, chat(&data, "1").muted));
    }
    samples.sort_unstable();
    assert_eq!(
        samples
            .iter()
            .map(|(revision, _)| *revision)
            .collect::<Vec<_>>(),
        (1..=16).collect::<Vec<_>>()
    );
    for (revision, muted) in samples {
        assert_eq!(muted, revision >= first_write);
    }
    let session = service.authorized("demo-work").await.unwrap();
    let held = session.dialogs.lock().await;
    let task = {
        let service = service.clone();
        tokio::spawn(async move {
            service
                .write_dialog("demo-work", 1, api::DialogChange::Muted { muted: true })
                .await
        })
    };
    session.stop.send_replace(true);
    drop(held);
    assert!(task.await.unwrap().is_err());
    let Backend::Demo(demo) = &session.backend else {
        panic!()
    };
    assert!(demo.lock().await.dialog_settings.is_empty());
}

#[tokio::test]
async fn snapshots_publish_read_fences_and_revision_exhaustion_precedes_writes() {
    let service = fixture().await;
    service.mark_unread("demo", 1, true, 0).await.unwrap();
    let data = snapshot(service.dialogs("demo", None).await.unwrap());
    assert!(chat(&data, "1").unread_mark);
    assert_ne!(chat(&data, "1").read_revision, "0");
    let session = service.authorized("demo-work").await.unwrap();
    session.dialogs.lock().await.revision = u64::MAX;
    assert!(
        service
            .write_dialog("demo-work", 1, api::DialogChange::Muted { muted: true })
            .await
            .is_err()
    );
    let Backend::Demo(demo) = &session.backend else {
        panic!()
    };
    assert!(demo.lock().await.dialog_settings.is_empty());
}
