use super::*;

impl Service {
    pub async fn forward_message(
        &self,
        key: &str,
        source: impl Into<model::Conversation>,
        id: i32,
        destination: impl Into<model::Conversation>,
        nonce: String,
    ) -> Result<api::Response> {
        let source_target = source.into();
        let destination_target = destination.into();
        let source = source_target.chat;
        let destination = destination_target.chat;
        ensure!(id > 0, "Некорректное сообщение");
        let random_id: i64 = nonce
            .parse()
            .ok()
            .filter(|id: &i64| *id != 0 && id.to_string() == nonce)
            .context("Некорректный идентификатор пересылки")?;
        let session = self.authorized(key).await?;
        let _sending = session.send.lock().await;
        self.check_target(key, destination_target, true).await?;
        let original = self.message(key, source_target, id).await?;
        ensure!(
            original.can_forward && !original.ephemeral && original.topic == source_target.topic,
            "Это сообщение нельзя переслать"
        );
        let message = match &session.backend {
            Backend::Telegram(client) => scoped_message(
                client
                    .forward_message_with_random_id(source, id, destination_target, Some(random_id))
                    .await?,
                destination_target,
            )?,
            Backend::Demo(demo) => {
                let mut demo = demo.lock().await;
                let original = demo
                    .history
                    .get(&source)
                    .and_then(|h| h.get(&id))
                    .context("Сообщение больше недоступно")?;
                ensure!(
                    original.can_forward
                        && !original.ephemeral
                        && original.topic == source_target.topic,
                    "Это сообщение нельзя переслать"
                );
                let identity = (destination, random_id);
                if let Some(sent) = demo.sent.get(&identity) {
                    ensure!(
                        demo.forwarded.get(&identity) == Some(&(source_target, id)),
                        "Идентификатор отправки уже использован"
                    );
                    ensure!(
                        sent.topic == destination_target.topic,
                        "Идентификатор пересылки относится к другой теме"
                    );
                    sent.clone()
                } else {
                    ensure!(demo.forwarded.len() < 128, "Достигнут лимит демопересылок");
                    let mut message = original.clone();
                    demo.next += 1;
                    message.id = demo.next;
                    message.timestamp = demo::now();
                    message.topic = destination_target.topic;
                    message.sender = demo::OWN_NAME.into();
                    message.sender_peer = None;
                    message.self_authored = true;
                    message.outgoing = true;
                    message.reply_to = None;
                    message.reply_preview = None;
                    message.forwarded = true;
                    message.pinned = false;
                    message.reactions.clear();
                    message.edited = false;
                    message.album = None;
                    message.can_edit = false;
                    message.can_delete = true;
                    message.can_reply = true;
                    message.can_moderate_sender = false;
                    message.can_close_poll = false;
                    message.bot_markup = None;
                    if let Some((_, upload)) = demo
                        .attachments
                        .get(&id)
                        .filter(|(owner, _)| *owner == source)
                        .cloned()
                    {
                        demo.attachments.insert(message.id, (destination, upload));
                    }
                    demo.history
                        .entry(destination)
                        .or_default()
                        .insert(message.id, message.clone());
                    demo.sent.insert(identity, message.clone());
                    demo.forwarded.insert(identity, (source_target, id));
                    demo.trim_attachments();
                    message
                }
            }
        };
        Ok(api::Response::Forwarded {
            account: key.into(),
            source: source_target.into(),
            original: id,
            destination: destination_target.into(),
            nonce,
            message: self.project_message(
                key,
                &session,
                destination_target,
                message,
                self.media.next_epoch(),
            ),
        })
    }

    pub async fn set_message_pinned(
        &self,
        key: &str,
        chat: impl Into<model::Conversation>,
        id: i32,
        pinned: bool,
    ) -> Result<api::Response> {
        let target = chat.into();
        let chat = target.chat;
        ensure!(id > 0, "Некорректное сообщение");
        let session = self.check_target(key, target, false).await?;
        let _action = session.actions.lock().await;
        let message = self.message(key, target, id).await?;
        ensure!(
            message.can_reply && !message.ephemeral && message.topic == target.topic,
            "Закрепление недоступно"
        );
        match &session.backend {
            Backend::Telegram(client) => client.set_message_pinned(chat, id, pinned).await?,
            Backend::Demo(demo) => {
                let mut demo = demo.lock().await;
                let message = demo
                    .history
                    .get_mut(&chat)
                    .and_then(|h| h.get_mut(&id))
                    .context("Сообщение больше недоступно")?;
                ensure!(
                    message.can_reply && !message.ephemeral && message.topic == target.topic,
                    "Закрепление недоступно"
                );
                message.pinned = pinned;
                for ((owner, _), message) in &mut demo.sent {
                    if *owner == chat && message.id == id {
                        message.pinned = pinned;
                    }
                }
            }
        }
        Ok(api::Response::MessagePinned {
            account: key.into(),
            chat: target.into(),
            message: id,
            pinned,
        })
    }

    pub async fn toggle_reaction(
        &self,
        key: &str,
        chat: impl Into<model::Conversation>,
        id: i32,
        emoji: String,
    ) -> Result<api::Response> {
        let target = chat.into();
        let chat = target.chat;
        ensure!(
            id > 0 && !emoji.is_empty() && emoji.len() <= 128,
            "Некорректная реакция"
        );
        let session = self.check_target(key, target, false).await?;
        let _action = session.actions.lock().await;
        let message = self.message(key, target, id).await?;
        ensure!(
            message.can_reply && !message.ephemeral && message.topic == target.topic,
            "Реакции недоступны"
        );
        ensure!(
            model::COMMON_REACTIONS.contains(&emoji.as_str())
                || message.reactions.iter().any(|r| r.emoji == emoji),
            "Реакция недоступна"
        );
        let reactions = match &session.backend {
            Backend::Telegram(client) => client.toggle_reaction(chat, id, emoji).await?,
            Backend::Demo(demo) => {
                let mut demo = demo.lock().await;
                let message = demo
                    .history
                    .get_mut(&chat)
                    .and_then(|h| h.get_mut(&id))
                    .context("Сообщение больше недоступно")?;
                ensure!(
                    message.can_reply && !message.ephemeral && message.topic == target.topic,
                    "Реакции недоступны"
                );
                if let Some(reaction) = message.reactions.iter_mut().find(|r| r.emoji == emoji) {
                    reaction.chosen = !reaction.chosen;
                    reaction.count += if reaction.chosen { 1 } else { -1 };
                    message.reactions.retain(|r| r.count > 0);
                } else {
                    message.reactions.push(model::Reaction {
                        emoji,
                        count: 1,
                        chosen: true,
                    });
                }
                let reactions = message.reactions.clone();
                for ((owner, _), message) in &mut demo.sent {
                    if *owner == chat && message.id == id {
                        message.reactions = reactions.clone();
                    }
                }
                reactions
            }
        };
        Ok(api::Response::Reactions {
            account: key.into(),
            chat: target.into(),
            message: id,
            reactions: reactions.into_iter().map(Into::into).collect(),
        })
    }

    pub async fn edit_message(
        &self,
        key: &str,
        chat: impl Into<model::Conversation>,
        id: i32,
        body: api::FormattedText,
    ) -> Result<api::Response> {
        let target = chat.into();
        let chat = target.chat;
        let body: model::FormattedText = body.try_into()?;
        ensure!(
            id > 0 && !body.text.trim().is_empty(),
            "Введите текст сообщения"
        );
        let session = self.authorized(key).await?;
        let original = self.message(key, target, id).await?;
        ensure!(
            original.can_edit && !original.ephemeral,
            "Это сообщение нельзя изменить"
        );
        match &session.backend {
            Backend::Telegram(client) => client.edit_text(chat, id, body).await?,
            Backend::Demo(demo) => {
                let mut demo = demo.lock().await;
                let message = demo
                    .history
                    .get_mut(&chat)
                    .and_then(|history| history.get_mut(&id))
                    .context("Сообщение больше недоступно")?;
                ensure!(
                    message.can_edit && !message.ephemeral && message.topic == target.topic,
                    "Это сообщение нельзя изменить"
                );
                message.text = body.text;
                message.styles = body.spans;
                message.links.clear();
                message.edited = true;
                let updated = message.clone();
                for ((owner, _), message) in &mut demo.sent {
                    if *owner == chat && message.id == id {
                        *message = updated.clone();
                    }
                }
            }
        }
        Ok(api::Response::Edited {
            account: key.into(),
            chat: target.into(),
            message: self.project_message(
                key,
                &session,
                target,
                self.message(key, target, id).await?,
                self.media.next_epoch(),
            ),
        })
    }

    pub async fn delete_message(
        &self,
        key: &str,
        chat: impl Into<model::Conversation>,
        id: i32,
    ) -> Result<api::Response> {
        let target = chat.into();
        let chat = target.chat;
        ensure!(id > 0, "Некорректное сообщение");
        let session = self.check_target(key, target, false).await?;
        // The Telegram core re-fetches the source and checks current rights;
        // an already deleted message is an idempotent success.
        match &session.backend {
            Backend::Telegram(client) => {
                if let Some(message) = client
                    .history_around(chat, id)
                    .await?
                    .0
                    .into_iter()
                    .find(|message| message.id == id)
                {
                    let actual = if target.topic.is_some() {
                        message.topic.or(Some(model::GENERAL_TOPIC))
                    } else {
                        message.topic
                    };
                    ensure!(actual == target.topic, "Сообщение относится к другой теме");
                }
                client.delete_message(chat, id).await?;
            }
            Backend::Demo(demo) => {
                let mut demo = demo.lock().await;
                if !demo.deleted.contains(&(target, id)) {
                    let message = demo
                        .history
                        .get(&chat)
                        .and_then(|history| history.get(&id))
                        .context("Сообщение больше недоступно")?;
                    ensure!(
                        message.can_delete && message.topic == target.topic,
                        "Это сообщение нельзя удалить"
                    );
                    demo.history.get_mut(&chat).unwrap().remove(&id);
                    demo.attachments.remove(&id);
                    demo.deleted.insert((target, id));
                }
            }
        }
        self.media.clear_target(key, target, Some(id));
        self.playback.clear_target(
            &crate::uploads::Owner {
                account: key.into(),
                target,
            },
            Some(id),
        );
        Ok(api::Response::Deleted {
            account: key.into(),
            chat: target.into(),
            message: id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn forwarding_rechecks_source_and_destination_and_keeps_ids_bytes_and_account_scope() {
        let service = Service::new(true);
        service.connect("demo").await.unwrap();
        service.connect("demo-work").await.unwrap();
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), b"Synthetic immutable forwarding bytes").unwrap();
        let owner = service.upload_owner("demo", 1).await.unwrap();
        let upload = service
            .uploads
            .begin(owner, "source".into())
            .unwrap()
            .load(vec![file.path().to_owned()], api::UploadKind::File)
            .await
            .unwrap();
        let body = api::Submission {
            text: "Synthetic original".into(),
            spans: vec![],
            nonces: vec!["650".into()],
            uploads: vec![upload[0].token.clone()],
            reply_to: None,
        };
        let api::Response::Sent { messages, .. } = service.send("demo", 1, body).await.unwrap()
        else {
            panic!()
        };
        let id = messages[0].id;
        let api::Response::Forwarded {
            message: first,
            source,
            destination,
            nonce,
            ..
        } = service
            .forward_message("demo", 1, id, 2, "651".into())
            .await
            .unwrap()
        else {
            panic!()
        };
        assert!(first.forwarded && !first.can_edit);
        assert_eq!(
            (
                source.chat.as_str(),
                destination.chat.as_str(),
                nonce.as_str()
            ),
            ("1", "2", "651")
        );
        assert_eq!(first.text, messages[0].text);
        assert!(first.attachment.is_some());
        service.demo_disconnect("demo").await.unwrap();
        service.connect("demo").await.unwrap();
        let api::Response::Forwarded { message: retry, .. } = service
            .forward_message("demo", 1, id, 2, "651".into())
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(first.id, retry.id);
        assert!(
            service
                .forward_message("demo-work", 1, id, 2, "651".into())
                .await
                .is_err()
        );
        assert!(
            service
                .forward_message("demo", 2, id, 1, "652".into())
                .await
                .is_err()
        );
        assert!(
            service
                .forward_message("demo", 2, first.id, 2, "651".into())
                .await
                .is_err()
        ); // nonce cannot be rebound
        for nonce in ["0", "01", "9223372036854775808"] {
            assert!(
                service
                    .forward_message("demo", 1, id, 2, nonce.into())
                    .await
                    .is_err()
            );
        }
        for chat in demo::chats()
            .into_iter()
            .filter(|c| !c.can_write || c.forum)
        {
            assert!(
                service
                    .forward_message("demo", 1, id, chat.id, "652".into())
                    .await
                    .is_err()
            );
        }
        let saved = file.path().with_extension("forwarded");
        service
            .save("demo", 2, first.id, saved.clone())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(&saved).unwrap(),
            b"Synthetic immutable forwarding bytes"
        );
        std::fs::remove_file(saved).unwrap();
        for nonce in 700..734 {
            service
                .forward_message("demo", 1, id, 2, nonce.to_string())
                .await
                .unwrap();
        }
        let session = service.authorized("demo").await.unwrap();
        let Backend::Demo(demo) = &session.backend else {
            panic!()
        };
        {
            let demo = demo.lock().await;
            assert!(demo.attachments.len() <= 32);
            assert!(demo.history[&1][&id].attachment.is_none());
            assert!(demo.sent[&(1, 650)].attachment.is_none());
        }
        for ephemeral in [true, false] {
            {
                let mut demo = demo.lock().await;
                let message = demo.history.get_mut(&1).unwrap().get_mut(&id).unwrap();
                message.ephemeral = ephemeral;
                message.can_forward = ephemeral;
            }
            assert!(
                service
                    .forward_message("demo", 1, id, 2, "651".into())
                    .await
                    .is_err()
            );
        }
    }

    #[tokio::test]
    async fn pin_and_emoji_reactions_are_scoped_serialized_and_preserve_retry_metadata() {
        let service = Service::new(true);
        service.connect("demo").await.unwrap();
        service.connect("demo-work").await.unwrap();
        let submission = api::Submission {
            text: "Synthetic metadata".into(),
            spans: vec![],
            nonces: vec!["998".into()],
            uploads: vec![],
            reply_to: None,
        };
        let api::Response::Sent { messages, .. } =
            service.send("demo", 1, submission.clone()).await.unwrap()
        else {
            panic!()
        };
        let id = messages[0].id;
        for _ in 0..2 {
            service
                .set_message_pinned("demo", 1, id, true)
                .await
                .unwrap();
        }
        let (a, b, c) = tokio::join!(
            service.toggle_reaction("demo", 1, id, "👍".into()),
            service.toggle_reaction("demo", 1, id, "👍".into()),
            service.toggle_reaction("demo", 1, id, "👍".into())
        );
        for result in [a, b, c] {
            assert!(result.is_ok());
        }
        let api::Response::Sent { messages, .. } =
            service.send("demo", 1, submission).await.unwrap()
        else {
            panic!()
        };
        assert!(messages[0].pinned);
        assert_eq!(
            messages[0].reactions,
            vec![api::Reaction {
                emoji: "👍".into(),
                count: 1,
                chosen: true
            }]
        );
        assert!(
            service
                .set_message_pinned("demo-work", 1, id, false)
                .await
                .is_err()
        );
        assert!(
            service
                .toggle_reaction("demo", 2, id, "👍".into())
                .await
                .is_err()
        );
        assert!(
            service
                .toggle_reaction("demo", 1, id, "not-an-offered-reaction".into())
                .await
                .is_err()
        );
        let session = service.authorized("demo").await.unwrap();
        let Backend::Demo(demo) = &session.backend else {
            panic!()
        };
        {
            let mut demo = demo.lock().await;
            let message = demo.history.get_mut(&1).unwrap().get_mut(&id).unwrap();
            message.reactions.push(model::Reaction {
                emoji: "🙂".into(),
                count: 2,
                chosen: false,
            });
        }
        let api::Response::Reactions { reactions, .. } = service
            .toggle_reaction("demo", 1, id, "🙂".into())
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(
            reactions[1],
            api::Reaction {
                emoji: "🙂".into(),
                count: 3,
                chosen: true
            }
        );
        for ephemeral in [true, false] {
            {
                let mut demo = demo.lock().await;
                let message = demo.history.get_mut(&1).unwrap().get_mut(&id).unwrap();
                message.ephemeral = ephemeral;
                message.can_reply = ephemeral;
            }
            assert!(
                service
                    .set_message_pinned("demo", 1, id, false)
                    .await
                    .is_err()
            );
            assert!(
                service
                    .toggle_reaction("demo", 1, id, "👍".into())
                    .await
                    .is_err()
            );
        }
    }

    #[tokio::test]
    async fn formatted_edits_preserve_unicode_spoilers_and_retry_state() {
        let service = Service::new(true);
        service.connect("demo").await.unwrap();
        service.connect("demo-work").await.unwrap();
        let original = api::Submission {
            text: "Synthetic original".into(),
            spans: vec![],
            nonces: vec!["881".into()],
            uploads: vec![],
            reply_to: None,
        };
        let api::Response::Sent { messages, .. } =
            service.send("demo", 1, original.clone()).await.unwrap()
        else {
            panic!()
        };
        let id = messages[0].id;
        let body = api::FormattedText {
            text: "😀Привет SECRET".into(),
            spans: vec![
                api::TextSpan {
                    start: 2,
                    end: 8,
                    style: model::TextStyle::Bold.into(),
                },
                api::TextSpan {
                    start: 9,
                    end: 15,
                    style: model::TextStyle::Spoiler.into(),
                },
            ],
        };
        assert!(
            service
                .edit_message("demo-work", 1, id, body.clone())
                .await
                .is_err()
        );
        assert!(
            service
                .edit_message("demo", 2, id, body.clone())
                .await
                .is_err()
        );
        let api::Response::Edited { message, .. } = service
            .edit_message("demo", 1, id, body.clone())
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(message.text, body.text);
        assert_eq!(message.summary, "😀Привет ▰▰▰");
        assert_eq!(message.spans, body.spans);
        assert!(message.edited);
        service.edit_message("demo", 1, id, body).await.unwrap();
        let api::Response::Sent {
            messages: repeated, ..
        } = service.send("demo", 1, original).await.unwrap()
        else {
            panic!()
        };
        assert_eq!(repeated[0].id, id);
        assert_eq!(repeated[0].text, message.text);
        assert_eq!(repeated[0].spans, message.spans);
        let session = service.authorized("demo").await.unwrap();
        let Backend::Demo(demo) = &session.backend else {
            panic!()
        };
        demo.lock()
            .await
            .history
            .get_mut(&1)
            .unwrap()
            .get_mut(&id)
            .unwrap()
            .can_edit = false;
        assert!(
            service
                .edit_message(
                    "demo",
                    1,
                    id,
                    api::FormattedText {
                        text: "permission changed".into(),
                        spans: vec![]
                    }
                )
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn deletion_rechecks_permissions_and_stays_in_its_account_and_chat() {
        let service = Service::new(true);
        service.connect("demo").await.unwrap();
        service.connect("demo-work").await.unwrap();
        // Synthetic incoming message from a chat without deletion rights.
        let session = service.authorized("demo").await.unwrap();
        let Backend::Demo(demo) = &session.backend else {
            panic!()
        };
        let id = {
            let demo = demo.lock().await;
            demo.history[&1]
                .values()
                .find(|m| !m.can_delete)
                .unwrap()
                .id
        };
        assert!(service.delete_message("demo", 1, id).await.is_err());
        let api::Response::Sent { messages, .. } = service
            .send(
                "demo",
                1,
                api::Submission {
                    text: "Synthetic removable message".into(),
                    spans: Vec::new(),
                    nonces: vec!["620".into()],
                    uploads: vec![],
                    reply_to: None,
                },
            )
            .await
            .unwrap()
        else {
            panic!()
        };
        let sent = messages[0].id;
        assert!(service.delete_message("demo-work", 1, sent).await.is_err());
        assert!(service.delete_message("demo", 2, sent).await.is_err());
        // Rights may change while the confirmation is open.
        demo.lock()
            .await
            .history
            .get_mut(&1)
            .unwrap()
            .get_mut(&sent)
            .unwrap()
            .can_delete = false;
        assert!(service.delete_message("demo", 1, sent).await.is_err());
        demo.lock()
            .await
            .history
            .get_mut(&1)
            .unwrap()
            .get_mut(&sent)
            .unwrap()
            .can_delete = true;
        // A large send can hold this lock; deletion must remain responsive.
        let upload = session.send.lock().await;
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            service.delete_message("demo", 1, sent),
        )
        .await
        .unwrap()
        .unwrap();
        drop(upload);
        assert!(service.message("demo", 1, sent).await.is_err());
        service.delete_message("demo", 1, sent).await.unwrap();
    }

    #[tokio::test]
    async fn reply_is_validated_in_the_source_conversation() {
        let service = Service::new(true);
        service.connect("demo").await.unwrap();
        let session = service.authorized("demo").await.unwrap();
        let Backend::Demo(demo) = &session.backend else {
            panic!()
        };
        let id = demo.lock().await.history[&1]
            .keys()
            .next()
            .copied()
            .unwrap();
        let submission = api::Submission {
            text: "Synthetic reply".into(),
            spans: Vec::new(),
            nonces: vec!["621".into()],
            uploads: vec![],
            reply_to: Some(id),
        };
        let api::Response::Sent { messages, .. } =
            service.send("demo", 1, submission.clone()).await.unwrap()
        else {
            panic!()
        };
        assert_eq!(messages[0].reply_to, Some(id));
        demo.lock()
            .await
            .history
            .get_mut(&1)
            .unwrap()
            .get_mut(&id)
            .unwrap()
            .can_reply = false;
        let api::Response::Sent {
            messages: repeated, ..
        } = service.send("demo", 1, submission.clone()).await.unwrap()
        else {
            panic!()
        };
        assert_eq!(repeated[0].id, messages[0].id);
        assert!(
            service
                .send(
                    "demo",
                    1,
                    api::Submission {
                        spans: Vec::new(),
                        nonces: vec!["622".into()],
                        ..submission
                    }
                )
                .await
                .is_err()
        );
    }
}
