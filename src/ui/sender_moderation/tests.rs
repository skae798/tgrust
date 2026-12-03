use super::*;
use crate::model::{GroupPermission, MemberFilter, MemberRole};
use crate::ui::bot_tests::{named, scene, settle};
use crate::ui::menu_tests::find_button;

fn dialog(window: &adw::ApplicationWindow, label: &str) -> adw::AlertDialog {
    settle(|| window.visible_dialog().is_some());
    let dialog = window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    assert_eq!(dialog.widget_name(), "sender-moderation-confirmation");
    settle(|| find_button(&dialog, label).is_some_and(|button| button.is_sensitive()));
    dialog
}

fn restricted(ui: &Ui) -> crate::model::MemberRestriction {
    demo::member_restriction(
        &ui.demo_member_changes.borrow(),
        demo::MODERATION_GROUP,
        10,
        GroupPermissions::all(),
    )
    .unwrap()
    .personal
}

fn group(ui: &Rc<Ui>) {
    ui.show_chat(demo::MODERATION_GROUP, None);
    settle(|| ui.messages.borrow().contains_key(&1) && !ui.history_refresh.get());
    ui.input.buffer().set_text("Черновик останется в группе");
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn sender_mute_duration_and_permanent_group_ban_require_confirmation() {
    gtk::test_synced(|| {
        let (window, ui, _) = scene("io.github.skae798.tgrust.SenderMuteAndBan");
        group(&ui);
        let source = ui.messages.borrow()[&1].clone();
        let menu = ui
            .message_menu_content(demo::MODERATION_GROUP, &source, None)
            .unwrap();
        let mute = find_button(&menu, "Запретить отправку…").unwrap();
        let ban = find_button(&menu, "Заблокировать в группе…").unwrap();
        mute.emit_clicked();
        let prompt = dialog(&window, "Применить мут");
        assert_eq!(prompt.default_response().as_deref(), Some("cancel"));
        let term = named(prompt.upcast_ref(), "sender-mute-duration")
            .unwrap()
            .downcast::<adw::ComboRow>()
            .unwrap();
        term.set_selected(1);
        find_button(&prompt, "Отмена").unwrap().emit_clicked();
        settle(|| window.visible_dialog().is_none());
        assert!(!restricted(&ui).active());
        let before = crate::model::restriction_now();
        mute.emit_clicked();
        let prompt = dialog(&window, "Применить мут");
        named(prompt.upcast_ref(), "sender-mute-duration")
            .unwrap()
            .downcast::<adw::ComboRow>()
            .unwrap()
            .set_selected(1);
        find_button(&prompt, "Применить мут")
            .unwrap()
            .emit_clicked();
        settle(|| restricted(&ui).active() && window.visible_dialog().is_none());
        let saved = restricted(&ui);
        assert!((before + 3600..=crate::model::restriction_now() + 3600).contains(&saved.until));
        for permission in [
            GroupPermission::Text,
            GroupPermission::Photos,
            GroupPermission::Documents,
            GroupPermission::StickersAndBots,
        ] {
            assert!(!saved.allowed.has(permission));
        }
        assert!(saved.allowed.has(GroupPermission::Reactions));
        mute.emit_clicked();
        settle(|| window.visible_dialog().is_some());
        let prompt = window.visible_dialog().unwrap();
        let term = named(prompt.upcast_ref(), "sender-mute-duration")
            .unwrap()
            .downcast::<adw::ComboRow>()
            .unwrap();
        // A default 15-minute mute must not shorten the existing hour.
        settle(|| {
            find_button(&prompt, "Применить мут").is_some_and(|button| !button.is_sensitive())
        });
        term.set_selected(5);
        settle(|| {
            find_button(&prompt, "Применить мут")
                .unwrap()
                .is_sensitive()
        });
        find_button(&prompt, "Отмена").unwrap().emit_clicked();
        settle(|| window.visible_dialog().is_none());
        let count = demo::member_count(demo::MODERATION_GROUP, &ui.demo_member_changes.borrow());
        ban.emit_clicked();
        let prompt = dialog(&window, "Заблокировать и удалить");
        find_button(&prompt, "Отмена").unwrap().emit_clicked();
        settle(|| window.visible_dialog().is_none());
        assert_eq!(
            demo::member_count(demo::MODERATION_GROUP, &ui.demo_member_changes.borrow()),
            count
        );
        ban.emit_clicked();
        let prompt = dialog(&window, "Заблокировать и удалить");
        find_button(&prompt, "Заблокировать и удалить")
            .unwrap()
            .emit_clicked();
        settle(|| {
            demo::members(
                demo::MODERATION_GROUP,
                &ui.demo_member_changes.borrow(),
                MemberFilter::Banned,
                0,
            )
            .members
            .iter()
            .any(|member| member.id == 10 && member.role == MemberRole::Banned)
        });
        assert_eq!(
            demo::member_count(demo::MODERATION_GROUP, &ui.demo_member_changes.borrow()),
            count - 1
        );
        assert!(
            ui.messages.borrow().contains_key(&1),
            "Ban deleted message history"
        );
        assert_eq!(
            editor_text(&ui.input.buffer()).text,
            "Черновик останется в группе"
        );
        window.close();
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn sender_moderation_closes_on_chat_switch_and_rejects_revoked_ui_permissions() {
    gtk::test_synced(|| {
        let (window, ui, _) = scene("io.github.skae798.tgrust.StaleSenderModeration");
        group(&ui);
        let source = MessageSenderSource {
            target: demo::MODERATION_GROUP.into(),
            message: 1,
            sender: 10,
        };
        ui.open_sender_moderation(source, SenderModerationKind::Mute);
        let prompt = dialog(&window, "Применить мут");
        ui.show_chat(1, None);
        settle(|| prompt.root().is_none());
        ui.open_sender_moderation(source, SenderModerationKind::Mute);
        assert!(window.visible_dialog().is_none());
        assert!(!restricted(&ui).active());
        let message = ui.messages.borrow()[&81].clone();
        let menu = ui.message_menu_content(1, &message, None).unwrap();
        assert!(find_button(&menu, "Запретить отправку…").is_none());
        assert!(find_button(&menu, "Заблокировать в группе…").is_none());
        group(&ui);
        ui.open_sender_moderation(source, SenderModerationKind::Mute);
        let prompt = dialog(&window, "Применить мут");
        ui.messages
            .borrow_mut()
            .get_mut(&1)
            .unwrap()
            .can_moderate_sender = false;
        find_button(&prompt, "Применить мут")
            .unwrap()
            .emit_clicked();
        settle(|| window.visible_dialog().is_none());
        assert!(!restricted(&ui).active());
        window.close();
    });
}
