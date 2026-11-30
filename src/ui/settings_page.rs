//! Settings: account, notifications, storage and appearance.

use super::*;
use crate::ui::settings::{Settings, TextSize};
use gpui_kit::component::input::Escape;
use gpui_kit::component::switch::Switch;

gpui::actions!(celer, [OpenSettings]);

/// Disk used by Celer, measured when Settings opens.
#[derive(Clone, Default)]
pub(super) struct StorageUsage {
    pub media: u64,
    pub thumbs: u64,
    pub avatars: u64,
    pub chats: u64,
    pub session: u64,
}

fn dir_size(path: &std::path::Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            _ => e.metadata().map(|m| m.len()).unwrap_or(0),
        })
        .sum()
}

fn measure() -> StorageUsage {
    let root = paths::data_dir();
    let session = ["whatsapp.db", "whatsapp.db-wal", "whatsapp.db-shm"]
        .iter()
        .map(|f| std::fs::metadata(root.join(f)).map(|m| m.len()).unwrap_or(0))
        .sum();
    StorageUsage {
        media: dir_size(&root.join("media").join("files")),
        thumbs: dir_size(&root.join("media").join("thumbs")),
        avatars: dir_size(&root.join("avatars")),
        chats: ["chats.db", "chats.db-wal", "chats.db-shm"]
            .iter()
            .map(|f| std::fs::metadata(root.join(f)).map(|m| m.len()).unwrap_or(0))
            .sum(),
        session,
    }
}

impl Celer {
    pub(super) fn open_settings(&mut self, _: &OpenSettings, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open() {
            self.close_settings(window, cx);
            return;
        }
        self.set_overlay(Some(Overlay::Settings));
        self.editing_name = false;
        window.focus(&self.settings_focus, cx);
        self.refresh_storage(cx);
        cx.notify();
    }

    pub(super) fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_open() {
            return;
        }
        self.set_overlay(None);
        window.focus(&self.composer.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    fn refresh_storage(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let usage = cx.background_executor().spawn(async { measure() }).await;
            let _ = this.update(cx, |this, cx| {
                this.storage = Some(usage);
                cx.notify();
            });
        })
        .detach();
    }

    /// Applies and saves a settings change.
    pub(super) fn change_settings(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Settings)) {
        let before = (self.settings.theme_id.clone(), self.settings.follow_system);
        f(&mut self.settings);
        self.settings.save();
        self.session.prefs = super::notify_prefs(&self.settings);
        if before != (self.settings.theme_id.clone(), self.settings.follow_system) {
            // Cached rows hold some colours; rebuild them.
            self.conversation = None;
            self.chat_rows_key = None;
        }
        cx.notify();
    }

    fn edit_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.session.store.profile().0.unwrap_or_default();
        crate::ui::fields::set_value(&self.name_input, name, window, cx);
        self.editing_name = true;
        window.focus(&self.name_input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    pub(super) fn cancel_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_name = false;
        window.focus(&self.settings_focus, cx);
        cx.notify();
    }

    fn choose_wallpaper_image(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use as wallpaper".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(src) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| {
                // Keep our own copy so moving or deleting the original is fine.
                let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("jpg").to_lowercase();
                if !matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp" | "gif") {
                    this.show_notice("Pick a JPEG, PNG, WebP or GIF image", cx);
                    return;
                }
                // A fresh name each time: GPUI caches images by path.
                let dir = paths::data_dir();
                if let Ok(entries) = std::fs::read_dir(&dir) {
                    for e in entries.flatten() {
                        if e.file_name().to_string_lossy().starts_with("wallpaper-") {
                            let _ = std::fs::remove_file(e.path());
                        }
                    }
                }
                let dest = dir.join(format!("wallpaper-{}.{ext}", storage::now()));
                match std::fs::copy(&src, &dest) {
                    Ok(_) => this.change_settings(cx, |s| s.wallpaper_image = Some(dest)),
                    Err(e) => this.show_notice(format!("Couldn't use that image: {e}"), cx),
                }
            });
        })
        .detach();
    }

    fn remove_wallpaper_image(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.settings.wallpaper_image.take() {
            let _ = std::fs::remove_file(path);
        }
        self.change_settings(cx, |_| {});
    }

    pub(super) fn save_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = crate::ui::fields::value_trimmed(&self.name_input, cx);
        if name.is_empty() {
            self.show_notice("Your name can't be empty", cx);
            return;
        }
        if Some(&name) != self.session.store.profile().0.as_ref() {
            // Shown straight away; the server confirms with a notice.
            self.act(Intent::SetName(name), cx);
        }
        self.cancel_name(window, cx);
    }

    fn clear_media(&mut self, cx: &mut Context<Self>) {
        let _ = std::fs::remove_dir_all(paths::data_dir().join("media").join("files"));
        self.session.store.forget_downloads();
        self.conversation = None;
        self.schedule_save(cx);
        self.show_notice("Downloaded media cleared", cx);
        self.refresh_storage(cx);
    }

    fn clear_avatars(&mut self, cx: &mut Context<Self>) {
        let _ = std::fs::remove_dir_all(paths::data_dir().join("avatars"));
        self.session.store.forget_avatars();
        self.session.reset_avatar_requests();
        self.schedule_save(cx);
        self.request_avatars();
        self.show_notice("Profile pictures will be downloaded again", cx);
        self.refresh_storage(cx);
    }

    pub(super) fn render_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.settings;
        let (name, phone, picture) = self.session.store.profile();

        let account = section("Account")
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .px_4()
                    .py_4()
                    .child(avatar_from(
                        name.as_deref().unwrap_or("You").chars().take(1).collect::<String>().to_uppercase().into(),
                        theme::accent(),
                        picture,
                        64.,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().text_xs().text_color(theme::text_secondary()).child("Your name"))
                            .child(if self.editing_name {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                                        this.cancel_name(window, cx);
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .flex_1()
                                            .h(px(36.))
                                            .px_3()
                                            .rounded_md()
                                            .bg(theme::page_bg())
                                            .border_1()
                                            .border_color(theme::accent())
                                            .child(crate::ui::fields::line(&self.name_input)),
                                    )
                                    .child(
                                        icon_button("save-name", Icon::Check, theme::accent_dark())
                                            .tooltip(tip_key("Save", "⏎"))
                                            .on_click(cx.listener(|this, _, window, cx| this.save_name(window, cx))),
                                    )
                                    .child(
                                        icon_button("cancel-name", Icon::X, theme::text_secondary())
                                            .tooltip(tip_key("Cancel", "Esc"))
                                            .on_click(cx.listener(|this, _, window, cx| this.cancel_name(window, cx))),
                                    )
                                    .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .h(px(36.))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_base()
                                            .text_color(theme::text_primary())
                                            .child(name.clone().unwrap_or_else(|| "Your name".into())),
                                    )
                                    .child(
                                        icon_button("edit-name", Icon::Pencil, theme::text_secondary())
                                            .tooltip(tip("Edit your name"))
                                            .on_click(cx.listener(|this, _, window, cx| this.edit_name(window, cx))),
                                    )
                                    .into_any_element()
                            })
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_secondary())
                                    .child("This is what people see when you message them."),
                            ),
                    ),
            )
            .child(row("Phone number", None, div().text_sm().text_color(theme::text_secondary()).child(phone.unwrap_or_default())))
            .child(row(
                "This computer",
                Some("Linked to your phone as a WhatsApp linked device."),
                div()
                    .id("settings-logout")
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .text_sm()
                    .cursor_pointer()
                    .text_color(theme::danger())
                    .when(self.confirm_logout, |el| el.bg(theme::danger_soft()))
                    .when(!self.confirm_logout, |el| el.hover(|s| s.bg(theme::danger_soft())))
                    .child(if self.confirm_logout { "Click again to log out" } else { "Log out" })
                    .on_click(cx.listener(|this, _, _, cx| this.logout(cx))),
            ));

        let notifications = section("Notifications")
            .child(row(
                "Message notifications",
                Some("When Celer is in the background or the chat isn't open."),
                Switch::new("set-notify")
                    .checked(s.notifications)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.change_settings(cx, |s| s.notifications = *checked)
                    })),
            ))
            .child(row(
                "Sound",
                None,
                Switch::new("set-sound")
                    .checked(s.notification_sound)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.change_settings(cx, |s| s.notification_sound = *checked)
                    })),
            ))
            .child(row(
                "Show message text",
                Some("Off shows \"New message\" instead, for privacy."),
                Switch::new("set-preview")
                    .checked(s.notification_preview)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.change_settings(cx, |s| s.notification_preview = *checked)
                    })),
            ));

        let usage = self.storage.clone();
        let size = |n: Option<u64>| n.map(format_size).unwrap_or_else(|| "…".into());
        let storage = section("Storage")
            .child(row(
                "Downloaded media",
                Some("Photos, videos, stickers and files you've opened."),
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().text_sm().text_color(theme::text_secondary()).child(size(usage.as_ref().map(|u| u.media))))
                    .child(button("clear-media", "Clear", false).on_click(cx.listener(|this, _, _, cx| this.clear_media(cx)))),
            ))
            .child(row(
                "Profile pictures",
                None,
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().text_sm().text_color(theme::text_secondary()).child(size(usage.as_ref().map(|u| u.avatars))))
                    .child(button("clear-avatars", "Clear", false).on_click(cx.listener(|this, _, _, cx| this.clear_avatars(cx)))),
            ))
            .child(row(
                "Message previews",
                Some("Small previews that come inside messages; kept so chats still show them."),
                div().text_sm().text_color(theme::text_secondary()).child(size(usage.as_ref().map(|u| u.thumbs))),
            ))
            .child(row(
                "Chat history and login",
                None,
                div()
                    .text_sm()
                    .text_color(theme::text_secondary())
                    .child(size(usage.as_ref().map(|u| u.chats + u.session))),
            ))
            .child(subheading("Download automatically"))
            .child(row(
                "Photos",
                None,
                Switch::new("auto-photos")
                    .checked(s.auto_photos)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.change_settings(cx, |s| s.auto_photos = *checked)
                    })),
            ))
            .child(row(
                "Stickers",
                None,
                Switch::new("auto-stickers")
                    .checked(s.auto_stickers)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.change_settings(cx, |s| s.auto_stickers = *checked)
                    })),
            ))
            .child(row(
                "GIFs",
                Some("Videos and documents always wait for a click."),
                Switch::new("auto-gifs")
                    .checked(s.auto_gifs)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.change_settings(cx, |s| s.auto_gifs = *checked)
                    })),
            ));

        let size_choice = |size: TextSize, label: &'static str| {
            segment(("size", size as usize), label, s.text_size == size)
                .on_click(cx.listener(move |this, _, _, cx| this.change_settings(cx, |s| s.text_size = size)))
        };
        let follow_system = s.follow_system;
        let active_id = s.theme_id.clone();
        let theme_list = div()
            .flex()
            .flex_col()
            .gap_1()
            .px_4()
            .pb_3()
            .children(theme::THEMES.iter().enumerate().map(|(i, pack)| {
                let selected = !follow_system && active_id == pack.id;
                let id = pack.id;
                let name = pack.name;
                let t = pack.tokens;
                div()
                    .id(("color-theme", i))
                    .flex()
                    .items_center()
                    .gap_3()
                    .w_full()
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .cursor_pointer()
                    .when(selected, |el| el.bg(theme::accent_soft()).border_1().border_color(theme::accent()))
                    .when(!selected, |el| el.hover(|s| s.bg(theme::row_hover())))
                    .child(
                        div()
                            .flex()
                            .overflow_hidden()
                            .rounded_md()
                            .border_1()
                            .border_color(theme::divider())
                            .child(div().size(px(14.)).bg(rgb(t.sidebar_bg)))
                            .child(div().size(px(14.)).bg(rgb(t.surface)))
                            .child(div().size(px(14.)).bg(rgb(t.accent)))
                            .child(div().size(px(14.)).bg(rgb(t.page_bg))),
                    )
                    .child(div().flex_1().text_sm().child(name))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change_settings(cx, |s| s.set_theme(id))
                    }))
            }));
        let appearance = section("Appearance")
            .child(row(
                "Follow system",
                Some("Use WhatsApp Light or Dark when macOS switches."),
                Switch::new("follow-system")
                    .checked(s.follow_system)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.change_settings(cx, |s| s.set_follow_system(*checked))
                    })),
            ))
            .child(subheading("Color theme"))
            .child(theme_list)
            .child(row(
                "Text size",
                None,
                segmented()
                    .child(size_choice(TextSize::Small, "Small"))
                    .child(size_choice(TextSize::Default, "Default"))
                    .child(size_choice(TextSize::Large, "Large")),
            ))
            .child(subheading("Chat wallpaper"))
            .child({
                let using_image = s.wallpaper_image.as_ref().is_some_and(|p| p.exists());
                let image_tile = div()
                    .id("wallpaper-image")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(56.))
                    .rounded_lg()
                    .overflow_hidden()
                    .cursor_pointer()
                    .border_2()
                    .border_color(if using_image { theme::accent() } else { theme::divider() })
                    .bg(theme::page_bg())
                    .tooltip(tip(if using_image { "Change picture" } else { "Use a picture…" }))
                    .when_some(s.wallpaper_image.clone().filter(|p| p.exists()), |el, path| {
                        el.child(img(path).size_full().object_fit(ObjectFit::Cover))
                    })
                    .when(!using_image, |el| el.child(icon(Icon::Image, px(20.)).text_color(theme::text_secondary())))
                    .on_click(cx.listener(|this, _, _, cx| this.choose_wallpaper_image(cx)));
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .px_4()
                    .pb_3()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .children(theme::WALLPAPERS.iter().enumerate().map(|(i, (name, _, _))| {
                                let selected = !using_image && s.wallpaper == i;
                                div()
                                    .id(("wallpaper", i))
                                    .size(px(56.))
                                    .rounded_lg()
                                    .cursor_pointer()
                                    .bg(theme::wallpaper_preset(i))
                                    .border_2()
                                    .border_color(if selected { theme::accent() } else { theme::divider() })
                                    .tooltip(tip(*name))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(path) = this.settings.wallpaper_image.take() {
                                            let _ = std::fs::remove_file(path);
                                        }
                                        this.change_settings(cx, |s| s.wallpaper = i)
                                    }))
                            }))
                            .child(image_tile),
                    )
                    .when(using_image, |el| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .text_xs()
                                .text_color(theme::text_secondary())
                                .child("Pictures are dimmed in dark mode so messages stay readable.")
                                .child(
                                    button("remove-wallpaper", "Remove picture", false)
                                        .on_click(cx.listener(|this, _, _, cx| this.remove_wallpaper_image(cx))),
                                ),
                        )
                    })
            });

        let build = crate::domain::update::BuildInfo::current();
        let channel = s.update_channel;
        let about = if build.is_local() {
            format!("{} (local build)", build.version)
        } else {
            format!("{} · build {} · {}", build.version, build.build, build.commit)
        };
        let ready = matches!(self.update, super::updates::UpdateState::Ready { .. });
        let updates = section("Updates")
            .child(row(
                "Version",
                None,
                div().text_sm().text_color(theme::text_secondary()).child(about),
            ))
            .child(row(
                "Channel",
                Some("Stable gets tagged releases. Dev gets every change as soon as it's pushed."),
                segmented()
                    .child(
                        segment("channel-stable", "Stable", channel == crate::domain::update::Channel::Stable)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_update_channel(crate::domain::update::Channel::Stable, cx)
                            })),
                    )
                    .child(
                        segment("channel-dev", "Dev", channel == crate::domain::update::Channel::Dev)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_update_channel(crate::domain::update::Channel::Dev, cx)
                            })),
                    ),
            ))
            .child(row(
                "Update automatically",
                Some("Checks when Celer starts and every few hours, and downloads in the background."),
                Switch::new("set-auto-update")
                    .checked(s.auto_update)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.change_settings(cx, |s| s.auto_update = *checked)
                    })),
            ))
            .child(row(
                "Status",
                None,
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().text_sm().text_color(theme::text_secondary()).child(self.update_status()))
                    .child(if ready {
                        button("restart-update", "Restart", true)
                            .on_click(cx.listener(|this, _, _, cx| this.restart_to_update(cx)))
                    } else {
                        button("check-updates", "Check now", false)
                            .on_click(cx.listener(|this, _, _, cx| this.check_for_updates(true, cx)))
                    }),
            ));

        let tab = self.settings_tab;
        let (title, content) = match tab {
            SettingsTab::Account => ("Account", account),
            SettingsTab::Notifications => ("Notifications", notifications),
            SettingsTab::Storage => ("Storage", storage),
            SettingsTab::Appearance => ("Appearance", appearance),
            SettingsTab::Updates => ("Updates", updates),
        };
        let nav_item = |t: SettingsTab, glyph: Icon, label: &'static str| {
            let selected = tab == t;
            div()
                .id(("settings-tab", t as usize))
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py(px(6.))
                .rounded_md()
                .cursor_pointer()
                .text_sm()
                .when(selected, |el| el.bg(theme::overlay_hover()).text_color(theme::text_primary()))
                .when(!selected, |el| el.text_color(theme::text_secondary()).hover(|s| s.bg(theme::overlay_soft())))
                .child(icon(glyph, px(16.)).text_color(if selected { theme::accent_dark() } else { theme::text_secondary() }))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings_tab = t;
                    this.editing_name = false;
                    cx.notify();
                }))
        };

        // A modal over the dimmed app: sections on the left, the chosen one
        // on the right. No header bar: the title lives in the sidebar.
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x0b141a_66))
            .occlude()
            .child(
                div()
                    .id("settings")
                    .track_focus(&self.settings_focus)
                    .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                        if e.keystroke.key == "escape" && !this.editing_name {
                            this.close_settings(window, cx);
                        }
                    }))
                    .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close_settings(window, cx)))
                    .flex()
                    .w(px(760.))
                    .h(px(520.))
                    .rounded_xl()
                    .overflow_hidden()
                    .bg(theme::surface())
                    .border_1()
                    .border_color(theme::divider())
                    .shadow_lg()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .w(px(200.))
                            .flex_none()
                            .p_2()
                            .bg(theme::page_bg())
                            .border_r_1()
                            .border_color(theme::divider())
                            .child(
                                div()
                                    .px_2()
                                    .pt_2()
                                    .pb_3()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::text_primary())
                                    .child("Settings"),
                            )
                            .child(nav_item(SettingsTab::Account, Icon::User, "Account"))
                            .child(nav_item(SettingsTab::Notifications, Icon::Bell, "Notifications"))
                            .child(nav_item(SettingsTab::Storage, Icon::HardDrive, "Storage"))
                            .child(nav_item(SettingsTab::Appearance, Icon::Palette, "Appearance"))
                            .child(nav_item(SettingsTab::Updates, Icon::Download, "Updates")),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_none()
                                    .pl(px(18.))
                                    .pr_2()
                                    .pt_2()
                                    .pb_1()
                                    .child(div().flex_1().text_base().font_weight(FontWeight::SEMIBOLD).child(title))
                                    .child(
                                        div()
                                            .id("close-settings")
                                            .p(px(6.))
                                            .rounded_md()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(theme::overlay_hover()))
                                            .tooltip(tip_key("Close settings", "Esc"))
                                            .child(icon(Icon::X, px(16.)).text_color(theme::text_secondary()))
                                            .on_click(cx.listener(|this, _, window, cx| this.close_settings(window, cx))),
                                    ),
                            )
                            .child(div().id("settings-scroll").flex_1().overflow_y_scroll().pb_3().child(content)),
                    ),
            )
            .into_any_element()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum SettingsTab {
    #[default]
    Account,
    Notifications,
    Storage,
    Appearance,
    Updates,
}

// ---------------------------------------------------------------- controls

fn section(_title: &'static str) -> gpui::Div {
    div().flex().flex_col()
}

fn subheading(text: &'static str) -> impl IntoElement {
    div().px_4().pt_4().pb_2().text_xs().font_weight(FontWeight::MEDIUM).text_color(theme::text_secondary()).child(text)
}

/// A settings row: label (and optional detail) on the left, control on the right.
fn row(label: &'static str, detail: Option<&'static str>, control: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_4()
        .px_4()
        .py_3()
        // No background of its own (the card's rounded one shows through)
        // and the divider on top: GPUI clips to the card's rectangle, not its
        // rounded corners, so anything at the bottom edge pokes out.
        .border_t_1()
        .border_color(theme::divider())
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().text_sm().text_color(theme::text_primary()).child(label))
                .when_some(detail, |el, d| el.child(div().text_xs().text_color(theme::text_secondary()).child(d))),
        )
        .child(control)
}

fn segmented() -> gpui::Div {
    div().flex().p(px(2.)).gap(px(2.)).rounded_lg().bg(theme::search_bg())
}

fn segment(id: impl Into<gpui::ElementId>, label: &'static str, selected: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .text_sm()
        .cursor_pointer()
        .when(selected, |el| el.bg(theme::surface()).shadow_sm().text_color(theme::text_primary()))
        .when(!selected, |el| el.text_color(theme::text_secondary()).hover(|s| s.text_color(theme::text_primary())))
        .child(label)
}

fn icon_button(id: &'static str, glyph: Icon, color: Rgba) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(30.))
        .rounded_md()
        .cursor_pointer()
        .hover(|s| s.bg(theme::overlay_hover()))
        .child(icon(glyph, px(16.)).text_color(color))
}

fn button(id: &'static str, label: &'static str, primary: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .px_3()
        .py_1()
        .rounded_md()
        .text_sm()
        .cursor_pointer()
        .when(primary, |el| el.bg(theme::accent()).text_color(rgb(0xffffff)).hover(|s| s.bg(theme::accent_dark())))
        .when(!primary, |el| {
            el.bg(theme::search_bg()).text_color(theme::text_primary()).hover(|s| s.bg(theme::divider()))
        })
        .child(label)
}
