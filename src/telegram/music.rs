use super::*;
use crate::model::MusicTrack;
use grammers_client::tl::functions::{account, users};

#[derive(Clone)]
pub(super) enum Origin {
    Journal(crate::model::LogFile),
    Message(PeerRef, i32),
    Profile(MusicTrack),
}

impl Origin {
    pub(super) async fn resolve(&self, tg: &Telegram) -> Result<Media> {
        match self {
            Self::Journal(file) => tg.log_media(file).await,
            Self::Message(peer, id) => tg.attachment_media(*peer, *id).await,
            Self::Profile(track) => {
                let response = tg
                    .client
                    .invoke(&users::GetSavedMusicById {
                        id: enums::InputUser::UserSelf,
                        documents: vec![input(track)],
                    })
                    .await?;
                let enums::users::SavedMusic::Music(page) = response else {
                    bail!("Не удалось обновить трек")
                };
                page.documents
                    .into_iter()
                    .map(document_media)
                    .find(|d| d.id() == track.id)
                    .map(Media::Document)
                    .filter(|m| playable_media(m) == Some(PlayableMedia::Audio))
                    .context("Трек больше недоступен в профиле")
            }
        }
    }
}

fn input(track: &MusicTrack) -> enums::InputDocument {
    types::InputDocument {
        id: track.id,
        access_hash: track.access_hash,
        file_reference: track.file_reference.clone(),
    }
    .into()
}

fn track(media: Media) -> Option<MusicTrack> {
    if playable_media(&media) != Some(PlayableMedia::Audio) {
        return None;
    }
    let info = audio_info(&media)?;
    let Media::Document(doc) = media else {
        return None;
    };
    let enums::Document::Document(raw) = doc.raw.document.as_ref()? else {
        return None;
    };
    Some(MusicTrack {
        id: raw.id,
        title: info
            .title
            .unwrap_or_else(|| doc.name().unwrap_or("Аудио").into()),
        artist: info.performer.unwrap_or_default(),
        duration: info.duration.unwrap_or_default(),
        access_hash: raw.access_hash,
        file_reference: raw.file_reference.clone(),
    })
}

// saveMusic prepends a new song. after_id is for moving a song that
// already belongs to the profile. A batch must not depend on a previous
// document being visible on the server yet.
async fn send_album<F: std::future::Future<Output = Result<bool, InvocationError>>>(
    tracks: &[MusicTrack],
    mut send: impl FnMut(account::SaveMusic) -> F,
) -> Option<String> {
    let mut reason = None;
    for song in tracks.iter().rev() {
        let request = account::SaveMusic {
            unsave: false,
            id: input(song),
            after_id: None,
        };
        match send(request).await {
            Ok(true) => {}
            Ok(false) => {
                reason = Some("Telegram не подтвердил добавление записи".into());
            }
            Err(e)
                if e.is("DOCUMENT_INVALID")
                    || e.is("FILE_REFERENCE_*")
                    || e.is("FILE_ID_INVALID") =>
            {
                reason = Some(format!("Недоступная запись · {e}"));
            }
            Err(e) => {
                // Respect account-wide limits and never replay an ambiguous write.
                return Some(e.to_string());
            }
        }
    }
    reason
}

fn missing_tracks<'a>(tracks: &'a [MusicTrack], profile: &[MusicTrack]) -> Vec<&'a MusicTrack> {
    tracks
        .iter()
        .filter(|t| !profile.iter().any(|s| s.id == t.id))
        .collect()
}

impl Telegram {
    pub async fn save_music_album(
        &self,
        tracks: &[MusicTrack],
    ) -> Result<(Vec<MusicTrack>, Option<String>)> {
        ensure!(
            (1..=MAX_ALBUM_ITEMS).contains(&tracks.len()),
            "Некорректный альбом"
        );
        let issue = send_album(tracks, |request| async move {
            self.client.invoke(&request).await
        })
        .await;
        let mut profile = self
            .profile_music()
            .await
            .context("Не удалось сверить плейлист после добавления. Обновите музыку профиля")?;
        if issue.is_none() && !missing_tracks(tracks, &profile).is_empty() {
            // Allow propagation between Telegram servers. Only retry the read.
            tokio::time::sleep(Duration::from_secs(1)).await;
            profile = self
                .profile_music()
                .await
                .context("Не удалось повторно проверить плейлист")?;
        }
        let missing = missing_tracks(tracks, &profile);
        let warning = (!missing.is_empty()).then(|| {
            let titles = missing
                .iter()
                .map(|t| t.display_name())
                .collect::<Vec<_>>()
                .join("\n");
            format!(
                "В профиле {} из {}. Отсутствуют записи\n{}\n\n{}",
                tracks.len() - missing.len(),
                tracks.len(),
                titles,
                issue.unwrap_or_else(|| "Telegram не вернул их при проверке плейлиста.".into())
            )
        });
        Ok((profile, warning))
    }

    pub async fn profile_music(&self) -> Result<Vec<MusicTrack>> {
        let mut tracks = Vec::new();
        let mut seen = HashSet::new();
        let mut offset = 0;
        loop {
            let response = self
                .client
                .invoke(&users::GetSavedMusic {
                    id: enums::InputUser::UserSelf,
                    offset,
                    limit: 100,
                    hash: 0,
                })
                .await?;
            let enums::users::SavedMusic::Music(page) = response else {
                bail!("Не удалось обновить музыку профиля")
            };
            let len = i32::try_from(page.documents.len())?;
            offset = offset.checked_add(len).context("Слишком много треков")?;
            tracks.extend(
                page.documents
                    .into_iter()
                    .map(document_media)
                    .filter_map(|d| track(Media::Document(d)))
                    .filter(|t| seen.insert(t.id)),
            );
            if len == 0 || offset >= page.count {
                break;
            }
        }
        Ok(tracks)
    }

    pub async fn message_tracks(
        &self,
        chat: i64,
        ids: &[i32],
        album: Option<i64>,
    ) -> Result<Vec<MusicTrack>> {
        ensure!(
            (1..=MAX_ALBUM_ITEMS).contains(&ids.len()) && (ids.len() == 1 || album.is_some()),
            "Некорректный альбом"
        );
        let peer = self.peer(chat).await?;
        let messages = self.client.get_messages_by_id(peer, ids).await?;
        Ok(messages
            .into_iter()
            .flatten()
            .filter(|message| {
                album.is_none_or(|group| message.grouped_id() == Some(group))
                    && matches!(&message.raw,enums::Message::Message(m) if !m.noforwards)
            })
            .filter_map(|message| attachment(&message).and_then(|(m, _)| track(m)))
            .collect())
    }

    pub async fn edit_music(
        &self,
        song: &MusicTrack,
        remove: bool,
        after: Option<&MusicTrack>,
    ) -> Result<()> {
        let saved = self
            .client
            .invoke(&account::SaveMusic {
                unsave: remove,
                id: input(song),
                after_id: after.map(input),
            })
            .await?;
        ensure!(saved, "Telegram не подтвердил изменение музыки профиля");
        Ok(())
    }

    pub async fn play_music(
        self: &Arc<Self>,
        track: MusicTrack,
        progress: watch::Sender<PlaybackProgress>,
        whole: bool,
    ) -> Result<PlaybackSource> {
        self.play_origin(Origin::Profile(track), progress, whole, false)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn songs() -> Vec<MusicTrack> {
        (1..=4)
            .map(|id| MusicTrack {
                id,
                title: id.to_string(),
                artist: String::new(),
                duration: 60,
                access_hash: 100 + id,
                file_reference: vec![id as u8],
            })
            .collect()
    }

    #[tokio::test]
    async fn album_prepends_every_song_without_reorder_requests() {
        let tracks = songs();
        let mut profile = vec![3, 9];
        let mut calls = Vec::new();
        let error = send_album(&tracks, |request| {
            assert!(!request.unsave && request.after_id.is_none());
            let enums::InputDocument::Document(doc) = request.id else {
                panic!("missing document")
            };
            assert_eq!(doc.access_hash, doc.id + 100);
            assert_eq!(doc.file_reference, [doc.id as u8]);
            calls.push(doc.id);
            profile.retain(|id| *id != doc.id);
            profile.insert(0, doc.id);
            std::future::ready(Ok(true))
        })
        .await;
        assert!(error.is_none());
        assert_eq!(calls, [4, 3, 2, 1]);
        assert_eq!(profile, [1, 2, 3, 4, 9]);
        assert!(missing_tracks(&tracks, &tracks).is_empty());
        assert_eq!(missing_tracks(&tracks, &tracks[..1]).len(), 3);
    }

    #[tokio::test]
    async fn album_handles_individual_refusals_and_stops_on_rate_limit() {
        let tracks = songs();
        let mut calls = 0;
        let issue = send_album(&tracks, |_| {
            calls += 1;
            std::future::ready(match calls {
                1 => Ok(false),
                2 => Err(InvocationError::Rpc(grammers_client::sender::RpcError {
                    code: 400,
                    name: "DOCUMENT_INVALID".into(),
                    value: None,
                    caused_by: None,
                })),
                _ => Ok(true),
            })
        })
        .await;
        assert!(issue.is_some());
        assert_eq!(calls, 4);
        calls = 0;
        let issue = send_album(&tracks, |_| {
            calls += 1;
            std::future::ready(Err(InvocationError::Rpc(
                grammers_client::sender::RpcError {
                    code: 420,
                    name: "FLOOD_WAIT".into(),
                    value: Some(120),
                    caused_by: None,
                },
            )))
        })
        .await;
        assert!(issue.is_some());
        assert_eq!(calls, 1);
    }

    #[test]
    fn music_keeps_document_identity_and_excludes_voice_and_ephemeral() {
        let audio = |voice, ttl| {
            let mut doc = document_media(
                types::Document {
                    id: 1_i64 << 40,
                    access_hash: 789,
                    file_reference: vec![5, 7],
                    date: 0,
                    mime_type: "audio/ogg".into(),
                    size: 50,
                    thumbs: None,
                    video_thumbs: None,
                    dc_id: 1,
                    attributes: vec![
                        types::DocumentAttributeAudio {
                            voice,
                            duration: 63,
                            title: Some("  Город  ".into()),
                            performer: Some("Исполнитель".into()),
                            waveform: None,
                        }
                        .into(),
                    ],
                }
                .into(),
            );
            doc.raw.ttl_seconds = ttl;
            Media::Document(doc)
        };
        let song = track(audio(false, None)).unwrap();
        assert_eq!(song.display_name(), "Исполнитель · Город");
        assert_eq!(song.duration, 63);
        let enums::InputDocument::Document(doc) = input(&song) else {
            panic!("empty")
        };
        assert_eq!(
            (doc.id, doc.access_hash, doc.file_reference),
            (1_i64 << 40, 789, vec![5, 7])
        );
        assert!(track(audio(true, None)).is_none());
        assert!(track(audio(false, Some(5))).is_none());
    }
}
