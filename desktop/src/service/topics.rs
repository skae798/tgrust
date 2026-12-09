use super::*;

impl Service {
    pub(super) async fn target_status(
        &self,
        key: &str,
        target: model::Conversation,
        writing: bool,
    ) -> Result<(Arc<Session>, Option<model::ForumTopic>)> {
        ensure!(
            target.chat != 0 && target.topic.is_none_or(|topic| topic > 0),
            "Некорректная беседа"
        );
        let session = self.authorized(key).await?;
        let chats = match &session.backend {
            Backend::Telegram(client) => client.chats_with(Some(target.chat)).await?,
            Backend::Demo(demo) => demo.lock().await.dialog_chats_with(Some(target.chat)),
        };
        let chat = chats
            .iter()
            .find(|chat| chat.id == target.chat)
            .context("Чат больше недоступен")?;
        ensure!(chat.forum == target.topic.is_some(), "Выберите тему форума");
        if writing {
            ensure!(chat.can_write, "Отправка в этот чат недоступна");
        }
        let mut metadata = None;
        if let Some(topic) = target.topic {
            let topic = match &session.backend {
                Backend::Telegram(client) => client.forum_topic(target.chat, topic).await?,
                Backend::Demo(demo) => demo
                    .lock()
                    .await
                    .forums
                    .entry(target.chat)
                    .or_insert_with(|| demo::ForumTopics::for_chat(target.chat))
                    .topic(topic)
                    .context("Тема больше недоступна")?,
            };
            if writing {
                ensure!(!topic.closed, "Тема закрыта");
            }
            metadata = Some(topic);
        }
        Ok((session, metadata))
    }

    pub(super) async fn check_target(
        &self,
        key: &str,
        target: model::Conversation,
        writing: bool,
    ) -> Result<Arc<Session>> {
        Ok(self.target_status(key, target, writing).await?.0)
    }

    pub async fn topics(
        &self,
        key: &str,
        forum: i64,
        cursor: Option<api::TopicCursor>,
    ) -> Result<api::Response> {
        let session = self.authorized(key).await?;
        if let Some(cursor) = cursor {
            ensure!(
                cursor.date >= 0 && cursor.message >= 0 && cursor.topic >= 0,
                "Некорректная страница тем"
            );
        }
        let offset = cursor.map(Into::into).unwrap_or_default();
        let page = match &session.backend {
            Backend::Telegram(client) => client.forum_topics(forum, offset).await?,
            Backend::Demo(demo) => {
                ensure!(
                    demo::chats()
                        .iter()
                        .any(|chat| chat.id == forum && chat.forum),
                    "Форум недоступен"
                );
                let mut demo = demo.lock().await;
                let mut page = demo
                    .forums
                    .entry(forum)
                    .or_insert_with(|| demo::ForumTopics::for_chat(forum))
                    .page(offset);
                if let Some(permissions) = demo.topic_permissions.get(&forum) {
                    page.permissions = Some(*permissions);
                }
                for topic in &mut page.topics {
                    topic.unread = demo
                        .read_view(model::Conversation {
                            chat: forum,
                            topic: Some(topic.id),
                        })?
                        .unread;
                }
                page
            }
        };
        Ok(api::Response::Topics {
            account: key.into(),
            forum: forum.to_string(),
            cursor,
            topics: page.topics.into_iter().map(Into::into).collect(),
            next: page.next.map(Into::into),
            permissions: page.permissions.map(Into::into),
        })
    }
    pub async fn write_topic(
        &self,
        key: &str,
        forum: i64,
        write: api::TopicWrite,
    ) -> Result<api::Response> {
        let command: model::ForumWrite = write.clone().try_into()?;
        let session = self.authorized(key).await?;
        let _writing = session.send.lock().await;
        let result = match &session.backend {
            Backend::Telegram(client) => client.write_forum_topic(forum, command).await?,
            Backend::Demo(demo) => {
                ensure!(
                    demo::chats()
                        .iter()
                        .any(|chat| chat.id == forum && chat.forum),
                    "Форум недоступен"
                );
                let mut demo = demo.lock().await;
                let permissions = demo.topic_permissions.get(&forum).copied().unwrap_or(
                    model::ForumPermissions {
                        create: true,
                        manage: true,
                        delete_messages: true,
                    },
                );
                match &command {
                    model::ForumWrite::Create { random_id, title } => {
                        ensure!(permissions.create, "Создание тем запрещено в этой группе");
                        ensure!(
                            demo.topic_creations.contains_key(&(forum, *random_id))
                                || demo.topic_creations.len() < 128,
                            "Достигнут лимит демотем"
                        );
                        if let Some(previous) = demo.topic_creations.get(&(forum, *random_id)) {
                            ensure!(
                                previous == title,
                                "Идентификатор создания относится к другой теме"
                            );
                        }
                        demo.topic_creations
                            .insert((forum, *random_id), title.clone());
                    }
                    model::ForumWrite::Change { original, change } => {
                        let current = demo
                            .forums
                            .entry(forum)
                            .or_insert_with(|| demo::ForumTopics::for_chat(forum))
                            .topic(original.id);
                        if let Some(current) = current {
                            ensure!(
                                permissions.allows(&current, change),
                                "У вас нет права менять эту тему"
                            );
                            if matches!(change, model::ForumTopicChange::Delete)
                                && !permissions.delete_messages
                            {
                                let messages: Vec<_> = demo
                                    .history
                                    .get(&forum)
                                    .into_iter()
                                    .flat_map(|history| history.values())
                                    .filter(|message| {
                                        message.topic == Some(current.id)
                                            && message.id != current.id
                                    })
                                    .collect();
                                ensure!(
                                    messages.len() <= 10
                                        && messages.iter().all(|message| message.outgoing),
                                    "Для удаления этой темы нужно право удалять сообщения участников"
                                );
                            }
                        }
                    }
                }
                let result = demo
                    .forums
                    .entry(forum)
                    .or_insert_with(|| demo::ForumTopics::for_chat(forum))
                    .write(command)?;
                if let model::ForumWriteResult::Deleted(id) = &result {
                    let removed: HashSet<_> = demo
                        .history
                        .entry(forum)
                        .or_default()
                        .values()
                        .filter(|message| message.topic == Some(*id))
                        .map(|message| message.id)
                        .collect();
                    demo.history
                        .get_mut(&forum)
                        .unwrap()
                        .retain(|id, _| !removed.contains(id));
                    for id in &removed {
                        demo.attachments.remove(id);
                    }
                    for ((chat, _), message) in &mut demo.sent {
                        if *chat == forum && removed.contains(&message.id) {
                            message.attachment = None;
                            message.photo_preview = false;
                        }
                    }
                }
                result
            }
        };
        if let model::ForumWriteResult::Deleted(topic) = &result {
            self.media.clear_target(
                key,
                model::Conversation {
                    chat: forum,
                    topic: Some(*topic),
                },
                None,
            );
            self.playback.clear_target(
                &crate::uploads::Owner {
                    account: key.into(),
                    target: model::Conversation {
                        chat: forum,
                        topic: Some(*topic),
                    },
                },
                None,
            );
        }
        Ok(api::Response::TopicWritten {
            account: key.into(),
            forum: forum.to_string(),
            write,
            result: result.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(topic: i32) -> model::Conversation {
        model::Conversation {
            chat: demo::FORUM_CHAT,
            topic: Some(topic),
        }
    }
    fn submission(nonce: &str) -> api::Submission {
        api::Submission {
            text: "Synthetic forum message".into(),
            spans: vec![],
            nonces: vec![nonce.into()],
            uploads: vec![],
            reply_to: None,
        }
    }
    fn sent(response: api::Response) -> api::Message {
        let api::Response::Sent { mut messages, .. } = response else {
            panic!()
        };
        assert_eq!(messages.len(), 1);
        messages.remove(0)
    }

    #[tokio::test]
    async fn explicit_topics_page_and_history_do_not_mix_with_general_or_bare_forums() {
        let service = Service::new(true);
        service.connect("demo").await.unwrap();
        let api::Response::Topics { topics, next, .. } = service
            .topics("demo", demo::FORUM_CHAT, None)
            .await
            .unwrap()
        else {
            panic!()
        };
        assert!(topics.iter().any(|t| t.id == model::GENERAL_TOPIC));
        let api::Response::Topics { topics: older, .. } = service
            .topics("demo", demo::FORUM_CHAT, next)
            .await
            .unwrap()
        else {
            panic!()
        };
        assert!(!older.is_empty());
        assert!(
            !older
                .iter()
                .any(|t| topics.iter().any(|first| t.id == first.id))
        );
        assert!(service.topics("demo", 1, None).await.is_err());
        assert!(
            service
                .history("demo", demo::FORUM_CHAT, None)
                .await
                .is_err()
        );
        assert!(
            service
                .history(
                    "demo",
                    model::Conversation {
                        chat: 1,
                        topic: Some(1)
                    },
                    None
                )
                .await
                .is_err()
        );
        let mut ids = HashSet::new();
        for id in [1, 100, 200, 300] {
            let api::Response::History {
                chat,
                messages,
                has_older,
                topic_state,
                ..
            } = service.history("demo", target(id), None).await.unwrap()
            else {
                panic!()
            };
            assert_eq!(chat.topic, Some(id));
            assert_eq!(topic_state.unwrap().id, id);
            assert!(!messages.is_empty());
            for message in &messages {
                assert_eq!(message.topic, Some(id));
                assert!(ids.insert(message.id));
            }
            if has_older {
                let api::Response::History {
                    messages: older, ..
                } = service
                    .history("demo", target(id), Some(messages[0].id))
                    .await
                    .unwrap()
                else {
                    panic!()
                };
                assert!(!older.is_empty());
                for message in older {
                    assert_eq!(message.topic, Some(id));
                    assert!(ids.insert(message.id));
                }
            }
        }
        assert!(
            service
                .send("demo", target(300), submission("10"))
                .await
                .is_err()
        );
        assert!(
            service
                .send("demo", target(999), submission("10"))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn topic_sends_replies_actions_forwarding_and_upload_capabilities_keep_their_owner() {
        let service = Service::new(true);
        service.connect("demo").await.unwrap();
        service.connect("demo-work").await.unwrap();
        let first = sent(
            service
                .send("demo", target(1), submission("71"))
                .await
                .unwrap(),
        );
        assert_eq!(first.topic, Some(1));
        assert_eq!(
            sent(
                service
                    .send("demo", target(1), submission("71"))
                    .await
                    .unwrap()
            )
            .id,
            first.id
        );
        assert!(
            service
                .send("demo", target(100), submission("71"))
                .await
                .is_err()
        );
        let mut reply = submission("72");
        reply.reply_to = Some(first.id);
        assert!(
            service
                .send("demo", target(100), reply.clone())
                .await
                .is_err()
        );
        assert_eq!(
            sent(service.send("demo", target(1), reply).await.unwrap()).topic,
            Some(1)
        );
        assert!(
            service
                .message("demo", target(100), first.id)
                .await
                .is_err()
        );
        assert!(
            service
                .edit_message(
                    "demo",
                    target(100),
                    first.id,
                    api::FormattedText {
                        text: "Wrong topic".into(),
                        spans: vec![]
                    }
                )
                .await
                .is_err()
        );
        assert!(
            service
                .delete_message("demo", target(100), first.id)
                .await
                .is_err()
        );
        let api::Response::Forwarded { message, .. } = service
            .forward_message("demo", target(1), first.id, target(100), "73".into())
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(message.topic, Some(100));
        assert!(
            service
                .forward_message("demo", target(1), first.id, target(200), "73".into())
                .await
                .is_err()
        );
        assert!(
            service
                .forward_message("demo", target(100), first.id, target(200), "74".into())
                .await
                .is_err()
        );
        assert!(
            service
                .forward_message("demo", target(1), first.id, target(300), "74".into())
                .await
                .is_err()
        );
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("synthetic.txt");
        std::fs::write(&original, b"Immutable topic bytes").unwrap();
        let owner = service.upload_owner("demo", target(100)).await.unwrap();
        let files = service
            .uploads
            .begin(owner.clone(), "topics".into())
            .unwrap()
            .load(vec![original], api::UploadKind::File)
            .await
            .unwrap();
        let mut file = submission("75");
        file.uploads = vec![files[0].token.clone()];
        assert!(
            service
                .send("demo", target(200), file.clone())
                .await
                .is_err()
        );
        assert!(
            service
                .send("demo-work", target(100), file.clone())
                .await
                .is_err()
        );
        let message = sent(
            service
                .send("demo", target(100), file.clone())
                .await
                .unwrap(),
        );
        let saved = dir.path().join("user-selected.txt");
        assert!(
            service
                .save("demo", target(200), message.id, saved.clone())
                .await
                .is_err()
        );
        assert!(!saved.exists());
        service
            .save("demo", target(100), message.id, saved.clone())
            .await
            .unwrap();
        assert_eq!(std::fs::read(saved).unwrap(), b"Immutable topic bytes");
        service.uploads.release(&owner, &file.uploads).unwrap();
        service
            .delete_message("demo", target(100), message.id)
            .await
            .unwrap();
        assert!(
            service
                .message("demo", target(100), message.id)
                .await
                .is_err()
        );
        assert!(service.message("demo", target(1), first.id).await.is_ok());
    }

    #[tokio::test]
    async fn current_topic_state_gates_sends_but_local_snapshot_cleanup_never_requires_a_topic() {
        let service = Service::new(true);
        service.connect("demo").await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("synthetic.txt");
        std::fs::write(&file, b"Synthetic").unwrap();
        let owner = service.upload_owner("demo", target(100)).await.unwrap();
        let files = service
            .uploads
            .begin(owner.clone(), "before-close".into())
            .unwrap()
            .load(vec![file], api::UploadKind::File)
            .await
            .unwrap();
        let session = service.authorized("demo").await.unwrap();
        let Backend::Demo(demo) = &session.backend else {
            panic!()
        };
        {
            let mut demo = demo.lock().await;
            let topics = demo.forums.get_mut(&demo::FORUM_CHAT).unwrap();
            let original = topics.topic(100).unwrap();
            topics
                .write(model::ForumWrite::Change {
                    original,
                    change: model::ForumTopicChange::Closed(true),
                })
                .unwrap();
        }
        let api::Response::History { topic_state, .. } =
            service.history("demo", target(100), None).await.unwrap()
        else {
            panic!()
        };
        assert!(topic_state.unwrap().closed);
        assert!(
            service
                .send("demo", target(100), submission("81"))
                .await
                .is_err()
        );
        {
            let mut demo = demo.lock().await;
            let topics = demo.forums.get_mut(&demo::FORUM_CHAT).unwrap();
            let original = topics.topic(100).unwrap();
            topics
                .write(model::ForumWrite::Change {
                    original,
                    change: model::ForumTopicChange::Delete,
                })
                .unwrap();
        }
        assert!(service.history("demo", target(100), None).await.is_err());
        assert!(service.upload_owner("demo", target(100)).await.is_err());
        let cleanup = service.local_upload_owner("demo", target(100)).unwrap();
        assert_eq!(cleanup, owner);
        service
            .uploads
            .release(&cleanup, &[files[0].token.clone()])
            .unwrap();
        assert!(
            service
                .uploads
                .get(&owner, &[files[0].token.clone()])
                .is_err()
        );
    }
}

#[cfg(test)]
mod write_tests;
