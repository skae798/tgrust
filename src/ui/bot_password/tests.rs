use super::super::bot_tests::{named, scene, settle};
use super::*;

fn button(root: &gtk::Widget) -> gtk::Button {
    named(root, "bot-button-1-3-0").unwrap().downcast().unwrap()
}

fn open(
    root: &gtk::Widget,
    ui: &Rc<Ui>,
) -> (adw::Dialog, gtk::PasswordEntry, gtk::Button, gtk::Button) {
    let trigger = button(root);
    settle(|| trigger.is_mapped());
    assert!(trigger.is_sensitive());
    assert!(trigger.grab_focus());
    trigger.emit_clicked();
    trigger.emit_clicked();
    settle(|| {
        ui.bot_password_dialog
            .upgrade()
            .is_some_and(|dialog| dialog.is_mapped())
    });
    let dialog = ui.bot_password_dialog.upgrade().unwrap();
    let entry = named(dialog.upcast_ref(), "bot-password-entry")
        .unwrap()
        .downcast()
        .unwrap();
    let confirm: gtk::Button = named(dialog.upcast_ref(), "bot-password-confirm")
        .unwrap()
        .downcast()
        .unwrap();
    settle(|| confirm.is_mapped() && confirm.width() > 0);
    let cancel = named(dialog.upcast_ref(), "bot-password-cancel")
        .unwrap()
        .downcast()
        .unwrap();
    (dialog, entry, confirm, cancel)
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn password_callback_requires_input_and_consent_and_never_sends_a_text_message() {
    gtk::test_synced(|| {
        let (window, ui, root) = scene("io.github.skae798.tgrust.BotPasswordConsent");
        let count = ui.messages.borrow().len();
        let (dialog, entry, confirm, cancel) = open(&root, &ui);
        assert!(!confirm.is_sensitive());
        assert_eq!(ui.demo_bot_callback_count.get(), 0);
        entry.set_text("fictional-cancelled-password");
        cancel.emit_clicked();
        settle(|| dialog.root().is_none());
        assert!(entry.text().is_empty());
        assert!(ui.bot_requests.borrow().is_empty());
        assert_eq!(ui.demo_bot_callback_count.get(), 0);
        drop((dialog, entry, confirm, cancel));
        let (dialog, entry, confirm, cancel) = open(&root, &ui);
        entry.set_text("fictional-wrong-password");
        confirm.emit_clicked();
        settle(|| ui.bot_requests.borrow().is_empty());
        assert!(entry.text().is_empty());
        settle(|| dialog.root().is_none());
        assert_eq!(ui.demo_bot_callback_count.get(), 0);
        drop((dialog, entry, confirm, cancel));
        let (dialog, entry, confirm, cancel) = open(&root, &ui);
        entry.set_text("demo-pass");
        entry.emit_by_name::<()>("activate", &[]);
        confirm.emit_clicked();
        settle(|| ui.bot_requests.borrow().is_empty());
        assert_eq!(ui.demo_bot_callback_count.get(), 1);
        assert!(entry.text().is_empty());
        settle(|| dialog.root().is_none());
        assert_eq!(ui.messages.borrow().len(), count);
        assert_eq!(editor_text(&ui.input.buffer()).text, "Несвязанный черновик");
        assert_eq!(ui.conversation(), Some(7.into()));
        assert!(window.width() <= 360);
        drop((dialog, entry, confirm, cancel));
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn stale_password_hints_and_replaced_buttons_close_and_clear_the_prompt() {
    gtk::test_synced(|| {
        let (window, ui, root) = scene("io.github.skae798.tgrust.BotPasswordStale");
        let gates = Rc::new(RefCell::new(Vec::new()));
        ui.bot_password_hint_hook.replace(Some({
            let gates = gates.clone();
            Rc::new(move |_| {
                let (send, receive) = oneshot::channel();
                gates.borrow_mut().push(send);
                Box::pin(async move { receive.await.context("Hint fixture cancelled")? })
            })
        }));
        button(&root).emit_clicked();
        assert_eq!(gates.borrow().len(), 1);
        ui.show_chat(1, None);
        settle(|| gates.borrow()[0].is_closed());
        ui.show_chat(7, None);
        settle(|| named(&root, "bot-button-1-3-0").is_some_and(|widget| widget.is_mapped()));
        button(&root).emit_clicked();
        assert_eq!(gates.borrow().len(), 2);
        let old = gates.borrow_mut().remove(0);
        assert!(
            old.send(Ok(BotPasswordHint {
                hint: Some("Old fictional hint".into())
            }))
            .is_err()
        );
        gates
            .borrow_mut()
            .remove(0)
            .send(Ok(BotPasswordHint {
                hint: Some("Current fictional hint".into()),
            }))
            .unwrap_or_else(|_| panic!("New hint lost"));
        settle(|| {
            ui.bot_password_dialog
                .upgrade()
                .is_some_and(|dialog| dialog.is_mapped())
        });
        let dialog = ui.bot_password_dialog.upgrade().unwrap();
        let entry: gtk::PasswordEntry = named(dialog.upcast_ref(), "bot-password-entry")
            .unwrap()
            .downcast()
            .unwrap();
        let submit: gtk::Button = named(dialog.upcast_ref(), "bot-password-confirm")
            .unwrap()
            .downcast()
            .unwrap();
        entry.set_text("fictional-private-input");
        ui.messages.borrow_mut().get_mut(&1).unwrap().bot_markup = None;
        ui.render_history(false);
        settle(|| dialog.root().is_none());
        assert!(entry.text().is_empty());
        assert!(ui.bot_requests.borrow().is_empty());
        submit.emit_clicked();
        assert_eq!(ui.demo_bot_callback_count.get(), 0);
        assert_eq!(editor_text(&ui.input.buffer()).text, "Несвязанный черновик");
        drop((dialog, entry, submit));
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn closing_the_window_cancels_password_delivery_and_releases_the_dialog() {
    gtk::test_synced(|| {
        let (window, ui, root) = scene("io.github.skae798.tgrust.BotPasswordShutdown");
        let gate = Rc::new(RefCell::new(None));
        let requests = Rc::new(RefCell::new(Vec::new()));
        ui.bot_password_send_hook.replace(Some({
            let gate = gate.clone();
            let requests = requests.clone();
            Rc::new(move |request, password| {
                assert!(password.bytes() == b"demo-pass");
                requests.borrow_mut().push(request);
                let (send, receive) = oneshot::channel();
                gate.replace(Some(send));
                Box::pin(async move {
                    let _password = password;
                    receive.await.context("Callback fixture cancelled")?
                })
            })
        }));
        let (dialog, entry, confirm, cancel) = open(&root, &ui);
        let weak = dialog.downgrade();
        entry.set_text("demo-pass");
        confirm.emit_clicked();
        assert_eq!(requests.borrow().len(), 1);
        assert_eq!(requests.borrow()[0].message, 1);
        assert_eq!(requests.borrow()[0].target, 7.into());
        assert_eq!(requests.borrow()[0].row, 3);
        assert!(entry.text().is_empty());
        settle(|| dialog.root().is_none());
        drop((dialog, entry, confirm, cancel));
        settle(|| weak.upgrade().is_none());
        window.close();
        settle(|| ui.window.upgrade().is_none() && gate.borrow().as_ref().unwrap().is_closed());
        assert!(ui.bot_requests.borrow().is_empty());
        assert!(
            gate.borrow_mut()
                .take()
                .unwrap()
                .send(Ok(BotCallbackAnswer {
                    message: Some("Late fictional callback".into()),
                    alert: true,
                    url: None
                }))
                .is_err()
        );
    });
}
