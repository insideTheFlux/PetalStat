//! A sketch sheet for possible new flower themes: a lotus and a tulip drawn by the program's own canvas, each at
//! three CPU loads (10, 50 and 90 %). Nothing here is a theme yet; it is for judging the look.
//! `cargo run --release --example flower_sketch -- <out.png>` (software adapter: no real GPU is used).

use petalstat::canvas::{Blend, Canvas, Point};
use petalstat::color;
use petalstat::offscreen::{Offscreen, save_png};
use std::f32::consts::PI;
use std::path::PathBuf;

const CELL: f32 = 500.0;
const ROWS_PER_PETAL: usize = 16;

/// Hue, saturation, brightness and alpha, the last three in percent (the colour module takes f64).
fn hsba(h: f32, s: f32, b: f32, a: f32) -> [u8; 4] {
    color::hsba(f64::from(h), f64::from(s), f64::from(b), f64::from(a))
}

/// A colour as hue, saturation, brightness (degrees and percent).
#[derive(Clone, Copy)]
struct Hsb(f32, f32, f32);

fn lerp(a: Hsb, b: Hsb, t: f32) -> Hsb {
    // The hue takes the short way round the colour wheel (352 to 8 degrees is 16 degrees, not 344).
    let turn = (b.0 - a.0 + 540.0).rem_euclid(360.0) - 180.0;
    Hsb(
        (a.0 + turn * t).rem_euclid(360.0),
        a.1 + (b.1 - a.1) * t,
        a.2 + (b.2 - a.2) * t,
    )
}

fn paint(c: Hsb, shade: f32, alpha: f32) -> [u8; 4] {
    hsba(c.0, c.1, (c.2 * shade).min(100.0), alpha)
}

/// One petal or leaf: a curved, tapering shape, shaded from its base to its tip and darker at the edges.
struct Petal {
    base: Point,
    /// Direction from straight up, in radians (positive leans right).
    dir: f32,
    /// How much the direction turns between base and tip (positive turns right).
    curl: f32,
    len: f32,
    width: f32,
    /// Where the widest point lies: below 1 moves it towards the base.
    bulge: f32,
    /// Below 1 rounds the tip, above 1 sharpens it.
    point: f32,
    from: Hsb,
    to: Hsb,
    alpha: f32,
}

fn row(petal: &Petal, k: usize) -> (Point, f32, f32) {
    let steps = ROWS_PER_PETAL;
    let mut p = petal.base;
    for i in 0..k {
        let t = (i as f32 + 0.5) / steps as f32;
        let a = petal.dir + petal.curl * t * t;
        let step = petal.len / steps as f32;
        p = [p[0] + step * a.sin(), p[1] - step * a.cos()];
    }
    let t = k as f32 / steps as f32;
    let a = petal.dir + petal.curl * t * t;
    let half = petal.width * (PI * t.powf(petal.bulge)).sin().abs().powf(petal.point);
    (p, a, half)
}

fn draw_petal(c: &mut Canvas<'_>, petal: &Petal) {
    let rows: Vec<[(Point, [u8; 4]); 3]> = (0..=ROWS_PER_PETAL)
        .map(|k| {
            let t = k as f32 / ROWS_PER_PETAL as f32;
            let (p, a, half) = row(petal, k);
            let normal = [a.cos(), a.sin()];
            let tint = lerp(petal.from, petal.to, t);
            let at = |side: f32| [p[0] + normal[0] * half * side, p[1] + normal[1] * half * side];
            [
                (at(-1.0), paint(tint, 0.72, petal.alpha)),
                (at(0.0), paint(tint, 1.06, petal.alpha)),
                (at(1.0), paint(tint, 0.72, petal.alpha)),
            ]
        })
        .collect();
    for pair in rows.windows(2) {
        for side in [0, 1] {
            let (a0, a1) = (pair[0][side], pair[0][side + 1]);
            let (b0, b1) = (pair[1][side], pair[1][side + 1]);
            c.triangle(a0, a1, b1);
            c.triangle(a0, b1, b0);
        }
    }
    // A faint vein along the middle.
    let vein: Vec<Point> = (2..ROWS_PER_PETAL - 2).map(|k| row(petal, k).0).collect();
    c.polyline(&vein, 2.0, hsba(0.0, 0.0, 100.0, 9.0));
}

fn glow(c: &mut Canvas<'_>, x: f32, y: f32, hue: f32, strength: f32) {
    c.set_blend(Blend::Add);
    c.radial_gradient(
        x,
        y,
        &[
            (0.0, hsba(hue, 70.0, 100.0, strength)),
            (230.0, hsba(hue, 70.0, 100.0, 0.0)),
        ],
    );
    c.set_blend(Blend::Alpha);
}

fn ellipse(c: &mut Canvas<'_>, x: f32, y: f32, rx: f32, ry: f32, color: [u8; 4]) {
    let rim: Vec<(Point, [u8; 4])> = (0..=48)
        .map(|i| {
            let a = i as f32 / 48.0 * 2.0 * PI;
            ([x + rx * a.cos(), y + ry * a.sin()], color)
        })
        .collect();
    c.fan(([x, y], color), &rim);
}

/// A lotus on a pad, `open` from 0 (a bud) to 1 (fully open).
fn lotus(c: &mut Canvas<'_>, cx: f32, base_y: f32, open: f32) {
    glow(c, cx, base_y - 90.0, 335.0, 9.0 + 8.0 * open);
    ellipse(c, cx, base_y + 18.0, 235.0, 40.0, hsba(150.0, 55.0, 22.0, 100.0));
    ellipse(c, cx, base_y + 14.0, 205.0, 31.0, hsba(140.0, 50.0, 34.0, 100.0));
    let ring = |c: &mut Canvas<'_>, spots: &[f32], spread: f32, len: f32, width: f32, from: Hsb, to: Hsb| {
        for &s in spots {
            draw_petal(
                c,
                &Petal {
                    base: [cx, base_y],
                    dir: s * spread,
                    curl: s.signum() * (open - 0.35) * 0.7,
                    len,
                    width,
                    bulge: 0.85,
                    point: 0.8,
                    from,
                    to,
                    alpha: 96.0,
                },
            );
        }
    };
    let (pale, rose, deep) = (
        Hsb(340.0, 8.0, 100.0),
        Hsb(335.0, 55.0, 98.0),
        Hsb(330.0, 72.0, 90.0),
    );
    ring(
        c,
        &[-1.0, 1.0, -0.55, 0.55],
        0.2 + open * 1.2,
        172.0,
        50.0,
        lerp(pale, deep, 0.2),
        deep,
    );
    ring(
        c,
        &[-0.9, 0.9, -0.4, 0.4],
        0.14 + open * 0.95,
        152.0,
        46.0,
        pale,
        rose,
    );
    // The seed pod and stamens show once the inner petals open.
    let seen = ((open - 0.3) / 0.4).clamp(0.0, 1.0);
    if seen > 0.0 {
        let (px, py) = (cx, base_y - 58.0);
        for i in 0..22 {
            let a = (i as f32 / 21.0 - 0.5) * 2.6;
            let tip = [px + 44.0 * a.sin(), py - 44.0 * a.cos()];
            c.line([px, py], tip, 3.0, hsba(48.0, 80.0, 100.0, 90.0 * seen));
            c.fill_circle(tip[0], tip[1], 3.5, hsba(45.0, 90.0, 100.0, 95.0 * seen));
        }
        c.fill_circle(px, py, 17.0, hsba(70.0, 60.0, 85.0, 100.0 * seen));
    }
    ring(
        c,
        &[-1.0, 1.0, -0.62, 0.62],
        0.07 + open * 0.55,
        128.0,
        40.0,
        pale,
        lerp(pale, rose, 0.7),
    );
}

/// A tulip on its stem, `open` from 0 (closed) to 1 (open wide).
fn tulip(c: &mut Canvas<'_>, cx: f32, base_y: f32, open: f32) {
    glow(c, cx, base_y - 70.0, 5.0, 8.0 + 8.0 * open);
    let green = (Hsb(125.0, 60.0, 30.0), Hsb(105.0, 55.0, 70.0));
    c.line(
        [cx, base_y],
        [cx, base_y + 170.0],
        10.0,
        hsba(115.0, 60.0, 45.0, 100.0),
    );
    for side in [-1.0f32, 1.0] {
        draw_petal(
            c,
            &Petal {
                base: [cx + side * 3.0, base_y + 160.0],
                dir: side * 0.42,
                curl: side * 0.85,
                len: 215.0,
                width: 30.0,
                bulge: 0.55,
                point: 1.0,
                from: green.0,
                to: green.1,
                alpha: 100.0,
            },
        );
    }
    ellipse(c, cx, base_y + 4.0, 22.0, 20.0, hsba(350.0, 85.0, 40.0, 100.0));
    let (dark, mid, light) = (
        Hsb(350.0, 92.0, 45.0),
        Hsb(352.0, 88.0, 78.0),
        Hsb(8.0, 68.0, 100.0),
    );
    let lean = 0.1 + open * 0.75;
    let inward = 0.95 * (1.0 - open) - 0.45 * open;
    let cup = |c: &mut Canvas<'_>, s: f32, len: f32, width: f32, from: Hsb, to: Hsb, share: f32| {
        draw_petal(
            c,
            &Petal {
                base: [cx, base_y],
                dir: s * lean * share,
                curl: -s * inward * share,
                len,
                width,
                bulge: 0.55,
                point: 0.55,
                from,
                to,
                alpha: 100.0,
            },
        );
    };
    cup(c, 0.0, 165.0, 52.0, dark, mid, 1.0);
    cup(c, -1.0, 152.0, 58.0, dark, mid, 1.0);
    cup(c, 1.0, 152.0, 58.0, dark, mid, 1.0);
    cup(c, -1.0, 148.0, 56.0, mid, light, 0.55);
    cup(c, 1.0, 148.0, 56.0, mid, light, 0.55);
    cup(c, 0.0, 142.0, 50.0, mid, light, 1.0);
}

fn sheet(c: &mut Canvas<'_>) {
    for (col, (load, open)) in [(10.0f32, 0.1f32), (50.0, 0.5), (90.0, 0.95)]
        .into_iter()
        .enumerate()
    {
        let cx = col as f32 * CELL + CELL / 2.0;
        lotus(c, cx, 385.0, open);
        tulip(c, cx, CELL + 285.0, open);
        let label = |c: &mut Canvas<'_>, y: f32, name: &str| {
            c.text_centered(
                &format!("{name}  {load:.0}% CPU"),
                cx,
                y,
                20.0,
                hsba(0.0, 0.0, 100.0, 70.0),
            );
        };
        label(c, 28.0, "Lotus");
        label(c, CELL + 28.0, "Tulip");
    }
}

fn main() -> Result<(), String> {
    let out = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .ok_or("usage: flower_sketch <out.png>")?;
    let (w, h) = (3 * CELL as u32, 2 * CELL as u32);
    let mut gfx = Offscreen::new(false)?;
    sheet(&mut gfx.canvas(w, h));
    let frame = gfx.render(w, h, None)?;
    save_png(&frame, &out)?;
    println!("wrote {} ({w}x{h}, {})", out.display(), gfx.adapter_name);
    Ok(())
}
