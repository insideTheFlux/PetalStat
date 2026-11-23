//! Copies HWiNFO's shared memory (`Global\HWiNFO_SENS_SM2`) into a byte buffer. `unsafe` is limited to opening,
//! mapping, measuring and copying the view; parsing happens in safe code (`crate::sensors`).
#![allow(unsafe_code)]

use crate::error::{Error, Result};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Memory::{
    FILE_MAP_READ, MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW,
    UnmapViewOfFile, VirtualQuery,
};
use windows::core::w;

/// Larger views are refused (HWiNFO's is a few hundred KiB).
const MAX_BYTES: usize = 16 * 1024 * 1024;

/// Closes the mapping handle and unmaps the view on every path.
struct Mapping {
    handle: HANDLE,
    view: Option<MEMORY_MAPPED_VIEW_ADDRESS>,
}

impl Drop for Mapping {
    fn drop(&mut self) {
        if let Some(view) = self.view.take() {
            // SAFETY: `view` came from `MapViewOfFile` and is unmapped exactly once, here.
            let _ = unsafe { UnmapViewOfFile(view) };
        }
        // SAFETY: `handle` came from `OpenFileMappingW` and is closed exactly once, here.
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

/// A snapshot of HWiNFO's shared memory, or an error when HWiNFO is not running or not sharing.
pub fn read() -> Result<Vec<u8>> {
    let missing = |what: String| Error::Sensor(format!("HWiNFO shared memory: {what}"));
    // SAFETY: the name is a static NUL-terminated wide string; read-only access, no inheritance.
    let handle = unsafe { OpenFileMappingW(FILE_MAP_READ.0, false, w!(r"Global\HWiNFO_SENS_SM2")) }
        .map_err(|e| missing(e.message()))?;
    let mut mapping = Mapping { handle, view: None };
    // SAFETY: `handle` is an open file-mapping handle; mapping the whole object read-only.
    let view = unsafe { MapViewOfFile(mapping.handle, FILE_MAP_READ, 0, 0, 0) };
    if view.Value.is_null() {
        return Err(missing("could not map the view".into()));
    }
    mapping.view = Some(view);
    let mut info = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: `view.Value` is the start of a live mapping; `info` is a valid out-buffer of the size passed.
    let written = unsafe {
        VirtualQuery(
            Some(view.Value.cast_const()),
            &mut info,
            std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    let region = info.RegionSize;
    if written == 0 || region < HEADER {
        return Err(missing(format!("unexpected view size {region}")));
    }
    // The view is usually far larger than what HWiNFO uses: read the header, then copy only the used part.
    let mut header = [0u8; HEADER];
    // SAFETY: the view is readable for `region >= HEADER` bytes; `header` is a separate local buffer.
    unsafe {
        std::ptr::copy_nonoverlapping(view.Value.cast::<u8>(), header.as_mut_ptr(), HEADER);
    }
    let used = used_bytes(&header).filter(|&n| n <= region && n <= MAX_BYTES);
    let Some(used) = used else {
        return Err(missing("header does not fit the view".into()));
    };
    let mut bytes = vec![0u8; used];
    // SAFETY: `used <= region`, the readable size of the view from `VirtualQuery` on its base; `bytes` has exactly
    // `used` bytes and does not overlap the view. HWiNFO may update values meanwhile: a torn value is only a wrong
    // number for one second, and every byte is parsed with bounds checks.
    unsafe {
        std::ptr::copy_nonoverlapping(view.Value.cast::<u8>(), bytes.as_mut_ptr(), used);
    }
    Ok(bytes)
}

/// Size of HWiNFO's header (version 2).
const HEADER: usize = 44;

/// End of the sensor and reading arrays according to the header, or `None` on overflow.
fn used_bytes(header: &[u8; HEADER]) -> Option<usize> {
    let field =
        |at: usize| u32::from_le_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]]) as usize;
    let end = |off: usize, size: usize, count: usize| size.checked_mul(count)?.checked_add(field(off));
    let sensors = end(20, field(24), field(28))?;
    let readings = end(32, field(36), field(40))?;
    Some(sensors.max(readings).max(HEADER))
}
