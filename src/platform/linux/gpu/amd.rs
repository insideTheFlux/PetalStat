//! AMD cards: the amdgpu driver keeps the load, the memory and the temperature in files.

use super::{Source, text};
use crate::gpu::{GpuReading, LABEL_PLAIN};
use std::path::{Path, PathBuf};

const GIB: f32 = 1_073_741_824.0;
const LOAD: &str = "gpu_busy_percent";

pub(super) struct Amd {
    device: PathBuf,
    /// Temperature of the chip, in thousandths of a degree.
    temperature: Option<PathBuf>,
}

impl Amd {
    /// Whether the card in this device folder reports its load this way.
    pub(super) fn fits(device: &Path) -> bool {
        device.join(LOAD).is_file()
    }

    pub(super) fn new(device: &Path) -> Self {
        let sensors = std::fs::read_dir(device.join("hwmon")).ok();
        Self {
            device: device.to_path_buf(),
            temperature: sensors
                .into_iter()
                .flatten()
                .filter_map(|e| Some(e.ok()?.path().join("temp1_input")))
                .find(|path| path.is_file()),
        }
    }

    fn number(&self, file: &str) -> f32 {
        number(&self.device.join(file))
    }
}

fn number(path: &Path) -> f32 {
    text(path)
        .and_then(|text| text.parse().ok())
        .filter(|n: &f32| n.is_finite())
        .unwrap_or(f32::NAN)
}

impl Source for Amd {
    fn sample(&mut self) -> GpuReading {
        GpuReading {
            percent: self.number(LOAD),
            temp_c: self
                .temperature
                .as_ref()
                .map_or(f32::NAN, |path| number(path) / 1000.0),
            mem_used_gib: self.number("mem_info_vram_used") / GIB,
            mem_total_gib: self.number("mem_info_vram_total") / GIB,
            label: LABEL_PLAIN,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::Tree;
    use super::*;

    #[test]
    fn load_memory_and_temperature_come_from_the_drivers_files() {
        let tree = Tree::new("amd");
        tree.file("gpu_busy_percent", "43\n");
        tree.file("mem_info_vram_used", "2147483648\n");
        tree.file("mem_info_vram_total", "17163091968\n");
        tree.file("hwmon/hwmon4/name", "amdgpu\n");
        tree.file("hwmon/hwmon4/temp1_input", "51000\n");
        assert!(Amd::fits(tree.path()));
        let reading = Amd::new(tree.path()).sample();
        assert_eq!((reading.percent, reading.temp_c), (43.0, 51.0));
        assert_eq!(reading.mem_used_gib, 2.0);
        assert!((reading.mem_total_gib - 15.98).abs() < 0.01);
    }

    #[test]
    fn whatever_is_missing_is_not_a_number() {
        let tree = Tree::new("amd-bare");
        assert!(!Amd::fits(tree.path()));
        tree.file("gpu_busy_percent", "\n");
        let reading = Amd::new(tree.path()).sample();
        assert!(reading.percent.is_nan() && reading.temp_c.is_nan());
        assert!(reading.mem_used_gib.is_nan() && reading.mem_total_gib.is_nan());
    }
}
