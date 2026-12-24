//! Temperatures. Every generation of Macs names its sensors differently, so the CPU's and the GPU's are found by the
//! beginning of their names, best first.

use crate::error::{Error, Result};
use crate::sensors::{Kind, Reading};
use sysinfo::Components;

/// Names of the CPU's sensors. Apple processors: the fast and the efficient cores, then the spots on the chip without
/// a name of their own. Intel processors: the processor's own reading, then the sensor next to it.
const CPU: [&[&str]; 4] = [
    &["pACC MTR Temp", "eACC MTR Temp"],
    &["PMU tdie", "PMU2 tdie"],
    &["PECI CPU"],
    &["CPU Proximity"],
];
const GPU: [&[&str]; 1] = [&["GPU"]];
/// Sensors that are switched off read 0 or less, and some make no sense at all, °C.
const PLAUSIBLE: std::ops::RangeInclusive<f32> = 1.0..=130.0;

#[derive(Debug, Default)]
pub(super) struct Sensors {
    components: Option<Components>,
}

impl Sensors {
    /// The CPU's and the GPU's temperature, named so that [`crate::sensors::select`] finds them.
    pub(super) fn read(&mut self) -> Result<Vec<Reading>> {
        let components = match &mut self.components {
            Some(components) => {
                components.refresh(true);
                components
            }
            none => none.insert(
                Components::new_with_refreshed_list()
                    .map_err(|e| Error::Sensor(format!("temperatures: {e}")))?,
            ),
        };
        let sensors: Vec<(&str, f32)> = components
            .iter()
            .filter_map(|c| Some((c.label(), c.temperature()?)))
            .collect();
        Ok(readings(&sensors))
    }
}

fn readings(sensors: &[(&str, f32)]) -> Vec<Reading> {
    let reading = |sensor: &str, label: &str, celsius: f32| Reading {
        sensor: sensor.to_string(),
        label: label.to_string(),
        kind: Kind::Temperature,
        value: f64::from(celsius),
    };
    let cpu = hottest(sensors, &CPU).map(|c| reading("CPU [#0]", "CPU Package", c));
    let gpu = hottest(sensors, &GPU).map(|c| reading("GPU [#0]", "GPU Temperature", c));
    cpu.into_iter().chain(gpu).collect()
}

/// The hottest sensor of the first group of names that this Mac has.
fn hottest(sensors: &[(&str, f32)], groups: &[&[&str]]) -> Option<f32> {
    groups.iter().find_map(|names| {
        sensors
            .iter()
            .filter(|(label, celsius)| {
                names.iter().any(|name| label.starts_with(name)) && PLAUSIBLE.contains(celsius)
            })
            .map(|(_, celsius)| *celsius)
            .reduce(f32::max)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sensors::select;

    fn cpu_and_gpu(sensors: &[(&str, f32)]) -> (Option<f32>, Option<f32>) {
        let chosen = select(&readings(sensors));
        (chosen.cpu_temp_c, chosen.gpu_temp_c)
    }

    #[test]
    fn the_hottest_core_counts_on_apple_processors() {
        let m1 = [
            ("PMU tdie1", 60.0),
            ("pACC MTR Temp Sensor2", 47.5),
            ("pACC MTR Temp Sensor3", 51.0),
            ("eACC MTR Temp Sensor0", 44.0),
            ("GPU MTR Temp Sensor1", 40.5),
            ("GPU MTR Temp Sensor4", 41.5),
            ("NAND CH0 temp", 30.0),
            ("gas gauge battery", 29.0),
        ];
        assert_eq!(cpu_and_gpu(&m1), (Some(51.0), Some(41.5)));
        let newer = [
            ("PMU tdie2", 48.0),
            ("PMU tdie9", 55.5),
            ("PMU tdev1", 70.0),
            ("PMU tcal", 51.9),
            ("PMU2 tdie3", 54.0),
        ];
        assert_eq!(cpu_and_gpu(&newer), (Some(55.5), None));
    }

    #[test]
    fn intel_macs_have_a_reading_from_the_processor_or_next_to_it() {
        let intel = [
            ("CPU Proximity", 52.0),
            ("PECI CPU", 61.0),
            ("GPU", 55.0),
            ("Battery", 31.0),
        ];
        assert_eq!(cpu_and_gpu(&intel), (Some(61.0), Some(55.0)));
        assert_eq!(cpu_and_gpu(&intel[..1]), (Some(52.0), None));
    }

    #[test]
    fn sensors_that_are_off_do_not_count() {
        let off = [
            ("PECI CPU", 0.0),
            ("CPU Proximity", 48.0),
            ("GPU", -127.0),
            ("PMU tdie1", f32::NAN),
        ];
        assert_eq!(cpu_and_gpu(&off), (Some(48.0), None));
        assert_eq!(cpu_and_gpu(&[]), (None, None));
    }
}
