use super::*;
use crate::model::MusicTrack;

pub(super) struct Library {
    pub songs: RefCell<Vec<MusicTrack>>,
    busy: Cell<bool>,
    dialog: glib::WeakRef<adw::Dialog>,
    rows: glib::WeakRef<gtk::Box>,
    status: glib::WeakRef<gtk::Label>,
    refresh: glib::WeakRef<gtk::Button>,
}

impl Library {
    pub fn new(demo: bool) -> Self {
        let songs = if demo {
            [
                ("Вечерний поезд", "Северный берег"),
                ("Длинная дорога домой через заснеженный город", "Станция 7"),
                ("Первые лучи", "Орбита"),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (title, artist))| MusicTrack {
                id: i64::from(i32::MAX) + i as i64 + 10,
                title: title.into(),
                artist: artist.into(),
                duration: 8,
                access_hash: 0,
                file_reference: Vec::new(),
            })
            .collect()
        } else {
            Vec::new()
        };
        Self {
            songs: RefCell::new(songs),
            busy: Cell::new(false),
            dialog: Default::default(),
            rows: Default::default(),
            status: Default::default(),
            refresh: Default::default(),
        }
    }

    fn busy(&self, busy: bool) {
        self.busy.set(busy);
        if let Some(refresh) = self.refresh.upgrade() {
            refresh.set_sensitive(!busy)
        }
        if let Some(rows) = self.rows.upgrade() {
            rows.set_sensitive(!busy)
        }
        if busy && let Some(status) = self.status.upgrade() {
            status.set_text("Обновление…")
        }
    }

    fn find(&self, id: i64) -> Option<MusicTrack> {
        self.songs.borrow().iter().find(|s| s.id == id).cloned()
    }
}

impl Ui {
    pub(super) fn music_viewer_controls(self: &Rc<Self>, viewer: &adw::Window) {
        if let Some(toolbar) = viewer
            .content()
            .and_downcast::<adw::ToastOverlay>()
            .and_then(|overlay| overlay.child())
            .and_downcast::<adw::ToolbarView>()
        {
            self.compact_player(&toolbar);
        }
    }

    pub(super) fn open_music(self: &Rc<Self>) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if let Some(dialog) = self.music.dialog.upgrade() {
            dialog.present(Some(&window));
            return;
        }
        let dialog = adw::Dialog::builder()
            .title("Музыка профиля")
            .content_width(450)
            .content_height(550)
            .build();
        let view = adw::ToolbarView::new();
        let header = adw::HeaderBar::new();
        let refresh = icon_button("view-refresh-symbolic", "Обновить плейлист");
        refresh.connect_clicked(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            move |_| ui.refresh_music()
        ));
        header.pack_start(&refresh);
        view.add_top_bar(&header);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 10);
        content.set_margin_start(12);
        content.set_margin_end(12);
        content.set_margin_top(10);
        content.set_margin_bottom(12);
        let status = label("", "caption");
        status.set_wrap(true);
        content.append(&status);
        let rows = gtk::Box::new(gtk::Orientation::Vertical, 4);
        content.append(&rows);
        let hint = label(
            "Чтобы добавить трек, откройте меню аудиозаписи в чате. Видимость музыки для других людей зависит от настроек приватности Telegram.",
            "dim-label",
        );
        hint.set_wrap(true);
        hint.set_xalign(0.);
        content.append(&hint);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&content)
            .vexpand(true)
            .build();
        view.set_content(Some(&scroll));
        self.compact_player(&view);
        dialog.set_child(Some(&view));
        self.music.dialog.set(Some(&dialog));
        self.music.refresh.set(Some(&refresh));
        self.music.rows.set(Some(&rows));
        self.music.status.set(Some(&status));
        dialog.connect_closed(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            move |_| ui.music.dialog.set(None)
        ));
        dialog.present(Some(&window));
        self.render_music();
        self.refresh_music();
    }

    fn refresh_music(self: &Rc<Self>) {
        if self.music.busy.get() || self.is_demo.get() {
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        self.music.busy(true);
        self.job(
            async move {
                tokio::time::timeout(Duration::from_secs(45), client.profile_music())
                    .await
                    .context("Не удалось дождаться Telegram")?
            },
            |ui, result| {
                ui.music.busy(false);
                match result {
                    Ok(songs) => {
                        ui.music.songs.replace(songs);
                        ui.sync_music();
                    }
                    Err(e) => ui.music_error(&format!("Не удалось обновить плейлист. {e}")),
                }
            },
        );
    }

    fn music_error(&self, message: &str) {
        if let Some(status) = self.music.status.upgrade().filter(|s| s.is_mapped()) {
            status.set_text(message)
        } else {
            self.toast(message)
        }
    }

    fn sync_music(self: &Rc<Self>) {
        if let Some(AudioOrigin::Profile(id)) = self.playing_origin()
            && self.music.find(id).is_none()
        {
            self.stop_audio();
        }
        self.refresh_audio_order();
        self.render_music();
    }

    pub(super) fn playing_origin(&self) -> Option<AudioOrigin> {
        self.inline_audio.borrow().as_ref().map(|a| a.origin)
    }

    fn render_music(self: &Rc<Self>) {
        let Some(rows) = self.music.rows.upgrade() else {
            return;
        };
        while let Some(child) = rows.first_child() {
            rows.remove(&child)
        }
        let songs = self.music.songs.borrow();
        if let Some(status) = self.music.status.upgrade() {
            status.set_text(&if songs.is_empty() {
                "В профиле пока нет музыки".into()
            } else {
                format!("Треков в профиле · {}", songs.len())
            });
        }
        for (index, track) in songs.iter().enumerate() {
            let id = track.id;
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 2);
            row.add_css_class("music-row");
            let play = gtk::Button::new();
            play.set_widget_name(&format!("song-{id}"));
            play.set_hexpand(true);
            play.add_css_class("flat");
            let content = gtk::Box::new(gtk::Orientation::Horizontal, 9);
            let icon = gtk::Image::from_icon_name("media-playback-start-symbolic");
            content.append(&icon);
            let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
            text.set_hexpand(true);
            let subtitle = format!(
                "{} · {}:{:02}",
                if track.artist.is_empty() {
                    "Аудио"
                } else {
                    &track.artist
                },
                track.duration / 60,
                track.duration % 60
            );
            for (s, style) in [(&track.title, "heading"), (&subtitle, "caption")] {
                let l = label(s, style);
                l.set_xalign(0.);
                l.set_single_line_mode(true);
                l.set_ellipsize(gtk::pango::EllipsizeMode::End);
                text.append(&l);
            }
            content.append(&text);
            play.set_child(Some(&content));
            play.set_tooltip_text(Some(&track.display_name()));
            play.connect_clicked(glib::clone!(
                #[weak(rename_to=ui)]
                self,
                move |_| ui.play_song(id)
            ));
            row.append(&play);
            for (direction, icon, hint) in [
                (-1, "go-up-symbolic", "Поднять трек"),
                (1, "go-down-symbolic", "Опустить трек"),
                (0, "user-trash-symbolic", "Убрать из профиля"),
            ] {
                let button = icon_button(icon, hint);
                button.set_valign(gtk::Align::Center);
                button.add_css_class("flat");
                button.set_sensitive(match direction {
                    -1 => index > 0,
                    1 => index + 1 < songs.len(),
                    _ => true,
                });
                button.connect_clicked(glib::clone!(
                    #[weak(rename_to=ui)]
                    self,
                    move |_| ui.modify_song(id, direction)
                ));
                row.append(&button);
            }
            rows.append(&row);
        }
        drop(songs);
        self.music.busy(self.music.busy.get());
        self.mark_song();
    }

    pub(super) fn mark_song(&self) {
        let Some(rows) = self.music.rows.upgrade() else {
            return;
        };
        let current = match self.playing_origin() {
            Some(AudioOrigin::Profile(id)) => format!("song-{id}"),
            _ => String::new(),
        };
        let mut row = rows.first_child();
        while let Some(r) = row {
            if let Some(button) = r.first_child()
                && let Some(icon) = button
                    .first_child()
                    .and_then(|w| w.first_child())
                    .and_downcast::<gtk::Image>()
            {
                if button.widget_name() == current {
                    r.add_css_class("active-song");
                    icon.set_icon_name(Some("audio-volume-high-symbolic"));
                } else {
                    r.remove_css_class("active-song");
                    icon.set_icon_name(Some("media-playback-start-symbolic"));
                }
            }
            row = r.next_sibling();
        }
    }

    pub(super) fn play_song(self: &Rc<Self>, id: i64) {
        let Some(track) = self.music.find(id) else {
            return;
        };
        let origin = AudioOrigin::Profile(id);
        if self.playing_origin() == Some(origin) {
            if let Some(player) = self.player() {
                if player.is_loading() {
                    self.stop_audio()
                } else {
                    player.toggle()
                }
            }
            return;
        }
        let title = track.display_name();
        let demo = self.is_demo.get();
        let client = self.client.borrow().clone();
        let context = crate::media_viewer::PlaybackContext {
            runtime: self.runtime.clone(),
            media: PlayableMedia::Audio,
            muted: demo,
            load: Box::new(move |progress, whole| {
                let client = client.clone();
                let track = track.clone();
                Box::pin(async move {
                    if demo {
                        demo::playback_preview(PlayableMedia::Audio, progress, whole).await
                    } else {
                        client
                            .context("Нет подключения к Telegram")?
                            .play_music(track, progress, whole)
                            .await
                    }
                })
            }),
        };
        self.begin_audio(context, None, origin, title);
    }

    pub(super) fn music_eligible(&self, m: &Message) -> bool {
        m.playback == Some(PlayableMedia::Audio)
            && !m.ephemeral
            && self.media_visible(m)
            && m.audio.is_some()
    }

    pub(super) fn album_song_ids(&self, message: &Message, album: i64) -> Vec<i32> {
        self.messages
            .borrow()
            .values()
            .filter(|m| {
                m.album == Some(album) && m.topic == message.topic && self.music_eligible(m)
            })
            .map(|m| m.id)
            .collect()
    }

    pub(super) fn add_album_music(self: &Rc<Self>, chat: i64, id: i32, album: i64) {
        let ids = {
            let messages = self.messages.borrow();
            let Some(message) = messages.get(&id).filter(|m| m.album == Some(album)) else {
                return;
            };
            self.album_song_ids(message, album)
        };
        self.prepare_music(chat, ids, Some(album));
    }

    pub(super) fn add_music(self: &Rc<Self>, chat: i64, id: i32) {
        self.prepare_music(chat, vec![id], None);
    }

    fn prepare_music(self: &Rc<Self>, chat: i64, ids: Vec<i32>, album: Option<i64>) {
        if self.selection.get() != Some(chat) || self.music.busy.get() {
            return;
        }
        let count = ids.len();
        if count == 0 || count > MAX_ALBUM_ITEMS {
            self.toast("Проверьте состав альбома");
            return;
        }
        if self.is_demo.get() {
            let messages = self.messages.borrow();
            let tracks = ids
                .iter()
                .filter_map(|id| {
                    let m = messages.get(id).filter(|m| self.music_eligible(m))?;
                    let audio = m.audio.as_ref()?;
                    Some(MusicTrack {
                        id: i64::from(*id),
                        title: audio.title.clone().unwrap_or_else(|| "Аудио".into()),
                        artist: audio.performer.clone().unwrap_or_default(),
                        duration: audio.duration.unwrap_or_default(),
                        access_hash: 0,
                        file_reference: vec![],
                    })
                })
                .collect();
            drop(messages);
            self.confirm_tracks(tracks, count);
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        let generation = self.generation.get();
        self.music.busy(true);
        self.job(
            async move { client.message_tracks(chat, &ids, album).await },
            move |ui, result| {
                ui.music.busy(false);
                if ui.generation.get() != generation || ui.selection.get() != Some(chat) {
                    return;
                }
                match result {
                    Ok(tracks) => ui.confirm_tracks(tracks, count),
                    Err(e) => ui.music_error(&e.to_string()),
                }
            },
        );
    }

    fn confirm_tracks(self: &Rc<Self>, mut tracks: Vec<MusicTrack>, count: usize) {
        let mut seen = HashSet::new();
        tracks.retain(|t| seen.insert(t.id));
        if tracks.is_empty() {
            self.music_error("Нет доступных треков для добавления в профиль");
            return;
        }
        if count == 1 {
            self.confirm_music(tracks.remove(0), false);
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let mut body = tracks
            .iter()
            .enumerate()
            .map(|(i, t)| format!("{}. {}", i + 1, t.display_name()))
            .collect::<Vec<_>>()
            .join("\n");
        if tracks.len() != count {
            body.push_str(&format!(
                "\n\nПропущено повторов или недоступных записей · {}",
                count - tracks.len()
            ));
        }
        body.push_str("\n\nТреки появятся в начале плейлиста в порядке сообщения. Уже добавленные переместятся без дубликатов. Видимость зависит от настроек приватности Telegram.");
        let dialog = adw::AlertDialog::new(Some("Добавить треки в профиль?"), Some(&body));
        dialog.add_responses(&[("cancel", "Отмена"), ("apply", "Добавить")]);
        dialog.set_close_response("cancel");
        dialog.set_default_response(Some("cancel"));
        dialog.connect_response(
            Some("apply"),
            glib::clone!(
                #[weak(rename_to=ui)]
                self,
                move |_, _| ui.commit_album(tracks.clone())
            ),
        );
        dialog.present(Some(&window));
    }

    fn commit_album(self: &Rc<Self>, tracks: Vec<MusicTrack>) {
        if self.music.busy.get() {
            return;
        }
        let count = tracks.len();
        if self.is_demo.get() {
            let mut profile = self.music.songs.borrow().clone();
            for track in tracks.into_iter().rev() {
                profile.retain(|t| t.id != track.id);
                profile.insert(0, track);
            }
            self.finish_album(profile, count, None);
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        self.music.busy(true);
        self.toast(&format!("Добавляю треки в профиль · {count}"));
        self.job(
            async move { client.save_music_album(&tracks).await },
            move |ui, result| {
                ui.music.busy(false);
                match result {
                    Ok((profile, warning)) => ui.finish_album(profile, count, warning),
                    Err(e) => ui.album_warning(&e.to_string()),
                }
            },
        );
    }

    fn album_warning(&self, message: &str) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let dialog = adw::AlertDialog::new(Some("Проверьте музыку профиля"), Some(message));
        dialog.add_response("ok", "Закрыть");
        dialog.set_close_response("ok");
        dialog.present(Some(&window));
    }

    fn finish_album(
        self: &Rc<Self>,
        profile: Vec<MusicTrack>,
        count: usize,
        warning: Option<String>,
    ) {
        self.music.songs.replace(profile);
        self.sync_music();
        if let Some(warning) = warning {
            self.album_warning(&warning)
        } else {
            self.toast(&format!("В профиле все треки · {count}"))
        }
    }

    fn confirm_music(self: &Rc<Self>, track: MusicTrack, remove: bool) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let (title, body, action) = if remove {
            ("Убрать трек из профиля?", track.display_name(), "Убрать")
        } else {
            (
                "Добавить музыку в профиль?",
                format!(
                    "{}\n\nДругие люди смогут увидеть трек согласно настройкам приватности Telegram. Если он уже в списке, он переместится в начало.",
                    track.display_name()
                ),
                "Добавить",
            )
        };
        let dialog = adw::AlertDialog::new(Some(title), Some(&body));
        dialog.add_responses(&[("cancel", "Отмена"), ("apply", action)]);
        dialog.set_close_response("cancel");
        dialog.set_default_response(Some("cancel"));
        if remove {
            dialog.set_response_appearance("apply", adw::ResponseAppearance::Destructive);
        }
        dialog.connect_response(
            Some("apply"),
            glib::clone!(
                #[weak(rename_to=ui)]
                self,
                move |_, _| ui.commit_music(track.clone(), remove, None)
            ),
        );
        dialog.present(Some(&window));
    }

    fn modify_song(self: &Rc<Self>, id: i64, direction: i32) {
        let Some(track) = self.music.find(id) else {
            return;
        };
        if direction == 0 {
            self.confirm_music(track, true);
            return;
        }
        let songs = self.music.songs.borrow();
        let Some(index) = songs.iter().position(|t| t.id == id) else {
            return;
        };
        let after = if direction < 0 {
            if index == 0 {
                return;
            }
            index.checked_sub(2).map(|i| songs[i].clone())
        } else {
            let Some(next) = songs.get(index + 1) else {
                return;
            };
            Some(next.clone())
        };
        drop(songs);
        self.commit_music(track, false, after);
    }

    fn commit_music(self: &Rc<Self>, track: MusicTrack, remove: bool, after: Option<MusicTrack>) {
        if self.music.busy.get() {
            return;
        }
        if self.is_demo.get() {
            self.apply_music(track, remove, after.as_ref());
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        self.music.busy(true);
        self.job(
            async move {
                client.edit_music(&track, remove, after.as_ref()).await?;
                Ok((track, after))
            },
            move |ui, result| {
                ui.music.busy(false);
                match result {
                    Ok((track, after)) => {
                        ui.apply_music(track, remove, after.as_ref());
                        ui.refresh_music();
                    }
                    Err(e) => ui.music_error(&format!("Не удалось изменить музыку профиля. {e}")),
                }
            },
        )
    }

    fn apply_music(self: &Rc<Self>, track: MusicTrack, remove: bool, after: Option<&MusicTrack>) {
        let mut songs = self.music.songs.borrow_mut();
        songs.retain(|s| s.id != track.id);
        if !remove {
            let index = after
                .and_then(|a| songs.iter().position(|s| s.id == a.id))
                .map_or(0, |i| i + 1);
            songs.insert(index, track);
        }
        drop(songs);
        self.sync_music();
        if self.music.dialog.upgrade().is_none() {
            self.toast("Музыка профиля обновлена")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::bot_tests::{named, scene_at_width, settle};
    use crate::ui::menu_tests::snapshot;

    fn capture(window: &adw::ApplicationWindow, name: &str) {
        let ready = Rc::new(Cell::new(false));
        after_layout(window, {
            let ready = ready.clone();
            move || ready.set(true)
        });
        settle(|| ready.get());
        snapshot(window, name);
    }

    #[test]
    #[ignore = "requires isolated GTK"]
    fn album_music_from_middle_track_confirms_once_and_preserves_order() {
        gtk::test_synced(|| {
            use crate::ui::menu_tests::find_button;
            let (window, ui, _) = scene_at_width("io.github.skae798.tgrust.AlbumMusic", 360);
            gtk::Settings::default()
                .unwrap()
                .set_gtk_enable_animations(false);
            gtk::prelude::ActionGroupExt::activate_action(
                &window.application().unwrap(),
                "pult",
                None,
            );
            ui.show_chat(2, None);
            settle(|| {
                ui.audio_cards.borrow().contains_key(&5) && ui.history_scroll.get().is_none()
            });
            let ids = || {
                ui.music
                    .songs
                    .borrow()
                    .iter()
                    .map(|t| t.id)
                    .collect::<Vec<_>>()
            };
            let old = ids();
            let open = |id| {
                let message = ui.messages.borrow()[&id].clone();
                let menu = ui.message_menu_content(2, &message, None).unwrap();
                assert!(find_button(&menu, "Добавить в музыку профиля").is_some());
                find_button(&menu, "Добавить все треки в профиль")
                    .unwrap()
                    .emit_clicked();
                settle(|| window.visible_dialog().is_some());
                window
                    .visible_dialog()
                    .unwrap()
                    .downcast::<adw::AlertDialog>()
                    .unwrap()
            };
            let dialog = open(4);
            assert!(dialog.body().contains("Ночной экспресс"));
            capture(&window, "album-confirm");
            dialog.close();
            settle(|| window.visible_dialog().is_none());
            assert_eq!(ids(), old);
            for id in [3, 5] {
                let dialog = open(id);
                find_button(&dialog, "Добавить").unwrap().emit_clicked();
                settle(|| window.visible_dialog().is_none());
                assert_eq!(ids(), [vec![3, 4, 5], old.clone()].concat());
            }
            let mut second = ui.music.find(4).unwrap();
            second.id = 77;
            ui.confirm_tracks(vec![second.clone(), second.clone()], 3);
            let dialog = window
                .visible_dialog()
                .unwrap()
                .downcast::<adw::AlertDialog>()
                .unwrap();
            assert_eq!(dialog.body().matches("Ночной экспресс").count(), 1);
            assert!(dialog.body().contains("Пропущено"));
            dialog.close();
            settle(|| window.visible_dialog().is_none());
            let mut profile = ui.music.songs.borrow().clone();
            profile.insert(0, second);
            ui.finish_album(profile, 3, Some("Демонстрация частичной ошибки".into()));
            let warning = window
                .visible_dialog()
                .unwrap()
                .downcast::<adw::AlertDialog>()
                .unwrap();
            assert!(warning.body().contains("частичной ошибки"));
            warning.close();
            settle(|| window.visible_dialog().is_none());
            assert_eq!(ids(), [vec![77, 3, 4, 5], old].concat());
            ui.messages.borrow_mut().get_mut(&5).unwrap().ephemeral = true;
            ui.messages.borrow_mut().get_mut(&4).unwrap().playback = Some(PlayableMedia::Voice);
            let message = ui.messages.borrow()[&3].clone();
            let menu = ui.message_menu_content(2, &message, None).unwrap();
            assert!(find_button(&menu, "Добавить все треки в профиль").is_none());
            window.close();
        });
    }

    #[test]
    #[ignore = "requires isolated GTK and GStreamer"]
    fn profile_playlist_plays_across_screens() {
        gtk::test_synced(|| {
            let (window, ui, _) = scene_at_width("io.github.skae798.tgrust.Music", 360);
            gtk::Settings::default()
                .unwrap()
                .set_gtk_enable_animations(false);
            ui.show_chat(1, None);
            ui.input.buffer().set_text("Черновик");
            let ids: Vec<_> = ui.music.songs.borrow().iter().map(|t| t.id).collect();
            ui.open_music();
            let dialog = ui.music.dialog.upgrade().unwrap();
            settle(|| dialog.is_mapped());
            let play = named(dialog.upcast_ref(), &format!("song-{}", ids[0]))
                .unwrap()
                .downcast::<gtk::Button>()
                .unwrap();
            play.emit_clicked();
            let playing = || {
                ui.player()
                    .and_then(|p| p.status())
                    .is_some_and(|s| s.playing && s.position > 0)
            };
            settle(playing);
            let compact = named(dialog.upcast_ref(), "compact-player").unwrap();
            settle(|| compact.is_mapped());
            let pause = compact
                .first_child()
                .unwrap()
                .next_sibling()
                .unwrap()
                .next_sibling()
                .unwrap()
                .downcast::<gtk::Button>()
                .unwrap();
            pause.emit_clicked();
            settle(|| !playing());
            capture(&window, "playlist");
            assert!(window.width() <= 360 && compact.width() <= 360);
            pause.emit_clicked();
            settle(playing);
            dialog.close();
            settle(|| window.visible_dialog().is_none());
            let weak = Rc::downgrade(&ui.player().unwrap());
            ui.split.set_show_content(false);
            settle(|| ui.panel.root.is_mapped());
            gtk::prelude::ActionGroupExt::activate_action(
                &window.application().unwrap(),
                "pult",
                None,
            );
            settle(|| window.has_css_class("tgrust-pult"));
            capture(&window, "music-sidebar");
            ui.show_chat(5, None);
            settle(|| ui.audio_cards.borrow().contains_key(&1));
            assert!(weak.upgrade().is_some());
            assert_eq!(ui.playing_origin(), Some(AudioOrigin::Profile(ids[0])));
            ui.show_chat(1, None);
            settle(|| ui.history_scroll.get().is_none());
            assert_eq!(editor_text(&ui.input.buffer()).text, "Черновик");
            ui.open_music();
            let again = ui.music.dialog.upgrade().unwrap();
            settle(|| again.is_mapped());
            capture(&window, "playlist-pult");
            again.close();
            settle(|| window.visible_dialog().is_none());
            window.set_visible(false);
            ui.player().unwrap().seek(0.94);
            settle(|| ui.playing_origin() == Some(AudioOrigin::Profile(ids[1])) && playing());
            window.present();
            settle(|| ui.panel.root.is_mapped());
            ui.pause_for_video();
            settle(|| !playing());
            assert!(ui.panel.root.is_visible());
            ui.stop_audio();
            assert!(!ui.panel.root.is_visible());
            window.close();
        });
    }

    #[test]
    #[ignore = "requires isolated GTK"]
    fn playlist_reorders_removes_and_deduplicates() {
        gtk::test_synced(|| {
            let (window, ui, _) = scene_at_width("io.github.skae798.tgrust.MusicEdit", 900);
            let ids = || {
                ui.music
                    .songs
                    .borrow()
                    .iter()
                    .map(|t| t.id)
                    .collect::<Vec<_>>()
            };
            let old = ids();
            ui.show_chat(5, None);
            ui.add_music(5, 1);
            let confirm = window
                .visible_dialog()
                .unwrap()
                .downcast::<adw::AlertDialog>()
                .unwrap();
            confirm.close();
            settle(|| window.visible_dialog().is_none());
            assert_eq!(ids(), old);
            ui.add_music(5, 1);
            let confirm = window
                .visible_dialog()
                .unwrap()
                .downcast::<adw::AlertDialog>()
                .unwrap();
            crate::ui::menu_tests::find_button(&confirm, "Добавить")
                .unwrap()
                .emit_clicked();
            settle(|| window.visible_dialog().is_none());
            assert_eq!(ids()[0], 1);
            ui.modify_song(1, 0);
            let confirm = window
                .visible_dialog()
                .unwrap()
                .downcast::<adw::AlertDialog>()
                .unwrap();
            crate::ui::menu_tests::find_button(&confirm, "Убрать")
                .unwrap()
                .emit_clicked();
            settle(|| window.visible_dialog().is_none());
            assert_eq!(ids(), old);
            ui.open_music();
            ui.modify_song(old[0], 1);
            assert_eq!(ids(), [old[1], old[0], old[2]]);
            ui.modify_song(old[2], -1);
            assert_eq!(ids(), [old[1], old[2], old[0]]);
            ui.modify_song(old[2], -1);
            assert_eq!(ids(), [old[2], old[1], old[0]]);
            ui.commit_music(ui.music.find(old[0]).unwrap(), false, None);
            assert_eq!(ids(), [old[0], old[2], old[1]]);
            ui.play_song(old[0]);
            ui.commit_music(ui.music.find(old[0]).unwrap(), true, None);
            assert_eq!(ids(), [old[2], old[1]]);
            assert!(ui.player().is_none());
            ui.music.dialog.upgrade().unwrap().close();
            settle(|| window.visible_dialog().is_none());
            window.close();
        });
    }
}
