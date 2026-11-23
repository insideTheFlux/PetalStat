//! Fixed-size pool of glowing particles that drift through a noise flow field, ported from
//! `reference/ParticleField.pde`. Each one is drawn as a short streak from its previous position, so the
//! fading trail layer builds them up into smoke-like strands.

use super::flower::hsb;
use crate::canvas::{Point, Rgba};
use crate::theme::noise::{Noise, Rng};
use std::f32::consts::TAU;

/// Particles in the pool.
pub(super) const CAPACITY: usize = 6000;

#[derive(Debug, Clone, Copy, Default)]
struct Particle {
    x: f32,
    y: f32,
    px: f32,
    py: f32,
    vx: f32,
    vy: f32,
    /// Steps left; dead at zero.
    life: f32,
    max_life: f32,
    hue: f32,
    /// Load of the petal that shed it, `0..=1`.
    heat: f32,
}

/// The particle pool.
#[derive(Debug, Clone)]
pub(super) struct ParticleField {
    particles: Vec<Particle>,
    next: usize,
    /// Time axis of the flow field.
    t: f32,
    noise: Noise,
    pub(super) rng: Rng,
}

impl ParticleField {
    pub(super) fn new(capacity: usize, seed: u64) -> Self {
        let mut rng = Rng::new(seed);
        let noise = Noise::new((rng.unit() * u32::MAX as f32) as u64 ^ seed);
        Self {
            particles: vec![Particle::default(); capacity],
            next: 0,
            t: 0.0,
            noise,
            rng,
        }
    }

    /// Adds a particle, reusing the oldest slot when the pool is full.
    pub(super) fn spawn(&mut self, at: Point, velocity: Point, hue: f32, load: f32) {
        let max_life = self.rng.range(40.0, 80.0 + 70.0 * load);
        let Some(p) = self.particles.get_mut(self.next) else {
            return;
        };
        *p = Particle {
            x: at[0],
            y: at[1],
            px: at[0],
            py: at[1],
            vx: velocity[0],
            vy: velocity[1],
            life: max_life,
            max_life,
            hue,
            heat: load,
        };
        self.next = (self.next + 1) % self.particles.len().max(1);
    }

    /// One animation step: every live particle is steered by the flow field, slowed a little, and ages.
    pub(super) fn update(&mut self, u: f32) {
        self.t += 0.004;
        let scale = 0.0022 / u;
        for p in self.particles.iter_mut().filter(|p| p.life > 0.0) {
            p.px = p.x;
            p.py = p.y;
            let a = self.noise.sample(p.x * scale, p.y * scale, self.t) * TAU * 2.0;
            let (sin, cos) = a.sin_cos();
            p.vx = (p.vx + cos * 0.09 * u) * 0.965;
            p.vy = (p.vy + sin * 0.09 * u) * 0.965;
            p.x += p.vx;
            p.y += p.vy;
            p.life -= 1.0;
        }
    }

    /// The streaks of the live particles: from the previous to the current position. Hot (busy) particles
    /// burn whiter; all of them fade out with age.
    pub(super) fn streaks(&self) -> impl Iterator<Item = (Point, Point, Rgba)> + '_ {
        self.particles.iter().filter(|p| p.life > 0.0).map(|p| {
            let f = p.life / p.max_life;
            let color = hsb(p.hue, 75.0 - 40.0 * p.heat, 100.0, 55.0 * f);
            ([p.px, p.py], [p.x, p.y], color)
        })
    }

    /// Number of live particles.
    #[cfg(test)]
    pub(super) fn alive(&self) -> usize {
        self.particles.iter().filter(|p| p.life > 0.0).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn particles_live_their_span_and_then_stop_drawing() {
        let mut f = ParticleField::new(8, 1);
        f.spawn([100.0, 100.0], [1.0, 0.0], 200.0, 0.0);
        assert_eq!(f.alive(), 1);
        let life = f.particles[0].max_life;
        assert!((40.0..80.0).contains(&life));
        f.update(1.0);
        let (from, to, color) = f.streaks().next().unwrap();
        assert_eq!(from, [100.0, 100.0]);
        assert!(to != from, "it moved");
        assert!(
            color[3] > 130 && color[3] <= 141,
            "55 % alpha when young: {color:?}"
        );
        for _ in 0..80 {
            f.update(1.0);
        }
        assert_eq!(f.alive(), 0);
        assert_eq!(f.streaks().count(), 0);
    }

    #[test]
    fn a_full_pool_reuses_the_oldest_slot() {
        let mut f = ParticleField::new(3, 2);
        for i in 0..4 {
            f.spawn([i as f32, 0.0], [0.0, 0.0], 0.0, 1.0);
        }
        assert_eq!(f.alive(), 3);
        assert_eq!(f.particles[0].x, 3.0);
        // Busy petals shed longer-lived particles.
        assert!(f.particles.iter().all(|p| (40.0..150.0).contains(&p.max_life)));
    }

    #[test]
    fn drag_slows_a_fast_particle_down() {
        let mut f = ParticleField::new(1, 3);
        f.spawn([0.0, 0.0], [20.0, 0.0], 0.0, 0.5);
        for _ in 0..30 {
            f.update(1.0);
        }
        let p = f.particles[0];
        let speed = (p.vx * p.vx + p.vy * p.vy).sqrt();
        // 20 * 0.965^30 is about 6.9; the field can add at most 0.09 a step.
        assert!(speed < 9.5, "{speed}");
    }

    #[test]
    fn an_empty_pool_is_harmless() {
        let mut f = ParticleField::new(0, 4);
        f.spawn([0.0, 0.0], [0.0, 0.0], 0.0, 0.0);
        f.update(1.0);
        assert_eq!(f.alive(), 0);
    }
}
