//! PROTOTYPE, throwaway: four designs for voice-message bubbles.
//!
//! Each design is shown as an incoming and an outgoing bubble, idle and
//! playing (the playing ones loop a fake 12 s note so the motion can be
//! judged). Theme colours only. Run `CELER_PROTOTYPE=voice cargo run`
//! (debug builds only): WhatsApp isn't started, nothing is loaded or saved.

use std::time::Duration;

use gpui::{Animation, AnimationExt};

use super::*;

const LENGTH: f32 = 12.;
const DESIGNS: [(&str, &str); 4] = [
    ("A", "Waveform"),
    ("B", "Line with a handle"),
    ("C", "Compact, one line"),
    ("D", "Big play button"),
];

pub(super) fn requested() -> bool {
    cfg!(debug_assertions) && std::env::var("CELER_PROTOTYPE").ok().as_deref() == Some("voice")
}

/// Colours inside a bubble: our own (accent) bubbles go light.
struct Ink {
    bubble: Rgba,
    fg: Rgba,
    dim: Rgba,
    track: Rgba,
    fill: Rgba,
    button: Rgba,
    button_fg: Rgba,
}

fn ink(from_me: bool) -> Ink {
    if from_me {
        Ink {
            bubble: theme::accent(),
            fg: rgb(0xffffff),
            dim: rgba(0xffffffcc),
            track: rgba(0xffffff59),
            fill: rgb(0xffffff),
            button: rgba(0xffffff33),
            button_fg: rgb(0xffffff),
        }
    } else {
        Ink {
            bubble: theme::bubble_in(),
            fg: theme::text_primary(),
            dim: theme::text_secondary(),
            track: theme::divider(),
            fill: theme::accent(),
            button: theme::accent(),
            button_fg: rgb(0xffffff),
        }
    }
}

fn clock(secs: f32) -> String {
    let s = secs.max(0.).round() as u32;
    format!("{}:{:02}", s / 60, s % 60)
}

/// A deterministic fake waveform (WhatsApp sends a real one with each note).
fn wave(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| {
            let x = i as f32;
            (0.35 + 0.3 * (x * 0.9).sin().abs() + 0.25 * (x * 0.37 + 1.3).sin().abs()).min(1.)
        })
        .collect()
}

fn play_button(size: f32, playing: bool, ink: &Ink) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded_full()
        .bg(ink.button)
        .child(icon(if playing { Icon::Pause } else { Icon::Play }, px(size * 0.45)).text_color(ink.button_fg))
}

fn speed(ink: &Ink) -> impl IntoElement {
    div()
        .flex_none()
        .px(px(7.))
        .py(px(1.))
        .rounded_full()
        .bg(ink.track)
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(ink.fg)
        .child("1.5×")
}

fn meta(from_me: bool) -> impl IntoElement {
    bubble_meta(&SharedString::from("21:06"), false, from_me, Delivery::Read, false)
}

/// One design, drawn at `t` (0..=1 through the note; `None` = idle).
fn design(which: usize, from_me: bool, t: Option<f32>) -> AnyElement {
    let ink = ink(from_me);
    let playing = t.is_some();
    let p = t.unwrap_or(0.);
    let time = if playing { clock(p * LENGTH) } else { clock(LENGTH) };
    let bubble = div().flex().flex_col().w(px(300.)).px(px(10.)).py(px(8.)).rounded(px(18.)).bg(ink.bubble).text_color(ink.fg);
    match which {
        // A: waveform. Played bars take the fill colour.
        0 => {
            let bars = wave(42);
            let played = (p * bars.len() as f32) as usize;
            bubble
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(play_button(34., playing, &ink))
                        .child(div().flex().items_center().justify_between().h(px(28.)).flex_1().children(bars.iter().enumerate().map(
                            |(i, h)| {
                                div()
                                    .w(px(3.))
                                    .h(px(28. * h))
                                    .rounded_full()
                                    .bg(if playing && i < played { ink.fill } else { ink.track })
                            },
                        ))),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .pl(px(44.))
                        .mt(px(2.))
                        .child(div().text_xs().text_color(ink.dim).child(time))
                        .when(playing, |el| el.child(speed(&ink)))
                        .child(div().flex_1())
                        .child(meta(from_me)),
                )
                .into_any_element()
        }
        // B: a thin line with a round handle; elapsed / total under it.
        1 => bubble
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(play_button(34., playing, &ink))
                    .child(
                        div().relative().flex_1().h(px(14.)).flex().items_center().child(
                            div()
                                .relative()
                                .w_full()
                                .h(px(3.))
                                .rounded_full()
                                .bg(ink.track)
                                .child(div().h_full().w(relative(p.max(0.01))).rounded_full().bg(ink.fill))
                                .child(
                                    div()
                                        .absolute()
                                        .top(px(-5.5))
                                        .left(relative(p))
                                        .ml(px(-7.))
                                        .size(px(14.))
                                        .rounded_full()
                                        .bg(ink.fill),
                                ),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl(px(44.))
                    .child(div().text_xs().text_color(ink.dim).child(if playing {
                        format!("{} / {}", clock(p * LENGTH), clock(LENGTH))
                    } else {
                        clock(LENGTH)
                    }))
                    .when(playing, |el| el.child(speed(&ink)))
                    .child(div().flex_1())
                    .child(meta(from_me)),
            )
            .into_any_element(),
        // C: everything on one line; the speed replaces the time while playing.
        2 => div()
            .flex()
            .items_center()
            .gap(px(8.))
            .w(px(300.))
            .pl(px(6.))
            .pr(px(10.))
            .py(px(6.))
            .rounded(px(18.))
            .bg(ink.bubble)
            .text_color(ink.fg)
            .child(play_button(28., playing, &ink))
            .child(
                div()
                    .flex_1()
                    .h(px(3.))
                    .rounded_full()
                    .bg(ink.track)
                    .child(div().h_full().w(relative(p.max(0.01))).rounded_full().bg(ink.fill)),
            )
            .child(div().text_xs().text_color(ink.dim).child(time))
            .when(playing, |el| el.child(speed(&ink)))
            .child(meta(from_me))
            .into_any_element(),
        // D: a big round play button with the waveform and times beside it.
        _ => {
            let bars = wave(36);
            let played = (p * bars.len() as f32) as usize;
            bubble
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(play_button(46., playing, &ink))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .gap(px(4.))
                                .child(div().flex().items_end().justify_between().h(px(22.)).children(bars.iter().enumerate().map(
                                    |(i, h)| {
                                        div()
                                            .w(px(4.))
                                            .h(px(22. * h))
                                            .rounded_full()
                                            .bg(if playing && i < played { ink.fill } else { ink.track })
                                    },
                                )))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(div().text_xs().text_color(ink.dim).child(time))
                                        .when(playing, |el| el.child(speed(&ink)))
                                        .child(div().flex_1())
                                        .child(meta(from_me)),
                                ),
                        ),
                )
                .into_any_element()
        }
    }
}

/// The whole prototype page.
pub(super) fn page() -> AnyElement {
    let rows = DESIGNS.iter().enumerate().map(|(i, (key, name))| {
        let cell = |el: AnyElement| div().flex().flex_col().gap_1().child(el);
        let playing = |from_me: bool| {
            div()
                .with_animation(
                    ("voice-proto", i * 2 + from_me as usize),
                    Animation::new(Duration::from_secs_f32(LENGTH)).repeat().with_max_fps(20.),
                    move |el, t| el.child(design(i, from_me, Some(t))),
                )
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_primary())
                    .child(format!("{key} · {name}")),
            )
            .child(
                div()
                    .flex()
                    .gap(px(18.))
                    .child(cell(design(i, false, None)))
                    .child(cell(playing(false)))
                    .child(cell(design(i, true, None)))
                    .child(cell(playing(true))),
            )
    });
    div()
        .id("voice-prototype")
        .size_full()
        .overflow_y_scroll()
        .bg(theme::page_bg())
        .px(px(40.))
        .pt(px(56.))
        .pb(px(40.))
        .flex()
        .flex_col()
        .gap(px(28.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Voice message designs"))
                .child(
                    div()
                        .text_sm()
                        .text_color(theme::text_secondary())
                        .child("Each row: incoming idle · incoming playing · outgoing idle · outgoing playing (fake 12 s note, looping)."),
                ),
        )
        .children(rows)
        .into_any_element()
}
