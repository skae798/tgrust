use grammers_client::tl::{Deserializable, Serializable};

use super::*;
use crate::model::{PollDraft, PollUpdate};

fn photo(id: i64) -> enums::MessageMedia {
    types::MessageMediaPhoto {
        spoiler: false,
        live_photo: false,
        ttl_seconds: None,
        video: None,
        photo: Some(
            types::Photo {
                has_stickers: false,
                id,
                access_hash: 2,
                file_reference: vec![3],
                date: 1,
                sizes: vec![
                    types::PhotoSize {
                        r#type: "m".into(),
                        w: 96,
                        h: 64,
                        size: 40,
                    }
                    .into(),
                ],
                video_sizes: None,
                dc_id: 2,
            }
            .into(),
        ),
    }
    .into()
}

fn video(id: i64) -> enums::MessageMedia {
    types::MessageMediaDocument {
        nopremium: false,
        spoiler: false,
        video: true,
        round: false,
        voice: false,
        document: Some(
            types::Document {
                id,
                access_hash: 2,
                file_reference: vec![3],
                date: 1,
                mime_type: "video/mp4".into(),
                size: 40,
                thumbs: None,
                video_thumbs: None,
                dc_id: 2,
                attributes: vec![
                    types::DocumentAttributeFilename {
                        file_name: "fictitious.mp4".into(),
                    }
                    .into(),
                ],
            }
            .into(),
        ),
        alt_documents: None,
        video_cover: None,
        video_timestamp: None,
        ttl_seconds: None,
    }
    .into()
}

fn poll() -> types::MessageMediaPoll {
    let mut raw = super::super::poll_media(
        PollDraft {
            question: "Вымышленный вопрос".into(),
            choices: vec!["Первый".into(), "Второй".into()],
            ..PollDraft::default()
        },
        72,
        None,
        None,
        None,
        None,
        Vec::new(),
    )
    .poll;
    let enums::Poll::Poll(definition) = &mut raw;
    definition.shuffle_answers = true;
    definition.answers = [([0, 128], photo(111)), ([128, 0], video(333))]
        .into_iter()
        .map(|(option, media)| {
            types::PollAnswer {
                text: types::TextWithEntities {
                    text: "".into(),
                    entities: Vec::new(),
                }
                .into(),
                option: option.to_vec(),
                media: Some(media),
                added_by: None,
                date: None,
            }
            .into()
        })
        .collect();
    types::MessageMediaPoll {
        poll: raw,
        attached_media: Some(photo(444)),
        results: types::PollResults {
            min: false,
            has_unread_votes: false,
            can_view_stats: false,
            results: None,
            total_voters: Some(0),
            recent_voters: None,
            solution: Some("Вымышленное пояснение".into()),
            solution_entities: Some(Vec::new()),
            solution_media: Some(photo(222)),
        }
        .into(),
    }
}

fn message(poll: types::MessageMediaPoll) -> enums::Message {
    let mut bytes = Vec::new();
    let mut write = |chunk: &[u8]| bytes.extend_from_slice(chunk);
    0u32.serialize(&mut write);
    0u32.serialize(&mut write);
    20i32.serialize(&mut write);
    enums::Peer::from(types::PeerUser { user_id: 7 }).serialize(&mut write);
    1_800_000_000i32.serialize(&mut write);
    "".to_owned().serialize(&mut write);
    let mut message = types::Message::from_bytes(&bytes).unwrap();
    message.media = Some(poll.into());
    message.into()
}

fn request() -> PollMediaRequest {
    PollMediaRequest {
        target: 7.into(),
        message: 20,
        poll: 72,
        slot: PollMediaSlot::Choice(vec![0, 128]),
        file: AttachmentThumbnail::Photo(111),
    }
}

#[test]
fn answer_and_solution_media_survive_projection_and_answer_shuffling() {
    let Some(Media::Poll(raw)) = Media::from_raw(poll().into()) else {
        panic!("Expected poll")
    };
    let model = super::super::poll_view(&raw);
    let photo = model.media_for_slot(&request().slot).unwrap();
    assert_eq!(photo.identity, Some(AttachmentThumbnail::Photo(111)));
    assert_eq!(photo.dimensions, Some((96, 64)));
    assert!(photo.photo && !photo.timed && !photo.spoiler);
    assert_eq!(
        model
            .media_for_slot(&PollMediaSlot::Solution)
            .unwrap()
            .identity,
        Some(AttachmentThumbnail::Photo(222))
    );
    let video = model
        .media_for_slot(&PollMediaSlot::Choice(vec![128, 0]))
        .unwrap();
    assert_eq!(video.identity, Some(AttachmentThumbnail::Document(333)));
    assert!(matches!(
        video.playback,
        Some(crate::model::PlayableMedia::Video { .. })
    ));
    let shuffled = (1..100)
        .map(|viewer| model.for_viewer(Some(viewer)))
        .find(|view| view.choices[0].option != model.choices[0].option)
        .expect("Fixture must exercise reordered choices");
    assert_eq!(shuffled.media_for_slot(&request().slot), Some(photo));
    assert_eq!(
        shuffled.media_for_slot(&PollMediaSlot::Choice(vec![128, 0])),
        Some(video)
    );
}

#[test]
fn source_selection_uses_binary_option_and_exact_poll_file_and_conversation() {
    let request = request();
    let mut poll = poll();
    let enums::Poll::Poll(definition) = &mut poll.poll;
    definition.answers.swap(0, 1);
    let raw = message(poll.clone());
    let raw = enums::Message::from_bytes(&raw.to_bytes()).unwrap();
    assert_eq!(
        super::super::attachment_id(&select(&raw, &request, true).unwrap()),
        Some(request.file)
    );
    for field in 0..6 {
        let mut changed = request.clone();
        match field {
            0 => changed.target.chat = 8,
            1 => changed.target.topic = Some(2),
            2 => changed.message = 21,
            3 => changed.poll = 73,
            4 => changed.slot = PollMediaSlot::Choice(vec![128]),
            _ => changed.file = AttachmentThumbnail::Document(111),
        }
        assert!(select(&raw, &changed, false).is_err());
    }
    let enums::Poll::Poll(definition) = &mut poll.poll;
    let enums::PollAnswer::Answer(answer) = &mut definition.answers[1] else {
        unreachable!()
    };
    answer.media = Some(photo(112));
    poll.attached_media = Some(photo(111));
    assert!(
        select(&message(poll.clone()), &request, false).is_err(),
        "A question image must not substitute a replaced answer"
    );
    let enums::Poll::Poll(definition) = &mut poll.poll;
    definition.answers.remove(1);
    assert!(select(&message(poll), &request, false).is_err());
}

#[test]
fn hidden_solution_and_removed_media_do_not_fall_back_to_another_slot() {
    let mut poll = poll();
    let request = PollMediaRequest {
        slot: PollMediaSlot::Solution,
        file: AttachmentThumbnail::Photo(222),
        ..request()
    };
    assert!(select(&message(poll.clone()), &request, true).is_ok());
    let enums::Poll::Poll(definition) = &mut poll.poll;
    definition.hide_results_until_close = true;
    assert!(select(&message(poll.clone()), &request, false).is_err());
    let enums::Poll::Poll(definition) = &mut poll.poll;
    definition.closed = true;
    assert!(select(&message(poll.clone()), &request, true).is_ok());
    let enums::PollResults::Results(results) = &mut poll.results;
    results.solution_media = None;
    poll.attached_media = Some(photo(222));
    assert!(select(&message(poll), &request, false).is_err());
}

#[test]
fn timed_and_spoiler_media_keep_automatic_preview_and_manual_save_separate() {
    let mut timed = photo(111);
    let enums::MessageMedia::Photo(photo) = &mut timed else {
        unreachable!()
    };
    photo.ttl_seconds = Some(10);
    let projected = project(&timed);
    assert!(projected.timed && projected.thumbnail.is_none() && projected.dimensions.is_none());
    let mut poll = poll();
    let enums::Poll::Poll(definition) = &mut poll.poll;
    let enums::PollAnswer::Answer(answer) = &mut definition.answers[0] else {
        unreachable!()
    };
    answer.media = Some(timed.clone());
    let mut source = message(poll);
    assert!(select(&source, &request(), true).is_err());
    assert!(select(&source, &request(), false).is_ok());
    let enums::Message::Message(raw) = &mut source else {
        unreachable!()
    };
    raw.noforwards = true;
    raw.ttl_period = Some(10);
    assert!(select(&source, &request(), false).is_ok());
    assert!(select(&source, &request(), true).is_err());
    let enums::MessageMedia::Photo(photo) = &mut timed else {
        unreachable!()
    };
    photo.photo = None;
    assert!(project(&timed).identity.is_none());
    let mut hidden = self::photo(111);
    let enums::MessageMedia::Photo(photo) = &mut hidden else {
        unreachable!()
    };
    photo.spoiler = true;
    let hidden = project(&hidden);
    assert!(hidden.spoiler && hidden.thumbnail.is_none() && !hidden.timed);
    assert!(project(&enums::MessageMedia::Empty).identity.is_none());
}

#[test]
fn media_updates_preserve_partial_data_and_accept_a_new_solution_snapshot() {
    let Some(Media::Poll(raw)) = Media::from_raw(poll().into()) else {
        unreachable!()
    };
    let mut poll = super::super::poll_view(&raw);
    let mut update = PollUpdate {
        id: poll.id,
        target: Some((7, 20)),
        definition: None,
        results: None,
        total: Some(1),
        solution: None,
        solution_media: None,
        partial: true,
    };
    update.apply(7, 20, &mut poll);
    assert_eq!(
        poll.solution_media.as_ref().unwrap().identity,
        Some(AttachmentThumbnail::Photo(222))
    );
    update.solution_media = Some(std::sync::Arc::new(project(&photo(223))));
    assert!(update.apply(7, 20, &mut poll));
    let mut replacement = poll.clone();
    replacement.solution_media = Some(std::sync::Arc::new(project(&photo(224))));
    update.solution_media = None;
    update.definition = Some(replacement);
    assert!(update.apply(7, 20, &mut poll));
    assert_eq!(
        poll.solution_media.as_ref().unwrap().identity,
        Some(AttachmentThumbnail::Photo(224))
    );
    let before = poll.clone();
    update.solution_media = Some(std::sync::Arc::new(project(&photo(225))));
    assert!(!update.apply(8, 20, &mut poll));
    assert_eq!(poll, before);
}

#[test]
fn general_and_explicit_forum_topics_use_the_same_media_source_as_history() {
    let mut source = message(poll());
    let enums::Message::Message(raw) = &mut source else {
        unreachable!()
    };
    raw.peer_id = types::PeerChannel { channel_id: 100 }.into();
    let mut request = request();
    request.target.chat = super::super::PeerId::channel(100)
        .unwrap()
        .bot_api_dialog_id()
        .unwrap();
    request.target.topic = Some(crate::model::GENERAL_TOPIC);
    assert!(
        select(&source, &request, true).is_ok(),
        "General-topic history normalizes an absent header to topic 1"
    );
    let enums::Message::Message(raw) = &mut source else {
        unreachable!()
    };
    raw.reply_to = Some(
        types::MessageReplyHeader {
            reply_to_scheduled: false,
            forum_topic: true,
            quote: false,
            reply_to_ephemeral: false,
            reply_to_msg_id: Some(55),
            reply_to_peer_id: None,
            reply_from: None,
            reply_media: None,
            reply_to_top_id: Some(5),
            quote_text: None,
            quote_entities: None,
            quote_offset: None,
            todo_item_id: None,
            poll_option: None,
            quote_rich: None,
        }
        .into(),
    );
    assert!(select(&source, &request, true).is_err());
    request.target.topic = Some(5);
    assert!(select(&source, &request, true).is_ok());
    request.target.topic = Some(6);
    assert!(select(&source, &request, true).is_err());
    request.target.topic = None;
    assert!(
        select(&source, &request, true).is_ok(),
        "Regular history can retain headers after forum mode is disabled"
    );
}
