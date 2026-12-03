use super::{Conversation, GroupPermission, MemberRestrictionEdit, MemberRestrictionSettings};
use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MessageSenderSource {
    pub target: Conversation,
    pub message: i32,
    pub sender: i64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SenderModerationKind {
    Mute,
    Ban,
}

#[derive(Clone, Copy)]
pub enum SenderModerationContext {
    Mute(MemberRestrictionSettings),
    Ban,
}

pub const MUTE_PERIODS: [(&str, i32); 6] = [
    ("15 минут", 15 * 60),
    ("1 час", 60 * 60),
    ("8 часов", 8 * 60 * 60),
    ("1 сутки", 86_400),
    ("1 неделя", 7 * 86_400),
    ("Бессрочно", 0),
];

impl MemberRestrictionSettings {
    pub fn mute_for(self, seconds: i32, now: i32) -> Result<MemberRestrictionEdit> {
        ensure!(
            seconds == 0 || (30..=366 * 86_400).contains(&seconds),
            "Недопустимый срок мута"
        );
        let until = if seconds == 0 {
            0
        } else {
            now.checked_add(seconds).context("Срок слишком большой")?
        };
        ensure!(
            !self.personal.active()
                || until == 0
                || (self.personal.until != 0 && until >= self.personal.until),
            "Участник уже имеет более длительные ограничения. Выберите не меньший срок: Telegram использует один срок для всех ограничений"
        );
        use GroupPermission::*;
        let mut allowed = self.view().allowed;
        for permission in [
            Text,
            Photos,
            Videos,
            VideoNotes,
            Music,
            Voice,
            Documents,
            StickersAndBots,
            LinkPreviews,
            Polls,
        ] {
            allowed = allowed.with(permission, false);
        }
        let edit = MemberRestrictionEdit::Save {
            allowed,
            until: Some(until),
        };
        self.prepare(self, edit, now)?;
        Ok(edit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{GroupPermissions, MemberRestriction};
    #[test]
    fn timed_mute_blocks_all_message_types_without_granting_other_permissions() {
        let now = 1_800_000_000;
        let settings = MemberRestrictionSettings {
            group: crate::demo::group_permissions(
                GroupPermissions::all().with(GroupPermission::Photos, false),
                false,
            ),
            personal: MemberRestriction {
                allowed: GroupPermissions::all().with(GroupPermission::Invite, false),
                until: now + 600,
                other_flags: true,
            },
        };
        let edit = settings.mute_for(3600, now).unwrap();
        let muted = settings.prepare(settings, edit, now).unwrap().unwrap();
        assert_eq!(muted.until, now + 3600);
        assert!(muted.other_flags);
        for permission in [
            GroupPermission::Text,
            GroupPermission::Videos,
            GroupPermission::Documents,
            GroupPermission::Invite,
            GroupPermission::Polls,
        ] {
            assert!(!muted.allowed.has(permission));
        }
        assert!(muted.allowed.has(GroupPermission::Reactions));
        assert!(settings.mute_for(60, now).is_err());
        let forever = MemberRestrictionSettings {
            personal: MemberRestriction {
                until: 0,
                ..settings.personal
            },
            ..settings
        };
        assert!(forever.mute_for(3600, now).is_err());
        assert!(forever.mute_for(0, now).is_ok());
        assert!(settings.mute_for(29, now).is_err());
        assert!(settings.mute_for(3600, i32::MAX - 60).is_err());
    }
}
