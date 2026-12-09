use std::collections::VecDeque;
use std::future::Future;

use super::*;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Catalog(StdMutex<Registry>);

#[derive(Default)]
struct Registry {
    scope: u64,
    latest: u64,
    active: Option<Arc<Query>>,
}

struct Query {
    scope: u64,
    request: u64,
    text: String,
    dialog: Option<i64>,
    stop: watch::Sender<bool>,
    cursor: Mutex<Cursor>,
}

#[derive(Default)]
struct Cursor {
    source: Option<Source>,
    next: u32,
    first: Option<api::SearchBatch>,
    last: Option<api::SearchBatch>,
}

enum Source {
    Telegram(model::SearchHandle),
    Demo(VecDeque<model::SearchHit>),
}

fn request_id(value: &str) -> Result<u64> {
    value
        .parse::<u64>()
        .ok()
        .filter(|id| *id > 0 && id.to_string() == value)
        .context("Некорректная попытка поиска")
}

impl Catalog {
    fn advance_scope(registry: &mut Registry, scope: u64) -> Result<()> {
        ensure!(scope >= registry.scope, "Область поиска уже закрыта");
        if scope > registry.scope {
            if let Some(previous) = registry.active.take() {
                previous.stop.send_replace(true);
            }
            registry.scope = scope;
            registry.latest = 0;
        }
        Ok(())
    }
    fn start(
        &self,
        scope: u64,
        request: u64,
        text: String,
        dialog: Option<i64>,
    ) -> Result<Arc<Query>> {
        let mut registry = self.0.lock().unwrap_or_else(|e| e.into_inner());
        Self::advance_scope(&mut registry, scope)?;
        ensure!(request >= registry.latest, "Поиск уже заменён");
        if request == registry.latest {
            let query = registry.active.as_ref().context("Поиск отменён")?;
            ensure!(
                query.text == text && query.dialog == dialog,
                "Попытка поиска изменена"
            );
            return Ok(query.clone());
        }
        if let Some(previous) = registry.active.take() {
            previous.stop.send_replace(true);
        }
        let query = Arc::new(Query {
            scope,
            request,
            text,
            dialog,
            stop: watch::channel(false).0,
            cursor: Mutex::default(),
        });
        registry.latest = request;
        registry.active = Some(query.clone());
        Ok(query)
    }

    fn get(&self, scope: u64, request: u64) -> Result<Arc<Query>> {
        let registry = self.0.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(registry.scope == scope, "Область поиска уже закрыта");
        registry
            .active
            .as_ref()
            .filter(|query| query.request == request)
            .cloned()
            .context("Поиск закрыт или заменён")
    }

    fn cancel(&self, scope: u64, request: u64) {
        let mut registry = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if Self::advance_scope(&mut registry, scope).is_err() {
            return;
        }

        if request < registry.latest {
            return;
        }
        registry.latest = request;
        if let Some(previous) = registry.active.take() {
            previous.stop.send_replace(true);
        }
    }
}

fn project(hit: model::SearchHit) -> api::SearchHit {
    let summary = if hit.message.ephemeral {
        "Самоуничтожающееся сообщение".into()
    } else {
        hit.message
            .reply_preview()
            .text
            .chars()
            .take(1024)
            .collect()
    };
    let target = model::Conversation {
        chat: hit.chat.id,
        topic: hit
            .chat
            .forum
            .then(|| hit.message.topic.unwrap_or(model::GENERAL_TOPIC)),
    };
    let mut chat = api::Chat::from(hit.chat);
    chat.title = chat.title.chars().take(256).collect();
    api::SearchHit {
        chat,
        target: target.into(),
        message: hit.message.id,
        sender: hit.message.sender.chars().take(256).collect(),
        summary,
        timestamp: hit.message.timestamp as f64,
        ephemeral: hit.message.ephemeral,
    }
}

impl Query {
    async fn page(&self, session: &Session, page: u32) -> Result<api::SearchBatch> {
        self.run(session, self.fetch(session, page)).await
    }

    async fn run<T>(&self, session: &Session, work: impl Future<Output = Result<T>>) -> Result<T> {
        ensure!(
            !*self.stop.borrow() && !*session.stop.borrow(),
            "Поиск закрыт"
        );
        let mut stop = self.stop.subscribe();
        let mut disconnected = session.stop.subscribe();
        tokio::select! {
            biased;
            _ = stop.wait_for(|stopped| *stopped) => anyhow::bail!("Поиск отменён"),
            _ = disconnected.wait_for(|stopped| *stopped) => anyhow::bail!("Соединение закрыто"),
            result = work => result,
        }
    }

    async fn fetch(&self, session: &Session, page: u32) -> Result<api::SearchBatch> {
        let mut cursor = self.cursor.lock().await;
        if let Some(cached) = cursor
            .first
            .as_ref()
            .filter(|batch| page == batch.page)
            .or_else(|| cursor.last.as_ref().filter(|batch| page == batch.page))
        {
            return Ok(cached.clone());
        }
        ensure!(page == cursor.next, "Запросите следующую страницу поиска");
        ensure!(
            cursor.last.as_ref().is_none_or(|batch| batch.has_more),
            "Поиск завершён"
        );
        let next = page
            .checked_add(1)
            .context("Слишком много страниц поиска")?;
        if cursor.source.is_none() {
            cursor.source = Some(match &session.backend {
                Backend::Telegram(client) => {
                    Source::Telegram(client.search(&self.text, self.dialog).await?)
                }
                Backend::Demo(demo) => {
                    let demo = demo.lock().await;
                    let query = self.text.to_lowercase();
                    let mut hits: Vec<_> = demo
                        .dialog_chats()
                        .into_iter()
                        .chain(demo.extra_chats.values().cloned())
                        .filter(|chat| self.dialog.is_none_or(|id| chat.id == id))
                        .flat_map(|chat| {
                            demo.history
                                .get(&chat.id)
                                .into_iter()
                                .flat_map(|history| history.values())
                                .filter(|message| message.text.to_lowercase().contains(&query))
                                .map(move |message| model::SearchHit {
                                    chat: chat.clone(),
                                    message: message.clone(),
                                })
                        })
                        .collect();
                    hits.sort_by_key(|hit| {
                        std::cmp::Reverse((hit.message.timestamp, hit.message.id, hit.chat.id))
                    });
                    Source::Demo(hits.into())
                }
            });
        }
        let found = match cursor.source.as_mut().unwrap() {
            Source::Telegram(handle) => handle.next_page().await?,
            Source::Demo(hits) => model::SearchPage {
                hits: hits
                    .drain(..hits.len().min(model::SEARCH_PAGE_SIZE))
                    .collect(),
                has_more: !hits.is_empty(),
            },
        };
        ensure!(
            !*self.stop.borrow() && !*session.stop.borrow(),
            "Поиск закрыт"
        );
        let batch = api::SearchBatch {
            page,
            hits: found.hits.into_iter().map(project).collect(),
            has_more: found.has_more,
        };
        if page == 0 {
            cursor.first = Some(batch.clone());
        }
        cursor.next = next;
        cursor.last = Some(batch.clone());
        Ok(batch)
    }
}

impl Service {
    pub(super) fn validate_search_scope(&self, value: &str) -> Result<u64> {
        value
            .parse::<u64>()
            .ok()
            .filter(|id| {
                id.to_string() == value && *id <= self.next_search_scope.load(Ordering::SeqCst)
            })
            .context("Некорректная область поиска")
    }
    pub async fn demo_search(&self, key: &str, replaced: bool) -> Result<api::Response> {
        ensure!(self.demo, "Сценарий доступен только в деморежиме");
        let session = self.authorized(key).await?;
        let Backend::Demo(demo) = &session.backend else {
            anyhow::bail!("Нет деморежима")
        };
        let mut demo = demo.lock().await;
        if replaced {
            for (chat, id) in [(1, 6160), (151, 15001)] {
                if let Some(history) = demo.history.get_mut(&chat) {
                    history.remove(&id);
                }
            }
            return Ok(api::Response::Done);
        }
        let mut template = demo::history(1)
            .into_iter()
            .find(|message| {
                message.attachment.is_none()
                    && message.poll.is_none()
                    && message.sticker.is_none()
                    && !message.ephemeral
            })
            .context("Нет демошаблона")?;
        template.outgoing = false;
        template.self_authored = false;
        template.sender = "Synthetic <b>author</b>".into();
        template.reply_to = None;
        template.reply_preview = None;
        template.styles.clear();
        template.links.clear();
        template.reactions.clear();
        template.can_edit = false;
        template.can_delete = true;
        let mut history = BTreeMap::new();
        for id in 6001..=6160 {
            let mut message = template.clone();
            message.id = id;
            message.timestamp = demo::now() + i64::from(id);
            message.text =
                format!("Synthetic needle {id} <script>window.__searchUnsafe=true</script>");
            history.insert(id, message);
        }
        let concealed = history.get_mut(&6149).unwrap();
        concealed.text = "Synthetic needle concealed search text".into();
        concealed.styles = vec![model::TextSpan {
            range: 17..concealed.text.len(),
            style: model::TextStyle::Spoiler,
        }];
        let timed = history.get_mut(&6150).unwrap();
        timed.ephemeral = true;
        timed.text = "Synthetic timed needle".into();
        demo.history.insert(1, history);
        demo.history.insert(
            5,
            (6040..6045)
                .map(|id| {
                    let mut message = template.clone();
                    message.id = id;
                    message.timestamp = demo::now() + i64::from(id);
                    message.text = format!("Other synthetic needle {id}");
                    (id, message)
                })
                .collect(),
        );
        demo.history.insert(
            demo::FORUM_CHAT,
            [(14001, 100), (14002, 200), (14003, model::GENERAL_TOPIC)]
                .into_iter()
                .map(|(id, topic)| {
                    let mut message = template.clone();
                    message.id = id;
                    message.topic = Some(topic);
                    message.timestamp = demo::now() + i64::from(id);
                    message.text = format!("Synthetic forum needle {topic}");
                    (id, message)
                })
                .collect(),
        );
        let mut external = demo::chats().into_iter().find(|chat| chat.id == 5).unwrap();
        external.id = 151;
        external.title = "<b>Synthetic external</b>".into();
        external.read_inbox_max_id = 0;
        demo.extra_chats.insert(151, external);
        let mut message = template;
        message.id = 15001;
        message.timestamp = demo::now() + 15001;
        message.text = "Synthetic external needle".into();
        demo.history.insert(151, BTreeMap::from([(15001, message)]));
        demo.next = demo.next.max(16000);
        Ok(api::Response::Done)
    }

    pub async fn resolve_search(
        &self,
        key: &str,
        scope: &str,
        request: &str,
        dialog: i64,
        message: i32,
    ) -> Result<api::Response> {
        let scope = self.validate_search_scope(scope)?;
        let request = request_id(request)?;
        ensure!(dialog != 0 && message > 0, "Некорректный результат поиска");
        let session = self.authorized(key).await?;
        let query = session.search.get(scope, request)?;
        ensure!(
            query.dialog.is_none_or(|id| id == dialog),
            "Результат относится к другому чату"
        );
        let hit = query
            .run(&session, async {
                let (chat, mut original) = match &session.backend {
                    Backend::Telegram(client) => {
                        let chat = client
                            .chats_with(Some(dialog))
                            .await?
                            .into_iter()
                            .find(|chat| chat.id == dialog)
                            .context("Чат больше недоступен")?;
                        let original = client
                            .history_around(dialog, message)
                            .await?
                            .0
                            .into_iter()
                            .find(|item| item.id == message)
                            .context("Сообщение больше недоступно")?;
                        (chat, original)
                    }
                    Backend::Demo(demo) => {
                        let demo = demo.lock().await;
                        let chat = demo
                            .dialog_chats_with(Some(dialog))
                            .into_iter()
                            .find(|chat| chat.id == dialog)
                            .context("Чат больше недоступен")?;
                        let original = demo
                            .history
                            .get(&dialog)
                            .and_then(|history| history.get(&message))
                            .cloned()
                            .context("Сообщение больше недоступно")?;
                        (chat, original)
                    }
                };
                if chat.forum {
                    original.topic = Some(original.topic.unwrap_or(model::GENERAL_TOPIC));
                }
                let target = model::Conversation {
                    chat: dialog,
                    topic: original.topic,
                };
                self.check_target(key, target, false).await?;
                scoped_message(original.clone(), target)?;
                Ok(project(model::SearchHit {
                    chat,
                    message: original,
                }))
            })
            .await?;
        Ok(api::Response::SearchTarget {
            account: key.into(),
            scope: scope.to_string(),
            request: request.to_string(),
            hit,
        })
    }

    pub async fn search_messages(
        &self,
        key: &str,
        scope: &str,
        request: &str,
        text: &str,
        dialog: Option<i64>,
    ) -> Result<api::Response> {
        let scope = self.validate_search_scope(scope)?;
        let request = request_id(request)?;
        let text = text.trim();
        ensure!(
            !text.is_empty() && text.len() <= 4096,
            "Введите запрос длиной до 4096 байт"
        );
        ensure!(dialog != Some(0), "Некорректный чат поиска");
        let session = self.authorized(key).await?;
        let query = session.search.start(scope, request, text.into(), dialog)?;
        self.search_response(key, &session, query, 0).await
    }

    pub async fn search_page(
        &self,
        key: &str,
        scope: &str,
        request: &str,
        page: u32,
    ) -> Result<api::Response> {
        let scope = self.validate_search_scope(scope)?;
        let request = request_id(request)?;
        let session = self.authorized(key).await?;
        let query = session.search.get(scope, request)?;
        self.search_response(key, &session, query, page).await
    }

    async fn search_response(
        &self,
        key: &str,
        session: &Session,
        query: Arc<Query>,
        page: u32,
    ) -> Result<api::Response> {
        let batch = query.page(session, page).await?;
        Ok(api::Response::MessagesFound {
            account: key.into(),
            scope: query.scope.to_string(),
            request: query.request.to_string(),
            query: query.text.clone(),
            dialog: query.dialog.map(|id| id.to_string()),
            batch,
        })
    }

    pub async fn cancel_search(
        &self,
        key: &str,
        scope: &str,
        request: &str,
    ) -> Result<api::Response> {
        let scope = self.validate_search_scope(scope)?;
        let request = request_id(request)?;
        let session = self.session(key, false).await?;
        session.search.cancel(scope, request);
        Ok(api::Response::Done)
    }
}
