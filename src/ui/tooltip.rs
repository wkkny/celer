//! Hover tooltips via gpui-component [`Tooltip`].

use gpui::{AnyView, App, FontWeight, IntoElement, ParentElement, SharedString, Styled, Window, div, px, rgb, rgba};
use gpui_kit::component::tooltip::Tooltip;

fn shortcut_chip(key: SharedString) -> impl IntoElement {
    div()
        .px(px(5.))
        .rounded(px(4.))
        .bg(rgba(0xffffff_1f))
        .text_color(rgba(0xffffff_cc))
        .child(key)
}

/// A tooltip with just a label.
pub fn tip(label: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let label = label.into();
    move |window, cx| Tooltip::new(label.clone()).build(window, cx)
}

/// A tooltip with a label and a keyboard shortcut chip.
pub fn tip_key(
    label: impl Into<SharedString>,
    shortcut: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let label = label.into();
    let shortcut = shortcut.into();
    move |window, cx| {
        Tooltip::element({
            let label = label.clone();
            let shortcut = shortcut.clone();
            move |_, _| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().font_weight(FontWeight::MEDIUM).child(label.clone()))
                    .child(shortcut_chip(shortcut.clone()))
            }
        })
        .build(window, cx)
    }
}

/// A tooltip with a label and a line explaining what will happen.
pub fn tip_detail(
    label: impl Into<SharedString>,
    detail: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let label = label.into();
    let detail = detail.into();
    move |window, cx| {
        Tooltip::element({
            let label = label.clone();
            let detail = detail.clone();
            move |_, _| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .max_w(px(260.))
                    .child(div().font_weight(FontWeight::MEDIUM).text_color(rgb(0xffffff)).child(label.clone()))
                    .child(div().text_color(rgba(0xffffff_a6)).child(detail.clone()))
            }
        })
        .build(window, cx)
    }
}