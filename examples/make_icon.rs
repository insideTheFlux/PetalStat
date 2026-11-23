//! Writes `assets/icon.ico` (the program icon of `petalstat.exe`) from the flower the app draws in code.
//! Run it again after changing `src/icon.rs`: `cargo run --example make_icon`.

fn main() {
    let result = petalstat::icon::ico_bytes(&[16, 24, 32, 48, 64, 128, 256])
        .and_then(|bytes| std::fs::write("assets/icon.ico", bytes).map_err(|e| e.to_string()));
    match result {
        Ok(()) => println!("wrote assets/icon.ico"),
        Err(e) => {
            eprintln!("make_icon: {e}");
            std::process::exit(1);
        }
    }
}
