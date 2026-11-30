//! What crosses the channel between the UI and the WhatsApp thread:
//! [`WaEvent`]s come out of WhatsApp, [`WaCommand`]s go in. Plain data in our
//! own types, so the core can consume events and produce commands without
//! knowing about whatsapp-rust.

use std::path::PathBuf;
use std::time::Duration;

use super::ids::{Jid as AppJid, MessageId, Reactor};
use super::model::{Delivery, HistoryChat, Media, MediaKind, MediaSource, NameKind, WaMessage};

#[derive(Debug)]
pub enum WaEvent {
    /// A pairing QR payload to render, valid for `valid_for` before the
    /// next one replaces it (about 60 s for the first, 20 s after).
    Qr { code: String, valid_for: Duration },
    Paired,
    Connected,
    /// Our own JIDs (phone number, private id), to recognise ourselves.
    Me(Vec<AppJid>),
    /// Our own display name and profile picture.
    Profile { name: String, avatar: Option<PathBuf> },
    Disconnected,
    LoggedOut,
    Messages(Vec<WaMessage>),
    /// A chunk of the one-time history transfer after linking. `progress` is
    /// WhatsApp's 0-100 estimate, when the chunk carries one.
    History { chats: Vec<HistoryChat>, progress: Option<u32> },
    Names(NameKind, Vec<(AppJid, String)>),
    /// Private ids (`@lid`) and the phone-number JIDs they stand for.
    Aliases(Vec<(AppJid, AppJid)>),
    Receipt {
        chat: AppJid,
        ids: Vec<MessageId>,
        delivery: Delivery,
    },
    /// We read this chat on another device.
    ReadElsewhere { chat: AppJid },
    /// `sender` is composing (`typing`) or recording audio in `chat`.
    Typing {
        chat: AppJid,
        sender: AppJid,
        typing: bool,
        recording: bool,
    },
    /// A chat's profile picture was checked: `Some(path)` is the cached image,
    /// `None` means there's no picture (or it's hidden by privacy settings).
    Avatar { chat: AppJid, path: Option<PathBuf> },
    /// A requested media download finished (`path`) or failed (`None`).
    MediaDownloaded { chat: AppJid, id: MessageId, path: Option<PathBuf> },
    /// Result of a number lookup: the chat id if they use WhatsApp.
    NumberChecked { number: String, jid: Option<AppJid> },
    /// A group we just created.
    GroupCreated { jid: AppJid, subject: String },
    GroupInfo(GroupInfo),
    /// A group we left.
    GroupLeft { jid: AppJid },
    /// A short message for the user (errors, confirmations).
    Notice(String),
    /// The group invite link, fetched on request.
    InviteLink { link: String },
    /// A message was deleted for everyone.
    Deleted { chat: AppJid, id: MessageId },
    /// A message was edited by its sender.
    Edited { chat: AppJid, id: MessageId, text: String },
    /// "Delete for me" on another device: drop the message here too.
    Removed { chat: AppJid, id: MessageId },
    /// A chat was cleared (messages gone) or deleted on another device.
    ChatCleared { chat: AppJid, deleted: bool },
    /// `sender` reacted to `target` (empty `emoji`: reaction removed).
    Reaction { chat: AppJid, target: MessageId, sender: Reactor, emoji: String },
    Sent { chat: AppJid, local_id: MessageId, id: MessageId },
    SendFailed { chat: AppJid, local_id: MessageId, error: String },
}

#[derive(Debug, PartialEq)]
pub enum WaCommand {
    /// `mentions`: JIDs written in `text` as `@<user part>`, in the chat's addressing.
    Send { chat: AppJid, local_id: MessageId, text: String, quote: Option<QuoteTarget>, mentions: Vec<AppJid> },
    /// Send a GIF or sticker we already have (from any chat).
    SendSaved { chat: AppJid, local_id: MessageId, media: Media },
    /// Delete a message only on our devices (synced to the phone).
    DeleteForMe { chat: AppJid, id: MessageId, from_me: bool, sender_jid: Option<AppJid>, timestamp: i64 },
    /// Delete one of our messages for everyone.
    DeleteForEveryone { chat: AppJid, id: MessageId },
    /// Upload a file and send it as a photo, video or document.
    SendMedia {
        chat: AppJid,
        local_id: MessageId,
        path: PathBuf,
        caption: Option<String>,
        quote: Option<QuoteTarget>,
        /// People the caption mentions, as for [`WaCommand::Send`].
        mentions: Vec<AppJid>,
    },
    /// Is this phone number (digits only, with country code) on WhatsApp?
    CheckNumber(String),
    CreateGroup { subject: String, members: Vec<AppJid> },
    GroupInfo(AppJid),
    Group { jid: AppJid, action: GroupAction },
    /// React to a message (empty `emoji` removes our reaction).
    React { chat: AppJid, target: QuoteTarget, emoji: String },
    MarkRead { chat: AppJid, messages: Vec<(MessageId, Option<AppJid>)> },
    /// Fetch (or refresh) profile pictures for these chats.
    FetchAvatars(Vec<AppJid>),
    /// Unlink this computer from the WhatsApp account.
    Logout,
    /// Change our display name (what others see).
    SetPushName(String),
    /// Fetch and decrypt a media file into `dest`.
    Download { chat: AppJid, id: MessageId, kind: MediaKind, source: MediaSource, dest: PathBuf },
    /// Tell the chat we're composing (`true`) or paused (`false`).
    SetTyping { chat: AppJid, typing: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub enum GroupAction {
    Rename(String),
    Describe(String),
    Add(Vec<AppJid>),
    Remove(AppJid),
    Promote(AppJid),
    Demote(AppJid),
    InviteLink,
    Leave,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GroupMember {
    /// The member's JID as the group lists it (often a private id).
    pub jid: AppJid,
    pub phone: Option<AppJid>,
    pub admin: bool,
    pub creator: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GroupInfo {
    pub jid: AppJid,
    pub subject: String,
    pub description: Option<String>,
    pub members: Vec<GroupMember>,
    pub created: Option<u64>,
    /// Only admins can send messages.
    pub announce: bool,
    /// Whether we're an admin.
    pub me_admin: bool,
}

/// Identifies a message for replying or reacting to it.
#[derive(Clone, Debug, PartialEq)]
pub struct QuoteTarget {
    pub id: MessageId,
    pub from_me: bool,
    /// The author in group chats (`None` for our own messages).
    pub sender_jid: Option<AppJid>,
    pub text: String,
}
