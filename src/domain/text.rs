//! Pure text and link helpers.

use std::ops::Range;

use super::ids::Jid;

/// A mention in display text: `range` covers `@Name`, `jid` is who it names.
#[derive(Clone, Debug, PartialEq)]
pub struct MentionSpan {
    pub range: Range<usize>,
    pub jid: Jid,
}

/// Rewrites each `@<user part>` of a JID in `mentions` as `@<name(jid)>` and
/// returns the new text with where each mention landed in it. Only exact
/// tokens count: `@123` doesn't match inside `@1234`. Unlisted `@…` stays as is.
pub fn render_mentions(text: &str, mentions: &[Jid], name: impl Fn(&Jid) -> String) -> (String, Vec<MentionSpan>) {
    let mut out = String::with_capacity(text.len());
    let mut spans = Vec::new();
    if mentions.is_empty() {
        return (text.to_string(), spans);
    }
    let mut rest = text;
    while let Some(at) = rest.find('@') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let token_len = after.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(after.len());
        let token = &after[..token_len];
        match mentions.iter().find(|j| !token.is_empty() && j.user() == token) {
            Some(jid) => {
                let start = out.len();
                out.push('@');
                out.push_str(&name(jid));
                spans.push(MentionSpan { range: start..out.len(), jid: jid.clone() });
                rest = &after[token_len..];
            }
            None => {
                out.push('@');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    (out, spans)
}

pub fn find_links(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut finder = linkify::LinkFinder::new();
    finder.kinds(&[linkify::LinkKind::Url, linkify::LinkKind::Email]);
    // Match `www.` and bare domains the way WhatsApp does, not only http(s).
    finder.url_must_have_scheme(false);
    finder
        .links(text)
        .map(|link| link.start()..link.end())
        .collect()
}

/// What to open for a detected link (`www.` / bare host get https; emails get mailto).
pub fn link_target(url: &str) -> String {
    let lower = url.to_ascii_lowercase();
    if lower.contains('@') && !lower.contains("://") && !lower.starts_with("mailto:") {
        format!("mailto:{url}")
    } else if lower.starts_with("www.") || (!lower.contains("://") && !lower.starts_with("mailto:")) {
        format!("https://{url}")
    } else {
        url.to_string()
    }
}

/// `example.com` from a URL, for display.
pub fn link_domain(url: &str) -> String {
    let url = url.strip_prefix("mailto:").unwrap_or(url);
    if url.contains('@') && !url.contains("://") {
        return url.to_string();
    }
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split(['/', '?', '#']).next().unwrap_or(rest).trim_start_matches("www.").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_mentions_swaps_ids_for_names() {
        let a = Jid::new("919876543210@s.whatsapp.net");
        let b = Jid::new("123456789012345@lid");
        let name = |j: &Jid| if j == &a { "Asha".to_string() } else { "Ben".to_string() };
        let (text, spans) = render_mentions("hi @919876543210 and @123456789012345!", &[a.clone(), b.clone()], name);
        assert_eq!(text, "hi @Asha and @Ben!");
        assert_eq!(&text[spans[0].range.clone()], "@Asha");
        assert_eq!(spans[0].jid, a);
        assert_eq!(&text[spans[1].range.clone()], "@Ben");

        // Not listed, or only a prefix of the token: left alone.
        let (text, spans) = render_mentions("@9198765432100 mail a@b.co @555", &[a], |_| "X".into());
        assert_eq!(text, "@9198765432100 mail a@b.co @555");
        assert!(spans.is_empty());
    }

    #[test]
    fn find_links_and_targets() {
        let text = "see https://example.com/x and www.foo.org plus a@b.co";
        let links = find_links(text);
        assert!(links.len() >= 2);
        let urls: Vec<&str> = links.iter().map(|r| &text[r.clone()]).collect();
        assert!(urls.iter().any(|u| u.contains("example.com")));
        assert_eq!(link_target("www.foo.org"), "https://www.foo.org");
        assert_eq!(link_target("https://ok"), "https://ok");
        assert_eq!(link_target("a@b.co"), "mailto:a@b.co");
        assert_eq!(link_domain("https://www.example.com/path?q=1"), "example.com");
        assert_eq!(link_domain("mailto:a@b.co"), "a@b.co");
        assert_eq!(link_domain("a@b.co"), "a@b.co");
    }
}
