// Colours are written `0xRRGGBB_AA`, which this lint flags.
#![allow(clippy::unusual_byte_groupings)]

extern crate gpui_kit as gpui;

// Dependencies point inward: `ui` and the adapters (`wa`, `storage`) use the
// pure `domain`; `domain` uses none of them. This file wires them together.
mod domain;
mod storage;
mod ui;
mod update;
mod wa;

use gpui::{App, Bounds, KeyBinding, TitlebarOptions, WindowBounds, WindowOptions, actions, point, prelude::*, px, size};

actions!(celer, [Quit]);

fn main() {
    gpui_kit::application()
        .with_assets(ui::icons::Assets)
        .run(|cx: &mut App| {
            gpui_kit::init(cx);
            cx.bind_keys([
                KeyBinding::new("cmd-q", Quit, None),
                KeyBinding::new("cmd-k", ui::OpenPalette, None),
                KeyBinding::new("cmd-,", ui::OpenSettings, None),
            ]);
            cx.on_action(|_: &Quit, cx| cx.quit());

            let bounds = Bounds::centered(None, size(px(1180.), px(760.)), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(820.), px(520.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Celer".into()),
                        appears_transparent: true,
                        traffic_light_position: Some(point(px(18.), px(24.))),
                    }),
                    ..Default::default()
                },
                cx,
                |window, cx| cx.new(|cx| ui::Celer::new(window, cx)),
            )
            .unwrap();
            cx.activate(true);
        });
}