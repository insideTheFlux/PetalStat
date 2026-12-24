//! What a Mac app does beyond its window: its place in the Dock, being opened a second time, and an overlay that stays
//! when the user changes to another Space. winit has nothing for these.
#![allow(unsafe_code)]

use objc2::rc::Retained;
use objc2::runtime::NSObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSView, NSWindowCollectionBehavior};
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Gives the app an icon in the Dock and a menu bar, or takes them away while there is no window.
pub(crate) fn show_in_dock(shown: bool) {
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    let policy = if shown {
        NSApplicationActivationPolicy::Regular
    } else {
        NSApplicationActivationPolicy::Accessory
    };
    NSApplication::sharedApplication(main).setActivationPolicy(policy);
}

/// Keeps a window in sight on every Space.
pub(crate) fn show_on_every_space(window: &impl HasWindowHandle) {
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    if MainThreadMarker::new().is_none() {
        return;
    }
    // SAFETY: the handle is the window's NSView and is borrowed from the window, so it is alive; this is the main
    // thread, where views may be used.
    let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    if let Some(window) = view.window() {
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::Stationary,
        );
    }
}

/// `aevt` and `rapp`: the message macOS sends to a running app that the user opens once more.
const CORE_EVENTS: u32 = u32::from_be_bytes(*b"aevt");
const REOPEN: u32 = u32::from_be_bytes(*b"rapp");

define_class!(
    // SAFETY: NSObject may be subclassed freely, and `ReopenHandler` does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Box<dyn Fn()>]
    struct ReopenHandler;

    impl ReopenHandler {
        #[unsafe(method(handleReopen:withReplyEvent:))]
        fn handle_reopen(&self, _event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            (self.ivars())();
        }
    }
);

/// Calls `run` whenever the user opens the app while it is already running, from the Finder, the Launchpad or the
/// Dock. macOS then does not start it again but tells the running one, which may be hidden in the menu bar.
///
/// AppKit has a delegate method for this, but the delegate is winit's.
pub(crate) fn on_reopen(run: impl Fn() + 'static) {
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    let this = ReopenHandler::alloc(main).set_ivars(Box::new(run));
    // SAFETY: `init` of NSObject takes no arguments and gives the object back.
    let handler: Retained<ReopenHandler> = unsafe { msg_send![super(this), init] };
    let manager = NSAppleEventManager::sharedAppleEventManager();
    // SAFETY: the arguments have the types of
    // `setEventHandler:(id) andSelector:(SEL) forEventClass:(AEEventClass) andEventID:(AEEventID)`, the last two being
    // 32-bit numbers, and the handler has the method, with the signature the manager calls it with.
    let () = unsafe {
        msg_send![
            &*manager,
            setEventHandler: &*handler,
            andSelector: sel!(handleReopen:withReplyEvent:),
            forEventClass: CORE_EVENTS,
            andEventID: REOPEN
        ]
    };
    // The manager does not keep the handler alive, and it may be called until the program ends.
    let _ = Retained::into_raw(handler);
}
