use super::*;

const PAGE: usize = 50;
#[derive(Default)]
pub(super) struct Catalog(StdMutex<Registry>);
struct Gate {
    scope: u64,
    request: u64,
    stop: watch::Sender<bool>,
}
struct Registry {
    scope: u64,
    latest: u64,
    active: Option<Arc<Gate>>,
    issued: Option<u64>,
    current: Option<(u64, Arc<Vec<model::Contact>>)>,
}
impl Default for Registry {
    fn default() -> Self {
        Self {
            scope: 0,
            latest: 0,
            active: None,
            issued: Some(0),
            current: None,
        }
    }
}
impl Catalog {
    fn advance(registry: &mut Registry, scope: u64) -> Result<()> {
        ensure!(scope >= registry.scope, "Список контактов уже закрыт");
        if scope > registry.scope {
            if let Some(old) = registry.active.take() {
                old.stop.send_replace(true);
            }
            registry.scope = scope;
            registry.latest = 0;
            registry.current = None;
        }
        Ok(())
    }
    fn begin(&self, scope: u64, request: u64) -> Result<Arc<Gate>> {
        let mut registry = self.0.lock().unwrap_or_else(|e| e.into_inner());
        Self::advance(&mut registry, scope)?;
        ensure!(request >= registry.latest, "Список контактов заменён");
        if request == registry.latest {
            return registry.active.clone().context("Список контактов закрыт");
        }
        if let Some(old) = registry.active.take() {
            old.stop.send_replace(true);
        }
        registry.latest = request;
        registry.current = None;
        let gate = Arc::new(Gate {
            scope,
            request,
            stop: watch::channel(false).0,
        });
        registry.active = Some(gate.clone());
        Ok(gate)
    }
    fn gate(&self, scope: u64, request: u64) -> Result<Arc<Gate>> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active
            .as_ref()
            .filter(|gate| gate.scope == scope && gate.request == request)
            .cloned()
            .context("Список контактов закрыт")
    }
    fn cancel(&self, scope: u64, request: u64) {
        let mut registry = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if Self::advance(&mut registry, scope).is_err() || request < registry.latest {
            return;
        }
        registry.latest = request;
        registry.current = None;
        registry.issued = registry.issued.and_then(|id| id.checked_add(1));
        if let Some(old) = registry.active.take() {
            old.stop.send_replace(true);
        }
    }
    fn issue(&self) -> Result<u64> {
        let mut registry = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let next = registry.issued.and_then(|id| id.checked_add(1));
        registry.issued = next;
        next.context("Слишком много обновлений контактов")
    }
    pub(super) fn clear(&self) {
        let mut registry = self.0.lock().unwrap_or_else(|e| e.into_inner());
        registry.issued = registry.issued.and_then(|id| id.checked_add(1));
        registry.current = None;
        if let Some(gate) = registry.active.take() {
            gate.stop.send_replace(true);
        }
    }
    fn store(&self, gate: &Gate, id: u64, contacts: Arc<Vec<model::Contact>>) -> Result<()> {
        let mut registry = self.0.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(
            registry.issued == Some(id)
                && registry
                    .active
                    .as_ref()
                    .is_some_and(|active| std::ptr::eq(active.as_ref(), gate)),
            "Контакты уже обновлены"
        );
        registry.current = Some((id, contacts));
        Ok(())
    }
    fn get(&self, snapshot: &str) -> Result<Arc<Vec<model::Contact>>> {
        let id = snapshot
            .parse::<u64>()
            .ok()
            .filter(|id| *id > 0 && id.to_string() == snapshot)
            .context("Некорректный список контактов")?;
        let registry = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (_, contacts) = registry
            .current
            .as_ref()
            .filter(|(current, _)| *current == id)
            .context("Список контактов изменился. Обновите его")?;
        Ok(contacts.clone())
    }
}
impl Gate {
    async fn run<T>(
        &self,
        session: &Session,
        work: impl std::future::Future<Output = Result<T>>,
    ) -> Result<T> {
        ensure!(
            !*self.stop.borrow() && !*session.stop.borrow(),
            "Загрузка контактов закрыта"
        );
        let mut cancelled = self.stop.subscribe();
        let mut disconnected = session.stop.subscribe();
        tokio::select! {
            biased;
            _ = cancelled.wait_for(|stopped| *stopped) => anyhow::bail!("Загрузка контактов отменена"),
            _ = disconnected.wait_for(|stopped| *stopped) => anyhow::bail!("Соединение закрыто"),
            result = work => result,
        }
    }
}
fn attempt(value: &str) -> Result<u64> {
    value
        .parse::<u64>()
        .ok()
        .filter(|id| *id > 0 && id.to_string() == value)
        .context("Некорректная попытка загрузки контактов")
}
impl Service {
    pub async fn demo_contacts(&self, key: &str) -> Result<api::Response> {
        ensure!(self.demo, "Сценарий доступен только в деморежиме");
        let session = self.authorized(key).await?;
        let Backend::Demo(demo) = &session.backend else {
            anyhow::bail!("Нет деморежима")
        };
        let mut contacts = demo::contacts();
        for index in 0..260 {
            let mut contact = contacts[0].clone();
            contact.id = 10000 + index;
            contact.name = format!("Synthetic <b>contact {index:04}</b>");
            contact.phone = None;
            contact.usernames = vec![format!("@synthetic_{index}")];
            contact.avatar = None;
            contacts.push(contact);
        }
        let mut unavailable = contacts[0].clone();
        unavailable.id = 9000;
        unavailable.name = "ZZZ unavailable".into();
        unavailable.available = false;
        unavailable.phone = None;
        unavailable.usernames.clear();
        unavailable.avatar = None;
        contacts.push(unavailable);
        contacts.sort_by_cached_key(|contact| (contact.name.to_lowercase(), contact.id));
        demo.lock().await.contact_list = Some(Arc::new(contacts));
        Ok(api::Response::Done)
    }

    fn project_contact(
        &self,
        key: &str,
        session: &Session,
        contact: &model::Contact,
        epoch: u64,
    ) -> api::Contact {
        api::Contact {
            chat: self.project_chat(key, session, contact.chat(), epoch),
            name: contact.name.clone(),
            usernames: contact.usernames.clone(),
            phone: contact.phone.clone(),
            available: contact.available,
            is_self: contact.is_self,
        }
    }
    pub async fn contacts_page(
        &self,
        key: &str,
        owner: (&str, &str),
        refresh: bool,
        query: &str,
        snapshot: Option<&str>,
        offset: u32,
    ) -> Result<api::Response> {
        ensure!(query.len() <= 4096, "Слишком длинный запрос контактов");
        ensure!(
            snapshot.is_none_or(|_| !refresh),
            "Обновите список с первой страницы"
        );
        let session = self.authorized(key).await?;
        let (scope, request) = (self.validate_search_scope(owner.0)?, attempt(owner.1)?);
        let gate = if snapshot.is_none() {
            session.contacts.begin(scope, request)?
        } else {
            session.contacts.gate(scope, request)?
        };
        gate.run(&session, async {
            let (snapshot, contacts) = if let Some(snapshot) = snapshot {
                (snapshot.to_owned(), session.contacts.get(snapshot)?)
            } else {
                ensure!(offset == 0, "Начните с первой страницы контактов");
                let id = session.contacts.issue()?;
                let contacts = match &session.backend {
                    Backend::Telegram(client) => client.contacts(refresh).await?,
                    Backend::Demo(demo) => {
                        let mut demo = demo.lock().await;
                        let contacts = demo
                            .contact_list
                            .clone()
                            .unwrap_or_else(|| Arc::new(demo::contacts()));
                        for contact in contacts.iter().filter(|contact| contact.available) {
                            demo.extra_chats
                                .entry(contact.id)
                                .or_insert_with(|| contact.chat());
                            demo.history.entry(contact.id).or_insert_with(|| {
                                demo::history(contact.id)
                                    .into_iter()
                                    .map(|m| (m.id, m))
                                    .collect()
                            });
                        }
                        contacts
                    }
                };
                ensure!(!*session.stop.borrow(), "Соединение закрыто");
                session.contacts.store(&gate, id, contacts.clone())?;
                (id.to_string(), contacts)
            };
            let filtered: Vec<_> = contacts
                .iter()
                .filter(|contact| contact.matches(query))
                .collect();
            let total = u32::try_from(filtered.len()).context("Слишком много контактов")?;
            ensure!(offset <= total, "Некорректная страница контактов");
            let epoch = self.media.next_epoch();
            let contacts = filtered
                .into_iter()
                .skip(offset as usize)
                .take(PAGE)
                .map(|contact| self.project_contact(key, &session, contact, epoch))
                .collect::<Vec<_>>();
            let end = offset + contacts.len() as u32;
            Ok(api::Response::Contacts {
                account: key.into(),
                scope: scope.to_string(),
                request: request.to_string(),
                page: api::ContactPage {
                    snapshot,
                    query: query.into(),
                    offset,
                    total,
                    next: (end < total).then_some(end),
                    contacts,
                },
            })
        })
        .await
    }
    pub async fn resolve_contact(
        &self,
        key: &str,
        owner: (&str, &str),
        snapshot: &str,
        peer: i64,
    ) -> Result<api::Response> {
        let session = self.authorized(key).await?;
        let (scope, request) = (self.validate_search_scope(owner.0)?, attempt(owner.1)?);
        let gate = session.contacts.gate(scope, request)?;
        gate.run(&session, async {
            let contacts = session.contacts.get(snapshot)?;
            let contact = contacts
                .iter()
                .find(|c| c.id == peer && c.available)
                .context("Контакт больше недоступен")?;
            let target = model::Conversation::from(peer);
            self.check_target(key, target, false).await?;
            let chat = match &session.backend {
                Backend::Telegram(client) => client.chats_with(Some(peer)).await?,
                Backend::Demo(demo) => demo.lock().await.dialog_chats_with(Some(peer)),
            }
            .into_iter()
            .find(|chat| chat.id == peer)
            .context("Контакт больше недоступен")?;
            ensure!(!*session.stop.borrow(), "Соединение закрыто");
            // Reject a forced refresh that replaced this snapshot while metadata loaded.
            session.contacts.get(snapshot)?;
            let epoch = self.media.next_epoch();
            let mut contact = self.project_contact(key, &session, contact, epoch);
            contact.chat = self.project_chat(key, &session, chat, epoch);
            Ok(api::Response::ContactTarget {
                account: key.into(),
                scope: scope.to_string(),
                request: request.to_string(),
                snapshot: snapshot.into(),
                contact,
            })
        })
        .await
    }
    pub async fn cancel_contacts(
        &self,
        key: &str,
        scope: &str,
        request: &str,
    ) -> Result<api::Response> {
        let (scope, request) = (self.validate_search_scope(scope)?, attempt(request)?);
        let session = self.session(key, false).await?;
        session.contacts.cancel(scope, request);
        Ok(api::Response::Done)
    }
}

#[cfg(test)]
mod tests;
