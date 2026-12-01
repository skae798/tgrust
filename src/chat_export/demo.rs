use super::*;
use crate::model::{ChatKind, Message, StickerKind};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::time::{SystemTime, UNIX_EPOCH};

struct Demo {
    rows: VecDeque<Message>,
}

impl Source for Demo {
    type Media = Vec<u8>;
    async fn next(&mut self) -> Result<Option<Row<Vec<u8>>>> {
        let Some(message) = self.rows.pop_front() else {
            return Ok(None);
        };
        let timed = message.ephemeral;
        let mut entry=Entry {id:message.id,timestamp:message.timestamp,
            date_utc:gtk::glib::DateTime::from_unix_utc(message.timestamp).ok().and_then(|date|date.format_iso8601().ok()).map_or_else(||message.timestamp.to_string(),|date|date.to_string()),
            sender_id:None,sender:message.sender.clone(),outgoing:message.outgoing,text:if timed {String::new()}else{message.text.clone()},reply_to:message.reply_to,edited:message.edited,album:message.album,
            summary:vec!["Вымышленные данные деморежима".into()],omitted:timed.then(||"self_destructing".into()),
            telegram:(!timed).then(||serde_json::json!({"demo":true,"id":message.id,"date":message.timestamp,"text":message.text,"sender":message.sender,"outgoing":message.outgoing,
                "reply_to":message.reply_to,"edited":message.edited,"grouped_id":message.album})),media:Vec::new()};
        let mut downloads = Vec::new();
        if !timed && message.attachment.is_some() {
            let (bytes, mime, name) = if let Some(sticker) = &message.sticker {
                match sticker.kind {
                    StickerKind::Static => (
                        include_bytes!("../../data/demo-sticker.webp").to_vec(),
                        "image/webp",
                        "demo-sticker.webp",
                    ),
                    StickerKind::Animated => (
                        include_bytes!("../../data/demo-sticker.tgs").to_vec(),
                        "application/x-tgsticker",
                        "demo-sticker.tgs",
                    ),
                    StickerKind::Video => (
                        include_bytes!("../../data/demo-sticker-video.webm").to_vec(),
                        "video/webm",
                        "demo-sticker.webm",
                    ),
                }
            } else if message.photo_preview {
                (
                    include_bytes!("../../data/demo-sticker.png").to_vec(),
                    "image/png",
                    "demo-photo.png",
                )
            } else if message
                .playback
                .is_some_and(|media| matches!(media, crate::model::PlayableMedia::Video { .. }))
            {
                (
                    include_bytes!("../../data/demo-video.webm").to_vec(),
                    "video/webm",
                    "demo-video.webm",
                )
            } else if message.audio.is_some() {
                (
                    include_bytes!("../../data/demo-audio.wav").to_vec(),
                    "audio/wav",
                    "demo-audio.wav",
                )
            } else {
                (
                    crate::demo::FILE_CONTENT.as_bytes().to_vec(),
                    "text/plain",
                    "demo-file.txt",
                )
            };
            entry.media.push(MediaFile {
                kind: "demo".into(),
                telegram_id: None,
                original_name: name.into(),
                mime_type: mime.into(),
                expected_size: Some(bytes.len() as u64),
                path: None,
                bytes: None,
                sha256: None,
                status: MediaStatus::NotRequested,
                error: None,
            });
            downloads.push(bytes);
        }
        Ok(Some(Row { entry, downloads }))
    }
    async fn download(
        &mut self,
        bytes: &Vec<u8>,
        output: &mut PendingSave,
        _: &watch::Sender<ChatExportProgress>,
        _: ChatExportCounts,
    ) -> Result<Downloaded> {
        output.write(bytes).await?;
        Ok(Downloaded {
            bytes: bytes.len() as u64,
            expected: Some(bytes.len()),
            sha256: Sha256::digest(bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        })
    }
}

pub(crate) async fn export_demo(
    chat: i64,
    title: String,
    mut history: Vec<Message>,
    options: ChatExportOptions,
    destination: PathBuf,
    cancellation: watch::Receiver<bool>,
    progress: watch::Sender<ChatExportProgress>,
) -> Result<ChatExportReport> {
    ensure!(
        matches!(
            crate::demo::peer_profile(chat)
                .context("Чат не найден")?
                .kind,
            ChatKind::Contact | ChatKind::User | ChatKind::Bot
        ),
        "Экспорт доступен только для личной переписки"
    );
    history.sort_by_key(|message| std::cmp::Reverse(message.id));
    let now = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())?;
    let exported_at = history
        .iter()
        .map(|message| message.timestamp)
        .max()
        .unwrap_or(now)
        .max(now);
    let metadata = Metadata {
        chat_id: chat,
        title,
        exported_at,
        telegram_layer: grammers_tl_types::LAYER,
        participants: serde_json::json!({"demo":true}),
        source: "demo".into(),
        upper_message_id: None,
    };
    run(
        Demo {
            rows: history.into(),
        },
        metadata,
        options,
        destination,
        Cancellation::new(cancellation),
        progress,
    )
    .await
}
