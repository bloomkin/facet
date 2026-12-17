use super::WORKERS;
use std::{ffi::CStr, ptr::null_mut};

pub(super) fn release() {
    // Each worker owns a thread-local cache. Return its blocks to the arenas
    // before purging unused pages across all arenas (MALLCTL_ARENAS_ALL).
    WORKERS.broadcast(|_| command(c"thread.tcache.flush"));
    command(c"arena.4096.purge");
}

fn command(name: &CStr) {
    // SAFETY: Both commands take no input and return no payload.
    let error =
        unsafe { tikv_jemalloc_sys::mallctl(name.as_ptr(), null_mut(), null_mut(), null_mut(), 0) };
    if error != 0 {
        eprintln!(
            "facet: jemalloc {name:?}: {}",
            std::io::Error::from_raw_os_error(error)
        );
    }
}

#[test]
fn worker_allocations_use_jemalloc() {
    use std::ffi::c_void;
    unsafe extern "C" {
        fn malloc_zone_from_ptr(ptr: *const c_void) -> *mut c_void;
    }
    // macOS may expose the default zone under an alias. Compare its identity
    // with an explicit jemalloc allocation to catch a missing zone constructor.
    WORKERS.install(|| {
        let data = vec![0u8; 65536];
        // SAFETY: Both allocations remain live during lookup. The explicit
        // allocation is released through the same allocator that created it.
        unsafe {
            let direct = tikv_jemalloc_sys::malloc(data.len());
            assert!(!direct.is_null());
            let jemalloc = malloc_zone_from_ptr(direct);
            tikv_jemalloc_sys::free(direct);
            assert!(!jemalloc.is_null());
            assert_eq!(malloc_zone_from_ptr(data.as_ptr().cast()), jemalloc);
        }
    });
    release();
}
