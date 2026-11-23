//! The original CPU Bloom look: one petal per thread, particles shed into a noise flow field, a polar history
//! ring, and a core coloured by temperature. Ported from `reference/BloomTheme.pde`; the drawing lives in
//! `flower.rs` and `particles.rs`, the trail layer in the renderer.

mod flower;

mod particles;

use crate::canvas::Canvas;
use crate::theme::{DEFAULT_THEME, Frame, Theme};
use flower::Flower;
use particles::{CAPACITY, ParticleField};

/// Taken off every channel of the trail layer each step: HSB brightness 4 %, as the original subtracts.
const TRAIL_FADE: u8 = 10;

/// The Bloom theme.
#[derive(Debug, Default)]
pub struct BloomTheme {
    /// Built on the first frame, when the machine's layout is known.
    flower: Option<Flower>,
    /// Allocated on the first frame and dropped by `stop`.
    particles: Option<ParticleField>,
    /// `T` key: without trails the layer is wiped every step, so particles show only as short streaks.
    hide_trails: bool,
    /// Fixed seed for the particles (tests); otherwise seeded from the clock.
    seed: Option<u64>,
}

impl BloomTheme {
    /// A Bloom theme whose particles always follow the same random sequence.
    pub fn with_seed(seed: u64) -> Self {
        Self {
            seed: Some(seed),
            ..Self::default()
        }
    }
}

impl Theme for BloomTheme {
    fn id(&self) -> &'static str {
        DEFAULT_THEME
    }

    fn name(&self) -> &'static str {
        "Bloom"
    }

    fn stop(&mut self) {
        self.flower = None;
        self.particles = None;
    }

    fn draw(&mut self, frame: &Frame<'_>, canvas: &mut Canvas<'_>) {
        if !self.flower.as_ref().is_some_and(|f| f.matches(frame.topology)) {
            self.flower = Some(Flower::new(frame.topology));
        }
        let seed = self.seed;
        let particles = self.particles.get_or_insert_with(|| {
            let seed = seed.unwrap_or_else(seed_from_clock);
            ParticleField::new(CAPACITY, seed)
        });
        let Some(flower) = self.flower.as_mut() else {
            return;
        };
        let (cx, cy) = (canvas.width() / 2.0, canvas.height() / 2.0);
        let u = canvas.width().min(canvas.height()) / 820.0;
        let weight = (1.6 * u).max(1.0);
        let fade = if self.hide_trails { u8::MAX } else { TRAIL_FADE };
        // Each step fades the trail layer, sheds new particles, moves them, and adds their streaks.
        for _ in 0..frame.ticks {
            flower.update(frame.snapshot);
            flower.emit(particles, cx, cy, u);
            particles.update(u);
            canvas.trail_step(fade, weight, particles.streaks());
        }
        flower.draw_backdrop(canvas, cx, cy, u);
        canvas.trail();
        flower.draw(canvas, cx, cy, u, frame.compact);
    }

    fn key_help(&self) -> &'static str {
        "T trails"
    }

    fn key(&mut self, k: char) {
        if k == 't' {
            self.hide_trails = !self.hide_trails;
        }
    }

    fn legend(&self) -> String {
        if self.flower.as_ref().is_some_and(Flower::gpu_known) {
            String::from("inner arc RAM · outer arc GPU")
        } else {
            String::from("inner arc RAM")
        }
    }
}

/// A seed that differs from run to run.
fn seed_from_clock() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0x5eed, |d| d.as_nanos() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{FixedMeasure, Op, Scene};
    use crate::snapshot::Snapshot;
    use crate::topology::{CoreId, Topology};

    #[test]
    fn each_step_adds_a_trail_update_and_the_layer_sits_under_the_flower() {
        let cores: Vec<CoreId> = (0..4)
            .map(|i| CoreId {
                package: 0,
                core: i / 2,
            })
            .collect();
        let topology = Topology::from_cores(&cores, "x");
        let mut snapshot = Snapshot::empty(4);
        snapshot.usage = vec![1.0; 4];
        let mut theme = BloomTheme::with_seed(9);
        let mut scene = Scene::default();
        let mut measure = FixedMeasure;
        let mut draw = |theme: &mut BloomTheme, ticks| {
            let frame = Frame {
                topology: &topology,
                snapshot: &snapshot,
                compact: false,
                ticks,
                paused: false,
            };
            theme.draw(&frame, &mut Canvas::new(&mut scene, &mut measure, 820.0, 820.0));
            (
                scene.trail_steps().to_vec(),
                scene.ops().iter().position(|op| *op == Op::Trail),
                scene.ops().len(),
            )
        };
        let (steps, trail_at, _) = draw(&mut theme, 3);
        assert_eq!(steps.len(), 3);
        assert!(steps.iter().all(|s| s.fade == TRAIL_FADE && s.weight == 1.6));
        // Particles appear once the petals have grown a little, and accumulate step by step.
        assert!(steps[2].end - steps[2].start >= steps[0].end - steps[0].start);
        // The backdrop comes first, then the trail layer, then the flower.
        assert_eq!(trail_at, Some(1));
        for _ in 0..60 {
            draw(&mut theme, 1);
        }
        assert!(theme.particles.as_ref().is_some_and(|p| p.alive() > 100));
        // Paused: no steps, the layer is still shown.
        let (steps, trail_at, _) = draw(&mut theme, 0);
        assert!(steps.is_empty() && trail_at.is_some());
        // T wipes the layer every step instead of fading it.
        theme.key('t');
        let (steps, _, _) = draw(&mut theme, 2);
        assert!(steps.iter().all(|s| s.fade == u8::MAX));
        theme.key('t');
        let (steps, _, _) = draw(&mut theme, 1);
        assert_eq!(steps[0].fade, TRAIL_FADE);
        assert_eq!(theme.key_help(), "T trails");
        theme.stop();
        assert!(theme.particles.is_none() && theme.flower.is_none());
    }
}
