use super::*;

impl Demo {
    fn base_cursor(&mut self, target: model::Conversation) -> Result<i32> {
        if let Some(topic) = target.topic {
            let metadata = self
                .forums
                .entry(target.chat)
                .or_insert_with(|| demo::ForumTopics::for_chat(target.chat))
                .topic(topic)
                .context("Тема больше недоступна")?;
            // Normalize the synthetic fixture's cursor to its advertised unread count.
            Ok(demo::history(target.chat)
                .iter()
                .filter(|message| message.topic == Some(topic) && !message.outgoing)
                .rev()
                .nth(metadata.unread.max(0) as usize)
                .map_or(0, |message| message.id))
        } else {
            Ok(self
                .chat_template(target.chat)
                .context("Чат недоступен")?
                .read_inbox_max_id)
        }
    }
    fn unread_after(&self, target: model::Conversation, cursor: i32) -> i32 {
        self.history
            .get(&target.chat)
            .into_iter()
            .flat_map(|history| history.values())
            .filter(|message| {
                message.topic == target.topic && !message.outgoing && message.id > cursor
            })
            .count() as i32
    }
    pub(super) fn dialog_unread(&self, chat: i64) -> i32 {
        let Some(base) = self.chat_template(chat) else {
            return 0;
        };
        if !base.forum {
            return self.unread_after(
                chat.into(),
                self.read_cursors
                    .get(&chat.into())
                    .copied()
                    .unwrap_or(base.read_inbox_max_id),
            );
        }
        let mut unread = base.unread;
        let original = demo::ForumTopics::for_chat(chat);
        for id in [100, 200] {
            if self
                .forums
                .get(&chat)
                .is_some_and(|topics| topics.topic(id).is_none())
            {
                unread -= original.topic(id).map_or(0, |topic| topic.unread);
            }
        }
        for (target, cursor) in &self.read_cursors {
            if target.chat == chat
                && let Some(id) = target.topic
            {
                if self
                    .forums
                    .get(&chat)
                    .is_some_and(|topics| topics.topic(id).is_none())
                {
                    continue;
                }
                let baseline = original.topic(id).map_or(0, |topic| topic.unread);
                unread += self.unread_after(*target, *cursor) - baseline;
            }
        }
        unread.max(0)
    }
    pub(super) fn read_view(&mut self, target: model::Conversation) -> Result<api::ReadState> {
        let base = self.base_cursor(target)?;
        let cursor = self.read_cursors.get(&target).copied().unwrap_or(base);
        Ok(api::ReadState {
            revision: self.reads.revision(target.chat).to_string(),
            cursor,
            unread: self.unread_after(target, cursor),
            marked: self
                .unread_marks
                .get(&target.chat)
                .copied()
                .unwrap_or(false),
        })
    }
}

impl Service {
    pub async fn demo_unread(&self, key: &str) -> Result<api::Response> {
        ensure!(self.demo, "Сценарий доступен только в деморежиме");
        let session = self.authorized(key).await?;
        let Backend::Demo(demo) = &session.backend else {
            anyhow::bail!("Демонстрационный режим недоступен")
        };
        let mut demo = demo.lock().await;
        let template = demo::history(1)
            .into_iter()
            .find(|message| !message.outgoing && message.attachment.is_none())
            .context("Нет демошаблона")?;
        let mut history = BTreeMap::new();
        for id in 1..=240 {
            let mut message = template.clone();
            message.id = id;
            message.text = format!("Synthetic unread message {id}");
            message.timestamp = demo::now();
            history.insert(id, message);
        }
        demo.history.insert(1, history);
        demo.attachments.retain(|_, (chat, _)| *chat != 1);
        demo.sent.retain(|(chat, _), _| *chat != 1);
        demo.read_cursors.insert(1_i64.into(), 10);
        demo.unread_marks.insert(1, false);
        demo.reads.advance(1);
        demo.reads.set_may_be_marked(1, false);
        Ok(api::Response::Done)
    }

    async fn reading_snapshot(
        &self,
        session: &Session,
        target: model::Conversation,
    ) -> Result<(api::ReadState, i32)> {
        match &session.backend {
            Backend::Telegram(client) => {
                let revision = client.read_revision(target.chat).to_string();
                let chat = client
                    .chats_with(Some(target.chat))
                    .await?
                    .into_iter()
                    .find(|chat| chat.id == target.chat)
                    .context("Чат больше недоступен")?;
                let read = if let Some(topic) = target.topic {
                    let topic = client.forum_topic(target.chat, topic).await?;
                    api::ReadState {
                        revision,
                        cursor: topic.read_inbox_max_id,
                        unread: topic.unread,
                        marked: chat.unread_mark,
                    }
                } else {
                    api::ReadState {
                        revision,
                        cursor: chat.read_inbox_max_id,
                        unread: chat.unread,
                        marked: chat.unread_mark,
                    }
                };
                Ok((read, chat.unread))
            }
            Backend::Demo(demo) => {
                let mut demo = demo.lock().await;
                let read = demo.read_view(target)?;
                Ok((read, demo.dialog_unread(target.chat)))
            }
        }
    }
    pub async fn history_window(
        &self,
        key: &str,
        target: model::Conversation,
        query: api::WindowQuery,
    ) -> Result<api::Response> {
        use api::WindowQuery as Q;
        ensure!(
            target.chat != 0 && target.topic.is_none_or(|topic| topic > 0),
            "Некорректная беседа"
        );
        match query {
            Q::Around { message } => ensure!(message > 0, "Некорректное сообщение"),
            Q::Before { before } => ensure!(before > 0, "Некорректная граница истории"),
            Q::After { after } => ensure!(after >= 0, "Некорректная граница истории"),
            Q::Refresh { after, through } => {
                ensure!(after >= 0 && through >= after, "Некорректное окно истории")
            }
            _ => {}
        }
        let session = self.authorized(key).await?;
        let image_epoch = self.media.next_epoch();
        let reservation = match &session.backend {
            Backend::Telegram(client) => {
                if matches!(query, Q::Open) {
                    client.begin_read_change(target.chat)
                } else {
                    client.read_revision(target.chat)
                }
            }
            Backend::Demo(demo) => {
                let demo = demo.lock().await;
                if matches!(query, Q::Open) {
                    demo.reads.advance(target.chat)
                } else {
                    demo.reads.revision(target.chat)
                }
            }
        };
        let (_, topic) = self.target_status(key, target, false).await?;
        let (mut read, _) = self.reading_snapshot(&session, target).await?;
        read.revision = reservation.to_string();
        let anchor = (matches!(query, Q::Open) && read.unread > 0).then_some(read.cursor);
        let (messages, older, newer) = match &session.backend {
            Backend::Telegram(client) => match query {
                Q::Open if anchor.is_some() => client.unread_history(target, read.cursor).await?,
                Q::Around { message } => client.unread_history(target, message).await?,
                Q::After { after } => {
                    let (m, more) = client.history_after(target, after).await?;
                    (m, after > 0, more)
                }
                Q::Refresh { after, through } => {
                    let (m, more) = client
                        .refresh_history_window(target, after, through)
                        .await?;
                    (m, after > 0, more)
                }
                _ => {
                    let before = if let Q::Before { before } = query {
                        Some(before)
                    } else {
                        None
                    };
                    let (m, older) = if let Some(topic) = target.topic {
                        client
                            .forum_history(target.chat, topic, before, None)
                            .await?
                    } else {
                        client.history(target.chat, before).await?
                    };
                    (m, older, false)
                }
            },
            Backend::Demo(demo) => {
                let demo = demo.lock().await;
                let all: Vec<_> = demo
                    .history
                    .get(&target.chat)
                    .into_iter()
                    .flat_map(|history| history.values())
                    .filter(|message| message.topic == target.topic)
                    .cloned()
                    .collect();
                let count = model::HISTORY_PAGE_SIZE;
                let (start, end) = match query {
                    Q::Open if anchor.is_some() => {
                        let edge = all.partition_point(|message| message.id <= read.cursor);
                        (edge.saturating_sub(count), (edge + count).min(all.len()))
                    }
                    Q::Around { message } => {
                        let edge = all.partition_point(|item| item.id <= message);
                        (edge.saturating_sub(count), (edge + count).min(all.len()))
                    }
                    Q::After { after } => {
                        let start = all.partition_point(|message| message.id <= after);
                        (start, (start + count).min(all.len()))
                    }
                    Q::Refresh { after, through } => {
                        let start = all.partition_point(|message| message.id <= after);
                        let through = all.partition_point(|message| message.id <= through);
                        (start, (through + count).min(all.len()))
                    }
                    _ => {
                        let end = if let Q::Before { before } = query {
                            all.partition_point(|message| message.id < before)
                        } else {
                            all.len()
                        };
                        (end.saturating_sub(count), end)
                    }
                };
                (all[start..end].to_vec(), start > 0, end < all.len())
            }
        };
        if let Q::Around { message } = query {
            ensure!(
                messages.iter().any(|item| item.id == message),
                "Исходное сообщение больше недоступно"
            );
        }
        let mut metadata = topic.map(api::Topic::from);
        if let Some(topic) = &mut metadata {
            topic.unread = read.unread;
        }
        Ok(api::Response::HistoryWindow {
            account: key.into(),
            chat: target.into(),
            messages: messages
                .into_iter()
                .map(|message| self.project_message(key, &session, target, message, image_epoch))
                .collect(),
            has_older: older,
            has_newer: newer,
            anchor,
            read,
            topic_state: metadata,
        })
    }
    pub async fn read_visible(
        &self,
        key: &str,
        target: model::Conversation,
        through: i32,
        revision: String,
        clear_mark: bool,
    ) -> Result<api::Response> {
        let revision: u64 = revision
            .parse()
            .ok()
            .filter(|id: &u64| id.to_string() == revision)
            .context("Некорректная версия чтения")?;
        ensure!(through >= 0, "Некорректная граница чтения");
        let session = self.check_target(key, target, false).await?;
        let (before, _) = self.reading_snapshot(&session, target).await?;
        if through > 0 && !(clear_mark && through == before.cursor) {
            ensure!(
                !self.message(key, target, through).await?.outgoing,
                "Исходящее сообщение не подтверждает чтение входящих"
            );
        }
        let accepted = match &session.backend {
            Backend::Telegram(client) => {
                client
                    .mark_topic_read_through(
                        target,
                        through,
                        model::ReadRequest {
                            revision,
                            clear_mark,
                        },
                    )
                    .await?
            }
            Backend::Demo(demo) => {
                let reads = demo.lock().await.reads.clone();
                reads
                    .run(target.chat, revision, async {
                        let mut demo = demo.lock().await;
                        let current = demo.read_view(target)?.cursor;
                        demo.read_cursors.insert(target, current.max(through));
                        if clear_mark || reads.may_be_marked(target.chat) {
                            demo.unread_marks.insert(target.chat, false);
                            reads.set_may_be_marked(target.chat, false);
                        }
                        Ok(())
                    })
                    .await?
                    .is_some()
            }
        };
        let (mut read, dialog_unread) = self.reading_snapshot(&session, target).await?;
        if accepted && read.revision == revision.to_string() {
            read.cursor = read.cursor.max(through);
        }
        Ok(api::Response::ReadUpdated {
            account: key.into(),
            chat: target.into(),
            marked: read.marked,
            read,
            accepted,
            dialog_unread,
        })
    }
    pub async fn mark_unread(
        &self,
        key: &str,
        chat: i64,
        unread: bool,
        through: i32,
    ) -> Result<api::Response> {
        ensure!(through >= 0, "Некорректная граница чтения");
        let session = self.authorized(key).await?;
        let accepted = match &session.backend {
            Backend::Telegram(client) => {
                let revision = client.begin_read_change(chat);
                let data = client
                    .chats_with(Some(chat))
                    .await?
                    .into_iter()
                    .find(|c| c.id == chat)
                    .context("Чат недоступен")?;
                client
                    .set_dialog_unread(chat, unread, through.min(data.last_message_id), revision)
                    .await?
            }
            Backend::Demo(demo) => {
                ensure!(
                    demo.lock().await.chat_template(chat).is_some(),
                    "Чат недоступен"
                );
                let reads = demo.lock().await.reads.clone();
                let revision = reads.advance(chat);
                reads
                    .run(chat, revision, async {
                        let mut demo = demo.lock().await;
                        demo.unread_marks.insert(chat, unread);
                        reads.set_may_be_marked(chat, unread);
                        if !unread {
                            let mut targets: HashMap<_, i32> = HashMap::new();
                            for message in demo
                                .history
                                .get(&chat)
                                .into_iter()
                                .flat_map(|history| history.values())
                            {
                                if message.id > through {
                                    continue;
                                }
                                let target = model::Conversation {
                                    chat,
                                    topic: message.topic,
                                };
                                targets
                                    .entry(target)
                                    .and_modify(|max| *max = (*max).max(message.id))
                                    .or_insert(message.id);
                            }
                            for (target, through) in targets {
                                let current = demo.read_view(target)?.cursor;
                                demo.read_cursors.insert(target, current.max(through));
                            }
                        }
                        Ok(())
                    })
                    .await?
                    .is_some()
            }
        };
        let target = model::Conversation { chat, topic: None };
        let (mut read, dialog_unread) = self.reading_snapshot(&session, target).await?;
        read.unread = dialog_unread;
        Ok(api::Response::ReadUpdated {
            account: key.into(),
            chat: target.into(),
            marked: read.marked,
            read,
            accepted,
            dialog_unread,
        })
    }
}

#[cfg(test)]
mod tests;
