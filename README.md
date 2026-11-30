<img src="assets/icon.svg" width="64" height="64" alt="">

# Celer

Celer is an unofficial native macOS desktop client for WhatsApp, built in Rust with [GPUI](https://gpui.rs) (`gpui-kit`). It connects directly to WhatsApp as a linked device using [`whatsapp-rust`](https://github.com/jlucaso1/whatsapp-rust), storing your session, chat history, and media locally on your Mac.

## Features

- **Linking and sync:** In-app QR code onboarding with automatic code refresh, one-time initial chat history import with progress display, automatic reconnection with connection status banner, and in-app log out.
- **Messaging:** Direct messages and group chats with contact names (saved names and push names), profile pictures, grouped message bubbles, date separators, delivery and read status indicators, and automatic read receipts when viewing a chat. Supports multi-line messages, quoted replies (click a quote to jump to the original message), emoji picker, resending saved GIFs and stickers from your chats, reactions (customizable 1-8 emoji quick bar plus full emoji picker), message deletion ("Delete for me" synced to your phone and "Delete for everyone" for your own recent messages), incoming message edits, clickable links with preview cards, and a per-chat Links panel.
- **Media:** View photos, stickers (including animated WebP), GIFs (looping inline), videos, voice notes, audio files, documents, and shared locations (opens in Apple Maps). Includes a full-window media viewer with inline AVFoundation video playback, keyboard navigation, and Save to Downloads; documents and audio open in their default macOS apps. Send photos, videos, and documents via the attach button or drag-and-drop with optional captions and reply quotes.
- **Groups and contacts:** Start new chats from synced contacts or by phone number lookup, create groups, inspect group info (members, Owner/Admin badges, creation date), rename groups, edit descriptions, add or remove members, promote or demote admins, copy group invite links, and exit groups.
- **Chat list, search, and quick switcher:** Virtualized chat list with unread counts, All / Unread / Groups filters, inline sidebar search, and a `Cmd+K` quick switcher across chats, groups, contacts, message text (with jump-to-message), and color themes.
- **Typing indicators:** Shows live typing and voice-recording indicators in the chat list and conversation header (including group member names), and sends composing/paused states as you type.
- **Notifications:** Native macOS User Notifications when launched from the app bundle (grouped by chat, click to open the conversation, cleared on read) with an `osascript` fallback for bare binaries, plus an unread count badge on the Dock icon.
- **Themes and settings (`Cmd+,`):** Manage your WhatsApp display name, toggle notification sound and message text previews, inspect disk usage and clear cached media or profile pictures, toggle auto-download for photos, stickers, and GIFs, choose from 8 built-in color themes (WhatsApp Light, WhatsApp Dark, Midnight, Nord, Solarized Dark, Solarized Light, High Contrast, Rosé Pine) or Follow System, adjust text size (Small, Default, Large), and set a color preset or custom chat wallpaper image.

## Getting Started

### Requirements

- macOS (the app bundle targets macOS 12.0+ and uses AppKit, AVFoundation, and UserNotifications)
- Rust 1.94+ (edition 2024, required by `whatsapp-rust` 0.7)
- Xcode Command Line Tools (`gpui-kit` enables GPUI's `runtime_shaders` feature, so full Xcode is not required)

### Build and Run

```sh
cargo run --release          # build and run the bare binary (or `cargo run` for dev builds)
scripts/bundle.sh --open     # build, ad-hoc sign, and launch target/release/bundle/Celer.app
```

Running from `Celer.app` is required for full macOS notification support (app identity and click-to-open).

### Linking Your Phone

1. Launch Celer. On first run, it displays a QR code.
2. Open WhatsApp on your phone and go to **Settings > Linked devices > Link a device**.
3. Scan the QR code shown in Celer.
4. Keep WhatsApp open on your phone while your recent chat history imports.

### Terminal Link Test

`cargo run --bin wa_link` runs a terminal-only linked-device utility that shares the same `whatsapp.db` session file and prints incoming messages to stdout. Pass `--qr-file <path.svg>` to also write each QR code as an SVG if your terminal cannot render Unicode QR blocks.

### Keyboard Shortcuts

| Keys | Action |
| --- | --- |
| `Cmd+K` | Open or close the quick switcher |
| `Cmd+,` | Open or close Settings |
| `Cmd+Q` | Quit |
| `Esc` | Cancel reply, close pickers, panels, settings, or the media viewer |
| `Left` / `Right`, `Space` | Browse media / play or pause video in the media viewer |
| `Up` / `Down`, `Enter` | Navigate and open results in the quick switcher |

## Data and Privacy

All data is stored locally under `~/Library/Application Support/celer/`. Builds from before the rename to Celer used `wpui/`, and Celer moves that folder to the new name on first launch, so you stay linked. The folder contains:

- `whatsapp.db` (and SQLite `-wal`/`-shm` files): WhatsApp linked-device session and encryption state.
- `chats.db` (and `-wal`/`-shm` files): SQLite database of chats, messages, contacts, LID-to-phone aliases, profile metadata, and custom quick reactions (automatically migrates an older `chats.json` if present).
- `media/files/` and `media/thumbs/`: Downloaded media files and embedded message thumbnails.
- `avatars/`: Cached profile pictures.
- `settings.json` (and `wallpaper-*` if set): User preferences and custom chat wallpaper image.

Celer does not send data to any third-party servers; it communicates only with WhatsApp's servers through `whatsapp-rust`.

To unlink this Mac, click **Log out** in the sidebar footer or in **Settings > Account** (click twice to confirm). Logging out disconnects the linked device, removes the local session and chat store, and returns to the QR screen. You can also delete `~/Library/Application Support/celer/whatsapp.db` manually and remove the linked device from **WhatsApp > Settings > Linked devices** on your phone.

## Project Layout

| Path | Purpose |
| --- | --- |
| `src/main.rs` | App startup, window configuration, global key bindings |
| `src/wa.rs` | WhatsApp client (`whatsapp-rust`) on a dedicated Tokio thread; commands in, events out |
| `src/data.rs` | Local SQLite chat and contact store (`chats.db`), media paths, link detection, time formatting |
| `src/app.rs` | Main view: QR onboarding, chat list, conversation view, bubbles, composer, pickers |
| `src/app/panels.rs` | New chat, new group, and add-members pickers; group info panel |
| `src/app/viewer.rs` | Full-window media viewer with video playback and Save to Downloads |
| `src/app/palette.rs` | `Cmd+K` quick switcher over chats, contacts, messages, and color themes |
| `src/app/links.rs` | Clickable links, link preview cards, and per-chat Links panel |
| `src/app/settings_page.rs` | Settings modal (Account, Notifications, Storage, Appearance) |
| `src/settings.rs` | User preferences persisted to `settings.json` |
| `src/theme.rs` | Built-in color themes and chat wallpaper presets |
| `src/fields.rs` | Borderless `gpui-kit` single-line and multi-line text field wrappers |
| `src/video.rs` | Inline video playback and first-frame thumbnails via AVFoundation |
| `src/notify.rs` | macOS User Notifications (with `osascript` fallback) and Dock badge |
| `src/tooltip.rs` | Hover tooltips with optional shortcut chips and detail text |
| `src/emoji.rs` | Unicode emoji categories and default quick reactions |
| `src/icons.rs` | Embedded Lucide-style SVG icons (`assets/icons/`) |
| `src/bin/wa_link.rs` | Terminal-only linked-device test binary |
| `scripts/bundle.sh` | Builds and ad-hoc signs `Celer.app` |

## Releases and updates

Prebuilt Apple Silicon macOS bundles are published on GitHub Releases across two channels that share a single increasing CI build number:

- **dev:** Every push to the `develop` branch replaces a single rolling prerelease tagged `dev`. Work lands on `develop` first; `main` gets it once it is ready for a stable release.
- **stable:** Pushing a `v*` tag (for example `v0.2.0`) publishes a regular release for that version.

Each release contains `Celer.zip` (`Celer.app`) and a `latest.json` manifest used by the in-app updater (`releases/latest/download/latest.json` for `stable`, `releases/download/dev/latest.json` for `dev`).

Builds are ad-hoc signed (not Apple notarized), so after downloading and extracting a release manually for the first time, right-click `Celer.app` and choose **Open** to allow macOS Gatekeeper to run it.

To cut a stable release:

1. Bump `version` in `Cargo.toml` and commit the change to `main`.
2. Tag and push the matching `vX.Y.Z` tag:

   ```sh
   git tag vX.Y.Z && git push origin vX.Y.Z
   ```

   The release workflow verifies that the tag matches `v<version>` in `Cargo.toml` before publishing.

## Disclaimer

Celer is an unofficial, independent project and is not affiliated with, endorsed by, or sponsored by WhatsApp LLC or Meta Platforms, Inc. "WhatsApp" is a trademark of its respective owner. Using unofficial clients may violate WhatsApp's Terms of Service and can result in the linked phone number being banned. Use at your own risk.

## License

Licensed under `AGPL-3.0-only` (see [LICENSE](LICENSE)), as Celer includes code derived from Signal's `libsignal` (AGPL-3.0) via the `whatsapp-rust` dependency.
