use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;

use adw::prelude::*;
use anyhow::{Context, Result};
use gtk::glib;

use super::*;
use crate::model::{Conversation, DeletedTextCopy, Message};

type CheckFuture = Pin<Box<dyn Future<Output = Result<()>> + Send>>;
type SendFuture = Pin<Box<dyn Future<Output = Result<Vec<Message>>> + Send>>;

pub struct CopyContext {
    pub prepare: Box<dyn Fn(DeletedTextCopy) -> CheckFuture>,
    pub send: Box<dyn Fn(DeletedTextCopy, i64) -> SendFuture>,
    pub delivered: Box<dyn Fn(Conversation, Vec<Message>)>,
}

struct PendingCopy {
    token: Rc<()>,
    source: DeletedTextCopy,
    id: i64,
    button: glib::WeakRef<gtk::Button>,
    task: Option<AbortHandle>,
}
impl Drop for PendingCopy {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

#[derive(Default)]
pub(super) struct Copies {
    attempts: RefCell<HashMap<i64, (DeletedTextCopy, i64)>>,
    pending: RefCell<HashMap<i64, PendingCopy>>,
    sent: RefCell<HashSet<i64>>,
}

impl Log {
    pub(super) fn cancel_copies(&self) {
        self.copies.pending.borrow_mut().clear();
    }

    pub(super) fn copy_button(
        self: &Rc<Self>,
        source: Option<DeletedTextCopy>,
    ) -> Option<gtk::Button> {
        self.context.copy.as_ref()?;
        let source = source?;
        let sent = self.copies.sent.borrow().contains(&source.event);
        let button = gtk::Button::with_label(if sent {
            "Копия отправлена"
        } else {
            "Отправить копию"
        });
        button.set_widget_name(&format!("admin-log-copy-{}", source.event));
        button.set_halign(gtk::Align::Start);
        button.set_tooltip_text(Some(
            "Создать новое сообщение с доступным удалённым текстом",
        ));
        button.set_sensitive(!sent);
        if let Some(pending) = self.copies.pending.borrow_mut().get_mut(&source.event) {
            pending.button.set(Some(&button));
            button.set_sensitive(false);
        }
        button.connect_clicked(glib::clone!(
            #[weak(rename_to = state)]
            self,
            #[strong]
            source,
            move |button| {
                state.begin_copy(button, source.clone());
            }
        ));
        Some(button)
    }

    fn begin_copy(self: &Rc<Self>, button: &gtk::Button, source: DeletedTextCopy) {
        if self.closed.get()
            || !button.is_mapped()
            || !button.is_sensitive()
            || self.copies.pending.borrow().contains_key(&source.event)
            || self.copies.sent.borrow().contains(&source.event)
        {
            return;
        }
        let Some(context) = &self.context.copy else {
            return;
        };
        let id = {
            let mut attempts = self.copies.attempts.borrow_mut();
            let attempt = attempts
                .entry(source.event)
                .or_insert_with(|| (source.clone(), new_id()));
            if attempt.0 != source {
                *attempt = (source.clone(), new_id());
            }
            attempt.1
        };
        let event = source.event;
        let token = Rc::new(());
        self.copies.pending.borrow_mut().insert(
            event,
            PendingCopy {
                token: token.clone(),
                source: source.clone(),
                id,
                button: button.downgrade(),
                task: None,
            },
        );
        button.set_sensitive(false);
        let future = (context.prepare)(source);
        self.copy_job(
            event,
            token.clone(),
            future,
            Duration::from_secs(12),
            move |state, result| match result {
                Ok(()) => state.confirm_copy(event, token),
                Err(error) => {
                    state.copy_error(event, &token, "Не удалось подготовить копию", error)
                }
            },
        );
    }

    fn copy_current(&self, event: i64, token: &Rc<()>) -> bool {
        !self.closed.get()
            && self
                .copies
                .pending
                .borrow()
                .get(&event)
                .is_some_and(|pending| Rc::ptr_eq(&pending.token, token))
    }

    fn copy_job<T, F>(
        self: &Rc<Self>,
        event: i64,
        token: Rc<()>,
        future: F,
        timeout: Duration,
        complete: impl FnOnce(&Rc<Self>, Result<T>) + 'static,
    ) where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        let (done, result) = tokio::sync::oneshot::channel();
        let task = self.context.runtime.spawn(async move {
            let value = tokio::time::timeout(timeout, future)
                .await
                .context("Telegram не подтвердил действие вовремя")
                .and_then(|value| value);
            let _ = done.send(value);
        });
        if let Some(pending) = self.copies.pending.borrow_mut().get_mut(&event) {
            pending.task = Some(task.abort_handle());
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = result
                .await
                .context("Запрос копии отменён")
                .and_then(|result| result);
            let Some(state) = weak.upgrade() else {
                return;
            };
            if !state.copy_current(event, &token) {
                return;
            }
            if let Some(pending) = state.copies.pending.borrow_mut().get_mut(&event) {
                pending.task.take();
            }
            complete(&state, result);
        });
    }

    fn confirm_copy(self: &Rc<Self>, event: i64, token: Rc<()>) {
        if !self.copy_current(event, &token) {
            return;
        }
        let Some(parent) = self.dialog.upgrade().filter(|dialog| dialog.is_mapped()) else {
            self.release_copy(event, &token);
            return;
        };
        let preview = self.copies.pending.borrow()[&event].source.preview.clone();
        let text = gtk::Label::builder()
            .label(&preview)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .selectable(true)
            .xalign(0.0)
            .max_width_chars(48)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .child(&text)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .max_content_height(220)
            .propagate_natural_height(true)
            .build();
        let confirmation = adw::AlertDialog::builder().heading("Отправить копию удалённого текста?")
            .heading_use_markup(false).body_use_markup(false)
            .body("Будет создано новое сообщение в исходном чате или теме. Исходные автор, дата, идентификатор и реакции не восстанавливаются.")
            .extra_child(&scroll).build();
        confirmation.set_widget_name("admin-log-copy-confirmation");
        confirmation.add_response("cancel", "Отмена");
        confirmation.add_response("send", "Отправить копию");
        confirmation.set_response_appearance("send", adw::ResponseAppearance::Suggested);
        confirmation.set_default_response(Some("cancel"));
        confirmation.set_close_response("cancel");
        confirmation.connect_response(
            None,
            glib::clone!(
                #[weak(rename_to = state)]
                self,
                move |_, response| {
                    if !state.copy_current(event, &token) {
                        return;
                    }
                    if response == "send" {
                        state.send_copy(event, token.clone());
                    } else {
                        state.release_copy(event, &token);
                    }
                }
            ),
        );
        confirmation.present(Some(&parent));
    }

    fn send_copy(self: &Rc<Self>, event: i64, token: Rc<()>) {
        if !self.copy_current(event, &token) {
            return;
        }
        let Some(context) = &self.context.copy else {
            return;
        };
        let (source, id) = {
            let pending = self.copies.pending.borrow();
            let pending = &pending[&event];
            (pending.source.clone(), pending.id)
        };
        let target = source.target;
        let future = (context.send)(source, id);
        self.copy_job(
            event,
            token.clone(),
            future,
            Duration::from_secs(35),
            move |state, result| match result {
                Ok(messages) => {
                    state.copies.sent.borrow_mut().insert(event);
                    state.release_copy(event, &token);
                    state.set_status("Новое сообщение отправлено");
                    if let Some(context) = &state.context.copy {
                        (context.delivered)(target, messages);
                    }
                }
                Err(error) => {
                    state.copy_error(event, &token, "Отправка копии не подтверждена", error)
                }
            },
        );
    }

    fn release_copy(&self, event: i64, token: &Rc<()>) {
        let pending = {
            let mut requests = self.copies.pending.borrow_mut();
            if !requests
                .get(&event)
                .is_some_and(|pending| Rc::ptr_eq(&pending.token, token))
            {
                return;
            }
            requests.remove(&event).unwrap()
        };
        if let Some(button) = pending.button.upgrade() {
            let sent = self.copies.sent.borrow().contains(&event);
            button.set_label(if sent {
                "Копия отправлена"
            } else {
                "Отправить копию"
            });
            button.set_sensitive(!sent);
        }
    }

    fn copy_error(&self, event: i64, token: &Rc<()>, stage: &str, error: anyhow::Error) {
        self.release_copy(event, token);
        self.set_status(&format!("{stage}. {error}"));
    }
}

fn new_id() -> i64 {
    (i64::from(glib::random_int()) << 32) | i64::from(glib::random_int()) | 1
}
