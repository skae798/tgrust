mod copy;
pub use copy::CopyContext;

#[cfg(test)]
mod tests;

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use anyhow::{Context, Result};
use gtk::glib;
use tokio::{runtime::Handle, task::AbortHandle};

use crate::model::{AdminLogEntry, AdminLogFilter, AdminLogPage, AdminLogQuery};
use crate::profile::AvatarLoader;

type LoadFuture = Pin<Box<dyn Future<Output = Result<AdminLogPage>> + Send>>;

type FileAction = Box<dyn Fn(&gtk::Button, &crate::model::LogFile, bool)>;
type Thumbnail = Box<dyn Fn(&gtk::Picture, &crate::model::LogFile)>;
pub struct AdminLogContext {
    pub thumbnail: Thumbnail,
    pub file: FileAction,
    pub runtime: Handle,
    pub load: Box<dyn Fn(AdminLogQuery, Option<i64>) -> LoadFuture>,
    pub avatar: AvatarLoader,
    pub copy: Option<CopyContext>,
}

const FILTERS: [(AdminLogFilter, &str); 8] = {
    use AdminLogFilter::*;
    [
        (All, "Все действия"),
        (Members, "Участники"),
        (Permissions, "Роли и ограничения"),
        (Messages, "Сообщения"),
        (Settings, "Настройки чата"),
        (Invites, "Пригласительные ссылки"),
        (Topics, "Темы"),
        (Calls, "Видеочаты"),
    ]
};

pub fn open(anchor: &gtk::Button, context: AdminLogContext) {
    let (dialog, toolbar, body) = crate::chat_management::dialog_with_toolbar("Недавние действия");
    let header = gtk::Box::new(gtk::Orientation::Vertical, 6);
    header.set_margin_top(6);
    header.set_margin_bottom(6);
    header.set_margin_start(16);
    header.set_margin_end(16);
    let search = gtk::SearchEntry::builder()
        .placeholder_text("Поиск по журналу")
        .search_delay(250)
        .build();
    search.update_property(&[gtk::accessible::Property::Label("Поиск по журналу")]);
    header.append(&search);

    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let filters = gtk::DropDown::from_strings(&FILTERS.map(|(_, name)| name));
    filters.set_hexpand(true);
    filters.update_property(&[gtk::accessible::Property::Label("Тип события")]);
    controls.append(&filters);
    let refresh = icon_button("view-refresh-symbolic", "Обновить журнал");
    controls.append(&refresh);
    header.append(&controls);

    let selected_actor = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let actor_name = text(false);
    actor_name.set_hexpand(true);
    selected_actor.append(&actor_name);
    let clear_actor = icon_button("edit-clear-symbolic", "Показать всех исполнителей");
    selected_actor.append(&clear_actor);
    selected_actor.set_visible(false);
    header.append(&selected_actor);
    toolbar.add_top_bar(&header);

    let status = text(false);
    status.add_css_class("dim-label");
    body.append(&status);
    let rows = adw::PreferencesGroup::new();
    body.append(&rows);
    let more = gtk::Button::with_label("Показать ещё");
    more.set_halign(gtk::Align::Center);
    more.set_visible(false);
    body.append(&more);

    let state = Rc::new(Log {
        context,
        dialog: dialog.downgrade(),
        copies: copy::Copies::default(),
        search,
        filters,
        selected_actor,
        actor_name,
        status,
        more,
        rows,
        widgets: RefCell::new(Vec::new()),
        actor: Cell::new(None),
        search_query: RefCell::new(String::new()),
        next: Cell::new(None),
        pending: RefCell::new(None),
        generation: Cell::new(0),
        closed: Cell::new(false),
    });
    state.search.connect_search_changed(glib::clone!(
        #[weak]
        state,
        move |_| {
            let changed = state.search.text().trim() != state.search_query.borrow().as_str();
            if changed {
                state.refresh();
            }
        }
    ));
    state.filters.connect_selected_notify(glib::clone!(
        #[weak]
        state,
        move |_| state.refresh()
    ));
    refresh.connect_clicked(glib::clone!(
        #[weak]
        state,
        move |_| state.refresh()
    ));
    clear_actor.connect_clicked(glib::clone!(
        #[weak]
        state,
        move |_| {
            state.actor.set(None);
            state.selected_actor.set_visible(false);
            state.refresh();
        }
    ));
    state.more.connect_clicked(glib::clone!(
        #[weak]
        state,
        move |_| state.load()
    ));
    dialog.connect_closed({
        let state = state.clone();
        move |_| {
            state.closed.set(true);
            state.cancel();
            state.cancel_copies();
        }
    });
    state.load();
    dialog.set_focus(Some(&state.search));
    dialog.present(Some(anchor));
}

struct Log {
    context: AdminLogContext,
    dialog: glib::WeakRef<adw::Dialog>,
    copies: copy::Copies,
    search: gtk::SearchEntry,
    filters: gtk::DropDown,
    selected_actor: gtk::Box,
    actor_name: gtk::Label,
    status: gtk::Label,
    more: gtk::Button,
    rows: adw::PreferencesGroup,
    widgets: RefCell<Vec<gtk::Widget>>,
    actor: Cell<Option<i64>>,
    search_query: RefCell<String>,
    next: Cell<Option<i64>>,
    pending: RefCell<Option<AbortHandle>>,
    generation: Cell<u64>,
    closed: Cell<bool>,
}

impl Log {
    fn cancel(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        if let Some(task) = self.pending.take() {
            task.abort();
        }
    }

    fn refresh(self: &Rc<Self>) {
        self.cancel();
        self.search_query
            .replace(self.search.text().trim().to_owned());
        self.next.set(None);
        for row in self.widgets.take() {
            self.rows.remove(&row);
        }
        self.status.set_visible(false);
        self.more.set_visible(false);
        self.load();
    }

    fn load(self: &Rc<Self>) {
        if self.closed.get() || self.pending.borrow().is_some() {
            return;
        }
        let query = AdminLogQuery {
            text: self.search_query.borrow().clone(),
            filter: FILTERS
                .get(self.filters.selected() as usize)
                .map_or(AdminLogFilter::All, |(filter, _)| *filter),
            actor: self.actor.get(),
        };
        let search = query.text.clone();
        let request = (self.context.load)(query, self.next.get());
        let task = self.context.runtime.spawn(async move {
            tokio::time::timeout(Duration::from_secs(15), request)
                .await
                .context("Telegram не прислал журнал вовремя")?
        });
        self.pending.replace(Some(task.abort_handle()));
        self.more.set_visible(false);
        self.set_status("Загрузка журнала…");
        let generation = self.generation.get();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = task
                .await
                .map_err(anyhow::Error::from)
                .and_then(|page| page);
            let Some(state) = weak
                .upgrade()
                .filter(|state| !state.closed.get() && state.generation.get() == generation)
            else {
                return;
            };
            state.pending.take();
            if state.search.text().trim() != search {
                return;
            }
            match result {
                Ok(page) => state.show(page),
                Err(error) => {
                    state.set_status(&format!("Не удалось получить журнал. {error}"));
                    state.more.set_label("Повторить");
                    state.more.set_visible(true);
                }
            }
        });
    }

    fn show(self: &Rc<Self>, page: AdminLogPage) {
        self.next.set(page.next);
        for entry in page.entries {
            let row = self.row(entry);
            self.rows.add(&row);
            self.widgets.borrow_mut().push(row);
        }
        self.set_status(if self.widgets.borrow().is_empty() {
            "Событий не найдено."
        } else {
            ""
        });
        self.more.set_label("Показать ещё");
        self.more.set_visible(page.next.is_some());
    }

    fn set_status(&self, message: &str) {
        self.status.set_text(message);
        self.status.set_visible(!message.is_empty());
    }

    fn watch_thumbnail(self: &Rc<Self>, picture: &gtk::Picture, source: crate::model::LogFile) {
        let pending = Rc::new(Cell::new(true));
        let signals = Rc::new(RefCell::new(
            None::<(
                gtk::Adjustment,
                glib::SignalHandlerId,
                glib::SignalHandlerId,
            )>,
        ));
        picture.connect_unmap(glib::clone!(
            #[strong]
            signals,
            move |_| {
                if let Some((adj, a, b)) = signals.take() {
                    adj.disconnect(a);
                    adj.disconnect(b);
                }
            }
        ));
        picture.connect_map(glib::clone!(
            #[weak(rename_to=state)]
            self,
            move |pic| {
                if !pending.get() {
                    return;
                }
                let Some(scroll) = pic
                    .ancestor(gtk::ScrolledWindow::static_type())
                    .and_downcast::<gtk::ScrolledWindow>()
                else {
                    return;
                };
                // The adjustment changes before GTK lays out the new viewport.
                // Coalesce changes and measure the card after allocation.
                let queued = Rc::new(Cell::new(false));
                let schedule = glib::clone!(
                    #[weak]
                    state,
                    #[weak]
                    scroll,
                    #[weak]
                    pic,
                    #[strong]
                    pending,
                    #[strong]
                    source,
                    move || {
                        if !pending.get() || queued.replace(true) {
                            return;
                        }
                        glib::timeout_add_local_once(
                            Duration::from_millis(60),
                            glib::clone!(
                                #[strong]
                                queued,
                                #[weak]
                                state,
                                #[weak]
                                pic,
                                #[weak]
                                scroll,
                                #[strong]
                                pending,
                                #[strong]
                                source,
                                move || {
                                    queued.set(false);
                                    if pending.get()
                                        && pic.is_mapped()
                                        && pic.compute_bounds(&scroll).is_some_and(|r| {
                                            r.y() < scroll.height() as f32 + 160.
                                                && r.y() + r.height() > -160.
                                        })
                                    {
                                        pending.set(false);
                                        (state.context.thumbnail)(&pic, &source);
                                    }
                                }
                            ),
                        );
                    }
                );
                let adj = scroll.vadjustment();
                let a = adj.connect_value_changed({
                    let schedule = schedule.clone();
                    move |_| schedule()
                });
                let b = adj.connect_changed({
                    let schedule = schedule.clone();
                    move |_| schedule()
                });
                signals.replace(Some((adj, a, b)));
                schedule();
            }
        ));
    }

    fn row(self: &Rc<Self>, entry: AdminLogEntry) -> gtk::Widget {
        let author = &entry.actor;
        let subtitle = glib::DateTime::from_unix_local(i64::from(entry.date))
            .and_then(|date| date.format("%d.%m.%Y %H:%M"))
            .ok()
            .map_or_else(
                || format!("Исполнитель: {}", author.name),
                |date| format!("Исполнитель: {} · {date}", author.name),
            );
        let subtitle = entry.subject.as_ref().map_or_else(
            || subtitle.clone(),
            |subject| format!("{subject}\n{subtitle}"),
        );
        let subtitle = if let Some((last, others)) = entry.files.split_last() {
            let kind = if let Some(playback) = last.playback {
                playback.title()
            } else if matches!(last.file, crate::model::AttachmentThumbnail::Photo(_)) {
                "Фото"
            } else {
                "Файл"
            };
            let count = if others.is_empty() {
                ""
            } else {
                " · две версии"
            };
            format!("{subtitle}\n{kind}{count}")
        } else {
            subtitle
        };
        let avatar = adw::Avatar::new(30, Some(&author.name), true);
        if let Some(photo) = author.avatar {
            (self.context.avatar)(&avatar, photo);
        }
        let actor_filter = author
            .filter_id
            .filter(|id| Some(*id) != self.actor.get())
            .map(|id| {
                let title = format!("Действия исполнителя — {}", author.name);
                let button = icon_button("system-users-symbolic", &title);
                let name = author.name.clone();
                button.connect_clicked(glib::clone!(
                    #[weak(rename_to = state)]
                    self,
                    move |_| {
                        state.actor.set(Some(id));
                        state.actor_name.set_text(&format!("Исполнитель · {name}"));
                        state.selected_actor.set_visible(true);
                        state.refresh();
                    }
                ));
                button
            });
        let copy = self.copy_button(entry.deleted_text);
        if entry.details.is_some() || copy.is_some() || !entry.files.is_empty() {
            let row = adw::ExpanderRow::builder()
                .use_markup(false)
                .title(&entry.action)
                .subtitle(&subtitle)
                .title_lines(2)
                .subtitle_lines(4)
                .build();
            row.add_prefix(&avatar);
            if let Some(button) = actor_filter {
                row.add_suffix(&button);
            }
            let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
            body.set_margin_top(12);
            body.set_margin_bottom(12);
            body.set_margin_start(12);
            body.set_margin_end(12);
            if let Some(details) = entry.details {
                let label = text(true);
                label.set_text(&details);
                body.append(&label);
            }
            row.set_expanded(!entry.files.is_empty());
            for file in entry.files {
                let can_open = file.preview || file.playback.is_some();
                let card = gtk::Button::builder().hexpand(true).build();
                let stack = gtk::Box::new(gtk::Orientation::Vertical, 6);
                card.set_child(Some(&stack));
                let icon = gtk::Image::from_icon_name(if file.playback.is_some() {
                    "media-playback-start-symbolic"
                } else if file.preview {
                    "image-x-generic-symbolic"
                } else {
                    "document-save-symbolic"
                });
                icon.set_pixel_size(28);
                if file.preview {
                    let frame = gtk::Overlay::new();
                    frame.set_height_request(152);
                    frame.set_child(Some(&icon));
                    let picture = gtk::Picture::builder().can_shrink(true).build();
                    picture.set_widget_name(&format!(
                        "log-thumbnail-{}-{}",
                        file.event, file.previous
                    ));
                    frame.add_overlay(&picture);
                    stack.append(&frame);
                    self.watch_thumbnail(&picture, file.clone());
                    if file.playback.is_some() {
                        let play = gtk::Image::from_icon_name("media-playback-start-symbolic");
                        play.set_pixel_size(24);
                        play.set_halign(gtk::Align::Center);
                        play.set_valign(gtk::Align::Center);
                        play.add_css_class("osd");
                        frame.add_overlay(&play);
                    }
                } else {
                    stack.append(&icon);
                }
                let source = file.clone();
                card.connect_clicked(glib::clone!(
                    #[weak(rename_to=state)]
                    self,
                    move |b| (state.context.file)(b, &source, can_open)
                ));
                card.set_tooltip_text(Some(if can_open {
                    "Открыть вложение"
                } else {
                    "Сохранить вложение"
                }));
                let description = if file.previous {
                    format!("До изменения · {}", file.name)
                } else {
                    file.name.clone()
                };
                let name = text(false);
                name.set_text(&description);
                name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
                stack.append(&name);
                body.append(&card);
                let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                actions.set_homogeneous(true);
                for (preview, title) in [(true, "Открыть"), (false, "Сохранить")] {
                    if preview && !(file.preview || file.playback.is_some()) {
                        continue;
                    }
                    let button = gtk::Button::with_label(title);
                    button.set_widget_name(&format!(
                        "event-{}-{}-{}",
                        file.event, file.previous, preview
                    ));
                    let source = file.clone();
                    button.connect_clicked(glib::clone!(
                        #[weak(rename_to=state)]
                        self,
                        move |b| (state.context.file)(b, &source, preview)
                    ));
                    actions.append(&button);
                }
                body.append(&actions);
            }
            if let Some(copy) = copy {
                body.append(&copy);
            }
            row.add_row(&body);
            row.upcast()
        } else {
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .title(&entry.action)
                .subtitle(&subtitle)
                .title_lines(2)
                .subtitle_lines(4)
                .build();
            row.add_prefix(&avatar);
            if let Some(button) = actor_filter {
                row.add_suffix(&button);
            }
            row.upcast()
        }
    }
}

fn icon_button(icon: &str, label: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_valign(gtk::Align::Center);
    button.set_tooltip_text(Some(label));
    button.update_property(&[gtk::accessible::Property::Label(label)]);
    button
}

fn text(selectable: bool) -> gtk::Label {
    gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(selectable)
        .build()
}
