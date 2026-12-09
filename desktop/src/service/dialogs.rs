use super::*;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Tracking {
    pub(super) revision: u64,
    pub(super) ids: Vec<i64>,
}

#[derive(Clone, Default)]
pub(super) struct Settings {
    pinned: Option<bool>,
    archived: Option<bool>,
    muted: Option<bool>,
}

impl Demo {
    pub(super) fn dialog_chats(&self) -> Vec<model::Chat> {
        self.dialog_chats_with(None)
    }

    pub(super) fn chat_template(&self, id: i64) -> Option<model::Chat> {
        demo::chats()
            .into_iter()
            .find(|chat| chat.id == id)
            .or_else(|| self.extra_chats.get(&id).cloned())
    }

    pub(super) fn dialog_chats_with(&self, extra: Option<i64>) -> Vec<model::Chat> {
        let mut chats = demo::chats();
        if let Some(extra) = extra.and_then(|id| self.extra_chats.get(&id)) {
            chats.push(extra.clone());
        }
        for chat in &mut chats {
            chat.preview_image = self
                .history
                .get(&chat.id)
                .and_then(|h| h.last_key_value())
                .and_then(|(_, m)| m.preview_image(chat.id));
            chat.last_message_id = self
                .history
                .get(&chat.id)
                .and_then(|h| h.last_key_value())
                .map_or(0, |(id, _)| *id);
            chat.unread = self.dialog_unread(chat.id);
            chat.unread_mark = self.unread_marks.get(&chat.id).copied().unwrap_or(false);
            if let Some(settings) = self.dialog_settings.get(&chat.id) {
                if let Some(value) = settings.pinned {
                    chat.pinned = value;
                }
                if let Some(value) = settings.archived {
                    chat.archived = value;
                }
                if let Some(value) = settings.muted {
                    chat.muted = value;
                }
            }
        }
        // Stable global pin order is supplied by the server, not the activity time.
        chats.sort_by_key(|chat| {
            if chat.pinned {
                self.pinned_dialogs
                    .iter()
                    .position(|id| *id == chat.id)
                    .unwrap_or(usize::MAX)
            } else {
                usize::MAX
            }
        });
        chats
    }
}

impl Service {
    async fn dialog_snapshot(
        &self,
        key: &str,
        session: &Session,
        revision: u64,
        known: &[i64],
        extra: Option<i64>,
    ) -> Result<(api::DialogSnapshot, Vec<i64>)> {
        ensure!(!*session.stop.borrow(), "Соединение закрыто");
        let (chats, folders, read_versions) = match &session.backend {
            Backend::Telegram(client) => {
                // A receipt/marker can finish while the network list is in flight.
                let reads: HashMap<i64, u64> = known
                    .iter()
                    .map(|id| (*id, client.read_revision(*id)))
                    .collect();
                let (chats, folders) = tokio::join!(client.chats_with(extra), client.folders());
                (chats?, folders, reads)
            }
            Backend::Demo(demo) => {
                let demo = demo.lock().await;
                (
                    demo.dialog_chats_with(extra),
                    Ok(demo.folders.clone()),
                    demo.dialog_chats_with(extra)
                        .iter()
                        .map(|chat| (chat.id, demo.reads.revision(chat.id)))
                        .collect(),
                )
            }
        };
        ensure!(!*session.stop.borrow(), "Соединение закрыто");
        let (folders, folder_error) = match folders {
            Ok(folders) => (Some(folders.into_iter().map(Into::into).collect()), None),
            Err(error) => (None, Some(format!("Не удалось обновить папки. {error}"))),
        };
        let ids = chats.iter().map(|chat| chat.id).collect();
        let epoch = self.media.next_epoch();
        let mut ordered = chats.iter().collect::<Vec<_>>();
        model::order_chats(&mut ordered, None);
        let chats = ordered
            .into_iter()
            .map(|chat| {
                let read = read_versions.get(&chat.id).copied().unwrap_or_default();
                let mut view = self.project_chat(key, session, chat.clone(), epoch);
                view.read_revision = read.to_string();
                view
            })
            .collect();
        Ok((
            api::DialogSnapshot {
                revision: revision.to_string(),
                chats,
                folders,
                folder_error,
            },
            ids,
        ))
    }

    pub async fn dialogs(&self, key: &str, extra: Option<i64>) -> Result<api::Response> {
        let session = self.authorized(key).await?;
        let mut revision = session.dialogs.lock().await;
        let next = revision
            .revision
            .checked_add(1)
            .context("Слишком много обновлений списка")?;
        let (snapshot, ids) = self
            .dialog_snapshot(key, &session, next, &revision.ids, extra)
            .await?;
        revision.revision = next;
        revision.ids = ids;
        Ok(api::Response::Dialogs {
            account: key.into(),
            snapshot,
        })
    }

    pub async fn write_dialog(
        &self,
        key: &str,
        id: i64,
        change: api::DialogChange,
    ) -> Result<api::Response> {
        ensure!(id != 0, "Некорректный чат");
        if let api::DialogChange::Pinned {
            folder: Some(folder),
            ..
        } = &change
        {
            ensure!(*folder > 0, "Некорректная папка");
        }
        let session = self.authorized(key).await?;
        // Snapshot readers and settings writers share one account-owned queue.
        let mut revision = session.dialogs.lock().await;
        let next = revision
            .revision
            .checked_add(1)
            .context("Слишком много обновлений списка")?;
        ensure!(!*session.stop.borrow(), "Соединение закрыто");
        match &session.backend {
            Backend::Telegram(client) => {
                let chat = client
                    .chats_with(Some(id))
                    .await?
                    .into_iter()
                    .find(|chat| chat.id == id)
                    .context("Чат больше недоступен")?;
                match &change {
                    api::DialogChange::Pinned { pinned, folder } => {
                        if let Some(folder) = folder {
                            let target = client
                                .folders()
                                .await?
                                .into_iter()
                                .find(|item| item.id == *folder)
                                .context("Папка больше недоступна")?;
                            ensure!(
                                !pinned || target.contains(&chat),
                                "Чат больше не входит в папку"
                            );
                        }
                        client.set_chat_pinned(id, *pinned, *folder).await?;
                    }
                    api::DialogChange::Muted { muted } => {
                        ensure!(
                            !chat.saved_messages,
                            "Для Избранного эта настройка недоступна"
                        );
                        client.set_muted(id, *muted).await?;
                    }
                    api::DialogChange::Archived { archived } => {
                        ensure!(!chat.saved_messages, "Избранное нельзя переместить в архив");
                        client.set_archived(id, *archived).await?;
                    }
                }
            }
            Backend::Demo(demo) => {
                let mut demo = demo.lock().await;
                let chat = demo
                    .dialog_chats_with(Some(id))
                    .into_iter()
                    .find(|chat| chat.id == id)
                    .context("Чат больше недоступен")?;
                match &change {
                    api::DialogChange::Pinned {
                        pinned,
                        folder: Some(folder),
                    } => {
                        let folder = demo
                            .folders
                            .iter_mut()
                            .find(|item| item.id == *folder)
                            .context("Папка больше недоступна")?;
                        ensure!(
                            !pinned || folder.contains(&chat),
                            "Чат больше не входит в папку"
                        );
                        folder.pinned.retain(|item| *item != id);
                        if *pinned {
                            folder.pinned.insert(0, id);
                        }
                    }
                    api::DialogChange::Pinned {
                        pinned,
                        folder: None,
                    } => {
                        demo.dialog_settings.entry(id).or_default().pinned = Some(*pinned);
                        demo.pinned_dialogs.retain(|item| *item != id);
                        if *pinned {
                            demo.pinned_dialogs.insert(0, id);
                        }
                    }
                    api::DialogChange::Muted { muted } => {
                        ensure!(
                            !chat.saved_messages,
                            "Для Избранного эта настройка недоступна"
                        );
                        demo.dialog_settings.entry(id).or_default().muted = Some(*muted);
                    }
                    api::DialogChange::Archived { archived } => {
                        ensure!(!chat.saved_messages, "Избранное нельзя переместить в архив");
                        let settings = demo.dialog_settings.entry(id).or_default();
                        settings.archived = Some(*archived);
                        settings.pinned = Some(false);
                        demo.pinned_dialogs.retain(|item| *item != id);
                    }
                }
            }
        }
        let (snapshot, ids) = self
            .dialog_snapshot(key, &session, next, &revision.ids, Some(id))
            .await?;
        if matches!(
            change,
            api::DialogChange::Pinned {
                folder: Some(_),
                ..
            }
        ) {
            ensure!(
                snapshot.folders.is_some(),
                "Закрепление могло примениться. Обновите папки перед повтором"
            );
        }
        revision.revision = next;
        revision.ids = ids;
        Ok(api::Response::DialogChanged {
            account: key.into(),
            dialog: id.to_string(),
            change,
            snapshot,
        })
    }

    pub async fn demo_dialogs(&self, key: &str, replaced: bool) -> Result<api::Response> {
        ensure!(self.demo, "Сценарий доступен только в деморежиме");
        let session = self.authorized(key).await?;
        let _revision = session.dialogs.lock().await;
        let Backend::Demo(demo) = &session.backend else {
            anyhow::bail!("Нет деморежима")
        };
        let mut demo = demo.lock().await;
        if replaced {
            demo.folders.retain(|folder| folder.id != 2);
            if let Some(folder) = demo.folders.iter_mut().find(|folder| folder.id == 3) {
                folder.title = "Synthetic renamed folder".into();
            }
        } else {
            demo.folders = demo::folders();
            demo.folders.push(model::ChatFolder {
                id: 5,
                title: "<b>Synthetic rules</b>".into(),
                pinned: vec![5, 1],
                included: vec![3],
                excluded: vec![1],
                kinds: vec![model::ChatKind::Group, model::ChatKind::User],
                exclude_archived: true,
                exclude_muted: true,
                exclude_read: true,
            });
        }
        Ok(api::Response::Done)
    }
}
