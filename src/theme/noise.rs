//! Small random-number and noise helpers for the particle field. Written for this project (the original uses
//! Processing's `random()` and `noise()`; this is an independent value noise with the same character: four
//! octaves, each half as strong and twice as fine as the one before, cosine-smoothed between lattice points,
//! output in `0..1` and centred near one half).

use std::f32::consts::PI;

/// A fast, deterministic random number generator (xorshift64*). Not for anything security related.
#[derive(Debug, Clone)]
pub(crate) struct Rng(u64);

impl Rng {
    /// A generator from `seed` (any value, zero included).
    pub(crate) fn new(seed: u64) -> Self {
        Self(splitmix(seed) | 1)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// Uniform in `0..1`.
    pub(crate) fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Uniform in `low..high`, like Processing's `random(low, high)`.
    pub(crate) fn range(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.unit()
    }
}

/// Mixes the bits of `x` (SplitMix64's finaliser).
fn splitmix(x: u64) -> u64 {
    let mut z = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Value noise in three dimensions.
#[derive(Debug, Clone)]
pub(crate) struct Noise {
    seed: u64,
}

/// Octaves summed by [`Noise::sample`].
const OCTAVES: u32 = 4;

impl Noise {
    pub(crate) fn new(seed: u64) -> Self {
        Self { seed: splitmix(seed) }
    }

    /// Pseudo-random value in `0..1` at an integer lattice point.
    fn lattice(&self, x: i32, y: i32, z: i32) -> f32 {
        let key = (x as u32 as u64) ^ ((y as u32 as u64) << 21) ^ ((z as u32 as u64) << 42) ^ self.seed;
        (splitmix(key) >> 40) as f32 / (1u64 << 24) as f32
    }

    /// One octave: lattice values blended with a cosine curve along each axis.
    fn octave(&self, x: f32, y: f32, z: f32) -> f32 {
        let (fx, fy, fz) = (x.floor(), y.floor(), z.floor());
        let (ix, iy, iz) = (fx as i32, fy as i32, fz as i32);
        let smooth = |t: f32| 0.5 * (1.0 - (t * PI).cos());
        let (sx, sy, sz) = (smooth(x - fx), smooth(y - fy), smooth(z - fz));
        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let plane = |z: i32| {
            let near = lerp(self.lattice(ix, iy, z), self.lattice(ix + 1, iy, z), sx);
            let far = lerp(self.lattice(ix, iy + 1, z), self.lattice(ix + 1, iy + 1, z), sx);
            lerp(near, far, sy)
        };
        lerp(plane(iz), plane(iz + 1), sz)
    }

    /// Noise at `(x, y, z)`, in `0..1` (in practice mostly between 0.25 and 0.7). Smooth: points closer than
    /// about a tenth of a unit give close values. Non-finite input gives one half.
    pub(crate) fn sample(&self, x: f32, y: f32, z: f32) -> f32 {
        if !(x.is_finite() && y.is_finite() && z.is_finite()) {
            return 0.5;
        }
        // Keep the lattice coordinates well inside i32.
        let wrap = |v: f32| v.rem_euclid(65_536.0);
        let (mut x, mut y, mut z) = (wrap(x), wrap(y), wrap(z));
        let mut sum = 0.0;
        let mut amplitude = 0.5;
        for _ in 0..OCTAVES {
            sum += amplitude * self.octave(x, y, z);
            amplitude *= 0.5;
            x *= 2.0;
            y *= 2.0;
            z *= 2.0;
        }
        sum
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rng_is_deterministic_uniform_and_in_range() {
        let mut a = Rng::new(7);
        let mut b = Rng::new(7);
        let xs: Vec<f32> = (0..10_000).map(|_| a.unit()).collect();
        assert!(xs.iter().zip((0..).map(|_| b.unit())).all(|(x, y)| *x == y));
        assert!(xs.iter().all(|x| (0.0..1.0).contains(x)));
        let mean = xs.iter().sum::<f32>() / xs.len() as f32;
        assert!((mean - 0.5).abs() < 0.02, "{mean}");
        let r: Vec<f32> = (0..1000).map(|_| a.range(-0.12, 0.12)).collect();
        assert!(r.iter().all(|v| (-0.12..0.12).contains(v)));
        // A zero seed still works.
        let mut z = Rng::new(0);
        assert_ne!(z.unit(), z.unit());
    }

    #[test]
    fn noise_is_smooth_bounded_and_centred() {
        let n = Noise::new(1);
        let mut values = Vec::new();
        for i in 0..200 {
            for j in 0..50 {
                let (x, y) = (i as f32 * 0.037, j as f32 * 0.041);
                let v = n.sample(x, y, 0.3);
                assert!((0.0..0.9376).contains(&v));
                // Neighbours a hundredth of a unit apart differ by little.
                assert!((n.sample(x + 0.01, y, 0.3) - v).abs() < 0.06);
                values.push(v);
            }
        }
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        assert!((mean - 0.47).abs() < 0.06, "{mean}");
        let spread =
            values.iter().fold(0.0f32, |m, v| m.max(*v)) - values.iter().fold(1.0f32, |m, v| m.min(*v));
        assert!(spread > 0.3, "the field is too flat: {spread}");
    }

    #[test]
    fn noise_depends_on_the_seed_and_handles_odd_input() {
        let (a, b) = (Noise::new(1), Noise::new(2));
        assert_eq!(a.sample(1.3, 2.7, 0.1), Noise::new(1).sample(1.3, 2.7, 0.1));
        assert_ne!(a.sample(1.3, 2.7, 0.1), b.sample(1.3, 2.7, 0.1));
        assert_eq!(a.sample(f32::NAN, 0.0, 0.0), 0.5);
        assert!((0.0..1.0).contains(&a.sample(-1.0e9, 3.0e12, -5.5)));
    }
}
