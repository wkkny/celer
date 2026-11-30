# Celer → GPUI Kit / gpui-component port map

## Stack change

| Before | After (this worktree) |
|--------|------------------------|
| `gpui` 0.2.2 | `gpui-kit` 0.11.0 → `gpui-pre` 0.3.14 |
| `Application::new()` | `gpui_kit::application()` + `gpui_kit::init()` |
| `cx.open_window(...)` | `gpui_kit::open_window(..., cx, ...)` (mounts `Root`) |
| `extern crate gpui_kit as gpui` | Keeps existing `use gpui::…` imports working |

Prototype-only crate: [`gpui_proto/`](gpui_proto/) — Input, Textarea, Switch, Button, themed layout.

## API drift fixed in Celer (compile / run)

- `window.focus(handle)` → `window.focus(handle, cx)`
- `uniform_list::…::track_scroll(handle)` → `track_scroll(&handle)`
- `BoxShadow` gained required `inset: bool`
- `ShapedLine::paint` needs `TextAlign` + `align_width`
- Video: `core-video::CVPixelBuffer` → `objc2_core_video::CVPixelBuffer` + `SurfaceSource::Surface(buf.into())` for `surface()`
- Component inputs use `InputEvent as FieldEvent` subscriptions and `Input` / `Textarea` elements (see [`src/fields.rs`](src/fields.rs))

## Widget mapping (target vs current)

| Celer (0.2.2) | gpui-component replacement | Status |
|--------------|----------------------------|--------|
| `src/text_input.rs` `TextInput` | `InputState` + `Input`, `TextareaState` + `Textarea` | **Done** — module removed |
| Message composer (`Entity<TextInput>`) | `Textarea` (multi-line, Shift+Enter) | **Done** |
| Search / palette / group name fields | `Input` | **Done** |
| [`src/tooltip.rs`](src/tooltip.rs) `tip` / `tip_key` | `Tooltip::new` / `Tooltip::element` (GPUI `.tooltip()` builder) | **Done** |
| Settings `toggle()` divs in [`settings_page.rs`](src/app/settings_page.rs) | `Switch::new` | **Done** |
| Lucide SVGs via [`src/icons.rs`](src/icons.rs) | `gpui-kit-assets` / `Icon` from component (optional) | **Keep custom assets** for now |
| [`src/theme.rs`](src/theme.rs) WhatsApp colors | `Theme` + `ActiveTheme` or custom tokens on top of Kit theme | **Keep custom theme** |
| Lists / `uniform_list` | Still gpui-pre APIs | **Working** |
| Dialogs / sheets (custom div overlays) | `Dialog`, `Sheet` | **Future** |

## Subscribing to gpui-component input events

```rust
use gpui_kit::component::input::InputEvent as FieldEvent;

cx.subscribe_in(&line, window, |this, _, event, window, cx| {
    if matches!(event, FieldEvent::Change) { /* … */ }
    if let FieldEvent::PressEnter { secondary, shift } = event { /* send */ }
});
```

Avoid `use gpui_kit::*` alongside `FieldEvent` — GPUI's window `InputEvent` trait shadows the field enum unless aliased.

## Build & run

```bash
# Prototype
cd gpui_proto && cargo run --release

# Celer
./scripts/bundle.sh --open
# or
cargo build --release && open target/release/bundle/Celer.app
```

## Remaining work (ordered)

1. Optional: Kit Lucide icons for new UI; dialogs for confirm flows
2. Optional: `managed_tooltip` on divs instead of GPUI `.tooltip()` plumbing
3. Dialogs / `Sheet` for modal flows currently built as custom overlays