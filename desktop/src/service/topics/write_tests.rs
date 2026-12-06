use super::*;

async fn snapshot(service: &Service, key: &str, id: i32) -> api::Topic {
    service
        .target_status(
            key,
            model::Conversation {
                chat: demo::FORUM_CHAT,
                topic: Some(id),
            },
            false,
        )
        .await
        .unwrap()
        .1
        .unwrap()
        .into()
}
async fn change(
    service: &Service,
    original: api::Topic,
    change: api::TopicChange,
) -> Result<api::TopicResult> {
    let api::Response::TopicWritten { result, .. } = service
        .write_topic(
            "demo",
            demo::FORUM_CHAT,
            api::TopicWrite::Change { original, change },
        )
        .await?
    else {
        panic!()
    };
    Ok(result)
}
fn create(title: &str, nonce: &str) -> api::TopicWrite {
    api::TopicWrite::Create {
        title: title.into(),
        nonce: nonce.into(),
    }
}
fn created(response: api::Response) -> api::Topic {
    let api::Response::TopicWritten {
        result: api::TopicResult::Created { topic },
        ..
    } = response
    else {
        panic!()
    };
    topic
}

#[tokio::test]
async fn creation_retries_keep_their_id_and_cannot_rebind_a_title_or_resurrect_a_deleted_topic() {
    let service = Service::new(true);
    service.connect("demo").await.unwrap();
    let topic = created(
        service
            .write_topic("demo", demo::FORUM_CHAT, create(" Synthetic ", "91"))
            .await
            .unwrap(),
    );
    assert_eq!(topic.title, "Synthetic");
    assert_eq!(
        created(
            service
                .write_topic("demo", demo::FORUM_CHAT, create("Synthetic", "91"))
                .await
                .unwrap()
        )
        .id,
        topic.id
    );
    assert!(
        service
            .write_topic("demo", demo::FORUM_CHAT, create("Different", "91"))
            .await
            .is_err()
    );
    change(&service, topic.clone(), api::TopicChange::Delete)
        .await
        .unwrap();
    assert!(matches!(
        service
            .write_topic("demo", demo::FORUM_CHAT, create("Synthetic", "91"))
            .await
            .unwrap(),
        api::Response::TopicWritten {
            result: api::TopicResult::Unconfirmed,
            ..
        }
    ));
    let second = created(
        service
            .write_topic("demo", demo::FORUM_CHAT, create("Synthetic", "92"))
            .await
            .unwrap(),
    );
    assert_ne!(second.id, topic.id);
    assert!(
        service
            .write_topic("demo", 1, create("Synthetic", "93"))
            .await
            .is_err()
    );
    for nonce in ["0", "01", "+1", "-0", "9223372036854775808"] {
        assert!(
            service
                .write_topic("demo", demo::FORUM_CHAT, create("Synthetic", nonce))
                .await
                .is_err()
        );
    }
    for title in ["", "a\nb", &"Я".repeat(65)] {
        assert!(
            service
                .write_topic("demo", demo::FORUM_CHAT, create(title, "93"))
                .await
                .is_err()
        );
    }
    assert!(
        service
            .write_topic(
                "demo",
                demo::FORUM_CHAT,
                api::TopicWrite::Change {
                    original: api::Topic { id: 0, ..topic },
                    change: api::TopicChange::Delete
                }
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn current_rights_and_title_conflicts_are_checked_after_waiting_for_the_account_writer() {
    let service = Arc::new(Service::new(true));
    service.connect("demo").await.unwrap();
    let original = snapshot(&service, "demo", 100).await;
    let api::TopicResult::Updated { topic } = change(
        &service,
        original.clone(),
        api::TopicChange::Rename {
            title: "Renamed synthetic".into(),
        },
    )
    .await
    .unwrap() else {
        panic!()
    };
    assert!(
        change(
            &service,
            original.clone(),
            api::TopicChange::Rename {
                title: "Overwrite stale snapshot".into()
            }
        )
        .await
        .is_err()
    );
    assert!(
        change(&service, original, api::TopicChange::Delete)
            .await
            .is_err()
    );
    assert!(
        change(
            &service,
            topic.clone(),
            api::TopicChange::Hidden { hidden: true }
        )
        .await
        .is_err()
    );
    let general = snapshot(&service, "demo", 1).await;
    assert!(
        change(&service, general.clone(), api::TopicChange::Delete)
            .await
            .is_err()
    );
    let api::TopicResult::Updated { topic: hidden } =
        change(&service, general, api::TopicChange::Hidden { hidden: true })
            .await
            .unwrap()
    else {
        panic!()
    };
    assert!(hidden.hidden && hidden.closed);
    let api::TopicResult::Updated { topic: opened } =
        change(&service, hidden, api::TopicChange::Closed { closed: false })
            .await
            .unwrap()
    else {
        panic!()
    };
    assert!(!opened.hidden && !opened.closed);
    let session = service.authorized("demo").await.unwrap();
    let Backend::Demo(demo) = &session.backend else {
        panic!()
    };
    let serial = session.send.lock().await;
    let request = {
        let service = service.clone();
        let topic = topic.clone();
        tokio::spawn(async move {
            change(&service, topic, api::TopicChange::Closed { closed: true }).await
        })
    };
    demo.lock()
        .await
        .topic_permissions
        .insert(demo::FORUM_CHAT, model::ForumPermissions::default());
    drop(serial);
    assert!(request.await.unwrap().is_err());
    let mut forged = topic;
    forged.mine = true;
    assert!(
        change(&service, forged, api::TopicChange::Closed { closed: true })
            .await
            .is_err()
    );
    assert!(
        service
            .write_topic("demo", demo::FORUM_CHAT, create("Forbidden", "94"))
            .await
            .is_err()
    );
    let api::Response::Topics {
        permissions: Some(permissions),
        ..
    } = service
        .topics("demo", demo::FORUM_CHAT, None)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(!permissions.create && !permissions.manage && !permissions.delete_messages);
    let mine = snapshot(&service, "demo", 200).await;
    assert!(
        change(&service, mine.clone(), api::TopicChange::Delete)
            .await
            .is_err()
    );
    assert!(
        change(&service, mine, api::TopicChange::Closed { closed: true })
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn deleting_a_topic_removes_its_messages_and_server_files_without_touching_other_accounts_or_local_cleanup()
 {
    let service = Service::new(true);
    service.connect("demo").await.unwrap();
    service.connect("demo-work").await.unwrap();
    let target = model::Conversation {
        chat: demo::FORUM_CHAT,
        topic: Some(100),
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("synthetic.txt");
    std::fs::write(&path, b"Synthetic topic attachment").unwrap();
    let owner = service.upload_owner("demo", target).await.unwrap();
    let files = service
        .uploads
        .begin(owner.clone(), "delete-topic".into())
        .unwrap()
        .load(vec![path], api::UploadKind::File)
        .await
        .unwrap();
    let api::Response::Sent { messages, .. } = service
        .send(
            "demo",
            target,
            api::Submission {
                text: "Synthetic".into(),
                spans: vec![],
                nonces: vec!["95".into()],
                uploads: vec![files[0].token.clone()],
                reply_to: None,
            },
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    let original = snapshot(&service, "demo", 100).await;
    change(&service, original.clone(), api::TopicChange::Delete)
        .await
        .unwrap();
    change(&service, original, api::TopicChange::Delete)
        .await
        .unwrap();
    assert!(service.history("demo", target, None).await.is_err());
    assert!(
        service
            .save(
                "demo",
                target,
                messages[0].id,
                dir.path().join("must-not-exist")
            )
            .await
            .is_err()
    );
    assert!(service.history("demo-work", target, None).await.is_ok());
    let session = service.authorized("demo").await.unwrap();
    let Backend::Demo(demo) = &session.backend else {
        panic!()
    };
    assert!(!demo.lock().await.attachments.contains_key(&messages[0].id));
    service
        .uploads
        .release(
            &service.local_upload_owner("demo", target).unwrap(),
            &[files[0].token.clone()],
        )
        .unwrap();
    assert!(
        service
            .uploads
            .get(&owner, &[files[0].token.clone()])
            .is_err()
    );
}

#[tokio::test]
async fn synthetic_creation_budget_allows_retries_at_capacity() {
    let service = Service::new(true);
    service.connect("demo").await.unwrap();
    for n in 1..=128 {
        service
            .write_topic(
                "demo",
                demo::FORUM_CHAT,
                create(&format!("Synthetic {n}"), &n.to_string()),
            )
            .await
            .unwrap();
    }
    assert!(
        service
            .write_topic("demo", demo::FORUM_CHAT, create("One too many", "129"))
            .await
            .is_err()
    );
    assert!(
        service
            .write_topic("demo", demo::FORUM_CHAT, create("Synthetic 1", "1"))
            .await
            .is_ok()
    );
}
