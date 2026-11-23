//! Fonts and shaped text: the embedded Ubuntu Sans, a cache of shaped lines, and measurement for the canvas.
//! CPU only; the renderer turns the shaped lines into glyph quads.

use crate::canvas::{TextMeasure, TextMetrics};
use glyphon::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache, fontdb};
use std::collections::HashMap;

/// Ubuntu Sans Regular, embedded (Ubuntu Font Licence 1.0, text in `assets/fonts/UbuntuSans-LICENCE.txt`).
const UBUNTU_SANS: &[u8] = include_bytes!("../assets/fonts/UbuntuSans-Regular.ttf");

/// Fonts tried in order. The embedded Ubuntu Sans comes first; the system font is a fallback in case the
/// embedded data cannot be parsed.
const FONT_FAMILIES: [&str; 2] = ["Ubuntu Sans", "Segoe UI"];

/// Height of a lower-case `d` in ems, used when it cannot be measured.
const DEFAULT_ASCENT_EM: f32 = 0.72;
/// A cached line that was not drawn for this many frames is dropped.
const KEEP_FRAMES: u64 = 120;

/// A shaped line and its size.
pub(crate) struct Shaped {
    /// The shaped text.
    pub(crate) buffer: Buffer,
    metrics: TextMetrics,
    used: u64,
}

/// The font system plus a cache of shaped single lines, keyed by size and text.
pub struct Fonts {
    pub(crate) font_system: FontSystem,
    pub(crate) swash: SwashCache,
    family: Option<&'static str>,
    pub(crate) cache: HashMap<u32, HashMap<String, Shaped>>,
    frame: u64,
    ascent_em: f32,
}

impl Fonts {
    /// Loads the system fonts and the embedded one (CPU work, done once).
    pub fn new() -> Self {
        Self::with(FontSystem::new())
    }

    /// Only the embedded font: quicker to set up, and the same on every machine (for tests).
    pub fn embedded_only() -> Self {
        Self::with(FontSystem::new_with_locale_and_db(
            String::from("en-US"),
            fontdb::Database::new(),
        ))
    }

    fn with(mut font_system: FontSystem) -> Self {
        font_system.db_mut().load_font_data(UBUNTU_SANS.to_vec());
        let family = FONT_FAMILIES.into_iter().find(|wanted| {
            font_system
                .db()
                .faces()
                .any(|face| face.families.iter().any(|(name, _)| name == wanted))
        });
        let mut fonts = Self {
            font_system,
            swash: SwashCache::new(),
            family,
            cache: HashMap::new(),
            frame: 0,
            ascent_em: DEFAULT_ASCENT_EM,
        };
        fonts.ascent_em = fonts.measure_ascent().unwrap_or(DEFAULT_ASCENT_EM);
        fonts
    }

    /// Name of the font family in use, for logs ("default" when neither preferred family is installed).
    pub fn family(&self) -> &'static str {
        self.family.unwrap_or("default")
    }

    /// Height of a lower-case `d` in ems. Processing takes the same glyph as a font's ascent, and centres
    /// text vertically by it.
    pub fn ascent_em(&self) -> f32 {
        self.ascent_em
    }

    /// Shapes one line at `px` pixels. `room` is the width available; lines are not meant to wrap.
    pub(crate) fn shape_line(&mut self, text: &str, px: f32, room: f32) -> Buffer {
        let mut buffer = Buffer::new(&mut self.font_system, Metrics::new(px, px * 1.25));
        buffer.set_size(Some(room.max(1.0)), None);
        let family = self.family.map_or(Family::SansSerif, Family::Name);
        buffer.set_text(text, &Attrs::new().family(family), Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.font_system, false);
        buffer
    }

    /// Rasterises a `d` and reads how far it rises above the baseline.
    fn measure_ascent(&mut self) -> Option<f32> {
        const PX: f32 = 200.0;
        let buffer = self.shape_line("d", PX, PX * 4.0);
        let key = buffer
            .layout_runs()
            .next()
            .and_then(|run| run.glyphs.first().map(|g| g.physical((0.0, 0.0), 1.0).cache_key))?;
        let top = self
            .swash
            .get_image_uncached(&mut self.font_system, key)?
            .placement
            .top;
        let em = top as f32 / PX;
        (0.3..1.2).contains(&em).then_some(em)
    }

    /// Makes sure `text` at `px` is shaped and marks it as used in this frame.
    fn ensure(&mut self, text: &str, px: u32) -> TextMetrics {
        let frame = self.frame;
        if let Some(found) = self.cache.get_mut(&px).and_then(|m| m.get_mut(text)) {
            found.used = frame;
            return found.metrics;
        }
        let size = px as f32;
        // Wide enough that no label ever wraps.
        let buffer = self.shape_line(text, size, 16_384.0);
        let (width, baseline) = buffer
            .layout_runs()
            .next()
            .map_or((0.0, size), |run| (run.line_w, run.line_y));
        let metrics = TextMetrics {
            width,
            baseline,
            ascent: self.ascent_em * size,
        };
        self.cache.entry(px).or_default().insert(
            text.to_string(),
            Shaped {
                buffer,
                metrics,
                used: frame,
            },
        );
        metrics
    }

    /// The shaped line for `text` at `px`, shaping it now if it is not cached.
    pub(crate) fn shaped(&mut self, text: &str, px: u32) -> Option<&Buffer> {
        self.ensure(text, px);
        self.cached(text, px)
    }

    /// The shaped line for `text` at `px` if it is in the cache.
    pub(crate) fn cached(&self, text: &str, px: u32) -> Option<&Buffer> {
        self.cache.get(&px).and_then(|m| m.get(text)).map(|s| &s.buffer)
    }

    /// Ends a frame: lines that have not been used for a while are forgotten.
    pub fn end_frame(&mut self) {
        self.frame += 1;
        let frame = self.frame;
        for lines in self.cache.values_mut() {
            lines.retain(|_, s| frame - s.used <= KEEP_FRAMES);
        }
        self.cache.retain(|_, lines| !lines.is_empty());
    }

    /// Number of cached lines.
    pub fn cached_lines(&self) -> usize {
        self.cache.values().map(HashMap::len).sum()
    }
}

impl Default for Fonts {
    fn default() -> Self {
        Self::new()
    }
}

impl TextMeasure for Fonts {
    fn measure(&mut self, text: &str, px: u32) -> TextMetrics {
        self.ensure(text, px)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_font_is_found_by_name() {
        let fonts = Fonts::embedded_only();
        assert_eq!(fonts.family(), FONT_FAMILIES[0]);
    }

    #[test]
    fn ascent_is_measured_from_the_letter_d() {
        let fonts = Fonts::embedded_only();
        let em = fonts.ascent_em();
        // An ascender is taller than the x-height and shorter than the em square.
        assert!((0.6..0.9).contains(&em), "ascent {em}");
        assert_ne!(em, DEFAULT_ASCENT_EM, "the fallback was used");
    }

    #[test]
    fn wider_text_measures_wider_and_scales_with_size() {
        let mut fonts = Fonts::embedded_only();
        let short = fonts.measure("cpu1  5%", 14);
        let long = fonts.measure("cpu11  100%", 14);
        assert!(short.width > 20.0 && long.width > short.width);
        let double = fonts.measure("cpu1  5%", 28);
        assert!((double.width / short.width - 2.0).abs() < 0.05);
        assert!(short.baseline > 0.0 && short.baseline < 14.0 * 1.25);
        assert!((short.ascent - fonts.ascent_em() * 14.0).abs() < 1e-4);
    }

    #[test]
    fn unused_lines_are_dropped_after_a_while() {
        let mut fonts = Fonts::embedded_only();
        fonts.measure("stale", 14);
        for _ in 0..=KEEP_FRAMES {
            fonts.measure("fresh", 14);
            fonts.end_frame();
        }
        assert_eq!(fonts.cached_lines(), 1);
        assert!(fonts.cached("fresh", 14).is_some() && fonts.cached("stale", 14).is_none());
    }
}
