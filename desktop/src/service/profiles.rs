use super::*;
use crate::media::{Owner, Role};

mod own;
pub(super) type OwnReads = Reads<own::Editing>;

pub(super) struct Reads<T = api::PeerProfile>(StdMutex<Reading<T>>);
struct Reading<T> {
    scope: u64,
    latest: u64,
    active: Option<Arc<Read<T>>>,
}
impl<T> Default for Reads<T> {
    fn default() -> Self {
        Self(StdMutex::new(Reading {
            scope: 0,
            latest: 0,
            active: None,
        }))
    }
}
struct Read<T> {
    scope: u64,
    request: u64,
    source: Option<api::ProfileSource>,
    value: Mutex<Option<T>>,
    stop: watch::Sender<bool>,
}
impl<T> Reads<T> {
    fn advance(state: &mut Reading<T>, scope: u64) -> Result<()> {
        ensure!(scope >= state.scope, "Профиль уже закрыт");
        if scope > state.scope {
            if let Some(old) = state.active.take() {
                old.stop.send_replace(true);
            }
            state.scope = scope;
            state.latest = 0;
        }
        Ok(())
    }
    fn begin(
        &self,
        scope: u64,
        request: u64,
        source: Option<api::ProfileSource>,
    ) -> Result<Arc<Read<T>>> {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        Self::advance(&mut state, scope)?;
        ensure!(request >= state.latest, "Профиль уже заменён");
        if request == state.latest {
            let active = state.active.as_ref().context("Профиль закрыт")?;
            ensure!(active.source == source, "Источник профиля изменён");
            return Ok(active.clone());
        }
        if let Some(old) = state.active.take() {
            old.stop.send_replace(true);
        }
        let read = Arc::new(Read {
            scope,
            request,
            source,
            value: Mutex::new(None),
            stop: watch::channel(false).0,
        });
        state.latest = request;
        state.active = Some(read.clone());
        Ok(read)
    }
    fn cancel(&self, scope: u64, request: u64) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if Self::advance(&mut state, scope).is_err() || request < state.latest {
            return;
        }
        state.latest = request;
        if let Some(old) = state.active.take() {
            old.stop.send_replace(true);
        }
    }
    pub(super) fn clear(&self) {
        if let Some(old) = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active
            .take()
        {
            old.stop.send_replace(true);
        }
    }
}
impl<T> Reads<T> {
    fn current(&self, scope: u64, request: u64) -> Result<Arc<Read<T>>> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active
            .as_ref()
            .filter(|active| active.scope == scope && active.request == request)
            .cloned()
            .context("Окно профиля закрыто")
    }
}
/// Only a field of the currently displayed native profile can reach the clipboard.
pub(crate) struct TextCopy {
    pub value: String,
    pub stopped: watch::Receiver<bool>,
    pub disconnected: watch::Receiver<bool>,
}
impl<T> Read<T> {
    async fn run<R>(
        &self,
        session: &Session,
        work: impl std::future::Future<Output = Result<R>>,
    ) -> Result<R> {
        let mut cancelled = self.stop.subscribe();
        let mut disconnected = session.stop.subscribe();
        ensure!(
            !*cancelled.borrow() && !*disconnected.borrow(),
            "Профиль закрыт"
        );
        tokio::select! {
            biased;
            _=cancelled.wait_for(|stop|*stop)=>anyhow::bail!("Загрузка профиля отменена"),
            _=disconnected.wait_for(|stop|*stop)=>anyhow::bail!("Соединение закрыто"),
            result=work=>result,
        }
    }
}
fn attempt(value: &str) -> Result<u64> {
    value
        .parse::<u64>()
        .ok()
        .filter(|id| *id > 0 && id.to_string() == value)
        .context("Некорректная загрузка профиля")
}
fn peer(value: &str) -> Result<i64> {
    let target: model::Conversation = api::Conversation {
        chat: value.into(),
        topic: None,
    }
    .try_into()?;
    Ok(target.chat)
}
fn validate_source(source: &api::ProfileSource) -> Result<()> {
    match source {
        api::ProfileSource::Own => {}
        api::ProfileSource::Peer { peer: id } => {
            peer(id)?;
        }
        api::ProfileSource::Sender {
            target,
            message,
            peer: id,
        } => {
            let _: model::Conversation = target.clone().try_into()?;
            ensure!(*message > 0 && peer(id)? > 0, "Некорректный отправитель");
        }
    }
    Ok(())
}
impl Service {
    async fn read_peer_profile(
        &self,
        session: &Session,
        source: &api::ProfileSource,
    ) -> Result<model::PeerProfile> {
        match &session.backend {
            Backend::Telegram(client) => match source {
                api::ProfileSource::Peer { peer: id } => client.peer_profile(peer(id)?).await,
                api::ProfileSource::Own => {
                    let id = match client
                        .self_id()
                        .await?
                        .and_then(|id| id.bot_api_dialog_id())
                    {
                        Some(id) => id,
                        None => client.own_profile().await?.id,
                    };
                    client.peer_profile(id).await
                }
                api::ProfileSource::Sender {
                    target,
                    message,
                    peer: id,
                } => {
                    let target: model::Conversation = target.clone().try_into()?;
                    let id = peer(id)?;
                    ensure!(id > 0 && *message > 0, "Некорректный отправитель");
                    client.message_sender_profile(target, *message, id).await
                }
            },
            Backend::Demo(demo) => {
                let demo = demo.lock().await;
                let id = match source {
                    api::ProfileSource::Peer { peer: id } => peer(id)?,
                    api::ProfileSource::Own => 2,
                    api::ProfileSource::Sender {
                        target,
                        message,
                        peer: id,
                    } => {
                        let target: model::Conversation = target.clone().try_into()?;
                        let id = peer(id)?;
                        ensure!(id > 0 && *message > 0, "Некорректный отправитель");
                        let original = demo
                            .history
                            .get(&target.chat)
                            .and_then(|history| history.get(message))
                            .cloned()
                            .context("Сообщение больше недоступно")?;
                        let original = scoped_message(original, target)?;
                        ensure!(original.sender_peer == Some(id), "Отправитель изменился");
                        id
                    }
                };
                let mut profile = demo
                    .profile_overrides
                    .get(&id)
                    .cloned()
                    .or_else(|| demo::peer_profile(id))
                    .context("Профиль больше недоступен")?;
                if id == demo.own_profile.id {
                    profile.title = demo.own_profile.details.display_name();
                    profile.about = demo.own_profile.details.about.clone();
                    profile.usernames = if demo.own_profile.username.is_empty() {
                        Vec::new()
                    } else {
                        vec![format!("@{}", demo.own_profile.username)]
                    };
                    profile.avatar = demo.own_profile.avatar;
                }
                if profile.blocked.is_some() {
                    profile.blocked = Some(demo.blocked.contains(&id));
                }
                Ok(profile)
            }
        }
    }
    pub async fn get_profile(
        &self,
        key: &str,
        scope: &str,
        request: &str,
        source: api::ProfileSource,
    ) -> Result<api::Response> {
        validate_source(&source)?;
        let (scope, request) = (self.validate_search_scope(scope)?, attempt(request)?);
        let session = self.authorized(key).await?;
        let read = session
            .profiles
            .begin(scope, request, Some(source.clone()))?;
        let epoch = self.media.next_epoch();
        let profile = read
            .run(&session, async {
                let mut cached = read.value.lock().await;
                if let Some(profile) = cached.as_ref() {
                    return Ok(profile.clone());
                }
                let profile = self.read_peer_profile(&session, &source).await?;
                let avatar = self.media.project(
                    Owner {
                        account: key.into(),
                        connection: session.connection,
                        target: profile.id.into(),
                        message: None,
                        role: Role::ProfileAvatar,
                    },
                    profile.avatar.map(model::ChatImage::Avatar),
                    session.stop.subscribe(),
                    epoch,
                )?;
                let mut view: api::PeerProfile = profile.into();
                view.avatar = avatar;
                *cached = Some(view.clone());
                Ok(view)
            })
            .await?;
        Ok(api::Response::Profile {
            account: key.into(),
            scope: read.scope.to_string(),
            request: read.request.to_string(),
            source,
            profile,
        })
    }
    pub async fn cancel_profile(
        &self,
        key: &str,
        scope: &str,
        request: &str,
    ) -> Result<api::Response> {
        let (scope, request) = (self.validate_search_scope(scope)?, attempt(request)?);
        let session = self.session(key, false).await?;
        session.profiles.cancel(scope, request);
        Ok(api::Response::Done)
    }
}

impl Service {
    pub async fn demo_profiles(&self, key: &str, replaced: bool) -> Result<api::Response> {
        ensure!(self.demo, "Сценарий доступен только в деморежиме");
        let session = self.authorized(key).await?;
        let Backend::Demo(demo) = &session.backend else {
            anyhow::bail!("Нет деморежима")
        };
        let mut demo = demo.lock().await;
        if replaced {
            if let Some(original) = demo
                .history
                .get_mut(&1)
                .and_then(|messages| messages.get_mut(&9100))
            {
                original.sender_peer = Some(11);
            }
            return Ok(api::Response::Done);
        }
        let mut profile = demo::peer_profile(10).unwrap();
        profile.title = "<b>Synthetic profile</b>".into();
        profile.about =
            "Synthetic <script>window.__profileUnsafe=true</script>\nSecond synthetic line".into();
        profile.usernames = vec!["@synthetic_profile".into(), "@synthetic_alias".into()];
        profile.verified = true;
        profile.scam = true;
        profile.fake = true;
        demo.profile_overrides.insert(10, profile);
        let mut group = demo::peer_profile(1).unwrap();
        group.members = Some(123);
        group.online_members = Some(7);
        demo.profile_overrides.insert(1, group);
        let mut original = demo::history(1).remove(0);
        original.id = 9100;
        original.sender_peer = Some(10);
        original.sender = "Synthetic <b>author</b>".into();
        original.text = "Synthetic profile source".into();
        original.timestamp = demo::now() + 1;
        original.attachment = None;
        original.photo_preview = false;
        original.playback = None;
        original.audio = None;
        original.thumbnail = None;
        original.album = None;
        original.reply_to = None;
        original.reply_preview = None;
        original.styles.clear();
        original.links.clear();
        original.reactions.clear();
        demo.history.entry(1).or_default().insert(9100, original);
        Ok(api::Response::Done)
    }
    pub async fn profile_text(
        &self,
        key: &str,
        scope: &str,
        request: &str,
        field: api::ProfileField,
    ) -> Result<TextCopy> {
        let (scope, request) = (self.validate_search_scope(scope)?, attempt(request)?);
        let session = self.authorized(key).await?;
        let read = session.profiles.current(scope, request)?;
        read.run(&session, async {
            let cached = read.value.lock().await;
            let profile = cached.as_ref().context("Профиль ещё не загружен")?;
            let value = match field {
                api::ProfileField::Phone => profile
                    .phone
                    .as_ref()
                    .map(|phone| {
                        if phone.starts_with('+') {
                            phone.clone()
                        } else {
                            format!("+{phone}")
                        }
                    })
                    .context("Телефон недоступен")?,
                api::ProfileField::Username { index } => profile
                    .usernames
                    .get(index as usize)
                    .cloned()
                    .context("Имя пользователя недоступно")?,
            };
            ensure!(value.len() <= 16384, "Поле слишком велико");
            Ok(TextCopy {
                value,
                stopped: read.stop.subscribe(),
                disconnected: session.stop.subscribe(),
            })
        })
        .await
    }
    pub async fn get_blocked(
        &self,
        key: &str,
        scope: &str,
        request: &str,
        offset: i32,
    ) -> Result<api::Response> {
        ensure!(offset >= 0, "Некорректная страница заблокированных");
        let (scope, request) = (self.validate_search_scope(scope)?, attempt(request)?);
        let session = self.authorized(key).await?;
        let read = session.blocked_reads.begin(scope, request, None)?;
        let epoch = self.media.next_epoch();
        let page = read
            .run(&session, async {
                let page = match &session.backend {
                    Backend::Telegram(client) => client.blocked_page(offset).await?,
                    Backend::Demo(demo) => demo::blocked_page(&demo.lock().await.blocked, offset),
                };
                let peers = page
                    .peers
                    .into_iter()
                    .map(|peer| {
                        let avatar = self
                            .media
                            .project(
                                Owner {
                                    account: key.into(),
                                    connection: session.connection,
                                    target: peer.id.into(),
                                    message: None,
                                    role: Role::ChatAvatar,
                                },
                                peer.avatar.map(model::ChatImage::Avatar),
                                session.stop.subscribe(),
                                epoch,
                            )
                            .ok()
                            .flatten();
                        api::BlockedPeer {
                            id: peer.id.to_string(),
                            name: peer.name,
                            username: peer.username,
                            avatar,
                            available: peer.available,
                        }
                    })
                    .collect();
                Ok(api::BlockedPage {
                    peers,
                    next_offset: page.next_offset,
                })
            })
            .await?;
        Ok(api::Response::Blocked {
            account: key.into(),
            scope: scope.to_string(),
            request: request.to_string(),
            offset,
            page,
        })
    }
    pub async fn cancel_blocked(
        &self,
        key: &str,
        scope: &str,
        request: &str,
    ) -> Result<api::Response> {
        let (scope, request) = (self.validate_search_scope(scope)?, attempt(request)?);
        let session = self.session(key, false).await?;
        session.blocked_reads.cancel(scope, request);
        Ok(api::Response::Done)
    }
    async fn change_blocked(
        &self,
        key: &str,
        session: &Session,
        id: i64,
        blocked: bool,
    ) -> Result<()> {
        ensure!(
            !*session.stop.borrow() && session.step().await == LoginStep::Authorized,
            "Соединение закрыто"
        );
        match &session.backend {
            Backend::Telegram(client) => client.set_blocked(id, blocked).await?,
            Backend::Demo(demo) => {
                ensure!(id != 2, "Свой аккаунт заблокировать нельзя");
                let mut demo = demo.lock().await;
                ensure!(
                    demo.auth == LoginStep::Authorized,
                    "Требуется вход в аккаунт"
                );
                demo.blocked.retain(|peer| *peer != id);
                if blocked {
                    demo.blocked.insert(0, id);
                }
                demo.blocked_revision = demo
                    .blocked_revision
                    .checked_add(1)
                    .context("Слишком много изменений блокировок")?;
                let _ = self.events.send(CoreEvent {
                    account: key.into(),
                    connection: Some(session.connection.to_string()),
                    failed: false,
                    revision: "0".into(),
                    reconnecting: false,
                    error: None,
                    blocked_revision: Some(demo.blocked_revision.to_string()),
                });
            }
        }
        Ok(())
    }
    pub async fn set_profile_blocked(
        &self,
        key: &str,
        id: &str,
        blocked: bool,
    ) -> Result<api::Response> {
        let session = self.authorized(key).await?;
        let _writer = session.actions.lock().await;
        ensure!(!*session.stop.borrow(), "Соединение закрыто");
        let profile = self
            .read_peer_profile(
                &session,
                &api::ProfileSource::Peer {
                    peer: peer(id)?.to_string(),
                },
            )
            .await?;
        ensure!(
            profile.blocked.is_some() && !profile.is_self,
            "Блокировка профиля недоступна"
        );
        self.change_blocked(key, &session, profile.id, blocked)
            .await?;
        Ok(api::Response::Done)
    }
    pub async fn unblock_peer(&self, key: &str, id: &str) -> Result<api::Response> {
        let id = peer(id)?;
        let session = self.authorized(key).await?;
        let _writer = session.actions.lock().await;
        self.change_blocked(key, &session, id, false).await?;
        Ok(api::Response::Done)
    }
}

#[cfg(test)]
mod tests;
