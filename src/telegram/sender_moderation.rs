use super::{Telegram, enums};
use crate::model::{
    MemberChange, MemberModeration, MessageSenderSource, SenderModerationContext,
    SenderModerationKind,
};
use anyhow::{Context, Result, ensure};

impl Telegram {
    pub async fn prepare_sender_moderation(
        &self,
        source: MessageSenderSource,
        kind: SenderModerationKind,
    ) -> Result<SenderModerationContext> {
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            self.message_sender_profile(source.target, source.message, source.sender)
                .await?;
            match kind {
                SenderModerationKind::Mute => self
                    .member_restriction(source.target.chat, source.sender)
                    .await
                    .map(SenderModerationContext::Mute),
                SenderModerationKind::Ban => {
                    let chat = self.peer(source.target.chat).await?;
                    let member = self.peer(source.sender).await?;
                    ensure!(
                        Some(member.id) != self.self_id().await?,
                        "Свой аккаунт заблокировать нельзя"
                    );
                    let full = self.full_chat(chat).await?;
                    let profile = self.chat_profile_view(chat, full.chats)?;
                    ensure!(
                        profile.moderation == Some(MemberModeration::Ban),
                        "Нет права блокировать участников"
                    );
                    let enums::channels::ChannelParticipant::Participant(participant) = self
                        .client
                        .invoke(&grammers_client::tl::functions::channels::GetParticipant {
                            channel: chat.into(),
                            participant: member.into(),
                        })
                        .await?;
                    let (id, role) = super::channel_member(&participant.participant)
                        .context("Участник недоступен")?;
                    ensure!(id == member.id, "Telegram вернул другого участника");
                    super::channel_moderation_needed(role, MemberChange::Ban)?;
                    Ok(SenderModerationContext::Ban)
                }
            }
        })
        .await
        .context("Проверка прав заняла слишком много времени")?
    }

    pub async fn apply_sender_moderation(
        &self,
        source: MessageSenderSource,
        context: SenderModerationContext,
        seconds: i32,
    ) -> Result<()> {
        // Resolve the source again after confirmation; existing operations then
        // recheck the current account rights and participant role before writing.
        self.message_sender_profile(source.target, source.message, source.sender)
            .await?;
        match context {
            SenderModerationContext::Mute(original) => {
                let edit = original.mute_for(seconds, crate::model::restriction_now())?;
                self.edit_member_restriction(source.target.chat, source.sender, original, edit)
                    .await
            }
            SenderModerationContext::Ban => {
                self.change_chat_member(source.target.chat, source.sender, MemberChange::Ban)
                    .await
            }
        }
    }
}
