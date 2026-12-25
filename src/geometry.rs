//! Window sizes and positions, ported from `reference/NormalWindow.pde` and `reference/Overlay.pde`: the rules
//! for first launch, clamping, and the two small properties files (`window.properties` for the normal window,
//! `overlay.properties` for the overlay). All pure except [`GeometryStore`]'s file access, and nothing can fail
//! the app: unreadable or nonsense files mean defaults.

use crate::settings::{lookup, parse_pairs};
use std::path::{Path, PathBuf};

/// A rectangle on the desktop, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    /// Left edge.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// Width.
    pub width: i32,
    /// Height.
    pub height: i32,
}

/// Size of the normal window the first time: 1280 x 820, scaled down so it fills at most 80 % of the work area.
const DEFAULT_SIZE: (f32, f32) = (1280.0, 820.0);
/// Room left for borders, the title bar and some desktop around the normal window.
const MARGIN: (i32, i32) = (48, 80);
/// Smallest sizes the normal window may be given.
pub const MIN_NORMAL: (i32, i32) = (320, 240);
/// Smallest overlay side in pixels.
pub const MIN_OVERLAY: i32 = 160;
/// File (in the settings directory) holding the normal window's size.
pub const WINDOW_FILE: &str = "window.properties";
/// File (in the settings directory) holding the overlay's position and size.
pub const OVERLAY_FILE: &str = "overlay.properties";

/// Normal-window size (inner size, pixels).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NormalGeometry {
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

impl NormalGeometry {
    /// From saved properties text (missing or bad values use the first-launch default), fitted to `work`.
    pub fn parse(text: &str, work: Rect) -> Self {
        Self::parse_scaled(text, work, 1.0)
    }

    /// Like [`NormalGeometry::parse`] for a screen whose Windows scaling is `dpi` (1.0 = 100 %, 2.0 = 200 %): the
    /// first-launch size is 1280 x 820 *logical* units, so it grows with the scaling, as the original's does.
    pub fn parse_scaled(text: &str, work: Rect, dpi: f32) -> Self {
        let dpi = if dpi.is_finite() && dpi > 0.0 {
            dpi.clamp(0.5, 8.0)
        } else {
            1.0
        };
        let pairs = parse_pairs(text);
        let saved = |key: &str| {
            lookup(&pairs, key)
                .and_then(|v| v.parse::<i32>().ok())
                .filter(|v| *v > 0)
        };
        let wide = DEFAULT_SIZE.0 * dpi;
        let tall = DEFAULT_SIZE.1 * dpi;
        let scale = 1.0f32.min((work.width as f32 * 0.8 / wide).min(work.height as f32 * 0.8 / tall));
        let default = ((wide * scale).round() as i32, (tall * scale).round() as i32);
        let (max_w, max_h) = ((work.width - MARGIN.0).max(1), (work.height - MARGIN.1).max(1));
        let fit = |value: i32, min: i32, max: i32| value.clamp(min.min(max), max) as u32;
        Self {
            width: fit(saved("width").unwrap_or(default.0), MIN_NORMAL.0, max_w),
            height: fit(saved("height").unwrap_or(default.1), MIN_NORMAL.1, max_h),
        }
    }

    /// The properties text for this size.
    pub fn to_text(self) -> String {
        format!(
            "#PetalStat normal window size\nwidth={}\nheight={}\n",
            self.width, self.height
        )
    }

    /// Where the window goes: centred sideways, a little above the middle (never closer than 40 px to the top).
    pub fn position(self, work: Rect) -> (i32, i32) {
        (
            work.x + (work.width - self.width as i32) / 2,
            work.y + 40.max((work.height - self.height as i32) / 2),
        )
    }
}

/// Overlay window: a square at an optional saved position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayGeometry {
    /// Left edge, if saved.
    pub x: Option<i32>,
    /// Top edge, if saved.
    pub y: Option<i32>,
    /// Side length.
    pub size: i32,
}

/// Largest overlay side for a screen `height` pixels tall: half of it.
pub fn max_overlay(height: i32) -> i32 {
    MIN_OVERLAY.max(height / 2)
}

impl OverlayGeometry {
    /// From saved properties text; the default size is 15 % of the screen height so it suits any screen.
    pub fn parse(text: &str, screen: Rect) -> Self {
        let pairs = parse_pairs(text);
        let number = |key: &str| lookup(&pairs, key).and_then(|v| v.parse::<i32>().ok());
        let size = number("size")
            .filter(|s| *s > 0)
            .unwrap_or((screen.height as f32 * 0.15).round() as i32);
        Self {
            x: number("x"),
            y: number("y"),
            size: size.clamp(MIN_OVERLAY, max_overlay(screen.height)),
        }
    }

    /// The properties text for this geometry. An unset position is left out.
    pub fn to_text(self) -> String {
        let mut text = String::from("#PetalStat overlay geometry\n");
        if let (Some(x), Some(y)) = (self.x, self.y) {
            text.push_str(&format!("x={x}\ny={y}\n"));
        }
        text.push_str(&format!("size={}\n", self.size));
        text
    }

    /// Top left corner: the saved one, or the top right of the screen just below a top bar.
    pub fn position(self, screen: Rect) -> (i32, i32) {
        let margin = (self.size as f32 * 0.08).round() as i32;
        (
            self.x.unwrap_or(screen.x + screen.width - self.size - margin),
            self.y
                .unwrap_or(screen.y + margin + (screen.height as f32 * 0.03).round() as i32),
        )
    }

    /// The size after scrolling `lines` wheel notches (up = positive = bigger), kept within limits. One notch is
    /// 1 % of the screen height.
    pub fn resized(self, lines: f32, screen: Rect) -> Self {
        let step = (screen.height as f32 * 0.01).round();
        let size = (self.size as f32 + lines * step).round() as i32;
        Self {
            size: size.clamp(MIN_OVERLAY, max_overlay(screen.height)),
            ..self
        }
    }
}

/// The two geometry files inside the settings directory.
#[derive(Debug, Clone)]
pub struct GeometryStore {
    dir: PathBuf,
}

/// Files larger than this are treated as corrupt.
const MAX_BYTES: u64 = 4 * 1024;

impl GeometryStore {
    /// Files live in `dir`.
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_path_buf(),
        }
    }

    fn read(&self, name: &str) -> String {
        let path = self.dir.join(name);
        match std::fs::metadata(&path) {
            Ok(m) if m.is_file() && m.len() <= MAX_BYTES => std::fs::read(&path)
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default(),
            _ => String::new(),
        }
    }

    fn write(&self, name: &str, text: &str) -> Result<(), String> {
        let path = self.dir.join(name);
        std::fs::create_dir_all(&self.dir)
            .and_then(|()| std::fs::write(&path, text))
            .map_err(|e| format!("could not save {}: {e}", path.display()))
    }

    /// The saved normal-window size (or the default), fitted to `work`.
    pub fn load_normal(&self, work: Rect) -> NormalGeometry {
        NormalGeometry::parse(&self.read(WINDOW_FILE), work)
    }

    /// True when a normal-window size has been saved (so the first-launch default no longer applies).
    pub fn has_saved_normal(&self) -> bool {
        !self.read(WINDOW_FILE).trim().is_empty()
    }

    /// Saves the normal-window size.
    pub fn save_normal(&self, g: NormalGeometry) -> Result<(), String> {
        self.write(WINDOW_FILE, &g.to_text())
    }

    /// The saved overlay geometry (or the defaults).
    pub fn load_overlay(&self, screen: Rect) -> OverlayGeometry {
        OverlayGeometry::parse(&self.read(OVERLAY_FILE), screen)
    }

    /// Saves the overlay geometry.
    pub fn save_overlay(&self, g: OverlayGeometry) -> Result<(), String> {
        self.write(OVERLAY_FILE, &g.to_text())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HD: Rect = Rect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1040,
    };

    #[test]
    fn first_launch_is_1280_by_820_when_the_screen_allows_it() {
        let g = NormalGeometry::parse("", HD);
        assert_eq!((g.width, g.height), (1280, 820));
        // A small screen scales it down to 80 % of the work area (keeping the proportions).
        let small = Rect {
            x: 0,
            y: 0,
            width: 1024,
            height: 728,
        };
        let g = NormalGeometry::parse("", small);
        assert_eq!((g.width, g.height), (819, 525));
    }

    #[test]
    fn saved_sizes_are_used_clamped_and_bad_values_fall_back() {
        let g = |text: &str| NormalGeometry::parse(text, HD);
        assert_eq!(
            (
                g("width=900\nheight=700").width,
                g("width=900\nheight=700").height
            ),
            (900, 700)
        );
        // Too big for the work area (minus the margin for borders), too small for a usable window.
        assert_eq!(
            g("width=99999\nheight=99999"),
            NormalGeometry {
                width: 1872,
                height: 960
            }
        );
        assert_eq!(
            g("width=10\nheight=10"),
            NormalGeometry {
                width: 320,
                height: 240
            }
        );
        // Garbage, zero and negative values mean the default.
        for bad in [
            "width=abc\nheight=",
            "width=0\nheight=-5",
            "garbage",
            "\u{0}\u{1}",
        ] {
            assert_eq!(
                g(bad),
                NormalGeometry {
                    width: 1280,
                    height: 820
                },
                "{bad:?}"
            );
        }
        // A tiny work area never produces a zero size.
        let tiny = Rect {
            x: 0,
            y: 0,
            width: 10,
            height: 10,
        };
        let t = NormalGeometry::parse("width=500", tiny);
        assert!(t.width >= 1 && t.height >= 1);
    }

    #[test]
    fn the_first_launch_size_grows_with_the_windows_scaling() {
        let uhd = Rect {
            x: 0,
            y: 0,
            width: 3840,
            height: 2080,
        };
        let size = |dpi: f32| {
            let g = NormalGeometry::parse_scaled("", uhd, dpi);
            (g.width, g.height)
        };
        // 1280 x 820 logical units: 100 % -> 1280 x 820, 150 % -> 1920 x 1230, 200 % -> 2560 x 1640 pixels.
        assert_eq!(size(1.0), (1280, 820));
        assert_eq!(size(1.5), (1920, 1230));
        assert_eq!(size(2.0), (2560, 1640));
        // Never more than 80 % of the work area, and silly scale factors fall back to 100 %.
        assert_eq!(size(4.0), (2597, 1664));
        assert_eq!(size(f32::NAN), (1280, 820));
        assert_eq!(size(-3.0), (1280, 820));
        // A saved size wins over the scaling.
        assert_eq!(
            NormalGeometry::parse_scaled("width=900\nheight=700", uhd, 2.0).width,
            900
        );
    }

    #[test]
    fn the_store_knows_whether_a_size_was_saved() {
        let dir = std::env::temp_dir().join(format!("petalstat-geometry-saved-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = GeometryStore::new(&dir);
        assert!(!store.has_saved_normal());
        store
            .save_normal(NormalGeometry {
                width: 700,
                height: 500,
            })
            .unwrap();
        assert!(store.has_saved_normal());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_normal_window_is_centred_a_little_above_the_middle() {
        let g = NormalGeometry {
            width: 1280,
            height: 820,
        };
        assert_eq!(g.position(HD), (320, 110));
        // A window as tall as the work area still starts 40 px down.
        let tall = NormalGeometry {
            width: 800,
            height: 1000,
        };
        assert_eq!(tall.position(HD).1, 40);
        let offset = Rect { x: 100, y: 30, ..HD };
        assert_eq!(g.position(offset), (420, 140));
    }

    #[test]
    fn size_text_round_trips() {
        let g = NormalGeometry {
            width: 1111,
            height: 777,
        };
        assert_eq!(NormalGeometry::parse(&g.to_text(), HD), g);
    }

    #[test]
    fn overlay_defaults_follow_the_screen_and_saved_values_are_clamped() {
        let screen = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let d = OverlayGeometry::parse("", screen);
        assert_eq!((d.x, d.y, d.size), (None, None, 162));
        // Top right corner, below a top bar: margin 8 % of the size, 3 % of the screen height down.
        assert_eq!(d.position(screen), (1920 - 162 - 13, 13 + 32));
        assert_eq!(OverlayGeometry::parse("size=50", screen).size, 160);
        assert_eq!(OverlayGeometry::parse("size=5000", screen).size, 540);
        let saved = OverlayGeometry::parse("x=-300\ny=40\nsize=300", screen);
        assert_eq!((saved.x, saved.y, saved.size), (Some(-300), Some(40), 300));
        assert_eq!(saved.position(screen), (-300, 40));
        // Screens so small that half the height is under the minimum still allow the minimum.
        let tiny = Rect {
            height: 200,
            ..screen
        };
        assert_eq!(OverlayGeometry::parse("size=1000", tiny).size, 160);
    }

    #[test]
    fn scrolling_resizes_in_one_percent_of_the_screen_height_steps() {
        let screen = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let g = OverlayGeometry {
            x: None,
            y: None,
            size: 300,
        };
        assert_eq!(g.resized(1.0, screen).size, 311);
        assert_eq!(g.resized(-2.0, screen).size, 278);
        assert_eq!(g.resized(1000.0, screen).size, 540);
        assert_eq!(g.resized(-1000.0, screen).size, 160);
        // A NaN from a broken input device is treated as no movement at all, within limits.
        assert_eq!(g.resized(f32::NAN, screen).size, 160);
    }

    #[test]
    fn overlay_text_round_trips_and_leaves_out_an_unset_position() {
        let screen = HD;
        let g = OverlayGeometry {
            x: Some(10),
            y: Some(20),
            size: 250,
        };
        assert_eq!(OverlayGeometry::parse(&g.to_text(), screen), g);
        let unset = OverlayGeometry {
            x: None,
            y: None,
            size: 250,
        };
        assert!(!unset.to_text().contains("x="));
        assert_eq!(OverlayGeometry::parse(&unset.to_text(), screen), unset);
    }

    #[test]
    fn the_store_reads_writes_and_survives_garbage() {
        let dir = std::env::temp_dir().join(format!("petalstat-geometry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = GeometryStore::new(&dir);
        // Nothing saved yet: defaults, and no directory is created by reading.
        assert_eq!(
            store.load_normal(HD),
            NormalGeometry {
                width: 1280,
                height: 820
            }
        );
        assert!(!dir.exists());
        store
            .save_normal(NormalGeometry {
                width: 700,
                height: 500,
            })
            .unwrap();
        store
            .save_overlay(OverlayGeometry {
                x: Some(5),
                y: Some(6),
                size: 200,
            })
            .unwrap();
        assert_eq!(
            store.load_normal(HD),
            NormalGeometry {
                width: 700,
                height: 500
            }
        );
        assert_eq!(store.load_overlay(HD).size, 200);
        // A huge or non-UTF-8 file is treated as corrupt.
        std::fs::write(dir.join("window.properties"), vec![b'x'; 100_000]).unwrap();
        assert_eq!(
            store.load_normal(HD),
            NormalGeometry {
                width: 1280,
                height: 820
            }
        );
        std::fs::write(dir.join("overlay.properties"), [0xff, 0xfe, 0x00]).unwrap();
        assert_eq!(store.load_overlay(HD).x, None);
        // A directory that cannot be created is reported, not a panic.
        let blocked = GeometryStore::new(&dir.join("window.properties").join("sub"));
        assert!(
            blocked
                .save_normal(NormalGeometry { width: 1, height: 1 })
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
