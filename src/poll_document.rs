use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;
use tokio::io::AsyncReadExt;

use crate::model::{Upload, UploadKind};

#[derive(Clone, PartialEq, Eq)]
pub struct Document {
    upload: Upload,
    mime: String,
}

impl Document {
    pub fn upload(&self) -> &Upload {
        &self.upload
    }
    pub fn mime(&self) -> &str {
        &self.mime
    }
    pub async fn save(&self, destination: PathBuf) -> Result<()> {
        self.upload.save(destination).await
    }
}

struct Cancel(Arc<AtomicBool>);
impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

pub async fn load(path: PathBuf) -> Result<Document> {
    let cancelled = Arc::new(AtomicBool::new(false));
    let _cancel = Cancel(cancelled.clone());
    let upload = Upload::load(path, UploadKind::File, cancelled).await?;
    let mut prefix = Vec::with_capacity(8192);
    upload
        .stream()
        .await?
        .take(8192)
        .read_to_end(&mut prefix)
        .await?;
    let (content_type, _) = gtk::gio::content_type_guess(Some(&upload.name), prefix.as_slice());
    let mime = gtk::gio::content_type_get_mime_type(&content_type)
        .map(String::from)
        .unwrap_or_else(|| "application/octet-stream".into());
    Ok(Document { upload, mime })
}

#[cfg(test)]
pub(crate) fn fixture(name: &str, mime: &str, bytes: &[u8]) -> Document {
    Document {
        upload: crate::uploads::fixture(name, UploadKind::File, bytes),
        mime: mime.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_file_mode_keeps_bytes_names_and_independent_readers_without_decoding() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let area = tempfile::tempdir().unwrap();
                let original = include_bytes!("../data/demo-sticker.webp");
                let first = area.path().join("handout.webp");
                std::fs::write(&first, original).unwrap();
                let document = load(first.clone()).await.unwrap();
                assert_eq!(document.upload().name, "handout.webp");
                assert!(document.upload().kind == UploadKind::File);
                assert_eq!(document.mime(), "image/webp");
                std::fs::write(&first, b"Changed original").unwrap();
                let mut reader = document.upload().stream().await.unwrap();
                let mut prefix = [0; 7];
                reader.read_exact(&mut prefix).await.unwrap();
                assert_eq!(prefix, original[..7]);
                let mut independent = Vec::new();
                document
                    .upload()
                    .stream()
                    .await
                    .unwrap()
                    .read_to_end(&mut independent)
                    .await
                    .unwrap();
                assert_eq!(independent, original);
                let destination = area.path().join("saved.webp");
                document.save(destination.clone()).await.unwrap();
                assert_eq!(std::fs::read(&destination).unwrap(), original);
                assert!(document.save(destination.clone()).await.is_err());
                assert_eq!(std::fs::read(destination).unwrap(), original);
                let same = area.path().join("copy");
                std::fs::create_dir(&same).unwrap();
                std::fs::write(same.join("handout.webp"), original).unwrap();
                assert!(load(same.join("handout.webp")).await.unwrap() == document);
                std::fs::write(same.join("renamed.webp"), original).unwrap();
                assert!(load(same.join("renamed.webp")).await.unwrap() != document);
                assert!(load(first).await.unwrap() != document);
                let empty = area.path().join("empty.txt");
                std::fs::write(&empty, []).unwrap();
                assert!(load(empty).await.is_err());
                assert!(load(area.path().to_owned()).await.is_err());
            });
    }
}
