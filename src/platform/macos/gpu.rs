//! The GPU's load, as its driver reports it to the system. A Mac's GPU uses the same memory as everything else, so it
//! has none of its own to show.

use crate::error::{Error, Result};
use crate::gpu::{GpuCounters, GpuReading, LABEL_PLAIN};
use sysinfo::Gpus;

pub(super) struct MacGpu {
    gpus: Gpus,
}

impl MacGpu {
    pub(super) fn open() -> Result<Self> {
        let gpus = Gpus::new_with_refreshed_list().map_err(|e| Error::Sensor(format!("GPU: {e}")))?;
        if gpus.is_empty() {
            return Err(Error::Sensor("no GPU reports its load".into()));
        }
        Ok(Self { gpus })
    }
}

impl GpuCounters for MacGpu {
    fn sample(&mut self) -> GpuReading {
        self.gpus.refresh(true);
        // Some Intel Macs have two. The busier one counts.
        let loads = self.gpus.iter().filter_map(sysinfo::Gpu::usage);
        let percent = loads.reduce(f32::max).unwrap_or(f32::NAN);
        GpuReading::load(percent.clamp(0.0, 100.0), LABEL_PLAIN)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_macs_gpu_reads_or_says_why_not() {
        match MacGpu::open() {
            Ok(mut gpu) => {
                let percent = gpu.sample().percent;
                eprintln!("GPU: {percent} %");
                assert!(percent.is_nan() || (0.0..=100.0).contains(&percent));
            }
            Err(e) => eprintln!("skipping: {e}"),
        }
    }
}
