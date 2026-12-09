use super::*;
use tgrust::model::AttachmentThumbnail;

fn owner() -> Owner {
    Owner {
        account: "fictional".into(),
        connection: 1,
        target: 5_i64.into(),
        message: Some(9),
        role: Role::Concealed,
    }
}
fn source(id: i64) -> ChatImage {
    ChatImage::attachment(5, 9, AttachmentThumbnail::Photo(id))
}
fn png() -> Vec<u8> {
    include_bytes!("../../../data/demo-sticker.png").to_vec()
}

#[test]
fn a_concealed_reference_is_never_a_byte_capability_and_reveal_is_scoped_and_idempotent() {
    let media = MediaStore::default();
    let owner = owner();
    let (_stop, receiver) = watch::channel(false);
    let reference = media
        .project_spoiler(
            owner.clone(),
            Some(source(1)),
            Some(source(1)),
            receiver.clone(),
            media.next_epoch(),
        )
        .unwrap()
        .unwrap();
    let public = media
        .reference(
            Owner {
                role: Role::Thumbnail,
                ..owner.clone()
            },
            source(1),
            receiver,
        )
        .unwrap();
    media.finish("fictional", 1, &public, png()).unwrap();
    assert!(media.copy_cached("fictional", 1, &reference).is_err());
    assert!(media.finish("fictional", 1, &reference, png()).is_err());
    assert!(media.get(&reference).is_none());
    for changed in [
        Owner {
            account: "other".into(),
            ..owner.clone()
        },
        Owner {
            connection: 2,
            ..owner.clone()
        },
        Owner {
            target: 6_i64.into(),
            ..owner.clone()
        },
        Owner {
            target: Conversation {
                chat: 5,
                topic: Some(8),
            },
            ..owner.clone()
        },
        Owner {
            message: Some(8),
            ..owner.clone()
        },
        Owner {
            role: Role::Thumbnail,
            ..owner.clone()
        },
    ] {
        assert!(
            media
                .reveal(&changed, &reference, source(1), Some(source(1)))
                .is_err()
        );
    }
    assert!(
        media
            .reveal(&owner, &reference, source(2), Some(source(2)))
            .is_err()
    );
    let revealed = media
        .reveal(&owner, &reference, source(1), Some(source(1)))
        .unwrap()
        .unwrap();
    media.finish("fictional", 1, &revealed, png()).unwrap();
    assert_eq!(
        media
            .reveal(&owner, &reference, source(1), Some(source(1)))
            .unwrap()
            .as_deref(),
        Some(revealed.as_str())
    );
    assert!(media.get(&revealed).is_some());
    assert!(media.get(&reference).is_none());
}

#[test]
fn old_projection_reveal_and_revoke_cannot_replace_or_remove_a_newer_spoiler() {
    let media = MediaStore::default();
    let owner = owner();
    let (stop, receiver) = watch::channel(false);
    let old = media.next_epoch();
    let first = media
        .project_spoiler(
            owner.clone(),
            Some(source(1)),
            Some(source(1)),
            receiver.clone(),
            old,
        )
        .unwrap()
        .unwrap();
    let first_image = media
        .reveal(&owner, &first, source(1), Some(source(1)))
        .unwrap()
        .unwrap();
    let new = media.next_epoch();
    let second = media
        .project_spoiler(
            owner.clone(),
            Some(source(2)),
            Some(source(2)),
            receiver.clone(),
            new,
        )
        .unwrap()
        .unwrap();
    assert!(media.finish("fictional", 1, &first_image, png()).is_err());
    assert!(media.get(&first_image).is_none());
    assert!(
        media
            .reveal(&owner, &first, source(1), Some(source(1)))
            .is_err()
    );
    let second_image = media
        .reveal(&owner, &second, source(2), Some(source(2)))
        .unwrap()
        .unwrap();
    media.finish("fictional", 1, &second_image, png()).unwrap();
    assert!(
        media
            .project_spoiler(
                owner.clone(),
                Some(source(1)),
                Some(source(1)),
                receiver.clone(),
                old
            )
            .is_err()
    );
    media.revoke_spoiler(&owner, &first);
    assert!(media.get(&second_image).is_some());
    // An unchanged later model projection preserves the user's reveal and token.
    assert_eq!(
        media
            .project_spoiler(
                owner.clone(),
                Some(source(2)),
                Some(source(2)),
                receiver,
                new + 1
            )
            .unwrap()
            .as_deref(),
        Some(second.as_str())
    );
    assert!(media.get(&second_image).is_some());
    stop.send(true).unwrap();
    assert!(media.get(&second_image).is_none());
    assert!(
        media
            .reveal(&owner, &second, source(2), Some(source(2)))
            .is_err()
    );
}

#[test]
fn absent_thumbnails_need_no_bytes_and_hiding_or_deleting_retires_both_references() {
    let media = MediaStore::default();
    let owner = owner();
    let (_stop, receiver) = watch::channel(false);
    let reference = media
        .project_spoiler(
            owner.clone(),
            Some(source(1)),
            None,
            receiver.clone(),
            media.next_epoch(),
        )
        .unwrap()
        .unwrap();
    assert!(
        media
            .reveal(&owner, &reference, source(1), None)
            .unwrap()
            .is_none()
    );
    assert!(media.get(&reference).is_none());
    media
        .project_spoiler(
            owner.clone(),
            None,
            None,
            receiver.clone(),
            media.next_epoch(),
        )
        .unwrap();
    assert!(media.reveal(&owner, &reference, source(1), None).is_err());
    let epoch = media.next_epoch();
    let reference = media
        .project_spoiler(
            owner.clone(),
            Some(source(1)),
            Some(source(1)),
            receiver.clone(),
            epoch,
        )
        .unwrap()
        .unwrap();
    let image = media
        .reveal(&owner, &reference, source(1), Some(source(1)))
        .unwrap()
        .unwrap();
    media.finish("fictional", 1, &image, png()).unwrap();
    media.clear_target("fictional", 5_i64.into(), Some(9));
    assert!(media.get(&image).is_none());
    assert!(
        media
            .reveal(&owner, &reference, source(1), Some(source(1)))
            .is_err()
    );
    assert!(
        media
            .project_spoiler(owner, Some(source(1)), Some(source(1)), receiver, epoch)
            .is_err()
    );
}
