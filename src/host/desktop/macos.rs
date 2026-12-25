//! macOS: the app is in the Dock only while its window is open, and in the menu bar all the time.

use super::super::tray::UserEvent;
use crate::geometry::Rect;
use crate::platform::macos::{on_reopen, show_in_dock, show_on_every_space};
use std::time::Instant;
use winit::error::EventLoopError;
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS, WindowAttributesExtMacOS};
use winit::window::{Window, WindowAttributes, WindowLevel};

pub(in super::super) const SYSTEM_DRAG: bool = true;
pub(in super::super) const FRAMES_WAKE: bool = true;
pub(in super::super) const STARTS_MINIMISED: bool = true;

/// The overlay, and an app that starts in the menu bar, have no Dock icon and leave the keyboard to whoever has it.
pub(in super::super) fn event_loop(
    overlay: bool,
    in_tray: bool,
) -> Result<EventLoop<UserEvent>, EventLoopError> {
    let quiet = overlay || in_tray;
    EventLoop::with_user_event()
        .with_activation_policy(if quiet {
            ActivationPolicy::Accessory
        } else {
            ActivationPolicy::Regular
        })
        .with_activate_ignoring_other_apps(!quiet)
        .build()
}

pub(in super::super) fn screen(_event_loop: &ActiveEventLoop) -> Option<Rect> {
    None
}

pub(in super::super) fn asks_for_frames() -> bool {
    false
}

/// Windows have no icons on macOS; the Dock shows the app's.
pub(in super::super) fn dress(window: WindowAttributes, overlay: bool, _dpi: f64) -> WindowAttributes {
    if overlay {
        window.with_has_shadow(false)
    } else {
        window
    }
}

pub(in super::super) struct Desktop {
    overlay: bool,
}

impl Desktop {
    pub(in super::super) fn new(window: &Window, overlay: bool, proxy: &EventLoopProxy<UserEvent>) -> Self {
        if overlay {
            show_on_every_space(window);
        } else {
            let to_window = proxy.clone();
            on_reopen(move || {
                let _ = to_window.send_event(UserEvent::Show);
            });
        }
        Self { overlay }
    }

    /// Whether the window can be hidden, so that a tray icon is of use.
    pub(in super::super) fn can_hide(&self) -> bool {
        true
    }

    /// Whether a frame may be drawn before the window system asks for one.
    pub(in super::super) fn draws_any_time(&self) -> bool {
        true
    }

    /// Puts the window on the screen. It keeps its level while it is hidden.
    pub(in super::super) fn show(&mut self, window: &Window, _level: WindowLevel) {
        if !self.overlay {
            show_in_dock(true);
        }
        window.set_visible(true);
    }

    /// Brings the shown window to the front and gives it the keyboard.
    pub(in super::super) fn focus(&mut self, window: &Window) {
        window.focus_window();
    }

    pub(in super::super) fn hide(&mut self, window: &Window) {
        window.set_visible(false);
        show_in_dock(false);
    }

    /// A frame is to be drawn. True when that alone shows that the window can be seen.
    pub(in super::super) fn frame_due(&mut self, _now: Instant) -> bool {
        false
    }

    /// macOS tells by an event when the window is minimised, covered or on another Space.
    pub(in super::super) fn unseen(&mut self, _window: &Window, _now: Instant) -> Option<bool> {
        None
    }

    /// The window system does what the user drags the window for, or winit does.
    pub(in super::super) fn grab(&mut self, _window: &Window, _grip: super::Grip) -> bool {
        false
    }

    pub(in super::super) fn follow(&mut self, _window: &Window) {}

    pub(in super::super) fn let_go(&mut self) {}
}
