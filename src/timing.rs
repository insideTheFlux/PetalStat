//! `CPU_BLOOM_TIMING=1`: prints how long each start-up step took (milliseconds since the process started) to
//! stderr. Off unless the variable is set.

use std::sync::OnceLock;
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();
static ENABLED: OnceLock<bool> = OnceLock::new();

/// Prints `label` with the time since the first call, when `CPU_BLOOM_TIMING` is set.
pub fn mark(label: &str) {
    let start = *START.get_or_init(Instant::now);
    let on = *ENABLED.get_or_init(|| std::env::var_os("CPU_BLOOM_TIMING").is_some_and(|v| !v.is_empty()));
    if on {
        eprintln!("[{:>6.0} ms] {label}", start.elapsed().as_secs_f64() * 1000.0);
    }
}
