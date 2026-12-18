use super::Vertex;
use bytemuck::Pod;
use memmap2::MmapMut;
use std::marker::PhantomData;
use std::{io, ops::Deref};

// Anonymous pages can be shared with Metal without copying or exposing unrelated
// heap data. Only the builder writes them, before publishing the mesh.
pub type Vertices = Buffer<Vertex>;
pub type Indices = Buffer<u32>;

pub struct Buffer<T> {
    marker: PhantomData<T>,
    storage: MmapMut,
    len: usize,
}

fn padded_bytes<T>(elements: usize) -> usize {
    let bytes = elements * size_of::<T>();
    // One Apple silicon page for small models, whole RGBA32 texture rows for large ones.
    const ROW: usize = 16384 * 16;
    bytes
        .max(1)
        .next_multiple_of(if bytes < ROW { 16384 } else { ROW })
}

impl<T: Pod> Buffer<T> {
    pub fn new(capacity: usize) -> io::Result<Self> {
        Ok(Self {
            marker: PhantomData,
            storage: MmapMut::map_anon(padded_bytes::<T>(capacity))?,
            len: 0,
        })
    }

    pub fn allocation(&self) -> &[u8] {
        &self.storage[..self.allocation_size()]
    }

    pub fn allocation_size(&self) -> usize {
        padded_bytes::<T>(self.len)
    }

    pub(super) fn reload_capacity(&self) -> usize {
        // Keep growth headroom across small edits, but discard it after a model
        // shrinks by a full doubling step. Unwritten pages stay demand-paged.
        let used = self.allocation_size();
        let size = if self.storage.len() >= 2 * used {
            used
        } else {
            self.storage.len()
        };
        size / size_of::<T>()
    }

    pub fn push(&mut self, value: T) -> io::Result<()> {
        let start = self.len * size_of::<T>();
        let end = start + size_of::<T>();
        if end > self.storage.len() {
            let mut next = MmapMut::map_anon(padded_bytes::<T>(self.len * 2))?;
            next[..start].copy_from_slice(&self.storage[..start]);
            self.storage = next;
        }
        self.storage[start..end].copy_from_slice(bytemuck::bytes_of(&value));
        self.len += 1;
        Ok(())
    }

    pub(super) fn as_mut_slice(&mut self) -> &mut [T] {
        bytemuck::cast_slice_mut(&mut self.storage[..self.len * size_of::<T>()])
    }
}

impl<T: Pod> Deref for Buffer<T> {
    type Target = [T];

    fn deref(&self) -> &Self::Target {
        bytemuck::cast_slice(&self.storage[..self.len * size_of::<T>()])
    }
}
