//! Builds one Ridge frame from the terrain, ported from `RidgeTheme.draw()`: the terrain as strips between
//! rows with relief shading and fog, contour lines every few rows and a bright live edge, the translucent RAM
//! sea, and a `cpuN NN%` label over each thread's front peak. The 3D parts are projected on the CPU and handed
//! to the canvas's depth-tested 3D pass; the labels are ordinary 2D shapes and text drawn over it.

use super::camera::{Camera, Projected};
use super::terrain::{MAX_H, ROW_DZ, Row, Terrain, WORLD_W};
use crate::canvas::{Canvas, Rgba};
use crate::color::hsba;
use crate::theme::thread_hue;
use crate::topology::Topology;
use std::f32::consts::PI;

/// Vertical field of view of the lens.
const FOV_Y: f32 = PI / 3.3;
/// Lines are pulled a little towards the camera so they are not cut up by the surface they lie on (the depth
/// buffer cannot tell 0.8 units apart at this distance).
const LINE_DEPTH_BIAS: f32 = 4.0e-7;

fn hsb(h: f32, s: f32, b: f32, a: f32) -> Rgba {
    hsba(f64::from(h), f64::from(s), f64::from(b), f64::from(a))
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// 0 at the front, 1 at the back; eased so the near terrain stays crisp.
fn fog(row_age: f32, rows: usize) -> f32 {
    (row_age / rows.max(1) as f32).clamp(0.0, 1.0).powf(1.3)
}

/// The camera for a window of `width` x `height` pixels at animation time `ticks`.
fn camera(rows: usize, compact: bool, ticks: u64, size: (f32, f32)) -> Camera {
    // The overlay has fewer rows, so they are spaced out to keep the same depth feel.
    let dz = if compact { ROW_DZ * 1.8 } else { ROW_DZ };
    let depth = rows as f32 * dz;
    // Close enough to fill the window but far enough back that the whole live edge fits across it, looking down
    // at the terrain. A slow sideways drift keeps the 3D shape readable even when nothing changes.
    let aspect = size.0 / size.1.max(1.0);
    let back = (WORLD_W * 0.5) / (FOV_Y / 2.0).tan() / aspect;
    let millis = ticks as f32 * 1000.0 / crate::theme::TICK_HZ as f32;
    let drift = (millis * 0.00006).sin() * WORLD_W * 0.08;
    let (eye, center) = if compact {
        ([drift, -MAX_H * 4.5, back], [0.0, 0.0, -depth * 0.62])
    } else {
        ([drift, -MAX_H * 3.4, back * 0.92], [0.0, 0.0, -depth * 0.55])
    };
    Camera::new(eye, center, [0.0, 1.0, 0.0], FOV_Y, 1.0, 8000.0, size)
}

/// Fill colour of column `c` of a row: relief shading from the slope either side, then fog towards the
/// background colour.
fn vertex_color(row: Row<'_>, hue: f32, c: usize, fog: f32) -> Rgba {
    let h = row.heights;
    let last = h.len() - 1;
    let slope = (h[(c + 1).min(last)] - h[c.saturating_sub(1)]) / MAX_H;
    let shade = (1.0 - slope * 1.6).clamp(0.55, 1.25);
    let load = row.ridges[c];
    let sat = lerp(75.0, 35.0, load);
    let bri = ((22.0 + 70.0 * load) * shade).clamp(0.0, 100.0);
    hsb(
        lerp(hue, 232.0, fog),
        lerp(sat, 50.0, fog),
        lerp(bri, 7.0, fog),
        100.0,
    )
}

fn corner(p: Projected, bias: f32, color: Rgba) -> ([f32; 3], Rgba) {
    ([p.x, p.y, (p.depth - bias).max(0.0)], color)
}

/// A line segment of `weight` pixels with a colour at each end, as a blended screen-space quad.
fn segment(canvas: &mut Canvas<'_>, a: (Projected, Rgba), b: (Projected, Rgba), weight: f32) {
    let (dx, dy) = (b.0.x - a.0.x, b.0.y - a.0.y);
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-4 {
        return;
    }
    let (nx, ny) = (-dy / len * weight / 2.0, dx / len * weight / 2.0);
    let v = |p: Projected, color: Rgba, side: f32| {
        corner(
            Projected {
                x: p.x + nx * side,
                y: p.y + ny * side,
                ..p
            },
            LINE_DEPTH_BIAS,
            color,
        )
    };
    let (a0, a1) = (v(a.0, a.1, 1.0), v(a.0, a.1, -1.0));
    let (b0, b1) = (v(b.0, b.1, 1.0), v(b.0, b.1, -1.0));
    canvas.mesh_triangle(false, [a0, b0, a1]);
    canvas.mesh_triangle(false, [b0, b1, a1]);
}

/// Where the 3D point lands in pixels, or `None` when it is out of the camera's range.
fn world(cam: &Camera, x: f32, y: f32, z: f32) -> Option<Projected> {
    cam.project([x, y, z])
}

/// Draws one frame. `terrain` must have been updated and have its live row refreshed.
pub(super) fn draw(
    terrain: &Terrain,
    topology: &Topology,
    canvas: &mut Canvas<'_>,
    paused: bool,
    compact: bool,
) {
    let (width, height) = (canvas.width(), canvas.height());
    let rows = terrain.rows;
    if rows == 0 || terrain.cols < 2 {
        return;
    }
    let cam = camera(rows, compact, terrain.ticks, (width, height));
    let dz = if compact { ROW_DZ * 1.8 } else { ROW_DZ };
    let depth = rows as f32 * dz;
    let scroll = if paused { 0.0 } else { terrain.scroll() };
    let row_at = |k: i32| -> Option<Row<'_>> {
        if k < 0 {
            Some(terrain.live())
        } else {
            terrain.row(k as usize)
        }
    };
    let row_z = |k: i32| if k < 0 { 0.0 } else { -(k as f32 + scroll) * dz };
    let row_fog = |k: i32| fog(if k < 0 { 0.0 } else { k as f32 + scroll }, rows);

    // Terrain: one triangle strip between each pair of rows, front to back.
    for k in -1..rows as i32 - 1 {
        let (Some(a), Some(b)) = (row_at(k), row_at(k + 1)) else {
            continue;
        };
        let (za, zb) = (row_z(k), -((k + 1) as f32 + scroll) * dz);
        let (fa, fb) = (row_fog(k), fog((k + 1) as f32 + scroll, rows));
        // Vertices alternate front, back, front, back...; every three in a row form a triangle.
        let mut previous: [Option<([f32; 3], Rgba)>; 2] = [None, None];
        for c in 0..terrain.cols {
            let hue = terrain.col_hue[c];
            let x = terrain.col_x[c];
            let front =
                world(&cam, x, -a.heights[c], za).map(|p| corner(p, 0.0, vertex_color(a, hue, c, fa)));
            let back = world(&cam, x, -b.heights[c], zb).map(|p| corner(p, 0.0, vertex_color(b, hue, c, fb)));
            if let (Some(p0), Some(p1), Some(f), Some(bk)) = (previous[0], previous[1], front, back) {
                canvas.mesh_triangle(true, [p0, p1, f]);
                canvas.mesh_triangle(true, [p1, f, bk]);
            }
            previous = [front, back];
        }
    }

    // Contour-like lines every few rows, and a bright live edge.
    let weight = if compact { 1.2 } else { 1.5 };
    let mut k = -1;
    while k < rows as i32 {
        if let Some(row) = row_at(k) {
            let z = row_z(k);
            let f = fog((k as f32 + scroll).max(0.0), rows);
            let alpha = (if k < 0 { 95.0 } else { 45.0 }) * (1.0 - f);
            let mut last: Option<(Projected, Rgba)> = None;
            for c in 0..terrain.cols {
                let r = row.ridges[c];
                let color = hsb(terrain.col_hue[c], 40.0 - 25.0 * r, 70.0 + 30.0 * r, alpha);
                let here = world(&cam, terrain.col_x[c], -row.heights[c] - 0.8, z + 0.5).map(|p| (p, color));
                if let (Some(a), Some(b)) = (last, here) {
                    segment(canvas, a, b, weight);
                }
                last = here;
            }
        }
        k += 6;
    }

    // RAM sea: a translucent plane whose level follows memory use.
    let sea = MAX_H * 0.12 * terrain.ram_frac;
    let water = hsb(210.0, 70.0, 55.0, 22.0);
    let corners = [
        world(&cam, -WORLD_W / 2.0, -sea, 0.0),
        world(&cam, WORLD_W / 2.0, -sea, 0.0),
        world(&cam, WORLD_W / 2.0, -sea, -depth),
        world(&cam, -WORLD_W / 2.0, -sea, -depth),
    ];
    if let [Some(a), Some(b), Some(c), Some(d)] = corners {
        let v = |p: Projected| corner(p, 0.0, water);
        canvas.mesh_triangle(false, [v(a), v(b), v(c)]);
        canvas.mesh_triangle(false, [v(a), v(c), v(d)]);
    }

    if !compact {
        draw_labels(terrain, topology, &cam, canvas);
    }
}

/// Where each thread's front peak lands on screen, with a `cpuN NN%` label there.
fn draw_labels(terrain: &Terrain, topology: &Topology, cam: &Camera, canvas: &mut Canvas<'_>) {
    let u = canvas.width().min(canvas.height()) / 820.0;
    let live = terrain.live();
    for slot in 0..terrain.n {
        let c = terrain.peak_column(slot);
        let Some(p) = world(cam, terrain.col_x[c], -live.heights[c] - 26.0, 0.0) else {
            continue;
        };
        let label = format!(
            "cpu{} {:.0}%",
            terrain.cpu(slot),
            (terrain.smooth[slot] * 100.0).round()
        );
        let w = canvas.text_width(&label, 13.0 * u) + 12.0 * u;
        canvas.rounded_rect(p.x, p.y, w, 20.0 * u, 10.0 * u, hsb(232.0, 50.0, 7.0, 75.0));
        canvas.text_centered(
            &label,
            p.x,
            p.y - 1.0 * u,
            13.0 * u,
            hsb(thread_hue(topology, slot), 30.0, 95.0, 92.0),
        );
    }
}

/// Screen position of a point, for tests.
#[cfg(test)]
pub(super) fn project_for_test(
    rows: usize,
    compact: bool,
    size: (f32, f32),
    p: [f32; 3],
) -> Option<[f32; 2]> {
    camera(rows, compact, 0, size).project(p).map(|p| [p.x, p.y])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{FixedMeasure, MESH_VERTEX_SIZE, Scene};
    use crate::snapshot::Snapshot;
    use crate::topology::CoreId;

    fn topology(n: usize) -> Topology {
        let cores: Vec<CoreId> = (0..n)
            .map(|i| CoreId {
                package: 0,
                core: (i / 2) as u32,
            })
            .collect();
        Topology::from_cores(&cores, "x")
    }

    /// A terrain that has run for `steps` animation steps at load `load`.
    fn terrain(n: usize, load: f32, steps: u32, compact: bool) -> (Terrain, Topology) {
        let t = topology(n);
        let mut terrain = Terrain::new(&t);
        terrain.set_compact(compact);
        let mut s = Snapshot::empty(n);
        s.usage = vec![load; n];
        s.mem_used_gib = 32.0;
        s.mem_total_gib = 64.0;
        for _ in 0..steps {
            terrain.update(&s);
        }
        terrain.refresh_live();
        (terrain, t)
    }

    fn frame(terrain: &Terrain, t: &Topology, paused: bool, compact: bool) -> Scene {
        let mut scene = Scene::default();
        let mut measure = FixedMeasure;
        let mut canvas = Canvas::new(&mut scene, &mut measure, 820.0, 820.0);
        draw(terrain, t, &mut canvas, paused, compact);
        scene
    }

    fn vertex(scene: &Scene, opaque: bool, i: usize) -> ([f32; 3], Rgba) {
        let bytes = scene.mesh_bytes(opaque);
        let v = &bytes[i * MESH_VERTEX_SIZE..(i + 1) * MESH_VERTEX_SIZE];
        let f = |at: usize| f32::from_ne_bytes([v[at], v[at + 1], v[at + 2], v[at + 3]]);
        ([f(0), f(4), f(8)], [v[12], v[13], v[14], v[15]])
    }

    #[test]
    fn one_strip_of_triangles_between_each_pair_of_rows() {
        let (terrain, t) = terrain(4, 0.5, 120, false);
        let scene = frame(&terrain, &t, false, false);
        // 150 strips (live row to the oldest), each with 42 column steps of two triangles.
        assert_eq!(scene.mesh_vertex_count(true), 150 * 42 * 2 * 3);
        // Compact: 80 rows, and no labels.
        let (small, t) = self::terrain(4, 0.5, 120, true);
        let scene = frame(&small, &t, false, true);
        assert_eq!(scene.mesh_vertex_count(true), 80 * 42 * 2 * 3);
        assert!(scene.texts().is_empty());
    }

    #[test]
    fn nothing_is_drawn_before_the_history_exists() {
        let t = topology(2);
        let terrain = Terrain::new(&t);
        assert!(!frame(&terrain, &t, false, false).has_mesh());
    }

    #[test]
    fn the_front_row_is_nearer_than_the_back_and_fog_darkens_the_distance() {
        let (terrain, t) = terrain(4, 1.0, 400, false);
        let scene = frame(&terrain, &t, false, false);
        let count = scene.mesh_vertex_count(true) as usize;
        let (front, front_color) = vertex(&scene, true, 2);
        let (back, back_color) = vertex(&scene, true, count - 1);
        assert!(front[2] < back[2], "{front:?} {back:?}");
        // At full load the front terrain is bright; the far end has faded into the background colour (9, 10, 18).
        let brightness = |c: Rgba| u32::from(c[0]) + u32::from(c[1]) + u32::from(c[2]);
        assert!(brightness(back_color) < 80, "{back_color:?}");
        assert!(brightness(front_color) > 40);
        assert!(scene.mesh_bytes(true).len() == count * MESH_VERTEX_SIZE);
    }

    #[test]
    fn the_sea_is_the_last_blended_quad_and_rises_with_ram() {
        let (terrain, t) = terrain(2, 0.3, 300, false);
        let scene = frame(&terrain, &t, false, false);
        let n = scene.mesh_vertex_count(false) as usize;
        for i in n - 6..n {
            assert_eq!(vertex(&scene, false, i).1[3], 56, "22 % opaque water, vertex {i}");
        }
        // More memory use raises the plane, so it appears higher up the screen at the front.
        let sea_front_y = |ram: f32| {
            let (mut tr, _) = self::terrain(2, 0.3, 10, false);
            tr.ram_frac = ram;
            let scene = frame(&tr, &t, false, false);
            let n = scene.mesh_vertex_count(false) as usize;
            vertex(&scene, false, n - 6).0[1]
        };
        assert!(sea_front_y(1.0) < sea_front_y(0.0) - 1.0);
    }

    #[test]
    fn labels_sit_over_the_front_peaks_and_read_cpu_number_and_percent() {
        let (terrain, t) = terrain(4, 0.5, 400, false);
        let scene = frame(&terrain, &t, false, false);
        let labels: Vec<&str> = scene.texts().iter().map(|x| x.text.as_str()).collect();
        assert_eq!(labels, vec!["cpu0 50%", "cpu1 50%", "cpu2 50%", "cpu3 50%"]);
        // Left to right in slot order, all inside the window.
        let lefts: Vec<f32> = scene.texts().iter().map(|x| x.left).collect();
        assert!(lefts.windows(2).all(|w| w[0] < w[1]), "{lefts:?}");
        assert!(lefts.iter().all(|x| (0.0..820.0).contains(x)));
    }

    #[test]
    fn a_taller_ridge_appears_higher_on_the_screen() {
        let low = project_for_test(150, false, (820.0, 820.0), [0.0, -50.0, 0.0]).unwrap();
        let high = project_for_test(150, false, (820.0, 820.0), [0.0, -300.0, 0.0]).unwrap();
        assert!(high[1] < low[1] - 20.0);
        // The live edge's ends stay inside the window (the camera backs off to fit the whole width).
        let left = project_for_test(150, false, (820.0, 820.0), [-WORLD_W / 2.0, 0.0, 0.0]).unwrap();
        let right = project_for_test(150, false, (820.0, 820.0), [WORLD_W / 2.0, 0.0, 0.0]).unwrap();
        assert!(left[0] >= -1.0 && right[0] <= 821.0, "{left:?} {right:?}");
    }

    #[test]
    fn paused_stops_the_scroll_between_rows() {
        let (terrain, t) = terrain(2, 0.5, 123, false);
        assert!(terrain.scroll() > 0.0);
        let moving = frame(&terrain, &t, false, false);
        let paused = frame(&terrain, &t, true, false);
        assert_ne!(moving.mesh_bytes(true), paused.mesh_bytes(true));
        assert_eq!(moving.mesh_vertex_count(true), paused.mesh_vertex_count(true));
    }
}
