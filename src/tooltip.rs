//! Hover tooltips for icon-only buttons.
//!
//! `.tooltip(tip("New chat"))` on any element with an id; `tip_key` adds a
//! keyboard shortcut chip and `tip_detail` a second, explanatory line. GPUI
//! shows the tooltip after a short hover delay, near the pointer.

use gpui::{
    AnyView, App, AppContext, Context, FontWeight, IntoElement, ParentElement, Render, SharedString, Styled, Window,
    div, prelude::FluentBuilder, px, rgb, rgba,
};

struct Tooltip {
    label: SharedString,
    shortcut: Option<SharedString>,
    detail: Option<SharedString>,
}

impl Render for Tooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .max_w(px(260.))
            .px(px(10.))
            .py(px(6.))
            .rounded_lg()
            .bg(rgb(0x1f2326))
            .border_1()
            .border_color(rgba(0xffffff_14))
            .shadow_lg()
            .text_xs()
            .text_color(rgb(0xffffff))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().font_weight(FontWeight::MEDIUM).child(self.label.clone()))
                    .when_some(self.shortcut.clone(), |el, key| {
                        el.child(
                            div()
                                .px(px(5.))
                                .rounded(px(4.))
                                .bg(rgba(0xffffff_1f))
                                .text_color(rgba(0xffffff_cc))
                                .child(key),
                        )
                    }),
            )
            .when_some(self.detail.clone(), |el, detail| el.child(div().text_color(rgba(0xffffff_a6)).child(detail)))
    }
}

fn build(
    label: SharedString,
    shortcut: Option<SharedString>,
    detail: Option<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |_, cx| {
        cx.new(|_| Tooltip { label: label.clone(), shortcut: shortcut.clone(), detail: detail.clone() }).into()
    }
}

/// A tooltip with just a label.
pub fn tip(label: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    build(label.into(), None, None)
}

/// A tooltip with a label and a keyboard shortcut chip.
pub fn tip_key(
    label: impl Into<SharedString>,
    shortcut: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    build(label.into(), Some(shortcut.into()), None)
}

/// A tooltip with a label and a line explaining what will happen.
pub fn tip_detail(
    label: impl Into<SharedString>,
    detail: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    build(label.into(), None, Some(detail.into()))
}
