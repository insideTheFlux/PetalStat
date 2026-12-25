//! The display server: which kind the windows go to, how big the screen is, and what winit leaves open on X11.
//!
//! The windows go to an X server when there is one, also on a Wayland desktop, whose XWayland is one. A Wayland window
//! cannot be hidden, placed or kept above others, and the tray and the overlay need all of that. (The original does
//! the same.) Without an X server they are Wayland windows and do without.
#![allow(unsafe_code)]

use crate::error::{Error, Result};
use crate::geometry::Rect;
use std::ffi::CStr;
use std::sync::OnceLock;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux, EventMask,
    KeyButMask, PropMode, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// What kind of windows the app opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowSystem {
    /// Windows of an X server.
    X11,
    /// Wayland windows.
    Wayland,
}

/// The libraries winit opens to talk to an X server. The Wayland desktops of some distributions come without the last.
const X11_LIBRARIES: [&CStr; 5] = [
    c"libX11.so.6",
    c"libX11-xcb.so.1",
    c"libXcursor.so.1",
    c"libXi.so.6",
    c"libxkbcommon-x11.so.0",
];

/// The window system to use, decided once. `CPU_BLOOM_WINDOWING` (`x11` or `wayland`) decides by hand.
pub fn window_system() -> WindowSystem {
    static CHOICE: OnceLock<WindowSystem> = OnceLock::new();
    *CHOICE.get_or_init(|| {
        let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
        choose(
            std::env::var("CPU_BLOOM_WINDOWING").ok().as_deref(),
            set("WAYLAND_DISPLAY") || set("WAYLAND_SOCKET"),
            || set("DISPLAY") && x11rb::connect(None).is_ok() && X11_LIBRARIES.into_iter().all(loadable),
        )
    })
}

/// X11 unless it is of no use and Wayland is there.
fn choose(wanted: Option<&str>, wayland: bool, x11_works: impl FnOnce() -> bool) -> WindowSystem {
    match wanted.map(str::trim) {
        Some("x11") => WindowSystem::X11,
        Some("wayland") => WindowSystem::Wayland,
        _ if wayland && !x11_works() => WindowSystem::Wayland,
        _ => WindowSystem::X11,
    }
}

/// True when the system has this library.
fn loadable(name: &CStr) -> bool {
    // SAFETY: `name` ends with a NUL. Opening a library runs its start-up code; these are the ones winit opens itself
    // a moment later.
    let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_LAZY) };
    if handle.is_null() {
        return false;
    }
    // SAFETY: the handle came from `dlopen` just now and is closed once, here.
    unsafe { libc::dlclose(handle) };
    true
}

fn failed(e: impl std::fmt::Display) -> Error {
    Error::Sensor(format!("X server: {e}"))
}

/// A connection of our own to the X server, beside winit's.
struct X11 {
    connection: RustConnection,
    root: u32,
}

impl X11 {
    fn open() -> Result<Self> {
        if window_system() != WindowSystem::X11 {
            return Err(Error::Unsupported("screen size without an X server"));
        }
        let (connection, screen) = x11rb::connect(None).map_err(failed)?;
        let root = connection
            .setup()
            .roots
            .get(screen)
            .ok_or_else(|| failed("no screen"))?
            .root;
        Ok(Self { connection, root })
    }

    fn atom(&self, name: &str) -> Result<u32> {
        let request = self
            .connection
            .intern_atom(false, name.as_bytes())
            .map_err(failed)?;
        Ok(request.reply().map_err(failed)?.atom)
    }

    fn atoms(&self, names: &[&str]) -> Result<Vec<u32>> {
        names.iter().map(|name| self.atom(name)).collect()
    }

    /// The numbers in a property of a window; empty when it has none.
    fn numbers(&self, window: u32, property: u32) -> Result<Vec<u32>> {
        let request = self
            .connection
            .get_property(false, window, property, AtomEnum::ANY, 0, 256)
            .map_err(failed)?;
        let reply = request.reply().map_err(failed)?;
        Ok(reply.value32().map(Iterator::collect).unwrap_or_default())
    }

    /// The primary monitor, or the first, or everything when the server knows no monitors.
    fn monitor(&self) -> Result<Rect> {
        let monitors = self
            .connection
            .randr_get_monitors(self.root, true)
            .map_err(failed)
            .and_then(|request| request.reply().map_err(failed))
            .map(|reply| reply.monitors)
            .unwrap_or_default();
        if let Some(m) = monitors.iter().find(|m| m.primary).or(monitors.first()) {
            return Ok(Rect {
                x: i32::from(m.x),
                y: i32::from(m.y),
                width: i32::from(m.width),
                height: i32::from(m.height),
            });
        }
        let request = self.connection.get_geometry(self.root).map_err(failed)?;
        let all = request.reply().map_err(failed)?;
        Ok(Rect {
            x: 0,
            y: 0,
            width: i32::from(all.width),
            height: i32::from(all.height),
        })
    }

    /// The server's clock, in milliseconds. It cannot be asked for, but every change of a property is reported with
    /// the time, even one that adds nothing. This needs a window of our own, which is never shown.
    fn time(&self) -> Result<u32> {
        let connection = &self.connection;
        let window = connection.generate_id().map_err(failed)?;
        let watch = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        let input_only = WindowClass::INPUT_ONLY;
        connection
            .create_window(0, window, self.root, 0, 0, 1, 1, 0, input_only, 0, &watch)
            .map_err(failed)?;
        // By the time the server has answered this, it has sent the report as well.
        connection
            .change_property8(PropMode::APPEND, window, AtomEnum::WM_NAME, AtomEnum::STRING, &[])
            .map_err(failed)?
            .check()
            .map_err(failed)?;
        let mut time = Err(failed("does not tell the time"));
        while let Some(event) = connection.poll_for_event().map_err(failed)? {
            if let Event::PropertyNotify(report) = event {
                time = Ok(report.time);
            }
        }
        connection.destroy_window(window).map_err(failed)?;
        connection.flush().map_err(failed)?;
        time
    }

    /// What the window manager's bars leave free: one rectangle over all monitors for each desktop.
    fn free_area(&self) -> Result<Rect> {
        let areas = self.numbers(self.root, self.atom("_NET_WORKAREA")?)?;
        let current = self.numbers(self.root, self.atom("_NET_CURRENT_DESKTOP")?)?;
        let desktop = current.first().map_or(0, |&n| n as usize);
        let area = |n: usize| areas.get(n.checked_mul(4)?..)?.first_chunk::<4>();
        let [x, y, width, height] = area(desktop)
            .or_else(|| area(0))
            .ok_or_else(|| failed("the window manager does not tell the work area"))?
            .map(|n| i32::try_from(n).unwrap_or(0));
        Ok(Rect { x, y, width, height })
    }
}

/// The part of `a` that is in `b` too.
fn overlap(a: Rect, b: Rect) -> Option<Rect> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let width = (a.x + a.width).min(b.x + b.width) - x;
    let height = (a.y + a.height).min(b.y + b.height) - y;
    (width > 0 && height > 0).then_some(Rect { x, y, width, height })
}

/// The primary screen.
pub(super) fn screen() -> Result<Rect> {
    X11::open()?.monitor()
}

/// The primary screen without the desktop's bars.
pub(super) fn work_area() -> Result<Rect> {
    let server = X11::open()?;
    overlap(server.monitor()?, server.free_area()?).ok_or_else(|| failed("the work area is empty"))
}

/// The desktop number of a window that is on all of them.
const EVERY_DESKTOP: u32 = u32::MAX;
/// `WM_STATE` of a minimised window.
const ICONIC: u32 = 3;
/// Who asks the window manager for something: the user, through this app. A request of the app's own (1) may be
/// refused, so that no program can take the keyboard from another.
const FROM_THE_USER: u32 = 2;

/// One of the app's windows on the X server.
pub(crate) struct X11Window {
    server: X11,
    window: u32,
    net_wm_state: u32,
    hidden: u32,
    wm_state: u32,
    desktop: u32,
    current_desktop: u32,
    active_window: u32,
}

impl X11Window {
    /// The window with this number.
    pub(crate) fn of(window: u32) -> Result<Self> {
        let server = X11::open()?;
        Ok(Self {
            window,
            net_wm_state: server.atom("_NET_WM_STATE")?,
            hidden: server.atom("_NET_WM_STATE_HIDDEN")?,
            wm_state: server.atom("WM_STATE")?,
            desktop: server.atom("_NET_WM_DESKTOP")?,
            current_desktop: server.atom("_NET_CURRENT_DESKTOP")?,
            active_window: server.atom("_NET_ACTIVE_WINDOW")?,
            server,
        })
    }

    /// Prepares an overlay before it is shown: above the others, on every workspace, and in neither the taskbar nor
    /// the window switcher. The window manager reads this when the window appears; what winit asks for before that is
    /// lost.
    pub(crate) fn prepare_overlay(&self) -> Result<()> {
        let state = [
            "_NET_WM_STATE_ABOVE",
            "_NET_WM_STATE_STICKY",
            "_NET_WM_STATE_SKIP_TASKBAR",
            "_NET_WM_STATE_SKIP_PAGER",
        ];
        self.set(self.net_wm_state, AtomEnum::ATOM, &self.server.atoms(&state)?)?;
        self.set(self.desktop, AtomEnum::CARDINAL, &[EVERY_DESKTOP])
    }

    fn set(&self, property: u32, kind: AtomEnum, values: &[u32]) -> Result<()> {
        self.server
            .connection
            .change_property32(PropMode::REPLACE, self.window, property, kind, values)
            .map_err(failed)?
            .check()
            .map_err(failed)
    }

    /// What the user has made of the window: maximised, on every workspace and the like. The window manager forgets it
    /// when the window is hidden, so ask before that and [`restore`](Self::restore) it before the window is shown.
    pub(crate) fn state(&self) -> Result<Vec<u32>> {
        // These only tell how things are at the moment, and are the window manager's to set.
        let passing = self.server.atoms(&[
            "_NET_WM_STATE_HIDDEN",
            "_NET_WM_STATE_FOCUSED",
            "_NET_WM_STATE_DEMANDS_ATTENTION",
        ])?;
        let mut state = self.server.numbers(self.window, self.net_wm_state)?;
        state.retain(|atom| !passing.contains(atom));
        Ok(state)
    }

    /// Gives the hidden window its [`state`](Self::state) back, and the place and size to go back to if that makes it
    /// maximised. (GNOME 50 takes only the size and puts the window in the corner.)
    pub(crate) fn restore(&self, state: &[u32], normal: Option<Rect>) -> Result<()> {
        if let Some(Rect { x, y, width, height }) = normal {
            let size = |n: i32| u32::try_from(n).ok();
            let place = ConfigureWindowAux::new().x(x).y(y);
            let place = place.width(size(width)).height(size(height));
            self.server
                .connection
                .configure_window(self.window, &place)
                .map_err(failed)?
                .check()
                .map_err(failed)?;
        }
        self.set(self.net_wm_state, AtomEnum::ATOM, state)
    }

    /// Brings the window to the front and gives it the keyboard, also when it is minimised or on another workspace.
    /// Only for when the user asked for the window, just now: GNOME does nothing much for a request without a time.
    pub(crate) fn activate(&self) -> Result<()> {
        let data = [FROM_THE_USER, self.server.time()?, 0, 0, 0];
        let message = ClientMessageEvent::new(32, self.window, self.active_window, data);
        let to_the_window_manager = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        self.server
            .connection
            .send_event(false, self.server.root, to_the_window_manager, message)
            .map_err(failed)?
            .check()
            .map_err(failed)
    }

    /// Whether the window manager leaves it to the app to follow the mouse when the user drags a window by something
    /// inside it. Hyprland says that it knows such requests (`_NET_WM_MOVERESIZE`), but does nothing with them.
    pub(crate) fn drags_itself(&self) -> bool {
        self.window_manager().is_ok_and(|name| ignores_drags(&name))
    }

    /// The window manager's name, which it writes on a window of its own.
    fn window_manager(&self) -> Result<Vec<u8>> {
        let server = &self.server;
        let its_windows = server.numbers(server.root, server.atom("_NET_SUPPORTING_WM_CHECK")?)?;
        let its_window = *its_windows.first().ok_or_else(|| failed("no window manager"))?;
        let name = server.atom("_NET_WM_NAME")?;
        let request = server
            .connection
            .get_property(false, its_window, name, AtomEnum::ANY, 0, 64)
            .map_err(failed)?;
        Ok(request.reply().map_err(failed)?.value)
    }

    /// Where the pointer is on the screen, while the left button is down.
    pub(crate) fn held_pointer(&self) -> Result<Option<(i32, i32)>> {
        let request = self
            .server
            .connection
            .query_pointer(self.server.root)
            .map_err(failed)?;
        let pointer = request.reply().map_err(failed)?;
        let at = (i32::from(pointer.root_x), i32::from(pointer.root_y));
        Ok(pointer.mask.contains(KeyButMask::BUTTON1).then_some(at))
    }

    /// False only when the window manager says that the window is minimised or on another workspace. This follows the
    /// original's rules; X11 has no event for it.
    pub(crate) fn visible(&self) -> bool {
        let numbers = |window, property| self.server.numbers(window, property).unwrap_or_default();
        let desktops = (
            numbers(self.window, self.desktop).first().copied(),
            numbers(self.server.root, self.current_desktop).first().copied(),
        );
        shown(
            numbers(self.window, self.net_wm_state).contains(&self.hidden),
            numbers(self.window, self.wm_state).first().copied(),
            desktops,
        )
    }
}

fn ignores_drags(window_manager: &[u8]) -> bool {
    window_manager.starts_with(b"Hyprland")
}

fn shown(hidden: bool, wm_state: Option<u32>, (window, current): (Option<u32>, Option<u32>)) -> bool {
    let elsewhere = match (window, current) {
        (Some(window), Some(current)) => window != EVERY_DESKTOP && window != current,
        _ => false,
    };
    !hidden && wm_state != Some(ICONIC) && !elsewhere
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x11_goes_first_and_wayland_is_the_way_out() {
        use WindowSystem::{Wayland, X11};
        let works = || true;
        let broken = || false;
        let untouched = || panic!("no need to look");
        assert_eq!(choose(None, true, works), X11, "XWayland");
        assert_eq!(choose(None, true, broken), Wayland);
        // Without Wayland there is nothing to choose; winit then says what is wrong with X11.
        assert_eq!(choose(None, false, untouched), X11);
        assert_eq!(choose(Some("wayland"), false, untouched), Wayland);
        assert_eq!(choose(Some(" x11 "), true, untouched), X11);
        assert_eq!(choose(Some("other"), true, broken), Wayland);
    }

    #[test]
    fn a_library_is_loadable_only_if_it_exists() {
        assert!(loadable(c"libc.so.6"));
        assert!(!loadable(c"libpetalstat-does-not-exist.so.1"));
    }

    #[test]
    fn the_work_area_is_cut_to_the_primary_monitor() {
        let rect = |x, y, width, height| Rect { x, y, width, height };
        // Two monitors side by side, a bar on top of the first; the primary one is the second.
        let free = rect(0, 32, 3840, 1048);
        let second = rect(1920, 0, 1920, 1080);
        assert_eq!(overlap(second, free), Some(rect(1920, 32, 1920, 1048)));
        assert_eq!(
            overlap(rect(0, 0, 1920, 1080), free),
            Some(rect(0, 32, 1920, 1048))
        );
        assert_eq!(overlap(second, rect(0, 0, 1920, 1080)), None);
    }

    #[test]
    fn only_hyprland_leaves_dragging_to_the_app() {
        assert!(ignores_drags(b"Hyprland :D"), "what 0.57 calls itself");
        assert!(ignores_drags(b"Hyprland"));
        for other in ["GNOME Shell", "KWin", "wlroots wm", ""] {
            assert!(!ignores_drags(other.as_bytes()), "{other}");
        }
    }

    #[test]
    fn a_window_is_hidden_when_minimised_or_on_another_workspace() {
        let none = (None, None);
        assert!(shown(false, None, none), "a window manager that says nothing");
        assert!(shown(false, Some(1), (Some(0), Some(0))));
        assert!(!shown(true, Some(1), (Some(0), Some(0))));
        assert!(!shown(false, Some(ICONIC), none));
        assert!(!shown(false, Some(1), (Some(1), Some(0))));
        assert!(
            shown(false, Some(1), (Some(EVERY_DESKTOP), Some(2))),
            "on every workspace"
        );
        assert!(shown(false, Some(1), (Some(1), None)));
    }

    #[test]
    fn the_x_servers_clock_runs() {
        let Ok(server) = X11::open() else {
            eprintln!("skipping: no X server");
            return;
        };
        let before = server.time().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        let passed = server.time().unwrap().wrapping_sub(before);
        assert!((25..5000).contains(&passed), "{passed} ms");
    }

    #[test]
    fn the_screen_is_known_wherever_there_is_an_x_server() {
        match (screen(), work_area()) {
            (Ok(screen), Ok(work)) => {
                assert!(screen.width > 0 && screen.height > 0);
                assert_eq!(overlap(screen, work), Some(work), "{work:?} is not in {screen:?}");
            }
            (Err(e), _) | (_, Err(e)) => eprintln!("skipping: {e}"),
        }
    }
}
