//! The app's shared data: chats, messages, media and what the WhatsApp side
//! reports. Plain data with no GPUI, SQLite or whatsapp-rust, so both the
//! store and the WhatsApp adapter can depend on it without depending on each
//! other.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// A message as the UI sees it.
#[derive(Clone, Debug)]
pub struct WaMessage {
    /// Canonical chat id (phone-number JID for people, `@g.us` for groups).
    pub chat: String,
    pub id: String,
    pub from_me: bool,
    pub text: String,
    /// Unix seconds.
    pub timestamp: i64,
    pub delivery: Delivery,
    /// Sender's push name (their own display name), when they're not us.
    pub sender_name: Option<String>,
    /// Sender JID in groups; needed to send read receipts there.
    pub sender_jid: Option<String>,
    /// (private id, phone-number JID) for the sender, when learnt.
    pub sender_alias: Option<(String, String)>,
    pub media: Option<Media>,
    pub quote: Option<Quote>,
    pub reactions: Vec<Reaction>,
    pub link: Option<LinkPreview>,
    /// Deleted for everyone before we saw it (history).
    pub deleted: bool,
}

#[derive(Clone, Debug)]
pub struct HistoryChat {
    pub chat: String,
    pub name: Option<String>,
    pub unread: usize,
    pub messages: Vec<WaMessage>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameKind {
    /// Saved contact name or group subject: always wins.
    Saved,
    /// The contact's self-chosen push name: used only until a saved name arrives.
    Push,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Delivery {
    /// Queued locally, not yet accepted by the server.
    Pending,
    Sent,
    Delivered,
    Read,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaKind {
    Image,
    Video,
    /// A short looping video, shown like an image.
    Gif,
    Sticker,
    /// A voice note (push-to-talk).
    Voice,
    Audio,
    Document,
    Location,
}


/// What the WhatsApp CDN needs to hand back (and decrypt) a media file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaSource {
    pub direct_path: String,
    pub media_key: Vec<u8>,
    pub file_sha256: Vec<u8>,
    pub file_enc_sha256: Vec<u8>,
    pub file_length: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Media {
    pub kind: MediaKind,
    #[serde(default)]
    pub mimetype: Option<String>,
    #[serde(default)]
    pub file_name: Option<String>,
    #[serde(default)]
    pub file_length: Option<u64>,
    #[serde(default)]
    pub seconds: Option<u32>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub caption: Option<String>,
    /// Location messages.
    #[serde(default)]
    pub latitude: Option<f64>,
    #[serde(default)]
    pub longitude: Option<f64>,
    /// Small preview shipped inside the message itself (shown instantly).
    #[serde(default)]
    pub thumbnail: Option<PathBuf>,
    /// The downloaded file, once fetched.
    #[serde(default)]
    pub file: Option<PathBuf>,
    #[serde(default)]
    pub source: Option<MediaSource>,
    /// The CDN no longer has it (old media expires).
    #[serde(default)]
    pub unavailable: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub text: String,
    pub timestamp: i64,
    pub from_me: bool,
    pub delivery: Delivery,
    #[serde(default)]
    pub sender_name: Option<String>,
    #[serde(default)]
    pub sender_jid: Option<String>,
    #[serde(default)]
    pub media: Option<Media>,
    /// The message this one replies to.
    #[serde(default)]
    pub quote: Option<Quote>,
    #[serde(default)]
    pub reactions: Vec<Reaction>,
    /// Preview the sender's app attached to a shared link.
    #[serde(default)]
    pub link: Option<LinkPreview>,
    /// Deleted for everyone: shown as a placeholder, content gone.
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub edited: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LinkPreview {
    pub url: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub thumbnail: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Quote {
    pub id: String,
    /// Who wrote the quoted message (`None`: we did).
    pub sender_jid: Option<String>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reaction {
    /// `"me"` for our own reaction, otherwise the reactor's JID.
    pub sender: String,
    pub emoji: String,
}

/// Our own entry in reaction lists.
pub const ME: &str = "me";

impl From<WaMessage> for Message {
    fn from(m: WaMessage) -> Self {
        Self {
            id: m.id,
            text: m.text,
            timestamp: m.timestamp,
            from_me: m.from_me,
            delivery: m.delivery,
            sender_name: m.sender_name,
            sender_jid: m.sender_jid,
            media: m.media,
            quote: m.quote,
            reactions: m.reactions,
            link: m.link,
            deleted: m.deleted,
            edited: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Chat {
    pub jid: String,
    /// Saved contact name or group subject.
    #[serde(default)]
    pub name: Option<String>,
    /// The person's own display name; a fallback when there's no saved name.
    #[serde(default)]
    pub push_name: Option<String>,
    pub messages: Vec<Message>,
    pub unread: usize,
    /// Cached profile picture, if the chat has one.
    #[serde(default)]
    pub avatar: Option<PathBuf>,
    /// When the profile picture was last checked (unix seconds; 0 = never).
    #[serde(default)]
    pub avatar_checked: i64,
    /// People currently composing in this chat (ephemeral, not persisted).
    #[serde(skip)]
    pub typing: Vec<TypingWho>,
}

/// Someone composing (or recording a voice note) in a chat.
#[derive(Clone, Debug)]
pub struct TypingWho {
    pub jid: String,
    pub recording: bool,
}

impl Chat {
    pub(crate) fn new(jid: String) -> Self {
        Self {
            jid,
            name: None,
            push_name: None,
            messages: Vec::new(),
            unread: 0,
            avatar: None,
            avatar_checked: 0,
            typing: Vec::new(),
        }
    }

    /// Adds or clears `sender`'s composing state.
    pub fn set_typing(&mut self, sender: String, typing: bool, recording: bool) {
        self.typing.retain(|t| t.jid != sender);
        if typing {
            self.typing.push(TypingWho { jid: sender, recording });
        }
    }

    pub fn is_group(&self) -> bool {
        self.jid.ends_with("@g.us")
    }

    pub fn display_name(&self) -> String {
        if let Some(name) = self.name.as_ref().or(self.push_name.as_ref()) {
            return name.clone();
        }
        let user = self.jid.split('@').next().unwrap_or(&self.jid);
        if self.jid.ends_with("@s.whatsapp.net") {
            format!("+{user}")
        } else if self.is_group() {
            "Group".into()
        } else {
            "Unknown contact".into()
        }
    }

    pub fn initials(&self) -> String {
        let name = self.display_name();
        if name.starts_with('+') {
            return "#".into();
        }
        name.split_whitespace()
            .filter_map(|w| w.chars().find(|c| c.is_alphanumeric()))
            .take(2)
            .collect::<String>()
            .to_uppercase()
    }

    pub fn last_timestamp(&self) -> i64 {
        self.messages.last().map(|m| m.timestamp).unwrap_or(0)
    }

    /// Inserts a message, ignoring duplicates (history and live traffic overlap)
    /// and keeping the list in time order. Returns whether it was new.
    pub(crate) fn insert(&mut self, message: Message) -> bool {
        if let Some(existing) = self.messages.iter_mut().rev().find(|m| m.id == message.id) {
            // Seen before. Messages saved by older versions lack media
            // details; take them from the fresh copy (e.g. after a re-link).
            if existing.media.is_none() && message.media.is_some() {
                existing.media = message.media;
            }
            if existing.quote.is_none() && message.quote.is_some() {
                existing.quote = message.quote;
            }
            if existing.reactions.is_empty() && !message.reactions.is_empty() {
                existing.reactions = message.reactions;
            }
            if existing.link.is_none() && message.link.is_some() {
                existing.link = message.link;
            }
            return false;
        }
        let at = self.messages.partition_point(|m| m.timestamp <= message.timestamp);
        self.messages.insert(at, message);
        true
    }

    /// Incoming messages that still need a read receipt: the last `unread` ones.
    pub fn unread_receipts(&self) -> Vec<(String, Option<String>)> {
        self.messages
            .iter()
            .rev()
            .filter(|m| !m.from_me)
            .take(self.unread)
            .map(|m| (m.id.clone(), m.sender_jid.clone()))
            .collect()
    }
}
