<img src="assets/icon.svg" width="64" height="64" alt="">

# Celer

Celer is an unofficial native macOS desktop client for WhatsApp, built in Rust with [GPUI](https://gpui.rs) (`gpui-kit`). It connects directly to WhatsApp as a linked device using [`whatsapp-rust`](https://github.com/jlucaso1/whatsapp-rust), storing your session, chat history, and media locally on your Mac.

## Features

- **Linking and sync:** A minimal link screen: the QR code (on a soft, theme-coloured tile) with a live "New code in Ns" countdown, which turns into a check when your phone scans it and then a spinner while your recent chats import. Automatic reconnection with a connection status banner, and in-app log out.
- **Opening the app:** Celer opens your most recent chat on launch. With no chat open, the `Cmd+K` switcher fills the empty space, ready to type in.
- **Messaging:** Direct messages and group chats with contact names (saved names and push names), profile pictures, grouped message bubbles, date separators, delivery and read status indicators, and automatic read receipts when viewing a chat. The composer is a single full-width field (Enter sends, Shift+Enter adds a line) with emoji and attach buttons at its right end. Supports multi-line messages, quoted replies (click a quote to jump to the original message), emoji picker, resending saved GIFs and stickers from your chats, reactions (customizable 1-8 emoji quick bar plus full emoji picker), message deletion ("Delete for me" synced to your phone and "Delete for everyone" for your own recent messages), incoming message edits, clickable links with preview cards, and a per-chat Links panel.
- **Media:** View photos, stickers (including animated WebP), GIFs (looping inline), videos, documents, and shared locations (opens in Apple Maps). Clicking a photo or video opens a full-window viewer with keyboard navigation and Save to Downloads; videos play there with a seekable progress bar (click or drag), elapsed / total time, a 1× / 1.5× / 2× speed control, and `J` / `L` to jump 5 seconds. Documents open in their default macOS apps.
- **Voice notes and audio:** Played inline in the bubble, shown with the note's waveform (WhatsApp's own, when the message carries one). Click to play or pause; click or drag along the waveform to seek; a speed chip (1× / 1.5× / 2×) sits on the right and is remembered for the next note. WhatsApp's Ogg/Opus voice notes are converted once to AAC with the system's `afconvert` so AVFoundation can play them; if that isn't possible the file opens in another app. Send photos, videos, and documents via the attach button or drag-and-drop with optional captions and reply quotes.
- **Groups and contacts:** Start new chats from synced contacts or by phone number lookup, create groups, inspect group info (members, Owner/Admin badges, creation date), rename groups, edit descriptions, add or remove members, promote or demote admins, copy group invite links, and exit groups.
- **Chat list, search, and quick switcher:** Virtualized chat list with unread counts, All / Unread / Groups filters, inline sidebar search, and a `Cmd+K` quick switcher across chats, groups, contacts, message text (with jump-to-message), and color themes.
- **Typing indicators:** Shows live typing and voice-recording indicators in the chat list and inside the conversation (including group member names), and sends composing/paused states as you type.
- **Notifications:** Native macOS User Notifications when launched from the app bundle (grouped by chat, click to open the conversation, cleared on read) with an `osascript` fallback for bare binaries, plus an unread count badge on the Dock icon.
- **Updates:** Celer updates itself from GitHub Releases. **Settings > Updates** shows the version and build, lets you choose the Stable or Dev channel, turn automatic updates on or off, and check now. It checks at launch and every 6 hours, downloads in the background (a progress ring shows in the top-right), verifies the SHA-256, and offers **Restart to update**.
- **Themes and settings (`Cmd+,`):** Manage your WhatsApp display name, toggle notification sound and message text previews, inspect disk usage and clear cached media or profile pictures, toggle auto-download for photos, stickers, and GIFs, choose from 8 built-in color themes (WhatsApp Light, WhatsApp Dark, Midnight, Nord, Solarized Dark, Solarized Light, High Contrast, Rosé Pine) or Follow System, adjust text size (Small, Default, Large), and set a color preset or custom chat wallpaper image.

## Getting Started

### Requirements

- macOS (the app bundle targets macOS 12.0+ and uses AppKit, AVFoundation, and UserNotifications)
- Rust 1.94+ (edition 2024, required by `whatsapp-rust` 0.7)
- Xcode Command Line Tools (`gpui-kit` enables GPUI's `runtime_shaders` feature, so full Xcode is not required)

### Install

Download `Celer.zip` from the [latest release](https://github.com/wkkny/celer/releases), unzip it, and move `Celer.app` to `/Applications`. Builds are ad-hoc signed (not notarized), so the first time, right-click `Celer.app` and choose **Open**. After that it keeps itself up to date.

### Build and Run

```sh
cargo run --release          # build and run the bare binary (or `cargo run` for dev builds)
scripts/bundle.sh --open     # build, ad-hoc sign, and launch target/release/bundle/Celer.app
```

Running from `Celer.app` is required for full macOS notification support (app identity and click-to-open) and for in-app updates (a bare binary can't replace itself).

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
| `Enter` / `Shift+Enter` | Send / new line in the message field |
| `Esc` | Cancel reply, close pickers, panels, settings, or the media viewer |
| `Left` / `Right`, `Space` | Browse media / play or pause video in the media viewer |
| `J` / `L` | Jump back / forward 5 seconds in a video |
| `Up` / `Down`, `Enter` | Navigate and open results in the quick switcher |

## Data and Privacy

All data is stored locally under `~/Library/Application Support/celer/`. Builds from before the rename to Celer used `wpui/`, and Celer moves that folder to the new name on first launch, so you stay linked. The folder contains:

- `whatsapp.db` (and SQLite `-wal`/`-shm` files): WhatsApp linked-device session and encryption state.
- `chats.db` (and `-wal`/`-shm` files): SQLite database of chats, messages, contacts, LID-to-phone aliases, profile metadata, and custom quick reactions (automatically migrates an older `chats.json` if present).
- `media/files/` and `media/thumbs/`: Downloaded media files (plus the `.m4a` copies of voice notes made for playback) and embedded message thumbnails.
- `avatars/`: Cached profile pictures.
- `settings.json` (and `wallpaper-*` if set): User preferences and custom chat wallpaper image.
- `updates/`: The most recently downloaded update, kept until it's installed.

Celer does not send your data to any third-party servers; it communicates with WhatsApp's servers through `whatsapp-rust`, and with GitHub Releases only to check for and download app updates.

To unlink this Mac, click **Log out** in the sidebar footer or in **Settings > Account** (click twice to confirm). Logging out disconnects the linked device, removes the local session and chat store, and returns to the QR screen. You can also delete `~/Library/Application Support/celer/whatsapp.db` manually and remove the linked device from **WhatsApp > Settings > Linked devices** on your phone.

## Project Layout

Celer is organised as a **functional core with thin edges**: `domain/` holds the rules as plain data and functions (no UI, no I/O, no SQLite, no whatsapp-rust), and everything that touches the outside world sits around it. Dependencies point inward; `main.rs` wires the pieces together.

| Path | Purpose |
| --- | --- |
| `src/main.rs` | App startup, window configuration, global key bindings |
| **`src/domain/`** | **The pure core** |
| `domain/session.rs` | `Session`: `apply(WhatsApp event)` and `act(user intent)` return `Effect`s for the shell to carry out; owns deadlines (`next_deadline` / `tick`) and cache revisions |
| `domain/store.rs` | In-memory chats, contacts, aliases and their rules, with automatic change counters |
| `domain/model.rs`, `ids.rs` | Messages, media, chats; typed `Jid` / `MessageId` |
| `domain/protocol.rs` | `WaEvent` / `WaCommand`: what crosses between the UI and the WhatsApp thread |
| `domain/update.rs` | Release channels and "is this build newer?" |
| `domain/text.rs`, `emoji.rs` | Link detection; default quick reactions and emoji groups |
| **`src/storage/`** | **Disk**: data-folder paths, SQLite load and partial saves (`Saver` writes only chats that changed) |
| **`src/wa/`** | **WhatsApp** (`whatsapp-rust` on its own Tokio thread): `mod.rs` client and commands, `events.rs` event translation, `parse.rs` protocol messages → model, `media.rs` downloads, uploads, avatars |
| **`src/update/`** | **Self-update**: fetch `latest.json`, download and verify, swap the app bundle and relaunch |
| **`src/ui/`** | **The window (GPUI)** |
| `ui/mod.rs` | Main view: chat list, conversation, bubbles, composer; carries out the session's effects |
| `ui/link.rs` | The link (QR) screen |
| `ui/palette.rs` | `Cmd+K` switcher (pop-up, or docked when no chat is open) |
| `ui/viewer.rs`, `video.rs` | Full-window media viewer; AVFoundation video playback |
| `ui/audio.rs`, `seek.rs` | Inline voice-note playback; shared seek bar / seek area and speed chip |
| `ui/updates.rs` | Update checks, download progress and "Restart to update" |
| `ui/panels.rs`, `links.rs`, `layers.rs` | New chat / group pickers and group info; links panel; which overlay or side panel is open |
| `ui/settings_page.rs`, `settings.rs` | Settings modal; preferences in `settings.json` |
| `ui/theme.rs`, `format.rs`, `fields.rs`, `icons.rs`, `tooltip.rs`, `notify.rs` | Themes, time labels, text fields, icons, tooltips, notifications and Dock badge |
| `src/bin/wa_link.rs` | Terminal-only linked-device test binary |
| `scripts/bundle.sh` | Builds and ad-hoc signs `Celer.app` (icon rendered by `svg2png.swift`) |
| `scripts/package.sh` | Zips the bundle and writes `latest.json` for a release |

## Development

- **Branches:** day-to-day work goes on `develop`; every push to `develop` publishes a dev build. `main` takes changes when they're ready for a stable release.
- **Checks:** `cargo test` and `cargo clippy --all-targets` (kept warning-free). Most behaviour is tested in `domain/` without the UI or WhatsApp.
- **Prototypes:** UI explorations live on throwaway `prototype/*` branches (for example `prototype/link-page`, `prototype/voice-ui`); the chosen design is rebuilt properly on `develop`.
- **Safety:** tests use temporary folders and never touch `~/Library/Application Support/celer/`. Only one copy of Celer should use the same WhatsApp session at a time.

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
