//! CPU topology and model on Windows. The only `unsafe` here is the `GetLogicalProcessorInformationEx` call and the
//! walk over its variable-length result buffer.
#![allow(unsafe_code)]

use crate::error::{Error, Result};
use crate::topology::CoreId;
use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
use windows::Win32::System::SystemInformation::{
    GetLogicalProcessorInformationEx, RelationProcessorCore, SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
};

/// `Relationship` and `Size`, the two `u32`s every record starts with.
const RECORD_HEADER: usize = 8;
/// Logical CPUs per processor group (Windows numbers CPUs as `group * 64 + bit`).
const GROUP_SIZE: usize = 64;

/// Reads one `(group, mask)` list per physical core.
fn core_masks() -> Result<Vec<Vec<(u16, usize)>>> {
    let sensor = |what: &str| Error::Sensor(format!("GetLogicalProcessorInformationEx: {what}"));
    let mut length: u32 = 0;
    // SAFETY: a null buffer with length 0 is the documented way to ask for the required size; the call only
    // writes `length`, which is a valid `u32` on our stack.
    let first = unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut length) };
    match first {
        Err(e) if e.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() && length > 0 => {}
        Err(e) => return Err(sensor(&e.to_string())),
        Ok(()) => return Err(sensor("empty result")),
    }
    // A `u64` buffer is 8-byte aligned, enough for the records (which hold a `usize` mask and `u16` group).
    let mut buffer = vec![0u64; (length as usize).div_ceil(8)];
    let base = buffer.as_mut_ptr().cast::<u8>();
    let capacity = buffer.len() * 8;
    // SAFETY: `base` points to `capacity >= length` writable bytes, aligned for the record type; `length` is the
    // size the first call asked for and is updated to the bytes actually written.
    unsafe {
        GetLogicalProcessorInformationEx(
            RelationProcessorCore,
            Some(base.cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>()),
            &mut length,
        )
    }
    .map_err(|e| sensor(&e.to_string()))?;
    let used = (length as usize).min(capacity);

    let mut cores = Vec::new();
    let mut offset = 0usize;
    // Each record starts with `Relationship: u32` and `Size: u32`; the minimum is the fixed header.
    while offset + RECORD_HEADER <= used {
        // SAFETY: `offset < used <= capacity`, and records are packed back to back as the API documents, each
        // starting at an 8-byte boundary relative to the aligned buffer start (sizes are multiples of 8).
        let record = unsafe { &*base.add(offset).cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>() };
        let size = record.Size as usize;
        if size == 0 || offset + size > used {
            break;
        }
        if record.Relationship == RelationProcessorCore {
            // SAFETY: for `RelationProcessorCore` the union holds a `PROCESSOR_RELATIONSHIP`, whose `GroupMask`
            // has `GroupCount` valid entries inside this record (`offset + size <= used` was checked above).
            let masks = unsafe {
                let processor = &record.Anonymous.Processor;
                std::slice::from_raw_parts(processor.GroupMask.as_ptr(), usize::from(processor.GroupCount))
            };
            cores.push(masks.iter().map(|m| (m.Group, m.Mask)).collect());
        }
        offset += size;
    }
    Ok(cores)
}

/// Package and core for every logical CPU, indexed 0..n in Windows order (group, then bit).
///
/// Package is always 0: consumer Windows machines have one socket, and the extra package query is not worth its
/// own `unsafe` block yet.
pub fn logical_cores() -> Result<Vec<CoreId>> {
    let cores = core_masks()?;
    let mut cpus: Vec<(usize, u32)> = Vec::new();
    for (core, masks) in cores.iter().enumerate() {
        for &(group, mask) in masks {
            for bit in 0..GROUP_SIZE {
                if mask >> bit & 1 == 1 {
                    cpus.push((usize::from(group) * GROUP_SIZE + bit, core as u32));
                }
            }
        }
    }
    cpus.sort_unstable_by_key(|&(cpu, _)| cpu);
    if cpus.is_empty() {
        return Err(Error::Sensor("no logical processors reported".into()));
    }
    Ok(cpus
        .into_iter()
        .map(|(_, core)| CoreId { package: 0, core })
        .collect())
}

/// The CPU's marketing name, via `sysinfo`.
pub fn cpu_model() -> Result<String> {
    let mut system = sysinfo::System::new().map_err(|e| Error::Sensor(format!("sysinfo: {e}")))?;
    system.refresh_cpu_specifics(sysinfo::CpuRefreshKind::nothing());
    system
        .cpus()
        .first()
        .map(|c| c.brand().trim().to_string())
        .filter(|b| !b.is_empty())
        .ok_or_else(|| Error::Sensor("CPU brand not reported".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_machine_topology_is_consistent() {
        let cores = logical_cores().unwrap();
        let logical = std::thread::available_parallelism().unwrap().get();
        // available_parallelism can be lower under affinity limits, never higher.
        assert!(cores.len() >= logical, "{} < {logical}", cores.len());
        let t = crate::topology::Topology::from_cores(&cores, "x");
        assert!(t.core_count >= 1 && t.core_count <= t.cpu_count);
        eprintln!(
            "{} logical, {} cores, order {:?}",
            t.cpu_count, t.core_count, t.display_order
        );
    }

    #[test]
    fn model_is_not_empty() {
        assert!(!cpu_model().unwrap().is_empty());
    }
}
