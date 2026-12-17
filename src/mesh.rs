mod picking;
mod vertices;
pub use vertices::Vertices;

use glam::{DVec3, Vec3};
use std::{fs::File, io, path::Path, sync::Arc};

const DEFAULT_COLOR: [f32; 3] = [0.61, 0.74, 0.87];

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    // Metal expands these normalized attributes to floats during vertex fetch.
    normal: [i16; 4],
    pub color: [u16; 4],
}

impl Vertex {
    pub fn normal(self) -> Vec3 {
        glam::I16Vec4::from(self.normal)
            .as_vec4()
            .truncate()
            .normalize()
    }
}

#[derive(Clone, Copy)]
pub struct MeshInfo {
    pub dimensions: [f64; 3],
    pub triangles: usize,
    pub units: Units,
}

#[derive(Clone, Copy)]
pub enum Units {
    Unspecified,
    Millimeters,
}

#[derive(Clone, Copy)]
pub struct Hit {
    pub point: Vec3,
    pub normal: Vec3,
    triangle: usize,
}

pub struct Mesh {
    pub vertices: Arc<Vertices>,
    pub info: MeshInfo,
    pub min_z: f32,
    bvh: obvhs::bvh2::Bvh2,
    face_starts: Vec<usize>,
}

impl Mesh {
    pub fn vertex_capacity(&self) -> usize {
        self.vertices.reload_capacity()
    }

    pub fn load(path: &Path, vertex_capacity: usize) -> io::Result<Self> {
        let extension = path.extension().unwrap_or_default().to_ascii_lowercase();
        match extension.to_str() {
            Some("step" | "stp") => crate::step::read(File::open(path)?, vertex_capacity),
            Some("stl") => Self::read_stl(&mut File::open(path)?),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected an STL, STEP or STP file",
            )),
        }
    }

    fn read_stl(input: &mut (impl io::Read + io::Seek)) -> io::Result<Self> {
        let triangles = stl_io::create_stl_reader(input)?;
        let mut builder = MeshBuilder::with_capacity(triangles.size_hint().0 * 3)?;
        for triangle in triangles {
            // STL facet normals can be zero or stale. Rebuild them from winding.
            builder.triangle(triangle?.vertices.map(|v| v.0.map(f64::from)), None, None)?;
        }
        builder.finish(Units::Unspecified)
    }
}

pub struct MeshBuilder {
    vertices: Vertices,
    origin: Option<DVec3>,
    min: DVec3,
    max: DVec3,
    face_starts: Vec<usize>,
}

impl MeshBuilder {
    pub fn with_capacity(vertices: usize) -> io::Result<Self> {
        Ok(Self {
            vertices: Vertices::new(vertices)?,
            origin: None,
            min: DVec3::ZERO,
            max: DVec3::ZERO,
            face_starts: Vec::new(),
        })
    }

    pub fn begin_face(&mut self) {
        self.face_starts.push(self.vertices.len() / 3);
    }

    pub fn triangle(
        &mut self,
        points: [[f64; 3]; 3],
        normals: Option<[[f64; 3]; 3]>,
        color: Option<[f32; 3]>,
    ) -> io::Result<()> {
        let points = points.map(DVec3::from_array);
        let [a, b, c] = points;
        let Some(face) = (b - a).cross(c - a).try_normalize() else {
            return Ok(());
        };
        // Shift far-away CAD coordinates before narrowing to the GPU's f32 format.
        let origin = *self.origin.get_or_insert(a);
        let color = Vec3::from(color.unwrap_or(DEFAULT_COLOR)).extend(1.);
        let color = (color * u16::MAX as f32).round().as_u16vec4().to_array();
        for (i, point) in points.into_iter().enumerate() {
            let local = point - origin;
            self.min = self.min.min(local);
            self.max = self.max.max(local);
            let normal = normals
                .and_then(|n| DVec3::from_array(n[i]).try_normalize())
                .unwrap_or(face);
            self.vertices.push(Vertex {
                position: local.as_vec3().to_array(),
                normal: (normal.as_vec3().extend(0.) * i16::MAX as f32)
                    .round()
                    .as_i16vec4()
                    .to_array(),
                color,
            })?;
        }
        Ok(())
    }

    pub fn finish(self, units: Units) -> io::Result<Mesh> {
        let mut vertices = self.vertices;
        if vertices.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "No usable triangles",
            ));
        }

        let center = (self.max + self.min) * 0.5;
        let offset = |v: &Vertex| DVec3::from(v.position.map(f64::from)) - center;
        let radius = vertices
            .iter()
            .map(|v| offset(v).length_squared())
            .fold(0.0, f64::max)
            .sqrt();
        for vertex in vertices.as_mut_slice() {
            vertex.position = (offset(vertex) / radius).as_vec3().to_array();
        }
        let bvh = picking::index(&vertices);
        Ok(Mesh {
            bvh,
            face_starts: self.face_starts,
            info: MeshInfo {
                dimensions: (self.max - self.min).to_array(),
                triangles: vertices.len() / 3,
                units,
            },
            min_z: ((self.min.z - center.z) / radius) as f32,
            vertices: Arc::new(vertices),
        })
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
        let mesh = Mesh::read_stl(&mut input).unwrap();
        assert_eq!(mesh.info.triangles, 1);
        assert_eq!(mesh.info.dimensions, [4.0, 3.0, 0.0]);
        assert_eq!(mesh.vertices[0].position, [-0.8, -0.6, 0.0]);
        assert_eq!(mesh.vertices[0].normal(), Vec3::Z);
    }
}
