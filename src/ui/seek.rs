//! Shared playback controls for voice notes, audio and video: a progress bar
//! you can click or drag to seek, and the playback-speed steps.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{App, Bounds, ElementId, MouseButton, Pixels, Window, canvas};

use super::*;

/// The playback speeds on offer; the speed chip steps through them.
pub(super) const SPEEDS: [f32; 3] = [1.0, 1.5, 2.0];

/// The speed after `current` (wrapping), for the speed chip.
pub(super) fn next_speed(current: f32) -> f32 {
    let i = SPEEDS.iter().position(|s| (s - current).abs() < 0.01).unwrap_or(0);
    SPEEDS[(i + 1) % SPEEDS.len()]
}

/// "1×", "1.5×", "2×".
pub(super) fn speed_label(speed: f32) -> String {
    if speed.fract().abs() < 0.01 { format!("{}×", speed as u32) } else { format!("{speed:.1}×") }
}

/// Where `x` falls along `[left, left + width]`, as 0..=1.
fn fraction_at(x: f32, left: f32, width: f32) -> f32 {
    if width <= 0. { 0. } else { ((x - left) / width).clamp(0., 1.) }
}

/// Makes `content` (e.g. a waveform) a seek control: clicking or dragging
/// across it calls `on_seek` with the fraction along its width.
pub(super) fn seek_area(
    id: impl Into<ElementId>,
    content: impl IntoElement,
    on_seek: impl Fn(f32, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let bounds: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::new(Cell::new(None));
    let on_seek = Rc::new(on_seek);
    let at = {
        let bounds = bounds.clone();
        move |x: Pixels| bounds.get().map(|b| fraction_at(f32::from(x), f32::from(b.origin.x), f32::from(b.size.width)))
    };
    let (down_at, move_at) = (at.clone(), at);
    let (down_seek, move_seek) = (on_seek.clone(), on_seek);
    div()
        .id(id)
        .relative()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |e, window, cx| {
            cx.stop_propagation();
            if let Some(f) = down_at(e.position.x) {
                down_seek(f, window, cx);
            }
        })
        .on_mouse_move(move |e, window, cx| {
            if e.pressed_button == Some(MouseButton::Left)
                && let Some(f) = move_at(e.position.x)
            {
                move_seek(f, window, cx);
            }
        })
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(content)
        .child(canvas(move |b, _, _| bounds.set(Some(b)), |_, _, _, _| {}).absolute().inset_0())
}

/// A progress bar you can click or drag along to seek. `progress` is 0..=1;
/// `on_seek` gets the chosen fraction. The hit area is taller than the
/// visible track so it's easy to grab.
pub(super) fn seek_bar(
    id: impl Into<ElementId>,
    progress: f32,
    track: Rgba,
    fill: Rgba,
    height: f32,
    on_seek: impl Fn(f32, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    // The track's on-screen bounds, captured while painting, for turning a
    // mouse position into a fraction.
    let bounds: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::new(Cell::new(None));
    let on_seek = Rc::new(on_seek);
    let at = {
        let bounds = bounds.clone();
        move |x: Pixels| {
            bounds.get().map(|b| fraction_at(f32::from(x), f32::from(b.origin.x), f32::from(b.size.width)))
        }
    };
    let (down_at, move_at) = (at.clone(), at);
    let (down_seek, move_seek) = (on_seek.clone(), on_seek);
    div()
        .id(id)
        .relative()
        .flex()
        .items_center()
        .w_full()
        .h(px(height + 10.))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |e, window, cx| {
            cx.stop_propagation();
            if let Some(f) = down_at(e.position.x) {
                down_seek(f, window, cx);
            }
        })
        // Dragging with the button held keeps seeking.
        .on_mouse_move(move |e, window, cx| {
            if e.pressed_button == Some(MouseButton::Left)
                && let Some(f) = move_at(e.position.x)
            {
                move_seek(f, window, cx);
            }
        })
        // Clicks on the bar shouldn't also count as clicks on the bubble.
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(
            div()
                .relative()
                .w_full()
                .h(px(height))
                .rounded_full()
                .bg(track)
                .child(div().h_full().w(relative(progress.clamp(0., 1.).max(0.01))).rounded_full().bg(fill))
                .child(
                    canvas(move |b, _, _| bounds.set(Some(b)), |_, _, _, _| {})
                        .absolute()
                        .inset_0(),
                ),
        )
}

/// A small pill showing the speed; clicking it calls `on_click` (which
/// should step to `next_speed`).
pub(super) fn speed_chip(
    id: impl Into<ElementId>,
    speed: f32,
    fg: Rgba,
    bg: Rgba,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex_none()
        .px(px(7.))
        .py(px(1.))
        .rounded_full()
        .bg(bg)
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .cursor_pointer()
        .child(speed_label(speed))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_click(window, cx);
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speeds_cycle_and_wrap() {
        assert_eq!(next_speed(1.0), 1.5);
        assert_eq!(next_speed(1.5), 2.0);
        assert_eq!(next_speed(2.0), 1.0);
        // An unknown speed starts the cycle over.
        assert_eq!(next_speed(0.7), 1.5);
    }

    #[test]
    fn speed_labels() {
        assert_eq!(speed_label(1.0), "1×");
        assert_eq!(speed_label(1.5), "1.5×");
        assert_eq!(speed_label(2.0), "2×");
    }

    #[test]
    fn fraction_is_clamped_to_the_bar() {
        assert_eq!(fraction_at(50., 0., 200.), 0.25);
        assert_eq!(fraction_at(-10., 0., 200.), 0.);
        assert_eq!(fraction_at(500., 0., 200.), 1.);
        assert_eq!(fraction_at(5., 0., 0.), 0.);
    }
}
