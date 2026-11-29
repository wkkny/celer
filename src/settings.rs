//! User preferences, saved as `settings.json` next to the chat store.

use serde::{Deserialize, Serialize};

use crate::data;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextSize {
    Small,
    #[default]
    Default,
    Large,
}

impl TextSize {
    /// Base font size; GPUI's text sizes are relative to it.
    pub fn rem(self) -> f32 {
        match self {
            TextSize::Small => 14.,
            TextSize::Default => 16.,
            TextSize::Large => 17.5,
        }
    }
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub theme: ThemeMode,
    /// Index into `theme::ACCENTS`.
    #[serde(default)]
    pub accent: usize,
    #[serde(default)]
    pub text_size: TextSize,
    #[serde(default = "yes")]
    pub auto_photos: bool,
    #[serde(default = "yes")]
    pub auto_stickers: bool,
    #[serde(default = "yes")]
    pub auto_gifs: bool,
    #[serde(default = "yes")]
    pub notifications: bool,
    #[serde(default = "yes")]
    pub notification_sound: bool,
    /// Show the message text in notifications (off: "New message").
    #[serde(default = "yes")]
    pub notification_preview: bool,
}

impl Default for Settings {
    fn default() -> Self {
        serde_json::from_str("{}").expect("defaults")
    }
}

impl Settings {
    fn path() -> std::path::PathBuf {
        data::data_dir().join("settings.json")
    }

    pub fn load() -> Self {
        std::fs::read(Self::path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(bytes) = serde_json::to_vec_pretty(self) {
            let _ = std::fs::write(Self::path(), bytes);
        }
    }

    pub fn auto_download(&self, kind: data::MediaKind) -> bool {
        match kind {
            data::MediaKind::Image => self.auto_photos,
            data::MediaKind::Sticker => self.auto_stickers,
            data::MediaKind::Gif => self.auto_gifs,
            _ => false,
        }
    }
}
