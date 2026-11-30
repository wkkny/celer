//! Borderless gpui-component inputs matching Celer chrome.

use gpui::{App, Entity, Styled, Window};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};

use crate::ui::theme;

pub fn line(state: &Entity<InputState>) -> Input {
    // Force Celer foreground: kit Input defaults to ActiveTheme, which can stay
    // on light text colors while our chrome is dark (unreadable ⌘K field).
    Input::new(state)
        .appearance(false)
        .bordered(false)
        .w_full()
        .text_color(theme::text_primary())
}

pub fn area(state: &Entity<TextareaState>) -> Textarea {
    Textarea::new(state)
        .appearance(false)
        .bordered(false)
        .w_full()
        .text_color(theme::text_primary())
}

pub fn value(state: &Entity<InputState>, cx: &App) -> String {
    state.read(cx).value().to_string()
}

pub fn value_trimmed(state: &Entity<InputState>, cx: &App) -> String {
    state.read(cx).value().trim().to_string()
}

pub fn area_value_trimmed(state: &Entity<TextareaState>, cx: &App) -> String {
    state.read(cx).value().trim().to_string()
}

pub fn set_value(state: &Entity<InputState>, text: impl AsRef<str>, window: &mut Window, cx: &mut App) {
    state.update(cx, |s, cx| s.set_value(text.as_ref(), window, cx));
}

pub fn clear(state: &Entity<InputState>, window: &mut Window, cx: &mut App) {
    state.update(cx, |s, cx| s.clean(window, cx));
}

pub fn clear_area(state: &Entity<TextareaState>, window: &mut Window, cx: &mut App) {
    state.update(cx, |s, cx| s.clean(window, cx));
}

pub fn insert_area(state: &Entity<TextareaState>, text: &str, window: &mut Window, cx: &mut App) {
    state.update(cx, |s, cx| s.insert(text, window, cx));
}