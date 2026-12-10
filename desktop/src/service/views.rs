use super::*;

pub(super) struct Reads<T = api::PeerProfile, S = Option<api::ProfileSource>>(
    pub(super) StdMutex<Reading<T, S>>,
);
pub(super) struct Reading<T, S> {
    pub(super) scope: u64,
    pub(super) latest: u64,
    pub(super) active: Option<Arc<Read<T, S>>>,
}
impl<T, S> Default for Reads<T, S> {
    fn default() -> Self {
        Self(StdMutex::new(Reading {
            scope: 0,
            latest: 0,
            active: None,
        }))
    }
}
pub(super) struct Read<T, S = Option<api::ProfileSource>> {
    pub(super) scope: u64,
    pub(super) request: u64,
    source: S,
    pub(super) value: Mutex<Option<T>>,
    pub(super) stop: watch::Sender<bool>,
}
impl<T, S: PartialEq> Reads<T, S> {
    fn advance(state: &mut Reading<T, S>, scope: u64) -> Result<()> {
        ensure!(scope >= state.scope, "Окно уже закрыто");
        if scope > state.scope {
            if let Some(old) = state.active.take() {
                old.stop.send_replace(true);
            }
            state.scope = scope;
            state.latest = 0;
        }
        Ok(())
    }
    pub(super) fn begin(&self, scope: u64, request: u64, source: S) -> Result<Arc<Read<T, S>>> {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        Self::advance(&mut state, scope)?;
        ensure!(request >= state.latest, "Окно уже заменено");
        if request == state.latest {
            let active = state.active.as_ref().context("Окно закрыто")?;
            ensure!(active.source == source, "Источник окна изменён");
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
    pub(super) fn cancel(&self, scope: u64, request: u64) {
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
impl<T, S: PartialEq> Reads<T, S> {
    pub(super) fn current(&self, scope: u64, request: u64) -> Result<Arc<Read<T, S>>> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active
            .as_ref()
            .filter(|active| active.scope == scope && active.request == request)
            .cloned()
            .context("Окно закрыто")
    }
}
impl<T, S> Read<T, S> {
    pub(super) async fn run<R>(
        &self,
        session: &Session,
        work: impl std::future::Future<Output = Result<R>>,
    ) -> Result<R> {
        let mut cancelled = self.stop.subscribe();
        let mut disconnected = session.stop.subscribe();
        ensure!(
            !*cancelled.borrow() && !*disconnected.borrow(),
            "Окно закрыто"
        );
        tokio::select! {
            biased;
            _=cancelled.wait_for(|stop|*stop)=>anyhow::bail!("Загрузка отменена"),
            _=disconnected.wait_for(|stop|*stop)=>anyhow::bail!("Соединение закрыто"),
            result=work=>result,
        }
    }
}
pub(super) fn request(value: &str) -> Result<u64> {
    value
        .parse::<u64>()
        .ok()
        .filter(|id| *id > 0 && id.to_string() == value)
        .context("Некорректный запрос окна")
}
