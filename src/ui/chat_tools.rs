use super::*;
use crate::model::{ChatKind, Contact, PinPage};

pub(super) struct Pins {
    pub root: gtk::Box,
    pub jump: gtk::Button,
    label: gtk::Label,
    menu: gtk::MenuButton,
    list: gtk::Box,
    rows: RefCell<Vec<(i32, String)>>,
    target: Cell<Option<Conversation>>,
    token: Cell<u64>,
}
fn label() -> gtk::Label {
    gtk::Label::builder()
        .xalign(0.)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .single_line_mode(true)
        .hexpand(true)
        .build()
}
impl Pins {
    pub(super) fn contains_any(&self, ids: &[i32]) -> bool {
        self.rows.borrow().iter().any(|(id, _)| ids.contains(id))
    }
    pub fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        root.add_css_class("pin-strip");
        root.set_visible(false);
        let jump = icon_button("view-pin-symbolic", "Перейти к закреплённому сообщению");
        jump.add_css_class("flat");
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        line.append(&gtk::Image::from_icon_name("view-pin-symbolic"));
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let title = label();
        title.set_text("Закреплённое сообщение");
        title.add_css_class("caption-heading");
        title.add_css_class("accent");
        body.append(&title);
        let preview = label();
        body.append(&preview);
        line.append(&body);
        jump.set_child(Some(&line));
        jump.set_hexpand(true);
        root.append(&jump);
        let menu = gtk::MenuButton::builder()
            .icon_name("view-list-symbolic")
            .tooltip_text("Все закреплённые сообщения")
            .valign(gtk::Align::Center)
            .build();
        let list = gtk::Box::new(gtk::Orientation::Vertical, 3);
        list.set_width_request(256);
        let scroll = gtk::ScrolledWindow::builder()
            .width_request(256)
            .max_content_height(310)
            .propagate_natural_height(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&list)
            .build();
        let popup = gtk::Popover::builder().child(&scroll).build();
        menu.set_popover(Some(&popup));
        root.append(&menu);
        Self {
            root,
            jump,
            label: preview,
            menu,
            list,
            rows: Default::default(),
            target: Cell::new(None),
            token: Cell::new(0),
        }
    }
}
impl Ui {
    pub(super) fn connect_pins(self: &Rc<Self>) {
        self.pins.jump.connect_clicked(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            move |_| {
                let first = ui.pins.rows.borrow().first().map(|(id, _)| *id);
                if let Some(id) = first
                    && ui.pins.target.get() == ui.conversation()
                {
                    ui.reopen_conversation(Some(id))
                }
            }
        ));
    }
    pub(super) fn refresh_pins(self: &Rc<Self>) {
        let pins = &self.pins;
        let target = self.conversation();
        if pins.target.replace(target) != target || target.is_none() {
            pins.menu.popdown();
            pins.rows.borrow_mut().clear();
            pins.root.set_visible(false);
        }
        if let Some(target) = target {
            self.pin_page(target, 0)
        }
    }
    fn pin_page(self: &Rc<Self>, target: Conversation, before: i32) {
        let token = self.pins.token.get().wrapping_add(1);
        self.pins.token.set(token);
        if self.is_demo.get() {
            let history = self
                .demo_messages
                .borrow()
                .get(&target.chat)
                .cloned()
                .unwrap_or_else(|| demo::history(target.chat));
            let rows = history
                .iter()
                .rev()
                .filter(|m| m.pinned && target.topic.is_none_or(|t| m.topic.unwrap_or(1) == t))
                .map(|m| (m.id, m.reply_preview().text))
                .collect();
            self.show_pins(target, before, PinPage { rows, next: None });
        } else if let Some(client) = self.client.borrow().clone() {
            self.job(
                async move { client.pins(target, before).await },
                move |ui, result| {
                    if ui.pins.token.get() != token || ui.conversation() != Some(target) {
                        return;
                    }
                    match result {
                        Ok(page) => ui.show_pins(target, before, page),
                        Err(_) if before != 0 => {
                            if let Some(more) = ui.pins.list.last_child() {
                                more.set_sensitive(true)
                            }
                            ui.toast("Не удалось загрузить закреплённые сообщения")
                        }
                        _ => {}
                    }
                },
            );
        }
    }
    fn show_pins(self: &Rc<Self>, target: Conversation, before: i32, page: PinPage) {
        let pins = &self.pins;
        if before == 0 {
            pins.rows.borrow_mut().clear();
            while let Some(row) = pins.list.first_child() {
                pins.list.remove(&row)
            }
        } else if let Some(more) = pins.list.last_child() {
            pins.list.remove(&more)
        }
        for (id, text) in page.rows {
            let preview = label();
            preview.set_single_line_mode(false);
            preview.set_wrap(true);
            preview.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            preview.set_lines(3);
            preview.set_max_width_chars(30);
            preview.set_text(&text);
            let button = gtk::Button::builder()
                .child(&preview)
                .css_classes(["flat"])
                .build();
            button.connect_clicked(glib::clone!(
                #[weak(rename_to=ui)]
                self,
                move |_| {
                    if ui.conversation() == Some(target) {
                        ui.pins.menu.popdown();
                        ui.reopen_conversation(Some(id));
                    }
                }
            ));
            pins.list.append(&button);
            pins.rows.borrow_mut().push((id, text));
        }
        if let Some(offset) = page.next {
            let more = gtk::Button::with_label("Ещё закрепления");
            more.connect_clicked(glib::clone!(
                #[weak(rename_to=ui)]
                self,
                move |button| {
                    if ui.conversation() == Some(target) {
                        button.set_sensitive(false);
                        ui.pin_page(target, offset)
                    }
                }
            ));
            pins.list.append(&more);
        }
        let rows = pins.rows.borrow();
        if let Some((_, text)) = rows.first() {
            pins.label.set_text(text)
        }
        let resizing = pins.root.is_visible() == rows.is_empty();
        if resizing && self.loaded.get() && self.history_scroll.get().is_none() {
            self.set_history_position(if self.follow_live_history() {
                HistoryScroll::Bottom
            } else {
                self.history_position()
            });
        }
        pins.root.set_visible(!rows.is_empty());
        pins.menu.set_visible(rows.len() > 1 || page.next.is_some());
    }

    pub(super) fn add_contact(self: &Rc<Self>, button: &gtk::Button, id: i64, title: &str) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let dialog = adw::AlertDialog::new(
            Some("Добавить в контакты?"),
            Some(
                "Контакт сохранится в Telegram. Настройки видимости вашего номера останутся прежними.",
            ),
        );
        let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let first = gtk::Entry::builder()
            .placeholder_text("Имя")
            .max_length(64)
            .text(title)
            .build();
        let last = gtk::Entry::builder()
            .placeholder_text("Фамилия (необязательно)")
            .max_length(64)
            .build();
        body.append(&first);
        body.append(&last);
        dialog.set_extra_child(Some(&body));
        dialog.add_responses(&[("cancel", "Отмена"), ("add", "Добавить")]);
        dialog.set_close_response("cancel");
        dialog.set_response_appearance("add", adw::ResponseAppearance::Suggested);
        first.connect_changed(glib::clone!(
            #[weak]
            dialog,
            move |field| dialog.set_response_enabled("add", !field.text().trim().is_empty())
        ));
        dialog.connect_response(
            Some("add"),
            glib::clone!(
                #[weak(rename_to=ui)]
                self,
                #[weak]
                button,
                move |_, _| ui.save_contact(&button, id, &first.text(), &last.text())
            ),
        );
        dialog.present(Some(&window));
    }
    fn save_contact(self: &Rc<Self>, button: &gtk::Button, id: i64, first: &str, last: &str) {
        let Ok((first, last)) = crate::model::contact_name(first, last) else {
            self.toast("Проверьте имя контакта");
            return;
        };
        if !button.is_sensitive() {
            return;
        }
        button.set_sensitive(false);
        let name = format!("{first} {last}").trim().to_owned();
        if self.is_demo.get() {
            self.added_contacts.borrow_mut().insert(id, name.clone());
            self.contact_added(id, name, button);
        } else if let Some(client) = self.client.borrow().clone() {
            let button = button.clone();
            self.job(
                async move { client.add_contact(id, first, last).await },
                move |ui, result| match result {
                    Ok(()) => ui.contact_added(id, name, &button),
                    Err(_) => {
                        button.set_sensitive(true);
                        ui.toast("Не удалось добавить контакт. Проверьте доступность профиля.")
                    }
                },
            );
        } else {
            button.set_sensitive(true);
            self.toast("Нет подключения к Telegram")
        }
    }
    fn contact_added(self: &Rc<Self>, id: i64, name: String, button: &gtk::Button) {
        button.set_visible(false);
        if let Some(chat) = self.chats.borrow_mut().iter_mut().find(|c| c.id == id) {
            chat.kind = ChatKind::Contact;
            chat.title = name;
        }
        self.render_chats();
        self.toast("Контакт добавлен");
        self.refresh_chats();
    }
    pub(super) fn demo_contact_list(&self) -> Vec<Contact> {
        let mut list = demo::contacts();
        for (&id, name) in self.added_contacts.borrow().iter() {
            list.retain(|c| c.id != id);
            list.push(Contact {
                id,
                name: name.clone(),
                usernames: vec![],
                phone: None,
                avatar: None,
                kind: ChatKind::Contact,
                is_self: false,
                available: true,
            });
        }
        list
    }
}

use crate::model::LogFile;

pub(super) fn demo_file(file: &LogFile) -> Option<Vec<u8>> {
    if demo::demo_log_file(file.chat, file.event).as_ref() != Some(file) {
        return None;
    }
    Some(match file.event {
        37 => include_bytes!("../../data/demo-sticker.png").to_vec(),
        36 => include_bytes!("../../data/demo-video.webm").to_vec(),
        35 => demo::FILE_CONTENT.as_bytes().to_vec(),
        _ => return None,
    })
}
// Journal photos and thumbnails use the same bounded decoder on all backends.
// Only turn the decoded pixels into a GDK object on the main thread.
pub(super) fn decode_log_image(bytes: &[u8]) -> anyhow::Result<image::RgbaImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(1600);
    limits.max_image_height = Some(1600);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader.decode()?.into_rgba8())
}

pub(super) fn log_texture(image: image::RgbaImage) -> gtk::gdk::MemoryTexture {
    let (w, h) = image.dimensions();
    gtk::gdk::MemoryTexture::new(
        w as i32,
        h as i32,
        gtk::gdk::MemoryFormat::R8g8b8a8,
        &glib::Bytes::from_owned(image.into_raw()),
        w as usize * 4,
    )
}

impl Ui {
    pub(super) fn log_thumbnail(self: &Rc<Self>, picture: &gtk::Picture, file: LogFile) {
        let weak = picture.downgrade();
        let client = self.client.borrow().clone();
        let demo = self.is_demo.get();
        self.job(
            async move {
                let bytes = if demo {
                    include_bytes!("../../data/demo-sticker.png").to_vec()
                } else {
                    client
                        .context("Нет подключения")?
                        .log_thumbnail(&file)
                        .await?
                };
                tokio::task::spawn_blocking(move || decode_log_image(&bytes)).await?
            },
            move |_, result| {
                if let Some(pic) = weak.upgrade() {
                    match result {
                        Ok(image) => pic.set_paintable(Some(&log_texture(image))),
                        Err(_) => pic.set_tooltip_text(Some("Не удалось загрузить миниатюру")),
                    }
                }
            },
        );
    }
    pub(super) fn log_file_action(
        self: &Rc<Self>,
        button: &gtk::Button,
        file: LogFile,
        preview: bool,
    ) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if !preview {
            let toolbar = button
                .ancestor(adw::ToolbarView::static_type())
                .and_downcast::<adw::ToolbarView>();
            self.save_file_source_from(
                window.upcast(),
                file.chat,
                file.message,
                file.name.clone(),
                None,
                Some((file, toolbar)),
            );
            return;
        }
        let save: crate::media_viewer::SaveAttachment = Box::new(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            #[strong]
            file,
            move |viewer| {
                ui.save_file_source_from(
                    viewer.clone().upcast(),
                    file.chat,
                    file.message,
                    file.name.clone(),
                    None,
                    Some((file.clone(), None)),
                )
            }
        ));
        let client = self.client.borrow().clone();
        let demo = self.is_demo.get();
        let generation = self.begin_media_preview();
        if let Some(media) = file.playback {
            self.pause_for_video();
            let context = crate::media_viewer::PlaybackContext {
                runtime: self.runtime.clone(),
                media,
                muted: demo,
                load: Box::new(move |progress, whole| {
                    let client = client.clone();
                    let file = file.clone();
                    Box::pin(async move {
                        if demo {
                            return demo::playback_preview(media, progress, whole).await;
                        }
                        client
                            .context("Нет подключения к Telegram")?
                            .log_playback(file, progress, whole)
                            .await
                    })
                }),
            };
            let viewer = crate::media_viewer::open(&window, context, Some(save));
            self.music_viewer_controls(&viewer);
            self.media_viewer.set(Some(&viewer));
        } else if file.preview {
            let alive = button.downgrade();
            button.set_sensitive(false);
            self.job(
                async move {
                    let bytes = if demo {
                        demo_file(&file).context("Нет изображения")?
                    } else {
                        client
                            .context("Нет подключения к Telegram")?
                            .log_photo(&file)
                            .await?
                    };
                    tokio::task::spawn_blocking(move || decode_log_image(&bytes)).await?
                },
                move |ui, result| {
                    let Some(button) = alive.upgrade() else {
                        return;
                    };
                    button.set_sensitive(true);
                    if !button.is_mapped() || generation != ui.media_generation.get() {
                        return;
                    }
                    match result {
                        Ok(image) => {
                            ui.present_photo(log_texture(image).upcast_ref(), save, None, None)
                        }
                        Err(e) => ui.toast(&format!("Не удалось открыть вложение. {e}")),
                    }
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::appearance_tests::paint;
    use super::super::bot_tests::{named, scene_at_width, settle};
    use super::super::menu_tests::{find_button, menu, snapshot};
    use super::*;
    #[test]
    #[ignore = "requires an isolated graphical display"]
    fn late_pins_keep_the_bottom_in_a_narrow_chat() {
        gtk::test_synced(|| {
            let (window, ui) = super::super::history_tests::scene_with_count_at_width(
                "io.github.skae798.tgrust.LatePins",
                0,
                240,
                360,
            );
            assert!(ui.history_at_bottom());
            ui.show_pins(
                1.into(),
                0,
                PinPage {
                    rows: vec![
                        (209, "Важное сообщение".into()),
                        (208, "Встреча в пятницу".into()),
                    ],
                    next: None,
                },
            );
            settle(|| ui.history_scroll.get().is_none());
            paint(&window);
            assert!(ui.history_at_bottom());
            assert_eq!(ui.pins.label.text(), "Важное сообщение");
            ui.pins.menu.popup();
            settle(|| ui.pins.list.is_mapped());
            paint(&window);
            assert!(ui.pins.list.width() >= 242);
            snapshot(&ui.pins.list, "pin-list");
            ui.pins.menu.popdown();
            window.close();
        });
    }
    #[test]
    fn journal_preview_decodes_the_fixture_and_rejects_truncated_input() {
        let bytes = include_bytes!("../../data/demo-sticker.png");
        assert_eq!(decode_log_image(bytes).unwrap().dimensions(), (160, 160));
        assert!(decode_log_image(&bytes[..48]).is_err());
    }
    #[test]
    fn log_fixture_rejects_mismatched_message_and_file() {
        let mut file = demo::demo_log_file(demo::MODERATION_GROUP, 35).unwrap();
        assert_eq!(demo_file(&file).unwrap(), demo::FILE_CONTENT.as_bytes());
        file.message += 1;
        assert!(demo_file(&file).is_none());
        file.message -= 1;
        file.file = crate::model::AttachmentThumbnail::Document(1001);
        assert!(demo_file(&file).is_none());
    }
    #[test]
    #[ignore = "requires an isolated graphical display"]
    fn pins_and_contact_in_narrow_chat() {
        gtk::test_synced(|| {
            let (window, ui, _) = scene_at_width("io.github.skae798.tgrust.PinContactTest", 360);
            gtk::Settings::default()
                .unwrap()
                .set_gtk_enable_animations(false);
            ui.show_chat(5, None);
            settle(|| {
                ui.pins.jump.is_mapped() && ui.loaded.get() && !ui.root.is_transition_running()
            });
            assert_eq!(ui.pins.rows.borrow().len(), 2);
            ui.input.buffer().set_text("Черновик");
            paint(&window);
            assert!(window.width() <= 360);
            snapshot(&window, "pins");
            ui.pins.menu.popup();
            settle(|| ui.pins.list.is_mapped());
            let first = ui
                .pins
                .list
                .first_child()
                .unwrap()
                .downcast::<gtk::Button>()
                .unwrap();
            first.emit_clicked();
            settle(|| ui.search_anchor.get() == Some(2));
            assert_eq!(ui.input.buffer().char_count(), 8);
            ui.set_message_pinned(5, 2, false);
            assert_eq!(ui.pins.rows.borrow().len(), 1);
            ui.show_chat(1, None);
            assert!(!ui.pins.root.is_visible());
            ui.show_chat(5, None);
            ui.open_chat_profile();
            let profile = ui.profile_dialog.upgrade().unwrap();
            settle(|| menu(&profile, "Действия профиля").is_some_and(|m| m.is_mapped()));
            let actions = menu(&profile, "Действия профиля").unwrap();
            actions.popup();
            let popup = actions.popover().unwrap();
            settle(|| popup.is_mapped());
            let add = find_button(&popup, "Добавить в контакты").unwrap();
            add.emit_clicked();
            settle(|| {
                window
                    .visible_dialog()
                    .is_some_and(|d| d.is::<adw::AlertDialog>())
            });
            let dialog = window
                .visible_dialog()
                .unwrap()
                .downcast::<adw::AlertDialog>()
                .unwrap();
            paint(&window);
            snapshot(&window, "add-contact");
            find_button(&dialog, "Добавить").unwrap().emit_clicked();
            settle(|| ui.demo_contact_list().iter().any(|c| c.id == 5));
            assert!(ui.demo_contact_list().iter().any(|c| c.id == 5));
            settle(|| window.visible_dialog() == Some(profile.clone()));
            profile.force_close();
            settle(|| window.visible_dialog().is_none());
            window.close();
        })
    }
    #[test]
    #[ignore = "requires an isolated graphical display"]
    fn journal_deleted_photo_opens_without_history_message() {
        gtk::test_synced(|| {
            let (window, ui, _) = scene_at_width("io.github.skae798.tgrust.LogMediaTest", 360);
            gtk::Settings::default()
                .unwrap()
                .set_gtk_enable_animations(false);
            gtk::prelude::ActionGroupExt::activate_action(
                &window.application().unwrap(),
                "pult",
                None,
            );
            ui.show_chat(demo::MODERATION_GROUP, None);
            ui.open_admin_log(demo::MODERATION_GROUP, &ui.profile_button);
            let log = window.visible_dialog().unwrap();
            let widget = log.clone().upcast::<gtk::Widget>();
            settle(|| named(&widget, "event-37-false-true").is_some());
            let open = named(&widget, "event-37-false-true")
                .unwrap()
                .downcast::<gtk::Button>()
                .unwrap();
            let row = open
                .ancestor(adw::ExpanderRow::static_type())
                .unwrap()
                .downcast::<adw::ExpanderRow>()
                .unwrap();
            row.set_expanded(true);
            settle(|| open.is_mapped());
            assert!(named(&widget, "event-37-false-false").is_some());
            assert!(named(&widget, "event-36-false-true").is_some());
            assert!(named(&widget, "event-35-false-false").is_some());
            assert!(!ui.messages.borrow().contains_key(&1037));
            paint(&window);
            // Focusing the action below a tall card does not necessarily reveal
            // its lazy thumbnail. Scroll to the picture itself on every backend.
            let picture = named(&widget, "log-thumbnail-37-false")
                .unwrap()
                .downcast::<gtk::Picture>()
                .unwrap();
            let scroll = picture
                .ancestor(gtk::ScrolledWindow::static_type())
                .unwrap()
                .downcast::<gtk::ScrolledWindow>()
                .unwrap();
            let adj = scroll.vadjustment();
            settle(|| picture.is_mapped() && picture.height() > 0 && adj.page_size() > 0.);
            // An adjustment change can precede its frame allocation. Never
            // add a relative position from that stale frame to the new value.
            let viewport = picture
                .ancestor(gtk::Viewport::static_type())
                .and_downcast::<gtk::Viewport>()
                .unwrap();
            let body = viewport.child().unwrap();
            let deadline = Instant::now() + Duration::from_secs(4);
            settle(|| {
                let content = picture.compute_bounds(&body).unwrap();
                let destination = f64::from(content.y()) + f64::from(body.margin_top()) - 12.;
                if (destination - adj.value()).abs() > 1. {
                    adj.set_value(destination);
                }
                let r = picture.compute_bounds(&scroll).unwrap();
                assert!(
                    Instant::now() < deadline,
                    "Journal preview timeout: {r:?}, destination {destination}, value {}, decoded {}, error {:?}",
                    adj.value(),
                    picture.paintable().is_some(),
                    picture.tooltip_text()
                );
                r.y() < scroll.height() as f32
                    && r.y() + r.height() > 0.
                    && picture.paintable().is_some()
            });
            paint(&window);
            snapshot(&window, "journal-file");
            open.emit_clicked();
            settle(|| ui.media_viewer.upgrade().is_some_and(|w| w.is_mapped()));
            ui.media_viewer.upgrade().unwrap().close();
            log.force_close();
            settle(|| window.visible_dialog().is_none());
            window.close();
        })
    }
}
