use anyhow::{Context, Result, ensure};

use super::{InputMessage, Telegram, enums, types};
use crate::model::{BotContactOffer, BotReplyRequest, Message, SharedContact};

fn contact_fields(
    user: i64,
    own: bool,
    bot: bool,
    phone: Option<&str>,
    first: Option<&str>,
    last: Option<&str>,
) -> Result<SharedContact> {
    ensure!(
        own && !bot && user > 0,
        "Не удалось подтвердить контакт этого аккаунта"
    );
    let number = phone.context("Telegram не вернул номер этого аккаунта")?;
    let number = format!("+{}", number.strip_prefix('+').unwrap_or(number));
    let phone =
        super::normalize_phone(&number).context("Номер аккаунта недоступен для отправки")?;
    Ok(SharedContact {
        user,
        phone,
        first_name: first.unwrap_or_default().to_owned(),
        last_name: last.unwrap_or_default().to_owned(),
    })
}

fn validate_confirmation(
    request: &BotReplyRequest,
    confirmed: &BotContactOffer,
    current: &BotContactOffer,
) -> Result<()> {
    request.contact_request()?;
    ensure!(
        confirmed.recipient == request.target.chat && current.recipient == confirmed.recipient,
        "Получатель запроса изменился. Откройте подтверждение снова"
    );
    ensure!(
        confirmed.contact == current.contact,
        "Контакт аккаунта изменился. Откройте подтверждение снова"
    );
    Ok(())
}

fn media(contact: &SharedContact) -> enums::InputMedia {
    types::InputMediaContact {
        phone_number: contact.phone.clone(),
        first_name: contact.first_name.clone(),
        last_name: contact.last_name.clone(),
        vcard: String::new(),
    }
    .into()
}

impl Telegram {
    pub async fn prepare_bot_contact(&self, request: &BotReplyRequest) -> Result<BotContactOffer> {
        request.contact_request()?;
        let (_, bot, _) = self.private_bot_reply(request).await?;
        // The confirmation is always based on this account's fresh server data,
        // never a selected contact or a number supplied by the bot.
        let own = self.client.get_me().await?;
        let contact = contact_fields(
            own.id().bot_api_dialog_id().unwrap_or_default(),
            own.is_self(),
            own.is_bot(),
            own.phone(),
            own.first_name(),
            own.last_name(),
        )?;
        Ok(BotContactOffer {
            recipient: request.target.chat,
            recipient_name: bot.full_name(),
            recipient_username: bot.username().map(str::to_owned),
            contact,
        })
    }

    pub async fn send_bot_contact(
        &self,
        request: &BotReplyRequest,
        confirmed: &BotContactOffer,
        random_id: i64,
    ) -> Result<Option<Message>> {
        ensure!(random_id != 0, "Отсутствует идентификатор отправки");
        request.contact_request()?;
        let current = self.prepare_bot_contact(request).await?;
        validate_confirmation(request, confirmed, &current)?;
        // A hide/replacement received while fetching our own contact must also
        // prevent sharing. Only the already confirmed fields enter the payload.
        let (peer, _, _) = self.private_bot_reply(request).await?;
        let own = self.self_id().await?;
        let profile = self.profile.read().await.clone();
        match self
            .client
            .send_message(
                peer,
                InputMessage::new()
                    .media(media(&confirmed.contact))
                    .reply_to(Some(request.message))
                    .random_id(random_id),
            )
            .await
        {
            Ok(message) => Ok(Some(self.message_view(&message, own, profile.as_deref()))),
            Err(error) if error.is("RANDOM_ID_DUPLICATE") => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BotButton, BotButtonAction, BotMarkup};

    fn request() -> BotReplyRequest {
        BotReplyRequest {
            target: 7.into(),
            message: 20,
            row: 0,
            column: 0,
            keyboard: BotMarkup::Reply {
                rows: vec![vec![BotButton {
                    text: "Контакт".into(),
                    action: BotButtonAction::RequestContact,
                    style: Default::default(),
                    icon: None,
                }]],
                resize: true,
                single_use: true,
                selective: false,
                persistent: false,
                force_reply: false,
                placeholder: None,
            },
        }
    }

    fn offer() -> BotContactOffer {
        BotContactOffer {
            recipient: 7,
            recipient_name: "Вымышленный бот".into(),
            recipient_username: Some("ExampleBot".into()),
            contact: contact_fields(
                4,
                true,
                false,
                Some("12025550100"),
                Some("Алексей"),
                Some("Тестов"),
            )
            .unwrap(),
        }
    }

    #[test]
    fn contact_payload_is_own_fresh_contact_without_other_vcard_fields() {
        let contact = offer().contact;
        assert_eq!(contact.phone, "+12025550100");
        assert_eq!(contact.summary(), "Контакт · Алексей Тестов\n+12025550100");
        let enums::InputMedia::Contact(raw) = media(&contact) else {
            panic!("Not contact media")
        };
        assert_eq!(raw.phone_number, contact.phone);
        assert_eq!(raw.first_name, contact.first_name);
        assert_eq!(raw.last_name, contact.last_name);
        assert!(raw.vcard.is_empty());
        for (id, own, bot, phone) in [
            (0, true, false, Some("12025550100")),
            (4, false, false, Some("12025550100")),
            (4, true, true, Some("12025550100")),
            (4, true, false, None),
            (4, true, false, Some("invalid")),
        ] {
            assert!(contact_fields(id, own, bot, phone, None, None).is_err());
        }
    }

    #[test]
    fn confirmation_rejects_other_accounts_contacts_recipients_and_button_kinds() {
        let request = request();
        let confirmed = offer();
        assert!(validate_confirmation(&request, &confirmed, &offer()).is_ok());
        for field in 0..5 {
            let mut changed = offer();
            match field {
                0 => changed.recipient += 1,
                1 => changed.contact.user += 1,
                2 => changed.contact.phone = "+12025550101".into(),
                3 => changed.contact.first_name = "Другое имя".into(),
                _ => changed.contact.last_name = "Другая фамилия".into(),
            }
            assert!(validate_confirmation(&request, &confirmed, &changed).is_err());
        }
        for field in 0..6 {
            let mut changed = request.clone();
            match field {
                0 => changed.target.chat = -1,
                1 => changed.target.topic = Some(1),
                2 => changed.message = 0,
                3 => changed.column = 2,
                4 => changed.keyboard = BotMarkup::Hide { selective: false },
                _ => {
                    if let BotMarkup::Reply { rows, .. } = &mut changed.keyboard {
                        rows[0][0].action = BotButtonAction::SendText;
                    }
                }
            }
            assert!(validate_confirmation(&changed, &confirmed, &offer()).is_err());
        }
        let mut renamed_bot = offer();
        renamed_bot.recipient_name = "Новое имя того же бота".into();
        assert!(validate_confirmation(&request, &confirmed, &renamed_bot).is_ok());
    }
}
