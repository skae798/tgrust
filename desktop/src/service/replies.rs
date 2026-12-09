use super::*;

impl Service {
    pub async fn demo_replies(&self, key: &str) -> Result<api::Response> {
        ensure!(self.demo, "Сценарий доступен только в деморежиме");
        let session = self.authorized(key).await?;
        let Backend::Demo(demo) = &session.backend else {
            anyhow::bail!("Нет деморежима")
        };
        let mut template = demo::history(1)
            .into_iter()
            .find(|m| {
                m.attachment.is_none() && m.poll.is_none() && m.sticker.is_none() && !m.ephemeral
            })
            .context("Нет демошаблона")?;
        template.outgoing = false;
        template.self_authored = false;
        template.sender = "Synthetic <b>author</b>".into();
        template.reply_to = None;
        template.reply_preview = None;
        template.styles.clear();
        template.links.clear();
        template.reactions.clear();
        template.can_delete = true;
        let mut history = BTreeMap::new();
        // Disjoint from baseline IDs; distant targets exercise actual IPC after local navigation.
        for id in 4001..=5360 {
            let mut message = template.clone();
            message.id = id;
            message.text = format!("Synthetic reply context {id}");
            history.insert(id, message);
        }
        let original = history.get_mut(&5020).unwrap();
        original.text = "<b>Synthetic original 5020</b> · secret".into();
        original.styles = vec![model::TextSpan {
            range: original.text.len() - 6..original.text.len(),
            style: model::TextStyle::Spoiler,
        }];
        for (id, reply) in [
            (5021, 5020),
            (5340, 5020),
            (5341, 59999),
            (5342, 5023),
            (5346, 5121),
            (5347, 4020),
            (5348, 4500),
        ] {
            let message = history.get_mut(&id).unwrap();
            message.reply_to = Some(reply);
            message.text = format!("Synthetic reply source {id}");
        }
        history.get_mut(&5023).unwrap().ephemeral = true;
        let quote = history.get_mut(&5344).unwrap();
        quote.reply_preview = Some(model::ReplyPreview {
            sender: None,
            text: "<script>Synthetic unlinked quote</script>".into(),
            self_authored: false,
        });
        let photo = demo::history(1)
            .into_iter()
            .find(|m| m.photo_preview && !m.ephemeral)
            .context("Нет демофото")?;
        for id in 5120..=5122 {
            let mut message = photo.clone();
            message.id = id;
            message.text = format!("Synthetic reply album {id}");
            message.album = Some(9000000000000000999);
            message.reply_to = None;
            message.reply_preview = None;
            message.styles.clear();
            message.links.clear();
            message.thumbnail = Some(model::AttachmentThumbnail::Photo(i64::from(id)));
            history.insert(id, message);
        }
        for id in [5021, 5340, 5341, 5342, 5346, 5347, 5348] {
            let quote = history
                .get(&id)
                .and_then(|message| message.reply_to)
                .and_then(|reply| history.get(&reply))
                .filter(|original| !original.ephemeral)
                .map(model::Message::reply_preview);
            history.get_mut(&id).unwrap().reply_preview = quote;
        }
        let mut forum = BTreeMap::new();
        for (id, topic, reply) in [
            (10, 1, None),
            (50, 200, None),
            (100, 100, None),
            (101, 100, Some(50)),
            (102, 100, Some(10)),
        ] {
            let mut message = template.clone();
            message.id = id + 10000;
            message.topic = Some(topic);
            message.reply_to = reply.map(|id| id + 10000);
            message.text = format!("Synthetic forum reply {id}");
            forum.insert(message.id, message);
        }
        let mut demo = demo.lock().await;
        for (chat, messages) in [(1, history), (demo::FORUM_CHAT, forum)] {
            demo.history.insert(chat, messages);
            demo.attachments.retain(|_, (owner, _)| *owner != chat);
            demo.sent.retain(|(owner, _), _| *owner != chat);
            demo.deleted.retain(|(owner, _)| owner.chat != chat);
            demo.unread_marks.insert(chat, false);
            demo.reads.advance(chat);
        }
        demo.read_cursors.insert(1_i64.into(), 5360);
        for (topic, cursor) in [(1, 10), (100, 102), (200, 50)] {
            demo.read_cursors.insert(
                model::Conversation {
                    chat: demo::FORUM_CHAT,
                    topic: Some(topic),
                },
                cursor + 10000,
            );
        }
        Ok(api::Response::Done)
    }
    pub async fn resolve_reply(
        &self,
        key: &str,
        source: model::Conversation,
        id: i32,
        reply: i32,
    ) -> Result<api::Response> {
        ensure!(id > 0 && reply > 0, "Некорректное сообщение");
        let message = self.message(key, source, id).await?;
        ensure!(
            message.reply_to == Some(reply),
            "Цитата изменилась. Обновите историю"
        );
        let session = self.authorized(key).await?;
        let original = match &session.backend {
            Backend::Telegram(client) => client
                .history_around(source.chat, reply)
                .await?
                .0
                .into_iter()
                .find(|item| item.id == reply),
            Backend::Demo(demo) => demo
                .lock()
                .await
                .history
                .get(&source.chat)
                .and_then(|history| history.get(&reply))
                .cloned(),
        }
        .context("Исходное сообщение больше недоступно")?;
        let destination = model::Conversation {
            chat: source.chat,
            topic: original
                .topic
                .or(source.topic.map(|_| model::GENERAL_TOPIC)),
        };
        self.check_target(key, destination, false).await?;
        scoped_message(original, destination)?;
        Ok(api::Response::ReplyTarget {
            account: key.into(),
            source: source.into(),
            message: id,
            reply,
            destination: destination.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    async fn fixture() -> Service {
        let service = Service::new(true);
        service.connect("demo").await.unwrap();
        service.connect("demo-work").await.unwrap();
        service.demo_replies("demo").await.unwrap();
        service
    }
    #[tokio::test]
    async fn reply_resolution_rechecks_the_source_and_around_windows_do_not_acknowledge_history() {
        assert!(Service::new(false).demo_replies("unused").await.is_err());
        let service = fixture().await;
        let session = service.authorized("demo").await.unwrap();
        let Backend::Demo(demo) = &session.backend else {
            panic!()
        };
        let revision = {
            let mut demo = demo.lock().await;
            demo.read_cursors.insert(1_i64.into(), 5);
            demo.unread_marks.insert(1, true);
            demo.reads.revision(1)
        };
        let api::Response::ReplyTarget {
            account,
            source,
            message,
            reply,
            destination,
        } = service
            .resolve_reply("demo", 1_i64.into(), 5340, 5020)
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(account, "demo");
        assert_eq!(source.chat, "1");
        assert_eq!(message, 5340);
        assert_eq!(reply, 5020);
        assert_eq!(destination.chat, "1");
        assert!(destination.topic.is_none());
        let api::Response::HistoryWindow {
            messages,
            has_older,
            has_newer,
            anchor,
            read,
            ..
        } = service
            .history_window(
                "demo",
                1_i64.into(),
                api::WindowQuery::Around { message: 5020 },
            )
            .await
            .unwrap()
        else {
            panic!()
        };
        assert!(messages.iter().any(|m| m.id == 5020));
        assert!(has_older && has_newer);
        assert!(anchor.is_none());
        assert_eq!(read.cursor, 5);
        assert!(read.marked);
        assert_eq!(read.revision, revision.to_string());
        let api::Response::ReplyTarget { destination, .. } = service
            .resolve_reply("demo", 1_i64.into(), 5342, 5023)
            .await
            .unwrap()
        else {
            panic!()
        };
        let api::Response::HistoryWindow { messages, .. } = service
            .history_window(
                "demo",
                destination.try_into().unwrap(),
                api::WindowQuery::Around { message: 5023 },
            )
            .await
            .unwrap()
        else {
            panic!()
        };
        let timed = messages.iter().find(|message| message.id == 5023).unwrap();
        assert!(timed.ephemeral);
        assert!(
            !timed.photo
                && timed.playback.is_none()
                && timed.audio.is_none()
                && timed.dimensions.is_none()
                && timed.thumbnail.is_none()
        );
        for (key, chat, id, reply) in [
            ("demo-work", 1, 5340, 5020),
            ("demo", 5, 5340, 5020),
            ("demo", 1, 5340, 21),
            ("demo", 1, 5341, 59999),
            ("demo", 1, 5344, 5020),
        ] {
            assert!(
                service
                    .resolve_reply(key, chat.into(), id, reply)
                    .await
                    .is_err()
            );
        }
        for id in [0, -1, 59999] {
            assert!(
                service
                    .history_window(
                        "demo",
                        1_i64.into(),
                        api::WindowQuery::Around { message: id }
                    )
                    .await
                    .is_err()
            );
        }
        demo.lock()
            .await
            .history
            .get_mut(&1)
            .unwrap()
            .get_mut(&5340)
            .unwrap()
            .reply_to = Some(21);
        assert!(
            service
                .resolve_reply("demo", 1_i64.into(), 5340, 5020)
                .await
                .is_err()
        );
        demo.lock().await.history.get_mut(&1).unwrap().remove(&5020);
        assert!(
            service
                .history_window(
                    "demo",
                    1_i64.into(),
                    api::WindowQuery::Around { message: 5020 }
                )
                .await
                .is_err()
        );
    }
    #[tokio::test]
    async fn forum_replies_resolve_the_actual_topic_and_never_mix_it_with_general() {
        let service = fixture().await;
        let topic = |id| model::Conversation {
            chat: demo::FORUM_CHAT,
            topic: Some(id),
        };
        for (source, reply, target) in [(101, 50, 200), (102, 10, model::GENERAL_TOPIC)] {
            let api::Response::ReplyTarget { destination, .. } = service
                .resolve_reply("demo", topic(100), source + 10000, reply + 10000)
                .await
                .unwrap()
            else {
                panic!()
            };
            assert_eq!(destination.topic, Some(target));
            let api::Response::HistoryWindow {
                messages,
                topic_state,
                ..
            } = service
                .history_window(
                    "demo",
                    topic(target),
                    api::WindowQuery::Around {
                        message: reply + 10000,
                    },
                )
                .await
                .unwrap()
            else {
                panic!()
            };
            assert!(messages.iter().any(|m| m.id == reply + 10000));
            assert!(messages.iter().all(|m| m.topic == Some(target)));
            assert_eq!(topic_state.unwrap().id, target);
            assert!(
                service
                    .history_window(
                        "demo",
                        topic(100),
                        api::WindowQuery::Around {
                            message: reply + 10000
                        }
                    )
                    .await
                    .is_err()
            );
        }
        assert!(
            service
                .resolve_reply("demo", topic(200), 10101, 10050)
                .await
                .is_err()
        );
        assert!(
            service
                .resolve_reply("demo", demo::FORUM_CHAT.into(), 10101, 10050)
                .await
                .is_err()
        );
    }
}
