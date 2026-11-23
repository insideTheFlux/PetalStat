//! Windows implementation of [`Platform`]. Any `unsafe` OS call lives in this module, with a `// SAFETY:` comment.

use crate::error::{Error, Result};
use crate::geometry::Rect;
use crate::gpu::GpuCounters;
use crate::platform::{Claim, LocalTime, Platform};
use crate::sensors::{Kind, Reading};
use crate::topology::CoreId;
use std::path::PathBuf;
#[cfg(feature = "pawnio")]
use std::sync::Mutex;
#[cfg(feature = "pawnio")]
use std::time::{Duration, Instant};

mod adapters;
mod console;
mod cpu;
mod folders;
mod gpu;
// HWiNFO's shared memory (the `sensors` build feature): the CPU temperature and fans are not in the original, so the
// public build leaves them out.
#[cfg(feature = "sensors")]
mod hwinfo;
mod instance;
// PawnIO (the `pawnio` build feature): needs an elevated process and Intel or NCT6776F hardware, so the default build
// leaves it out (the original reads no CPU temperature or fans on Windows).
#[cfg(feature = "pawnio")]
mod isa_lock;
#[cfg(feature = "pawnio")]
mod pawnio;
mod process;
mod screen;
mod startup;
#[cfg(feature = "pawnio")]
mod superio;

pub use console::use_parent_terminal;

/// How long to wait before trying PawnIO again after it could not start (not installed, not elevated, no module
/// file, a busy bus) or a read failed.
#[cfg(feature = "pawnio")]
const PAWNIO_RETRY: Duration = Duration::from_secs(60);

/// A PawnIO source: opened on first use and kept open; after a failure tried again later; never again once it
/// said this machine does not have the hardware.
#[cfg(feature = "pawnio")]
#[derive(Debug)]
struct Retry<T> {
    source: Option<T>,
    next_try: Option<Instant>,
    absent: bool,
}

#[cfg(feature = "pawnio")]
impl<T> Default for Retry<T> {
    fn default() -> Self {
        Self {
            source: None,
            next_try: None,
            absent: false,
        }
    }
}

#[cfg(feature = "pawnio")]
impl<T> Retry<T> {
    /// The open source, opening it first when it is due.
    fn get(&mut self, now: Instant, open: impl FnOnce() -> Result<Option<T>>) -> Option<&mut T> {
        if self.source.is_none() && !self.absent && self.next_try.is_none_or(|at| now >= at) {
            match open() {
                Ok(Some(source)) => self.source = Some(source),
                Ok(None) => self.absent = true,
                Err(_) => self.next_try = Some(now + PAWNIO_RETRY),
            }
        }
        self.source.as_mut()
    }

    /// Closes the source after a failed read; it is tried again later.
    fn failed(&mut self, now: Instant) {
        self.source = None;
        self.next_try = Some(now + PAWNIO_RETRY);
    }
}

/// The PawnIO sources.
#[cfg(feature = "pawnio")]
#[derive(Debug, Default)]
struct PawnIoState {
    cpu: Retry<pawnio::IntelPackageTemp>,
    fans: Retry<superio::Nct6776Fans>,
}

/// Windows services.
#[derive(Debug, Default)]
pub struct WindowsPlatform {
    #[cfg(feature = "pawnio")]
    pawnio: Mutex<PawnIoState>,
}

impl WindowsPlatform {
    /// Creates the platform handle.
    pub fn new() -> Self {
        Self::default()
    }

    /// Built without PawnIO: nothing of ours beyond the display driver's GPU temperature.
    #[cfg(not(feature = "pawnio"))]
    #[allow(clippy::unused_self)]
    fn pawnio_readings(&self) -> Vec<Reading> {
        Vec::new()
    }

    /// The CPU package temperature and the fans through PawnIO.
    #[cfg(feature = "pawnio")]
    fn pawnio_readings(&self) -> Vec<Reading> {
        let Ok(mut state) = self.pawnio.lock() else {
            return Vec::new();
        };
        let now = Instant::now();
        let roots = crate::theme::frames::data_roots;
        let mut readings = Vec::new();
        if let Some(cpu) = state.cpu.get(now, || pawnio::IntelPackageTemp::open(&roots())) {
            match cpu.read_c() {
                Ok(c) => readings.push(Reading {
                    sensor: "CPU [#0]: PawnIO".into(),
                    label: "CPU Package".into(),
                    kind: Kind::Temperature,
                    value: f64::from(c),
                }),
                Err(_) => state.cpu.failed(now),
            }
        }
        if let Some(fans) = state.fans.get(now, || superio::Nct6776Fans::open(&roots())) {
            match fans.read() {
                Ok(list) => readings.extend(list.into_iter().map(|(label, rpm)| Reading {
                    sensor: "Nuvoton NCT6776F: PawnIO".into(),
                    label: label.into(),
                    kind: Kind::Fan,
                    value: f64::from(rpm),
                })),
                Err(_) => state.fans.failed(now),
            }
        }
        readings
    }
}

/// HWiNFO's readings, when it runs with shared memory on.
#[cfg(feature = "sensors")]
fn hwinfo_readings() -> Option<Vec<Reading>> {
    hwinfo::read()
        .ok()
        .and_then(|bytes| crate::sensors::parse(&bytes))
}

/// Built without the `sensors` feature: HWiNFO is not read.
#[cfg(not(feature = "sensors"))]
fn hwinfo_readings() -> Option<Vec<Reading>> {
    None
}

/// Our own readings (PawnIO, the display driver) first, so `sensors::select` prefers them; HWiNFO adds whatever is
/// still missing as a fallback and, unless we read the fans, the fans (never both, or the HUD would list each fan
/// twice).
fn merge(own: Vec<Reading>, hwinfo: Option<Vec<Reading>>) -> Result<Vec<Reading>> {
    let own_fans = own.iter().any(|r| r.kind == Kind::Fan);
    let mut readings = own;
    match hwinfo {
        Some(more) => readings.extend(more.into_iter().filter(|r| !(own_fans && r.kind == Kind::Fan))),
        None if readings.is_empty() => {
            return Err(Error::Sensor(
                "no temperature source (the display driver, HWiNFO or PawnIO)".into(),
            ));
        }
        None => {}
    }
    Ok(readings)
}

impl Platform for WindowsPlatform {
    fn name(&self) -> &'static str {
        "Windows"
    }

    fn settings_dir(&self) -> Result<PathBuf> {
        match std::env::var_os("APPDATA") {
            Some(dir) if !dir.is_empty() => Ok(PathBuf::from(dir).join("PetalStat")),
            _ => Err(Error::Sensor("APPDATA is not set".into())),
        }
    }

    // The folder before the rename (2026-11-12). The original CPU Bloom uses the same folder and keys.
    fn previous_settings_dir(&self) -> Option<PathBuf> {
        std::env::var_os("APPDATA")
            .filter(|dir| !dir.is_empty())
            .map(|dir| PathBuf::from(dir).join("CPU Bloom"))
    }

    fn logical_cores(&self) -> Result<Vec<CoreId>> {
        cpu::logical_cores()
    }

    fn cpu_model(&self) -> Result<String> {
        cpu::cpu_model()
    }

    fn gpu_counters(&self) -> Result<Box<dyn GpuCounters>> {
        Ok(Box::new(gpu::PdhGpuCounters::open()?))
    }

    fn hw_sensors(&self) -> Result<Vec<Reading>> {
        let mut own = self.pawnio_readings();
        own.extend(adapters::hottest().map(|c| Reading {
            sensor: "GPU [#0]: display driver".into(),
            label: "GPU Temperature".into(),
            kind: Kind::Temperature,
            value: f64::from(c),
        }));
        merge(own, hwinfo_readings())
    }

    fn claim_overlay(&self) -> Result<Claim> {
        instance::claim_overlay()
    }

    fn close_overlay(&self) -> Result<bool> {
        instance::close_overlay()
    }

    fn claim_instance(&self, silent: bool) -> Result<Claim> {
        instance::claim(silent)
    }

    fn screenshots_dir(&self) -> Result<PathBuf> {
        // `CPU_BLOOM_PICTURES` overrides the Pictures folder (the original has the same switch).
        let base = match std::env::var_os("CPU_BLOOM_PICTURES") {
            Some(dir) if !dir.is_empty() => PathBuf::from(dir),
            _ => folders::pictures()?,
        };
        Ok(base.join("PetalStat"))
    }

    fn local_time(&self) -> Result<LocalTime> {
        Ok(folders::local_time())
    }

    fn startup_enabled(&self) -> Result<bool> {
        Ok(startup::read(startup::RUN_KEY, startup::VALUE_NAME)?.is_some())
    }

    fn set_startup(&self, enabled: bool) -> Result<()> {
        let command = if enabled {
            let exe = std::env::current_exe().map_err(|e| Error::Sensor(format!("own path: {e}")))?;
            Some(startup::command_line(&exe))
        } else {
            None
        };
        startup::write(startup::RUN_KEY, startup::VALUE_NAME, command.as_deref())
    }

    fn screen(&self) -> Result<Rect> {
        screen::screen()
    }

    fn work_area(&self) -> Result<Rect> {
        screen::work_area()
    }

    fn handle_count(&self) -> Result<u32> {
        process::handle_count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(sensor: &str, label: &str, kind: Kind, value: f64) -> Reading {
        Reading {
            sensor: sensor.into(),
            label: label.into(),
            kind,
            value,
        }
    }

    #[test]
    #[cfg(feature = "pawnio")]
    fn retry_opens_once_then_waits_after_a_failure_and_gives_up_on_absent_hardware() {
        let t0 = Instant::now();
        let mut calls = 0;
        let mut ok: Retry<u8> = Retry::default();
        assert_eq!(ok.get(t0, || Ok(Some(7))).copied(), Some(7));
        assert_eq!(ok.get(t0, || panic!("already open")).copied(), Some(7));

        let mut flaky: Retry<u8> = Retry::default();
        assert!(flaky.get(t0, || Err(Error::Sensor("busy".into()))).is_none());
        assert!(
            flaky
                .get(t0 + Duration::from_secs(1), || panic!("too early"))
                .is_none()
        );
        assert_eq!(flaky.get(t0 + PAWNIO_RETRY, || Ok(Some(3))).copied(), Some(3));
        flaky.failed(t0 + PAWNIO_RETRY);
        assert!(flaky.get(t0 + PAWNIO_RETRY, || panic!("just failed")).is_none());

        let mut absent: Retry<u8> = Retry::default();
        assert!(
            absent
                .get(t0, || {
                    calls += 1;
                    Ok(None)
                })
                .is_none()
        );
        assert!(
            absent
                .get(t0 + PAWNIO_RETRY * 10, || panic!("hardware is absent"))
                .is_none()
        );
        assert_eq!(calls, 1);
    }

    #[test]
    fn pawnio_readings_come_first_and_replace_hwinfo_fans() {
        let pawnio = vec![
            reading("CPU [#0]: PawnIO", "CPU Package", Kind::Temperature, 30.0),
            reading("Nuvoton NCT6776F: PawnIO", "CPU", Kind::Fan, 2900.0),
        ];
        let hwinfo = vec![
            reading("CPU [#0]: Xeon: DTS", "CPU Package", Kind::Temperature, 31.0),
            reading("ASUS SABERTOOTH X79 (Nuvoton NCT6776F)", "CPU", Kind::Fan, 2928.0),
            reading("GPU [#0]: GTX 1070", "GPU Temperature", Kind::Temperature, 40.0),
        ];
        let merged = merge(pawnio, Some(hwinfo.clone())).unwrap();
        assert_eq!(merged.len(), 4);
        assert_eq!(merged[0].sensor, "CPU [#0]: PawnIO");
        assert_eq!(merged.iter().filter(|r| r.kind == Kind::Fan).count(), 1);
        assert_eq!(merged[1].sensor, "Nuvoton NCT6776F: PawnIO");

        // Without PawnIO fans HWiNFO's stay.
        let temp_only = vec![reading(
            "CPU [#0]: PawnIO",
            "CPU Package",
            Kind::Temperature,
            30.0,
        )];
        assert_eq!(merge(temp_only, Some(hwinfo)).unwrap().len(), 4);
    }

    #[test]
    fn no_source_at_all_is_an_error() {
        assert!(merge(Vec::new(), None).is_err());
        assert!(merge(Vec::new(), Some(Vec::new())).unwrap().is_empty());
    }

    #[test]
    #[cfg(feature = "pawnio")]
    #[ignore = r"needs HWiNFO with shared memory, PawnIO, an elevated test process and data\pawnio\*.bin"]
    fn compare_with_hwinfo() {
        let roots = crate::theme::frames::data_roots();
        let cpu = pawnio::IntelPackageTemp::open(&roots).unwrap().unwrap();
        let mut fans = superio::Nct6776Fans::open(&roots).unwrap().unwrap();
        // Five samples 2 s apart (HWiNFO's default polling period), as both sides move between reads.
        let mut hw = Vec::new();
        for sample in 1..=5 {
            if sample > 1 {
                std::thread::sleep(Duration::from_secs(2));
            }
            hw = crate::sensors::parse(&hwinfo::read().unwrap()).unwrap();
            let ours = (cpu.read_c().unwrap(), fans.read().unwrap(), adapters::hottest());
            let theirs = crate::sensors::select(&hw);
            println!("sample {sample}");
            println!(
                "  CPU package °C   ours {:>6.1}   HWiNFO {:?}",
                ours.0, theirs.cpu_temp_c
            );
            println!(
                "  GPU °C           ours {:>6?}   HWiNFO {:?}",
                ours.2, theirs.gpu_temp_c
            );
            for (label, rpm) in &ours.1 {
                let hwinfo = hw
                    .iter()
                    .find(|r| r.kind == Kind::Fan && r.label == *label)
                    .map(|r| r.value);
                println!("  fan {label:<12} ours {rpm:>6.0}   HWiNFO {hwinfo:?}");
            }
        }
        // Every fan HWiNFO names, to match the board's headers.
        for r in hw.iter().filter(|r| r.kind == Kind::Fan) {
            println!("HWiNFO fan: {} / {} = {:.0} rpm", r.sensor, r.label, r.value);
        }
    }

    #[test]
    fn name_is_windows() {
        assert_eq!(WindowsPlatform::new().name(), "Windows");
    }

    #[test]
    fn settings_dir_ends_with_app_folder() {
        if let Ok(dir) = WindowsPlatform::new().settings_dir() {
            assert!(dir.ends_with("PetalStat"));
        }
    }
}
