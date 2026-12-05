use super::*;

impl Service {
    pub async fn edit_message(
        &self,
        key: &str,
        chat: i64,
        id: i32,
        body: api::FormattedText,
    ) -> Result<api::Response> {
        let body: model::FormattedText = body.try_into()?;
        ensure!(
            id > 0 && !body.text.trim().is_empty(),
            "Введите текст сообщения"
        );
        let session = self.authorized(key).await?;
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
                    message.can_edit && !message.ephemeral,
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
            chat: chat.to_string(),
            message: self.message(key, chat, id).await?.into(),
        })
    }

    pub async fn delete_message(&self, key: &str, chat: i64, id: i32) -> Result<api::Response> {
        ensure!(id > 0, "Некорректное сообщение");
        let session = self.authorized(key).await?;
        // The Telegram core re-fetches the source and checks current rights;
        // an already deleted message is an idempotent success.
        match &session.backend {
            Backend::Telegram(client) => client.delete_message(chat, id).await?,
            Backend::Demo(demo) => {
                let mut demo = demo.lock().await;
                if !demo.deleted.contains(&(chat, id)) {
                    let message = demo
                        .history
                        .get(&chat)
                        .and_then(|history| history.get(&id))
                        .context("Сообщение больше недоступно")?;
                    ensure!(message.can_delete, "Это сообщение нельзя удалить");
                    demo.history.get_mut(&chat).unwrap().remove(&id);
                    demo.attachments.remove(&id);
                    demo.deleted.insert((chat, id));
                }
            }
        }
        Ok(api::Response::Deleted {
            account: key.into(),
            chat: chat.to_string(),
            message: id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
