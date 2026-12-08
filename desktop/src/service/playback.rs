use super::*;
impl Service {
    pub async fn demo_media(&self, key: &str) -> Result<api::Response> {
        ensure!(self.demo, "Сценарий доступен только в деморежиме");
        let session = self.authorized(key).await?;
        let Backend::Demo(demo) = &session.backend else {
            anyhow::bail!("Нет деморежима")
        };
        let mut demo = demo.lock().await;
        let history = demo.history.get_mut(&5).context("Нет демомедиа")?;
        let fixtures = demo::history(5);
        let mut video = fixtures
            .iter()
            .find(|m| m.id == 2)
            .context("Нет демовидео")?
            .clone();
        video.id = 4;
        video.attachment = Some("demo-h264.mp4".into());
        video.playback = Some(model::PlayableMedia::Video {
            width: 320,
            height: 180,
            duration: Some(4),
            size: include_bytes!("../../../data/demo-h264.mp4").len() as u64,
        });
        let mut audio = fixtures
            .iter()
            .find(|m| m.id == 1)
            .context("Нет демоаудио")?
            .clone();
        audio.id = 5;
        audio.attachment = Some("demo-aac.m4a".into());
        audio.audio = Some(model::AudioInfo {
            title: Some("<b>Синтетический тон</b>".into()),
            performer: Some("Вымышленный <script>исполнитель</script>".into()),
            duration: Some(4),
            waveform: Vec::new(),
        });
        let mut rotated = video.clone();
        rotated.id = 6;
        rotated.thumbnail = Some(model::AttachmentThumbnail::Document(9999));
        rotated.attachment = Some("demo-rotated.mp4".into());
        history.insert(4, video);
        history.insert(5, audio);
        history.insert(6, rotated);
        Ok(api::Response::Done)
    }
    pub async fn prepare_playback(
        &self,
        key: &str,
        target: model::Conversation,
        id: i32,
        request: String,
        whole: bool,
    ) -> Result<api::Response> {
        ensure!(
            self.playback.is_running(),
            "Локальный медиасервер недоступен"
        );
        let session = self.check_target(key, target, false).await?;
        let owner = self.local_upload_owner(key, target)?;
        let preparation = self
            .playback
            .begin(owner, request.clone(), id, session.connection)?;
        let work = async {
            let message = self.message(key, target, id).await?;
            ensure!(
                !message.ephemeral,
                "Воспроизведение самоуничтожающегося медиа недоступно"
            );
            let kind = message
                .playback
                .context("Это вложение нельзя воспроизвести")?;
            let source = match &session.backend {
                Backend::Telegram(client) => {
                    client
                        .playback_preview(target.chat, id, preparation.progress.clone(), whole)
                        .await?
                }
                Backend::Demo(demo) => {
                    let uploaded = demo.lock().await.attachments.contains_key(&id);
                    ensure!(
                        !uploaded,
                        "Воспроизведение загруженных демофайлов пока недоступно"
                    );
                    match message.attachment.as_deref() {
                        Some("demo-h264.mp4") => {
                            demo::playback_bytes(
                                kind,
                                preparation.progress.clone(),
                                whole,
                                include_bytes!("../../../data/demo-h264.mp4"),
                            )
                            .await?
                        }
                        Some("demo-rotated.mp4") => {
                            demo::playback_bytes(
                                kind,
                                preparation.progress.clone(),
                                whole,
                                include_bytes!("../../../data/demo-rotated.mp4"),
                            )
                            .await?
                        }
                        Some("demo-aac.m4a") => {
                            demo::playback_bytes(
                                kind,
                                preparation.progress.clone(),
                                whole,
                                include_bytes!("../../../data/demo-aac.m4a"),
                            )
                            .await?
                        }
                        _ => {
                            demo::playback_preview(kind, preparation.progress.clone(), whole)
                                .await?
                        }
                    }
                }
            };
            let source = if let model::PlaybackSource::File(file) = source {
                if file.media == model::PlayableMedia::Voice {
                    model::PlaybackSource::File(tgrust::web_playback::opus_webm(file).await?)
                } else {
                    model::PlaybackSource::File(file)
                }
            } else {
                source
            };
            let source = preparation.finish(source, session.stop.subscribe()).await?;
            Ok(api::Response::Playback {
                account: key.into(),
                chat: target.into(),
                message: id,
                request,
                playback: source,
            })
        };
        tokio::select! { biased; _ = preparation.cancelled() => anyhow::bail!("Загрузка медиа отменена"), result = work => result }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::tests::http;
    async fn scene() -> (Service, crate::playback::Server) {
        let service = Service::new(true);
        let server = service
            .playback
            .serve(&tokio::runtime::Handle::current())
            .unwrap();
        service.connect("demo").await.unwrap();
        (service, server)
    }
    fn source(response: api::Response) -> api::Playback {
        let api::Response::Playback { playback, .. } = response else {
            panic!()
        };
        playback
    }
    #[tokio::test]
    async fn playback_validates_source_topic_and_timed_policy_and_demo_commands_do_not_touch_real_accounts()
     {
        let (service, _server) = scene().await;
        let real = Service::new(false);
        assert!(real.demo_media("unused").await.is_err());
        assert!(
            service
                .prepare_playback("demo", 14_i64.into(), 1, "bare".into(), false)
                .await
                .is_err()
        );
        assert!(
            service
                .prepare_playback("demo", 1_i64.into(), 9999, "missing".into(), false)
                .await
                .is_err()
        );
        let session = service.session("demo", false).await.unwrap();
        let Backend::Demo(demo) = &session.backend else {
            panic!()
        };
        {
            let mut demo = demo.lock().await;
            let mut message = demo.history[&5][&1].clone();
            message.id = 101;
            message.topic = Some(100);
            demo.history.get_mut(&14).unwrap().insert(101, message);
        }
        assert!(
            service
                .prepare_playback(
                    "demo",
                    model::Conversation {
                        chat: 14,
                        topic: Some(200)
                    },
                    101,
                    "wrong-topic".into(),
                    false
                )
                .await
                .is_err()
        );
        let valid = source(
            service
                .prepare_playback(
                    "demo",
                    model::Conversation {
                        chat: 14,
                        topic: Some(100),
                    },
                    101,
                    "valid".into(),
                    false,
                )
                .await
                .unwrap(),
        );
        assert!(valid.streaming);
        service.playback.clear_account("demo");
        demo.lock()
            .await
            .history
            .get_mut(&14)
            .unwrap()
            .get_mut(&101)
            .unwrap()
            .ephemeral = true;
        assert!(
            service
                .prepare_playback(
                    "demo",
                    model::Conversation {
                        chat: 14,
                        topic: Some(100)
                    },
                    101,
                    "timed".into(),
                    false
                )
                .await
                .is_err()
        );
    }
    #[tokio::test]
    async fn reconnect_revokes_old_streams_and_cleanup_remains_available_without_authorization() {
        let (service, _server) = scene().await;
        let ready = source(
            service
                .prepare_playback("demo", 5_i64.into(), 1, "audio".into(), false)
                .await
                .unwrap(),
        );
        assert_eq!(format!("{ready:?}"), "Playback([redacted])");
        assert_eq!(http(&ready.url, "", "HEAD").await.0, 200);
        service.demo_disconnect("demo").await.unwrap();
        assert_eq!(http(&ready.url, "", "GET").await.0, 410);
        service.connect("demo").await.unwrap();
        let fresh = source(
            service
                .prepare_playback("demo", 5_i64.into(), 1, "new-audio".into(), false)
                .await
                .unwrap(),
        );
        assert_ne!(fresh.token, ready.token);
        service.demo_expire("demo").await.unwrap();
        let permits: Vec<_> = (0..16)
            .map(|_| service.admit(&api::Request::Startup).unwrap())
            .collect();
        let cleanup = api::Request::ReleasePlayback {
            account: "demo".into(),
            chat: model::Conversation::from(5_i64).into(),
            token: fresh.token.clone(),
        };
        let _reserved = service.admit(&cleanup).unwrap();
        assert_eq!(cleanup.connection_account(), None);
        let owner = service.local_upload_owner("demo", 5_i64).unwrap();
        service.playback.release(&owner, &fresh.token);
        assert_eq!(http(&fresh.url, "", "HEAD").await.0, 410);
        drop(permits);
    }
    #[tokio::test]
    async fn whole_video_retains_a_native_file_and_confirmed_deletion_revokes_the_source() {
        let (service, _server) = scene().await;
        let video = source(
            service
                .prepare_playback("demo", 5_i64.into(), 2, "video-file".into(), true)
                .await
                .unwrap(),
        );
        assert!(!video.streaming);
        assert_eq!(
            http(&video.url, "Range: bytes=0-3\r\n", "GET").await.2,
            [0x1a, 0x45, 0xdf, 0xa3]
        );
        service.delete_message("demo", 5_i64, 2).await.unwrap();
        assert_eq!(http(&video.url, "", "HEAD").await.0, 410);
        let voice = source(
            service
                .prepare_playback("demo", 5_i64.into(), 3, "voice".into(), false)
                .await
                .unwrap(),
        );
        assert!(!voice.streaming);
        assert_eq!(voice.mime, "audio/webm");
        let directory = tempfile::tempdir().unwrap();
        let original_voice = directory.path().join("chosen-original.ogg");
        service
            .save("demo", 5, 3, original_voice.clone())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(original_voice).unwrap(),
            include_bytes!("../../../data/demo-voice.ogg")
        );
        service.demo_media("demo").await.unwrap();
        for (id, bytes) in [
            (4, include_bytes!("../../../data/demo-h264.mp4").as_slice()),
            (5, include_bytes!("../../../data/demo-aac.m4a").as_slice()),
            (
                6,
                include_bytes!("../../../data/demo-rotated.mp4").as_slice(),
            ),
        ] {
            let chosen = directory.path().join(format!("chosen-{id}.bin"));
            service.save("demo", 5, id, chosen.clone()).await.unwrap();
            assert_eq!(std::fs::read(&chosen).unwrap(), bytes);
            assert!(service.save("demo", 5, id, chosen).await.is_err());
        }
    }
}
