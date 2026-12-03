use super::*;
use crate::model::{
    MUTE_PERIODS, MessageSenderSource, SenderModerationContext, SenderModerationKind,
};

fn duration_seconds(selected: u32) -> Result<i32> {
    MUTE_PERIODS
        .get(selected as usize)
        .map(|(_, seconds)| *seconds)
        .context("Выберите срок мута")
}

fn controls(
    dialog: &adw::AlertDialog,
    status: &gtk::Label,
    context: SenderModerationContext,
    selected: u32,
) {
    let valid = match context {
        SenderModerationContext::Mute(original) => duration_seconds(selected).and_then(|seconds| {
            original
                .mute_for(seconds, crate::model::restriction_now())
                .map(|_| ())
        }),
        SenderModerationContext::Ban => Ok(()),
    };
    dialog.set_response_enabled("apply", valid.is_ok());
    status.set_text(&valid.map_or_else(
        |error| error.to_string(),
        |()| "Права проверены. Действие требует подтверждения.".into(),
    ));
}

impl Ui {
    fn sender_action_current(&self, source: MessageSenderSource) -> bool {
        self.selection.get() == Some(source.target.chat)
            && self
                .messages
                .borrow()
                .get(&source.message)
                .is_some_and(|message| {
                    message.sender_peer == Some(source.sender) && message.can_moderate_sender
                })
    }

    fn demo_sender_context(
        &self,
        source: MessageSenderSource,
        kind: SenderModerationKind,
    ) -> Result<SenderModerationContext> {
        anyhow::ensure!(
            self.sender_action_current(source),
            "Источник или права участника изменились"
        );
        let allowed = self
            .demo_group_permissions
            .borrow()
            .get(&source.target.chat)
            .map_or_else(GroupPermissions::all, |settings| settings.allowed);
        let original = demo::member_restriction(
            &self.demo_member_changes.borrow(),
            source.target.chat,
            source.sender,
            allowed,
        )?;
        Ok(match kind {
            SenderModerationKind::Mute => SenderModerationContext::Mute(original),
            SenderModerationKind::Ban => SenderModerationContext::Ban,
        })
    }

    pub(super) fn open_sender_moderation(
        self: &Rc<Self>,
        source: MessageSenderSource,
        kind: SenderModerationKind,
    ) {
        if !self.sender_action_current(source) || self.chat_dialog_open() {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let name = self.messages.borrow()[&source.message].sender.clone();
        let group = self
            .chat_view(source.target.chat)
            .map_or_else(|| "Группа".into(), |chat| chat.title);
        let mute = kind == SenderModerationKind::Mute;
        let dialog = adw::AlertDialog::builder()
            .heading(if mute { "Запретить отправку сообщений?" } else { "Заблокировать и удалить из группы?" })
            .heading_use_markup(false).body_use_markup(false)
            .body(format!("{name}\n{group}\n\n{}", if mute {
                "Участник сможет читать группу, но не отправлять текст и вложения. Telegram использует один срок для всех его ограничений; более длительные ограничения сокращены не будут."
            } else { "Участник будет удалён из группы и не сможет вернуться до снятия блокировки. Его сообщения останутся в истории." }))
            .default_response("cancel").close_response("cancel").build();
        dialog.set_widget_name("sender-moderation-confirmation");
        dialog.add_responses(&[
            ("cancel", "Отмена"),
            (
                "apply",
                if mute {
                    "Применить мут"
                } else {
                    "Заблокировать и удалить"
                },
            ),
        ]);
        dialog.set_response_appearance("apply", adw::ResponseAppearance::Destructive);
        dialog.set_response_enabled("apply", false);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let names = MUTE_PERIODS
            .iter()
            .map(|(name, _)| *name)
            .collect::<Vec<_>>();
        let term = adw::ComboRow::builder()
            .title("Срок мута")
            .model(&gtk::StringList::new(&names))
            .build();
        term.set_widget_name("sender-mute-duration");
        let duration = adw::PreferencesGroup::new();
        duration.add(&term);
        duration.set_visible(mute);
        body.append(&duration);
        let status = gtk::Label::builder()
            .label("Проверка прав и роли участника…")
            .wrap(true)
            .build();
        body.append(&status);
        dialog.set_extra_child(Some(&body));
        self.sender_moderation_dialog.set(Some(dialog.upcast_ref()));
        let context = Rc::new(Cell::new(None::<SenderModerationContext>));
        term.connect_selected_notify(glib::clone!(
            #[weak]
            dialog,
            #[weak]
            status,
            #[strong]
            context,
            move |term| {
                if let Some(context) = context.get() {
                    controls(&dialog, &status, context, term.selected());
                }
            }
        ));
        dialog.connect_response(
            None,
            glib::clone!(
                #[weak(rename_to = ui)]
                self,
                #[strong]
                context,
                #[strong]
                term,
                move |_, response| {
                    if response != "apply" || !ui.sender_action_current(source) {
                        return;
                    }
                    let Some(context) = context.get() else {
                        return;
                    };
                    let seconds = match duration_seconds(term.selected()) {
                        Ok(seconds) => seconds,
                        Err(error) => {
                            ui.toast(&error.to_string());
                            return;
                        }
                    };
                    let client = ui.client.borrow().clone();
                    let demo = ui.is_demo.get();
                    let local = if demo {
                        Some(
                            ui.demo_sender_context(source, kind)
                                .and_then(|_| match context {
                                    SenderModerationContext::Mute(original) => {
                                        let edit = original
                                            .mute_for(seconds, crate::model::restriction_now())?;
                                        let allowed = ui
                                            .demo_group_permissions
                                            .borrow()
                                            .get(&source.target.chat)
                                            .map_or_else(GroupPermissions::all, |settings| {
                                                settings.allowed
                                            });
                                        demo::edit_member_restriction(
                                            &mut ui.demo_member_changes.borrow_mut(),
                                            source.target.chat,
                                            source.sender,
                                            allowed,
                                            original,
                                            edit,
                                        )
                                    }
                                    SenderModerationContext::Ban => demo::change_member(
                                        &mut ui.demo_member_changes.borrow_mut(),
                                        source.target.chat,
                                        source.sender,
                                        crate::model::MemberChange::Ban,
                                    ),
                                }),
                        )
                    } else {
                        None
                    };
                    ui.job(
                        async move {
                            if let Some(result) = local {
                                return result;
                            }
                            client
                                .context("Нет подключения к Telegram")?
                                .apply_sender_moderation(source, context, seconds)
                                .await
                        },
                        move |ui, result| match result {
                            Ok(()) => {
                                ui.toast(if mute {
                                    "Мут применён"
                                } else {
                                    "Участник заблокирован и удалён из группы"
                                });
                                if !demo {
                                    ui.refresh_chats();
                                }
                            }
                            Err(error) => {
                                ui.toast(&format!("Не удалось изменить ограничения. {error}"))
                            }
                        },
                    );
                }
            ),
        );
        let local = self
            .is_demo
            .get()
            .then(|| self.demo_sender_context(source, kind));
        let client = self.client.borrow().clone();
        let weak = dialog.downgrade();
        self.job(
            async move {
                if let Some(result) = local {
                    return result;
                }
                client
                    .context("Нет подключения к Telegram")?
                    .prepare_sender_moderation(source, kind)
                    .await
            },
            move |ui, result| {
                let Some(dialog) = weak.upgrade().filter(|dialog| dialog.root().is_some()) else {
                    return;
                };
                if !ui.sender_action_current(source) {
                    dialog.force_close();
                    return;
                }
                match result {
                    Ok(value) => {
                        context.set(Some(value));
                        status.set_text("Права проверены. Действие требует подтверждения.");
                        dialog.set_response_enabled("apply", true);
                    }
                    Err(error) => status.set_text(&format!("Действие недоступно. {error}")),
                }
            },
        );
        dialog.present(Some(&window));
    }
}

#[cfg(test)]
mod tests;
