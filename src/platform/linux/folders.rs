//! The user's folders, by the freedesktop.org rules.

use crate::error::Result;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Where programs keep their settings: `$XDG_CONFIG_HOME`, or `~/.config`.
pub(super) fn config() -> Result<PathBuf> {
    Ok(config_in(
        std::env::var_os("XDG_CONFIG_HOME"),
        &super::super::unix::home()?,
    ))
}

/// A relative path in the variable is to be ignored, says the rule.
fn config_in(variable: Option<OsString>, home: &Path) -> PathBuf {
    variable
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(|| home.join(".config"))
}

/// This user's folder for sockets and the like, which goes with the login session. `None` when there is none.
pub(super) fn runtime() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute() && dir.is_dir())
}

/// The Pictures folder, whatever it is called in the user's language.
pub(super) fn pictures() -> Result<PathBuf> {
    let home = super::super::unix::home()?;
    let names = std::fs::read_to_string(config()?.join("user-dirs.dirs")).unwrap_or_default();
    Ok(pictures_in(&names, &home).unwrap_or_else(|| home.join("Pictures")))
}

/// Reads `XDG_PICTURES_DIR="$HOME/Bilder"` from the text of `user-dirs.dirs`; the path is there in this form or
/// absolute.
fn pictures_in(user_dirs: &str, home: &Path) -> Option<PathBuf> {
    let value = user_dirs
        .lines()
        .filter_map(|line| line.trim().strip_prefix("XDG_PICTURES_DIR="))
        .next_back()?
        .trim()
        .trim_matches('"');
    match value.strip_prefix("$HOME") {
        Some(rest) => Some(home.join(rest.trim_start_matches('/'))),
        None => Some(PathBuf::from(value)).filter(|dir| dir.is_absolute()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_go_where_the_variable_says_or_to_dot_config() {
        let home = Path::new("/home/me");
        assert_eq!(config_in(None, home), Path::new("/home/me/.config"));
        assert_eq!(config_in(Some("/etc/me".into()), home), Path::new("/etc/me"));
        for ignored in ["", "relative/path"] {
            assert_eq!(
                config_in(Some(ignored.into()), home),
                Path::new("/home/me/.config")
            );
        }
    }

    #[test]
    fn the_pictures_folder_is_found_under_its_local_name() {
        let home = Path::new("/home/me");
        let german = "# comment\nXDG_MUSIC_DIR=\"$HOME/Musik\"\nXDG_PICTURES_DIR=\"$HOME/Bilder\"\n";
        assert_eq!(pictures_in(german, home), Some("/home/me/Bilder".into()));
        assert_eq!(
            pictures_in("XDG_PICTURES_DIR=\"/data/photos\"", home),
            Some("/data/photos".into())
        );
        // Switched off: the folder is the home folder itself.
        assert_eq!(
            pictures_in("XDG_PICTURES_DIR=\"$HOME/\"", home),
            Some(home.into())
        );
        assert_eq!(pictures_in("XDG_PICTURES_DIR=\"Photos\"", home), None);
        assert_eq!(pictures_in("", home), None);
    }
}
