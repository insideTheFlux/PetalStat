//! What Linux and macOS have in common: one instance per user, the local time, the home folder.

use crate::error::{Error, Result};
use std::path::{Path, PathBuf};

mod clock;
pub(super) mod instance;

pub(super) use clock::local_time;

/// The user's home folder.
pub(super) fn home() -> Result<PathBuf> {
    std::env::home_dir()
        .filter(|dir| dir.is_absolute())
        .ok_or_else(|| Error::Sensor("the home folder is not known".into()))
}

/// The folder screenshots go to: `CPU_BLOOM_PICTURES` when set (the original has the same switch), else `pictures`,
/// and in it a folder of our own.
pub(super) fn screenshots_dir(pictures: impl FnOnce() -> Result<PathBuf>) -> Result<PathBuf> {
    let base = match std::env::var_os("CPU_BLOOM_PICTURES") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => pictures()?,
    };
    Ok(base.join(crate::APP_NAME))
}

/// How many files, sockets and the like this process has open: the entries of `dir`, which lists them.
pub(super) fn open_files(dir: &Path) -> Result<u32> {
    let entries = std::fs::read_dir(dir).map_err(|source| Error::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    // Reading the folder opens one more, which is not ours to count.
    Ok(u32::try_from(entries.count())
        .unwrap_or(u32::MAX)
        .saturating_sub(1))
}

/// Writes `text` to `path` whole or not at all, making the folder first. Login items are read by other programs, which
/// must never see half a file.
pub(super) fn write_whole(path: &Path, text: &str) -> Result<()> {
    let failed = |source| Error::Io {
        path: path.to_path_buf(),
        source,
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(failed)?;
    }
    let half = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&half, text)
        .and_then(|()| std::fs::rename(&half, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&half);
            failed(e)
        })
}

/// Removes `path`; it is fine if it is not there.
pub(super) fn remove(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Error::Io {
            path: path.to_path_buf(),
            source: e,
        }),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_home_folder_is_absolute() {
        assert!(home().unwrap().is_absolute());
    }

    #[test]
    fn open_files_follow_what_is_open() {
        // Other tests open and close files at the same time, so look for a jump they cannot cause. (Not too many:
        // macOS allows a process 256 unless it asks for more.)
        let dir = Path::new("/dev/fd");
        let before = open_files(dir).unwrap();
        let held: Vec<_> = (0..100)
            .map(|_| std::fs::File::open("/dev/null").unwrap())
            .collect();
        let after = open_files(dir).unwrap();
        assert!(after >= before + 50, "{before} then {after}");
        drop(held);
        assert!(open_files(Path::new("/no/such/folder")).is_err());
    }

    #[test]
    fn files_are_written_whole_replaced_and_removed() {
        let dir = std::env::temp_dir().join(format!("petalstat-whole-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("deeper").join("a.desktop");
        write_whole(&path, "one").unwrap();
        write_whole(&path, "two").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "two");
        // Nothing else is left beside it.
        assert_eq!(std::fs::read_dir(dir.join("deeper")).unwrap().count(), 1);
        remove(&path).unwrap();
        remove(&path).unwrap();
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
