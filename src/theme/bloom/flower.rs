//! The flower, ported from `reference/Bloom.pde`: one petal per logical CPU with SMT siblings side by side, a
//! polar history ring outside the petals, and RAM/GPU arcs around a core orb coloured by CPU temperature.
//! All radii are in units of `u` (1 unit = 1 px when the shorter window side is 820 px).

use super::particles::ParticleField;
use crate::canvas::{Blend, Canvas, Cap, Point, Rgba};
use crate::color::hsba;
use crate::snapshot::Snapshot;
use crate::theme::thread_hue;
use crate::topology::Topology;
use std::f32::consts::{FRAC_PI_2, PI, TAU};

/// Radius where the petals start.
pub(super) const BASE_R: f32 = 100.0;
/// Petal length at no load.
pub(super) const MIN_LEN: f32 = 16.0;
/// Extra petal length at full load.
pub(super) const MAX_LEN: f32 = 180.0;
const RING_IN: f32 = 312.0;
const RING_OUT: f32 = 372.0;
const LABEL_R: f32 = 390.0;
/// Radius of the RAM arc.
const RAM_R: f32 = 74.0;
/// Radius of the GPU arc.
const GPU_R: f32 = 84.0;
/// How much larger the orb's text is in the overlay than in the window. The original uses 1.6, which runs past the
/// orb at low load (the orb grows with load, the text does not); 1.1 stays inside it at every load, as in the window
/// (the user's call, 2026-11-12). Checked against the real font by a test below.
const COMPACT_TEXT: f32 = 1.1;
/// History samples kept per thread: 45 s at one every half second.
const HISTORY: usize = 90;
/// Animation steps between history samples (500 ms at 60 steps a second).
const HISTORY_TICKS: u32 = 30;
/// Half outline of a petal: 20 steps up one side, 20 down the other.
const PETAL_STEPS: usize = 20;

/// Processing-style colour: hue `0..=360`, the rest `0..=100`.
pub(super) fn hsb(h: f32, s: f32, b: f32, a: f32) -> Rgba {
    hsba(f64::from(h), f64::from(s), f64::from(b), f64::from(a))
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// The flower's state: smoothed readings and their history.
#[derive(Debug, Clone)]
pub(super) struct Flower {
    /// Logical CPU shown in each slot.
    cpu_of_slot: Vec<usize>,
    /// Physical core of each slot.
    core_of_slot: Vec<usize>,
    slot_hue: Vec<f32>,
    /// Smoothed load per slot, `0..=1`.
    load: Vec<f32>,
    /// Whether the slot's CPU has reported a load yet. Until then it is unknown, not idle.
    known: Vec<bool>,
    /// `n * HISTORY` samples: each slot's ring buffer in turn.
    history: Vec<f32>,
    history_head: usize,
    ticks_since_history: u32,
    avg_load: f32,
    ram_frac: f32,
    gpu_frac: f32,
    gpu_known: bool,
    temp_c: f32,
    /// Sideways reach of the petal outline at each step, `-1..=1`.
    petal_profile: [f32; PETAL_STEPS * 2 + 1],
    /// Animation steps so far.
    ticks: u64,
}

impl Flower {
    pub(super) fn new(topology: &Topology) -> Self {
        let n = topology.display_order.len();
        let mut petal_profile = [0.0; PETAL_STEPS * 2 + 1];
        for (k, value) in petal_profile.iter_mut().enumerate() {
            let left = k <= PETAL_STEPS;
            let t = if left { k } else { 2 * PETAL_STEPS - k } as f32 / PETAL_STEPS as f32;
            *value = (PI * t).sin().max(0.0).powf(0.75) * if left { 1.0 } else { -1.0 };
        }
        Self {
            cpu_of_slot: topology.display_order.clone(),
            core_of_slot: topology
                .display_order
                .iter()
                .map(|&cpu| topology.core_rank.get(cpu).copied().unwrap_or(cpu))
                .collect(),
            slot_hue: (0..n).map(|slot| thread_hue(topology, slot)).collect(),
            load: vec![0.0; n],
            known: vec![false; n],
            history: vec![0.0; n * HISTORY],
            history_head: 0,
            ticks_since_history: 0,
            avg_load: 0.0,
            ram_frac: 0.0,
            gpu_frac: 0.0,
            gpu_known: false,
            temp_c: f32::NAN,
            petal_profile,
            ticks: 0,
        }
    }

    /// True when this flower was built for `topology`.
    pub(super) fn matches(&self, topology: &Topology) -> bool {
        self.cpu_of_slot == topology.display_order
    }

    /// Number of petals.
    pub(super) fn slots(&self) -> usize {
        self.cpu_of_slot.len()
    }

    /// Smoothed load of a slot, `0..=1`.
    pub(super) fn load(&self, slot: usize) -> f32 {
        self.load.get(slot).copied().unwrap_or(0.0)
    }

    /// Hue of a slot.
    pub(super) fn hue(&self, slot: usize) -> f32 {
        self.slot_hue.get(slot).copied().unwrap_or(0.0)
    }

    /// True while a GPU reading is available (the outer arc is drawn).
    pub(super) fn gpu_known(&self) -> bool {
        self.gpu_known
    }

    /// Direction of a slot's petal; slot 0 points up and the rest follow clockwise.
    pub(super) fn angle(&self, slot: usize) -> f32 {
        -FRAC_PI_2 + TAU * slot as f32 / self.slots().max(1) as f32
    }

    /// Petal length in units.
    pub(super) fn petal_length(&self, slot: usize) -> f32 {
        MIN_LEN + MAX_LEN * self.load(slot)
    }

    /// One animation step: ease every value towards its latest reading. A missing reading (`NaN`) leaves the
    /// value where it is.
    pub(super) fn update(&mut self, s: &Snapshot) {
        let n = self.slots();
        let mut sum = 0.0;
        for slot in 0..n {
            if let Some(&usage) = s.usage.get(self.cpu_of_slot[slot])
                && usage.is_finite()
            {
                self.load[slot] += (usage.clamp(0.0, 1.0) - self.load[slot]) * 0.12;
                self.known[slot] = true;
            }
            sum += self.load[slot];
        }
        self.avg_load = if n > 0 { sum / n as f32 } else { 0.0 };
        let ram = s.mem_used_gib / s.mem_total_gib;
        if ram.is_finite() {
            self.ram_frac += (ram.clamp(0.0, 1.0) - self.ram_frac) * 0.1;
        }
        self.gpu_known = s.gpu_util.is_finite();
        if self.gpu_known {
            self.gpu_frac += (s.gpu_util.clamp(0.0, 1.0) - self.gpu_frac) * 0.1;
        }
        self.temp_c = s.temp_c;

        self.ticks += 1;
        self.ticks_since_history += 1;
        if self.ticks_since_history >= HISTORY_TICKS {
            self.ticks_since_history = 0;
            for slot in 0..n {
                self.history[slot * HISTORY + self.history_head] = self.load[slot];
            }
            self.history_head = (self.history_head + 1) % HISTORY;
        }
    }

    /// Busy petals shed particles from their tips; idle ones only spark now and then.
    pub(super) fn emit(&self, field: &mut ParticleField, cx: f32, cy: f32, u: f32) {
        for slot in 0..self.slots() {
            let l = self.load(slot);
            let rate = l * l * 4.0 + l;
            let whole = rate.floor();
            let count = whole as u32 + u32::from(field.rng.unit() < rate - whole);
            let a = self.angle(slot);
            let r = (BASE_R + self.petal_length(slot)) * u;
            for _ in 0..count {
                let aj = a + field.rng.range(-0.12, 0.12);
                let rr = r * field.rng.range(0.85, 1.0);
                let speed = (0.5 + l * 1.4) * u * field.rng.range(0.7, 1.3);
                let (sin, cos) = aj.sin_cos();
                field.spawn(
                    [cx + cos * rr, cy + sin * rr],
                    [cos * speed, sin * speed],
                    self.hue(slot),
                    l,
                );
            }
        }
    }

    /// Faint guide rings at 25/50/75/100 % petal length and a spoke per thread.
    pub(super) fn draw_backdrop(&self, c: &mut Canvas<'_>, cx: f32, cy: f32, u: f32) {
        c.set_blend(Blend::Alpha);
        for k in 1..=4 {
            let r = (BASE_R + MIN_LEN + MAX_LEN * k as f32 / 4.0) * u;
            let alpha = if k == 4 { 18.0 } else { 9.0 };
            c.stroke_circle(cx, cy, r, 1.0, hsb(225.0, 30.0, 60.0, alpha));
        }
        for slot in 0..self.slots() {
            let (sin, cos) = self.angle(slot).sin_cos();
            c.line(
                [cx + cos * BASE_R * u, cy + sin * BASE_R * u],
                [cx + cos * RING_OUT * u, cy + sin * RING_OUT * u],
                1.0,
                hsb(self.hue(slot), 30.0, 60.0, 8.0),
            );
        }
    }

    /// Everything above the particle trails.
    pub(super) fn draw(&self, c: &mut Canvas<'_>, cx: f32, cy: f32, u: f32, compact: bool) {
        self.draw_history(c, cx, cy, u);
        self.draw_core_pairs(c, cx, cy, u);
        self.draw_petals(c, cx, cy, u);
        self.draw_core(c, cx, cy, u, compact);
        if !compact {
            self.draw_labels(c, cx, cy, u);
        }
    }

    /// Hue of the core orb: cool cyan when the CPU is cold, through amber, to red near 90 °C. Grey-blue
    /// (200) without a sensor.
    fn core_hue(&self) -> f32 {
        if self.temp_c.is_finite() {
            let t = (self.temp_c.clamp(35.0, 90.0) - 35.0) / 55.0;
            lerp(195.0, 0.0, t)
        } else {
            200.0
        }
    }

    /// RAM and GPU arcs, then the glowing orb with the mean load and the temperature in it.
    fn draw_core(&self, c: &mut Canvas<'_>, cx: f32, cy: f32, u: f32, compact: bool) {
        c.set_blend(Blend::Alpha);
        let mut gauge = |radius: f32, frac: f32, color| {
            let r = radius * u;
            c.stroke_circle(cx, cy, r, 5.0 * u, hsb(0.0, 0.0, 100.0, 8.0));
            let end = -FRAC_PI_2 + TAU * frac.max(0.001);
            c.stroke_arc(cx, cy, r, -FRAC_PI_2, end, 5.0 * u, Cap::Round, color);
        };
        gauge(RAM_R, self.ram_frac, hsb(210.0, 20.0, 100.0, 85.0));
        if self.gpu_known {
            gauge(GPU_R, self.gpu_frac, hsb(95.0, 70.0, 95.0, 85.0));
        }

        let h = self.core_hue();
        // The original pulses with Processing's frame counter; here the animation step stands in for it.
        let pulse = (self.ticks as f32 * 0.05 * (1.0 + self.avg_load * 3.0)).sin() * 1.5;
        let r = (40.0 + 18.0 * self.avg_load + pulse) * u;
        c.fill_circle(cx, cy, r, hsb(h, 70.0, 16.0, 100.0));
        c.set_blend(Blend::Add);
        // The original stacks twelve translucent discs inside the orb and eight more outside it, which leaves a
        // visible ring at every edge. The same light as two smooth gradients: bright and whitish in the middle,
        // fading towards the rim; then a halo that holds its strength out to the rim and eases out to 1.8 radii.
        c.radial_gradient(
            cx,
            cy,
            &[(0.0, hsb(h, 40.0, 100.0, 60.0)), (r, hsb(h, 75.0, 100.0, 5.0))],
        );
        let halo = |alpha: f32| hsb(h, 80.0, 80.0, alpha);
        c.radial_gradient(
            cx,
            cy,
            &[
                (0.0, halo(24.0)),
                (r, halo(24.0)),
                (r * 1.2, halo(20.3)),
                (r * 1.4, halo(12.0)),
                (r * 1.6, halo(3.7)),
                (r * 1.8, halo(0.0)),
            ],
        );
        c.set_blend(Blend::Alpha);

        let ts = if compact { COMPACT_TEXT } else { 1.0 };
        let percent = format!("{:.0}%", (self.avg_load * 100.0).round());
        c.text_centered(
            &percent,
            cx,
            cy - 6.0 * u * ts,
            32.0 * u * ts,
            hsb(0.0, 0.0, 100.0, 100.0),
        );
        let temp = if self.temp_c.is_finite() {
            format!("{:.1}°C", self.temp_c)
        } else {
            String::from("CPU")
        };
        c.text_centered(
            &temp,
            cx,
            cy + 20.0 * u * ts,
            14.0 * u * ts,
            hsb(0.0, 0.0, 100.0, 75.0),
        );
    }

    /// `cpuN  NN%` on a dark pill outside the history ring, one per thread.
    fn draw_labels(&self, c: &mut Canvas<'_>, cx: f32, cy: f32, u: f32) {
        c.set_blend(Blend::Alpha);
        let px = 14.0 * u;
        for slot in 0..self.slots() {
            let (sin, cos) = self.angle(slot).sin_cos();
            let (x, y) = (cx + cos * LABEL_R * u, cy + sin * LABEL_R * u);
            let cpu = self.cpu_of_slot[slot];
            let label = if self.known[slot] {
                format!("cpu{cpu}  {:.0}%", (self.load(slot) * 100.0).round())
            } else {
                format!("cpu{cpu}  n/a")
            };
            // The dark pill keeps the label readable on top of bright particle trails.
            let w = c.text_width(&label, px) + 16.0 * u;
            c.rounded_rect(x, y, w, 22.0 * u, 11.0 * u, hsb(232.0, 50.0, 7.0, 80.0));
            c.text_centered(&label, x, y - 1.0 * u, px, hsb(self.hue(slot), 30.0, 95.0, 90.0));
        }
    }

    /// Each thread's last 45 s as a polar area sparkline, oldest on the left.
    fn draw_history(&self, c: &mut Canvas<'_>, cx: f32, cy: f32, u: f32) {
        let n = self.slots();
        let span = TAU / n.max(1) as f32 * 0.82;
        let (rin, rout) = (RING_IN * u, RING_OUT * u);
        let mut outer: Vec<Point> = Vec::with_capacity(HISTORY);
        let mut inner: Vec<Point> = Vec::with_capacity(HISTORY);
        c.set_blend(Blend::Alpha);
        for slot in 0..n {
            let a0 = self.angle(slot) - span / 2.0;
            let h = self.hue(slot);
            outer.clear();
            inner.clear();
            for j in 0..HISTORY {
                let (sin, cos) = (a0 + span * j as f32 / (HISTORY - 1) as f32).sin_cos();
                let value = self.history[slot * HISTORY + (self.history_head + j) % HISTORY];
                let radius = lerp(rin, rout, value);
                outer.push([cx + cos * radius, cy + sin * radius]);
                inner.push([cx + cos * rin, cy + sin * rin]);
            }
            c.band(&outer, &inner, hsb(h, 70.0, 85.0, 30.0));
            c.polyline(&outer, 1.4 * u, hsb(h, 55.0, 100.0, 90.0));
            c.stroke_arc(
                cx,
                cy,
                rin,
                a0,
                a0 + span,
                1.0,
                Cap::Butt,
                hsb(h, 30.0, 70.0, 35.0),
            );
            c.stroke_arc(
                cx,
                cy,
                rout,
                a0,
                a0 + span,
                1.0,
                Cap::Butt,
                hsb(h, 30.0, 70.0, 12.0),
            );
        }
    }

    /// A short arc under each physical core ties its SMT threads together.
    fn draw_core_pairs(&self, c: &mut Canvas<'_>, cx: f32, cy: f32, u: f32) {
        let n = self.slots();
        let step = TAU / n.max(1) as f32;
        let r = (BASE_R - 9.0) * u;
        c.set_blend(Blend::Alpha);
        let mut start = 0;
        for i in 1..=n {
            if i < n && self.core_of_slot[i] == self.core_of_slot[start] {
                continue;
            }
            c.stroke_arc(
                cx,
                cy,
                r,
                self.angle(start) - step * 0.35,
                self.angle(i - 1) + step * 0.35,
                2.5 * u,
                Cap::Round,
                hsb(self.hue(start), 45.0, 75.0, 55.0),
            );
            start = i;
        }
    }

    fn draw_petals(&self, c: &mut Canvas<'_>, cx: f32, cy: f32, u: f32) {
        let n = self.slots();
        // A wide, faint copy of every petal glows underneath.
        c.set_blend(Blend::Add);
        for slot in 0..n {
            let len = self.petal_length(slot) * u * 1.08;
            self.petal(c, [cx, cy], slot, len, self.petal_width(slot, u) * 1.5, 0.12, u);
        }
        c.set_blend(Blend::Alpha);
        for slot in 0..n {
            let len = self.petal_length(slot) * u;
            self.petal(c, [cx, cy], slot, len, self.petal_width(slot, u), 1.0, u);
        }
        // A bright bead at the tip of every petal makes the current value easy to read.
        c.set_blend(Blend::Add);
        for slot in 0..n {
            let (sin, cos) = self.angle(slot).sin_cos();
            let l = self.load(slot);
            let r = (BASE_R + self.petal_length(slot)) * u;
            let d = (5.0 + 7.0 * l) * u;
            let color = hsb(self.hue(slot), 35.0, 100.0, 35.0 + 50.0 * l);
            c.fill_circle(cx + cos * r, cy + sin * r, d / 2.0, color);
        }
        c.set_blend(Blend::Alpha);
    }

    /// Half width of a petal in pixels: as wide as its neighbours allow, but never stubbier than its length.
    fn petal_width(&self, slot: usize, u: f32) -> f32 {
        let len = self.petal_length(slot);
        let room = (BASE_R + len * 0.5) * (PI / self.slots().max(1) as f32).sin() * 0.8;
        room.min(len * 0.45) * u
    }

    /// Leaf-shaped fan, dark at the base and bright towards the tip.
    #[allow(clippy::too_many_arguments)] // the petal's place, size and strength, as in the original
    fn petal(
        &self,
        c: &mut Canvas<'_>,
        center: Point,
        slot: usize,
        len: f32,
        half_w: f32,
        alpha_scale: f32,
        u: f32,
    ) {
        let (h, l) = (self.hue(slot), self.load(slot));
        let (dy, dx) = self.angle(slot).sin_cos();
        let (px, py) = (-dy, dx);
        let r0 = BASE_R * u;
        let base = [center[0] + dx * r0, center[1] + dy * r0];
        let mut rim = [(base, [0u8; 4]); PETAL_STEPS * 2 + 1];
        for (k, point) in rim.iter_mut().enumerate() {
            let t = if k <= PETAL_STEPS { k } else { 2 * PETAL_STEPS - k } as f32 / PETAL_STEPS as f32;
            let w = half_w * self.petal_profile[k];
            let r = r0 + len * t;
            *point = (
                [center[0] + dx * r + px * w, center[1] + dy * r + py * w],
                hsb(
                    h,
                    lerp(85.0, 40.0, t * l),
                    lerp(40.0, 100.0, t),
                    95.0 * alpha_scale,
                ),
            );
        }
        c.fan((base, hsb(h, 85.0, 30.0 + 20.0 * l, 90.0 * alpha_scale)), &rim);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{FixedMeasure, Op, Scene};
    use crate::topology::CoreId;

    /// Four threads on two cores.
    fn topology() -> Topology {
        let cores: Vec<CoreId> = (0..4)
            .map(|i| CoreId {
                package: 0,
                core: i / 2,
            })
            .collect();
        Topology::from_cores(&cores, "Test CPU")
    }

    fn snapshot(usage: [f32; 4]) -> Snapshot {
        let mut s = Snapshot::empty(4);
        s.usage = usage.to_vec();
        s
    }

    fn draw(f: impl FnOnce(&mut Canvas)) -> Scene {
        let mut scene = Scene::default();
        let mut measure = FixedMeasure;
        f(&mut Canvas::new(&mut scene, &mut measure, 820.0, 820.0));
        scene
    }

    #[test]
    fn slot_zero_points_up_and_slots_go_clockwise() {
        let f = Flower::new(&topology());
        assert_eq!(f.slots(), 4);
        assert!((f.angle(0) + FRAC_PI_2).abs() < 1e-6);
        // A quarter turn clockwise from "up" is "right" (angle 0).
        assert!(f.angle(1).abs() < 1e-6);
        assert!(f.matches(&topology()));
        assert!(!f.matches(&Topology::from_cores(&[CoreId { package: 0, core: 0 }], "x")));
    }

    #[test]
    fn load_eases_towards_the_reading_twelve_percent_a_step() {
        let mut f = Flower::new(&topology());
        let s = snapshot([1.0, 0.5, 0.0, 1.0]);
        f.update(&s);
        assert!((f.load(0) - 0.12).abs() < 1e-6);
        assert!((f.load(1) - 0.06).abs() < 1e-6);
        f.update(&s);
        assert!((f.load(0) - (0.12 + 0.88 * 0.12)).abs() < 1e-6);
        assert!((f.avg_load - (f.load(0) + f.load(1) + f.load(3)) / 4.0).abs() < 1e-6);
        for _ in 0..200 {
            f.update(&s);
        }
        assert!((f.load(0) - 1.0).abs() < 1e-4);
        assert!((f.petal_length(0) - (MIN_LEN + MAX_LEN)).abs() < 0.05);
        assert!((f.petal_length(2) - MIN_LEN).abs() < 1e-6);
    }

    #[test]
    fn a_missing_reading_is_not_idle() {
        let mut f = Flower::new(&topology());
        for _ in 0..50 {
            f.update(&snapshot([0.8, 0.8, 0.8, 0.8]));
        }
        let before = f.load(1);
        f.update(&snapshot([0.8, f32::NAN, 0.8, 0.8]));
        assert_eq!(f.load(1), before, "NaN pulled the petal towards zero");
        // A thread that never reported stays unknown.
        let mut g = Flower::new(&topology());
        g.update(&snapshot([0.5, f32::NAN, 0.5, 0.5]));
        assert_eq!(g.known, vec![true, false, true, true]);
        // Out-of-range readings are clamped, a short snapshot is tolerated.
        let mut short = Snapshot::empty(2);
        short.usage = vec![7.0, -3.0];
        g.update(&short);
        assert!(g.load(0) <= 1.0 && g.load(1) >= 0.0);
    }

    #[test]
    fn ram_and_gpu_ease_and_ignore_missing_values() {
        let mut f = Flower::new(&topology());
        let mut s = snapshot([0.0; 4]);
        f.update(&s);
        assert_eq!((f.ram_frac, f.gpu_frac, f.gpu_known()), (0.0, 0.0, false));
        s.mem_used_gib = 16.0;
        s.mem_total_gib = 64.0;
        s.gpu_util = 0.5;
        f.update(&s);
        assert!((f.ram_frac - 0.025).abs() < 1e-6);
        assert!((f.gpu_frac - 0.05).abs() < 1e-6);
        assert!(f.gpu_known());
        s.gpu_util = f32::NAN;
        f.update(&s);
        assert!(!f.gpu_known());
        assert!((f.gpu_frac - 0.05).abs() < 1e-6);
    }

    #[test]
    fn history_takes_a_sample_every_half_second() {
        let mut f = Flower::new(&topology());
        let s = snapshot([1.0; 4]);
        for _ in 0..HISTORY_TICKS - 1 {
            f.update(&s);
        }
        assert_eq!(f.history_head, 0);
        f.update(&s);
        assert_eq!(f.history_head, 1);
        assert!((f.history[0] - f.load(0)).abs() < 1e-6);
        assert_eq!(f.history[1], 0.0);
        // The ring wraps after 45 s.
        for _ in 0..HISTORY_TICKS as usize * HISTORY {
            f.update(&s);
        }
        assert_eq!(f.history_head, 1);
        assert!(f.history.iter().all(|v| *v > 0.9));
    }

    #[test]
    fn petal_profile_is_a_leaf() {
        let f = Flower::new(&topology());
        let p = f.petal_profile;
        assert_eq!((p[0], p[PETAL_STEPS * 2]), (0.0, 0.0));
        assert!(p[PETAL_STEPS].abs() < 1e-3, "the tip is a point");
        assert!((p[PETAL_STEPS / 2] - 1.0).abs() < 1e-6, "widest half way up");
        assert!(
            (p[PETAL_STEPS + PETAL_STEPS / 2] + 1.0).abs() < 1e-6,
            "mirrored on the way down"
        );
    }

    #[test]
    fn a_full_petal_reaches_its_full_length_and_the_layers_alternate() {
        let mut f = Flower::new(&topology());
        for _ in 0..300 {
            f.update(&snapshot([1.0, 0.0, 0.0, 0.0]));
        }
        let scene = draw(|c| f.draw(c, 410.0, 410.0, 1.0, false));
        let blends: Vec<Blend> = scene
            .ops()
            .iter()
            .filter_map(|op| match op {
                Op::Shapes { blend, .. } => Some(*blend),
                Op::Trail | Op::Image(_) => None,
            })
            .collect();
        // History and pair arcs, glow, petals, beads, gauges and orb, orb glow, labels.
        use Blend::{Add, Alpha};
        assert_eq!(blends, vec![Alpha, Add, Alpha, Add, Alpha, Add, Alpha]);
        let scene = draw(|c| f.draw_petals(c, 410.0, 410.0, 1.0));
        // Slot 0 points up: its glow reaches 1.08 petal lengths above the base circle.
        let top = (0..scene.vertex_count())
            .filter_map(|i| scene.vertex_pos(i))
            .filter(|p| (p[0] - 410.0).abs() < 30.0)
            .map(|p| p[1])
            .fold(f32::MAX, f32::min);
        let glow_tip = 410.0 - (BASE_R + (MIN_LEN + MAX_LEN) * 1.08);
        assert!((top - glow_tip).abs() < 0.5, "{top} vs {glow_tip}");
    }

    #[test]
    fn core_colour_follows_temperature_and_is_neutral_without_a_sensor() {
        let mut f = Flower::new(&topology());
        assert_eq!(f.core_hue(), 200.0);
        f.temp_c = 20.0;
        assert_eq!(f.core_hue(), 195.0);
        f.temp_c = 62.5;
        assert!((f.core_hue() - 97.5).abs() < 1e-4);
        f.temp_c = 120.0;
        assert_eq!(f.core_hue(), 0.0);
    }

    fn texts(scene: &Scene) -> Vec<&str> {
        scene.texts().iter().map(|t| t.text.as_str()).collect()
    }

    #[test]
    fn centre_text_and_labels() {
        let mut f = Flower::new(&topology());
        let mut s = snapshot([1.0, f32::NAN, 0.0, 0.2]);
        s.temp_c = 47.25;
        for _ in 0..400 {
            f.update(&s);
        }
        let scene = draw(|c| f.draw(c, 410.0, 410.0, 1.0, false));
        assert_eq!(
            texts(&scene),
            vec![
                "30%",
                "47.2°C",
                "cpu0  100%",
                "cpu1  n/a",
                "cpu2  0%",
                "cpu3  20%"
            ]
        );
        // Font sizes: 32 and 14 px at u = 1; the overlay makes the centre 1.1 times larger and drops labels.
        assert_eq!((scene.texts()[0].px, scene.texts()[2].px), (32, 14));
        let compact = draw(|c| f.draw(c, 410.0, 410.0, 1.0, true));
        assert_eq!(texts(&compact), vec!["30%", "47.2°C"]);
        assert_eq!(compact.texts()[0].px, 35);
        // Without a temperature sensor the orb says "CPU".
        f.temp_c = f32::NAN;
        let plain = draw(|c| f.draw(c, 410.0, 410.0, 1.0, true));
        assert_eq!(texts(&plain)[1], "CPU");
    }

    #[test]
    fn busy_petals_shed_more_particles_from_their_tips() {
        let mut f = Flower::new(&topology());
        for _ in 0..400 {
            f.update(&snapshot([1.0, 0.0, 0.0, 0.0]));
        }
        let mut field = ParticleField::new(10_000, 5);
        for _ in 0..100 {
            f.emit(&mut field, 410.0, 410.0, 1.0);
        }
        // Slot 0 at full load sheds 5 a step; idle slots shed none.
        assert!((495..=505).contains(&field.alive()), "{}", field.alive());
        // All of them start near slot 0's tip, straight up from the centre.
        let tip = BASE_R + MIN_LEN + MAX_LEN;
        for (from, _, _) in field.streaks() {
            let (dx, dy) = (from[0] - 410.0, from[1] - 410.0);
            let r = (dx * dx + dy * dy).sqrt();
            assert!(r <= tip + 1.0 && r >= tip * 0.85 - 1.0, "{r}");
            // Within 0.12 rad of straight up.
            assert!(dy < 0.0 && (dx / -dy).abs() < 0.125, "{from:?}");
        }
    }

    #[test]
    fn backdrop_has_four_rings_and_a_spoke_per_thread() {
        let f = Flower::new(&topology());
        let scene = draw(|c| f.draw_backdrop(c, 410.0, 410.0, 1.0));
        assert_eq!(scene.ops().len(), 1);
        // Outermost point: the spokes end at RING_OUT.
        let right = (0..scene.vertex_count())
            .filter_map(|i| scene.vertex_pos(i))
            .map(|p| p[0])
            .fold(f32::MIN, f32::max);
        assert!((right - (410.0 + RING_OUT)).abs() < 0.6, "{right}");
    }

    #[test]
    fn a_machine_without_cpus_draws_without_dividing_by_zero() {
        let f = Flower::new(&Topology::from_cores(&[], "none"));
        let scene = draw(|c| {
            f.draw_backdrop(c, 100.0, 100.0, 1.0);
            f.draw(c, 100.0, 100.0, 1.0, false);
        });
        assert!((0..scene.vertex_count()).all(|i| scene.vertex_pos(i).is_some_and(|p| p[0].is_finite())));
    }

    #[test]
    fn the_overlays_centre_text_stays_inside_the_orb_at_every_load() {
        use crate::canvas::{TextMeasure, font_px};
        let mut fonts = crate::text::Fonts::embedded_only();
        // Overlay sides from 15 % of a 1080p screen height up to half a 4K one. Smaller overlays hit the 6 px font
        // minimum, where nothing can fit.
        for side in [324.0f32, 540.0, 800.0, 1080.0] {
            let u = side / 820.0;
            for load in 0..=100u32 {
                // The orb at its smallest for this load (the pulse takes 1.5 units off).
                let r = (40.0 + 18.0 * load as f32 / 100.0 - 1.5) * u;
                let percent = fonts.measure(&format!("{load}%"), font_px(32.0 * u * COMPACT_TEXT));
                assert!(percent.width / 2.0 < 0.9 * r, "{load}% at side {side}");
                for below in ["88.8°C", "CPU"] {
                    let t = fonts.measure(below, font_px(14.0 * u * COMPACT_TEXT));
                    let corner = (t.width / 2.0).hypot(20.0 * u * COMPACT_TEXT + t.ascent / 2.0);
                    assert!(corner < 0.95 * r, "{below} at {load}%, side {side}");
                }
            }
        }
    }
}
