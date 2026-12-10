use super::views::{Reads, request};
use super::*;

pub(super) type Catalog = Reads<model::DeviceSessions, ()>;

fn change(
    original: &model::DeviceSessions,
    value: api::DeviceChange,
) -> Result<model::DeviceChange> {
    Ok(match value {
        api::DeviceChange::Terminate { session } => {
            let id = session
                .parse::<i64>()
                .ok()
                .filter(|id| id.to_string() == session)
                .context("Некорректный идентификатор сеанса")?;
            ensure!(
                original
                    .sessions
                    .iter()
                    .any(|value| value.id == id && value.can_terminate()),
                "Выберите другой доступный сеанс"
            );
            model::DeviceChange::Terminate(id)
        }
        api::DeviceChange::TerminateOthers => model::DeviceChange::TerminateOthers,
        api::DeviceChange::SetTtl { days } => {
            ensure!(
                model::SESSION_TTL_DAYS.contains(&days),
                "Выберите срок 7, 30, 90, 180 или 365 дней"
            );
            model::DeviceChange::SetTtl(days)
        }
    })
}

impl Service {
    pub async fn demo_devices(
        &self,
        key: &str,
        change: api::DeviceDemoChange,
    ) -> Result<api::Response> {
        ensure!(self.demo, "Сценарий доступен только в деморежиме");
        let session = self.authorized(key).await?;
        let Backend::Demo(state) = &session.backend else {
            anyhow::bail!("Нет деморежима")
        };
        let mut state = state.lock().await;
        match change {
            api::DeviceDemoChange::Reset => {
                state.devices = demo::device_sessions();
                state.device_read_failure = false;
                state.device_change_failure = false;
                state.devices.sessions[1].password_pending = true;
                let target = &mut state.devices.sessions[2];
                target.id = i64::MIN + 43;
                target.device = "Synthetic <b>laptop</b>".into();
                target.application =
                    "Synthetic <script>window.__devicesUnsafe=true</script>".into();
            }
            api::DeviceDemoChange::ReadFailure => state.device_read_failure = true,
            api::DeviceDemoChange::ChangeFailure => state.device_change_failure = true,
            api::DeviceDemoChange::NonstandardTtl => state.devices.inactive_ttl_days = 17,
            api::DeviceDemoChange::RemoveTarget => state
                .devices
                .sessions
                .retain(|value| value.id != i64::MIN + 43),
            api::DeviceDemoChange::AddSession => {
                if !state.devices.sessions.iter().any(|value| value.id == 44) {
                    let mut added = demo::device_sessions().sessions.remove(1);
                    added.id = 44;
                    added.device = "Synthetic newly connected device".into();
                    state.devices.sessions.push(added);
                }
            }
        }
        Ok(api::Response::Done)
    }

    async fn read_devices(&self, session: &Session) -> Result<model::DeviceSessions> {
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            match &session.backend {
                Backend::Telegram(client) => client.device_sessions().await,
                Backend::Demo(state) => {
                    let mut state = state.lock().await;
                    ensure!(
                        state.auth == LoginStep::Authorized,
                        "Требуется вход в аккаунт"
                    );
                    if std::mem::take(&mut state.device_read_failure) {
                        anyhow::bail!("Synthetic devices refresh failed");
                    }
                    Ok(state.devices.clone())
                }
            }
        })
        .await
        .context("Telegram не ответил вовремя")?
    }

    pub async fn get_devices(
        &self,
        key: &str,
        owner: (&str, &str),
        refresh: bool,
    ) -> Result<api::Response> {
        let (scope, request) = (self.validate_search_scope(owner.0)?, request(owner.1)?);
        let session = self.authorized(key).await?;
        let read = session.devices.begin(scope, request, ())?;
        let sessions = read
            .run(&session, async {
                let mut value = read.value.lock().await;
                if !refresh && let Some(current) = value.as_ref() {
                    return Ok(api::DeviceSessions::from(current));
                }
                let current = self.read_devices(&session).await?;
                let projected = (&current).into();
                *value = Some(current);
                Ok(projected)
            })
            .await?;
        Ok(api::Response::Devices {
            account: key.into(),
            scope: scope.to_string(),
            request: request.to_string(),
            sessions,
        })
    }

    pub async fn cancel_devices(&self, key: &str, owner: (&str, &str)) -> Result<api::Response> {
        let (scope, request) = (self.validate_search_scope(owner.0)?, request(owner.1)?);
        self.session(key, false)
            .await?
            .devices
            .cancel(scope, request);
        Ok(api::Response::Done)
    }

    pub async fn change_devices(
        &self,
        key: &str,
        owner: (&str, &str),
        desired: api::DeviceChange,
    ) -> Result<api::Response> {
        let (scope, request) = (self.validate_search_scope(owner.0)?, request(owner.1)?);
        let session = self.authorized(key).await?;
        let read = session.devices.current(scope, request)?;
        let mut value = read.value.lock().await;
        let original = value.as_mut().context("Устройства ещё не загружены")?;
        let desired = change(original, desired)?;
        let unchanged =
            matches!(desired,model::DeviceChange::SetTtl(days) if original.inactive_ttl_days==days);
        let mut refresh_error = None;
        if !unchanged {
            // A confirmed operation survives closing the view. Its queued write
            // and subsequent read have the same independent deadlines as GTK.
            tokio::time::timeout(std::time::Duration::from_secs(30), async {
                let _writer = session.actions.lock().await;
                ensure!(
                    !*session.stop.borrow() && session.step().await == LoginStep::Authorized,
                    "Требуется вход в аккаунт"
                );
                match &session.backend {
                    Backend::Telegram(client) => client.change_device_session(desired).await,
                    Backend::Demo(state) => {
                        let mut state = state.lock().await;
                        ensure!(
                            state.auth == LoginStep::Authorized,
                            "Требуется вход в аккаунт"
                        );
                        if let model::DeviceChange::Terminate(id) = desired {
                            ensure!(
                                id != 0
                                    && !state
                                        .devices
                                        .sessions
                                        .iter()
                                        .any(|value| value.id == id && value.current),
                                "Текущий сеанс нельзя завершить из списка устройств"
                            );
                        }
                        ensure!(
                            !std::mem::take(&mut state.device_change_failure),
                            "Synthetic device change not confirmed"
                        );
                        state.devices.apply_confirmed(desired);
                        Ok(())
                    }
                }
            })
            .await
            .context("Telegram не ответил вовремя")??;
            original.apply_confirmed(desired);
            // Retain that confirmed snapshot even when the follow-up read fails.
            // Closing the view cancels this read, not the preceding mutation.
            if !*read.stop.borrow() && !*session.stop.borrow() {
                match read.run(&session, self.read_devices(&session)).await {
                    Ok(current) => *original = current,
                    Err(error) => refresh_error = Some(error.to_string()),
                }
            }
        }
        Ok(api::Response::DevicesChanged {
            account: key.into(),
            scope: scope.to_string(),
            request: request.to_string(),
            sessions: (&*original).into(),
            refresh_error,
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
    async fn load(service: &Service) {
        service
            .get_devices("demo", ("0", "1"), false)
            .await
            .unwrap();
    }
    #[tokio::test]
    async fn renderer_reload_keeps_the_connection_but_old_cleanup_cannot_cancel_new_device_reads() {
        let (service, session) = fixture().await;
        load(&service).await;
        let api::Response::Startup {
            search_scope: Some(scope),
            ..
        } = service.startup().await.unwrap()
        else {
            panic!()
        };
        service
            .get_devices("demo", (&scope, "1"), false)
            .await
            .unwrap();
        service.cancel_devices("demo", ("0", "999")).await.unwrap();
        assert!(Arc::ptr_eq(
            &session,
            &service.authorized("demo").await.unwrap()
        ));
        let sessions = terminated(
            service
                .change_devices(
                    "demo",
                    (&scope, "1"),
                    api::DeviceChange::SetTtl { days: 30 },
                )
                .await
                .unwrap(),
        );
        assert_eq!(sessions.inactive_ttl_days, 30);
    }
    fn terminated(value: api::Response) -> api::DeviceSessions {
        let api::Response::DevicesChanged {
            sessions,
            refresh_error,
            ..
        } = value
        else {
            panic!()
        };
        assert!(refresh_error.is_none());
        sessions
    }
    #[tokio::test]
    async fn fixtures_never_access_real_accounts_and_failed_changes_keep_the_displayed_snapshot() {
        let real = Service::new(false);
        assert!(
            real.demo_devices("fictional", api::DeviceDemoChange::Reset)
                .await
                .is_err()
        );
        assert!(real.sessions.lock().await.is_empty());
        let (service, _) = fixture().await;
        service
            .demo_devices("demo", api::DeviceDemoChange::Reset)
            .await
            .unwrap();
        load(&service).await;
        service
            .demo_devices("demo", api::DeviceDemoChange::ChangeFailure)
            .await
            .unwrap();
        assert!(
            service
                .change_devices(
                    "demo",
                    ("0", "1"),
                    api::DeviceChange::Terminate {
                        session: "2".into()
                    }
                )
                .await
                .is_err()
        );
        let api::Response::Devices { sessions, .. } = service
            .get_devices("demo", ("0", "1"), false)
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(sessions.sessions.len(), 3);
        assert_eq!(sessions.sessions[2].id, (i64::MIN + 43).to_string());
        assert!(sessions.sessions[2].device.contains("<b>"));
    }
    #[tokio::test]
    async fn ids_preserve_signed_precision_and_never_target_current_or_unseen_sessions() {
        let (service, session) = fixture().await;
        let Backend::Demo(state) = &session.backend else {
            panic!()
        };
        let id = i64::MIN + 43;
        {
            let mut state = state.lock().await;
            state.devices.sessions[2].id = id;
        }
        let api::Response::Devices { sessions, .. } = service
            .get_devices("demo", ("0", "1"), false)
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(sessions.sessions[2].id, id.to_string());
        assert!(!sessions.sessions[0].can_terminate);
        for raw in ["0", "+2", "02", "-03", "9223372036854775808", "unknown"] {
            assert!(
                service
                    .change_devices(
                        "demo",
                        ("0", "1"),
                        api::DeviceChange::Terminate {
                            session: raw.into()
                        }
                    )
                    .await
                    .is_err()
            );
        }
        let sessions = terminated(
            service
                .change_devices(
                    "demo",
                    ("0", "1"),
                    api::DeviceChange::Terminate {
                        session: id.to_string(),
                    },
                )
                .await
                .unwrap(),
        );
        assert_eq!(sessions.sessions.len(), 2);
        assert!(sessions.sessions.iter().any(|value| value.current));
        // A target becoming current after the displayed snapshot is checked again.
        state.lock().await.devices.sessions[1].current = true;
        assert!(
            service
                .change_devices(
                    "demo",
                    ("0", "1"),
                    api::DeviceChange::Terminate {
                        session: "2".into()
                    }
                )
                .await
                .is_err()
        );
        assert_eq!(state.lock().await.devices.sessions.len(), 2);
    }
    #[tokio::test]
    async fn vanished_targets_and_all_others_use_fresh_state_including_new_sessions() {
        let (service, session) = fixture().await;
        load(&service).await;
        service.connect("demo-work").await.unwrap();
        assert!(
            service
                .change_devices("demo-work", ("0", "1"), api::DeviceChange::TerminateOthers)
                .await
                .is_err()
        );
        let Backend::Demo(state) = &session.backend else {
            panic!()
        };
        {
            let mut state = state.lock().await;
            state.devices.sessions.retain(|value| value.id != -3);
        }
        let sessions = terminated(
            service
                .change_devices(
                    "demo",
                    ("0", "1"),
                    api::DeviceChange::Terminate {
                        session: "-3".into(),
                    },
                )
                .await
                .unwrap(),
        );
        assert_eq!(sessions.sessions.len(), 2);
        {
            let mut state = state.lock().await;
            let mut added = state.devices.sessions[1].clone();
            added.id = 44;
            state.devices.sessions.push(added);
        }
        let sessions = terminated(
            service
                .change_devices("demo", ("0", "1"), api::DeviceChange::TerminateOthers)
                .await
                .unwrap(),
        );
        assert_eq!(sessions.sessions.len(), 1);
        assert!(sessions.sessions[0].current);
        assert_eq!(state.lock().await.devices.sessions.len(), 1);
        let api::Response::Devices { sessions, .. } = service
            .get_devices("demo-work", ("0", "1"), false)
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(sessions.sessions.len(), 3);
    }
    #[tokio::test]
    async fn confirmed_mutations_survive_refresh_errors_and_nonstandard_ttls_are_not_new_choices() {
        let (service, session) = fixture().await;
        let Backend::Demo(state) = &session.backend else {
            panic!()
        };
        state.lock().await.devices.inactive_ttl_days = 17;
        let api::Response::Devices { sessions, .. } = service
            .get_devices("demo", ("0", "1"), false)
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(sessions.inactive_ttl_days, 17);
        assert!(
            service
                .change_devices("demo", ("0", "1"), api::DeviceChange::SetTtl { days: 17 })
                .await
                .is_err()
        );
        state.lock().await.device_read_failure = true;
        let api::Response::DevicesChanged {
            sessions,
            refresh_error,
            ..
        } = service
            .change_devices("demo", ("0", "1"), api::DeviceChange::SetTtl { days: 30 })
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(sessions.inactive_ttl_days, 30);
        assert!(refresh_error.unwrap().contains("Synthetic"));
        let api::Response::Devices { sessions, .. } = service
            .get_devices("demo", ("0", "1"), false)
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(sessions.inactive_ttl_days, 30);
        // An unchanged valid choice is not queued behind another mutation.
        let _writer = session.actions.lock().await;
        let sessions = terminated(
            service
                .change_devices("demo", ("0", "1"), api::DeviceChange::SetTtl { days: 30 })
                .await
                .unwrap(),
        );
        assert_eq!(sessions.inactive_ttl_days, 30);
    }
    #[tokio::test(start_paused = true)]
    async fn close_preserves_submitted_writes_but_queue_deadlines_and_fresh_auth_still_apply() {
        let (service, session) = fixture().await;
        load(&service).await;
        let writer = session.actions.lock().await;
        let owned = service.clone();
        let operation = tokio::spawn(async move {
            owned
                .change_devices("demo", ("0", "1"), api::DeviceChange::SetTtl { days: 7 })
                .await
        });
        tokio::task::yield_now().await;
        service.cancel_devices("demo", ("0", "1")).await.unwrap();
        drop(writer);
        assert_eq!(
            terminated(operation.await.unwrap().unwrap()).inactive_ttl_days,
            7
        );
        assert!(
            service
                .get_devices("demo", ("0", "1"), false)
                .await
                .is_err()
        );
        service
            .get_devices("demo", ("0", "2"), false)
            .await
            .unwrap();
        let writer = session.actions.lock().await;
        let owned = service.clone();
        let operation = tokio::spawn(async move {
            owned
                .change_devices("demo", ("0", "2"), api::DeviceChange::SetTtl { days: 90 })
                .await
        });
        tokio::task::yield_now().await;
        tokio::time::advance(std::time::Duration::from_secs(31)).await;
        assert!(operation.await.unwrap().is_err());
        drop(writer);
        let writer = session.actions.lock().await;
        let owned = service.clone();
        let operation = tokio::spawn(async move {
            owned
                .change_devices("demo", ("0", "2"), api::DeviceChange::TerminateOthers)
                .await
        });
        tokio::task::yield_now().await;
        let Backend::Demo(state) = &session.backend else {
            panic!()
        };
        state.lock().await.auth = LoginStep::Phone;
        drop(writer);
        assert!(operation.await.unwrap().is_err());
        service.connection_response("demo", &session, LoginStep::Phone);
        assert!(session.devices.current(0, 2).is_err());
        let cleanup = api::Request::CancelDevices {
            account: "demo".into(),
            scope: "0".into(),
            request: "2".into(),
        };
        assert!(cleanup.local_cleanup());
        assert_eq!(cleanup.connection_account(), Some("demo"));
    }
}
