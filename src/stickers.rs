mod grid;
pub(crate) use grid::preview_tile;
mod packs;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use adw::prelude::*;
use anyhow::{Context, Result};
use gtk::glib;
use tokio::runtime::Handle;

use crate::model::{Sticker, StickerCollection, StickerKind, StickerSource};
use crate::telegram::Telegram;

type SendSticker = Pin<Box<dyn Future<Output = Result<()>>>>;

pub struct ContextData {
    pub runtime: Handle,
    pub client: Option<Arc<Telegram>>,
    pub demo_favorites: Rc<RefCell<HashSet<i64>>>,
    pub demo_packs: Rc<RefCell<crate::demo::StickerPacks>>,
    pub send: Box<dyn Fn(Sticker, i64) -> SendSticker>,
}

struct Picker {
    context: ContextData,
    dialog: glib::WeakRef<adw::Dialog>,
    collections: RefCell<Vec<StickerCollection>>,
    names: gtk::StringList,
    source: gtk::DropDown,
    search: gtk::SearchEntry,
    search_timer: RefCell<Option<glib::SourceId>>,
    open_pack: gtk::Button,
    pack_action: gtk::Button,
    notice: RefCell<Option<String>>,
    pending_pack: RefCell<Option<String>>,
    flow: gtk::FlowBox,
    grid: grid::Grid,
    status: gtk::Label,
    retry: gtk::Button,
    request: RefCell<Option<tokio::task::AbortHandle>>,
    images: RefCell<Vec<tokio::task::AbortHandle>>,
    generation: Cell<u64>,
    closed: Cell<bool>,
    sending: Cell<bool>,
    editing: Cell<bool>,
    favorite_focus: Cell<Option<i64>>,
    attempt: Cell<Option<(i64, i64)>>,
}

pub fn open(window: &adw::ApplicationWindow, context: ContextData) -> adw::Dialog {
    build(window, context).0
}

fn build(window: &adw::ApplicationWindow, context: ContextData) -> (adw::Dialog, Rc<Picker>) {
    let dialog = adw::Dialog::builder()
        .title("Стикеры")
        .content_width(520)
        .content_height(640)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
    body.set_margin_start(12);
    body.set_margin_end(12);
    body.set_margin_top(8);
    body.set_margin_bottom(12);
    let names = gtk::StringList::new(&[]);
    let source = gtk::DropDown::new(Some(names.clone()), None::<gtk::Expression>);
    source.set_enable_search(true);
    source.update_property(&[gtk::accessible::Property::Label("Набор стикеров")]);
    let open_pack = gtk::Button::from_icon_name("insert-link-symbolic");
    open_pack.set_tooltip_text(Some("Открыть набор по ссылке"));
    open_pack.update_property(&[gtk::accessible::Property::Label("Открыть набор по ссылке")]);
    let search = gtk::SearchEntry::builder()
        .placeholder_text("Поиск по эмодзи")
        .build();
    search.update_property(&[gtk::accessible::Property::Label("Поиск стикеров по эмодзи")]);
    search.set_tooltip_text(Some(
        "Поиск стикеров Telegram по эмодзи; очистите поле, чтобы вернуться к набору",
    ));
    let pack_action = gtk::Button::new();
    pack_action.set_visible(false);
    for (entry, button) in [
        (search.upcast_ref::<gtk::Widget>(), &open_pack),
        (source.upcast_ref(), &pack_action),
    ] {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        entry.set_hexpand(true);
        row.append(entry);
        row.append(button);
        body.append(&row);
    }
    let status = gtk::Label::builder()
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .xalign(0.0)
        .build();
    status.add_css_class("dim-label");
    status.connect_label_notify(|label| label.set_visible(!label.text().is_empty()));
    body.append(&status);
    let retry = gtk::Button::with_label("Повторить загрузку");
    retry.set_visible(false);
    body.append(&retry);
    let flow = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(3)
        .max_children_per_line(5)
        .row_spacing(3)
        .column_spacing(3)
        .css_classes(["sticker-grid"])
        .valign(gtk::Align::Start)
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .child(&flow)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    body.append(&scroll);
    toolbar.set_content(Some(&body));
    dialog.set_child(Some(&toolbar));
    dialog.set_focus(Some(&search));
    let state = Rc::new(Picker {
        context,
        dialog: dialog.downgrade(),
        collections: RefCell::new(Vec::new()),
        names,
        source,
        search,
        search_timer: RefCell::default(),
        open_pack,
        pack_action,
        notice: RefCell::new(None),
        pending_pack: RefCell::new(None),
        flow,
        grid: grid::Grid::new(scroll),
        status,
        retry,
        request: RefCell::new(None),
        images: RefCell::new(Vec::new()),
        generation: Cell::new(0),
        closed: Cell::new(false),
        sending: Cell::new(false),
        editing: Cell::new(false),
        favorite_focus: Cell::new(None),
        attempt: Cell::new(None),
    });
    state.open_pack.connect_clicked(glib::clone!(
        #[weak]
        state,
        move |_| state.ask_pack()
    ));
    state.pack_action.connect_clicked(glib::clone!(
        #[weak]
        state,
        move |_| state.ask_pack_change()
    ));
    state.source.connect_selected_notify(glib::clone!(
        #[weak]
        state,
        move |_| {
            state.favorite_focus.set(None);
            state.load();
        }
    ));
    state.search.connect_changed(glib::clone!(
        #[weak]
        state,
        move |_| state.query_changed()
    ));
    state.search.connect_activate(glib::clone!(
        #[weak]
        state,
        move |_| state.load()
    ));
    state
        .search
        .connect_stop_search(|search| search.set_text(""));
    state.retry.connect_clicked(glib::clone!(
        #[weak]
        state,
        move |_| {
            if state.sending.get() || state.editing.get() {
                return;
            }
            let pending = state.pending_pack.borrow().clone();
            if let Some(name) = pending {
                state.open_named_pack(&name);
            } else if state.collections.borrow().is_empty() {
                state.load_collections();
            } else {
                state.load();
            }
        }
    ));
    dialog.connect_closed({
        let state = state.clone();
        move |_| {
            state.closed.set(true);
            state.grid.clear();
            state.cancel_loading();
        }
    });
    state.watch_grid();
    state.load_collections();
    dialog.present(Some(window));
    (dialog, state)
}

impl Picker {
    fn cancel_loading(&self) {
        if let Some(timer) = self.search_timer.take() {
            timer.remove();
        }
        self.generation.set(self.generation.get().wrapping_add(1));
        if let Some(request) = self.request.take() {
            request.abort();
        }
        for image in self.images.take() {
            image.abort();
        }
    }

    fn run<T, F>(self: &Rc<Self>, future: F, complete: impl FnOnce(&Rc<Self>, Result<T>) + 'static)
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        let generation = self.generation.get();
        let task = self.context.runtime.spawn(async move {
            tokio::time::timeout(Duration::from_secs(25), future)
                .await
                .context("Telegram не ответил вовремя")?
        });
        self.request.replace(Some(task.abort_handle()));
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = task
                .await
                .map_err(anyhow::Error::from)
                .and_then(|result| result);
            if let Some(state) = weak.upgrade()
                && !state.closed.get()
                && state.generation.get() == generation
            {
                state.request.take();
                complete(&state, result);
            }
        });
    }

    fn fail(&self, error: anyhow::Error) {
        self.status
            .set_text(&format!("Не удалось загрузить стикеры. {error}"));
        self.retry.set_visible(true);
        self.source
            .set_sensitive(self.search.text().trim().is_empty());
        self.search
            .set_sensitive(!self.collections.borrow().is_empty());
    }

    fn load_collections(self: &Rc<Self>) {
        self.cancel_loading();
        self.status.set_text("Загрузка наборов…");
        self.retry.set_visible(false);
        self.source.set_sensitive(false);
        self.search.set_sensitive(false);
        if let Some(client) = self.context.client.clone() {
            self.run(
                async move { client.sticker_collections().await },
                |state, result| match result {
                    Ok(collections) => state.set_collections(collections),
                    Err(error) => state.fail(error),
                },
            );
        } else {
            let collections = self.context.demo_packs.borrow().collections();
            self.set_collections(collections);
        }
    }

    fn set_collections(self: &Rc<Self>, collections: Vec<StickerCollection>) {
        let labels = collections
            .iter()
            .map(|item| item.title.clone())
            .collect::<Vec<_>>();
        self.collections.replace(collections);
        let generation = self.generation.get();
        self.names.splice(
            0,
            self.names.n_items(),
            &labels.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        self.source.set_sensitive(true);
        self.search.set_sensitive(true);
        // The first insertion emits selected-notify; load explicitly only if it did not.
        if self.generation.get() == generation {
            self.load();
        }
    }

    fn load(self: &Rc<Self>) {
        if self.closed.get() || self.sending.get() || self.editing.get() {
            return;
        }
        let Some(source) = self
            .collections
            .borrow()
            .get(self.source.selected() as usize)
            .map(|item| item.source)
        else {
            return;
        };
        let query = match crate::model::sticker_emoji_query(self.search.text().as_str()) {
            Ok(query) => query,
            Err(error) => {
                self.status.set_text(&error.to_string());
                return;
            }
        };
        self.source.set_sensitive(query.is_none());
        let installed = self
            .collections
            .borrow()
            .get(self.source.selected() as usize)
            .and_then(|item| item.installed);
        self.pack_action
            .set_visible(installed.is_some() && query.is_none());
        let (icon, title) = if installed == Some(true) {
            ("list-remove-symbolic", "Убрать набор")
        } else {
            ("list-add-symbolic", "Добавить набор")
        };
        self.pack_action.set_icon_name(icon);
        self.pack_action.set_tooltip_text(Some(title));
        self.pack_action
            .update_property(&[gtk::accessible::Property::Label(title)]);
        self.pending_pack.take();
        self.cancel_loading();
        self.status.set_text("Загрузка стикеров…");
        self.retry.set_visible(false);
        self.grid.clear();
        while let Some(child) = self.flow.first_child() {
            self.flow.remove(&child);
        }
        if let Some(client) = self.context.client.clone() {
            self.run(
                async move {
                    if let Some(query) = query {
                        client.search_stickers(&query).await
                    } else {
                        client.sticker_list(source).await
                    }
                },
                |state, result| match result {
                    Ok(stickers) => state.render(stickers),
                    Err(error) => state.fail(error),
                },
            );
        } else {
            let favorites = self.context.demo_favorites.borrow();
            let stickers = demo_stickers(StickerSource::Recent)
                .into_iter()
                .filter_map(|mut sticker| {
                    sticker.favorite = favorites.contains(&sticker.id);
                    let matches = query.as_ref().map_or_else(
                        || source != StickerSource::Favorites || sticker.favorite,
                        |query| {
                            sticker.emoji.trim_end_matches('\u{fe0f}')
                                == query.trim_end_matches('\u{fe0f}')
                        },
                    );
                    matches.then_some(sticker)
                })
                .collect();
            drop(favorites);
            self.render(stickers);
        }
    }

    fn query_changed(self: &Rc<Self>) {
        if self.closed.get() || self.sending.get() || self.editing.get() {
            return;
        }
        self.cancel_loading();
        self.favorite_focus.set(None);
        self.pending_pack.take();
        self.retry.set_visible(false);
        self.pack_action.set_visible(false);
        self.grid.clear();
        while let Some(child) = self.flow.first_child() {
            self.flow.remove(&child);
        }
        if self.search.text().trim().is_empty() {
            self.load();
            return;
        }
        self.source.set_sensitive(false);
        self.status.set_text("Поиск по эмодзи…");
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(Duration::from_millis(250), move || {
            if let Some(state) = weak.upgrade() {
                state.search_timer.take();
                state.load();
            }
        });
        self.search_timer.replace(Some(timer));
    }

    fn render(self: &Rc<Self>, stickers: Vec<Sticker>) {
        let focus = self.favorite_focus.take();
        let mut restored = false;
        self.status.set_text(
            self.notice
                .take()
                .as_deref()
                .unwrap_or(if stickers.is_empty() {
                    if self.search.text().trim().is_empty() {
                        "Здесь пока нет стикеров"
                    } else {
                        "Стикеры не найдены"
                    }
                } else {
                    ""
                }),
        );
        for sticker in stickers {
            let image = gtk::Stack::new();

            let fallback = gtk::Label::new(Some(if sticker.emoji.is_empty() {
                "✦"
            } else {
                &sticker.emoji
            }));
            fallback.add_css_class("title-1");
            fallback.set_ellipsize(gtk::pango::EllipsizeMode::End);
            fallback.set_tooltip_text(Some("Изображение стикера недоступно"));
            image.add_named(&fallback, Some("fallback"));
            let picture = gtk::Picture::builder()
                .can_shrink(true)
                .content_fit(gtk::ContentFit::Contain)
                .build();
            image.add_named(&picture, Some("image"));
            let button = self.tile(&sticker, &image, &picture);
            button.add_css_class("flat");
            button.add_css_class("sticker-send");
            button.set_tooltip_text(Some(&sticker.label()));
            button.update_property(&[gtk::accessible::Property::Label(&sticker.label())]);
            button.set_widget_name(&format!("sticker-{}", sticker.id));
            let sent_sticker = sticker.clone();
            button.connect_clicked(glib::clone!(
                #[weak(rename_to = state)]
                self,
                move |_| state.send(sent_sticker.clone())
            ));
            let favorite = gtk::Button::builder()
                .icon_name(if sticker.favorite {
                    "starred-symbolic"
                } else {
                    "non-starred-symbolic"
                })
                .tooltip_text(if sticker.favorite {
                    "Убрать из избранных стикеров"
                } else {
                    "В избранные стикеры"
                })
                .halign(gtk::Align::End)
                .valign(gtk::Align::End)
                .build();
            favorite.add_css_class("sticker-star");
            if sticker.favorite {
                favorite.add_css_class("accent");
            }
            favorite.add_css_class("flat");
            favorite.update_property(&[gtk::accessible::Property::Label(if sticker.favorite {
                "Убрать из избранных стикеров"
            } else {
                "В избранные стикеры"
            })]);
            if focus == Some(sticker.id) {
                restored = true;
                let claimed = Cell::new(false);
                favorite.connect_map(move |button| {
                    if !claimed.replace(true) {
                        button.grab_focus();
                    }
                });
            }

            favorite.set_widget_name(&format!("favorite-{}", sticker.id));
            favorite.connect_clicked(glib::clone!(
                #[weak(rename_to = state)]
                self,
                move |_| state.change_favorite(sticker.clone())
            ));
            let item = gtk::Overlay::new();
            item.set_child(Some(&button));
            item.add_overlay(&favorite);
            self.flow.insert(&item, -1);
        }
        if focus.is_some() && !restored {
            if self.search.text().trim().is_empty() {
                self.source.grab_focus();
            } else {
                self.search.grab_focus();
            }
        }
    }

    fn load_image(self: &Rc<Self>, id: i64, image: &gtk::Stack, picture: &gtk::Picture) {
        let Some(client) = self.context.client.clone() else {
            picture.set_paintable(Some(&demo_texture()));
            image.set_visible_child_name("image");
            return;
        };
        let task = self.context.runtime.spawn(async move {
            client
                .chat_image(crate::model::ChatImage::Sticker(id))
                .await
        });
        self.images.borrow_mut().push(task.abort_handle());
        glib::MainContext::default().spawn_local(glib::clone!(
            #[weak]
            image,
            #[weak]
            picture,
            async move {
                if let Ok(Ok(bytes)) = task.await
                    && let Ok(texture) =
                        gtk::gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes))
                {
                    picture.set_paintable(Some(&texture));
                    image.set_visible_child_name("image");
                }
            }
        ));
    }

    fn controls_sensitive(&self, sensitive: bool) {
        self.source
            .set_sensitive(sensitive && self.search.text().trim().is_empty());
        self.search.set_sensitive(sensitive);
        self.flow.set_sensitive(sensitive);
        self.open_pack.set_sensitive(sensitive);
        self.pack_action.set_sensitive(sensitive);
        self.retry.set_sensitive(sensitive);
    }

    fn change_favorite(self: &Rc<Self>, sticker: Sticker) {
        if self.closed.get() || self.sending.get() || self.editing.replace(true) {
            return;
        }
        self.favorite_focus.set(Some(sticker.id));
        let desired = !sticker.favorite;
        if let Some(client) = self.context.client.clone() {
            self.controls_sensitive(false);
            self.status.set_text("Обновление избранного…");
            let task = self.context.runtime.spawn(async move {
                tokio::time::timeout(
                    Duration::from_secs(35),
                    client.set_sticker_favorite(sticker.id, desired),
                )
                .await
                .context("Результат неизвестен. Обновите набор перед повтором")?
            });
            // Do not cancel a write when the picker closes; its readback must finish.
            glib::MainContext::default().spawn_local(glib::clone!(
                #[weak(rename_to = state)]
                self,
                async move {
                    let result = task
                        .await
                        .map_err(anyhow::Error::from)
                        .and_then(|result| result);
                    state.editing.set(false);
                    if state.closed.get() {
                        return;
                    }
                    state.controls_sensitive(true);
                    match result {
                        Ok(()) => state.load(),
                        Err(error) => {
                            state
                                .status
                                .set_text(&format!("Не удалось изменить избранное. {error}"));
                            state.retry.set_visible(true);
                        }
                    }
                }
            ));
        } else {
            if desired {
                self.context.demo_favorites.borrow_mut().insert(sticker.id);
            } else {
                self.context.demo_favorites.borrow_mut().remove(&sticker.id);
            }
            self.editing.set(false);
            self.load();
        }
    }

    fn send(self: &Rc<Self>, sticker: Sticker) {
        if self.closed.get() || self.editing.get() || self.sending.replace(true) {
            return;
        }
        self.controls_sensitive(false);
        self.retry.set_visible(false);
        self.status.set_text("Отправка стикера…");
        if let Some(dialog) = self.dialog.upgrade() {
            dialog.set_can_close(false);
        }
        let random_id = match self.attempt.get() {
            Some((id, random)) if id == sticker.id => random,
            _ => {
                let random =
                    (i64::from(glib::random_int()) << 32) | i64::from(glib::random_int()) | 1;
                self.attempt.set(Some((sticker.id, random)));
                random
            }
        };
        let future = (self.context.send)(sticker, random_id);
        glib::MainContext::default().spawn_local(glib::clone!(
            #[strong(rename_to = state)]
            self,
            async move {
                let result = future.await;
                state.sending.set(false);
                if let Some(dialog) = state.dialog.upgrade() {
                    dialog.set_can_close(true);
                    match result {
                        Ok(()) => {
                            dialog.close();
                        }
                        Err(error) => {
                            state
                                .status
                                .set_text(&format!("Не удалось отправить стикер. {error}"));
                            state.controls_sensitive(true);
                        }
                    }
                }
            }
        ));
    }
}

pub fn demo_stickers(source: StickerSource) -> Vec<Sticker> {
    if source == StickerSource::Favorites {
        return Vec::new();
    }
    [
        (1, "🐱", StickerKind::Static),
        (2, "🚀", StickerKind::Animated),
        (3, "✨", StickerKind::Video),
    ]
    .into_iter()
    .map(|(id, emoji, kind)| Sticker {
        favorite: false,
        id,
        emoji: emoji.into(),
        kind,
    })
    .collect()
}

pub fn demo_texture() -> gtk::gdk::Texture {
    gtk::gdk::Texture::from_bytes(&glib::Bytes::from_static(include_bytes!(
        "../data/demo-sticker.png"
    )))
    .expect("valid demo sticker")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_for(mut ready: impl FnMut() -> bool) -> bool {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !ready() && std::time::Instant::now() < deadline {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(5));
        }
        ready()
    }

    #[track_caller]
    fn settle(ready: impl FnMut() -> bool) {
        assert!(wait_for(ready), "Sticker UI did not settle");
    }

    fn find_button(root: &impl IsA<gtk::Widget>, text: &str) -> Option<gtk::Button> {
        if let Some(button) = root.as_ref().downcast_ref::<gtk::Button>()
            && button.label().as_deref() == Some(text)
        {
            return Some(button.clone());
        }
        let mut child = root.as_ref().first_child();
        while let Some(widget) = child {
            if let Some(button) = find_button(&widget, text) {
                return Some(button);
            }
            child = widget.next_sibling();
        }
        None
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn emoji_search_discards_completed_old_results_and_restores_the_selected_collection() {
        gtk::test_synced(|| {
            let app = crate::application(true);
            app.set_application_id(Some("io.github.skae798.tgrust.StickerSearchTest"));
            app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let window = adw::ApplicationWindow::builder()
                .application(&app)
                .default_width(360)
                .default_height(720)
                .build();
            window.set_content(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
            window.present();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let attempts = Rc::new(RefCell::new(Vec::new()));
            let sent = attempts.clone();
            let (dialog, state) = build(
                &window,
                ContextData {
                    runtime: runtime.handle().clone(),
                    client: None,
                    demo_favorites: Rc::default(),
                    demo_packs: Rc::default(),
                    send: Box::new(move |sticker, _| {
                        sent.borrow_mut().push(sticker.id);
                        Box::pin(async { anyhow::bail!("Synthetic send interruption") })
                    }),
                },
            );
            assert_eq!(state.flow.observe_children().n_items(), 3);
            settle(|| state.search.is_mapped());
            let stale = Rc::new(Cell::new(false));
            let called = stale.clone();
            state.run(
                async { Ok(Vec::<Sticker>::new()) },
                move |state, stickers| {
                    called.set(true);
                    state.render(stickers.unwrap());
                },
            );
            // Finish the old network task while the GTK completion is still queued.
            let completed = state.request.borrow().as_ref().unwrap().clone();
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while !completed.is_finished() && std::time::Instant::now() < deadline {
                std::thread::yield_now();
            }
            assert!(completed.is_finished());
            assert!(state.search.grab_focus());
            state.search.set_text("🐱");
            state.search.set_text("🚀");
            assert_eq!(state.flow.observe_children().n_items(), 0);
            assert!(!state.source.is_sensitive());
            settle(|| {
                state.search_timer.borrow().is_none()
                    && state.flow.observe_children().n_items() == 1
            });
            assert!(!stale.get(), "The old completion replaced the new search");
            let choice = || {
                state
                    .flow
                    .child_at_index(0)
                    .unwrap()
                    .child()
                    .unwrap()
                    .first_child()
                    .unwrap()
            };
            assert_eq!(choice().widget_name(), "sticker-2");
            state.search.set_text("🚀\u{fe0f}");
            settle(|| {
                state.search_timer.borrow().is_none()
                    && state.flow.observe_children().n_items() == 1
            });
            assert_eq!(choice().widget_name(), "sticker-2");
            state.search.set_text("🧱");
            settle(|| {
                state.search_timer.borrow().is_none() && state.status.text().contains("не найдены")
            });
            assert_eq!(state.flow.observe_children().n_items(), 0);
            state.search.emit_stop_search();
            assert_eq!(state.flow.observe_children().n_items(), 3);
            assert!(state.source.is_sensitive());
            state.source.set_selected(1);
            assert_eq!(state.flow.observe_children().n_items(), 0);
            state.search.set_text("🐱");
            settle(|| {
                state.search_timer.borrow().is_none()
                    && state.flow.observe_children().n_items() == 1
            });
            let star = state
                .flow
                .child_at_index(0)
                .unwrap()
                .child()
                .unwrap()
                .last_child()
                .unwrap()
                .downcast::<gtk::Button>()
                .unwrap();
            star.emit_clicked();
            assert!(state.context.demo_favorites.borrow().contains(&1));
            assert!(attempts.borrow().is_empty());
            state.search.emit_stop_search();
            assert_eq!(state.source.selected(), 1);
            assert_eq!(state.flow.observe_children().n_items(), 1);
            state.search.set_text("🚀");
            settle(|| {
                state.search_timer.borrow().is_none()
                    && state.flow.observe_children().n_items() == 1
            });
            state.open_named_pack("SpaceDogs");
            assert!(state.search.text().is_empty());
            assert!(state.source.is_sensitive());
            assert!(state.pack_action.is_visible());
            assert_eq!(state.flow.observe_children().n_items(), 3);
            state.search.set_text("🚀");
            settle(|| {
                state.search_timer.borrow().is_none()
                    && state.flow.observe_children().n_items() == 1
            });
            let send = choice();
            settle(|| send.is_mapped());
            assert!(send.grab_focus());
            assert!(gtk::prelude::WidgetExt::activate(&send));
            settle(|| !state.sending.get() && !attempts.borrow().is_empty());
            assert_eq!(&*attempts.borrow(), &[2]);
            assert!(state.search.is_sensitive());
            assert!(!state.source.is_sensitive());
            state.search.set_text("🐱");
            dialog.close();
            settle(|| state.closed.get());
            assert!(state.search_timer.borrow().is_none());
            assert!(state.request.borrow().is_none());
            window.close();
        });
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn pack_lookup_installs_and_confirms_removal_without_sending_messages() {
        gtk::test_synced(|| {
            let app = crate::application(true);
            app.set_application_id(Some("io.github.skae798.tgrust.StickerPackTest"));
            app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let window = adw::ApplicationWindow::builder()
                .application(&app)
                .default_width(360)
                .default_height(720)
                .build();
            window.set_content(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
            window.present();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let packs = Rc::new(RefCell::new(crate::demo::StickerPacks::default()));
            let (dialog, state) = build(
                &window,
                ContextData {
                    runtime: runtime.handle().clone(),
                    client: None,
                    demo_favorites: Rc::default(),
                    demo_packs: packs.clone(),
                    send: Box::new(|_, _| {
                        Box::pin(async { panic!("Pack actions must not send messages") })
                    }),
                },
            );
            state.ask_pack();
            settle(|| {
                window
                    .visible_dialog()
                    .is_some_and(|dialog| dialog.is::<adw::AlertDialog>())
            });
            let prompt = window
                .visible_dialog()
                .unwrap()
                .downcast::<adw::AlertDialog>()
                .unwrap();
            let input = prompt
                .extra_child()
                .unwrap()
                .first_child()
                .unwrap()
                .downcast::<gtk::Entry>()
                .unwrap();
            input.set_text("https://example.org/addstickers/SpaceDogs");
            assert!(!prompt.is_response_enabled("open"));
            input.set_text("https://t.me/addstickers/SpaceDogs");
            assert!(prompt.is_response_enabled("open"));
            settle(|| {
                input.is_mapped()
                    && prompt
                        .default_widget()
                        .is_some_and(|button| button.is_mapped())
            });
            input.emit_by_name::<()>("activate", &[]);
            settle(|| {
                state
                    .collections
                    .borrow()
                    .iter()
                    .any(|item| item.source == StickerSource::Set(2))
            });
            assert_eq!(
                state.pack_action.tooltip_text().as_deref(),
                Some("Добавить набор")
            );
            state.pack_action.emit_clicked();
            assert_eq!(
                state.pack_action.tooltip_text().as_deref(),
                Some("Убрать набор")
            );
            assert!(
                packs
                    .borrow()
                    .collections()
                    .iter()
                    .any(|item| item.source == StickerSource::Set(2))
            );
            state.pack_action.emit_clicked();
            settle(|| {
                window
                    .visible_dialog()
                    .is_some_and(|dialog| dialog.is::<adw::AlertDialog>())
            });
            let prompt = window
                .visible_dialog()
                .unwrap()
                .downcast::<adw::AlertDialog>()
                .unwrap();
            let cancel = prompt
                .default_widget()
                .and_downcast::<gtk::Button>()
                .unwrap();
            assert_eq!(cancel.label().as_deref(), Some("Отмена"));
            settle(|| cancel.is_mapped());
            assert!(cancel.grab_focus());
            assert!(gtk::prelude::WidgetExt::activate(&cancel));
            settle(|| window.visible_dialog().as_ref() == Some(&dialog));
            assert!(
                packs
                    .borrow()
                    .collections()
                    .iter()
                    .any(|item| item.source == StickerSource::Set(2))
            );
            state.pack_action.emit_clicked();
            settle(|| {
                window
                    .visible_dialog()
                    .is_some_and(|dialog| dialog.is::<adw::AlertDialog>())
            });
            let prompt = window
                .visible_dialog()
                .unwrap()
                .downcast::<adw::AlertDialog>()
                .unwrap();
            let remove = find_button(&prompt, "Убрать").unwrap();
            settle(|| remove.is_mapped());
            assert!(remove.grab_focus());
            assert!(gtk::prelude::WidgetExt::activate(&remove));
            settle(|| state.pack_action.tooltip_text().as_deref() == Some("Добавить набор"));
            assert!(
                !packs
                    .borrow()
                    .collections()
                    .iter()
                    .any(|item| item.source == StickerSource::Set(2))
            );
            assert_eq!(
                state.flow.observe_children().n_items(),
                3,
                "The uninstalled pack remains available as a preview"
            );
            dialog.close();
            settle(|| state.closed.get());
            let (dialog, state) = build(
                &window,
                ContextData {
                    runtime: runtime.handle().clone(),
                    client: None,
                    demo_favorites: Rc::default(),
                    demo_packs: packs,
                    send: Box::new(|_, _| Box::pin(async { Ok(()) })),
                },
            );
            assert_eq!(state.names.n_items(), 3);
            state.open_named_pack("SpaceDogs");
            assert_eq!(
                state.collections.borrow().last().unwrap().installed,
                Some(false)
            );
            let last = state
                .flow
                .child_at_index(2)
                .unwrap()
                .child()
                .unwrap()
                .last_child()
                .unwrap()
                .downcast::<gtk::Button>()
                .unwrap();
            let scroll = last
                .ancestor(gtk::ScrolledWindow::static_type())
                .and_downcast::<gtk::ScrolledWindow>()
                .unwrap();
            settle(|| {
                last.is_mapped()
                    && scroll.height() > 0
                    && last
                        .compute_bounds(&scroll)
                        .is_some_and(|bounds| bounds.height() > 0.0)
            });
            assert!(last.grab_focus());
            assert!(
                wait_for(|| {
                    last.compute_bounds(&scroll).is_some_and(|bounds| {
                        bounds.y() >= -1.0
                            && bounds.y() + bounds.height() <= scroll.height() as f32 + 1.0
                    })
                }),
                "Focused sticker button is clipped: bounds {:?}, viewport {}, scroll {} / {} (page {})",
                last.compute_bounds(&scroll),
                scroll.height(),
                scroll.vadjustment().value(),
                scroll.vadjustment().upper(),
                scroll.vadjustment().page_size()
            );
            let mut collection = state.collections.borrow().last().unwrap().clone();
            collection.installed = Some(true);
            state.finish_pack_change(Ok(crate::model::StickerPackChange {
                collection,
                archived: Some(2),
            }));
            assert!(state.status.text().contains("архивировал 2"));
            dialog.close();
            settle(|| state.closed.get());
            window.close();
        });
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn picker_retries_keep_the_same_operation_and_other_choices_get_a_new_id() {
        gtk::test_synced(|| {
            let app = crate::application(true);
            app.set_application_id(Some("io.github.skae798.tgrust.StickerTest"));
            app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let window = adw::ApplicationWindow::builder()
                .application(&app)
                .default_width(360)
                .default_height(720)
                .build();
            window.set_content(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
            window.present();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let attempts = Rc::new(RefCell::new(Vec::new()));
            let sent = attempts.clone();
            let (dialog, state) = build(
                &window,
                ContextData {
                    runtime: runtime.handle().clone(),
                    client: None,
                    demo_favorites: Rc::default(),
                    demo_packs: Rc::default(),
                    send: Box::new(move |sticker, random| {
                        sent.borrow_mut().push((sticker.id, random));
                        Box::pin(async {
                            anyhow::bail!("Вымышленная потеря ответа")
                        })
                    }),
                },
            );
            assert_eq!(state.flow.observe_children().n_items(), 3);
            assert!(state.flow.measure(gtk::Orientation::Horizontal, -1).0 <= 320);
            let choices = demo_stickers(StickerSource::Recent);
            let first = state
                .flow
                .child_at_index(0)
                .unwrap()
                .child()
                .unwrap()
                .first_child()
                .unwrap()
                .downcast::<gtk::Button>()
                .unwrap();
            settle(|| first.is_mapped());
            assert!(first.grab_focus());
            assert!(gtk::prelude::WidgetExt::activate(&first));
            settle(|| !attempts.borrow().is_empty() && !state.sending.get());
            assert!(state.status.text().contains("Вымышленная потеря ответа"));
            assert!(dialog.can_close());
            assert!(state.flow.is_sensitive());
            assert!(state.open_pack.is_sensitive());
            assert!(state.pack_action.is_sensitive());
            state.send(choices[0].clone());
            settle(|| !state.sending.get());
            assert_eq!(attempts.borrow()[0], attempts.borrow()[1]);
            state.send(choices[1].clone());
            settle(|| !state.sending.get());
            assert_ne!(attempts.borrow()[1].1, attempts.borrow()[2].1);
            state.source.set_selected(1);
            assert_eq!(state.flow.observe_children().n_items(), 0);
            assert!(state.status.text().contains("пока нет"));
            state.source.set_selected(2);
            assert_eq!(state.flow.observe_children().n_items(), 3);
            let favorite_button = || {
                state
                    .flow
                    .child_at_index(0)
                    .unwrap()
                    .child()
                    .unwrap()
                    .last_child()
                    .unwrap()
                    .downcast::<gtk::Button>()
                    .unwrap()
            };
            let favorite = favorite_button();
            settle(|| favorite.is_mapped());
            assert!(favorite.grab_focus());
            assert!(gtk::prelude::WidgetExt::activate(&favorite));
            settle(|| state.context.demo_favorites.borrow().contains(&1));
            assert_eq!(
                attempts.borrow().len(),
                3,
                "Favoriting must not send a sticker"
            );
            state.source.set_selected(1);
            assert_eq!(state.flow.observe_children().n_items(), 1);
            favorite_button().emit_clicked();
            assert!(!state.context.demo_favorites.borrow().contains(&1));
            assert_eq!(state.flow.observe_children().n_items(), 0);
            assert!(
                gtk::prelude::RootExt::focus(&window)
                    .is_some_and(|focus| focus == state.source || focus.is_ancestor(&state.source))
            );
            state.source.set_selected(0);
            favorite_button().emit_clicked();
            let saved_favorites = state.context.demo_favorites.clone();
            dialog.close();
            settle(|| state.closed.get());
            let (reopened, state) = build(
                &window,
                ContextData {
                    runtime: runtime.handle().clone(),
                    client: None,
                    demo_favorites: saved_favorites,
                    demo_packs: Rc::default(),
                    send: Box::new(|_, _| Box::pin(async { Ok(()) })),
                },
            );
            state.source.set_selected(1);
            assert_eq!(state.flow.observe_children().n_items(), 1);
            reopened.close();
            settle(|| state.closed.get());
            window.close();
        });
    }
}
