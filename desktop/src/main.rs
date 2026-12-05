mod api;
mod media;
mod service;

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
) -> Result<Response, String> {
    let _permit = state
        .slots
        .try_acquire()
        .map_err(|_| "Слишком много одновременных запросов")?;
    dispatch(&app, &state, request)
        .await
        .map_err(|error| error.to_string())
}

async fn dispatch(app: &tauri::AppHandle, state: &Service, request: Request) -> Result<Response> {
    match request {
        Request::Startup => state.startup().await,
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
        Request::Login { account, value } => state.login(&account, value).await,
        Request::RestartLogin { account } => state.restart_login(&account).await,
        Request::Chats { account } => state.chats(&account).await,
        Request::History {
            account,
            chat,
            before,
        } => state.history(&account, chat_id(&chat)?, before).await,
        Request::Send {
            account,
            chat,
            text,
            nonce,
            reply_to,
        } => {
            state
                .send(&account, chat_id(&chat)?, text, &nonce, reply_to)
                .await
        }
        Request::Save {
            account,
            chat,
            message,
        } => {
            let chat = chat_id(&chat)?;
            let name = state.attachment_name(&account, chat, message).await?;
            // This dialog is invoked only by a user gesture. The network name is a suggestion.
            let selected = app
                .dialog()
                .file()
                .set_title("Сохранить вложение")
                .set_file_name(tgrust::storage::attachment_name(&name, "Вложение"))
                .blocking_save_file();
            if let Some(selected) = selected {
                let path = selected
                    .into_path()
                    .map_err(|_| anyhow::anyhow!("Выберите локальный файл"))?;
                state.save(&account, chat, message, path).await?;
                Ok(Response::Saved { saved: true })
            } else {
                Ok(Response::Saved { saved: false })
            }
        }
        Request::Preview {
            account,
            chat,
            message,
        } => state.preview(&account, chat_id(&chat)?, message).await,
    }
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
    let media = state.media.clone();
    let mut events = state.events.subscribe();
    let runtime_handle = runtime.handle().clone();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(state)
        .invoke_handler(tauri::generate_handler![execute])
        .register_uri_scheme_protocol("media", move |_, request| {
            let token = request.uri().path().trim_start_matches('/');
            let data = media.get(token);
            let (status, mime, body) = match data {
                Some(bytes) if bytes.starts_with(b"\x89PNG\r\n\x1a\n") => {
                    (200, "image/png", bytes.as_ref().clone())
                }
                Some(bytes) if bytes.starts_with(b"\xff\xd8\xff") => {
                    (200, "image/jpeg", bytes.as_ref().clone())
                }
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
                                    account: "*".into(),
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
