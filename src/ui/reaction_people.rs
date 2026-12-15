use super::*;
use crate::model::{ReactionAuthor, ReactionChoice, ReactionPage};

struct People {
    target: Conversation,
    id: i32,
    generation: u64,
    dialog: glib::WeakRef<adw::Dialog>,
    list: gtk::ListBox,
    status: gtk::Label,
    more: gtk::Button,
    filter: RefCell<Option<ReactionChoice>>,
    offset: RefCell<Option<String>>,
    serial: Cell<u64>,
    seen: RefCell<HashSet<(i64, String, Option<i64>)>>,
}

impl Ui {
    pub(super) fn acknowledge_reactions(self: &Rc<Self>, target: Conversation) {
        if !self.reaction_read_pending.get()
            || self.reaction_read_busy.get()
            || self.conversation() != Some(target)
        {
            return;
        }
        if self.is_demo.get() {
            self.reaction_read_pending.set(false);
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        self.reaction_read_busy.set(true);
        self.reaction_read_pending.set(false);
        let generation = self.generation.get();
        self.job(
            async move {
                tokio::time::timeout(Duration::from_secs(12), client.read_reactions(target)).await?
            },
            move |ui, result| {
                if ui.generation.get() != generation || ui.conversation() != Some(target) {
                    return;
                }
                ui.reaction_read_busy.set(false);
                if result.is_err() {
                    // Retry on the next focus or scroll, never in a tight loop.
                    ui.reaction_read_pending.set(true);
                } else if ui.reaction_read_pending.get() {
                    ui.schedule_visible_read();
                }
            },
        );
    }

    pub(super) fn can_show_reactors(&self, target: Conversation, item: &Message) -> bool {
        !item.ephemeral
            && item.reactions.iter().any(|r| r.can_list)
            && self
                .chat_view(target.chat)
                .is_some_and(|chat| !chat.broadcast && !chat.saved_messages)
    }

    pub(super) fn reaction_chip(
        self: &Rc<Self>,
        target: Conversation,
        item: &Message,
        reaction: &Reaction,
    ) -> gtk::Button {
        let id = item.id;
        let generation = self.generation.get();
        let choice = ReactionChoice {
            emoji: reaction.emoji.clone(),
            custom: reaction.custom,
        };
        let chip = gtk::Button::builder()
            .label(format!("{} {}", reaction.emoji, reaction.count))
            .css_classes(["flat", "reaction-chip"])
            .build();
        if reaction.chosen {
            chip.add_css_class("chosen");
        }
        let list = self.can_show_reactors(target, item);
        let mut tip = if reaction.chosen {
            "Убрать реакцию"
        } else {
            "Поставить реакцию"
        }
        .to_string();
        if list {
            chip.add_css_class("reaction-people-enabled");
            tip.push_str(" · Правая кнопка — кто отреагировал");
            let click = gtk::GestureClick::new();
            click.set_button(gtk::gdk::BUTTON_SECONDARY);
            let filter = choice.clone();
            click.connect_released(glib::clone!(
                #[weak(rename_to=ui)]
                self,
                move |_, _, _, _| {
                    if ui.generation.get() == generation {
                        ui.show_reactors(target, id, Some(filter.clone()));
                    }
                }
            ));
            chip.add_controller(click);
        }
        chip.set_tooltip_text(Some(&tip));
        chip.connect_clicked(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            move |_| {
                if ui.generation.get() == generation
                    && ui.conversation() == Some(target)
                    && ui.messages.borrow().get(&id).is_some_and(|m| {
                        !m.ephemeral && m.reactions.iter().any(|r| choice.matches(r))
                    })
                {
                    ui.toggle_reaction(target.chat, id, choice.clone());
                }
            }
        ));
        chip
    }

    pub(super) fn show_reactors(
        self: &Rc<Self>,
        target: Conversation,
        id: i32,
        filter: Option<ReactionChoice>,
    ) {
        if self.conversation() != Some(target) || self.chat_dialog_open() {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let Some(item) = self
            .messages
            .borrow()
            .get(&id)
            .cloned()
            .filter(|m| self.can_show_reactors(target, m))
        else {
            return;
        };
        let (dialog, toolbar, body) =
            crate::chat_management::dialog_with_toolbar("Кто отреагировал");
        let mut labels = vec!["Все реакции".to_string()];
        let mut filters = vec![None];
        for r in &item.reactions {
            labels.push(format!("{}  {}", r.emoji, r.count));
            filters.push(Some(ReactionChoice {
                emoji: r.emoji.clone(),
                custom: r.custom,
            }));
        }
        let select =
            gtk::DropDown::from_strings(&labels.iter().map(String::as_str).collect::<Vec<_>>());
        select.set_selected(filters.iter().position(|f| *f == filter).unwrap_or(0) as u32);
        select.set_margin_start(16);
        select.set_margin_end(16);
        select.set_margin_bottom(6);
        select.update_property(&[gtk::accessible::Property::Label("Фильтр реакций")]);
        toolbar.add_top_bar(&select);
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        list.add_css_class("boxed-list");
        let status = label("", "dim-label");
        status.set_wrap(true);
        let more = gtk::Button::with_label("Показать ещё");
        body.append(&list);
        body.append(&status);
        body.append(&more);
        let state = Rc::new(People {
            target,
            id,
            generation: self.generation.get(),
            dialog: dialog.downgrade(),
            list,
            status,
            more,
            serial: Cell::new(0),
            filter: RefCell::new(filter),
            offset: RefCell::new(None),
            seen: RefCell::default(),
        });
        state.more.connect_clicked(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            #[weak]
            state,
            move |_| state.fetch(&ui)
        ));
        select.connect_selected_notify(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            #[strong]
            state,
            move |select| {
                let Some(filter) = filters.get(select.selected() as usize) else {
                    return;
                };
                state.filter.replace(filter.clone());
                state.offset.take();
                state.seen.borrow_mut().clear();
                while let Some(row) = state.list.first_child() {
                    state.list.remove(&row);
                }
                state.fetch(&ui);
            }
        ));
        self.reaction_dialog.set(Some(&dialog));
        dialog.present(Some(&window));
        state.fetch(self);
    }
}

impl People {
    fn fetch(self: &Rc<Self>, ui: &Rc<Ui>) {
        let target = self.target;
        let id = self.id;
        let Some(item) = ui
            .messages
            .borrow()
            .get(&id)
            .cloned()
            .filter(|m| ui.can_show_reactors(target, m))
        else {
            self.status.set_text("Сообщение недоступно");
            self.more.set_visible(false);
            return;
        };
        let serial = self.serial.get().wrapping_add(1);
        self.serial.set(serial);
        self.status.set_text("Загрузка…");
        self.more.set_visible(false);
        let filter = self.filter.borrow().clone();
        let offset = self.offset.borrow().clone();
        let demo = ui.is_demo.get();
        let client = ui.client.borrow().clone();
        ui.job(
            async move {
                if demo {
                    return Ok(demo_people(&item, filter.as_ref()));
                }
                let client = client.context("Нет подключения")?;
                tokio::time::timeout(
                    Duration::from_secs(12),
                    client.reaction_people(target.chat, id, filter, offset),
                )
                .await?
            },
            glib::clone!(
                #[weak(rename_to=state)]
                self,
                move |ui, result| {
                    if serial != state.serial.get()
                        || state.generation != ui.generation.get()
                        || ui.conversation() != Some(target)
                        || state.dialog.upgrade().is_none_or(|d| !d.is_visible())
                    {
                        return;
                    }
                    if !ui
                        .messages
                        .borrow()
                        .get(&id)
                        .is_some_and(|m| ui.can_show_reactors(target, m))
                    {
                        state.list.set_visible(false);
                        state.status.set_text("Список больше недоступен");
                        return;
                    }
                    let Ok(page) = result else {
                        state.status.set_text("Не удалось получить список реакций");
                        state.more.set_label("Повторить");
                        state.more.set_visible(true);
                        return;
                    };
                    for author in page.authors {
                        if let Some(peer) = author.peer
                            && !state.seen.borrow_mut().insert((
                                peer,
                                author.choice.emoji.clone(),
                                author.choice.custom,
                            ))
                        {
                            continue;
                        }
                        state.append(ui, author);
                    }
                    state
                        .status
                        .set_text(if state.list.first_child().is_some() {
                            ""
                        } else {
                            "Нет доступных реакций"
                        });
                    state.more.set_label("Показать ещё");
                    state.more.set_visible(page.next.is_some());
                    state.offset.replace(page.next);
                }
            ),
        );
    }

    fn append(&self, ui: &Rc<Ui>, author: ReactionAuthor) {
        let row = adw::ActionRow::builder()
            .title(&author.name)
            .use_markup(false)
            .title_lines(1)
            .build();
        let avatar = adw::Avatar::new(34, Some(&author.name), true);
        if let Some(photo) = author.avatar {
            ui.load_avatar(&avatar, ChatImage::Avatar(photo));
        }
        row.add_prefix(&avatar);
        row.add_suffix(&label(&author.choice.emoji, "title-2"));
        if let Ok(stamp) = glib::DateTime::from_unix_local(author.date)
            && let Ok(time) = stamp.format("%d.%m.%Y  %H:%M")
        {
            row.set_subtitle(&time);
        }
        if let Some(id) = author.peer
            && let Some(dialog) = self.dialog.upgrade()
        {
            row.set_activatable(true);
            row.connect_activated(glib::clone!(
                #[weak]
                ui,
                #[weak]
                dialog,
                move |_| {
                    dialog.force_close();
                    ui.reaction_dialog.set(None);
                    ui.open_profile(id);
                }
            ));
        }
        self.list.append(&row);
    }
}

fn demo_people(item: &Message, filter: Option<&ReactionChoice>) -> ReactionPage {
    let mut authors = Vec::new();
    for r in &item.reactions {
        if filter.is_some_and(|f| !f.matches(r)) {
            continue;
        }
        for i in 0..r.count.min(6) {
            let name = if r.chosen && i == 0 {
                "Вы"
            } else {
                [
                    "Анна Соколова",
                    "Михаил Орлов",
                    "Вера Лис",
                    "Даниил Ким",
                    "Ева Смирнова",
                    "Олег Волков",
                ][i as usize]
            };
            authors.push(ReactionAuthor {
                peer: None,
                avatar: None,
                name: name.into(),
                date: item.timestamp + i64::from(i) * 60,
                choice: ReactionChoice {
                    emoji: r.emoji.clone(),
                    custom: r.custom,
                },
            });
        }
    }
    ReactionPage {
        authors,
        next: None,
    }
}
