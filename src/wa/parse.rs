//! Converts WhatsApp protocol messages and history sync payloads into Celer's domain model.

use whatsapp_rust::prelude::*;
use whatsapp_rust::wacore_binary::JidExt;

use crate::domain::ids::{Jid as AppJid, MessageId, Reactor};
use crate::domain::model::{Delivery, LinkPreview, Media, MediaKind, MediaSource, Quote, Reaction};

use super::{HistoryChat, QuoteTarget, WaMessage, events, media};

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
        waveform: None,
    };
    let nonempty = |s: &Option<String>| s.clone().filter(|s| !s.is_empty());
    let thumb = |bytes: &Option<Vec<u8>>| bytes.as_deref().and_then(|b| media::save_thumbnail(chat, id.as_str(), b));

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
            waveform: audio.waveform.clone().filter(|w| !w.is_empty()),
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
        .and_then(|bytes| media::save_thumbnail(chat, &format!("{id}-link"), bytes));
    Some(LinkPreview { url, title, description, thumbnail })
}

fn context_of(message: &wa::Message) -> Option<&wa::ContextInfo> {
    let m = message.get_base_message();
    m.extended_text_message
        .as_option()
        .and_then(|x| x.context_info.as_option())
        .or_else(|| m.image_message.as_option().and_then(|x| x.context_info.as_option()))
        .or_else(|| m.video_message.as_option().and_then(|x| x.context_info.as_option()))
        .or_else(|| m.audio_message.as_option().and_then(|x| x.context_info.as_option()))
        .or_else(|| m.document_message.as_option().and_then(|x| x.context_info.as_option()))
        .or_else(|| m.sticker_message.as_option().and_then(|x| x.context_info.as_option()))
}

/// Reply metadata of a message: which message it quotes, by whom, and a
/// one-line rendering of the quoted content.
fn quote_of(message: &wa::Message) -> Option<Quote> {
    let context = context_of(message)?;
    let id = MessageId::new(context.stanza_id.clone().filter(|id| !id.is_empty())?);
    let text = context
        .quoted_message
        .as_option()
        .map(quoted_label)
        .unwrap_or_else(|| "Message".into());
    Some(Quote { id, sender_jid: context.participant.clone().map(AppJid::new), text })
}

/// People `@mentioned` in a message (bare JIDs, deduplicated).
fn mentions_of(message: &wa::Message) -> Vec<AppJid> {
    let Some(context) = context_of(message) else { return Vec::new() };
    let mut out = Vec::new();
    for raw in &context.mentioned_jid {
        if raw.is_empty() {
            continue;
        }
        let jid = AppJid::new(raw.clone()).bare();
        if !out.contains(&jid) {
            out.push(jid);
        }
    }
    out
}

pub(super) fn quoted_label(message: &wa::Message) -> String {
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
pub(super) fn own_jid(client: &Client, chat: &Jid) -> Option<String> {
    let own = if chat.is_group() { client.lid().or_else(|| client.pn()) } else { client.pn() };
    own.map(|j| j.to_non_ad_string())
}

pub(super) fn quote_context(client: &Client, chat: &Jid, q: &QuoteTarget) -> wa::ContextInfo {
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

pub(super) fn message_key(client: &Client, chat: &Jid, target: &QuoteTarget) -> wa::MessageKey {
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

pub(super) async fn convert_live(client: &Client, info: &MessageInfo, message: &wa::Message) -> Option<WaMessage> {
    let src = &info.source;
    if !events::wanted_chat(&src.chat) {
        return None;
    }
    let chat = events::chat_key(client, &src.chat).await;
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
        mentions: mentions_of(message),
        reactions: Vec::new(),
        link,
        deleted: false,
    })
}

pub(super) async fn convert_history(
    client: &Client,
    history: &wa::HistorySync,
) -> (Vec<HistoryChat>, Vec<(AppJid, String)>) {
    use wa::web_message_info::Status;

    let mut chats = Vec::new();
    for conv in &history.conversations {
        let Ok(jid) = conv.id.parse::<Jid>() else { continue };
        if !events::wanted_chat(&jid) {
            continue;
        }
        let chat = match conv.pn_jid.as_deref() {
            Some(pn) if jid.is_lid() => events::chat_key_str(client, pn).await,
            _ => events::chat_key(client, &jid).await,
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
                        mentions: Vec::new(),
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
                mentions: mentions_of(message),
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
    events::debug_names("pushname", &push_names);
    let conv_names: Vec<_> = chats
        .iter()
        .filter_map(|c| Some((c.chat.clone(), c.name.clone()?)))
        .collect();
    events::debug_names("conversation", &conv_names);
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

    #[test]
    fn mentions_of_reads_and_dedups_context() {
        let ext = wa::Message {
            extended_text_message: MessageField::some(wa::message::ExtendedTextMessage {
                text: Some("hi @919876543210 and @123456789012345".into()),
                context_info: MessageField::some(wa::ContextInfo {
                    mentioned_jid: vec![
                        "919876543210:4@s.whatsapp.net".into(),
                        String::new(),
                        "919876543210@s.whatsapp.net".into(),
                        "123456789012345@lid".into(),
                    ],
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            mentions_of(&ext),
            vec![
                AppJid::new("919876543210@s.whatsapp.net"),
                AppJid::new("123456789012345@lid"),
            ]
        );

        let img = wa::Message {
            image_message: MessageField::some(wa::message::ImageMessage {
                caption: Some("look @15551234567".into()),
                context_info: MessageField::some(wa::ContextInfo {
                    mentioned_jid: vec!["15551234567@s.whatsapp.net".into()],
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(mentions_of(&img), vec![AppJid::new("15551234567@s.whatsapp.net")]);

        assert!(mentions_of(&wa::Message::text("no context")).is_empty());
    }
}
