//! App updates: check the chosen channel on launch and every few hours,
//! download in the background, then offer to restart into the new build.
//! The decision is `domain::update::is_update`; the I/O is `crate::update`.

use std::path::PathBuf;
use std::sync::Arc;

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
    /// Fetching the new build; `Progress` is filled in as bytes arrive.
    Downloading(Manifest, Arc<update::Progress>),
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
        if matches!(self.update, UpdateState::Checking | UpdateState::Downloading(..) | UpdateState::Ready { .. }) {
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
        let progress = Arc::new(update::Progress::default());
        self.update = UpdateState::Downloading(manifest.clone(), progress.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let m = manifest.clone();
            let staged = cx.background_executor().spawn(async move { update::download(&m, &progress) }).await;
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
            UpdateState::Downloading(m, progress) => match progress.fraction() {
                Some(f) => format!("Downloading {} · {}%", m.version, (f * 100.) as u32),
                None => format!("Downloading {}…", m.version),
            },
            UpdateState::Ready { manifest, .. } => format!("{} is ready: restart to update", manifest.version),
            UpdateState::Failed(e) => format!("Last check failed: {e}"),
        }
    }

    /// Top-right pill: download progress while an update comes in, then
    /// "Restart to update".
    pub(super) fn render_update_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let UpdateState::Downloading(m, progress) = &self.update {
            return Some(download_pill(m, progress.clone()));
        }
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

/// "Downloading update · 42%" beside a progress ring; redraws a few times a
/// second (which also keeps the Settings status line current).
fn download_pill(manifest: &Manifest, progress: Arc<update::Progress>) -> AnyElement {
    use gpui::AnimationExt;
    let _ = manifest;
    div()
        .absolute()
        .top(px(10.))
        .right(px(16.))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .pl(px(8.))
                .pr_3()
                .py(px(6.))
                .rounded_full()
                .bg(theme::surface())
                .border_1()
                .border_color(theme::divider())
                .shadow_md()
                .text_xs()
                .text_color(theme::text_primary())
                .with_animation(
                    "update-progress",
                    gpui::Animation::new(Duration::from_secs(1)).repeat().with_max_fps(15.),
                    move |el, _| {
                        let fraction = progress.fraction();
                        el.child(progress_ring(fraction.unwrap_or(0.), 16.)).child(match fraction {
                            Some(f) => format!("Downloading update · {}%", (f * 100.) as u32),
                            None => "Downloading update…".to_string(),
                        })
                    },
                ),
        )
        .into_any_element()
}

/// A ring that fills clockwise from the top: a faint full track, then the
/// accent arc for `fraction` (0..=1).
fn progress_ring(fraction: f32, size: f32) -> impl IntoElement {
    let (track, fill) = (theme::divider(), theme::accent());
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let stroke = px(2.5);
            let r = (size - 2.5) / 2.;
            let c = bounds.center();
            let at = |turn: f32| {
                let a = turn * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                gpui::point(c.x + px(r * a.cos()), c.y + px(r * a.sin()))
            };
            let arc = |from: f32, to: f32| {
                let mut b = gpui::PathBuilder::stroke(stroke);
                b.move_to(at(from));
                b.arc_to(gpui::point(px(r), px(r)), px(0.), to - from > 0.5, true, at(to));
                b.build().ok()
            };
            // The track as two halves (one arc can't draw a full circle).
            for (from, to) in [(0., 0.5), (0.5, 1.)] {
                if let Some(path) = arc(from, to) {
                    window.paint_path(path, track);
                }
            }
            let f = fraction.clamp(0., 1.);
            if f > 0.002 {
                // A full ring also needs two halves.
                let segments: &[(f32, f32)] = if f >= 0.999 { &[(0., 0.5), (0.5, 1.)] } else { &[(0., f)] };
                for &(from, to) in segments {
                    if let Some(path) = arc(from, to) {
                        window.paint_path(path, fill);
                    }
                }
            }
        },
    )
    .size(px(size))
    .flex_none()
}
