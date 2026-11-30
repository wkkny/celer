//! In-memory chat store: every chat and message Celer has seen.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::domain::model::{
    Chat, Delivery, HistoryChat, Jid, Media, MediaKind, Message, MessageId, NameKind, Reaction,
    Reactor, WaMessage,
};

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Store {
    pub(crate) chats: HashMap<Jid, Chat>,
    /// Everyone we know a name for, chat or not (group members included).
    #[serde(default)]
    pub(crate) contacts: HashMap<Jid, Contact>,
    /// WhatsApp's private per-user ids (`…@lid`) → phone-number JIDs.
    #[serde(default)]
    pub(crate) aliases: HashMap<Jid, Jid>,
    /// Our own JIDs.
    #[serde(default)]
    pub(crate) me: Vec<Jid>,
    /// Our own display name and profile picture.
    #[serde(default)]
    pub(crate) me_name: Option<String>,
    #[serde(default)]
    pub(crate) me_avatar: Option<PathBuf>,
    /// The emoji in the quick reaction bar, in order (empty: defaults).
    #[serde(default)]
    pub(crate) quick_reactions: Vec<String>,
    /// Change counters for the UI's caches; never saved. See `revision`.
    #[serde(skip)]
    pub(crate) revs: Revisions,
}

/// How many times parts of the store have changed. Bumped by every mutating
/// method, so callers never have to remember to mark anything dirty.
#[derive(Clone, Debug, Default)]
pub(crate) struct Revisions {
    /// Any change at all.
    any: u64,
    /// Per chat (canonical JID): its messages, unread count, typing, name, picture…
    chats: HashMap<Jid, u64>,
    /// Things every conversation can show: names, aliases, our own ids/profile,
    /// quick reactions. Also bumped by changes to all chats at once.
    shared: u64,
    /// Any chat's or contact's profile picture.
    avatars: u64,
}

/// One row of the composer's `@` mention picker.
#[derive(Clone, Debug, PartialEq)]
pub struct MentionCandidate {
    /// Who to mention (as the store knows them; the send path re-addresses).
    pub jid: Jid,
    /// What the inserted token shows after `@`; equals `Store::mention_name(jid)`.
    pub name: String,
    /// Second line: `+<phone>` when known, otherwise `~<push name>`, or empty.
    pub detail: String,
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
    pub key: Jid,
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

fn is_mention_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_mention_boundary(after: &str) -> bool {
    after.chars().next().is_none_or(|c| !is_mention_word_char(c))
}

/// Byte length of `needle` as a case-insensitive prefix of `haystack`, if any.
fn prefix_len_ignore_case(haystack: &str, needle: &str) -> Option<usize> {
    let mut chars = haystack.char_indices();
    let mut end = 0;
    for nc in needle.chars() {
        let (pos, hc) = chars.next()?;
        if !eq_ignore_case(nc, hc) {
            return None;
        }
        end = pos + hc.len_utf8();
    }
    Some(end)
}

fn eq_ignore_case(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

impl Store {
    pub fn get(&self, jid: &Jid) -> Option<&Chat> {
        self.chats.get(jid)
    }

    /// Bumped by every change to the store.
    pub fn revision(&self) -> u64 {
        self.revs.any
    }

    /// Bumped by every change to this chat (or to all chats at once).
    pub fn chat_revision(&self, jid: &Jid) -> u64 {
        let canon = self.canonical(jid);
        self.revs.chats.get(&canon).copied().unwrap_or(0) + self.revs.shared
    }

    /// Bumped by changes every conversation can show (see `Revisions::shared`).
    pub fn shared_revision(&self) -> u64 {
        self.revs.shared
    }

    /// Bumped by any profile-picture change.
    pub fn avatar_revision(&self) -> u64 {
        self.revs.avatars
    }

    fn touch_chat(&mut self, jid: &Jid) {
        self.revs.any += 1;
        let canon = self.canonical(jid);
        *self.revs.chats.entry(canon).or_insert(0) += 1;
    }

    /// Forgets everything (we were logged out) while keeping the change
    /// counters climbing, so no cache built before can look current again.
    pub fn reset(&mut self) {
        let revs = std::mem::take(&mut self.revs);
        *self = Store { revs, ..Store::default() };
        self.touch_shared();
        self.touch_avatars();
    }

    fn touch_shared(&mut self) {
        self.revs.any += 1;
        self.revs.shared += 1;
    }

    fn touch_avatars(&mut self) {
        self.revs.any += 1;
        self.revs.avatars += 1;
    }

    pub fn get_mut(&mut self, jid: &Jid) -> Option<&mut Chat> {
        if !self.chats.contains_key(jid) {
            return None;
        }
        self.touch_chat(jid);
        self.chats.get_mut(jid)
    }

    fn entry(&mut self, jid: &Jid) -> &mut Chat {
        self.touch_chat(jid);
        self.chats.entry(jid.clone()).or_insert_with(|| Chat::new(jid.clone()))
    }

    /// Chats ordered by most recent activity, empty ones last.
    pub fn sorted(&self) -> Vec<&Chat> {
        let mut chats: Vec<&Chat> = self.chats.values().collect();
        chats.sort_by(|a, b| b.last_timestamp().cmp(&a.last_timestamp()).then(a.jid.cmp(&b.jid)));
        chats
    }

    /// Chats whose profile picture hasn't been checked in the last day.
    pub fn stale_avatars(&self, now: i64) -> Vec<Jid> {
        let cutoff = now - 24 * 60 * 60;
        let mut chats: Vec<&Chat> = self
            .chats
            .values()
            .filter(|c| c.avatar_checked < cutoff)
            .collect();
        // Most recently active first, so the visible rows fill in first.
        chats.sort_by_key(|c| std::cmp::Reverse(c.last_timestamp()));
        chats.into_iter().map(|c| c.jid.clone()).collect()
    }

    pub fn set_avatar(&mut self, jid: &Jid, path: Option<PathBuf>, now: i64) {
        if !self.chats.contains_key(jid) {
            return;
        }
        self.touch_chat(jid);
        self.touch_avatars();
        if let Some(chat) = self.chats.get_mut(jid) {
            chat.avatar = path;
            chat.avatar_checked = now;
        }
    }

    /// People to start a chat with or add to a group: everyone with a name and
    /// a phone number, best names first, filtered by `query`.
    pub fn contact_list(&self, query: &str) -> Vec<(Jid, String)> {
        let query = query.to_lowercase();
        let digits: String = query.chars().filter(|c| c.is_ascii_digit()).collect();
        let mut list: Vec<(Jid, String)> = self
            .contacts
            .iter()
            .filter(|(jid, _)| jid.is_phone() && !self.is_me(jid))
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
                    || (!digits.is_empty() && jid.as_str().contains(&digits))
            })
            .collect();
        // Saved contacts before "~" names, then alphabetical.
        list.sort_by(|a, b| a.1.starts_with('~').cmp(&b.1.starts_with('~')).then(a.1.to_lowercase().cmp(&b.1.to_lowercase())));
        list
    }

    /// Makes sure a chat exists (for starting a new conversation).
    pub fn ensure_chat(&mut self, jid: &Jid) {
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
    pub fn saved_media(&self, kind: MediaKind) -> Vec<(Jid, MessageId, Media)> {
        let mut found: Vec<(i64, (&Jid, &MessageId), &Media)> = self
            .chats
            .values()
            .flat_map(|c| c.messages.iter().map(move |m| (&c.jid, m)))
            .filter(|(_, m)| !m.deleted)
            .filter_map(|(chat, m)| {
                m.media.as_ref().filter(|media| media.kind == kind).map(|media| (m.timestamp, (chat, &m.id), media))
            })
            // Sendable: we have the file, or the CDN reference to forward.
            // Sendable: we have the file, or a CDN reference not yet known to
            // have expired.
            .filter(|(_, _, media)| {
                media.file.is_some() || (media.source.is_some() && !media.unavailable)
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
            .map(|(_, (chat, id), media)| (chat.clone(), id.clone(), media.clone()))
            .take(120)
            .collect()
    }

    pub fn forget_downloads(&mut self) {
        self.touch_shared();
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
        self.touch_shared();
        self.touch_avatars();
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
            && !h.chat.is_group()
        {
            let key = self.canonical(&h.chat);
            let learned = {
                let contact = self.contacts.entry(key).or_default();
                if contact.push.as_deref().is_none_or(|n| !is_real_name(n)) {
                    contact.push = Some(name.to_string());
                    true
                } else {
                    false
                }
            };
            if learned {
                self.touch_shared();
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
            crate::domain::emoji::DEFAULT_QUICK.iter().map(|e| e.to_string()).collect()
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
        } else if quick.len() >= crate::domain::emoji::MAX_QUICK {
            return false;
        } else {
            quick.push(emoji.to_string());
        }
        self.quick_reactions = quick;
        self.touch_shared();
        true
    }

    pub fn set_profile(&mut self, name: String, avatar: Option<PathBuf>) {
        self.touch_shared();
        if !name.trim().is_empty() {
            self.me_name = Some(name);
        }
        if avatar.is_some() {
            self.touch_avatars();
            self.me_avatar = avatar;
        }
    }

    /// (name, phone number, picture) of the linked account.
    pub fn profile(&self) -> (Option<String>, Option<String>, Option<PathBuf>) {
        let phone = self.me.iter().find_map(|j| j.phone());
        (self.me_name.clone(), phone, self.me_avatar.clone())
    }

    pub fn set_me(&mut self, jids: Vec<Jid>) {
        self.touch_shared();
        self.me = jids.into_iter().map(|j| j.bare()).collect();
    }

    pub fn is_me(&self, jid: &Jid) -> bool {
        let jid = jid.bare();
        self.me.contains(&jid) || self.me.contains(&self.canonical(&jid))
    }

    /// The phone-number JID for `jid` when we know it, else `jid` itself.
    pub fn canonical(&self, jid: &Jid) -> Jid {
        let jid = jid.bare();
        self.aliases.get(&jid).cloned().unwrap_or(jid)
    }

    pub fn add_aliases(&mut self, pairs: Vec<(Jid, Jid)>) {
        if pairs.is_empty() {
            return;
        }
        self.touch_shared();
        for (lid, pn) in pairs {
            let (lid, pn) = (lid.bare(), pn.bare());
            // Names learnt under the private id move over to the number.
            if let Some(contact) = self.contacts.remove(&lid) {
                let entry = self.contacts.entry(pn.clone()).or_default();
                entry.saved = better_name(entry.saved.take(), contact.saved);
                entry.push = better_name(entry.push.take(), contact.push);
            }
            let touches_chat = self.chats.contains_key(&lid) || self.chats.contains_key(&pn);
            self.aliases.insert(lid, pn.clone());
            // After the alias is stored, both JIDs share the phone canonical.
            if touches_chat {
                self.touch_chat(&pn);
            }
        }
    }

    fn learn_push_name(&mut self, jid: &Jid, name: &str) {
        if !is_real_name(name) {
            return;
        }
        self.touch_shared();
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
    pub fn sender_name(&self, sender_jid: &Jid, fallback_push: Option<&str>) -> SenderName {
        let key = self.canonical(sender_jid);
        let phone = key.phone();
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

    /// The name to show for an `@mention` of `jid`: our own name for us,
    /// otherwise the sender label without its `~ ` push-name marker.
    pub fn mention_name(&self, jid: &Jid) -> String {
        if self.is_me(jid) {
            return self.me_name.clone().filter(|n| is_real_name(n)).unwrap_or_else(|| "You".into());
        }
        let name = self.sender_name(jid, None).name;
        match name.strip_prefix("~ ") {
            Some(push) => push.to_string(),
            None if name == "Unknown member" => format!("+{}", jid.user()),
            None => name,
        }
    }

    /// True when any of the last `chat.unread` incoming messages mentions us.
    pub fn has_unread_mention(&self, chat: &Chat) -> bool {
        chat.messages
            .iter()
            .rev()
            .filter(|m| !m.from_me)
            .take(chat.unread)
            .any(|m| m.mentions.iter().any(|j| self.is_me(j)))
    }

    /// In groups, the JID WhatsApp expects for mentions / participants: the
    /// person's `@lid` when we know one, otherwise their phone JID.
    pub fn group_address(&self, jid: &Jid) -> Jid {
        let canon = self.canonical(jid);
        if canon.is_lid() {
            return canon;
        }
        self.aliases
            .iter()
            .find(|(_, pn)| *pn == &canon)
            .map(|(lid, _)| lid.clone())
            .unwrap_or(canon)
    }

    /// People we can `@mention` in `chat`: distinct `sender_jid`s and mention
    /// JIDs from its messages, minus ourselves. Deduped by canonical JID.
    pub fn known_mention_targets(&self, chat: &Chat) -> Vec<Jid> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        let mut push = |j: &Jid| {
            if self.is_me(j) {
                return;
            }
            let key = self.canonical(j);
            if seen.insert(key) {
                out.push(j.clone());
            }
        };
        for m in &chat.messages {
            if let Some(s) = &m.sender_jid {
                push(s);
            }
            for j in &m.mentions {
                push(j);
            }
        }
        out
    }

    /// Replace the cached participant list for a group chat and learn any
    /// lid↔phone aliases from the members. No-op when `chat` is missing.
    pub fn set_group_members(&mut self, chat: &Jid, members: Vec<(Jid, Option<Jid>)>) {
        if !self.chats.contains_key(chat) {
            return;
        }
        let aliases: Vec<(Jid, Jid)> = members
            .iter()
            .filter_map(|(jid, phone)| phone.as_ref().map(|pn| (jid.clone(), pn.clone())))
            .collect();
        self.add_aliases(aliases);
        let jids: Vec<Jid> = members.into_iter().map(|(jid, _)| jid).collect();
        self.touch_chat(chat);
        if let Some(c) = self.chats.get_mut(chat) {
            c.members = jids;
        }
    }

    /// People the composer's `@` picker offers in `chat`, filtered by `query`
    /// (the text typed after `@`). Empty for 1:1 chats. Never includes us.
    /// Matches name, push name or phone digits, case-insensitively.
    pub fn mention_candidates(&self, chat: &Jid, query: &str) -> Vec<MentionCandidate> {
        let Some(chat) = self.get(chat) else {
            return Vec::new();
        };
        if !chat.is_group() {
            return Vec::new();
        }

        let mut seen = HashSet::new();
        let mut jids = Vec::new();
        let mut push = |j: &Jid| {
            if self.is_me(j) {
                return;
            }
            let key = self.canonical(j);
            if seen.insert(key) {
                jids.push(j.clone());
            }
        };
        for j in &chat.members {
            push(j);
        }
        for j in self.known_mention_targets(chat) {
            push(&j);
        }

        let query_lower = query.to_lowercase();
        let query_digits: String = query.chars().filter(|c| c.is_ascii_digit()).collect();

        let mut matched: Vec<(bool /* prefix */, MentionCandidate)> = jids
            .into_iter()
            .filter_map(|jid| {
                let name = self.mention_name(&jid);
                let canon = self.canonical(&jid);
                let phone = canon.phone();
                let push_name = self
                    .contacts
                    .get(&canon)
                    .and_then(|c| c.push.as_deref())
                    .filter(|n| is_real_name(n));

                let name_l = name.to_lowercase();
                let push_l = push_name.map(|p| p.to_lowercase());
                let matches = query.is_empty()
                    || name_l.contains(&query_lower)
                    || push_l.as_ref().is_some_and(|p| p.contains(&query_lower))
                    || (!query_digits.is_empty()
                        && phone.as_ref().is_some_and(|p| p.contains(&query_digits)));
                if !matches {
                    return None;
                }

                let is_prefix = query.is_empty()
                    || name_l.starts_with(&query_lower)
                    || push_l.as_ref().is_some_and(|p| p.starts_with(&query_lower));

                let detail = if let Some(phone) = phone {
                    phone
                } else if let Some(push) = push_name.filter(|p| *p != name.as_str()) {
                    format!("~{push}")
                } else {
                    String::new()
                };

                Some((
                    is_prefix,
                    MentionCandidate {
                        jid,
                        name,
                        detail,
                    },
                ))
            })
            .collect();

        matched.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase()))
        });
        matched.into_iter().map(|(_, c)| c).collect()
    }

    /// Encode outgoing `@Name` / `@digits` mentions in a **group** message.
    ///
    /// Replaces each matched token with `@<user part>` of the person's group
    /// address (lid preferred) and returns those JIDs. In 1:1 chats the text
    /// is unchanged and `mentions` is empty.
    ///
    /// `explicit` (e.g. from a future composer picker) are the only candidates
    /// when non-empty, so they need not appear in chat history. Otherwise
    /// candidates come from [`Self::known_mention_targets`].
    pub fn encode_mentions(&self, chat: &Chat, text: &str, explicit: &[Jid]) -> (String, Vec<Jid>) {
        if !chat.is_group() {
            return (text.to_string(), Vec::new());
        }
        let raw: Vec<Jid> = if explicit.is_empty() {
            self.known_mention_targets(chat)
        } else {
            explicit.iter().filter(|j| !self.is_me(j)).cloned().collect()
        };
        if raw.is_empty() {
            return (text.to_string(), Vec::new());
        }

        // Address once; keep (addressed_jid, display_name) for matching.
        let mut candidates: Vec<(Jid, String)> = raw
            .iter()
            .map(|j| {
                let addr = self.group_address(j);
                let name = self.mention_name(j);
                (addr, name)
            })
            .collect();
        // Longest name first so "Anna" wins over "Ann".
        candidates.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.1.cmp(&b.1)));

        let mut out = String::with_capacity(text.len());
        let mut mentions = Vec::new();
        let mut mentioned = HashSet::new();
        let mut rest = text;
        while let Some(at) = rest.find('@') {
            let before = &rest[..at];
            // `@` must start a token (start of text or after a non-word char).
            let token_ok = before
                .chars()
                .next_back()
                .is_none_or(|c| !is_mention_word_char(c));
            out.push_str(before);
            let after = &rest[at + 1..];
            if !token_ok {
                out.push('@');
                rest = after;
                continue;
            }

            let mut matched: Option<(usize, Jid)> = None;
            for (addr, name) in &candidates {
                if name.is_empty() {
                    continue;
                }
                if let Some(n) = prefix_len_ignore_case(after, name)
                    && is_mention_boundary(&after[n..])
                {
                    matched = Some((n, addr.clone()));
                    break;
                }
            }
            if matched.is_none() {
                let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
                if !digits.is_empty() && is_mention_boundary(&after[digits.len()..]) {
                    matched = candidates.iter().find_map(|(addr, _)| {
                        let phone = self.canonical(addr);
                        let phone_user = phone.user();
                        (addr.user() == digits || phone_user == digits).then(|| (digits.len(), addr.clone()))
                    });
                }
            }

            match matched {
                Some((n, addr)) => {
                    out.push('@');
                    out.push_str(addr.user());
                    if mentioned.insert(addr.clone()) {
                        mentions.push(addr);
                    }
                    rest = &after[n..];
                }
                None => {
                    out.push('@');
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        (out, mentions)
    }

    pub fn set_names(&mut self, kind: NameKind, names: Vec<(Jid, String)>) {
        if names.is_empty() {
            return;
        }
        self.touch_shared();
        for (jid, name) in names {
            if !is_real_name(&name) && !jid.is_group() {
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

    pub fn add_local(&mut self, jid: &Jid, message: Message) {
        self.entry(jid).insert(message);
    }

    pub fn set_delivery(&mut self, jid: &Jid, ids: &[MessageId], delivery: Delivery) -> bool {
        let changed = {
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
        };
        if changed {
            self.touch_chat(jid);
        }
        changed
    }

    /// Sets (or with an empty emoji, clears) `sender`'s reaction on a message.
    pub fn apply_reaction(&mut self, chat: &Jid, target: &MessageId, sender: &Reactor, emoji: &str) -> bool {
        let sender = match sender {
            Reactor::Me => Reactor::Me,
            Reactor::Member(j) => Reactor::Member(self.canonical(j)),
        };
        {
            let Some(message) = self
                .chats
                .get_mut(chat)
                .and_then(|c| c.messages.iter_mut().rev().find(|m| m.id == *target))
            else {
                return false;
            };
            message.reactions.retain(|r| r.sender != sender);
            if !emoji.is_empty() {
                message.reactions.push(Reaction { sender, emoji: emoji.to_string() });
            }
        }
        self.touch_chat(chat);
        true
    }

    /// "Delete for everyone": keep a placeholder, drop everything else.
    /// Returns any local media/thumbnail files for the shell to delete,
    /// or `None` if the message wasn't found.
    pub fn mark_deleted(&mut self, chat: &Jid, id: &MessageId) -> Option<Vec<PathBuf>> {
        let files = {
            let m = self.chats.get_mut(chat)?.messages.iter_mut().rev().find(|m| m.id == *id)?;
            let mut files = Vec::new();
            if let Some(media) = m.media.as_ref() {
                if let Some(file) = &media.file {
                    files.push(file.clone());
                }
                if let Some(thumb) = &media.thumbnail {
                    files.push(thumb.clone());
                }
            }
            m.deleted = true;
            m.text.clear();
            m.media = None;
            m.link = None;
            m.quote = None;
            m.reactions.clear();
            files
        };
        self.touch_chat(chat);
        Some(files)
    }

    /// "Delete for me" elsewhere: the message disappears entirely.
    pub fn remove_message(&mut self, chat: &Jid, id: &MessageId) -> bool {
        let changed = {
            let Some(c) = self.chats.get_mut(chat) else { return false };
            let before = c.messages.len();
            c.messages.retain(|m| m.id != *id);
            c.messages.len() != before
        };
        if changed {
            self.touch_chat(chat);
        }
        changed
    }

    pub fn edit_message(&mut self, chat: &Jid, id: &MessageId, text: String) -> bool {
        {
            let Some(m) = self.chats.get_mut(chat).and_then(|c| c.messages.iter_mut().rev().find(|m| m.id == *id)) else {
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
        }
        self.touch_chat(chat);
        true
    }

    pub fn clear_chat(&mut self, chat: &Jid, delete: bool) {
        if delete {
            if self.chats.remove(chat).is_some() {
                self.touch_chat(chat);
            }
        } else if self.chats.contains_key(chat) {
            self.touch_chat(chat);
            if let Some(c) = self.chats.get_mut(chat) {
                c.messages.clear();
                c.unread = 0;
            }
        }
    }

    pub fn message(&self, chat: &Jid, id: &MessageId) -> Option<&Message> {
        self.chats.get(chat)?.messages.iter().rev().find(|m| m.id == *id)
    }

    pub fn media_mut(&mut self, jid: &Jid, id: &MessageId) -> Option<&mut Media> {
        self.chats
            .get(jid)
            .and_then(|c| c.messages.iter().rev().find(|m| m.id == *id))
            .and_then(|m| m.media.as_ref())?;
        self.touch_chat(jid);
        self.chats
            .get_mut(jid)?
            .messages
            .iter_mut()
            .rev()
            .find(|m| m.id == *id)?
            .media
            .as_mut()
    }

    pub fn confirm_sent(&mut self, jid: &Jid, local_id: &MessageId, id: MessageId) {
        let found = {
            if let Some(m) = self
                .chats
                .get_mut(jid)
                .and_then(|c| c.messages.iter_mut().find(|m| m.id == *local_id))
            {
                m.id = id;
                if m.delivery == Delivery::Pending {
                    m.delivery = Delivery::Sent;
                }
                true
            } else {
                false
            }
        };
        if found {
            self.touch_chat(jid);
        }
    }

    pub fn fail_sent(&mut self, jid: &Jid, local_id: &MessageId) {
        let found = {
            if let Some(m) = self
                .chats
                .get_mut(jid)
                .and_then(|c| c.messages.iter_mut().find(|m| m.id == *local_id))
            {
                m.delivery = Delivery::Failed;
                true
            } else {
                false
            }
        };
        if found {
            self.touch_chat(jid);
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


#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::model::{MediaSource, Quote};
    use std::path::PathBuf;

    fn jid(s: &str) -> Jid {
        Jid::new(s)
    }

    fn mid(s: &str) -> MessageId {
        MessageId::new(s)
    }

    fn chat(s: &str) -> Chat {
        Chat {
            jid: jid(s),
            name: None,
            push_name: None,
            messages: Vec::new(),
            unread: 0,
            avatar: None,
            avatar_checked: 0,
            typing: Vec::new(),
            members: Vec::new(),
        }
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

    fn wa_msg(chat: &str, id: &str, text: &str, ts: i64, from_me: bool) -> WaMessage {
        WaMessage {
            chat: jid(chat),
            id: mid(id),
            from_me,
            text: text.into(),
            timestamp: ts,
            delivery: if from_me { Delivery::Pending } else { Delivery::Delivered },
            sender_name: None,
            sender_jid: None,
            sender_alias: None,
            media: None,
            quote: None,
            mentions: Vec::new(),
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
            waveform: None,
        }
    }

    // --- helpers ---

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
        assert_eq!(jid("123:4@s.whatsapp.net").bare(), jid("123@s.whatsapp.net"));
        assert_eq!(jid("123@s.whatsapp.net").bare(), jid("123@s.whatsapp.net"));
        assert_eq!(jid("no-at").bare(), jid("no-at"));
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

    // --- Store: live / history ---

    #[test]
    fn add_live_dedup_order_unread() {
        let mut store = Store::default();
        let chat_id = jid("111@s.whatsapp.net");

        assert!(store.add_live(wa_msg(chat_id.as_str(), "b", "second", 200, false), false));
        assert!(store.add_live(wa_msg(chat_id.as_str(), "a", "first", 100, false), false));
        assert!(!store.add_live(wa_msg(chat_id.as_str(), "a", "first-again", 100, false), false));

        let c = store.get(&chat_id).unwrap();
        assert_eq!(c.messages.len(), 2);
        assert_eq!(c.messages[0].id, mid("a"));
        assert_eq!(c.messages[1].id, mid("b"));
        assert_eq!(c.unread, 2);

        // Open chat: no unread bump.
        assert!(store.add_live(wa_msg(chat_id.as_str(), "c", "open", 300, false), true));
        assert_eq!(store.get(&chat_id).unwrap().unread, 2);

        // Outgoing clears unread.
        assert!(store.add_live(wa_msg(chat_id.as_str(), "d", "me", 400, true), false));
        assert_eq!(store.get(&chat_id).unwrap().unread, 0);
    }

    #[test]
    fn add_live_clears_typing_and_fills_media_on_dup() {
        let mut store = Store::default();
        let chat_id = jid("111@s.whatsapp.net");
        store.ensure_chat(&chat_id);
        store.get_mut(&chat_id).unwrap().set_typing(jid("x@s.whatsapp.net"), true, false);
        assert!(!store.get(&chat_id).unwrap().typing.is_empty());

        let mut first = wa_msg(chat_id.as_str(), "m1", "Photo", 100, false);
        assert!(store.add_live(first.clone(), true));
        assert!(store.get(&chat_id).unwrap().typing.is_empty());

        first.media = Some(media(MediaKind::Image));
        assert!(!store.add_live(first, true));
        assert!(store.get(&chat_id).unwrap().messages[0].media.is_some());
    }

    #[test]
    fn add_history_max_unread_and_insert() {
        let mut store = Store::default();
        let chat_id = jid("222@s.whatsapp.net");
        store.add_history(HistoryChat {
            chat: chat_id.clone(),
            name: Some("Pat".into()),
            unread: 3,
            messages: vec![
                wa_msg(chat_id.as_str(), "2", "b", 200, false),
                wa_msg(chat_id.as_str(), "1", "a", 100, false),
            ],
        });
        store.add_history(HistoryChat {
            chat: chat_id.clone(),
            name: None,
            unread: 1,
            messages: vec![wa_msg(chat_id.as_str(), "2", "b", 200, false)],
        });
        let c = store.get(&chat_id).unwrap();
        assert_eq!(c.unread, 3);
        assert_eq!(c.messages.len(), 2);
        assert_eq!(c.name.as_deref(), Some("Pat"));
        assert_eq!(store.contacts[&chat_id].push.as_deref(), Some("Pat"));
    }

    #[test]
    fn unread_receipts_take_last_unread_incoming() {
        let mut store = Store::default();
        let chat_id = jid("333@s.whatsapp.net");
        for (id, ts, from_me) in [("a", 1, false), ("b", 2, true), ("c", 3, false), ("d", 4, false)] {
            let mut m = wa_msg(chat_id.as_str(), id, id, ts, from_me);
            m.sender_jid = (!from_me).then(|| jid("sender@s.whatsapp.net"));
            store.add_live(m, false);
        }
        store.get_mut(&chat_id).unwrap().unread = 2;
        let receipts = store.get(&chat_id).unwrap().unread_receipts();
        assert_eq!(receipts.len(), 2);
        assert_eq!(receipts[0].0, mid("d"));
        assert_eq!(receipts[1].0, mid("c"));
    }

    // --- aliases / names ---

    #[test]
    fn aliases_canonical_and_contact_merge() {
        let mut store = Store::default();
        let lid = jid("999@lid");
        let pn = jid("15550001111@s.whatsapp.net");
        store.contacts.insert(
            lid.clone(),
            Contact { saved: Some("SavedLid".into()), push: Some("PushLid".into()) },
        );
        store.contacts.insert(
            pn.clone(),
            Contact { saved: None, push: Some("PushPn".into()) },
        );
        store.add_aliases(vec![(lid.clone(), pn.clone())]);
        assert_eq!(store.canonical(&lid), pn);
        assert_eq!(store.canonical(&jid("999:2@lid")), pn);
        assert!(!store.contacts.contains_key(&lid));
        let c = &store.contacts[&pn];
        assert_eq!(c.saved.as_deref(), Some("SavedLid"));
        assert_eq!(c.push.as_deref(), Some("PushPn")); // existing real push kept
    }

    #[test]
    fn set_names_saved_beats_push_on_chat() {
        let mut store = Store::default();
        let id = jid("15550002222@s.whatsapp.net");
        store.set_names(NameKind::Push, vec![(id.clone(), "Pushy".into())]);
        // Push alone does not create a chat.
        assert!(store.get(&id).is_none());
        store.set_names(NameKind::Saved, vec![(id.clone(), "Saved".into())]);
        assert_eq!(store.get(&id).unwrap().name.as_deref(), Some("Saved"));
        store.set_names(NameKind::Push, vec![(id.clone(), "Pushy".into())]);
        assert_eq!(store.get(&id).unwrap().name.as_deref(), Some("Saved"));
        assert_eq!(store.get(&id).unwrap().push_name.as_deref(), Some("Pushy"));
        let sn = store.sender_name(&id, None);
        assert_eq!(sn.name, "Saved");
        assert!(sn.phone.is_none());
    }

    #[test]
    fn sender_name_push_and_phone_fallback() {
        let mut store = Store::default();
        let id = jid("15550003333@s.whatsapp.net");
        store.set_names(NameKind::Push, vec![(id.clone(), "Zo".into())]);
        // Force a contact entry without creating a chat: learn via contacts.
        store.contacts.insert(id.clone(), Contact { saved: None, push: Some("Zo".into()) });
        let sn = store.sender_name(&id, None);
        assert_eq!(sn.name, "~ Zo");
        assert_eq!(sn.phone.as_deref(), Some("+15550003333"));

        let unknown = store.sender_name(&jid("someone@lid"), None);
        assert_eq!(unknown.name, "Unknown member");
    }

    // --- delivery / send / reactions / edit / delete ---

    #[test]
    fn set_delivery_never_downgrades() {
        let mut store = Store::default();
        let id = jid("1@s.whatsapp.net");
        let mut m = msg("x", "hi", 1, true);
        m.delivery = Delivery::Delivered;
        store.add_local(&id, m);
        assert!(!store.set_delivery(&id, &[mid("x")], Delivery::Sent));
        assert_eq!(store.message(&id, &mid("x")).unwrap().delivery, Delivery::Delivered);
        assert!(store.set_delivery(&id, &[mid("x")], Delivery::Read));
        assert_eq!(store.message(&id, &mid("x")).unwrap().delivery, Delivery::Read);
    }

    #[test]
    fn confirm_and_fail_sent() {
        let mut store = Store::default();
        let id = jid("1@s.whatsapp.net");
        let mut m = msg("local", "hi", 1, true);
        m.delivery = Delivery::Pending;
        store.add_local(&id, m);
        store.confirm_sent(&id, &mid("local"), mid("server"));
        assert_eq!(store.message(&id, &mid("server")).unwrap().delivery, Delivery::Sent);
        store.fail_sent(&id, &mid("server"));
        assert_eq!(store.message(&id, &mid("server")).unwrap().delivery, Delivery::Failed);
    }

    #[test]
    fn apply_reaction_add_replace_remove() {
        let mut store = Store::default();
        let id = jid("1@s.whatsapp.net");
        let target = mid("m");
        let them = Reactor::Member(jid("a@s.whatsapp.net"));
        store.add_local(&id, msg("m", "hi", 1, false));
        assert!(store.apply_reaction(&id, &target, &them, "👍"));
        assert_eq!(store.message(&id, &target).unwrap().reactions.len(), 1);
        assert!(store.apply_reaction(&id, &target, &them, "❤️"));
        assert_eq!(store.message(&id, &target).unwrap().reactions[0].emoji, "❤️");
        assert!(store.apply_reaction(&id, &target, &them, ""));
        assert!(store.message(&id, &target).unwrap().reactions.is_empty());
        assert!(store.apply_reaction(&id, &target, &Reactor::Me, "😂"));
        assert_eq!(store.message(&id, &target).unwrap().reactions[0].sender, Reactor::Me);
    }

    #[test]
    fn mark_deleted_edit_remove_clear() {
        let mut store = Store::default();
        let id = jid("1@s.whatsapp.net");
        let mut m = msg("m", "hi", 1, false);
        m.media = Some(media(MediaKind::Image));
        m.quote = Some(Quote { id: mid("q"), sender_jid: None, text: "q".into() });
        m.reactions = vec![Reaction { sender: Reactor::Me, emoji: "👍".into() }];
        store.add_local(&id, m);
        store.add_local(&id, msg("n", "bye", 2, false));

        assert!(store.edit_message(&id, &mid("m"), "edited".into()));
        assert!(store.message(&id, &mid("m")).unwrap().edited);
        assert_eq!(store.message(&id, &mid("m")).unwrap().media.as_ref().unwrap().caption.as_deref(), Some("edited"));

        assert_eq!(store.mark_deleted(&id, &mid("m")), Some(Vec::new()));
        let del = store.message(&id, &mid("m")).unwrap();
        assert!(del.deleted);
        assert!(del.text.is_empty());
        assert!(del.media.is_none());
        assert!(del.quote.is_none());
        assert!(del.reactions.is_empty());
        assert!(!store.edit_message(&id, &mid("m"), "nope".into()));

        assert!(store.remove_message(&id, &mid("n")));
        assert!(store.message(&id, &mid("n")).is_none());
        assert_eq!(store.get(&id).unwrap().messages.len(), 1);

        store.clear_chat(&id, false);
        assert!(store.get(&id).unwrap().messages.is_empty());
        store.clear_chat(&id, true);
        assert!(store.get(&id).is_none());
    }

    #[test]
    fn toggle_quick_reaction_bounds() {
        let mut store = Store::default();
        let defaults = store.quick_reactions();
        assert_eq!(defaults.len(), crate::domain::emoji::DEFAULT_QUICK.len());

        assert!(store.toggle_quick_reaction("🎉"));
        assert!(store.quick_reactions().contains(&"🎉".into()));
        // Fill to MAX_QUICK then refuse.
        while store.quick_reactions().len() < crate::domain::emoji::MAX_QUICK {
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
        store.set_me(vec![jid("15550000000@s.whatsapp.net")]);
        store.contacts.insert(
            jid("15551111111@s.whatsapp.net"),
            Contact { saved: Some("Bob".into()), push: None },
        );
        store.contacts.insert(
            jid("15552222222@s.whatsapp.net"),
            Contact { saved: None, push: Some("Alice".into()) },
        );
        store.contacts.insert(
            jid("15550000000@s.whatsapp.net"),
            Contact { saved: Some("Me".into()), push: None },
        );
        store.contacts.insert(
            jid("groupmember@lid"),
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
        store.get_mut(&jid("a@s.whatsapp.net")).unwrap().unread = 2;
        store.get_mut(&jid("b@s.whatsapp.net")).unwrap().unread = 1;
        assert_eq!(store.total_unread(), 3);
        let sorted = store.sorted();
        assert_eq!(sorted[0].jid, jid("b@s.whatsapp.net"));
        assert_eq!(sorted[1].jid, jid("a@s.whatsapp.net"));
    }

    // --- typing ---

    #[test]
    fn chat_set_typing_add_replace_clear() {
        let mut c = chat("g@g.us");
        c.set_typing(jid("a@s.whatsapp.net"), true, false);
        assert_eq!(c.typing.len(), 1);
        assert!(!c.typing[0].recording);
        c.set_typing(jid("a@s.whatsapp.net"), true, true);
        assert_eq!(c.typing.len(), 1);
        assert!(c.typing[0].recording);
        c.set_typing(jid("a@s.whatsapp.net"), false, false);
        assert!(c.typing.is_empty());
    }

    #[test]
    fn typing_label_dm_and_group() {
        let mut store = Store::default();
        for (id, name) in [
            ("1@s.whatsapp.net", "Ann"),
            ("2@s.whatsapp.net", "Ben"),
            ("3@s.whatsapp.net", "Cy"),
            ("4@s.whatsapp.net", "Di"),
        ] {
            store.contacts.insert(jid(id), Contact { saved: Some(name.into()), push: None });
        }

        let mut dm = chat("1@s.whatsapp.net");
        dm.set_typing(jid("1@s.whatsapp.net"), true, false);
        assert_eq!(store.typing_label(&dm).as_deref(), Some("typing…"));
        dm.set_typing(jid("1@s.whatsapp.net"), true, true);
        assert_eq!(store.typing_label(&dm).as_deref(), Some("recording…"));

        let mut g = chat("120@g.us");
        g.set_typing(jid("1@s.whatsapp.net"), true, false);
        assert_eq!(store.typing_label(&g).as_deref(), Some("Ann typing…"));
        g.set_typing(jid("2@s.whatsapp.net"), true, false);
        assert_eq!(store.typing_label(&g).as_deref(), Some("Ann and Ben typing…"));
        g.set_typing(jid("3@s.whatsapp.net"), true, false);
        assert_eq!(store.typing_label(&g).as_deref(), Some("Ann, Ben and Cy typing…"));
        g.set_typing(jid("4@s.whatsapp.net"), true, true);
        let label = store.typing_label(&g).unwrap();
        assert!(label.contains("and 2 others"));
        assert!(label.contains("recording…"));
    }

    // --- SQLite round-trip ---

    // --- revision counters ---

    #[test]
    fn revision_bumps_on_add_live() {
        let mut store = Store::default();
        assert_eq!(store.revision(), 0);
        store.add_live(wa_msg("a@s.whatsapp.net", "1", "hi", 1, false), false);
        assert!(store.revision() > 0);
    }

    #[test]
    fn chat_revision_isolated_per_chat() {
        let mut store = Store::default();
        let a = jid("a@s.whatsapp.net");
        let b = jid("b@s.whatsapp.net");
        store.add_live(wa_msg(a.as_str(), "1", "a", 1, false), false);
        store.add_live(wa_msg(b.as_str(), "1", "b", 1, false), false);
        let rev_a = store.chat_revision(&a);
        let rev_b = store.chat_revision(&b);
        store.add_live(wa_msg(a.as_str(), "2", "a2", 2, false), false);
        assert!(store.chat_revision(&a) > rev_a);
        assert_eq!(store.chat_revision(&b), rev_b);
    }

    #[test]
    fn shared_bump_raises_every_chat_revision() {
        let mut store = Store::default();
        let a = jid("a@s.whatsapp.net");
        let b = jid("b@s.whatsapp.net");
        store.add_live(wa_msg(a.as_str(), "1", "a", 1, false), false);
        store.add_live(wa_msg(b.as_str(), "1", "b", 1, false), false);
        let rev_a = store.chat_revision(&a);
        let rev_b = store.chat_revision(&b);
        let shared = store.shared_revision();
        store.set_names(NameKind::Saved, vec![(a.clone(), "Ann".into())]);
        assert!(store.shared_revision() > shared);
        assert!(store.chat_revision(&a) > rev_a);
        assert!(store.chat_revision(&b) > rev_b);
    }

    #[test]
    fn set_avatar_bumps_avatar_revision() {
        let mut store = Store::default();
        let id = jid("a@s.whatsapp.net");
        store.ensure_chat(&id);
        let before = store.avatar_revision();
        store.set_avatar(&id, Some(PathBuf::from("/tmp/x.jpg")), 1_000);
        assert!(store.avatar_revision() > before);
        assert!(store.chat_revision(&id) > 0);
        assert_eq!(store.get(&id).unwrap().avatar_checked, 1_000);
    }

    #[test]
    fn stale_avatars_uses_passed_time() {
        let mut store = Store::default();
        let a = jid("a@s.whatsapp.net");
        let b = jid("b@s.whatsapp.net");
        store.add_live(wa_msg(a.as_str(), "1", "hi", 10, false), false);
        store.add_live(wa_msg(b.as_str(), "2", "hi", 20, false), false);

        let t0 = 1_000_000;
        let day = 24 * 60 * 60;
        // Never checked (avatar_checked == 0): both stale, newest chat first.
        assert_eq!(store.stale_avatars(t0), vec![b.clone(), a.clone()]);

        // Checking `b` at `t0` makes it fresh for 24 hours.
        store.set_avatar(&b, Some(PathBuf::from("/tmp/b.jpg")), t0);
        assert_eq!(store.stale_avatars(t0), vec![a.clone()]);
        assert_eq!(store.stale_avatars(t0 + day), vec![a.clone()]);
        // One second past the 24h window, `b` is stale again.
        assert_eq!(store.stale_avatars(t0 + day + 1), vec![b.clone(), a.clone()]);
    }

    #[test]
    fn mark_deleted_returns_media_and_thumbnail_paths() {
        let mut store = Store::default();
        let id = jid("1@s.whatsapp.net");
        let file = PathBuf::from("/tmp/celer-media.jpg");
        let thumb = PathBuf::from("/tmp/celer-thumb.jpg");
        let mut m = msg("m", "photo", 1, false);
        let mut med = media(MediaKind::Image);
        med.file = Some(file.clone());
        med.thumbnail = Some(thumb.clone());
        m.media = Some(med);
        store.add_local(&id, m);

        assert_eq!(store.mark_deleted(&id, &mid("missing")), None);
        assert_eq!(store.mark_deleted(&id, &mid("m")), Some(vec![file, thumb]));
        let del = store.message(&id, &mid("m")).unwrap();
        assert!(del.deleted);
        assert!(del.media.is_none());
    }

    #[test]
    fn get_mut_bumps_chat_revision() {
        let mut store = Store::default();
        let id = jid("a@s.whatsapp.net");
        store.ensure_chat(&id);
        let before = store.chat_revision(&id);
        let rev = store.revision();
        store.get_mut(&id).unwrap().unread = 3;
        assert!(store.revision() > rev);
        assert!(store.chat_revision(&id) > before);
    }

    #[test]
    fn reaction_bumps_only_that_chat() {
        let mut store = Store::default();
        let a = jid("a@s.whatsapp.net");
        let b = jid("b@s.whatsapp.net");
        store.add_local(&a, msg("m", "hi", 1, false));
        store.add_local(&b, msg("m", "hi", 1, false));
        let rev_a = store.chat_revision(&a);
        let rev_b = store.chat_revision(&b);
        assert!(store.apply_reaction(&a, &mid("m"), &Reactor::Me, "👍"));
        assert!(store.chat_revision(&a) > rev_a);
        assert_eq!(store.chat_revision(&b), rev_b);
    }

    #[test]
    fn reset_empties_but_revisions_keep_climbing() {
        let mut store = Store::default();
        let chat = Jid::new("a@s.whatsapp.net");
        store.add_live(wa_msg(chat.as_str(), "1", "x", 10, false), false);
        let (any, rev) = (store.revision(), store.chat_revision(&chat));
        store.reset();
        assert!(store.get(&chat).is_none());
        assert!(store.revision() > any);
        assert!(store.chat_revision(&chat) > rev);
    }


    #[test]
    fn deleting_or_editing_bumps_only_that_chat() {
        let mut store = Store::default();
        let (a, b) = (Jid::new("a@s.whatsapp.net"), Jid::new("b@s.whatsapp.net"));
        store.add_live(wa_msg(a.as_str(), "1", "x", 10, false), false);
        store.add_live(wa_msg(b.as_str(), "2", "y", 20, false), false);
        let (ra, rb) = (store.chat_revision(&a), store.chat_revision(&b));
        assert!(store.mark_deleted(&a, &MessageId::new("1")).is_some());
        assert!(store.chat_revision(&a) > ra);
        assert_eq!(store.chat_revision(&b), rb);
        let rb = store.chat_revision(&b);
        assert!(store.edit_message(&b, &MessageId::new("2"), "z".into()));
        assert!(store.chat_revision(&b) > rb);
    }

    fn seed_group_member(store: &mut Store, group: &str, sender: &str, name: &str, ts: i64) {
        store.ensure_chat(&jid(group));
        store.set_names(NameKind::Saved, vec![(jid(sender), name.into())]);
        let mut m = wa_msg(group, &format!("m{ts}"), "hi", ts, false);
        m.sender_jid = Some(jid(sender));
        store.add_live(m, true);
    }

    #[test]
    fn encode_mentions_name_match_and_case() {
        let mut store = Store::default();
        let group = "120@g.us";
        seed_group_member(&mut store, group, "15551110001@s.whatsapp.net", "Asha", 1);
        let chat = store.get(&jid(group)).unwrap().clone();
        let (text, mentions) = store.encode_mentions(&chat, "hey @asha!", &[]);
        assert_eq!(text, "hey @15551110001!");
        assert_eq!(mentions, vec![jid("15551110001@s.whatsapp.net")]);
    }

    #[test]
    fn encode_mentions_longest_name_wins() {
        let mut store = Store::default();
        let group = "120@g.us";
        seed_group_member(&mut store, group, "1@s.whatsapp.net", "Ann", 1);
        seed_group_member(&mut store, group, "2@s.whatsapp.net", "Anna", 2);
        let chat = store.get(&jid(group)).unwrap().clone();
        let (text, mentions) = store.encode_mentions(&chat, "@Anna hi", &[]);
        assert_eq!(text, "@2 hi");
        assert_eq!(mentions, vec![jid("2@s.whatsapp.net")]);
    }

    #[test]
    fn encode_mentions_digits_phone() {
        let mut store = Store::default();
        let group = "120@g.us";
        seed_group_member(&mut store, group, "15551112222@s.whatsapp.net", "Bob", 1);
        let chat = store.get(&jid(group)).unwrap().clone();
        let (text, mentions) = store.encode_mentions(&chat, "ping @15551112222", &[]);
        assert_eq!(text, "ping @15551112222");
        assert_eq!(mentions, vec![jid("15551112222@s.whatsapp.net")]);
    }

    #[test]
    fn encode_mentions_prefers_lid_in_groups() {
        let mut store = Store::default();
        let group = "120@g.us";
        let pn = jid("15551113333@s.whatsapp.net");
        let lid = jid("999888777@lid");
        store.add_aliases(vec![(lid.clone(), pn.clone())]);
        seed_group_member(&mut store, group, pn.as_str(), "Cara", 1);
        let chat = store.get(&jid(group)).unwrap().clone();
        let (text, mentions) = store.encode_mentions(&chat, "@Cara", &[]);
        assert_eq!(text, "@999888777");
        assert_eq!(mentions, vec![lid]);
    }

    #[test]
    fn encode_mentions_one_to_one_untouched() {
        let mut store = Store::default();
        let chat_id = "15551110001@s.whatsapp.net";
        store.set_names(NameKind::Saved, vec![(jid(chat_id), "Asha".into())]);
        store.ensure_chat(&jid(chat_id));
        let chat = store.get(&jid(chat_id)).unwrap().clone();
        let (text, mentions) = store.encode_mentions(&chat, "hey @Asha", &[]);
        assert_eq!(text, "hey @Asha");
        assert!(mentions.is_empty());
    }

    #[test]
    fn encode_mentions_excludes_self() {
        let mut store = Store::default();
        let group = "120@g.us";
        let me = jid("15550001111@s.whatsapp.net");
        store.set_me(vec![me.clone()]);
        store.set_profile("Me".into(), None);
        seed_group_member(&mut store, group, me.as_str(), "Me", 1);
        seed_group_member(&mut store, group, "15551114444@s.whatsapp.net", "Dee", 2);
        let chat = store.get(&jid(group)).unwrap().clone();
        let (text, mentions) = store.encode_mentions(&chat, "@Me @Dee", &[]);
        assert_eq!(text, "@Me @15551114444");
        assert_eq!(mentions, vec![jid("15551114444@s.whatsapp.net")]);
    }

    #[test]
    fn encode_mentions_explicit_skips_unknown_history() {
        let mut store = Store::default();
        let group = "120@g.us";
        store.ensure_chat(&jid(group));
        let friend = jid("15551115555@s.whatsapp.net");
        store.set_names(NameKind::Saved, vec![(friend.clone(), "Eve".into())]);
        let chat = store.get(&jid(group)).unwrap().clone();
        // Not in chat history: name match alone finds nothing.
        let (_, none) = store.encode_mentions(&chat, "@Eve", &[]);
        assert!(none.is_empty());
        // Explicit picker JID is enough.
        let (text, mentions) = store.encode_mentions(&chat, "@Eve", std::slice::from_ref(&friend));
        assert_eq!(text, "@15551115555");
        assert_eq!(mentions, vec![friend]);
    }

    #[test]
    fn has_unread_mention_last_unread_incoming() {
        let mut store = Store::default();
        let group = "120@g.us";
        let me = jid("15550001111@s.whatsapp.net");
        let other = jid("15551116666@s.whatsapp.net");
        store.set_me(vec![me.clone()]);
        store.ensure_chat(&jid(group));

        let mut older = wa_msg(group, "1", "@15550001111 hi", 1, false);
        older.sender_jid = Some(other.clone());
        older.mentions = vec![me.clone()];
        store.add_live(older, false);

        let mut newer = wa_msg(group, "2", "no mention", 2, false);
        newer.sender_jid = Some(other);
        store.add_live(newer, false);

        let chat = store.get_mut(&jid(group)).unwrap();
        chat.unread = 1;
        assert!(!store.has_unread_mention(store.get(&jid(group)).unwrap()));

        store.get_mut(&jid(group)).unwrap().unread = 2;
        assert!(store.has_unread_mention(store.get(&jid(group)).unwrap()));
    }

    #[test]
    fn mention_candidates_empty_for_one_to_one() {
        let mut store = Store::default();
        let chat = "15551110001@s.whatsapp.net";
        store.set_names(NameKind::Saved, vec![(jid(chat), "Asha".into())]);
        store.ensure_chat(&jid(chat));
        assert!(store.mention_candidates(&jid(chat), "").is_empty());
        assert!(store.mention_candidates(&jid(chat), "Asha").is_empty());
    }

    #[test]
    fn mention_candidates_excludes_me_and_filters() {
        let mut store = Store::default();
        let group = "120@g.us";
        let me = jid("15550001111@s.whatsapp.net");
        store.set_me(vec![me.clone()]);
        store.set_profile("Me".into(), None);
        store.ensure_chat(&jid(group));
        store.set_names(
            NameKind::Saved,
            vec![
                (me.clone(), "Me".into()),
                (jid("15551110001@s.whatsapp.net"), "Asha".into()),
                (jid("15551112222@s.whatsapp.net"), "Anna".into()),
            ],
        );
        let bobby_lid = jid("777888999@lid");
        store.set_names(NameKind::Push, vec![(bobby_lid.clone(), "Bobby".into())]);
        store.set_group_members(
            &jid(group),
            vec![
                (me.clone(), None),
                (jid("15551110001@s.whatsapp.net"), None),
                (jid("15551112222@s.whatsapp.net"), None),
                (bobby_lid.clone(), None),
            ],
        );

        let all = store.mention_candidates(&jid(group), "");
        assert_eq!(all.len(), 3);
        assert!(all.iter().all(|c| !store.is_me(&c.jid)));
        assert_eq!(all[0].name, "Anna");
        assert_eq!(all[1].name, "Asha");
        assert_eq!(all[2].name, "Bobby");
        // Push-only lid: name is the push name, so no `~` detail and no phone.
        assert_eq!(all[2].detail, String::new());

        let by_name = store.mention_candidates(&jid(group), "as");
        assert_eq!(by_name.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), vec!["Asha"]);

        let by_push = store.mention_candidates(&jid(group), "obb");
        assert_eq!(by_push.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), vec!["Bobby"]);

        let by_phone = store.mention_candidates(&jid(group), "511122");
        assert_eq!(by_phone.len(), 1);
        assert_eq!(by_phone[0].name, "Anna");
        assert_eq!(by_phone[0].detail, "+15551112222");
    }

    #[test]
    fn mention_candidates_prefix_before_substring_then_name() {
        let mut store = Store::default();
        let group = "120@g.us";
        store.ensure_chat(&jid(group));
        store.set_names(
            NameKind::Saved,
            vec![
                (jid("1@s.whatsapp.net"), "Annabel".into()),
                (jid("2@s.whatsapp.net"), "Diana".into()),
                (jid("3@s.whatsapp.net"), "Ann".into()),
            ],
        );
        store.set_group_members(
            &jid(group),
            vec![
                (jid("1@s.whatsapp.net"), None),
                (jid("2@s.whatsapp.net"), None),
                (jid("3@s.whatsapp.net"), None),
            ],
        );
        let names: Vec<_> = store
            .mention_candidates(&jid(group), "an")
            .into_iter()
            .map(|c| c.name)
            .collect();
        // Prefix: Ann, Annabel; substring: Diana. Then by name.
        assert_eq!(names, vec!["Ann", "Annabel", "Diana"]);
    }

    #[test]
    fn mention_candidates_dedupes_lid_and_phone_and_unions_history() {
        let mut store = Store::default();
        let group = "120@g.us";
        let pn = jid("15551113333@s.whatsapp.net");
        let lid = jid("999888777@lid");
        store.ensure_chat(&jid(group));
        store.set_names(NameKind::Saved, vec![(pn.clone(), "Cara".into())]);
        store.set_group_members(&jid(group), vec![(lid.clone(), Some(pn.clone()))]);
        // History also saw the phone JID.
        seed_group_member(&mut store, group, pn.as_str(), "Cara", 1);

        let cands = store.mention_candidates(&jid(group), "car");
        assert_eq!(cands.len(), 1);
        assert_eq!(cands[0].name, "Cara");
        assert_eq!(cands[0].detail, "+15551113333");
        // Prefer the cached member JID (lid).
        assert_eq!(cands[0].jid, lid);

        // Member only in history, not yet in GroupInfo cache.
        seed_group_member(&mut store, group, "15551114444@s.whatsapp.net", "Dee", 2);
        let names: Vec<_> = store
            .mention_candidates(&jid(group), "")
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert!(names.contains(&"Cara".to_string()));
        assert!(names.contains(&"Dee".to_string()));
    }

    #[test]
    fn mention_candidates_detail_push_when_no_phone() {
        let mut store = Store::default();
        let group = "120@g.us";
        let lid = jid("111222333@lid");
        store.ensure_chat(&jid(group));
        store.set_names(NameKind::Saved, vec![(lid.clone(), "Eve".into())]);
        store.set_names(NameKind::Push, vec![(lid.clone(), "Evie".into())]);
        store.set_group_members(&jid(group), vec![(lid.clone(), None)]);

        let cands = store.mention_candidates(&jid(group), "");
        assert_eq!(cands.len(), 1);
        assert_eq!(cands[0].name, "Eve");
        assert_eq!(cands[0].detail, "~Evie");
    }

    #[test]
    fn set_group_members_learns_aliases_and_bumps_revision() {
        let mut store = Store::default();
        let group = jid("120@g.us");
        store.ensure_chat(&group);
        let rev = store.chat_revision(&group);
        let lid = jid("999@lid");
        let pn = jid("15551119999@s.whatsapp.net");
        store.set_group_members(&group, vec![(lid.clone(), Some(pn.clone()))]);
        assert!(store.chat_revision(&group) > rev);
        assert_eq!(store.get(&group).unwrap().members, vec![lid.clone()]);
        assert_eq!(store.canonical(&lid), pn);
    }

}
