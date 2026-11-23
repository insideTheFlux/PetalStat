//! Themes are compiled in and mirror `reference/Theme.pde`. The registry is a static list (no reflection).

pub mod bloom;
pub mod frames;
pub(crate) mod noise;
pub mod ridge;

use crate::canvas::Canvas;
use crate::snapshot::Snapshot;
use crate::topology::Topology;

/// Id of the theme used when none is requested or the id is unknown.
pub const DEFAULT_THEME: &str = "bloom";

/// Animation steps per second. The original animates once per frame at Processing's 60 frames per second;
/// here the steps are counted from the clock instead, so the motion is the same on any display.
pub const TICK_HZ: f64 = 60.0;

/// What a theme is given for one frame.
#[derive(Debug, Clone, Copy)]
pub struct Frame<'a> {
    /// Machine layout.
    pub topology: &'a Topology,
    /// Latest readings. Missing sensors are `NaN`.
    pub snapshot: &'a Snapshot,
    /// True in the small overlay window: drop labels and fine detail.
    pub compact: bool,
    /// Animation steps (1/60 s each) to advance before drawing. Zero while paused.
    pub ticks: u32,
    /// The user paused the animation (P key).
    pub paused: bool,
}

/// Shared colour for display slot `slot` (HSB hue, 0..360): hues sweep teal, violet, magenta, amber by
/// physical core, and the second thread of a core is nudged so siblings read as a pair. Every theme colours a
/// given thread the same way.
pub fn thread_hue(topology: &Topology, slot: usize) -> f32 {
    let Some(&cpu) = topology.display_order.get(slot) else {
        return 170.0;
    };
    let core = topology.core_rank.get(cpu).copied().unwrap_or(0);
    let sweep = if topology.core_count > 1 {
        core as f32 / (topology.core_count - 1) as f32
    } else {
        0.0
    };
    let nudge = if topology.is_sibling_slot(slot) { 12.0 } else { 0.0 };
    (170.0 + 220.0 * sweep + nudge) % 360.0
}

/// A theme draws the whole window from the latest snapshot.
pub trait Theme: Send {
    /// Stable key used in settings and `--theme=<id>`, for example `"bloom"`.
    fn id(&self) -> &'static str;
    /// Label for the menu and HUD, for example `"Bloom"`.
    fn name(&self) -> &'static str;
    /// Called when the theme becomes active; allocate buffers here.
    fn start(&mut self) {}
    /// Called when another theme takes over; drop large buffers here.
    fn stop(&mut self) {}
    /// Suspend or resume background work (window hidden or minimised).
    fn set_suspended(&mut self, _suspended: bool) {}
    /// Called after a hidden or paused interval so animation clocks skip the gap.
    fn resume(&mut self) {}
    /// Draw one frame into `canvas`, advancing the animation by `frame.ticks` steps first.
    fn draw(&mut self, frame: &Frame<'_>, canvas: &mut Canvas<'_>);
    /// Optional one-line HUD hint.
    fn legend(&self) -> String {
        String::new()
    }
    /// Optional theme-specific keys as "K label" for the HUD help line.
    fn key_help(&self) -> &'static str {
        ""
    }
    /// Keys the app does not use itself are passed on here.
    fn key(&mut self, _k: char) {}
}

/// Ids and names of every theme, default first then alphabetical (as the original sorts them).
pub fn list() -> Vec<(&'static str, &'static str)> {
    let mut all: Vec<(&'static str, &'static str)> =
        instantiate_all().iter().map(|t| (t.id(), t.name())).collect();
    all.sort_by(|a, b| {
        (b.0 == DEFAULT_THEME)
            .cmp(&(a.0 == DEFAULT_THEME))
            .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
    });
    all
}

/// Creates the theme with this id; unknown ids fall back to the default. A saved `orchid` (the theme Lotus replaced)
/// opens Lotus.
pub fn create(id: &str) -> Box<dyn Theme> {
    let id = if id == "orchid" { "lotus" } else { id };
    let mut all = instantiate_all();
    match all.iter().position(|t| t.id() == id) {
        Some(i) => all.swap_remove(i),
        None => Box::new(bloom::BloomTheme::default()),
    }
}

fn instantiate_all() -> Vec<Box<dyn Theme>> {
    vec![
        Box::new(bloom::BloomTheme::default()),
        Box::new(frames::FrameSequenceTheme::new(frames::LOTUS)),
        Box::new(frames::FrameSequenceTheme::new(frames::PLUMERIA)),
        Box::new(ridge::RidgeTheme::default()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_theme_is_listed_first() {
        assert_eq!(list().first().map(|t| t.0), Some(DEFAULT_THEME));
    }

    #[test]
    fn thread_hues_sweep_by_core_and_nudge_the_sibling() {
        use crate::topology::CoreId;
        let cores: Vec<CoreId> = (0..6)
            .map(|i| CoreId {
                package: 0,
                core: i / 2,
            })
            .collect();
        let t = Topology::from_cores(&cores, "x");
        let hues: Vec<f32> = (0..6).map(|slot| thread_hue(&t, slot)).collect();
        // Three cores: 170, 280 and 390 (= 30 after wrapping); siblings are 12 degrees on.
        assert_eq!(hues, vec![170.0, 182.0, 280.0, 292.0, 30.0, 42.0]);
        // A slot that does not exist gets the first hue instead of a panic.
        assert_eq!(thread_hue(&t, 99), 170.0);
        let single = Topology::from_cores(&[CoreId { package: 0, core: 0 }], "x");
        assert_eq!(thread_hue(&single, 0), 170.0);
    }

    #[test]
    fn unknown_id_falls_back_to_default() {
        assert_eq!(create("nope").id(), DEFAULT_THEME);
        assert_eq!(create("bloom").name(), "Bloom");
    }
}
