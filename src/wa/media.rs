//! Uploads, downloads, and caches WhatsApp media files, thumbnails, and avatars.

use std::path::PathBuf;

use whatsapp_rust::prelude::*;

use crate::storage::paths;
use crate::domain::ids::{Jid as AppJid, MessageId};
use crate::domain::model::{Media, MediaKind, MediaSource};

use super::QuoteTarget;

fn avatar_dir() -> PathBuf {
    let dir = paths::data_dir().join("avatars");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Downloads a chat's preview-size profile picture into the avatar cache.
/// The file name includes WhatsApp's picture id, so a changed picture gets a
/// new path (GPUI caches images by path).
pub(super) async fn fetch_avatar(client: &Client, chat: &AppJid) -> Option<PathBuf> {
    let jid = chat.as_str().parse::<Jid>().ok()?;
    let picture = match client.contacts().get_profile_picture(&jid, true).await {
        Ok(Some(picture)) => picture,
        Ok(None) => return None,
        Err(e) => {
            eprintln!("celer: profile picture for {chat} failed: {e}");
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
            eprintln!("celer: downloading profile picture for {chat} failed: {e}");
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
    let mut kind = paths::kind_for_path(path);
    let mut prepared = Prepared {
        kind,
        mimetype: paths::mime_for_path(path),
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

pub(super) async fn send_media(
    client: &Client,
    chat: &AppJid,
    path: &std::path::Path,
    caption: Option<String>,
    quote: Option<&QuoteTarget>,
    mentions: &[AppJid],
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
    let context = match super::mention::send_context(client, &jid, quote, mentions) {
        Some(ctx) => MessageField::some(ctx),
        None => Default::default(),
    };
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

/// Sends a GIF or sticker from the library: re-uploads our copy when we have
/// one, otherwise forwards it by its existing CDN reference (like WhatsApp's
/// forward, no upload).
pub(super) async fn send_saved(client: &Client, chat: &AppJid, media: Media) -> Result<MessageId, String> {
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
        let dest = paths::saved_media_dir().join(format!("{hash}.{ext}"));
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

/// Saves an embedded thumbnail as `media/thumbs/<chat>/<name>.jpg`.
pub(super) fn save_thumbnail(chat: &AppJid, name: &str, bytes: &[u8]) -> Option<PathBuf> {
    if bytes.is_empty() {
        return None;
    }
    let path = paths::media_dir("thumbs", chat).join(format!("{}.jpg", paths::safe_name(name)));
    if !path.exists() {
        std::fs::write(&path, bytes).ok()?;
    }
    Some(path)
}

/// Downloads and decrypts one media file. At most a few run at once so a
/// freshly opened chat full of photos doesn't flood the connection.
pub(super) async fn download(client: &Client, kind: MediaKind, source: MediaSource, dest: PathBuf) -> Option<PathBuf> {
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
            eprintln!("celer: media download failed: {e}");
            None
        }
    }
}
