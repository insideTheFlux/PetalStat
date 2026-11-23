//! Facts about this process for the memory log. `unsafe` is limited to one call.
#![allow(unsafe_code)]

use crate::error::{Error, Result};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};

/// How many OS handles this process has open.
pub fn handle_count() -> Result<u32> {
    let mut count = 0u32;
    // SAFETY: the pseudo handle of the current process needs no closing; `count` is a valid out-pointer.
    unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) }
        .map_err(|e| Error::Sensor(format!("handle count: {}", e.message())))?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_running_process_has_handles() {
        assert!(handle_count().unwrap() > 0);
    }
}
