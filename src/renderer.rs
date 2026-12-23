mod edges;
mod metal;
mod pipelines;
mod textures;
use pipelines::Pipelines;
use std::{cell::RefCell, rc::Rc};

use crate::{Mode, Viewer, mesh::Vertex};
use rune::{
    Compositor, Frame,
    wgpu::{self as gpu, util::DeviceExt},
};

const SAMPLES: u32 = 4;
const DEPTH: gpu::TextureFormat = gpu::TextureFormat::Depth32Float;

#[derive(Default)]
pub struct Renderer {
    scene: Option<Scene>,
    warming: Option<Rc<Pipelines>>,
}

pub type MeshBindings = Rc<RefCell<Option<gpu::BindGroup>>>;

impl Drop for Scene {
    fn drop(&mut self) {
        self.bindings.take();
    }
}

impl Compositor<Viewer> for Renderer {
    fn release_gpu(&mut self) {
        self.scene = None;
        self.warming = None;
    }

    fn render(&mut self, frame: &mut Frame<'_, Viewer>) {
        if self.scene.as_ref().is_some_and(|s| {
            s.pipelines.device != frame.device.key() || s.pipelines.format != frame.format
        }) {
            self.release_gpu();
        }
        if frame.rt.state.drawing() {
            let height =
                (frame.size.1 as f32 - crate::toolbar::BOTTOM_INSET * frame.rt.env().scale).max(1.);
            let aspect = frame.size.0.max(1) as f32 / height;
            if frame.rt.state.drawing_aspect.replace(aspect).is_none() {
                frame.rt.state.fit();
                frame.rt.state.camera.finish_animation();
            }
        }
        if frame.rt.state.camera.animating() {
            if frame.rt.reduced_motion() {
                frame.rt.state.camera.finish_animation();
                frame.rt.invalidate();
            }
            frame.request_redraw();
        }
        let Some(doc) = &frame.rt.state.document else {
            self.scene = None;
            // Keep the shared pipelines warm while a slow import shows its loading view.
            self.warming = frame
                .rt
                .state
                .source
                .as_ref()
                .filter(|source| source.error.is_none())
                .map(|_| Pipelines::get(frame.device, frame.format, true));
            frame.draw_ui();
            return;
        };
        let mesh = &doc.mesh;
        let display = frame.rt.state.display;
        let upload_mesh = self.scene.is_none() || doc.bindings.borrow().is_none();
        if upload_mesh {
            let texture = if mesh.info.segments > 0 {
                None
            } else {
                metal::vertices(frame.device, &mesh.vertices)
            };
            let scene = match &mut self.scene {
                Some(scene)
                    if scene.native_vertices.is_some() == texture.is_none()
                        && Rc::ptr_eq(&scene.bindings, &doc.bindings) =>
                {
                    scene
                }
                // Vertex fetch determines the pipeline layout.
                _ => self
                    .scene
                    .insert(Scene::new(frame, texture.is_some(), doc.bindings.clone())),
            };
            if texture.is_none() {
                scene.native_vertices = Some(upload(
                    frame,
                    scene.native_vertices.take(),
                    gpu::BufferUsages::VERTEX,
                    bytemuck::cast_slice(&mesh.vertices),
                ));
            }
            let group = bindings(frame.device, scene, texture.as_ref());
            scene.bindings.replace(Some(group));
            scene.triangles = (!mesh.indices.is_empty()).then(|| {
                upload(
                    frame,
                    scene.triangles.take(),
                    gpu::BufferUsages::INDEX,
                    bytemuck::cast_slice(&mesh.indices),
                )
            });
            scene.materials = textures::Materials::new(
                frame.device,
                frame.queue,
                frame.encoder,
                &scene.pipelines,
                &mesh.textures,
            );
            self.warming = None;
        }
        let scene = self.scene.as_mut().unwrap();
        if scene.targets.size != frame.size {
            scene.targets = Targets::new(frame);
        }
        scene.edges.prepare(frame, mesh, upload_mesh);
        let min_z = mesh.min_z;
        let vertex_count = (mesh.info.triangles * 3) as u32;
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
            viewport: [
                width as f32 / frame.rt.env().scale,
                height as f32 / frame.rt.env().scale,
            ],
        };
        frame.write_buffer(&scene.uniforms, 0, bytemuck::bytes_of(&uniforms));
        let doc = frame.rt.state.document.as_ref().unwrap();
        let mesh = &doc.mesh;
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
        let bindings = scene.bindings.borrow();
        pass.set_bind_group(0, bindings.as_ref().unwrap(), &[]);
        if display.grid || display.axes {
            pass.set_pipeline(&scene.pipelines.guides);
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
        if mesh.info.segments > 0 {
            pass.set_pipeline(&scene.pipelines.profile);
            // Each instance consumes two endpoints. Six vertex IDs form its
            // screen-space quad, with the draw's first ID encoding the style.
            let mut stroke = |range: std::ops::Range<u32>, style: u32| {
                pass.draw(style * 6..style * 6 + 6, range.start / 2..range.end / 2);
            };
            doc.inspection.draw(
                mesh.vertices.len() as u32,
                |i| mesh.components[i].vertices.clone(),
                |range, instances| stroke(range, instances.start),
            );
            if let Some((range, style)) = frame.rt.state.toolbar.preview(doc) {
                stroke(range, 3 - style);
            }
        } else {
            pass.set_pipeline(if wire {
                &scene.pipelines.wire
            } else {
                &scene.pipelines.solid
            });
            if let Some(indices) = &scene.triangles {
                pass.set_index_buffer(indices.slice(..), gpu::IndexFormat::Uint32);
                let materials = scene
                    .materials
                    .as_ref()
                    .filter(|_| !wire && display.model.is_none());
                if let Some(materials) = materials {
                    pass.set_vertex_buffer(
                        u32::from(scene.native_vertices.is_some()),
                        materials.uv.slice(..),
                    );
                }
                doc.inspection.draw(
                    vertex_count,
                    |i| doc.mesh.components[i].indices.clone(),
                    |range, instances| {
                        if let Some(materials) = materials {
                            materials.draw(
                                &mut pass,
                                &scene.pipelines,
                                &mesh.textures.ranges,
                                range,
                                instances,
                            );
                        } else {
                            pass.draw_indexed(range, 0, instances);
                        }
                    },
                );
            } else {
                pass.draw(0..vertex_count, 0..1);
            }
            if display.mode == Mode::Edges {
                scene
                    .edges
                    .draw(&mut pass, &scene.pipelines.lines, &doc.inspection);
            }
            if let Some((range, style)) = frame.rt.state.toolbar.preview(doc)
                && let Some(indices) = &scene.triangles
            {
                pass.set_pipeline(&scene.pipelines.preview);
                pass.set_index_buffer(indices.slice(..), gpu::IndexFormat::Uint32);
                pass.draw_indexed(range, 0, style..style + 1);
            }
        }
        drop(pass);
        drop(bindings);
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
    viewport: [f32; 2],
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
    pipelines: Rc<Pipelines>,
    targets: Targets,
    native_vertices: Option<gpu::Buffer>,
    uniforms: gpu::Buffer,
    bindings: MeshBindings,
    materials: Option<textures::Materials>,
    triangles: Option<gpu::Buffer>,
    edges: edges::Outlines,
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

fn bindings(
    device: &gpu::Device,
    scene: &Scene,
    texture: Option<&gpu::TextureView>,
) -> gpu::BindGroup {
    let camera = gpu::BindGroupEntry {
        binding: 0,
        resource: scene.uniforms.as_entire_binding(),
    };
    let entries: &[_] = match texture {
        None => &[camera],
        Some(view) => &[
            camera,
            gpu::BindGroupEntry {
                binding: 1,
                resource: gpu::BindingResource::TextureView(view),
            },
        ],
    };
    device.create_bind_group(&gpu::BindGroupDescriptor {
        label: None,
        layout: &scene.pipelines.solid.get_bind_group_layout(0),
        entries,
    })
}

impl Scene {
    fn new(frame: &Frame<'_, Viewer>, texture: bool, bindings: MeshBindings) -> Self {
        let device = frame.device;
        let uniforms = device.create_buffer(&gpu::BufferDescriptor {
            label: Some("Camera"),
            size: size_of::<Uniforms>() as u64,
            usage: gpu::BufferUsages::UNIFORM | gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let pipelines = Pipelines::get(device, frame.format, texture);
        Self {
            targets: Targets::new(frame),
            native_vertices: None,
            bindings,
            uniforms,
            pipelines,
            materials: None,
            triangles: None,
            edges: Default::default(),
        }
    }
}
