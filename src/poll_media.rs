use std::path::PathBuf;

use anyhow::{Context, Result, ensure};
use tokio::io::AsyncReadExt;

use crate::model::PollAttachment;

pub async fn load(path: PathBuf) -> Result<PollAttachment> {
    let metadata = tokio::fs::metadata(&path)
        .await
        .context("Не удалось открыть вложение опроса")?;
    ensure!(metadata.is_file(), "Выберите обычный файл с фото или видео");
    let file = tokio::fs::File::open(&path).await?;
    let mut prefix = Vec::with_capacity(16);
    file.take(16).read_to_end(&mut prefix).await?;
    if image::guess_format(&prefix).is_ok() {
        crate::poll_photo::load(path)
            .await
            .map(PollAttachment::Photo)
    } else {
        crate::poll_video::load(path)
            .await
            .map(PollAttachment::Video)
    }
}
