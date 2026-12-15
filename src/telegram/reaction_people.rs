use super::*;
use crate::model::{Conversation, ReactionAuthor, ReactionChoice, ReactionPage};
use grammers_client::tl::functions::messages::{GetMessageReactionsList, ReadReactions};

pub(super) fn reaction_filter(choice: ReactionChoice) -> enums::Reaction {
    match choice.custom {
        Some(document_id) => {
            enums::Reaction::CustomEmoji(types::ReactionCustomEmoji { document_id })
        }
        None => enums::Reaction::Emoji(types::ReactionEmoji {
            emoticon: choice.emoji,
        }),
    }
}

fn read_request(peer: enums::InputPeer, topic: Option<i32>) -> ReadReactions {
    ReadReactions {
        peer,
        top_msg_id: topic,
        saved_peer_id: None,
    }
}

impl Telegram {
    pub async fn read_reactions(&self, target: Conversation) -> Result<()> {
        let peer = if target.topic.is_some() {
            self.forum_peer(target.chat).await?
        } else {
            self.peer(target.chat).await?
        };
        let request = read_request(peer.into(), target.topic);
        loop {
            let enums::messages::AffectedHistory::History(page) =
                self.client.invoke(&request).await?;
            if page.offset <= 0 {
                return Ok(());
            }
        }
    }

    pub async fn reaction_people(
        &self,
        chat: i64,
        id: i32,
        filter: Option<ReactionChoice>,
        offset: Option<String>,
    ) -> Result<ReactionPage> {
        let peer = self.peer(chat).await?;
        let item = self
            .message_by_id(peer, id)
            .await?
            .context("Сообщение недоступно")?;
        let permitted = matches!(&item.raw, enums::Message::Message(raw)
            if raw.reactions.as_ref().is_some_and(|enums::MessageReactions::Reactions(data)| data.can_see_list && !data.reactions_as_tags));
        anyhow::ensure!(
            permitted && !item.post() && !matches!(item.peer(), Some(Peer::Channel(_))),
            "Список реакций недоступен"
        );
        let reaction = filter.map(reaction_filter);
        let enums::messages::MessageReactionsList::List(page) = self
            .client
            .invoke(&GetMessageReactionsList {
                peer: peer.into(),
                id,
                reaction: reaction.clone(),
                offset: offset.clone(),
                limit: 50,
            })
            .await?;
        let peers = self.peers_from_entities(page.users, page.chats);
        let mut authors = Vec::new();
        let mut refs = HashMap::new();
        for enums::MessagePeerReaction::Reaction(entry) in page.reactions {
            if reaction
                .as_ref()
                .is_some_and(|filter| filter != &entry.reaction)
            {
                continue;
            }
            let choice = match entry.reaction {
                enums::Reaction::Emoji(value) => value.emoticon.as_str().into(),
                enums::Reaction::CustomEmoji(value) => ReactionChoice {
                    emoji: "✦".into(),
                    custom: Some(value.document_id),
                },
                _ => continue,
            };
            let source = PeerId::from(entry.peer_id);
            let profile = peers.get(&source);
            let author = profile.and_then(peer_author);
            let mut peer = None;
            if let (Some(profile), Some(id)) = (profile, source.bot_api_dialog_id())
                && let Some(reference) = profile.to_ref().await.ok().flatten()
            {
                refs.insert(id, reference);
                peer = Some(id);
            }
            let (name, avatar) = author.map_or_else(
                || ("Недоступный профиль".into(), None),
                |a| (a.name, a.avatar),
            );
            authors.push(ReactionAuthor {
                peer,
                name,
                avatar: avatar.filter(|_| peer.is_some()),
                choice,
                date: i64::from(entry.date),
            });
        }
        self.peers.write().await.extend(refs);
        Ok(ReactionPage {
            authors,
            next: page
                .next_offset
                .filter(|s| !s.is_empty() && offset.as_ref() != Some(s)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reaction_reads_preserve_the_exact_topic() {
        let peer = enums::InputPeer::Channel(types::InputPeerChannel {
            channel_id: 42,
            access_hash: 0,
        });
        for topic in [None, Some(1), Some(987)] {
            let request = read_request(peer.clone(), topic);
            assert_eq!(request.peer, peer);
            assert_eq!(request.top_msg_id, topic);
            assert!(request.saved_peer_id.is_none());
        }
    }

    #[test]
    fn private_counts_and_saved_tags_never_enable_the_people_list() {
        let mut data = types::MessageReactions {
            min: false,
            can_see_list: false,
            reactions_as_tags: false,
            results: vec![enums::ReactionCount::Count(types::ReactionCount {
                chosen_order: Some(0),
                count: 5,
                reaction: reaction_filter(ReactionChoice {
                    emoji: "✦".into(),
                    custom: Some(1234),
                }),
            })],
            recent_reactions: None,
            top_reactors: None,
        };
        let projected = project_reactions(&data);
        assert_eq!(projected[0].custom, Some(1234));
        assert!(projected[0].chosen && !projected[0].can_list);
        data.can_see_list = true;
        assert!(project_reactions(&data)[0].can_list);
        data.reactions_as_tags = true;
        assert!(!project_reactions(&data)[0].can_list);
    }
}
