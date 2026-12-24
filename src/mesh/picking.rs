use super::{Hit, Mesh, Vertex, check_cancelled, triangle_indices};
use glam::{Vec3, Vec3A};
use obvhs::{
    BvhBuildParams,
    aabb::Aabb,
    bvh2::{Bvh2, builder::build_bvh2},
    ray::{Ray, RayHit},
};
use rayon::prelude::*;
use std::{io, sync::atomic::AtomicBool, time::Duration};

pub(super) fn index(
    vertices: &[Vertex],
    indices: &[u32],
    count: usize,
    cancelled: &AtomicBool,
) -> io::Result<Bvh2> {
    // Spatially group triangles before building the tree. Building a full tree
    // and collapsing it afterwards needs two temporary nodes per triangle.
    const LEAF: usize = 8;
    let mut keys: Vec<_> = (0..count)
        .into_par_iter()
        .map(|i| {
            let [a, b, c] =
                triangle_indices(indices, i).map(|id| Vec3::from(vertices[id as usize].position));
            // Ten bits per axis suffice for clustering. The leaf bounds remain exact.
            let center = ((a + b + c) / 6.0 + Vec3::splat(0.5)) * 1023.0;
            let [x, y, z] = center.as_u16vec3().to_array();
            (obvhs::ploc::morton::morton_encode_u32(x, y, z), i as u32)
        })
        .collect();
    keys.par_sort_unstable_by_key(|&(key, _)| key);
    check_cancelled(cancelled)?;
    let boxes: Vec<_> = keys
        .par_chunks(LEAF)
        .map(|group| {
            let mut bounds = Aabb::empty();
            for &(_, i) in group {
                for id in triangle_indices(indices, i as usize) {
                    bounds.extend(Vec3A::from(vertices[id as usize].position));
                }
            }
            // Pad zero-thickness boxes for axis-aligned rays and hits on shared edges.
            bounds.min -= Vec3A::splat(1e-6);
            bounds.max += Vec3A::splat(1e-6);
            bounds
        })
        .collect();
    check_cancelled(cancelled)?;
    let mut tree = build_bvh2(
        &boxes,
        BvhBuildParams::fastest_build(),
        &mut Duration::default(),
    );
    drop(boxes);
    // Each leaf references one group. Expand it to that group's triangle IDs.
    let total = keys.len();
    let prims = &tree.primitive_indices;
    tree.nodes.par_iter_mut().for_each(|leaf| {
        if leaf.is_leaf() {
            debug_assert_eq!(leaf.prim_count, 1);
            let start = prims[leaf.first_index as usize] as usize * LEAF;
            leaf.first_index = start as u32;
            leaf.prim_count = LEAF.min(total - start) as u32;
        }
    });
    tree.primitive_indices = keys.par_iter().map(|&(_, i)| i).collect();
    Ok(tree)
}

impl Mesh {
    #[cfg(test)]
    pub fn pick(&self, origin: Vec3, direction: Vec3) -> Option<Hit> {
        self.pick_visible(origin, direction, &Default::default())
    }

    pub fn pick_visible(
        &self,
        origin: Vec3,
        direction: Vec3,
        inspection: &crate::components::Inspection,
    ) -> Option<Hit> {
        if self.info.segments > 0 {
            return None;
        }
        let ray = Ray::new_inf(origin.into(), direction.into());
        let mut closest = None;
        self.bvh.ray_traverse(ray, &mut RayHit::none(), |ray, id| {
            let triangle = self.bvh.primitive_indices[id] as usize;
            if inspection.filtered() && !inspection.visible(self.component_at(triangle)) {
                return f32::INFINITY;
            }
            let tri = triangle_indices(&self.indices, triangle).map(|i| self.vertices[i as usize]);
            // Two-sided Möller–Trumbore. Keep barycentrics for surface normals
            // and do the narrow phase in f64 so shared edges work at high zoom.
            let [a, b, c] = tri.map(|v| Vec3::from(v.position).as_dvec3());
            let (ab, ac) = (b - a, c - a);
            let d = direction.as_dvec3();
            let p = d.cross(ac);
            let det = ab.dot(p);
            if det == 0.0 {
                return f32::INFINITY;
            }
            let offset = origin.as_dvec3() - a;
            let q = offset.cross(ab);
            let u = offset.dot(p) / det;
            let v = d.dot(q) / det;
            let t = ac.dot(q) / det;
            if u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t >= 0.0 && (t as f32) < ray.tmax {
                let [na, nb, nc] = tri.map(Vertex::normal);
                let normal = (na * (1.0 - u - v) as f32 + nb * u as f32 + nc * v as f32)
                    .try_normalize()
                    .unwrap_or(na);
                closest = Some(Hit {
                    triangle,
                    point: (origin.as_dvec3() + d * t).as_vec3(),
                    normal: if normal.dot(direction) > 0.0 {
                        -normal
                    } else {
                        normal
                    },
                });
                t as f32
            } else {
                f32::INFINITY
            }
        });
        closest
    }

    pub fn face_points(&self, hit: Hit) -> impl Iterator<Item = Vec3> + '_ {
        let mut range = 0..0;
        let mut patch = Vec::new();
        if self.face_starts.is_empty() {
            patch = self.planar_patch(hit);
        } else {
            let end = self
                .face_starts
                .partition_point(|&i| (i as usize) <= hit.triangle);
            range = self.face_starts[end - 1] as usize
                ..self
                    .face_starts
                    .get(end)
                    .map(|&i| i as usize)
                    .unwrap_or(self.info.triangles);
        }
        range.chain(patch).flat_map(move |i| {
            triangle_indices(&self.indices, i)
                .map(|id| Vec3::from(self.vertices[id as usize].position))
        })
    }

    // Only expand the selected patch. Query each shared edge's midpoint in the
    // existing BVH, avoiding a second whole-model adjacency index.
    fn planar_patch(&self, hit: Hit) -> Vec<usize> {
        let triangle = |i| triangle_indices(&self.indices, i).map(|id| &self.vertices[id as usize]);
        let mut seen = foldhash::HashMap::<usize, u8>::default();
        seen.insert(hit.triangle, 0b111);
        let mut patch = vec![hit.triangle];
        let mut cursor = 0;
        while cursor < patch.len() {
            let current = patch[cursor];
            let tri = triangle(current);
            let mask = seen[&current];
            cursor += 1;
            for k in 0..3 {
                if mask & (1 << k) == 0 {
                    continue;
                }
                let a = tri[k].position;
                let b = tri[(k + 1) % 3].position;
                let midpoint = (Vec3A::from(a) + Vec3A::from(b)) * 0.5;
                self.bvh.point_traverse(midpoint, |bvh, node| {
                    let leaf = &bvh.nodes[node as usize];
                    for j in leaf.first_index..leaf.first_index + leaf.prim_count {
                        let i = bvh.primitive_indices[j as usize] as usize;
                        if seen.contains_key(&i) {
                            continue;
                        }
                        let other = triangle(i);
                        if let Some(edge) = (0..3).find(|&j| {
                            let p = other[j].position;
                            let q = other[(j + 1) % 3].position;
                            (p == a && q == b) || (p == b && q == a)
                        }) && other[0].normal().dot(hit.normal).abs() > 0.99999
                            && other.iter().all(|v| {
                                (Vec3::from(v.position) - hit.point).dot(hit.normal).abs() < 1e-5
                            })
                        {
                            // The shared edge was just queried, including any non-manifold neighbors.
                            seen.insert(i, 0b111 ^ (1 << edge));
                            patch.push(i);
                        }
                    }
                    true
                });
            }
        }
        patch
    }
}

#[cfg(test)]
mod tests {
    use crate::mesh::{MeshBuilder, Units};
    use glam::Vec3;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn spatial_sort_preserves_triangle_ids_across_partial_leaves() {
        let mut builder = MeshBuilder::with_capacity(0).unwrap();
        for i in 0..37 {
            let x = f64::from((i * 13) % 37);
            builder
                .triangle([[x, 0., 0.], [x + 0.5, 0., 0.], [x, 1., 0.]])
                .unwrap();
        }
        let mesh = builder
            .finish(Units::Unspecified, &AtomicBool::new(false))
            .unwrap();
        for (i, tri) in mesh.vertices.as_chunks::<3>().0.iter().enumerate() {
            let center = tri.iter().map(|v| Vec3::from(v.position)).sum::<Vec3>() / 3.;
            let hit = mesh.pick(center + Vec3::Z, -Vec3::Z).unwrap();
            assert_eq!(hit.triangle, i);
        }
    }

    #[test]
    fn closest_hit_on_shared_edge_fits_only_the_connected_plane() {
        let mut builder = MeshBuilder::with_capacity(0).unwrap();
        for [a, b, c] in [
            [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
            [[0., 0., 1.], [1., 0., 1.], [0., 1., 1.]],
            [[1., 1., 1.], [1., 0., 1.], [0., 1., 1.]],
            [[0., 0., 1.], [0., 1., 1.], [0., 0., 0.]],
            [[2., 0., 1.], [3., 0., 1.], [2., 1., 1.]],
        ] {
            builder.triangle([a, b, c]).unwrap();
        }
        let mesh = builder
            .finish(Units::Unspecified, &AtomicBool::new(false))
            .unwrap();
        let top =
            (Vec3::from(mesh.vertices[4].position) + Vec3::from(mesh.vertices[5].position)) * 0.5;
        let hit = mesh.pick(top + Vec3::Z, -Vec3::Z).unwrap();
        assert!(hit.point.abs_diff_eq(top, 1e-6));
        assert_eq!(hit.normal, Vec3::Z);
        assert_eq!(mesh.face_points(hit).count(), 6);
        let back = mesh.pick(top - Vec3::Z, Vec3::Z).unwrap();
        assert!(back.point.z < 0.);
        assert_eq!(back.normal, -Vec3::Z);
        assert!(mesh.pick(Vec3::splat(1.), Vec3::Z).is_none());
    }
}
