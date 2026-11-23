//! A small Processing-like 2D drawing list. Themes draw shapes and text into a [`Canvas`]; the result is a
//! [`Scene`] of triangles (tessellated here, on the CPU) that the renderer uploads and draws in order.
//! Pure: no GPU, no fonts (text is measured through [`TextMeasure`]).
//!
//! Colours are straight (not premultiplied) RGBA bytes, as in Processing; the blend mode decides how they
//! meet the pixels underneath.

use std::f32::consts::{PI, TAU};
use std::sync::Arc;

/// Straight-alpha RGBA.
pub type Rgba = [u8; 4];
/// A point in pixels, origin at the top left.
pub type Point = [f32; 2];

/// Bytes per vertex in [`Scene::vertex_bytes`]: two `f32` (position) and four `u8` (colour).
pub const VERTEX_SIZE: usize = 12;
/// Bytes per streak in [`Scene::streak_bytes`]: two points and a colour.
pub const STREAK_SIZE: usize = 20;
/// Bytes per 3D vertex in [`Scene::mesh_bytes`]: x, y and depth as `f32`, then RGBA.
pub const MESH_VERTEX_SIZE: usize = 16;

/// How new pixels combine with the ones below. Same maths as Processing's `BLEND` and `ADD`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blend {
    /// `dst * (1 - a) + src * a`.
    Alpha,
    /// `dst + src * a`: light adds up.
    Add,
}

/// Ends of a stroked arc.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cap {
    /// Cut off square at the end point.
    Butt,
    /// A half disc past the end point.
    Round,
}

/// One step of the draw order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// Triangles `start..end` (vertex indices) with this blend mode.
    Shapes {
        /// Blend mode of the whole range.
        blend: Blend,
        /// First vertex.
        start: u32,
        /// One past the last vertex.
        end: u32,
    },
    /// The trail layer, added on top of what is drawn so far.
    Trail,
    /// Image number `n` of [`Scene::images`].
    Image(u32),
}

/// Pixels in memory: tightly packed RGBA, rows from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bitmap {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

impl Bitmap {
    /// Wraps `rgba`; `None` when its length does not match the size.
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        let expected = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        (rgba.len() == expected).then_some(Self { width, height, rgba })
    }

    /// The pixel at `(x, y)`, clamped to the edges; transparent black for an empty bitmap.
    pub fn pixel(&self, x: u32, y: u32) -> Rgba {
        if self.width == 0 || self.height == 0 {
            return [0; 4];
        }
        let (x, y) = (x.min(self.width - 1) as usize, y.min(self.height - 1) as usize);
        let at = (y * self.width as usize + x) * 4;
        match self.rgba.get(at..at + 4) {
            Some(p) => [p[0], p[1], p[2], p[3]],
            None => [0; 4],
        }
    }
}

/// An image placed in the frame.
#[derive(Debug, Clone)]
pub struct ImageDraw {
    /// Names the pixels; equal keys mean equal pixels.
    pub key: u64,
    /// The pixels.
    pub bitmap: Arc<Bitmap>,
    /// Where the image's top left, top right, bottom right and bottom left corners go.
    pub corners: [Point; 4],
    /// Opacity, `0..=1`.
    pub alpha: f32,
}
/// One update of the trail layer: darken everything, then add streaks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrailStep {
    /// Subtracted from every channel first (255 wipes the layer).
    pub fade: u8,
    /// Streaks `start..end` drawn after the fade.
    pub start: u32,
    /// One past the last streak.
    pub end: u32,
    /// Streak width in pixels.
    pub weight: f32,
    /// The box around the streaks' end points (`min x, min y, max x, max y`), not yet widened by `weight`; `None`
    /// without streaks. A streak with a non-finite point makes it unbounded.
    pub bounds: Option<[f32; 4]>,
}

/// A line of text, placed.
#[derive(Debug, Clone, PartialEq)]
pub struct TextItem {
    /// The text.
    pub text: String,
    /// Font size in whole pixels.
    pub px: u32,
    /// Left edge of the line box.
    pub left: f32,
    /// Top edge of the line box.
    pub top: f32,
    /// Text colour.
    pub color: Rgba,
}

/// Size of a shaped line of text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextMetrics {
    /// Advance width in pixels.
    pub width: f32,
    /// Distance from the top of the line box down to the baseline.
    pub baseline: f32,
    /// Height of a lower-case `d` above the baseline (what Processing calls the font's ascent).
    pub ascent: f32,
}

/// Measures text without drawing it.
pub trait TextMeasure {
    /// Metrics of `text` set at `px` pixels.
    fn measure(&mut self, text: &str, px: u32) -> TextMetrics;
}

/// Font size the way the original picks it: whole pixels, never below 6.
pub fn font_px(px: f32) -> u32 {
    if px.is_finite() {
        px.round().clamp(6.0, 512.0) as u32
    } else {
        6
    }
}

/// Everything one frame draws, in order. Reused between frames to keep its allocations.
#[derive(Debug, Default)]
pub struct Scene {
    vertices: Vec<u8>,
    ops: Vec<Op>,
    texts: Vec<TextItem>,
    streaks: Vec<u8>,
    trail_steps: Vec<TrailStep>,
    images: Vec<ImageDraw>,
    mesh_opaque: Vec<u8>,
    mesh_blend: Vec<u8>,
}

impl Scene {
    /// Empties the scene, keeping the memory.
    pub fn clear(&mut self) {
        self.vertices.clear();
        self.ops.clear();
        self.texts.clear();
        self.streaks.clear();
        self.trail_steps.clear();
        self.images.clear();
        self.mesh_opaque.clear();
        self.mesh_blend.clear();
    }

    /// Bytes of the 3D triangles, [`MESH_VERTEX_SIZE`] each: the opaque ones (`true`) or the blended ones.
    pub fn mesh_bytes(&self, opaque: bool) -> &[u8] {
        if opaque {
            &self.mesh_opaque
        } else {
            &self.mesh_blend
        }
    }

    /// Number of 3D vertices (three per triangle) in the opaque or the blended list.
    pub fn mesh_vertex_count(&self, opaque: bool) -> u32 {
        (self.mesh_bytes(opaque).len() / MESH_VERTEX_SIZE) as u32
    }

    /// True when the frame has 3D triangles, which need the depth-tested pass.
    pub fn has_mesh(&self) -> bool {
        !self.mesh_opaque.is_empty() || !self.mesh_blend.is_empty()
    }

    /// Vertex data, [`VERTEX_SIZE`] bytes each: `x, y` as native-endian `f32`, then RGBA.
    pub fn vertex_bytes(&self) -> &[u8] {
        &self.vertices
    }

    /// Number of vertices (three per triangle).
    pub fn vertex_count(&self) -> u32 {
        (self.vertices.len() / VERTEX_SIZE) as u32
    }

    /// The draw order.
    pub fn ops(&self) -> &[Op] {
        &self.ops
    }

    /// Text, drawn above all shapes.
    pub fn texts(&self) -> &[TextItem] {
        &self.texts
    }

    /// Streak data, [`STREAK_SIZE`] bytes each: `from`, `to` as native-endian `f32` pairs, then RGBA.
    pub fn streak_bytes(&self) -> &[u8] {
        &self.streaks
    }

    /// Number of streaks.
    pub fn streak_count(&self) -> u32 {
        (self.streaks.len() / STREAK_SIZE) as u32
    }

    /// Images, in the order [`Op::Image`] refers to them.
    pub fn images(&self) -> &[ImageDraw] {
        &self.images
    }

    /// Trail layer updates, oldest first.
    pub fn trail_steps(&self) -> &[TrailStep] {
        &self.trail_steps
    }

    /// True when the frame shows the trail layer.
    pub fn uses_trail(&self) -> bool {
        self.ops.contains(&Op::Trail)
    }

    /// Position of vertex `index`, for tests and debugging.
    pub fn vertex_pos(&self, index: u32) -> Option<Point> {
        let at = index as usize * VERTEX_SIZE;
        let bytes = self.vertices.get(at..at + 8)?;
        let x = f32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let y = f32::from_ne_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        Some([x, y])
    }
}

/// Segments needed to draw `sweep` radians of a circle of radius `r` so it deviates less than a tenth of a
/// pixel from the true curve.
fn arc_steps(r: f32, sweep: f32) -> usize {
    let r = r.abs().max(0.25);
    let step = 2.0 * (0.2 / r).sqrt().min(0.5);
    let steps = (sweep.abs() / step).ceil();
    if steps.is_finite() {
        steps.clamp(1.0, 1024.0) as usize
    } else {
        1
    }
}

fn on_circle(cx: f32, cy: f32, r: f32, a: f32) -> Point {
    [cx + a.cos() * r, cy + a.sin() * r]
}

/// Draws into a [`Scene`].
pub struct Canvas<'a> {
    scene: &'a mut Scene,
    measure: &'a mut dyn TextMeasure,
    width: f32,
    height: f32,
    blend: Blend,
}

impl<'a> Canvas<'a> {
    /// Starts a frame of `width` x `height` pixels. The scene is emptied first.
    pub fn new(scene: &'a mut Scene, measure: &'a mut dyn TextMeasure, width: f32, height: f32) -> Self {
        scene.clear();
        Self {
            scene,
            measure,
            width,
            height,
            blend: Blend::Alpha,
        }
    }

    /// Frame width in pixels.
    pub fn width(&self) -> f32 {
        self.width
    }

    /// Frame height in pixels.
    pub fn height(&self) -> f32 {
        self.height
    }

    /// Sets the blend mode for the shapes that follow.
    pub fn set_blend(&mut self, blend: Blend) {
        self.blend = blend;
    }

    fn vertex(&mut self, p: Point, color: Rgba) {
        self.scene.vertices.extend_from_slice(&p[0].to_ne_bytes());
        self.scene.vertices.extend_from_slice(&p[1].to_ne_bytes());
        self.scene.vertices.extend_from_slice(&color);
    }

    /// One triangle with a colour per corner.
    pub fn triangle(&mut self, a: (Point, Rgba), b: (Point, Rgba), c: (Point, Rgba)) {
        let start = self.scene.vertex_count();
        self.vertex(a.0, a.1);
        self.vertex(b.0, b.1);
        self.vertex(c.0, c.1);
        let end = start + 3;
        match self.scene.ops.last_mut() {
            Some(Op::Shapes { blend, end: last, .. }) if *blend == self.blend => *last = end,
            _ => self.scene.ops.push(Op::Shapes {
                blend: self.blend,
                start,
                end,
            }),
        }
    }

    /// A triangle fan around `center`, like Processing's `beginShape(TRIANGLE_FAN)`.
    pub fn fan(&mut self, center: (Point, Rgba), rim: &[(Point, Rgba)]) {
        for pair in rim.windows(2) {
            self.triangle(center, pair[0], pair[1]);
        }
    }

    /// A four-cornered shape in one colour; corners in order around the outline.
    pub fn quad(&mut self, a: Point, b: Point, c: Point, d: Point, color: Rgba) {
        self.triangle((a, color), (b, color), (c, color));
        self.triangle((a, color), (c, color), (d, color));
    }

    /// A filled disc.
    pub fn fill_circle(&mut self, cx: f32, cy: f32, r: f32, color: Rgba) {
        let steps = arc_steps(r, TAU).max(12);
        let mut prev = on_circle(cx, cy, r, 0.0);
        for k in 1..=steps {
            let next = on_circle(cx, cy, r, TAU * k as f32 / steps as f32);
            self.triangle(([cx, cy], color), (prev, color), (next, color));
            prev = next;
        }
    }

    /// A disc whose colour changes smoothly with the distance from the centre: `stops` are `(radius, colour)`
    /// from the middle outwards (the first radius is normally 0). Colours, including alpha, are blended linearly
    /// by the GPU between two stops, so there are no visible rings, unlike many stacked circles.
    pub fn radial_gradient(&mut self, cx: f32, cy: f32, stops: &[(f32, Rgba)]) {
        let Some(outer) = stops.iter().map(|(r, _)| *r).reduce(f32::max) else {
            return;
        };
        let steps = arc_steps(outer, TAU).max(24);
        for pair in stops.windows(2) {
            let ((r0, c0), (r1, c1)) = (pair[0], pair[1]);
            let mut prev = (on_circle(cx, cy, r0, 0.0), on_circle(cx, cy, r1, 0.0));
            for k in 1..=steps {
                let a = TAU * k as f32 / steps as f32;
                let next = (on_circle(cx, cy, r0, a), on_circle(cx, cy, r1, a));
                self.triangle((prev.0, c0), (prev.1, c1), (next.1, c1));
                self.triangle((prev.0, c0), (next.1, c1), (next.0, c0));
                prev = next;
            }
        }
    }

    /// The outline of a circle, `weight` pixels wide.
    pub fn stroke_circle(&mut self, cx: f32, cy: f32, r: f32, weight: f32, color: Rgba) {
        self.arc_band(cx, cy, r, 0.0, TAU, weight, color, arc_steps(r, TAU).max(12));
    }

    /// An open arc from angle `a0` to `a1` (radians, clockwise on screen from the positive x axis).
    #[allow(clippy::too_many_arguments)] // mirrors Processing's arc(): centre, radius, two angles, stroke style
    pub fn stroke_arc(
        &mut self,
        cx: f32,
        cy: f32,
        r: f32,
        a0: f32,
        a1: f32,
        weight: f32,
        cap: Cap,
        color: Rgba,
    ) {
        let steps = arc_steps(r, a1 - a0);
        self.arc_band(cx, cy, r, a0, a1, weight, color, steps);
        if cap == Cap::Round {
            let turn = if a1 >= a0 { 1.0 } else { -1.0 };
            // The tangent at an end points along the arc; the cap bulges away from it.
            let start = on_circle(cx, cy, r, a0);
            self.half_disc(start, a0 - turn * PI / 2.0, weight / 2.0, color);
            let end = on_circle(cx, cy, r, a1);
            self.half_disc(end, a1 + turn * PI / 2.0, weight / 2.0, color);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn arc_band(
        &mut self,
        cx: f32,
        cy: f32,
        r: f32,
        a0: f32,
        a1: f32,
        weight: f32,
        color: Rgba,
        steps: usize,
    ) {
        let (inner, outer) = ((r - weight / 2.0).max(0.0), r + weight / 2.0);
        let mut prev = (on_circle(cx, cy, inner, a0), on_circle(cx, cy, outer, a0));
        for k in 1..=steps {
            let a = a0 + (a1 - a0) * k as f32 / steps as f32;
            let next = (on_circle(cx, cy, inner, a), on_circle(cx, cy, outer, a));
            self.quad(prev.0, prev.1, next.1, next.0, color);
            prev = next;
        }
    }

    /// Half a disc of radius `r` at `center`, bulging towards angle `facing`.
    fn half_disc(&mut self, center: Point, facing: f32, r: f32, color: Rgba) {
        const STEPS: usize = 8;
        let from = facing - PI / 2.0;
        let mut prev = on_circle(center[0], center[1], r, from);
        for k in 1..=STEPS {
            let next = on_circle(center[0], center[1], r, from + PI * k as f32 / STEPS as f32);
            self.triangle((center, color), (prev, color), (next, color));
            prev = next;
        }
    }

    /// A straight line, `weight` pixels wide, square ends.
    pub fn line(&mut self, from: Point, to: Point, weight: f32, color: Rgba) {
        let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
        let len = (dx * dx + dy * dy).sqrt();
        if len <= f32::EPSILON || !len.is_finite() {
            return;
        }
        let (nx, ny) = (-dy / len * weight / 2.0, dx / len * weight / 2.0);
        self.quad(
            [from[0] + nx, from[1] + ny],
            [to[0] + nx, to[1] + ny],
            [to[0] - nx, to[1] - ny],
            [from[0] - nx, from[1] - ny],
            color,
        );
    }

    /// A connected line through `points`, `weight` pixels wide. Corners are mitred and never overlap, so a
    /// translucent line keeps an even tone.
    pub fn polyline(&mut self, points: &[Point], weight: f32, color: Rgba) {
        if points.len() < 2 {
            return;
        }
        let half = weight / 2.0;
        let unit = |a: Point, b: Point| {
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len = (dx * dx + dy * dy).sqrt();
            if len > 1e-6 {
                [dx / len, dy / len]
            } else {
                [0.0, 0.0]
            }
        };
        let last = points.len() - 1;
        let mut prev: Option<(Point, Point)> = None;
        for (i, &p) in points.iter().enumerate() {
            let before = if i > 0 { unit(points[i - 1], p) } else { [0.0, 0.0] };
            let after = if i < last {
                unit(p, points[i + 1])
            } else {
                [0.0, 0.0]
            };
            let (before, after) = match (before, after) {
                ([0.0, 0.0], a) => (a, a),
                (b, [0.0, 0.0]) => (b, b),
                pair => pair,
            };
            // The mitre direction is the average normal; stretch it so the line keeps its width at the bend.
            let (nx, ny) = (-(before[1] + after[1]), before[0] + after[0]);
            let n_len = (nx * nx + ny * ny).sqrt();
            let side = if n_len > 1e-6 {
                let (ux, uy) = (nx / n_len, ny / n_len);
                let cos_half = (ux * -before[1] + uy * before[0]).abs().max(0.5);
                [ux * half / cos_half, uy * half / cos_half]
            } else {
                [-before[1] * half, before[0] * half]
            };
            let edge = ([p[0] + side[0], p[1] + side[1]], [p[0] - side[0], p[1] - side[1]]);
            if let Some(prev) = prev {
                self.quad(prev.0, edge.0, edge.1, prev.1, color);
            }
            prev = Some(edge);
        }
    }

    /// The area between two lines with the same number of points, filled in one colour.
    pub fn band(&mut self, outer: &[Point], inner: &[Point], color: Rgba) {
        for (o, i) in outer.windows(2).zip(inner.windows(2)) {
            self.quad(o[0], o[1], i[1], i[0], color);
        }
    }

    /// A filled rectangle with rounded corners, centred on `(cx, cy)`.
    pub fn rounded_rect(&mut self, cx: f32, cy: f32, w: f32, h: f32, radius: f32, color: Rgba) {
        const STEPS: usize = 8;
        let radius = radius.min(w / 2.0).min(h / 2.0).max(0.0);
        let (hx, hy) = (w / 2.0 - radius, h / 2.0 - radius);
        let corners = [
            (hx, hy, 0.0),
            (-hx, hy, PI / 2.0),
            (-hx, -hy, PI),
            (hx, -hy, PI * 1.5),
        ];
        let mut rim: Vec<Point> = Vec::with_capacity(4 * (STEPS + 1) + 1);
        for (ox, oy, from) in corners {
            for k in 0..=STEPS {
                let a = from + PI / 2.0 * k as f32 / STEPS as f32;
                rim.push(on_circle(cx + ox, cy + oy, radius, a));
            }
        }
        if let Some(&first) = rim.first() {
            rim.push(first);
        }
        for pair in rim.windows(2) {
            self.triangle(([cx, cy], color), (pair[0], color), (pair[1], color));
        }
    }

    /// Width of `text` at `px` pixels (see [`font_px`]).
    pub fn text_width(&mut self, text: &str, px: f32) -> f32 {
        self.measure.measure(text, font_px(px)).width
    }

    /// Text centred on `(x, y)` the way Processing's `textAlign(CENTER, CENTER)` does it: centred sideways,
    /// and the baseline half an ascent below `y`. Text is drawn above all shapes of the frame.
    pub fn text_centered(&mut self, text: &str, x: f32, y: f32, px: f32, color: Rgba) {
        let px = font_px(px);
        let m = self.measure.measure(text, px);
        self.scene.texts.push(TextItem {
            text: text.to_string(),
            px,
            left: x - m.width / 2.0,
            top: y + m.ascent / 2.0 - m.baseline,
            color,
        });
    }

    /// Adds one update of the trail layer: subtract `fade` from every channel, then add the streaks
    /// (`from`, `to`, colour), each `weight` pixels wide.
    pub fn trail_step(
        &mut self,
        fade: u8,
        weight: f32,
        streaks: impl IntoIterator<Item = (Point, Point, Rgba)>,
    ) {
        let start = self.scene.streak_count();
        let mut bounds: Option<[f32; 4]> = None;
        for (from, to, color) in streaks {
            for v in [from[0], from[1], to[0], to[1]] {
                self.scene.streaks.extend_from_slice(&v.to_ne_bytes());
            }
            self.scene.streaks.extend_from_slice(&color);
            let b =
                bounds.get_or_insert([f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY]);
            for [x, y] in [from, to] {
                if x.is_finite() && y.is_finite() {
                    *b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
                } else {
                    *b = [f32::NEG_INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::INFINITY];
                }
            }
        }
        self.scene.trail_steps.push(TrailStep {
            fade,
            start,
            end: self.scene.streak_count(),
            weight,
            bounds,
        });
    }

    /// One triangle of the 3D pass: each corner is a pixel position, a depth (`0` nearest to `1` farthest) and a
    /// colour. Opaque triangles hide what is behind them; blended ones are mixed over what is behind them
    /// without hiding anything. Both are drawn under everything else in the frame, opaque first, then blended
    /// in the order added. A triangle with a non-finite corner is dropped.
    pub fn mesh_triangle(&mut self, opaque: bool, corners: [([f32; 3], Rgba); 3]) {
        if corners.iter().any(|(p, _)| p.iter().any(|v| !v.is_finite())) {
            return;
        }
        let list = if opaque {
            &mut self.scene.mesh_opaque
        } else {
            &mut self.scene.mesh_blend
        };
        for (p, color) in corners {
            for v in p {
                list.extend_from_slice(&v.to_ne_bytes());
            }
            list.extend_from_slice(&color);
        }
    }

    /// Draws `bitmap` stretched over the quad `corners` (top left, top right, bottom right, bottom left of the
    /// image), at opacity `alpha` (`0..=1`) over what is below. `key` names the image: the renderer keeps its
    /// texture while the same key keeps being drawn, so a key must always mean the same pixels.
    pub fn image(&mut self, key: u64, bitmap: &Arc<Bitmap>, corners: [Point; 4], alpha: f32) {
        if bitmap.width == 0 || bitmap.height == 0 || alpha.is_nan() || alpha <= 0.0 {
            return;
        }
        let index = self.scene.images.len() as u32;
        self.scene.images.push(ImageDraw {
            key,
            bitmap: Arc::clone(bitmap),
            corners,
            alpha: alpha.min(1.0),
        });
        self.scene.ops.push(Op::Image(index));
    }
    /// Shows the trail layer here in the draw order, added to what is below it.
    pub fn trail(&mut self) {
        self.scene.ops.push(Op::Trail);
    }
}

/// A stand-in for real fonts in tests: every character is half the font size wide.
#[derive(Debug, Default, Clone, Copy)]
pub struct FixedMeasure;

impl TextMeasure for FixedMeasure {
    fn measure(&mut self, text: &str, px: u32) -> TextMetrics {
        let px = px as f32;
        TextMetrics {
            width: text.chars().count() as f32 * px * 0.5,
            baseline: px,
            ascent: px * 0.7,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: Rgba = [255; 4];

    fn bounds(scene: &Scene) -> (Point, Point) {
        let mut min = [f32::MAX; 2];
        let mut max = [f32::MIN; 2];
        for i in 0..scene.vertex_count() {
            let p = scene.vertex_pos(i).unwrap();
            for axis in 0..2 {
                min[axis] = min[axis].min(p[axis]);
                max[axis] = max[axis].max(p[axis]);
            }
        }
        (min, max)
    }

    /// Sum of the triangle areas (each counted positive).
    fn area(scene: &Scene) -> f32 {
        (0..scene.vertex_count() / 3)
            .map(|t| {
                let a = scene.vertex_pos(t * 3).unwrap();
                let b = scene.vertex_pos(t * 3 + 1).unwrap();
                let c = scene.vertex_pos(t * 3 + 2).unwrap();
                ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])).abs() / 2.0
            })
            .sum()
    }

    fn draw(f: impl FnOnce(&mut Canvas)) -> Scene {
        let mut scene = Scene::default();
        let mut measure = FixedMeasure;
        let mut canvas = Canvas::new(&mut scene, &mut measure, 100.0, 80.0);
        f(&mut canvas);
        scene
    }

    #[test]
    fn consecutive_shapes_with_one_blend_share_an_op() {
        let scene = draw(|c| {
            c.fill_circle(10.0, 10.0, 4.0, WHITE);
            c.line([0.0, 0.0], [5.0, 0.0], 1.0, WHITE);
            c.set_blend(Blend::Add);
            c.line([0.0, 0.0], [5.0, 0.0], 1.0, WHITE);
            c.trail();
            c.line([0.0, 0.0], [5.0, 0.0], 1.0, WHITE);
        });
        let n = scene.vertex_count();
        assert_eq!(scene.ops().len(), 4);
        assert!(matches!(scene.ops()[0], Op::Shapes { blend: Blend::Alpha, start: 0, end } if end == n - 12));
        assert!(matches!(scene.ops()[1], Op::Shapes { blend: Blend::Add, end, .. } if end == n - 6));
        assert_eq!(scene.ops()[2], Op::Trail);
        assert!(
            matches!(scene.ops()[3], Op::Shapes { blend: Blend::Add, start, end } if start == n - 6 && end == n)
        );
        assert!(scene.uses_trail());
    }

    #[test]
    fn circle_area_and_bounds_are_close_to_the_true_circle() {
        let scene = draw(|c| c.fill_circle(50.0, 40.0, 30.0, WHITE));
        let (min, max) = bounds(&scene);
        assert!((min[0] - 20.0).abs() < 0.2 && (max[0] - 80.0).abs() < 0.2);
        assert!((min[1] - 10.0).abs() < 0.2 && (max[1] - 70.0).abs() < 0.2);
        assert!((area(&scene) - PI * 900.0).abs() < 15.0);
    }

    #[test]
    fn stroked_circle_is_a_ring_of_the_given_weight() {
        let scene = draw(|c| c.stroke_circle(0.0, 0.0, 20.0, 4.0, WHITE));
        let (_, max) = bounds(&scene);
        assert!((max[0] - 22.0).abs() < 0.1);
        // Ring area = pi * (22^2 - 18^2).
        assert!((area(&scene) - PI * 160.0).abs() < 5.0);
    }

    #[test]
    fn round_caps_extend_an_arc_past_its_ends() {
        let butt = draw(|c| c.stroke_arc(0.0, 0.0, 50.0, 0.0, 0.5, 6.0, Cap::Butt, WHITE));
        let round = draw(|c| c.stroke_arc(0.0, 0.0, 50.0, 0.0, 0.5, 6.0, Cap::Round, WHITE));
        // The arc starts on the x axis heading down the screen; a round cap reaches 3 px above the axis.
        assert!(bounds(&butt).0[1] > -0.01);
        assert!((bounds(&round).0[1] + 3.0).abs() < 0.1);
        // Two half discs of radius 3.
        assert!((area(&round) - area(&butt) - PI * 9.0).abs() < 1.0);
    }

    #[test]
    fn line_is_a_rectangle_and_degenerate_lines_draw_nothing() {
        let scene = draw(|c| c.line([10.0, 10.0], [30.0, 10.0], 2.0, WHITE));
        assert_eq!(scene.vertex_count(), 6);
        assert_eq!(bounds(&scene), ([10.0, 9.0], [30.0, 11.0]));
        let nothing = draw(|c| {
            c.line([5.0, 5.0], [5.0, 5.0], 2.0, WHITE);
            c.line([5.0, 5.0], [f32::NAN, 5.0], 2.0, WHITE);
        });
        assert_eq!(nothing.vertex_count(), 0);
    }

    #[test]
    fn polyline_keeps_its_width_around_a_right_angle() {
        let scene = draw(|c| c.polyline(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]], 2.0, WHITE));
        // Two segments, one quad each, sharing the mitred corner.
        assert_eq!(scene.vertex_count(), 12);
        let (min, max) = bounds(&scene);
        assert!((max[0] - 11.0).abs() < 1e-4 && (min[1] + 1.0).abs() < 1e-4);
        assert!((area(&scene) - 40.0).abs() < 1e-3);
        assert_eq!(draw(|c| c.polyline(&[[1.0, 1.0]], 2.0, WHITE)).vertex_count(), 0);
    }

    #[test]
    fn band_fills_between_two_lines() {
        let outer = [[0.0, 0.0], [10.0, 0.0], [20.0, 0.0]];
        let inner = [[0.0, 5.0], [10.0, 5.0], [20.0, 5.0]];
        let scene = draw(|c| c.band(&outer, &inner, WHITE));
        assert!((area(&scene) - 100.0).abs() < 1e-3);
    }

    #[test]
    fn rounded_rect_loses_only_its_corners() {
        let scene = draw(|c| c.rounded_rect(50.0, 40.0, 40.0, 20.0, 10.0, WHITE));
        assert_eq!(bounds(&scene), ([30.0, 30.0], [70.0, 50.0]));
        // 40 x 20 minus the four corner squares plus a full circle of radius 10.
        let expected = 800.0 - 400.0 + PI * 100.0;
        assert!((area(&scene) - expected).abs() < 3.0);
    }

    #[test]
    fn centred_text_sits_half_an_ascent_below_its_anchor() {
        let scene = draw(|c| {
            assert_eq!(c.text_width("abcd", 13.6), 4.0 * 7.0);
            c.text_centered("abcd", 50.0, 40.0, 20.0, WHITE);
        });
        let t = &scene.texts()[0];
        assert_eq!((t.text.as_str(), t.px), ("abcd", 20));
        assert_eq!(t.left, 50.0 - 20.0);
        // Baseline = 40 + 14 / 2 = 47; the line box starts one font size above it.
        assert_eq!(t.top, 27.0);
    }

    #[test]
    fn font_sizes_are_whole_pixels_and_at_least_six() {
        assert_eq!(font_px(13.6), 14);
        assert_eq!(font_px(2.0), 6);
        assert_eq!(font_px(f32::NAN), 6);
    }

    #[test]
    fn trail_steps_index_their_streaks() {
        let scene = draw(|c| {
            c.trail_step(
                10,
                1.6,
                [([0.0, 0.0], [1.0, 1.0], WHITE), ([2.0, 2.0], [3.0, 3.0], WHITE)],
            );
            c.trail_step(255, 1.6, []);
        });
        assert_eq!(scene.streak_count(), 2);
        assert_eq!(scene.streak_bytes().len(), 2 * STREAK_SIZE);
        assert_eq!(scene.trail_steps()[0].end, 2);
        assert_eq!((scene.trail_steps()[1].start, scene.trail_steps()[1].end), (2, 2));
        assert!(!scene.uses_trail());
        assert_eq!(scene.trail_steps()[0].bounds, Some([0.0, 0.0, 3.0, 3.0]));
        assert_eq!(scene.trail_steps()[1].bounds, None, "no streaks");
    }

    #[test]
    fn a_streak_with_a_non_finite_point_makes_the_step_unbounded() {
        let scene = draw(|c| {
            c.trail_step(
                10,
                1.6,
                [
                    ([5.0, 5.0], [6.0, 6.0], WHITE),
                    ([1.0, f32::NAN], [3.0, 3.0], WHITE),
                ],
            );
        });
        let unbounded = [f32::NEG_INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::INFINITY];
        assert_eq!(scene.trail_steps()[0].bounds, Some(unbounded));
    }

    #[test]
    fn bitmaps_check_their_size_and_clamp_reads() {
        assert!(Bitmap::new(2, 2, vec![0; 15]).is_none());
        assert!(Bitmap::new(u32::MAX, u32::MAX, Vec::new()).is_none());
        let b = Bitmap::new(2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
        assert_eq!(b.pixel(1, 0), [5, 6, 7, 8]);
        assert_eq!(b.pixel(9, 9), [5, 6, 7, 8]);
        assert_eq!(Bitmap::new(0, 0, Vec::new()).unwrap().pixel(0, 0), [0; 4]);
    }

    #[test]
    fn images_are_queued_in_order_and_invisible_ones_skipped() {
        let bitmap = Arc::new(Bitmap::new(1, 1, vec![255; 4]).unwrap());
        let empty = Arc::new(Bitmap::new(0, 0, Vec::new()).unwrap());
        let quad = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let scene = draw(|c| {
            c.fill_circle(5.0, 5.0, 2.0, WHITE);
            c.image(7, &bitmap, quad, 0.5);
            c.image(8, &bitmap, quad, 0.0);
            c.image(9, &bitmap, quad, f32::NAN);
            c.image(10, &empty, quad, 1.0);
            c.image(11, &bitmap, quad, 3.0);
        });
        assert_eq!(scene.images().len(), 2);
        assert_eq!((scene.images()[0].key, scene.images()[0].alpha), (7, 0.5));
        assert_eq!((scene.images()[1].key, scene.images()[1].alpha), (11, 1.0));
        assert_eq!(&scene.ops()[1..], &[Op::Image(0), Op::Image(1)]);
    }

    #[test]
    fn mesh_triangles_go_to_their_list_and_bad_ones_are_dropped() {
        let corner = |x: f32| ([x, 0.0, 0.5], WHITE);
        let scene = draw(|c| {
            c.mesh_triangle(true, [corner(0.0), corner(1.0), corner(2.0)]);
            c.mesh_triangle(false, [corner(0.0), corner(1.0), corner(2.0)]);
            c.mesh_triangle(false, [corner(0.0), corner(f32::NAN), corner(2.0)]);
            c.mesh_triangle(
                true,
                [corner(0.0), ([0.0, f32::INFINITY, 0.0], WHITE), corner(2.0)],
            );
        });
        assert_eq!(
            (scene.mesh_vertex_count(true), scene.mesh_vertex_count(false)),
            (3, 3)
        );
        assert_eq!(scene.mesh_bytes(true).len(), 3 * MESH_VERTEX_SIZE);
        assert!(scene.has_mesh());
        assert!(!draw(|c| c.fill_circle(1.0, 1.0, 1.0, WHITE)).has_mesh());
    }

    #[test]
    fn a_radial_gradient_covers_its_disc_and_carries_the_stop_colours() {
        let (inner, outer) = ([255, 0, 0, 200], [0, 0, 255, 0]);
        let scene = draw(|c| c.radial_gradient(50.0, 40.0, &[(0.0, inner), (30.0, outer)]));
        assert!((area(&scene) - PI * 900.0).abs() < 15.0);
        let colours: Vec<_> = (0..scene.vertex_count() as usize)
            .map(|i| {
                let at = i * VERTEX_SIZE + 8;
                scene.vertex_bytes()[at..at + 4].to_vec()
            })
            .collect();
        assert!(colours.iter().any(|c| c == &inner.to_vec()) && colours.iter().any(|c| c == &outer.to_vec()));
        // No stops, or one, draw nothing.
        assert_eq!(draw(|c| c.radial_gradient(0.0, 0.0, &[])).vertex_count(), 0);
        assert_eq!(
            draw(|c| c.radial_gradient(0.0, 0.0, &[(5.0, inner)])).vertex_count(),
            0
        );
    }

    #[test]
    fn a_new_canvas_empties_the_scene() {
        let mut scene = draw(|c| c.fill_circle(0.0, 0.0, 5.0, WHITE));
        let mut measure = FixedMeasure;
        let _ = Canvas::new(&mut scene, &mut measure, 10.0, 10.0);
        assert_eq!((scene.vertex_count(), scene.ops().len()), (0, 0));
    }
}
