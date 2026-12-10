use super::views::{Reads, request};
use super::*;

pub(super) struct Catalog {
    rows: [Reads<model::PrivacySetting, ()>; 4],
}
impl Default for Catalog {
    fn default() -> Self {
        Self {
            rows: std::array::from_fn(|_| Reads::default()),
        }
    }
}
impl Catalog {
    pub(super) fn clear(&self) {
        for row in &self.rows {
            row.clear();
        }
    }
    fn row(&self, key: api::PrivacyKey) -> &Reads<model::PrivacySetting, ()> {
        &self.rows[key.index()]
    }
}
impl Service {
    pub async fn demo_privacy(
        &self,
        key: &str,
        setting: api::PrivacyKey,
        change: api::PrivacyDemoChange,
    ) -> Result<api::Response> {
        ensure!(self.demo, "Сценарий доступен только в деморежиме");
        let session = self.authorized(key).await?;
        let Backend::Demo(state) = &session.backend else {
            anyhow::bail!("Нет деморежима")
        };
        let mut state = state.lock().await;
        if matches!(change, api::PrivacyDemoChange::Conflict) {
            let value = state
                .privacy
                .get_mut(&setting.into())
                .context("Настройка недоступна")?;
            value.audience = Some(
                if value.audience == Some(model::PrivacyAudience::Everyone) {
                    model::PrivacyAudience::Contacts
                } else {
                    model::PrivacyAudience::Everyone
                },
            );
        } else {
            state.privacy_changes.insert(setting.into(), change);
        }
        Ok(api::Response::Done)
    }

    pub async fn get_privacy(
        &self,
        key: &str,
        owner: (&str, &str),
        setting: api::PrivacyKey,
        refresh: bool,
    ) -> Result<api::Response> {
        let (scope, request) = (self.validate_search_scope(owner.0)?, request(owner.1)?);
        let session = self.authorized(key).await?;
        let read = session.privacy.row(setting).begin(scope, request, ())?;
        let value = read
            .run(&session, async {
                let mut value = read.value.lock().await;
                if !refresh && let Some(cached) = value.as_ref() {
                    return Ok(api::PrivacySetting::from(cached));
                }
                let current = tokio::time::timeout(std::time::Duration::from_secs(25), async {
                    match &session.backend {
                        Backend::Telegram(client) => client.privacy_setting(setting.into()).await,
                        Backend::Demo(state) => {
                            let mut state = state.lock().await;
                            ensure!(
                                state.auth == LoginStep::Authorized,
                                "Требуется вход в аккаунт"
                            );
                            if matches!(
                                state.privacy_changes.get(&setting.into()),
                                Some(api::PrivacyDemoChange::ReadFailure)
                            ) {
                                state.privacy_changes.remove(&setting.into());
                                anyhow::bail!("Synthetic privacy read failed");
                            }
                            state
                                .privacy
                                .get(&setting.into())
                                .cloned()
                                .context("Настройка недоступна")
                        }
                    }
                })
                .await
                .context("Telegram не ответил вовремя")??;
                let projected = api::PrivacySetting::from(&current);
                *value = Some(current);
                Ok(projected)
            })
            .await?;
        Ok(api::Response::Privacy {
            account: key.into(),
            scope: scope.to_string(),
            request: request.to_string(),
            key: setting,
            setting: value,
        })
    }
    pub async fn cancel_privacy(&self, key: &str, owner: (&str, &str)) -> Result<api::Response> {
        let (scope, request) = (self.validate_search_scope(owner.0)?, request(owner.1)?);
        let session = self.session(key, false).await?;
        for setting in api::PrivacyKey::ALL {
            session.privacy.row(setting).cancel(scope, request);
        }
        Ok(api::Response::Done)
    }
    pub async fn set_privacy(
        &self,
        key: &str,
        owner: (&str, &str),
        setting: api::PrivacyKey,
        audience: api::PrivacyAudience,
    ) -> Result<api::Response> {
        let (scope, request) = (self.validate_search_scope(owner.0)?, request(owner.1)?);
        let session = self.authorized(key).await?;
        let read = session.privacy.row(setting).current(scope, request)?;
        let mut cached = read.value.lock().await;
        let original = cached
            .as_ref()
            .context("Настройка ещё не загружена")?
            .clone();
        let rule: model::PrivacyKey = setting.into();
        let desired: model::PrivacyAudience = audience.into();
        ensure!(
            original.editable,
            "Измените эти правила в другом клиенте Telegram."
        );
        ensure!(rule.audiences().contains(&desired), "Недоступная аудитория");
        if original.audience == Some(desired) {
            return Ok(api::Response::PrivacySaved {
                account: key.into(),
                scope: scope.to_string(),
                request: request.to_string(),
                key: setting,
                setting: (&original).into(),
                status: api::PrivacyStatus::Saved,
            });
        }
        // Closing a submitted mutation cannot retract its server-side effect.
        // The entire queued operation still has the legacy row's deadline.
        let result = tokio::time::timeout(std::time::Duration::from_secs(25), async {
            let _writer = session.actions.lock().await;
            ensure!(
                !*session.stop.borrow() && session.step().await == LoginStep::Authorized,
                "Требуется вход в аккаунт"
            );
            match &session.backend {
                Backend::Telegram(client) => {
                    client.set_privacy_setting(rule, &original, desired).await
                }
                Backend::Demo(state) => {
                    let mut state = state.lock().await;
                    ensure!(
                        state.auth == LoginStep::Authorized,
                        "Требуется вход в аккаунт"
                    );
                    let change = state.privacy_changes.remove(&rule);
                    let current = state
                        .privacy
                        .get_mut(&rule)
                        .context("Настройка недоступна")?;
                    if *current != original {
                        return Ok(model::PrivacyChange::Conflict(current.clone()));
                    }
                    current.audience = Some(
                        if matches!(change, Some(api::PrivacyDemoChange::DifferentAudience)) {
                            if desired == model::PrivacyAudience::Everyone {
                                model::PrivacyAudience::Contacts
                            } else {
                                model::PrivacyAudience::Everyone
                            }
                        } else {
                            desired
                        },
                    );
                    let exceptions_changed =
                        matches!(change, Some(api::PrivacyDemoChange::ExceptionsChanged));
                    if exceptions_changed {
                        current.exception_rules += 1;
                    }
                    Ok(model::PrivacyChange::Saved {
                        setting: current.clone(),
                        exceptions_changed,
                    })
                }
            }
        })
        .await
        .context("Telegram не ответил вовремя")??;
        let (current, status) = match result {
            model::PrivacyChange::Conflict(current) => (current, api::PrivacyStatus::Conflict),
            model::PrivacyChange::Saved {
                setting: current,
                exceptions_changed,
            } => {
                let status = if current.audience != Some(desired) {
                    api::PrivacyStatus::DifferentAudience
                } else if exceptions_changed {
                    api::PrivacyStatus::ExceptionsChanged
                } else {
                    api::PrivacyStatus::Saved
                };
                (current, status)
            }
        };
        let setting_view = api::PrivacySetting::from(&current);
        *cached = Some(current);
        Ok(api::Response::PrivacySaved {
            account: key.into(),
            scope: scope.to_string(),
            request: request.to_string(),
            key: setting,
            setting: setting_view,
            status,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    async fn fixture() -> (Arc<Service>, Arc<Session>) {
        let service = Arc::new(Service::new(true));
        service.connect("demo").await.unwrap();
        let session = service.authorized("demo").await.unwrap();
        (service, session)
    }
    #[tokio::test]
    async fn demo_server_adjustments_and_read_failures_keep_the_native_baseline() {
        use api::{PrivacyAudience as Audience, PrivacyDemoChange as Change, PrivacyKey as Key};
        let real = Service::new(false);
        assert!(
            real.demo_privacy("fictional", Key::PhoneNumber, Change::Conflict)
                .await
                .is_err()
        );
        assert!(real.sessions.lock().await.is_empty());
        let (service, _) = fixture().await;
        service
            .get_privacy("demo", ("0", "1"), Key::PhoneNumber, false)
            .await
            .unwrap();
        service
            .demo_privacy("demo", Key::PhoneNumber, Change::ReadFailure)
            .await
            .unwrap();
        assert!(
            service
                .get_privacy("demo", ("0", "1"), Key::PhoneNumber, true)
                .await
                .is_err()
        );
        for (change, audience, expected, count) in [
            (
                Change::ExceptionsChanged,
                Audience::Contacts,
                api::PrivacyStatus::ExceptionsChanged,
                3,
            ),
            (
                Change::DifferentAudience,
                Audience::Nobody,
                api::PrivacyStatus::DifferentAudience,
                3,
            ),
            (
                Change::Conflict,
                Audience::Nobody,
                api::PrivacyStatus::Conflict,
                3,
            ),
        ] {
            service
                .demo_privacy("demo", Key::PhoneNumber, change)
                .await
                .unwrap();
            let api::Response::PrivacySaved {
                setting, status, ..
            } = service
                .set_privacy("demo", ("0", "1"), Key::PhoneNumber, audience)
                .await
                .unwrap()
            else {
                panic!()
            };
            assert_eq!(
                std::mem::discriminant(&status),
                std::mem::discriminant(&expected)
            );
            assert_eq!(setting.exception_rules, count);
        }
    }
    #[tokio::test]
    async fn rows_keep_independent_native_baselines_and_preserve_exception_counts() {
        let (service, session) = fixture().await;
        for key in api::PrivacyKey::ALL {
            service
                .get_privacy("demo", ("0", "1"), key, false)
                .await
                .unwrap();
        }
        let api::Response::PrivacySaved {
            setting, status, ..
        } = service
            .set_privacy(
                "demo",
                ("0", "1"),
                api::PrivacyKey::PhoneNumber,
                api::PrivacyAudience::Contacts,
            )
            .await
            .unwrap()
        else {
            panic!()
        };
        assert!(matches!(status, api::PrivacyStatus::Saved));
        assert_eq!(setting.audience, Some(api::PrivacyAudience::Contacts));
        assert_eq!(setting.exception_rules, 2);
        let Backend::Demo(state) = &session.backend else {
            panic!()
        };
        assert_eq!(
            state.lock().await.privacy[&model::PrivacyKey::LastSeen].audience,
            Some(model::PrivacyAudience::Contacts)
        );
        assert!(
            service
                .set_privacy(
                    "demo",
                    ("0", "1"),
                    api::PrivacyKey::ProfilePhoto,
                    api::PrivacyAudience::Everyone
                )
                .await
                .is_err()
        );
        assert!(
            service
                .set_privacy(
                    "demo",
                    ("0", "1"),
                    api::PrivacyKey::AddedByPhone,
                    api::PrivacyAudience::Nobody
                )
                .await
                .is_err()
        );
        let json = serde_json::to_value(setting).unwrap();
        assert_eq!(json.as_object().unwrap().len(), 3);
        assert!(json.get("revision").is_none());
    }
    #[tokio::test]
    async fn concurrent_exception_changes_report_conflict_and_refresh_retains_account_ownership() {
        let (service, session) = fixture().await;
        service.connect("demo-work").await.unwrap();
        service
            .get_privacy("demo", ("0", "1"), api::PrivacyKey::PhoneNumber, false)
            .await
            .unwrap();
        let Backend::Demo(state) = &session.backend else {
            panic!()
        };
        state
            .lock()
            .await
            .privacy
            .get_mut(&model::PrivacyKey::PhoneNumber)
            .unwrap()
            .exception_rules = 3;
        let api::Response::PrivacySaved {
            setting, status, ..
        } = service
            .set_privacy(
                "demo",
                ("0", "1"),
                api::PrivacyKey::PhoneNumber,
                api::PrivacyAudience::Everyone,
            )
            .await
            .unwrap()
        else {
            panic!()
        };
        assert!(matches!(status, api::PrivacyStatus::Conflict));
        assert_eq!(setting.exception_rules, 3);
        assert_eq!(setting.audience, Some(api::PrivacyAudience::Nobody));
        assert!(
            service
                .set_privacy(
                    "demo-work",
                    ("0", "1"),
                    api::PrivacyKey::PhoneNumber,
                    api::PrivacyAudience::Everyone
                )
                .await
                .is_err()
        );
        let api::Response::Privacy { setting, .. } = service
            .get_privacy("demo-work", ("0", "1"), api::PrivacyKey::PhoneNumber, false)
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(setting.exception_rules, 2);
        service
            .set_privacy(
                "demo",
                ("0", "1"),
                api::PrivacyKey::PhoneNumber,
                api::PrivacyAudience::Everyone,
            )
            .await
            .unwrap();
        let api::Response::Privacy { setting, .. } = service
            .get_privacy("demo", ("0", "1"), api::PrivacyKey::PhoneNumber, true)
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(setting.audience, Some(api::PrivacyAudience::Everyone));
    }
    #[tokio::test]
    async fn closing_cancels_all_rows_and_late_starts_but_does_not_retract_an_accepted_write() {
        let (service, session) = fixture().await;
        service
            .get_privacy("demo", ("0", "1"), api::PrivacyKey::PhoneNumber, false)
            .await
            .unwrap();
        let gate = session.actions.lock().await;
        let owned = service.clone();
        let action = tokio::spawn(async move {
            owned
                .set_privacy(
                    "demo",
                    ("0", "1"),
                    api::PrivacyKey::PhoneNumber,
                    api::PrivacyAudience::Contacts,
                )
                .await
        });
        tokio::task::yield_now().await;
        service.cancel_privacy("demo", ("0", "1")).await.unwrap();
        drop(gate);
        assert!(action.await.unwrap().is_ok());
        for key in api::PrivacyKey::ALL {
            assert!(
                service
                    .get_privacy("demo", ("0", "1"), key, false)
                    .await
                    .is_err()
            );
        }
        let api::Response::Startup {
            search_scope: Some(scope),
            ..
        } = service.startup().await.unwrap()
        else {
            panic!()
        };
        service
            .get_privacy("demo", (&scope, "1"), api::PrivacyKey::PhoneNumber, false)
            .await
            .unwrap();
        service.cancel_privacy("demo", ("0", "100")).await.unwrap();
        assert!(
            session
                .privacy
                .row(api::PrivacyKey::PhoneNumber)
                .current(scope.parse().unwrap(), 1)
                .is_ok()
        );
        let cleanup = api::Request::CancelPrivacy {
            account: "demo".into(),
            scope,
            request: "1".into(),
        };
        assert!(cleanup.local_cleanup());
        assert_eq!(cleanup.connection_account(), Some("demo"));
    }
    #[tokio::test(start_paused = true)]
    async fn queued_writes_expire_and_auth_loss_clears_every_snapshot() {
        let (service, session) = fixture().await;
        service
            .get_privacy("demo", ("0", "1"), api::PrivacyKey::PhoneNumber, false)
            .await
            .unwrap();
        let gate = session.actions.lock().await;
        let owned = service.clone();
        let action = tokio::spawn(async move {
            owned
                .set_privacy(
                    "demo",
                    ("0", "1"),
                    api::PrivacyKey::PhoneNumber,
                    api::PrivacyAudience::Contacts,
                )
                .await
        });
        tokio::task::yield_now().await;
        tokio::time::advance(std::time::Duration::from_secs(26)).await;
        assert!(action.await.unwrap().is_err());
        drop(gate);
        let Backend::Demo(state) = &session.backend else {
            panic!()
        };
        assert_eq!(
            state.lock().await.privacy[&model::PrivacyKey::PhoneNumber].audience,
            Some(model::PrivacyAudience::Nobody)
        );
        service.restart_login("demo").await.unwrap();
        for key in api::PrivacyKey::ALL {
            assert!(session.privacy.row(key).current(0, 1).is_err());
        }
    }
}
