use crate::mesh::{Mesh, MeshBuilder, Units};
use cadrum::Solid;
use rayon::prelude::*;
use std::{fs::File, io, path::Path};

pub fn load(path: &Path) -> io::Result<Mesh> {
    read(File::open(path)?)
}

fn read(mut input: impl io::Read) -> io::Result<Mesh> {
    let invalid = |error| io::Error::new(io::ErrorKind::InvalidData, error);
    let solids = Solid::read_step(&mut input, Default::default()).map_err(invalid)?;
    let mut builder = MeshBuilder::default();
    if let [solid] = solids.as_slice() {
        append(
            &mut builder,
            Solid::mesh([solid], Default::default()).map_err(invalid)?,
        );
    } else {
        // Placed instances may share mutable OpenCascade triangulations. Deep-copy
        // before parallel meshing and bound temporary geometry to one batch.
        for batch in solids.chunks(rayon::current_num_threads()) {
            let meshes: Vec<_> = batch
                .to_vec()
                .into_par_iter()
                .map(|solid| Solid::mesh([&solid], Default::default()))
                .collect();
            for mesh in meshes {
                append(&mut builder, mesh.map_err(invalid)?);
            }
        }
    }
    builder.finish(Units::Millimeters)
}

// Keep placed solids' face ranges independent even if their face IDs match.
fn append(builder: &mut MeshBuilder, mesh: cadrum::Mesh) {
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
        builder.triangle(points, Some(normals), color);
    }
}

#[cfg(test)]
mod tests;
