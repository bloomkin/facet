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

pub fn read_stpz(
    input: impl io::Read,
    vertex_capacity: usize,
    cancelled: &AtomicBool,
) -> io::Result<Mesh> {
    read(flate2::read::GzDecoder::new(input), vertex_capacity, cancelled)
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
    let mesh = |solid: &Solid| {
        check_cancelled(cancelled)?;
        let mut mesh = Solid::mesh([solid], Default::default()).map_err(invalid)?;
        // Facet derives outlines from triangles, so discard OCCT's edge polylines.
        mesh.edges = Vec::new();
        Ok(mesh)
    };
    let mut pack = |batch: Vec<io::Result<cadrum::Mesh>>| -> io::Result<()> {
        for item in batch {
            check_cancelled(cancelled)?;
            append(&mut builder, item?)?;
        }
        Ok(())
    };
    if let [solid] = solids.as_slice() {
        append(&mut builder, mesh(solid)?)?;
    } else {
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
    builder.finish(Units::Millimeters, cancelled)
}

// Keep placed solids' face ranges independent even if their face IDs match.
fn append(builder: &mut MeshBuilder, mesh: cadrum::Mesh) -> io::Result<()> {
    // Cadrum emits disjoint vertex ranges per face. Preserve those seams, but
    // reuse each referenced vertex across the triangles within the same face.
    let mut remap = vec![u32::MAX; mesh.vertices.len()];
    let mut color = pack_color(None);
    let mut previous = None;
    for (&indices, &face) in mesh.indices.as_chunks::<3>().0.iter().zip(&mesh.face_ids) {
        let [a, b, c] = indices.map(|i| mesh.vertices[i]);
        let Some(flat) = (b - a).cross(c - a).try_normalize() else {
            continue;
        };
        if previous != Some(face) {
            builder.begin_face();
            previous = Some(face);
            color = pack_color(
                mesh.colormap
                    .get(&face)
                    .map(|c| [c.r, c.g, c.b].map(rune::color::extended_srgb_decode)),
            );
        }
        for i in indices {
            let mut id = remap[i];
            if id == u32::MAX {
                let normal = mesh.normals[i].try_normalize();
                id =
                    builder.vertex(mesh.vertices[i], pack_normal(normal.unwrap_or(flat)), color)?;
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
