//! Links in messages: clickable text, preview cards, and a per-chat panel
//! listing every link shared in the conversation.

use std::ops::Range;

use gpui::{HighlightStyle, InteractiveText, StyledText, UnderlineStyle};

use super::*;
use super::SidePanel;
use crate::domain::model::MessageId;

/// A link preview as shown in a bubble.
#[derive(Clone, PartialEq)]
pub(super) struct PreviewRow {
    pub url: SharedString,
    pub title: Option<SharedString>,
    pub description: Option<SharedString>,
    pub domain: SharedString,
    pub thumbnail: Option<PathBuf>,
}

impl PreviewRow {
    pub fn new(p: &crate::domain::model::LinkPreview) -> Self {
        Self {
            url: text::link_target(&p.url).into(),
            title: p.title.clone().map(Into::into),
            description: p.description.clone().map(Into::into),
            domain: text::link_domain(&p.url).into(),
            thumbnail: p.thumbnail.clone().filter(|t| t.exists()),
        }
    }
}

fn link_color(on_accent: bool) -> Rgba {
    if on_accent { rgb(0xffffff) } else { theme::link() }
}

#[derive(Debug, PartialEq)]
enum SpanKind {
    Link(String),
    Mention(Jid),
}

/// Combines mention spans and link ranges into one sorted, non-overlapping list.
/// Any link overlapping a mention is dropped so the mention wins.
fn merge_spans(
    text: &str,
    links: &[Range<usize>],
    mentions: &[text::MentionSpan],
) -> Vec<(Range<usize>, SpanKind)> {
    let mut out = Vec::with_capacity(links.len() + mentions.len());
    for m in mentions {
        if m.range.start < m.range.end && m.range.end <= text.len() {
            out.push((m.range.clone(), SpanKind::Mention(m.jid.clone())));
        }
    }
    for r in links {
        if r.start < r.end
            && r.end <= text.len()
            && !mentions.iter().any(|m| r.start < m.range.end && m.range.start < r.end)
        {
            out.push((r.clone(), SpanKind::Link(text::link_target(&text[r.clone()]))));
        }
    }
    out.sort_by_key(|(r, _)| (r.start, r.end));
    out
}

/// Message text with its links (underlined) and `@mentions` (bold, no underline)
/// coloured and clickable.
pub(super) fn rich_text(
    id: &MessageId,
    text: &SharedString,
    links: &[Range<usize>],
    mentions: &[text::MentionSpan],
    on_accent: bool,
    view: WeakEntity<Celer>,
) -> AnyElement {
    let spans = merge_spans(text, links, mentions);
    if spans.is_empty() {
        return text.clone().into_any_element();
    }
    let color: gpui::Hsla = link_color(on_accent).into();
    let link_style = HighlightStyle {
        color: Some(color),
        underline: Some(UnderlineStyle { thickness: px(1.), color: Some(color), wavy: false }),
        ..Default::default()
    };
    let mention_style = HighlightStyle {
        color: Some(color),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..Default::default()
    };
    let styled = StyledText::new(text.clone()).with_highlights(spans.iter().map(|(r, kind)| {
        let style = match kind {
            SpanKind::Link(_) => link_style,
            SpanKind::Mention(_) => mention_style,
        };
        (r.clone(), style)
    }));
    let ranges: Vec<Range<usize>> = spans.iter().map(|(r, _)| r.clone()).collect();
    let targets: Vec<SpanKind> = spans.into_iter().map(|(_, kind)| kind).collect();
    InteractiveText::new(SharedString::from(format!("text-{id}")), styled)
    .on_click(ranges, move |ix, window, cx| match targets.get(ix) {
        Some(SpanKind::Link(url)) => open_path(url),
        Some(SpanKind::Mention(jid)) => {
            let jid = jid.clone();
            let _ = view.update(cx, |this, cx| this.open_mention(&jid, window, cx));
        }
        None => {}
    })
    .into_any_element()
}

/// The card shown above a message's text when it carries a link preview.
pub(super) fn preview_card(id: &MessageId, p: &PreviewRow, on_accent: bool) -> impl IntoElement {
    let (bg, title_color, detail_color) = if on_accent {
        (rgba(0xffffff_26), rgb(0xffffff), rgba(0xffffff_cc))
    } else {
        (theme::overlay_soft(), theme::text_primary(), theme::text_secondary())
    };
    let url = p.url.to_string();
    div()
        .id(SharedString::from(format!("preview-{id}")))
        .flex()
        .gap_2()
        .w(px(300.))
        .mb_1()
        .p(px(6.))
        .rounded(px(12.))
        .bg(bg)
        .cursor_pointer()
        .when_some(p.thumbnail.clone(), |el, thumb| {
            el.child(img(thumb).flex_none().size(px(64.)).rounded(px(8.)).object_fit(ObjectFit::Cover))
        })
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(1.))
                .when_some(p.title.clone(), |el, t| {
                    el.child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(title_color).line_clamp(2).child(t))
                })
                .when_some(p.description.clone(), |el, d| {
                    el.child(div().text_xs().text_color(detail_color).line_clamp(2).child(d))
                })
                .child(div().text_xs().text_color(detail_color).truncate().child(p.domain.clone())),
        )
        .on_click(move |_, _, _| open_path(&url))
}

/// One shared link, for the panel.
struct SharedLink {
    url: String,
    title: Option<String>,
    who: String,
    when: String,
}

impl Celer {
    pub(super) fn toggle_links_panel(&mut self, cx: &mut Context<Self>) {
        if self.links_panel_open() {
            self.side_panel = None;
        } else {
            self.side_panel = Some(SidePanel::Links);
        }
        cx.notify();
    }

    fn shared_links(&self, chat: &Chat) -> Vec<SharedLink> {
        let mut out = Vec::new();
        for m in chat.messages.iter().rev() {
            let ranges = text::find_links(&m.text);
            if ranges.is_empty() {
                continue;
            }
            let who = if m.from_me {
                "You".to_string()
            } else if let Some(jid) = &m.sender_jid {
                self.session.store.sender_name(jid, m.sender_name.as_deref()).name
            } else {
                chat.display_name()
            };
            for r in ranges {
                let raw = &m.text[r];
                let title = m.link.as_ref().filter(|l| l.url == raw).and_then(|l| l.title.clone());
                out.push(SharedLink {
                    url: text::link_target(raw),
                    title,
                    who: who.clone(),
                    when: format::list_time(m.timestamp),
                });
            }
        }
        out
    }

    pub(super) fn render_links_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.links_panel_open() {
            return None;
        }
        let chat = self.selected.as_ref().and_then(|j| self.session.store.get(j))?;
        let links = self.shared_links(chat);
        let count = links.len();
        let rows = Rc::new(links);
        let list: AnyElement = if count == 0 {
            div()
                .p_6()
                .text_sm()
                .text_center()
                .text_color(theme::text_secondary())
                .child("No links shared in this chat yet")
                .into_any_element()
        } else {
            let view = cx.entity().downgrade();
            uniform_list("links", count, move |range, _, _| {
                range
                    .map(|ix| {
                        let l = &rows[ix];
                        let (open_url, copy_url) = (l.url.clone(), l.url.clone());
                        let view = view.clone();
                        let group = SharedString::from(format!("link-{ix}"));
                        div()
                            .id(("link-row", ix))
                            .group(group.clone())
                            .flex()
                            .items_center()
                            .gap_3()
                            .w_full()
                            .h(px(64.))
                            .px_4()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::row_hover()))
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .size(px(36.))
                                    .rounded(px(10.))
                                    .bg(theme::search_bg())
                                    .child(icon(Icon::Link, px(16.)).text_color(theme::text_secondary())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_sm()
                                            .child(l.title.clone().unwrap_or_else(|| text::link_domain(&l.url))),
                                    )
                                    .child(div().truncate().text_xs().text_color(theme::link()).child(l.url.clone()))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_xs()
                                            .text_color(theme::text_secondary())
                                            .child(format!("{} · {}", l.who, l.when)),
                                    ),
                            )
                            .child(
                                div()
                                    .id(("copy-link", ix))
                                    .tooltip(tip("Copy link"))
                                    .p_1()
                                    .rounded_md()
                                    .opacity(0.)
                                    .group_hover(group, |s| s.opacity(1.))
                                    .hover(|s| s.bg(theme::search_bg()))
                                    .child(icon(Icon::Copy, px(15.)).text_color(theme::text_secondary()))
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_url.clone()));
                                        let _ = view.update(cx, |this, cx| this.show_notice("Link copied", cx));
                                    }),
                            )
                            .on_click(move |_, _, _| open_path(&open_url))
                    })
                    .collect()
            })
            .flex_1()
            .into_any_element()
        };

        Some(
            div()
                .flex()
                .flex_col()
                .w(px(360.))
                .h_full()
                .flex_none()
                .border_l_1()
                .border_color(theme::divider())
                .bg(theme::sidebar_bg())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .h(px(64.))
                        .px_4()
                        .flex_none()
                        .border_b_1()
                        .border_color(theme::divider())
                        .child(
                            div()
                                .id("close-links")
                                .tooltip(tip("Close links"))
                                .p_1()
                                .rounded_full()
                                .cursor_pointer()
                                .hover(|s| s.bg(theme::search_bg()))
                                .child(icon(Icon::X, px(20.)).text_color(theme::text_secondary()))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if matches!(this.side_panel, Some(SidePanel::Links)) {
                                        this.side_panel = None;
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(div().flex_1().font_weight(FontWeight::MEDIUM).child("Links"))
                        .child(div().text_xs().text_color(theme::text_secondary()).child(format!("{count}"))),
                )
                .child(list)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_spans_sorts_and_drops_overlapping_links() {
        let text = "see https://a.co and @Alice.dev then www.b.org";
        let links = text::find_links(text);
        let jid = Jid::new("15551234567@s.whatsapp.net");
        let mention_start = text.find("@Alice.dev").unwrap();
        let mention_end = mention_start + "@Alice.dev".len();
        let mentions = vec![text::MentionSpan { range: mention_start..mention_end, jid: jid.clone() }];

        let spans = merge_spans(text, &links, &mentions);
        assert_eq!(spans.len(), 3);
        assert!(matches!(&spans[0].1, SpanKind::Link(u) if u == "https://a.co"));
        assert_eq!(spans[1], (mention_start..mention_end, SpanKind::Mention(jid)));
        assert!(matches!(&spans[2].1, SpanKind::Link(u) if u == "https://www.b.org"));
        assert!(spans.windows(2).all(|w| w[0].0.end <= w[1].0.start));
    }
}
