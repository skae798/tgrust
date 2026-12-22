use super::*;

// The document's alt text is only its primary emoji. A set's packs contain
// the complete many-to-many mapping, including secondary keywords.
fn key(emoji: &str) -> String {
    emoji
        .chars()
        .filter(|c| !matches!(c, '\u{fe0f}' | '\u{fe0e}' | '🏻'..='🏿'))
        .collect()
}

#[derive(Default)]
struct Pack {
    hash: i32,
    matches: HashMap<String, Vec<i64>>,
    documents: HashMap<i64, (Sticker, Document)>,
}

impl Pack {
    fn add(&mut self, emoji: &str, id: i64) {
        let emoji = key(emoji);
        if emoji.is_empty() {
            return;
        }
        let ids = self.matches.entry(emoji).or_default();
        if !ids.contains(&id) {
            ids.push(id)
        }
    }

    fn build(hash: i32, packs: Vec<enums::StickerPack>, docs: &[enums::Document]) -> Self {
        let mut pack = Self {
            hash,
            ..Self::default()
        };
        for enums::StickerPack::Pack(mapping) in packs {
            for id in mapping.documents {
                pack.add(&mapping.emoticon, id);
            }
        }
        for raw in docs {
            let doc = document_media(raw.clone());
            if let Some(sticker) = sticker_view(&doc) {
                pack.add(&sticker.emoji, sticker.id);
                pack.documents.insert(sticker.id, (sticker, doc));
            }
        }
        pack
    }
}

#[derive(Default)]
pub(super) struct Index {
    order: Vec<i64>,
    packs: HashMap<i64, Pack>,
}

impl Index {
    pub(super) fn cached(&self, id: i64) -> Option<CachedSticker> {
        self.order.iter().find_map(|&set| {
            let (_, doc) = self.packs.get(&set)?.documents.get(&id)?;
            Some(CachedSticker {
                document: doc.clone(),
                origin: Origin::Collection(StickerSource::Set(set)),
            })
        })
    }

    fn combine(&self, query: &str, global: &[Sticker], favorites: &HashSet<i64>) -> Vec<Sticker> {
        let mut seen = HashSet::new();
        let mut result = vec![];
        for (set, id) in self.matching(query) {
            let Some((sticker, _)) = self.packs[&set].documents.get(&id) else {
                continue;
            };
            if seen.insert(id) {
                let mut sticker = sticker.clone();
                sticker.favorite = favorites.contains(&id);
                result.push(sticker);
            }
        }
        result.extend(global.iter().filter(|s| seen.insert(s.id)).cloned());
        result
    }

    fn matching(&self, query: &str) -> Vec<(i64, i64)> {
        let query = key(query);
        let lists: Vec<_> = self
            .order
            .iter()
            .filter_map(|&set| {
                let pack = self.packs.get(&set)?;
                Some((set, pack.matches.get(&query)?))
            })
            .collect();
        // Round-robin so one large pack never crowds out the others.
        let mut result = vec![];
        for pos in 0..lists.iter().map(|(_, ids)| ids.len()).max().unwrap_or(0) {
            for &(set, ids) in &lists {
                if let Some(&id) = ids.get(pos) {
                    result.push((set, id));
                }
            }
        }
        result
    }
}

impl Telegram {
    pub fn sticker_index_changes(&self) -> watch::Receiver<()> {
        self.sticker_index.subscribe()
    }

    pub fn with_installed_stickers(&self, query: &str, global: &[Sticker]) -> Vec<Sticker> {
        let cache = self.stickers.lock().unwrap();
        cache.index.combine(query, global, &cache.favorites)
    }

    pub(super) fn index_pack(
        &self,
        set: &types::StickerSet,
        packs: Vec<enums::StickerPack>,
        docs: &[enums::Document],
    ) {
        let pack = Pack::build(set.hash, packs, docs);
        let mut cache = self.stickers.lock().unwrap();
        if cache.index.order.contains(&set.id) {
            cache.index.packs.insert(set.id, pack);
            self.sticker_index.send_replace(());
        }
    }

    pub async fn maintain_sticker_index(&self) {
        loop {
            // An install or uninstall supersedes a long initial scan.
            tokio::select! {
                _ = self.sticker_reload.notified() => {},
                _ = async {
                    let delay = if self.load_installed().await.is_ok() { 600 } else { 60 };
                    tokio::time::sleep(Duration::from_secs(delay)).await;
                } => {}
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    async fn load_installed(&self) -> Result<()> {
        let enums::messages::AllStickers::Stickers(all) = tokio::time::timeout(
            Duration::from_secs(12),
            self.client.invoke(&GetAllStickers { hash: 0 }),
        )
        .await??
        else {
            return Ok(());
        };
        let mut pending = vec![];
        {
            let mut cache = self.stickers.lock().unwrap();
            let mut order = vec![];
            for enums::StickerSet::Set(set) in all.sets {
                if set.archived || set.masks || set.emojis {
                    continue;
                }
                let input: enums::InputStickerSet = types::InputStickerSetId {
                    id: set.id,
                    access_hash: set.access_hash,
                }
                .into();
                cache.sets.insert(set.id, input.clone());
                order.push(set.id);
                if cache
                    .index
                    .packs
                    .get(&set.id)
                    .is_none_or(|p| p.hash != set.hash)
                {
                    pending.push((set.id, input));
                }
            }
            cache.index.packs.retain(|id, _| order.contains(id));
            cache.index.order = order;
        }
        self.sticker_index.send_replace(());
        let mut incomplete = false;
        for (id, stickerset) in pending {
            if let Ok(Ok(enums::messages::StickerSet::Set(result))) = tokio::time::timeout(
                Duration::from_secs(10),
                self.client.invoke(&GetStickerSet {
                    stickerset,
                    hash: 0,
                }),
            )
            .await
            {
                let enums::StickerSet::Set(set) = result.set;
                if set.id == id && !set.archived && !set.emojis && !set.masks {
                    self.index_pack(&set, result.packs, &result.documents);
                }
            } else {
                incomplete = true;
            }
            tokio::time::sleep(Duration::from_millis(160)).await;
        }
        ensure!(!incomplete, "Some installed packs are unavailable");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn secondary_emoji_finds_sendable_installed_document_before_global_results() {
        let doc = super::super::tests::sample("image/webp");
        let raw = doc.raw.document.unwrap();
        let pack = Pack::build(
            3,
            vec![
                types::StickerPack {
                    emoticon: "❤️".into(),
                    documents: vec![17],
                }
                .into(),
            ],
            &[raw],
        );
        let mut index = Index {
            order: vec![10],
            packs: HashMap::from([(10, pack)]),
        };
        let common = Sticker {
            id: 112,
            emoji: "❤".into(),
            kind: StickerKind::Static,
            favorite: false,
        };
        let global = [common.clone(), Sticker { id: 17, ..common }];
        let matches = index.combine("❤", &global, &HashSet::from([17]));
        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0].id, 17);
        assert_eq!(matches[0].emoji, "🐱");
        assert!(matches[0].favorite);
        assert_eq!(matches[1].id, 112);
        assert_eq!(index.cached(17).unwrap().document.id(), 17);
        index.order.clear();
        assert_eq!(index.combine("❤", &global, &HashSet::new()), global);
    }

    #[test]
    fn installed_aliases_round_robin_preserve_sequences() {
        let mut a = Pack::build(
            1,
            vec![
                types::StickerPack {
                    emoticon: "❤️".into(),
                    documents: vec![1, 2, 2, 3],
                }
                .into(),
            ],
            &[],
        );
        a.add("🐱", 1);
        let mut b = Pack::default();
        b.add("❤", 4);
        b.add("👍", 5);
        b.add("👨‍🚀", 6);
        let mut index = Index {
            order: vec![10, 20],
            packs: HashMap::from([(10, a), (20, b)]),
        };
        assert_eq!(index.matching("❤"), [(10, 1), (20, 4), (10, 2), (10, 3)]);
        assert_eq!(index.matching("🐱"), [(10, 1)]);
        assert_eq!(index.matching("👍🏾"), [(20, 5)]);
        assert!(index.matching("👨").is_empty());
        index.order.remove(0);
        assert_eq!(index.matching("❤️"), [(20, 4)]);
    }
}
