use super::*;
impl Service {
    pub async fn demo_albums(&self, key: &str, latest: bool) -> Result<api::Response> {
        ensure!(self.demo, "Сценарий доступен только в деморежиме");
        let session = self.authorized(key).await?;
        let Backend::Demo(demo) = &session.backend else {
            anyhow::bail!("Нет деморежима")
        };
        let photo = demo::history(1)
            .into_iter()
            .find(|m| m.photo_preview && !m.ephemeral)
            .context("Нет демофото")?;
        let text = demo::history(1)
            .into_iter()
            .find(|m| m.attachment.is_none() && !m.outgoing)
            .context("Нет демотекста")?;
        let mut history = BTreeMap::new();
        for id in 100..112 {
            let mut message = text.clone();
            message.id = id;
            message.text = format!("Synthetic context {id}");
            history.insert(id, message);
        }
        for count in 2..=10 {
            for index in 0..count {
                let mut message = photo.clone();
                message.id = count * 100 + index;
                message.outgoing = false;
                message.can_delete = true;
                message.album = Some(9_000_000_000_000_000_000 + i64::from(count));
                message.text = if index == 0 {
                    format!("Synthetic album {count} · <not markup>")
                } else if index + 1 == count {
                    format!("Last caption {count}")
                } else {
                    String::new()
                };
                message.styles.clear();
                message.links.clear();
                message.reply_to = None;
                message.reactions.clear();
                message.media_dimensions = Some(if index == 0 { (600, 1000) } else { (1600, 900) });
                message.thumbnail = Some(model::AttachmentThumbnail::Photo(i64::from(message.id)));
                if count == 3 && index == 1 {
                    message.media_spoiler = message.thumbnail;
                } else {
                    message.media_spoiler = None;
                }
                if count == 5 && index == 4 {
                    message.photo_preview = false;
                    message.attachment = Some("demo-h264.mp4".into());
                    message.thumbnail = Some(model::AttachmentThumbnail::Document(9999));
                    message.playback = Some(model::PlayableMedia::Video {
                        width: 320,
                        height: 180,
                        duration: Some(4),
                        size: include_bytes!("../../../data/demo-h264.mp4").len() as u64,
                    });
                }
                history.insert(message.id, message);
            }
            let mut message = text.clone();
            message.id = count * 100 + 99;
            message.text = format!("After album {count}");
            history.insert(message.id, message);
        }
        for id in 1100..1126 {
            let mut message = text.clone();
            message.id = id;
            message.text = format!("Synthetic later message {id}");
            history.insert(id, message);
        }
        let mut demo = demo.lock().await;
        demo.history.insert(5, history);
        demo.attachments.retain(|_, (chat, _)| *chat != 5);
        demo.sent.retain(|(chat, _), _| *chat != 5);
        demo.deleted.retain(|(target, _)| target.chat != 5);
        demo.next = demo.next.max(1300);
        demo.read_cursors
            .insert(5_i64.into(), if latest { 1125 } else { 111 });
        demo.unread_marks.insert(5, false);
        demo.reads.advance(5);
        Ok(api::Response::Done)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn synthetic_albums_keep_decimal_ids_metadata_and_a_partial_unread_tail() {
        assert!(
            Service::new(false)
                .demo_albums("unused", false)
                .await
                .is_err()
        );
        let service = Service::new(true);
        service.connect("demo").await.unwrap();
        service.demo_albums("demo", false).await.unwrap();
        let api::Response::HistoryWindow {
            messages,
            has_newer,
            anchor,
            ..
        } = service
            .history_window("demo", 5_i64.into(), api::WindowQuery::Open)
            .await
            .unwrap()
        else {
            panic!()
        };
        assert!(has_newer);
        assert_eq!(anchor, Some(111));
        let album: Vec<_> = messages
            .iter()
            .filter(|m| m.id >= 200 && m.id < 202)
            .collect();
        assert_eq!(album.len(), 2);
        assert_eq!(album[0].album.as_deref(), Some("9000000000000000002"));
        assert_eq!(album[0].dimensions, Some((600, 1000)));
        let hidden = messages.iter().find(|m| m.id == 301).unwrap();
        assert!(hidden.spoiler);
        assert!(hidden.thumbnail.is_none());
        let tail = messages.last().unwrap().id;
        let end = (tail / 100) * 100 + tail / 100 - 1;
        assert!(tail < end);
        let api::Response::HistoryWindow {
            messages: after, ..
        } = service
            .history_window(
                "demo",
                5_i64.into(),
                api::WindowQuery::After { after: tail },
            )
            .await
            .unwrap()
        else {
            panic!()
        };
        assert!(after.iter().any(|m| m.id == end));
    }
}
