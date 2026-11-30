//! Full-window media viewer: photos, stickers, GIFs and videos open here
//! instead of in another app. ←/→ browse the chat's media, Space plays or
//! pauses, Esc closes.

use chrono::TimeZone;
use gpui::KeyDownEvent;

use super::*;
use crate::domain::model::{Jid, MessageId};

pub(super) struct Viewer {
    pub chat: Jid,
    /// Ids of every viewable message in the chat, oldest first.
    pub items: Vec<MessageId>,
    pub index: usize,
}

impl Viewer {
    pub fn current(&self) -> &MessageId {
        &self.items[self.index]
    }
}

fn viewable(kind: MediaKind) -> bool {
    matches!(kind, MediaKind::Image | MediaKind::Sticker | MediaKind::Video | MediaKind::Gif)
}

impl Celer {
    pub(super) fn is_viewable(&self, chat: &Jid, id: &MessageId) -> bool {
        self.session.store
            .message(chat, id)
            .and_then(|m| m.media.as_ref())
            .is_some_and(|m| viewable(m.kind))
    }

    pub(super) fn open_viewer(&mut self, chat: &Jid, id: &MessageId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.session.store.get(chat) else { return };
        let items: Vec<MessageId> = c
            .messages
            .iter()
            .filter(|m| m.media.as_ref().is_some_and(|m| viewable(m.kind)))
            .map(|m| m.id.clone())
            .collect();
        let Some(index) = items.iter().position(|i| i == id) else { return };
        self.set_overlay(Some(Overlay::Viewer(Viewer { chat: chat.clone(), items, index })));
        window.focus(&self.viewer_focus, cx);
        self.show_current(cx);
    }

    pub(super) fn close_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewer().is_none() {
            return;
        }
        self.set_overlay(None);
        window.focus(&self.composer.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(v) = self.viewer_mut() else { return };
        let next = v.index as isize + delta;
        if next < 0 || next >= v.items.len() as isize {
            return;
        }
        v.index = next as usize;
        self.show_current(cx);
    }

    /// Fetches the current item if needed and starts videos.
    fn show_current(&mut self, cx: &mut Context<Self>) {
        self.playing.borrow_mut().take();
        let Some(v) = self.viewer() else { return };
        let (chat, id) = (v.chat.clone(), v.current().clone());
        let Some(media) = self.session.store.message(&chat, &id).and_then(|m| m.media.clone()) else { return };
        match media.file.as_ref().filter(|f| f.exists()) {
            Some(file) if matches!(media.kind, MediaKind::Video | MediaKind::Gif) => {
                let file = file.clone();
                self.play_video(&chat, &id, &file, Some(media.kind));
            }
            Some(_) => {}
            None => {
                if let Some(m) = self.session.store.media_mut(&chat, &id) {
                    m.unavailable = false;
                }
                self.start_download(&chat, &id, &media);
            }
        }
        cx.notify();
    }

    /// A download finished: if it's what the viewer shows, play it.
    pub(super) fn viewer_media_ready(&mut self, chat: &Jid, id: &MessageId, cx: &mut Context<Self>) {
        if self.viewer().is_some_and(|v| &v.chat == chat && v.current() == id) {
            self.show_current(cx);
        }
    }

    fn toggle_video(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.playing.borrow_mut().as_mut() {
            p.player.toggle();
        }
        cx.notify();
    }

    /// Copies the current file into ~/Downloads.
    fn save_current(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.viewer() else { return };
        let Some(media) = self.session.store.message(&v.chat, v.current()).and_then(|m| m.media.clone()) else { return };
        let Some(file) = media.file.filter(|f| f.exists()) else {
            self.show_notice("Still downloading…", cx);
            return;
        };
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
        let downloads = home.join("Downloads");
        let name = media.file_name.clone().unwrap_or_else(|| {
            let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("bin");
            format!("WhatsApp {}.{ext}", chrono::Local::now().format("%Y-%m-%d at %H.%M.%S"))
        });
        let mut dest = downloads.join(&name);
        let (stem, ext) = match name.rsplit_once('.') {
            Some((s, e)) => (s.to_string(), format!(".{e}")),
            None => (name.clone(), String::new()),
        };
        let mut n = 1;
        while dest.exists() {
            dest = downloads.join(format!("{stem} ({n}){ext}"));
            n += 1;
        }
        match std::fs::copy(&file, &dest) {
            Ok(_) => self.show_notice(format!("Saved to Downloads as {}", dest.file_name().unwrap_or_default().to_string_lossy()), cx),
            Err(e) => self.show_notice(format!("Couldn't save: {e}"), cx),
        }
    }

    fn on_viewer_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => self.close_viewer(window, cx),
            "left" => self.step(-1, cx),
            "right" => self.step(1, cx),
            "space" => self.toggle_video(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(super) fn render_viewer(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let v = self.viewer()?;
        let message = self.session.store.message(&v.chat, v.current())?;
        let media = message.media.as_ref()?;
        let (has_prev, has_next) = (v.index > 0, v.index + 1 < v.items.len());

        let who = if message.from_me {
            "You".to_string()
        } else if let Some(jid) = &message.sender_jid {
            self.session.store.sender_name(jid, message.sender_name.as_deref()).name
        } else {
            self.session.store.get(&v.chat).map(|c| c.display_name()).unwrap_or_default()
        };
        let when = chrono::Local
            .timestamp_opt(message.timestamp, 0)
            .single()
            .map(|t| t.format("%-d %b %Y at %H:%M").to_string())
            .unwrap_or_default();

        let white = rgb(0xffffff);
        let dim = rgba(0xffffff_b3);
        let round_button = |id: &'static str, glyph: Icon| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .size(px(40.))
                .rounded_full()
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0xffffff_26)))
                .child(icon(glyph, px(20.)).text_color(rgb(0xffffff)))
        };

        // The picture or video itself.
        let downloading = self.session.is_downloading(&v.chat, &message.id);
        let is_video = matches!(media.kind, MediaKind::Video | MediaKind::Gif);
        let file = media.file.clone().filter(|f| f.exists());
        let mut stage = div().relative().flex().flex_1().min_h_0().items_center().justify_center().px(px(72.)).py_4();
        let mut playback = None;
        if is_video
            && let Some(p) = self.playing.borrow_mut().as_mut().filter(|p| p.chat == v.chat && p.id == message.id)
            && let Some(frame) = p.player.frame()
        {
            let playing = p.player.is_playing();
            if playing {
                window.request_animation_frame();
            }
            playback = Some((playing, p.player.progress(), p.player.remaining()));
            stage = stage.child(
                div()
                    .id("viewer-video")
                    .tooltip(tip_key("Play / pause", "Space"))
                    .size_full()
                    .cursor_pointer()
                    .child(
                        gpui::surface(gpui::SurfaceSource::Surface(frame.clone().into()))
                            .size_full()
                            .object_fit(ObjectFit::Contain),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_video(cx))),
            );
        }
        if playback.is_none() {
            // Full file for photos; thumbnail while a video or photo downloads.
            let preview = if is_video { media.thumbnail.clone() } else { file.clone().or(media.thumbnail.clone()) };
            stage = stage.when_some(preview, |el, path| {
                el.child(
                    img(path)
                        .size_full()
                        .object_fit(ObjectFit::Contain)
                        .id(SharedString::from(format!("viewer-{}", message.id))),
                )
            });
            let status: Option<AnyElement> = if media.unavailable {
                Some(
                    div()
                        .px_4()
                        .py_2()
                        .rounded_full()
                        .bg(rgba(0x0000_00b3))
                        .text_sm()
                        .text_color(white)
                        .child("This media is no longer available")
                        .into_any_element(),
                )
            } else if downloading || (file.is_none() && media.source.is_some()) {
                Some(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_4()
                        .py_2()
                        .rounded_full()
                        .bg(rgba(0x0000_00b3))
                        .text_sm()
                        .text_color(white)
                        .child(icon(Icon::Loader, px(16.)).text_color(white))
                        .child("Downloading…")
                        .into_any_element(),
                )
            } else {
                None
            };
            stage = stage.when_some(status, |el, status| {
                el.child(div().absolute().inset_0().flex().items_center().justify_center().child(status))
            });
        }
        // Prev / next arrows at the sides.
        stage = stage
            .when(has_prev, |el| {
                el.child(
                    div().absolute().left_4().top_0().bottom_0().flex().items_center().child(
                        round_button("viewer-prev", Icon::ChevronLeft)
                            .tooltip(tip_key("Previous", "←"))
                            .bg(rgba(0xffffff_1a))
                            .on_click(cx.listener(|this, _, _, cx| this.step(-1, cx))),
                    ),
                )
            })
            .when(has_next, |el| {
                el.child(
                    div().absolute().right_4().top_0().bottom_0().flex().items_center().child(
                        round_button("viewer-next", Icon::ChevronRight)
                            .tooltip(tip_key("Next", "→"))
                            .bg(rgba(0xffffff_1a))
                            .on_click(cx.listener(|this, _, _, cx| this.step(1, cx))),
                    ),
                )
            });

        // Video controls.
        let controls = playback.map(|(playing, progress, remaining)| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .w(px(560.))
                .child(
                    round_button("viewer-play", if playing { Icon::Pause } else { Icon::Play })
                        .tooltip(tip_key(if playing { "Pause" } else { "Play" }, "Space"))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_video(cx))),
                )
                .child(
                    div()
                        .flex_1()
                        .h(px(4.))
                        .rounded_full()
                        .bg(rgba(0xffffff_40))
                        .child(div().h_full().w(relative(progress)).rounded_full().bg(white)),
                )
                .child(div().text_sm().text_color(dim).child(format!("-{}", format_duration(remaining))))
        });

        Some(
            div()
                .id("viewer")
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .bg(rgb(0x0b141a))
                // Block hover and clicks from reaching the chat underneath.
                .occlude()
                .track_focus(&self.viewer_focus)
                .on_key_down(cx.listener(Self::on_viewer_key))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .h(px(64.))
                        .pl(px(88.))
                        .pr_4()
                        .flex_none()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_color(white).truncate().child(who))
                                .child(div().text_xs().text_color(dim).child(when)),
                        )
                        .child(div().text_sm().text_color(dim).child(format!("{} / {}", v.index + 1, v.items.len())))
                        .child(
                            round_button("viewer-save", Icon::Download)
                                .tooltip(tip("Save to Downloads"))
                                .on_click(cx.listener(|this, _, _, cx| this.save_current(cx))),
                        )
                        .child(
                            round_button("viewer-close", Icon::X)
                                .tooltip(tip_key("Close", "Esc"))
                                .on_click(cx.listener(|this, _, window, cx| this.close_viewer(window, cx))),
                        ),
                )
                .child(stage)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_3()
                        .pb_6()
                        .px_6()
                        .flex_none()
                        .children(controls)
                        .when_some(media.caption.clone(), |el, caption| {
                            el.child(div().max_w(px(720.)).text_center().text_color(white).child(caption))
                        }),
                )
                .into_any_element(),
        )
    }
}
