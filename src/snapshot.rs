//! The sampler's output: one immutable reading of the machine, shared as `Arc<Snapshot>`.
//!
//! A missing sensor is `NaN` (or `None` for non-numeric values), never zero: zero would read as idle.

/// One reading of CPU, memory, temperature and GPU state. Mirrors the fields of the original's `SystemSampler`.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// Load per logical CPU, `0.0..=1.0`, indexed by logical CPU.
    pub usage: Vec<f32>,
    /// RAM in use, GiB.
    pub mem_used_gib: f32,
    /// Total RAM, GiB.
    pub mem_total_gib: f32,
    /// Load average over 1, 5 and 15 minutes (Linux and macOS), `None` where the system keeps none.
    pub load_avg: Option<[f32; 3]>,
    /// CPU temperature in °C, `NaN` when there is no sensor.
    pub temp_c: f32,
    /// GPU utilisation, `0.0..=1.0`, `NaN` when unavailable.
    pub gpu_util: f32,
    /// GPU temperature in °C, `NaN` when unavailable.
    pub gpu_temp_c: f32,
    /// GPU memory in use, GiB, `NaN` when unavailable.
    pub gpu_mem_used_gib: f32,
    /// GPU memory total, GiB, `NaN` when unavailable.
    pub gpu_mem_total_gib: f32,
    /// CPU fans as `(label, rpm)`; empty when no hardware monitor reports them.
    pub cpu_fans: Vec<(String, f32)>,
    /// Display label for the GPU line.
    pub gpu_label: String,
}

impl Snapshot {
    /// A snapshot with `cpu_count` idle-looking slots of unknown value: every sensor is missing.
    pub fn empty(cpu_count: usize) -> Self {
        Self {
            usage: vec![f32::NAN; cpu_count],
            mem_used_gib: f32::NAN,
            mem_total_gib: f32::NAN,
            load_avg: None,
            temp_c: f32::NAN,
            gpu_util: f32::NAN,
            gpu_temp_c: f32::NAN,
            gpu_mem_used_gib: f32::NAN,
            gpu_mem_total_gib: f32::NAN,
            cpu_fans: Vec::new(),
            gpu_label: String::from("GPU"),
        }
    }

    /// Mean load over the logical CPUs that have a value, or `None` when none do.
    pub fn mean_usage(&self) -> Option<f32> {
        let known: Vec<f32> = self.usage.iter().copied().filter(|v| !v.is_nan()).collect();
        if known.is_empty() {
            None
        } else {
            Some(known.iter().sum::<f32>() / known.len() as f32)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_snapshot_has_no_values() {
        let s = Snapshot::empty(4);
        assert_eq!(s.usage.len(), 4);
        assert!(s.temp_c.is_nan() && s.gpu_util.is_nan() && s.load_avg.is_none());
        assert_eq!(s.mean_usage(), None);
    }

    #[test]
    fn mean_ignores_missing() {
        let mut s = Snapshot::empty(3);
        s.usage = vec![0.5, f32::NAN, 1.0];
        assert_eq!(s.mean_usage(), Some(0.75));
    }
}
