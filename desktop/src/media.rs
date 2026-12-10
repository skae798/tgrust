use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{Context, Result, ensure};
use tgrust::model::{ChatImage, Conversation};
use tokio::sync::watch;

const MAX_REFERENCES: usize = 2048;
const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_ITEMS: usize = 16;
const SMALL_BYTES: usize = 8 * 1024 * 1024;
const SMALL_ITEMS: usize = 128;

#[cfg(test)]
mod spoilers;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    ChatAvatar,
    ChatPreview,
    Sender,
    Thumbnail,
    Concealed,
    Revealed,
    Preview,
    ProfilePhoto,
    ProfileAvatar,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Owner {
    pub account: String,
    pub connection: u64,
    pub target: Conversation,
    pub message: Option<i32>,
    pub role: Role,
}
struct Entry {
    token: String,
    owner: Owner,
    source: Option<ChatImage>,
    stopped: watch::Receiver<bool>,
    view_stopped: Option<watch::Receiver<bool>>,
    bytes: Option<Arc<Vec<u8>>>,
    allow_bytes: bool,
    gate: Arc<tokio::sync::Mutex<()>>,
}
impl Entry {
    fn live(&self) -> bool {
        !*self.stopped.borrow()
            && self
                .view_stopped
                .as_ref()
                .is_none_or(|stop| !*stop.borrow())
    }
}

pub struct Registered {
    pub image: ChatImage,
    pub owner: Owner,
    pub stopped: watch::Receiver<bool>,
    pub gate: Arc<tokio::sync::Mutex<()>>,
}

/// Bounded connection-owned image references and binary capabilities, never paths.
#[derive(Default, Clone)]
pub struct MediaStore {
    entries: Arc<Mutex<VecDeque<Entry>>>,
    versions: Arc<Mutex<Versions>>,
    sequence: Arc<AtomicU64>,
}
#[derive(Default)]
struct Versions {
    owners: VecDeque<(Owner, u64)>,
    floor: u64,
    accounts: VecDeque<(String, u64)>,
}

impl Versions {
    fn advance_account(&mut self, account: &str, epoch: u64) {
        if let Some(index) = self.accounts.iter().position(|(key, _)| key == account) {
            self.accounts.remove(index);
        }
        while self.accounts.len() >= 64 {
            if let Some((_, removed)) = self.accounts.pop_front() {
                self.floor = self.floor.max(removed);
            }
        }
        self.accounts.push_back((account.into(), epoch));
    }
}

impl MediaStore {
    pub fn next_epoch(&self) -> u64 {
        self.sequence.fetch_add(1, Ordering::Relaxed) + 1
    }
    fn version(&self, owner: &Owner, epoch: u64) -> Result<MutexGuard<'_, Versions>> {
        let mut canonical = owner.clone();
        if canonical.role == Role::ChatPreview {
            canonical.message = None;
        }
        let owner = &canonical;
        let mut versions = self.versions.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(
            epoch > versions.floor
                && versions
                    .accounts
                    .iter()
                    .find(|(account, _)| account == &owner.account)
                    .is_none_or(|(_, barrier)| epoch > *barrier),
            "Ответ изображения устарел"
        );
        if let Some(index) = versions.owners.iter().position(|(key, _)| key == owner) {
            ensure!(
                versions.owners[index].1 <= epoch,
                "Ответ изображения устарел"
            );
            versions.owners.remove(index);
        }
        while versions.owners.len() >= 4096 {
            if let Some((_, removed)) = versions.owners.pop_front() {
                versions.floor = versions.floor.max(removed);
            }
        }
        versions.owners.push_back((owner.clone(), epoch));
        Ok(versions)
    }
    pub fn project(
        &self,
        owner: Owner,
        source: Option<ChatImage>,
        stopped: watch::Receiver<bool>,
        epoch: u64,
    ) -> Result<Option<String>> {
        let _version = self.version(&owner, epoch)?;
        if let Some(source) = source {
            self.register(owner, source, stopped).map(Some)
        } else {
            self.clear_role(
                &owner.account,
                owner.connection,
                owner.target,
                if owner.role == Role::ChatPreview {
                    None
                } else {
                    owner.message
                },
                owner.role,
            );
            Ok(None)
        }
    }
    #[cfg(test)]
    pub fn reference(
        &self,
        owner: Owner,
        source: ChatImage,
        stopped: watch::Receiver<bool>,
    ) -> Result<String> {
        self.project(owner, Some(source), stopped, self.next_epoch())?
            .context("Нет изображения")
    }

    fn register(
        &self,
        owner: Owner,
        source: ChatImage,
        stopped: watch::Receiver<bool>,
    ) -> Result<String> {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        Self::register_in(&mut entries, owner, source, stopped)
    }
    fn register_in(
        entries: &mut VecDeque<Entry>,
        owner: Owner,
        source: ChatImage,
        stopped: watch::Receiver<bool>,
    ) -> Result<String> {
        ensure!(!*stopped.borrow(), "Соединение закрыто");
        if let Some(index) = entries.iter().position(|e| {
            e.owner == owner
                || (owner.role == Role::ChatPreview
                    && e.owner.role == Role::ChatPreview
                    && e.owner.account == owner.account
                    && e.owner.connection == owner.connection
                    && e.owner.target == owner.target)
        }) {
            let entry = entries.remove(index).expect("known index");
            if entry.source == Some(source) && entry.live() {
                let token = entry.token.clone();
                entries.push_back(entry);
                return Ok(token);
            }
        }
        let token = token()?;
        while entries.len() >= MAX_REFERENCES {
            entries.pop_front();
        }
        let gate = entries
            .iter()
            .find(|e| {
                e.owner.account == owner.account
                    && e.owner.connection == owner.connection
                    && e.source == Some(source)
            })
            .map(|e| e.gate.clone())
            .unwrap_or_default();
        let allow_bytes = !matches!(owner.role, Role::Concealed | Role::Revealed);
        entries.push_back(Entry {
            token: token.clone(),
            owner,
            gate,
            source: Some(source),
            stopped,
            view_stopped: None,
            bytes: None,
            allow_bytes,
        });
        Ok(token)
    }
    /// Model projection may retire a reveal, but can never authorize a new one.
    pub fn project_spoiler(
        &self,
        owner: Owner,
        source: Option<ChatImage>,
        thumbnail: Option<ChatImage>,
        stopped: watch::Receiver<bool>,
        epoch: u64,
    ) -> Result<Option<String>> {
        ensure!(owner.role == Role::Concealed, "Некорректный спойлер");
        ensure!(
            thumbnail.is_none_or(|image| Some(image) == source),
            "Вложение изменилось"
        );
        let _version = self.version(&owner, epoch)?;
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let revealed = Owner {
            role: Role::Revealed,
            ..owner.clone()
        };
        entries.retain(|e| e.owner != revealed || (source.is_some() && e.source == source));
        if let Some(entry) = entries.iter_mut().find(|e| e.owner == revealed) {
            image_access(entry, thumbnail.is_some())?;
        }
        if let Some(source) = source {
            Self::register_in(&mut entries, owner, source, stopped).map(Some)
        } else {
            entries.retain(|e| e.owner != owner);
            Ok(None)
        }
    }
    /// Validate the exact sealed capability and publish its reveal atomically.
    pub fn reveal(
        &self,
        owner: &Owner,
        reference: &str,
        expected: ChatImage,
        thumbnail: Option<ChatImage>,
    ) -> Result<Option<String>> {
        ensure!(owner.role == Role::Concealed, "Некорректный спойлер");
        ensure!(
            thumbnail.is_none_or(|image| image == expected),
            "Вложение изменилось"
        );
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let stopped = entries
            .iter()
            .find(|e| {
                e.token == reference && e.owner == *owner && e.source == Some(expected) && e.live()
            })
            .map(|e| e.stopped.clone())
            .context("Спойлер устарел. Обновите историю")?;
        let revealed = Owner {
            role: Role::Revealed,
            ..owner.clone()
        };
        let token = Self::register_in(&mut entries, revealed, expected, stopped)?;
        let entry = entries
            .iter_mut()
            .find(|e| e.token == token)
            .expect("registered reveal");
        image_access(entry, thumbnail.is_some())?;
        Ok(thumbnail.map(|_| entry.token.clone()))
    }
    /// Offer a late thumbnail only when this exact source already has consent.
    pub fn revealed_thumbnail(&self, owner: &Owner, source: Option<ChatImage>) -> Option<String> {
        if owner.role != Role::Concealed {
            return None;
        }
        let source = source?;
        let revealed = Owner {
            role: Role::Revealed,
            ..owner.clone()
        };
        self.entries
            .lock()
            .ok()?
            .iter()
            .find(|e| e.owner == revealed && e.source == Some(source) && e.allow_bytes && e.live())
            .map(|e| e.token.clone())
    }
    pub fn revoke_spoiler(&self, owner: &Owner, reference: &str) {
        if owner.role != Role::Concealed {
            return;
        }
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let Some(source) = entries
            .iter()
            .find(|e| e.token == reference && e.owner == *owner)
            .and_then(|e| e.source)
        else {
            return;
        };
        let revealed = Owner {
            role: Role::Revealed,
            ..owner.clone()
        };
        entries
            .retain(|e| e.token != reference && !(e.owner == revealed && e.source == Some(source)));
    }
    pub fn insert_at(
        &self,
        owner: Owner,
        bytes: Vec<u8>,
        stopped: watch::Receiver<bool>,
        epoch: u64,
    ) -> Result<String> {
        let _version = self.version(&owner, epoch)?;
        ensure!(
            bytes.len() <= MAX_BYTES / 2 && mime(&bytes).is_some(),
            "Предпросмотр недоступен"
        );
        ensure!(!*stopped.borrow(), "Соединение закрыто");
        let token = token()?;
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|e| e.owner != owner);
        while entries.len() >= MAX_REFERENCES {
            entries.pop_front();
        }
        let allow_bytes = !matches!(owner.role, Role::Concealed | Role::Revealed);
        entries.push_back(Entry {
            token: token.clone(),
            owner,
            source: None,
            gate: Arc::default(),
            stopped,
            view_stopped: None,
            bytes: Some(Arc::new(bytes)),
            allow_bytes,
        });
        trim(&mut entries);
        Ok(token)
    }
    pub fn scope(
        &self,
        account: &str,
        connection: u64,
        token: &str,
        stopped: watch::Receiver<bool>,
    ) -> Result<()> {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let entry = entries
            .iter_mut()
            .find(|entry| {
                entry.owner.account == account
                    && entry.owner.connection == connection
                    && entry.token == token
            })
            .context("Предпросмотр устарел")?;
        entry.view_stopped = Some(stopped);
        ensure!(entry.live(), "Окно предпросмотра закрыто");
        Ok(())
    }
    #[cfg(test)]
    pub fn insert(
        &self,
        owner: Owner,
        bytes: Vec<u8>,
        stopped: watch::Receiver<bool>,
    ) -> Result<String> {
        self.insert_at(owner, bytes, stopped, self.next_epoch())
    }
    pub fn revoke(&self, account: &str, connection: u64, token: &str) {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|e| {
                !(e.token == token
                    && e.owner.account == account
                    && e.owner.connection == connection)
            });
    }
    pub fn source(&self, account: &str, connection: u64, token: &str) -> Result<Registered> {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let entry = entries
            .iter()
            .find(|e| {
                e.token == token
                    && e.owner.account == account
                    && e.owner.connection == connection
                    && e.live()
            })
            .context("Изображение устарело")?;
        Ok(Registered {
            image: entry.source.context("Нет миниатюры")?,
            owner: entry.owner.clone(),
            stopped: entry.stopped.clone(),
            gate: entry.gate.clone(),
        })
    }
    pub fn copy_cached(&self, account: &str, connection: u64, token: &str) -> Result<bool> {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let index = entries
            .iter()
            .position(|e| {
                e.token == token
                    && e.owner.account == account
                    && e.owner.connection == connection
                    && e.live()
            })
            .context("Изображение устарело")?;
        let source = entries[index].source;
        ensure!(entries[index].allow_bytes, "Миниатюра недоступна");
        let cached = entries
            .iter()
            .find(|e| {
                e.owner.account == account
                    && e.owner.connection == connection
                    && e.source == source
                    && e.bytes.is_some()
                    && e.live()
            })
            .and_then(|e| e.bytes.clone());
        let ready = cached.is_some();
        entries[index].bytes = cached;
        trim(&mut entries);
        Ok(ready)
    }
    pub fn finish(
        &self,
        account: &str,
        connection: u64,
        token: &str,
        bytes: Vec<u8>,
    ) -> Result<()> {
        ensure!(
            bytes.len() <= 512 * 1024 && mime(&bytes).is_some(),
            "Формат миниатюры недоступен"
        );
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let entry = entries
            .iter_mut()
            .find(|e| {
                e.token == token
                    && e.owner.account == account
                    && e.owner.connection == connection
                    && e.live()
            })
            .context("Изображение устарело")?;
        ensure!(entry.allow_bytes, "Миниатюра недоступна");
        entry.bytes = Some(Arc::new(bytes));
        trim(&mut entries);
        Ok(())
    }
    pub fn get(&self, token: &str) -> Option<Arc<Vec<u8>>> {
        if token.len() != 48 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut entries = self.entries.lock().ok()?;
        let index = entries
            .iter()
            .position(|e| e.token == token && e.allow_bytes && e.live())?;
        let entry = entries.remove(index)?;
        let bytes = entry.bytes.clone();
        entries.push_back(entry);
        bytes
    }
    pub fn preview(&self, owner: &Owner, token: &str) -> Result<Arc<Vec<u8>>> {
        ensure!(owner.role == Role::Preview, "Нет открытого фото");
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|e| e.token == token && e.owner == *owner && e.live())
            .and_then(|e| e.bytes.clone())
            .context("Предпросмотр устарел. Откройте фото заново")
    }
    pub fn clear_role(
        &self,
        account: &str,
        connection: u64,
        target: Conversation,
        message: Option<i32>,
        role: Role,
    ) {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|e| {
                !(e.owner.account == account
                    && e.owner.connection == connection
                    && e.owner.target == target
                    && e.owner.role == role
                    && message.is_none_or(|m| e.owner.message == Some(m)))
            });
    }
    pub fn clear_account(&self, account: &str) {
        let mut barrier = self.versions.lock().unwrap_or_else(|e| e.into_inner());
        barrier.advance_account(account, self.next_epoch());

        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|e| e.owner.account != account);
    }
    pub fn clear_connection(&self, account: &str, connection: u64) {
        let mut barrier = self.versions.lock().unwrap_or_else(|e| e.into_inner());
        barrier.advance_account(account, self.next_epoch());

        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|e| e.owner.account != account || e.owner.connection != connection);
    }
    pub fn clear_target(&self, account: &str, target: Conversation, message: Option<i32>) {
        let mut barrier = self.versions.lock().unwrap_or_else(|e| e.into_inner());
        barrier.advance_account(account, self.next_epoch());

        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|e| {
                if e.owner.account != account || e.owner.target.chat != target.chat {
                    return true;
                }
                if e.owner.role == Role::ChatAvatar {
                    return true;
                }
                if e.owner.role == Role::ChatPreview {
                    return false;
                }
                !(target.topic.is_none_or(|t| e.owner.target.topic == Some(t))
                    && message.is_none_or(|m| e.owner.message == Some(m)))
            });
    }
}
fn token() -> Result<String> {
    let mut bytes = [0; 24];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("Нет источника случайных чисел"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
fn image_access(entry: &mut Entry, enabled: bool) -> Result<()> {
    if entry.allow_bytes != enabled {
        // Fail closed if entropy is unavailable; old URLs never regain access.
        entry.allow_bytes = false;
        entry.bytes = None;
        entry.token = token()?;
        entry.allow_bytes = enabled;
    }
    Ok(())
}
pub fn mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}
fn trim(entries: &mut VecDeque<Entry>) {
    for (large, max_items, max_bytes) in [
        (true, MAX_ITEMS, MAX_BYTES),
        (false, SMALL_ITEMS, SMALL_BYTES),
    ] {
        loop {
            let group = |e: &&Entry| (e.owner.role == Role::Preview) == large && e.bytes.is_some();
            let count = entries.iter().filter(group).count();
            let mut seen = HashSet::new();
            let size: usize = entries
                .iter()
                .filter(group)
                .filter_map(|e| e.bytes.as_ref())
                .filter(|b| seen.insert(Arc::as_ptr(b) as usize))
                .map(|b| b.len())
                .sum();
            if count <= max_items && size <= max_bytes {
                break;
            }
            let index = entries
                .iter()
                .position(|e| (e.owner.role == Role::Preview) == large && e.bytes.is_some())
                .expect("over budget");
            if large {
                entries.remove(index);
            } else {
                entries[index].bytes = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn owner(role: Role, id: i32) -> Owner {
        Owner {
            account: "fictional".into(),
            connection: 1,
            target: Conversation::from(14),
            message: Some(id),
            role,
        }
    }
    fn source(id: i32) -> ChatImage {
        ChatImage::attachment(
            14,
            id,
            tgrust::model::AttachmentThumbnail::Photo(i64::from(id)),
        )
    }
    fn png(size: usize) -> Vec<u8> {
        let mut bytes = vec![0; size.max(8)];
        bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        bytes
    }
    #[test]
    fn image_sources_are_owned_and_replaced_without_resurrecting_late_bytes() {
        let store = MediaStore::default();
        let (stop, live) = watch::channel(false);
        let old = store
            .reference(owner(Role::Thumbnail, 1), source(1), live.clone())
            .unwrap();
        assert!(store.source("another", 1, &old).is_err());
        assert!(store.source("fictional", 2, &old).is_err());
        store.finish("fictional", 1, &old, png(20)).unwrap();
        assert!(store.get(&old).is_some());
        let new = store
            .reference(owner(Role::Thumbnail, 1), source(2), live)
            .unwrap();
        assert_ne!(old, new);
        assert!(store.finish("fictional", 1, &old, png(20)).is_err());
        assert!(store.get(&old).is_none());
        store.finish("fictional", 1, &new, png(20)).unwrap();
        stop.send_replace(true);
        assert!(store.get(&new).is_none());
        assert!(store.source("fictional", 1, &new).is_err());
        assert!(store.finish("fictional", 1, &new, png(20)).is_err());
        assert!(store.get("../../etc/passwd").is_none());
    }
    #[test]
    fn thumbnail_eviction_does_not_discard_a_large_preview_and_deletion_is_scoped() {
        let store = MediaStore::default();
        let (_stop, live) = watch::channel(false);
        let preview = store
            .insert(owner(Role::Preview, 1), png(512 * 1024), live.clone())
            .unwrap();
        let first = store
            .reference(owner(Role::Thumbnail, 2), source(2), live.clone())
            .unwrap();
        store
            .finish("fictional", 1, &first, png(512 * 1024))
            .unwrap();
        for id in 3..=24 {
            let token = store
                .reference(owner(Role::Thumbnail, id), source(id), live.clone())
                .unwrap();
            store
                .finish("fictional", 1, &token, png(512 * 1024))
                .unwrap();
        }
        assert!(store.get(&preview).is_some());
        assert!(store.get(&first).is_none());
        assert!(store.source("fictional", 1, &first).is_ok()); // evicted bytes can be loaded again
        store.clear_target("another", 14_i64.into(), None);
        assert!(store.get(&preview).is_some());
        store.clear_target("fictional", 14_i64.into(), Some(1));
        assert!(store.get(&preview).is_none());
        assert!(store.finish("fictional", 1, &preview, png(20)).is_err());
        assert!(
            store
                .insert(owner(Role::Preview, 1), png(MAX_BYTES), live)
                .is_err()
        );
    }
    #[test]
    fn identical_sources_share_preparation_and_cached_bytes_but_retain_separate_owners() {
        let store = MediaStore::default();
        let (_stop, live) = watch::channel(false);
        let first = store
            .reference(owner(Role::Sender, 1), source(1), live.clone())
            .unwrap();
        let next = store
            .reference(owner(Role::Sender, 2), source(1), live)
            .unwrap();
        let a = store.source("fictional", 1, &first).unwrap();
        let b = store.source("fictional", 1, &next).unwrap();
        assert!(Arc::ptr_eq(&a.gate, &b.gate));
        store.finish("fictional", 1, &first, png(500)).unwrap();
        assert!(store.copy_cached("fictional", 1, &next).unwrap());
        assert!(Arc::ptr_eq(
            &store.get(&first).unwrap(),
            &store.get(&next).unwrap()
        ));
        store.clear_target("fictional", 14_i64.into(), Some(1));
        assert!(store.get(&first).is_none());
        assert!(store.get(&next).is_some());
    }
    #[test]
    fn old_history_cannot_replace_reveal_or_revoke_a_more_recent_projection() {
        let store = MediaStore::default();
        let (_stop, live) = watch::channel(false);
        let old = store.next_epoch();
        let new = store.next_epoch();
        let current = store
            .project(
                owner(Role::Thumbnail, 1),
                Some(source(2)),
                live.clone(),
                new,
            )
            .unwrap()
            .unwrap();
        store.finish("fictional", 1, &current, png(32)).unwrap();
        assert!(
            store
                .project(
                    owner(Role::Thumbnail, 1),
                    Some(source(1)),
                    live.clone(),
                    old
                )
                .is_err()
        );
        assert!(
            store
                .project(owner(Role::Thumbnail, 1), None, live.clone(), old)
                .is_err()
        );
        store.revoke("fictional", 1, "already-retired-token");
        assert!(store.get(&current).is_some());
        let hidden = store.next_epoch();
        store
            .project(owner(Role::Thumbnail, 1), None, live.clone(), hidden)
            .unwrap();
        assert!(store.get(&current).is_none());
        assert!(
            store
                .project(
                    owner(Role::Thumbnail, 1),
                    Some(source(2)),
                    live.clone(),
                    new
                )
                .is_err()
        );
        let a = store.next_epoch();
        let b = store.next_epoch();
        store
            .project(
                owner(Role::ChatPreview, 2),
                Some(source(2)),
                live.clone(),
                b,
            )
            .unwrap();
        assert!(
            store
                .project(
                    owner(Role::ChatPreview, 1),
                    Some(source(1)),
                    live.clone(),
                    a
                )
                .is_err()
        );
        store.clear_target("fictional", 14_i64.into(), None);
        assert!(
            store
                .project(
                    owner(Role::Thumbnail, 999),
                    Some(source(999)),
                    live.clone(),
                    a
                )
                .is_err()
        );
        assert!(
            store
                .insert_at(owner(Role::Preview, 999), png(20), live, a)
                .is_err()
        );
    }
    #[test]
    fn one_account_retirement_cannot_reject_another_accounts_pending_projection() {
        let store = MediaStore::default();
        let (_stop, live) = watch::channel(false);
        let before = store.next_epoch();
        let mut other = owner(Role::Thumbnail, 9);
        other.account = "other".into();
        store.clear_account("fictional");
        let reference = store
            .project(other, Some(source(9)), live.clone(), before)
            .unwrap()
            .unwrap();
        store.finish("other", 1, &reference, png(20)).unwrap();
        assert!(store.get(&reference).is_some());
        assert!(
            store
                .project(owner(Role::Thumbnail, 9), Some(source(9)), live, before)
                .is_err()
        );
    }
    #[test]
    fn reference_capacity_and_authentication_clear_preserve_other_accounts() {
        let store = MediaStore::default();
        let (_stop, live) = watch::channel(false);
        let first = store
            .reference(owner(Role::Thumbnail, 1), source(1), live.clone())
            .unwrap();
        for id in 2..=MAX_REFERENCES as i32 + 1 {
            store
                .reference(owner(Role::Thumbnail, id), source(id), live.clone())
                .unwrap();
        }
        assert!(store.source("fictional", 1, &first).is_err());
        let mut other = owner(Role::Thumbnail, 3);
        other.account = "other".into();
        let token = store.reference(other, source(3), live).unwrap();
        store.clear_connection("fictional", 1);
        assert!(store.source("other", 1, &token).is_ok());
        store.clear_account("other");
        assert!(store.source("other", 1, &token).is_err());
        assert!(mime(b"<svg onload='fictional'/>").is_none());
    }
}
