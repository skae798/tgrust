//! A small GTK-only cache for the most recently visited plain-text pages.
//! Rich rows carry generation-bound actions, media, spoilers or live poll state
//! and must be rebuilt from the history model instead.
use super::*;
use std::collections::VecDeque;

pub(super) type Rows = BTreeMap<i32, (Message, gtk::Widget)>;
#[derive(Default)]
pub(super) struct TextRows(VecDeque<(Conversation, Rows)>);

impl TextRows {
    pub(super) fn remove(&mut self, chat: i64) {
        self.0.retain(|(target, _)| target.chat != chat);
    }

    pub(super) fn take(&mut self, target: Conversation) -> Rows {
        self.0
            .iter()
            .position(|(key, _)| *key == target)
            .and_then(|idx| self.0.remove(idx))
            .map(|(_, page)| page)
            .unwrap_or_default()
    }

    pub(super) fn remember(
        &mut self,
        target: Conversation,
        history: &gtk::Box,
        messages: &BTreeMap<i32, Message>,
    ) {
        self.take(target);
        let mut page = Rows::new();
        let mut child = history.last_child();
        while let Some(row) = child {
            child = row.prev_sibling();
            let Some(id) = row
                .widget_name()
                .strip_prefix("message-")
                .and_then(|s| s.parse::<i32>().ok())
            else {
                continue;
            };
            let Some(m) = messages.get(&id) else { continue };
            if m.ephemeral
                || m.outgoing
                || m.self_authored
                || m.attachment.is_some()
                || m.album.is_some()
                || m.poll.is_some()
                || m.sticker.is_some()
                || m.bot_markup.is_some()
                || m.reply_to.is_some()
                || m.reply_preview.is_some()
                || !m.reactions.is_empty()
                || !m.links.is_empty()
                || !m.styles.is_empty()
                || m.text.is_empty()
                || m.text.len() > 4096
                || row.has_css_class("reply-target")
            {
                continue;
            }
            let Some(body) = row
                .last_child()
                .and_then(|footer| footer.prev_sibling())
                .and_downcast::<gtk::Label>()
            else {
                continue;
            };
            if body.text() != m.text || body.selection_bounds().is_some() {
                continue;
            }
            page.insert(id, (m.clone(), row));
            if page.len() == HISTORY_PAGE_SIZE {
                break;
            }
        }
        if !page.is_empty() {
            self.0.push_front((target, page));
            self.0.truncate(3);
        }
    }
}

#[test]
#[ignore = "requires an isolated display"]
fn unchanged_plain_rows_survive_a_round_trip() {
    gtk::test_synced(|| {
        let (window, ui) = super::history_queue_tests::scene("io.github.skae798.tgrust.PlainRows");
        let row = ui.message_bubble(120).unwrap();
        ui.show_chat(2, None);
        assert!(row.parent().is_none());
        ui.show_chat(1, None);
        assert_eq!(ui.message_bubble(120).unwrap(), row);
        assert!(!ui.history_refresh.get());
        window.close();
    });
}
