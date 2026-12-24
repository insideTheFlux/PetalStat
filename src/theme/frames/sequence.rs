//! The playing half of `reference/FrameSequenceTheme.pde`: openness follows average CPU load through a damped
//! spring, the backlight follows CPU temperature, and up to four decoded frames (the two either side of the
//! position, in each light level) are blended. Each theme differs only in its [`Spec`].

use super::decoder::{Decoder, FrameKey, Want};
use super::{data_roots, find_frames};
use crate::canvas::{Bitmap, Blend, Canvas, Point, Rgba};
use crate::snapshot::Snapshot;
use crate::theme::noise::Noise;
use crate::theme::{Frame, Theme};
use std::f32::consts::TAU;
use std::sync::Arc;

/// CPU temperature shown with the dim backlight.
const TEMP_COOL: f32 = 45.0;
/// CPU temperature shown with the bright backlight.
const TEMP_HOT: f32 = 90.0;
/// Longest time integrated in one go; longer gaps (a stall) are cut so the spring does not jump.
const MAX_DT: f32 = 1.0;
/// Layers fainter than this are not drawn.
const MIN_WEIGHT: f32 = 0.004;

/// What makes one frame theme differ from another.
#[derive(Debug, Clone, Copy)]
pub struct Spec {
    /// Settings key, e.g. `"lotus"`.
    pub id: &'static str,
    /// Label, e.g. `"Lotus"`.
    pub name: &'static str,
    /// Folder under `data/`, and the file name prefix.
    pub folder: &'static str,
    /// The frame sits on the window's bottom edge (where the stem leaves it) instead of in the middle.
    pub anchor_bottom: bool,
    /// Width over height of the frames (1 for square ones).
    pub aspect: f32,
    /// The point the flower sways about, as fractions of the frame.
    pub pivot: [f32; 2],
    /// Spring rate while opening (1/s).
    pub open_rate: f32,
    /// Spring rate while closing (1/s).
    pub close_rate: f32,
    /// Shown before the first frame decodes and when the frames are missing.
    pub fallback_background: Rgba,
    /// Maps openness (0-1) to a position in the sequence (0-1), so equal load steps give similar visible change.
    pub sequence_position: fn(f32) -> f32,
    /// Distinguishes this theme's image keys from another's.
    pub key_space: u64,
}

/// Lotus: a pink lotus, from a closed tulip-shaped bud to a full bloom that has turned to face you. 16:9 frames, rendered in
/// Blender with Cycles from a procedural model (see the `blender-lotus` script), 241 frames in two light levels.
pub const LOTUS: Spec = Spec {
    id: "lotus",
    name: "Lotus",
    folder: "lotus",
    // The backdrop is black and the flower floats in the middle of the wide frame.
    anchor_bottom: false,
    aspect: 16.0 / 9.0,
    // Sways about the middle of the flower.
    pivot: [0.5, 0.5],
    open_rate: 4.0,
    close_rate: 2.0,
    fallback_background: [0, 0, 0, 255],
    // The frames are evenly spaced along one smooth opening curve, so the load maps straight onto them.
    sequence_position: |open| open,
    key_space: 3,
};

/// Plumeria: a white frangipani with a yellow throat, from a twisted closed bud to a flat five-petal pinwheel. 16:9 frames,
/// rendered in Blender with Cycles from a procedural model, 241 frames in two light levels, bloom only on pure black.
pub const PLUMERIA: Spec = Spec {
    id: "plumeria",
    name: "Plumeria",
    folder: "plumeria",
    anchor_bottom: false,
    aspect: 16.0 / 9.0,
    // Sways about the middle of the flower.
    pivot: [0.5, 0.5],
    open_rate: 4.0,
    close_rate: 2.0,
    fallback_background: [0, 0, 0, 255],
    // The frames are evenly timed by visible change, so the load maps straight onto them.
    sequence_position: |open| open,
    key_space: 4,
};

/// The motion: filtered load, openness and its speed, and the backlight.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Motion {
    pub(crate) load: f32,
    pub(crate) open: f32,
    pub(crate) speed: f32,
    /// Weight of the bright level, `0..=1`; `None` until first set.
    pub(crate) light: Option<f32>,
}

impl Motion {
    const fn new() -> Self {
        Self {
            load: 0.0,
            open: 0.0,
            speed: 0.0,
            light: None,
        }
    }

    /// Advances the spring by `dt` seconds towards `target` load. A missing reading (`None`) holds the load.
    pub(crate) fn step(&mut self, target: Option<f32>, dt: f32, spec: &Spec) {
        if let Some(target) = target {
            // Smooth out the 200 ms sampling steps first.
            self.load += (target.clamp(0.0, 1.0) - self.load) * (1.0 - (-dt / 0.35).exp());
        }
        // A critically damped spring towards the load, quicker to open (~1.2 s) than to close (~2.5 s), as
        // real petals relax slowly.
        let w = if self.load > self.open {
            spec.open_rate
        } else {
            spec.close_rate
        };
        self.speed += (w * w * (self.load - self.open) - 2.0 * w * self.speed) * dt;
        self.speed = self.speed.clamp(-0.8, 0.8);
        self.open = (self.open + self.speed * dt).clamp(0.0, 1.0);
        if self.open == 0.0 || self.open == 1.0 {
            self.speed = 0.0;
        }
    }

    /// Integrates `dt` seconds in steps of at most 50 ms, as the original does.
    pub(crate) fn advance(&mut self, target: Option<f32>, dt: f32, spec: &Spec) {
        let dt = dt.clamp(0.0, MAX_DT);
        let steps = (dt / 0.05).ceil() as u32;
        for _ in 0..steps {
            self.step(target, dt / steps as f32, spec);
        }
    }

    /// Eases the backlight towards the temperature over a few seconds. Without a sensor it stays halfway.
    pub(crate) fn step_light(&mut self, temp_c: f32, dt: f32) {
        let target = if temp_c.is_finite() {
            ((temp_c - TEMP_COOL) / (TEMP_HOT - TEMP_COOL)).clamp(0.0, 1.0)
        } else {
            0.5
        };
        self.light = Some(match self.light {
            None => target,
            Some(light) => light + (target - light) * (1.0 - (-dt.max(0.0) / 3.0).exp()),
        });
    }
}

/// Decode width for a frame drawn `side` pixels wide: full size above 960, else the next step up.
pub(crate) fn decode_size(side: f32) -> u32 {
    if side > 960.0 {
        0
    } else if side > 640.0 {
        960
    } else if side > 400.0 {
        640
    } else {
        400
    }
}

/// A frame to draw and how much it counts.
struct Layer {
    key: FrameKey,
    bitmap: Arc<Bitmap>,
    weight: f32,
}

/// Adds a frame to the blend, merging repeats (a stand-in can serve for more than one frame) and skipping ones
/// too faint to see.
fn add_layer(layers: &mut Vec<Layer>, found: Option<(FrameKey, Arc<Bitmap>)>, weight: f32) {
    let Some((key, bitmap)) = found else { return };
    if weight < MIN_WEIGHT {
        return;
    }
    match layers.iter_mut().find(|l| l.key == key) {
        Some(layer) => layer.weight += weight,
        None => layers.push(Layer { key, bitmap, weight }),
    }
}

/// Opacity of each layer when drawn over the previous ones so that each ends up counting exactly its weight.
pub(crate) fn layer_alphas(weights: &[f32]) -> Vec<f32> {
    let mut sum = 0.0;
    weights
        .iter()
        .map(|w| {
            sum += w;
            if sum > 0.0 { w / sum } else { 0.0 }
        })
        .collect()
}

fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let m = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    [m(a[0], b[0]), m(a[1], b[1]), m(a[2], b[2]), m(a[3], b[3])]
}

/// The flat colour the render's backdrop fades to at the frame's edge, sampled near three corners.
pub(crate) fn backdrop_color(b: &Bitmap) -> Rgba {
    let (r, bottom) = (b.width.saturating_sub(5), b.height.saturating_sub(5));
    let top = mix(b.pixel(4, 4), b.pixel(r, 4), 0.5);
    let mut c = mix(top, b.pixel(r, bottom), 0.33);
    c[3] = 255;
    c
}

/// A theme played from frames.
pub struct FrameSequenceTheme {
    spec: Spec,
    decoder: Option<Decoder>,
    motion: Motion,
    /// Direction of motion last seen: `1` opening, `-1` closing.
    dir: i64,
    /// Animation time in seconds (stops while paused).
    time: f32,
    background: Option<Rgba>,
    noise: Noise,
    /// Latest CPU temperature, for the legend.
    temp_c: f32,
    /// Where to look for `data/`; `None` = the usual places ([`data_roots`]).
    roots: Option<Vec<std::path::PathBuf>>,
}

impl FrameSequenceTheme {
    /// A theme for `spec`. Nothing is loaded until [`Theme::start`].
    pub fn new(spec: Spec) -> Self {
        Self {
            spec,
            decoder: None,
            motion: Motion::new(),
            dir: 1,
            time: 0.0,
            background: None,
            noise: Noise::new(spec.key_space),
            temp_c: f32::NAN,
            roots: None,
        }
    }

    /// A theme for `spec` that looks for its frames under `roots` only.
    pub fn with_roots(spec: Spec, roots: Vec<std::path::PathBuf>) -> Self {
        Self {
            roots: Some(roots),
            ..Self::new(spec)
        }
    }

    fn image_key(key_space: u64, key: FrameKey, size: u32) -> u64 {
        (key_space << 48) | (u64::from(size) << 24) | ((key.level as u64) << 20) | key.index as u64
    }

    fn fill(canvas: &mut Canvas<'_>, color: Rgba) {
        let (w, h) = (canvas.width(), canvas.height());
        canvas.set_blend(Blend::Alpha);
        canvas.quad([0.0, 0.0], [w, 0.0], [w, h], [0.0, h], color);
    }

    fn draw_missing(&self, canvas: &mut Canvas<'_>) {
        Self::fill(canvas, self.spec.fallback_background);
        let (w, h) = (canvas.width(), canvas.height());
        let k = w.min(h) / 820.0;
        let title = format!("{} frames not found", self.spec.name);
        canvas.text_centered(
            &title,
            w / 2.0,
            h / 2.0 - 18.0 * k,
            (22.0 * k).max(11.0),
            [255, 255, 255, 210],
        );
        let hint = format!(
            "Put them in data{}{} next to petalstat{}",
            std::path::MAIN_SEPARATOR,
            self.spec.folder,
            std::env::consts::EXE_SUFFIX
        );
        canvas.text_centered(
            &hint,
            w / 2.0,
            h / 2.0 + 16.0 * k,
            (15.0 * k).max(9.0),
            [255, 255, 255, 150],
        );
    }

    /// Blends the frame's edges into the background where the window is wider or taller than the frame.
    fn fade_edges(canvas: &mut Canvas<'_>, x: f32, y: f32, w: f32, h: f32, bg: Rgba) {
        let height = canvas.height();
        let f = w.min(h) * 0.06;
        let clear = [bg[0], bg[1], bg[2], 0];
        canvas.set_blend(Blend::Alpha);
        let mut quad = |a: (Point, Rgba), b: (Point, Rgba), c: (Point, Rgba), d: (Point, Rgba)| {
            canvas.triangle(a, b, c);
            canvas.triangle(a, c, d);
        };
        if x > 0.5 {
            quad(
                ([x - 2.0, y - 2.0], bg),
                ([x + f, y - 2.0], clear),
                ([x + f, height], clear),
                ([x - 2.0, height], bg),
            );
            let r = x + w;
            quad(
                ([r - f, y - 2.0], clear),
                ([r + 2.0, y - 2.0], bg),
                ([r + 2.0, height], bg),
                ([r - f, height], clear),
            );
        }
        if y > 0.5 {
            let r = x + w + 2.0;
            quad(
                ([x - 2.0, y - 2.0], bg),
                ([r, y - 2.0], bg),
                ([r, y + f], clear),
                ([x - 2.0, y + f], clear),
            );
        }
        if y + h < height - 0.5 {
            let (r, b) = (x + w + 2.0, y + h);
            quad(
                ([x - 2.0, b - f], clear),
                ([r, b - f], clear),
                ([r, height], bg),
                ([x - 2.0, height], bg),
            );
        }
    }

    /// Advances the motion for this frame.
    fn animate(&mut self, snapshot: &Snapshot, dt: f32, paused: bool) {
        if !paused {
            self.motion.advance(snapshot.mean_usage(), dt, &self.spec);
            self.time += dt;
        }
        if !paused || self.motion.light.is_none() {
            self.motion.step_light(snapshot.temp_c, dt);
        }
        if self.motion.speed.abs() > 0.01 {
            self.dir = if self.motion.speed > 0.0 { 1 } else { -1 };
        }
        self.temp_c = snapshot.temp_c;
    }
}

impl Theme for FrameSequenceTheme {
    fn id(&self) -> &'static str {
        self.spec.id
    }

    fn name(&self) -> &'static str {
        self.spec.name
    }

    fn start(&mut self) {
        let roots = self.roots.clone().unwrap_or_else(data_roots);
        self.decoder = Some(Decoder::start(find_frames(&roots, self.spec.folder)));
        self.motion.light = None;
        self.background = None;
    }

    fn stop(&mut self) {
        // Dropping the decoder stops its threads and frees the decoded frames.
        self.decoder = None;
    }

    fn set_suspended(&mut self, suspended: bool) {
        if let Some(d) = &self.decoder {
            d.set_suspended(suspended);
        }
    }

    fn draw(&mut self, frame: &Frame<'_>, canvas: &mut Canvas<'_>) {
        let dt = frame.ticks as f32 / crate::theme::TICK_HZ as f32;
        let n = self.decoder.as_ref().map_or(0, Decoder::len);
        if n == 0 {
            // Nothing to play: the flower stays shut, as in the original.
            self.temp_c = frame.snapshot.temp_c;
            self.draw_missing(canvas);
            return;
        }
        self.animate(frame.snapshot, dt, frame.paused);
        let Some(decoder) = self.decoder.as_mut() else {
            return;
        };
        let light = self.motion.light.unwrap_or(0.5);
        // Fit the frame inside the window, keeping its shape.
        let (width, height) = (canvas.width(), canvas.height());
        let aspect = self.spec.aspect;
        let (fw, fh) = if width / height > aspect {
            (height * aspect, height)
        } else {
            (width, width / aspect)
        };
        let size = decode_size(fw);
        let pos = (self.spec.sequence_position)(self.motion.open) * (n - 1) as f32;
        decoder.request(
            Want {
                pos,
                dir: self.dir,
                light,
                paused: frame.paused,
            },
            size,
        );

        // Up to four layers: the frames either side of the position, in each visible light level.
        let i0 = (pos.floor().max(0.0) as usize).min(n - 1);
        let i1 = (i0 + 1).min(n - 1);
        let f = pos - i0 as f32;
        let single = decoder.single_level();
        let mut layers: Vec<Layer> = Vec::with_capacity(4);
        for level in 0..2 {
            let visible = if single {
                level == 0
            } else if level == 0 {
                light < 0.995
            } else {
                light > 0.005
            };
            if !visible {
                continue;
            }
            let lw = if single {
                1.0
            } else if level == 0 {
                1.0 - light
            } else {
                light
            };
            add_layer(&mut layers, decoder.frame(level, i0, pos), lw * (1.0 - f));
            add_layer(&mut layers, decoder.frame(level, i1, pos), lw * f);
        }
        if self.background.is_none() {
            self.background = layers.first().map(|l| backdrop_color(&l.bitmap));
        }
        let bg = self.background.unwrap_or(self.spec.fallback_background);
        Self::fill(canvas, bg);
        if layers.is_empty() {
            // The first frames are still decoding.
            return;
        }

        let x = (width - fw) / 2.0;
        let y = if self.spec.anchor_bottom {
            height - fh
        } else {
            (height - fh) / 2.0
        };
        // A slight sway about the pivot and a slow breath keep it alive at a steady load.
        let t = self.time;
        let sway = (self.noise.sample(t * 0.12, 7.3, 0.0) - 0.5) * 0.8_f32.to_radians();
        let breathe = 1.0 + 0.004 * (t * TAU / 6.5).sin();
        let pivot = [x + fw * self.spec.pivot[0], y + fh * self.spec.pivot[1]];
        let (sin, cos) = sway.sin_cos();
        let place = |p: Point| {
            let (dx, dy) = ((p[0] - pivot[0]) * breathe, (p[1] - pivot[1]) * breathe);
            [pivot[0] + dx * cos - dy * sin, pivot[1] + dx * sin + dy * cos]
        };
        let corners = [
            place([x, y]),
            place([x + fw, y]),
            place([x + fw, y + fh]),
            place([x, y + fh]),
        ];
        let weights: Vec<f32> = layers.iter().map(|l| l.weight).collect();
        for (layer, alpha) in layers.iter().zip(layer_alphas(&weights)) {
            canvas.image(
                Self::image_key(self.spec.key_space, layer.key, size),
                &layer.bitmap,
                corners,
                alpha,
            );
        }
        Self::fade_edges(canvas, x, y, fw, fh, bg);
        decoder.evict();
    }

    fn legend(&self) -> String {
        let temp = if self.temp_c.is_finite() {
            format!("{:.0}°C", self.temp_c)
        } else {
            String::from("no sensor")
        };
        format!(
            "openness = average CPU · {:.0}% · light = CPU temp · {temp}",
            (self.motion.open * 100.0).round()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square, bottom-anchored frame theme (what Poppy was), kept so the layout code for that shape stays tested.
    const BOTTOM_SQUARE: Spec = Spec {
        id: "square",
        name: "Square",
        folder: "square",
        anchor_bottom: true,
        aspect: 1.0,
        pivot: [0.05, 1.0],
        open_rate: 4.0,
        close_rate: 2.0,
        fallback_background: [4, 14, 13, 255],
        sequence_position: |open| open.powf(1.3),
        key_space: 1,
    };

    #[test]
    fn the_spring_opens_quicker_than_it_closes_and_stays_in_range() {
        let mut m = Motion::new();
        let mut t = 0.0;
        while m.open < 0.9 && t < 10.0 {
            m.advance(Some(1.0), 1.0 / 60.0, &LOTUS);
            t += 1.0 / 60.0;
        }
        let opening = t;
        assert!((0.8..2.5).contains(&opening), "{opening}");
        for _ in 0..600 {
            m.advance(Some(1.0), 1.0 / 60.0, &LOTUS);
        }
        assert!(m.open > 0.999 && m.speed.abs() < 1e-4, "{m:?}");
        let mut t = 0.0;
        while m.open > 0.1 && t < 10.0 {
            m.advance(Some(0.0), 1.0 / 60.0, &LOTUS);
            t += 1.0 / 60.0;
        }
        assert!(t > opening * 1.3, "closing {t} vs opening {opening}");
        // A huge stall is cut to one second; a missing reading holds the load.
        let before = m;
        m.advance(None, 0.0, &LOTUS);
        assert_eq!(m, before);
        m.advance(Some(1.0), 1.0e9, &LOTUS);
        assert!(m.open.is_finite() && m.speed.abs() <= 0.8);
    }

    #[test]
    fn backlight_follows_temperature_and_waits_halfway_without_a_sensor() {
        let mut m = Motion::new();
        m.step_light(f32::NAN, 0.0);
        assert_eq!(m.light, Some(0.5));
        let mut hot = Motion::new();
        hot.step_light(95.0, 0.0);
        assert_eq!(hot.light, Some(1.0));
        let mut warm = Motion::new();
        warm.step_light(45.0, 0.0);
        warm.step_light(67.5, 3.0);
        // One time constant: 63 % of the way to 0.5.
        assert!((warm.light.unwrap() - 0.5 * (1.0 - (-1.0f32).exp())).abs() < 1e-5);
    }

    #[test]
    fn sequence_mappings_cover_the_whole_range() {
        for spec in [LOTUS, PLUMERIA, BOTTOM_SQUARE] {
            let p = spec.sequence_position;
            assert!(p(0.0).abs() < 1e-6 && (p(1.0) - 1.0).abs() < 1e-5);
            let mut last = -1.0;
            for k in 0..=100 {
                let v = p(k as f32 / 100.0);
                assert!(
                    (0.0..=1.0).contains(&v) && v >= last - 1e-6,
                    "{} not rising at {k}",
                    spec.id
                );
                last = v;
            }
        }
        // Lotus maps the load straight onto its evenly spaced frames.
        let l = LOTUS.sequence_position;
        assert!((l(0.25) - 0.25).abs() < 1e-6 && (l(0.75) - 0.75).abs() < 1e-6);
    }

    #[test]
    fn the_frame_themes_do_not_share_ids_folders_or_key_spaces() {
        let (a, b) = (LOTUS, PLUMERIA);
        assert!(a.id != b.id && a.folder != b.folder && a.key_space != b.key_space);
    }

    #[test]
    fn decode_size_steps_with_the_window() {
        assert_eq!(decode_size(1440.0), 0);
        assert_eq!(decode_size(961.0), 0);
        assert_eq!(decode_size(820.0), 960);
        assert_eq!(decode_size(500.0), 640);
        assert_eq!(decode_size(200.0), 400);
    }

    #[test]
    fn layers_count_exactly_their_weight() {
        assert_eq!(layer_alphas(&[0.6, 0.4]), vec![1.0, 0.4]);
        let a = layer_alphas(&[0.25, 0.25, 0.25, 0.25]);
        assert_eq!(a, vec![1.0, 0.5, 1.0 / 3.0, 0.25]);
        // Composite the weights the way the GPU does: each layer's share must equal its weight.
        let mut shares = [0.0f32; 4];
        for (i, alpha) in a.iter().enumerate() {
            for s in shares.iter_mut().take(i) {
                *s *= 1.0 - alpha;
            }
            shares[i] = *alpha;
        }
        assert!(shares.iter().all(|s| (s - 0.25).abs() < 1e-6));
        assert_eq!(layer_alphas(&[0.0]), vec![0.0]);
    }

    #[test]
    fn repeated_frames_merge_and_faint_ones_are_skipped() {
        let b = Arc::new(Bitmap::new(1, 1, vec![0; 4]).unwrap());
        let k = |index| FrameKey { level: 0, index };
        let mut layers = Vec::new();
        add_layer(&mut layers, Some((k(3), Arc::clone(&b))), 0.5);
        add_layer(&mut layers, Some((k(3), Arc::clone(&b))), 0.25);
        add_layer(&mut layers, Some((k(4), Arc::clone(&b))), 0.001);
        add_layer(&mut layers, None, 0.5);
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].weight, 0.75);
    }

    use crate::canvas::{FixedMeasure, Op, Scene};
    use crate::topology::{CoreId, Topology};

    /// Writes `count` frames per level, each a flat colour, under a fresh root; returns the root.
    fn write_frames(name: &str, folder: &str, count: usize) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("petalstat-seq-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for level in ["dim", "bright"] {
            let dir = root.join(folder).join(level);
            std::fs::create_dir_all(&dir).unwrap();
            for i in 0..count {
                let rgb: Vec<u8> = (0..32 * 32).flat_map(|_| [20, 40, (i * 10) as u8]).collect();
                let path = dir.join(format!("{folder}_{i:03}.jpg"));
                image::save_buffer(&path, &rgb, 32, 32, image::ExtendedColorType::Rgb8).unwrap();
            }
        }
        root
    }

    fn texts(scene: &Scene) -> Vec<&str> {
        scene.texts().iter().map(|t| t.text.as_str()).collect()
    }

    #[test]
    fn plays_decoded_frames_with_backdrop_and_edge_fades() {
        let root = write_frames("play", "square", 6);
        let topology = Topology::from_cores(&[CoreId { package: 0, core: 0 }], "x");
        let mut snapshot = Snapshot::empty(1);
        snapshot.usage = vec![0.0];
        let mut theme = FrameSequenceTheme::with_roots(BOTTOM_SQUARE, vec![root.clone()]);
        theme.start();
        let (mut scene, mut measure) = (Scene::default(), FixedMeasure);
        let start = std::time::Instant::now();
        let mut images = 0;
        while images == 0 && start.elapsed() < std::time::Duration::from_secs(10) {
            let frame = Frame {
                topology: &topology,
                snapshot: &snapshot,
                compact: false,
                ticks: 1,
                paused: false,
            };
            // A wide window: the frame sits at the bottom, centred, with fades on its sides.
            theme.draw(&frame, &mut Canvas::new(&mut scene, &mut measure, 1200.0, 800.0));
            images = scene.images().len();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(images >= 1, "no frame was decoded in time");
        // Idle, no temperature: openness 0 (frame 0) with the light half way: both levels show.
        assert!(scene.images().len() <= 4);
        let first = &scene.images()[0];
        // Full alpha for the first layer; the frame fills the window's height, centred sideways (give or take
        // the sway and breath).
        assert_eq!(first.alpha, 1.0);
        let [tl, _, br, _] = first.corners;
        assert!(
            (tl[0] - 200.0).abs() < 8.0 && (br[0] - 1000.0).abs() < 8.0,
            "{tl:?} {br:?}"
        );
        assert!((br[1] - 800.0).abs() < 8.0);
        // Backdrop first, then the image(s), then the edge fades.
        assert!(matches!(scene.ops()[0], Op::Shapes { .. }));
        assert!(matches!(scene.ops()[1], Op::Image(0)));
        assert!(matches!(scene.ops().last(), Some(Op::Shapes { .. })));
        assert!(
            theme
                .legend()
                .starts_with("openness = average CPU · 0% · light = CPU temp · no sensor")
        );
        theme.stop();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_frames_say_so_instead_of_drawing_nothing() {
        let topology = Topology::from_cores(&[CoreId { package: 0, core: 0 }], "x");
        let snapshot = Snapshot::empty(1);
        let mut theme =
            FrameSequenceTheme::with_roots(LOTUS, vec![std::env::temp_dir().join("no-such-root")]);
        theme.start();
        let (mut scene, mut measure) = (Scene::default(), FixedMeasure);
        let frame = Frame {
            topology: &topology,
            snapshot: &snapshot,
            compact: false,
            ticks: 1,
            paused: false,
        };
        theme.draw(&frame, &mut Canvas::new(&mut scene, &mut measure, 820.0, 820.0));
        let hint = if cfg!(windows) {
            "Put them in data\\lotus next to petalstat.exe"
        } else {
            "Put them in data/lotus next to petalstat"
        };
        assert_eq!(texts(&scene), vec!["Lotus frames not found", hint]);
        assert!(scene.images().is_empty());
        assert!(theme.legend().starts_with("openness = average CPU · 0%"));
    }

    #[test]
    fn backdrop_colour_comes_from_the_corners() {
        let mut rgba = vec![0u8; 16 * 16 * 4];
        for px in rgba.chunks_mut(4) {
            px.copy_from_slice(&[10, 20, 30, 255]);
        }
        let b = Bitmap::new(16, 16, rgba).unwrap();
        assert_eq!(backdrop_color(&b), [10, 20, 30, 255]);
        let tiny = Bitmap::new(1, 1, vec![5, 6, 7, 0]).unwrap();
        assert_eq!(backdrop_color(&tiny), [5, 6, 7, 255]);
    }
}
