use super::*;

async fn fixture() -> Arc<Service> {
    let service = Arc::new(Service::new(true));
    service.connect("demo").await.unwrap();
    service.connect("demo-work").await.unwrap();
    let session = service.authorized("demo").await.unwrap();
    let Backend::Demo(demo) = &session.backend else {
        panic!()
    };
    let mut demo = demo.lock().await;
    let template = demo::history(1).remove(0);
    for chat in [1, 5] {
        demo.history.insert(
            chat,
            (1..=75)
                .map(|id| {
                    let mut message = template.clone();
                    message.id = id;
                    message.text = format!("Synthetic search <script>result {id}</script>");
                    message.timestamp = i64::from(id);
                    (id, message)
                })
                .collect(),
        );
    }
    drop(demo);
    service
}

fn batch(response: api::Response) -> api::SearchBatch {
    let api::Response::MessagesFound { batch, .. } = response else {
        panic!()
    };
    batch
}

#[tokio::test]
async fn page_retry_is_idempotent_and_peer_local_message_ids_are_not_global_duplicates() {
    let service = fixture().await;
    let first = batch(
        service
            .search_messages("demo", "0", "1", " Synthetic search ", None)
            .await
            .unwrap(),
    );
    assert_eq!(first.page, 0);
    assert_eq!(first.hits.len(), model::SEARCH_PAGE_SIZE);
    assert!(first.has_more);
    let again = batch(
        service
            .search_messages("demo", "0", "1", "Synthetic search", None)
            .await
            .unwrap(),
    );
    assert_eq!(
        serde_json::to_value(&first).unwrap(),
        serde_json::to_value(&again).unwrap()
    );
    let (a, b) = tokio::join!(
        service.search_page("demo", "0", "1", 1),
        service.search_page("demo", "0", "1", 1)
    );
    let second = batch(a.unwrap());
    assert_eq!(
        serde_json::to_value(&second).unwrap(),
        serde_json::to_value(batch(b.unwrap())).unwrap()
    );
    let third = batch(service.search_page("demo", "0", "1", 2).await.unwrap());
    assert!(!third.has_more);
    let hits: Vec<_> = first
        .hits
        .into_iter()
        .chain(second.hits)
        .chain(third.hits)
        .collect();
    let unique: HashSet<_> = hits.iter().map(|hit| (&hit.chat.id, hit.message)).collect();
    assert_eq!(unique.len(), 150);
    assert!(hits.iter().all(|hit| hit.summary.contains("<script>")));
    assert!(service.search_page("demo", "0", "1", 3).await.is_err());
    // The first page remains replayable after later pages have been fetched.
    assert_eq!(
        batch(service.search_page("demo", "0", "1", 0).await.unwrap())
            .hits
            .len(),
        50
    );
    assert!(service.search_page("demo-work", "0", "1", 0).await.is_err());
}

#[tokio::test]
async fn cancellations_fence_delayed_starts_without_limiting_the_number_of_queries() {
    let service = fixture().await;
    service.cancel_search("demo", "0", "2").await.unwrap();
    assert!(
        service
            .search_messages("demo", "0", "2", "Synthetic search", None)
            .await
            .is_err()
    );
    assert!(
        service
            .search_messages("demo", "0", "1", "Synthetic search", None)
            .await
            .is_err()
    );
    let scoped = batch(
        service
            .search_messages("demo", "0", "3", "Synthetic search", Some(5))
            .await
            .unwrap(),
    );
    assert!(scoped.hits.iter().all(|hit| hit.chat.id == "5"));
    service.cancel_search("demo", "0", "1").await.unwrap();
    assert_eq!(
        batch(service.search_page("demo", "0", "3", 0).await.unwrap())
            .hits
            .len(),
        50
    );
    assert!(
        service
            .search_messages("demo", "0", "3", "changed", Some(5))
            .await
            .is_err()
    );
    assert!(service.search_page("demo", "0", "3", 7).await.is_err());
    for invalid in ["0", "01", "-1", "18446744073709551616", "x"] {
        assert!(
            service
                .search_messages("demo", "0", invalid, "Synthetic", None)
                .await
                .is_err()
        );
    }
    assert!(
        service
            .search_messages("demo", "0", "4", " ", None)
            .await
            .is_err()
    );
    assert!(
        service
            .search_messages("demo", "0", "4", &"Я".repeat(2049), None)
            .await
            .is_err()
    );
    // Input validation does not replace the current query.
    assert!(service.search_page("demo", "0", "3", 0).await.is_ok());
    for request in 4..=140 {
        service
            .search_messages(
                "demo",
                "0",
                &request.to_string(),
                "No synthetic matches",
                None,
            )
            .await
            .unwrap();
    }
    let session = service.authorized("demo").await.unwrap();
    assert_eq!(session.search.0.lock().unwrap().latest, 140);
    assert!(service.search_page("demo", "0", "3", 0).await.is_err());
    // Cleanup still works after the account moves to an explicit sign-in flow.
    service.restart_login("demo").await.unwrap();
    service.cancel_search("demo", "0", "140").await.unwrap();
    assert!(session.search.0.lock().unwrap().active.is_none());
}

#[tokio::test]
async fn a_forum_scope_includes_all_topics_and_timed_excerpts_are_redacted() {
    let service = fixture().await;
    let session = service.authorized("demo").await.unwrap();
    let Backend::Demo(demo) = &session.backend else {
        panic!()
    };
    let mut demo = demo.lock().await;
    let mut messages = BTreeMap::new();
    for (id, topic) in [(1001, Some(100)), (1002, Some(200)), (1003, None)] {
        let mut message = demo::history(1).remove(0);
        message.id = id;
        message.text = "Synthetic topic search".into();
        message.topic = topic;
        message.ephemeral = id == 1003;
        messages.insert(id, message);
    }
    demo.history.insert(demo::FORUM_CHAT, messages);
    drop(demo);
    let found = batch(
        service
            .search_messages("demo", "0", "1", "Synthetic topic", Some(demo::FORUM_CHAT))
            .await
            .unwrap(),
    );
    let topics: HashSet<_> = found.hits.iter().map(|hit| hit.target.topic).collect();
    assert_eq!(
        topics,
        HashSet::from([Some(100), Some(200), Some(model::GENERAL_TOPIC)])
    );
    let timed = found.hits.iter().find(|hit| hit.ephemeral).unwrap();
    assert!(!timed.summary.contains("Synthetic topic"));
    assert!(timed.chat.avatar.is_none() && timed.chat.thumbnail.is_none());
}

#[tokio::test]
async fn cancel_drops_an_inflight_page_receiver_and_reconnect_rejects_the_old_cursor() {
    let service = fixture().await;
    let session = service.authorized("demo").await.unwrap();
    let query = session
        .search
        .start(0, 1, "Synthetic".into(), None)
        .unwrap();
    let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
    query.cursor.lock().await.source =
        Some(Source::Telegram(model::SearchHandle { requests: sender }));
    let worker = {
        let service = service.clone();
        tokio::spawn(async move { service.search_page("demo", "0", "1", 0).await })
    };
    let mut pending = receiver.recv().await.unwrap();
    service.cancel_search("demo", "0", "1").await.unwrap();
    assert!(worker.await.unwrap().is_err());
    tokio::time::timeout(std::time::Duration::from_secs(1), pending.closed())
        .await
        .unwrap();
    assert!(*query.stop.borrow());
    drop(session);
    service.demo_disconnect("demo").await.unwrap();
    service.connect("demo").await.unwrap();
    assert!(service.search_page("demo", "0", "1", 0).await.is_err());
    assert!(
        service
            .search_messages("demo", "0", "1", "Synthetic search", None)
            .await
            .is_ok()
    );
}

#[test]
fn summaries_are_bounded_literal_text_and_preserve_spoiler_redaction() {
    let mut message = demo::history(1).remove(0);
    message.text = format!("<b>secret</b> {}", "Я".repeat(1500));
    message.sender = "🙂".repeat(500);
    message.styles = vec![model::TextSpan {
        range: 3..9,
        style: model::TextStyle::Spoiler,
    }];
    let hit = project(model::SearchHit {
        chat: demo::chats().remove(0),
        message,
    });
    assert_eq!(hit.sender.chars().count(), 256);
    assert!(hit.summary.starts_with("<b>"));
    assert_eq!(hit.summary.chars().count(), 1024);
    assert!(!hit.summary.contains("secret"));
}

#[tokio::test]
async fn frontend_reloads_supersede_old_scopes_without_replacing_the_native_connection() {
    let service = fixture().await;
    async fn scope(service: &Service) -> String {
        let api::Response::Startup {
            search_scope: Some(scope),
            ..
        } = service.startup().await.unwrap()
        else {
            panic!()
        };
        scope
    }
    let first = scope(&service).await;
    service
        .search_messages("demo", &first, "100", "Synthetic search", None)
        .await
        .unwrap();
    let session = service.authorized("demo").await.unwrap();
    let old = session.search.get(first.parse().unwrap(), 100).unwrap();
    let second = scope(&service).await;
    let new = batch(
        service
            .search_messages("demo", &second, "1", "Synthetic search", Some(5))
            .await
            .unwrap(),
    );
    assert!(new.hits.iter().all(|hit| hit.chat.id == "5"));
    // An old renderer may finish cleanup or even a queued start after reload.
    service.cancel_search("demo", &first, "200").await.unwrap();
    assert!(
        service
            .search_messages("demo", &first, "201", "No synthetic matches", None)
            .await
            .is_err()
    );
    assert_eq!(
        serde_json::to_value(batch(
            service.search_page("demo", &second, "1", 0).await.unwrap()
        ))
        .unwrap(),
        serde_json::to_value(new).unwrap()
    );
    for _ in 0..5 {
        let scope = scope(&service).await;
        service
            .search_messages("demo", &scope, "1", "Synthetic search", None)
            .await
            .unwrap();
    }
    assert!(*old.stop.borrow());
    assert_eq!(
        service.authorized("demo").await.unwrap().connection,
        session.connection
    );
    assert!(
        service
            .search_messages("demo", &first, "202", "Synthetic search", None)
            .await
            .is_err()
    );
    assert!(
        service
            .search_messages("demo", "9999", "1", "Synthetic search", None)
            .await
            .is_err()
    );
    assert!(
        service
            .search_messages("demo", "01", "1", "Synthetic search", None)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn external_results_open_with_fresh_metadata_without_acknowledging_or_expanding_the_default_list()
 {
    let service = fixture().await;
    let session = service.authorized("demo").await.unwrap();
    let Backend::Demo(demo) = &session.backend else {
        panic!()
    };
    {
        let mut demo = demo.lock().await;
        let mut chat = demo::chats().into_iter().find(|chat| chat.id == 5).unwrap();
        chat.id = 151;
        chat.title = "<b>Synthetic external chat</b>".into();
        chat.read_inbox_max_id = 0;
        demo.extra_chats.insert(151, chat);
        let mut message = demo::history(1).remove(0);
        message.id = 901;
        message.text = "Synthetic external search target".into();
        message.outgoing = false;
        demo.history.insert(151, BTreeMap::from([(901, message)]));
    }
    let api::Response::Dialogs { snapshot, .. } = service.dialogs("demo", None).await.unwrap()
    else {
        panic!()
    };
    assert!(!snapshot.chats.iter().any(|chat| chat.id == "151"));
    let found = batch(
        service
            .search_messages("demo", "0", "1", "external search", None)
            .await
            .unwrap(),
    );
    assert_eq!(found.hits.len(), 1);
    assert_eq!(found.hits[0].target.chat, "151");
    let api::Response::SearchTarget { hit, .. } = service
        .resolve_search("demo", "0", "1", 151, 901)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(hit.chat.title, "<b>Synthetic external chat</b>");
    assert_eq!(hit.target.topic, None);
    let api::Response::Dialogs { snapshot, .. } = service.dialogs("demo", Some(151)).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(snapshot.chats.len(), demo::chats().len() + 1);
    let target = model::Conversation::from(151_i64);
    let api::Response::HistoryWindow { read, .. } = service
        .history_window("demo", target, api::WindowQuery::Around { message: 901 })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(read.cursor, 0);
    assert_eq!(demo.lock().await.read_view(target).unwrap().cursor, 0);
    service.mark_unread("demo", 151, true, 0).await.unwrap();
    assert!(demo.lock().await.read_view(target).unwrap().marked);
    let submission = || api::Submission {
        text: "Synthetic external reply".into(),
        spans: vec![],
        nonces: vec!["7654321".into()],
        uploads: vec![],
        reply_to: Some(901),
    };
    let api::Response::Sent { messages, .. } =
        service.send("demo", target, submission()).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(messages[0].reply_to, Some(901));
    let api::Response::Sent {
        messages: retried, ..
    } = service.send("demo", target, submission()).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(messages[0].id, retried[0].id);
    assert!(
        service
            .send("demo-work", target, submission())
            .await
            .is_err()
    );
    let change = api::DialogChange::Muted { muted: true };
    let api::Response::DialogChanged { snapshot, .. } =
        service.write_dialog("demo", 151, change).await.unwrap()
    else {
        panic!()
    };
    assert!(
        snapshot
            .chats
            .iter()
            .find(|chat| chat.id == "151")
            .unwrap()
            .muted
    );
    demo.lock()
        .await
        .extra_chats
        .get_mut(&151)
        .unwrap()
        .can_write = false;
    assert!(service.check_target("demo", target, true).await.is_err());
    assert!(service.send("demo", target, submission()).await.is_err());
    let api::Response::SearchTarget { hit, .. } = service
        .resolve_search("demo", "0", "1", 151, 901)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(!hit.chat.can_write);
    demo.lock()
        .await
        .history
        .get_mut(&151)
        .unwrap()
        .get_mut(&901)
        .unwrap()
        .ephemeral = true;
    let api::Response::SearchTarget { hit, .. } = service
        .resolve_search("demo", "0", "1", 151, 901)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(hit.ephemeral);
    assert_eq!(hit.summary, "Самоуничтожающееся сообщение");
    demo.lock()
        .await
        .history
        .get_mut(&151)
        .unwrap()
        .remove(&901);
    assert!(
        service
            .resolve_search("demo", "0", "1", 151, 901)
            .await
            .is_err()
    );
    service
        .search_messages("demo", "0", "2", "Synthetic", Some(1))
        .await
        .unwrap();
    assert!(
        service
            .resolve_search("demo", "0", "2", 151, 901)
            .await
            .is_err()
    );
    assert!(
        service
            .resolve_search("demo", "0", "1", 1, 1)
            .await
            .is_err()
    );
    assert!(
        service
            .resolve_search("demo-work", "0", "2", 151, 901)
            .await
            .is_err()
    );
    service.cancel_search("demo", "0", "2").await.unwrap();
    assert!(
        service
            .resolve_search("demo", "0", "2", 1, 1)
            .await
            .is_err()
    );
}
