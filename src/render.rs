//! Draws a frame: background clear, the theme's scene (shapes, then its text), then the HUD (a rounded panel
//! and text). Used by the window and by the headless snapshots, so both show the same pixels.
//!
//! Shapes are anti-aliased with 4x multisampling where the adapter offers it, as the original does with
//! `smooth(4)`.

mod images;
mod mesh;
mod shapes;
mod timer;
mod trail;

use crate::canvas::{Canvas, Op, Scene};
use crate::color::BACKGROUND_SRGB;
use crate::hud::{Hud, Layout, panel_color};
use crate::offscreen::{Frame, read_texture};
use crate::text::Fonts;
use glyphon::{Buffer, Cache, Color, Resolution, TextArea, TextAtlas, TextBounds, TextRenderer, Viewport};
use images::Images;
use mesh::Mesh;
use shapes::{Globals, Shapes};
use std::sync::{Arc, Mutex};
use trail::Trail;

/// Samples per pixel the renderer asks for: 4, as the original's `smooth(4)`. `CPU_BLOOM_MSAA=1|2|4` overrides it (a
/// test hook for comparing GPU memory and edges).
fn wanted_samples() -> u32 {
    match std::env::var("CPU_BLOOM_MSAA").as_deref() {
        Ok("1") => 1,
        Ok("2") => 2,
        _ => 4,
    }
}

/// The device feature needed for sample counts other than 1 and 4 (the two WebGPU guarantees).
const ADAPTER_FORMATS: wgpu::Features = wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;

/// Samples per pixel to use for `format` on this adapter: the wanted count when supported, otherwise 1 (no
/// anti-aliasing).
pub fn sample_count(adapter: &wgpu::Adapter, format: wgpu::TextureFormat) -> u32 {
    let wanted = wanted_samples();
    let flags = adapter.get_texture_format_features(format).flags;
    let allowed = wanted == 4 || adapter.features().contains(ADAPTER_FORMATS);
    if wanted > 1 && allowed && flags.sample_count_supported(wanted) {
        wanted
    } else {
        1
    }
}

/// Size of the GPU memory blocks small resources share. Anything larger (the multisampled frame and trail layer,
/// Lotus frames) gets a block of exactly its own size.
const MEMORY_BLOCK: u64 = 4 * 1024 * 1024;

/// The device settings for the window and the offscreen renderer. wgpu's default hint (`Performance`) reserves GPU
/// memory in blocks of 128-256 MB, and even `MemoryUsage` doubles each new block (8, 16, 32 MB), which left two
/// thirds of what we reserved unused. A few textures and small buffers need far less: fixed 4 MB blocks. The
/// adapter-specific format feature is only asked for when `CPU_BLOOM_MSAA=2` needs it, timestamp queries only for
/// `CPU_BLOOM_GPU_TIMING`.
pub fn device_descriptor(adapter: &wgpu::Adapter) -> wgpu::DeviceDescriptor<'static> {
    let mut wanted = wgpu::Features::empty();
    if !matches!(wanted_samples(), 1 | 4) {
        wanted |= ADAPTER_FORMATS;
    }
    if timer::wanted() {
        wanted |= timer::FEATURES;
    }
    wgpu::DeviceDescriptor {
        required_features: adapter.features() & wanted,
        memory_hints: wgpu::MemoryHints::Manual {
            suballocated_device_memory_block_size: MEMORY_BLOCK..MEMORY_BLOCK,
        },
        ..Default::default()
    }
}

/// What wgpu's GPU memory allocator holds, as text (`CPU_BLOOM_GPU_REPORT`): reserved blocks, then the live
/// allocations grouped by name, largest first. Driver-owned memory (the swapchain, the driver itself) is not in it.
pub fn allocator_summary(report: &wgpu::AllocatorReport) -> String {
    let allocations: Vec<(&str, u64)> = report
        .allocations
        .iter()
        .map(|a| (a.name.as_str(), a.size))
        .collect();
    let blocks: Vec<u64> = report.blocks.iter().map(|b| b.size).collect();
    summarize_allocations(
        &allocations,
        &blocks,
        report.total_allocated_bytes,
        report.total_reserved_bytes,
    )
}

fn summarize_allocations(
    allocations: &[(&str, u64)],
    blocks: &[u64],
    allocated: u64,
    reserved: u64,
) -> String {
    let mb = |bytes: u64| bytes as f64 / 1_048_576.0;
    let mut by_name: Vec<(&str, u64, usize)> = Vec::new();
    for &(name, size) in allocations {
        match by_name.iter_mut().find(|(n, _, _)| *n == name) {
            Some(entry) => {
                entry.1 += size;
                entry.2 += 1;
            }
            None => by_name.push((name, size, 1)),
        }
    }
    by_name.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let mut sizes: Vec<String> = blocks.iter().map(|&b| format!("{:.1}", mb(b))).collect();
    sizes.sort();
    let mut text = format!(
        "GPU allocator: {:.1} MB in use of {:.1} MB reserved, {} blocks (MB: {})",
        mb(allocated),
        mb(reserved),
        blocks.len(),
        sizes.join(" ")
    );
    for (name, size, count) in by_name {
        let name = if name.is_empty() { "(no label)" } else { name };
        text.push_str(&format!("\n  {:>7.2} MB  {count:>3} x  {name}", mb(size)));
    }
    text
}

/// Where a frame is drawn.
#[derive(Debug, Clone, Copy)]
pub struct Target<'a> {
    /// The texture to draw into (single-sampled; multisampling resolves into it).
    pub view: &'a wgpu::TextureView,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

const PANEL_SHADER: &str = r"
struct Panel {
    rect: vec4<f32>,
    color: vec4<f32>,
    resolution: vec2<f32>,
    radius: f32,
    pad: f32,
};
@group(0) @binding(0) var<uniform> panel: Panel;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) pixel: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) index: u32) -> VertexOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let pixel = panel.rect.xy + corners[index] * panel.rect.zw;
    var out: VertexOut;
    out.position = vec4<f32>(
        pixel.x / panel.resolution.x * 2.0 - 1.0,
        1.0 - pixel.y / panel.resolution.y * 2.0,
        0.0,
        1.0,
    );
    out.pixel = pixel;
    return out;
}

@fragment
fn fs(in: VertexOut) -> @location(0) vec4<f32> {
    // Signed distance to a rounded box, for smooth corners.
    let half = panel.rect.zw * 0.5;
    let p = abs(in.pixel - (panel.rect.xy + half)) - (half - vec2<f32>(panel.radius));
    let distance = length(max(p, vec2<f32>(0.0))) + min(max(p.x, p.y), 0.0) - panel.radius;
    let coverage = clamp(0.5 - distance, 0.0, 1.0);
    return vec4<f32>(panel.color.rgb, panel.color.a * coverage);
}
";

/// Bytes of the `Panel` uniform: 12 floats.
const PANEL_UNIFORM_SIZE: u64 = 48;

struct Panel {
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

impl Panel {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat, samples: u32) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("hud panel"),
            source: wgpu::ShaderSource::Wgsl(PANEL_SHADER.into()),
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hud panel"),
            size: PANEL_UNIFORM_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hud panel"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("hud panel"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hud panel"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("hud panel"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: multisample(samples),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self {
            pipeline,
            uniform,
            bind_group,
        }
    }

    fn update(&self, queue: &wgpu::Queue, rect: [f32; 4], radius: f32, width: u32, height: u32) {
        let [r, g, b, a] = panel_color().map(|c| f32::from(c) / 255.0);
        let values = [
            rect[0],
            rect[1],
            rect[2],
            rect[3],
            r,
            g,
            b,
            a,
            width as f32,
            height as f32,
            radius,
            0.0,
        ];
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_ne_bytes()).collect();
        queue.write_buffer(&self.uniform, 0, &bytes);
    }
}

fn multisample(samples: u32) -> wgpu::MultisampleState {
    wgpu::MultisampleState {
        count: samples,
        ..Default::default()
    }
}

/// The HUD text that is currently shaped, so unchanged frames reuse it.
struct ShapedHud {
    hud: Hud,
    size: (u32, u32),
    layout: Layout,
    title: Buffer,
    lines: Vec<Buffer>,
    help: Buffer,
    text_width: f32,
}

/// The multisampled texture a frame is drawn into before it is resolved into the target.
/// The depth buffer of the 3D pass.
struct Depth {
    view: wgpu::TextureView,
    size: (u32, u32),
}

struct Msaa {
    view: wgpu::TextureView,
    size: (u32, u32),
}

/// Owns the pipelines and the text machinery for one target format.
pub struct Renderer {
    format: wgpu::TextureFormat,
    samples: u32,
    fonts: Fonts,
    viewport: Viewport,
    atlas: TextAtlas,
    theme_text: TextRenderer,
    ui_text: TextRenderer,
    hud_text: TextRenderer,
    panel: Panel,
    globals: Globals,
    shapes: Shapes,
    ui_shapes: Shapes,
    /// The interface layer (menu, buttons): drawn over the theme and under the HUD.
    ui_scene: Scene,
    trail: Trail,
    images: Images,
    mesh: Mesh,
    depth: Option<Depth>,
    msaa: Option<Msaa>,
    scene: Scene,
    shaped: Option<ShapedHud>,
    /// The first error the GPU reported. wgpu panics on errors nobody handles; here they end the frame instead.
    gpu_error: Arc<Mutex<Option<String>>>,
    /// Per-pass GPU times (`CPU_BLOOM_GPU_TIMING`).
    timer: Option<timer::GpuTimer>,
}

fn rgba(c: [u8; 4]) -> Color {
    Color::rgba(c[0], c[1], c[2], c[3])
}

impl Renderer {
    /// Creates the renderer for targets of `format`, drawn with `samples` samples per pixel (see
    /// [`sample_count`]). Loads the system fonts (CPU work, done once).
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        samples: u32,
        fonts: Fonts,
    ) -> Self {
        let samples = if matches!(samples, 2 | 4) { samples } else { 1 };
        let gpu_error: Arc<Mutex<Option<String>>> = Arc::default();
        let slot = Arc::clone(&gpu_error);
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
            if let Ok(mut first) = slot.lock()
                && first.is_none()
            {
                *first = Some(format!("GPU: {e}"));
            }
        }));
        let cache = Cache::new(device);
        let viewport = Viewport::new(device, &cache);
        let mut atlas = TextAtlas::new(device, queue, &cache, format);
        let theme_text = TextRenderer::new(&mut atlas, device, multisample(samples), None);
        let ui_text = TextRenderer::new(&mut atlas, device, multisample(samples), None);
        let hud_text = TextRenderer::new(&mut atlas, device, multisample(samples), None);
        crate::timing::mark("renderer: building pipelines");
        let globals = Globals::new(device);
        let shapes = Shapes::new(device, &globals, format, samples);
        let ui_shapes = Shapes::new(device, &globals, format, samples);
        let trail = Trail::new(device, format, samples);
        let images = Images::new(device, &globals, format, samples);
        let mesh = Mesh::new(device, &globals, format, samples);
        crate::timing::mark("renderer: pipelines built");
        Self {
            format,
            samples,
            fonts,
            viewport,
            atlas,
            theme_text,
            ui_text,
            hud_text,
            panel: Panel::new(device, format, samples),
            globals,
            shapes,
            ui_shapes,
            trail,
            images,
            mesh,
            depth: None,
            msaa: None,
            scene: Scene::default(),
            ui_scene: Scene::default(),
            shaped: None,
            gpu_error,
            timer: timer::GpuTimer::new(device, queue),
        }
    }

    /// The per-pass GPU times so far (`CPU_BLOOM_GPU_TIMING`); `None` when the hook is off or the device cannot time.
    pub fn gpu_timing(&self) -> Option<String> {
        self.timer.as_ref().map(timer::GpuTimer::summary)
    }

    /// Test switch: `false` fades and adds the whole trail layer every frame instead of only where it can be lit.
    #[cfg(test)]
    pub(crate) fn set_trail_bounded(&mut self, bounded: bool) {
        self.trail.set_bounded(bounded);
    }

    /// Where the trail layer is added to the next frame (`x, y, width, height`; `None`: nowhere), for tests.
    #[cfg(test)]
    pub(crate) fn trail_area(&self) -> Option<[u32; 4]> {
        self.trail.area()
    }

    /// Name of the font family in use, for logs ("default" when neither preferred family is installed).
    pub fn font_family(&self) -> &'static str {
        self.fonts.family()
    }

    /// The error the GPU reported since the last call, if any.
    fn take_gpu_error(&self) -> Result<(), String> {
        match self.gpu_error.lock() {
            Ok(mut slot) => slot.take().map_or(Ok(()), Err),
            Err(_) => Err(String::from("GPU: error state unavailable")),
        }
    }

    /// Samples per pixel in use (1 = no anti-aliasing).
    /// Number of image textures held on the GPU.
    #[cfg(test)]
    pub(crate) fn image_textures(&self) -> usize {
        self.images.textures()
    }

    /// Samples per pixel in use (1 = no anti-aliasing).
    pub fn samples(&self) -> u32 {
        self.samples
    }

    /// Starts the theme's drawing for a frame of `width` x `height` pixels. What is drawn into the canvas
    /// appears in the next [`Renderer::draw`], under the HUD.
    pub fn canvas(&mut self, width: u32, height: u32) -> Canvas<'_> {
        Canvas::new(&mut self.scene, &mut self.fonts, width as f32, height as f32)
    }

    /// Starts the interface layer (menu, buttons) for a frame of `width` x `height` pixels. It is drawn over
    /// the theme and under the HUD, and only shapes and text are drawn in it.
    pub fn ui_canvas(&mut self, width: u32, height: u32) -> Canvas<'_> {
        Canvas::new(&mut self.ui_scene, &mut self.fonts, width as f32, height as f32)
    }

    fn shape_hud(&mut self, hud: &Hud, width: u32, height: u32) {
        if self
            .shaped
            .as_ref()
            .is_some_and(|s| s.size == (width, height) && &s.hud == hud)
        {
            return;
        }
        let layout = Layout::new(width, height);
        // Lines are never wrapped: give them more room than any window is wide.
        let room = width as f32 * 4.0;
        let title = self.fonts.shape_line(&hud.title.text, layout.title_px, room);
        let lines: Vec<Buffer> = hud
            .lines
            .iter()
            .map(|l| self.fonts.shape_line(&l.text, layout.line_px, room))
            .collect();
        let help = self.fonts.shape_line(&hud.help.text, layout.help_px, room);
        let text_width = lines
            .iter()
            .flat_map(|b| b.layout_runs().map(|run| run.line_w))
            .fold(0.0f32, f32::max);
        self.shaped = Some(ShapedHud {
            hud: hud.clone(),
            size: (width, height),
            layout,
            title,
            lines,
            help,
            text_width,
        });
    }

    /// Lays out the theme's text for this frame.
    fn prepare_layer_text(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: TextBounds,
        ui: bool,
    ) -> Result<(), String> {
        let (scene, renderer) = if ui {
            (&self.ui_scene, &mut self.ui_text)
        } else {
            (&self.scene, &mut self.theme_text)
        };
        for item in scene.texts() {
            self.fonts.shaped(&item.text, item.px);
        }
        let fonts = &mut self.fonts;
        let cache = &fonts.cache;
        let areas = scene.texts().iter().filter_map(|item| {
            let shaped = cache.get(&item.px)?.get(item.text.as_str())?;
            Some(TextArea {
                buffer: &shaped.buffer,
                left: item.left,
                top: item.top,
                scale: 1.0,
                bounds,
                default_color: rgba(item.color),
                custom_glyphs: &[],
            })
        });
        renderer
            .prepare(
                device,
                queue,
                &mut fonts.font_system,
                &mut self.atlas,
                &self.viewport,
                areas,
                &mut fonts.swash,
            )
            .map_err(|e| format!("text: {e}"))
    }

    /// Lays out the HUD. Returns false when there is nothing to draw.
    fn prepare_hud(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: TextBounds,
        hud: Option<&Hud>,
    ) -> Result<bool, String> {
        let Some(hud) = hud else {
            return Ok(false);
        };
        let (width, height) = (bounds.right.max(0) as u32, bounds.bottom.max(0) as u32);
        self.shape_hud(hud, width, height);
        let Some(shaped) = self.shaped.as_ref() else {
            return Ok(false);
        };
        let layout = shaped.layout;
        self.panel.update(
            queue,
            layout.panel(shaped.text_width, shaped.lines.len()),
            layout.radius,
            width,
            height,
        );
        let area = |buffer, top, color| TextArea {
            buffer,
            left: layout.x,
            top,
            scale: 1.0,
            bounds,
            default_color: rgba(color),
            custom_glyphs: &[],
        };
        let mut areas = vec![area(&shaped.title, layout.y, shaped.hud.title.color)];
        for (i, (buffer, line)) in shaped.lines.iter().zip(&shaped.hud.lines).enumerate() {
            let top = layout.lines_top + i as f32 * layout.line_height;
            areas.push(area(buffer, top, line.color));
        }
        // Bottom-aligned: the text's line box ends at `help_bottom`.
        let help_top = layout.help_bottom - layout.help_px * 1.25;
        areas.push(area(&shaped.help, help_top, shaped.hud.help.color));
        self.hud_text
            .prepare(
                device,
                queue,
                &mut self.fonts.font_system,
                &mut self.atlas,
                &self.viewport,
                areas,
                &mut self.fonts.swash,
            )
            .map_err(|e| format!("text: {e}"))?;
        Ok(true)
    }

    /// Makes sure the multisampled texture matches the target size (when multisampling is on).
    fn ensure_msaa(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        if self.samples <= 1 {
            self.msaa = None;
            return;
        }
        if self.msaa.as_ref().is_some_and(|m| m.size == (width, height)) {
            return;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("frame, multisampled"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: self.samples,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        self.msaa = Some(Msaa {
            view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
            size: (width, height),
        });
    }

    /// Makes sure a depth buffer of the target's size exists (only frames with 3D triangles need one).
    fn ensure_depth(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        if !self.scene.has_mesh() {
            self.depth = None;
            return;
        }
        if self.depth.as_ref().is_some_and(|d| d.size == (width, height)) {
            return;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: self.samples,
            dimension: wgpu::TextureDimension::D2,
            format: mesh::DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        self.depth = Some(Depth {
            view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
            size: (width, height),
        });
    }

    /// Draws one frame into `target`: what the theme put on the canvas since the last frame, then the HUD
    /// (`None` when it is hidden). The canvas is empty again afterwards.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &Target<'_>,
        hud: Option<&Hud>,
    ) -> Result<(), String> {
        let result = self
            .draw_frame(device, queue, target, hud, true)
            .and_then(|()| self.take_gpu_error());
        self.scene.clear();
        self.ui_scene.clear();
        self.fonts.end_frame();
        result
    }

    /// Like [`Renderer::draw`], and also returns the finished frame (what is on screen, HUD and menu included)
    /// as RGBA pixels, for a screenshot. The frame is drawn a second time into a texture of its own, so the
    /// target does not need `COPY_SRC` usage; the trail layer is not advanced twice.
    pub fn draw_and_capture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &Target<'_>,
        hud: Option<&Hud>,
    ) -> Result<Frame, String> {
        let result = self
            .draw_frame(device, queue, target, hud, true)
            .and_then(|()| self.capture(device, queue, target.width, target.height, hud))
            .and_then(|frame| self.take_gpu_error().map(|()| frame));
        self.scene.clear();
        self.ui_scene.clear();
        self.fonts.end_frame();
        result
    }

    fn capture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        hud: Option<&Hud>,
    ) -> Result<Frame, String> {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("capture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let target = Target {
            view: &view,
            width,
            height,
        };
        self.draw_frame(device, queue, &target, hud, false)?;
        let mut frame = read_texture(device, queue, &texture, width, height)?;
        // The window's surface is usually BGRA; pictures are RGBA.
        if matches!(
            self.format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        ) {
            for pixel in frame.rgba.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
        }
        Ok(frame)
    }

    fn draw_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &Target<'_>,
        hud: Option<&Hud>,
        update_trail: bool,
    ) -> Result<(), String> {
        let (width, height) = (target.width, target.height);
        if width == 0 || height == 0 {
            return Ok(());
        }
        self.viewport.update(queue, Resolution { width, height });
        self.globals.update(queue, width, height);
        self.shapes.upload(device, queue, &self.scene);
        let max_side = device.limits().max_texture_dimension_2d;
        self.images.upload(device, queue, &self.scene, max_side);
        self.mesh.upload(device, queue, &self.scene);
        let bounds = TextBounds {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        };
        self.prepare_layer_text(device, queue, bounds, false)?;
        self.prepare_layer_text(device, queue, bounds, true)?;
        self.ui_shapes.upload(device, queue, &self.ui_scene);
        let draw_hud = self.prepare_hud(device, queue, bounds, hud)?;
        self.ensure_msaa(device, width, height);

        self.ensure_depth(device, width, height);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        if let Some(t) = self.timer.as_mut() {
            t.start_frame();
        }
        if update_trail {
            let writes = self.timer.as_ref().map(|t| t.pass_writes(timer::TRAIL));
            let drew = self
                .trail
                .update(device, queue, &mut encoder, &self.scene, (width, height), writes);
            if drew && let Some(t) = self.timer.as_mut() {
                t.wrote(timer::TRAIL);
            }
        }
        // With multisampling the frame is drawn into its own texture and resolved into the target.
        let (view, resolve_target, store) = match self.msaa.as_ref() {
            Some(msaa) => (&msaa.view, Some(target.view), wgpu::StoreOp::Discard),
            None => (target.view, None, wgpu::StoreOp::Store),
        };
        let [r, g, b] = BACKGROUND_SRGB;
        let background = wgpu::Color { r, g, b, a: 1.0 };
        // A frame with 3D triangles first draws them in a pass of their own (with a depth buffer), clearing the
        // frame to the background; the main pass then draws on top of that.
        let mut load = wgpu::LoadOp::Clear(background);
        if let Some(depth) = self.depth.as_ref() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("3d"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth.view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: self.timer.as_ref().map(|t| t.pass_writes(timer::THREE_D)),
                ..Default::default()
            });
            pass.set_bind_group(0, &self.globals.bind_group, &[]);
            self.mesh.draw(&mut pass, &self.scene);
            drop(pass);
            if let Some(t) = self.timer.as_mut() {
                t.wrote(timer::THREE_D);
            }
            load = wgpu::LoadOp::Load;
        }
        let mut composite_timed = false;
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("frame"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target,
                    ops: wgpu::Operations { load, store },
                })],
                timestamp_writes: self.timer.as_ref().map(|t| t.pass_writes(timer::FRAME)),
                ..Default::default()
            });
            pass.set_bind_group(0, &self.globals.bind_group, &[]);
            for op in self.scene.ops() {
                match *op {
                    Op::Shapes { blend, start, end } => {
                        pass.set_bind_group(0, &self.globals.bind_group, &[]);
                        self.shapes.draw(&mut pass, blend, start, end);
                    }
                    Op::Trail => {
                        let timer = self.timer.as_ref();
                        let timed = timer.is_some_and(|t| t.stamp(&mut pass, timer::COMPOSITE, false));
                        self.trail.composite(&mut pass, (width, height));
                        if let Some(t) = timer.filter(|_| timed) {
                            t.stamp(&mut pass, timer::COMPOSITE, true);
                            composite_timed = true;
                        }
                    }
                    Op::Image(index) => {
                        pass.set_bind_group(0, &self.globals.bind_group, &[]);
                        self.images.draw(&mut pass, &self.scene, index, max_side);
                    }
                }
            }
            self.theme_text
                .render(&self.atlas, &self.viewport, &mut pass)
                .map_err(|e| format!("text: {e}"))?;
            // The interface layer: its shapes, then its text.
            for op in self.ui_scene.ops() {
                if let Op::Shapes { blend, start, end } = *op {
                    pass.set_bind_group(0, &self.globals.bind_group, &[]);
                    self.ui_shapes.draw(&mut pass, blend, start, end);
                }
            }
            self.ui_text
                .render(&self.atlas, &self.viewport, &mut pass)
                .map_err(|e| format!("text: {e}"))?;
            if draw_hud {
                pass.set_pipeline(&self.panel.pipeline);
                pass.set_bind_group(0, &self.panel.bind_group, &[]);
                pass.draw(0..6, 0..1);
                self.hud_text
                    .render(&self.atlas, &self.viewport, &mut pass)
                    .map_err(|e| format!("text: {e}"))?;
            }
        }
        if let Some(t) = self.timer.as_mut() {
            t.wrote(timer::FRAME);
            if composite_timed {
                t.wrote(timer::COMPOSITE);
            }
            t.resolve(&mut encoder);
        }
        queue.submit(Some(encoder.finish()));
        if let Some(t) = self.timer.as_mut() {
            t.collect(device);
        }
        self.atlas.trim();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_allocator_summary_groups_by_name_largest_first() {
        const MB: u64 = 1_048_576;
        let text = summarize_allocations(
            &[
                ("trail", MB),
                ("frame, multisampled", 4 * MB),
                ("trail", MB),
                ("", MB / 2),
            ],
            &[8 * MB, 4 * MB],
            6 * MB + MB / 2,
            12 * MB,
        );
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[0],
            "GPU allocator: 6.5 MB in use of 12.0 MB reserved, 2 blocks (MB: 4.0 8.0)"
        );
        assert!(
            lines[1].ends_with("4.00 MB    1 x  frame, multisampled"),
            "{}",
            lines[1]
        );
        assert!(lines[2].ends_with("2.00 MB    2 x  trail"), "{}", lines[2]);
        assert!(lines[3].ends_with("(no label)"), "{}", lines[3]);
        assert_eq!(lines.len(), 4);
    }
}
