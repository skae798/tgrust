use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::model::{HistoryRevision, ReplyPreview};

const CAPACITY: usize = 128;
const FRESHNESS: Duration = Duration::from_secs(30);

struct Entry {
    chat: i64,
    id: i32,
    revision: HistoryRevision,
    loaded: Instant,
    preview: ReplyPreview,
}

#[derive(Default)]
pub(super) struct Cache {
    entries: VecDeque<Entry>,
    generation: u64,
}

impl Cache {
    pub(super) fn clear(&mut self) {
        self.entries.clear();
        // Name changes need to invalidate requests already in flight, too.
        self.generation = self.generation.wrapping_add(1);
    }

    fn get(
        &self,
        chat: i64,
        id: i32,
        revision: HistoryRevision,
        now: Instant,
    ) -> Option<ReplyPreview> {
        self.entries
            .iter()
            .find(|entry| {
                entry.chat == chat
                    && entry.id == id
                    && revision.can_keep_older(entry.revision)
                    && now.saturating_duration_since(entry.loaded) < FRESHNESS
            })
            .map(|entry| entry.preview.clone())
    }

    fn remember(&mut self, entry: Entry) {
        if entry.preview.text.len() > 16 * 1024
            || entry
                .preview
                .sender
                .as_ref()
                .is_some_and(|name| name.len() > 1024)
        {
            return;
        }
        if self
            .entries
            .iter()
            .any(|old| old.chat == entry.chat && old.id == entry.id && old.loaded > entry.loaded)
        {
            return;
        }
        self.entries
            .retain(|old| old.chat != entry.chat || old.id != entry.id);
        self.entries.push_back(entry);
        while self.entries.len() > CAPACITY {
            self.entries.pop_front();
        }
    }
}

pub(super) fn preview(message: &crate::model::Message) -> Option<(i32, ReplyPreview)> {
    (!message.ephemeral && message.id > 0).then(|| (message.id, message.reply_preview()))
}

pub(super) async fn resolve<F, Fut>(
    cache: &Mutex<Cache>,
    chat: Option<i64>,
    revision: HistoryRevision,
    mut ids: Vec<i32>,
    started: Instant,
    load: F,
    current: impl FnOnce() -> HistoryRevision,
) -> HashMap<i32, ReplyPreview>
where
    F: FnOnce(Vec<i32>) -> Fut,
    Fut: Future<Output = Option<Vec<(i32, ReplyPreview)>>>,
{
    ids.retain(|id| *id > 0);
    ids.sort_unstable();
    ids.dedup();
    let (mut previews, generation) = {
        let mut cache = cache.lock().unwrap();
        cache
            .entries
            .retain(|entry| started.saturating_duration_since(entry.loaded) < FRESHNESS);
        let previews = ids
            .iter()
            .filter_map(|&id| Some((id, cache.get(chat?, id, revision, started)?)))
            .collect::<HashMap<_, _>>();
        (previews, cache.generation)
    };
    ids.retain(|id| !previews.contains_key(id));
    if ids.is_empty() {
        return previews;
    }
    let requested: HashSet<_> = ids.iter().copied().collect();
    // No cache or history lock is held while fetching missing originals/authors.
    let Some(loaded) = load(ids).await else {
        return previews;
    };
    let fresh = current().can_keep_older(revision);
    let mut cache = cache.lock().unwrap();
    for (id, preview) in loaded {
        if !requested.contains(&id) {
            continue;
        }
        if let Some(chat) = chat
            && fresh
            && generation == cache.generation
        {
            cache.remember(Entry {
                chat,
                id,
                revision,
                loaded: started,
                preview: preview.clone(),
            });
        }
        previews.insert(id, preview);
    }
    previews
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn preview() -> ReplyPreview {
        ReplyPreview {
            sender: Some("Вымышленный автор".into()),
            text: "Вымышленный ответ".into(),
            self_authored: false,
        }
    }

    #[test]
    fn an_unchanged_reply_does_not_wait_for_another_network_round_trip() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            let cache = Mutex::new(Cache::default());
            let revision = HistoryRevision::default();
            let now = Instant::now();
            let first = resolve(
                &cache,
                Some(10),
                revision,
                vec![1],
                now,
                |ids| async move { Some(ids.into_iter().map(|id| (id, preview())).collect()) },
                || revision,
            )
            .await;
            assert_eq!(first[&1].sender.as_deref(), Some("Вымышленный автор"));
            let (_release, held) = tokio::sync::oneshot::channel::<()>();
            let repeated = resolve(
                &cache,
                Some(10),
                revision,
                vec![1],
                now + Duration::from_secs(1),
                |_| async move {
                    let _ = held.await;
                    Some(vec![(1, preview())])
                },
                || revision,
            );
            let result = tokio::time::timeout(Duration::from_millis(250), repeated).await;
            assert!(
                result.is_ok(),
                "An unchanged reply waited for another network request"
            );
            assert_eq!(result.unwrap()[&1].text, preview().text);
        });
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
    }

    fn entry(chat: i64, id: i32, loaded: Instant) -> Entry {
        Entry {
            chat,
            id,
            loaded,
            revision: HistoryRevision::default(),
            preview: preview(),
        }
    }

    #[test]
    fn identities_expiry_and_structural_changes_bound_reuse() {
        let mut cache = Cache::default();
        let now = Instant::now();
        cache.remember(entry(10, 1, now));
        let revision = HistoryRevision::default();
        assert!(cache.get(10, 1, revision, now).is_some());
        assert!(cache.get(20, 1, revision, now).is_none());
        assert!(cache.get(10, 2, revision, now).is_none());
        assert!(
            cache
                .get(
                    10,
                    1,
                    HistoryRevision {
                        chat: 1,
                        ..revision
                    },
                    now
                )
                .is_some()
        );
        assert!(
            cache
                .get(
                    10,
                    1,
                    HistoryRevision {
                        rewritten: 1,
                        ..revision
                    },
                    now
                )
                .is_none()
        );
        assert!(
            cache
                .get(10, 1, HistoryRevision { all: 1, ..revision }, now)
                .is_none()
        );
        assert!(cache.get(10, 1, revision, now + FRESHNESS).is_none());
    }

    #[test]
    fn only_missing_ids_are_requested_and_errors_preserve_valid_cached_previews() {
        runtime().block_on(async {
            let now = Instant::now();
            let mut state = Cache::default();
            state.remember(entry(10, 1, now));
            let cache = Mutex::new(state);
            let revision = HistoryRevision::default();
            let result = resolve(
                &cache,
                Some(10),
                revision,
                vec![2, 1, 2, 0, -1],
                now,
                |ids| async move {
                    assert_eq!(ids, vec![2]);
                    None
                },
                || revision,
            )
            .await;
            assert_eq!(result.len(), 1);
            assert!(result.contains_key(&1));
            assert!(cache.lock().unwrap().get(10, 2, revision, now).is_none());
            let result = resolve(
                &cache,
                Some(10),
                revision,
                vec![1, 2],
                now,
                |ids| async move {
                    assert_eq!(ids, vec![2]);
                    Some(vec![(2, preview()), (99, preview())])
                },
                || revision,
            )
            .await;
            assert_eq!(result.len(), 2);
            assert!(cache.lock().unwrap().get(10, 99, revision, now).is_none());
        });
    }

    #[test]
    fn a_clear_or_rewrite_during_fetch_cannot_repopulate_old_metadata() {
        runtime().block_on(async {
            for clear in [true, false] {
                let cache = Mutex::new(Cache::default());
                let revision = HistoryRevision::default();
                let result = resolve(
                    &cache,
                    Some(10),
                    revision,
                    vec![1],
                    Instant::now(),
                    |_| async { Some(vec![(1, preview())]) },
                    || {
                        if clear {
                            cache.lock().unwrap().clear();
                            revision
                        } else {
                            HistoryRevision {
                                rewritten: 1,
                                ..revision
                            }
                        }
                    },
                )
                .await;
                assert!(result.contains_key(&1));
                assert!(cache.lock().unwrap().entries.is_empty());
            }
        });
    }

    #[test]
    fn a_late_completion_does_not_replace_a_newer_snapshot() {
        let mut cache = Cache::default();
        let now = Instant::now();
        let mut newer = entry(10, 1, now + Duration::from_secs(1));
        newer.preview.sender = Some("Новое имя".into());
        cache.remember(newer);
        cache.remember(entry(10, 1, now));
        assert_eq!(
            cache
                .get(
                    10,
                    1,
                    HistoryRevision::default(),
                    now + Duration::from_secs(2)
                )
                .unwrap()
                .sender
                .as_deref(),
            Some("Новое имя")
        );
        assert_eq!(cache.entries.len(), 1);
    }

    #[test]
    fn cache_memory_is_bounded_and_oversized_previews_are_not_retained() {
        let mut cache = Cache::default();
        let now = Instant::now();
        for id in 1..=CAPACITY as i32 + 1 {
            cache.remember(entry(10, id, now));
        }
        assert_eq!(cache.entries.len(), CAPACITY);
        assert!(cache.get(10, 1, HistoryRevision::default(), now).is_none());
        for name in [false, true] {
            let mut large = entry(20, 1, now);
            if name {
                large.preview.sender = Some("я".repeat(1024));
            } else {
                large.preview.text = "я".repeat(16 * 1024);
            }
            cache.remember(large);
            assert!(cache.get(20, 1, HistoryRevision::default(), now).is_none());
        }
    }

    #[test]
    fn requests_without_a_chat_identity_do_not_populate_an_account_cache() {
        runtime().block_on(async {
            let cache = Mutex::new(Cache::default());
            let revision = HistoryRevision::default();
            let result = resolve(
                &cache,
                None,
                revision,
                vec![1],
                Instant::now(),
                |_| async { Some(vec![(1, preview())]) },
                || revision,
            )
            .await;
            assert!(result.contains_key(&1));
            assert!(cache.lock().unwrap().entries.is_empty());
        });
    }

    #[test]
    fn expiring_originals_do_not_produce_a_retained_reply_preview() {
        let mut message = crate::demo::poll_message(10, Default::default());
        message.poll = None;
        message.text = "Вымышленный текст".into();
        assert!(super::preview(&message).is_some());
        message.ephemeral = true;
        assert!(super::preview(&message).is_none());
    }

    #[test]
    fn received_message_revisions_reuse_originals_but_edits_require_a_fresh_preview() {
        use crate::model::ReceivedChange;
        use crate::telegram::history_updates::State;

        runtime().block_on(async {
            let now = Instant::now();
            let mut initial = Cache::default();
            initial.remember(entry(10, 1, now));
            let cache = Mutex::new(initial);
            let mut received = State::default();
            let mut message = crate::demo::history(7).remove(0);
            message.id = 20;
            received.invalidate(
                Some(10),
                false,
                ReceivedChange::Message {
                    chat: 10,
                    message: Box::new(message.clone()),
                    is_new: true,
                    preserve_reactions: false,
                },
            );
            let revision = received.revision(10);
            let reused = resolve(
                &cache,
                Some(10),
                revision,
                vec![1],
                now + Duration::from_secs(1),
                |_| async { panic!("A new received reply refetched its unchanged original") },
                || received.revision(10),
            )
            .await;
            assert_eq!(reused[&1].text, preview().text);

            message.id = 1;
            received.invalidate(
                Some(10),
                true,
                ReceivedChange::Message {
                    chat: 10,
                    message: Box::new(message),
                    is_new: false,
                    preserve_reactions: false,
                },
            );
            let mut edited = preview();
            edited.text = "Изменённый вымышленный оригинал".into();
            let loaded = edited.clone();
            let refreshed = resolve(
                &cache,
                Some(10),
                received.revision(10),
                vec![1],
                now + Duration::from_secs(2),
                |ids| async move {
                    assert_eq!(ids, vec![1]);
                    Some(vec![(1, loaded)])
                },
                || received.revision(10),
            )
            .await;
            assert_eq!(refreshed[&1].text, edited.text);
        });
    }
}
