//! Outgoing mention / quote context for WhatsApp sends.

use whatsapp_rust::prelude::*;

use crate::domain::ids::Jid as AppJid;
use crate::domain::protocol::QuoteTarget;

use super::parse;

/// Build `ContextInfo` for a send: quote fields when replying, plus
/// `mentioned_jid` when the text/caption tags people.
pub(super) fn send_context(
    client: &Client,
    chat: &Jid,
    quote: Option<&QuoteTarget>,
    mentions: &[AppJid],
) -> Option<wa::ContextInfo> {
    if quote.is_none() && mentions.is_empty() {
        return None;
    }
    let mut ctx = match quote {
        Some(q) => parse::quote_context(client, chat, q),
        None => wa::ContextInfo::default(),
    };
    if !mentions.is_empty() {
        ctx.mentioned_jid = mentions.iter().map(|j| j.as_str().to_string()).collect();
    }
    Some(ctx)
}
