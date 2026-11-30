//! The WhatsApp side of Celer.
//!
//! `whatsapp-rust` runs on Tokio, while GPUI has its own executor, so the
//! client lives on a dedicated thread with its own Tokio runtime. The UI talks
//! to it through two channels: [`WaCommand`]s go in, [`WaEvent`]s come out.
//! Everything crossing the boundary is plain owned data (strings, ints), so the
//! UI never touches protocol types.

mod events;
mod media;
mod parse;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use whatsapp_rust::async_channel::{self, Receiver, Sender};
use whatsapp_rust::prelude::*;
use whatsapp_rust::ChatStateType;

use crate::storage::paths;
use crate::domain::ids::{Jid as AppJid, MessageId, Reactor};

pub use crate::domain::model::{HistoryChat, NameKind, WaMessage};
pub use crate::domain::protocol::{GroupAction, GroupInfo, GroupMember, QuoteTarget, WaCommand, WaEvent};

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

/// PROTOTYPE support: a handle and event stream with no WhatsApp behind
/// them (commands go nowhere, no events arrive).
pub fn detached() -> (WaHandle, Receiver<WaEvent>) {
    let (commands, _) = async_channel::unbounded();
    let (_, events) = async_channel::unbounded();
    (WaHandle { commands }, events)
}

pub fn session_path() -> PathBuf {
    paths::data_dir().join("whatsapp.db")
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
            eprintln!("celer: could not open WhatsApp session store: {e}");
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
            async move { events::handle_event(&event, &client, &events).await }
        })
        .build()
        .await;
    let bot = match bot {
        Ok(bot) => bot,
        Err(e) => {
            eprintln!("celer: could not start WhatsApp client: {e}");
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
                        Some(q) => wa::Message::text_with_context(text, parse::quote_context(client, &jid, q)),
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
            let path = media::download(client, kind, source, dest).await;
            let _ = events.send(WaEvent::MediaDownloaded { chat, id, path }).await;
        }
        WaCommand::SendMedia { chat, local_id, path, caption, quote } => {
            let result = media::send_media(client, &chat, &path, caption, quote.as_ref()).await;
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
            if let Some(info) = events::group_info(client, &jid).await {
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
                        && let Some(info) = events::group_info(client, &jid).await
                    {
                        let _ = events.send(WaEvent::GroupInfo(info)).await;
                    }
                }
                Err(e) => notice(events, format!("That didn't work: {e}")).await,
            }
        }
        WaCommand::SendSaved { chat, local_id, media } => {
            let event = match media::send_saved(client, &chat, media).await {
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
            let key = parse::message_key(client, &jid, &target);
            match client.send_reaction(jid, key, &emoji).await {
                Ok(_) => {
                    let _ = events
                        .send(WaEvent::Reaction { chat, target: target.id, sender: Reactor::Me, emoji })
                        .await;
                }
                Err(e) => eprintln!("celer: reaction failed: {e}"),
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
                let path = media::fetch_avatar(client, &chat).await;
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
                    eprintln!("celer: mark as read failed: {e}");
                }
            }
        }
    }
}

async fn notice(events: &Sender<WaEvent>, text: String) {
    let _ = events.send(WaEvent::Notice(text)).await;
}
