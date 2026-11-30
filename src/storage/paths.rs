//! Filesystem layout under Application Support/celer.

use std::path::PathBuf;

use crate::domain::model::{Jid, Media, MediaKind, MessageId};

pub fn data_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let support = home.join("Library/Application Support");
        let dir = support.join("celer");
        adopt_legacy_dir(&support.join("wpui"), &dir);
        let _ = std::fs::create_dir_all(&dir);
        dir
    })
    .clone()
}

/// The app was called WPUI before it was Celer. Move the old data folder
/// (linked session, chats, media) to the new name so nobody has to link
/// again. Does nothing once `new` exists.
fn adopt_legacy_dir(legacy: &std::path::Path, new: &std::path::Path) {
    if new.exists() || !legacy.is_dir() {
        return;
    }
    if let Err(e) = std::fs::rename(legacy, new) {
        eprintln!("celer: couldn't move {} to {}: {e}", legacy.display(), new.display());
    }
}

/// An id or name made safe to use as a file or folder name.
pub fn safe_name(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect()
}

/// `~/Library/Application Support/celer/media/<what>/<folder>/`, created on demand.
fn media_folder(what: &str, folder: &str) -> PathBuf {
    let dir = data_dir().join("media").join(what).join(safe_name(folder));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// A chat's media folder: `media/<what>/<chat>/`.
pub fn media_dir(what: &str, chat: &Jid) -> PathBuf {
    media_folder(what, chat.as_str())
}

/// Our copies of GIFs and stickers kept for re-sending: `media/files/saved/`.
pub fn saved_media_dir() -> PathBuf {
    media_folder("files", "saved")
}

/// A file-system-safe version of a message id.
pub fn file_stem(id: &MessageId) -> String {
    safe_name(id.as_str())
}

/// Where a message's downloaded media file lives.
pub fn media_file_path(chat: &Jid, id: &MessageId, media: &Media) -> PathBuf {
    let ext = media
        .file_name
        .as_deref()
        .and_then(|n| n.rsplit_once('.').map(|(_, e)| e.to_lowercase()))
        .filter(|e| e.len() <= 5 && e.chars().all(|c| c.is_ascii_alphanumeric()))
        .or_else(|| media.mimetype.as_deref().and_then(ext_for_mime).map(str::to_string))
        .unwrap_or_else(|| "bin".into());
    media_dir("files", chat).join(format!("{}.{ext}", file_stem(id)))
}

/// How a file picked for sending goes out: photos and MP4s as media,
/// everything else as a document.
pub fn kind_for_path(path: &std::path::Path) -> MediaKind {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "webp" => MediaKind::Image,
        "mp4" | "m4v" => MediaKind::Video,
        _ => MediaKind::Document,
    }
}

pub fn mime_for_path(path: &std::path::Path) -> String {
    mime_guess::from_path(path).first_or_octet_stream().essence_str().to_string()
}

fn ext_for_mime(mime: &str) -> Option<&'static str> {
    let mime = mime.split(';').next()?.trim();
    let exts = mime_guess::get_mime_extensions_str(mime)?;
    // Prefer the short forms WhatsApp and macOS expect over obscure aliases
    // (mime_guess lists "jfif" before "jpg", "mp4a" for audio/mp4, etc.).
    const PREFERRED: &[&str] = &[
        "jpg", "png", "webp", "gif", "mp4", "3gp", "mov", "ogg", "mp3", "m4a", "aac", "pdf",
    ];
    for preferred in PREFERRED {
        if exts.iter().any(|e| e == preferred) {
            return Some(preferred);
        }
    }
    exts.first().copied()
}

pub(crate) fn db_path() -> PathBuf {
    data_dir().join("chats.db")
}

pub(crate) fn json_legacy_path() -> PathBuf {
    data_dir().join("chats.json")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::model::MessageId;
    use std::path::Path;

    fn mid(s: &str) -> MessageId {
        MessageId::new(s)
    }

    #[test]
    fn adopt_legacy_dir_moves_old_data_once() {
        let root = tempfile::tempdir().unwrap();
        let legacy = root.path().join("wpui");
        let new = root.path().join("celer");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("whatsapp.db"), b"session").unwrap();

        adopt_legacy_dir(&legacy, &new);
        assert!(!legacy.exists());
        assert_eq!(std::fs::read(new.join("whatsapp.db")).unwrap(), b"session");

        // An existing new folder is never overwritten.
        std::fs::create_dir_all(&legacy).unwrap();
        adopt_legacy_dir(&legacy, &new);
        assert!(legacy.exists());
        assert_eq!(std::fs::read(new.join("whatsapp.db")).unwrap(), b"session");
    }

    #[test]
    fn file_stem_sanitizes() {
        assert_eq!(file_stem(&mid("123@s.whatsapp.net")), "123_s_whatsapp_net");
        assert_eq!(file_stem(&mid("ab-cd")), "ab_cd");
    }

    #[test]
    fn kind_and_mime_for_path() {
        assert_eq!(kind_for_path(Path::new("a.jpg")), MediaKind::Image);
        assert_eq!(kind_for_path(Path::new("a.JPEG")), MediaKind::Image);
        assert_eq!(kind_for_path(Path::new("a.mp4")), MediaKind::Video);
        assert_eq!(kind_for_path(Path::new("a.m4v")), MediaKind::Video);
        assert_eq!(kind_for_path(Path::new("a.pdf")), MediaKind::Document);
        assert_eq!(mime_for_path(Path::new("x.png")), "image/png");
        assert_eq!(mime_for_path(Path::new("x.mp4")), "video/mp4");
    }
}
