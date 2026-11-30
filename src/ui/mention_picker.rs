//! Composer `@` mention suggestion popup and inline mention token rendering.

use gpui_kit::component::input::{InlineToken, InlineTokenContext};

use super::*;
use crate::domain::store::MentionCandidate;

/// Active `@` mention suggestions for the open group composer.
pub(super) struct MentionPicker {
    /// Byte offset of `@` in the composer text.
    pub anchor: usize,
    /// Text between `@` and the caret.
    pub query: String,
    /// Matching group participants, already filtered and ordered by `Store`.
    pub items: Vec<MentionCandidate>,
    /// Currently highlighted row in `items`.
    pub selected: usize,
}

struct MentionRowData {
    name: SharedString,
    detail: Option<SharedString>,
    initials: SharedString,
    color: Rgba,
    avatar: Option<PathBuf>,
}

/// Renders an atomic `@Name` mention token inside the composer textarea.
pub(super) fn render_token(token: &InlineTokenContext, _: &mut Window, _: &mut App) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .h(token.line_height())
        .max_w(token.available_width())
        .px(px(4.))
        .rounded(px(5.))
        .bg(if token.is_selected() { theme::selection() } else { theme::accent_soft() })
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::accent_dark())
        .child(div().min_w_0().truncate().child(token.token().label().clone()))
}

/// Returns whether an existing inline token covers `anchor` or overlaps `anchor..cursor`.
fn overlaps_token(tokens: &[gpui_kit::component::input::InlineTokenSpan], anchor: usize, cursor: usize) -> bool {
    tokens.iter().any(|span| {
        let range = span.range();
        range.start == anchor || (range.start < cursor && anchor < range.end)
    })
}

/// Wraps `current + delta` within `0..len`.
fn wrapped_index(current: usize, delta: isize, len: usize) -> usize {
    (current as isize + delta).rem_euclid(len as isize) as usize
}

impl Celer {
    pub(super) fn mention_picker_open(&self) -> bool {
        self.composer_state.mention.is_some()
    }

    /// Closes the mention popup (on chat switch, send, or blur).
    pub(super) fn close_mention_picker(&mut self, cx: &mut Context<Self>) {
        self.composer_state.mention_dismissed = None;
        if self.composer_state.mention.take().is_some() {
            cx.notify();
        }
    }

    /// Dismisses the popup on Esc without disturbing the draft, reply, or emoji grid.
    pub(super) fn dismiss_mention_picker(&mut self, cx: &mut Context<Self>) {
        if let Some(picker) = self.composer_state.mention.take() {
            self.composer_state.mention_dismissed = Some(picker.anchor);
            cx.notify();
        }
    }

    /// Keeps the mention popup in sync with the composer's text, selection, and caret.
    pub(super) fn sync_mention_picker(&mut self, cx: &mut Context<Self>) {
        let Some(chat) = self.selected.as_ref().filter(|j| j.is_group()).cloned() else {
            self.close_mention_picker(cx);
            return;
        };

        let active: Option<(usize, String)> = {
            let state = self.composer.read(cx);
            let cursor = state.cursor();
            let sel = state.selected_range();
            if !sel.is_empty() || cursor == 0 {
                None
            } else {
                let value = state.value();
                text::mention_query(&value, cursor).and_then(|(anchor, query)| {
                    (!overlaps_token(state.tokens(), anchor, cursor)).then(|| (anchor, query.to_string()))
                })
            }
        };

        let Some((anchor, query)) = active else {
            self.close_mention_picker(cx);
            return;
        };
        if self.composer_state.mention_dismissed == Some(anchor) {
            return;
        }
        self.composer_state.mention_dismissed = None;

        // Cursor blinks notify the textarea every ~500ms; skip rebuilding when unchanged.
        if let Some(picker) = &self.composer_state.mention
            && picker.anchor == anchor
            && picker.query == query
        {
            return;
        }

        let items = self.session.store.mention_candidates(&chat, &query);
        if items.is_empty() {
            if self.composer_state.mention.take().is_some() {
                cx.notify();
            }
            return;
        }

        let prev_jid = self
            .composer_state
            .mention
            .as_ref()
            .filter(|p| p.anchor == anchor)
            .and_then(|p| p.items.get(p.selected))
            .map(|c| c.jid.clone());
        let selected = prev_jid
            .and_then(|jid| items.iter().position(|c| c.jid == jid))
            .unwrap_or(0);
        self.mention_scroll.reset(items.len());
        self.mention_scroll.scroll_to_reveal_item(selected);
        self.composer_state.mention = Some(MentionPicker { anchor, query, items, selected });
        cx.notify();
    }

    pub(super) fn move_mention_picker(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(picker) = self.composer_state.mention.as_mut() else { return };
        if picker.items.is_empty() {
            return;
        }
        picker.selected = wrapped_index(picker.selected, delta, picker.items.len());
        self.mention_scroll.scroll_to_reveal_item(picker.selected);
        cx.notify();
    }

    /// Replaces `@query` with an atomic `@Name` mention token followed by a space.
    pub(super) fn accept_mention(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.composer_state.mention.take() else { return };
        self.composer_state.mention_dismissed = None;
        let Some(candidate) = picker.items.get(index.unwrap_or(picker.selected)).cloned() else {
            cx.notify();
            return;
        };

        let token = InlineToken::new(candidate.jid.as_str().to_string(), format!("@{}", candidate.name));
        self.composer.update(cx, |state, cx| {
            let len = state.value().len();
            let end = state.cursor().max(picker.anchor).min(len);
            let start = picker.anchor.min(end);
            if state.replace_range_with_token(start..end, token, window, cx).is_ok() {
                state.insert(" ", window, cx);
            }
        });
        window.focus(&self.composer.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    /// Collects the unique JIDs of inline mention tokens currently in the composer.
    pub(super) fn composer_mentions(&self, cx: &App) -> Vec<Jid> {
        let mut seen = HashSet::new();
        self.composer
            .read(cx)
            .tokens()
            .iter()
            .filter_map(|span| {
                let jid = Jid::new(span.token().id().to_string());
                seen.insert(jid.clone()).then_some(jid)
            })
            .collect()
    }

    /// Floating participant list anchored above the composer card.
    pub(super) fn render_mention_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picker = self.composer_state.mention.as_ref()?;
        if picker.items.is_empty() {
            return None;
        }
        let rows: Rc<Vec<MentionRowData>> = Rc::new(
            picker
                .items
                .iter()
                .map(|c| {
                    let key = self.session.store.canonical(&c.jid);
                    MentionRowData {
                        name: c.name.clone().into(),
                        detail: (!c.detail.is_empty()).then(|| c.detail.clone().into()),
                        initials: name_initials(&c.name).into(),
                        color: sender_color(&key),
                        avatar: self.session.store.get(&key).and_then(|chat| chat.avatar.clone()),
                    }
                })
                .collect(),
        );
        if self.mention_scroll.item_count() != rows.len() {
            self.mention_scroll.reset(rows.len());
        }

        const ROW_H: f32 = 48.;
        const MAX_ROWS: usize = 8;
        let list_h = (rows.len().min(MAX_ROWS) as f32) * ROW_H;
        let selected = picker.selected;
        let view = cx.entity().downgrade();

        let list_el = list(self.mention_scroll.clone(), move |ix, _, _| {
            let row = &rows[ix];
            let view = view.clone();
            div()
                .id(("mention-row", ix))
                .h(px(ROW_H))
                .px_2()
                .py(px(2.))
                .child(
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .rounded_lg()
                        .cursor_pointer()
                        .when(ix == selected, |el| el.bg(theme::accent_soft()))
                        .when(ix != selected, |el| el.hover(|s| s.bg(theme::row_hover())))
                        .child(avatar_from(row.initials.clone(), row.color, row.avatar.clone(), 32.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(1.))
                                .child(
                                    div()
                                        .truncate()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme::text_primary())
                                        .child(row.name.clone()),
                                )
                                .when_some(row.detail.clone(), |el, detail| {
                                    el.child(
                                        div()
                                            .truncate()
                                            .text_xs()
                                            .text_color(theme::text_secondary())
                                            .child(detail),
                                    )
                                }),
                        ),
                )
                .on_click(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.accept_mention(Some(ix), window, cx));
                })
                .into_any_element()
        })
        .h(px(list_h));

        Some(
            div()
                .absolute()
                .bottom_full()
                .left(px(16.))
                .mb(px(4.))
                .w(px(340.))
                .flex()
                .flex_col()
                .rounded_xl()
                .bg(theme::surface())
                .border_1()
                .border_color(theme::divider())
                .shadow_lg()
                .overflow_hidden()
                .occlude()
                // Keep focus on the composer textarea when clicking a row or scrolling.
                .capture_any_mouse_down(|_, window, _| window.prevent_default())
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(div().py_1().child(list_el))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::input::InputContent;

    #[test]
    fn wrapped_index_cycles_both_ways() {
        assert_eq!(wrapped_index(0, -1, 4), 3);
        assert_eq!(wrapped_index(3, 1, 4), 0);
        assert_eq!(wrapped_index(1, 1, 4), 2);
        assert_eq!(wrapped_index(0, 1, 1), 0);
    }

    #[test]
    fn overlaps_token_blocks_resolved_mentions_only() {
        let content = InputContent::new("hi @Alice @b")
            .with_token(3..9, InlineToken::new("1@s.whatsapp.net", "@Alice"))
            .unwrap();
        let tokens = content.tokens();
        // Caret at end of existing token `@Alice` must not reopen picker.
        assert!(overlaps_token(tokens, 3, 9));
        // A fresh `@b` after the token is allowed.
        assert!(!overlaps_token(tokens, 10, 12));
    }
}
