use std::path::PathBuf;

use anyhow::{Context, Result, ensure};
use tokio::io::AsyncReadExt;

use crate::model::PollAttachment;

pub async fn load_document(path: PathBuf) -> Result<PollAttachment> {
    crate::poll_document::load(path)
        .await
        .map(PollAttachment::Document)
}

pub async fn save(media: &PollAttachment, destination: PathBuf) -> Result<()> {
    match media {
        PollAttachment::Document(document) => document.save(destination).await,
        PollAttachment::Video(video) => video.save(destination).await,
        PollAttachment::Photo(photo) => {
            let mut output = crate::storage::PendingSave::new(destination)?;
            output.write(photo.bytes()).await?;
            output.finish(Some(photo.bytes().len())).await
        }
    }
}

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

#[cfg(test)]
mod tests {
    #[test]
    fn explicitly_selected_poll_document_accepts_an_ordinary_file() {
        let area = tempfile::tempdir().unwrap();
        let path = area.path().join("fictional-handout.txt");
        std::fs::write(&path, b"Fictional poll handout.\n").unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let selected = super::load_document(path).await;
                assert!(
                    selected.is_ok(),
                    "Explicit file selection rejected: {}",
                    selected.err().unwrap()
                );
            });
    }
}
