use super::*;
use crate::model::{ReactionChoice, ReactionMenu};

#[derive(Default)]
pub(super) struct Cache {
    standard: Option<(Instant, Vec<String>)>,
    recent: Option<(Instant, i64, ReactionMenu)>,
    history: Option<(Instant, Vec<enums::Reaction>)>,
}

fn allowed(standard: &[String], policy: enums::ChatReactions) -> Vec<ReactionChoice> {
    match policy {
        enums::ChatReactions::None => Vec::new(),
        enums::ChatReactions::All(_) => standard.iter().map(|s| s.as_str().into()).collect(),
        enums::ChatReactions::Some(list) => list
            .reactions
            .into_iter()
            .filter_map(|item| match item {
                enums::Reaction::Emoji(item) if standard.contains(&item.emoticon) => {
                    Some(item.emoticon.as_str().into())
                }
                enums::Reaction::CustomEmoji(item) => Some(ReactionChoice {
                    custom: Some(item.document_id),
                    emoji: String::new(),
                }),
                _ => None,
            })
            .collect(),
    }
}

fn prioritize(choices: &mut Vec<ReactionChoice>, recent: &[enums::Reaction], allow_custom: bool) {
    for item in recent.iter().rev() {
        let found = choices.iter().position(|choice| match item {
            enums::Reaction::Emoji(value) => {
                choice.custom.is_none() && choice.emoji == value.emoticon
            }
            enums::Reaction::CustomEmoji(value) => choice.custom == Some(value.document_id),
            _ => false,
        });
        if let Some(i) = found {
            let choice = choices.remove(i);
            choices.insert(0, choice);
        } else if allow_custom && let enums::Reaction::CustomEmoji(value) = item {
            choices.insert(
                0,
                ReactionChoice {
                    emoji: String::new(),
                    custom: Some(value.document_id),
                },
            );
        }
    }
}

impl Telegram {
    pub async fn reaction_choices(&self, chat: i64) -> Result<ReactionMenu> {
        let mut cache = self.reaction_menu.lock().await;
        if let Some((when, id, choices)) = &cache.recent
            && *id == chat
            && when.elapsed() < Duration::from_secs(60)
        {
            return Ok(choices.clone());
        }
        let peer = self.peer(chat).await?;
        let (policy, limit) = if peer.id.kind() == PeerKind::User {
            (
                Some(enums::ChatReactions::All(types::ChatReactionsAll {
                    allow_custom: true,
                })),
                None,
            )
        } else {
            match self.full_chat(peer).await?.full_chat {
                enums::ChatFull::Full(chat) => (chat.available_reactions, chat.reactions_limit),
                enums::ChatFull::ChannelFull(chat) => {
                    (chat.available_reactions, chat.reactions_limit)
                }
                _ => (None, None),
            }
        };
        let limit = limit
            .and_then(|value| usize::try_from(value).ok())
            .filter(|n| *n > 0);
        let policy = policy.unwrap_or(enums::ChatReactions::None);
        if matches!(policy, enums::ChatReactions::None) {
            let empty = ReactionMenu {
                choices: vec![],
                limit,
            };
            cache.recent = Some((Instant::now(), chat, empty.clone()));
            return Ok(empty);
        }
        let premium = matches!(self.profile().await.as_deref(), Some(Peer::User(user)) if matches!(&user.raw,enums::User::User(raw) if raw.premium));
        if cache
            .standard
            .as_ref()
            .is_none_or(|(when, _)| when.elapsed() >= Duration::from_secs(900))
        {
            let enums::messages::AvailableReactions::Reactions(data) = self
                .client
                .invoke(
                    &grammers_client::tl::functions::messages::GetAvailableReactions { hash: 0 },
                )
                .await?
            else {
                bail!("Каталог реакций недоступен")
            };
            cache.standard = Some((
                Instant::now(),
                data.reactions
                    .into_iter()
                    .filter_map(|enums::AvailableReaction::Reaction(item)| {
                        (!item.inactive && (!item.premium || premium)).then_some(item.reaction)
                    })
                    .collect(),
            ));
        }
        let custom =
            premium && matches!(&policy,enums::ChatReactions::All(all) if all.allow_custom);
        let mut choices = allowed(
            &cache.standard.as_ref().context("Нет каталога реакций")?.1,
            policy,
        );
        if cache
            .history
            .as_ref()
            .is_none_or(|(when, _)| when.elapsed() >= Duration::from_secs(60))
            && let Ok(Ok(enums::messages::Reactions::Reactions(recent))) = tokio::time::timeout(
                Duration::from_secs(2),
                self.client.invoke(
                    &grammers_client::tl::functions::messages::GetRecentReactions {
                        limit: 100,
                        hash: 0,
                    },
                ),
            )
            .await
        {
            cache.history = Some((Instant::now(), recent.reactions));
        }
        if let Some((_, recent)) = &cache.history {
            prioritize(&mut choices, recent, custom);
        }
        let ids: Vec<_> = choices.iter().filter_map(|r| r.custom).collect();
        for chunk in ids.chunks(100) {
            let Ok(docs) = self
                .client
                .invoke(
                    &grammers_client::tl::functions::messages::GetCustomEmojiDocuments {
                        document_id: chunk.to_vec(),
                    },
                )
                .await
            else {
                continue;
            };
            for doc in docs {
                if let enums::Document::Document(doc) = doc
                    && let Some(choice) = choices.iter_mut().find(|r| r.custom == Some(doc.id))
                    && let Some(alt) = doc.attributes.into_iter().find_map(|attr| match attr {
                        enums::DocumentAttribute::CustomEmoji(meta) => Some(meta.alt),
                        _ => None,
                    })
                {
                    choice.emoji = alt;
                }
            }
        }
        choices.retain(|r| !r.emoji.is_empty());
        let menu = ReactionMenu { choices, limit };
        cache.recent = Some((Instant::now(), chat, menu.clone()));
        Ok(menu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restrict_reactions_to_chat_and_active_catalog() {
        let standard = vec!["👍".to_owned(), "❤".to_owned()];
        assert!(allowed(&standard, enums::ChatReactions::None).is_empty());
        let policy = enums::ChatReactions::Some(types::ChatReactionsSome {
            reactions: vec![
                enums::Reaction::Paid,
                enums::Reaction::Emoji(types::ReactionEmoji {
                    emoticon: "👍".into(),
                }),
                enums::Reaction::Emoji(types::ReactionEmoji {
                    emoticon: "🔥".into(),
                }),
                enums::Reaction::CustomEmoji(types::ReactionCustomEmoji { document_id: 123 }),
            ],
        });
        let mut list = allowed(&standard, policy);
        prioritize(
            &mut list,
            &[
                enums::Reaction::Emoji(types::ReactionEmoji {
                    emoticon: "🔥".into(),
                }),
                enums::Reaction::CustomEmoji(types::ReactionCustomEmoji { document_id: 222 }),
            ],
            false,
        );
        assert_eq!(list.len(), 2);
        assert_eq!(list[0], "👍".into());
        assert_eq!(list[1].custom, Some(123));
    }
}
