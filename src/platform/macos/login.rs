//! "Start at login": a launch agent, a file in the user's `LaunchAgents` folder that macOS reads at login. It starts
//! the app in the menu bar. The functions take the folder, so the tests never touch the real one.

use crate::error::{Error, Result};
use crate::platform::unix;
use std::path::{Path, PathBuf};

/// The agent's name, and the file's.
const LABEL: &str = "io.github.insidetheflux.petalstat";

/// The user's folder for launch agents.
pub(super) fn agents_in(home: &Path) -> PathBuf {
    home.join("Library/LaunchAgents")
}

fn file(agents: &Path) -> PathBuf {
    agents.join(format!("{LABEL}.plist"))
}

pub(super) fn enabled(agents: &Path) -> bool {
    file(agents).is_file()
}

/// Makes macOS start `exe` at login.
pub(super) fn enable(agents: &Path, exe: &Path) -> Result<()> {
    unix::write_whole(&file(agents), &agent(exe)?)
}

pub(super) fn disable(agents: &Path) -> Result<()> {
    unix::remove(&file(agents))
}

fn agent(exe: &Path) -> Result<String> {
    let path = exe.to_string_lossy();
    // A downloaded app that was never moved runs from a different made-up place each time.
    if path.contains("/AppTranslocation/") {
        return Err(Error::Sensor(format!(
            "{} has to be moved to the Applications folder first",
            crate::APP_NAME
        )));
    }
    if exe.to_str().is_none() || path.chars().any(char::is_control) {
        return Err(Error::Sensor(format!(
            "{path} cannot be written into a launch agent"
        )));
    }
    let path = path
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{LABEL}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{path}</string>
		<string>--start-minimized</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>LimitLoadToSessionType</key>
	<string>Aqua</string>
	<key>ProcessType</key>
	<string>Interactive</string>
</dict>
</plist>
"#
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_is_written_replaced_and_removed() {
        let dir = std::env::temp_dir().join(format!("petalstat-agents-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!enabled(&dir));
        disable(&dir).unwrap();
        assert!(!dir.exists(), "switching off what is not on creates nothing");
        enable(
            &dir,
            Path::new("/Applications/PetalStat.app/Contents/MacOS/petalstat"),
        )
        .unwrap();
        assert!(enabled(&dir));
        let text = std::fs::read_to_string(file(&dir)).unwrap();
        assert!(text.contains("<string>/Applications/PetalStat.app/Contents/MacOS/petalstat</string>"));
        assert!(text.contains("<string>--start-minimized</string>"));
        enable(&dir, Path::new("/Users/me/PetalStat")).unwrap();
        assert!(
            !std::fs::read_to_string(file(&dir))
                .unwrap()
                .contains("/Applications/")
        );
        disable(&dir).unwrap();
        assert!(!enabled(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_path_is_escaped_or_refused() {
        let text = agent(Path::new("/Users/me/a&b <c>/petalstat")).unwrap();
        assert!(text.contains("<string>/Users/me/a&amp;b &lt;c&gt;/petalstat</string>"));
        assert!(agent(Path::new("/a\nb")).is_err());
        let moved = "/private/var/folders/x/T/AppTranslocation/1-2/d/PetalStat.app/Contents/MacOS/petalstat";
        let message = agent(Path::new(moved)).unwrap_err().to_string();
        assert!(message.contains("Applications folder"), "{message}");
    }
}
