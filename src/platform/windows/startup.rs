//! "Start with Windows": a value in the user's `Run` registry key whose data is the command line
//! `"<exe>" --start-minimized`, so the app starts in the tray at login. (The original makes a Startup folder
//! shortcut through PowerShell; the registry key needs no helper process.) Every function takes the key path and
//! value name as parameters so the tests use a throwaway key and never touch the real `Run` key.
#![allow(unsafe_code)]

use crate::error::{Error, Result};
use std::path::Path;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE,
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::core::PCWSTR;

/// The key Windows reads at login, and the name this app's value has in it.
pub(super) const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
pub(super) const VALUE_NAME: &str = "PetalStat";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn check(what: &str, status: WIN32_ERROR) -> Result<()> {
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(Error::Sensor(format!("{what}: error {}", status.0)))
    }
}

/// An open registry key, closed on drop.
struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the handle came from a successful RegOpenKeyExW / RegCreateKeyExW and is closed once, here.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

/// Opens `subkey` of the current user's hive. `None` when it does not exist (and `create` is false).
fn open(
    subkey: &str,
    access: windows::Win32::System::Registry::REG_SAM_FLAGS,
    create: bool,
) -> Result<Option<Key>> {
    let name = wide(subkey);
    let mut handle = HKEY::default();
    let status = if create {
        // SAFETY: `name` is a null-terminated UTF-16 buffer that outlives the call, `handle` is a valid out
        // pointer, and the optional class, security and disposition arguments are null.
        unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(name.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                access,
                None,
                &mut handle,
                None,
            )
        }
    } else {
        // SAFETY: as above.
        unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(name.as_ptr()),
                None,
                access,
                &mut handle,
            )
        }
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    check("registry open", status)?;
    Ok(Some(Key(handle)))
}

/// The command line stored for `name`, if the value exists.
pub(super) fn read(subkey: &str, name: &str) -> Result<Option<String>> {
    let Some(key) = open(subkey, KEY_QUERY_VALUE, false)? else {
        return Ok(None);
    };
    let value = wide(name);
    let mut kind = REG_VALUE_TYPE(0);
    let mut size = 0u32;
    // SAFETY: querying with no data buffer asks only for the size; all pointers are valid for the call.
    let status = unsafe {
        RegQueryValueExW(
            key.0,
            PCWSTR(value.as_ptr()),
            None,
            Some(&mut kind),
            None,
            Some(&mut size),
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if status != ERROR_MORE_DATA {
        check("registry query", status)?;
    }
    if kind != REG_SZ {
        return Err(Error::Sensor("startup entry is not a string".into()));
    }
    let mut data = vec![0u8; size as usize + 2];
    let mut capacity = u32::try_from(data.len()).unwrap_or(u32::MAX);
    // SAFETY: `data` is a writable buffer of `capacity` bytes, which is what the call is told.
    let status = unsafe {
        RegQueryValueExW(
            key.0,
            PCWSTR(value.as_ptr()),
            None,
            None,
            Some(data.as_mut_ptr()),
            Some(&mut capacity),
        )
    };
    check("registry read", status)?;
    let units: Vec<u16> = data[..(capacity as usize).min(data.len())]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .take_while(|unit| *unit != 0)
        .collect();
    Ok(Some(String::from_utf16_lossy(&units)))
}

/// Stores `command` for `name` (creating the key if needed), or removes the value when `command` is `None`.
pub(super) fn write(subkey: &str, name: &str, command: Option<&str>) -> Result<()> {
    let value = wide(name);
    match command {
        Some(command) => {
            let Some(key) = open(subkey, KEY_SET_VALUE, true)? else {
                return Err(Error::Sensor("could not create the startup key".into()));
            };
            let bytes: Vec<u8> = wide(command).iter().flat_map(|unit| unit.to_le_bytes()).collect();
            // SAFETY: `key` is open for writing, `value` is null-terminated, and `bytes` holds the UTF-16 text
            // with its terminator, as REG_SZ requires.
            let status = unsafe { RegSetValueExW(key.0, PCWSTR(value.as_ptr()), None, REG_SZ, Some(&bytes)) };
            check("registry write", status)
        }
        None => {
            let Some(key) = open(subkey, KEY_SET_VALUE, false)? else {
                return Ok(());
            };
            // SAFETY: `key` is open for writing and `value` is null-terminated.
            let status = unsafe { RegDeleteValueW(key.0, PCWSTR(value.as_ptr())) };
            if status == ERROR_FILE_NOT_FOUND {
                return Ok(());
            }
            check("registry delete", status)
        }
    }
}

/// The command line that starts `exe` in the tray.
pub(super) fn command_line(exe: &Path) -> String {
    format!("\"{}\" --start-minimized", exe.display())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::RegDeleteKeyW;

    /// A throwaway key under HKCU, removed when the test ends.
    struct Scratch(String);

    impl Scratch {
        fn new(test: &str) -> Self {
            Self(format!(
                "Software\\PetalStat Tests\\{test}-{}",
                std::process::id()
            ))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let (leaf, parent) = (wide(&self.0), wide("Software\\PetalStat Tests"));
            // SAFETY: null-terminated names, valid for the calls; failures (already gone) are fine.
            unsafe {
                let _ = RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(leaf.as_ptr()));
                let _ = RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(parent.as_ptr()));
            }
        }
    }

    #[test]
    fn a_value_is_written_read_replaced_and_removed() {
        let key = Scratch::new("roundtrip");
        assert_eq!(read(&key.0, VALUE_NAME).unwrap(), None, "no key yet");
        // Removing something that is not there is fine and does not create the key.
        write(&key.0, VALUE_NAME, None).unwrap();
        assert_eq!(read(&key.0, VALUE_NAME).unwrap(), None);
        let command = command_line(Path::new("C:\\Program Files\\PetalStat\\petalstat.exe"));
        assert_eq!(
            command,
            "\"C:\\Program Files\\PetalStat\\petalstat.exe\" --start-minimized"
        );
        write(&key.0, VALUE_NAME, Some(&command)).unwrap();
        assert_eq!(
            read(&key.0, VALUE_NAME).unwrap().as_deref(),
            Some(command.as_str())
        );
        // Replacing keeps one value; non-ASCII paths survive.
        let other = command_line(Path::new("C:\\Users\\Zoë\\petalstat.exe"));
        write(&key.0, VALUE_NAME, Some(&other)).unwrap();
        assert_eq!(read(&key.0, VALUE_NAME).unwrap().as_deref(), Some(other.as_str()));
        write(&key.0, VALUE_NAME, None).unwrap();
        assert_eq!(read(&key.0, VALUE_NAME).unwrap(), None);
        // Other values in the same key are left alone.
        write(&key.0, "Other", Some("x")).unwrap();
        write(&key.0, VALUE_NAME, Some("y")).unwrap();
        write(&key.0, VALUE_NAME, None).unwrap();
        assert_eq!(read(&key.0, "Other").unwrap().as_deref(), Some("x"));
    }

    #[test]
    fn the_real_run_key_is_only_read_here() {
        // Reading must work (or report an error) without changing anything.
        let before = read(RUN_KEY, VALUE_NAME);
        let after = read(RUN_KEY, VALUE_NAME);
        assert_eq!(before.is_ok(), after.is_ok());
        if let (Ok(a), Ok(b)) = (before, after) {
            assert_eq!(a, b);
        }
    }
}
