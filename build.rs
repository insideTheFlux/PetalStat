//! Gives `petalstat.exe` its icon in Explorer and the taskbar by embedding `assets/icon.ico` (made by
//! `cargo run --example make_icon`), and its name: Task Manager shows the file description as the process name.
//! If the Windows resource compiler is missing the build still succeeds, only without the icon and name.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/icon.ico");
        // The package description is a sentence; Task Manager would show all of it as the process name.
        resource.set("FileDescription", "PetalStat");
        resource.set("ProductName", "PetalStat");
        if let Err(e) = resource.compile() {
            println!("cargo:warning=could not embed the program icon: {e}");
        }
    }
}
