//! The 3D pass: triangles whose positions were projected on the CPU (pixels plus a depth), drawn with a depth
//! buffer so nearer surfaces hide farther ones. Opaque triangles write depth; blended ones (translucent water,
//! contour lines) are tested against it but do not write it, and are drawn after the opaque ones in the order
//! they were added.

use super::shapes::{ALPHA, Globals, GrowBuffer};
use crate::canvas::{MESH_VERTEX_SIZE, Scene};

/// Depth buffer format.
pub(super) const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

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
fn vs(@location(0) position: vec3<f32>, @location(1) color: vec4<f32>) -> VertexOut {
    var out: VertexOut;
    out.position = vec4<f32>(
        position.x / globals.resolution.x * 2.0 - 1.0,
        1.0 - position.y / globals.resolution.y * 2.0,
        position.z,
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

/// Pipelines and vertex buffers of the 3D pass.
pub(super) struct Mesh {
    opaque: wgpu::RenderPipeline,
    blended: wgpu::RenderPipeline,
    opaque_vertices: GrowBuffer,
    blended_vertices: GrowBuffer,
}

impl Mesh {
    pub(super) fn new(
        device: &wgpu::Device,
        globals: &Globals,
        format: wgpu::TextureFormat,
        samples: u32,
    ) -> Self {
        const ATTRIBUTES: [wgpu::VertexAttribute; 2] =
            wgpu::vertex_attr_array![0 => Float32x3, 1 => Unorm8x4];
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mesh"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mesh"),
            bind_group_layouts: &[Some(&globals.layout)],
            immediate_size: 0,
        });
        let build = |label: &'static str, blend: Option<wgpu::BlendState>, write_depth: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: MESH_VERTEX_SIZE as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &ATTRIBUTES,
                    })],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(write_depth),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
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
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            opaque: build("mesh opaque", None, true),
            blended: build("mesh blended", Some(ALPHA), false),
            opaque_vertices: GrowBuffer::new("mesh opaque"),
            blended_vertices: GrowBuffer::new("mesh blended"),
        }
    }

    pub(super) fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, scene: &Scene) {
        self.opaque_vertices.upload(device, queue, scene.mesh_bytes(true));
        self.blended_vertices
            .upload(device, queue, scene.mesh_bytes(false));
    }

    /// Draws the opaque triangles, then the blended ones. The globals must be bound at group 0.
    pub(super) fn draw(&self, pass: &mut wgpu::RenderPass<'_>, scene: &Scene) {
        let lists = [
            (&self.opaque, &self.opaque_vertices, scene.mesh_vertex_count(true)),
            (
                &self.blended,
                &self.blended_vertices,
                scene.mesh_vertex_count(false),
            ),
        ];
        for (pipeline, vertices, count) in lists {
            let Some(buffer) = vertices.get() else { continue };
            if count == 0 {
                continue;
            }
            pass.set_pipeline(pipeline);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..count, 0..1);
        }
    }
}
