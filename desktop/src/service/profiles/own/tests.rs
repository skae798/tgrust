use super::*;
static PHOTO_TEST: Mutex<()> = Mutex::const_new(());
fn details(first: &str, last: &str, about: &str) -> api::OwnProfileChange {
    api::OwnProfileChange::Details {
        details: api::ProfileDetails {
            first_name: first.into(),
            last_name: last.into(),
            about: about.into(),
        },
    }
}
async fn fixture() -> (Arc<Service>, Arc<Session>) {
    let service = Arc::new(Service::new(true));
    service.connect("demo").await.unwrap();
    service.get_own_profile("demo", "0", "1").await.unwrap();
    let session = service.authorized("demo").await.unwrap();
    (service, session)
}
#[tokio::test]
async fn own_avatar_survives_saved_messages_dialog_projection() {
    let (service, _session) = fixture().await;
    let api::Response::OwnProfile { profile, .. } =
        service.get_own_profile("demo", "0", "1").await.unwrap()
    else {
        panic!()
    };
    let reference = profile.avatar.unwrap();
    service.dialogs("demo", None).await.unwrap();
    service.load_image("demo", &reference).await.unwrap();
    assert!(service.media.get(&reference).is_some());
}
#[tokio::test]
async fn profile_edits_update_self_authored_messages_but_preserve_send_as_identity() {
    let (service, session) = fixture().await;
    let original = demo::own_profile();
    service
        .edit_own_profile(
            "demo",
            ("0", "1"),
            details(
                "Synthetic changed",
                &original.details.last_name,
                &original.details.about,
            ),
            false,
            false,
        )
        .await
        .unwrap();
    let mut message = demo::history(1).remove(0);
    message.self_authored = true;
    message.sender_peer = Some(2);
    message.sender = "Old synthetic self".into();
    let own = service.project_message(
        "demo",
        &session,
        1_i64.into(),
        message.clone(),
        service.media.next_epoch(),
    );
    assert_eq!(own.sender, "Synthetic changed");
    assert_eq!(own.self_authored, Some(true));
    message.self_authored = false;
    message.sender_peer = None;
    message.outgoing = true;
    message.sender = "Synthetic channel".into();
    let channel = service.project_message(
        "demo",
        &session,
        1_i64.into(),
        message,
        service.media.next_epoch(),
    );
    assert_eq!(channel.sender, "Synthetic channel");
    assert_eq!(channel.self_authored, Some(false));
}
async fn selected(service: &Service) -> (tempfile::TempDir, String) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("synthetic.png");
    std::fs::write(
        &path,
        include_bytes!("../../../../../data/demo-sticker.png"),
    )
    .unwrap();
    let preparation = service.begin_own_photo("demo", "0", "1").await.unwrap();
    let api::Response::OwnPhoto {
        reference: Some(reference),
        ..
    } = service
        .finish_own_photo(preparation, Some(path))
        .await
        .unwrap()
    else {
        panic!()
    };
    (directory, reference)
}
#[tokio::test]
async fn profile_photo_is_the_selected_immutable_jpeg_and_its_capability_closes_with_the_view() {
    let _serial = PHOTO_TEST.lock().await;
    let (service, session) = fixture().await;
    let (directory, reference) = selected(&service).await;
    let expected = service.media.get(&reference).unwrap();
    assert_eq!(image::load_from_memory(&expected).unwrap().width(), 512);
    std::fs::write(
        directory.path().join("synthetic.png"),
        b"replaced after selection",
    )
    .unwrap();
    service
        .cancel_own_photo("demo", ("0", "1"), "old-reference")
        .await
        .unwrap();
    assert!(service.media.get(&reference).is_some());
    let gate = session.actions.lock().await;
    let owned = service.clone();
    let token = reference.clone();
    let action = tokio::spawn(async move {
        owned
            .save_own_photo("demo", ("0", "1"), &token, true, true)
            .await
    });
    tokio::task::yield_now().await;
    service.cancel_own_profile("demo", "0", "1").await.unwrap();
    assert!(service.media.get(&reference).is_none());
    drop(gate);
    assert!(action.await.unwrap().is_ok());
    let Backend::Demo(state) = &session.backend else {
        panic!()
    };
    assert_eq!(
        &*state.lock().await.own_photo.as_ref().unwrap().1,
        expected.as_slice()
    );
}
#[tokio::test]
async fn stale_photo_selections_cancelled_previews_and_avatar_conflicts_do_not_upload_another_file()
{
    let _serial = PHOTO_TEST.lock().await;
    let (service, session) = fixture().await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("synthetic.png");
    std::fs::write(
        &path,
        include_bytes!("../../../../../data/demo-sticker.png"),
    )
    .unwrap();
    let first = service.begin_own_photo("demo", "0", "1").await.unwrap();
    let second = service.begin_own_photo("demo", "0", "1").await.unwrap();
    assert!(
        service
            .finish_own_photo(first, Some(path.clone()))
            .await
            .is_err()
    );
    let api::Response::OwnPhoto {
        reference: Some(reference),
        ..
    } = service.finish_own_photo(second, Some(path)).await.unwrap()
    else {
        panic!()
    };
    let Backend::Demo(state) = &session.backend else {
        panic!()
    };
    let changed = model::Avatar {
        peer: 2,
        photo: 123456789,
        dc: 1,
    };
    state.lock().await.own_profile.avatar = Some(changed);
    let api::Response::OwnProfileSaved { status, .. } = service
        .save_own_photo("demo", ("0", "1"), &reference, true, true)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(status, api::OwnProfileStatus::Conflict);
    assert_eq!(state.lock().await.own_profile.avatar, Some(changed));
    assert!(state.lock().await.own_photo.is_none());
    assert!(service.media.get(&reference).is_none());
    let (_directory, reference) = selected(&service).await;
    service
        .cancel_own_photo("demo", ("0", "1"), &reference)
        .await
        .unwrap();
    assert!(service.media.get(&reference).is_none());
    assert!(
        service
            .save_own_photo("demo", ("0", "1"), &reference, true, true)
            .await
            .is_err()
    );
    let (_directory, reference) = selected(&service).await;
    session.stop.send_replace(true);
    assert!(service.media.get(&reference).is_none());
}
#[tokio::test]
async fn cancelling_identity_wait_keeps_its_account_writer_until_the_filesystem_operation_finishes()
{
    let (_service, session) = fixture().await;
    let writer = session.actions.clone().lock_owned().await;
    let (entered, ready) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let owned = session.clone();
    let task = tokio::spawn(persist_identity(owned, writer, move || {
        let _ = entered.send(());
        wait.recv().unwrap();
        Ok(())
    }));
    ready.await.unwrap();
    task.abort();
    let _ = task.await;
    assert!(session.actions.try_lock().is_err());
    release.send(()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if session.actions.try_lock().is_ok() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}
#[tokio::test]
async fn edits_merge_unmodified_fields_and_keep_dirty_section_baselines() {
    let (service, session) = fixture().await;
    let Backend::Demo(state) = &session.backend else {
        panic!()
    };
    let original = state.lock().await.own_profile.clone();
    state.lock().await.own_profile.username = "external_alias".into();
    let api::Response::OwnProfileSaved {
        status, profile, ..
    } = service
        .edit_own_profile(
            "demo",
            ("0", "1"),
            details(
                "Synthetic changed",
                &original.details.last_name,
                &original.details.about,
            ),
            false,
            true,
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(status, api::OwnProfileStatus::Saved);
    assert_eq!(profile.username, "external_alias");
    let api::Response::OwnProfileSaved {
        status, profile, ..
    } = service
        .edit_own_profile(
            "demo",
            ("0", "1"),
            api::OwnProfileChange::Username {
                username: "synthetic_alias".into(),
            },
            true,
            false,
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(status, api::OwnProfileStatus::Conflict);
    assert_eq!(profile.username, "external_alias");
    assert_eq!(profile.details.first_name, "Synthetic changed");
    let api::Response::OwnProfileSaved { status, .. } = service
        .edit_own_profile(
            "demo",
            ("0", "1"),
            api::OwnProfileChange::Username {
                username: "synthetic_alias".into(),
            },
            true,
            false,
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(status, api::OwnProfileStatus::Saved);
    assert_eq!(state.lock().await.own_profile.username, "synthetic_alias");
}
#[tokio::test]
async fn accepted_writes_finish_after_close_but_not_after_auth_loss() {
    let (service, session) = fixture().await;
    let gate = session.actions.lock().await;
    let owned = service.clone();
    let action = tokio::spawn(async move {
        owned
            .edit_own_profile(
                "demo",
                ("0", "1"),
                api::OwnProfileChange::Username {
                    username: "synthetic_alias".into(),
                },
                true,
                false,
            )
            .await
    });
    tokio::task::yield_now().await;
    service.cancel_own_profile("demo", "0", "1").await.unwrap();
    drop(gate);
    assert!(action.await.unwrap().is_ok());
    assert!(service.get_own_profile("demo", "0", "1").await.is_err());
    service.get_own_profile("demo", "0", "2").await.unwrap();
    let gate = session.actions.lock().await;
    let owned = service.clone();
    let action = tokio::spawn(async move {
        owned
            .edit_own_profile(
                "demo",
                ("0", "2"),
                api::OwnProfileChange::Username {
                    username: "another_alias".into(),
                },
                true,
                false,
            )
            .await
    });
    tokio::task::yield_now().await;
    service.restart_login("demo").await.unwrap();
    drop(gate);
    assert!(action.await.unwrap().is_err());
    let Backend::Demo(state) = &session.backend else {
        panic!()
    };
    assert_eq!(state.lock().await.own_profile.username, "synthetic_alias");
}
#[tokio::test]
async fn editor_reads_are_account_owned_and_reset_the_renderer_namespace() {
    let (service, session) = fixture().await;
    service.connect("demo-work").await.unwrap();
    assert!(
        service
            .edit_own_profile(
                "demo-work",
                ("0", "1"),
                api::OwnProfileChange::Username {
                    username: "synthetic_alias".into()
                },
                true,
                false
            )
            .await
            .is_err()
    );
    let api::Response::Startup {
        search_scope: Some(scope),
        ..
    } = service.startup().await.unwrap()
    else {
        panic!()
    };
    service.get_own_profile("demo", &scope, "1").await.unwrap();
    service
        .cancel_own_profile("demo", "0", "100")
        .await
        .unwrap();
    assert!(
        session
            .own_profiles
            .current(scope.parse().unwrap(), 1)
            .is_ok()
    );
    assert!(service.get_own_profile("demo", "0", "100").await.is_err());
    let cleanup = api::Request::CancelOwnProfile {
        account: "demo".into(),
        scope,
        request: "1".into(),
    };
    assert!(cleanup.local_cleanup());
    assert_eq!(cleanup.connection_account(), Some("demo"));
}
