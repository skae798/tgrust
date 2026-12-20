use std::collections::{HashMap, VecDeque};

use crate::model::{HistoryRevision, HistoryStamp, ReceivedBatch, ReceivedChange, ReceivedUpdate};

const EVENTS: usize = 128;
const CHATS: usize = 512;

#[derive(Default)]
pub(crate) struct State {
    all: u64,
    chats: HashMap<i64, HistoryRevision>,
    cursor: u64,
    events: VecDeque<ReceivedUpdate>,
}

impl State {
    pub(crate) fn revision(&self, chat: i64) -> HistoryRevision {
        HistoryRevision {
            all: self.all,
            ..self.chats.get(&chat).copied().unwrap_or_default()
        }
    }

    pub(crate) fn stamp(&self, chat: i64) -> HistoryStamp {
        HistoryStamp {
            revision: self.revision(chat),
            cursor: self.cursor,
        }
    }

    pub(crate) fn invalidate(
        &mut self,
        chat: Option<i64>,
        rewritten: bool,
        change: ReceivedChange,
    ) -> u64 {
        if let Some(chat) = chat
            && (self.chats.len() < CHATS || self.chats.contains_key(&chat))
        {
            let revision = self.chats.entry(chat).or_default();
            revision.chat = revision.chat.wrapping_add(1);
            if rewritten {
                revision.rewritten = revision.chat;
            }
        } else {
            self.all = self.all.wrapping_add(1);
            self.chats.clear();
        }
        self.publish(change)
    }

    // Order a recovery page against push, edit and deletion events under
    // the same lock. A stale snapshot must never resurrect a deleted row.
    pub(crate) fn append_tail(
        &mut self,
        chat: i64,
        revision: HistoryRevision,
        messages: Vec<crate::model::Message>,
    ) -> bool {
        if messages.is_empty() || self.revision(chat) != revision {
            return false;
        }
        for message in messages {
            self.invalidate(
                Some(chat),
                false,
                ReceivedChange::Message {
                    chat,
                    message: Box::new(message),
                    is_new: true,
                    preserve_reactions: false,
                },
            );
        }
        true
    }

    pub(crate) fn publish(&mut self, change: ReceivedChange) -> u64 {
        // Do not retain self-destructing content in a second, longer-lived store.
        let change = match change {
            ReceivedChange::Message { chat, message, .. } if message.ephemeral => {
                ReceivedChange::Invalidate { chat: Some(chat) }
            }
            change => change,
        };
        self.cursor = self.cursor.wrapping_add(1);
        self.events.push_back(ReceivedUpdate {
            cursor: self.cursor,
            change,
        });
        while self.events.len() > EVENTS {
            self.events.pop_front();
        }
        self.cursor
    }

    pub(crate) fn since(&self, chat: i64, from: u64) -> Option<ReceivedBatch> {
        if from > self.cursor || self.cursor - from > self.events.len() as u64 {
            return None;
        }
        Some(ReceivedBatch {
            chat,
            from,
            through: self.cursor,
            revision: self.revision(chat),
            updates: self
                .events
                .iter()
                .filter(|update| update.cursor > from)
                .cloned()
                .collect(),
        })
    }

    pub(crate) fn poll_response_is_current(
        &self,
        chat: i64,
        message: i32,
        poll: i64,
        from: u64,
    ) -> bool {
        self.since(chat, from).is_some_and(|batch| {
            !batch.updates.iter().any(|update| match &update.change {
                ReceivedChange::Message {
                    chat: source,
                    message: model,
                    ..
                } => {
                    (*source == chat && model.id == message)
                        || model.poll.as_ref().is_some_and(|model| model.id == poll)
                }
                ReceivedChange::Poll(update) => {
                    update.id == poll
                        && update.target.is_none_or(|target| target == (chat, message))
                }
                ReceivedChange::Delete {
                    chat: source,
                    messages,
                } => source.is_none_or(|source| source == chat) && messages.contains(&message),
                ReceivedChange::Invalidate { chat: source } => {
                    source.is_none_or(|source| source == chat)
                }
                _ => false,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{PollUpdate, ReceivedChange};

    fn change(chat: i64) -> ReceivedChange {
        ReceivedChange::Invalidate { chat: Some(chat) }
    }

    #[test]
    fn tail_snapshot_cannot_overwrite_a_push_or_resurrect_deleted_messages() {
        let mut state = State::default();
        let revision = state.revision(1);
        let message = crate::demo::history(1).remove(0);
        state.invalidate(Some(2), false, change(2));
        assert!(state.append_tail(1, revision, vec![message.clone()]));
        assert!(!state.append_tail(1, revision, vec![message.clone()]));
        let revision = state.revision(1);
        state.invalidate(
            Some(1),
            true,
            ReceivedChange::Delete {
                chat: Some(1),
                messages: vec![message.id],
            },
        );
        assert!(!state.append_tail(1, revision, vec![message]));
        assert_eq!(state.stamp(1).cursor, 3);
    }

    #[test]
    fn snapshots_and_received_models_are_captured_in_one_order() {
        let mut state = State::default();
        let stamp = state.stamp(1);
        state.invalidate(Some(2), false, change(2));
        state.invalidate(Some(1), false, change(1));
        let batch = state.since(1, stamp.cursor).unwrap();
        assert_eq!(batch.from, 0);
        assert_eq!(batch.through, 2);
        assert_eq!(batch.revision.chat, 1);
        assert_eq!(
            batch.updates.iter().map(|u| u.cursor).collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(state.revision(2).chat, 1);
        assert_eq!(state.revision(1).rewritten, 0);
    }

    #[test]
    fn evicted_events_request_reconciliation_instead_of_silently_skipping() {
        let mut state = State::default();
        for _ in 0..=EVENTS {
            state.invalidate(Some(1), false, change(1));
        }
        assert!(state.since(1, 0).is_none());
        assert_eq!(state.since(1, 1).unwrap().updates.len(), EVENTS);
        assert!(state.since(1, state.cursor + 1).is_none());
        assert!(state.since(1, state.cursor).unwrap().updates.is_empty());
    }

    #[test]
    fn global_invalidations_and_poll_events_keep_their_relative_order() {
        let mut state = State::default();
        state.invalidate(Some(1), false, change(1));
        let before = state.stamp(1);
        state.publish(ReceivedChange::Poll(
            PollUpdate {
                solution_media: None,
                id: 7,
                target: None,
                definition: None,
                results: None,
                total: Some(3),
                solution: None,
                partial: true,
            }
            .into(),
        ));
        assert_eq!(state.revision(1), before.revision);
        state.invalidate(
            None,
            true,
            ReceivedChange::Delete {
                chat: None,
                messages: vec![10],
            },
        );
        let batch = state.since(1, before.cursor).unwrap();
        assert!(matches!(batch.updates[0].change, ReceivedChange::Poll(_)));
        assert!(matches!(
            batch.updates[1].change,
            ReceivedChange::Delete { .. }
        ));
        assert_eq!(batch.revision.all, before.revision.all + 1);
        assert_eq!(batch.revision.chat, 0);
    }

    #[test]
    fn timed_content_is_not_retained_by_the_received_event_journal() {
        let mut message = crate::demo::history(1).remove(0);
        message.ephemeral = true;
        let mut state = State::default();
        state.invalidate(
            Some(1),
            false,
            ReceivedChange::Message {
                chat: 1,
                message: Box::new(message),
                is_new: true,
                preserve_reactions: false,
            },
        );
        assert!(matches!(
            state.since(1, 0).unwrap().updates[0].change,
            ReceivedChange::Invalidate { chat: Some(1) }
        ));
    }

    #[test]
    fn poll_rpc_snapshots_cannot_overwrite_updates_received_while_they_were_in_flight() {
        let mut state = State::default();
        let start = state.stamp(1).cursor;
        state.invalidate(Some(2), true, change(2));
        assert!(state.poll_response_is_current(1, 10, 7, start));
        state.publish(ReceivedChange::Poll(
            PollUpdate {
                solution_media: None,
                id: 7,
                target: None,
                definition: None,
                results: None,
                total: Some(5),
                solution: None,
                partial: true,
            }
            .into(),
        ));
        assert!(!state.poll_response_is_current(1, 10, 7, start));
        let latest = state.stamp(1).cursor;
        assert!(state.poll_response_is_current(1, 10, 7, latest));
        state.invalidate(
            None,
            true,
            ReceivedChange::Delete {
                chat: None,
                messages: vec![10],
            },
        );
        assert!(!state.poll_response_is_current(1, 10, 7, latest));
        for _ in 0..=EVENTS {
            state.publish(change(2));
        }
        assert!(!state.poll_response_is_current(1, 10, 7, latest));
    }
}
