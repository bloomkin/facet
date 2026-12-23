use crate::{
    components::Component,
    mesh::{
        MaterialRange, Mesh, MeshBuilder, Texture, Textures, Units, check_cancelled, pack_color,
        pack_normal,
    },
};
use base64::Engine;
use glam::{Affine2, DMat4, DVec3, Vec2, Vec3};
use gltf::{Node, Primitive, mesh::Mode};
use std::{collections::HashMap, fs, io, path::Path, sync::atomic::AtomicBool};

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

pub fn read(path: &Path, capacity: usize, cancelled: &AtomicBool) -> io::Result<Mesh> {
    let bytes = fs::read(path)?;
    check_cancelled(cancelled)?;
    // Borrow the binary chunk directly, including any embedded images.
    let glb = gltf::binary::Glb::from_slice(&bytes).map_err(invalid)?;
    let blob = glb
        .bin
        .as_deref()
        .ok_or_else(|| invalid("Missing GLB binary data"))?;
    import(&glb.json, blob, capacity, cancelled)
}

fn import(json: &[u8], blob: &[u8], capacity: usize, cancelled: &AtomicBool) -> io::Result<Mesh> {
    let root = gltf::json::deserialize::from_slice(json).map_err(invalid)?;
    let file = gltf::Document::from_json(root).map_err(invalid)?;
    if file
        .buffers()
        .any(|b| !matches!(b.source(), gltf::buffer::Source::Bin) || b.length() > blob.len())
    {
        return Err(invalid("Expected self-contained GLB buffers"));
    }
    let scene = file
        .default_scene()
        .or_else(|| file.scenes().next())
        .ok_or_else(|| invalid("Missing GLB scene"))?;
    let mut import = Import {
        blob,
        cancelled,
        builder: MeshBuilder::with_capacity(capacity)?,
        components: vec![],
        textures: Textures::default(),
        loaded: HashMap::new(),
    };
    // glTF uses metres and Y up. Facet uses millimetres and Z up.
    let basis = DMat4::from_cols(
        DVec3::X.extend(0.),
        DVec3::Z.extend(0.),
        -DVec3::Y.extend(0.),
        DVec3::ZERO.extend(1.),
    );
    let mut stack: Vec<_> = scene.nodes().map(|n| (n, basis, String::new())).collect();
    stack.reverse();
    let mut visited = vec![false; file.nodes().len()];
    while let Some((node, parent, prefix)) = stack.pop() {
        check_cancelled(cancelled)?;
        if std::mem::replace(&mut visited[node.index()], true) {
            return Err(invalid("Repeated GLB scene node"));
        }
        let world = parent
            * DMat4::from_cols_array_2d(&node.transform().matrix().map(|col| col.map(f64::from)));
        let name = node
            .name()
            .or_else(|| node.mesh()?.name())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Node {}", node.index() + 1));
        let path = format!("{prefix}{}@{}", name.replace('/', "∕"), node.index());
        let first = stack.len();
        for child in node.children() {
            stack.push((child, world, format!("{path}/")));
        }
        stack[first..].reverse();
        import.node(node, world, name, path)?;
    }
    let mut mesh = import.builder.finish(Units::Millimeters, cancelled)?;
    for part in &mut import.components {
        part.update_bounds(&mesh);
    }
    mesh.components = import.components;
    if !import.textures.uv.is_empty() {
        import.textures.uv.resize(mesh.vertices.len(), [0.; 2]);
        mesh.textures = import.textures;
    }
    Ok(mesh)
}

struct Import<'a> {
    blob: &'a [u8],
    cancelled: &'a AtomicBool,
    builder: MeshBuilder,
    components: Vec<Component>,
    textures: Textures,
    loaded: HashMap<usize, usize>,
}

impl Import<'_> {
    fn node(&mut self, node: Node, world: DMat4, name: String, path: String) -> io::Result<()> {
        let Some(mesh) = node.mesh() else {
            return Ok(());
        };
        let start = self.builder.indices.len() as u32;
        let vertex = self.builder.vertices.len() as u32;
        let mut details = vec![];
        for primitive in mesh.primitives() {
            if !matches!(
                primitive.mode(),
                Mode::Triangles | Mode::TriangleStrip | Mode::TriangleFan
            ) {
                continue;
            }
            let material = primitive.material();
            let pbr = material.pbr_metallic_roughness();
            let info = pbr.base_color_texture();
            let texture = info
                .as_ref()
                .map(|i| self.texture(i.texture()))
                .transpose()?;
            let first = self.builder.indices.len() as u32;
            self.primitive(primitive, world, info)?;
            let end = self.builder.indices.len() as u32;
            if first == end {
                continue;
            }
            if let Some(last) = self.textures.ranges.last_mut()
                && last.texture == texture
            {
                last.indices.end = end;
            } else {
                self.textures.ranges.push(MaterialRange {
                    indices: first..end,
                    texture,
                });
            }
            if let Some(label) = material.name() {
                details.push(("Material".into(), label.into()));
            }
        }
        let end = self.builder.indices.len() as u32;
        if start != end {
            self.components.push(Component {
                name,
                path,
                details,
                indices: start..end,
                vertices: vertex..self.builder.vertices.len() as u32,
                bounds: Default::default(),
            });
        }
        Ok(())
    }

    fn texture(&mut self, texture: gltf::Texture) -> io::Result<usize> {
        if let Some(&id) = self.loaded.get(&texture.index()) {
            return Ok(id);
        }
        check_cancelled(self.cancelled)?;
        let decoded;
        let bytes = match texture.source().source() {
            gltf::image::Source::View { view, .. } => self
                .blob
                .get(view.offset()..view.offset().saturating_add(view.length()))
                .ok_or_else(|| invalid("Invalid GLB image range"))?,
            gltf::image::Source::Uri { uri, .. } => {
                let data = uri
                    .strip_prefix("data:image/")
                    .and_then(|s| s.split_once(";base64,"))
                    .ok_or_else(|| invalid("Expected an embedded GLB image"))?
                    .1;
                decoded = base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .map_err(invalid)?;
                &decoded
            }
        };
        let mut reader = image::ImageReader::new(io::Cursor::new(bytes)).with_guessed_format()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(16384);
        limits.max_image_height = Some(16384);
        reader.limits(limits);
        let pixels = reader.decode().map_err(invalid)?.into_rgba8();
        let sampler = texture.sampler();
        let id = self.textures.images.len();
        self.textures.images.push(Texture {
            pixels,
            wrap: [sampler.wrap_s(), sampler.wrap_t()],
            mag: sampler.mag_filter(),
            min: sampler.min_filter(),
        });
        self.loaded.insert(texture.index(), id);
        Ok(id)
    }

    fn primitive(
        &mut self,
        primitive: Primitive,
        world: DMat4,
        info: Option<gltf::texture::Info>,
    ) -> io::Result<()> {
        let reader = primitive.reader(|_| Some(self.blob));
        let points: Vec<_> = reader
            .read_positions()
            .ok_or_else(|| invalid("Missing GLB positions"))?
            .map(|p| world.transform_point3(DVec3::from(p.map(f64::from))) * 1000.)
            .collect();
        let normal_matrix = world.inverse().transpose();
        let normals = reader.read_normals().map(|values| {
            values
                .map(|n| {
                    normal_matrix
                        .transform_vector3(DVec3::from(n.map(f64::from)))
                        .normalize_or_zero()
                })
                .collect::<Vec<_>>()
        });
        let colors = reader
            .read_colors(0)
            .map(|values| values.into_rgb_f32().collect::<Vec<_>>());
        let factor = Vec3::from_slice(
            &primitive
                .material()
                .pbr_metallic_roughness()
                .base_color_factor(),
        );
        let uv = if let Some(info) = info {
            let transform = info.texture_transform();
            let set = transform
                .as_ref()
                .and_then(|t| t.tex_coord())
                .unwrap_or(info.tex_coord());
            let values = reader
                .read_tex_coords(set)
                .ok_or_else(|| invalid("Missing GLB texture coordinates"))?;
            let matrix = transform.map(|t| {
                Affine2::from_scale_angle_translation(
                    t.scale().into(),
                    t.rotation(),
                    t.offset().into(),
                )
            });
            Some(
                values
                    .into_f32()
                    .map(|v| matrix.map_or(v, |m| m.transform_point2(Vec2::from(v)).to_array()))
                    .collect::<Vec<_>>(),
            )
        } else {
            None
        };
        if points.iter().any(|p| !p.is_finite())
            || normals.as_ref().is_some_and(|v| v.len() != points.len())
            || colors.as_ref().is_some_and(|v| v.len() != points.len())
            || uv.as_ref().is_some_and(|v| v.len() != points.len())
        {
            return Err(invalid("Invalid GLB vertex attributes"));
        }
        let indices: Vec<_> = match reader.read_indices() {
            Some(values) => values.into_u32().collect(),
            None if primitive.indices().is_none() => (0..points.len() as u32).collect(),
            None => return Err(invalid("Invalid GLB index buffer")),
        };
        if primitive.mode() == Mode::Triangles && !indices.len().is_multiple_of(3) {
            return Err(invalid("Incomplete GLB triangle"));
        }
        let mirrored = world.determinant() < 0.;
        let mut remap = vec![u32::MAX; points.len()];
        let mode = primitive.mode();
        let step = if mode == Mode::Triangles { 3 } else { 1 };
        for (i, tri) in indices.windows(3).step_by(step).enumerate() {
            if i % 4096 == 0 {
                check_cancelled(self.cancelled)?;
            }
            let mut ids = [
                if mode == Mode::TriangleFan {
                    indices[0]
                } else {
                    tri[0]
                },
                tri[1],
                tri[2],
            ]
            .map(|id| id as usize);
            if mirrored ^ (mode == Mode::TriangleStrip && i % 2 == 1) {
                ids.swap(1, 2);
            }
            if ids.iter().any(|&id| id >= points.len()) {
                return Err(invalid("GLB index out of bounds"));
            }
            let [a, b, c] = ids.map(|id| points[id]);
            let Some(face) = (b - a).cross(c - a).try_normalize() else {
                continue;
            };
            for id in ids {
                let mut index = remap[id];
                if index == u32::MAX {
                    let normal = normals
                        .as_ref()
                        .map(|n| n[id])
                        .filter(|n| *n != DVec3::ZERO);
                    let color = colors
                        .as_ref()
                        .map_or(factor, |c| factor * Vec3::from(c[id]));
                    index = self.builder.vertex(
                        points[id],
                        pack_normal(normal.unwrap_or(face)),
                        pack_color(Some(color.to_array())),
                    )?;
                    if normal.is_some() {
                        remap[id] = index;
                    }
                    if let Some(uv) = &uv {
                        self.textures.uv.resize(index as usize, [0.; 2]);
                        self.textures.uv.push(uv[id]);
                    }
                }
                self.builder.indices.push(index)?;
            }
        }
        Ok(())
    }
}

#[test]
fn mirrored_instances_keep_winding_uvs_and_material_ranges() {
    let json = br#"{
        "asset":{"version":"2.0"}, "scenes":[{"nodes":[0]}],
        "nodes":[{"name":"Pair","children":[1,2]}, {"mesh":0},
                 {"mesh":0,"translation":[3,0,0],"scale":[-1,2,1]}],
        "meshes":[{"primitives":[
            {"attributes":{"POSITION":0,"TEXCOORD_0":1},"material":0},
            {"attributes":{"POSITION":0},"material":1}
        ]}],
        "materials":[{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}},
                     {"pbrMetallicRoughness":{"baseColorFactor":[1,0,0,1]}}],
        "textures":[{"source":0}],
        "images":[{"uri":"data:image/png;base64,IMAGE"}],
        "buffers":[{"byteLength":60}],
        "bufferViews":[{"buffer":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":24}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
                     {"bufferView":1,"componentType":5126,"count":3,"type":"VEC2"}]
    }"#;
    let mut png = io::Cursor::new(Vec::new());
    image::RgbImage::new(1, 1)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let json = std::str::from_utf8(json).unwrap().replace(
        "IMAGE",
        &base64::engine::general_purpose::STANDARD.encode(png.into_inner()),
    );
    let data = [0f32, 0., 0., 1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 1.];
    let mesh = import(
        json.as_bytes(),
        bytemuck::cast_slice(&data),
        0,
        &false.into(),
    )
    .unwrap();
    assert_eq!(mesh.info.dimensions, [3000., 0., 2000.]);
    assert_eq!(mesh.components[1].indices, 6..12);
    assert_eq!(mesh.vertices[6].normal(), -Vec3::Y);
    assert_eq!(mesh.vertices[9].color, pack_color(Some([1., 0., 0.])));
    assert_eq!(mesh.textures.images.len(), 1);
    assert_eq!(mesh.textures.ranges[2].indices, 6..9);
    assert_eq!(&mesh.textures.uv[7..10], &[[0., 1.], [1., 0.], [0., 0.]]);
}
