//! The "Link your phone" screen: shown until WhatsApp has linked this Mac
//! and sent the first batch of chats.
//!
//! Deliberately minimal: one tile in the middle (the QR code, then a check
//! once it's scanned, then a spinner while chats load), one line of title,
//! one line of help, and the disclaimer at the bottom. Every colour comes
//! from the theme. Motion follows the same rules as the rest of the app:
//! a short staggered entrance (fade plus an 8 px rise, ease-out, about
//! 300 ms), a 200 ms fade when the code changes, the check growing in from
//! 90%. With "Reduce motion" on, things only fade.

use std::time::{Duration, Instant};

use gpui::{Animation, AnimationExt, ElementId, Transformation, percentage};

use super::*;

/// Side of the QR code itself; the tile adds a quiet zone around it.
const CODE: f32 = 232.;
/// After the scan, the check shows this long before the spinner.
const CHECK_HOLD: Duration = Duration::from_millis(1400);

impl Celer {
    pub(super) fn render_onboarding(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let still = reduce_motion();
        let (title, line): (&str, &str) = match &self.session.link {
            Link::Starting => ("Getting a code", "Settings  →  Linked devices  →  Link a device"),
            Link::Qr { .. } => ("Scan with WhatsApp", "Settings  →  Linked devices  →  Link a device"),
            Link::Syncing(sync) if sync.started.elapsed() < CHECK_HOLD => ("You're linked", "Fetching your recent chats"),
            Link::Syncing(_) | Link::Linked => ("Loading your chats", "Keep WhatsApp open on your phone"),
        };
        let syncing = matches!(self.session.link, Link::Syncing(_));

        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .items_center()
            .justify_center()
            .bg(theme::page_bg())
            .text_color(theme::text_primary())
            .child(rise(div().child(self.link_tile()), "link-tile", 0, still))
            .child(rise(
                div().pt(px(24.)).text_size(px(17.)).font_weight(FontWeight::MEDIUM).child(title),
                "link-title",
                60,
                still,
            ))
            .child(rise(div().pt(px(6.)).text_sm().text_color(theme::text_secondary()).child(line), "link-line", 100, still))
            // History can stall on the phone's side; let people in anyway.
            .child(
                div()
                    .id("skip-sync")
                    .mt(px(20.))
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .text_sm()
                    .text_color(theme::accent())
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::overlay_hover()))
                    .when(!syncing, |el| el.invisible())
                    .child("Open chats now")
                    .on_click(cx.listener(|this, _, _, cx| this.finish_sync(cx))),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(32.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .px_8()
                    .child(div().text_xs().text_color(theme::text_secondary()).opacity(0.6).child(
                        "Celer is an unofficial client. Linking may break WhatsApp's terms, and accounts that use it can be banned.",
                    )),
            )
    }

    /// The code, then the check, then the spinner: one tile that keeps its
    /// size and place, so what you scanned is what confirms it.
    fn link_tile(&self) -> AnyElement {
        let (light, dark) = code_colours();
        let tile = div().flex().flex_none().items_center().justify_center().size(px(CODE + 32.)).rounded(px(16.));
        let caption = div().h(px(16.)).mt(px(12.)).text_xs().text_color(theme::text_secondary());
        let (tile, caption) = match &self.session.link {
            Link::Qr { modules, width, expires } => {
                let id = code_id(modules);
                let expires = *expires;
                (
                    tile.bg(light).child(fade(div().child(qr(modules, *width, dark)), ("qr", id))),
                    // Ticks a few times a second; the number changes once a second.
                    caption
                        .with_animation(
                            ("qr-ttl", id),
                            Animation::new(Duration::from_secs(120)).with_max_fps(4.),
                            move |el, _| {
                                let left = expires.saturating_duration_since(Instant::now()).as_secs_f32().ceil() as u64;
                                el.child(if left > 0 { format!("New code in {left}s") } else { "Getting a new code…".into() })
                            },
                        )
                        .into_any_element(),
                )
            }
            Link::Syncing(sync) if sync.started.elapsed() < CHECK_HOLD => (
                tile.bg(theme::surface()).child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(theme::accent())
                        .child(icon(Icon::Check, px(36.)).text_color(theme::surface()))
                        // Grows from 90%, never from nothing.
                        .with_animation("link-check", Animation::new(Duration::from_millis(260)).with_easing(ease_out), |el, t| {
                            el.size(px(76. + 8. * t)).opacity(t)
                        }),
                ),
                caption.into_any_element(),
            ),
            // Before the first code arrives, and while chats load.
            _ => (tile.bg(theme::surface()).child(fade(div().child(spinner()), "link-spinner")), caption.into_any_element()),
        };
        div().flex().flex_col().items_center().child(tile).child(caption).into_any_element()
    }
}

/// macOS "Reduce motion": keep fades, drop movement.
fn reduce_motion() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

/// The code's two colours, from the theme: dark modules on the theme's light
/// tone (the polarity phone scanners read reliably), softened a little
/// towards the dark tone so it doesn't glare in a dark theme.
fn code_colours() -> (Rgba, Rgba) {
    let luminance = |c: Rgba| 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b;
    let (a, b) = (theme::text_primary(), theme::page_bg());
    let (light, dark) = if luminance(a) > luminance(b) { (a, b) } else { (b, a) };
    let mix = |t: f32| Rgba {
        r: light.r + (dark.r - light.r) * t,
        g: light.g + (dark.g - light.g) * t,
        b: light.b + (dark.b - light.b) * t,
        a: 1.,
    };
    (mix(0.16), dark)
}

/// Identifies a code, so a new one replays its fade-in.
fn code_id(modules: &[bool]) -> usize {
    modules.iter().enumerate().fold(17usize, |h, (i, on)| if *on { h.wrapping_mul(31).wrapping_add(i) } else { h })
}

fn qr(modules: &[bool], width: usize, dark: Rgba) -> impl IntoElement {
    // Whole pixels per module keep the code crisp at any version.
    let cell = px((CODE / width as f32).floor().max(2.));
    div().flex_none().children(
        modules
            .chunks(width)
            .map(|row| div().flex().children(row.iter().map(|on| div().size(cell).when(*on, |el| el.bg(dark))))),
    )
}

/// A plain spinner in the theme accent. A quick turn reads as quick loading.
fn spinner() -> impl IntoElement {
    icon(Icon::Loader, px(30.)).text_color(theme::accent()).with_animation(
        "link-spinner-turn",
        Animation::new(Duration::from_millis(800)).repeat(),
        |svg, t| svg.with_transformation(Transformation::rotate(percentage(t))),
    )
}

/// cubic-bezier(0.23, 1, 0.32, 1): a strong ease-out for things arriving.
fn ease_out(t: f32) -> f32 {
    let (x1, y1, x2, y2) = (0.23_f32, 1.0_f32, 0.32_f32, 1.0_f32);
    let (cx, bx) = (3. * x1, 3. * (x2 - x1) - 3. * x1);
    let ax = 1. - cx - bx;
    let (cy, by) = (3. * y1, 3. * (y2 - y1) - 3. * y1);
    let ay = 1. - cy - by;
    // Solve x(s) = t for s (Newton), then return y(s).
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

/// Arrive: fade in and rise 8 px after `delay_ms`, over 300 ms. The offset
/// is a relative position, so neighbours don't reflow while it plays.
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

/// Swap in: a 200 ms fade.
fn fade<E: Styled + IntoElement + 'static>(el: E, id: impl Into<ElementId>) -> AnyElement {
    el.with_animation(id, Animation::new(Duration::from_millis(200)).with_easing(ease_out), |el, t| el.opacity(t))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_out_starts_fast_and_ends_at_one() {
        assert_eq!(ease_out(0.), 0.);
        assert!((ease_out(1.) - 1.).abs() < 1e-3);
        // A strong ease-out is most of the way there early on.
        assert!(ease_out(0.25) > 0.6);
    }

    #[test]
    fn code_id_changes_with_the_code() {
        assert_ne!(code_id(&[true, false, true]), code_id(&[true, true, false]));
    }
}
