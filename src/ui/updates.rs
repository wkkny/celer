//! App updates: check the chosen channel on launch and every few hours,
//! download in the background, then offer to restart into the new build.
//! The decision is `domain::update::is_update`; the I/O is `crate::update`.

use std::path::PathBuf;

use super::*;
use crate::domain::update::{BuildInfo, Channel, Manifest, is_update};
use crate::update;

/// How often to look for a new build while the app stays open.
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Clone, Debug, Default)]
pub(super) enum UpdateState {
    #[default]
    Idle,
    Checking,
    UpToDate,
    /// Newer build published, but this copy can't replace itself (not
    /// running from Celer.app, e.g. `cargo run`).
    Available(Manifest),
    Downloading(Manifest),
    /// Downloaded and verified; restarting installs it.
    Ready { manifest: Manifest, staged: PathBuf },
    Failed(String),
}

impl Celer {
    /// Checks now and then every `CHECK_EVERY`, while automatic updates are on.
    pub(super) fn start_update_checks(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                let keep_going = this.update(cx, |this, cx| {
                    if this.settings.auto_update {
                        this.check_for_updates(false, cx);
                    }
                });
                if keep_going.is_err() {
                    break;
                }
                cx.background_executor().timer(CHECK_EVERY).await;
            }
        })
        .detach();
    }

    /// Looks for a newer build on the chosen channel and, if this copy can
    /// install it, downloads it. `manual`: the user asked, so say what happened.
    pub(super) fn check_for_updates(&mut self, manual: bool, cx: &mut Context<Self>) {
        if matches!(self.update, UpdateState::Checking | UpdateState::Downloading(_) | UpdateState::Ready { .. }) {
            return;
        }
        let channel = self.settings.update_channel;
        self.update = UpdateState::Checking;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let fetched = cx.background_executor().spawn(async move { update::fetch_manifest(channel) }).await;
            let _ = this.update(cx, |this, cx| this.on_manifest(fetched, channel, manual, cx));
        })
        .detach();
    }

    fn on_manifest(&mut self, fetched: Result<Manifest, String>, channel: Channel, manual: bool, cx: &mut Context<Self>) {
        let manifest = match fetched {
            Ok(m) => m,
            Err(e) => {
                eprintln!("celer: update check failed: {e}");
                self.update = UpdateState::Failed(e);
                if manual {
                    self.show_notice("Couldn't check for updates", cx);
                }
                cx.notify();
                return;
            }
        };
        if !is_update(&BuildInfo::current(), channel, &manifest) {
            self.update = UpdateState::UpToDate;
            if manual {
                self.show_notice("Celer is up to date", cx);
            }
            cx.notify();
            return;
        }
        if update::current_bundle().is_none() {
            if manual {
                self.show_notice(format!("{} is available (install it from GitHub Releases)", manifest.version), cx);
            }
            self.update = UpdateState::Available(manifest);
            cx.notify();
            return;
        }
        self.update = UpdateState::Downloading(manifest.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let m = manifest.clone();
            let staged = cx.background_executor().spawn(async move { update::download(&m) }).await;
            let _ = this.update(cx, |this, cx| {
                this.update = match staged {
                    Ok(staged) => UpdateState::Ready { manifest, staged },
                    Err(e) => {
                        eprintln!("celer: update download failed: {e}");
                        if manual {
                            this.show_notice("Couldn't download the update", cx);
                        }
                        UpdateState::Failed(e)
                    }
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Swaps in the downloaded build and quits; it relaunches itself.
    pub(super) fn restart_to_update(&mut self, cx: &mut Context<Self>) {
        let UpdateState::Ready { staged, .. } = &self.update else { return };
        match update::install_and_relaunch(staged) {
            Ok(()) => cx.quit(),
            Err(e) => {
                eprintln!("celer: update install failed: {e}");
                self.update = UpdateState::Failed(e);
                self.show_notice("Couldn't install the update", cx);
            }
        }
    }

    /// The channel changed: forget what the old one offered and look again.
    pub(super) fn set_update_channel(&mut self, channel: Channel, cx: &mut Context<Self>) {
        if self.settings.update_channel == channel {
            return;
        }
        self.change_settings(cx, |s| s.update_channel = channel);
        self.update = UpdateState::Idle;
        self.check_for_updates(true, cx);
    }

    /// One line describing where updates stand, for Settings.
    pub(super) fn update_status(&self) -> String {
        match &self.update {
            UpdateState::Idle => "Not checked yet".into(),
            UpdateState::Checking => "Checking…".into(),
            UpdateState::UpToDate => "Up to date".into(),
            UpdateState::Available(m) => format!("{} is available", m.version),
            UpdateState::Downloading(m) => format!("Downloading {}…", m.version),
            UpdateState::Ready { manifest, .. } => format!("{} is ready: restart to update", manifest.version),
            UpdateState::Failed(e) => format!("Last check failed: {e}"),
        }
    }

    /// A small "restart to update" pill once an update is downloaded.
    pub(super) fn render_update_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let UpdateState::Ready { manifest, .. } = &self.update else { return None };
        Some(
            div()
                .absolute()
                .top(px(10.))
                .right(px(16.))
                .child(
                    div()
                        .id("update-ready")
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_1()
                        .rounded_full()
                        .bg(theme::accent())
                        .text_sm()
                        .text_color(rgb(0xffffff))
                        .shadow_md()
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::accent_dark()))
                        .tooltip(tip(format!("Install Celer {} and restart", manifest.version)))
                        .child(icon(Icon::Download, px(14.)).text_color(rgb(0xffffff)))
                        .child("Restart to update")
                        .on_click(cx.listener(|this, _, _, cx| this.restart_to_update(cx))),
                )
                .into_any_element(),
        )
    }
}
