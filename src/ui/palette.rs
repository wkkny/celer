//! ⌘K quick switcher: one search over chats, groups, contacts and message text.

use super::*;
use crate::domain::model::{Jid, MessageId};
use gpui_kit::component::input::{Escape, MoveDown, MoveUp};

gpui::actions!(celer, [OpenPalette]);

pub(super) struct Palette {
    pub results: Vec<PaletteItem>,
    pub selected: usize,
}

#[derive(Clone)]
pub(super) enum PaletteItem {
    Chat { jid: Jid },
    Contact { jid: Jid, name: String },
    Message { chat: Jid, id: MessageId, snippet: String, timestamp: i64 },
    /// Apply a built-in color theme.
    Theme { id: String, name: String },
    /// Follow macOS light/dark.
    FollowSystem,
}

/// `…text around the match…`, about 70 characters, on one line.
fn snippet(text: &str, query_lower: &str) -> String {
    let text = text.replace('\n', " ");
    let lower = text.to_lowercase();
    let Some(at) = lower.find(query_lower) else { return text.chars().take(70).collect() };
    // Work in chars to stay on UTF-8 boundaries.
    let start_char = lower[..at].chars().count().saturating_sub(24);
    let chars: Vec<char> = text.chars().collect();
    let piece: String = chars.iter().skip(start_char).take(70).collect();
    let mut out = String::new();
    if start_char > 0 {
        out.push('…');
    }
    out.push_str(piece.trim());
    if start_char + 70 < chars.len() {
        out.push('…');
    }
    out
}

impl Celer {
    pub(super) fn open_palette(&mut self, _: &OpenPalette, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette().is_some() {
            self.close_palette(window, cx);
            return;
        }
        crate::ui::fields::clear(&self.palette_input, window, cx);
        self.set_overlay(Some(Overlay::Palette(Palette { results: Vec::new(), selected: 0 })));
        self.refresh_palette(cx);
        window.focus(&self.palette_input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    pub(super) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette().is_none() {
            return;
        }
        // Docked (no chat open): it stays; Esc / ⌘K just clear the search.
        if !self.showing_chat() {
            crate::ui::fields::clear(&self.palette_input, window, cx);
            self.refresh_palette(cx);
            cx.notify();
            return;
        }
        self.set_overlay(None);
        window.focus(&self.composer.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    /// A chat is open on the right (so the switcher is a pop-up, not docked).
    pub(super) fn showing_chat(&self) -> bool {
        self.selected.as_ref().is_some_and(|jid| self.session.store.get(jid).is_some())
    }

    /// No chat open: show the switcher in its place, with the search focused.
    pub(super) fn open_home_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::ui::fields::clear(&self.palette_input, window, cx);
        self.set_overlay(Some(Overlay::Palette(Palette { results: Vec::new(), selected: 0 })));
        self.refresh_palette(cx);
        window.focus(&self.palette_input.read(cx).focus_handle(cx), cx);
    }

    /// Recomputes results for the current query.
    pub(super) fn refresh_palette(&mut self, cx: &mut Context<Self>) {
        let query = crate::ui::fields::value_trimmed(&self.palette_input, cx).to_lowercase();
        let digits: String = query.chars().filter(|c| c.is_ascii_digit()).collect();
        let mut results = Vec::new();

        // Chats and groups: recent first; everything when the query is empty.
        let chats: Vec<Jid> = self
            .session.store
            .sorted()
            .into_iter()
            .filter(|c| !c.messages.is_empty() || c.is_group())
            .filter(|c| {
                query.is_empty()
                    || c.display_name().to_lowercase().contains(&query)
                    || (digits.len() >= 3 && c.jid.as_str().contains(&digits))
            })
            .take(if query.is_empty() { 8 } else { 12 })
            .map(|c| c.jid.clone())
            .collect();
        let known: HashSet<Jid> = chats.iter().cloned().collect();
        results.extend(chats.into_iter().map(|jid| PaletteItem::Chat { jid }));

        if !query.is_empty() {
            // People you haven't chatted with yet.
            results.extend(
                self.session.store
                    .contact_list(&query)
                    .into_iter()
                    .filter(|(jid, _)| !known.contains(jid) && self.session.store.get(jid).is_none_or(|c| c.messages.is_empty()))
                    .take(5)
                    .map(|(jid, name)| PaletteItem::Contact { jid, name }),
            );
        }

        if query.chars().count() >= 2 {
            // Message text, newest first.
            let mut hits: Vec<PaletteItem> = Vec::new();
            for chat in self.session.store.sorted() {
                for m in chat.messages.iter().rev() {
                    if m.text.to_lowercase().contains(&query) {
                        hits.push(PaletteItem::Message {
                            chat: chat.jid.clone(),
                            id: m.id.clone(),
                            snippet: snippet(&m.text, &query),
                            timestamp: m.timestamp,
                        });
                    }
                }
            }
            hits.sort_by_key(|h| match h {
                PaletteItem::Message { timestamp, .. } => std::cmp::Reverse(*timestamp),
                _ => std::cmp::Reverse(0),
            });
            hits.truncate(30);
            results.extend(hits);
        }

        // Color themes (VS Code–style): type "theme" / "color" or a pack name.
        if !query.is_empty() {
            let wants_themes = ["theme", "color", "colour", "color theme", "colour theme"]
                .iter()
                .any(|t| *t == query || t.starts_with(&query) || query.starts_with(t));
            let mut themes = Vec::new();
            if wants_themes
                || ["follow system", "system", "follow"]
                    .iter()
                    .any(|t| *t == query || t.starts_with(&query))
            {
                themes.push(PaletteItem::FollowSystem);
            }
            for pack in theme::THEMES {
                let name_l = pack.name.to_lowercase();
                if wants_themes || name_l.contains(&query) || pack.id.contains(&query) {
                    themes.push(PaletteItem::Theme {
                        id: pack.id.to_string(),
                        name: pack.name.to_string(),
                    });
                }
            }
            results.extend(themes);
        }

        if let Some(p) = self.palette_mut() {
            p.results = results;
            p.selected = 0;
        }
        cx.notify();
    }

    pub(super) fn move_palette(&mut self, delta: isize, cx: &mut Context<Self>) {
        let selected = {
            let Some(p) = self.palette_mut() else { return };
            if p.results.is_empty() {
                return;
            }
            let len = p.results.len() as isize;
            p.selected = ((p.selected as isize + delta).rem_euclid(len)) as usize;
            p.selected
        };
        self.palette_scroll.scroll_to_item(selected, gpui::ScrollStrategy::Center);
        cx.notify();
    }

    pub(super) fn activate_palette(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.palette() else { return };
        let Some(item) = p.results.get(index.unwrap_or(p.selected)).cloned() else { return };
        self.set_overlay(None);
        match item {
            PaletteItem::Contact { jid, .. } => self.start_chat(jid, window, cx),
            PaletteItem::Chat { jid } => self.open_chat(jid, window, cx),
            PaletteItem::Message { chat, id, .. } => {
                self.open_chat(chat, window, cx);
                // Scroll once the conversation's rows exist.
                self.pending_jump = Some(id);
            }
            PaletteItem::Theme { id, .. } => {
                self.change_settings(cx, |s| s.set_theme(&id));
                window.focus(&self.composer.read(cx).focus_handle(cx), cx);
            }
            PaletteItem::FollowSystem => {
                self.change_settings(cx, |s| s.set_follow_system(true));
                window.focus(&self.composer.read(cx).focus_handle(cx), cx);
            }
        }
        cx.notify();
    }

    /// `docked`: drawn in the empty main area (no chat open) instead of as a
    /// pop-up over a dimmed window.
    pub(super) fn render_palette(&self, docked: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.palette()?;
        let query = crate::ui::fields::value(&self.palette_input, cx);
        let view = cx.entity().downgrade();

        // Section headings go where the kind of result changes.
        let rows: Rc<Vec<(Option<&'static str>, PaletteItem)>> = Rc::new(
            p.results
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    let kind = |it: &PaletteItem| match it {
                        PaletteItem::Chat { .. } => "Chats",
                        PaletteItem::Contact { .. } => "Start a chat",
                        PaletteItem::Message { .. } => "Messages",
                        PaletteItem::Theme { .. } | PaletteItem::FollowSystem => "Color Theme",
                    };
                    let heading = (i == 0 || kind(&p.results[i - 1]) != kind(item)).then(|| kind(item));
                    (heading, item.clone())
                })
                .collect(),
        );
        let row_data: Rc<Vec<RowData>> = Rc::new(rows.iter().map(|(_, item)| self.palette_row_data(item)).collect());
        let selected = p.selected;
        let count = rows.len();

        // Height follows result count (capped), so an empty / short list
        // doesn't leave a tall empty slab under the rows.
        const ROW_H: f32 = 80.;
        const MAX_ROWS: usize = 6;
        let visible = count.clamp(1, MAX_ROWS);
        let results_h = px((visible as f32) * ROW_H + 8.);
        let list_el: AnyElement = if count == 0 {
            div()
                .h(px(ROW_H + 8.))
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(theme::text_secondary())
                .child(if query.trim().is_empty() { "No chats yet" } else { "Nothing found" })
                .into_any_element()
        } else {
            let (rows, row_data) = (rows.clone(), row_data.clone());
            uniform_list("palette", count, move |range, _, _| {
                range
                    .map(|ix| {
                        let (heading, _) = &rows[ix];
                        let d = &row_data[ix];
                        let view = view.clone();
                        div()
                            .id(("palette-row", ix))
                            .flex()
                            .flex_col()
                            .w_full()
                            .h(px(ROW_H))
                            .justify_end()
                            .when_some(*heading, |el, h| {
                                el.child(
                                    div()
                                        .pl_4()
                                        .pr_4()
                                        .pt_3()
                                        .pb_1()
                                        .text_xs()
                                        .text_color(theme::text_secondary())
                                        .child(h),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .mx_2()
                                    .px_3()
                                    .when(heading.is_none(), |el| el.mt_2())
                                    .flex_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .when(ix == selected, |el| el.bg(theme::accent_soft()))
                                    .when(ix != selected, |el| el.hover(|s| s.bg(theme::row_hover())))
                                    .child(avatar_from(d.initials.clone(), d.color, d.avatar.clone(), 30.))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .flex_1()
                                            .min_w_0()
                                            .gap_1()
                                            .child(div().truncate().text_sm().child(d.title.clone()))
                                            .when_some(d.subtitle.clone(), |el, s| {
                                                el.child(div().truncate().text_xs().text_color(theme::text_secondary()).child(s))
                                            }),
                                    )
                                    .when_some(d.trailing.clone(), |el, t| {
                                        el.child(div().flex_none().text_xs().text_color(theme::text_secondary()).child(t))
                                    }),
                            )
                            .on_click(move |_, window, cx| {
                                let _ = view.update(cx, |this, cx| this.activate_palette(Some(ix), window, cx));
                            })
                    })
                    .collect()
            })
            .track_scroll(&self.palette_scroll)
            .h(results_h)
            .into_any_element()
        };

        let hint = |keys: &'static str, what: &'static str| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(div().px_1().rounded_sm().bg(theme::search_bg()).child(keys))
                .child(what)
        };

        let wrapper = if docked {
            div().flex().flex_1().h_full().justify_center().items_start().pt(px(90.)).bg(theme::panel_header_bg())
        } else {
            div()
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(90.))
                // Dim the chat behind so the pop-up reads as on top.
                .bg(rgba(0x000000_b3))
                .occlude()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.close_palette(window, cx)),
                )
        };
        Some(
            wrapper
                .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.move_palette(-1, cx)))
                .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.move_palette(1, cx)))
                .capture_action(cx.listener(|this, _: &Escape, window, cx| this.close_palette(window, cx)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .w(px(600.))
                        .min_w(px(600.))
                        .max_w(px(600.))
                        .rounded_xl()
                        .bg(theme::surface())
                        .shadow_lg()
                        .overflow_hidden()
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .h(px(56.))
                                .flex_none()
                                .px_4()
                                .border_b_1()
                                .border_color(theme::divider())
                                .child(icon(Icon::Search, px(18.)).text_color(theme::text_secondary()))
                                // min_w_0: long queries must clip inside the field, not widen the modal.
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_base()
                                        .child(crate::ui::fields::line(&self.palette_input)),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_xs()
                                        .px_2()
                                        .rounded_md()
                                        .bg(theme::search_bg())
                                        .text_color(theme::text_secondary())
                                        .child("esc"),
                                ),
                        )
                        .child(div().flex_none().py_1().child(list_el))
                        .child(
                            div()
                                .flex()
                                .gap_4()
                                .px_4()
                                .py_3()
                                .border_t_1()
                                .border_color(theme::divider())
                                .text_xs()
                                .text_color(theme::text_secondary())
                                .child(hint("↑↓", "navigate"))
                                .child(hint("⏎", "open"))
                                .child(hint("esc", if docked { "clear" } else { "close" })),
                        ),
                )
                .into_any_element(),
        )
    }

    fn palette_row_data(&self, item: &PaletteItem) -> RowData {
        match item {
            PaletteItem::Chat { jid } => {
                let chat = self.session.store.get(jid);
                let last = chat.and_then(|c| c.messages.last());
                RowData {
                    title: chat.map(|c| c.display_name()).unwrap_or_default().into(),
                    subtitle: last.map(|m| first_line(&m.text).into()),
                    trailing: Some(if jid.is_group() { "Group".into() } else { last.map(|m| format::list_time(m.timestamp)).unwrap_or_default().into() }),
                    initials: chat.map(|c| c.initials()).unwrap_or_default().into(),
                    color: chat.map(chat_color).unwrap_or(theme::accent()),
                    avatar: chat.and_then(|c| c.avatar.clone()),
                }
            }
            PaletteItem::Contact { jid, name } => RowData {
                title: name.clone().into(),
                subtitle: Some(format!("+{}", jid.user()).into()),
                trailing: None,
                initials: name.chars().filter(|c| c.is_alphanumeric()).take(1).collect::<String>().to_uppercase().into(),
                color: sender_color(jid),
                avatar: None,
            },
            PaletteItem::Message { chat, snippet, timestamp, id } => {
                let c = self.session.store.get(chat);
                let from = self.session.store.message(chat, id).map(|m| {
                    if m.from_me {
                        "You".to_string()
                    } else if let Some(s) = &m.sender_jid {
                        self.session.store.sender_name(s, m.sender_name.as_deref()).name
                    } else {
                        c.map(|c| c.display_name()).unwrap_or_default()
                    }
                });
                let chat_name = c.map(|c| c.display_name()).unwrap_or_default();
                RowData {
                    title: snippet.clone().into(),
                    subtitle: Some(match from {
                        Some(from) if c.is_some_and(|c| c.is_group()) => format!("{from} in {chat_name}"),
                        Some(from) => from,
                        None => chat_name,
                    }
                    .into()),
                    trailing: Some(format::list_time(*timestamp).into()),
                    initials: c.map(|c| c.initials()).unwrap_or_default().into(),
                    color: c.map(chat_color).unwrap_or(theme::accent()),
                    avatar: c.and_then(|c| c.avatar.clone()),
                }
            }
            PaletteItem::Theme { name, id } => {
                let pack = theme::get(id);
                RowData {
                    title: format!("Color Theme: {name}").into(),
                    subtitle: Some(id.clone().into()),
                    trailing: None,
                    initials: "Aa".into(),
                    color: pack.map(|p| rgb(p.tokens.accent)).unwrap_or(theme::accent()),
                    avatar: None,
                }
            }
            PaletteItem::FollowSystem => RowData {
                title: "Color Theme: Follow System".into(),
                subtitle: Some("WhatsApp Light / Dark from macOS".into()),
                trailing: None,
                initials: "Aa".into(),
                color: theme::accent(),
                avatar: None,
            },
        }
    }
}

pub(super) struct RowData {
    title: SharedString,
    subtitle: Option<SharedString>,
    trailing: Option<SharedString>,
    initials: SharedString,
    color: Rgba,
    avatar: Option<PathBuf>,
}

#[cfg(test)]
mod tests {
    use super::snippet;

    #[test]
    fn snippet_truncates_and_centers_match() {
        assert_eq!(snippet("short", "nope"), "short");
        let long = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
        let s = snippet(long, "0123");
        assert!(s.starts_with('…'));
        assert!(s.contains("0123"));
        assert!(s.chars().count() <= 72); // ellipsis + up to 70
    }

    #[test]
    fn snippet_collapses_newlines() {
        let s = snippet("hello\nworld", "world");
        assert!(!s.contains('\n'));
        assert!(s.contains("world"));
    }
}
