//! The window's shell behaviour apart from drawing: where and how big the window opens, saving its size and
//! position, and the overlay's drag-to-move and scroll-to-resize. Pure state machines driven by the window
//! events, so they are tested without a window.

use crate::geometry::{GeometryStore, NormalGeometry, OverlayGeometry, Rect};
use crate::platform::Platform;
use std::time::{Duration, Instant};
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::window::{Window, WindowAttributes, WindowLevel};

/// A resize is saved this long after the last change, so dragging a window edge writes the file once.
const SAVE_DELAY: Duration = Duration::from_millis(400);
/// Screen assumed when the OS will not say: a common desktop.
const FALLBACK_SCREEN: Rect = Rect {
    x: 0,
    y: 0,
    width: 1920,
    height: 1080,
};
/// Pixels of a smooth-scrolling wheel that count as one notch.
const PIXELS_PER_NOTCH: f64 = 50.0;

/// Window geometry and the overlay's mouse handling.
#[derive(Debug)]
pub(super) struct Shell {
    overlay: bool,
    store: Option<GeometryStore>,
    screen: Rect,
    work: Rect,
    normal: NormalGeometry,
    /// A normal-window size was saved: the first-launch default (which depends on the screen's scaling) is not used.
    normal_saved: bool,
    overlay_geometry: OverlayGeometry,
    /// A normal-window size waiting to be saved, with the time it last changed.
    pending: Option<(Instant, NormalGeometry)>,
    /// Cursor position inside the window at the last event.
    cursor: Option<(f64, f64)>,
    /// Cursor position where the drag started; `Some` while the left button is down in the overlay.
    drag_from: Option<(f64, f64)>,
    /// The overlay moved or was resized since it was last saved.
    overlay_dirty: bool,
    /// The user has taken hold of the overlay. Until then, it is the window system that puts it somewhere.
    overlay_held: bool,
    /// When the window system last said that it moved the overlay for the user; saved once it stays put.
    overlay_moved_at: Option<Instant>,
}

impl Shell {
    /// Reads the saved geometry. Anything the OS or the files cannot tell gives defaults.
    pub(super) fn new(platform: &dyn Platform, overlay: bool) -> Self {
        let store = platform.settings_dir().ok().map(|dir| GeometryStore::new(&dir));
        let screen = platform.screen().unwrap_or(FALLBACK_SCREEN);
        let work = platform.work_area().unwrap_or(screen);
        Self::with(store, screen, work, overlay)
    }

    fn with(store: Option<GeometryStore>, screen: Rect, work: Rect, overlay: bool) -> Self {
        let normal_saved = store.as_ref().is_some_and(GeometryStore::has_saved_normal);
        let normal = store
            .as_ref()
            .map_or_else(|| NormalGeometry::parse("", work), |s| s.load_normal(work));
        let overlay_geometry = store
            .as_ref()
            .map_or_else(|| OverlayGeometry::parse("", screen), |s| s.load_overlay(screen));
        Self {
            overlay,
            store,
            screen,
            work,
            normal,
            normal_saved,
            overlay_geometry,
            pending: None,
            cursor: None,
            drag_from: None,
            overlay_dirty: false,
            overlay_held: false,
            overlay_moved_at: None,
        }
    }

    /// Reads the saved geometry anew for this screen, when it only became known later.
    pub(super) fn use_screen(&mut self, screen: Rect) {
        *self = Self::with(self.store.take(), screen, screen, self.overlay);
    }

    /// True in overlay mode.
    pub(super) fn is_overlay(&self) -> bool {
        self.overlay
    }

    /// How the window is created.
    pub(super) fn attributes(&self, dpi: f64) -> WindowAttributes {
        let base = super::desktop::dress(Window::default_attributes().with_visible(true), self.overlay, dpi);
        if self.overlay {
            let size = u32::try_from(self.overlay_geometry.size).unwrap_or(160);
            let (x, y) = self.overlay_geometry.position(self.screen);
            base.with_title(format!("{} Overlay", crate::APP_NAME))
                .with_decorations(false)
                .with_resizable(false)
                .with_inner_size(PhysicalSize::new(size, size))
                .with_position(PhysicalPosition::new(x, y))
                .with_window_level(WindowLevel::AlwaysOnTop)
        } else {
            // Until a size has been saved, the first-launch size follows the screen's scaling.
            let normal = if self.normal_saved {
                self.normal
            } else {
                NormalGeometry::parse_scaled("", self.work, dpi as f32)
            };
            let (x, y) = normal.position(self.work);
            base.with_title(crate::APP_NAME)
                .with_inner_size(PhysicalSize::new(normal.width, normal.height))
                .with_position(PhysicalPosition::new(x, y))
        }
    }

    /// The normal window was resized (inner size in pixels). Minimised windows report zero and are ignored.
    pub(super) fn resized(&mut self, width: u32, height: u32, now: Instant) {
        if self.overlay || width == 0 || height == 0 {
            return;
        }
        let g = NormalGeometry { width, height };
        if g != self.normal || self.pending.is_some() {
            self.pending = Some((now, g));
        }
    }

    /// Saves a pending size or place once it has been still for a moment (or at once with `force`). Returns a message
    /// when saving failed.
    pub(super) fn save_due(&mut self, now: Instant, force: bool) -> Option<String> {
        let still = |since: Instant| force || now.saturating_duration_since(since) >= SAVE_DELAY;
        if self.overlay_moved_at.is_some_and(still) {
            return self.save_overlay();
        }
        let mut message = None;
        if let Some((changed, g)) = self.pending
            && still(changed)
        {
            self.pending = None;
            self.normal = g;
            if let Some(store) = &self.store {
                message = store.save_normal(g).err();
            }
        }
        message
    }

    /// The pointer moved. While the overlay is being dragged, returns how far the window should move.
    pub(super) fn cursor_moved(&mut self, x: f64, y: f64) -> Option<(i32, i32)> {
        self.cursor = Some((x, y));
        let (fx, fy) = self.drag_from?;
        let delta = ((x - fx).round() as i32, (y - fy).round() as i32);
        // The window moves under the pointer, so the grab offset stays constant.
        (delta != (0, 0)).then_some(delta)
    }

    /// The left button went down (overlay: starts a drag).
    pub(super) fn pressed(&mut self) {
        if self.overlay {
            self.drag_from = self.cursor;
        }
    }

    /// The left button went up. Returns true when the overlay was moved and its geometry should be saved.
    pub(super) fn released(&mut self) -> bool {
        self.drag_from = None;
        std::mem::take(&mut self.overlay_dirty) && self.overlay
    }

    /// Notes that the overlay window now sits at `(x, y)`.
    pub(super) fn overlay_moved(&mut self, x: i32, y: i32) {
        if self.overlay {
            self.overlay_geometry.x = Some(x);
            self.overlay_geometry.y = Some(y);
            self.overlay_dirty = true;
        }
    }

    /// The user takes hold of the overlay, and the window system moves it from here on. True for the overlay.
    pub(super) fn hold(&mut self) -> bool {
        self.overlay_held |= self.overlay;
        self.overlay
    }

    /// The window system says that the window now sits at `(x, y)`.
    pub(super) fn moved(&mut self, x: i32, y: i32, now: Instant) {
        if self.overlay_held {
            self.overlay_moved(x, y);
            self.overlay_moved_at = Some(now);
        }
    }

    /// The wheel turned by `notches` (up is positive). Returns the new overlay side in pixels when it changed.
    pub(super) fn wheel(&mut self, notches: f32) -> Option<u32> {
        if !self.overlay {
            return None;
        }
        let next = self.overlay_geometry.resized(notches, self.screen);
        if next.size == self.overlay_geometry.size {
            return None;
        }
        self.overlay_geometry = next;
        self.overlay_dirty = true;
        u32::try_from(next.size).ok()
    }

    /// Whether the overlay reacts to this key. It ignores nearly all of them: it takes focus when it opens, often
    /// at login while the user is typing, and a stray key must not do anything. `N` only changes the theme.
    pub(super) fn overlay_accepts(key: char) -> bool {
        key == 'n'
    }

    /// Pixels of a smooth-scrolling wheel as notches.
    pub(super) fn pixels_to_notches(pixels: f64) -> f32 {
        (pixels / PIXELS_PER_NOTCH) as f32
    }

    /// Saves the overlay geometry now. Returns a message when saving failed.
    pub(super) fn save_overlay(&mut self) -> Option<String> {
        self.overlay_dirty = false;
        self.overlay_moved_at = None;
        let store = self.store.as_ref()?;
        store.save_overlay(self.overlay_geometry).err()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };

    fn temp_store(name: &str) -> (GeometryStore, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("petalstat-shell-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (GeometryStore::new(&dir), dir)
    }

    #[test]
    fn a_resize_is_saved_once_it_has_been_still_for_a_moment() {
        let (store, dir) = temp_store("resize");
        let mut shell = Shell::with(Some(store.clone()), SCREEN, SCREEN, false);
        let t0 = Instant::now();
        // Dragging an edge: many sizes in quick succession, nothing is written yet.
        for (i, w) in [900, 910, 920, 930].into_iter().enumerate() {
            shell.resized(w, 700, t0 + Duration::from_millis(i as u64 * 20));
            assert!(
                shell
                    .save_due(t0 + Duration::from_millis(i as u64 * 20), false)
                    .is_none()
            );
        }
        assert!(!dir.join("window.properties").exists());
        // Still for 400 ms: saved, with the last size.
        assert!(
            shell
                .save_due(t0 + Duration::from_millis(60 + 399), false)
                .is_none()
        );
        assert!(!dir.join("window.properties").exists());
        assert!(
            shell
                .save_due(t0 + Duration::from_millis(60 + 400), false)
                .is_none()
        );
        assert_eq!(
            store.load_normal(SCREEN),
            NormalGeometry {
                width: 930,
                height: 700
            }
        );
        // The same size again is not saved again; a minimised window (zero size) is ignored.
        shell.resized(930, 700, t0);
        shell.resized(0, 0, t0);
        let _ = std::fs::remove_file(dir.join("window.properties"));
        assert!(shell.save_due(t0 + Duration::from_secs(5), false).is_none());
        assert!(!dir.join("window.properties").exists());
        // Closing flushes a pending change at once.
        shell.resized(800, 600, t0);
        shell.save_due(t0, true);
        assert_eq!(
            store.load_normal(SCREEN),
            NormalGeometry {
                width: 800,
                height: 600
            }
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_overlay_drag_keeps_the_grab_point_under_the_pointer() {
        let mut shell = Shell::with(None, SCREEN, SCREEN, true);
        // Moving without a button down does nothing.
        assert_eq!(shell.cursor_moved(50.0, 60.0), None);
        shell.pressed();
        assert_eq!(shell.cursor_moved(50.0, 60.0), None, "no movement yet");
        // The window moves by how far the pointer moved inside it; the pointer then stays at the same
        // window position, so the next event reports movement from the original grab point again.
        assert_eq!(shell.cursor_moved(58.0, 55.0), Some((8, -5)));
        assert_eq!(shell.cursor_moved(58.0, 55.0), Some((8, -5)));
        shell.overlay_moved(100, 120);
        assert!(shell.released());
        assert_eq!(shell.cursor_moved(80.0, 80.0), None);
        // A click without moving does not need saving.
        shell.pressed();
        assert!(!shell.released());
    }

    #[test]
    fn the_place_the_window_system_moves_the_overlay_to_is_saved_once_it_stays_there() {
        let (store, dir) = temp_store("moved");
        let mut shell = Shell::with(Some(store.clone()), SCREEN, SCREEN, true);
        let t0 = Instant::now();
        let later = |ms| t0 + Duration::from_millis(ms);
        // Before the user touches it, it is the window system that puts it somewhere: not worth remembering.
        shell.moved(5, 32, t0);
        assert!(shell.save_due(later(5000), true).is_none());
        assert!(!dir.join("overlay.properties").exists());
        assert!(shell.hold());
        shell.moved(300, 200, later(5000));
        shell.moved(310, 210, later(5300));
        shell.save_due(later(5500), false);
        assert!(!dir.join("overlay.properties").exists(), "still moving");
        assert!(shell.save_due(later(5700), false).is_none());
        let saved = store.load_overlay(SCREEN);
        assert_eq!((saved.x, saved.y), (Some(310), Some(210)));
        // Closing saves at once.
        shell.moved(400, 220, later(6000));
        assert!(shell.save_due(later(6000), true).is_none());
        assert_eq!(store.load_overlay(SCREEN).x, Some(400));
        // The normal window's place is not kept.
        let mut normal = Shell::with(Some(store), SCREEN, SCREEN, false);
        assert!(!normal.hold());
        normal.moved(1, 1, t0);
        assert!(normal.overlay_moved_at.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_screen_that_becomes_known_later_is_used() {
        let mut shell = Shell::with(None, SCREEN, SCREEN, true);
        assert_eq!(shell.overlay_geometry.size, 162);
        shell.use_screen(Rect {
            height: 2160,
            width: 3840,
            ..SCREEN
        });
        assert_eq!(shell.overlay_geometry.size, 324);
        assert!(shell.is_overlay());
    }

    #[test]
    fn the_overlay_reacts_to_n_and_to_no_other_key() {
        assert!(Shell::overlay_accepts('n'));
        for key in ['a', 'h', 'p', 's', 't', ' ', 'q', '1'] {
            assert!(!Shell::overlay_accepts(key), "{key:?}");
        }
    }

    #[test]
    fn dragging_does_nothing_in_the_normal_window() {
        let mut shell = Shell::with(None, SCREEN, SCREEN, false);
        shell.cursor_moved(1.0, 1.0);
        shell.pressed();
        assert_eq!(shell.cursor_moved(40.0, 40.0), None);
        assert!(!shell.released());
        assert_eq!(shell.wheel(3.0), None);
    }

    #[test]
    fn the_wheel_resizes_the_overlay_within_limits_and_marks_it_for_saving() {
        let (store, dir) = temp_store("wheel");
        let mut shell = Shell::with(Some(store.clone()), SCREEN, SCREEN, true);
        // Default: 15 % of 1080 = 162 px; a notch is 11 px.
        assert_eq!(shell.wheel(1.0), Some(173));
        assert_eq!(shell.wheel(-1000.0), Some(160));
        assert_eq!(shell.wheel(-1.0), None, "already the smallest");
        assert_eq!(shell.wheel(1000.0), Some(540));
        assert!(shell.save_overlay().is_none());
        assert_eq!(store.load_overlay(SCREEN).size, 540);
        assert_eq!(Shell::pixels_to_notches(100.0), 2.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_first_window_follows_the_screen_scaling_and_a_saved_size_does_not() {
        use winit::dpi::Size;
        let uhd = Rect {
            x: 0,
            y: 0,
            width: 3840,
            height: 2080,
        };
        let (store, dir) = temp_store("dpi");
        let fresh = Shell::with(Some(store.clone()), uhd, uhd, false);
        let size = |s: &Shell, dpi: f64| match s.attributes(dpi).inner_size {
            Some(Size::Physical(p)) => (p.width, p.height),
            other => panic!("unexpected size {other:?}"),
        };
        assert_eq!(size(&fresh, 1.0), (1280, 820));
        assert_eq!(size(&fresh, 2.0), (2560, 1640));
        store
            .save_normal(NormalGeometry {
                width: 900,
                height: 600,
            })
            .unwrap();
        let saved = Shell::with(Some(store), uhd, uhd, false);
        assert_eq!(size(&saved, 2.0), (900, 600));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saved_geometry_is_used_when_the_window_is_created() {
        let (store, dir) = temp_store("attrs");
        store
            .save_normal(NormalGeometry {
                width: 700,
                height: 500,
            })
            .unwrap();
        store
            .save_overlay(OverlayGeometry {
                x: Some(30),
                y: Some(40),
                size: 220,
            })
            .unwrap();
        let normal = Shell::with(Some(store.clone()), SCREEN, SCREEN, false);
        let attrs = normal.attributes(1.0);
        assert_eq!(attrs.title, "PetalStat");
        assert!(attrs.decorations);
        let overlay = Shell::with(Some(store), SCREEN, SCREEN, true);
        assert!(overlay.is_overlay());
        let attrs = overlay.attributes(1.0);
        assert_eq!(attrs.title, "PetalStat Overlay");
        assert!(!attrs.decorations && !attrs.resizable);
        assert_eq!(attrs.window_level, WindowLevel::AlwaysOnTop);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
