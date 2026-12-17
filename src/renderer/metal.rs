use rune::wgpu as gpu;
use rune_objc::metal::{
    MTLPixelFormat, MTLStorageMode, MTLTextureDescriptor, MTLTextureType, MTLTextureUsage,
};
use std::sync::Arc;

use super::SAMPLES;

// Color resolves to Rune's target. Depth and the multisampled color are
// discarded at pass end, so both can stay entirely in Apple GPU tile memory.
pub(super) fn attachment(
    device: &gpu::Device,
    (width, height): (u32, u32),
    format: gpu::TextureFormat,
) -> gpu::TextureView {
    use gpu::TextureFormat as F;
    let descriptor = MTLTextureDescriptor::new();
    descriptor.set_texture_type(MTLTextureType::Type2DMultisample);
    descriptor.set_pixel_format(match format {
        F::Bgra8Unorm => MTLPixelFormat::BGRA8Unorm,
        F::Bgra8UnormSrgb => MTLPixelFormat::BGRA8Unorm_sRGB,
        F::Rgba8Unorm => MTLPixelFormat::RGBA8Unorm,
        F::Rgba8UnormSrgb => MTLPixelFormat::RGBA8Unorm_sRGB,
        F::Rgba16Float => MTLPixelFormat::RGBA16Float,
        F::Depth32Float => MTLPixelFormat::Depth32Float,
        _ => unreachable!("Unsupported Facet render target {format:?}"),
    });
    descriptor.set_storage_mode(MTLStorageMode::Memoryless);
    descriptor.set_usage(MTLTextureUsage::RenderTarget);
    // SAFETY: Dimensions match Rune's valid render target. All supported Apple
    // silicon GPUs implement the pipeline's four samples per pixel.
    unsafe {
        descriptor.set_width(width as usize);
        descriptor.set_height(height as usize);
        descriptor.set_sample_count(SAMPLES as usize);
    }
    let raw = device
        .raw_metal_device()
        .new_texture_with_descriptor(&descriptor)
        .expect("Create memoryless Metal attachment");
    let desc = gpu::TextureDescriptor {
        label: None,
        size: gpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: SAMPLES,
        dimension: gpu::TextureDimension::D2,
        format,
        usage: gpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    };
    device
        .texture_from_metal(raw, &desc, Arc::new(()))
        .create_view(&Default::default())
}
