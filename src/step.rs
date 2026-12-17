use crate::mesh::{Mesh, MeshBuilder, Units};
use cadrum::Solid;
use std::{fs::File, io, path::Path};

pub fn load(path: &Path) -> io::Result<Mesh> {
    read(File::open(path)?)
}

fn read(mut input: impl io::Read) -> io::Result<Mesh> {
    let invalid = |error| io::Error::new(io::ErrorKind::InvalidData, error);
    let solids = Solid::read_step(&mut input, Default::default()).map_err(invalid)?;
    let mut builder = MeshBuilder::default();
    // STEP instances can share face IDs. Keep each placed solid's ranges independent.
    for solid in &solids {
        let mesh = Solid::mesh([solid], Default::default()).map_err(invalid)?;
        let mut previous = None;
        for (&indices, &face) in mesh.indices.as_chunks::<3>().0.iter().zip(&mesh.face_ids) {
            if previous != Some(face) {
                builder.begin_face();
                previous = Some(face);
            }
            let points = indices.map(|i| mesh.vertices[i].to_array());
            let normals = indices.map(|i| mesh.normals[i].to_array());
            let color = mesh
                .colormap
                .get(&face)
                .map(|c| [c.r, c.g, c.b].map(rune::color::extended_srgb_decode));
            builder.triangle(points, Some(normals), color);
        }
    }
    builder.finish(Units::Millimeters)
}

#[cfg(test)]
mod tests;
