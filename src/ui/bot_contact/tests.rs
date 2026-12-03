use super::super::bot_tests::{named, scene, settle};
use super::*;
use crate::model::{BotButton, BotButtonAction, BotMarkup};

fn source() -> Message {
    let mut source = demo::history(7).remove(0);
    source.id = 20;
    source.text = "Вымышленный запрос контакта".into();
    source.bot_markup = Some(BotMarkup::Reply {
        rows: vec![vec![BotButton {
            text: "Контакт".into(),
            action: BotButtonAction::RequestContact,
            style: Default::default(),
            icon: None,
        }]],
        resize: true,
        single_use: true,
        selective: false,
        persistent: false,
        force_reply: false,
        placeholder: None,
    });
    source
}

fn install(ui: &Rc<Ui>, chat: i64) -> BotReplyRequest {
    settle(|| ui.bot_reply_request.borrow().is_none());
    let source = source();
    let mut histories = ui.demo_messages.borrow_mut();
    let history = histories.entry(chat).or_insert_with(|| demo::history(chat));
    history.retain(|old| old.id != source.id);
    history.push(source.clone());
    drop(histories);
    ui.messages.borrow_mut().insert(source.id, source.clone());
    ui.apply_bot_reply(chat.into(), source.clone());
    ui.bot_reply_toggle.set_active(true);
    BotReplyRequest {
        target: chat.into(),
        message: source.id,
        row: 0,
        column: 0,
        keyboard: source.bot_markup.unwrap(),
    }
}

fn dialog(window: &adw::ApplicationWindow) -> adw::AlertDialog {
    let dialog = window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    assert_eq!(dialog.widget_name(), "bot-contact-confirmation");
    dialog
}

fn button(dialog: &adw::AlertDialog, label: &str) -> gtk::Button {
    super::super::menu_tests::find_button(dialog, label).unwrap()
}

fn count(ui: &Ui) -> usize {
    ui.demo_messages.borrow()[&7]
        .iter()
        .filter(|message| message.outgoing && message.text.starts_with("Контакт · "))
        .count()
}

fn offer_for_test() -> BotContactOffer {
    BotContactOffer {
        recipient: 7,
        recipient_name: "Вымышленный бот".into(),
        recipient_username: None,
        contact: SharedContact {
            user: 4,
            phone: "+12025550100".into(),
            first_name: "Алексей".into(),
            last_name: "Тестов".into(),
        },
    }
}

#[test]
fn uncertain_contact_identity_is_bounded_and_scoped_to_source_and_confirmed_data() {
    let mut attempts = Attempts::default();
    let mut request = BotReplyRequest {
        target: 7.into(),
        message: 20,
        row: 0,
        column: 0,
        keyboard: source().bot_markup.unwrap(),
    };
    let contact = offer_for_test().contact;
    let id = attempts.begin(&request, &contact, || 11);
    assert_eq!(id, attempts.begin(&request, &contact, || 12));
    let mut updated = contact.clone();
    updated.phone = "+12025550101".into();
    assert_eq!(attempts.begin(&request, &updated, || 13), 13);
    attempts.delivered(request.target, id);
    assert_eq!(attempts.begin(&request, &updated, || 14), 13);
    request.message += 1;
    assert_eq!(attempts.begin(&request, &updated, || 15), 15);
    for chat in 10..100 {
        request.target.chat = chat;
        attempts.begin(&request, &contact, || chat);
    }
    assert_eq!(attempts.0.len(), 64);
    attempts.clear();
    assert!(attempts.0.is_empty());
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn contact_button_needs_explicit_consent_and_keeps_draft_reply_upload_and_unread_history() {
    gtk::test_synced(|| {
        let (window, ui, root) = scene("io.github.skae798.tgrust.BotContactConsent");
        let request = install(&ui, 7);
        // Use a real unread page away from its forward-prefetch edge. A short
        // latest page marked as older can legitimately fetch its tail on resize.
        let template = source();
        let history = (1..=120)
            .map(|id| {
                if id == request.message {
                    return template.clone();
                }
                Message {
                    id,
                    text: format!("Вымышленное сообщение истории {id}"),
                    bot_markup: None,
                    ..template.clone()
                }
            })
            .collect();
        ui.selection.set(None);
        ui.loaded.set(false);
        ui.history_cache.borrow_mut().remove_conversation(7.into());
        ui.demo_messages.borrow_mut().insert(7, history);
        {
            let mut chats = ui.chats.borrow_mut();
            let chat = chats.iter_mut().find(|chat| chat.id == 7).unwrap();
            chat.unread = 119;
            chat.read_inbox_max_id = 1;
            chat.last_message_id = 120;
        }
        ui.show_chat(7, None);
        settle(|| {
            ui.loaded.get()
                && !ui.history_refresh.get()
                && ui.history_scroll.get().is_none()
                && ui.bot_reply_request.borrow().is_none()
        });
        assert!(ui.has_newer.get());
        let adjustment = ui.scroll.vadjustment();
        assert!(
            adjustment.upper() - adjustment.page_size() - adjustment.value()
                > (adjustment.page_size() * 1.5).clamp(360.0, 2400.0)
        );
        ui.input.buffer().set_text("Несвязанный черновик");
        let upload =
            crate::uploads::fixture("draft.txt", UploadKind::File, b"Synthetic contact draft");
        ui.uploads
            .borrow_mut()
            .insert(7.into(), vec![upload.clone()]);
        ui.replies.borrow_mut().insert(
            7.into(),
            Reply {
                id: 1,
                preview: ui.messages.borrow()[&1].reply_preview(),
            },
        );
        ui.cancel_visible_read();
        assert_eq!(ui.unread_boundary.get(), Some(1));
        let ids = ui.messages.borrow().keys().copied().collect::<Vec<_>>();
        settle(|| named(&root, "bot-reply-20-0-0").is_some_and(|w| w.is_mapped()));
        let control = named(&root, "bot-reply-20-0-0")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        assert!(control.grab_focus());
        control.emit_clicked();
        control.emit_clicked();
        let confirmation = dialog(&window);
        assert_eq!(confirmation.default_response().as_deref(), Some("cancel"));
        settle(|| button(&confirmation, "Поделиться контактом").is_sensitive());
        settle(|| button(&confirmation, "Поделиться контактом").is_mapped());
        assert!(
            window.width() > 0 && window.width() <= 360,
            "Contact scene is not a narrow window: {}",
            window.width()
        );
        assert!(confirmation.width() <= window.width());
        assert!(confirmation.body().contains("+12025550100"));
        assert!(
            confirmation
                .body()
                .contains(&ui.chat_view(7).unwrap().title)
        );
        assert_eq!(count(&ui), 0, "Contact sent without consent");
        button(&confirmation, "Отмена").emit_clicked();
        settle(|| window.visible_dialog().is_none());
        assert_eq!(count(&ui), 0);
        assert!(ui.bot_reply_visibility.borrow()[&request.target].2);
        control.emit_clicked();
        let confirmation = dialog(&window);
        settle(|| button(&confirmation, "Поделиться контактом").is_sensitive());
        assert!(button(&confirmation, "Поделиться контактом").grab_focus());
        button(&confirmation, "Поделиться контактом").emit_clicked();
        assert!(ui.bot_send_requests.borrow().contains_key(&request.target));
        assert!(ui.bot_reply_visibility.borrow()[&request.target].2);
        settle(|| {
            ui.bot_send_requests.borrow().is_empty()
                && count(&ui) == 1
                && window.visible_dialog().is_none()
        });
        let history = ui.demo_messages.borrow();
        let contact = history[&7]
            .iter()
            .find(|m| m.outgoing && m.text.starts_with("Контакт · "))
            .unwrap();
        assert_eq!(contact.reply_to, Some(20));
        assert!(!contact.can_edit);
        assert!(contact.text.contains("+12025550100"));
        drop(history);
        assert!(!ui.bot_reply_visibility.borrow()[&request.target].2);
        assert_eq!(editor_text(&ui.input.buffer()).text, "Несвязанный черновик");
        assert!(ui.uploads.borrow()[&request.target][0] == upload);
        assert_eq!(ui.replies.borrow()[&request.target].id, 1);
        assert_eq!(
            ui.messages.borrow().keys().copied().collect::<Vec<_>>(),
            ids
        );
        assert!(ui.has_newer.get());
        assert_eq!(ui.unread_boundary.get(), Some(1));
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn contact_consent_revalidates_keyboard_account_and_chat_instead_of_sending_other_data() {
    gtk::test_synced(|| {
        let (window, ui, root) = scene("io.github.skae798.tgrust.BotContactStale");
        let request = install(&ui, 7);
        ui.share_bot_contact(request.clone());
        let confirmation = dialog(&window);
        settle(|| button(&confirmation, "Поделиться контактом").is_sensitive());
        ui.demo_messages
            .borrow_mut()
            .get_mut(&7)
            .unwrap()
            .iter_mut()
            .find(|m| m.id == 20)
            .unwrap()
            .bot_markup = Some(BotMarkup::Hide { selective: false });
        button(&confirmation, "Поделиться контактом").emit_clicked();
        settle(|| window.visible_dialog().is_none());
        assert_eq!(count(&ui), 0);
        assert!(ui.bot_send_requests.borrow().is_empty());
        ui.demo_messages
            .borrow_mut()
            .get_mut(&7)
            .unwrap()
            .iter_mut()
            .find(|m| m.id == 20)
            .unwrap()
            .bot_markup = Some(request.keyboard.clone());
        ui.share_bot_contact(request.clone());
        let confirmation = dialog(&window);
        settle(|| button(&confirmation, "Поделиться контактом").is_sensitive());
        let previous = ui.demo_profile.borrow().details.first_name.clone();
        ui.demo_profile.borrow_mut().details.first_name = "Новое вымышленное имя".into();
        button(&confirmation, "Поделиться контактом").emit_clicked();
        settle(|| window.visible_dialog().is_none());
        assert_eq!(count(&ui), 0);
        ui.demo_profile.borrow_mut().details.first_name = previous;
        ui.share_bot_contact(request);
        let confirmation = dialog(&window);
        settle(|| button(&confirmation, "Поделиться контактом").is_sensitive());
        ui.show_chat(2, None);
        settle(|| window.visible_dialog().is_none());
        confirmation.emit_by_name::<()>("response", &[&"share"]);
        assert_eq!(count(&ui), 0);
        ui.show_chat(1, None);
        install(&ui, 1);
        settle(|| named(&root, "bot-reply-20-0-0").is_some_and(|w| w.is_mapped()));
        let control = named(&root, "bot-reply-20-0-0")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        assert!(!control.is_sensitive());
        control.emit_clicked();
        assert!(window.visible_dialog().is_none());
        window.close();
    });
}

struct Dropped(Arc<AtomicBool>);
impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn cancelled_contact_preparation_and_retry_lifetimes_do_not_leak_or_duplicate_sends() {
    gtk::test_synced(|| {
        let (window, ui, _) = scene("io.github.skae798.tgrust.BotContactLifetime");
        let request = install(&ui, 7);
        let dropped = Arc::new(AtomicBool::new(false));
        let probe = Dropped(dropped.clone());
        let (_release, held) = oneshot::channel::<()>();
        ui.share_bot_contact_with(request.clone(), async move {
            let _probe = probe;
            let _ = held.await;
            Ok(offer_for_test())
        });
        let confirmation = dialog(&window);
        settle(|| confirmation.is_mapped());
        assert!(!button(&confirmation, "Поделиться контактом").is_sensitive());
        button(&confirmation, "Отмена").emit_clicked();
        settle(|| {
            ui.bot_contact_prepare.borrow().is_none()
                && dropped.load(Ordering::SeqCst)
                && window.visible_dialog().is_none()
        });
        assert_eq!(count(&ui), 0);
        let ids = Rc::new(RefCell::new(Vec::new()));
        ui.dispatch_bot_contact_with(request.clone(), offer_for_test(), {
            let ids = ids.clone();
            move |id| {
                ids.borrow_mut().push(id);
                async { anyhow::bail!("Synthetic unconfirmed contact delivery") }
            }
        });
        settle(|| ui.bot_send_requests.borrow().is_empty());
        assert_eq!(ids.borrow().len(), 1);
        assert_eq!(count(&ui), 0);
        let (release, held) = oneshot::channel::<()>();
        let mut message = demo::history(7).remove(0);
        message.id = 1000;
        message.outgoing = true;
        message.text = offer_for_test().contact.summary();
        message.bot_markup = None;
        message.reply_to = Some(20);
        ui.dispatch_bot_contact_with(request.clone(), offer_for_test(), {
            let ids = ids.clone();
            move |id| {
                ids.borrow_mut().push(id);
                async move {
                    let _ = held.await;
                    Ok(Some(message))
                }
            }
        });
        ui.dispatch_bot_contact_with(request.clone(), offer_for_test(), |_| async {
            panic!("Duplicate contact admitted while pending")
        });
        assert_eq!(ids.borrow().len(), 2);
        assert_eq!(ids.borrow()[0], ids.borrow()[1]);
        let mut replacement = source();
        replacement.id = 21;
        ui.demo_messages
            .borrow_mut()
            .get_mut(&7)
            .unwrap()
            .push(replacement.clone());
        ui.apply_bot_reply(7.into(), replacement.clone());
        ui.show_chat(1, None);
        ui.input.buffer().set_text("Другой черновик");
        let other_ids = ui.messages.borrow().keys().copied().collect::<Vec<_>>();
        release.send(()).unwrap();
        settle(|| ui.bot_send_requests.borrow().is_empty() && count(&ui) == 1);
        assert_eq!(editor_text(&ui.input.buffer()).text, "Другой черновик");
        assert_eq!(
            ui.messages.borrow().keys().copied().collect::<Vec<_>>(),
            other_ids
        );
        assert_eq!(
            ui.bot_reply_visibility.borrow()[&Conversation::from(7)].0,
            21
        );
        assert!(
            ui.bot_reply_visibility.borrow()[&Conversation::from(7)].2,
            "Old ACK consumed a replacement keyboard"
        );
        ui.show_chat(7, None);
        settle(|| ui.bot_reply_request.borrow().is_none());
        let request = BotReplyRequest {
            message: 21,
            keyboard: replacement.bot_markup.unwrap(),
            ..request
        };
        let dropped = Arc::new(AtomicBool::new(false));
        let probe = Dropped(dropped.clone());
        let (_release, held) = oneshot::channel::<()>();
        ui.dispatch_bot_contact_with(request, offer_for_test(), |_| async move {
            let _probe = probe;
            let _ = held.await;
            Ok(None)
        });
        let weak = Rc::downgrade(&ui);
        assert!(ui.bot_send_requests.borrow().contains_key(&7.into()));
        assert!(!dropped.load(Ordering::SeqCst));
        window.close();
        settle(|| dropped.load(Ordering::SeqCst));
        drop(confirmation);
        drop(ui);
        drop(window);
        settle(|| weak.upgrade().is_none());
    });
}
