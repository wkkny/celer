//! Side panels: starting chats, creating groups, and the group info panel.

use super::*;
use crate::domain::model::Jid;
use crate::wa::{GroupAction, GroupInfo};
use gpui_kit::component::input::Escape;

/// What the left sidebar is showing.
#[derive(Clone, PartialEq)]
pub(super) enum SidebarMode {
    Chats,
    /// Pick someone to message.
    NewChat,
    /// Pick members for a new group; `naming` once they're chosen.
    NewGroup { members: Vec<Jid>, naming: bool },
    /// Pick people to add to an existing group.
    AddMembers { group: Jid, members: Vec<Jid> },
}

/// The group info panel on the right.
pub(super) struct GroupPanel {
    pub jid: Jid,
    pub info: Option<GroupInfo>,
    pub editing: Option<EditField>,
    pub confirm_leave: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum EditField {
    Subject,
    Description,
}

impl Celer {
    // ----------------------------------------------------------- actions

    pub(super) fn set_sidebar(&mut self, mode: SidebarMode, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = match &mode {
            SidebarMode::NewChat => "Search name or number",
            SidebarMode::NewGroup { naming: true, .. } => "",
            _ => "Search contacts",
        };
        crate::ui::fields::clear(&self.picker_search, window, cx);
        self.picker_search
            .update(cx, |s, cx| s.set_placeholder(placeholder, window, cx));
        let naming = matches!(mode, SidebarMode::NewGroup { naming: true, .. });
        self.sidebar_mode = mode;
        if naming {
            window.focus(&self.group_name.read(cx).focus_handle(cx), cx);
        } else if self.sidebar_mode != SidebarMode::Chats {
            window.focus(&self.picker_search.read(cx).focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn toggle_member(&mut self, jid: &Jid, cx: &mut Context<Self>) {
        if let SidebarMode::NewGroup { members, .. } | SidebarMode::AddMembers { members, .. } = &mut self.sidebar_mode {
            if let Some(pos) = members.iter().position(|m| m == jid) {
                members.remove(pos);
            } else {
                members.push(jid.clone());
            }
        }
        cx.notify();
    }

    /// Opens (creating if needed) a one-to-one chat.
    pub(super) fn start_chat(&mut self, jid: Jid, window: &mut Window, cx: &mut Context<Self>) {
        self.act(Intent::StartChat(jid.clone()), cx);
        self.set_sidebar(SidebarMode::Chats, window, cx);
        self.open_chat(jid, window, cx);
    }

    /// Typed a number in the new-chat search: check it's on WhatsApp first.
    fn message_number(&mut self, number: String, cx: &mut Context<Self>) {
        self.pending_number = Some(number.clone());
        self.wa.send(WaCommand::CheckNumber(number));
        self.show_notice("Checking number…", cx);
    }

    pub(super) fn create_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let SidebarMode::NewGroup { members, .. } = &self.sidebar_mode else { return };
        let subject = crate::ui::fields::value_trimmed(&self.group_name, cx);
        if subject.is_empty() {
            self.show_notice("Give the group a name", cx);
            return;
        }
        self.wa.send(WaCommand::CreateGroup { subject, members: members.clone() });
        crate::ui::fields::clear(&self.group_name, window, cx);
        self.show_notice("Creating group…", cx);
        self.set_sidebar(SidebarMode::Chats, window, cx);
    }

    fn add_members(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let SidebarMode::AddMembers { group, members } = &self.sidebar_mode else { return };
        if !members.is_empty() {
            self.wa.send(WaCommand::Group { jid: group.clone(), action: GroupAction::Add(members.clone()) });
            self.show_notice("Adding members…", cx);
        }
        self.set_sidebar(SidebarMode::Chats, window, cx);
    }

    pub(super) fn open_group_panel(&mut self, cx: &mut Context<Self>) {
        let Some(jid) = self.selected.clone().filter(|j| j.is_group()) else { return };
        if self.group_panel().is_some_and(|p| p.jid == jid) {
            self.side_panel = None;
        } else {
            self.wa.send(WaCommand::GroupInfo(jid.clone()));
            self.side_panel = Some(SidePanel::Group(GroupPanel { jid, info: None, editing: None, confirm_leave: false }));
        }
        cx.notify();
    }

    fn group_action(&mut self, action: GroupAction, cx: &mut Context<Self>) {
        let Some(panel) = self.group_panel() else { return };
        self.wa.send(WaCommand::Group { jid: panel.jid.clone(), action });
        cx.notify();
    }

    fn start_edit(&mut self, field: EditField, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.group_panel_mut() else { return };
        let current = panel.info.as_ref().map(|i| match field {
            EditField::Subject => i.subject.clone(),
            EditField::Description => i.description.clone().unwrap_or_default(),
        });
        panel.editing = Some(field);
        crate::ui::fields::set_value(&self.edit_input, current.unwrap_or_default(), window, cx);
        window.focus(&self.edit_input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    pub(super) fn commit_edit(&mut self, cx: &mut Context<Self>) {
        let Some(field) = self.group_panel_mut().and_then(|p| p.editing.take()) else { return };
        let text = crate::ui::fields::value_trimmed(&self.edit_input, cx);
        let action = match field {
            EditField::Subject if !text.is_empty() => GroupAction::Rename(text),
            EditField::Description => GroupAction::Describe(text),
            _ => return,
        };
        self.group_action(action, cx);
    }

    pub(super) fn cancel_edit(&mut self, cx: &mut Context<Self>) {
        if let Some(panel) = self.group_panel_mut() {
            panel.editing = None;
        }
        cx.notify();
    }

    /// Shows a short message at the bottom of the window for a few seconds.
    pub(super) fn show_notice(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.notice_seq += 1;
        let seq = self.notice_seq;
        self.notice = Some(text.into());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = this.update(cx, |this, cx| {
                if this.notice_seq == seq {
                    this.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    // ------------------------------------------------------------ pickers

    pub(super) fn render_picker(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mode = self.sidebar_mode.clone();
        let (title, selected, action_label): (&str, Vec<Jid>, Option<&str>) = match &mode {
            SidebarMode::NewChat => ("New chat", Vec::new(), None),
            SidebarMode::NewGroup { members, naming: false } => ("Add group members", members.clone(), Some("Next")),
            SidebarMode::NewGroup { naming: true, .. } => ("New group", Vec::new(), Some("Create")),
            SidebarMode::AddMembers { members, .. } => ("Add members", members.clone(), Some("Add")),
            SidebarMode::Chats => ("", Vec::new(), None),
        };
        let query = crate::ui::fields::value(&self.picker_search, cx);
        let digits: String = query.chars().filter(|c| c.is_ascii_digit()).collect();
        let view = cx.entity().downgrade();

        let header = div()
            .flex()
            .items_center()
            .gap_3()
            .h(px(64.))
            .pl(px(88.))
            .pr_4()
            .flex_none()
            .child(
                div()
                    .id("picker-back")
                    .tooltip(tip_key("Back", "Esc"))
                    .p_1()
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::search_bg()))
                    .child(icon(Icon::ArrowLeft, px(20.)).text_color(theme::text_primary()))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let back = match &this.sidebar_mode {
                            SidebarMode::NewGroup { members, naming: true } => {
                                SidebarMode::NewGroup { members: members.clone(), naming: false }
                            }
                            _ => SidebarMode::Chats,
                        };
                        this.set_sidebar(back, window, cx);
                    })),
            )
            .child(div().flex_1().text_size(px(18.)).font_weight(FontWeight::MEDIUM).child(title))
            .when_some(action_label, |el, label| {
                let enabled = !matches!(mode, SidebarMode::NewGroup { naming: false, .. }) || !selected.is_empty();
                el.child(
                    div()
                        .id("picker-action")
                        .px_3()
                        .py_1()
                        .rounded_full()
                        .text_sm()
                        .when(enabled, |el| {
                            el.bg(theme::accent()).text_color(rgb(0xffffff)).cursor_pointer().hover(|s| s.bg(theme::accent_dark()))
                        })
                        .when(!enabled, |el| el.bg(theme::divider()).text_color(theme::text_secondary()))
                        .child(label)
                        .on_click(cx.listener(move |this, _, window, cx| match &this.sidebar_mode {
                            SidebarMode::NewGroup { members, naming: false } if !members.is_empty() => {
                                let members = members.clone();
                                this.set_sidebar(SidebarMode::NewGroup { members, naming: true }, window, cx);
                            }
                            SidebarMode::NewGroup { naming: true, .. } => this.create_group(window, cx),
                            SidebarMode::AddMembers { .. } => this.add_members(window, cx),
                            _ => {}
                        })),
                )
            });

        // Naming step: just the group name.
        if let SidebarMode::NewGroup { members, naming: true } = &mode {
            return div()
                .flex()
                .flex_col()
                .w(px(380.))
                .h_full()
                .flex_none()
                .bg(theme::sidebar_bg())
                .border_r_1()
                .border_color(theme::divider())
                .child(header)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .p_6()
                        .child(
                            div().flex().justify_center().child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(96.))
                                    .rounded_full()
                                    .bg(theme::search_bg())
                                    .child(icon(Icon::Users, px(40.)).text_color(theme::text_secondary())),
                            ),
                        )
                        .child(field_box(&self.group_name))
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme::text_secondary())
                                .child(format!("{} members selected", members.len())),
                        ),
                )
                .into_any_element();
        }

        let contacts = self.session.store.contact_list(&query);
        let picking = !matches!(mode, SidebarMode::NewChat);
        let rows: Vec<AnyElement> = {
            let mut rows = Vec::new();
            if mode == SidebarMode::NewChat && query.is_empty() {
                rows.push(
                    action_row("new-group", Icon::Users, "New group")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.set_sidebar(SidebarMode::NewGroup { members: Vec::new(), naming: false }, window, cx)
                        }))
                        .into_any_element(),
                );
            }
            // A typed number that isn't a known contact.
            if mode == SidebarMode::NewChat && digits.len() >= 8 && contacts.is_empty() {
                let number = digits.clone();
                rows.push(
                    action_row("message-number", Icon::MessageCircle, &format!("Message +{digits}"))
                        .on_click(cx.listener(move |this, _, _, cx| this.message_number(number.clone(), cx)))
                        .into_any_element(),
                );
            }
            rows
        };

        let list_rows = Rc::new(contacts);
        let selected = Rc::new(selected);
        let count = list_rows.len();
        div()
            .flex()
            .flex_col()
            .w(px(380.))
            .h_full()
            .flex_none()
            .bg(theme::sidebar_bg())
            .border_r_1()
            .border_color(theme::divider())
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                if this.sidebar_mode != SidebarMode::Chats {
                    this.set_sidebar(SidebarMode::Chats, window, cx);
                }
            }))
            .child(header)
            .child(
                div().px_3().pb_2().child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .h(px(36.))
                        .px_3()
                        .rounded_lg()
                        .bg(theme::search_bg())
                        .text_sm()
                        .child(icon(Icon::Search, px(16.)).text_color(theme::text_secondary()))
                        .child(crate::ui::fields::line(&self.picker_search)),
                ),
            )
            .when(picking && !selected.is_empty(), |el| {
                el.child(
                    div()
                        .px_4()
                        .pb_2()
                        .text_xs()
                        .text_color(theme::accent_dark())
                        .child(format!("{} selected", selected.len())),
                )
            })
            .children(rows)
            .child(
                uniform_list("contacts", count, move |range, _, _| {
                    range
                        .map(|ix| {
                            let (jid, name) = &list_rows[ix];
                            let checked = selected.contains(jid);
                            let (view, jid2) = (view.clone(), jid.clone());
                            div()
                                .id(SharedString::from(format!("c-{jid}")))
                                .flex()
                                .w_full()
                                .items_center()
                                .gap_3()
                                .px_3()
                                .h(px(60.))
                                .cursor_pointer()
                                .hover(|s| s.bg(theme::row_hover()))
                                .child(initials_avatar(&initials_of(name), sender_color(jid), 40.))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .flex_1()
                                        .min_w_0()
                                        .child(div().truncate().child(name.clone()))
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme::text_secondary())
                                                .child(format!("+{}", jid.user())),
                                        ),
                                )
                                .when(picking, |el| el.child(checkbox(checked)))
                                .on_click(move |_, window, cx| {
                                    let jid = jid2.clone();
                                    let _ = view.update(cx, |this, cx| {
                                        if matches!(this.sidebar_mode, SidebarMode::NewChat) {
                                            this.start_chat(jid, window, cx);
                                        } else {
                                            this.toggle_member(&jid, cx);
                                        }
                                    });
                                })
                                .into_any_element()
                        })
                        .collect()
                })
                .flex_1(),
            )
            .into_any_element()
    }

    // ---------------------------------------------------------- group info

    pub(super) fn render_group_panel(&self, panel: &GroupPanel, cx: &mut Context<Self>) -> AnyElement {
        let chat = self.session.store.get(&panel.jid);
        let body: AnyElement = match &panel.info {
            None => div()
                .p_6()
                .text_sm()
                .text_color(theme::text_secondary())
                .child("Loading group details…")
                .into_any_element(),
            Some(info) => self.render_group_details(panel, info, cx),
        };
        div()
            .id("group-panel")
            .flex()
            .flex_col()
            .w(px(360.))
            .h_full()
            .flex_none()
            .border_l_1()
            .border_color(theme::divider())
            .bg(theme::panel_header_bg())
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .h(px(64.))
                    .px_4()
                    .flex_none()
                    .bg(theme::sidebar_bg())
                    .child(
                        div()
                            .id("close-panel")
                            .tooltip(tip("Close group info"))
                            .p_1()
                            .rounded_full()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::search_bg()))
                            .child(icon(Icon::X, px(20.)).text_color(theme::text_secondary()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.group_panel().is_some() {
                                    this.side_panel = None;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(div().font_weight(FontWeight::MEDIUM).child("Group info")),
            )
            .when_some(chat, |el, chat| {
                el.child(div().flex().justify_center().pt_6().pb_2().bg(theme::sidebar_bg()).child(avatar(chat, 120.)))
            })
            .child(body)
            .into_any_element()
    }

    fn render_group_details(&self, panel: &GroupPanel, info: &GroupInfo, cx: &mut Context<Self>) -> AnyElement {
        let editing = panel.editing;
        let me_admin = info.me_admin;
        let section = || div().flex().flex_col().gap_1().px_6().py_4().bg(theme::sidebar_bg());

        // Name
        let subject = section()
            .items_center()
            .child(if editing == Some(EditField::Subject) {
                edit_row(&self.edit_input, cx).into_any_element()
            } else {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_size(px(20.)).child(info.subject.clone()))
                    .when(me_admin || !info.announce, |el| {
                        el.child(
                            small_icon_button("edit-subject", Icon::Pencil)
                                .tooltip(tip("Rename group"))
                                .on_click(cx.listener(|this, _, window, cx| this.start_edit(EditField::Subject, window, cx))),
                        )
                    })
                    .into_any_element()
            })
            .child(
                div()
                    .text_sm()
                    .text_color(theme::text_secondary())
                    .child(format!("Group · {} members", info.members.len())),
            )
            .when_some(info.created.filter(|t| *t > 0), |el, t| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(theme::text_secondary())
                        .child(format!("Created {}", {
                            use chrono::TimeZone;
                            chrono::Local.timestamp_opt(t as i64, 0).single().map(|d| d.format("%-d %b %Y").to_string()).unwrap_or_default()
                        })),
                )
            });

        // Description
        let description = section()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_xs().text_color(theme::text_secondary()).child("Description"))
                    .when(editing != Some(EditField::Description), |el| {
                        el.child(
                            small_icon_button("edit-description", Icon::Pencil)
                                .tooltip(tip("Edit description")).on_click(
                                cx.listener(|this, _, window, cx| this.start_edit(EditField::Description, window, cx)),
                            ),
                        )
                    }),
            )
            .child(if editing == Some(EditField::Description) {
                edit_row(&self.edit_input, cx).into_any_element()
            } else {
                div()
                    .text_sm()
                    .child(info.description.clone().unwrap_or_else(|| "Add a group description".into()))
                    .into_any_element()
            });

        // Invite link (admins)
        let invite = me_admin.then(|| {
            action_row("invite-link", Icon::Link, "Copy invite link")
                .bg(theme::sidebar_bg())
                .on_click(cx.listener(|this, _, _, cx| this.group_action(GroupAction::InviteLink, cx)))
        });

        // Members
        let jid = info.jid.clone();
        let mut members = info.members.clone();
        members.sort_by_key(|m| (!self.session.store.is_me(&m.jid), !m.admin));
        let member_rows = members.into_iter().map(|m| {
            let who = m.phone.clone().unwrap_or_else(|| m.jid.clone());
            let is_me = self.session.store.is_me(&m.jid) || m.phone.as_ref().is_some_and(|p| self.session.store.is_me(p));
            let name = if is_me { "You".to_string() } else { self.session.store.sender_name(&who, None).name };
            let show_tools = me_admin && !is_me && !m.creator;
            let row_group = SharedString::from(format!("m-{}", m.jid));
            let target = m.jid.clone();
            let (promote, remove) = (target.clone(), target.clone());
            let admin = m.admin;
            div()
                .group(row_group.clone())
                .flex()
                .items_center()
                .gap_3()
                .px_6()
                .py_2()
                .hover(|s| s.bg(theme::row_hover()))
                .child(initials_avatar(&initials_of(&name), sender_color(&self.session.store.canonical(&who)), 36.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().text_sm().child(name.clone()))
                        .when_some(m.phone.clone().filter(|_| !is_me && !name.starts_with('+')), |el, p| {
                            el.child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_secondary())
                                    .child(format!("+{}", p.user())),
                            )
                        }),
                )
                .when(m.admin, |el| {
                    el.child(
                        div()
                            .px_2()
                            .rounded_md()
                            .bg(theme::accent_soft())
                            .text_xs()
                            .text_color(theme::accent_dark())
                            .child(if m.creator { "Owner" } else { "Admin" }),
                    )
                })
                // Admin tools, on hover. Every row reserves the space so
                // badges line up.
                .when(me_admin && !show_tools, |el| el.child(div().w(px(56.)).flex_none()))
                .when(show_tools, |el| {
                    el.child(
                        div()
                            .flex()
                            .flex_none()
                            .w(px(56.))
                            .gap_1()
                            .opacity(0.)
                            .group_hover(row_group.clone(), |s| s.opacity(1.))
                            .child(
                                small_icon_button(SharedString::from(format!("pr-{}", m.jid)), Icon::Shield)
                                    .tooltip(tip(if admin { "Dismiss as admin" } else { "Make group admin" })).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        let action = if admin {
                                            GroupAction::Demote(promote.clone())
                                        } else {
                                            GroupAction::Promote(promote.clone())
                                        };
                                        this.group_action(action, cx)
                                    }),
                                ),
                            )
                            .child(
                                small_icon_button(SharedString::from(format!("rm-{}", m.jid)), Icon::UserMinus)
                                    .tooltip(tip("Remove from group"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.group_action(GroupAction::Remove(remove.clone()), cx)
                                    })),
                            ),
                    )
                })
        });

        let leave_label = if panel.confirm_leave { "Click again to exit group" } else { "Exit group" };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(subject)
            .child(description)
            .children(invite)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .bg(theme::sidebar_bg())
                    .py_2()
                    .child(
                        div()
                            .px_6()
                            .py_2()
                            .text_xs()
                            .text_color(theme::text_secondary())
                            .child(format!("{} members", info.members.len())),
                    )
                    .when(me_admin, |el| {
                        el.child(action_row("add-members", Icon::UserPlus, "Add members").on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.set_sidebar(SidebarMode::AddMembers { group: jid.clone(), members: Vec::new() }, window, cx)
                            },
                        )))
                    })
                    .children(member_rows),
            )
            .child(
                div()
                    .id("leave-group")
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_6()
                    .py_3()
                    .mb_4()
                    .bg(theme::sidebar_bg())
                    .cursor_pointer()
                    .text_color(theme::danger())
                    .hover(|s| s.bg(theme::danger_soft()))
                    .child(icon(Icon::LogOut, px(18.)).text_color(theme::danger()))
                    .child(leave_label)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let Some(panel) = this.group_panel_mut() else { return };
                        if panel.confirm_leave {
                            panel.confirm_leave = false;
                            this.group_action(GroupAction::Leave, cx);
                        } else {
                            panel.confirm_leave = true;
                            cx.notify();
                        }
                    })),
            )
            .into_any_element()
    }

    pub(super) fn render_notice(&self) -> Option<AnyElement> {
        let text = self.notice.clone()?;
        Some(
            div()
                .absolute()
                .bottom(px(80.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .px_4()
                        .py_2()
                        .rounded_lg()
                        .bg(rgb(0x303437))
                        .text_sm()
                        .text_color(rgb(0xffffff))
                        .shadow_md()
                        .child(text),
                )
                .into_any_element(),
        )
    }
}

// ------------------------------------------------------------------ pieces

fn initials_of(name: &str) -> String {
    let initials: String = name
        .split_whitespace()
        .filter_map(|w| w.chars().find(|c| c.is_alphanumeric()))
        .take(2)
        .collect::<String>()
        .to_uppercase();
    if initials.is_empty() { "#".into() } else { initials }
}

fn action_row(id: &'static str, glyph: Icon, label: &str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_3()
        .px_6()
        .py_3()
        .cursor_pointer()
        .hover(|s| s.bg(theme::row_hover()))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(36.))
                .rounded_full()
                .bg(theme::accent())
                .child(icon(glyph, px(18.)).text_color(rgb(0xffffff))),
        )
        .child(label.to_string())
}

fn small_icon_button(id: impl Into<gpui::ElementId>, glyph: Icon) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .p_1()
        .rounded_md()
        .cursor_pointer()
        .hover(|s| s.bg(theme::search_bg()))
        .child(icon(glyph, px(15.)).text_color(theme::text_secondary()))
}

fn checkbox(checked: bool) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(20.))
        .rounded_md()
        .border_2()
        .when(checked, |el| el.bg(theme::accent()).border_color(theme::accent()))
        .when(!checked, |el| el.border_color(theme::divider()))
        .when(checked, |el| el.child(icon(Icon::Check, px(14.)).text_color(rgb(0xffffff))))
}

fn field_box(input: &Entity<gpui_kit::component::input::InputState>) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .h(px(40.))
        .px_3()
        .border_b_2()
        .border_color(theme::accent())
        .child(crate::ui::fields::line(input))
}

fn edit_row(input: &Entity<gpui_kit::component::input::InputState>, cx: &mut Context<Celer>) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .w_full()
        .capture_action(cx.listener(|this, _: &Escape, _, cx| this.cancel_edit(cx)))
        .child(div().flex_1().child(field_box(input)))
        .child(
            small_icon_button("commit-edit", Icon::Check)
                .tooltip(tip_key("Save", "⏎"))
                .on_click(cx.listener(|this, _, _, cx| this.commit_edit(cx))),
        )
        .child(small_icon_button("cancel-edit", Icon::X).tooltip(tip_key("Cancel", "Esc")).on_click(cx.listener(|this, _, _, cx| this.cancel_edit(cx))))
}
