use super::*;
fn source(id: &str) -> api::ProfileSource {
    api::ProfileSource::Peer { peer: id.into() }
}
#[tokio::test]
async fn profile_reads_keep_source_identity_and_never_acknowledge_history() {
    let service = Arc::new(Service::new(true));
    service.connect("demo").await.unwrap();
    service.connect("demo-work").await.unwrap();
    let session = service.authorized("demo").await.unwrap();
    let Backend::Demo(state) = &session.backend else {
        panic!()
    };
    let before = {
        let state = state.lock().await;
        (
            state.reads.revision(1),
            state.read_cursors.clone(),
            state.unread_marks.clone(),
        )
    };
    let api::Response::Profile { profile, .. } = service
        .get_profile("demo", "0", "1", source("10"))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(profile.id, "10");
    assert!(!profile.is_self);
    assert!(profile.phone.is_some());
    let api::Response::Profile { profile, .. } = service
        .get_profile("demo", "0", "2", api::ProfileSource::Own)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(profile.is_self);
    assert!(profile.blocked.is_none());
    let after = {
        let state = state.lock().await;
        (
            state.reads.revision(1),
            state.read_cursors.clone(),
            state.unread_marks.clone(),
        )
    };
    assert!(before == after);
    assert!(
        service
            .get_profile("demo", "0", "2", source("11"))
            .await
            .is_err()
    );
    service.cancel_profile("demo", "0", "3").await.unwrap();
    assert!(
        service
            .get_profile("demo", "0", "3", source("11"))
            .await
            .is_err()
    );
    let cleanup = api::Request::CancelProfile {
        account: "demo".into(),
        scope: "0".into(),
        request: "3".into(),
    };
    assert!(cleanup.local_cleanup());
    assert_eq!(cleanup.connection_account(), Some("demo"));
}
#[tokio::test]
async fn sender_profile_revalidates_the_real_message_author_and_topic() {
    let service = Arc::new(Service::new(true));
    service.connect("demo").await.unwrap();
    let session = service.authorized("demo").await.unwrap();
    let Backend::Demo(demo) = &session.backend else {
        panic!()
    };
    let mut original = demo::history(1).remove(0);
    original.id = 9001;
    original.sender_peer = Some(10);
    original.topic = None;
    demo.lock()
        .await
        .history
        .entry(1)
        .or_default()
        .insert(9001, original);
    let source = api::ProfileSource::Sender {
        target: api::Conversation {
            chat: "1".into(),
            topic: None,
        },
        message: 9001,
        peer: "10".into(),
    };
    let api::Response::Profile { profile, .. } = service
        .get_profile("demo", "0", "1", source.clone())
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(profile.id, "10");
    demo.lock()
        .await
        .history
        .get_mut(&1)
        .unwrap()
        .get_mut(&9001)
        .unwrap()
        .sender_peer = Some(11);
    assert!(service.get_profile("demo", "0", "2", source).await.is_err());
    demo.lock()
        .await
        .history
        .get_mut(&1)
        .unwrap()
        .get_mut(&9001)
        .unwrap()
        .sender_peer = Some(10);
    let wrong_topic = api::ProfileSource::Sender {
        target: api::Conversation {
            chat: "1".into(),
            topic: Some(100),
        },
        message: 9001,
        peer: "10".into(),
    };
    assert!(
        service
            .get_profile("demo", "0", "3", wrong_topic)
            .await
            .is_err()
    );
    service.restart_login("demo").await.unwrap();
    assert!(session.profiles.0.lock().unwrap().active.is_none());
}

#[tokio::test]
async fn blocking_is_account_owned_refreshes_the_real_list_and_preserves_offsets() {
    let service = Arc::new(Service::new(true));
    service.connect("demo").await.unwrap();
    service.connect("demo-work").await.unwrap();
    let mut events = service.events.subscribe();
    let api::Response::Blocked { page, .. } =
        service.get_blocked("demo", "0", "1", 0).await.unwrap()
    else {
        panic!()
    };
    assert!(page.next_offset.is_some());
    assert!(page.peers.iter().any(|p| p.id == "12"));
    service
        .set_profile_blocked("demo", "10", true)
        .await
        .unwrap();
    let event = events.recv().await.unwrap();
    assert_eq!(event.account, "demo");
    assert!(event.blocked_revision.is_some());
    let api::Response::Blocked { page, .. } =
        service.get_blocked("demo", "0", "2", 0).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(page.peers[0].id, "10");
    let api::Response::Blocked { page: other, .. } =
        service.get_blocked("demo-work", "0", "1", 0).await.unwrap()
    else {
        panic!()
    };
    assert!(!other.peers.iter().any(|p| p.id == "10"));
    service.unblock_peer("demo", "10").await.unwrap();
    service.unblock_peer("demo", "10").await.unwrap();
    assert!(
        service
            .set_profile_blocked("demo", "2", true)
            .await
            .is_err()
    );
    assert!(
        service
            .set_profile_blocked("demo", "1", true)
            .await
            .is_err()
    );
    assert!(service.get_blocked("demo", "0", "3", -1).await.is_err());
}
#[tokio::test]
async fn confirmed_blocks_keep_the_shown_peer_when_the_source_changes_and_reject_stopped_accounts()
{
    let service = Arc::new(Service::new(true));
    service.connect("demo").await.unwrap();
    let session = service.authorized("demo").await.unwrap();
    let Backend::Demo(demo) = &session.backend else {
        panic!()
    };
    let mut original = demo::history(1).remove(0);
    original.id = 9100;
    original.sender_peer = Some(10);
    demo.lock()
        .await
        .history
        .entry(1)
        .or_default()
        .insert(9100, original);
    let held = session.actions.lock().await;
    let owned = service.clone();
    let action = tokio::spawn(async move { owned.set_profile_blocked("demo", "10", true).await });
    tokio::task::yield_now().await;
    demo.lock()
        .await
        .history
        .get_mut(&1)
        .unwrap()
        .get_mut(&9100)
        .unwrap()
        .sender_peer = Some(11);
    drop(held);
    assert!(action.await.unwrap().is_ok());
    assert!(demo.lock().await.blocked.contains(&10));
    assert!(!demo.lock().await.blocked.contains(&11));
    let held = session.actions.lock().await;
    let owned = service.clone();
    let action = tokio::spawn(async move { owned.unblock_peer("demo", "12").await });
    tokio::task::yield_now().await;
    service.restart_login("demo").await.unwrap();
    drop(held);
    assert!(action.await.unwrap().is_err());
    assert!(demo.lock().await.blocked.contains(&12));
}
#[tokio::test]
async fn copy_fields_belong_to_one_displayed_snapshot_and_stop_when_it_closes() {
    let service = Arc::new(Service::new(true));
    service.connect("demo").await.unwrap();
    service.connect("demo-work").await.unwrap();
    service
        .get_profile("demo", "0", "1", source("10"))
        .await
        .unwrap();
    let phone = service
        .profile_text("demo", "0", "1", api::ProfileField::Phone)
        .await
        .unwrap();
    assert_eq!(phone.value, "+00000000010");
    let alias = service
        .profile_text("demo", "0", "1", api::ProfileField::Username { index: 0 })
        .await
        .unwrap();
    assert_eq!(alias.value, "@demo_anna");
    assert!(
        service
            .profile_text("demo-work", "0", "1", api::ProfileField::Phone)
            .await
            .is_err()
    );
    assert!(
        service
            .profile_text("demo", "0", "1", api::ProfileField::Username { index: 99 })
            .await
            .is_err()
    );
    assert!(
        service
            .get_profile("demo", "0", "9", source("0"))
            .await
            .is_err()
    );
    assert!(
        service
            .profile_text("demo", "0", "1", api::ProfileField::Phone)
            .await
            .is_ok()
    );
    service.cancel_profile("demo", "0", "1").await.unwrap();
    assert!(*phone.stopped.borrow());
    assert!(
        service
            .profile_text("demo", "0", "1", api::ProfileField::Phone)
            .await
            .is_err()
    );
}
#[tokio::test]
async fn old_renderers_and_pending_reads_cannot_survive_replacement_or_authentication_loss() {
    let service = Arc::new(Service::new(true));
    service.connect("demo").await.unwrap();
    let session = service.authorized("demo").await.unwrap();
    let api::Response::Startup {
        search_scope: Some(first),
        ..
    } = service.startup().await.unwrap()
    else {
        panic!()
    };
    service
        .get_profile("demo", &first, "100", source("10"))
        .await
        .unwrap();
    let api::Response::Startup {
        search_scope: Some(next),
        ..
    } = service.startup().await.unwrap()
    else {
        panic!()
    };
    service
        .get_profile("demo", &next, "1", source("11"))
        .await
        .unwrap();
    service.cancel_profile("demo", &first, "101").await.unwrap();
    assert!(
        service
            .profile_text("demo", &next, "1", api::ProfileField::Username { index: 0 })
            .await
            .is_ok()
    );
    let current = session.profiles.current(next.parse().unwrap(), 1).unwrap();
    let owned = session.clone();
    let (mut sender, receiver) = tokio::sync::oneshot::channel::<()>();
    let pending = tokio::spawn(async move {
        current
            .run(&owned, async {
                receiver.await?;
                Ok(())
            })
            .await
    });
    tokio::task::yield_now().await;
    service.restart_login("demo").await.unwrap();
    assert!(pending.await.unwrap().is_err());
    sender.closed().await;
}
