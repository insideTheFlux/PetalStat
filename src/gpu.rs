//! GPU readings. What a platform reports is a [`GpuReading`]; missing is `NaN`, never idle.
//!
//! The rules for Windows, ported from `WindowsGpuCounters.java`, are here too, as they are pure: Windows reports one
//! counter per process and engine; sum the processes on each physical engine and take the busiest engine.

use std::collections::HashMap;

/// HUD label for a reading that is the busiest engine's load (Windows).
pub const LABEL_BUSIEST: &str = "GPU (busiest engine)";
/// HUD label for a reading of the GPU as a whole (Linux, macOS), and when there is no reading.
pub const LABEL_PLAIN: &str = "GPU";

/// One reading of the GPU. A value the source does not know is `NaN`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GpuReading {
    /// Utilisation in percent, `0..=100`.
    pub percent: f32,
    /// Temperature in °C.
    pub temp_c: f32,
    /// Memory in use, GiB.
    pub mem_used_gib: f32,
    /// Memory in total, GiB.
    pub mem_total_gib: f32,
    /// What the HUD calls it: [`LABEL_BUSIEST`] or [`LABEL_PLAIN`].
    pub label: &'static str,
}

impl GpuReading {
    /// No reading at all.
    pub const MISSING: Self = Self {
        percent: f32::NAN,
        temp_c: f32::NAN,
        mem_used_gib: f32::NAN,
        mem_total_gib: f32::NAN,
        label: LABEL_PLAIN,
    };

    /// A reading of the load alone.
    pub fn load(percent: f32, label: &'static str) -> Self {
        Self {
            percent,
            label,
            ..Self::MISSING
        }
    }
}

/// A source of GPU readings. Created, used and dropped on the GPU sampler thread.
pub trait GpuCounters {
    /// The GPU now. Values that are unavailable are `NaN`.
    fn sample(&mut self) -> GpuReading;
}

/// Splits `pid_<n>_luid_0x<hex>_0x<hex>_phys_<n>_eng_<n>_engtype_<name>` (Windows) into its engine key
/// (`luid_..._phys_<n>/<eng>`, lower case). `None` when the name has another shape.
fn engine_key(instance: &str) -> Option<String> {
    let name = instance.to_ascii_lowercase();
    let rest = name.strip_prefix("pid_")?;
    let (pid, rest) = rest.split_once('_')?;
    let (adapter, rest) = rest.split_at(rest.find("_eng_")?);
    let (engine, engine_type) = rest.strip_prefix("_eng_")?.split_once("_engtype_")?;

    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let hex = |s: &str| {
        s.strip_prefix("0x")
            .is_some_and(|h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    let mut parts = adapter.split('_');
    let adapter_ok = parts.next() == Some("luid")
        && parts.next().is_some_and(hex)
        && parts.next().is_some_and(hex)
        && parts.next() == Some("phys")
        && parts.next().is_some_and(digits)
        && parts.next().is_none();
    if !digits(pid) || !adapter_ok || !digits(engine) || engine_type.is_empty() {
        return None;
    }
    Some(format!("{adapter}/{engine}"))
}

/// Busiest physical engine in percent, from `(instance name, value)` pairs. A repeated name counts once (the last
/// value wins, as in the original's map). Unparseable names and negative or non-finite values are skipped.
/// Engines of `software` adapters (`luid_0x<high>_0x<low>`, lower case: a software renderer such as the Microsoft
/// Basic Render Driver, busy whenever something draws without a GPU) are left out, unless they are all there is.
/// Not in the original, which counts them.
pub fn busiest(instances: &[(String, f64)], software: &[String]) -> f32 {
    let unique: HashMap<&str, f64> = instances.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    let mut engines: HashMap<String, f64> = HashMap::new();
    for (name, value) in unique {
        if !value.is_finite() || value < 0.0 {
            continue;
        }
        if let Some(key) = engine_key(name) {
            *engines.entry(key).or_insert(0.0) += value;
        }
    }
    if engines.is_empty() {
        return f32::NAN;
    }
    let is_software = |key: &str| {
        key.split("_phys_")
            .next()
            .is_some_and(|adapter| software.iter().any(|s| s == adapter))
    };
    let only_software = engines.keys().all(|key| is_software(key));
    engines
        .iter()
        .filter(|(key, _)| only_software || !is_software(key))
        .fold(0.0f64, |m, (_, v)| m.max(*v))
        .min(100.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inst(pairs: &[(&str, f64)]) -> Vec<(String, f64)> {
        pairs.iter().map(|(n, v)| (n.to_string(), *v)).collect()
    }

    #[test]
    fn sums_processes_per_engine_and_takes_the_busiest() {
        let v = inst(&[
            ("pid_100_luid_0x00000000_0x0000A1B2_phys_0_eng_0_engtype_3D", 30.0),
            ("pid_200_luid_0x00000000_0x0000a1b2_phys_0_eng_0_engtype_3D", 25.0),
            (
                "pid_100_luid_0x00000000_0x0000A1B2_phys_0_eng_1_engtype_VideoDecode",
                40.0,
            ),
        ]);
        assert_eq!(busiest(&v, &[]), 55.0);
    }

    #[test]
    fn different_adapters_are_different_engines() {
        let v = inst(&[
            ("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D", 20.0),
            ("pid_1_luid_0x0_0x2_phys_0_eng_0_engtype_3D", 35.0),
        ]);
        assert_eq!(busiest(&v, &[]), 35.0);
    }

    #[test]
    fn capped_at_100() {
        let v = inst(&[
            ("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D", 80.0),
            ("pid_2_luid_0x0_0x1_phys_0_eng_0_engtype_3D", 80.0),
        ]);
        assert_eq!(busiest(&v, &[]), 100.0);
    }

    #[test]
    fn missing_is_nan_not_idle() {
        assert!(busiest(&[], &[]).is_nan());
        let junk = inst(&[
            ("_Total", 50.0),
            ("pid_x_luid_0x0_0x1_phys_0_eng_0_engtype_3D", 50.0),
            ("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_", 50.0),
            ("pid_1_luid_0xZZ_0x1_phys_0_eng_0_engtype_3D", 50.0),
            ("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D", f64::NAN),
            ("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D_b", -1.0),
        ]);
        assert!(busiest(&junk, &[]).is_nan());
    }

    #[test]
    fn idle_engines_read_zero() {
        let v = inst(&[("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D", 0.0)]);
        assert_eq!(busiest(&v, &[]), 0.0);
    }

    #[test]
    fn software_renderers_are_left_out_unless_they_are_all_there_is() {
        let warp = vec!["luid_0x00000000_0x00013812".to_string()];
        let v = inst(&[
            ("pid_9_luid_0x00000000_0x00013812_phys_0_eng_8_engtype_3D", 88.0),
            ("pid_7_luid_0x00000000_0x00012700_phys_0_eng_0_engtype_3D", 3.0),
        ]);
        assert_eq!(busiest(&v, &warp), 3.0);
        assert_eq!(busiest(&v, &[]), 88.0, "the original counts it");
        // Same digits but a longer number is another adapter.
        let other = vec!["luid_0x00000000_0x0001381".to_string()];
        assert_eq!(busiest(&v, &other), 88.0);
        // A machine without a GPU: the software renderer is the only adapter, so it still counts.
        let only = inst(&[("pid_9_luid_0x00000000_0x00013812_phys_0_eng_8_engtype_3D", 40.0)]);
        assert_eq!(busiest(&only, &warp), 40.0);
    }

    #[test]
    fn engine_type_may_contain_anything() {
        let v = inst(&[("pid_1_luid_0x0_0x1_phys_0_eng_12_engtype_Video Codec_eng_9", 7.0)]);
        assert_eq!(busiest(&v, &[]), 7.0);
    }
}
