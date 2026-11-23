//! The user's Pictures folder (which follows OneDrive and relocations) and the local time, for screenshots.
#![allow(unsafe_code)]

use crate::error::{Error, Result};
use crate::platform::LocalTime;
use std::path::PathBuf;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::{FOLDERID_Pictures, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

/// The Pictures known folder.
pub(super) fn pictures() -> Result<PathBuf> {
    // SAFETY: the folder id is a valid constant GUID and the token is null (the current user). On success the
    // call returns a null-terminated wide string allocated by the shell, which is copied and then freed.
    let path = unsafe {
        let ptr = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None)
            .map_err(|e| Error::Sensor(format!("Pictures folder: {e}")))?;
        let text = ptr.to_string();
        CoTaskMemFree(Some(ptr.0.cast_const().cast()));
        text
    };
    let path = path.map_err(|e| Error::Sensor(format!("Pictures folder: {e}")))?;
    if path.is_empty() {
        return Err(Error::Sensor("Pictures folder is empty".into()));
    }
    Ok(PathBuf::from(path))
}

/// The local date and time.
pub(super) fn local_time() -> LocalTime {
    // SAFETY: `GetLocalTime` has no preconditions and returns the time by value.
    let t = unsafe { GetLocalTime() };
    LocalTime {
        year: u32::from(t.wYear),
        month: u32::from(t.wMonth),
        day: u32::from(t.wDay),
        hour: u32::from(t.wHour),
        minute: u32::from(t.wMinute),
        second: u32::from(t.wSecond),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_is_an_absolute_folder_and_the_clock_is_sane() {
        if let Ok(p) = pictures() {
            assert!(p.is_absolute(), "{p:?}");
        }
        let t = local_time();
        assert!((2024..2200).contains(&t.year) && (1..=12).contains(&t.month) && (1..=31).contains(&t.day));
        assert!(t.hour < 24 && t.minute < 60 && t.second < 62);
    }
}
