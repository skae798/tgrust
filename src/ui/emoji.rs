use super::*;
use crate::model::{Sticker, StickerSource};

pub(super) struct Panel {
    button: gtk::MenuButton,
    pub bar: gtk::Box,
    tiles: gtk::Box,
    close: gtk::Button,
    epoch: Cell<u64>,
    request: RefCell<Option<tokio::task::AbortHandle>>,
    attempt: Cell<Option<(i64, i64)>>,
    picking: Cell<bool>,
}

impl Panel {
    pub fn new(input: &gtk::TextView, field: &gtk::Overlay) -> Self {
        input.set_right_margin(42);
        let button = gtk::MenuButton::builder()
            .icon_name("face-smile-symbolic")
            .direction(gtk::ArrowType::Up)
            .tooltip_text("Эмодзи")
            .has_frame(false)
            .halign(gtk::Align::End)
            .valign(gtk::Align::End)
            .margin_end(2)
            .build();
        button.set_widget_name("composer-emoji");
        button.update_property(&[gtk::accessible::Property::Label("Эмодзи")]);
        input
            .bind_property("sensitive", &button, "sensitive")
            .sync_create()
            .build();
        field.add_overlay(&button);

        let tiles = gtk::Box::new(gtk::Orientation::Horizontal, 3);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&tiles)
            .hexpand(true)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .build();
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        bar.set_widget_name("emoji-stickers");
        bar.add_css_class("emoji-stickers");
        bar.set_visible(false);
        let close = icon_button("window-close-symbolic", "Скрыть подсказки стикеров");
        close.set_valign(gtk::Align::Center);
        bar.append(&scroll);
        bar.append(&close);
        Self {
            button,
            bar,
            tiles,
            close,
            epoch: Cell::new(0),
            request: Default::default(),
            attempt: Cell::new(None),
            picking: Cell::new(false),
        }
    }

    fn clear(&self) {
        self.epoch.set(self.epoch.get().wrapping_add(1));
        if let Some(job) = self.request.take() {
            job.abort();
        }
        self.bar.set_visible(false);
        while let Some(tile) = self.tiles.first_child() {
            self.tiles.remove(&tile);
        }
        self.attempt.set(None);
    }
    pub fn reset(&self) {
        self.clear();
        self.button.popdown();
    }
}

// Never send ordinary draft text to the sticker endpoint.
fn typed_emoji(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(base) = chars.next() else {
        return false;
    };
    if matches!(base, '🇦'..='🇿') {
        return matches!(chars.next(), Some('🇦'..='🇿')) && chars.next().is_none();
    }
    let pictogram = |c| matches!(c,'\u{1f300}'..='\u{1faff}'|'\u{2600}'..='\u{27bf}');
    if !pictogram(base) {
        return false;
    }
    let mut join = false;
    for c in chars {
        if join && pictogram(c) {
            join = false
        } else if !join && c == '\u{200d}' {
            join = true
        } else if join || !matches!(c, '\u{fe0f}' | '🏻'..='🏿') {
            return false;
        }
    }
    !join
}

impl Ui {
    pub(super) fn connect_emoji(self: &Rc<Self>) {
        self.emoji.button.set_create_popup_func(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            move |button| {
                let chooser = gtk::EmojiChooser::new();
                chooser.add_css_class("composer-picker");
                chooser.connect_emoji_picked(glib::clone!(
                    #[weak]
                    ui,
                    move |_, emoji| ui.insert_emoji(emoji)
                ));
                button.set_popover(Some(&chooser));
            }
        ));
        self.emoji.close.connect_clicked(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            move |_| {
                ui.emoji.clear();
                ui.input.grab_focus();
            }
        ));
        self.input.buffer().connect_changed(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            move |buffer| {
                if ui.emoji.picking.get() {
                    return;
                }
                ui.emoji.clear();
                if buffer.char_count() > 0 && buffer.char_count() <= 24 && ui.input.has_focus() {
                    let value = buffer.text(&buffer.start_iter(), &buffer.end_iter(), true);
                    if typed_emoji(&value) {
                        ui.suggest_stickers(value.to_string());
                    }
                }
            }
        ));
    }

    fn insert_emoji(self: &Rc<Self>, emoji: &str) {
        if !self.input.is_sensitive() || self.conversation().is_none() {
            return;
        }
        let buffer = self.input.buffer();
        self.emoji.picking.set(true);
        buffer.begin_user_action();
        buffer.delete_selection(true, true);
        buffer.insert_at_cursor(emoji);
        buffer.end_user_action();
        self.emoji.picking.set(false);
        self.input.grab_focus();
        self.emoji.clear();
        self.suggest_stickers(emoji.to_owned());
    }

    fn suggest_stickers(self: &Rc<Self>, query: String) {
        let Some(target) = self.conversation() else {
            return;
        };
        let epoch = self.emoji.epoch.get();
        let client = self.client.borrow().clone();
        let demo = self.is_demo.get();
        let (tx, mut updates) = tokio::sync::watch::channel(Vec::new());
        let task = self.runtime.spawn(async move {
            tokio::time::sleep(Duration::from_millis(180)).await;
            if demo {
                tx.send_replace(
                    crate::stickers::demo_stickers(StickerSource::Recent)
                        .into_iter()
                        .filter(|s| s.emoji == query)
                        .collect(),
                );
                return;
            }
            let Some(client) = client else { return };
            let mut changes = client.sticker_index_changes();
            let remote =
                tokio::time::timeout(Duration::from_secs(8), client.global_stickers(&query));
            tokio::pin!(remote);
            let mut global = None;
            loop {
                let results =
                    client.with_installed_stickers(&query, global.as_deref().unwrap_or_default());
                let results = results.into_iter().take(36).collect::<Vec<_>>();
                tx.send_if_modified(|old| {
                    if *old == results {
                        return false;
                    }
                    *old = results;
                    true
                });
                tokio::select! {
                    _ = tx.closed() => break,
                    result = &mut remote, if global.is_none() => {
                        global = Some(result.ok().and_then(Result::ok).unwrap_or_default());
                    }
                    event = changes.changed() => if event.is_err() { break },
                }
            }
        });
        self.emoji.request.replace(Some(task.abort_handle()));
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            while updates.changed().await.is_ok() {
                let Some(ui) = weak.upgrade() else { break };
                if ui.emoji.epoch.get() != epoch
                    || ui.conversation() != Some(target)
                    || !ui.input.is_sensitive()
                {
                    break;
                }
                let stickers = updates.borrow_and_update().clone();
                while let Some(tile) = ui.emoji.tiles.first_child() {
                    ui.emoji.tiles.remove(&tile);
                }
                for sticker in stickers {
                    ui.add_suggestion(target, epoch, sticker);
                }
                ui.emoji
                    .bar
                    .set_visible(ui.emoji.tiles.first_child().is_some());
            }
        });
    }

    fn add_suggestion(self: &Rc<Self>, target: Conversation, epoch: u64, sticker: Sticker) {
        let image = gtk::Stack::new();
        let fallback = gtk::Label::new(Some(&sticker.emoji));
        fallback.add_css_class("title-1");
        image.add_named(&fallback, Some("fallback"));
        let picture = gtk::Picture::builder()
            .can_shrink(true)
            .content_fit(gtk::ContentFit::Contain)
            .build();
        image.add_named(&picture, Some("image"));
        let (button, preview) = crate::stickers::preview_tile(
            &sticker,
            &image,
            self.client.borrow().clone(),
            self.runtime.clone(),
        );
        if let Some(frame) = button.child() {
            frame.set_size_request(56, 56);
        }
        button.set_has_frame(false);
        button.set_tooltip_text(Some(&format!("Отправить стикер {}", sticker.emoji)));
        button.set_widget_name(&format!("suggest-sticker-{}", sticker.id));
        if let Some(preview) = preview {
            let preview = Rc::new(preview);
            button.connect_state_flags_changed(glib::clone!(
                #[strong]
                preview,
                move |b, _| {
                    preview.set_playing(
                        b.is_mapped()
                            && b.state_flags()
                                .intersects(gtk::StateFlags::PRELIGHT | gtk::StateFlags::FOCUSED),
                    );
                }
            ));
            button.connect_unmap(move |_| preview.set_playing(false));
        }
        self.emoji.tiles.append(&button);
        self.load_chat_image(
            ChatImage::Sticker(sticker.id),
            glib::clone!(
                #[weak]
                image,
                #[weak]
                picture,
                move |texture: &gtk::gdk::Texture| {
                    picture.set_paintable(Some(texture));
                    image.set_visible_child_name("image");
                }
            ),
        );
        button.connect_clicked(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            move |_| {
                if ui.emoji.epoch.get() != epoch
                    || ui.conversation() != Some(target)
                    || !ui.attach.is_sensitive()
                    || !ui.emoji.tiles.is_sensitive()
                {
                    return;
                }
                ui.emoji.tiles.set_sensitive(false);
                let random = ui
                    .emoji
                    .attempt
                    .get()
                    .filter(|(id, _)| *id == sticker.id)
                    .map(|(_, random)| random)
                    .unwrap_or_else(|| {
                        (i64::from(glib::random_int()) << 32) | i64::from(glib::random_int()) | 1
                    });
                ui.emoji.attempt.set(Some((sticker.id, random)));
                let send = (ui.sticker_context(target).send)(sticker.clone(), random);
                glib::MainContext::default().spawn_local(glib::clone!(
                    #[weak]
                    ui,
                    async move {
                        let result = send.await;
                        ui.emoji.tiles.set_sensitive(true);
                        if ui.emoji.epoch.get() != epoch || ui.conversation() != Some(target) {
                            return;
                        }
                        match result {
                            Ok(()) => {
                                if typed_emoji(&ui.composer_text()) {
                                    ui.input.buffer().set_text("");
                                }
                                ui.emoji.clear();
                                ui.input.grab_focus();
                            }
                            Err(error) => ui.toast(&format!("Стикер не отправлен. {error}")),
                        }
                    }
                ));
            }
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::super::bot_tests::{named, scene_at_width, settle};
    use super::*;
    #[test]
    fn sticker_suggestions_do_not_search_normal_drafts() {
        for q in ["🐱", "🚀", "👨‍👩‍👦", "❤️", "👍🏽", "🇺🇦"] {
            assert!(typed_emoji(q), "{q}");
        }
        for q in ["", "привет", "🐱текст", "😂😂", "/start", "👨‍", "1", "🇺"]
        {
            assert!(!typed_emoji(q), "{q}");
        }
    }
    #[test]
    #[ignore = "requires an isolated display"]
    fn emoji_insertion_and_sticker_strip_follow_the_draft() {
        gtk::test_synced(|| {
            let (window, ui, root) = scene_at_width("io.github.skae798.tgrust.EmojiInput", 360);
            let buffer = ui.input.buffer();
            buffer.set_text("До после");
            buffer.place_cursor(&buffer.iter_at_offset(2));
            ui.emoji.button.popup();
            let chooser = ui
                .emoji
                .button
                .popover()
                .unwrap()
                .downcast::<gtk::EmojiChooser>()
                .unwrap();
            settle(|| chooser.is_mapped() && chooser.width() > 0);
            assert!(
                chooser.width() <= window.width(),
                "chooser width {}",
                chooser.width()
            );
            chooser.emit_by_name::<()>("emoji-picked", &[&"🐱"]);
            chooser.popdown();
            assert_eq!(ui.composer_text(), "До🐱 после");
            settle(|| named(&root, "suggest-sticker-1").is_some_and(|w| w.is_mapped()));
            let before = ui.messages.borrow().len();
            named(&root, "suggest-sticker-1")
                .unwrap()
                .downcast::<gtk::Button>()
                .unwrap()
                .emit_clicked();
            settle(|| ui.messages.borrow().len() > before);
            let id = *ui.messages.borrow().keys().max().unwrap();
            settle(|| ui.message_bubble(id).is_some_and(|b| b.width() > 0));
            let bubble = ui.message_bubble(id).unwrap();
            let start = Instant::now();
            settle(|| start.elapsed() > Duration::from_millis(600));
            super::super::menu_tests::snapshot(&window, "compact-sticker");
            assert!(
                (160..=210).contains(&bubble.width()),
                "width {}",
                bubble.width()
            );
            assert_eq!(ui.composer_text(), "До🐱 после");
            assert!(!ui.emoji.bar.get_visible());
            buffer.set_text("");
            ui.insert_emoji("🚀");
            ui.show_chat(1, None);
            assert!(!ui.emoji.bar.get_visible());
            ui.insert_emoji("🐱");
            settle(|| named(&root, "suggest-sticker-1").is_some_and(|w| w.is_mapped()));
            assert!(named(&root, "suggest-sticker-2").is_none());
            ui.emoji.close.emit_clicked();
            assert_eq!(ui.composer_text(), "🐱");
            ui.show_chat(7, None);
            assert_eq!(ui.composer_text(), "🚀");
            window.close();
        });
    }
}

#[test]
#[ignore = "requires an isolated display"]
fn pult_emoji_palette_uses_bundled_font() {
    gtk::test_synced(|| {
        let (window, ui, _) =
            super::bot_tests::scene_at_width("io.github.skae798.tgrust.PultEmoji", 360);
        let original = window.pango_context().font_map().unwrap();
        window.application().unwrap().activate_action("pult", None);
        super::bot_tests::settle(|| window.has_css_class("tgrust-pult"));
        let draft = "Привет! 😀 ☺️ 🐱 ☀️ 👋 ❤️";
        ui.input.buffer().set_text(draft);
        ui.emoji.button.popup();
        let popup = ui.emoji.button.popover().unwrap();
        super::bot_tests::settle(|| popup.is_mapped() && popup.width() > 0);
        let start = Instant::now();
        super::bot_tests::settle(|| start.elapsed() > Duration::from_millis(850));
        super::menu_tests::snapshot(&popup, "pult-emoji");
        super::menu_tests::snapshot(&window, "pult-composer");
        assert!(popup.width() <= window.width());
        assert!(
            window
                .pango_context()
                .list_families()
                .iter()
                .any(|f| f.name() == "Noto Emoji")
        );
        for emoji in ["😀", "☺️", "☀️", "❤️", "✈️", "👩‍💻"] {
            let layout = ui.input.create_pango_layout(Some(emoji));
            let run = layout.iter().run_readonly().expect("emoji run");
            assert_eq!(layout.unknown_glyphs_count(), 0, "{emoji}");
            assert_eq!(
                run.item().analysis().font().describe().family().as_deref(),
                Some("Noto Emoji"),
                "{emoji}"
            );
        }
        popup.popdown();
        let examples = "🫩🫪🪾🫜🫆🪏🪉🪊🪎🛘🫍🫈🫯🫟";
        for symbol in examples.chars() {
            let layout = ui.input.create_pango_layout(Some(&symbol.to_string()));
            let run = layout.iter().run_readonly().unwrap();
            assert_eq!(layout.unknown_glyphs_count(), 0, "{symbol}");
            assert_eq!(
                run.item().analysis().font().describe().family().as_deref(),
                Some("Pult Symbols"),
                "{symbol}"
            );
        }
        let row = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let symbols = gtk::Label::new(Some(examples));
        row.append(&symbols);
        for text in ["❤ 2", "❤️ 2", "🫩 2"] {
            let chip = gtk::Button::with_label(text);
            chip.add_css_class("reaction-chip");
            row.append(&chip);
        }
        let sample = gtk::Window::builder().child(&row).build();
        crate::appearance::apply_pult(&sample);
        sample.add_css_class("tgrust-window");
        sample.present();
        super::bot_tests::settle(|| sample.is_mapped() && sample.width() > 0);
        super::menu_tests::snapshot(&sample, "pult-symbols");
        for widget in super::menu_tests::widgets(&sample) {
            if let Ok(label) = widget.downcast::<gtk::Label>() {
                let layout = label.layout();
                let mut iter = layout.iter();
                loop {
                    if let Some(run) = iter.run_readonly() {
                        let family = run.item().analysis().font().describe().family().unwrap();
                        assert!(
                            !matches!(family.as_str(), "Segoe UI Emoji" | "Noto Color Emoji"),
                            "{}",
                            label.text()
                        );
                    }
                    if !iter.next_run() {
                        break;
                    }
                }
            }
        }
        sample.destroy();
        window.application().unwrap().activate_action("pult", None);
        assert_eq!(window.pango_context().font_map(), Some(original));
        assert_eq!(ui.composer_text(), draft);
        window.close();
    });
}
