//! What differs between the window systems, beyond what winit evens out. Every module here has the same parts:
//!
//! - `event_loop` creates the event loop, and `dress` adds to a new window what only this system knows.
//! - `screen` is the screen where only a running event loop can tell it.
//! - `asks_for_frames`: the desktop says when to draw each frame, so nothing else needs to wait for the display.
//! - [`Desktop`] shows, hides and focuses the one window, and knows when it cannot be seen.
//! - [`SYSTEM_DRAG`]: the window system moves the overlay with the pointer, and says where to. Otherwise the app moves
//!   it. Where the window system only claims to do it, [`Desktop::grab`] takes over, for the resize grip too.
//! - [`FRAMES_WAKE`]: asking for a frame wakes the event loop, so it may sleep until then.
//! - [`STARTS_MINIMISED`]: a start in the tray without a tray opens the window minimised, not in full.

/// What the user has hold of the window for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Grip {
    Move,
    /// By the bottom right corner.
    Resize,
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod plain;

#[cfg(target_os = "linux")]
use linux as system;
#[cfg(target_os = "macos")]
use macos as system;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
use plain as system;

pub(super) use system::{
    Desktop, FRAMES_WAKE, STARTS_MINIMISED, SYSTEM_DRAG, asks_for_frames, dress, event_loop, screen,
};
