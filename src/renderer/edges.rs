use crate::{
    Viewer,
    mesh::{Indices, Mesh, Vertex, triangle_indices},
};
use memmap2::MmapMut;
use rayon::prelude::*;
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
    ranges: Vec<std::ops::Range<u32>>,
}

impl Outlines {
    pub fn prepare(&mut self, frame: &Frame<'_, Viewer>, mesh: &Mesh, changed: bool) {
        let visible = frame.rt.state.display.mode == crate::Mode::Edges;
        if changed || !visible {
            // Drop pending CPU work, but keep uploaded outlines for quick toggles.
            self.job = None;
        }
        if changed {
            self.count = None;
            if !visible {
                self.buffer = None;
            }
        }
        if !visible || self.count.is_some() {
            return;
        }
        let lines = if !mesh.outlines.is_empty() {
            mesh.outlines.as_slice()
        } else {
            let job = self
                .job
                .get_or_insert_with(|| build(mesh, frame.rt.state.handle.clone()));
            let Some(result) = job.get() else { return };
            match result {
                Ok(lines) => &lines[..],
                Err(error) => {
                    eprintln!("facet: cannot build model edges: {error}");
                    &[]
                }
            }
        };
        // Both generators emit complete segments in component order.
        let mut start = 0;
        self.ranges = mesh
            .components
            .iter()
            .map(|part| {
                let end = lines.partition_point(|&v| v < part.vertices.end) as u32;
                let range = start..end;
                start = end;
                range
            })
            .collect();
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

    pub fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        pipeline: &wgpu::RenderPipeline,
        inspection: &crate::components::Inspection,
    ) {
        if let (Some(buffer), Some(count)) = (&self.buffer, self.count) {
            pass.set_pipeline(pipeline);
            pass.set_index_buffer(buffer.slice(..), wgpu::IndexFormat::Uint32);
            inspection.draw(
                count,
                |i| self.ranges[i].clone(),
                |range, instances| pass.draw_indexed(range, 0, instances),
            );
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
    cancelled: impl Fn() -> bool + Sync,
) -> io::Result<Indices> {
    let n = if indices.is_empty() {
        vertices.len()
    } else {
        indices.len()
    };
    // Sort compact (position hash, side ID) pairs in anonymous scratch pages.
    // Including the ID keeps file order within each group even with parallel sorting.
    let mut storage = MmapMut::map_anon(n * size_of::<[u32; 2]>())?;
    let sides: &mut [[u32; 2]] = bytemuck::cast_slice_mut(&mut storage);
    let hash = foldhash::fast::FixedState::default();
    let point = |i: u32| vertices[i as usize].position;
    let pair = |id: u32| endpoints(vertices, edge(indices, id as usize));
    sides.par_iter_mut().enumerate().for_each(|(id, side)| {
        let bits = pair(id as u32).map(|i| point(i).map(|c| if c == 0. { 0 } else { c.to_bits() }));
        *side = [hash.hash_one(bits) as u32, id as u32];
    });
    if cancelled() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    sides.par_sort_unstable();
    let crease_scaled = 30_f32.to_radians().cos() * (i16::MAX as f32) * (i16::MAX as f32);
    const SKIP: u32 = u32::MAX;
    sides
        .par_chunk_by_mut(|a, b| a[0] == b[0])
        .try_for_each(|group| {
            if cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            // Hash collisions stay independent. Keep one side for each boundary,
            // crease or paint seam, including edges with more than two faces.
            for i in 0..group.len() {
                if group[i][1] == SKIP {
                    continue;
                }
                let first = pair(group[i][1]);
                let mut boundary = true;
                let mut sharp = false;
                for other in &mut group[i + 1..] {
                    if other[1] == SKIP {
                        continue;
                    }
                    let second = pair(other[1]);
                    if first.map(point) != second.map(point) {
                        continue;
                    }
                    boundary = false;
                    other[1] = SKIP;
                    sharp |= first.into_iter().zip(second).any(|(a, b)| {
                        if a == b {
                            return false;
                        }
                        let (a, b) = (vertices[a as usize], vertices[b as usize]);
                        let dot = f32::from(a.normal[0]) * f32::from(b.normal[0])
                            + f32::from(a.normal[1]) * f32::from(b.normal[1])
                            + f32::from(a.normal[2]) * f32::from(b.normal[2]);
                        a.color != b.color || dot < crease_scaled
                    });
                }
                if !boundary && !sharp {
                    group[i][1] = SKIP;
                }
            }
            Ok::<(), io::Error>(())
        })?;
    // Each side has a unique ID, so count retained edges as we mark them.
    let mut bits = MmapMut::map_anon(n.div_ceil(64) * size_of::<u64>())?;
    let marks: &mut [u64] = bytemuck::cast_slice_mut(&mut bits);
    let mut count = 0;
    for &[_, id] in sides.iter() {
        if id != SKIP {
            marks[id as usize / 64] |= 1 << (id % 64);
            count += 1;
        }
    }
    drop(storage);
    // Preserve triangle order for reproducible output and nearby vertex fetches.
    let mut lines = Indices::new(count * 2)?;
    for (word, mut mask) in marks.iter().copied().enumerate() {
        while mask != 0 {
            let id = word * 64 + mask.trailing_zeros() as usize;
            mask &= mask - 1;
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
