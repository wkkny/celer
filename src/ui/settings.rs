//! User preferences, saved as `settings.json` next to the chat store.

use serde::{Deserialize, Serialize};

use crate::storage::paths;
use crate::ui::theme;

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

fn own_channel() -> crate::domain::update::Channel {
    crate::domain::update::BuildInfo::current().channel
}

fn yes() -> bool {
    true
}

fn default_theme_id() -> String {
    theme::DEFAULT_LIGHT_ID.to_string()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// Built-in color theme id (see `theme::THEMES`).
    #[serde(default = "default_theme_id")]
    pub theme_id: String,
    /// When true, ignore `theme_id` and use WhatsApp Light/Dark from the OS.
    #[serde(default = "yes")]
    pub follow_system: bool,
    #[serde(default)]
    pub text_size: TextSize,
    /// Chat background: a colour preset (index into `theme::WALLPAPERS`)…
    #[serde(default)]
    pub wallpaper: usize,
    /// …or a picture, copied into Celer's data folder.
    #[serde(default)]
    pub wallpaper_image: Option<std::path::PathBuf>,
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

    /// Which builds to update to. Until chosen, the channel this build came from.
    #[serde(default = "own_channel")]
    pub update_channel: crate::domain::update::Channel,
    /// Check for and download updates automatically.
    #[serde(default = "yes")]
    pub auto_update: bool,

    /// Legacy light/dark/system enum — migrated once into `theme_id` / `follow_system`.
    #[serde(default, rename = "theme")]
    legacy_theme: Option<LegacyThemeMode>,
    /// Legacy accent index — migrated once into a nearby pack.
    #[serde(default, rename = "accent")]
    legacy_accent: Option<usize>,
}

/// Old `ThemeMode` values still present in settings.json files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
enum LegacyThemeMode {
    System,
    Light,
    Dark,
}

impl Default for Settings {
    fn default() -> Self {
        serde_json::from_str("{}").expect("defaults")
    }
}

impl Settings {
    fn path() -> std::path::PathBuf {
        paths::data_dir().join("settings.json")
    }

    pub fn load() -> Self {
        let mut settings: Self = std::fs::read(Self::path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if settings.migrate_legacy() {
            settings.save();
        }
        if theme::get(&settings.theme_id).is_none() {
            settings.theme_id = default_theme_id();
        }
        settings
    }

    /// Maps pre-theme-pack settings onto `theme_id` / `follow_system`.
    fn migrate_legacy(&mut self) -> bool {
        let Some(mode) = self.legacy_theme.take() else {
            // Accent alone without theme: only rewrite if we still have a raw accent
            // and theme_id is still the serde default from an old file that only had accent.
            if self.legacy_accent.take().is_some() {
                // No theme enum — leave theme_id as-is.
                return true;
            }
            return false;
        };
        let accent = self.legacy_accent.take().unwrap_or(0);
        match mode {
            LegacyThemeMode::System => {
                self.follow_system = true;
                self.theme_id = theme::DEFAULT_LIGHT_ID.into();
            }
            LegacyThemeMode::Light => {
                self.follow_system = false;
                self.theme_id = match accent {
                    1 => "solarized-light", // blue-ish
                    _ => theme::DEFAULT_LIGHT_ID,
                }
                .into();
            }
            LegacyThemeMode::Dark => {
                self.follow_system = false;
                self.theme_id = match accent {
                    1 => "midnight",       // blue
                    2 => "nord",           // purple-ish cool
                    3 => "rose-pine",      // rose
                    4 => "solarized-dark", // amber → warm solarized
                    _ => theme::DEFAULT_DARK_ID,
                }
                .into();
            }
        }
        true
    }

    pub fn save(&self) {
        // Don't write legacy fields back.
        #[derive(Serialize)]
        struct Out<'a> {
            theme_id: &'a str,
            follow_system: bool,
            text_size: TextSize,
            wallpaper: usize,
            wallpaper_image: &'a Option<std::path::PathBuf>,
            auto_photos: bool,
            auto_stickers: bool,
            auto_gifs: bool,
            notifications: bool,
            notification_sound: bool,
            notification_preview: bool,
        }
        let out = Out {
            theme_id: &self.theme_id,
            follow_system: self.follow_system,
            text_size: self.text_size,
            wallpaper: self.wallpaper,
            wallpaper_image: &self.wallpaper_image,
            auto_photos: self.auto_photos,
            auto_stickers: self.auto_stickers,
            auto_gifs: self.auto_gifs,
            notifications: self.notifications,
            notification_sound: self.notification_sound,
            notification_preview: self.notification_preview,
        };
        if let Ok(bytes) = serde_json::to_vec_pretty(&out) {
            let _ = std::fs::write(Self::path(), bytes);
        }
    }

    pub fn auto_download(&self, kind: crate::domain::model::MediaKind) -> bool {
        match kind {
            crate::domain::model::MediaKind::Image => self.auto_photos,
            crate::domain::model::MediaKind::Sticker => self.auto_stickers,
            crate::domain::model::MediaKind::Gif => self.auto_gifs,
            _ => false,
        }
    }

    /// Active pack for the current OS appearance.
    pub fn resolved_theme(&self, system_dark: bool) -> &'static theme::Theme {
        theme::resolve(&self.theme_id, self.follow_system, system_dark)
    }

    pub fn set_theme(&mut self, id: &str) {
        if theme::get(id).is_some() {
            self.theme_id = id.to_string();
            self.follow_system = false;
        }
    }

    pub fn set_follow_system(&mut self, follow: bool) {
        self.follow_system = follow;
        if !follow && theme::get(&self.theme_id).is_none() {
            self.theme_id = default_theme_id();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::model::MediaKind;

    #[test]
    fn deserialize_empty_object_uses_defaults() {
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.theme_id, theme::DEFAULT_LIGHT_ID);
        assert!(s.follow_system);
        assert_eq!(s.text_size, TextSize::Default);
        assert_eq!(s.wallpaper, 0);
        assert!(s.wallpaper_image.is_none());
        assert!(s.auto_photos);
        assert!(s.auto_stickers);
        assert!(s.auto_gifs);
        assert!(s.notifications);
        assert!(s.notification_sound);
        assert!(s.notification_preview);
        assert_eq!(Settings::default(), s);
    }

    #[test]
    fn text_size_rem_and_auto_download() {
        assert_eq!(TextSize::Small.rem(), 14.);
        assert_eq!(TextSize::Default.rem(), 16.);
        assert_eq!(TextSize::Large.rem(), 17.5);

        let mut s = Settings::default();
        assert!(s.auto_download(MediaKind::Image));
        assert!(s.auto_download(MediaKind::Sticker));
        assert!(s.auto_download(MediaKind::Gif));
        assert!(!s.auto_download(MediaKind::Video));
        s.auto_photos = false;
        assert!(!s.auto_download(MediaKind::Image));
    }

    #[test]
    fn migrate_legacy_system_and_dark_accents() {
        let mut s: Settings = serde_json::from_str(r#"{"theme":"System"}"#).unwrap();
        assert!(s.migrate_legacy());
        assert!(s.follow_system);
        assert_eq!(s.theme_id, theme::DEFAULT_LIGHT_ID);

        let mut s: Settings = serde_json::from_str(r#"{"theme":"Dark","accent":1}"#).unwrap();
        assert!(s.migrate_legacy());
        assert!(!s.follow_system);
        assert_eq!(s.theme_id, "midnight");
    }
}
