//! Intent / `Session::act` tests. Wired by the lead as `mod intent_tests`.

use std::path::PathBuf;
use std::time::Instant;

use crate::domain::model::{
    Delivery, Media, MediaKind, Message, NameKind, Quote, Reactor, WaMessage,
};
use crate::domain::protocol::QuoteTarget;
use crate::domain::emoji::{DEFAULT_QUICK, MAX_QUICK};

use super::*;

const NOW: i64 = 1_700_000_000;
const CHAT: &str = "1@s.whatsapp.net";
const OTHER: &str = "2@s.whatsapp.net";

fn jid(s: &str) -> Jid {
    Jid::new(s)
}

fn mid(s: &str) -> MessageId {
    MessageId::new(s)
}

fn prefs() -> NotifyPrefs {
    NotifyPrefs { enabled: true, preview: true, sound: true }
}

fn ctx_at(selected: Option<&str>, focused: bool, now: i64, at: Instant) -> Ctx {
    Ctx {
        selected: selected.map(Jid::new),
        focused,
        now,
        at,
    }
}

fn ctx(selected: Option<&str>) -> Ctx {
    ctx_at(selected, true, NOW, Instant::now())
}

fn session(store: Store) -> Session {
    Session::new(store, Link::Linked, prefs())
}

fn ensure_chat(store: &mut Store, chat: &str) {
    store.ensure_chat(&jid(chat));
}

fn ends_with_redraw(effects: &[Effect]) -> bool {
    matches!(effects.last(), Some(Effect::Redraw))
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

fn local_msg(id: &str, text: &str, from_me: bool) -> Message {
    Message {
        id: mid(id),
        text: text.into(),
        timestamp: NOW,
        from_me,
        delivery: Delivery::Pending,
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

fn outgoing(path: &str, kind: MediaKind, file_name: Option<&str>) -> OutgoingFile {
    OutgoingFile {
        path: PathBuf::from(path),
        kind,
        mimetype: "application/octet-stream".into(),
        file_name: file_name.map(str::to_string),
        file_length: Some(10),
        width: None,
        height: None,
    }
}

fn seed_unread(store: &mut Store, chat: &str, id: &str) {
    ensure_chat(store, chat);
    let mut m = wa_msg(chat, id, "hi", NOW - 5, false);
    m.sender_jid = Some(jid(chat));
    store.add_live(m, false);
}

// --- OpenChat / StartChat ---

#[test]
fn open_chat_unknown_only_redraw() {
    let mut s = session(Store::default());
    let _ = s.badge();
    let effects = s.act(Intent::OpenChat(jid(CHAT)), &ctx(None));

    assert!(find_wa(&effects, |_| true).is_none());
    assert!(!has_save(&effects));
    assert!(!effects.iter().any(|e| matches!(e, Effect::ClearNotification(_))));
    assert_eq!(effects, vec![Effect::Redraw]);
}

#[test]
fn open_chat_with_unread_marks_read_clears_and_badge() {
    let mut store = Store::default();
    seed_unread(&mut store, CHAT, "m1");
    assert_eq!(store.get(&jid(CHAT)).unwrap().unread, 1);

    let mut s = session(store);
    let _ = s.badge();

    let effects = s.act(Intent::OpenChat(jid(CHAT)), &ctx(None));

    assert_eq!(s.store.get(&jid(CHAT)).unwrap().unread, 0);
    assert!(effects.iter().any(|e| matches!(e, Effect::ClearNotification(j) if j == &jid(CHAT))));
    match find_wa(&effects, |c| matches!(c, WaCommand::MarkRead { .. })).expect("MarkRead") {
        WaCommand::MarkRead { chat, messages } => {
            assert_eq!(chat, &jid(CHAT));
            assert_eq!(messages, &[(mid("m1"), Some(jid(CHAT)))]);
        }
        _ => unreachable!(),
    }
    assert!(effects.iter().any(|e| matches!(e, Effect::Badge(0))));
    assert!(has_save(&effects));
    assert!(ends_with_redraw(&effects));
}

#[test]
fn open_chat_without_unread_skips_mark_read() {
    let mut store = Store::default();
    ensure_chat(&mut store, CHAT);
    let mut s = session(store);
    let _ = s.badge();

    let effects = s.act(Intent::OpenChat(jid(CHAT)), &ctx(None));

    assert!(find_wa(&effects, |c| matches!(c, WaCommand::MarkRead { .. })).is_none());
    assert!(effects.iter().any(|e| matches!(e, Effect::ClearNotification(j) if j == &jid(CHAT))));
    assert!(has_save(&effects));
    assert!(ends_with_redraw(&effects));
}

#[test]
fn open_group_requests_group_info_only_when_uncached() {
    let group = "120@g.us";
    let mut store = Store::default();
    ensure_chat(&mut store, group);
    let mut s = session(store);
    let _ = s.badge();

    let first = s.act(Intent::OpenChat(jid(group)), &ctx(None));
    match find_wa(&first, |c| matches!(c, WaCommand::GroupInfo(_))).expect("GroupInfo") {
        WaCommand::GroupInfo(j) => assert_eq!(j, &jid(group)),
        _ => unreachable!(),
    }

    // Simulate the member list arriving.
    s.store
        .set_group_members(&jid(group), vec![(jid("15551110001@s.whatsapp.net"), None)]);

    let second = s.act(Intent::OpenChat(jid(group)), &ctx(None));
    assert!(find_wa(&second, |c| matches!(c, WaCommand::GroupInfo(_))).is_none());
}

#[test]
fn open_one_to_one_never_requests_group_info() {
    let mut store = Store::default();
    ensure_chat(&mut store, CHAT);
    let mut s = session(store);
    let _ = s.badge();

    let effects = s.act(Intent::OpenChat(jid(CHAT)), &ctx(None));
    assert!(find_wa(&effects, |c| matches!(c, WaCommand::GroupInfo(_))).is_none());
}

#[test]
fn open_chat_stops_composing() {
    let mut store = Store::default();
    ensure_chat(&mut store, CHAT);
    ensure_chat(&mut store, OTHER);
    let at = Instant::now();
    let mut s = session(store);
    let _ = s.badge();

    let _ = s.act(
        Intent::ComposerChanged { chat: jid(OTHER), empty: false },
        &ctx_at(Some(OTHER), true, NOW, at),
    );

    let effects = s.act(Intent::OpenChat(jid(CHAT)), &ctx_at(Some(CHAT), true, NOW, at));

    match find_wa(&effects, |c| matches!(c, WaCommand::SetTyping { typing: false, .. }))
        .expect("SetTyping false")
    {
        WaCommand::SetTyping { chat, typing } => {
            assert_eq!(chat, &jid(OTHER));
            assert!(!*typing);
        }
        _ => unreachable!(),
    }
    assert!(ends_with_redraw(&effects));
}

#[test]
fn start_chat_creates_and_saves() {
    let mut s = session(Store::default());
    let _ = s.badge();
    assert!(s.store.get(&jid(CHAT)).is_none());

    let effects = s.act(Intent::StartChat(jid(CHAT)), &ctx(None));

    assert!(s.store.get(&jid(CHAT)).is_some());
    assert!(has_save(&effects));
    assert!(ends_with_redraw(&effects));
}

// --- composing ---

#[test]
fn composer_starts_typing_and_sets_deadline() {
    let mut store = Store::default();
    ensure_chat(&mut store, CHAT);
    let at = Instant::now();
    let mut s = session(store);
    let _ = s.badge();

    let effects = s.act(
        Intent::ComposerChanged { chat: jid(CHAT), empty: false },
        &ctx_at(Some(CHAT), true, NOW, at),
    );

    match find_wa(&effects, |c| matches!(c, WaCommand::SetTyping { typing: true, .. }))
        .expect("SetTyping true")
    {
        WaCommand::SetTyping { chat, typing } => {
            assert_eq!(chat, &jid(CHAT));
            assert!(*typing);
        }
        _ => unreachable!(),
    }
    assert_eq!(s.next_deadline(), Some(at + COMPOSING_IDLE));
    assert!(ends_with_redraw(&effects));
}

#[test]
fn composer_keystrokes_extend_deadline_without_resend() {
    let mut store = Store::default();
    ensure_chat(&mut store, CHAT);
    let at = Instant::now();
    let mut s = session(store);
    let _ = s.badge();

    let first = s.act(
        Intent::ComposerChanged { chat: jid(CHAT), empty: false },
        &ctx_at(Some(CHAT), true, NOW, at),
    );
    assert!(find_wa(&first, |c| matches!(c, WaCommand::SetTyping { typing: true, .. })).is_some());

    let later = at + COMPOSING_IDLE / 2;
    let second = s.act(
        Intent::ComposerChanged { chat: jid(CHAT), empty: false },
        &ctx_at(Some(CHAT), true, NOW, later),
    );

    assert!(find_wa(&second, |c| matches!(c, WaCommand::SetTyping { .. })).is_none());
    assert_eq!(s.next_deadline(), Some(later + COMPOSING_IDLE));
    assert!(ends_with_redraw(&second));
}

#[test]
fn composer_switch_pauses_old_chat_then_starts_new() {
    let mut store = Store::default();
    ensure_chat(&mut store, CHAT);
    ensure_chat(&mut store, OTHER);
    let at = Instant::now();
    let mut s = session(store);
    let _ = s.badge();

    let _ = s.act(
        Intent::ComposerChanged { chat: jid(CHAT), empty: false },
        &ctx_at(Some(CHAT), true, NOW, at),
    );

    let effects = s.act(
        Intent::ComposerChanged { chat: jid(OTHER), empty: false },
        &ctx_at(Some(OTHER), true, NOW, at),
    );

    let typing: Vec<_> = effects
        .iter()
        .filter_map(|e| match e {
            Effect::Wa(WaCommand::SetTyping { chat, typing }) => Some((chat.clone(), *typing)),
            _ => None,
        })
        .collect();
    assert_eq!(
        typing,
        vec![(jid(CHAT), false), (jid(OTHER), true)]
    );
    assert!(ends_with_redraw(&effects));
}

#[test]
fn composer_empty_and_stop_send_typing_false_once() {
    let mut store = Store::default();
    ensure_chat(&mut store, CHAT);
    let at = Instant::now();
    let mut s = session(store);
    let _ = s.badge();

    let _ = s.act(
        Intent::ComposerChanged { chat: jid(CHAT), empty: false },
        &ctx_at(Some(CHAT), true, NOW, at),
    );

    let empty = s.act(
        Intent::ComposerChanged { chat: jid(CHAT), empty: true },
        &ctx_at(Some(CHAT), true, NOW, at),
    );
    match find_wa(&empty, |c| matches!(c, WaCommand::SetTyping { typing: false, .. }))
        .expect("SetTyping false")
    {
        WaCommand::SetTyping { chat, .. } => assert_eq!(chat, &jid(CHAT)),
        _ => unreachable!(),
    }
    // Already stopped: another empty change must not send again.
    let stop = s.act(
        Intent::ComposerChanged { chat: jid(CHAT), empty: true },
        &ctx_at(Some(CHAT), true, NOW, at),
    );
    assert!(find_wa(&stop, |c| matches!(c, WaCommand::SetTyping { .. })).is_none());
    assert!(ends_with_redraw(&stop));
}

#[test]
fn tick_at_composing_deadline_stops_typing_before_does_not() {
    let mut store = Store::default();
    ensure_chat(&mut store, CHAT);
    let at = Instant::now();
    let mut s = session(store);
    let _ = s.badge();

    let _ = s.act(
        Intent::ComposerChanged { chat: jid(CHAT), empty: false },
        &ctx_at(Some(CHAT), true, NOW, at),
    );
    let deadline = at + COMPOSING_IDLE;
    assert_eq!(s.next_deadline(), Some(deadline));

    let early = s.tick(&ctx_at(Some(CHAT), true, NOW, deadline - std::time::Duration::from_millis(1)));
    assert!(find_wa(&early, |c| matches!(c, WaCommand::SetTyping { .. })).is_none());
    assert_eq!(s.next_deadline(), Some(deadline));

    let due = s.tick(&ctx_at(Some(CHAT), true, NOW, deadline));
    match find_wa(&due, |c| matches!(c, WaCommand::SetTyping { typing: false, .. }))
        .expect("SetTyping false at deadline")
    {
        WaCommand::SetTyping { chat, typing } => {
            assert_eq!(chat, &jid(CHAT));
            assert!(!*typing);
        }
        _ => unreachable!(),
    }
    assert!(ends_with_redraw(&due));
}

// --- send ---

#[test]
fn send_text_whitespace_no_send() {
    let mut store = Store::default();
    ensure_chat(&mut store, CHAT);
    let mut s = session(store);
    let _ = s.badge();

    for text in ["", "   ", "\n\t"] {
        let effects = s.act(
            Intent::SendText { chat: jid(CHAT), text: text.into(), quote: None, mentions: Vec::new() },
            &ctx(Some(CHAT)),
        );
        assert!(
            find_wa(&effects, |c| matches!(c, WaCommand::Send { .. })).is_none(),
            "unexpected Send for {text:?}"
        );
        assert!(s.store.get(&jid(CHAT)).unwrap().messages.is_empty());
        assert!(ends_with_redraw(&effects));
    }
}

#[test]
fn send_text_pending_local_wa_sent_save() {
    let mut store = Store::default();
    ensure_chat(&mut store, CHAT);
    let mut s = session(store);
    let _ = s.badge();

    let effects = s.act(
        Intent::SendText {
            chat: jid(CHAT),
            text: "hello".into(),
            quote: None,
            mentions: Vec::new(),
        },
        &ctx(Some(CHAT)),
    );

    let local = mid(&format!("local-{NOW}-1"));
    let m = s.store.message(&jid(CHAT), &local).expect("local message");
    assert!(m.from_me);
    assert_eq!(m.text, "hello");
    assert_eq!(m.timestamp, NOW);
    assert_eq!(m.delivery, Delivery::Pending);
    assert!(m.quote.is_none());
    assert!(m.mentions.is_empty());

    match find_wa(&effects, |c| matches!(c, WaCommand::Send { .. })).expect("Send") {
        WaCommand::Send { chat, local_id, text, quote, mentions } => {
            assert_eq!(chat, &jid(CHAT));
            assert_eq!(local_id, &local);
            assert_eq!(text, "hello");
            assert!(quote.is_none());
            assert!(mentions.is_empty());
        }
        _ => unreachable!(),
    }
    assert!(effects.iter().any(|e| matches!(e, Effect::Sent(j) if j == &jid(CHAT))));
    assert!(has_save(&effects));
    assert!(ends_with_redraw(&effects));
}

#[test]
fn send_text_stores_quote_on_message() {
    let mut store = Store::default();
    ensure_chat(&mut store, CHAT);
    let mut s = session(store);
    let _ = s.badge();

    let quote = QuoteTarget {
        id: mid("orig"),
        from_me: false,
        sender_jid: Some(jid(CHAT)),
        text: "earlier".into(),
    };
    let effects = s.act(
        Intent::SendText {
            chat: jid(CHAT),
            text: "reply".into(),
            quote: Some(quote.clone()),
            mentions: Vec::new(),
        },
        &ctx(Some(CHAT)),
    );

    let local = mid(&format!("local-{NOW}-1"));
    let m = s.store.message(&jid(CHAT), &local).expect("local message");
    assert_eq!(
        m.quote.as_ref(),
        Some(&Quote {
            id: quote.id.clone(),
            sender_jid: quote.sender_jid.clone(),
            text: quote.text.clone(),
        })
    );
    match find_wa(&effects, |c| matches!(c, WaCommand::Send { .. })).expect("Send") {
        WaCommand::Send { quote: q, .. } => assert_eq!(q.as_ref(), Some(&quote)),
        _ => unreachable!(),
    }
}

#[test]
fn send_text_group_encodes_mentions() {
    let group = "120@g.us";
    let member = "15551119999@s.whatsapp.net";
    let mut store = Store::default();
    store.ensure_chat(&jid(group));
    store.set_names(NameKind::Saved, vec![(jid(member), "Fran".into())]);
    let mut prior = wa_msg(group, "p1", "hi", NOW - 10, false);
    prior.sender_jid = Some(jid(member));
    store.add_live(prior, true);
    let mut s = session(store);
    let _ = s.badge();

    let effects = s.act(
        Intent::SendText {
            chat: jid(group),
            text: "hey @Fran".into(),
            quote: None,
            mentions: Vec::new(),
        },
        &ctx(Some(group)),
    );

    let local = mid(&format!("local-{NOW}-1"));
    let m = s.store.message(&jid(group), &local).expect("local");
    assert_eq!(m.text, "hey @15551119999");
    assert_eq!(m.mentions, vec![jid(member)]);

    match find_wa(&effects, |c| matches!(c, WaCommand::Send { .. })).expect("Send") {
        WaCommand::Send { text, mentions, .. } => {
            assert_eq!(text, "hey @15551119999");
            assert_eq!(mentions, &vec![jid(member)]);
        }
        _ => unreachable!(),
    }
}

#[test]
fn send_files_one_per_file_caption_quote_on_first() {
    let mut store = Store::default();
    ensure_chat(&mut store, CHAT);
    let mut s = session(store);
    let _ = s.badge();

    let quote = QuoteTarget {
        id: mid("q1"),
        from_me: true,
        sender_jid: None,
        text: "pic?".into(),
    };
    let paths = [
        PathBuf::from("/tmp/a.jpg"),
        PathBuf::from("/tmp/b.mp4"),
        PathBuf::from("/tmp/c.pdf"),
        PathBuf::from("/tmp/d.bin"),
    ];
    let effects = s.act(
        Intent::SendFiles {
            chat: jid(CHAT),
            files: vec![
                outgoing("/tmp/a.jpg", MediaKind::Image, Some("a.jpg")),
                outgoing("/tmp/b.mp4", MediaKind::Video, Some("b.mp4")),
                outgoing("/tmp/c.pdf", MediaKind::Document, Some("c.pdf")),
                outgoing("/tmp/d.bin", MediaKind::Document, None),
            ],
            caption: Some("caption".into()),
            quote: Some(quote.clone()),
            mentions: Vec::new(),
        },
        &ctx(Some(CHAT)),
    );

    let ids = [
        mid(&format!("local-{NOW}-1")),
        mid(&format!("local-{NOW}-2")),
        mid(&format!("local-{NOW}-3")),
        mid(&format!("local-{NOW}-4")),
    ];
    let labels = ["caption", "Video", "c.pdf", "Document"];
    for (i, id) in ids.iter().enumerate() {
        let m = s.store.message(&jid(CHAT), id).unwrap_or_else(|| panic!("missing {id:?}"));
        assert!(m.from_me);
        assert_eq!(m.delivery, Delivery::Pending);
        assert_eq!(m.text, labels[i]);
        assert_eq!(m.media.as_ref().and_then(|med| med.file.clone()), Some(paths[i].clone()));
        if i == 0 {
            assert_eq!(m.media.as_ref().and_then(|med| med.caption.as_deref()), Some("caption"));
            assert!(m.quote.is_some());
        } else {
            assert!(m.media.as_ref().and_then(|med| med.caption.as_ref()).is_none());
            assert!(m.quote.is_none());
        }
    }

    let media_cmds: Vec<_> = effects
        .iter()
        .filter_map(|e| match e {
            Effect::Wa(WaCommand::SendMedia { caption, quote: q, .. }) => {
                Some((caption.clone(), q.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(media_cmds.len(), 4);
    assert_eq!(media_cmds[0].0.as_deref(), Some("caption"));
    assert_eq!(media_cmds[0].1.as_ref(), Some(&quote));
    assert!(media_cmds[1].0.is_none() && media_cmds[1].1.is_none());

    // Image with no caption uses the "Photo" label.
    let photo_only = s.act(
        Intent::SendFiles {
            chat: jid(CHAT),
            files: vec![outgoing("/tmp/e.jpg", MediaKind::Image, Some("e.jpg"))],
            caption: None,
            quote: None,
            mentions: Vec::new(),
        },
        &ctx(Some(CHAT)),
    );
    let photo_id = mid(&format!("local-{NOW}-5"));
    assert_eq!(s.store.message(&jid(CHAT), &photo_id).unwrap().text, "Photo");
    assert!(find_wa(&photo_only, |c| matches!(c, WaCommand::SendMedia { .. })).is_some());
    assert!(ends_with_redraw(&effects));
}

#[test]
fn send_files_empty_no_sends() {
    let mut store = Store::default();
    ensure_chat(&mut store, CHAT);
    let mut s = session(store);
    let _ = s.badge();

    let effects = s.act(
        Intent::SendFiles {
            chat: jid(CHAT),
            files: vec![],
            caption: Some("x".into()),
            quote: None,
            mentions: Vec::new(),
        },
        &ctx(Some(CHAT)),
    );

    assert!(find_wa(&effects, |c| matches!(c, WaCommand::SendMedia { .. })).is_none());
    assert!(s.store.get(&jid(CHAT)).unwrap().messages.is_empty());
    assert!(ends_with_redraw(&effects));
}

#[test]
fn send_saved_sticker_and_gif() {
    let mut store = Store::default();
    ensure_chat(&mut store, CHAT);
    let mut s = session(store);
    let _ = s.badge();

    let sticker = Media {
        kind: MediaKind::Sticker,
        mimetype: Some("image/webp".into()),
        file_name: None,
        file_length: Some(4),
        seconds: None,
        width: Some(1),
        height: Some(1),
        caption: Some("ignored".into()),
        latitude: None,
        longitude: None,
        thumbnail: None,
        file: Some(PathBuf::from("/tmp/s.webp")),
        source: None,
        unavailable: false,
        waveform: None,
    };
    let effects = s.act(
        Intent::SendSaved { chat: jid(CHAT), media: sticker.clone() },
        &ctx(Some(CHAT)),
    );
    let id1 = mid(&format!("local-{NOW}-1"));
    assert_eq!(s.store.message(&jid(CHAT), &id1).unwrap().text, "Sticker");
    match find_wa(&effects, |c| matches!(c, WaCommand::SendSaved { .. })).expect("SendSaved") {
        WaCommand::SendSaved { chat, local_id, media } => {
            assert_eq!(chat, &jid(CHAT));
            assert_eq!(local_id, &id1);
            assert_eq!(media.kind, MediaKind::Sticker);
        }
        _ => unreachable!(),
    }
    assert!(effects.iter().any(|e| matches!(e, Effect::Sent(j) if j == &jid(CHAT))));

    let mut gif = sticker;
    gif.kind = MediaKind::Gif;
    let effects = s.act(
        Intent::SendSaved { chat: jid(CHAT), media: gif },
        &ctx(Some(CHAT)),
    );
    let id2 = mid(&format!("local-{NOW}-2"));
    assert_eq!(s.store.message(&jid(CHAT), &id2).unwrap().text, "GIF");
    assert!(find_wa(&effects, |c| matches!(c, WaCommand::SendSaved { .. })).is_some());
    assert!(ends_with_redraw(&effects));
}

// --- react / delete / quick / name ---

#[test]
fn react_unknown_message_no_wa() {
    let mut store = Store::default();
    ensure_chat(&mut store, CHAT);
    let mut s = session(store);
    let _ = s.badge();

    let effects = s.act(
        Intent::React { chat: jid(CHAT), id: mid("missing"), emoji: "👍".into() },
        &ctx(Some(CHAT)),
    );

    assert!(find_wa(&effects, |c| matches!(c, WaCommand::React { .. })).is_none());
    assert!(ends_with_redraw(&effects));
}

#[test]
fn react_adds_then_same_emoji_removes() {
    let mut store = Store::default();
    ensure_chat(&mut store, CHAT);
    store.add_local(&jid(CHAT), local_msg("m1", "hi", false));
    let mut s = session(store);
    let _ = s.badge();

    let add = s.act(
        Intent::React { chat: jid(CHAT), id: mid("m1"), emoji: "😂".into() },
        &ctx(Some(CHAT)),
    );
    let m = s.store.message(&jid(CHAT), &mid("m1")).unwrap();
    assert_eq!(
        m.reactions.iter().find(|r| r.sender == Reactor::Me).map(|r| r.emoji.as_str()),
        Some("😂")
    );
    match find_wa(&add, |c| matches!(c, WaCommand::React { .. })).expect("React") {
        WaCommand::React { emoji, target, .. } => {
            assert_eq!(emoji, "😂");
            assert_eq!(target.id, mid("m1"));
        }
        _ => unreachable!(),
    }

    let remove = s.act(
        Intent::React { chat: jid(CHAT), id: mid("m1"), emoji: "😂".into() },
        &ctx(Some(CHAT)),
    );
    let m = s.store.message(&jid(CHAT), &mid("m1")).unwrap();
    assert!(m.reactions.iter().all(|r| r.sender != Reactor::Me));
    match find_wa(&remove, |c| matches!(c, WaCommand::React { .. })).expect("React clear") {
        WaCommand::React { emoji, .. } => assert_eq!(emoji, ""),
        _ => unreachable!(),
    }
    assert!(ends_with_redraw(&remove));
}

#[test]
fn delete_everyone_sent_marks_deleted_local_unsent_removes() {
    let mut store = Store::default();
    ensure_chat(&mut store, CHAT);
    store.add_local(&jid(CHAT), local_msg("server-id", "sent", true));
    store.add_local(&jid(CHAT), local_msg("local-1", "unsent", true));
    let mut s = session(store);
    let _ = s.badge();

    let everyone = s.act(
        Intent::Delete { chat: jid(CHAT), id: mid("server-id"), everyone: true },
        &ctx(Some(CHAT)),
    );
    assert!(s.store.message(&jid(CHAT), &mid("server-id")).unwrap().deleted);
    match find_wa(&everyone, |c| matches!(c, WaCommand::DeleteForEveryone { .. }))
        .expect("DeleteForEveryone")
    {
        WaCommand::DeleteForEveryone { chat, id } => {
            assert_eq!(chat, &jid(CHAT));
            assert_eq!(id, &mid("server-id"));
        }
        _ => unreachable!(),
    }

    let local = s.act(
        Intent::Delete { chat: jid(CHAT), id: mid("local-1"), everyone: true },
        &ctx(Some(CHAT)),
    );
    assert!(s.store.message(&jid(CHAT), &mid("local-1")).is_none());
    assert!(find_wa(&local, |c| matches!(c, WaCommand::DeleteForEveryone { .. })).is_none());
    assert!(find_wa(&local, |c| matches!(c, WaCommand::DeleteForMe { .. })).is_none());
    assert!(ends_with_redraw(&local));
}

#[test]
fn delete_here_incoming_with_media_file_removes_and_wa() {
    let mut store = Store::default();
    ensure_chat(&mut store, CHAT);
    let path = PathBuf::from("/tmp/celer-test-media.bin");
    let mut m = local_msg("in1", "pic", false);
    m.sender_jid = Some(jid(CHAT));
    m.media = Some(Media {
        kind: MediaKind::Image,
        mimetype: Some("image/jpeg".into()),
        file_name: Some("x.jpg".into()),
        file_length: Some(1),
        seconds: None,
        width: None,
        height: None,
        caption: None,
        latitude: None,
        longitude: None,
        thumbnail: None,
        file: Some(path.clone()),
        source: None,
        unavailable: false,
        waveform: None,
    });
    store.add_local(&jid(CHAT), m);
    let mut s = session(store);
    let _ = s.badge();

    let effects = s.act(
        Intent::Delete { chat: jid(CHAT), id: mid("in1"), everyone: false },
        &ctx(Some(CHAT)),
    );

    assert!(s.store.message(&jid(CHAT), &mid("in1")).is_none());
    assert!(effects.iter().any(|e| matches!(e, Effect::RemoveFile(p) if p == &path)));
    match find_wa(&effects, |c| matches!(c, WaCommand::DeleteForMe { .. })).expect("DeleteForMe") {
        WaCommand::DeleteForMe { chat, id, from_me, sender_jid, timestamp } => {
            assert_eq!(chat, &jid(CHAT));
            assert_eq!(id, &mid("in1"));
            assert!(!*from_me);
            assert_eq!(sender_jid, &Some(jid(CHAT)));
            assert_eq!(*timestamp, NOW);
        }
        _ => unreachable!(),
    }
    assert!(ends_with_redraw(&effects));
}

#[test]
fn delete_for_everyone_emits_remove_file_for_media_and_thumbnail_before_save() {
    let mut store = Store::default();
    ensure_chat(&mut store, CHAT);
    let file = PathBuf::from("/tmp/celer-everyone-media.mp4");
    let thumb = PathBuf::from("/tmp/celer-everyone-thumb.jpg");
    let mut m = local_msg("server-media", "clip", true);
    m.media = Some(Media {
        kind: MediaKind::Video,
        mimetype: Some("video/mp4".into()),
        file_name: Some("clip.mp4".into()),
        file_length: Some(10),
        seconds: Some(2),
        width: None,
        height: None,
        caption: None,
        latitude: None,
        longitude: None,
        thumbnail: Some(thumb.clone()),
        file: Some(file.clone()),
        source: None,
        unavailable: false,
        waveform: None,
    });
    store.add_local(&jid(CHAT), m);
    let mut s = session(store);
    let _ = s.badge();

    let effects = s.act(
        Intent::Delete { chat: jid(CHAT), id: mid("server-media"), everyone: true },
        &ctx(Some(CHAT)),
    );

    assert!(s.store.message(&jid(CHAT), &mid("server-media")).unwrap().deleted);
    let file_pos = effects.iter().position(|e| e == &Effect::RemoveFile(file.clone())).expect("RemoveFile(file)");
    let thumb_pos = effects.iter().position(|e| e == &Effect::RemoveFile(thumb.clone())).expect("RemoveFile(thumb)");
    let save_pos = effects.iter().position(|e| e == &Effect::Save).expect("Save");
    assert!(file_pos < save_pos);
    assert!(thumb_pos < save_pos);
    assert!(find_wa(&effects, |c| matches!(c, WaCommand::DeleteForEveryone { .. })).is_some());
    assert!(ends_with_redraw(&effects));
}

#[test]
fn toggle_quick_reaction_past_limit_notice() {
    let mut store = Store::default();
    assert_eq!(store.quick_reactions().len(), DEFAULT_QUICK.len());
    while store.quick_reactions().len() < MAX_QUICK {
        let next = format!("e{}", store.quick_reactions().len());
        assert!(store.toggle_quick_reaction(&next));
    }
    let mut s = session(store);
    let _ = s.badge();

    let effects = s.act(Intent::ToggleQuickReaction("🎉".into()), &ctx(None));
    let notice = effects.iter().find_map(|e| match e {
        Effect::Notice(t) => Some(t.as_str()),
        _ => None,
    });
    assert!(
        notice.is_some_and(|t| t.contains("quick bar")),
        "expected quick-bar notice, got {notice:?}"
    );
    assert!(ends_with_redraw(&effects));
}

#[test]
fn set_name_sends_push_name_empty_ignored() {
    let mut s = session(Store::default());
    let _ = s.badge();

    let empty = s.act(Intent::SetName("   ".into()), &ctx(None));
    assert!(find_wa(&empty, |c| matches!(c, WaCommand::SetPushName(_))).is_none());
    assert!(s.store.profile().0.is_none());
    assert!(ends_with_redraw(&empty));

    let effects = s.act(Intent::SetName("  Ada  ".into()), &ctx(None));
    match find_wa(&effects, |c| matches!(c, WaCommand::SetPushName(_))).expect("SetPushName") {
        WaCommand::SetPushName(name) => assert_eq!(name, "Ada"),
        _ => unreachable!(),
    }
    assert_eq!(s.store.profile().0.as_deref(), Some("Ada"));
    assert!(ends_with_redraw(&effects));
}
