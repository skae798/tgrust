use super::*;
use crate::media::{Owner, Role};

#[cfg(test)]
mod spoiler_tests;
impl Service {
    pub async fn reveal_media(
        &self,
        key: &str,
        target: model::Conversation,
        id: i32,
        reference: &str,
    ) -> Result<api::Response> {
        let session = self.authorized(key).await?;
        let registered = self.media.source(key, session.connection, reference)?;
        let owner = Owner {
            account: key.into(),
            connection: session.connection,
            target,
            message: Some(id),
            role: Role::Concealed,
        };
        ensure!(
            registered.owner == owner,
            "Спойлер принадлежит другому сообщению"
        );
        let message = self.message(key, target, id).await?;
        let source = concealed_source(&message, target.chat);
        if source != Some(registered.image)
            || message
                .thumbnail
                .is_some_and(|media| Some(media) != message.media_spoiler)
        {
            self.media.revoke_spoiler(&owner, reference);
            anyhow::bail!("Вложение изменилось. Обновите историю");
        }
        let thumbnail = message
            .thumbnail
            .map(|media| model::ChatImage::attachment(target.chat, id, media));
        let thumbnail = self
            .media
            .reveal(&owner, reference, registered.image, thumbnail)?;
        Ok(api::Response::MediaRevealed {
            account: key.into(),
            chat: target.into(),
            message: id,
            reference: reference.into(),
            thumbnail,
        })
    }
    pub async fn photo_for_copy(
        &self,
        key: &str,
        target: model::Conversation,
        id: i32,
        token: &str,
    ) -> Result<Owner> {
        let message = self.message(key, target, id).await?;
        ensure!(
            !message.ephemeral && message.photo_preview,
            "Копирование фото недоступно"
        );
        let session = self.authorized(key).await?;
        let owner = Owner {
            account: key.into(),
            connection: session.connection,
            target,
            message: Some(id),
            role: Role::Preview,
        };
        self.media.preview(&owner, token)?;
        Ok(owner)
    }
    pub(super) fn project_message(
        &self,
        key: &str,
        session: &Session,
        target: model::Conversation,
        mut message: model::Message,
        epoch: u64,
    ) -> api::Message {
        if message.self_authored
            && let Some(profile) = session
                .own_identity
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
        {
            message.sender = profile.details.display_name();
            message.sender_avatar = profile.avatar;
        }
        let owner = |role| Owner {
            account: key.into(),
            connection: session.connection,
            target,
            message: Some(message.id),
            role,
        };
        let project = |role, source| {
            self.media
                .project(owner(role), source, session.stop.subscribe(), epoch)
                .ok()
                .flatten()
        };
        let avatar = project(
            Role::Sender,
            message.sender_avatar.map(model::ChatImage::Avatar),
        );
        let thumbnail = project(Role::Thumbnail, message.preview_image(target.chat));
        let source = concealed_source(&message, target.chat);
        let concealed_thumbnail = source.filter(|_| message.thumbnail == message.media_spoiler);
        let spoiler_token = self
            .media
            .project_spoiler(
                owner(Role::Concealed),
                source,
                concealed_thumbnail,
                session.stop.subscribe(),
                epoch,
            )
            .ok()
            .flatten();
        let revealed_thumbnail = spoiler_token.as_ref().and_then(|_| {
            self.media
                .revealed_thumbnail(&owner(Role::Concealed), concealed_thumbnail)
        });
        if message.ephemeral || !message.photo_preview {
            project(Role::Preview, None);
        }
        let mut view: api::Message = message.into();
        view.avatar = avatar;
        view.thumbnail = thumbnail;
        view.spoiler_token = spoiler_token;
        view.revealed_thumbnail = revealed_thumbnail;
        view
    }
    pub(super) fn project_chat(
        &self,
        key: &str,
        session: &Session,
        chat: model::Chat,
        epoch: u64,
    ) -> api::Chat {
        let project = |role, source| {
            self.media
                .project(
                    Owner {
                        account: key.into(),
                        connection: session.connection,
                        target: chat.id.into(),
                        message: if role == Role::ChatAvatar {
                            None
                        } else {
                            Some(chat.last_message_id)
                        },
                        role,
                    },
                    source,
                    session.stop.subscribe(),
                    epoch,
                )
                .ok()
                .flatten()
        };
        let avatar = project(Role::ChatAvatar, chat.avatar.map(model::ChatImage::Avatar));
        let thumbnail = project(Role::ChatPreview, chat.preview_image);
        let mut view: api::Chat = chat.into();
        view.avatar = avatar;
        view.thumbnail = thumbnail;
        view
    }
    pub async fn load_image(&self, key: &str, reference: &str) -> Result<api::Response> {
        let session = self.authorized(key).await?;
        let crate::media::Registered {
            image,
            owner,
            mut stopped,
            gate,
        } = self.media.source(key, session.connection, reference)?;
        ensure!(owner.role != Role::Concealed, "Сначала раскройте медиа");
        let _permit = self
            .image_slots
            .try_acquire()
            .context("Загрузка изображений занята")?;
        let work = async {
            let _source = gate.lock().await;
            // Re-resolve message content before fetching a delayed attachment thumbnail.
            if let Some(id) = owner.message.filter(|_| owner.role != Role::Sender) {
                let message = match &session.backend {
                    Backend::Telegram(client) => client
                        .history_around(owner.target.chat, id)
                        .await?
                        .0
                        .into_iter()
                        .find(|m| m.id == id),
                    Backend::Demo(demo) => demo
                        .lock()
                        .await
                        .history
                        .get(&owner.target.chat)
                        .and_then(|h| h.get(&id))
                        .cloned(),
                };
                let Some(message) = message else {
                    self.media.revoke(key, session.connection, reference);
                    anyhow::bail!("Сообщение больше недоступно");
                };
                // The aggregate dialog preview may show the last message from
                // any forum topic; history/revealed images keep exact topic scope.
                let message = if owner.role == Role::ChatPreview {
                    message
                } else {
                    scoped_message(message, owner.target)
                        .inspect_err(|_| self.media.revoke(key, session.connection, reference))?
                };
                let expected = if owner.role == Role::Revealed {
                    if concealed_source(&message, owner.target.chat) == Some(image)
                        && message.thumbnail.is_none()
                    {
                        anyhow::bail!("Миниатюра пока недоступна");
                    }
                    concealed_source(&message, owner.target.chat)
                        .filter(|_| message.thumbnail == message.media_spoiler)
                } else {
                    message.preview_image(owner.target.chat)
                };
                if expected != Some(image) {
                    self.media.revoke(key, session.connection, reference);
                    anyhow::bail!("Изображение сообщения изменилось");
                }
            }
            if self.media.copy_cached(key, session.connection, reference)? {
                return Ok(api::Response::ImageLoaded {
                    account: key.into(),
                    reference: reference.into(),
                });
            }
            let bytes = match &session.backend {
                Backend::Telegram(client) => client.chat_image(image).await?,
                Backend::Demo(demo) => {
                    let demo = demo.lock().await;
                    match image {
                        model::ChatImage::Avatar(avatar)
                            if demo
                                .own_photo
                                .as_ref()
                                .is_some_and(|(photo, _)| *photo == avatar) =>
                        {
                            demo.own_photo.as_ref().expect("matched photo").1.to_vec()
                        }
                        model::ChatImage::Attachment {
                            media: model::AttachmentThumbnail::Document(9999),
                            ..
                        } => include_bytes!("../../../data/demo-sticker.webp").to_vec(),
                        _ => include_bytes!("../../../data/demo-sticker.png").to_vec(),
                    }
                }
            };
            self.media
                .finish(key, session.connection, reference, bytes)?;
            Ok(api::Response::ImageLoaded {
                account: key.into(),
                reference: reference.into(),
            })
        };
        tokio::select! { biased; _ = stopped.wait_for(|stopped| *stopped) => anyhow::bail!("Соединение закрыто"), result = work => result }
    }
}

fn concealed_source(message: &model::Message, chat: i64) -> Option<model::ChatImage> {
    (!message.ephemeral)
        .then_some(message.media_spoiler)
        .flatten()
        .map(|media| model::ChatImage::attachment(chat, message.id, media))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn copying_an_opened_photo_rechecks_the_message_and_rejects_timers_or_deletion() {
        let service = Service::new(true);
        service.connect("demo").await.unwrap();
        service.connect("demo-work").await.unwrap();
        let photo = demo::history(1)
            .into_iter()
            .find(|m| m.photo_preview && !m.ephemeral)
            .unwrap();
        let api::Response::Preview { token } =
            service.preview("demo", 1_i64, photo.id).await.unwrap()
        else {
            panic!()
        };
        assert!(
            service
                .photo_for_copy("demo", 1_i64.into(), photo.id, &token)
                .await
                .is_ok()
        );
        assert!(
            service
                .photo_for_copy("demo-work", 1_i64.into(), photo.id, &token)
                .await
                .is_err()
        );
        let session = service.authorized("demo").await.unwrap();
        let Backend::Demo(demo) = &session.backend else {
            panic!()
        };
        demo.lock()
            .await
            .history
            .get_mut(&1)
            .unwrap()
            .get_mut(&photo.id)
            .unwrap()
            .ephemeral = true;
        assert!(
            service
                .photo_for_copy("demo", 1_i64.into(), photo.id, &token)
                .await
                .is_err()
        );
        demo.lock()
            .await
            .history
            .get_mut(&1)
            .unwrap()
            .remove(&photo.id);
        assert!(
            service
                .photo_for_copy("demo", 1_i64.into(), photo.id, &token)
                .await
                .is_err()
        );
    }
    #[tokio::test]
    async fn thumbnails_are_stamped_block_timed_spoilers_and_revoke_on_auth_or_deletion() {
        let service = Service::new(true);
        service.connect("demo").await.unwrap();
        let api::Response::Chats { chats, .. } = service.chats("demo").await.unwrap() else {
            panic!()
        };
        let avatar = chats.iter().find_map(|c| c.avatar.clone()).unwrap();
        assert!(service.load_image("demo-work", &avatar).await.is_err());
        service.load_image("demo", &avatar).await.unwrap();
        assert!(service.media.get(&avatar).is_some());
        let session = service.authorized("demo").await.unwrap();
        let Backend::Demo(demo) = &session.backend else {
            panic!()
        };
        let mut message = demo::history(5).remove(0);
        message.id = 99;
        message.can_delete = true;
        message.thumbnail = Some(model::AttachmentThumbnail::Photo(999));
        demo.lock()
            .await
            .history
            .get_mut(&5)
            .unwrap()
            .insert(99, message.clone());
        let projected = service.project_message(
            "demo",
            &session,
            5_i64.into(),
            message.clone(),
            service.media.next_epoch(),
        );
        let reference = projected.thumbnail.unwrap();
        service.load_image("demo", &reference).await.unwrap();
        assert!(service.media.get(&reference).is_some());
        demo.lock()
            .await
            .history
            .get_mut(&5)
            .unwrap()
            .get_mut(&99)
            .unwrap()
            .ephemeral = true;
        assert!(service.load_image("demo", &reference).await.is_err());
        assert!(service.media.get(&reference).is_none());
        message.ephemeral = true;
        assert!(
            service
                .project_message(
                    "demo",
                    &session,
                    5_i64.into(),
                    message.clone(),
                    service.media.next_epoch()
                )
                .thumbnail
                .is_none()
        );
        message.ephemeral = false;
        message.media_spoiler = message.thumbnail;
        assert!(
            service
                .project_message(
                    "demo",
                    &session,
                    5_i64.into(),
                    message.clone(),
                    service.media.next_epoch()
                )
                .thumbnail
                .is_none()
        );
        message.media_spoiler = None;
        demo.lock()
            .await
            .history
            .get_mut(&5)
            .unwrap()
            .insert(99, message.clone());
        let reference = service
            .project_message(
                "demo",
                &session,
                5_i64.into(),
                message,
                service.media.next_epoch(),
            )
            .thumbnail
            .unwrap();
        service.load_image("demo", &reference).await.unwrap();
        service.delete_message("demo", 5_i64, 99).await.unwrap();
        assert!(service.media.get(&reference).is_none());
        service.demo_disconnect("demo").await.unwrap();
        assert!(service.load_image("demo", &avatar).await.is_err());
        assert!(service.media.get(&avatar).is_none());
    }
}
