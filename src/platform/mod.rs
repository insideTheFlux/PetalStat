//! Every OS call sits behind [`Platform`]. macOS and Linux add a sibling module later.

use crate::error::Result;
use crate::geometry::Rect;
use crate::gpu::GpuCounters;
use crate::topology::CoreId;
use std::path::PathBuf;

#[cfg(windows)]
pub mod windows;

/// Sends what the program prints to the terminal it was started from, if any. On Windows the exe is a windowed
/// program (no console window opens beside it), so it has no terminal of its own. Call it first thing in `main`.
pub fn use_parent_terminal() {
    #[cfg(windows)]
    windows::use_parent_terminal();
}

/// A local date and time, for file names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    /// Year, e.g. 2026.
    pub year: u32,
    /// Month, 1..=12.
    pub month: u32,
    /// Day of the month.
    pub day: u32,
    /// Hour, 0..=23.
    pub hour: u32,
    /// Minute.
    pub minute: u32,
    /// Second.
    pub second: u32,
}

impl LocalTime {
    /// The name of a screenshot taken now: `petalstat-YYYYMMDD-HHMMSS.png`.
    pub fn screenshot_name(&self) -> String {
        format!(
            "petalstat-{:04}{:02}{:02}-{:02}{:02}{:02}.png",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

/// The result of asking to be the one normal-window instance.
pub enum Claim {
    /// This is the first instance; keep the guard alive and watch it for requests to show the window.
    First(Box<dyn InstanceGuard>),
    /// Another instance is running (and was asked to show itself, unless the launch was silent): exit.
    Second,
}

/// Held by the first instance for as long as it runs.
pub trait InstanceGuard: Send + Sync {
    /// Waits up to `timeout` for a later launch to ask for the window; true when one did.
    fn wait_for_request(&self, timeout: std::time::Duration) -> bool;
}

/// OS services the rest of the app needs.
pub trait Platform: Send + Sync {
    /// Short OS name for logs and the HUD.
    fn name(&self) -> &'static str;
    /// Directory for the settings file (`%APPDATA%\PetalStat` on Windows).
    fn settings_dir(&self) -> Result<PathBuf>;
    /// Where the settings were kept before the rename to PetalStat, if anywhere: they are copied from there once
    /// (see [`crate::settings::adopt_previous`]).
    fn previous_settings_dir(&self) -> Option<PathBuf> {
        None
    }
    /// Package and core of every logical CPU, indexed by logical CPU number.
    fn logical_cores(&self) -> Result<Vec<CoreId>>;
    /// The CPU's marketing name.
    fn cpu_model(&self) -> Result<String>;
    /// Opens the GPU load counters. Call on the thread that will use them: the result is not `Send`.
    fn gpu_counters(&self) -> Result<Box<dyn GpuCounters>>;
    /// Temperatures and fans from the hardware, when a source is available. Windows: PawnIO for the CPU package
    /// temperature (elevated process, user-supplied module), then HWiNFO shared memory for the rest.
    fn hw_sensors(&self) -> Result<Vec<crate::sensors::Reading>>;
    /// Becomes the one normal-window instance of this user session, or tells the running one to show itself.
    /// `silent` launches (the automatic start at login) leave a running instance alone.
    fn claim_instance(&self, silent: bool) -> Result<Claim>;
    /// Becomes the one overlay of this user session; a later overlay launch gets [`Claim::Second`] and leaves
    /// quietly. The guard's requests mean "close the overlay" (sent by [`Platform::close_overlay`]).
    fn claim_overlay(&self) -> Result<Claim>;
    /// Asks the running overlay to close. `Ok(false)` when none is running.
    fn close_overlay(&self) -> Result<bool>;
    /// Whether the app starts by itself (in the tray) when the user logs in.
    fn startup_enabled(&self) -> Result<bool>;
    /// Turns the automatic start at login on or off.
    fn set_startup(&self, enabled: bool) -> Result<()>;
    /// Where screenshots go: the Pictures folder (or `CPU_BLOOM_PICTURES`) plus `CPU Bloom`.
    fn screenshots_dir(&self) -> Result<PathBuf>;
    /// The local date and time.
    fn local_time(&self) -> Result<LocalTime>;
    /// The primary screen's size.
    fn screen(&self) -> Result<Rect>;
    /// The primary screen without the taskbar.
    fn work_area(&self) -> Result<Rect>;
    /// How many OS handles this process has open (for the memory log).
    fn handle_count(&self) -> Result<u32>;
}

/// The platform this binary was built for.
#[cfg(windows)]
pub fn current() -> Box<dyn Platform> {
    Box::new(windows::WindowsPlatform::new())
}

/// The platform this binary was built for (no support yet: every call reports `Unsupported`).
#[cfg(not(windows))]
pub fn current() -> Box<dyn Platform> {
    Box::new(Unsupported)
}

#[cfg(not(windows))]
struct Unsupported;

#[cfg(not(windows))]
impl Platform for Unsupported {
    fn name(&self) -> &'static str {
        "unsupported"
    }
    fn settings_dir(&self) -> Result<PathBuf> {
        Err(crate::error::Error::Unsupported("settings directory"))
    }
    fn logical_cores(&self) -> Result<Vec<CoreId>> {
        Err(crate::error::Error::Unsupported("CPU topology"))
    }
    fn cpu_model(&self) -> Result<String> {
        Err(crate::error::Error::Unsupported("CPU model"))
    }
    fn gpu_counters(&self) -> Result<Box<dyn GpuCounters>> {
        Err(crate::error::Error::Unsupported("GPU counters"))
    }
    fn hw_sensors(&self) -> Result<Vec<crate::sensors::Reading>> {
        Err(crate::error::Error::Unsupported("hardware sensors"))
    }
    fn claim_instance(&self, _silent: bool) -> Result<Claim> {
        Err(crate::error::Error::Unsupported("single instance"))
    }
    fn claim_overlay(&self) -> Result<Claim> {
        Err(crate::error::Error::Unsupported("single overlay"))
    }
    fn close_overlay(&self) -> Result<bool> {
        Ok(false)
    }
    fn screenshots_dir(&self) -> Result<PathBuf> {
        Err(crate::error::Error::Unsupported("screenshot folder"))
    }
    fn local_time(&self) -> Result<LocalTime> {
        Err(crate::error::Error::Unsupported("local time"))
    }
    fn startup_enabled(&self) -> Result<bool> {
        Err(crate::error::Error::Unsupported("start at login"))
    }
    fn set_startup(&self, _enabled: bool) -> Result<()> {
        Err(crate::error::Error::Unsupported("start at login"))
    }
    fn screen(&self) -> Result<Rect> {
        Err(crate::error::Error::Unsupported("screen size"))
    }
    fn work_area(&self) -> Result<Rect> {
        Err(crate::error::Error::Unsupported("work area"))
    }
    fn handle_count(&self) -> Result<u32> {
        Err(crate::error::Error::Unsupported("handle count"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshot_names_are_zero_padded_and_sort_by_time() {
        let t = LocalTime {
            year: 2026,
            month: 1,
            day: 5,
            hour: 3,
            minute: 4,
            second: 9,
        };
        assert_eq!(t.screenshot_name(), "petalstat-20260105-030409.png");
        let later = LocalTime { second: 10, ..t };
        assert!(t.screenshot_name() < later.screenshot_name());
    }
}
