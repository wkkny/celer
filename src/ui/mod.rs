//! The main Celer window: chat list on the left, conversation on the right,
//! or the QR link screen when no WhatsApp account is linked yet.

use std::collections::HashSet;
use std::path::PathBuf;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, FontWeight, ListAlignment,
    ListState, ObjectFit, Rgba, SharedString, Subscription, Task, UniformListScrollHandle,
    WeakEntity, Window, div, img, list, prelude::*, px, relative, rgb, rgba, uniform_list,
};

pub(crate) mod fields;
pub(crate) mod icons;
pub(crate) mod notify;
pub(crate) mod settings;
pub(crate) mod theme;
pub(crate) mod tooltip;
pub(crate) mod audio;
pub(crate) mod video;

mod format;
mod layers;
mod seek;
mod link;
mod updates;
mod links;
mod mention_picker;
mod palette;
mod panels;
mod settings_page;
mod viewer;

pub use palette::OpenPalette;
pub use settings_page::OpenSettings;
use settings_page::{SettingsTab, StorageUsage};
use links::{PreviewRow, preview_card, rich_text};

use layers::{ComposerState, Overlay, SidePanel};
use panels::SidebarMode;

use crate::domain::store::Store;
use crate::storage::sqlite::Saver;
use crate::domain::text;
use crate::storage::paths;
use crate::storage;
use crate::domain::session::{
    Connection, ConversationRevision, Ctx, Effect, Intent, Link, NotifyPrefs, OutgoingFile, Session,
};
use crate::domain::model::{Chat, Delivery, Jid, Media, MediaKind, MessageId, Reactor};
use icons::{Icon, icon};
use fields::{area, line};
use tooltip::{tip, tip_detail, tip_key};
use video::VideoPlayer;
use gpui_kit::component::input::{
    Enter, Escape, IndentInline, InputEvent as FieldEvent, InputState, MoveDown, MoveUp, TextareaState,
};
use crate::wa::{self, QuoteTarget, WaCommand, WaEvent, WaHandle};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Unread,
    Groups,
}


pub struct Celer {
    /// Chats and the WhatsApp-facing rules; see `domain::session`.
    session: Session,
    wa: WaHandle,
    selected: Option<Jid>,
    filter: Filter,
    search: Entity<InputState>,
    composer: Entity<TextareaState>,
    /// Chat list rows, rebuilt only when chats, filter or search change.
    chat_rows: Rc<Vec<ChatRow>>,
    /// What `chat_rows` was built from; `None` forces a rebuild.
    chat_rows_key: Option<ChatListKey>,
    chat_list_scroll: UniformListScrollHandle,
    /// The open conversation's rows and virtualized list state.
    conversation: Option<ConversationView>,
    /// Scroll the conversation to the newest message on the next render.
    jump_to_latest: bool,
    /// Videos whose first-frame preview is being (or was) made.
    previews_requested: HashSet<(Jid, MessageId)>,
    /// Downloads the user clicked on: open them when they land.
    open_when_downloaded: HashSet<(Jid, MessageId)>,
    /// Reply draft and the emoji / GIF / sticker grid.
    composer_state: ComposerState,
    /// The message whose reaction picker is open (shared with row rendering).
    reaction_picker: Rc<RefCell<Option<Picker>>>,
    sidebar_mode: SidebarMode,
    settings: crate::ui::settings::Settings,
    /// The name on the Settings page is being edited.
    editing_name: bool,
    settings_tab: SettingsTab,
    settings_focus: FocusHandle,
    /// Name field on the Settings page.
    name_input: Entity<InputState>,
    storage: Option<StorageUsage>,
    _appearance: Subscription,
    _activation: Subscription,
    /// Settings, the ⌘K switcher or the media viewer, when one is open.
    overlay: Option<Overlay>,
    /// Group info or shared links beside the conversation.
    side_panel: Option<SidePanel>,
    palette_input: Entity<InputState>,
    /// The switcher's results list (section labels and rows of different heights).
    palette_scroll: ListState,
    /// Scroll state for the composer's `@` mention popup.
    mention_scroll: ListState,
    /// A message to scroll to once its conversation has been built.
    pending_jump: Option<MessageId>,
    viewer_focus: FocusHandle,
    /// Search box of the new-chat / member pickers.
    picker_search: Entity<InputState>,
    group_name: Entity<InputState>,
    /// Inline editor for a group's name or description.
    edit_input: Entity<InputState>,
    /// Short message shown at the bottom of the window.
    notice: Option<SharedString>,
    notice_seq: u64,
    /// A typed number waiting for its "is it on WhatsApp?" answer.
    pending_number: Option<String>,
    /// GIFs playing inline in the open chat (most recent first, capped).
    gif_players: Rc<RefCell<GifPlayers>>,
    /// The video playing inline, shared with the message list's row renderer.
    playing: Rc<RefCell<Option<Playing>>>,
    /// The voice note or audio file playing inline (also shared with rows).
    voice: Rc<RefCell<Option<VoicePlaying>>>,
    /// Playback speed for voice notes this session (shared across notes).
    voice_speed: Rc<Cell<f32>>,
    focus_handle: FocusHandle,
    /// A save is scheduled or being written.
    save_pending: bool,
    /// What's already on disk, so saves write only the chats that changed.
    saver: Saver,
    /// Where app updates stand (see `updates`).
    update: updates::UpdateState,
    /// The most recent chat has been opened once this launch (see `render`).
    opened_recent: bool,
    /// "Log out" was clicked once and is waiting for a confirming click.
    confirm_logout: bool,
    /// Sleeps until the session's next deadline, then ticks it.
    wake: Option<(Instant, Task<()>)>,
    _events: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl Celer {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Search chats  (⌘K searches everything)")
                .clean_on_escape()
        });
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Type a message")
                .submit_on_enter(true)
                .auto_grow(1, 8)
        });
        let picker_search = cx.new(|cx| InputState::new(window, cx).placeholder("Search contacts"));
        let palette_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search chats, people and messages"));
        let group_name = cx.new(|cx| InputState::new(window, cx).placeholder("Group name"));
        let edit_input = cx.new(|cx| InputState::new(window, cx));
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder("Your name"));
        // "System" theme follows macOS light/dark.
        let appearance = cx.observe_window_appearance(window, |_, _, cx| cx.notify());

        let subscriptions = vec![
            cx.subscribe_in(&name_input, window, |this, _, event, window, cx| {
                if let FieldEvent::PressEnter { secondary: false, shift: false } = event {
                    this.save_name(window, cx);
                }
            }),
            cx.subscribe_in(&palette_input, window, |this, _, event, window, cx| match event {
                FieldEvent::Change => this.refresh_palette(cx),
                FieldEvent::PressEnter { secondary: false, .. } => this.activate_palette(None, window, cx),
                _ => {}
            }),
            cx.subscribe_in(&picker_search, window, |_, _, event, _, cx| {
                if matches!(event, FieldEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&group_name, window, |this, _, event, window, cx| {
                if let FieldEvent::PressEnter { secondary: false, shift: false } = event {
                    this.create_group(window, cx);
                }
            }),
            cx.subscribe_in(&edit_input, window, |this, _, event, _, cx| {
                if let FieldEvent::PressEnter { secondary: false, shift: false } = event {
                    this.commit_edit(cx);
                }
            }),
            cx.subscribe_in(&search, window, |this, search, event, window, cx| match event {
                FieldEvent::Change => {
                    cx.notify();
                }
                FieldEvent::PressEnter { secondary: false, shift: false } => {
                    this.refresh_chat_rows(cx);
                    if let Some(row) = this.chat_rows.first() {
                        let jid = row.jid.clone();
                        fields::clear(search, window, cx);
                        this.open_chat(jid, window, cx);
                    }
                }
                _ => {}
            }),
            cx.subscribe_in(&composer, window, |this, _, event, window, cx| match event {
                FieldEvent::Change => {
                    this.on_composer_change(cx);
                    cx.notify();
                }
                FieldEvent::PressEnter { secondary: false, shift: false } => {
                    if this.mention_picker_open() {
                        this.accept_mention(None, window, cx);
                    } else {
                        this.send_message(window, cx);
                    }
                }
                FieldEvent::Blur => this.close_mention_picker(cx),
                _ => {}
            }),
            cx.observe(&composer, |this, _, cx| this.sync_mention_picker(cx)),
        ];

        // Clicked notifications open their chat.
        let clicks = notify::init();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(chat) = clicks.recv().await {
                let ok = this.update_in(cx, |this, window, cx| {
                    window.activate_window();
                    cx.activate(true);
                    this.sidebar_mode = SidebarMode::Chats;
                    this.open_chat(Jid::new(chat), window, cx);
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();
        // Coming back to the window reads the open chat (messages that
        // arrived while away weren't marked read).
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active()
                && let Some(jid) = this.selected.clone()
                && this.session.store.get(&jid).is_some_and(|c| c.unread > 0)
            {
                this.open_chat(jid, window, cx);
            }
        });

        let (wa, events) = wa::start();
        let events_task = cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                if this.update(cx, |this, cx| this.handle_wa_event(event, cx)).is_err() {
                    break;
                }
            }
        });

        let store = Store::load();
        let saver = Saver::new(&store);
        // With an existing session we expect to connect straight away; show
        // the chat list (with a "Connecting…" banner) rather than a blank QR page.
        let link = if wa::session_path().exists() { Link::Linked } else { Link::Starting };

        let settings = crate::ui::settings::Settings::load();

        let mut this = Self {
            session: Session::new(store, link, notify_prefs(&settings)),
            wa,
            selected: None,
            filter: Filter::All,
            search,
            composer,
            chat_rows: Rc::new(Vec::new()),
            chat_rows_key: None,
            chat_list_scroll: UniformListScrollHandle::new(),
            conversation: None,
            jump_to_latest: false,
            open_when_downloaded: HashSet::new(),
            previews_requested: HashSet::new(),
            playing: Rc::new(RefCell::new(None)),
            voice: Rc::new(RefCell::new(None)),
            voice_speed: Rc::new(Cell::new(1.0)),
            gif_players: Rc::new(RefCell::new(Vec::new())),
            composer_state: ComposerState::default(),
            reaction_picker: Rc::new(RefCell::new(None)),
            sidebar_mode: SidebarMode::Chats,
            settings,
            editing_name: false,
            settings_tab: SettingsTab::Account,
            settings_focus: cx.focus_handle(),
            name_input,
            storage: None,
            _appearance: appearance,
            _activation: activation,
            overlay: None,
            side_panel: None,
            palette_input,
            palette_scroll: ListState::new(0, ListAlignment::Top, px(400.)),
            mention_scroll: ListState::new(0, ListAlignment::Top, px(400.)),
            pending_jump: None,
            viewer_focus: cx.focus_handle(),
            picker_search,
            group_name,
            edit_input,
            notice: None,
            notice_seq: 0,
            pending_number: None,
            focus_handle: cx.focus_handle(),
            save_pending: false,
            saver,
            update: updates::UpdateState::default(),
            opened_recent: false,
            confirm_logout: false,
            wake: None,
            _events: events_task,
            _subscriptions: subscriptions,
        };
        this.start_update_checks(cx);
        this
    }

    // ------------------------------------------------------------ whatsapp

    fn handle_wa_event(&mut self, event: WaEvent, cx: &mut Context<Self>) {
        let effects = self.session.apply(event, &self.ctx(cx));
        self.run_effects(effects, cx);
    }

    /// What the session needs to know about the screen and the clock.
    fn ctx(&self, cx: &App) -> Ctx {
        Ctx {
            selected: self.selected.clone(),
            focused: cx.active_window().is_some(),
            now: storage::now(),
            at: Instant::now(),
        }
    }

    /// Hands something the user did to the session and carries out the result.
    fn act(&mut self, intent: Intent, cx: &mut Context<Self>) {
        let effects = self.session.act(intent, &self.ctx(cx));
        self.run_effects(effects, cx);
    }

    /// Lets the session do whatever has come due (typing expiry, sync timeout).
    fn tick(&mut self, cx: &mut Context<Self>) {
        let effects = self.session.tick(&self.ctx(cx));
        self.run_effects(effects, cx);
    }

    /// Keeps one timer armed for the session's next deadline. While the sync
    /// screen is up it also wakes every second to move the progress bar.
    fn arm_wake(&mut self, cx: &mut Context<Self>) {
        let mut due = self.session.next_deadline();
        if matches!(self.session.link, Link::Syncing(_)) {
            let repaint = Instant::now() + Duration::from_secs(1);
            due = Some(due.map_or(repaint, |d| d.min(repaint)));
        }
        let Some(due) = due else { return };
        // An earlier wake is fine: ticking early is harmless and re-arms.
        if self.wake.as_ref().is_some_and(|(armed, _)| *armed <= due) {
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(due.saturating_duration_since(Instant::now())).await;
            this.update(cx, |this, cx| {
                this.wake = None;
                this.tick(cx);
            })
            .ok();
        });
        self.wake = Some((due, task));
    }

    /// Carries out what the session decided.
    fn run_effects(&mut self, effects: Vec<Effect>, cx: &mut Context<Self>) {
        for effect in effects {
            match effect {
                Effect::Wa(command) => self.wa.send(command),
                Effect::Notify { chat, title, body, sound } => notify::show(chat.as_str(), &title, &body, sound),
                Effect::Badge(unread) => notify::set_badge(unread),
                Effect::Save => self.schedule_save(cx),
                Effect::Notice(text) => self.show_notice(text, cx),
                Effect::CopyToClipboard(text) => cx.write_to_clipboard(gpui::ClipboardItem::new_string(text)),
                Effect::SignedOut => {
                    Store::clear();
                    self.saver.forget();
                    self.selected = None;
                    self.conversation = None;
                    self.confirm_logout = false;
                    self.close_mention_picker(cx);
                }
                Effect::CloseChat => {
                    self.selected = None;
                    self.conversation = None;
                    self.close_mention_picker(cx);
                }
                Effect::OpenChat(chat) => {
                    self.selected = Some(chat);
                    self.jump_to_latest = true;
                    self.close_mention_picker(cx);
                }
                Effect::ClearNotification(chat) => notify::clear(chat.as_str()),
                Effect::RemoveFile(path) => {
                    let _ = std::fs::remove_file(path);
                }
                Effect::Sent(chat) => {
                    if self.selected.as_ref() == Some(&chat) {
                        self.jump_to_latest = true;
                    }
                }
                Effect::Redraw => cx.notify(),
                Effect::NumberChecked { number, jid } => {
                    if self.pending_number.as_deref() == Some(number.as_str()) {
                        self.pending_number = None;
                        match jid {
                            Some(jid) => {
                                self.notice = None;
                                // Not from inside this update: the view is busy. Run
                                // once it's done, with the window.
                                if let Some(window) = cx.active_window() {
                                    let view = cx.entity();
                                    cx.defer(move |cx| {
                                        let _ = window.update(cx, |_, window, cx| {
                                            view.update(cx, |this, cx| this.start_chat(jid, window, cx))
                                        });
                                    });
                                }
                            }
                            None => self.show_notice(format!("+{number} isn't on WhatsApp"), cx),
                        }
                    }
                }
                Effect::GroupInfo(info) => {
                    if let Some(panel) = self.group_panel_mut().filter(|p| p.jid == info.jid) {
                        panel.info = Some(info);
                    }
                }
                Effect::GroupLeft(jid) => {
                    if self.group_panel().is_some_and(|p| p.jid == jid) {
                        self.side_panel = None;
                    }
                }
                Effect::MediaReady { chat, id, path, needs_preview } => {
                    let open = self.open_when_downloaded.remove(&(chat.clone(), id.clone()));
                    if let Some(file) = path.clone() {
                        if needs_preview {
                            self.make_video_preview(chat.clone(), id.clone(), file, cx);
                        }
                        self.viewer_media_ready(&chat, &id, cx);
                    }
                    if let (true, Some(path)) = (open, path) {
                        let audio = self
                            .session
                            .store
                            .message(&chat, &id)
                            .and_then(|m| m.media.as_ref())
                            .is_some_and(|m| matches!(m.kind, MediaKind::Voice | MediaKind::Audio));
                        if audio { self.play_voice(&chat, &id, &path, cx) } else { open_path(&path) }
                    }
                }
            }
        }
        self.arm_wake(cx);
    }

    fn finish_sync(&mut self, cx: &mut Context<Self>) {
        let effects = self.session.finish_sync(storage::now());
        self.run_effects(effects, cx);
    }

    fn logout(&mut self, cx: &mut Context<Self>) {
        if !self.confirm_logout {
            self.confirm_logout = true;
            cx.notify();
            // Un-arm the button if the second click doesn't come.
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(4)).await;
                let _ = this.update(cx, |this, cx| {
                    this.confirm_logout = false;
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        self.confirm_logout = false;
        self.wa.send(WaCommand::Logout);
        cx.notify();
    }

    /// Asks for profile pictures of chats that don't have a fresh one yet.
    fn request_avatars(&mut self) {
        if let Some(Effect::Wa(command)) = self.session.request_avatars(storage::now()) {
            self.wa.send(command);
        }
    }

    /// Writes what changed to disk at most every couple of seconds, off the UI
    /// thread. One write at a time: the next batch is taken only after the
    /// previous one has landed, so writes can't overtake each other.
    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        if self.save_pending {
            return;
        }
        self.save_pending = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let Ok(batch) = this.update(cx, |this, _| this.saver.batch(&this.session.store)) else {
                return;
            };
            let wrote = batch.is_some();
            let failed = match batch {
                Some(batch) => cx
                    .background_executor()
                    .spawn(async move { batch.write().inspect_err(|e| eprintln!("celer: failed to save chats.db: {e}")).is_err() })
                    .await,
                None => false,
            };
            let _ = this.update(cx, |this, cx| {
                this.save_pending = false;
                if failed {
                    // The batch was recorded as saved; rewrite everything next time.
                    this.saver.forget();
                }
                // Changes made while that write ran get their own save.
                if wrote {
                    this.schedule_save(cx);
                }
            });
        })
        .detach();
    }

    // ------------------------------------------------------------- actions

    /// Rebuilds the chat list rows if chats, the filter or the search changed.
    fn refresh_chat_rows(&mut self, cx: &App) {
        let query = fields::value(&self.search, cx).to_lowercase();
        let key = ChatListKey {
            store: self.session.list_revision(),
            filter: self.filter,
            query: query.clone(),
            selected: self.selected.clone(),
        };
        if self.chat_rows_key.as_ref() == Some(&key) {
            return;
        }
        self.chat_rows_key = Some(key);
        let rows = self
            .session.store
            .sorted()
            .into_iter()
            .filter(|chat| {
                !chat.messages.is_empty() || chat.is_group() || self.selected.as_ref() == Some(&chat.jid)
            })
            .filter(|chat| match self.filter {
                Filter::All => true,
                Filter::Unread => chat.unread > 0,
                Filter::Groups => chat.is_group(),
            })
            .filter(|chat| {
                query.is_empty()
                    || chat.display_name().to_lowercase().contains(&query)
                    || chat.jid.as_str().contains(&query)
                    || chat.messages.iter().any(|m| m.text.to_lowercase().contains(&query))
            })
            .map(|chat| ChatRow::new(chat, &self.session.store))
            .collect();
        self.chat_rows = Rc::new(rows);
    }

    /// Fetches photos and stickers among the open chat's latest messages.
    fn auto_download(&mut self, jid: &Jid) {
        let Some(chat) = self.session.store.get(jid) else { return };
        let wanted: Vec<_> = chat
            .messages
            .iter()
            .rev()
            .take(60)
            .filter_map(|m| {
                let media = m.media.as_ref()?;
                let fetch = self.settings.auto_download(media.kind)
                    && !media.unavailable
                    && media.file.as_ref().is_none_or(|f| !f.exists());
                fetch.then(|| (m.id.clone(), media.clone()))
            })
            .collect();
        for (id, media) in wanted {
            self.start_download(jid, &id, &media);
        }
    }

    fn start_download(&mut self, chat: &Jid, id: &MessageId, media: &Media) -> bool {
        let Some(source) = media.source.clone() else { return false };
        if !self.session.begin_download(chat, id) {
            return true; // already on its way
        }
        self.wa.send(WaCommand::Download {
            chat: chat.clone(),
            id: id.clone(),
            kind: media.kind,
            source,
            dest: paths::media_file_path(chat, id, media),
        });
        true
    }

    /// Click on a media message: open it, or fetch it and then open it.
    fn activate_media(&mut self, chat: &Jid, id: &MessageId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(media) = self
            .session.store
            .get(chat)
            .and_then(|c| c.messages.iter().rev().find(|m| m.id == *id))
            .and_then(|m| m.media.clone())
        else {
            return;
        };
        if media.kind == MediaKind::Location {
            if let (Some(lat), Some(lon)) = (media.latitude, media.longitude) {
                open_path(format!("https://maps.apple.com/?ll={lat},{lon}&q={lat},{lon}"));
            }
            return;
        }
        if self.is_viewable(chat, id) {
            // Use the click's own window: re-entering it with `window.update`
            // from inside this click fails (silently, before this fix).
            self.open_viewer(chat, id, window, cx);
            return;
        }
        let audio = matches!(media.kind, MediaKind::Voice | MediaKind::Audio);
        // Same voice note again: pause / resume.
        if audio
            && let Some(v) = self.voice.borrow().as_ref().filter(|v| v.chat == *chat && v.id == *id)
        {
            v.player.toggle();
            cx.notify();
            return;
        }
        if audio && let Some(file) = media.file.as_ref().filter(|f| f.exists()) {
            self.play_voice(chat, id, &file.clone(), cx);
            return;
        }
        // Documents open in their own apps.
        if let Some(file) = media.file.as_ref().filter(|f| f.exists()) {
            open_path(file);
            return;
        }
        if let Some(m) = self.session.store.media_mut(chat, id) {
            m.unavailable = false; // a click is a retry
        }
        if self.start_download(chat, id, &media) {
            self.open_when_downloaded.insert((chat.clone(), id.clone()));
        }
        cx.notify();
    }

    /// Plays a voice note or audio file inline, stopping any other. If macOS
    /// can't decode it, it opens in another app instead.
    fn play_voice(&mut self, chat: &Jid, id: &MessageId, path: &std::path::Path, cx: &mut Context<Self>) {
        self.voice.borrow_mut().take();
        self.playing.borrow_mut().take();
        let (chat, id, path) = (chat.clone(), id.clone(), path.to_path_buf());
        cx.spawn(async move |this, cx| {
            // Voice notes may need converting first (see `audio::playable`).
            let source = path.clone();
            let playable = cx.background_executor().spawn(async move { audio::playable(&source) }).await;
            let _ = this.update(cx, |this, cx| {
                let speed = this.voice_speed.get();
                match playable.as_deref().and_then(|p| audio::AudioPlayer::play(p, speed)) {
                    Some(player) => *this.voice.borrow_mut() = Some(VoicePlaying { chat, id, player }),
                    None => open_path(&path),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Plays a downloaded video in the viewer, stopping any other one.
    fn play_video(&mut self, chat: &Jid, id: &MessageId, path: &std::path::Path, kind: Option<MediaKind>) {
        let looping = kind == Some(MediaKind::Gif);
        *self.playing.borrow_mut() = VideoPlayer::play(path, looping).map(|player| Playing {
            chat: chat.clone(),
            id: id.clone(),
            player,
        });
        // Fall back to the system player if AVFoundation can't open it.
        if self.playing.borrow().is_none() {
            open_path(path);
        }
    }

    /// Rebuilds the open conversation's rows if its messages changed, and tells
    /// the list which rows to re-measure (only those from the first change on).
    fn refresh_conversation(&mut self) {
        let Some(jid) = self.selected.clone() else {
            self.conversation = None;
            return;
        };
        let Some(chat) = self.session.store.get(&jid) else { return };
        let rev = self.session.conversation_revision(&jid);
        let fresh = self.conversation.as_ref().is_some_and(|c| c.jid == jid && c.rev == rev);
        if fresh && !self.jump_to_latest {
            return;
        }
        let rows = message_rows(chat, self.session.downloading(), &self.session.store);
        self.auto_download(&jid);

        match &mut self.conversation {
            Some(view) if view.jid == jid => {
                let old_len = view.rows.len();
                let first_change = view
                    .rows
                    .iter()
                    .zip(rows.iter())
                    .position(|(a, b)| a != b)
                    .unwrap_or(old_len.min(rows.len()));
                if first_change < old_len || rows.len() != old_len {
                    view.list.splice(first_change..old_len, rows.len() - first_change);
                }
                view.rows = Rc::new(rows);
                view.rev = rev;
            }
            _ => {
                // Bottom alignment starts at the newest message and stays
                // pinned there as messages arrive, unless the user scrolls up.
                let list = ListState::new(rows.len(), ListAlignment::Bottom, px(1000.));
                self.conversation = Some(ConversationView { jid, rev, rows: Rc::new(rows), list });
            }
        }
        if std::mem::take(&mut self.jump_to_latest)
            && let Some(view) = &self.conversation
        {
            view.list.reset(view.rows.len());
        }
        if let Some(id) = self.pending_jump.take()
            && let Some(view) = &self.conversation
            && let Some(ix) = view.rows.iter().position(|r| matches!(r, MessageRow::Bubble { id: rid, .. } if *rid == id))
        {
            view.list.scroll_to_reveal_item(ix);
        }
    }

    fn open_chat(&mut self, jid: Jid, window: &mut Window, cx: &mut Context<Self>) {
        // Marks it read, clears its notifications, pauses composing elsewhere.
        self.act(Intent::OpenChat(jid.clone()), cx);
        let Some(name) = self.session.store.get(&jid).map(|c| c.display_name()) else { return };
        self.playing.borrow_mut().take();
        self.voice.borrow_mut().take();
        self.gif_players.borrow_mut().clear();
        self.reaction_picker.borrow_mut().take();
        if self.group_panel().is_some_and(|p| p.jid != jid) {
            self.side_panel = None;
        }
        self.selected = Some(jid);
        self.jump_to_latest = true;
        self.close_mention_picker(cx);
        fields::clear_area(&self.composer, window, cx);
        self.composer
            .update(cx, |c, cx| c.set_placeholder(format!("Message {name}"), window, cx));
        window.focus(&self.composer.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    /// Opens a mentioned person's 1:1 chat when we know their phone-number JID.
    pub(super) fn open_mention(&mut self, jid: &Jid, window: &mut Window, cx: &mut Context<Self>) {
        let canon = self.session.store.canonical(jid);
        if canon.is_phone() {
            self.start_chat(canon, window, cx);
        }
    }

    fn on_composer_change(&mut self, cx: &mut Context<Self>) {
        self.sync_mention_picker(cx);
        let Some(chat) = self.selected.clone() else { return };
        let empty = fields::area_value_trimmed(&self.composer, cx).is_empty();
        self.act(Intent::ComposerChanged { chat, empty }, cx);
    }

    fn start_reply(&mut self, chat: &Jid, id: &MessageId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.session.quote_target(chat, id) else { return };
        let (name, color) = if target.from_me {
            ("You".to_string(), theme::accent_dark())
        } else {
            match &target.sender_jid {
                Some(jid) => {
                    let s = self.session.store.sender_name(jid, None);
                    (s.name, sender_color(&s.key))
                }
                None => (
                    self.session.store.get(chat).map(|c| c.display_name()).unwrap_or_default(),
                    theme::accent_dark(),
                ),
            }
        };
        let preview = self
            .session
            .store
            .message(chat, id)
            .map(|m| plain_mentions(&target.text, &m.mentions, &self.session.store))
            .unwrap_or_else(|| target.text.clone());
        self.composer_state.replying =
            Some(ReplyDraft { chat: chat.clone(), target, preview: preview.into(), name: name.into(), color });
        window.focus(&self.composer.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    /// Toggles our `emoji` reaction on a message.
    fn react(&mut self, chat: &Jid, id: &MessageId, emoji: &str, cx: &mut Context<Self>) {
        self.reaction_picker.borrow_mut().take();
        self.act(Intent::React { chat: chat.clone(), id: id.clone(), emoji: emoji.to_string() }, cx);
    }

    fn ask_delete(&mut self, _chat: &Jid, id: &MessageId, _window: &mut Window, cx: &mut Context<Self>) {
        *self.reaction_picker.borrow_mut() = Some(Picker { id: id.clone(), mode: PickerMode::Delete });
        cx.notify();
    }

    /// Deletes a message here (and on your phone) or, for your own recent
    /// messages, for everyone.
    fn delete_message(&mut self, chat: &Jid, id: &MessageId, everyone: bool, cx: &mut Context<Self>) {
        self.reaction_picker.borrow_mut().take();
        self.act(Intent::Delete { chat: chat.clone(), id: id.clone(), everyone }, cx);
    }

    fn toggle_reaction_picker(&mut self, _chat: &Jid, id: &MessageId, _window: &mut Window, cx: &mut Context<Self>) {
        let mut picker = self.reaction_picker.borrow_mut();
        *picker = if picker.as_ref().is_some_and(|p| &p.id == id) {
            None
        } else {
            Some(Picker { id: id.clone(), mode: PickerMode::Quick })
        };
        cx.notify();
    }

    fn set_picker_mode(&mut self, mode: PickerMode, cx: &mut Context<Self>) {
        if let Some(p) = self.reaction_picker.borrow_mut().as_mut() {
            p.mode = mode;
        }
        cx.notify();
    }

    fn toggle_quick_reaction(&mut self, emoji: &str, cx: &mut Context<Self>) {
        self.act(Intent::ToggleQuickReaction(emoji.to_string()), cx);
    }

    fn close_reaction_picker(&mut self, cx: &mut Context<Self>) {
        let had_picker = self.reaction_picker.borrow_mut().take().is_some();
        if std::mem::take(&mut self.composer_state.emoji_open) {
            self.composer_state.emoji_closed = Some(Instant::now());
            cx.notify();
        } else if had_picker {
            cx.notify();
        }
    }

    fn toggle_composer_emoji(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reaction_picker.borrow_mut().take();
        // The mouse-down outside the grid already closed it: that was this click.
        let just_closed = self.composer_state.emoji_closed.take().is_some_and(|t| t.elapsed() < Duration::from_millis(300));
        self.composer_state.emoji_open = !self.composer_state.emoji_open && !just_closed;
        if self.composer_state.emoji_open {
            self.fetch_saved_stickers(cx);
        }
        window.focus(&self.composer.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    /// Scrolls the conversation to a quoted message, if it's loaded.
    fn jump_to_message(&mut self, id: &MessageId, cx: &mut Context<Self>) {
        if let Some(view) = &self.conversation
            && let Some(ix) = view.rows.iter().position(|r| matches!(r, MessageRow::Bubble { id: rid, .. } if rid == id))
        {
            view.list.scroll_to_reveal_item(ix);
            cx.notify();
        }
    }

    /// Opens the file picker and sends what's chosen.
    fn pick_files(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Send".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                let _ = this.update_in(cx, |this, window, cx| this.send_files(paths, window, cx));
            }
        })
        .detach();
    }

    /// Sends files to the open chat. Text in the composer becomes the caption
    /// of the first one.
    fn send_files(&mut self, paths: Vec<std::path::PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(jid) = self.selected.clone() else { return };
        let caption = Some(fields::area_value_trimmed(&self.composer, cx)).filter(|c| !c.is_empty());
        let mentions = if caption.is_some() { self.composer_mentions(cx) } else { Vec::new() };
        let quote = self.composer_state.replying.take().filter(|r| r.chat == jid).map(|r| r.target);
        let files = paths.into_iter().filter(|p| p.is_file()).map(outgoing_file).collect();
        self.act(Intent::SendFiles { chat: jid, files, caption, quote, mentions }, cx);
        self.close_mention_picker(cx);
        fields::clear_area(&self.composer, window, cx);
    }

    /// Stickers are tiny: fetch the ones the Stickers tab shows so the grid
    /// fills in (most arrived without a file of their own).
    fn fetch_saved_stickers(&mut self, cx: &mut Context<Self>) {
        let kind = match self.composer_state.tab {
            ComposerTab::Stickers => MediaKind::Sticker,
            ComposerTab::Gifs => MediaKind::Gif,
            ComposerTab::Emoji => return,
        };
        // A few at a time: a burst of downloads trips WhatsApp's rate limit.
        let mut budget = 24;
        for (chat, id, media) in self.session.store.saved_media(kind) {
            match media.file.as_ref().filter(|f| f.exists()) {
                None if !media.unavailable && budget > 0 => {
                    if !self.session.is_downloading(&chat, &id) {
                        budget -= 1;
                    }
                    self.start_download(&chat, &id, &media);
                }
                // Downloaded GIF with no preview: grab its first frame.
                Some(file) if kind == MediaKind::Gif && media.thumbnail.is_none() => {
                    self.make_video_preview(chat, id, file.clone(), cx);
                }
                _ => {}
            }
        }
    }

    /// Saves a video's first frame as its preview image (in the background).
    fn make_video_preview(&mut self, chat: Jid, id: MessageId, file: std::path::PathBuf, cx: &mut Context<Self>) {
        if !self.previews_requested.insert((chat.clone(), id.clone())) {
            return;
        }
        let dest = paths::media_dir("thumbs", &chat).join(format!("{}-frame.jpg", paths::file_stem(&id)));
        cx.spawn(async move |this, cx| {
            let made = cx
                .background_executor()
                .spawn(async move {
                    let jpeg = crate::ui::video::first_frame_jpeg(&file)?;
                    std::fs::write(&dest, jpeg).ok()?;
                    Some(dest)
                })
                .await;
            if let Some(path) = made {
                let _ = this.update(cx, |this, cx| {
                    if let Some(media) = this.session.store.media_mut(&chat, &id) {
                        media.thumbnail = Some(path);
                    }
                    this.schedule_save(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Sends a GIF or sticker from the picker to the open chat.
    fn send_saved(&mut self, media: Media, cx: &mut Context<Self>) {
        let Some(jid) = self.selected.clone() else { return };
        self.composer_state.emoji_open = false;
        self.act(Intent::SendSaved { chat: jid, media }, cx);
    }

    fn send_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(jid) = self.selected.clone() else { return };
        let text = fields::area_value_trimmed(&self.composer, cx);
        if text.is_empty() {
            return;
        }
        let mentions = self.composer_mentions(cx);
        let quote = self.composer_state.replying.take().filter(|r| r.chat == jid).map(|r| r.target);
        self.act(Intent::SendText { chat: jid, text, quote, mentions }, cx);
        self.close_mention_picker(cx);
        fields::clear_area(&self.composer, window, cx);
    }

    // ----------------------------------------------------------- onboarding

    // -------------------------------------------------------------- sidebar

    fn render_sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.chat_rows.clone();
        let total_unread = self.session.store.total_unread();
        let status: Option<(&str, Rgba)> = match self.session.connection {
            Connection::Online => None,
            Connection::Connecting => Some(("Connecting…", theme::text_secondary())),
            Connection::Offline => Some(("Offline, reconnecting…", rgb(0xc2410c))),
        };
        let has_any_chat = self.session.store.has_chats();
        let selected = self.selected.clone();
        let view = cx.entity().downgrade();

        div()
            .flex()
            .flex_col()
            .w(px(380.))
            .h_full()
            .flex_none()
            .bg(theme::sidebar_bg())
            .border_r_1()
            .border_color(theme::divider())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(64.))
                    .pl(px(88.)) // room for the macOS traffic lights
                    .pr_4()
                    .child(
                        div()
                            .text_size(px(22.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme::text_primary())
                            .child("Chats"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .when(total_unread > 0, |el| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_secondary())
                                        .child(format!("{total_unread} unread")),
                                )
                            })
                            .child(
                                div()
                                    .id("new-chat")
                                    .tooltip(tip("New chat or group"))
                                    .p_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme::search_bg()))
                                    .child(icon(Icon::SquarePen, px(18.)).text_color(theme::text_secondary()))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.set_sidebar(SidebarMode::NewChat, window, cx)
                                    })),
                            )

                    ),
            )
            .when_some(status, |el, (text, color)| {
                el.child(
                    div()
                        .mx_4()
                        .mb_2()
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .bg(theme::search_bg())
                        .text_xs()
                        .text_color(color)
                        .child(text),
                )
            })
            .child(
                div().px_4().pb_3().child(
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
                        .child(line(&self.search)),
                ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .px_4()
                    .pb_3()
                    .child(self.filter_chip("All", Filter::All, cx))
                    .child(self.filter_chip("Unread", Filter::Unread, cx))
                    .child(self.filter_chip("Groups", Filter::Groups, cx)),
            )
            .child(if rows.is_empty() {
                let hint = if has_any_chat {
                    "No chats found"
                } else {
                    "No chats yet. New messages will appear here as they arrive."
                };
                div()
                    .flex_1()
                    .p_6()
                    .text_sm()
                    .text_center()
                    .text_color(theme::text_secondary())
                    .child(hint)
                    .into_any_element()
            } else {
                // Only the rows in view are built; every row is the same height.
                uniform_list("chat-list", rows.len(), move |range, _, _| {
                    range
                        .map(|ix| {
                            let row = &rows[ix];
                            let is_selected = selected.as_ref() == Some(&row.jid);
                            chat_row(row, is_selected, view.clone())
                        })
                        .collect()
                })
                .flex_1()
                .track_scroll(&self.chat_list_scroll)
                .into_any_element()
            })
            .child(self.render_account_footer(cx))
    }

    /// Bottom of the sidebar: who's signed in, and log out.
    fn render_account_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // Just "You": the number and full name stay off screen.
        let (name, _phone, picture) = self.session.store.profile();
        let initials: String = name
            .unwrap_or_else(|| "You".into())
            .split_whitespace()
            .filter_map(|w| w.chars().find(|c| c.is_alphanumeric()))
            .take(2)
            .collect::<String>()
            .to_uppercase();
        let confirming = self.confirm_logout;
        let gear = div()
            .id("open-settings")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(34.))
            .rounded_full()
            .cursor_pointer()
            .when(self.settings_open(), |el| el.bg(theme::divider()))
            .hover(|s| s.bg(theme::divider()))
            .tooltip(tip_key("Settings", "⌘,"))
            .child(icon(Icon::Settings, px(18.)).text_color(if self.settings_open() {
                theme::accent_dark()
            } else {
                theme::text_secondary()
            }))
            .on_click(cx.listener(|this, _, window, cx| this.open_settings(&OpenSettings, window, cx)));
        let logout = div()
            .id("logout")
            .when(confirming, |el| {
                el.tooltip(tip_detail("Click again to log out", "Celer will stop receiving your messages."))
            })
            .when(!confirming, |el| {
                el.tooltip(tip_detail("Log out", "Unlinks Celer from your WhatsApp. You can link again any time."))
            })
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(34.))
            .rounded_full()
            .cursor_pointer()
            .when(confirming, |el| el.bg(theme::danger_soft()))
            .when(!confirming, |el| el.hover(|s| s.bg(theme::divider())))
            .child(icon(Icon::LogOut, px(17.)).text_color(if confirming { theme::danger() } else { theme::text_secondary() }))
            .on_click(cx.listener(|this, _, _, cx| this.logout(cx)));
        // A grey card inset from the edges, lifted by a soft upward shadow,
        // so it reads as its own area rather than one more chat row.
        let card = div()
            .flex()
            .items_center()
            .gap_3()
            .p_3()
            .rounded_xl()
            .bg(theme::panel_header_bg())
            .border_1()
            .border_color(theme::divider())
            .child(avatar_from(initials.into(), theme::accent(), picture, 38.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().text_sm().font_weight(FontWeight::MEDIUM).child("You")),
            )
            .child(div().flex().flex_none().items_center().gap_2().child(gear).child(logout));
        div()
            .flex_none()
            .p_3()
            .bg(theme::sidebar_bg())
            .shadow(vec![gpui::BoxShadow {
                color: gpui::hsla(0., 0., 0., 0.06),
                offset: gpui::point(px(0.), px(-4.)),
                blur_radius: px(12.),
                spread_radius: px(0.),
                inset: false,
            }])
            .child(card)
    }

    fn filter_chip(&self, label: &'static str, filter: Filter, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.filter == filter;
        div()
            .id(label)
            .px_3()
            .py(px(4.))
            .rounded_full()
            .text_sm()
            .cursor_pointer()
            .when(active, |el| el.bg(theme::accent_soft()).text_color(theme::accent_dark()))
            .when(!active, |el| {
                el.bg(theme::search_bg())
                    .text_color(theme::text_secondary())
                    .hover(|s| s.bg(theme::divider()))
            })
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.filter = filter;
                this.chat_list_scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
                cx.notify();
            }))
    }

    // --------------------------------------------------------- conversation

    fn render_conversation(&self, chat: &Chat, cx: &mut Context<Self>) -> impl IntoElement {
        let typing = self.session.store.typing_label(chat);
        let status: SharedString = if chat.is_group() {
            "Group".into()
        } else if let Some(phone) = chat.jid.phone() {
            phone.into()
        } else {
            SharedString::default()
        };
        let messages: AnyElement = match &self.conversation {
            Some(conversation) => {
                let rows = conversation.rows.clone();
                let chat_jid = conversation.jid.clone();
                let view = cx.entity().downgrade();
                let picker = self.reaction_picker.clone();
                let quick: Rc<Vec<SharedString>> =
                    Rc::new(self.session.store.quick_reactions().into_iter().map(SharedString::from).collect());
                // Only rows near the viewport are built and measured.
                let players = RowPlayers {
                    gifs: self.gif_players.clone(),
                    voice: self.voice.clone(),
                    voice_speed: self.voice_speed.clone(),
                };
                list(conversation.list.clone(), move |ix, window, _| {
                    let open = picker.borrow().clone();
                    message_row(&rows[ix], &chat_jid, &view, open.as_ref(), &quick, &players, window)
                })
                    .size_full()
                    .pt(px(12.))
                    .pb(px(8.))
                    .into_any_element()
            }
            None => div().into_any_element(),
        };

        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .h_full()
            .min_w_0()
            .child(self.render_wallpaper())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .h(px(64.))
                    .px(px(16.))
                    .flex_none()
                    .bg(theme::panel_header_bg())
                    .border_b_1()
                    .border_color(theme::divider())
                    .id("chat-header")
                    .when(chat.is_group(), |el| {
                        el.cursor_pointer()
                            .tooltip(tip("Group info"))
                            .on_click(cx.listener(|this, _, _, cx| this.open_group_panel(cx)))
                    })
                    .child(avatar(chat, 40.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_color(theme::text_primary())
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(chat.display_name()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .truncate()
                                    .text_color(theme::text_secondary())
                                    .child(status),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .id("links-button")
                                    .tooltip(tip("Links shared in this chat"))
                                    .p(px(8.))
                                    .rounded_full()
                                    .cursor_pointer()
                                    .when(self.links_panel_open(), |el| el.bg(theme::divider()))
                                    .hover(|s| s.bg(theme::divider()))
                                    .child(icon(Icon::Link, px(18.)).text_color(theme::text_secondary()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_links_panel(cx);
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .id("drop-zone")
                    .flex_1()
                    .min_h_0()
                    .drag_over::<gpui::ExternalPaths>(|style, _, _, _| style.bg(theme::accent_soft()))
                    .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                        this.send_files(paths.paths().to_vec(), window, cx);
                    }))
                    .relative()
                    .flex()
                    .flex_col()
                    .child(div().flex_1().min_h_0().child(messages))
                    .children(typing.map(typing_bubble))
                    .children(self.render_emoji_grid(cx)),
            )
            .child(self.render_composer(&chat.jid, cx))
    }

    /// The chat background, under both the messages and the message box
    /// (everything below the 64px header).
    fn render_wallpaper(&self) -> impl IntoElement {
        let image = self.settings.wallpaper_image.clone().filter(|p| p.exists());
        div()
            .absolute()
            .top(px(64.))
            .bottom_0()
            .left_0()
            .right_0()
            .bg(theme::wallpaper())
            .when_some(image, |el, path| {
                el.child(img(path).size_full().object_fit(ObjectFit::Cover))
                    // Darken pictures in dark mode so bubbles stay readable.
                    .when(theme::is_dark(), |el| {
                        el.child(div().absolute().inset_0().bg(rgba(0x0000_0080)))
                    })
            })
    }

    /// The message box: a floating white card on the chat background, with
    /// the reply preview inside it and emoji + attach on the right of the field.
    /// Enter sends (see the composer PressEnter subscription).
    fn render_composer(&self, chat: &Jid, cx: &mut Context<Self>) -> impl IntoElement {
        let reply = self.composer_state.replying.as_ref().filter(|r| &r.chat == chat);
        let field_button = |id: &'static str, glyph: Icon, active: bool| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(36.))
                .rounded_full()
                .cursor_pointer()
                .when(active, |el| el.bg(theme::search_bg()))
                .hover(|s| s.bg(theme::search_bg()))
                .child(icon(glyph, px(21.)).text_color(if active {
                    theme::accent_dark()
                } else {
                    theme::text_secondary()
                }))
        };

        let card = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .bg(theme::surface())
            .rounded(px(24.))
            .shadow_md()
            .when_some(reply, |el, reply| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .pl(px(8.))
                        .pr(px(6.))
                        .pt(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(quote_block(reply.name.clone(), reply.color, reply.preview.clone(), false)),
                        )
                        .child(
                            div()
                                .id("cancel-reply")
                                .tooltip(tip_key("Cancel reply", "Esc"))
                                .p_1()
                                .rounded_full()
                                .cursor_pointer()
                                .hover(|s| s.bg(theme::search_bg()))
                                .child(icon(Icon::X, px(16.)).text_color(theme::text_secondary()))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.composer_state.replying = None;
                                    cx.notify();
                                })),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .h(px(48.))
                    .pl(px(16.))
                    .pr(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .child(area(&self.composer).token(mention_picker::render_token)),
                    )
                    .child(
                        field_button("composer-emoji", Icon::Smile, self.composer_state.emoji_open)
                            .tooltip(tip("Emoji"))
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_composer_emoji(window, cx))),
                    )
                    .child(
                        field_button("attach", Icon::Paperclip, false)
                            .tooltip(tip("Attach photos, videos or files"))
                            .on_click(cx.listener(|this, _, _, cx| this.pick_files(cx))),
                    ),
            );

        // Sits on the chat wallpaper so the card reads as floating over it.
        div()
            .relative()
            .flex()
            .items_end()
            .flex_none()
            .px(px(16.))
            .pt(px(8.))
            .pb(px(16.))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                if this.mention_picker_open() {
                    this.move_mention_picker(-1, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                if this.mention_picker_open() {
                    this.move_mention_picker(1, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, action: &Enter, window, cx| {
                if this.mention_picker_open() && !action.secondary && !action.shift {
                    this.accept_mention(None, window, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                if this.mention_picker_open() {
                    this.accept_mention(None, window, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                if this.mention_picker_open() {
                    this.dismiss_mention_picker(cx);
                    cx.stop_propagation();
                }
            }))
            .child(card)
            .children(self.render_mention_picker(cx))
    }

    /// Your GIFs or stickers, gathered from every chat, as a tappable grid.
    fn render_saved_media_grid(&self, cx: &mut Context<Self>) -> AnyElement {
        let kind = if self.composer_state.tab == ComposerTab::Gifs { MediaKind::Gif } else { MediaKind::Sticker };
        let items = self.session.store.saved_media(kind);
        if items.is_empty() {
            return div()
                .h(px(300.))
                .flex()
                .items_center()
                .justify_center()
                .px_6()
                .text_sm()
                .text_center()
                .text_color(theme::text_secondary())
                .child(if kind == MediaKind::Gif {
                    "No GIFs yet. GIFs sent or received in your chats show up here."
                } else {
                    "No stickers yet. Stickers sent or received in your chats show up here."
                })
                .into_any_element();
        }
        let is_sticker = kind == MediaKind::Sticker;
        div()
            .id("saved-media")
            .h(px(300.))
            .p_2()
            .overflow_y_scroll()
            .child(div().flex().flex_wrap().gap_2().children(items.into_iter().enumerate().map(|(i, (_, _, media))| {
                // Stickers show their own file (animated WebP); GIFs are videos,
                // so they show their still preview with a GIF badge.
                let preview = if is_sticker {
                    media.file.clone().filter(|f| f.exists()).or(media.thumbnail.clone())
                } else {
                    media.thumbnail.clone()
                };
                let tile = div()
                    .id(("saved", i))
                    .relative()
                    .size(px(100.))
                    .rounded_md()
                    .overflow_hidden()
                    .cursor_pointer()
                    .when(!is_sticker, |el| el.bg(theme::overlay_soft()))
                    .hover(|s| s.bg(theme::overlay_hover()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when_some(preview.clone(), |el, path| {
                        el.child(
                            img(path)
                                .size_full()
                                .object_fit(if is_sticker { ObjectFit::Contain } else { ObjectFit::Cover })
                                .id(SharedString::from(format!("saved-img-{i}"))),
                        )
                    })
                    // No picture yet (GIFs without a preview, stickers still
                    // downloading): an icon rather than an empty box.
                    .when(preview.is_none(), |el| {
                        el.bg(theme::overlay_soft()).child(
                            icon(if is_sticker { Icon::Sticker } else { Icon::Video }, px(26.))
                                .text_color(theme::text_secondary()),
                        )
                    })
                    .when(!is_sticker, |el| {
                        el.child(
                            div()
                                .absolute()
                                .bottom(px(4.))
                                .left(px(4.))
                                .px(px(4.))
                                .rounded(px(3.))
                                .bg(rgba(0x0000_0099))
                                .text_size(px(10.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(0xffffff))
                                .child("GIF"),
                        )
                    })
                    .tooltip(tip(if is_sticker { "Send sticker" } else { "Send GIF" }));
                tile.on_click(cx.listener(move |this, _, _, cx| this.send_saved(media.clone(), cx)))
            })))
            .into_any_element()
    }

    /// The full emoji grid: for typing (docked bottom-right, above the
    /// composer's emoji button) or for reacting (bottom-right).
    fn render_emoji_grid(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let chat = self.selected.clone()?;
        let picker = self.reaction_picker.borrow().clone();
        let typing = self.composer_state.emoji_open;
        let picker = match picker {
            Some(p) if matches!(p.mode, PickerMode::All | PickerMode::Customize) => Some(p),
            _ if typing => None,
            _ => return None,
        };
        let customizing = picker.as_ref().is_some_and(|p| p.mode == PickerMode::Customize);
        let quick: Vec<SharedString> = self.session.store.quick_reactions().into_iter().map(SharedString::from).collect();
        // The message being reacted to; none while picking emoji to type.
        let target: Option<MessageId> = picker.map(|p| p.id);
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme::divider())
            .when(typing, |el| {
                let tab = self.composer_state.tab;
                let tab_button = |t: ComposerTab, label: &'static str| {
                    div()
                        .id(SharedString::from(format!("ctab-{label}")))
                        .px_2()
                        .py(px(3.))
                        .rounded_md()
                        .text_sm()
                        .cursor_pointer()
                        .when(tab == t, |el| el.bg(theme::overlay_hover()).text_color(theme::text_primary()))
                        .when(tab != t, |el| el.text_color(theme::text_secondary()).hover(|s| s.bg(theme::overlay_soft())))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.composer_state.tab = t;
                            this.fetch_saved_stickers(cx);
                            cx.notify();
                        }))
                };
                el.child(
                    div()
                        .flex()
                        .gap_1()
                        .child(tab_button(ComposerTab::Emoji, "Emoji"))
                        .child(tab_button(ComposerTab::Gifs, "GIFs"))
                        .child(tab_button(ComposerTab::Stickers, "Stickers")),
                )
            })
            .child(div().flex_1().text_sm().font_weight(FontWeight::MEDIUM).child(if typing {
                String::new()
            } else if customizing {
                format!("Pick your quick reactions ({}/{})", quick.len(), crate::domain::emoji::MAX_QUICK)
            } else {
                "React with any emoji".to_string()
            }))
            .when(!typing, |el| el.child(
                div()
                    .id("grid-customize")
                    .px_2()
                    .py(px(2.))
                    .rounded_md()
                    .text_xs()
                    .cursor_pointer()
                    .when(customizing, |el| el.bg(theme::accent()).text_color(rgb(0xffffff)))
                    .when(!customizing, |el| {
                        el.bg(theme::search_bg()).text_color(theme::text_secondary()).hover(|s| s.bg(theme::divider()))
                    })
                    .child(if customizing { "Done" } else { "Customize" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_picker_mode(if customizing { PickerMode::All } else { PickerMode::Customize }, cx)
                    })),
            ))
            .child(
                div()
                    .id("grid-close")
                    .tooltip(tip("Close"))
                    .p_1()
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::search_bg()))
                    .child(icon(Icon::X, px(16.)).text_color(theme::text_secondary()))
                    .on_click(cx.listener(|this, _, _, cx| this.close_reaction_picker(cx))),
            );
        let sections = crate::domain::emoji::categories().iter().map(|(name, emojis)| {
            div()
                .flex()
                .flex_col()
                .child(div().px_1().pt_2().pb_1().text_xs().text_color(theme::text_secondary()).child(*name))
                .child(div().flex().flex_wrap().children(emojis.iter().map(|emoji| {
                    let e = SharedString::from(*emoji);
                    let chosen = customizing && quick.contains(&e);
                    let (chat, target) = (chat.clone(), target.clone());
                    div()
                        .id(SharedString::from(format!("g-{emoji}")))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(36.))
                        .rounded_md()
                        .cursor_pointer()
                        .text_size(px(20.))
                        .hover(|s| s.bg(theme::search_bg()))
                        .when(chosen, |el| el.bg(theme::accent_soft()).border_1().border_color(theme::accent()))
                        .child(*emoji)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if typing {
                                // Stays open so several can be added.
                                fields::insert_area(&this.composer, &e, window, cx);
                                window.focus(&this.composer.read(cx).focus_handle(cx), cx);
                            } else if customizing {
                                this.toggle_quick_reaction(&e, cx);
                            } else if let Some(id) = &target {
                                this.react(&chat, id, &e, cx);
                            }
                        }))
                })))
        });
        Some(
            div()
                .absolute()
                // Typing: 16px composer outer padding + 8px card right padding + 36px attach button,
                // and 4px above drop-zone's bottom (+ 8px composer top padding = 12px above the card).
                .when(typing, |el| el.right(px(60.)).bottom(px(4.)))
                .when(!typing, |el| el.right_4().bottom_4())
                .w(px(340.))
                .flex()
                .flex_col()
                .rounded_lg()
                .bg(theme::surface())
                .shadow_lg()
                .border_1()
                .border_color(theme::divider())
                .occlude()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_reaction_picker(cx)))
                .child(header)
                .child(if typing && self.composer_state.tab != ComposerTab::Emoji {
                    self.render_saved_media_grid(cx)
                } else {
                    div().id("emoji-grid").h(px(300.)).px_2().pb_2().overflow_y_scroll().children(sections).into_any_element()
                })
                .into_any_element(),
        )
    }

}

impl Focusable for Celer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Celer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let system_dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let pack = self.settings.resolved_theme(system_dark);
        theme::apply(pack, self.settings.wallpaper);
        // Keep gpui-component Input/Switch/Textarea on the same light/dark
        // family so their foreground isn't dark-on-dark (or light-on-light).
        {
            use gpui_kit::component::theme::{ActiveTheme, Theme, ThemeMode};
            let want_dark = pack.kind == theme::ThemeKind::Dark;
            if cx.theme().mode.is_dark() != want_dark {
                Theme::change(
                    if want_dark { ThemeMode::Dark } else { ThemeMode::Light },
                    Some(window),
                    cx,
                );
            }
            // Placeholder text and text selection follow the Celer theme.
            // Only write on change: updating the global re-renders windows.
            let placeholder: gpui::Hsla = theme::placeholder().into();
            let selection: gpui::Hsla = theme::selection().into();
            if cx.theme().muted_foreground != placeholder || cx.theme().selection != selection {
                let component = Theme::global_mut(cx);
                component.muted_foreground = placeholder;
                component.selection = selection;
            }
        }
        window.set_rem_size(px(self.settings.text_size.rem()));
        self.refresh_chat_rows(cx);
        self.refresh_conversation();

        let root = div()
            .flex()
            .size_full()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::open_palette))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(|this, _: &Escape, _, cx| {
                if this.composer_state.replying.is_some() || this.composer_state.emoji_open {
                    this.composer_state.replying = None;
                    this.composer_state.emoji_open = false;
                    cx.notify();
                }
            }))
            .font_family(".SystemUIFont")
            .text_color(theme::text_primary())
            .bg(theme::sidebar_bg());

        // Once per launch, open the most recent chat (as soon as there is one).
        let mut opening = false;
        if matches!(self.session.link, Link::Linked)
            && !self.opened_recent
            && self.selected.is_none()
            && let Some(jid) = self.chat_rows.first().map(|row| row.jid.clone())
        {
            self.opened_recent = true;
            opening = true;
            // After this frame: opening a chat changes state render is reading.
            cx.defer_in(window, move |this, window, cx| {
                // The docked switcher may be up (chats arrived after linking).
                if this.palette().is_some() {
                    this.set_overlay(None);
                }
                this.open_chat(jid, window, cx);
            });
        }

        // No chat open: the switcher takes the empty space, ready to type in.
        if matches!(self.session.link, Link::Linked) && !opening && !self.showing_chat() && self.overlay.is_none() {
            self.open_home_palette(window, cx);
        }

        if !matches!(self.session.link, Link::Linked) {
            // The update pill too: people sit on this screen until they link.
            return root.child(self.render_onboarding(cx)).children(self.render_update_banner(cx));
        }

        let main: AnyElement = match self.selected.as_ref().and_then(|jid| self.session.store.get(jid)) {
            Some(chat) => self.render_conversation(chat, cx).into_any_element(),
            // The ⌘K switcher, docked in the empty main area.
            None => self.render_palette(true, cx).unwrap_or_else(|| div().flex_1().h_full().bg(theme::panel_header_bg()).into_any_element()),
        };
        let sidebar: AnyElement = if self.sidebar_mode == SidebarMode::Chats {
            self.render_sidebar(cx).into_any_element()
        } else {
            self.render_picker(cx)
        };
        let panel = self
            .group_panel()
            .map(|p| self.render_group_panel(p, cx))
            .or_else(|| self.render_links_panel(cx));
        // At most one overlay: settings, palette, or viewer.
        let overlay = if self.settings_open() {
            Some(self.render_settings(cx))
        } else if self.palette().is_some() && self.showing_chat() {
            self.render_palette(false, cx)
        } else if self.viewer().is_some() {
            self.render_viewer(window, cx)
        } else {
            None
        };
        root.relative()
            .child(sidebar)
            .child(main)
            .children(panel)
            .children(overlay)
            .children(self.render_notice())
            .children(self.render_update_banner(cx))
    }
}

// ------------------------------------------------------------------ helpers

/// What we tell the session about a file we're about to send.
fn outgoing_file(path: std::path::PathBuf) -> OutgoingFile {
    let kind = paths::kind_for_path(&path);
    let (width, height) = match kind {
        MediaKind::Image => image::image_dimensions(&path).map(|(w, h)| (Some(w), Some(h))).unwrap_or((None, None)),
        _ => (None, None),
    };
    OutgoingFile {
        kind,
        mimetype: paths::mime_for_path(&path),
        file_name: path.file_name().and_then(|n| n.to_str()).map(str::to_string),
        file_length: std::fs::metadata(&path).ok().map(|m| m.len()),
        width,
        height,
        path,
    }
}

fn notify_prefs(settings: &crate::ui::settings::Settings) -> NotifyPrefs {
    NotifyPrefs {
        enabled: settings.notifications,
        preview: settings.notification_preview,
        sound: settings.notification_sound,
    }
}

/// How many bars a voice note's waveform is drawn with.
const WAVE_BARS: usize = 40;

/// Bar heights (0.15..=1) for a voice note: WhatsApp's own waveform when the
/// message carried one, resampled to `WAVE_BARS`; otherwise a stand-in shape
/// that stays the same for the same note.
fn waveform_bars(media: &Media) -> Vec<f32> {
    match media.waveform.as_deref().filter(|w| !w.is_empty()) {
        Some(samples) => {
            let peak = samples.iter().copied().max().unwrap_or(1).max(1) as f32;
            (0..WAVE_BARS)
                .map(|i| {
                    let from = i * samples.len() / WAVE_BARS;
                    let to = ((i + 1) * samples.len() / WAVE_BARS).max(from + 1).min(samples.len());
                    let chunk = &samples[from.min(samples.len() - 1)..to];
                    let avg = chunk.iter().map(|&v| v as f32).sum::<f32>() / chunk.len() as f32;
                    (avg / peak).clamp(0.15, 1.)
                })
                .collect()
        }
        None => {
            let seed = media.file_length.unwrap_or(0) as f32 * 0.001 + media.seconds.unwrap_or(0) as f32;
            (0..WAVE_BARS)
                .map(|i| {
                    let x = i as f32 + seed;
                    (0.3 + 0.35 * (x * 0.9).sin().abs() + 0.3 * (x * 0.37 + 1.3).sin().abs()).clamp(0.15, 1.)
                })
                .collect()
        }
    }
}

/// A media caption, unless it only repeats the file name (WhatsApp fills
/// documents' captions with their name), which the card already shows.
fn caption_worth_showing(media: &Media) -> Option<String> {
    let caption = media.caption.as_deref()?.trim();
    let repeats_name = media.file_name.as_deref().is_some_and(|name| {
        let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
        caption.eq_ignore_ascii_case(name) || caption.eq_ignore_ascii_case(stem)
    });
    (!caption.is_empty() && !repeats_name).then(|| caption.to_string())
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().to_string()
}

fn plain_mentions(raw: &str, mentions: &[Jid], store: &Store) -> String {
    if mentions.is_empty() {
        raw.to_string()
    } else {
        text::render_mentions(raw, mentions, |j| store.mention_name(j)).0
    }
}

/// A chat's placeholder-avatar colour, stable per chat id.
fn chat_color(chat: &Chat) -> Rgba {
    const PALETTE: [u32; 10] = [
        0x25a18e, 0x7c3aed, 0xe76f51, 0x2a9d8f, 0xd97706, 0x0ea5e9, 0xdb2777, 0x475569,
        0x65a30d, 0xc2410c,
    ];
    let hash = chat.jid.as_str().bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
    rgb(PALETTE[hash as usize % PALETTE.len()])
}

fn avatar(chat: &Chat, size: f32) -> AnyElement {
    avatar_from(chat.initials().into(), chat_color(chat), chat.avatar.clone(), size)
}

fn avatar_from(initials: SharedString, color: Rgba, path: Option<PathBuf>, size: f32) -> AnyElement {
    match path {
        Some(path) => photo(path, size, move || initials_avatar(&initials, color, size)),
        None => initials_avatar(&initials, color, size),
    }
}

fn photo(path: PathBuf, size: f32, fallback: impl Fn() -> AnyElement + 'static) -> AnyElement {
    let fallback = std::rc::Rc::new(fallback);
    let loading = fallback.clone();
    img(path)
        .flex_none()
        .size(px(size))
        .rounded_full()
        .object_fit(ObjectFit::Cover)
        .with_fallback(move || fallback())
        .with_loading(move || loading())
        .into_any_element()
}

fn initials_avatar(initials: &str, color: Rgba, size: f32) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded_full()
        .bg(color)
        .text_size(px(size * 0.38))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(0xffffff))
        .child(initials.to_string())
        .into_any_element()
}

/// Delivery state as WhatsApp shows it: clock, one tick, two ticks, two blue ticks.
fn ticks(delivery: Delivery, on_image: bool, size: f32) -> impl IntoElement {
    let grey = if on_image { rgb(0xffffff) } else { rgb(0x8696a0) };
    let (glyph, color) = match delivery {
        Delivery::Pending => (Icon::Clock, grey),
        Delivery::Sent => (Icon::Check, grey),
        Delivery::Delivered => (Icon::CheckCheck, grey),
        Delivery::Read => (Icon::CheckCheck, theme::tick_read()),
        Delivery::Failed => (Icon::Alert, theme::danger()),
    };
    let size = if matches!(delivery, Delivery::Pending | Delivery::Failed) { size - 3. } else { size };
    icon(glyph, px(size)).text_color(color)
}

/// Time, "edited" and our ticks, small, in a bubble's bottom-right corner.
/// Over a photo or sticker, and on our accent-coloured bubbles, it sits on a
/// dark pill so the time and the read ticks stay readable in every theme.
fn bubble_meta(time: &SharedString, edited: bool, from_me: bool, delivery: Delivery, over_image: bool) -> gpui::Div {
    let color = if from_me || over_image { rgba(0xffffff_cc) } else { theme::text_secondary() };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(3.))
        .text_size(px(10.))
        .line_height(px(12.))
        .text_color(color)
        .when(edited, |el| el.child(div().italic().child("edited")))
        .child(time.clone())
        .when(from_me, |el| el.child(ticks(delivery, true, 14.)))
        .when(over_image || from_me, |el| {
            el.px(px(6.)).py(px(2.)).rounded_full().bg(rgba(if over_image { 0x0000_0073 } else { 0x0000_0040 }))
        })
}

fn open_path(path: impl AsRef<std::ffi::OsStr>) {
    let _ = std::process::Command::new("open").arg(path).spawn();
}

fn date_chip(label: &str) -> impl IntoElement {
    div().flex().justify_center().py(px(16.)).child(
        div()
            .px_3()
            .py_1()
            .rounded_md()
            .bg(theme::date_chip())
            .shadow_sm()
            .text_xs()
            .text_color(theme::text_secondary())
            .child(label.to_string()),
    )
}

// ------------------------------------------------------------ cached rows
//
// Rows are plain, pre-formatted data built once per change (names resolved,
// times formatted, previews cut), so scrolling only lays out what's visible
// and never touches the store or the clock.

/// A reply being written: which message, and how to label it.
struct ReplyDraft {
    chat: Jid,
    target: QuoteTarget,
    preview: SharedString,
    name: SharedString,
    color: Rgba,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ComposerTab {
    #[default]
    Emoji,
    Gifs,
    Stickers,
}

/// The reaction picker open on a message.
#[derive(Clone, PartialEq)]
struct Picker {
    id: MessageId,
    mode: PickerMode,
}

#[derive(Clone, Copy, PartialEq)]
enum PickerMode {
    /// The quick bar.
    Quick,
    /// The full emoji grid, reacting on click.
    All,
    /// The full grid, choosing what goes in the quick bar.
    Customize,
    /// "Delete this message?" in place of the hover buttons.
    Delete,
}

/// Looping, silent players for GIFs in view: ((chat, id), player).
type GifPlayers = Vec<((Jid, MessageId), VideoPlayer)>;

/// Keeps at most this many GIFs playing; the least recently drawn stop.
const MAX_GIF_PLAYERS: usize = 12;

/// The current frame of an inline GIF, starting its player if needed.
fn gif_frame(
    pool: &Rc<RefCell<GifPlayers>>,
    chat: &Jid,
    id: &MessageId,
    file: &std::path::Path,
    window: &mut Window,
) -> Option<objc2::rc::Retained<objc2_core_video::CVPixelBuffer>> {
    let mut pool = pool.borrow_mut();
    let pos = pool.iter().position(|((c, i), _)| c == chat && i == id);
    let entry = match pos {
        Some(pos) => pool.remove(pos),
        None => ((chat.clone(), id.clone()), VideoPlayer::play(file, true)?),
    };
    pool.insert(0, entry);
    pool.truncate(MAX_GIF_PLAYERS);
    let frame = pool[0].1.frame();
    window.request_animation_frame();
    frame
}

/// An inline video and the message it belongs to.
struct Playing {
    chat: Jid,
    id: MessageId,
    player: VideoPlayer,
}

/// Inline players the message rows draw from.
struct RowPlayers {
    gifs: Rc<RefCell<GifPlayers>>,
    voice: Rc<RefCell<Option<VoicePlaying>>>,
    voice_speed: Rc<Cell<f32>>,
}

/// A voice note or audio file playing (or paused) inline.
struct VoicePlaying {
    chat: Jid,
    id: MessageId,
    player: audio::AudioPlayer,
}

struct ConversationView {
    jid: Jid,
    /// What `rows` were built from.
    rev: ConversationRevision,
    rows: Rc<Vec<MessageRow>>,
    list: ListState,
}

/// Everything the chat list rows are built from.
#[derive(PartialEq)]
struct ChatListKey {
    store: u64,
    filter: Filter,
    query: String,
    selected: Option<Jid>,
}

struct ChatRow {
    jid: Jid,
    name: SharedString,
    preview: SharedString,
    time: SharedString,
    unread: usize,
    /// An unread message mentions us.
    mentioned: bool,
    /// Live composing label, when someone is typing in this chat.
    typing: Option<SharedString>,
    last_delivery: Option<Delivery>,
    last_media: Option<MediaKind>,
    initials: SharedString,
    color: Rgba,
    avatar: Option<PathBuf>,
}

impl ChatRow {
    fn new(chat: &Chat, store: &Store) -> Self {
        let last = chat.messages.last();
        let preview = match last {
            Some(m) if m.deleted => {
                if m.from_me { "You deleted this message".into() } else { "This message was deleted".into() }
            }
            Some(m) => {
                let line = first_line(&plain_mentions(&m.text, &m.mentions, store));
                if chat.is_group() && !m.from_me {
                    match &m.sender_jid {
                        Some(jid) => {
                            let sender = store.sender_name(jid, m.sender_name.as_deref());
                            format!("{}: {}", sender.name, line)
                        }
                        None => line,
                    }
                } else {
                    line
                }
            }
            None => String::new(),
        };
        Self {
            jid: chat.jid.clone(),
            name: chat.display_name().into(),
            preview: preview.into(),
            time: last.map(|m| format::list_time(m.timestamp)).unwrap_or_default().into(),
            unread: chat.unread,
            mentioned: store.has_unread_mention(chat),
            typing: store.typing_label(chat).map(SharedString::from),
            last_delivery: last.filter(|m| m.from_me).map(|m| m.delivery),
            last_media: last.and_then(|m| m.media.as_ref()).map(|m| m.kind),
            initials: chat.initials().into(),
            color: chat_color(chat),
            avatar: chat.avatar.clone(),
        }
    }
}

// Nearly every row is a `Bubble`, so boxing it would only add an allocation
// per row without saving memory.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, PartialEq)]
enum MessageRow {
    Date(SharedString),
    Bubble {
        id: MessageId,
        text: SharedString,
        time: SharedString,
        from_me: bool,
        delivery: Delivery,
        /// Shown above the first bubble of a run in group chats.
        sender: Option<SenderLabel>,
        quote: Option<QuoteRow>,
        reactions: Vec<ReactionChip>,
        /// URL byte ranges in `text` (or the caption, for media).
        links: Vec<std::ops::Range<usize>>,
        /// Mention spans in `text` (or the caption, for media).
        mentions: Vec<text::MentionSpan>,
        preview: Option<PreviewRow>,
        deleted: bool,
        edited: bool,
        /// Ours and recent enough (WhatsApp allows ~2.5 days) to delete for everyone.
        can_revoke: bool,
        first_in_group: bool,
        /// Last of a run from the same sender: rounds the bubble's bottom corner.
        last_in_group: bool,
        media: Option<MediaRow>,
    },
}

#[derive(Clone, PartialEq)]
struct QuoteRow {
    id: MessageId,
    name: SharedString,
    color: Rgba,
    text: SharedString,
}

#[derive(Clone, PartialEq)]
struct ReactionChip {
    emoji: SharedString,
    count: usize,
    mine: bool,
    /// Who reacted, for the tooltip.
    who: Vec<String>,
}

/// The quoted-message card: coloured bar, author, first line of the text.
fn quote_block(name: SharedString, color: Rgba, text: SharedString, on_accent: bool) -> gpui::Div {
    let (bg, bar, name_color, text_color) = if on_accent {
        (rgba(0xffffff_26), rgb(0xffffff), rgb(0xffffff), rgba(0xffffff_cc))
    } else {
        (theme::overlay_soft(), color, color, theme::text_secondary())
    };
    div()
        .flex()
        .rounded(px(10.))
        .overflow_hidden()
        .bg(bg)
        .child(div().w(px(4.)).flex_none().bg(bar))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .px_2()
                .py_1()
                .child(div().text_xs().font_weight(FontWeight::MEDIUM).text_color(name_color).child(name))
                .child(div().text_xs().text_color(text_color).line_clamp(2).child(text)),
        )
}

#[derive(Clone, PartialEq)]
struct SenderLabel {
    name: SharedString,
    phone: Option<SharedString>,
    color: Rgba,
    /// Shown beside the first bubble of their run.
    initials: SharedString,
    avatar: Option<PathBuf>,
}

/// Each group member keeps one colour, like on the phone.
/// A stable colour per group member.
fn sender_color(key: &Jid) -> Rgba {
    palette_color(key.as_str())
}

/// Senders we can't identify all share one colour.
fn unknown_sender_color() -> Rgba {
    palette_color("")
}

fn palette_color(key: &str) -> Rgba {
    const PALETTE: [u32; 12] = [
        0x1f7aec, 0xc2410c, 0x7c3aed, 0x0f766e, 0xbe185d, 0xa16207, 0x15803d, 0x4338ca,
        0xb91c1c, 0x0369a1, 0x9333ea, 0x047857,
    ];
    let hash = key.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    rgb(PALETTE[hash as usize % PALETTE.len()])
}

/// Display-ready media: sizes worked out, labels formatted.
#[derive(Clone, PartialEq)]
struct MediaRow {
    kind: MediaKind,
    /// Best image to show right now: the full file if downloaded, else the
    /// embedded thumbnail.
    preview: Option<PathBuf>,
    /// The downloaded video of a GIF, for playing it inline.
    gif_file: Option<PathBuf>,
    downloaded: bool,
    downloading: bool,
    unavailable: bool,
    /// Box size for visual media, fixed up front so rows don't jump as images load.
    width: f32,
    height: f32,
    duration: Option<SharedString>,
    title: Option<SharedString>,
    detail: Option<SharedString>,
    /// Caption shown under visual media (the bubble text otherwise).
    caption: Option<SharedString>,
    /// Voice notes and audio: bar heights (0..=1) for the waveform.
    waveform: Vec<f32>,
}

impl MediaRow {
    fn new(media: &Media, downloading: bool) -> Self {
        let downloaded = media.file.as_ref().is_some_and(|p| p.exists());
        let is_video = matches!(media.kind, MediaKind::Video | MediaKind::Gif);
        let preview = if downloaded && !is_video { media.file.clone() } else { media.thumbnail.clone() };
        let (width, height) = match media.kind {
            MediaKind::Sticker => (150., 150.),
            MediaKind::Image | MediaKind::Video | MediaKind::Gif => {
                fit(media.width.unwrap_or(0), media.height.unwrap_or(0), 300., 340.)
            }
            MediaKind::Location => (260., 150.),
            _ => (0., 0.),
        };
        let ext = media
            .file_name
            .as_deref()
            .and_then(|n| n.rsplit_once('.').map(|(_, e)| e.to_uppercase()))
            .filter(|e| e.len() <= 5);
        let detail = match media.kind {
            MediaKind::Document => Some(
                [ext.clone(), media.file_length.map(format_size)]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" · "),
            ),
            MediaKind::Location => match (media.latitude, media.longitude) {
                (Some(lat), Some(lon)) => Some(format!("{lat:.4}, {lon:.4}")),
                _ => None,
            },
            _ => None,
        };
        Self {
            kind: media.kind,
            preview,
            gif_file: media.file.clone().filter(|_| downloaded && media.kind == MediaKind::Gif),
            downloaded,
            downloading,
            unavailable: media.unavailable,
            width,
            height,
            duration: media.seconds.map(|s| format_duration(s).into()),
            title: media.file_name.clone().map(Into::into),
            detail: detail.filter(|d| !d.is_empty()).map(Into::into),
            caption: caption_worth_showing(media).map(Into::into),
            waveform: if matches!(media.kind, MediaKind::Voice | MediaKind::Audio) { waveform_bars(media) } else { Vec::new() },
        }
    }

    fn is_visual(&self) -> bool {
        matches!(self.kind, MediaKind::Image | MediaKind::Video | MediaKind::Gif)
    }
}

/// Scales `w`×`h` to fit within `max_w`×`max_h`, keeping the aspect ratio.
fn fit(w: u32, h: u32, max_w: f32, max_h: f32) -> (f32, f32) {
    if w == 0 || h == 0 {
        return (max_w, max_w * 0.66);
    }
    let (w, h) = (w as f32, h as f32);
    let scale = (max_w / w).min(max_h / h);
    let (w, h) = (w * scale, h * scale);
    // Very tall or wide images still get a usable box.
    (w.max(140.), h.max(100.))
}

fn format_size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{} kB", b / (1 << 10)),
        b => format!("{b} B"),
    }
}

fn format_duration(seconds: u32) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn message_rows(chat: &Chat, downloading: &HashSet<(Jid, MessageId)>, store: &Store) -> Vec<MessageRow> {
    if chat.messages.is_empty() {
        return vec![MessageRow::Date("No messages here yet".into())];
    }
    let is_group = chat.is_group();
    let mut rows = Vec::with_capacity(chat.messages.len() + 16);
    for (i, m) in chat.messages.iter().enumerate() {
        let prev = i.checked_sub(1).map(|p| &chat.messages[p]);
        let new_day = prev.is_none_or(|p| !format::same_day(p.timestamp, m.timestamp));
        if new_day {
            rows.push(MessageRow::Date(format::day_label(m.timestamp).into()));
        }
        let first_in_group =
            new_day || prev.is_none_or(|p| p.from_me != m.from_me || p.sender_jid != m.sender_jid);
        let next = chat.messages.get(i + 1);
        let last_in_group = next.is_none_or(|n| {
            n.from_me != m.from_me || n.sender_jid != m.sender_jid || !format::same_day(n.timestamp, m.timestamp)
        });
        let sender = (is_group && !m.from_me && first_in_group)
            .then(|| {
                let (name, phone, key) = match &m.sender_jid {
                    Some(jid) => {
                        let sender = store.sender_name(jid, m.sender_name.as_deref());
                        (sender.name, sender.phone, Some(sender.key))
                    }
                    None => (m.sender_name.clone().unwrap_or_else(|| "Unknown member".into()), None, None),
                };
                SenderLabel {
                    color: key.as_ref().map_or_else(unknown_sender_color, sender_color),
                    initials: name_initials(&name).into(),
                    // Members we also have a 1:1 chat with have a cached picture.
                    avatar: key.as_ref().and_then(|key| store.get(key)).and_then(|c| c.avatar.clone()),
                    name: name.into(),
                    phone: phone.map(Into::into),
                }
            });
        let (media, rendered_text, links, mentions) = match &m.media {
            Some(media) => {
                let mut row = MediaRow::new(media, downloading.contains(&(chat.jid.clone(), m.id.clone())));
                let (links, mentions) = match row.caption.take() {
                    Some(raw) => {
                        let (rendered, spans) = if m.mentions.is_empty() {
                            (raw.to_string(), Vec::new())
                        } else {
                            text::render_mentions(&raw, &m.mentions, |j| store.mention_name(j))
                        };
                        let links = text::find_links(&rendered);
                        row.caption = Some(rendered.into());
                        (links, spans)
                    }
                    None => (Vec::new(), Vec::new()),
                };
                (Some(row), m.text.clone(), links, mentions)
            }
            None => {
                let (rendered, spans) = if m.mentions.is_empty() {
                    (m.text.clone(), Vec::new())
                } else {
                    text::render_mentions(&m.text, &m.mentions, |j| store.mention_name(j))
                };
                let links = text::find_links(&rendered);
                (None, rendered, links, spans)
            }
        };
        let quote = m.quote.as_ref().map(|q| {
            let (name, color) = match &q.sender_jid {
                Some(jid) if !store.is_me(jid) => {
                    let s = store.sender_name(jid, None);
                    let name = if is_group { s.name } else { chat.display_name() };
                    (name, sender_color(&s.key))
                }
                _ => ("You".to_string(), theme::accent_dark()),
            };
            let quoted_text = chat
                .messages
                .iter()
                .rev()
                .find(|orig| orig.id == q.id)
                .map(|orig| plain_mentions(&q.text, &orig.mentions, store))
                .unwrap_or_else(|| q.text.clone());
            QuoteRow { id: q.id.clone(), name: name.into(), color, text: quoted_text.into() }
        });
        let mut reactions: Vec<ReactionChip> = Vec::new();
        for r in &m.reactions {
            let who = match &r.sender {
                Reactor::Me => "You".to_string(),
                Reactor::Member(jid) if is_group => store.sender_name(jid, None).name,
                Reactor::Member(_) => chat.display_name(),
            };
            match reactions.iter_mut().find(|c| c.emoji.as_ref() == r.emoji) {
                Some(chip) => {
                    chip.count += 1;
                    chip.who.push(who);
                }
                None => reactions.push(ReactionChip { emoji: r.emoji.clone().into(), count: 1, mine: false, who: vec![who] }),
            }
            if r.sender == Reactor::Me
                && let Some(chip) = reactions.iter_mut().find(|c| c.emoji.as_ref() == r.emoji)
            {
                chip.mine = true;
            }
        }
        rows.push(MessageRow::Bubble {
            id: m.id.clone(),
            text: rendered_text.into(),
            time: format::bubble_time(m.timestamp).into(),
            from_me: m.from_me,
            delivery: m.delivery,
            sender,
            first_in_group,
            last_in_group,
            media,
            quote,
            reactions,
            links,
            mentions,
            deleted: m.deleted,
            edited: m.edited,
            can_revoke: m.from_me && storage::now() - m.timestamp < 60 * 60 * 60,
            preview: m.link.as_ref().map(PreviewRow::new),
        });
    }
    rows
}

/// Size of a group member's picture beside their messages.
const SENDER_AVATAR: f32 = 28.;

fn message_row(
    row: &MessageRow,
    chat: &Jid,
    view: &WeakEntity<Celer>,
    picker: Option<&Picker>,
    quick: &[SharedString],
    players: &RowPlayers,
    window: &mut Window,
) -> AnyElement {
    let el = message_row_inner(row, chat, view, picker, quick, players, window);
    // Group senders get their picture in the 64px gutter, level with their
    // name, so bubbles keep the same alignment as everywhere else.
    match row {
        MessageRow::Bubble { from_me: false, sender: Some(sender), .. } => div()
            .relative()
            .child(el)
            .child(
                div()
                    .absolute()
                    .top(px(16.))
                    .left(px(64. - 8. - SENDER_AVATAR))
                    .child(avatar_from(
                        sender.initials.clone(),
                        sender.color,
                        sender.avatar.clone(),
                        SENDER_AVATAR,
                    )),
            )
            .into_any_element(),
        _ => el,
    }
}

/// Up to two initials for a sender label like "Ana Lima", "~ Ana" or "+1 555…".
fn name_initials(name: &str) -> String {
    let name = name.trim_start_matches('~').trim();
    if name.starts_with('+') {
        return "#".into();
    }
    let initials: String = name
        .split_whitespace()
        .filter_map(|w| w.chars().find(|c| c.is_alphanumeric()))
        .take(2)
        .collect::<String>()
        .to_uppercase();
    if !initials.is_empty() {
        return initials;
    }
    // Emoji-only (or empty) names: show the first symbol rather than a blank circle.
    name.chars().next().map(String::from).unwrap_or_else(|| "#".into())
}

fn message_row_inner(
    row: &MessageRow,
    chat: &Jid,
    view: &WeakEntity<Celer>,
    picker: Option<&Picker>,
    quick: &[SharedString],
    players: &RowPlayers,
    window: &mut Window,
) -> AnyElement {
    let content: AnyElement = match row {
        MessageRow::Date(label) => date_chip(label).into_any_element(),
        MessageRow::Bubble {
            id,
            text,
            time,
            from_me,
            delivery,
            sender,
            first_in_group,
            last_in_group,
            media,
            quote,
            reactions,
            links,
            mentions,
            preview,
            deleted,
            edited,
            can_revoke,
        } => {
            let from_me = *from_me;
            let (first, last) = (*first_in_group, *last_in_group);
            if *deleted {
                let label = if from_me { "You deleted this message" } else { "This message was deleted" };
                return div()
                    .px(px(64.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .when(from_me, |el| el.items_end())
                            .pt(if first { px(16.) } else { px(4.) })
                            .when_some(sender.clone().filter(|_| !from_me), |el, s| {
                                el.child(sender_label(s).px(px(6.)).pb(px(4.)))
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .px(px(12.))
                                    .py(px(8.))
                                    .rounded(px(18.))
                                    .border_1()
                                    .border_color(theme::divider())
                                    .bg(theme::date_chip())
                                    .text_sm()
                                    .italic()
                                    .text_color(theme::text_secondary())
                                    .child(icon(Icon::Ban, px(14.)).text_color(theme::text_secondary()))
                                    .child(label)
                                    .child(bubble_meta(time, false, false, *delivery, false).ml(px(4.))),
                            ),
                    )
                    .into_any_element();
            }
            let fg = if from_me { rgb(0xffffff) } else { theme::text_primary() };
            let activate = {
                let (view, chat, id) = (view.clone(), chat.clone(), id.clone());
                move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                    let _ = view.update(cx, |this, cx| this.activate_media(&chat, &id, window, cx));
                }
            };
            // Runs hug: the corners facing a neighbour from the same sender
            // are squared off; outer corners stay round.
            let shape = |el: gpui::Div| {
                let (round, tight) = (px(18.), px(5.));
                let top_inner = if first { round } else { tight };
                let bottom_inner = if last { round } else { tight };
                if from_me {
                    el.rounded_tl(round).rounded_bl(round).rounded_tr(top_inner).rounded_br(bottom_inner)
                } else {
                    el.rounded_tr(round).rounded_br(round).rounded_tl(top_inner).rounded_bl(bottom_inner)
                }
            };
            let quote_el = quote.clone().map(|q| {
                let (view, qid) = (view.clone(), q.id.clone());
                div()
                    .id(SharedString::from(format!("quote-{id}")))
                    .cursor_pointer()
                    .mb_1()
                    .child(quote_block(q.name, q.color, q.text, from_me))
                    .on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| this.jump_to_message(&qid, cx));
                    })
            });

            // Voice notes without a caption carry the time in their own card row.
            let voice_inline_meta = media
                .as_ref()
                .is_some_and(|m| matches!(m.kind, MediaKind::Voice | MediaKind::Audio) && m.caption.is_none());
            let bubble: AnyElement = match media {
                // Stickers float on the wallpaper, no bubble.
                Some(m) if m.kind == MediaKind::Sticker => div()
                    .id(SharedString::from(format!("m-{id}")))
                    .relative()
                    .cursor_pointer()
                    .on_click(activate)
                    .children(quote_el)
                    .child(media_image(m, id, 150., 150., false))
                    .child(div().absolute().bottom(px(4.)).right(px(4.)).child(bubble_meta(time, *edited, from_me, *delivery, true)))
                    .into_any_element(),
                Some(m) if m.is_visual() || m.kind == MediaKind::Location => {
                    let from_caption = m.caption.is_some();
                    let caption = m.caption.clone().or_else(|| {
                        (m.kind == MediaKind::Location).then(|| m.title.clone()).flatten()
                    });
                    let has_caption = caption.is_some();
                    shape(div())
                        .flex()
                        .flex_col()
                        .p(px(4.))
                        .bg(bubble_bg(from_me))
                        .children(quote_el.map(|q| q.mx_1().mt_1()))
                        .child(
                            div()
                                .id(SharedString::from(format!("m-{id}")))
                                .relative()
                                .rounded(px(14.))
                                .overflow_hidden()
                                .cursor_pointer()
                                .on_click(activate)
                                .child(
                                    match m.gif_file.as_ref().and_then(|f| gif_frame(&players.gifs, chat, id, f, window)) {
                                        Some(frame) => div()
                                            .w(px(m.width))
                                            .h(px(m.height))
                                            .rounded_md()
                                            .overflow_hidden()
                                            .child(
                                                gpui::surface(gpui::SurfaceSource::Surface(frame.into()))
                                                    .size_full()
                                                    .object_fit(ObjectFit::Cover),
                                            )
                                            .into_any_element(),
                                        None => div()
                                            .child(media_image(m, id, m.width, m.height, true))
                                            .child(media_overlay(m))
                                            .into_any_element(),
                                    },
                                )
                                .when(!has_caption, |el| {
                                    el.child(
                                        div()
                                            .absolute()
                                            .bottom(px(6.))
                                            .right(px(6.))
                                            .child(bubble_meta(time, *edited, from_me, *delivery, true)),
                                    )
                                }),
                        )
                        .when_some(caption, |el, caption| {
                            let body = if from_caption {
                                rich_text(id, &caption, links, mentions, from_me, view.clone())
                            } else {
                                rich_text(id, &caption, &text::find_links(&caption), &[], from_me, view.clone())
                            };
                            el.child(
                                div()
                                    .w(px(m.width))
                                    .px(px(9.))
                                    .pt_1()
                                    .pb(px(4.))
                                    .flex()
                                    .flex_wrap()
                                    .items_end()
                                    .gap_x(px(8.))
                                    .child(div().min_w_0().text_sm().text_color(fg).child(body))
                                    .child(bubble_meta(time, *edited, from_me, *delivery, false).ml_auto()),
                            )
                        })
                        .into_any_element()
                }
                Some(m) => shape(div())
                    .flex()
                    .flex_col()
                    .p(px(8.))
                    .bg(bubble_bg(from_me))
                    .children(quote_el)
                    .child(
                        div()
                            .id(SharedString::from(format!("m-{id}")))
                            .cursor_pointer()
                            .on_click(activate)
                            .child(media_card(
                                m,
                                from_me,
                                {
                                    // This message's player, if it's the one loaded.
                                    let voice = &players.voice;
                                    let active = voice.borrow().as_ref().is_some_and(|v| v.chat == *chat && v.id == *id);
                                    active.then(|| (voice.clone(), players.voice_speed.clone()))
                                },
                                voice_inline_meta.then(|| CardMeta { time: time.clone(), edited: *edited, delivery: *delivery }),
                            )),
                    )
                    .when_some(m.caption.clone(), |el, caption| {
                        el.child(
                            div()
                                .px(px(7.))
                                .pt_1()
                                .text_sm()
                                .text_color(fg)
                                .child(rich_text(id, &caption, links, mentions, from_me, view.clone())),
                        )
                    })
                    .when(!voice_inline_meta, |el| {
                        el.child(
                            div()
                                .flex()
                                .justify_end()
                                .px(px(7.))
                                .pt(px(3.))
                                .child(bubble_meta(time, *edited, from_me, *delivery, false)),
                        )
                    })
                    .into_any_element(),
                None => shape(div())
                    .flex()
                    .flex_col()
                    .px(px(12.))
                    .py(px(8.))
                    .bg(bubble_bg(from_me))
                    .children(quote_el.map(|q| q.mx(px(-4.)).mt(px(-4.))))
                    .when_some(preview.as_ref(), |el, p| el.child(preview_card(id, p, from_me)))
                    // Short text and the time share a line; long text pushes
                    // the time onto its own line, still at the right.
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_end()
                            .gap_x(px(8.))
                            .child(
                                div()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(fg)
                                    .child(rich_text(id, text, links, mentions, from_me, view.clone())),
                            )
                            .child(bubble_meta(time, *edited, from_me, *delivery, false).ml_auto().mb(px(-3.))),
                    )
                    .into_any_element(),
            };

            let group = SharedString::from(format!("row-{id}"));
            let call = {
                let (view, chat, id) = (view.clone(), chat.clone(), id.clone());
                move |f: fn(&mut Celer, &Jid, &MessageId, &mut Window, &mut Context<Celer>)| {
                    let (view, chat, id) = (view.clone(), chat.clone(), id.clone());
                    move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                        let _ = view.update(cx, |this, cx| f(this, &chat, &id, window, cx));
                    }
                }
            };
            let react = {
                let (view, chat, id) = (view.clone(), chat.clone(), id.clone());
                move |emoji: SharedString| {
                    let (view, chat, id) = (view.clone(), chat.clone(), id.clone());
                    move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                        let _ = view.update(cx, |this, cx| this.react(&chat, &id, &emoji, cx));
                    }
                }
            };

            // On hover: quiet react / reply / delete buttons. The emoji bar
            // only appears after clicking react.
            let picker_mode = picker.filter(|p| &p.id == id).map(|p| p.mode);
            let quiet_button = |key: &str, glyph: Icon| {
                div()
                    .id(SharedString::from(format!("{key}-{id}")))
                    .p(px(5.))
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::overlay_hover()))
                    .child(icon(glyph, px(16.)).text_color(theme::text_secondary()))
            };
            let toolbar = if picker_mode == Some(PickerMode::Delete) {
                let view_out = view.clone();
                let choice = |key: &'static str, label: &'static str, danger: bool, everyone: Option<bool>| {
                    let (view, chat, id) = (view.clone(), chat.clone(), id.clone());
                    div()
                        .id(SharedString::from(format!("{key}-{id}")))
                        .px_2()
                        .py(px(3.))
                        .rounded_md()
                        .text_xs()
                        .cursor_pointer()
                        .text_color(if danger { theme::danger() } else { theme::text_secondary() })
                        .hover(|s| s.bg(theme::overlay_hover()))
                        .child(label)
                        .on_click(move |_, _, cx| {
                            let _ = view.update(cx, |this, cx| match everyone {
                                Some(everyone) => this.delete_message(&chat, &id, everyone, cx),
                                None => this.close_reaction_picker(cx),
                            });
                        })
                };
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .px_1()
                    .py(px(2.))
                    .rounded_lg()
                    .bg(theme::surface())
                    .shadow_md()
                    .on_mouse_down_out(move |_, _, cx| {
                        let _ = view_out.update(cx, |this, cx| this.close_reaction_picker(cx));
                    })
                    .child(choice("del-me", "Delete for me", true, Some(false)))
                    .when(*can_revoke, |el| el.child(choice("del-all", "Delete for everyone", true, Some(true))))
                    .child(choice("del-cancel", "Cancel", false, None))
            } else if let Some(mode) = picker_mode {
                let close_on_click_out = {
                    let view = view.clone();
                    move |_: &gpui::MouseDownEvent, _: &mut Window, cx: &mut App| {
                        let _ = view.update(cx, |this, cx| this.close_reaction_picker(cx));
                    }
                };
                let set_mode = |mode: PickerMode| {
                    let view = view.clone();
                    move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                        let _ = view.update(cx, |this, cx| this.set_picker_mode(mode, cx));
                    }
                };
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.))
                    .px(px(6.))
                    .py(px(3.))
                    .rounded_full()
                    .bg(theme::surface())
                    .shadow_md()
                    .when(mode == PickerMode::Quick, |el| el.on_mouse_down_out(close_on_click_out.clone()))
                    .children(quick.iter().map(|emoji| {
                        div()
                            .id(SharedString::from(format!("q-{id}-{emoji}")))
                            .px(px(4.))
                            .py(px(1.))
                            .rounded_full()
                            .cursor_pointer()
                            .text_size(px(18.))
                            .hover(|s| s.bg(theme::search_bg()))
                            .child(emoji.clone())
                            .on_click(react(emoji.clone()))
                    }))
                    .child(
                        div()
                            .id(SharedString::from(format!("more-{id}")))
                            .tooltip(tip(if mode == PickerMode::Quick { "More emoji" } else { "Fewer emoji" }))
                            .p(px(5.))
                            .rounded_full()
                            .cursor_pointer()
                            .bg(theme::search_bg())
                            .hover(|s| s.bg(theme::divider()))
                            .child(icon(Icon::Plus, px(16.)).text_color(theme::text_secondary()))
                            .on_click(set_mode(if mode == PickerMode::Quick { PickerMode::All } else { PickerMode::Quick })),
                    )
            } else {
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .opacity(0.)
                    .group_hover(group.clone(), |s| s.opacity(1.))
                    .child(
                        quiet_button("react", Icon::Smile)
                            .tooltip(tip("React"))
                            .on_click(call(|this, chat, id, window, cx| this.toggle_reaction_picker(chat, id, window, cx))),
                    )
                    .child(
                        quiet_button("reply", Icon::Reply)
                            .tooltip(tip("Reply"))
                            .on_click(call(|this, chat, id, window, cx| this.start_reply(chat, id, window, cx))),
                    )
                    .child(
                        quiet_button("delete", Icon::Trash)
                            .tooltip(tip("Delete"))
                            .on_click(call(|this, chat, id, window, cx| this.ask_delete(chat, id, window, cx))),
                    )
            };

            let chips = (!reactions.is_empty()).then(|| {
                div()
                    .flex()
                    .gap_1()
                    .mt(px(4.))
                    .px_2()
                    .when(from_me, |el| el.justify_end())
                    .children(reactions.iter().map(|chip| {
                        div()
                            .id(SharedString::from(format!("chip-{id}-{}", chip.emoji)))
                            .tooltip(tip(chip.who.join(", ")))
                            .flex()
                            .items_center()
                            .gap_1()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded_full()
                            .border_1()
                            .border_color(if chip.mine { theme::accent() } else { theme::divider() })
                            .bg(if chip.mine { theme::accent_soft() } else { theme::surface() })
                            .cursor_pointer()
                            .text_sm()
                            .child(chip.emoji.clone())
                            .when(chip.count > 1, |el| {
                                el.child(div().text_xs().text_color(theme::text_secondary()).child(chip.count.to_string()))
                            })
                            .on_click(react(chip.emoji.clone()))
                    }))
            });

            let line = {
                let bubble = div().min_w_0().max_w(relative(0.65)).child(bubble);
                let row = div()
                    .group(group.clone())
                    .flex()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .when(from_me, |el| el.justify_end());
                // The toolbar sits on the inner side: left of ours, right of theirs.
                if from_me { row.child(toolbar).child(bubble) } else { row.child(bubble).child(toolbar) }
            };

            div()
                .flex()
                .flex_col()
                .when(from_me, |el| el.items_end())
                .pt(if first { px(16.) } else { px(4.) })
                .when_some(sender.clone(), |el, sender| el.child(sender_label(sender).px(px(6.)).pb(px(4.))))
                .child(line)
                .children(chips)
                .into_any_element()
        }
    };
    // Rows carry their own spacing: list items can't share a flex gap.
    div().px(px(64.)).child(content).into_any_element()
}

/// "typing…" (or "Ana typing…" in groups) as an incoming bubble under the
/// last message, lined up with the message rows.
fn typing_bubble(label: String) -> AnyElement {
    // A flex row, so the bubble hugs its text instead of stretching.
    // Same top spacing as a message from a new sender (16px).
    div()
        .flex()
        .flex_none()
        .px(px(64.))
        .pt(px(16.))
        .pb(px(8.))
        .child(
            div()
                .min_w_0()
                .max_w(relative(0.65))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(18.))
                .bg(bubble_bg(false))
                .text_sm()
                .italic()
                .text_color(theme::text_secondary())
                .child(label),
        )
        .into_any_element()
}

fn bubble_bg(from_me: bool) -> Rgba {
    if from_me { theme::accent() } else { theme::bubble_in() }
}

fn sender_label(sender: SenderLabel) -> gpui::Div {
    div()
        .flex()
        .items_baseline()
        .gap_3()
        .text_xs()
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .text_color(sender.color)
                .child(sender.name),
        )
        .when_some(sender.phone, |el, phone| {
            el.child(div().flex_none().text_color(theme::text_secondary()).child(phone))
        })
}

/// The picture part of an image, video, GIF, sticker or location bubble.
fn media_image(m: &MediaRow, id: &MessageId, width: f32, height: f32, rounded: bool) -> AnyElement {
    let placeholder_icon = match m.kind {
        MediaKind::Video | MediaKind::Gif => Icon::Video,
        MediaKind::Sticker => Icon::Sticker,
        MediaKind::Location => Icon::MapPin,
        _ => Icon::Image,
    };
    let placeholder = move || {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::overlay_soft())
            .child(icon(placeholder_icon, px(28.)).text_color(theme::text_secondary()))
            .into_any_element()
    };
    let frame = div()
        .w(px(width))
        .h(px(height))
        .flex_none()
        .overflow_hidden()
        .when(rounded, |el| el.rounded_md());
    match &m.preview {
        Some(path) => frame
            .child(
                img(path.clone())
                    .size_full()
                    .object_fit(if m.kind == MediaKind::Sticker { ObjectFit::Contain } else { ObjectFit::Cover })
                    .with_fallback(placeholder)
                    .with_loading(placeholder)
                    // An id gives the image per-frame state, which is what
                    // lets GPUI animate animated stickers (WebP) and GIFs.
                    .id(SharedString::from(format!("img-{id}"))),
            )
            .into_any_element(),
        None => frame.child(placeholder()).into_any_element(),
    }
}

/// Play button / spinner / "unavailable" badge over visual media.
fn media_overlay(m: &MediaRow) -> impl IntoElement {
    let centre = |content: AnyElement| {
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .child(content)
    };
    let round = |child: gpui::Svg| {
        div()
            .size(px(48.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x0000_0080))
            .child(child.text_color(rgb(0xffffff)))
            .into_any_element()
    };
    let mut layer = div().absolute().inset_0();
    if m.unavailable {
        layer = layer.child(centre(
            div()
                .px_3()
                .py_1()
                .rounded_full()
                .bg(rgba(0x0000_0099))
                .text_xs()
                .text_color(rgb(0xffffff))
                .child("Media no longer available")
                .into_any_element(),
        ));
    } else if m.downloading {
        layer = layer.child(centre(round(icon(Icon::Loader, px(22.)))));
    } else if matches!(m.kind, MediaKind::Video | MediaKind::Gif) {
        layer = layer.child(centre(round(icon(Icon::Play, px(22.)))));
    } else if !m.downloaded && m.kind == MediaKind::Image {
        layer = layer.child(centre(round(icon(Icon::Download, px(22.)))));
    }
    if let Some(duration) = m.duration.clone().filter(|_| m.kind == MediaKind::Video) {
        layer = layer.child(
            div()
                .absolute()
                .bottom(px(6.))
                .left(px(6.))
                .flex()
                .items_center()
                .gap_1()
                .px(px(6.))
                .py(px(1.))
                .rounded_full()
                .bg(rgba(0x0000_0080))
                .text_size(px(11.))
                .text_color(rgb(0xffffff))
                .child(icon(Icon::Video, px(12.)).text_color(rgb(0xffffff)))
                .child(duration),
        );
    }
    layer
}

/// The active voice player and the session-wide speed cell.
type VoiceControls = (Rc<RefCell<Option<VoicePlaying>>>, Rc<Cell<f32>>);

/// Voice notes, audio files and documents: an icon, a title and a status.
/// `voice`: this message's audio player and the session speed, when it's the
/// one loaded; the card then shows play/pause, a seekable bar, speed and time.
/// The bubble's time / ticks, drawn inside voice cards (other media show
/// them on their own row).
#[derive(Clone)]
struct CardMeta {
    time: SharedString,
    edited: bool,
    delivery: Delivery,
}

fn media_card(m: &MediaRow, on_accent: bool, voice: Option<VoiceControls>, meta: Option<CardMeta>) -> AnyElement {
    use gpui::AnimationExt;
    let Some((voice, speed)) = voice else { return media_card_at(m, on_accent, None, meta) };
    let m = m.clone();
    // Re-render the card from the player's state a few times a second.
    div()
        .with_animation("voice-card", gpui::Animation::new(std::time::Duration::from_secs(1)).repeat().with_max_fps(15.), move |el, _| {
            let state = voice.borrow().as_ref().map(|v| {
                let (at, total) = v.player.position();
                VoiceState {
                    playing: v.player.is_playing(),
                    progress: v.player.progress(),
                    at,
                    total,
                    speed: speed.get(),
                    player: voice.clone(),
                    voice_speed: speed.clone(),
                }
            });
            el.child(media_card_at(&m, on_accent, state, meta.clone()))
        })
        .into_any_element()
}

/// Where an inline voice note is.
#[derive(Clone)]
struct VoiceState {
    playing: bool,
    progress: f32,
    at: f64,
    total: f64,
    speed: f32,
    player: Rc<RefCell<Option<VoicePlaying>>>,
    voice_speed: Rc<Cell<f32>>,
}

fn clock(secs: f64) -> String {
    let s = secs.max(0.).round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn media_card_at(m: &MediaRow, on_accent: bool, voice: Option<VoiceState>, meta: Option<CardMeta>) -> AnyElement {
    if matches!(m.kind, MediaKind::Voice | MediaKind::Audio) {
        return voice_card(m, on_accent, voice, meta);
    }
    // Inside our own (green) bubbles everything goes light.
    let (title_color, detail_color, edge) = if on_accent {
        (rgb(0xffffff), rgba(0xffffff_cc), rgba(0xffffff_66))
    } else {
        (theme::text_primary(), theme::text_secondary(), theme::divider())
    };
    let (chip_fg, chip_bg) = if on_accent {
        (rgb(0xffffff), rgba(0xffffff_33))
    } else {
        (theme::text_primary(), theme::divider())
    };
    let fill = if on_accent { rgb(0xffffff) } else { theme::accent() };
    let (lead, title, detail): (Icon, SharedString, Option<SharedString>) = match m.kind {
        MediaKind::Voice => (Icon::Mic, "Voice message".into(), m.duration.clone()),
        MediaKind::Audio => (Icon::Play, m.title.clone().unwrap_or("Audio".into()), m.duration.clone()),
        _ => (Icon::File, m.title.clone().unwrap_or("Document".into()), m.detail.clone()),
    };
    let action = if let Some(v) = voice.as_ref() {
        Some(if v.playing { Icon::Pause } else { Icon::Play })
    } else if m.unavailable {
        Some(Icon::Alert)
    } else if m.downloading {
        Some(Icon::Loader)
    } else if !m.downloaded {
        Some(Icon::Download)
    } else if matches!(m.kind, MediaKind::Voice | MediaKind::Audio) {
        Some(Icon::Play)
    } else {
        None
    };

    div()
        .flex()
        .items_center()
        .gap_3()
        .w(px(280.))
        // No box of its own: the icon, name and button sit straight in the
        // message bubble (one bubble, not a card inside a bubble).
        .px(px(4.))
        .py(px(2.))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(40.))
                .rounded(px(10.))
                .bg(if on_accent {
                    rgba(0xffffff_33)
                } else if matches!(m.kind, MediaKind::Voice | MediaKind::Audio) {
                    theme::accent()
                } else {
                    rgb(0x8696a0)
                })
                .child(icon(lead, px(20.)).text_color(rgb(0xffffff))),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().truncate().text_sm().text_color(title_color).child(title))
                .when_some(voice.clone(), |el, v| {
                    let player = v.player.clone();
                    el.child(
                        seek::seek_bar("voice-seek", v.progress, edge, fill, 3., move |fraction, _, _| {
                            if let Some(playing) = player.borrow().as_ref() {
                                playing.player.seek(fraction);
                            }
                        }),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(detail_color)
                                .child(match voice.as_ref() {
                                    Some(v) => SharedString::from(format!("{} / {}", clock(v.at), clock(v.total))),
                                    None if m.unavailable => SharedString::from("No longer available"),
                                    None => detail.unwrap_or_default(),
                                }),
                        )
                        .when_some(voice, |el, v| {
                            let player = v.player.clone();
                            let voice_speed = v.voice_speed.clone();
                            el.child(seek::speed_chip("voice-speed", v.speed, chip_fg, chip_bg, move |_, _| {
                                let next = seek::next_speed(voice_speed.get());
                                voice_speed.set(next);
                                if let Some(playing) = player.borrow().as_ref() {
                                    playing.player.set_speed(next);
                                }
                            }))
                        }),
                ),
        )
        .when_some(action, |el, action| {
            el.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(32.))
                    .rounded_full()
                    .border_1()
                    .border_color(edge)
                    .child(icon(action, px(16.)).text_color(detail_color)),
            )
        })
        .into_any_element()
}

/// A voice note or audio file: play button and waveform, then the time on
/// the left and the speed and timestamp on the right. While loaded, the
/// waveform is the seek control (click or drag) and played bars fill in.
fn voice_card(m: &MediaRow, on_accent: bool, voice: Option<VoiceState>, meta: Option<CardMeta>) -> AnyElement {
    let (track, fill, dim) = if on_accent {
        (rgba(0xffffff_59), rgb(0xffffff), rgba(0xffffff_cc))
    } else {
        (theme::divider(), theme::accent(), theme::text_secondary())
    };
    let (button_bg, chip_bg) = if on_accent { (rgba(0xffffff_33), rgba(0xffffff_33)) } else { (theme::accent(), theme::divider()) };
    let chip_fg = if on_accent { rgb(0xffffff) } else { theme::text_primary() };
    let button_icon = match &voice {
        Some(v) if v.playing => Icon::Pause,
        Some(_) => Icon::Play,
        None if m.unavailable => Icon::Alert,
        None if m.downloading => Icon::Loader,
        None if !m.downloaded => Icon::Download,
        None => Icon::Play,
    };
    let progress = voice.as_ref().map_or(0., |v| v.progress);
    let played = (progress * m.waveform.len() as f32).round() as usize;
    let bars = div().flex().items_center().justify_between().h(px(28.)).w_full().children(m.waveform.iter().enumerate().map(|(i, h)| {
        div()
            .w(px(3.))
            .h(px((28. * h).max(4.)))
            .rounded_full()
            .bg(if voice.is_some() && i < played { fill } else { track })
    }));
    let wave: AnyElement = match &voice {
        Some(v) => {
            let player = v.player.clone();
            seek::seek_area("voice-seek", bars, move |fraction, _, _| {
                if let Some(playing) = player.borrow().as_ref() {
                    playing.player.seek(fraction);
                }
            })
            .into_any_element()
        }
        None => bars.into_any_element(),
    };
    let time = match &voice {
        Some(v) => clock(v.at),
        None if m.unavailable => "No longer available".to_string(),
        None => m.duration.clone().map(|d| d.to_string()).unwrap_or_default(),
    };
    div()
        .flex()
        .flex_col()
        .w(px(280.))
        .px(px(4.))
        .pt(px(2.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(34.))
                        .rounded_full()
                        .bg(button_bg)
                        .child(icon(button_icon, px(16.)).text_color(rgb(0xffffff))),
                )
                .child(div().flex_1().min_w_0().child(wave)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .pl(px(44.))
                .mt(px(2.))
                .child(div().text_xs().text_color(dim).child(time))
                .child(div().flex_1())
                .when_some(voice, |el, v| {
                    let player = v.player.clone();
                    let voice_speed = v.voice_speed.clone();
                    el.child(seek::speed_chip("voice-speed", v.speed, chip_fg, chip_bg, move |_, _| {
                        let next = seek::next_speed(voice_speed.get());
                        voice_speed.set(next);
                        if let Some(playing) = player.borrow().as_ref() {
                            playing.player.set_speed(next);
                        }
                    }))
                })
                .when_some(meta, |el, meta| el.child(bubble_meta(&meta.time, meta.edited, on_accent, meta.delivery, false))),
        )
        .into_any_element()
}

fn media_icon(kind: MediaKind) -> Icon {
    match kind {
        MediaKind::Image => Icon::Image,
        MediaKind::Video | MediaKind::Gif => Icon::Video,
        MediaKind::Sticker => Icon::Sticker,
        MediaKind::Voice | MediaKind::Audio => Icon::Mic,
        MediaKind::Document => Icon::File,
        MediaKind::Location => Icon::MapPin,
    }
}

fn chat_row(row: &ChatRow, selected: bool, view: WeakEntity<Celer>) -> AnyElement {
    let jid = row.jid.clone();

    let preview: AnyElement = if let Some(typing) = &row.typing {
        div().text_color(theme::accent()).child(typing.clone()).into_any_element()
    } else {
        div()
            .flex()
            .items_center()
            .gap_1()
            .min_w_0()
            .text_color(theme::text_secondary())
            .when_some(row.last_delivery, |el, d| el.child(ticks(d, false, 16.)))
            .when_some(row.last_media, |el, kind| {
                el.child(icon(media_icon(kind), px(15.)).text_color(theme::text_secondary()))
            })
            .child(div().truncate().child(row.preview.clone()))
            .into_any_element()
    };

    div()
        .id(SharedString::from(row.jid.as_str()))
        .flex()
        .w_full()
        .items_center()
        .gap_3()
        .px_4()
        .h(px(76.))
        .cursor_pointer()
        .when(selected, |el| el.bg(theme::row_selected()))
        .when(!selected, |el| el.hover(|s| s.bg(theme::row_hover())))
        .on_click(move |_, window, cx| {
            let jid = jid.clone();
            let _ = view.update(cx, |this, cx| this.open_chat(jid, window, cx));
        })
        .child(avatar_from(row.initials.clone(), row.color, row.avatar.clone(), 52.))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .h_full()
                .justify_center()
                .gap_1()
                .border_b_1()
                .border_color(theme::divider())
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .gap_2()
                        .child(div().truncate().text_color(theme::text_primary()).child(row.name.clone()))
                        .child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(if row.unread > 0 {
                                    theme::accent()
                                } else {
                                    theme::text_secondary()
                                })
                                .child(row.time.clone()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .child(preview)
                        .when(row.mentioned, |el| {
                            el.child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(20.))
                                    .rounded_full()
                                    .bg(theme::accent())
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(0xffffff))
                                    .child("@"),
                            )
                        })
                        .when(row.unread > 0, |el| {
                            el.child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .min_w(px(20.))
                                    .h(px(20.))
                                    .px_1()
                                    .rounded_full()
                                    .bg(theme::accent())
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(0xffffff))
                                    .child(row.unread.to_string()),
                            )
                        }),
                ),
        )
        .into_any_element()
}


#[cfg(test)]
mod tests {
    use super::*;

    fn document(name: &str, caption: &str) -> Media {
        Media {
            kind: MediaKind::Document,
            mimetype: None,
            file_name: Some(name.into()),
            file_length: None,
            seconds: None,
            width: None,
            height: None,
            caption: Some(caption.into()),
            latitude: None,
            longitude: None,
            thumbnail: None,
            file: None,
            source: None,
            unavailable: false,
            waveform: None,
        }
    }

    #[test]
    fn waveform_uses_whatsapps_samples_when_present() {
        let mut note = document("note.ogg", "");
        note.kind = MediaKind::Voice;
        note.waveform = Some((0..64).map(|i| if i < 32 { 10 } else { 100 }).collect());
        let bars = waveform_bars(&note);
        assert_eq!(bars.len(), WAVE_BARS);
        // Quiet first half, loud second half.
        assert!(bars[0] < 0.2 && bars[WAVE_BARS - 1] > 0.9);
    }

    #[test]
    fn waveform_stand_in_is_stable_and_in_range() {
        let mut note = document("note.ogg", "");
        note.kind = MediaKind::Voice;
        note.seconds = Some(7);
        let bars = waveform_bars(&note);
        assert_eq!(bars, waveform_bars(&note));
        assert!(bars.iter().all(|h| (0.15..=1.).contains(h)));
    }

    #[test]
    fn a_caption_that_repeats_the_file_name_is_hidden() {
        assert_eq!(caption_worth_showing(&document("nt0411261204.pdf", "nt0411261204.pdf")), None);
        assert_eq!(caption_worth_showing(&document("Report.pdf", "report")), None);
        assert_eq!(caption_worth_showing(&document("Report.pdf", "  ")), None);
        assert_eq!(caption_worth_showing(&document("Report.pdf", "Final draft")), Some("Final draft".into()));
    }
}
