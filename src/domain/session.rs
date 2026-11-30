//! The session: what WhatsApp has told us, and the rules for reacting to it.
//!
//! [`Session::apply`] takes one [`WaEvent`] plus the few facts it needs from
//! the screen ([`Ctx`]) and returns what should happen as [`Effect`]s. It
//! never sends, saves, notifies or redraws itself; the UI shell carries the
//! effects out. That makes every rule here testable with plain values.
//!
//! Known debt until the storage split (step 7): [`Store`] still lives in
//! `data.rs` next to its SQLite code. The session only uses its in-memory
//! methods; it must never call `Store::load`, `persist` or `clear`.

use std::collections::HashSet;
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
    /// Start polling [`Session::sync_finished`] once a second.
    WatchSync,
    /// (Re)start the typing-expiry timer for this sender; when it fires the
    /// shell applies `WaEvent::Typing { typing: false, recording: false, .. }`.
    ExpireTypingLater { chat: Jid, sender: Jid },
    /// Cancel that timer (they stopped typing on their own).
    CancelTypingExpiry { chat: Jid, sender: Jid },
    /// Cached views to rebuild. Always emitted last; the shell then redraws.
    Redraw { chat_list: bool, conversation: bool },

    // UI-owned follow-ups: the session has done its part, the shell does the rest.
    /// Answer to a number lookup (the shell checks it is the one it asked about).
    NumberChecked { number: String, jid: Option<Jid> },
    /// Fresh group details for an open group panel.
    GroupInfo(GroupInfo),
    /// We left this group: close its panel.
    GroupLeft(Jid),
    /// A download finished (`path`) or failed (`None`); the store is updated.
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
        }
    }

    /// Handles one event from WhatsApp. See the module docs.
    pub fn apply(&mut self, event: WaEvent, ctx: &Ctx) -> Vec<Effect> {
        // Work out up front which cached views this event invalidates.
        let selected = ctx.selected.as_ref();
        let (chat_list, conversation) = match &event {
            WaEvent::Qr(_) | WaEvent::Paired | WaEvent::Connected | WaEvent::Disconnected => {
                (false, false)
            }
            WaEvent::Me(_) => (true, true),
            WaEvent::Deleted { chat, .. }
            | WaEvent::Edited { chat, .. }
            | WaEvent::Removed { chat, .. }
            | WaEvent::ChatCleared { chat, .. } => (true, selected == Some(chat)),
            WaEvent::Profile { .. } => (false, false),
            WaEvent::GroupCreated { .. } | WaEvent::GroupLeft { .. } | WaEvent::GroupInfo(_) => {
                (true, true)
            }
            WaEvent::NumberChecked { .. } | WaEvent::Notice(_) | WaEvent::InviteLink { .. } => {
                (false, false)
            }
            WaEvent::Reaction { chat, .. } => (false, selected == Some(chat)),
            WaEvent::LoggedOut
            | WaEvent::History { .. }
            | WaEvent::Names(..)
            | WaEvent::Aliases(_) => (true, true),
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
                effects.push(Effect::WatchSync);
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
                self.avatars_requested.clear();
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
                    effects.push(if typing {
                        Effect::ExpireTypingLater { chat, sender }
                    } else {
                        Effect::CancelTypingExpiry { chat, sender }
                    });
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
        effects.push(Effect::Redraw { chat_list, conversation });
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

    /// While syncing: has history gone quiet long enough to leave the sync
    /// screen? `None` when not syncing (stop polling).
    pub fn sync_finished(&self, at: Instant) -> Option<bool> {
        let Link::Syncing(sync) = &self.link else { return None };
        let done = match sync.last_chunk {
            Some(last) => at.duration_since(last) > SYNC_IDLE,
            None => at.duration_since(sync.started) > SYNC_NO_START,
        };
        Some(done)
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
        effects.push(Effect::Redraw { chat_list: false, conversation: false });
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
