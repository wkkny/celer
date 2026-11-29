//! ⌘K quick switcher: one search over chats, groups, contacts and message text.

use super::*;
use gpui_kit::component::input::{Escape, MoveDown, MoveUp};

gpui::actions!(wpui, [OpenPalette]);

pub(super) struct Palette {
    pub results: Vec<PaletteItem>,
    pub selected: usize,
}

#[derive(Clone)]
pub(super) enum PaletteItem {
    Chat { jid: String },
    Contact { jid: String, name: String },
    Message { chat: String, id: String, snippet: String, timestamp: i64 },
}

impl PaletteItem {
    fn chat_jid(&self) -> &str {
        match self {
            PaletteItem::Chat { jid } | PaletteItem::Contact { jid, .. } => jid,
            PaletteItem::Message { chat, .. } => chat,
        }
    }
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

impl Wpui {
    pub(super) fn open_palette(&mut self, _: &OpenPalette, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.close_palette(window, cx);
            return;
        }
        crate::fields::clear(&self.palette_input, window, cx);
        self.palette = Some(Palette { results: Vec::new(), selected: 0 });
        self.refresh_palette(cx);
        window.focus(&self.palette_input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    pub(super) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        window.focus(&self.composer.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    /// Recomputes results for the current query.
    pub(super) fn refresh_palette(&mut self, cx: &mut Context<Self>) {
        let query = crate::fields::value_trimmed(&self.palette_input, cx).to_lowercase();
        let digits: String = query.chars().filter(|c| c.is_ascii_digit()).collect();
        let mut results = Vec::new();

        // Chats and groups: recent first; everything when the query is empty.
        let chats: Vec<String> = self
            .store
            .sorted()
            .into_iter()
            .filter(|c| !c.messages.is_empty() || c.is_group())
            .filter(|c| {
                query.is_empty()
                    || c.display_name().to_lowercase().contains(&query)
                    || (digits.len() >= 3 && c.jid.contains(&digits))
            })
            .take(if query.is_empty() { 8 } else { 12 })
            .map(|c| c.jid.clone())
            .collect();
        let known: HashSet<String> = chats.iter().cloned().collect();
        results.extend(chats.into_iter().map(|jid| PaletteItem::Chat { jid }));

        if !query.is_empty() {
            // People you haven't chatted with yet.
            results.extend(
                self.store
                    .contact_list(&query)
                    .into_iter()
                    .filter(|(jid, _)| !known.contains(jid) && self.store.get(jid).is_none_or(|c| c.messages.is_empty()))
                    .take(5)
                    .map(|(jid, name)| PaletteItem::Contact { jid, name }),
            );
        }

        if query.chars().count() >= 2 {
            // Message text, newest first.
            let mut hits: Vec<PaletteItem> = Vec::new();
            for chat in self.store.sorted() {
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

        if let Some(p) = &mut self.palette {
            p.results = results;
            p.selected = 0;
        }
        cx.notify();
    }

    pub(super) fn move_palette(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.palette
            && !p.results.is_empty()
        {
            let len = p.results.len() as isize;
            p.selected = ((p.selected as isize + delta).rem_euclid(len)) as usize;
            self.palette_scroll.scroll_to_item(p.selected, gpui::ScrollStrategy::Center);
            cx.notify();
        }
    }

    pub(super) fn activate_palette(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.palette else { return };
        let Some(item) = p.results.get(index.unwrap_or(p.selected)).cloned() else { return };
        self.palette = None;
        let jid = item.chat_jid().to_string();
        match item {
            PaletteItem::Contact { .. } => self.start_chat(jid, window, cx),
            PaletteItem::Chat { .. } => self.open_chat(jid, window, cx),
            PaletteItem::Message { id, .. } => {
                self.open_chat(jid, window, cx);
                // Scroll once the conversation's rows exist.
                self.pending_jump = Some(id);
            }
        }
        cx.notify();
    }

    pub(super) fn render_palette(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.palette.as_ref()?;
        let query = crate::fields::value(&self.palette_input, cx);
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
                    };
                    let heading = (i == 0 || kind(&p.results[i - 1]) != kind(item)).then(|| kind(item));
                    (heading, item.clone())
                })
                .collect(),
        );
        let row_data: Rc<Vec<RowData>> = Rc::new(rows.iter().map(|(_, item)| self.palette_row_data(item)).collect());
        let selected = p.selected;
        let count = rows.len();

        let list_el: AnyElement = if count == 0 {
            div()
                .p_6()
                .text_sm()
                .text_center()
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
                            .h(px(58.))
                            .justify_end()
                            .px_2()
                            .when_some(*heading, |el, h| {
                                el.child(div().px_2().pb(px(2.)).text_xs().text_color(theme::text_secondary()).child(h))
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .h(px(heading.map_or(54., |_| 38.)))
                                    .px_2()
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
            .h(px((count.min(8) as f32) * 58. + 8.))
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

        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .pt(px(90.))
                .bg(rgba(0x0b141a_40))
                .occlude()
                .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.move_palette(-1, cx)))
                .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.move_palette(1, cx)))
                .capture_action(cx.listener(|this, _: &Escape, window, cx| this.close_palette(window, cx)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .w(px(600.))
                        .max_h(px(560.))
                        .rounded_xl()
                        .bg(theme::surface())
                        .shadow_lg()
                        .overflow_hidden()
                        .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close_palette(window, cx)))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .h(px(56.))
                                .px_4()
                                .border_b_1()
                                .border_color(theme::divider())
                                .child(icon(Icon::Search, px(18.)).text_color(theme::text_secondary()))
                                .child(div().flex_1().text_base().child(crate::fields::line(&self.palette_input)))
                                .child(div().text_xs().px_2().rounded_md().bg(theme::search_bg()).text_color(theme::text_secondary()).child("esc")),
                        )
                        .child(div().py_1().child(list_el))
                        .child(
                            div()
                                .flex()
                                .gap_4()
                                .px_4()
                                .py_2()
                                .border_t_1()
                                .border_color(theme::divider())
                                .text_xs()
                                .text_color(theme::text_secondary())
                                .child(hint("↑↓", "navigate"))
                                .child(hint("⏎", "open"))
                                .child(hint("esc", "close")),
                        ),
                )
                .into_any_element(),
        )
    }

    fn palette_row_data(&self, item: &PaletteItem) -> RowData {
        match item {
            PaletteItem::Chat { jid } => {
                let chat = self.store.get(jid);
                let last = chat.and_then(|c| c.messages.last());
                RowData {
                    title: chat.map(|c| c.display_name()).unwrap_or_default().into(),
                    subtitle: last.map(|m| first_line(&m.text).into()),
                    trailing: Some(if jid.ends_with("@g.us") { "Group".into() } else { last.map(|m| data::list_time(m.timestamp)).unwrap_or_default().into() }),
                    initials: chat.map(|c| c.initials()).unwrap_or_default().into(),
                    color: chat.map(|c| c.avatar_color()).unwrap_or(theme::accent()),
                    avatar: chat.and_then(|c| c.avatar.clone()),
                }
            }
            PaletteItem::Contact { jid, name } => RowData {
                title: name.clone().into(),
                subtitle: Some(format!("+{}", jid.split('@').next().unwrap_or_default()).into()),
                trailing: None,
                initials: name.chars().filter(|c| c.is_alphanumeric()).take(1).collect::<String>().to_uppercase().into(),
                color: sender_color(jid),
                avatar: None,
            },
            PaletteItem::Message { chat, snippet, timestamp, id } => {
                let c = self.store.get(chat);
                let from = self.store.message(chat, id).map(|m| {
                    if m.from_me {
                        "You".to_string()
                    } else if let Some(s) = &m.sender_jid {
                        self.store.sender_name(s, m.sender_name.as_deref()).name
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
                    trailing: Some(data::list_time(*timestamp).into()),
                    initials: c.map(|c| c.initials()).unwrap_or_default().into(),
                    color: c.map(|c| c.avatar_color()).unwrap_or(theme::accent()),
                    avatar: c.and_then(|c| c.avatar.clone()),
                }
            }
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
