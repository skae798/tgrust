use super::*;
use crate::model::{Avatar, ChatKind};

fn removal(kind: ChatKind) -> (&'static str, &'static str) {
    match kind {
        ChatKind::Group => (
            "Покинуть группу",
            "Вы выйдете из группы и всех её тем. Для возвращения может понадобиться приглашение.",
        ),
        ChatKind::Broadcast => (
            "Покинуть канал",
            "Вы отпишетесь от канала. Для возвращения может понадобиться приглашение.",
        ),
        _ => (
            "Удалить чат",
            "Вся доступная переписка будет удалена только у вас на всех устройствах. Отменить это действие нельзя.",
        ),
    }
}

impl Ui {
    pub(super) fn append_chat_actions(
        self: &Rc<Self>,
        items: &gtk::Box,
        menu: &gtk::Popover,
        fixed: Option<i64>,
    ) {
        let save = crate::action_menu::button("Сохранить чат…", "document-save-symbolic");
        let delete = crate::action_menu::button("Удалить чат", "user-trash-symbolic");
        delete.add_css_class("error");
        let target = Rc::new(Cell::new(fixed));
        for (item, remove) in [(&save, false), (&delete, true)] {
            item.connect_clicked(glib::clone!(
                #[weak(rename_to=ui)]
                self,
                #[weak]
                menu,
                #[strong]
                target,
                move |_| {
                    let id = target.get();
                    menu.popdown();
                    if let Some(id) = id {
                        if remove {
                            ui.confirm_remove_chat(id)
                        } else {
                            ui.open_chat_export(id)
                        }
                    }
                }
            ));
            items.append(item);
        }
        // A row popover is reused across chats. Keep its callbacks on the transient buttons.
        delete.connect_map(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            move |item| {
                target.set(fixed.or(ui.selection.get()));
                let chat = target.get().and_then(|id| ui.chat_view(id));
                item.set_sensitive(chat.is_some() && ui.deleting_chat.get().is_none());
                if let Some(chat) = chat {
                    crate::action_menu::set_button(
                        item,
                        removal(chat.kind).0,
                        "user-trash-symbolic",
                    );
                }
            }
        ));
    }

    fn confirm_remove_chat(self: &Rc<Self>, id: i64) {
        let (Some(window), Some(chat)) = (self.window.upgrade(), self.chat_view(id)) else {
            return;
        };
        if self.chat_dialog_open() || self.deleting_chat.get().is_some() {
            return;
        }
        let (action, body) = removal(chat.kind);
        let dialog =
            adw::AlertDialog::new(Some(&format!("{action} «{}»?", chat.title)), Some(body));
        dialog.set_heading_use_markup(false);
        dialog.add_responses(&[("remove", action), ("cancel", "Отмена")]);
        dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        dialog.connect_response(
            Some("remove"),
            glib::clone!(
                #[weak(rename_to=ui)]
                self,
                move |_, _| {
                    if ui.deleting_chat.get().is_some() {
                        return;
                    }
                    if !ui.chat_view(id).is_some_and(|current| {
                        current.kind == chat.kind && current.last_message_id == chat.last_message_id
                    }) {
                        ui.toast("Чат изменился. Откройте меню ещё раз.");
                        return;
                    }
                    if ui.is_demo.get() {
                        ui.forget_chat(id);
                        return;
                    }
                    let Some(client) = ui.client.borrow().clone() else {
                        return;
                    };
                    let owner = Arc::downgrade(&client);
                    ui.deleting_chat.set(Some(id));
                    ui.job(
                        async move { client.remove_dialog(id, chat.last_message_id).await },
                        move |ui, result| {
                            ui.deleting_chat.set(None);
                            if !ui
                                .client
                                .borrow()
                                .as_ref()
                                .is_some_and(|active| owner.ptr_eq(&Arc::downgrade(active)))
                            {
                                return;
                            }
                            match result {
                                Ok(()) => ui.forget_chat(id),
                                Err(e) => ui.toast(&format!("Не удалось выполнить действие. {e}")),
                            }
                            ui.refresh_chats();
                        },
                    );
                }
            ),
        );
        dialog.present(Some(&window));
    }

    fn forget_chat(self: &Rc<Self>, id: i64) {
        self.chat_settings_revision
            .set(self.chat_settings_revision.get().wrapping_add(1));
        self.withdraw_chat_notification(id);
        self.history_cache.borrow_mut().remove(id);
        self.replies
            .borrow_mut()
            .retain(|target, _| target.chat != id);
        self.uploads
            .borrow_mut()
            .retain(|target, _| target.chat != id);
        self.upload_preparations
            .borrow_mut()
            .retain(|target, _| target.chat != id);
        self.upload_errors
            .borrow_mut()
            .retain(|target, _| target.chat != id);
        self.saved_documents
            .borrow_mut()
            .retain(|(chat, _), _| *chat != id);
        self.images
            .borrow_mut()
            .retain(|key, _| !matches!(key,ChatImage::Attachment{chat,..} if *chat==id));
        self.send_attempts.borrow_mut().forget_chat(id);
        self.text_rows.borrow_mut().remove(id);
        self.drafts
            .borrow_mut()
            .retain(|target, _| target.chat != id);
        self.demo_messages.borrow_mut().remove(&id);
        self.chats.borrow_mut().retain(|chat| chat.id != id);
        if self
            .external_chat
            .borrow()
            .as_ref()
            .is_some_and(|chat| chat.id == id)
        {
            self.external_chat.take();
        }
        if self.selection.get() == Some(id) {
            self.cancel_visible_read();
            self.stop_voice();
            self.cancel_poll_deadline();
            self.bot_requests.borrow_mut().clear();
            self.revealed_spoilers.borrow_mut().clear();
            self.revealed_media_spoilers.borrow_mut().clear();
            self.generation.set(self.generation.get().wrapping_add(1));
            self.history_request.take();
            self.history_refresh.set(false);
            self.loaded.set(false);
            self.selection.set(None);
            self.selected_topic.take();
            self.messages.borrow_mut().clear();
            self.input.buffer().set_text("");
            self.content.set_visible_child_name("empty");
            self.split.set_show_content(false);
            self.title.set_title("tgrust");
            self.title.set_subtitle("");
            self.search_in_chat.set_visible(false);
            self.profile_button.set_sensitive(false);
            self.update_archive_button();
            self.update_mute_button();
            self.emoji.reset();
            self.activity.reset();
            self.topics_button.set_visible(false);
            self.refresh_pins();
            self.message_menu.popdown();
            self.render_history(false);
        }
        self.render_chats();
    }

    pub(super) fn view_avatar(self: &Rc<Self>, photo: Avatar) {
        let Some(parent) = self.window.upgrade() else {
            return;
        };
        let viewer = crate::media_viewer::viewer_window(&parent, "Фото профиля");
        viewer.set_transient_for(Some(&parent));
        viewer.set_destroy_with_parent(true);
        viewer.set_resizable(true);
        let (w, h) = crate::media_viewer::monitor_size(&parent);
        let side = ((w as f64 * h as f64 * 0.30).sqrt() as i32)
            .min(w - 24)
            .min(h - 72)
            .max(200);
        viewer.set_default_size(side, side);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        let status = gtk::Label::new(Some("Загрузка фото…"));
        toolbar.set_content(Some(&status));
        viewer.set_content(Some(&toolbar));
        viewer.present();
        let show = move |texture: &gtk::gdk::Texture| {
            let picture = gtk::Picture::for_paintable(texture);
            picture.set_can_shrink(true);
            toolbar.set_content(Some(&picture));
        };
        if self.is_demo.get() {
            show(self.demo_image.get_or_init(demo_texture).upcast_ref());
        } else if let Some(client) = self.client.borrow().clone() {
            self.job(
                async move {
                    let bytes = client.avatar_bytes(photo, true).await?;
                    tokio::task::spawn_blocking(move || chat_tools::decode_log_image(&bytes))
                        .await?
                },
                move |_, result| {
                    if let Ok(image) = result {
                        show(chat_tools::log_texture(image).upcast_ref());
                    } else {
                        status.set_text("Фото профиля недоступно")
                    }
                },
            );
        } else {
            status.set_text("Нет подключения")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        bot_tests::{named, scene_at_width, settle},
        menu_tests::{find_button, widgets},
    };
    use super::*;
    #[test]
    #[ignore = "requires an isolated display"]
    fn chat_actions_preserve_other_drafts_and_cancel_deletion() {
        gtk::test_synced(|| {
            let (window, ui, root) = scene_at_width("io.github.skae798.tgrust.ChatAccess", 360);
            let menu = named(&root, "compact-chat-actions")
                .unwrap()
                .downcast::<gtk::MenuButton>()
                .unwrap();
            menu.popup();
            let popover = menu.popover().unwrap();
            settle(|| popover.is_mapped());
            find_button(&popover, "Сохранить чат…")
                .unwrap()
                .emit_clicked();
            settle(|| ui.export_dialog.upgrade().is_some());
            ui.export_dialog.upgrade().unwrap().force_close();
            settle(|| !ui.chat_dialog_open());
            assert_eq!(ui.composer_text(), "Несвязанный черновик");
            ui.confirm_remove_chat(7);
            settle(|| window.visible_dialog().is_some());
            let dialog = window
                .visible_dialog()
                .unwrap()
                .downcast::<adw::AlertDialog>()
                .unwrap();
            assert_eq!(dialog.default_response().as_deref(), Some("cancel"));
            dialog.force_close();
            settle(|| window.visible_dialog().is_none());
            assert!(ui.chat_view(7).is_some());
            ui.show_chat(1, None);
            ui.input.buffer().set_text("Оставить в группе");
            ui.show_chat(7, None);
            assert_eq!(ui.composer_text(), "Несвязанный черновик");
            assert!(!ui.history_refresh.get());
            ui.show_chat(1, None);
            ui.forget_chat(7);
            assert!(ui.chat_view(7).is_none());
            assert!(
                ui.history_cache
                    .borrow_mut()
                    .restore(7, Instant::now())
                    .is_none()
            );
            assert_eq!(ui.composer_text(), "Оставить в группе");
            let mut message = ui.messages.borrow()[&84].clone();
            message.ephemeral = true;
            message.inline_preview = Some(Arc::from(
                &include_bytes!("../../data/demo-sticker.webp")[..],
            ));
            let card = ui.attachment_widget(1, &message, false).unwrap();
            settle(|| {
                widgets(&card)
                    .iter()
                    .any(|w| w.tooltip_text().as_deref() == Some("Миниатюра одноразового вложения"))
            });
            ui.view_avatar(Avatar {
                peer: 1,
                photo: 1,
                dc: 1,
            });
            let app = window.application().unwrap();
            settle(|| {
                app.windows()
                    .iter()
                    .any(|w| w.title().as_deref() == Some("Фото профиля") && w.is_mapped())
            });
            for w in app.windows() {
                if w.title().as_deref() == Some("Фото профиля") {
                    w.close();
                }
            }
            ui.forget_chat(1);
            assert!(ui.conversation().is_none());
            assert!(ui.messages.borrow().is_empty());
            window.close();
        });
    }
}
