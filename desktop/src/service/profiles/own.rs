use super::*;

fn next_revision(session: &Session) -> Result<String> {
    session
        .own_revision
        .try_update(Ordering::SeqCst, Ordering::SeqCst, |value| {
            value.checked_add(1)
        })
        .map(|value| (value + 1).to_string())
        .map_err(|_| anyhow::anyhow!("Слишком много обновлений профиля"))
}
async fn persist_identity(
    session: Arc<Session>,
    writer: tokio::sync::OwnedMutexGuard<()>,
    write: impl FnOnce() -> Result<()> + Send + 'static,
) -> bool {
    tokio::task::spawn_blocking(move || {
        let _session = session;
        let _writer = writer;
        write()
    })
    .await
    .is_ok_and(|result| result.is_ok())
}
struct PreparedPhoto {
    reference: String,
    jpeg: Arc<[u8]>,
    original: model::OwnProfile,
    media: MediaStore,
    account: String,
    connection: u64,
}
impl Drop for PreparedPhoto {
    fn drop(&mut self) {
        self.media
            .revoke(&self.account, self.connection, &self.reference);
    }
}
pub(crate) struct PhotoPreparation {
    read: Arc<Read<Editing>>,
    session: Arc<Session>,
    account: String,
    generation: u64,
    original: model::OwnProfile,
    permit: tokio::sync::OwnedSemaphorePermit,
}
static PHOTO_PREPARATIONS: std::sync::LazyLock<Arc<Semaphore>> =
    std::sync::LazyLock::new(|| Arc::new(Semaphore::new(2)));
enum PhotoInput {
    File(std::path::PathBuf),
    Demo,
}

/// Each form section retains the native snapshot its unsaved fields came from.
pub(in crate::service) struct Editing {
    current: model::OwnProfile,
    details: model::OwnProfile,
    username: model::OwnProfile,
    view: api::OwnProfile,
    identity_saved: bool,
    revision: String,
    generation: u64,
    photo: Option<PreparedPhoto>,
}

impl Service {
    pub async fn demo_own_profile(
        &self,
        key: &str,
        change: api::OwnDemoChange,
    ) -> Result<api::Response> {
        ensure!(self.demo, "Сценарий доступен только в деморежиме");
        let session = self.authorized(key).await?;
        let Backend::Demo(state) = &session.backend else {
            anyhow::bail!("Нет деморежима")
        };
        let mut state = state.lock().await;
        match change {
            api::OwnDemoChange::Details => {
                state.own_profile.details.about = "Externally changed synthetic about".into()
            }
            api::OwnDemoChange::Username => state.own_profile.username = "external_username".into(),
            api::OwnDemoChange::Photo => {
                state.own_profile.avatar = Some(model::Avatar {
                    peer: 2,
                    photo: 40_000_000,
                    dc: 1,
                })
            }
            api::OwnDemoChange::Confirmed => state.own_confirmed = true,
        }
        Ok(api::Response::Done)
    }
    pub async fn demo_choose_own_photo(
        &self,
        key: &str,
        scope: &str,
        request: &str,
    ) -> Result<api::Response> {
        ensure!(self.demo, "Сценарий доступен только в деморежиме");
        let preparation = self.begin_own_photo(key, scope, request).await?;
        self.finish_own_selection(preparation, Some(PhotoInput::Demo))
            .await
    }
    pub async fn begin_own_photo(
        &self,
        key: &str,
        scope: &str,
        request: &str,
    ) -> Result<PhotoPreparation> {
        let (scope, request) = (self.validate_search_scope(scope)?, attempt(request)?);
        let session = self.authorized(key).await?;
        let read = session.own_profiles.current(scope, request)?;
        let permit = PHOTO_PREPARATIONS
            .clone()
            .try_acquire_owned()
            .context("Уже открыты другие фотографии. Повторите позже")?;
        let (generation, original) = {
            let mut value = read.value.lock().await;
            let editor = value.as_mut().context("Профиль ещё не загружен")?;
            ensure!(!*read.stop.borrow(), "Редактор закрыт");
            editor.generation = editor
                .generation
                .checked_add(1)
                .context("Слишком много фотографий")?;
            editor.photo.take();
            (editor.generation, editor.current.clone())
        };
        Ok(PhotoPreparation {
            read,
            session,
            account: key.into(),
            generation,
            original,
            permit,
        })
    }
    pub async fn finish_own_photo(
        &self,
        preparation: PhotoPreparation,
        path: Option<std::path::PathBuf>,
    ) -> Result<api::Response> {
        self.finish_own_selection(preparation, path.map(PhotoInput::File))
            .await
    }
    async fn finish_own_selection(
        &self,
        preparation: PhotoPreparation,
        input: Option<PhotoInput>,
    ) -> Result<api::Response> {
        let PhotoPreparation {
            read,
            session,
            account,
            generation,
            original,
            permit,
        } = preparation;
        let reference = read
            .run(&session, async {
                let jpeg = if let Some(input) = input {
                    let (jpeg, _permit) = tokio::task::spawn_blocking(move || {
                        let result = match input {
                            PhotoInput::File(path) => tgrust::profile_image::prepare(&path),
                            PhotoInput::Demo => tgrust::profile_image::prepare_bytes(
                                include_bytes!("../../../../data/demo-sticker.png"),
                            ),
                        };
                        (result, permit)
                    })
                    .await?;
                    Some(jpeg?)
                } else {
                    None
                };
                let mut value = read.value.lock().await;
                let editor = value.as_mut().context("Редактор закрыт")?;
                ensure!(
                    editor.generation == generation
                        && !*read.stop.borrow()
                        && session.step().await == LoginStep::Authorized,
                    "Фотография уже заменена"
                );
                let Some(jpeg) = jpeg else {
                    return Ok(None);
                };
                let reference = self.media.insert_at(
                    Owner {
                        account: account.clone(),
                        connection: session.connection,
                        target: original.id.into(),
                        message: None,
                        role: Role::ProfilePhoto,
                    },
                    jpeg.clone(),
                    session.stop.subscribe(),
                    self.media.next_epoch(),
                )?;
                if let Err(error) = self.media.scope(
                    &account,
                    session.connection,
                    &reference,
                    read.stop.subscribe(),
                ) {
                    self.media.revoke(&account, session.connection, &reference);
                    return Err(error);
                }
                editor.photo = Some(PreparedPhoto {
                    reference: reference.clone(),
                    jpeg: jpeg.into(),
                    original,
                    media: self.media.clone(),
                    account: account.clone(),
                    connection: session.connection,
                });
                Ok(Some(reference))
            })
            .await?;
        Ok(api::Response::OwnPhoto {
            account,
            scope: read.scope.to_string(),
            request: read.request.to_string(),
            reference,
        })
    }
    pub async fn cancel_own_photo(
        &self,
        key: &str,
        owner: (&str, &str),
        reference: &str,
    ) -> Result<api::Response> {
        let (scope, request) = (self.validate_search_scope(owner.0)?, attempt(owner.1)?);
        let session = self.session(key, false).await?;
        let read = session.own_profiles.current(scope, request)?;
        let mut value = read.value.lock().await;
        if let Some(editor) = value.as_mut()
            && editor
                .photo
                .as_ref()
                .is_some_and(|photo| photo.reference == reference)
        {
            editor.photo.take();
        }
        Ok(api::Response::Done)
    }
    pub async fn save_own_photo(
        &self,
        key: &str,
        owner: (&str, &str),
        reference: &str,
        keep_details: bool,
        keep_username: bool,
    ) -> Result<api::Response> {
        let (scope, request) = (self.validate_search_scope(owner.0)?, attempt(owner.1)?);
        let session = self.authorized(key).await?;
        let read = session.own_profiles.current(scope, request)?;
        let mut value = read.value.lock().await;
        let editor = value.as_mut().context("Редактор закрыт")?;
        let photo = editor
            .photo
            .as_ref()
            .filter(|photo| photo.reference == reference)
            .context("Фото уже заменено")?;
        let (original, jpeg) = (photo.original.clone(), photo.jpeg.clone());
        let writer = session.actions.clone().lock_owned().await;
        ensure!(
            !*session.stop.borrow() && session.step().await == LoginStep::Authorized,
            "Требуется вход в аккаунт"
        );
        let epoch = self.media.next_epoch();
        let result = tokio::time::timeout(std::time::Duration::from_secs(35), async {
            match &session.backend {
                Backend::Telegram(client) => client.set_own_photo(&original, jpeg).await,
                Backend::Demo(state) => {
                    let mut state = state.lock().await;
                    ensure!(
                        state.auth == LoginStep::Authorized && state.own_profile.id == original.id,
                        "Требуется вход в аккаунт"
                    );
                    if state.own_profile.avatar != original.avatar {
                        return Ok(model::ProfileEditResult::Conflict(
                            state.own_profile.clone(),
                        ));
                    }
                    state.own_photo_revision = state
                        .own_photo_revision
                        .checked_add(1)
                        .context("Слишком много фотографий")?;
                    let avatar = model::Avatar {
                        peer: original.id,
                        photo: 9_000_000 + state.own_photo_revision,
                        dc: 1,
                    };
                    state.own_photo = Some((avatar, jpeg));
                    state.own_profile.avatar = Some(avatar);
                    if std::mem::take(&mut state.own_confirmed) {
                        Ok(model::ProfileEditResult::Confirmed(
                            state.own_profile.clone(),
                        ))
                    } else {
                        Ok(model::ProfileEditResult::Saved(state.own_profile.clone()))
                    }
                }
            }
        })
        .await
        .context("Telegram не подтвердил сохранение фото вовремя")??;
        let (status, current) = match result {
            model::ProfileEditResult::Saved(profile) => (api::OwnProfileStatus::Saved, profile),
            model::ProfileEditResult::Conflict(profile) => {
                (api::OwnProfileStatus::Conflict, profile)
            }
            model::ProfileEditResult::Confirmed(profile) => {
                (api::OwnProfileStatus::Confirmed, profile)
            }
        };
        let profile = self.project_own_profile(key, &session, &current, epoch)?;
        let revision = next_revision(&session)?;
        let identity_saved = self
            .remember_own_identity(key, &current, session.clone(), writer)
            .await;
        if !keep_details {
            editor.details = current.clone();
        }
        if !keep_username {
            editor.username = current.clone();
        }
        editor.current = current;
        editor.view = profile.clone();
        editor.revision = revision.clone();
        editor.identity_saved = identity_saved;
        editor.photo.take();
        Ok(api::Response::OwnProfileSaved {
            account: key.into(),
            scope: scope.to_string(),
            request: request.to_string(),
            profile,
            status,
            identity_saved,
            revision,
            unchanged: false,
        })
    }
    async fn read_own_model(&self, session: &Session) -> Result<model::OwnProfile> {
        match &session.backend {
            Backend::Telegram(client) => client.own_profile().await,
            Backend::Demo(state) => Ok(state.lock().await.own_profile.clone()),
        }
    }
    async fn remember_own_identity(
        &self,
        key: &str,
        profile: &model::OwnProfile,
        session: Arc<Session>,
        writer: tokio::sync::OwnedMutexGuard<()>,
    ) -> bool {
        *session
            .own_identity
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(profile.clone());
        if self.demo {
            return true;
        }
        let Some(account) = model::AccountProfile::parse(key) else {
            return false;
        };
        let identity = model::AccountIdentity {
            user_id: profile.id,
            name: profile.details.display_name(),
            username: profile.username.clone(),
        };
        persist_identity(session, writer, move || {
            storage::remember_account_identity(&account, &identity)
        })
        .await
    }
    fn project_own_profile(
        &self,
        key: &str,
        session: &Session,
        profile: &model::OwnProfile,
        epoch: u64,
    ) -> Result<api::OwnProfile> {
        ensure!(profile.id > 0, "Telegram вернул некорректный аккаунт");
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
        Ok(api::OwnProfile {
            id: profile.id.to_string(),
            details: profile.details.clone().into(),
            username: profile.username.clone(),
            avatar,
        })
    }
    pub async fn get_own_profile(
        &self,
        key: &str,
        scope: &str,
        request: &str,
    ) -> Result<api::Response> {
        self.load_own_profile(key, scope, request, false).await
    }
    pub async fn refresh_own_profile(
        &self,
        key: &str,
        scope: &str,
        request: &str,
    ) -> Result<api::Response> {
        self.load_own_profile(key, scope, request, true).await
    }
    async fn load_own_profile(
        &self,
        key: &str,
        scope: &str,
        request: &str,
        refresh: bool,
    ) -> Result<api::Response> {
        let (scope, request) = (self.validate_search_scope(scope)?, attempt(request)?);
        let session = self.authorized(key).await?;
        let read = session
            .own_profiles
            .begin(scope, request, Some(api::ProfileSource::Own))?;
        let epoch = self.media.next_epoch();
        let (profile, identity_saved, revision) = read
            .run(&session, async {
                let mut cached = read.value.lock().await;
                if !refresh && let Some(editing) = cached.as_ref() {
                    return Ok((
                        editing.view.clone(),
                        editing.identity_saved,
                        editing.revision.clone(),
                    ));
                }
                let writer = session.actions.clone().lock_owned().await;
                ensure!(
                    !*session.stop.borrow() && session.step().await == LoginStep::Authorized,
                    "Требуется вход в аккаунт"
                );
                let current = tokio::time::timeout(
                    std::time::Duration::from_secs(20),
                    self.read_own_model(&session),
                )
                .await
                .context("Telegram не ответил вовремя")??;
                let view = self.project_own_profile(key, &session, &current, epoch)?;
                let revision = next_revision(&session)?;
                let identity_saved = self
                    .remember_own_identity(key, &current, session.clone(), writer)
                    .await;
                *cached = Some(Editing {
                    details: current.clone(),
                    username: current.clone(),
                    current,
                    view: view.clone(),
                    identity_saved,
                    revision: revision.clone(),
                    generation: 0,
                    photo: None,
                });
                Ok((view, identity_saved, revision))
            })
            .await?;
        Ok(api::Response::OwnProfile {
            account: key.into(),
            scope: scope.to_string(),
            request: request.to_string(),
            profile,
            identity_saved,
            revision,
        })
    }
    pub async fn cancel_own_profile(
        &self,
        key: &str,
        scope: &str,
        request: &str,
    ) -> Result<api::Response> {
        let (scope, request) = (self.validate_search_scope(scope)?, attempt(request)?);
        let session = self.session(key, false).await?;
        session.own_profiles.cancel(scope, request);
        Ok(api::Response::Done)
    }
    pub async fn edit_own_profile(
        &self,
        key: &str,
        owner: (&str, &str),
        change: api::OwnProfileChange,
        keep_details: bool,
        keep_username: bool,
    ) -> Result<api::Response> {
        let (scope, request) = (self.validate_search_scope(owner.0)?, attempt(owner.1)?);
        let details = matches!(change, api::OwnProfileChange::Details { .. });
        let edit: model::ProfileEdit = change.into();
        let size = match &edit {
            model::ProfileEdit::Details(value) => value
                .first_name
                .len()
                .saturating_add(value.last_name.len())
                .saturating_add(value.about.len()),
            model::ProfileEdit::Username(value) => value.len(),
        };
        ensure!(size <= 64 * 1024, "Поля профиля слишком велики");
        let session = self.authorized(key).await?;
        let read = session.own_profiles.current(scope, request)?;
        let mut cached = read.value.lock().await;
        let editing = cached.as_mut().context("Профиль ещё не загружен")?;
        let original = if details {
            editing.details.clone()
        } else {
            editing.username.clone()
        };
        if matches!(
            tgrust::profile_edit::prepare(&original, &original, &edit)?,
            tgrust::profile_edit::Plan::Current
        ) {
            return Ok(api::Response::OwnProfileSaved {
                account: key.into(),
                scope: scope.to_string(),
                request: request.to_string(),
                profile: editing.view.clone(),
                status: api::OwnProfileStatus::Saved,
                identity_saved: editing.identity_saved,
                revision: editing.revision.clone(),
                unchanged: true,
            });
        }
        // Closing an already-submitted editor does not cancel the accepted write.
        // Connection/auth changes still reject it before the RPC, as for other actions.
        let writer = session.actions.clone().lock_owned().await;
        ensure!(
            !*session.stop.borrow() && session.step().await == LoginStep::Authorized,
            "Требуется вход в аккаунт"
        );
        let epoch = self.media.next_epoch();
        let result = tokio::time::timeout(std::time::Duration::from_secs(35), async {
            match &session.backend {
                Backend::Telegram(client) => client.edit_own_profile(&original, edit).await,
                Backend::Demo(state) => {
                    use tgrust::profile_edit::{Plan, prepare};
                    let mut state = state.lock().await;
                    ensure!(
                        state.auth == LoginStep::Authorized,
                        "Требуется вход в аккаунт"
                    );
                    match prepare(&original, &state.own_profile, &edit)? {
                        Plan::Conflict => Ok(model::ProfileEditResult::Conflict(
                            state.own_profile.clone(),
                        )),
                        plan => {
                            if let Plan::Write(patch) = plan {
                                patch.apply(&mut state.own_profile);
                            }
                            if std::mem::take(&mut state.own_confirmed) {
                                Ok(model::ProfileEditResult::Confirmed(
                                    state.own_profile.clone(),
                                ))
                            } else {
                                Ok(model::ProfileEditResult::Saved(state.own_profile.clone()))
                            }
                        }
                    }
                }
            }
        })
        .await
        .context("Telegram не подтвердил сохранение вовремя")??;
        let (status, current) = match result {
            model::ProfileEditResult::Saved(current) => (api::OwnProfileStatus::Saved, current),
            model::ProfileEditResult::Conflict(current) => {
                (api::OwnProfileStatus::Conflict, current)
            }
            model::ProfileEditResult::Confirmed(current) => {
                (api::OwnProfileStatus::Confirmed, current)
            }
        };
        let view = self.project_own_profile(key, &session, &current, epoch)?;
        let revision = next_revision(&session)?;
        let identity_saved = self
            .remember_own_identity(key, &current, session.clone(), writer)
            .await;
        if details || !keep_details {
            editing.details = current.clone();
        }
        if !details || !keep_username {
            editing.username = current.clone();
        }
        editing.current = current;
        editing.view = view.clone();
        editing.identity_saved = identity_saved;
        editing.revision = revision.clone();
        Ok(api::Response::OwnProfileSaved {
            account: key.into(),
            scope: scope.to_string(),
            request: request.to_string(),
            profile: view,
            status,
            identity_saved,
            revision,
            unchanged: false,
        })
    }
}

#[cfg(test)]
mod tests;
