//! Colour palette, with light and dark variants and a choice of accent.
//!
//! Colours are read through these functions during rendering; `set` switches
//! the active palette (the app calls it at the top of every frame).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use gpui::{Rgba, rgb, rgba};

static DARK: AtomicBool = AtomicBool::new(false);
static ACCENT: AtomicUsize = AtomicUsize::new(0);

/// (name, accent, darker accent) the user can pick from.
pub const ACCENTS: [(&str, u32, u32); 5] = [
    ("Green", 0x00a884, 0x008069),
    ("Blue", 0x3b82f6, 0x2563eb),
    ("Purple", 0x8b5cf6, 0x7c3aed),
    ("Rose", 0xe11d48, 0xbe123c),
    ("Amber", 0xd97706, 0xb45309),
];

pub fn set(dark: bool, accent: usize) {
    DARK.store(dark, Ordering::Relaxed);
    ACCENT.store(accent.min(ACCENTS.len() - 1), Ordering::Relaxed);
}

pub fn is_dark() -> bool {
    DARK.load(Ordering::Relaxed)
}

fn pick(light: u32, dark: u32) -> Rgba {
    rgb(if is_dark() { dark } else { light })
}

fn pick_a(light: u32, dark: u32) -> Rgba {
    rgba(if is_dark() { dark } else { light })
}

pub fn accent() -> Rgba {
    rgb(ACCENTS[ACCENT.load(Ordering::Relaxed)].1)
}
pub fn accent_dark() -> Rgba {
    // Darker for text on light backgrounds; the plain accent reads better on dark.
    if is_dark() { accent() } else { rgb(ACCENTS[ACCENT.load(Ordering::Relaxed)].2) }
}
/// A faint wash of the accent (selected chips, your reactions, drop target).
pub fn accent_soft() -> Rgba {
    let mut c = accent();
    c.a = if is_dark() { 0.22 } else { 0.14 };
    c
}

pub fn sidebar_bg() -> Rgba {
    pick(0xffffff, 0x111b21)
}
/// Cards, popovers, the message box: whatever sits on top of a background.
pub fn surface() -> Rgba {
    pick(0xffffff, 0x202c33)
}
/// Behind grouped cards (Settings), a step darker than the cards.
pub fn page_bg() -> Rgba {
    pick(0xf0f2f5, 0x0b141a)
}
pub fn panel_header_bg() -> Rgba {
    pick(0xf0f2f5, 0x202c33)
}
pub fn search_bg() -> Rgba {
    pick(0xf0f2f5, 0x202c33)
}
pub fn row_hover() -> Rgba {
    pick(0xf5f6f6, 0x202c33)
}
pub fn row_selected() -> Rgba {
    pick(0xf0f2f5, 0x2a3942)
}
pub fn divider() -> Rgba {
    pick(0xe9edef, 0x2a3942)
}
pub fn text_primary() -> Rgba {
    pick(0x111b21, 0xe9edef)
}
pub fn text_secondary() -> Rgba {
    pick(0x667781, 0x8696a0)
}
pub fn wallpaper() -> Rgba {
    pick(0xefeae2, 0x0b141a)
}
pub fn bubble_in() -> Rgba {
    pick(0xffffff, 0x202c33)
}
pub fn tick_read() -> Rgba {
    rgb(0x53bdeb)
}
pub fn date_chip() -> Rgba {
    pick_a(0xffffffe6, 0x182229e6)
}
pub fn placeholder() -> Rgba {
    rgb(0x8696a0)
}
pub fn selection() -> Rgba {
    let mut c = accent();
    c.a = 0.25;
    c
}
/// Subtle tint for nested boxes (quotes, file cards) on light or dark.
pub fn overlay_soft() -> Rgba {
    pick_a(0x0000_000d, 0xffffff_0f)
}
pub fn overlay_hover() -> Rgba {
    pick_a(0x0000_0012, 0xffffff_14)
}
pub fn disabled() -> Rgba {
    pick(0xb4c0c6, 0x3b4a54)
}
pub fn link() -> Rgba {
    pick(0x027eb5, 0x53bdeb)
}
pub fn danger() -> Rgba {
    pick(0xdc2626, 0xf87171)
}
pub fn danger_soft() -> Rgba {
    pick_a(0xfee2e2ff, 0x7f1d1d66)
}
