//! What's open on top of, or beside, the conversation. Each slot holds at most
//! one thing, so "two panels open at once" can't be represented, and opening
//! one closes the other without anyone remembering to.

use std::time::Instant;

use super::mention_picker::MentionPicker;
use super::palette::Palette;
use super::panels::GroupPanel;
use super::viewer::Viewer;
use super::{ReplyDraft, Celer};

/// Drawn over the whole window.
pub(super) enum Overlay {
    Settings,
    /// The ⌘K switcher.
    Palette(Palette),
    /// The full-window media viewer.
    Viewer(Viewer),
}

/// Drawn beside the open conversation.
pub(super) enum SidePanel {
    Group(GroupPanel),
    /// Links shared in the open chat.
    Links,
}

/// The message composer's own state (its text lives in the `TextareaState`).
#[derive(Default)]
pub(super) struct ComposerState {
    /// The message the next send replies to.
    pub replying: Option<ReplyDraft>,
    /// The emoji / GIF / sticker grid is open.
    pub emoji_open: bool,
    /// Which tab of that grid.
    pub tab: super::ComposerTab,
    /// When a click outside last closed the grid (so its own button can't reopen it).
    pub emoji_closed: Option<Instant>,
    /// Active `@` mention suggestions above the composer.
    pub mention: Option<MentionPicker>,
    /// `@` byte offset dismissed via Esc, kept closed until the caret leaves it.
    pub mention_dismissed: Option<usize>,
}

impl Celer {
    /// Opens (or, with `None`, closes) the overlay. Replacing the media viewer
    /// stops its video, whichever way it goes away.
    pub(super) fn set_overlay(&mut self, overlay: Option<Overlay>) {
        if matches!(self.overlay, Some(Overlay::Viewer(_))) {
            self.playing.borrow_mut().take();
        }
        self.overlay = overlay;
    }

    pub(super) fn settings_open(&self) -> bool {
        matches!(self.overlay, Some(Overlay::Settings))
    }

    pub(super) fn palette(&self) -> Option<&Palette> {
        match &self.overlay {
            Some(Overlay::Palette(p)) => Some(p),
            _ => None,
        }
    }

    pub(super) fn palette_mut(&mut self) -> Option<&mut Palette> {
        match &mut self.overlay {
            Some(Overlay::Palette(p)) => Some(p),
            _ => None,
        }
    }

    pub(super) fn viewer(&self) -> Option<&Viewer> {
        match &self.overlay {
            Some(Overlay::Viewer(v)) => Some(v),
            _ => None,
        }
    }

    pub(super) fn viewer_mut(&mut self) -> Option<&mut Viewer> {
        match &mut self.overlay {
            Some(Overlay::Viewer(v)) => Some(v),
            _ => None,
        }
    }

    pub(super) fn group_panel(&self) -> Option<&GroupPanel> {
        match &self.side_panel {
            Some(SidePanel::Group(p)) => Some(p),
            _ => None,
        }
    }

    pub(super) fn group_panel_mut(&mut self) -> Option<&mut GroupPanel> {
        match &mut self.side_panel {
            Some(SidePanel::Group(p)) => Some(p),
            _ => None,
        }
    }

    pub(super) fn links_panel_open(&self) -> bool {
        matches!(self.side_panel, Some(SidePanel::Links))
    }
}
