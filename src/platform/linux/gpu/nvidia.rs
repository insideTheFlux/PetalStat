//! NVIDIA cards through NVML, the library behind `nvidia-smi`. It comes with the driver and is opened while the
//! program runs, so the same program works on machines without it.

use super::Source;
use crate::gpu::{GpuReading, LABEL_PLAIN};
use nvml_wrapper::Nvml;
use nvml_wrapper::enum_wrappers::device::TemperatureSensor;
use std::path::Path;

const GIB: f32 = 1_073_741_824.0;

/// PCI addresses (`0000:01:00.0`) of the cards NVIDIA's driver runs.
pub(super) fn cards(root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(root.join("proc/driver/nvidia/gpus")) else {
        return Vec::new();
    };
    let mut cards: Vec<String> = entries
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    cards.sort();
    cards
}

enum Library {
    /// Not in use at the moment.
    Closed,
    Open(Box<Nvml>),
    /// Missing, or of another version than the driver after an update. The counters are opened anew every few
    /// minutes, which is when it is tried again.
    Unusable,
}

/// One card.
pub(super) struct Nvidia {
    address: String,
    library: Library,
}

impl Nvidia {
    pub(super) fn new(address: String) -> Self {
        Self {
            address,
            library: Library::Closed,
        }
    }
}

impl Source for Nvidia {
    fn sample(&mut self) -> GpuReading {
        if matches!(self.library, Library::Closed) {
            self.library = match Nvml::init() {
                Ok(nvml) => Library::Open(Box::new(nvml)),
                Err(e) => {
                    eprintln!("petalstat: NVIDIA's NVML library: {e}");
                    Library::Unusable
                }
            };
        }
        let Library::Open(nvml) = &self.library else {
            return GpuReading::MISSING;
        };
        let Ok(card) = nvml.device_by_pci_bus_id(self.address.as_str()) else {
            return GpuReading::MISSING;
        };
        let memory = card.memory_info().ok();
        let gib = |bytes: u64| bytes as f32 / GIB;
        // Each value on its own: some cards do not report all of them.
        GpuReading {
            percent: card.utilization_rates().map_or(f32::NAN, |u| u.gpu as f32),
            temp_c: card
                .temperature(TemperatureSensor::Gpu)
                .map_or(f32::NAN, |c| c as f32),
            mem_used_gib: memory.as_ref().map_or(f32::NAN, |m| gib(m.used)),
            mem_total_gib: memory.as_ref().map_or(f32::NAN, |m| gib(m.total)),
            label: LABEL_PLAIN,
        }
    }

    fn release(&mut self) {
        if matches!(self.library, Library::Open(_)) {
            self.library = Library::Closed;
        }
    }
}
