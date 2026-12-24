//! The local date and time, which Rust's standard library cannot tell.
#![allow(unsafe_code)]

use crate::error::{Error, Result};
use crate::platform::LocalTime;
use std::time::{SystemTime, UNIX_EPOCH};

/// The local date and time now.
pub(in crate::platform) fn local_time() -> Result<LocalTime> {
    let since_1970 = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| Error::Sensor(format!("clock: {e}")))?;
    local_time_at(since_1970.as_secs())
}

fn local_time_at(seconds: u64) -> Result<LocalTime> {
    let unknown = || Error::Sensor("local time".into());
    let seconds = libc::time_t::try_from(seconds).map_err(|_| unknown())?;
    let mut parts = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: both pointers are valid for the whole call, and `localtime_r` keeps neither.
    if unsafe { libc::localtime_r(&seconds, parts.as_mut_ptr()) }.is_null() {
        return Err(unknown());
    }
    // SAFETY: `localtime_r` did not return null, so it has filled the structure.
    let parts = unsafe { parts.assume_init() };
    let field = |value: libc::c_int| u32::try_from(value).map_err(|_| unknown());
    Ok(LocalTime {
        // `tm` counts years from 1900 and months from 0.
        year: field(parts.tm_year + 1900)?,
        month: field(parts.tm_mon + 1)?,
        day: field(parts.tm_mday)?,
        hour: field(parts.tm_hour)?,
        minute: field(parts.tm_min)?,
        second: field(parts.tm_sec)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moment_is_split_into_a_plausible_local_date() {
        // 2026-06-15 12:34:56 UTC. No time zone is a whole day away, so the month and the seconds are the same
        // everywhere, and the minutes too but for zones off by 15, 30 or 45.
        let t = local_time_at(1_781_526_896).unwrap();
        assert_eq!((t.year, t.month, t.second), (2026, 6, 56));
        assert!((14..=16).contains(&t.day), "{t:?}");
        assert_eq!(t.minute % 15, 34 % 15, "{t:?}");
        assert!(t.hour < 24);
    }

    #[test]
    fn now_is_after_this_was_written() {
        assert!(local_time().unwrap().year >= 2026);
    }
}
