//! Chat store: every chat and message WPUI has seen, persisted in SQLite.
//!
//! WhatsApp only sends chat history once, right after linking, so WPUI keeps
//! its own copy in `~/Library/Application Support/wpui/chats.db`. An older
//! `chats.json` is imported once on first launch after the switch.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use chrono::{Datelike, Local, TimeZone};
use gpui::{Rgba, rgb};
use rusqlite::{Connection, OptionalExtension, params};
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
    mime_guess::from_path(path).first_or_octet_stream().essence_str().to_string()
}

fn ext_for_mime(mime: &str) -> Option<&'static str> {
    let mime = mime.split(';').next()?.trim();
    let exts = mime_guess::get_mime_extensions_str(mime)?;
    // Prefer the short forms WhatsApp and macOS expect over obscure aliases
    // (mime_guess lists "jfif" before "jpg", "mp4a" for audio/mp4, etc.).
    const PREFERRED: &[&str] = &[
        "jpg", "png", "webp", "gif", "mp4", "3gp", "mov", "ogg", "mp3", "m4a", "aac", "pdf",
    ];
    for preferred in PREFERRED {
        if exts.iter().any(|e| e == preferred) {
            return Some(preferred);
        }
    }
    exts.first().copied()
}

fn db_path() -> PathBuf {
    data_dir().join("chats.db")
}

fn json_legacy_path() -> PathBuf {
    data_dir().join("chats.json")
}

fn open_db_at(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA foreign_keys = ON;
        CREATE TABLE IF NOT EXISTS meta (
            key TEXT PRIMARY KEY NOT NULL,
            value TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS contacts (
            jid TEXT PRIMARY KEY NOT NULL,
            saved TEXT,
            push TEXT
        );
        CREATE TABLE IF NOT EXISTS aliases (
            lid TEXT PRIMARY KEY NOT NULL,
            pn TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS chats (
            jid TEXT PRIMARY KEY NOT NULL,
            name TEXT,
            push_name TEXT,
            unread INTEGER NOT NULL DEFAULT 0,
            avatar TEXT,
            avatar_checked INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS messages (
            chat_jid TEXT NOT NULL,
            id TEXT NOT NULL,
            timestamp INTEGER NOT NULL,
            payload TEXT NOT NULL,
            PRIMARY KEY (chat_jid, id),
            FOREIGN KEY (chat_jid) REFERENCES chats(jid) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS messages_chat_ts ON messages(chat_jid, timestamp);
        ",
    )?;
    Ok(conn)
}

fn path_to_text(path: Option<&Path>) -> Option<String> {
    path.map(|p| p.to_string_lossy().into_owned())
}

fn text_to_path(text: Option<String>) -> Option<PathBuf> {
    text.filter(|s| !s.is_empty()).map(PathBuf::from)
}

fn meta_get(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| r.get(0))
        .optional()
}

fn meta_set(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO meta(key, value) VALUES(?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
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

/// Byte ranges of the URLs in `text` (http(s)://… and www.…), without
/// trailing punctuation that belongs to the sentence.
pub fn find_links(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut finder = linkify::LinkFinder::new();
    finder.kinds(&[linkify::LinkKind::Url, linkify::LinkKind::Email]);
    // Match `www.` and bare domains the way WhatsApp does, not only http(s).
    finder.url_must_have_scheme(false);
    finder
        .links(text)
        .map(|link| link.start()..link.end())
        .collect()
}

/// What to open for a detected link (`www.` / bare host get https; emails get mailto).
pub fn link_target(url: &str) -> String {
    let lower = url.to_ascii_lowercase();
    if lower.contains('@') && !lower.contains("://") && !lower.starts_with("mailto:") {
        format!("mailto:{url}")
    } else if lower.starts_with("www.") || (!lower.contains("://") && !lower.starts_with("mailto:")) {
        format!("https://{url}")
    } else {
        url.to_string()
    }
}

/// `example.com` from a URL, for display.
pub fn link_domain(url: &str) -> String {
    let url = url.strip_prefix("mailto:").unwrap_or(url);
    if url.contains('@') && !url.contains("://") {
        return url.to_string();
    }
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
    fn new(jid: String) -> Self {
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
        let mut store = if db_path().exists() {
            Self::load_from(&db_path()).unwrap_or_else(|e| {
                eprintln!("wpui: failed to read chats.db: {e}");
                Self::default()
            })
        } else if let Some(legacy) = Self::load_json_legacy() {
            // One-shot import from the old monolithic JSON file.
            if let Err(e) = legacy.persist() {
                eprintln!("wpui: failed to migrate chats.json → chats.db: {e}");
            } else {
                let bak = json_legacy_path().with_extension("json.bak");
                let _ = std::fs::rename(json_legacy_path(), bak);
            }
            legacy
        } else {
            Self::default()
        };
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

    fn load_json_legacy() -> Option<Self> {
        let bytes = std::fs::read(json_legacy_path()).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// Loads a store from a SQLite file at `path` (tests use a temp dir).
    fn load_from(path: &Path) -> rusqlite::Result<Self> {
        let conn = open_db_at(path)?;
        let mut store = Self::default();

        if let Some(me) = meta_get(&conn, "me")? {
            store.me = serde_json::from_str(&me).unwrap_or_default();
        }
        store.me_name = meta_get(&conn, "me_name")?;
        store.me_avatar = text_to_path(meta_get(&conn, "me_avatar")?);
        if let Some(quick) = meta_get(&conn, "quick_reactions")? {
            store.quick_reactions = serde_json::from_str(&quick).unwrap_or_default();
        }

        {
            let mut stmt = conn.prepare("SELECT jid, saved, push FROM contacts")?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    Contact {
                        saved: r.get(1)?,
                        push: r.get(2)?,
                    },
                ))
            })?;
            for row in rows {
                let (jid, contact) = row?;
                store.contacts.insert(jid, contact);
            }
        }

        {
            let mut stmt = conn.prepare("SELECT lid, pn FROM aliases")?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for row in rows {
                let (lid, pn) = row?;
                store.aliases.insert(lid, pn);
            }
        }

        {
            let mut stmt = conn.prepare(
                "SELECT jid, name, push_name, unread, avatar, avatar_checked FROM chats",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(Chat {
                    jid: r.get(0)?,
                    name: r.get(1)?,
                    push_name: r.get(2)?,
                    unread: r.get::<_, i64>(3)? as usize,
                    avatar: text_to_path(r.get(4)?),
                    avatar_checked: r.get(5)?,
                    messages: Vec::new(),
                    typing: Vec::new(),
                })
            })?;
            for row in rows {
                let chat = row?;
                store.chats.insert(chat.jid.clone(), chat);
            }
        }

        {
            let mut stmt = conn.prepare(
                "SELECT chat_jid, payload FROM messages ORDER BY chat_jid, timestamp, id",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for row in rows {
                let (chat_jid, payload) = row?;
                let Ok(message) = serde_json::from_str::<Message>(&payload) else {
                    continue;
                };
                if let Some(chat) = store.chats.get_mut(&chat_jid) {
                    chat.messages.push(message);
                }
            }
        }

        Ok(store)
    }

    /// Writes the whole store to `chats.db` in one transaction.
    pub fn persist(&self) -> rusqlite::Result<()> {
        self.persist_to(&db_path())
    }

    /// Writes the whole store to a SQLite file at `path` (tests use a temp dir).
    fn persist_to(&self, path: &Path) -> rusqlite::Result<()> {
        let mut conn = open_db_at(path)?;
        let tx = conn.transaction()?;

        tx.execute_batch(
            "
            DELETE FROM messages;
            DELETE FROM chats;
            DELETE FROM contacts;
            DELETE FROM aliases;
            DELETE FROM meta;
            ",
        )?;

        meta_set(&tx, "me", &serde_json::to_string(&self.me).unwrap_or_else(|_| "[]".into()))?;
        if let Some(name) = &self.me_name {
            meta_set(&tx, "me_name", name)?;
        }
        if let Some(path) = path_to_text(self.me_avatar.as_deref()) {
            meta_set(&tx, "me_avatar", &path)?;
        }
        meta_set(
            &tx,
            "quick_reactions",
            &serde_json::to_string(&self.quick_reactions).unwrap_or_else(|_| "[]".into()),
        )?;

        {
            let mut stmt = tx.prepare(
                "INSERT INTO contacts(jid, saved, push) VALUES(?1, ?2, ?3)",
            )?;
            for (jid, contact) in &self.contacts {
                stmt.execute(params![jid, contact.saved, contact.push])?;
            }
        }

        {
            let mut stmt = tx.prepare("INSERT INTO aliases(lid, pn) VALUES(?1, ?2)")?;
            for (lid, pn) in &self.aliases {
                stmt.execute(params![lid, pn])?;
            }
        }

        {
            let mut chat_stmt = tx.prepare(
                "INSERT INTO chats(jid, name, push_name, unread, avatar, avatar_checked)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            let mut msg_stmt = tx.prepare(
                "INSERT INTO messages(chat_jid, id, timestamp, payload)
                 VALUES(?1, ?2, ?3, ?4)",
            )?;
            for chat in self.chats.values() {
                chat_stmt.execute(params![
                    chat.jid,
                    chat.name,
                    chat.push_name,
                    chat.unread as i64,
                    path_to_text(chat.avatar.as_deref()),
                    chat.avatar_checked,
                ])?;
                for message in &chat.messages {
                    let payload = serde_json::to_string(message).unwrap_or_else(|_| "{}".into());
                    msg_stmt.execute(params![chat.jid, message.id, message.timestamp, payload])?;
                }
            }
        }

        tx.commit()?;
        Ok(())
    }

    pub fn clear() {
        for suffix in ["", "-wal", "-shm"] {
            let mut path = db_path();
            if !suffix.is_empty() {
                let name = format!("{}{suffix}", path.file_name().and_then(|n| n.to_str()).unwrap_or("chats.db"));
                path.set_file_name(name);
            }
            let _ = std::fs::remove_file(path);
        }
        let _ = std::fs::remove_file(json_legacy_path());
        let _ = std::fs::remove_file(json_legacy_path().with_extension("json.bak"));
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
    /// GIFs or stickers seen in any chat, newest first, each once.
    /// Returns (chat, message id, media) so missing files can be fetched.
    pub fn saved_media(&self, kind: MediaKind) -> Vec<(String, String, Media)> {
        let mut found: Vec<(i64, (&str, &str), &Media)> = self
            .chats
            .values()
            .flat_map(|c| c.messages.iter().map(move |m| (c.jid.as_str(), m)))
            .filter(|(_, m)| !m.deleted)
            .filter_map(|(chat, m)| {
                m.media.as_ref().filter(|media| media.kind == kind).map(|media| (m.timestamp, (chat, m.id.as_str()), media))
            })
            // Sendable: we have the file, or the CDN reference to forward.
            // Sendable: we have the file, or a CDN reference not yet known to
            // have expired.
            .filter(|(_, _, media)| {
                media.file.as_ref().is_some_and(|f| f.exists()) || (media.source.is_some() && !media.unavailable)
            })
            .collect();
        found.sort_by_key(|(ts, _, _)| std::cmp::Reverse(*ts));
        let mut seen = std::collections::HashSet::new();
        found
            .into_iter()
            .filter(|(_, _, media)| {
                let key = media
                    .source
                    .as_ref()
                    .map(|s| s.file_sha256.clone())
                    .unwrap_or_else(|| media.file.as_ref().map(|f| f.to_string_lossy().as_bytes().to_vec()).unwrap_or_default());
                seen.insert(key)
            })
            .map(|(_, (chat, id), media)| (chat.to_string(), id.to_string(), media.clone()))
            .take(120)
            .collect()
    }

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
        chat.typing.clear();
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

    /// Status-line / list preview for who's composing in `chat`.
    pub fn typing_label(&self, chat: &Chat) -> Option<String> {
        if chat.typing.is_empty() {
            return None;
        }
        let recording = chat.typing.iter().any(|t| t.recording);
        let verb = if recording { "recording…" } else { "typing…" };
        if !chat.is_group() {
            return Some(verb.into());
        }
        let names: Vec<String> = chat
            .typing
            .iter()
            .map(|t| {
                let name = self.sender_name(&t.jid, None).name;
                name.trim_start_matches("~ ").to_string()
            })
            .collect();
        Some(match names.as_slice() {
            [a] => format!("{a} {verb}"),
            [a, b] => format!("{a} and {b} {verb}"),
            [a, b, c] => format!("{a}, {b} and {c} {verb}"),
            [a, b, rest @ ..] => format!("{a}, {b} and {} others {verb}", rest.len()),
            [] => verb.into(),
        })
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

    /// "Delete for everyone": keep a placeholder, drop everything else
    /// (including any downloaded file).
    pub fn mark_deleted(&mut self, chat: &str, id: &str) -> bool {
        let Some(m) = self.chats.get_mut(chat).and_then(|c| c.messages.iter_mut().rev().find(|m| m.id == id)) else {
            return false;
        };
        if let Some(file) = m.media.as_ref().and_then(|media| media.file.clone()) {
            let _ = std::fs::remove_file(file);
        }
        if let Some(thumb) = m.media.as_ref().and_then(|media| media.thumbnail.clone()) {
            let _ = std::fs::remove_file(thumb);
        }
        m.deleted = true;
        m.text.clear();
        m.media = None;
        m.link = None;
        m.quote = None;
        m.reactions.clear();
        true
    }

    /// "Delete for me" elsewhere: the message disappears entirely.
    pub fn remove_message(&mut self, chat: &str, id: &str) -> bool {
        let Some(c) = self.chats.get_mut(chat) else { return false };
        let before = c.messages.len();
        c.messages.retain(|m| m.id != id);
        c.messages.len() != before
    }

    pub fn edit_message(&mut self, chat: &str, id: &str, text: String) -> bool {
        let Some(m) = self.chats.get_mut(chat).and_then(|c| c.messages.iter_mut().rev().find(|m| m.id == id)) else {
            return false;
        };
        if m.deleted {
            return false;
        }
        match &mut m.media {
            Some(media) => media.caption = Some(text.clone()),
            None => m.link = None,
        }
        m.text = text;
        m.edited = true;
        true
    }

    pub fn clear_chat(&mut self, chat: &str, delete: bool) {
        if delete {
            self.chats.remove(chat);
        } else if let Some(c) = self.chats.get_mut(chat) {
            c.messages.clear();
            c.unread = 0;
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wa::{HistoryChat, NameKind, WaMessage};
    use std::path::PathBuf;

    fn chat(jid: &str) -> Chat {
        Chat {
            jid: jid.into(),
            name: None,
            push_name: None,
            messages: Vec::new(),
            unread: 0,
            avatar: None,
            avatar_checked: 0,
            typing: Vec::new(),
        }
    }

    fn msg(id: &str, text: &str, ts: i64, from_me: bool) -> Message {
        Message {
            id: id.into(),
            text: text.into(),
            timestamp: ts,
            from_me,
            delivery: if from_me { Delivery::Sent } else { Delivery::Delivered },
            sender_name: None,
            sender_jid: None,
            media: None,
            quote: None,
            reactions: Vec::new(),
            link: None,
            deleted: false,
            edited: false,
        }
    }

    fn wa_msg(chat: &str, id: &str, text: &str, ts: i64, from_me: bool) -> WaMessage {
        WaMessage {
            chat: chat.into(),
            id: id.into(),
            from_me,
            text: text.into(),
            timestamp: ts,
            delivery: if from_me { Delivery::Pending } else { Delivery::Delivered },
            sender_name: None,
            sender_jid: None,
            sender_alias: None,
            media: None,
            quote: None,
            reactions: Vec::new(),
            link: None,
            deleted: false,
        }
    }

    fn media(kind: MediaKind) -> Media {
        Media {
            kind,
            mimetype: Some("image/jpeg".into()),
            file_name: Some("pic.jpg".into()),
            file_length: Some(12),
            seconds: None,
            width: Some(10),
            height: Some(8),
            caption: Some("cap".into()),
            latitude: None,
            longitude: None,
            thumbnail: None,
            file: None,
            source: Some(MediaSource {
                direct_path: "/v/t.jpg".into(),
                media_key: vec![1, 2],
                file_sha256: vec![3, 4],
                file_enc_sha256: vec![5, 6],
                file_length: 12,
            }),
            unavailable: false,
        }
    }

    // --- helpers ---

    #[test]
    fn file_stem_sanitizes() {
        assert_eq!(file_stem("123@s.whatsapp.net"), "123_s_whatsapp_net");
        assert_eq!(file_stem("ab-cd"), "ab_cd");
    }

    #[test]
    fn kind_and_mime_for_path() {
        assert_eq!(kind_for_path(Path::new("a.jpg")), MediaKind::Image);
        assert_eq!(kind_for_path(Path::new("a.JPEG")), MediaKind::Image);
        assert_eq!(kind_for_path(Path::new("a.mp4")), MediaKind::Video);
        assert_eq!(kind_for_path(Path::new("a.m4v")), MediaKind::Video);
        assert_eq!(kind_for_path(Path::new("a.pdf")), MediaKind::Document);
        assert_eq!(mime_for_path(Path::new("x.png")), "image/png");
        assert_eq!(mime_for_path(Path::new("x.mp4")), "video/mp4");
    }

    #[test]
    fn find_links_and_targets() {
        let text = "see https://example.com/x and www.foo.org plus a@b.co";
        let links = find_links(text);
        assert!(links.len() >= 2);
        let urls: Vec<&str> = links.iter().map(|r| &text[r.clone()]).collect();
        assert!(urls.iter().any(|u| u.contains("example.com")));
        assert_eq!(link_target("www.foo.org"), "https://www.foo.org");
        assert_eq!(link_target("https://ok"), "https://ok");
        assert_eq!(link_target("a@b.co"), "mailto:a@b.co");
        assert_eq!(link_domain("https://www.example.com/path?q=1"), "example.com");
        assert_eq!(link_domain("mailto:a@b.co"), "a@b.co");
        assert_eq!(link_domain("a@b.co"), "a@b.co");
    }

    #[test]
    fn is_real_name_rejects_masks_and_numbers() {
        assert!(is_real_name("Alice"));
        assert!(!is_real_name(""));
        assert!(!is_real_name("  "));
        assert!(!is_real_name("+91••••••33"));
        assert!(!is_real_name("+91∙∙∙∙∙∙33"));
        assert!(!is_real_name("+1 555 0100"));
        assert!(!is_real_name("5550100"));
    }

    #[test]
    fn better_name_prefers_real() {
        assert_eq!(
            better_name(Some("Alice".into()), Some("Bob".into())),
            Some("Alice".into())
        );
        assert_eq!(
            better_name(Some("+91••••••33".into()), Some("Bob".into())),
            Some("Bob".into())
        );
        assert_eq!(better_name(None, Some("Bob".into())), Some("Bob".into()));
        assert_eq!(better_name(Some("Alice".into()), None), Some("Alice".into()));
    }

    #[test]
    fn bare_drops_device_part() {
        assert_eq!(bare("123:4@s.whatsapp.net"), "123@s.whatsapp.net");
        assert_eq!(bare("123@s.whatsapp.net"), "123@s.whatsapp.net");
        assert_eq!(bare("no-at"), "no-at");
    }

    #[test]
    fn chat_display_initials_group() {
        let mut c = chat("15551234567@s.whatsapp.net");
        assert_eq!(c.display_name(), "+15551234567");
        assert_eq!(c.initials(), "#");
        assert!(!c.is_group());

        c.name = Some("Ada Lovelace".into());
        assert_eq!(c.display_name(), "Ada Lovelace");
        assert_eq!(c.initials(), "AL");

        let g = chat("120363@g.us");
        assert!(g.is_group());
        assert_eq!(g.display_name(), "Group");
    }

    #[test]
    fn same_day_and_bubble_time_shape() {
        let t = Local::now().timestamp();
        // Mid-day-ish offset avoids a midnight edge for +60s.
        let base = t - (t.rem_euclid(86_400)) + 12 * 3600;
        assert!(same_day(base, base));
        assert!(same_day(base, base + 60));
        assert!(!same_day(base, base + 2 * 86_400));
        let bubble = bubble_time(base);
        assert_eq!(bubble.len(), 5);
        assert_eq!(bubble.chars().nth(2), Some(':'));
    }

    // --- Store: live / history ---

    #[test]
    fn add_live_dedup_order_unread() {
        let mut store = Store::default();
        let chat_id = "111@s.whatsapp.net";

        assert!(store.add_live(wa_msg(chat_id, "b", "second", 200, false), false));
        assert!(store.add_live(wa_msg(chat_id, "a", "first", 100, false), false));
        assert!(!store.add_live(wa_msg(chat_id, "a", "first-again", 100, false), false));

        let c = store.get(chat_id).unwrap();
        assert_eq!(c.messages.len(), 2);
        assert_eq!(c.messages[0].id, "a");
        assert_eq!(c.messages[1].id, "b");
        assert_eq!(c.unread, 2);

        // Open chat: no unread bump.
        assert!(store.add_live(wa_msg(chat_id, "c", "open", 300, false), true));
        assert_eq!(store.get(chat_id).unwrap().unread, 2);

        // Outgoing clears unread.
        assert!(store.add_live(wa_msg(chat_id, "d", "me", 400, true), false));
        assert_eq!(store.get(chat_id).unwrap().unread, 0);
    }

    #[test]
    fn add_live_clears_typing_and_fills_media_on_dup() {
        let mut store = Store::default();
        let chat_id = "111@s.whatsapp.net";
        store.ensure_chat(chat_id);
        store.get_mut(chat_id).unwrap().set_typing("x@s.whatsapp.net".into(), true, false);
        assert!(!store.get(chat_id).unwrap().typing.is_empty());

        let mut first = wa_msg(chat_id, "m1", "Photo", 100, false);
        assert!(store.add_live(first.clone(), true));
        assert!(store.get(chat_id).unwrap().typing.is_empty());

        first.media = Some(media(MediaKind::Image));
        assert!(!store.add_live(first, true));
        assert!(store.get(chat_id).unwrap().messages[0].media.is_some());
    }

    #[test]
    fn add_history_max_unread_and_insert() {
        let mut store = Store::default();
        let chat_id = "222@s.whatsapp.net";
        store.add_history(HistoryChat {
            chat: chat_id.into(),
            name: Some("Pat".into()),
            unread: 3,
            messages: vec![
                wa_msg(chat_id, "2", "b", 200, false),
                wa_msg(chat_id, "1", "a", 100, false),
            ],
        });
        store.add_history(HistoryChat {
            chat: chat_id.into(),
            name: None,
            unread: 1,
            messages: vec![wa_msg(chat_id, "2", "b", 200, false)],
        });
        let c = store.get(chat_id).unwrap();
        assert_eq!(c.unread, 3);
        assert_eq!(c.messages.len(), 2);
        assert_eq!(c.name.as_deref(), Some("Pat"));
        assert_eq!(store.contacts[chat_id].push.as_deref(), Some("Pat"));
    }

    #[test]
    fn unread_receipts_take_last_unread_incoming() {
        let mut store = Store::default();
        let chat_id = "333@s.whatsapp.net";
        for (id, ts, from_me) in [("a", 1, false), ("b", 2, true), ("c", 3, false), ("d", 4, false)] {
            let mut m = wa_msg(chat_id, id, id, ts, from_me);
            m.sender_jid = (!from_me).then(|| "sender@s.whatsapp.net".into());
            store.add_live(m, false);
        }
        store.get_mut(chat_id).unwrap().unread = 2;
        let receipts = store.get(chat_id).unwrap().unread_receipts();
        assert_eq!(receipts.len(), 2);
        assert_eq!(receipts[0].0, "d");
        assert_eq!(receipts[1].0, "c");
    }

    // --- aliases / names ---

    #[test]
    fn aliases_canonical_and_contact_merge() {
        let mut store = Store::default();
        let lid = "999@lid";
        let pn = "15550001111@s.whatsapp.net";
        store.contacts.insert(
            lid.into(),
            Contact { saved: Some("SavedLid".into()), push: Some("PushLid".into()) },
        );
        store.contacts.insert(
            pn.into(),
            Contact { saved: None, push: Some("PushPn".into()) },
        );
        store.add_aliases(vec![(lid.into(), pn.into())]);
        assert_eq!(store.canonical(lid), pn);
        assert_eq!(store.canonical("999:2@lid"), pn);
        assert!(!store.contacts.contains_key(lid));
        let c = &store.contacts[pn];
        assert_eq!(c.saved.as_deref(), Some("SavedLid"));
        assert_eq!(c.push.as_deref(), Some("PushPn")); // existing real push kept
    }

    #[test]
    fn set_names_saved_beats_push_on_chat() {
        let mut store = Store::default();
        let jid = "15550002222@s.whatsapp.net";
        store.set_names(NameKind::Push, vec![(jid.into(), "Pushy".into())]);
        // Push alone does not create a chat.
        assert!(store.get(jid).is_none());
        store.set_names(NameKind::Saved, vec![(jid.into(), "Saved".into())]);
        assert_eq!(store.get(jid).unwrap().name.as_deref(), Some("Saved"));
        store.set_names(NameKind::Push, vec![(jid.into(), "Pushy".into())]);
        assert_eq!(store.get(jid).unwrap().name.as_deref(), Some("Saved"));
        assert_eq!(store.get(jid).unwrap().push_name.as_deref(), Some("Pushy"));
        let sn = store.sender_name(jid, None);
        assert_eq!(sn.name, "Saved");
        assert!(sn.phone.is_none());
    }

    #[test]
    fn sender_name_push_and_phone_fallback() {
        let mut store = Store::default();
        let jid = "15550003333@s.whatsapp.net";
        store.set_names(NameKind::Push, vec![(jid.into(), "Zo".into())]);
        // Force a contact entry without creating a chat: learn via contacts.
        store.contacts.insert(jid.into(), Contact { saved: None, push: Some("Zo".into()) });
        let sn = store.sender_name(jid, None);
        assert_eq!(sn.name, "~ Zo");
        assert_eq!(sn.phone.as_deref(), Some("+15550003333"));

        let unknown = store.sender_name("someone@lid", None);
        assert_eq!(unknown.name, "Unknown member");
    }

    // --- delivery / send / reactions / edit / delete ---

    #[test]
    fn set_delivery_never_downgrades() {
        let mut store = Store::default();
        let jid = "1@s.whatsapp.net";
        let mut m = msg("x", "hi", 1, true);
        m.delivery = Delivery::Delivered;
        store.add_local(jid, m);
        assert!(!store.set_delivery(jid, &["x".into()], Delivery::Sent));
        assert_eq!(store.message(jid, "x").unwrap().delivery, Delivery::Delivered);
        assert!(store.set_delivery(jid, &["x".into()], Delivery::Read));
        assert_eq!(store.message(jid, "x").unwrap().delivery, Delivery::Read);
    }

    #[test]
    fn confirm_and_fail_sent() {
        let mut store = Store::default();
        let jid = "1@s.whatsapp.net";
        let mut m = msg("local", "hi", 1, true);
        m.delivery = Delivery::Pending;
        store.add_local(jid, m);
        store.confirm_sent(jid, "local", "server".into());
        assert_eq!(store.message(jid, "server").unwrap().delivery, Delivery::Sent);
        store.fail_sent(jid, "server");
        assert_eq!(store.message(jid, "server").unwrap().delivery, Delivery::Failed);
    }

    #[test]
    fn apply_reaction_add_replace_remove() {
        let mut store = Store::default();
        let jid = "1@s.whatsapp.net";
        store.add_local(jid, msg("m", "hi", 1, false));
        assert!(store.apply_reaction(jid, "m", "a@s.whatsapp.net", "👍"));
        assert_eq!(store.message(jid, "m").unwrap().reactions.len(), 1);
        assert!(store.apply_reaction(jid, "m", "a@s.whatsapp.net", "❤️"));
        assert_eq!(store.message(jid, "m").unwrap().reactions[0].emoji, "❤️");
        assert!(store.apply_reaction(jid, "m", "a@s.whatsapp.net", ""));
        assert!(store.message(jid, "m").unwrap().reactions.is_empty());
        assert!(store.apply_reaction(jid, "m", ME, "😂"));
        assert_eq!(store.message(jid, "m").unwrap().reactions[0].sender, ME);
    }

    #[test]
    fn mark_deleted_edit_remove_clear() {
        let mut store = Store::default();
        let jid = "1@s.whatsapp.net";
        let mut m = msg("m", "hi", 1, false);
        m.media = Some(media(MediaKind::Image));
        m.quote = Some(Quote { id: "q".into(), sender_jid: None, text: "q".into() });
        m.reactions = vec![Reaction { sender: ME.into(), emoji: "👍".into() }];
        store.add_local(jid, m);
        store.add_local(jid, msg("n", "bye", 2, false));

        assert!(store.edit_message(jid, "m", "edited".into()));
        assert!(store.message(jid, "m").unwrap().edited);
        assert_eq!(store.message(jid, "m").unwrap().media.as_ref().unwrap().caption.as_deref(), Some("edited"));

        assert!(store.mark_deleted(jid, "m"));
        let del = store.message(jid, "m").unwrap();
        assert!(del.deleted);
        assert!(del.text.is_empty());
        assert!(del.media.is_none());
        assert!(del.quote.is_none());
        assert!(del.reactions.is_empty());
        assert!(!store.edit_message(jid, "m", "nope".into()));

        assert!(store.remove_message(jid, "n"));
        assert!(store.message(jid, "n").is_none());
        assert_eq!(store.get(jid).unwrap().messages.len(), 1);

        store.clear_chat(jid, false);
        assert!(store.get(jid).unwrap().messages.is_empty());
        store.clear_chat(jid, true);
        assert!(store.get(jid).is_none());
    }

    #[test]
    fn toggle_quick_reaction_bounds() {
        let mut store = Store::default();
        let defaults = store.quick_reactions();
        assert_eq!(defaults.len(), crate::emoji::DEFAULT_QUICK.len());

        assert!(store.toggle_quick_reaction("🎉"));
        assert!(store.quick_reactions().contains(&"🎉".into()));
        // Fill to MAX_QUICK then refuse.
        while store.quick_reactions().len() < crate::emoji::MAX_QUICK {
            let next = format!("e{}", store.quick_reactions().len());
            assert!(store.toggle_quick_reaction(&next));
        }
        assert!(!store.toggle_quick_reaction("💥"));
        // Remove down to one, then refuse removing the last.
        let mut q = store.quick_reactions();
        while q.len() > 1 {
            assert!(store.toggle_quick_reaction(&q[0]));
            q = store.quick_reactions();
        }
        assert!(!store.toggle_quick_reaction(&q[0]));
    }

    #[test]
    fn contact_list_filter_sort_and_unread_sorted() {
        let mut store = Store::default();
        store.set_me(vec!["15550000000@s.whatsapp.net".into()]);
        store.contacts.insert(
            "15551111111@s.whatsapp.net".into(),
            Contact { saved: Some("Bob".into()), push: None },
        );
        store.contacts.insert(
            "15552222222@s.whatsapp.net".into(),
            Contact { saved: None, push: Some("Alice".into()) },
        );
        store.contacts.insert(
            "15550000000@s.whatsapp.net".into(),
            Contact { saved: Some("Me".into()), push: None },
        );
        store.contacts.insert(
            "groupmember@lid".into(),
            Contact { saved: Some("LidOnly".into()), push: None },
        );

        let all = store.contact_list("");
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].1, "Bob"); // saved before ~push
        assert_eq!(all[1].1, "~ Alice");
        assert_eq!(store.contact_list("ali").len(), 1);
        assert_eq!(store.contact_list("222").len(), 1);

        store.add_live(wa_msg("a@s.whatsapp.net", "1", "x", 10, false), false);
        store.add_live(wa_msg("b@s.whatsapp.net", "2", "y", 20, false), false);
        store.get_mut("a@s.whatsapp.net").unwrap().unread = 2;
        store.get_mut("b@s.whatsapp.net").unwrap().unread = 1;
        assert_eq!(store.total_unread(), 3);
        let sorted = store.sorted();
        assert_eq!(sorted[0].jid, "b@s.whatsapp.net");
        assert_eq!(sorted[1].jid, "a@s.whatsapp.net");
    }

    // --- typing ---

    #[test]
    fn chat_set_typing_add_replace_clear() {
        let mut c = chat("g@g.us");
        c.set_typing("a@s.whatsapp.net".into(), true, false);
        assert_eq!(c.typing.len(), 1);
        assert!(!c.typing[0].recording);
        c.set_typing("a@s.whatsapp.net".into(), true, true);
        assert_eq!(c.typing.len(), 1);
        assert!(c.typing[0].recording);
        c.set_typing("a@s.whatsapp.net".into(), false, false);
        assert!(c.typing.is_empty());
    }

    #[test]
    fn typing_label_dm_and_group() {
        let mut store = Store::default();
        for (jid, name) in [
            ("1@s.whatsapp.net", "Ann"),
            ("2@s.whatsapp.net", "Ben"),
            ("3@s.whatsapp.net", "Cy"),
            ("4@s.whatsapp.net", "Di"),
        ] {
            store.contacts.insert(jid.into(), Contact { saved: Some(name.into()), push: None });
        }

        let mut dm = chat("1@s.whatsapp.net");
        dm.set_typing("1@s.whatsapp.net".into(), true, false);
        assert_eq!(store.typing_label(&dm).as_deref(), Some("typing…"));
        dm.set_typing("1@s.whatsapp.net".into(), true, true);
        assert_eq!(store.typing_label(&dm).as_deref(), Some("recording…"));

        let mut g = chat("120@g.us");
        g.set_typing("1@s.whatsapp.net".into(), true, false);
        assert_eq!(store.typing_label(&g).as_deref(), Some("Ann typing…"));
        g.set_typing("2@s.whatsapp.net".into(), true, false);
        assert_eq!(store.typing_label(&g).as_deref(), Some("Ann and Ben typing…"));
        g.set_typing("3@s.whatsapp.net".into(), true, false);
        assert_eq!(store.typing_label(&g).as_deref(), Some("Ann, Ben and Cy typing…"));
        g.set_typing("4@s.whatsapp.net".into(), true, true);
        let label = store.typing_label(&g).unwrap();
        assert!(label.contains("and 2 others"));
        assert!(label.contains("recording…"));
    }

    // --- SQLite round-trip ---

    #[test]
    fn sqlite_round_trip_preserves_store() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chats.db");

        let mut store = Store::default();
        store.set_me(vec!["15550000000@s.whatsapp.net".into(), "me@lid".into()]);
        store.set_profile("Me Name".into(), Some(PathBuf::from("/tmp/fake-avatar.jpg")));
        store.add_aliases(vec![("friend@lid".into(), "15551112222@s.whatsapp.net".into())]);
        store.set_names(
            NameKind::Saved,
            vec![("15551112222@s.whatsapp.net".into(), "Friend".into())],
        );
        store.toggle_quick_reaction("🎉");

        let chat_id = "15551112222@s.whatsapp.net";
        let mut m = msg("m1", "hello", 100, false);
        m.sender_jid = Some("15551112222@s.whatsapp.net".into());
        m.sender_name = Some("Friend".into());
        m.media = Some(media(MediaKind::Image));
        m.quote = Some(Quote {
            id: "old".into(),
            sender_jid: Some("15550000000@s.whatsapp.net".into()),
            text: "earlier".into(),
        });
        m.reactions = vec![Reaction { sender: ME.into(), emoji: "👍".into() }];
        m.link = Some(LinkPreview {
            url: "https://example.com".into(),
            title: Some("Ex".into()),
            description: Some("desc".into()),
            thumbnail: None,
        });
        store.add_local(chat_id, m);

        let mut edited = msg("m2", "was", 200, true);
        edited.edited = true;
        edited.delivery = Delivery::Read;
        store.add_local(chat_id, edited);

        let mut deleted = msg("m3", "", 300, false);
        deleted.deleted = true;
        store.add_local(chat_id, deleted);

        let group = "120363@g.us";
        store.add_local(group, msg("g1", "hi group", 150, false));
        store.get_mut(group).unwrap().name = Some("Crew".into());
        store.get_mut(group).unwrap().unread = 4;

        store.persist_to(&path).unwrap();
        let loaded = Store::load_from(&path).unwrap();

        assert_eq!(loaded.me, store.me);
        assert_eq!(loaded.me_name, store.me_name);
        assert_eq!(loaded.me_avatar, store.me_avatar);
        assert_eq!(loaded.quick_reactions, store.quick_reactions);
        assert_eq!(loaded.aliases, store.aliases);
        assert_eq!(
            serde_json::to_value(&loaded.contacts).unwrap(),
            serde_json::to_value(&store.contacts).unwrap()
        );
        assert_eq!(loaded.chats.len(), store.chats.len());
        for (jid, chat) in &store.chats {
            let got = loaded.get(jid).unwrap();
            assert_eq!(got.name, chat.name);
            assert_eq!(got.push_name, chat.push_name);
            assert_eq!(got.unread, chat.unread);
            assert_eq!(got.messages.len(), chat.messages.len());
            for (a, b) in got.messages.iter().zip(chat.messages.iter()) {
                assert_eq!(serde_json::to_value(a).unwrap(), serde_json::to_value(b).unwrap());
            }
        }
        // Ephemeral typing must not persist.
        assert!(loaded.get(chat_id).unwrap().typing.is_empty());
    }
}
