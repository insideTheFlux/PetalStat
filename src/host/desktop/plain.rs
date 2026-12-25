//! Windows, and any system without a module of its own: winit does what it says at once.

use super::super::tray::UserEvent;
use crate::geometry::Rect;
use std::time::Instant;
use winit::error::EventLoopError;
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowAttributes, WindowLevel};

pub(in super::super) const SYSTEM_DRAG: bool = false;
pub(in super::super) const FRAMES_WAKE: bool = false;
pub(in super::super) const STARTS_MINIMISED: bool = false;

pub(in super::super) fn event_loop(
    _overlay: bool,
    _in_tray: bool,
) -> Result<EventLoop<UserEvent>, EventLoopError> {
    EventLoop::with_user_event().build()
}

pub(in super::super) fn screen(_event_loop: &ActiveEventLoop) -> Option<Rect> {
    None
}

pub(in super::super) fn asks_for_frames() -> bool {
    false
}

#[cfg(windows)]
pub(in super::super) fn dress(window: WindowAttributes, overlay: bool, dpi: f64) -> WindowAttributes {
    use winit::platform::windows::WindowAttributesExtWindows;
    // The taskbar and Alt+Tab use the large icon; without one they enlarge the 32 px icon above, which looks soft
    // at 150 % and 200 % scaling.
    let window = window
        .with_window_icon(crate::icon::window_icon(32))
        .with_taskbar_icon(crate::icon::window_icon(crate::icon::large_icon_size(dpi)));
    if overlay {
        window.with_skip_taskbar(true)
    } else {
        window
    }
}

#[cfg(not(windows))]
pub(in super::super) fn dress(window: WindowAttributes, _overlay: bool, _dpi: f64) -> WindowAttributes {
    window.with_window_icon(crate::icon::window_icon(32))
}

/// Nothing to keep track of.
pub(in super::super) struct Desktop;

impl Desktop {
    pub(in super::super) fn new(
        _window: &Window,
        _overlay: bool,
        _proxy: &EventLoopProxy<UserEvent>,
    ) -> Self {
        Self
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
        window.set_visible(true);
    }

    /// Brings the shown window to the front and gives it the keyboard.
    pub(in super::super) fn focus(&mut self, window: &Window) {
        window.focus_window();
    }

    pub(in super::super) fn hide(&mut self, window: &Window) {
        window.set_visible(false);
    }

    /// A frame is to be drawn. True when that alone shows that the window can be seen.
    pub(in super::super) fn frame_due(&mut self, _now: Instant) -> bool {
        false
    }

    /// Windows tells by an event when the window is minimised, so there is nothing to look up.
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
