//! Linux: X11 windows wherever there is an X server, else Wayland windows (see [`crate::platform::linux`]).

use super::super::tray::UserEvent;
use super::Grip;
use crate::geometry::{MIN_NORMAL, Rect};
use crate::platform::linux::{WindowSystem, X11Window, window_system};
use std::time::{Duration, Instant};
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::error::EventLoopError;
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::platform::wayland::EventLoopBuilderExtWayland;
use winit::platform::x11::{EventLoopBuilderExtX11, WindowAttributesExtX11, WindowType};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{UserAttentionType, Window, WindowAttributes, WindowLevel};

pub(in super::super) const SYSTEM_DRAG: bool = true;
pub(in super::super) const FRAMES_WAKE: bool = true;
pub(in super::super) const STARTS_MINIMISED: bool = true;

/// The desktops match a window to its menu entry, and so to its icon, by this name.
const APPLICATION: &str = "petalstat";
/// How often to look whether the window can be seen; the original looks as often.
const LOOK_EVERY: Duration = Duration::from_millis(200);
/// A window that was just shown is on the screen after this long. Before that it may not get the keyboard.
const SHOWN_AFTER: Duration = Duration::from_millis(100);
/// Wayland asks for no more frames while a window cannot be seen, and says nothing else about it.
const UNSEEN_AFTER: Duration = Duration::from_secs(1);

pub(in super::super) fn event_loop(
    _overlay: bool,
    _in_tray: bool,
) -> Result<EventLoop<UserEvent>, EventLoopError> {
    let mut builder = EventLoop::with_user_event();
    match window_system() {
        WindowSystem::X11 => EventLoopBuilderExtX11::with_x11(&mut builder),
        WindowSystem::Wayland => EventLoopBuilderExtWayland::with_wayland(&mut builder),
    };
    builder.build()
}

/// The X server tells the screen to anyone; under Wayland it is the first monitor.
pub(in super::super) fn screen(event_loop: &ActiveEventLoop) -> Option<Rect> {
    if window_system() == WindowSystem::X11 {
        return None;
    }
    let size = event_loop.available_monitors().next()?.size();
    Some(Rect {
        x: 0,
        y: 0,
        width: i32::try_from(size.width).ok()?,
        height: i32::try_from(size.height).ok()?,
    })
}

/// Wayland does, and winit waits for it. X11 leaves the pace to the graphics driver.
pub(in super::super) fn asks_for_frames() -> bool {
    window_system() == WindowSystem::Wayland
}

pub(in super::super) fn dress(window: WindowAttributes, overlay: bool, _dpi: f64) -> WindowAttributes {
    // Both window systems take the name from here. The desktops shrink the icon to whatever size they need.
    let window = window
        .with_name(APPLICATION, APPLICATION)
        .with_window_icon(crate::icon::window_icon(128));
    if overlay {
        window.with_x11_window_type(vec![WindowType::Utility])
    } else {
        window
    }
}

/// The window's number on the X server; `None` for a Wayland window.
fn x11_id(window: &Window) -> Option<u32> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Xlib(handle) => u32::try_from(handle.window).ok(),
        RawWindowHandle::Xcb(handle) => Some(handle.window.get()),
        _ => None,
    }
}

/// Where the window is, with its frame, and how big, without.
fn place(window: &Window) -> Option<Rect> {
    let (at, size) = (window.outer_position().ok()?, window.inner_size());
    Some(Rect {
        x: at.x,
        y: at.y,
        width: i32::try_from(size.width).ok()?,
        height: i32::try_from(size.height).ok()?,
    })
}

/// The window while the user drags it and the app has to see to that itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Hold {
    grip: Grip,
    /// Where the pointer took hold, on the screen.
    from: (i32, i32),
    /// Place and size of the window at that moment.
    window: Rect,
    /// Where the pointer was when the window last followed it.
    last: (i32, i32),
}

impl Hold {
    /// Place and size of the window with the pointer here. This goes by the start of the drag and not by where the
    /// window is now: it follows a little later, and would be sent too far.
    fn window_at(&self, (x, y): (i32, i32)) -> Rect {
        let (dx, dy) = (x - self.from.0, y - self.from.1);
        let mut window = self.window;
        match self.grip {
            Grip::Move => {
                window.x += dx;
                window.y += dy;
            }
            Grip::Resize => {
                window.width = (window.width + dx).max(MIN_NORMAL.0);
                window.height = (window.height + dy).max(MIN_NORMAL.1);
            }
        }
        window
    }
}

pub(in super::super) struct Desktop {
    x11: bool,
    /// `None` when the X server does not answer: the window then counts as visible.
    on_server: Option<X11Window>,
    looked: Instant,
    /// When a frame was last due.
    frame: Instant,
    /// When to give the window the keyboard.
    focus_at: Option<Instant>,
    /// Place and size of the window when it was last seen and not maximised.
    normal: Option<Rect>,
    /// What to give back to the hidden window: its state and, if that is maximised, the place and size it had before.
    kept: Option<(Vec<u32>, Option<Rect>)>,
    hold: Option<Hold>,
}

impl Desktop {
    pub(in super::super) fn new(window: &Window, overlay: bool, _proxy: &EventLoopProxy<UserEvent>) -> Self {
        let id = x11_id(window);
        let on_server = id.and_then(|id| {
            let on_server = X11Window::of(id).and_then(|found| {
                if overlay {
                    found.prepare_overlay()?;
                }
                Ok(found)
            });
            on_server.map_err(|e| eprintln!("petalstat: window: {e}")).ok()
        });
        Self {
            x11: id.is_some(),
            on_server,
            looked: Instant::now(),
            frame: Instant::now(),
            focus_at: None,
            normal: None,
            kept: None,
            hold: None,
        }
    }

    /// Whether the window can be hidden, so that a tray icon is of use. Wayland has no such thing.
    pub(in super::super) fn can_hide(&self) -> bool {
        self.x11
    }

    /// Whether a frame may be drawn before the window system asks for one. Under Wayland that would be before winit has
    /// drawn the title bar: the desktop then takes the window for smaller than it is, and makes it so.
    pub(in super::super) fn draws_any_time(&self) -> bool {
        self.x11
    }

    /// Puts the window on the screen as it was before it was hidden, but at this level: X11 forgets all of that.
    pub(in super::super) fn show(&mut self, window: &Window, level: WindowLevel) {
        if let (Some(on_server), Some((state, normal))) = (&self.on_server, self.kept.take())
            && let Err(e) = on_server.restore(&state, normal)
        {
            eprintln!("petalstat: window: {e}");
        }
        window.set_visible(true);
        window.set_window_level(level);
    }

    /// Brings the shown window to the front and gives it the keyboard, as soon as it is there.
    pub(in super::super) fn focus(&mut self, window: &Window) {
        self.activate(window);
        self.focus_at = Some(Instant::now() + SHOWN_AFTER);
    }

    /// The user takes hold of the window. True when the app has to follow the pointer: call [`follow`](Self::follow)
    /// whenever it moves. Otherwise ask the window system.
    pub(in super::super) fn grab(&mut self, window: &Window, grip: Grip) -> bool {
        self.hold = self.on_server.as_ref().and_then(|on_server| {
            let from = on_server
                .drags_itself()
                .then(|| on_server.held_pointer().ok().flatten())??;
            Some(Hold {
                grip,
                from,
                window: place(window)?,
                last: from,
            })
        });
        self.hold.is_some()
    }

    /// Moves or resizes the window the user has hold of.
    pub(in super::super) fn follow(&mut self, window: &Window) {
        let (Some(hold), Some(on_server)) = (&mut self.hold, &self.on_server) else {
            return;
        };
        let Ok(Some(pointer)) = on_server.held_pointer() else {
            self.hold = None;
            return;
        };
        if pointer == hold.last {
            return;
        }
        hold.last = pointer;
        let Rect { x, y, width, height } = hold.window_at(pointer);
        match hold.grip {
            Grip::Move => window.set_outer_position(PhysicalPosition::new(x, y)),
            Grip::Resize => {
                let _ = window.request_inner_size(PhysicalSize::new(width, height));
            }
        }
    }

    pub(in super::super) fn let_go(&mut self) {
        self.hold = None;
    }

    fn activate(&self, window: &Window) {
        match &self.on_server {
            Some(on_server) if on_server.activate().is_ok() => {}
            // Under Wayland no window can bring itself to the front. The desktop can point it out to the user.
            None if !self.x11 => window.request_user_attention(Some(UserAttentionType::Informational)),
            _ => window.focus_window(),
        }
    }

    pub(in super::super) fn hide(&mut self, window: &Window) {
        self.focus_at = None;
        self.kept = self.on_server.as_ref().and_then(|on_server| {
            let normal = self.normal.filter(|_| window.is_maximized());
            Some((on_server.state().ok()?, normal))
        });
        window.set_visible(false);
    }

    /// A frame is to be drawn. True when that alone shows that the window can be seen.
    pub(in super::super) fn frame_due(&mut self, now: Instant) -> bool {
        self.frame = now;
        !self.x11
    }

    /// Whether the window is minimised or on another workspace, when it is time to look again. Call it often: this is
    /// also when the window gets the keyboard.
    pub(in super::super) fn unseen(&mut self, window: &Window, now: Instant) -> Option<bool> {
        if self.focus_at.is_some_and(|at| now >= at) {
            self.focus_at = None;
            self.activate(window);
        }
        if now.duration_since(self.looked) < LOOK_EVERY {
            return None;
        }
        self.looked = now;
        if !self.x11 {
            return (now.duration_since(self.frame) > UNSEEN_AFTER).then_some(true);
        }
        let visible = self.on_server.as_ref()?.visible();
        // A hidden window has no state, so it would pass for one that is not maximised.
        if visible && self.kept.is_none() && !window.is_maximized() {
            self.normal = place(window).or(self.normal);
        }
        Some(!visible)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_in_hand_goes_where_the_pointer_goes() {
        let window = Rect {
            x: 100,
            y: 50,
            width: 800,
            height: 600,
        };
        let hold = |grip| Hold {
            grip,
            from: (500, 400),
            window,
            last: (500, 400),
        };
        assert_eq!(hold(Grip::Move).window_at((500, 400)), window);
        let moved = hold(Grip::Move).window_at((380, 410));
        assert_eq!(
            moved,
            Rect {
                x: -20,
                y: 60,
                ..window
            }
        );
        let wider = hold(Grip::Resize).window_at((530, 380));
        assert_eq!(
            wider,
            Rect {
                width: 830,
                height: 580,
                ..window
            }
        );
        let smallest = hold(Grip::Resize).window_at((-900, -900));
        assert_eq!((smallest.width, smallest.height), (320, 240));
        assert_eq!((smallest.x, smallest.y), (100, 50));
    }
}
