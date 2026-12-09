use super::*;

impl Service {
    pub async fn demo_spoilers(&self, key: &str, replaced: bool) -> Result<api::Response> {
        ensure!(self.demo, "Сценарий доступен только в деморежиме");
        let session = self.authorized(key).await?;
        let Backend::Demo(demo) = &session.backend else {
            anyhow::bail!("Нет деморежима")
        };
        let mut photo = demo::history(1)
            .into_iter()
            .find(|m| m.photo_preview && !m.ephemeral)
            .context("Нет демофото")?;
        photo.id = 1;
        photo.text = if replaced {
            "Replacement concealed photo"
        } else {
            "Synthetic concealed photo"
        }
        .into();
        photo.thumbnail = Some(model::AttachmentThumbnail::Photo(if replaced {
            202
        } else {
            101
        }));
        photo.media_spoiler = photo.thumbnail;
        let media = demo::history(5);
        let mut video = media
            .iter()
            .find(|m| m.id == 2)
            .context("Нет демовидео")?
            .clone();
        video.id = 2;
        video.text = "Synthetic concealed video".into();
        video.attachment = Some("demo-h264.mp4".into());
        video.thumbnail = Some(model::AttachmentThumbnail::Document(9999));
        video.media_spoiler = video.thumbnail;
        video.media_dimensions = Some((320, 180));
        video.playback = Some(model::PlayableMedia::Video {
            width: 320,
            height: 180,
            duration: Some(4),
            size: include_bytes!("../../../data/demo-h264.mp4").len() as u64,
        });
        let mut audio = media
            .iter()
            .find(|m| m.id == 1)
            .context("Нет демоаудио")?
            .clone();
        audio.id = 3;
        audio.text = "Synthetic concealed music".into();
        audio.thumbnail = None;
        if replaced {
            audio.thumbnail = Some(model::AttachmentThumbnail::Document(303));
        }
        audio.media_spoiler = Some(model::AttachmentThumbnail::Document(303));
        audio.audio = Some(model::AudioInfo {
            title: Some("<b>Synthetic hidden track</b>".into()),
            performer: Some("Synthetic <script>artist</script>".into()),
            duration: Some(4),
            waveform: Vec::new(),
        });
        let mut voice = media
            .iter()
            .find(|m| m.id == 3)
            .context("Нет демоголосового")?
            .clone();
        voice.id = 4;
        voice.text = "Synthetic concealed voice".into();
        voice.thumbnail = None;
        voice.media_spoiler = Some(model::AttachmentThumbnail::Document(404));
        let mut timed = photo.clone();
        timed.id = 5;
        timed.text = "Synthetic timed attachment".into();
        timed.ephemeral = true;
        let mut plain = audio.clone();
        plain.id = 6;
        plain.text = "Synthetic unrevealed late artwork".into();
        plain.media_spoiler = Some(model::AttachmentThumbnail::Document(606));
        plain.thumbnail = replaced.then_some(model::AttachmentThumbnail::Document(606));
        let history = [photo, video, audio, voice, timed, plain]
            .into_iter()
            .map(|mut message| {
                message.styles.clear();
                message.links.clear();
                message.reply_to = None;
                message.reactions.clear();
                message.album = None;
                message.outgoing = false;
                message.can_delete = true;
                (message.id, message)
            })
            .collect();
        let mut demo = demo.lock().await;
        demo.history.insert(5, history);
        demo.attachments.retain(|_, (chat, _)| *chat != 5);
        demo.sent.retain(|(chat, _), _| *chat != 5);
        demo.deleted.retain(|(target, _)| target.chat != 5);
        demo.read_cursors.insert(5_i64.into(), 6);
        demo.unread_marks.insert(5, false);
        demo.reads.advance(5);
        Ok(api::Response::Done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn fixture_is_demo_only_and_replacement_retires_the_old_photo_identity() {
        assert!(
            Service::new(false)
                .demo_spoilers("unused", false)
                .await
                .is_err()
        );
        let service = Service::new(true);
        service.connect("demo").await.unwrap();
        service.demo_spoilers("demo", false).await.unwrap();
        let api::Response::HistoryWindow { messages, .. } = service
            .history_window("demo", 5_i64.into(), api::WindowQuery::Latest)
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(messages.len(), 6);
        for message in &messages[..4] {
            assert!(message.spoiler_token.is_some());
            assert!(message.thumbnail.is_none());
        }
        assert!(messages[4].ephemeral);
        assert!(messages[4].spoiler_token.is_none());
        assert!(!messages[4].photo);
        let old = messages[0].spoiler_token.clone().unwrap();
        service.demo_spoilers("demo", true).await.unwrap();
        assert!(
            service
                .reveal_media("demo", 5_i64.into(), 1, &old)
                .await
                .is_err()
        );
    }
}
