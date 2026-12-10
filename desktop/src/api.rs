mod text;
pub use text::{FormattedText, TextLink, TextSpan};

use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Debug, Serialize, Deserialize, TS, PartialEq, Eq)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct Conversation {
    pub chat: String,
    pub topic: Option<i32>,
}
impl TryFrom<Conversation> for tgrust::model::Conversation {
    type Error = anyhow::Error;
    fn try_from(value: Conversation) -> Result<Self, Self::Error> {
        use anyhow::{Context, ensure};
        let chat = value.chat.parse::<i64>().context("Некорректный чат")?;
        ensure!(
            chat != 0
                && chat.to_string() == value.chat
                && value.topic.is_none_or(|topic| topic > 0),
            "Некорректная беседа"
        );
        Ok(Self {
            chat,
            topic: value.topic,
        })
    }
}
impl From<tgrust::model::Conversation> for Conversation {
    fn from(target: tgrust::model::Conversation) -> Self {
        Self {
            chat: target.chat.to_string(),
            topic: target.topic,
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, TS, PartialEq, Eq)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct TopicCursor {
    pub date: i32,
    pub message: i32,
    pub topic: i32,
}
impl From<TopicCursor> for tgrust::model::ForumCursor {
    fn from(c: TopicCursor) -> Self {
        Self {
            date: c.date,
            message: c.message,
            topic: c.topic,
        }
    }
}
impl From<tgrust::model::ForumCursor> for TopicCursor {
    fn from(c: tgrust::model::ForumCursor) -> Self {
        Self {
            date: c.date,
            message: c.message,
            topic: c.topic,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct Topic {
    pub id: i32,
    pub title: String,
    pub unread: i32,
    pub closed: bool,
    pub hidden: bool,
    pub pinned: bool,
    pub mine: bool,
}
impl From<tgrust::model::ForumTopic> for Topic {
    fn from(t: tgrust::model::ForumTopic) -> Self {
        Self {
            id: t.id,
            title: t.title,
            unread: t.unread,
            closed: t.closed,
            hidden: t.hidden,
            pinned: t.pinned,
            mine: t.mine,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct TopicPermissions {
    pub create: bool,
    pub manage: bool,
    pub delete_messages: bool,
}
impl From<tgrust::model::ForumPermissions> for TopicPermissions {
    fn from(p: tgrust::model::ForumPermissions) -> Self {
        Self {
            create: p.create,
            manage: p.manage,
            delete_messages: p.delete_messages,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub enum TopicChange {
    Rename { title: String },
    Closed { closed: bool },
    Hidden { hidden: bool },
    Pinned { pinned: bool },
    Delete,
}
impl From<TopicChange> for tgrust::model::ForumTopicChange {
    fn from(change: TopicChange) -> Self {
        use tgrust::model::ForumTopicChange as C;
        match change {
            TopicChange::Rename { title } => C::Rename(title),
            TopicChange::Closed { closed } => C::Closed(closed),
            TopicChange::Hidden { hidden } => C::Hidden(hidden),
            TopicChange::Pinned { pinned } => C::Pinned(pinned),
            TopicChange::Delete => C::Delete,
        }
    }
}
impl From<Topic> for tgrust::model::ForumTopic {
    fn from(t: Topic) -> Self {
        Self {
            id: t.id,
            title: t.title,
            unread: t.unread,
            read_inbox_max_id: 0,
            closed: t.closed,
            hidden: t.hidden,
            pinned: t.pinned,
            mine: t.mine,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub enum TopicWrite {
    Create {
        title: String,
        nonce: String,
    },
    Change {
        original: Topic,
        change: TopicChange,
    },
}
impl TryFrom<TopicWrite> for tgrust::model::ForumWrite {
    type Error = anyhow::Error;
    fn try_from(write: TopicWrite) -> Result<Self, Self::Error> {
        use anyhow::{Context, ensure};
        Ok(match write {
            TopicWrite::Create { title, nonce } => {
                let random_id = nonce
                    .parse::<i64>()
                    .ok()
                    .filter(|id| *id != 0 && id.to_string() == nonce)
                    .context("Некорректный идентификатор темы")?;
                Self::Create {
                    title: tgrust::model::forum_topic_title(&title)?,
                    random_id,
                }
            }
            TopicWrite::Change { original, change } => {
                ensure!(original.id > 0, "Некорректная тема");
                Self::Change {
                    original: original.into(),
                    change: change.into(),
                }
            }
        })
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub enum TopicResult {
    Created { topic: Topic },
    Updated { topic: Topic },
    Deleted { topic: i32 },
    Unconfirmed,
}
impl From<tgrust::model::ForumWriteResult> for TopicResult {
    fn from(result: tgrust::model::ForumWriteResult) -> Self {
        use tgrust::model::ForumWriteResult as R;
        match result {
            R::Created(topic) => Self::Created {
                topic: topic.into(),
            },
            R::Updated(topic) => Self::Updated {
                topic: topic.into(),
            },
            R::Deleted(topic) => Self::Deleted { topic },
            R::CreationUnconfirmed => Self::Unconfirmed,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub enum WindowQuery {
    Open,
    Latest,
    Around { message: i32 },
    Before { before: i32 },
    After { after: i32 },
    Refresh { after: i32, through: i32 },
}
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct ReadState {
    pub revision: String,
    pub cursor: i32,
    pub unread: i32,
    pub marked: bool,
}

// Identifiers that can exceed JavaScript's safe integer range cross IPC as strings.
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct Account {
    pub key: String,
    pub label: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct ProfileDetails {
    pub first_name: String,
    pub last_name: String,
    pub about: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct DeviceSession {
    pub id: String,
    pub current: bool,
    pub device: String,
    pub platform: String,
    pub system_version: String,
    pub application: String,
    pub app_version: String,
    pub created: String,
    pub active: String,
    pub ip: String,
    pub country: String,
    pub region: String,
    pub official: bool,
    pub password_pending: bool,
    pub unconfirmed: bool,
    pub can_terminate: bool,
}
impl From<&tgrust::model::DeviceSession> for DeviceSession {
    fn from(value: &tgrust::model::DeviceSession) -> Self {
        Self {
            id: value.id.to_string(),
            current: value.current,
            device: value.device.clone(),
            platform: value.platform.clone(),
            system_version: value.system_version.clone(),
            application: value.application.clone(),
            app_version: value.app_version.clone(),
            created: value.created.to_string(),
            active: value.active.to_string(),
            ip: value.ip.clone(),
            country: value.country.clone(),
            region: value.region.clone(),
            official: value.official,
            password_pending: value.password_pending,
            unconfirmed: value.unconfirmed,
            can_terminate: value.can_terminate(),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct DeviceSessions {
    pub sessions: Vec<DeviceSession>,
    pub inactive_ttl_days: i32,
}
impl From<&tgrust::model::DeviceSessions> for DeviceSessions {
    fn from(value: &tgrust::model::DeviceSessions) -> Self {
        Self {
            sessions: value.sessions.iter().map(Into::into).collect(),
            inactive_ttl_days: value.inactive_ttl_days,
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub enum DeviceDemoChange {
    Reset,
    ReadFailure,
    AddSession,
    RemoveTarget,
    NonstandardTtl,
    ChangeFailure,
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub enum DeviceChange {
    Terminate { session: String },
    TerminateOthers,
    SetTtl { days: i32 },
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, TS, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub enum PrivacyKey {
    PhoneNumber,
    AddedByPhone,
    LastSeen,
    ProfilePhoto,
}
impl PrivacyKey {
    pub const ALL: [Self; 4] = [
        Self::PhoneNumber,
        Self::AddedByPhone,
        Self::LastSeen,
        Self::ProfilePhoto,
    ];
    pub fn index(self) -> usize {
        match self {
            Self::PhoneNumber => 0,
            Self::AddedByPhone => 1,
            Self::LastSeen => 2,
            Self::ProfilePhoto => 3,
        }
    }
}
impl From<PrivacyKey> for tgrust::model::PrivacyKey {
    fn from(value: PrivacyKey) -> Self {
        match value {
            PrivacyKey::PhoneNumber => Self::PhoneNumber,
            PrivacyKey::AddedByPhone => Self::AddedByPhone,
            PrivacyKey::LastSeen => Self::LastSeen,
            PrivacyKey::ProfilePhoto => Self::ProfilePhoto,
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, TS, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub enum PrivacyAudience {
    Everyone,
    Contacts,
    Nobody,
}
impl From<PrivacyAudience> for tgrust::model::PrivacyAudience {
    fn from(value: PrivacyAudience) -> Self {
        match value {
            PrivacyAudience::Everyone => Self::Everyone,
            PrivacyAudience::Contacts => Self::Contacts,
            PrivacyAudience::Nobody => Self::Nobody,
        }
    }
}
impl From<tgrust::model::PrivacyAudience> for PrivacyAudience {
    fn from(value: tgrust::model::PrivacyAudience) -> Self {
        match value {
            tgrust::model::PrivacyAudience::Everyone => Self::Everyone,
            tgrust::model::PrivacyAudience::Contacts => Self::Contacts,
            tgrust::model::PrivacyAudience::Nobody => Self::Nobody,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct PrivacySetting {
    pub audience: Option<PrivacyAudience>,
    pub exception_rules: u32,
    pub editable: bool,
}
impl From<&tgrust::model::PrivacySetting> for PrivacySetting {
    fn from(value: &tgrust::model::PrivacySetting) -> Self {
        Self {
            audience: value.audience.map(Into::into),
            exception_rules: value.exception_rules.try_into().unwrap_or(u32::MAX),
            editable: value.editable,
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub enum PrivacyStatus {
    Saved,
    Conflict,
    DifferentAudience,
    ExceptionsChanged,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub enum PrivacyDemoChange {
    Conflict,
    ExceptionsChanged,
    DifferentAudience,
    ReadFailure,
}
impl From<tgrust::model::ProfileDetails> for ProfileDetails {
    fn from(value: tgrust::model::ProfileDetails) -> Self {
        Self {
            first_name: value.first_name,
            last_name: value.last_name,
            about: value.about,
        }
    }
}
impl From<ProfileDetails> for tgrust::model::ProfileDetails {
    fn from(value: ProfileDetails) -> Self {
        Self {
            first_name: value.first_name,
            last_name: value.last_name,
            about: value.about,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct OwnProfile {
    pub id: String,
    pub details: ProfileDetails,
    pub username: String,
    pub avatar: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub enum OwnProfileChange {
    Details { details: ProfileDetails },
    Username { username: String },
}
impl From<OwnProfileChange> for tgrust::model::ProfileEdit {
    fn from(value: OwnProfileChange) -> Self {
        match value {
            OwnProfileChange::Details { details } => Self::Details(details.into()),
            OwnProfileChange::Username { username } => Self::Username(username),
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, TS, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub enum OwnProfileStatus {
    Saved,
    Conflict,
    Confirmed,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub enum OwnDemoChange {
    Details,
    Username,
    Photo,
    Confirmed,
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct Chat {
    pub id: String,
    pub title: String,
    pub preview: String,
    pub avatar: Option<String>,
    pub thumbnail: Option<String>,
    pub unread: i32,
    pub unread_mark: bool,
    pub last_message_id: i32,
    pub archived: bool,
    pub can_write: bool,
    pub forum: bool,
    pub pinned: bool,
    pub muted: bool,
    pub saved_messages: bool,
    pub last_activity: f64,
    pub chat_kind: ChatKind,
    pub read_revision: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, TS, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub enum ChatKind {
    Contact,
    User,
    Group,
    Broadcast,
    Bot,
}
impl From<tgrust::model::ChatKind> for ChatKind {
    fn from(kind: tgrust::model::ChatKind) -> Self {
        use tgrust::model::ChatKind as K;
        match kind {
            K::Contact => Self::Contact,
            K::User => Self::User,
            K::Group => Self::Group,
            K::Broadcast => Self::Broadcast,
            K::Bot => Self::Bot,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct ChatFolder {
    pub id: i32,
    pub title: String,
    pub pinned: Vec<String>,
    pub included: Vec<String>,
    pub excluded: Vec<String>,
    pub kinds: Vec<ChatKind>,
    pub exclude_muted: bool,
    pub exclude_read: bool,
    pub exclude_archived: bool,
}
impl From<tgrust::model::ChatFolder> for ChatFolder {
    fn from(folder: tgrust::model::ChatFolder) -> Self {
        Self {
            id: folder.id,
            title: folder.title,
            pinned: folder.pinned.into_iter().map(|id| id.to_string()).collect(),
            included: folder
                .included
                .into_iter()
                .map(|id| id.to_string())
                .collect(),
            excluded: folder
                .excluded
                .into_iter()
                .map(|id| id.to_string())
                .collect(),
            kinds: folder.kinds.into_iter().map(Into::into).collect(),
            exclude_muted: folder.exclude_muted,
            exclude_read: folder.exclude_read,
            exclude_archived: folder.exclude_archived,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, TS, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub enum DialogChange {
    Pinned { pinned: bool, folder: Option<i32> },
    Muted { muted: bool },
    Archived { archived: bool },
}
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct DialogSnapshot {
    pub revision: String,
    pub chats: Vec<Chat>,
    pub folders: Option<Vec<ChatFolder>>,
    pub folder_error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct Contact {
    pub chat: Chat,
    pub name: String,
    pub usernames: Vec<String>,
    pub phone: Option<String>,
    pub available: bool,
    pub is_self: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct ContactPage {
    pub snapshot: String,
    pub query: String,
    pub offset: u32,
    pub total: u32,
    pub next: Option<u32>,
    pub contacts: Vec<Contact>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub enum ProfileSource {
    Peer {
        peer: String,
    },
    Own,
    Sender {
        target: Conversation,
        message: i32,
        peer: String,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct PeerProfile {
    pub id: String,
    pub title: String,
    pub chat_kind: ChatKind,
    pub is_self: bool,
    pub blocked: Option<bool>,
    pub avatar: Option<String>,
    pub about: String,
    pub usernames: Vec<String>,
    pub phone: Option<String>,
    pub members: Option<u32>,
    pub online_members: Option<u32>,
    pub verified: bool,
    pub scam: bool,
    pub fake: bool,
}
impl From<tgrust::model::PeerProfile> for PeerProfile {
    fn from(profile: tgrust::model::PeerProfile) -> Self {
        Self {
            id: profile.id.to_string(),
            title: profile.title,
            chat_kind: profile.kind.into(),
            is_self: profile.is_self,
            blocked: profile.blocked,
            avatar: None,
            about: profile.about,
            usernames: profile.usernames,
            phone: profile.phone,
            members: profile.members,
            online_members: profile.online_members,
            verified: profile.verified,
            scam: profile.scam,
            fake: profile.fake,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub enum ProfileField {
    Phone,
    Username { index: u32 },
}
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct BlockedPeer {
    pub id: String,
    pub name: String,
    pub username: Option<String>,
    pub avatar: Option<String>,
    pub available: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct BlockedPage {
    pub peers: Vec<BlockedPeer>,
    pub next_offset: Option<i32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct SearchHit {
    pub chat: Chat,
    pub target: Conversation,
    pub message: i32,
    pub sender: String,
    pub summary: String,
    pub timestamp: f64,
    pub ephemeral: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct SearchBatch {
    pub page: u32,
    pub hits: Vec<SearchHit>,
    pub has_more: bool,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, TS, PartialEq, Eq)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
#[serde(rename_all = "snake_case")]
pub enum UploadKind {
    File,
    Photo,
}

impl From<UploadKind> for tgrust::model::UploadKind {
    fn from(kind: UploadKind) -> Self {
        match kind {
            UploadKind::File => Self::File,
            UploadKind::Photo => Self::Photo,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct PreparedUpload {
    pub token: String,
    pub identity: String,
    pub name: String,
    pub size: f64,
    pub upload_kind: UploadKind,
}

#[derive(Clone, Debug, Serialize, Deserialize, TS, PartialEq, Eq)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct Reaction {
    pub emoji: String,
    pub count: i32,
    pub chosen: bool,
}
impl From<tgrust::model::Reaction> for Reaction {
    fn from(value: tgrust::model::Reaction) -> Self {
        Self {
            emoji: value.emoji,
            count: value.count,
            chosen: value.chosen,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, TS, PartialEq, Eq)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
#[serde(rename_all = "snake_case")]
pub enum PlaybackKind {
    Audio,
    Voice,
    Video,
}
impl From<tgrust::model::PlayableMedia> for PlaybackKind {
    fn from(media: tgrust::model::PlayableMedia) -> Self {
        match media {
            tgrust::model::PlayableMedia::Audio => Self::Audio,
            tgrust::model::PlayableMedia::Voice => Self::Voice,
            tgrust::model::PlayableMedia::Video { .. } => Self::Video,
        }
    }
}
#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct Playback {
    pub streaming: bool,
    pub token: String,
    pub url: String,
    pub kind: PlaybackKind,
    pub mime: String,
    pub size: f64,
}
impl std::fmt::Debug for Playback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Playback([redacted])")
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct PlaybackProgress {
    pub received: f64,
    pub total: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct AudioInfo {
    pub title: Option<String>,
    pub performer: Option<String>,
    pub duration: Option<u32>,
    /// Already unpacked amplitudes, not Telegram's packed five-bit byte string.
    pub waveform: Vec<u8>,
}
impl From<tgrust::model::AudioInfo> for AudioInfo {
    fn from(audio: tgrust::model::AudioInfo) -> Self {
        Self {
            title: audio.title.map(|s| s.chars().take(1024).collect()),
            performer: audio.performer.map(|s| s.chars().take(1024).collect()),
            duration: audio.duration,
            waveform: audio
                .waveform
                .into_iter()
                .take(48)
                .map(|v| v.min(31))
                .collect(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct ReplyPreview {
    pub sender: Option<String>,
    pub text: String,
    pub self_authored: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct Message {
    pub id: i32,
    pub sender: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub self_authored: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sender_peer: Option<String>,
    pub text: String,
    pub summary: String,
    pub spans: Vec<TextSpan>,
    pub links: Vec<TextLink>,
    pub timestamp: f64,
    pub outgoing: bool,
    pub attachment: Option<String>,
    pub photo: bool,
    pub dimensions: Option<(u32, u32)>,
    pub avatar: Option<String>,
    pub thumbnail: Option<String>,
    pub playback: Option<PlaybackKind>,
    pub audio: Option<AudioInfo>,
    pub spoiler: bool,
    pub spoiler_token: Option<String>,
    pub revealed_thumbnail: Option<String>,
    pub ephemeral: bool,
    pub reply_to: Option<i32>,
    pub reply_preview: Option<ReplyPreview>,
    pub edited: bool,
    pub pinned: bool,
    pub forwarded: bool,
    pub reactions: Vec<Reaction>,
    pub can_edit: bool,
    pub can_delete: bool,
    pub can_reply: bool,
    pub can_forward: bool,
    pub topic: Option<i32>,
    pub album: Option<String>,
}

impl From<tgrust::model::Message> for Message {
    fn from(message: tgrust::model::Message) -> Self {
        let summary = tgrust::model::redact_spoilers(&message.text, &message.styles).into_owned();
        let spans = text::spans(&message.text, &message.styles);
        let links = text::links(&message.text, &message.links, &message.styles);
        let dimensions = if message.ephemeral {
            None
        } else {
            message
                .media_dimensions
                .or(match message.playback {
                    Some(tgrust::model::PlayableMedia::Video { width, height, .. }) => {
                        Some((width, height))
                    }
                    _ => None,
                })
                .filter(|(w, h)| *w > 0 && *h > 0)
                .map(|(w, h)| (w as u32, h as u32))
        };
        Self {
            id: message.id,
            sender_peer: message
                .sender_peer
                .filter(|id| *id > 0)
                .map(|id| id.to_string()),
            sender: message.sender,
            self_authored: Some(message.self_authored),
            text: message.text,
            summary,
            spans,
            links,
            timestamp: message.timestamp as f64,
            outgoing: message.outgoing,
            attachment: message.attachment,
            avatar: None,
            thumbnail: None,
            dimensions,
            photo: !message.ephemeral && message.photo_preview,
            playback: if message.ephemeral {
                None
            } else {
                message.playback.map(Into::into)
            },
            audio: if message.ephemeral {
                None
            } else {
                message.audio.map(Into::into)
            },
            spoiler: message.media_spoiler.is_some(),
            spoiler_token: None,
            revealed_thumbnail: None,
            ephemeral: message.ephemeral,
            reply_to: message.reply_to,
            reply_preview: if message.ephemeral {
                None
            } else {
                message.reply_preview.map(|quote| ReplyPreview {
                    sender: quote.sender.map(|name| name.chars().take(256).collect()),
                    text: quote.text.chars().take(1024).collect(),
                    self_authored: quote.self_authored,
                })
            },
            edited: message.edited,
            pinned: message.pinned,
            forwarded: message.forwarded,
            reactions: message.reactions.into_iter().map(Into::into).collect(),
            can_edit: message.can_edit,
            can_delete: message.can_delete,
            can_reply: message.can_reply,
            can_forward: message.can_forward,
            topic: message.topic,
            album: message.album.map(|id| id.to_string()),
        }
    }
}

impl From<tgrust::model::Chat> for Chat {
    fn from(chat: tgrust::model::Chat) -> Self {
        Self {
            id: chat.id.to_string(),
            title: chat.title,
            preview: chat.preview,
            avatar: None,
            thumbnail: None,
            unread: chat.unread,
            unread_mark: chat.unread_mark,
            last_message_id: chat.last_message_id,
            archived: chat.archived,
            can_write: chat.can_write,
            forum: chat.forum,
            pinned: chat.pinned,
            muted: chat.muted,
            saved_messages: chat.saved_messages,
            last_activity: chat.last_activity as f64,
            chat_kind: chat.kind.into(),
            read_revision: "0".into(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
#[serde(rename_all = "snake_case")]
pub enum LoginStep {
    Phone,
    Code,
    Password,
    Authorized,
}

impl From<tgrust::telegram::LoginStep> for LoginStep {
    fn from(step: tgrust::telegram::LoginStep) -> Self {
        match step {
            tgrust::telegram::LoginStep::Phone => Self::Phone,
            tgrust::telegram::LoginStep::Code => Self::Code,
            tgrust::telegram::LoginStep::Password => Self::Password,
            tgrust::telegram::LoginStep::Authorized => Self::Authorized,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct LoginQr {
    pub size: u32,
    pub rows: Vec<String>,
}
// An authorization QR must never appear in a derived response Debug log.
impl std::fmt::Debug for LoginQr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LoginQr([redacted])")
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct Submission {
    pub text: String,
    pub spans: Vec<TextSpan>,
    pub nonces: Vec<String>,
    pub uploads: Vec<String>,
    pub reply_to: Option<i32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Request {
    Startup,
    DemoDevices {
        account: String,
        change: DeviceDemoChange,
    },
    GetDevices {
        account: String,
        scope: String,
        request: String,
        refresh: bool,
    },
    CancelDevices {
        account: String,
        scope: String,
        request: String,
    },
    ChangeDevices {
        account: String,
        scope: String,
        request: String,
        change: DeviceChange,
    },
    DemoPrivacy {
        account: String,
        key: PrivacyKey,
        change: PrivacyDemoChange,
    },
    GetPrivacy {
        account: String,
        scope: String,
        request: String,
        key: PrivacyKey,
        refresh: bool,
    },
    SetPrivacy {
        account: String,
        scope: String,
        request: String,
        key: PrivacyKey,
        audience: PrivacyAudience,
    },
    CancelPrivacy {
        account: String,
        scope: String,
        request: String,
    },
    GetOwnProfile {
        account: String,
        scope: String,
        request: String,
        #[serde(default)]
        refresh: bool,
    },
    DemoChooseOwnPhoto {
        account: String,
        scope: String,
        request: String,
    },
    DemoOwnProfile {
        account: String,
        change: OwnDemoChange,
    },
    CancelOwnProfile {
        account: String,
        scope: String,
        request: String,
    },
    EditOwnProfile {
        account: String,
        scope: String,
        request: String,
        change: OwnProfileChange,
        keep_details: bool,
        keep_username: bool,
    },
    ChooseOwnPhoto {
        account: String,
        scope: String,
        request: String,
    },
    CancelOwnPhoto {
        account: String,
        scope: String,
        request: String,
        reference: String,
    },
    SaveOwnPhoto {
        account: String,
        scope: String,
        request: String,
        reference: String,
        keep_details: bool,
        keep_username: bool,
    },
    GetBlocked {
        account: String,
        scope: String,
        request: String,
        offset: i32,
    },
    CancelBlocked {
        account: String,
        scope: String,
        request: String,
    },
    SetBlocked {
        account: String,
        peer: String,
        blocked: bool,
    },
    UnblockPeer {
        account: String,
        peer: String,
    },
    CopyProfile {
        account: String,
        scope: String,
        request: String,
        field: ProfileField,
    },
    GetProfile {
        account: String,
        scope: String,
        request: String,
        source: ProfileSource,
    },
    CancelProfile {
        account: String,
        scope: String,
        request: String,
    },
    Contacts {
        account: String,
        scope: String,
        request: String,
        refresh: bool,
        query: String,
        snapshot: Option<String>,
        offset: u32,
    },
    ResolveContact {
        account: String,
        scope: String,
        request: String,
        snapshot: String,
        peer: String,
    },
    SearchMessages {
        account: String,
        scope: String,
        request: String,
        query: String,
        dialog: Option<String>,
    },
    SearchPage {
        account: String,
        scope: String,
        request: String,
        page: u32,
    },
    ResolveSearch {
        account: String,
        scope: String,
        request: String,
        dialog: String,
        message: i32,
    },
    CancelSearch {
        account: String,
        scope: String,
        request: String,
    },
    CancelContacts {
        account: String,
        scope: String,
        request: String,
    },
    DemoProfiles {
        account: String,
        replaced: bool,
    },
    DemoContacts {
        account: String,
    },
    DemoSearch {
        account: String,
        replaced: bool,
    },
    Dialogs {
        account: String,
        #[serde(default)]
        extra: Option<String>,
    },
    WriteDialog {
        account: String,
        dialog: String,
        change: DialogChange,
    },
    DemoDialogs {
        account: String,
        replaced: bool,
    },
    ResolveReply {
        account: String,
        chat: Conversation,
        message: i32,
        reply: i32,
    },
    DemoReplies {
        account: String,
    },
    RevealMedia {
        account: String,
        chat: Conversation,
        message: i32,
        reference: String,
    },
    CopyPhoto {
        account: String,
        chat: Conversation,
        message: i32,
        token: String,
    },
    OpenLink {
        uri: String,
    },
    DemoDisconnect {
        account: String,
    },
    DemoExpire {
        account: String,
    },
    DemoAlbums {
        account: String,
        latest: bool,
    },
    DemoMedia {
        account: String,
    },
    DemoSpoilers {
        account: String,
        replaced: bool,
    },
    DemoUnread {
        account: String,
    },
    Connect {
        account: String,
    },
    AddAccount,
    SaveCredentials {
        api_id: i32,
        api_hash: String,
    },
    Login {
        account: String,
        value: String,
    },
    PreparePlayback {
        account: String,
        chat: Conversation,
        message: i32,
        request: String,
        whole: bool,
    },
    CancelPlayback {
        account: String,
        chat: Conversation,
        request: String,
    },
    ReleasePlayback {
        account: String,
        chat: Conversation,
        token: String,
    },
    PlaybackStatus {
        account: String,
        chat: Conversation,
        request: String,
    },
    QrLogin {
        account: String,
        attempt: String,
    },
    QrStatus {
        account: String,
        attempt: String,
    },
    CancelQr {
        account: String,
        attempt: String,
    },
    DemoScanQr {
        account: String,
        attempt: String,
    },
    RestartLogin {
        account: String,
    },
    Chats {
        account: String,
    },
    Topics {
        account: String,
        forum: String,
        cursor: Option<TopicCursor>,
    },
    WriteTopic {
        account: String,
        forum: String,
        write: TopicWrite,
    },
    History {
        account: String,
        chat: Conversation,
        before: Option<i32>,
    },
    HistoryWindow {
        account: String,
        chat: Conversation,
        query: WindowQuery,
    },
    ReadVisible {
        account: String,
        chat: Conversation,
        through: i32,
        revision: String,
        clear_mark: bool,
    },
    MarkUnread {
        account: String,
        dialog: String,
        unread: bool,
        through: i32,
    },
    Send {
        account: String,
        chat: Conversation,
        submission: Submission,
    },
    ChooseUploads {
        account: String,
        chat: Conversation,
        request: String,
        upload_kind: UploadKind,
    },
    CancelUploadPreparation {
        account: String,
        chat: Conversation,
        request: String,
    },
    ReleaseUploads {
        account: String,
        chat: Conversation,
        tokens: Vec<String>,
    },
    ForwardMessage {
        account: String,
        source: Conversation,
        message: i32,
        destination: Conversation,
        nonce: String,
    },
    SetMessagePinned {
        account: String,
        chat: Conversation,
        message: i32,
        pinned: bool,
    },
    ToggleReaction {
        account: String,
        chat: Conversation,
        message: i32,
        emoji: String,
    },
    DeleteMessage {
        account: String,
        chat: Conversation,
        message: i32,
    },
    EditMessage {
        account: String,
        chat: Conversation,
        message: i32,
        body: FormattedText,
    },
    Save {
        account: String,
        chat: Conversation,
        message: i32,
    },
    LoadImage {
        account: String,
        reference: String,
    },
    Preview {
        account: String,
        chat: Conversation,
        message: i32,
    },
}

impl Request {
    pub fn is_demo_only(&self) -> bool {
        matches!(
            self,
            Self::DemoDevices { .. }
                | Self::DemoPrivacy { .. }
                | Self::DemoDisconnect { .. }
                | Self::DemoChooseOwnPhoto { .. }
                | Self::DemoOwnProfile { .. }
                | Self::DemoProfiles { .. }
                | Self::DemoContacts { .. }
                | Self::DemoSearch { .. }
                | Self::DemoDialogs { .. }
                | Self::DemoReplies { .. }
                | Self::DemoExpire { .. }
                | Self::DemoAlbums { .. }
                | Self::DemoMedia { .. }
                | Self::DemoSpoilers { .. }
                | Self::DemoUnread { .. }
                | Self::DemoScanQr { .. }
        )
    }
    pub fn local_cleanup(&self) -> bool {
        matches!(
            self,
            Self::CancelUploadPreparation { .. }
                | Self::ReleaseUploads { .. }
                | Self::CancelQr { .. }
                | Self::CancelSearch { .. }
                | Self::CancelContacts { .. }
                | Self::CancelProfile { .. }
                | Self::CancelOwnProfile { .. }
                | Self::CancelOwnPhoto { .. }
                | Self::CancelDevices { .. }
                | Self::CancelPrivacy { .. }
                | Self::CancelBlocked { .. }
                | Self::CancelPlayback { .. }
                | Self::ReleasePlayback { .. }
        )
    }

    pub fn connection_account(&self) -> Option<&str> {
        match self {
            Self::Startup
            | Self::Connect { .. }
            | Self::DemoDisconnect { .. }
            | Self::DemoExpire { .. }
            | Self::OpenLink { .. }
            | Self::AddAccount
            | Self::SaveCredentials { .. }
            | Self::CancelUploadPreparation { .. }
            | Self::ReleaseUploads { .. }
            | Self::CancelPlayback { .. }
            | Self::ReleasePlayback { .. }
            | Self::PlaybackStatus { .. } => None,
            Self::GetOwnProfile { account, .. }
            | Self::DemoPrivacy { account, .. }
            | Self::DemoDevices { account, .. }
            | Self::GetDevices { account, .. }
            | Self::CancelDevices { account, .. }
            | Self::ChangeDevices { account, .. }
            | Self::GetPrivacy { account, .. }
            | Self::SetPrivacy { account, .. }
            | Self::CancelPrivacy { account, .. }
            | Self::DemoChooseOwnPhoto { account, .. }
            | Self::DemoOwnProfile { account, .. }
            | Self::ChooseOwnPhoto { account, .. }
            | Self::CancelOwnPhoto { account, .. }
            | Self::SaveOwnPhoto { account, .. }
            | Self::CancelOwnProfile { account, .. }
            | Self::EditOwnProfile { account, .. }
            | Self::GetBlocked { account, .. }
            | Self::CancelBlocked { account, .. }
            | Self::SetBlocked { account, .. }
            | Self::UnblockPeer { account, .. }
            | Self::CopyProfile { account, .. }
            | Self::GetProfile { account, .. }
            | Self::CancelProfile { account, .. }
            | Self::Contacts { account, .. }
            | Self::ResolveContact { account, .. }
            | Self::CancelContacts { account, .. }
            | Self::Dialogs { account, .. }
            | Self::SearchMessages { account, .. }
            | Self::SearchPage { account, .. }
            | Self::ResolveSearch { account, .. }
            | Self::DemoProfiles { account, .. }
            | Self::DemoContacts { account, .. }
            | Self::DemoSearch { account, .. }
            | Self::CancelSearch { account, .. }
            | Self::WriteDialog { account, .. }
            | Self::DemoDialogs { account, .. }
            | Self::ResolveReply { account, .. }
            | Self::DemoReplies { account, .. }
            | Self::PreparePlayback { account, .. }
            | Self::QrLogin { account, .. }
            | Self::QrStatus { account, .. }
            | Self::CancelQr { account, .. }
            | Self::DemoScanQr { account, .. }
            | Self::Login { account, .. }
            | Self::RestartLogin { account }
            | Self::Chats { account }
            | Self::Topics { account, .. }
            | Self::WriteTopic { account, .. }
            | Self::History { account, .. }
            | Self::DemoAlbums { account, .. }
            | Self::DemoMedia { account, .. }
            | Self::DemoSpoilers { account, .. }
            | Self::DemoUnread { account, .. }
            | Self::HistoryWindow { account, .. }
            | Self::ReadVisible { account, .. }
            | Self::MarkUnread { account, .. }
            | Self::Send { account, .. }
            | Self::ChooseUploads { account, .. }
            | Self::ForwardMessage { account, .. }
            | Self::SetMessagePinned { account, .. }
            | Self::ToggleReaction { account, .. }
            | Self::DeleteMessage { account, .. }
            | Self::EditMessage { account, .. }
            | Self::Save { account, .. }
            | Self::LoadImage { account, .. }
            | Self::CopyPhoto { account, .. }
            | Self::RevealMedia { account, .. }
            | Self::Preview { account, .. } => Some(account),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Response {
    Devices {
        account: String,
        scope: String,
        request: String,
        sessions: DeviceSessions,
    },
    DevicesChanged {
        account: String,
        scope: String,
        request: String,
        sessions: DeviceSessions,
        refresh_error: Option<String>,
    },
    Privacy {
        account: String,
        scope: String,
        request: String,
        key: PrivacyKey,
        setting: PrivacySetting,
    },
    PrivacySaved {
        account: String,
        scope: String,
        request: String,
        key: PrivacyKey,
        setting: PrivacySetting,
        status: PrivacyStatus,
    },
    OwnProfile {
        account: String,
        scope: String,
        request: String,
        profile: OwnProfile,
        identity_saved: bool,
        revision: String,
    },
    OwnProfileSaved {
        account: String,
        scope: String,
        request: String,
        profile: OwnProfile,
        status: OwnProfileStatus,
        identity_saved: bool,
        revision: String,
        unchanged: bool,
    },
    OwnPhoto {
        account: String,
        scope: String,
        request: String,
        reference: Option<String>,
    },
    Blocked {
        account: String,
        scope: String,
        request: String,
        offset: i32,
        page: BlockedPage,
    },
    Profile {
        account: String,
        scope: String,
        request: String,
        source: ProfileSource,
        profile: PeerProfile,
    },
    Contacts {
        account: String,
        scope: String,
        request: String,
        page: ContactPage,
    },
    ContactTarget {
        account: String,
        scope: String,
        request: String,
        snapshot: String,
        contact: Contact,
    },
    SearchTarget {
        account: String,
        scope: String,
        request: String,
        hit: SearchHit,
    },
    MessagesFound {
        account: String,
        scope: String,
        request: String,
        query: String,
        dialog: Option<String>,
        batch: SearchBatch,
    },
    Dialogs {
        account: String,
        snapshot: DialogSnapshot,
    },
    DialogChanged {
        account: String,
        dialog: String,
        change: DialogChange,
        snapshot: DialogSnapshot,
    },
    ReplyTarget {
        account: String,
        source: Conversation,
        message: i32,
        reply: i32,
        destination: Conversation,
    },
    MediaRevealed {
        account: String,
        chat: Conversation,
        message: i32,
        reference: String,
        thumbnail: Option<String>,
    },
    Playback {
        account: String,
        chat: Conversation,
        message: i32,
        request: String,
        playback: Playback,
    },
    PlaybackProgress {
        account: String,
        chat: Conversation,
        request: String,
        progress: Option<PlaybackProgress>,
    },
    Qr {
        account: String,
        attempt: String,
        code: Option<LoginQr>,
    },
    Startup {
        demo: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        search_scope: Option<String>,
        accounts: Vec<Account>,
        auto_connect: Option<String>,
        has_credentials: bool,
        common_reactions: Vec<String>,
    },
    Connection {
        account: String,
        connection: String,
        step: LoginStep,
    },
    Chats {
        account: String,
        chats: Vec<Chat>,
    },
    Topics {
        account: String,
        forum: String,
        cursor: Option<TopicCursor>,
        topics: Vec<Topic>,
        next: Option<TopicCursor>,
        permissions: Option<TopicPermissions>,
    },
    TopicWritten {
        account: String,
        forum: String,
        write: TopicWrite,
        result: TopicResult,
    },
    History {
        account: String,
        chat: Conversation,
        messages: Vec<Message>,
        has_older: bool,
        revision: String,
        topic_state: Option<Topic>,
    },
    HistoryWindow {
        account: String,
        chat: Conversation,
        messages: Vec<Message>,
        has_older: bool,
        has_newer: bool,
        anchor: Option<i32>,
        read: ReadState,
        topic_state: Option<Topic>,
    },
    ReadUpdated {
        account: String,
        chat: Conversation,
        read: ReadState,
        accepted: bool,
        dialog_unread: i32,
        marked: bool,
    },
    Sent {
        account: String,
        chat: Conversation,
        messages: Vec<Message>,
    },
    Prepared {
        account: String,
        chat: Conversation,
        files: Vec<PreparedUpload>,
        cancelled: bool,
    },
    Forwarded {
        account: String,
        source: Conversation,
        original: i32,
        destination: Conversation,
        nonce: String,
        message: Message,
    },
    MessagePinned {
        account: String,
        chat: Conversation,
        message: i32,
        pinned: bool,
    },
    Reactions {
        account: String,
        chat: Conversation,
        message: i32,
        reactions: Vec<Reaction>,
    },
    Deleted {
        account: String,
        chat: Conversation,
        message: i32,
    },
    Edited {
        account: String,
        chat: Conversation,
        message: Message,
    },
    Saved {
        saved: bool,
    },
    ImageLoaded {
        account: String,
        reference: String,
    },
    Preview {
        token: String,
    },
    LinkOpened {
        uri: String,
        demo: bool,
    },
    Done,
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../frontend/src/lib/generated/")]
pub struct CoreEvent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub blocked_revision: Option<String>,
    pub account: String,
    pub connection: Option<String>,
    pub failed: bool,
    pub revision: String,
    pub reconnecting: bool,
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reply_quotes_are_bounded_literal_text_and_timed_messages_have_no_quote_projection() {
        let mut message = tgrust::demo::history(1).remove(0);
        message.reply_preview = Some(tgrust::model::ReplyPreview {
            sender: Some("Я".repeat(400)),
            text: "🎵".repeat(2000),
            self_authored: true,
        });
        let quote = Message::from(message.clone()).reply_preview.unwrap();
        assert_eq!(quote.sender.unwrap().chars().count(), 256);
        assert_eq!(quote.text.chars().count(), 1024);
        assert!(quote.self_authored);
        message.reply_preview.as_mut().unwrap().text = "<script>Synthetic quote</script>".into();
        assert_eq!(
            Message::from(message.clone()).reply_preview.unwrap().text,
            "<script>Synthetic quote</script>"
        );
        message.ephemeral = true;
        assert!(Message::from(message).reply_preview.is_none());
    }
    #[test]
    fn fixture_commands_are_classified_before_connection_or_account_access() {
        for kind in [
            "demo_choose_own_photo",
            "demo_own_profile",
            "demo_profiles",
            "demo_contacts",
            "demo_search",
            "demo_dialogs",
            "demo_replies",
            "demo_disconnect",
            "demo_expire",
            "demo_albums",
            "demo_media",
            "demo_spoilers",
            "demo_unread",
            "demo_scan_qr",
        ] {
            let request: Request = serde_json::from_value(serde_json::json!({
                "kind": kind, "account": "fictional", "latest": false,
                "replaced": false, "attempt": "fictional",
                "scope":"0","request":"1","change":"details",
            }))
            .unwrap();
            assert!(request.is_demo_only(), "{kind}");
        }
        let privacy: Request = serde_json::from_value(serde_json::json!({
            "kind":"demo_privacy","account":"fictional","key":"phone_number","change":"conflict"
        }))
        .unwrap();
        assert!(privacy.is_demo_only());
        assert_eq!(privacy.connection_account(), Some("fictional"));
        let devices: Request = serde_json::from_value(
            serde_json::json!({"kind":"demo_devices","account":"fictional","change":"reset"}),
        )
        .unwrap();
        assert!(devices.is_demo_only());
        assert_eq!(devices.connection_account(), Some("fictional"));
        assert!(!Request::Startup.is_demo_only());
        assert!(
            !Request::Connect {
                account: "fictional".into()
            }
            .is_demo_only()
        );
        assert!(
            !Request::RevealMedia {
                account: "fictional".into(),
                chat: Conversation {
                    chat: "5".into(),
                    topic: None
                },
                message: 1,
                reference: "fictional".into(),
            }
            .is_demo_only()
        );
    }
    #[test]
    fn dimensions_use_visual_metadata_and_never_expose_timed_sizes() {
        let mut video = tgrust::demo::history(5).remove(1);
        video.media_dimensions = None;
        assert_eq!(Message::from(video.clone()).dimensions, Some((960, 540)));
        video.media_dimensions = Some((600, 1000));
        assert_eq!(Message::from(video.clone()).dimensions, Some((600, 1000)));
        video.media_dimensions = Some((0, -2));
        assert!(Message::from(video.clone()).dimensions.is_none());
        video.media_dimensions = Some((600, 1000));
        video.ephemeral = true;
        assert!(Message::from(video).dimensions.is_none());
    }
    #[test]
    fn audio_projection_preserves_unpacked_waveform_and_bounds_untrusted_metadata() {
        let mut voice = tgrust::demo::history(5).remove(2);
        let original = voice.audio.as_ref().unwrap().waveform.clone();
        assert_eq!(
            Message::from(voice.clone()).audio.unwrap().waveform,
            original
        );
        voice.ephemeral = true;
        assert!(Message::from(voice).audio.is_none());
        let audio: AudioInfo = tgrust::model::AudioInfo {
            title: Some("🎵".repeat(2000)),
            performer: Some("<script>fictional</script>".into()),
            duration: Some(3600),
            waveform: vec![255; 5000],
        }
        .into();
        assert_eq!(audio.title.unwrap().chars().count(), 1024);
        assert_eq!(
            audio.performer.as_deref(),
            Some("<script>fictional</script>")
        );
        assert_eq!(audio.duration, Some(3600));
        assert_eq!(audio.waveform, vec![31; 48]);
    }
    #[test]
    fn timed_manual_save_policy_comes_from_the_shared_core_model() {
        let mut message = tgrust::demo::history(1).remove(0);
        message.ephemeral = true;
        message.attachment = Some("available-timed-file.jpg".into());
        message.photo_preview = false;
        let view: Message = message.clone().into();
        assert_eq!(view.attachment.as_deref(), Some("available-timed-file.jpg"));
        assert_eq!(view.text, message.text);
        assert!(!view.photo);
        assert!(view.playback.is_none());
        message.attachment = None;
        assert!(Message::from(message).attachment.is_none());
    }
}
