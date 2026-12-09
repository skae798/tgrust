use super::*;

async fn fixture() -> (Service, model::Message) {
    let service = Service::new(true);
    service.connect("demo").await.unwrap();
    service.connect("demo-work").await.unwrap();
    let mut message = demo::history(1)
        .into_iter()
        .find(|m| m.photo_preview && !m.ephemeral)
        .unwrap();
    message.id = 100;
    message.can_delete = true;
    message.thumbnail = Some(model::AttachmentThumbnail::Photo(999));
    message.media_spoiler = message.thumbnail;
    let session = service.authorized("demo").await.unwrap();
    let Backend::Demo(demo) = &session.backend else {
        panic!()
    };
    demo.lock()
        .await
        .history
        .get_mut(&5)
        .unwrap()
        .insert(100, message.clone());
    (service, message)
}

async fn project(service: &Service, message: model::Message) -> api::Message {
    let session = service.authorized("demo").await.unwrap();
    service.project_message(
        "demo",
        &session,
        5_i64.into(),
        message,
        service.media.next_epoch(),
    )
}

#[tokio::test]
async fn dialog_thumbnail_can_reference_a_forum_topic_but_conversation_images_cannot_cross_topics()
{
    let (service, mut message) = fixture().await;
    message.media_spoiler = None;
    message.topic = Some(9);
    let session = service.authorized("demo").await.unwrap();
    let Backend::Demo(demo) = &session.backend else {
        panic!()
    };
    demo.lock()
        .await
        .history
        .get_mut(&5)
        .unwrap()
        .insert(100, message.clone());
    let reference = project(&service, message.clone()).await.thumbnail.unwrap();
    assert!(service.load_image("demo", &reference).await.is_err());
    let mut chat = demo::chats().into_iter().find(|chat| chat.id == 5).unwrap();
    chat.forum = true;
    chat.last_message_id = message.id;
    chat.preview_image = message.preview_image(5);
    let reference = service
        .project_chat("demo", &session, chat, service.media.next_epoch())
        .thumbnail
        .unwrap();
    service.load_image("demo", &reference).await.unwrap();
    assert!(service.media.get(&reference).is_some());
}

#[tokio::test]
async fn late_thumbnail_preserves_consent_only_for_the_same_source_and_rotates_disabled_urls() {
    let (service, mut message) = fixture().await;
    message.thumbnail = None;
    let session = service.authorized("demo").await.unwrap();
    let Backend::Demo(demo) = &session.backend else {
        panic!()
    };
    demo.lock()
        .await
        .history
        .get_mut(&5)
        .unwrap()
        .insert(100, message.clone());
    let before = project(&service, message.clone()).await;
    let reference = before.spoiler_token.unwrap();
    assert!(before.revealed_thumbnail.is_none());
    assert!(matches!(
        service
            .reveal_media("demo", 5_i64.into(), 100, &reference)
            .await
            .unwrap(),
        api::Response::MediaRevealed {
            thumbnail: None,
            ..
        }
    ));
    message.thumbnail = message.media_spoiler;
    demo.lock()
        .await
        .history
        .get_mut(&5)
        .unwrap()
        .insert(100, message.clone());
    let late = project(&service, message.clone()).await;
    assert_eq!(late.spoiler_token.as_deref(), Some(reference.as_str()));
    let first = late.revealed_thumbnail.unwrap();
    service.load_image("demo", &first).await.unwrap();
    message.thumbnail = None;
    demo.lock()
        .await
        .history
        .get_mut(&5)
        .unwrap()
        .insert(100, message.clone());
    let absent = project(&service, message.clone()).await;
    assert!(absent.revealed_thumbnail.is_none());
    assert!(service.media.get(&first).is_none());
    message.thumbnail = message.media_spoiler;
    demo.lock()
        .await
        .history
        .get_mut(&5)
        .unwrap()
        .insert(100, message.clone());
    let restored = project(&service, message).await.revealed_thumbnail.unwrap();
    assert_ne!(restored, first);
    service.load_image("demo", &restored).await.unwrap();
    assert!(service.media.get(&first).is_none());
    assert!(service.media.get(&restored).is_some());
}

#[tokio::test]
async fn only_an_explicit_source_bound_reveal_can_load_a_concealed_thumbnail() {
    let (service, message) = fixture().await;
    let view = project(&service, message).await;
    let reference = view.spoiler_token.unwrap();
    assert!(view.thumbnail.is_none());
    assert!(service.load_image("demo", &reference).await.is_err());
    assert!(service.media.get(&reference).is_none());
    for (account, target, id) in [
        ("demo-work", 5_i64.into(), 100),
        ("demo", 6_i64.into(), 100),
        ("demo", 5_i64.into(), 101),
        (
            "demo",
            model::Conversation {
                chat: 5,
                topic: Some(9),
            },
            100,
        ),
    ] {
        assert!(
            service
                .reveal_media(account, target, id, &reference)
                .await
                .is_err()
        );
    }
    let api::Response::MediaRevealed {
        reference: ack,
        thumbnail,
        ..
    } = service
        .reveal_media("demo", 5_i64.into(), 100, &reference)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(ack, reference);
    let image = thumbnail.unwrap();
    service.load_image("demo", &image).await.unwrap();
    assert_eq!(
        service.media.get(&image).unwrap().as_slice(),
        include_bytes!("../../../../data/demo-sticker.png")
    );
    assert!(service.media.get(&reference).is_none());
}

#[tokio::test]
async fn replacement_and_expiry_reject_old_gestures_and_retire_prepared_bytes() {
    let (service, mut message) = fixture().await;
    let first = project(&service, message.clone())
        .await
        .spoiler_token
        .unwrap();
    let api::Response::MediaRevealed {
        thumbnail: Some(first_image),
        ..
    } = service
        .reveal_media("demo", 5_i64.into(), 100, &first)
        .await
        .unwrap()
    else {
        panic!()
    };
    service.load_image("demo", &first_image).await.unwrap();
    let session = service.authorized("demo").await.unwrap();
    let Backend::Demo(demo) = &session.backend else {
        panic!()
    };
    message.thumbnail = Some(model::AttachmentThumbnail::Photo(1000));
    message.media_spoiler = message.thumbnail;
    demo.lock()
        .await
        .history
        .get_mut(&5)
        .unwrap()
        .insert(100, message.clone());
    assert!(
        service
            .reveal_media("demo", 5_i64.into(), 100, &first)
            .await
            .is_err()
    );
    assert!(service.media.get(&first_image).is_none());
    let second = project(&service, message.clone())
        .await
        .spoiler_token
        .unwrap();
    let api::Response::MediaRevealed {
        thumbnail: Some(second_image),
        ..
    } = service
        .reveal_media("demo", 5_i64.into(), 100, &second)
        .await
        .unwrap()
    else {
        panic!()
    };
    service.load_image("demo", &second_image).await.unwrap();
    assert!(
        service
            .reveal_media("demo", 5_i64.into(), 100, &first)
            .await
            .is_err()
    );
    assert!(service.media.get(&second_image).is_some());
    message.ephemeral = true;
    demo.lock()
        .await
        .history
        .get_mut(&5)
        .unwrap()
        .insert(100, message.clone());
    assert!(
        service
            .reveal_media("demo", 5_i64.into(), 100, &second)
            .await
            .is_err()
    );
    assert!(service.media.get(&second_image).is_none());
    let timed = project(&service, message).await;
    assert!(timed.spoiler_token.is_none());
    assert!(timed.thumbnail.is_none());
    assert!(!timed.photo);
}

#[tokio::test]
async fn no_artwork_reveal_returns_no_image_and_delete_or_reconnect_revokes_the_old_gesture() {
    let (service, mut message) = fixture().await;
    message.thumbnail = None;
    let session = service.authorized("demo").await.unwrap();
    let Backend::Demo(demo) = &session.backend else {
        panic!()
    };
    demo.lock()
        .await
        .history
        .get_mut(&5)
        .unwrap()
        .insert(100, message.clone());
    let reference = project(&service, message.clone())
        .await
        .spoiler_token
        .unwrap();
    assert!(matches!(
        service
            .reveal_media("demo", 5_i64.into(), 100, &reference)
            .await
            .unwrap(),
        api::Response::MediaRevealed {
            thumbnail: None,
            ..
        }
    ));
    service.delete_message("demo", 5_i64, 100).await.unwrap();
    assert!(
        service
            .reveal_media("demo", 5_i64.into(), 100, &reference)
            .await
            .is_err()
    );
    let (service, message) = fixture().await;
    let reference = project(&service, message).await.spoiler_token.unwrap();
    service.demo_disconnect("demo").await.unwrap();
    service.connect("demo").await.unwrap();
    assert!(
        service
            .reveal_media("demo", 5_i64.into(), 100, &reference)
            .await
            .is_err()
    );
}
