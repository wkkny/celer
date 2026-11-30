//! SQLite persistence for the chat store.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};

use crate::domain::model::{Chat, Jid, Message};
use crate::domain::store::{Contact, Store, is_real_name};
use crate::storage::paths::{db_path, json_legacy_path};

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

/// Meta, contacts, and aliases — everything `revs.shared` covers on disk.
struct SharedRows {
    me: Vec<Jid>,
    me_name: Option<String>,
    me_avatar: Option<PathBuf>,
    quick_reactions: Vec<String>,
    contacts: HashMap<Jid, Contact>,
    aliases: HashMap<Jid, Jid>,
}

impl SharedRows {
    fn from_store(store: &Store) -> Self {
        Self {
            me: store.me.clone(),
            me_name: store.me_name.clone(),
            me_avatar: store.me_avatar.clone(),
            quick_reactions: store.quick_reactions.clone(),
            contacts: store.contacts.clone(),
            aliases: store.aliases.clone(),
        }
    }
}

fn write_shared(conn: &Connection, shared: &SharedRows) -> rusqlite::Result<()> {
    meta_set(
        conn,
        "me",
        &serde_json::to_string(&shared.me).unwrap_or_else(|_| "[]".into()),
    )?;
    if let Some(name) = &shared.me_name {
        meta_set(conn, "me_name", name)?;
    }
    if let Some(path) = path_to_text(shared.me_avatar.as_deref()) {
        meta_set(conn, "me_avatar", &path)?;
    }
    meta_set(
        conn,
        "quick_reactions",
        &serde_json::to_string(&shared.quick_reactions).unwrap_or_else(|_| "[]".into()),
    )?;

    {
        let mut stmt = conn.prepare("INSERT INTO contacts(jid, saved, push) VALUES(?1, ?2, ?3)")?;
        for (jid, contact) in &shared.contacts {
            stmt.execute(params![jid.as_str(), contact.saved, contact.push])?;
        }
    }

    {
        let mut stmt = conn.prepare("INSERT INTO aliases(lid, pn) VALUES(?1, ?2)")?;
        for (lid, pn) in &shared.aliases {
            stmt.execute(params![lid.as_str(), pn.as_str()])?;
        }
    }
    Ok(())
}

#[cfg_attr(not(test), allow(dead_code))]
fn replace_shared(conn: &Connection, shared: &SharedRows) -> rusqlite::Result<()> {
    conn.execute_batch(
        "
        DELETE FROM contacts;
        DELETE FROM aliases;
        DELETE FROM meta;
        ",
    )?;
    write_shared(conn, shared)
}

fn insert_chat(conn: &Connection, chat: &Chat) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO chats(jid, name, push_name, unread, avatar, avatar_checked)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            chat.jid.as_str(),
            chat.name,
            chat.push_name,
            chat.unread as i64,
            path_to_text(chat.avatar.as_deref()),
            chat.avatar_checked,
        ],
    )?;
    let mut msg_stmt = conn.prepare(
        "INSERT INTO messages(chat_jid, id, timestamp, payload)
         VALUES(?1, ?2, ?3, ?4)",
    )?;
    for message in &chat.messages {
        let payload = serde_json::to_string(message).unwrap_or_else(|_| "{}".into());
        msg_stmt.execute(params![
            chat.jid.as_str(),
            message.id.as_str(),
            message.timestamp,
            payload,
        ])?;
    }
    Ok(())
}

#[cfg_attr(not(test), allow(dead_code))]
fn delete_chat_rows(conn: &Connection, jid: &Jid) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM messages WHERE chat_jid = ?1", params![jid.as_str()])?;
    conn.execute("DELETE FROM chats WHERE jid = ?1", params![jid.as_str()])?;
    Ok(())
}

#[cfg_attr(not(test), allow(dead_code))]
fn rewrite_chat(conn: &Connection, chat: &Chat) -> rusqlite::Result<()> {
    delete_chat_rows(conn, &chat.jid)?;
    insert_chat(conn, chat)
}

/// Per-chat counter only (excludes `shared`, which is tracked separately).
#[cfg_attr(not(test), allow(dead_code))]
fn chat_counter(store: &Store, jid: &Jid) -> u64 {
    store.chat_revision(jid) - store.shared_revision()
}

fn drop_missing_paths(store: &mut Store) {
    if store.me_avatar.as_ref().is_some_and(|p| !p.exists()) {
        store.me_avatar = None;
    }
    for chat in store.chats.values_mut() {
        if chat.avatar.as_ref().is_some_and(|p| !p.exists()) {
            chat.avatar = None;
            chat.avatar_checked = 0;
        }
        for message in &mut chat.messages {
            if let Some(media) = &mut message.media
                && media.file.as_ref().is_some_and(|f| !f.exists())
            {
                media.file = None;
            }
        }
    }
}

/// Remembers what is already on disk, so each save writes only what changed.
///
/// Batches must be written in order: the UI awaits each [`SaveBatch::write`]
/// before calling [`Saver::batch`] again. Overlapping or out-of-order writes
/// would leave the database inconsistent with the revisions this saver tracks.
#[cfg_attr(not(test), allow(dead_code))] // UI save loop wires this up.
pub struct Saver {
    path: PathBuf,
    /// When true, the next batch rewrites everything (e.g. after the db file was cleared).
    full_next: bool,
    last_any: u64,
    last_shared: u64,
    /// Per-chat counters as of the last batch, keyed by the chat's store JID.
    last_chats: HashMap<Jid, u64>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl Saver {
    /// `store` is what was just loaded from (or saved to) disk.
    pub fn new(store: &Store) -> Self {
        Self::new_at(store, db_path())
    }

    /// Like [`Saver::new`], but writes to `path` (tests use a temp file).
    pub fn new_at(store: &Store, path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            full_next: false,
            last_any: store.revision(),
            last_shared: store.shared_revision(),
            last_chats: store
                .chats
                .keys()
                .map(|jid| (jid.clone(), chat_counter(store, jid)))
                .collect(),
        }
    }

    /// After the db file is deleted (`Store::clear`), the next batch must recreate
    /// everything from scratch.
    pub fn forget(&mut self) {
        self.full_next = true;
        self.last_chats.clear();
    }

    /// Cheap, on the UI thread: clones only what changed since the last batch
    /// and records the revisions it captured. None when nothing changed.
    ///
    /// The returned batch must be written (and awaited) before the next call.
    pub fn batch(&mut self, store: &Store) -> Option<SaveBatch> {
        if !self.full_next && store.revision() == self.last_any {
            return None;
        }

        let shared_changed = self.full_next || store.shared_revision() != self.last_shared;
        let rewrite_all_chats = self.full_next || shared_changed;

        let mut deleted = Vec::new();
        for jid in self.last_chats.keys() {
            if !store.chats.contains_key(jid) {
                deleted.push(jid.clone());
            }
        }

        let mut chats = Vec::new();
        for (jid, chat) in &store.chats {
            let counter = chat_counter(store, jid);
            let changed = rewrite_all_chats || self.last_chats.get(jid) != Some(&counter);
            if changed {
                chats.push(chat.clone());
            }
        }

        if !shared_changed && chats.is_empty() && deleted.is_empty() {
            self.last_any = store.revision();
            self.full_next = false;
            return None;
        }

        let shared = shared_changed.then(|| SharedRows::from_store(store));

        self.last_any = store.revision();
        self.last_shared = store.shared_revision();
        self.last_chats = store
            .chats
            .keys()
            .map(|jid| (jid.clone(), chat_counter(store, jid)))
            .collect();
        self.full_next = false;

        Some(SaveBatch {
            path: self.path.clone(),
            shared,
            chats,
            deleted,
        })
    }
}

/// What one save writes; sent to a background thread.
///
/// Write batches in the order they were produced — the UI awaits each write
/// before requesting the next batch.
#[cfg_attr(not(test), allow(dead_code))] // UI save loop wires this up.
pub struct SaveBatch {
    path: PathBuf,
    shared: Option<SharedRows>,
    chats: Vec<Chat>,
    deleted: Vec<Jid>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl SaveBatch {
    pub fn write(self) -> rusqlite::Result<()> {
        let mut conn = open_db_at(&self.path)?;
        let tx = conn.transaction()?;

        if let Some(shared) = &self.shared {
            replace_shared(&tx, shared)?;
        }
        for jid in &self.deleted {
            delete_chat_rows(&tx, jid)?;
        }
        for chat in &self.chats {
            rewrite_chat(&tx, chat)?;
        }

        tx.commit()?;
        Ok(())
    }
}

impl Store {
    pub fn load() -> Self {
        let mut store = if db_path().exists() {
            Self::load_from(&db_path()).unwrap_or_else(|e| {
                eprintln!("celer: failed to read chats.db: {e}");
                Self::default()
            })
        } else if let Some(legacy) = Self::load_json_legacy() {
            // One-shot import from the old monolithic JSON file.
            if let Err(e) = legacy.persist() {
                eprintln!("celer: failed to migrate chats.json → chats.db: {e}");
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
        drop_missing_paths(&mut store);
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
                    Jid::new(r.get::<_, String>(0)?),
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
            let rows = stmt.query_map([], |r| {
                Ok((Jid::new(r.get::<_, String>(0)?), Jid::new(r.get::<_, String>(1)?)))
            })?;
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
                    jid: Jid::new(r.get::<_, String>(0)?),
                    name: r.get(1)?,
                    push_name: r.get(2)?,
                    unread: r.get::<_, i64>(3)? as usize,
                    avatar: text_to_path(r.get(4)?),
                    avatar_checked: r.get(5)?,
                    messages: Vec::new(),
                    typing: Vec::new(),
                    members: Vec::new(),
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
                if let Some(chat) = store.chats.get_mut(&Jid::new(chat_jid)) {
                    chat.messages.push(message);
                }
            }
        }

        drop_missing_paths(&mut store);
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

        write_shared(&tx, &SharedRows::from_store(self))?;
        for chat in self.chats.values() {
            insert_chat(&tx, chat)?;
        }

        tx.commit()?;
        Ok(())
    }

    pub fn clear() {
        for suffix in ["", "-wal", "-shm"] {
            let mut path = db_path();
            if !suffix.is_empty() {
                let name = format!(
                    "{}{suffix}",
                    path.file_name().and_then(|n| n.to_str()).unwrap_or("chats.db")
                );
                path.set_file_name(name);
            }
            let _ = std::fs::remove_file(path);
        }
        let _ = std::fs::remove_file(json_legacy_path());
        let _ = std::fs::remove_file(json_legacy_path().with_extension("json.bak"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::model::{
        Delivery, Jid, LinkPreview, Media, MediaKind, MediaSource, Message, MessageId, NameKind,
        Quote, Reaction, Reactor,
    };
    use std::path::PathBuf;

    fn jid(s: &str) -> Jid {
        Jid::new(s)
    }

    fn mid(s: &str) -> MessageId {
        MessageId::new(s)
    }

    fn msg(id: &str, text: &str, ts: i64, from_me: bool) -> Message {
        Message {
            id: mid(id),
            text: text.into(),
            timestamp: ts,
            from_me,
            delivery: if from_me { Delivery::Sent } else { Delivery::Delivered },
            sender_name: None,
            sender_jid: None,
            media: None,
            quote: None,
            mentions: Vec::new(),
            reactions: Vec::new(),
            link: None,
            deleted: false,
            edited: false,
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
            waveform: None,
        }
    }

    fn assert_store_eq(loaded: &Store, store: &Store) {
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
        for (id, chat) in &store.chats {
            let got = loaded.get(id).unwrap();
            assert_eq!(got.name, chat.name);
            assert_eq!(got.push_name, chat.push_name);
            assert_eq!(got.unread, chat.unread);
            assert_eq!(got.avatar, chat.avatar);
            assert_eq!(got.avatar_checked, chat.avatar_checked);
            assert_eq!(got.messages.len(), chat.messages.len());
            for (a, b) in got.messages.iter().zip(chat.messages.iter()) {
                assert_eq!(serde_json::to_value(a).unwrap(), serde_json::to_value(b).unwrap());
            }
        }
    }

    fn sample_store(avatar: Option<PathBuf>) -> Store {
        let mut store = Store::default();
        store.set_me(vec![jid("15550000000@s.whatsapp.net"), jid("me@lid")]);
        store.set_profile("Me Name".into(), avatar);
        store.add_aliases(vec![(jid("friend@lid"), jid("15551112222@s.whatsapp.net"))]);
        store.set_names(
            NameKind::Saved,
            vec![(jid("15551112222@s.whatsapp.net"), "Friend".into())],
        );
        store.toggle_quick_reaction("🎉");

        let chat_id = jid("15551112222@s.whatsapp.net");
        let mut m = msg("m1", "hello", 100, false);
        m.sender_jid = Some(jid("15551112222@s.whatsapp.net"));
        m.sender_name = Some("Friend".into());
        m.media = Some(media(MediaKind::Image));
        m.quote = Some(Quote {
            id: mid("old"),
            sender_jid: Some(jid("15550000000@s.whatsapp.net")),
            text: "earlier".into(),
        });
        m.reactions = vec![Reaction { sender: Reactor::Me, emoji: "👍".into() }];
        m.link = Some(LinkPreview {
            url: "https://example.com".into(),
            title: Some("Ex".into()),
            description: Some("desc".into()),
            thumbnail: None,
        });
        store.add_local(&chat_id, m);

        let mut edited = msg("m2", "was", 200, true);
        edited.edited = true;
        edited.delivery = Delivery::Read;
        store.add_local(&chat_id, edited);

        let mut deleted = msg("m3", "", 300, false);
        deleted.deleted = true;
        store.add_local(&chat_id, deleted);

        let group = jid("120363@g.us");
        store.add_local(&group, msg("g1", "hi group", 150, false));
        store.get_mut(&group).unwrap().name = Some("Crew".into());
        store.get_mut(&group).unwrap().unread = 4;
        store
    }

    fn existing_avatar(dir: &Path) -> PathBuf {
        let avatar = dir.join("me-avatar.jpg");
        std::fs::write(&avatar, b"avatar").unwrap();
        avatar
    }

    #[test]
    fn sqlite_round_trip_preserves_store() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chats.db");

        let store = sample_store(Some(existing_avatar(dir.path())));
        let chat_id = jid("15551112222@s.whatsapp.net");

        store.persist_to(&path).unwrap();
        let loaded = Store::load_from(&path).unwrap();

        assert_store_eq(&loaded, &store);
        // Ephemeral typing must not persist.
        assert!(loaded.get(&chat_id).unwrap().typing.is_empty());
        // Revision counters are #[serde(skip)] and start fresh after load.
        assert_eq!(loaded.revision(), 0);
        assert_eq!(loaded.shared_revision(), 0);
        assert_eq!(loaded.avatar_revision(), 0);
        assert_eq!(loaded.chat_revision(&chat_id), 0);
    }

    #[test]
    fn batch_none_when_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chats.db");
        let store = sample_store(None);
        store.persist_to(&path).unwrap();
        let mut saver = Saver::new_at(&store, path);
        assert!(saver.batch(&store).is_none());
    }

    #[test]
    fn batch_rewrites_only_changed_chat() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chats.db");

        let mut store = Store::default();
        let a = jid("111@s.whatsapp.net");
        let b = jid("222@s.whatsapp.net");
        store.add_local(&a, msg("a1", "A", 1, false));
        store.add_local(&b, msg("b1", "B", 1, false));
        store.get_mut(&a).unwrap().name = Some("Alpha".into());
        store.get_mut(&b).unwrap().name = Some("Beta".into());

        store.persist_to(&path).unwrap();
        let mut saver = Saver::new_at(&store, path.clone());

        {
            let conn = Connection::open(&path).unwrap();
            conn.execute(
                "UPDATE chats SET name = 'TAMPERED' WHERE jid = ?1",
                params![a.as_str()],
            )
            .unwrap();
        }

        store.add_local(&b, msg("b2", "B2", 2, true));
        let batch = saver.batch(&store).expect("changed chat yields a batch");
        assert_eq!(batch.chats.len(), 1);
        assert_eq!(batch.chats[0].jid, b);
        assert!(batch.shared.is_none());
        assert!(batch.deleted.is_empty());
        batch.write().unwrap();

        let conn = Connection::open(&path).unwrap();
        let name: String = conn
            .query_row("SELECT name FROM chats WHERE jid = ?1", params![a.as_str()], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(name, "TAMPERED");

        let loaded = Store::load_from(&path).unwrap();
        assert_eq!(loaded.get(&b).unwrap().messages.len(), 2);
        assert_eq!(loaded.get(&a).unwrap().name.as_deref(), Some("TAMPERED"));
    }

    #[test]
    fn batch_deletes_removed_chat() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chats.db");

        let mut store = Store::default();
        let a = jid("111@s.whatsapp.net");
        let b = jid("222@s.whatsapp.net");
        store.add_local(&a, msg("a1", "A", 1, false));
        store.add_local(&b, msg("b1", "B", 1, false));
        store.persist_to(&path).unwrap();
        let mut saver = Saver::new_at(&store, path.clone());

        store.clear_chat(&a, true);
        let batch = saver.batch(&store).expect("delete yields a batch");
        assert_eq!(batch.deleted, vec![a.clone()]);
        batch.write().unwrap();

        let loaded = Store::load_from(&path).unwrap();
        assert!(loaded.get(&a).is_none());
        assert!(loaded.get(&b).is_some());

        let conn = Connection::open(&path).unwrap();
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM chats WHERE jid = ?1",
                params![a.as_str()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0);
        let msgs: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE chat_jid = ?1",
                params![a.as_str()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(msgs, 0);
    }

    #[test]
    fn batch_shared_change_rewrites_names() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chats.db");

        let mut store = Store::default();
        let chat_id = jid("15551112222@s.whatsapp.net");
        store.add_local(&chat_id, msg("m1", "hi", 1, false));
        store.set_names(NameKind::Saved, vec![(chat_id.clone(), "Old".into())]);
        store.persist_to(&path).unwrap();
        let mut saver = Saver::new_at(&store, path.clone());

        // Tamper contact + chat name so we can see a shared rewrite land.
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute(
                "UPDATE contacts SET saved = 'TAMPERED' WHERE jid = ?1",
                params![chat_id.as_str()],
            )
            .unwrap();
            conn.execute(
                "UPDATE chats SET name = 'TAMPERED' WHERE jid = ?1",
                params![chat_id.as_str()],
            )
            .unwrap();
        }

        store.set_names(NameKind::Saved, vec![(chat_id.clone(), "New Friend".into())]);
        let batch = saver.batch(&store).expect("shared change yields a batch");
        assert!(batch.shared.is_some());
        assert!(batch.chats.iter().any(|c| c.jid == chat_id));
        batch.write().unwrap();

        let loaded = Store::load_from(&path).unwrap();
        assert_eq!(
            loaded.contacts.get(&chat_id).and_then(|c| c.saved.as_deref()),
            Some("New Friend")
        );
        assert_eq!(loaded.get(&chat_id).unwrap().name.as_deref(), Some("New Friend"));
    }

    #[test]
    fn saver_round_trip_matches_store() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chats.db");

        let mut store = sample_store(Some(existing_avatar(dir.path())));
        let mut saver = Saver::new_at(&store, path.clone());
        saver.forget();
        saver.batch(&store).expect("full write").write().unwrap();

        store.add_local(&jid("15551112222@s.whatsapp.net"), msg("m4", "more", 400, true));
        saver.batch(&store).expect("delta").write().unwrap();

        let loaded = Store::load_from(&path).unwrap();
        assert_store_eq(&loaded, &store);
    }

    #[test]
    fn forget_forces_full_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chats.db");

        let store = sample_store(Some(existing_avatar(dir.path())));
        store.persist_to(&path).unwrap();
        let mut saver = Saver::new_at(&store, path.clone());
        assert!(saver.batch(&store).is_none());

        saver.forget();
        let batch = saver.batch(&store).expect("forget forces a batch");
        assert!(batch.shared.is_some());
        assert_eq!(batch.chats.len(), store.chats.len());
        batch.write().unwrap();

        let loaded = Store::load_from(&path).unwrap();
        assert_store_eq(&loaded, &store);
    }

    #[test]
    fn load_drops_missing_avatar_and_media_paths() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chats.db");
        let missing_avatar = dir.path().join("no-avatar.jpg");
        let missing_media = dir.path().join("no-media.jpg");
        let missing_me = dir.path().join("no-me.jpg");
        let present_media = dir.path().join("yes-media.jpg");
        std::fs::write(&present_media, b"ok").unwrap();

        let mut store = Store::default();
        store.set_profile("Me".into(), Some(missing_me.clone()));
        let chat_id = jid("15551112222@s.whatsapp.net");
        let mut m = msg("m1", "pic", 100, false);
        let mut med = media(MediaKind::Image);
        med.file = Some(missing_media.clone());
        m.media = Some(med);
        store.add_local(&chat_id, m);
        let mut m2 = msg("m2", "ok", 200, false);
        let mut med2 = media(MediaKind::Image);
        med2.file = Some(present_media.clone());
        m2.media = Some(med2);
        store.add_local(&chat_id, m2);
        store.get_mut(&chat_id).unwrap().avatar = Some(missing_avatar.clone());
        store.get_mut(&chat_id).unwrap().avatar_checked = 12345;

        store.persist_to(&path).unwrap();
        let loaded = Store::load_from(&path).unwrap();

        assert!(loaded.me_avatar.is_none());
        let chat = loaded.get(&chat_id).unwrap();
        assert!(chat.avatar.is_none());
        assert_eq!(chat.avatar_checked, 0);
        assert!(chat.messages[0].media.as_ref().unwrap().file.is_none());
        assert_eq!(
            chat.messages[1].media.as_ref().unwrap().file.as_deref(),
            Some(present_media.as_path())
        );
    }
}
