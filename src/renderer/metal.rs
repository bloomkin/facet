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

// Rune imports Metal textures but not Metal buffers. A linear texture exposes
// the same pages to the vertex shader without a second copy of the mesh.
pub(super) fn vertices(
    device: &gpu::Device,
    vertices: &Arc<crate::mesh::Vertices>,
) -> Option<gpu::TextureView> {
    use rune_objc::{
        RcBlock, Retained,
        metal::{MTLBuffer, MTLResourceOptions, MTLTexture},
        msg_send,
    };
    use std::ffi::c_void;
    const _: () = assert!(size_of::<crate::mesh::Vertex>() == 7 * size_of::<u32>());
    const MAX_SIDE: usize = 16384;
    const TEXEL: usize = 16;
    let data = vertices.allocation();
    // Oversized meshes use the hardware vertex-fetch pipeline instead.
    if data.len() > MAX_SIDE * MAX_SIDE * TEXEL
        || data.len() > device.raw_metal_device().max_buffer_length()
    {
        return None;
    }
    let width = (data.len() / TEXEL).min(MAX_SIDE);
    let stride = width * TEXEL;
    let height = data.len() / stride;
    assert_eq!(height * stride, data.len());
    let owner = vertices.clone();
    let release = RcBlock::new(move |_: *mut c_void, _: usize| {
        let _keep_alive = &owner;
    });
    // SAFETY: Vertices owns page-aligned anonymous pages, immutable after publication.
    // The block retains them until Metal releases its last reference to the buffer.
    let buffer = unsafe {
        let ptr: *mut MTLBuffer = msg_send![device.raw_metal_device().as_objc_ptr(),
            newBufferWithBytesNoCopy: data.as_ptr().cast_mut().cast::<c_void>(),
            length: data.len(),
            options: MTLResourceOptions::StorageModeShared,
            deallocator: release.as_ptr()];
        Retained::from_retained(ptr)?
    };
    let descriptor = MTLTextureDescriptor::new();
    descriptor.set_texture_type(MTLTextureType::Type2D);
    descriptor.set_pixel_format(MTLPixelFormat::RGBA32Uint);
    descriptor.set_storage_mode(MTLStorageMode::Shared);
    descriptor.set_usage(MTLTextureUsage::ShaderRead);
    // SAFETY: The texture spans exactly the buffer above, with row stride
    // aligned to the page size. Both dimensions are in 1..=16384.
    let raw = unsafe {
        descriptor.set_width(width);
        descriptor.set_height(height);
        let ptr: *mut MTLTexture = msg_send![
            buffer.as_objc_ptr(),
            newTextureWithDescriptor: descriptor.as_ptr(),
            offset: 0usize,
            bytesPerRow: stride
        ];
        Retained::from_retained(ptr)?
    };
    let desc = gpu::TextureDescriptor {
        label: Some("Model vertices"),
        size: gpu::Extent3d {
            width: width as u32,
            height: height as u32,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: gpu::TextureDimension::D2,
        format: gpu::TextureFormat::Rgba32Uint,
        usage: gpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    };
    Some(
        device
            .texture_from_metal(raw, &desc, vertices.clone())
            .create_view(&Default::default()),
    )
}
