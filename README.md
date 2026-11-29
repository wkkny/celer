<img src="assets/icon.svg" width="64" height="64" alt="">

# WPUI

A native macOS desktop client for your WhatsApp account, built in Rust with [GPUI](https://gpui.rs) (Zed's GPU-accelerated UI framework). It links to your phone as a WhatsApp linked device, the same way WhatsApp Web does, using [`whatsapp-rust`](https://github.com/jlucaso1/whatsapp-rust).

> **Unofficial.** WPUI reimplements the WhatsApp Web protocol. Using unofficial clients may break WhatsApp's terms of service, and accounts that use them can be banned. Use a secondary number if that matters to you.

## Features

- **Linking:** QR onboarding, chat history import on first link, log out from the app
- **Chats:** DMs and groups with real names and profile pictures, unread counts, All / Unread / Groups filters, ⌘K search over chats, people and message text
- **Messages:** rounded bubbles grouped by sender, replies (quote and jump to the original), reactions (quick bar, full emoji picker, customizable quick set), clickable links with preview cards, a per-chat Links panel
- **Media:** photos, stickers (animated), GIFs, videos (played in-app via AVFoundation), documents, voice notes, locations; an in-app viewer with ←/→ browsing and Save to Downloads
- **Sending:** text, emoji picker, replies, photos/videos/documents via 📎 or drag-and-drop
- **Groups:** create groups, start new chats, group info with members and admin badges, rename, edit the description, add/remove members, promote/demote admins, invite link, leave
- **Notifications:** macOS notifications for new messages (click to open the chat), unread count on the Dock icon
- **Settings (⌘,):** edit your WhatsApp name, notification options, storage usage with cache clearing and auto-download toggles, Light / Dark / System theme, accent colour, text size
- **Accessibility:** tooltips with keyboard shortcuts on every icon-only button

Chats are stored locally in `~/Library/Application Support/wpui/` (chat store, media cache, WhatsApp session).

## Run

```sh
cargo run --release          # quick run from a bare binary
scripts/bundle.sh --open     # build and launch WPUI.app (needed for proper notifications)
```

Requires Rust 1.94+ (edition 2024) on macOS. GPUI's `runtime_shaders` feature is enabled, so the Command Line Tools are enough; full Xcode isn't needed.

`cargo run --bin wa_link` is a terminal-only link test that prints incoming messages.

## Keyboard

| Keys | Action |
| --- | --- |
| ⌘K | Search everything |
| ⌘, | Settings |
| ⌘⌫ / ⌥⌫ | Delete the previous word |
| ⌥← / ⌥→ | Move by word |
| Esc | Cancel a reply, close pickers and panels |
| ←/→, Space | Browse media / play-pause in the viewer |

## Layout

| File | Purpose |
| --- | --- |
| `src/main.rs` | App startup, window, global key bindings |
| `src/wa.rs` | WhatsApp client on its own Tokio thread; commands in, events out |
| `src/data.rs` | Chat store (persisted as JSON), contacts, link and media helpers |
| `src/app.rs` | Main view: sidebar, conversation, bubbles, composer |
| `src/app/panels.rs` | New chat / new group pickers, group info panel |
| `src/app/viewer.rs` | Full-window media viewer |
| `src/app/palette.rs` | ⌘K search |
| `src/app/links.rs` | Clickable links, preview cards, Links panel |
| `src/app/settings_page.rs` | Settings modal |
| `src/settings.rs` | Preferences, saved as `settings.json` |
| `src/tooltip.rs` | Hover tooltips |
| `src/video.rs` | Inline video via AVFoundation into a GPUI surface |
| `src/notify.rs` | macOS notifications and Dock badge |
| `src/text_input.rs` | Single-line text field (adapted from GPUI's `input` example) |
| `src/emoji.rs`, `src/icons.rs`, `src/theme.rs` | Emoji set, embedded SVG icons, light/dark palettes and accents |
| `scripts/bundle.sh` | Builds and signs `WPUI.app` |
