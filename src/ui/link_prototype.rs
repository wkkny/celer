//! PROTOTYPE, throwaway: the minimal "Link your phone" page, two layouts.
//!
//! Every colour comes from the app theme (`theme::*`), so it follows the
//! user's light/dark theme and accent; nothing is hard-coded. The code sits
//! on the theme's own light tone, not stark white. Motion: a short staggered
//! entrance, the new code fading in, the code turning into a check when
//! scanned, then a plain spinner while chats load.
//!
//! Run `scripts/prototype-link.sh [H|I]`. Keys: ← / → layout, S simulate a
//! scan, R reset. WhatsApp is never started and no data is loaded or saved;
//! the codes are fake. Debug builds only.

use std::time::Duration;

use gpui::{Animation, AnimationExt, ElementId, Transformation, percentage};

use super::*;

pub(super) const VARIANTS: [(&str, &str); 2] = [("H", "Quiet"), ("I", "Typographic")];

/// How often the fake code refreshes (WhatsApp's are roughly this).
const REFRESH: Duration = Duration::from_secs(20);
/// The check shows this long before the spinner takes its place.
const LINKED_HOLD: Duration = Duration::from_millis(1400);
const CODE: f32 = 232.;

pub(super) struct LinkProto {
    variant: usize,
    /// Bumped on every code refresh and phase change: keys the animations.
    generation: u32,
    link: Link,
    phase: Phase,
    reduce_motion: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Code,
    Linked,
    Syncing,
}

/// `Some` when the prototype was asked for (debug builds only).
pub(super) fn requested() -> Option<LinkProto> {
    if !cfg!(debug_assertions) || std::env::var("CELER_PROTOTYPE").ok().as_deref() != Some("link") {
        return None;
    }
    let start = std::env::var("CELER_PROTOTYPE_VARIANT").ok();
    Some(LinkProto {
        variant: VARIANTS.iter().position(|(k, _)| Some(*k) == start.as_deref()).unwrap_or(0),
        generation: 0,
        link: fake_link(0),
        // For screenshots: start already scanned / syncing.
        phase: match std::env::var("CELER_PROTOTYPE_PHASE").ok().as_deref() {
            Some("linked") => Phase::Linked,
            Some("syncing") => Phase::Syncing,
            _ => Phase::Code,
        },
        reduce_motion: std::env::var("CELER_REDUCE_MOTION").is_ok()
            || objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion(),
    })
}

/// A real-looking QR code with nothing behind it; `n` makes each refresh differ.
pub(super) fn fake_link(n: u32) -> Link {
    let payload = format!("2@celer-prototype-{n:04}-not-a-real-session,AAAAAAAAAAAAAAAAAAAAAAAAAAAA");
    let qr = qrcode::QrCode::new(payload.as_bytes()).unwrap();
    let modules = qr.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect();
    Link::Qr { modules, width: qr.width() }
}

// ------------------------------------------------------------------ colour

fn luminance(c: Rgba) -> f32 {
    0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b
}

fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    Rgba { r: a.r + (b.r - a.r) * t, g: a.g + (b.g - a.g) * t, b: a.b + (b.b - a.b) * t, a: 1. }
}

/// The code's two colours, from the theme. Dark modules on the theme's
/// light tone (scanners need that polarity), softened a little towards the
/// dark one so it doesn't glare in a dark theme.
fn code_colours() -> (Rgba, Rgba) {
    let (a, b) = (theme::text_primary(), theme::page_bg());
    let (light, dark) = if luminance(a) > luminance(b) { (a, b) } else { (b, a) };
    (mix(light, dark, 0.16), dark)
}

// ------------------------------------------------------------------ motion

/// cubic-bezier(0.23, 1, 0.32, 1): a strong ease-out for entrances.
fn ease_out(t: f32) -> f32 {
    let (x1, y1, x2, y2) = (0.23, 1.0, 0.32, 1.0);
    let (cx, bx) = (3. * x1, 3. * (x2 - x1) - 3. * x1);
    let ax = 1. - cx - bx;
    let (cy, by) = (3. * y1, 3. * (y2 - y1) - 3. * y1);
    let ay = 1. - cy - by;
    let mut s = t;
    for _ in 0..8 {
        let fx = ((ax * s + bx) * s + cx) * s - t;
        let d = (3. * ax * s + 2. * bx) * s + cx;
        if d.abs() < 1e-5 {
            break;
        }
        s = (s - fx / d).clamp(0., 1.);
    }
    ((ay * s + by) * s + cy) * s
}

/// Entrance: fade in and rise 8 px after `delay_ms`, 300 ms ease-out.
/// Reduced motion: fade only.
fn rise<E: Styled + IntoElement + 'static>(el: E, id: impl Into<ElementId>, delay_ms: u64, still: bool) -> AnyElement {
    let total = delay_ms + 300;
    let start = delay_ms as f32 / total as f32;
    el.with_animation(
        id,
        Animation::new(Duration::from_millis(total))
            .with_easing(move |t| if t <= start { 0. } else { ease_out((t - start) / (1. - start)) }),
        move |el, t| {
            let el = el.opacity(t);
            if still { el } else { el.relative().top(px(8. * (1. - t))) }
        },
    )
    .into_any_element()
}

/// A short fade for swaps (new code, check, spinner): 200 ms ease-out.
fn fade<E: Styled + IntoElement + 'static>(el: E, id: impl Into<ElementId>) -> AnyElement {
    el.with_animation(id, Animation::new(Duration::from_millis(200)).with_easing(ease_out), |el, t| el.opacity(t))
        .into_any_element()
}

// ------------------------------------------------------------------ pieces

fn qr(link: &Link, size: f32, dark: Rgba) -> AnyElement {
    let Link::Qr { modules, width } = link else {
        return div().size(px(size)).into_any_element();
    };
    let cell = px((size / *width as f32).floor().max(2.));
    div()
        .flex_none()
        .children(modules.chunks(*width).map(|row| {
            div().flex().children(row.iter().map(|on| div().size(cell).when(*on, |el| el.bg(dark))))
        }))
        .into_any_element()
}

/// A plain spinner in the theme accent. Fast spin reads as fast loading.
fn spinner() -> impl IntoElement {
    icon(Icon::Loader, px(30.)).text_color(theme::accent()).with_animation(
        "spinner",
        Animation::new(Duration::from_millis(800)).repeat(),
        |svg, t| svg.with_transformation(Transformation::rotate(percentage(t))),
    )
}

fn disclaimer() -> impl IntoElement {
    div()
        .text_xs()
        .text_color(theme::text_secondary())
        .opacity(0.6)
        .child("Unofficial client. Linking may break WhatsApp's terms; accounts can be banned.")
}

impl Celer {
    /// Fake code refreshes, like WhatsApp's, so the refresh can be judged.
    pub(super) fn start_link_proto(&mut self, cx: &mut Context<Self>) {
        // For recordings: press S by itself after a moment.
        if let Some(ms) = std::env::var("CELER_PROTOTYPE_AUTOSCAN").ok().and_then(|v| v.parse::<u64>().ok()) {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(ms)).await;
                let _ = this.update(cx, |this, cx| this.proto_key("s", cx));
            })
            .detach();
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(REFRESH).await;
                let alive = this.update(cx, |this, cx| {
                    if let Some(p) = this.link_prototype.as_mut().filter(|p| p.phase == Phase::Code) {
                        p.generation += 1;
                        p.link = fake_link(p.generation);
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn proto_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(p) = self.link_prototype.as_mut() else { return };
        match key {
            "left" | "right" => p.variant = (p.variant + 1) % VARIANTS.len(),
            "s" if p.phase == Phase::Code => {
                p.phase = Phase::Linked;
                p.generation += 1;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(LINKED_HOLD).await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(p) = this.link_prototype.as_mut().filter(|p| p.phase == Phase::Linked) {
                            p.phase = Phase::Syncing;
                            p.generation += 1;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            "r" => {
                p.phase = Phase::Code;
                p.generation += 1;
                p.link = fake_link(p.generation);
            }
            _ => return,
        }
        cx.notify();
    }

    pub(super) fn render_link_prototype(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(p) = self.link_prototype.as_ref() else { return div().into_any_element() };
        let page = if p.variant == 0 { self.proto_quiet(p) } else { self.proto_typographic(p) };
        div()
            .id("link-prototype")
            .relative()
            .size_full()
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                let key = e.keystroke.key.clone();
                this.proto_key(&key, cx);
            }))
            .child(page)
            .child(self.proto_switcher(p, cx))
            .into_any_element()
    }

    /// Prototype controls (not part of the design).
    fn proto_switcher(&self, p: &LinkProto, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |id: &'static str, label: &'static str, key: &'static str| {
            div()
                .id(id)
                .px_3()
                .py_1()
                .rounded_full()
                .cursor_pointer()
                .hover(|s| s.bg(theme::overlay_hover()))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| this.proto_key(key, cx)))
        };
        let (key, name) = VARIANTS[p.variant];
        div().absolute().bottom(px(20.)).left_0().right_0().flex().justify_center().child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .rounded_full()
                .bg(theme::surface())
                .border_1()
                .border_color(theme::divider())
                .shadow_md()
                .text_sm()
                .text_color(theme::text_primary())
                .child(button("proto-prev", "←", "left"))
                .child(div().px_2().child(format!("PROTOTYPE  {key} · {name}")))
                .child(button("proto-next", "→", "right"))
                .child(div().w(px(1.)).h(px(16.)).bg(theme::divider()))
                .child(button("proto-scan", "Simulate scan (S)", "s"))
                .child(button("proto-reset", "Reset (R)", "r")),
        )
    }

    /// The code, then the check, then the spinner: one tile, same size
    /// throughout, so what you scanned is what confirms it.
    fn proto_tile(&self, p: &LinkProto) -> AnyElement {
        let (light, dark) = code_colours();
        let id = p.generation as usize;
        let tile = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(CODE + 32.))
            .rounded(px(16.));
        let tile = match p.phase {
            Phase::Code => tile.bg(light).child(fade(div().child(qr(&p.link, CODE, dark)), ("qr", id))),
            // After the scan the tile drops the light tone and blends into the page.
            Phase::Linked => tile.bg(theme::surface()).child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(theme::accent())
                    .child(icon(Icon::Check, px(36.)).text_color(theme::surface()))
                    // Grows from 90%, never from nothing.
                    .with_animation(("check", id), Animation::new(Duration::from_millis(260)).with_easing(ease_out), |el, t| {
                        el.size(px(76. + 8. * t)).opacity(t)
                    }),
            ),
            Phase::Syncing => tile.bg(theme::surface()).child(fade(div().child(spinner()), ("spin", id))),
        };
        // "New code in 15s" lives under the tile, and keeps its height
        // after the scan so nothing below moves.
        let caption = div().h(px(16.)).mt(px(12.)).text_xs().text_color(theme::text_secondary());
        let caption = if p.phase == Phase::Code {
            caption
                .with_animation(("count", id), Animation::new(REFRESH).with_easing(|t| t).with_max_fps(4.), |el, t| {
                    let left = (REFRESH.as_secs_f32() * (1. - t)).ceil().max(1.) as u32;
                    el.child(format!("New code in {left}s"))
                })
                .into_any_element()
        } else {
            caption.into_any_element()
        };
        div().flex().flex_col().items_center().child(tile).child(caption).into_any_element()
    }

    fn proto_text(p: &LinkProto) -> (&'static str, &'static str) {
        match p.phase {
            Phase::Code => ("Scan with WhatsApp", "Settings  →  Linked devices  →  Link a device"),
            Phase::Linked => ("You're linked", "Fetching your recent chats"),
            Phase::Syncing => ("Loading your chats", "Keep WhatsApp open on your phone"),
        }
    }

    /// H: quiet. The tile, one line, the path. Nothing else.
    fn proto_quiet(&self, p: &LinkProto) -> AnyElement {
        let (still, v) = (p.reduce_motion, p.variant);
        let (title, line) = Self::proto_text(p);
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .items_center()
            .justify_center()
            .bg(theme::page_bg())
            .text_color(theme::text_primary())
            .child(rise(div().child(self.proto_tile(p)), ("h-tile", v), 0, still))
            .child(rise(div().pt(px(24.)).text_size(px(17.)).font_weight(FontWeight::MEDIUM).child(title), ("h-title", v), 60, still))
            .child(rise(div().pt(px(6.)).text_sm().text_color(theme::text_secondary()).child(line), ("h-line", v), 100, still))
            .child(div().absolute().bottom(px(72.)).left_0().right_0().flex().justify_center().child(disclaimer()))
            .into_any_element()
    }

    /// I: typographic. Left-aligned text beside the tile; no boxes.
    fn proto_typographic(&self, p: &LinkProto) -> AnyElement {
        let (still, v) = (p.reduce_motion, p.variant);
        let (title, line) = match p.phase {
            Phase::Code => ("Link Celer to your phone", "Scan the code with WhatsApp."),
            _ => Self::proto_text(p),
        };
        let steps = ["Open WhatsApp on your phone", "Settings → Linked devices → Link a device", "Point it at this code"];
        let text = div()
            .flex()
            .flex_col()
            .w(px(360.))
            .child(div().text_size(px(26.)).font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().pt(px(8.)).text_sm().text_color(theme::text_secondary()).child(line))
            .child(
                div()
                    .pt(px(28.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .when(p.phase != Phase::Code, |el| el.invisible())
                    .children(steps.iter().enumerate().map(|(i, s)| {
                        div()
                            .flex()
                            .gap_3()
                            .text_sm()
                            .child(div().w(px(14.)).text_color(theme::text_secondary()).child((i + 1).to_string()))
                            .child(div().flex_1().min_w_0().child(*s))
                    })),
            )
            .child(div().pt(px(36.)).child(disclaimer()));
        div()
            .flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(80.))
            .bg(theme::page_bg())
            .text_color(theme::text_primary())
            .child(rise(text, ("i-text", v), 0, still))
            .child(rise(div().child(self.proto_tile(p)), ("i-tile", v), 70, still))
            .into_any_element()
    }
}
