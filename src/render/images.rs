//! Images on the GPU: one texture per image key, uploaded the first time the key is drawn and dropped once it
//! has not been drawn for a few frames. Each image is a textured quad with an opacity, blended like
//! Processing's `tint(255, a); image(...)`.

use super::shapes::{ALPHA, Globals, GrowBuffer};
use crate::canvas::{Bitmap, ImageDraw, Scene};
use std::collections::HashMap;

/// A texture not drawn for this many frames is released.
const KEEP_FRAMES: u64 = 8;
/// Bytes per vertex: position (2 x f32), texture coordinate (2 x f32), opacity (f32).
const VERTEX_SIZE: usize = 20;

const SHADER: &str = r"
struct Globals {
    resolution: vec2<f32>,
    pad: vec2<f32>,
};
@group(0) @binding(0) var<uniform> globals: Globals;
@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var smooth_sampler: sampler;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) alpha: f32,
};

@vertex
fn vs(@location(0) pixel: vec2<f32>, @location(1) uv: vec2<f32>, @location(2) alpha: f32) -> VertexOut {
    var out: VertexOut;
    out.position = vec4<f32>(
        pixel.x / globals.resolution.x * 2.0 - 1.0,
        1.0 - pixel.y / globals.resolution.y * 2.0,
        0.0,
        1.0,
    );
    out.uv = uv;
    out.alpha = alpha;
    return out;
}

@fragment
fn fs(in: VertexOut) -> @location(0) vec4<f32> {
    let texel = textureSample(image, smooth_sampler, in.uv);
    return vec4<f32>(texel.rgb, texel.a * in.alpha);
}
";

struct Texture {
    bind_group: wgpu::BindGroup,
    last_used: u64,
}

/// Pipeline, textures and vertices for the frame's images.
pub(super) struct Images {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    textures: HashMap<u64, Texture>,
    vertices: GrowBuffer,
    frame: u64,
}

impl Images {
    pub(super) fn new(
        device: &wgpu::Device,
        globals: &Globals,
        format: wgpu::TextureFormat,
        samples: u32,
    ) -> Self {
        const ATTRIBUTES: [wgpu::VertexAttribute; 3] =
            wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32];
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("images"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("image"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("images"),
            bind_group_layouts: &[Some(&globals.layout), Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("images"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: VERTEX_SIZE as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &ATTRIBUTES,
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(ALPHA),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("image"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            pipeline,
            layout,
            sampler,
            textures: HashMap::new(),
            vertices: GrowBuffer::new("images"),
            frame: 0,
        }
    }

    fn upload_texture(&self, device: &wgpu::Device, queue: &wgpu::Queue, bitmap: &Bitmap) -> wgpu::BindGroup {
        let size = wgpu::Extent3d {
            width: bitmap.width,
            height: bitmap.height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("image"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            texture.as_image_copy(),
            &bitmap.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bitmap.width * 4),
                rows_per_image: Some(bitmap.height),
            },
            size,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("image"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    /// Uploads this frame's new textures and all image quads; releases textures that are no longer drawn.
    pub(super) fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        max_side: u32,
    ) {
        self.frame += 1;
        let frame = self.frame;
        let mut bytes = Vec::with_capacity(scene.images().len() * 6 * VERTEX_SIZE);
        for draw in scene.images() {
            let bitmap = &draw.bitmap;
            // A texture larger than the device allows would be a GPU error; such an image is left out.
            if bitmap.width > max_side || bitmap.height > max_side {
                continue;
            }
            match self.textures.get_mut(&draw.key) {
                Some(t) => t.last_used = frame,
                None => {
                    let bind_group = self.upload_texture(device, queue, bitmap);
                    self.textures.insert(
                        draw.key,
                        Texture {
                            bind_group,
                            last_used: frame,
                        },
                    );
                }
            }
            push_quad(&mut bytes, draw);
        }
        self.textures.retain(|_, t| frame - t.last_used <= KEEP_FRAMES);
        self.vertices.upload(device, queue, &bytes);
    }

    /// Draws image `index` of the scene. The globals must be bound at group 0.
    pub(super) fn draw(&self, pass: &mut wgpu::RenderPass<'_>, scene: &Scene, index: u32, max_side: u32) {
        // Images that were left out by `upload` have no vertices; count the ones before this one.
        let drawable = |d: &ImageDraw| d.bitmap.width <= max_side && d.bitmap.height <= max_side;
        let Some(draw) = scene.images().get(index as usize) else {
            return;
        };
        if !drawable(draw) {
            return;
        }
        let (Some(texture), Some(buffer)) = (self.textures.get(&draw.key), self.vertices.get()) else {
            return;
        };
        let slot = scene.images()[..index as usize]
            .iter()
            .filter(|d| drawable(d))
            .count() as u32;
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(1, &texture.bind_group, &[]);
        pass.set_vertex_buffer(0, buffer.slice(..));
        pass.draw(slot * 6..slot * 6 + 6, 0..1);
    }

    /// Number of textures held.
    #[cfg(test)]
    pub(super) fn textures(&self) -> usize {
        self.textures.len()
    }
}

/// Two triangles for the image's quad.
fn push_quad(bytes: &mut Vec<u8>, draw: &ImageDraw) {
    let [tl, tr, br, bl] = draw.corners;
    let corners = [
        (tl, [0.0, 0.0]),
        (tr, [1.0, 0.0]),
        (br, [1.0, 1.0]),
        (tl, [0.0, 0.0]),
        (br, [1.0, 1.0]),
        (bl, [0.0, 1.0]),
    ];
    for (p, uv) in corners {
        for v in [p[0], p[1], uv[0], uv[1], draw.alpha] {
            bytes.extend_from_slice(&v.to_ne_bytes());
        }
    }
}
