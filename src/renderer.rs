use crate::{
    Viewer,
    mesh::{Mesh, Vertex},
};
use rune::{
    Compositor, Frame,
    compose::DeviceKey,
    wgpu::{self as gpu, util::DeviceExt},
};

const SAMPLES: u32 = 4;
const DEPTH: gpu::TextureFormat = gpu::TextureFormat::Depth32Float;

#[derive(Default)]
pub struct Renderer {
    mesh: Option<Mesh>,
    scene: Option<Scene>,
}

impl Compositor<Viewer> for Renderer {
    fn release_gpu(&mut self) {
        self.scene = None;
    }

    fn render(&mut self, frame: &mut Frame<'_, Viewer>) {
        if self
            .scene
            .as_ref()
            .is_some_and(|s| s.device != frame.device_key() || s.format != frame.format)
        {
            self.release_gpu();
        }
        if let Some(doc) = &mut frame.rt.state.document
            && let Some(mesh) = doc.pending_mesh.take()
        {
            if let Some(scene) = &mut self.scene {
                scene.vertices = vertex_buffer(frame.device, &mesh);
            }
            self.mesh = Some(mesh);
        }
        let Some(mesh) = &self.mesh else {
            frame.draw_ui();
            return;
        };
        let scene = self.scene.get_or_insert_with(|| Scene::new(frame, mesh));
        if scene.targets.size != frame.size {
            scene.targets = Targets::new(frame);
        }

        let camera = &frame.rt.state.camera;
        let (width, height) = frame.size;
        let uniforms = Uniforms {
            view_projection: camera
                .view_projection(width as f32 / height as f32)
                .to_cols_array(),
            eye: camera.eye().to_array(),
            srgb: frame.format.is_srgb() as u32,
        };
        frame.write_buffer(&scene.uniforms, 0, bytemuck::bytes_of(&uniforms));
        let bg = if frame.format.is_srgb() { 0.016 } else { 0.133 };
        let mut pass = frame.encoder.begin_render_pass(&gpu::RenderPassDescriptor {
            color_attachments: &[Some(gpu::RenderPassColorAttachment {
                view: &scene.targets.color,
                resolve_target: Some(frame.target),
                depth_slice: None,
                ops: gpu::Operations {
                    load: gpu::LoadOp::Clear(gpu::Color {
                        r: bg,
                        g: bg,
                        b: bg,
                        a: 1.0,
                    }),
                    store: gpu::StoreOp::Discard,
                },
            })],
            depth_stencil_attachment: Some(gpu::RenderPassDepthStencilAttachment {
                view: &scene.targets.depth,
                depth_ops: Some(gpu::Operations {
                    load: gpu::LoadOp::Clear(1.0),
                    store: gpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&scene.pipeline);
        pass.set_bind_group(0, &scene.bindings, &[]);
        pass.set_vertex_buffer(0, scene.vertices.slice(..));
        pass.draw(0..mesh.vertices.len() as u32, 0..1);
        drop(pass);
        frame.prepare_ui();
        frame.ui.draw_over(frame.encoder, frame.target);
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    view_projection: [f32; 16],
    eye: [f32; 3],
    srgb: u32,
}

struct Targets {
    size: (u32, u32),
    color: gpu::TextureView,
    depth: gpu::TextureView,
}

impl Targets {
    fn new(frame: &Frame<'_, Viewer>) -> Self {
        let attachment = |format| {
            frame
                .device
                .create_texture(&gpu::TextureDescriptor {
                    label: None,
                    size: gpu::Extent3d {
                        width: frame.size.0,
                        height: frame.size.1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: SAMPLES,
                    dimension: gpu::TextureDimension::D2,
                    format,
                    usage: gpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        Self {
            size: frame.size,
            color: attachment(frame.format),
            depth: attachment(DEPTH),
        }
    }
}

struct Scene {
    device: DeviceKey,
    format: gpu::TextureFormat,
    targets: Targets,
    vertices: gpu::Buffer,
    uniforms: gpu::Buffer,
    bindings: gpu::BindGroup,
    pipeline: gpu::RenderPipeline,
}

fn vertex_buffer(device: &gpu::Device, mesh: &Mesh) -> gpu::Buffer {
    device.create_buffer_init(&gpu::util::BufferInitDescriptor {
        label: Some("STL triangles"),
        contents: bytemuck::cast_slice(&mesh.vertices),
        usage: gpu::BufferUsages::VERTEX,
    })
}

impl Scene {
    fn new(frame: &Frame<'_, Viewer>, mesh: &Mesh) -> Self {
        let device = frame.device;
        let vertices = vertex_buffer(device, mesh);
        let uniforms = device.create_buffer(&gpu::BufferDescriptor {
            label: Some("Camera"),
            size: size_of::<Uniforms>() as u64,
            usage: gpu::BufferUsages::UNIFORM | gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&gpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[gpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: gpu::ShaderStages::VERTEX_FRAGMENT,
                ty: gpu::BindingType::Buffer {
                    ty: gpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let bindings = device.create_bind_group(&gpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[gpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            }],
        });
        let pipeline = pipeline(device, frame.format, &layout);
        Self {
            device: frame.device_key(),
            format: frame.format,
            targets: Targets::new(frame),
            vertices,
            uniforms,
            bindings,
            pipeline,
        }
    }
}

fn pipeline(
    device: &gpu::Device,
    format: gpu::TextureFormat,
    bindings: &gpu::BindGroupLayout,
) -> gpu::RenderPipeline {
    let shader = device.create_shader_module(gpu::include_wgsl!("mesh.wgsl"));
    let layout = device.create_pipeline_layout(&gpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(bindings)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&gpu::RenderPipelineDescriptor {
        label: Some("STL"),
        layout: Some(&layout),
        vertex: gpu::VertexState {
            module: &shader,
            entry_point: Some("vertex_main"),
            compilation_options: Default::default(),
            buffers: &[Some(gpu::VertexBufferLayout {
                array_stride: size_of::<Vertex>() as u64,
                step_mode: gpu::VertexStepMode::Vertex,
                attributes: &gpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3],
            })],
        },
        primitive: Default::default(),
        depth_stencil: Some(gpu::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(true),
            depth_compare: Some(gpu::CompareFunction::Less),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: gpu::MultisampleState {
            count: SAMPLES,
            ..Default::default()
        },
        fragment: Some(gpu::FragmentState {
            module: &shader,
            entry_point: Some("fragment_main"),
            compilation_options: Default::default(),
            targets: &[Some(gpu::ColorTargetState {
                format,
                blend: None,
                write_mask: gpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}
