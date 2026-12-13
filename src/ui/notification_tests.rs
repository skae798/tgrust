use super::*;

fn settle(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(6);
    while !ready() && Instant::now() < deadline {
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(ready(), "Notification navigation did not settle");
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn forum_notification_opens_its_topic_without_consuming_other_drafts() {
    gtk::test_synced(|| {
        let (window, ui) =
            super::history_queue_tests::scene("io.github.skae798.tgrust.NotificationTopic");
        ui.input
            .buffer()
            .set_text("Вымышленный черновик обычного чата");
        let target = (demo::FORUM_CHAT, 100i32).to_variant();
        let activated = gtk::prelude::WidgetExt::activate_action(
            &window,
            "win.open-conversation",
            Some(&target),
        );
        if activated.is_err() {
            window.close();
            panic!("A forum notification cannot route its topic through the window action");
        }
        settle(|| {
            ui.conversation()
                == Some(Conversation {
                    chat: demo::FORUM_CHAT,
                    topic: Some(100),
                })
                && ui.history_scroll.get().is_none()
        });
        assert!(
            ui.messages
                .borrow()
                .values()
                .all(|message| message.topic == Some(100))
        );
        ui.input.buffer().set_text("Черновик первой темы");
        gtk::prelude::WidgetExt::activate_action(
            &window,
            "win.open-conversation",
            Some(&(demo::FORUM_CHAT, 200i32).to_variant()),
        )
        .unwrap();
        settle(|| {
            ui.conversation()
                == Some(Conversation {
                    chat: demo::FORUM_CHAT,
                    topic: Some(200),
                })
                && ui.history_scroll.get().is_none()
        });
        assert!(editor_text(&ui.input.buffer()).text.is_empty());
        gtk::prelude::WidgetExt::activate_action(&window, "win.open-conversation", Some(&target))
            .unwrap();
        settle(|| {
            ui.selected_topic
                .borrow()
                .as_ref()
                .is_some_and(|topic| topic.id == 100)
        });
        assert_eq!(editor_text(&ui.input.buffer()).text, "Черновик первой темы");
        gtk::prelude::WidgetExt::activate_action(
            &window,
            "win.open-chat",
            Some(&1i64.to_variant()),
        )
        .unwrap();
        settle(|| ui.conversation() == Some(1.into()));
        assert_eq!(
            editor_text(&ui.input.buffer()).text,
            "Вымышленный черновик обычного чата"
        );
        crate::test_windows::close_application_window(&window);
    });
}

#[test]
#[ignore = "requires an isolated display; scripts/test-ui.sh"]
fn forum_notification_identity_and_foreground_checks_keep_other_topics_separate() {
    gtk::test_synced(|| {
        let (window, ui) =
            super::history_queue_tests::scene("io.github.skae798.tgrust.NotificationIdentity");
        let first = Conversation {
            chat: demo::FORUM_CHAT,
            topic: Some(100),
        };
        let second = Conversation {
            topic: Some(200),
            ..first
        };
        assert_ne!(ui.notification_id(first), ui.notification_id(second));
        assert_eq!(ui.notification_id(1.into()), "account-demo-0-chat-1");
        let notice = IncomingMessage {
            #[cfg(windows)]
            content: Default::default(),
            chat: demo::FORUM_CHAT,
            topic: None,
            origin_channel: None,
            message: 22,
            title: "Вымышленный форум".into(),
            kind: crate::model::ChatKind::Group,
        };
        assert_eq!(ui.notification_target(&notice).topic, Some(GENERAL_TOPIC));
        let notice = IncomingMessage {
            topic: Some(200),
            ..notice
        };
        assert_eq!(ui.notification_target(&notice), second);
        ui.open_notified_conversation(first);
        settle(|| ui.conversation() == Some(first));
        assert_eq!(ui.conversation_in_foreground(first), window.is_active());
        assert!(!ui.conversation_in_foreground(second));
        // Invalid targets must not silently open a different or general topic.
        gtk::prelude::WidgetExt::activate_action(
            &window,
            "win.open-conversation",
            Some(&(demo::FORUM_CHAT, -100i32).to_variant()),
        )
        .unwrap();
        assert_eq!(ui.conversation(), Some(first));
        // Opening the forum overview displays no message from either topic.
        ui.show_chat(demo::FORUM_CHAT, None);
        assert!(ui.conversation().is_none());
        assert!(!ui.conversation_in_foreground(first));
        assert!(!ui.conversation_in_foreground(second));
        settle(|| ui.bot_menu_request.borrow().is_none());
        let no_overview_commands = ui.bot_menu_commands.borrow().is_empty();
        window.close();
        assert!(
            no_overview_commands,
            "Commands were rendered without a conversation in the forum overview"
        );
        crate::test_windows::close_application_window(&window);
    });
}
