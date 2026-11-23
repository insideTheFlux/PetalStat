//! Headless rendering for `CPU_BLOOM_SNAPSHOT` and `CPU_BLOOM_RECORD`: draw to a texture, read the pixels back.
//! No window and nothing on screen. The software (fallback) adapter is tried first so tests and snapshots stay off the GPU.

use crate::canvas::Canvas;
use crate::hud::Hud;
use crate::render::{self, Renderer, Target};
use crate::session::Session;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Texture format used offscreen (non-sRGB, like the window surface, so values match 1:1).
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// How long a readback may block before it is reported as a failure instead of hanging.
const READBACK_TIMEOUT: Duration = Duration::from_secs(10);

/// A decoded frame: tightly packed RGBA8.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes, RGBA.
    pub rgba: Vec<u8>,
}

/// A device that renders without a window.
pub struct Offscreen {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
    /// Name of the adapter in use, for logs.
    pub adapter_name: String,
}

impl Offscreen {
    /// Opens an adapter, preferring the software one. `allow_hardware` lets it fall back to a real GPU.
    pub fn new(allow_hardware: bool) -> Result<Self, String> {
        let instance = wgpu::Instance::default();
        let request = |fallback: bool| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                force_fallback_adapter: fallback,
                ..Default::default()
            }))
        };
        let adapter = match request(true) {
            Ok(a) => a,
            Err(_) if allow_hardware => request(false).map_err(|e| format!("no adapter: {e}"))?,
            Err(e) => return Err(format!("no software adapter: {e}")),
        };
        let adapter_name = adapter.get_info().name;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&render::device_descriptor(&adapter)))
                .map_err(|e| format!("device: {e}"))?;
        let samples = render::sample_count(&adapter, FORMAT);
        let renderer = Renderer::new(&device, &queue, FORMAT, samples, crate::text::Fonts::new());
        Ok(Self {
            device,
            queue,
            renderer,
            adapter_name,
        })
    }

    /// Name of the HUD font family in use.
    pub fn font_family(&self) -> &'static str {
        self.renderer.font_family()
    }

    /// Samples per pixel in use (1 = no anti-aliasing).
    pub fn samples(&self) -> u32 {
        self.renderer.samples()
    }

    /// Starts the interface layer (menu, buttons) for the next [`Offscreen::render`] of the same size.
    pub fn ui_canvas(&mut self, width: u32, height: u32) -> Canvas<'_> {
        self.renderer.ui_canvas(width, height)
    }

    /// Starts the theme's drawing for the next [`Offscreen::render`] of the same size.
    pub fn canvas(&mut self, width: u32, height: u32) -> Canvas<'_> {
        self.renderer.canvas(width, height)
    }

    /// Renders one frame (what was drawn into the canvas, then the HUD) and reads it back. `hud` is `None`
    /// for a frame without the HUD.
    pub fn render(&mut self, width: u32, height: u32, hud: Option<&Hud>) -> Result<Frame, String> {
        if width == 0 || height == 0 || width > 8192 || height > 8192 {
            return Err(format!("unsupported size {width}x{height}"));
        }
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("offscreen"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let target = Target {
            view: &view,
            width,
            height,
        };
        self.renderer.draw(&self.device, &self.queue, &target, hud)?;
        read_texture(&self.device, &self.queue, &texture, width, height)
    }
}

/// Copies a 4-bytes-per-pixel texture (with `COPY_SRC` usage) to the CPU. The bytes come back in the texture's
/// own channel order. Blocks until the GPU is done, for at most [`READBACK_TIMEOUT`].
pub(crate) fn read_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
) -> Result<Frame, String> {
    let padded_row =
        (width * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: u64::from(padded_row) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_row),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit(Some(encoder.finish()));

    let (tx, rx) = std::sync::mpsc::channel();
    buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(READBACK_TIMEOUT),
        })
        .map_err(|e| format!("readback: {e}"))?;
    rx.recv_timeout(READBACK_TIMEOUT)
        .map_err(|e| format!("readback: {e}"))?
        .map_err(|e| format!("readback: {e}"))?;
    let mapped = buffer
        .slice(..)
        .get_mapped_range()
        .map_err(|e| format!("readback: {e}"))?;
    let row_bytes = (width * 4) as usize;
    let mut rgba = Vec::with_capacity(row_bytes * height as usize);
    for row in mapped.chunks(padded_row as usize).take(height as usize) {
        rgba.extend_from_slice(&row[..row_bytes]);
    }
    drop(mapped);
    buffer.unmap();
    Ok(Frame { width, height, rgba })
}

/// Saves a frame as PNG.
pub fn save_png(frame: &Frame, path: &Path) -> Result<(), String> {
    image::save_buffer(
        path,
        &frame.rgba,
        frame.width,
        frame.height,
        image::ExtendedColorType::Rgba8,
    )
    .map_err(|e| format!("{}: {e}", path.display()))
}

/// Saves a frame as JPEG (alpha dropped).
pub fn save_jpeg(frame: &Frame, path: &Path) -> Result<(), String> {
    let rgb: Vec<u8> = frame
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    image::save_buffer(
        path,
        &rgb,
        frame.width,
        frame.height,
        image::ExtendedColorType::Rgb8,
    )
    .map_err(|e| format!("{}: {e}", path.display()))
}

/// How long `CPU_BLOOM_SNAPSHOT` runs before it saves, as the original does: long enough for the readings to
/// arrive, the petals to settle and the particle trails to build up.
pub const SNAPSHOT_WARMUP: Duration = Duration::from_secs(8);

/// `CPU_BLOOM_SNAPSHOT`: animate in real time for `warmup`, then save the next frame. Returns the frames per
/// second over the warm-up and the name of the graphics adapter that drew it.
pub fn snapshot(
    path: &Path,
    width: u32,
    height: u32,
    theme_id: &str,
    warmup: Duration,
) -> Result<(f64, String), String> {
    let mut session = Session::start(theme_id);
    let mut gfx = Offscreen::new(true)?;
    let start = Instant::now();
    let mut last = start;
    let mut frames = 0u32;
    while start.elapsed() < warmup {
        let now = Instant::now();
        session.draw_theme(&mut gfx.canvas(width, height), now.duration_since(last));
        last = now;
        let hud = session.hud();
        gfx.render(width, height, hud.as_ref())?;
        frames += 1;
        session.fps = (f64::from(frames) / start.elapsed().as_secs_f64().max(1e-9)) as f32;
    }
    let fps = f64::from(frames) / start.elapsed().as_secs_f64().max(1e-9);
    let now = Instant::now();
    session.draw_theme(&mut gfx.canvas(width, height), now.duration_since(last));
    let hud = session.hud();
    let frame = gfx.render(width, height, hud.as_ref())?;
    save_png(&frame, path)?;
    Ok((fps, gfx.adapter_name.clone()))
}

/// `CPU_BLOOM_RECORD`: a JPEG every 100 ms for 15 s (150 frames) into `dir`, in real time so the sampler's
/// readings (and any `CPU_BLOOM_FAKE_LOAD` schedule) move as they would on screen. Returns the files written.
pub fn record(dir: &Path, width: u32, height: u32, theme_id: &str) -> Result<Vec<PathBuf>, String> {
    const FRAMES: u32 = 150;
    const STEP: Duration = Duration::from_millis(100);
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut session = Session::start(theme_id);
    let mut last = Instant::now();
    let mut gfx = Offscreen::new(true)?;
    let start = Instant::now();
    let mut written = Vec::new();
    for i in 0..FRAMES {
        if let Some(wait) = (STEP * i).checked_sub(start.elapsed()) {
            std::thread::sleep(wait);
        }
        let now = Instant::now();
        session.draw_theme(&mut gfx.canvas(width, height), now.duration_since(last));
        last = now;
        let hud = session.hud();
        let frame = gfx.render(width, height, hud.as_ref())?;
        let path = dir.join(format!("frame_{:05}ms.jpg", i * 100));
        save_jpeg(&frame, &path)?;
        written.push(path);
    }
    Ok(written)
}

/// Tests that draw on the software adapter take turns, one graphics device at a time: Windows' software renderer
/// (WARP, `d3d10warp.dll`) once crashed with an access violation while several test threads drew at the same time
/// (2026-11-12, after many clean runs). Hold the guard for the whole test.
#[cfg(test)]
pub(crate) fn software_gpu_turn() -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hud::{self, Input};
    use crate::snapshot::Snapshot;
    use crate::topology::{CoreId, Topology};

    /// Software adapter only: these tests skip (with a note) where none exists, and never use a real GPU.
    fn software() -> Option<Offscreen> {
        match Offscreen::new(false) {
            Ok(g) => Some(g),
            Err(e) => {
                eprintln!("skipping: {e}");
                None
            }
        }
    }

    /// A HUD whose text is fully transparent: only its panel shows.
    fn invisible_hud() -> Hud {
        let line = |text: &str| hud::Line {
            text: text.to_string(),
            color: [0; 4],
        };
        Hud {
            title: line("x"),
            lines: vec![line("MMMMMMMMMMMMMMMMMMMM"); 6],
            help: line("x"),
        }
    }

    fn sample_hud() -> Hud {
        let topology = Topology::from_cores(&[CoreId { package: 0, core: 0 }; 2], "Test CPU");
        let snapshot = Snapshot::empty(2);
        hud::build(&Input {
            topology: &topology,
            snapshot: &snapshot,
            theme_name: "Bloom",
            legend: "",
            theme_keys: "",
            fps: 60.0,
            paused: false,
            always_on_top: false,
        })
    }

    #[test]
    fn frame_without_hud_is_the_background_colour() {
        let _turn = software_gpu_turn();
        let Some(mut gfx) = software() else { return };
        let f = gfx.render(37, 5, None).unwrap();
        assert_eq!((f.width, f.height), (37, 5));
        assert_eq!(f.rgba.len(), 37 * 5 * 4);
        for px in f.rgba.as_chunks::<4>().0 {
            assert_eq!(px, &[9, 10, 18, 255]);
        }
    }

    #[test]
    fn hud_draws_a_panel_and_bright_text() {
        let _turn = software_gpu_turn();
        let Some(mut gfx) = software() else { return };
        let f = gfx.render(820, 820, Some(&sample_hud())).unwrap();
        let px = |x: usize, y: usize| &f.rgba[(y * 820 + x) * 4..(y * 820 + x) * 4 + 4];
        // Far from the HUD: untouched background.
        assert_eq!(px(700, 400), [9, 10, 18, 255]);
        // Inside the panel, away from the text: darker than the background (HSB 232/50/5 at 72 %).
        assert_eq!(px(14, 30), [7, 8, 14, 255]);
        // The panel's corner is rounded: its very corner pixel is still background.
        assert_eq!(px(8, 6), [9, 10, 18, 255]);
        // Text is drawn: some pixel in the title row is close to white.
        let bright = (22..48).any(|y| (24..200).any(|x| px(x, y)[0] > 200));
        assert!(bright, "no bright text pixels in the title area");
        // And the key help along the bottom edge.
        let bright = (770..800).any(|y| (24..400).any(|x| px(x, y)[0] > 100));
        assert!(bright, "no text pixels in the key help area");
    }

    fn pixel(f: &Frame, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * f.width + x) * 4) as usize;
        [f.rgba[at], f.rgba[at + 1], f.rgba[at + 2], f.rgba[at + 3]]
    }

    #[test]
    fn canvas_shapes_are_drawn_blended_and_cleared_for_the_next_frame() {
        use crate::canvas::Blend;
        let _turn = software_gpu_turn();
        let Some(mut gfx) = software() else { return };
        {
            let mut c = gfx.canvas(100, 60);
            c.fill_circle(30.5, 30.0, 20.0, [255, 0, 0, 255]);
            // Half-transparent white over the background (9, 10, 18): about half way to white.
            c.rounded_rect(75.0, 15.0, 30.0, 20.0, 4.0, [255, 255, 255, 128]);
            // Additive: the background plus 100 * (51 / 255) = 20 per channel.
            c.set_blend(Blend::Add);
            c.rounded_rect(75.0, 45.0, 30.0, 20.0, 4.0, [100, 100, 100, 51]);
        }
        let f = gfx.render(100, 60, None).unwrap();
        assert_eq!(pixel(&f, 30, 30), [255, 0, 0, 255]);
        assert_eq!(pixel(&f, 2, 2), [9, 10, 18, 255]);
        let half = pixel(&f, 75, 15);
        assert!(
            (131..=134).contains(&half[0]) && (135..=138).contains(&half[2]),
            "{half:?}"
        );
        assert_eq!(half[3], 255);
        assert_eq!(pixel(&f, 75, 45), [29, 30, 38, 255]);
        if gfx.samples() > 1 {
            // The circle's edge at x = 50.5 cuts through a pixel: neither full red nor plain background.
            let edge = pixel(&f, 50, 30);
            let near = [pixel(&f, 49, 30), edge, pixel(&f, 50, 31)];
            assert!(
                near.iter().any(|p| p[0] > 20 && p[0] < 250),
                "no soft edge: {near:?}"
            );
        }
        // Nothing is carried over into the next frame.
        let empty = gfx.render(100, 60, None).unwrap();
        assert_eq!(pixel(&empty, 30, 30), [9, 10, 18, 255]);
    }

    #[test]
    fn the_trail_layer_keeps_streaks_fades_them_and_adds_them_to_the_frame() {
        use crate::canvas::Blend;
        let _turn = software_gpu_turn();
        let Some(mut gfx) = software() else { return };
        let streak = ([10.0, 20.0], [60.0, 20.0], [200, 100, 50, 255]);
        let frame = |gfx: &mut Offscreen, steps: &[(u8, bool)]| {
            {
                let mut c = gfx.canvas(80, 40);
                for &(fade, with_streak) in steps {
                    c.trail_step(fade, 4.0, with_streak.then_some(streak));
                }
                // The trail goes under an opaque square on the right.
                c.trail();
                c.set_blend(Blend::Alpha);
                c.quad(
                    [50.0, 10.0],
                    [70.0, 10.0],
                    [70.0, 30.0],
                    [50.0, 30.0],
                    [0, 0, 255, 255],
                );
            }
            gfx.render(80, 40, None).unwrap()
        };
        // Background (9, 10, 18) plus the streak.
        let f = frame(&mut gfx, &[(10, true)]);
        assert_eq!(pixel(&f, 30, 20), [209, 110, 68, 255]);
        assert_eq!(pixel(&f, 30, 5), [9, 10, 18, 255]);
        assert_eq!(
            pixel(&f, 60, 20),
            [0, 0, 255, 255],
            "the square is above the layer"
        );
        // Three fading steps later: 30 less per channel. Nothing drawn this frame still shows the layer.
        let f = frame(&mut gfx, &[(10, false), (10, false), (10, false)]);
        assert_eq!(pixel(&f, 30, 20), [179, 80, 38, 255]);
        let f = frame(&mut gfx, &[]);
        assert_eq!(pixel(&f, 30, 20), [179, 80, 38, 255], "paused: the layer is kept");
        // A full fade wipes it.
        let f = frame(&mut gfx, &[(255, false)]);
        assert_eq!(pixel(&f, 30, 20), [9, 10, 18, 255]);
        // A frame without the layer frees it; the next one starts black.
        gfx.render(80, 40, None).unwrap();
        let f = frame(&mut gfx, &[]);
        assert_eq!(pixel(&f, 30, 20), [9, 10, 18, 255]);
    }

    #[test]
    fn a_thin_streak_fades_per_sample_so_its_tail_lasts() {
        // A 1 px streak on a pixel boundary covers half the samples of the pixels on either side. The fade
        // subtracts per sample and empty samples stay at zero, so such a pixel loses only half the fade per step.
        // Keeping the layer one value per pixel instead (tried 2026-11-12 to save GPU memory) takes the whole fade
        // off every step and the particles' tails die up to four times sooner.
        let _turn = software_gpu_turn();
        let Some(mut gfx) = software() else { return };
        if gfx.samples() != 4 {
            return;
        }
        let frame = |gfx: &mut Offscreen, steps: &[(u8, bool)]| {
            {
                let mut c = gfx.canvas(80, 40);
                for &(fade, with_streak) in steps {
                    let streak = ([10.0, 20.0], [60.0, 20.0], [200, 0, 0, 255]);
                    c.trail_step(fade, 1.0, with_streak.then_some(streak));
                }
                c.trail();
            }
            gfx.render(80, 40, None).unwrap()
        };
        // Half of 200 on the background's 9.
        let f = frame(&mut gfx, &[(0, true)]);
        assert_eq!(pixel(&f, 30, 20)[0], 109);
        // Three fades of 10: per sample 200 -> 170, so half of it is 85 (per pixel it would be 100 - 30 = 70).
        let f = frame(&mut gfx, &[(10, false), (10, false), (10, false)]);
        assert_eq!(pixel(&f, 30, 20)[0], 94);
    }

    #[test]
    fn limiting_the_trail_to_where_it_can_be_lit_changes_no_pixel() {
        use crate::canvas::Blend;
        let _turn = software_gpu_turn();
        let (Some(mut bounded), Some(mut whole)) = (software(), software()) else {
            return;
        };
        whole.renderer.set_trail_bounded(false);
        // xorshift: the same streaks for both renderers.
        let mut seed = 0x2545_f491_u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let (mut limited, mut skipped) = (false, false);
        for frame in 0..90u32 {
            // A resize part way: the new layer starts black.
            let (w, h) = if frame < 45 { (96, 64) } else { (80, 72) };
            let steps = [1, 1, 2, 0, 1][frame as usize % 5];
            let mut plan = Vec::new();
            for _ in 0..steps {
                let fade = match frame {
                    20 => 255,
                    30..=33 => 0,
                    _ => 10,
                };
                // No streaks for a long stretch: the layer fades to black.
                let count = if (50..85).contains(&frame) { 0 } else { next() % 4 };
                let weight = [1.0, 1.6, 4.0][(next() % 3) as usize];
                // Mostly in the middle; every seventh frame anywhere, past the edges too.
                let anywhere = frame % 7 == 0;
                let streaks: Vec<_> = (0..count)
                    .map(|_| {
                        let mut at = |size: u32| {
                            if anywhere {
                                (next() % (size + 20)) as f32 - 10.0
                            } else {
                                (size / 3 + next() % (size / 3)) as f32 + 0.5
                            }
                        };
                        let from = [at(w), at(h)];
                        let to = [
                            from[0] + (next() % 13) as f32 - 6.0,
                            from[1] + (next() % 13) as f32 - 6.0,
                        ];
                        (from, to, [(next() % 256) as u8, 120, 200, 255])
                    })
                    .collect();
                plan.push((fade, weight, streaks));
            }
            let mut frames = Vec::new();
            for gfx in [&mut bounded, &mut whole] {
                {
                    let mut c = gfx.canvas(w, h);
                    for (fade, weight, streaks) in &plan {
                        c.trail_step(*fade, *weight, streaks.iter().copied());
                    }
                    c.fill_circle(w as f32 / 2.0, h as f32 / 2.0, 12.0, [200, 200, 200, 255]);
                    c.trail();
                    c.set_blend(Blend::Alpha);
                    c.quad(
                        [5.0, 5.0],
                        [25.0, 5.0],
                        [25.0, 25.0],
                        [5.0, 25.0],
                        [0, 0, 255, 200],
                    );
                }
                frames.push(gfx.render(w, h, None).unwrap());
            }
            let first_difference = frames[0]
                .rgba
                .iter()
                .zip(&frames[1].rgba)
                .position(|(a, b)| a != b);
            assert_eq!(
                first_difference, None,
                "frame {frame}: pixel byte {first_difference:?} differs"
            );
            match bounded.renderer.trail_area() {
                Some([_, _, aw, ah]) => limited |= aw * ah < w * h,
                None => skipped = true,
            }
        }
        assert!(limited, "the trail was never limited to part of the layer");
        assert!(skipped, "the trail never faded out completely");
    }

    #[test]
    fn images_are_stretched_blended_and_released_when_no_longer_drawn() {
        use crate::canvas::Bitmap;
        use std::sync::Arc;
        let _turn = software_gpu_turn();
        let Some(mut gfx) = software() else { return };
        // Red, green / blue, white.
        let rgba = vec![
            255, 0, 0, 255, 0, 255, 0, 255, //
            0, 0, 255, 255, 255, 255, 255, 255,
        ];
        let bitmap = Arc::new(Bitmap::new(2, 2, rgba).unwrap());
        let square = |x: f32, y: f32, s: f32| [[x, y], [x + s, y], [x + s, y + s], [x, y + s]];
        {
            let mut c = gfx.canvas(100, 50);
            c.image(1, &bitmap, square(0.0, 0.0, 40.0), 1.0);
            // The same pixels at half opacity, upside down (corners turned half way round).
            let [a, b, cc, d] = square(50.0, 0.0, 40.0);
            c.image(1, &bitmap, [cc, d, a, b], 0.5);
        }
        let f = gfx.render(100, 50, None).unwrap();
        // Corners keep their colours (the filter clamps at the edges); the centre is the mix of all four.
        assert_eq!(pixel(&f, 2, 2), [255, 0, 0, 255]);
        assert_eq!(pixel(&f, 37, 2), [0, 255, 0, 255]);
        assert_eq!(pixel(&f, 2, 37), [0, 0, 255, 255]);
        assert_eq!(pixel(&f, 37, 37), [255, 255, 255, 255]);
        let mid = pixel(&f, 20, 20);
        assert!(mid.iter().take(3).all(|&c| (110..=145).contains(&c)), "{mid:?}");
        // Upside down at half opacity over the background (9, 10, 18): white now top left, red bottom right.
        let top_left = pixel(&f, 52, 2);
        assert!(
            top_left[0] >= 130 && top_left[0] <= 133 && top_left[2] >= 135,
            "{top_left:?}"
        );
        let bottom_right = pixel(&f, 87, 37);
        assert!(bottom_right[0] >= 130 && bottom_right[1] <= 6, "{bottom_right:?}");
        assert_eq!(gfx.renderer.image_textures(), 1, "one key, one texture");
        // Frames without the image release its texture after a few frames.
        for _ in 0..10 {
            gfx.render(100, 50, None).unwrap();
        }
        assert_eq!(gfx.renderer.image_textures(), 0);
    }

    #[test]
    fn the_3d_pass_hides_far_triangles_blends_water_and_sits_under_2d_shapes() {
        let _turn = software_gpu_turn();
        let Some(mut gfx) = software() else { return };
        let tri = |x: f32, y: f32, size: f32, z: f32, color: [u8; 4]| {
            [
                ([x, y, z], color),
                ([x + size, y, z], color),
                ([x, y + size, z], color),
            ]
        };
        {
            let mut c = gfx.canvas(100, 60);
            // The near green triangle is drawn first; the far red one must not cover it.
            c.mesh_triangle(true, tri(5.0, 5.0, 40.0, 0.2, [0, 255, 0, 255]));
            c.mesh_triangle(true, tri(5.0, 5.0, 40.0, 0.8, [255, 0, 0, 255]));
            // Water, half transparent: over the far red triangle, but behind the near green one.
            c.mesh_triangle(false, tri(5.0, 5.0, 40.0, 0.5, [0, 0, 255, 128]));
            // A 2D shape over everything.
            c.quad(
                [30.0, 5.0],
                [45.0, 5.0],
                [45.0, 15.0],
                [30.0, 15.0],
                [255, 255, 255, 255],
            );
        }
        let f = gfx.render(100, 60, None).unwrap();
        // Inside the triangles near the right-angle corner: green, water hidden behind it.
        assert_eq!(pixel(&f, 8, 8), [0, 255, 0, 255]);
        // The 2D quad is on top.
        assert_eq!(pixel(&f, 37, 10), [255, 255, 255, 255]);
        // Outside: background.
        assert_eq!(pixel(&f, 90, 50), [9, 10, 18, 255]);
        // A far triangle alone, with water in front of it: the mix of red and blue at half strength.
        {
            let mut c = gfx.canvas(100, 60);
            c.mesh_triangle(true, tri(5.0, 5.0, 40.0, 0.8, [255, 0, 0, 255]));
            c.mesh_triangle(false, tri(5.0, 5.0, 40.0, 0.5, [0, 0, 255, 128]));
        }
        let f = gfx.render(100, 60, None).unwrap();
        let p = pixel(&f, 8, 8);
        assert!(
            (126..=129).contains(&p[0]) && (126..=129).contains(&p[2]) && p[1] == 0,
            "{p:?}"
        );
        // The next frame without 3D is plain again.
        let f = gfx.render(100, 60, None).unwrap();
        assert_eq!(pixel(&f, 8, 8), [9, 10, 18, 255]);
    }

    #[test]
    fn a_captured_frame_has_the_same_pixels_as_the_frame_that_was_drawn() {
        let _turn = software_gpu_turn();
        let Some(mut gfx) = software() else { return };
        let scene = |gfx: &mut Offscreen| {
            gfx.canvas(96, 64)
                .fill_circle(40.0, 30.0, 18.0, [200, 50, 50, 255]);
            gfx.ui_canvas(96, 64)
                .rounded_rect(70.0, 12.0, 40.0, 14.0, 4.0, [30, 36, 48, 245]);
        };
        scene(&mut gfx);
        let drawn = gfx.render(96, 64, None).unwrap();
        // The same scene through `draw_and_capture` into a texture that cannot be copied from.
        scene(&mut gfx);
        let texture = gfx.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("window stand-in"),
            size: wgpu::Extent3d {
                width: 96,
                height: 64,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let target = Target {
            view: &view,
            width: 96,
            height: 64,
        };
        let captured = gfx
            .renderer
            .draw_and_capture(&gfx.device, &gfx.queue, &target, None)
            .unwrap();
        assert_eq!(captured, drawn);
        // The scene is consumed: the next plain frame is empty again.
        let empty = gfx.render(96, 64, None).unwrap();
        assert_eq!(pixel(&empty, 40, 30), [9, 10, 18, 255]);
    }

    #[test]
    fn a_gpu_validation_error_is_reported_not_a_panic() {
        let _turn = software_gpu_turn();
        let Some(mut gfx) = software() else { return };
        // MAP_READ may only be combined with COPY_DST: wgpu reports a validation error.
        let _bad = gfx.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("invalid on purpose"),
            size: 16,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::VERTEX,
            mapped_at_creation: false,
        });
        let err = gfx.render(8, 8, None).unwrap_err();
        assert!(err.starts_with("GPU: "), "{err}");
        // Reported once; the renderer keeps working.
        assert!(gfx.render(8, 8, None).is_ok());
    }

    #[test]
    fn canvas_text_is_drawn_under_the_hud_panel() {
        let _turn = software_gpu_turn();
        let Some(mut gfx) = software() else { return };
        let draw = |gfx: &mut Offscreen, hud: Option<&Hud>| {
            gfx.canvas(820, 820)
                .text_centered("88888888", 100.0, 110.0, 40.0, [255, 255, 255, 255]);
            gfx.render(820, 820, hud).unwrap()
        };
        let brightest = |f: &Frame| {
            (95..125)
                .flat_map(|y| (30..170).map(move |x| (x, y)))
                .map(|(x, y)| pixel(f, x, y)[0])
                .max()
                .unwrap()
        };
        // Alone, the text is white.
        assert!(brightest(&draw(&mut gfx, None)) > 240);
        // The HUD panel (72 % opaque) lies over it and dims it.
        let dimmed = brightest(&draw(&mut gfx, Some(&invisible_hud())));
        assert!((40..120).contains(&dimmed), "{dimmed}");
    }

    #[test]
    fn the_same_hud_renders_identically_twice() {
        let _turn = software_gpu_turn();
        let Some(mut gfx) = software() else { return };
        let hud = sample_hud();
        let a = gfx.render(400, 300, Some(&hud)).unwrap();
        let b = gfx.render(400, 300, Some(&hud)).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn bad_sizes_are_errors() {
        let _turn = software_gpu_turn();
        let Some(mut gfx) = software() else { return };
        assert!(gfx.render(0, 10, None).is_err());
        assert!(gfx.render(10, 100_000, None).is_err());
    }

    #[test]
    fn png_and_jpeg_are_written() {
        let _turn = software_gpu_turn();
        let Some(mut gfx) = software() else { return };
        let f = gfx.render(16, 16, None).unwrap();
        let dir = std::env::temp_dir().join("petalstat-offscreen-test");
        std::fs::create_dir_all(&dir).unwrap();
        let (png, jpg) = (dir.join("a.png"), dir.join("a.jpg"));
        save_png(&f, &png).unwrap();
        save_jpeg(&f, &jpg).unwrap();
        assert!(std::fs::metadata(&png).unwrap().len() > 0);
        assert!(std::fs::metadata(&jpg).unwrap().len() > 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
