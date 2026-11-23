//! What a running app knows, whether it draws to a window or to a file: the machine, the sampler, the active
//! theme and the HUD switches.

use crate::canvas::Canvas;
use crate::hud::{self, Hud};
use crate::platform::{self, Platform};
use crate::sampler::Sampler;
use crate::theme::{self, Frame, TICK_HZ, Theme};
use crate::topology::Topology;
use std::sync::Arc;
use std::time::Duration;

/// State shared by the window and the headless paths.
pub struct Session {
    /// OS services.
    pub platform: Arc<dyn Platform>,
    /// Machine layout.
    pub topology: Topology,
    /// The running sampler.
    pub sampler: Sampler,
    /// The active theme.
    pub theme: Box<dyn Theme>,
    /// HUD visible (H key).
    pub show_hud: bool,
    /// Animation paused (P key).
    pub paused: bool,
    /// Window stays above others (A key, settings file).
    pub always_on_top: bool,
    /// Measured frames per second, `NaN` until known.
    pub fps: f32,
    /// Small overlay window: themes drop labels and fine detail.
    pub compact: bool,
    /// Animation time that has passed but is not yet a whole step, in steps.
    tick_debt: f64,
}

/// Most animation steps one frame may run. A slower display than this (10 frames per second) slows the
/// animation down instead of making each frame ever more expensive.
const MAX_TICKS_PER_FRAME: u32 = 6;

impl Session {
    /// Detects the machine, starts the sampler and activates the theme `theme_id` (unknown ids give the default).
    pub fn start(theme_id: &str) -> Self {
        let platform: Arc<dyn Platform> = Arc::from(platform::current());
        let topology = Topology::detect(platform.as_ref());
        let sampler = Sampler::spawn(topology.cpu_count, Arc::clone(&platform));
        let mut theme = theme::create(theme_id);
        theme.start();
        Self {
            platform,
            topology,
            sampler,
            theme,
            show_hud: true,
            paused: false,
            always_on_top: false,
            fps: f32::NAN,
            compact: false,
            tick_debt: 0.0,
        }
    }

    /// Animation steps that are due after `elapsed` more time. None while paused, and time spent paused or
    /// hidden is not caught up afterwards.
    pub fn ticks_for(&mut self, elapsed: Duration) -> u32 {
        if self.paused {
            self.tick_debt = 0.0;
            return 0;
        }
        self.tick_debt += elapsed.as_secs_f64() * TICK_HZ;
        let due = self.tick_debt.floor();
        if due > f64::from(MAX_TICKS_PER_FRAME) {
            self.tick_debt = 0.0;
            return MAX_TICKS_PER_FRAME;
        }
        self.tick_debt -= due;
        due as u32
    }

    /// Lets the theme draw a frame into `canvas`. `elapsed` is the time since the previous frame.
    pub fn draw_theme(&mut self, canvas: &mut Canvas<'_>, elapsed: Duration) {
        let ticks = self.ticks_for(elapsed);
        let snapshot = self.sampler.latest();
        let frame = Frame {
            topology: &self.topology,
            snapshot: &snapshot,
            compact: self.compact,
            ticks,
            paused: self.paused,
        };
        self.theme.draw(&frame, canvas);
    }

    /// Switches to the theme with this id (unknown ids give the default). No-op when it is already active.
    pub fn set_theme(&mut self, id: &str) {
        let next = theme::create(id);
        if next.id() == self.theme.id() {
            return;
        }
        self.theme.stop();
        self.theme = next;
        self.theme.start();
    }

    /// Switches to the next theme in menu order and returns its id.
    pub fn next_theme(&mut self) -> &'static str {
        let all = theme::list();
        let current = all.iter().position(|(id, _)| *id == self.theme.id());
        let next = match (current, all.len()) {
            (_, 0) => theme::DEFAULT_THEME,
            (Some(i), n) => all[(i + 1) % n].0,
            (None, _) => all[0].0,
        };
        self.set_theme(next);
        self.theme.id()
    }

    /// The HUD for the current readings, or `None` when it is hidden.
    pub fn hud(&self) -> Option<Hud> {
        if !self.show_hud {
            return None;
        }
        let snapshot = self.sampler.latest();
        let legend = self.theme.legend();
        Some(hud::build(&hud::Input {
            topology: &self.topology,
            snapshot: &snapshot,
            theme_name: self.theme.name(),
            legend: &legend,
            theme_keys: self.theme.key_help(),
            fps: self.fps,
            paused: self.paused,
            always_on_top: self.always_on_top,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_with_the_default_theme_for_unknown_ids_and_builds_a_hud() {
        let mut session = Session::start("no-such-theme");
        assert_eq!(session.theme.id(), theme::DEFAULT_THEME);
        let hud = session.hud().unwrap();
        assert_eq!(hud.title.text, "PetalStat");
        // Model, threads, RAM, GPU, status; builds with `sensors` add the CPU line.
        assert_eq!(hud.lines.len(), if cfg!(feature = "sensors") { 6 } else { 5 });
        session.show_hud = false;
        assert!(session.hud().is_none());
    }

    #[test]
    fn ticks_follow_the_clock_at_sixty_per_second() {
        let mut session = Session::start(theme::DEFAULT_THEME);
        // 144 Hz display: 60 steps in a second, none lost to rounding.
        let total: u32 = (0..144)
            .map(|_| session.ticks_for(Duration::from_secs_f64(1.0 / 144.0)))
            .sum();
        assert!((59..=60).contains(&total), "{total}");
        // 30 Hz display: two steps a frame on average.
        let total: u32 = (0..30)
            .map(|_| session.ticks_for(Duration::from_secs_f64(1.0 / 30.0)))
            .sum();
        assert!((59..=61).contains(&total), "{total}");
        // A long gap (window was hidden) is capped and not caught up later.
        assert_eq!(session.ticks_for(Duration::from_secs(5)), MAX_TICKS_PER_FRAME);
        assert_eq!(session.ticks_for(Duration::ZERO), 0);
        // Paused: no steps, and the pause is not caught up either.
        session.paused = true;
        assert_eq!(session.ticks_for(Duration::from_secs(1)), 0);
        session.paused = false;
        assert_eq!(session.ticks_for(Duration::from_secs_f64(0.5 / 60.0)), 0);
    }

    #[test]
    fn cycling_themes_wraps_around() {
        let mut session = Session::start(theme::DEFAULT_THEME);
        let count = theme::list().len();
        for _ in 0..count {
            session.next_theme();
        }
        assert_eq!(session.theme.id(), theme::DEFAULT_THEME);
    }
}
