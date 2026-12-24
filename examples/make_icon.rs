//! Writes the program's icon files from the flower the app draws in code (`src/icon.rs`).
//!
//! - `cargo run --example make_icon` writes `assets/icon.ico`, the icon of `petalstat.exe`. Run it again after changing
//!   the drawing.
//! - `cargo run --example make_icon -- <folder>` writes there what `scripts/release.sh` packs for the other systems:
//!   `PetalStat.icns` for macOS and `hicolor/<size>x<size>/apps/petalstat.png` for the Linux desktops.

use petalstat::icon::{icns_bytes, ico_bytes, png_bytes};
use std::path::Path;

/// The sizes the Linux desktops look for: menus, panels, docks and software centres.
const LINUX_SIZES: [u32; 9] = [16, 22, 24, 32, 48, 64, 128, 256, 512];

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(failed)?;
    }
    std::fs::write(path, bytes).map_err(failed)?;
    println!("wrote {}", path.display());
    Ok(())
}

fn run() -> Result<(), String> {
    let Some(folder) = std::env::args_os().nth(1) else {
        return write(
            Path::new("assets/icon.ico"),
            &ico_bytes(&[16, 24, 32, 48, 64, 128, 256])?,
        );
    };
    let folder = Path::new(&folder);
    write(&folder.join("PetalStat.icns"), &icns_bytes()?)?;
    for size in LINUX_SIZES {
        let file = format!("hicolor/{size}x{size}/apps/petalstat.png");
        write(&folder.join(file), &png_bytes(size)?)?;
    }
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("make_icon: {e}");
        std::process::exit(1);
    }
}
