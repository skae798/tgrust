use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, ensure};
use tgrust::model::Upload;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::api::{PreparedUpload, UploadKind};

const MAX_ITEMS: usize = 80;
const MAX_BYTES: u64 = 8 * 1024_u64.pow(3);
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Owner {
    pub account: String,
    pub target: tgrust::model::Conversation,
}
struct Entry {
    owner: Owner,
    upload: Upload,
}
struct Pending {
    request: String,
    cancel: Arc<AtomicBool>,
    bytes: u64,
    items: usize,
}
#[derive(Default)]
struct State {
    entries: HashMap<String, Entry>,
    pending: HashMap<Owner, Pending>,
}
struct Inner {
    state: Mutex<State>,
    slots: Arc<Semaphore>,
}
#[derive(Clone)]
pub struct Uploads(Arc<Inner>);

impl Default for Uploads {
    fn default() -> Self {
        Self(Arc::new(Inner {
            state: Mutex::default(),
            slots: Arc::new(Semaphore::new(2)),
        }))
    }
}

pub struct Preparation {
    store: Uploads,
    owner: Owner,
    request: String,
    cancelled: Arc<AtomicBool>,
    _permit: OwnedSemaphorePermit,
}
impl Drop for Preparation {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        let mut state = self.store.0.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.pending.get(&self.owner).is_some_and(|pending| {
            pending.request == self.request && Arc::ptr_eq(&pending.cancel, &self.cancelled)
        }) {
            state.pending.remove(&self.owner);
        }
    }
}

impl Uploads {
    pub fn begin(&self, owner: Owner, request: String) -> Result<Preparation> {
        ensure!(
            !request.is_empty()
                && request.len() <= 64
                && request
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-:".contains(&b)),
            "Некорректный запрос вложений"
        );
        let permit = self
            .0
            .slots
            .clone()
            .try_acquire_owned()
            .context("Уже подготавливаются другие вложения. Повторите позже")?;
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = state.pending.insert(
            owner.clone(),
            Pending {
                request: request.clone(),
                cancel: cancelled.clone(),
                bytes: 0,
                items: 0,
            },
        ) {
            old.cancel.store(true, Ordering::Relaxed);
        }
        Ok(Preparation {
            store: self.clone(),
            owner,
            request,
            cancelled,
            _permit: permit,
        })
    }
    pub fn cancel(&self, owner: &Owner, request: &str) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        if state
            .pending
            .get(owner)
            .is_some_and(|pending| pending.request == request)
            && let Some(pending) = state.pending.remove(owner)
        {
            pending.cancel.store(true, Ordering::Relaxed);
        }
    }
    pub fn clear_account(&self, account: &str) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .entries
            .retain(|_, entry| entry.owner.account != account);
        state.pending.retain(|owner, pending| {
            if owner.account == account {
                pending.cancel.store(true, Ordering::Relaxed);
                false
            } else {
                true
            }
        });
    }
    pub fn release(&self, owner: &Owner, tokens: &[String]) -> Result<()> {
        ensure!(tokens.len() <= MAX_ITEMS, "Слишком много вложений");
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        for token in tokens {
            if state
                .entries
                .get(token)
                .is_some_and(|entry| &entry.owner == owner)
            {
                state.entries.remove(token);
            }
        }
        Ok(())
    }
    pub fn get(&self, owner: &Owner, tokens: &[String]) -> Result<Vec<Upload>> {
        ensure!(
            tokens.len() <= tgrust::model::MAX_ALBUM_ITEMS,
            "Выберите до 10 вложений"
        );
        let state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut result = Vec::with_capacity(tokens.len());
        for token in tokens {
            ensure!(
                !tokens[..result.len()].contains(token),
                "Вложение выбрано дважды"
            );
            result.push(
                state
                    .entries
                    .get(token)
                    .filter(|entry| &entry.owner == owner)
                    .context("Подготовленное вложение недоступно. Выберите его заново")?
                    .upload
                    .clone(),
            );
        }
        ensure!(
            result
                .first()
                .is_none_or(|first| result.iter().all(|upload| upload.kind == first.kind)),
            "Выберите фотографии или файлы для одного альбома"
        );
        Ok(result)
    }
}

impl Preparation {
    pub async fn load(&self, paths: Vec<PathBuf>, kind: UploadKind) -> Result<Vec<PreparedUpload>> {
        ensure!(
            !paths.is_empty() && paths.len() <= tgrust::model::MAX_ALBUM_ITEMS,
            "Выберите от 1 до 10 вложений"
        );
        let mut requested = 0_u64;
        for path in &paths {
            let info = tokio::fs::metadata(path)
                .await
                .context("Не удалось открыть выбранный файл")?;
            ensure!(info.is_file(), "Выберите обычные локальные файлы");
            requested = requested
                .checked_add(info.len())
                .context("Слишком большой набор вложений")?;
            ensure!(
                requested <= MAX_BYTES,
                "Подготовленные вложения не должны превышать 8 ГиБ"
            );
        }
        {
            let mut state = self.store.0.state.lock().unwrap_or_else(|e| e.into_inner());
            ensure!(
                !self.cancelled.load(Ordering::Relaxed),
                "Подготовка отменена"
            );
            let bytes: u64 = state
                .entries
                .values()
                .map(|entry| entry.upload.size() as u64)
                .sum::<u64>()
                + state.pending.values().map(|p| p.bytes).sum::<u64>();
            let items =
                state.entries.len() + state.pending.values().map(|p| p.items).sum::<usize>();
            ensure!(
                bytes + requested <= MAX_BYTES && items + paths.len() <= MAX_ITEMS,
                "Достигнут лимит вложений в черновиках. Удалите ненужные вложения"
            );
            let pending = state
                .pending
                .get_mut(&self.owner)
                .filter(|p| p.request == self.request && Arc::ptr_eq(&p.cancel, &self.cancelled))
                .context("Подготовка отменена")?;
            pending.bytes = requested;
            pending.items = paths.len();
        }
        let mut loaded = Vec::with_capacity(paths.len());
        let mut total = 0;
        for path in paths {
            let upload = Upload::load(path, kind.into(), self.cancelled.clone()).await?;
            total += upload.size() as u64;
            ensure!(total <= requested, "Размер выбранных файлов изменился");
            loaded.push(upload);
        }
        let mut prepared = Vec::with_capacity(loaded.len());
        for upload in loaded {
            let mut bytes = [0_u8; 24];
            getrandom::fill(&mut bytes)
                .map_err(|_| anyhow::anyhow!("Нет источника случайных чисел"))?;
            let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            prepared.push((token, upload));
        }
        let mut state = self.store.0.state.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(
            !self.cancelled.load(Ordering::Relaxed)
                && state.pending.get(&self.owner).is_some_and(
                    |p| p.request == self.request && Arc::ptr_eq(&p.cancel, &self.cancelled)
                ),
            "Подготовка отменена"
        );
        let mut unique = std::collections::HashSet::new();
        ensure!(
            prepared
                .iter()
                .all(|(token, _)| !state.entries.contains_key(token) && unique.insert(token)),
            "Повтор идентификатора вложения"
        );
        let mut result = Vec::with_capacity(prepared.len());
        for (token, upload) in prepared {
            result.push(PreparedUpload {
                token: token.clone(),
                identity: upload.identity().to_string(),
                name: upload.name.clone(),
                size: upload.size() as f64,
                upload_kind: kind,
            });
            state.entries.insert(
                token,
                Entry {
                    owner: self.owner.clone(),
                    upload,
                },
            );
        }
        state.pending.remove(&self.owner);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn snapshots_survive_original_changes_and_are_scoped_and_revocable() {
        use tokio::io::AsyncReadExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.txt");
        std::fs::write(&path, b"original bytes").unwrap();
        let store = Uploads::default();
        let owner = Owner {
            account: "demo".into(),
            target: 1.into(),
        };
        let prepared = store
            .begin(owner.clone(), "1".into())
            .unwrap()
            .load(vec![path.clone()], UploadKind::File)
            .await
            .unwrap();
        std::fs::write(&path, b"replacement").unwrap();
        let tokens = vec![prepared[0].token.clone()];
        let snapshot = store.get(&owner, &tokens).unwrap().remove(0);
        let mut bytes = Vec::new();
        snapshot
            .stream()
            .await
            .unwrap()
            .read_to_end(&mut bytes)
            .await
            .unwrap();
        assert_eq!(bytes, b"original bytes");
        assert!(
            store
                .get(
                    &Owner {
                        account: "demo-work".into(),
                        target: 1.into()
                    },
                    &tokens
                )
                .is_err()
        );
        store
            .release(
                &Owner {
                    account: "demo".into(),
                    target: 2.into(),
                },
                &tokens,
            )
            .unwrap();
        assert!(store.get(&owner, &tokens).is_ok());
        store.release(&owner, &tokens).unwrap();
        assert!(store.get(&owner, &tokens).is_err());
        bytes.clear();
        snapshot
            .stream()
            .await
            .unwrap()
            .read_to_end(&mut bytes)
            .await
            .unwrap();
        assert_eq!(bytes, b"original bytes");
    }
    #[tokio::test]
    async fn identical_snapshot_identity_survives_reselection_but_detects_name_kind_and_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("synthetic.txt");
        std::fs::write(&path, b"first").unwrap();
        let store = Uploads::default();
        let owner = Owner {
            account: "demo".into(),
            target: 1.into(),
        };
        let a = store
            .begin(owner.clone(), "1".into())
            .unwrap()
            .load(vec![path.clone()], UploadKind::File)
            .await
            .unwrap();
        let b = store
            .begin(owner.clone(), "2".into())
            .unwrap()
            .load(vec![path.clone()], UploadKind::File)
            .await
            .unwrap();
        assert_eq!(a[0].identity, b[0].identity);
        assert_ne!(a[0].token, b[0].token);
        let photo = store
            .begin(owner.clone(), "3".into())
            .unwrap()
            .load(vec![path.clone()], UploadKind::Photo)
            .await
            .unwrap();
        assert_ne!(a[0].identity, photo[0].identity);
        let renamed = directory.path().join("other-name.txt");
        std::fs::write(&renamed, b"first").unwrap();
        let renamed = store
            .begin(owner.clone(), "renamed".into())
            .unwrap()
            .load(vec![renamed], UploadKind::File)
            .await
            .unwrap();
        assert_ne!(a[0].identity, renamed[0].identity);
        std::fs::write(&path, b"other").unwrap();
        let changed = store
            .begin(owner, "4".into())
            .unwrap()
            .load(vec![path], UploadKind::File)
            .await
            .unwrap();
        assert_ne!(a[0].identity, changed[0].identity);
    }

    #[tokio::test]
    async fn dropping_an_old_request_with_the_same_label_keeps_the_new_reservation() {
        let store = Uploads::default();
        let owner = Owner {
            account: "demo".into(),
            target: 1.into(),
        };
        let first = store.begin(owner.clone(), "same".into()).unwrap();
        let second = store.begin(owner.clone(), "same".into()).unwrap();
        drop(first);
        assert!(store.0.state.lock().unwrap().pending.contains_key(&owner));
        assert!(!second.cancelled.load(Ordering::Relaxed));
    }

    #[tokio::test]
    async fn capacity_is_checked_before_reading_an_oversized_sparse_file() {
        let file = tempfile::NamedTempFile::new().unwrap();
        file.as_file().set_len(MAX_BYTES + 1).unwrap();
        let store = Uploads::default();
        let owner = Owner {
            account: "demo".into(),
            target: 1.into(),
        };
        assert!(
            store
                .begin(owner, "quota".into())
                .unwrap()
                .load(vec![file.path().to_owned()], UploadKind::File)
                .await
                .is_err()
        );
        let state = store.0.state.lock().unwrap();
        assert!(state.entries.is_empty());
        assert!(state.pending.is_empty());
    }

    #[tokio::test]
    async fn cancellation_and_superseding_requests_do_not_publish_files() {
        let store = Uploads::default();
        let owner = Owner {
            account: "demo".into(),
            target: 1.into(),
        };
        let first = store.begin(owner.clone(), "1".into()).unwrap();
        let second = store.begin(owner.clone(), "2".into()).unwrap();
        assert!(first.cancelled.load(Ordering::Relaxed));
        store.cancel(&owner, "1");
        assert!(!second.cancelled.load(Ordering::Relaxed));
        store.cancel(&owner, "2");
        assert!(second.cancelled.load(Ordering::Relaxed));
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), b"synthetic").unwrap();
        assert!(
            second
                .load(vec![file.path().to_owned()], UploadKind::File)
                .await
                .is_err()
        );
        assert!(store.0.state.lock().unwrap().entries.is_empty());
    }
}
