use super::*;

type Heads = HashMap<i64, (i32, bool)>;

// Keep folder membership, mute state, pins and local read decisions. A short
// page is authoritative only for a newer preview, not for the list as a whole.
fn advance_preview(chat: &mut Chat, next: &Chat) -> bool {
    if chat.id != next.id || next.last_message_id <= chat.last_message_id {
        return false;
    }
    chat.last_message_id = next.last_message_id;
    chat.last_activity = next.last_activity;
    chat.preview.clone_from(&next.preview);
    chat.preview_sender.clone_from(&next.preview_sender);
    chat.preview_image.clone_from(&next.preview_image);
    chat.preview_outgoing = next.preview_outgoing;
    if next.read_inbox_max_id >= chat.read_inbox_max_id {
        chat.read_inbox_max_id = next.read_inbox_max_id;
        chat.unread = next.unread;
    } else if !chat.saved_messages
        && !next.preview_outgoing
        && next.last_message_id > chat.read_inbox_max_id
    {
        chat.unread = chat.unread.saturating_add(1);
    }
    chat.read_outbox_max_id = chat.read_outbox_max_id.max(next.read_outbox_max_id);
    true
}

pub(super) fn preserve_new_heads(before: &Heads, current: &[Chat], result: &mut [Chat]) {
    for chat in result {
        if let Some(&(start, _)) = before.get(&chat.id)
            && let Some(newer) = current
                .iter()
                .find(|c| c.id == chat.id && c.last_message_id > start)
        {
            advance_preview(chat, newer);
        }
    }
}

impl Ui {
    pub(super) fn dialog_heads(&self) -> Heads {
        self.chats
            .borrow()
            .iter()
            .map(|c| (c.id, (c.last_message_id, c.muted)))
            .collect()
    }

    pub(super) fn check_live_dialogs(self: &Rc<Self>) {
        if !self
            .dialog_check
            .get()
            .is_some_and(|deadline| deadline <= Instant::now())
            || !self.list.is_mapped()
            || (self.split.is_collapsed() && self.split.shows_content())
            || !self
                .window
                .upgrade()
                .is_some_and(|w| w.is_active() && w.visible_dialog().is_none())
            || self.chats.borrow().is_empty()
        {
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        let owner = Arc::downgrade(&client);
        let revision = self.chat_settings_revision.get();
        let folder = if self.archive.is_active() {
            Some(1)
        } else if self.selected_folder().is_some() {
            None
        } else {
            Some(0)
        };
        let pinned = self
            .chats
            .borrow()
            .iter()
            .filter(|c| c.pinned && folder.is_none_or(|f| c.archived == (f == 1)))
            .count();
        let limit = 12 + pinned.min(88) as i32;
        let known = self.dialog_heads();
        let cursor = self.received_cursor.get();
        self.dialog_check.set(None);
        self.job(
            async move {
                let page = tokio::time::timeout(
                    Duration::from_secs(6),
                    client.recent_dialogs(folder, limit, &known),
                )
                .await??;
                Ok((known, page))
            },
            move |ui, result| {
                let delay = result
                    .as_ref()
                    .err()
                    .map_or(Duration::ZERO, Telegram::tail_retry_delay);
                ui.dialog_check.set(Some(Instant::now() + delay));
                let Ok((before, (changed, unknown))) = result else {
                    return;
                };
                if revision != ui.chat_settings_revision.get()
                    || !ui
                        .client
                        .borrow()
                        .as_ref()
                        .is_some_and(|current| owner.ptr_eq(&Arc::downgrade(current)))
                {
                    return;
                }
                if !changed.is_empty()
                    && let Some(events) = ui.received_since(0, cursor)
                {
                    ui.merge_dialog_previews(&before, changed, &events);
                }
                // An archive entry can be outside the full sidebar's 150 rows.
                // Do not refetch the whole list for that same entry on every tick.
                if !ui.chat_refresh.get()
                    && ui.missing_dialog.replace(unknown) != unknown
                    && unknown.is_some()
                {
                    ui.refresh_chats();
                }
            },
        );
    }

    pub(super) fn merge_dialog_previews(
        self: &Rc<Self>,
        before: &Heads,
        changed: Vec<Chat>,
        events: &crate::model::ReceivedBatch,
    ) {
        use crate::model::ReceivedChange;
        let old = self.chats.borrow().clone();
        let mut updated = false;
        for next in changed {
            if events.updates.iter().any(|event| match &event.change {
                ReceivedChange::Delete { chat, messages } => {
                    chat.map_or(!next.supergroup && !next.broadcast, |id| id == next.id)
                        && messages.contains(&next.last_message_id)
                }
                ReceivedChange::Invalidate { chat } => chat.is_none_or(|id| id == next.id),
                _ => false,
            }) {
                continue;
            }
            let mut chats = self.chats.borrow_mut();
            if let Some(chat) = chats.iter_mut().find(|c| c.id == next.id)
                && before
                    .get(&next.id)
                    .is_some_and(|(id, _)| *id == chat.last_message_id)
            {
                updated |= advance_preview(chat, &next);
            }
        }
        if updated {
            self.render_chat_changes(Some(&old));
            if let Some(chat) = self.selection.get().and_then(|id| self.chat_view(id)) {
                self.update_receipts(chat.read_outbox_max_id);
                self.reconcile_dialog_tail(&chat);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_refresh_cannot_undo_local_settings_or_newer_preview() {
        let mut chat = demo::chats().remove(0);
        chat.muted = true;
        chat.pinned = true;
        chat.archived = true;
        chat.read_inbox_max_id = 100;
        chat.last_message_id = 100;
        chat.unread = 0;
        let mut full = vec![chat.clone()];
        let before = HashMap::from([(chat.id, (100, true))]);
        let mut incoming = chat.clone();
        incoming.last_message_id = 101;
        incoming.preview = "Привет".to_string();
        incoming.read_inbox_max_id = 80;
        incoming.preview_outgoing = false;
        incoming.unread = 21;
        incoming.pinned = false;
        incoming.muted = false;
        incoming.archived = false;
        assert!(advance_preview(&mut chat, &incoming));
        assert_eq!(chat.read_inbox_max_id, 100);
        assert_eq!(chat.unread, 1);
        assert!(chat.pinned && chat.archived && chat.muted);
        assert!(!advance_preview(&mut chat, &incoming));
        preserve_new_heads(&before, &[chat.clone()], &mut full);
        assert_eq!(full[0].last_message_id, 101);
        assert_eq!(full[0].preview, "Привет");
        assert_eq!(full[0].unread, 1);
        // A deletion in a later full snapshot remains authoritative.
        let before = HashMap::from([(chat.id, (101, true))]);
        full[0].last_message_id = 99;
        preserve_new_heads(&before, &[chat], &mut full);
        assert_eq!(full[0].last_message_id, 99);
    }
}
