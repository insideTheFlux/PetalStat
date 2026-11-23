//! Memory check for the text path: shapes many distinct HUD-like lines (as a HUD with changing numbers does over
//! hours) and prints the process's memory every few thousand lines. A steady curve is good; a climbing one is a
//! leak. `cargo run --release --example text_churn`.

use petalstat::canvas::TextMeasure;
use petalstat::text::Fonts;
use sysinfo::{Pid, ProcessesToUpdate, System};

fn main() {
    let mut fonts = Fonts::embedded_only();
    let pid = Pid::from_u32(std::process::id());
    let Ok(mut system) = System::new() else {
        eprintln!("text_churn: cannot read process memory");
        return;
    };
    let mut megabytes = || {
        system.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
        system
            .process(pid)
            .map_or(f64::NAN, |p| p.memory() as f64 / 1_048_576.0)
    };
    println!("start: {:.1} MB", megabytes());
    for i in 0..60_000u32 {
        // A line nobody has shaped before, like "Fans CPU 2928 · CPU OPT 2191 RPM" with other numbers.
        let text = format!("Fans   CPU {} · CPU OPT {} RPM", 2000 + i % 977, 1500 + i / 977);
        fonts.measure(&text, 17);
        // One frame passes every few lines, as lines come and go on screen.
        if i % 8 == 0 {
            fonts.end_frame();
        }
        if i % 10_000 == 9_999 {
            println!("{:>6} distinct lines: {:.1} MB", i + 1, megabytes());
        }
    }
}
