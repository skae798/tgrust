use anyhow::{Context, Result, ensure};
use grammers_client::media::Downloadable;

use super::{Media, Telegram, enums, types};
use crate::model::{AttachmentThumbnail, PollMedia, PollMediaRequest, PollMediaSlot};

pub(super) fn project(raw: &enums::MessageMedia) -> PollMedia {
    let timed = match raw {
        enums::MessageMedia::Photo(photo) => photo.ttl_seconds.is_some(),
        enums::MessageMedia::Document(document) => document.ttl_seconds.is_some(),
        _ => false,
    };
    let source = matches!(
        raw,
        enums::MessageMedia::Photo(_) | enums::MessageMedia::Document(_)
    )
    .then(|| super::save_attachment_from_raw(raw, 0))
    .flatten();
    let Some((media, mut name)) = source else {
        return PollMedia {
            identity: None,
            name: "Вложение недоступно".into(),
            photo: false,
            playback: None,
            dimensions: None,
            thumbnail: None,
            spoiler: false,
            timed,
        };
    };
    let identity = super::attachment_id(&media);
    if let Some(AttachmentThumbnail::Photo(id)) = identity {
        name = format!("photo-{id}.jpg");
    }
    PollMedia {
        identity,
        name,
        photo: matches!(media, Media::Photo(_)),
        playback: if matches!(media, Media::Document(_)) {
            super::playable_media(&media)
        } else {
            None
        },
        dimensions: (!timed).then(|| super::media_dimensions(&media)).flatten(),
        thumbnail: (!timed).then(|| super::thumbnail(&media)).flatten(),
        spoiler: super::attachment_spoiler(&media).is_some(),
        timed,
    }
}

fn raw_for<'a>(
    poll: &'a types::MessageMediaPoll,
    request: &PollMediaRequest,
) -> Result<&'a enums::MessageMedia> {
    let enums::Poll::Poll(definition) = &poll.poll;
    ensure!(definition.id == request.poll, "Опрос в сообщении изменился");
    match &request.slot {
        PollMediaSlot::Choice(option) => definition
            .answers
            .iter()
            .find_map(|answer| {
                let enums::PollAnswer::Answer(answer) = answer else {
                    return None;
                };
                (&answer.option == option)
                    .then_some(answer.media.as_ref())
                    .flatten()
            })
            .context("Вложение варианта больше недоступно"),
        PollMediaSlot::Solution => {
            ensure!(
                super::poll_definition(definition).results_visible(),
                "Пояснение опроса пока недоступно"
            );
            super::raw_results(&poll.results)
                .solution_media
                .as_ref()
                .context("Вложение пояснения больше недоступно")
        }
    }
}

pub(super) fn select(
    raw: &enums::Message,
    request: &PollMediaRequest,
    preview: bool,
) -> Result<Media> {
    let enums::Message::Message(message) = raw else {
        anyhow::bail!("Сообщение больше недоступно")
    };
    let peer = super::raw_peer_id(&message.peer_id);
    let topic = super::forum_topics::message_topic(raw);
    let topic_matches = request.target.topic.is_none_or(|expected| {
        peer.is_some_and(|peer| peer.kind() == super::PeerKind::Channel)
            && topic.unwrap_or(crate::model::GENERAL_TOPIC) == expected
    });
    ensure!(
        message.id == request.message
            && super::raw_peer_id(&message.peer_id).and_then(super::PeerId::bot_api_dialog_id)
                == Some(request.target.chat)
            && topic_matches,
        "Источник вложения изменился"
    );
    let Some(enums::MessageMedia::Poll(poll)) = &message.media else {
        anyhow::bail!("Это сообщение больше не содержит опрос")
    };
    let raw = raw_for(poll, request)?;
    let metadata = project(raw);
    ensure!(
        metadata.identity == Some(request.file),
        "Вложение опроса изменилось"
    );
    ensure!(
        !preview || (message.ttl_period.is_none() && !metadata.timed),
        "Предпросмотр таймерного вложения недоступен"
    );
    super::save_attachment_from_raw(raw, request.message)
        .map(|(media, _)| media)
        .context("Вложение больше недоступно")
}

impl Telegram {
    async fn poll_attachment(
        &self,
        peer: super::PeerRef,
        request: &PollMediaRequest,
        preview: bool,
    ) -> Result<Media> {
        let message = self
            .message_by_id(peer, request.message)
            .await?
            .context("Сообщение больше недоступно")?;
        select(&message.raw, request, preview)
    }

    pub async fn poll_media_thumbnail(&self, request: &PollMediaRequest) -> Result<Vec<u8>> {
        let _permit = self.image_downloads.acquire().await?;
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            let media = self
                .poll_attachment(self.peer(request.target.chat).await?, request, true)
                .await?;
            // Called after explicit reveal for spoilers; ordinary rendering never
            // requests a hidden thumbnail. TTL restrictions remain in select().
            let (sizes, dc) = match media {
                Media::Photo(photo) => (photo.thumbs(), photo.dc_id()),
                Media::Document(document) => (document.thumbs(), document.dc_id()),
                _ => anyhow::bail!("Миниатюра недоступна"),
            };
            let thumbnail = super::pick_thumbnail(sizes).context("Миниатюра недоступна")?;
            self.load_image(&super::PhotoPreview { thumbnail, dc })
                .await
        })
        .await
        .context("Миниатюра не загружена вовремя")?
    }

    pub async fn save_poll_media(
        &self,
        request: &PollMediaRequest,
        destination: std::path::PathBuf,
        progress: tokio::sync::watch::Sender<crate::model::DownloadProgress>,
    ) -> Result<()> {
        let mut output = super::PendingSave::new(destination)?;
        let peer = self.peer(request.target.chat).await?;
        let mut media = self.poll_attachment(peer, request, false).await?;
        let expected = media.size();
        output.track(progress, expected);
        let mut retried = false;
        let mut download = self.client.iter_download(&media);
        loop {
            match download.next().await {
                Ok(Some(chunk)) => output.write(&chunk).await?,
                Ok(None) => return output.finish(expected).await,
                Err(error) if !retried && super::expired_file_reference(&error) => {
                    media = self.poll_attachment(peer, request, false).await?;
                    ensure!(media.size() == expected, "Размер вложения опроса изменился");
                    output.restart().await?;
                    download = self.client.iter_download(&media);
                    retried = true;
                }
                Err(error) => return Err(super::save_download_error(error)),
            }
        }
    }

    pub async fn poll_playback_preview(
        self: &std::sync::Arc<Self>,
        request: PollMediaRequest,
        progress: tokio::sync::watch::Sender<crate::model::PlaybackProgress>,
        whole: bool,
    ) -> Result<crate::model::PlaybackSource> {
        use crate::model::{PlayableMedia, PlaybackProgress, PlaybackSource};
        let peer = self.peer(request.target.chat).await?;
        let mut media = self.poll_attachment(peer, &request, true).await?;
        let kind = super::playable_media(&media).context("Вложение нельзя воспроизвести")?;
        ensure!(
            matches!(media, Media::Document(_)),
            "Это не обычное медиа опроса"
        );
        let expected = media.size().context("Неизвестен размер медиа")? as u64;
        if !whole && kind != PlayableMedia::Voice {
            let telegram = self.clone();
            let cached = std::sync::Arc::new(tokio::sync::Mutex::new(
                super::playback_chunk::Cached::new(media),
            ));
            let source = crate::media_stream::StreamSource::new(
                expected,
                kind,
                move |index, block_size| {
                    let telegram = telegram.clone();
                    let request = request.clone();
                    let cached = cached.clone();
                    Box::pin(async move {
                        super::playback_chunk::fetch(
                            &cached,
                            |media| {
                                let client = telegram.client.clone();
                                async move {
                                    client
                                        .iter_download(&media)
                                        .chunk_size(block_size)
                                        .skip_chunks(index)
                                        .next()
                                        .await
                                }
                            },
                            || telegram.poll_attachment(peer, &request, true),
                            |fresh, old| {
                                super::attachment_id(fresh) == super::attachment_id(old)
                                    && fresh.size() == old.size()
                                    && super::playable_media(fresh) == super::playable_media(old)
                            },
                        )
                        .await
                    })
                },
            )?;
            return Ok(PlaybackSource::Stream(kind, source));
        }
        let mut output = super::PlaybackDownload::new(expected)?;
        let mut received = 0;
        let mut retried = false;
        progress.send_replace(PlaybackProgress {
            received,
            total: expected,
        });
        let mut download = self.client.iter_download(&media);
        loop {
            match download.next().await {
                Ok(Some(chunk)) => {
                    received += chunk.len() as u64;
                    ensure!(received <= expected, "Медиа превышает заявленный размер");
                    output.write(&chunk).await?;
                    progress.send_replace(PlaybackProgress {
                        received,
                        total: expected,
                    });
                }
                Ok(None) => return Ok(PlaybackSource::File(output.finish(kind).await?)),
                Err(error) if !retried && super::expired_file_reference(&error) => {
                    media = self.poll_attachment(peer, &request, true).await?;
                    ensure!(
                        media.size().map(|size| size as u64) == Some(expected)
                            && super::playable_media(&media) == Some(kind),
                        "Медиа опроса изменилось"
                    );
                    output.restart().await?;
                    received = 0;
                    progress.send_replace(PlaybackProgress {
                        received,
                        total: expected,
                    });
                    download = self.client.iter_download(&media);
                    retried = true;
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
}

#[cfg(test)]
mod tests;
