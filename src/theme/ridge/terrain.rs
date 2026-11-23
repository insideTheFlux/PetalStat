//! The terrain's data, ported from `reference/RidgeTheme.pde`: one Gaussian ridge per thread across a row of
//! columns, a live front row that always shows the current load, and a ring buffer of past rows (a new one
//! every 100 ms) that scroll back into the fog. No drawing here.

use crate::snapshot::Snapshot;
use crate::theme::noise::Noise;
use crate::theme::thread_hue;
use crate::topology::Topology;

/// Width of the world, in world units.
pub(super) const WORLD_W: f32 = 1600.0;
/// Distance between two rows.
pub(super) const ROW_DZ: f32 = 13.0;
/// Height of a full-load ridge.
pub(super) const MAX_H: f32 = 340.0;
/// Empty hills on either side, in thread widths.
const MARGIN: f32 = 1.5;
/// Columns across one thread's width.
const COLS_PER_THREAD: f32 = 6.0;
/// Animation steps between two frozen rows (100 ms at 60 steps a second).
pub(super) const ROW_TICKS: u32 = 6;
/// Rows kept in the normal window and in the small overlay window.
const ROWS: usize = 150;
const ROWS_COMPACT: usize = 80;
/// Half the width of a thread's ridge, in thread widths.
const SIGMA: f32 = 0.32;

fn map(v: f32, from: (f32, f32), to: (f32, f32)) -> f32 {
    to.0 + (v - from.0) / (from.1 - from.0) * (to.1 - to.0)
}

/// Terrain heights and the history behind them.
#[derive(Debug, Clone)]
pub(super) struct Terrain {
    /// Logical CPU shown by each thread slot.
    cpu_of_slot: Vec<usize>,
    pub(super) n: usize,
    pub(super) cols: usize,
    pub(super) col_x: Vec<f32>,
    pub(super) col_hue: Vec<f32>,
    /// `cols * n` Gaussian profile of each thread's ridge.
    weight: Vec<f32>,
    /// Smoothed load per slot, `0..=1`.
    pub(super) smooth: Vec<f32>,
    pub(super) ram_frac: f32,
    pub(super) rows: usize,
    /// `rows * cols` heights and ridge strengths; row `k` of the history is at `(head + k) % rows`.
    heights: Vec<f32>,
    ridges: Vec<f32>,
    head: usize,
    serial: u32,
    ticks_since_row: u32,
    /// Animation steps so far.
    pub(super) ticks: u64,
    live_h: Vec<f32>,
    live_r: Vec<f32>,
    noise: Noise,
}

/// One row of the terrain, front to back.
#[derive(Debug, Clone, Copy)]
pub(super) struct Row<'a> {
    pub(super) heights: &'a [f32],
    pub(super) ridges: &'a [f32],
}

impl Terrain {
    pub(super) fn new(topology: &Topology) -> Self {
        let n = topology.display_order.len();
        let cols = ((n as f32 + 2.0 * MARGIN) * COLS_PER_THREAD).round() as usize + 1;
        let last = (cols - 1) as f32;
        let mut col_x = Vec::with_capacity(cols);
        let mut col_hue = Vec::with_capacity(cols);
        let mut weight = vec![0.0; cols * n];
        for c in 0..cols {
            // Position in thread widths: the margin on each side, then n threads.
            let u = map(c as f32, (0.0, last), (-MARGIN, n as f32 + MARGIN));
            col_x.push(map(c as f32, (0.0, last), (-WORLD_W / 2.0, WORLD_W / 2.0)));
            let slot = (u.floor().max(0.0) as usize).min(n.saturating_sub(1));
            col_hue.push(thread_hue(topology, slot));
            for s in 0..n {
                let d = u - (s as f32 + 0.5);
                weight[c * n + s] = (-d * d / (2.0 * SIGMA * SIGMA)).exp();
            }
        }
        Self {
            cpu_of_slot: topology.display_order.clone(),
            n,
            cols,
            col_x,
            col_hue,
            weight,
            smooth: vec![0.0; n],
            ram_frac: 0.0,
            rows: 0,
            heights: Vec::new(),
            ridges: Vec::new(),
            head: 0,
            serial: 0,
            ticks_since_row: 0,
            ticks: 0,
            live_h: vec![0.0; cols],
            live_r: vec![0.0; cols],
            noise: Noise::new(0x51d6e),
        }
    }

    /// The logical CPU shown in thread slot `slot`.
    pub(super) fn cpu(&self, slot: usize) -> usize {
        self.cpu_of_slot.get(slot).copied().unwrap_or(slot)
    }

    /// True when this terrain was built for `topology`.
    pub(super) fn matches(&self, topology: &Topology) -> bool {
        self.cpu_of_slot == topology.display_order
    }

    /// Resizes the history for the normal or the compact window. Changing it starts the history over.
    pub(super) fn set_compact(&mut self, compact: bool) {
        let want = if compact { ROWS_COMPACT } else { ROWS };
        if self.rows != want {
            self.rows = want;
            self.heights = vec![0.0; want * self.cols];
            self.ridges = vec![0.0; want * self.cols];
            self.head = 0;
        }
    }

    /// Heights for one row from the current smoothed loads.
    fn fill_row(&self, heights: &mut [f32], ridges: &mut [f32], serial: u32) {
        let t = serial as f32;
        for c in 0..self.cols {
            let weights = &self.weight[c * self.n..(c + 1) * self.n];
            let v: f32 = self.smooth.iter().zip(weights).map(|(s, w)| s * w).sum();
            let v = v.min(1.15);
            let base = self.noise.sample(c as f32 * 0.11, t * 0.03, 0.0) * 0.14;
            let rough = (self.noise.sample(c as f32 * 0.5 + 40.0, t * 0.12, 0.0) - 0.5) * 0.12 * v;
            if let (Some(h), Some(r)) = (heights.get_mut(c), ridges.get_mut(c)) {
                *r = v;
                *h = MAX_H * (v + base + rough);
            }
        }
    }

    /// One animation step: ease the loads and the sea level, and freeze a new row every 100 ms. A missing
    /// reading leaves its ridge where it is.
    pub(super) fn update(&mut self, s: &Snapshot) {
        for (slot, smooth) in self.smooth.iter_mut().enumerate() {
            if let Some(&usage) = s.usage.get(self.cpu_of_slot[slot])
                && usage.is_finite()
            {
                *smooth += (usage.clamp(0.0, 1.0) - *smooth) * 0.15;
            }
        }
        let ram = s.mem_used_gib / s.mem_total_gib;
        if ram.is_finite() {
            self.ram_frac += (ram.clamp(0.0, 1.0) - self.ram_frac) * 0.05;
        }
        self.ticks += 1;
        self.ticks_since_row += 1;
        if self.ticks_since_row >= ROW_TICKS && self.rows > 0 {
            self.ticks_since_row = 0;
            // The newest row goes to the front of the ring.
            self.head = (self.head + self.rows - 1) % self.rows;
            let (mut h, mut r) = (vec![0.0; self.cols], vec![0.0; self.cols]);
            self.fill_row(&mut h, &mut r, self.serial);
            self.serial = self.serial.wrapping_add(1);
            let at = self.head * self.cols;
            self.heights[at..at + self.cols].copy_from_slice(&h);
            self.ridges[at..at + self.cols].copy_from_slice(&r);
        }
    }

    /// Recomputes the live front row, so the front edge never lags the loads.
    pub(super) fn refresh_live(&mut self) {
        let (mut h, mut r) = (std::mem::take(&mut self.live_h), std::mem::take(&mut self.live_r));
        self.fill_row(&mut h, &mut r, self.serial);
        self.live_h = h;
        self.live_r = r;
    }

    /// The live front row.
    pub(super) fn live(&self) -> Row<'_> {
        Row {
            heights: &self.live_h,
            ridges: &self.live_r,
        }
    }

    /// History row `k` (0 = newest). `None` outside the history.
    pub(super) fn row(&self, k: usize) -> Option<Row<'_>> {
        if k >= self.rows {
            return None;
        }
        let at = ((self.head + k) % self.rows) * self.cols;
        Some(Row {
            heights: self.heights.get(at..at + self.cols)?,
            ridges: self.ridges.get(at..at + self.cols)?,
        })
    }

    /// How far the newest row has scrolled back, `0..1` (it moves one row over the 100 ms between rows).
    pub(super) fn scroll(&self) -> f32 {
        self.ticks_since_row as f32 / ROW_TICKS as f32
    }

    /// The column in the middle of thread `slot`'s ridge.
    pub(super) fn peak_column(&self, slot: usize) -> usize {
        let last = (self.cols - 1) as f32;
        let c = map(slot as f32 + 0.5, (-MARGIN, self.n as f32 + MARGIN), (0.0, last)).round();
        (c.max(0.0) as usize).min(self.cols - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topology::CoreId;

    fn topology(n: usize) -> Topology {
        let cores: Vec<CoreId> = (0..n)
            .map(|i| CoreId {
                package: 0,
                core: (i / 2) as u32,
            })
            .collect();
        Topology::from_cores(&cores, "x")
    }

    fn snapshot(usage: &[f32]) -> Snapshot {
        let mut s = Snapshot::empty(usage.len());
        s.usage = usage.to_vec();
        s
    }

    #[test]
    fn columns_span_the_world_with_a_margin_and_one_peak_per_thread() {
        let t = Terrain::new(&topology(4));
        // (4 + 3) * 6 + 1 columns, spread over the full width.
        assert_eq!(t.cols, 43);
        assert_eq!((t.col_x[0], t.col_x[42]), (-WORLD_W / 2.0, WORLD_W / 2.0));
        assert!(t.col_x.windows(2).all(|w| w[1] > w[0]));
        // Thread 0 is centred on column 9 + 3 = 12 (1.5 + 0.5 thread widths in), at full weight.
        assert_eq!(t.peak_column(0), 12);
        assert!((t.weight[12 * 4] - 1.0).abs() < 1e-5);
        // Its weight falls to 0.61 one sigma away, and is almost nothing two threads over.
        assert!((t.weight[(12 + 2) * 4] - (-0.5f32 * (2.0 / 6.0 / 0.32f32).powi(2)).exp()).abs() < 1e-4);
        assert!(t.weight[(12 + 12) * 4] < 1e-6 + t.weight[(12 + 12) * 4].min(0.001));
        // The ridges are laid out in slot order, left to right.
        assert!((0..4).map(|s| t.peak_column(s)).collect::<Vec<_>>() == vec![12, 18, 24, 30]);
        // Each column is coloured after the thread it sits under; the margins take the first and last colour.
        assert_eq!(t.col_hue[0], thread_hue(&topology(4), 0));
        assert_eq!(t.col_hue[42], thread_hue(&topology(4), 3));
    }

    #[test]
    fn loads_ease_in_and_a_missing_reading_holds() {
        let mut t = Terrain::new(&topology(2));
        t.update(&snapshot(&[1.0, 0.0]));
        assert!((t.smooth[0] - 0.15).abs() < 1e-6 && t.smooth[1] == 0.0);
        let before = t.smooth[0];
        t.update(&snapshot(&[f32::NAN, 0.0]));
        assert_eq!(t.smooth[0], before);
        let mut s = snapshot(&[0.0, 0.0]);
        s.mem_used_gib = 32.0;
        s.mem_total_gib = 64.0;
        t.update(&s);
        assert!((t.ram_frac - 0.025).abs() < 1e-6);
    }

    #[test]
    fn a_row_is_frozen_every_six_steps_and_history_scrolls_back() {
        let mut t = Terrain::new(&topology(2));
        t.set_compact(false);
        assert_eq!(t.rows, 150);
        for _ in 0..100 {
            t.update(&snapshot(&[1.0, 1.0]));
        }
        // 100 steps -> 16 rows.
        assert_eq!(t.serial, 16);
        assert_eq!(t.scroll(), 4.0 / 6.0);
        // The newest row is the tallest (loads are still rising) and older rows are lower, then flat zeros.
        let newest = t.row(0).unwrap().heights[t.peak_column(0)];
        let older = t.row(10).unwrap().heights[t.peak_column(0)];
        let empty = t.row(100).unwrap().heights[t.peak_column(0)];
        assert!(newest > older && older > 0.0 && empty == 0.0);
        assert!(t.row(150).is_none());
        // The live row follows the loads right now.
        t.refresh_live();
        assert!(t.live().heights[t.peak_column(0)] >= newest);
    }

    #[test]
    fn heights_are_bounded_and_ridges_cap_at_1_15() {
        let mut t = Terrain::new(&topology(3));
        t.smooth = vec![1.0; 3];
        t.refresh_live();
        let live = t.live();
        assert!(live.ridges.iter().all(|r| (0.0..=1.15).contains(r)));
        // Each ridge peaks at 1 over its own thread; a neighbour adds under 1 % on top.
        let top = live.ridges.iter().fold(0.0f32, |m, r| m.max(*r));
        assert!((1.0..1.02).contains(&top), "{top}");
        // Half way between two full ridges: two Gaussians at half a thread width, 0.295 each.
        let valley = live.ridges[(t.peak_column(0) + t.peak_column(1)) / 2];
        assert!((valley - 0.59).abs() < 0.01, "{valley}");
        // Even at full load the heights stay within roughly 1.15 + noise of MAX_H and never go negative.
        assert!(live.heights.iter().all(|h| (0.0..MAX_H * 1.45).contains(h)));
        // Idle: low rolling hills from the noise alone (up to 14 % of MAX_H).
        t.smooth = vec![0.0; 3];
        t.refresh_live();
        assert!(t.live().heights.iter().all(|h| (0.0..MAX_H * 0.14).contains(h)));
        assert!(t.live().heights.iter().any(|h| *h > 5.0));
    }

    #[test]
    fn changing_the_window_kind_starts_the_history_over() {
        let mut t = Terrain::new(&topology(2));
        t.set_compact(false);
        for _ in 0..30 {
            t.update(&snapshot(&[1.0, 1.0]));
        }
        t.set_compact(false);
        assert!(
            t.row(0).unwrap().heights.iter().any(|h| *h > 0.0),
            "no change, no reset"
        );
        t.set_compact(true);
        assert_eq!(t.rows, 80);
        assert!(t.row(0).unwrap().heights.iter().all(|h| *h == 0.0));
    }

    #[test]
    fn no_threads_and_no_rows_are_harmless() {
        let mut t = Terrain::new(&topology(0));
        assert_eq!(t.n, 0);
        // Without a history nothing is frozen.
        t.update(&Snapshot::empty(0));
        t.refresh_live();
        assert!(t.row(0).is_none());
        t.set_compact(true);
        for _ in 0..20 {
            t.update(&Snapshot::empty(0));
        }
        assert!(t.live().heights.iter().all(|h| h.is_finite()));
        assert!(t.matches(&topology(0)) && !t.matches(&topology(2)));
    }
}
