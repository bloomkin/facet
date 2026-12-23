use super::{Pipelines, metal};
use crate::mesh::{MaterialRange, Textures};
use gltf::texture::{MagFilter, MinFilter::*, WrappingMode};
use rune::wgpu::{self as gpu, util::DeviceExt};
use std::ops::Range;

pub(super) struct Materials {
    pub uv: gpu::Buffer,
    groups: Vec<gpu::BindGroup>,
}

impl Materials {
    pub fn new(
        device: &gpu::Device,
        queue: &gpu::Queue,
        encoder: &mut gpu::CommandEncoder,
        pipelines: &Pipelines,
        textures: &Textures,
    ) -> Option<Self> {
        if textures.images.is_empty() {
            return None;
        }
        let uv = device.create_buffer_init(&gpu::util::BufferInitDescriptor {
            label: Some("glTF UVs"),
            contents: bytemuck::cast_slice(&textures.uv),
            usage: gpu::BufferUsages::VERTEX,
        });
        let layout = pipelines.textured.get_bind_group_layout(1);
        let mut groups = Vec::new();
        let mut generator = gpu::MipmapGenerator::new(device);
        for image in &textures.images {
            let mut desc = metal::texture(
                image.pixels.dimensions(),
                gpu::TextureFormat::Rgba8UnormSrgb,
                1,
                gpu::TextureUsages::TEXTURE_BINDING
                    | gpu::TextureUsages::COPY_DST
                    | gpu::TextureUsages::RENDER_ATTACHMENT,
            );
            if !matches!(image.min, Some(Nearest | Linear)) {
                desc.mip_level_count = image.pixels.width().max(image.pixels.height()).ilog2() + 1;
            }
            let texture = device.create_texture(&desc);
            queue.write_texture(
                texture.as_image_copy(),
                &image.pixels,
                gpu::TexelCopyBufferLayout {
                    bytes_per_row: Some(image.pixels.width() * 4),
                    ..Default::default()
                },
                desc.size,
            );
            if desc.mip_level_count > 1 {
                generator
                    .generate(encoder, &texture)
                    .expect("Generate glTF mipmaps");
            }
            let view = texture.create_view(&Default::default());
            let [address_mode_u, address_mode_v] = image.wrap.map(|mode| match mode {
                WrappingMode::Repeat => gpu::AddressMode::Repeat,
                WrappingMode::MirroredRepeat => gpu::AddressMode::MirrorRepeat,
                WrappingMode::ClampToEdge => gpu::AddressMode::ClampToEdge,
            });
            let sampler = device.create_sampler(&gpu::SamplerDescriptor {
                address_mode_u,
                address_mode_v,
                mag_filter: if image.mag == Some(MagFilter::Nearest) {
                    gpu::FilterMode::Nearest
                } else {
                    gpu::FilterMode::Linear
                },
                min_filter: if matches!(
                    image.min,
                    Some(Nearest | NearestMipmapLinear | NearestMipmapNearest)
                ) {
                    gpu::FilterMode::Nearest
                } else {
                    gpu::FilterMode::Linear
                },
                mipmap_filter: if matches!(
                    image.min,
                    Some(NearestMipmapNearest | LinearMipmapNearest)
                ) {
                    gpu::MipmapFilterMode::Nearest
                } else {
                    gpu::MipmapFilterMode::Linear
                },
                ..Default::default()
            });
            groups.push(device.create_bind_group(&gpu::BindGroupDescriptor {
                label: None,
                layout: &layout,
                entries: &[
                    gpu::BindGroupEntry {
                        binding: 0,
                        resource: gpu::BindingResource::TextureView(&view),
                    },
                    gpu::BindGroupEntry {
                        binding: 1,
                        resource: gpu::BindingResource::Sampler(&sampler),
                    },
                ],
            }));
        }
        Some(Self { uv, groups })
    }

    pub fn draw(
        &self,
        pass: &mut gpu::RenderPass<'_>,
        pipelines: &Pipelines,
        runs: &[MaterialRange],
        range: Range<u32>,
        instances: Range<u32>,
    ) {
        // A visible or selected component span can cross material boundaries.
        let first = runs.partition_point(|r| r.indices.end <= range.start);
        for run in runs[first..]
            .iter()
            .take_while(|r| r.indices.start < range.end)
        {
            if let Some(id) = run.texture {
                pass.set_pipeline(&pipelines.textured);
                pass.set_bind_group(1, &self.groups[id], &[]);
            } else {
                pass.set_pipeline(&pipelines.solid);
            }
            let span = range.start.max(run.indices.start)..range.end.min(run.indices.end);
            pass.draw_indexed(span, 0, instances.clone());
        }
    }
}
