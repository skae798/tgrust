use super::*;
use crate::model::ReactionChoice;

const DEMO: &str = "👀 🎉 🤩 😍 🤔 🤯 😱 🤬 🥰 👏 🤡 🤮 💩 🙏 👌 🕊 🤣 🥱 🥴 😁 😐 🐳 ❤‍🔥 🌭 💯 🤗 ⚡ 🍌 🏆 💔 🤨 😎 🫡 😇 🤝 ✍️ 🤓 👎 🎃 ☃️ 🦄 🌚 🍓 🥂 😴 😭 🆒 💘 🙈 😘 😈 👻 🐱 😡 🎄 🎁 🏅";

fn ordered(
    mut items: Vec<ReactionChoice>,
    current: &[Reaction],
    limit: Option<usize>,
) -> Vec<ReactionChoice> {
    if limit.is_some_and(|n| current.len() >= n) {
        items.retain(|item| current.iter().any(|old| item.matches(old)));
    }
    for old in current.iter().filter(|r| r.chosen) {
        if !items.iter().any(|r| r.matches(old)) {
            items.push(ReactionChoice {
                emoji: old.emoji.clone(),
                custom: old.custom,
            });
        }
    }
    let mut seen = HashSet::new();
    items.retain(|r| seen.insert((r.emoji.clone(), r.custom)));
    items.sort_by_key(|choice| !current.iter().any(|r| r.chosen && choice.matches(r)));
    items
}

impl Ui {
    pub(super) fn message_actions_with_reactions(
        self: &Rc<Self>,
        chat: i64,
        message: &Message,
        menu: &gtk::Box,
    ) -> gtk::Box {
        let content = gtk::Box::new(gtk::Orientation::Vertical, 7);
        let actions = crate::action_menu::scroll_content(menu);
        actions.add_css_class("action-sheet");
        actions.set_max_content_height(304);
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 2);
        panel.add_css_class("reaction-island");
        content.append(&panel);
        content.append(&actions);
        if !message.can_reply || message.ephemeral {
            panel.set_visible(false);
            return content;
        }
        let id = message.id;
        let current = message.reactions.clone();
        if self.is_demo.get() {
            let choices = COMMON_REACTIONS
                .iter()
                .copied()
                .chain(DEMO.split_whitespace())
                .map(ReactionChoice::from)
                .collect();
            self.fill_reactions(
                &panel,
                &actions,
                chat,
                id,
                ordered(choices, &current, None),
                &current,
            );
        } else if let Some(client) = self.client.borrow().clone() {
            panel.set_width_request(242);
            let spinner = gtk::Spinner::builder()
                .spinning(true)
                .height_request(34)
                .tooltip_text("Загрузка реакций")
                .build();
            panel.append(&spinner);
            let target = self.conversation();
            let generation = self.generation.get();
            let weak = panel.downgrade();
            let scroll = actions.downgrade();
            self.job(
                async move {
                    tokio::time::timeout(Duration::from_secs(10), client.reaction_choices(chat))
                        .await?
                },
                move |ui, result| {
                    let (Some(panel), Some(actions)) = (weak.upgrade(), scroll.upgrade()) else {
                        return;
                    };
                    if ui.generation.get() != generation
                        || ui.conversation() != target
                        || ui.menu_message.get() != Some(id)
                    {
                        return;
                    }
                    panel.set_width_request(-1);
                    while let Some(child) = panel.first_child() {
                        panel.remove(&child);
                    }
                    match result {
                        Ok(items) => ui.fill_reactions(
                            &panel,
                            &actions,
                            chat,
                            id,
                            ordered(items.choices, &current, items.limit),
                            &current,
                        ),
                        Err(_) => panel.append(&label("Реакции недоступны", "dim-label")),
                    }
                },
            );
        } else {
            panel.set_visible(false);
        }
        content
    }

    fn fill_reactions(
        self: &Rc<Self>,
        panel: &gtk::Box,
        actions: &gtk::ScrolledWindow,
        chat: i64,
        id: i32,
        items: Vec<ReactionChoice>,
        current: &[Reaction],
    ) {
        if items.is_empty() {
            panel.set_visible(false);
            return;
        }
        let grid = gtk::Grid::builder()
            .column_homogeneous(true)
            .column_spacing(1)
            .row_spacing(2)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .child(&grid)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(true)
            .propagate_natural_height(true)
            .max_content_height(154)
            .build();
        panel.append(&scroll);
        let more = items.len() > 6;
        let generation = self.generation.get();
        let target = self.conversation();
        let mut extra = Vec::new();
        for (index, choice) in items.into_iter().enumerate() {
            let chosen = current.iter().any(|r| r.chosen && choice.matches(r));
            let emoji = &choice.emoji;
            let mut title = if chosen {
                format!("Убрать реакцию {emoji}")
            } else {
                format!("Поставить реакцию {emoji}")
            };
            if choice.custom.is_some() {
                title.push_str(" · Эмодзи чата");
            }
            let button = gtk::ToggleButton::builder()
                .label(emoji)
                .active(chosen)
                .tooltip_text(&title)
                .css_classes(["flat", "quick-reaction"])
                .build();
            button.update_property(&[gtk::accessible::Property::Label(&title)]);
            if choice.custom.is_some() {
                button.add_css_class("custom-reaction");
            }
            button.connect_clicked(glib::clone!(
                #[weak(rename_to=ui)]
                self,
                move |button| {
                    if !button.is_mapped()
                        || ui.generation.get() != generation
                        || ui.conversation() != target
                        || ui.menu_message.get() != Some(id)
                        || !ui.messages.borrow().contains_key(&id)
                    {
                        return;
                    }
                    ui.message_menu.popdown();
                    ui.toggle_reaction(chat, id, choice.clone());
                }
            ));
            if index < 6 {
                grid.attach(&button, index as i32, 0, 1, 1);
            } else {
                button.set_visible(false);
                grid.attach(
                    &button,
                    ((index - 6) % 7) as i32,
                    1 + ((index - 6) / 7) as i32,
                    1,
                    1,
                );
                extra.push(button);
            }
        }
        if more {
            let expand = gtk::ToggleButton::builder()
                .icon_name("pan-down-symbolic")
                .tooltip_text("Все реакции")
                .css_classes(["flat", "reaction-expand"])
                .build();
            expand.update_property(&[gtk::accessible::Property::Label("Все реакции")]);
            grid.attach(&expand, 6, 0, 1, 1);
            expand.connect_toggled(glib::clone!(
                #[weak]
                panel,
                #[weak]
                actions,
                #[weak]
                scroll,
                move |button| {
                    let expanded = button.is_active();
                    let title = if expanded {
                        "Свернуть реакции"
                    } else {
                        "Все реакции"
                    };
                    button.set_tooltip_text(Some(title));
                    button.update_property(&[gtk::accessible::Property::Label(title)]);
                    button.set_icon_name(if expanded {
                        "pan-up-symbolic"
                    } else {
                        "pan-down-symbolic"
                    });
                    for item in &extra {
                        item.set_visible(expanded);
                    }
                    scroll.set_policy(
                        gtk::PolicyType::Never,
                        if expanded {
                            gtk::PolicyType::Automatic
                        } else {
                            gtk::PolicyType::Never
                        },
                    );
                    scroll.vadjustment().set_value(0.0);
                    actions.set_max_content_height(if expanded { 190 } else { 304 });
                    if expanded {
                        panel.add_css_class("expanded");
                    } else {
                        panel.remove_css_class("expanded");
                    }
                }
            ));
        } else {
            panel.set_halign(gtk::Align::Center);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chosen_reactions_are_removable_without_adding_forbidden_options() {
        let old = Reaction {
            can_list: true,
            emoji: "🔥".into(),
            custom: None,
            count: 1,
            chosen: true,
        };
        let choices = ordered(
            vec!["👀".into(), "👀".into(), "❤".into()],
            std::slice::from_ref(&old),
            None,
        );
        assert_eq!(choices, vec!["🔥".into(), "👀".into(), "❤".into()]);
        assert!(ordered(vec![], &[], None).is_empty());
        assert_eq!(
            ordered(vec!["❤".into()], &[old], Some(1)),
            vec!["🔥".into()]
        );
    }
}
