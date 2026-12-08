use super::*;

async fn scene() -> Service {
    let service = Service::new(true);
    service.connect("demo").await.unwrap();
    service
}
fn window(response: api::Response) -> (Vec<api::Message>, bool, bool, Option<i32>, api::ReadState) {
    let api::Response::HistoryWindow {
        messages,
        has_older,
        has_newer,
        anchor,
        read,
        ..
    } = response
    else {
        panic!()
    };
    (messages, has_older, has_newer, anchor, read)
}
fn receipt(response: api::Response) -> (api::ReadState, bool, i32) {
    let api::Response::ReadUpdated {
        read,
        accepted,
        dialog_unread,
        ..
    } = response
    else {
        panic!()
    };
    (read, accepted, dialog_unread)
}

#[tokio::test]
async fn opening_an_unread_window_does_not_acknowledge_unseen_history_and_forward_pages_have_no_gaps()
 {
    let service = scene().await;
    let target = model::Conversation::from(1_i64);
    let session = service.authorized("demo").await.unwrap();
    let Backend::Demo(demo) = &session.backend else {
        panic!()
    };
    {
        let mut demo = demo.lock().await;
        let mut template = demo.history[&1].values().next().unwrap().clone();
        template.outgoing = false;
        template.attachment = None;
        let history = demo.history.get_mut(&1).unwrap();
        history.clear();
        for id in 1..=200 {
            let mut m = template.clone();
            m.id = id;
            m.text = format!("Synthetic unread {id}");
            history.insert(id, m);
        }
        demo.read_cursors.insert(target, 10);
    }
    let (first, _, mut newer, anchor, read) = window(
        service
            .history_window("demo", target, api::WindowQuery::Open)
            .await
            .unwrap(),
    );
    assert_eq!(anchor, Some(10));
    assert_eq!(read.cursor, 10);
    assert_eq!(read.unread, 190);
    assert!(newer);
    assert!(first.last().unwrap().id < 200);
    assert_eq!(demo.lock().await.read_view(target).unwrap().cursor, 10);
    let mut ids: Vec<_> = first.iter().map(|m| m.id).collect();
    while newer {
        let (page, _, more, _, _) = window(
            service
                .history_window(
                    "demo",
                    target,
                    api::WindowQuery::After {
                        after: *ids.last().unwrap(),
                    },
                )
                .await
                .unwrap(),
        );
        assert!(!page.is_empty());
        ids.extend(page.into_iter().map(|m| m.id));
        newer = more;
    }
    assert_eq!(ids, (1..=200).collect::<Vec<_>>());
    let (read, accepted, _) = receipt(
        service
            .read_visible("demo", target, 12, read.revision, false)
            .await
            .unwrap(),
    );
    assert!(accepted);
    assert_eq!(read.cursor, 12);
    assert_eq!(read.unread, 188);
}

#[tokio::test]
async fn an_old_visible_receipt_cannot_clear_a_manual_marker_and_explicit_reopen_does_not_read_all()
{
    let service = scene().await;
    let target = 1_i64.into();
    let (_, _, _, _, old) = window(
        service
            .history_window("demo", target, api::WindowQuery::Open)
            .await
            .unwrap(),
    );
    let (manual, _, _) = receipt(service.mark_unread("demo", 1, true, 0).await.unwrap());
    assert!(manual.marked);
    assert_ne!(manual.revision, old.revision);
    let (stale, accepted, _) = receipt(
        service
            .read_visible("demo", target, old.cursor, old.revision, true)
            .await
            .unwrap(),
    );
    assert!(!accepted);
    assert!(stale.marked);
    let (_, _, _, _, reopened) = window(
        service
            .history_window("demo", target, api::WindowQuery::Open)
            .await
            .unwrap(),
    );
    assert!(reopened.marked);
    assert!(reopened.unread > 0);
    let (cleared, accepted, _) = receipt(
        service
            .read_visible("demo", target, reopened.cursor, reopened.revision, true)
            .await
            .unwrap(),
    );
    assert!(accepted);
    assert!(!cleared.marked);
    assert_eq!(cleared.unread, reopened.unread);
}

#[tokio::test]
async fn topic_reads_leave_other_topics_and_accounts_unread_and_explicit_read_all_clears_the_dialog()
 {
    let service = scene().await;
    service.connect("demo-work").await.unwrap();
    let target = model::Conversation {
        chat: demo::FORUM_CHAT,
        topic: Some(100),
    };
    let (messages, _, _, _, read) = window(
        service
            .history_window("demo", target, api::WindowQuery::Open)
            .await
            .unwrap(),
    );
    assert_eq!(read.unread, 2);
    let last = messages.last().unwrap().id;
    let (read, accepted, count) = receipt(
        service
            .read_visible("demo", target, last, read.revision.clone(), false)
            .await
            .unwrap(),
    );
    assert!(accepted);
    assert_eq!(read.unread, 0);
    assert_eq!(count, 1);
    let api::Response::Topics { topics, .. } = service
        .topics("demo", demo::FORUM_CHAT, None)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(topics.iter().find(|t| t.id == 200).unwrap().unread, 1);
    let (_, _, _, _, other) = window(
        service
            .history_window("demo-work", target, api::WindowQuery::Open)
            .await
            .unwrap(),
    );
    assert_eq!(other.unread, 2);
    assert!(
        service
            .read_visible(
                "demo",
                model::Conversation {
                    chat: demo::FORUM_CHAT,
                    topic: Some(200)
                },
                last,
                read.revision,
                false
            )
            .await
            .is_err()
    );
    let (_, accepted, count) = receipt(
        service
            .mark_unread("demo", demo::FORUM_CHAT, false, i32::MAX)
            .await
            .unwrap(),
    );
    assert!(accepted);
    assert_eq!(count, 0);
    let api::Response::Topics { topics, .. } = service
        .topics("demo", demo::FORUM_CHAT, None)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(topics.iter().all(|t| t.unread == 0));
}

#[tokio::test]
async fn receipts_reject_outgoing_sources_invalid_versions_and_bare_forums() {
    let service = scene().await;
    let target = 1_i64.into();
    let (_, _, _, _, read) = window(
        service
            .history_window("demo", target, api::WindowQuery::Open)
            .await
            .unwrap(),
    );
    let api::Response::Sent { messages, .. } = service
        .send(
            "demo",
            target,
            api::Submission {
                text: "Synthetic outgoing".into(),
                spans: vec![],
                nonces: vec!["101".into()],
                uploads: vec![],
                reply_to: None,
            },
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(
        service
            .read_visible("demo", target, messages[0].id, read.revision.clone(), false)
            .await
            .is_err()
    );
    for revision in ["01", "+1", "-1", "18446744073709551616"] {
        assert!(
            service
                .read_visible("demo", target, 0, revision.into(), false)
                .await
                .is_err()
        );
    }
    assert!(
        service
            .history_window("demo", demo::FORUM_CHAT.into(), api::WindowQuery::Open)
            .await
            .is_err()
    );
    assert!(
        service
            .history_window(
                "demo",
                target,
                api::WindowQuery::Refresh {
                    after: 50,
                    through: 20
                }
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn explicit_read_all_keeps_messages_arriving_after_the_confirmed_boundary_unread() {
    let service = scene().await;
    service.demo_unread("demo").await.unwrap();
    let session = service.authorized("demo").await.unwrap();
    let Backend::Demo(demo) = &session.backend else {
        panic!()
    };
    {
        let mut demo = demo.lock().await;
        let history = demo.history.get_mut(&1).unwrap();
        let mut message = history[&240].clone();
        message.id = 241;
        message.text = "Synthetic later arrival".into();
        history.insert(241, message);
    }
    let (read, accepted, count) =
        receipt(service.mark_unread("demo", 1, false, 240).await.unwrap());
    assert!(accepted);
    assert_eq!(read.cursor, 240);
    assert_eq!(read.unread, 1);
    assert_eq!(count, 1);
}

#[tokio::test]
async fn unread_demo_fixture_is_rejected_before_accessing_real_account_storage() {
    assert!(Service::new(false).demo_unread("demo").await.is_err());
}
