use crate::{
    components::Component,
    mesh::{
        MaterialRange, Mesh, MeshBuilder, Texture, Textures, Units, check_cancelled, pack_color,
        pack_normal,
    },
};
use foldhash::HashMap;
use glam::DVec3;
use gltf::texture::{MagFilter, MinFilter, WrappingMode};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read},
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
    let file = File::open(path)?;
    check_cancelled(cancelled)?;
    let resources = Resources {
        directory: path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
        canonical_dir: None,
        dependencies,
    };
    let reader = BufReader::with_capacity(64 * 1024, file);
    import(reader, resources, capacity, cancelled)
}

struct Resources<'a> {
    directory: &'a Path,
    canonical_dir: Option<PathBuf>,
    dependencies: &'a mut HashSet<PathBuf>,
}

impl Resources<'_> {
    fn normalize(name: &str) -> io::Result<PathBuf> {
        let normalized = name.replace('\\', "/");
        let mut relative = PathBuf::new();
        for part in Path::new(&normalized).components() {
            match part {
                PathComponent::Normal(value) => relative.push(value),
                PathComponent::CurDir => (),
                PathComponent::ParentDir if relative.pop() => (),
                _ => return Err(invalid("OBJ resource outside the model folder")),
            }
        }
        if relative.as_os_str().is_empty() || normalized.contains(':') {
            return Err(invalid("Expected a local relative OBJ resource"));
        }
        Ok(relative)
    }

    fn read(&mut self, name: &str) -> io::Result<Vec<u8>> {
        let relative = Self::normalize(name)?;
        let base = match &self.canonical_dir {
            Some(dir) => dir,
            None => self.canonical_dir.insert(self.directory.canonicalize()?),
        };
        let path = base.join(relative);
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
            return Err(invalid("Expected a regular OBJ resource file"));
        }
        self.dependencies.insert(path);
        let mut bytes = vec![];
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}

const MAX_TEXTURE_PIXELS: u64 = 64 * 1024 * 1024;

#[derive(Default)]
struct Material {
    diffuse: Option<[f32; 3]>,
    map_kd: Option<String>,
    mtl_dir: String,
}

struct Import<'a> {
    resources: Resources<'a>,
    cancelled: &'a AtomicBool,
    builder: MeshBuilder,
    positions: Vec<DVec3>,
    vertex_colors: Option<Vec<Option<[f32; 3]>>>,
    normals: Vec<DVec3>,
    texcoords: Vec<[f32; 2]>,
    materials: HashMap<String, Material>,
    loaded_textures: HashMap<PathBuf, Option<usize>>,
    decoded_pixels: u64,
    textures: Textures,
    components: Vec<Component>,
    has_named_group: bool,
    object_name: Option<String>,
    group_name: Option<String>,
    part_indices_start: u32,
    part_vertices_start: u32,
    part_details: Vec<(String, String)>,
    current_material: Option<String>,
    current_diffuse: Option<[f32; 3]>,
    current_texture: Option<usize>,
    remap: HashMap<(usize, Option<usize>, usize), u32>,
    corners: Vec<(usize, Option<usize>, Option<usize>)>,
    poly_points: Vec<DVec3>,
}

fn import(
    mut reader: impl BufRead,
    resources: Resources,
    capacity: usize,
    cancelled: &AtomicBool,
) -> io::Result<Mesh> {
    let mut state = Import {
        resources,
        cancelled,
        builder: MeshBuilder::with_capacity(capacity)?,
        positions: Vec::new(),
        vertex_colors: None,
        normals: Vec::new(),
        texcoords: Vec::new(),
        materials: HashMap::default(),
        loaded_textures: HashMap::default(),
        decoded_pixels: 0,
        textures: Textures::default(),
        components: Vec::new(),
        has_named_group: false,
        object_name: None,
        group_name: None,
        part_indices_start: 0,
        part_vertices_start: 0,
        part_details: Vec::new(),
        current_material: None,
        current_diffuse: None,
        current_texture: None,
        remap: HashMap::default(),
        corners: Vec::new(),
        poly_points: Vec::new(),
    };

    let mut buf = Vec::new();
    let mut line_idx: usize = 0;
    loop {
        if line_idx % 4096 == 0 {
            check_cancelled(cancelled)?;
        }
        buf.clear();
        if reader.read_until(b'\n', &mut buf)? == 0 {
            break;
        }
        let decoded = String::from_utf8_lossy(&buf);
        let raw = if line_idx == 0 {
            decoded.trim_start_matches('\u{feff}')
        } else {
            decoded.as_ref()
        };
        line_idx += 1;
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let (keyword, rest) = split_keyword(line);
        match keyword {
            "v" => state.parse_vertex(rest)?,
            "vn" => state.parse_normal(rest)?,
            "vt" => state.parse_texcoord(rest)?,
            "f" => state.parse_face(rest)?,
            "o" => {
                state.finish_component();
                let name = non_empty(rest);
                if name.is_some() {
                    state.has_named_group = true;
                }
                state.object_name = name;
                state.group_name = None;
            }
            "g" => {
                state.finish_component();
                let name = non_empty(rest);
                if name.is_some() {
                    state.has_named_group = true;
                }
                state.group_name = name;
            }
            "mtllib" => state.load_mtllib(rest)?,
            "usemtl" => state.use_material(rest)?,
            _ => (),
        }
    }

    state.finish_component();
    drop(buf);
    drop(reader);
    let (builder, mut textures, mut components, has_named_group) = {
        let state = state;
        (
            state.builder,
            state.textures,
            state.components,
            state.has_named_group,
        )
    };
    let mut mesh = builder.finish(Units::Unspecified, cancelled)?;
    if has_named_group || components.len() > 1 {
        for part in &mut components {
            part.update_bounds(&mesh);
        }
        mesh.components = components;
    }
    if textures.ranges.iter().any(|r| r.texture.is_some()) {
        textures.uv.resize(mesh.vertices.len(), [0.; 2]);
        mesh.textures = textures;
    }
    Ok(mesh)
}

impl Import<'_> {
    fn parse_vertex(&mut self, rest: &str) -> io::Result<()> {
        let mut tokens = rest.split_whitespace();
        let x = parse_f64(tokens.next())?;
        let y = parse_f64(tokens.next())?;
        let z = parse_f64(tokens.next())?;
        let point = DVec3::new(x, y, z);
        if !point.is_finite() {
            return Err(invalid("Non-finite OBJ vertex position"));
        }
        let color = match (tokens.next(), tokens.next(), tokens.next()) {
            (Some(r), Some(g), Some(b)) => {
                let rgb = [parse_f32(Some(r))?, parse_f32(Some(g))?, parse_f32(Some(b))?];
                if rgb.iter().any(|c| !c.is_finite()) {
                    return Err(invalid("Non-finite OBJ vertex color"));
                }
                Some(rgb.map(rune::color::extended_srgb_decode))
            }
            _ => None,
        };
        if let Some(rgb) = color {
            let colors = self
                .vertex_colors
                .get_or_insert_with(|| vec![None; self.positions.len()]);
            colors.push(Some(rgb));
        } else if let Some(colors) = &mut self.vertex_colors {
            colors.push(None);
        }
        self.positions.push(point);
        Ok(())
    }

    fn parse_normal(&mut self, rest: &str) -> io::Result<()> {
        let mut tokens = rest.split_whitespace();
        let n = DVec3::new(
            parse_f64(tokens.next())?,
            parse_f64(tokens.next())?,
            parse_f64(tokens.next())?,
        );
        if !n.is_finite() {
            return Err(invalid("Non-finite OBJ vertex normal"));
        }
        self.normals.push(n.normalize_or_zero());
        Ok(())
    }

    fn parse_texcoord(&mut self, rest: &str) -> io::Result<()> {
        let mut tokens = rest.split_whitespace();
        let u = parse_f32(tokens.next())?;
        let v = match tokens.next() {
            Some(tok) => parse_f32(Some(tok))?,
            None => 0.0,
        };
        if !u.is_finite() || !v.is_finite() {
            return Err(invalid("Non-finite OBJ texture coordinate"));
        }
        // OBJ V=0 is bottom; Metal/glTF V=0 is top.
        self.texcoords.push([u, 1.0 - v]);
        Ok(())
    }

    fn parse_face(&mut self, rest: &str) -> io::Result<()> {
        self.corners.clear();
        for token in rest.split_whitespace() {
            let corner = self.parse_corner(token)?;
            self.corners.push(corner);
        }
        if self.corners.len() < 3 {
            return Ok(());
        }
        let range_start = self.builder.indices.len() as u32;
        if self.corners.len() == 3 {
            let tri = [self.corners[0], self.corners[1], self.corners[2]];
            self.emit_triangle(tri)?;
        } else {
            self.poly_points.clear();
            self.poly_points
                .extend(self.corners.iter().map(|&(v, _, _)| self.positions[v]));
            let corners = std::mem::take(&mut self.corners);
            let poly_points = std::mem::take(&mut self.poly_points);
            let result = crate::mesh::triangulate_polygon_with(&poly_points, |[a_i, b_i, c_i]| {
                self.emit_triangle([corners[a_i], corners[b_i], corners[c_i]])
            });
            self.corners = corners;
            self.poly_points = poly_points;
            result?;
        }
        let range_end = self.builder.indices.len() as u32;
        if range_start != range_end {
            if let Some(last) = self.textures.ranges.last_mut()
                && last.texture == self.current_texture
            {
                last.indices.end = range_end;
            } else {
                self.textures.ranges.push(MaterialRange {
                    indices: range_start..range_end,
                    texture: self.current_texture,
                });
            }
            if let Some(mat) = &self.current_material
                && !self
                    .part_details
                    .iter()
                    .any(|(k, v)| k == "Material" && v == mat)
            {
                self.part_details.push(("Material".into(), mat.clone()));
            }
        }
        Ok(())
    }

    fn emit_triangle(&mut self, tri: [(usize, Option<usize>, Option<usize>); 3]) -> io::Result<()> {
        let [a, b, c] = tri.map(|(v, _, _)| self.positions[v]);
        let Some(face_normal) = (b - a).cross(c - a).try_normalize() else {
            return Ok(());
        };
        for (v, vt, vn) in tri {
            let normal = vn.map(|idx| self.normals[idx]).filter(|n| *n != DVec3::ZERO);
            let index = if let (Some(vn_idx), Some(_)) = (vn, normal)
                && let Some(&existing) = self.remap.get(&(v, vt, vn_idx))
            {
                existing
            } else {
                let vertex_color = self.vertex_colors.as_ref().and_then(|c| c[v]);
                let material_color = match (self.current_diffuse, self.current_texture.is_some()) {
                    (Some(kd), _) => Some(kd),
                    (None, true) => Some([1.0, 1.0, 1.0]),
                    (None, false) => None,
                };
                let color = match (vertex_color, material_color) {
                    (Some(vc), Some(mc)) => Some([vc[0] * mc[0], vc[1] * mc[1], vc[2] * mc[2]]),
                    (Some(vc), None) => Some(vc),
                    (None, mc) => mc,
                };
                let id = self.builder.vertex(
                    self.positions[v],
                    pack_normal(normal.unwrap_or(face_normal)),
                    pack_color(color),
                )?;
                if let (Some(vn_idx), Some(_)) = (vn, normal) {
                    self.remap.insert((v, vt, vn_idx), id);
                }
                if self.current_texture.is_some() {
                    self.textures.uv.resize(id as usize, [0.; 2]);
                    self.textures
                        .uv
                        .push(vt.map_or([0.; 2], |idx| self.texcoords[idx]));
                }
                id
            };
            self.builder.indices.push(index)?;
        }
        Ok(())
    }

    fn parse_corner(&self, token: &str) -> io::Result<(usize, Option<usize>, Option<usize>)> {
        let mut parts = token.split('/');
        let v_str = parts
            .next()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("Missing OBJ vertex index"))?;
        let vt_str = parts.next();
        let vn_str = parts.next();
        if parts.next().is_some() {
            return Err(invalid("Invalid OBJ face vertex specification"));
        }
        let v = resolve_index(v_str, self.positions.len())?;
        let vt = match vt_str {
            Some(s) if !s.is_empty() => Some(resolve_index(s, self.texcoords.len())?),
            _ => None,
        };
        let vn = match vn_str {
            Some(s) if !s.is_empty() => Some(resolve_index(s, self.normals.len())?),
            _ => None,
        };
        Ok((v, vt, vn))
    }

    fn finish_component(&mut self) {
        let end_indices = self.builder.indices.len() as u32;
        let end_vertices = self.builder.vertices.len() as u32;
        self.remap.clear();
        if self.part_indices_start == end_indices {
            self.part_details.clear();
            return;
        }
        let idx = self.components.len();
        let (name, path) = match (&self.object_name, &self.group_name) {
            (Some(obj), Some(grp)) if obj != grp => (
                grp.clone(),
                format!("{}/{}@{}", obj.replace('/', "∕"), grp.replace('/', "∕"), idx),
            ),
            (Some(obj), _) => (obj.clone(), format!("{}@{}", obj.replace('/', "∕"), idx)),
            (None, Some(grp)) => (grp.clone(), format!("{}@{}", grp.replace('/', "∕"), idx)),
            (None, None) => {
                let fallback = format!("Group {}", idx + 1);
                (fallback.clone(), format!("{fallback}@{idx}"))
            }
        };
        self.components.push(Component {
            name,
            path,
            details: std::mem::take(&mut self.part_details),
            indices: self.part_indices_start..end_indices,
            vertices: self.part_vertices_start..end_vertices,
            bounds: Default::default(),
        });
        self.part_indices_start = end_indices;
        self.part_vertices_start = end_vertices;
    }

    fn load_mtllib(&mut self, rest: &str) -> io::Result<()> {
        let trimmed = rest.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let names: Vec<&str> = if let Some(unquoted) = strip_quotes(trimmed) {
            vec![unquoted]
        } else if trimmed
            .to_ascii_lowercase()
            .matches(".mtl")
            .count()
            > 1
        {
            trimmed.split_whitespace().collect()
        } else {
            vec![trimmed]
        };

        for name in names {
            check_cancelled(self.cancelled)?;
            let bytes = match self.resources.read(name) {
                Ok(bytes) => bytes,
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                    ) =>
                {
                    continue;
                }
                Err(err) => return Err(err),
            };
            let normalized = name.replace('\\', "/");
            let mtl_dir = normalized
                .rsplit_once('/')
                .map(|(dir, _)| dir.to_owned())
                .unwrap_or_default();
            let text = String::from_utf8_lossy(&bytes);
            parse_mtl(&text, &mtl_dir, &mut self.materials)?;
        }
        Ok(())
    }

    fn use_material(&mut self, rest: &str) -> io::Result<()> {
        let name = non_empty(rest);
        if self.current_material == name {
            return Ok(());
        }
        self.remap.clear();
        self.current_material = name.clone();
        let Some(name) = name else {
            self.current_diffuse = None;
            self.current_texture = None;
            return Ok(());
        };
        let Some(mat) = self.materials.get(&name) else {
            self.current_diffuse = None;
            self.current_texture = None;
            return Ok(());
        };
        self.current_diffuse = mat.diffuse;
        let map_kd = mat.map_kd.clone();
        let mtl_dir = mat.mtl_dir.clone();
        self.current_texture = match map_kd {
            Some(path) => self.load_texture(&mtl_dir, &path)?,
            None => None,
        };
        Ok(())
    }

    fn load_texture(&mut self, mtl_dir: &str, map_path: &str) -> io::Result<Option<usize>> {
        let relative = if mtl_dir.is_empty() {
            map_path.to_owned()
        } else {
            format!("{mtl_dir}/{map_path}")
        };
        let key = Resources::normalize(&relative)?;
        if let Some(&cached) = self.loaded_textures.get(&key) {
            return Ok(cached);
        }
        check_cancelled(self.cancelled)?;
        let (cache_key, bytes) = match self.resources.read(&relative) {
            Ok(bytes) => (key, bytes),
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                ) && !mtl_dir.is_empty() =>
            {
                let fallback_key = Resources::normalize(map_path)?;
                if let Some(&cached) = self.loaded_textures.get(&fallback_key) {
                    self.loaded_textures.insert(key, cached);
                    return Ok(cached);
                }
                match self.resources.read(map_path) {
                    Ok(bytes) => (fallback_key, bytes),
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                        ) =>
                    {
                        self.loaded_textures.insert(key, None);
                        self.loaded_textures.insert(fallback_key, None);
                        return Ok(None);
                    }
                    Err(e) => return Err(e),
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                ) =>
            {
                self.loaded_textures.insert(key, None);
                return Ok(None);
            }
            Err(err) => return Err(err),
        };
        let mut reader = image::ImageReader::new(io::Cursor::new(&bytes)).with_guessed_format()?;
        let format = reader.format();
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(16384);
        limits.max_image_height = Some(16384);
        reader.limits(limits.clone());
        let (width, height) = reader.into_dimensions().map_err(invalid)?;
        let pixel_count = u64::from(width) * u64::from(height);
        if self.decoded_pixels.saturating_add(pixel_count) > MAX_TEXTURE_PIXELS {
            return Err(invalid("OBJ textures exceed maximum decoded pixel budget"));
        }
        let format = format.ok_or_else(|| invalid("Unsupported OBJ texture format"))?;
        let mut reader = image::ImageReader::with_format(io::Cursor::new(&bytes), format);
        reader.limits(limits);
        let pixels = reader.decode().map_err(invalid)?.into_rgba8();
        self.decoded_pixels += pixel_count;
        let id = self.textures.images.len();
        self.textures.images.push(Texture {
            pixels,
            wrap: [WrappingMode::Repeat, WrappingMode::Repeat],
            mag: Some(MagFilter::Linear),
            min: Some(MinFilter::Linear),
        });
        self.loaded_textures.insert(cache_key, Some(id));
        Ok(Some(id))
    }
}

fn parse_mtl(
    text: &str,
    mtl_dir: &str,
    materials: &mut HashMap<String, Material>,
) -> io::Result<()> {
    let mut current: Option<String> = None;
    for raw in text.trim_start_matches('\u{feff}').lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let (keyword, rest) = split_keyword(line);
        match keyword {
            "newmtl" => {
                current = non_empty(rest);
                if let Some(name) = &current {
                    materials.entry(name.clone()).or_insert_with(|| Material {
                        mtl_dir: mtl_dir.to_owned(),
                        ..Default::default()
                    });
                }
            }
            "Kd" => {
                if let Some(name) = &current
                    && let Some(mat) = materials.get_mut(name)
                {
                    let mut tokens = rest.split_whitespace();
                    let rgb = [
                        parse_f32(tokens.next())?,
                        parse_f32(tokens.next())?,
                        parse_f32(tokens.next())?,
                    ];
                    if rgb.iter().any(|c| !c.is_finite()) {
                        return Err(invalid("Non-finite MTL Kd color"));
                    }
                    mat.diffuse = Some(rgb.map(rune::color::extended_srgb_decode));
                }
            }
            "map_Kd" => {
                if let Some(name) = &current
                    && let Some(mat) = materials.get_mut(name)
                    && let Some(path) = parse_map_path(rest)
                {
                    mat.map_kd = Some(path);
                }
            }
            _ => (),
        }
    }
    Ok(())
}

fn parse_map_path(rest: &str) -> Option<String> {
    let mut s = rest.trim();
    while s.starts_with('-') {
        let (flag, after) = split_keyword(s);
        let max_args = match flag {
            "-o" | "-s" | "-t" => 3,
            "-mm" => 2,
            _ => 1,
        };
        let numeric_only = matches!(flag, "-o" | "-s" | "-t");
        s = after.trim_start();
        for arg_idx in 0..max_args {
            let (tok, next) = split_keyword(s);
            if tok.is_empty() {
                break;
            }
            if numeric_only && arg_idx > 0 && tok.parse::<f64>().is_err() {
                break;
            }
            s = next.trim_start();
        }
    }
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(strip_quotes(trimmed).unwrap_or(trimmed).to_owned())
}

fn split_keyword(line: &str) -> (&str, &str) {
    match line.find(char::is_whitespace) {
        Some(idx) => (&line[..idx], &line[idx..]),
        None => (line, ""),
    }
}

fn non_empty(rest: &str) -> Option<String> {
    let trimmed = rest.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn strip_quotes(s: &str) -> Option<&str> {
    s.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
}

fn parse_f64(token: Option<&str>) -> io::Result<f64> {
    token
        .ok_or_else(|| invalid("Missing OBJ numeric value"))?
        .parse::<f64>()
        .map_err(|_| invalid("Invalid OBJ numeric value"))
}

fn parse_f32(token: Option<&str>) -> io::Result<f32> {
    token
        .ok_or_else(|| invalid("Missing OBJ numeric value"))?
        .parse::<f32>()
        .map_err(|_| invalid("Invalid OBJ numeric value"))
}

fn resolve_index(token: &str, len: usize) -> io::Result<usize> {
    let raw: isize = token
        .parse()
        .map_err(|_| invalid("Invalid OBJ face index"))?;
    if raw > 0 {
        let idx = (raw - 1) as usize;
        if idx < len {
            return Ok(idx);
        }
    } else if raw < 0
        && let Some(idx) = len.checked_add_signed(raw)
    {
        return Ok(idx);
    }
    Err(invalid("OBJ index out of bounds"))
}

#[test]
fn parses_groups_negative_indices_polygons_and_mtl_textures() -> io::Result<()> {
    let dir = std::env::temp_dir().join(format!("facet-obj-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;

    let mut png = io::Cursor::new(Vec::new());
    image::RgbImage::new(2, 2)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    fs::write(dir.join("albedo map.png"), png.into_inner())?;
    fs::write(
        dir.join("scene.mtl"),
        "newmtl Textured\nmap_Kd -s 1 1 -o 0 0 albedo map.png\nnewmtl Red\nKd 1.0 0.0 0.0\n",
    )?;
    let obj_path = dir.join("scene.obj");
    fs::write(
        &obj_path,
        concat!(
            "mtllib scene.mtl\n",
            "v 0 0 0\n",
            "v 1 0 0\n",
            "v 1 1 0\n",
            "v 0 1 0\n",
            "vt 0 0\n",
            "vt 1 0\n",
            "vt 1 1\n",
            "vt 0 0.25\n",
            "o Quad\n",
            "usemtl Textured\n",
            "f -4/-4 -3/-3 -2/-2 -1/-1\n",
            "v 0 0 1 0 1 0\n",
            "v 1 0 1 0 1 0\n",
            "v 0 1 1 0 1 0\n",
            "g Tri\n",
            "usemtl Red\n",
            "f 5 6 7\n",
        ),
    )?;

    let mut dependencies = HashSet::new();
    let mesh = read(&obj_path, 0, &false.into(), &mut dependencies)?;
    let canonical = dir.canonicalize()?;
    fs::remove_dir_all(&dir)?;

    assert_eq!(mesh.info.triangles, 3);
    assert_eq!(mesh.components.len(), 2);
    assert_eq!(mesh.components[0].name, "Quad");
    assert_eq!(mesh.components[0].indices, 0..6);
    assert_eq!(mesh.components[1].name, "Tri");
    assert_eq!(mesh.components[1].indices, 6..9);
    assert_eq!(mesh.textures.images.len(), 1);
    assert_eq!(mesh.textures.uv.len(), mesh.vertices.len());
    assert_eq!(mesh.textures.ranges.len(), 2);
    assert_eq!(mesh.textures.ranges[0].indices, 0..6);
    assert_eq!(mesh.textures.ranges[0].texture, Some(0));
    assert_eq!(mesh.textures.ranges[1].indices, 6..9);
    assert_eq!(mesh.textures.ranges[1].texture, None);
    // V is flipped: 1.0 - 0.25 = 0.75
    assert_eq!(mesh.textures.uv[5], [0.0, 0.75]);
    assert_eq!(
        dependencies,
        HashSet::from([canonical.join("scene.mtl"), canonical.join("albedo map.png")])
    );
    Ok(())
}

#[test]
fn resources_stay_inside_model_folder_and_track_missing_files() -> io::Result<()> {
    let dir = std::env::temp_dir().join(format!("facet-obj-res-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("tex"))?;
    fs::write(dir.join("tex/a b.png"), b"png")?;
    std::os::unix::fs::symlink(dir.join("tex"), dir.join("link"))?;

    let mut dependencies = HashSet::new();
    let mut resources = Resources {
        directory: &dir,
        canonical_dir: None,
        dependencies: &mut dependencies,
    };
    assert_eq!(resources.read(r"tex\a b.png")?, b"png");
    for bad in ["link/a b.png", "../outside.mtl", "/etc/passwd", "C:/a.mtl"] {
        assert!(resources.read(bad).is_err());
    }
    assert_eq!(
        resources.read("missing.mtl").unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    let canonical = dir.canonicalize()?;
    fs::remove_dir_all(&dir)?;
    assert_eq!(
        dependencies,
        HashSet::from([canonical.join("tex/a b.png"), canonical.join("missing.mtl")])
    );
    Ok(())
}
