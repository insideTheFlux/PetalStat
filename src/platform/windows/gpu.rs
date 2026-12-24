//! GPU load through PDH (`\GPU Engine(*)\Utilization Percentage`). No vendor tools, no child processes.
//! `unsafe` is limited to the PDH calls and reading their result buffer.
#![allow(unsafe_code)]

use crate::error::{Error, Result};
use crate::gpu::{GpuCounters, GpuReading, LABEL_BUSIEST, busiest};
use windows::Win32::System::Performance::{
    PDH_FMT, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
};
use windows::core::{PCWSTR, w};

/// `PDH_FMT_NOCAP100`: do not clamp values above 100 (several processes can share an engine).
const NOCAP100: u32 = 0x8000;
/// Refuse absurd buffer sizes instead of allocating them.
const MAX_BUFFER_BYTES: u32 = 16 * 1024 * 1024;
/// Longest instance name we will read, in UTF-16 units.
const MAX_NAME: usize = 512;
/// PDH status values that mean "this item holds a value".
const VALID: [u32; 2] = [0, 1];

/// An open PDH query. Not `Send`: it is created, used and closed on the GPU sampler thread.
pub struct PdhGpuCounters {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
    /// Software renderers to leave out, looked up when the query opens (it is reopened every 10 minutes).
    software: Vec<String>,
}

impl PdhGpuCounters {
    /// Opens the query and primes the rate counter (the first sample needs a previous one).
    pub fn open() -> Result<Self> {
        let failed = |what: &str, status: u32| Error::Sensor(format!("PDH {what}: 0x{status:08x}"));
        let mut query = PDH_HQUERY::default();
        // SAFETY: a null data source means "live data"; `query` is a valid out-pointer on our stack.
        let status = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) };
        if status != 0 {
            return Err(failed("open", status));
        }
        // From here `this` owns the query, so every early return closes it through `Drop`.
        let mut this = Self {
            query,
            counter: PDH_HCOUNTER::default(),
            software: super::adapters::software_adapters(),
        };
        // SAFETY: `this.query` was just opened; the path is a NUL-terminated static wide string; `counter` is a
        // valid out-pointer.
        let status = unsafe {
            PdhAddEnglishCounterW(
                this.query,
                w!(r"\GPU Engine(*)\Utilization Percentage"),
                0,
                &mut this.counter,
            )
        };
        if status != 0 {
            return Err(failed("add counter", status));
        }
        // SAFETY: `this.query` is an open query handle.
        let status = unsafe { PdhCollectQueryData(this.query) };
        if status != 0 {
            return Err(failed("collect", status));
        }
        Ok(this)
    }

    /// Reads every instance's value. `None` on any PDH failure.
    fn read_instances(&self) -> Option<Vec<(String, f64)>> {
        let format = PDH_FMT(PDH_FMT_DOUBLE.0 | NOCAP100);
        let item_size = std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        // Process instances can appear between sizing and reading: retry a bounded number of times.
        for _ in 0..3 {
            let (mut bytes, mut count) = (0u32, 0u32);
            // SAFETY: a null buffer with size 0 asks PDH for the required size; both out-pointers are valid.
            let status =
                unsafe { PdhGetFormattedCounterArrayW(self.counter, format, &mut bytes, &mut count, None) };
            if status != PDH_MORE_DATA || bytes == 0 || bytes > MAX_BUFFER_BYTES {
                return None;
            }
            // `u64` storage keeps the items (pointer + status + double) 8-byte aligned.
            let mut buffer = vec![0u64; (bytes as usize).div_ceil(8)];
            let capacity = buffer.len() * 8;
            let base = buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            // SAFETY: `base` points to `capacity >= bytes` writable, suitably aligned bytes that outlive the call.
            let status = unsafe {
                PdhGetFormattedCounterArrayW(self.counter, format, &mut bytes, &mut count, Some(base))
            };
            if status == PDH_MORE_DATA {
                continue;
            }
            let count = count as usize;
            if status != 0 || count > capacity / item_size {
                return None;
            }
            let mut values = Vec::with_capacity(count);
            let range = buffer.as_ptr_range();
            for i in 0..count {
                // SAFETY: `i < count <= capacity / item_size`, so the item lies inside `buffer`, which PDH filled.
                let item = unsafe { &*base.add(i) };
                if !VALID.contains(&item.FmtValue.CStatus) || item.szName.is_null() {
                    continue;
                }
                // PDH stores the names in the same buffer, after the items. Reject a pointer outside it.
                let name_ptr = item.szName.0.cast_const();
                let end = range.end.cast::<u16>();
                if name_ptr < range.start.cast::<u16>() || name_ptr >= end {
                    continue;
                }
                // SAFETY: `name_ptr` is inside `buffer` (checked above); the slice is clipped to the buffer's
                // end, so reading up to the NUL cannot leave it. `u16` alignment holds for PDH's wide strings.
                let name = unsafe {
                    let available = (end.offset_from(name_ptr) as usize).min(MAX_NAME);
                    let units = std::slice::from_raw_parts(name_ptr, available);
                    let len = units.iter().position(|&u| u == 0).unwrap_or(available);
                    String::from_utf16_lossy(&units[..len])
                };
                // SAFETY: with `PDH_FMT_DOUBLE` and a valid status the union holds `doubleValue`.
                let value = unsafe { item.FmtValue.Anonymous.doubleValue };
                values.push((name, value));
            }
            return Some(values);
        }
        None
    }
}

impl GpuCounters for PdhGpuCounters {
    fn sample(&mut self) -> GpuReading {
        // SAFETY: `self.query` is an open query handle for the lifetime of `self`.
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return GpuReading::MISSING;
        }
        self.read_instances().map_or(GpuReading::MISSING, |v| {
            GpuReading::load(busiest(&v, &self.software), LABEL_BUSIEST)
        })
    }
}

impl Drop for PdhGpuCounters {
    fn drop(&mut self) {
        // SAFETY: `self.query` was opened by `open` and is closed exactly once, here; closing the query also
        // releases its counter.
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CPU-side counters only: this reads Windows' own accounting and never touches the GPU itself.
    #[test]
    fn opens_and_samples_without_crashing() {
        match PdhGpuCounters::open() {
            Ok(mut counters) => {
                std::thread::sleep(std::time::Duration::from_millis(300));
                let v = counters.sample().percent;
                eprintln!("gpu busiest engine: {v}");
                assert!(v.is_nan() || (0.0..=100.0).contains(&v));
            }
            Err(e) => eprintln!("skipping: {e}"),
        }
    }
}
