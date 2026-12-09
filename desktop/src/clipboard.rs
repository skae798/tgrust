//! Copy an already-opened photo without exposing its bytes or paths to IPC.
#[cfg(target_os = "linux")]
mod linux {
    use std::{io::Cursor, time::Duration};

    use anyhow::{Context, Result, ensure};
    use gtk::{gdk, gdk_pixbuf, prelude::*};
    use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
    use tauri::Manager;
    use tokio::sync::{Semaphore, oneshot};

    use crate::media::{MediaStore, Owner};

    // Held through decoding AND queued GUI delivery, even if the caller stops.
    static COPIES: Semaphore = Semaphore::const_new(2);

    struct Pixels {
        rgba: Vec<u8>,
        width: i32,
        height: i32,
    }

    fn decode(bytes: &[u8]) -> Result<Pixels> {
        ensure!(bytes.len() <= 16 * 1024 * 1024, "Фото слишком велико");
        let reader = || -> Result<_> {
            let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
            ensure!(
                matches!(
                    reader.format(),
                    Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)
                ),
                "Формат фото недоступен"
            );
            let mut limits = image::Limits::default();
            limits.max_alloc = Some(128 * 1024 * 1024);
            limits.max_image_width = Some(8192);
            limits.max_image_height = Some(8192);
            reader.limits(limits);
            Ok(reader)
        };
        let (width, height) = reader()?.into_dimensions()?;
        ensure!(
            width > 0 && height > 0 && u64::from(width) * u64::from(height) <= 32_000_000,
            "Фото должно быть до 32 мегапикселей"
        );
        let mut decoder = reader()?.into_decoder()?;
        let orientation = decoder.orientation()?;
        let mut image = DynamicImage::from_decoder(decoder)?;
        image.apply_orientation(orientation);
        let image = image.to_rgba8();
        Ok(Pixels {
            width: image.width() as i32,
            height: image.height() as i32,
            rgba: image.into_raw(),
        })
    }

    type Work = Box<dyn FnOnce() + Send>;

    async fn handoff(
        media: MediaStore,
        owner: Owner,
        token: String,
        schedule: impl FnOnce(Work) -> Result<()>,
        publish: impl FnOnce() -> Result<()> + Send + 'static,
    ) -> Result<()> {
        let (sender, result) = oneshot::channel();
        schedule(Box::new(move || {
            // with_connection cancellation drops the receiver. Never execute a
            // queued side effect for a cancelled/timed-out IPC request.
            if sender.is_closed() {
                return;
            }
            let outcome = media.preview(&owner, &token).and_then(|_| publish());
            let _ = sender.send(outcome);
        }))?;
        tokio::time::timeout(Duration::from_secs(5), result)
            .await
            .context("Буфер обмена не ответил")?
            .context("Окно закрыто")?
    }

    pub async fn copy(
        app: tauri::AppHandle,
        media: MediaStore,
        owner: Owner,
        token: String,
    ) -> Result<()> {
        let permit = COPIES.try_acquire().context("Копирование фото занято")?;
        let bytes = media.preview(&owner, &token)?;
        let (pixels, permit) =
            tokio::task::spawn_blocking(move || Ok::<_, anyhow::Error>((decode(&bytes)?, permit)))
                .await??;
        let scheduler = app.clone();
        handoff(
            media,
            owner,
            token,
            move |work| scheduler.run_on_main_thread(work).map_err(Into::into),
            move || {
                let _permit = permit;
                let window = app
                    .get_webview_window("main")
                    .context("Окно закрыто")?
                    .gtk_window()?;
                let image = gdk_pixbuf::Pixbuf::from_mut_slice(
                    pixels.rgba,
                    gdk_pixbuf::Colorspace::Rgb,
                    true,
                    8,
                    pixels.width,
                    pixels.height,
                    pixels.width * 4,
                );
                window
                    .clipboard(&gdk::SELECTION_CLIPBOARD)
                    .set_image(&image);
                Ok(())
            },
        )
        .await
    }

    static TEXT_COPIES: Semaphore = Semaphore::const_new(2);
    async fn handoff_text(
        text: crate::service::profiles::TextCopy,
        schedule: impl FnOnce(Work) -> Result<()>,
        publish: impl FnOnce(String) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        let mut stopped = text.stopped.clone();
        let mut disconnected = text.disconnected.clone();
        let (sender, result) = oneshot::channel();
        schedule(Box::new(move || {
            if sender.is_closed() {
                return;
            }
            let outcome = if *text.stopped.borrow() || *text.disconnected.borrow() {
                Err(anyhow::anyhow!("Профиль закрыт"))
            } else {
                publish(text.value)
            };
            let _ = sender.send(outcome);
        }))?;
        tokio::select! {
            biased;
            _=stopped.wait_for(|stop|*stop)=>anyhow::bail!("Профиль закрыт"),
            _=disconnected.wait_for(|stop|*stop)=>anyhow::bail!("Соединение закрыто"),
            result=tokio::time::timeout(Duration::from_secs(5),result)=>result.context("Буфер обмена не ответил")?.context("Окно закрыто")?,
        }
    }
    pub async fn copy_text(
        app: tauri::AppHandle,
        text: crate::service::profiles::TextCopy,
    ) -> Result<()> {
        let permit = TEXT_COPIES.try_acquire().context("Копирование занято")?;
        let scheduler = app.clone();
        handoff_text(
            text,
            move |work| scheduler.run_on_main_thread(work).map_err(Into::into),
            move |value| {
                let _permit = permit;
                let window = app
                    .get_webview_window("main")
                    .context("Окно закрыто")?
                    .gtk_window()?;
                window.clipboard(&gdk::SELECTION_CLIPBOARD).set_text(&value);
                Ok(())
            },
        )
        .await
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::media::Role;
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use tokio::sync::watch;

        fn source() -> (MediaStore, Owner, String, watch::Sender<bool>) {
            let media = MediaStore::default();
            let owner = Owner {
                account: "fictional".into(),
                connection: 1,
                target: 5_i64.into(),
                message: Some(9),
                role: Role::Preview,
            };
            let (stop, receiver) = watch::channel(false);
            let token = media
                .insert(
                    owner.clone(),
                    include_bytes!("../../data/demo-sticker.png").to_vec(),
                    receiver,
                )
                .unwrap();
            (media, owner, token, stop)
        }

        #[tokio::test(start_paused = true)]
        async fn queued_profile_text_never_publishes_after_close_disconnect_timeout_or_caller_drop()
        {
            for case in ["success", "close", "disconnect", "timeout", "drop"] {
                let (stop, stopped) = watch::channel(false);
                let (disconnect, disconnected) = watch::channel(false);
                let count = Arc::new(AtomicUsize::new(0));
                let observed = count.clone();
                let (queue, queued) = oneshot::channel::<Work>();
                let task = tokio::spawn(handoff_text(
                    crate::service::profiles::TextCopy {
                        value: "Synthetic <b>field</b>".into(),
                        stopped,
                        disconnected,
                    },
                    move |work| {
                        queue
                            .send(work)
                            .map_err(|_| anyhow::anyhow!("queue closed"))
                    },
                    move |value| {
                        assert_eq!(value, "Synthetic <b>field</b>");
                        observed.fetch_add(1, Ordering::Relaxed);
                        Ok(())
                    },
                ));
                let work = queued.await.unwrap();
                match case {
                    "close" => {
                        stop.send_replace(true);
                    }
                    "disconnect" => {
                        disconnect.send_replace(true);
                    }
                    "timeout" => {
                        tokio::time::advance(Duration::from_secs(6)).await;
                        tokio::task::yield_now().await;
                    }
                    "drop" => {
                        task.abort();
                        tokio::task::yield_now().await;
                    }
                    _ => {}
                }
                work();
                let outcome = task.await;
                assert_eq!(
                    outcome.is_ok_and(|result| result.is_ok()),
                    case == "success"
                );
                assert_eq!(
                    count.load(Ordering::Relaxed),
                    usize::from(case == "success")
                );
            }
        }

        #[test]
        fn copy_preserves_rgba_and_applies_jpeg_orientation_without_accepting_markup() {
            let original =
                image::RgbaImage::from_raw(2, 1, vec![1, 2, 3, 0, 9, 8, 7, 255]).unwrap();
            let mut bytes = Cursor::new(Vec::new());
            original.write_to(&mut bytes, ImageFormat::Png).unwrap();
            let pixels = decode(bytes.get_ref()).unwrap();
            assert_eq!((pixels.width, pixels.height), (2, 1));
            assert_eq!(pixels.rgba, original.into_raw());
            let webp = include_bytes!("../../data/demo-sticker.webp");
            let expected = image::load_from_memory(webp).unwrap().to_rgba8();
            let pixels = decode(webp).unwrap();
            assert_eq!(
                (pixels.width, pixels.height),
                (expected.width() as i32, expected.height() as i32)
            );
            assert_eq!(pixels.rgba, expected.into_raw());
            let mut jpg = Cursor::new(Vec::new());
            DynamicImage::new_rgb8(3, 2)
                .write_to(&mut jpg, ImageFormat::Jpeg)
                .unwrap();
            let exif = b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
            let mut oriented = vec![0xff, 0xd8, 0xff, 0xe1];
            oriented.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
            oriented.extend_from_slice(exif);
            oriented.extend_from_slice(&jpg.get_ref()[2..]);
            let pixels = decode(&oriented).unwrap();
            assert_eq!((pixels.width, pixels.height), (2, 3));
            assert!(decode(b"<svg onload='bad()'/>").is_err());
            assert!(decode(b"\x89PNG\r\n\x1a\n").is_err());
            let mut wide = Cursor::new(Vec::new());
            DynamicImage::new_rgba8(9000, 1)
                .write_to(&mut wide, ImageFormat::Png)
                .unwrap();
            assert!(decode(wide.get_ref()).is_err());
        }

        #[tokio::test]
        async fn cancelled_queued_copy_cannot_publish_and_releases_its_payload() {
            let (media, owner, token, _stop) = source();
            let count = Arc::new(AtomicUsize::new(0));
            let count_copy = count.clone();
            let (queue, queued) = oneshot::channel::<Work>();
            let task = tokio::spawn(handoff(
                media,
                owner,
                token,
                move |work| {
                    queue
                        .send(work)
                        .map_err(|_| anyhow::anyhow!("queue closed"))
                },
                move || {
                    count_copy.fetch_add(1, Ordering::Relaxed);
                    Ok(())
                },
            ));
            let work = queued.await.unwrap();
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
            work();
            assert_eq!(count.load(Ordering::Relaxed), 0);
            assert_eq!(Arc::strong_count(&count), 1);
        }

        #[test]
        fn copying_requires_the_exact_preview_account_connection_conversation_message_and_role() {
            let (media, owner, token, stop) = source();
            assert!(media.preview(&owner, &token).is_ok());
            for changed in [
                Owner {
                    account: "other".into(),
                    ..owner.clone()
                },
                Owner {
                    connection: 2,
                    ..owner.clone()
                },
                Owner {
                    target: 6_i64.into(),
                    ..owner.clone()
                },
                Owner {
                    target: tgrust::model::Conversation {
                        chat: 5,
                        topic: Some(9),
                    },
                    ..owner.clone()
                },
                Owner {
                    message: Some(8),
                    ..owner.clone()
                },
                Owner {
                    role: Role::Thumbnail,
                    ..owner.clone()
                },
            ] {
                assert!(media.preview(&changed, &token).is_err());
            }
            stop.send(true).unwrap();
            assert!(media.preview(&owner, &token).is_err());
        }

        #[tokio::test(start_paused = true)]
        async fn queued_copy_rechecks_revocation_timeout_and_success_before_publication() {
            for case in ["retired", "deleted", "timeout", "success"] {
                let (media, owner, token, stop) = source();
                let count = Arc::new(AtomicUsize::new(0));
                let count_copy = count.clone();
                let (queue, queued) = oneshot::channel::<Work>();
                let task = tokio::spawn(handoff(
                    media.clone(),
                    owner.clone(),
                    token,
                    move |work| {
                        queue
                            .send(work)
                            .map_err(|_| anyhow::anyhow!("queue closed"))
                    },
                    move || {
                        count_copy.fetch_add(1, Ordering::Relaxed);
                        Ok(())
                    },
                ));
                let work = queued.await.unwrap();
                match case {
                    "retired" => {
                        stop.send(true).unwrap();
                    }
                    "deleted" => media.clear_target(&owner.account, owner.target, owner.message),
                    "timeout" => {
                        tokio::time::advance(Duration::from_secs(6)).await;
                        tokio::task::yield_now().await;
                    }
                    _ => (),
                }
                work();
                assert_eq!(task.await.unwrap().is_ok(), case == "success");
                assert_eq!(
                    count.load(Ordering::Relaxed),
                    usize::from(case == "success")
                );
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::{copy, copy_text};

#[cfg(not(target_os = "linux"))]
pub async fn copy(
    _: tauri::AppHandle,
    _: crate::media::MediaStore,
    _: crate::media::Owner,
    _: String,
) -> anyhow::Result<()> {
    anyhow::bail!("Копирование фото пока доступно только в Linux")
}

#[cfg(not(target_os = "linux"))]
pub async fn copy_text(
    _: tauri::AppHandle,
    _: crate::service::profiles::TextCopy,
) -> anyhow::Result<()> {
    anyhow::bail!("Копирование пока доступно только в Linux")
}
