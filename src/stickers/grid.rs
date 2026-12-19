use super::*;
use crate::inline_sticker::{self, Preview};
use crate::model::StickerAnimationSource;
use std::time::Instant;

// Leave headroom for history renderers. Rotate larger packs so queued stickers
// get a turn without creating a decoder per document.
const PLAYING: usize = 6;
const INTERVAL: Duration = Duration::from_secs(4);

pub(super) struct Grid {
    scroll: gtk::ScrolledWindow,
    tiles: RefCell<Vec<Tile>>,
    start: Cell<usize>,
    rotated: Cell<Instant>,
}

struct Tile {
    button: gtk::Button,
    image: gtk::Stack,
    picture: gtk::Picture,
    id: i64,
    loaded: Cell<bool>,
    preview: Option<Preview>,
}

impl Grid {
    pub(super) fn new(scroll: gtk::ScrolledWindow) -> Self {
        Self {
            scroll,
            tiles: Default::default(),
            start: Cell::new(0),
            rotated: Cell::new(Instant::now()),
        }
    }

    pub(super) fn clear(&self) {
        self.tiles.borrow_mut().clear();
        self.start.set(0);
        self.rotated.set(Instant::now());
    }

    fn update(&self, picker: &Rc<Picker>) {
        let tiles = self.tiles.borrow();
        let mut visible = Vec::new();
        let mut priority = None;
        for tile in tiles.iter() {
            let shown = tile.button.is_mapped()
                && tile.button.height() > 0
                && tile.button.compute_bounds(&self.scroll).is_some_and(|r| {
                    r.y() < self.scroll.height() as f32 && r.y() + r.height() > 0.
                });
            if shown && !tile.loaded.replace(true) {
                picker.load_image(tile.id, &tile.image, &tile.picture);
            }
            let Some(player) = &tile.preview else {
                continue;
            };
            if !shown {
                player.set_playing(false);
                continue;
            }
            if tile
                .button
                .state_flags()
                .contains(gtk::StateFlags::PRELIGHT)
                || (priority.is_none() && tile.button.has_focus())
            {
                priority = Some(visible.len());
            }
            visible.push(player);
        }
        let count = visible.len();
        if count == 0 {
            return;
        }
        if self.rotated.get().elapsed() >= INTERVAL {
            self.start.set((self.start.get() + PLAYING) % count);
            self.rotated.set(Instant::now());
        }
        let start = self.start.get() % count;
        let mut remaining = PLAYING;
        if let Some(index) = priority {
            visible[index].set_playing(true);
            remaining -= 1;
        }
        for offset in 0..count {
            let i = (start + offset) % count;
            if Some(i) != priority {
                visible[i].set_playing(remaining > 0);
                remaining = remaining.saturating_sub(1);
            }
        }
    }
}

impl Picker {
    pub(super) fn watch_grid(self: &Rc<Self>) {
        glib::timeout_add_local(
            Duration::from_millis(140),
            glib::clone!(
                #[weak(rename_to=picker)]
                self,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    if picker.closed.get() {
                        return glib::ControlFlow::Break;
                    }
                    picker.grid.update(&picker);
                    glib::ControlFlow::Continue
                }
            ),
        );
    }

    pub(super) fn tile(
        self: &Rc<Self>,
        sticker: &Sticker,
        image: &gtk::Stack,
        picture: &gtk::Picture,
    ) -> gtk::Button {
        let id = sticker.id;
        let kind = sticker.kind;
        let (button, preview) = if kind == StickerKind::Static {
            let frame = gtk::Overlay::new();
            frame.set_size_request(92, 94);
            frame.add_overlay(image);
            (gtk::Button::builder().child(&frame).build(), None)
        } else {
            let client = self.context.client.clone();
            let (button, player) = inline_sticker::preview(
                image,
                self.context.runtime.clone(),
                Box::new(move || {
                    let client = client.clone();
                    Box::pin(async move {
                        if let Some(client) = client {
                            return tokio::time::timeout(
                                Duration::from_secs(25),
                                client.picker_animation(id, kind),
                            )
                            .await?;
                        }
                        if kind == StickerKind::Animated {
                            Ok(StickerAnimationSource::Tgs(
                                include_bytes!("../../data/demo-sticker.tgs").to_vec(),
                            ))
                        } else {
                            let (progress, _) = tokio::sync::watch::channel(Default::default());
                            Ok(StickerAnimationSource::Video(
                                crate::demo::sticker_video_preview(progress, true).await?,
                            ))
                        }
                    })
                }),
            );
            (button, Some(player))
        };
        self.grid.tiles.borrow_mut().push(Tile {
            button: button.clone(),
            image: image.clone(),
            picture: picture.clone(),
            id,
            loaded: Cell::new(false),
            preview,
        });
        button
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn settle(label: &str, mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !ready() {
            assert!(
                Instant::now() < deadline,
                "Sticker grid did not settle: {label}"
            );
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    #[test]
    #[ignore = "requires a graphical display"]
    fn narrow_grid_plays_visible_stickers_without_sending() {
        gtk::test_synced(|| {
            let app = crate::application(true);
            app.set_application_id(Some("io.github.skae798.tgrust.GridPreview"));
            app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let window = adw::ApplicationWindow::builder()
                .application(&app)
                .default_width(360)
                .default_height(720)
                .build();
            window.set_content(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
            window.present();
            gtk::prelude::ActionGroupExt::activate_action(&app, "pult", None);
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap();
            let sent = Rc::new(RefCell::new(Vec::new()));
            let attempts = sent.clone();
            let (dialog, state) = build(
                &window,
                ContextData {
                    runtime: runtime.handle().clone(),
                    client: None,
                    demo_favorites: Rc::default(),
                    demo_packs: Rc::default(),
                    send: Box::new(move |sticker, _| {
                        attempts.borrow_mut().push(sticker.id);
                        Box::pin(async { Ok(()) })
                    }),
                },
            );
            state.source.set_selected(2);
            let pack = demo_stickers(StickerSource::Recent);
            state.render(
                (4..=30)
                    .map(|id| Sticker {
                        id,
                        ..pack[(id as usize - 1) % 3].clone()
                    })
                    .collect(),
            );
            let grid = &state.grid;
            let frame = |index: usize| grid.tiles.borrow()[index].preview.as_ref().unwrap().frame();
            let mut tgs = HashSet::new();
            let mut webm = HashSet::new();
            settle("both formats advance", || {
                tgs.extend(frame(1));
                webm.extend(frame(2));
                tgs.len() >= 2 && webm.len() >= 2
            });
            let bounds = |i: usize| {
                grid.tiles.borrow()[i]
                    .button
                    .compute_bounds(&grid.scroll)
                    .unwrap()
            };
            if std::env::var_os("TGRUST_UI_SCREENSHOT_DIR").is_some() {
                let pause = |paused| {
                    for player in grid
                        .tiles
                        .borrow()
                        .iter()
                        .filter_map(|t| t.preview.as_ref())
                    {
                        player.pause_for_snapshot(paused);
                    }
                };
                pause(true);
                let started = Instant::now();
                settle("capture", || started.elapsed() > Duration::from_millis(400));
                crate::ui::menu_tests::snapshot(&window, "sticker-grid");
                pause(false);
            }
            assert!(window.width() <= 360, "width {}", window.width());
            assert_eq!(bounds(0).y(), bounds(2).y());
            assert!(bounds(3).y() > bounds(2).y());
            assert!(
                bounds(0).width() >= 88.
                    && bounds(11).y() + bounds(11).height() <= grid.scroll.height() as f32
            );
            assert!(frame(28).is_none());

            let adj = grid.scroll.vadjustment();
            adj.set_value(adj.upper());
            settle("inactive rows stop", || {
                frame(1).is_none() && frame(2).is_none()
            });
            let target = grid.tiles.borrow()[28].button.clone();
            assert!(target.grab_focus());
            settle("focused sticker starts", || frame(28).is_some());
            assert!(sent.borrow().is_empty());
            target.emit_clicked();
            settle("sent once and closed", || state.closed.get());
            assert_eq!(*sent.borrow(), vec![29]);
            assert!(grid.tiles.borrow().is_empty());
            drop(dialog);
            window.close();
        });
    }
}
