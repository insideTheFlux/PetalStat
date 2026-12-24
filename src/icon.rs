//! The app's icon, drawn in code: twelve bars of different length around a white centre on a dark disc, like
//! twelve CPU threads. Used for the tray, the window, the taskbar and the exe. Pure pixel maths, anti-aliased by
//! sampling each pixel 4 x 4 times, so it can be drawn crisply at any size from 16 px up.

use std::f32::consts::TAU;

/// Bars around the centre.
/// Radius of the dark disc, where the icon ends.
const DISC: f32 = 0.47;
const BARS: usize = 12;
/// Where the bars start, as a distance from the middle (the icon is 1.0 wide).
const INNER: f32 = 0.17;
/// Length of each bar, clockwise from the top.
const BAR_LENGTHS: [f32; BARS] = [
    0.16, 0.26, 0.2, 0.3, 0.14, 0.24, 0.32, 0.18, 0.28, 0.22, 0.12, 0.27,
];
/// Samples per pixel along each axis.
const SAMPLES: u32 = 4;

/// HSB (hue in degrees, saturation and brightness `0..=1`) to RGB `0..=1`.
fn hsb(h: f32, s: f32, b: f32) -> [f32; 3] {
    let c = crate::color::hsb_to_rgb(f64::from(h), f64::from(s), f64::from(b));
    [c[0] as f32, c[1] as f32, c[2] as f32]
}

/// One shape of the icon in unit coordinates (the icon spans `0..1` on both axes).
struct Shape {
    centre: [f32; 2],
    /// Half sizes along the shape's own axis (pointing away from the middle) and across it.
    along: f32,
    across: f32,
    /// The direction the shape points in, radians.
    angle: f32,
    colour: [f32; 3],
}

impl Shape {
    fn covers(&self, x: f32, y: f32) -> bool {
        let (dx, dy) = (x - self.centre[0], y - self.centre[1]);
        let (sin, cos) = self.angle.sin_cos();
        let (u, v) = (dx * cos + dy * sin, -dx * sin + dy * cos);
        (u / self.along).powi(2) + (v / self.across).powi(2) <= 1.0
    }
}

/// The shapes from back to front: the dark disc, twelve bars (one per CPU thread, each its own length and colour,
/// teal through violet and magenta to amber like the Bloom theme), and the white centre.
fn shapes() -> Vec<Shape> {
    let mid = [0.5, 0.5];
    let mut shapes = Vec::with_capacity(BARS + 2);
    shapes.push(Shape {
        centre: mid,
        along: DISC,
        across: DISC,
        angle: 0.0,
        colour: hsb(232.0, 0.5, 0.14),
    });
    for (i, length) in BAR_LENGTHS.iter().enumerate() {
        let angle = i as f32 * TAU / BARS as f32 - std::f32::consts::FRAC_PI_2;
        let reach = INNER + length / 2.0;
        shapes.push(Shape {
            centre: [mid[0] + angle.cos() * reach, mid[1] + angle.sin() * reach],
            // A little longer than the bar so both ends are rounded off by the ellipse.
            along: length / 2.0 + 0.012,
            across: 0.035,
            angle,
            colour: hsb(170.0 + 200.0 * i as f32 / (BARS - 1) as f32, 0.7, 1.0),
        });
    }
    shapes.push(Shape {
        centre: mid,
        along: 0.07,
        across: 0.07,
        angle: 0.0,
        colour: [1.0, 1.0, 1.0],
    });
    shapes
}

/// The icon as `size` x `size` straight-alpha RGBA bytes.
pub fn flower_rgba(size: u32) -> Vec<u8> {
    let shapes = shapes();
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (mut sum, mut covered) = ([0.0f32; 3], 0u32);
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let px = (x as f32 + (sx as f32 + 0.5) / SAMPLES as f32) / size as f32;
                    let py = (y as f32 + (sy as f32 + 0.5) / SAMPLES as f32) / size as f32;
                    // Nothing is drawn outside the disc, even where a long bar would reach past it.
                    if (px - 0.5).hypot(py - 0.5) > DISC {
                        continue;
                    }
                    // The frontmost shape covering this sample decides its colour.
                    if let Some(shape) = shapes.iter().rev().find(|s| s.covers(px, py)) {
                        covered += 1;
                        for (total, c) in sum.iter_mut().zip(shape.colour) {
                            *total += c;
                        }
                    }
                }
            }
            if covered == 0 {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                let n = covered as f32;
                let to8 = |v: f32| (v / n * 255.0).round().clamp(0.0, 255.0) as u8;
                let alpha = (covered * 255 / (SAMPLES * SAMPLES)) as u8;
                rgba.extend_from_slice(&[to8(sum[0]), to8(sum[1]), to8(sum[2]), alpha]);
            }
        }
    }
    rgba
}

/// The icon as a winit window icon (title bar and Alt+Tab), or `None` if it cannot be made.
pub fn window_icon(size: u32) -> Option<winit::window::Icon> {
    winit::window::Icon::from_rgba(flower_rgba(size), size, size).ok()
}

/// Side of the window's large icon (taskbar and Alt+Tab) for a screen whose Windows scaling is `scale` (1.0 = 100 %):
/// Windows' large icon is 32 px at 100 % and grows with the scaling. The taskbar only shrinks it then; a 32 px icon
/// enlarged to the 48 px taskbar of a 200 % screen looks soft.
pub fn large_icon_size(scale: f64) -> u32 {
    let scale = if scale.is_finite() {
        scale.clamp(1.0, 8.0)
    } else {
        1.0
    };
    (32.0 * scale).round() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(icon: &[u8], size: usize, x: usize, y: usize) -> [u8; 4] {
        let at = (y * size + x) * 4;
        [icon[at], icon[at + 1], icon[at + 2], icon[at + 3]]
    }

    #[test]
    fn the_icon_is_a_dark_disc_with_a_white_centre_and_transparent_corners() {
        for size in [16usize, 32, 48, 64, 256] {
            let icon = flower_rgba(size as u32);
            assert_eq!(icon.len(), size * size * 4);
            let mid = size / 2;
            let centre = px(&icon, size, mid, mid);
            assert!(
                centre[3] == 255 && centre[..3].iter().all(|c| *c > 225),
                "{size}: {centre:?}"
            );
            assert_eq!(px(&icon, size, 0, 0)[3], 0, "{size}");
            assert_eq!(px(&icon, size, size - 1, size - 1)[3], 0, "{size}");
            // The dark disc fills most of the square (a disc of radius 0.47 is 69 % of it).
            let drawn = icon.chunks(4).filter(|p| p[3] > 127).count();
            assert!(
                (60..=75).contains(&(drawn * 100 / (size * size))),
                "{size}: {drawn} px drawn"
            );
            // The disc itself is a dark blue-violet.
            // Between two bars, near the edge: just the dark disc.
            let angle = -std::f32::consts::FRAC_PI_2 + 15.0_f32.to_radians();
            let (x, y) = (0.5 + angle.cos() * 0.44, 0.5 + angle.sin() * 0.44);
            let rim = px(
                &icon,
                size,
                (x * size as f32) as usize,
                (y * size as f32) as usize,
            );
            assert!(rim[3] == 255 && rim[0] < 60 && rim[2] < 80, "{size}: {rim:?}");
        }
    }

    #[test]
    fn twelve_bars_of_different_lengths_in_twelve_colours() {
        let size = 256usize;
        let icon = flower_rgba(size as u32);
        let mut colours = std::collections::HashSet::new();
        for (i, length) in BAR_LENGTHS.iter().enumerate() {
            let angle = i as f32 * TAU / BARS as f32 - std::f32::consts::FRAC_PI_2;
            // Half way along the bar, and just beyond its tip, where only the dark disc is.
            let at = |reach: f32| {
                let (x, y) = (0.5 + angle.cos() * reach, 0.5 + angle.sin() * reach);
                px(
                    &icon,
                    size,
                    (x * size as f32) as usize,
                    (y * size as f32) as usize,
                )
            };
            let bar = at(INNER + length / 2.0);
            assert!(
                bar[3] == 255 && (bar[0] > 120 || bar[1] > 120 || bar[2] > 120),
                "bar {i}: {bar:?}"
            );
            // Beyond the tip only the dark disc is left (for bars that stop short of the disc's edge).
            if INNER + length + 0.03 < DISC - 0.01 {
                let past = at(INNER + length + 0.03);
                assert!(past[0] < 60 && past[1] < 60, "bar {i} is too long: {past:?}");
            }
            colours.insert([bar[0], bar[1], bar[2]]);
        }
        assert_eq!(colours.len(), BARS, "each bar has its own colour");
        // The edge of the disc is anti-aliased.
        assert!(icon.chunks(4).any(|p| p[3] > 0 && p[3] < 255));
    }
    #[test]
    fn a_window_icon_can_be_made_at_the_usual_sizes() {
        for size in [16u32, 32, 64] {
            assert!(window_icon(size).is_some());
        }
    }

    #[test]
    fn the_large_icon_follows_the_windows_scaling() {
        assert_eq!(large_icon_size(1.0), 32);
        assert_eq!(large_icon_size(1.25), 40);
        assert_eq!(large_icon_size(1.5), 48);
        assert_eq!(large_icon_size(2.0), 64);
        assert_eq!(large_icon_size(0.5), 32, "never below the 100 % size");
        assert_eq!(large_icon_size(20.0), 256, "never above Windows' largest icon");
        assert_eq!(large_icon_size(f64::NAN), 32);
        assert!(window_icon(large_icon_size(8.0)).is_some());
    }

    #[test]
    fn writes_the_icon_picture_for_a_look() {
        // A contact sheet of the icon at 16, 32 and 64 px, enlarged, for eyes; written to target/shots.
        let sheet = 256usize;
        let mut out = vec![30u8; sheet * 96 * 4];
        let mut x0 = 8usize;
        for size in [16usize, 32, 64] {
            let icon = flower_rgba(size as u32);
            for y in 0..size {
                for x in 0..size {
                    let p = px(&icon, size, x, y);
                    let at = ((8 + y) * sheet + x0 + x) * 4;
                    for c in 0..3 {
                        let bg = out[at + c] as u32;
                        out[at + c] =
                            ((u32::from(p[c]) * u32::from(p[3]) + bg * (255 - u32::from(p[3]))) / 255) as u8;
                    }
                    out[at + 3] = 255;
                }
            }
            x0 += size + 12;
        }
        let _ = std::fs::create_dir_all("target/shots");
        image::save_buffer(
            "target/shots/icon.png",
            &out,
            sheet as u32,
            96,
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
    }
}

fn png(rgba: &[u8], size: u32) -> Result<Vec<u8>, String> {
    use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(rgba, size, size, ExtendedColorType::Rgba8)
        .map_err(|e| format!("png: {e}"))?;
    Ok(png)
}

/// The flower as a PNG file, for the icon themes of the Linux desktops.
pub fn png_bytes(size: u32) -> Result<Vec<u8>, String> {
    png(&flower_rgba(size), size)
}

/// The images of an `.icns` file: the type, and the side in pixels. Images for high-resolution screens have types of
/// their own, so some sizes are in it twice.
const ICNS: [(&[u8; 4], u32); 8] = [
    (b"ic11", 32),
    (b"ic12", 64),
    (b"ic07", 128),
    (b"ic13", 256),
    (b"ic08", 256),
    (b"ic14", 512),
    (b"ic09", 512),
    (b"ic10", 1024),
];

/// A macOS `.icns` file holding the flower. It fills seven eighths of the image, about what Apple's own round icons
/// do: next to them it would look too big otherwise.
pub fn icns_bytes() -> Result<Vec<u8>, String> {
    icns(&ICNS)
}

fn icns(kinds: &[(&[u8; 4], u32)]) -> Result<Vec<u8>, String> {
    let mut images = Vec::new();
    for &(kind, size) in kinds {
        let png = png(&with_margin(size, size / 16), size)?;
        let length = u32::try_from(png.len() + 8).map_err(|_| String::from("icon too large"))?;
        images.extend_from_slice(kind);
        images.extend_from_slice(&length.to_be_bytes());
        images.extend_from_slice(&png);
    }
    let length = u32::try_from(images.len() + 8).map_err(|_| String::from("icon too large"))?;
    let mut out = Vec::from(b"icns");
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(&images);
    Ok(out)
}

/// The flower in the middle of a transparent image, with this many pixels free on every side.
fn with_margin(size: u32, margin: u32) -> Vec<u8> {
    let inner = size.saturating_sub(2 * margin).max(1);
    let row = size as usize * 4;
    let mut out = vec![0; row * size as usize];
    let rows = out.chunks_exact_mut(row).skip(margin as usize);
    for (to, from) in rows.zip(flower_rgba(inner).chunks_exact(inner as usize * 4)) {
        if let Some(to) = to
            .get_mut(margin as usize * 4..)
            .and_then(|to| to.get_mut(..from.len()))
        {
            to.copy_from_slice(from);
        }
    }
    out
}

/// A Windows `.ico` file holding the flower at each of `sizes` (pixels, 1..=256) as PNG images, which every
/// Windows since Vista reads. Used to give `petalstat.exe` its icon in Explorer.
pub fn ico_bytes(sizes: &[u32]) -> Result<Vec<u8>, String> {
    let mut pngs: Vec<(u32, Vec<u8>)> = Vec::new();
    for &size in sizes {
        if !(1..=256).contains(&size) {
            return Err(format!("icon size {size} is not between 1 and 256"));
        }
        pngs.push((size, png_bytes(size)?));
    }
    let count = u16::try_from(pngs.len()).map_err(|_| String::from("too many icon sizes"))?;
    let mut out = Vec::new();
    // ICONDIR: reserved, type 1 = icon, image count.
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&count.to_le_bytes());
    let mut offset = 6 + 16 * pngs.len();
    for (size, png) in &pngs {
        // ICONDIRENTRY: width and height (0 means 256), colours, reserved, planes, bits, byte size, offset.
        let side = if *size == 256 { 0 } else { *size as u8 };
        out.extend_from_slice(&[side, side, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(
            &u32::try_from(png.len())
                .map_err(|_| String::from("icon too large"))?
                .to_le_bytes(),
        );
        out.extend_from_slice(
            &u32::try_from(offset)
                .map_err(|_| String::from("icon too large"))?
                .to_le_bytes(),
        );
        offset += png.len();
    }
    for (_, png) in pngs {
        out.extend_from_slice(&png);
    }
    Ok(out)
}

#[cfg(test)]
mod ico_tests {
    use super::*;

    const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

    #[test]
    fn the_icns_file_holds_a_png_of_the_right_size_for_every_type() {
        // The small ones do; the big ones take long to draw in a test build.
        let kinds = &ICNS[..3];
        let icns = icns(kinds).unwrap();
        let number = |at: usize| u32::from_be_bytes(icns[at..at + 4].try_into().unwrap()) as usize;
        assert_eq!((&icns[..4], number(4)), (&b"icns"[..], icns.len()));
        let mut at = 8;
        for &(kind, size) in kinds {
            assert_eq!(&icns[at..at + 4], kind);
            let png = &icns[at + 8..at + number(at + 4)];
            assert_eq!(png[..8], PNG, "{size}");
            let image = image::load_from_memory(png).unwrap().into_rgba8();
            assert_eq!(image.dimensions(), (size, size));
            // Nothing in the margin, and the flower's white centre in the middle.
            assert!((0..size).all(|i| image.get_pixel(i, size / 16 - 1).0[3] == 0));
            assert!(image.get_pixel(size / 2, size / 2).0.iter().all(|c| *c > 225));
            let left = (0..size)
                .find(|x| image.get_pixel(*x, size / 2).0[3] > 127)
                .unwrap();
            assert!((size / 16..size / 8).contains(&left), "{size}: begins at {left}");
            at += number(at + 4);
        }
        assert_eq!(at, icns.len());
    }

    #[test]
    fn the_ico_file_has_a_valid_directory_and_png_images() {
        let ico = ico_bytes(&[16, 32, 256]).unwrap();
        assert_eq!(&ico[..6], [0, 0, 1, 0, 3, 0]);
        // Entry 0: 16 x 16, one plane, 32 bits; entry 2: a width of 256 is stored as 0.
        assert_eq!((ico[6], ico[7], ico[10], ico[12]), (16, 16, 1, 32));
        assert_eq!(ico[6 + 32], 0);
        for entry in 0..3usize {
            let at = 6 + entry * 16;
            let len = u32::from_le_bytes([ico[at + 8], ico[at + 9], ico[at + 10], ico[at + 11]]) as usize;
            let off = u32::from_le_bytes([ico[at + 12], ico[at + 13], ico[at + 14], ico[at + 15]]) as usize;
            assert_eq!(&ico[off..off + 8], PNG, "entry {entry}");
            assert!(off + len <= ico.len());
        }
        assert!(ico_bytes(&[0]).is_err() && ico_bytes(&[300]).is_err());
    }
}
