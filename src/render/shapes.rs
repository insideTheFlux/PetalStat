//! GPU side of the canvas: the scene's triangles, drawn with alpha or additive blending.

use crate::canvas::{Blend, Scene, VERTEX_SIZE};

const SHADER: &str = r"
struct Globals {
    resolution: vec2<f32>,
    pad: vec2<f32>,
};
@group(0) @binding(0) var<uniform> globals: Globals;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs(@location(0) pixel: vec2<f32>, @location(1) color: vec4<f32>) -> VertexOut {
    var out: VertexOut;
    out.position = vec4<f32>(
        pixel.x / globals.resolution.x * 2.0 - 1.0,
        1.0 - pixel.y / globals.resolution.y * 2.0,
        0.0,
        1.0,
    );
    out.color = color;
    return out;
}

@fragment
fn fs(in: VertexOut) -> @location(0) vec4<f32> {
    return in.color;
}
";

/// Processing's `BLEND`: straight alpha over the pixels below. The target stays opaque.
pub(super) const ALPHA: wgpu::BlendState = wgpu::BlendState::ALPHA_BLENDING;

/// Leaves the target's alpha channel as it is.
pub(super) const KEEP_ALPHA: wgpu::BlendComponent = wgpu::BlendComponent {
    src_factor: wgpu::BlendFactor::Zero,
    dst_factor: wgpu::BlendFactor::One,
    operation: wgpu::BlendOperation::Add,
};

/// Processing's `ADD`: `dst + src * alpha`. The target's alpha is left alone.
pub(super) const ADD: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: KEEP_ALPHA,
};

/// The frame size, shared by every pipeline that works in pixels.
pub(super) struct Globals {
    buffer: wgpu::Buffer,
    pub(super) layout: wgpu::BindGroupLayout,
    pub(super) bind_group: wgpu::BindGroup,
}

impl Globals {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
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
            label: Some("globals"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        Self {
            buffer,
            layout,
            bind_group,
        }
    }

    pub(super) fn update(&self, queue: &wgpu::Queue, width: u32, height: u32) {
        let values = [width as f32, height as f32, 0.0, 0.0];
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_ne_bytes()).collect();
        queue.write_buffer(&self.buffer, 0, &bytes);
    }
}

/// A GPU vertex buffer that is replaced by a larger one when the data outgrows it.
pub(super) struct GrowBuffer {
    label: &'static str,
    buffer: Option<wgpu::Buffer>,
    capacity: u64,
}

impl GrowBuffer {
    pub(super) fn new(label: &'static str) -> Self {
        Self {
            label,
            buffer: None,
            capacity: 0,
        }
    }

    /// Copies `bytes` (a multiple of four long) to the start of the buffer.
    pub(super) fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let needed = bytes.len() as u64;
        if self.buffer.is_none() || self.capacity < needed {
            let capacity = needed.next_power_of_two().max(4096);
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(self.label),
                size: capacity,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.capacity = capacity;
        }
        if let Some(buffer) = &self.buffer {
            queue.write_buffer(buffer, 0, bytes);
        }
    }

    pub(super) fn get(&self) -> Option<&wgpu::Buffer> {
        self.buffer.as_ref()
    }
}

/// What differs between the pipelines that draw canvas triangles.
pub(super) struct Variant {
    pub(super) label: &'static str,
    pub(super) format: wgpu::TextureFormat,
    pub(super) samples: u32,
    pub(super) blend: wgpu::BlendState,
}

/// Builds a pipeline that draws canvas vertices into a target described by `variant`.
pub(super) fn pipeline(device: &wgpu::Device, globals: &Globals, variant: &Variant) -> wgpu::RenderPipeline {
    const ATTRIBUTES: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![0 => Float32x2, 1 => Unorm8x4];
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("shapes"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("shapes"),
        bind_group_layouts: &[Some(&globals.layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(variant.label),
        layout: Some(&layout),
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
            count: variant.samples,
            ..Default::default()
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: variant.format,
                blend: Some(variant.blend),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// The frame's triangles on the GPU.
pub(super) struct Shapes {
    alpha: wgpu::RenderPipeline,
    add: wgpu::RenderPipeline,
    vertices: GrowBuffer,
}

impl Shapes {
    pub(super) fn new(
        device: &wgpu::Device,
        globals: &Globals,
        format: wgpu::TextureFormat,
        samples: u32,
    ) -> Self {
        let variant = |label, blend| Variant {
            label,
            format,
            samples,
            blend,
        };
        Self {
            alpha: pipeline(device, globals, &variant("shapes alpha", ALPHA)),
            add: pipeline(device, globals, &variant("shapes add", ADD)),
            vertices: GrowBuffer::new("shapes"),
        }
    }

    pub(super) fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, scene: &Scene) {
        self.vertices.upload(device, queue, scene.vertex_bytes());
    }

    /// Draws vertices `start..end` with `blend`. The globals bind group must be set.
    pub(super) fn draw(&self, pass: &mut wgpu::RenderPass<'_>, blend: Blend, start: u32, end: u32) {
        let Some(buffer) = self.vertices.get() else {
            return;
        };
        pass.set_pipeline(match blend {
            Blend::Alpha => &self.alpha,
            Blend::Add => &self.add,
        });
        pass.set_vertex_buffer(0, buffer.slice(..));
        pass.draw(start..end, 0..1);
    }
}
