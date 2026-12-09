//! Connection lifetime contract: eight account slots (Service), one serialized
//! initializer per slot, sixteen data IPC calls and four reserved local cleanup calls. Replacement stops
//! admission to the old session, cancels its calls, joins workers within 2 s (+
//! 500 ms abort grace), waits up to 5 s for leases and probes the existing session
//! lock for up to 5 s. No new Telegram client opens before old ownership ends.
use std::future::Future;
use std::time::Duration;

use super::*;

#[derive(Default)]
pub(super) struct Slot {
    current: StdMutex<Option<Arc<Session>>>,
    initialization: Mutex<()>,
}

impl Slot {
    pub fn get(&self) -> Option<Arc<Session>> {
        self.current
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub async fn get_or_connect<F, R, CF, RF>(&self, create: F, retire: R) -> Result<Arc<Session>>
    where
        F: FnOnce() -> CF,
        R: FnOnce(Arc<Session>) -> RF,
        CF: Future<Output = Result<Arc<Session>>>,
        RF: Future<Output = Result<()>>,
    {
        let _initializing = self.initialization.lock().await;
        if let Some(session) = self.get()
            && session.is_live()
        {
            return Ok(session);
        }
        let previous = self
            .current
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(previous) = previous {
            retire(previous).await?;
        }
        let session = create().await?;
        *self.current.lock().unwrap_or_else(|e| e.into_inner()) = Some(session.clone());
        Ok(session)
    }
}

struct Tasks(Vec<JoinHandle<()>>);
impl Drop for Tasks {
    fn drop(&mut self) {
        for task in &self.0 {
            task.abort();
        }
    }
}

impl Session {
    pub fn is_live(&self) -> bool {
        !self.failed.load(Ordering::Acquire) && !*self.stop.borrow()
    }

    pub(super) fn start(&self, account: String, events: broadcast::Sender<CoreEvent>) {
        if !self.is_live() || self.started.swap(true, Ordering::AcqRel) {
            return;
        }
        let Backend::Telegram(client) = &self.backend else {
            return;
        };
        let client = client.clone();
        let stop = self.stop.clone();
        let failed = self.failed.clone();
        let connection = self.connection.to_string();
        let supervisor = tokio::spawn(async move {
            if *stop.borrow() {
                return;
            }
            let mut workers = tokio::task::JoinSet::<Result<()>>::new();
            let mut changes = client.changes();
            let mut watch_stop = stop.subscribe();
            let watch_failed = failed.clone();
            let watch_account = account.clone();
            let watch_connection = connection.clone();
            let watch_events = events.clone();
            workers.spawn(async move {
                loop {
                    if *watch_stop.borrow() { return Ok(()); }
                    tokio::select! {
                        biased;
                        _ = watch_stop.changed() => return Ok(()),
                        result = changes.changed() => {
                            if result.is_err() { return Ok(()); }
                            let status = *changes.borrow_and_update();
                            if watch_failed.load(Ordering::Acquire) || *watch_stop.borrow() { return Ok(()); }
                            let _ = watch_events.send(CoreEvent { blocked_revision:None, account: watch_account.clone(), connection: Some(watch_connection.clone()), failed: false, revision: status.revision.to_string(), reconnecting: status.reconnecting, error: None });
                        }
                    }
                }
            });
            let mut blocked = client.blocked_changes();
            let mut block_stop = stop.subscribe();
            let block_status = stop.clone();
            let block_failed = failed.clone();
            let block_account = account.clone();
            let block_connection = connection.clone();
            let block_events = events.clone();
            workers.spawn(async move {
                loop {
                    tokio::select! {
                        biased;
                        _=block_stop.wait_for(|stopped|*stopped)=>return Ok(()),
                        changed=blocked.changed()=>{
                            if changed.is_err(){return Ok(());}
                            let revision=*blocked.borrow_and_update();
                            if *block_status.borrow() || block_failed.load(Ordering::Acquire){return Ok(());}
                            let _=block_events.send(CoreEvent{account:block_account.clone(),connection:Some(block_connection.clone()),failed:false,revision:"0".into(),reconnecting:false,error:None,blocked_revision:Some(revision.to_string())});
                        }
                    }
                }
            });
            let listener_stop = stop.subscribe();
            workers.spawn(async move {
                if *listener_stop.borrow() {
                    return Ok(());
                }
                tgrust::updates::run(client, listener_stop).await
            });
            supervise(account, connection, failed, stop, events, workers).await;
        });
        self.tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(supervisor);
    }
}

async fn supervise(
    account: String,
    connection: String,
    failed: Arc<AtomicBool>,
    stop: watch::Sender<bool>,
    events: broadcast::Sender<CoreEvent>,
    mut workers: tokio::task::JoinSet<Result<()>>,
) {
    let mut cancelled = stop.subscribe();
    if !*cancelled.borrow() {
        tokio::select! {
            biased;
            _ = cancelled.changed() => {},
            _ = workers.join_next() => {
                // Both errors and unexpected normal exits are terminal. JoinSet
                // also reports a panic; no failed worker is silently detached.
                if !*stop.borrow() { publish_failure(account, connection, &failed, &stop, &events); }
            }
        }
    }
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        while workers.join_next().await.is_some() {}
    })
    .await;
    workers.shutdown().await;
}

impl Session {
    async fn stop_and_join(&self) -> Result<()> {
        self.stop.send_replace(true);
        let mut tasks = Tasks(std::mem::take(
            &mut *self.tasks.lock().unwrap_or_else(|e| e.into_inner()),
        ));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        for task in &mut tasks.0 {
            if tokio::time::timeout_at(deadline, &mut *task).await.is_err() {
                task.abort();
                tokio::time::timeout(Duration::from_millis(500), &mut *task)
                    .await
                    .context("Завершение соединения заняло слишком много времени")?
                    .ok();
            }
        }
        Ok(())
    }
}

impl Service {
    pub async fn with_connection<F>(
        &self,
        account: Option<&str>,
        connection: Option<&str>,
        work: F,
    ) -> Result<api::Response>
    where
        F: Future<Output = Result<api::Response>>,
    {
        let Some(account) = account else {
            return work.await;
        };
        let session = self.session(account, false).await?;
        ensure!(
            connection == Some(session.connection.to_string().as_str()),
            "Соединение аккаунта изменилось. Повторите запрос"
        );
        let mut stop = session.stop.subscribe();
        ensure!(!*stop.borrow(), "Соединение аккаунта завершено");
        let result = tokio::select! {
            biased;
            _ = stop.changed() => Err(anyhow::anyhow!("Соединение аккаунта изменилось. Повторите запрос")),
            result = work => result,
        };
        // Keep the lease alive through dispatch: a replacement cannot be installed
        // while an earlier call could still look up the previous slot.
        drop(session);
        result
    }

    pub(super) async fn retire_session(&self, key: &str, session: Arc<Session>) -> Result<()> {
        session.stop.send_replace(true);
        self.playback.clear_connection(key, session.connection);
        self.media.clear_connection(key, session.connection);
        let mut released = session.released.subscribe();
        session.stop_and_join().await?;
        drop(session);
        tokio::time::timeout(Duration::from_secs(5), async {
            while !*released.borrow_and_update() {
                released
                    .changed()
                    .await
                    .context("Соединение не завершилось")?;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await
        .context("Ожидается завершение запросов аккаунта")??;
        if !self.demo {
            let profile = model::AccountProfile::parse(key).context("Некорректный аккаунт")?;
            // SenderPool owns another session-lock clone. Drop may request an
            // asynchronous abort; prove release using the unchanged core lock API.
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let profile = profile.clone();
                    if tokio::task::spawn_blocking(move || {
                        storage::open_session_file(&profile, false)
                    })
                    .await?
                    .is_ok()
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Ok::<_, anyhow::Error>(())
            })
            .await
            .context("Файл сессии ещё занят; подключение будет повторено")??;
        }
        Ok(())
    }

    pub async fn demo_disconnect(&self, key: &str) -> Result<api::Response> {
        ensure!(self.demo, "Демонстрационный режим");
        let session = self.session(key, false).await?;
        publish_failure(
            key.into(),
            session.connection.to_string(),
            &session.failed,
            &session.stop,
            &self.events,
        );
        Ok(api::Response::Done)
    }

    pub async fn demo_expire(&self, key: &str) -> Result<api::Response> {
        ensure!(self.demo, "Демонстрационный режим");
        let session = self.session(key, false).await?;
        if let Backend::Demo(demo) = &session.backend {
            demo.lock().await.auth = LoginStep::Phone;
        }
        self.demo_disconnect(key).await
    }
}

fn publish_failure(
    account: String,
    connection: String,
    failed: &AtomicBool,
    stop: &watch::Sender<bool>,
    events: &broadcast::Sender<CoreEvent>,
) {
    if failed.swap(true, Ordering::AcqRel) {
        return;
    }
    stop.send_replace(true);
    let _ = events.send(CoreEvent {
        blocked_revision: None,
        account,
        connection: Some(connection),
        failed: true,
        revision: "0".into(),
        reconnecting: false,
        error: Some("Поток обновлений остановлен. Подключение будет восстановлено".into()),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use tokio::sync::oneshot;

    struct Active(Arc<AtomicUsize>);
    impl Active {
        fn new(count: Arc<AtomicUsize>) -> Self {
            count.fetch_add(1, Ordering::SeqCst);
            Self(count)
        }
    }
    impl Drop for Active {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn concurrent_connects_share_one_generation_and_recovery_keeps_server_data_and_ids() {
        let service = Service::new(true);
        let (a, b, c) = tokio::join!(
            service.connect("demo"),
            service.connect("demo"),
            service.connect("demo")
        );
        for response in [a, b, c] {
            let api::Response::Connection {
                connection, step, ..
            } = response.unwrap()
            else {
                panic!()
            };
            assert_eq!(connection, "1");
            assert!(matches!(step, api::LoginStep::Authorized));
        }
        let body = api::Submission {
            text: "Synthetic durable send".into(),
            spans: vec![],
            nonces: vec!["930".into()],
            uploads: vec![],
            reply_to: None,
        };
        let api::Response::Sent { messages, .. } =
            service.send("demo", 1, body.clone()).await.unwrap()
        else {
            panic!()
        };
        let mut events = service.events.subscribe();
        service.demo_disconnect("demo").await.unwrap();
        let failed = events.recv().await.unwrap();
        assert!(failed.failed);
        assert_eq!(failed.connection.as_deref(), Some("1"));
        assert!(service.chats("demo").await.is_err());
        let api::Response::Connection {
            connection, step, ..
        } = service.connect("demo").await.unwrap()
        else {
            panic!()
        };
        assert_eq!(connection, "2");
        assert!(matches!(step, api::LoginStep::Authorized));
        let api::Response::Sent {
            messages: repeated, ..
        } = service.send("demo", 1, body).await.unwrap()
        else {
            panic!()
        };
        assert_eq!(repeated[0].id, messages[0].id);
        let polled = AtomicUsize::new(0);
        assert!(
            service
                .with_connection(Some("demo"), Some("1"), async {
                    polled.fetch_add(1, Ordering::SeqCst);
                    Ok(api::Response::Done)
                })
                .await
                .is_err()
        );
        assert_eq!(polled.load(Ordering::SeqCst), 0);
        assert!(
            service
                .with_connection(Some("demo"), Some("2"), async { Ok(api::Response::Done) })
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn replacement_cancels_leases_and_joins_lock_owner_before_factory_runs() {
        struct FileOwner(std::fs::File);
        impl Drop for FileOwner {
            fn drop(&mut self) {
                let _ = self.0.unlock();
            }
        }
        let service = Arc::new(Service::new(true));
        service.connect("demo").await.unwrap();
        let old = service.session("demo", false).await.unwrap();
        let weak = Arc::downgrade(&old);
        let file = tempfile::NamedTempFile::new().unwrap();
        let locked = std::fs::File::open(file.path()).unwrap();
        locked.try_lock().unwrap();
        let mut stop = old.stop.subscribe();
        let (worker_ready, ready) = oneshot::channel();
        let (flush_started, flushing) = oneshot::channel();
        let (flush, finish_flush) = oneshot::channel();
        old.tasks.lock().unwrap().push(tokio::spawn(async move {
            let _file = FileOwner(locked);
            worker_ready.send(()).unwrap();
            stop.changed().await.unwrap();
            flush_started.send(()).unwrap();
            let _ = finish_flush.await;
        }));
        ready.await.unwrap();
        drop(old);
        let active = Arc::new(AtomicUsize::new(0));
        let (entered, request_started) = oneshot::channel();
        let task_service = service.clone();
        let task_active = active.clone();
        let request = tokio::spawn(async move {
            task_service
                .with_connection(Some("demo"), Some("1"), async move {
                    let _active = Active::new(task_active);
                    entered.send(()).unwrap();
                    std::future::pending().await
                })
                .await
        });
        request_started.await.unwrap();
        service.demo_disconnect("demo").await.unwrap();
        assert!(request.await.unwrap().is_err());
        assert_eq!(active.load(Ordering::SeqCst), 0);
        flushing.await.unwrap();
        let slot = service.sessions.lock().await["demo"].clone();
        let factory_service = service.clone();
        let retire_service = service.clone();
        let path = file.path().to_path_buf();
        let factory_count = Arc::new(AtomicUsize::new(0));
        let count = factory_count.clone();
        let (retiring, retire_started) = oneshot::channel();
        let replacement = tokio::spawn(async move {
            slot.get_or_connect(
                || async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    let probe = std::fs::File::open(path).unwrap();
                    probe
                        .try_lock()
                        .expect("replacement opened before the previous owner released the file");
                    let _file = FileOwner(probe);
                    factory_service.create_session("demo").await
                },
                |old| async move {
                    retiring.send(()).unwrap();
                    retire_service.retire_session("demo", old).await
                },
            )
            .await
        });
        retire_started.await.unwrap();
        assert_eq!(factory_count.load(Ordering::SeqCst), 0);
        flush.send(()).unwrap();
        let session = tokio::time::timeout(Duration::from_secs(5), replacement)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(session.connection, 2);
        assert_eq!(weak.strong_count(), 0);
        assert_eq!(factory_count.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn supervisor_propagates_errors_unexpected_exit_and_panic_and_reaps_other_workers() {
        for mode in 0..3 {
            let stop = watch::channel(false).0;
            let failed = Arc::new(AtomicBool::new(false));
            let (events, mut event) = broadcast::channel(4);
            let active = Arc::new(AtomicUsize::new(0));
            let mut workers = tokio::task::JoinSet::<Result<()>>::new();
            let (ready, ready_rx) = oneshot::channel();
            let (fail, failure) = oneshot::channel();
            let mut other_stop = stop.subscribe();
            let other_count = active.clone();
            workers.spawn(async move {
                let _active = Active::new(other_count);
                ready.send(()).unwrap();
                other_stop.changed().await.unwrap();
                Ok(())
            });
            workers.spawn(async move {
                failure.await.unwrap();
                match mode {
                    0 => Err(anyhow::anyhow!("synthetic error")),
                    1 => Ok(()),
                    _ => panic!("synthetic worker panic"),
                }
            });
            let task = tokio::spawn(supervise(
                "demo".into(),
                "7".into(),
                failed.clone(),
                stop.clone(),
                events,
                workers,
            ));
            ready_rx.await.unwrap();
            fail.send(()).unwrap();
            tokio::time::timeout(Duration::from_secs(5), task)
                .await
                .unwrap()
                .unwrap();
            assert!(failed.load(Ordering::Acquire));
            assert!(*stop.borrow());
            let update = event.recv().await.unwrap();
            assert!(update.failed);
            assert_eq!(update.connection.as_deref(), Some("7"));
            assert_eq!(active.load(Ordering::SeqCst), 0);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn shutdown_deadline_aborts_and_joins_a_non_cooperative_async_worker() {
        let service = Service::new(true);
        service.connect("demo").await.unwrap();
        let session = service.session("demo", false).await.unwrap();
        let active = Arc::new(AtomicUsize::new(0));
        let count = active.clone();
        let (ready, ready_rx) = oneshot::channel();
        session.tasks.lock().unwrap().push(tokio::spawn(async move {
            let _active = Active::new(count);
            ready.send(()).unwrap();
            std::future::pending::<()>().await;
        }));
        ready_rx.await.unwrap();
        session.stop_and_join().await.unwrap();
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert!(!session.is_live());
    }

    #[tokio::test]
    async fn local_cleanup_survives_full_data_budget_and_a_failed_session() {
        let service = Service::new(true);
        service.connect("demo").await.unwrap();
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), b"synthetic local original").unwrap();
        let owner = service.upload_owner("demo", 1).await.unwrap();
        let files = service
            .uploads
            .begin(owner.clone(), "draft".into())
            .unwrap()
            .load(vec![file.path().to_owned()], api::UploadKind::File)
            .await
            .unwrap();
        let data: Vec<_> = (0..16)
            .map(|_| {
                service
                    .admit(&api::Request::Chats {
                        account: "demo".into(),
                    })
                    .unwrap()
            })
            .collect();
        assert!(
            service
                .admit(&api::Request::Chats {
                    account: "demo".into()
                })
                .is_err()
        );
        service.demo_disconnect("demo").await.unwrap();
        let request = api::Request::ReleaseUploads {
            account: "demo".into(),
            chat: model::Conversation::from(1_i64).into(),
            tokens: vec![files[0].token.clone()],
        };
        let _cleanup = service.admit(&request).unwrap();
        assert!(request.connection_account().is_none());
        let wrong_owner = service.local_upload_owner("demo", 2).unwrap();
        service
            .uploads
            .release(&wrong_owner, &[files[0].token.clone()])
            .unwrap();
        assert!(
            service
                .uploads
                .get(&owner, &[files[0].token.clone()])
                .is_ok()
        );
        let local_owner = service.local_upload_owner("demo", 1).unwrap();
        service
            .uploads
            .release(&local_owner, &[files[0].token.clone()])
            .unwrap();
        assert!(
            service
                .uploads
                .get(&owner, &[files[0].token.clone()])
                .is_err()
        );
        assert_eq!(
            std::fs::read(file.path()).unwrap(),
            b"synthetic local original"
        );
        drop(data);
    }

    #[tokio::test]
    async fn expired_authorization_revokes_only_its_account_uploads_and_waits_for_explicit_login() {
        let service = Service::new(true);
        service.connect("demo").await.unwrap();
        service.connect("demo-work").await.unwrap();
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), b"synthetic draft").unwrap();
        let owner = service.upload_owner("demo", 1).await.unwrap();
        let other = service.upload_owner("demo-work", 1).await.unwrap();
        let a = service
            .uploads
            .begin(owner.clone(), "old".into())
            .unwrap()
            .load(vec![file.path().to_owned()], api::UploadKind::File)
            .await
            .unwrap();
        let b = service
            .uploads
            .begin(other.clone(), "other".into())
            .unwrap()
            .load(vec![file.path().to_owned()], api::UploadKind::File)
            .await
            .unwrap();
        service.demo_expire("demo").await.unwrap();
        let api::Response::Connection {
            step, connection, ..
        } = service.connect("demo").await.unwrap()
        else {
            panic!()
        };
        assert!(matches!(step, api::LoginStep::Phone));
        assert!(service.uploads.get(&owner, &[a[0].token.clone()]).is_err());
        assert!(service.uploads.get(&other, &[b[0].token.clone()]).is_ok());
        assert!(service.chats("demo").await.is_err());
        for (value, expected) in [
            ("+00000000000", LoginStep::Code),
            ("00000", LoginStep::Password),
            ("synthetic-password", LoginStep::Authorized),
        ] {
            let api::Response::Connection {
                connection: next, ..
            } = service.login("demo", value.into()).await.unwrap()
            else {
                panic!()
            };
            assert_eq!(connection, next);
            assert_eq!(
                service.session("demo", false).await.unwrap().step().await,
                expected
            );
        }
        assert!(service.chats("demo").await.is_ok());
        assert_eq!(std::fs::read(file.path()).unwrap(), b"synthetic draft");
    }
}
