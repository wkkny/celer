//! Named color themes (VS Code–style packs) plus chat wallpaper presets.
//!
//! Colours are read through helpers during rendering; `apply` installs the
//! active pack (the app calls it at the top of every frame).

use std::sync::RwLock;

use gpui::{Rgba, rgb, rgba};

/// Light vs dark family — used for wallpaper dimming and system follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeKind {
    Light,
    Dark,
}

/// Every UI color role Celer draws with.
#[derive(Clone, Copy, Debug)]
pub struct ThemeTokens {
    pub accent: u32,
    pub accent_dark: u32,
    pub accent_soft_alpha: f32,
    pub sidebar_bg: u32,
    pub surface: u32,
    pub page_bg: u32,
    pub panel_header_bg: u32,
    pub search_bg: u32,
    pub row_hover: u32,
    pub row_selected: u32,
    pub divider: u32,
    pub text_primary: u32,
    pub text_secondary: u32,
    pub bubble_in: u32,
    pub tick_read: u32,
    pub date_chip: u32,
    pub placeholder: u32,
    pub overlay_soft: u32,
    pub overlay_hover: u32,
    pub disabled: u32,
    pub link: u32,
    pub danger: u32,
    pub danger_soft: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub id: &'static str,
    pub name: &'static str,
    pub kind: ThemeKind,
    pub tokens: ThemeTokens,
}

/// Chat wallpaper colours: (name, light, dark).
pub const WALLPAPERS: [(&str, u32, u32); 7] = [
    ("Default", 0xefeae2, 0x0b141a),
    ("Mint", 0xd9f2e6, 0x0d2620),
    ("Sky", 0xdbeafe, 0x0e1c30),
    ("Lavender", 0xebe5fb, 0x1b1530),
    ("Blush", 0xfbe3e6, 0x2a1418),
    ("Slate", 0xe2e8f0, 0x141a22),
    ("Paper", 0xf7f6f2, 0x121212),
];

const WHATSAPP_LIGHT: ThemeTokens = ThemeTokens {
    accent: 0x00a884,
    accent_dark: 0x008069,
    accent_soft_alpha: 0.14,
    sidebar_bg: 0xffffff,
    surface: 0xffffff,
    page_bg: 0xf0f2f5,
    panel_header_bg: 0xf0f2f5,
    search_bg: 0xf0f2f5,
    row_hover: 0xf5f6f6,
    row_selected: 0xf0f2f5,
    divider: 0xe9edef,
    text_primary: 0x111b21,
    text_secondary: 0x667781,
    bubble_in: 0xffffff,
    tick_read: 0x53bdeb,
    date_chip: 0xffffffe6,
    placeholder: 0x8696a0,
    overlay_soft: 0x0000000d,
    overlay_hover: 0x00000012,
    disabled: 0xb4c0c6,
    link: 0x027eb5,
    danger: 0xdc2626,
    danger_soft: 0xfee2e2ff,
};

const WHATSAPP_DARK: ThemeTokens = ThemeTokens {
    accent: 0x00a884,
    accent_dark: 0x00a884,
    accent_soft_alpha: 0.22,
    sidebar_bg: 0x111b21,
    surface: 0x202c33,
    page_bg: 0x0b141a,
    panel_header_bg: 0x202c33,
    search_bg: 0x202c33,
    row_hover: 0x202c33,
    row_selected: 0x2a3942,
    divider: 0x2a3942,
    text_primary: 0xe9edef,
    text_secondary: 0x8696a0,
    bubble_in: 0x202c33,
    tick_read: 0x53bdeb,
    date_chip: 0x182229e6,
    placeholder: 0x8696a0,
    overlay_soft: 0xffffff0f,
    overlay_hover: 0xffffff14,
    disabled: 0x3b4a54,
    link: 0x53bdeb,
    danger: 0xf87171,
    danger_soft: 0x7f1d1d66,
};

/// Built-in color themes, shown in Settings and ⌘K.
pub const THEMES: &[Theme] = &[
    Theme {
        id: "whatsapp-light",
        name: "WhatsApp Light",
        kind: ThemeKind::Light,
        tokens: WHATSAPP_LIGHT,
    },
    Theme {
        id: "whatsapp-dark",
        name: "WhatsApp Dark",
        kind: ThemeKind::Dark,
        tokens: WHATSAPP_DARK,
    },
    Theme {
        id: "midnight",
        name: "Midnight",
        kind: ThemeKind::Dark,
        tokens: ThemeTokens {
            accent: 0x7c9cff,
            accent_dark: 0x7c9cff,
            accent_soft_alpha: 0.22,
            sidebar_bg: 0x0d1117,
            surface: 0x161b22,
            page_bg: 0x010409,
            panel_header_bg: 0x161b22,
            search_bg: 0x21262d,
            row_hover: 0x21262d,
            row_selected: 0x30363d,
            divider: 0x30363d,
            text_primary: 0xe6edf3,
            text_secondary: 0x8b949e,
            bubble_in: 0x161b22,
            tick_read: 0x79c0ff,
            date_chip: 0x21262de6,
            placeholder: 0x8b949e,
            overlay_soft: 0xffffff0f,
            overlay_hover: 0xffffff14,
            disabled: 0x484f58,
            link: 0x79c0ff,
            danger: 0xff7b72,
            danger_soft: 0xda363366,
        },
    },
    Theme {
        id: "nord",
        name: "Nord",
        kind: ThemeKind::Dark,
        tokens: ThemeTokens {
            accent: 0x88c0d0,
            accent_dark: 0x88c0d0,
            accent_soft_alpha: 0.22,
            sidebar_bg: 0x2e3440,
            surface: 0x3b4252,
            page_bg: 0x242933,
            panel_header_bg: 0x3b4252,
            search_bg: 0x434c5e,
            row_hover: 0x434c5e,
            row_selected: 0x4c566a,
            divider: 0x4c566a,
            text_primary: 0xeceff4,
            text_secondary: 0xd8dee9,
            bubble_in: 0x3b4252,
            tick_read: 0x81a1c1,
            date_chip: 0x434c5ee6,
            placeholder: 0xd8dee9,
            overlay_soft: 0xffffff12,
            overlay_hover: 0xffffff18,
            disabled: 0x616e88,
            link: 0x81a1c1,
            danger: 0xbf616a,
            danger_soft: 0xbf616a55,
        },
    },
    Theme {
        id: "solarized-dark",
        name: "Solarized Dark",
        kind: ThemeKind::Dark,
        tokens: ThemeTokens {
            accent: 0x268bd2,
            accent_dark: 0x268bd2,
            accent_soft_alpha: 0.22,
            sidebar_bg: 0x002b36,
            surface: 0x073642,
            page_bg: 0x001f27,
            panel_header_bg: 0x073642,
            search_bg: 0x094352,
            row_hover: 0x094352,
            row_selected: 0x586e75,
            divider: 0x586e75,
            text_primary: 0xfdf6e3,
            text_secondary: 0x93a1a1,
            bubble_in: 0x073642,
            tick_read: 0x2aa198,
            date_chip: 0x073642e6,
            placeholder: 0x839496,
            overlay_soft: 0xffffff10,
            overlay_hover: 0xffffff16,
            disabled: 0x657b83,
            link: 0x2aa198,
            danger: 0xdc322f,
            danger_soft: 0xdc322f55,
        },
    },
    Theme {
        id: "solarized-light",
        name: "Solarized Light",
        kind: ThemeKind::Light,
        tokens: ThemeTokens {
            accent: 0x268bd2,
            accent_dark: 0x1a6da8,
            accent_soft_alpha: 0.14,
            sidebar_bg: 0xfdf6e3,
            surface: 0xeee8d5,
            page_bg: 0xf5efdc,
            panel_header_bg: 0xeee8d5,
            search_bg: 0xe7e0cc,
            row_hover: 0xe7e0cc,
            row_selected: 0xd6cfc0,
            divider: 0xd6cfc0,
            text_primary: 0x073642,
            text_secondary: 0x657b83,
            bubble_in: 0xeee8d5,
            tick_read: 0x2aa198,
            date_chip: 0xeee8d5e6,
            placeholder: 0x93a1a1,
            overlay_soft: 0x0000000d,
            overlay_hover: 0x00000012,
            disabled: 0x93a1a1,
            link: 0x268bd2,
            danger: 0xdc322f,
            danger_soft: 0xfdf0ef,
        },
    },
    Theme {
        id: "high-contrast",
        name: "High Contrast",
        kind: ThemeKind::Dark,
        tokens: ThemeTokens {
            accent: 0xffff00,
            accent_dark: 0xffff00,
            accent_soft_alpha: 0.28,
            sidebar_bg: 0x000000,
            surface: 0x0a0a0a,
            page_bg: 0x000000,
            panel_header_bg: 0x0a0a0a,
            search_bg: 0x1a1a1a,
            row_hover: 0x1a1a1a,
            row_selected: 0x333333,
            divider: 0xffffff,
            text_primary: 0xffffff,
            text_secondary: 0xcccccc,
            bubble_in: 0x0a0a0a,
            tick_read: 0x00ffff,
            date_chip: 0x1a1a1ae6,
            placeholder: 0xaaaaaa,
            overlay_soft: 0xffffff18,
            overlay_hover: 0xffffff22,
            disabled: 0x666666,
            link: 0x00ffff,
            danger: 0xff0000,
            danger_soft: 0x66000099,
        },
    },
    Theme {
        id: "rose-pine",
        name: "Rosé Pine",
        kind: ThemeKind::Dark,
        tokens: ThemeTokens {
            accent: 0xebbcba,
            accent_dark: 0xebbcba,
            accent_soft_alpha: 0.22,
            sidebar_bg: 0x191724,
            surface: 0x1f1d2e,
            page_bg: 0x12101a,
            panel_header_bg: 0x1f1d2e,
            search_bg: 0x26233a,
            row_hover: 0x26233a,
            row_selected: 0x403d52,
            divider: 0x403d52,
            text_primary: 0xe0def4,
            text_secondary: 0x908caa,
            bubble_in: 0x1f1d2e,
            tick_read: 0x9ccfd8,
            date_chip: 0x26233ae6,
            placeholder: 0x6e6a86,
            overlay_soft: 0xffffff10,
            overlay_hover: 0xffffff16,
            disabled: 0x6e6a86,
            link: 0x9ccfd8,
            danger: 0xeb6f92,
            danger_soft: 0xeb6f9255,
        },
    },
];

pub const DEFAULT_LIGHT_ID: &str = "whatsapp-light";
pub const DEFAULT_DARK_ID: &str = "whatsapp-dark";

struct Active {
    kind: ThemeKind,
    tokens: ThemeTokens,
    wallpaper: usize,
}

impl Default for Active {
    fn default() -> Self {
        Self {
            kind: ThemeKind::Light,
            tokens: WHATSAPP_LIGHT,
            wallpaper: 0,
        }
    }
}

static ACTIVE: RwLock<Active> = RwLock::new(Active {
    kind: ThemeKind::Light,
    tokens: WHATSAPP_LIGHT,
    wallpaper: 0,
});

pub fn get(id: &str) -> Option<&'static Theme> {
    THEMES.iter().find(|t| t.id == id)
}

pub fn default_for_kind(kind: ThemeKind) -> &'static Theme {
    match kind {
        ThemeKind::Light => get(DEFAULT_LIGHT_ID).unwrap_or(&THEMES[0]),
        ThemeKind::Dark => get(DEFAULT_DARK_ID).unwrap_or(&THEMES[1]),
    }
}

/// Resolve which pack to use given settings + whether the OS is dark.
pub fn resolve(theme_id: &str, follow_system: bool, system_dark: bool) -> &'static Theme {
    if follow_system {
        return default_for_kind(if system_dark { ThemeKind::Dark } else { ThemeKind::Light });
    }
    get(theme_id).unwrap_or_else(|| default_for_kind(if system_dark { ThemeKind::Dark } else { ThemeKind::Light }))
}

/// Install the active palette for this frame.
pub fn apply(theme: &Theme, wallpaper: usize) {
    if let Ok(mut active) = ACTIVE.write() {
        active.kind = theme.kind;
        active.tokens = theme.tokens;
        active.wallpaper = wallpaper.min(WALLPAPERS.len() - 1);
    }
}

fn with_active<R>(f: impl FnOnce(&Active) -> R) -> R {
    f(&ACTIVE.read().unwrap_or_else(|e| e.into_inner()))
}

/// A wallpaper preset's colour in the current light/dark family.
pub fn wallpaper_preset(index: usize) -> Rgba {
    let (_, light, dark) = WALLPAPERS[index.min(WALLPAPERS.len() - 1)];
    with_active(|a| rgb(if a.kind == ThemeKind::Dark { dark } else { light }))
}

pub fn is_dark() -> bool {
    with_active(|a| a.kind == ThemeKind::Dark)
}

pub fn accent() -> Rgba {
    with_active(|a| rgb(a.tokens.accent))
}
pub fn accent_dark() -> Rgba {
    with_active(|a| rgb(a.tokens.accent_dark))
}
pub fn accent_soft() -> Rgba {
    with_active(|a| {
        let mut c = rgb(a.tokens.accent);
        c.a = a.tokens.accent_soft_alpha;
        c
    })
}

pub fn sidebar_bg() -> Rgba {
    with_active(|a| rgb(a.tokens.sidebar_bg))
}
pub fn surface() -> Rgba {
    with_active(|a| rgb(a.tokens.surface))
}
pub fn page_bg() -> Rgba {
    with_active(|a| rgb(a.tokens.page_bg))
}
pub fn panel_header_bg() -> Rgba {
    with_active(|a| rgb(a.tokens.panel_header_bg))
}
pub fn search_bg() -> Rgba {
    with_active(|a| rgb(a.tokens.search_bg))
}
pub fn row_hover() -> Rgba {
    with_active(|a| rgb(a.tokens.row_hover))
}
pub fn row_selected() -> Rgba {
    with_active(|a| rgb(a.tokens.row_selected))
}
pub fn divider() -> Rgba {
    with_active(|a| rgb(a.tokens.divider))
}
pub fn text_primary() -> Rgba {
    with_active(|a| rgb(a.tokens.text_primary))
}
pub fn text_secondary() -> Rgba {
    with_active(|a| rgb(a.tokens.text_secondary))
}
pub fn wallpaper() -> Rgba {
    with_active(|a| wallpaper_preset(a.wallpaper))
}
pub fn bubble_in() -> Rgba {
    with_active(|a| rgb(a.tokens.bubble_in))
}
pub fn tick_read() -> Rgba {
    with_active(|a| rgb(a.tokens.tick_read))
}
pub fn date_chip() -> Rgba {
    with_active(|a| rgba(a.tokens.date_chip))
}
pub fn placeholder() -> Rgba {
    with_active(|a| rgb(a.tokens.placeholder))
}
pub fn selection() -> Rgba {
    let mut c = accent();
    c.a = 0.25;
    c
}
pub fn overlay_soft() -> Rgba {
    with_active(|a| rgba(a.tokens.overlay_soft))
}
pub fn overlay_hover() -> Rgba {
    with_active(|a| rgba(a.tokens.overlay_hover))
}
#[allow(dead_code)]
pub fn disabled() -> Rgba {
    with_active(|a| rgb(a.tokens.disabled))
}
pub fn link() -> Rgba {
    with_active(|a| rgb(a.tokens.link))
}
pub fn danger() -> Rgba {
    with_active(|a| rgb(a.tokens.danger))
}
pub fn danger_soft() -> Rgba {
    with_active(|a| rgba(a.tokens.danger_soft))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_and_default_for_kind() {
        let light = get(DEFAULT_LIGHT_ID).unwrap();
        assert_eq!(light.id, DEFAULT_LIGHT_ID);
        assert_eq!(light.kind, ThemeKind::Light);
        let dark = get(DEFAULT_DARK_ID).unwrap();
        assert_eq!(dark.kind, ThemeKind::Dark);
        assert!(get("nope").is_none());
        assert_eq!(default_for_kind(ThemeKind::Light).id, DEFAULT_LIGHT_ID);
        assert_eq!(default_for_kind(ThemeKind::Dark).id, DEFAULT_DARK_ID);
    }

    #[test]
    fn resolve_follow_system_and_fallback() {
        assert_eq!(resolve("midnight", true, false).id, DEFAULT_LIGHT_ID);
        assert_eq!(resolve("midnight", true, true).id, DEFAULT_DARK_ID);
        assert_eq!(resolve("midnight", false, true).id, "midnight");
        assert_eq!(resolve("missing", false, true).id, DEFAULT_DARK_ID);
        assert_eq!(resolve("missing", false, false).id, DEFAULT_LIGHT_ID);
    }
}
