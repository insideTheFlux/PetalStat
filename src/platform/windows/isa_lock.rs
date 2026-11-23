//! The ISA bus lock that Windows hardware monitors share (HWiNFO, LibreHardwareMonitor and the tools built on it):
//! a global named mutex held around every Super I/O access, so two programs never interleave their index and data
//! port writes. PawnIO's LpcIO module asks its callers to hold it; it does not take it itself.
#![allow(unsafe_code)]

use crate::error::{Error, Result};
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    CreateMutexW, MUTEX_MODIFY_STATE, OpenMutexW, ReleaseMutex, SYNCHRONIZATION_SYNCHRONIZE,
    WaitForSingleObject,
};
use windows::core::{PCWSTR, w};

const NAME: PCWSTR = w!(r"Global\Access_ISABUS.HTP.Method");

/// The open mutex. Closed on drop.
#[derive(Debug)]
pub struct IsaBusLock(HANDLE);

// SAFETY: a mutex handle may be used from any thread. Ownership is per thread, which `Guard` handles: it borrows the
// lock, is not `Send`, and releases on the thread that acquired it.
unsafe impl Send for IsaBusLock {}

impl Drop for IsaBusLock {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateMutexW/OpenMutexW and is closed exactly once, here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

impl IsaBusLock {
    /// Opens the shared mutex, creating it if no other program has yet.
    pub fn open() -> Result<Self> {
        // SAFETY: `NAME` is a static NUL-terminated string; default security, not owned initially.
        let created = unsafe { CreateMutexW(None, false, NAME) };
        let handle = match created {
            Ok(handle) => handle,
            // Created by a service with a tighter ACL: ask only for the rights waiting and releasing need.
            // SAFETY: as above; no inheritance.
            Err(_) => unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE | MUTEX_MODIFY_STATE, false, NAME) }
                .map_err(|e| Error::Sensor(format!("ISA bus lock: {}", e.message())))?,
        };
        Ok(Self(handle))
    }

    /// Waits up to `timeout` for the bus. `None` when another program keeps it longer.
    pub fn lock(&self, timeout: Duration) -> Option<Guard<'_>> {
        let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: the handle is an open mutex with SYNCHRONIZE access.
        let result = unsafe { WaitForSingleObject(self.0, millis) };
        // An abandoned mutex (its owner died) is still ours now.
        (result == WAIT_OBJECT_0 || result == WAIT_ABANDONED).then_some(Guard(self))
    }
}

/// Holds the bus; releases it on drop.
#[derive(Debug)]
pub struct Guard<'a>(&'a IsaBusLock);

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        // SAFETY: this thread owns the mutex (a successful wait in `lock`), and it is released exactly once, here.
        let _ = unsafe { ReleaseMutex(self.0.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lock_can_be_taken_released_and_taken_again() {
        // A real global mutex, but held for microseconds: harmless to other monitors.
        let Ok(lock) = IsaBusLock::open() else {
            return; // Not allowed in this session (e.g. a restricted token): nothing to test.
        };
        let first = lock.lock(Duration::from_secs(2));
        assert!(first.is_some());
        drop(first);
        assert!(lock.lock(Duration::from_secs(2)).is_some());
    }
}
