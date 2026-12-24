mod picking;
mod stl;
mod vertices;
pub use vertices::{Indices, Vertices};

use glam::{DVec3, Vec3};
use rayon::prelude::*;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    collections::HashSet,
    fs::File,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

thread_local! {
    static SKIP_BVH: Cell<bool> = const { Cell::new(false) };
}

const DEFAULT_COLOR: [f32; 3] = [0.61, 0.74, 0.87];

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    // Metal expands these normalized attributes to floats during vertex fetch.
    pub normal: [i16; 4],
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
    pub segments: usize,
    pub units: Units,
}

#[derive(Clone, Copy)]
pub enum Units {
    Unspecified,
    Millimeters,
    Drawing(&'static str),
}

#[derive(Clone, Copy)]
pub struct Hit {
    pub point: Vec3,
    pub normal: Vec3,
    pub triangle: usize,
}

pub struct Texture {
    pub pixels: image::RgbaImage,
    pub wrap: [gltf::texture::WrappingMode; 2],
    pub mag: Option<gltf::texture::MagFilter>,
    pub min: Option<gltf::texture::MinFilter>,
}

pub struct MaterialRange {
    pub indices: std::ops::Range<u32>,
    pub texture: Option<usize>,
}

#[derive(Default)]
pub struct Textures {
    pub uv: Vec<[f32; 2]>,
    pub images: Vec<Texture>,
    pub ranges: Vec<MaterialRange>,
}

pub struct Mesh {
    pub textures: Textures,
    pub outlines: Vec<u32>,
    pub components: Vec<crate::components::Component>,
    pub hidden_layers: Vec<usize>,
    pub properties: Vec<(String, String)>,
    pub vertices: Arc<Vertices>,
    pub indices: Arc<Indices>,
    pub info: MeshInfo,
    pub min_z: f32,
    bvh: obvhs::bvh2::Bvh2,
    face_starts: Vec<u32>,
}

pub fn triangle_indices(indices: &[u32], triangle: usize) -> [u32; 3] {
    if indices.is_empty() {
        let start = (triangle * 3) as u32;
        [start, start + 1, start + 2]
    } else {
        indices.as_chunks::<3>().0[triangle]
    }
}

pub(crate) fn check_cancelled(cancelled: &AtomicBool) -> io::Result<()> {
    if cancelled.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    Ok(())
}

impl Mesh {
    pub fn component_at(&self, triangle: usize) -> usize {
        self.components
            .partition_point(|part| part.indices.end as usize <= triangle * 3)
    }

    pub fn vertex_capacity(&self) -> usize {
        self.vertices.reload_capacity()
    }

    pub fn load(path: &Path, vertex_capacity: usize, cancelled: &AtomicBool) -> io::Result<Self> {
        Self::load_tracked(path, vertex_capacity, cancelled, &mut HashSet::new())
    }

    pub fn load_for_quicklook(path: &Path, cancelled: &AtomicBool) -> io::Result<Self> {
        struct Guard(bool);
        impl Drop for Guard {
            fn drop(&mut self) {
                SKIP_BVH.set(self.0);
            }
        }
        let _guard = Guard(SKIP_BVH.replace(true));
        Self::load(path, 0, cancelled)
    }

    pub fn load_tracked(
        path: &Path,
        vertex_capacity: usize,
        cancelled: &AtomicBool,
        dependencies: &mut HashSet<PathBuf>,
    ) -> io::Result<Self> {
        check_cancelled(cancelled)?;
        let extension = path.extension().unwrap_or_default().to_ascii_lowercase();
        match extension.to_str() {
            Some("step" | "stp") => crate::step::read(
                io::BufReader::with_capacity(64 * 1024, File::open(path)?),
                vertex_capacity,
                cancelled,
            ),
            Some("stpz") => crate::step::read_stpz(
                io::BufReader::with_capacity(64 * 1024, File::open(path)?),
                vertex_capacity,
                cancelled,
            ),
            Some("brep" | "brp") => crate::step::read_brep(
                io::BufReader::with_capacity(64 * 1024, File::open(path)?),
                vertex_capacity,
                cancelled,
            ),
            Some("sldprt" | "sldasm") => crate::solidworks::read(path, vertex_capacity, cancelled),
            Some("glb" | "gltf") => {
                crate::gltf::read(path, vertex_capacity, cancelled, dependencies)
            }
            Some("obj") => crate::obj::read(path, vertex_capacity, cancelled, dependencies),
            Some("3mf") => crate::threemf::read(path, vertex_capacity, cancelled),
            Some("ply") => crate::ply::read(path, vertex_capacity, cancelled),
            Some("dxf") => crate::drawing::read(path, vertex_capacity, cancelled),
            Some("svg") => crate::svg::read(path, vertex_capacity, cancelled),
            Some("stl") => stl::read(&mut File::open(path)?, vertex_capacity, cancelled),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected a 3MF, BREP, DXF, GLB, glTF, OBJ, PLY, SLDASM, SLDPRT, STEP, STL, STP, STPZ or SVG file",
            )),
        }
    }
}

pub struct MeshBuilder {
    pub(crate) vertices: Vertices,
    pub(crate) indices: Indices,
    origin: Option<DVec3>,
    min: DVec3,
    max: DVec3,
    face_starts: Vec<u32>,
}

pub(crate) fn pack_normal(normal: DVec3) -> [i16; 4] {
    (normal.as_vec3().extend(0.) * i16::MAX as f32)
        .round()
        .as_i16vec4()
        .to_array()
}

pub(crate) fn pack_color(color: Option<[f32; 3]>) -> [u16; 4] {
    (Vec3::from(color.unwrap_or(DEFAULT_COLOR)).extend(1.) * u16::MAX as f32)
        .round()
        .as_u16vec4()
        .to_array()
}

/// Triangulates a simple (possibly concave) 3D polygon into index triples without
/// allocating for triangles or quads.
pub(crate) fn triangulate_polygon_with(
    points: &[DVec3],
    mut emit: impl FnMut([usize; 3]) -> io::Result<()>,
) -> io::Result<()> {
    let n = points.len();
    if n < 3 {
        return Ok(());
    }
    if n == 3 {
        return emit([0, 1, 2]);
    }
    if n == 4 {
        // Check if any vertex is reflex by comparing corner cross products against the
        // Newell normal; if a vertex is reflex, split along its diagonal.
        let mut normal = DVec3::ZERO;
        for i in 0..4 {
            let a = points[i];
            let b = points[(i + 1) & 3];
            normal.x += (a.y - b.y) * (a.z + b.z);
            normal.y += (a.z - b.z) * (a.x + b.x);
            normal.z += (a.x - b.x) * (a.y + b.y);
        }
        let mut reflex = None;
        for i in 0..4 {
            let prev = points[(i + 3) & 3];
            let curr = points[i];
            let next = points[(i + 1) & 3];
            if (curr - prev).cross(next - curr).dot(normal) < 0.0 {
                reflex = Some(i);
                break;
            }
        }
        let split_13 = match reflex {
            Some(1 | 3) => true,
            Some(0 | 2) => false,
            _ => points[1].distance_squared(points[3]) < points[0].distance_squared(points[2]),
        };
        return if split_13 {
            emit([1, 2, 3])?;
            emit([1, 3, 0])
        } else {
            emit([0, 1, 2])?;
            emit([0, 2, 3])
        };
    }
    // Newell's method computes a robust polygon normal even for concave faces.
    let mut normal = DVec3::ZERO;
    for i in 0..n {
        let a = points[i];
        let b = points[(i + 1) % n];
        normal.x += (a.y - b.y) * (a.z + b.z);
        normal.y += (a.z - b.z) * (a.x + b.x);
        normal.z += (a.x - b.x) * (a.y + b.y);
    }
    let abs = normal.abs();
    let project = |p: DVec3| -> [f64; 2] {
        if abs.x >= abs.y && abs.x >= abs.z {
            if normal.x >= 0.0 {
                [p.y, p.z]
            } else {
                [p.z, p.y]
            }
        } else if abs.y >= abs.z {
            if normal.y >= 0.0 {
                [p.z, p.x]
            } else {
                [p.x, p.z]
            }
        } else if normal.z >= 0.0 {
            [p.x, p.y]
        } else {
            [p.y, p.x]
        }
    };
    let pts2d: Vec<[f64; 2]> = points.iter().copied().map(project).collect();
    let cross2 = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| -> f64 {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    let point_in_tri = |p: [f64; 2], a: [f64; 2], b: [f64; 2], c: [f64; 2]| -> bool {
        let c1 = cross2(a, b, p);
        let c2 = cross2(b, c, p);
        let c3 = cross2(c, a, p);
        c1 >= -1e-12 && c2 >= -1e-12 && c3 >= -1e-12
    };

    let mut poly: Vec<usize> = (0..n).collect();
    let mut guard = n * n;
    while poly.len() > 3 && guard > 0 {
        guard -= 1;
        let m = poly.len();
        let mut clipped = false;
        for i in 0..m {
            let prev = poly[(i + m - 1) % m];
            let curr = poly[i];
            let next = poly[(i + 1) % m];
            let (a, b, c) = (pts2d[prev], pts2d[curr], pts2d[next]);
            if cross2(a, b, c) <= 1e-12 {
                continue;
            }
            let contains_other = poly.iter().copied().any(|idx| {
                idx != prev
                    && idx != curr
                    && idx != next
                    && points[idx] != points[prev]
                    && points[idx] != points[curr]
                    && points[idx] != points[next]
                    && point_in_tri(pts2d[idx], a, b, c)
            });
            if !contains_other {
                emit([prev, curr, next])?;
                poly.remove(i);
                clipped = true;
                break;
            }
        }
        if !clipped {
            break;
        }
    }
    if poly.len() == 3 {
        emit([poly[0], poly[1], poly[2]])?;
    } else if poly.len() > 3 {
        for i in 1..poly.len() - 1 {
            emit([poly[0], poly[i], poly[i + 1]])?;
        }
    }
    Ok(())
}

impl MeshBuilder {
    pub fn with_capacity(vertices: usize) -> io::Result<Self> {
        Ok(Self {
            vertices: Vertices::new(vertices)?,
            indices: Indices::new(0)?,
            origin: None,
            min: DVec3::ZERO,
            max: DVec3::ZERO,
            face_starts: Vec::new(),
        })
    }

    pub fn begin_face(&mut self) {
        self.face_starts.push((self.indices.len() / 3) as u32);
    }

    pub fn triangle(&mut self, points: [[f64; 3]; 3]) -> io::Result<()> {
        let [a, b, c] = points.map(DVec3::from_array);
        let Some(face) = (b - a).cross(c - a).try_normalize() else {
            return Ok(());
        };
        let normal = pack_normal(face);
        let color = pack_color(None);
        for p in [a, b, c] {
            self.vertex(p, normal, color)?;
        }
        Ok(())
    }

    pub fn vertex(&mut self, point: DVec3, normal: [i16; 4], color: [u16; 4]) -> io::Result<u32> {
        // Shift far-away CAD coordinates before narrowing to the GPU's f32 format.
        let origin = *self.origin.get_or_insert(point);
        let local = point - origin;
        self.min = self.min.min(local);
        self.max = self.max.max(local);
        let id = self.vertices.len() as u32;
        self.vertices.push(Vertex {
            position: local.as_vec3().to_array(),
            normal,
            color,
        })?;
        Ok(id)
    }

    pub fn finish(self, units: Units, cancelled: &AtomicBool) -> io::Result<Mesh> {
        self.build(units, cancelled, false)
    }

    pub(crate) fn build(
        self,
        units: Units,
        cancelled: &AtomicBool,
        drawing: bool,
    ) -> io::Result<Mesh> {
        let mut vertices = self.vertices;
        if vertices.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                if drawing {
                    "No supported 2D profile geometry"
                } else {
                    "No usable triangles"
                },
            ));
        }
        check_cancelled(cancelled)?;
        let center = (self.max + self.min) * 0.5;
        let offset = |v: &Vertex| DVec3::from(v.position.map(f64::from)) - center;
        let radius = vertices
            .par_iter()
            .with_min_len(4096)
            .map(|v| offset(v).length_squared())
            .reduce(|| 0.0, f64::max)
            .sqrt();
        // Finite model coordinates can still overflow when their differences
        // are stored as f32. Never feed an invalid normalization into the BVH.
        if !radius.is_finite() || radius == 0.0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid model extent",
            ));
        }
        vertices
            .as_mut_slice()
            .par_iter_mut()
            .with_min_len(4096)
            .for_each(|vertex| {
                vertex.position = (offset(vertex) / radius).as_vec3().to_array();
            });
        check_cancelled(cancelled)?;
        let triangles = if drawing {
            0
        } else if self.indices.is_empty() {
            vertices.len() / 3
        } else {
            self.indices.len() / 3
        };
        let bvh = if drawing || SKIP_BVH.get() {
            Default::default()
        } else {
            picking::index(&vertices, &self.indices, triangles, cancelled)?
        };
        Ok(Mesh {
            textures: Default::default(),
            outlines: Vec::new(),
            components: Vec::new(),
            hidden_layers: Vec::new(),
            properties: Vec::new(),
            bvh,
            face_starts: self.face_starts,
            info: MeshInfo {
                dimensions: (self.max - self.min).to_array(),
                triangles,
                segments: if drawing { vertices.len() / 2 } else { 0 },
                units,
            },
            min_z: ((self.min.z - center.z) / radius) as f32,
            vertices: Arc::new(vertices),
            indices: Arc::new(self.indices),
        })
    }
}
