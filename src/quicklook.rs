use std::{
    ffi::{CStr, c_char, c_void},
    fs::File,
    os::unix::ffi::OsStrExt,
    sync::atomic::AtomicBool,
};

// SceneKit copies both buffers during the callback. No Rust allocations cross the ABI.
type Receive = extern "C" fn(*mut c_void, *const f32, usize, *const u32, usize);

#[unsafe(no_mangle)]
unsafe extern "C" fn facet_step(
    path: *const c_char,
    context: *mut c_void,
    receive: Receive,
) -> bool {
    std::panic::catch_unwind(|| {
        // The extension supplies a NUL-terminated file system representation.
        let path = std::ffi::OsStr::from_bytes(unsafe { CStr::from_ptr(path) }.to_bytes());
        let Ok(mesh) =
            File::open(path).and_then(|file| crate::step::read(file, 0, &AtomicBool::new(false)))
        else {
            return false;
        };
        let mut vertices = Vec::with_capacity(mesh.vertices.len() * 10);
        for vertex in mesh.vertices.iter() {
            vertices.extend(vertex.position);
            vertices.extend(vertex.normal().to_array());
            vertices.extend(vertex.color.map(|v| f32::from(v) / 65535.));
        }
        receive(
            context,
            vertices.as_ptr(),
            mesh.vertices.len(),
            mesh.indices.as_ptr(),
            mesh.indices.len(),
        );
        true
    })
    .unwrap_or(false)
}
