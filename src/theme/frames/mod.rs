//! Themes played from pre-rendered frames (Lotus), ported from `reference/FrameSequenceTheme.pde`.
//! Frames live in `data/<folder>/{dim,bright}/<folder>_NNN.jpg`.

mod decoder;
mod sequence;

pub use sequence::{FrameSequenceTheme, LOTUS, PLUMERIA, Spec};
use std::path::{Path, PathBuf};

/// Light level folders, dim first.
const LEVELS: [&str; 2] = ["dim", "bright"];

/// How many folders above the executable are searched for `data/`: enough for `target\release\petalstat.exe`
/// in a source checkout to find the checkout's `data/`.
const PARENT_LEVELS: usize = 4;

/// Where an installed copy keeps the data, seen from the folder above the program's: `/usr/bin/petalstat` has it in
/// `/usr/share/petalstat`, and `PetalStat.app/Contents/MacOS/petalstat` in `Contents/Resources`. On Windows it is
/// always next to the program.
const INSTALLED: Option<&str> = if cfg!(windows) {
    None
} else if cfg!(target_os = "macos") {
    Some("Resources/data")
} else {
    Some("share/petalstat/data")
};

/// Folders that may hold `data/`, in the order they are tried: `CPU_BLOOM_DATA` when set, next to the
/// executable, where an installed copy has it, in the folders above it (a development build), then the working
/// directory. Starting the app from another folder (a tray click, a second launch, the start at login) therefore
/// still finds the frames.
pub fn data_roots() -> Vec<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    roots_from(
        std::env::var_os("CPU_BLOOM_DATA").map(PathBuf::from),
        exe_dir.as_deref(),
        std::env::current_dir().ok().as_deref(),
    )
}

/// The search list for the given environment value, executable folder and working directory.
fn roots_from(env: Option<PathBuf>, exe_dir: Option<&Path>, cwd: Option<&Path>) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut add = |dir: PathBuf| {
        if !roots.contains(&dir) {
            roots.push(dir);
        }
    };
    if let Some(dir) = env.filter(|d| !d.as_os_str().is_empty()) {
        add(dir);
    }
    if let Some(exe_dir) = exe_dir {
        add(exe_dir.join("data"));
        if let (Some(above), Some(installed)) = (exe_dir.parent(), INSTALLED) {
            add(above.join(installed));
        }
        for folder in exe_dir.ancestors().take(PARENT_LEVELS + 1) {
            add(folder.join("data"));
        }
    }
    if let Some(cwd) = cwd {
        add(cwd.join("data"));
    }
    roots
}

/// True for `<folder>_<digits>.jpg`.
fn is_frame_name(name: &str, folder: &str) -> bool {
    name.strip_prefix(folder)
        .and_then(|rest| rest.strip_prefix('_'))
        .and_then(|rest| rest.strip_suffix(".jpg"))
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// The frames of one light level in `root/<folder>/<level>`, sorted by name. Empty when the folder is missing.
fn frames_in(root: &Path, folder: &str, level: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root.join(folder).join(level)) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_str().is_some_and(|n| is_frame_name(n, folder)))
        .map(|e| e.path())
        .collect();
    files.sort();
    files
}

/// The frames of `folder` as `[dim, bright]`, from the first root that has any.
pub(crate) fn find_frames(roots: &[PathBuf], folder: &str) -> [Vec<PathBuf>; 2] {
    for root in roots {
        let found = LEVELS.map(|level| frames_in(root, folder, level));
        if found.iter().any(|f| !f.is_empty()) {
            return found;
        }
    }
    [Vec::new(), Vec::new()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_names_follow_the_originals_pattern() {
        assert!(is_frame_name("lotus_000.jpg", "lotus"));
        assert!(is_frame_name("lotus_7.jpg", "lotus"));
        assert!(!is_frame_name("lotus_.jpg", "lotus"));
        assert!(!is_frame_name("lotus_01a.jpg", "lotus"));
        assert!(!is_frame_name("lotus_001.png", "lotus"));
        assert!(!is_frame_name("tulip_001.jpg", "lotus"));
        assert!(!is_frame_name("lotus-001.jpg", "lotus"));
    }

    #[test]
    fn frames_are_found_sorted_in_the_first_root_that_has_them() {
        let base = std::env::temp_dir().join(format!("petalstat-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (empty, full) = (base.join("a"), base.join("b"));
        let dim = full.join("lotus").join("dim");
        std::fs::create_dir_all(&dim).unwrap();
        std::fs::create_dir_all(empty.join("lotus")).unwrap();
        for name in ["lotus_002.jpg", "lotus_000.jpg", "lotus_001.jpg", "notes.txt"] {
            std::fs::write(dim.join(name), b"x").unwrap();
        }
        let [d, b] = find_frames(&[empty, full], "lotus");
        let names: Vec<_> = d.iter().filter_map(|p| p.file_name()?.to_str()).collect();
        assert_eq!(names, vec!["lotus_000.jpg", "lotus_001.jpg", "lotus_002.jpg"]);
        assert!(b.is_empty());
        assert!(
            find_frames(&[base.join("none")], "lotus")
                .iter()
                .all(Vec::is_empty)
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(not(windows))]
    #[test]
    fn the_search_list_covers_the_environment_the_exe_its_parents_and_the_working_directory() {
        let exe = Path::new("/src/petalstat/target/release");
        let installed = Path::new("/src/petalstat/target").join(INSTALLED.unwrap());
        let roots = roots_from(
            Some("/mnt/frames".into()),
            Some(exe),
            Some(Path::new("/elsewhere")),
        );
        assert_eq!(
            roots,
            [
                Path::new("/mnt/frames"),
                Path::new("/src/petalstat/target/release/data"),
                &installed,
                Path::new("/src/petalstat/target/data"),
                Path::new("/src/petalstat/data"),
                Path::new("/src/data"),
                Path::new("/data"),
                Path::new("/elsewhere/data"),
            ]
        );
        // An empty variable is ignored, and a working directory that is already listed is not repeated.
        let again = roots_from(Some("".into()), Some(exe), Some(Path::new("/src/petalstat")));
        assert_eq!(again.len(), roots.len() - 2);
        assert!(roots_from(None, None, None).is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_installed_copy_finds_its_data() {
        let roots = roots_from(None, Some(Path::new("/usr/bin")), None);
        assert!(roots.contains(&PathBuf::from("/usr/share/petalstat/data")));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_app_bundle_finds_its_data() {
        let app = Path::new("/Applications/PetalStat.app/Contents");
        let roots = roots_from(None, Some(&app.join("MacOS")), None);
        assert!(roots.contains(&app.join("Resources/data")));
    }

    #[cfg(windows)]
    #[test]
    fn the_search_list_covers_the_environment_the_exe_its_parents_and_the_working_directory() {
        let exe = Path::new("C:\\src\\cpu-bloom-rs\\target\\release");
        let roots = roots_from(
            Some("D:\\frames".into()),
            Some(exe),
            Some(Path::new("C:\\elsewhere")),
        );
        let names: Vec<String> = roots.iter().map(|p| p.display().to_string()).collect();
        assert_eq!(
            names,
            vec![
                "D:\\frames",
                "C:\\src\\cpu-bloom-rs\\target\\release\\data",
                "C:\\src\\cpu-bloom-rs\\target\\data",
                "C:\\src\\cpu-bloom-rs\\data",
                "C:\\src\\data",
                "C:\\data",
                "C:\\elsewhere\\data",
            ]
        );
        // An empty variable is ignored, and a working directory that is already listed is not repeated.
        let again = roots_from(
            Some("".into()),
            Some(exe),
            Some(Path::new("C:\\src\\cpu-bloom-rs")),
        );
        assert_eq!(
            again.iter().filter(|p| p.ends_with("cpu-bloom-rs\\data")).count(),
            1
        );
        assert!(roots_from(None, None, None).is_empty());
    }

    #[test]
    fn data_roots_include_the_working_directory() {
        let roots = data_roots();
        let cwd = std::env::current_dir().unwrap().join("data");
        assert!(roots.contains(&cwd));
    }
}
