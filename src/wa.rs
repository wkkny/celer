//! The WhatsApp side of WPUI.
//!
//! `whatsapp-rust` runs on Tokio, while GPUI has its own executor, so the
//! client lives on a dedicated thread with its own Tokio runtime. The UI talks
//! to it through two channels: [`WaCommand`]s go in, [`WaEvent`]s come out.
//! Everything crossing the boundary is plain owned data (strings, ints), so the
//! UI never touches protocol types.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use whatsapp_rust::async_channel::{self, Receiver, Sender};
use whatsapp_rust::prelude::*;
use whatsapp_rust::wacore::types::presence::{ChatPresence, ChatPresenceMedia, ReceiptType};
use whatsapp_rust::ChatStateType;
use whatsapp_rust::wacore_binary::JidExt;

use crate::data;
use crate::domain::ids::{Jid as AppJid, MessageId, Reactor};
use crate::domain::model::{Delivery, LinkPreview, Media, MediaKind, MediaSource, Quote, Reaction};

pub use crate::domain::model::{HistoryChat, NameKind, WaMessage};

#[derive(Debug)]
pub enum WaEvent {
    /// A pairing QR payload to render; refreshes every ~20-60 s until scanned.
    Qr(String),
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

#[derive(Debug)]
pub enum WaCommand {
    Send { chat: AppJid, local_id: MessageId, text: String, quote: Option<QuoteTarget> },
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

#[derive(Clone, Debug)]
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

#[derive(Clone, Debug)]
pub struct GroupMember {
    /// The member's JID as the group lists it (often a private id).
    pub jid: AppJid,
    pub phone: Option<AppJid>,
    pub admin: bool,
    pub creator: bool,
}

#[derive(Clone, Debug)]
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
#[derive(Clone, Debug)]
pub struct QuoteTarget {
    pub id: MessageId,
    pub from_me: bool,
    /// The author in group chats (`None` for our own messages).
    pub sender_jid: Option<AppJid>,
    pub text: String,
}

#[derive(Clone)]
pub struct WaHandle {
    commands: Sender<WaCommand>,
}

impl WaHandle {
    pub fn send(&self, command: WaCommand) {
        // Unbounded channel: this only fails if the WhatsApp thread is gone.
        let _ = self.commands.try_send(command);
    }
}

fn avatar_dir() -> PathBuf {
    let dir = data::data_dir().join("avatars");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn session_path() -> PathBuf {
    data::data_dir().join("whatsapp.db")
}

/// Starts the WhatsApp thread. Returns the command handle and the event stream.
pub fn start() -> (WaHandle, Receiver<WaEvent>) {
    let (event_tx, event_rx) = async_channel::unbounded();
    let (command_tx, command_rx) = async_channel::unbounded();

    std::thread::Builder::new()
        .name("whatsapp".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("tokio runtime");
            runtime.block_on(run(event_tx, command_rx));
        })
        .expect("spawn whatsapp thread");

    (WaHandle { commands: command_tx }, event_rx)
}

async fn run(events: Sender<WaEvent>, commands: Receiver<WaCommand>) {
    loop {
        let logged_out = run_session(events.clone(), commands.clone()).await;
        if !logged_out {
            return;
        }
        // Unlinked from the phone: wipe the dead session and offer a fresh QR.
        for suffix in ["", "-wal", "-shm"] {
            let mut path = session_path().into_os_string();
            path.push(suffix);
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Runs one linked-device session. Returns `true` if it ended by logout.
async fn run_session(events: Sender<WaEvent>, commands: Receiver<WaCommand>) -> bool {
    let path = session_path();
    let store = match SqliteStore::new(path.to_string_lossy().as_ref()).await {
        Ok(store) => store,
        Err(e) => {
            eprintln!("wpui: could not open WhatsApp session store: {e}");
            return false;
        }
    };

    let handler_events = events.clone();
    let logged_out = Arc::new(AtomicBool::new(false));
    let handler_logged_out = Arc::clone(&logged_out);
    use whatsapp_rust::wacore::store::device::{DevicePropsOverride, default_history_sync_config};
    let bot = Bot::builder()
        .with_backend(store)
        // Ask the phone to include contact names in the history transfer
        // (sent once, at link time). The library leaves this off by default.
        .with_device_props(DevicePropsOverride::new().with_history_sync_config(
            wa::device_props::HistorySyncConfig {
                support_inline_contacts: Some(true),
                ..default_history_sync_config()
            },
        ))
        .on_event(move |event, client| {
            let events = handler_events.clone();
            if matches!(*event, Event::LoggedOut(_)) {
                handler_logged_out.store(true, Ordering::SeqCst);
            }
            async move { handle_event(&event, &client, &events).await }
        })
        .build()
        .await;
    let bot = match bot {
        Ok(bot) => bot,
        Err(e) => {
            eprintln!("wpui: could not start WhatsApp client: {e}");
            return false;
        }
    };

    let mut handle = bot.spawn();
    let client = handle.client();

    let command_loop = async {
        while let Ok(command) = commands.recv().await {
            let client = Arc::clone(&client);
            let events = events.clone();
            tokio::spawn(async move { run_command(command, &client, &events).await });
        }
    };

    tokio::select! {
        _ = &mut handle => {}
        _ = command_loop => {
            // The UI dropped its handle: the app is quitting.
            handle.shutdown().await;
            return false;
        }
    }

    // Only wipe the session after an explicit logout from the phone, never
    // after some other fatal error.
    logged_out.load(Ordering::SeqCst)
}

async fn run_command(command: WaCommand, client: &Arc<Client>, events: &Sender<WaEvent>) {
    match command {
        WaCommand::Send { chat, local_id, text, quote } => {
            let result = match chat.as_str().parse::<Jid>() {
                Ok(jid) => {
                    let message = match &quote {
                        Some(q) => wa::Message::text_with_context(text, quote_context(client, &jid, q)),
                        None => wa::Message::text(text),
                    };
                    client.send_message(jid, message).await.map_err(|e| e.to_string())
                }
                Err(e) => Err(format!("invalid chat id: {e}")),
            };
            let event = match result {
                Ok(sent) => WaEvent::Sent { chat, local_id, id: MessageId::new(sent.message_id) },
                Err(error) => WaEvent::SendFailed { chat, local_id, error },
            };
            let _ = events.send(event).await;
        }
        WaCommand::Download { chat, id, kind, source, dest } => {
            let path = download(client, kind, source, dest).await;
            let _ = events.send(WaEvent::MediaDownloaded { chat, id, path }).await;
        }
        WaCommand::SendMedia { chat, local_id, path, caption, quote } => {
            let result = send_media(client, &chat, &path, caption, quote.as_ref()).await;
            let event = match result {
                Ok(id) => WaEvent::Sent { chat, local_id, id },
                Err(error) => WaEvent::SendFailed { chat, local_id, error },
            };
            let _ = events.send(event).await;
        }
        WaCommand::CheckNumber(number) => {
            let jid: Jid = match AppJid::from_phone(&number).as_str().parse() {
                Ok(jid) => jid,
                Err(_) => return,
            };
            let jid = match client.contacts().is_on_whatsapp(&[jid]).await {
                Ok(results) => results
                    .into_iter()
                    .find(|r| r.is_registered)
                    .map(|r| AppJid::new(r.pn_jid.unwrap_or(r.jid).to_non_ad_string())),
                Err(e) => {
                    notice(events, format!("Couldn't check that number: {e}")).await;
                    return;
                }
            };
            let _ = events.send(WaEvent::NumberChecked { number, jid }).await;
        }
        WaCommand::CreateGroup { subject, members } => {
            use whatsapp_rust::wacore::iq::groups::{GroupCreateOptions, GroupParticipantOptions};
            let participants = members
                .iter()
                .filter_map(|m| m.as_str().parse::<Jid>().ok())
                .map(GroupParticipantOptions::new)
                .collect();
            let options = GroupCreateOptions::builder().subject(subject.clone()).participants(participants).build();
            match client.groups().create_group(options).await {
                Ok(created) => {
                    let jid = AppJid::new(created.metadata.id.to_non_ad_string());
                    let _ = events.send(WaEvent::GroupCreated { jid, subject }).await;
                }
                Err(e) => notice(events, format!("Couldn't create the group: {e}")).await,
            }
        }
        WaCommand::GroupInfo(jid) => {
            if let Some(info) = group_info(client, &jid).await {
                let _ = events.send(WaEvent::GroupInfo(info)).await;
            } else {
                notice(events, "Couldn't load the group's details".into()).await;
            }
        }
        WaCommand::Group { jid, action } => {
            let Ok(group) = jid.as_str().parse::<Jid>() else { return };
            let groups = client.groups();
            let parse = |m: &AppJid| m.as_str().parse::<Jid>().map_err(|e| anyhow::anyhow!("{e}"));
            let result: anyhow::Result<Option<String>> = async {
                Ok(match &action {
                    GroupAction::Rename(subject) => {
                        use whatsapp_rust::wacore::iq::groups::GroupSubject;
                        groups.set_subject(group.clone(), GroupSubject::new(subject.clone())?).await?;
                        None
                    }
                    GroupAction::Describe(text) => {
                        use whatsapp_rust::PreviousDescription;
                        use whatsapp_rust::wacore::iq::groups::GroupDescription;
                        let description = (!text.trim().is_empty()).then(|| GroupDescription::new(text.clone())).transpose()?;
                        groups.set_description(group.clone(), description, PreviousDescription::Resolve).await?;
                        None
                    }
                    GroupAction::Add(members) => {
                        let jids = members.iter().map(parse).collect::<anyhow::Result<Vec<_>>>()?;
                        let results = groups.add_participants(group.clone(), &jids).await?;
                        let failed = results.iter().filter(|r| r.error.is_some()).count();
                        (failed > 0).then(|| format!("{failed} couldn't be added (they may need an invite link)"))
                    }
                    GroupAction::Remove(m) => {
                        groups.remove_participants(group.clone(), &[parse(m)?]).await?;
                        None
                    }
                    GroupAction::Promote(m) => {
                        groups.promote_participants(group.clone(), &[parse(m)?]).await?;
                        None
                    }
                    GroupAction::Demote(m) => {
                        groups.demote_participants(group.clone(), &[parse(m)?]).await?;
                        None
                    }
                    GroupAction::InviteLink => {
                        let link = groups.get_invite_link(group.clone(), false).await?;
                        let _ = events.send(WaEvent::InviteLink { link }).await;
                        None
                    }
                    GroupAction::Leave => {
                        groups.leave(group.clone()).await?;
                        let _ = events.send(WaEvent::GroupLeft { jid: jid.clone() }).await;
                        return Ok(None);
                    }
                })
            }
            .await;
            match result {
                Ok(message) => {
                    if let Some(message) = message {
                        notice(events, message).await;
                    }
                    if !matches!(action, GroupAction::Leave | GroupAction::InviteLink)
                        && let Some(info) = group_info(client, &jid).await
                    {
                        let _ = events.send(WaEvent::GroupInfo(info)).await;
                    }
                }
                Err(e) => notice(events, format!("That didn't work: {e}")).await,
            }
        }
        WaCommand::SendSaved { chat, local_id, media } => {
            let event = match send_saved(client, &chat, media).await {
                Ok(id) => WaEvent::Sent { chat, local_id, id },
                Err(error) => WaEvent::SendFailed { chat, local_id, error },
            };
            let _ = events.send(event).await;
        }
        WaCommand::DeleteForMe { chat, id, from_me, sender_jid, timestamp } => {
            let Ok(jid) = chat.as_str().parse::<Jid>() else { return };
            let participant = sender_jid.and_then(|s| s.as_str().parse::<Jid>().ok());
            if let Err(e) = client
                .chat_actions()
                .delete_message_for_me(&jid, participant.as_ref(), id.as_str(), from_me, true, Some(timestamp))
                .await
            {
                notice(events, format!("Deleted here, but couldn't sync to your phone: {e}")).await;
            }
        }
        WaCommand::DeleteForEveryone { chat, id } => {
            let Ok(jid) = chat.as_str().parse::<Jid>() else { return };
            match client
                .revoke_message(jid, id.as_str().to_string(), whatsapp_rust::send::RevokeType::Sender)
                .await
            {
                Ok(()) => {
                    let _ = events.send(WaEvent::Deleted { chat, id }).await;
                }
                Err(e) => notice(events, format!("Couldn't delete for everyone: {e}")).await,
            }
        }
        WaCommand::React { chat, target, emoji } => {
            let Ok(jid) = chat.as_str().parse::<Jid>() else { return };
            let key = message_key(client, &jid, &target);
            match client.send_reaction(jid, key, &emoji).await {
                Ok(_) => {
                    let _ = events
                        .send(WaEvent::Reaction { chat, target: target.id, sender: Reactor::Me, emoji })
                        .await;
                }
                Err(e) => eprintln!("wpui: reaction failed: {e}"),
            }
        }
        WaCommand::SetPushName(name) => match client.profile().set_push_name(&name).await {
            Ok(()) => {
                let _ = events.send(WaEvent::Profile { name, avatar: None }).await;
                notice(events, "Name updated".into()).await;
            }
            Err(e) => notice(events, format!("Couldn't change your name: {e}")).await,
        },
        WaCommand::Logout => {
            // Emits `LoggedOut` and disconnects; `run` then wipes the session
            // and starts over with a fresh QR code.
            client.logout().await;
        }
        WaCommand::FetchAvatars(chats) => {
            // One at a time with a short pause: a burst of hundreds of picture
            // queries is exactly the kind of traffic that gets accounts flagged.
            for chat in chats {
                let path = fetch_avatar(client, &chat).await;
                let _ = events.send(WaEvent::Avatar { chat, path }).await;
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
        }
        WaCommand::SetTyping { chat, typing } => {
            let Ok(jid) = chat.as_str().parse::<Jid>() else { return };
            let state = if typing { ChatStateType::Composing } else { ChatStateType::Paused };
            let _ = client.chatstate().send(&jid, state).await;
        }
        WaCommand::MarkRead { chat, messages } => {
            let Ok(chat_jid) = chat.as_str().parse::<Jid>() else { return };
            // Group receipts are per sender; DMs go in one batch.
            let mut by_sender: Vec<(Option<Jid>, Vec<MessageId>)> = Vec::new();
            for (id, sender) in messages {
                let sender = sender.and_then(|s| s.as_str().parse::<Jid>().ok());
                match by_sender.iter_mut().find(|(s, _)| *s == sender) {
                    Some((_, ids)) => ids.push(id),
                    None => by_sender.push((sender, vec![id])),
                }
            }
            for (sender, ids) in by_sender {
                let ids: Vec<&str> = ids.iter().map(MessageId::as_str).collect();
                if let Err(e) = client.mark_as_read(&chat_jid, sender.as_ref(), &ids).await {
                    eprintln!("wpui: mark as read failed: {e}");
                }
            }
        }
    }
}

async fn handle_event(event: &Event, client: &Arc<Client>, events: &Sender<WaEvent>) {
    let out = match event {
        Event::PairingQrCode(qr) => Some(WaEvent::Qr(qr.code.clone())),
        Event::PairSuccess(_) => Some(WaEvent::Paired),
        Event::Connected(_) => {
            spawn_group_names(Arc::clone(client), events.clone());
            let me = [client.pn(), client.lid()]
                .into_iter()
                .flatten()
                .map(|j| AppJid::new(j.to_non_ad_string()))
                .collect();
            let _ = events.send(WaEvent::Me(me)).await;
            spawn_profile(Arc::clone(client), events.clone());
            Some(WaEvent::Connected)
        }
        Event::Disconnected(_) => Some(WaEvent::Disconnected),
        Event::LoggedOut(_) => Some(WaEvent::LoggedOut),
        Event::Messages(_) => {
            let mut out = Vec::new();
            for m in event.messages() {
                if let Some(change) = live_protocol(client, &m.info, &m.message).await {
                    let _ = events.send(change).await;
                } else if let Some(reaction) = live_reaction(client, &m.info, &m.message).await {
                    let _ = events.send(reaction).await;
                } else if let Some(msg) = convert_live(client, &m.info, &m.message).await {
                    out.push(msg);
                }
            }
            (!out.is_empty()).then_some(WaEvent::Messages(out))
        }
        Event::Receipt(r) => {
            if !wanted_chat(&r.source.chat) {
                return;
            }
            let chat = chat_key(client, &r.source.chat).await;
            match r.r#type {
                ReceiptType::Delivered => Some(WaEvent::Receipt {
                    chat,
                    ids: r.message_ids.iter().cloned().map(MessageId::new).collect(),
                    delivery: Delivery::Delivered,
                }),
                ReceiptType::Read | ReceiptType::Played => Some(WaEvent::Receipt {
                    chat,
                    ids: r.message_ids.iter().cloned().map(MessageId::new).collect(),
                    delivery: Delivery::Read,
                }),
                ReceiptType::ReadSelf | ReceiptType::PlayedSelf => {
                    Some(WaEvent::ReadElsewhere { chat })
                }
                _ => None,
            }
        }
        Event::ChatPresence(p) => {
            if !wanted_chat(&p.source.chat) {
                return;
            }
            let typing = matches!(p.state, ChatPresence::Composing);
            Some(WaEvent::Typing {
                chat: chat_key(client, &p.source.chat).await,
                sender: chat_key(client, &p.source.sender).await,
                typing,
                recording: typing && matches!(p.media, ChatPresenceMedia::Audio),
            })
        }
        Event::ContactUpdate(c) => {
            let name = c
                .action
                .full_name
                .clone()
                .or_else(|| c.action.first_name.clone())
                .filter(|n| !n.is_empty());
            match name {
                Some(name) => Some(WaEvent::Names(
                    NameKind::Saved,
                    vec![(chat_key(client, &c.jid).await, name)],
                )),
                None => None,
            }
        }
        Event::PictureUpdate(p) => {
            let chat = chat_key(client, &p.jid).await;
            let path = fetch_avatar(client, &chat).await;
            Some(WaEvent::Avatar { chat, path })
        }
        Event::DeleteMessageForMeUpdate(d) => Some(WaEvent::Removed {
            chat: chat_key(client, &d.chat_jid).await,
            id: MessageId::new(d.message_id.clone()),
        }),
        Event::ClearChatUpdate(c) => Some(WaEvent::ChatCleared { chat: chat_key(client, &c.jid).await, deleted: false }),
        Event::DeleteChatUpdate(c) => Some(WaEvent::ChatCleared { chat: chat_key(client, &c.jid).await, deleted: true }),
        Event::PushNameUpdate(p) => {
            let names = vec![(AppJid::new(p.jid.to_non_ad_string()), p.new_push_name.clone())];
            debug_names("push-update", &names);
            Some(WaEvent::Names(NameKind::Push, names))
        }
        Event::HistorySync(lazy) => {
            let progress = lazy.progress();
            let chats = match lazy.get() {
                Some(history) => {
                    let aliases = history
                        .phone_number_to_lid_mappings
                        .iter()
                        .filter_map(|m| Some((AppJid::new(m.lid_jid.clone()?), AppJid::new(m.pn_jid.clone()?))))
                        .collect::<Vec<_>>();
                    if !aliases.is_empty() {
                        let _ = events.send(WaEvent::Aliases(aliases)).await;
                    }
                    let (saved, aliases) = inline_contacts(history);
                    if !aliases.is_empty() {
                        let _ = events.send(WaEvent::Aliases(aliases)).await;
                    }
                    if !saved.is_empty() {
                        let _ = events.send(WaEvent::Names(NameKind::Saved, saved)).await;
                    }
                    let usernames = history
                        .accounts
                        .iter()
                        .filter_map(|a| Some((AppJid::new(a.lid.clone()?), a.username.clone()?)))
                        .filter(|(_, u)| !u.is_empty())
                        .collect::<Vec<_>>();
                    debug_names("account-username", &usernames);
                    if !usernames.is_empty() {
                        let _ = events.send(WaEvent::Names(NameKind::Push, usernames)).await;
                    }
                    let (chats, push_names) = convert_history(client, history).await;
                    if !push_names.is_empty() {
                        let _ = events.send(WaEvent::Names(NameKind::Push, push_names)).await;
                    }
                    chats
                }
                None => Vec::new(),
            };
            // Sent even when empty: the onboarding screen uses it as a heartbeat.
            Some(WaEvent::History { chats, progress })
        }
        _ => None,
    };
    if let Some(out) = out {
        let _ = events.send(out).await;
    }
}

/// Downloads a chat's preview-size profile picture into the avatar cache.
/// The file name includes WhatsApp's picture id, so a changed picture gets a
/// new path (GPUI caches images by path).
async fn fetch_avatar(client: &Client, chat: &AppJid) -> Option<PathBuf> {
    let jid = chat.as_str().parse::<Jid>().ok()?;
    let picture = match client.contacts().get_profile_picture(&jid, true).await {
        Ok(Some(picture)) => picture,
        Ok(None) => return None,
        Err(e) => {
            eprintln!("wpui: profile picture for {chat} failed: {e}");
            return None;
        }
    };
    let stem: String = chat
        .as_str()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let path = avatar_dir().join(format!("{stem}-{}.jpg", picture.id));
    if path.exists() {
        return Some(path);
    }

    let url = picture.url.clone();
    let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, ureq::Error> {
        ureq::get(&url).call()?.body_mut().read_to_vec()
    })
    .await
    .ok()?;
    let bytes = match bytes {
        Ok(bytes) if !bytes.is_empty() => bytes,
        Ok(_) => return None,
        Err(e) => {
            eprintln!("wpui: downloading profile picture for {chat} failed: {e}");
            return None;
        }
    };

    // Drop older pictures of this chat, then write the new one atomically.
    if let Ok(entries) = std::fs::read_dir(avatar_dir()) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name.to_string_lossy().starts_with(&format!("{stem}-")) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, &bytes).ok()?;
    std::fs::rename(&tmp, &path).ok()?;
    Some(path)
}

/// (who, their name) pairs.
type NamePairs = Vec<(AppJid, String)>;
/// (private id, phone-number JID) pairs for the same person.
type AliasPairs = Vec<(AppJid, AppJid)>;

/// Address-book entries the phone sends with the history (when asked):
/// saved names, plus each contact's private id ↔ number pairing.
fn inline_contacts(history: &wa::HistorySync) -> (NamePairs, AliasPairs) {
    let mut names = Vec::new();
    let mut aliases = Vec::new();
    for c in &history.inline_contacts {
        if let (Some(lid), Some(pn)) = (&c.lid_jid, &c.pn_jid) {
            aliases.push((AppJid::new(lid.clone()), AppJid::new(pn.clone())));
        }
        let name = c.full_name.clone().or_else(|| c.first_name.clone()).filter(|n| !n.is_empty());
        if let (Some(who), Some(name)) = (c.pn_jid.clone().or_else(|| c.lid_jid.clone()), name) {
            names.push((AppJid::new(who), name));
        }
    }
    debug_names("inline-contact", &names);
    (names, aliases)
}

/// With `WPUI_DEBUG_NAMES=1`, records where each name came from in
/// `names-debug.tsv` next to the chat store, to trace missing names.
fn debug_names(source: &str, names: &[(AppJid, String)]) {
    use std::io::Write;
    if std::env::var_os("WPUI_DEBUG_NAMES").is_none() || names.is_empty() {
        return;
    }
    let path = data::data_dir().join("names-debug.tsv");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        for (who, name) in names {
            let _ = writeln!(f, "{source}\t{who}\t{name}");
        }
    }
}

/// Our own name and picture, for the sidebar footer.
fn spawn_profile(client: Arc<Client>, events: Sender<WaEvent>) {
    tokio::spawn(async move {
        let avatar = match client.pn() {
            Some(pn) => fetch_avatar(&client, &AppJid::new(pn.to_non_ad_string())).await,
            None => None,
        };
        let _ = events.send(WaEvent::Profile { name: client.push_name(), avatar }).await;
    });
}

fn spawn_group_names(client: Arc<Client>, events: Sender<WaEvent>) {
    tokio::spawn(async move {
        match client.groups().get_participating().await {
            Ok(groups) => {
                // Member lists pair each person's private id with their number,
                // which is how group senders get resolved to contact names.
                let aliases = groups
                    .values()
                    .flat_map(|g| &g.participants)
                    .filter_map(|p| {
                        let lid = p.lid.as_ref().or(p.jid.is_lid().then_some(&p.jid))?;
                        let pn = p.phone_number.as_ref().or(p.jid.is_pn().then_some(&p.jid))?;
                        Some((AppJid::new(lid.to_non_ad_string()), AppJid::new(pn.to_non_ad_string())))
                    })
                    .collect::<Vec<_>>();
                let _ = events.send(WaEvent::Aliases(aliases)).await;
                // Members' own display names (or usernames): the "~ name"
                // shown for people who aren't in your contacts.
                let member_names = groups
                    .values()
                    .flat_map(|g| &g.participants)
                    .filter_map(|p| {
                        let name = p
                            .details
                            .as_ref()
                            .and_then(|d| d.display_name.as_ref())
                            .or(p.username.as_ref())
                            .map(|n| n.to_string())
                            .filter(|n| !n.trim().is_empty())?;
                        let who = p.phone_number.as_ref().unwrap_or(&p.jid);
                        Some((AppJid::new(who.to_non_ad_string()), name))
                    })
                    .collect::<Vec<_>>();
                debug_names("group-member", &member_names);
                if !member_names.is_empty() {
                    let _ = events.send(WaEvent::Names(NameKind::Push, member_names)).await;
                }
                let names = groups
                    .into_values()
                    .filter(|g| !g.subject.is_empty())
                    .map(|g| (AppJid::new(g.id.to_non_ad_string()), g.subject))
                    .collect::<Vec<_>>();
                let _ = events.send(WaEvent::Names(NameKind::Saved, names)).await;
            }
            Err(e) => eprintln!("wpui: could not fetch groups: {e}"),
        }
    });
}

/// Skip status updates, newsletters and broadcast lists: WPUI shows chats only.
fn wanted_chat(jid: &Jid) -> bool {
    !(jid.is_status_broadcast() || jid.is_newsletter() || jid.is_broadcast_list())
}

/// One id per conversation. WhatsApp may address the same person by phone
/// number or by LID (a privacy id); map LIDs back to the phone number when the
/// client knows the mapping so a person doesn't show up as two chats.
async fn chat_key(client: &Client, jid: &Jid) -> AppJid {
    let jid = jid.to_non_ad();
    if jid.is_lid()
        && let Ok(Some(entry)) = client.get_lid_pn_entry(&jid).await
    {
        return AppJid::from_phone(&entry.phone_number);
    }
    AppJid::new(jid.to_string())
}

async fn chat_key_str(client: &Client, jid: &str) -> AppJid {
    match jid.parse::<Jid>() {
        Ok(jid) => chat_key(client, &jid).await,
        Err(_) => AppJid::new(jid),
    }
}

/// Turns a message into display text plus media details, or `None` for
/// things that aren't chat content (reactions, protocol messages, edits…).
/// Embedded thumbnails are written to disk here so the UI can show them.
fn extract(message: &wa::Message, chat: &AppJid, id: &MessageId) -> Option<(String, Option<Media>)> {
    let m = message.get_base_message();
    if let Some(text) = m.text_content().filter(|t| !t.is_empty()) {
        return Some((text.to_string(), None));
    }
    let base = |kind| Media {
        kind,
        mimetype: None,
        file_name: None,
        file_length: None,
        seconds: None,
        width: None,
        height: None,
        caption: None,
        latitude: None,
        longitude: None,
        thumbnail: None,
        file: None,
        source: None,
        unavailable: false,
    };
    let nonempty = |s: &Option<String>| s.clone().filter(|s| !s.is_empty());
    let thumb = |bytes: &Option<Vec<u8>>| bytes.as_deref().and_then(|b| save_thumbnail(chat, id.as_str(), b));

    let media = if let Some(img) = m.image_message.as_option() {
        Media {
            mimetype: img.mimetype.clone(),
            file_length: img.file_length,
            width: img.width,
            height: img.height,
            caption: nonempty(&img.caption),
            thumbnail: thumb(&img.jpeg_thumbnail),
            source: source(&img.direct_path, &img.media_key, &img.file_sha256, &img.file_enc_sha256, img.file_length),
            ..base(MediaKind::Image)
        }
    } else if let Some(vid) = m.video_message.as_option() {
        let kind = if vid.gif_playback == Some(true) { MediaKind::Gif } else { MediaKind::Video };
        Media {
            mimetype: vid.mimetype.clone(),
            file_length: vid.file_length,
            seconds: vid.seconds,
            width: vid.width,
            height: vid.height,
            caption: nonempty(&vid.caption),
            thumbnail: thumb(&vid.jpeg_thumbnail),
            source: source(&vid.direct_path, &vid.media_key, &vid.file_sha256, &vid.file_enc_sha256, vid.file_length),
            ..base(kind)
        }
    } else if let Some(sticker) = m.sticker_message.as_option() {
        Media {
            mimetype: sticker.mimetype.clone(),
            file_length: sticker.file_length,
            width: sticker.width,
            height: sticker.height,
            thumbnail: thumb(&sticker.png_thumbnail),
            source: source(
                &sticker.direct_path,
                &sticker.media_key,
                &sticker.file_sha256,
                &sticker.file_enc_sha256,
                sticker.file_length,
            ),
            ..base(MediaKind::Sticker)
        }
    } else if let Some(audio) = m.audio_message.as_option() {
        let kind = if audio.ptt == Some(true) { MediaKind::Voice } else { MediaKind::Audio };
        Media {
            mimetype: audio.mimetype.clone(),
            file_length: audio.file_length,
            seconds: audio.seconds,
            source: source(&audio.direct_path, &audio.media_key, &audio.file_sha256, &audio.file_enc_sha256, audio.file_length),
            ..base(kind)
        }
    } else if let Some(doc) = m.document_message.as_option() {
        Media {
            mimetype: doc.mimetype.clone(),
            file_name: nonempty(&doc.file_name).or_else(|| nonempty(&doc.title)),
            file_length: doc.file_length,
            caption: nonempty(&doc.caption),
            thumbnail: thumb(&doc.jpeg_thumbnail),
            source: source(&doc.direct_path, &doc.media_key, &doc.file_sha256, &doc.file_enc_sha256, doc.file_length),
            ..base(MediaKind::Document)
        }
    } else if let Some(loc) = m.location_message.as_option() {
        Media {
            file_name: nonempty(&loc.name).or_else(|| nonempty(&loc.address)),
            latitude: loc.degrees_latitude,
            longitude: loc.degrees_longitude,
            thumbnail: thumb(&loc.jpeg_thumbnail),
            ..base(MediaKind::Location)
        }
    } else {
        let contact = m.contact_message.as_option()?;
        let name = contact.display_name.clone().unwrap_or_else(|| "Contact".into());
        return Some((format!("Contact: {name}"), None));
    };

    let label = match media.kind {
        MediaKind::Image => "Photo".to_string(),
        MediaKind::Video => "Video".to_string(),
        MediaKind::Gif => "GIF".to_string(),
        MediaKind::Sticker => "Sticker".to_string(),
        MediaKind::Voice => "Voice message".to_string(),
        MediaKind::Audio => "Audio".to_string(),
        MediaKind::Document => media.file_name.clone().unwrap_or_else(|| "Document".into()),
        MediaKind::Location => media.file_name.clone().unwrap_or_else(|| "Location".into()),
    };
    let text = media.caption.clone().unwrap_or(label);
    Some((text, Some(media)))
}

async fn notice(events: &Sender<WaEvent>, text: String) {
    let _ = events.send(WaEvent::Notice(text)).await;
}

async fn group_info(client: &Client, jid: &AppJid) -> Option<GroupInfo> {
    let group = jid.as_str().parse::<Jid>().ok()?;
    let meta = client.groups().get_metadata(&group).await.ok()?;
    let me: Vec<AppJid> = [client.pn(), client.lid()]
        .into_iter()
        .flatten()
        .map(|j| AppJid::new(j.to_non_ad_string()))
        .collect();
    let creator = meta.creator.as_ref().map(|c| AppJid::new(c.to_non_ad_string()));
    let members: Vec<GroupMember> = meta
        .participants
        .iter()
        .map(|p| {
            let member_jid = AppJid::new(p.jid.to_non_ad_string());
            GroupMember {
                creator: creator.as_ref() == Some(&member_jid) || p.is_super_admin(),
                jid: member_jid,
                phone: p.phone_number.as_ref().map(|j| AppJid::new(j.to_non_ad_string())),
                admin: p.is_admin(),
            }
        })
        .collect();
    let me_admin = members
        .iter()
        .any(|m| m.admin && (me.contains(&m.jid) || m.phone.as_ref().is_some_and(|p| me.contains(p))));
    Some(GroupInfo {
        jid: jid.clone(),
        subject: meta.subject,
        description: meta.description,
        members,
        created: meta.creation_time,
        announce: meta.is_announcement,
        me_admin,
    })
}

/// A file ready to upload.
struct Prepared {
    kind: MediaKind,
    bytes: Vec<u8>,
    mimetype: String,
    file_name: String,
    width: Option<u32>,
    height: Option<u32>,
    thumbnail: Option<Vec<u8>>,
}

/// Reads a file and, for photos, re-encodes it the way WhatsApp expects:
/// JPEG, at most 1600px on the long side, plus a small inline preview.
fn prepare(path: &std::path::Path) -> Result<Prepared, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("can't read {}: {e}", path.display()))?;
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
    let mut kind = data::kind_for_path(path);
    let mut prepared = Prepared {
        kind,
        mimetype: data::mime_for_path(path),
        bytes,
        file_name,
        width: None,
        height: None,
        thumbnail: None,
    };
    if kind == MediaKind::Image {
        match image::load_from_memory(&prepared.bytes) {
            Ok(img) => {
                let img = if img.width().max(img.height()) > 1600 { img.resize(1600, 1600, image::imageops::FilterType::Lanczos3) } else { img };
                prepared.width = Some(img.width());
                prepared.height = Some(img.height());
                prepared.bytes = encode_jpeg(&img, 85)?;
                prepared.mimetype = "image/jpeg".into();
                prepared.thumbnail = encode_jpeg(&img.thumbnail(100, 100), 60).ok();
            }
            Err(_) => {
                // Not decodable as a photo: send the file as-is.
                kind = MediaKind::Document;
                prepared.kind = kind;
            }
        }
    }
    Ok(prepared)
}

fn encode_jpeg(img: &image::DynamicImage, quality: u8) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
    img.to_rgb8().write_with_encoder(encoder).map_err(|e| e.to_string())?;
    Ok(out)
}

async fn send_media(
    client: &Client,
    chat: &AppJid,
    path: &std::path::Path,
    caption: Option<String>,
    quote: Option<&QuoteTarget>,
) -> Result<MessageId, String> {
    use whatsapp_rust::upload::UploadOptions;
    use whatsapp_rust::wacore::download::MediaType;

    let jid = chat.as_str().parse::<Jid>().map_err(|e| format!("invalid chat id: {e}"))?;
    let path = path.to_path_buf();
    let p = tokio::task::spawn_blocking(move || prepare(&path))
        .await
        .map_err(|e| e.to_string())??;
    let media_type = match p.kind {
        MediaKind::Image => MediaType::Image,
        MediaKind::Video => MediaType::Video,
        _ => MediaType::Document,
    };
    let up = client
        .upload(p.bytes, media_type, UploadOptions::default())
        .await
        .map_err(|e| format!("upload failed: {e}"))?;
    let context = quote
        .map(|q| MessageField::some(quote_context(client, &jid, q)))
        .unwrap_or_default();
    let caption = caption.filter(|c| !c.trim().is_empty());

    let message = match p.kind {
        MediaKind::Image => wa::Message {
            image_message: MessageField::some(wa::message::ImageMessage {
                url: Some(up.url),
                direct_path: Some(up.direct_path),
                media_key: Some(up.media_key.to_vec()),
                file_enc_sha256: Some(up.file_enc_sha256.to_vec()),
                file_sha256: Some(up.file_sha256.to_vec()),
                file_length: Some(up.file_length),
                media_key_timestamp: Some(up.media_key_timestamp),
                mimetype: Some(p.mimetype),
                width: p.width,
                height: p.height,
                jpeg_thumbnail: p.thumbnail,
                caption,
                context_info: context,
                ..Default::default()
            }),
            ..Default::default()
        },
        MediaKind::Video => wa::Message {
            video_message: MessageField::some(wa::message::VideoMessage {
                url: Some(up.url),
                direct_path: Some(up.direct_path),
                media_key: Some(up.media_key.to_vec()),
                file_enc_sha256: Some(up.file_enc_sha256.to_vec()),
                file_sha256: Some(up.file_sha256.to_vec()),
                file_length: Some(up.file_length),
                media_key_timestamp: Some(up.media_key_timestamp),
                mimetype: Some(p.mimetype),
                caption,
                context_info: context,
                ..Default::default()
            }),
            ..Default::default()
        },
        _ => wa::Message {
            document_message: MessageField::some(wa::message::DocumentMessage {
                url: Some(up.url),
                direct_path: Some(up.direct_path),
                media_key: Some(up.media_key.to_vec()),
                file_enc_sha256: Some(up.file_enc_sha256.to_vec()),
                file_sha256: Some(up.file_sha256.to_vec()),
                file_length: Some(up.file_length),
                media_key_timestamp: Some(up.media_key_timestamp),
                mimetype: Some(p.mimetype),
                title: Some(p.file_name.clone()),
                file_name: Some(p.file_name),
                caption,
                context_info: context,
                ..Default::default()
            }),
            ..Default::default()
        },
    };
    client
        .send_message(jid, message)
        .await
        .map(|sent| MessageId::new(sent.message_id))
        .map_err(|e| e.to_string())
}

/// The preview the sender's app attached to a shared link, if any.
fn link_preview(message: &wa::Message, chat: &AppJid, id: &MessageId) -> Option<LinkPreview> {
    let ext = message.get_base_message().extended_text_message.as_option()?;
    let nonempty = |s: &Option<String>| s.clone().filter(|s| !s.trim().is_empty());
    let title = nonempty(&ext.title);
    let description = nonempty(&ext.description);
    let url = nonempty(&ext.matched_text)?;
    if title.is_none() && description.is_none() {
        return None;
    }
    let thumbnail = ext
        .jpeg_thumbnail
        .as_deref()
        .and_then(|bytes| save_thumbnail(chat, &format!("{id}-link"), bytes));
    Some(LinkPreview { url, title, description, thumbnail })
}

/// Sends a GIF or sticker from the library: re-uploads our copy when we have
/// one, otherwise forwards it by its existing CDN reference (like WhatsApp's
/// forward, no upload).
async fn send_saved(client: &Client, chat: &AppJid, media: Media) -> Result<MessageId, String> {
    use whatsapp_rust::upload::UploadOptions;
    use whatsapp_rust::wacore::download::MediaType;

    let jid = chat.as_str().parse::<Jid>().map_err(|e| format!("invalid chat id: {e}"))?;
    let is_sticker = media.kind == MediaKind::Sticker;
    let mut file = media.file.clone().filter(|f| f.exists());
    // Never forward a bare CDN reference: if it has expired, the recipient
    // gets a broken message. Fetch it first; if that fails, send nothing.
    if file.is_none() {
        let source = media.source.clone().ok_or("This one is no longer available")?;
        let ext = if is_sticker { "webp" } else { "mp4" };
        let hash: String = source.file_sha256.iter().take(12).map(|b| format!("{b:02x}")).collect();
        let dest = data::saved_media_dir().join(format!("{hash}.{ext}"));
        file = Some(
            download(client, media.kind, source, dest)
                .await
                .ok_or("That one has expired on WhatsApp's servers and can't be sent")?,
        );
    }
    // (url, direct_path, media_key, file_enc_sha256, file_sha256, file_length, key_timestamp)
    let reference = match file {
        Some(path) => {
            let bytes = tokio::fs::read(&path).await.map_err(|e| e.to_string())?;
            let kind = if is_sticker { MediaType::Sticker } else { MediaType::Video };
            let up = client.upload(bytes, kind, UploadOptions::default()).await.map_err(|e| format!("upload failed: {e}"))?;
            (
                Some(up.url),
                up.direct_path,
                up.media_key.to_vec(),
                up.file_enc_sha256.to_vec(),
                up.file_sha256.to_vec(),
                up.file_length,
                Some(up.media_key_timestamp),
            )
        }
        None => {
            let s = media.source.clone().ok_or("this one is no longer available")?;
            (None, s.direct_path, s.media_key, s.file_enc_sha256, s.file_sha256, s.file_length, None)
        }
    };
    let (url, direct_path, media_key, file_enc_sha256, file_sha256, file_length, key_ts) = reference;
    let thumbnail = match &media.thumbnail {
        Some(p) => tokio::fs::read(p).await.ok(),
        None => None,
    };
    let message = if is_sticker {
        wa::Message {
            sticker_message: MessageField::some(wa::message::StickerMessage {
                url,
                direct_path: Some(direct_path),
                media_key: Some(media_key),
                file_enc_sha256: Some(file_enc_sha256),
                file_sha256: Some(file_sha256),
                file_length: Some(file_length),
                media_key_timestamp: key_ts,
                mimetype: Some(media.mimetype.clone().unwrap_or_else(|| "image/webp".into())),
                width: media.width,
                height: media.height,
                png_thumbnail: thumbnail,
                ..Default::default()
            }),
            ..Default::default()
        }
    } else {
        wa::Message {
            video_message: MessageField::some(wa::message::VideoMessage {
                url,
                direct_path: Some(direct_path),
                media_key: Some(media_key),
                file_enc_sha256: Some(file_enc_sha256),
                file_sha256: Some(file_sha256),
                file_length: Some(file_length),
                media_key_timestamp: key_ts,
                mimetype: Some(media.mimetype.clone().unwrap_or_else(|| "video/mp4".into())),
                gif_playback: Some(true),
                seconds: media.seconds,
                width: media.width,
                height: media.height,
                jpeg_thumbnail: thumbnail,
                ..Default::default()
            }),
            ..Default::default()
        }
    };
    client
        .send_message(jid, message)
        .await
        .map(|s| MessageId::new(s.message_id))
        .map_err(|e| e.to_string())
}

/// Reply metadata of a message: which message it quotes, by whom, and a
/// one-line rendering of the quoted content.
fn quote_of(message: &wa::Message) -> Option<Quote> {
    let m = message.get_base_message();
    let context = m
        .extended_text_message
        .as_option()
        .and_then(|x| x.context_info.as_option())
        .or_else(|| m.image_message.as_option().and_then(|x| x.context_info.as_option()))
        .or_else(|| m.video_message.as_option().and_then(|x| x.context_info.as_option()))
        .or_else(|| m.audio_message.as_option().and_then(|x| x.context_info.as_option()))
        .or_else(|| m.document_message.as_option().and_then(|x| x.context_info.as_option()))
        .or_else(|| m.sticker_message.as_option().and_then(|x| x.context_info.as_option()))?;
    let id = MessageId::new(context.stanza_id.clone().filter(|id| !id.is_empty())?);
    let text = context
        .quoted_message
        .as_option()
        .map(quoted_label)
        .unwrap_or_else(|| "Message".into());
    Some(Quote { id, sender_jid: context.participant.clone().map(AppJid::new), text })
}

fn quoted_label(message: &wa::Message) -> String {
    let m = message.get_base_message();
    if let Some(text) = m.text_content().filter(|t| !t.is_empty()) {
        return text.to_string();
    }
    let caption = m.get_caption().filter(|c| !c.is_empty()).map(str::to_string);
    let label = if m.image_message.as_option().is_some() {
        "Photo"
    } else if m.video_message.as_option().is_some() {
        "Video"
    } else if m.sticker_message.as_option().is_some() {
        "Sticker"
    } else if m.audio_message.as_option().is_some() {
        "Voice message"
    } else if let Some(doc) = m.document_message.as_option() {
        return doc.file_name.clone().unwrap_or_else(|| "Document".into());
    } else if m.location_message.as_option().is_some() {
        "Location"
    } else {
        "Message"
    };
    caption.unwrap_or_else(|| label.to_string())
}

/// Our own JID as a group or chat knows us (private id in groups when we
/// have one, phone number otherwise).
fn own_jid(client: &Client, chat: &Jid) -> Option<String> {
    let own = if chat.is_group() { client.lid().or_else(|| client.pn()) } else { client.pn() };
    own.map(|j| j.to_non_ad_string())
}

fn quote_context(client: &Client, chat: &Jid, q: &QuoteTarget) -> wa::ContextInfo {
    let participant = if q.from_me {
        own_jid(client, chat)
    } else {
        q.sender_jid.as_ref().map(|j| j.as_str().to_string()).or_else(|| Some(chat.to_string()))
    };
    wa::ContextInfo {
        stanza_id: Some(q.id.as_str().to_string()),
        participant,
        quoted_message: MessageField::some(wa::Message::text(q.text.clone())),
        ..Default::default()
    }
}

fn message_key(client: &Client, chat: &Jid, target: &QuoteTarget) -> wa::MessageKey {
    let participant = chat.is_group().then(|| {
        if target.from_me {
            own_jid(client, chat)
        } else {
            target.sender_jid.as_ref().map(|j| j.as_str().to_string())
        }
    });
    wa::MessageKey {
        remote_jid: Some(chat.to_string()),
        from_me: Some(target.from_me),
        id: Some(target.id.as_str().to_string()),
        participant: participant.flatten(),
    }
}

/// Deletions and edits arrive as protocol messages pointing at the original.
async fn live_protocol(client: &Client, info: &MessageInfo, message: &wa::Message) -> Option<WaEvent> {
    use wa::message::protocol_message::Type;
    let p = message.get_base_message().protocol_message.as_option()?;
    let target = MessageId::new(p.key.as_option()?.id.clone()?);
    let src = &info.source;
    if !wanted_chat(&src.chat) {
        return None;
    }
    let chat = chat_key(client, &src.chat).await;
    match p.r#type {
        Some(Type::REVOKE) => Some(WaEvent::Deleted { chat, id: target }),
        Some(Type::MESSAGE_EDIT) => {
            let text = p.edited_message.as_option().map(quoted_label)?;
            Some(WaEvent::Edited { chat, id: target, text })
        }
        _ => None,
    }
}

/// A live reaction: someone (maybe us, from the phone) reacted to a message.
async fn live_reaction(client: &Client, info: &MessageInfo, message: &wa::Message) -> Option<WaEvent> {
    let r = message.get_base_message().reaction_message.as_option()?;
    let target = MessageId::new(r.key.as_option()?.id.clone()?);
    let src = &info.source;
    if !wanted_chat(&src.chat) {
        return None;
    }
    let sender = if src.is_from_me {
        Reactor::Me
    } else {
        Reactor::Member(AppJid::new(src.sender.to_non_ad_string()))
    };
    Some(WaEvent::Reaction {
        chat: chat_key(client, &src.chat).await,
        target,
        sender,
        emoji: r.text.clone().unwrap_or_default(),
    })
}

fn source(
    direct_path: &Option<String>,
    media_key: &Option<Vec<u8>>,
    file_sha256: &Option<Vec<u8>>,
    file_enc_sha256: &Option<Vec<u8>>,
    file_length: Option<u64>,
) -> Option<MediaSource> {
    Some(MediaSource {
        direct_path: direct_path.clone()?,
        media_key: media_key.clone()?,
        file_sha256: file_sha256.clone()?,
        file_enc_sha256: file_enc_sha256.clone()?,
        file_length: file_length.unwrap_or(0),
    })
}

/// Saves an embedded thumbnail as `media/thumbs/<chat>/<name>.jpg`.
fn save_thumbnail(chat: &AppJid, name: &str, bytes: &[u8]) -> Option<PathBuf> {
    if bytes.is_empty() {
        return None;
    }
    let path = data::media_dir("thumbs", chat).join(format!("{}.jpg", data::safe_name(name)));
    if !path.exists() {
        std::fs::write(&path, bytes).ok()?;
    }
    Some(path)
}

/// Downloads and decrypts one media file. At most a few run at once so a
/// freshly opened chat full of photos doesn't flood the connection.
async fn download(client: &Client, kind: MediaKind, source: MediaSource, dest: PathBuf) -> Option<PathBuf> {
    use whatsapp_rust::download::DownloadParams;
    use whatsapp_rust::wacore::download::MediaType;
    static LIMIT: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    let _permit = LIMIT.get_or_init(|| tokio::sync::Semaphore::new(4)).acquire().await.ok()?;

    if dest.exists() {
        return Some(dest);
    }
    let media_type = match kind {
        MediaKind::Image => MediaType::Image,
        MediaKind::Video | MediaKind::Gif => MediaType::Video,
        MediaKind::Voice | MediaKind::Audio => MediaType::Audio,
        MediaKind::Document => MediaType::Document,
        MediaKind::Sticker => MediaType::Sticker,
        MediaKind::Location => return None,
    };
    let params = DownloadParams::encrypted(
        source.direct_path,
        &source.media_key,
        &source.file_sha256,
        &source.file_enc_sha256,
        source.file_length,
        media_type,
    );
    match client.download(&params).await {
        Ok(bytes) => {
            let tmp = dest.with_extension("part");
            std::fs::write(&tmp, &bytes).ok()?;
            std::fs::rename(&tmp, &dest).ok()?;
            Some(dest)
        }
        Err(e) => {
            eprintln!("wpui: media download failed: {e}");
            None
        }
    }
}

async fn convert_live(client: &Client, info: &MessageInfo, message: &wa::Message) -> Option<WaMessage> {
    let src = &info.source;
    if !wanted_chat(&src.chat) {
        return None;
    }
    let chat = chat_key(client, &src.chat).await;
    let id = MessageId::new(info.id.clone());
    let (text, media) = extract(message, &chat, &id)?;
    // A sender known only by private id: find their number, either sent
    // alongside the message or from the client's own mapping table.
    let sender_alias = if src.is_group && src.sender.is_lid() {
        match src.sender_alt.as_ref().filter(|alt| alt.is_pn()) {
            Some(pn) => Some(AppJid::new(pn.to_non_ad_string())),
            None => client
                .get_lid_pn_entry(&src.sender.to_non_ad())
                .await
                .ok()
                .flatten()
                .map(|e| AppJid::from_phone(&e.phone_number)),
        }
        .map(|pn| (AppJid::new(src.sender.to_non_ad_string()), pn))
    } else {
        None
    };
    let from_me = src.is_from_me;
    let push_name = (!from_me && !info.push_name.is_empty()).then(|| info.push_name.clone());
    let link = link_preview(message, &chat, &id);
    Some(WaMessage {
        chat,
        id,
        from_me,
        text,
        timestamp: info.timestamp.timestamp(),
        delivery: if from_me { Delivery::Sent } else { Delivery::Read },
        sender_name: push_name,
        sender_jid: src.is_group.then(|| AppJid::new(src.sender.to_non_ad_string())),
        sender_alias,
        media,
        quote: quote_of(message),
        reactions: Vec::new(),
        link,
        deleted: false,
    })
}

async fn convert_history(
    client: &Client,
    history: &wa::HistorySync,
) -> (Vec<HistoryChat>, Vec<(AppJid, String)>) {
    use wa::web_message_info::Status;

    let mut chats = Vec::new();
    for conv in &history.conversations {
        let Ok(jid) = conv.id.parse::<Jid>() else { continue };
        if !wanted_chat(&jid) {
            continue;
        }
        let chat = match conv.pn_jid.as_deref() {
            Some(pn) if jid.is_lid() => chat_key_str(client, pn).await,
            _ => chat_key(client, &jid).await,
        };
        let is_group = jid.is_group();

        let mut messages = Vec::new();
        let mut late_reactions = Vec::new();
        let mut late_revokes: Vec<MessageId> = Vec::new();
        for item in &conv.messages {
            let Some(info) = item.message.as_option() else { continue };
            let Some(key) = info.key.as_option() else { continue };
            let Some(message) = info.message.as_option() else {
                // Deleted for everyone before linking: a stub with no body.
                if info.message_stub_type == Some(wa::web_message_info::StubType::REVOKE)
                    && let Some(id) = key.id.clone()
                {
                    let from_me = key.from_me.unwrap_or(false);
                    messages.push(WaMessage {
                        chat: chat.clone(),
                        id: MessageId::new(id),
                        from_me,
                        text: String::new(),
                        timestamp: info.message_timestamp.unwrap_or(0) as i64,
                        delivery: Delivery::Read,
                        sender_name: None,
                        sender_jid: if is_group && !from_me { key.participant.clone().map(AppJid::new) } else { None },
                        sender_alias: None,
                        media: None,
                        quote: None,
                        reactions: Vec::new(),
                        link: None,
                        deleted: true,
                    });
                }
                continue;
            };
            let Some(id) = key.id.clone().map(MessageId::new) else { continue };
            if let Some(p) = message.get_base_message().protocol_message.as_option() {
                use wa::message::protocol_message::Type;
                if let (Some(Type::REVOKE), Some(target)) = (p.r#type, p.key.as_option().and_then(|k| k.id.clone())) {
                    late_revokes.push(MessageId::new(target));
                }
                continue;
            }
            if let Some(r) = message.get_base_message().reaction_message.as_option() {
                if let Some(target) = r.key.as_option().and_then(|k| k.id.clone()) {
                    let sender = if key.from_me == Some(true) {
                        Some(Reactor::Me)
                    } else {
                        key.participant.clone().or_else(|| key.remote_jid.clone()).map(|jid| Reactor::Member(AppJid::new(jid)))
                    };
                    // A reaction with no known sender can't be shown or replaced; drop it.
                    if let Some(sender) = sender {
                        late_reactions.push((MessageId::new(target), sender, r.text.clone().unwrap_or_default()));
                    }
                }
                continue;
            }
            let Some((text, media)) = extract(message, &chat, &id) else { continue };
            let reactions = info
                .reactions
                .iter()
                .filter_map(|r| {
                    let emoji = r.text.clone().filter(|t| !t.is_empty())?;
                    let k = r.key.as_option()?;
                    let sender = if k.from_me == Some(true) {
                        Reactor::Me
                    } else {
                        Reactor::Member(AppJid::new(k.participant.clone().or_else(|| k.remote_jid.clone())?))
                    };
                    Some(Reaction { sender, emoji })
                })
                .collect();
            let from_me = key.from_me.unwrap_or(false);
            let delivery = if !from_me {
                Delivery::Read
            } else {
                match info.status {
                    Some(Status::READ) | Some(Status::PLAYED) => Delivery::Read,
                    Some(Status::DELIVERY_ACK) => Delivery::Delivered,
                    _ => Delivery::Sent,
                }
            };
            let sender_jid = if is_group && !from_me {
                key.participant.clone().or_else(|| info.participant.clone()).map(AppJid::new)
            } else {
                None
            };
            let link = link_preview(message, &chat, &id);
            messages.push(WaMessage {
                chat: chat.clone(),
                id,
                from_me,
                text,
                timestamp: info.message_timestamp.unwrap_or(0) as i64,
                delivery,
                sender_name: info.push_name.clone().filter(|n| !from_me && !n.is_empty()),
                sender_jid,
                sender_alias: None,
                media,
                quote: quote_of(message),
                reactions,
                link,
                deleted: false,
            });
        }
        // Messages deleted for everyone: keep a placeholder, drop the content.
        for target in late_revokes {
            if let Some(m) = messages.iter_mut().find(|m| m.id == target) {
                m.deleted = true;
            }
        }
        // Reactions sent as their own messages apply to earlier ones.
        for (target, sender, emoji) in late_reactions {
            if let Some(m) = messages.iter_mut().find(|m| m.id == target) {
                m.reactions.retain(|r| r.sender != sender);
                if !emoji.is_empty() {
                    m.reactions.push(Reaction { sender, emoji });
                }
            }
        }

        let name = conv
            .name
            .clone()
            .or_else(|| conv.display_name.clone())
            .filter(|n| !n.is_empty());
        chats.push(HistoryChat {
            chat,
            name,
            unread: conv.unread_count.unwrap_or(0) as usize,
            messages,
        });
    }

    let mut push_names = Vec::new();
    for p in &history.pushnames {
        if let (Some(id), Some(name)) = (&p.id, &p.pushname)
            && !name.is_empty()
        {
            // Keep the raw id: the store maps private ids to numbers itself,
            // including mappings that arrive later than this name.
            push_names.push((AppJid::new(id.clone()), name.clone()));
        }
    }
    debug_names("pushname", &push_names);
    let conv_names: Vec<_> = chats
        .iter()
        .filter_map(|c| Some((c.chat.clone(), c.name.clone()?)))
        .collect();
    debug_names("conversation", &conv_names);
    (chats, push_names)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extract_ok(message: &wa::Message) -> (String, Option<Media>) {
        // No thumbnails: extract must not touch the real media dir.
        extract(message, &AppJid::new("test-chat@s.whatsapp.net"), &MessageId::new("mid")).expect("extract")
    }

    #[test]
    fn extract_plain_and_extended_text() {
        let plain = wa::Message::text("hello");
        assert_eq!(extract_ok(&plain).0, "hello");
        assert!(extract_ok(&plain).1.is_none());

        let ext = wa::Message {
            extended_text_message: MessageField::some(wa::message::ExtendedTextMessage {
                text: Some("extended".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(extract_ok(&ext).0, "extended");
    }

    #[test]
    fn extract_image_video_gif() {
        let img = wa::Message {
            image_message: MessageField::some(wa::message::ImageMessage {
                mimetype: Some("image/jpeg".into()),
                caption: Some("shot".into()),
                width: Some(100),
                height: Some(80),
                file_length: Some(9),
                direct_path: Some("/v/t".into()),
                media_key: Some(vec![1]),
                file_sha256: Some(vec![2]),
                file_enc_sha256: Some(vec![3]),
                ..Default::default()
            }),
            ..Default::default()
        };
        let (text, media) = extract_ok(&img);
        assert_eq!(text, "shot");
        let media = media.unwrap();
        assert_eq!(media.kind, MediaKind::Image);
        assert_eq!(media.width, Some(100));
        assert!(media.source.is_some());
        assert!(media.thumbnail.is_none());

        let no_caption = wa::Message {
            image_message: MessageField::some(wa::message::ImageMessage {
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(extract_ok(&no_caption).0, "Photo");

        let vid = wa::Message {
            video_message: MessageField::some(wa::message::VideoMessage {
                seconds: Some(12),
                ..Default::default()
            }),
            ..Default::default()
        };
        let (text, media) = extract_ok(&vid);
        assert_eq!(text, "Video");
        assert_eq!(media.unwrap().kind, MediaKind::Video);

        let gif = wa::Message {
            video_message: MessageField::some(wa::message::VideoMessage {
                gif_playback: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(extract_ok(&gif).1.unwrap().kind, MediaKind::Gif);
        assert_eq!(extract_ok(&gif).0, "GIF");
    }

    #[test]
    fn extract_sticker_audio_document_location_contact() {
        let sticker = wa::Message {
            sticker_message: MessageField::some(wa::message::StickerMessage {
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(extract_ok(&sticker).0, "Sticker");
        assert_eq!(extract_ok(&sticker).1.unwrap().kind, MediaKind::Sticker);

        let voice = wa::Message {
            audio_message: MessageField::some(wa::message::AudioMessage {
                ptt: Some(true),
                seconds: Some(3),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(extract_ok(&voice).0, "Voice message");
        assert_eq!(extract_ok(&voice).1.unwrap().kind, MediaKind::Voice);

        let audio = wa::Message {
            audio_message: MessageField::some(wa::message::AudioMessage {
                ptt: Some(false),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(extract_ok(&audio).0, "Audio");
        assert_eq!(extract_ok(&audio).1.unwrap().kind, MediaKind::Audio);

        let doc = wa::Message {
            document_message: MessageField::some(wa::message::DocumentMessage {
                file_name: Some("notes.pdf".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(extract_ok(&doc).0, "notes.pdf");
        assert_eq!(extract_ok(&doc).1.unwrap().kind, MediaKind::Document);

        let loc = wa::Message {
            location_message: MessageField::some(wa::message::LocationMessage {
                name: Some("Park".into()),
                degrees_latitude: Some(1.5),
                degrees_longitude: Some(2.5),
                ..Default::default()
            }),
            ..Default::default()
        };
        let (text, media) = extract_ok(&loc);
        assert_eq!(text, "Park");
        let media = media.unwrap();
        assert_eq!(media.kind, MediaKind::Location);
        assert_eq!(media.latitude, Some(1.5));
        assert_eq!(media.longitude, Some(2.5));

        let contact = wa::Message {
            contact_message: MessageField::some(wa::message::ContactMessage {
                display_name: Some("Ada".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let (text, media) = extract_ok(&contact);
        assert_eq!(text, "Contact: Ada");
        assert!(media.is_none());
    }

    #[test]
    fn extract_skips_protocol_and_reaction() {
        use wa::message::protocol_message::Type;
        let proto = wa::Message {
            protocol_message: MessageField::some(wa::message::ProtocolMessage {
                r#type: Some(Type::REVOKE),
                key: MessageField::some(wa::MessageKey {
                    id: Some("gone".into()),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(extract(&proto, &AppJid::new("c"), &MessageId::new("id")).is_none());

        let reaction = wa::Message {
            reaction_message: MessageField::some(wa::message::ReactionMessage {
                text: Some("👍".into()),
                key: MessageField::some(wa::MessageKey {
                    id: Some("target".into()),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(extract(&reaction, &AppJid::new("c"), &MessageId::new("id")).is_none());
    }

    #[test]
    fn quoted_label_for_text_and_media() {
        assert_eq!(quoted_label(&wa::Message::text("quote me")), "quote me");

        let img = wa::Message {
            image_message: MessageField::some(wa::message::ImageMessage {
                caption: Some("cap".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(quoted_label(&img), "cap");

        let img_bare = wa::Message {
            image_message: MessageField::some(wa::message::ImageMessage {
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(quoted_label(&img_bare), "Photo");

        let doc = wa::Message {
            document_message: MessageField::some(wa::message::DocumentMessage {
                file_name: Some("a.pdf".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(quoted_label(&doc), "a.pdf");
    }

    #[test]
    fn quote_of_reads_context() {
        let msg = wa::Message {
            extended_text_message: MessageField::some(wa::message::ExtendedTextMessage {
                text: Some("reply".into()),
                context_info: MessageField::some(wa::ContextInfo {
                    stanza_id: Some("orig".into()),
                    participant: Some("1@s.whatsapp.net".into()),
                    quoted_message: MessageField::some(wa::Message::text("earlier")),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let q = quote_of(&msg).unwrap();
        assert_eq!(q.id, MessageId::new("orig"));
        assert_eq!(q.sender_jid, Some(AppJid::new("1@s.whatsapp.net")));
        assert_eq!(q.text, "earlier");
    }
}
