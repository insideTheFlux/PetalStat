//! Temperatures and fan speeds (not in the original; added at the user's request). Windows has no standard API for
//! these: the GPU temperature comes from the display driver (every build); with the `sensors` build feature the CPU
//! temperature and fans come from HWiNFO's shared memory while HWiNFO runs with "Shared Memory Support" on; with the
//! `pawnio` feature also from PawnIO (`platform::windows::pawnio`, elevated process only).
//! The parser works on a plain byte copy, so it is safe code and can be tested with synthetic buffers.

/// `"HWiS"`: HWiNFO's signature while the data is live.
const SIGNATURE: u32 = 0x5369_5748;
const HEADER: usize = 44;
const NAME: usize = 128;
/// Offsets inside one sensor element: id, instance, original name, user name.
const SENSOR_USER_NAME: usize = 8 + NAME;
/// Offsets inside one reading element.
const READING_TYPE: usize = 0;
const READING_SENSOR: usize = 4;
const READING_USER_LABEL: usize = 12 + NAME;
const READING_UNIT: usize = 12 + 2 * NAME;
const READING_VALUE: usize = READING_UNIT + 16;
const READING_MIN_SIZE: usize = READING_VALUE + 8;
/// HWiNFO reading types we use.
const TYPE_TEMP: u32 = 1;
const TYPE_FAN: u32 = 3;
/// Refuse absurd counts instead of looping over garbage.
const MAX_ELEMENTS: usize = 10_000;

/// What kind of value a reading is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Degrees Celsius.
    Temperature,
    /// Revolutions per minute.
    Fan,
}

/// One value HWiNFO reports.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    /// The device it belongs to, e.g. `"CPU [#0]: Intel Xeon E5-2697 v2: DTS"`.
    pub sensor: String,
    /// The reading's name, e.g. `"CPU Package"`.
    pub label: String,
    /// Temperature or fan.
    pub kind: Kind,
    /// The value in °C or RPM.
    pub value: f64,
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn f64_at(bytes: &[u8], at: usize) -> Option<f64> {
    let b: [u8; 8] = bytes.get(at..at.checked_add(8)?)?.try_into().ok()?;
    Some(f64::from_le_bytes(b))
}

fn str_at(bytes: &[u8], at: usize, len: usize) -> Option<String> {
    let b = bytes.get(at..at.checked_add(len)?)?;
    let end = b.iter().position(|&c| c == 0).unwrap_or(len);
    Some(String::from_utf8_lossy(&b[..end]).trim().to_string())
}

/// Parses a copy of HWiNFO's shared memory. `None` when the buffer is not live HWiNFO data.
/// Malformed elements are skipped; nothing here can panic or read out of bounds.
pub fn parse(bytes: &[u8]) -> Option<Vec<Reading>> {
    if bytes.len() < HEADER || u32_at(bytes, 0)? != SIGNATURE {
        return None;
    }
    let field = |at| u32_at(bytes, at).map(|v| v as usize);
    let (sensor_off, sensor_size, sensor_count) = (field(20)?, field(24)?, field(28)?);
    let (reading_off, reading_size, reading_count) = (field(32)?, field(36)?, field(40)?);
    if sensor_count > MAX_ELEMENTS || reading_count > MAX_ELEMENTS || reading_size < READING_MIN_SIZE {
        return None;
    }
    let sensor_name = |index: usize| -> String {
        index
            .checked_mul(sensor_size)
            .and_then(|o| o.checked_add(sensor_off + SENSOR_USER_NAME))
            .filter(|_| index < sensor_count && sensor_size >= SENSOR_USER_NAME + NAME)
            .and_then(|o| str_at(bytes, o, NAME))
            .unwrap_or_default()
    };
    let mut readings = Vec::new();
    for i in 0..reading_count {
        let Some(base) = i
            .checked_mul(reading_size)
            .and_then(|o| o.checked_add(reading_off))
        else {
            break;
        };
        let kind = match u32_at(bytes, base + READING_TYPE) {
            Some(TYPE_TEMP) => Kind::Temperature,
            Some(TYPE_FAN) => Kind::Fan,
            Some(_) => continue,
            None => break,
        };
        let (Some(sensor), Some(label), Some(value)) = (
            field(base + READING_SENSOR),
            str_at(bytes, base + READING_USER_LABEL, NAME),
            f64_at(bytes, base + READING_VALUE),
        ) else {
            break;
        };
        if value.is_finite() {
            readings.push(Reading {
                sensor: sensor_name(sensor),
                label,
                kind,
                value,
            });
        }
    }
    Some(readings)
}

/// The values the HUD shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Selected {
    /// CPU package temperature, °C.
    pub cpu_temp_c: Option<f32>,
    /// CPU fans as `(label, rpm)`, in HWiNFO's order.
    pub cpu_fans: Vec<(String, f32)>,
    /// GPU core temperature, °C.
    pub gpu_temp_c: Option<f32>,
}

fn is_cpu(sensor: &str) -> bool {
    sensor.starts_with("CPU [")
}

fn is_gpu(sensor: &str) -> bool {
    sensor.starts_with("GPU [") || sensor.starts_with("dGPU [") || sensor.starts_with("iGPU [")
}

/// Picks the CPU temperature, the CPU fans and the GPU temperature.
///
/// - CPU temperature: the first "CPU Package" on a CPU sensor (HWiNFO lists the DTS reading first), else "Core Max".
/// - CPU fans: fans whose label mentions "CPU" (e.g. "CPU", "CPU OPT"), not on a GPU sensor. Stopped fans (0 RPM)
///   are kept: a stopped CPU fan is worth seeing.
/// - GPU temperature: the first "GPU Temperature" on a GPU sensor.
pub fn select(readings: &[Reading]) -> Selected {
    let temp = |pred: &dyn Fn(&Reading) -> bool| {
        readings
            .iter()
            .find(|r| r.kind == Kind::Temperature && pred(r))
            .map(|r| r.value as f32)
    };
    let cpu_temp_c = temp(&|r| is_cpu(&r.sensor) && r.label == "CPU Package")
        .or_else(|| temp(&|r| is_cpu(&r.sensor) && r.label == "Core Max"));
    let gpu_temp_c = temp(&|r| is_gpu(&r.sensor) && r.label == "GPU Temperature");
    let cpu_fans = readings
        .iter()
        .filter(|r| r.kind == Kind::Fan && !is_gpu(&r.sensor) && r.label.to_uppercase().contains("CPU"))
        .map(|r| (r.label.clone(), r.value as f32))
        .collect();
    Selected {
        cpu_temp_c,
        cpu_fans,
        gpu_temp_c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SENSOR_SIZE: usize = 392;
    const READING_SIZE: usize = 460;

    fn put_str(buf: &mut [u8], at: usize, s: &str) {
        buf[at..at + s.len()].copy_from_slice(s.as_bytes());
    }

    /// Builds a buffer laid out like HWiNFO's shared memory (version 2).
    fn build(sensors: &[&str], readings: &[(u32, u32, &str, f64)]) -> Vec<u8> {
        let sensor_off = HEADER + 4;
        let reading_off = sensor_off + sensors.len() * SENSOR_SIZE;
        let mut buf = vec![0u8; reading_off + readings.len() * READING_SIZE];
        let mut put = |at: usize, v: u32| buf[at..at + 4].copy_from_slice(&v.to_le_bytes());
        put(0, SIGNATURE);
        put(4, 2);
        put(20, sensor_off as u32);
        put(24, SENSOR_SIZE as u32);
        put(28, sensors.len() as u32);
        put(32, reading_off as u32);
        put(36, READING_SIZE as u32);
        put(40, readings.len() as u32);
        for (i, name) in sensors.iter().enumerate() {
            put_str(&mut buf, sensor_off + i * SENSOR_SIZE + SENSOR_USER_NAME, name);
        }
        for (i, (kind, sensor, label, value)) in readings.iter().enumerate() {
            let base = reading_off + i * READING_SIZE;
            buf[base..base + 4].copy_from_slice(&kind.to_le_bytes());
            buf[base + 4..base + 8].copy_from_slice(&sensor.to_le_bytes());
            put_str(&mut buf, base + READING_USER_LABEL, label);
            buf[base + READING_VALUE..base + READING_VALUE + 8].copy_from_slice(&value.to_le_bytes());
        }
        buf
    }

    /// Shaped like this PC's HWiNFO output (2026-11-09).
    fn this_pc() -> Vec<u8> {
        build(
            &[
                "CPU [#0]: Intel Xeon E5-2697 v2: DTS",
                "CPU [#0]: Intel Xeon E5-2697 v2: Enhanced",
                "ASUS SABERTOOTH X79 (Nuvoton NCT6776F)",
                "dGPU [#0]: NVIDIA GeForce GTX 1070",
            ],
            &[
                (TYPE_TEMP, 0, "Core 0", 27.0),
                (TYPE_TEMP, 0, "CPU Package", 30.0),
                (TYPE_TEMP, 1, "CPU Package", 40.0),
                (2, 2, "Vcore", 1.1),
                (TYPE_TEMP, 2, "CPU", 24.0),
                (TYPE_FAN, 2, "Chassis1", 1131.0),
                (TYPE_FAN, 2, "CPU", 2928.0),
                (TYPE_FAN, 2, "CPU OPT", 2191.0),
                (TYPE_TEMP, 3, "GPU Temperature", 40.6),
                (TYPE_FAN, 3, "GPU Fan", 1099.0),
            ],
        )
    }

    #[test]
    fn picks_package_temperature_cpu_fans_and_gpu_temperature() {
        let readings = parse(&this_pc()).unwrap();
        assert_eq!(readings.len(), 9, "the voltage reading is skipped");
        let s = select(&readings);
        assert_eq!(s.cpu_temp_c, Some(30.0));
        assert_eq!(
            s.cpu_fans,
            vec![("CPU".to_string(), 2928.0), ("CPU OPT".to_string(), 2191.0)]
        );
        assert_eq!(s.gpu_temp_c, Some(40.6));
    }

    #[test]
    fn core_max_is_the_fallback_cpu_temperature() {
        let buf = build(&["CPU [#0]: X"], &[(TYPE_TEMP, 0, "Core Max", 55.0)]);
        assert_eq!(select(&parse(&buf).unwrap()).cpu_temp_c, Some(55.0));
    }

    #[test]
    fn nothing_matching_is_none_not_zero() {
        let buf = build(&["Drive: SSD"], &[(TYPE_TEMP, 0, "Drive Temperature", 41.0)]);
        assert_eq!(select(&parse(&buf).unwrap()), Selected::default());
    }

    #[test]
    fn dead_or_short_or_garbage_buffers_are_rejected_without_panicking() {
        assert_eq!(parse(&[]), None);
        assert_eq!(parse(&[0u8; 100]), None);
        let mut dead = this_pc();
        dead[0..4].copy_from_slice(b"DEAD");
        assert_eq!(parse(&dead), None);
        // Truncated anywhere: never panics, returns what it could read.
        let full = this_pc();
        for cut in (0..full.len()).step_by(37) {
            let _ = parse(&full[..cut]);
        }
        // Huge counts and offsets.
        let mut wild = this_pc();
        wild[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(parse(&wild), None);
        let mut wild = this_pc();
        wild[32..36].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(parse(&wild), Some(vec![]));
        let mut wild = this_pc();
        wild[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
        // Sensor 0 still resolves (0 * size = 0); every later sensor's name is out of range and left empty.
        let named: Vec<bool> = parse(&wild)
            .unwrap()
            .iter()
            .map(|r| !r.sensor.is_empty())
            .collect();
        assert!(named.iter().skip(2).all(|n| !n), "{named:?}");
    }

    #[test]
    fn non_finite_values_are_dropped() {
        let buf = build(&["CPU [#0]: X"], &[(TYPE_TEMP, 0, "CPU Package", f64::NAN)]);
        assert!(parse(&buf).unwrap().is_empty());
    }
}
