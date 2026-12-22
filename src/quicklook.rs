use std::{
    ffi::{CStr, c_char, c_void},
    os::unix::ffi::OsStrExt,
    path::Path,
    sync::atomic::AtomicBool,
};

// Swift reads both buffers during the callback. No Rust allocations cross the ABI.
type Receive = extern "C" fn(*mut c_void, *const f32, usize, *const u32, usize);

#[unsafe(no_mangle)]
unsafe extern "C" fn facet_load_mesh(
    path: *const c_char,
    context: *mut c_void,
    receive: Receive,
) -> bool {
    std::panic::catch_unwind(|| {
        // The extension supplies a NUL-terminated file system representation.
        let path = std::ffi::OsStr::from_bytes(unsafe { CStr::from_ptr(path) }.to_bytes());
        let Ok(mesh) = crate::mesh::Mesh::load(Path::new(path), 0, &AtomicBool::new(false)) else {
            return false;
        };
        let mut vertices = Vec::with_capacity(mesh.vertices.len() * 10);
        let visible = crate::components::Inspection::initial(&mesh);
        let mut append = |vertex: &crate::mesh::Vertex| {
            vertices.extend(vertex.position);
            vertices.extend(vertex.normal().to_array());
            vertices.extend(vertex.color.map(|v| f32::from(v) / 65535.));
        };
        if mesh.info.segments > 0 {
            for (i, layer) in mesh.components.iter().enumerate() {
                if visible.visible(i) {
                    mesh.vertices[layer.vertices.start as usize..layer.vertices.end as usize]
                        .iter()
                        .for_each(&mut append);
                }
            }
        } else {
            mesh.vertices.iter().for_each(append);
        }
        receive(
            context,
            vertices.as_ptr(),
            vertices.len() / 10,
            mesh.indices.as_ptr(),
            mesh.indices.len(),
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
        let Ok(data) = std::fs::read(path) else {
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
