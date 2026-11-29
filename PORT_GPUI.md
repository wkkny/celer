# WPUI → GPUI Kit / gpui-component port map

## Stack change

| Before | After (this worktree) |
|--------|------------------------|
| `gpui` 0.2.2 | `gpui-kit` 0.11.0 → `gpui-pre` 0.3.14 |
| `Application::new()` | `gpui_kit::application()` + `gpui_kit::init()` |
| `cx.open_window(...)` | `gpui_kit::open_window(..., cx, ...)` (mounts `Root`) |
| `extern crate gpui_kit as gpui` | Keeps existing `use gpui::…` imports working |

Prototype-only crate: [`gpui_proto/`](gpui_proto/) — Input, Textarea, Switch, Button, themed layout.

## API drift fixed in WPUI (compile / run)

- `window.focus(handle)` → `window.focus(handle, cx)`
- `uniform_list::…::track_scroll(handle)` → `track_scroll(&handle)`
- `BoxShadow` gained required `inset: bool`
- `ShapedLine::paint` needs `TextAlign` + `align_width`
- Custom text field element renamed `TextInputElement`; drop manual `IntoElement` (blanket impl on `Element`)
- Video: `core-video::CVPixelBuffer` → `objc2_core_video::CVPixelBuffer` + `SurfaceSource::Surface(buf.into())` for `surface()`
- `text_input::bind_keys` still registered (hand-rolled input context `"TextInput"`)

## Widget mapping (target vs current)

| WPUI (0.2.2) | gpui-component replacement | Status |
|--------------|----------------------------|--------|
| [`src/text_input.rs`](src/text_input.rs) `TextInput` | `InputState` + `Input`, `TextareaState` + `Textarea` | **Not swapped** — same hand-rolled widget, compiles on gpui-pre |
| Message composer (`Entity<TextInput>`) | `Textarea` (multi-line, Shift+Enter) | **Not swapped** — priority follow-up |
| Search / palette / group name fields | `Input` | **Not swapped** |
| [`src/tooltip.rs`](src/tooltip.rs) `tip` / `tip_key` | `Tooltip::new` or `.tooltip("…")` on components | **Not swapped** |
| Settings `toggle()` divs in [`settings_page.rs`](src/app/settings_page.rs) | `Switch::new` | **Not swapped** |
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

Avoid `use gpui_kit::*` alongside `FieldEvent` — GPUI’s window `InputEvent` trait shadows the field enum unless aliased.

## Composer migration sketch

1. `composer: Entity<TextareaState>` created with `TextareaState::new(window, cx).placeholder("…")` in `Wpui::new`.
2. Render with `Textarea::new(&self.composer).appearance(false)` styled like current bar (see [`render_composer`](src/app.rs)).
3. Map `PressEnter` without `shift` → send; with `shift` → newline (Textarea default).
4. Replace `text()`, `clear`, `insert` with `TextareaState::text()` (`Rope`), `set_value`, etc.
5. Remove duplicate `text_input::bind_keys` for composer focus context or narrow contexts.

## Build & run

```bash
# Prototype
cd gpui_proto && cargo run --release

# WPUI
./scripts/bundle.sh --open
# or
cargo build --release && open target/release/bundle/WPUI.app
```

## Remaining work (ordered)

1. Multi-line composer → `Textarea` + event wiring
2. Single-line fields → `Input`
3. Tooltips → component `.tooltip()` / `Tooltip::new`
4. Settings toggles → `Switch`
5. Optional: Kit Lucide icons for new UI; dialogs for confirm flows
6. Drop [`src/text_input.rs`](src/text_input.rs) once unused