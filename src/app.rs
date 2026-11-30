//! The main WPUI window: chat list on the left, conversation on the right,
//! or the QR link screen when no WhatsApp account is linked yet.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, FontWeight, ListAlignment,
    ListState, ObjectFit, Rgba, SharedString, Subscription, Task, UniformListScrollHandle,
    WeakEntity, Window, div, img, list, prelude::*, px, relative, rgb, rgba, uniform_list,
};

mod links;
mod palette;
mod panels;
mod settings_page;
mod viewer;

pub use palette::OpenPalette;
pub use settings_page::OpenSettings;
use settings_page::{SettingsTab, StorageUsage};
use links::{PreviewRow, preview_card, rich_text};
use palette::Palette;

use panels::{GroupPanel, SidebarMode};
use viewer::Viewer;

use crate::data::{self, Store};
use crate::domain::model::{Chat, Delivery, Jid, Media, MediaKind, Message, MessageId, Quote, Reactor};
use crate::icons::{Icon, icon};
use crate::fields::{self, area, line};
use crate::tooltip::{tip, tip_detail, tip_key};
use crate::video::VideoPlayer;
use gpui_kit::component::input::{Escape, InputEvent as FieldEvent, InputState, TextareaState};
use crate::theme;
use crate::notify;
use crate::wa::{self, QuoteTarget, WaCommand, WaEvent, WaHandle};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Unread,
    Groups,
}

/// Where we are in linking this device to a WhatsApp account. Everything
/// except `Linked` shows the full-window onboarding flow.
enum Link {
    /// Waiting for the client to either connect or ask for a QR scan.
    Starting,
    /// Not linked: show this QR code (dark modules, row-major) to scan.
    Qr { modules: Vec<bool>, width: usize },
    /// Just linked: WhatsApp is sending chat history.
    Syncing(SyncProgress),
    Linked,
}

struct SyncProgress {
    started: Instant,
    last_chunk: Option<Instant>,
    /// WhatsApp's own 0-100 estimate, when it sends one.
    percent: Option<u32>,
}

/// Leave the sync screen once history has gone quiet for this long…
const SYNC_IDLE: Duration = Duration::from_secs(10);
/// …or if it never starts at all.
const SYNC_NO_START: Duration = Duration::from_secs(45);
/// Drop a peer's typing indicator if they go quiet this long.
const TYPING_TTL: Duration = Duration::from_secs(15);
/// Tell WhatsApp we've paused after this long without keystrokes.
const COMPOSING_IDLE: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Connection {
    Connecting,
    Online,
    Offline,
}

pub struct Wpui {
    store: Store,
    wa: WaHandle,
    link: Link,
    connection: Connection,
    selected: Option<Jid>,
    filter: Filter,
    search: Entity<InputState>,
    composer: Entity<TextareaState>,
    /// Chat list rows, rebuilt only when chats, filter or search change.
    chat_rows: Rc<Vec<ChatRow>>,
    chat_rows_dirty: bool,
    chat_list_scroll: UniformListScrollHandle,
    /// The open conversation's rows and virtualized list state.
    conversation: Option<ConversationView>,
    conversation_dirty: bool,
    /// Scroll the conversation to the newest message on the next render.
    jump_to_latest: bool,
    /// Media downloads in flight, as (chat, message id).
    downloading: HashSet<(Jid, MessageId)>,
    /// Videos whose first-frame preview is being (or was) made.
    previews_requested: HashSet<(Jid, MessageId)>,
    /// Downloads the user clicked on: open them when they land.
    open_when_downloaded: HashSet<(Jid, MessageId)>,
    /// The message the next send replies to.
    replying: Option<ReplyDraft>,
    /// The emoji grid for typing is open.
    composer_emoji: bool,
    /// Which tab of that grid: emoji, your GIFs or your stickers.
    composer_tab: ComposerTab,
    /// When a click outside last closed it (so its own button can't reopen it).
    composer_emoji_closed: Option<Instant>,
    /// The message whose reaction picker is open (shared with row rendering).
    reaction_picker: Rc<RefCell<Option<Picker>>>,
    sidebar_mode: SidebarMode,
    settings: crate::settings::Settings,
    settings_open: bool,
    /// The name on the Settings page is being edited.
    editing_name: bool,
    settings_tab: SettingsTab,
    settings_focus: FocusHandle,
    /// Name field on the Settings page.
    name_input: Entity<InputState>,
    storage: Option<StorageUsage>,
    _appearance: Subscription,
    /// Last unread count shown on the Dock icon.
    badge: usize,
    _activation: Subscription,
    /// The ⌘K switcher, when open.
    palette: Option<Palette>,
    palette_input: Entity<InputState>,
    palette_scroll: UniformListScrollHandle,
    /// A message to scroll to once its conversation has been built.
    pending_jump: Option<MessageId>,
    /// The full-window media viewer, when open.
    viewer: Option<Viewer>,
    viewer_focus: FocusHandle,
    /// Search box of the new-chat / member pickers.
    picker_search: Entity<InputState>,
    group_name: Entity<InputState>,
    /// Inline editor for a group's name or description.
    edit_input: Entity<InputState>,
    group_panel: Option<GroupPanel>,
    /// The "Links" panel for the open chat.
    links_panel: bool,
    /// Short message shown at the bottom of the window.
    notice: Option<SharedString>,
    notice_seq: u64,
    /// A typed number waiting for its "is it on WhatsApp?" answer.
    pending_number: Option<String>,
    /// GIFs playing inline in the open chat (most recent first, capped).
    gif_players: Rc<RefCell<GifPlayers>>,
    /// The video playing inline, shared with the message list's row renderer.
    playing: Rc<RefCell<Option<Playing>>>,
    focus_handle: FocusHandle,
    next_local_id: u64,
    save_pending: bool,
    /// Chats whose profile picture has been requested this session.
    avatars_requested: HashSet<Jid>,
    /// "Log out" was clicked once and is waiting for a confirming click.
    confirm_logout: bool,
    /// Expiry tasks for inbound typing indicators, keyed by (chat, sender).
    typing_timeouts: HashMap<(Jid, Jid), Task<()>>,
    /// The chat we've sent "composing" to and not yet "paused".
    composing: Option<Jid>,
    /// Clears outbound composing after the composer goes idle.
    composing_pause: Option<Task<()>>,
    _events: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl Wpui {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Search chats  (⌘K searches everything)")
                .clean_on_escape()
        });
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Type a message")
                .submit_on_enter(true)
                .auto_grow(1, 8)
        });
        let picker_search = cx.new(|cx| InputState::new(window, cx).placeholder("Search contacts"));
        let palette_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search chats, people and messages"));
        let group_name = cx.new(|cx| InputState::new(window, cx).placeholder("Group name"));
        let edit_input = cx.new(|cx| InputState::new(window, cx));
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder("Your name"));
        // "System" theme follows macOS light/dark.
        let appearance = cx.observe_window_appearance(window, |_, _, cx| cx.notify());

        let subscriptions = vec![
            cx.subscribe_in(&name_input, window, |this, _, event, window, cx| {
                if let FieldEvent::PressEnter { secondary: false, shift: false } = event {
                    this.save_name(window, cx);
                }
            }),
            cx.subscribe_in(&palette_input, window, |this, _, event, window, cx| match event {
                FieldEvent::Change => this.refresh_palette(cx),
                FieldEvent::PressEnter { secondary: false, .. } => this.activate_palette(None, window, cx),
                _ => {}
            }),
            cx.subscribe_in(&picker_search, window, |_, _, event, _, cx| {
                if matches!(event, FieldEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&group_name, window, |this, _, event, window, cx| {
                if let FieldEvent::PressEnter { secondary: false, shift: false } = event {
                    this.create_group(window, cx);
                }
            }),
            cx.subscribe_in(&edit_input, window, |this, _, event, _, cx| {
                if let FieldEvent::PressEnter { secondary: false, shift: false } = event {
                    this.commit_edit(cx);
                }
            }),
            cx.subscribe_in(&search, window, |this, search, event, window, cx| match event {
                FieldEvent::Change => {
                    this.chat_rows_dirty = true;
                    cx.notify();
                }
                FieldEvent::PressEnter { secondary: false, shift: false } => {
                    this.refresh_chat_rows(cx);
                    if let Some(row) = this.chat_rows.first() {
                        let jid = row.jid.clone();
                        fields::clear(search, window, cx);
                        this.open_chat(jid, window, cx);
                    }
                }
                _ => {}
            }),
            cx.subscribe_in(&composer, window, |this, _, event, window, cx| match event {
                FieldEvent::Change => {
                    this.on_composer_change(cx);
                    cx.notify();
                }
                FieldEvent::PressEnter { secondary: false, shift: false } => this.send_message(window, cx),
                _ => {}
            }),
        ];

        // Clicked notifications open their chat.
        let clicks = notify::init();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(chat) = clicks.recv().await {
                let ok = this.update_in(cx, |this, window, cx| {
                    window.activate_window();
                    cx.activate(true);
                    this.sidebar_mode = SidebarMode::Chats;
                    this.open_chat(Jid::new(chat), window, cx);
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();
        // Coming back to the window reads the open chat (messages that
        // arrived while away weren't marked read).
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active()
                && let Some(jid) = this.selected.clone()
                && this.store.get(&jid).is_some_and(|c| c.unread > 0)
            {
                this.open_chat(jid, window, cx);
            }
        });

        let (wa, events) = wa::start();
        let events_task = cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                if this.update(cx, |this, cx| this.handle_wa_event(event, cx)).is_err() {
                    break;
                }
            }
        });

        let store = Store::load();
        // With an existing session we expect to connect straight away; show
        // the chat list (with a "Connecting…" banner) rather than a blank QR page.
        let link = if wa::session_path().exists() { Link::Linked } else { Link::Starting };

        Self {
            store,
            wa,
            link,
            connection: Connection::Connecting,
            selected: None,
            filter: Filter::All,
            search,
            composer,
            chat_rows: Rc::new(Vec::new()),
            chat_rows_dirty: true,
            chat_list_scroll: UniformListScrollHandle::new(),
            conversation: None,
            conversation_dirty: true,
            jump_to_latest: false,
            downloading: HashSet::new(),
            open_when_downloaded: HashSet::new(),
            previews_requested: HashSet::new(),
            playing: Rc::new(RefCell::new(None)),
            gif_players: Rc::new(RefCell::new(Vec::new())),
            replying: None,
            reaction_picker: Rc::new(RefCell::new(None)),
            composer_emoji: false,
            composer_tab: ComposerTab::Emoji,
            composer_emoji_closed: None,
            sidebar_mode: SidebarMode::Chats,
            badge: usize::MAX,
            settings: crate::settings::Settings::load(),
            settings_open: false,
            editing_name: false,
            settings_tab: SettingsTab::Account,
            settings_focus: cx.focus_handle(),
            name_input,
            storage: None,
            _appearance: appearance,
            _activation: activation,
            palette: None,
            palette_input,
            palette_scroll: UniformListScrollHandle::new(),
            pending_jump: None,
            viewer: None,
            viewer_focus: cx.focus_handle(),
            picker_search,
            group_name,
            edit_input,
            group_panel: None,
            links_panel: false,
            notice: None,
            notice_seq: 0,
            pending_number: None,
            focus_handle: cx.focus_handle(),
            next_local_id: 0,
            save_pending: false,
            avatars_requested: HashSet::new(),
            confirm_logout: false,
            typing_timeouts: HashMap::new(),
            composing: None,
            composing_pause: None,
            _events: events_task,
            _subscriptions: subscriptions,
        }
    }

    // ------------------------------------------------------------ whatsapp

    fn handle_wa_event(&mut self, event: WaEvent, cx: &mut Context<Self>) {
        // Work out up front which cached views this event invalidates.
        let selected = self.selected.as_ref();
        let (lists_changed, open_chat_changed) = match &event {
            WaEvent::Qr(_) | WaEvent::Paired | WaEvent::Connected | WaEvent::Disconnected => {
                (false, false)
            }
            WaEvent::Me(_) => (true, true),
            WaEvent::Deleted { chat, .. }
            | WaEvent::Edited { chat, .. }
            | WaEvent::Removed { chat, .. }
            | WaEvent::ChatCleared { chat, .. } => (true, selected == Some(chat)),
            WaEvent::Profile { .. } => (false, false),
            WaEvent::GroupCreated { .. } | WaEvent::GroupLeft { .. } | WaEvent::GroupInfo(_) => (true, true),
            WaEvent::NumberChecked { .. } | WaEvent::Notice(_) | WaEvent::InviteLink { .. } => (false, false),
            WaEvent::Reaction { chat, .. } => (false, selected == Some(chat)),
            WaEvent::LoggedOut | WaEvent::History { .. } | WaEvent::Names(..) | WaEvent::Aliases(_) => {
                (true, true)
            }
            WaEvent::Messages(messages) => {
                (true, messages.iter().any(|m| selected == Some(&m.chat)))
            }
            WaEvent::Receipt { chat, .. }
            | WaEvent::ReadElsewhere { chat }
            | WaEvent::Sent { chat, .. }
            | WaEvent::SendFailed { chat, .. }
            | WaEvent::MediaDownloaded { chat, .. } => (true, selected == Some(chat)),
            WaEvent::Typing { chat, .. } => (true, selected == Some(chat)),
            // A member's picture also shows beside their bubbles in an open group.
            WaEvent::Avatar { chat, .. } => {
                (true, selected.is_some_and(|s| s == chat || s.is_group()))
            }
        };
        // Avatar replies arrive by the hundred; only look for more work on
        // events that can introduce new chats.
        let may_add_chats = matches!(
            event,
            WaEvent::Connected | WaEvent::Messages(_) | WaEvent::History { .. } | WaEvent::Names(..)
        );
        self.chat_rows_dirty |= lists_changed;
        self.conversation_dirty |= open_chat_changed;

        match event {
            WaEvent::Qr(code) => {
                if let Ok(qr) = qrcode::QrCode::new(code.as_bytes()) {
                    let modules = qr
                        .to_colors()
                        .into_iter()
                        .map(|c| c == qrcode::Color::Dark)
                        .collect();
                    self.link = Link::Qr { modules, width: qr.width() };
                }
            }
            WaEvent::Paired => {
                self.link = Link::Syncing(SyncProgress {
                    started: Instant::now(),
                    last_chunk: None,
                    percent: None,
                });
                self.connection = Connection::Connecting;
                self.watch_sync(cx);
            }
            WaEvent::Connected => {
                // A fresh link stays on the sync screen until history lands.
                if !matches!(self.link, Link::Syncing(_)) {
                    self.link = Link::Linked;
                }
                self.connection = Connection::Online;
            }
            WaEvent::Disconnected => self.connection = Connection::Offline,
            WaEvent::LoggedOut => {
                // Unlinked from the phone: forget this account's chats.
                self.store = Store::default();
                Store::clear();
                self.selected = None;
                self.conversation = None;
                self.avatars_requested.clear();
                self.confirm_logout = false;
                self.link = Link::Starting;
                self.connection = Connection::Connecting;
            }
            WaEvent::Messages(messages) => {
                let mut opened_chat_receipts = Vec::new();
                let focused = cx.active_window().is_some();
                for m in messages {
                    let chat = m.chat.clone();
                    // "Open" means on screen and looked at, not just selected.
                    let open = focused && self.selected.as_ref() == Some(&chat);
                    let incoming = !m.from_me;
                    // Old messages delivered in a batch on reconnect stay quiet.
                    let fresh = data::now() - m.timestamp < 120;
                    let receipt = (m.id.clone(), m.sender_jid.clone());
                    let (sender_jid, sender_name, text) = (m.sender_jid.clone(), m.sender_name.clone(), m.text.clone());
                    if self.store.add_live(m, open) && incoming {
                        if open {
                            opened_chat_receipts.push(receipt);
                        } else if fresh {
                            self.notify_message(&chat, sender_jid.as_ref(), sender_name.as_deref(), &text);
                        }
                    }
                }
                if let Some(chat) = self.selected.clone()
                    && !opened_chat_receipts.is_empty()
                {
                    self.wa.send(WaCommand::MarkRead { chat, messages: opened_chat_receipts });
                }
                self.schedule_save(cx);
            }
            WaEvent::History { chats, progress } => {
                for chat in chats {
                    self.store.add_history(chat);
                }
                if let Link::Syncing(sync) = &mut self.link {
                    sync.last_chunk = Some(Instant::now());
                    if progress.is_some() {
                        sync.percent = sync.percent.max(progress);
                    }
                    if sync.percent.is_some_and(|p| p >= 100) {
                        self.link = Link::Linked;
                    }
                }
                self.schedule_save(cx);
            }
            WaEvent::Me(jids) => self.store.set_me(jids),
            WaEvent::Deleted { chat, id, .. } => {
                if self.store.mark_deleted(&chat, &id) {
                    self.schedule_save(cx);
                }
            }
            WaEvent::Edited { chat, id, text } => {
                if self.store.edit_message(&chat, &id, text) {
                    self.schedule_save(cx);
                }
            }
            WaEvent::Removed { chat, id } => {
                if self.store.remove_message(&chat, &id) {
                    self.schedule_save(cx);
                }
            }
            WaEvent::ChatCleared { chat, deleted } => {
                self.store.clear_chat(&chat, deleted);
                if deleted && self.selected.as_ref() == Some(&chat) {
                    self.selected = None;
                    self.conversation = None;
                }
                self.schedule_save(cx);
            }
            WaEvent::Profile { name, avatar } => {
                self.store.set_profile(name, avatar);
                self.schedule_save(cx);
            }
            WaEvent::NumberChecked { number, jid } => {
                if self.pending_number.as_deref() == Some(number.as_str()) {
                    self.pending_number = None;
                    match jid {
                        Some(jid) => {
                            self.notice = None;
                            if let Some(window) = cx.active_window() {
                                let view = cx.entity();
                                let _ = window.update(cx, |_, window, cx| {
                                    view.update(cx, |this, cx| this.start_chat(jid, window, cx))
                                });
                            }
                        }
                        None => self.show_notice(format!("+{number} isn't on WhatsApp"), cx),
                    }
                }
            }
            WaEvent::GroupCreated { jid, subject } => {
                self.store.set_names(wa::NameKind::Saved, vec![(jid.clone(), subject)]);
                self.store.ensure_chat(&jid);
                self.selected = Some(jid);
                self.jump_to_latest = true;
                self.show_notice("Group created", cx);
            }
            WaEvent::GroupInfo(info) => {
                self.store.set_names(wa::NameKind::Saved, vec![(info.jid.clone(), info.subject.clone())]);
                if let Some(panel) = self.group_panel.as_mut().filter(|p| p.jid == info.jid) {
                    panel.info = Some(info);
                }
            }
            WaEvent::GroupLeft { jid } => {
                if self.group_panel.as_ref().is_some_and(|p| p.jid == jid) {
                    self.group_panel = None;
                }
                self.show_notice("You left the group", cx);
            }
            WaEvent::Notice(text) => self.show_notice(text, cx),
            WaEvent::InviteLink { link, .. } => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(link));
                self.show_notice("Invite link copied", cx);
            }
            WaEvent::Reaction { chat, target, sender, emoji } => {
                if self.store.apply_reaction(&chat, &target, &sender, &emoji) {
                    self.schedule_save(cx);
                }
            }
            WaEvent::Aliases(pairs) => {
                self.store.add_aliases(pairs);
                self.schedule_save(cx);
            }
            WaEvent::Names(kind, names) => {
                self.store.set_names(kind, names);
                self.schedule_save(cx);
            }
            WaEvent::Receipt { chat, ids, delivery } => {
                if self.store.set_delivery(&chat, &ids, delivery) {
                    self.schedule_save(cx);
                }
            }
            WaEvent::ReadElsewhere { chat } => {
                if let Some(c) = self.store.get_mut(&chat) {
                    c.unread = 0;
                }
                self.schedule_save(cx);
            }
            WaEvent::Typing { chat, sender, typing, recording } => {
                self.apply_typing(chat, sender, typing, recording, cx);
            }
            WaEvent::Avatar { chat, path } => {
                self.store.set_avatar(&chat, path);
                self.schedule_save(cx);
            }
            WaEvent::MediaDownloaded { chat, id, path } => {
                let key = (chat.clone(), id.clone());
                self.downloading.remove(&key);
                let open = self.open_when_downloaded.remove(&key);
                if let Some(media) = self.store.media_mut(&chat, &id) {
                    match &path {
                        Some(path) => {
                            media.file = Some(path.clone());
                            media.unavailable = false;
                        }
                        None => media.unavailable = true,
                    }
                }
                if let Some(file) = path.clone() {
                    let needs_preview = self
                        .store
                        .media_mut(&chat, &id)
                        .is_some_and(|m| matches!(m.kind, MediaKind::Gif | MediaKind::Video) && m.thumbnail.is_none());
                    if needs_preview {
                        self.make_video_preview(chat.clone(), id.clone(), file, cx);
                    }
                    self.viewer_media_ready(&chat, &id, cx);
                }
                if let (true, Some(path)) = (open, path) {
                    open_path(&path);
                }
                self.schedule_save(cx);
            }
            WaEvent::Sent { chat, local_id, id } => {
                self.store.confirm_sent(&chat, &local_id, id);
                self.schedule_save(cx);
            }
            WaEvent::SendFailed { chat, local_id, error } => {
                eprintln!("wpui: send failed: {error}");
                self.show_notice(format!("Not sent: {error}"), cx);
                self.store.fail_sent(&chat, &local_id);
                self.schedule_save(cx);
            }
        }
        if may_add_chats && self.connection == Connection::Online && matches!(self.link, Link::Linked) {
            self.request_avatars();
        }
        self.update_badge();
        cx.notify();
    }

    /// Posts a notification for a new incoming message.
    fn notify_message(&self, chat: &Jid, sender_jid: Option<&Jid>, sender_name: Option<&str>, text: &str) {
        if !self.settings.notifications {
            return;
        }
        let Some(c) = self.store.get(chat) else { return };
        let body = if self.settings.notification_preview { first_line(text) } else { "New message".to_string() };
        let (title, body) = match sender_jid.filter(|_| c.is_group()) {
            Some(jid) => {
                let who = self.store.sender_name(jid, sender_name).name;
                (c.display_name(), format!("{who}: {body}"))
            }
            None => (c.display_name(), body),
        };
        notify::show(chat.as_str(), &title, &body, self.settings.notification_sound);
    }

    /// Keeps the Dock badge in step with the unread total.
    fn update_badge(&mut self) {
        let unread = self.store.total_unread();
        if unread != self.badge {
            self.badge = unread;
            notify::set_badge(unread);
        }
    }

    /// While on the sync screen, moves on to the chat list once history has
    /// stopped arriving (WhatsApp doesn't always say when it's done).
    fn watch_sync(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep_going = this.update(cx, |this, cx| {
                    let Link::Syncing(sync) = &this.link else { return false };
                    let done = match sync.last_chunk {
                        Some(last) => last.elapsed() > SYNC_IDLE,
                        None => sync.started.elapsed() > SYNC_NO_START,
                    };
                    if done {
                        this.finish_sync(cx);
                    } else {
                        cx.notify(); // keep the progress bar moving
                    }
                    !done
                });
                if !keep_going.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn finish_sync(&mut self, cx: &mut Context<Self>) {
        self.link = Link::Linked;
        if self.connection == Connection::Online {
            self.request_avatars();
        }
        cx.notify();
    }

    fn logout(&mut self, cx: &mut Context<Self>) {
        if !self.confirm_logout {
            self.confirm_logout = true;
            cx.notify();
            // Un-arm the button if the second click doesn't come.
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(4)).await;
                let _ = this.update(cx, |this, cx| {
                    this.confirm_logout = false;
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        self.confirm_logout = false;
        self.wa.send(WaCommand::Logout);
        cx.notify();
    }

    /// Asks for profile pictures of chats that don't have a fresh one yet.
    fn request_avatars(&mut self) {
        let wanted: Vec<Jid> = self
            .store
            .stale_avatars()
            .into_iter()
            .filter(|jid| self.avatars_requested.insert(jid.clone()))
            .collect();
        if !wanted.is_empty() {
            self.wa.send(WaCommand::FetchAvatars(wanted));
        }
    }

    /// Writes the store to disk at most every couple of seconds, off the UI thread.
    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        if self.save_pending {
            return;
        }
        self.save_pending = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let Ok(snapshot) = this.update(cx, |this, _| {
                this.save_pending = false;
                this.store.clone()
            }) else {
                return;
            };
            cx.background_executor()
                .spawn(async move {
                    if let Err(e) = snapshot.persist() {
                        eprintln!("wpui: failed to save chats.db: {e}");
                    }
                })
                .await;
        })
        .detach();
    }

    // ------------------------------------------------------------- actions

    /// Rebuilds the chat list rows if chats, the filter or the search changed.
    fn refresh_chat_rows(&mut self, cx: &App) {
        if !self.chat_rows_dirty {
            return;
        }
        self.chat_rows_dirty = false;
        let query = fields::value(&self.search, cx).to_lowercase();
        let rows = self
            .store
            .sorted()
            .into_iter()
            .filter(|chat| {
                !chat.messages.is_empty() || chat.is_group() || self.selected.as_ref() == Some(&chat.jid)
            })
            .filter(|chat| match self.filter {
                Filter::All => true,
                Filter::Unread => chat.unread > 0,
                Filter::Groups => chat.is_group(),
            })
            .filter(|chat| {
                query.is_empty()
                    || chat.display_name().to_lowercase().contains(&query)
                    || chat.jid.as_str().contains(&query)
                    || chat.messages.iter().any(|m| m.text.to_lowercase().contains(&query))
            })
            .map(|chat| ChatRow::new(chat, &self.store))
            .collect();
        self.chat_rows = Rc::new(rows);
    }

    /// Fetches photos and stickers among the open chat's latest messages.
    fn auto_download(&mut self, jid: &Jid) {
        let Some(chat) = self.store.get(jid) else { return };
        let wanted: Vec<_> = chat
            .messages
            .iter()
            .rev()
            .take(60)
            .filter_map(|m| {
                let media = m.media.as_ref()?;
                let fetch = self.settings.auto_download(media.kind)
                    && !media.unavailable
                    && media.file.as_ref().is_none_or(|f| !f.exists());
                fetch.then(|| (m.id.clone(), media.clone()))
            })
            .collect();
        for (id, media) in wanted {
            self.start_download(jid, &id, &media);
        }
    }

    fn start_download(&mut self, chat: &Jid, id: &MessageId, media: &Media) -> bool {
        let Some(source) = media.source.clone() else { return false };
        if !self.downloading.insert((chat.clone(), id.clone())) {
            return true; // already on its way
        }
        self.wa.send(WaCommand::Download {
            chat: chat.clone(),
            id: id.clone(),
            kind: media.kind,
            source,
            dest: data::media_file_path(chat, id, media),
        });
        self.conversation_dirty = true;
        true
    }

    /// Click on a media message: open it, or fetch it and then open it.
    fn activate_media(&mut self, chat: &Jid, id: &MessageId, cx: &mut Context<Self>) {
        let Some(media) = self
            .store
            .get(chat)
            .and_then(|c| c.messages.iter().rev().find(|m| m.id == *id))
            .and_then(|m| m.media.clone())
        else {
            return;
        };
        if media.kind == MediaKind::Location {
            if let (Some(lat), Some(lon)) = (media.latitude, media.longitude) {
                open_path(format!("https://maps.apple.com/?ll={lat},{lon}&q={lat},{lon}"));
            }
            return;
        }
        if self.is_viewable(chat, id) {
            if let Some(window) = cx.active_window() {
                let (view, chat, id) = (cx.entity(), chat.clone(), id.clone());
                let _ = window.update(cx, |_, window, cx| {
                    view.update(cx, |this, cx| this.open_viewer(&chat, &id, window, cx))
                });
            }
            return;
        }
        // Documents and audio open in their own apps.
        if let Some(file) = media.file.as_ref().filter(|f| f.exists()) {
            open_path(file);
            return;
        }
        if let Some(m) = self.store.media_mut(chat, id) {
            m.unavailable = false; // a click is a retry
        }
        if self.start_download(chat, id, &media) {
            self.open_when_downloaded.insert((chat.clone(), id.clone()));
        }
        cx.notify();
    }

    /// Plays a downloaded video in the viewer, stopping any other one.
    fn play_video(&mut self, chat: &Jid, id: &MessageId, path: &std::path::Path, kind: Option<MediaKind>) {
        let looping = kind == Some(MediaKind::Gif);
        *self.playing.borrow_mut() = VideoPlayer::play(path, looping).map(|player| Playing {
            chat: chat.clone(),
            id: id.clone(),
            player,
        });
        // Fall back to the system player if AVFoundation can't open it.
        if self.playing.borrow().is_none() {
            open_path(path);
        }
    }

    /// Rebuilds the open conversation's rows if its messages changed, and tells
    /// the list which rows to re-measure (only those from the first change on).
    fn refresh_conversation(&mut self) {
        let Some(jid) = self.selected.clone() else {
            self.conversation = None;
            return;
        };
        let Some(chat) = self.store.get(&jid) else { return };
        let same_chat = self.conversation.as_ref().is_some_and(|c| c.jid == jid);
        if same_chat && !self.conversation_dirty && !self.jump_to_latest {
            return;
        }
        self.conversation_dirty = false;
        let rows = message_rows(chat, &self.downloading, &self.store);
        self.auto_download(&jid);

        match &mut self.conversation {
            Some(view) if view.jid == jid => {
                let old_len = view.rows.len();
                let first_change = view
                    .rows
                    .iter()
                    .zip(rows.iter())
                    .position(|(a, b)| a != b)
                    .unwrap_or(old_len.min(rows.len()));
                if first_change < old_len || rows.len() != old_len {
                    view.list.splice(first_change..old_len, rows.len() - first_change);
                }
                view.rows = Rc::new(rows);
            }
            _ => {
                // Bottom alignment starts at the newest message and stays
                // pinned there as messages arrive, unless the user scrolls up.
                let list = ListState::new(rows.len(), ListAlignment::Bottom, px(1000.));
                self.conversation = Some(ConversationView { jid, rows: Rc::new(rows), list });
            }
        }
        if std::mem::take(&mut self.jump_to_latest)
            && let Some(view) = &self.conversation
        {
            view.list.reset(view.rows.len());
        }
        if let Some(id) = self.pending_jump.take()
            && let Some(view) = &self.conversation
            && let Some(ix) = view.rows.iter().position(|r| matches!(r, MessageRow::Bubble { id: rid, .. } if *rid == id))
        {
            view.list.scroll_to_reveal_item(ix);
        }
    }

    fn open_chat(&mut self, jid: Jid, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_composing();
        let Some(chat) = self.store.get_mut(&jid) else { return };
        let receipts = chat.unread_receipts();
        chat.unread = 0;
        let name = chat.display_name();
        notify::clear(jid.as_str());
        self.update_badge();
        if !receipts.is_empty() {
            self.wa.send(WaCommand::MarkRead { chat: jid.clone(), messages: receipts });
        }
        self.playing.borrow_mut().take();
        self.gif_players.borrow_mut().clear();
        self.reaction_picker.borrow_mut().take();
        if self.group_panel.as_ref().is_some_and(|p| p.jid != jid) {
            self.group_panel = None;
        }
        self.selected = Some(jid);
        self.chat_rows_dirty = true;
        self.jump_to_latest = true;
        fields::clear_area(&self.composer, window, cx);
        self.composer
            .update(cx, |c, cx| c.set_placeholder(format!("Message {name}"), window, cx));
        window.focus(&self.composer.read(cx).focus_handle(cx), cx);
        self.schedule_save(cx);
        cx.notify();
    }

    fn apply_typing(
        &mut self,
        chat: Jid,
        sender: Jid,
        typing: bool,
        recording: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(c) = self.store.get_mut(&chat) else { return };
        c.set_typing(sender.clone(), typing, recording);
        let key = (chat.clone(), sender.clone());
        self.typing_timeouts.remove(&key);
        if typing {
            let task = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(TYPING_TTL).await;
                this.update(cx, |this, cx| {
                    this.apply_typing(chat, sender, false, false, cx);
                })
                .ok();
            });
            self.typing_timeouts.insert(key, task);
        }
        self.chat_rows_dirty = true;
        cx.notify();
    }

    fn on_composer_change(&mut self, cx: &mut Context<Self>) {
        let Some(chat) = self.selected.clone() else { return };
        let empty = fields::area_value_trimmed(&self.composer, cx).is_empty();
        if empty {
            self.stop_composing();
            return;
        }
        if self.composing.as_ref() != Some(&chat) {
            // The open chat can change without `open_chat` (e.g. a new
            // group), so pause wherever we were composing before.
            self.stop_composing();
            self.wa.send(WaCommand::SetTyping { chat: chat.clone(), typing: true });
            self.composing = Some(chat);
        }
        self.composing_pause = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COMPOSING_IDLE).await;
            this.update(cx, |this, _| this.stop_composing()).ok();
        }));
    }

    fn stop_composing(&mut self) {
        self.composing_pause.take();
        if let Some(chat) = self.composing.take() {
            self.wa.send(WaCommand::SetTyping { chat, typing: false });
        }
    }

    fn quote_target(&self, chat: &Jid, id: &MessageId) -> Option<QuoteTarget> {
        let m = self.store.message(chat, id)?;
        Some(QuoteTarget {
            id: m.id.clone(),
            from_me: m.from_me,
            sender_jid: m.sender_jid.clone(),
            text: m.text.clone(),
        })
    }

    fn start_reply(&mut self, chat: &Jid, id: &MessageId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.quote_target(chat, id) else { return };
        let (name, color) = if target.from_me {
            ("You".to_string(), theme::accent_dark())
        } else {
            match &target.sender_jid {
                Some(jid) => {
                    let s = self.store.sender_name(jid, None);
                    (s.name, sender_color(&s.key))
                }
                None => (
                    self.store.get(chat).map(|c| c.display_name()).unwrap_or_default(),
                    theme::accent_dark(),
                ),
            }
        };
        self.replying = Some(ReplyDraft { chat: chat.clone(), target, name: name.into(), color });
        window.focus(&self.composer.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    /// Toggles our `emoji` reaction on a message.
    fn react(&mut self, chat: &Jid, id: &MessageId, emoji: &str, cx: &mut Context<Self>) {
        let Some(target) = self.quote_target(chat, id) else { return };
        let current = self
            .store
            .message(chat, id)
            .and_then(|m| m.reactions.iter().find(|r| r.sender == Reactor::Me).map(|r| r.emoji.clone()));
        let emoji = if current.as_deref() == Some(emoji) { String::new() } else { emoji.to_string() };
        self.reaction_picker.borrow_mut().take();
        // Show it straight away; the server echo is idempotent.
        self.store.apply_reaction(chat, id, &Reactor::Me, &emoji);
        self.wa.send(WaCommand::React { chat: chat.clone(), target, emoji });
        self.conversation_dirty = true;
        self.schedule_save(cx);
        cx.notify();
    }

    fn ask_delete(&mut self, _chat: &Jid, id: &MessageId, _window: &mut Window, cx: &mut Context<Self>) {
        *self.reaction_picker.borrow_mut() = Some(Picker { id: id.clone(), mode: PickerMode::Delete });
        cx.notify();
    }

    /// Deletes a message here (and on your phone) or, for your own recent
    /// messages, for everyone.
    fn delete_message(&mut self, chat: &Jid, id: &MessageId, everyone: bool, cx: &mut Context<Self>) {
        self.reaction_picker.borrow_mut().take();
        let Some(m) = self.store.message(chat, id).cloned() else { return };
        // Not yet on the server: nothing to tell anyone, just drop it.
        let sent = !m.id.as_str().starts_with("local-");
        if everyone && sent {
            self.store.mark_deleted(chat, id);
            self.wa.send(WaCommand::DeleteForEveryone { chat: chat.clone(), id: id.clone() });
        } else {
            if let Some(file) = m.media.as_ref().and_then(|media| media.file.clone()).filter(|_| !m.from_me) {
                let _ = std::fs::remove_file(file);
            }
            self.store.remove_message(chat, id);
            if sent {
                self.wa.send(WaCommand::DeleteForMe {
                    chat: chat.clone(),
                    id: id.clone(),
                    from_me: m.from_me,
                    sender_jid: m.sender_jid.clone(),
                    timestamp: m.timestamp,
                });
            }
        }
        self.conversation_dirty = true;
        self.chat_rows_dirty = true;
        self.schedule_save(cx);
        cx.notify();
    }

    fn toggle_reaction_picker(&mut self, _chat: &Jid, id: &MessageId, _window: &mut Window, cx: &mut Context<Self>) {
        let mut picker = self.reaction_picker.borrow_mut();
        *picker = if picker.as_ref().is_some_and(|p| &p.id == id) {
            None
        } else {
            Some(Picker { id: id.clone(), mode: PickerMode::Quick })
        };
        cx.notify();
    }

    fn set_picker_mode(&mut self, mode: PickerMode, cx: &mut Context<Self>) {
        if let Some(p) = self.reaction_picker.borrow_mut().as_mut() {
            p.mode = mode;
        }
        cx.notify();
    }

    fn toggle_quick_reaction(&mut self, emoji: &str, cx: &mut Context<Self>) {
        if !self.store.toggle_quick_reaction(emoji) {
            self.show_notice(format!("The quick bar holds 1 to {} emoji", crate::emoji::MAX_QUICK), cx);
        }
        self.schedule_save(cx);
        cx.notify();
    }

    fn close_reaction_picker(&mut self, cx: &mut Context<Self>) {
        let had_picker = self.reaction_picker.borrow_mut().take().is_some();
        if std::mem::take(&mut self.composer_emoji) {
            self.composer_emoji_closed = Some(Instant::now());
            cx.notify();
        } else if had_picker {
            cx.notify();
        }
    }

    fn toggle_composer_emoji(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reaction_picker.borrow_mut().take();
        // The mouse-down outside the grid already closed it: that was this click.
        let just_closed = self.composer_emoji_closed.take().is_some_and(|t| t.elapsed() < Duration::from_millis(300));
        self.composer_emoji = !self.composer_emoji && !just_closed;
        if self.composer_emoji {
            self.fetch_saved_stickers(cx);
        }
        window.focus(&self.composer.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    /// Scrolls the conversation to a quoted message, if it's loaded.
    fn jump_to_message(&mut self, id: &MessageId, cx: &mut Context<Self>) {
        if let Some(view) = &self.conversation
            && let Some(ix) = view.rows.iter().position(|r| matches!(r, MessageRow::Bubble { id: rid, .. } if rid == id))
        {
            view.list.scroll_to_reveal_item(ix);
            cx.notify();
        }
    }

    /// Opens the file picker and sends what's chosen.
    fn pick_files(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Send".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                let _ = this.update_in(cx, |this, window, cx| this.send_files(paths, window, cx));
            }
        })
        .detach();
    }

    /// Sends files to the open chat. Text in the composer becomes the caption
    /// of the first one.
    fn send_files(&mut self, paths: Vec<std::path::PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(jid) = self.selected.clone() else { return };
        let mut caption = Some(fields::area_value_trimmed(&self.composer, cx)).filter(|c| !c.is_empty());
        let mut quote = self.replying.take().filter(|r| r.chat == jid).map(|r| r.target);
        for path in paths.into_iter().filter(|p| p.is_file()) {
            self.next_local_id += 1;
            let local_id = MessageId::new(format!("local-{}-{}", data::now(), self.next_local_id));
            let kind = data::kind_for_path(&path);
            let (width, height) = match kind {
                MediaKind::Image => image::image_dimensions(&path).map(|(w, h)| (Some(w), Some(h))).unwrap_or((None, None)),
                _ => (None, None),
            };
            let file_name = path.file_name().and_then(|n| n.to_str()).map(str::to_string);
            let label = match kind {
                MediaKind::Image => "Photo".to_string(),
                MediaKind::Video => "Video".to_string(),
                _ => file_name.clone().unwrap_or_else(|| "Document".into()),
            };
            let this_caption = caption.take();
            let this_quote = quote.take();
            self.store.add_local(
                &jid,
                Message {
                    id: local_id.clone(),
                    text: this_caption.clone().unwrap_or(label),
                    timestamp: data::now(),
                    from_me: true,
                    delivery: Delivery::Pending,
                    sender_name: None,
                    sender_jid: None,
                    media: Some(Media {
                        kind,
                        mimetype: Some(data::mime_for_path(&path)),
                        file_name,
                        file_length: std::fs::metadata(&path).ok().map(|m| m.len()),
                        seconds: None,
                        width,
                        height,
                        caption: this_caption.clone(),
                        latitude: None,
                        longitude: None,
                        thumbnail: None,
                        // Show our own copy; nothing to download.
                        file: Some(path.clone()),
                        source: None,
                        unavailable: false,
                    }),
                    quote: this_quote.as_ref().map(|q| Quote {
                        id: q.id.clone(),
                        sender_jid: q.sender_jid.clone(),
                        text: q.text.clone(),
                    }),
                    reactions: Vec::new(),
                    link: None,
                    deleted: false,
                    edited: false,
                },
            );
            self.wa.send(WaCommand::SendMedia {
                chat: jid.clone(),
                local_id,
                path,
                caption: this_caption,
                quote: this_quote,
            });
        }
        self.stop_composing();
        fields::clear_area(&self.composer, window, cx);
        self.chat_rows_dirty = true;
        self.conversation_dirty = true;
        self.jump_to_latest = true;
        self.schedule_save(cx);
        cx.notify();
    }

    /// Stickers are tiny: fetch the ones the Stickers tab shows so the grid
    /// fills in (most arrived without a file of their own).
    fn fetch_saved_stickers(&mut self, cx: &mut Context<Self>) {
        let kind = match self.composer_tab {
            ComposerTab::Stickers => MediaKind::Sticker,
            ComposerTab::Gifs => MediaKind::Gif,
            ComposerTab::Emoji => return,
        };
        // A few at a time: a burst of downloads trips WhatsApp's rate limit.
        let mut budget = 24;
        for (chat, id, media) in self.store.saved_media(kind) {
            match media.file.as_ref().filter(|f| f.exists()) {
                None if !media.unavailable && budget > 0 => {
                    if !self.downloading.contains(&(chat.clone(), id.clone())) {
                        budget -= 1;
                    }
                    self.start_download(&chat, &id, &media);
                }
                // Downloaded GIF with no preview: grab its first frame.
                Some(file) if kind == MediaKind::Gif && media.thumbnail.is_none() => {
                    self.make_video_preview(chat, id, file.clone(), cx);
                }
                _ => {}
            }
        }
    }

    /// Saves a video's first frame as its preview image (in the background).
    fn make_video_preview(&mut self, chat: Jid, id: MessageId, file: std::path::PathBuf, cx: &mut Context<Self>) {
        if !self.previews_requested.insert((chat.clone(), id.clone())) {
            return;
        }
        let dest = data::media_dir("thumbs", &chat).join(format!("{}-frame.jpg", data::file_stem(&id)));
        cx.spawn(async move |this, cx| {
            let made = cx
                .background_executor()
                .spawn(async move {
                    let jpeg = crate::video::first_frame_jpeg(&file)?;
                    std::fs::write(&dest, jpeg).ok()?;
                    Some(dest)
                })
                .await;
            if let Some(path) = made {
                let _ = this.update(cx, |this, cx| {
                    if let Some(media) = this.store.media_mut(&chat, &id) {
                        media.thumbnail = Some(path);
                    }
                    this.conversation_dirty = true;
                    this.schedule_save(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Sends a GIF or sticker from the picker to the open chat.
    fn send_saved(&mut self, media: Media, cx: &mut Context<Self>) {
        let Some(jid) = self.selected.clone() else { return };
        self.next_local_id += 1;
        let local_id = MessageId::new(format!("local-{}-{}", data::now(), self.next_local_id));
        let label = if media.kind == MediaKind::Sticker { "Sticker" } else { "GIF" };
        let mut echo = media.clone();
        echo.caption = None;
        echo.unavailable = false;
        self.store.add_local(
            &jid,
            Message {
                id: local_id.clone(),
                text: label.to_string(),
                timestamp: data::now(),
                from_me: true,
                delivery: Delivery::Pending,
                sender_name: None,
                sender_jid: None,
                media: Some(echo),
                quote: None,
                reactions: Vec::new(),
                link: None,
                deleted: false,
                edited: false,
            },
        );
        self.wa.send(WaCommand::SendSaved { chat: jid, local_id, media });
        self.composer_emoji = false;
        self.chat_rows_dirty = true;
        self.conversation_dirty = true;
        self.jump_to_latest = true;
        self.schedule_save(cx);
        cx.notify();
    }

    fn send_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(jid) = self.selected.clone() else { return };
        let text = fields::area_value_trimmed(&self.composer, cx);
        if text.is_empty() {
            return;
        }
        self.next_local_id += 1;
        let local_id = MessageId::new(format!("local-{}-{}", data::now(), self.next_local_id));
        let quote = self.replying.take().filter(|r| r.chat == jid).map(|r| r.target);
        self.store.add_local(
            &jid,
            Message {
                id: local_id.clone(),
                text: text.clone(),
                timestamp: data::now(),
                from_me: true,
                delivery: Delivery::Pending,
                sender_name: None,
                sender_jid: None,
                media: None,
                link: None,
                quote: quote.as_ref().map(|q| Quote {
                    id: q.id.clone(),
                    sender_jid: q.sender_jid.clone(),
                    text: q.text.clone(),
                }),
                reactions: Vec::new(),
                deleted: false,
                edited: false,
            },
        );
        self.wa.send(WaCommand::Send { chat: jid, local_id, text, quote });
        self.stop_composing();
        fields::clear_area(&self.composer, window, cx);
        self.chat_rows_dirty = true;
        self.conversation_dirty = true;
        self.jump_to_latest = true;
        self.schedule_save(cx);
        cx.notify();
    }

    // ----------------------------------------------------------- onboarding

    fn render_onboarding(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (step, body): (usize, AnyElement) = match &self.link {
            Link::Syncing(sync) => (2, self.render_sync_step(sync, cx).into_any_element()),
            _ => (1, self.render_qr_step().into_any_element()),
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .items_center()
            .justify_center()
            .gap_6()
            .bg(theme::panel_header_bg())
            .child(stepper(step))
            .child(
                div()
                    .w(px(860.))
                    .min_h(px(420.))
                    .flex()
                    .items_center()
                    .p(px(48.))
                    .rounded_xl()
                    .bg(theme::surface())
                    .shadow_md()
                    .child(body),
            )
            .child(
                div()
                    .max_w(px(620.))
                    .text_xs()
                    .text_center()
                    .text_color(theme::text_secondary())
                    .child(
                        "WPUI is an unofficial client. Linking it may break WhatsApp's terms \
                         of service, and accounts that use unofficial clients can be banned.",
                    ),
            )
    }

    fn render_qr_step(&self) -> impl IntoElement {
        let qr: AnyElement = match &self.link {
            Link::Qr { modules, width } => {
                // Fit the code in ~300px whatever its version (module count).
                let cell = px((300. / *width as f32).floor().max(3.));
                div()
                    .flex_none()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme::divider())
                    .bg(theme::surface())
                    .children(modules.chunks(*width).map(|row| {
                        div().flex().children(row.iter().map(|dark| {
                            div().size(cell).when(*dark, |el| el.bg(theme::text_primary()))
                        }))
                    }))
                    .into_any_element()
            }
            _ => div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(300.))
                .rounded_lg()
                .bg(theme::panel_header_bg())
                .text_sm()
                .text_color(theme::text_secondary())
                .child("Generating QR code…")
                .into_any_element(),
        };

        let instruction = |n: &'static str, text: &'static str| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .text_color(theme::text_primary())
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(24.))
                        .rounded_full()
                        .bg(theme::panel_header_bg())
                        .text_xs()
                        .text_color(theme::text_secondary())
                        .child(n),
                )
                .child(text)
        };

        div()
            .flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(48.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap_4()
                    .child(
                        div()
                            .text_size(px(28.))
                            .text_color(theme::text_primary())
                            .child("Link WPUI to your WhatsApp"),
                    )
                    .child(instruction("1", "Open WhatsApp on your phone"))
                    .child(instruction("2", "Go to Settings → Linked devices"))
                    .child(instruction("3", "Tap Link a device"))
                    .child(instruction("4", "Point your phone at this QR code"))
                    .child(
                        div()
                            .pt_2()
                            .max_w(px(360.))
                            .text_sm()
                            .text_color(theme::text_secondary())
                            .child(
                                "Your recent chats are copied to this computer once, right \
                                 after linking. The code refreshes on its own.",
                            ),
                    ),
            )
            .child(qr)
    }

    fn render_sync_step(&self, sync: &SyncProgress, cx: &mut Context<Self>) -> impl IntoElement {
        let (chats, messages) = self.store.stats();
        // WhatsApp only sometimes reports progress; otherwise ease towards 90%
        // so the bar shows activity without claiming to be done.
        let fraction = match sync.percent {
            Some(p) => p.min(100) as f32 / 100.,
            None => 0.9 * (1. - (-sync.started.elapsed().as_secs_f32() / 20.).exp()),
        };
        let detail = if sync.last_chunk.is_none() {
            "Waiting for your phone to send your chats…".to_string()
        } else {
            format!(
                "{chats} {} · {messages} {} so far",
                if chats == 1 { "chat" } else { "chats" },
                if messages == 1 { "message" } else { "messages" },
            )
        };

        div()
            .flex()
            .flex_col()
            .w_full()
            .items_center()
            .gap_4()
            .child(
                div()
                    .text_size(px(28.))
                    .text_color(theme::text_primary())
                    .child("Loading your chats"),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme::text_secondary())
                    .child("Keep WhatsApp open on your phone. This usually takes under a minute."),
            )
            .child(
                div()
                    .mt_4()
                    .w(px(420.))
                    .h(px(6.))
                    .rounded_full()
                    .bg(theme::panel_header_bg())
                    .child(
                        div()
                            .h_full()
                            .w(relative(fraction.max(0.02)))
                            .rounded_full()
                            .bg(theme::accent()),
                    ),
            )
            .child(div().text_sm().text_color(theme::text_primary()).child(detail))
            .child(
                div()
                    .id("skip-sync")
                    .mt_4()
                    .px_4()
                    .py_2()
                    .rounded_full()
                    .text_sm()
                    .cursor_pointer()
                    .text_color(theme::accent_dark())
                    .hover(|s| s.bg(theme::panel_header_bg()))
                    .child("Open chats now")
                    .on_click(cx.listener(|this, _, _, cx| this.finish_sync(cx))),
            )
    }

    // -------------------------------------------------------------- sidebar

    fn render_sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.chat_rows.clone();
        let total_unread = self.store.total_unread();
        let status: Option<(&str, Rgba)> = match self.connection {
            Connection::Online => None,
            Connection::Connecting => Some(("Connecting…", theme::text_secondary())),
            Connection::Offline => Some(("Offline, reconnecting…", rgb(0xc2410c))),
        };
        let has_any_chat = self.store.has_chats();
        let selected = self.selected.clone();
        let view = cx.entity().downgrade();

        div()
            .flex()
            .flex_col()
            .w(px(380.))
            .h_full()
            .flex_none()
            .bg(theme::sidebar_bg())
            .border_r_1()
            .border_color(theme::divider())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(64.))
                    .pl(px(88.)) // room for the macOS traffic lights
                    .pr_4()
                    .child(
                        div()
                            .text_size(px(22.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme::text_primary())
                            .child("Chats"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .when(total_unread > 0, |el| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_secondary())
                                        .child(format!("{total_unread} unread")),
                                )
                            })
                            .child(
                                div()
                                    .id("new-chat")
                                    .tooltip(tip("New chat or group"))
                                    .p_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme::search_bg()))
                                    .child(icon(Icon::SquarePen, px(18.)).text_color(theme::text_secondary()))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.set_sidebar(SidebarMode::NewChat, window, cx)
                                    })),
                            )

                    ),
            )
            .when_some(status, |el, (text, color)| {
                el.child(
                    div()
                        .mx_3()
                        .mb_2()
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .bg(theme::search_bg())
                        .text_xs()
                        .text_color(color)
                        .child(text),
                )
            })
            .child(
                div().px_3().pb_2().child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .h(px(36.))
                        .px_3()
                        .rounded_lg()
                        .bg(theme::search_bg())
                        .text_sm()
                        .child(icon(Icon::Search, px(16.)).text_color(theme::text_secondary()))
                        .child(line(&self.search)),
                ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .px_3()
                    .pb_2()
                    .child(self.filter_chip("All", Filter::All, cx))
                    .child(self.filter_chip("Unread", Filter::Unread, cx))
                    .child(self.filter_chip("Groups", Filter::Groups, cx)),
            )
            .child(if rows.is_empty() {
                let hint = if has_any_chat {
                    "No chats found"
                } else {
                    "No chats yet. New messages will appear here as they arrive."
                };
                div()
                    .flex_1()
                    .p_6()
                    .text_sm()
                    .text_center()
                    .text_color(theme::text_secondary())
                    .child(hint)
                    .into_any_element()
            } else {
                // Only the rows in view are built; every row is the same height.
                uniform_list("chat-list", rows.len(), move |range, _, _| {
                    range
                        .map(|ix| {
                            let row = &rows[ix];
                            let is_selected = selected.as_ref() == Some(&row.jid);
                            chat_row(row, is_selected, view.clone())
                        })
                        .collect()
                })
                .flex_1()
                .track_scroll(&self.chat_list_scroll)
                .into_any_element()
            })
            .child(self.render_account_footer(cx))
    }

    /// Bottom of the sidebar: who's signed in, and log out.
    fn render_account_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // Just "You": the number and full name stay off screen.
        let (name, _phone, picture) = self.store.profile();
        let initials: String = name
            .unwrap_or_else(|| "You".into())
            .split_whitespace()
            .filter_map(|w| w.chars().find(|c| c.is_alphanumeric()))
            .take(2)
            .collect::<String>()
            .to_uppercase();
        let confirming = self.confirm_logout;
        let gear = div()
            .id("open-settings")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(34.))
            .rounded_full()
            .cursor_pointer()
            .when(self.settings_open, |el| el.bg(theme::divider()))
            .hover(|s| s.bg(theme::divider()))
            .tooltip(tip_key("Settings", "⌘,"))
            .child(icon(Icon::Settings, px(18.)).text_color(if self.settings_open {
                theme::accent_dark()
            } else {
                theme::text_secondary()
            }))
            .on_click(cx.listener(|this, _, window, cx| this.open_settings(&OpenSettings, window, cx)));
        // A grey card inset from the edges, lifted by a soft upward shadow,
        // so it reads as its own area rather than one more chat row.
        let card = div()
            .flex()
            .items_center()
            .gap_3()
            .h(px(60.))
            .px_3()
            .rounded_xl()
            .bg(theme::panel_header_bg())
            .border_1()
            .border_color(theme::divider())
            .child(avatar_from(initials.into(), theme::accent(), picture, 38.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().text_sm().font_weight(FontWeight::MEDIUM).child("You")),
            )
            .child(gear)
            .child(
                div()
                    .id("logout")
                    .when(confirming, |el| {
                        el.tooltip(tip_detail("Click again to log out", "WPUI will stop receiving your messages."))
                    })
                    .when(!confirming, |el| {
                        el.tooltip(tip_detail("Log out", "Unlinks WPUI from your WhatsApp. You can link again any time."))
                    })
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(34.))
                    .rounded_full()
                    .cursor_pointer()
                    .when(confirming, |el| el.bg(theme::danger_soft()))
                    .when(!confirming, |el| el.hover(|s| s.bg(theme::divider())))
                    .child(icon(Icon::LogOut, px(17.)).text_color(if confirming { theme::danger() } else { theme::text_secondary() }))
                    .on_click(cx.listener(|this, _, _, cx| this.logout(cx))),
            );
        div()
            .flex_none()
            .p_2()
            .bg(theme::sidebar_bg())
            .shadow(vec![gpui::BoxShadow {
                color: gpui::hsla(0., 0., 0., 0.06),
                offset: gpui::point(px(0.), px(-4.)),
                blur_radius: px(12.),
                spread_radius: px(0.),
                inset: false,
            }])
            .child(card)
    }

    fn filter_chip(&self, label: &'static str, filter: Filter, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.filter == filter;
        div()
            .id(label)
            .px_3()
            .py(px(4.))
            .rounded_full()
            .text_sm()
            .cursor_pointer()
            .when(active, |el| el.bg(theme::accent_soft()).text_color(theme::accent_dark()))
            .when(!active, |el| {
                el.bg(theme::search_bg())
                    .text_color(theme::text_secondary())
                    .hover(|s| s.bg(theme::divider()))
            })
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.filter = filter;
                this.chat_rows_dirty = true;
                this.chat_list_scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
                cx.notify();
            }))
    }

    // --------------------------------------------------------- conversation

    fn render_conversation(&self, chat: &Chat, cx: &mut Context<Self>) -> impl IntoElement {
        let typing = self.store.typing_label(chat);
        let status: SharedString = if chat.is_group() {
            "Group".into()
        } else if let Some(phone) = chat.jid.phone() {
            phone.into()
        } else {
            SharedString::default()
        };
        let can_send = !fields::area_value_trimmed(&self.composer, cx).is_empty();
        let messages: AnyElement = match &self.conversation {
            Some(conversation) => {
                let rows = conversation.rows.clone();
                let chat_jid = conversation.jid.clone();
                let view = cx.entity().downgrade();
                let picker = self.reaction_picker.clone();
                let quick: Rc<Vec<SharedString>> =
                    Rc::new(self.store.quick_reactions().into_iter().map(SharedString::from).collect());
                // Only rows near the viewport are built and measured.
                let gifs = self.gif_players.clone();
                list(conversation.list.clone(), move |ix, window, _| {
                    let open = picker.borrow().clone();
                    message_row(&rows[ix], &chat_jid, &view, open.as_ref(), &quick, &gifs, window)
                })
                    .size_full()
                    .into_any_element()
            }
            None => div().into_any_element(),
        };

        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .h_full()
            .min_w_0()
            .child(self.render_wallpaper())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .h(px(64.))
                    .px_4()
                    .flex_none()
                    .bg(theme::panel_header_bg())
                    .border_b_1()
                    .border_color(theme::divider())
                    .id("chat-header")
                    .when(chat.is_group(), |el| {
                        el.cursor_pointer()
                            .tooltip(tip("Group info"))
                            .on_click(cx.listener(|this, _, _, cx| this.open_group_panel(cx)))
                    })
                    .child(avatar(chat, 40.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_color(theme::text_primary())
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(chat.display_name()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .truncate()
                                    .text_color(theme::text_secondary())
                                    .child(status),
                            ),
                    )
                    .child(
                        div()
                            .id("links-button")
                            .tooltip(tip("Links shared in this chat"))
                            .p(px(7.))
                            .rounded_full()
                            .cursor_pointer()
                            .when(self.links_panel, |el| el.bg(theme::divider()))
                            .hover(|s| s.bg(theme::divider()))
                            .child(icon(Icon::Link, px(18.)).text_color(theme::text_secondary()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_links_panel(cx);
                            })),
                    ),
            )
            .child(
                div()
                    .id("drop-zone")
                    .flex_1()
                    .min_h_0()
                    .drag_over::<gpui::ExternalPaths>(|style, _, _, _| style.bg(theme::accent_soft()))
                    .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                        this.send_files(paths.paths().to_vec(), window, cx);
                    }))
                    .relative()
                    .flex()
                    .flex_col()
                    .child(div().flex_1().min_h_0().child(messages))
                    .children(typing.map(typing_bubble))
                    .children(self.render_emoji_grid(cx)),
            )
            .child(self.render_composer(&chat.jid, can_send, cx))
    }

    /// The chat background, under both the messages and the message box
    /// (everything below the 64px header).
    fn render_wallpaper(&self) -> impl IntoElement {
        let image = self.settings.wallpaper_image.clone().filter(|p| p.exists());
        div()
            .absolute()
            .top(px(64.))
            .bottom_0()
            .left_0()
            .right_0()
            .bg(theme::wallpaper())
            .when_some(image, |el, path| {
                el.child(img(path).size_full().object_fit(ObjectFit::Cover))
                    // Darken pictures in dark mode so bubbles stay readable.
                    .when(theme::is_dark(), |el| {
                        el.child(div().absolute().inset_0().bg(rgba(0x0000_0080)))
                    })
            })
    }

    /// The message box: a floating white card on the chat background, with
    /// the reply preview inside it, emoji on the left, attach on the right,
    /// and a round send button beside it.
    fn render_composer(&self, chat: &Jid, can_send: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let reply = self.replying.as_ref().filter(|r| &r.chat == chat);
        let field_button = |id: &'static str, glyph: Icon, active: bool| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(36.))
                .rounded_full()
                .cursor_pointer()
                .when(active, |el| el.bg(theme::search_bg()))
                .hover(|s| s.bg(theme::search_bg()))
                .child(icon(glyph, px(21.)).text_color(if active {
                    theme::accent_dark()
                } else {
                    theme::text_secondary()
                }))
        };

        let card = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .bg(theme::surface())
            .rounded(px(24.))
            .shadow_md()
            .when_some(reply, |el, reply| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .pl(px(8.))
                        .pr(px(6.))
                        .pt(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(quote_block(reply.name.clone(), reply.color, reply.target.text.clone().into(), false)),
                        )
                        .child(
                            div()
                                .id("cancel-reply")
                                .tooltip(tip_key("Cancel reply", "Esc"))
                                .p_1()
                                .rounded_full()
                                .cursor_pointer()
                                .hover(|s| s.bg(theme::search_bg()))
                                .child(icon(Icon::X, px(16.)).text_color(theme::text_secondary()))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.replying = None;
                                    cx.notify();
                                })),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .h(px(48.))
                    .px(px(6.))
                    .child(
                        field_button("composer-emoji", Icon::Smile, self.composer_emoji)
                            .tooltip(tip("Emoji"))
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_composer_emoji(window, cx))),
                    )
                    .child(div().flex().items_center().flex_1().min_w_0().px_1().child(area(&self.composer)))
                    .child(field_button("attach", Icon::Paperclip, false)
                            .tooltip(tip("Attach photos, videos or files")).on_click(cx.listener(|this, _, _, cx| this.pick_files(cx)))),
            );

        let send = div()
            .id("send")
            .tooltip(tip_key("Send", "⏎"))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(48.))
            .rounded_full()
            .shadow_md()
            .when(can_send, |el| el.bg(theme::accent()).cursor_pointer().hover(|s| s.bg(theme::accent_dark())))
            .when(!can_send, |el| el.bg(theme::disabled()))
            .child(icon(Icon::Send, px(21.)).text_color(rgb(0xffffff)))
            .on_click(cx.listener(|this, _, window, cx| this.send_message(window, cx)));

        // Sits on the chat wallpaper so the card reads as floating over it.
        div()
            .flex()
            .items_end()
            .gap_2()
            .flex_none()
            .px(px(16.))
            .pt(px(4.))
            .pb(px(14.))
            .child(card)
            .child(send)
    }

    /// Your GIFs or stickers, gathered from every chat, as a tappable grid.
    fn render_saved_media_grid(&self, cx: &mut Context<Self>) -> AnyElement {
        let kind = if self.composer_tab == ComposerTab::Gifs { MediaKind::Gif } else { MediaKind::Sticker };
        let items = self.store.saved_media(kind);
        if items.is_empty() {
            return div()
                .h(px(300.))
                .flex()
                .items_center()
                .justify_center()
                .px_6()
                .text_sm()
                .text_center()
                .text_color(theme::text_secondary())
                .child(if kind == MediaKind::Gif {
                    "No GIFs yet. GIFs sent or received in your chats show up here."
                } else {
                    "No stickers yet. Stickers sent or received in your chats show up here."
                })
                .into_any_element();
        }
        let is_sticker = kind == MediaKind::Sticker;
        div()
            .id("saved-media")
            .h(px(300.))
            .p_2()
            .overflow_y_scroll()
            .child(div().flex().flex_wrap().gap_2().children(items.into_iter().enumerate().map(|(i, (_, _, media))| {
                // Stickers show their own file (animated WebP); GIFs are videos,
                // so they show their still preview with a GIF badge.
                let preview = if is_sticker {
                    media.file.clone().filter(|f| f.exists()).or(media.thumbnail.clone())
                } else {
                    media.thumbnail.clone()
                };
                let tile = div()
                    .id(("saved", i))
                    .relative()
                    .size(px(100.))
                    .rounded_md()
                    .overflow_hidden()
                    .cursor_pointer()
                    .when(!is_sticker, |el| el.bg(theme::overlay_soft()))
                    .hover(|s| s.bg(theme::overlay_hover()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when_some(preview.clone(), |el, path| {
                        el.child(
                            img(path)
                                .size_full()
                                .object_fit(if is_sticker { ObjectFit::Contain } else { ObjectFit::Cover })
                                .id(SharedString::from(format!("saved-img-{i}"))),
                        )
                    })
                    // No picture yet (GIFs without a preview, stickers still
                    // downloading): an icon rather than an empty box.
                    .when(preview.is_none(), |el| {
                        el.bg(theme::overlay_soft()).child(
                            icon(if is_sticker { Icon::Sticker } else { Icon::Video }, px(26.))
                                .text_color(theme::text_secondary()),
                        )
                    })
                    .when(!is_sticker, |el| {
                        el.child(
                            div()
                                .absolute()
                                .bottom(px(4.))
                                .left(px(4.))
                                .px(px(4.))
                                .rounded(px(3.))
                                .bg(rgba(0x0000_0099))
                                .text_size(px(10.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(0xffffff))
                                .child("GIF"),
                        )
                    })
                    .tooltip(tip(if is_sticker { "Send sticker" } else { "Send GIF" }));
                tile.on_click(cx.listener(move |this, _, _, cx| this.send_saved(media.clone(), cx)))
            })))
            .into_any_element()
    }

    /// The full emoji grid: for typing (docked bottom-left, by the message
    /// box) or for reacting (bottom-right).
    fn render_emoji_grid(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let chat = self.selected.clone()?;
        let picker = self.reaction_picker.borrow().clone();
        let typing = self.composer_emoji;
        let picker = match picker {
            Some(p) if matches!(p.mode, PickerMode::All | PickerMode::Customize) => Some(p),
            _ if typing => None,
            _ => return None,
        };
        let customizing = picker.as_ref().is_some_and(|p| p.mode == PickerMode::Customize);
        let quick: Vec<SharedString> = self.store.quick_reactions().into_iter().map(SharedString::from).collect();
        // The message being reacted to; none while picking emoji to type.
        let target: Option<MessageId> = picker.map(|p| p.id);
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme::divider())
            .when(typing, |el| {
                let tab = self.composer_tab;
                let tab_button = |t: ComposerTab, label: &'static str| {
                    div()
                        .id(SharedString::from(format!("ctab-{label}")))
                        .px_2()
                        .py(px(3.))
                        .rounded_md()
                        .text_sm()
                        .cursor_pointer()
                        .when(tab == t, |el| el.bg(theme::overlay_hover()).text_color(theme::text_primary()))
                        .when(tab != t, |el| el.text_color(theme::text_secondary()).hover(|s| s.bg(theme::overlay_soft())))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.composer_tab = t;
                            this.fetch_saved_stickers(cx);
                            cx.notify();
                        }))
                };
                el.child(
                    div()
                        .flex()
                        .gap_1()
                        .child(tab_button(ComposerTab::Emoji, "Emoji"))
                        .child(tab_button(ComposerTab::Gifs, "GIFs"))
                        .child(tab_button(ComposerTab::Stickers, "Stickers")),
                )
            })
            .child(div().flex_1().text_sm().font_weight(FontWeight::MEDIUM).child(if typing {
                String::new()
            } else if customizing {
                format!("Pick your quick reactions ({}/{})", quick.len(), crate::emoji::MAX_QUICK)
            } else {
                "React with any emoji".to_string()
            }))
            .when(!typing, |el| el.child(
                div()
                    .id("grid-customize")
                    .px_2()
                    .py(px(2.))
                    .rounded_md()
                    .text_xs()
                    .cursor_pointer()
                    .when(customizing, |el| el.bg(theme::accent()).text_color(rgb(0xffffff)))
                    .when(!customizing, |el| {
                        el.bg(theme::search_bg()).text_color(theme::text_secondary()).hover(|s| s.bg(theme::divider()))
                    })
                    .child(if customizing { "Done" } else { "Customize" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_picker_mode(if customizing { PickerMode::All } else { PickerMode::Customize }, cx)
                    })),
            ))
            .child(
                div()
                    .id("grid-close")
                    .tooltip(tip("Close"))
                    .p_1()
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::search_bg()))
                    .child(icon(Icon::X, px(16.)).text_color(theme::text_secondary()))
                    .on_click(cx.listener(|this, _, _, cx| this.close_reaction_picker(cx))),
            );
        let sections = crate::emoji::categories().iter().map(|(name, emojis)| {
            div()
                .flex()
                .flex_col()
                .child(div().px_1().pt_2().pb_1().text_xs().text_color(theme::text_secondary()).child(*name))
                .child(div().flex().flex_wrap().children(emojis.iter().map(|emoji| {
                    let e = SharedString::from(*emoji);
                    let chosen = customizing && quick.contains(&e);
                    let (chat, target) = (chat.clone(), target.clone());
                    div()
                        .id(SharedString::from(format!("g-{emoji}")))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(36.))
                        .rounded_md()
                        .cursor_pointer()
                        .text_size(px(20.))
                        .hover(|s| s.bg(theme::search_bg()))
                        .when(chosen, |el| el.bg(theme::accent_soft()).border_1().border_color(theme::accent()))
                        .child(*emoji)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if typing {
                                // Stays open so several can be added.
                                fields::insert_area(&this.composer, &e, window, cx);
                                window.focus(&this.composer.read(cx).focus_handle(cx), cx);
                            } else if customizing {
                                this.toggle_quick_reaction(&e, cx);
                            } else if let Some(id) = &target {
                                this.react(&chat, id, &e, cx);
                            }
                        }))
                })))
        });
        Some(
            div()
                .absolute()
                .when(typing, |el| el.left_4())
                .when(!typing, |el| el.right_4())
                .bottom_4()
                .w(px(340.))
                .flex()
                .flex_col()
                .rounded_lg()
                .bg(theme::surface())
                .shadow_lg()
                .border_1()
                .border_color(theme::divider())
                .occlude()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_reaction_picker(cx)))
                .child(header)
                .child(if typing && self.composer_tab != ComposerTab::Emoji {
                    self.render_saved_media_grid(cx)
                } else {
                    div().id("emoji-grid").h(px(300.)).px_2().pb_2().overflow_y_scroll().children(sections).into_any_element()
                })
                .into_any_element(),
        )
    }

    fn render_empty_state(&self) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .h_full()
            .items_center()
            .justify_center()
            .gap_3()
            .bg(theme::panel_header_bg())
            .border_b(px(6.))
            .border_color(theme::accent())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(96.))
                    .rounded_full()
                    .bg(theme::accent())
                    .child(icon(Icon::MessageCircle, px(44.)).text_color(rgb(0xffffff))),
            )
            .child(
                div()
                    .text_size(px(28.))
                    .text_color(theme::text_primary())
                    .child("WPUI for Desktop"),
            )
            .child(
                div()
                    .max_w(px(420.))
                    .text_sm()
                    .text_center()
                    .text_color(theme::text_secondary())
                    .child("Pick a conversation on the left to start messaging."),
            )
    }
}

impl Focusable for Wpui {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Wpui {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let system_dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let pack = self.settings.resolved_theme(system_dark);
        theme::apply(pack, self.settings.wallpaper);
        // Keep gpui-component Input/Switch/Textarea on the same light/dark
        // family so their foreground isn't dark-on-dark (or light-on-light).
        {
            use gpui_kit::component::theme::{ActiveTheme, Theme, ThemeMode};
            let want_dark = pack.kind == theme::ThemeKind::Dark;
            if cx.theme().mode.is_dark() != want_dark {
                Theme::change(
                    if want_dark { ThemeMode::Dark } else { ThemeMode::Light },
                    Some(window),
                    cx,
                );
            }
            // Placeholder text and text selection follow the WPUI theme.
            // Only write on change: updating the global re-renders windows.
            let placeholder: gpui::Hsla = theme::placeholder().into();
            let selection: gpui::Hsla = theme::selection().into();
            if cx.theme().muted_foreground != placeholder || cx.theme().selection != selection {
                let component = Theme::global_mut(cx);
                component.muted_foreground = placeholder;
                component.selection = selection;
            }
        }
        window.set_rem_size(px(self.settings.text_size.rem()));
        self.refresh_chat_rows(cx);
        self.refresh_conversation();

        let root = div()
            .flex()
            .size_full()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::open_palette))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(|this, _: &Escape, _, cx| {
                if this.replying.is_some() || this.composer_emoji {
                    this.replying = None;
                    this.composer_emoji = false;
                    cx.notify();
                }
            }))
            .font_family(".SystemUIFont")
            .text_color(theme::text_primary())
            .bg(theme::sidebar_bg());

        if !matches!(self.link, Link::Linked) {
            return root.child(self.render_onboarding(cx));
        }

        let main: AnyElement = match self.selected.as_ref().and_then(|jid| self.store.get(jid)) {
            Some(chat) => self.render_conversation(chat, cx).into_any_element(),
            None => self.render_empty_state().into_any_element(),
        };
        let settings = self.settings_open.then(|| self.render_settings(cx));
        let sidebar: AnyElement = if self.sidebar_mode == SidebarMode::Chats {
            self.render_sidebar(cx).into_any_element()
        } else {
            self.render_picker(cx)
        };
        let panel = self
            .group_panel
            .as_ref()
            .map(|p| self.render_group_panel(p, cx))
            .or_else(|| self.render_links_panel(cx));
        let viewer = self.render_viewer(window, cx);
        root.relative()
            .child(sidebar)
            .child(main)
            .children(panel)
            .children(viewer)
            .children(settings)
            .children(self.render_palette(cx))
            .children(self.render_notice())
    }
}

// ------------------------------------------------------------------ helpers

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().to_string()
}

/// A chat's placeholder-avatar colour, stable per chat id.
fn chat_color(chat: &Chat) -> Rgba {
    const PALETTE: [u32; 10] = [
        0x25a18e, 0x7c3aed, 0xe76f51, 0x2a9d8f, 0xd97706, 0x0ea5e9, 0xdb2777, 0x475569,
        0x65a30d, 0xc2410c,
    ];
    let hash = chat.jid.as_str().bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
    rgb(PALETTE[hash as usize % PALETTE.len()])
}

fn avatar(chat: &Chat, size: f32) -> AnyElement {
    avatar_from(chat.initials().into(), chat_color(chat), chat.avatar.clone(), size)
}

fn avatar_from(initials: SharedString, color: Rgba, path: Option<PathBuf>, size: f32) -> AnyElement {
    match path {
        Some(path) => photo(path, size, move || initials_avatar(&initials, color, size)),
        None => initials_avatar(&initials, color, size),
    }
}

fn photo(path: PathBuf, size: f32, fallback: impl Fn() -> AnyElement + 'static) -> AnyElement {
    let fallback = std::rc::Rc::new(fallback);
    let loading = fallback.clone();
    img(path)
        .flex_none()
        .size(px(size))
        .rounded_full()
        .object_fit(ObjectFit::Cover)
        .with_fallback(move || fallback())
        .with_loading(move || loading())
        .into_any_element()
}

fn initials_avatar(initials: &str, color: Rgba, size: f32) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded_full()
        .bg(color)
        .text_size(px(size * 0.38))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(0xffffff))
        .child(initials.to_string())
        .into_any_element()
}

/// Delivery state as WhatsApp shows it: clock, one tick, two ticks, two blue ticks.
fn ticks(delivery: Delivery, on_image: bool, size: f32) -> impl IntoElement {
    let grey = if on_image { rgb(0xffffff) } else { rgb(0x8696a0) };
    let (glyph, color) = match delivery {
        Delivery::Pending => (Icon::Clock, grey),
        Delivery::Sent => (Icon::Check, grey),
        Delivery::Delivered => (Icon::CheckCheck, grey),
        Delivery::Read => (Icon::CheckCheck, theme::tick_read()),
        Delivery::Failed => (Icon::Alert, theme::danger()),
    };
    let size = if matches!(delivery, Delivery::Pending | Delivery::Failed) { size - 3. } else { size };
    icon(glyph, px(size)).text_color(color)
}

/// Time, "edited" and our ticks, small, in a bubble's bottom-right corner.
/// Over a photo or sticker, and on our accent-coloured bubbles, it sits on a
/// dark pill so the time and the read ticks stay readable in every theme.
fn bubble_meta(time: &SharedString, edited: bool, from_me: bool, delivery: Delivery, over_image: bool) -> gpui::Div {
    let color = if from_me || over_image { rgba(0xffffff_cc) } else { theme::text_secondary() };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(3.))
        .text_size(px(10.))
        .line_height(px(12.))
        .text_color(color)
        .when(edited, |el| el.child(div().italic().child("edited")))
        .child(time.clone())
        .when(from_me, |el| el.child(ticks(delivery, true, 14.)))
        .when(over_image || from_me, |el| {
            el.px(px(6.)).py(px(2.)).rounded_full().bg(rgba(if over_image { 0x0000_0073 } else { 0x0000_0040 }))
        })
}

fn open_path(path: impl AsRef<std::ffi::OsStr>) {
    let _ = std::process::Command::new("open").arg(path).spawn();
}

fn date_chip(label: &str) -> impl IntoElement {
    div().flex().justify_center().py_2().child(
        div()
            .px_3()
            .py_1()
            .rounded_md()
            .bg(theme::date_chip())
            .shadow_sm()
            .text_xs()
            .text_color(theme::text_secondary())
            .child(label.to_string()),
    )
}

// ------------------------------------------------------------ cached rows
//
// Rows are plain, pre-formatted data built once per change (names resolved,
// times formatted, previews cut), so scrolling only lays out what's visible
// and never touches the store or the clock.

/// A reply being written: which message, and how to label it.
struct ReplyDraft {
    chat: Jid,
    target: QuoteTarget,
    name: SharedString,
    color: Rgba,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ComposerTab {
    Emoji,
    Gifs,
    Stickers,
}

/// The reaction picker open on a message.
#[derive(Clone, PartialEq)]
struct Picker {
    id: MessageId,
    mode: PickerMode,
}

#[derive(Clone, Copy, PartialEq)]
enum PickerMode {
    /// The quick bar.
    Quick,
    /// The full emoji grid, reacting on click.
    All,
    /// The full grid, choosing what goes in the quick bar.
    Customize,
    /// "Delete this message?" in place of the hover buttons.
    Delete,
}

/// Looping, silent players for GIFs in view: ((chat, id), player).
type GifPlayers = Vec<((Jid, MessageId), VideoPlayer)>;

/// Keeps at most this many GIFs playing; the least recently drawn stop.
const MAX_GIF_PLAYERS: usize = 12;

/// The current frame of an inline GIF, starting its player if needed.
fn gif_frame(
    pool: &Rc<RefCell<GifPlayers>>,
    chat: &Jid,
    id: &MessageId,
    file: &std::path::Path,
    window: &mut Window,
) -> Option<objc2::rc::Retained<objc2_core_video::CVPixelBuffer>> {
    let mut pool = pool.borrow_mut();
    let pos = pool.iter().position(|((c, i), _)| c == chat && i == id);
    let entry = match pos {
        Some(pos) => pool.remove(pos),
        None => ((chat.clone(), id.clone()), VideoPlayer::play(file, true)?),
    };
    pool.insert(0, entry);
    pool.truncate(MAX_GIF_PLAYERS);
    let frame = pool[0].1.frame();
    window.request_animation_frame();
    frame
}

/// An inline video and the message it belongs to.
struct Playing {
    chat: Jid,
    id: MessageId,
    player: VideoPlayer,
}

struct ConversationView {
    jid: Jid,
    rows: Rc<Vec<MessageRow>>,
    list: ListState,
}

struct ChatRow {
    jid: Jid,
    name: SharedString,
    preview: SharedString,
    time: SharedString,
    unread: usize,
    /// Live composing label, when someone is typing in this chat.
    typing: Option<SharedString>,
    last_delivery: Option<Delivery>,
    last_media: Option<MediaKind>,
    initials: SharedString,
    color: Rgba,
    avatar: Option<PathBuf>,
}

impl ChatRow {
    fn new(chat: &Chat, store: &Store) -> Self {
        let last = chat.messages.last();
        let preview = match last {
            Some(m) if m.deleted => {
                if m.from_me { "You deleted this message".into() } else { "This message was deleted".into() }
            }
            Some(m) if chat.is_group() && !m.from_me => match &m.sender_jid {
                Some(jid) => {
                    let sender = store.sender_name(jid, m.sender_name.as_deref());
                    format!("{}: {}", sender.name, first_line(&m.text))
                }
                None => first_line(&m.text),
            },
            Some(m) => first_line(&m.text),
            None => String::new(),
        };
        Self {
            jid: chat.jid.clone(),
            name: chat.display_name().into(),
            preview: preview.into(),
            time: last.map(|m| data::list_time(m.timestamp)).unwrap_or_default().into(),
            unread: chat.unread,
            typing: store.typing_label(chat).map(SharedString::from),
            last_delivery: last.filter(|m| m.from_me).map(|m| m.delivery),
            last_media: last.and_then(|m| m.media.as_ref()).map(|m| m.kind),
            initials: chat.initials().into(),
            color: chat_color(chat),
            avatar: chat.avatar.clone(),
        }
    }
}

// Nearly every row is a `Bubble`, so boxing it would only add an allocation
// per row without saving memory.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, PartialEq)]
enum MessageRow {
    Date(SharedString),
    Bubble {
        id: MessageId,
        text: SharedString,
        time: SharedString,
        from_me: bool,
        delivery: Delivery,
        /// Shown above the first bubble of a run in group chats.
        sender: Option<SenderLabel>,
        quote: Option<QuoteRow>,
        reactions: Vec<ReactionChip>,
        /// URL byte ranges in `text` (or the caption, for media).
        links: Vec<std::ops::Range<usize>>,
        preview: Option<PreviewRow>,
        deleted: bool,
        edited: bool,
        /// Ours and recent enough (WhatsApp allows ~2.5 days) to delete for everyone.
        can_revoke: bool,
        first_in_group: bool,
        /// Last of a run from the same sender: rounds the bubble's bottom corner.
        last_in_group: bool,
        media: Option<MediaRow>,
    },
}

#[derive(Clone, PartialEq)]
struct QuoteRow {
    id: MessageId,
    name: SharedString,
    color: Rgba,
    text: SharedString,
}

#[derive(Clone, PartialEq)]
struct ReactionChip {
    emoji: SharedString,
    count: usize,
    mine: bool,
    /// Who reacted, for the tooltip.
    who: Vec<String>,
}

/// The quoted-message card: coloured bar, author, first line of the text.
fn quote_block(name: SharedString, color: Rgba, text: SharedString, on_accent: bool) -> gpui::Div {
    let (bg, bar, name_color, text_color) = if on_accent {
        (rgba(0xffffff_26), rgb(0xffffff), rgb(0xffffff), rgba(0xffffff_cc))
    } else {
        (theme::overlay_soft(), color, color, theme::text_secondary())
    };
    div()
        .flex()
        .rounded(px(10.))
        .overflow_hidden()
        .bg(bg)
        .child(div().w(px(4.)).flex_none().bg(bar))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .px_2()
                .py_1()
                .child(div().text_xs().font_weight(FontWeight::MEDIUM).text_color(name_color).child(name))
                .child(div().text_xs().text_color(text_color).line_clamp(2).child(text)),
        )
}

#[derive(Clone, PartialEq)]
struct SenderLabel {
    name: SharedString,
    phone: Option<SharedString>,
    color: Rgba,
    /// Shown beside the first bubble of their run.
    initials: SharedString,
    avatar: Option<PathBuf>,
}

/// Each group member keeps one colour, like on the phone.
/// A stable colour per group member.
fn sender_color(key: &Jid) -> Rgba {
    palette_color(key.as_str())
}

/// Senders we can't identify all share one colour.
fn unknown_sender_color() -> Rgba {
    palette_color("")
}

fn palette_color(key: &str) -> Rgba {
    const PALETTE: [u32; 12] = [
        0x1f7aec, 0xc2410c, 0x7c3aed, 0x0f766e, 0xbe185d, 0xa16207, 0x15803d, 0x4338ca,
        0xb91c1c, 0x0369a1, 0x9333ea, 0x047857,
    ];
    let hash = key.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    rgb(PALETTE[hash as usize % PALETTE.len()])
}

/// Display-ready media: sizes worked out, labels formatted.
#[derive(Clone, PartialEq)]
struct MediaRow {
    kind: MediaKind,
    /// Best image to show right now: the full file if downloaded, else the
    /// embedded thumbnail.
    preview: Option<PathBuf>,
    /// The downloaded video of a GIF, for playing it inline.
    gif_file: Option<PathBuf>,
    downloaded: bool,
    downloading: bool,
    unavailable: bool,
    /// Box size for visual media, fixed up front so rows don't jump as images load.
    width: f32,
    height: f32,
    duration: Option<SharedString>,
    title: Option<SharedString>,
    detail: Option<SharedString>,
    /// Caption shown under visual media (the bubble text otherwise).
    caption: Option<SharedString>,
}

impl MediaRow {
    fn new(media: &Media, downloading: bool) -> Self {
        let downloaded = media.file.as_ref().is_some_and(|p| p.exists());
        let is_video = matches!(media.kind, MediaKind::Video | MediaKind::Gif);
        let preview = if downloaded && !is_video { media.file.clone() } else { media.thumbnail.clone() };
        let (width, height) = match media.kind {
            MediaKind::Sticker => (150., 150.),
            MediaKind::Image | MediaKind::Video | MediaKind::Gif => {
                fit(media.width.unwrap_or(0), media.height.unwrap_or(0), 300., 340.)
            }
            MediaKind::Location => (260., 150.),
            _ => (0., 0.),
        };
        let ext = media
            .file_name
            .as_deref()
            .and_then(|n| n.rsplit_once('.').map(|(_, e)| e.to_uppercase()))
            .filter(|e| e.len() <= 5);
        let detail = match media.kind {
            MediaKind::Document => Some(
                [ext.clone(), media.file_length.map(format_size)]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" · "),
            ),
            MediaKind::Location => match (media.latitude, media.longitude) {
                (Some(lat), Some(lon)) => Some(format!("{lat:.4}, {lon:.4}")),
                _ => None,
            },
            _ => None,
        };
        Self {
            kind: media.kind,
            preview,
            gif_file: media.file.clone().filter(|_| downloaded && media.kind == MediaKind::Gif),
            downloaded,
            downloading,
            unavailable: media.unavailable,
            width,
            height,
            duration: media.seconds.map(|s| format_duration(s).into()),
            title: media.file_name.clone().map(Into::into),
            detail: detail.filter(|d| !d.is_empty()).map(Into::into),
            caption: media.caption.clone().map(Into::into),
        }
    }

    fn is_visual(&self) -> bool {
        matches!(self.kind, MediaKind::Image | MediaKind::Video | MediaKind::Gif)
    }
}

/// Scales `w`×`h` to fit within `max_w`×`max_h`, keeping the aspect ratio.
fn fit(w: u32, h: u32, max_w: f32, max_h: f32) -> (f32, f32) {
    if w == 0 || h == 0 {
        return (max_w, max_w * 0.66);
    }
    let (w, h) = (w as f32, h as f32);
    let scale = (max_w / w).min(max_h / h);
    let (w, h) = (w * scale, h * scale);
    // Very tall or wide images still get a usable box.
    (w.max(140.), h.max(100.))
}

fn format_size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{} kB", b / (1 << 10)),
        b => format!("{b} B"),
    }
}

fn format_duration(seconds: u32) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn message_rows(chat: &Chat, downloading: &HashSet<(Jid, MessageId)>, store: &Store) -> Vec<MessageRow> {
    if chat.messages.is_empty() {
        return vec![MessageRow::Date("No messages here yet".into())];
    }
    let is_group = chat.is_group();
    let mut rows = Vec::with_capacity(chat.messages.len() + 16);
    for (i, m) in chat.messages.iter().enumerate() {
        let prev = i.checked_sub(1).map(|p| &chat.messages[p]);
        let new_day = prev.is_none_or(|p| !data::same_day(p.timestamp, m.timestamp));
        if new_day {
            rows.push(MessageRow::Date(data::day_label(m.timestamp).into()));
        }
        let first_in_group =
            new_day || prev.is_none_or(|p| p.from_me != m.from_me || p.sender_jid != m.sender_jid);
        let next = chat.messages.get(i + 1);
        let last_in_group = next.is_none_or(|n| {
            n.from_me != m.from_me || n.sender_jid != m.sender_jid || !data::same_day(n.timestamp, m.timestamp)
        });
        let sender = (is_group && !m.from_me && first_in_group)
            .then(|| {
                let (name, phone, key) = match &m.sender_jid {
                    Some(jid) => {
                        let sender = store.sender_name(jid, m.sender_name.as_deref());
                        (sender.name, sender.phone, Some(sender.key))
                    }
                    None => (m.sender_name.clone().unwrap_or_else(|| "Unknown member".into()), None, None),
                };
                SenderLabel {
                    color: key.as_ref().map_or_else(unknown_sender_color, sender_color),
                    initials: name_initials(&name).into(),
                    // Members we also have a 1:1 chat with have a cached picture.
                    avatar: key.as_ref().and_then(|key| store.get(key)).and_then(|c| c.avatar.clone()),
                    name: name.into(),
                    phone: phone.map(Into::into),
                }
            });
        let media = m.media.as_ref().map(|media| {
            MediaRow::new(media, downloading.contains(&(chat.jid.clone(), m.id.clone())))
        });
        let quote = m.quote.as_ref().map(|q| {
            let (name, color) = match &q.sender_jid {
                Some(jid) if !store.is_me(jid) => {
                    let s = store.sender_name(jid, None);
                    let name = if is_group { s.name } else { chat.display_name() };
                    (name, sender_color(&s.key))
                }
                _ => ("You".to_string(), theme::accent_dark()),
            };
            QuoteRow { id: q.id.clone(), name: name.into(), color, text: q.text.clone().into() }
        });
        let mut reactions: Vec<ReactionChip> = Vec::new();
        for r in &m.reactions {
            let who = match &r.sender {
                Reactor::Me => "You".to_string(),
                Reactor::Member(jid) if is_group => store.sender_name(jid, None).name,
                Reactor::Member(_) => chat.display_name(),
            };
            match reactions.iter_mut().find(|c| c.emoji.as_ref() == r.emoji) {
                Some(chip) => {
                    chip.count += 1;
                    chip.who.push(who);
                }
                None => reactions.push(ReactionChip { emoji: r.emoji.clone().into(), count: 1, mine: false, who: vec![who] }),
            }
            if r.sender == Reactor::Me
                && let Some(chip) = reactions.iter_mut().find(|c| c.emoji.as_ref() == r.emoji)
            {
                chip.mine = true;
            }
        }
        rows.push(MessageRow::Bubble {
            id: m.id.clone(),
            text: m.text.clone().into(),
            time: data::bubble_time(m.timestamp).into(),
            from_me: m.from_me,
            delivery: m.delivery,
            sender,
            first_in_group,
            last_in_group,
            media,
            quote,
            reactions,
            links: data::find_links(&m.text),
            deleted: m.deleted,
            edited: m.edited,
            can_revoke: m.from_me && data::now() - m.timestamp < 60 * 60 * 60,
            preview: m.link.as_ref().map(PreviewRow::new),
        });
    }
    rows
}

/// Size of a group member's picture beside their messages.
const SENDER_AVATAR: f32 = 28.;

fn message_row(
    row: &MessageRow,
    chat: &Jid,
    view: &WeakEntity<Wpui>,
    picker: Option<&Picker>,
    quick: &[SharedString],
    gifs: &Rc<RefCell<GifPlayers>>,
    window: &mut Window,
) -> AnyElement {
    let el = message_row_inner(row, chat, view, picker, quick, gifs, window);
    // Group senders get their picture in the 64px gutter, level with their
    // name, so bubbles keep the same alignment as everywhere else.
    match row {
        MessageRow::Bubble { from_me: false, sender: Some(sender), .. } => div()
            .relative()
            .child(el)
            .child(
                div()
                    .absolute()
                    .top(px(9.))
                    .left(px(64. - 8. - SENDER_AVATAR))
                    .child(avatar_from(
                        sender.initials.clone(),
                        sender.color,
                        sender.avatar.clone(),
                        SENDER_AVATAR,
                    )),
            )
            .into_any_element(),
        _ => el,
    }
}

/// Up to two initials for a sender label like "Ana Lima", "~ Ana" or "+1 555…".
fn name_initials(name: &str) -> String {
    let name = name.trim_start_matches('~').trim();
    if name.starts_with('+') {
        return "#".into();
    }
    let initials: String = name
        .split_whitespace()
        .filter_map(|w| w.chars().find(|c| c.is_alphanumeric()))
        .take(2)
        .collect::<String>()
        .to_uppercase();
    if !initials.is_empty() {
        return initials;
    }
    // Emoji-only (or empty) names: show the first symbol rather than a blank circle.
    name.chars().next().map(String::from).unwrap_or_else(|| "#".into())
}

fn message_row_inner(
    row: &MessageRow,
    chat: &Jid,
    view: &WeakEntity<Wpui>,
    picker: Option<&Picker>,
    quick: &[SharedString],
    gifs: &Rc<RefCell<GifPlayers>>,
    window: &mut Window,
) -> AnyElement {
    let content: AnyElement = match row {
        MessageRow::Date(label) => date_chip(label).into_any_element(),
        MessageRow::Bubble {
            id,
            text,
            time,
            from_me,
            delivery,
            sender,
            first_in_group,
            last_in_group,
            media,
            quote,
            reactions,
            links,
            preview,
            deleted,
            edited,
            can_revoke,
        } => {
            let from_me = *from_me;
            let (first, last) = (*first_in_group, *last_in_group);
            if *deleted {
                let label = if from_me { "You deleted this message" } else { "This message was deleted" };
                return div()
                    .px(px(64.))
                    .py(px(1.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .when(from_me, |el| el.items_end())
                            .when(first, |el| el.pt(px(8.)))
                            .when_some(sender.clone().filter(|_| !from_me), |el, s| {
                                el.child(sender_label(s).px(px(6.)).pb(px(3.)))
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .px(px(13.))
                                    .py(px(8.))
                                    .rounded(px(18.))
                                    .border_1()
                                    .border_color(theme::divider())
                                    .bg(theme::date_chip())
                                    .text_sm()
                                    .italic()
                                    .text_color(theme::text_secondary())
                                    .child(icon(Icon::Ban, px(14.)).text_color(theme::text_secondary()))
                                    .child(label)
                                    .child(bubble_meta(time, false, false, *delivery, false).ml(px(4.))),
                            ),
                    )
                    .into_any_element();
            }
            let fg = if from_me { rgb(0xffffff) } else { theme::text_primary() };
            let activate = {
                let (view, chat, id) = (view.clone(), chat.clone(), id.clone());
                move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                    let _ = view.update(cx, |this, cx| this.activate_media(&chat, &id, cx));
                }
            };
            // Runs hug: the corners facing a neighbour from the same sender
            // are squared off; outer corners stay round.
            let shape = |el: gpui::Div| {
                let (round, tight) = (px(18.), px(5.));
                let top_inner = if first { round } else { tight };
                let bottom_inner = if last { round } else { tight };
                if from_me {
                    el.rounded_tl(round).rounded_bl(round).rounded_tr(top_inner).rounded_br(bottom_inner)
                } else {
                    el.rounded_tr(round).rounded_br(round).rounded_tl(top_inner).rounded_bl(bottom_inner)
                }
            };
            let quote_el = quote.clone().map(|q| {
                let (view, qid) = (view.clone(), q.id.clone());
                div()
                    .id(SharedString::from(format!("quote-{id}")))
                    .cursor_pointer()
                    .mb_1()
                    .child(quote_block(q.name, q.color, q.text, from_me))
                    .on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| this.jump_to_message(&qid, cx));
                    })
            });

            let bubble: AnyElement = match media {
                // Stickers float on the wallpaper, no bubble.
                Some(m) if m.kind == MediaKind::Sticker => div()
                    .id(SharedString::from(format!("m-{id}")))
                    .relative()
                    .cursor_pointer()
                    .on_click(activate)
                    .children(quote_el)
                    .child(media_image(m, id, 150., 150., false))
                    .child(div().absolute().bottom(px(4.)).right(px(4.)).child(bubble_meta(time, *edited, from_me, *delivery, true)))
                    .into_any_element(),
                Some(m) if m.is_visual() || m.kind == MediaKind::Location => {
                    let caption = m.caption.clone().or_else(|| {
                        (m.kind == MediaKind::Location).then(|| m.title.clone()).flatten()
                    });
                    let has_caption = caption.is_some();
                    shape(div())
                        .flex()
                        .flex_col()
                        .p(px(4.))
                        .bg(bubble_bg(from_me))
                        .children(quote_el.map(|q| q.mx_1().mt_1()))
                        .child(
                            div()
                                .id(SharedString::from(format!("m-{id}")))
                                .relative()
                                .rounded(px(14.))
                                .overflow_hidden()
                                .cursor_pointer()
                                .on_click(activate)
                                .child(
                                    match m.gif_file.as_ref().and_then(|f| gif_frame(gifs, chat, id, f, window)) {
                                        Some(frame) => div()
                                            .w(px(m.width))
                                            .h(px(m.height))
                                            .rounded_md()
                                            .overflow_hidden()
                                            .child(
                                                gpui::surface(gpui::SurfaceSource::Surface(frame.into()))
                                                    .size_full()
                                                    .object_fit(ObjectFit::Cover),
                                            )
                                            .into_any_element(),
                                        None => div()
                                            .child(media_image(m, id, m.width, m.height, true))
                                            .child(media_overlay(m))
                                            .into_any_element(),
                                    },
                                )
                                .when(!has_caption, |el| {
                                    el.child(
                                        div()
                                            .absolute()
                                            .bottom(px(6.))
                                            .right(px(6.))
                                            .child(bubble_meta(time, *edited, from_me, *delivery, true)),
                                    )
                                }),
                        )
                        .when_some(caption, |el, caption| {
                            el.child(
                                div()
                                    .w(px(m.width))
                                    .px(px(9.))
                                    .pt_1()
                                    .pb(px(4.))
                                    .flex()
                                    .flex_wrap()
                                    .items_end()
                                    .gap_x(px(8.))
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(fg)
                                            .child(rich_text(id, &caption, &data::find_links(&caption), from_me)),
                                    )
                                    .child(bubble_meta(time, *edited, from_me, *delivery, false).ml_auto()),
                            )
                        })
                        .into_any_element()
                }
                Some(m) => shape(div())
                    .flex()
                    .flex_col()
                    .p(px(6.))
                    .bg(bubble_bg(from_me))
                    .children(quote_el)
                    .child(
                        div()
                            .id(SharedString::from(format!("m-{id}")))
                            .cursor_pointer()
                            .on_click(activate)
                            .child(media_card(m, from_me)),
                    )
                    .when_some(m.caption.clone(), |el, caption| {
                        el.child(
                            div()
                                .px(px(7.))
                                .pt_1()
                                .text_sm()
                                .text_color(fg)
                                .child(rich_text(id, &caption, &data::find_links(&caption), from_me)),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .px(px(7.))
                            .pt(px(3.))
                            .child(bubble_meta(time, *edited, from_me, *delivery, false)),
                    )
                    .into_any_element(),
                None => shape(div())
                    .flex()
                    .flex_col()
                    .px(px(13.))
                    .py(px(8.))
                    .bg(bubble_bg(from_me))
                    .children(quote_el.map(|q| q.mx(px(-6.)).mt(px(-3.))))
                    .when_some(preview.as_ref(), |el, p| el.child(preview_card(id, p, from_me)))
                    // Short text and the time share a line; long text pushes
                    // the time onto its own line, still at the right.
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_end()
                            .gap_x(px(8.))
                            .child(div().text_sm().text_color(fg).child(rich_text(id, text, links, from_me)))
                            .child(bubble_meta(time, *edited, from_me, *delivery, false).ml_auto().mb(px(-3.))),
                    )
                    .into_any_element(),
            };

            let group = SharedString::from(format!("row-{id}"));
            let call = {
                let (view, chat, id) = (view.clone(), chat.clone(), id.clone());
                move |f: fn(&mut Wpui, &Jid, &MessageId, &mut Window, &mut Context<Wpui>)| {
                    let (view, chat, id) = (view.clone(), chat.clone(), id.clone());
                    move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                        let _ = view.update(cx, |this, cx| f(this, &chat, &id, window, cx));
                    }
                }
            };
            let react = {
                let (view, chat, id) = (view.clone(), chat.clone(), id.clone());
                move |emoji: SharedString| {
                    let (view, chat, id) = (view.clone(), chat.clone(), id.clone());
                    move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                        let _ = view.update(cx, |this, cx| this.react(&chat, &id, &emoji, cx));
                    }
                }
            };

            // On hover: quiet react / reply / delete buttons. The emoji bar
            // only appears after clicking react.
            let picker_mode = picker.filter(|p| &p.id == id).map(|p| p.mode);
            let quiet_button = |key: &str, glyph: Icon| {
                div()
                    .id(SharedString::from(format!("{key}-{id}")))
                    .p(px(5.))
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::overlay_hover()))
                    .child(icon(glyph, px(16.)).text_color(theme::text_secondary()))
            };
            let toolbar = if picker_mode == Some(PickerMode::Delete) {
                let view_out = view.clone();
                let choice = |key: &'static str, label: &'static str, danger: bool, everyone: Option<bool>| {
                    let (view, chat, id) = (view.clone(), chat.clone(), id.clone());
                    div()
                        .id(SharedString::from(format!("{key}-{id}")))
                        .px_2()
                        .py(px(3.))
                        .rounded_md()
                        .text_xs()
                        .cursor_pointer()
                        .text_color(if danger { theme::danger() } else { theme::text_secondary() })
                        .hover(|s| s.bg(theme::overlay_hover()))
                        .child(label)
                        .on_click(move |_, _, cx| {
                            let _ = view.update(cx, |this, cx| match everyone {
                                Some(everyone) => this.delete_message(&chat, &id, everyone, cx),
                                None => this.close_reaction_picker(cx),
                            });
                        })
                };
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .px_1()
                    .py(px(2.))
                    .rounded_lg()
                    .bg(theme::surface())
                    .shadow_md()
                    .on_mouse_down_out(move |_, _, cx| {
                        let _ = view_out.update(cx, |this, cx| this.close_reaction_picker(cx));
                    })
                    .child(choice("del-me", "Delete for me", true, Some(false)))
                    .when(*can_revoke, |el| el.child(choice("del-all", "Delete for everyone", true, Some(true))))
                    .child(choice("del-cancel", "Cancel", false, None))
            } else if let Some(mode) = picker_mode {
                let close_on_click_out = {
                    let view = view.clone();
                    move |_: &gpui::MouseDownEvent, _: &mut Window, cx: &mut App| {
                        let _ = view.update(cx, |this, cx| this.close_reaction_picker(cx));
                    }
                };
                let set_mode = |mode: PickerMode| {
                    let view = view.clone();
                    move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                        let _ = view.update(cx, |this, cx| this.set_picker_mode(mode, cx));
                    }
                };
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.))
                    .px(px(6.))
                    .py(px(3.))
                    .rounded_full()
                    .bg(theme::surface())
                    .shadow_md()
                    .when(mode == PickerMode::Quick, |el| el.on_mouse_down_out(close_on_click_out.clone()))
                    .children(quick.iter().map(|emoji| {
                        div()
                            .id(SharedString::from(format!("q-{id}-{emoji}")))
                            .px(px(4.))
                            .py(px(1.))
                            .rounded_full()
                            .cursor_pointer()
                            .text_size(px(18.))
                            .hover(|s| s.bg(theme::search_bg()))
                            .child(emoji.clone())
                            .on_click(react(emoji.clone()))
                    }))
                    .child(
                        div()
                            .id(SharedString::from(format!("more-{id}")))
                            .tooltip(tip(if mode == PickerMode::Quick { "More emoji" } else { "Fewer emoji" }))
                            .p(px(5.))
                            .rounded_full()
                            .cursor_pointer()
                            .bg(theme::search_bg())
                            .hover(|s| s.bg(theme::divider()))
                            .child(icon(Icon::Plus, px(16.)).text_color(theme::text_secondary()))
                            .on_click(set_mode(if mode == PickerMode::Quick { PickerMode::All } else { PickerMode::Quick })),
                    )
            } else {
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .opacity(0.)
                    .group_hover(group.clone(), |s| s.opacity(1.))
                    .child(
                        quiet_button("react", Icon::Smile)
                            .tooltip(tip("React"))
                            .on_click(call(|this, chat, id, window, cx| this.toggle_reaction_picker(chat, id, window, cx))),
                    )
                    .child(
                        quiet_button("reply", Icon::Reply)
                            .tooltip(tip("Reply"))
                            .on_click(call(|this, chat, id, window, cx| this.start_reply(chat, id, window, cx))),
                    )
                    .child(
                        quiet_button("delete", Icon::Trash)
                            .tooltip(tip("Delete"))
                            .on_click(call(|this, chat, id, window, cx| this.ask_delete(chat, id, window, cx))),
                    )
            };

            let chips = (!reactions.is_empty()).then(|| {
                div()
                    .flex()
                    .gap_1()
                    .mt(px(-4.))
                    .px_2()
                    .when(from_me, |el| el.justify_end())
                    .children(reactions.iter().map(|chip| {
                        div()
                            .id(SharedString::from(format!("chip-{id}-{}", chip.emoji)))
                            .tooltip(tip(chip.who.join(", ")))
                            .flex()
                            .items_center()
                            .gap_1()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded_full()
                            .border_1()
                            .border_color(if chip.mine { theme::accent() } else { theme::divider() })
                            .bg(if chip.mine { theme::accent_soft() } else { theme::surface() })
                            .cursor_pointer()
                            .text_sm()
                            .child(chip.emoji.clone())
                            .when(chip.count > 1, |el| {
                                el.child(div().text_xs().text_color(theme::text_secondary()).child(chip.count.to_string()))
                            })
                            .on_click(react(chip.emoji.clone()))
                    }))
            });

            let line = {
                let bubble = div().max_w(relative(0.65)).child(bubble);
                let row = div()
                    .group(group.clone())
                    .flex()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .when(from_me, |el| el.justify_end());
                // The toolbar sits on the inner side: left of ours, right of theirs.
                if from_me { row.child(toolbar).child(bubble) } else { row.child(bubble).child(toolbar) }
            };

            div()
                .flex()
                .flex_col()
                .when(from_me, |el| el.items_end())
                .when(first, |el| el.pt(px(8.)))
                .when_some(sender.clone(), |el, sender| el.child(sender_label(sender).px(px(6.)).pb(px(3.))))
                .child(line)
                .children(chips)
                .into_any_element()
        }
    };
    // Rows carry their own spacing: list items can't share a flex gap.
    div().px(px(64.)).py(px(1.)).child(content).into_any_element()
}

/// "typing…" (or "Ana typing…" in groups) as an incoming bubble under the
/// last message, lined up with the message rows.
fn typing_bubble(label: String) -> AnyElement {
    // A flex row, so the bubble hugs its text instead of stretching.
    div()
        .flex()
        .flex_none()
        .px(px(64.))
        .pt(px(4.))
        .pb(px(6.))
        .child(
            div()
                .max_w(relative(0.65))
                .px(px(13.))
                .py(px(8.))
                .rounded(px(18.))
                .bg(bubble_bg(false))
                .text_sm()
                .italic()
                .text_color(theme::text_secondary())
                .child(label),
        )
        .into_any_element()
}

fn bubble_bg(from_me: bool) -> Rgba {
    if from_me { theme::accent() } else { theme::bubble_in() }
}

fn sender_label(sender: SenderLabel) -> gpui::Div {
    div()
        .flex()
        .items_baseline()
        .justify_between()
        .gap_3()
        .text_xs()
        .child(
            div()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .text_color(sender.color)
                .child(sender.name),
        )
        .when_some(sender.phone, |el, phone| {
            el.child(div().flex_none().text_color(theme::text_secondary()).child(phone))
        })
}

/// The picture part of an image, video, GIF, sticker or location bubble.
fn media_image(m: &MediaRow, id: &MessageId, width: f32, height: f32, rounded: bool) -> AnyElement {
    let placeholder_icon = match m.kind {
        MediaKind::Video | MediaKind::Gif => Icon::Video,
        MediaKind::Sticker => Icon::Sticker,
        MediaKind::Location => Icon::MapPin,
        _ => Icon::Image,
    };
    let placeholder = move || {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::overlay_soft())
            .child(icon(placeholder_icon, px(28.)).text_color(theme::text_secondary()))
            .into_any_element()
    };
    let frame = div()
        .w(px(width))
        .h(px(height))
        .flex_none()
        .overflow_hidden()
        .when(rounded, |el| el.rounded_md());
    match &m.preview {
        Some(path) => frame
            .child(
                img(path.clone())
                    .size_full()
                    .object_fit(if m.kind == MediaKind::Sticker { ObjectFit::Contain } else { ObjectFit::Cover })
                    .with_fallback(placeholder)
                    .with_loading(placeholder)
                    // An id gives the image per-frame state, which is what
                    // lets GPUI animate animated stickers (WebP) and GIFs.
                    .id(SharedString::from(format!("img-{id}"))),
            )
            .into_any_element(),
        None => frame.child(placeholder()).into_any_element(),
    }
}

/// Play button / spinner / "unavailable" badge over visual media.
fn media_overlay(m: &MediaRow) -> impl IntoElement {
    let centre = |content: AnyElement| {
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .child(content)
    };
    let round = |child: gpui::Svg| {
        div()
            .size(px(48.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x0000_0080))
            .child(child.text_color(rgb(0xffffff)))
            .into_any_element()
    };
    let mut layer = div().absolute().inset_0();
    if m.unavailable {
        layer = layer.child(centre(
            div()
                .px_3()
                .py_1()
                .rounded_full()
                .bg(rgba(0x0000_0099))
                .text_xs()
                .text_color(rgb(0xffffff))
                .child("Media no longer available")
                .into_any_element(),
        ));
    } else if m.downloading {
        layer = layer.child(centre(round(icon(Icon::Loader, px(22.)))));
    } else if matches!(m.kind, MediaKind::Video | MediaKind::Gif) {
        layer = layer.child(centre(round(icon(Icon::Play, px(22.)))));
    } else if !m.downloaded && m.kind == MediaKind::Image {
        layer = layer.child(centre(round(icon(Icon::Download, px(22.)))));
    }
    if let Some(duration) = m.duration.clone().filter(|_| m.kind == MediaKind::Video) {
        layer = layer.child(
            div()
                .absolute()
                .bottom(px(6.))
                .left(px(6.))
                .flex()
                .items_center()
                .gap_1()
                .px(px(6.))
                .py(px(1.))
                .rounded_full()
                .bg(rgba(0x0000_0080))
                .text_size(px(11.))
                .text_color(rgb(0xffffff))
                .child(icon(Icon::Video, px(12.)).text_color(rgb(0xffffff)))
                .child(duration),
        );
    }
    layer
}

/// Voice notes, audio files and documents: an icon, a title and a status.
fn media_card(m: &MediaRow, on_accent: bool) -> impl IntoElement {
    // Inside our own (green) bubbles everything goes light.
    let (card_bg, title_color, detail_color, edge) = if on_accent {
        (rgba(0xffffff_26), rgb(0xffffff), rgba(0xffffff_cc), rgba(0xffffff_66))
    } else {
        (theme::overlay_soft(), theme::text_primary(), theme::text_secondary(), theme::divider())
    };
    let (lead, title, detail): (Icon, SharedString, Option<SharedString>) = match m.kind {
        MediaKind::Voice => (Icon::Mic, "Voice message".into(), m.duration.clone()),
        MediaKind::Audio => (Icon::Play, m.title.clone().unwrap_or("Audio".into()), m.duration.clone()),
        _ => (Icon::File, m.title.clone().unwrap_or("Document".into()), m.detail.clone()),
    };
    let action = if m.unavailable {
        Some(Icon::Alert)
    } else if m.downloading {
        Some(Icon::Loader)
    } else if !m.downloaded {
        Some(Icon::Download)
    } else if matches!(m.kind, MediaKind::Voice | MediaKind::Audio) {
        Some(Icon::Play)
    } else {
        None
    };

    div()
        .flex()
        .items_center()
        .gap_3()
        .w(px(280.))
        .p_2()
        .rounded(px(12.))
        .bg(card_bg)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(40.))
                .rounded(px(10.))
                .bg(if on_accent {
                    rgba(0xffffff_33)
                } else if matches!(m.kind, MediaKind::Voice | MediaKind::Audio) {
                    theme::accent()
                } else {
                    rgb(0x8696a0)
                })
                .child(icon(lead, px(20.)).text_color(rgb(0xffffff))),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().truncate().text_sm().text_color(title_color).child(title))
                .child(
                    div()
                        .text_xs()
                        .text_color(detail_color)
                        .child(if m.unavailable {
                            SharedString::from("No longer available")
                        } else {
                            detail.unwrap_or_default()
                        }),
                ),
        )
        .when_some(action, |el, action| {
            el.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(32.))
                    .rounded_full()
                    .border_1()
                    .border_color(edge)
                    .child(icon(action, px(16.)).text_color(detail_color)),
            )
        })
}

fn media_icon(kind: MediaKind) -> Icon {
    match kind {
        MediaKind::Image => Icon::Image,
        MediaKind::Video | MediaKind::Gif => Icon::Video,
        MediaKind::Sticker => Icon::Sticker,
        MediaKind::Voice | MediaKind::Audio => Icon::Mic,
        MediaKind::Document => Icon::File,
        MediaKind::Location => Icon::MapPin,
    }
}

fn chat_row(row: &ChatRow, selected: bool, view: WeakEntity<Wpui>) -> AnyElement {
    let jid = row.jid.clone();

    let preview: AnyElement = if let Some(typing) = &row.typing {
        div().text_color(theme::accent()).child(typing.clone()).into_any_element()
    } else {
        div()
            .flex()
            .items_center()
            .gap_1()
            .min_w_0()
            .text_color(theme::text_secondary())
            .when_some(row.last_delivery, |el, d| el.child(ticks(d, false, 16.)))
            .when_some(row.last_media, |el, kind| {
                el.child(icon(media_icon(kind), px(15.)).text_color(theme::text_secondary()))
            })
            .child(div().truncate().child(row.preview.clone()))
            .into_any_element()
    };

    div()
        .id(SharedString::from(row.jid.as_str()))
        .flex()
        .w_full()
        .items_center()
        .gap_3()
        .px_3()
        .h(px(72.))
        .cursor_pointer()
        .when(selected, |el| el.bg(theme::row_selected()))
        .when(!selected, |el| el.hover(|s| s.bg(theme::row_hover())))
        .on_click(move |_, window, cx| {
            let jid = jid.clone();
            let _ = view.update(cx, |this, cx| this.open_chat(jid, window, cx));
        })
        .child(avatar_from(row.initials.clone(), row.color, row.avatar.clone(), 48.))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .h_full()
                .justify_center()
                .gap(px(2.))
                .border_b_1()
                .border_color(theme::divider())
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .gap_2()
                        .child(div().truncate().text_color(theme::text_primary()).child(row.name.clone()))
                        .child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(if row.unread > 0 {
                                    theme::accent()
                                } else {
                                    theme::text_secondary()
                                })
                                .child(row.time.clone()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .child(preview)
                        .when(row.unread > 0, |el| {
                            el.child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .min_w(px(20.))
                                    .h(px(20.))
                                    .px(px(6.))
                                    .rounded_full()
                                    .bg(theme::accent())
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(0xffffff))
                                    .child(row.unread.to_string()),
                            )
                        }),
                ),
        )
        .into_any_element()
}

/// "1 Link your phone — 2 Load your chats — 3 Start chatting" with the
/// current step highlighted and finished steps ticked.
fn stepper(current: usize) -> impl IntoElement {
    let steps = ["Link your phone", "Load your chats", "Start chatting"];
    div().flex().items_center().gap_3().children(steps.iter().enumerate().map(|(i, label)| {
        let n = i + 1;
        let done = n < current;
        let active = n == current;
        let badge = div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(22.))
            .rounded_full()
            .text_xs()
            .font_weight(FontWeight::BOLD)
            .when(done || active, |el| el.bg(theme::accent()).text_color(rgb(0xffffff)))
            .when(!(done || active), |el| el.bg(theme::divider()).text_color(theme::text_secondary()))
            .child(if done { "✓".to_string() } else { n.to_string() });
        div()
            .flex()
            .items_center()
            .gap_2()
            .when(i > 0, |el| el.child(div().w(px(32.)).h(px(1.)).bg(theme::divider())))
            .child(badge)
            .child(
                div()
                    .text_sm()
                    .when(active, |el| el.text_color(theme::text_primary()).font_weight(FontWeight::MEDIUM))
                    .when(!active, |el| el.text_color(theme::text_secondary()))
                    .child(*label),
            )
    }))
}
