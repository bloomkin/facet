use rayon::prelude::*;
use std::{
    ffi::{CStr, c_char, c_void},
    fs::File,
    os::unix::ffi::OsStrExt,
    path::Path,
    sync::atomic::AtomicBool,
};

// Swift copies these buffers during the callback.
#[repr(C)]
struct Surface {
    start: u32,
    count: u32,
    pixels: *const u8,
    width: u32,
    height: u32,
    wrap: [u32; 2],
}

type Receive = extern "C" fn(
    *mut c_void,
    *const f32,
    usize,
    *const u32,
    usize,
    *const f32,
    *const Surface,
    usize,
);

#[unsafe(no_mangle)]
unsafe extern "C" fn facet_load_mesh(
    path: *const c_char,
    context: *mut c_void,
    receive: Receive,
) -> bool {
    std::panic::catch_unwind(|| {
        // The extension supplies a NUL-terminated file system representation.
        let path = std::ffi::OsStr::from_bytes(unsafe { CStr::from_ptr(path) }.to_bytes());
        let Ok(mesh) = crate::mesh::Mesh::load_for_quicklook(Path::new(path), &AtomicBool::new(false))
        else {
            return false;
        };
        let unpack = |v: &crate::mesh::Vertex| -> [f32; 10] {
            const INV_N: f32 = 1.0 / i16::MAX as f32;
            const INV_C: f32 = 1.0 / u16::MAX as f32;
            [
                v.position[0],
                v.position[1],
                v.position[2],
                f32::from(v.normal[0]) * INV_N,
                f32::from(v.normal[1]) * INV_N,
                f32::from(v.normal[2]) * INV_N,
                f32::from(v.color[0]) * INV_C,
                f32::from(v.color[1]) * INV_C,
                f32::from(v.color[2]) * INV_C,
                f32::from(v.color[3]) * INV_C,
            ]
        };
        let vertices: Vec<[f32; 10]> = if mesh.info.segments > 0 {
            let visible = crate::components::Inspection::initial(&mesh);
            let total: usize = mesh
                .components
                .iter()
                .enumerate()
                .filter(|&(i, _)| visible.visible(i))
                .map(|(_, l)| (l.vertices.end - l.vertices.start) as usize)
                .sum();
            let mut out = Vec::with_capacity(total);
            for (i, layer) in mesh.components.iter().enumerate() {
                if visible.visible(i) {
                    out.extend(
                        mesh.vertices[layer.vertices.start as usize..layer.vertices.end as usize]
                            .iter()
                            .map(unpack),
                    );
                }
            }
            out
        } else {
            mesh.vertices.par_iter().map(unpack).collect()
        };
        let surfaces: Vec<_> = mesh
            .textures
            .ranges
            .iter()
            .map(|range| {
                let image = range.texture.map(|id| &mesh.textures.images[id]);
                Surface {
                    start: range.indices.start,
                    count: range.indices.end - range.indices.start,
                    pixels: image.map_or(std::ptr::null(), |t| t.pixels.as_ptr()),
                    width: image.map_or(0, |t| t.pixels.width()),
                    height: image.map_or(0, |t| t.pixels.height()),
                    wrap: image.map_or([0; 2], |t| t.wrap.map(|w| w.as_gl_enum())),
                }
            })
            .collect();
        receive(
            context,
            vertices.as_ptr().cast(),
            vertices.len(),
            mesh.indices.as_ptr(),
            mesh.indices.len(),
            mesh.textures.uv.as_ptr().cast(),
            surfaces.as_ptr(),
            surfaces.len(),
        );
        true
    })
    .unwrap_or(false)
}

// SolidWorks saves a PNG independently of display geometry and referenced parts.
#[unsafe(no_mangle)]
unsafe extern "C" fn facet_solidworks_preview(
    path: *const c_char,
    context: *mut c_void,
    receive: extern "C" fn(*mut c_void, *const u8, usize),
) -> bool {
    std::panic::catch_unwind(|| {
        let path = std::ffi::OsStr::from_bytes(unsafe { CStr::from_ptr(path) }.to_bytes());
        let Ok(file) = File::open(path) else {
            return false;
        };
        let Ok(data) = (unsafe { memmap2::Mmap::map(&file) }) else {
            return false;
        };
        let Ok(png) = sldw_core::Document::open(&data).and_then(|doc| doc.content("PreviewPNG"))
        else {
            return false;
        };
        receive(context, png.as_ptr(), png.len());
        true
    })
    .unwrap_or(false)
}
