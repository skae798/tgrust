use super::*;
use crate::audio::{InlinePlayer, Mix};
use crate::media_viewer::action_button;
use crate::playback_controls::time_label;

pub(super) struct Panel {
    pub root: gtk::Box,
    title: gtk::Label,
    time: gtk::Label,
    position: gtk::Scale,
    prev: gtk::Button,
    next: gtk::Button,
    play: gtk::Button,
    close: gtk::Button,
    shuffle: gtk::ToggleButton,
    repeat: gtk::ToggleButton,
    volume: gtk::Scale,
    bands: [gtk::Scale; 3],
    order: RefCell<Vec<i64>>,
    playlist: gtk::Button,
    compact: RefCell<Vec<glib::WeakRef<adw::ToolbarView>>>,
    ended: Cell<bool>,
}

fn scale(title: &str, min: f64, max: f64, value: f64, step: f64) -> gtk::Scale {
    let s = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, step);
    s.set_value(value);
    s.set_draw_value(false);
    s.set_hexpand(true);
    s.set_tooltip_text(Some(title));
    s.update_property(&[gtk::accessible::Property::Label(title)]);
    s
}
fn mode(icon: &str, hint: &str) -> gtk::ToggleButton {
    let b = gtk::ToggleButton::builder()
        .icon_name(icon)
        .tooltip_text(hint)
        .build();
    b.update_property(&[gtk::accessible::Property::Label(hint)]);
    b
}
impl Panel {
    pub fn new(demo: bool) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.set_visible(false);
        root.add_css_class("composer");
        root.add_css_class("audio-panel");
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let title = gtk::Label::builder()
            .xalign(0.)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .single_line_mode(true)
            .css_classes(["heading"])
            .build();
        let time = gtk::Label::builder()
            .css_classes(["caption", "numeric"])
            .build();
        let close = action_button("window-close-symbolic", "Остановить и закрыть плеер");
        close.add_css_class("flat");
        let playlist = action_button("view-list-symbolic", "Музыка профиля");
        playlist.add_css_class("flat");
        top.append(&playlist);
        top.append(&title);
        top.append(&time);
        top.append(&close);
        root.append(&top);
        let position = scale("Позиция воспроизведения", 0., 1., 0., 0.001);
        root.append(&position);
        let controls = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        controls.set_halign(gtk::Align::Center);
        let prev = action_button("media-skip-backward-symbolic", "Предыдущая запись");
        let next = action_button("media-skip-forward-symbolic", "Следующая запись");
        let play = action_button("media-playback-start-symbolic", "Воспроизвести");
        play.add_css_class("suggested-action");
        play.add_css_class("circular");
        let repeat = mode("media-playlist-repeat-symbolic", "Повторять текущую запись");
        let shuffle = mode("media-playlist-shuffle-symbolic", "Случайный порядок");
        let volume = scale("Громкость", 0., 1., 1., 0.01);
        volume.set_size_request(160, -1);
        volume.set_draw_value(true);
        volume.set_format_value_func(|_, v| format!("{:.0} %", 100. * v));
        let bands = ["Низкие", "Средние", "Высокие"].map(|name| scale(name, -12., 12., 0., 1.));
        let eq = gtk::Box::new(gtk::Orientation::Vertical, 4);
        eq.set_size_request(208, -1);
        eq.append(&gtk::Label::new(Some("Эквалайзер")));
        for b in &bands {
            b.set_draw_value(true);
            b.set_format_value_func(|_, v| format!("{v:+.0} дБ"));
            b.add_mark(0., gtk::PositionType::Bottom, None);
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            row.append(&gtk::Label::new(b.tooltip_text().as_deref()));
            row.append(b);
            eq.append(&row);
        }
        let reset = gtk::Button::with_label("Сбросить настройки");
        let sliders = bands.clone();
        reset.connect_clicked(move |_| {
            for s in &sliders {
                s.set_value(0.);
            }
        });
        eq.append(&reset);
        let menu = |icon: &str, title: &str, child: &gtk::Widget| {
            let pop = gtk::Popover::builder().child(child).build();
            let button = gtk::MenuButton::builder()
                .icon_name(icon)
                .tooltip_text(title)
                .popover(&pop)
                .build();
            button.update_property(&[gtk::accessible::Property::Label(title)]);
            button
        };
        let sound = menu(
            "audio-volume-high-symbolic",
            "Громкость",
            volume.upcast_ref(),
        );
        volume.connect_value_changed(glib::clone!(
            #[weak]
            sound,
            move |slider| {
                let icon = match slider.value() {
                    0. => "audio-volume-muted-symbolic",
                    v if v < 0.33 => "audio-volume-low-symbolic",
                    v if v < 0.67 => "audio-volume-medium-symbolic",
                    _ => "audio-volume-high-symbolic",
                };
                sound.set_icon_name(icon);
            }
        ));
        let levels = crate::playback_volume::levels(demo);
        volume.set_value(levels.audio());
        volume.connect_value_changed(move |slider| levels.set_audio(slider.value()));
        let equalizer = menu("preferences-system-symbolic", "Эквалайзер", eq.upcast_ref());
        let sliders = gtk::DrawingArea::builder()
            .content_width(16)
            .content_height(16)
            .build();
        sliders.set_draw_func(|widget, cr, w, h| {
            let color = widget.color();
            cr.set_source_rgba(
                color.red().into(),
                color.green().into(),
                color.blue().into(),
                color.alpha().into(),
            );
            cr.translate(f64::from((w - 16) / 2), f64::from((h - 16) / 2));
            for (x, y) in [(2., 9.), (7., 3.), (12., 7.)] {
                cr.rectangle(x, 1., 2., 14.);
                cr.rectangle(x - 1., y, 4., 4.);
            }
            let _ = cr.fill();
        });
        equalizer.set_child(Some(&sliders));
        for b in [
            shuffle.upcast_ref::<gtk::Widget>(),
            prev.upcast_ref(),
            play.upcast_ref(),
            next.upcast_ref(),
            repeat.upcast_ref(),
            sound.upcast_ref(),
            equalizer.upcast_ref(),
        ] {
            if b != play.upcast_ref::<gtk::Widget>() {
                b.add_css_class("flat");
            }
            controls.append(b);
        }
        root.append(&controls);
        Self {
            root,
            title,
            time,
            position,
            prev,
            next,
            play,
            close,
            repeat,
            shuffle,
            volume,
            bands,
            playlist,
            compact: Default::default(),
            order: Default::default(),
            ended: Cell::new(false),
        }
    }
    fn mix(&self) -> Mix {
        Mix {
            volume: self.volume.value(),
            bands: std::array::from_fn(|i| self.bands[i].value()),
        }
    }
    fn update(&self, p: &InlinePlayer) {
        let status = p.status().unwrap_or_default();
        let (icon, hint) = if p.is_loading() {
            ("process-stop-symbolic", "Отменить загрузку")
        } else if p.failed() {
            ("view-refresh-symbolic", "Повторить загрузку")
        } else if status.playing {
            ("media-playback-pause-symbolic", "Пауза")
        } else {
            ("media-playback-start-symbolic", "Воспроизвести")
        };
        if self.play.tooltip_text().as_deref() != Some(hint) {
            self.play.set_icon_name(icon);
            self.play.set_tooltip_text(Some(hint));
            self.play
                .update_property(&[gtk::accessible::Property::Label(hint)]);
        }
        self.time.set_text(&if p.is_loading() {
            "Загрузка…".into()
        } else if p.failed() {
            "Ошибка".into()
        } else {
            format!(
                "{} / {}",
                time_label(status.position),
                time_label(status.duration)
            )
        });
        self.position
            .set_sensitive(status.seekable && status.duration > 0);
        self.position
            .set_value(status.position as f64 / status.duration.max(1) as f64);
        for band in &self.bands {
            band.set_sensitive(status.equalizer);
        }
    }
}

impl Ui {
    fn show_panel(self: &Rc<Self>, visible: bool) {
        if visible == self.panel.root.is_visible() {
            return;
        }
        if self.loaded.get() && self.scroll.is_mapped() && self.history_scroll.get().is_none() {
            self.set_history_position(if self.follow_live_history() {
                HistoryScroll::Bottom
            } else {
                self.history_position()
            });
        }
        self.panel.root.set_visible(visible);
    }
    pub(super) fn stop_voice(self: &Rc<Self>) {
        if self
            .inline_audio
            .borrow()
            .as_ref()
            .is_some_and(|a| a.media == PlayableMedia::Voice)
        {
            self.stop_audio();
        }
    }

    pub(super) fn pause_for_video(self: &Rc<Self>) {
        // Keep the profile queue available while the viewer has the audio focus.
        if matches!(self.playing_origin(), Some(AudioOrigin::Profile(_)))
            && let Some(player) = self.player()
            && !player.is_loading()
        {
            if player.status().is_some_and(|s| s.playing) {
                player.toggle()
            }
        } else {
            self.stop_audio();
        }
    }

    pub(super) fn stop_audio(self: &Rc<Self>) {
        self.inline_audio.take();
        self.show_panel(false);
        self.mark_song();
        self.panel.order.borrow_mut().clear();
    }
    pub(super) fn player(&self) -> Option<Rc<InlinePlayer>> {
        self.inline_audio
            .borrow()
            .as_ref()
            .map(|a| a.player.clone())
    }
    pub(super) fn connect_panel(self: &Rc<Self>) {
        let p = &self.panel;
        p.playlist.connect_clicked(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            move |_| ui.open_music()
        ));
        if let Some(window) = self.window.upgrade() {
            window.connect_visible_dialog_notify(glib::clone!(
                #[weak(rename_to=ui)]
                self,
                move |w| {
                    if let Some(toolbar) = w
                        .visible_dialog()
                        .and_then(|d| d.child())
                        .and_downcast::<adw::ToolbarView>()
                    {
                        ui.compact_player(&toolbar);
                    }
                }
            ));
            self.player_keys(&window);
        }
        p.close.connect_clicked(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            move |_| ui.stop_audio()
        ));
        p.play.connect_clicked(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            move |_| {
                if let Some(player) = ui.player() {
                    if player.is_loading() {
                        ui.stop_audio();
                    } else {
                        player.toggle();
                    }
                }
            }
        ));
        for (b, forward) in [(&p.prev, false), (&p.next, true)] {
            b.connect_clicked(glib::clone!(
                #[weak(rename_to=ui)]
                self,
                move |_| ui.step_audio(forward)
            ));
        }
        p.shuffle.connect_toggled(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            move |_| {
                ui.panel.order.borrow_mut().clear();
                ui.refresh_audio_order();
            }
        ));
        p.position.connect_change_value(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, _, v| {
                if let Some(player) = ui.player() {
                    player.seek(v);
                }
                glib::Propagation::Proceed
            }
        ));
        for s in p.bands.iter().chain([&p.volume]) {
            s.connect_value_changed(glib::clone!(
                #[weak(rename_to=ui)]
                self,
                move |_| {
                    if let Some(player) = ui.player() {
                        player.set_mix(ui.panel.mix());
                    }
                }
            ));
        }
    }
    pub(super) fn audio_available(&self, m: &Message) -> bool {
        !m.ephemeral
            && matches!(
                m.playback,
                Some(PlayableMedia::Voice | PlayableMedia::Audio)
            )
            && self.audio_cards.borrow().contains_key(&m.id)
            && self.media_visible(m)
    }
    pub(super) fn refresh_audio_order(&self) {
        let Some(origin) = self.inline_audio.borrow().as_ref().map(|a| a.origin) else {
            return;
        };
        let (id, mut ids): (i64, Vec<i64>) = match origin {
            AudioOrigin::Profile(id) => {
                (id, self.music.songs.borrow().iter().map(|t| t.id).collect())
            }
            AudioOrigin::Message(chat, id) if self.selection.get() == Some(chat) => (
                i64::from(id),
                self.messages
                    .borrow()
                    .values()
                    .filter(|m| self.audio_available(m))
                    .map(|m| i64::from(m.id))
                    .collect(),
            ),
            AudioOrigin::Message(_, id) => (i64::from(id), vec![i64::from(id)]),
        };
        let mut order = self.panel.order.borrow_mut();
        if self.panel.shuffle.is_active() {
            let available: HashSet<_> = ids.iter().copied().collect();
            order.retain(|old| available.contains(old));
            if order.is_empty() && ids.contains(&id) {
                order.push(id);
            }
            let queued: HashSet<_> = order.iter().copied().collect();
            ids.retain(|id| !queued.contains(id));
            for i in (1..ids.len()).rev() {
                let j = getrandom::u32().unwrap_or(0) as usize % (i + 1);
                ids.swap(i, j);
            }
            order.extend(ids);
        } else {
            *order = ids;
        }
        let index = order.iter().position(|x| *x == id);
        self.panel.prev.set_sensitive(index.is_some_and(|i| i > 0));
        self.panel
            .next
            .set_sensitive(index.is_some_and(|i| i + 1 < order.len()));
    }
    pub(super) fn compact_player(self: &Rc<Self>, toolbar: &adw::ToolbarView) {
        if self
            .panel
            .compact
            .borrow()
            .iter()
            .any(|weak| weak.upgrade().as_ref() == Some(toolbar))
        {
            return;
        }
        self.panel
            .compact
            .borrow_mut()
            .retain(|w| w.upgrade().is_some());
        self.panel.compact.borrow_mut().push(toolbar.downgrade());
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        row.set_widget_name("compact-player");
        row.add_css_class("composer");
        row.add_css_class("audio-panel");
        let title = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .hexpand(true)
            .xalign(0.)
            .single_line_mode(true)
            .build();
        self.panel
            .title
            .bind_property("label", &title, "label")
            .sync_create()
            .build();
        row.append(&title);
        for original in [
            &self.panel.prev,
            &self.panel.play,
            &self.panel.next,
            &self.panel.close,
        ] {
            let button = gtk::Button::new();
            button.add_css_class("flat");
            for prop in ["icon-name", "sensitive", "tooltip-text"] {
                original
                    .bind_property(prop, &button, prop)
                    .sync_create()
                    .build();
            }
            button.connect_clicked(glib::clone!(
                #[weak]
                original,
                move |_| original.emit_clicked()
            ));
            row.append(&button);
        }
        let controls = gtk::Box::new(gtk::Orientation::Vertical, 6);
        controls.set_size_request(208, -1);
        let time = gtk::Label::new(None);
        self.panel
            .time
            .bind_property("label", &time, "label")
            .sync_create()
            .build();
        controls.append(&time);
        let position = scale("Позиция воспроизведения", 0., 1., 0., 0.001);
        position.set_adjustment(&self.panel.position.adjustment());
        self.panel
            .position
            .bind_property("sensitive", &position, "sensitive")
            .sync_create()
            .build();
        position.connect_change_value(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, _, v| {
                if let Some(player) = ui.player() {
                    player.seek(v)
                }
                glib::Propagation::Proceed
            }
        ));
        controls.append(&position);
        controls.append(&gtk::Label::new(Some("Громкость")));
        let volume = scale("Громкость", 0., 1., 1., 0.01);
        volume.set_adjustment(&self.panel.volume.adjustment());
        controls.append(&volume);
        for original in [&self.panel.shuffle, &self.panel.repeat] {
            let mode = gtk::CheckButton::with_label(&original.tooltip_text().unwrap_or_default());
            original
                .bind_property("active", &mode, "active")
                .bidirectional()
                .sync_create()
                .build();
            controls.append(&mode);
        }
        let menu = gtk::MenuButton::builder()
            .icon_name("audio-volume-high-symbolic")
            .tooltip_text("Громкость и воспроизведение")
            .popover(&gtk::Popover::builder().child(&controls).build())
            .build();
        menu.add_css_class("flat");
        row.append(&menu);
        self.panel
            .root
            .bind_property("visible", &row, "visible")
            .sync_create()
            .build();
        toolbar.add_bottom_bar(&row);
    }

    fn player_keys(self: &Rc<Self>, window: &adw::ApplicationWindow) {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, mods| {
                use gtk::gdk::{Key, ModifierType};
                if !ui.panel.root.is_visible() {
                    return glib::Propagation::Proceed;
                }
                let button = match key {
                    Key::AudioPlay | Key::AudioPause => &ui.panel.play,
                    Key::AudioNext => &ui.panel.next,
                    Key::AudioPrev => &ui.panel.prev,
                    Key::AudioStop => &ui.panel.close,
                    Key::space
                        if mods.contains(ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK) =>
                    {
                        &ui.panel.play
                    }
                    _ => return glib::Propagation::Proceed,
                };
                if button.is_sensitive() {
                    button.emit_clicked()
                }
                glib::Propagation::Stop
            }
        ));
        window.add_controller(keys);
    }

    fn step_audio(self: &Rc<Self>, forward: bool) {
        let Some(origin) = self.inline_audio.borrow().as_ref().map(|a| a.origin) else {
            return;
        };
        self.refresh_audio_order();
        let id = match origin {
            AudioOrigin::Message(_, id) => i64::from(id),
            AudioOrigin::Profile(id) => id,
        };
        let Some(target) = neighbor(&self.panel.order.borrow(), id, forward) else {
            return;
        };
        let AudioOrigin::Message(chat, _) = origin else {
            self.play_song(target);
            return;
        };
        let Ok(target) = i32::try_from(target) else {
            return;
        };
        let media = self
            .messages
            .borrow()
            .get(&target)
            .filter(|m| self.audio_available(m))
            .and_then(|m| m.playback);
        if let Some(media) = media {
            self.open_playback(chat, target, media);
        }
    }
    pub(super) fn start_audio(
        self: &Rc<Self>,
        context: crate::media_viewer::PlaybackContext,
        card: crate::audio::AudioCard,
        chat: i64,
        id: i32,
        media: PlayableMedia,
    ) {
        let Some(title) = self.messages.borrow().get(&id).map(|m| {
            if media == PlayableMedia::Voice {
                format!("Голосовое · {}", m.sender)
            } else {
                let info = m.audio.as_ref();
                let name = info
                    .and_then(|a| a.title.as_deref())
                    .or(m.attachment.as_deref())
                    .unwrap_or("Аудио");
                info.and_then(|a| a.performer.as_ref())
                    .map_or_else(|| name.to_owned(), |artist| format!("{artist} · {name}"))
            }
        }) else {
            return;
        };
        self.begin_audio(context, Some(card), AudioOrigin::Message(chat, id), title);
    }

    pub(super) fn begin_audio(
        self: &Rc<Self>,
        context: crate::media_viewer::PlaybackContext,
        card: Option<crate::audio::AudioCard>,
        origin: AudioOrigin,
        title: String,
    ) {
        let media = context.media;
        self.inline_audio.take();
        self.panel.title.set_text(&title);
        self.panel.title.set_tooltip_text(Some(&title));
        self.panel.ended.set(false);
        let player = InlinePlayer::open(
            context,
            card,
            self.toasts.clone(),
            self.panel.mix(),
            glib::clone!(
                #[weak(rename_to=ui)]
                self,
                move |player| {
                    ui.panel.update(player);
                    let ended = player.status().is_some_and(|s| s.ended);
                    if !ui.panel.ended.replace(ended) && ended && !player.failed() {
                        if ui.panel.repeat.is_active() {
                            if let Some(active) = ui.player() {
                                active.toggle();
                            }
                        } else {
                            ui.step_audio(true);
                        }
                    }
                }
            ),
        );
        self.inline_audio.replace(Some(InlineAudio {
            origin,
            media,
            player,
        }));
        self.show_panel(true);
        self.mark_song();
        self.refresh_audio_order();
    }
}
fn neighbor<T: Copy + Eq>(ids: &[T], id: T, forward: bool) -> Option<T> {
    let i = ids.iter().position(|x| *x == id)?;
    ids.get(if forward { i + 1 } else { i.checked_sub(1)? })
        .copied()
}

impl Ui {
    pub(super) fn media_visible(&self, m: &Message) -> bool {
        m.media_spoiler
            .is_none_or(|s| self.revealed_media_spoilers.borrow().get(&m.id) == Some(&s))
    }
    pub(super) fn gallery_ids(&self) -> Vec<i32> {
        self.messages
            .borrow()
            .values()
            .filter(|m| {
                !m.ephemeral
                    && m.sticker.is_none()
                    && m.poll.is_none()
                    && self.media_visible(m)
                    && (m.photo_preview || matches!(m.playback, Some(PlayableMedia::Video { .. })))
            })
            .map(|m| m.id)
            .collect()
    }
    pub(super) fn gallery(
        self: &Rc<Self>,
        window: &adw::Window,
        header: &adw::HeaderBar,
        chat: i64,
        id: i32,
    ) {
        let Some(target) = self.conversation().filter(|t| t.chat == chat) else {
            return;
        };
        let ids = self.gallery_ids();
        let Some(index) = ids.iter().position(|i| *i == id) else {
            return;
        };
        if ids.len() < 2 {
            return;
        }
        let generation = self.media_generation.get();
        let back = action_button("go-previous-symbolic", "Предыдущее вложение (Page Up)");
        let next = action_button("go-next-symbolic", "Следующее вложение (Page Down)");
        for (b, forward) in [(&back, false), (&next, true)] {
            header.pack_start(b);
            b.set_sensitive(neighbor(&ids, id, forward).is_some());
            b.connect_clicked(glib::clone!(
                #[weak(rename_to=ui)]
                self,
                #[weak]
                window,
                move |_| {
                    if ui.conversation() != Some(target) || ui.media_generation.get() != generation
                    {
                        return;
                    }
                    let Some(other) = neighbor(&ui.gallery_ids(), id, forward) else {
                        return;
                    };
                    let video = ui.messages.borrow().get(&other).and_then(|m| m.playback);
                    if let Some(media @ PlayableMedia::Video { .. }) = video {
                        ui.play_in(chat, other, media, Some(window));
                    } else {
                        ui.photo_in(chat, other, Some(window));
                    }
                }
            ));
        }
        let counter = gtk::Label::new(Some(&format!("{} / {}", index + 1, ids.len())));
        counter.add_css_class("caption");
        header.pack_start(&counter);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let photo = self
            .messages
            .borrow()
            .get(&id)
            .is_some_and(|m| m.photo_preview);
        keys.connect_key_pressed(move |_, key, _, mods| {
            use gtk::gdk::Key;
            if !mods.is_empty() {
                return glib::Propagation::Proceed;
            }
            let button = if key == Key::Page_Up || (photo && key == Key::Left) {
                &back
            } else if key == Key::Page_Down || (photo && key == Key::Right) {
                &next
            } else {
                return glib::Propagation::Proceed;
            };
            if button.is_sensitive() {
                button.emit_clicked();
            }
            glib::Propagation::Stop
        });
        window.content().unwrap().add_controller(keys);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::bot_tests::{scene_at_width, settle};
    use crate::ui::menu_tests::{find_button, snapshot};

    #[test]
    fn queue_keeps_bounds_and_rejects_removed_tracks() {
        let queue = [42, 7, 88];
        assert_eq!(neighbor(&queue, 42, false), None);
        assert_eq!(neighbor(&queue, 42, true), Some(7));
        assert_eq!(neighbor(&queue, 88, true), None);
        assert_eq!(neighbor(&queue, 88, false), Some(7));
        assert_eq!(neighbor(&queue, 99, true), None);
    }
    #[test]
    #[ignore = "requires isolated GTK and GStreamer"]
    fn player_panel_narrow_mixed_queue() {
        gtk::test_synced(|| {
            let (window, ui, _) = scene_at_width("io.github.skae798.tgrust.Panel", 360);
            gtk::Settings::default()
                .unwrap()
                .set_gtk_enable_animations(false);
            ui.show_chat(5, None);
            settle(|| ui.audio_cards.borrow().contains_key(&3));
            ui.open_playback(5, 1, PlayableMedia::Audio);
            let status = || ui.player().and_then(|p| p.status()).unwrap_or_default();
            let panel = &ui.panel;
            settle(|| panel.root.is_mapped() && status().position > 0);
            assert!(status().equalizer && status().seekable);
            assert!(panel.next.is_sensitive() && !panel.prev.is_sensitive());
            panel.play.emit_clicked();
            settle(|| !status().playing);
            panel.volume.set_value(0.35);
            assert_eq!(Panel::new(true).volume.value(), 0.35);
            panel.bands[1].set_value(5.);
            assert_eq!(panel.mix().bands, [0., 5., 0.]);
            assert!(window.width() <= 360, "window width {}", window.width());
            snapshot(&window, "player-narrow");
            panel.shuffle.set_active(true);
            panel.next.emit_clicked();
            settle(|| {
                status().playing
                    && ui.inline_audio.borrow().as_ref().unwrap().origin
                        == AudioOrigin::Message(5, 3)
            });
            assert!(panel.prev.is_sensitive() && !panel.next.is_sensitive());
            let app = window.application().unwrap();
            gtk::prelude::ActionGroupExt::activate_action(&app, "pult", None);
            settle(|| window.has_css_class("tgrust-pult"));
            panel.repeat.set_active(true);
            settle(|| panel.repeat.is_active() && status().position > 150_000);
            snapshot(&window, "player-pult");
            ui.player().unwrap().seek(0.85);
            settle(|| status().position > 3_000_000);
            settle(|| status().playing && status().position < 1_000_000);
            panel.repeat.set_active(false);
            panel.prev.emit_clicked();
            settle(|| {
                status().playing
                    && ui.inline_audio.borrow().as_ref().unwrap().origin
                        == AudioOrigin::Message(5, 1)
            });
            ui.player().unwrap().seek(0.95);
            settle(|| {
                ui.inline_audio.borrow().as_ref().unwrap().origin == AudioOrigin::Message(5, 3)
            });
            ui.show_chat(1, None);
            assert!(!panel.root.is_visible() && ui.player().is_none());
            window.close();
        });
    }
    #[test]
    #[ignore = "requires isolated GTK and GStreamer"]
    fn player_gallery_mixed_navigation() {
        gtk::test_synced(|| {
            let (window, ui, _) = scene_at_width("io.github.skae798.tgrust.Gallery", 360);
            gtk::Settings::default()
                .unwrap()
                .set_gtk_enable_animations(false);
            ui.show_chat(5, None);
            settle(|| ui.message_bubble(2).is_some());
            let mut photo = ui.messages.borrow()[&2].clone();
            photo.id = 4;
            photo.photo_preview = true;
            photo.playback = None;
            ui.messages.borrow_mut().insert(4, photo.clone());
            photo.id = 5;
            photo.ephemeral = true;
            ui.messages.borrow_mut().insert(5, photo.clone());
            photo.id = 6;
            photo.ephemeral = false;
            photo.media_spoiler = photo.thumbnail;
            ui.messages.borrow_mut().insert(6, photo);
            assert_eq!(ui.gallery_ids(), vec![2, 4]);
            ui.open_photo_preview(5, 4);
            let first = ui.media_viewer.upgrade().unwrap();
            settle(|| first.is_mapped() && first.width() > 0);
            snapshot(&first, "player-gallery");
            let back = find_button(&first, "Предыдущее вложение (Page Up)").unwrap();
            back.emit_clicked();
            let second = ui.media_viewer.upgrade().unwrap();
            assert_eq!(first, second);
            settle(|| second.is_mapped());
            assert_ne!(second.title().as_deref(), Some("Фотография"));
            let video_content = second.content().unwrap();
            settle(|| video_content.is_realized());
            find_button(&second, "Следующее вложение (Page Down)")
                .unwrap()
                .emit_clicked();
            let third = ui.media_viewer.upgrade().unwrap();
            assert_eq!(third, second);
            assert!(!video_content.is_realized());
            assert_eq!(third.title().as_deref(), Some("Фотография"));
            let generation = ui.media_generation.get();
            back.emit_clicked();
            assert_eq!(ui.media_generation.get(), generation);
            assert_eq!(third, ui.media_viewer.upgrade().unwrap());
            third.close();
            window.close();
        });
    }
}
