//! "Start at login": a file in the user's `autostart` folder, which every desktop reads. It starts the app in the
//! tray. The functions take the folder, so the tests never touch the real one.

use crate::error::{Error, Result};
use crate::platform::unix;
use std::path::Path;

const FILE: &str = "petalstat.desktop";

/// Whether the desktop will start the app. The desktops' own settings switch an entry off with a line in it instead of
/// removing it.
pub(super) fn enabled(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join(FILE)).is_ok_and(|entry| {
        !entry
            .lines()
            .filter_map(|line| line.split_once('='))
            .any(|(key, value)| {
                matches!(
                    (key.trim(), value.trim()),
                    ("Hidden", "true") | ("X-GNOME-Autostart-enabled", "false")
                )
            })
    })
}

/// Makes the desktop start `exe` at login, or no longer start anything of ours when `exe` is `None`.
pub(super) fn set(dir: &Path, exe: Option<&Path>) -> Result<()> {
    let path = dir.join(FILE);
    match exe {
        Some(exe) => unix::write_whole(&path, &entry(exe)?),
        None => unix::remove(&path),
    }
}

fn entry(exe: &Path) -> Result<String> {
    Ok(format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={name}\n\
         Comment=Live system monitor that draws your CPU as a flower\n\
         Exec={exe} --start-minimized\n\
         Icon=petalstat\n\
         Terminal=false\n\
         X-GNOME-Autostart-enabled=true\n",
        name = crate::APP_NAME,
        exe = quoted(exe)?,
    ))
}

/// A program's path as the `Exec` line wants it: in quotes, with `"`, `` ` ``, `$` and `\` escaped by a backslash, all
/// backslashes doubled once more as in any value of such a file, and `%` doubled, which would start a field code.
fn quoted(exe: &Path) -> Result<String> {
    let path = exe
        .to_str()
        .filter(|path| !path.chars().any(char::is_control))
        .ok_or_else(|| {
            Error::Sensor(format!(
                "{} cannot be written into a desktop entry",
                exe.display()
            ))
        })?;
    let mut text = String::from("\"");
    for c in path.chars() {
        match c {
            '\\' => text.push_str(r"\\\\"),
            '"' | '`' | '$' => {
                text.push_str(r"\\");
                text.push(c);
            }
            '%' => text.push_str("%%"),
            other => text.push(other),
        }
    }
    text.push('"');
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::super::tests::Tree;
    use super::*;

    #[test]
    fn an_entry_is_written_replaced_and_removed() {
        let tree = Tree::new("autostart");
        let dir = tree.path().join("autostart");
        assert!(!enabled(&dir));
        set(&dir, None).unwrap();
        assert!(!dir.exists(), "switching off what is not on creates nothing");
        set(&dir, Some(Path::new("/opt/petalstat/petalstat"))).unwrap();
        assert!(enabled(&dir));
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(text.starts_with("[Desktop Entry]\nType=Application\nName=PetalStat\n"));
        assert!(text.contains("\nExec=\"/opt/petalstat/petalstat\" --start-minimized\n"));
        set(&dir, Some(Path::new("/home/me/bin/petalstat"))).unwrap();
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(text.contains("/home/me/bin/petalstat") && !text.contains("/opt"));
        set(&dir, None).unwrap();
        assert!(!enabled(&dir));
    }

    #[test]
    fn an_entry_the_desktop_switched_off_is_off() {
        let tree = Tree::new("switched-off");
        set(tree.path(), Some(Path::new("/x"))).unwrap();
        let on = std::fs::read_to_string(tree.path().join(FILE)).unwrap();
        for off in [
            on.replace("Autostart-enabled=true", "Autostart-enabled=false"),
            format!("{on}Hidden=true\n"),
        ] {
            tree.file(FILE, &off);
            assert!(!enabled(tree.path()), "{off}");
        }
        // Switching it on writes it anew.
        set(tree.path(), Some(Path::new("/x"))).unwrap();
        assert!(enabled(tree.path()));
    }

    #[test]
    fn special_characters_in_the_path_are_escaped() {
        let line = |path: &str| quoted(Path::new(path)).unwrap();
        assert_eq!(
            line("/home/Zoë/my apps/petalstat"),
            "\"/home/Zoë/my apps/petalstat\""
        );
        assert_eq!(line("/a$b"), r#""/a\\$b""#);
        assert_eq!(line(r#"/a"b`c"#), r#""/a\\"b\\`c""#);
        assert_eq!(line(r"/a\b"), r#""/a\\\\b""#);
        assert_eq!(line("/100%"), "\"/100%%\"");
        assert!(quoted(Path::new("/a\nExec=evil")).is_err());
    }
}
