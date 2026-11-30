//! Typed identifiers. WhatsApp hands us strings; the edges (the WhatsApp
//! adapter, SQLite, tests) wrap them once, and from there the compiler keeps a
//! message id from being passed where a chat or person is expected.
//!
//! All of them serialize exactly as the plain strings they replace, so the
//! message JSON already stored in `chats.db` loads unchanged.

use std::fmt;

use serde::{Deserialize, Serialize};

const PHONE_SERVER: &str = "s.whatsapp.net";
const GROUP_SERVER: &str = "g.us";
const LID_SERVER: &str = "lid";

/// A WhatsApp address: a person (`123@s.whatsapp.net`, or a private
/// `…@lid` id), a group (`…@g.us`) or another chat kind. In WhatsApp a 1:1
/// chat's id *is* the person's address, so chats and people share this type.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Jid(String);

impl Jid {
    pub fn new(jid: impl Into<String>) -> Self {
        Self(jid.into())
    }

    /// A person's phone-number address: `15551234567` → `15551234567@s.whatsapp.net`.
    pub fn from_phone(number: &str) -> Self {
        Self(format!("{number}@{PHONE_SERVER}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The part before `@` (a phone number, group id or private id).
    pub fn user(&self) -> &str {
        self.0.split_once('@').map_or(&self.0, |(user, _)| user)
    }

    fn server(&self) -> Option<&str> {
        self.0.split_once('@').map(|(_, server)| server)
    }

    pub fn is_group(&self) -> bool {
        self.server() == Some(GROUP_SERVER)
    }

    /// A person addressed by phone number.
    pub fn is_phone(&self) -> bool {
        self.server() == Some(PHONE_SERVER)
    }

    /// A person addressed by WhatsApp's private per-user id.
    pub fn is_lid(&self) -> bool {
        self.server() == Some(LID_SERVER)
    }

    /// `+15551234567` for phone-number addresses.
    pub fn phone(&self) -> Option<String> {
        self.is_phone().then(|| format!("+{}", self.user()))
    }

    /// Without the device part: `123:7@s.whatsapp.net` → `123@s.whatsapp.net`.
    pub fn bare(&self) -> Jid {
        match self.0.split_once('@') {
            Some((user, server)) => Jid(format!("{}@{server}", user.split(':').next().unwrap_or(user))),
            None => self.clone(),
        }
    }
}

impl fmt::Display for Jid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A message's id within its chat (WhatsApp's id, or our `local-…` id until
/// the server accepts a message we sent).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MessageId(String);

impl MessageId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for MessageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Who reacted: us, or someone else. Stored as `"me"` or their JID, as before.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Reactor {
    Me,
    Member(Jid),
}

const ME: &str = "me";

impl From<String> for Reactor {
    fn from(s: String) -> Self {
        if s == ME { Reactor::Me } else { Reactor::Member(Jid(s)) }
    }
}

impl From<Reactor> for String {
    fn from(r: Reactor) -> Self {
        match r {
            Reactor::Me => ME.to_string(),
            Reactor::Member(jid) => jid.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jid_kinds() {
        let person = Jid::new("15551234567@s.whatsapp.net");
        assert!(person.is_phone() && !person.is_group() && !person.is_lid());
        assert_eq!(person.user(), "15551234567");
        assert_eq!(person.phone().as_deref(), Some("+15551234567"));
        assert_eq!(Jid::from_phone("15551234567"), person);

        let group = Jid::new("120363000@g.us");
        assert!(group.is_group() && group.phone().is_none());

        let lid = Jid::new("9876@lid");
        assert!(lid.is_lid() && lid.phone().is_none());

        // "@g.us" inside the user part must not count as a group.
        assert!(!Jid::new("x@g.us.example").is_group());
    }

    #[test]
    fn jid_bare_drops_device() {
        assert_eq!(Jid::new("123:7@s.whatsapp.net").bare(), Jid::new("123@s.whatsapp.net"));
        assert_eq!(Jid::new("123@s.whatsapp.net").bare(), Jid::new("123@s.whatsapp.net"));
        assert_eq!(Jid::new("status").bare(), Jid::new("status"));
    }

    #[test]
    fn ids_serialize_as_plain_strings() {
        assert_eq!(serde_json::to_string(&Jid::new("1@s.whatsapp.net")).unwrap(), r#""1@s.whatsapp.net""#);
        assert_eq!(serde_json::to_string(&MessageId::new("ABC")).unwrap(), r#""ABC""#);
        let back: MessageId = serde_json::from_str(r#""ABC""#).unwrap();
        assert_eq!(back, MessageId::new("ABC"));
    }

    #[test]
    fn reactor_round_trips_old_format() {
        assert_eq!(serde_json::to_string(&Reactor::Me).unwrap(), r#""me""#);
        let them = Reactor::Member(Jid::new("2@s.whatsapp.net"));
        assert_eq!(serde_json::to_string(&them).unwrap(), r#""2@s.whatsapp.net""#);
        assert_eq!(serde_json::from_str::<Reactor>(r#""me""#).unwrap(), Reactor::Me);
        assert_eq!(serde_json::from_str::<Reactor>(r#""2@s.whatsapp.net""#).unwrap(), them);
    }
}
