use super::*;

impl Ui {
    pub(super) fn cancel_visible_read(&self) {
        if let Some(timer) = self.read_timer.take() {
            timer.remove();
        }
    }

    pub(super) fn schedule_visible_read(self: &Rc<Self>) {
        self.cancel_visible_read();
        if !self.loaded.get() || self.history_scroll.get().is_some() {
            return;
        }
        let generation = self.generation.get();
        let timer = glib::timeout_add_local_once(
            Duration::from_millis(200),
            glib::clone!(
                #[weak(rename_to = ui)]
                self,
                move || {
                    ui.read_timer.take();
                    if generation == ui.generation.get() {
                        ui.read_visible_history();
                    }
                }
            ),
        );
        self.read_timer.replace(Some(timer));
    }

    /// Only an active, allocated conversation may produce a receipt. A tall row
    /// (including an album) is acknowledged when its bottom has actually appeared.
    pub(super) fn visible_history_max(&self, active: bool) -> Option<i32> {
        if !active
            || !self.loaded.get()
            || !self.scroll.is_mapped()
            || self.history_scroll.get().is_some()
            || (self.split.is_collapsed() && !self.split.shows_content())
        {
            return None;
        }
        let height = self.scroll.height() as f32;
        let messages = self.messages.borrow();
        let mut through = None;
        let mut visible = false;
        let mut child = self.history.first_child();
        while let Some(row) = child {
            child = row.next_sibling();
            let Some(id) = row
                .widget_name()
                .strip_prefix("message-")
                .and_then(|id| id.parse::<i32>().ok())
            else {
                continue;
            };
            let Some(bounds) = row.compute_bounds(&self.scroll) else {
                continue;
            };
            let bottom = bounds.y() + bounds.height();
            if bottom <= 0.0 || bottom > height + 0.5 {
                continue;
            }
            let Some(message) = messages.get(&id) else {
                continue;
            };
            visible = true;
            for message in messages
                .range(id..)
                .map(|(_, message)| message)
                .take_while(|item| {
                    item.id == id || (message.album.is_some() && item.album == message.album)
                })
            {
                if !message.outgoing && message.id > 0 {
                    through = Some(through.map_or(message.id, |id: i32| id.max(message.id)));
                }
            }
        }
        through.or_else(|| {
            let target = self.conversation()?;
            let marked = self
                .chats
                .borrow()
                .iter()
                .any(|chat| chat.id == target.chat && chat.unread_mark);
            // A visible Saved Messages/outgoing-only chat still clears a manual
            // marker on explicit reopen. Reuse the confirmed cursor, so this does
            // not acknowledge an unseen incoming message or an outgoing ID.
            (visible && marked).then(|| self.known_read_cursor(target))
        })
    }

    pub(super) fn known_read_cursor(&self, target: Conversation) -> i32 {
        if let Some(topic) = target.topic {
            self.selected_topic
                .borrow()
                .as_ref()
                .filter(|item| item.id == topic)
                .map_or(0, |topic| topic.read_inbox_max_id)
        } else {
            self.chats
                .borrow()
                .iter()
                .find(|chat| chat.id == target.chat)
                .map_or(0, |chat| chat.read_inbox_max_id)
        }
    }

    fn read_visible_history(self: &Rc<Self>) {
        let Some(target) = self.conversation() else {
            return;
        };
        let active = self.conversation_in_foreground(target)
            && self
                .window
                .upgrade()
                .is_some_and(|w| w.visible_dialog().is_none());
        if active
            && self.scroll.is_mapped()
            && self.loaded.get()
            && self.history_scroll.get().is_none()
        {
            self.read_visible_activity(target);
        }
        let Some(max_id) = self.visible_history_max(active) else {
            return;
        };
        if self
            .notified_messages
            .borrow()
            .get(&target)
            .is_some_and(|id| *id <= max_id)
        {
            self.withdraw_conversation_notification(target);
        }
        self.acknowledge_visible_history(target, max_id);
    }

    pub(super) fn acknowledge_visible_history(self: &Rc<Self>, target: Conversation, max_id: i32) {
        if self.unread_overrides.borrow().contains(&target.chat) {
            return;
        }
        let known = self.known_read_cursor(target);
        let marked = self
            .chats
            .borrow()
            .iter()
            .any(|chat| chat.id == target.chat && chat.unread_mark);
        if max_id <= known && !marked {
            return;
        }
        let demo = self.is_demo.get();
        let client = self.client.borrow().clone();
        let request = self.read_request(target.chat);
        if !demo && request.is_none() {
            return;
        }
        let revision = request.map_or(0, |read| read.revision);
        if self
            .read_receipts
            .borrow()
            .get(&target)
            .is_some_and(|&(previous, through)| previous == revision && through >= max_id)
        {
            return;
        }
        if self.read_receipts.borrow().len() >= 150 {
            self.read_receipts.borrow_mut().clear();
        }
        self.read_receipts
            .borrow_mut()
            .insert(target, (revision, max_id));
        if demo {
            let history = self.demo_messages.borrow();
            let remaining = history.get(&target.chat).map_or(0, |messages| {
                messages
                    .iter()
                    .filter(|message| {
                        !message.outgoing
                            && message.id > max_id
                            && target
                                .topic
                                .is_none_or(|topic| message.topic.unwrap_or(GENERAL_TOPIC) == topic)
                    })
                    .count() as i32
            });
            if let Some(topic) = self
                .selected_topic
                .borrow_mut()
                .as_mut()
                .filter(|topic| Some(topic.id) == target.topic)
            {
                let read = (topic.unread - remaining).max(0);
                topic.unread = remaining;
                topic.read_inbox_max_id = topic.read_inbox_max_id.max(max_id);
                if remaining == 0 {
                    self.demo_read_topics.borrow_mut().insert(target);
                }
                if let Some(chat) = self
                    .chats
                    .borrow_mut()
                    .iter_mut()
                    .find(|chat| chat.id == target.chat)
                {
                    chat.unread = (chat.unread - read).max(0);
                    chat.unread_mark = false;
                }
            } else if let Some(chat) = self
                .chats
                .borrow_mut()
                .iter_mut()
                .find(|chat| chat.id == target.chat)
            {
                chat.read_through(max_id);
                chat.unread = remaining;
            }
            drop(history);
            self.render_chats();
            return;
        }
        let client = client.expect("read receipt requires a Telegram client");
        let read = request.expect("read receipt requires a revision");
        self.job(
            async move {
                tokio::time::timeout(
                    Duration::from_secs(15),
                    client.mark_topic_read_through(target, max_id, read),
                )
                .await
                .context("Telegram не подтвердил чтение вовремя")?
            },
            move |ui, result| {
                if matches!(result, Ok(true)) {
                    ui.refresh_chats();
                } else if ui.read_receipts.borrow().get(&target) == Some(&(revision, max_id)) {
                    ui.read_receipts.borrow_mut().remove(&target);
                }
            },
        );
    }

    pub(super) fn jump_to_latest(self: &Rc<Self>) {
        self.force_latest.set(true);
        self.unread_position_pending.set(false);
        self.unread_boundary.set(None);
        self.has_newer.set(false);
        self.search_anchor.set(None);
        self.scroll_to_search_result.set(false);
        self.navigate_history(HistoryScroll::Bottom, false);
        self.load_history(None);
    }

    pub(super) fn load_newer_near_bottom(self: &Rc<Self>) {
        if self.history_scroll.get().is_some()
            || self.history_refresh.get()
            || !self.has_newer.get()
            || !self.scroll.is_mapped()
        {
            return;
        }
        let adjustment = self.scroll.vadjustment();
        if adjustment.upper() - adjustment.page_size() - adjustment.value()
            > (adjustment.page_size() * 1.5).clamp(360.0, 2400.0)
        {
            return;
        }
        let Some(target) = self.conversation() else {
            return;
        };
        let Some(after) = self.messages.borrow().last_key_value().map(|(&id, _)| id) else {
            return;
        };
        let cursor = self.received_stamp(target.chat).cursor;
        let demo_page = self.is_demo.get().then(|| {
            let history = self.demo_messages.borrow();
            let mut newer = history
                .get(&target.chat)
                .into_iter()
                .flatten()
                .filter(|message| {
                    message.id > after
                        && target
                            .topic
                            .is_none_or(|topic| message.topic.unwrap_or(GENERAL_TOPIC) == topic)
                })
                .cloned();
            let page = newer.by_ref().take(HISTORY_PAGE_SIZE).collect::<Vec<_>>();
            (page, newer.next().is_some())
        });
        let client = self.client.borrow().clone();
        if demo_page.is_none() && client.is_none() {
            return;
        }
        self.history_refresh.set(true);
        self.older.set_sensitive(false);
        let generation = self.generation.get();
        self.job(
            async move {
                if let Some(page) = demo_page {
                    tokio::time::sleep(Duration::from_millis(180)).await;
                    Ok(page)
                } else {
                    tokio::time::timeout(
                        Duration::from_secs(25),
                        client
                            .expect("history requires a client")
                            .history_after(target, after),
                    )
                    .await
                    .context("Telegram не прислал историю вовремя")?
                }
            },
            move |ui, result| {
                if ui.generation.get() != generation {
                    return;
                }
                ui.history_refresh.set(false);
                ui.older.set_sensitive(true);
                match result {
                    Ok((messages, more)) => {
                        ui.has_newer.set(more && !messages.is_empty());
                        let prior = ui.messages.borrow().clone();
                        ui.messages.borrow_mut().extend(
                            messages
                                .into_iter()
                                .filter(|message| message.id > after)
                                .map(|message| (message.id, message)),
                        );
                        // A push beyond a partial window is recorded but not
                        // appended. Replay it when this page reaches the tail,
                        // even if the live cursor already advanced meanwhile.
                        if ui.has_received_source() {
                            if let Some(batch) = ui.received_since(target.chat, cursor) {
                                let applied = ui.replay_received_history(
                                    target,
                                    &batch,
                                    !ui.has_newer.get(),
                                    &mut ui.messages.borrow_mut(),
                                );
                                if applied.reconcile {
                                    ui.latest_history_pending.set(true);
                                }
                            } else {
                                ui.reset_received_history(target.chat);
                                ui.latest_history_pending.set(true);
                            }
                        }
                        ui.render_history_update(false, Some(&prior));
                    }
                    Err(error) => {
                        ui.toast(&format!("Не удалось подгрузить новые сообщения. {error}"))
                    }
                }
                ui.continue_history();
            },
        );
    }
}
