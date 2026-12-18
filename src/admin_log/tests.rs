use super::*;
use crate::model::AdminLogActor;
use std::time::Instant;

#[track_caller]
fn settle(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() && Instant::now() < deadline {
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(ready(), "Admin log did not settle");
}

fn widgets(root: &impl IsA<gtk::Widget>) -> Vec<gtk::Widget> {
    fn visit(widget: &gtk::Widget, output: &mut Vec<gtk::Widget>) {
        output.push(widget.clone());
        let mut child = widget.first_child();
        while let Some(widget) = child {
            visit(&widget, output);
            child = widget.next_sibling();
        }
    }
    let mut output = Vec::new();
    visit(root.as_ref(), &mut output);
    output
}

fn row(dialog: &adw::Dialog, title: &str) -> Option<adw::ExpanderRow> {
    widgets(dialog)
        .into_iter()
        .filter_map(|widget| widget.downcast::<adw::ExpanderRow>().ok())
        .find(|row| row.title() == title)
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn affected_author_and_actor_are_visible_before_expanding_the_event() {
    gtk::test_synced(|| {
        adw::init().unwrap();
        let app = adw::Application::builder()
            .application_id("io.github.skae798.tgrust.AdminLogSubjects")
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gtk::gio::Cancellable>).unwrap();
        let anchor = gtk::Button::with_label("Недавние действия");
        let window = adw::ApplicationWindow::builder()
            .application(&app)
            .default_width(360)
            .default_height(720)
            .content(&anchor)
            .build();
        window.present();
        settle(|| anchor.is_mapped());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let queries = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = queries.clone();
        open(
            &anchor,
            AdminLogContext {
                thumbnail: Box::new(|_, _| {}),
                file: Box::new(|_, _, _| {}),
                runtime: runtime.handle().clone(),
                copy: None,
                avatar: Box::new(|_, _| {}),
                load: Box::new(move |query, _| {
                    captured.lock().unwrap().push(query);
                    Box::pin(async {
                        Ok(AdminLogPage::new(
                            vec![
                                AdminLogEntry {
                                    files: vec![],
                                    id: 50,
                                    date: 1_800_000_000,
                                    actor: AdminLogActor {
                                        filter_id: Some(1),
                                        name: "Бот модерации".into(),
                                        avatar: None,
                                    },
                                    action: "Сообщение удалено".into(),
                                    subject: Some("Автор сообщения: Анна".into()),
                                    deleted_text: None,
                                    details: Some("Вымышленный текст".into()),
                                },
                                AdminLogEntry {
                                    files: vec![],
                                    id: 49,
                                    date: 1_800_000_000,
                                    actor: AdminLogActor {
                                        filter_id: None,
                                        name: "Администратор".into(),
                                        avatar: None,
                                    },
                                    action: "Участник удалён".into(),
                                    subject: Some("Участник: Мария".into()),
                                    deleted_text: None,
                                    details: None,
                                },
                            ],
                            None,
                        ))
                    })
                }),
            },
        );
        let dialog = window.visible_dialog().unwrap();
        settle(|| row(&dialog, "Сообщение удалено").is_some());
        let deleted = row(&dialog, "Сообщение удалено").unwrap();
        settle(|| dialog.is_mapped() && deleted.is_mapped() && deleted.width() > 0);
        assert!(!deleted.is_expanded());
        let subtitle = deleted.subtitle();
        assert!(
            subtitle.contains("Автор сообщения: Анна")
                && subtitle.contains("Исполнитель: Бот модерации")
        );
        let removed = widgets(&dialog)
            .into_iter()
            .filter_map(|widget| widget.downcast::<adw::ActionRow>().ok())
            .find(|row| row.title() == "Участник удалён")
            .unwrap();
        let subtitle = removed.subtitle().unwrap();
        assert!(
            subtitle.contains("Участник: Мария") && subtitle.contains("Исполнитель: Администратор")
        );
        assert!(window.width() <= 360);
        let settled = Rc::new(Cell::new(false));
        glib::timeout_add_local_once(Duration::from_millis(350), {
            let settled = settled.clone();
            move || settled.set(true)
        });
        settle(|| {
            assert!(
                deleted.parent().is_some(),
                "An unchanged initial query replaced the event row"
            );
            settled.get()
        });
        assert_eq!(
            queries.lock().unwrap().len(),
            1,
            "Initial search emitted a redundant request"
        );
        if let Ok(directory) = std::env::var("TGRUST_UI_SCREENSHOT_DIR") {
            let source = dialog.native().unwrap().upcast::<gtk::Widget>();
            let paintable = gtk::WidgetPaintable::new(Some(&source));
            let mut node = None;
            settle(|| {
                let snapshot = gtk::Snapshot::new();
                paintable.snapshot(
                    &snapshot,
                    f64::from(source.width()),
                    f64::from(source.height()),
                );
                node = snapshot.to_node();
                node.is_some()
            });
            dialog
                .native()
                .unwrap()
                .renderer()
                .unwrap()
                .render_texture(node.unwrap(), None)
                .save_to_png(std::path::Path::new(&directory).join("admin-log-subjects.png"))
                .unwrap();
        }
        deleted.set_expanded(true);
        settle(|| {
            assert!(
                deleted.parent().is_some(),
                "The event row was replaced during expansion; requests={:?}",
                queries.lock().unwrap()
            );
            widgets(&dialog).iter().any(|widget| {
                widget
                    .downcast_ref::<gtk::Label>()
                    .is_some_and(|label| label.text() == "Вымышленный текст" && label.is_mapped())
            })
        });
        let filter = widgets(&dialog)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .find(|button| {
                button.tooltip_text().as_deref() == Some("Действия исполнителя — Бот модерации")
            })
            .unwrap();
        assert!(filter.grab_focus());
        filter.emit_clicked();
        settle(|| {
            queries
                .lock()
                .unwrap()
                .last()
                .is_some_and(|query| query.actor == Some(1))
        });
        assert_eq!(
            queries.lock().unwrap().last().unwrap().actor,
            Some(1),
            "Filtered by the message author instead of the actor"
        );
        let search = widgets(&dialog)
            .into_iter()
            .find_map(|widget| widget.downcast::<gtk::SearchEntry>().ok())
            .unwrap();
        search.set_text("Анна");
        settle(|| {
            queries
                .lock()
                .unwrap()
                .last()
                .is_some_and(|query| query.text == "Анна" && query.actor == Some(1))
        });
        dialog.close();
        settle(|| window.visible_dialog().is_none());
        window.close();
        crate::test_windows::close_application_window(&window);
    });
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn deleted_text_exposes_a_confirmed_copy_action() {
    gtk::test_synced(|| {
        adw::init().unwrap();
        let app = adw::Application::builder()
            .application_id("io.github.skae798.tgrust.AdminLogCopy")
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gtk::gio::Cancellable>).unwrap();
        let anchor = gtk::Button::with_label("Недавние действия");
        let window = adw::ApplicationWindow::builder()
            .application(&app)
            .default_width(360)
            .default_height(720)
            .content(&anchor)
            .build();
        window.present();
        settle(|| anchor.is_mapped());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let source = crate::model::DeletedTextCopy {
            original_sender: Some(7),
            target: (-1000000000100_i64).into(),
            event: 50,
            message: 10,
            date: 1_800_000_000,
            preview: "Вымышленный текст".into(),
            text: "Вымышленный текст".into(),
            entities: vec![],
        };
        let expected = source.clone();
        let submitted = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(
            crate::model::DeletedTextCopy,
            i64,
        )>::new()));
        let posted = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::<
            i64,
            Vec<crate::model::Message>,
        >::new()));
        let delivered = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        open(
            &anchor,
            AdminLogContext {
                thumbnail: Box::new(|_, _| {}),
                file: Box::new(|_, _, _| {}),
                runtime: runtime.handle().clone(),
                avatar: Box::new(|_, _| {}),
                copy: Some(CopyContext {
                    prepare: Box::new(|_| Box::pin(async { Ok(()) })),
                    send: Box::new({
                        let submitted = submitted.clone();
                        let posted = posted.clone();
                        move |source, id| {
                            let submitted = submitted.clone();
                            let posted = posted.clone();
                            Box::pin(async move {
                                tokio::time::sleep(Duration::from_millis(30)).await;
                                let first = {
                                    let mut calls = submitted.lock().unwrap();
                                    calls.push((source.clone(), id));
                                    calls.len() == 1
                                };
                                let messages = posted
                                    .lock()
                                    .unwrap()
                                    .entry(id)
                                    .or_insert_with(|| {
                                        let mut message =
                                            crate::demo::poll_message(5000, Default::default());
                                        message.poll = None;
                                        message.text = source.text.clone();
                                        vec![message]
                                    })
                                    .clone();
                                if first {
                                    anyhow::bail!("Synthetic acknowledgement lost");
                                }
                                Ok(messages)
                            })
                        }
                    }),
                    delivered: Box::new({
                        let delivered = delivered.clone();
                        move |_, _| {
                            delivered.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        }
                    }),
                }),
                load: Box::new(move |_, _| {
                    let source = source.clone();
                    Box::pin(async move {
                        Ok(AdminLogPage::new(
                            vec![AdminLogEntry {
                                files: vec![],
                                id: 50,
                                date: source.date,
                                actor: AdminLogActor {
                                    filter_id: None,
                                    name: "Бот модерации".into(),
                                    avatar: None,
                                },
                                action: "Сообщение удалено".into(),
                                subject: Some("Автор сообщения: Анна".into()),
                                details: Some(source.preview.clone()),
                                deleted_text: Some(source),
                            }],
                            None,
                        ))
                    })
                }),
            },
        );
        let dialog = window.visible_dialog().unwrap();
        settle(|| row(&dialog, "Сообщение удалено").is_some());
        row(&dialog, "Сообщение удалено")
            .unwrap()
            .set_expanded(true);
        settle(|| {
            widgets(&dialog)
                .iter()
                .any(|widget| widget.widget_name() == "admin-log-copy-50" && widget.is_mapped())
        });
        let copy = widgets(&dialog)
            .into_iter()
            .find(|widget| widget.widget_name() == "admin-log-copy-50")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        let confirmation = || {
            window
                .visible_dialog()
                .filter(|dialog| dialog.widget_name() == "admin-log-copy-confirmation")
        };
        let respond = |label: &str| {
            let dialog = confirmation().unwrap();
            widgets(&dialog)
                .into_iter()
                .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
                .find(|button| button.label().as_deref() == Some(label))
                .unwrap()
                .emit_clicked();
        };
        copy.emit_clicked();
        copy.emit_clicked();
        assert!(!copy.is_sensitive());
        settle(|| confirmation().is_some());
        assert!(
            submitted.lock().unwrap().is_empty(),
            "Copy sent before confirmation"
        );
        respond("Отмена");
        settle(|| copy.is_sensitive() && confirmation().is_none());
        assert!(submitted.lock().unwrap().is_empty());
        copy.emit_clicked();
        settle(|| confirmation().is_some());
        respond("Отправить копию");
        settle(|| copy.is_sensitive() && confirmation().is_none());
        assert_eq!(submitted.lock().unwrap().len(), 1);
        assert_eq!(posted.lock().unwrap().len(), 1);
        copy.emit_clicked();
        settle(|| confirmation().is_some());
        respond("Отправить копию");
        settle(|| delivered.load(std::sync::atomic::Ordering::SeqCst) == 1);
        let calls = submitted.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0, expected);
        assert_eq!(
            calls[0].1, calls[1].1,
            "Retry changed the Telegram operation ID"
        );
        assert_eq!(
            posted.lock().unwrap().len(),
            1,
            "A lost acknowledgement produced a duplicate copy"
        );
        assert!(!copy.is_sensitive());
        assert_eq!(copy.label().as_deref(), Some("Копия отправлена"));
        window.close();
        crate::test_windows::close_application_window(&window);
    });
}

fn open_pending_copy(
    anchor: &gtk::Button,
    runtime: &tokio::runtime::Runtime,
    copy: CopyContext,
) -> adw::Dialog {
    let source = crate::model::DeletedTextCopy {
        original_sender: Some(7),
        target: (-1000000000100_i64).into(),
        event: 50,
        message: 10,
        date: 1_800_000_000,
        preview: "Ожидающий вымышленный текст".into(),
        text: "Ожидающий вымышленный текст".into(),
        entities: vec![],
    };
    open(
        anchor,
        AdminLogContext {
            thumbnail: Box::new(|_, _| {}),
            file: Box::new(|_, _, _| {}),
            runtime: runtime.handle().clone(),
            avatar: Box::new(|_, _| {}),
            copy: Some(copy),
            load: Box::new(move |_, _| {
                let source = source.clone();
                Box::pin(async move {
                    Ok(AdminLogPage::new(
                        vec![AdminLogEntry {
                            files: vec![],
                            id: 50,
                            date: source.date,
                            actor: AdminLogActor {
                                filter_id: None,
                                name: "Модератор".into(),
                                avatar: None,
                            },
                            action: "Сообщение удалено".into(),
                            subject: None,
                            details: None,
                            deleted_text: Some(source),
                        }],
                        None,
                    ))
                })
            }),
        },
    );
    let window = anchor
        .root()
        .unwrap()
        .downcast::<adw::ApplicationWindow>()
        .unwrap();
    let dialog = window.visible_dialog().unwrap();
    settle(|| row(&dialog, "Сообщение удалено").is_some());
    row(&dialog, "Сообщение удалено")
        .unwrap()
        .set_expanded(true);
    settle(|| {
        widgets(&dialog)
            .iter()
            .any(|widget| widget.widget_name() == "admin-log-copy-50" && widget.is_mapped())
    });
    dialog
}

#[test]
#[ignore = "requires an isolated graphical display"]
fn closing_the_log_or_window_cancels_owned_copy_waits() {
    gtk::test_synced(|| {
        adw::init().unwrap();
        let app = adw::Application::builder()
            .application_id("io.github.skae798.tgrust.CopyCancel")
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gtk::gio::Cancellable>).unwrap();
        let anchor = gtk::Button::with_label("Журнал");
        let window = adw::ApplicationWindow::builder()
            .application(&app)
            .content(&anchor)
            .default_width(360)
            .default_height(720)
            .build();
        window.present();
        settle(|| anchor.is_mapped());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (release, wait) = tokio::sync::oneshot::channel::<()>();
        let wait = std::sync::Arc::new(std::sync::Mutex::new(Some(wait)));
        let started = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let log = open_pending_copy(
            &anchor,
            &runtime,
            CopyContext {
                prepare: Box::new({
                    let started = started.clone();
                    move |_| {
                        let wait = wait.lock().unwrap().take().unwrap();
                        let started = started.clone();
                        Box::pin(async move {
                            started.store(true, std::sync::atomic::Ordering::SeqCst);
                            let _ = wait.await;
                            Ok(())
                        })
                    }
                }),
                send: Box::new(|_, _| Box::pin(async { anyhow::bail!("Unexpected send") })),
                delivered: Box::new(|_, _| panic!("Unexpected delivery")),
            },
        );
        widgets(&log)
            .into_iter()
            .find(|widget| widget.widget_name() == "admin-log-copy-50")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap()
            .emit_clicked();
        settle(|| started.load(std::sync::atomic::Ordering::SeqCst));
        log.force_close();
        settle(|| release.is_closed() && window.visible_dialog().is_none());
        drop(log);
        let (release, wait) = tokio::sync::oneshot::channel::<()>();
        let wait = std::sync::Arc::new(std::sync::Mutex::new(Some(wait)));
        let started = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let log = open_pending_copy(
            &anchor,
            &runtime,
            CopyContext {
                prepare: Box::new(|_| Box::pin(async { Ok(()) })),
                send: Box::new({
                    let started = started.clone();
                    move |_, _| {
                        let wait = wait.lock().unwrap().take().unwrap();
                        let started = started.clone();
                        Box::pin(async move {
                            started.store(true, std::sync::atomic::Ordering::SeqCst);
                            let _ = wait.await;
                            Ok(Vec::new())
                        })
                    }
                }),
                delivered: Box::new(|_, _| panic!("Closed copy reached UI")),
            },
        );
        widgets(&log)
            .into_iter()
            .find(|widget| widget.widget_name() == "admin-log-copy-50")
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap()
            .emit_clicked();
        settle(|| {
            window
                .visible_dialog()
                .is_some_and(|dialog| dialog.widget_name() == "admin-log-copy-confirmation")
        });
        widgets(&window.visible_dialog().unwrap())
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .find(|button| button.label().as_deref() == Some("Отправить копию"))
            .unwrap()
            .emit_clicked();
        settle(|| started.load(std::sync::atomic::Ordering::SeqCst));
        window.close();
        settle(|| release.is_closed());
        crate::test_windows::close_application_window(&window);
    });
}
