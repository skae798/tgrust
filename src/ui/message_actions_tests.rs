use super::bot_tests::{named, scene, settle};
use super::menu_tests::find_button;
use super::*;

#[test]
#[ignore = "requires an isolated graphical display"]
fn sender_name_opens_original_profile_and_group_deletion_requires_confirmation() {
    gtk::test_synced(|| {
        let (window, ui, root) = scene("io.github.skae798.tgrust.MessageSenderActions");
        ui.show_chat(demo::MODERATION_GROUP, None);
        settle(|| ui.messages.borrow().contains_key(&1) && !ui.history_refresh.get());
        ui.input.buffer().set_text("Черновик группы");
        let sender = named(&root, "message-sender-1")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        settle(|| sender.is_mapped() && sender.width() > 0);
        assert!(sender.grab_focus());
        sender.emit_clicked();
        settle(|| ui.profile_dialog.upgrade().is_some());
        let dialog = ui.profile_dialog.upgrade().unwrap();
        fn has_label(widget: &gtk::Widget, text: &str) -> bool {
            if widget
                .clone()
                .downcast::<gtk::Label>()
                .is_ok_and(|label| label.text() == text)
            {
                return true;
            }
            let mut child = widget.first_child();
            while let Some(widget) = child {
                if has_label(&widget, text) {
                    return true;
                }
                child = widget.next_sibling();
            }
            false
        }
        settle(|| has_label(dialog.upcast_ref(), "Анна Соколова"));
        // This sender has a different ID from the group and no relation to its avatar ID.
        assert_eq!(ui.messages.borrow()[&1].sender_peer, Some(10));
        dialog.force_close();
        settle(|| !ui.chat_dialog_open());
        let source = ui.messages.borrow()[&1].clone();
        assert!(!source.outgoing && source.can_delete);
        let menu = ui
            .message_menu_content(demo::MODERATION_GROUP, &source, None)
            .unwrap();
        find_button(&menu, "Удалить").unwrap().emit_clicked();
        settle(|| window.visible_dialog().is_some());
        let confirmation = window.visible_dialog().unwrap();
        find_button(&confirmation, "Отмена").unwrap().emit_clicked();
        settle(|| window.visible_dialog().is_none());
        assert!(ui.messages.borrow().contains_key(&1));
        ui.delete_message(demo::MODERATION_GROUP, 1);
        settle(|| window.visible_dialog().is_some());
        ui.demo_messages
            .borrow_mut()
            .get_mut(&demo::MODERATION_GROUP)
            .unwrap()
            .iter_mut()
            .find(|message| message.id == 1)
            .unwrap()
            .can_delete = false;
        find_button(&window.visible_dialog().unwrap(), "Удалить для всех")
            .unwrap()
            .emit_clicked();
        settle(|| window.visible_dialog().is_none());
        assert!(
            ui.messages.borrow().contains_key(&1),
            "Revoked permission allowed deletion"
        );
        ui.demo_messages
            .borrow_mut()
            .get_mut(&demo::MODERATION_GROUP)
            .unwrap()
            .iter_mut()
            .find(|message| message.id == 1)
            .unwrap()
            .can_delete = true;
        ui.delete_message(demo::MODERATION_GROUP, 1);
        settle(|| window.visible_dialog().is_some());
        find_button(&window.visible_dialog().unwrap(), "Удалить для всех")
            .unwrap()
            .emit_clicked();
        settle(|| !ui.messages.borrow().contains_key(&1));
        assert_eq!(editor_text(&ui.input.buffer()).text, "Черновик группы");
        ui.show_chat(1, None);
        settle(|| ui.messages.borrow().contains_key(&81) && !ui.history_refresh.get());
        let source = ui.messages.borrow()[&81].clone();
        assert!(!source.outgoing && !source.can_delete);
        let menu = ui.message_menu_content(1, &source, None).unwrap();
        assert!(find_button(&menu, "Удалить").is_none());
        ui.delete_message(1, 81);
        assert!(window.visible_dialog().is_none());
        window.close();
    });
}
