//! SQLite persistence for the chat store.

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
                stmt.execute(params![jid.as_str(), contact.saved, contact.push])?;
            }
        }

        {
            let mut stmt = tx.prepare("INSERT INTO aliases(lid, pn) VALUES(?1, ?2)")?;
            for (lid, pn) in &self.aliases {
                stmt.execute(params![lid.as_str(), pn.as_str()])?;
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
                    chat.jid.as_str(),
                    chat.name,
                    chat.push_name,
                    chat.unread as i64,
                    path_to_text(chat.avatar.as_deref()),
                    chat.avatar_checked,
                ])?;
                for message in &chat.messages {
                    let payload = serde_json::to_string(message).unwrap_or_else(|_| "{}".into());
                    msg_stmt.execute(params![
                        chat.jid.as_str(),
                        message.id.as_str(),
                        message.timestamp,
                        payload,
                    ])?;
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
        }
    }

    #[test]
    fn sqlite_round_trip_preserves_store() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chats.db");

        let mut store = Store::default();
        store.set_me(vec![jid("15550000000@s.whatsapp.net"), jid("me@lid")]);
        store.set_profile("Me Name".into(), Some(PathBuf::from("/tmp/fake-avatar.jpg")));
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
        for (id, chat) in &store.chats {
            let got = loaded.get(id).unwrap();
            assert_eq!(got.name, chat.name);
            assert_eq!(got.push_name, chat.push_name);
            assert_eq!(got.unread, chat.unread);
            assert_eq!(got.messages.len(), chat.messages.len());
            for (a, b) in got.messages.iter().zip(chat.messages.iter()) {
                assert_eq!(serde_json::to_value(a).unwrap(), serde_json::to_value(b).unwrap());
            }
        }
        // Ephemeral typing must not persist.
        assert!(loaded.get(&chat_id).unwrap().typing.is_empty());
        // Revision counters are #[serde(skip)] and start fresh after load.
        assert_eq!(loaded.revision(), 0);
        assert_eq!(loaded.shared_revision(), 0);
        assert_eq!(loaded.avatar_revision(), 0);
        assert_eq!(loaded.chat_revision(&chat_id), 0);
    }
}
