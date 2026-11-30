//! Tests for `Session`: event rules, deadlines/ticking, downloads and
//! revision tracking.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::domain::model::{
    Delivery, HistoryChat, Media, MediaKind, MediaSource, NameKind, Reactor, WaMessage,
};
use crate::domain::protocol::{GroupInfo, GroupMember};

use super::*;

const NOW: i64 = 1_700_000_000;

fn jid(s: &str) -> Jid {
    Jid::new(s)
}

fn mid(s: &str) -> MessageId {
    MessageId::new(s)
}

fn prefs(enabled: bool, preview: bool, sound: bool) -> NotifyPrefs {
    NotifyPrefs { enabled, preview, sound }
}

fn ctx(selected: Option<&str>, focused: bool, now: i64) -> Ctx {
    Ctx {
        selected: selected.map(Jid::new),
        focused,
        now,
        at: Instant::now(),
    }
}

fn ctx_at(selected: Option<&str>, focused: bool, now: i64, at: Instant) -> Ctx {
    Ctx {
        selected: selected.map(Jid::new),
        focused,
        now,
        at,
    }
}

fn session(store: Store, link: Link) -> Session {
    Session::new(store, link, prefs(true, true, true))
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
        mimetype: Some("video/mp4".into()),
        file_name: Some("clip.mp4".into()),
        file_length: Some(12),
        seconds: Some(1),
        width: Some(10),
        height: Some(8),
        caption: None,
        latitude: None,
        longitude: None,
        thumbnail: None,
        file: None,
        source: Some(MediaSource {
            direct_path: "/v/t.mp4".into(),
            media_key: vec![1, 2],
            file_sha256: vec![3, 4],
            file_enc_sha256: vec![5, 6],
            file_length: 12,
        }),
        unavailable: false,
        waveform: None,
    }
}

fn ends_with_redraw(effects: &[Effect]) -> bool {
    matches!(effects.last(), Some(Effect::Redraw))
}

fn find_notify(effects: &[Effect]) -> Option<&Effect> {
    effects.iter().find(|e| matches!(e, Effect::Notify { .. }))
}

fn find_wa<F>(effects: &[Effect], mut pred: F) -> Option<&WaCommand>
where
    F: FnMut(&WaCommand) -> bool,
{
    effects.iter().find_map(|e| match e {
        Effect::Wa(cmd) if pred(cmd) => Some(cmd),
        _ => None,
    })
}

fn has_save(effects: &[Effect]) -> bool {
    effects.iter().any(|e| matches!(e, Effect::Save))
}

fn ensure_named(store: &mut Store, chat: &str, name: &str) {
    let id = jid(chat);
    store.set_names(NameKind::Saved, vec![(id.clone(), name.into())]);
    store.ensure_chat(&id);
}

// --- pairing / sync / deadlines ---

#[test]
fn next_deadline_none_when_idle() {
    let s = session(Store::default(), Link::Linked);
    assert_eq!(s.next_deadline(), None);
}

#[test]
fn paired_sets_syncing_connecting_and_deadline() {
    let at = Instant::now();
    let mut s = session(Store::default(), Link::Starting);
    let effects = s.apply(WaEvent::Paired, &ctx_at(None, false, NOW, at));

    match &s.link {
        Link::Syncing(p) => {
            assert_eq!(p.started, at);
            assert!(p.last_chunk.is_none());
            assert!(p.percent.is_none());
        }
        other => panic!("expected Syncing, got {other:?}"),
    }
    assert_eq!(s.connection, Connection::Connecting);
    assert_eq!(s.next_deadline(), Some(at + SYNC_NO_START));
    assert!(ends_with_redraw(&effects));
}

#[test]
fn history_progress_100_moves_to_linked() {
    let at = Instant::now();
    let mut s = session(
        Store::default(),
        Link::Syncing(SyncProgress {
            started: at,
            last_chunk: None,
            percent: None,
        }),
    );
    let effects = s.apply(
        WaEvent::History {
            chats: vec![],
            progress: Some(100),
        },
        &ctx_at(None, false, NOW, at),
    );

    assert_eq!(s.link, Link::Linked);
    assert_eq!(s.next_deadline(), None);
    assert!(has_save(&effects));
    assert!(ends_with_redraw(&effects));
}

#[test]
fn sync_leaves_after_sync_idle_via_tick() {
    let started = Instant::now();
    let chunk_at = started + Duration::from_secs(2);
    let chat = "1@s.whatsapp.net";
    let mut s = session(
        Store::default(),
        Link::Syncing(SyncProgress {
            started,
            last_chunk: None,
            percent: None,
        }),
    );
    s.connection = Connection::Online;

    let _ = s.apply(
        WaEvent::History {
            chats: vec![HistoryChat {
                chat: jid(chat),
                name: Some("Ada".into()),
                unread: 0,
                messages: vec![wa_msg(chat, "m1", "hi", NOW - 10, false)],
            }],
            progress: Some(40),
        },
        &ctx_at(None, false, NOW, chunk_at),
    );
    assert_eq!(s.next_deadline(), Some(chunk_at + SYNC_IDLE));

    // Just before the deadline: still syncing.
    let early = s.tick(&ctx_at(
        None,
        false,
        NOW,
        chunk_at + SYNC_IDLE - Duration::from_millis(1),
    ));
    assert!(matches!(s.link, Link::Syncing(_)));
    assert!(find_wa(&early, |c| matches!(c, WaCommand::FetchAvatars(_))).is_none());
    assert!(ends_with_redraw(&early));

    // At the deadline: leaves sync and asks for stale avatars since Online.
    let due = s.tick(&ctx_at(None, false, NOW, chunk_at + SYNC_IDLE));
    assert_eq!(s.link, Link::Linked);
    assert_eq!(s.next_deadline(), None);
    assert!(find_wa(&due, |c| matches!(c, WaCommand::FetchAvatars(_))).is_some());
    assert!(ends_with_redraw(&due));

    // Ticking again is harmless.
    let again = s.tick(&ctx_at(None, false, NOW, chunk_at + SYNC_IDLE + Duration::from_secs(5)));
    assert_eq!(s.link, Link::Linked);
    assert!(find_wa(&again, |c| matches!(c, WaCommand::FetchAvatars(_))).is_none());
    assert!(ends_with_redraw(&again));
}

#[test]
fn sync_leaves_after_no_start_via_tick() {
    let started = Instant::now();
    let mut s = session(
        Store::default(),
        Link::Syncing(SyncProgress {
            started,
            last_chunk: None,
            percent: None,
        }),
    );
    assert_eq!(s.next_deadline(), Some(started + SYNC_NO_START));

    let _ = s.tick(&ctx_at(
        None,
        false,
        NOW,
        started + SYNC_NO_START - Duration::from_millis(1),
    ));
    assert!(matches!(s.link, Link::Syncing(_)));

    let effects = s.tick(&ctx_at(None, false, NOW, started + SYNC_NO_START));
    assert_eq!(s.link, Link::Linked);
    assert_eq!(s.next_deadline(), None);
    assert!(ends_with_redraw(&effects));
}

#[test]
fn finish_sync_sets_linked() {
    let at = Instant::now();
    let mut s = session(
        Store::default(),
        Link::Syncing(SyncProgress {
            started: at,
            last_chunk: None,
            percent: None,
        }),
    );
    let effects = s.finish_sync(NOW);
    assert_eq!(s.link, Link::Linked);
    assert_eq!(s.next_deadline(), None);
    assert!(ends_with_redraw(&effects));
}

// --- logout ---

#[test]
fn logged_out_empties_store_clears_state_and_signed_out() {
    let chat = "1@s.whatsapp.net";
    let mut store = Store::default();
    ensure_named(&mut store, chat, "Ada");
    store.get_mut(&jid(chat)).unwrap().unread = 3;

    let mut s = session(store, Link::Linked);
    s.connection = Connection::Online;
    let at = Instant::now();
    let _ = s.apply(
        WaEvent::Typing {
            chat: jid(chat),
            sender: jid(chat),
            typing: true,
            recording: false,
        },
        &ctx_at(Some(chat), true, NOW, at),
    );
    assert!(s.next_deadline().is_some());
    assert!(s.begin_download(&jid(chat), &mid("m1")));
    let downloads_before = s.conversation_revision(&jid(chat)).downloads;

    let effects = s.apply(WaEvent::LoggedOut, &ctx_at(Some(chat), true, NOW, at));

    assert!(!s.store.has_chats());
    assert_eq!(s.link, Link::Starting);
    assert_eq!(s.connection, Connection::Connecting);
    assert_eq!(s.next_deadline(), None);
    assert!(!s.is_downloading(&jid(chat), &mid("m1")));
    assert!(s.downloading().is_empty());
    assert!(s.conversation_revision(&jid(chat)).downloads > downloads_before);
    assert!(effects.iter().any(|e| matches!(e, Effect::SignedOut)));
    assert!(!has_save(&effects));
    assert!(ends_with_redraw(&effects));
}

// --- messages / notify / mark-read ---

#[test]
fn open_chat_incoming_marks_read() {
    let chat = "1@s.whatsapp.net";
    let mut store = Store::default();
    store.ensure_chat(&jid(chat));
    let mut s = session(store, Link::Linked);
    let list_before = s.list_revision();
    let conv_before = s.conversation_revision(&jid(chat));

    let mut msg = wa_msg(chat, "m1", "hi", NOW - 5, false);
    msg.sender_jid = Some(jid(chat));

    let effects = s.apply(
        WaEvent::Messages(vec![msg]),
        &ctx(Some(chat), true, NOW),
    );

    let cmd = find_wa(&effects, |c| matches!(c, WaCommand::MarkRead { .. }))
        .expect("MarkRead");
    match cmd {
        WaCommand::MarkRead { chat: c, messages } => {
            assert_eq!(c, &jid(chat));
            assert_eq!(messages, &[(mid("m1"), Some(jid(chat)))]);
        }
        _ => unreachable!(),
    }
    assert!(find_notify(&effects).is_none());
    assert!(has_save(&effects));
    assert_ne!(s.list_revision(), list_before);
    assert_ne!(s.conversation_revision(&jid(chat)), conv_before);
    assert!(ends_with_redraw(&effects));
}

#[test]
fn closed_fresh_incoming_notifies() {
    let chat = "1@s.whatsapp.net";
    let other = "2@s.whatsapp.net";
    let mut store = Store::default();
    ensure_named(&mut store, chat, "Ada");
    ensure_named(&mut store, other, "Bob");
    let mut s = session(store, Link::Linked);
    let list_before = s.list_revision();
    let other_before = s.conversation_revision(&jid(other));

    let effects = s.apply(
        WaEvent::Messages(vec![wa_msg(chat, "m1", "hello\nworld", NOW - 5, false)]),
        &ctx(Some(other), true, NOW),
    );

    match find_notify(&effects).expect("Notify") {
        Effect::Notify { chat: c, title, body, sound } => {
            assert_eq!(c, &jid(chat));
            assert_eq!(title, "Ada");
            assert_eq!(body, "hello");
            assert!(*sound);
        }
        _ => unreachable!(),
    }
    assert!(find_wa(&effects, |c| matches!(c, WaCommand::MarkRead { .. })).is_none());
    assert_ne!(s.list_revision(), list_before);
    assert_eq!(s.conversation_revision(&jid(other)), other_before);
    assert!(ends_with_redraw(&effects));
}

#[test]
fn closed_stale_incoming_no_notify() {
    let chat = "1@s.whatsapp.net";
    let mut store = Store::default();
    store.ensure_chat(&jid(chat));
    let mut s = session(store, Link::Linked);

    let effects = s.apply(
        WaEvent::Messages(vec![wa_msg(chat, "m1", "old", NOW - 200, false)]),
        &ctx(None, false, NOW),
    );

    assert!(find_notify(&effects).is_none());
    assert!(has_save(&effects));
}

#[test]
fn duplicate_message_emits_no_notify_or_mark_read() {
    let chat = "1@s.whatsapp.net";
    let mut store = Store::default();
    ensure_named(&mut store, chat, "Ada");
    let msg = wa_msg(chat, "m1", "hi", NOW - 5, false);
    assert!(store.add_live(msg.clone(), false));
    let mut s = session(store, Link::Linked);
    // Seed badge so a no-op message does not look like a first-ever badge.
    let _ = s.badge();

    let effects = s.apply(WaEvent::Messages(vec![msg]), &ctx(None, false, NOW));

    assert!(find_notify(&effects).is_none());
    assert!(find_wa(&effects, |c| matches!(c, WaCommand::MarkRead { .. })).is_none());
}

#[test]
fn own_message_never_notifies() {
    let chat = "1@s.whatsapp.net";
    let mut store = Store::default();
    ensure_named(&mut store, chat, "Ada");
    let mut s = session(store, Link::Linked);

    let effects = s.apply(
        WaEvent::Messages(vec![wa_msg(chat, "m1", "from me", NOW - 5, true)]),
        &ctx(None, false, NOW),
    );

    assert!(find_notify(&effects).is_none());
}

#[test]
fn notify_skipped_when_prefs_disabled() {
    let chat = "1@s.whatsapp.net";
    let mut store = Store::default();
    ensure_named(&mut store, chat, "Ada");
    let mut s = Session::new(store, Link::Linked, prefs(false, true, true));

    let effects = s.apply(
        WaEvent::Messages(vec![wa_msg(chat, "m1", "hi", NOW - 5, false)]),
        &ctx(None, false, NOW),
    );

    assert!(find_notify(&effects).is_none());
}

#[test]
fn notify_without_preview_uses_placeholder() {
    let chat = "1@s.whatsapp.net";
    let mut store = Store::default();
    ensure_named(&mut store, chat, "Ada");
    let mut s = Session::new(store, Link::Linked, prefs(true, false, false));

    let effects = s.apply(
        WaEvent::Messages(vec![wa_msg(chat, "m1", "secret", NOW - 5, false)]),
        &ctx(None, false, NOW),
    );

    match find_notify(&effects).expect("Notify") {
        Effect::Notify { title, body, sound, .. } => {
            assert_eq!(title, "Ada");
            assert_eq!(body, "New message");
            assert!(!*sound);
        }
        _ => unreachable!(),
    }
}

#[test]
fn group_notify_prefixes_sender() {
    let group = "g@g.us";
    let sender = "2@s.whatsapp.net";
    let mut store = Store::default();
    ensure_named(&mut store, group, "Family");
    store.set_names(NameKind::Saved, vec![(jid(sender), "Bob".into())]);
    let mut s = session(store, Link::Linked);

    let mut msg = wa_msg(group, "m1", "hey", NOW - 5, false);
    msg.sender_jid = Some(jid(sender));
    msg.sender_name = Some("Bob".into());

    let effects = s.apply(WaEvent::Messages(vec![msg]), &ctx(None, false, NOW));

    match find_notify(&effects).expect("Notify") {
        Effect::Notify { title, body, .. } => {
            assert_eq!(title, "Family");
            assert_eq!(body, "Bob: hey");
        }
        _ => unreachable!(),
    }
}

#[test]
fn notify_renders_mention_names_and_title_when_us() {
    let group = "g@g.us";
    let sender = "2@s.whatsapp.net";
    let me = jid("15550001111@s.whatsapp.net");
    let mut store = Store::default();
    ensure_named(&mut store, group, "Family");
    store.set_me(vec![me.clone()]);
    store.set_profile("Kenny".into(), None);
    store.set_names(NameKind::Saved, vec![(jid(sender), "Bob".into())]);
    let mut s = session(store, Link::Linked);

    let mut msg = wa_msg(group, "m1", "hi @15550001111", NOW - 5, false);
    msg.sender_jid = Some(jid(sender));
    msg.sender_name = Some("Bob".into());
    msg.mentions = vec![me];

    let effects = s.apply(WaEvent::Messages(vec![msg]), &ctx(None, false, NOW));

    match find_notify(&effects).expect("Notify") {
        Effect::Notify { title, body, .. } => {
            assert_eq!(title, "Family · mentioned you");
            assert_eq!(body, "Bob: hi @Kenny");
        }
        _ => unreachable!(),
    }
}

#[test]
fn selected_unfocused_is_closed_for_notify() {
    let chat = "1@s.whatsapp.net";
    let mut store = Store::default();
    ensure_named(&mut store, chat, "Ada");
    let mut s = session(store, Link::Linked);
    let conv_before = s.conversation_revision(&jid(chat));

    let effects = s.apply(
        WaEvent::Messages(vec![wa_msg(chat, "m1", "hi", NOW - 5, false)]),
        &ctx(Some(chat), false, NOW),
    );

    assert!(find_notify(&effects).is_some());
    assert!(find_wa(&effects, |c| matches!(c, WaCommand::MarkRead { .. })).is_none());
    assert_ne!(s.conversation_revision(&jid(chat)), conv_before);
    assert!(ends_with_redraw(&effects));
}

// --- badge ---

#[test]
fn first_event_after_new_emits_badge() {
    let mut s = session(Store::default(), Link::Starting);
    let list_before = s.list_revision();
    let effects = s.apply(WaEvent::Disconnected, &ctx(None, false, NOW));
    assert!(effects.iter().any(|e| matches!(e, Effect::Badge(0))));
    assert_eq!(s.list_revision(), list_before);
    assert!(ends_with_redraw(&effects));
}

#[test]
fn badge_omitted_when_unread_unchanged() {
    let mut s = session(Store::default(), Link::Starting);
    let first = s.apply(WaEvent::Disconnected, &ctx(None, false, NOW));
    assert!(first.iter().any(|e| matches!(e, Effect::Badge(0))));

    let second = s.apply(WaEvent::Disconnected, &ctx(None, false, NOW));
    assert!(!second.iter().any(|e| matches!(e, Effect::Badge(_))));
}

// --- chat / group / invite / send-failed ---

#[test]
fn chat_cleared_deleted_selected_closes() {
    let chat = "1@s.whatsapp.net";
    let mut store = Store::default();
    store.ensure_chat(&jid(chat));
    let mut s = session(store, Link::Linked);
    let list_before = s.list_revision();
    let conv_before = s.conversation_revision(&jid(chat));

    let effects = s.apply(
        WaEvent::ChatCleared {
            chat: jid(chat),
            deleted: true,
        },
        &ctx(Some(chat), true, NOW),
    );

    assert!(effects.iter().any(|e| matches!(e, Effect::CloseChat)));
    assert!(has_save(&effects));
    assert_ne!(s.list_revision(), list_before);
    assert_ne!(s.conversation_revision(&jid(chat)), conv_before);
    assert!(ends_with_redraw(&effects));
}

#[test]
fn group_created_opens_then_notice() {
    let group = "g@g.us";
    let mut s = session(Store::default(), Link::Linked);
    let list_before = s.list_revision();
    let effects = s.apply(
        WaEvent::GroupCreated {
            jid: jid(group),
            subject: "Trip".into(),
        },
        &ctx(None, false, NOW),
    );

    let open = effects.iter().position(|e| matches!(e, Effect::OpenChat(j) if j == &jid(group)));
    let notice = effects
        .iter()
        .position(|e| matches!(e, Effect::Notice(t) if t == "Group created"));
    assert!(open.is_some() && notice.is_some());
    assert!(open.unwrap() < notice.unwrap());
    assert_ne!(s.list_revision(), list_before);
    assert!(ends_with_redraw(&effects));
}

#[test]
fn group_info_caches_members_and_aliases() {
    let group = "g@g.us";
    let lid = jid("111@lid");
    let pn = jid("15551110001@s.whatsapp.net");
    let mut s = session(Store::default(), Link::Linked);
    let info = GroupInfo {
        jid: jid(group),
        subject: "Trip".into(),
        description: None,
        members: vec![
            GroupMember {
                jid: lid.clone(),
                phone: Some(pn.clone()),
                admin: false,
                creator: false,
            },
            GroupMember {
                jid: jid("15550001111@s.whatsapp.net"),
                phone: None,
                admin: true,
                creator: true,
            },
        ],
        created: None,
        announce: false,
        me_admin: false,
    };

    let effects = s.apply(WaEvent::GroupInfo(info.clone()), &ctx(None, false, NOW));

    assert!(effects.iter().any(|e| matches!(e, Effect::GroupInfo(_))));
    assert!(effects.iter().any(|e| matches!(e, Effect::Save)));
    let chat = s.store.get(&jid(group)).expect("group chat");
    assert_eq!(chat.name.as_deref(), Some("Trip"));
    assert_eq!(chat.members, vec![lid.clone(), jid("15550001111@s.whatsapp.net")]);
    assert_eq!(s.store.canonical(&lid), pn);
    // Side panel still gets the full GroupInfo effect.
    match effects.iter().find(|e| matches!(e, Effect::GroupInfo(_))) {
        Some(Effect::GroupInfo(got)) => assert_eq!(got.members.len(), 2),
        _ => panic!("expected Effect::GroupInfo"),
    }
}

#[test]
fn group_left_emits_group_left_then_notice() {
    let group = "g@g.us";
    let mut s = session(Store::default(), Link::Linked);
    let effects = s.apply(
        WaEvent::GroupLeft { jid: jid(group) },
        &ctx(None, false, NOW),
    );

    let left = effects.iter().position(|e| matches!(e, Effect::GroupLeft(j) if j == &jid(group)));
    let notice = effects
        .iter()
        .position(|e| matches!(e, Effect::Notice(t) if t == "You left the group"));
    assert!(left.is_some() && notice.is_some());
    assert!(left.unwrap() < notice.unwrap());
}

#[test]
fn invite_link_copies_then_notice() {
    let mut s = session(Store::default(), Link::Linked);
    let list_before = s.list_revision();
    let effects = s.apply(
        WaEvent::InviteLink {
            link: "https://chat.whatsapp.com/abc".into(),
        },
        &ctx(None, false, NOW),
    );

    let copy = effects.iter().position(|e| {
        matches!(e, Effect::CopyToClipboard(l) if l == "https://chat.whatsapp.com/abc")
    });
    let notice = effects
        .iter()
        .position(|e| matches!(e, Effect::Notice(t) if t == "Invite link copied"));
    assert!(copy.is_some() && notice.is_some());
    assert!(copy.unwrap() < notice.unwrap());
    assert_eq!(s.list_revision(), list_before);
    assert!(ends_with_redraw(&effects));
}

#[test]
fn send_failed_notice_and_save() {
    let chat = "1@s.whatsapp.net";
    let mut store = Store::default();
    store.ensure_chat(&jid(chat));
    // Local pending message so fail_sent has something to mark.
    let local = wa_msg(chat, "local-1", "hi", NOW - 5, true);
    store.add_live(local, true);
    let mut s = session(store, Link::Linked);
    let list_before = s.list_revision();
    let conv_before = s.conversation_revision(&jid(chat));

    let effects = s.apply(
        WaEvent::SendFailed {
            chat: jid(chat),
            local_id: mid("local-1"),
            error: "timeout".into(),
        },
        &ctx(Some(chat), true, NOW),
    );

    assert!(effects
        .iter()
        .any(|e| matches!(e, Effect::Notice(t) if t == "Not sent: timeout")));
    assert!(has_save(&effects));
    assert_ne!(s.list_revision(), list_before);
    assert_ne!(s.conversation_revision(&jid(chat)), conv_before);
    assert!(ends_with_redraw(&effects));
}

// --- typing / tick ---

#[test]
fn typing_known_chat_sets_deadline() {
    let chat = "1@s.whatsapp.net";
    let sender = "2@s.whatsapp.net";
    let mut store = Store::default();
    store.ensure_chat(&jid(chat));
    let mut s = session(store, Link::Linked);
    let at = Instant::now();

    let effects = s.apply(
        WaEvent::Typing {
            chat: jid(chat),
            sender: jid(sender),
            typing: true,
            recording: false,
        },
        &ctx_at(Some(chat), true, NOW, at),
    );

    assert_eq!(s.next_deadline(), Some(at + TYPING_TTL));
    assert_eq!(s.store.get(&jid(chat)).unwrap().typing.len(), 1);
    assert!(ends_with_redraw(&effects));
}

#[test]
fn typing_stop_clears_deadline() {
    let chat = "1@s.whatsapp.net";
    let sender = "2@s.whatsapp.net";
    let mut store = Store::default();
    store.ensure_chat(&jid(chat));
    let mut s = session(store, Link::Linked);
    let at = Instant::now();

    let _ = s.apply(
        WaEvent::Typing {
            chat: jid(chat),
            sender: jid(sender),
            typing: true,
            recording: false,
        },
        &ctx_at(Some(chat), true, NOW, at),
    );
    assert_eq!(s.next_deadline(), Some(at + TYPING_TTL));

    let effects = s.apply(
        WaEvent::Typing {
            chat: jid(chat),
            sender: jid(sender),
            typing: false,
            recording: false,
        },
        &ctx_at(Some(chat), true, NOW, at + Duration::from_secs(2)),
    );

    assert_eq!(s.next_deadline(), None);
    assert!(s.store.get(&jid(chat)).unwrap().typing.is_empty());
    assert!(ends_with_redraw(&effects));
}

#[test]
fn typing_unknown_chat_sets_no_deadline() {
    let mut s = session(Store::default(), Link::Linked);
    let at = Instant::now();
    let effects = s.apply(
        WaEvent::Typing {
            chat: jid("missing@s.whatsapp.net"),
            sender: jid("2@s.whatsapp.net"),
            typing: true,
            recording: false,
        },
        &ctx_at(None, false, NOW, at),
    );

    assert_eq!(s.next_deadline(), None);
    assert!(ends_with_redraw(&effects));
}

#[test]
fn tick_expires_typing_at_deadline_not_before() {
    let chat = "1@s.whatsapp.net";
    let sender = "2@s.whatsapp.net";
    let mut store = Store::default();
    store.ensure_chat(&jid(chat));
    let mut s = session(store, Link::Linked);
    let t0 = Instant::now();

    let _ = s.apply(
        WaEvent::Typing {
            chat: jid(chat),
            sender: jid(sender),
            typing: true,
            recording: false,
        },
        &ctx_at(Some(chat), true, NOW, t0),
    );
    let conv_before_expire = s.conversation_revision(&jid(chat));

    // Just before deadline: indicator remains.
    let early = s.tick(&ctx_at(
        Some(chat),
        true,
        NOW,
        t0 + TYPING_TTL - Duration::from_millis(1),
    ));
    assert_eq!(s.store.get(&jid(chat)).unwrap().typing.len(), 1);
    assert_eq!(s.next_deadline(), Some(t0 + TYPING_TTL));
    assert!(ends_with_redraw(&early));

    // Exactly at deadline: indicator cleared and deadline gone.
    let due = s.tick(&ctx_at(Some(chat), true, NOW, t0 + TYPING_TTL));
    assert!(s.store.get(&jid(chat)).unwrap().typing.is_empty());
    assert_eq!(s.next_deadline(), None);
    assert_ne!(s.conversation_revision(&jid(chat)), conv_before_expire);
    assert!(ends_with_redraw(&due));
}

#[test]
fn newer_typing_event_pushes_deadline_back() {
    let chat = "1@s.whatsapp.net";
    let sender = "2@s.whatsapp.net";
    let mut store = Store::default();
    store.ensure_chat(&jid(chat));
    let mut s = session(store, Link::Linked);
    let t0 = Instant::now();
    let t1 = t0 + Duration::from_secs(5);

    let _ = s.apply(
        WaEvent::Typing {
            chat: jid(chat),
            sender: jid(sender),
            typing: true,
            recording: false,
        },
        &ctx_at(Some(chat), true, NOW, t0),
    );
    assert_eq!(s.next_deadline(), Some(t0 + TYPING_TTL));

    let _ = s.apply(
        WaEvent::Typing {
            chat: jid(chat),
            sender: jid(sender),
            typing: true,
            recording: false,
        },
        &ctx_at(Some(chat), true, NOW, t1),
    );
    assert_eq!(s.next_deadline(), Some(t1 + TYPING_TTL));

    // Old deadline passes: still typing.
    let _ = s.tick(&ctx_at(Some(chat), true, NOW, t0 + TYPING_TTL));
    assert_eq!(s.store.get(&jid(chat)).unwrap().typing.len(), 1);
    assert_eq!(s.next_deadline(), Some(t1 + TYPING_TTL));

    // New deadline arrives: expired.
    let _ = s.tick(&ctx_at(Some(chat), true, NOW, t1 + TYPING_TTL));
    assert!(s.store.get(&jid(chat)).unwrap().typing.is_empty());
    assert_eq!(s.next_deadline(), None);
}

#[test]
fn next_deadline_picks_earliest_of_typing_and_sync() {
    let chat = "1@s.whatsapp.net";
    let mut store = Store::default();
    store.ensure_chat(&jid(chat));
    let t0 = Instant::now();
    let mut s = session(
        store,
        Link::Syncing(SyncProgress {
            started: t0,
            last_chunk: None,
            percent: None,
        }),
    );
    let typing_at = t0 + Duration::from_secs(1);
    let _ = s.apply(
        WaEvent::Typing {
            chat: jid(chat),
            sender: jid(chat),
            typing: true,
            recording: false,
        },
        &ctx_at(None, false, NOW, typing_at),
    );
    // Typing (t0 + 16s) is earlier than sync no-start (t0 + 45s).
    assert_eq!(s.next_deadline(), Some(typing_at + TYPING_TTL));

    let _ = s.tick(&ctx_at(None, false, NOW, typing_at + TYPING_TTL));
    assert_eq!(s.next_deadline(), Some(t0 + SYNC_NO_START));
}

// --- media / downloads ---

#[test]
fn begin_download_dedups_and_cleared_by_media_downloaded() {
    let chat = "1@s.whatsapp.net";
    let mut store = Store::default();
    let mut msg = wa_msg(chat, "m1", "Photo", NOW - 5, false);
    msg.media = Some(media(MediaKind::Image));
    store.add_live(msg, false);
    let mut s = session(store, Link::Linked);

    let rev0 = s.conversation_revision(&jid(chat));
    assert!(!s.is_downloading(&jid(chat), &mid("m1")));

    // First begin_download succeeds and bumps downloads revision.
    assert!(s.begin_download(&jid(chat), &mid("m1")));
    assert!(s.is_downloading(&jid(chat), &mid("m1")));
    assert!(s.downloading().contains(&(jid(chat), mid("m1"))));
    let rev1 = s.conversation_revision(&jid(chat));
    assert!(rev1.downloads > rev0.downloads);
    assert_ne!(rev1, rev0);

    // Second begin_download returns false and does not bump again.
    assert!(!s.begin_download(&jid(chat), &mid("m1")));
    let rev2 = s.conversation_revision(&jid(chat));
    assert_eq!(rev2.downloads, rev1.downloads);

    // MediaDownloaded removes it and bumps downloads revision.
    let path = PathBuf::from("/tmp/celer-test-photo.jpg");
    let _ = s.apply(
        WaEvent::MediaDownloaded {
            chat: jid(chat),
            id: mid("m1"),
            path: Some(path),
        },
        &ctx(Some(chat), true, NOW),
    );
    assert!(!s.is_downloading(&jid(chat), &mid("m1")));
    assert!(s.downloading().is_empty());
    let rev3 = s.conversation_revision(&jid(chat));
    assert!(rev3.downloads > rev2.downloads);

    // MediaDownloaded for a message not in downloading does not bump downloads revision.
    let _ = s.apply(
        WaEvent::MediaDownloaded {
            chat: jid(chat),
            id: mid("m1"),
            path: None,
        },
        &ctx(Some(chat), true, NOW),
    );
    assert_eq!(s.conversation_revision(&jid(chat)).downloads, rev3.downloads);
}

#[test]
fn media_downloaded_sets_file_and_ready() {
    let chat = "1@s.whatsapp.net";
    let mut store = Store::default();
    let mut msg = wa_msg(chat, "m1", "Photo", NOW - 5, false);
    msg.media = Some(media(MediaKind::Image));
    store.add_live(msg, false);
    let mut s = session(store, Link::Linked);
    let path = PathBuf::from("/tmp/celer-test-photo.jpg");

    let effects = s.apply(
        WaEvent::MediaDownloaded {
            chat: jid(chat),
            id: mid("m1"),
            path: Some(path.clone()),
        },
        &ctx(Some(chat), true, NOW),
    );

    let m = s.store.media_mut(&jid(chat), &mid("m1")).unwrap();
    assert_eq!(m.file.as_ref(), Some(&path));
    assert!(!m.unavailable);

    assert!(effects.iter().any(|e| {
        matches!(
            e,
            Effect::MediaReady { chat: c, id, path: p, needs_preview: false }
            if c == &jid(chat) && id == &mid("m1") && p.as_ref() == Some(&path)
        )
    }));
    assert!(has_save(&effects));
}

#[test]
fn media_downloaded_video_without_thumb_needs_preview() {
    let chat = "1@s.whatsapp.net";
    let mut store = Store::default();
    let mut msg = wa_msg(chat, "m1", "Video", NOW - 5, false);
    msg.media = Some(media(MediaKind::Video));
    store.add_live(msg, false);
    let mut s = session(store, Link::Linked);
    let path = PathBuf::from("/tmp/celer-test-clip.mp4");

    let effects = s.apply(
        WaEvent::MediaDownloaded {
            chat: jid(chat),
            id: mid("m1"),
            path: Some(path.clone()),
        },
        &ctx(None, false, NOW),
    );

    assert!(effects.iter().any(|e| {
        matches!(
            e,
            Effect::MediaReady { needs_preview: true, path: p, .. }
            if p.as_ref() == Some(&path)
        )
    }));
}

#[test]
fn media_downloaded_none_marks_unavailable() {
    let chat = "1@s.whatsapp.net";
    let mut store = Store::default();
    let mut msg = wa_msg(chat, "m1", "Photo", NOW - 5, false);
    msg.media = Some(media(MediaKind::Image));
    store.add_live(msg, false);
    let mut s = session(store, Link::Linked);

    let effects = s.apply(
        WaEvent::MediaDownloaded {
            chat: jid(chat),
            id: mid("m1"),
            path: None,
        },
        &ctx(None, false, NOW),
    );

    assert!(s.store.media_mut(&jid(chat), &mid("m1")).unwrap().unavailable);
    assert!(effects.iter().any(|e| {
        matches!(
            e,
            Effect::MediaReady { path: None, needs_preview: false, .. }
        )
    }));
}

// --- revisions ---

#[test]
fn reaction_in_other_chat_leaves_open_conversation_revision_unchanged() {
    let open = "1@s.whatsapp.net";
    let other = "2@s.whatsapp.net";
    let mut store = Store::default();
    store.add_live(wa_msg(open, "m1", "hi", NOW - 10, false), true);
    store.add_live(wa_msg(other, "m2", "yo", NOW - 10, false), false);
    let mut s = session(store, Link::Linked);

    let open_before = s.conversation_revision(&jid(open));
    let other_before = s.conversation_revision(&jid(other));
    let list_before = s.list_revision();

    let _ = s.apply(
        WaEvent::Reaction {
            chat: jid(other),
            target: mid("m2"),
            sender: Reactor::Member(jid(other)),
            emoji: "👍".into(),
        },
        &ctx(Some(open), true, NOW),
    );

    assert_eq!(s.conversation_revision(&jid(open)), open_before);
    assert_ne!(s.conversation_revision(&jid(other)), other_before);
    assert_ne!(s.list_revision(), list_before);
}

#[test]
fn avatar_event_changes_group_revision_but_not_dm() {
    let dm = "1@s.whatsapp.net";
    let other_dm = "2@s.whatsapp.net";
    let group = "g@g.us";
    let mut store = Store::default();
    store.ensure_chat(&jid(dm));
    store.ensure_chat(&jid(other_dm));
    store.ensure_chat(&jid(group));
    let mut s = session(store, Link::Linked);

    let dm_before = s.conversation_revision(&jid(dm));
    let group_before = s.conversation_revision(&jid(group));
    let list_before = s.list_revision();
    assert_eq!(dm_before.avatars, 0);

    let _ = s.apply(
        WaEvent::Avatar {
            chat: jid(other_dm),
            path: Some(PathBuf::from("/tmp/celer-test-avatar.jpg")),
        },
        &ctx(Some(dm), true, NOW),
    );

    let dm_after = s.conversation_revision(&jid(dm));
    let group_after = s.conversation_revision(&jid(group));
    assert_eq!(dm_after, dm_before);
    assert_eq!(dm_after.avatars, 0);
    assert_ne!(group_after, group_before);
    assert!(group_after.avatars > group_before.avatars);
    assert_ne!(s.list_revision(), list_before);
}

#[test]
fn names_event_bumps_shared_revision_for_conversations() {
    let dm = "1@s.whatsapp.net";
    let mut store = Store::default();
    store.ensure_chat(&jid(dm));
    let mut s = session(store, Link::Linked);
    let before = s.conversation_revision(&jid(dm));

    let _ = s.apply(
        WaEvent::Names(NameKind::Saved, vec![(jid("9@s.whatsapp.net"), "Zoe".into())]),
        &ctx(Some(dm), true, NOW),
    );

    let after = s.conversation_revision(&jid(dm));
    assert!(after.shared > before.shared);
    assert_ne!(after, before);
}

// --- avatars ---

#[test]
fn request_avatars_once_per_chat_until_reset() {
    let chat = "1@s.whatsapp.net";
    let mut store = Store::default();
    store.ensure_chat(&jid(chat)); // avatar_checked == 0 → stale
    let mut s = session(store, Link::Linked);
    s.connection = Connection::Online;

    let first = s.request_avatars(NOW).expect("FetchAvatars");
    match first {
        Effect::Wa(WaCommand::FetchAvatars(ids)) => {
            assert_eq!(ids, vec![jid(chat)]);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(s.request_avatars(NOW).is_none());

    s.reset_avatar_requests();
    let again = s.request_avatars(NOW).expect("FetchAvatars after reset");
    assert!(matches!(again, Effect::Wa(WaCommand::FetchAvatars(_))));
}

#[test]
fn deleted_event_emits_remove_file_for_media_and_thumbnail_before_save() {
    let chat = "1@s.whatsapp.net";
    let file = PathBuf::from("/tmp/celer-deleted-media.mp4");
    let thumb = PathBuf::from("/tmp/celer-deleted-thumb.jpg");
    let mut store = Store::default();
    let mut m = wa_msg(chat, "m1", "clip", NOW - 10, false);
    let mut med = media(MediaKind::Video);
    med.file = Some(file.clone());
    med.thumbnail = Some(thumb.clone());
    m.media = Some(med);
    store.add_live(m, true);

    let mut s = session(store, Link::Linked);
    let _ = s.badge();

    let effects = s.apply(
        WaEvent::Deleted { chat: jid(chat), id: mid("m1") },
        &ctx(Some(chat), true, NOW),
    );
    let file_pos = effects.iter().position(|e| e == &Effect::RemoveFile(file.clone())).expect("RemoveFile(file)");
    let thumb_pos = effects.iter().position(|e| e == &Effect::RemoveFile(thumb.clone())).expect("RemoveFile(thumb)");
    let save_pos = effects.iter().position(|e| e == &Effect::Save).expect("Save");
    assert!(file_pos < save_pos);
    assert!(thumb_pos < save_pos);
    assert!(ends_with_redraw(&effects));

    // Missing message: neither RemoveFile nor Save.
    let missing = s.apply(
        WaEvent::Deleted { chat: jid(chat), id: mid("nope") },
        &ctx(Some(chat), true, NOW),
    );
    assert!(!missing.iter().any(|e| matches!(e, Effect::RemoveFile(_) | Effect::Save)));
    assert!(ends_with_redraw(&missing));
}

#[test]
fn messages_while_online_linked_fetches_stale_avatars() {
    let chat = "1@s.whatsapp.net";
    let other = "2@s.whatsapp.net";
    let mut store = Store::default();
    store.ensure_chat(&jid(chat));
    store.ensure_chat(&jid(other));
    let mut s = session(store, Link::Linked);
    s.connection = Connection::Online;

    let effects = s.apply(
        WaEvent::Messages(vec![wa_msg(chat, "m1", "hi", NOW - 5, false)]),
        &ctx(Some(chat), true, NOW),
    );

    let fetch = find_wa(&effects, |c| matches!(c, WaCommand::FetchAvatars(_)))
        .expect("FetchAvatars");
    match fetch {
        WaCommand::FetchAvatars(ids) => {
            assert!(ids.contains(&jid(chat)));
            assert!(ids.contains(&jid(other)));
        }
        _ => unreachable!(),
    }
}

#[test]
fn redraw_is_always_last_effect() {
    let mut s = session(Store::default(), Link::Linked);
    let effects = s.apply(
        WaEvent::Notice("hello".into()),
        &ctx(None, false, NOW),
    );
    assert!(ends_with_redraw(&effects));
    assert!(effects
        .iter()
        .any(|e| matches!(e, Effect::Notice(t) if t == "hello")));
}
