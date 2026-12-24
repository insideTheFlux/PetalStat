//! The processor's name and layout.

use crate::error::{Error, Result};
use crate::topology::CoreId;
use sysinfo::{CpuRefreshKind, RefreshKind, System};

fn system() -> Result<System> {
    let cpus = RefreshKind::nothing().with_cpu(CpuRefreshKind::nothing());
    System::new_with_specifics(cpus).map_err(|e| Error::Sensor(format!("processor: {e}")))
}

/// The core of every logical CPU. A Mac has one processor.
pub(super) fn logical_cores() -> Result<Vec<CoreId>> {
    let logical = system()?.cpus().len();
    let physical = System::physical_core_count().unwrap_or(logical);
    Ok(layout(logical, physical))
}

/// macOS numbers the logical CPUs of an Intel processor so that the threads of a core follow each other (the kernel
/// sorts them by their hardware number, see `cpu_topology_sort` in its source). Apple's cores have one thread each.
fn layout(logical: usize, physical: usize) -> Vec<CoreId> {
    let threads = if physical > 0 && logical.is_multiple_of(physical) {
        logical / physical
    } else {
        1
    };
    (0..logical)
        .map(|cpu| CoreId {
            package: 0,
            core: u32::try_from(cpu / threads.max(1)).unwrap_or(u32::MAX),
        })
        .collect()
}

pub(super) fn cpu_model() -> Result<String> {
    system()?
        .cpus()
        .first()
        .map(|cpu| cpu.brand().trim().to_string())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| Error::Sensor("CPU model".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cores(logical: usize, physical: usize) -> Vec<u32> {
        layout(logical, physical).iter().map(|id| id.core).collect()
    }

    #[test]
    fn threads_of_a_core_are_neighbours() {
        assert_eq!(cores(8, 4), [0, 0, 1, 1, 2, 2, 3, 3], "an Intel Mac");
        assert_eq!(cores(4, 4), [0, 1, 2, 3], "an Apple processor");
        // Numbers that do not fit together: every logical CPU counts as a core.
        assert_eq!(cores(3, 2), [0, 1, 2]);
        assert_eq!(cores(2, 0), [0, 1]);
        assert!(cores(0, 0).is_empty());
    }

    #[test]
    fn this_mac_has_a_name_and_cores() {
        assert!(!cpu_model().unwrap().is_empty());
        let cores = logical_cores().unwrap();
        assert_eq!(cores.len(), system().unwrap().cpus().len());
        assert!(!cores.is_empty());
    }
}
