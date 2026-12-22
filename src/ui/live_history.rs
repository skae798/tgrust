use super::*;
use crate::model::{HistoryStamp, ReceivedBatch, ReceivedChange};

#[cfg(test)]
pub(super) struct TestSource {
    pub stamp: Box<dyn Fn(i64) -> HistoryStamp>,
    pub events: Box<dyn Fn(i64, u64) -> Option<ReceivedBatch>>,
}

#[derive(Default)]
pub(super) struct Applied {
    pub changed: bool,
    pub reconcile: bool,
    pub newer: bool,
    pub older: bool,
}

impl Applied {
    fn include(&mut self, next: Self) {
        self.changed |= next.changed;
        self.reconcile |= next.reconcile;
        self.newer |= next.newer;
        self.older |= next.older;
    }
}

fn merge_partial_reactions(old: &[Reaction], mut incoming: Vec<Reaction>) -> Vec<Reaction> {
    for reaction in &mut incoming {
        reaction.chosen = old
            .iter()
            .any(|old| old.custom == reaction.custom && old.emoji == reaction.emoji && old.chosen);
    }
    for chosen in old.iter().filter(|old| old.chosen) {
        if !incoming
            .iter()
            .any(|new| new.custom == chosen.custom && new.emoji == chosen.emoji)
        {
            incoming.push(chosen.clone());
        }
    }
    incoming
}

pub(super) fn apply_change(
    target: Conversation,
    channel: bool,
    latest: bool,
    messages: &mut BTreeMap<i32, Message>,
    change: &ReceivedChange,
) -> Applied {
    let mut applied = Applied::default();
    match change {
        ReceivedChange::Message {
            chat,
            message,
            is_new,
            preserve_reactions,
        } if *chat == target.chat => {
            if message.ephemeral {
                applied.reconcile = true;
                return applied;
            }
            let id = message.id;
            if target
                .topic
                .is_some_and(|topic| message.topic.unwrap_or(GENERAL_TOPIC) != topic)
            {
                applied.changed = messages.remove(&id).is_some();
                return applied;
            }
            if !messages.contains_key(&id) {
                if messages
                    .first_key_value()
                    .is_some_and(|(&first, _)| id < first)
                {
                    applied.older = true;
                    return applied;
                }
                if !latest && messages.last_key_value().is_none_or(|(&last, _)| id > last) {
                    applied.newer = *is_new;
                    return applied;
                }
            }
            let mut message = message.as_ref().clone();
            if *preserve_reactions && let Some(old) = messages.get(&id) {
                message.reactions = if message.reactions.is_empty() {
                    old.reactions.clone()
                } else {
                    merge_partial_reactions(&old.reactions, message.reactions)
                };
            }
            if let Some(original) = message
                .reply_to
                .and_then(|id| messages.get(&id))
                .filter(|original| !original.ephemeral)
            {
                let source = original.reply_preview();
                let preview = message.reply_preview.get_or_insert_with(|| source.clone());
                preview.sender = source.sender;
                preview.self_authored = source.self_authored;
            }
            messages.insert(id, message);
            applied.changed = true;
            // Full author/reply metadata is hydrated in the background, after paint.
            applied.reconcile = true;
        }
        ReceivedChange::Delete {
            chat,
            messages: deleted,
        } if *chat == Some(target.chat) || (chat.is_none() && !channel) => {
            for id in deleted {
                applied.changed |= messages.remove(id).is_some();
            }
            applied.reconcile = applied.changed;
        }
        ReceivedChange::Pinned {
            chat,
            messages: ids,
            pinned,
        } if *chat == target.chat => {
            for id in ids {
                if let Some(message) = messages.get_mut(id)
                    && message.pinned != *pinned
                {
                    message.pinned = *pinned;
                    applied.changed = true;
                }
            }
        }
        ReceivedChange::Reactions {
            chat,
            message,
            reactions,
            minimal,
            unread,
        } if *chat == target.chat => {
            if let Some(message) = messages.get_mut(message) {
                message.unread_reaction = *unread;
                message.reactions = if *minimal {
                    merge_partial_reactions(&message.reactions, reactions.clone())
                } else {
                    reactions.clone()
                };
                applied.changed = true;
                applied.reconcile = *minimal;
            }
        }
        ReceivedChange::Poll(update) => {
            for message in messages.values_mut() {
                if let Some(poll) = &mut message.poll {
                    applied.changed |= update.apply(target.chat, message.id, poll);
                }
            }
        }
        ReceivedChange::Invalidate { chat } if chat.is_none_or(|chat| chat == target.chat) => {
            applied.reconcile = true
        }
        _ => {}
    }
    applied
}

impl ReceivedBatch {
    // A newer live preview does not invalidate a cached bottom page if the
    // complete unread suffix is still in our event journal.
    pub(super) fn covers_unread(&self, chat: i64, after: i32, top: i32, unread: i32) -> bool {
        let mut incoming = std::collections::HashSet::new();
        let mut newest = after;
        for event in &self.updates {
            match &event.change {
                ReceivedChange::Message {
                    chat: source,
                    message,
                    is_new: true,
                    ..
                } if *source == chat && message.id > after => {
                    newest = newest.max(message.id);
                    if !message.outgoing {
                        incoming.insert(message.id);
                    }
                }
                ReceivedChange::Invalidate { chat: source }
                | ReceivedChange::Delete { chat: source, .. }
                    if source.is_none_or(|id| id == chat) =>
                {
                    return false;
                }
                _ => {}
            }
        }
        newest == top && incoming.len() == unread as usize
    }
}

impl Ui {
    pub(super) fn reconcile_dialog_tail(self: &Rc<Self>, chat: &Chat) {
        // Dialog metadata can reach us before the corresponding push. A
        // forum's top message alone cannot identify the selected topic.
        if self.conversation() == Some(Conversation::from(chat.id))
            && self.loaded.get()
            && !self.has_newer.get()
            && self.search_anchor.get().is_none()
            && !self.history_refresh.get()
            && self.scroll.is_mapped()
            && chat.last_message_id > self.last_loaded_id()
        {
            self.load_history(None);
        }
    }

    pub(super) fn last_loaded_id(&self) -> i32 {
        self.messages
            .borrow()
            .last_key_value()
            .map_or(0, |(&id, _)| id)
    }

    pub(super) fn at_live_tail(&self, target: Conversation) -> bool {
        self.conversation() == Some(target)
            && self.loaded.get()
            && self.scroll.is_mapped()
            && self.follow_live_history()
            && !self.received_gap.get()
            && !self.unread_position_pending.get()
    }

    pub(super) fn watch_live_tail(self: &Rc<Self>) {
        // Push remains primary. Check only a visible, focused live chat,
        // never a search result, an unread window or an inactive account.
        glib::timeout_add_local(
            Duration::from_secs(3),
            glib::clone!(
                #[weak(rename_to = ui)]
                self,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    ui.check_live_dialogs();
                    ui.check_activity();
                    if let Some(target) = ui.conversation()
                        && ui
                            .tail_check
                            .get()
                            .is_some_and(|deadline| deadline <= Instant::now())
                        && ui.conversation_in_foreground(target)
                        && ui.at_live_tail(target)
                        && ui
                            .window
                            .upgrade()
                            .is_some_and(|window| window.visible_dialog().is_none())
                        && let Some(client) = ui.client.borrow().clone()
                    {
                        ui.check_live_tail(client, target);
                    }
                    glib::ControlFlow::Continue
                }
            ),
        );
    }

    fn check_live_tail(self: &Rc<Self>, client: Arc<Telegram>, target: Conversation) {
        let generation = self.generation.get();
        let after = self.last_loaded_id();
        let stamp = client.history_stamp(target.chat);
        if stamp.revision != self.history_revision.get() {
            self.refresh_received_history();
            return;
        }
        let owner = Arc::downgrade(&client);
        self.tail_check.set(None);
        self.job(
            async move {
                tokio::time::timeout(Duration::from_secs(6), client.live_tail(target, after))
                    .await?
            },
            move |ui, result| {
                let delay = result
                    .as_ref()
                    .err()
                    .map_or(Duration::ZERO, Telegram::tail_retry_delay);
                ui.tail_check.set(Some(Instant::now() + delay));
                let Some(client) = owner.upgrade().filter(|client| {
                    ui.client
                        .borrow()
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(client, current))
                }) else {
                    return;
                };
                if generation != ui.generation.get()
                    || !ui.at_live_tail(target)
                    || after != ui.last_loaded_id()
                {
                    return;
                }
                match result {
                    Ok(Some(messages)) => {
                        client.publish_live_tail(target.chat, stamp.revision, messages)
                    }
                    Ok(None) if !ui.history_refresh.get() => ui.load_history(None),
                    _ => {}
                }
            },
        );
    }

    pub(super) fn has_received_source(&self) -> bool {
        #[cfg(test)]
        if self.received_source.borrow().is_some() {
            return true;
        }
        self.client.borrow().is_some()
    }

    pub(super) fn received_stamp(&self, chat: i64) -> HistoryStamp {
        #[cfg(test)]
        if let Some(source) = self.received_source.borrow().as_ref() {
            return (source.stamp)(chat);
        }
        self.client
            .borrow()
            .as_ref()
            .map_or_else(HistoryStamp::default, |client| client.history_stamp(chat))
    }

    pub(super) fn received_since(&self, chat: i64, from: u64) -> Option<ReceivedBatch> {
        #[cfg(test)]
        if let Some(source) = self.received_source.borrow().as_ref() {
            return (source.events)(chat, from);
        }
        self.client.borrow().as_ref()?.received_updates(chat, from)
    }

    pub(super) fn received_channel(&self, target: Conversation) -> bool {
        target.topic.is_some()
            || self
                .chat_view(target.chat)
                .is_some_and(|chat| chat.supergroup || chat.broadcast)
    }

    pub(super) fn apply_received_to_current(self: &Rc<Self>, batch: &ReceivedBatch) -> Applied {
        let Some(target) = self
            .conversation()
            .filter(|target| target.chat == batch.chat)
        else {
            return Applied::default();
        };
        if !self.loaded.get()
            || self.received_gap.get()
            || batch.from > self.history_received_cursor.get()
        {
            return Applied {
                reconcile: true,
                ..Default::default()
            };
        }
        let mut applied = Applied::default();
        let latest = !self.has_newer.get() && self.search_anchor.get().is_none();
        let channel = self.received_channel(target);
        for update in &batch.updates {
            if update.cursor <= self.history_received_cursor.get() {
                continue;
            }
            applied.include(apply_change(
                target,
                channel,
                latest,
                &mut self.messages.borrow_mut(),
                &update.change,
            ));
        }
        self.history_received_cursor.set(batch.through);
        self.history_revision.set(batch.revision);
        self.has_newer.set(self.has_newer.get() || applied.newer);
        self.has_older.set(self.has_older.get() || applied.older);
        if applied.reconcile {
            self.history_refreshed.set(None);
        } else if self.history_refreshed.get().is_some() {
            self.history_metadata_revision.set(batch.revision);
        }
        applied
    }

    pub(super) fn accept_poll_response(self: &Rc<Self>, update: PollUpdate) {
        if self.is_demo.get() {
            self.apply_poll_update(update);
        } else if self.client.borrow().is_some() {
            self.refresh_received_history();
        }
    }

    pub(super) fn project_dialog_updates(&self, chats: &mut [Chat], batch: &ReceivedBatch) {
        for (index, event) in batch.updates.iter().enumerate() {
            let ReceivedChange::Message {
                chat,
                message,
                is_new: true,
                ..
            } = &event.change
            else {
                continue;
            };
            let Some(dialog) = chats.iter_mut().find(|item| item.id == *chat) else {
                continue;
            };
            if message.ephemeral
                || message.id <= dialog.last_message_id
                || batch.updates[index + 1..]
                    .iter()
                    .any(|next| match &next.change {
                        ReceivedChange::Delete {
                            chat: source,
                            messages,
                        } => {
                            source.map_or(!dialog.supergroup && !dialog.broadcast, |id| id == *chat)
                                && messages.contains(&message.id)
                        }
                        ReceivedChange::Invalidate { chat: source } => {
                            source.is_none_or(|id| id == *chat)
                        }
                        _ => false,
                    })
            {
                continue;
            }
            dialog.last_message_id = message.id;
            dialog.last_activity = message.timestamp;
            dialog.preview = message.preview_text().into_owned();
            dialog.preview_image = message.preview_image(*chat);
            dialog.preview_outgoing = message.outgoing && message.self_authored;
            dialog.preview_sender = dialog.group.then(|| {
                message
                    .displayed_sender(self.own_name.borrow().as_deref())
                    .to_owned()
            });
            if !message.outgoing && !dialog.saved_messages && message.id > dialog.read_inbox_max_id
            {
                dialog.unread = dialog.unread.saturating_add(1);
            }
        }
    }

    pub(super) fn refresh_received_history(self: &Rc<Self>) {
        let chat = self.selection.get().unwrap_or(0);
        let Some(batch) = self.received_since(chat, self.received_cursor.get()) else {
            self.received_cursor.set(self.received_stamp(chat).cursor);
            self.history_cache.replace(HistoryCache::default());
            self.text_rows.take();
            self.reset_received_history(chat);
            self.refresh_activity();
            self.refresh_pins();
            if self.selection.get().is_some() {
                self.load_history(None);
            }
            return;
        };
        if batch.updates.iter().any(|update| match &update.change {
            ReceivedChange::Pinned { chat: source, .. } => *source == chat,
            ReceivedChange::Delete {
                chat: source,
                messages,
            } => source.is_none_or(|id| id == chat) && self.pins.contains_any(messages),
            ReceivedChange::Message {
                chat: source,
                message,
                is_new: false,
                ..
            } => *source == chat && self.pins.contains_any(&[message.id]),
            _ => false,
        }) {
            self.refresh_pins()
        }
        let was_bottom = self.follow_live_history();
        let prior = batch
            .updates
            .iter()
            .any(|event| match &event.change {
                ReceivedChange::Message { chat: source, .. }
                | ReceivedChange::Pinned { chat: source, .. }
                | ReceivedChange::Reactions { chat: source, .. } => *source == chat,
                ReceivedChange::Delete { chat: source, .. }
                | ReceivedChange::Invalidate { chat: source } => source.is_none_or(|id| id == chat),
                ReceivedChange::Poll(_) => true,
            })
            .then(|| self.messages.borrow().clone());
        let mut sync = [false; 2];
        let target = self.conversation();
        // Cache/answer-list effects are processed even when an RPC already replayed
        // these events into the selected conversation.
        for update in &batch.updates {
            match &update.change {
                ReceivedChange::Reactions {
                    chat: source,
                    message,
                    unread,
                    minimal,
                    ..
                } if *source == chat => {
                    if *unread
                        && target.is_some_and(|t| {
                            t.topic.is_none() || self.messages.borrow().contains_key(message)
                        })
                    {
                        self.activity.enqueue(true, *message);
                    }
                    sync[1] |= *unread || *minimal;
                }
                ReceivedChange::Message {
                    chat: source,
                    message,
                    ..
                } if *source == chat
                    && target.is_some_and(|t| {
                        t.topic
                            .is_none_or(|topic| message.topic.unwrap_or(GENERAL_TOPIC) == topic)
                    }) =>
                {
                    if message.unread_mention {
                        self.activity.enqueue(false, message.id);
                    }
                    if message.unread_reaction {
                        self.activity.enqueue(true, message.id);
                    }
                    sync[0] |=
                        message.unread_mention || (!message.outgoing && message.reply_to.is_some());
                    sync[1] |= message.unread_reaction;
                }
                ReceivedChange::Delete {
                    chat: Some(source),
                    messages,
                } if *source == chat => self.activity.remove(messages),
                _ => {}
            }
            if let ReceivedChange::Poll(poll) = &update.change {
                self.apply_poll_update_at(poll.as_ref().clone(), Some(update.cursor), false, false);
            }
        }
        for (i, needed) in sync.into_iter().enumerate() {
            if needed {
                self.refresh_activity_kind(i == 1);
            }
        }
        let applied = self.apply_received_to_current(&batch);
        self.received_cursor.set(batch.through);
        let visible = !self.split.is_collapsed() || self.split.shows_content();
        if applied.changed {
            // A working live stream needs no extra request on the next tick.
            if let Some(deadline) = self.tail_check.get() {
                self.tail_check
                    .set(Some(deadline.max(Instant::now() + Duration::from_secs(3))));
            }
            if visible {
                self.render_history_update(was_bottom, prior.as_ref());
            } else {
                self.received_render_pending.set(true);
            }
        }
        if batch
            .updates
            .iter()
            .any(|event| matches!(event.change, ReceivedChange::Message { is_new: true, .. }))
        {
            let old = self.chats.borrow().clone();
            self.project_dialog_updates(&mut self.chats.borrow_mut(), &batch);
            if *self.chats.borrow() != old {
                self.render_chat_changes(Some(&old));
            }
        }
        if (applied.reconcile || self.history_refreshed.get().is_none())
            && visible
            && self.selection.get().is_some()
        {
            self.load_history(None);
        }
    }

    pub(super) fn reset_received_history(&self, chat: i64) {
        self.history_received_cursor
            .set(self.received_stamp(chat).cursor);
        self.received_gap.set(true);
        self.history_refreshed.set(None);
    }

    pub(super) fn replay_received_history(
        &self,
        target: Conversation,
        batch: &ReceivedBatch,
        latest: bool,
        messages: &mut BTreeMap<i32, Message>,
    ) -> Applied {
        let mut applied = Applied::default();
        for update in &batch.updates {
            applied.include(apply_change(
                target,
                self.received_channel(target),
                latest,
                messages,
                &update.change,
            ));
        }
        applied
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: i32) -> Message {
        Message {
            id,
            topic: None,
            reply_to: None,
            reply_preview: None,
            ..demo::history(7).remove(0)
        }
    }

    fn event(chat: i64, message: Message) -> ReceivedChange {
        ReceivedChange::Message {
            chat,
            message: Box::new(message),
            is_new: true,
            preserve_reactions: false,
        }
    }

    #[test]
    fn received_messages_keep_full_bot_markup_and_deduplicate_in_the_right_topic() {
        let target = Conversation {
            chat: 1,
            topic: Some(20),
        };
        let mut messages = BTreeMap::new();
        let mut incoming = message(21);
        incoming.topic = Some(20);
        let change = event(1, incoming.clone());
        assert!(apply_change(target, true, true, &mut messages, &change).changed);
        assert!(apply_change(target, true, true, &mut messages, &change).changed);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[&21].bot_markup, incoming.bot_markup);
        assert!(!apply_change(target, true, true, &mut messages, &event(2, message(22))).changed);
        let mut moved = incoming;
        moved.topic = Some(30);
        assert!(apply_change(target, true, true, &mut messages, &event(1, moved)).changed);
        assert!(messages.is_empty());
    }

    #[test]
    fn unread_windows_update_loaded_messages_without_appending_across_a_gap() {
        let target = Conversation::from(1);
        let mut messages = BTreeMap::from([(10, message(10)), (11, message(11))]);
        let newer = apply_change(target, false, false, &mut messages, &event(1, message(80)));
        assert!(newer.newer && !newer.changed);
        assert_eq!(messages.len(), 2);
        let older = apply_change(target, false, false, &mut messages, &event(1, message(2)));
        assert!(older.older && !older.changed);
        let mut edited = message(10);
        edited.text = "Вымышленное изменение".into();
        assert!(apply_change(target, false, false, &mut messages, &event(1, edited)).changed);
        assert_eq!(messages[&10].text, "Вымышленное изменение");
        assert_eq!(messages.len(), 2);
    }

    #[test]
    fn global_deletes_cannot_remove_colliding_channel_message_ids() {
        let change = ReceivedChange::Delete {
            chat: None,
            messages: vec![10],
        };
        let mut messages = BTreeMap::from([(10, message(10))]);
        assert!(!apply_change(1.into(), true, true, &mut messages, &change).changed);
        assert!(apply_change(1.into(), false, true, &mut messages, &change).changed);
        messages.insert(10, message(10));
        assert!(
            !apply_change(
                1.into(),
                true,
                true,
                &mut messages,
                &ReceivedChange::Delete {
                    chat: Some(2),
                    messages: vec![10]
                }
            )
            .changed
        );
        assert!(
            apply_change(
                1.into(),
                true,
                true,
                &mut messages,
                &ReceivedChange::Delete {
                    chat: Some(1),
                    messages: vec![10]
                }
            )
            .changed
        );
    }

    #[test]
    fn minimal_reactions_preserve_the_local_choice_and_full_results_can_remove_it() {
        let mut original = message(10);
        original.reactions = vec![Reaction {
            can_list: true,
            custom: None,
            emoji: "👍".into(),
            count: 2,
            chosen: true,
        }];
        let mut messages = BTreeMap::from([(10, original)]);
        let change = ReceivedChange::Reactions {
            chat: 1,
            message: 10,
            reactions: vec![Reaction {
                can_list: true,
                custom: None,
                emoji: "👍".into(),
                count: 3,
                chosen: false,
            }],
            unread: false,
            minimal: true,
        };
        assert!(apply_change(1.into(), false, true, &mut messages, &change).reconcile);
        assert!(messages[&10].reactions[0].chosen);
        assert_eq!(messages[&10].reactions[0].count, 3);
        let ReceivedChange::Reactions {
            chat,
            message,
            reactions,
            ..
        } = change
        else {
            unreachable!()
        };
        apply_change(
            1.into(),
            false,
            true,
            &mut messages,
            &ReceivedChange::Reactions {
                chat,
                message,
                reactions,
                unread: false,
                minimal: false,
            },
        );
        assert!(!messages[&10].reactions[0].chosen);
    }

    #[test]
    fn poll_results_and_message_edits_are_replayed_in_receive_order() {
        let mut original = message(10);
        original.poll = demo::poll_message(10, demo::sample_quiz()).poll;
        let poll_id = original.poll.as_ref().unwrap().id;
        let mut messages = BTreeMap::from([(10, original.clone())]);
        let poll = ReceivedChange::Poll(
            PollUpdate {
                solution_media: None,
                id: poll_id,
                target: None,
                definition: None,
                results: None,
                total: Some(12),
                solution: None,
                partial: true,
            }
            .into(),
        );
        apply_change(1.into(), false, true, &mut messages, &poll);
        assert_eq!(messages[&10].poll.as_ref().unwrap().total, Some(12));
        let old_total = original.poll.as_ref().unwrap().total;
        apply_change(1.into(), false, true, &mut messages, &event(1, original));
        assert_eq!(messages[&10].poll.as_ref().unwrap().total, old_total);
        apply_change(1.into(), false, true, &mut messages, &poll);
        assert_eq!(messages[&10].poll.as_ref().unwrap().total, Some(12));
    }
}
