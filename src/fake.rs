//! Test hooks `CPU_BLOOM_FAKE_LOAD` and `CPU_BLOOM_FAKE_TEMP`, same syntax as the Java app:
//! a constant (`0.5`) or `seconds:value` points (`0:0,2:1,8:1,10:0`), interpolated linearly and held after the last one.

use crate::error::{Error, Result};

/// Valid range of a fake load.
pub const LOAD_RANGE: (f32, f32) = (0.0, 1.0);
/// Valid range of a fake temperature, °C.
pub const TEMP_RANGE: (f32, f32) = (-50.0, 150.0);

/// A piecewise-linear value over time since startup.
#[derive(Debug, Clone, PartialEq)]
pub struct Schedule {
    points: Vec<(f32, f32)>,
}

impl Schedule {
    /// Parses a spec; values are clamped to `range`. `what` names the variable in errors.
    /// Empty or blank specs are an error here: use [`Schedule::from_env`] to treat them as "not set".
    pub fn parse(what: &'static str, spec: &str, range: (f32, f32)) -> Result<Self> {
        let bad = |detail: String| Error::Parse { what, detail };
        let mut points = Vec::new();
        for part in spec.trim().split(',') {
            let fields: Vec<&str> = part.trim().split(':').collect();
            let number = |s: &str| -> Result<f32> {
                match s.trim().parse::<f32>() {
                    Ok(v) if v.is_finite() => Ok(v),
                    _ => Err(bad(format!("not a number: {s:?}"))),
                }
            };
            let point = match fields.as_slice() {
                [value] => (0.0, number(value)?),
                [seconds, value] => (number(seconds)?, number(value)?),
                _ => return Err(bad(format!("expected value or seconds:value, got {part:?}"))),
            };
            points.push((point.0, point.1.clamp(range.0, range.1)));
        }
        Ok(Self { points })
    }

    /// Reads an environment variable. Unset or blank gives `None`; a malformed value gives `None` too and
    /// is reported on stderr (a test hook must never stop the app).
    pub fn from_env(var: &'static str, range: (f32, f32)) -> Option<Self> {
        let spec = std::env::var(var).ok()?;
        if spec.trim().is_empty() {
            return None;
        }
        match Self::parse(var, &spec, range) {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!("petalstat: ignoring {e}");
                None
            }
        }
    }

    /// The value `seconds` after startup.
    pub fn value_at(&self, seconds: f32) -> f32 {
        let Some(&(t0, v0)) = self.points.first() else {
            return f32::NAN;
        };
        if seconds <= t0 {
            return v0;
        }
        for pair in self.points.windows(2) {
            let (ta, va) = pair[0];
            let (tb, vb) = pair[1];
            if seconds <= tb {
                let span = tb - ta;
                let k = if span > 0.0 { (seconds - ta) / span } else { 1.0 };
                return va + (vb - va) * k;
            }
        }
        self.points.last().map_or(f32::NAN, |p| p.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(spec: &str) -> Result<Schedule> {
        Schedule::parse("CPU_BLOOM_FAKE_LOAD", spec, LOAD_RANGE)
    }

    #[test]
    fn constant_holds_forever() {
        let s = load("0.5").unwrap();
        assert_eq!(s.value_at(0.0), 0.5);
        assert_eq!(s.value_at(1000.0), 0.5);
        assert_eq!(s.value_at(-3.0), 0.5);
    }

    #[test]
    fn ramps_and_holds() {
        let s = load("0:0,2:1,8:1,10:0").unwrap();
        assert_eq!(s.value_at(0.0), 0.0);
        assert_eq!(s.value_at(1.0), 0.5);
        assert_eq!(s.value_at(5.0), 1.0);
        assert_eq!(s.value_at(9.0), 0.5);
        assert_eq!(s.value_at(99.0), 0.0);
    }

    #[test]
    fn values_are_clamped() {
        assert_eq!(load("7").unwrap().value_at(0.0), 1.0);
        assert_eq!(load("-2").unwrap().value_at(0.0), 0.0);
        let t = Schedule::parse("CPU_BLOOM_FAKE_TEMP", "0:40,5:900", TEMP_RANGE).unwrap();
        assert_eq!(t.value_at(10.0), 150.0);
    }

    #[test]
    fn whitespace_is_tolerated() {
        let s = load(" 0 : 0 , 2 : 1 ").unwrap();
        assert_eq!(s.value_at(1.0), 0.5);
    }

    #[test]
    fn zero_length_segment_jumps() {
        let s = load("1:0,1:1").unwrap();
        assert_eq!(s.value_at(0.5), 0.0);
        assert_eq!(s.value_at(1.0), 0.0);
        assert_eq!(s.value_at(1.5), 1.0);
    }

    #[test]
    fn malformed_specs_are_errors_not_panics() {
        for spec in [
            "", " ", ",", "abc", "1:2:3", "0:", ":1", "nan", "inf", "0:0,,1:1", "1e99999x",
        ] {
            assert!(load(spec).is_err(), "{spec:?} should be rejected");
        }
    }

    #[test]
    fn huge_but_finite_values_are_clamped() {
        assert_eq!(load("1e30").unwrap().value_at(0.0), 1.0);
    }

    #[test]
    fn from_env_unset_is_none() {
        assert!(Schedule::from_env("CPU_BLOOM_TEST_HOOK_DEFINITELY_UNSET", LOAD_RANGE).is_none());
    }
}
