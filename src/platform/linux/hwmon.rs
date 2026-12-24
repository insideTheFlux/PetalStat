//! Temperatures and fans from the kernel's own monitoring (`/sys/class/hwmon`): no rights and no other program
//! needed. The CPU temperature colours the flower in every build, as in the original; the fans are only read for the
//! `sensors` feature.
//!
//! Only the few files that are shown are read. Asking every sensor once a second would keep waking idle cores and
//! drives.

use crate::sensors::{Kind, Reading};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Drivers that measure the CPU. The first three are the original's.
const CPU_CHIPS: [&str; 5] = ["k10temp", "zenpower", "coretemp", "k8temp", "via_cputemp"];
/// How often to look which sensors there are: loading a driver adds some.
const LOOK_AGAIN: Duration = Duration::from_secs(60);
/// Temperatures outside this are misreadings, °C.
const PLAUSIBLE: std::ops::RangeInclusive<f64> = -50.0..=150.0;

/// The CPU's temperature: the hottest of `inputs`.
#[derive(Debug, PartialEq)]
struct Cpu {
    chip: String,
    inputs: Vec<PathBuf>,
}

#[derive(Debug, PartialEq)]
struct Fan {
    chip: String,
    label: String,
    input: PathBuf,
}

/// The sensors this machine has, looked up now and then.
#[derive(Debug)]
pub(super) struct Hwmon {
    root: PathBuf,
    cpu: Option<Cpu>,
    fans: Vec<Fan>,
    looked: Option<Instant>,
}

impl Hwmon {
    /// Sensors under `root`, the folder that holds `sys`.
    pub(super) fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            cpu: None,
            fans: Vec::new(),
            looked: None,
        }
    }

    /// The temperature and the fans now, named so that [`crate::sensors::select`] finds them. Sensors that do not
    /// answer are left out.
    pub(super) fn read(&mut self, now: Instant) -> Vec<Reading> {
        if self
            .looked
            .is_none_or(|at| now.saturating_duration_since(at) >= LOOK_AGAIN)
        {
            self.looked = Some(now);
            let chips = chips(&self.root);
            self.cpu = cpu(&chips);
            self.fans = if cfg!(feature = "sensors") {
                fans(&chips, &board(&self.root))
            } else {
                Vec::new()
            };
        }
        let temperature = self.cpu.iter().filter_map(|cpu| {
            Some(Reading {
                sensor: format!("CPU [#0]: {}", cpu.chip),
                label: "CPU Package".into(),
                kind: Kind::Temperature,
                value: cpu
                    .inputs
                    .iter()
                    .filter_map(|input| celsius(input))
                    .reduce(f64::max)?,
            })
        });
        let fans = self.fans.iter().filter_map(|fan| {
            Some(Reading {
                sensor: fan.chip.clone(),
                label: fan.label.clone(),
                kind: Kind::Fan,
                value: f64::from(number(&fan.input)?),
            })
        });
        temperature.chain(fans).collect()
    }
}

fn text(path: &Path) -> Option<String> {
    Some(std::fs::read_to_string(path).ok()?.trim().to_string())
}

fn number(path: &Path) -> Option<i32> {
    text(path)?.parse().ok()
}

/// A temperature input; the kernel gives thousandths of a degree.
fn celsius(input: &Path) -> Option<f64> {
    Some(f64::from(number(input)?) / 1000.0).filter(|c| PLAUSIBLE.contains(c))
}

/// Every monitoring chip as `(name, folder)`, in the kernel's order.
fn chips(root: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(root.join("sys/class/hwmon")) else {
        return Vec::new();
    };
    let mut folders: Vec<PathBuf> = entries.filter_map(|e| Some(e.ok()?.path())).collect();
    // hwmon2 before hwmon10.
    folders.sort_by_key(|dir| (dir.as_os_str().len(), dir.clone()));
    folders
        .into_iter()
        .filter_map(|dir| Some((text(&dir.join("name"))?, dir)))
        .collect()
}

/// The numbers of a chip's inputs of one kind (`temp` or `fan`), in order.
fn inputs(dir: &Path, kind: &str) -> Vec<u32> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut numbers: Vec<u32> = entries
        .filter_map(|e| {
            let name = e.ok()?.file_name();
            name.to_str()?
                .strip_prefix(kind)?
                .strip_suffix("_input")?
                .parse()
                .ok()
        })
        .collect();
    numbers.sort_unstable();
    numbers
}

/// The chip that measures the CPU and what to read of it.
fn cpu(chips: &[(String, PathBuf)]) -> Option<Cpu> {
    let (chip, dir) = chips
        .iter()
        .find(|(name, _)| CPU_CHIPS.contains(&name.as_str()))
        // ARM boards name it after the part of the chip it sits in: `cpu_thermal` on a Raspberry Pi, `cpu0_thermal`.
        .or_else(|| {
            chips
                .iter()
                .find(|(name, _)| name.starts_with("cpu") && name.ends_with("_thermal"))
        })?;
    let all = inputs(dir, "temp");
    let input = |n: &u32| dir.join(format!("temp{n}_input"));
    // The first input is the whole package (as in the original). AMD's is `Tctl`, which on some models is set higher
    // than the true temperature on purpose; `Tdie` is the true one where there is one.
    let whole = all
        .iter()
        .find(|n| text(&dir.join(format!("temp{n}_label"))).as_deref() == Some("Tdie"))
        .or_else(|| all.iter().find(|n| **n == 1));
    let inputs: Vec<PathBuf> = match whole {
        Some(n) => vec![input(n)],
        // CPUs from before 2011 measure their cores only.
        None => all.iter().map(input).collect(),
    };
    (!inputs.is_empty()).then(|| Cpu {
        chip: chip.clone(),
        inputs,
    })
}

/// The motherboard's product name, empty when unknown.
fn board(root: &Path) -> String {
    text(&root.join("sys/class/dmi/id/board_name")).unwrap_or_default()
}

/// Every fan input with a name for it.
fn fans(chips: &[(String, PathBuf)], board: &str) -> Vec<Fan> {
    chips
        .iter()
        .flat_map(|(chip, dir)| {
            inputs(dir, "fan").into_iter().map(move |n| Fan {
                chip: chip.clone(),
                label: text(&dir.join(format!("fan{n}_label")))
                    .filter(|label| !label.is_empty())
                    .map_or_else(
                        || fan_name(chip, n, board),
                        // Dell's driver says "Processor Fan"; the HUD looks for "CPU".
                        |label| label.replace("Processor", "CPU"),
                    ),
                input: dir.join(format!("fan{n}_input")),
            })
        })
        .collect()
}

/// What fan input `n` is, where the driver has no name for it.
#[cfg(feature = "sensors")]
fn fan_name(chip: &str, n: u32, board: &str) -> String {
    let nuvoton = || {
        let labels = crate::platform::boards::fan_labels(board);
        labels.get(usize::try_from(n).ok()?.checked_sub(1)?).copied()
    };
    match chip {
        // The NCT6775 family keeps the same order from the NCT6776 on: SYSFANIN, CPUFANIN, AUXFANIN0 and so on.
        name if name.starts_with("nct67") => nuvoton().map(String::from),
        // The one fan a ThinkPad reports first is the CPU's.
        "thinkpad" if n == 1 => Some(String::from("CPU")),
        _ => None,
    }
    .unwrap_or_else(|| format!("fan{n}"))
}

#[cfg(not(feature = "sensors"))]
fn fan_name(_chip: &str, n: u32, _board: &str) -> String {
    format!("fan{n}")
}

#[cfg(test)]
mod tests {
    use super::super::tests::Tree;
    use super::*;
    use crate::sensors::select;

    fn chip(tree: &Tree, number: u32, name: &str, files: &[(&str, &str)]) {
        let dir = format!("sys/class/hwmon/hwmon{number}");
        tree.file(&format!("{dir}/name"), &format!("{name}\n"));
        for (file, content) in files {
            tree.file(&format!("{dir}/{file}"), &format!("{content}\n"));
        }
    }

    fn temperature(tree: &Tree) -> Option<f32> {
        select(&Hwmon::new(tree.path()).read(Instant::now())).cpu_temp_c
    }

    #[test]
    fn the_package_temperature_is_read_from_the_cpus_own_chip() {
        let tree = Tree::new("coretemp");
        chip(&tree, 0, "nvme", &[("temp1_input", "41850")]);
        chip(
            &tree,
            2,
            "coretemp",
            &[
                ("temp1_input", "31000"),
                ("temp1_label", "Package id 0"),
                ("temp2_input", "90000"),
                ("temp2_label", "Core 0"),
            ],
        );
        assert_eq!(temperature(&tree), Some(31.0));
    }

    #[test]
    fn amds_true_temperature_goes_before_the_one_for_the_fan_curve() {
        let tree = Tree::new("tdie");
        chip(
            &tree,
            1,
            "k10temp",
            &[
                ("temp1_input", "68000"),
                ("temp1_label", "Tctl"),
                ("temp2_input", "41000"),
                ("temp2_label", "Tdie"),
            ],
        );
        assert_eq!(temperature(&tree), Some(41.0));
        let newer = Tree::new("tctl");
        chip(
            &newer,
            1,
            "k10temp",
            &[
                ("temp1_input", "52125"),
                ("temp1_label", "Tctl"),
                ("temp3_input", "60000"),
                ("temp3_label", "Tccd1"),
            ],
        );
        assert_eq!(temperature(&newer), Some(52.125));
    }

    #[test]
    fn arm_boards_and_cpus_without_a_package_sensor() {
        let pi = Tree::new("pi");
        chip(&pi, 0, "cpu_thermal", &[("temp1_input", "47236")]);
        assert_eq!(temperature(&pi), Some(47.236));
        // Only its cores: the hottest counts.
        let old = Tree::new("cores");
        chip(
            &old,
            0,
            "coretemp",
            &[
                ("temp2_input", "50000"),
                ("temp3_input", "57000"),
                ("temp4_input", "x"),
            ],
        );
        assert_eq!(temperature(&old), Some(57.0));
    }

    #[test]
    fn missing_and_absurd_readings_are_no_reading() {
        let none = Tree::new("none");
        assert_eq!(temperature(&none), None);
        chip(&none, 0, "nvme", &[("temp1_input", "41850")]);
        assert_eq!(temperature(&none), None, "a drive is not the CPU");
        let absurd = Tree::new("absurd");
        chip(&absurd, 0, "k10temp", &[("temp1_input", "-273000")]);
        assert_eq!(temperature(&absurd), None);
        let empty = Tree::new("empty");
        chip(&empty, 0, "k10temp", &[]);
        assert_eq!(temperature(&empty), None);
    }

    #[test]
    fn sensors_that_appear_later_are_found_within_a_minute() {
        let tree = Tree::new("later");
        let mut hwmon = Hwmon::new(tree.path());
        let start = Instant::now();
        assert!(hwmon.read(start).is_empty());
        chip(&tree, 10, "coretemp", &[("temp1_input", "30000")]);
        assert!(hwmon.read(start + LOOK_AGAIN / 2).is_empty());
        assert_eq!(hwmon.read(start + LOOK_AGAIN).len(), 1);
    }

    #[test]
    #[cfg(feature = "sensors")]
    fn fans_get_the_boards_names_and_the_hud_shows_the_cpus() {
        let tree = Tree::new("fans");
        tree.file("sys/class/dmi/id/board_name", "SABERTOOTH X79\n");
        let rpm = [
            ("fan1_input", "1137"),
            ("fan2_input", "2948"),
            ("fan3_input", "2195"),
            ("fan4_input", "4963"),
            ("fan5_input", "0"),
        ];
        chip(&tree, 3, "nct6776", &rpm);
        let readings = Hwmon::new(tree.path()).read(Instant::now());
        assert_eq!(readings.len(), 5);
        assert_eq!(
            select(&readings).cpu_fans,
            vec![("CPU".to_string(), 2948.0), ("CPU OPT".to_string(), 2195.0)]
        );
    }

    #[test]
    #[cfg(feature = "sensors")]
    fn a_drivers_own_labels_are_kept() {
        let tree = Tree::new("labels");
        chip(
            &tree,
            0,
            "dell_smm",
            &[
                ("fan1_input", "2100"),
                ("fan1_label", "Processor Fan"),
                ("fan2_input", "900"),
                ("fan2_label", "Motherboard Fan"),
            ],
        );
        chip(&tree, 1, "thinkpad", &[("fan1_input", "3000")]);
        chip(&tree, 2, "it8728", &[("fan1_input", "700")]);
        let readings = Hwmon::new(tree.path()).read(Instant::now());
        let labels: Vec<&str> = readings.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["CPU Fan", "Motherboard Fan", "CPU", "fan1"]);
    }

    #[test]
    #[cfg(not(feature = "sensors"))]
    fn the_standard_build_does_not_read_fans() {
        let tree = Tree::new("nofans");
        chip(&tree, 0, "nct6776", &[("fan2_input", "2948")]);
        assert!(Hwmon::new(tree.path()).read(Instant::now()).is_empty());
    }
}
