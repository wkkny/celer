//! Characterization tests for `Session`: they pin down what
//! `Wpui::handle_wa_event` did before it moved here.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::domain::model::{Delivery, Media, MediaKind, MediaSource, NameKind, WaMessage};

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
    }
}

fn last_redraw(effects: &[Effect]) -> Option<(bool, bool)> {
    match effects.last() {
        Some(Effect::Redraw { chat_list, conversation }) => Some((*chat_list, *conversation)),
        _ => None,
    }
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

// --- pairing / sync ---

#[test]
fn paired_sets_syncing_connecting_and_watch_sync() {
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
    assert!(effects.iter().any(|e| matches!(e, Effect::WatchSync)));
    assert_eq!(last_redraw(&effects), Some((false, false)));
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
    assert!(has_save(&effects));
    assert_eq!(last_redraw(&effects), Some((true, true)));
}

#[test]
fn sync_finished_none_when_not_syncing() {
    let s = session(Store::default(), Link::Linked);
    assert_eq!(s.sync_finished(Instant::now()), None);
}

#[test]
fn sync_finished_idle_after_last_chunk() {
    let started = Instant::now();
    let last = started;
    let s = session(
        Store::default(),
        Link::Syncing(SyncProgress {
            started,
            last_chunk: Some(last),
            percent: Some(40),
        }),
    );
    assert_eq!(s.sync_finished(last + SYNC_IDLE), Some(false));
    assert_eq!(s.sync_finished(last + SYNC_IDLE + Duration::from_secs(1)), Some(true));
}

#[test]
fn sync_finished_no_chunk_after_45s() {
    let started = Instant::now();
    let s = session(
        Store::default(),
        Link::Syncing(SyncProgress {
            started,
            last_chunk: None,
            percent: None,
        }),
    );
    assert_eq!(s.sync_finished(started + SYNC_NO_START), Some(false));
    assert_eq!(
        s.sync_finished(started + SYNC_NO_START + Duration::from_secs(1)),
        Some(true)
    );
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
    let _ = s.finish_sync();
    assert_eq!(s.link, Link::Linked);
}

// --- logout ---

#[test]
fn logged_out_empties_store_and_signed_out() {
    let mut store = Store::default();
    ensure_named(&mut store, "1@s.whatsapp.net", "Ada");
    store.get_mut(&jid("1@s.whatsapp.net")).unwrap().unread = 3;

    let mut s = session(store, Link::Linked);
    s.connection = Connection::Online;
    let effects = s.apply(WaEvent::LoggedOut, &ctx(Some("1@s.whatsapp.net"), true, NOW));

    assert!(!s.store.has_chats());
    assert_eq!(s.link, Link::Starting);
    assert_eq!(s.connection, Connection::Connecting);
    assert!(effects.iter().any(|e| matches!(e, Effect::SignedOut)));
    assert!(!has_save(&effects));
    assert_eq!(last_redraw(&effects), Some((true, true)));
}

// --- messages / notify / mark-read ---

#[test]
fn open_chat_incoming_marks_read() {
    let chat = "1@s.whatsapp.net";
    let mut store = Store::default();
    store.ensure_chat(&jid(chat));
    let mut s = session(store, Link::Linked);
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
    assert_eq!(last_redraw(&effects), Some((true, true)));
}

#[test]
fn closed_fresh_incoming_notifies() {
    let chat = "1@s.whatsapp.net";
    let mut store = Store::default();
    ensure_named(&mut store, chat, "Ada");
    let mut s = session(store, Link::Linked);

    let effects = s.apply(
        WaEvent::Messages(vec![wa_msg(chat, "m1", "hello\nworld", NOW - 5, false)]),
        &ctx(None, false, NOW),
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
    assert_eq!(last_redraw(&effects), Some((true, false)));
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
fn selected_unfocused_is_closed_for_notify() {
    let chat = "1@s.whatsapp.net";
    let mut store = Store::default();
    ensure_named(&mut store, chat, "Ada");
    let mut s = session(store, Link::Linked);

    let effects = s.apply(
        WaEvent::Messages(vec![wa_msg(chat, "m1", "hi", NOW - 5, false)]),
        &ctx(Some(chat), false, NOW),
    );

    assert!(find_notify(&effects).is_some());
    assert!(find_wa(&effects, |c| matches!(c, WaCommand::MarkRead { .. })).is_none());
    assert_eq!(last_redraw(&effects), Some((true, true)));
}

// --- badge ---

#[test]
fn first_event_after_new_emits_badge() {
    let mut s = session(Store::default(), Link::Starting);
    let effects = s.apply(WaEvent::Disconnected, &ctx(None, false, NOW));
    assert!(effects.iter().any(|e| matches!(e, Effect::Badge(0))));
    assert_eq!(last_redraw(&effects), Some((false, false)));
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

    let effects = s.apply(
        WaEvent::ChatCleared {
            chat: jid(chat),
            deleted: true,
        },
        &ctx(Some(chat), true, NOW),
    );

    assert!(effects.iter().any(|e| matches!(e, Effect::CloseChat)));
    assert!(has_save(&effects));
    assert_eq!(last_redraw(&effects), Some((true, true)));
}

#[test]
fn group_created_opens_then_notice() {
    let group = "g@g.us";
    let mut s = session(Store::default(), Link::Linked);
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
    assert_eq!(last_redraw(&effects), Some((true, true)));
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
    assert_eq!(last_redraw(&effects), Some((false, false)));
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
    assert_eq!(last_redraw(&effects), Some((true, true)));
}

// --- typing ---

#[test]
fn typing_known_chat_expires_later() {
    let chat = "1@s.whatsapp.net";
    let sender = "2@s.whatsapp.net";
    let mut store = Store::default();
    store.ensure_chat(&jid(chat));
    let mut s = session(store, Link::Linked);

    let effects = s.apply(
        WaEvent::Typing {
            chat: jid(chat),
            sender: jid(sender),
            typing: true,
            recording: false,
        },
        &ctx(Some(chat), true, NOW),
    );

    assert!(effects.iter().any(|e| {
        matches!(
            e,
            Effect::ExpireTypingLater { chat: c, sender: s }
            if c == &jid(chat) && s == &jid(sender)
        )
    }));
    assert!(!effects
        .iter()
        .any(|e| matches!(e, Effect::CancelTypingExpiry { .. })));
}

#[test]
fn typing_stop_cancels_expiry() {
    let chat = "1@s.whatsapp.net";
    let sender = "2@s.whatsapp.net";
    let mut store = Store::default();
    store.ensure_chat(&jid(chat));
    let mut s = session(store, Link::Linked);

    let effects = s.apply(
        WaEvent::Typing {
            chat: jid(chat),
            sender: jid(sender),
            typing: false,
            recording: false,
        },
        &ctx(Some(chat), true, NOW),
    );

    assert!(effects.iter().any(|e| {
        matches!(
            e,
            Effect::CancelTypingExpiry { chat: c, sender: s }
            if c == &jid(chat) && s == &jid(sender)
        )
    }));
}

#[test]
fn typing_unknown_chat_no_expiry_effects() {
    let mut s = session(Store::default(), Link::Linked);
    let effects = s.apply(
        WaEvent::Typing {
            chat: jid("missing@s.whatsapp.net"),
            sender: jid("2@s.whatsapp.net"),
            typing: true,
            recording: false,
        },
        &ctx(None, false, NOW),
    );

    assert!(!effects
        .iter()
        .any(|e| matches!(e, Effect::ExpireTypingLater { .. } | Effect::CancelTypingExpiry { .. })));
}

// --- media ---

#[test]
fn media_downloaded_sets_file_and_ready() {
    let chat = "1@s.whatsapp.net";
    let mut store = Store::default();
    let mut msg = wa_msg(chat, "m1", "Photo", NOW - 5, false);
    msg.media = Some(media(MediaKind::Image));
    store.add_live(msg, false);
    let mut s = session(store, Link::Linked);
    let path = PathBuf::from("/tmp/wpui-test-photo.jpg");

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
    let path = PathBuf::from("/tmp/wpui-test-clip.mp4");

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

// --- avatars ---

#[test]
fn request_avatars_once_per_chat_until_reset() {
    let chat = "1@s.whatsapp.net";
    let mut store = Store::default();
    store.ensure_chat(&jid(chat)); // avatar_checked == 0 → stale
    let mut s = session(store, Link::Linked);
    s.connection = Connection::Online;

    let first = s.request_avatars().expect("FetchAvatars");
    match first {
        Effect::Wa(WaCommand::FetchAvatars(ids)) => {
            assert_eq!(ids, vec![jid(chat)]);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(s.request_avatars().is_none());

    s.reset_avatar_requests();
    let again = s.request_avatars().expect("FetchAvatars after reset");
    assert!(matches!(again, Effect::Wa(WaCommand::FetchAvatars(_))));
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
    assert!(matches!(effects.last(), Some(Effect::Redraw { .. })));
    assert!(effects
        .iter()
        .any(|e| matches!(e, Effect::Notice(t) if t == "hello")));
}
