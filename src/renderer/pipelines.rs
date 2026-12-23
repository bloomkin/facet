use super::{DEPTH, SAMPLES, Vertex};
use rune::wgpu as gpu;
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

pub(super) struct Pipelines {
    pub device: gpu::DeviceKey,
    pub format: gpu::TextureFormat,
    shared: bool,
    pub preview: gpu::RenderPipeline,
    pub textured: gpu::RenderPipeline,
    pub solid: gpu::RenderPipeline,
    pub profile: gpu::RenderPipeline,
    pub lines: gpu::RenderPipeline,
    pub guides: gpu::RenderPipeline,
    pub wire: gpu::RenderPipeline,
}

impl Pipelines {
    pub fn get(device: &gpu::Device, format: gpu::TextureFormat, shared: bool) -> Rc<Self> {
        // Windows normally share a Metal device. Never keep it alive after the last closes.
        thread_local! { static LAST: RefCell<Weak<Pipelines>> = const { RefCell::new(Weak::new()) }; }
        LAST.with_borrow_mut(|last| {
            if let Some(p) = last.upgrade()
                && p.device == device.key()
                && p.format == format
                && p.shared == shared
            {
                return p;
            }
            let pipelines = Rc::new(Self::new(device, format, shared));
            *last = Rc::downgrade(&pipelines);
            pipelines
        })
    }

    fn new(device: &gpu::Device, format: gpu::TextureFormat, shared: bool) -> Self {
        let entries = [
            gpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: gpu::ShaderStages::VERTEX_FRAGMENT,
                ty: gpu::BindingType::Buffer {
                    ty: gpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            gpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: gpu::ShaderStages::VERTEX,
                ty: gpu::BindingType::Texture {
                    sample_type: gpu::TextureSampleType::Uint,
                    view_dimension: gpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
        ];
        let layout = device.create_bind_group_layout(&gpu::BindGroupLayoutDescriptor {
            label: None,
            entries: if shared { &entries } else { &entries[..1] },
        });

        let shader = device
            .create_shader_metallib(
                Some("Facet"),
                include_bytes!(concat!(env!("OUT_DIR"), "/mesh.metallib")),
                &[
                    ("textured_main", [0; 3]),
                    ("textured_shared", [0; 3]),
                    ("textured_fragment", [0; 3]),
                    ("vertex_main", [0; 3]),
                    ("shared_main", [0; 3]),
                    ("shared_edge", [0; 3]),
                    ("preview_fragment", [0; 3]),
                    ("profile_vertex", [0; 3]),
                    ("profile_fragment", [0; 3]),
                    ("fragment_main", [0; 3]),
                    ("edge_vertex", [0; 3]),
                    ("guide_vertex", [0; 3]),
                    ("line_fragment", [0; 3]),
                ],
            )
            .expect("Load bundled model shaders");
        let material = device.create_bind_group_layout(&gpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                gpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: gpu::ShaderStages::FRAGMENT,
                    ty: gpu::BindingType::Texture {
                        sample_type: gpu::TextureSampleType::Float { filterable: true },
                        view_dimension: gpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                gpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: gpu::ShaderStages::FRAGMENT,
                    ty: gpu::BindingType::Sampler(gpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let textured_layout = device.create_pipeline_layout(&gpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout), Some(&material)],
            immediate_size: 0,
        });
        let layout = device.create_pipeline_layout(&gpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |vertex,
                        fragment,
                        topology,
                        polygon_mode,
                        buffers: &[Option<gpu::VertexBufferLayout<'_>>]| {
            let line = topology == gpu::PrimitiveTopology::LineList
                || polygon_mode == gpu::PolygonMode::Line;
            device.create_render_pipeline(&gpu::RenderPipelineDescriptor {
                label: Some(vertex),
                layout: Some(if fragment == "textured_fragment" {
                    &textured_layout
                } else {
                    &layout
                }),
                vertex: gpu::VertexState {
                    module: &shader,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: gpu::PrimitiveState {
                    topology,
                    polygon_mode,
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
                    entry_point: Some(fragment),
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
        };
        let buffers = [Some(gpu::VertexBufferLayout {
            array_stride: size_of::<Vertex>() as u64,
            step_mode: gpu::VertexStepMode::Vertex,
            attributes: &gpu::vertex_attr_array![0 => Float32x3, 1 => Snorm16x4, 2 => Unorm16x4],
        })];
        use gpu::{
            PolygonMode::{Fill, Line},
            PrimitiveTopology::{LineList, TriangleList},
        };
        let (surface, edge, layout) = if shared {
            ("shared_main", "shared_edge", &[][..])
        } else {
            ("vertex_main", "edge_vertex", buffers.as_slice())
        };
        let mut textured = layout.to_vec();
        textured.push(Some(gpu::VertexBufferLayout {
            array_stride: 8,
            step_mode: gpu::VertexStepMode::Vertex,
            attributes: &gpu::vertex_attr_array![3 => Float32x2],
        }));
        Self {
            textured: pipeline(
                if shared {
                    "textured_shared"
                } else {
                    "textured_main"
                },
                "textured_fragment",
                TriangleList,
                Fill,
                &textured,
            ),
            device: device.key(),
            format,
            shared,
            preview: pipeline(surface, "preview_fragment", TriangleList, Fill, layout),
            solid: pipeline(surface, "fragment_main", TriangleList, Fill, layout),
            profile: pipeline(
                "profile_vertex",
                "profile_fragment",
                TriangleList,
                Fill,
                &[Some(gpu::VertexBufferLayout {
                    array_stride: 2 * size_of::<Vertex>() as u64,
                    step_mode: gpu::VertexStepMode::Instance,
                    attributes: &gpu::vertex_attr_array![0 => Float32x3, 1 => Snorm16x4, 2 => Unorm16x4, 3 => Float32x3],
                })],
            ),
            lines: pipeline(edge, "line_fragment", LineList, Fill, layout),
            wire: pipeline(edge, "line_fragment", TriangleList, Line, layout),
            guides: pipeline("guide_vertex", "line_fragment", LineList, Fill, &[]),
        }
    }
}
