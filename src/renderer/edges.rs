use crate::mesh::Vertex;
use foldhash::{HashMap, HashMapExt};

struct Edge {
    indices: [u32; 2],
    feature: bool,
}

// The triangle soup has no shared indices. Match undirected edges by position,
// retaining boundaries, sharp creases and paint seams ahead of smooth edges.
pub fn indices(vertices: &[Vertex]) -> (Vec<u32>, u32) {
    let point = |index: u32| {
        vertices[index as usize]
            .position
            .map(|c| if c == 0.0 { 0 } else { c.to_bits() })
    };
    let mut edges = HashMap::with_capacity(vertices.len() / 2);
    let crease = 30_f32.to_radians().cos();
    for start in (0..vertices.len() as u32).step_by(3) {
        for i in 0..3 {
            let mut indices = [start + i, start + (i + 1) % 3];
            let mut key = indices.map(point);
            if key[0] > key[1] {
                key.swap(0, 1);
                indices.swap(0, 1);
            }
            edges
                .entry(key)
                .and_modify(|edge: &mut Edge| {
                    edge.feature = edge.indices.iter().zip(indices).any(|(&a, b)| {
                        let a = &vertices[a as usize];
                        let b = &vertices[b as usize];
                        a.color != b.color || a.normal().dot(b.normal()) < crease
                    });
                })
                .or_insert(Edge {
                    indices,
                    feature: true,
                });
        }
    }

    // One GPU index buffer: draw the prefix for outlines or all for wireframe.
    let mut lines = vec![0; edges.len() * 2];
    let mut front = 0;
    let mut back = lines.len();
    for edge in edges.into_values() {
        let offset = if edge.feature {
            front += 2;
            front - 2
        } else {
            back -= 2;
            back
        };
        lines[offset..offset + 2].copy_from_slice(&edge.indices);
    }
    (lines, front as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::{MeshBuilder, Units};
    use glam::Vec3;

    #[test]
    fn outlines_keep_boundaries_and_folds_but_skip_the_quad_diagonal() {
        let mut builder = MeshBuilder::with_capacity(0).unwrap();
        for triangle in [
            [Vec3::ZERO, Vec3::X, Vec3::Y],
            [Vec3::Y, Vec3::X, Vec3::X + Vec3::Y],
            [Vec3::X, Vec3::ZERO, Vec3::Z],
        ] {
            builder
                .triangle(triangle.map(|p| p.as_dvec3().to_array()), None, None)
                .unwrap();
        }
        let mesh = builder.finish(Units::Unspecified).unwrap();
        let (lines, features) = indices(&mesh.vertices);
        // Five boundary edges, the fold along X, then the wireframe-only diagonal.
        assert_eq!(features, 12);
        let diagonal = &lines[features as usize..];
        assert_eq!(diagonal.len(), 2);
        for i in [1, 2] {
            assert!(
                diagonal
                    .iter()
                    .any(|&j| mesh.vertices[j as usize].position == mesh.vertices[i].position)
            );
        }
    }
}
