use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use anyhow::{Context, Result, ensure};
use tgrust::{
    demo, launch, model, storage,
    telegram::{LoginStep, Telegram},
};
use tokio::io::AsyncReadExt;
use tokio::sync::{Mutex, OnceCell, Semaphore, broadcast, watch};
use tokio::task::JoinHandle;

use crate::api::{self, CoreEvent};
use crate::media::MediaStore;

mod actions;

type Slot = Arc<OnceCell<Arc<Session>>>;

pub struct Service {
    pub demo: bool,
    sessions: Mutex<HashMap<String, Slot>>,
    pub events: broadcast::Sender<CoreEvent>,
    pub media: MediaStore,
    pub uploads: crate::uploads::Uploads,
    // Bound aggregate network/IPC work; reject overload instead of queuing bodies.
    pub slots: Semaphore,
}

enum Backend {
    Telegram(Arc<Telegram>),
    Demo(Box<Mutex<Demo>>),
}

struct Demo {
    history: HashMap<i64, BTreeMap<i32, model::Message>>,
    sent: HashMap<(i64, i64), model::Message>,
    next: i32,
    attachments: BTreeMap<i32, (i64, model::Upload)>,
    deleted: HashSet<(i64, i32)>,
}

pub struct Session {
    backend: Backend,
    started: AtomicBool,
    stop: watch::Sender<bool>,
    tasks: StdMutex<Vec<JoinHandle<()>>>,
    // Same account sends are bounded and retries with the same random_id serialized.
    send: Mutex<()>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop.send_replace(true);
        for task in self.tasks.get_mut().unwrap_or_else(|e| e.into_inner()) {
            task.abort();
        }
    }
}

impl Service {
    pub fn new(demo: bool) -> Self {
        Self {
            demo,
            sessions: Mutex::default(),
            events: broadcast::channel(64).0,
            media: MediaStore::default(),
            uploads: crate::uploads::Uploads::default(),
            slots: Semaphore::new(16),
        }
    }

    pub async fn startup(&self) -> Result<api::Response> {
        if self.demo {
            return Ok(api::Response::Startup {
                demo: true,
                accounts: vec![
                    api::Account {
                        key: "demo".into(),
                        label: "Демо · Алексей".into(),
                    },
                    api::Account {
                        key: "demo-work".into(),
                        label: "Демо · Работа".into(),
                    },
                ],
                auto_connect: Some("demo".into()),
                has_credentials: false,
            });
        }
        tokio::task::spawn_blocking(|| {
            let profiles = storage::saved_accounts()?;
            let auto_connect = launch::automatic_account(&profiles).map(model::AccountProfile::key);
            let accounts = profiles
                .into_iter()
                .map(|profile| {
                    let label = storage::account_identity(&profile)
                        .map(|identity| identity.name)
                        .unwrap_or_else(|| profile.label());
                    api::Account {
                        key: profile.key(),
                        label,
                    }
                })
                .collect();
            Ok(api::Response::Startup {
                demo: false,
                accounts,
                auto_connect,
                has_credentials: launch::application_credentials().ok().flatten().is_some(),
            })
        })
        .await?
    }

    pub async fn connect(&self, key: &str) -> Result<api::Response> {
        let session = self.session(key, true).await?;
        let step = session.step().await;
        if step == LoginStep::Authorized {
            session.start(key.to_owned(), self.events.clone());
        }
        Ok(api::Response::Connection {
            account: key.into(),
            step: step.into(),
        })
    }

    async fn session(&self, key: &str, connect: bool) -> Result<Arc<Session>> {
        ensure!(key.len() <= 64, "Некорректный аккаунт");
        ensure!(
            if self.demo {
                matches!(key, "demo" | "demo-work")
            } else {
                model::AccountProfile::parse(key).is_some()
            },
            "Некорректный аккаунт"
        );
        let slot = {
            let mut sessions = self.sessions.lock().await;
            if !sessions.contains_key(key) {
                ensure!(
                    connect && sessions.len() < 8,
                    "Аккаунт не подключён или достигнут лимит окон"
                );
                sessions.insert(key.to_owned(), Arc::new(OnceCell::new()));
            }
            sessions[key].clone()
        };
        if !connect {
            return slot.get().cloned().context("Аккаунт ещё не подключён");
        }
        let session = slot
            .get_or_try_init(|| async {
                let backend = if self.demo {
                    ensure!(
                        matches!(key, "demo" | "demo-work"),
                        "Неизвестный демоаккаунт"
                    );
                    let history = demo::chats()
                        .iter()
                        .map(|chat| {
                            (
                                chat.id,
                                demo::history(chat.id)
                                    .into_iter()
                                    .map(|message| (message.id, message))
                                    .collect(),
                            )
                        })
                        .collect();
                    Backend::Demo(Box::new(Mutex::new(Demo {
                        history,
                        sent: HashMap::new(),
                        next: 10_000,
                        attachments: BTreeMap::new(),
                        deleted: HashSet::new(),
                    })))
                } else {
                    let profile =
                        model::AccountProfile::parse(key).context("Некорректный аккаунт")?;
                    let id = profile.api_id;
                    let hash = tokio::task::spawn_blocking(move || -> Result<_> {
                        Ok(launch::application_credentials()
                            .ok()
                            .flatten()
                            .filter(|(api_id, _)| *api_id == id)
                            .map(|(_, hash)| hash))
                    })
                    .await??;
                    Backend::Telegram(Telegram::connect(profile, hash).await?.0)
                };
                Ok::<_, anyhow::Error>(Arc::new(Session {
                    backend,
                    started: AtomicBool::new(false),
                    stop: watch::channel(false).0,
                    tasks: StdMutex::default(),
                    send: Mutex::new(()),
                }))
            })
            .await?;
        Ok(session.clone())
    }

    pub async fn add_account(&self) -> Result<api::Response> {
        ensure!(!self.demo, "Демонстрационный режим");
        let open: Vec<_> = self
            .sessions
            .lock()
            .await
            .keys()
            .filter_map(|key| model::AccountProfile::parse(key))
            .collect();
        let profile = tokio::task::spawn_blocking(move || -> Result<_> {
            let (id, _) = launch::application_credentials()?
                .context("Сначала сохраните ключи приложения Telegram")?;
            let mut profiles = storage::saved_accounts()?;
            profiles.extend(open);
            launch::next_profile(id, &profiles)
        })
        .await??;
        self.connect(&profile.key()).await
    }

    pub async fn login(&self, key: &str, value: String) -> Result<api::Response> {
        ensure!(value.len() <= 4096, "Слишком длинное значение");
        let session = self.session(key, false).await?;
        let step = match &session.backend {
            Backend::Telegram(client) => client.login(&value).await?,
            Backend::Demo(_) => LoginStep::Authorized,
        };
        if step == LoginStep::Authorized {
            session.start(key.into(), self.events.clone());
        }
        Ok(api::Response::Connection {
            account: key.into(),
            step: step.into(),
        })
    }

    pub async fn restart_login(&self, key: &str) -> Result<api::Response> {
        let session = self.session(key, false).await?;
        if let Backend::Telegram(client) = &session.backend {
            client.restart_login().await;
        }
        Ok(api::Response::Connection {
            account: key.into(),
            step: session.step().await.into(),
        })
    }

    pub async fn chats(&self, key: &str) -> Result<api::Response> {
        let session = self.authorized(key).await?;
        let chats = match &session.backend {
            Backend::Telegram(client) => client.chats().await?,
            Backend::Demo(_) => demo::chats(),
        };
        Ok(api::Response::Chats {
            account: key.into(),
            chats: chats.into_iter().map(Into::into).collect(),
        })
    }

    async fn authorized(&self, key: &str) -> Result<Arc<Session>> {
        let session = self.session(key, false).await?;
        ensure!(
            session.step().await == LoginStep::Authorized,
            "Сначала войдите в аккаунт"
        );
        Ok(session)
    }

    pub async fn history(
        &self,
        key: &str,
        chat: i64,
        before: Option<i32>,
    ) -> Result<api::Response> {
        let session = self.authorized(key).await?;
        let (messages, has_older, revision) = match &session.backend {
            Backend::Telegram(client) => {
                let revision = client.changes().borrow().revision;
                let (messages, older) = client.history(chat, before).await?;
                (messages, older, revision.to_string())
            }
            Backend::Demo(demo) => {
                let mut demo = demo.lock().await;
                let history = demo.history.entry(chat).or_default();
                let end = before.unwrap_or(i32::MAX);
                let messages: Vec<_> = history
                    .range(..end)
                    .rev()
                    .take(model::HISTORY_PAGE_SIZE + 1)
                    .map(|(_, message)| message.clone())
                    .collect();
                let older = messages.len() > model::HISTORY_PAGE_SIZE;
                let mut messages: Vec<_> = messages
                    .into_iter()
                    .take(model::HISTORY_PAGE_SIZE)
                    .collect();
                messages.reverse();
                (messages, older, "0".into())
            }
        };
        Ok(api::Response::History {
            account: key.into(),
            chat: chat.to_string(),
            messages: messages.into_iter().map(Into::into).collect(),
            has_older,
            revision,
        })
    }

    pub async fn upload_owner(&self, key: &str, chat: i64) -> Result<crate::uploads::Owner> {
        self.authorized(key).await?;
        Ok(crate::uploads::Owner {
            account: key.into(),
            chat,
        })
    }

    pub async fn send(
        &self,
        key: &str,
        chat: i64,
        submission: api::Submission,
    ) -> Result<api::Response> {
        let api::Submission {
            text,
            spans,
            nonces,
            uploads: tokens,
            reply_to,
        } = submission;
        let text: model::FormattedText = api::FormattedText { text, spans }.try_into()?;
        ensure!(
            !text.text.trim().is_empty() || !tokens.is_empty(),
            "Введите сообщение или выберите вложение"
        );
        let session = self.authorized(key).await?;
        let owner = crate::uploads::Owner {
            account: key.into(),
            chat,
        };
        let uploads = self.uploads.get(&owner, &tokens)?;
        ensure!(
            nonces.len() == uploads.len().max(1),
            "Не совпадают идентификаторы сообщений"
        );
        let random_ids: Vec<i64> = nonces
            .iter()
            .map(|nonce| {
                nonce
                    .parse()
                    .ok()
                    .filter(|id: &i64| *id != 0 && id.to_string() == *nonce)
                    .context("Некорректный идентификатор отправки")
            })
            .collect::<Result<_>>()?;
        ensure!(
            random_ids
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len()
                == random_ids.len(),
            "Повтор идентификатора в альбоме"
        );
        let _sending = session.send.lock().await;
        if let Some(id) = reply_to {
            ensure!(id > 0, "Некорректный источник ответа");
        }
        let messages = match &session.backend {
            Backend::Telegram(client) => {
                client
                    .send(model::OutgoingMessage {
                        target: model::Conversation { chat, topic: None },
                        text,
                        uploads,
                        reply_to,
                        random_ids,
                    })
                    .await?
            }
            Backend::Demo(demo) => {
                let mut demo = demo.lock().await;
                if let Some(id) = reply_to
                    && random_ids
                        .iter()
                        .any(|nonce| !demo.sent.contains_key(&(chat, *nonce)))
                {
                    ensure!(
                        demo.history
                            .get(&chat)
                            .and_then(|history| history.get(&id))
                            .is_some_and(|message| message.can_reply),
                        "На это сообщение нельзя ответить"
                    );
                }
                let album = (uploads.len() > 1).then_some(i64::from(demo.next + 1));
                let mut messages = Vec::with_capacity(random_ids.len());
                for (index, random_id) in random_ids.into_iter().enumerate() {
                    let message = if let Some(message) = demo.sent.get(&(chat, random_id)) {
                        message.clone()
                    } else {
                        demo.next += 1;
                        let mut message = tgrust::demo::history(2).remove(0);
                        message.id = demo.next;
                        message.text = if index == 0 {
                            text.text.clone()
                        } else {
                            String::new()
                        };
                        message.attachment = None;
                        message.styles = if index == 0 {
                            text.spans.clone()
                        } else {
                            Vec::new()
                        };
                        message.links.clear();
                        message.timestamp = tgrust::demo::now();
                        message.reply_to = reply_to.filter(|_| index == 0);
                        message.album = album;
                        if let Some(upload) = uploads.get(index) {
                            message.attachment = Some(upload.name.clone());
                            message.photo_preview = upload.kind == model::UploadKind::Photo;
                            message.can_edit = false;
                            demo.attachments.insert(message.id, (chat, upload.clone()));
                        }
                        demo.history
                            .entry(chat)
                            .or_default()
                            .insert(message.id, message.clone());
                        demo.sent.insert((chat, random_id), message.clone());
                        message
                    };
                    messages.push(message);
                }
                // A demo simulates server files with local snapshots, bounded separately from drafts.
                while demo.attachments.len() > 32
                    || demo
                        .attachments
                        .values()
                        .map(|(_, file)| file.size() as u64)
                        .sum::<u64>()
                        > 4 * 1024_u64.pow(3)
                {
                    if let Some((id, (chat, _))) = demo.attachments.pop_first()
                        && let Some(message) = demo
                            .history
                            .get_mut(&chat)
                            .and_then(|messages| messages.get_mut(&id))
                    {
                        message.attachment = None;
                        message.photo_preview = false;
                    }
                }
                messages
            }
        };
        Ok(api::Response::Sent {
            account: key.into(),
            chat: chat.to_string(),
            messages: messages.into_iter().map(Into::into).collect(),
        })
    }

    pub async fn attachment_name(&self, key: &str, chat: i64, id: i32) -> Result<String> {
        // Check the model before opening a native picker, then Telegram checks again at save time.
        let message = self.message(key, chat, id).await?;
        message
            .attachment
            .context("В сообщении нет доступного вложения")
    }

    async fn message(&self, key: &str, chat: i64, id: i32) -> Result<model::Message> {
        let session = self.authorized(key).await?;
        match &session.backend {
            Backend::Telegram(client) => client
                .history_around(chat, id)
                .await?
                .0
                .into_iter()
                .find(|message| message.id == id),
            Backend::Demo(demo) => demo
                .lock()
                .await
                .history
                .get(&chat)
                .and_then(|history| history.get(&id))
                .cloned(),
        }
        .context("Сообщение больше недоступно")
    }

    pub async fn save(
        &self,
        key: &str,
        chat: i64,
        id: i32,
        path: std::path::PathBuf,
    ) -> Result<()> {
        let session = self.authorized(key).await?;
        match &session.backend {
            Backend::Telegram(client) => client.save(chat, id, path).await,
            Backend::Demo(demo) => {
                let selected = demo
                    .lock()
                    .await
                    .attachments
                    .get(&id)
                    .filter(|(owner, _)| *owner == chat)
                    .map(|(_, upload)| upload.clone());
                let mut output = storage::PendingSave::new(path)?;
                if let Some(upload) = selected {
                    let mut input = upload.stream().await?;
                    let mut buffer = vec![0; 64 * 1024];
                    loop {
                        let read = input.read(&mut buffer).await?;
                        if read == 0 {
                            break;
                        }
                        output.write(&buffer[..read]).await?;
                    }
                    output.finish(Some(upload.size())).await
                } else {
                    let name = self.attachment_name(key, chat, id).await?;
                    let bytes = demo_attachment(&name).context("Демо-вложение недоступно")?;
                    output.write(&bytes).await?;
                    output.finish(Some(bytes.len())).await
                }
            }
        }
    }

    pub async fn preview(&self, key: &str, chat: i64, id: i32) -> Result<api::Response> {
        let message = self.message(key, chat, id).await?;
        ensure!(
            !message.ephemeral && message.photo_preview,
            "Предпросмотр недоступен"
        );
        let session = self.authorized(key).await?;
        let bytes = match &session.backend {
            Backend::Telegram(client) => client.photo_preview(chat, id).await?,
            Backend::Demo(demo) => {
                let selected = demo
                    .lock()
                    .await
                    .attachments
                    .get(&id)
                    .filter(|(owner, _)| *owner == chat)
                    .map(|(_, upload)| upload.clone());
                if let Some(upload) = selected {
                    ensure!(
                        upload.size() <= 20 * 1024 * 1024,
                        "Демопредпросмотр доступен для фото до 20 МиБ"
                    );
                    let mut bytes = Vec::new();
                    upload
                        .stream()
                        .await?
                        .take(20 * 1024 * 1024 + 1)
                        .read_to_end(&mut bytes)
                        .await?;
                    tokio::task::spawn_blocking(move || {
                        tgrust::poll_photo::prepare(upload.name.clone(), bytes)
                            .map(|photo| photo.bytes().to_vec())
                    })
                    .await??
                } else {
                    demo_attachment("demo-photo.png").context("Нет демофото")?
                }
            }
        };
        let token = self.media.insert(bytes)?;
        Ok(api::Response::Preview { token })
    }
}

impl Session {
    async fn step(&self) -> LoginStep {
        match &self.backend {
            Backend::Telegram(client) => client.login_step().await,
            Backend::Demo(_) => LoginStep::Authorized,
        }
    }

    fn start(&self, account: String, events: broadcast::Sender<CoreEvent>) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Backend::Telegram(client) = &self.backend {
            let mut changes = client.changes();
            let mut stop = self.stop.subscribe();
            let event_account = account.clone();
            let updates = tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = stop.changed() => break,
                        changed = changes.changed() => {
                            if changed.is_err() { break; }
                            let status = *changes.borrow_and_update();
                            let _ = events.send(CoreEvent { account: event_account.clone(), revision: status.revision.to_string(), reconnecting: status.reconnecting, error: None });
                        }
                    }
                }
            });
            let client = client.clone();
            let stop = self.stop.subscribe();
            let listener = tokio::spawn(async move {
                let _ = tgrust::updates::run(client, stop).await;
            });
            self.tasks
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .extend([updates, listener]);
        }
    }
}

fn demo_attachment(name: &str) -> Option<Vec<u8>> {
    match name {
        demo::FILE_NAME => Some(demo::FILE_CONTENT.as_bytes().to_vec()),
        "demo-photo.png" => Some(include_bytes!("../../data/demo-sticker.png").to_vec()),
        "demo-audio.wav" => Some(include_bytes!("../../data/demo-audio.wav").to_vec()),
        "demo-video.webm" => Some(include_bytes!("../../data/demo-video.webm").to_vec()),
        "demo-voice.ogg" => Some(include_bytes!("../../data/demo-voice.ogg").to_vec()),
        name if name.starts_with("sticker-") && name.ends_with(".webp") => {
            Some(include_bytes!("../../data/demo-sticker.webp").to_vec())
        }
        name if name.starts_with("sticker-") && name.ends_with(".webm") => {
            Some(include_bytes!("../../data/demo-sticker-video.webm").to_vec())
        }
        name if name.starts_with("sticker-") && name.ends_with(".tgs") => {
            Some(include_bytes!("../../data/demo-sticker.tgs").to_vec())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn demo_save_preserves_existing_files_and_cleans_partial_downloads() {
        let service = Service::new(true);
        service.connect("demo").await.unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("chosen-local-name.txt");
        service.save("demo", 1, 83, path.clone()).await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), demo::FILE_CONTENT.as_bytes());
        assert!(service.save("demo", 1, 83, path.clone()).await.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), demo::FILE_CONTENT.as_bytes());
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn album_uses_immutable_bytes_first_caption_and_stable_message_ids() {
        let service = Service::new(true);
        service.connect("demo").await.unwrap();
        service.connect("demo-work").await.unwrap();
        let directory = tempfile::tempdir().unwrap();
        let a = directory.path().join("synthetic-a.txt");
        let b = directory.path().join("synthetic-b.txt");
        std::fs::write(&a, b"immutable A").unwrap();
        std::fs::write(&b, b"immutable B").unwrap();
        let owner = service.upload_owner("demo", 1).await.unwrap();
        let files = service
            .uploads
            .begin(owner.clone(), "album-1".into())
            .unwrap()
            .load(vec![a.clone(), b.clone()], api::UploadKind::File)
            .await
            .unwrap();
        let submission = api::Submission {
            text: "Synthetic caption".into(),
            spans: Vec::new(),
            nonces: vec!["420".into(), "421".into()],
            uploads: files.iter().map(|file| file.token.clone()).collect(),
            reply_to: None,
        };
        assert!(
            service
                .send("demo-work", 1, submission.clone())
                .await
                .is_err()
        );
        let api::Response::Sent { messages, .. } =
            service.send("demo", 1, submission.clone()).await.unwrap()
        else {
            panic!()
        };
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].text, "Synthetic caption");
        assert!(messages[1].text.is_empty());
        assert!(messages[0].album.is_some());
        assert_eq!(messages[0].album, messages[1].album);
        let api::Response::Sent {
            messages: repeated, ..
        } = service.send("demo", 1, submission.clone()).await.unwrap()
        else {
            panic!()
        };
        assert_eq!(
            messages.iter().map(|m| m.id).collect::<Vec<_>>(),
            repeated.iter().map(|m| m.id).collect::<Vec<_>>()
        );
        std::fs::write(a, b"changed").unwrap();
        std::fs::remove_file(b).unwrap();
        service
            .uploads
            .release(&owner, &submission.uploads)
            .unwrap();
        let output = directory.path().join("chosen-copy.txt");
        service
            .save("demo", 1, messages[0].id, output.clone())
            .await
            .unwrap();
        assert_eq!(std::fs::read(output).unwrap(), b"immutable A");
    }

    #[tokio::test]
    async fn demo_accounts_restore_and_sends_remain_scoped_and_idempotent() {
        let service = Service::new(true);
        assert!(matches!(
            service.startup().await.unwrap(),
            api::Response::Startup {
                auto_connect: Some(_),
                ..
            }
        ));
        let (a, b) = tokio::join!(service.connect("demo"), service.connect("demo"));
        a.unwrap();
        b.unwrap();
        service.connect("demo-work").await.unwrap();
        assert_eq!(service.sessions.lock().await.len(), 2);
        let first = service
            .send(
                "demo",
                1,
                api::Submission {
                    text: "Synthetic only".into(),
                    spans: Vec::new(),
                    nonces: vec!["42".into()],
                    uploads: Vec::new(),
                    reply_to: None,
                },
            )
            .await
            .unwrap();
        let second = service
            .send(
                "demo",
                1,
                api::Submission {
                    text: "Synthetic only".into(),
                    spans: Vec::new(),
                    nonces: vec!["42".into()],
                    uploads: Vec::new(),
                    reply_to: None,
                },
            )
            .await
            .unwrap();
        let api::Response::Sent {
            messages: first, ..
        } = first
        else {
            panic!()
        };
        let api::Response::Sent {
            messages: second, ..
        } = second
        else {
            panic!()
        };
        assert_eq!(first[0].id, second[0].id);
        let api::Response::History {
            account,
            chat,
            messages,
            ..
        } = service.history("demo-work", 1, None).await.unwrap()
        else {
            panic!()
        };
        assert_eq!((account.as_str(), chat.as_str()), ("demo-work", "1"));
        assert!(
            !messages
                .iter()
                .any(|message| message.text == "Synthetic only")
        );
        let api::Response::History { messages, .. } =
            service.history("demo", 1, None).await.unwrap()
        else {
            panic!()
        };
        assert_eq!(
            messages
                .iter()
                .filter(|message| message.text == "Synthetic only")
                .count(),
            1
        );
    }
}
