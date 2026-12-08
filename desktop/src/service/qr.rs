//! One caller-owned QR future per connection; no detached task. A one-item token
//! channel feeds a latest-value grid. Cancellation has reserved IPC admission.
use super::*;
use std::time::Duration;
use tokio::sync::mpsc;

#[derive(Default)]
pub(super) struct Qr {
    state: StdMutex<QrState>,
}
#[derive(Default)]
struct QrState {
    active: Option<Attempt>,
    seen: HashSet<String>,
}
struct Attempt {
    id: String,
    cancel: watch::Sender<bool>,
    scan: watch::Sender<bool>,
    code: Option<api::LoginQr>,
}
struct Guard<'a> {
    qr: &'a Qr,
    id: String,
}
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        let mut state = self.qr.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.active.as_ref().is_some_and(|a| a.id == self.id)
            && let Some(attempt) = state.active.take()
        {
            attempt.cancel.send_replace(true);
        }
    }
}
impl Qr {
    pub(super) fn idle(&self) -> Result<()> {
        ensure!(
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .active
                .is_none(),
            "Сначала завершите вход по QR-коду"
        );
        Ok(())
    }
    fn begin(
        &self,
        id: String,
    ) -> Result<(Guard<'_>, watch::Receiver<bool>, watch::Receiver<bool>)> {
        validate_attempt(&id)?;
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(state.active.is_none(), "Вход по QR-коду уже выполняется");
        ensure!(
            state.seen.len() < 128 && state.seen.insert(id.clone()),
            "Лимит QR-попыток: перезапустите Preview"
        );
        let (cancel, cancelled) = watch::channel(false);
        let (scan, scanned) = watch::channel(false);
        state.active = Some(Attempt {
            id: id.clone(),
            cancel,
            scan,
            code: None,
        });
        Ok((Guard { qr: self, id }, cancelled, scanned))
    }
    fn publish(&self, id: &str, code: api::LoginQr) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(active) = state
            .active
            .as_mut()
            .filter(|a| a.id == id && !*a.cancel.borrow())
        {
            active.code = Some(code);
        }
    }
    fn code(&self, id: &str) -> Option<api::LoginQr> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active
            .as_ref()
            .filter(|a| a.id == id)
            .and_then(|a| a.code.clone())
    }
    fn signal(&self, id: &str, scan: bool) {
        if let Some(active) = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active
            .as_mut()
            .filter(|a| a.id == id)
        {
            if scan {
                active.scan.send_replace(true);
            } else {
                active.code = None;
                active.cancel.send_replace(true);
            }
        }
    }
}
fn validate_attempt(id: &str) -> Result<()> {
    ensure!(
        id.len() <= 20
            && id
                .parse::<i64>()
                .ok()
                .is_some_and(|n| n != 0 && n.to_string() == id),
        "Некорректная попытка QR-входа"
    );
    Ok(())
}
fn grid(token: &[u8]) -> Result<api::LoginQr> {
    let matrix = tgrust::qr_login::matrix(token)?;
    Ok(api::LoginQr {
        size: matrix.size,
        rows: matrix.rows,
    })
}
impl Service {
    pub async fn qr_login(&self, key: &str, attempt: String) -> Result<api::Response> {
        let session = self.session(key, false).await?;
        let (_guard, mut cancelled, mut scanned) = session.qr.begin(attempt.clone())?;
        ensure!(
            session.step().await == LoginStep::Phone,
            "QR-вход доступен на шаге номера телефона"
        );
        let work = async {
            match &session.backend {
                Backend::Telegram(client) => {
                    let current = key.to_owned();
                    let mut except = tokio::task::spawn_blocking(move || -> Result<Vec<i64>> {
                        let mut ids: Vec<_> = storage::saved_accounts()?
                            .into_iter()
                            .filter(|p| p.key() != current)
                            .filter_map(|p| storage::account_identity(&p).map(|i| i.user_id))
                            .filter(|id| *id > 0)
                            .collect();
                        ids.sort_unstable();
                        ids.dedup();
                        Ok(ids)
                    })
                    .await??;
                    // New Preview accounts may not have a persisted GTK profile
                    // label yet. Include their already-open SQLite identity too;
                    // this does not open a second session or perform a profile RPC.
                    let clients: Vec<_> = self
                        .sessions
                        .lock()
                        .await
                        .iter()
                        .filter(|(account, _)| account.as_str() != key)
                        .filter_map(|(_, slot)| slot.get())
                        .filter_map(|session| match &session.backend {
                            Backend::Telegram(client) => Some(client.clone()),
                            Backend::Demo(_) => None,
                        })
                        .collect();
                    for client in clients {
                        if let Ok(Some(id)) = client.self_id().await
                            && let Some(id) = id.bare_id().filter(|id| *id > 0)
                        {
                            except.push(id);
                        }
                    }
                    except.sort_unstable();
                    except.dedup();
                    let (tokens, mut receiver) = mpsc::channel(1);
                    let login = client.login_by_qr(except, cancelled.clone(), tokens);
                    tokio::pin!(login);
                    loop {
                        tokio::select! {
                            result = &mut login => break result,
                            Some(token) = receiver.recv() => session.qr.publish(&attempt, grid(&token)?),
                        }
                    }
                }
                Backend::Demo(demo) => {
                    // This intentionally has no Telegram login URL, even if scanned.
                    let matrix = tgrust::qr_login::matrix_text(
                        "tgrust Preview: fictional QR demonstration",
                    )?;
                    session.qr.publish(
                        &attempt,
                        api::LoginQr {
                            size: matrix.size,
                            rows: matrix.rows,
                        },
                    );
                    tokio::select! {
                        biased;
                        _ = cancelled.changed() => Ok(LoginStep::Phone),
                        _ = scanned.changed() => { demo.lock().await.auth = LoginStep::Password; Ok(LoginStep::Password) }
                    }
                }
            }
        };
        tokio::pin!(work);
        let step = tokio::select! {
            result = &mut work => result?,
            _ = tokio::time::sleep(Duration::from_secs(300)) => {
                // Ask the existing flow to stop, rather than dropping an export
                // whose server reply may already authorize this session. Its
                // current export has the core's 18-second deadline.
                session.qr.signal(&attempt, false);
                work.await?
            }
        };
        if step == LoginStep::Authorized {
            session.start(key.to_owned(), self.events.clone());
        }
        Ok(self.connection_response(key, &session, step))
    }
    pub async fn qr_status(&self, key: &str, attempt: &str) -> Result<api::Response> {
        validate_attempt(attempt)?;
        let session = self.session(key, false).await?;
        Ok(api::Response::Qr {
            account: key.to_owned(),
            attempt: attempt.into(),
            code: session.qr.code(attempt),
        })
    }
    pub async fn cancel_qr(&self, key: &str, attempt: &str) -> Result<api::Response> {
        validate_attempt(attempt)?;
        self.session(key, false).await?.qr.signal(attempt, false);
        Ok(api::Response::Done)
    }
    pub async fn demo_scan_qr(&self, key: &str, attempt: &str) -> Result<api::Response> {
        ensure!(self.demo, "Сценарий доступен только в деморежиме");
        validate_attempt(attempt)?;
        self.session(key, false).await?.qr.signal(attempt, true);
        Ok(api::Response::Done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn scene() -> Arc<Service> {
        let service = Arc::new(Service::new(true));
        service.connect("demo").await.unwrap();
        service.restart_login("demo").await.unwrap();
        service
    }
    async fn ready(service: &Service, id: &str) -> api::LoginQr {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let api::Response::Qr {
                    code: Some(code), ..
                } = service.qr_status("demo", id).await.unwrap()
                {
                    break code;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap()
    }
    fn begin(service: &Arc<Service>, id: &str) -> JoinHandle<Result<api::Response>> {
        let service = service.clone();
        let id = id.to_owned();
        tokio::spawn(async move { service.qr_login("demo", id).await })
    }
    #[tokio::test]
    async fn qr_attempt_is_scoped_cancelled_and_never_reused() {
        let service = scene().await;
        service.connect("demo-work").await.unwrap();
        let login = begin(&service, "1");
        let code = ready(&service, "1").await;
        assert!(code.size >= 29);
        assert_eq!(format!("{code:?}"), "LoginQr([redacted])");
        assert!(matches!(
            service.qr_status("demo-work", "1").await.unwrap(),
            api::Response::Qr { code: None, .. }
        ));
        assert!(service.qr_login("demo", "2".into()).await.is_err());
        assert!(service.login("demo", "+00000000000".into()).await.is_err());
        service.cancel_qr("demo", "99").await.unwrap();
        assert!(!login.is_finished());
        service.cancel_qr("demo", "1").await.unwrap();
        assert!(matches!(
            login.await.unwrap().unwrap(),
            api::Response::Connection {
                step: api::LoginStep::Phone,
                ..
            }
        ));
        assert!(matches!(
            service.qr_status("demo", "1").await.unwrap(),
            api::Response::Qr { code: None, .. }
        ));
        assert!(service.qr_login("demo", "1".into()).await.is_err());
        let next = begin(&service, "2");
        ready(&service, "2").await;
        service.cancel_qr("demo", "1").await.unwrap();
        assert!(!next.is_finished());
        service.demo_scan_qr("demo", "2").await.unwrap();
        assert!(matches!(
            next.await.unwrap().unwrap(),
            api::Response::Connection {
                step: api::LoginStep::Password,
                ..
            }
        ));
        assert!(service.qr_login("demo", "3".into()).await.is_err());
        assert!(matches!(
            service
                .login("demo", "fictional-password".into())
                .await
                .unwrap(),
            api::Response::Connection {
                step: api::LoginStep::Authorized,
                ..
            }
        ));
    }
    #[tokio::test]
    async fn cancelling_a_caller_releases_the_qr_attempt_and_reserved_admission_survives_overload()
    {
        let service = scene().await;
        let login = begin(&service, "10");
        ready(&service, "10").await;
        let permits: Vec<_> = (0..16)
            .map(|_| service.admit(&api::Request::Startup).unwrap())
            .collect();
        let request = api::Request::CancelQr {
            account: "demo".into(),
            attempt: "10".into(),
        };
        let cleanup = service.admit(&request).unwrap();
        assert!(service.admit(&api::Request::Startup).is_err());
        service.cancel_qr("demo", "10").await.unwrap();
        login.await.unwrap().unwrap();
        drop((permits, cleanup));
        let next = begin(&service, "11");
        ready(&service, "11").await;
        next.abort();
        assert!(next.await.unwrap_err().is_cancelled());
        let session = service.session("demo", false).await.unwrap();
        session.qr.idle().unwrap();
        assert!(session.qr.code("11").is_none());
        assert!(!session.failed.load(Ordering::Acquire));
    }
    #[tokio::test(start_paused = true)]
    async fn qr_expiry_clears_the_grid_and_returns_phone_without_a_detached_worker() {
        let service = scene().await;
        let login = begin(&service, "20");
        ready(&service, "20").await;
        tokio::time::advance(Duration::from_secs(300)).await;
        assert!(matches!(
            login.await.unwrap().unwrap(),
            api::Response::Connection {
                step: api::LoginStep::Phone,
                ..
            }
        ));
        let session = service.session("demo", false).await.unwrap();
        session.qr.idle().unwrap();
        assert!(session.qr.code("20").is_none());
        let real = Service::new(false);
        assert!(real.demo_scan_qr("unused", "20").await.is_err());
    }
    #[test]
    fn qr_registry_bounds_ids_and_attempts_without_invalidating_an_active_attempt() {
        let qr = Qr::default();
        for invalid in ["", "0", "01", "+1", "9223372036854775808"] {
            assert!(qr.begin(invalid.into()).is_err());
        }
        for id in 1..=128 {
            let (guard, _, _) = qr.begin(id.to_string()).unwrap();
            drop(guard);
        }
        assert!(qr.begin("129".into()).is_err());
        qr.idle().unwrap();
    }
}
