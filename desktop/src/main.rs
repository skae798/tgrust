mod api;
mod clipboard;
mod links;
mod media;
mod playback;
mod service;
mod uploads;

use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use tauri::{Emitter, Manager};
use tauri_plugin_dialog::DialogExt;

use api::{Request, Response};
use service::Service;

#[tauri::command]
async fn execute(
    app: tauri::AppHandle,
    state: tauri::State<'_, Arc<Service>>,
    request: Request,
    connection: Option<String>,
) -> Result<Response, String> {
    if request.is_demo_only() && !state.demo {
        return Err("Сценарий доступен только в деморежиме".into());
    }
    let _permit = state.admit(&request).map_err(|error| error.to_string())?;
    let account = request.connection_account().map(str::to_owned);
    state
        .with_connection(
            account.as_deref(),
            connection.as_deref(),
            dispatch(&app, &state, request),
        )
        .await
        .map_err(|error| error.to_string())
}

async fn dispatch(app: &tauri::AppHandle, state: &Service, request: Request) -> Result<Response> {
    match request {
        Request::DemoDevices { account, change } => state.demo_devices(&account, change).await,
        Request::GetDevices {
            account,
            scope,
            request,
            refresh,
        } => {
            state
                .get_devices(&account, (&scope, &request), refresh)
                .await
        }
        Request::CancelDevices {
            account,
            scope,
            request,
        } => state.cancel_devices(&account, (&scope, &request)).await,
        Request::ChangeDevices {
            account,
            scope,
            request,
            change,
        } => {
            state
                .change_devices(&account, (&scope, &request), change)
                .await
        }
        Request::DemoPrivacy {
            account,
            key,
            change,
        } => state.demo_privacy(&account, key, change).await,
        Request::GetPrivacy {
            account,
            scope,
            request,
            key,
            refresh,
        } => {
            state
                .get_privacy(&account, (&scope, &request), key, refresh)
                .await
        }
        Request::SetPrivacy {
            account,
            scope,
            request,
            key,
            audience,
        } => {
            state
                .set_privacy(&account, (&scope, &request), key, audience)
                .await
        }
        Request::CancelPrivacy {
            account,
            scope,
            request,
        } => state.cancel_privacy(&account, (&scope, &request)).await,
        Request::DemoOwnProfile { account, change } => {
            state.demo_own_profile(&account, change).await
        }
        Request::DemoChooseOwnPhoto {
            account,
            scope,
            request,
        } => {
            state
                .demo_choose_own_photo(&account, &scope, &request)
                .await
        }
        Request::ChooseOwnPhoto {
            account,
            scope,
            request,
        } => {
            let preparation = state.begin_own_photo(&account, &scope, &request).await?;
            let (sender, selected) = tokio::sync::oneshot::channel();
            app.dialog()
                .file()
                .set_title("Выберите фото профиля")
                .add_filter("JPEG и PNG", &["jpg", "jpeg", "png"])
                .pick_file(move |file| {
                    let _ = sender.send((preparation, file));
                });
            let (preparation, file) = selected.await.context("Диалог выбора закрыт")?;
            let path = file
                .map(|file| {
                    file.into_path()
                        .map_err(|_| anyhow::anyhow!("Выберите локальный файл"))
                })
                .transpose()?;
            state.finish_own_photo(preparation, path).await
        }
        Request::CancelOwnPhoto {
            account,
            scope,
            request,
            reference,
        } => {
            state
                .cancel_own_photo(&account, (&scope, &request), &reference)
                .await
        }
        Request::SaveOwnPhoto {
            account,
            scope,
            request,
            reference,
            keep_details,
            keep_username,
        } => {
            state
                .save_own_photo(
                    &account,
                    (&scope, &request),
                    &reference,
                    keep_details,
                    keep_username,
                )
                .await
        }
        Request::GetBlocked {
            account,
            scope,
            request,
            offset,
        } => state.get_blocked(&account, &scope, &request, offset).await,
        Request::CancelBlocked {
            account,
            scope,
            request,
        } => state.cancel_blocked(&account, &scope, &request).await,
        Request::SetBlocked {
            account,
            peer,
            blocked,
        } => state.set_profile_blocked(&account, &peer, blocked).await,
        Request::UnblockPeer { account, peer } => state.unblock_peer(&account, &peer).await,
        Request::CopyProfile {
            account,
            scope,
            request,
            field,
        } => {
            let text = state
                .profile_text(&account, &scope, &request, field)
                .await?;
            clipboard::copy_text(app.clone(), text).await?;
            Ok(Response::Done)
        }
        Request::GetProfile {
            account,
            scope,
            request,
            source,
        } => state.get_profile(&account, &scope, &request, source).await,
        Request::CancelProfile {
            account,
            scope,
            request,
        } => state.cancel_profile(&account, &scope, &request).await,
        Request::Contacts {
            account,
            scope,
            request,
            refresh,
            query,
            snapshot,
            offset,
        } => {
            state
                .contacts_page(
                    &account,
                    (&scope, &request),
                    refresh,
                    &query,
                    snapshot.as_deref(),
                    offset,
                )
                .await
        }
        Request::ResolveContact {
            account,
            scope,
            request,
            snapshot,
            peer,
        } => {
            let id = model_target(&api::Conversation {
                chat: peer,
                topic: None,
            })?
            .chat;
            state
                .resolve_contact(&account, (&scope, &request), &snapshot, id)
                .await
        }
        Request::CancelContacts {
            account,
            scope,
            request,
        } => state.cancel_contacts(&account, &scope, &request).await,
        Request::GetOwnProfile {
            account,
            scope,
            request,
            refresh,
        } => {
            if refresh {
                state.refresh_own_profile(&account, &scope, &request).await
            } else {
                state.get_own_profile(&account, &scope, &request).await
            }
        }
        Request::CancelOwnProfile {
            account,
            scope,
            request,
        } => state.cancel_own_profile(&account, &scope, &request).await,
        Request::EditOwnProfile {
            account,
            scope,
            request,
            change,
            keep_details,
            keep_username,
        } => {
            state
                .edit_own_profile(
                    &account,
                    (&scope, &request),
                    change,
                    keep_details,
                    keep_username,
                )
                .await
        }
        Request::DemoProfiles { account, replaced } => {
            state.demo_profiles(&account, replaced).await
        }
        Request::DemoContacts { account } => state.demo_contacts(&account).await,
        Request::DemoSearch { account, replaced } => state.demo_search(&account, replaced).await,
        Request::SearchMessages {
            account,
            scope,
            request,
            query,
            dialog,
        } => {
            let dialog = dialog
                .map(|id| {
                    model_target(&api::Conversation {
                        chat: id,
                        topic: None,
                    })
                    .map(|target| target.chat)
                })
                .transpose()?;
            state
                .search_messages(&account, &scope, &request, &query, dialog)
                .await
        }
        Request::SearchPage {
            account,
            scope,
            request,
            page,
        } => state.search_page(&account, &scope, &request, page).await,
        Request::CancelSearch {
            account,
            scope,
            request,
        } => state.cancel_search(&account, &scope, &request).await,
        Request::ResolveSearch {
            account,
            scope,
            request,
            dialog,
            message,
        } => {
            let target = model_target(&api::Conversation {
                chat: dialog,
                topic: None,
            })?;
            state
                .resolve_search(&account, &scope, &request, target.chat, message)
                .await
        }
        Request::Dialogs { account, extra } => {
            let extra = extra
                .map(|id| {
                    model_target(&api::Conversation {
                        chat: id,
                        topic: None,
                    })
                    .map(|target| target.chat)
                })
                .transpose()?;
            state.dialogs(&account, extra).await
        }
        Request::WriteDialog {
            account,
            dialog,
            change,
        } => {
            state
                .write_dialog(
                    &account,
                    model_target(&api::Conversation {
                        chat: dialog,
                        topic: None,
                    })?
                    .chat,
                    change,
                )
                .await
        }
        Request::DemoDialogs { account, replaced } => state.demo_dialogs(&account, replaced).await,
        Request::ResolveReply {
            account,
            chat,
            message,
            reply,
        } => {
            state
                .resolve_reply(&account, model_target(&chat)?, message, reply)
                .await
        }
        Request::DemoReplies { account } => state.demo_replies(&account).await,
        Request::RevealMedia {
            account,
            chat,
            message,
            reference,
        } => {
            state
                .reveal_media(&account, model_target(&chat)?, message, &reference)
                .await
        }
        Request::CopyPhoto {
            account,
            chat,
            message,
            token,
        } => {
            let owner = state
                .photo_for_copy(&account, model_target(&chat)?, message, &token)
                .await?;
            clipboard::copy(app.clone(), state.media.clone(), owner, token).await?;
            Ok(Response::Done)
        }
        Request::LoadImage { account, reference } => state.load_image(&account, &reference).await,
        Request::Startup => state.startup().await,
        Request::OpenLink { uri } => links::open(uri, state.demo).await,
        Request::DemoDisconnect { account } => state.demo_disconnect(&account).await,
        Request::DemoExpire { account } => state.demo_expire(&account).await,
        Request::DemoAlbums { account, latest } => state.demo_albums(&account, latest).await,
        Request::DemoMedia { account } => state.demo_media(&account).await,
        Request::DemoSpoilers { account, replaced } => {
            state.demo_spoilers(&account, replaced).await
        }
        Request::DemoUnread { account } => state.demo_unread(&account).await,
        Request::Connect { account } => state.connect(&account).await,
        Request::AddAccount => state.add_account().await,
        Request::SaveCredentials { api_id, api_hash } => {
            ensure!(!state.demo, "Демонстрационный режим");
            ensure!(api_id > 0, "API ID должен быть положительным");
            tgrust::launch::validate_hash(&api_hash)?;
            tokio::task::spawn_blocking(move || {
                tgrust::storage::save_application_credentials(api_id, &api_hash)
            })
            .await??;
            Ok(Response::Done)
        }
        Request::PreparePlayback {
            account,
            chat,
            message,
            request,
            whole,
        } => {
            state
                .prepare_playback(&account, model_target(&chat)?, message, request, whole)
                .await
        }
        Request::CancelPlayback {
            account,
            chat,
            request,
        } => {
            let owner = state.local_upload_owner(&account, model_target(&chat)?)?;
            state.playback.cancel(&owner, &request)?;
            Ok(Response::Done)
        }
        Request::ReleasePlayback {
            account,
            chat,
            token,
        } => {
            let owner = state.local_upload_owner(&account, model_target(&chat)?)?;
            state.playback.release(&owner, &token);
            Ok(Response::Done)
        }
        Request::PlaybackStatus {
            account,
            chat,
            request,
        } => {
            let owner = state.local_upload_owner(&account, model_target(&chat)?)?;
            let progress = state.playback.progress(&owner, &request);
            Ok(Response::PlaybackProgress {
                account,
                chat,
                request,
                progress,
            })
        }
        Request::QrLogin { account, attempt } => state.qr_login(&account, attempt).await,
        Request::QrStatus { account, attempt } => state.qr_status(&account, &attempt).await,
        Request::CancelQr { account, attempt } => state.cancel_qr(&account, &attempt).await,
        Request::DemoScanQr { account, attempt } => state.demo_scan_qr(&account, &attempt).await,
        Request::Login { account, value } => state.login(&account, value).await,
        Request::RestartLogin { account } => state.restart_login(&account).await,
        Request::Chats { account } => state.chats(&account).await,
        Request::Topics {
            account,
            forum,
            cursor,
        } => state.topics(&account, chat_id(&forum)?, cursor).await,
        Request::WriteTopic {
            account,
            forum,
            write,
        } => state.write_topic(&account, chat_id(&forum)?, write).await,
        Request::HistoryWindow {
            account,
            chat,
            query,
        } => {
            state
                .history_window(&account, model_target(&chat)?, query)
                .await
        }
        Request::ReadVisible {
            account,
            chat,
            through,
            revision,
            clear_mark,
        } => {
            state
                .read_visible(
                    &account,
                    model_target(&chat)?,
                    through,
                    revision,
                    clear_mark,
                )
                .await
        }
        Request::MarkUnread {
            account,
            dialog,
            unread,
            through,
        } => {
            state
                .mark_unread(&account, chat_id(&dialog)?, unread, through)
                .await
        }
        Request::History {
            account,
            chat,
            before,
        } => state.history(&account, model_target(&chat)?, before).await,
        Request::Send {
            account,
            chat,
            submission,
        } => state.send(&account, model_target(&chat)?, submission).await,
        Request::ChooseUploads {
            account,
            chat,
            request,
            upload_kind,
        } => {
            let owner = state.upload_owner(&account, model_target(&chat)?).await?;
            let preparation = state.uploads.begin(owner, request)?;
            let mut dialog = app.dialog().file().set_title(match upload_kind {
                api::UploadKind::File => "Выберите файлы",
                api::UploadKind::Photo => "Выберите фотографии",
            });
            if upload_kind == api::UploadKind::Photo {
                dialog = dialog.add_filter(
                    "Изображения",
                    &[
                        "jpg", "jpeg", "png", "webp", "gif", "avif", "heic", "heif", "bmp", "tif",
                        "tiff",
                    ],
                );
            }
            let (sender, selected) = tokio::sync::oneshot::channel();
            dialog.pick_files(move |files| {
                let _ = sender.send(files);
            });
            let selected = selected.await.context("Диалог выбора закрыт")?;
            let (files, cancelled) = if let Some(files) = selected {
                let paths = files
                    .into_iter()
                    .map(|file| {
                        file.into_path()
                            .map_err(|_| anyhow::anyhow!("Выберите локальные файлы"))
                    })
                    .collect::<Result<_>>()?;
                (preparation.load(paths, upload_kind).await?, false)
            } else {
                (Vec::new(), true)
            };
            Ok(Response::Prepared {
                account,
                chat,
                files,
                cancelled,
            })
        }
        Request::CancelUploadPreparation {
            account,
            chat,
            request,
        } => {
            let owner = state.local_upload_owner(&account, model_target(&chat)?)?;
            state.uploads.cancel(&owner, &request);
            Ok(Response::Done)
        }
        Request::ReleaseUploads {
            account,
            chat,
            tokens,
        } => {
            let owner = state.local_upload_owner(&account, model_target(&chat)?)?;
            state.uploads.release(&owner, &tokens)?;
            Ok(Response::Done)
        }
        Request::Save {
            account,
            chat,
            message,
        } => {
            let chat = model_target(&chat)?;
            let name = state.attachment_name(&account, chat, message).await?;
            // This dialog is invoked only by a user gesture. The network name is a suggestion.
            let (sender, selected) = tokio::sync::oneshot::channel();
            app.dialog()
                .file()
                .set_title("Сохранить вложение")
                .set_file_name(tgrust::storage::attachment_name(&name, "Вложение"))
                .save_file(move |file| {
                    let _ = sender.send(file);
                });
            if let Some(selected) = selected.await.context("Диалог сохранения закрыт")?
            {
                let path = selected
                    .into_path()
                    .map_err(|_| anyhow::anyhow!("Выберите локальный файл"))?;
                state.save(&account, chat, message, path).await?;
                Ok(Response::Saved { saved: true })
            } else {
                Ok(Response::Saved { saved: false })
            }
        }
        Request::ForwardMessage {
            account,
            source,
            message,
            destination,
            nonce,
        } => {
            state
                .forward_message(
                    &account,
                    model_target(&source)?,
                    message,
                    model_target(&destination)?,
                    nonce,
                )
                .await
        }
        Request::SetMessagePinned {
            account,
            chat,
            message,
            pinned,
        } => {
            state
                .set_message_pinned(&account, model_target(&chat)?, message, pinned)
                .await
        }
        Request::ToggleReaction {
            account,
            chat,
            message,
            emoji,
        } => {
            state
                .toggle_reaction(&account, model_target(&chat)?, message, emoji)
                .await
        }
        Request::DeleteMessage {
            account,
            chat,
            message,
        } => {
            state
                .delete_message(&account, model_target(&chat)?, message)
                .await
        }
        Request::EditMessage {
            account,
            chat,
            message,
            body,
        } => {
            state
                .edit_message(&account, model_target(&chat)?, message, body)
                .await
        }
        Request::Preview {
            account,
            chat,
            message,
        } => state.preview(&account, model_target(&chat)?, message).await,
    }
}

fn model_target(value: &api::Conversation) -> Result<tgrust::model::Conversation> {
    value.clone().try_into()
}

fn chat_id(value: &str) -> Result<i64> {
    let id = value.parse::<i64>().context("Некорректный чат")?;
    ensure!(id != 0 && id.to_string() == value, "Некорректный чат");
    Ok(id)
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!(
            "tgrust-tauri [--demo]\nExperimental desktop client. Close the GTK client before opening the same saved account."
        );
        return;
    }
    if args.iter().any(|arg| arg == "--version") {
        println!(
            "tgrust-tauri {} preview ({})",
            env!("CARGO_PKG_VERSION"),
            option_env!("TGRUST_SOURCE_REVISION").unwrap_or("development")
        );
        return;
    }
    if args.iter().any(|arg| arg != "--demo") {
        eprintln!("Неизвестный параметр. Используйте --help.");
        std::process::exit(2);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("Tokio runtime");
    tauri::async_runtime::set(runtime.handle().clone());
    let state = Arc::new(Service::new(args.iter().any(|arg| arg == "--demo")));
    let playback_server = state.playback.serve(runtime.handle()).ok();
    let media = state.media.clone();
    let mut events = state.events.subscribe();
    let runtime_handle = runtime.handle().clone();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(state)
        .manage(playback_server)
        .invoke_handler(tauri::generate_handler![execute])
        .register_uri_scheme_protocol("media", move |_, request| {
            let token = request.uri().path().trim_start_matches('/');
            let data = media.get(token);
            let (status, mime, body) = match data {
                Some(bytes) if media::mime(&bytes).is_some() => (
                    200,
                    media::mime(&bytes).unwrap_or("application/octet-stream"),
                    bytes.as_ref().clone(),
                ),
                _ => (404, "text/plain", Vec::new()),
            };
            tauri::http::Response::builder()
                .status(status)
                .header("Content-Type", mime)
                .header("X-Content-Type-Options", "nosniff")
                .header("Cache-Control", "no-store")
                .body(body)
                .expect("static response headers")
        })
        .setup(move |app| {
            tauri::WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
                .on_navigation(|url| {
                    (url.scheme() == "tauri" && url.host_str() == Some("localhost"))
                        || (url.scheme() == "http" && url.host_str() == Some("tauri.localhost"))
                        || (cfg!(debug_assertions)
                            && url.scheme() == "http"
                            && url.host_str() == Some("localhost")
                            && url.port() == Some(1420))
                })
                .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
                .build()?;
            let handle = app.handle().clone();
            app.manage(runtime_handle.spawn(async move {
                loop {
                    match events.recv().await {
                        Ok(event) => {
                            let _ = handle.emit("core-update", event);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            let _ = handle.emit(
                                "core-update",
                                api::CoreEvent {
                                    blocked_revision: None,
                                    account: "*".into(),
                                    connection: None,
                                    failed: false,
                                    revision: "0".into(),
                                    reconnecting: false,
                                    error: None,
                                },
                            );
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            }));
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("Unable to build Tauri application");
    app.run(|_, _| {});
}
