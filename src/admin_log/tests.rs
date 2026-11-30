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
                runtime: runtime.handle().clone(),
                avatar: Box::new(|_, _| {}),
                load: Box::new(move |query, _| {
                    captured.lock().unwrap().push(query);
                    Box::pin(async {
                        Ok(AdminLogPage::new(
                            vec![
                                AdminLogEntry {
                                    id: 50,
                                    date: 1_800_000_000,
                                    actor: AdminLogActor {
                                        filter_id: Some(1),
                                        name: "Бот модерации".into(),
                                        avatar: None,
                                    },
                                    action: "Сообщение удалено".into(),
                                    subject: Some("Автор сообщения: Анна".into()),
                                    details: Some("Вымышленный текст".into()),
                                },
                                AdminLogEntry {
                                    id: 49,
                                    date: 1_800_000_000,
                                    actor: AdminLogActor {
                                        filter_id: None,
                                        name: "Администратор".into(),
                                        avatar: None,
                                    },
                                    action: "Участник удалён".into(),
                                    subject: Some("Участник: Мария".into()),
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
    });
}
