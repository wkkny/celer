//! The session: what WhatsApp has told us, and the rules for reacting to it.
//!
//! [`Session::apply`] takes one [`WaEvent`] plus the few facts it needs from
//! the screen ([`Ctx`]) and returns what should happen as [`Effect`]s. It
//! never sends, saves, notifies or redraws itself; the UI shell carries the
//! effects out. That makes every rule here testable with plain values.
//!
//! Time is data too: the session keeps its own deadlines (typing indicators
//! expiring, the sync screen giving up). The shell asks [`Session::next_deadline`],
//! sleeps until then and calls [`Session::tick`]; no timers live in the view.
//!
//! What changed is data as well: the store counts its own changes, and
//! [`Session::list_revision`] / [`Session::conversation_revision`] tell the
//! view when a cached chat list or conversation is stale. No dirty flags.
//!
//! Known debt until the storage split (step 7): [`Store`] still lives in
//! `data.rs` next to its SQLite code. The session only uses its in-memory
//! methods; it must never call `Store::load`, `persist` or `clear`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::data::Store;

use super::ids::{Jid, MessageId};
use super::model::{MediaKind, NameKind};
use super::protocol::{GroupInfo, WaCommand, WaEvent};

/// Leave the sync screen once history has gone quiet for this long…
pub const SYNC_IDLE: Duration = Duration::from_secs(10);
/// …or if it never starts at all.
pub const SYNC_NO_START: Duration = Duration::from_secs(45);
/// Drop a peer's typing indicator if they go quiet this long.
pub const TYPING_TTL: Duration = Duration::from_secs(15);
/// Seconds a message may be old and still raise a notification.
pub const NOTIFY_FRESH_SECS: i64 = 120;

/// Where we are in linking this device to a WhatsApp account. Everything
/// except `Linked` shows the full-window onboarding flow.
#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    /// Waiting for the client to either connect or ask for a QR scan.
    Starting,
    /// Not linked: show this QR code (dark modules, row-major) to scan.
    Qr { modules: Vec<bool>, width: usize },
    /// Just linked: WhatsApp is sending chat history.
    Syncing(SyncProgress),
    Linked,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SyncProgress {
    pub started: Instant,
    pub last_chunk: Option<Instant>,
    /// WhatsApp's own 0-100 estimate, when it sends one.
    pub percent: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connection {
    Connecting,
    Online,
    Offline,
}

/// The user's notification settings, copied in by the shell whenever they change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotifyPrefs {
    pub enabled: bool,
    /// Show the message text (otherwise "New message").
    pub preview: bool,
    pub sound: bool,
}

/// Facts about the screen and the clock that an event's handling depends on.
#[derive(Clone, Debug)]
pub struct Ctx {
    /// The chat selected in the UI.
    pub selected: Option<Jid>,
    /// The window is focused (a selected chat only counts as "being looked at" then).
    pub focused: bool,
    /// Unix seconds.
    pub now: i64,
    /// Monotonic now, for the sync screen.
    pub at: Instant,
}

/// Something the shell must do after an event. Applied in order.
#[derive(Debug, PartialEq)]
// Effects live for one event in a short Vec; boxing commands would buy nothing.
#[allow(clippy::large_enum_variant)]
pub enum Effect {
    /// Send this to the WhatsApp thread.
    Wa(WaCommand),
    /// Post a desktop notification (already filtered by [`NotifyPrefs`]).
    Notify { chat: Jid, title: String, body: String, sound: bool },
    /// Set the Dock badge (only emitted when the number changes).
    Badge(usize),
    /// Persist the store soon (the shell debounces).
    Save,
    /// Show a short message at the bottom of the window.
    Notice(String),
    CopyToClipboard(String),
    /// Unlinked from the phone: delete saved chats on disk, close the open
    /// chat, and reset per-account UI state. The in-memory store is already reset.
    SignedOut,
    /// The selected chat no longer exists: deselect it.
    CloseChat,
    /// Select this chat and scroll to its newest message.
    OpenChat(Jid),
    /// Something on screen may have changed: redraw. Always the last effect.
    /// (Which cached views are stale is answered by the revisions, not here.)
    Redraw,

    // UI-owned follow-ups: the session has done its part, the shell does the rest.
    /// Answer to a number lookup (the shell checks it is the one it asked about).
    NumberChecked { number: String, jid: Option<Jid> },
    /// Fresh group details for an open group panel.
    GroupInfo(GroupInfo),
    /// We left this group: close its panel.
    GroupLeft(Jid),
    /// A download finished (`path`) or failed (`None`); the store is updated
    /// and it is no longer [`Session::is_downloading`].
    /// `needs_preview`: a video/GIF with no thumbnail yet, so make one.
    MediaReady { chat: Jid, id: MessageId, path: Option<PathBuf>, needs_preview: bool },
}

pub struct Session {
    pub store: Store,
    pub link: Link,
    pub connection: Connection,
    pub prefs: NotifyPrefs,
    /// Chats whose profile picture has been requested this session.
    avatars_requested: HashSet<Jid>,
    /// Last unread count shown on the Dock (`usize::MAX`: never shown).
    badge: usize,
    /// When each (chat, sender)'s typing indicator expires.
    typing_until: HashMap<(Jid, Jid), Instant>,
    /// Media downloads in flight, as (chat, message id).
    downloading: HashSet<(Jid, MessageId)>,
    /// Bumped whenever `downloading` changes (rows show a spinner).
    downloads_rev: u64,
}

/// Everything an open conversation's rows are built from. If it equals the
/// value the rows were built at, the rows are still right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConversationRevision {
    /// The chat's own messages and fields (`Store::chat_revision`).
    pub chat: u64,
    /// Names, aliases and our own ids, which every conversation shows (`Store::shared_revision`).
    pub shared: u64,
    /// Profile pictures (`Store::avatar_revision`); always 0 for 1:1 chats,
    /// whose rows show no pictures, so avatar floods don't rebuild them.
    pub avatars: u64,
    /// Downloads started or finished.
    pub downloads: u64,
}

impl Session {
    pub fn new(store: Store, link: Link, prefs: NotifyPrefs) -> Self {
        Self {
            store,
            link,
            connection: Connection::Connecting,
            prefs,
            avatars_requested: HashSet::new(),
            badge: usize::MAX,
            typing_until: HashMap::new(),
            downloading: HashSet::new(),
            downloads_rev: 0,
        }
    }

    /// The earliest moment [`Session::tick`] has work to do, if any.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.typing_until.values().copied().chain(self.sync_deadline()).min()
    }

    /// Does whatever has come due by `ctx.at`: expires typing indicators
    /// (TYPING_TTL after the last "typing" event) and leaves the sync screen
    /// once history has gone quiet (SYNC_IDLE after the last chunk, or
    /// SYNC_NO_START after pairing with no chunk), asking for avatars then if
    /// online. Ends with `badge()` if changed and `Redraw`. Calling it early or
    /// twice is harmless.
    pub fn tick(&mut self, ctx: &Ctx) -> Vec<Effect> {
        let mut effects = Vec::new();
        let mut expired = Vec::new();
        self.typing_until.retain(|key, &mut deadline| {
            if deadline <= ctx.at {
                expired.push(key.clone());
                false
            } else {
                true
            }
        });
        for (chat, sender) in expired {
            if let Some(c) = self.store.get_mut(&chat) {
                c.set_typing(sender, false, false);
            }
        }
        if self.sync_deadline().is_some_and(|deadline| deadline <= ctx.at) {
            self.link = Link::Linked;
            if self.connection == Connection::Online
                && let Some(effect) = self.request_avatars()
            {
                effects.push(effect);
            }
        }
        if let Some(effect) = self.badge() {
            effects.push(effect);
        }
        effects.push(Effect::Redraw);
        effects
    }

    /// Revision of the chat list's inputs (any store change).
    pub fn list_revision(&self) -> u64 {
        self.store.revision()
    }

    /// See [`ConversationRevision`].
    pub fn conversation_revision(&self, chat: &Jid) -> ConversationRevision {
        ConversationRevision {
            chat: self.store.chat_revision(chat),
            shared: self.store.shared_revision(),
            avatars: if chat.is_group() { self.store.avatar_revision() } else { 0 },
            downloads: self.downloads_rev,
        }
    }

    /// Marks a download as started. `false` if it already was (don't send again).
    pub fn begin_download(&mut self, chat: &Jid, id: &MessageId) -> bool {
        let inserted = self.downloading.insert((chat.clone(), id.clone()));
        if inserted {
            self.downloads_rev += 1;
        }
        inserted
    }

    pub fn is_downloading(&self, chat: &Jid, id: &MessageId) -> bool {
        self.downloading.contains(&(chat.clone(), id.clone()))
    }

    /// All downloads in flight, for building rows.
    pub fn downloading(&self) -> &HashSet<(Jid, MessageId)> {
        &self.downloading
    }

    /// Handles one event from WhatsApp. See the module docs.
    pub fn apply(&mut self, event: WaEvent, ctx: &Ctx) -> Vec<Effect> {
        // Avatar replies arrive by the hundred; only look for more work on
        // events that can introduce new chats.
        let may_add_chats = matches!(
            event,
            WaEvent::Connected | WaEvent::Messages(_) | WaEvent::History { .. } | WaEvent::Names(..)
        );

        let mut effects = Vec::new();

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
                    started: ctx.at,
                    last_chunk: None,
                    percent: None,
                });
                self.connection = Connection::Connecting;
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
                self.store.reset();
                self.avatars_requested.clear();
                self.typing_until.clear();
                self.downloading.clear();
                self.downloads_rev += 1;
                self.link = Link::Starting;
                self.connection = Connection::Connecting;
                effects.push(Effect::SignedOut);
            }
            WaEvent::Messages(messages) => {
                let mut opened_chat_receipts = Vec::new();
                for m in messages {
                    let chat = m.chat.clone();
                    // "Open" means on screen and looked at, not just selected.
                    let open = ctx.focused && ctx.selected.as_ref() == Some(&chat);
                    let incoming = !m.from_me;
                    // Old messages delivered in a batch on reconnect stay quiet.
                    let fresh = ctx.now.saturating_sub(m.timestamp) < NOTIFY_FRESH_SECS;
                    let receipt = (m.id.clone(), m.sender_jid.clone());
                    let (sender_jid, sender_name, text) =
                        (m.sender_jid.clone(), m.sender_name.clone(), m.text.clone());
                    if self.store.add_live(m, open) && incoming {
                        if open {
                            opened_chat_receipts.push(receipt);
                        } else if fresh
                            && let Some(effect) = self.notify_message(
                                &chat,
                                sender_jid.as_ref(),
                                sender_name.as_deref(),
                                &text,
                            )
                        {
                            effects.push(effect);
                        }
                    }
                }
                if let Some(chat) = ctx.selected.clone()
                    && !opened_chat_receipts.is_empty()
                {
                    effects.push(Effect::Wa(WaCommand::MarkRead {
                        chat,
                        messages: opened_chat_receipts,
                    }));
                }
                effects.push(Effect::Save);
            }
            WaEvent::History { chats, progress } => {
                for chat in chats {
                    self.store.add_history(chat);
                }
                if let Link::Syncing(sync) = &mut self.link {
                    sync.last_chunk = Some(ctx.at);
                    if progress.is_some() {
                        sync.percent = sync.percent.max(progress);
                    }
                    if sync.percent.is_some_and(|p| p >= 100) {
                        self.link = Link::Linked;
                    }
                }
                effects.push(Effect::Save);
            }
            WaEvent::Me(jids) => self.store.set_me(jids),
            WaEvent::Deleted { chat, id } => {
                if self.store.mark_deleted(&chat, &id) {
                    effects.push(Effect::Save);
                }
            }
            WaEvent::Edited { chat, id, text } => {
                if self.store.edit_message(&chat, &id, text) {
                    effects.push(Effect::Save);
                }
            }
            WaEvent::Removed { chat, id } => {
                if self.store.remove_message(&chat, &id) {
                    effects.push(Effect::Save);
                }
            }
            WaEvent::ChatCleared { chat, deleted } => {
                self.store.clear_chat(&chat, deleted);
                if deleted && ctx.selected.as_ref() == Some(&chat) {
                    effects.push(Effect::CloseChat);
                }
                effects.push(Effect::Save);
            }
            WaEvent::Profile { name, avatar } => {
                self.store.set_profile(name, avatar);
                effects.push(Effect::Save);
            }
            WaEvent::NumberChecked { number, jid } => {
                effects.push(Effect::NumberChecked { number, jid });
            }
            WaEvent::GroupCreated { jid, subject } => {
                self.store.set_names(NameKind::Saved, vec![(jid.clone(), subject)]);
                self.store.ensure_chat(&jid);
                effects.push(Effect::OpenChat(jid));
                effects.push(Effect::Notice("Group created".into()));
            }
            WaEvent::GroupInfo(info) => {
                self.store
                    .set_names(NameKind::Saved, vec![(info.jid.clone(), info.subject.clone())]);
                effects.push(Effect::GroupInfo(info));
            }
            WaEvent::GroupLeft { jid } => {
                effects.push(Effect::GroupLeft(jid));
                effects.push(Effect::Notice("You left the group".into()));
            }
            WaEvent::Notice(text) => effects.push(Effect::Notice(text)),
            WaEvent::InviteLink { link } => {
                effects.push(Effect::CopyToClipboard(link));
                effects.push(Effect::Notice("Invite link copied".into()));
            }
            WaEvent::Reaction { chat, target, sender, emoji } => {
                if self.store.apply_reaction(&chat, &target, &sender, &emoji) {
                    effects.push(Effect::Save);
                }
            }
            WaEvent::Aliases(pairs) => {
                self.store.add_aliases(pairs);
                effects.push(Effect::Save);
            }
            WaEvent::Names(kind, names) => {
                self.store.set_names(kind, names);
                effects.push(Effect::Save);
            }
            WaEvent::Receipt { chat, ids, delivery } => {
                if self.store.set_delivery(&chat, &ids, delivery) {
                    effects.push(Effect::Save);
                }
            }
            WaEvent::ReadElsewhere { chat } => {
                if let Some(c) = self.store.get_mut(&chat) {
                    c.unread = 0;
                }
                effects.push(Effect::Save);
            }
            WaEvent::Typing { chat, sender, typing, recording } => {
                if let Some(c) = self.store.get_mut(&chat) {
                    c.set_typing(sender.clone(), typing, recording);
                    if typing {
                        self.typing_until.insert((chat, sender), ctx.at + TYPING_TTL);
                    } else {
                        self.typing_until.remove(&(chat, sender));
                    }
                }
            }
            WaEvent::Avatar { chat, path } => {
                self.store.set_avatar(&chat, path);
                effects.push(Effect::Save);
            }
            WaEvent::MediaDownloaded { chat, id, path } => {
                let mut needs_preview = false;
                if let Some(media) = self.store.media_mut(&chat, &id) {
                    match &path {
                        Some(path) => {
                            media.file = Some(path.clone());
                            media.unavailable = false;
                            needs_preview = matches!(media.kind, MediaKind::Gif | MediaKind::Video)
                                && media.thumbnail.is_none();
                        }
                        None => media.unavailable = true,
                    }
                }
                if self.downloading.remove(&(chat.clone(), id.clone())) {
                    self.downloads_rev += 1;
                }
                effects.push(Effect::MediaReady { chat, id, path, needs_preview });
                effects.push(Effect::Save);
            }
            WaEvent::Sent { chat, local_id, id } => {
                self.store.confirm_sent(&chat, &local_id, id);
                effects.push(Effect::Save);
            }
            WaEvent::SendFailed { chat, local_id, error } => {
                effects.push(Effect::Notice(format!("Not sent: {error}")));
                self.store.fail_sent(&chat, &local_id);
                effects.push(Effect::Save);
            }
        }

        if may_add_chats
            && self.connection == Connection::Online
            && matches!(self.link, Link::Linked)
            && let Some(effect) = self.request_avatars()
        {
            effects.push(effect);
        }
        if let Some(effect) = self.badge() {
            effects.push(effect);
        }
        effects.push(Effect::Redraw);
        effects
    }

    /// Asks for profile pictures of chats that don't have a fresh one yet,
    /// each at most once per session.
    pub fn request_avatars(&mut self) -> Option<Effect> {
        let wanted: Vec<Jid> = self
            .store
            .stale_avatars()
            .into_iter()
            .filter(|jid| self.avatars_requested.insert(jid.clone()))
            .collect();
        (!wanted.is_empty()).then_some(Effect::Wa(WaCommand::FetchAvatars(wanted)))
    }

    /// Forget which avatars were requested, so the next request re-asks for all.
    pub fn reset_avatar_requests(&mut self) {
        self.avatars_requested.clear();
    }

    fn sync_deadline(&self) -> Option<Instant> {
        let Link::Syncing(sync) = &self.link else { return None };
        Some(match sync.last_chunk {
            Some(last) => last + SYNC_IDLE,
            None => sync.started + SYNC_NO_START,
        })
    }

    /// Leave the sync screen (timer ran out, or the user skipped it).
    pub fn finish_sync(&mut self) -> Vec<Effect> {
        let mut effects = Vec::new();
        self.link = Link::Linked;
        if self.connection == Connection::Online
            && let Some(effect) = self.request_avatars()
        {
            effects.push(effect);
        }
        effects.push(Effect::Redraw);
        effects
    }

    /// `Some(Effect::Badge(n))` when the unread total differs from what the Dock shows.
    pub fn badge(&mut self) -> Option<Effect> {
        let unread = self.store.total_unread();
        if unread != self.badge {
            self.badge = unread;
            Some(Effect::Badge(unread))
        } else {
            None
        }
    }

    fn notify_message(
        &self,
        chat: &Jid,
        sender_jid: Option<&Jid>,
        sender_name: Option<&str>,
        text: &str,
    ) -> Option<Effect> {
        if !self.prefs.enabled {
            return None;
        }
        let c = self.store.get(chat)?;
        let body =
            if self.prefs.preview { first_line(text) } else { "New message".to_string() };
        let (title, body) = match sender_jid.filter(|_| c.is_group()) {
            Some(jid) => {
                let who = self.store.sender_name(jid, sender_name).name;
                (c.display_name(), format!("{who}: {body}"))
            }
            None => (c.display_name(), body),
        };
        Some(Effect::Notify {
            chat: chat.clone(),
            title,
            body,
            sound: self.prefs.sound,
        })
    }
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().to_string()
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
