use super::*;
use crate::model::{PlaybackSource, PollMedia, PollMediaRequest, PollMediaSlot};

#[cfg(test)]
pub(super) type SaveHook = Rc<dyn Fn(&PollMediaRequest, &str)>;

#[cfg(test)]
mod tests;

fn tag(request: &PollMediaRequest) -> String {
    let slot = match &request.slot {
        PollMediaSlot::Solution => "solution".to_owned(),
        PollMediaSlot::Choice(option) => format!(
            "choice-{}",
            option
                .iter()
                .take(16)
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        ),
    };
    let file = match request.file {
        AttachmentThumbnail::Photo(id) => format!("photo-{id}"),
        AttachmentThumbnail::Document(id) => format!("document-{id}"),
    };
    format!("poll-media-{}-{slot}-{file}", request.message)
}

fn demo_bytes(file: AttachmentThumbnail) -> Result<Vec<u8>> {
    match file {
        AttachmentThumbnail::Document(_) => {
            Ok(include_bytes!("../../data/demo-video.webm").to_vec())
        }
        AttachmentThumbnail::Photo(id) => {
            let mut pixels = image::RgbImage::new(96, 64);
            for (x, y, pixel) in pixels.enumerate_pixels_mut() {
                *pixel = image::Rgb([(id as u8).wrapping_add((x * 2) as u8), (y * 3) as u8, 120]);
            }
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgb8(pixels).write_to(&mut bytes, image::ImageFormat::Png)?;
            Ok(bytes.into_inner())
        }
    }
}

impl Ui {
    fn current_poll_media(&self, request: &PollMediaRequest) -> Option<PollMedia> {
        if self.conversation() != Some(request.target) {
            return None;
        }
        let messages = self.messages.borrow();
        let message = messages.get(&request.message)?;
        if request.target.topic.is_some() && message.topic != request.target.topic {
            return None;
        }
        let poll = message
            .poll
            .as_ref()
            .filter(|poll| poll.id == request.poll)?;
        let mut media = poll.media_for_slot(&request.slot)?.clone();
        if media.identity != Some(request.file) {
            return None;
        }
        media.timed |= message.ephemeral;
        Some(media)
    }

    fn poll_preview_current(&self, request: &PollMediaRequest) -> bool {
        self.current_poll_media(request).is_some_and(|media| {
            !media.timed && (!media.spoiler || self.poll_media_revealed.borrow().contains(request))
        })
    }

    fn demo_poll_source_media(&self, request: &PollMediaRequest) -> Result<PollMedia> {
        let histories = self.demo_messages.borrow();
        let fallback;
        let history = if let Some(messages) = histories.get(&request.target.chat) {
            messages
        } else {
            fallback = demo::history(request.target.chat);
            &fallback
        };
        let poll = history
            .iter()
            .find(|message| {
                message.id == request.message
                    && request
                        .target
                        .topic
                        .is_none_or(|topic| message.topic == Some(topic))
            })
            .and_then(|message| message.poll.as_ref())
            .filter(|poll| poll.id == request.poll)
            .context("Демоопрос изменился")?;
        let media = poll
            .media_for_slot(&request.slot)
            .context("Вложение больше недоступно")?;
        anyhow::ensure!(
            media.identity == Some(request.file),
            "Вложение опроса изменилось"
        );
        Ok(media.clone())
    }

    pub(super) fn demo_poll_slot_attachment(
        &self,
        request: &PollMediaRequest,
    ) -> Result<Option<crate::model::PollAttachment>> {
        self.demo_poll_source_media(request)?;
        Ok(self
            .demo_poll_slot_media
            .borrow()
            .get(&(request.target.chat, request.message, request.slot.clone()))
            .cloned())
    }

    pub(super) fn demo_quiz_solution_media(&self, chat: i64, id: i32) -> Option<Arc<PollMedia>> {
        let media = self
            .demo_poll_slot_media
            .borrow()
            .get(&(chat, id, PollMediaSlot::Solution))?
            .clone();
        // Keep question and explanation identities distinct in the image cache.
        let identity = if media.as_photo().is_some() {
            AttachmentThumbnail::Photo(-i64::from(id))
        } else {
            AttachmentThumbnail::Document(-i64::from(id))
        };
        Some(Arc::new(media.poll_media(identity)))
    }

    pub(super) fn demo_poll_media_bytes(&self, request: &PollMediaRequest) -> Result<Vec<u8>> {
        let media = self.demo_poll_source_media(request)?;
        if let Some(selected) = self.demo_poll_slot_attachment(request)? {
            return match selected {
                crate::model::PollAttachment::Photo(photo) => Ok(photo.bytes().to_vec()),
                crate::model::PollAttachment::Video(_) => {
                    anyhow::bail!("Выбранное видео читается потоково")
                }
            };
        }
        match media.playback {
            Some(PlayableMedia::Audio) => Ok(include_bytes!("../../data/demo-audio.wav").to_vec()),
            Some(PlayableMedia::Voice) => Ok(include_bytes!("../../data/demo-voice.ogg").to_vec()),
            Some(PlayableMedia::Video { .. }) => {
                Ok(include_bytes!("../../data/demo-video.webm").to_vec())
            }
            None if media.photo => demo_bytes(request.file),
            None => Ok(b"Fictitious poll attachment\n".to_vec()),
        }
    }

    pub(super) fn poll_media_widget(
        self: &Rc<Self>,
        chat: i64,
        message: i32,
        poll: i64,
        slot: PollMediaSlot,
        media: &PollMedia,
    ) -> gtk::Box {
        let body = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let Some(file) = media.identity else {
            let unavailable = label(&media.name, "dim-label");
            unavailable.set_wrap(true);
            body.append(&unavailable);
            return body;
        };
        let target = self
            .conversation()
            .filter(|target| target.chat == chat)
            .unwrap_or_else(|| chat.into());
        let request = PollMediaRequest {
            target,
            message,
            poll,
            slot,
            file,
        };
        let name = tag(&request);
        body.set_widget_name(&name);
        let Some(current) = self.current_poll_media(&request) else {
            return body;
        };
        let previewable = !current.timed && (media.photo || media.playback.is_some());
        let hidden = media.spoiler && !self.poll_media_revealed.borrow().contains(&request);
        if previewable && hidden {
            let caption = gtk::Label::builder()
                .label("Показать медиа со спойлером")
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .max_width_chars(24)
                .build();
            let frame =
                crate::media_preview_frame::MediaPreviewFrame::new(&caption, media.dimensions);
            let reveal = gtk::Button::builder().child(&frame).build();
            reveal.set_widget_name(&format!("{name}-reveal"));
            reveal.add_css_class("flat");
            reveal.add_css_class("attachment-preview");
            reveal.set_halign(gtk::Align::Start);
            reveal.set_valign(gtk::Align::Start);
            reveal.set_vexpand(false);
            body.append(&reveal);
            reveal.connect_clicked(glib::clone!(
                #[weak(rename_to = ui)]
                self,
                #[weak]
                body,
                #[strong]
                request,
                move |button| {
                    if !button.is_mapped() {
                        return;
                    }
                    let Some(media) = ui.current_poll_media(&request).filter(|media| !media.timed)
                    else {
                        return;
                    };
                    let mut revealed = ui.poll_media_revealed.borrow_mut();
                    if !revealed.contains(&request) {
                        revealed.push_back(request.clone());
                    }
                    while revealed.len() > 512 {
                        revealed.pop_front();
                    }
                    drop(revealed);
                    let replacement = ui.poll_media_widget(
                        request.target.chat,
                        request.message,
                        request.poll,
                        request.slot.clone(),
                        &media,
                    );
                    while let Some(child) = body.first_child() {
                        body.remove(&child);
                    }
                    while let Some(child) = replacement.first_child() {
                        replacement.remove(&child);
                        body.append(&child);
                    }
                }
            ));
        } else if previewable {
            let picture = gtk::Picture::builder()
                .can_shrink(true)
                .content_fit(gtk::ContentFit::Contain)
                .build();
            picture.set_widget_name(&format!("{name}-picture"));
            picture.set_alternative_text(Some(&media.name));
            let fallback = gtk::Image::from_icon_name(if media.photo {
                "image-x-generic-symbolic"
            } else {
                "media-playback-start-symbolic"
            });
            fallback.set_pixel_size(40);
            let stack = gtk::Stack::new();
            stack.set_hhomogeneous(false);
            stack.set_vhomogeneous(false);
            stack.add_child(&fallback);
            stack.add_child(&picture);
            stack.set_visible_child(&fallback);
            let frame =
                crate::media_preview_frame::MediaPreviewFrame::new(&stack, media.dimensions);
            let open = gtk::Button::builder().child(&frame).build();
            open.set_widget_name(&format!("{name}-open"));
            open.add_css_class("flat");
            open.add_css_class("attachment-preview");
            open.set_halign(gtk::Align::Start);
            open.set_valign(gtk::Align::Start);
            open.set_vexpand(false);
            open.set_tooltip_text(Some(&media.name));
            open.update_property(&[gtk::accessible::Property::Label(if media.photo {
                "Открыть фото опроса"
            } else {
                "Открыть медиа опроса"
            })]);
            open.connect_clicked(glib::clone!(
                #[weak(rename_to = ui)]
                self,
                #[strong]
                request,
                move |button| {
                    if button.is_mapped() {
                        ui.open_poll_media(request.clone());
                    }
                }
            ));
            body.append(&open);
            if media.photo || media.thumbnail.is_some() || media.spoiler {
                self.load_poll_image(
                    request.clone(),
                    glib::clone!(
                        #[weak(rename_to = ui)]
                        self,
                        #[weak]
                        picture,
                        #[weak]
                        stack,
                        #[strong]
                        request,
                        move |texture: &gtk::gdk::Texture| {
                            if !ui.poll_preview_current(&request) {
                                return;
                            }
                            picture.set_paintable(Some(texture));
                            stack.set_visible_child(&picture);
                        }
                    ),
                );
            }
        } else {
            let title = label(
                if current.timed {
                    "Таймерное вложение — только ручное сохранение"
                } else {
                    &media.name
                },
                "dim-label",
            );
            title.set_wrap(true);
            title.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            title.set_max_width_chars(30);
            body.append(&title);
        }
        let save = icon_button("document-save-symbolic", "Сохранить вложение опроса");
        save.set_widget_name(&format!("{name}-save"));
        save.set_halign(gtk::Align::End);
        save.connect_clicked(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            move |button| {
                if !button.is_mapped() {
                    return;
                }
                let Some(media) = ui.current_poll_media(&request) else {
                    return;
                };
                let Some(window) = ui.window.upgrade() else {
                    return;
                };
                ui.save_file_source_from(
                    window.upcast(),
                    request.target.chat,
                    request.message,
                    media.name,
                    Some(request.clone()),
                    None,
                );
            }
        ));
        body.append(&save);
        body
    }

    fn load_poll_image(
        self: &Rc<Self>,
        request: PollMediaRequest,
        show: impl FnOnce(&gtk::gdk::Texture) + 'static,
    ) {
        let image = ChatImage::attachment(request.target.chat, request.message, request.file);
        #[cfg(test)]
        if let Some(gate) = self.image_response_gate.borrow_mut().as_mut() {
            gate.entry(image).or_default().push(Box::new(show));
            return;
        }
        if self.is_demo.get() {
            let bytes = self
                .demo_poll_slot_attachment(&request)
                .ok()
                .flatten()
                .and_then(|media| media.preview().map(<[u8]>::to_vec))
                .map(Ok)
                .unwrap_or_else(|| demo_bytes(request.file));
            if let Ok(bytes) = bytes
                && let Ok(texture) = gtk::gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes))
                && let Some(texture) = scaled_thumbnail(&texture)
            {
                show(&texture);
            }
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        self.load_cached_image(
            image,
            async move { client.poll_media_thumbnail(&request).await },
            show,
        );
    }

    fn poll_viewer_save(
        self: &Rc<Self>,
        request: PollMediaRequest,
        name: String,
    ) -> crate::media_viewer::SaveAttachment {
        Box::new(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            move |viewer| ui.save_file_source_from(
                viewer.clone().upcast(),
                request.target.chat,
                request.message,
                name.clone(),
                Some(request.clone()),
                None
            )
        ))
    }

    fn open_poll_media(self: &Rc<Self>, request: PollMediaRequest) {
        if !self.poll_preview_current(&request) {
            return;
        }
        let Some(media) = self.current_poll_media(&request) else {
            return;
        };
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let generation = self.begin_media_preview();
        let save = self.poll_viewer_save(request.clone(), media.name);
        if media.photo {
            if self.is_demo.get() {
                let texture = self.demo_poll_media_bytes(&request).and_then(|bytes| {
                    gtk::gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes))
                        .map_err(anyhow::Error::from)
                });
                match texture {
                    Ok(texture) => self.present_photo(&texture, save, None, None),
                    Err(error) => self.toast(&format!("Не удалось открыть фото. {error}")),
                }
            } else if let Some(client) = self.client.borrow().clone() {
                let source = request.clone();
                let progress = adw::Toast::new("Загрузка фотографии…");
                self.toasts.add_toast(progress.clone());
                self.job(
                    async move { client.poll_photo_preview(&source).await },
                    move |ui, result| {
                        progress.dismiss();
                        if ui.media_generation.get() != generation
                            || !ui.poll_preview_current(&request)
                        {
                            return;
                        }
                        let result = result.and_then(|bytes| {
                            gtk::gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes))
                                .map_err(anyhow::Error::from)
                        });
                        match result {
                            Ok(texture) => ui.present_photo(&texture, save, None, None),
                            Err(error) => ui.toast(&format!("Не удалось открыть фото. {error}")),
                        }
                    },
                );
            }
        } else if let Some(kind) = media.playback {
            self.pause_for_video();
            let client = self.client.borrow().clone();
            let demo = self.is_demo.get();
            let selected_video = demo
                .then(|| self.demo_poll_slot_attachment(&request).ok().flatten())
                .flatten()
                .and_then(|media| media.as_video().cloned());
            let context = crate::media_viewer::PlaybackContext {
                runtime: self.runtime.clone(),
                media: kind,
                muted: demo,
                load: Box::new(move |progress, whole| {
                    let client = client.clone();
                    let request = request.clone();
                    let selected_video = selected_video.clone();
                    Box::pin(async move {
                        if demo {
                            if let Some(video) = selected_video {
                                video.playback().await.map(PlaybackSource::File)
                            } else {
                                demo::playback_preview(kind, progress, whole).await
                            }
                        } else {
                            client
                                .context("Нет подключения к Telegram")?
                                .poll_playback_preview(request, progress, whole)
                                .await
                        }
                    })
                }),
            };
            let viewer = crate::media_viewer::open(&window, context, Some(save));
            self.music_viewer_controls(&viewer);
            self.media_viewer.set(Some(&viewer));
        }
    }
}
