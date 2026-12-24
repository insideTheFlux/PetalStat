//! The GPU's load, temperature and memory, from whatever the card's driver offers:
//!
//! - NVIDIA's driver: NVML, the library behind `nvidia-smi` ([`nvidia`]). The original starts that program instead.
//! - amdgpu: files in `/sys` ([`amd`]).
//! - Any other driver, such as Intel's i915 and xe or the ones of ARM boards: the kernel's record of the GPU time every
//!   program has used ([`programs`]). Only this user's own programs can be seen, which is the desktop and its windows.
//!
//! The original knows NVIDIA cards only. With several cards the busiest one is shown.

mod amd;
mod nvidia;
mod programs;

use crate::error::{Error, Result};
use crate::gpu::{GpuCounters, GpuReading};
use std::path::{Path, PathBuf};

/// Another card is shown only when it is this many percentage points busier: two idle cards do not take turns.
const CLEARLY_BUSIER: f32 = 10.0;
/// A card that may switch itself off is left alone after this many samples without load...
const IDLE_SAMPLES: u32 = 5;
/// ...for this many. Asking a card keeps it awake, and on a laptop that costs hours of battery.
const REST_SAMPLES: u32 = 15;

/// One way to read a card.
trait Source {
    fn sample(&mut self) -> GpuReading;
    /// Lets go of the card until the next sample.
    fn release(&mut self) {}
}

/// A card with its own source, asked in a way that lets it sleep.
struct Card {
    source: Box<dyn Source>,
    /// The device's folder in `/sys`.
    device: PathBuf,
    idle: u32,
    rest: u32,
}

impl Card {
    fn new(source: impl Source + 'static, device: PathBuf) -> Self {
        Self {
            source: Box::new(source),
            device,
            idle: 0,
            rest: 0,
        }
    }

    fn says(&self, file: &str, value: &str) -> bool {
        text(&self.device.join(file)).is_some_and(|text| text == value)
    }

    /// Switched off by the kernel. Asking it anything would switch it on.
    fn asleep(&self) -> bool {
        self.says("power/runtime_status", "suspended")
    }

    /// The kernel may switch it off when nothing uses it: the second card of a laptop, never the one that drives the
    /// screen.
    fn may_sleep(&self) -> bool {
        self.says("power/control", "auto") && !self.says("boot_vga", "1")
    }
}

impl Source for Card {
    fn sample(&mut self) -> GpuReading {
        if self.asleep() {
            (self.idle, self.rest) = (0, 0);
            self.source.release();
            return GpuReading::MISSING;
        }
        if self.rest > 0 {
            self.rest -= 1;
            return GpuReading::MISSING;
        }
        let reading = self.source.sample();
        self.idle = if reading.percent == 0.0 && self.may_sleep() {
            self.idle + 1
        } else {
            0
        };
        if self.idle >= IDLE_SAMPLES {
            (self.idle, self.rest) = (0, REST_SAMPLES);
            self.source.release();
        }
        reading
    }
}

/// Every card this machine has.
pub(super) struct LinuxGpu {
    sources: Vec<Box<dyn Source>>,
    /// The one shown last.
    shown: usize,
}

impl LinuxGpu {
    /// Looks for cards under `root`, the folder that holds `proc` and `sys`.
    pub(super) fn open(root: &Path) -> Result<Self> {
        let mut sources: Vec<Box<dyn Source>> = Vec::new();
        for address in nvidia::cards(root) {
            let device = root.join("sys/bus/pci/devices").join(&address);
            sources.push(Box::new(Card::new(nvidia::Nvidia::new(address), device)));
        }
        let mut others = false;
        for device in drm_devices(root) {
            if amd::Amd::fits(&device) {
                sources.push(Box::new(Card::new(amd::Amd::new(&device), device)));
            } else if driver(&device).as_deref() != Some("nvidia") {
                others = true;
            }
        }
        if others {
            sources.push(Box::new(programs::Programs::open(root)));
        }
        if sources.is_empty() {
            return Err(Error::Sensor("no graphics card found".into()));
        }
        Ok(Self { sources, shown: 0 })
    }
}

impl GpuCounters for LinuxGpu {
    fn sample(&mut self) -> GpuReading {
        let readings: Vec<GpuReading> = self.sources.iter_mut().map(|s| s.sample()).collect();
        self.shown = busiest(&readings, self.shown);
        readings.get(self.shown).copied().unwrap_or(GpuReading::MISSING)
    }
}

/// Which reading to show, given which one was shown last.
fn busiest(readings: &[GpuReading], shown: usize) -> usize {
    let load = |i: usize| readings.get(i).map_or(f32::NAN, |r| r.percent);
    let mut best = shown;
    for i in 0..readings.len() {
        let lead = if best == shown { CLEARLY_BUSIER } else { 0.0 };
        if load(i).is_finite() && (load(best).is_nan() || load(i) > load(best) + lead) {
            best = i;
        }
    }
    best
}

/// The content of a small file, without the line end.
fn text(path: &Path) -> Option<String> {
    Some(std::fs::read_to_string(path).ok()?.trim().to_string())
}

/// The device folders of the kernel's graphics cards (`card0`, `card1`, but not their outputs such as `card0-DP-1`).
fn drm_devices(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root.join("sys/class/drm")) else {
        return Vec::new();
    };
    let mut cards: Vec<PathBuf> = entries
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str()?.strip_prefix("card"))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .collect();
    cards.sort();
    cards.into_iter().map(|card| card.join("device")).collect()
}

/// The name of the driver that runs a device.
fn driver(device: &Path) -> Option<String> {
    let link = std::fs::read_link(device.join("driver")).ok()?;
    Some(link.file_name()?.to_str()?.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::tests::Tree;
    use super::*;
    use crate::gpu::LABEL_PLAIN;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn load(percent: f32) -> GpuReading {
        GpuReading::load(percent, LABEL_PLAIN)
    }

    /// Always reads the same and notes what is asked of it.
    struct Fake {
        percent: f32,
        log: Rc<RefCell<Vec<&'static str>>>,
    }

    impl Source for Fake {
        fn sample(&mut self) -> GpuReading {
            self.log.borrow_mut().push("sample");
            load(self.percent)
        }
        fn release(&mut self) {
            self.log.borrow_mut().push("release");
        }
    }

    /// A card at `percent` load whose device folder says what `files` say.
    fn card(tree: &Tree, percent: f32, files: &[(&str, &str)]) -> (Card, Rc<RefCell<Vec<&'static str>>>) {
        for (file, content) in files {
            tree.file(&format!("device/{file}"), &format!("{content}\n"));
        }
        let log = Rc::new(RefCell::new(Vec::new()));
        let fake = Fake {
            percent,
            log: Rc::clone(&log),
        };
        (Card::new(fake, tree.path().join("device")), log)
    }

    const LAPTOP: [(&str, &str); 3] = [
        ("power/control", "auto"),
        ("power/runtime_status", "active"),
        ("boot_vga", "0"),
    ];

    #[test]
    fn a_sleeping_card_is_not_woken() {
        let tree = Tree::new("asleep");
        let (mut card, log) = card(&tree, 40.0, &LAPTOP);
        assert_eq!(card.sample().percent, 40.0);
        tree.file("device/power/runtime_status", "suspended\n");
        assert!(card.sample().percent.is_nan());
        assert_eq!(*log.borrow(), ["sample", "release"]);
    }

    #[test]
    fn an_idle_card_that_may_sleep_is_left_alone_for_a_while() {
        let tree = Tree::new("idle");
        let (mut card, log) = card(&tree, 0.0, &LAPTOP);
        let samples = |log: &Rc<RefCell<Vec<&str>>>| log.borrow().iter().filter(|s| **s == "sample").count();
        for _ in 0..IDLE_SAMPLES {
            assert_eq!(card.sample().percent, 0.0);
        }
        assert_eq!(log.borrow().last().copied(), Some("release"));
        for _ in 0..REST_SAMPLES {
            assert!(card.sample().percent.is_nan());
        }
        assert_eq!(samples(&log), IDLE_SAMPLES as usize);
        // Then it is asked again.
        assert_eq!(card.sample().percent, 0.0);
        assert_eq!(samples(&log), IDLE_SAMPLES as usize + 1);
    }

    #[test]
    fn the_card_that_drives_the_screen_is_always_asked() {
        let tree = Tree::new("screen");
        let files = [
            ("power/control", "auto"),
            ("power/runtime_status", "active"),
            ("boot_vga", "1"),
        ];
        let (mut card, log) = card(&tree, 0.0, &files);
        for _ in 0..50 {
            assert_eq!(card.sample().percent, 0.0);
        }
        assert_eq!(log.borrow().len(), 50);
    }

    #[test]
    fn a_card_without_power_files_is_always_asked() {
        let tree = Tree::new("plain");
        let (mut card, log) = card(&tree, 0.0, &[]);
        for _ in 0..50 {
            card.sample();
        }
        assert_eq!(log.borrow().len(), 50);
    }

    #[test]
    fn the_busiest_card_is_shown_without_flicker() {
        let nan = f32::NAN;
        let show = |loads: &[f32], shown| {
            let readings: Vec<GpuReading> = loads.iter().map(|&p| load(p)).collect();
            busiest(&readings, shown)
        };
        assert_eq!(show(&[1.0, 3.0], 0), 0, "both idle: stays");
        assert_eq!(show(&[3.0, 1.0], 1), 1);
        assert_eq!(show(&[5.0, 60.0], 0), 1);
        assert_eq!(show(&[5.0, 60.0, 90.0], 0), 2);
        assert_eq!(show(&[5.0, 90.0, 60.0], 0), 1);
        assert_eq!(show(&[nan, 2.0], 0), 1, "asleep: the other one");
        assert_eq!(show(&[2.0, nan], 0), 0);
        assert_eq!(show(&[nan, nan], 1), 1);
        assert_eq!(show(&[], 0), 0);
    }

    #[test]
    fn cards_are_found_by_their_drivers() {
        let tree = Tree::new("cards");
        assert!(LinuxGpu::open(tree.path()).is_err(), "no card at all");
        // A laptop: Intel graphics and an AMD card, and a screen on the first.
        tree.file("sys/class/drm/card0/device/vendor", "0x8086\n");
        tree.link("sys/class/drm/card0/device/driver", "../../bus/pci/drivers/i915");
        tree.file("sys/class/drm/card0-eDP-1/status", "connected\n");
        tree.file("sys/class/drm/card1/device/gpu_busy_percent", "7\n");
        tree.link(
            "sys/class/drm/card1/device/driver",
            "../../bus/pci/drivers/amdgpu",
        );
        tree.file("sys/class/drm/version", "drm 1.1.0 20060810\n");
        assert_eq!(drm_devices(tree.path()).len(), 2);
        let mut gpu = LinuxGpu::open(tree.path()).unwrap();
        assert_eq!(gpu.sources.len(), 2);
        assert_eq!(gpu.sample().percent, 7.0);
        // NVIDIA's card is listed by its own driver and not once more as an unknown one.
        let desktop = Tree::new("nvidia");
        desktop.dir("proc/driver/nvidia/gpus/0000:01:00.0");
        desktop.dir("sys/class/drm/card1/device");
        desktop.link(
            "sys/class/drm/card1/device/driver",
            "../../bus/pci/drivers/nvidia",
        );
        assert_eq!(LinuxGpu::open(desktop.path()).unwrap().sources.len(), 1);
    }

    /// Reads the drivers' own accounting; puts no load on the GPU.
    #[test]
    fn this_machines_gpu_reads_or_says_why_not() {
        match LinuxGpu::open(Path::new("/")) {
            Ok(mut gpu) => {
                gpu.sample();
                std::thread::sleep(std::time::Duration::from_millis(300));
                let reading = gpu.sample();
                eprintln!("gpu: {reading:?}");
                assert!(reading.percent.is_nan() || (0.0..=100.0).contains(&reading.percent));
                assert!(reading.mem_used_gib.is_nan() || reading.mem_used_gib <= reading.mem_total_gib);
            }
            Err(e) => eprintln!("skipping: {e}"),
        }
    }
}
