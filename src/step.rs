use crate::mesh::{Mesh, MeshBuilder, Units, check_cancelled, pack_color, pack_normal};
use cadrum::Solid;
use rayon::prelude::*;
use std::io;
use std::sync::atomic::AtomicBool;

pub fn read(
    mut input: impl io::Read,
    vertex_capacity: usize,
    cancelled: &AtomicBool,
) -> io::Result<Mesh> {
    let invalid = |error| io::Error::new(io::ErrorKind::InvalidData, error);
    let solids = Solid::read_step(&mut input, Default::default()).map_err(invalid)?;
    tessellate(solids, vertex_capacity, cancelled)
}

const MAX_STPZ_DECOMPRESSED_BYTES: usize = 512 * 1024 * 1024;

struct BoundedReader<'a, R> {
    inner: R,
    remaining: usize,
    cancelled: &'a AtomicBool,
    error: Option<io::Error>,
}

impl<R: io::Read> io::Read for BoundedReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.error.is_some() {
            return Ok(0);
        }
        if let Err(err) = check_cancelled(self.cancelled) {
            self.error = Some(err);
            return Err(io::ErrorKind::Interrupted.into());
        }
        if self.remaining == 0 {
            let err = io::Error::new(
                io::ErrorKind::InvalidData,
                "Compressed STEP exceeds maximum decompressed size",
            );
            self.error = Some(io::Error::new(err.kind(), err.to_string()));
            return Err(err);
        }
        let max_len = buf.len().min(self.remaining);
        match self.inner.read(&mut buf[..max_len]) {
            Ok(n) => {
                self.remaining -= n;
                if n == max_len && self.remaining == 0 {
                    let mut extra = [0u8; 1];
                    match self.inner.read(&mut extra) {
                        Ok(0) => {}
                        Ok(_) => {
                            let err = io::Error::new(
                                io::ErrorKind::InvalidData,
                                "Compressed STEP exceeds maximum decompressed size",
                            );
                            self.error = Some(io::Error::new(err.kind(), err.to_string()));
                            return Err(err);
                        }
                        Err(err) => {
                            self.error = Some(io::Error::new(err.kind(), err.to_string()));
                            return Err(err);
                        }
                    }
                }
                Ok(n)
            }
            Err(err) => {
                self.error = Some(io::Error::new(err.kind(), err.to_string()));
                Err(err)
            }
        }
    }
}

pub fn read_stpz(
    input: impl io::Read,
    vertex_capacity: usize,
    cancelled: &AtomicBool,
) -> io::Result<Mesh> {
    let invalid = |error| io::Error::new(io::ErrorKind::InvalidData, error);
    let mut reader = BoundedReader {
        inner: flate2::read::GzDecoder::new(input),
        remaining: MAX_STPZ_DECOMPRESSED_BYTES,
        cancelled,
        error: None,
    };
    let solids = Solid::read_step(&mut reader, Default::default());
    // Cadrum's FFI reader callback maps io::Error to EOF; propagate captured errors first.
    if let Some(err) = reader.error.take() {
        return Err(err);
    }
    tessellate(solids.map_err(invalid)?, vertex_capacity, cancelled)
}

pub fn read_brep(
    mut input: impl io::Read,
    vertex_capacity: usize,
    cancelled: &AtomicBool,
) -> io::Result<Mesh> {
    let invalid = |error| io::Error::new(io::ErrorKind::InvalidData, error);
    let solids = Solid::read_brep(&mut input).map_err(invalid)?;
    tessellate(solids, vertex_capacity, cancelled)
}

fn tessellate(
    solids: Vec<Solid>,
    vertex_capacity: usize,
    cancelled: &AtomicBool,
) -> io::Result<Mesh> {
    let invalid = |error| io::Error::new(io::ErrorKind::InvalidData, error);
    check_cancelled(cancelled)?;
    let mut builder = MeshBuilder::with_capacity(vertex_capacity)?;
    let mut remap = Vec::new();
    let mesh = |solid: &Solid| {
        check_cancelled(cancelled)?;
        let mut mesh = Solid::mesh([solid], Default::default()).map_err(invalid)?;
        // Facet derives outlines from triangles, so discard OCCT's edge polylines.
        mesh.edges = Vec::new();
        Ok(mesh)
    };
    if let [solid] = solids.as_slice() {
        append(&mut builder, &mut remap, mesh(solid)?)?;
    } else {
        let mut pack = |batch: Vec<io::Result<cadrum::Mesh>>| -> io::Result<()> {
            for item in batch {
                check_cancelled(cancelled)?;
                append(&mut builder, &mut remap, item?)?;
            }
            Ok(())
        };
        let mut solids = solids.into_iter();
        let mut pending = Vec::new();
        while solids.len() > 0 {
            check_cancelled(cancelled)?;
            // Two solids per worker let fast workers pick up more work while
            // complex parts tessellate, with bounded temporary geometry.
            #[expect(
                clippy::map_clone,
                reason = "Placed solids can share mutable OCCT triangulations and need deep copies before parallel meshing"
            )]
            let batch: Vec<_> = solids
                .by_ref()
                .take(2 * rayon::current_num_threads())
                .map(|s| s.clone())
                .collect();
            // Pack in file order while the next batch tessellates.
            let (packed, next) = rayon::join(
                || pack(pending),
                || batch.into_par_iter().map(|solid| mesh(&solid)).collect(),
            );
            packed?;
            pending = next;
        }
        pack(pending)?;
    }
    drop(remap);
    builder.finish(Units::Millimeters, cancelled)
}

// Keep placed solids' face ranges independent even if their face IDs match.
fn append(builder: &mut MeshBuilder, remap: &mut Vec<u32>, mesh: cadrum::Mesh) -> io::Result<()> {
    // Cadrum emits disjoint vertex ranges per face. Preserve those seams, but
    // reuse each referenced vertex across the triangles within the same face.
    remap.clear();
    remap.resize(mesh.vertices.len(), u32::MAX);
    let mut color = pack_color(None);
    let mut previous = None;
    for (&indices, &face) in mesh.indices.as_chunks::<3>().0.iter().zip(&mesh.face_ids) {
        let [a, b, c] = indices.map(|i| mesh.vertices[i]);
        let cross = (b - a).cross(c - a);
        let len_sq = cross.length_squared();
        if !(len_sq > 0.0 && len_sq.is_finite()) {
            continue;
        }
        if previous != Some(face) {
            builder.begin_face();
            previous = Some(face);
            color = pack_color(
                mesh.colormap
                    .get(&face)
                    .map(|c| [c.r, c.g, c.b].map(rune::color::extended_srgb_decode)),
            );
        }
        let mut flat = None;
        for i in indices {
            let mut id = remap[i];
            if id == u32::MAX {
                let normal = mesh.normals[i].try_normalize();
                let dir = normal.unwrap_or_else(|| *flat.get_or_insert_with(|| cross / len_sq.sqrt()));
                id = builder.vertex(mesh.vertices[i], pack_normal(dir), color)?;
                // A missing surface normal requires a triangle-specific normal.
                if normal.is_some() {
                    remap[i] = id;
                }
            }
            builder.indices.push(id)?;
        }
    }
    Ok(())
}

#[test]
fn tangent_normal_and_fit_stay_on_the_selected_sphere_instance() {
    use cadrum::DVec3;
    use glam::Vec3;
    let sphere = Solid::sphere(1.);
    let parts = [
        sphere.shallow().translate(-DVec3::X * 2.),
        sphere.translate(DVec3::X * 2.),
    ];
    let mut bytes = Vec::new();
    Solid::write_step(&parts, &mut bytes, Default::default()).unwrap();
    let mesh = read(bytes.as_slice(), 0, &AtomicBool::new(false)).unwrap();
    assert!(mesh.vertices.len() < mesh.indices.len());
    let hit = mesh.pick(Vec3::new(-0.5, 0., 2.), -Vec3::Z).unwrap();
    assert!(hit.normal.x > 0.4 && hit.normal.z > 0.8);
    let mut bounds = (f32::INFINITY, f32::NEG_INFINITY);
    for p in mesh.face_points(hit) {
        bounds = (bounds.0.min(p.x), bounds.1.max(p.x));
    }
    assert!(bounds.0 < -0.95 && bounds.1 > -0.4 && bounds.1 < -0.3);
}
