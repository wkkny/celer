//! macOS notifications and the Dock badge.
//!
//! Proper notifications (Celer's name, click to open the chat) need the app to
//! run from a bundle, `Celer.app` (see `scripts/bundle.sh`). Run as a bare
//! binary, macOS has no app identity to attach them to, so Celer falls back to
//! a plain `osascript` notification that can't open the chat.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::NSApplication;
use objc2_foundation::{NSArray, NSBundle, NSDictionary, NSObject, NSObjectProtocol, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification, UNNotificationPresentationOptions,
    UNNotificationRequest, UNNotificationResponse, UNNotificationSound, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};
use whatsapp_rust::async_channel::{self, Receiver, Sender};

const CHAT_KEY: &str = "chat";

/// Chats whose notification was clicked, for the UI to open.
static CLICKS: OnceLock<Sender<String>> = OnceLock::new();

thread_local! {
    /// The delegate must outlive the notification center's weak reference.
    static DELEGATE: RefCell<Option<Retained<Delegate>>> = const { RefCell::new(None) };
    /// Delivered notification ids per chat, to clear them when it's opened.
    static DELIVERED: RefCell<HashMap<String, Vec<String>>> = RefCell::new(HashMap::new());
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CelerNotificationDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        /// Show banners even while Celer is frontmost (we only post when needed).
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            handler: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            handler.call((UNNotificationPresentationOptions::Banner
                | UNNotificationPresentationOptions::List
                | UNNotificationPresentationOptions::Sound,));
        }

        /// Clicked: hand the chat to the UI.
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            handler: &block2::DynBlock<dyn Fn()>,
        ) {
            let info = response.notification().request().content().userInfo();
            let key = NSString::from_str(CHAT_KEY);
            if let Some(chat) = info.objectForKey(&key).and_then(|v| v.downcast::<NSString>().ok())
                && let Some(tx) = CLICKS.get()
            {
                let _ = tx.try_send(chat.to_string());
            }
            handler.call(());
        }
    }
);

fn is_bundled() -> bool {
    NSBundle::mainBundle().bundleIdentifier().is_some()
}

/// Sets up notifications. Returns the stream of clicked chats.
pub fn init() -> Receiver<String> {
    let (tx, rx) = async_channel::unbounded();
    let _ = CLICKS.set(tx);
    let Some(mtm) = MainThreadMarker::new() else { return rx };
    if !is_bundled() {
        return rx;
    }
    let center = UNUserNotificationCenter::currentNotificationCenter();
    let delegate: Retained<Delegate> = unsafe { msg_send![Delegate::alloc(mtm), init] };
    center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    DELEGATE.with(|d| *d.borrow_mut() = Some(delegate));
    let block = block2::RcBlock::new(|_granted: objc2::runtime::Bool, _err: *mut objc2_foundation::NSError| {});
    center.requestAuthorizationWithOptions_completionHandler(
        UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound | UNAuthorizationOptions::Badge,
        &block,
    );
    rx
}

/// Posts a message notification, grouped per chat.
pub fn show(chat: &str, title: &str, body: &str, sound: bool) {
    if !is_bundled() {
        // Bare binary: a plain notification is better than none.
        let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!("display notification \"{}\" with title \"{}\"", esc(body), esc(title));
        let _ = std::process::Command::new("osascript").arg("-e").arg(script).spawn();
        return;
    }
    let id = format!("{chat}-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    content.setBody(&NSString::from_str(body));
    content.setThreadIdentifier(&NSString::from_str(chat));
    if sound {
        content.setSound(Some(&UNNotificationSound::defaultSound()));
    }
    let key = NSString::from_str(CHAT_KEY);
    let value = NSString::from_str(chat);
    let info: Retained<NSDictionary<NSString, AnyObject>> =
        NSDictionary::from_slices(&[&*key], &[value.as_ref() as &AnyObject]);
    // userInfo is an untyped dictionary; ours only holds strings.
    unsafe { content.setUserInfo(&*(Retained::as_ptr(&info) as *const NSDictionary)) };
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&NSString::from_str(&id), &content, None);
    UNUserNotificationCenter::currentNotificationCenter().addNotificationRequest_withCompletionHandler(&request, None);
    DELIVERED.with(|d| d.borrow_mut().entry(chat.to_string()).or_default().push(id));
}

/// Removes a chat's notifications from Notification Center (it was read).
pub fn clear(chat: &str) {
    if !is_bundled() {
        return;
    }
    let Some(ids) = DELIVERED.with(|d| d.borrow_mut().remove(chat)) else { return };
    let ids: Vec<Retained<NSString>> = ids.iter().map(|i| NSString::from_str(i)).collect();
    let array = NSArray::from_retained_slice(&ids);
    UNUserNotificationCenter::currentNotificationCenter().removeDeliveredNotificationsWithIdentifiers(&array);
}

/// The unread count on the Dock icon (hidden at zero).
pub fn set_badge(unread: usize) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let tile = NSApplication::sharedApplication(mtm).dockTile();
    let label = (unread > 0).then(|| NSString::from_str(&if unread > 99 { "99+".to_string() } else { unread.to_string() }));
    tile.setBadgeLabel(label.as_deref());
}
