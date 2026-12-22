mod activity;
mod admin_log_copy;
#[cfg(test)]
mod appearance_tests;
mod attachment_input;
mod bot_contact;
mod bot_controls;
mod bot_password;
#[cfg(test)]
mod bot_tests;
mod calls;
mod chat_access;
mod chat_tools;
#[cfg(test)]
mod collage_tests;
mod download;
mod emoji;
#[cfg(test)]
mod history_queue_tests;
mod history_read;
#[cfg(test)]
mod history_tests;
mod live_dialogs;
mod live_history;
#[cfg(test)]
mod live_history_tests;
#[cfg(test)]
pub(crate) mod menu_tests;
#[cfg(test)]
mod message_actions_tests;
mod music;
#[cfg(windows)]
mod notification_actions;
#[cfg(test)]
mod notification_tests;
mod player;
mod poll_answers;
mod poll_attachments;
mod reaction_menu;
mod reaction_people;
mod send_attempts;
mod sender_moderation;
mod text_rows;
mod update_delivery;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::future::Future;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use adw::prelude::*;
use anyhow::{Context, Result};
use gtk::glib;
use tokio::runtime::{Handle, Runtime};
use tokio::sync::{oneshot, watch};

use crate::accounts::{Account, Accounts};
use crate::demo;
use crate::formatting::{SPOILER_LINK, editor_text, render_message, set_editor_text, setup_editor};
use crate::media_viewer::fit_viewport as photo_viewport;
use crate::model::{
    AttachmentThumbnail, Avatar, COMMON_REACTIONS, Chat, ChatFolder, ChatImage, Contact,
    FormattedText, HISTORY_PAGE_SIZE, HistoryCache, HistoryRevision, HistoryScroll, HistoryView,
    IncomingMessage, MAX_ALBUM_ITEMS, Message, Poll, PollQuizDraft, PollUpdate, PollVoteCount,
    Reaction, ReadRequest, Reply, SearchHit, TextStyle, UpdateStatus, Upload, UploadKind,
    merge_latest_history, order_chats, prepend_history_page, redact_spoilers,
};
use crate::model::{
    ChatInfo, Conversation, ForumTopic, ForumWriteResult, GENERAL_TOPIC, GroupPermissionEdit,
    GroupPermissions, PlayableMedia, slow_mode_change,
};
use crate::poll_dialog;
use crate::storage::{PendingSave, SessionRemoval};
use crate::telegram::{LoginStep, Telegram};

type ImageTarget = Box<dyn FnOnce(&gtk::gdk::Texture)>;
#[cfg(test)]
type ImageGate = HashMap<ChatImage, Vec<ImageTarget>>;

struct UploadPreparation {
    request: Rc<()>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for UploadPreparation {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

enum ImageCacheEntry {
    Loading(Vec<ImageTarget>),
    Ready(gtk::gdk::Texture),
    Unavailable(Instant),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AudioOrigin {
    Message(i64, i32),
    Profile(i64),
}

struct InlineAudio {
    origin: AudioOrigin,
    media: PlayableMedia,
    player: Rc<crate::audio::InlinePlayer>,
}

struct HistoryRequest {
    older: bool,
    token: Rc<()>,
    cancel: Option<oneshot::Sender<()>>,
}

impl Drop for HistoryRequest {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(());
        }
    }
}

#[derive(Clone)]
enum ProfileSource {
    MessageSender { target: Conversation, message: i32 },
    BotButton(crate::model::BotCallbackRequest),
}

struct Ui {
    runtime: Handle,
    stop: watch::Receiver<bool>,
    listener_finished: RefCell<Option<oneshot::Receiver<()>>>,
    session_removal: RefCell<Option<SessionRemoval>>,
    accounts: Rc<Accounts>,
    account: Account,
    api_hash: RefCell<Option<String>>,
    api_hash_input: gtk::PasswordEntry,
    accounts_dialog: glib::WeakRef<adw::Dialog>,
    logging_out: Cell<bool>,
    logout_dialog: glib::WeakRef<adw::Dialog>,
    window: glib::WeakRef<adw::ApplicationWindow>,
    root: gtk::Stack,
    login_title: gtk::Label,
    login_status: gtk::Label,
    login_entry: gtk::Entry,
    login_password: gtk::PasswordEntry,
    login_submit: gtk::Button,
    login_reset: gtk::Button,
    login_qr: gtk::Button,
    login_phone: gtk::Button,
    login_qr_retry: gtk::Button,
    login_qr_image: gtk::Picture,
    qr_cancel: RefCell<Option<watch::Sender<bool>>>,
    qr_visible: Cell<bool>,
    connect_retry: gtk::Button,
    split: adw::NavigationSplitView,
    toasts: adw::ToastOverlay,
    list: gtk::ListBox,
    chat_menu: gtk::Popover,
    menu_chat: Cell<Option<i64>>,
    restore_chat_focus: Cell<bool>,
    pinning_chats: RefCell<HashSet<i64>>,
    reading_chats: RefCell<HashSet<i64>>,
    unread_overrides: RefCell<HashSet<i64>>,
    filter: gtk::SearchEntry,
    archive: gtk::ToggleButton,
    archive_chat: gtk::Button,
    mute_chat: gtk::Button,
    search_in_chat: gtk::Button,
    folder_picker: gtk::DropDown,
    content: gtk::Stack,
    title: adw::WindowTitle,
    profile_button: gtk::Button,
    profile_dialog: glib::WeakRef<adw::Dialog>,
    export_dialog: glib::WeakRef<adw::Dialog>,
    demo_chat_info: Rc<RefCell<HashMap<i64, ChatInfo>>>,
    demo_chat_addresses: Rc<RefCell<HashMap<i64, crate::model::ChatAddresses>>>,
    demo_group_permissions: Rc<RefCell<HashMap<i64, GroupPermissionEdit>>>,
    demo_created_chats: Rc<RefCell<HashMap<i64, crate::model::NewChatDraft>>>,
    create_chat_dialog: glib::WeakRef<adw::Dialog>,
    demo_member_changes: Rc<RefCell<demo::MemberChanges>>,
    demo_invites: Rc<RefCell<demo::InviteLinks>>,
    demo_join_requests: Rc<RefCell<demo::JoinRequests>>,
    own_profile_dialog: glib::WeakRef<adw::Dialog>,
    poll_dialog: glib::WeakRef<adw::Dialog>,
    poll_voters_dialog: glib::WeakRef<adw::Dialog>,
    stickers_dialog: glib::WeakRef<adw::Dialog>,
    demo_favorite_stickers: Rc<RefCell<HashSet<i64>>>,
    demo_sticker_packs: Rc<RefCell<demo::StickerPacks>>,
    own_name: RefCell<Option<String>>,
    own_avatar: Cell<Option<Option<Avatar>>>,
    account_label: gtk::Label,
    account_avatar: adw::Avatar,
    demo_profile: Rc<RefCell<crate::model::OwnProfile>>,
    demo_photo: Rc<RefCell<Option<(Avatar, gtk::gdk::Texture)>>>,
    contacts_dialog: glib::WeakRef<adw::Dialog>,
    devices_dialog: glib::WeakRef<adw::Dialog>,
    demo_devices: Rc<RefCell<crate::model::DeviceSessions>>,
    privacy_dialog: glib::WeakRef<adw::Dialog>,
    proxy_dialog: glib::WeakRef<adw::Dialog>,
    demo_privacy: Rc<RefCell<HashMap<crate::model::PrivacyKey, crate::model::PrivacySetting>>>,
    blocked_dialog: glib::WeakRef<adw::Dialog>,
    demo_blocked: Rc<RefCell<Vec<i64>>>,
    history: gtk::Box,
    message_menu: gtk::Popover,
    menu_message: Cell<Option<i32>>,
    scroll: gtk::ScrolledWindow,
    older: gtk::Button,
    history_scroll: Cell<Option<HistoryScroll>>,
    scroll_epoch: Cell<u64>,
    prepend_scroll: Cell<Option<(f64, f64)>>,
    has_newer: Cell<bool>,
    force_latest: Cell<bool>,
    unread_boundary: Cell<Option<i32>>,
    unread_position_pending: Cell<bool>,
    activity: activity::Activity,
    emoji: emoji::Panel,
    reaction_dialog: glib::WeakRef<adw::Dialog>,
    read_timer: RefCell<Option<glib::SourceId>>,
    read_receipts: RefCell<HashMap<Conversation, (u64, i32)>>,
    pins: chat_tools::Pins,
    added_contacts: Rc<RefCell<HashMap<i64, String>>>,
    latest: gtk::Button,
    input: gtk::TextView,
    input_placeholder: gtk::Label,
    send: gtk::Button,
    slow_mode_label: gtk::Label,
    slow_mode_waits: RefCell<HashMap<i64, Instant>>,
    slow_mode_requests: RefCell<HashMap<i64, Rc<()>>>,
    slow_mode_timer_running: Cell<bool>,
    attach: gtk::MenuButton,
    bot_menu_button: gtk::MenuButton,
    bot_menu_commands: RefCell<Vec<crate::model::BotCommand>>,
    bot_suggestions: gtk::ListBox,
    bot_suggestion_scroll: gtk::ScrolledWindow,
    bot_menu_request: RefCell<Option<bot_controls::Owned>>,
    bot_send_requests: RefCell<HashMap<Conversation, bot_controls::Owned>>,
    bot_contact_prepare: RefCell<Option<bot_controls::Owned>>,
    bot_contact_dialog: glib::WeakRef<adw::Dialog>,
    bot_password_dialog: glib::WeakRef<adw::Dialog>,
    bot_password_prompt: RefCell<Option<bot_password::Prompt>>,
    #[cfg(test)]
    bot_password_hint_hook: RefCell<Option<bot_password::HintHook>>,
    #[cfg(test)]
    bot_password_send_hook: RefCell<Option<bot_password::SendHook>>,
    sender_moderation_dialog: glib::WeakRef<adw::Dialog>,
    bot_contact_attempts: RefCell<bot_contact::Attempts>,
    bot_send_attempts: RefCell<bot_controls::SendAttempts>,
    bot_reply_panel: gtk::Box,
    bot_reply_scroll: gtk::ScrolledWindow,
    bot_reply_toggle: gtk::ToggleButton,
    bot_reply_source: RefCell<Option<(Conversation, Message)>>,
    bot_reply_visibility: RefCell<HashMap<Conversation, (i32, crate::model::BotMarkup, bool)>>,
    bot_reply_request: RefCell<Option<bot_controls::Owned>>,
    call_bar: calls::Bar,
    panel: player::Panel,
    music: music::Library,
    upload_bar: gtk::Box,
    upload_name: gtk::Label,
    upload_meter: gtk::ProgressBar,
    upload_error: gtk::Label,
    upload_errors: RefCell<HashMap<Conversation, String>>,
    upload_transfer: RefCell<Option<attachment_input::Transfer>>,
    remove_upload: gtk::Button,
    upload_preview: gtk::Image,
    upload_preview_source: RefCell<Option<Arc<[u8]>>>,
    reply_bar: gtk::Box,
    reply_sender: gtk::Label,
    reply_label: gtk::Label,
    client: RefCell<Option<Arc<Telegram>>>,
    login_step: Cell<LoginStep>,
    is_demo: Cell<bool>,
    chats: RefCell<Vec<Chat>>,
    folders: RefCell<Vec<ChatFolder>>,
    folders_generation: Cell<u64>,
    updating_folders: Cell<bool>,
    external_chat: RefCell<Option<Chat>>,
    message_search: glib::WeakRef<adw::Dialog>,
    selection: Cell<Option<i64>>,
    selected_topic: RefCell<Option<ForumTopic>>,
    forum_jump: Cell<u64>,
    topic_picker: glib::WeakRef<adw::Dialog>,
    topics_button: gtk::Button,
    open_topics_button: gtk::Button,
    notification_chat: Cell<Option<Conversation>>,
    notified_messages: RefCell<HashMap<Conversation, i32>>,
    generation: Cell<u64>,
    #[cfg(windows)]
    badge_refresh: Cell<bool>,
    dialog_check: Cell<Option<Instant>>,
    missing_dialog: Cell<Option<(i64, i32)>>,
    deleting_chat: Cell<Option<i64>>,
    chat_refresh: Cell<bool>,
    chat_refresh_pending: Cell<bool>,
    moving_chats: RefCell<HashSet<i64>>,
    muting_chats: RefCell<HashSet<i64>>,
    chat_settings_revision: Cell<u64>,
    history_refresh: Cell<bool>,
    history_request: RefCell<Option<HistoryRequest>>,
    bot_requests: RefCell<HashMap<(Conversation, i32), bot_controls::Pending>>,
    demo_bot_callback_count: Cell<u64>,
    #[cfg(test)]
    bot_link_hook: RefCell<Option<bot_controls::LinkHook>>,
    #[cfg(test)]
    history_response_gate: RefCell<Option<oneshot::Receiver<()>>>,
    #[cfg(test)]
    image_response_gate: RefCell<Option<ImageGate>>,
    latest_history_pending: Cell<bool>,
    older_history_pending: Cell<bool>,
    search_anchor: Cell<Option<i32>>,
    scroll_to_search_result: Cell<bool>,
    sending: Cell<bool>,
    send_attempts: RefCell<send_attempts::Attempts>,
    downloading: Cell<bool>,
    download_bar: gtk::Box,
    download: RefCell<Option<Rc<download::Transfer>>>,
    saved_documents: RefCell<HashMap<(i64, i32), (String, std::path::PathBuf)>>,
    messages: RefCell<BTreeMap<i32, Message>>,
    revealed_spoilers: RefCell<HashMap<i32, FormattedText>>,
    revealed_media_spoilers: RefCell<HashMap<i32, AttachmentThumbnail>>,
    poll_media_revealed: RefCell<VecDeque<crate::model::PollMediaRequest>>,
    #[cfg(test)]
    poll_save_hook: RefCell<Option<poll_attachments::SaveHook>>,
    text_rows: RefCell<text_rows::TextRows>,
    history_cache: RefCell<HistoryCache>,
    history_revision: Cell<HistoryRevision>,
    history_refreshed: Cell<Option<Instant>>,
    received_cursor: Cell<u64>,
    tail_check: Cell<Option<Instant>>,
    history_received_cursor: Cell<u64>,
    history_metadata_revision: Cell<HistoryRevision>,
    received_gap: Cell<bool>,
    received_render_pending: Cell<bool>,
    rendered_through: Cell<i32>,
    #[cfg(test)]
    received_source: RefCell<Option<live_history::TestSource>>,
    demo_messages: RefCell<HashMap<i64, Vec<Message>>>,
    demo_quizzes: RefCell<HashMap<i64, PollQuizDraft>>,
    demo_read_topics: Rc<RefCell<HashSet<Conversation>>>,
    demo_forums: Rc<RefCell<HashMap<i64, demo::ForumTopics>>>,
    demo_next_message: Cell<i32>,
    drafts: RefCell<HashMap<Conversation, FormattedText>>,
    uploads: RefCell<HashMap<Conversation, Vec<Upload>>>,
    upload_preparations: RefCell<HashMap<Conversation, UploadPreparation>>,
    replies: RefCell<HashMap<Conversation, Reply>>,
    reacting: RefCell<HashSet<(i64, i32)>>,
    poll_actions: RefCell<HashSet<(i64, i32)>>,
    poll_revision: Cell<u64>,
    recent_polls: RefCell<VecDeque<(u64, PollUpdate)>>,
    poll_deadline_source: RefCell<Option<glib::SourceId>>,
    elapsed_polls: RefCell<HashSet<(i32, i64)>>,
    images: RefCell<HashMap<ChatImage, ImageCacheEntry>>,
    poll_answer_limits: Cell<(usize, i32)>,
    poll_answer_refreshes: RefCell<HashMap<(i64, i32), poll_answers::AnswerRefresh>>,
    demo_image: OnceCell<gtk::gdk::MemoryTexture>,
    demo_poll_media: RefCell<HashMap<(i64, i32), crate::model::PollAttachment>>,
    demo_poll_slot_media:
        RefCell<HashMap<(i64, i32, crate::model::PollMediaSlot), crate::model::PollAttachment>>,
    media_viewer: glib::WeakRef<adw::Window>,
    inline_audio: RefCell<Option<InlineAudio>>,
    audio_cards: RefCell<HashMap<i32, crate::audio::AudioCard>>,
    media_generation: Cell<u64>,
    loaded: Cell<bool>,
    has_older: Cell<bool>,
}

pub fn open(
    app: &adw::Application,
    accounts: Rc<Accounts>,
    account: Account,
    api_hash: Option<String>,
    runtime: Runtime,
) -> adw::ApplicationWindow {
    build_window(app, accounts, account, api_hash, runtime).0
}

fn build_window(
    app: &adw::Application,
    accounts: Rc<Accounts>,
    account: Account,
    api_hash: Option<String>,
    runtime: Runtime,
) -> (adw::ApplicationWindow, Rc<Ui>) {
    build_window_sized(app, accounts, account, api_hash, runtime, 1050)
}

fn build_window_sized(
    app: &adw::Application,
    accounts: Rc<Accounts>,
    account: Account,
    api_hash: Option<String>,
    runtime: Runtime,
    width: i32,
) -> (adw::ApplicationWindow, Rc<Ui>) {
    let demo = matches!(account, Account::Demo(_));
    let title = if matches!(account, Account::Welcome | Account::Demo(0)) {
        "tgrust".into()
    } else {
        format!("tgrust — {}", accounts.display_name(&account))
    };
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(title)
        .default_width(width)
        .default_height(720)
        .width_request(360)
        .height_request(480)
        .build();
    #[cfg(windows)]
    window.add_css_class("tgrust-window");

    let root = gtk::Stack::new();
    // A hidden login form must not widen the conversation at large text scales.
    root.set_hhomogeneous(false);
    root.set_transition_type(gtk::StackTransitionType::Crossfade);
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&root));
    window.set_content(Some(&toasts));

    let login = adw::ToolbarView::new();
    login.add_top_bar(&adw::HeaderBar::new());
    let login_box = gtk::Box::new(gtk::Orientation::Vertical, 13);
    login_box.set_halign(gtk::Align::Center);
    login_box.set_valign(gtk::Align::Center);
    login_box.set_width_request(300);
    let login_title = label("Вход в Telegram", "title-1");
    let login_status = label("", "dim-label");
    login_status.set_wrap(true);
    login_status.set_max_width_chars(36);
    let login_entry = gtk::Entry::builder()
        .input_purpose(gtk::InputPurpose::Phone)
        .build();
    let login_password = gtk::PasswordEntry::builder()
        .show_peek_icon(true)
        .visible(false)
        .build();
    let login_submit = gtk::Button::with_label("Продолжить");
    login_submit.add_css_class("suggested-action");
    let login_reset = gtk::Button::with_label("Начать вход заново");
    login_reset.add_css_class("flat");
    login_reset.set_visible(false);
    let login_qr = gtk::Button::with_label("Войти по QR-коду");
    login_qr.set_visible(false);
    let login_phone = gtk::Button::with_label("Войти по номеру телефона");
    login_phone.set_visible(false);
    let login_qr_retry = gtk::Button::with_label("Получить QR-код снова");
    login_qr_retry.set_visible(false);
    let login_qr_image = gtk::Picture::builder()
        .halign(gtk::Align::Center)
        .can_shrink(false)
        .visible(false)
        .build();
    login_qr_image.update_property(&[gtk::accessible::Property::Label("QR-код входа в Telegram")]);
    let api_hash_input = gtk::PasswordEntry::builder()
        .placeholder_text("API hash для повторного входа")
        .visible(false)
        .build();
    let connect_retry = gtk::Button::with_label("Повторить подключение");
    connect_retry.add_css_class("suggested-action");
    connect_retry.set_visible(false);
    let login_accounts = gtk::Button::with_label("Аккаунты");
    login_accounts.add_css_class("flat");
    let login_proxy = gtk::Button::with_label("Прокси");
    login_proxy.add_css_class("flat");
    let login_updates = gtk::Button::builder()
        .label("Обновления клиента")
        .action_name("app.updates")
        .css_classes(["flat"])
        .build();
    let demo_button = gtk::Button::with_label("Открыть деморежим");
    demo_button.add_css_class("flat");
    for widget in [
        login_title.upcast_ref::<gtk::Widget>(),
        login_status.upcast_ref(),
        login_entry.upcast_ref(),
        login_password.upcast_ref(),
        login_submit.upcast_ref(),
        login_reset.upcast_ref(),
        login_qr_image.upcast_ref(),
        login_qr.upcast_ref(),
        login_phone.upcast_ref(),
        login_qr_retry.upcast_ref(),
        api_hash_input.upcast_ref(),
        connect_retry.upcast_ref(),
        login_accounts.upcast_ref(),
        login_proxy.upcast_ref(),
        login_updates.upcast_ref(),
        demo_button.upcast_ref(),
    ] {
        login_box.append(widget);
    }
    let login_scroll = gtk::ScrolledWindow::builder()
        .child(&login_box)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    login.set_content(Some(&login_scroll));
    root.add_named(&login, Some("login"));

    let split = adw::NavigationSplitView::new();
    split.set_min_sidebar_width(260.0);
    split.set_max_sidebar_width(350.0);
    split.set_sidebar_width_fraction(0.32);
    let breakpoint =
        adw::Breakpoint::new(adw::BreakpointCondition::parse("max-width: 680sp").unwrap());
    breakpoint.add_setter(&split, "collapsed", Some(&true.to_value()));
    window.add_breakpoint(breakpoint);
    let workspace = gtk::Box::new(gtk::Orientation::Vertical, 0);
    split.set_vexpand(true);
    workspace.append(&split);
    root.add_named(&workspace, Some("chats"));

    let sidebar = adw::ToolbarView::new();
    sidebar.add_css_class("chat-sidebar");
    let side_header = adw::HeaderBar::new();
    let devices_button = crate::action_menu::button("Устройства", "computer-symbolic");
    let menu_body = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let contacts_button = crate::action_menu::button("Контакты", "x-office-address-book-symbolic");
    let refresh = crate::action_menu::button("Обновить чаты", "view-refresh-symbolic");
    let my_profile = crate::action_menu::button("Мой профиль", "avatar-default-symbolic");
    let account_button = crate::action_menu::button("Аккаунты", "system-users-symbolic");
    let create_chat = crate::action_menu::button("Создать чат", "list-add-symbolic");
    menu_body.append(&my_profile);
    menu_body.append(&account_button);
    menu_body.append(&create_chat);
    menu_body.append(&contacts_button);
    menu_body.append(&refresh);
    let active_chat = gtk::Box::new(gtk::Orientation::Vertical, 2);
    active_chat.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let active_title = gtk::Label::builder()
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(24)
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    active_chat.append(&active_title);
    menu_body.append(&active_chat);
    menu_body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let settings = gtk::Box::new(gtk::Orientation::Vertical, 2);
    settings.append(&devices_button);
    let privacy_button =
        crate::action_menu::button("Конфиденциальность", "changes-prevent-symbolic");
    settings.append(&privacy_button);
    let blocked_button =
        crate::action_menu::button("Заблокированные", "action-unavailable-symbolic");
    settings.append(&blocked_button);
    let music_button = crate::action_menu::button("Музыка профиля", "audio-x-generic-symbolic");
    menu_body.append(&music_button);
    let proxy_button = crate::action_menu::button("Прокси", "network-wired-symbolic");
    settings.append(&proxy_button);
    settings.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let appearance = crate::appearance::menu_button();
    settings.append(&appearance);
    #[cfg(windows)]
    let alerts_button = {
        let button = crate::action_menu::button(
            "Уведомления и звук",
            "preferences-system-notifications-symbolic",
        );
        settings.append(&button);
        button
    };
    #[cfg(windows)]
    let autostart = crate::windows_session::startup_button(&settings);
    let updates_button =
        crate::action_menu::button("Обновления клиента", "software-update-available-symbolic");
    updates_button.set_action_name(Some("app.updates"));
    settings.append(&updates_button);

    let preferences = crate::action_menu::button("Настройки", "preferences-system-symbolic");
    menu_body.append(&preferences);
    menu_body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let logout = crate::action_menu::button("Выйти из аккаунта", "system-log-out-symbolic");
    logout.add_css_class("destructive-action");
    menu_body.append(&logout);
    let back = crate::action_menu::button("Назад", "go-previous-symbolic");
    settings.prepend(&gtk::Separator::new(gtk::Orientation::Horizontal));
    settings.prepend(&back);
    let pages = gtk::Stack::new();
    pages.set_vhomogeneous(false);
    pages.add_named(
        &crate::action_menu::scroll_content(&menu_body),
        Some("main"),
    );
    pages.add_named(
        &crate::action_menu::scroll_content(&settings),
        Some("settings"),
    );
    let menu_popup = gtk::Popover::builder()
        .child(&pages)
        .has_arrow(false)
        .build();
    crate::action_menu::navigation(&menu_popup);
    preferences.connect_clicked(glib::clone!(
        #[weak]
        pages,
        #[weak]
        back,
        #[weak]
        menu_popup,
        move |_| {
            pages.set_visible_child_name("settings");
            menu_popup.set_default_widget(Some(&back));
            back.grab_focus();
        }
    ));
    back.connect_clicked(glib::clone!(
        #[weak]
        pages,
        #[weak]
        preferences,
        #[weak]
        menu_popup,
        move |_| {
            pages.set_visible_child_name("main");
            menu_popup.set_default_widget(Some(&preferences));
            preferences.grab_focus();
        }
    ));
    menu_popup.connect_closed(glib::clone!(
        #[weak]
        pages,
        #[weak]
        my_profile,
        move |popup| {
            pages.set_visible_child_name("main");
            popup.set_default_widget(Some(&my_profile));
        }
    ));
    menu_popup.set_default_widget(Some(&my_profile));
    appearance.connect_clicked(glib::clone!(
        #[weak]
        menu_popup,
        move |_| menu_popup.popdown()
    ));
    updates_button.connect_clicked(glib::clone!(
        #[weak]
        menu_popup,
        move |_| menu_popup.popdown()
    ));
    let menu_label = gtk::Label::builder()
        .label(if matches!(account, Account::Welcome | Account::Demo(0)) {
            "tgrust".into()
        } else {
            accounts.display_name(&account)
        })
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(14)
        .build();
    let account_avatar = adw::Avatar::new(24, None, true);
    account_avatar.set_visible(false);
    let account_header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    account_header.append(&account_avatar);
    account_header.append(&menu_label);
    let app_menu = gtk::MenuButton::builder()
        .child(&account_header)
        .tooltip_text("Меню приложения (F10)")
        .primary(true)
        .popover(&menu_popup)
        .build();
    app_menu.add_css_class("flat");
    app_menu.update_property(&[gtk::accessible::Property::Label("Меню приложения")]);
    side_header.set_title_widget(Some(&app_menu));
    let search_messages = icon_button("system-search-symbolic", "Поиск по сообщениям");
    side_header.pack_end(&search_messages);
    let archive = gtk::ToggleButton::builder()
        .icon_name("folder-symbolic")
        .tooltip_text("Архив чатов")
        .build();
    side_header.pack_start(&archive);
    sidebar.add_top_bar(&side_header);
    let side_body = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let filter = gtk::SearchEntry::builder()
        .placeholder_text("Найти чат")
        .margin_top(8)
        .margin_start(10)
        .margin_end(10)
        .build();
    filter.add_css_class("chat-filter");
    side_body.append(&filter);
    let folder_picker = gtk::DropDown::from_strings(&["Все чаты"]);
    folder_picker.add_css_class("chat-folders");
    folder_picker.set_margin_start(10);
    folder_picker.set_margin_end(10);
    folder_picker.set_visible(false);
    folder_picker.update_property(&[gtk::accessible::Property::Label("Папки чатов")]);
    side_body.append(&folder_picker);
    let list = gtk::ListBox::new();
    list.add_css_class("chat-list");
    list.set_selection_mode(gtk::SelectionMode::Single);
    list.add_css_class("navigation-sidebar");
    let list_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&list)
        .build();
    let list_overlay = gtk::Overlay::new();
    list_overlay.set_child(Some(&list_scroll));
    let chat_menu = gtk::Popover::new();
    crate::action_menu::navigation(&chat_menu);
    chat_menu.set_has_arrow(false);
    list_overlay.add_overlay(&chat_menu);
    side_body.append(&list_overlay);
    sidebar.set_content(Some(&side_body));
    split.set_sidebar(Some(&adw::NavigationPage::new(&sidebar, "Чаты")));

    let pane = adw::ToolbarView::new();
    pane.add_css_class("chat-pane");
    let pane_header = adw::HeaderBar::new();
    pane_header.add_css_class("conversation-header");
    let title = adw::WindowTitle::new("Чаты", "");
    let profile_button = gtk::Button::builder()
        .child(&title)
        .tooltip_text("Информация о чате")
        .sensitive(false)
        .build();
    profile_button.add_css_class("flat");
    profile_button.add_css_class("chat-title-button");
    profile_button.update_property(&[gtk::accessible::Property::Label("Информация о чате")]);
    pane_header.set_title_widget(Some(&profile_button));
    let archive_chat = icon_button("folder-symbolic", "Переместить в архив");
    archive_chat.set_visible(false);
    let header_actions = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    pane_header.pack_end(&header_actions);
    let mute_chat = icon_button(
        "preferences-system-notifications-symbolic",
        "Выключить уведомления",
    );
    mute_chat.set_visible(false);
    let call_bar = calls::Bar::new();
    header_actions.append(&call_bar.dial);
    header_actions.append(&mute_chat);
    header_actions.append(&archive_chat);
    let search_in_chat = icon_button("system-search-symbolic", "Поиск в чате");
    search_in_chat.set_visible(false);
    header_actions.prepend(&search_in_chat);
    // Reuse the same actions and current availability in the folded header.
    let compact = gtk::MenuButton::builder()
        .name("compact-chat-actions")
        .icon_name("view-more-symbolic")
        .tooltip_text("Действия чата")
        .build();
    let items = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let popover = crate::action_menu::popover(&items);
    let shortcuts = gtk::Box::new(gtk::Orientation::Vertical, 2);
    items.append(&shortcuts);
    compact.set_popover(Some(&popover));
    for source in [&call_bar.dial, &search_in_chat, &mute_chat, &archive_chat] {
        let item = gtk::Button::new();
        item.add_css_class("flat");
        source
            .bind_property("visible", &item, "visible")
            .sync_create()
            .build();
        source
            .bind_property("sensitive", &item, "sensitive")
            .sync_create()
            .build();
        popover.connect_show(glib::clone!(
            #[weak]
            source,
            #[weak]
            item,
            move |_| {
                crate::action_menu::set_button(
                    &item,
                    &source.tooltip_text().unwrap_or_default(),
                    &source.icon_name().unwrap_or_default(),
                );
            }
        ));
        item.connect_clicked(glib::clone!(
            #[weak]
            source,
            #[weak]
            popover,
            move |_| {
                popover.popdown();
                if source.is_sensitive() && source.get_visible() {
                    source.emit_clicked();
                }
            }
        ));
        shortcuts.append(&item);
    }
    // The overflow menu also carries actions that have no toolbar shortcut.
    search_in_chat
        .bind_property("visible", &compact, "visible")
        .sync_create()
        .build();
    split
        .bind_property("collapsed", &shortcuts, "visible")
        .sync_create()
        .build();

    split
        .bind_property("collapsed", &header_actions, "visible")
        .invert_boolean()
        .sync_create()
        .build();
    pane_header.pack_end(&compact);
    let topics_button = icon_button("view-list-symbolic", "Темы");
    topics_button.set_visible(false);
    pane_header.pack_start(&topics_button);
    pane.add_top_bar(&pane_header);
    let content = gtk::Stack::new();
    content.set_hhomogeneous(false);
    let empty = adw::StatusPage::builder()
        .icon_name("mail-unread-symbolic")
        .title("Выберите чат")
        .build();
    content.add_named(&empty, Some("empty"));
    let open_topics_button = gtk::Button::with_label("Открыть темы");
    open_topics_button.set_halign(gtk::Align::Center);
    open_topics_button.add_css_class("suggested-action");
    let forum = adw::StatusPage::builder()
        .icon_name("view-list-symbolic")
        .title("Выберите тему")
        .child(&open_topics_button)
        .build();
    content.add_named(&forum, Some("forum"));
    let conversation = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let latest = gtk::Button::with_label("К последним");
    latest.add_css_class("flat");
    latest.set_visible(false);
    let pins = chat_tools::Pins::new();
    conversation.append(&pins.root);
    conversation.append(&latest);
    let history = gtk::Box::new(gtk::Orientation::Vertical, 4);
    history.set_valign(gtk::Align::End);
    history.add_css_class("conversation");
    let older = gtk::Button::with_label("Ранние сообщения");
    older.set_tooltip_text(Some("Загрузить более ранние сообщения"));
    older.set_halign(gtk::Align::Center);
    older.add_css_class("flat");
    let scroll = gtk::ScrolledWindow::builder()
        .child(&history)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let history_overlay = gtk::Overlay::new();
    history_overlay.add_css_class("chat-history");
    history_overlay.set_vexpand(true);
    history_overlay.set_child(Some(&scroll));
    let activity = activity::Activity::new(&history_overlay);
    let message_menu = gtk::Popover::new();
    crate::action_menu::navigation(&message_menu);
    message_menu.set_has_arrow(false);
    message_menu.add_css_class("message-popover");
    history_overlay.add_overlay(&message_menu);
    conversation.append(&history_overlay);

    let composer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    composer.add_css_class("composer");
    let attach = gtk::MenuButton::builder()
        .icon_name("mail-attachment-symbolic")
        .tooltip_text("Добавить вложение")
        .direction(gtk::ArrowType::Up)
        .build();
    let attach_body = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let attach_popup = crate::action_menu::popover(&attach_body);
    for (label, icon, action) in [
        ("Файлы", "mail-attachment-symbolic", "win.attach-file"),
        ("Фотографии", "insert-image-symbolic", "win.attach-photo"),
        ("Опрос", "view-list-symbolic", "win.create-poll"),
        ("Стикеры", "face-smile-symbolic", "win.stickers"),
    ] {
        let button = crate::action_menu::button(label, icon);
        button.set_action_name(Some(action));
        button.connect_clicked(glib::clone!(
            #[weak]
            attach_popup,
            move |_| attach_popup.popdown()
        ));
        attach_body.append(&button);
    }
    attach.set_popover(Some(&attach_popup));
    let upload_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    upload_bar.add_css_class("composer");
    upload_bar.set_visible(false);
    let upload_name = label("", "");
    upload_name.set_hexpand(true);
    upload_name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    let remove_upload = icon_button("edit-clear-symbolic", "Убрать вложения");
    let upload_preview = gtk::Image::builder().pixel_size(40).visible(false).build();
    upload_bar.append(&upload_preview);
    let details = gtk::Box::new(gtk::Orientation::Vertical, 3);
    details.set_hexpand(true);
    details.set_valign(gtk::Align::Center);
    details.append(&upload_name);
    let upload_meter = gtk::ProgressBar::builder()
        .visible(false)
        .show_text(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    upload_meter.add_css_class("upload-meter");
    details.append(&upload_meter);
    let upload_error = label("Отправка не подтверждена", "error");
    upload_error.set_ellipsize(gtk::pango::EllipsizeMode::End);
    upload_error.set_visible(false);
    details.append(&upload_error);
    upload_bar.append(&details);
    upload_bar.append(&remove_upload);
    let reply_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    reply_bar.add_css_class("composer");
    reply_bar.set_visible(false);
    let (reply_quote, reply_sender, reply_label) = reply_quote();
    reply_quote.set_hexpand(true);
    let remove_reply = icon_button("edit-clear-symbolic", "Отменить ответ");
    reply_bar.append(&reply_quote);
    reply_bar.append(&remove_reply);
    let input = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .accepts_tab(false)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(10)
        .right_margin(10)
        .build();
    input.update_property(&[gtk::accessible::Property::Label("Сообщение")]);
    setup_editor(&input);
    let input_scroll = gtk::ScrolledWindow::builder()
        .child(&input)
        .min_content_height(36)
        .max_content_height(132)
        .propagate_natural_height(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let input_box = gtk::Overlay::new();
    input_box.add_css_class("composer-field");
    input_box.set_hexpand(true);
    input_box.set_child(Some(&input_scroll));
    let input_placeholder = label("Сообщение", "dim-label");
    input_placeholder.set_halign(gtk::Align::Fill);
    input_placeholder.set_ellipsize(gtk::pango::EllipsizeMode::End);
    input_placeholder.set_valign(gtk::Align::Start);
    input_placeholder.set_margin_start(10);
    input_placeholder.set_margin_end(10);
    input_placeholder.set_margin_top(8);
    input_placeholder.set_can_target(false);
    input_placeholder.set_accessible_role(gtk::AccessibleRole::Presentation);
    input_box.add_overlay(&input_placeholder);
    let emoji = emoji::Panel::new(&input, &input_box);
    input_placeholder.set_margin_end(42);
    let send = icon_button("mail-send-symbolic", "Отправить");
    send.add_css_class("composer-send");
    send.add_css_class("suggested-action");
    let bot_menu_button = gtk::MenuButton::builder()
        .icon_name("view-list-symbolic")
        .tooltip_text("Команды бота")
        .direction(gtk::ArrowType::Up)
        .visible(false)
        .build();
    bot_menu_button.set_widget_name("bot-command-menu");
    bot_menu_button.set_valign(gtk::Align::End);
    composer.append(&attach);
    composer.append(&bot_menu_button);
    composer.append(&input_box);
    let bot_reply_toggle = gtk::ToggleButton::builder()
        .icon_name("input-keyboard-symbolic")
        .tooltip_text("Клавиатура бота")
        .visible(false)
        .valign(gtk::Align::End)
        .build();
    bot_reply_toggle.set_widget_name("bot-reply-toggle");
    composer.append(&bot_reply_toggle);
    let bot_reply_panel = gtk::Box::new(gtk::Orientation::Vertical, 4);
    bot_reply_panel.add_css_class("bot-keyboard");
    bot_reply_panel.set_visible(false);
    bot_reply_panel.set_margin_start(8);
    bot_reply_panel.set_margin_end(8);
    bot_reply_panel.set_margin_bottom(8);
    attach.set_valign(gtk::Align::End);
    send.set_valign(gtk::Align::End);
    composer.append(&send);
    let slow_mode_label = gtk::Label::builder()
        .xalign(0.0)
        .margin_start(12)
        .margin_end(12)
        .margin_top(6)
        .wrap(true)
        .css_classes(["dim-label", "caption"])
        .visible(false)
        .build();
    conversation.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let download_bar = gtk::Box::new(gtk::Orientation::Vertical, 0);
    download_bar.set_visible(false);
    conversation.append(&download_bar);
    let panel = player::Panel::new(demo);
    workspace.append(&call_bar.root);
    workspace.append(&panel.root);
    conversation.append(&reply_bar);
    conversation.append(&upload_bar);
    conversation.append(&slow_mode_label);
    let bot_suggestions = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    bot_suggestions.add_css_class("bot-suggestions");
    bot_suggestions.set_widget_name("bot-command-suggestions");
    let bot_suggestion_scroll = gtk::ScrolledWindow::builder()
        .child(&bot_suggestions)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .max_content_height(180)
        .propagate_natural_height(true)
        .visible(false)
        .build();
    conversation.append(&bot_suggestion_scroll);
    conversation.append(&emoji.bar);
    conversation.append(&composer);
    let bot_reply_scroll = gtk::ScrolledWindow::builder()
        .child(&bot_reply_panel)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .max_content_height(216)
        .propagate_natural_height(true)
        .visible(false)
        .build();
    conversation.append(&bot_reply_scroll);
    content.add_named(&conversation, Some("conversation"));
    pane.set_content(Some(&content));
    split.set_content(Some(&adw::NavigationPage::new(&pane, "Чат")));

    let (stop, stop_rx) = watch::channel(false);
    let ui = Rc::new(Ui {
        runtime: runtime.handle().clone(),
        stop: stop_rx,
        listener_finished: RefCell::new(None),
        session_removal: RefCell::new(None),
        accounts,
        account,
        api_hash: RefCell::new(api_hash),
        api_hash_input,
        accounts_dialog: glib::WeakRef::new(),
        logging_out: Cell::new(false),
        logout_dialog: glib::WeakRef::new(),
        window: window.downgrade(),
        root,
        login_title,
        login_status,
        login_entry,
        login_password,
        login_submit,
        login_reset,
        login_qr,
        login_phone,
        login_qr_retry,
        login_qr_image,
        qr_cancel: RefCell::new(None),
        qr_visible: Cell::new(false),
        connect_retry,
        split,
        toasts,
        list,
        chat_menu,
        menu_chat: Cell::new(None),
        restore_chat_focus: Cell::new(false),
        pinning_chats: RefCell::new(HashSet::new()),
        reading_chats: RefCell::new(HashSet::new()),
        unread_overrides: RefCell::new(HashSet::new()),
        filter,
        archive,
        archive_chat,
        mute_chat,
        search_in_chat,
        folder_picker,
        content,
        title,
        profile_button,
        profile_dialog: glib::WeakRef::new(),
        export_dialog: glib::WeakRef::new(),
        demo_chat_info: Rc::new(RefCell::new(HashMap::new())),
        demo_chat_addresses: Rc::new(RefCell::new(HashMap::new())),
        demo_group_permissions: Rc::new(RefCell::new(HashMap::new())),
        demo_created_chats: Rc::new(RefCell::new(HashMap::new())),
        create_chat_dialog: glib::WeakRef::new(),
        demo_member_changes: Rc::new(RefCell::new(demo::MemberChanges::default())),
        demo_invites: Rc::new(RefCell::new(demo::InviteLinks::default())),
        demo_join_requests: Rc::new(RefCell::new(demo::JoinRequests::default())),
        own_profile_dialog: glib::WeakRef::new(),
        poll_dialog: glib::WeakRef::new(),
        poll_voters_dialog: glib::WeakRef::new(),
        stickers_dialog: glib::WeakRef::new(),
        demo_favorite_stickers: Rc::default(),
        demo_sticker_packs: Rc::default(),
        own_name: RefCell::new(None),
        own_avatar: Cell::new(None),
        account_label: menu_label,
        account_avatar,
        demo_profile: Rc::new(RefCell::new(demo::own_profile())),
        demo_photo: Rc::new(RefCell::new(None)),
        contacts_dialog: glib::WeakRef::new(),
        devices_dialog: glib::WeakRef::new(),
        demo_devices: Rc::new(RefCell::new(demo::device_sessions())),
        privacy_dialog: glib::WeakRef::new(),
        proxy_dialog: glib::WeakRef::new(),
        demo_privacy: Rc::new(RefCell::new(demo::privacy_settings())),
        blocked_dialog: glib::WeakRef::new(),
        demo_blocked: Rc::new(RefCell::new(
            std::iter::once(12).chain(10001..=10043).collect(),
        )),
        history,
        message_menu,
        menu_message: Cell::new(None),
        scroll,
        older,
        history_scroll: Cell::new(None),
        scroll_epoch: Cell::new(0),
        prepend_scroll: Cell::new(None),
        has_newer: Cell::new(false),
        force_latest: Cell::new(false),
        unread_boundary: Cell::new(None),
        unread_position_pending: Cell::new(false),
        activity,
        emoji,
        reaction_dialog: glib::WeakRef::new(),
        read_timer: RefCell::new(None),
        read_receipts: RefCell::new(HashMap::new()),
        pins,
        added_contacts: Default::default(),
        latest,
        input,
        input_placeholder,
        send,
        slow_mode_label,
        slow_mode_waits: RefCell::new(HashMap::new()),
        slow_mode_requests: RefCell::new(HashMap::new()),
        slow_mode_timer_running: Cell::new(false),
        attach,
        bot_menu_button,
        bot_suggestions,
        bot_suggestion_scroll,
        bot_menu_commands: RefCell::new(Vec::new()),
        bot_menu_request: RefCell::new(None),
        bot_send_requests: RefCell::new(HashMap::new()),
        bot_contact_prepare: RefCell::new(None),
        bot_contact_dialog: glib::WeakRef::new(),
        bot_password_dialog: glib::WeakRef::new(),
        bot_password_prompt: RefCell::new(None),
        #[cfg(test)]
        bot_password_hint_hook: RefCell::new(None),
        #[cfg(test)]
        bot_password_send_hook: RefCell::new(None),
        sender_moderation_dialog: glib::WeakRef::new(),
        bot_contact_attempts: RefCell::new(bot_contact::Attempts::default()),
        bot_send_attempts: RefCell::new(bot_controls::SendAttempts::default()),
        bot_reply_panel,
        bot_reply_scroll,
        bot_reply_toggle,
        bot_reply_source: RefCell::new(None),
        bot_reply_visibility: RefCell::new(HashMap::new()),
        bot_reply_request: RefCell::new(None),
        call_bar,
        panel,
        music: music::Library::new(demo),
        upload_bar,
        upload_name,
        upload_meter,
        upload_error,
        upload_errors: RefCell::default(),
        upload_transfer: RefCell::default(),
        remove_upload: remove_upload.clone(),
        upload_preview,
        upload_preview_source: RefCell::default(),
        reply_bar,
        reply_sender,
        reply_label,
        client: RefCell::new(None),
        login_step: Cell::new(LoginStep::Phone),
        is_demo: Cell::new(false),
        chats: RefCell::new(Vec::new()),
        folders: RefCell::new(Vec::new()),
        folders_generation: Cell::new(0),
        updating_folders: Cell::new(false),
        external_chat: RefCell::new(None),
        message_search: glib::WeakRef::new(),
        selection: Cell::new(None),
        selected_topic: RefCell::new(None),
        forum_jump: Cell::new(0),
        topic_picker: glib::WeakRef::new(),
        topics_button,
        open_topics_button,
        notification_chat: Cell::new(None),
        notified_messages: RefCell::new(HashMap::new()),
        generation: Cell::new(0),
        #[cfg(windows)]
        badge_refresh: Cell::new(false),
        dialog_check: Cell::new(Some(Instant::now())),
        missing_dialog: Cell::new(None),
        deleting_chat: Cell::new(None),
        chat_refresh: Cell::new(false),
        chat_refresh_pending: Cell::new(false),
        moving_chats: RefCell::new(HashSet::new()),
        muting_chats: RefCell::new(HashSet::new()),
        chat_settings_revision: Cell::new(0),
        history_refresh: Cell::new(false),
        history_request: RefCell::new(None),
        bot_requests: RefCell::new(HashMap::new()),
        demo_bot_callback_count: Cell::new(0),
        #[cfg(test)]
        bot_link_hook: RefCell::new(None),
        #[cfg(test)]
        history_response_gate: RefCell::new(None),
        #[cfg(test)]
        image_response_gate: RefCell::new(None),
        latest_history_pending: Cell::new(false),
        older_history_pending: Cell::new(false),
        search_anchor: Cell::new(None),
        scroll_to_search_result: Cell::new(false),
        sending: Cell::new(false),
        send_attempts: RefCell::new(send_attempts::Attempts::default()),
        downloading: Cell::new(false),
        download_bar,
        download: RefCell::default(),
        saved_documents: RefCell::default(),
        messages: RefCell::new(BTreeMap::new()),
        revealed_spoilers: RefCell::new(HashMap::new()),
        revealed_media_spoilers: RefCell::new(HashMap::new()),
        poll_media_revealed: RefCell::new(VecDeque::new()),
        #[cfg(test)]
        poll_save_hook: RefCell::new(None),
        text_rows: RefCell::default(),
        history_cache: RefCell::new(HistoryCache::default()),
        history_revision: Cell::new(HistoryRevision::default()),
        history_refreshed: Cell::new(None),
        received_cursor: Cell::new(0),
        tail_check: Cell::new(Some(Instant::now())),
        history_received_cursor: Cell::new(0),
        history_metadata_revision: Cell::new(HistoryRevision::default()),
        received_gap: Cell::new(false),
        received_render_pending: Cell::new(false),
        rendered_through: Cell::new(0),
        #[cfg(test)]
        received_source: RefCell::new(None),
        demo_messages: RefCell::new(HashMap::new()),
        demo_quizzes: RefCell::new(HashMap::new()),
        demo_read_topics: Rc::new(RefCell::new(HashSet::new())),
        demo_forums: Rc::new(RefCell::new(HashMap::new())),
        demo_next_message: Cell::new(200),
        drafts: RefCell::new(HashMap::new()),
        uploads: RefCell::new(HashMap::new()),
        upload_preparations: RefCell::new(HashMap::new()),
        replies: RefCell::new(HashMap::new()),
        reacting: RefCell::new(HashSet::new()),
        poll_actions: RefCell::new(HashSet::new()),
        poll_revision: Cell::new(0),
        recent_polls: RefCell::new(VecDeque::new()),
        poll_deadline_source: RefCell::new(None),
        elapsed_polls: RefCell::new(HashSet::new()),
        images: RefCell::new(HashMap::new()),
        poll_answer_limits: Cell::new((
            crate::model::MAX_POLL_CHOICES,
            crate::model::POLL_ANSWER_DELETE_PERIOD,
        )),
        poll_answer_refreshes: RefCell::new(HashMap::new()),
        demo_image: OnceCell::new(),
        demo_poll_media: RefCell::new(HashMap::new()),
        demo_poll_slot_media: RefCell::new(HashMap::new()),
        media_viewer: glib::WeakRef::new(),
        inline_audio: RefCell::new(None),
        audio_cards: RefCell::new(HashMap::new()),
        media_generation: Cell::new(0),
        loaded: Cell::new(false),
        has_older: Cell::new(false),
    });
    ui.connect_panel();
    ui.connect_calls();
    ui.connect_activity();
    ui.connect_emoji();
    ui.connect_pins();
    music_button.connect_clicked(glib::clone!(
        #[weak]
        ui,
        #[weak]
        menu_popup,
        move |_| {
            menu_popup.popdown();
            ui.open_music();
        }
    ));
    // Changing the timestamp font can reflow every row above the viewport.
    // Preserve any pending navigation or unread target from history loading.
    #[cfg(windows)]
    {
        crate::windows_session::connect_startup(
            &autostart,
            &menu_popup,
            demo,
            glib::clone!(
                #[weak]
                ui,
                move || ui.toast("Не удалось изменить автозапуск. Проверьте установку tgrust.")
            ),
        );
        alerts_button.connect_clicked(glib::clone!(
            #[weak]
            ui,
            #[weak]
            menu_popup,
            #[weak]
            window,
            move |_| {
                menu_popup.popdown();
                ui.accounts.alerts.preferences(&window);
            }
        ));
        window.connect_map(glib::clone!(
            #[weak]
            ui,
            move |w| {
                ui.accounts
                    .alerts
                    .update(&ui.account, w, &ui.chats.borrow());
            }
        ));
        window.connect_css_classes_notify(glib::clone!(
            #[weak]
            ui,
            move |w| {
                ui.accounts
                    .alerts
                    .update(&ui.account, w, &ui.chats.borrow());
            }
        ));
    }
    appearance.connect_toggled(glib::clone!(
        #[weak]
        ui,
        move |_| {
            if ui.history_scroll.get().is_none() && ui.history.width() > 0 && ui.loaded.get() {
                let position = if ui.history_at_bottom() {
                    HistoryScroll::Bottom
                } else {
                    ui.history_position()
                };
                ui.set_history_position(position);
            }
        }
    ));
    ui.watch_live_tail();
    ui.install_bot_suggestion_navigation();
    ui.bot_reply_toggle.connect_toggled(glib::clone!(
        #[weak]
        ui,
        move |toggle| {
            ui.bot_reply_scroll
                .set_visible(toggle.is_active() && toggle.is_visible());
            if let Some((target, source)) = ui.bot_reply_source.borrow().as_ref()
                && let Some(markup) = source.bot_markup.as_ref()
            {
                ui.bot_reply_visibility
                    .borrow_mut()
                    .insert(*target, (source.id, markup.clone(), toggle.is_active()));
            }
            ui.update_composer_placeholder();
        }
    ));

    ui.login_submit.connect_clicked(glib::clone!(
        #[weak]
        ui,
        move |_| ui.submit_login()
    ));
    ui.login_entry.connect_activate(glib::clone!(
        #[weak]
        ui,
        move |_| ui.submit_login()
    ));
    ui.login_password.connect_activate(glib::clone!(
        #[weak]
        ui,
        move |_| ui.submit_login()
    ));
    for button in [&ui.login_qr, &ui.login_qr_retry] {
        button.connect_clicked(glib::clone!(
            #[weak]
            ui,
            move |_| ui.start_qr_login()
        ));
    }
    ui.login_phone.connect_clicked(glib::clone!(
        #[weak]
        ui,
        move |_| ui.return_to_phone()
    ));
    ui.login_reset.connect_clicked(glib::clone!(
        #[weak]
        ui,
        move |_| ui.restart_login()
    ));
    ui.connect_retry.connect_clicked(glib::clone!(
        #[weak]
        ui,
        move |_| ui.connect()
    ));
    ui.api_hash_input.connect_activate(glib::clone!(
        #[weak]
        ui,
        move |_| ui.connect()
    ));
    demo_button.connect_clicked(glib::clone!(
        #[weak]
        ui,
        move |_| {
            if let Err(error) = ui.accounts.open_demo() {
                ui.toast(&error.to_string());
            }
        }
    ));
    refresh.connect_clicked(glib::clone!(
        #[weak]
        ui,
        #[weak]
        menu_popup,
        move |_| {
            menu_popup.popdown();
            ui.refresh_chats();
            ui.refresh_folders();
            ui.load_history(None);
        }
    ));
    ui.archive.connect_toggled(glib::clone!(
        #[weak]
        ui,
        move |_| {
            ui.folder_picker.set_sensitive(!ui.archive.is_active());
            ui.render_chats();
            ui.split.set_show_content(false);
        }
    ));
    ui.split.connect_show_content_notify(glib::clone!(
        #[weak]
        ui,
        move |split| {
            if split.is_collapsed() && !split.shows_content() {
                ui.stop_voice();
            }
        }
    ));
    ui.folder_picker.connect_selected_notify(glib::clone!(
        #[weak]
        ui,
        move |_| {
            if !ui.updating_folders.get() {
                ui.render_chats();
            }
        }
    ));
    ui.archive_chat.connect_clicked(glib::clone!(
        #[weak]
        ui,
        move |_| ui.move_selected_chat()
    ));
    ui.mute_chat.connect_clicked(glib::clone!(
        #[weak]
        ui,
        move |_| ui.toggle_chat_notifications()
    ));
    search_messages.connect_clicked(glib::clone!(
        #[weak]
        ui,
        move |_| ui.open_message_search(false)
    ));
    ui.search_in_chat.connect_clicked(glib::clone!(
        #[weak]
        ui,
        move |_| ui.open_message_search(true)
    ));
    ui.append_chat_actions(&items, &popover, None);
    ui.append_chat_actions(&active_chat, &menu_popup, None);
    menu_popup.connect_show(glib::clone!(
        #[weak]
        ui,
        move |_| {
            let chat = ui.selection.get().and_then(|id| ui.chat_view(id));
            active_chat.set_visible(chat.is_some());
            if let Some(chat) = chat {
                active_title.set_text(&chat.title)
            }
        }
    ));
    ui.profile_button.connect_clicked(glib::clone!(
        #[weak]
        ui,
        move |_| ui.open_chat_profile()
    ));
    for (name, scoped, accelerator) in [
        ("search-chat", true, "<Primary>f"),
        ("search-messages", false, "<Primary><Shift>f"),
    ] {
        let action = gtk::gio::SimpleAction::new(name, None);
        action.connect_activate(glib::clone!(
            #[weak]
            ui,
            move |_, _| ui.open_message_search(scoped)
        ));
        window.add_action(&action);
        app.set_accels_for_action(&format!("win.{name}"), &[accelerator]);
    }
    devices_button.connect_clicked(glib::clone!(
        #[weak]
        ui,
        #[weak]
        menu_popup,
        move |_| {
            menu_popup.popdown();
            ui.open_devices();
        }
    ));
    logout.connect_clicked(glib::clone!(
        #[weak]
        ui,
        #[weak]
        menu_popup,
        move |_| {
            menu_popup.popdown();
            ui.confirm_logout();
        }
    ));
    for button in [&account_button, &login_accounts] {
        button.connect_clicked(glib::clone!(
            #[weak]
            ui,
            #[weak]
            menu_popup,
            move |_| {
                menu_popup.popdown();
                ui.open_accounts();
            }
        ));
    }
    privacy_button.connect_clicked(glib::clone!(
        #[weak]
        ui,
        #[weak]
        menu_popup,
        move |_| {
            menu_popup.popdown();
            ui.open_privacy();
        }
    ));
    my_profile.connect_clicked(glib::clone!(
        #[weak]
        ui,
        #[weak]
        menu_popup,
        move |_| {
            menu_popup.popdown();
            ui.open_own_profile();
        }
    ));
    for button in [&login_proxy, &proxy_button] {
        button.connect_clicked(glib::clone!(
            #[weak]
            ui,
            #[weak]
            menu_popup,
            move |_| {
                menu_popup.popdown();
                ui.open_proxy();
            }
        ));
    }
    blocked_button.connect_clicked(glib::clone!(
        #[weak]
        ui,
        #[weak]
        menu_popup,
        move |_| {
            menu_popup.popdown();
            ui.open_blocked();
        }
    ));
    let devices_action = gtk::gio::SimpleAction::new("devices", None);
    devices_action.connect_activate(glib::clone!(
        #[weak]
        ui,
        move |_, _| ui.open_devices()
    ));
    window.add_action(&devices_action);
    app.set_accels_for_action("win.devices", &["<Primary><Shift>d"]);
    contacts_button.connect_clicked(glib::clone!(
        #[weak]
        ui,
        #[weak]
        menu_popup,
        move |_| {
            menu_popup.popdown();
            ui.open_contacts();
        }
    ));
    create_chat.connect_clicked(glib::clone!(
        #[weak]
        ui,
        #[weak]
        menu_popup,
        move |_| {
            menu_popup.popdown();
            ui.open_create_chat();
        }
    ));
    ui.latest.connect_clicked(glib::clone!(
        #[weak]
        ui,
        move |_| {
            ui.jump_to_latest();
        }
    ));
    for button in [&ui.topics_button, &ui.open_topics_button] {
        button.connect_clicked(glib::clone!(
            #[weak]
            ui,
            move |_| ui.open_current_topics()
        ));
    }
    ui.filter.connect_search_changed(glib::clone!(
        #[weak]
        ui,
        move |_| ui.render_chats()
    ));
    ui.list.connect_row_activated(glib::clone!(
        #[weak]
        ui,
        move |_, row| {
            if let Ok(id) = row.widget_name().parse() {
                ui.select_chat(id);
            }
        }
    ));
    ui.older.connect_clicked(glib::clone!(
        #[weak]
        ui,
        move |_| {
            let before = ui.messages.borrow().first_key_value().map(|(&id, _)| id);
            if before.is_some() {
                ui.load_history(before);
            }
        }
    ));
    ui.scroll.vadjustment().connect_value_changed(glib::clone!(
        #[weak]
        ui,
        move |_| {
            ui.load_older_near_top();
            ui.load_newer_near_bottom();
            ui.schedule_visible_read();
        }
    ));
    let previous_bottom = Cell::new(None::<f64>);
    ui.scroll.vadjustment().connect_changed(glib::clone!(
        #[weak]
        ui,
        move |adjustment| {
            // Content (or the composer) can grow after the initial restore
            // ticks. Compare against the previous range before GTK loses the
            // information that the reader was following the last message.
            let bottom = (adjustment.upper() - adjustment.page_size()).max(adjustment.lower());
            let was_at_end = previous_bottom
                .replace(Some(bottom))
                .is_some_and(|old| bottom > old && (adjustment.value() - old).abs() <= 1.0);
            // Keep the viewport in place during GTK's first allocation of an older page.
            // The message anchor corrects changes in individual row heights afterwards.
            if let Some((upper, value)) = ui.prepend_scroll.take()
                && adjustment.upper() != upper
            {
                adjustment.set_value(value + adjustment.upper() - upper);
            } else if was_at_end
                && ui.loaded.get()
                && !ui.has_newer.get()
                && ui.search_anchor.get().is_none()
                && ui.history_scroll.get().is_none()
                && !ui.unread_position_pending.get()
                && ui.scroll.is_mapped()
            {
                adjustment.set_value(bottom);
            }
            ui.schedule_visible_read();
        }
    ));
    let history_scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    history_scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
    history_scroll.connect_scroll(glib::clone!(
        #[weak]
        ui,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, _, dy| {
            if dy < 0.0 {
                // An upward wheel gesture takes precedence over following a
                // live append. Capture before GTK applies the wheel delta.
                if ui.loaded.get()
                    && matches!(ui.history_scroll.get(), Some(HistoryScroll::Bottom))
                    && let position @ HistoryScroll::Message { .. } = ui.history_position()
                {
                    ui.schedule_history_position(position, true, false);
                }
                ui.load_older_near_top();
            }
            glib::Propagation::Proceed
        }
    ));
    ui.scroll.add_controller(history_scroll);
    ui.scroll.connect_edge_overshot(glib::clone!(
        #[weak]
        ui,
        move |_, edge| {
            if edge == gtk::PositionType::Top {
                ui.load_older_near_top();
            }
        }
    ));
    ui.send.connect_clicked(glib::clone!(
        #[weak]
        ui,
        move |_| ui.send_message()
    ));
    ui.install_attachment_input(&window);
    let send_keys = gtk::EventControllerKey::new();
    send_keys.set_name(Some("composer-send-keys"));
    send_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    send_keys.connect_key_pressed(glib::clone!(
        #[weak]
        ui,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |controller, key, _, modifiers| {
            if key == gtk::gdk::Key::Down
                && !modifiers.intersects(
                    gtk::gdk::ModifierType::SHIFT_MASK
                        | gtk::gdk::ModifierType::CONTROL_MASK
                        | gtk::gdk::ModifierType::ALT_MASK
                        | gtk::gdk::ModifierType::SUPER_MASK,
                )
                && !ui.input.buffer().has_selection()
                && ui.input.buffer().cursor_position() == ui.composer_text().len() as i32
                && ui.bot_suggestion_scroll.is_visible()
                && !controller
                    .current_event()
                    .is_some_and(|event| ui.input.im_context_filter_keypress(event))
                && ui.focus_bot_suggestion()
            {
                return glib::Propagation::Stop;
            }
            if !matches!(
                key,
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter | gtk::gdk::Key::ISO_Enter
            ) || modifiers.intersects(
                gtk::gdk::ModifierType::SHIFT_MASK
                    | gtk::gdk::ModifierType::CONTROL_MASK
                    | gtk::gdk::ModifierType::ALT_MASK
                    | gtk::gdk::ModifierType::SUPER_MASK
                    | gtk::gdk::ModifierType::META_MASK,
            ) {
                return glib::Propagation::Proceed;
            }
            if !controller
                .current_event()
                .is_some_and(|event| ui.input.im_context_filter_keypress(event))
            {
                ui.send_message();
            }
            glib::Propagation::Stop
        }
    ));
    ui.input.add_controller(send_keys);
    ui.input.buffer().connect_changed(glib::clone!(
        #[weak]
        ui,
        move |_| {
            ui.update_send_button();
            ui.update_bot_suggestions();
        }
    ));
    for (name, kind) in [
        ("attach-file", UploadKind::File),
        ("attach-photo", UploadKind::Photo),
    ] {
        let action = gtk::gio::SimpleAction::new(name, None);
        action.connect_activate(glib::clone!(
            #[weak]
            ui,
            move |_, _| ui.choose_upload(kind)
        ));
        window.add_action(&action);
    }
    let create_poll = gtk::gio::SimpleAction::new("create-poll", None);
    create_poll.connect_activate(glib::clone!(
        #[weak]
        ui,
        move |_, _| ui.create_poll()
    ));
    window.add_action(&create_poll);
    let stickers = gtk::gio::SimpleAction::new("stickers", None);
    stickers.connect_activate(glib::clone!(
        #[weak]
        ui,
        move |_, _| ui.open_stickers()
    ));
    window.add_action(&stickers);
    remove_upload.connect_clicked(glib::clone!(
        #[weak]
        ui,
        move |_| {
            if let Some(target) = ui.conversation() {
                ui.remove_uploads(target);
            }
        }
    ));
    remove_reply.connect_clicked(glib::clone!(
        #[weak]
        ui,
        move |_| {
            if let Some(target) = ui.conversation() {
                ui.replies.borrow_mut().remove(&target);
                ui.update_send_button();
            }
        }
    ));

    let menu_keys = gtk::EventControllerKey::new();
    menu_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    menu_keys.connect_key_pressed(glib::clone!(
        #[weak]
        ui,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, _, _| {
            if key != gtk::gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            ui.message_menu.popdown();
            if let Some(bubble) = ui.menu_message.get().and_then(|id| ui.message_bubble(id)) {
                bubble.grab_focus();
            }
            glib::Propagation::Stop
        }
    ));
    ui.message_menu.add_controller(menu_keys);
    let chat_menu_keys = gtk::EventControllerKey::new();
    chat_menu_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    chat_menu_keys.connect_key_pressed(glib::clone!(
        #[weak]
        ui,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                ui.restore_chat_focus.set(true);
                ui.chat_menu.popdown();
                if let Some(id) = ui.menu_chat.get() {
                    ui.focus_chat_row(id);
                }
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        }
    ));
    ui.chat_menu.add_controller(chat_menu_keys);
    ui.chat_menu.connect_closed(glib::clone!(
        #[weak]
        ui,
        move |_| {
            if let Some(id) = ui.menu_chat.take()
                && ui.restore_chat_focus.replace(false)
            {
                ui.focus_chat_row(id);
            }
        }
    ));
    window.connect_visible_dialog_notify(glib::clone!(
        #[weak]
        ui,
        move |_| ui.schedule_visible_read()
    ));
    window.connect_is_active_notify(glib::clone!(
        #[weak]
        ui,
        move |_| {
            if let Some(target) = ui.conversation()
                && ui.chat_in_foreground(target.chat)
            {
                if ui.follow_live_history() {
                    ui.withdraw_conversation_notification(target);
                }
                ui.schedule_visible_read();
            }
        }
    ));

    let open_chat = gtk::gio::SimpleAction::new("open-chat", Some(glib::VariantTy::INT64));
    open_chat.connect_activate(glib::clone!(
        #[weak]
        ui,
        move |_, target| {
            if let Some(id) = target.and_then(glib::Variant::get::<i64>) {
                ui.open_notified_chat(id);
            }
        }
    ));
    window.add_action(&open_chat);
    let target_type = <(i64, i32)>::static_variant_type();
    let open_conversation =
        gtk::gio::SimpleAction::new("open-conversation", Some(target_type.as_ref()));
    open_conversation.connect_activate(glib::clone!(
        #[weak]
        ui,
        move |_, target| {
            if let Some((chat, topic)) = target.and_then(glib::Variant::get::<(i64, i32)>)
                && topic >= 0
            {
                ui.open_notified_conversation(Conversation {
                    chat,
                    topic: (topic > 0).then_some(topic),
                });
            }
        }
    ));
    window.add_action(&open_conversation);

    window.connect_close_request({
        let ui = Rc::clone(&ui);
        let runtime = RefCell::new(Some(runtime));
        move |_| {
            if ui.logging_out.get() {
                return glib::Propagation::Stop;
            }
            if ui.end_call_before_close() {
                return glib::Propagation::Stop;
            }
            #[cfg(windows)]
            ui.accounts.alerts.remove(&ui.account);
            ui.call_bar.shutdown();
            if let Some(app) = ui.window.upgrade().and_then(|window| window.application()) {
                for id in ui.notified_messages.borrow().keys() {
                    ui.withdraw_alert(&app, *id);
                }
            }
            if let Some(viewer) = ui.media_viewer.upgrade() {
                viewer.close();
            }
            if let Some(dialog) = ui.export_dialog.upgrade() {
                dialog.force_close();
            }
            if let Some(dialog) = ui
                .sender_moderation_dialog
                .upgrade()
                .filter(|dialog| dialog.root().is_some())
            {
                dialog.force_close();
            }
            if let Some(dialog) = ui.bot_contact_dialog.upgrade() {
                dialog.force_close();
            }
            ui.bot_contact_prepare.take();
            ui.cancel_bot_password();
            ui.bot_contact_attempts.borrow_mut().clear();
            ui.stop_audio();
            ui.upload_preparations.borrow_mut().clear();
            ui.uploads.borrow_mut().clear();
            ui.cancel_poll_deadline();
            ui.cancel_visible_read();
            ui.history_request.take();
            ui.bot_requests.borrow_mut().clear();
            ui.bot_menu_request.take();
            ui.bot_reply_request.take();
            ui.bot_send_requests.borrow_mut().clear();
            ui.window.set(None);
            if let Some(cancel) = ui.qr_cancel.take() {
                cancel.send_replace(true);
            }
            stop.send_replace(true);
            ui.client.take();
            if let Some(runtime) = runtime.take() {
                ui.accounts.close(
                    ui.account.clone(),
                    runtime,
                    ui.session_removal.take(),
                    ui.listener_finished.take(),
                );
            }
            glib::Propagation::Proceed
        }
    });
    #[cfg(windows)]
    if !demo && !cfg!(test) {
        crate::windows_session::remember(&window, &ui.account);
    } else {
        crate::windows_session::frame(&window);
    }
    window.present();
    if demo {
        ui.start_demo();
    } else {
        ui.connect();
    }
    (window, ui)
}

impl Ui {
    fn job<T, F, C>(self: &Rc<Self>, future: F, complete: C)
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
        C: FnOnce(&Rc<Self>, Result<T>) + 'static,
    {
        let task = self.runtime.spawn(future);
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = task
                .await
                .map_err(anyhow::Error::from)
                .and_then(|result| result);
            if let Some(ui) = weak.upgrade()
                && ui.window.upgrade().is_some()
            {
                complete(&ui, result);
            }
        });
    }

    fn connect(self: &Rc<Self>) {
        self.root.set_visible_child_name("login");
        self.set_login_busy(true);
        self.connect_retry.set_visible(false);
        self.login_entry.set_visible(false);
        self.login_password.set_visible(false);
        self.login_submit.set_visible(false);
        let Account::Saved(profile) = &self.account else {
            self.login_status.set_text(&self.accounts.startup_hint());
            return;
        };
        let hash = self.api_hash_input.text();
        if !hash.is_empty() {
            if let Err(error) = crate::accounts::validate_hash(&hash) {
                self.login_status.set_text(&error.to_string());
                self.connect_retry.set_visible(true);
                self.api_hash_input.grab_focus();
                return;
            }
            self.api_hash.replace(Some(hash.to_string()));
            self.api_hash_input.set_text("");
        }
        self.api_hash_input.set_visible(false);
        self.login_status.set_text("Подключение…");
        self.job(
            Telegram::connect(profile.clone(), self.api_hash.borrow().clone()),
            |ui, result| match result {
                Ok((client, step)) => {
                    ui.unread_overrides.borrow_mut().clear();
                    ui.reading_chats.borrow_mut().clear();
                    ui.client.replace(Some(client));
                    if step == LoginStep::Phone {
                        ui.start_qr_login();
                    } else {
                        ui.show_step(step);
                    }
                }
                Err(error) => {
                    ui.login_status
                        .set_text(&format!("Не удалось подключиться. {error}"));
                    ui.connect_retry.set_visible(true);
                    if ui.api_hash.borrow().is_none() {
                        ui.api_hash_input.set_visible(true);
                        ui.api_hash_input.grab_focus();
                    } else {
                        ui.connect_retry.grab_focus();
                    }
                }
            },
        );
    }

    fn set_login_busy(&self, busy: bool) {
        self.login_entry.set_sensitive(!busy);
        self.login_password.set_sensitive(!busy);
        self.login_submit.set_sensitive(!busy);
        self.login_reset.set_sensitive(!busy);
        self.login_qr.set_sensitive(!busy);
    }

    fn hide_qr(&self) {
        self.qr_visible.set(false);
        self.login_phone.set_visible(false);
        self.login_qr_retry.set_visible(false);
        self.login_qr_image.set_visible(false);
        self.login_qr_image
            .set_paintable(None::<&gtk::gdk::Paintable>);
    }

    fn start_qr_login(self: &Rc<Self>) {
        if self.qr_cancel.borrow().is_some() || self.is_demo.get() {
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        self.set_login_busy(true);
        self.login_entry.set_visible(false);
        self.login_password.set_visible(false);
        self.login_submit.set_visible(false);
        self.login_reset.set_visible(false);
        self.login_qr.set_visible(false);
        self.login_phone.set_visible(true);
        self.login_qr_retry.set_visible(false);
        self.login_title.set_text("Вход по QR-коду");
        self.login_status.set_text("Получаем QR-код…");
        self.qr_visible.set(true);
        let (cancel, cancelled) = watch::channel(false);
        self.qr_cancel.replace(Some(cancel));
        let (tokens, mut new_tokens) = tokio::sync::mpsc::channel::<Vec<u8>>(1);
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            while let Some(token) = new_tokens.recv().await {
                let Some(ui) = weak.upgrade().filter(|ui| ui.qr_visible.get()) else { break };
                match crate::qr_login::texture(&token) {
                    Ok(image) => {
                        ui.login_qr_image.set_paintable(Some(&image));
                        ui.login_qr_image.set_visible(true);
                        ui.login_status.set_text("Откройте Telegram на телефоне, затем «Настройки» → «Устройства» → «Подключить устройство» и отсканируйте код.");
                    }
                    Err(error) => ui.login_status.set_text(&error.to_string()),
                }
            }
        });
        let except_ids = self.accounts.signed_in_ids(&self.account);
        self.job(
            async move { client.login_by_qr(except_ids, cancelled, tokens).await },
            |ui, result| {
                ui.qr_cancel.take();
                if ui.is_demo.get() {
                    return;
                }
                match result {
                    Ok(step) => ui.show_step(step),
                    Err(error) if ui.qr_visible.get() => {
                        ui.login_qr_image.set_visible(false);
                        ui.login_qr_image
                            .set_paintable(None::<&gtk::gdk::Paintable>);
                        ui.login_status
                            .set_text(&format!("Не удалось выполнить вход по QR-коду. {error}"));
                        ui.login_qr_retry.set_visible(true);
                    }
                    Err(_) => ui.show_step(LoginStep::Phone),
                }
            },
        );
    }

    fn return_to_phone(self: &Rc<Self>) {
        self.hide_qr();
        if let Some(cancel) = self.qr_cancel.borrow().as_ref() {
            self.login_status
                .set_text("Переключаемся на вход по номеру…");
            cancel.send_replace(true);
        } else {
            self.show_step(LoginStep::Phone);
        }
    }

    fn show_step(self: &Rc<Self>, step: LoginStep) {
        if step != LoginStep::Authorized {
            self.cancel_bot_password();
        }
        self.hide_qr();
        self.login_step.set(step);
        if step != LoginStep::Authorized
            && let Some(dialog) = self
                .sender_moderation_dialog
                .upgrade()
                .filter(|dialog| dialog.root().is_some())
        {
            dialog.force_close();
        }
        self.login_entry
            .set_visible(matches!(step, LoginStep::Phone | LoginStep::Code));
        self.login_password.set_visible(step == LoginStep::Password);
        self.login_submit.set_visible(step != LoginStep::Authorized);
        self.login_entry.set_text("");
        self.login_password.set_text("");
        self.login_qr.set_visible(step == LoginStep::Phone);
        self.set_login_busy(false);
        self.login_reset
            .set_visible(matches!(step, LoginStep::Code | LoginStep::Password));
        let (title, status, placeholder) = match step {
            LoginStep::Phone => (
                "Вход в Telegram",
                "Введите номер телефона своего аккаунта.",
                "+380…",
            ),
            LoginStep::Code => (
                "Код подтверждения",
                "Введите код, который прислал Telegram.",
                "Код",
            ),
            LoginStep::Password => (
                "Облачный пароль",
                "Введите пароль двухэтапной аутентификации.",
                "Пароль",
            ),
            LoginStep::Authorized => {
                self.start_client();
                return;
            }
        };
        self.login_title.set_text(title);
        self.login_status.set_text(status);
        if step == LoginStep::Password {
            self.login_password.set_placeholder_text(Some(placeholder));
            self.login_password.grab_focus();
        } else {
            self.login_entry
                .set_input_purpose(if step == LoginStep::Phone {
                    gtk::InputPurpose::Phone
                } else {
                    gtk::InputPurpose::Digits
                });
            self.login_entry.set_placeholder_text(Some(placeholder));
            self.login_entry.grab_focus();
        }
    }

    fn submit_login(self: &Rc<Self>) {
        if !self.login_submit.is_sensitive() {
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        let value = if self.login_step.get() == LoginStep::Password {
            self.login_password.text().to_string()
        } else {
            self.login_entry.text().trim().to_owned()
        };
        if value.is_empty() {
            return;
        }
        self.set_login_busy(true);
        self.login_status.set_text("Проверка…");
        self.job(
            async move {
                let result = client.login(&value).await;
                Ok((result, client.login_step().await))
            },
            |ui, result| {
                if ui.is_demo.get() {
                    return;
                }
                match result {
                    Ok((Ok(step), _)) => ui.show_step(step),
                    Ok((Err(error), step)) => {
                        ui.show_step(step);
                        ui.login_status.set_text(&error.to_string());
                    }
                    Err(error) => {
                        ui.login_entry.set_text("");
                        ui.login_password.set_text("");
                        ui.login_status.set_text(&error.to_string());
                        ui.set_login_busy(false);
                    }
                }
            },
        );
    }

    fn restart_login(self: &Rc<Self>) {
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        self.set_login_busy(true);
        self.job(
            async move {
                client.restart_login().await;
                Ok(())
            },
            |ui, _| {
                if !ui.is_demo.get() {
                    ui.show_step(LoginStep::Phone);
                }
            },
        );
    }

    fn start_demo(self: &Rc<Self>) {
        self.cancel_visible_read();
        self.read_receipts.borrow_mut().clear();
        self.is_demo.set(true);
        if let Some(quiz) = demo::sample_quiz().quiz {
            self.demo_quizzes
                .borrow_mut()
                .insert(i64::from(demo::SAMPLE_QUIZ_ID), quiz);
        }
        self.unread_overrides.borrow_mut().clear();
        self.reading_chats.borrow_mut().clear();
        self.client.replace(None);
        self.root.set_visible_child_name("chats");
        self.chats.replace(demo::chats());
        self.set_folders(demo::folders());
        if !self.split.is_collapsed() {
            self.select_chat(1);
        }
    }

    fn start_client(self: &Rc<Self>) {
        self.received_cursor.set(0);
        self.missing_dialog.set(None);
        self.cancel_visible_read();
        self.read_receipts.borrow_mut().clear();
        self.root.set_visible_child_name("chats");
        self.refresh_chats();
        self.refresh_folders();
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        let packs = client.clone();
        let mut stop = self.stop.clone();
        self.runtime.spawn(async move {
            tokio::select! {
                _ = stop.changed() => {},
                _ = packs.maintain_sticker_index() => {}
            }
        });
        let identity_client = client.clone();
        self.job(
            async move {
                tokio::time::timeout(Duration::from_secs(12), identity_client.own_profile()).await?
            },
            |ui, result| {
                if let Ok(profile) = result {
                    ui.remember_own_profile(&profile);
                }
            },
        );
        let changes = client.changes();
        let options_client = client.clone();
        self.job(
            async move { Ok(options_client.poll_answer_limits().await) },
            |ui, result| {
                if let Ok(limits) = result {
                    ui.poll_answer_limits.set(limits);
                }
            },
        );
        let mut answers = client.poll_answer_changes();
        let mut answer_stop = self.stop.clone();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            loop {
                let change = tokio::select! {
                    _ = answer_stop.changed() => break,
                    change = answers.recv() => change,
                };
                let Some(ui) = weak.upgrade() else { break };
                match change {
                    Ok((chat, id)) => ui.refresh_open_poll(chat, id),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        ui.refresh_visible_open_polls();
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        let stop = self.stop.clone();
        let (allowed, mut desktop_messages) = tokio::sync::mpsc::channel(32);
        // Preserve order within each chat without letting one slow mute
        // lookup stall notifications for all other chats.
        let incoming = std::array::from_fn(|_| {
            let (sender, mut messages) = tokio::sync::mpsc::channel(32);
            let allowed = allowed.clone();
            let notification_client = client.clone();
            self.runtime.spawn(async move {
                let mut filter = crate::telegram::NotificationFilter::default();
                while let Some(message) = messages.recv().await {
                    let result = tokio::time::timeout(
                        Duration::from_secs(5),
                        notification_client.desktop_notification(&mut filter, message),
                    )
                    .await;
                    if let Ok(Ok(Some(message))) = result
                        && allowed.send(message).await.is_err()
                    {
                        break;
                    }
                }
            });
            sender
        });
        drop(allowed);
        let (finish, finished) = oneshot::channel();
        self.listener_finished.replace(Some(finished));
        let listener = client.clone();
        self.job(
            async move {
                let result = listener.listen(stop, incoming).await;
                let _ = finish.send(());
                result
            },
            |ui, result| {
                if result.is_err() && !ui.logging_out.get() {
                    ui.toast("Обновления Telegram остановлены. Откройте аккаунт заново, чтобы проверить сессию.");
                }
            },
        );
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            while let Some(message) = desktop_messages.recv().await {
                let Some(ui) = weak.upgrade() else { break };
                if !ui.conversation_in_foreground(ui.notification_target(&message))
                    || !ui.follow_live_history()
                {
                    ui.notify_message(&message);
                }
            }
        });

        let (notify, mut notifications) = tokio::sync::mpsc::channel(1);
        self.runtime
            .spawn(update_delivery::forward(changes, self.stop.clone(), notify));

        let weak = Rc::downgrade(self);
        let source_client = Arc::downgrade(&client);
        glib::MainContext::default().spawn_local(async move {
            let mut previous = UpdateStatus::default();
            while let Some(status) = notifications.recv().await {
                let Some(ui) = weak.upgrade() else { break };
                let Some(client) = ui.client.borrow().clone() else {
                    break;
                };
                if !source_client
                    .upgrade()
                    .is_some_and(|source| Arc::ptr_eq(&source, &client))
                {
                    break;
                }
                if status.reconnecting && !previous.reconnecting {
                    ui.toast("Восстанавливаем связь с Telegram…");
                }
                if status.events_revision != previous.events_revision {
                    ui.refresh_received_history();
                }
                if status.revision != previous.revision {
                    ui.refresh_chats();
                    if (!ui.split.is_collapsed() || ui.split.shows_content())
                        && ui.selection.get().is_some_and(|chat| {
                            !ui.loaded.get()
                                || ui.history_revision.get() != client.history_revision(chat)
                        })
                    {
                        ui.load_history(None);
                    }
                }
                if status.folders_revision != previous.folders_revision {
                    ui.refresh_folders();
                }
                ui.refresh_bot_controls(previous, status);
                previous = status;
            }
        });
    }

    fn chat_in_foreground(&self, id: i64) -> bool {
        self.window
            .upgrade()
            .is_some_and(|window| window.is_active())
            && self.selection.get() == Some(id)
            && (!self.split.is_collapsed() || self.split.shows_content())
    }

    fn notify_message(self: &Rc<Self>, message: &IncomingMessage) {
        let target = self.notification_target(message);
        let muted = |id| {
            self.muting_chats.borrow().contains(&id)
                || self
                    .chats
                    .borrow()
                    .iter()
                    .any(|chat| chat.id == id && chat.muted)
        };
        // Topic settings were checked by the backend; an explicit unmute may
        // override a muted parent chat. Pending local chat actions still win.
        if self.muting_chats.borrow().contains(&message.chat)
            || (message.topic.is_none() && muted(message.chat))
            || message.origin_channel.is_some_and(muted)
        {
            return;
        }
        #[cfg(not(windows))]
        let Some(app) = self.window.upgrade().and_then(|w| w.application()) else {
            return;
        };
        let title = format!(
            "{} · {}",
            message.title,
            self.accounts.display_name(&self.account)
        );
        #[cfg(not(windows))]
        let notification = {
            let notification = gtk::gio::Notification::new(&title);
            notification.set_body(Some("Новое сообщение"));
            notification.set_default_action_and_target_value(
                "app.open-account-conversation",
                Some(&(self.account.key(), target.chat, target.topic.unwrap_or(0)).to_variant()),
            );
            notification
        };
        let mut notified = self.notified_messages.borrow_mut();
        if notified
            .get(&target)
            .is_some_and(|id| *id >= message.message)
        {
            return;
        }
        notified.insert(target, message.message);
        drop(notified);
        #[cfg(windows)]
        if let Some(window) = self.window.upgrade() {
            let context = if message.content.sender == message.title {
                self.accounts.display_name(&self.account)
            } else {
                title
            };
            if let Some(actions) = self.accounts.alerts.notify(
                &window,
                self.notification_id(target),
                &context,
                (target.chat, target.topic.unwrap_or(0)),
                &message.content,
            ) {
                if let Some(photo) = message.content.avatar {
                    self.load_avatar(&actions.avatar, ChatImage::Avatar(photo));
                }
                self.bind_notice(
                    &actions,
                    target,
                    message.message,
                    format!("{} · {}", message.content.sender, context),
                );
            }
        }
        #[cfg(not(windows))]
        app.send_notification(Some(&self.notification_id(target)), &notification);
    }

    fn notification_target(&self, message: &IncomingMessage) -> Conversation {
        Conversation {
            chat: message.chat,
            topic: message.topic.or_else(|| {
                self.chat_view(message.chat)
                    .is_some_and(|chat| chat.forum)
                    .then_some(GENERAL_TOPIC)
            }),
        }
    }

    fn conversation_in_foreground(&self, target: Conversation) -> bool {
        self.chat_in_foreground(target.chat) && self.conversation() == Some(target)
    }

    fn notification_id(&self, target: Conversation) -> String {
        let base = format!("account-{}-chat-{}", self.account.key(), target.chat);
        target
            .topic
            .map_or_else(|| base.clone(), |topic| format!("{base}-topic-{topic}"))
    }

    fn withdraw_alert(&self, _app: &gtk::Application, target: Conversation) {
        #[cfg(windows)]
        self.accounts.alerts.withdraw(&self.notification_id(target));
        #[cfg(not(windows))]
        _app.withdraw_notification(&self.notification_id(target));
    }

    fn withdraw_conversation_notification(&self, target: Conversation) {
        if self.notified_messages.borrow().contains_key(&target)
            && let Some(app) = self
                .window
                .upgrade()
                .and_then(|window| window.application())
        {
            self.withdraw_alert(&app, target);
        }
    }

    fn withdraw_chat_notification(&self, chat: i64) {
        if let Some(app) = self
            .window
            .upgrade()
            .and_then(|window| window.application())
        {
            for &target in self
                .notified_messages
                .borrow()
                .keys()
                .filter(|target| target.chat == chat)
            {
                self.withdraw_alert(&app, target);
            }
        }
    }

    fn open_notified_chat(self: &Rc<Self>, id: i64) {
        self.open_notified_conversation(id.into());
    }

    fn open_notified_conversation(self: &Rc<Self>, target: Conversation) {
        if self.logging_out.get() {
            return;
        }
        self.begin_media_preview();
        if let Some(window) = self.window.upgrade() {
            window.present();
        }
        self.withdraw_conversation_notification(target);
        if let Some(chat) = self.chat_view(target.chat) {
            if chat.forum
                && let Some(topic) = target.topic
            {
                self.open_forum_conversation(target.chat, Some(topic), None);
            } else {
                self.show_chat(target.chat, None);
            }
        } else {
            self.notification_chat.set(Some(target));
            if self.login_step.get() == LoginStep::Authorized {
                self.refresh_chats();
            }
        }
    }

    #[cfg(windows)]
    fn refresh_badge_snapshot(self: &Rc<Self>) {
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        if self.chats.borrow().len() < Telegram::CHAT_LIMIT || self.badge_refresh.replace(true) {
            return;
        }
        let source = Arc::downgrade(&client);
        self.job(
            async move { client.unread_snapshot().await },
            move |ui, result| {
                if !ui
                    .client
                    .borrow()
                    .as_ref()
                    .is_some_and(|active| source.ptr_eq(&Arc::downgrade(active)))
                {
                    ui.badge_refresh.set(false);
                    return;
                }
                if let Ok(counts) = result
                    && let Some(w) = ui.window.upgrade()
                {
                    ui.accounts.alerts.snapshot(&ui.account, counts);
                    ui.accounts
                        .alerts
                        .update(&ui.account, &w, &ui.chats.borrow());
                }
                glib::timeout_add_local_once(
                    Duration::from_secs(120),
                    glib::clone!(
                        #[weak]
                        ui,
                        move || {
                            ui.badge_refresh.set(false);
                            ui.refresh_badge_snapshot();
                        }
                    ),
                );
            },
        );
    }

    fn refresh_chats(self: &Rc<Self>) {
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        if self.chat_refresh.replace(true) {
            self.chat_refresh_pending.set(true);
            return;
        }
        let revision = self.chat_settings_revision.get();
        let cursor = self.received_cursor.get();
        let owner = Arc::downgrade(&client);
        let before = self.dialog_heads();
        self.job(async move { client.chats().await }, move |ui, result| {
            ui.chat_refresh.set(false);
            if !ui
                .client
                .borrow()
                .as_ref()
                .is_some_and(|active| owner.ptr_eq(&Arc::downgrade(active)))
            {
                if ui.chat_refresh_pending.replace(false) {
                    ui.refresh_chats();
                }
                return;
            }
            if revision != ui.chat_settings_revision.get() {
                ui.chat_refresh_pending.set(true);
            } else {
                match result {
                    Ok(mut chats) => {
                        // A compact preview request can finish ahead of this full pass.
                        live_dialogs::preserve_new_heads(&before, &ui.chats.borrow(), &mut chats);
                        // A dialogs request may finish after a newer live preview.
                        if let Some(batch) = ui.received_since(0, cursor) {
                            ui.project_dialog_updates(&mut chats, &batch);
                        } else if ui.received_cursor.get() != cursor {
                            ui.refresh_chats();
                            return;
                        }
                        let previous = ui.selection.get().and_then(|id| ui.chat_view(id));
                        // A dialogs RPC can predate a live notification. A stale
                        // zero count alone cannot acknowledge a newer message.
                        for (&target, &message) in ui.notified_messages.borrow().iter() {
                            if let Some(chat) = chats.iter().find(|c| c.id == target.chat)
                                && (target.topic.is_none() && chat.muted
                                    || chat.unread == 0 && chat.last_message_id >= message)
                            {
                                ui.withdraw_conversation_notification(target);
                            }
                        }
                        let old_chats = ui.chats.replace(chats);
                        if let Some(deadline) = ui.dialog_check.get() {
                            ui.dialog_check
                                .set(Some(deadline.max(Instant::now() + Duration::from_secs(2))));
                        }
                        #[cfg(windows)]
                        ui.refresh_badge_snapshot();
                        if let Some(id) = ui.selection.get()
                            && let Some(chat) = ui.chat_view(id)
                        {
                            if previous.as_ref().is_some_and(|old| {
                                old.read_outbox_max_id != chat.read_outbox_max_id
                            }) {
                                ui.update_receipts(chat.read_outbox_max_id);
                            }
                            let previous_slow_mode =
                                previous.as_ref().is_some_and(|old| old.slow_mode_enabled);
                            if !chat.slow_mode_enabled && previous_slow_mode {
                                ui.slow_mode_requests.borrow_mut().remove(&id);
                                ui.set_slow_mode_wait(id, Duration::ZERO);
                            }
                            if previous.is_some_and(|old| old.forum != chat.forum) {
                                ui.reload_forum_view(chat);
                            } else {
                                ui.set_chat_writability(chat.can_write);
                                ui.reconcile_dialog_tail(&chat);
                                if chat.slow_mode_enabled && !previous_slow_mode {
                                    ui.refresh_slow_mode(chat.id);
                                }
                            }
                        }
                        ui.render_chat_changes(Some(&old_chats));
                        if let Some(target) = ui.notification_chat.take() {
                            if ui.chat_view(target.chat).is_some() {
                                ui.open_notified_conversation(target);
                            } else if ui.chat_refresh_pending.get() {
                                ui.notification_chat.set(Some(target));
                            } else {
                                ui.toast("Чат из уведомления недоступен");
                            }
                        }
                    }
                    Err(error) => ui.toast(&format!("Не удалось загрузить чаты. {error}")),
                }
            }
            if ui.chat_refresh_pending.replace(false) {
                ui.refresh_chats();
            }
        });
    }

    fn refresh_folders(self: &Rc<Self>) {
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        let request = self.folders_generation.get().wrapping_add(1);
        self.folders_generation.set(request);
        self.job(async move { client.folders().await }, move |ui, result| {
            if request != ui.folders_generation.get() {
                return;
            }
            match result {
                Ok(folders) => ui.set_folders(folders),
                Err(error) => ui.toast(&format!("Не удалось загрузить папки. {error}")),
            }
        });
    }

    fn set_folders(self: &Rc<Self>, folders: Vec<ChatFolder>) {
        let current_id = self.selected_folder().map(|folder| folder.id);
        let names = gtk::StringList::new(&["Все чаты"]);
        let mut selection = 0;
        for (index, folder) in folders.iter().enumerate() {
            names.append(&folder.title);
            if current_id == Some(folder.id) {
                selection = index as u32 + 1;
            }
        }
        self.updating_folders.set(true);
        self.folder_picker.set_model(Some(&names));
        self.folder_picker.set_selected(selection);
        self.folder_picker.set_visible(!folders.is_empty());
        self.folders.replace(folders);
        self.updating_folders.set(false);
        self.render_chats();
    }

    fn selected_folder(&self) -> Option<ChatFolder> {
        let index = self.folder_picker.selected().checked_sub(1)? as usize;
        self.folders.borrow().get(index).cloned()
    }

    fn render_chats(self: &Rc<Self>) {
        self.render_chat_changes(None);
    }

    fn render_chat_changes(self: &Rc<Self>, prior: Option<&[Chat]>) {
        #[cfg(windows)]
        if let Some(w) = self.window.upgrade() {
            self.accounts
                .alerts
                .update(&self.account, &w, &self.chats.borrow());
        }
        self.update_archive_button();
        self.update_mute_button();
        let focused = self
            .list
            .root()
            .and_then(|root| gtk::prelude::RootExt::focus(&root))
            .and_then(|widget| widget.ancestor(gtk::ListBoxRow::static_type()))
            .filter(|row| row.parent().is_some_and(|parent| parent == self.list))
            .and_then(|row| row.widget_name().parse().ok());
        let query = self.filter.text().trim().to_lowercase();
        let archive = self.archive.is_active();
        let folder = (!archive).then(|| self.selected_folder()).flatten();
        let chats = self.chats.borrow();
        let mut visible = chats
            .iter()
            .filter(|chat| {
                let in_list = folder
                    .as_ref()
                    .map_or(chat.archived == archive, |folder| folder.contains(chat));
                in_list && chat.title.to_lowercase().contains(&query)
            })
            .collect::<Vec<_>>();
        order_chats(&mut visible, folder.as_ref());
        let old: HashMap<_, _> = prior
            .unwrap_or_default()
            .iter()
            .map(|chat| (chat.id, chat))
            .collect();
        let keep: std::collections::HashSet<_> = visible
            .iter()
            .filter(|chat| old.get(&chat.id).copied() == Some(**chat))
            .map(|chat| chat.id)
            .collect();
        let mut child = self.list.first_child();
        while let Some(row) = child {
            child = row.next_sibling();
            if !row
                .widget_name()
                .parse::<i64>()
                .is_ok_and(|id| keep.contains(&id))
            {
                self.list.remove(&row);
            }
        }
        for (index, chat) in visible.into_iter().enumerate() {
            if let Some(row) = self.list.row_at_index(index as i32)
                && row.widget_name().as_str() == chat.id.to_string()
            {
                continue;
            }
            if keep.contains(&chat.id)
                && let Some(row) = (index as i32 + 1..)
                    .map_while(|i| self.list.row_at_index(i))
                    .find(|row| row.widget_name().as_str() == chat.id.to_string())
            {
                self.list.remove(&row);
                self.list.insert(&row, index as i32);
                if self.selection.get() == Some(chat.id) {
                    self.list.select_row(Some(&row));
                }
                continue;
            }
            let row = gtk::ListBoxRow::new();
            row.set_widget_name(&chat.id.to_string());
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            line.add_css_class("chat-row");
            let avatar = adw::Avatar::new(38, Some(&chat.title), true);
            if chat.saved_messages {
                avatar.set_icon_name(Some("user-bookmarks-symbolic"));
                avatar.set_show_initials(false);
            } else if let Some(photo) = chat.avatar {
                self.load_avatar(&avatar, ChatImage::Avatar(photo));
            }
            line.append(&avatar);
            let description = gtk::Box::new(gtk::Orientation::Vertical, 3);
            description.set_hexpand(true);
            description.set_valign(gtk::Align::Center);
            let title = label(&chat.title, "heading");
            title.set_ellipsize(gtk::pango::EllipsizeMode::End);
            let preview_text = chat.preview_sender.as_ref().map_or_else(
                || chat.preview.clone(),
                |sender| format!("{sender}: {}", chat.preview),
            );
            let preview = label(&preview_text, "chat-preview");
            preview.add_css_class("dim-label");
            preview.set_single_line_mode(true);
            preview.set_ellipsize(gtk::pango::EllipsizeMode::End);
            let title_line = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            title.set_hexpand(true);
            title_line.append(&title);
            if let Some(read) = chat.preview_receipt() {
                let mark = label("", "receipt");
                mark.set_widget_name(&format!("chat-receipt-{}", chat.id));
                Self::set_receipt(&mark, read);
                title_line.append(&mark);
            }
            if chat.last_activity > 0
                && let Ok(stamp) = glib::DateTime::from_unix_local(chat.last_activity)
                && let Ok(clock) = stamp.format("%H:%M")
            {
                let time = label(&clock, "message-time");
                time.add_css_class("dim-label");
                time.add_css_class("caption");
                if let Ok(date) = stamp.format("%d.%m.%Y %H:%M") {
                    time.set_tooltip_text(Some(&date));
                }
                title_line.append(&time);
            }
            if folder
                .as_ref()
                .map_or(chat.pinned, |folder| folder.pinned.contains(&chat.id))
            {
                let pin = gtk::Image::from_icon_name("view-pin-symbolic");
                pin.set_pixel_size(12);
                pin.add_css_class("dim-label");
                pin.set_tooltip_text(Some("Закреплённый чат"));
                pin.update_property(&[gtk::accessible::Property::Label("Закреплённый чат")]);
                title_line.append(&pin);
            }
            if chat.muted {
                let muted = gtk::Image::from_icon_name("notifications-disabled-symbolic");
                muted.set_pixel_size(12);
                muted.add_css_class("dim-label");
                muted.set_tooltip_text(Some("Уведомления выключены"));
                title_line.append(&muted);
            }
            description.append(&title_line);
            let preview_line = gtk::Box::new(gtk::Orientation::Horizontal, 5);
            if let Some(image) = chat.preview_image {
                let thumbnail = gtk::Overlay::new();
                thumbnail.set_size_request(18, 18);
                thumbnail.set_valign(gtk::Align::Center);
                thumbnail.set_overflow(gtk::Overflow::Hidden);
                thumbnail.set_visible(false);
                let picture = gtk::Picture::builder()
                    .content_fit(gtk::ContentFit::Cover)
                    .can_shrink(true)
                    .alternative_text("Миниатюра вложения")
                    .build();
                picture.update_property(&[gtk::accessible::Property::Label("Миниатюра вложения")]);
                thumbnail.add_overlay(&picture);
                self.load_chat_image(
                    image,
                    glib::clone!(
                        #[weak]
                        thumbnail,
                        #[weak]
                        picture,
                        move |texture: &gtk::gdk::Texture| {
                            picture.set_paintable(Some(texture));
                            thumbnail.set_visible(true);
                        }
                    ),
                );
                preview_line.append(&thumbnail);
            }
            preview_line.append(&preview);
            description.append(&preview_line);
            line.append(&description);
            if chat.is_unread() {
                row.add_css_class("has-unread");
                let value = if chat.unread > 0 {
                    chat.unread.to_string()
                } else {
                    "●".into()
                };
                let unread = label(&value, "unread-count");
                unread.update_property(&[gtk::accessible::Property::Label(if chat.unread > 0 {
                    "Непрочитанные сообщения"
                } else {
                    "Отмечен непрочитанным"
                })]);
                unread.set_valign(gtk::Align::Center);
                line.append(&unread);
            }
            row.set_child(Some(&line));
            self.connect_chat_menu(&row, chat.id);
            self.list.insert(&row, index as i32);
            if self.selection.get() == Some(chat.id) {
                self.list.select_row(Some(&row));
            }
        }
        if let Some(id) = focused {
            self.focus_chat_row(id);
        }
    }

    fn select_chat(self: &Rc<Self>, id: i64) {
        self.show_chat(id, None);
    }

    fn connect_chat_menu(self: &Rc<Self>, row: &gtk::ListBoxRow, id: i64) {
        let click = gtk::GestureClick::new();
        click.set_button(gtk::gdk::BUTTON_SECONDARY);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        click.connect_pressed(|gesture, _, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
        });
        click.connect_released(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            #[weak]
            row,
            move |_, _, x, y| ui.open_chat_menu(&row, id, x, y)
        ));
        row.add_controller(click);
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            #[weak]
            row,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, modifiers| {
                if key == gtk::gdk::Key::Menu
                    || (key == gtk::gdk::Key::F10
                        && modifiers.contains(gtk::gdk::ModifierType::SHIFT_MASK))
                {
                    ui.open_chat_menu(
                        &row,
                        id,
                        f64::from(row.width()) / 2.0,
                        f64::from(row.height()) / 2.0,
                    );
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
        ));
        row.add_controller(keys);
    }

    fn focus_chat_row(&self, id: i64) {
        let mut index = 0;
        while let Some(row) = self.list.row_at_index(index) {
            if row.widget_name() == id.to_string() {
                row.grab_focus();
                break;
            }
            index += 1;
        }
    }

    fn open_chat_menu(self: &Rc<Self>, row: &gtk::ListBoxRow, id: i64, x: f64, y: f64) {
        let folder = (!self.archive.is_active())
            .then(|| self.selected_folder())
            .flatten();
        let Some((pinned, unread, through)) = self
            .chats
            .borrow()
            .iter()
            .find(|chat| chat.id == id)
            .map(|chat| {
                (
                    folder
                        .as_ref()
                        .map_or(chat.pinned, |folder| folder.pinned.contains(&id)),
                    chat.is_unread(),
                    chat.last_message_id,
                )
            })
        else {
            return;
        };
        let Some(parent) = self.chat_menu.parent() else {
            return;
        };
        let Some(point) =
            row.compute_point(&parent, &gtk::graphene::Point::new(x as f32, y as f32))
        else {
            return;
        };
        let menu = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let profile = crate::action_menu::button("Открыть профиль", "avatar-default-symbolic");
        profile.connect_clicked(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            move |_| {
                ui.chat_menu.popdown();
                ui.open_profile_from_menu(id);
            }
        ));
        menu.append(&profile);
        self.append_chat_actions(&menu, &self.chat_menu, Some(id));
        menu.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let folder = folder.map(|folder| folder.id);
        let pin = crate::action_menu::button(
            if pinned {
                "Открепить"
            } else {
                "Закрепить"
            },
            "view-pin-symbolic",
        );
        pin.connect_clicked(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            move |_| {
                ui.restore_chat_focus.set(true);
                ui.chat_menu.popdown();
                ui.pin_chat(id, !pinned, folder);
            }
        ));
        menu.append(&pin);
        pin.set_sensitive(!self.pinning_chats.borrow().contains(&id));
        let read = crate::action_menu::button(
            if unread {
                "Отметить прочитанным"
            } else {
                "Отметить непрочитанным"
            },
            if unread {
                "mail-read-symbolic"
            } else {
                "mail-unread-symbolic"
            },
        );
        read.set_sensitive(!self.reading_chats.borrow().contains(&id));
        read.connect_clicked(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            move |_| {
                ui.restore_chat_focus.set(true);
                ui.chat_menu.popdown();
                ui.change_dialog_unread(id, !unread, through);
            }
        ));
        menu.append(&read);
        self.restore_chat_focus.set(false);
        self.menu_chat.set(Some(id));
        menu.add_css_class("action-list");
        self.chat_menu.set_child(Some(&menu));
        self.chat_menu
            .set_pointing_to(Some(&gtk::gdk::Rectangle::new(
                point.x() as i32,
                point.y() as i32,
                1,
                1,
            )));
        self.chat_menu.popup();
        profile.grab_focus();
    }

    fn pin_chat(self: &Rc<Self>, id: i64, pinned: bool, folder: Option<i32>) {
        if self.pinning_chats.borrow().contains(&id) {
            return;
        }
        if self.is_demo.get() {
            self.apply_chat_pin(id, pinned, folder);
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        self.pinning_chats.borrow_mut().insert(id);
        self.job(
            async move { client.set_chat_pinned(id, pinned, folder).await },
            move |ui, result| {
                ui.pinning_chats.borrow_mut().remove(&id);
                match result {
                    Ok(()) => {
                        ui.apply_chat_pin(id, pinned, folder);
                        ui.refresh_chats();
                        ui.refresh_folders();
                    }
                    Err(error) => {
                        ui.toast(&format!("Не удалось изменить закрепление чата. {error}"))
                    }
                }
            },
        );
    }

    fn apply_chat_pin(self: &Rc<Self>, id: i64, pinned: bool, folder: Option<i32>) {
        self.chat_settings_revision
            .set(self.chat_settings_revision.get().wrapping_add(1));
        if let Some(folder) = folder {
            if let Some(folder) = self
                .folders
                .borrow_mut()
                .iter_mut()
                .find(|item| item.id == folder)
            {
                folder.pinned.retain(|item| *item != id);
                if pinned {
                    folder.pinned.insert(0, id);
                }
            }
        } else {
            let mut chats = self.chats.borrow_mut();
            if let Some(index) = chats.iter().position(|chat| chat.id == id) {
                let mut chat = chats.remove(index);
                chat.pinned = pinned;
                chats.insert(0, chat);
            }
        }
        self.render_chats();
        self.toast(if pinned {
            "Чат закреплён"
        } else {
            "Чат откреплён"
        });
    }

    fn update_archive_button(&self) {
        let chats = self.chats.borrow();
        let chat = self.selection.get().and_then(|id| {
            chats
                .iter()
                .find(|chat| chat.id == id && !chat.saved_messages)
        });
        self.archive_chat.set_visible(chat.is_some());
        if let Some(chat) = chat {
            let title = if chat.archived {
                "Вернуть из архива"
            } else {
                "Переместить в архив"
            };
            self.archive_chat.set_tooltip_text(Some(title));
            self.archive_chat
                .update_property(&[gtk::accessible::Property::Label(title)]);
            self.archive_chat
                .set_sensitive(!self.moving_chats.borrow().contains(&chat.id));
        }
    }

    fn move_selected_chat(self: &Rc<Self>) {
        let Some(id) = self.selection.get() else {
            return;
        };
        let Some(archived) = self
            .chats
            .borrow()
            .iter()
            .find(|chat| chat.id == id && !chat.saved_messages)
            .map(|chat| !chat.archived)
        else {
            return;
        };
        if self.is_demo.get() {
            self.apply_archive(id, archived);
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        if !self.moving_chats.borrow_mut().insert(id) {
            return;
        }
        self.update_archive_button();
        self.job(
            async move { client.set_archived(id, archived).await },
            move |ui, result| {
                ui.moving_chats.borrow_mut().remove(&id);
                match result {
                    Ok(()) => {
                        ui.apply_archive(id, archived);
                        ui.refresh_chats();
                    }
                    Err(error) => {
                        ui.update_archive_button();
                        ui.toast(&format!("Не удалось переместить чат. {error}"));
                    }
                }
            },
        );
    }

    fn apply_archive(self: &Rc<Self>, id: i64, archived: bool) {
        self.chat_settings_revision
            .set(self.chat_settings_revision.get().wrapping_add(1));
        if let Some(chat) = self
            .chats
            .borrow_mut()
            .iter_mut()
            .find(|chat| chat.id == id)
        {
            chat.archived = archived;
            chat.pinned = false;
        }
        if self.selection.get() == Some(id) {
            self.archive.set_active(archived);
            self.split.set_show_content(true);
        }
        self.render_chats();
        self.toast(if archived {
            "Чат перемещён в архив"
        } else {
            "Чат возвращён из архива"
        });
    }

    fn update_mute_button(&self) {
        self.call_bar.dial.set_visible(self.call_target().is_some());
        let chats = self.chats.borrow();
        let chat = self.selection.get().and_then(|id| {
            chats
                .iter()
                .find(|chat| chat.id == id && !chat.saved_messages)
        });
        self.mute_chat.set_visible(chat.is_some());
        if let Some(chat) = chat {
            let (icon, title) = if chat.muted {
                ("notifications-disabled-symbolic", "Включить уведомления")
            } else {
                (
                    "preferences-system-notifications-symbolic",
                    "Выключить уведомления",
                )
            };
            self.mute_chat.set_icon_name(icon);
            self.mute_chat.set_tooltip_text(Some(title));
            self.mute_chat
                .update_property(&[gtk::accessible::Property::Label(title)]);
            self.mute_chat
                .set_sensitive(!self.muting_chats.borrow().contains(&chat.id));
        }
    }

    fn toggle_chat_notifications(self: &Rc<Self>) {
        let Some(id) = self.selection.get() else {
            return;
        };
        let Some(muted) = self
            .chats
            .borrow()
            .iter()
            .find(|chat| chat.id == id && !chat.saved_messages)
            .map(|chat| !chat.muted)
        else {
            return;
        };
        if self.is_demo.get() {
            self.apply_muted(id, muted);
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        if !self.muting_chats.borrow_mut().insert(id) {
            return;
        }
        self.update_mute_button();
        self.job(
            async move { client.set_muted(id, muted).await },
            move |ui, result| {
                ui.muting_chats.borrow_mut().remove(&id);
                match result {
                    Ok(()) => {
                        ui.apply_muted(id, muted);
                        ui.refresh_chats();
                    }
                    Err(error) => {
                        ui.update_mute_button();
                        ui.toast(&format!("Не удалось изменить уведомления. {error}"));
                    }
                }
            },
        );
    }

    fn apply_muted(self: &Rc<Self>, id: i64, muted: bool) {
        self.chat_settings_revision
            .set(self.chat_settings_revision.get().wrapping_add(1));
        if let Some(chat) = self
            .chats
            .borrow_mut()
            .iter_mut()
            .find(|chat| chat.id == id)
        {
            chat.muted = muted;
        }
        if muted {
            self.withdraw_chat_notification(id);
        }
        self.render_chats();
        self.toast(if muted {
            "Уведомления чата выключены"
        } else {
            "Уведомления чата включены"
        });
    }

    fn chat_dialog_open(&self) -> bool {
        // GTK's visible flag can remain set on a retained, unparented dialog.
        // Only a dialog still attached to a presentation root blocks a new one.
        [
            &self.message_search,
            &self.topic_picker,
            &self.profile_dialog,
            &self.export_dialog,
            &self.bot_contact_dialog,
            &self.bot_password_dialog,
            &self.sender_moderation_dialog,
            &self.own_profile_dialog,
            &self.poll_dialog,
            &self.poll_voters_dialog,
            &self.reaction_dialog,
            &self.stickers_dialog,
            &self.contacts_dialog,
            &self.create_chat_dialog,
            &self.devices_dialog,
            &self.privacy_dialog,
            &self.proxy_dialog,
            &self.blocked_dialog,
            &self.logout_dialog,
            &self.accounts_dialog,
        ]
        .iter()
        .any(|dialog| {
            dialog
                .upgrade()
                .is_some_and(|dialog| dialog.is_visible() && dialog.root().is_some())
        })
    }

    fn open_accounts(self: &Rc<Self>) {
        if self.chat_dialog_open() {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let dialog = self.accounts.chooser(&window, &self.account);
        dialog.connect_closed(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            move |_| ui.accounts_dialog.set(None)
        ));
        self.accounts_dialog.set(Some(&dialog));
    }

    fn confirm_logout(self: &Rc<Self>) {
        if self.logging_out.get() || self.chat_dialog_open() {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let demo = self.is_demo.get();
        let client = self.client.borrow().clone();
        if !demo && (client.is_none() || self.login_step.get() != LoginStep::Authorized) {
            return;
        }
        let confirm = adw::AlertDialog::builder()
            .heading("Выйти из аккаунта?")
            .body(if demo {
                "Деморежим закроется. Демонстрационные черновики будут удалены."
            } else {
                "Сеанс на этом устройстве завершится. Окно аккаунта закроется, локальная сессия и черновики будут удалены. При следующем входе понадобятся ключи приложения и код Telegram."
            })
            .close_response("cancel")
            .default_response("cancel")
            .build();
        confirm.add_response("cancel", "Отмена");
        confirm.add_response("logout", "Выйти");
        confirm.set_response_appearance("logout", adw::ResponseAppearance::Destructive);
        self.logout_dialog.set(Some(confirm.upcast_ref()));
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let response = confirm.choose_future(Some(&window)).await;
            let Some(ui) = weak.upgrade() else { return };
            ui.logout_dialog.set(None);
            if response != "logout" || ui.window.upgrade().is_none() {
                return;
            }
            if demo {
                window.close();
                return;
            }
            let Some(client) = client else { return };
            if ui.logging_out.replace(true) {
                return;
            }
            let spinner = gtk::Spinner::new();
            spinner.start();
            let progress = adw::AlertDialog::builder()
                .heading("Выходим из аккаунта…")
                .extra_child(&spinner)
                .can_close(false)
                .build();
            ui.logout_dialog.set(Some(progress.upcast_ref()));
            progress.present(Some(&window));
            ui.job(async move { client.logout().await }, move |ui, result| {
                ui.logging_out.set(false);
                progress.force_close();
                ui.logout_dialog.set(None);
                match result {
                    Ok(removal) => {
                        ui.session_removal.replace(Some(removal));
                        if let Some(window) = ui.window.upgrade() {
                            window.close();
                        }
                    }
                    Err(error) => {
                        let failure = adw::AlertDialog::builder()
                            .heading("Не удалось подтвердить выход")
                            .body(format!(
                                "{error}. Проверьте подключение и попробуйте снова."
                            ))
                            .build();
                        failure.add_response("close", "Закрыть");
                        failure.set_close_response("close");
                        failure.set_default_response(Some("close"));
                        failure.connect_closed(glib::clone!(
                            #[weak]
                            ui,
                            move |_| ui.logout_dialog.set(None)
                        ));
                        ui.logout_dialog.set(Some(failure.upcast_ref()));
                        failure.present(ui.window.upgrade().as_ref());
                    }
                }
            });
        });
    }

    fn open_proxy(self: &Rc<Self>) {
        if self.chat_dialog_open() {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let demo = self.is_demo.get().then(|| self.accounts.demo_proxy.clone());
        let dialog = crate::proxy_dialog::open(&window, demo);
        dialog.connect_closed(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            move |_| {
                ui.proxy_dialog.set(None);
                ui.focus_composer();
            }
        ));
        self.proxy_dialog.set(Some(&dialog));
    }

    fn open_privacy(self: &Rc<Self>) {
        if (!self.is_demo.get() && self.login_step.get() != LoginStep::Authorized)
            || self.chat_dialog_open()
        {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let demo_mode = self.is_demo.get();
        let client = self.client.borrow().clone();
        let load_client = client.clone();
        let demo_load = self.demo_privacy.clone();
        let demo_save = self.demo_privacy.clone();
        let dialog = crate::privacy::open(
            &window,
            crate::privacy::PrivacyContext {
                runtime: self.runtime.clone(),
                load: Box::new(move |key| {
                    let local = demo_mode
                        .then(|| demo_load.borrow().get(&key).cloned())
                        .flatten();
                    let client = load_client.clone();
                    Box::pin(async move {
                        if let Some(setting) = local {
                            return Ok(setting);
                        }
                        client
                            .context("Нет подключения к Telegram")?
                            .privacy_setting(key)
                            .await
                    })
                }),
                save: Box::new(move |key, baseline, audience| {
                    let local = demo_mode.then(|| {
                        use crate::model::PrivacyChange;
                        let mut settings = demo_save.borrow_mut();
                        let setting = settings.get_mut(&key).context("Правило отсутствует")?;
                        if *setting != baseline {
                            return Ok(PrivacyChange::Conflict(setting.clone()));
                        }
                        anyhow::ensure!(
                            setting.editable && key.audiences().contains(&audience),
                            "Недоступная аудитория"
                        );
                        setting.audience = Some(audience);
                        Ok(PrivacyChange::Saved {
                            setting: setting.clone(),
                            exceptions_changed: false,
                        })
                    });
                    let client = client.clone();
                    Box::pin(async move {
                        if let Some(result) = local {
                            return result;
                        };
                        client
                            .context("Нет подключения к Telegram")?
                            .set_privacy_setting(key, &baseline, audience)
                            .await
                    })
                }),
            },
        );
        dialog.connect_closed(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            move |_| {
                ui.privacy_dialog.set(None);
                ui.focus_composer();
            }
        ));
        self.privacy_dialog.set(Some(&dialog));
    }

    fn open_devices(self: &Rc<Self>) {
        if (!self.is_demo.get() && self.login_step.get() != LoginStep::Authorized)
            || self.chat_dialog_open()
        {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let demo = self.is_demo.get();
        let client = self.client.borrow().clone();
        let load_client = client.clone();
        let demo_load = self.demo_devices.clone();
        let demo_reset = self.demo_devices.clone();
        let dialog = crate::devices::open(
            &window,
            crate::devices::DevicesContext {
                runtime: self.runtime.clone(),
                load: Box::new(move || {
                    let snapshot = demo.then(|| demo_load.borrow().clone());
                    let client = load_client.clone();
                    Box::pin(async move {
                        if let Some(snapshot) = snapshot {
                            Ok(snapshot)
                        } else {
                            client
                                .context("Нет подключения к Telegram")?
                                .device_sessions()
                                .await
                        }
                    })
                }),
                change: Box::new(move |change| {
                    use crate::model::{DeviceChange, SESSION_TTL_DAYS};
                    let local = if demo {
                        let mut snapshot = demo_reset.borrow_mut();
                        let invalid = match change {
                            DeviceChange::Terminate(id) => {
                                id == 0
                                    || snapshot
                                        .sessions
                                        .iter()
                                        .any(|session| session.id == id && session.current)
                            }
                            DeviceChange::SetTtl(days) => !SESSION_TTL_DAYS.contains(&days),
                            DeviceChange::TerminateOthers => false,
                        };
                        if invalid {
                            Err(anyhow::anyhow!("Недопустимое изменение сеанса"))
                        } else {
                            snapshot.apply_confirmed(change);
                            Ok(())
                        }
                    } else {
                        Ok(())
                    };
                    let client = client.clone();
                    Box::pin(async move {
                        if demo {
                            local
                        } else {
                            client
                                .context("Нет подключения к Telegram")?
                                .change_device_session(change)
                                .await
                        }
                    })
                }),
            },
        );
        dialog.connect_closed(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            move |_| ui.focus_composer()
        ));
        self.devices_dialog.set(Some(&dialog));
    }

    fn open_create_chat(self: &Rc<Self>) {
        use crate::model::NewChatResult;
        use crate::new_chat::{self, CreateContext};
        let demo = self.is_demo.get();
        if (!demo && self.login_step.get() != LoginStep::Authorized) || self.chat_dialog_open() {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let client = self.client.borrow().clone();
        let create_client = client.clone();
        let publish_client = client.clone();
        let demo_id = self
            .demo_created_chats
            .borrow()
            .keys()
            .min()
            .map_or(-200, |id| id - 1);
        let dialog = new_chat::open(
            &window,
            CreateContext {
                runtime: self.runtime.clone(),
                contacts: Box::new(move || {
                    let client = client.clone();
                    Box::pin(async move {
                        if demo {
                            return Ok(Arc::new(demo::contacts()));
                        }
                        client
                            .context("Нет подключения к Telegram")?
                            .contacts(false)
                            .await
                    })
                }),
                create: Box::new(move |draft| {
                    let client = create_client.clone();
                    Box::pin(async move {
                        if demo {
                            tokio::time::sleep(Duration::from_millis(350)).await;
                            return demo::create_chat(demo_id, draft);
                        }
                        if let Some(client) = client {
                            client.create_chat(draft).await
                        } else {
                            NewChatResult::Rejected("Нет подключения к Telegram".into())
                        }
                    })
                }),
                publish: Box::new(move |chat, username| {
                    let client = publish_client.clone();
                    Box::pin(async move {
                        if demo {
                            anyhow::ensure!(username != "demo_taken", "Это публичное имя занято.");
                            return Ok(());
                        }
                        client
                            .context("Нет подключения к Telegram")?
                            .set_created_chat_username(chat, &username)
                            .await
                    })
                }),
                opened: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move |created: crate::model::CreatedChat| {
                        let id = created.chat.id;
                        if demo {
                            ui.demo_created_chats.borrow_mut().insert(id, created.draft);
                        }
                        ui.chat_settings_revision
                            .set(ui.chat_settings_revision.get().wrapping_add(1));
                        if !ui.chats.borrow().iter().any(|chat| chat.id == id) {
                            ui.chats.borrow_mut().push(created.chat.clone());
                        }
                        ui.external_chat.replace(Some(created.chat));
                        ui.filter.set_text("");
                        ui.folder_picker.set_selected(0);
                        ui.archive.set_active(false);
                        ui.render_chats();
                        ui.show_chat(id, None);
                        ui.refresh_chats();
                    }
                )),
                reconcile: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move || ui.refresh_chats()
                )),
            },
        );
        self.create_chat_dialog.set(Some(&dialog));
    }

    fn open_contacts(self: &Rc<Self>) {
        if (!self.is_demo.get() && self.login_step.get() != LoginStep::Authorized)
            || self.chat_dialog_open()
        {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let demo = self.is_demo.get();
        let client = self.client.borrow().clone();
        let demo_list = demo.then(|| Arc::new(self.demo_contact_list()));
        let dialog = crate::contacts::open(
            &window,
            crate::contacts::ContactContext {
                runtime: self.runtime.clone(),
                load: Box::new(move |refresh| {
                    let demo_list = demo_list.clone();
                    let client = client.clone();
                    Box::pin(async move {
                        if let Some(list) = demo_list {
                            Ok(list)
                        } else {
                            client
                                .context("Нет подключения к Telegram")?
                                .contacts(refresh)
                                .await
                        }
                    })
                }),
                avatar: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move |avatar, photo| {
                        ui.load_avatar(avatar, ChatImage::Avatar(photo));
                    }
                )),
                selected: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move |contact: Contact| {
                        let chat = contact.chat();
                        if let Some(known) = ui
                            .chats
                            .borrow_mut()
                            .iter_mut()
                            .find(|chat| chat.id == contact.id)
                        {
                            known.title = chat.title.clone();
                            known.avatar = chat.avatar;
                            known.kind = chat.kind;
                        }
                        ui.external_chat.replace(Some(chat));
                        ui.render_chats();
                        ui.show_chat(contact.id, None);
                    }
                )),
                ready: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move || ui.focus_composer()
                )),
            },
        );
        self.contacts_dialog.set(Some(&dialog));
    }

    fn block_action(&self) -> crate::blocked::BlockAction {
        let demo = self.is_demo.get();
        let client = self.client.borrow().clone();
        let demo_blocked = self.demo_blocked.clone();
        Rc::new(move |id, blocked| {
            if demo {
                let mut ids = demo_blocked.borrow_mut();
                ids.retain(|peer| *peer != id);
                if blocked {
                    ids.insert(0, id);
                }
                return Box::pin(async { Ok(()) });
            }
            let client = client.clone();
            Box::pin(async move {
                client
                    .context("Нет подключения к Telegram")?
                    .set_blocked(id, blocked)
                    .await
            })
        })
    }

    fn open_blocked(self: &Rc<Self>) {
        if (!self.is_demo.get() && self.login_step.get() != LoginStep::Authorized)
            || self.chat_dialog_open()
        {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let client = self.client.borrow().clone();
        let changes = client.as_ref().map(|client| client.blocked_changes());
        let demo_mode = self.is_demo.get();
        let demo_blocked = self.demo_blocked.clone();
        let dialog = crate::blocked::open(
            &window,
            crate::blocked::BlockedContext {
                runtime: self.runtime.clone(),
                load: Box::new(move |offset| {
                    let page =
                        demo_mode.then(|| demo::blocked_page(&demo_blocked.borrow(), offset));
                    let client = client.clone();
                    Box::pin(async move {
                        if let Some(page) = page {
                            Ok(page)
                        } else {
                            client
                                .context("Нет подключения к Telegram")?
                                .blocked_page(offset)
                                .await
                        }
                    })
                }),
                change: self.block_action(),
                avatar: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move |avatar, photo| ui.load_avatar(avatar, ChatImage::Avatar(photo))
                )),
                changes,
            },
        );
        dialog.connect_closed(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            move |_| {
                ui.blocked_dialog.set(None);
                ui.focus_composer();
            }
        ));
        self.blocked_dialog.set(Some(&dialog));
    }

    fn remember_own_profile(self: &Rc<Self>, profile: &crate::model::OwnProfile) {
        let name = profile.details.display_name();
        let new_name = (!name.is_empty()).then_some(name.clone());
        let label = new_name.as_deref().unwrap_or("Мой аккаунт");
        self.accounts.remember_identity(
            &self.account,
            crate::model::AccountIdentity {
                user_id: profile.id,
                name,
                username: profile.username.clone(),
            },
        );
        self.account_label.set_text(label);
        self.account_avatar.set_text(Some(label));
        self.account_avatar.set_visible(true);
        let old_avatar = self.own_avatar.replace(Some(profile.avatar));
        let avatar_changed = old_avatar != Some(profile.avatar);
        if avatar_changed {
            self.account_avatar
                .set_custom_image(None::<&gtk::gdk::Paintable>);
        }
        if let Some(photo) = profile.avatar {
            self.load_chat_image(
                ChatImage::Avatar(photo),
                glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move |texture: &gtk::gdk::Texture| {
                        if ui.own_avatar.get() == Some(Some(photo)) {
                            ui.account_avatar.set_custom_image(Some(texture));
                        }
                    }
                ),
            );
        }
        if matches!(self.account, Account::Saved(_))
            && let Some(window) = self.window.upgrade()
        {
            window.set_title(Some(&format!("tgrust — {label}")));
        }
        let name_changed = *self.own_name.borrow() != new_name;
        if name_changed {
            self.own_name.replace(new_name);
            if self.is_demo.get() {
                let history = self.demo_messages.borrow();
                for chat in self.chats.borrow_mut().iter_mut().filter(|chat| chat.group) {
                    if let Some(last) = history.get(&chat.id).and_then(|messages| messages.last())
                        && last.self_authored
                        && last.id == chat.last_message_id
                    {
                        chat.preview_sender = Some(
                            last.displayed_sender(self.own_name.borrow().as_deref())
                                .to_owned(),
                        );
                    }
                }
                drop(history);
                self.render_chats();
            } else {
                self.refresh_chats();
            }
        }
        if (name_changed || avatar_changed) && self.selection.get().is_some() {
            self.render_history(false);
            self.update_send_button();
        }
    }

    fn open_own_profile(self: &Rc<Self>) {
        if self.chat_dialog_open() {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let demo = self.is_demo.get();
        let client = self.client.borrow().clone();
        if !demo && (client.is_none() || self.login_step.get() != LoginStep::Authorized) {
            return;
        }
        let load_client = client.clone();
        let photo_client = client.clone();
        let load_demo = self.demo_profile.clone();
        let demo_profile = self.demo_profile.clone();
        let demo_photo_profile = self.demo_profile.clone();
        let demo_photo = self.demo_photo.clone();
        let dialog = crate::own_profile::open(
            &window,
            crate::own_profile::ProfileContext {
                view_avatar: Box::new(glib::clone!(
                    #[weak(rename_to=ui)]
                    self,
                    move |photo| ui.view_avatar(photo)
                )),
                runtime: self.runtime.clone(),
                load: Box::new(move || {
                    let local = demo.then(|| load_demo.borrow().clone());
                    let client = load_client.clone();
                    Box::pin(async move {
                        if let Some(local) = local {
                            Ok(local)
                        } else {
                            client
                                .context("Нет подключения к Telegram")?
                                .own_profile()
                                .await
                        }
                    })
                }),
                save: Box::new(move |original, edit| {
                    let local = demo.then(|| {
                        use crate::model::ProfileEditResult;
                        use crate::profile_edit::{Plan, prepare};
                        let mut current = demo_profile.borrow_mut();
                        match prepare(&original, &current, &edit)? {
                            Plan::Conflict => {
                                return Ok(ProfileEditResult::Conflict(current.clone()));
                            }
                            Plan::Write(patch) => patch.apply(&mut current),
                            Plan::Current => {}
                        }
                        Ok(ProfileEditResult::Saved(current.clone()))
                    });
                    let client = client.clone();
                    Box::pin(async move {
                        if let Some(local) = local {
                            local
                        } else {
                            client
                                .context("Нет подключения к Telegram")?
                                .edit_own_profile(&original, edit)
                                .await
                        }
                    })
                }),
                set_photo: Box::new(move |original, jpeg| {
                    let local = demo.then(|| {
                        let mut current = demo_photo_profile.borrow_mut();
                        if current.avatar != original.avatar {
                            return Ok(crate::model::ProfileEditResult::Conflict(current.clone()));
                        }
                        let texture =
                            gtk::gdk::Texture::from_bytes(&glib::Bytes::from_owned(jpeg.clone()))?;
                        let mut avatar = current.avatar.unwrap_or(demo::OWN_AVATAR);
                        avatar.photo += 1;
                        demo_photo.replace(Some((avatar, texture)));
                        current.avatar = Some(avatar);
                        Ok(crate::model::ProfileEditResult::Saved(current.clone()))
                    });
                    let client = photo_client.clone();
                    Box::pin(async move {
                        if let Some(local) = local {
                            local
                        } else {
                            client
                                .context("Нет подключения к Telegram")?
                                .set_own_photo(&original, jpeg)
                                .await
                        }
                    })
                }),
                load_avatar: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move |avatar, photo| ui.load_avatar(avatar, ChatImage::Avatar(photo))
                )),
                changed: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move |profile| if ui.window.upgrade().is_some() {
                        ui.remember_own_profile(profile);
                    }
                )),
            },
        );
        dialog.connect_closed(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            move |_| {
                ui.own_profile_dialog.set(None);
                ui.focus_composer();
            }
        ));
        self.own_profile_dialog.set(Some(&dialog));
    }

    fn open_chat_profile(self: &Rc<Self>) {
        let Some(id) = self.selection.get() else {
            return;
        };
        self.open_profile(id);
    }

    fn open_profile_from_menu(self: &Rc<Self>, id: i64) {
        let previous = self.profile_dialog.upgrade();
        self.open_profile(id);
        let Some(dialog) = self
            .profile_dialog
            .upgrade()
            .filter(|dialog| Some(dialog) != previous.as_ref())
        else {
            return;
        };
        let conversation = self.conversation();
        dialog.connect_unrealize(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            move |_| {
                let weak = Rc::downgrade(&ui);
                glib::idle_add_local_once(move || {
                    if let Some(ui) = weak.upgrade()
                        && ui.conversation() == conversation
                        && ui.list.is_mapped()
                        && !ui.chat_menu.is_mapped()
                        && !ui.chat_dialog_open()
                        && !ui.input.is_focus()
                    {
                        ui.focus_chat_row(id);
                    }
                });
            }
        ));
    }

    fn open_chat_export(self: &Rc<Self>, id: i64) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if self.chat_dialog_open() {
            return;
        }
        let chat = self
            .chats
            .borrow()
            .iter()
            .find(|chat| chat.id == id)
            .cloned()
            .or_else(|| {
                self.external_chat
                    .borrow()
                    .clone()
                    .filter(|chat| chat.id == id)
            });
        let Some(chat) = chat else {
            return;
        };
        let demo = self.is_demo.get();
        let history = demo.then(|| {
            self.demo_messages
                .borrow()
                .get(&id)
                .cloned()
                .unwrap_or_else(|| demo::history(id))
        });
        let client = self.client.borrow().clone();
        let title = chat.title.clone();
        let dialog = crate::chat_export_dialog::open(
            &window,
            &chat.title,
            crate::chat_export_dialog::Context {
                runtime: self.runtime.clone(),
                run: Box::new(move |options, destination, cancel, progress| {
                    let history = history.clone();
                    let client = client.clone();
                    let title = title.clone();
                    Box::pin(async move {
                        if let Some(history) = history {
                            crate::chat_export::export_demo(
                                id,
                                title,
                                history,
                                options,
                                destination,
                                cancel,
                                progress,
                            )
                            .await
                        } else {
                            client
                                .context("Нет соединения с Telegram")?
                                .export_chat(id, options, destination, cancel, progress)
                                .await
                        }
                    })
                }),
            },
        );
        self.export_dialog.set(Some(&dialog));
    }

    fn open_profile(self: &Rc<Self>, id: i64) {
        self.open_profile_source(id, None);
    }

    fn open_bot_user_profile(self: &Rc<Self>, id: i64, source: crate::model::BotCallbackRequest) {
        self.open_profile_source(id, Some(ProfileSource::BotButton(source)));
    }

    fn open_profile_source(self: &Rc<Self>, id: i64, source: Option<ProfileSource>) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if self.chat_dialog_open() {
            return;
        }
        let client = self.client.borrow().clone();
        let edit_client = client.clone();
        let address_client = client.clone();
        let permissions_client = client.clone();
        let forum_client = client.clone();
        let member_client = client.clone();
        let moderation_client = client.clone();
        let restriction_loader = client.clone();
        let restriction_saver = client.clone();
        let demo = self.is_demo.get();
        let demo_chat_info = self.demo_chat_info.clone();
        let demo_chat_addresses = self.demo_chat_addresses.clone();
        let demo_group_permissions = self.demo_group_permissions.clone();
        let demo_created_chats = self.demo_created_chats.clone();
        let demo_members = self.demo_member_changes.clone();
        let demo_blocked = self.demo_blocked.clone();
        let demo_profile = self.demo_profile.clone();
        let profile_ui = Rc::downgrade(self);
        let dialog = crate::profile::open(
            &window,
            crate::profile::ProfileContext {
                view_avatar: Box::new(glib::clone!(
                    #[weak(rename_to=ui)]
                    self,
                    move |photo| ui.view_avatar(photo)
                )),
                add_contact: Box::new(glib::clone!(
                    #[weak(rename_to=ui)]
                    self,
                    move |button, id, title| ui.add_contact(button, id, title)
                )),
                runtime: self.runtime.clone(),
                load: Box::new(move || {
                    let added_name = profile_ui
                        .upgrade()
                        .and_then(|ui| ui.added_contacts.borrow().get(&id).cloned());
                    let blocked = demo && demo_blocked.borrow().contains(&id);
                    let own = demo.then(|| demo_profile.borrow().clone());
                    let client = client.clone();
                    let source = source.clone();
                    let chat_info = demo_chat_info.borrow().get(&id).cloned();
                    let chat_addresses = demo_chat_addresses.borrow().get(&id).cloned();
                    let group_permissions = demo_group_permissions.borrow().get(&id).copied();
                    let demo_count = demo.then(|| demo::member_count(id, &demo_members.borrow()));
                    let created = demo_created_chats.borrow().get(&id).cloned();
                    let demo_forum = demo
                        && profile_ui
                            .upgrade()
                            .and_then(|ui| ui.chat_view(id))
                            .is_some_and(|chat| chat.forum);
                    let added = demo_members.borrow().invited_count(id);
                    Box::pin(async move {
                        if demo {
                            let mut profile = if let Some(draft) = &created {
                                let mut profile = demo::created_profile(id, draft);
                                profile.members = profile.members.map(|count| count + added);
                                profile
                            } else {
                                let mut profile =
                                    demo::peer_profile(id).context("Чат не найден")?;
                                profile.members = profile.members.and(demo_count);
                                profile
                            };
                            profile.blocked = profile.blocked.map(|_| blocked);
                            if let Some(mode) = &mut profile.forum_mode {
                                mode.enabled = demo_forum;
                            }
                            if let Some(addresses) = chat_addresses.or(profile.addresses.take()) {
                                profile.usernames = addresses.active_usernames();
                                profile.addresses = Some(addresses);
                            }
                            if let Some(original) = profile.group_permissions {
                                let public =
                                    profile.addresses.as_ref().is_some_and(|a| a.is_public());
                                let saved = group_permissions.unwrap_or(GroupPermissionEdit {
                                    allowed: GroupPermissions::all(),
                                    slow_mode: original.slow_mode,
                                });
                                profile.group_permissions =
                                    Some(crate::model::GroupPermissionSettings {
                                        slow_mode: saved.slow_mode,
                                        forum: demo_forum,
                                        ..demo::group_permissions(saved.allowed, public)
                                    });
                            }
                            if let Some(info) = chat_info {
                                profile.title = info.title;
                                profile.about = info.about;
                            }
                            if let Some(own) = own.filter(|_| profile.is_self) {
                                profile.title = own.details.display_name();
                                profile.about = own.details.about;
                                profile.avatar = own.avatar;
                                profile.usernames = (!own.username.is_empty())
                                    .then(|| format!("@{}", own.username))
                                    .into_iter()
                                    .collect();
                            }
                            if let Some(name) = added_name {
                                profile.title = name;
                                profile.kind = crate::model::ChatKind::Contact
                            }
                            Ok(profile)
                        } else {
                            let client = client.context("Нет подключения к Telegram")?;
                            match source {
                                Some(ProfileSource::BotButton(source)) => {
                                    client.bot_button_profile(id, source).await
                                }
                                Some(ProfileSource::MessageSender { target, message }) => {
                                    client.message_sender_profile(target, message, id).await
                                }
                                None => client.peer_profile(id).await,
                            }
                        }
                    })
                }),
                avatar: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move |avatar, photo| ui.load_avatar(avatar, ChatImage::Avatar(photo))
                )),
                set_blocked: self.block_action(),
                edit_chat: Box::new({
                    let demo_info = self.demo_chat_info.clone();
                    move |original, proposed| {
                        let client = edit_client.clone();
                        let current = demo_info
                            .borrow()
                            .get(&id)
                            .cloned()
                            .unwrap_or_else(|| original.clone());
                        Box::pin(async move {
                            if demo {
                                let (title, about) = proposed.changes(&original, &current)?;
                                return Ok(ChatInfo {
                                    title: title.unwrap_or(current.title),
                                    about: about.unwrap_or(current.about),
                                });
                            }
                            client
                                .context("Нет подключения к Telegram")?
                                .edit_chat_info(id, original, proposed)
                                .await
                        })
                    }
                }),
                chat_saved: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move |info| ui.apply_chat_info(id, info)
                )),
                set_forum_mode: Box::new(move |confirmed| {
                    let client = forum_client.clone();
                    Box::pin(async move {
                        if demo {
                            Ok(!confirmed.enabled)
                        } else {
                            client
                                .context("Нет подключения к Telegram")?
                                .set_forum_mode(id, confirmed)
                                .await
                        }
                    })
                }),
                forum_mode_changed: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move |enabled| ui.apply_forum_mode(id, enabled)
                )),
                edit_addresses: Box::new({
                    let demo_addresses = self.demo_chat_addresses.clone();
                    move |original, proposed| {
                        let client = address_client.clone();
                        if demo {
                            let mut demo_addresses = demo_addresses.borrow_mut();
                            let current =
                                demo_addresses.entry(id).or_insert_with(|| original.clone());
                            let result = proposed.changes(&original, current).and_then(|changes| {
                                for change in changes {
                                    if matches!(&change, crate::model::ChatAddressChange::Primary(name) if name == "demo_taken") {
                                        anyhow::bail!("Это публичное имя занято.");
                                    }
                                    current.apply(change);
                                }
                                Ok(())
                            });
                            return Box::pin(async { result });
                        }
                        Box::pin(async move {
                            client
                                .context("Нет подключения к Telegram")?
                                .edit_chat_addresses(id, original, proposed)
                                .await
                        })
                    }
                }),
                edit_group_permissions: Box::new({
                    let demo_permissions = self.demo_group_permissions.clone();
                    move |original, requested| {
                        let client = permissions_client.clone();
                        if demo {
                            let mut permissions = demo_permissions.borrow_mut();
                            let saved = permissions.entry(id).or_insert(GroupPermissionEdit {
                                allowed: GroupPermissions::all(),
                                slow_mode: original.slow_mode,
                            });
                            let mut current = crate::model::GroupPermissionSettings {
                                allowed: saved.allowed,
                                slow_mode: saved.slow_mode,
                                ..original
                            };
                            let result =
                                current
                                    .changes(original, requested.allowed)
                                    .and_then(|changes| {
                                        let interval = slow_mode_change(
                                            current.slow_mode,
                                            original.slow_mode,
                                            requested.slow_mode,
                                        )?;
                                        current.apply(&changes);
                                        saved.allowed = current.allowed;
                                        if let Some(seconds) = interval {
                                            saved.slow_mode = Some(seconds);
                                        }
                                        Ok(())
                                    });
                            return Box::pin(async { result });
                        }
                        Box::pin(async move {
                            client
                                .context("Нет подключения к Telegram")?
                                .edit_group_permissions(id, original, requested)
                                .await
                        })
                    }
                }),
                members: Box::new({
                    let demo_members = self.demo_member_changes.clone();
                    let demo_created_chats = self.demo_created_chats.clone();
                    move |filter, offset| {
                        let client = member_client.clone();
                        let local = demo.then(|| {
                            if let Some(draft) = demo_created_chats.borrow().get(&id) {
                                demo::created_members(
                                    id,
                                    draft,
                                    &demo_members.borrow(),
                                    filter,
                                    offset,
                                )
                            } else {
                                demo::members(id, &demo_members.borrow(), filter, offset)
                            }
                        });
                        Box::pin(async move {
                            if let Some(page) = local {
                                tokio::time::sleep(Duration::from_millis(150)).await;
                                return Ok(page);
                            }
                            client
                                .context("Нет подключения к Telegram")?
                                .chat_members(id, filter, offset)
                                .await
                        })
                    }
                }),
                moderate: Box::new({
                    let demo_members = self.demo_member_changes.clone();
                    move |member, change| {
                        let client = moderation_client.clone();
                        let local = demo.then(|| {
                            demo::change_member(&mut demo_members.borrow_mut(), id, member, change)
                        });
                        Box::pin(async move {
                            if let Some(result) = local {
                                return result;
                            }
                            client
                                .context("Нет подключения к Telegram")?
                                .change_chat_member(id, member, change)
                                .await
                        })
                    }
                }),
                member_restriction: Box::new({
                    let members = self.demo_member_changes.clone();
                    let permissions = self.demo_group_permissions.clone();
                    move |member| {
                        let client = restriction_loader.clone();
                        let local = demo.then(|| {
                            let allowed = permissions
                                .borrow()
                                .get(&id)
                                .map_or_else(GroupPermissions::all, |settings| settings.allowed);
                            demo::member_restriction(&members.borrow(), id, member, allowed)
                        });
                        Box::pin(async move {
                            if let Some(result) = local {
                                return result;
                            }
                            client
                                .context("Нет подключения к Telegram")?
                                .member_restriction(id, member)
                                .await
                        })
                    }
                }),
                edit_member_restriction: Box::new({
                    let members = self.demo_member_changes.clone();
                    let permissions = self.demo_group_permissions.clone();
                    move |member, original, edit| {
                        let client = restriction_saver.clone();
                        let local = demo.then(|| {
                            let allowed = permissions
                                .borrow()
                                .get(&id)
                                .map_or_else(GroupPermissions::all, |settings| settings.allowed);
                            demo::edit_member_restriction(
                                &mut members.borrow_mut(),
                                id,
                                member,
                                allowed,
                                original,
                                edit,
                            )
                        });
                        Box::pin(async move {
                            if let Some(result) = local {
                                return result;
                            }
                            client
                                .context("Нет подключения к Telegram")?
                                .edit_member_restriction(id, member, original, edit)
                                .await
                        })
                    }
                }),
                invite_members: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move |anchor, allow_bots, changed| ui
                        .open_invite_members(id, anchor, allow_bots, changed)
                )),
                invites: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move |button| ui.open_invite_links(id, button)
                )),
                join_requests: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move |button| ui.open_join_requests(id, button)
                )),
                admin_log: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move |button| ui.open_admin_log(id, button)
                )),
                export: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move || {
                        ui.profile_dialog.set(None);
                        ui.open_chat_export(id);
                    }
                )),
                edit: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move || {
                        ui.profile_dialog.set(None);
                        ui.open_own_profile();
                    }
                )),
            },
        );
        self.profile_dialog.set(Some(&dialog));
    }

    fn open_invite_members(
        &self,
        chat: i64,
        anchor: &gtk::Button,
        allow_bots: bool,
        changed: Box<dyn Fn()>,
    ) {
        use crate::invite_members::{self, InviteContext};
        let demo = self.is_demo.get();
        let client = self.client.borrow().clone();
        let write = client.clone();
        let demo_members = self.demo_member_changes.clone();
        let demo_created = self.demo_created_chats.clone();
        invite_members::open(
            anchor,
            allow_bots,
            InviteContext {
                runtime: self.runtime.clone(),
                contacts: Box::new(move || {
                    let client = client.clone();
                    Box::pin(async move {
                        if demo {
                            return Ok(Arc::new(demo::invitable_contacts()));
                        }
                        client
                            .context("Нет подключения к Telegram")?
                            .contacts(false)
                            .await
                    })
                }),
                invite: Box::new(move |contacts| {
                    let client = write.clone();
                    if demo {
                        let result = demo::invite_members(
                            chat,
                            demo_created.borrow().get(&chat),
                            contacts,
                            &mut demo_members.borrow_mut(),
                        );
                        return Box::pin(async { result });
                    }
                    Box::pin(async move {
                        client
                            .context("Нет подключения к Telegram")?
                            .invite_members(chat, contacts)
                            .await
                    })
                }),
                changed,
            },
        );
    }

    fn open_invite_links(&self, chat: i64, anchor: &gtk::Button) {
        use crate::invite_links::{self, InviteContext};
        let demo = self.is_demo.get();
        let client = self.client.borrow().clone();
        let write_client = client.clone();
        let links = self.demo_invites.clone();
        let edit_links = links.clone();
        invite_links::open(
            anchor,
            InviteContext {
                runtime: self.runtime.clone(),
                load: Box::new(move |revoked, cursor| {
                    let client = client.clone();
                    let local =
                        demo.then(|| links.borrow_mut().page(chat, revoked, cursor.clone()));
                    Box::pin(async move {
                        if let Some(page) = local {
                            return Ok(page);
                        }
                        client
                            .context("Нет подключения к Telegram")?
                            .invite_links(chat, revoked, cursor)
                            .await
                    })
                }),
                write: Box::new(move |action| {
                    let client = write_client.clone();
                    if demo {
                        let changed = edit_links.borrow_mut().change(chat, action);
                        return Box::pin(async { changed });
                    }
                    Box::pin(async move {
                        client
                            .context("Нет подключения к Telegram")?
                            .change_invite(chat, action)
                            .await
                    })
                }),
            },
        );
    }

    fn open_join_requests(self: &Rc<Self>, chat: i64, anchor: &gtk::Button) {
        use crate::join_requests::{self, JoinRequestsContext};
        let demo = self.is_demo.get();
        let client = self.client.borrow().clone();
        let write_client = client.clone();
        let updates = client.as_ref().map(|client| client.join_request_changes());
        let requests = self.demo_join_requests.clone();
        let decisions = requests.clone();
        join_requests::open(
            anchor,
            chat,
            JoinRequestsContext {
                runtime: self.runtime.clone(),
                load: Box::new(move |after| {
                    let client = client.clone();
                    let demo_page = demo.then(|| requests.borrow().page(chat, after));
                    Box::pin(async move {
                        if let Some(page) = demo_page {
                            return Ok(page);
                        }
                        client
                            .context("Нет подключения к Telegram")?
                            .join_requests(chat, after)
                            .await
                    })
                }),
                decide: Box::new(move |user, decision| {
                    let client = write_client.clone();
                    let demo_result = demo.then(|| decisions.borrow_mut().decide(chat, user));
                    Box::pin(async move {
                        if let Some(result) = demo_result {
                            return Ok(result);
                        }
                        client
                            .context("Нет подключения к Telegram")?
                            .decide_join_request(chat, user, decision)
                            .await
                    })
                }),
                avatar: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move |avatar, photo| ui.load_avatar(avatar, ChatImage::Avatar(photo))
                )),
                updates,
            },
        );
    }

    fn open_admin_log(self: &Rc<Self>, chat: i64, anchor: &gtk::Button) {
        use crate::admin_log::{self, AdminLogContext};
        let demo = self.is_demo.get();
        let client = self.client.borrow().clone();
        let epoch = demo::now();
        admin_log::open(
            anchor,
            AdminLogContext {
                thumbnail: Box::new(glib::clone!(
                    #[weak(rename_to=ui)]
                    self,
                    move |picture, file| {
                        if file.chat == chat {
                            ui.log_thumbnail(picture, file.clone());
                        }
                    }
                )),
                runtime: self.runtime.clone(),
                file: Box::new(glib::clone!(
                    #[weak(rename_to=ui)]
                    self,
                    move |button, file, preview| {
                        if file.chat == chat {
                            ui.log_file_action(button, file.clone(), preview)
                        }
                    }
                )),
                copy: Some(self.admin_log_copy_context(chat, epoch)),
                load: Box::new(move |query, before| {
                    let client = client.clone();
                    Box::pin(async move {
                        if demo {
                            tokio::time::sleep(Duration::from_millis(180)).await;
                            return Ok(demo::admin_log(chat, query, before, epoch));
                        }
                        client
                            .context("Нет подключения к Telegram")?
                            .admin_log(chat, query, before)
                            .await
                    })
                }),
                avatar: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move |avatar, photo| ui.load_avatar(avatar, ChatImage::Avatar(photo))
                )),
            },
        );
    }

    fn apply_chat_info(self: &Rc<Self>, id: i64, info: ChatInfo) {
        if self.is_demo.get() {
            self.demo_chat_info.borrow_mut().insert(id, info.clone());
        }
        if let Some(chat) = self
            .chats
            .borrow_mut()
            .iter_mut()
            .find(|chat| chat.id == id)
        {
            chat.title.clone_from(&info.title);
        }
        if let Some(chat) = self
            .external_chat
            .borrow_mut()
            .as_mut()
            .filter(|chat| chat.id == id)
        {
            chat.title.clone_from(&info.title);
        }
        if self.selection.get() == Some(id) {
            self.title.set_title(&info.title);
        }
        self.chat_settings_revision
            .set(self.chat_settings_revision.get().wrapping_add(1));
        self.render_chats();
    }

    fn apply_forum_mode(self: &Rc<Self>, id: i64, enabled: bool) {
        let changed = self.chat_view(id).is_some_and(|chat| chat.forum != enabled);
        if let Some(chat) = self
            .chats
            .borrow_mut()
            .iter_mut()
            .find(|chat| chat.id == id)
        {
            chat.forum = enabled;
        }
        if let Some(chat) = self
            .external_chat
            .borrow_mut()
            .as_mut()
            .filter(|chat| chat.id == id)
        {
            chat.forum = enabled;
        }
        self.chat_settings_revision
            .set(self.chat_settings_revision.get().wrapping_add(1));
        if changed {
            if self.selection.get() == Some(id)
                && let Some(chat) = self.chat_view(id)
            {
                self.reload_forum_view(chat);
            } else {
                self.history_cache.borrow_mut().remove(id);
            }
        }
        self.render_chats();
        self.refresh_chats();
    }

    fn reload_forum_view(self: &Rc<Self>, chat: Chat) {
        self.history_cache.borrow_mut().remove(chat.id);
        self.history_refreshed.set(None);
        self.history_received_cursor.set(0);
        self.history_metadata_revision
            .set(HistoryRevision::default());
        self.received_render_pending.set(false);
        if let Some(picker) = self.topic_picker.upgrade() {
            picker.close();
        }
        self.display_conversation(chat, None, None, self.split.shows_content());
    }

    fn open_message_search(self: &Rc<Self>, scoped: bool) {
        self.search_for(scoped, "");
    }

    fn search_for(self: &Rc<Self>, scoped: bool, initial: &str) {
        if (!self.is_demo.get() && self.login_step.get() != LoginStep::Authorized)
            || self.chat_dialog_open()
        {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let chat = self.selection.get().and_then(|id| {
            self.chats
                .borrow()
                .iter()
                .find(|chat| chat.id == id)
                .cloned()
                .or_else(|| {
                    self.external_chat
                        .borrow()
                        .clone()
                        .filter(|chat| chat.id == id)
                })
        });
        let demo_hits = if self.is_demo.get() {
            let history = self.demo_messages.borrow();
            let mut hits: Vec<_> = self
                .chats
                .borrow()
                .iter()
                .flat_map(|chat| {
                    history
                        .get(&chat.id)
                        .cloned()
                        .unwrap_or_else(|| demo::history(chat.id))
                        .into_iter()
                        .map(move |message| SearchHit {
                            chat: chat.clone(),
                            message,
                        })
                })
                .collect();
            hits.sort_by_key(|hit| std::cmp::Reverse((hit.message.timestamp, hit.message.id)));
            hits
        } else {
            Vec::new()
        };
        let dialog = crate::search::open(
            &window,
            crate::search::SearchContext {
                runtime: self.runtime.clone(),
                client: self.client.borrow().clone(),
                demo_hits,
                chat,
                selected: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move |hit: SearchHit| {
                        let id = hit.chat.id;
                        let forum = hit.chat.forum;
                        ui.external_chat.replace(Some(hit.chat));
                        if forum {
                            ui.open_forum_message(
                                id,
                                Some(hit.message.topic.unwrap_or(GENERAL_TOPIC)),
                                hit.message.id,
                            );
                        } else {
                            ui.show_chat(id, Some(hit.message.id));
                        }
                    }
                )),
            },
            scoped,
            initial,
        );
        self.message_search.set(Some(&dialog));
    }

    fn show_chat(self: &Rc<Self>, id: i64, anchor: Option<i32>) {
        let Some(chat) = self.chat_view(id) else {
            return;
        };
        let forum = chat.forum;
        self.show_conversation(chat, None, if forum { None } else { anchor });
        if forum {
            self.open_current_topics();
        }
    }

    fn chat_view(&self, id: i64) -> Option<Chat> {
        self.chats
            .borrow()
            .iter()
            .find(|chat| chat.id == id)
            .cloned()
            .or_else(|| {
                self.external_chat
                    .borrow()
                    .as_ref()
                    .filter(|chat| chat.id == id)
                    .cloned()
            })
    }

    fn conversation(&self) -> Option<Conversation> {
        if self.content.visible_child_name().as_deref() != Some("conversation") {
            return None;
        }
        Some(Conversation {
            chat: self.selection.get()?,
            topic: self.selected_topic.borrow().as_ref().map(|topic| topic.id),
        })
    }

    fn reopen_conversation(self: &Rc<Self>, anchor: Option<i32>) {
        if let Some(chat) = self.selection.get().and_then(|id| self.chat_view(id)) {
            let topic = self.selected_topic.borrow().clone();
            self.show_conversation(chat, topic, anchor);
        }
    }

    fn open_current_topics(self: &Rc<Self>) {
        let Some(chat) = self
            .selection
            .get()
            .filter(|id| self.chat_view(*id).is_some_and(|chat| chat.forum))
        else {
            return;
        };
        self.choose_forum_topic(chat, true, move |ui, topic| {
            if ui.selection.get() == Some(chat)
                && let Some(chat) = ui.chat_view(chat).filter(|view| view.forum)
            {
                ui.show_conversation(chat, Some(topic), None);
            }
        });
    }

    fn choose_forum_topic(
        self: &Rc<Self>,
        chat: i64,
        manage: bool,
        choose: impl Fn(&Rc<Self>, ForumTopic) + 'static,
    ) {
        if self.chat_dialog_open() {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let demo = self.is_demo.get();
        let client = self.client.borrow().clone();
        let read_topics = self.demo_read_topics.clone();
        let demo_forums = self.demo_forums.clone();
        let management = manage.then(|| {
            let client = client.clone();
            let demo_forums = demo_forums.clone();
            crate::forum_topics::Management {
                write: Box::new(move |write| {
                    let client = client.clone();
                    let write = if demo {
                        let result = demo_forums
                            .borrow_mut()
                            .entry(chat)
                            .or_insert_with(|| demo::ForumTopics::for_chat(chat))
                            .write(write);
                        return Box::pin(async move { result });
                    } else {
                        write
                    };
                    Box::pin(async move {
                        client
                            .context("Нет подключения к Telegram")?
                            .write_forum_topic(chat, write)
                            .await
                    })
                }),
                changed: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move |result| ui.apply_forum_change(chat, result)
                )),
            }
        });
        let picker = crate::forum_topics::open(
            &window,
            self.runtime.clone(),
            move |cursor| {
                let client = client.clone();
                let sample = demo.then(|| {
                    let mut page = demo_forums
                        .borrow_mut()
                        .entry(chat)
                        .or_insert_with(|| demo::ForumTopics::for_chat(chat))
                        .page(cursor);
                    let read = read_topics.borrow();
                    for topic in &mut page.topics {
                        if read.contains(&Conversation {
                            chat,
                            topic: Some(topic.id),
                        }) {
                            topic.unread = 0;
                        }
                    }
                    page
                });
                Box::pin(async move {
                    if let Some(page) = sample {
                        return Ok(page);
                    }
                    client
                        .context("Нет подключения к Telegram")?
                        .forum_topics(chat, cursor)
                        .await
                })
            },
            management,
            glib::clone!(
                #[weak(rename_to = ui)]
                self,
                move |topic| choose(&ui, topic)
            ),
        );
        self.topic_picker.set(Some(&picker));
    }

    fn apply_forum_change(self: &Rc<Self>, chat: i64, result: &ForumWriteResult) {
        match result {
            ForumWriteResult::Updated(topic) => {
                let target = Conversation {
                    chat,
                    topic: Some(topic.id),
                };
                if self.conversation() == Some(target) {
                    self.title.set_subtitle(&topic.title);
                    self.selected_topic.replace(Some(topic.clone()));
                    self.set_chat_writability(
                        self.chat_view(chat).is_some_and(|chat| chat.can_write),
                    );
                }
            }
            ForumWriteResult::Deleted(id) => {
                let target = Conversation {
                    chat,
                    topic: Some(*id),
                };
                if self.conversation() == Some(target)
                    && let Some(chat) = self.chat_view(chat)
                {
                    self.show_conversation(chat, None, None);
                }
                self.history_cache.borrow_mut().remove_conversation(target);
                self.drafts.borrow_mut().remove(&target);
                self.replies.borrow_mut().remove(&target);
                self.uploads.borrow_mut().remove(&target);
                self.upload_preparations.borrow_mut().remove(&target);
                self.send_attempts.borrow_mut().forget(target);
                if self.is_demo.get() {
                    self.demo_read_topics.borrow_mut().remove(&target);
                    let mut histories = self.demo_messages.borrow_mut();
                    let history = histories.entry(chat).or_insert_with(|| demo::history(chat));
                    history.retain(|message| message.topic != target.topic);
                    if let Some(view) = self
                        .chats
                        .borrow_mut()
                        .iter_mut()
                        .find(|item| item.id == chat)
                    {
                        let last = history.last();
                        view.preview = last.map_or_else(String::new, |message| {
                            message.preview_text().into_owned()
                        });
                        view.preview_sender = last.map(|message| message.sender.clone());
                        view.preview_image = last.and_then(|message| message.preview_image(chat));
                        view.preview_outgoing = last.is_some_and(|m| m.outgoing && m.self_authored);
                        view.last_activity = last.map_or(0, |m| m.timestamp);
                        view.last_message_id = last.map_or(0, |message| message.id);
                    }
                    drop(histories);
                    self.render_chats();
                }
            }
            ForumWriteResult::Created(_) | ForumWriteResult::CreationUnconfirmed => {}
        }
        self.refresh_chats();
    }

    fn open_forum_message(self: &Rc<Self>, chat: i64, topic: Option<i32>, anchor: i32) {
        self.open_forum_conversation(chat, topic, Some(anchor));
    }

    fn open_forum_conversation(
        self: &Rc<Self>,
        chat: i64,
        topic: Option<i32>,
        anchor: Option<i32>,
    ) {
        let Some(view) = self.chat_view(chat) else {
            return;
        };
        if self.is_demo.get() {
            let topic = topic.or_else(|| {
                let mut history = self.demo_messages.borrow_mut();
                history
                    .entry(chat)
                    .or_insert_with(|| demo::history(chat))
                    .iter()
                    .find(|message| Some(message.id) == anchor)
                    .map(|message| message.topic.unwrap_or(GENERAL_TOPIC))
            });
            let topic = topic.and_then(|id| {
                self.demo_forums
                    .borrow_mut()
                    .entry(chat)
                    .or_insert_with(|| demo::ForumTopics::for_chat(chat))
                    .topic(id)
            });
            if let Some(topic) = topic {
                self.show_conversation(view, Some(topic), anchor);
            }
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        let generation = self.generation.get();
        let jump = self.forum_jump.get().wrapping_add(1);
        self.forum_jump.set(jump);
        self.job(
            async move {
                tokio::time::timeout(Duration::from_secs(20), async {
                    let topic = match topic {
                        Some(topic) => topic,
                        None => {
                            client
                                .forum_topic_for_message(
                                    chat,
                                    anchor.context("Неизвестна тема сообщения")?,
                                )
                                .await?
                        }
                    };
                    client.forum_topic(chat, topic).await
                })
                .await
                .context("Telegram не прислал тему вовремя")?
            },
            move |ui, result| {
                if ui.generation.get() != generation || ui.forum_jump.get() != jump {
                    return;
                }
                match result {
                    Ok(topic) => ui.show_conversation(view, Some(topic), anchor),
                    Err(error) => ui.toast(&format!("Не удалось открыть тему. {error}")),
                }
            },
        );
    }

    fn show_conversation(
        self: &Rc<Self>,
        chat: Chat,
        topic: Option<ForumTopic>,
        anchor: Option<i32>,
    ) {
        self.display_conversation(chat, topic, anchor, true);
    }

    // In collapsed mode the sidebar can hide a live chat. Its model keeps
    // advancing while the widgets still represent the last visible page.
    fn deferred_unread(&self, target: Conversation) -> Option<(i32, i32)> {
        if !self.received_render_pending.get() || !self.follow_live_history() {
            return None;
        }
        let boundary = self
            .rendered_through
            .get()
            .max(self.known_read_cursor(target));
        self.messages
            .borrow()
            .range((
                std::ops::Bound::Excluded(boundary),
                std::ops::Bound::Unbounded,
            ))
            .find(|(_, message)| !message.outgoing)
            .map(|(&id, _)| (boundary, id))
    }

    fn display_conversation(
        self: &Rc<Self>,
        chat: Chat,
        topic: Option<ForumTopic>,
        anchor: Option<i32>,
        reveal: bool,
    ) {
        let id = chat.id;
        let target = Conversation {
            chat: id,
            topic: topic.as_ref().map(|topic| topic.id),
        };
        let overview = chat.forum && topic.is_none();
        let visible = reveal || !self.split.is_collapsed();
        let previous = self.conversation();
        if visible && !overview {
            if target.topic.is_some() {
                self.withdraw_conversation_notification(target);
            } else {
                self.withdraw_chat_notification(id);
            }
        }
        if chat.slow_mode_enabled {
            self.refresh_slow_mode(id);
        }
        if previous != Some(target) || anchor.is_some() {
            self.cancel_bot_password();
            self.stop_voice();
            if let Some(dialog) = self
                .sender_moderation_dialog
                .upgrade()
                .filter(|dialog| dialog.root().is_some())
            {
                dialog.force_close();
            }
            if let Some(dialog) = self.bot_contact_dialog.upgrade() {
                dialog.force_close();
            }
        }
        if previous != Some(target) {
            self.poll_media_revealed.borrow_mut().clear();
            self.cancel_poll_deadline();
            self.elapsed_polls.borrow_mut().clear();
        }
        if self.chats.borrow().iter().any(|item| item.id == id) {
            let in_folder = !self.archive.is_active()
                && self
                    .selected_folder()
                    .is_some_and(|folder| folder.contains(&chat));
            if !in_folder {
                self.folder_picker.set_selected(0);
                self.archive.set_active(chat.archived);
            }
        }
        self.title.set_title(&chat.title);
        self.title.set_subtitle(
            topic
                .as_ref()
                .map_or(if chat.broadcast { "Канал" } else { "" }, |topic| {
                    topic.title.as_str()
                }),
        );
        self.topics_button.set_visible(chat.forum);
        if reveal {
            self.split.set_show_content(true);
        }
        let client = self.client.borrow().clone();
        if visible
            && !overview
            && self.unread_overrides.borrow_mut().remove(&id)
            && let Some(client) = &client
        {
            client.begin_read_change(id);
        }

        let revision = self.received_stamp(id).revision;
        let now = Instant::now();
        if !overview
            && previous == Some(target)
            && self.loaded.get()
            && anchor.is_none()
            && self.search_anchor.get().is_none()
        {
            self.selected_topic.replace(topic);
            self.set_chat_writability(chat.can_write);
            if visible {
                if reveal {
                    self.refresh_activity();
                }
                if self.received_render_pending.get() {
                    if let Some((boundary, _)) = self.deferred_unread(target) {
                        self.unread_boundary.set(Some(boundary));
                        self.unread_position_pending.set(true);
                    }
                    self.render_history(self.follow_live_history());
                }
                self.focus_composer();
            }
            if visible
                && target.topic.is_none()
                && !self.has_newer.get()
                && chat.last_message_id > self.last_loaded_id()
            {
                if !self.history_refresh.get() {
                    self.load_history(None);
                }
            } else if self.is_demo.get()
                || self.history_refreshed.get().is_some_and(|refreshed| {
                    self.history_revision
                        .get()
                        .is_fresh(refreshed, revision, now)
                })
            {
                if visible {
                    self.schedule_visible_read();
                }
            } else {
                self.load_history(None);
            }
            return;
        }
        if let Some(previous) = previous {
            self.drafts
                .borrow_mut()
                .insert(previous, editor_text(&self.input.buffer()));
            if self.search_anchor.get().is_none() && self.loaded.get() {
                let refreshed = self.history_refreshed.get().unwrap_or(now);
                let mut view = HistoryView {
                    seen_through: self
                        .known_read_cursor(previous)
                        .max(self.visible_history_max(true).unwrap_or_default())
                        .max(
                            self.read_receipts
                                .borrow()
                                .get(&previous)
                                .map_or(0, |(_, id)| *id),
                        ),
                    position: self.history_scroll.get().unwrap_or_else(|| {
                        if !self.has_newer.get() && self.history_at_bottom() {
                            HistoryScroll::Bottom
                        } else {
                            self.history_position()
                        }
                    }),
                    has_newer: self.has_newer.get(),
                    unread_boundary: self.unread_boundary.get(),
                    received_cursor: self.history_received_cursor.get(),
                    received_gap: self.received_gap.get(),
                    needs_reconcile: self.history_refreshed.get().is_none(),
                };
                if let Some((boundary, id)) = self.deferred_unread(previous) {
                    view.unread_boundary = Some(boundary);
                    view.position = HistoryScroll::Message { id, offset: 40.0 };
                }
                let mut messages = self.messages.take();
                view.limit_newer(&mut messages);
                if !self.received_render_pending.get() && !self.received_gap.get() {
                    self.text_rows
                        .borrow_mut()
                        .remember(previous, &self.history, &messages);
                }
                self.history_cache.borrow_mut().store(
                    previous,
                    messages,
                    self.has_older.get(),
                    if self.has_received_source() {
                        self.history_metadata_revision.get()
                    } else {
                        self.history_revision.get()
                    },
                    refreshed,
                    now,
                );
                self.history_cache.borrow_mut().set_view(previous, view);
            }
        }
        if previous != Some(target)
            && let Some(dialog) = self.poll_voters_dialog.upgrade()
        {
            dialog.force_close();
        }
        if let Some(dialog) = self.reaction_dialog.upgrade() {
            dialog.force_close();
        }
        // End kinetic scrolling before reusing the viewport for another chat.
        if self.scroll.is_kinetic_scrolling() {
            self.scroll.set_kinetic_scrolling(false);
            self.scroll.set_kinetic_scrolling(true);
        }
        self.emoji.reset();
        self.activity.reset();
        self.cancel_visible_read();
        let unread = topic.as_ref().map_or(chat.unread, |topic| topic.unread);
        let read_max = topic
            .as_ref()
            .map_or(chat.read_inbox_max_id, |topic| topic.read_inbox_max_id);
        self.unread_boundary
            .set((anchor.is_none() && unread > 0).then_some(read_max));
        self.unread_position_pending
            .set(self.unread_boundary.get().is_some());
        self.has_newer.set(false);
        self.force_latest.set(false);
        self.selection.set(Some(id));
        // Cached history and search jumps may skip rebuilding the sidebar.
        let row = (0..)
            .map_while(|i| self.list.row_at_index(i))
            .find(|row| row.widget_name().parse::<i64>() == Ok(id));
        self.list.select_row(row.as_ref());
        self.selected_topic.replace(topic);
        self.update_archive_button();
        self.update_mute_button();
        self.search_in_chat.set_visible(true);
        self.profile_button.set_sensitive(true);
        self.message_menu.popdown();
        self.generation.set(self.generation.get().wrapping_add(1));
        self.bot_requests.borrow_mut().clear();
        self.load_bot_commands(id);
        self.load_bot_reply();
        self.search_anchor.set(anchor);
        self.scroll_to_search_result.set(anchor.is_some());
        self.latest.set_visible(anchor.is_some());
        self.history_request.take();
        self.history_refresh.set(false);
        self.latest_history_pending.set(false);
        self.older_history_pending.set(false);
        self.history_scroll.set(None);
        self.prepend_scroll.set(None);
        self.loaded.set(false);
        self.has_older.set(false);
        self.messages.borrow_mut().clear();
        self.revealed_spoilers.borrow_mut().clear();
        self.revealed_media_spoilers.borrow_mut().clear();
        self.history_refreshed.set(None);
        self.history_received_cursor.set(0);
        self.received_gap.set(false);
        self.history_metadata_revision
            .set(HistoryRevision::default());
        self.received_render_pending.set(false);
        self.content
            .set_visible_child_name(if overview { "forum" } else { "conversation" });
        self.refresh_pins();
        if !overview {
            self.refresh_activity();
        }
        let buffer = self.input.buffer();
        if overview {
            buffer.set_text("");
            self.set_chat_writability(false);
            if visible {
                self.open_topics_button.grab_focus();
            }
            return;
        }
        if let Some(draft) = self.drafts.borrow().get(&target) {
            set_editor_text(&buffer, draft);
        } else {
            buffer.set_text("");
        }
        buffer.place_cursor(&buffer.end_iter());
        self.set_chat_writability(chat.can_write);
        let mut replay_boundary = None;
        let cached = if anchor.is_none() {
            self.history_cache
                .borrow_mut()
                .restore(target, now)
                .filter(|cached| {
                    // A stale partial window can no longer locate the first unread message
                    // after a different client has read beyond the loaded range.
                    let last = cached.messages.last_key_value().map_or(0, |(&id, _)| id);
                    // The server cursor can also advance *inside* this cached page
                    // while another client is reading it. A new unread boundary
                    // then supersedes the old one even if the last row is unchanged.
                    let advanced = cached.view.unread_boundary.is_some()
                        && ((cached.view.has_newer && (unread == 0 || read_max >= last))
                            || (read_max > cached.view.seen_through
                                && !matches!(cached.view.position, HistoryScroll::Bottom)));
                    let new_unread = matches!(cached.view.position, HistoryScroll::Bottom)
                        && !cached.view.has_newer
                        && unread > 0
                        && (read_max >= last || chat.last_message_id > last)
                        && target.topic.is_none();
                    if new_unread
                        && !cached.view.received_gap
                        && read_max <= last
                        && let Some(batch) = self.received_since(id, cached.view.received_cursor)
                        && batch.covers_unread(id, last, chat.last_message_id, unread)
                    {
                        replay_boundary = Some(last);
                        return true;
                    }
                    !advanced && !new_unread
                })
        } else {
            None
        };
        if let Some(cached) = cached {
            self.history_revision.set(cached.revision);
            self.history_refreshed
                .set((!cached.view.needs_reconcile).then_some(cached.refreshed));
            self.received_gap.set(cached.view.received_gap);
            self.history_received_cursor
                .set(cached.view.received_cursor);
            self.history_metadata_revision.set(cached.revision);
            self.has_older.set(cached.has_older);
            self.messages.replace(cached.messages);
            self.has_newer.set(cached.view.has_newer);
            self.unread_boundary
                .set(replay_boundary.or(cached.view.unread_boundary));
            self.unread_position_pending.set(replay_boundary.is_some());
            self.loaded.set(true);
            if self.has_received_source() {
                if let Some(batch) = self.received_since(id, self.history_received_cursor.get()) {
                    self.apply_received_to_current(&batch);
                } else {
                    self.reset_received_history(id);
                }
            }
            let rows = self.text_rows.borrow_mut().take(target);
            self.render_rows(false, None, rows);
            if replay_boundary.is_none() {
                self.navigate_history(cached.view.position, false);
            }
            if self.is_demo.get() && chat.forum {
                self.render_chats();
            }
            // A complete replay can bring a cached page up to date without another RPC.
            if !self.received_gap.get()
                && self.history_refreshed.get().is_some_and(|when| {
                    self.history_metadata_revision
                        .get()
                        .is_fresh(when, revision, now)
                })
                && (self.has_newer.get()
                    || target.topic.is_some()
                    || chat.last_message_id <= self.last_loaded_id())
            {
                if visible {
                    self.schedule_visible_read();
                }
            } else {
                self.load_history(None);
            }
        } else if self.is_demo.get() {
            let (messages, has_older, _) = self.demo_history(target, None, anchor);
            self.has_newer
                .set(self.unread_boundary.get().is_some_and(|_| {
                    let newest = messages.last().map_or(0, |message| message.id);
                    self.demo_messages.borrow().get(&id).is_some_and(|history| {
                        history.iter().any(|message| {
                            message.id > newest
                                && target.topic.is_none_or(|topic| {
                                    message.topic.unwrap_or(GENERAL_TOPIC) == topic
                                })
                        })
                    })
                }));
            self.messages
                .borrow_mut()
                .extend(messages.into_iter().map(|message| (message.id, message)));
            self.loaded.set(true);
            self.has_older.set(has_older);
            self.history_revision.set(revision);
            self.history_metadata_revision.set(revision);
            self.history_refreshed.set(Some(now));
            self.render_chats();
            self.render_history(anchor.is_none() && self.unread_boundary.get().is_none());
        } else {
            self.render_history(true);
            self.load_history(None);
        }
        if visible && anchor.is_none() {
            self.focus_composer();
        }
    }

    fn read_request(&self, id: i64) -> Option<ReadRequest> {
        if self.unread_overrides.borrow().contains(&id) {
            return None;
        }
        self.client.borrow().as_ref().map(|client| ReadRequest {
            revision: client.read_revision(id),
            clear_mark: self.reading_chats.borrow().contains(&id)
                || self
                    .chats
                    .borrow()
                    .iter()
                    .any(|chat| chat.id == id && chat.unread_mark),
        })
    }

    fn change_dialog_unread(self: &Rc<Self>, id: i64, unread: bool, through: i32) {
        if self.reading_chats.borrow().contains(&id) {
            return;
        }
        self.cancel_visible_read();
        self.read_receipts
            .borrow_mut()
            .retain(|target, _| target.chat != id);
        self.unread_overrides.borrow_mut().insert(id);
        if self.is_demo.get() {
            self.apply_dialog_read(id, unread, through);
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        let revision = client.begin_read_change(id);
        let owner = Arc::downgrade(&client);
        self.reading_chats.borrow_mut().insert(id);
        self.job(
            async move {
                client
                    .set_dialog_unread(id, unread, through, revision)
                    .await
            },
            move |ui, result| {
                let owner_matches = owner.upgrade().is_some_and(|owner| {
                    ui.client
                        .borrow()
                        .as_ref()
                        .is_some_and(|client| Arc::ptr_eq(&owner, client))
                });
                if !owner_matches {
                    return;
                }
                ui.reading_chats.borrow_mut().remove(&id);
                let current = ui
                    .client
                    .borrow()
                    .as_ref()
                    .is_some_and(|client| client.read_revision(id) == revision);
                if current {
                    match result {
                        Ok(true) => ui.apply_dialog_read(id, unread, through),
                        Ok(false) => {}
                        Err(error) => {
                            ui.toast(&format!("Не удалось изменить отметку чата. {error}"))
                        }
                    }
                }
                ui.refresh_chats();
            },
        );
    }

    fn apply_dialog_read(self: &Rc<Self>, id: i64, unread: bool, through: i32) {
        self.chat_settings_revision
            .set(self.chat_settings_revision.get().wrapping_add(1));
        if !unread {
            self.unread_overrides.borrow_mut().remove(&id);
        }
        let mut withdraw = false;
        if let Some(chat) = self
            .chats
            .borrow_mut()
            .iter_mut()
            .find(|chat| chat.id == id)
        {
            if unread {
                chat.unread_mark = true;
            } else {
                chat.read_through(through);
            }
            withdraw = !chat.is_unread();
        }
        if withdraw {
            self.withdraw_chat_notification(id);
        }
        self.render_chats();
    }

    fn demo_history(
        &self,
        target: Conversation,
        before: Option<i32>,
        anchor: Option<i32>,
    ) -> (Vec<Message>, bool, bool) {
        let mut history = self.demo_messages.borrow_mut();
        let messages = history
            .entry(target.chat)
            .or_insert_with(|| demo::history(target.chat));
        let messages: Vec<_> = messages
            .iter()
            .filter(|message| {
                target
                    .topic
                    .is_none_or(|topic| message.topic.unwrap_or(GENERAL_TOPIC) == topic)
            })
            .collect();
        let end = if let Some(before) = before {
            messages.partition_point(|message| message.id < before)
        } else if anchor.is_none() && self.unread_position_pending.get() {
            let boundary = self.unread_boundary.get().unwrap_or_default();
            (messages.partition_point(|message| message.id <= boundary) + HISTORY_PAGE_SIZE - 8)
                .min(messages.len())
        } else if let Some(anchor) = anchor {
            (messages.partition_point(|message| message.id <= anchor) + HISTORY_PAGE_SIZE / 2)
                .min(messages.len())
        } else {
            messages.len()
        };
        let start = end.saturating_sub(HISTORY_PAGE_SIZE);
        (
            messages[start..end]
                .iter()
                .map(|message| (*message).clone())
                .collect(),
            start > 0,
            false,
        )
    }

    fn load_older_near_top(self: &Rc<Self>) {
        if self.history_scroll.get().is_some() || !self.has_older.get() || !self.scroll.is_mapped()
        {
            return;
        }
        let adjustment = self.scroll.vadjustment();
        let prefetch_distance = (adjustment.page_size() * 1.5).clamp(360.0, 2_400.0);
        if adjustment.value() - adjustment.lower() <= prefetch_distance {
            if self.history_refresh.get() {
                self.older_history_pending.set(true);
            } else {
                let before = self.messages.borrow().first_key_value().map(|(&id, _)| id);
                if before.is_some() {
                    self.load_history(before);
                }
            }
        }
    }

    fn continue_history(self: &Rc<Self>) {
        if self.history_refresh.get() || self.history_scroll.get().is_some() {
            return;
        }
        if self.latest_history_pending.replace(false) {
            self.load_history(None);
            return;
        }
        if self.older_history_pending.replace(false) {
            self.load_older_near_top();
        }
    }

    fn history_position(&self) -> HistoryScroll {
        let value = self.scroll.vadjustment().value();
        let mut child = self.history.first_child();
        while let Some(widget) = child {
            if let Some(id) = widget
                .widget_name()
                .strip_prefix("message-")
                .and_then(|id| id.parse().ok())
                && let Some(bounds) = widget.compute_bounds(&self.history)
                && f64::from(bounds.y() + bounds.height()) > value
            {
                return HistoryScroll::Message {
                    id,
                    offset: f64::from(bounds.y()) - value,
                };
            }
            child = widget.next_sibling();
        }
        HistoryScroll::Value(value)
    }

    fn follow_live_history(&self) -> bool {
        !self.has_newer.get()
            && self.search_anchor.get().is_none()
            && self.history_scroll.get().map_or_else(
                || self.history_at_bottom(),
                |position| matches!(position, HistoryScroll::Bottom),
            )
    }

    fn history_at_bottom(&self) -> bool {
        let adjustment = self.scroll.vadjustment();
        adjustment.upper() - adjustment.page_size() - adjustment.value() <= 1.0
    }

    fn restore_history_position(&self, position: HistoryScroll) {
        let adjustment = self.scroll.vadjustment();
        match position {
            HistoryScroll::Bottom => adjustment.set_value(adjustment.upper()),
            HistoryScroll::Value(value) => adjustment.set_value(value),
            HistoryScroll::Message { id, offset } => {
                let nearest = || {
                    let messages = self.messages.borrow();
                    messages
                        .range(id..)
                        .next()
                        .or_else(|| messages.last_key_value())
                        .map(|(&id, _)| id)
                };
                if let Some(bounds) = self
                    .message_bubble(id)
                    .or_else(|| nearest().and_then(|id| self.message_bubble(id)))
                    .and_then(|widget| widget.compute_bounds(&self.history))
                {
                    adjustment.set_value(f64::from(bounds.y()) - offset);
                }
            }
        }
    }

    fn focus_composer(self: &Rc<Self>) {
        if !self.input.is_sensitive() || self.input.grab_focus() {
            return;
        }
        let generation = self.generation.get();
        after_layout(
            &self.input,
            glib::clone!(
                #[weak(rename_to = ui)]
                self,
                move || {
                    if ui.generation.get() == generation
                        && (!ui.split.is_collapsed() || ui.split.shows_content())
                    {
                        ui.input.grab_focus();
                    }
                }
            ),
        );
    }

    fn load_history(self: &Rc<Self>, before: Option<i32>) {
        let Some(target) = self.conversation() else {
            return;
        };
        let id = target.chat;
        let client = self.client.borrow().clone();
        let demo = self.is_demo.get();
        if client.is_none() && !demo {
            return;
        }
        let preempt_older = before.is_none()
            && self
                .history_request
                .borrow()
                .as_ref()
                .is_some_and(|request| request.older);
        if self.history_refresh.get() && !preempt_older {
            if before.is_none() {
                self.latest_history_pending.set(true);
            }
            return;
        }
        if preempt_older {
            self.history_request.take();
            self.older_history_pending.set(true);
        }
        if self.loaded.get() && self.has_received_source() {
            let was_bottom = self.follow_live_history();
            if let Some(batch) = self.received_since(id, self.history_received_cursor.get()) {
                let prior = (!batch.updates.is_empty()).then(|| self.messages.borrow().clone());
                let applied = self.apply_received_to_current(&batch);
                if applied.changed {
                    if !self.split.is_collapsed() || self.split.shows_content() {
                        self.render_history_update(was_bottom, prior.as_ref());
                    } else {
                        self.received_render_pending.set(true);
                    }
                }
            } else {
                self.reset_received_history(id);
            }
        }
        if before.is_some() && self.history_refreshed.get().is_none() {
            self.latest_history_pending.set(true);
        }
        let replay_from = self.history_received_cursor.get();
        let received_stamp = self.received_stamp(id);
        let replay_from = if self.loaded.get() {
            replay_from
        } else {
            received_stamp.cursor
        };
        self.history_refresh.set(true);
        let token = Rc::new(());
        let (cancel, cancelled) = oneshot::channel();
        self.history_request.replace(Some(HistoryRequest {
            older: before.is_some(),
            token: token.clone(),
            cancel: Some(cancel),
        }));
        let force_latest = before.is_none() && self.force_latest.replace(false);
        let generation = self.generation.get();
        let anchor = self.search_anchor.get();
        let poll_revision = self.poll_revision.get();
        let revision = received_stamp.revision;
        let partial = (self.loaded.get()
            && self.has_newer.get()
            && before.is_none()
            && anchor.is_none()
            && !force_latest)
            .then(|| {
                let messages = self.messages.borrow();
                Some((
                    messages.first_key_value()?.0.saturating_sub(1),
                    *messages.last_key_value()?.0,
                    self.has_older.get(),
                ))
            })
            .flatten();
        let demo_page = demo.then(|| {
            if let Some((after, through, older)) = partial {
                let history = self.demo_messages.borrow();
                let all: Vec<_> = history
                    .get(&id)
                    .into_iter()
                    .flatten()
                    .filter(|message| {
                        message.id > after
                            && target
                                .topic
                                .is_none_or(|topic| message.topic.unwrap_or(GENERAL_TOPIC) == topic)
                    })
                    .collect();
                let covered = all.partition_point(|message| message.id <= through).max(1);
                let end = (covered.div_ceil(HISTORY_PAGE_SIZE) * HISTORY_PAGE_SIZE).min(all.len());
                (
                    all[..end]
                        .iter()
                        .map(|message| (*message).clone())
                        .collect(),
                    older,
                    end < all.len(),
                )
            } else {
                self.demo_history(target, before, anchor)
            }
        });
        #[cfg(test)]
        let response_gate = self.history_response_gate.take();
        let visible = if !force_latest
            && before.is_none()
            && anchor.is_none()
            && self.loaded.get()
            && (self.has_newer.get()
                || self.history_scroll.get().map_or_else(
                    || !self.history_at_bottom(),
                    |position| !matches!(position, HistoryScroll::Bottom),
                )) {
            match self
                .history_scroll
                .get()
                .unwrap_or_else(|| self.history_position())
            {
                HistoryScroll::Message { id, .. } => Some(id),
                _ => None,
            }
        } else {
            None
        };
        let metadata_revision = if self.has_received_source() {
            self.history_metadata_revision.get()
        } else {
            self.history_revision.get()
        };
        let keep_older =
            !force_latest && !self.received_gap.get() && revision.can_keep_older(metadata_revision);
        let requested_through = self.messages.borrow().last_key_value().map(|(&id, _)| id);
        self.older.set_sensitive(false);
        let initial_unread =
            (!force_latest && !self.loaded.get() && before.is_none() && anchor.is_none())
                .then(|| self.unread_boundary.get())
                .flatten();
        let owner = client.as_ref().map(Arc::downgrade);
        self.job(
            async move {
                let fetch = async move {
                    if let Some(page) = demo_page {
                        #[cfg(test)]
                        if let Some(gate) = response_gate {
                            let _ = gate.await;
                        }
                        if before.is_some() {
                            tokio::time::sleep(Duration::from_millis(180)).await;
                        }
                        return Ok(page);
                    }
                    let client = client.expect("Telegram history requires a client");
                    tokio::time::timeout(Duration::from_secs(25), async {
                        if let Some((after, through, older)) = partial {
                            let (messages, newer) = client
                                .refresh_history_window(target, after, through)
                                .await?;
                            return Ok((messages, older, newer));
                        }
                        if let Some(boundary) = initial_unread {
                            let (messages, older, newer) =
                                client.unread_history(target, boundary).await?;
                            return Ok((messages, older, newer));
                        }
                        if target.topic.is_none()
                            && before.is_none()
                            && let Some(anchor) = anchor
                        {
                            let (messages, older) = client.history_around(id, anchor).await?;
                            return Ok((messages, older, false));
                        }
                        let (messages, mut older) = if let Some(topic) = target.topic {
                            client
                                .forum_history(
                                    id,
                                    topic,
                                    before,
                                    anchor.filter(|_| before.is_none()),
                                )
                                .await?
                        } else {
                            client.history(id, before).await?
                        };
                        let needs_more = visible.filter(|visible| {
                            messages.first().is_some_and(|first| {
                                *visible < first.id
                                    && (!keep_older
                                        || requested_through.is_none_or(|id| id < first.id))
                            })
                        });
                        let Some(visible) = needs_more else {
                            return Ok((messages, older, false));
                        };
                        // A burst of updates can move the latest page past the loaded range.
                        // Refill the gap before replacing the part of history being read.
                        let mut pages = vec![messages];
                        while let Some(oldest) = pages.last().and_then(|page| page.first())
                            && older
                            && oldest.id > visible
                        {
                            let (page, has_older) = if let Some(topic) = target.topic {
                                client
                                    .forum_history(id, topic, Some(oldest.id), None)
                                    .await?
                            } else {
                                client.history(id, Some(oldest.id)).await?
                            };
                            older = has_older && !page.is_empty();
                            pages.push(page);
                        }
                        Ok((pages.into_iter().rev().flatten().collect(), older, false))
                    })
                    .await
                    .context("Telegram не прислал историю вовремя")?
                };
                tokio::select! {
                    _ = cancelled => anyhow::bail!("Запрос истории заменён или закрыт"),
                    result = fetch => result,
                }
            },
            move |ui, result| {
                let current = ui
                    .history_request
                    .borrow()
                    .as_ref()
                    .is_some_and(|request| Rc::ptr_eq(&request.token, &token));
                let same_owner = match &owner {
                    Some(owner) => owner.upgrade().is_some_and(|owner| {
                        ui.client
                            .borrow()
                            .as_ref()
                            .is_some_and(|client| Arc::ptr_eq(&owner, client))
                    }),
                    None => ui.client.borrow().is_none(),
                };
                if generation != ui.generation.get() || !current || !same_owner {
                    return;
                }
                ui.history_request.take();
                ui.history_refresh.set(false);
                ui.older.set_sensitive(true);
                match result {
                    Ok((mut messages, has_older, newer)) => {
                        let received = if ui.has_received_source() {
                            let batch = ui.received_since(id, replay_from);
                            let usable = batch.as_ref().is_some_and(|batch| {
                                !batch.updates.iter().any(|update| {
                                    update.cursor > received_stamp.cursor
                                        && matches!(
                                            &update.change,
                                            crate::model::ReceivedChange::Invalidate { chat }
                                                if chat.is_none_or(|chat| chat == id)
                                        )
                                })
                            });
                            if !usable {
                                ui.reset_received_history(id);
                                ui.latest_history_pending.set(true);
                                ui.older_history_pending
                                    .set(ui.older_history_pending.get() || before.is_some());
                                ui.continue_history();
                                return;
                            }
                            batch
                        } else {
                            None
                        };
                        let was_partial = ui.has_newer.get();
                        if before.is_none() {
                            ui.received_gap.set(false);
                            ui.has_newer
                                .set((initial_unread.is_some() || partial.is_some()) && newer);
                        }
                        // A result pushed while the history request was in flight can be newer than the page.
                        let recent = ui.recent_polls.borrow();
                        for message in &mut messages {
                            if let Some(poll) = &mut message.poll {
                                for (revision, update) in &*recent {
                                    if *revision > poll_revision {
                                        update.apply(id, message.id, poll);
                                    }
                                }
                            }
                        }
                        drop(recent);
                        let was_loaded = ui.loaded.replace(true);
                        if !was_loaded && initial_unread.is_some() {
                            ui.unread_position_pending.set(true);
                        }
                        let at_bottom = !was_partial
                            && ui.history_scroll.get().map_or_else(
                                || ui.history_at_bottom(),
                                |position| matches!(position, HistoryScroll::Bottom),
                            );
                        // A reader can move farther back or follow a reply
                        // while the latest page is in flight. Refresh again
                        // from that anchor instead of discarding its rows.
                        if !force_latest
                            && was_loaded
                            && !at_bottom
                            && before.is_none()
                            && partial.is_none()
                            && anchor.is_none()
                            && has_older
                            && let HistoryScroll::Message { id: reading, .. } = ui
                                .history_scroll
                                .get()
                                .unwrap_or_else(|| ui.history_position())
                            && messages.first().is_some_and(|first| {
                                reading < first.id
                                    && (!keep_older
                                        || requested_through.is_none_or(|id| id < first.id))
                            })
                            && visible.is_none_or(|requested| reading < requested)
                        {
                            ui.latest_history_pending.set(true);
                            ui.continue_history();
                            return;
                        }
                        let mut current = ui.messages.borrow_mut();
                        let prior = (was_loaded && !force_latest && before.is_none())
                            .then(|| current.clone());
                        if let Some((_, through, older)) = partial {
                            // A window refresh also reconciles deletions; keep only sends
                            // that completed after this request's snapshot.
                            current.retain(|id, _| *id > through);
                            current
                                .extend(messages.into_iter().map(|message| (message.id, message)));
                            ui.has_older.set(older);
                        } else if let Some(before) = before {
                            if ui.history_scroll.get().is_none() {
                                let adjustment = ui.scroll.vadjustment();
                                ui.prepend_scroll
                                    .set(Some((adjustment.upper(), adjustment.value())));
                            }
                            ui.has_older.set(prepend_history_page(
                                &mut current,
                                messages,
                                before,
                                has_older,
                            ));
                        } else {
                            ui.history_revision.set(revision);
                            if anchor.is_none() {
                                ui.history_refreshed.set(Some(Instant::now()));
                            }
                            let older_loaded = merge_latest_history(
                                &mut current,
                                messages,
                                has_older && keep_older,
                                requested_through,
                            );
                            if !older_loaded {
                                ui.has_older.set(has_older);
                            }
                        }
                        if let Some(batch) = &received {
                            let mut replay = batch.clone();
                            replay.updates.retain(|update| {
                                update.cursor > received_stamp.cursor
                                    || !matches!(
                                        update.change,
                                        crate::model::ReceivedChange::Invalidate { .. }
                                    )
                            });
                            let latest_window = force_latest
                                || (!was_partial
                                    && partial.is_none()
                                    && initial_unread.is_none()
                                    && anchor.is_none());
                            let applied = ui.replay_received_history(
                                target,
                                &replay,
                                latest_window,
                                &mut current,
                            );
                            ui.history_received_cursor.set(batch.through);
                            ui.history_revision.set(batch.revision);
                            ui.has_newer.set(ui.has_newer.get() || applied.newer);
                            ui.has_older.set(ui.has_older.get() || applied.older);
                            if applied.reconcile {
                                ui.history_refreshed.set(None);
                                ui.latest_history_pending.set(true);
                                if before.is_none() {
                                    ui.history_metadata_revision.set(received_stamp.revision);
                                }
                            } else if before.is_none() {
                                ui.history_metadata_revision.set(batch.revision);
                            }
                        } else if before.is_none() {
                            ui.history_metadata_revision.set(revision);
                        }
                        drop(current);
                        ui.render_history_update(
                            force_latest
                                || (anchor.is_none()
                                    && before.is_none()
                                    && initial_unread.is_none()
                                    && (!was_loaded || at_bottom)),
                            prior.as_ref(),
                        );
                    }
                    Err(error) => {
                        ui.older_history_pending.set(false);
                        if !ui.loaded.get() {
                            while let Some(child) = ui.history.first_child() {
                                ui.history.remove(&child);
                            }
                            let message = label("Не удалось загрузить историю", "dim-label");
                            message.set_halign(gtk::Align::Center);
                            ui.history.append(&message);
                            let retry = gtk::Button::with_label("Повторить загрузку");
                            retry.set_halign(gtk::Align::Center);
                            retry.connect_clicked(glib::clone!(
                                #[weak]
                                ui,
                                move |_| ui.load_history(None)
                            ));
                            ui.history.append(&retry);
                        }
                        ui.toast(&format!("Не удалось загрузить историю. {error}"));
                    }
                }
                ui.continue_history();
            },
        );
    }

    fn set_receipt(label: &gtk::Label, read: bool) {
        let title = if read {
            "Прочитано"
        } else {
            "Отправлено"
        };
        label.set_text(if read { "✓✓" } else { "✓" });
        label.set_tooltip_text(Some(title));
        label.update_property(&[gtk::accessible::Property::Label(title)]);
    }

    fn update_receipts(&self, through: i32) {
        let mut bubble = self.history.first_child();
        while let Some(row) = bubble {
            if let Some(mark) = row
                .last_child()
                .and_then(|footer| footer.last_child())
                .and_downcast::<gtk::Label>()
                && let Some(id) = mark
                    .widget_name()
                    .strip_prefix("receipt-")
                    .and_then(|id| id.parse::<i32>().ok())
            {
                Self::set_receipt(&mark, id <= through);
            }
            bubble = row.next_sibling();
        }
    }

    fn render_history(self: &Rc<Self>, bottom: bool) {
        self.render_history_update(bottom, None);
    }

    fn render_history_update(
        self: &Rc<Self>,
        bottom: bool,
        prior: Option<&BTreeMap<i32, Message>>,
    ) {
        self.render_rows(bottom, prior, Default::default());
    }

    fn render_rows(
        self: &Rc<Self>,
        bottom: bool,
        prior: Option<&BTreeMap<i32, Message>>,
        mut cached: text_rows::Rows,
    ) {
        self.retain_bot_requests();
        self.sync_bot_reply_from_messages();
        if bottom && self.has_newer.get() && self.loaded.get() {
            // A send from an unread window must fetch the intervening latest page,
            // rather than appending a far-away outgoing message across a gap.
            self.jump_to_latest();
            return;
        }
        self.arm_poll_deadline();
        let position = if bottom {
            HistoryScroll::Bottom
        } else {
            self.history_scroll
                .get()
                .unwrap_or_else(|| self.history_position())
        };
        self.set_history_position(position);
        if self.inline_audio.borrow().as_ref().is_some_and(|audio| {
            let AudioOrigin::Message(chat, id) = audio.origin else {
                return false;
            };
            if self.selection.get() != Some(chat) || !self.loaded.get() {
                return false;
            }
            self.messages.borrow().get(&id).is_none_or(|message| {
                message.ephemeral
                    || message.playback != Some(audio.media)
                    || !self.media_visible(message)
            })
        }) {
            self.stop_audio();
        }
        let prepending = self.prepend_scroll.get().is_some();
        // A live append only needs the previous sender and date. Do not even
        // detach the separators or rebuild media in the unchanged prefix.
        let tail = prior.and_then(|old| {
            let (_, last) = old.last_key_value()?;
            let messages = self.messages.borrow();
            (self.older.parent().is_some() == self.has_older.get()
                && !self.unread_position_pending.get()
                && !self.scroll_to_search_result.get()
                && !self.received_render_pending.get()
                && last.album.is_none()
                && messages.iter().take(old.len()).eq(old.iter()))
            .then_some(last)
        });
        let mut retained = BTreeMap::new();
        let mut child = self.history.first_child().filter(|_| tail.is_none());
        while let Some(widget) = child {
            child = widget.next_sibling();
            let id = widget
                .widget_name()
                .strip_prefix("message-")
                .and_then(|id| id.parse::<i32>().ok());
            if (prepending || prior.is_some())
                && let Some(id) = id
            {
                retained.insert(id, widget);
            } else if (!prepending && prior.is_none())
                || widget != self.older.clone().upcast::<gtk::Widget>()
                || !self.has_older.get()
            {
                self.history.remove(&widget);
            }
        }
        if tail.is_none() {
            self.audio_cards
                .borrow_mut()
                .retain(|id, _| retained.contains_key(id));
        }
        let first_retained = retained.first_key_value().map(|(&id, _)| id);
        let mut previous = self.history.last_child().filter(|_| tail.is_some());
        let mut place = |widget: &gtk::Widget| {
            if widget.parent().is_some() {
                if widget.prev_sibling() != previous {
                    self.history.reorder_child_after(widget, previous.as_ref());
                }
            } else {
                self.history.insert_child_after(widget, previous.as_ref());
            }
            previous = Some(widget.clone());
        };
        if tail.is_none() && self.has_older.get() {
            place(self.older.upcast_ref());
        }
        let messages = self.messages.borrow();
        let own_name = self.own_name.borrow();
        self.revealed_spoilers
            .borrow_mut()
            .retain(|id, _| messages.contains_key(id));
        self.revealed_media_spoilers
            .borrow_mut()
            .retain(|id, media| {
                messages
                    .get(id)
                    .is_some_and(|message| message.media_spoiler == Some(*media))
            });
        if messages.is_empty() {
            let text = if self.loaded.get() {
                "Нет сообщений"
            } else {
                "Загрузка…"
            };
            let status = label(text, "dim-label");
            status.set_halign(gtk::Align::Center);
            place(status.upcast_ref());
        }
        let mut unread_placed = tail.is_some()
            && self.unread_boundary.get().is_some_and(|boundary| {
                prior.is_some_and(|old| {
                    old.values()
                        .rev()
                        .take_while(|m| m.id > boundary)
                        .any(|m| !m.outgoing)
                })
            });
        let receipt_chat = self.selection.get().and_then(|id| self.chat_view(id));
        let mut previous_day = tail
            .and_then(|m| glib::DateTime::from_unix_local(m.timestamp).ok())
            .and_then(|time| time.format("%x").ok());
        let mut previous = tail;
        let start = tail.map_or(std::ops::Bound::Unbounded, |last| {
            std::ops::Bound::Excluded(last.id)
        });
        let mut remaining = messages
            .range((start, std::ops::Bound::Unbounded))
            .map(|(_, item)| item)
            .peekable();
        while let Some(message) = remaining.next() {
            let mut group = vec![message];
            if let Some(album) = message.album {
                while let Some(item) = remaining.next_if(|item| item.album == Some(album)) {
                    group.push(item);
                }
            }
            let selected = group
                .iter()
                .any(|item| self.search_anchor.get() == Some(item.id));
            if selected && self.scroll_to_search_result.replace(false) {
                self.navigate_history(
                    HistoryScroll::Message {
                        id: message.id,
                        offset: 0.0,
                    },
                    true,
                );
            }
            let timestamp = glib::DateTime::from_unix_local(message.timestamp).ok();
            let day = timestamp.as_ref().and_then(|time| time.format("%x").ok());
            let mut continuation = day.is_some()
                && day == previous_day
                && previous.is_some_and(|last| {
                    last.sender_peer.is_some()
                        && last.sender_peer == message.sender_peer
                        && last.outgoing == message.outgoing
                        && last.topic == message.topic
                        && !last.forwarded
                        && !message.forwarded
                        && (0..=300).contains(&message.timestamp.saturating_sub(last.timestamp))
                });
            for item in &group {
                if !item.ephemeral {
                    if item.unread_reaction {
                        self.activity.enqueue(true, item.id);
                    }
                    if item.unread_mention {
                        self.activity.enqueue(false, item.id);
                    }
                }
            }
            previous = group.last().copied();
            if day != previous_day {
                let separator = label(day.as_deref().unwrap_or(""), "history-date");
                separator.set_halign(gtk::Align::Center);
                place(separator.upcast_ref());
                previous_day = day;
            }
            if !unread_placed
                && self.unread_boundary.get().is_some_and(|boundary| {
                    group
                        .iter()
                        .any(|message| !message.outgoing && message.id > boundary)
                })
            {
                let divider = label("Непрочитанные сообщения", "dim-label");
                divider.set_widget_name("unread-divider");
                divider.set_halign(gtk::Align::Center);
                place(divider.upcast_ref());
                unread_placed = true;
                continuation = false;
                if self.unread_position_pending.replace(false) {
                    self.navigate_history(
                        HistoryScroll::Message {
                            id: message.id,
                            offset: 40.0,
                        },
                        false,
                    );
                }
            }
            // Older-page merging never edits existing models. Retain their rows,
            // unless a newly loaded reply or an album boundary changes the row.
            let reply_loaded = group.iter().any(|item| {
                item.reply_to.is_some_and(|reply| {
                    first_retained.is_some_and(|first| reply < first)
                        && messages.contains_key(&reply)
                })
            });
            if let Some((model, row)) = cached.remove(&message.id)
                && model == *message
                && !selected
                && row.parent().is_none()
                && row.has_css_class("continuation") == continuation
            {
                place(&row);
                continue;
            }
            if let Some(row) = retained.remove(&message.id) {
                // A reply renders its source too. Rebuild albums as a unit,
                // since a removed member may no longer occur in this group.
                let unchanged = prior.is_none_or(|old| {
                    message.album.is_none()
                        && message.poll.is_none()
                        && old.get(&message.id) == Some(message)
                        && message
                            .reply_to
                            .is_none_or(|id| old.get(&id) == messages.get(&id))
                });
                if unchanged
                    && !reply_loaded
                    && row.has_css_class("continuation") == continuation
                    && row.has_css_class("search-result") == selected
                {
                    place(&row);
                    continue;
                }
                self.audio_cards.borrow_mut().remove(&message.id);
                self.history.remove(&row);
            }
            let bubble = gtk::Box::new(gtk::Orientation::Vertical, 4);
            bubble.set_vexpand(false);
            bubble.set_valign(gtk::Align::Start);
            bubble.add_css_class("message-bubble");
            bubble.set_widget_name(&format!("message-{}", message.id));
            if selected {
                bubble.add_css_class("search-result");
            }
            if message.outgoing {
                bubble.add_css_class("outgoing");
            }
            if message.attachment.is_none() && message.poll.is_none() && message.sticker.is_none() {
                if message.outgoing {
                    bubble.set_margin_start(20);
                } else {
                    bubble.set_margin_end(20);
                }
            }
            bubble.set_halign(if message.outgoing {
                gtk::Align::End
            } else {
                gtk::Align::Start
            });
            if continuation {
                bubble.add_css_class("continuation");
            } else if !message.self_authored || !message.outgoing {
                let author = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                let sender = message.displayed_sender(own_name.as_deref());
                let avatar = adw::Avatar::new(24, Some(sender), true);
                let photo = if message.self_authored {
                    self.own_avatar.get().unwrap_or(message.sender_avatar)
                } else {
                    message.sender_avatar
                };
                if let Some(photo) = photo {
                    self.load_avatar(&avatar, ChatImage::Avatar(photo));
                }
                author.append(&avatar);
                let name = label(sender, "message-name");
                name.set_ellipsize(gtk::pango::EllipsizeMode::End);
                if let Some((sender, target)) = message
                    .sender_peer
                    .filter(|id| *id > 0)
                    .zip(self.conversation())
                {
                    let button = gtk::Button::builder().child(&name).has_frame(false).build();
                    button.set_widget_name(&format!("message-sender-{}", message.id));
                    button.set_tooltip_text(Some("Открыть профиль отправителя"));
                    button.add_css_class("flat");
                    button.add_css_class("message-author-button");
                    let id = message.id;
                    button.connect_clicked(glib::clone!(
                        #[weak(rename_to = ui)]
                        self,
                        move |_| {
                            if ui.conversation() == Some(target)
                                && ui
                                    .messages
                                    .borrow()
                                    .get(&id)
                                    .is_some_and(|message| message.sender_peer == Some(sender))
                            {
                                ui.open_profile_source(
                                    sender,
                                    Some(ProfileSource::MessageSender {
                                        target,
                                        message: id,
                                    }),
                                );
                            }
                        }
                    ));
                    author.append(&button);
                } else {
                    author.append(&name);
                }
                bubble.append(&author);
            }
            if message.forwarded {
                bubble.append(&label("Пересланное сообщение", "dim-label"));
            }
            if group.iter().any(|item| item.pinned) {
                bubble.append(&label("Закреплено", "dim-label"));
            }
            if let Some(id) = message.reply_to {
                let original = messages.get(&id).map(Message::reply_preview);
                let preview = message.reply_preview.as_ref().or(original.as_ref());
                let (quote, author, excerpt) = reply_quote();
                author.set_text(
                    original
                        .as_ref()
                        .and_then(|item| item.displayed_sender(own_name.as_deref()))
                        .or_else(|| {
                            preview.and_then(|item| item.displayed_sender(own_name.as_deref()))
                        })
                        .unwrap_or("Исходное сообщение"),
                );
                excerpt.set_text(preview.map_or("", |item| item.text.as_str()));
                excerpt.set_visible(preview.is_some());
                if let Some(chat) = self.selection.get() {
                    let button = gtk::Button::builder().child(&quote).build();
                    button.add_css_class("flat");
                    button.add_css_class("reply-link");
                    button.connect_clicked(glib::clone!(
                        #[weak(rename_to = ui)]
                        self,
                        move |_| ui.open_reply(chat, id)
                    ));
                    bubble.append(&button);
                }
            } else if let Some(preview) = &message.reply_preview {
                let (quote, author, excerpt) = reply_quote();
                author.set_text("Цитата");
                excerpt.set_text(&preview.text);
                bubble.append(&quote);
            }
            let is_album = group.len() > 1;
            let photo_album = is_album
                && group.iter().all(|item| {
                    item.photo_preview || matches!(item.playback, Some(PlayableMedia::Video { .. }))
                });
            if let Some(chat) = self.selection.get() {
                if photo_album {
                    let grid =
                        crate::media_collage::MediaCollage::new(group.iter().filter_map(|item| {
                            self.attachment_widget(chat, item, true).map(|widget| {
                                let dimensions = item.media_dimensions.or(match item.playback {
                                    Some(PlayableMedia::Video { width, height, .. }) => {
                                        Some((width, height))
                                    }
                                    _ => None,
                                });
                                (widget, dimensions)
                            })
                        }));
                    bubble.append(&grid);
                    for item in group.iter().filter(|item| !item.text.is_empty()) {
                        self.append_message_text(&bubble, item);
                    }
                } else {
                    for item in &group {
                        if let Some(widget) = self.attachment_widget(chat, item, is_album) {
                            bubble.append(&widget);
                        }
                        if let Some(poll) = &item.poll {
                            bubble.append(&self.poll_card(chat, item.id, poll));
                        }
                        if let Some(sticker) = &item.sticker {
                            bubble.append(&self.sticker_card(
                                chat,
                                item.id,
                                sticker,
                                item.playback,
                            ));
                        }
                        self.append_message_text(&bubble, item);
                    }
                }
            }
            if let Some(chat) = self.selection.get() {
                for item in &group {
                    if let Some(keyboard) = self.inline_bot_keyboard(chat, item) {
                        bubble.append(&keyboard);
                    }
                }
            }
            let mut time = timestamp
                .and_then(|time| time.format("%H:%M").ok())
                .unwrap_or_default();
            if message.edited {
                time = format!("Изменено · {time}").into();
            }
            let time = label(&time, "message-time");
            time.add_css_class("dim-label");
            let footer = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            footer.set_halign(gtk::Align::End);
            if let Some(target) = self.conversation()
                && group.iter().any(|item| !item.reactions.is_empty())
            {
                let reactions = gtk::FlowBox::builder()
                    .selection_mode(gtk::SelectionMode::None)
                    .min_children_per_line(1)
                    .column_spacing(4)
                    .build();
                for item in &group {
                    for reaction in &item.reactions {
                        let chip = self.reaction_chip(target, item, reaction);
                        reactions.insert(&chip, -1);
                    }
                }
                bubble.append(&reactions);
            }
            if let Some(chat) = self.selection.get() {
                self.connect_message_menu(&bubble, chat, message.id);
            }
            footer.append(&time);
            if message.outgoing
                && message.self_authored
                && message.id > 0
                && let Some(chat) = receipt_chat
                    .as_ref()
                    .filter(|c| !c.saved_messages && !c.broadcast && !c.forum)
            {
                let last = group.last().unwrap().id;
                let mark = label("", "receipt");
                mark.set_widget_name(&format!("receipt-{last}"));
                Self::set_receipt(&mark, last <= chat.read_outbox_max_id);
                footer.append(&mark);
            }
            bubble.append(&footer);
            place(bubble.upcast_ref());
        }
        self.refresh_audio_order();
        self.rendered_through
            .set(messages.last_key_value().map_or(0, |(&id, _)| id));
        self.received_render_pending.set(false);
        // The dialog unread count may predate a deletion. Never inherit the
        // previous chat's adjustment when this page has no matching row.
        if self.unread_position_pending.replace(false) {
            self.navigate_history(
                if self.has_newer.get() {
                    HistoryScroll::Value(0.0)
                } else {
                    HistoryScroll::Bottom
                },
                false,
            );
        }
        self.latest
            .set_visible(self.has_newer.get() || self.search_anchor.get().is_some());
        for row in retained.into_values() {
            self.history.remove(&row);
        }
        if let Some((upper, _)) = self.prepend_scroll.get()
            && let Some(viewport) = self.history.parent().and_downcast::<gtk::Viewport>()
        {
            let adjustment = self.scroll.vadjustment();
            let (minimum_width, _, _, _) = self.history.measure(gtk::Orientation::Horizontal, -1);
            let (minimum_height, _, _, _) = self.history.measure(
                gtk::Orientation::Vertical,
                viewport.width().max(minimum_width),
            );
            let expected_upper = f64::from(minimum_height).max(adjustment.page_size());
            // GtkViewport allocates from minimum requests. Set its extent before
            // allocation: a bounds-change callback during allocation is one paint late.
            if expected_upper != upper {
                adjustment.set_upper(expected_upper);
            }
        }
    }

    fn set_history_position(self: &Rc<Self>, position: HistoryScroll) {
        if self.history_scroll.get().is_some() {
            self.history_scroll.set(Some(position));
            return;
        }
        self.schedule_history_position(position, true, false);
    }

    // An explicit destination supersedes any restore, even in the same chat.
    fn navigate_history(self: &Rc<Self>, position: HistoryScroll, center: bool) {
        self.prepend_scroll.set(None);
        self.schedule_history_position(position, false, center);
    }

    fn schedule_history_position(
        self: &Rc<Self>,
        position: HistoryScroll,
        track_motion: bool,
        center: bool,
    ) {
        let epoch = self.scroll_epoch.get().wrapping_add(1);
        self.scroll_epoch.set(epoch);
        self.history_scroll.set(Some(position));
        if let Some(viewport) = self.history.parent().and_downcast::<gtk::Viewport>() {
            viewport.set_scroll_to_focus(false);
        }
        let adjustment = self.scroll.vadjustment();
        let generation = self.generation.get();
        // Only track motion in an existing conversation. A prepend adjusts
        // the viewport by the height of the inserted page before the first
        // paint, and initial/search navigation supplies its own destination.
        let last_value = Cell::new(
            (track_motion
                && matches!(position, HistoryScroll::Message { .. })
                && self.prepend_scroll.get().is_none()
                && !self.unread_position_pending.get()
                && !self.scroll_to_search_result.get())
            .then(|| adjustment.value()),
        );
        let frame = Cell::new(0);
        let animation = Cell::new(None::<(i64, f64)>);
        let animate = center && self.history.settings().is_gtk_enable_animations();
        self.history.add_tick_callback(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            #[upgrade_or]
            glib::ControlFlow::Break,
            move |_, clock| {
                if ui.generation.get() != generation || ui.scroll_epoch.get() != epoch {
                    return glib::ControlFlow::Break;
                }
                frame.set(frame.get() + 1);
                if frame.get() == 1 {
                    return glib::ControlFlow::Continue;
                }
                ui.prepend_scroll.set(None);
                if let Some(mut position) = ui.history_scroll.get() {
                    if center
                        && (frame.get() == 2 || animation.get().is_some())
                        && let HistoryScroll::Message { id, ref mut offset } = position
                        && let Some(bounds) = ui
                            .message_bubble(id)
                            .and_then(|row| row.compute_bounds(&ui.history))
                    {
                        // Keep the destination attached to the message, even
                        // if media above it changes size during the transition.
                        *offset =
                            ((adjustment.page_size() - f64::from(bounds.height())) / 2.0).max(0.0);
                        let page = adjustment.page_size();
                        let limit = (adjustment.upper() - page).max(adjustment.lower());
                        let target =
                            (f64::from(bounds.y()) - *offset).clamp(adjustment.lower(), limit);
                        ui.history_scroll.set(Some(position));
                        if animate && page > 0.0 {
                            let now = clock.frame_time();
                            let (start, distance) = animation.get().unwrap_or_else(|| {
                                (now, (adjustment.value() - target).clamp(-page, page))
                            });
                            let progress = ((now - start) as f64 / 180_000.0).clamp(0.0, 1.0);
                            let moved = last_value.get().is_some_and(|value| {
                                (adjustment.value() - value.clamp(adjustment.lower(), limit)).abs()
                                    > 0.5
                            });
                            if moved {
                                // A manual scroll interrupts the animation at the current row.
                                position = ui.history_position();
                                last_value.set(None);
                            } else if progress < 1.0 && distance.abs() > 1.0 {
                                animation.set(Some((start, distance)));
                                adjustment.set_value(target + distance * (1.0 - progress).powi(3));
                                last_value.set(Some(adjustment.value()));
                                return glib::ControlFlow::Continue;
                            }
                        }
                    }
                    // A wheel, scrollbar or kinetic scroll can move the view
                    // between ticks. Carry that distance into both restores.
                    if let HistoryScroll::Message { ref mut offset, .. } = position
                        && let Some(previous) = last_value.get()
                    {
                        let limit =
                            (adjustment.upper() - adjustment.page_size()).max(adjustment.lower());
                        *offset -= adjustment.value() - previous.clamp(adjustment.lower(), limit);
                        ui.history_scroll.set(Some(position));
                    }
                    ui.restore_history_position(position);
                    last_value.set(Some(adjustment.value()));
                    // On Wayland the initial configure can reflow rows during
                    // this frame's layout, after the tick. Keep the anchor
                    // pending through that layout before enabling read tracking.
                    if frame.get() == 2 && !matches!(position, HistoryScroll::Value(_)) {
                        return glib::ControlFlow::Continue;
                    }
                }
                ui.history_scroll.set(None);
                if let Some(viewport) = ui.history.parent().and_downcast::<gtk::Viewport>() {
                    viewport.set_scroll_to_focus(true);
                    // GTK can consume an allocation queued by the adjustment during the
                    // current layout. Apply the final offset even if the value is unchanged.
                    viewport.queue_allocate();
                }
                if adjustment.upper() - adjustment.page_size() <= adjustment.lower() {
                    ui.older_history_pending.set(true);
                }
                ui.continue_history();
                ui.schedule_visible_read();
                glib::ControlFlow::Break
            }
        ));
    }

    fn message_bubble(&self, id: i32) -> Option<gtk::Widget> {
        let messages = self.messages.borrow();
        let first = messages
            .get(&id)
            .and_then(|message| message.album)
            .map_or(id, |album| {
                messages
                    .range(..id)
                    .rev()
                    .take_while(|(_, item)| item.album == Some(album))
                    .last()
                    .map_or(id, |(&id, _)| id)
            });
        let name = format!("message-{first}");
        let mut child = self.history.first_child();
        while let Some(candidate) = child {
            if candidate.widget_name() == name {
                return Some(candidate);
            }
            child = candidate.next_sibling();
        }
        None
    }

    fn open_reply(self: &Rc<Self>, chat: i64, id: i32) {
        if self.selection.get() != Some(chat) {
            return;
        }
        if !self.messages.borrow().contains_key(&id) {
            if self.selected_topic.borrow().is_some() {
                self.open_forum_message(chat, None, id);
            } else {
                self.reopen_conversation(Some(id));
            }
            return;
        }
        let Some(bubble) = self.message_bubble(id) else {
            return;
        };
        self.navigate_history(HistoryScroll::Message { id, offset: 0.0 }, true);
        bubble.grab_focus();
        bubble.add_css_class("reply-target");
        glib::timeout_add_local_once(
            Duration::from_millis(850),
            glib::clone!(
                #[weak]
                bubble,
                move || bubble.remove_css_class("reply-target")
            ),
        );
    }

    fn attachment_widget(
        self: &Rc<Self>,
        chat: i64,
        message: &Message,
        in_album: bool,
    ) -> Option<gtk::Widget> {
        if message.sticker.is_some() {
            return None;
        }
        if let Some(media) = message.media_spoiler
            && self.revealed_media_spoilers.borrow().get(&message.id) != Some(&media)
        {
            let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
            container.set_widget_name(&format!("media-spoiler-{}", message.id));
            let title = gtk::Label::builder()
                .label("Показать медиа со спойлером")
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .build();
            let show = gtk::Button::builder()
                .child(&title)
                .height_request(if in_album { 0 } else { 92 })
                .vexpand(in_album)
                .build();
            show.update_property(&[gtk::accessible::Property::Label(
                "Показать медиа со спойлером",
            )]);
            container.append(&show);
            let id = message.id;
            show.connect_clicked(glib::clone!(
                #[weak(rename_to = ui)]
                self,
                #[weak]
                container,
                move |_| {
                    if ui.selection.get() != Some(chat) {
                        return;
                    }
                    let Some(message) = ui.messages.borrow().get(&id).cloned() else {
                        return;
                    };
                    // A stale reveal action must not expose replacement media.
                    if message.media_spoiler != Some(media) {
                        return;
                    }
                    ui.revealed_media_spoilers.borrow_mut().insert(id, media);
                    if let Some(widget) = ui.attachment_widget(chat, &message, in_album) {
                        if in_album {
                            widget.set_valign(gtk::Align::Fill);
                            widget.set_vexpand(true);
                        }
                        while let Some(child) = container.first_child() {
                            container.remove(&child);
                        }
                        container.append(&widget);
                    }
                }
            ));
            return Some(container.upcast());
        }
        let id = message.id;
        let playback = message.playback.filter(|_| !message.ephemeral);
        if let Some(media @ (PlayableMedia::Audio | PlayableMedia::Voice)) = playback {
            let (card, content, cover) = crate::audio::AudioCard::new(
                media,
                message.audio.as_ref().unwrap_or(&Default::default()),
                message.attachment.as_deref(),
                media == PlayableMedia::Audio && message.thumbnail.is_some(),
            );
            if media == PlayableMedia::Audio
                && let Some(thumbnail) = message.thumbnail
            {
                self.load_chat_image(
                    ChatImage::attachment(chat, id, thumbnail),
                    glib::clone!(
                        #[weak]
                        cover,
                        move |texture: &gtk::gdk::Texture| cover.set_paintable(Some(texture))
                    ),
                );
            }
            card.connect_play(glib::clone!(
                #[weak(rename_to = ui)]
                self,
                move || ui.open_playback(chat, id, media)
            ));
            card.connect_seek(glib::clone!(
                #[weak(rename_to = ui)]
                self,
                move |fraction| {
                    if let Some(audio) = ui.inline_audio.borrow().as_ref()
                        && audio.origin == AudioOrigin::Message(chat, id)
                    {
                        audio.player.seek(fraction);
                    }
                }
            ));
            content.set_widget_name(&format!("attachment-{id}"));
            if let Some(audio) = self.inline_audio.borrow().as_ref()
                && audio.origin == AudioOrigin::Message(chat, id)
            {
                audio.player.attach(card.clone());
            }
            self.audio_cards.borrow_mut().insert(id, card);
            return Some(content.upcast());
        }
        let visual = !message.ephemeral
            && (message.photo_preview || matches!(playback, Some(PlayableMedia::Video { .. })));
        if !visual {
            let name = message.attachment.clone()?;
            let button = gtk::Button::new();
            button.set_widget_name(&format!("attachment-{id}"));
            button.add_css_class("document-card");
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            let icon = gtk::Image::from_icon_name("mail-attachment-symbolic");
            icon.set_pixel_size(28);
            if message.ephemeral {
                icon.set_icon_name(Some("alarm-symbolic"));
                if let Some(bytes) = message.inline_preview.clone() {
                    icon.set_pixel_size(64);
                    let weak = icon.downgrade();
                    self.job(
                        async move {
                            tokio::task::spawn_blocking(move || {
                                chat_tools::decode_log_image(&bytes)
                            })
                            .await?
                        },
                        move |_, result| {
                            if let (Some(icon), Ok(image)) = (weak.upgrade(), result) {
                                icon.set_paintable(Some(&chat_tools::log_texture(image)));
                                icon.set_tooltip_text(Some("Миниатюра одноразового вложения"));
                            }
                        },
                    );
                }
            } else if let Some(thumbnail) = message.thumbnail {
                self.load_chat_image(
                    ChatImage::attachment(chat, id, thumbnail),
                    glib::clone!(
                        #[weak]
                        icon,
                        move |texture: &gtk::gdk::Texture| icon.set_paintable(Some(texture))
                    ),
                );
            }
            row.append(&icon);
            let filename = label(&name, "document-name");
            filename.set_xalign(0.0);
            filename.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            filename.set_max_width_chars(30);
            filename.set_hexpand(true);
            row.append(&filename);
            let action = gtk::Image::new();
            row.append(&action);
            button.set_child(Some(&row));
            let generation = self.generation.get();
            let open = self
                .saved_documents
                .borrow()
                .get(&(chat, id))
                .is_some_and(|(n, _)| n == &name);
            set_document_action(&button, &name, open);
            button.connect_clicked(glib::clone!(
                #[weak(rename_to=ui)]
                self,
                move |button| {
                    if ui.generation.get() != generation || !button.is_mapped() {
                        return;
                    }
                    let saved = ui.saved_documents.borrow().get(&(chat, id)).cloned();
                    if let Some((original, path)) = saved
                        && original == name
                    {
                        if !safe_document(&path) {
                            ui.saved_documents.borrow_mut().remove(&(chat, id));
                            set_document_action(button, &name, false);
                            ui.toast("Файл недоступен. Сохраните вложение ещё раз");
                            return;
                        }
                        ui.launch_document(path);
                    } else {
                        ui.save_file(chat, id, name.clone());
                    }
                }
            ));
            return Some(button.upcast());
        }
        let preview = gtk::Stack::new();
        preview.set_vexpand(false);
        let picture = gtk::Picture::builder()
            .content_fit(if in_album {
                gtk::ContentFit::Cover
            } else {
                gtk::ContentFit::Contain
            })
            .can_shrink(true)
            .build();
        picture.update_property(&[gtk::accessible::Property::Label("Миниатюра вложения")]);
        let fallback = gtk::Image::from_icon_name(if playback.is_some() {
            "media-playback-start-symbolic"
        } else {
            "image-x-generic-symbolic"
        });
        fallback.set_pixel_size(48);
        let item_name = format!("attachment-{id}");
        preview.set_hhomogeneous(false);
        preview.set_vhomogeneous(false);
        preview.add_child(&fallback);
        preview.add_child(&picture);
        preview.set_visible_child(&fallback);
        if let Some(media) = message.thumbnail {
            self.load_chat_image(
                ChatImage::attachment(chat, id, media),
                glib::clone!(
                    #[weak]
                    picture,
                    #[weak]
                    preview,
                    move |texture: &gtk::gdk::Texture| {
                        picture.set_paintable(Some(texture));
                        preview.set_visible_child(&picture);
                    }
                ),
            );
        }
        let preview_area = gtk::Overlay::new();
        if !in_album {
            let dimensions = message.media_dimensions.or(match playback {
                Some(PlayableMedia::Video { width, height, .. }) => Some((width, height)),
                _ => None,
            });
            preview_area.set_child(Some(&crate::media_preview_frame::MediaPreviewFrame::new(
                &preview, dimensions,
            )));
        } else {
            preview_area.set_child(Some(&preview));
        }
        if let Some(PlayableMedia::Video { duration, size, .. }) = playback {
            let duration = duration.map(|seconds| {
                crate::playback_controls::time_label(i64::from(seconds) * 1_000_000)
            });
            let size = (size > 0).then(|| glib::format_size(size).to_string());
            let info = duration
                .into_iter()
                .chain(size)
                .collect::<Vec<_>>()
                .join(" · ");
            if !info.is_empty() {
                let details = label(&info, "video-meta");
                details.set_ellipsize(gtk::pango::EllipsizeMode::End);
                details.set_halign(gtk::Align::Start);
                details.set_valign(gtk::Align::End);
                details.set_can_target(false);
                preview_area.add_overlay(&details);
            }
        }
        let button = gtk::Button::builder().child(&preview_area).build();
        button.add_css_class("flat");
        button.add_css_class("attachment-preview");
        if !in_album {
            button.set_halign(gtk::Align::Start);
            button.set_overflow(gtk::Overflow::Hidden);
        }
        button.set_vexpand(false);
        button.set_valign(gtk::Align::Start);
        button.update_property(&[gtk::accessible::Property::Label(
            playback.map_or("Открыть фото", PlayableMedia::open_label),
        )]);
        button.connect_clicked(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            move |_| {
                if let Some(media) = playback {
                    ui.open_playback(chat, id, media);
                } else {
                    ui.open_photo_preview(chat, id);
                }
            }
        ));
        button.set_widget_name(&item_name);
        Some(button.upcast())
    }

    fn load_avatar(self: &Rc<Self>, avatar: &adw::Avatar, image: ChatImage) {
        self.load_chat_image(
            image,
            glib::clone!(
                #[weak]
                avatar,
                move |texture: &gtk::gdk::Texture| avatar.set_custom_image(Some(texture))
            ),
        );
    }

    fn load_chat_image(
        self: &Rc<Self>,
        image: ChatImage,
        show: impl FnOnce(&gtk::gdk::Texture) + 'static,
    ) {
        #[cfg(test)]
        if let Some(gate) = self.image_response_gate.borrow_mut().as_mut() {
            gate.entry(image).or_default().push(Box::new(show));
            return;
        }
        if self.is_demo.get() {
            let selected = match image {
                ChatImage::Attachment { chat, message, .. } => {
                    self.demo_poll_attachment(chat, message)
                }
                _ => None,
            };
            if let Some(media) = selected {
                let Some(preview) = media.preview() else {
                    return;
                };
                if let Ok(texture) = gtk::gdk::Texture::from_bytes(&glib::Bytes::from(preview))
                    && let Some(texture) = scaled_thumbnail(&texture)
                {
                    show(&texture);
                }
                return;
            }

            if matches!(image, ChatImage::Sticker(_)) {
                show(&crate::stickers::demo_texture());
                return;
            }
            if let Some((avatar, texture)) = self.demo_photo.borrow().as_ref()
                && image == ChatImage::Avatar(*avatar)
            {
                show(texture);
                return;
            }
            let texture = self.demo_image.get_or_init(demo_texture);
            if matches!(image, ChatImage::Attachment { .. }) {
                if let Some(thumbnail) = scaled_thumbnail(texture.upcast_ref()) {
                    show(&thumbnail);
                }
            } else {
                show(texture.upcast_ref());
            }
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        self.load_cached_image(image, async move { client.chat_image(image).await }, show);
    }

    fn load_cached_image(
        self: &Rc<Self>,
        image: ChatImage,
        fetch: impl Future<Output = Result<Vec<u8>>> + Send + 'static,
        show: impl FnOnce(&gtk::gdk::Texture) + 'static,
    ) {
        let mut cache = self.images.borrow_mut();
        match cache.get_mut(&image) {
            Some(ImageCacheEntry::Ready(texture)) => show(texture),
            Some(ImageCacheEntry::Loading(targets)) => targets.push(Box::new(show)),
            Some(ImageCacheEntry::Unavailable(retry_after)) if Instant::now() < *retry_after => {}
            _ => {
                if cache.len() >= 256
                    && let Some(key) = cache.iter().find_map(|(key, entry)| {
                        (!matches!(entry, ImageCacheEntry::Loading(_))).then_some(*key)
                    })
                {
                    cache.remove(&key);
                }
                cache.insert(image, ImageCacheEntry::Loading(vec![Box::new(show)]));
                drop(cache);
                self.job(fetch, move |ui, result| {
                    let mut cache = ui.images.borrow_mut();
                    let Some(ImageCacheEntry::Loading(targets)) = cache.remove(&image) else {
                        return;
                    };
                    let texture = result.ok().and_then(|bytes| {
                        let texture =
                            gtk::gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)).ok()?;
                        match image {
                            ChatImage::Avatar(_) | ChatImage::Sticker(_) => Some(texture),
                            ChatImage::Attachment { .. } => scaled_thumbnail(&texture),
                        }
                    });
                    if let Some(texture) = texture {
                        for show in targets {
                            show(&texture);
                        }
                        // Bound decoded preview memory separately from small avatars.
                        if matches!(image, ChatImage::Attachment { .. }) {
                            let mut pixels = texture.width() * texture.height();
                            cache.retain(|key, entry| {
                                if let (
                                    ChatImage::Attachment { .. },
                                    ImageCacheEntry::Ready(other),
                                ) = (key, entry)
                                {
                                    let size = other.width() * other.height();
                                    if pixels + size > 24 * 1024 * 1024 {
                                        return false;
                                    }
                                    pixels += size;
                                }
                                true
                            });
                        }
                        cache.insert(image, ImageCacheEntry::Ready(texture));
                    } else {
                        cache.insert(
                            image,
                            ImageCacheEntry::Unavailable(Instant::now() + Duration::from_secs(30)),
                        );
                    }
                });
            }
        }
    }

    fn connect_message_menu(self: &Rc<Self>, bubble: &gtk::Box, chat: i64, id: i32) {
        bubble.set_focusable(true);
        let click = gtk::GestureClick::new();
        click.set_button(gtk::gdk::BUTTON_SECONDARY);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        click.connect_pressed(glib::clone!(
            #[weak]
            bubble,
            move |gesture, _, x, y| {
                let chip = bubble
                    .pick(x, y, gtk::PickFlags::DEFAULT)
                    .is_some_and(|widget| {
                        std::iter::successors(Some(widget), |w| w.parent())
                            .any(|w| w.has_css_class("reaction-people-enabled"))
                    });
                gesture.set_state(if chip {
                    gtk::EventSequenceState::Denied
                } else {
                    gtk::EventSequenceState::Claimed
                });
            }
        ));
        click.connect_released(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            #[weak]
            bubble,
            move |_, _, x, y| {
                let item = bubble_item_id(bubble.pick(x, y, gtk::PickFlags::DEFAULT));
                ui.open_message_menu(&bubble, chat, item.unwrap_or(id), x, y);
            }
        ));
        bubble.add_controller(click);

        let keys = gtk::EventControllerKey::new();
        keys.set_name(Some("message-shortcuts"));
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            #[weak]
            bubble,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, modifiers| {
                if key == gtk::gdk::Key::c && modifiers == gtk::gdk::ModifierType::CONTROL_MASK {
                    let focused = bubble.root().and_then(|r| gtk::prelude::RootExt::focus(&r));
                    let item = bubble_item_id(focused).unwrap_or(id);
                    if let Some((text, _)) = message_copy_text(&bubble, item) {
                        bubble.clipboard().set_text(&text);
                        return glib::Propagation::Stop;
                    }
                }
                if key == gtk::gdk::Key::Menu
                    || (key == gtk::gdk::Key::F10
                        && modifiers.contains(gtk::gdk::ModifierType::SHIFT_MASK))
                {
                    let focused = bubble
                        .root()
                        .and_then(|root| gtk::prelude::RootExt::focus(&root));
                    let item = bubble_item_id(focused.clone());
                    let (x, y) = focused
                        .and_then(|widget| widget.compute_bounds(&bubble))
                        .map(|bounds| {
                            (
                                f64::from(bounds.x() + bounds.width() / 2.0),
                                f64::from(bounds.y() + bounds.height() / 2.0),
                            )
                        })
                        .unwrap_or((
                            f64::from(bubble.width()) / 2.0,
                            f64::from(bubble.height()) / 2.0,
                        ));
                    ui.open_message_menu(&bubble, chat, item.unwrap_or(id), x, y);
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
        ));
        bubble.add_controller(keys);
    }

    fn open_message_menu(self: &Rc<Self>, bubble: &gtk::Box, chat: i64, id: i32, x: f64, y: f64) {
        if self.selection.get() != Some(chat) {
            return;
        }
        let Some(message) = self.messages.borrow().get(&id).cloned() else {
            return;
        };
        let Some(parent) = self.message_menu.parent() else {
            return;
        };
        let Some(point) =
            bubble.compute_point(&parent, &gtk::graphene::Point::new(x as f32, y as f32))
        else {
            return;
        };
        let text = (!message.ephemeral)
            .then(|| message_copy_text(bubble, id))
            .flatten();
        let Some(menu) = self.message_menu_content(chat, &message, text) else {
            return;
        };
        self.menu_message.set(Some(id));
        // Keep Enter on a regular action, even when the emoji grid comes first.
        let initial = std::iter::successors(menu.first_child(), |child| child.next_sibling())
            .find_map(|child| child.downcast::<gtk::Button>().ok());
        self.message_menu.set_default_widget(initial.as_ref());
        let content = self.message_actions_with_reactions(chat, &message, &menu);
        self.message_menu.set_child(Some(&content));
        self.message_menu
            .set_pointing_to(Some(&gtk::gdk::Rectangle::new(
                point.x() as i32,
                point.y() as i32,
                1,
                1,
            )));
        self.message_menu.popup();
        if let Some(initial) = initial {
            initial.grab_focus();
        } else {
            self.message_menu
                .child_focus(gtk::DirectionType::TabForward);
        }
    }

    fn message_menu_content(
        self: &Rc<Self>,
        chat: i64,
        message: &Message,
        copy: Option<(String, bool)>,
    ) -> Option<gtk::Box> {
        let menu = gtk::Box::new(gtk::Orientation::Vertical, 2);
        menu.add_css_class("message-actions");
        let id = message.id;
        let target = self.conversation();
        if let Some(target) = target
            && let Some(poll) = message.poll.as_ref()
            && self.can_list_poll_voters(chat, poll)
        {
            let poll_id = poll.id;
            add_menu_button(
                &menu,
                "Кто проголосовал",
                "system-users-symbolic",
                glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move || ui.open_poll_voters(target, id, poll_id)
                ),
            );
        }
        if let Some((text, selected)) = copy.filter(|_| !message.ephemeral) {
            add_menu_button(
                &menu,
                if selected {
                    "Копировать выделение"
                } else {
                    "Копировать текст"
                },
                "edit-copy-symbolic",
                glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move || {
                        if let Some(window) = ui.window.upgrade() {
                            window.clipboard().set_text(&text);
                        }
                    }
                ),
            );
        }
        if let Some(target) = target
            && self.can_show_reactors(target, message)
        {
            add_menu_button(
                &menu,
                "Кто отреагировал",
                "system-users-symbolic",
                glib::clone!(
                    #[weak(rename_to=ui)]
                    self,
                    move || ui.show_reactors(target, id, None)
                ),
            );
        }
        if let Some(target) = target {
            self.add_poll_answer_actions(&menu, target, message);
        }
        if message.can_reply {
            if self.input.is_sensitive() {
                let reply = Reply {
                    id,
                    preview: message.reply_preview(),
                };
                add_menu_button(
                    &menu,
                    "Ответить",
                    "mail-reply-sender-symbolic",
                    glib::clone!(
                        #[weak(rename_to = ui)]
                        self,
                        move || {
                            if let Some(target) =
                                target.filter(|target| ui.conversation() == Some(*target))
                            {
                                ui.replies.borrow_mut().insert(target, reply.clone());
                                ui.update_send_button();
                                ui.input.grab_focus();
                            }
                        }
                    ),
                );
            }
            let title = if message.pinned {
                "Открепить"
            } else {
                "Закрепить"
            };
            let pinned = !message.pinned;
            add_menu_button(
                &menu,
                title,
                "view-pin-symbolic",
                glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move || ui.set_message_pinned(chat, id, pinned)
                ),
            );
        }
        if message.can_forward && !message.ephemeral {
            add_menu_button(
                &menu,
                "Переслать",
                "mail-forward-symbolic",
                glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    #[strong(rename_to = message)]
                    message.clone(),
                    move || ui.forward_message(chat, message.clone())
                ),
            );
        }
        if message.can_edit {
            add_menu_button(
                &menu,
                "Редактировать",
                "document-edit-symbolic",
                glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    #[strong(rename_to = text)]
                    message.formatted_text(),
                    move || ui.edit_message(chat, id, text.clone(), false)
                ),
            );
        }
        if let Some(media) = message
            .playback
            .filter(|_| !message.ephemeral && message.sticker.is_none())
        {
            add_menu_button(
                &menu,
                media.open_label(),
                match media {
                    PlayableMedia::Video { .. } => "video-x-generic-symbolic",
                    PlayableMedia::Audio => "audio-x-generic-symbolic",
                    PlayableMedia::Voice => "audio-input-microphone-symbolic",
                },
                glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move || ui.open_playback(chat, id, media)
                ),
            );
        }
        if self.music_eligible(message) {
            add_menu_button(
                &menu,
                "Добавить в музыку профиля",
                "list-add-symbolic",
                glib::clone!(
                    #[weak(rename_to=ui)]
                    self,
                    move || ui.add_music(chat, id)
                ),
            );
        }
        if let Some(album) = message.album
            && self.album_song_ids(message, album).len() > 1
        {
            add_menu_button(
                &menu,
                "Добавить все треки в профиль",
                "list-add-symbolic",
                glib::clone!(
                    #[weak(rename_to=ui)]
                    self,
                    move || ui.add_album_music(chat, id, album)
                ),
            );
        }
        if message.photo_preview && !message.ephemeral && message.sticker.is_none() {
            add_menu_button(
                &menu,
                "Открыть фото",
                "image-x-generic-symbolic",
                glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move || ui.open_photo_preview(chat, id)
                ),
            );
        }
        if let Some(name) = &message.attachment
            && (!self.is_demo.get()
                || demo::has_sample_attachment(chat, id)
                || message.sticker.is_some()
                || self.demo_poll_media.borrow().contains_key(&(chat, id)))
        {
            add_menu_button(
                &menu,
                "Сохранить вложение",
                "document-save-symbolic",
                glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    #[strong(rename_to = name)]
                    name.clone(),
                    move || ui.save_file(chat, id, name.clone())
                ),
            );
        }
        if message.can_moderate_sender
            && let Some(sender) = message.sender_peer
        {
            let source = crate::model::MessageSenderSource {
                target: crate::model::Conversation {
                    chat,
                    topic: message.topic,
                },
                message: id,
                sender,
            };
            for (text, icon, kind) in [
                (
                    "Запретить отправку…",
                    "notifications-disabled-symbolic",
                    crate::model::SenderModerationKind::Mute,
                ),
                (
                    "Заблокировать в группе…",
                    "action-unavailable-symbolic",
                    crate::model::SenderModerationKind::Ban,
                ),
            ] {
                add_menu_button(
                    &menu,
                    text,
                    icon,
                    glib::clone!(
                        #[weak(rename_to = ui)]
                        self,
                        move || ui.open_sender_moderation(source, kind)
                    ),
                );
            }
        }
        let close_poll = target
            .zip(message.open_poll_to_close())
            .filter(|_| !self.poll_actions.borrow().contains(&(chat, id)));
        if (close_poll.is_some() || message.can_delete) && menu.first_child().is_some() {
            menu.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        }
        if let Some((target, poll)) = close_poll {
            let expected = poll.id;
            add_menu_button(
                &menu,
                if poll.quiz {
                    "Завершить викторину"
                } else {
                    "Завершить опрос"
                },
                "media-playback-stop-symbolic",
                glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move || ui.confirm_close_poll(target, id, expected)
                ),
            )
            .add_css_class("destructive-action");
        }
        if message.can_delete {
            add_menu_button(
                &menu,
                "Удалить",
                "user-trash-symbolic",
                glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move || ui.delete_message(chat, id)
                ),
            )
            .add_css_class("destructive-action");
        }
        menu.first_child()?;
        Some(menu)
    }

    fn composer_text(&self) -> glib::GString {
        let buffer = self.input.buffer();
        buffer.text(&buffer.start_iter(), &buffer.end_iter(), true)
    }

    fn set_chat_writability(&self, writable: bool) {
        let closed = self
            .selected_topic
            .borrow()
            .as_ref()
            .is_some_and(|topic| topic.closed);
        self.input
            .set_sensitive(writable && !closed && self.conversation().is_some());
        self.update_send_button();
    }

    fn update_composer_placeholder(&self) {
        let closed = self
            .selected_topic
            .borrow()
            .as_ref()
            .is_some_and(|topic| topic.closed);
        let hint = if closed {
            "Тема закрыта".to_owned()
        } else if self.conversation().is_some() && !self.input.is_sensitive() {
            "Канал только для чтения".to_owned()
        } else {
            self.bot_input_hint().unwrap_or_else(|| "Сообщение".into())
        };
        self.input_placeholder.set_text(&hint);
        self.input
            .update_property(&[gtk::accessible::Property::Description(
                if hint == "Сообщение" {
                    ""
                } else {
                    &hint
                },
            )]);
    }

    fn update_send_button(&self) {
        let text = self.composer_text();
        self.update_composer_placeholder();
        self.input_placeholder.set_visible(text.is_empty());
        let uploads = self.uploads.borrow();
        let pending = self.conversation().and_then(|target| uploads.get(&target));
        let preparing = self
            .conversation()
            .is_some_and(|target| self.upload_preparations.borrow().contains_key(&target));
        self.upload_bar.set_visible(pending.is_some() || preparing);
        self.update_attachment_summary(pending.filter(|_| !preparing).map(Vec::as_slice));
        self.update_upload_progress();
        let errors = self.upload_errors.borrow();
        let issue = self.conversation().and_then(|target| errors.get(&target));
        self.upload_error
            .set_visible(issue.is_some() && !preparing && pending.is_some());
        self.upload_error
            .set_tooltip_text(issue.map(String::as_str));
        let replies = self.replies.borrow();
        let reply = self.conversation().and_then(|target| replies.get(&target));
        self.reply_bar.set_visible(reply.is_some());
        if let Some(reply) = reply {
            self.reply_sender.set_text(
                reply
                    .preview
                    .displayed_sender(self.own_name.borrow().as_deref())
                    .unwrap_or("Исходное сообщение"),
            );
            self.reply_label.set_text(&reply.preview.text);
        }
        self.attach
            .set_sensitive(self.input.is_sensitive() && !self.sending.get() && !preparing);
        let wait = self
            .selection
            .get()
            .and_then(|chat| self.slow_mode_remaining(chat));
        if let Some(wait) = wait {
            self.slow_mode_label.set_text(&slow_mode_status(wait));
        }
        self.slow_mode_label.set_visible(wait.is_some());
        let bot_pending = self
            .conversation()
            .is_some_and(|target| self.bot_send_requests.borrow().contains_key(&target));
        let bot_writable =
            self.input.is_sensitive() && !self.sending.get() && !bot_pending && wait.is_none();
        self.bot_menu_button.set_sensitive(bot_writable);
        self.bot_reply_panel.set_sensitive(bot_writable);
        self.bot_suggestion_scroll.set_sensitive(bot_writable);
        self.send.set_sensitive(
            self.input.is_sensitive()
                && (!text.trim().is_empty() || pending.is_some())
                && text.trim().chars().count() <= 4096
                && !self.sending.get()
                && !preparing
                && wait.is_none(),
        );
    }

    fn slow_mode_remaining(&self, chat: i64) -> Option<Duration> {
        self.slow_mode_waits
            .borrow()
            .get(&chat)
            .and_then(|until| until.checked_duration_since(Instant::now()))
            .filter(|remaining| !remaining.is_zero())
    }

    fn refresh_slow_mode_if_enabled(self: &Rc<Self>, chat: i64) {
        let tracked = self
            .chats
            .borrow()
            .iter()
            .any(|item| item.id == chat && item.slow_mode_enabled)
            || self
                .external_chat
                .borrow()
                .as_ref()
                .is_some_and(|item| item.id == chat && item.slow_mode_enabled);
        if tracked {
            self.refresh_slow_mode(chat);
        }
    }

    fn refresh_slow_mode(self: &Rc<Self>, chat: i64) {
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        let request = Rc::new(());
        self.slow_mode_requests
            .borrow_mut()
            .insert(chat, request.clone());
        self.job(
            async move { client.slow_mode_remaining(chat).await },
            move |ui, result| {
                {
                    let mut requests = ui.slow_mode_requests.borrow_mut();
                    if !requests
                        .get(&chat)
                        .is_some_and(|current| Rc::ptr_eq(current, &request))
                    {
                        return;
                    }
                    requests.remove(&chat);
                }
                if let Ok(wait) = result {
                    ui.set_slow_mode_wait(chat, wait);
                }
            },
        );
    }

    fn set_slow_mode_wait(self: &Rc<Self>, chat: i64, wait: Duration) {
        if wait.is_zero() {
            self.slow_mode_waits.borrow_mut().remove(&chat);
        } else {
            self.slow_mode_waits
                .borrow_mut()
                .insert(chat, Instant::now() + wait);
            if !self.slow_mode_timer_running.replace(true) {
                let weak = Rc::downgrade(self);
                glib::timeout_add_local(Duration::from_millis(250), move || {
                    let Some(ui) = weak.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    let now = Instant::now();
                    ui.slow_mode_waits
                        .borrow_mut()
                        .retain(|_, until| *until > now);
                    let selected = ui
                        .selection
                        .get()
                        .is_some_and(|id| ui.slow_mode_waits.borrow().contains_key(&id));
                    if selected || ui.slow_mode_label.is_visible() {
                        ui.update_send_button();
                    }
                    if ui.slow_mode_waits.borrow().is_empty() {
                        ui.slow_mode_timer_running.set(false);
                        glib::ControlFlow::Break
                    } else {
                        glib::ControlFlow::Continue
                    }
                });
            }
        }
        if self.selection.get() == Some(chat) {
            self.update_send_button();
        }
    }

    fn note_slow_mode_error(self: &Rc<Self>, chat: i64, error: &anyhow::Error) -> Option<String> {
        let wait = crate::telegram::slow_mode_wait(error)?;
        self.slow_mode_requests.borrow_mut().remove(&chat);
        self.set_slow_mode_wait(chat, wait);
        Some(slow_mode_status(wait))
    }

    fn start_demo_slow_mode(self: &Rc<Self>, chat: i64) {
        if chat == demo::SLOW_MODE_GROUP {
            self.set_slow_mode_wait(chat, demo::SLOW_MODE_DELAY);
        }
    }

    fn choose_upload(self: &Rc<Self>, kind: UploadKind) {
        if !self.attach.is_sensitive() {
            return;
        }
        let (Some(window), Some(target)) = (self.window.upgrade(), self.conversation()) else {
            return;
        };
        let dialog = gtk::FileDialog::builder()
            .title(match kind {
                UploadKind::Photo => "Выберите фотографии",
                _ => "Выберите файлы",
            })
            .build();
        if kind == UploadKind::Photo {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("Фотографии"));
            filter.add_mime_type("image/*");
            let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            dialog.set_filters(Some(&filters));
        }
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = dialog.open_multiple_future(Some(&window)).await;
            let (Some(ui), Ok(files)) = (weak.upgrade(), result) else {
                return;
            };
            if ui.window.upgrade().is_none() {
                return;
            }
            if files.n_items() as usize > MAX_ALBUM_ITEMS {
                ui.toast("Выберите до 10 вложений для одного сообщения");
                return;
            }
            let mut selected = Vec::new();
            for index in 0..files.n_items() {
                let Some(path) = files
                    .item(index)
                    .and_downcast::<gtk::gio::File>()
                    .and_then(|file| file.path())
                else {
                    ui.toast("Выберите локальные файлы");
                    return;
                };
                selected.push(path);
            }
            if !selected.is_empty() {
                ui.prepare_uploads(target, move |cancelled| async move {
                    let mut uploads = Vec::with_capacity(selected.len());
                    for path in selected {
                        uploads.push(Upload::load(path, kind, cancelled.clone()).await?);
                    }
                    Ok(uploads)
                });
            }
        });
    }

    fn prepare_uploads<F>(
        self: &Rc<Self>,
        target: Conversation,
        prepare: impl FnOnce(Arc<AtomicBool>) -> F,
    ) where
        F: Future<Output = Result<Vec<Upload>>> + Send + 'static,
    {
        let request = Rc::new(());
        let cancelled = Arc::new(AtomicBool::new(false));
        self.upload_preparations.borrow_mut().insert(
            target,
            UploadPreparation {
                request: request.clone(),
                cancelled: cancelled.clone(),
            },
        );
        self.update_send_button();
        self.job(prepare(cancelled), move |ui, result| {
            let current = ui
                .upload_preparations
                .borrow()
                .get(&target)
                .map(|entry| entry.request.clone());
            if !current.is_some_and(|current| Rc::ptr_eq(&current, &request)) {
                return;
            }
            ui.upload_preparations.borrow_mut().remove(&target);
            match result {
                Ok(uploads) => {
                    ui.upload_errors.borrow_mut().remove(&target);
                    ui.uploads.borrow_mut().insert(target, uploads);
                }
                Err(error) => ui.toast(&format!("Не удалось подготовить вложения. {error}")),
            }
            ui.update_send_button();
        });
    }

    fn remove_uploads(&self, target: Conversation) {
        self.upload_errors.borrow_mut().remove(&target);
        self.uploads.borrow_mut().remove(&target);
        self.upload_preparations.borrow_mut().remove(&target);
        self.send_attempts.borrow_mut().forget(target);
        self.update_send_button();
    }

    fn sticker_card(
        self: &Rc<Self>,
        chat: i64,
        id: i32,
        sticker: &crate::model::Sticker,
        playback: Option<PlayableMedia>,
    ) -> gtk::Widget {
        let body = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let image = gtk::Stack::new();
        image.set_size_request(160, 160);
        image.set_tooltip_text(Some(&sticker.label()));
        let fallback = label(
            if sticker.emoji.is_empty() {
                "✦"
            } else {
                &sticker.emoji
            },
            "title-1",
        );
        fallback.set_halign(gtk::Align::Center);
        image.add_named(&fallback, Some("fallback"));
        let picture = gtk::Picture::builder()
            .can_shrink(true)
            .content_fit(gtk::ContentFit::Contain)
            .build();
        picture.update_property(&[gtk::accessible::Property::Label(&sticker.label())]);
        // A thumbnail can be 512px wide. Ignore its intrinsic size during
        // measurement, just as we do for frames in the sticker picker.
        let slot = gtk::Overlay::new();
        slot.add_overlay(&picture);
        image.add_named(&slot, Some("image"));
        body.set_halign(gtk::Align::Center);
        if sticker.kind == crate::model::StickerKind::Animated
            || matches!(playback, Some(PlayableMedia::Video { .. }))
        {
            let kind = sticker.kind;
            let document = sticker.id;
            let demo = self.is_demo.get();
            let client = self.client.borrow().clone();
            body.append(&crate::inline_sticker::build(
                &image,
                self.runtime.clone(),
                Box::new(move || {
                    let client = client.clone();
                    Box::pin(async move {
                        if !demo {
                            return client
                                .context("Нет подключения к Telegram")?
                                .sticker_animation(document, kind, Some((chat, id)))
                                .await;
                        }
                        if kind == crate::model::StickerKind::Animated {
                            Ok(crate::model::StickerAnimationSource::Tgs(
                                include_bytes!("../data/demo-sticker.tgs").to_vec(),
                            ))
                        } else {
                            let (progress, _) = tokio::sync::watch::channel(Default::default());
                            Ok(crate::model::StickerAnimationSource::Video(
                                demo::sticker_video_preview(progress, true).await?,
                            ))
                        }
                    })
                }),
            ));
        } else {
            body.append(&image);
        }
        self.load_chat_image(
            ChatImage::Sticker(sticker.id),
            glib::clone!(
                #[weak]
                picture,
                #[weak]
                image,
                move |texture| {
                    picture.set_paintable(Some(texture));
                    image.set_visible_child_name("image");
                }
            ),
        );
        body.upcast()
    }

    fn open_stickers(self: &Rc<Self>) {
        if !self.attach.is_sensitive() || self.chat_dialog_open() {
            return;
        }
        let (Some(window), Some(target)) = (self.window.upgrade(), self.conversation()) else {
            return;
        };
        let dialog = crate::stickers::open(&window, self.sticker_context(target));
        dialog.connect_closed(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            move |_| {
                ui.stickers_dialog.set(None);
                ui.focus_composer();
            }
        ));
        self.stickers_dialog.set(Some(&dialog));
    }

    fn sticker_context(self: &Rc<Self>, target: Conversation) -> crate::stickers::ContextData {
        let reply = self.replies.borrow().get(&target).cloned();
        let weak = Rc::downgrade(self);
        crate::stickers::ContextData {
            runtime: self.runtime.clone(),
            client: self.client.borrow().clone(),
            demo_favorites: self.demo_favorite_stickers.clone(),
            demo_packs: self.demo_sticker_packs.clone(),
            send: Box::new(move |sticker, random_id| {
                let weak = weak.clone();
                let reply = reply.clone();
                Box::pin(async move {
                    let ui = weak.upgrade().context("Аккаунт закрыт")?;
                    anyhow::ensure!(
                        ui.conversation() == Some(target),
                        "Чат изменился. Откройте стикеры в нужном чате заново"
                    );
                    anyhow::ensure!(
                        ui.input.is_sensitive(),
                        "Сейчас нельзя отправить сообщение в этот чат"
                    );
                    anyhow::ensure!(!ui.sending.get(), "Дождитесь текущей отправки");
                    if let Some(wait) = ui.slow_mode_remaining(target.chat) {
                        anyhow::bail!("{}", slow_mode_status(wait));
                    }
                    let message = if ui.is_demo.get() {
                        demo::sticker_message(ui.next_demo_message(), sticker)
                    } else {
                        let client = ui
                            .client
                            .borrow()
                            .clone()
                            .context("Нет подключения к Telegram")?;
                        ui.sending.set(true);
                        ui.update_send_button();
                        let reply_to = reply.as_ref().map(|reply| reply.id);
                        let task = ui.runtime.spawn(async move {
                            tokio::time::timeout(
                                Duration::from_secs(35),
                                client.send_sticker(target, sticker.id, reply_to, random_id),
                            )
                            .await
                            .context("Telegram не подтвердил отправку вовремя")?
                        });
                        drop(ui);
                        let result = task
                            .await
                            .map_err(anyhow::Error::from)
                            .and_then(|result| result);
                        let ui = weak.upgrade().context("Аккаунт закрыт")?;
                        ui.sending.set(false);
                        ui.update_send_button();
                        result.map_err(|error| {
                            ui.note_slow_mode_error(target.chat, &error)
                                .map(anyhow::Error::msg)
                                .unwrap_or(error)
                        })?
                    };
                    if let Some(ui) = weak.upgrade() {
                        ui.complete_sticker_send(target, message, reply);
                    }
                    Ok(())
                })
            }),
        }
    }
    fn complete_sticker_send(
        self: &Rc<Self>,
        target: Conversation,
        mut message: Message,
        reply: Option<Reply>,
    ) {
        if self.is_demo.get() {
            message.topic = target.topic;
            message.reply_to = reply.as_ref().map(|reply| reply.id);
        }
        if message.reply_preview.is_none()
            && message.reply_to == reply.as_ref().map(|reply| reply.id)
        {
            message.reply_preview = reply.as_ref().map(|reply| reply.preview.clone());
        }
        if self.replies.borrow().get(&target) == reply.as_ref() {
            self.replies.borrow_mut().remove(&target);
        }
        self.history_cache.borrow_mut().remove_conversation(target);
        if self.is_demo.get() {
            self.add_demo_messages(target, vec![message]);
            self.start_demo_slow_mode(target.chat);
        } else {
            self.refresh_slow_mode_if_enabled(target.chat);
            if self.conversation() == Some(target) {
                if self.search_anchor.get().is_some() || !self.loaded.get() {
                    self.reopen_conversation(None);
                } else {
                    self.messages.borrow_mut().insert(message.id, message);
                    self.render_history(true);
                }
            }
            self.refresh_chats();
        }
        self.update_send_button();
    }

    fn demo_poll_photo(&self, chat: i64, id: i32) -> Option<crate::poll_photo::Photo> {
        self.demo_poll_attachment(chat, id)
            .and_then(|media| media.as_photo().cloned())
    }

    fn demo_poll_attachment(&self, chat: i64, id: i32) -> Option<crate::model::PollAttachment> {
        self.demo_poll_media.borrow().get(&(chat, id)).cloned()
    }

    fn add_demo_poll(self: &Rc<Self>, target: Conversation, draft: crate::model::PollDraft) -> i32 {
        self.add_demo_poll_reply(target, draft, None)
    }

    fn add_demo_poll_reply(
        self: &Rc<Self>,
        target: Conversation,
        draft: crate::model::PollDraft,
        reply_to: Option<i32>,
    ) -> i32 {
        let id = self.next_demo_message();
        if let Some(quiz) = draft.quiz.clone() {
            self.demo_quizzes.borrow_mut().insert(i64::from(id), quiz);
        }
        let attachment = draft.attached_media.clone();
        let choice_media: Vec<_> = draft
            .choices
            .iter()
            .map(|choice| choice.media.clone())
            .collect();
        if let Some(media) = draft
            .solution_media
            .clone()
            .filter(|_| draft.quiz.is_some())
        {
            self.demo_poll_slot_media.borrow_mut().insert(
                (target.chat, id, crate::model::PollMediaSlot::Solution),
                media,
            );
        }
        let reply_preview = reply_to.and_then(|id| {
            self.demo_messages
                .borrow()
                .get(&target.chat)
                .and_then(|history| history.iter().find(|message| message.id == id))
                .map(Message::reply_preview)
        });
        let mut message = Message {
            topic: target.topic,
            reply_to,
            reply_preview,
            ..demo::poll_message(id, draft)
        };
        if let Some(poll) = message.poll.as_mut() {
            for (index, (choice, media)) in poll.choices.iter_mut().zip(choice_media).enumerate() {
                let Some(media) = media else { continue };
                // These IDs are only for synthetic sources and remain distinct
                // from the question and explanation within this message's cache.
                let file = -(i64::from(id) * 16 + index as i64 + 1);
                let identity = if media.as_photo().is_some() {
                    AttachmentThumbnail::Photo(file)
                } else {
                    AttachmentThumbnail::Document(file)
                };
                choice.media = Some(Arc::new(media.poll_media(identity)));
                self.demo_poll_slot_media.borrow_mut().insert(
                    (
                        target.chat,
                        id,
                        crate::model::PollMediaSlot::Choice(choice.option.clone()),
                    ),
                    media,
                );
            }
        }
        if let Some(attachment) = attachment {
            let thumbnail = match &attachment {
                crate::model::PollAttachment::Photo(_) => {
                    message.attachment = Some("poll-photo.jpg".into());
                    message.photo_preview = true;
                    AttachmentThumbnail::Photo(i64::from(id))
                }
                crate::model::PollAttachment::Video(video) => {
                    message.attachment = Some(attachment.name().into());
                    message.playback = Some(video.media());
                    AttachmentThumbnail::Document(i64::from(id))
                }
            };
            message.thumbnail = attachment.preview().map(|_| thumbnail);
            message.media_spoiler = attachment.spoiler().then_some(thumbnail);
            self.demo_poll_media
                .borrow_mut()
                .insert((target.chat, id), attachment);
        }
        self.add_demo_messages(target, vec![message]);
        self.start_demo_slow_mode(target.chat);
        id
    }

    fn create_poll(self: &Rc<Self>) {
        self.create_poll_request(None);
    }

    fn create_poll_request(self: &Rc<Self>, request: Option<crate::model::BotReplyRequest>) {
        if !self.attach.is_sensitive() || self.chat_dialog_open() {
            return;
        }
        let (Some(window), Some(target)) = (self.window.upgrade(), self.conversation()) else {
            return;
        };
        let chat = target.chat;
        let weak = Rc::downgrade(self);
        let mut options = self
            .chat_view(chat)
            .map(|chat| chat.poll_options())
            .unwrap_or_default();
        let requested = request.is_some();
        if let Some(request) = &request {
            if request.target != target
                || !self
                    .chat_view(chat)
                    .is_some_and(|chat| chat.kind == crate::model::ChatKind::Bot)
            {
                self.toast("Запрос опроса доступен только в личном чате с ботом");
                return;
            }
            match request.poll_kind() {
                Ok(kind) => options.requested_quiz = kind,
                Err(error) => {
                    self.toast(&error.to_string());
                    return;
                }
            }
        }
        let send = move |draft: crate::model::PollDraft, random_id| {
            let weak = weak.clone();
            let request = request.clone();
            Box::pin(async move {
                let ui = weak.upgrade().context("Аккаунт закрыт")?;
                if ui.is_demo.get() {
                    draft.close_fields(demo::now(), crate::model::POLL_DEFAULT_MAX_SECONDS)?;
                }
                if let Some(wait) = ui.slow_mode_remaining(chat) {
                    anyhow::bail!("{}", slow_mode_status(wait));
                }
                if ui.is_demo.get() {
                    if let Some(request) = &request {
                        ui.validate_demo_bot_poll(request, &draft)?;
                        ui.add_demo_poll_reply(target, draft, Some(request.message));
                        ui.consume_bot_reply_source(request);
                    } else {
                        ui.add_demo_poll(target, draft);
                    }
                    return Ok(());
                }
                let client = ui
                    .client
                    .borrow()
                    .clone()
                    .context("Нет подключения к Telegram")?;
                let timeout = if draft.has_media() {
                    120 * draft.media_count() as u64
                } else {
                    35
                };
                let video = draft.has_video();
                let send_request = request.clone();
                let task = ui.runtime.spawn(async move {
                    let delivery = async move {
                        if let Some(request) = send_request {
                            client.send_bot_poll(request, draft, random_id).await
                        } else {
                            client.send_poll(chat, draft, random_id, target.topic).await
                        }
                    };
                    // Large immutable videos use the upload transport's progress/
                    // retry lifetime, like ordinary file sends. A wall-clock poll
                    // deadline is checked again after the upload by send_poll.
                    if video {
                        return delivery.await;
                    }
                    tokio::time::timeout(Duration::from_secs(timeout), delivery)
                        .await
                        .context("Telegram не подтвердил отправку вовремя")?
                });
                drop(ui);
                let result = task.await?;
                let message = result.map_err(|error| {
                    if let Some(ui) = weak.upgrade()
                        && let Some(wait) = ui.note_slow_mode_error(chat, &error)
                    {
                        return anyhow::anyhow!(wait);
                    }
                    error
                })?;
                if let Some(ui) = weak.upgrade() {
                    if let Some(request) = &request {
                        ui.consume_bot_reply_source(request);
                    }
                    ui.refresh_slow_mode_if_enabled(chat);
                    ui.history_cache.borrow_mut().remove_conversation(target);
                    if ui.conversation() == Some(target) && ui.search_anchor.get().is_none() {
                        if let Some(message) = message {
                            ui.messages.borrow_mut().insert(message.id, message);
                            ui.render_history(true);
                        } else {
                            ui.load_history(None);
                        }
                    }
                    ui.refresh_chats();
                }
                Ok(())
            }) as _
        };
        let dialog = poll_dialog::create(&window, options, self.runtime.clone(), send);
        if requested {
            dialog.set_title("Ответ боту: опрос");
        }
        dialog.connect_closed(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            move |_| {
                ui.poll_dialog.set(None);
                ui.focus_composer();
            }
        ));
        self.poll_dialog.set(Some(&dialog));
    }

    fn poll_viewer_id(&self) -> Option<i64> {
        if self.is_demo.get() {
            return Some(self.demo_profile.borrow().id);
        }
        self.accounts
            .identity(&self.account)
            .map(|identity| identity.user_id)
    }

    fn can_list_poll_voters(&self, chat: i64, poll: &Poll) -> bool {
        poll.can_list_voters() && self.chat_view(chat).is_some_and(|chat| !chat.broadcast)
    }

    fn open_poll_voters(self: &Rc<Self>, target: Conversation, id: i32, poll_id: i64) {
        if self.conversation() != Some(target) || self.chat_dialog_open() {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let Some(poll) = self
            .messages
            .borrow()
            .get(&id)
            .and_then(|message| message.poll.clone())
            .filter(|poll| poll.id == poll_id && self.can_list_poll_voters(target.chat, poll))
        else {
            return;
        };
        let demo = self.is_demo.get().then(|| poll.clone());
        let client = self.client.borrow().clone();
        let display = poll.for_viewer(self.poll_viewer_id());
        let dialog = crate::poll_voters::dialog(
            &display,
            crate::poll_voters::VoterContext {
                runtime: self.runtime.clone(),
                load: Box::new(move |option, offset| {
                    let client = client.clone();
                    let demo = demo.clone();
                    Box::pin(async move {
                        if let Some(poll) = demo {
                            return Ok(demo::poll_voter_page(
                                &poll,
                                option.as_deref(),
                                offset.as_deref(),
                            ));
                        }
                        client
                            .context("Нет подключения к Telegram")?
                            .poll_voters(target.chat, id, poll_id, option, offset)
                            .await
                    })
                }),
                avatar: Box::new(glib::clone!(
                    #[weak(rename_to = ui)]
                    self,
                    move |avatar, photo| ui.load_avatar(avatar, ChatImage::Avatar(photo))
                )),
            },
        );
        self.poll_voters_dialog.set(Some(&dialog));
        dialog.present(Some(&window));
    }

    fn poll_card(self: &Rc<Self>, chat: i64, id: i32, poll: &Poll) -> gtk::Box {
        let display = poll.for_viewer(self.poll_viewer_id());
        let card = crate::poll_dialog::card_with_media(&display, |slot, media| {
            self.poll_media_widget(chat, id, display.id, slot, media)
                .upcast()
        });
        if !poll.can_vote() {
            return card;
        }
        let button = gtk::Button::with_label(if poll.has_vote() {
            "Изменить голос"
        } else {
            "Голосовать"
        });
        button.add_css_class("poll-vote");
        button.set_widget_name(&format!("poll-vote-{id}"));
        button.set_halign(gtk::Align::Start);
        button.set_sensitive(!self.poll_actions.borrow().contains(&(chat, id)));
        button.connect_clicked(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            move |_| {
                let Some(window) = ui.window.upgrade() else {
                    return;
                };
                let current = ui.messages.borrow();
                let Some(poll) = current.get(&id).and_then(|message| message.poll.as_ref()) else {
                    return;
                };
                if ui.selection.get() != Some(chat) || ui.chat_dialog_open() || !poll.can_vote() {
                    return;
                }
                let expected = poll.id;
                let display = poll.for_viewer(ui.poll_viewer_id());
                crate::poll_dialog::vote_with_media(
                    &window,
                    &display,
                    glib::clone!(
                        #[weak]
                        ui,
                        move |options| ui.vote(chat, id, expected, options)
                    ),
                    |slot, media| {
                        ui.poll_media_widget(chat, id, expected, slot, media)
                            .upcast()
                    },
                );
            }
        ));
        card.append(&button);
        card
    }

    fn poll_to_close(&self, target: Conversation, id: i32, expected: i64) -> Option<Poll> {
        if self.conversation() != Some(target)
            || self.poll_actions.borrow().contains(&(target.chat, id))
        {
            return None;
        }
        self.messages
            .borrow()
            .get(&id)
            .and_then(Message::open_poll_to_close)
            .filter(|poll| poll.id == expected)
            .cloned()
    }

    fn confirm_close_poll(self: &Rc<Self>, target: Conversation, id: i32, expected: i64) {
        let (Some(window), Some(poll)) = (
            self.window.upgrade(),
            self.poll_to_close(target, id, expected),
        ) else {
            return;
        };
        let heading = if poll.quiz {
            "Завершить викторину?"
        } else {
            "Завершить опрос?"
        };
        let dialog = adw::AlertDialog::new(
            Some(heading),
            Some("Голосование закончится для всех участников. Итоги сохранятся в сообщении."),
        );
        // When opened from the message popover, the narrow alert can focus its last response.
        dialog.add_responses(&[("close", "Завершить"), ("cancel", "Отмена")]);
        dialog.set_response_appearance("close", adw::ResponseAppearance::Destructive);
        dialog.set_close_response("cancel");
        dialog.set_default_response(Some("cancel"));
        dialog.set_focus(dialog.default_widget().as_ref());
        dialog.connect_response(
            Some("close"),
            glib::clone!(
                #[weak(rename_to = ui)]
                self,
                move |_, _| ui.close_poll(target, id, expected)
            ),
        );
        dialog.present(Some(&window));
    }

    fn close_poll(self: &Rc<Self>, target: Conversation, id: i32, expected: i64) {
        let Some(mut poll) = self.poll_to_close(target, id, expected) else {
            return;
        };
        let chat = target.chat;
        if self.is_demo.get() {
            poll.closed = true;
            let quiz = self.demo_quizzes.borrow().get(&expected).cloned();
            if let Some(quiz) = &quiz {
                if poll.solution.is_none() {
                    poll.solution = (!quiz.solution.is_empty()).then(|| quiz.solution.clone());
                }
                for (index, choice) in poll.choices.iter_mut().enumerate() {
                    choice.correct = quiz.correct.contains(&index);
                }
            }
            poll.solution_media = poll
                .solution_media
                .or_else(|| self.demo_quiz_solution_media(chat, id));
            let results = quiz.is_some().then(|| {
                poll.choices
                    .iter()
                    .map(|choice| PollVoteCount {
                        option: choice.option.clone(),
                        votes: choice.votes,
                        chosen: choice.chosen,
                        correct: choice.correct,
                    })
                    .collect()
            });
            let solution = poll.solution.clone();
            self.apply_poll_update(PollUpdate {
                solution_media: None,
                id: expected,
                target: None,
                definition: Some(poll),
                results,
                total: None,
                solution,
                partial: false,
            });
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        self.poll_actions.borrow_mut().insert((chat, id));
        self.render_poll_change();
        self.job(
            async move {
                tokio::time::timeout(
                    Duration::from_secs(30),
                    client.close_poll(chat, id, expected),
                )
                .await
                .context("Telegram не подтвердил завершение голосования вовремя")?
            },
            move |ui, result| {
                ui.poll_actions.borrow_mut().remove(&(chat, id));
                match result {
                    Ok(update) => ui.accept_poll_response(update),
                    Err(error) => {
                        ui.toast(&format!("Не удалось завершить голосование. {error}"));
                        if ui.conversation() == Some(target) {
                            ui.render_poll_change();
                        }
                    }
                }
            },
        );
    }

    fn vote(self: &Rc<Self>, chat: i64, id: i32, expected: i64, options: Vec<Vec<u8>>) {
        if self.is_demo.get() {
            let Some(poll) = self
                .demo_messages
                .borrow()
                .get(&chat)
                .and_then(|messages| messages.iter().find(|message| message.id == id))
                .and_then(|message| message.poll.clone())
                .filter(|poll| poll.id == expected && poll.accepts(&options))
            else {
                self.toast("Этот голос больше недоступен");
                return;
            };
            let total = poll.total.unwrap_or(0) - i32::from(poll.has_vote())
                + i32::from(!options.is_empty());
            let quizzes = self.demo_quizzes.borrow();
            let quiz = quizzes.get(&expected);
            let results = poll
                .choices
                .iter()
                .enumerate()
                .map(|(index, choice)| {
                    let chosen = options.contains(&choice.option);
                    let votes =
                        choice.votes.unwrap_or(0) - i32::from(choice.chosen) + i32::from(chosen);
                    PollVoteCount {
                        option: choice.option.clone(),
                        votes: Some(votes.max(0)),
                        chosen,
                        correct: quiz.is_some_and(|quiz| quiz.correct.contains(&index)),
                    }
                })
                .collect();
            self.apply_poll_update(PollUpdate {
                solution_media: self.demo_quiz_solution_media(chat, id),
                id: expected,
                target: None,
                definition: None,
                results: Some(results),
                total: Some(total.max(0)),
                solution: quiz
                    .map(|quiz| &quiz.solution)
                    .filter(|solution| !solution.is_empty())
                    .cloned(),
                partial: false,
            });
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        if !self.poll_actions.borrow_mut().insert((chat, id)) {
            return;
        }
        self.render_poll_change();
        self.job(
            async move {
                tokio::time::timeout(
                    Duration::from_secs(30),
                    client.vote(chat, id, expected, options),
                )
                .await
                .context("Telegram не подтвердил голос вовремя")?
            },
            move |ui, result| {
                ui.poll_actions.borrow_mut().remove(&(chat, id));
                match result {
                    Ok(Some(update)) => ui.accept_poll_response(update),
                    Ok(None) => {
                        ui.toast(
                            "Telegram принял голос. Результаты обновятся после синхронизации.",
                        );
                        if ui.selection.get() == Some(chat) {
                            ui.load_history(None);
                        }
                    }
                    Err(error) => ui.toast(&format!("Не удалось отправить голос. {error}")),
                }
                if ui.selection.get() == Some(chat) {
                    ui.render_poll_change();
                }
            },
        );
    }

    fn apply_poll_update(self: &Rc<Self>, update: PollUpdate) {
        self.apply_poll_update_at(update, None, true, true);
    }

    fn apply_poll_update_at(
        self: &Rc<Self>,
        update: PollUpdate,
        cursor: Option<u64>,
        render: bool,
        apply_current: bool,
    ) -> bool {
        self.invalidate_pending_answer_refreshes(&update);
        self.history_cache
            .borrow_mut()
            .update_polls_after(cursor, |chat, id, poll| {
                update.apply(chat, id, poll);
            });
        if self.is_demo.get() {
            for (&chat, messages) in &mut *self.demo_messages.borrow_mut() {
                for message in messages {
                    if let Some(poll) = &mut message.poll {
                        update.apply(chat, message.id, poll);
                    }
                }
            }
        }
        let Some(chat) = self.selection.get() else {
            return false;
        };
        let mut changed = false;
        for message in self
            .messages
            .borrow_mut()
            .values_mut()
            .filter(|_| apply_current)
        {
            if let Some(poll) = &mut message.poll {
                changed |= update.apply(chat, message.id, poll);
            }
        }
        let revision = self.poll_revision.get() + 1;
        self.poll_revision.set(revision);
        let mut recent = self.recent_polls.borrow_mut();
        if recent.len() >= 64 {
            recent.pop_front();
        }
        recent.push_back((revision, update));
        drop(recent);
        if changed && render {
            self.render_poll_change();
        }
        changed
    }

    fn render_poll_change(self: &Rc<Self>) {
        self.render_history(false);
    }

    fn cancel_poll_deadline(&self) {
        if let Some(source) = self.poll_deadline_source.take() {
            source.remove();
        }
    }

    fn arm_poll_deadline(self: &Rc<Self>) {
        self.cancel_poll_deadline();
        let Some(target) = self.conversation() else {
            return;
        };
        let now = crate::model::unix_now();
        {
            let messages = self.messages.borrow();
            self.elapsed_polls.borrow_mut().retain(|(id, expected)| {
                messages
                    .get(id)
                    .and_then(|message| message.poll.as_ref())
                    .is_some_and(|poll| {
                        poll.id == *expected
                            && !poll.closed
                            && poll.closes_at.is_some_and(|deadline| deadline <= now)
                    })
            });
        }
        let handled = self.elapsed_polls.borrow();
        let next = self
            .messages
            .borrow()
            .iter()
            .filter_map(|(&id, message)| {
                let poll = message.poll.as_ref()?;
                (!poll.closed && !handled.contains(&(id, poll.id)))
                    .then_some(poll.closes_at)
                    .flatten()
            })
            .min();
        if let Some(next) = next {
            let delay = next.saturating_sub(now).clamp(0, 86_400) as u64;
            let weak = Rc::downgrade(self);
            let source = glib::timeout_add_local_once(Duration::from_secs(delay), move || {
                let Some(ui) = weak.upgrade() else { return };
                ui.poll_deadline_source.take();
                if ui.conversation() == Some(target) {
                    ui.finish_elapsed_polls(target);
                }
            });
            self.poll_deadline_source.replace(Some(source));
        }
    }

    fn finish_elapsed_polls(self: &Rc<Self>, target: Conversation) {
        let now = crate::model::unix_now();
        let elapsed: Vec<_> = {
            let mut handled = self.elapsed_polls.borrow_mut();
            self.messages
                .borrow()
                .iter()
                .filter_map(|(&id, message)| {
                    let poll = message.poll.as_ref()?;
                    (!poll.closed
                        && poll.closes_at.is_some_and(|deadline| deadline <= now)
                        && handled.insert((id, poll.id)))
                    .then(|| (id, poll.clone()))
                })
                .collect()
        };
        if elapsed.is_empty() {
            self.arm_poll_deadline();
            return;
        }
        if self.is_demo.get() {
            for (_, mut poll) in elapsed {
                poll.closed = true;
                self.apply_poll_update(PollUpdate {
                    solution_media: None,
                    id: poll.id,
                    target: None,
                    definition: Some(poll),
                    results: None,
                    total: None,
                    solution: None,
                    partial: false,
                });
            }
            return;
        }
        self.render_poll_change();
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        let expected: Vec<_> = elapsed
            .into_iter()
            .map(|(id, poll)| (id, poll.id))
            .collect();
        self.job(
            async move {
                tokio::time::timeout(
                    Duration::from_secs(12),
                    client.refresh_timed_polls(target.chat, &expected),
                )
                .await?
            },
            |ui, result| {
                if let Ok(updates) = result {
                    for update in updates {
                        ui.accept_poll_response(update);
                    }
                }
            },
        );
    }

    fn send_message(self: &Rc<Self>) {
        let client = self.client.borrow().clone();
        if client.is_none() && !self.is_demo.get() {
            return;
        }
        self.send_message_with(move |request, progress| async move {
            client
                .context("Нет подключения к Telegram")?
                .send_with_progress(request, progress)
                .await
        });
    }

    fn send_message_with<F>(
        self: &Rc<Self>,
        send: impl FnOnce(crate::model::OutgoingMessage, Option<watch::Sender<u64>>) -> F,
    ) where
        F: Future<Output = Result<Vec<Message>>> + Send + 'static,
    {
        if !self.send.is_sensitive() {
            return;
        }
        let Some(target) = self.conversation() else {
            return;
        };
        let chat = target.chat;
        let original = editor_text(&self.input.buffer());
        let text = original.trimmed();
        let uploads = self
            .uploads
            .borrow()
            .get(&target)
            .cloned()
            .unwrap_or_default();
        let reply = self.replies.borrow().get(&target).cloned();
        let reply_to = reply.as_ref().map(|reply| reply.id);
        if self.is_demo.get() {
            let id = self.next_demo_message();
            let message = Message {
                id,
                topic: target.topic,
                text: text.text,
                styles: text.spans,
                links: Vec::new(),
                sender: demo::OWN_NAME.into(),
                sender_peer: None,
                sender_avatar: Some(demo::OWN_AVATAR),
                self_authored: true,
                outgoing: true,
                timestamp: demo::now(),
                attachment: None,
                photo_preview: false,
                media_dimensions: None,
                media_spoiler: None,
                playback: None,
                audio: None,
                thumbnail: None,
                poll: None,
                sticker: None,
                reply_to,
                reply_preview: reply.map(|reply| reply.preview),
                can_reply: true,
                can_edit: uploads.is_empty(),
                can_moderate_sender: false,
                can_delete: true,
                unread_reaction: false,
                unread_mention: false,
                can_close_poll: false,
                can_forward: true,
                forwarded: false,
                pinned: false,
                reactions: Vec::new(),
                edited: false,
                inline_preview: None,
                ephemeral: false,
                album: (uploads.len() > 1).then_some(i64::from(id)),
                bot_markup: None,
            };
            self.input.buffer().set_text("");
            self.uploads.borrow_mut().remove(&target);
            self.replies.borrow_mut().remove(&target);
            self.update_send_button();
            let messages = if uploads.is_empty() {
                vec![message]
            } else {
                uploads
                    .into_iter()
                    .enumerate()
                    .map(|(index, upload)| {
                        let first = index == 0;
                        let id = if first {
                            message.id
                        } else {
                            self.next_demo_message()
                        };
                        let photo = upload.kind == UploadKind::Photo;
                        Message {
                            id,
                            photo_preview: photo,
                            media_dimensions: None,
                            media_spoiler: None,
                            thumbnail: photo
                                .then_some(crate::model::AttachmentThumbnail::Photo(i64::from(id))),
                            text: if first {
                                message.text.clone()
                            } else {
                                String::new()
                            },
                            styles: if first {
                                message.styles.clone()
                            } else {
                                Vec::new()
                            },
                            attachment: Some(upload.name),
                            reply_to: message.reply_to.filter(|_| first),
                            reply_preview: message.reply_preview.clone().filter(|_| first),
                            ..message.clone()
                        }
                    })
                    .collect()
            };
            self.consume_bot_reply(target);
            self.add_demo_messages(target, messages);
            self.start_demo_slow_mode(chat);
            return;
        }
        self.sending.set(true);
        self.upload_errors.borrow_mut().remove(&target);
        let progress = self.start_upload_progress(target, &uploads);
        self.update_send_button();
        let random_ids =
            self.send_attempts
                .borrow_mut()
                .begin(target, &text, reply_to, &uploads, || {
                    (i64::from(glib::random_int()) << 32) | i64::from(glib::random_int()) | 1
                });
        let request = crate::model::OutgoingMessage {
            target,
            text,
            uploads: uploads.clone(),
            reply_to,
            random_ids: random_ids.clone(),
        };
        self.job(send(request, progress), move |ui, result| {
            ui.upload_transfer.take();
            ui.sending.set(false);
            match result {
                Ok(mut messages) => {
                    ui.send_attempts.borrow_mut().delivered(target, &random_ids);
                    ui.consume_bot_reply(target);
                    ui.refresh_slow_mode_if_enabled(chat);
                    for message in &mut messages {
                        if message.reply_to == reply_to && message.reply_preview.is_none() {
                            message.reply_preview =
                                reply.as_ref().map(|reply| reply.preview.clone());
                        }
                    }
                    if ui.uploads.borrow().get(&target) == Some(&uploads) {
                        ui.uploads.borrow_mut().remove(&target);
                    }
                    if ui.replies.borrow().get(&target) == reply.as_ref() {
                        ui.replies.borrow_mut().remove(&target);
                    }
                    if ui.conversation() == Some(target) {
                        if editor_text(&ui.input.buffer()) == original {
                            ui.input.buffer().set_text("");
                        }
                        if ui.search_anchor.get().is_some() || !ui.loaded.get() {
                            ui.history_cache.borrow_mut().remove_conversation(target);
                            ui.reopen_conversation(None);
                        } else {
                            ui.messages
                                .borrow_mut()
                                .extend(messages.into_iter().map(|message| (message.id, message)));
                            ui.render_history(true);
                        }
                    } else {
                        ui.history_cache.borrow_mut().remove_conversation(target);
                        if ui.drafts.borrow().get(&target) == Some(&original) {
                            ui.drafts.borrow_mut().remove(&target);
                        }
                    }
                    ui.refresh_chats();
                    if ui.conversation() == Some(target)
                        && ui.search_anchor.get().is_none()
                        && uploads.len() > 1
                    {
                        ui.load_history(None);
                    }
                }
                Err(error) => {
                    let wait = ui.note_slow_mode_error(chat, &error);
                    if !uploads.is_empty() && ui.uploads.borrow().get(&target) == Some(&uploads) {
                        ui.upload_errors
                            .borrow_mut()
                            .insert(target, wait.unwrap_or_else(|| error.to_string()));
                    } else if let Some(wait) = wait {
                        if ui.selection.get() != Some(chat) {
                            ui.toast(&wait);
                        }
                    } else {
                        ui.toast(&format!("Не удалось отправить сообщение. {error}"));
                    }
                }
            }
            ui.update_send_button();
        });
    }

    fn edit_message(self: &Rc<Self>, chat: i64, id: i32, initial: FormattedText, retry: bool) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let dialog = adw::AlertDialog::builder()
            .heading("Редактировать сообщение")
            .close_response("cancel")
            .default_response("save")
            .build();
        dialog.add_response("cancel", "Отмена");
        dialog.add_response("save", "Сохранить");
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        let editor = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .accepts_tab(false)
            .top_margin(8)
            .bottom_margin(8)
            .left_margin(10)
            .right_margin(10)
            .build();
        editor.update_property(&[gtk::accessible::Property::Label("Текст сообщения")]);
        setup_editor(&editor);
        let buffer = editor.buffer();
        set_editor_text(&buffer, &initial);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&editor)
            .min_content_height(96)
            .max_content_height(230)
            .propagate_natural_height(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        scroll.add_css_class("card");
        dialog.set_extra_child(Some(&scroll));
        dialog.set_focus(Some(&editor));
        dialog.set_response_enabled("save", retry);
        let update_save = Rc::new(glib::clone!(
            #[weak]
            dialog,
            move |buffer: &gtk::TextBuffer| {
                let text = editor_text(buffer).trimmed();
                dialog.set_response_enabled(
                    "save",
                    !text.text.is_empty()
                        && (retry || text != initial)
                        && text.text.chars().count() <= 4096,
                );
            }
        ));
        buffer.connect_changed({
            let update_save = update_save.clone();
            move |buffer| update_save(buffer)
        });
        for signal in ["apply-tag", "remove-tag"] {
            let update_save = update_save.clone();
            buffer.connect_local(signal, true, move |values| {
                if let Ok(buffer) = values[0].get::<gtk::TextBuffer>() {
                    update_save(&buffer);
                }
                None
            });
        }
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            if dialog.choose_future(Some(&window)).await != "save" {
                return;
            }
            let Some(ui) = weak.upgrade() else { return };
            let text = editor_text(&buffer).trimmed();
            if ui.is_demo.get() {
                ui.apply_text_edit(chat, id, text);
                return;
            }
            let Some(client) = ui.client.borrow().clone() else {
                return;
            };
            let request_text = text.clone();
            ui.job(
                async move { client.edit_text(chat, id, request_text).await },
                move |ui, result| match result {
                    Ok(()) => {
                        ui.apply_text_edit(chat, id, text);
                        ui.refresh_chats();
                        if ui.selection.get() == Some(chat) {
                            ui.load_history(None);
                        }
                    }
                    Err(error) => {
                        if ui.selection.get() == Some(chat) {
                            ui.edit_message(chat, id, text, true);
                        }
                        ui.toast(&format!("Не удалось сохранить правку. {error}"));
                    }
                },
            );
        });
    }

    fn next_demo_message(&self) -> i32 {
        let id = self.demo_next_message.get();
        self.demo_next_message.set(id + 1);
        id
    }

    fn add_demo_messages(self: &Rc<Self>, target: Conversation, messages: Vec<Message>) {
        let chat = target.chat;
        let Some(last) = messages.last() else { return };
        if !self.chats.borrow().iter().any(|item| item.id == chat)
            && let Some(contact) = self
                .external_chat
                .borrow()
                .as_ref()
                .filter(|item| item.id == chat)
        {
            self.chats.borrow_mut().insert(0, contact.clone());
        }
        self.history_cache.borrow_mut().remove_conversation(target);
        if let Some(chat) = self
            .chats
            .borrow_mut()
            .iter_mut()
            .find(|item| item.id == chat)
        {
            chat.preview = messages
                .iter()
                .find(|message| !message.text.is_empty() || message.poll.is_some())
                .map(|message| message.preview_text().into_owned())
                .unwrap_or_else(|| "Вложение".into());
            chat.last_activity = last.timestamp;
            chat.last_message_id = last.id;
            chat.preview_outgoing = last.outgoing && last.self_authored;
            chat.preview_sender = chat.group.then(|| {
                last.displayed_sender(self.own_name.borrow().as_deref())
                    .to_owned()
            });
            chat.preview_image = last.preview_image(chat.id);
        }
        self.demo_messages
            .borrow_mut()
            .entry(chat)
            .or_insert_with(|| demo::history(chat))
            .extend(messages.iter().cloned());
        if self.conversation() == Some(target) {
            self.messages
                .borrow_mut()
                .extend(messages.into_iter().map(|message| (message.id, message)));
            self.render_history(true);
        }
        self.render_chats();
    }

    fn forward_message(self: &Rc<Self>, source: i64, message: Message) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if self.sending.get() {
            self.toast("Дождитесь текущей отправки");
            return;
        }
        let dialog = adw::AlertDialog::builder()
            .heading("Переслать сообщение")
            .close_response("cancel")
            .build();
        dialog.add_response("cancel", "Отмена");
        let chats = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let destination = Rc::new(Cell::new(None));
        for chat in self.chats.borrow().iter().filter(|chat| chat.can_write) {
            let button = gtk::Button::new();
            button.add_css_class("flat");
            let title = label(&chat.title, "");
            title.set_ellipsize(gtk::pango::EllipsizeMode::End);
            button.set_child(Some(&title));
            let chat = chat.id;
            button.connect_clicked(glib::clone!(
                #[weak]
                dialog,
                #[strong]
                destination,
                move |_| {
                    destination.set(Some(chat));
                    dialog.close();
                }
            ));
            chats.append(&button);
        }
        let scroll = gtk::ScrolledWindow::builder()
            .child(&chats)
            .max_content_height(280)
            .propagate_natural_height(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        dialog.set_extra_child(Some(&scroll));
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            dialog.choose_future(Some(&window)).await;
            let (Some(ui), Some(chat)) = (weak.upgrade(), destination.get()) else {
                return;
            };
            if ui.chat_view(chat).is_some_and(|chat| chat.forum) {
                ui.choose_forum_topic(chat, false, move |ui, topic| {
                    if topic.closed {
                        ui.toast("Тема закрыта");
                    } else {
                        ui.forward_to(
                            source,
                            message.clone(),
                            Conversation {
                                chat,
                                topic: Some(topic.id),
                            },
                        );
                    }
                });
            } else {
                ui.forward_to(source, message, chat.into());
            }
        });
    }

    fn forward_to(self: &Rc<Self>, source: i64, message: Message, target: Conversation) {
        let chat = target.chat;
        if self.sending.get() {
            self.toast("Дождитесь текущей отправки");
            return;
        }
        if let Some(wait) = self.slow_mode_remaining(chat) {
            self.toast(&slow_mode_status(wait));
            return;
        }
        if self.is_demo.get() {
            self.add_demo_messages(
                target,
                vec![Message {
                    id: self.next_demo_message(),
                    topic: target.topic,
                    timestamp: demo::now(),
                    sender: demo::OWN_NAME.into(),
                    sender_peer: None,
                    sender_avatar: Some(demo::OWN_AVATAR),
                    self_authored: true,
                    outgoing: true,
                    reply_to: None,
                    reply_preview: None,
                    can_edit: false,
                    can_moderate_sender: false,
                    can_delete: true,
                    unread_reaction: false,
                    unread_mention: false,
                    can_close_poll: false,
                    forwarded: true,
                    pinned: false,
                    reactions: Vec::new(),
                    edited: false,
                    album: None,
                    bot_markup: None,
                    ..message
                }],
            );
            self.start_demo_slow_mode(chat);
            self.toast("Сообщение переслано");
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        self.sending.set(true);
        self.update_send_button();
        self.job(
            async move { client.forward_message(source, message.id, target).await },
            move |ui, result| {
                ui.sending.set(false);
                ui.update_send_button();
                match result {
                    Ok(message) => {
                        ui.refresh_slow_mode_if_enabled(chat);
                        ui.history_cache.borrow_mut().remove_conversation(target);
                        if ui.conversation() == Some(target) && ui.search_anchor.get().is_none() {
                            ui.messages.borrow_mut().insert(message.id, message);
                            ui.render_history(true);
                        }
                        ui.refresh_chats();
                        ui.toast("Сообщение переслано");
                    }
                    Err(error) => {
                        let error = ui
                            .note_slow_mode_error(chat, &error)
                            .unwrap_or_else(|| error.to_string());
                        ui.toast(&format!("Не удалось переслать сообщение. {error}"));
                    }
                }
            },
        );
    }

    fn apply_text_edit(self: &Rc<Self>, chat: i64, id: i32, text: FormattedText) {
        self.history_cache.borrow_mut().remove(chat);
        if self.selection.get() == Some(chat) {
            self.revealed_spoilers.borrow_mut().remove(&id);
        }
        if self.is_demo.get() {
            let mut demo = self.demo_messages.borrow_mut();
            if let Some(messages) = demo.get_mut(&chat)
                && let Some(message) = messages.iter_mut().find(|message| message.id == id)
            {
                message.text.clone_from(&text.text);
                message.styles.clone_from(&text.spans);
                message.links.clear();
                message.edited = true;
                if messages.last().is_some_and(|message| message.id == id)
                    && let Some(chat) = self
                        .chats
                        .borrow_mut()
                        .iter_mut()
                        .find(|item| item.id == chat)
                {
                    chat.preview = redact_spoilers(&text.text, &text.spans).into_owned();
                }
                self.render_chats();
            }
        }
        if self.selection.get() == Some(chat)
            && let Some(message) = self.messages.borrow_mut().get_mut(&id)
        {
            message.text = text.text;
            message.styles = text.spans;
            message.links.clear();
            message.edited = true;
        }
        if self.selection.get() == Some(chat) {
            if self.pins.contains_any(&[id]) {
                self.refresh_pins()
            }
            self.render_history(false);
        }
    }

    fn delete_message(self: &Rc<Self>, chat: i64, id: i32) {
        if self.selection.get() != Some(chat)
            || !self
                .messages
                .borrow()
                .get(&id)
                .is_some_and(|message| message.can_delete)
        {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let saved_messages = self
            .chats
            .borrow()
            .iter()
            .any(|item| item.id == chat && item.saved_messages)
            || self
                .external_chat
                .borrow()
                .as_ref()
                .is_some_and(|item| item.id == chat && item.saved_messages);
        let dialog = adw::AlertDialog::builder()
            .heading("Удалить сообщение?")
            .body(if saved_messages {
                "Сохранённая копия будет удалена из «Избранного»."
            } else {
                "Сообщение будет удалено для всех участников чата."
            })
            .close_response("cancel")
            .default_response("cancel")
            .build();
        dialog.add_response("cancel", "Отмена");
        dialog.add_response(
            "delete",
            if saved_messages {
                "Удалить"
            } else {
                "Удалить для всех"
            },
        );
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            if dialog.choose_future(Some(&window)).await != "delete" {
                return;
            }
            let Some(ui) = weak.upgrade() else { return };
            if ui.is_demo.get() {
                if !ui
                    .demo_messages
                    .borrow()
                    .get(&chat)
                    .is_some_and(|messages| {
                        messages
                            .iter()
                            .any(|message| message.id == id && message.can_delete)
                    })
                {
                    ui.toast("Право удаления сообщения больше недоступно");
                    return;
                }
                ui.apply_deletion(chat, id);
                return;
            }
            let Some(client) = ui.client.borrow().clone() else {
                return;
            };
            ui.job(
                async move { client.delete_message(chat, id).await },
                move |ui, result| match result {
                    Ok(()) => {
                        ui.apply_deletion(chat, id);
                        ui.refresh_chats();
                        if ui.selection.get() == Some(chat) {
                            ui.load_history(None);
                        }
                    }
                    Err(error) => ui.toast(&format!("Не удалось удалить сообщение. {error}")),
                },
            );
        });
    }

    fn apply_deletion(self: &Rc<Self>, chat: i64, id: i32) {
        self.demo_poll_media.borrow_mut().remove(&(chat, id));
        self.demo_poll_slot_media
            .borrow_mut()
            .retain(|(source_chat, source_id, _), _| (*source_chat, *source_id) != (chat, id));
        self.history_cache.borrow_mut().remove(chat);
        if self.is_demo.get()
            && let Some(messages) = self.demo_messages.borrow_mut().get_mut(&chat)
        {
            messages.retain(|message| message.id != id);
            if let Some(chat) = self
                .chats
                .borrow_mut()
                .iter_mut()
                .find(|item| item.id == chat)
            {
                let last = messages.last();
                chat.preview = last
                    .map(|message| message.preview_text().into_owned())
                    .unwrap_or_default();
                chat.last_activity = last.map_or(0, |m| m.timestamp);
                chat.last_message_id = last.map_or(0, |m| m.id);
                chat.preview_outgoing = last.is_some_and(|m| m.outgoing && m.self_authored);
                chat.preview_sender = last.filter(|_| chat.group).map(|message| {
                    message
                        .displayed_sender(self.own_name.borrow().as_deref())
                        .to_owned()
                });
                chat.preview_image = last.and_then(|message| message.preview_image(chat.id));
            }
            self.render_chats();
        }
        self.replies
            .borrow_mut()
            .retain(|target, reply| target.chat != chat || reply.id != id);
        if self.selection.get() == Some(chat) {
            self.messages.borrow_mut().remove(&id);
            if self.pins.contains_any(&[id]) {
                self.refresh_pins()
            }
            self.update_send_button();
            self.render_history(false);
        }
    }

    fn set_message_pinned(self: &Rc<Self>, chat: i64, id: i32, pinned: bool) {
        if self.is_demo.get() {
            if let Some(messages) = self.demo_messages.borrow_mut().get_mut(&chat)
                && let Some(message) = messages.iter_mut().find(|message| message.id == id)
            {
                message.pinned = pinned;
            }
            self.apply_message_pin(chat, id, pinned);
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        self.job(
            async move { client.set_message_pinned(chat, id, pinned).await },
            move |ui, result| match result {
                Ok(()) => {
                    ui.apply_message_pin(chat, id, pinned);
                    ui.refresh_chats();
                    if ui.selection.get() == Some(chat) {
                        ui.load_history(None);
                    }
                }
                Err(error) => ui.toast(&format!("Не удалось изменить закрепление. {error}")),
            },
        );
    }

    fn apply_message_pin(self: &Rc<Self>, chat: i64, id: i32, pinned: bool) {
        self.history_cache.borrow_mut().remove(chat);
        if self.selection.get() != Some(chat) {
            return;
        }
        if let Some(message) = self.messages.borrow_mut().get_mut(&id) {
            message.pinned = pinned;
        }
        self.refresh_pins();
        self.render_history(false);
    }

    fn toggle_reaction(self: &Rc<Self>, chat: i64, id: i32, choice: crate::model::ReactionChoice) {
        if self.is_demo.get() {
            let mut history = self.demo_messages.borrow_mut();
            let Some(message) = history
                .get_mut(&chat)
                .and_then(|messages| messages.iter_mut().find(|message| message.id == id))
            else {
                return;
            };
            if let Some(reaction) = message
                .reactions
                .iter_mut()
                .find(|item| choice.matches(item))
            {
                reaction.chosen = !reaction.chosen;
                reaction.count += if reaction.chosen { 1 } else { -1 };
                message.reactions.retain(|item| item.count > 0);
            } else {
                message.reactions.push(Reaction {
                    can_list: true,
                    emoji: choice.emoji,
                    custom: choice.custom,
                    count: 1,
                    chosen: true,
                });
            }
            self.apply_reactions(chat, id, message.reactions.clone());
            return;
        }
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        if !self.reacting.borrow_mut().insert((chat, id)) {
            return;
        }
        self.job(
            async move { client.toggle_reaction(chat, id, choice).await },
            move |ui, result| {
                ui.reacting.borrow_mut().remove(&(chat, id));
                match result {
                    Ok(reactions) => {
                        ui.apply_reactions(chat, id, reactions);
                        if ui.selection.get() == Some(chat) {
                            ui.load_history(None);
                        }
                    }
                    Err(error) => ui.toast(&format!("Не удалось изменить реакцию. {error}")),
                }
            },
        );
    }

    fn apply_reactions(self: &Rc<Self>, chat: i64, id: i32, reactions: Vec<Reaction>) {
        self.history_cache.borrow_mut().remove(chat);
        if self.selection.get() == Some(chat) {
            if let Some(message) = self.messages.borrow_mut().get_mut(&id) {
                message.reactions = reactions;
            }
            self.render_history(false);
        }
    }

    fn launch_document(self: &Rc<Self>, path: std::path::PathBuf) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let launcher = gtk::FileLauncher::new(Some(&gtk::gio::File::for_path(path)));
        glib::MainContext::default().spawn_local(glib::clone!(
            #[weak(rename_to=ui)]
            self,
            async move {
                if let Err(error) = launcher.launch_future(Some(&window)).await
                    && !error.matches(gtk::DialogError::Dismissed)
                {
                    ui.toast("Не удалось открыть файл");
                }
            }
        ));
    }

    fn save_file(self: &Rc<Self>, chat: i64, id: i32, name: String) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        self.save_file_from(window.upcast(), chat, id, name);
    }

    fn save_file_from(self: &Rc<Self>, window: gtk::Window, chat: i64, id: i32, name: String) {
        self.save_file_source_from(window, chat, id, name, None, None);
    }

    fn save_file_source_from(
        self: &Rc<Self>,
        window: gtk::Window,
        chat: i64,
        id: i32,
        name: String,
        poll_media: Option<crate::model::PollMediaRequest>,
        log: Option<(crate::model::LogFile, Option<adw::ToolbarView>)>,
    ) {
        #[cfg(test)]
        if let Some(request) = poll_media.as_ref()
            && let Some(hook) = self.poll_save_hook.borrow().clone()
        {
            hook(request, &name);
            return;
        }
        let viewer = window
            .downcast_ref::<adw::Window>()
            .and_then(|window| window.content().and_downcast::<adw::ToastOverlay>())
            .and_then(|overlay| overlay.child().and_downcast::<adw::ToolbarView>())
            .or_else(|| log.as_ref().and_then(|(_, t)| t.clone()));
        let journal = log.map(|(f, _)| f);
        if self.downloading.replace(true) {
            if let Some(transfer) = self.download.borrow().as_ref() {
                transfer.show_in(viewer.as_ref());
            }
            return;
        }
        let dialog = gtk::FileDialog::builder()
            .title("Сохранить вложение")
            .initial_name(&name)
            .build();
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let target = dialog.save_future(Some(&window)).await;
            let Some(ui) = weak.upgrade() else { return };
            let Ok(target) = target else {
                ui.downloading.set(false);
                return;
            };
            let Some(path) = target.path() else {
                ui.downloading.set(false);
                ui.toast("Выберите локальный каталог");
                return;
            };
            let client = ui.client.borrow().clone();
            let selected_video = ui
                .is_demo
                .get()
                .then(|| match poll_media.as_ref() {
                    Some(request) => ui.demo_poll_slot_attachment(request).ok().flatten(),
                    None if journal.is_none() => ui.demo_poll_attachment(chat, id),
                    None => None,
                })
                .flatten()
                .and_then(|media| media.as_video().cloned());
            let fixture = ui
                .is_demo
                .get()
                .then(|| {
                    if let Some(file) = &journal {
                        return chat_tools::demo_file(file);
                    }
                    if let Some(request) = poll_media.as_ref() {
                        return ui.demo_poll_media_bytes(request).ok();
                    }
                    if let Some(photo) = ui.demo_poll_photo(chat, id) {
                        return Some(photo.bytes().to_vec());
                    }
                    match (chat, id) {
                        (1, 83) => Some(demo::FILE_CONTENT.as_bytes().to_vec()),
                        (5, 1) | (2, 3..=5) => {
                            Some(include_bytes!("../data/demo-audio.wav").to_vec())
                        }
                        (5, 2) => Some(include_bytes!("../data/demo-video.webm").to_vec()),
                        (5, 3) => Some(include_bytes!("../data/demo-voice.ogg").to_vec()),
                        (1, 84) | (3, 1) | (6, 2) | (6, demo::SAMPLE_QUIZ_ID) => Some(
                            ui.demo_image
                                .get_or_init(demo_texture)
                                .save_to_png_bytes()
                                .to_vec(),
                        ),
                        _ => ui
                            .demo_messages
                            .borrow()
                            .get(&chat)
                            .and_then(|messages| messages.iter().find(|message| message.id == id))
                            .and_then(|message| message.sticker.as_ref())
                            .map(|sticker| match sticker.kind {
                                crate::model::StickerKind::Static => {
                                    include_bytes!("../data/demo-sticker.webp").to_vec()
                                }
                                crate::model::StickerKind::Video => {
                                    include_bytes!("../data/demo-sticker-video.webm").to_vec()
                                }
                                crate::model::StickerKind::Animated => {
                                    include_bytes!("../data/demo-sticker.tgs").to_vec()
                                }
                            }),
                    }
                })
                .flatten();
            let filename = path.file_name().and_then(|s| s.to_str()).unwrap_or(&name);
            let (progress, cancelled) = ui.begin_download(filename, viewer.as_ref());
            let document = (journal.is_none()
                && poll_media.is_none()
                && ui.selection.get() == Some(chat)
                && ui.messages.borrow().get(&id).is_some_and(|m| {
                    !m.ephemeral && m.playback.is_none() && !m.photo_preview && m.sticker.is_none()
                }))
            .then(|| path.clone());
            let save = async move {
                if let Some(client) = client {
                    if let Some(request) = poll_media {
                        client.save_poll_media(&request, path, progress).await
                    } else {
                        client
                            .save(chat, id, journal.as_ref(), path, progress)
                            .await
                    }
                } else if let Some(video) = selected_video {
                    video.save(path, progress).await
                } else {
                    let bytes = fixture.context("Демонстрационное вложение недоступно")?;
                    let mut output = PendingSave::new(path)?;
                    output.track(progress, Some(bytes.len()));
                    output.write(&bytes).await?;
                    output.finish(Some(bytes.len())).await
                }
            };
            ui.job(
                async move {
                    tokio::select! {
                        Ok(()) = cancelled => Ok(false),
                        result = save => result.map(|_| true)
                    }
                },
                move |ui, result| {
                    if matches!(result, Ok(true))
                        && let Some(path) = document.filter(|p| safe_document(p))
                    {
                        if ui.selection.get() == Some(chat)
                            && let Some(bubble) = ui.message_bubble(id)
                            && let Some(button) = named_child(&bubble, &format!("attachment-{id}"))
                                .and_downcast::<gtk::Button>()
                            && button.has_css_class("document-card")
                        {
                            set_document_action(&button, &name, true);
                        }
                        ui.saved_documents
                            .borrow_mut()
                            .insert((chat, id), (name, path));
                    }
                    ui.finish_download(result);
                },
            );
        });
    }

    fn viewer_save(
        self: &Rc<Self>,
        chat: i64,
        id: i32,
        fallback: &str,
    ) -> crate::media_viewer::SaveAttachment {
        let name = self
            .messages
            .borrow()
            .get(&id)
            .and_then(|message| message.attachment.clone())
            .unwrap_or_else(|| fallback.to_owned());
        Box::new(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            move |viewer| ui.save_file_from(viewer.clone().upcast(), chat, id, name.clone())
        ))
    }

    fn begin_media_preview(&self) -> u64 {
        self.preview_generation(false)
    }

    fn open_playback(self: &Rc<Self>, chat: i64, id: i32, media: PlayableMedia) {
        self.play_in(chat, id, media, None);
    }

    fn preview_generation(&self, reuse: bool) -> u64 {
        if !reuse && let Some(previous) = self.media_viewer.upgrade() {
            previous.close();
        }
        let next = self.media_generation.get().wrapping_add(1);
        self.media_generation.set(next);
        next
    }

    fn play_in(
        self: &Rc<Self>,
        chat: i64,
        id: i32,
        media: PlayableMedia,
        reuse: Option<adw::Window>,
    ) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if matches!(media, PlayableMedia::Audio | PlayableMedia::Voice) {
            if self.selection.get() != Some(chat)
                || !self
                    .messages
                    .borrow()
                    .get(&id)
                    .is_some_and(|m| m.playback == Some(media) && self.audio_available(m))
            {
                return;
            }
            let active = self
                .inline_audio
                .borrow()
                .as_ref()
                .filter(|audio| audio.origin == AudioOrigin::Message(chat, id))
                .map(|audio| audio.player.clone());
            if let Some(player) = active {
                if player.is_loading() {
                    self.stop_audio();
                } else {
                    player.toggle();
                }
                return;
            }
        }
        if matches!(media, PlayableMedia::Video { .. }) {
            self.pause_for_video();
            self.preview_generation(reuse.is_some());
        } else if self.inline_audio.take().is_none() {
            // Moving through the queue must not close a photo opened during playback.
            self.begin_media_preview();
        }
        let demo = self.is_demo.get();
        let selected_video = self
            .demo_poll_attachment(chat, id)
            .and_then(|media| media.as_video().cloned());
        let client = self.client.borrow().clone();
        let context = crate::media_viewer::PlaybackContext {
            runtime: self.runtime.clone(),
            media,
            muted: demo,
            load: Box::new(move |progress, whole| {
                let client = client.clone();
                let selected_video = selected_video.clone();
                Box::pin(async move {
                    if demo {
                        if let Some(video) = selected_video {
                            let total = video.upload().size() as u64;
                            progress.send_replace(crate::model::PlaybackProgress {
                                received: total,
                                total,
                            });
                            return video
                                .playback()
                                .await
                                .map(crate::model::PlaybackSource::File);
                        }
                        demo::playback_preview(media, progress, whole).await
                    } else {
                        client
                            .context("Нет подключения к Telegram")?
                            .playback_preview(chat, id, progress, whole)
                            .await
                    }
                })
            }),
        };
        if matches!(media, PlayableMedia::Audio | PlayableMedia::Voice) {
            let Some(card) = self.audio_cards.borrow().get(&id).cloned() else {
                return;
            };
            self.start_audio(context, card, chat, id, media);
        } else {
            let viewer = crate::media_viewer::open_with_header(
                &window,
                context,
                Some(self.viewer_save(chat, id, "Видео")),
                reuse,
                |window, header| self.gallery(window, header, chat, id),
            );
            self.music_viewer_controls(&viewer);
            self.media_viewer.set(Some(&viewer));
        }
    }

    fn open_photo_preview(self: &Rc<Self>, chat: i64, id: i32) {
        self.photo_in(chat, id, None);
    }

    fn photo_in(self: &Rc<Self>, chat: i64, id: i32, reuse: Option<adw::Window>) {
        let request = self.preview_generation(reuse.is_some());
        let save = self.viewer_save(chat, id, "Фотография.png");
        if self.is_demo.get() {
            let selected = self.demo_poll_photo(chat, id);
            if let Some(photo) = selected {
                match gtk::gdk::Texture::from_bytes(&glib::Bytes::from(photo.bytes())) {
                    Ok(texture) => self.present_photo(&texture, save, Some((chat, id)), reuse),
                    Err(error) => self.toast(&format!("Не удалось показать фото. {error}")),
                }
            } else {
                self.present_photo(
                    self.demo_image.get_or_init(demo_texture).upcast_ref(),
                    save,
                    Some((chat, id)),
                    reuse,
                );
            }
        } else if let Some(client) = self.client.borrow().clone() {
            if let Some(viewer) = &reuse {
                let toolbar = adw::ToolbarView::new();
                toolbar.add_top_bar(&adw::HeaderBar::new());
                let spinner = gtk::Spinner::builder()
                    .spinning(true)
                    .halign(gtk::Align::Center)
                    .valign(gtk::Align::Center)
                    .build();
                toolbar.set_content(Some(&spinner));
                viewer.set_content(Some(&toolbar));
                viewer.set_title(Some("Загрузка фотографии…"));
            }
            let target = self.conversation();
            let progress = adw::Toast::new("Загрузка фотографии…");
            self.toasts.add_toast(progress.clone());
            self.job(
                async move { client.photo_preview(chat, id).await },
                move |ui, result| {
                    progress.dismiss();
                    if ui.media_generation.get() != request {
                        return;
                    }
                    if let Some(viewer) = &reuse {
                        if !viewer.is_visible() {
                            return;
                        }
                        if ui.conversation() != target || !ui.gallery_ids().contains(&id) {
                            viewer.close();
                            return;
                        }
                    }
                    let texture = result.and_then(|bytes| {
                        gtk::gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes))
                            .map_err(anyhow::Error::from)
                    });
                    match texture {
                        Ok(texture) => ui.present_photo(&texture, save, Some((chat, id)), reuse),
                        Err(error) => {
                            if let Some(viewer) = reuse {
                                viewer.close();
                            }
                            ui.toast(&format!("Не удалось открыть фотографию. {error}"));
                        }
                    }
                },
            );
        }
    }

    fn present_photo(
        self: &Rc<Self>,
        texture: &gtk::gdk::Texture,
        save: crate::media_viewer::SaveAttachment,
        item: Option<(i64, i32)>,
        reuse: Option<adw::Window>,
    ) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let screen = crate::media_viewer::monitor_size(&window);
        let viewer =
            reuse.unwrap_or_else(|| crate::media_viewer::viewer_window(&window, "Фотография"));
        viewer.set_title(Some("Фотография"));
        self.media_viewer.set(Some(&viewer));
        let toolbar = adw::ToolbarView::new();
        let toasts = adw::ToastOverlay::new();
        let header = adw::HeaderBar::builder()
            .show_title(false)
            .decoration_layout(":close")
            .build();
        let save_button =
            crate::media_viewer::action_button("document-save-symbolic", "Сохранить вложение");
        save_button.connect_clicked(glib::clone!(
            #[weak]
            viewer,
            move |_| save(&viewer)
        ));
        header.pack_start(&save_button);
        let copy_button =
            crate::media_viewer::action_button("edit-copy-symbolic", "Скопировать изображение");
        copy_button.connect_clicked(glib::clone!(
            #[strong]
            texture,
            #[weak]
            toasts,
            move |button| {
                button.clipboard().set_texture(&texture);
                toasts.add_toast(adw::Toast::new("Изображение скопировано"));
            }
        ));
        header.pack_start(&copy_button);
        toolbar.add_top_bar(&header);
        toasts.set_child(Some(&toolbar));
        self.compact_player(&toolbar);
        viewer.set_content(Some(&toasts));
        if let Some((chat, id)) = item {
            self.gallery(&viewer, &header, chat, id);
        }
        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Contain)
            .can_shrink(true)
            .alternative_text("Предпросмотр фотографии")
            .paintable(texture)
            .build();
        picture.update_property(&[gtk::accessible::Property::Label("Предпросмотр фотографии")]);
        let (header_width, _, _, _) = header.measure(gtk::Orientation::Horizontal, -1);
        let (header_height, _, _, _) = header.measure(gtk::Orientation::Vertical, -1);
        let (width, height) = photo_viewport(
            (texture.width(), texture.height()),
            screen,
            (header_width, header_height),
            crate::media_viewer::frame_spacing(&viewer),
            cfg!(windows),
        );
        let content = gtk::Overlay::new();
        content.add_css_class("media-stage");
        content.add_overlay(&picture);
        toolbar.set_content(Some(&content));
        viewer.set_default_size(width.max(header_width), height + header_height);

        if !viewer.is_realized() {
            crate::media_viewer::constrain_to_workspace(&viewer, screen);
        }
        #[cfg(windows)]
        viewer.set_size_request(width.max(header_width), height + header_height);
        let close = gtk::EventControllerKey::new();
        close.set_propagation_phase(gtk::PropagationPhase::Capture);
        close.connect_key_pressed(glib::clone!(
            #[weak]
            viewer,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| {
                if key == gtk::gdk::Key::Escape {
                    viewer.close();
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
        ));
        toasts.add_controller(close);
        viewer.present();
    }

    fn append_message_text(self: &Rc<Self>, bubble: &gtk::Box, message: &Message) {
        if message.text.is_empty() {
            return;
        }
        let label = label("", "");
        label.set_widget_name(&format!("message-text-{}", message.id));
        label.add_css_class("message-body");
        label.set_selectable(!message.ephemeral);
        let formatted = message.formatted_text();
        let hidden = formatted
            .spans
            .iter()
            .any(|span| span.style == TextStyle::Spoiler)
            && self.revealed_spoilers.borrow().get(&message.id) != Some(&formatted);
        let links = message.links.clone();
        let code = Rc::new(RefCell::new(render_message(
            &label, &formatted, &links, hidden,
        )));
        let id = message.id;
        let generation = self.generation.get();
        let target = self.conversation();
        bubble.append(&label);
        label.connect_activate_link(glib::clone!(
            #[weak(rename_to = ui)]
            self,
            #[upgrade_or]
            glib::Propagation::Stop,
            move |label, uri| {
                if label.selection_bounds().is_some()
                    || ui.generation.get() != generation
                    || ui.conversation() != target
                    || !label.is_mapped()
                {
                    return glib::Propagation::Stop;
                }
                if let Some(text) = code.borrow().get(uri, &formatted) {
                    label.clipboard().set_text(text);
                    ui.toast("Код скопирован");
                    return glib::Propagation::Stop;
                }
                if crate::links::is_action(uri) {
                    if target.is_some() && label.text().contains(uri) {
                        ui.message_action(uri);
                    }
                    return glib::Propagation::Stop;
                }
                if uri != SPOILER_LINK {
                    ui.open_message_link(uri);
                    return glib::Propagation::Stop;
                }
                let code = code.clone();
                let formatted = formatted.clone();
                let links = links.clone();
                glib::idle_add_local_once(glib::clone!(
                    #[weak]
                    ui,
                    #[weak]
                    label,
                    move || {
                        if ui.generation.get() == generation && label.is_mapped() {
                            code.replace(render_message(&label, &formatted, &links, false));
                            ui.revealed_spoilers.borrow_mut().insert(id, formatted);
                        }
                    }
                ));
                glib::Propagation::Stop
            }
        ));
        label.set_wrap(true);
        label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        label.set_max_width_chars(52);
    }

    fn message_action(self: &Rc<Self>, token: &str) {
        if token.starts_with('#') {
            self.search_for(true, token);
        } else if token.starts_with('/') {
            if !self.input.is_sensitive() || !self.input.is_editable() {
                self.toast("В этом чате нельзя отправить команду");
                return;
            }
            let buffer = self.input.buffer();
            // Insert without replacing a selection or discarding formatting.
            if self.composer_text().split_whitespace().next() != Some(token) {
                let mut start = buffer.start_iter();
                buffer.insert(&mut start, &format!("{token} "));
                buffer.place_cursor(&start);
            }
            self.input.grab_focus();
        } else if self.is_demo.get() {
            if let Some(contact) = demo::contacts().into_iter().find(|c| {
                c.usernames
                    .iter()
                    .any(|alias| alias.eq_ignore_ascii_case(token))
            }) {
                self.open_profile(contact.id);
            } else {
                self.toast("Профиль недоступен");
            }
        } else if let Some(client) = self.client.borrow().clone() {
            let name = token.to_owned();
            let generation = self.generation.get();
            self.job(
                async move { client.resolve_mention(&name).await },
                move |ui, result| {
                    if ui.generation.get() == generation {
                        match result {
                            Ok(id) => ui.open_profile(id),
                            Err(_) => ui.toast("Не удалось открыть профиль по этому имени"),
                        }
                    }
                },
            );
        }
    }

    fn open_message_link(self: &Rc<Self>, uri: &str) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let Some(uri) = crate::links::normalize(uri) else {
            return;
        };
        let request = gtk::UriLauncher::new(&uri).launch_future(Some(&window));
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            if let Err(error) = request.await
                && !error.matches(gtk::DialogError::Dismissed)
                && let Some(ui) = weak.upgrade()
            {
                ui.toast(&format!("Не удалось открыть ссылку. {error}"));
            }
        });
    }

    fn toast(&self, message: &str) {
        self.toasts.add_toast(adw::Toast::new(message));
    }
}

fn set_document_action(button: &gtk::Button, name: &str, open: bool) {
    let title = if open {
        "Открыть файл"
    } else {
        "Сохранить вложение"
    };
    if let Some(icon) = button
        .child()
        .and_then(|row| row.last_child())
        .and_downcast::<gtk::Image>()
    {
        icon.set_icon_name(Some(if open {
            "document-open-symbolic"
        } else {
            "document-save-symbolic"
        }));
    }
    let tooltip = format!("{title} — {name}");
    button.set_tooltip_text(Some(&tooltip));
    button.update_property(&[gtk::accessible::Property::Label(&tooltip)]);
}

fn safe_document(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "txt" | "pdf" | "png" | "jpg" | "jpeg" | "webp" | "gif"
            )
        })
        && path.symlink_metadata().is_ok_and(|meta| meta.is_file())
}

fn bubble_item_id(mut widget: Option<gtk::Widget>) -> Option<i32> {
    while let Some(item) = widget {
        let name = item.widget_name();
        if let Some(id) = name
            .strip_prefix("attachment-")
            .or_else(|| name.strip_prefix("message-text-"))
        {
            return id.parse().ok();
        }
        widget = item.parent();
    }
    None
}

fn message_copy_text(bubble: &gtk::Box, id: i32) -> Option<(String, bool)> {
    let name = format!("message-text-{id}");
    let label = named_child(bubble, &name).and_downcast::<gtk::Label>()?;
    if !label.is_selectable() {
        return None;
    }
    let text = label.text();
    if let Some((from, to)) = label.selection_bounds() {
        return Some((
            text.chars()
                .skip(from as usize)
                .take((to - from) as usize)
                .collect(),
            true,
        ));
    }
    (!text.is_empty()).then(|| (text.into(), false))
}

fn named_child(parent: &impl IsA<gtk::Widget>, name: &str) -> Option<gtk::Widget> {
    std::iter::successors(parent.first_child(), |child| child.next_sibling())
        .find(|child| child.widget_name() == name)
}

fn reply_quote() -> (gtk::Box, gtk::Label, gtk::Label) {
    let quote = gtk::Box::new(gtk::Orientation::Vertical, 2);
    quote.add_css_class("reply-quote");
    let author = label("", "message-name");
    let excerpt = label("", "reply-excerpt");
    for line in [&author, &excerpt] {
        line.set_single_line_mode(true);
        line.set_ellipsize(gtk::pango::EllipsizeMode::End);
        line.set_max_width_chars(42);
        quote.append(line);
    }
    (quote, author, excerpt)
}

fn scaled_thumbnail(texture: &gtk::gdk::Texture) -> Option<gtk::gdk::Texture> {
    let width = f64::from(texture.width());
    let height = f64::from(texture.height());
    let scale = 800.0 / width.max(height);
    if scale >= 1.0 {
        return Some(texture.clone());
    }
    let width = (width * scale).round().max(1.0) as i32;
    let height = (height * scale).round().max(1.0) as i32;
    let mut download = gtk::gdk::TextureDownloader::new(texture);
    download.set_format(gtk::gdk::MemoryFormat::R8g8b8a8);
    let (bytes, stride) = download.download_bytes();
    let pixbuf = gtk::gdk_pixbuf::Pixbuf::from_bytes(
        &bytes,
        gtk::gdk_pixbuf::Colorspace::Rgb,
        true,
        8,
        texture.width(),
        texture.height(),
        i32::try_from(stride).ok()?,
    );
    let thumbnail = pixbuf.scale_simple(width, height, gtk::gdk_pixbuf::InterpType::Bilinear)?;
    Some(gtk::gdk::Texture::for_pixbuf(&thumbnail))
}

fn demo_texture() -> gtk::gdk::MemoryTexture {
    let bytes = glib::Bytes::from_owned(demo::preview_pixels());
    gtk::gdk::MemoryTexture::new(480, 300, gtk::gdk::MemoryFormat::R8g8b8, &bytes, 1440)
}

fn add_menu_button(
    menu: &gtk::Box,
    title: &str,
    icon: &str,
    activate: impl Fn() + 'static,
) -> gtk::Button {
    let button = crate::action_menu::button(title, icon);
    button.connect_clicked(move |button| {
        if let Some(popover) = button
            .ancestor(gtk::Popover::static_type())
            .and_downcast::<gtk::Popover>()
        {
            popover.popdown();
        }
        activate();
    });
    menu.append(&button);
    button
}

fn slow_mode_status(wait: Duration) -> String {
    let seconds = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
    let minutes = seconds / 60;
    let remainder = seconds % 60;
    let duration = if minutes < 60 {
        format!("{minutes:02}:{remainder:02}")
    } else {
        format!("{}:{:02}:{remainder:02}", minutes / 60, minutes % 60)
    };
    format!("Следующее сообщение через {duration}")
}

fn label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    if !class.is_empty() {
        label.add_css_class(class);
    }
    label
}

fn icon_button(icon: &str, description: &str) -> gtk::Button {
    gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(description)
        .build()
}

fn after_layout(widget: &impl IsA<gtk::Widget>, action: impl FnOnce() + 'static) {
    let action = Cell::new(Some(action));
    let ticks = Cell::new(0);
    widget.add_tick_callback(move |_, _| {
        ticks.set(ticks.get() + 1);
        if ticks.get() == 2 {
            action.take().unwrap()();
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a graphical display"]
    fn closed_window_releases_its_ui() {
        gtk::test_synced(|| {
            let app = crate::application(true);
            app.set_application_id(Some("io.github.skae798.tgrust.WindowLifecycleTest"));
            app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let (window, ui) = build_window(
                &app,
                Accounts::new(&app, true),
                Account::Demo(0),
                None,
                runtime,
            );
            let deadline = Instant::now() + Duration::from_secs(5);
            while !window.is_mapped() && Instant::now() < deadline {
                glib::MainContext::default().iteration(false);
            }
            assert!(window.is_mapped());
            let weak_ui = Rc::downgrade(&ui);
            let weak_window = window.downgrade();
            window.close();
            drop(ui);
            drop(window);
            let deadline = Instant::now() + Duration::from_secs(5);
            while (weak_ui.upgrade().is_some() || weak_window.upgrade().is_some())
                && Instant::now() < deadline
            {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(weak_window.upgrade().is_none(), "Closed window retained");
            assert!(weak_ui.upgrade().is_none(), "Closed UI retained");
        });
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn private_chat_export_opens_from_profile_without_changing_draft_or_read_state() {
        gtk::test_synced(|| {
            #[track_caller]
            fn settle(mut ready: impl FnMut() -> bool) {
                let deadline = Instant::now() + Duration::from_secs(8);
                while !ready() && Instant::now() < deadline {
                    glib::MainContext::default().iteration(false);
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert!(ready(), "Export profile action did not settle");
            }
            fn find_button(root: &gtk::Widget, label: &str) -> Option<gtk::Button> {
                if let Some(button) = root.downcast_ref::<gtk::Button>()
                    && button.child().and_downcast::<gtk::Box>().is_none()
                    && button.label().as_deref() == Some(label)
                {
                    return Some(button.clone());
                }
                // Action menu buttons contain icon/label boxes rather than GtkButton labels.
                if let Some(button) = root.downcast_ref::<gtk::Button>() {
                    fn contains(root: &gtk::Widget, label: &str) -> bool {
                        if root
                            .downcast_ref::<gtk::Label>()
                            .is_some_and(|value| value.text() == label)
                        {
                            return true;
                        }
                        let mut child = root.first_child();
                        while let Some(widget) = child {
                            if contains(&widget, label) {
                                return true;
                            }
                            child = widget.next_sibling();
                        }
                        false
                    }
                    if contains(root, label) {
                        return Some(button.clone());
                    }
                }
                let mut child = root.first_child();
                while let Some(widget) = child {
                    if let Some(button) = find_button(&widget, label) {
                        return Some(button);
                    }
                    child = widget.next_sibling();
                }
                None
            }
            let app = crate::application(true);
            app.set_application_id(Some("io.github.skae798.tgrust.ExportProfileTest"));
            app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let (window, ui) = build_window(
                &app,
                Accounts::new(&app, true),
                Account::Demo(0),
                None,
                runtime,
            );
            settle(|| window.is_mapped() && ui.loaded.get());
            ui.select_chat(5);
            settle(|| ui.selection.get() == Some(5) && ui.loaded.get());
            ui.input.buffer().set_text("Вымышленный черновик экспорта");
            let unread = ui.unread_boundary.get();
            ui.open_chat_profile();
            settle(|| {
                ui.profile_dialog.upgrade().is_some_and(|dialog| {
                    find_button(dialog.upcast_ref(), "Сохранить переписку").is_some()
                })
            });
            let profile = ui.profile_dialog.upgrade().unwrap();
            find_button(profile.upcast_ref(), "Сохранить переписку")
                .unwrap()
                .emit_clicked();
            settle(|| {
                ui.export_dialog
                    .upgrade()
                    .is_some_and(|dialog| dialog.is_visible())
            });
            assert_eq!(ui.selection.get(), Some(5));
            assert_eq!(ui.unread_boundary.get(), unread);
            let buffer = ui.input.buffer();
            assert_eq!(
                buffer.text(&buffer.start_iter(), &buffer.end_iter(), false),
                "Вымышленный черновик экспорта"
            );
            ui.export_dialog.upgrade().unwrap().force_close();
            drop(profile);
            settle(|| !ui.chat_dialog_open());
            ui.open_chat_export(1);
            settle(|| ui.export_dialog.upgrade().is_some());
            ui.export_dialog.upgrade().unwrap().force_close();
            settle(|| !ui.chat_dialog_open());
            ui.open_chat_export(5);
            let closing = ui.export_dialog.upgrade().unwrap();
            let closed = Rc::new(Cell::new(false));
            closing.connect_closed(glib::clone!(
                #[strong]
                closed,
                move |_| closed.set(true)
            ));
            window.close();
            assert!(
                closed.get(),
                "The window close request must dismiss the export dialog"
            );
            assert!(
                window.is_visible(),
                "The dialog host should keep its window open"
            );
            assert!(
                ui.window.upgrade().is_some(),
                "Dismissing a dialog shut down the still-visible chat window"
            );
            settle(|| closing.root().is_none());
            ui.select_chat(2);
            settle(|| ui.selection.get() == Some(2) && ui.loaded.get());
            ui.select_chat(5);
            settle(|| ui.selection.get() == Some(5) && ui.loaded.get());
            assert_eq!(
                buffer.text(&buffer.start_iter(), &buffer.end_iter(), false),
                "Вымышленный черновик экспорта"
            );
            window.close();
            assert!(!window.is_visible());
            assert!(ui.window.upgrade().is_none());
            let weak_window = window.downgrade();
            let weak_ui = Rc::downgrade(&ui);
            drop(closing);
            drop(buffer);
            drop(ui);
            drop(window);
            settle(|| weak_window.upgrade().is_none() && weak_ui.upgrade().is_none());
        });
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn message_menu_copies_selected_characters_or_the_visible_label() {
        gtk::test_synced(|| {
            let bubble = gtk::Box::new(gtk::Orientation::Vertical, 0);
            bubble.append(&gtk::Button::with_label("Вложение"));
            let caption = gtk::Label::new(Some("😀 текст ▰▰▰"));
            caption.set_widget_name("message-text-12");
            caption.set_selectable(true);
            bubble.append(&caption);
            assert_eq!(
                message_copy_text(&bubble, 12),
                Some(("😀 текст ▰▰▰".into(), false))
            );
            caption.select_region(2, 7);
            assert_eq!(message_copy_text(&bubble, 12), Some(("текст".into(), true)));
            assert_eq!(message_copy_text(&bubble, 2), None);
        });
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn poll_media_precedes_the_question_and_spoilers_require_a_current_reveal_action() {
        gtk::test_synced(|| {
            #[track_caller]
            fn settle(mut ready: impl FnMut() -> bool) {
                let deadline = Instant::now() + Duration::from_secs(8);
                while !ready() && Instant::now() < deadline {
                    glib::MainContext::default().iteration(false);
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert!(ready(), "Poll media did not settle");
            }
            fn find(
                root: &gtk::Widget,
                predicate: &impl Fn(&gtk::Widget) -> bool,
            ) -> Option<gtk::Widget> {
                if predicate(root) {
                    return Some(root.clone());
                }
                let mut child = root.first_child();
                while let Some(widget) = child {
                    if let Some(found) = find(&widget, predicate) {
                        return Some(found);
                    }
                    child = widget.next_sibling();
                }
                None
            }
            let app = crate::application(true);
            app.set_application_id(Some("io.github.skae798.tgrust.PollMediaTest"));
            app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let (window, ui) = build_window_sized(
                &app,
                Accounts::new(&app, true),
                Account::Demo(0),
                None,
                runtime,
                360,
            );

            settle(|| (340..=360).contains(&window.width()));
            ui.show_chat(6, Some(demo::SAMPLE_QUIZ_ID));
            settle(|| ui.loaded.get() && ui.messages.borrow().contains_key(&demo::SAMPLE_QUIZ_ID));
            ui.input.buffer().set_text("Черновик рядом с опросом");
            let root: &gtk::Widget = ui.history.upcast_ref();
            let named = |name: &str| find(root, &|widget| widget.widget_name() == name);
            let preview = named("attachment-2").unwrap();
            let question = ui.messages.borrow()[&2]
                .poll
                .as_ref()
                .unwrap()
                .question
                .clone();
            let card = preview.next_sibling().unwrap();
            assert!(
                find(&card, &|widget| widget
                    .downcast_ref::<gtk::Label>()
                    .is_some_and(|label| label.text() == question))
                .is_some()
            );
            let spoiler_name = format!("media-spoiler-{}", demo::SAMPLE_QUIZ_ID);
            let hidden = named(&spoiler_name).unwrap();
            let show = hidden
                .first_child()
                .unwrap()
                .downcast::<gtk::Button>()
                .unwrap();
            assert!(named("attachment-1").is_none());
            let windows = gtk::Window::list_toplevels().len();
            assert!(show.grab_focus());
            settle(|| show.is_mapped());
            assert!(gtk::prelude::WidgetExt::activate(&show));
            settle(|| named("attachment-1").is_some());
            assert_eq!(gtk::Window::list_toplevels().len(), windows);
            ui.render_history(false);
            assert!(named("attachment-1").is_some());
            assert_eq!(
                editor_text(&ui.input.buffer()).text,
                "Черновик рядом с опросом"
            );
            {
                let mut messages = ui.messages.borrow_mut();
                let message = messages.get_mut(&demo::SAMPLE_QUIZ_ID).unwrap();
                message.media_spoiler = Some(AttachmentThumbnail::Photo(999));
                message.thumbnail = message.media_spoiler;
            }
            ui.render_history(false);
            assert!(named("attachment-1").is_none());
            let pending = named(&spoiler_name)
                .unwrap()
                .first_child()
                .unwrap()
                .downcast::<gtk::Button>()
                .unwrap();
            {
                let mut messages = ui.messages.borrow_mut();
                let message = messages.get_mut(&demo::SAMPLE_QUIZ_ID).unwrap();
                message.media_spoiler = Some(AttachmentThumbnail::Photo(1000));
                message.thumbnail = message.media_spoiler;
            }
            // The old card remains alive while the model already has new media.
            pending.emit_clicked();
            assert!(
                named("attachment-1").is_none(),
                "A stale action revealed replacement media"
            );
            assert!(ui.revealed_media_spoilers.borrow().is_empty());
            ui.render_history(false);
            let hidden = named(&spoiler_name).unwrap();
            let current = hidden
                .first_child()
                .unwrap()
                .downcast::<gtk::Button>()
                .unwrap();
            assert!(current.grab_focus());
            assert!(gtk::prelude::WidgetExt::activate(&current));
            settle(|| named("attachment-1").is_some());
            ui.show_chat(2, None);
            assert!(ui.revealed_media_spoilers.borrow().is_empty());
            ui.show_chat(6, Some(demo::SAMPLE_QUIZ_ID));
            settle(|| named(&spoiler_name).is_some());
            assert!(named("attachment-1").is_none());
            settle(|| (340..=360).contains(&window.width()));
            let photo = crate::poll_photo::prepare(
                "selected.webp".into(),
                include_bytes!("../data/demo-sticker.webp").to_vec(),
            )
            .unwrap()
            .with_spoiler(true);
            let expected = photo.clone();
            let target = ui.conversation().unwrap();
            let id = ui.add_demo_poll(
                target,
                crate::model::PollDraft {
                    question: "Фото из редактора".into(),
                    choices: vec!["Да".into(), "Нет".into()],
                    attached_media: Some(photo.into()),
                    ..Default::default()
                }
                .validate()
                .unwrap(),
            );
            assert_eq!(ui.demo_poll_photo(6, id).unwrap().bytes(), expected.bytes());
            assert!(
                ui.chats
                    .borrow()
                    .iter()
                    .find(|chat| chat.id == 6)
                    .unwrap()
                    .preview_image
                    .is_none()
            );
            let captured = Rc::new(RefCell::new(None));
            let result = captured.clone();
            ui.load_chat_image(
                ChatImage::attachment(6, id, AttachmentThumbnail::Photo(i64::from(id))),
                move |texture| {
                    result.replace(Some(texture.clone()));
                },
            );
            let preview =
                gtk::gdk::Texture::from_bytes(&glib::Bytes::from(expected.preview())).unwrap();
            let expected_preview = scaled_thumbnail(&preview).unwrap();
            assert_eq!(
                captured.borrow().as_ref().unwrap().save_to_png_bytes(),
                expected_preview.save_to_png_bytes()
            );
            ui.show_chat(2, None);
            ui.show_chat(6, Some(id));
            assert_eq!(ui.demo_poll_photo(6, id).unwrap().bytes(), expected.bytes());
            ui.apply_deletion(6, id);
            assert!(ui.demo_poll_photo(6, id).is_none());
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("chosen.webm");
            let original = include_bytes!("../data/demo-video.webm");
            std::fs::write(&path, original).unwrap();
            let video = ui
                .runtime
                .block_on(crate::poll_video::load(path.clone()))
                .unwrap()
                .with_spoiler(true);
            let id = ui.add_demo_poll(
                target,
                crate::model::PollDraft {
                    question: "Видео из редактора".into(),
                    choices: vec!["Да".into(), "Нет".into()],
                    attached_media: Some(video.into()),
                    ..Default::default()
                }
                .validate()
                .unwrap(),
            );
            assert!(ui.demo_poll_photo(6, id).is_none());
            assert!(matches!(
                ui.messages.borrow()[&id].playback,
                Some(PlayableMedia::Video {
                    width: 960,
                    height: 540,
                    ..
                })
            ));
            assert!(
                ui.chats
                    .borrow()
                    .iter()
                    .find(|chat| chat.id == 6)
                    .unwrap()
                    .preview_image
                    .is_none()
            );
            std::fs::write(path, b"Changed original").unwrap();
            let hidden = named(&format!("media-spoiler-{id}")).unwrap();
            let reveal = hidden
                .first_child()
                .unwrap()
                .downcast::<gtk::Button>()
                .unwrap();
            settle(|| reveal.is_mapped());
            assert!(reveal.grab_focus());
            assert!(gtk::prelude::WidgetExt::activate(&reveal));
            settle(|| named(&format!("attachment-{id}")).is_some());
            ui.open_playback(6, id, ui.messages.borrow()[&id].playback.unwrap());
            settle(|| {
                ui.media_viewer.upgrade().is_some_and(|viewer| {
                    find(viewer.upcast_ref(), &|widget| {
                        widget
                            .downcast_ref::<gtk::Picture>()
                            .and_then(|picture| picture.paintable())
                            .and_downcast::<gtk::MediaFile>()
                            .is_some_and(|media| media.is_prepared() && media.error().is_none())
                    })
                    .is_some()
                })
            });
            ui.media_viewer.upgrade().unwrap().close();
            ui.show_chat(2, None);
            ui.show_chat(6, Some(id));
            settle(|| named(&format!("media-spoiler-{id}")).is_some());
            assert!(named(&format!("attachment-{id}")).is_none());
            let selected = ui.demo_poll_attachment(6, id).unwrap();
            let selected = selected.as_video().unwrap();
            let saved = directory.path().join("saved.webm");
            ui.runtime
                .block_on(selected.save(
                    saved.clone(),
                    tokio::sync::watch::channel(Default::default()).0,
                ))
                .unwrap();
            assert_eq!(std::fs::read(saved).unwrap(), original);
            ui.apply_deletion(6, id);
            assert!(ui.demo_poll_attachment(6, id).is_none());
            window.close();
        });
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn shuffled_quiz_keeps_display_order_and_votes_for_the_original_option() {
        gtk::test_synced(|| {
            #[track_caller]
            fn settle(mut ready: impl FnMut() -> bool) {
                let deadline = Instant::now() + Duration::from_secs(8);
                while !ready() && Instant::now() < deadline {
                    glib::MainContext::default().iteration(false);
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert!(ready(), "Shuffled quiz did not settle");
            }
            fn find(
                root: &gtk::Widget,
                test: &impl Fn(&gtk::Widget) -> bool,
            ) -> Option<gtk::Widget> {
                if test(root) {
                    return Some(root.clone());
                }
                let mut child = root.first_child();
                while let Some(widget) = child {
                    if let Some(found) = find(&widget, test) {
                        return Some(found);
                    }
                    child = widget.next_sibling();
                }
                None
            }
            fn answers(root: &gtk::Widget) -> Vec<String> {
                let mut result = Vec::new();
                if let Some(label) = root.downcast_ref::<gtk::Label>()
                    && label.text().starts_with("Ответ ")
                {
                    result.push(label.text().into());
                }
                let mut child = root.first_child();
                while let Some(widget) = child {
                    result.extend(answers(&widget));
                    child = widget.next_sibling();
                }
                result
            }
            let app = crate::application(true);
            app.set_application_id(Some("io.github.skae798.tgrust.PollShuffleTest"));
            app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let (window, ui) = build_window_sized(
                &app,
                Accounts::new(&app, true),
                Account::Demo(0),
                None,
                runtime,
                360,
            );

            settle(|| (340..=360).contains(&window.width()));
            ui.show_chat(1, None);
            let target = ui.conversation().unwrap();
            ui.input.buffer().set_text("Черновик с викториной");
            let quiz = PollQuizDraft {
                correct: vec![2],
                solution: "Третий исходный вариант.".into(),
            };
            let draft = crate::model::PollDraft {
                question: "Найдите правильный ответ".into(),
                choices: (0..5)
                    .map(|index| format!("Ответ {index}").into())
                    .collect(),
                shuffle_answers: true,
                quiz: Some(quiz.clone()),
                ..crate::model::PollDraft::default()
            };
            let mut message = demo::poll_message(904, draft);
            message.outgoing = false;
            message.self_authored = false;
            message.sender = "Анна".into();
            message.can_close_poll = false;
            let poll = message.poll.as_mut().unwrap();
            poll.id = 17;
            poll.creator = false;
            let display = poll.for_viewer(ui.poll_viewer_id());
            let expected: Vec<_> = display
                .choices
                .iter()
                .map(|choice| choice.label.clone())
                .collect();
            assert_ne!(
                expected,
                poll.choices
                    .iter()
                    .map(|choice| choice.label.clone())
                    .collect::<Vec<_>>()
            );
            ui.demo_quizzes.borrow_mut().insert(17, quiz);
            ui.add_demo_messages(target, vec![message]);
            let message = || {
                find(ui.history.upcast_ref(), &|widget| {
                    widget.widget_name() == "message-904"
                })
                .unwrap()
            };
            assert_eq!(answers(&message()), expected);
            let vote = find(&message(), &|widget| {
                widget
                    .downcast_ref::<gtk::Button>()
                    .is_some_and(|button| button.label().as_deref() == Some("Голосовать"))
            })
            .unwrap();
            settle(|| vote.is_mapped());
            assert!(vote.grab_focus());
            assert!(gtk::prelude::WidgetExt::activate(&vote));
            settle(|| window.visible_dialog().is_some());
            let dialog = window.visible_dialog().unwrap();
            assert_eq!(answers(dialog.upcast_ref()), expected);
            let choice = find(dialog.upcast_ref(), &|widget| {
                widget
                    .downcast_ref::<gtk::CheckButton>()
                    .is_some_and(|button| {
                        button
                            .child()
                            .and_downcast::<gtk::Label>()
                            .is_some_and(|label| label.text() == "Ответ 2")
                    })
            })
            .unwrap()
            .downcast::<gtk::CheckButton>()
            .unwrap();
            choice.set_active(true);
            let send = find(dialog.upcast_ref(), &|widget| {
                widget
                    .downcast_ref::<gtk::Button>()
                    .is_some_and(|button| button.label().as_deref() == Some("Голосовать"))
            })
            .unwrap();
            settle(|| send.is_mapped());
            assert!(send.grab_focus());
            assert!(gtk::prelude::WidgetExt::activate(&send));
            settle(|| {
                ui.messages.borrow()[&904].poll.as_ref().unwrap().has_vote()
                    && window.visible_dialog().is_none()
            });
            let actual = ui.messages.borrow()[&904].poll.clone().unwrap();
            assert_eq!(actual.choices[2].option, [2]);
            assert!(actual.choices[2].chosen && actual.choices[2].correct);
            assert!(actual.choices.iter().filter(|choice| choice.chosen).count() == 1);
            assert_eq!(answers(&message()), expected);
            ui.show_chat(2, None);
            ui.show_chat(1, None);
            assert_eq!(answers(&message()), expected);
            assert_eq!(
                editor_text(&ui.input.buffer()).text,
                "Черновик с викториной"
            );
            window.close();
        });
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn timed_poll_reveals_results_in_its_chat_and_releases_the_deadline_source() {
        gtk::test_synced(|| {
            fn settle(mut ready: impl FnMut() -> bool) {
                let deadline = Instant::now() + Duration::from_secs(5);
                while !ready() && Instant::now() < deadline {
                    glib::MainContext::default().iteration(false);
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert!(ready(), "Poll deadline did not settle");
            }
            fn texts(widget: &gtk::Widget) -> Vec<String> {
                let mut result = Vec::new();
                if let Some(label) = widget.downcast_ref::<gtk::Label>() {
                    result.push(label.text().into());
                }
                let mut child = widget.first_child();
                while let Some(widget) = child {
                    result.extend(texts(&widget));
                    child = widget.next_sibling();
                }
                result
            }
            let app = crate::application(true);
            app.set_application_id(Some("io.github.skae798.tgrust.PollDeadlineTest"));
            app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let (window, ui) = build_window_sized(
                &app,
                Accounts::new(&app, true),
                Account::Demo(0),
                None,
                runtime,
                360,
            );

            settle(|| (340..=360).contains(&window.width()));
            ui.show_chat(1, None);
            let target = ui.conversation().unwrap();
            ui.input.buffer().set_text("Черновик с таймером");
            let mut draft = demo::sample_quiz();
            draft.deadline = Some(crate::model::PollDeadline::After(3600));
            draft.hide_results_until_close = true;
            draft.public = true;
            let mut message = demo::poll_message(902, draft);
            message.can_close_poll = false;
            message.self_authored = false;
            message.outgoing = false;
            message.sender = "Анна".into();
            let poll = message.poll.as_mut().unwrap();
            poll.creator = false;
            poll.total = Some(2);
            poll.choices[0].votes = Some(2);
            poll.choices[0].correct = true;
            poll.solution = Some("Пояснение после завершения".into());
            let mut expired = poll.clone();
            expired.closes_at = Some(crate::model::unix_now() - 1);
            let hidden = texts(crate::poll_dialog::card(poll).upcast_ref());
            assert!(
                !hidden
                    .iter()
                    .any(|text| text == "2" || text.contains("Пояснение"))
            );
            assert!(!poll.can_list_voters());
            ui.add_demo_messages(target, vec![message]);
            assert!(ui.poll_deadline_source.borrow().is_some());
            // A fresh future deadline must replace a timer already awaiting server results.
            let mut renewed = ui.messages.borrow()[&902].poll.clone().unwrap();
            ui.cancel_poll_deadline();
            ui.elapsed_polls.borrow_mut().insert((902, renewed.id));
            renewed.closes_at = Some(crate::model::unix_now() + 7200);
            ui.apply_poll_update(PollUpdate {
                solution_media: None,
                id: renewed.id,
                target: Some((1, 902)),
                definition: Some(renewed),
                results: None,
                total: None,
                solution: None,
                partial: false,
            });
            assert!(ui.poll_deadline_source.borrow().is_some());
            assert!(ui.elapsed_polls.borrow().is_empty());
            ui.show_chat(2, None);
            assert!(ui.poll_deadline_source.borrow().is_none());
            ui.input.buffer().set_text("Другой черновик");
            let old = PollUpdate {
                solution_media: None,
                id: expired.id,
                target: Some((1, 902)),
                definition: Some(expired),
                results: None,
                total: None,
                solution: None,
                partial: false,
            };
            ui.apply_poll_update(old.clone());
            assert!(ui.poll_deadline_source.borrow().is_none());
            ui.show_chat(1, None);
            settle(|| ui.messages.borrow()[&902].poll.as_ref().unwrap().closed);
            let closed = ui.messages.borrow()[&902].poll.clone().unwrap();
            assert!(closed.results_visible() && closed.can_list_voters());
            assert!(!closed.can_vote());
            let shown = texts(crate::poll_dialog::card(&closed).upcast_ref());
            assert!(shown.iter().any(|text| text == "2"));
            assert!(
                shown
                    .iter()
                    .any(|text| text == "Пояснение после завершения")
            );
            assert!(ui.poll_deadline_source.borrow().is_none());
            ui.apply_poll_update(old);
            assert!(ui.messages.borrow()[&902].poll.as_ref().unwrap().closed);
            assert_eq!(editor_text(&ui.input.buffer()).text, "Черновик с таймером");
            ui.show_chat(2, None);
            assert_eq!(editor_text(&ui.input.buffer()).text, "Другой черновик");
            ui.show_chat(1, None);
            assert!(ui.messages.borrow()[&902].poll.as_ref().unwrap().closed);
            window.close();
        });
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn poll_closing_confirms_safely_and_updates_its_chat_after_switching() {
        gtk::test_synced(|| {
            fn settle(mut ready: impl FnMut() -> bool) {
                let deadline = Instant::now() + Duration::from_secs(5);
                while !ready() && Instant::now() < deadline {
                    glib::MainContext::default().iteration(false);
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert!(ready(), "Poll closing did not settle");
            }
            let app = crate::application(true);
            app.set_application_id(Some("io.github.skae798.tgrust.PollClosingTest"));
            app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let (window, ui) = build_window_sized(
                &app,
                Accounts::new(&app, true),
                Account::Demo(0),
                None,
                runtime,
                360,
            );

            settle(|| (340..=360).contains(&window.width()));
            ui.show_chat(1, None);
            let target = ui.conversation().unwrap();
            ui.input.buffer().set_text("Черновик первого чата");
            ui.add_demo_messages(target, vec![demo::poll_message(900, demo::sample_quiz())]);
            let open = ui.messages.borrow()[&900].poll.clone().unwrap();
            ui.close_poll(target, 900, open.id + 1);
            assert!(!ui.messages.borrow()[&900].poll.as_ref().unwrap().closed);
            ui.confirm_close_poll(target, 900, open.id);
            let prompt = window
                .visible_dialog()
                .unwrap()
                .downcast::<adw::AlertDialog>()
                .unwrap();
            assert_eq!(prompt.default_response().as_deref(), Some("cancel"));
            let cancel = prompt
                .default_widget()
                .and_downcast::<gtk::Button>()
                .unwrap();
            settle(|| cancel.is_mapped());
            assert!(ui.toasts.measure(gtk::Orientation::Horizontal, -1).0 <= window.width());
            assert!(cancel.grab_focus());
            assert!(gtk::prelude::WidgetExt::activate(&cancel));
            settle(|| window.visible_dialog().is_none());
            assert!(!ui.messages.borrow()[&900].poll.as_ref().unwrap().closed);
            ui.confirm_close_poll(target, 900, open.id);
            let prompt = window.visible_dialog().unwrap();
            ui.show_chat(2, None);
            ui.input.buffer().set_text("Черновик второго чата");
            prompt.emit_by_name::<()>("response", &[&"close"]);
            prompt.close();
            assert!(
                !ui.demo_messages.borrow()[&1]
                    .iter()
                    .find(|message| message.id == 900)
                    .unwrap()
                    .poll
                    .as_ref()
                    .unwrap()
                    .closed
            );
            let mut closed = open.clone();
            closed.closed = true;
            let mut update = PollUpdate {
                solution_media: None,
                id: open.id,
                target: Some((1, 900)),
                definition: Some(closed),
                results: None,
                total: None,
                solution: None,
                partial: false,
            };
            // A network completion arrives after the originating chat was cached.
            ui.apply_poll_update(update.clone());
            assert_eq!(
                editor_text(&ui.input.buffer()).text,
                "Черновик второго чата"
            );
            ui.show_chat(1, None);
            assert!(ui.messages.borrow()[&900].poll.as_ref().unwrap().closed);
            update.definition = Some(open);
            ui.apply_poll_update(update);
            assert!(ui.messages.borrow()[&900].poll.as_ref().unwrap().closed);
            assert_eq!(
                editor_text(&ui.input.buffer()).text,
                "Черновик первого чата"
            );
            ui.add_demo_messages(target, vec![demo::poll_message(901, demo::sample_quiz())]);
            let expected = ui.messages.borrow()[&901].poll.as_ref().unwrap().id;
            ui.close_poll(target, 901, expected);
            ui.close_poll(target, 901, expected);
            assert!(ui.messages.borrow()[&901].poll.as_ref().unwrap().closed);
            ui.show_chat(2, None);
            ui.show_chat(1, None);
            assert!(ui.messages.borrow()[&901].poll.as_ref().unwrap().closed);
            window.close();
        });
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn text_retry_after_lost_acknowledgement_does_not_create_a_second_message() {
        gtk::test_synced(|| {
            fn settle(mut ready: impl FnMut() -> bool) {
                let deadline = Instant::now() + Duration::from_secs(5);
                while !ready() && Instant::now() < deadline {
                    glib::MainContext::default().iteration(false);
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert!(ready(), "Text send did not settle");
            }
            let app = crate::application(true);
            app.set_application_id(Some("io.github.skae798.tgrust.TextRetryTest"));
            app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let (window, ui) = build_window_sized(
                &app,
                Accounts::new(&app, true),
                Account::Demo(0),
                None,
                runtime,
                360,
            );

            ui.show_chat(1, None);
            settle(|| ui.input.is_mapped() && ui.input.width() > 0);
            ui.input.buffer().set_text("Синтетическое сообщение");
            ui.is_demo.set(false);
            assert!(ui.send.is_sensitive());
            let accepted = RefCell::new(HashMap::new());
            let attempts = RefCell::new(Vec::new());
            for attempt in 0..2 {
                ui.send_message_with(|request, _| {
                    assert_eq!(request.target, Conversation::from(1));
                    assert!(request.uploads.is_empty());
                    assert_eq!(request.text.text, "Синтетическое сообщение");
                    attempts.borrow_mut().push(request.random_ids[0]);
                    // Model Telegram deduplication by random_id; an absent ID is
                    // generated anew by grammers on every submission.
                    let key = request.random_ids[0];
                    let mut message = demo::history(1).remove(0);
                    message.id = 10001;
                    message.text = request.text.text;
                    message.self_authored = true;
                    message.outgoing = true;
                    accepted
                        .borrow_mut()
                        .entry(key)
                        .or_insert_with(|| message.clone());
                    async move {
                        if attempt == 0 {
                            anyhow::bail!("Synthetic response lost after delivery");
                        }
                        Ok(vec![message])
                    }
                });
                settle(|| !ui.sending.get());
                if attempt == 0 {
                    assert_eq!(
                        editor_text(&ui.input.buffer()).text,
                        "Синтетическое сообщение"
                    );
                }
            }
            assert_eq!(
                accepted.borrow().len(),
                1,
                "Retry created a duplicate on the server"
            );
            assert_ne!(attempts.borrow()[0], 0);
            assert_eq!(attempts.borrow()[0], attempts.borrow()[1]);
            assert!(editor_text(&ui.input.buffer()).text.is_empty());
            assert!(ui.messages.borrow().contains_key(&10001));
            // An intentional identical message after acknowledgement is a new send.
            // Its late result must preserve a draft typed while it was in flight.
            ui.input.buffer().set_text("Синтетическое сообщение");
            let (acknowledge, acknowledgement) = oneshot::channel();
            ui.send_message_with(|request, _| {
                assert_ne!(request.random_ids[0], attempts.borrow()[0]);
                assert_ne!(request.random_ids[0], 0);
                async move { acknowledgement.await.context("Synthetic sender dropped") }
            });
            assert!(ui.sending.get());
            ui.input.buffer().set_text("Следующий черновик");
            ui.show_chat(2, None);
            ui.input.buffer().set_text("Черновик другого чата");
            let mut message = demo::history(1).remove(0);
            message.id = 10002;
            acknowledge
                .send(vec![message])
                .unwrap_or_else(|_| panic!("Send was cancelled"));
            settle(|| !ui.sending.get());
            assert_eq!(ui.conversation(), Some(Conversation::from(2)));
            assert_eq!(
                editor_text(&ui.input.buffer()).text,
                "Черновик другого чата"
            );
            assert!(!ui.messages.borrow().contains_key(&10002));
            ui.show_chat(1, None);
            assert_eq!(editor_text(&ui.input.buffer()).text, "Следующий черновик");
            window.close();
        });
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn attachment_retry_after_lost_acknowledgement_does_not_duplicate_delivery() {
        gtk::test_synced(|| {
            let app = crate::application(true);
            app.set_application_id(Some("io.github.skae798.tgrust.UploadRetryTest"));
            app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let (window, ui) = build_window_sized(
                &app,
                Accounts::new(&app, true),
                Account::Demo(0),
                None,
                runtime,
                360,
            );

            ui.show_chat(1, None);
            let deadline = Instant::now() + Duration::from_secs(5);
            while !ui.input.is_mapped() && Instant::now() < deadline {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(5));
            }
            ui.is_demo.set(false);
            let accepted = RefCell::new(HashSet::new());
            for count in [1, 2] {
                ui.input.buffer().set_text("Синтетическая подпись");
                let files = (0..count)
                    .map(|index| {
                        crate::uploads::fixture(
                            &format!("file-{index}.txt"),
                            UploadKind::File,
                            b"Synthetic bytes",
                        )
                    })
                    .collect::<Vec<_>>();
                ui.uploads.borrow_mut().insert(1.into(), files.clone());
                ui.update_send_button();
                accepted.borrow_mut().clear();
                for attempt in 0..2 {
                    ui.send_message_with(|request, _| {
                        assert!(request.uploads == files);
                        assert_eq!(request.random_ids.len(), count);
                        for &key in &request.random_ids {
                            accepted.borrow_mut().insert(key);
                        }
                        let messages = request
                            .uploads
                            .iter()
                            .enumerate()
                            .map(|(index, upload)| {
                                let mut message = demo::history(1).remove(0);
                                message.id = 11000 + (count * 10 + index) as i32;
                                message.text.clone_from(&request.text.text);
                                message.attachment = Some(upload.name.clone());
                                message.album = (count > 1).then_some(11000);
                                message
                            })
                            .collect();
                        async move {
                            if attempt == 0 {
                                anyhow::bail!("Synthetic acknowledgement lost");
                            }
                            Ok(messages)
                        }
                    });
                    let deadline = Instant::now() + Duration::from_secs(5);
                    while ui.sending.get() && Instant::now() < deadline {
                        glib::MainContext::default().iteration(false);
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    assert!(!ui.sending.get());
                    if attempt == 0 {
                        assert!(ui.upload_error.is_visible() && !ui.upload_meter.is_visible());
                        assert!(ui.uploads.borrow()[&1.into()] == files);
                        assert_eq!(
                            editor_text(&ui.input.buffer()).text,
                            "Синтетическая подпись"
                        );
                    }
                }
                assert_eq!(
                    accepted.borrow().len(),
                    count,
                    "Attachment retry duplicated delivery"
                );
                assert!(!ui.uploads.borrow().contains_key(&1.into()));
            }
            let original = crate::uploads::fixture("first.txt", UploadKind::File, b"First");
            let other = crate::uploads::fixture("other.txt", UploadKind::File, b"Other");
            ui.uploads.borrow_mut().insert(1.into(), vec![original]);
            ui.uploads
                .borrow_mut()
                .insert(2.into(), vec![other.clone()]);
            ui.input.buffer().set_text("Ещё одна подпись");
            ui.update_send_button();
            let (acknowledge, acknowledgement) = oneshot::channel();
            ui.send_message_with(|request, _| {
                assert_eq!(request.target, 1.into());
                assert_eq!(request.uploads.len(), 1);
                async move { acknowledgement.await.context("Synthetic sender dropped") }
            });
            assert!(ui.sending.get());
            ui.remove_uploads(1.into());
            ui.input.buffer().set_text("Следующий черновик");
            ui.show_chat(2, None);
            ui.input.buffer().set_text("Другая подпись");
            let mut message = demo::history(1).remove(0);
            message.id = 12000;
            acknowledge
                .send(vec![message])
                .unwrap_or_else(|_| panic!("Upload sender cancelled"));
            let deadline = Instant::now() + Duration::from_secs(5);
            while ui.sending.get() && Instant::now() < deadline {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(!ui.sending.get());
            assert_eq!(ui.conversation(), Some(2.into()));
            assert!(ui.uploads.borrow()[&2.into()] == [other]);
            assert_eq!(editor_text(&ui.input.buffer()).text, "Другая подпись");
            assert!(!ui.messages.borrow().contains_key(&12000));
            ui.show_chat(1, None);
            assert_eq!(editor_text(&ui.input.buffer()).text, "Следующий черновик");
            window.close();
        });
    }

    #[test]
    #[ignore = "requires a graphical display and an isolated clipboard"]
    fn attachment_drop_and_clipboard_preserve_chat_drafts() {
        gtk::test_synced(|| {
            #[track_caller]
            fn settle(mut ready: impl FnMut() -> bool) {
                let deadline = Instant::now() + Duration::from_secs(5);
                while !ready() && Instant::now() < deadline {
                    glib::MainContext::default().iteration(false);
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert!(ready(), "Upload preparation did not settle");
            }
            let app = crate::application(true);
            app.set_application_id(Some("io.github.skae798.tgrust.AttachmentInputTest"));
            app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let (window, ui) = build_window_sized(
                &app,
                Accounts::new(&app, true),
                Account::Demo(0),
                None,
                runtime,
                360,
            );
            // Set the initial narrow geometry before mapping the test window again.
            window.set_visible(false);

            window.present();
            ui.show_chat(1, None);
            settle(|| ui.input.is_mapped() && ui.input.width() > 0);
            assert!(window.width() <= 360, "Dialog width: {}", window.width());
            ui.input.buffer().set_text("Черновик первого чата");
            let target = Conversation::from(1);
            let drop = window
                .observe_controllers()
                .iter::<glib::Object>()
                .filter_map(|obj| obj.ok()?.downcast::<gtk::DropTarget>().ok())
                .find(|controller| controller.name().as_deref() == Some("attachment-drop"))
                .unwrap();
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("Пример фото.png");
            std::fs::write(&path, include_bytes!("../data/demo-sticker.png")).unwrap();
            let file = gtk::gio::File::for_path(&path);
            let list = gtk::gdk::FileList::from_array(std::slice::from_ref(&file));
            let emit_drop = |list: &gtk::gdk::FileList| {
                drop.emit_by_name::<bool>(
                    "drop",
                    &[&glib::BoxedValue(list.to_value()), &2.0_f64, &3.0_f64],
                )
            };
            assert!(!emit_drop(&gtk::gdk::FileList::from_array(&vec![file; 11])));
            assert!(emit_drop(&list));
            settle(|| !ui.upload_preparations.borrow().contains_key(&target));
            assert!(ui.uploads.borrow()[&target][0].kind == UploadKind::Photo);
            assert!(ui.upload_preview.is_visible());
            // A separate process advertises native CF_HDROP rather than a GTK
            // FileList. Run this scene only on a private clipboard.
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                let status = std::process::Command::new("powershell.exe")
                    .creation_flags(0x08000000)
                    .args(["-NoProfile", "-NonInteractive", "-STA", "-Command",
                        "$ErrorActionPreference='Stop'; Set-Clipboard -LiteralPath $env:TGRUST_FIXTURE"])
                    .env("TGRUST_FIXTURE", &path)
                    .status().unwrap();
                assert!(status.success());
                ui.input.emit_paste_clipboard();
                settle(|| !ui.upload_preparations.borrow().contains_key(&target));
                assert_eq!(ui.uploads.borrow()[&target].len(), 2);
                assert!(ui.uploads.borrow()[&target][1].kind == UploadKind::Photo);
                ui.remove_uploads(target);
                assert!(emit_drop(&list));
                settle(|| !ui.upload_preparations.borrow().contains_key(&target));
            }
            let clipboard = ui.input.clipboard();
            clipboard.set_texture(&demo_texture());
            ui.input.emit_paste_clipboard();
            assert!(!ui.send.is_sensitive());
            ui.show_chat(2, None);
            settle(|| !ui.upload_preparations.borrow().contains_key(&target));
            assert_eq!(ui.uploads.borrow()[&target].len(), 2);
            assert!(!ui.upload_bar.is_visible());
            ui.show_chat(1, None);
            settle(|| ui.input.is_mapped());
            assert_eq!(ui.composer_text(), "Черновик первого чата");
            clipboard
                .set_content(Some(&gtk::gdk::ContentProvider::for_value(
                    &list.to_value(),
                )))
                .unwrap();
            ui.input.emit_paste_clipboard();
            settle(|| !ui.upload_preparations.borrow().contains_key(&target));
            assert_eq!(ui.uploads.borrow()[&target].len(), 3);
            clipboard.set_text("обычный текст");
            ui.input.emit_paste_clipboard();
            settle(|| ui.composer_text().contains("обычный текст"));
            assert_eq!(ui.uploads.borrow()[&target].len(), 3);
            ui.remove_uploads(target);
            assert!(!ui.upload_bar.is_visible());
            window.close();
        });
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn upload_preparation_preserves_drafts_and_ignores_cancelled_or_stale_results() {
        gtk::test_synced(|| {
            #[track_caller]
            fn settle(mut ready: impl FnMut() -> bool) {
                let deadline = Instant::now() + Duration::from_secs(5);
                while !ready() && Instant::now() < deadline {
                    glib::MainContext::default().iteration(false);
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert!(ready(), "Upload preparation did not settle");
            }
            let app = crate::application(true);
            app.set_application_id(Some("io.github.skae798.tgrust.UploadPreparationTest"));
            app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let (window, ui) = build_window_sized(
                &app,
                Accounts::new(&app, true),
                Account::Demo(0),
                None,
                runtime,
                360,
            );
            // Set the initial narrow geometry before mapping the test window again.
            window.set_visible(false);

            window.present();
            ui.show_chat(1, None);
            settle(|| ui.input.is_mapped() && ui.input.width() > 0);
            assert!(window.width() <= 360, "Dialog width: {}", window.width());
            ui.input.buffer().set_text("Черновик первого чата");
            let target = Conversation::from(1);
            let old = crate::uploads::fixture("old.txt", UploadKind::File, b"Old content");
            ui.uploads.borrow_mut().insert(target, vec![old.clone()]);
            let (finish, pending) = oneshot::channel();
            ui.prepare_uploads(target, move |_| async move {
                pending.await.context("Synthetic cancellation")
            });
            let cancelled = Rc::downgrade(&ui.upload_preparations.borrow()[&target].request);
            let cancellation = ui.upload_preparations.borrow()[&target].cancelled.clone();
            assert!(!ui.send.is_sensitive() && !ui.attach.is_sensitive());
            assert!(ui.input.is_sensitive());
            assert_eq!(ui.upload_name.text(), "Подготавливаем вложения…");
            let remove = super::menu_tests::find_button(&ui.upload_bar, "Убрать вложения").unwrap();
            settle(|| remove.is_mapped() && remove.width() > 0);
            assert!(remove.is_sensitive());
            assert!(remove.grab_focus());
            assert!(remove.activate());
            settle(|| !ui.upload_preparations.borrow().contains_key(&target));
            finish
                .send(vec![old.clone()])
                .unwrap_or_else(|_| panic!("Preparation cancelled too early"));
            settle(|| cancelled.upgrade().is_none());
            assert!(cancellation.load(Ordering::Relaxed));
            assert!(!ui.uploads.borrow().contains_key(&target));
            assert!(!ui.upload_bar.is_visible());
            assert!(ui.send.is_sensitive());
            ui.uploads.borrow_mut().insert(target, vec![old.clone()]);
            // A failed replacement keeps the previous selection.
            ui.prepare_uploads(target, |_| async {
                anyhow::bail!("Synthetic disk failure")
            });
            settle(|| !ui.upload_preparations.borrow().contains_key(&target));
            assert!(ui.uploads.borrow()[&target] == [old.clone()]);
            let (late, pending) = oneshot::channel();
            ui.prepare_uploads(target, move |_| async move {
                pending.await.context("Synthetic cancellation")
            });
            let stale = Rc::downgrade(&ui.upload_preparations.borrow()[&target].request);
            let fresh = crate::uploads::fixture("fresh.txt", UploadKind::File, b"Fresh content");
            let loaded = fresh.clone();
            ui.prepare_uploads(target, move |_| async move { Ok(vec![loaded]) });
            settle(|| !ui.upload_preparations.borrow().contains_key(&target));
            late.send(vec![old])
                .unwrap_or_else(|_| panic!("Old preparation cancelled too early"));
            settle(|| stale.upgrade().is_none());
            assert!(ui.uploads.borrow()[&target] == [fresh]);
            let (finish, pending) = oneshot::channel();
            ui.prepare_uploads(target, move |_| async move {
                pending.await.context("Synthetic cancellation")
            });
            ui.show_chat(2, None);
            ui.input.buffer().set_text("Черновик второго чата");
            assert!(!ui.upload_bar.is_visible());
            assert!(ui.send.is_sensitive());
            let routed = crate::uploads::fixture("routed.txt", UploadKind::File, b"Routed content");
            finish
                .send(vec![routed.clone()])
                .unwrap_or_else(|_| panic!("Preparation cancelled after switching"));
            settle(|| !ui.upload_preparations.borrow().contains_key(&target));
            assert_eq!(ui.conversation(), Some(2.into()));
            assert_eq!(
                editor_text(&ui.input.buffer()).text,
                "Черновик второго чата"
            );
            assert!(!ui.upload_bar.is_visible());
            assert!(ui.uploads.borrow()[&target] == [routed]);
            ui.show_chat(1, None);
            assert_eq!(
                editor_text(&ui.input.buffer()).text,
                "Черновик первого чата"
            );
            assert_eq!(ui.upload_name.text(), "routed.txt");
            let (finish, pending) = oneshot::channel();
            ui.prepare_uploads(target, move |_| async move {
                pending.await.context("Synthetic cancellation")
            });
            let request = Rc::downgrade(&ui.upload_preparations.borrow()[&target].request);
            let cancellation = ui.upload_preparations.borrow()[&target].cancelled.clone();
            window.close();
            assert!(cancellation.load(Ordering::Relaxed));
            assert!(ui.uploads.borrow().is_empty());
            // Account shutdown may already have cancelled the receiving task.
            let _ = finish.send(Vec::new());
            settle(|| request.upgrade().is_none());
        });
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn completed_message_actions_survive_switching_away_and_back() {
        gtk::test_synced(|| {
            let app = crate::application(true);
            app.set_application_id(Some("io.github.skae798.tgrust.CacheTest"));
            app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let (window, ui) = build_window_sized(
                &app,
                Accounts::new(&app, true),
                Account::Demo(0),
                None,
                runtime,
                360,
            );

            let context = glib::MainContext::default();
            let deadline = Instant::now() + Duration::from_secs(3);
            while !(340..=360).contains(&window.width()) && Instant::now() < deadline {
                context.iteration(false);
                std::thread::sleep(Duration::from_millis(10));
            }
            // X11 client-side shadows can subtract 10 px from the requested width.
            assert!((340..=360).contains(&window.width()));
            ui.show_chat(1, None);
            while !ui.input.is_mapped() && Instant::now() < deadline {
                context.iteration(false);
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(ui.input.grab_focus());
            assert_eq!(
                gtk::prelude::RootExt::focus(&window),
                Some(ui.input.clone().upcast())
            );
            let id = *ui.messages.borrow().last_key_value().unwrap().0;
            ui.input.buffer().set_text("Черновик первого чата");
            ui.show_chat(2, None);
            ui.input.buffer().set_text("Черновик второго чата");
            ui.set_message_pinned(1, id, true);
            ui.show_chat(1, None);
            assert!(
                ui.messages.borrow()[&id].pinned,
                "Completed pin was lost to a cached page"
            );
            ui.show_chat(2, None);
            ui.toggle_reaction(1, id, "👍".into());
            ui.show_chat(1, None);
            assert!(
                ui.messages.borrow()[&id]
                    .reactions
                    .iter()
                    .any(|reaction| reaction.emoji == "👍" && reaction.chosen),
                "Completed reaction was lost to a cached page"
            );
            ui.show_chat(2, None);
            ui.apply_deletion(1, id);
            ui.show_chat(1, None);
            assert!(
                !ui.messages.borrow().contains_key(&id),
                "Deleted message reappeared from a cached page"
            );
            assert_eq!(
                editor_text(&ui.input.buffer()).text,
                "Черновик первого чата"
            );
            ui.show_chat(2, None);
            assert_eq!(
                editor_text(&ui.input.buffer()).text,
                "Черновик второго чата"
            );
            window.close();
        });
    }

    #[test]
    #[ignore = "requires a graphical display"]
    fn sticker_completion_routes_to_its_chat_and_topic_without_consuming_the_text_draft() {
        gtk::test_synced(|| {
            let app = crate::application(true);
            app.set_application_id(Some("io.github.skae798.tgrust.StickerRoutingTest"));
            app.set_flags(gtk::gio::ApplicationFlags::NON_UNIQUE);
            app.register(None::<&gtk::gio::Cancellable>).unwrap();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let (window, ui) = build_window_sized(
                &app,
                Accounts::new(&app, true),
                Account::Demo(0),
                None,
                runtime,
                360,
            );

            ui.show_chat(1, None);
            let video = ui.messages.borrow()[&86].clone();
            let menu = ui.message_menu_content(1, &video, None).unwrap();
            assert!(
                super::menu_tests::find_button(&menu, video.playback.unwrap().open_label())
                    .is_none(),
                "Sticker menu must not open a separate video viewer"
            );
            ui.input
                .buffer()
                .set_text("Текст вместе с подготовленным файлом");
            let upload = crate::uploads::fixture("notes.txt", UploadKind::File, b"Synthetic notes");
            ui.uploads
                .borrow_mut()
                .insert(1.into(), vec![upload.clone()]);
            let reply = Reply {
                id: 84,
                preview: ui.messages.borrow()[&84].reply_preview(),
            };
            ui.replies.borrow_mut().insert(1.into(), reply.clone());
            ui.show_chat(2, None);
            ui.input.buffer().set_text("Другой черновик");
            let sticker =
                crate::stickers::demo_stickers(crate::model::StickerSource::Recent).remove(0);
            let message = demo::sticker_message(1000, sticker.clone());
            ui.complete_sticker_send(1.into(), message, Some(reply));
            assert!(!ui.messages.borrow().contains_key(&1000));
            assert_eq!(editor_text(&ui.input.buffer()).text, "Другой черновик");
            assert!(ui.uploads.borrow()[&1.into()][0] == upload);
            assert!(!ui.replies.borrow().contains_key(&1.into()));
            ui.show_chat(1, None);
            assert_eq!(ui.messages.borrow()[&1000].reply_to, Some(84));
            assert_eq!(ui.messages.borrow()[&1000].sticker, Some(sticker.clone()));
            assert_eq!(
                editor_text(&ui.input.buffer()).text,
                "Текст вместе с подготовленным файлом"
            );
            let chat = ui.chat_view(demo::FORUM_CHAT).unwrap();
            let first = Conversation {
                chat: chat.id,
                topic: Some(100),
            };
            ui.show_conversation(
                chat.clone(),
                demo::ForumTopics::for_chat(demo::FORUM_CHAT).topic(100),
                None,
            );
            ui.input.buffer().set_text("Черновик темы 100");
            ui.show_conversation(
                chat.clone(),
                demo::ForumTopics::for_chat(demo::FORUM_CHAT).topic(200),
                None,
            );
            ui.input.buffer().set_text("Черновик темы 200");
            ui.complete_sticker_send(first, demo::sticker_message(1001, sticker), None);
            assert!(!ui.messages.borrow().contains_key(&1001));
            assert_eq!(editor_text(&ui.input.buffer()).text, "Черновик темы 200");
            ui.show_conversation(
                chat,
                demo::ForumTopics::for_chat(demo::FORUM_CHAT).topic(100),
                None,
            );
            // Returning to an unread topic keeps its read boundary, even when a
            // background send completed at the far end of the topic.
            assert!(ui.has_newer.get());
            assert!(
                ui.demo_messages.borrow()[&first.chat]
                    .iter()
                    .any(|message| { message.id == 1001 && message.topic == Some(100) })
            );
            ui.jump_to_latest();
            let deadline = Instant::now() + Duration::from_secs(5);
            while ui.history_refresh.get() && Instant::now() < deadline {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(!ui.history_refresh.get());
            assert_eq!(ui.messages.borrow()[&1001].topic, Some(100));
            assert_eq!(editor_text(&ui.input.buffer()).text, "Черновик темы 100");
            window.close();
        });
    }

    #[test]
    fn photo_window_includes_its_header_in_the_screen_area_limit() {
        for screen @ (screen_width, screen_height) in [(1280, 800), (800, 1280), (640, 480)] {
            for (width, height) in [(480, 300), (1600, 1200), (900, 1600), (15, 1600), (1600, 9)] {
                let (fitted_width, fitted_height) =
                    photo_viewport((width, height), screen, (44, 47), (10, 10), cfg!(windows));
                let area = (fitted_width.max(44) + 10) * (fitted_height + 47 + 10);
                assert!(
                    100 * area
                        <= crate::media_viewer::VIEWPORT_PERCENT * screen_width * screen_height
                );
                assert!((fitted_width * height - fitted_height * width).abs() <= width.max(height));
            }
        }
    }
}
