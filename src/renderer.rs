mod edges;
mod metal;

use crate::{
    Mode, Viewer,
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
    scene: Option<Scene>,
    revision: u64,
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
        if frame.rt.state.camera.animating() {
            if frame.rt.reduced_motion() {
                frame.rt.state.camera.finish_animation();
                frame.rt.invalidate();
            }
            frame.request_redraw();
        }
        let Some(doc) = &frame.rt.state.document else {
            self.release_gpu();
            frame.draw_ui();
            return;
        };
        let mesh = &doc.mesh;
        let display = frame.rt.state.display;
        let changed = self.revision != doc.revision;
        if self.scene.is_none() || changed {
            let texture = metal::vertices(frame.device, &mesh.vertices);
            match (&mut self.scene, texture.as_ref()) {
                (Some(scene), Some(view)) if scene.native_vertices.is_none() => {
                    let layout = scene.solid.get_bind_group_layout(0);
                    scene.bindings = bindings(frame.device, &layout, &scene.uniforms, Some(view));
                }
                (Some(scene), None) if scene.native_vertices.is_some() => {
                    scene.native_vertices =
                        Some(vertex_buffer(frame, mesh, scene.native_vertices.take()));
                }
                // Vertex fetch determines the pipeline layout.
                _ => self.scene = Some(Scene::new(frame, mesh, texture.as_ref())),
            }
            self.revision = doc.revision;
        }
        let scene = self.scene.as_mut().unwrap();
        if scene.targets.size != frame.size {
            scene.targets = Targets::new(frame);
        }
        if display.mode != Mode::Solid {
            if changed || scene.edges.is_none() {
                let (indices, features) = edges::indices(&mesh.vertices);
                let buffer = upload(
                    frame,
                    scene.edges.take().map(|l| l.buffer),
                    gpu::BufferUsages::INDEX,
                    bytemuck::cast_slice(&indices),
                );
                scene.edges = Some(Lines {
                    buffer,
                    features,
                    all: indices.len() as u32,
                });
            }
        } else if changed {
            scene.edges = None;
        }
        let min_z = mesh.min_z;
        let vertex_count = mesh.vertices.len() as u32;
        let camera = &frame.rt.state.camera;
        let background = display.background.unwrap_or(if frame.rt.env().system_dark {
            [0.016, 0.019, 0.024]
        } else {
            [0.84, 0.86, 0.9]
        });
        let light = glam::Vec3::from(background).dot(glam::Vec3::new(0.213, 0.715, 0.072)) > 0.35;
        let wire = display.mode == Mode::Wireframe;
        let (width, height) = frame.size;
        // Fit above the toolbar, but still draw beneath it while panning and zooming.
        let inset = crate::toolbar::BOTTOM_INSET * frame.rt.env().scale;
        let available = (height as f32 - inset).max(1.0);
        let fraction = available / height as f32;
        let viewport = glam::Mat4::from_translation(glam::Vec3::Y * (1.0 - fraction))
            * glam::Mat4::from_scale(glam::Vec3::new(1.0, fraction, 1.0));
        let projection = viewport * camera.view_projection(width as f32 / available);
        let uniforms = Uniforms {
            view_projection: projection.to_cols_array(),
            // The view direction interpolates with the projection during alignment.
            view_origin: (camera.eye() - camera.target() * (1.0 - camera.perspective())).to_array(),
            srgb: frame.format.is_srgb() as u32,
            back: camera.back().to_array(),
            perspective: camera.perspective(),
            model: display.model.unwrap_or_default(),
            override_color: display.model.is_some() as u32,
            ink: if wire && !light {
                [0.55, 0.77, 1.0]
            } else {
                [0.008, 0.012, 0.022]
            },
            min_z,
            grid: background.map(|c| if light { c * 0.68 } else { c + 0.07 }),
            half_grid: 12,
            background,
            wire: wire as u32,
        };
        frame.write_buffer(&scene.uniforms, 0, bytemuck::bytes_of(&uniforms));
        let [r, g, b] = if frame.format.is_srgb() {
            background
        } else {
            background.map(rune::color::extended_srgb_encode)
        };
        let mut pass = frame.encoder.begin_render_pass(&gpu::RenderPassDescriptor {
            color_attachments: &[Some(gpu::RenderPassColorAttachment {
                view: &scene.targets.color,
                resolve_target: Some(frame.target),
                depth_slice: None,
                ops: gpu::Operations {
                    load: gpu::LoadOp::Clear(gpu::Color {
                        r: r.into(),
                        g: g.into(),
                        b: b.into(),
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
        pass.set_bind_group(0, &scene.bindings, &[]);
        if display.grid || display.axes {
            pass.set_pipeline(&scene.guides);
            if display.grid {
                // Two line segments per grid coordinate, after the three axes.
                let cells = uniforms.half_grid * 2;
                pass.draw(6..6 + 4 * (cells + 1), 0..1);
            }
            if display.axes {
                pass.draw(0..6, 0..1);
            }
        }
        if let Some(vertices) = &scene.native_vertices {
            pass.set_vertex_buffer(0, vertices.slice(..));
        }
        if !wire {
            pass.set_pipeline(&scene.solid);
            pass.draw(0..vertex_count, 0..1);
        }
        if display.mode != Mode::Solid
            && let Some(edges) = &scene.edges
        {
            pass.set_pipeline(&scene.lines);
            pass.set_index_buffer(edges.buffer.slice(..), gpu::IndexFormat::Uint32);
            let count = if wire { edges.all } else { edges.features };
            pass.draw_indexed(0..count, 0, 0..1);
        }
        drop(pass);
        frame.prepare_ui();
        frame.ui.draw_over(frame.encoder, frame.target);
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    view_projection: [f32; 16],
    view_origin: [f32; 3],
    srgb: u32,
    back: [f32; 3],
    perspective: f32,
    model: [f32; 3],
    override_color: u32,
    ink: [f32; 3],
    min_z: f32,
    grid: [f32; 3],
    half_grid: u32,
    background: [f32; 3],
    wire: u32,
}

struct Targets {
    size: (u32, u32),
    color: gpu::TextureView,
    depth: gpu::TextureView,
}

impl Targets {
    fn new(frame: &Frame<'_, Viewer>) -> Self {
        let attachment = |format| metal::attachment(frame.device, frame.size, format);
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
    native_vertices: Option<gpu::Buffer>,
    uniforms: gpu::Buffer,
    bindings: gpu::BindGroup,
    solid: gpu::RenderPipeline,
    lines: gpu::RenderPipeline,
    guides: gpu::RenderPipeline,
    edges: Option<Lines>,
}

struct Lines {
    buffer: gpu::Buffer,
    features: u32,
    all: u32,
}

fn upload(
    frame: &Frame<'_, Viewer>,
    previous: Option<gpu::Buffer>,
    usage: gpu::BufferUsages,
    data: &[u8],
) -> gpu::Buffer {
    let len = data.len() as u64;
    if let Some(buffer) = previous.filter(|b| (len..2 * len).contains(&b.size())) {
        // Rune's direct writer preserves buffers still in use by earlier frames.
        if !gpu::direct::try_direct().is_some_and(|write| write(&buffer, 0, data)) {
            frame.queue.write_buffer(&buffer, 0, data);
        }
        return buffer;
    }
    frame
        .device
        .create_buffer_init(&gpu::util::BufferInitDescriptor {
            label: Some("Model geometry"),
            contents: data,
            usage: usage | gpu::BufferUsages::COPY_DST,
        })
}

fn vertex_buffer(
    frame: &Frame<'_, Viewer>,
    mesh: &Mesh,
    previous: Option<gpu::Buffer>,
) -> gpu::Buffer {
    upload(
        frame,
        previous,
        gpu::BufferUsages::VERTEX,
        bytemuck::cast_slice(&mesh.vertices),
    )
}

fn bindings(
    device: &gpu::Device,
    layout: &gpu::BindGroupLayout,
    uniforms: &gpu::Buffer,
    texture: Option<&gpu::TextureView>,
) -> gpu::BindGroup {
    let mut entries = vec![gpu::BindGroupEntry {
        binding: 0,
        resource: uniforms.as_entire_binding(),
    }];
    if let Some(view) = texture {
        entries.push(gpu::BindGroupEntry {
            binding: 1,
            resource: gpu::BindingResource::TextureView(view),
        });
    }
    device.create_bind_group(&gpu::BindGroupDescriptor {
        label: None,
        layout,
        entries: &entries,
    })
}

impl Scene {
    fn new(frame: &Frame<'_, Viewer>, mesh: &Mesh, texture: Option<&gpu::TextureView>) -> Self {
        let device = frame.device;
        let native_vertices = texture.is_none().then(|| vertex_buffer(frame, mesh, None));
        let uniforms = device.create_buffer(&gpu::BufferDescriptor {
            label: Some("Camera"),
            size: size_of::<Uniforms>() as u64,
            usage: gpu::BufferUsages::UNIFORM | gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut entries = vec![gpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: gpu::ShaderStages::VERTEX_FRAGMENT,
            ty: gpu::BindingType::Buffer {
                ty: gpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }];
        if texture.is_some() {
            entries.push(gpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: gpu::ShaderStages::VERTEX,
                ty: gpu::BindingType::Texture {
                    sample_type: gpu::TextureSampleType::Uint,
                    view_dimension: gpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            });
        }
        let layout = device.create_bind_group_layout(&gpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &entries,
        });
        let bindings = bindings(device, &layout, &uniforms, texture);
        let shader = device
            .create_shader_metallib(
                Some("Facet"),
                include_bytes!(concat!(env!("OUT_DIR"), "/mesh.metallib")),
                &[
                    ("vertex_main", [0; 3]),
                    ("shared_main", [0; 3]),
                    ("shared_edge", [0; 3]),
                    ("fragment_main", [0; 3]),
                    ("edge_vertex", [0; 3]),
                    ("guide_vertex", [0; 3]),
                    ("line_fragment", [0; 3]),
                ],
            )
            .expect("Load bundled model shaders");
        let layout = device.create_pipeline_layout(&gpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |vertex, line, buffers: &[Option<gpu::VertexBufferLayout<'_>>]| {
            device.create_render_pipeline(&gpu::RenderPipelineDescriptor {
                label: Some(vertex),
                layout: Some(&layout),
                vertex: gpu::VertexState {
                    module: &shader,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: gpu::PrimitiveState {
                    topology: if line {
                        gpu::PrimitiveTopology::LineList
                    } else {
                        gpu::PrimitiveTopology::TriangleList
                    },
                    ..Default::default()
                },
                depth_stencil: Some(gpu::DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: Some(!line),
                    depth_compare: Some(gpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: gpu::MultisampleState {
                    count: SAMPLES,
                    ..Default::default()
                },
                fragment: Some(gpu::FragmentState {
                    module: &shader,
                    entry_point: Some(if line {
                        "line_fragment"
                    } else {
                        "fragment_main"
                    }),
                    compilation_options: Default::default(),
                    targets: &[Some(gpu::ColorTargetState {
                        format: frame.format,
                        blend: None,
                        write_mask: gpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let buffers = [Some(gpu::VertexBufferLayout {
            array_stride: size_of::<Vertex>() as u64,
            step_mode: gpu::VertexStepMode::Vertex,
            attributes: &gpu::vertex_attr_array![0 => Float32x3, 1 => Snorm16x4, 2 => Unorm16x4],
        })];
        Self {
            device: frame.device_key(),
            format: frame.format,
            targets: Targets::new(frame),
            native_vertices,
            uniforms,
            bindings,
            solid: if texture.is_some() {
                pipeline("shared_main", false, &[])
            } else {
                pipeline("vertex_main", false, &buffers)
            },
            lines: if texture.is_some() {
                pipeline("shared_edge", true, &[])
            } else {
                pipeline("edge_vertex", true, &buffers)
            },
            guides: pipeline("guide_vertex", true, &[]),
            edges: None,
        }
    }
}
