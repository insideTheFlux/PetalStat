//! The `petalstat` executable.
// A windowed program: no console window opens beside it (and closing one can no longer kill it). Started from a
// terminal it prints there instead, see `platform::use_parent_terminal`.
#![windows_subsystem = "windows"]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![deny(clippy::unreachable, clippy::todo, clippy::unimplemented)]

use petalstat::cli::Options;
use petalstat::{host, offscreen, theme};
use std::path::PathBuf;
use std::process::ExitCode;

/// Size of headless snapshots and recordings.
const HEADLESS_SIZE: u32 = 820;

/// Size of snapshots and recordings: 820 x 820, or `CPU_BLOOM_SNAPSHOT_SIZE=<width>x<height>` (for checking big
/// screens, e.g. `3840x2160`). Values outside 64..=8192 are ignored.
fn headless_size() -> (u32, u32) {
    let parse = |s: &str| {
        let (w, h) = s.trim().split_once(['x', 'X'])?;
        let (w, h) = (w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?);
        ((64..=8192).contains(&w) && (64..=8192).contains(&h)).then_some((w, h))
    };
    std::env::var("CPU_BLOOM_SNAPSHOT_SIZE")
        .ok()
        .and_then(|s| parse(&s))
        .unwrap_or((HEADLESS_SIZE, HEADLESS_SIZE))
}

fn env_path(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn main() -> ExitCode {
    petalstat::platform::use_parent_terminal();
    petalstat::timing::mark("process start");
    let options = Options::parse(std::env::args().skip(1));
    if options.list_themes {
        for (id, name) in theme::list() {
            println!("{id}\t{name}");
        }
        return ExitCode::SUCCESS;
    }
    let theme_id = options.theme.as_deref().unwrap_or(theme::DEFAULT_THEME);
    let headless = headless_size();
    let result = if let Some(png) = env_path("CPU_BLOOM_SNAPSHOT") {
        offscreen::snapshot(
            &png,
            headless.0,
            headless.1,
            theme_id,
            // `CPU_BLOOM_SNAPSHOT_SECONDS` lengthens the warm-up (for memory measurements).
            std::env::var("CPU_BLOOM_SNAPSHOT_SECONDS")
                .ok()
                .and_then(|s| s.trim().parse::<f64>().ok())
                .filter(|s| s.is_finite() && *s > 0.0 && *s <= 600.0)
                .map_or(offscreen::SNAPSHOT_WARMUP, std::time::Duration::from_secs_f64),
        )
        .map(|(fps, adapter)| {
            println!(
                "snapshot {}  theme {theme_id}  fps {fps:.1}  adapter {adapter}",
                png.display()
            );
        })
    } else if let Some(dir) = env_path("CPU_BLOOM_RECORD") {
        offscreen::record(&dir, headless.0, headless.1, theme_id).map(|files| {
            println!("recorded {} frames into {}", files.len(), dir.display());
        })
    } else {
        host::run(&options)
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("petalstat: {e}");
            ExitCode::FAILURE
        }
    }
}
