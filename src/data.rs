//! Chat store: every chat and message WPUI has seen, persisted as JSON.
//!
//! WhatsApp only sends chat history once, right after linking, so WPUI keeps
//! its own copy in `~/Library/Application Support/wpui/chats.json`.

use std::collections::HashMap;
use std::path::PathBuf;

use chrono::{Datelike, Local, TimeZone};
use gpui::{Rgba, rgb};
use serde::{Deserialize, Serialize};

use crate::wa::{HistoryChat, NameKind, WaMessage};

pub fn data_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let dir = home.join("Library/Application Support/wpui");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// `~/Library/Application Support/wpui/media/<what>/<chat>/`, created on demand.
pub fn media_dir(what: &str, chat: &str) -> PathBuf {
    let dir = data_dir().join("media").join(what).join(file_stem(chat));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// A file-system-safe version of a WhatsApp id.
pub fn file_stem(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect()
}

/// Where a message's downloaded media file lives.
pub fn media_file_path(chat: &str, id: &str, media: &Media) -> PathBuf {
    let ext = media
        .file_name
        .as_deref()
        .and_then(|n| n.rsplit_once('.').map(|(_, e)| e.to_lowercase()))
        .filter(|e| e.len() <= 5 && e.chars().all(|c| c.is_ascii_alphanumeric()))
        .or_else(|| media.mimetype.as_deref().and_then(ext_for_mime).map(str::to_string))
        .unwrap_or_else(|| "bin".into());
    media_dir("files", chat).join(format!("{}.{ext}", file_stem(id)))
}

/// How a file picked for sending goes out: photos and MP4s as media,
/// everything else as a document.
pub fn kind_for_path(path: &std::path::Path) -> MediaKind {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "webp" => MediaKind::Image,
        "mp4" | "m4v" => MediaKind::Video,
        _ => MediaKind::Document,
    }
}

pub fn mime_for_path(path: &std::path::Path) -> String {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "ogg" | "opus" => "audio/ogg",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "txt" | "md" => "text/plain",
        "csv" => "text/csv",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
    .to_string()
}

fn ext_for_mime(mime: &str) -> Option<&'static str> {
    let mime = mime.split(';').next()?.trim();
    Some(match mime {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "video/mp4" => "mp4",
        "video/3gpp" => "3gp",
        "audio/ogg" => "ogg",
        "audio/mpeg" => "mp3",
        "audio/mp4" => "m4a",
        "audio/aac" => "aac",
        "application/pdf" => "pdf",
        _ => return None,
    })
}

fn store_path() -> PathBuf {
    data_dir().join("chats.json")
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

/// Byte ranges of the URLs in `text` (http(s)://… and www.…), without
/// trailing punctuation that belongs to the sentence.
pub fn find_links(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut links = Vec::new();
    let mut start = None;
    let bytes = text.as_bytes();
    for (i, c) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
        if c.is_whitespace() {
            if let Some(s) = start.take() {
                let mut word = &text[s..i];
                let lead = word.len() - word.trim_start_matches(['(', '<', '[', '"', '\'']).len();
                word = &word[lead..];
                let lower = word.to_ascii_lowercase();
                if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("www.") {
                    let mut end = word.len();
                    while end > 0 {
                        let last = word[..end].chars().next_back().unwrap_or(' ');
                        let unbalanced_paren = last == ')' && word[..end].matches('(').count() < word[..end].matches(')').count();
                        if ".,!?;:'\"]}>".contains(last) || unbalanced_paren {
                            end -= last.len_utf8();
                        } else {
                            break;
                        }
                    }
                    // Needs something after the scheme to be a link.
                    if end > 8 || (lower.starts_with("www.") && end > 4) {
                        links.push(s + lead..s + lead + end);
                    }
                }
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    let _ = bytes;
    links
}

/// What to open for a detected link (`www.` gets https).
pub fn link_target(url: &str) -> String {
    if url.to_ascii_lowercase().starts_with("www.") { format!("https://{url}") } else { url.to_string() }
}

/// `example.com` from a URL, for display.
pub fn link_domain(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split(['/', '?', '#']).next().unwrap_or(rest).trim_start_matches("www.").to_string()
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
    #[serde(skip)]
    pub typing: bool,
}

impl Chat {
    fn new(jid: String) -> Self {
        Self {
            jid,
            name: None,
            push_name: None,
            messages: Vec::new(),
            unread: 0,
            avatar: None,
            avatar_checked: 0,
            typing: false,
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

    pub fn avatar_color(&self) -> Rgba {
        const PALETTE: [u32; 10] = [
            0x25a18e, 0x7c3aed, 0xe76f51, 0x2a9d8f, 0xd97706, 0x0ea5e9, 0xdb2777, 0x475569,
            0x65a30d, 0xc2410c,
        ];
        let hash = self.jid.bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
        rgb(PALETTE[hash as usize % PALETTE.len()])
    }

    pub fn last_timestamp(&self) -> i64 {
        self.messages.last().map(|m| m.timestamp).unwrap_or(0)
    }

    /// Inserts a message, ignoring duplicates (history and live traffic overlap)
    /// and keeping the list in time order. Returns whether it was new.
    fn insert(&mut self, message: Message) -> bool {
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

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Store {
    chats: HashMap<String, Chat>,
    /// Everyone we know a name for, chat or not (group members included).
    #[serde(default)]
    contacts: HashMap<String, Contact>,
    /// WhatsApp's private per-user ids (`…@lid`) → phone-number JIDs.
    #[serde(default)]
    aliases: HashMap<String, String>,
    /// Our own JIDs.
    #[serde(default)]
    me: Vec<String>,
    /// Our own display name and profile picture.
    #[serde(default)]
    me_name: Option<String>,
    #[serde(default)]
    me_avatar: Option<PathBuf>,
    /// The emoji in the quick reaction bar, in order (empty: defaults).
    #[serde(default)]
    quick_reactions: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Contact {
    /// The name saved in your phone's address book.
    #[serde(default)]
    pub saved: Option<String>,
    /// The name the person chose for themselves.
    #[serde(default)]
    pub push: Option<String>,
}

/// How to label someone in a group.
pub struct SenderName {
    /// Saved name, or `~push name` (WhatsApp's marker for "not in your contacts").
    pub name: String,
    /// Their number, shown beside a push name so look-alikes can be told apart.
    pub phone: Option<String>,
    /// Stable key for picking their colour.
    pub key: String,
}

/// WhatsApp sends a masked number (`+91••••••33`) instead of a name for
/// members who hide their phone number; that's not a name.
pub fn is_real_name(name: &str) -> bool {
    let name = name.trim();
    // Masks have been seen with •, ∙ and ·, so reject any bullet-like dot.
    const MASKS: &[char] = &['•', '∙', '·', '●', '⋅', '*'];
    !name.is_empty()
        && !name.contains(MASKS)
        && !name.chars().all(|c| c.is_ascii_digit() || "+-() ".contains(c))
}

/// The existing name unless it's missing or masked and the other one is real.
fn better_name(existing: Option<String>, other: Option<String>) -> Option<String> {
    match (&existing, &other) {
        (Some(e), _) if is_real_name(e) => existing,
        (_, Some(o)) if is_real_name(o) => other,
        _ => existing.or(other),
    }
}

/// `123:4@s.whatsapp.net` → `123@s.whatsapp.net` (drop the device part).
fn bare(jid: &str) -> String {
    match jid.split_once('@') {
        Some((user, server)) => format!("{}@{server}", user.split(':').next().unwrap_or(user)),
        None => jid.to_string(),
    }
}

impl Store {
    pub fn load() -> Self {
        let mut store: Self = std::fs::read(store_path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        // Stores written before the contact book existed kept names on chats.
        for chat in store.chats.values().filter(|c| !c.is_group()) {
            let contact = store.contacts.entry(chat.jid.clone()).or_default();
            if contact.saved.as_deref().is_none_or(|n| !is_real_name(n)) {
                contact.saved = chat.name.clone().filter(|n| is_real_name(n));
            }
            if contact.push.as_deref().is_none_or(|n| !is_real_name(n)) {
                contact.push = chat.push_name.clone().filter(|n| is_real_name(n));
            }
        }
        store
    }

    /// Serializes on the caller's thread; write the bytes wherever is convenient.
    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    pub fn write(bytes: &[u8]) {
        let path = store_path();
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(tmp, path);
        }
    }

    pub fn clear() {
        let _ = std::fs::remove_file(store_path());
    }

    pub fn get(&self, jid: &str) -> Option<&Chat> {
        self.chats.get(jid)
    }

    pub fn get_mut(&mut self, jid: &str) -> Option<&mut Chat> {
        self.chats.get_mut(jid)
    }

    fn entry(&mut self, jid: &str) -> &mut Chat {
        self.chats.entry(jid.to_string()).or_insert_with(|| Chat::new(jid.to_string()))
    }

    /// Chats ordered by most recent activity, empty ones last.
    pub fn sorted(&self) -> Vec<&Chat> {
        let mut chats: Vec<&Chat> = self.chats.values().collect();
        chats.sort_by(|a, b| b.last_timestamp().cmp(&a.last_timestamp()).then(a.jid.cmp(&b.jid)));
        chats
    }

    /// Chats whose profile picture hasn't been checked in the last day.
    pub fn stale_avatars(&self) -> Vec<String> {
        let cutoff = now() - 24 * 60 * 60;
        let mut chats: Vec<&Chat> = self
            .chats
            .values()
            .filter(|c| c.avatar_checked < cutoff || c.avatar.as_ref().is_some_and(|p| !p.exists()))
            .collect();
        // Most recently active first, so the visible rows fill in first.
        chats.sort_by_key(|c| std::cmp::Reverse(c.last_timestamp()));
        chats.into_iter().map(|c| c.jid.clone()).collect()
    }

    pub fn set_avatar(&mut self, jid: &str, path: Option<PathBuf>) {
        if let Some(chat) = self.chats.get_mut(jid) {
            chat.avatar = path;
            chat.avatar_checked = now();
        }
    }

    /// (chats with messages, total messages) — for the sync progress screen.
    pub fn stats(&self) -> (usize, usize) {
        let chats = self.chats.values().filter(|c| !c.messages.is_empty()).count();
        let messages = self.chats.values().map(|c| c.messages.len()).sum();
        (chats, messages)
    }

    /// People to start a chat with or add to a group: everyone with a name and
    /// a phone number, best names first, filtered by `query`.
    pub fn contact_list(&self, query: &str) -> Vec<(String, String)> {
        let query = query.to_lowercase();
        let digits: String = query.chars().filter(|c| c.is_ascii_digit()).collect();
        let mut list: Vec<(String, String)> = self
            .contacts
            .iter()
            .filter(|(jid, _)| jid.ends_with("@s.whatsapp.net") && !self.is_me(jid))
            .filter_map(|(jid, c)| {
                let name = c
                    .saved
                    .clone()
                    .filter(|n| is_real_name(n))
                    .or_else(|| c.push.clone().filter(|n| is_real_name(n)).map(|n| format!("~ {n}")))?;
                Some((jid.clone(), name))
            })
            .filter(|(jid, name)| {
                query.is_empty()
                    || name.to_lowercase().contains(&query)
                    || (!digits.is_empty() && jid.contains(&digits))
            })
            .collect();
        // Saved contacts before "~" names, then alphabetical.
        list.sort_by(|a, b| a.1.starts_with('~').cmp(&b.1.starts_with('~')).then(a.1.to_lowercase().cmp(&b.1.to_lowercase())));
        list
    }

    /// Makes sure a chat exists (for starting a new conversation).
    pub fn ensure_chat(&mut self, jid: &str) {
        let name = self.contacts.get(jid).and_then(|c| c.saved.clone().or(c.push.clone()));
        let chat = self.entry(jid);
        if chat.name.is_none() {
            chat.name = name.filter(|n| is_real_name(n));
        }
    }

    /// Forgets downloaded media files (they can be fetched again while the
    /// server still has them). Previews embedded in messages are kept.
    pub fn forget_downloads(&mut self) {
        for chat in self.chats.values_mut() {
            for m in &mut chat.messages {
                if let Some(media) = &mut m.media {
                    media.file = None;
                }
            }
        }
    }

    /// Forgets cached profile pictures so they're fetched again.
    pub fn forget_avatars(&mut self) {
        for chat in self.chats.values_mut() {
            chat.avatar = None;
            chat.avatar_checked = 0;
        }
        self.me_avatar = None;
    }

    pub fn has_chats(&self) -> bool {
        !self.chats.is_empty()
    }

    pub fn total_unread(&self) -> usize {
        self.chats.values().map(|c| c.unread).sum()
    }

    /// Adds a live message. Returns whether it was new.
    pub fn add_live(&mut self, m: WaMessage, chat_is_open: bool) -> bool {
        if let Some(alias) = m.sender_alias.clone() {
            self.add_aliases(vec![alias]);
        }
        if let (Some(sender), Some(name)) = (&m.sender_jid, &m.sender_name) {
            self.learn_push_name(sender, name);
        }
        let chat = self.entry(&m.chat);
        if !m.from_me && !chat.is_group()
            && let Some(name) = &m.sender_name
        {
            chat.push_name = Some(name.clone());
        }
        chat.typing = false;
        let incoming = !m.from_me;
        let new = chat.insert(m.into());
        if new && incoming && !chat_is_open {
            chat.unread += 1;
        }
        if new && !incoming {
            // Replying from the phone means we've read the chat.
            chat.unread = 0;
        }
        new
    }

    pub fn add_history(&mut self, h: HistoryChat) {
        for m in &h.messages {
            if let (Some(sender), Some(name)) = (&m.sender_jid, &m.sender_name) {
                self.learn_push_name(sender, name);
            }
        }
        // The same person can have two threads (number and private id) with
        // different names on each; a real name beats a masked number.
        if let Some(name) = h.name.as_deref().filter(|n| is_real_name(n))
            && !h.chat.ends_with("@g.us")
        {
            let key = self.canonical(&h.chat);
            let contact = self.contacts.entry(key).or_default();
            if contact.push.as_deref().is_none_or(|n| !is_real_name(n)) {
                contact.push = Some(name.to_string());
            }
        }
        let chat = self.entry(&h.chat);
        if chat.name.as_deref().is_none_or(|n| !is_real_name(n)) && h.name.is_some() {
            chat.name = h.name;
        }
        chat.unread = chat.unread.max(h.unread);
        for m in h.messages {
            chat.insert(m.into());
        }
    }

    pub fn quick_reactions(&self) -> Vec<String> {
        if self.quick_reactions.is_empty() {
            crate::emoji::DEFAULT_QUICK.iter().map(|e| e.to_string()).collect()
        } else {
            self.quick_reactions.clone()
        }
    }

    /// Adds or removes an emoji from the quick bar. Returns false when the
    /// bar is full or it's the last one left.
    pub fn toggle_quick_reaction(&mut self, emoji: &str) -> bool {
        let mut quick = self.quick_reactions();
        if let Some(pos) = quick.iter().position(|e| e == emoji) {
            if quick.len() == 1 {
                return false;
            }
            quick.remove(pos);
        } else if quick.len() >= crate::emoji::MAX_QUICK {
            return false;
        } else {
            quick.push(emoji.to_string());
        }
        self.quick_reactions = quick;
        true
    }

    pub fn set_profile(&mut self, name: String, avatar: Option<PathBuf>) {
        if !name.trim().is_empty() {
            self.me_name = Some(name);
        }
        if avatar.is_some() {
            self.me_avatar = avatar;
        }
    }

    /// (name, phone number, picture) of the linked account.
    pub fn profile(&self) -> (Option<String>, Option<String>, Option<PathBuf>) {
        let phone = self
            .me
            .iter()
            .find_map(|j| j.strip_suffix("@s.whatsapp.net"))
            .map(|n| format!("+{n}"));
        (self.me_name.clone(), phone, self.me_avatar.clone().filter(|p| p.exists()))
    }

    pub fn set_me(&mut self, jids: Vec<String>) {
        self.me = jids.iter().map(|j| bare(j)).collect();
    }

    pub fn is_me(&self, jid: &str) -> bool {
        let jid = bare(jid);
        self.me.contains(&jid) || self.me.contains(&self.canonical(&jid))
    }

    /// The phone-number JID for `jid` when we know it, else `jid` itself.
    pub fn canonical(&self, jid: &str) -> String {
        let jid = bare(jid);
        self.aliases.get(&jid).cloned().unwrap_or(jid)
    }

    pub fn add_aliases(&mut self, pairs: Vec<(String, String)>) {
        for (lid, pn) in pairs {
            let (lid, pn) = (bare(&lid), bare(&pn));
            // Names learnt under the private id move over to the number.
            if let Some(contact) = self.contacts.remove(&lid) {
                let entry = self.contacts.entry(pn.clone()).or_default();
                entry.saved = better_name(entry.saved.take(), contact.saved);
                entry.push = better_name(entry.push.take(), contact.push);
            }
            self.aliases.insert(lid, pn);
        }
    }

    fn learn_push_name(&mut self, jid: &str, name: &str) {
        if !is_real_name(name) {
            return;
        }
        let key = self.canonical(jid);
        self.contacts.entry(key).or_default().push = Some(name.to_string());
    }

    /// Best label for a group message's sender.
    pub fn sender_name(&self, sender_jid: &str, fallback_push: Option<&str>) -> SenderName {
        let key = self.canonical(sender_jid);
        let phone = key
            .strip_suffix("@s.whatsapp.net")
            .map(|user| format!("+{user}"));
        let contact = self.contacts.get(&key);
        if let Some(saved) = contact.and_then(|c| c.saved.clone()).filter(|n| is_real_name(n)) {
            return SenderName { name: saved, phone: None, key };
        }
        let push = contact
            .and_then(|c| c.push.clone())
            .filter(|n| is_real_name(n))
            .or(fallback_push.filter(|n| is_real_name(n)).map(str::to_string));
        if let Some(push) = push {
            return SenderName { name: format!("~ {push}"), phone, key };
        }
        match phone {
            Some(phone) => SenderName { name: phone, phone: None, key },
            None => SenderName { name: "Unknown member".into(), phone: None, key },
        }
    }

    pub fn set_names(&mut self, kind: NameKind, names: Vec<(String, String)>) {
        for (jid, name) in names {
            if !is_real_name(&name) && !jid.ends_with("@g.us") {
                continue;
            }
            let contact = self.contacts.entry(self.canonical(&jid)).or_default();
            let slot = match kind {
                NameKind::Saved => &mut contact.saved,
                NameKind::Push => &mut contact.push,
            };
            if is_real_name(&name) || slot.as_deref().is_none_or(|n| !is_real_name(n)) {
                *slot = Some(name.clone());
            }
            // Push names alone shouldn't create chats for every contact.
            if kind == NameKind::Push && !self.chats.contains_key(&jid) {
                continue;
            }
            let chat = self.entry(&jid);
            match kind {
                NameKind::Saved => chat.name = Some(name),
                NameKind::Push => chat.push_name = Some(name),
            }
        }
    }

    pub fn add_local(&mut self, jid: &str, message: Message) {
        self.entry(jid).insert(message);
    }

    pub fn set_delivery(&mut self, jid: &str, ids: &[String], delivery: Delivery) -> bool {
        let Some(chat) = self.chats.get_mut(jid) else { return false };
        let mut changed = false;
        for m in chat.messages.iter_mut().filter(|m| m.from_me && ids.contains(&m.id)) {
            // Receipts can arrive out of order; never downgrade.
            if rank(delivery) > rank(m.delivery) {
                m.delivery = delivery;
                changed = true;
            }
        }
        changed
    }

    /// Sets (or with an empty emoji, clears) `sender`'s reaction on a message.
    pub fn apply_reaction(&mut self, chat: &str, target: &str, sender: &str, emoji: &str) -> bool {
        let sender = if sender == ME { ME.to_string() } else { self.canonical(sender) };
        let Some(message) = self
            .chats
            .get_mut(chat)
            .and_then(|c| c.messages.iter_mut().rev().find(|m| m.id == target))
        else {
            return false;
        };
        message.reactions.retain(|r| r.sender != sender);
        if !emoji.is_empty() {
            message.reactions.push(Reaction { sender, emoji: emoji.to_string() });
        }
        true
    }

    pub fn message(&self, chat: &str, id: &str) -> Option<&Message> {
        self.chats.get(chat)?.messages.iter().rev().find(|m| m.id == id)
    }

    pub fn media_mut(&mut self, jid: &str, id: &str) -> Option<&mut Media> {
        self.chats
            .get_mut(jid)?
            .messages
            .iter_mut()
            .rev()
            .find(|m| m.id == id)?
            .media
            .as_mut()
    }

    pub fn confirm_sent(&mut self, jid: &str, local_id: &str, id: String) {
        if let Some(m) = self
            .chats
            .get_mut(jid)
            .and_then(|c| c.messages.iter_mut().find(|m| m.id == local_id))
        {
            m.id = id;
            if m.delivery == Delivery::Pending {
                m.delivery = Delivery::Sent;
            }
        }
    }

    pub fn fail_sent(&mut self, jid: &str, local_id: &str) {
        if let Some(m) = self
            .chats
            .get_mut(jid)
            .and_then(|c| c.messages.iter_mut().find(|m| m.id == local_id))
        {
            m.delivery = Delivery::Failed;
        }
    }
}

fn rank(d: Delivery) -> u8 {
    match d {
        Delivery::Failed => 0,
        Delivery::Pending => 1,
        Delivery::Sent => 2,
        Delivery::Delivered => 3,
        Delivery::Read => 4,
    }
}

// ------------------------------------------------------------------- time

pub fn now() -> i64 {
    Local::now().timestamp()
}

/// "14:05", "Yesterday", "Monday" or "12/03/2026", like the chat list in WhatsApp.
pub fn list_time(ts: i64) -> String {
    let Some(t) = Local.timestamp_opt(ts, 0).single() else { return String::new() };
    let today = Local::now().date_naive();
    let days = (today - t.date_naive()).num_days();
    match days {
        0 => t.format("%H:%M").to_string(),
        1 => "Yesterday".into(),
        2..=6 => t.format("%A").to_string(),
        _ => t.format("%d/%m/%Y").to_string(),
    }
}

pub fn bubble_time(ts: i64) -> String {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|t| t.format("%H:%M").to_string())
        .unwrap_or_default()
}

/// Label for the date chip above a day's messages.
pub fn day_label(ts: i64) -> String {
    let Some(t) = Local.timestamp_opt(ts, 0).single() else { return String::new() };
    let today = Local::now().date_naive();
    match (today - t.date_naive()).num_days() {
        0 => "TODAY".into(),
        1 => "YESTERDAY".into(),
        2..=6 => t.format("%A").to_string().to_uppercase(),
        _ if t.year() == today.year() => t.format("%-d %B").to_string(),
        _ => t.format("%-d %B %Y").to_string(),
    }
}

pub fn same_day(a: i64, b: i64) -> bool {
    let day = |ts| Local.timestamp_opt(ts, 0).single().map(|t| t.date_naive());
    day(a) == day(b)
}
