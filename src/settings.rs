//! The settings file, ported from `Settings.pde`: `settings.properties` with the same keys as the original
//! (`theme`, `alwaysOnTop`), re-read when its timestamp changes. A missing, unreadable or corrupt file means
//! defaults; nothing here can fail the app.

use crate::theme::DEFAULT_THEME;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// File name inside the platform's settings directory.
pub const FILE_NAME: &str = "settings.properties";
/// How often the file's timestamp is checked.
pub const CHECK_PERIOD: Duration = Duration::from_millis(250);
/// Files larger than this are treated as corrupt.
const MAX_BYTES: u64 = 64 * 1024;
const HEADER: &str = "#PetalStat settings";

/// Every file the program keeps in its settings directory.
pub const ALL_FILES: [&str; 3] = [
    FILE_NAME,
    crate::geometry::WINDOW_FILE,
    crate::geometry::OVERLAY_FILE,
];

/// Copies the settings files from `previous` (the folder used under an earlier name) into `current`, once: only when
/// `current` does not exist yet, so later changes are never overwritten. `previous` is left as it is (it may also be
/// the original CPU Bloom's). Returns the names of the files copied; none when there was nothing to copy.
pub fn adopt_previous(previous: &Path, current: &Path) -> std::io::Result<Vec<&'static str>> {
    if current.exists() {
        return Ok(Vec::new());
    }
    let found: Vec<&'static str> = ALL_FILES
        .into_iter()
        .filter(|name| previous.join(name).is_file())
        .collect();
    if found.is_empty() {
        return Ok(Vec::new());
    }
    std::fs::create_dir_all(current)?;
    for name in &found {
        std::fs::copy(previous.join(name), current.join(name))?;
    }
    Ok(found)
}

/// The values the app understands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Active theme id.
    pub theme: String,
    /// Whether the full window stays above others.
    pub always_on_top: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: DEFAULT_THEME.to_string(),
            always_on_top: false,
        }
    }
}

/// Splits properties text into `(key, value)` pairs in file order. Comments (`#`, `!`), blank lines and lines
/// without a separator are skipped; the separator is the first `=` or `:`.
pub(crate) fn parse_pairs(text: &str) -> Vec<(String, String)> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with('!'))
        .filter_map(|l| l.split_once(['=', ':']))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .filter(|(k, _)| !k.is_empty())
        .collect()
}

pub(crate) fn lookup<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    // The last occurrence wins, as in `java.util.Properties`.
    pairs
        .iter()
        .rev()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

impl Settings {
    /// Reads settings from properties text. Unknown keys are ignored; bad values fall back to defaults.
    pub fn parse(text: &str) -> Self {
        let pairs = parse_pairs(text);
        let defaults = Self::default();
        Self {
            theme: lookup(&pairs, "theme")
                .filter(|t| !t.is_empty())
                .map_or(defaults.theme, str::to_string),
            // Same rule as `Boolean.parseBoolean`: only "true" (any case) is true.
            always_on_top: lookup(&pairs, "alwaysOnTop").is_some_and(|v| v.eq_ignore_ascii_case("true")),
        }
    }
}

/// The settings file on disk.
#[derive(Debug)]
pub struct Store {
    path: PathBuf,
    /// Timestamp seen at the last read; `None` when the file was missing. Outer `None` = never read.
    stamp: Option<Option<SystemTime>>,
    last_check: Option<Instant>,
}

impl Store {
    /// A store for `settings.properties` inside `dir`. Nothing is read or created yet.
    pub fn new(dir: &Path) -> Self {
        Self {
            path: dir.join(FILE_NAME),
            stamp: None,
            last_check: None,
        }
    }

    /// The file's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn modified(&self) -> Option<SystemTime> {
        std::fs::metadata(&self.path).and_then(|m| m.modified()).ok()
    }

    fn read_text(&self) -> String {
        match std::fs::metadata(&self.path) {
            Ok(m) if m.is_file() && m.len() <= MAX_BYTES => {}
            _ => return String::new(),
        }
        std::fs::read(&self.path)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default()
    }

    /// Reads the file now. Missing or corrupt gives defaults.
    pub fn load(&mut self) -> Settings {
        self.stamp = Some(self.modified());
        Settings::parse(&self.read_text())
    }

    /// Call every frame. Checks the timestamp at most every 250 ms and returns the settings when the file
    /// changed (including the first call, and when it appears or disappears).
    pub fn poll(&mut self, now: Instant) -> Option<Settings> {
        if self
            .last_check
            .is_some_and(|t| now.saturating_duration_since(t) < CHECK_PERIOD)
        {
            return None;
        }
        self.last_check = Some(now);
        if self.stamp == Some(self.modified()) {
            return None;
        }
        Some(self.load())
    }

    /// Updates one key and keeps every other line's key and value. Returns a message on failure; the caller
    /// may show or log it, the app carries on with the value in memory.
    pub fn save(&mut self, key: &str, value: &str) -> Result<(), String> {
        let mut pairs = parse_pairs(&self.read_text());
        pairs.retain(|(k, _)| k != key);
        pairs.push((key.to_string(), value.to_string()));
        let mut text = String::from(HEADER);
        text.push('\n');
        for (k, v) in &pairs {
            text.push_str(&format!("{k}={v}\n"));
        }
        let failed = |e: std::io::Error| format!("could not save settings to {}: {e}", self.path.display());
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(failed)?;
        }
        std::fs::write(&self.path, text).map_err(failed)?;
        // Our own write is not a change to react to.
        self.stamp = Some(self.modified());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("petalstat-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_previous_settings_are_copied_once_and_never_over_newer_ones() {
        let base = temp_dir("adopt");
        let (previous, current) = (base.join("CPU Bloom"), base.join("PetalStat"));
        std::fs::create_dir_all(&previous).unwrap();
        std::fs::write(previous.join(FILE_NAME), "theme=ridge\n").unwrap();
        std::fs::write(previous.join("overlay.properties"), "size=300\n").unwrap();
        std::fs::write(previous.join("unrelated.txt"), "not ours").unwrap();

        let copied = adopt_previous(&previous, &current).unwrap();
        assert_eq!(copied, vec![FILE_NAME, "overlay.properties"]);
        assert_eq!(
            std::fs::read_to_string(current.join(FILE_NAME)).unwrap(),
            "theme=ridge\n"
        );
        assert!(!current.join("unrelated.txt").exists());
        assert!(
            previous.join(FILE_NAME).exists(),
            "the previous folder is left as it is"
        );

        // Once the new folder exists, a newer choice there is never replaced by the old one.
        std::fs::write(current.join(FILE_NAME), "theme=ridge\n").unwrap();
        assert!(adopt_previous(&previous, &current).unwrap().is_empty());
        assert_eq!(
            std::fs::read_to_string(current.join(FILE_NAME)).unwrap(),
            "theme=ridge\n"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn without_previous_settings_nothing_is_created() {
        let base = temp_dir("adopt-none");
        let current = base.join("PetalStat");
        assert!(
            adopt_previous(&base.join("missing"), &current)
                .unwrap()
                .is_empty()
        );
        std::fs::create_dir_all(base.join("empty")).unwrap();
        assert!(adopt_previous(&base.join("empty"), &current).unwrap().is_empty());
        assert!(!current.exists(), "no empty settings folder is made");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn parses_the_originals_format() {
        let s = Settings::parse("#CPU Bloom settings\n#Mon Nov 09 2026\nalwaysOnTop=true\ntheme=ridge\n");
        assert_eq!(
            s,
            Settings {
                theme: "ridge".into(),
                always_on_top: true
            }
        );
    }

    #[test]
    fn tolerant_of_spacing_colons_and_case() {
        let s = Settings::parse("  theme : ridge \r\n! note\nalwaysOnTop = TRUE\n");
        assert_eq!(
            s,
            Settings {
                theme: "ridge".into(),
                always_on_top: true
            }
        );
    }

    #[test]
    fn garbage_gives_defaults() {
        for text in [
            "",
            "\0\0\0",
            "====",
            "theme=",
            "alwaysOnTop=yes",
            "no separator here",
            "=x\n:y",
        ] {
            assert_eq!(Settings::parse(text), Settings::default(), "{text:?}");
        }
    }

    #[test]
    fn last_duplicate_wins() {
        assert_eq!(Settings::parse("theme=a\ntheme=b").theme, "b");
    }

    #[test]
    fn missing_file_is_defaults_and_save_creates_it() {
        let dir = temp_dir("create");
        let mut store = Store::new(&dir);
        assert_eq!(store.load(), Settings::default());
        store.save("theme", "ridge").unwrap();
        store.save("alwaysOnTop", "true").unwrap();
        assert_eq!(
            store.load(),
            Settings {
                theme: "ridge".into(),
                always_on_top: true
            }
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_keeps_other_keys_including_unknown_ones() {
        let dir = temp_dir("keep");
        std::fs::create_dir_all(&dir).unwrap();
        let mut store = Store::new(&dir);
        std::fs::write(store.path(), "future=1\ntheme=ridge\n").unwrap();
        store.save("theme", "bloom").unwrap();
        let text = std::fs::read_to_string(store.path()).unwrap();
        assert!(text.contains("future=1") && text.contains("theme=bloom") && !text.contains("ridge"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_and_oversized_files_are_defaults() {
        let dir = temp_dir("corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        let mut store = Store::new(&dir);
        std::fs::write(store.path(), [0xff, 0xfe, 0x00, 0x80, b'\n', 0xc3]).unwrap();
        assert_eq!(store.load(), Settings::default());
        std::fs::write(store.path(), vec![b'a'; MAX_BYTES as usize + 1]).unwrap();
        assert_eq!(store.load(), Settings::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn poll_reports_changes_only_and_is_rate_limited() {
        let dir = temp_dir("poll");
        let mut store = Store::new(&dir);
        let t0 = Instant::now();
        // First call always reports (defaults: the file is missing).
        assert_eq!(store.poll(t0), Some(Settings::default()));
        assert_eq!(store.poll(t0 + Duration::from_millis(300)), None);
        // An outside change (the file appears) is seen on the next check, but not before 250 ms have passed.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(store.path(), "theme=ridge\n").unwrap();
        assert_eq!(store.poll(t0 + Duration::from_millis(400)), None);
        assert_eq!(
            store.poll(t0 + Duration::from_millis(600)).map(|s| s.theme),
            Some("ridge".into())
        );
        // Our own save is not reported back.
        store.save("alwaysOnTop", "true").unwrap();
        assert_eq!(store.poll(t0 + Duration::from_millis(900)), None);
        // The file disappearing is a change back to defaults.
        std::fs::remove_file(store.path()).unwrap();
        assert_eq!(
            store.poll(t0 + Duration::from_millis(1200)),
            Some(Settings::default())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
