//! The trail layer: a texture that keeps its pixels between frames. Each step darkens it a little and adds the
//! particles' streaks; the frame then adds the whole layer on top of the backdrop. Ported from the `trails`
//! `PGraphics` in `reference/BloomTheme.pde` (SUBTRACT fill, ADD strokes, ADD image).

use super::shapes::{ADD, GrowBuffer, KEEP_ALPHA};
use crate::canvas::{STREAK_SIZE, Scene, TrailStep};

/// Most boxes [`Reach`] keeps before merging them into one (only reached when nothing fades).
const MAX_BOXES: usize = 64;
/// Extra pixels around a streak's box, for rounding and the edge samples of the pixels it touches.
const MARGIN: f32 = 2.0;

/// Where the layer can still be non-zero. Each step that draws streaks leaves a box around them whose pixels hold
/// at most 255; every later step's fade takes its amount off that, and at 0 the box is black and forgotten. Outside
/// all boxes the layer is black, so fading it or adding it to the frame there changes nothing: both are limited to
/// the boxes and give the same pixels as doing the whole layer.
#[derive(Debug, Default)]
struct Reach {
    /// Each box (`min x, min y, max x, max y`) with the most any of its pixels can still hold.
    boxes: Vec<([f32; 4], u8)>,
}

impl Reach {
    fn clear(&mut self) {
        self.boxes.clear();
    }

    /// One box around every place the layer can be non-zero.
    fn union(&self) -> Option<[f32; 4]> {
        self.boxes.iter().map(|(b, _)| *b).reduce(union)
    }

    /// Follows one step: its fade, then its streaks. Returns the box the streaks can cover.
    fn step(&mut self, step: &TrailStep) -> Option<[f32; 4]> {
        for (_, left) in &mut self.boxes {
            *left = left.saturating_sub(step.fade);
        }
        self.boxes.retain(|(_, left)| *left > 0);
        // A streak is a rectangle along its segment, half its width past both ends and to either side. Turned, its
        // corners reach up to half the width times the square root of 2 beyond the box of its end points.
        let grow = step.weight.abs() * 0.75 + MARGIN;
        let grow = if grow.is_finite() { grow } else { f32::INFINITY };
        let added = step
            .bounds
            .map(|b| [b[0] - grow, b[1] - grow, b[2] + grow, b[3] + grow]);
        if let Some(b) = added {
            self.boxes.push((b, u8::MAX));
        }
        if self.boxes.len() > MAX_BOXES {
            let merged = self
                .boxes
                .iter()
                .copied()
                .reduce(|(a, la), (b, lb)| (union(a, b), la.max(lb)));
            self.boxes = merged.into_iter().collect();
        }
        added
    }
}

fn union(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

/// A box as a scissor rectangle (`x, y, width, height`) in whole pixels of a `size` layer; `None` when no pixel of
/// it is inside.
fn pixel_rect(b: [f32; 4], size: (u32, u32)) -> Option<[u32; 4]> {
    let (w, h) = (size.0 as f32, size.1 as f32);
    let x0 = b[0].floor().clamp(0.0, w);
    let y0 = b[1].floor().clamp(0.0, h);
    let x1 = b[2].ceil().clamp(0.0, w);
    let y1 = b[3].ceil().clamp(0.0, h);
    (x1 > x0 && y1 > y0).then_some([x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32])
}

/// The layer's format: 8 bits per channel, like the original's off-screen buffer, so the fade quantises the
/// same way.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Distance between two steps' parameters in the uniform buffer (the minimum offset alignment wgpu allows
/// everywhere).
const STEP_STRIDE: u64 = 256;

const SHADER: &str = r"
struct Step {
    resolution: vec2<f32>,
    weight: f32,
    fade: f32,
};
@group(0) @binding(0) var<uniform> step: Step;

fn to_clip(pixel: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(
        pixel.x / step.resolution.x * 2.0 - 1.0,
        1.0 - pixel.y / step.resolution.y * 2.0,
        0.0,
        1.0,
    );
}

@vertex
fn fade_vs(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    // One triangle that covers the whole target.
    let x = f32((index << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(index & 2u) * 2.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

@fragment
fn fade_fs() -> @location(0) vec4<f32> {
    return vec4<f32>(step.fade, step.fade, step.fade, 0.0);
}

struct StreakOut {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn streak_vs(
    @builtin(vertex_index) index: u32,
    @location(0) start: vec2<f32>,
    @location(1) end: vec2<f32>,
    @location(2) color: vec4<f32>,
) -> StreakOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
    );
    let corner = corners[index];
    let delta = end - start;
    let len = length(delta);
    var dir = vec2<f32>(1.0, 0.0);
    if (len > 0.0001) {
        dir = delta / len;
    }
    let normal = vec2<f32>(-dir.y, dir.x);
    let half = step.weight * 0.5;
    // Square ends: the line reaches half its width past both points, so a very short streak is still a dot.
    let along = mix(start - dir * half, end + dir * half, corner.x);
    var out: StreakOut;
    out.position = to_clip(along + normal * corner.y * half);
    out.color = color;
    return out;
}

@fragment
fn streak_fs(in: StreakOut) -> @location(0) vec4<f32> {
    return in.color;
}

@group(0) @binding(0) var layer: texture_2d<f32>;

@vertex
fn composite_vs(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let x = f32((index << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(index & 2u) * 2.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

@fragment
fn composite_fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = textureLoad(layer, vec2<i32>(position.xy), 0);
    return vec4<f32>(texel.rgb, 1.0);
}
";

/// `dst - src` on the colour channels, alpha untouched: Processing's SUBTRACT with an opaque fill.
const SUBTRACT: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::ReverseSubtract,
    },
    alpha: KEEP_ALPHA,
};

/// `dst + src`: Processing's ADD for an image whose alpha is full.
const ADD_ALL: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: KEEP_ALPHA,
};

/// The textures of the layer at one size.
struct Layer {
    size: (u32, u32),
    /// Multisampled copy that is drawn into (only with multisampling).
    msaa: Option<wgpu::TextureView>,
    /// Single-sampled copy that the frame reads.
    resolved: wgpu::TextureView,
    composite_group: wgpu::BindGroup,
    /// Not yet cleared to black.
    fresh: bool,
}

/// Pipelines and buffers of the trail layer.
pub(super) struct Trail {
    samples: u32,
    step_layout: wgpu::BindGroupLayout,
    composite_layout: wgpu::BindGroupLayout,
    fade: wgpu::RenderPipeline,
    streaks: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    uniforms: Option<(wgpu::Buffer, wgpu::BindGroup, u64)>,
    instances: GrowBuffer,
    layer: Option<Layer>,
    reach: Reach,
    /// Where the layer is non-zero after the last update, as a scissor rectangle; `None`: black everywhere.
    area: Option<[u32; 4]>,
    /// False fades and adds the whole layer every frame, as before the boxes (tests compare the two).
    bounded: bool,
}

#[allow(clippy::too_many_arguments)]
fn pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::BindGroupLayout,
    label: &'static str,
    entry: (&'static str, &'static str),
    buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
    target: (wgpu::TextureFormat, wgpu::BlendState),
    samples: u32,
) -> wgpu::RenderPipeline {
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(entry.0),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers,
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: samples,
            ..Default::default()
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry.1),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: target.0,
                blend: Some(target.1),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

impl Trail {
    /// `frame_format` and `samples` describe the frame the layer is added into; the layer itself uses the same
    /// number of samples.
    pub(super) fn new(device: &wgpu::Device, frame_format: wgpu::TextureFormat, samples: u32) -> Self {
        const ATTRIBUTES: [wgpu::VertexAttribute; 3] =
            wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Unorm8x4];
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("trail"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let step_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("trail step"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(16),
                },
                count: None,
            }],
        });
        let composite_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("trail composite"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let streak_buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: STREAK_SIZE as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &ATTRIBUTES,
        })];
        let fade = pipeline(
            device,
            &shader,
            &step_layout,
            "trail fade",
            ("fade_vs", "fade_fs"),
            &[],
            (FORMAT, SUBTRACT),
            samples,
        );
        let streaks = pipeline(
            device,
            &shader,
            &step_layout,
            "trail streaks",
            ("streak_vs", "streak_fs"),
            &streak_buffers,
            (FORMAT, ADD),
            samples,
        );
        let composite = pipeline(
            device,
            &shader,
            &composite_layout,
            "trail composite",
            ("composite_vs", "composite_fs"),
            &[],
            (frame_format, ADD_ALL),
            samples,
        );
        Self {
            samples,
            step_layout,
            composite_layout,
            fade,
            streaks,
            composite,
            uniforms: None,
            instances: GrowBuffer::new("trail streaks"),
            layer: None,
            reach: Reach::default(),
            area: None,
            bounded: true,
        }
    }

    /// Frees the layer (the theme in use has none).
    pub(super) fn release(&mut self) {
        self.layer = None;
        self.reach.clear();
        self.area = None;
    }

    /// Test switch: `false` fades and adds the whole layer every frame.
    #[cfg(test)]
    pub(super) fn set_bounded(&mut self, bounded: bool) {
        self.bounded = bounded;
    }

    /// The scissor rectangle the next composite uses (`None`: the layer is black), for tests.
    #[cfg(test)]
    pub(super) fn area(&self) -> Option<[u32; 4]> {
        self.area
    }

    fn texture(
        &self,
        device: &wgpu::Device,
        label: &'static str,
        size: (u32, u32),
        samples: u32,
    ) -> wgpu::TextureView {
        let usage = if samples > 1 {
            wgpu::TextureUsages::RENDER_ATTACHMENT
        } else {
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING
        };
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default())
    }

    /// Makes sure the layer exists at this size. A new or resized layer starts black, as the original's does.
    fn ensure_layer(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        if self.layer.as_ref().is_some_and(|l| l.size == (width, height)) {
            return;
        }
        let size = (width, height);
        let msaa =
            (self.samples > 1).then(|| self.texture(device, "trail, multisampled", size, self.samples));
        let resolved = self.texture(device, "trail", size, 1);
        let composite_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("trail composite"),
            layout: &self.composite_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&resolved),
            }],
        });
        self.layer = Some(Layer {
            size,
            msaa,
            resolved,
            composite_group,
            fresh: true,
        });
    }

    /// Writes each step's parameters 256 bytes apart.
    fn upload_steps(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        steps: &[TrailStep],
        width: u32,
        height: u32,
    ) {
        let needed = STEP_STRIDE * steps.len().max(1) as u64;
        if !self.uniforms.as_ref().is_some_and(|(_, _, size)| *size >= needed) {
            let size = needed.next_power_of_two().max(STEP_STRIDE * 8);
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("trail steps"),
                size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("trail steps"),
                layout: &self.step_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(16),
                    }),
                }],
            });
            self.uniforms = Some((buffer, group, size));
        }
        let mut bytes = vec![0u8; (STEP_STRIDE as usize) * steps.len()];
        for (i, step) in steps.iter().enumerate() {
            let values = [
                width as f32,
                height as f32,
                step.weight,
                f32::from(step.fade) / 255.0,
            ];
            let at = i * STEP_STRIDE as usize;
            for (k, v) in values.iter().enumerate() {
                bytes[at + k * 4..at + k * 4 + 4].copy_from_slice(&v.to_ne_bytes());
            }
        }
        if let Some((buffer, _, _)) = &self.uniforms {
            queue.write_buffer(buffer, 0, &bytes);
        }
    }

    /// Runs this frame's trail steps. Call before the frame's own pass; does nothing when the scene neither
    /// steps nor shows the layer (and frees it then). `timestamp_writes` (the GPU timing hook) go on the pass.
    /// Returns whether a pass was recorded.
    pub(super) fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scene: &Scene,
        size: (u32, u32),
        timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) -> bool {
        let steps = scene.trail_steps();
        if steps.is_empty() && !scene.uses_trail() {
            self.release();
            return false;
        }
        self.ensure_layer(device, size.0, size.1);
        let fresh = self.layer.as_ref().is_some_and(|l| l.fresh);
        if steps.is_empty() && !fresh {
            // Paused: the layer keeps what it shows.
            return false;
        }
        if fresh {
            self.reach.clear();
        }
        // Every pixel this frame's steps can change is in a box alive now or in one they add.
        let mut touched = self.reach.union();
        for step in steps {
            if let Some(added) = self.reach.step(step) {
                touched = Some(touched.map_or(added, |t| union(t, added)));
            }
        }
        let whole = Some([0, 0, size.0, size.1]);
        let (scissor, area) = if self.bounded {
            let area = self.reach.union().and_then(|b| pixel_rect(b, size));
            (touched.and_then(|b| pixel_rect(b, size)), area)
        } else {
            (whole, whole)
        };
        self.area = area;
        if scissor.is_none() && !fresh {
            // Black before and after: fading it changes nothing.
            return false;
        }
        self.upload_steps(device, queue, steps, size.0, size.1);
        self.instances.upload(device, queue, scene.streak_bytes());
        let (Some(layer), Some((_, group, _))) = (self.layer.as_mut(), self.uniforms.as_ref()) else {
            return false;
        };
        let (view, resolve_target) = match layer.msaa.as_ref() {
            Some(msaa) => (msaa, Some(&layer.resolved)),
            None => (&layer.resolved, None),
        };
        let load = if layer.fresh {
            wgpu::LoadOp::Clear(wgpu::Color::BLACK)
        } else {
            wgpu::LoadOp::Load
        };
        layer.fresh = false;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("trail"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            timestamp_writes,
            ..Default::default()
        });
        let Some([x, y, w, h]) = scissor else {
            // A new layer with nothing on it yet: the clear is all there is.
            return true;
        };
        pass.set_scissor_rect(x, y, w, h);
        for (i, step) in steps.iter().enumerate() {
            let offset = (i as u64 * STEP_STRIDE) as u32;
            pass.set_bind_group(0, group, &[offset]);
            pass.set_pipeline(&self.fade);
            pass.draw(0..3, 0..1);
            if step.end > step.start
                && let Some(buffer) = self.instances.get()
            {
                pass.set_pipeline(&self.streaks);
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..6, step.start..step.end);
            }
        }
        true
    }

    /// Adds the layer to the frame being drawn, which is `target` pixels in size. Only where the layer is non-zero:
    /// adding black elsewhere changes nothing. Changes bind group 0.
    pub(super) fn composite(&self, pass: &mut wgpu::RenderPass<'_>, target: (u32, u32)) {
        let Some(layer) = &self.layer else {
            return;
        };
        let scissor = if layer.size == target {
            let Some(area) = self.area else {
                return;
            };
            Some(area)
        } else {
            None
        };
        if let Some([x, y, w, h]) = scissor {
            pass.set_scissor_rect(x, y, w, h);
        }
        pass.set_pipeline(&self.composite);
        pass.set_bind_group(0, &layer.composite_group, &[]);
        pass.draw(0..3, 0..1);
        if scissor.is_some() {
            pass.set_scissor_rect(0, 0, target.0, target.1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(fade: u8, weight: f32, bounds: Option<[f32; 4]>) -> TrailStep {
        TrailStep {
            fade,
            start: 0,
            end: 0,
            weight,
            bounds,
        }
    }

    #[test]
    fn a_box_lasts_until_the_fades_have_taken_255_off_it() {
        let mut reach = Reach::default();
        reach.step(&step(10, 2.0, Some([10.0, 10.0, 20.0, 20.0])));
        // 25 fades of 10 leave at most 5: still there.
        for _ in 0..25 {
            reach.step(&step(10, 2.0, None));
        }
        assert!(reach.union().is_some());
        // The 26th takes it to 0.
        reach.step(&step(10, 2.0, None));
        assert_eq!(reach.union(), None);
        // Without a fade it stays; a full fade (trails hidden) clears it at once.
        reach.step(&step(10, 2.0, Some([0.0, 0.0, 1.0, 1.0])));
        reach.step(&step(0, 2.0, None));
        assert!(reach.union().is_some());
        reach.step(&step(255, 2.0, None));
        assert_eq!(reach.union(), None);
    }

    #[test]
    fn a_box_covers_a_turned_streak_and_its_square_ends() {
        let mut reach = Reach::default();
        // A diagonal streak 10 px wide: its corners reach 5 * sqrt(2) = 7.07 px past the end points' box.
        let added = reach.step(&step(10, 10.0, Some([100.0, 100.0, 200.0, 200.0])));
        let Some(b) = added else { panic!("no box") };
        assert!(b[0] <= 100.0 - 7.08 && b[1] <= 100.0 - 7.08, "{b:?}");
        assert!(b[2] >= 200.0 + 7.08 && b[3] >= 200.0 + 7.08, "{b:?}");
        assert_eq!(reach.union(), Some(b));
    }

    #[test]
    fn boxes_are_joined_and_clamped_to_the_layer_in_whole_pixels() {
        let mut reach = Reach::default();
        reach.step(&step(10, 0.0, Some([10.2, 20.5, 30.0, 25.0])));
        reach.step(&step(10, 0.0, Some([50.0, -40.0, 60.0, 5.0])));
        let joined = reach.union().and_then(|b| pixel_rect(b, (55, 100)));
        // x 8.2..62 -> 8..55 (the layer's edge), y -42..27 -> 0..27.
        assert_eq!(joined, Some([8, 0, 47, 27]));
        assert_eq!(
            pixel_rect([-10.0, -10.0, -5.0, 3.0], (55, 100)),
            None,
            "left of the layer"
        );
        let all = [f32::NEG_INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::INFINITY];
        assert_eq!(pixel_rect(all, (55, 100)), Some([0, 0, 55, 100]));
    }

    #[test]
    fn a_non_finite_width_makes_the_box_cover_everything() {
        let mut reach = Reach::default();
        reach.step(&step(10, f32::NAN, Some([1.0, 1.0, 2.0, 2.0])));
        assert_eq!(
            reach.union().and_then(|b| pixel_rect(b, (8, 8))),
            Some([0, 0, 8, 8])
        );
    }

    #[test]
    fn too_many_boxes_merge_into_one_that_covers_them_all() {
        let mut reach = Reach::default();
        for i in 0..100 {
            let x = i as f32 * 10.0;
            reach.step(&step(0, 0.0, Some([x, 0.0, x + 1.0, 1.0])));
        }
        assert!(reach.boxes.len() <= MAX_BOXES);
        let Some(b) = reach.union() else { panic!("no box") };
        assert!(b[0] <= 0.0 && b[2] >= 991.0, "{b:?}");
    }
}
