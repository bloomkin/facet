use crate::mesh::{Mesh, MeshBuilder, Units, check_cancelled, pack_color, pack_normal};
use glam::{DMat4, DVec3};
use std::{fs, io, path::Path, sync::atomic::AtomicBool};

pub fn read(path: &Path, vertex_capacity: usize, cancelled: &AtomicBool) -> io::Result<Mesh> {
    let data = fs::read(path)?;
    check_cancelled(cancelled)?;
    let scene = sldw_read::read_assembly(&data, &mut |name| {
        // References come from the file. Only load sibling parts, never arbitrary paths.
        let part = Path::new(name);
        if part.file_name()? != name || !part.extension()?.eq_ignore_ascii_case("sldprt") {
            return None;
        }
        let sibling = path.with_file_name(name);
        if !sibling.symlink_metadata().ok()?.is_file() {
            return None;
        }
        fs::read(sibling).ok()
    });
    let properties = sldw_read::properties::read(&data).unwrap_or_default();
    drop(data);
    check_cancelled(cancelled)?;
    let scene = scene.map_err(|error| match error {
        sldw_read::Error::MissingStream(_) | sldw_read::Error::NoGeometry(_) => io::Error::new(
            io::ErrorKind::InvalidData,
            "No saved SolidWorks display geometry. Open the parent assembly or export as STEP.",
        ),
        _ => io::Error::new(io::ErrorKind::InvalidData, error),
    })?;
    if let Some(name) = scene.info.missing.first() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Missing geometry for {name}. Place the referenced parts beside the assembly or export as STEP."
            ),
        ));
    }
    let mut builder = MeshBuilder::with_capacity(vertex_capacity)?;
    let mut outlines = Vec::new();
    let mut components = Vec::new();
    let mut instance = None;
    for mesh in scene.meshes {
        check_cancelled(cancelled)?;
        if instance != Some(mesh.instance) {
            instance = Some(mesh.instance);
            let mut details = mesh.props.clone();
            let path = details
                .iter()
                .find(|(k, _)| k == "Component")
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            details.retain(|(k, _)| k != "Component");
            let index = builder.indices.len() as u32;
            let vertex = builder.vertices.len() as u32;
            components.push(crate::components::Component {
                name: mesh.name.clone(),
                path,
                details,
                indices: index..index,
                vertices: vertex..vertex,
                bounds: Default::default(),
            });
        }
        append(&mut builder, &mesh, &mut outlines)?;
        let part = components.last_mut().unwrap();
        part.indices.end = builder.indices.len() as u32;
        part.vertices.end = builder.vertices.len() as u32;
        if let Some(material) = &mesh.material
            && !part
                .details
                .iter()
                .any(|(k, v)| k == "Appearance material" && v == material)
        {
            part.details
                .push(("Appearance material".into(), material.clone()));
        }
    }
    let mut model = builder.finish(Units::Millimeters, cancelled)?;
    for part in &mut components {
        let vertices = &model.vertices[part.vertices.start as usize..part.vertices.end as usize];
        let mut min = glam::Vec3::splat(f32::INFINITY);
        let mut max = -min;
        for v in vertices {
            let p = glam::Vec3::from(v.position);
            min = min.min(p);
            max = max.max(p);
        }
        part.bounds = [min, max];
    }
    model.components = components;
    model.properties = properties;
    model.outlines = outlines;
    Ok(model)
}

fn append(
    builder: &mut MeshBuilder,
    mesh: &sldw_read::model::Mesh,
    outlines: &mut Vec<u32>,
) -> io::Result<()> {
    // The reader stores row-major transforms in metres. Apply placement before
    // narrowing to GPU coordinates so small details survive large translations.
    let placement = DMat4::from_cols_array(&mesh.transform).transpose();
    let color = pack_color(Some(mesh.color.map(rune::color::extended_srgb_decode)));
    let positions = mesh.positions.as_chunks::<3>().0;
    let normals = mesh.normals.as_chunks::<3>().0;
    let mut remap = vec![u32::MAX; positions.len()];
    let mut faces = mesh.face_starts.iter().copied().peekable();
    for (index, &triangle) in mesh.indices.as_chunks::<3>().0.iter().enumerate() {
        if faces.next_if_eq(&index).is_some() {
            builder.begin_face();
        }
        let ids = triangle.map(|index| index as usize);
        let point =
            |i: usize| placement.transform_point3(DVec3::from(positions[i].map(f64::from))) * 1000.;
        for i in ids {
            let mut id = remap[i];
            if id == u32::MAX {
                let position = point(i);
                if !position.is_finite() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Invalid SolidWorks coordinate",
                    ));
                }
                let normal = placement
                    .transform_vector3(DVec3::from(normals[i].map(f64::from)))
                    .try_normalize();
                let direction = normal.unwrap_or_else(|| {
                    let [a, b, c] = ids.map(point);
                    (b - a).cross(c - a).normalize_or_zero()
                });
                id = builder.vertex(position, pack_normal(direction), color)?;
                if normal.is_some() {
                    remap[i] = id;
                }
            }
            builder.indices.push(id)?;
        }
    }
    for &[a, b] in &mesh.edges {
        let pair = [remap[a as usize], remap[b as usize]];
        if !pair.contains(&u32::MAX) {
            outlines.extend(pair);
        }
    }
    Ok(())
}

#[test]
fn places_and_picks_indexed_solidworks_faces_in_millimeters() {
    use glam::Vec3;
    let mut builder = MeshBuilder::with_capacity(0).unwrap();
    // Rotate the XY plane onto YZ and place a second copy 3 metres away.
    let mut part = sldw_read::model::Mesh {
        positions: vec![0., 0., 0., 1., 0., 0., 1., 2., 0., 0., 2., 0.],
        normals: [0., 0., 1.].repeat(4),
        indices: vec![0, 1, 2, 0, 2, 3],
        // Adjacent coplanar faces must remain independently pickable.
        face_starts: vec![0, 1],
        transform: [
            0., 0., 1., 0., 0., 1., 0., 0., -1., 0., 0., 0., 0., 0., 0., 1.,
        ],
        color: [0.5, 0., 1.],
        ..Default::default()
    };
    append(&mut builder, &part, &mut Vec::new()).unwrap();
    part.transform[3] = 3.;
    append(&mut builder, &part, &mut Vec::new()).unwrap();
    let mesh = builder
        .finish(Units::Millimeters, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(mesh.info.dimensions, [3000., 2000., 1000.]);
    assert_eq!(mesh.vertices[0].color, [14027, 0, 65535, 65535]);
    let hit = mesh.pick(Vec3::new(2., 0.1, 0.), -Vec3::X).unwrap();
    assert!(hit.point.x > 0.);
    assert_eq!(hit.normal, Vec3::X);
    assert_eq!(mesh.face_points(hit).count(), 3);
}
