use super::*;

impl Ui {
    fn chat_navigation_available(&self) -> bool {
        self.root.visible_child_name().as_deref() == Some("chats")
            && self
                .window
                .upgrade()
                .is_some_and(|window| window.visible_dialog().is_none())
    }

    fn focus_chat_search(self: &Rc<Self>) {
        if !self.chat_navigation_available() {
            return;
        }
        self.split.set_show_content(false);
        self.filter.select_region(0, -1);
        if !self.filter.grab_focus() {
            after_layout(
                &self.filter,
                glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move || {
                        if ui.chat_navigation_available() && !ui.split.shows_content() {
                            ui.filter.grab_focus();
                        }
                    }
                ),
            );
        }
    }

    fn current_first_chat(self: &Rc<Self>) -> Option<gtk::ListBoxRow> {
        if !self.chat_navigation_available() {
            return None;
        }
        // SearchEntry delays search-changed. Keyboard actions must use the text
        // currently in the entry, rather than the previous query's rows.
        self.render_chats();
        self.list.row_at_index(0)
    }

    pub(super) fn install_chat_navigation(
        self: &Rc<Self>,
        app: &adw::Application,
        window: &adw::ApplicationWindow,
    ) {
        let action = gtk::gio::SimpleAction::new("find-chat", None);
        action.connect_activate(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            move |_, _| ui.focus_chat_search()
        ));
        window.add_action(&action);
        app.set_accels_for_action("win.find-chat", &["<Primary>l"]);

        self.filter.connect_activate(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            move |_| {
                if let Some(row) = ui.current_first_chat()
                    && let Ok(id) = row.widget_name().parse()
                {
                    ui.select_chat(id);
                }
            }
        ));
        self.filter.connect_stop_search(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            move |_| {
                if ui.chat_navigation_available() {
                    ui.filter.set_text("");
                }
            }
        ));
        let keys = gtk::EventControllerKey::new();
        keys.set_name(Some("chat-search-navigation"));
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, modifiers| {
                if key == gtk::gdk::Key::Down
                    && (modifiers & gtk::accelerator_get_default_mod_mask()).is_empty()
                    && ui.current_first_chat().is_some_and(|row| row.grab_focus())
                {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
        ));
        self.filter.add_controller(keys);
    }
}
