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
use rayon::prelude::*;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Component as PathComponent, Path, PathBuf},
    sync::atomic::AtomicBool,
};

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

pub fn read(
    path: &Path,
    capacity: usize,
    cancelled: &AtomicBool,
    dependencies: &mut HashSet<PathBuf>,
) -> io::Result<Mesh> {
    let (builder, components, textures) = {
        let bytes = fs::read(path)?;
        check_cancelled(cancelled)?;
        let glb;
        let (json, blob) = if bytes.starts_with(b"glTF") {
            glb = gltf::binary::Glb::from_slice(&bytes).map_err(invalid)?;
            (glb.json.as_ref(), glb.bin.as_deref())
        } else {
            (bytes.as_slice(), None)
        };
        let resources = Resources::new(
            path.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
            dependencies,
        );
        parse(json, blob, resources, capacity, cancelled)?
    };
    finish(builder, components, textures, cancelled)
}

struct Resources<'a> {
    directory: &'a Path,
    canonical_dir: Option<PathBuf>,
    dependencies: &'a mut HashSet<PathBuf>,
}

impl<'a> Resources<'a> {
    fn new(directory: &'a Path, dependencies: &'a mut HashSet<PathBuf>) -> Self {
        Self {
            directory,
            canonical_dir: None,
            dependencies,
        }
    }

    fn read(&mut self, uri: &str) -> io::Result<Vec<u8>> {
        if let Some(data) = uri.strip_prefix("data:") {
            let (_, encoded) = data
                .split_once(";base64,")
                .ok_or_else(|| invalid("Expected a Base64 glTF data URI"))?;
            return base64::engine::general_purpose::STANDARD
                .decode(
                    percent_encoding::percent_decode_str(encoded)
                        .decode_utf8()
                        .map_err(invalid)?
                        .as_bytes(),
                )
                .map_err(invalid);
        }
        let name = percent_encoding::percent_decode_str(uri)
            .decode_utf8()
            .map_err(invalid)?;
        let mut relative = PathBuf::new();
        for part in Path::new(name.as_ref()).components() {
            match part {
                PathComponent::Normal(value) => relative.push(value),
                PathComponent::CurDir => (),
                PathComponent::ParentDir if relative.pop() => (),
                _ => return Err(invalid("glTF resource outside the model folder")),
            }
        }
        if relative.as_os_str().is_empty() || name.contains([':', '\\']) {
            return Err(invalid("Expected a local relative glTF resource"));
        }
        if self.canonical_dir.is_none() {
            self.canonical_dir = Some(self.directory.canonicalize()?);
        }
        let path = self.canonical_dir.as_ref().unwrap().join(relative);
        // Reject links in every component at open time, including on an atomic replacement.
        let mut file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
            .open(&path)
            .inspect_err(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    self.dependencies.insert(path.clone());
                }
            })
            .map_err(|error| {
                io::Error::new(error.kind(), format!("Cannot open {name}: {error}"))
            })?;
        if !file.metadata()?.is_file() {
            return Err(invalid("Expected a regular glTF resource file"));
        }
        self.dependencies.insert(path);
        let mut bytes = vec![];
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}

#[cfg(test)]
fn import(
    json: &[u8],
    blob: Option<&[u8]>,
    resources: Resources,
    capacity: usize,
    cancelled: &AtomicBool,
) -> io::Result<Mesh> {
    let (builder, components, textures) = parse(json, blob, resources, capacity, cancelled)?;
    finish(builder, components, textures, cancelled)
}

fn finish(
    builder: MeshBuilder,
    mut components: Vec<Component>,
    mut textures: Textures,
    cancelled: &AtomicBool,
) -> io::Result<Mesh> {
    let mut mesh = builder.finish(Units::Millimeters, cancelled)?;
    for part in &mut components {
        part.update_bounds(&mesh);
    }
    mesh.components = components;
    if !textures.uv.is_empty() {
        textures.uv.resize(mesh.vertices.len(), [0.; 2]);
        mesh.textures = textures;
    }
    Ok(mesh)
}

fn parse(
    json: &[u8],
    blob: Option<&[u8]>,
    mut resources: Resources,
    capacity: usize,
    cancelled: &AtomicBool,
) -> io::Result<(MeshBuilder, Vec<Component>, Textures)> {
    let root = gltf::json::deserialize::from_slice(json).map_err(invalid)?;
    let file = gltf::Document::from_json(root).map_err(invalid)?;
    let mut buffers = Vec::with_capacity(file.buffers().len());
    for buffer in file.buffers() {
        check_cancelled(cancelled)?;
        let bytes = match buffer.source() {
            gltf::buffer::Source::Bin => {
                Cow::Borrowed(blob.ok_or_else(|| invalid("Missing GLB binary data"))?)
            }
            gltf::buffer::Source::Uri(uri) => Cow::Owned(resources.read(uri)?),
        };
        if bytes.len() < buffer.length() {
            return Err(invalid(format!("Truncated glTF buffer {}", buffer.index())));
        }
        buffers.push(bytes);
    }
    let scene = file
        .default_scene()
        .or_else(|| file.scenes().next())
        .ok_or_else(|| invalid("Missing glTF scene"))?;

    let mut texture_ids = vec![None; file.textures().len()];
    let mut textures = Textures::default();
    if file.textures().len() > 0 {
        type TextureKey = (usize, u32, u32, Option<u32>, Option<u32>);
        let mut sampler_ids: HashMap<TextureKey, usize> = HashMap::new();
        let mut texture_specs = Vec::new();
        let mut image_uses = vec![0usize; file.images().len()];
        let mut raw_images: Vec<(usize, Cow<'_, [u8]>)> = Vec::new();
        let mut seen_nodes = vec![false; file.nodes().len()];
        let mut walk: Vec<_> = scene.nodes().collect();
        walk.reverse();
        while let Some(node) = walk.pop() {
            check_cancelled(cancelled)?;
            if std::mem::replace(&mut seen_nodes[node.index()], true) {
                return Err(invalid("Repeated glTF scene node"));
            }
            let first = walk.len();
            walk.extend(node.children());
            walk[first..].reverse();
            let Some(mesh) = node.mesh() else {
                continue;
            };
            for primitive in mesh.primitives() {
                if !matches!(
                    primitive.mode(),
                    Mode::Triangles | Mode::TriangleStrip | Mode::TriangleFan
                ) {
                    continue;
                }
                let Some(info) = primitive
                    .material()
                    .pbr_metallic_roughness()
                    .base_color_texture()
                else {
                    continue;
                };
                let texture = info.texture();
                if texture_ids[texture.index()].is_some() {
                    continue;
                }
                let source = texture.source();
                let source_index = source.index();
                let sampler = texture.sampler();
                let wrap = [sampler.wrap_s(), sampler.wrap_t()];
                let mag = sampler.mag_filter();
                let min = sampler.min_filter();
                let key = (
                    source_index,
                    wrap[0].as_gl_enum(),
                    wrap[1].as_gl_enum(),
                    mag.map(|f| f.as_gl_enum()),
                    min.map(|f| f.as_gl_enum()),
                );
                let id = if let Some(&id) = sampler_ids.get(&key) {
                    id
                } else {
                    if image_uses[source_index] == 0 {
                        let bytes = match source.source() {
                            gltf::image::Source::View { view, .. } => Cow::Borrowed(
                                buffers[view.buffer().index()]
                                    .get(view.offset()..view.offset().saturating_add(view.length()))
                                    .ok_or_else(|| invalid("Invalid glTF image range"))?,
                            ),
                            gltf::image::Source::Uri { uri, .. } => {
                                Cow::Owned(resources.read(uri)?)
                            }
                        };
                        raw_images.push((source_index, bytes));
                    }
                    image_uses[source_index] += 1;
                    let id = texture_specs.len();
                    texture_specs.push((source_index, wrap, mag, min));
                    sampler_ids.insert(key, id);
                    id
                };
                texture_ids[texture.index()] = Some(id);
            }
        }
        let mut decoded: HashMap<usize, image::RgbaImage> = raw_images
            .into_par_iter()
            .map(|(index, bytes)| {
                check_cancelled(cancelled)?;
                let mut reader = image::ImageReader::new(io::Cursor::new(bytes.as_ref()))
                    .with_guessed_format()?;
                let mut limits = image::Limits::default();
                limits.max_image_width = Some(16384);
                limits.max_image_height = Some(16384);
                reader.limits(limits);
                let pixels = reader.decode().map_err(invalid)?.into_rgba8();
                Ok((index, pixels))
            })
            .collect::<io::Result<HashMap<_, _>>>()?;
        textures.images.reserve(texture_specs.len());
        for (source_index, wrap, mag, min) in texture_specs {
            let remaining = &mut image_uses[source_index];
            *remaining -= 1;
            let pixels = if *remaining == 0 {
                decoded.remove(&source_index).unwrap()
            } else {
                decoded[&source_index].clone()
            };
            textures.images.push(Texture {
                pixels,
                wrap,
                mag,
                min,
            });
        }
    }
    drop(resources);

    let mut import = Import {
        buffers,
        cancelled,
        builder: MeshBuilder::with_capacity(capacity)?,
        components: vec![],
        textures,
        texture_ids,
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
            return Err(invalid("Repeated glTF scene node"));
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
    Ok((import.builder, import.components, import.textures))
}

struct Import<'a> {
    buffers: Vec<Cow<'a, [u8]>>,
    cancelled: &'a AtomicBool,
    builder: MeshBuilder,
    components: Vec<Component>,
    textures: Textures,
    texture_ids: Vec<Option<usize>>,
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
                .map(|i| self.texture_ids[i.texture().index()].expect("preloaded texture"));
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

    fn primitive(
        &mut self,
        primitive: Primitive,
        world: DMat4,
        info: Option<gltf::texture::Info>,
    ) -> io::Result<()> {
        let reader = primitive.reader(|buffer| Some(&self.buffers[buffer.index()]));
        let points: Vec<_> = reader
            .read_positions()
            .ok_or_else(|| invalid("Missing glTF positions"))?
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
                .ok_or_else(|| invalid("Missing glTF texture coordinates"))?;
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
            return Err(invalid("Invalid glTF vertex attributes"));
        }
        let indices: Vec<_> = match reader.read_indices() {
            Some(values) => values.into_u32().collect(),
            None if primitive.indices().is_none() => (0..points.len() as u32).collect(),
            None => return Err(invalid("Invalid glTF index buffer")),
        };
        if primitive.mode() == Mode::Triangles && !indices.len().is_multiple_of(3) {
            return Err(invalid("Incomplete glTF triangle"));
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
                return Err(invalid("glTF index out of bounds"));
            }
            let [a, b, c] = ids.map(|id| points[id]);
            let cross = (b - a).cross(c - a);
            let len_sq = cross.length_squared();
            if !(len_sq > 0.0 && len_sq.is_finite()) {
                continue;
            }
            let mut face = None;
            for id in ids {
                let mut index = remap[id];
                if index == u32::MAX {
                    let normal = normals
                        .as_ref()
                        .map(|n| n[id])
                        .filter(|n| *n != DVec3::ZERO);
                    let packed_normal = match normal {
                        Some(n) => pack_normal(n),
                        None => {
                            *face.get_or_insert_with(|| pack_normal(cross * len_sq.sqrt().recip()))
                        }
                    };
                    let color = colors
                        .as_ref()
                        .map_or(factor, |c| factor * Vec3::from(c[id]));
                    index = self.builder.vertex(
                        points[id],
                        packed_normal,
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
        Some(bytemuck::cast_slice(&data)),
        Resources::new(Path::new("."), &mut HashSet::new()),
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

#[test]
fn resources_stay_inside_the_model_folder_and_track_missing_files() -> io::Result<()> {
    let dir = std::env::temp_dir().join(format!("facet-gltf-{}", std::process::id()));
    fs::create_dir(&dir)?;
    fs::create_dir(dir.join("data"))?;
    fs::write(dir.join("data/a b.bin"), b"abc")?;
    std::os::unix::fs::symlink(dir.join("data"), dir.join("link"))?;
    let mut dependencies = HashSet::new();
    let mut resources = Resources::new(&dir, &mut dependencies);
    assert_eq!(resources.read("./data/a%20b.bin")?, b"abc");
    assert_eq!(
        resources.read("data:application/octet-stream;base64,YWJj")?,
        b"abc"
    );
    for uri in [
        "link/a%20b.bin",
        "%2e%2e/file",
        "/file",
        "https://example.org/file",
    ] {
        assert!(resources.read(uri).is_err());
    }
    assert_eq!(
        resources.read("missing.bin").unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    let canonical = dir.canonicalize()?;
    fs::remove_dir_all(dir)?;
    assert_eq!(
        dependencies,
        HashSet::from([
            canonical.join("data/a b.bin"),
            canonical.join("missing.bin")
        ])
    );
    Ok(())
}
