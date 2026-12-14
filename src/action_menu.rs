use adw::prelude::*;
use gtk::glib;

/// Text stays visible beside every icon, including for keyboard and screen readers.
pub fn button(label: &str, icon: &str) -> gtk::Button {
    let button = gtk::Button::builder().css_classes(["flat"]).build();
    set_button(&button, label, icon);
    button
}

pub fn set_button(button: &gtk::Button, label: &str, icon: &str) {
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    content.append(&gtk::Image::from_icon_name(icon));
    let text = gtk::Label::builder()
        .label(label)
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .build();
    content.append(&text);
    button.set_child(Some(&content));
    button.update_property(&[gtk::accessible::Property::Label(label)]);
}

pub fn scroll_content(content: &gtk::Box) -> gtk::ScrolledWindow {
    content.add_css_class("action-list");
    content.set_margin_start(4);
    content.set_margin_end(4);
    content.set_margin_top(4);
    content.set_margin_bottom(4);
    gtk::ScrolledWindow::builder()
        .child(content)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .max_content_width(280)
        .max_content_height(360)
        .propagate_natural_height(true)
        .propagate_natural_width(true)
        .build()
}

pub fn popover(content: &gtk::Box) -> gtk::Popover {
    let scroll = scroll_content(content);
    let popover = gtk::Popover::builder()
        .child(&scroll)
        .has_arrow(false)
        .build();
    navigation(&popover);
    popover
}

pub fn navigation(popover: &gtk::Popover) {
    let keys = gtk::EventControllerKey::new();
    keys.set_name(Some("action-menu-navigation"));
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        popover,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, _, _| {
            use gtk::gdk::Key;
            if !matches!(
                key,
                Key::Up | Key::Down | Key::Home | Key::End | Key::Left | Key::Right
            ) {
                return glib::Propagation::Proceed;
            }
            fn collect(widget: &gtk::Widget, buttons: &mut Vec<gtk::Widget>) {
                if !widget.is_mapped() || !widget.is_sensitive() {
                    return;
                }
                if widget.is::<gtk::Button>() || widget.is::<gtk::Expander>() {
                    buttons.push(widget.clone());
                }
                let mut child = widget.first_child();
                while let Some(widget) = child {
                    collect(&widget, buttons);
                    child = widget.next_sibling();
                }
            }
            let mut buttons = Vec::new();
            collect(popover.upcast_ref(), &mut buttons);
            if buttons.is_empty() {
                return glib::Propagation::Proceed;
            }
            let focus = popover.root().and_then(|root| root.focus());
            let current = buttons
                .iter()
                .position(|button| focus.as_ref() == Some(button));
            if let Some(focus) = focus.as_ref()
                && let Some(grid) = focus.parent().and_downcast::<gtk::Grid>()
                && matches!(key, Key::Up | Key::Down | Key::Left | Key::Right)
            {
                let (column, row, _, _) = grid.query_child(focus);
                let mut cells: Vec<_> = buttons
                    .iter()
                    .enumerate()
                    .filter(|(_, widget)| widget.parent().as_ref() == Some(grid.upcast_ref()))
                    .map(|(index, widget)| {
                        let (column, row, _, _) = grid.query_child(widget);
                        (index, column, row)
                    })
                    .collect();
                cells.sort_by_key(|&(_, column, row)| (row, column));
                let local = cells
                    .iter()
                    .position(|&(index, _, _)| &buttons[index] == focus);
                let next = match key {
                    Key::Left => local
                        .and_then(|index| index.checked_sub(1))
                        .map(|index| cells[index].0),
                    Key::Right => local
                        .filter(|index| index + 1 < cells.len())
                        .map(|index| cells[index + 1].0),
                    _ => {
                        let target_row = if key == Key::Up { row - 1 } else { row + 1 };
                        cells
                            .iter()
                            .filter(|&&(_, _, row)| row == target_row)
                            .min_by_key(|&&(_, candidate, _)| candidate.abs_diff(column))
                            .map(|&(index, _, _)| index)
                    }
                };
                let next = next.or_else(|| {
                    if matches!(key, Key::Up | Key::Left) {
                        cells
                            .iter()
                            .map(|&(index, _, _)| index)
                            .min()
                            .map(|index| (index + buttons.len() - 1) % buttons.len())
                    } else {
                        cells
                            .iter()
                            .map(|&(index, _, _)| index)
                            .max()
                            .map(|index| (index + 1) % buttons.len())
                    }
                });
                if let Some(index) = next {
                    buttons[index].grab_focus();
                }
                return glib::Propagation::Stop;
            }
            if matches!(key, Key::Left | Key::Right) {
                return glib::Propagation::Proceed;
            }
            let index = match key {
                Key::Home => 0,
                Key::End => buttons.len() - 1,
                Key::Up => current.map_or(buttons.len() - 1, |index| {
                    (index + buttons.len() - 1) % buttons.len()
                }),
                _ => current.map_or(0, |index| (index + 1) % buttons.len()),
            };
            buttons[index].grab_focus();
            glib::Propagation::Stop
        }
    ));
    popover.add_controller(keys);
}
