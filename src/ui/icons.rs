//! SVG icons, embedded in the binary.
//!
//! The artwork follows Lucide (ISC licence): 24×24, 2px round strokes. GPUI
//! renders an SVG as a mask, so an icon takes its colour from `text_color`.

use std::borrow::Cow;

use gpui::{AssetSource, Pixels, SharedString, Svg, prelude::*, svg};

macro_rules! icons {
    ($($variant:ident => $file:literal),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Icon { $($variant),* }

        impl Icon {
            pub fn path(self) -> &'static str {
                match self { $(Icon::$variant => concat!("icons/", $file, ".svg")),* }
            }
        }

        fn embedded(path: &str) -> Option<&'static [u8]> {
            match path {
                $(concat!("icons/", $file, ".svg") => {
                    Some(include_bytes!(concat!("../../assets/icons/", $file, ".svg")))
                })*
                _ => None,
            }
        }

        const ALL_PATHS: &[&str] = &[$(concat!("icons/", $file, ".svg")),*];
    };
}

icons! {
    Alert => "alert",
    Check => "check",
    CheckCheck => "check-check",
    Clock => "clock",
    Download => "download",
    File => "file",
    Image => "image",
    Loader => "loader",
    LogOut => "log-out",
    MapPin => "map-pin",
    MessageCircle => "message-circle",
    Mic => "mic",
    Play => "play",
    Search => "search",
    Send => "send",
    Sticker => "sticker",
    Video => "video",
    Smile => "smile",
    Plus => "plus",
    Copy => "copy",
    Settings => "settings",
    User => "user",
    Bell => "bell",
    HardDrive => "hard-drive",
    Palette => "palette",
    Ban => "ban",
    Trash => "trash",
    ChevronLeft => "chevron-left",
    ChevronRight => "chevron-right",
    Pause => "pause",
    Reply => "reply",
    X => "x",
    Paperclip => "paperclip",
    Users => "users",
    UserPlus => "user-plus",
    UserMinus => "user-minus",
    Link => "link",
    Pencil => "pencil",
    Shield => "shield",
    SquarePen => "square-pen",
    ArrowLeft => "arrow-left",
}

/// An icon at `size`, coloured by the caller with `.text_color(…)`.
pub fn icon(icon: Icon, size: impl Into<Pixels>) -> Svg {
    svg().path(icon.path()).size(size.into()).flex_none()
}

/// Serves the embedded icons to GPUI.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        Ok(embedded(path).map(Cow::Borrowed))
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(ALL_PATHS
            .iter()
            .filter(|p| p.starts_with(path))
            .map(|p| SharedString::from(*p))
            .collect())
    }
}
