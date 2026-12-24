//! Linux implementation of [`Platform`], on what the kernel, the X server and the desktop tell every program: no rights,
//! no helper programs and no extra packages needed.

use crate::error::{Error, Result};
use crate::geometry::Rect;
use crate::gpu::GpuCounters;
use crate::platform::{Claim, LocalTime, Platform, unix};
use crate::sensors::Reading;
use crate::topology::CoreId;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

mod autostart;
mod cpu;
mod display;
mod folders;
mod gpu;
mod hwmon;

pub(crate) use display::X11Window;
pub use display::{WindowSystem, window_system};

/// Linux services.
#[derive(Debug)]
pub struct LinuxPlatform {
    hwmon: Mutex<hwmon::Hwmon>,
}

/// The folder that holds `/proc` and `/sys`. The tests use others.
const ROOT: &str = "/";

impl LinuxPlatform {
    /// Creates the platform handle.
    pub fn new() -> Self {
        Self {
            hwmon: Mutex::new(hwmon::Hwmon::new(Path::new(ROOT))),
        }
    }

    /// Where the running instances find each other: the session's own folder, or the settings folder without one.
    fn meeting_place(&self) -> Result<PathBuf> {
        folders::runtime().map_or_else(|| self.settings_dir(), Ok)
    }
}

impl Default for LinuxPlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl Platform for LinuxPlatform {
    fn name(&self) -> &'static str {
        "Linux"
    }

    fn settings_dir(&self) -> Result<PathBuf> {
        Ok(folders::config()?.join("petalstat"))
    }

    // The original CPU Bloom's folder. It has the same files with the same keys.
    fn previous_settings_dir(&self) -> Option<PathBuf> {
        Some(folders::config().ok()?.join("cpu-bloom"))
    }

    fn logical_cores(&self) -> Result<Vec<CoreId>> {
        cpu::logical_cores(Path::new(ROOT))
    }

    fn cpu_model(&self) -> Result<String> {
        cpu::cpu_model(Path::new(ROOT))
    }

    fn gpu_counters(&self) -> Result<Box<dyn GpuCounters>> {
        Ok(Box::new(gpu::LinuxGpu::open(Path::new(ROOT))?))
    }

    fn hw_sensors(&self) -> Result<Vec<Reading>> {
        let mut hwmon = self.hwmon.lock().unwrap_or_else(PoisonError::into_inner);
        let readings = hwmon.read(Instant::now());
        if readings.is_empty() {
            return Err(Error::Sensor("the kernel reports no CPU temperature".into()));
        }
        Ok(readings)
    }

    fn claim_instance(&self, silent: bool) -> Result<Claim> {
        unix::instance::claim(&self.meeting_place()?, silent)
    }

    fn claim_overlay(&self) -> Result<Claim> {
        unix::instance::claim_overlay(&self.meeting_place()?)
    }

    fn close_overlay(&self) -> Result<bool> {
        unix::instance::close_overlay(&self.meeting_place()?)
    }

    fn startup_enabled(&self) -> Result<bool> {
        Ok(autostart::enabled(&folders::config()?.join("autostart")))
    }

    fn set_startup(&self, enabled: bool) -> Result<()> {
        let exe = if enabled {
            Some(crate::platform::own_exe()?)
        } else {
            None
        };
        autostart::set(&folders::config()?.join("autostart"), exe.as_deref())
    }

    fn screenshots_dir(&self) -> Result<PathBuf> {
        unix::screenshots_dir(folders::pictures)
    }

    fn local_time(&self) -> Result<LocalTime> {
        unix::local_time()
    }

    fn screen(&self) -> Result<Rect> {
        display::screen()
    }

    fn work_area(&self) -> Result<Rect> {
        display::work_area()
    }

    fn handle_count(&self) -> Result<u32> {
        unix::open_files(Path::new("/proc/self/fd"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A throwaway folder that stands in for `/`, removed when the test ends.
    pub(super) struct Tree(PathBuf);

    impl Tree {
        pub(super) fn new(test: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("petalstat-tree-{test}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        pub(super) fn path(&self) -> &Path {
            &self.0
        }

        pub(super) fn dir(&self, path: &str) {
            std::fs::create_dir_all(self.0.join(path)).unwrap();
        }

        /// Writes a file, making its folder first.
        pub(super) fn file(&self, path: &str, content: &str) {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }

        /// Makes a link to `target`, which need not exist.
        pub(super) fn link(&self, path: &str, target: &str) {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(target, path).unwrap();
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn folders_are_our_own_and_the_originals() {
        let platform = LinuxPlatform::new();
        assert_eq!(platform.name(), "Linux");
        assert!(platform.settings_dir().unwrap().ends_with("petalstat"));
        assert!(platform.previous_settings_dir().unwrap().ends_with("cpu-bloom"));
        if std::env::var_os("CPU_BLOOM_PICTURES").is_none() {
            assert!(platform.screenshots_dir().unwrap().ends_with("PetalStat"));
        }
    }

    #[test]
    fn this_machines_temperature_is_plausible_where_there_is_one() {
        match LinuxPlatform::new().hw_sensors() {
            Ok(readings) => {
                let chosen = crate::sensors::select(&readings);
                eprintln!("{chosen:?}");
                assert!(chosen.cpu_temp_c.is_none_or(|c| (0.0..120.0).contains(&c)));
            }
            Err(e) => eprintln!("skipping: {e}"),
        }
    }

    #[test]
    fn open_files_are_counted() {
        assert!(LinuxPlatform::new().handle_count().unwrap() > 2);
    }

    #[test]
    fn asking_for_the_startup_entry_changes_nothing() {
        let platform = LinuxPlatform::new();
        let before = platform.startup_enabled().unwrap();
        assert_eq!(platform.startup_enabled().unwrap(), before);
    }
}
