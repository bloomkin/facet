use glam::DVec3;
use std::{fs::File, io, path::Path};

const DEFAULT_COLOR: [f32; 3] = [0.61, 0.74, 0.87];

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub color: [f32; 3],
}

pub struct Mesh {
    pub vertices: Vec<Vertex>,
}

impl Mesh {
    pub fn load(path: &Path) -> io::Result<Self> {
        Self::read(&mut File::open(path)?)
    }

    fn read(input: &mut (impl io::Read + io::Seek)) -> io::Result<Self> {
        let mut vertices = Vec::new();
        let mut min = DVec3::splat(f64::INFINITY);
        let mut max = DVec3::splat(f64::NEG_INFINITY);
        for triangle in stl_io::create_stl_reader(input)? {
            // STL facet normals can be zero or stale. Use winding and skip collapsed faces.
            let points = triangle?.vertices.map(|v| DVec3::from(v.0.map(f64::from)));
            let [a, b, c] = points;
            let Some(normal) = (b - a).cross(c - a).try_normalize() else {
                continue;
            };
            for point in points {
                min = min.min(point);
                max = max.max(point);
                vertices.push(Vertex {
                    position: point.as_vec3().to_array(),
                    normal: normal.as_vec3().to_array(),
                    color: DEFAULT_COLOR,
                });
            }
        }
        if vertices.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "No usable STL triangles",
            ));
        }

        // Fit the actual vertices to a unit sphere, even for models far from the origin.
        let center = (max + min) * 0.5;
        let offset = |v: &Vertex| DVec3::from(v.position.map(f64::from)) - center;
        let radius = vertices
            .iter()
            .map(|v| offset(v).length_squared())
            .fold(0.0, f64::max)
            .sqrt();
        for vertex in &mut vertices {
            vertex.position = (offset(vertex) / radius).as_vec3().to_array();
        }
        Ok(Self { vertices })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_only_valid_faces_and_rebuilds_normals() {
        let mut input = io::Cursor::new(
            b"solid part
facet normal 0 0 0
outer loop
vertex 100 200 300
vertex 104 200 300
vertex 100 203 300
endloop
endfacet
facet normal 0 0 0
outer loop
vertex 0 0 0
vertex 0 0 0
vertex 0 0 0
endloop
endfacet
endsolid part",
        );
        let mesh = Mesh::read(&mut input).unwrap();
        assert_eq!(mesh.vertices.len(), 3);
        assert_eq!(mesh.vertices[0].position, [-0.8, -0.6, 0.0]);
        assert_eq!(mesh.vertices[0].normal, [0.0, 0.0, 1.0]);
    }
}
