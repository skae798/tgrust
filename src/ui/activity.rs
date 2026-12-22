use super::*;

// Telegram groups replies to the account with mentions. Reactions have their own queue.
pub(super) struct Activity {
    pub buttons: [gtk::Button; 2],
    ids: RefCell<[Vec<i32>; 2]>,
    busy: [Cell<bool>; 2],
    dirty: [Cell<bool>; 2],
    reading: Cell<bool>,
    checked: Cell<Option<Instant>>,
    more: [Cell<bool>; 2],
}

impl Activity {
    pub fn new(overlay: &gtk::Overlay) -> Self {
        let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
        column.set_halign(gtk::Align::End);
        column.set_valign(gtk::Align::End);
        column.set_margin_end(12);
        column.set_margin_bottom(10);
        let buttons = [
            ("@", "К непрочитанному ответу или упоминанию"),
            ("♥", "К новой реакции"),
        ]
        .map(|(icon, title)| {
            let button = gtk::Button::builder()
                .label(icon)
                .tooltip_text(title)
                .visible(false)
                .css_classes(["circular", "suggested-action", "activity-jump"])
                .build();
            button.update_property(&[gtk::accessible::Property::Label(title)]);
            column.append(&button);
            button
        });
        overlay.add_overlay(&column);
        Self {
            buttons,
            ids: Default::default(),
            busy: Default::default(),
            dirty: Default::default(),
            reading: Default::default(),
            checked: Cell::new(None),
            more: Default::default(),
        }
    }
    pub fn reset(&self) {
        self.reading.set(false);
        for i in 0..2 {
            self.busy[i].set(false);
            self.dirty[i].set(false);
            self.show(i == 1, vec![]);
        }
    }
    pub fn show(&self, reactions: bool, ids: Vec<i32>) {
        let i = reactions as usize;
        self.more[i].set(ids.len() >= 50);
        let visible = !ids.is_empty();
        self.ids.borrow_mut()[i] = ids;
        self.buttons[i].set_visible(visible);
    }
    pub(super) fn enqueue(&self, reactions: bool, id: i32) {
        if id <= 0 {
            return;
        }
        let i = reactions as usize;
        let mut q = self.ids.borrow_mut();
        if let Err(pos) = q[i].binary_search(&id) {
            q[i].insert(pos, id);
            self.buttons[i].set_visible(true);
        }
    }
    pub fn remove(&self, ids: &[i32]) {
        for (i, queue) in self.ids.borrow_mut().iter_mut().enumerate() {
            queue.retain(|id| !ids.contains(id));
            self.buttons[i].set_visible(!queue.is_empty());
        }
    }
}

impl Ui {
    pub(super) fn connect_activity(self: &Rc<Self>) {
        for (i, button) in self.activity.buttons.iter().enumerate() {
            button.connect_clicked(glib::clone!(
                #[weak(rename_to=ui)]
                self,
                move |_| {
                    let first = ui.activity.ids.borrow()[i].first().copied();
                    if let Some(id) = first {
                        if let Some(chat) = ui.selection.get()
                            && ui.message_bubble(id).is_some()
                        {
                            ui.open_reply(chat, id);
                        } else {
                            ui.reopen_conversation(Some(id));
                        }
                    }
                }
            ));
        }
    }
    pub(super) fn check_activity(self: &Rc<Self>) {
        if !self.is_demo.get()
            && self.loaded.get()
            && self
                .activity
                .checked
                .get()
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
            && self
                .conversation()
                .is_some_and(|t| self.conversation_in_foreground(t))
        {
            self.refresh_activity();
        }
    }
    pub(super) fn refresh_activity(self: &Rc<Self>) {
        self.activity.checked.set(Some(Instant::now()));
        self.refresh_activity_kind(false);
        self.refresh_activity_kind(true);
    }
    pub(super) fn refresh_activity_kind(self: &Rc<Self>, reactions: bool) {
        let Some(target) = self.conversation() else {
            return;
        };
        let i = reactions as usize;
        let a = &self.activity;
        if self.is_demo.get() {
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        if a.reading.get() || a.busy[i].get() {
            a.dirty[i].set(true);
            return;
        }
        a.busy[i].set(true);
        a.dirty[i].set(false);
        let generation = self.generation.get();
        self.job(
            async move {
                tokio::time::timeout(
                    Duration::from_secs(12),
                    client.unread_activity(target, reactions),
                )
                .await?
            },
            move |ui, result| {
                if generation != ui.generation.get() || ui.conversation() != Some(target) {
                    return;
                }
                let a = &ui.activity;
                a.busy[i].set(false);
                // A newer push or a concurrent read supersedes this response.
                if a.dirty[i].get() || a.reading.get() {
                    ui.refresh_activity_kind(reactions);
                } else if let Ok(ids) = result {
                    a.show(reactions, ids);
                }
                ui.schedule_visible_read();
            },
        );
    }

    fn finish_activity_read(&self, ids: &[i32]) {
        let mut messages = self.messages.borrow_mut();
        for id in ids {
            if let Some(m) = messages.get_mut(id) {
                m.unread_mention = false;
                m.unread_reaction = false;
            }
        }
        drop(messages);
        self.activity.remove(ids);
    }

    pub(super) fn read_visible_activity(self: &Rc<Self>, target: Conversation) {
        let a = &self.activity;
        if self.conversation() != Some(target)
            || a.reading.get()
            || !self.loaded.get()
            || !self.scroll.is_mapped()
            || self.history_scroll.get().is_some()
            || (self.split.is_collapsed() && !self.split.shows_content())
        {
            return;
        }
        // The oldest server page may not include newly arrived activity.
        // Also inspect flags on messages already loaded at the current scroll position.
        let messages = self.messages.borrow();
        let extra = messages
            .values()
            .filter(|m| m.id > 0 && !m.ephemeral && (m.unread_mention || m.unread_reaction))
            .map(|m| m.id);
        let mut ids: Vec<_> = a
            .ids
            .borrow()
            .iter()
            .flatten()
            .copied()
            .chain(extra)
            .filter(|id| {
                if messages.get(id).is_none_or(|m| m.ephemeral) {
                    return false;
                }
                let Some(row) = self.message_bubble(*id) else {
                    return false;
                };
                let Some(r) = row.compute_bounds(&self.scroll) else {
                    return false;
                };
                let bottom = r.y() + r.height();
                row.is_mapped() && bottom > 0. && bottom <= self.scroll.height() as f32 + 0.5
            })
            .collect();
        drop(messages);
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            return;
        }
        if self.is_demo.get() {
            self.finish_activity_read(&ids);
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        a.reading.set(true);
        for i in 0..2 {
            if a.busy[i].get() {
                a.dirty[i].set(true);
            }
        }
        let generation = self.generation.get();
        self.job(
            async move {
                tokio::time::timeout(
                    Duration::from_secs(12),
                    client.read_activity(target, ids.clone()),
                )
                .await??;
                Ok(ids)
            },
            move |ui, result| {
                if generation != ui.generation.get() || ui.conversation() != Some(target) {
                    return;
                }
                let a = &ui.activity;
                a.reading.set(false);
                if let Ok(ids) = result {
                    ui.finish_activity_read(&ids);
                    ui.schedule_visible_read();
                }
                for i in 0..2 {
                    if a.dirty[i].get() || (a.more[i].get() && a.ids.borrow()[i].len() < 5) {
                        ui.refresh_activity_kind(i == 1);
                    }
                }
            },
        );
    }
}
