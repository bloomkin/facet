use crate::{
    Viewer,
    mesh::{Indices, Mesh, Vertex, triangle_indices},
};
use memmap2::MmapMut;
use rune::{AppHandle, Frame, wgpu};
use std::{
    hash::BuildHasher,
    io,
    sync::{Arc, OnceLock},
};

type Job = Arc<OnceLock<io::Result<Indices>>>;

#[derive(Default)]
pub(super) struct Outlines {
    job: Option<Job>,
    buffer: Option<wgpu::Buffer>,
    count: Option<u32>,
}

impl Outlines {
    pub fn invalidate(&mut self, visible: bool) {
        self.job = None;
        self.count = None;
        if !visible {
            self.buffer = None;
        }
    }

    pub fn prepare(&mut self, frame: &Frame<'_, Viewer>, mesh: &Mesh) {
        if self.count.is_some() {
            return;
        }
        let job = self
            .job
            .get_or_insert_with(|| build(mesh, frame.rt.state.handle.clone()));
        let Some(result) = job.get() else { return };
        let lines: &[u32] = match result {
            Ok(lines) => lines,
            Err(error) => {
                eprintln!("facet: cannot build model edges: {error}");
                &[]
            }
        };
        self.count = Some(lines.len() as u32);
        let previous = self.buffer.take();
        self.buffer = (!lines.is_empty()).then(|| {
            super::upload(
                frame,
                previous,
                wgpu::BufferUsages::INDEX,
                bytemuck::cast_slice(lines),
            )
        });
        self.job = None;
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, pipeline: &wgpu::RenderPipeline) {
        if let (Some(buffer), Some(count)) = (&self.buffer, self.count) {
            pass.set_pipeline(pipeline);
            pass.set_index_buffer(buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..count, 0, 0..1);
        }
    }
}

fn build(mesh: &Mesh, handle: AppHandle<Viewer>) -> Job {
    let vertices = mesh.vertices.clone();
    let indices = mesh.indices.clone();
    let result = Arc::new(OnceLock::new());
    let job = result.clone();
    crate::reload::WORKERS.spawn_fifo(move || {
        // A reload or closed window drops the renderer's copy, abandoning this job.
        let cancelled = || Arc::strong_count(&job) == 1;
        let lines = outlines(&vertices, &indices, cancelled);
        if !cancelled() {
            let _ = job.set(lines);
            handle.update(|_, _| {});
        }
    });
    result
}

fn edge(indices: &[u32], id: usize) -> [u32; 2] {
    let corners = triangle_indices(indices, id / 3);
    [corners[id % 3], corners[(id + 1) % 3]]
}

// Weld by position so that triangle soup and vertices split at CAD seams
// receive the same treatment. Orient both copies of the edge consistently.
fn endpoints(vertices: &[Vertex], pair: [u32; 2]) -> [u32; 2] {
    let [a, b] = pair;
    if vertices[a as usize].position > vertices[b as usize].position {
        [b, a]
    } else {
        pair
    }
}

fn outlines(
    vertices: &[Vertex],
    indices: &[u32],
    cancelled: impl Fn() -> bool,
) -> io::Result<Indices> {
    let n = if indices.is_empty() {
        vertices.len()
    } else {
        indices.len()
    };
    // At most three distinct sides per triangle. Store just the first side's
    // one-based ID in each slot. Scratch pages are unmapped after the job.
    let mut storage = MmapMut::map_anon(n / 3 * 4 * size_of::<u32>())?;
    let slots: &mut [u32] = bytemuck::cast_slice_mut(&mut storage);
    let mut marks = MmapMut::map_anon(n)?;
    let hash = foldhash::fast::FixedState::default();
    let point = |i: u32| vertices[i as usize].position;
    let crease = 30_f32.to_radians().cos();
    for id in 0..n {
        if id % 4096 == 0 && cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let pair = endpoints(vertices, edge(indices, id));
        let positions = pair.map(point);
        let bits = positions.map(|v| v.map(|c| if c == 0. { 0 } else { c.to_bits() }));
        let mut slot = hash.hash_one(bits) as usize % slots.len();
        loop {
            let first = slots[slot];
            if first == 0 {
                slots[slot] = (id + 1) as u32;
                marks[id] = 1;
                break;
            }
            let other = first as usize - 1;
            let stored = endpoints(vertices, edge(indices, other));
            if stored.map(point) == positions {
                let sharp = pair.into_iter().zip(stored).any(|(a, b)| {
                    if a == b {
                        return false;
                    }
                    let (a, b) = (vertices[a as usize], vertices[b as usize]);
                    a.color != b.color || a.normal().dot(b.normal()) < crease
                });
                // A third incident face must not erase a previously detected seam.
                if marks[other] != 2 {
                    marks[other] = if sharp { 2 } else { 0 };
                }
                break;
            }
            slot = (slot + 1) % slots.len();
        }
    }
    drop(storage);
    // Preserve triangle order for reproducible output and nearby vertex fetches.
    let mut lines = Indices::new(marks.iter().filter(|&&m| m != 0).count() * 2)?;
    for (id, &mark) in marks.iter().enumerate() {
        if mark != 0 {
            for index in edge(indices, id) {
                lines.push(index)?;
            }
        }
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::{MeshBuilder, Units};
    use glam::Vec3;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn outlines_keep_boundaries_and_folds_but_skip_the_quad_diagonal() {
        let mut builder = MeshBuilder::with_capacity(0).unwrap();
        for triangle in [
            [Vec3::ZERO, Vec3::X, Vec3::Y],
            [Vec3::Y, Vec3::X, Vec3::X + Vec3::Y],
            [Vec3::X, Vec3::ZERO, Vec3::Z],
        ] {
            builder
                .triangle(triangle.map(|p| p.as_dvec3().to_array()))
                .unwrap();
        }
        let mesh = builder
            .finish(Units::Unspecified, &AtomicBool::new(false))
            .unwrap();
        let lines = outlines(&mesh.vertices, &[], || false).unwrap();
        assert_eq!(lines.len(), 12);
        assert!(!lines.as_chunks::<2>().0.contains(&[1, 2]));
        let indices = [0, 1, 2, 2, 1, 5, 6, 7, 8];
        let indexed = outlines(&mesh.vertices, &indices, || false).unwrap();
        let positions = |ids: Indices| {
            ids.iter()
                .copied()
                .map(|i| mesh.vertices[i as usize].position)
                .collect::<Vec<_>>()
        };
        assert_eq!(positions(lines), positions(indexed));
    }
}
