//! The HUD's text and layout, ported from `drawHud()` in `cpu_bloom.pde`. Pure: no GPU, no fonts.
//! A missing sensor reads "n/a" (the original hides the GPU line instead; here missing is always shown as missing).

use crate::color::hsba;
use crate::snapshot::Snapshot;
use crate::topology::Topology;

/// Shown for a value that has no reading.
pub const NOT_AVAILABLE: &str = "n/a";
/// Keys the app handles itself.
pub const KEY_HELP: &str = "H hud    P pause    N theme    A on top    S screenshot";

/// What the HUD needs to know.
#[derive(Debug, Clone, Copy)]
pub struct Input<'a> {
    /// Machine layout.
    pub topology: &'a Topology,
    /// Latest readings.
    pub snapshot: &'a Snapshot,
    /// Active theme's label.
    pub theme_name: &'a str,
    /// Active theme's legend, may be empty.
    pub legend: &'a str,
    /// Active theme's extra keys, may be empty.
    pub theme_keys: &'a str,
    /// Frames per second, `NaN` when not measured yet.
    pub fps: f32,
    /// Animation paused.
    pub paused: bool,
    /// Window stays above others.
    pub always_on_top: bool,
}

/// One coloured line of text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// The text.
    pub text: String,
    /// RGBA.
    pub color: [u8; 4],
}

/// The HUD's content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hud {
    /// Heading.
    pub title: Line,
    /// Lines under the heading, top to bottom.
    pub lines: Vec<Line>,
    /// Key help along the bottom edge.
    pub help: Line,
}

fn line(text: String, color: [u8; 4]) -> Line {
    Line { text, color }
}

/// The CPU line (mean load over all threads, and the temperature) and the fans line. Not in the original, so only in
/// builds with the `sensors` feature (added at the user's request); the public build shows the original's lines.
#[cfg(feature = "sensors")]
fn cpu_lines(s: &Snapshot) -> Vec<Line> {
    let mut cpu = match s.mean_usage() {
        Some(mean) => format!("CPU   {:.0}%", mean * 100.0),
        None => format!("CPU   {NOT_AVAILABLE}"),
    };
    // Temperature and fans need a hardware source (HWiNFO, or PawnIO in builds with it); without one they are left
    // off rather than shown as n/a on every machine that lacks it.
    if s.temp_c.is_finite() {
        cpu.push_str(&format!(" · {:.0}°C", s.temp_c));
    }
    let mut lines = vec![line(cpu, hsba(190.0, 25.0, 100.0, 95.0))];
    if !s.cpu_fans.is_empty() {
        let fans: Vec<String> = s
            .cpu_fans
            .iter()
            .map(|(label, rpm)| format!("{label} {rpm:.0}"))
            .collect();
        lines.push(line(
            format!("Fans   {} RPM", fans.join(" · ")),
            hsba(190.0, 15.0, 90.0, 85.0),
        ));
    }
    lines
}

/// Builds the HUD text.
pub fn build(input: &Input) -> Hud {
    let s = input.snapshot;
    let t = input.topology;
    let mut machine = format!("{} threads · {} cores", t.cpu_count, t.core_count);
    // As in the original, the load average is there on every system that keeps one (not on Windows).
    if let Some([one, five, fifteen]) = s.load_avg {
        machine.push_str(&format!(" · load {one:.2} {five:.2} {fifteen:.2}"));
    }
    let mut lines = vec![
        line(t.cpu_model.clone(), hsba(0.0, 0.0, 100.0, 92.0)),
        line(machine, hsba(0.0, 0.0, 100.0, 80.0)),
    ];
    #[cfg(feature = "sensors")]
    lines.extend(cpu_lines(s));
    let ram = if s.mem_used_gib.is_finite() && s.mem_total_gib.is_finite() {
        format!("RAM   {:.1} / {:.1} GiB", s.mem_used_gib, s.mem_total_gib)
    } else {
        format!("RAM   {NOT_AVAILABLE}")
    };
    lines.push(line(ram, hsba(210.0, 25.0, 100.0, 95.0)));

    let mut gpu = if s.gpu_util.is_finite() {
        format!("{}   {:.0}%", s.gpu_label, s.gpu_util * 100.0)
    } else {
        format!("{}   {NOT_AVAILABLE}", s.gpu_label)
    };
    if s.gpu_temp_c.is_finite() {
        gpu.push_str(&format!(" · {:.0}°C", s.gpu_temp_c));
    }
    if s.gpu_mem_used_gib.is_finite() && s.gpu_mem_total_gib.is_finite() {
        gpu.push_str(&format!(
            " · {:.1} / {:.1} GiB",
            s.gpu_mem_used_gib, s.gpu_mem_total_gib
        ));
    }
    lines.push(line(gpu, hsba(95.0, 60.0, 95.0, 95.0)));

    let mut status = input.theme_name.to_string();
    if !input.legend.is_empty() {
        status.push_str(&format!(" · {}", input.legend));
    }
    if input.fps.is_finite() {
        status.push_str(&format!(" · {:.0} fps", input.fps));
    } else {
        status.push_str(&format!(" · {NOT_AVAILABLE} fps"));
    }
    if input.paused {
        status.push_str(" · paused");
    }
    if input.always_on_top {
        status.push_str(" · on top");
    }
    lines.push(line(status, hsba(0.0, 0.0, 100.0, 60.0)));

    let mut help = KEY_HELP.to_string();
    if !input.theme_keys.is_empty() {
        help.push_str(&format!("    {}", input.theme_keys));
    }
    Hud {
        title: line(crate::APP_NAME.to_string(), hsba(0.0, 0.0, 100.0, 100.0)),
        lines,
        help: line(help, hsba(0.0, 0.0, 100.0, 60.0)),
    }
}

/// Pixel positions, all scaled by `k = max(1, min(w, h) / 820)` so the HUD stays readable on large screens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    /// Scale factor.
    pub k: f32,
    /// Left edge of the text.
    pub x: f32,
    /// Top of the heading.
    pub y: f32,
    /// Distance between lines.
    pub line_height: f32,
    /// Padding of the panel around the text.
    pub pad: f32,
    /// Font size of the heading.
    pub title_px: f32,
    /// Font size of the lines.
    pub line_px: f32,
    /// Font size of the key help.
    pub help_px: f32,
    /// Top of the first line.
    pub lines_top: f32,
    /// Bottom edge of the key help text.
    pub help_bottom: f32,
    /// Corner radius of the panel.
    pub radius: f32,
}

/// Colour of the panel behind the text: HSB (232, 50, 5) at 72 % opacity.
pub fn panel_color() -> [u8; 4] {
    hsba(232.0, 50.0, 5.0, 72.0)
}

impl Layout {
    /// Layout for a window of `width` x `height` pixels.
    pub fn new(width: u32, height: u32) -> Self {
        let k = (width.min(height) as f32 / 820.0).max(1.0);
        let y = 22.0 * k;
        Self {
            k,
            x: 24.0 * k,
            y,
            line_height: 25.0 * k,
            pad: 16.0 * k,
            title_px: (21.0 * k).round().max(6.0),
            line_px: (17.0 * k).round().max(6.0),
            help_px: (16.0 * k).round().max(6.0),
            lines_top: y + 34.0 * k,
            help_bottom: height as f32 - 20.0 * k,
            radius: 12.0 * k,
        }
    }

    /// The panel as `[x, y, width, height]` for text `text_width` pixels wide and `line_count` lines.
    pub fn panel(&self, text_width: f32, line_count: usize) -> [f32; 4] {
        [
            self.x - self.pad,
            self.y - self.pad,
            text_width + 2.0 * self.pad,
            34.0 * self.k + line_count as f32 * self.line_height + self.pad * 1.4,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn topology() -> Topology {
        let cores: Vec<_> = (0..4)
            .map(|i| crate::topology::CoreId {
                package: 0,
                core: i / 2,
            })
            .collect();
        Topology::from_cores(&cores, "Test CPU 9000")
    }

    fn input<'a>(t: &'a Topology, s: &'a Snapshot) -> Input<'a> {
        Input {
            topology: t,
            snapshot: s,
            theme_name: "Bloom",
            legend: "",
            theme_keys: "",
            fps: 59.6,
            paused: false,
            always_on_top: false,
        }
    }

    fn texts(h: &Hud) -> Vec<&str> {
        h.lines.iter().map(|l| l.text.as_str()).collect()
    }

    #[test]
    fn full_readings_match_the_originals_format() {
        let t = topology();
        let mut s = Snapshot::empty(4);
        s.usage = vec![0.5, 0.25, f32::NAN, 0.375];
        s.mem_used_gib = 9.24;
        s.mem_total_gib = 63.9;
        s.gpu_util = 0.426;
        s.gpu_label = "GPU (busiest engine)".into();
        let h = build(&input(&t, &s));
        assert_eq!(h.title.text, "PetalStat");
        let mut expected = vec!["Test CPU 9000", "4 threads · 2 cores"];
        if cfg!(feature = "sensors") {
            expected.push("CPU   38%");
        }
        expected.extend([
            "RAM   9.2 / 63.9 GiB",
            "GPU (busiest engine)   43%",
            "Bloom · 60 fps",
        ]);
        assert_eq!(texts(&h), expected);
        assert_eq!(h.help.text, KEY_HELP);
    }

    /// The line that starts with `prefix`.
    fn line_starting<'h>(h: &'h Hud, prefix: &str) -> Option<&'h str> {
        texts(h).into_iter().find(|t| t.starts_with(prefix))
    }

    #[test]
    fn missing_sensors_read_not_available_never_zero() {
        let t = topology();
        let s = Snapshot::empty(4);
        let mut i = input(&t, &s);
        i.fps = f32::NAN;
        let h = build(&i);
        let cpu = cfg!(feature = "sensors").then_some("CPU   n/a");
        assert_eq!(line_starting(&h, "CPU "), cpu);
        assert_eq!(line_starting(&h, "RAM"), Some("RAM   n/a"));
        assert_eq!(line_starting(&h, "GPU"), Some("GPU   n/a"));
        assert_eq!(texts(&h).last().copied(), Some("Bloom · n/a fps"));
    }

    #[test]
    fn status_flags_legend_and_theme_keys() {
        let t = topology();
        let s = Snapshot::empty(4);
        let mut i = input(&t, &s);
        i.legend = "arcs pair threads";
        i.theme_keys = "G glow";
        i.paused = true;
        i.always_on_top = true;
        let h = build(&i);
        assert_eq!(
            texts(&h).last().copied(),
            Some("Bloom · arcs pair threads · 60 fps · paused · on top")
        );
        assert!(h.help.text.ends_with("    G glow"));
    }

    #[test]
    fn optional_gpu_details_are_appended() {
        let t = topology();
        let mut s = Snapshot::empty(4);
        s.gpu_util = 0.5;
        s.gpu_temp_c = 61.4;
        s.gpu_mem_used_gib = 2.0;
        s.gpu_mem_total_gib = 8.0;
        let h = build(&input(&t, &s));
        assert_eq!(line_starting(&h, "GPU"), Some("GPU   50% · 61°C · 2.0 / 8.0 GiB"));
    }

    #[test]
    fn the_load_average_follows_the_core_count_where_there_is_one() {
        let t = topology();
        let mut s = Snapshot::empty(4);
        assert_eq!(texts(&build(&input(&t, &s)))[1], "4 threads · 2 cores");
        // Two decimals, as `/proc/loadavg` and the original print it.
        s.load_avg = Some([1.5, 0.734, 12.0]);
        assert_eq!(
            texts(&build(&input(&t, &s)))[1],
            "4 threads · 2 cores · load 1.50 0.73 12.00"
        );
    }

    #[test]
    fn layout_scales_with_the_smaller_side_but_never_below_one() {
        let small = Layout::new(400, 300);
        assert_eq!(small.k, 1.0);
        assert_eq!((small.x, small.y, small.line_px), (24.0, 22.0, 17.0));
        let big = Layout::new(3840, 1640);
        assert_eq!(big.k, 2.0);
        assert_eq!((big.x, big.title_px, big.help_bottom), (48.0, 42.0, 1600.0));
        assert_eq!(small.panel(100.0, 5), [8.0, 6.0, 132.0, 34.0 + 125.0 + 22.4]);
    }
}

#[cfg(test)]
mod sensor_tests {
    use super::*;
    use crate::topology::CoreId;

    fn build_for(t: &Topology, s: &Snapshot) -> Hud {
        build(&Input {
            topology: t,
            snapshot: s,
            theme_name: "Bloom",
            legend: "",
            theme_keys: "",
            fps: 60.0,
            paused: false,
            always_on_top: false,
        })
    }

    #[test]
    #[cfg(feature = "sensors")]
    fn temperature_and_fans_appear_only_when_reported() {
        let t = Topology::from_cores(&[CoreId { package: 0, core: 0 }], "X");
        let mut s = Snapshot::empty(1);
        s.usage = vec![0.07];
        let plain = build_for(&t, &s);
        assert_eq!(plain.lines[2].text, "CPU   7%");
        assert_eq!(plain.lines.len(), 6);
        s.temp_c = 30.4;
        s.cpu_fans = vec![("CPU".into(), 2928.0), ("CPU OPT".into(), 2191.0)];
        let full = build_for(&t, &s);
        assert_eq!(full.lines[2].text, "CPU   7% · 30°C");
        assert_eq!(full.lines[3].text, "Fans   CPU 2928 · CPU OPT 2191 RPM");
        assert_eq!(full.lines.len(), 7);
    }

    #[test]
    #[cfg(not(feature = "sensors"))]
    fn the_public_build_shows_the_originals_lines_whatever_is_reported() {
        let t = Topology::from_cores(&[CoreId { package: 0, core: 0 }], "X");
        let mut s = Snapshot::empty(1);
        s.usage = vec![0.07];
        s.temp_c = 30.4;
        s.cpu_fans = vec![("CPU".into(), 2928.0)];
        s.gpu_util = 0.14;
        s.gpu_temp_c = 46.2;
        let h = build_for(&t, &s);
        let texts: Vec<&str> = h.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts.len(), 5, "{texts:?}");
        assert!(
            !texts
                .iter()
                .any(|l| l.starts_with("CPU ") || l.starts_with("Fans"))
        );
        assert!(
            texts[3].ends_with("14% · 46°C"),
            "the GPU temperature stays: {texts:?}"
        );
    }
}
