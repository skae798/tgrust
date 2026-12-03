use anyhow::{Context, Result, ensure};

use super::{Telegram, enums, types};
use crate::model::{BotButtonAction, BotCallbackRequest, BotMarkup, PeerProfile};

fn validate(request: &BotCallbackRequest, current: &BotMarkup, user: i64) -> Result<()> {
    ensure!(user > 0 && request.message > 0, "Профиль недоступен");
    ensure!(request.keyboard == *current, "Кнопки сообщения изменились");
    let BotMarkup::Inline { rows, .. } = current else {
        anyhow::bail!("Это не inline-клавиатура")
    };
    ensure!(
        rows.get(request.row)
            .and_then(|row| row.get(request.column))
            .is_some_and(|button| button.action == BotButtonAction::UserProfile(user)),
        "Кнопка профиля изменилась"
    );
    Ok(())
}

impl Telegram {
    pub async fn bot_button_profile(
        &self,
        user: i64,
        request: BotCallbackRequest,
    ) -> Result<PeerProfile> {
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            let peer = self.peer(request.target.chat).await?;
            let message = self
                .message_by_id(peer, request.message)
                .await?
                .context("Сообщение с кнопкой больше недоступно")?;
            ensure!(
                message.id() == request.message && message.peer_id() == peer.id,
                "Источник кнопки изменился"
            );
            ensure!(
                request
                    .target
                    .topic
                    .is_none_or(|topic| super::forum_topics::message_topic(&message.raw)
                        .unwrap_or(crate::model::GENERAL_TOPIC)
                        == topic),
                "Сообщение относится к другой теме"
            );
            let current = super::bot_controls::project_markup(message.reply_markup().as_ref())
                .context("Кнопки сообщения больше недоступны")?;
            validate(&request, &current, user)?;
            // This reference resolves a user mentioned by the source button even
            // when the account has no dialog/access hash cached for that user.
            let enums::users::UserFull::Full(result) = self
                .client
                .invoke(&grammers_client::tl::functions::users::GetFullUser {
                    id: types::InputUserFromMessage {
                        peer: peer.into(),
                        msg_id: request.message,
                        user_id: user,
                    }
                    .into(),
                })
                .await?;
            let profile = self.user_profile_result(user, result.clone())?;
            if let Some(raw) = result.users.into_iter().find(|raw| raw.id() == user) {
                let resolved = grammers_client::peer::User::from_raw(&self.client, raw);
                if let Some(reference) =
                    resolved.to_ref().await.map_err(anyhow::Error::from_boxed)?
                {
                    self.peers.write().await.insert(user, reference);
                }
            }
            Ok(profile)
        })
        .await
        .context("Загрузка профиля заняла слишком много времени")?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BotButton, BotButtonStyle};

    fn markup(action: BotButtonAction) -> BotMarkup {
        BotMarkup::Inline {
            force_reply: false,
            rows: vec![vec![BotButton {
                text: "Профиль".into(),
                action,
                style: BotButtonStyle::Default,
                icon: None,
            }]],
        }
    }

    #[test]
    fn profile_buttons_preserve_user_ids_and_reject_replaced_sources() {
        let raw: enums::ReplyMarkup = types::ReplyInlineMarkup {
            force_reply: false,
            rows: vec![
                types::KeyboardInlineButtonRow {
                    buttons: vec![
                        types::KeyboardInlineButton {
                            text: "Профиль".into(),
                            style: None,
                            r#type: types::InlineButtonTypeUserProfile { user_id: 10 }.into(),
                        }
                        .into(),
                    ],
                }
                .into(),
            ],
        }
        .into();
        let current = super::super::bot_controls::project_markup(Some(&raw)).unwrap();
        let mut request = BotCallbackRequest {
            target: 7.into(),
            message: 1,
            row: 0,
            column: 0,
            keyboard: markup(BotButtonAction::UserProfile(10)),
        };
        assert!(validate(&request, &current, 10).is_ok());
        assert!(validate(&request, &current, 11).is_err());
        assert!(validate(&request, &markup(BotButtonAction::UserProfile(11)), 10).is_err());
        assert!(
            validate(
                &request,
                &markup(BotButtonAction::CopyText("10".into())),
                10
            )
            .is_err()
        );
        request.column = 1;
        assert!(validate(&request, &current, 10).is_err());
        request.column = 0;
        request.message = 0;
        assert!(validate(&request, &current, 10).is_err());
        assert!(validate(&request, &current, 0).is_err());
    }
}
