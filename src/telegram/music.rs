use super::*;
use crate::model::MusicTrack;
use grammers_client::tl::functions::{account, users};

#[derive(Clone)]
pub(super) enum Origin {
    Message(PeerRef, i32),
    Profile(MusicTrack),
}

impl Origin {
    pub(super) async fn resolve(&self, tg: &Telegram) -> Result<Media> {
        match self {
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

impl Telegram {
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
