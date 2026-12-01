use std::collections::{BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use super::{
    Downloadable, Media, Peer, PeerId, PeerRef, Telegram, TelegramMessage, enums,
    expired_file_reference, message_chat_author, types,
};
use crate::chat_export::{
    self, Cancellation, Downloaded, Entry, MediaFile, MediaStatus, Metadata, Row, Source,
};
use crate::model::{
    ChatExportCounts, ChatExportOptions, ChatExportPhase, ChatExportProgress, ChatExportReport,
};
use crate::storage::PendingSave;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum AssetKey {
    Photo(i64),
    Document(i64),
}

pub(super) struct Asset {
    message: i32,
    key: AssetKey,
    expected_size: Option<usize>,
}

struct History {
    telegram: Arc<Telegram>,
    peer: PeerRef,
    before: Option<i32>,
    buffer: VecDeque<TelegramMessage>,
    exhausted: bool,
    own: Option<PeerId>,
    profile: Option<Arc<Peer>>,
}

impl Telegram {
    pub async fn export_chat(
        self: Arc<Self>,
        chat: i64,
        options: ChatExportOptions,
        destination: PathBuf,
        cancellation: watch::Receiver<bool>,
        progress: watch::Sender<ChatExportProgress>,
    ) -> Result<ChatExportReport> {
        options.validate()?;
        let mut cancel = Cancellation::new(cancellation);
        let prepared = async {
            let peer = self.peer(chat).await?;
            let resolved = self.client.resolve_peer(peer).await?;
            ensure!(
                matches!(&resolved, Peer::User(_)),
                "Экспорт доступен только для личной переписки"
            );
            ensure!(
                resolved.id() == peer.id,
                "Telegram вернул другого собеседника"
            );
            let profile = self.profile().await;
            let own = self
                .self_id()
                .await?
                .or_else(|| profile.as_ref().map(|profile| profile.id()));
            let mut participants = Vec::new();
            if let Some(profile) = &profile {
                participants.push(serde_json::json!({"id":profile.id().bot_api_dialog_id(),"name":profile.name()}));
            }
            if Some(peer.id) != own {
                participants.push(serde_json::json!({"id":chat,"name":resolved.name()}));
            }
            let title = match &resolved {
                Peer::User(user) if user.is_self() => "Избранное".to_owned(),
                _ => resolved.name().unwrap_or("Личная переписка").to_owned(),
            };
            let metadata = Metadata {
                chat_id: chat,
                title,
                exported_at: i64::try_from(
                    SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
                )?,
                telegram_layer: grammers_tl_types::LAYER,
                participants: Value::Array(participants),
                source: "telegram".into(),
                upper_message_id: None,
            };
            Ok((
                History {
                    telegram: self.clone(),
                    peer,
                    before: None,
                    buffer: VecDeque::new(),
                    exhausted: false,
                    own,
                    profile,
                },
                metadata,
            ))
        };
        let (source, metadata) = cancel
            .wait(async {
                tokio::time::timeout(Duration::from_secs(30), prepared)
                    .await
                    .context("Telegram не подтвердил личный чат вовремя")?
            })
            .await?;
        chat_export::run(source, metadata, options, destination, cancel, progress).await
    }
}

impl Source for History {
    type Media = Asset;

    async fn next(&mut self) -> Result<Option<Row<Asset>>> {
        if self.buffer.is_empty() && !self.exhausted {
            let mut page = self.telegram.client.iter_messages(self.peer).limit(100);
            if let Some(before) = self.before {
                page = page.offset_id(before);
            }
            let mut messages = VecDeque::new();
            tokio::time::timeout(Duration::from_secs(45), async {
                while let Some(message) = page.next().await? {
                    ensure!(
                        message.peer_id() == self.peer.id,
                        "Telegram вернул историю другого чата"
                    );
                    ensure!(
                        self.before.is_none_or(|before| message.id() < before),
                        "История Telegram не продвигается"
                    );
                    messages.push_back(message);
                }
                Ok::<_, anyhow::Error>(())
            })
            .await
            .context("Telegram не прислал страницу экспорта вовремя")??;
            self.exhausted = messages.len() < 100;
            self.before = messages.back().map(TelegramMessage::id).or(self.before);
            self.buffer = messages;
        }
        let Some(message) = self.buffer.pop_front() else {
            return Ok(None);
        };
        let view = super::message_view(
            &message,
            self.own,
            self.profile.as_deref(),
            message_chat_author(&message),
            self.telegram
                .message_author(&message, self.profile.as_deref()),
        );
        let raw = serde_json::to_value(&message.raw)?;
        let timed = view.ephemeral || contains_timed(&raw);
        let mut entry = Entry {
            id: message.id(),
            timestamp: message.date().as_second(),
            date_utc: message.date().to_string(),
            sender_id: message
                .sender_id()
                .or(if message.outgoing() {
                    self.own
                } else {
                    Some(self.peer.id)
                })
                .and_then(PeerId::bot_api_dialog_id),
            sender: view.sender,
            outgoing: message.outgoing(),
            text: String::new(),
            reply_to: None,
            edited: message.edit_date().is_some(),
            album: message.grouped_id(),
            summary: Vec::new(),
            omitted: timed.then(|| "self_destructing".into()),
            telegram: None,
            media: Vec::new(),
        };
        if timed {
            return Ok(Some(Row {
                entry,
                downloads: Vec::new(),
            }));
        }
        entry.text = view.text;
        entry.reply_to = view.reply_to;
        if let Some(poll) = view.poll {
            entry.summary.push(format!("Опрос: {}", poll.question));
            entry.summary.extend(poll.choices.iter().map(|choice| {
                format!(
                    "{} — {}",
                    choice.label,
                    choice.votes.map_or_else(
                        || "итоги скрыты".into(),
                        |votes| format!("голосов: {votes}")
                    )
                )
            }));
        }
        if !view.reactions.is_empty() {
            entry.summary.push(format!(
                "Реакции: {}",
                view.reactions
                    .iter()
                    .map(|r| format!("{} {}", r.emoji, r.count))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        let media = assets(&raw)?;
        let mut downloads = Vec::new();
        for (key, media) in media {
            let (name, mime) = asset_name(&media, key);
            entry.media.push(MediaFile {
                kind: match key {
                    AssetKey::Photo(_) => "photo",
                    AssetKey::Document(_) => "document",
                }
                .into(),
                telegram_id: Some(match key {
                    AssetKey::Photo(id) | AssetKey::Document(id) => id,
                }),
                original_name: name,
                mime_type: mime,
                expected_size: media.size().map(|v| v as u64),
                path: None,
                bytes: None,
                sha256: None,
                status: MediaStatus::NotRequested,
                error: None,
            });
            downloads.push(Asset {
                message: message.id(),
                key,
                expected_size: media.size(),
            });
        }
        entry.telegram = Some(raw);
        Ok(Some(Row { entry, downloads }))
    }

    async fn download(
        &mut self,
        asset: &Asset,
        output: &mut PendingSave,
        progress: &watch::Sender<ChatExportProgress>,
        counts: ChatExportCounts,
    ) -> Result<Downloaded> {
        for attempt in 0..2 {
            let message = tokio::time::timeout(
                Duration::from_secs(30),
                self.telegram.message_by_id(self.peer, asset.message),
            )
            .await
            .context("Telegram не подтвердил вложение вовремя")??
            .context("Сообщение больше недоступно")?;
            ensure!(
                message.id() == asset.message && message.peer_id() == self.peer.id,
                "Telegram вернул вложение другого сообщения или чата"
            );
            let raw = serde_json::to_value(&message.raw)?;
            ensure!(!contains_timed(&raw), "Вложение стало самоуничтожающимся");
            let media = assets(&raw)?
                .into_iter()
                .find(|(key, _)| *key == asset.key)
                .map(|(_, media)| media)
                .context("Вложение изменилось после получения истории")?;
            ensure!(
                asset
                    .expected_size
                    .is_none_or(|size| media.size() == Some(size)),
                "Размер вложения изменился после получения истории"
            );
            ensure!(
                media.to_raw_input_location().is_some() || media.to_data().is_some(),
                "Telegram не вернул доступный файл"
            );
            output.restart().await?;
            let mut download = self.telegram.client.iter_download(&media);
            let mut hasher = Sha256::new();
            let mut received = 0u64;
            loop {
                let next = tokio::time::timeout(Duration::from_secs(45), download.next())
                    .await
                    .context("Telegram не прислал фрагмент вложения вовремя")?;
                match next {
                    Ok(Some(bytes)) => {
                        output.write(&bytes).await?;
                        hasher.update(&bytes);
                        received = received
                            .checked_add(bytes.len() as u64)
                            .context("Слишком большой файл")?;
                        let mut current = counts;
                        current.media_bytes = current.media_bytes.saturating_add(received);
                        progress.send_replace(ChatExportProgress {
                            phase: ChatExportPhase::Media,
                            counts: current,
                            rendered: 0,
                        });
                    }
                    Ok(None) => {
                        return Ok(Downloaded {
                            bytes: received,
                            expected: media.size(),
                            sha256: hasher
                                .finalize()
                                .iter()
                                .map(|byte| format!("{byte:02x}"))
                                .collect(),
                        });
                    }
                    Err(error) if attempt == 0 && expired_file_reference(&error) => {
                        break;
                    }
                    Err(error) => return Err(error.into()),
                }
            }
        }
        bail!("Telegram не вернул вложение после обновления ссылки")
    }
}

fn contains_timed(value: &Value) -> bool {
    match value {
        Value::Object(object) => object.iter().any(|(key, value)| {
            matches!(key.as_str(), "ttl_period" | "ttl_seconds") && !value.is_null()
                || contains_timed(value)
        }),
        Value::Array(values) => values.iter().any(contains_timed),
        _ => false,
    }
}

fn assets(value: &Value) -> Result<Vec<(AssetKey, Media)>> {
    fn visit(
        value: &Value,
        seen: &mut BTreeSet<AssetKey>,
        result: &mut Vec<(AssetKey, Media)>,
    ) -> Result<()> {
        if let Value::Object(object) = value {
            if object.len() == 1
                && object
                    .get("Photo")
                    .and_then(Value::as_object)
                    .is_some_and(|body| body.contains_key("sizes"))
            {
                let photo = enums::Photo::deserialize(value)?;
                if let enums::Photo::Photo(raw) = &photo {
                    let key = AssetKey::Photo(raw.id);
                    if seen.insert(key) {
                        result.push((
                            key,
                            Media::Photo(grammers_client::media::Photo::from_raw(photo)),
                        ));
                    }
                }
                return Ok(());
            }
            if object.len() == 1
                && object
                    .get("Document")
                    .and_then(Value::as_object)
                    .is_some_and(|body| body.contains_key("mime_type"))
            {
                let document = enums::Document::deserialize(value)?;
                if let enums::Document::Document(raw) = &document {
                    let key = AssetKey::Document(raw.id);
                    if seen.insert(key) {
                        result.push((
                            key,
                            Media::Document(grammers_client::media::Document::from_raw_media(
                                types::MessageMediaDocument {
                                    nopremium: false,
                                    spoiler: false,
                                    video: false,
                                    round: false,
                                    voice: false,
                                    document: Some(document),
                                    alt_documents: None,
                                    video_cover: None,
                                    video_timestamp: None,
                                    ttl_seconds: None,
                                },
                            )),
                        ));
                    }
                }
                return Ok(());
            }
            for child in object.values() {
                visit(child, seen, result)?;
            }
        } else if let Value::Array(values) = value {
            for child in values {
                visit(child, seen, result)?;
            }
        }
        Ok(())
    }
    let mut result = Vec::new();
    visit(value, &mut BTreeSet::new(), &mut result)?;
    Ok(result)
}

fn asset_name(media: &Media, key: AssetKey) -> (String, String) {
    match media {
        Media::Photo(_) => (
            format!(
                "photo-{}.jpg",
                match key {
                    AssetKey::Photo(id) => id,
                    _ => 0,
                }
            ),
            "image/jpeg".into(),
        ),
        Media::Document(document) => (
            document
                .name()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("document-{}", document.id())),
            document
                .mime_type()
                .unwrap_or("application/octet-stream")
                .into(),
        ),
        _ => ("media".into(), "application/octet-stream".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grammers_client::{Client, message::InputMessage, sender::SenderPool};
    use grammers_session::storages::MemorySession;
    use grammers_tl_types::Serializable;

    fn document() -> enums::Document {
        types::Document {
            id: i64::MAX,
            access_hash: 42,
            file_reference: vec![1, 2, 3],
            date: 1_800_000_000,
            mime_type: "video/mp4".into(),
            size: 4,
            thumbs: None,
            video_thumbs: None,
            dc_id: 2,
            attributes: vec![
                types::DocumentAttributeFilename {
                    file_name: "../Вымышленное видео.mp4".into(),
                }
                .into(),
            ],
        }
        .into()
    }

    #[test]
    fn raw_message_json_roundtrips_entities_media_and_64_bit_identifiers() {
        let client = Client::new(SenderPool::new(Arc::new(MemorySession::default()), 12345).handle);
        let peer = PeerRef {
            id: PeerId::user(42).unwrap(),
            auth: Default::default(),
        };
        let media = types::MessageMediaDocument {
            nopremium: false,
            spoiler: true,
            video: true,
            round: false,
            voice: false,
            document: Some(document()),
            alt_documents: None,
            video_cover: None,
            video_timestamp: None,
            ttl_seconds: None,
        };
        let message = TelegramMessage::from_raw_short_updates(
            &client,
            types::UpdateShortSentMessage {
                out: true,
                id: 17,
                pts: 1,
                pts_count: 1,
                date: 1_800_000_000,
                media: Some(media.into()),
                entities: Some(vec![
                    types::MessageEntityBold {
                        offset: 0,
                        length: 4,
                    }
                    .into(),
                ]),
                ttl_period: None,
            },
            InputMessage::new().text("Тест 🦀"),
            peer,
        );
        let value = serde_json::to_value(&message.raw).unwrap();
        let decoded = enums::Message::deserialize(&value).unwrap();
        assert_eq!(decoded.to_bytes(), message.raw.to_bytes());
        let files = assets(&value).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].0, AssetKey::Document(i64::MAX));
        assert_eq!(files[0].1.size(), Some(4));
        assert!(!contains_timed(&value));
    }

    #[test]
    fn nested_assets_are_deduplicated_and_timed_payloads_are_identified() {
        let document = serde_json::to_value(document()).unwrap();
        let photo: enums::Photo = types::Photo {
            has_stickers: false,
            id: 8,
            access_hash: 3,
            file_reference: vec![4],
            date: 1_800_000_000,
            sizes: vec![
                types::PhotoSize {
                    r#type: "w".into(),
                    w: 12,
                    h: 12,
                    size: 4,
                }
                .into(),
            ],
            video_sizes: None,
            dc_id: 2,
        }
        .into();
        let raw = serde_json::json!({"question":{"attached_media":document.clone()},"webpage":{"photos":[photo],"documents":[document]}});
        let files = assets(&raw).unwrap();
        assert_eq!(files.len(), 2);
        assert!(files.iter().any(|(key, _)| *key == AssetKey::Photo(8)));
        assert!(
            files
                .iter()
                .any(|(key, _)| *key == AssetKey::Document(i64::MAX))
        );
        assert!(!contains_timed(&raw));
        assert!(contains_timed(
            &serde_json::json!({"question":{"attached_media":{"ttl_seconds":5}}})
        ));
        assert!(contains_timed(
            &serde_json::json!({"ttl_period":60,"message":"Не сохранять вымышленный текст"})
        ));
        assert!(!contains_timed(
            &serde_json::json!({"ttl_period":null,"message":"ttl_seconds is only text"})
        ));
    }
}
