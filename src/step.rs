use crate::mesh::{Mesh, MeshBuilder, Units};
use cadrum::Solid;
use rayon::prelude::*;
use std::io;

pub fn read(mut input: impl io::Read, vertex_capacity: usize) -> io::Result<Mesh> {
    let invalid = |error| io::Error::new(io::ErrorKind::InvalidData, error);
    let solids = Solid::read_step(&mut input, Default::default()).map_err(invalid)?;
    let mut builder = MeshBuilder::with_capacity(vertex_capacity)?;
    let mesh = |solid: Solid| {
        let mut mesh = Solid::mesh([&solid], Default::default()).map_err(invalid)?;
        // Facet derives outlines from triangles, so discard OCCT's edge polylines.
        mesh.edges = Vec::new();
        Ok(mesh)
    };
    let mut pack = |batch: Vec<io::Result<cadrum::Mesh>>| -> io::Result<()> {
        for item in batch {
            append(&mut builder, item?)?;
        }
        Ok(())
    };
    let mut solids = solids.into_iter();
    if solids.len() == 1 {
        pack(solids.map(mesh).collect())?;
    } else {
        let mut pending = Vec::new();
        while solids.len() > 0 {
            // Drop originals as each batch is consumed.
            #[expect(
                clippy::map_clone,
                reason = "Placed solids can share mutable OCCT triangulations and need deep copies before parallel meshing"
            )]
            let batch: Vec<_> = solids
                .by_ref()
                .take(rayon::current_num_threads())
                .map(|s| s.clone())
                .collect();
            // Pack in file order while the next batch tessellates.
            let (packed, next) = rayon::join(
                || pack(pending),
                || batch.into_par_iter().map(mesh).collect(),
            );
            packed?;
            pending = next;
        }
        pack(pending)?;
    }
    builder.finish(Units::Millimeters)
}

// Keep placed solids' face ranges independent even if their face IDs match.
fn append(builder: &mut MeshBuilder, mesh: cadrum::Mesh) -> io::Result<()> {
    let mut color = None;
    let mut previous = None;
    for (&indices, &face) in mesh.indices.as_chunks::<3>().0.iter().zip(&mesh.face_ids) {
        if previous != Some(face) {
            builder.begin_face();
            previous = Some(face);
            color = mesh
                .colormap
                .get(&face)
                .map(|c| [c.r, c.g, c.b].map(rune::color::extended_srgb_decode));
        }
        let points = indices.map(|i| mesh.vertices[i].to_array());
        let normals = indices.map(|i| mesh.normals[i].to_array());
        builder.triangle(points, Some(normals), color)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
