//! One normal window per user session, as `acquireNormalInstance()` in `reference/WindowsPackage.pde`: a named
//! mutex says who is first, and a named event lets a later launch ask the first one to show its window. No
//! files and no ports; the only thing that ever crosses is the event, which means "show the window".
#![allow(unsafe_code)]

use crate::error::{Error, Result};
use crate::platform::{Claim, InstanceGuard};
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, OpenEventW, SetEvent, WaitForSingleObject,
};
use windows::core::PCWSTR;

/// Names in the session's `Local\` namespace.
const MUTEX_NAME: &str = "Local\\PetalStat-Instance";
const EVENT_NAME: &str = "Local\\PetalStat-Show";
/// The overlay's own pair: one overlay at a time, and its event means "close".
const OVERLAY_MUTEX_NAME: &str = "Local\\PetalStat-Overlay";
const OVERLAY_CLOSE_NAME: &str = "Local\\PetalStat-Overlay-Close";

/// A kernel handle closed on drop. Kernel handles may be used from any thread.
struct Owned(HANDLE);

// SAFETY: a mutex or event handle is just an index into the process's handle table; the kernel objects behind
// them are thread-safe, and every use here (wait, signal, close) is allowed from any thread.
unsafe impl Send for Owned {}
// SAFETY: as above, shared use of the handle (waiting, signalling) needs no further synchronisation.
unsafe impl Sync for Owned {}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the handle came from a successful Create call and is closed exactly once, here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// The first instance: holds the mutex (which keeps later launches out) and the event they signal.
struct First {
    _mutex: Owned,
    event: Owned,
}

impl InstanceGuard for First {
    fn wait_for_request(&self, timeout: Duration) -> bool {
        let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: `event` is a valid event handle owned by `self` for as long as this call runs.
        unsafe { WaitForSingleObject(self.event.0, millis) == WAIT_OBJECT_0 }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn failed(what: &str, e: &windows::core::Error) -> Error {
    Error::Sensor(format!("{what}: {e}"))
}

/// Claims the first-instance role under `mutex` / `event` names. A later launch signals the event unless
/// `silent` and gets [`Claim::Second`].
fn claim_named(mutex: &str, event: &str, silent: bool) -> Result<Claim> {
    let (mutex_name, event_name) = (wide(mutex), wide(event));
    // SAFETY: both names are null-terminated UTF-16 buffers that live until the calls return; the security
    // attributes are null (defaults), which the API allows.
    let (mutex_handle, existed) = unsafe {
        let handle =
            CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr())).map_err(|e| failed("CreateMutexW", &e))?;
        // The last error is only meaningful straight after the call.
        (Owned(handle), GetLastError() == ERROR_ALREADY_EXISTS)
    };
    // SAFETY: as above; an auto-reset event that starts unsignalled.
    let event_handle = unsafe {
        Owned(
            CreateEventW(None, false, false, PCWSTR(event_name.as_ptr()))
                .map_err(|e| failed("CreateEventW", &e))?,
        )
    };
    if existed {
        if !silent {
            // SAFETY: `event_handle` is a valid event handle.
            unsafe { SetEvent(event_handle.0) }.map_err(|e| failed("SetEvent", &e))?;
        }
        return Ok(Claim::Second);
    }
    Ok(Claim::First(Box::new(First {
        _mutex: mutex_handle,
        event: event_handle,
    })))
}

/// Claims the role of the one normal-window instance of this user session.
pub(super) fn claim(silent: bool) -> Result<Claim> {
    claim_named(MUTEX_NAME, EVENT_NAME, silent)
}

/// Claims the role of the one overlay of this user session. A later overlay launch leaves quietly (it does not
/// signal: the overlay's event means "close").
pub(super) fn claim_overlay() -> Result<Claim> {
    claim_named(OVERLAY_MUTEX_NAME, OVERLAY_CLOSE_NAME, true)
}

/// Asks the running overlay to close. `Ok(false)` when there is none.
pub(super) fn close_overlay() -> Result<bool> {
    signal_existing(OVERLAY_CLOSE_NAME)
}

/// Signals the event `name` if some process holds it; never creates it. `Ok(false)` when it does not exist.
fn signal_existing(name: &str) -> Result<bool> {
    let name = wide(name);
    // SAFETY: the name is a null-terminated UTF-16 buffer that lives until the call returns. Opening (not creating)
    // means a missing event is an error, not a new object.
    let Ok(handle) = (unsafe { OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) }) else {
        return Ok(false);
    };
    let event = Owned(handle);
    // SAFETY: `event` is a valid event handle opened with the right to signal it.
    unsafe { SetEvent(event.0) }.map_err(|e| failed("SetEvent", &e))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(test: &str) -> (String, String) {
        let id = std::process::id();
        (
            format!("Local\\PetalStat-Test-{test}-{id}"),
            format!("Local\\PetalStat-Test-{test}-{id}-event"),
        )
    }

    fn first(claim: Result<Claim>) -> Box<dyn InstanceGuard> {
        match claim.unwrap() {
            Claim::First(guard) => guard,
            Claim::Second => panic!("expected to be first"),
        }
    }

    #[test]
    fn the_second_claim_loses_and_asks_the_first_to_show() {
        let (m, e) = names("show");
        let guard = first(claim_named(&m, &e, false));
        // Nothing has asked yet.
        assert!(!guard.wait_for_request(Duration::from_millis(20)));
        assert!(matches!(claim_named(&m, &e, false).unwrap(), Claim::Second));
        assert!(
            guard.wait_for_request(Duration::from_millis(500)),
            "the request was not delivered"
        );
        // One request is one wake-up (auto-reset).
        assert!(!guard.wait_for_request(Duration::from_millis(20)));
    }

    #[test]
    fn a_silent_second_launch_exits_without_asking() {
        let (m, e) = names("silent");
        let guard = first(claim_named(&m, &e, true));
        assert!(matches!(claim_named(&m, &e, true).unwrap(), Claim::Second));
        assert!(!guard.wait_for_request(Duration::from_millis(50)));
    }

    #[test]
    fn the_role_is_free_again_once_the_first_instance_is_gone() {
        let (m, e) = names("release");
        drop(first(claim_named(&m, &e, false)));
        let again = first(claim_named(&m, &e, false));
        drop(again);
    }

    #[test]
    fn a_close_request_reaches_the_holder_and_nothing_is_created_without_one() {
        let (m, e) = names("close");
        // No holder: nothing to signal, and the event is not created by asking.
        assert!(!signal_existing(&e).unwrap());
        let guard = first(claim_named(&m, &e, true));
        assert!(signal_existing(&e).unwrap());
        assert!(guard.wait_for_request(Duration::from_millis(500)));
        drop(guard);
        assert!(!signal_existing(&e).unwrap(), "the event goes with its holder");
    }

    #[test]
    fn the_real_names_work_too() {
        // Nothing else holds them in a test run, unless the user's own PetalStat is open: then skip.
        match claim(true) {
            Ok(Claim::First(guard)) => assert!(!guard.wait_for_request(Duration::from_millis(1))),
            Ok(Claim::Second) => eprintln!("skipping: PetalStat is already running"),
            Err(e) => eprintln!("skipping: {e}"),
        }
    }
}
