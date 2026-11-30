//! Translates `whatsapp-rust` events into [`WaEvent`]s and fetches group and profile metadata.

use std::sync::Arc;

use whatsapp_rust::async_channel::Sender;
use whatsapp_rust::prelude::*;
use whatsapp_rust::wacore::types::presence::{ChatPresence, ChatPresenceMedia, ReceiptType};
use whatsapp_rust::wacore_binary::JidExt;

use crate::storage::paths;
use crate::domain::ids::{Jid as AppJid, MessageId, Reactor};
use crate::domain::model::Delivery;

use super::{GroupInfo, GroupMember, NameKind, WaEvent, media, parse};

pub(super) async fn handle_event(event: &Event, client: &Arc<Client>, events: &Sender<WaEvent>) {
    let out = match event {
        Event::PairingQrCode(qr) => Some(WaEvent::Qr { code: qr.code.clone(), valid_for: qr.timeout }),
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
                } else if let Some(msg) = parse::convert_live(client, &m.info, &m.message).await {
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
            let path = media::fetch_avatar(client, &chat).await;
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
                    let (chats, push_names) = parse::convert_history(client, history).await;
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

/// With `CELER_DEBUG_NAMES=1`, records where each name came from in
/// `names-debug.tsv` next to the chat store, to trace missing names.
pub(super) fn debug_names(source: &str, names: &[(AppJid, String)]) {
    use std::io::Write;
    if std::env::var_os("CELER_DEBUG_NAMES").is_none() || names.is_empty() {
        return;
    }
    let path = paths::data_dir().join("names-debug.tsv");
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
            Some(pn) => media::fetch_avatar(&client, &AppJid::new(pn.to_non_ad_string())).await,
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
            Err(e) => eprintln!("celer: could not fetch groups: {e}"),
        }
    });
}

/// Skip status updates, newsletters and broadcast lists: Celer shows chats only.
pub(super) fn wanted_chat(jid: &Jid) -> bool {
    !(jid.is_status_broadcast() || jid.is_newsletter() || jid.is_broadcast_list())
}

/// One id per conversation. WhatsApp may address the same person by phone
/// number or by LID (a privacy id); map LIDs back to the phone number when the
/// client knows the mapping so a person doesn't show up as two chats.
pub(super) async fn chat_key(client: &Client, jid: &Jid) -> AppJid {
    let jid = jid.to_non_ad();
    if jid.is_lid()
        && let Ok(Some(entry)) = client.get_lid_pn_entry(&jid).await
    {
        return AppJid::from_phone(&entry.phone_number);
    }
    AppJid::new(jid.to_string())
}

pub(super) async fn chat_key_str(client: &Client, jid: &str) -> AppJid {
    match jid.parse::<Jid>() {
        Ok(jid) => chat_key(client, &jid).await,
        Err(_) => AppJid::new(jid),
    }
}

pub(super) async fn group_info(client: &Client, jid: &AppJid) -> Option<GroupInfo> {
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
            let text = p.edited_message.as_option().map(parse::quoted_label)?;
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
