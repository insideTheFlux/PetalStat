//! macOS implementation of [`Platform`], for Intel and Apple processors: what the system tells every program, without
//! any rights.

use crate::error::{Error, Result};
use crate::geometry::Rect;
use crate::gpu::GpuCounters;
use crate::platform::{Claim, LocalTime, Platform, unix};
use crate::sensors::Reading;
use crate::topology::CoreId;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

mod app;
mod gpu;
mod login;
mod processor;
mod screen;
mod sensors;

pub(crate) use app::{on_reopen, show_in_dock, show_on_every_space};

/// macOS services.
#[derive(Debug, Default)]
pub struct MacPlatform {
    sensors: Mutex<sensors::Sensors>,
}

impl MacPlatform {
    /// Creates the platform handle.
    pub fn new() -> Self {
        Self::default()
    }
}

impl Platform for MacPlatform {
    fn name(&self) -> &'static str {
        "macOS"
    }

    fn settings_dir(&self) -> Result<PathBuf> {
        Ok(unix::home()?
            .join("Library/Application Support")
            .join(crate::APP_NAME))
    }

    fn logical_cores(&self) -> Result<Vec<CoreId>> {
        processor::logical_cores()
    }

    fn cpu_model(&self) -> Result<String> {
        processor::cpu_model()
    }

    fn gpu_counters(&self) -> Result<Box<dyn GpuCounters>> {
        Ok(Box::new(gpu::MacGpu::open()?))
    }

    fn hw_sensors(&self) -> Result<Vec<Reading>> {
        let mut sensors = self.sensors.lock().unwrap_or_else(PoisonError::into_inner);
        let readings = sensors.read()?;
        if readings.is_empty() {
            return Err(Error::Sensor("this Mac reports no temperature".into()));
        }
        Ok(readings)
    }

    // The running instances find each other in the settings folder. `$TMPDIR` would be the usual place, but macOS
    // removes what lies there unused for some days.
    fn claim_instance(&self, silent: bool) -> Result<Claim> {
        unix::instance::claim(&self.settings_dir()?, silent)
    }

    fn claim_overlay(&self) -> Result<Claim> {
        unix::instance::claim_overlay(&self.settings_dir()?)
    }

    fn close_overlay(&self) -> Result<bool> {
        unix::instance::close_overlay(&self.settings_dir()?)
    }

    fn startup_enabled(&self) -> Result<bool> {
        Ok(login::enabled(&login::agents_in(&unix::home()?)))
    }

    fn set_startup(&self, enabled: bool) -> Result<()> {
        let agents = login::agents_in(&unix::home()?);
        if enabled {
            login::enable(&agents, &crate::platform::own_exe()?)
        } else {
            login::disable(&agents)
        }
    }

    fn screenshots_dir(&self) -> Result<PathBuf> {
        unix::screenshots_dir(|| Ok(unix::home()?.join("Pictures")))
    }

    fn local_time(&self) -> Result<LocalTime> {
        unix::local_time()
    }

    fn screen(&self) -> Result<Rect> {
        screen::whole()
    }

    fn work_area(&self) -> Result<Rect> {
        screen::work_area()
    }

    fn handle_count(&self) -> Result<u32> {
        unix::open_files(Path::new("/dev/fd"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_have_their_own_folder_in_application_support() {
        let platform = MacPlatform::new();
        assert_eq!(platform.name(), "macOS");
        let dir = platform.settings_dir().unwrap();
        assert!(dir.ends_with("Library/Application Support/PetalStat"));
        assert!(platform.previous_settings_dir().is_none());
        if std::env::var_os("CPU_BLOOM_PICTURES").is_none() {
            assert!(
                platform
                    .screenshots_dir()
                    .unwrap()
                    .ends_with("Pictures/PetalStat")
            );
        }
    }

    #[test]
    fn this_macs_temperatures_are_plausible_where_there_are_any() {
        match MacPlatform::new().hw_sensors() {
            Ok(readings) => {
                let chosen = crate::sensors::select(&readings);
                eprintln!("{chosen:?}");
                for celsius in [chosen.cpu_temp_c, chosen.gpu_temp_c].into_iter().flatten() {
                    assert!((0.0..120.0).contains(&celsius));
                }
            }
            Err(e) => eprintln!("skipping: {e}"),
        }
    }

    #[test]
    fn asking_for_the_login_item_changes_nothing() {
        let platform = MacPlatform::new();
        let before = platform.startup_enabled().unwrap();
        assert_eq!(platform.startup_enabled().unwrap(), before);
    }

    #[test]
    fn open_files_are_counted() {
        assert!(MacPlatform::new().handle_count().unwrap() > 2);
    }
}
