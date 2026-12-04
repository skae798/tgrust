use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use tokio::runtime::Handle;

use crate::model::PollAttachment;

#[derive(Clone)]
pub(super) struct Controls(Rc<State>);

struct State {
    runtime: Handle,
    window: glib::WeakRef<adw::ApplicationWindow>,
    row: adw::ActionRow,
    title: String,
    picture: gtk::Picture,
    choose: gtk::Button,
    document: Option<gtk::Button>,
    allow_documents: bool,
    remove: gtk::Button,
    spoiler: adw::SwitchRow,
    selected: RefCell<Option<PollAttachment>>,
    chooser: RefCell<Option<gtk::gio::Cancellable>>,
    task: RefCell<Option<tokio::task::AbortHandle>>,
    generation: Cell<u64>,
    busy: Cell<bool>,
    closed: Cell<bool>,
}

impl Controls {
    pub(super) fn append(
        window: &adw::ApplicationWindow,
        dialog: &adw::Dialog,
        content: &gtk::Box,
        runtime: Handle,
        title: &str,
        allow_documents: bool,
    ) -> Self {
        let group = adw::PreferencesGroup::new();
        let controls = Self::add_to_group(window, dialog, &group, runtime, title, allow_documents);
        content.append(&group);
        controls
    }

    pub(super) fn add_to_group(
        window: &adw::ApplicationWindow,
        dialog: &adw::Dialog,
        group: &adw::PreferencesGroup,
        runtime: Handle,
        title: &str,
        allow_documents: bool,
    ) -> Self {
        let row = adw::ActionRow::builder()
            .title(title)
            .subtitle("Без вложения")
            .use_markup(false)
            .title_lines(2)
            .subtitle_lines(2)
            .build();
        let choose = gtk::Button::with_label(if allow_documents {
            "Фото/видео"
        } else {
            "Выбрать"
        });
        choose.set_valign(gtk::Align::Center);
        choose.update_property(&[
            gtk::accessible::Property::Label("Выбрать фото или видео"),
            gtk::accessible::Property::Description(title),
        ]);
        let remove = gtk::Button::from_icon_name("user-trash-symbolic");
        remove.set_valign(gtk::Align::Center);
        remove.set_visible(false);
        remove.set_tooltip_text(Some("Убрать вложение"));
        remove.update_property(&[gtk::accessible::Property::Label("Убрать вложение")]);
        remove.update_property(&[gtk::accessible::Property::Description(title)]);
        row.add_suffix(&choose);
        let document = allow_documents.then(|| {
            let file = gtk::Button::from_icon_name("text-x-generic-symbolic");
            file.set_valign(gtk::Align::Center);
            file.set_tooltip_text(Some("Выбрать файл"));
            file.update_property(&[
                gtk::accessible::Property::Label("Выбрать файл"),
                gtk::accessible::Property::Description(title),
            ]);
            row.add_suffix(&file);
            file
        });
        row.add_suffix(&remove);
        row.set_activatable_widget(Some(&choose));
        group.add(&row);
        let picture = gtk::Picture::builder()
            .can_shrink(true)
            .content_fit(gtk::ContentFit::Contain)
            .height_request(140)
            .visible(false)
            .build();
        picture.update_property(&[gtk::accessible::Property::Label(title)]);
        group.add(&picture);
        let spoiler = adw::SwitchRow::builder()
            .title("Скрыть вложение спойлером")
            .visible(false)
            .build();
        spoiler.update_property(&[gtk::accessible::Property::Description(title)]);
        group.add(&spoiler);
        let state = Rc::new(State {
            runtime,
            window: window.downgrade(),
            row,
            title: title.to_owned(),
            picture,
            choose,
            document,
            allow_documents,
            remove,
            spoiler,
            selected: RefCell::default(),
            chooser: RefCell::default(),
            task: RefCell::default(),
            generation: Cell::new(0),
            busy: Cell::new(false),
            closed: Cell::new(false),
        });
        state.choose.connect_clicked(glib::clone!(
            #[weak]
            state,
            move |_| state.choose(false)
        ));
        if let Some(file) = &state.document {
            file.connect_clicked(glib::clone!(
                #[weak]
                state,
                move |_| state.choose(true)
            ));
        }
        state.remove.connect_clicked(glib::clone!(
            #[weak]
            state,
            move |_| state.clear()
        ));
        dialog.connect_closed({
            let state = state.clone();
            move |_| {
                state.closed.set(true);
                state.clear();
            }
        });
        Self(state)
    }

    pub(super) fn selection(&self) -> anyhow::Result<Option<PollAttachment>> {
        anyhow::ensure!(!self.0.closed.get(), "Редактор закрыт");
        anyhow::ensure!(
            !self.0.busy.get() && self.0.chooser.borrow().is_none(),
            "Дождитесь подготовки вложения"
        );
        Ok(self
            .0
            .selected
            .borrow()
            .clone()
            .map(|media| media.with_spoiler(self.0.spoiler.is_active())))
    }

    #[cfg(test)]
    pub(super) fn load(&self, path: PathBuf) {
        self.0.load_mode(path, false);
    }

    #[cfg(test)]
    pub(super) fn load_document(&self, path: PathBuf) {
        self.0.load_mode(path, true);
    }

    #[cfg(test)]
    pub(super) fn document_button(&self) -> Option<gtk::Button> {
        self.0.document.clone()
    }

    #[cfg(test)]
    pub(super) fn picture(&self) -> gtk::Picture {
        self.0.picture.clone()
    }
}

impl State {
    fn cancel(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        if let Some(request) = self.chooser.take() {
            request.cancel();
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
        self.busy.set(false);
    }

    fn clear(&self) {
        self.cancel();
        self.selected.take();
        self.picture.set_paintable(None::<&gtk::gdk::Texture>);
        self.picture.set_visible(false);
        self.spoiler.set_active(false);
        self.spoiler.set_visible(false);
        self.row.set_subtitle("Без вложения");
        self.choose.set_label(if self.allow_documents {
            "Фото/видео"
        } else {
            "Выбрать"
        });
        self.set_choosers_sensitive(true);
        self.remove.set_visible(false);
    }

    fn set_choosers_sensitive(&self, sensitive: bool) {
        self.choose.set_sensitive(sensitive);
        if let Some(document) = &self.document {
            document.set_sensitive(sensitive);
        }
    }

    fn choose(self: &Rc<Self>, document: bool) {
        if self.closed.get() || self.busy.get() || self.chooser.borrow().is_some() {
            return;
        }
        if document && !self.allow_documents {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        self.cancel();
        let generation = self.generation.get();
        let picker = gtk::FileDialog::builder().title(&self.title).build();
        let filter = gtk::FileFilter::new();
        if document {
            filter.set_name(Some("Все файлы"));
            filter.add_pattern("*");
        } else {
            filter.set_name(Some("Фото JPEG, PNG, WebP и видео"));
            for mime in ["image/jpeg", "image/png", "image/webp", "video/*"] {
                filter.add_mime_type(mime);
            }
        }
        let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        picker.set_filters(Some(&filters));
        let cancel = gtk::gio::Cancellable::new();
        self.chooser.replace(Some(cancel.clone()));
        self.set_choosers_sensitive(false);
        picker.open(
            Some(&window),
            Some(&cancel),
            glib::clone!(
                #[weak(rename_to = state)]
                self,
                move |result| {
                    if state.closed.get() || state.generation.get() != generation {
                        return;
                    }
                    state.chooser.take();
                    state.set_choosers_sensitive(true);
                    if let Ok(file) = result {
                        if let Some(path) = file.path() {
                            state.load_mode(path, document);
                        } else {
                            state.failed("Выберите локальный файл");
                        }
                    }
                }
            ),
        );
    }

    fn load_mode(self: &Rc<Self>, path: PathBuf, document: bool) {
        if self.closed.get() {
            return;
        }
        if document && !self.allow_documents {
            self.failed("Файлы доступны к опросу и пояснению");
            return;
        }
        self.cancel();
        let generation = self.generation.get();
        self.busy.set(true);
        self.row.set_subtitle("Подготовка вложения…");
        self.set_choosers_sensitive(false);
        self.remove.set_visible(true);
        let task = self.runtime.spawn(async move {
            if document {
                crate::poll_media::load_document(path).await
            } else {
                crate::poll_media::load(path).await
            }
        });
        self.task.replace(Some(task.abort_handle()));
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = task
                .await
                .map_err(anyhow::Error::from)
                .and_then(|result| result);
            let Some(state) = weak.upgrade() else {
                return;
            };
            if state.closed.get() || state.generation.get() != generation {
                return;
            }
            state.task.take();
            state.busy.set(false);
            state.set_choosers_sensitive(true);
            match result {
                Ok(media) => {
                    let texture = media
                        .preview()
                        .map(|bytes| gtk::gdk::Texture::from_bytes(&glib::Bytes::from(bytes)))
                        .transpose();
                    match texture {
                        Ok(texture) => {
                            state.picture.set_paintable(texture.as_ref());
                            state.picture.set_visible(texture.is_some());
                            state.spoiler.set_visible(media.as_document().is_none());
                            if media.as_document().is_some() {
                                state.spoiler.set_active(false);
                            }
                            let subtitle = if let Some(video) = media.as_video() {
                                let (width, height) = video.dimensions();
                                format!(
                                    "{} · {width}×{height}{}",
                                    media.name(),
                                    if texture.is_none() {
                                        " · без предпросмотра"
                                    } else {
                                        ""
                                    }
                                )
                            } else if let Some(document) = media.as_document() {
                                format!(
                                    "{} · {}",
                                    media.name(),
                                    glib::format_size(document.upload().size() as u64)
                                )
                            } else {
                                media.name().into()
                            };
                            state.row.set_subtitle(&subtitle);
                            state.choose.set_label(if state.allow_documents {
                                "Фото/видео"
                            } else {
                                "Заменить"
                            });
                            state.selected.replace(Some(media));
                        }
                        Err(error) => state.failed(&error.to_string()),
                    }
                }
                Err(error) => state.failed(&error.to_string()),
            }
            state.remove.set_visible(state.selected.borrow().is_some());
        });
    }

    fn failed(&self, error: &str) {
        self.row
            .set_subtitle(&self.selected.borrow().as_ref().map_or_else(
                || format!("Не удалось подготовить вложение: {error}"),
                |media| format!("Осталось прежнее вложение «{}». {error}", media.name()),
            ));
    }
}
