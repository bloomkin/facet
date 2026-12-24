use crate::{
    components::Component,
    mesh::{Mesh, MeshBuilder, Units, check_cancelled, pack_color, pack_normal},
};
use flate2::read::DeflateDecoder;
use foldhash::HashMap;
use glam::{DMat4, DVec3, DVec4};
use std::{
    fs,
    io::{self, Read},
    path::Path,
    sync::atomic::AtomicBool,
};

const MAX_DECOMPRESSED_BYTES: usize = 256 * 1024 * 1024;
const MAX_COMPONENT_DEPTH: usize = 64;
const MAX_INSTANCES: usize = 100_000;
const MAX_TRIANGLES: usize = 20_000_000;
const DEFAULT_MODEL_PATH: &str = "3d/3dmodel.model";
const NONE_INDEX: u32 = u32::MAX;

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

pub fn read(path: &Path, capacity: usize, cancelled: &AtomicBool) -> io::Result<Mesh> {
    let bytes = fs::read(path)?;
    check_cancelled(cancelled)?;
    read_bytes(&bytes, capacity, cancelled)
}

fn read_bytes(bytes: &[u8], capacity: usize, cancelled: &AtomicBool) -> io::Result<Mesh> {
    let mut archive = ZipArchive::parse(bytes)?;
    let root_path = find_root_model(&mut archive, cancelled)?;
    let mut loader = ModelLoader {
        archive,
        models: HashMap::default(),
    };
    loader.load(&root_path, cancelled)?;

    let (scale, properties, build_items) = {
        let root = &loader.models[&root_path];
        (root.scale, root.properties.clone(), root.build.clone())
    };
    let root_transform = DMat4::from_scale(DVec3::splat(scale));

    let mut emitter = SceneEmitter {
        loader,
        builder: MeshBuilder::with_capacity(capacity)?,
        components: Vec::new(),
        cancelled,
        any_named: false,
        instances: 0,
        triangles: 0,
        visiting: Vec::new(),
        transformed: Vec::new(),
    };

    for item in &build_items {
        check_cancelled(cancelled)?;
        let item_path = match &item.path {
            Some(ext) => {
                emitter.loader.load(ext, cancelled)?;
                ext.as_str()
            }
            None => root_path.as_str(),
        };
        let transform = root_transform * item.transform;
        emitter.emit_object(
            item_path,
            item.object_id,
            transform,
            "",
            item.part_number.as_deref(),
            0,
        )?;
    }

    let SceneEmitter {
        loader,
        builder,
        mut components,
        any_named,
        transformed,
        ..
    } = emitter;
    drop(loader);
    drop(transformed);

    let mut mesh = builder.finish(Units::Millimeters, cancelled)?;
    if components.len() > 1 || any_named {
        for part in &mut components {
            part.update_bounds(&mesh);
        }
        mesh.components = components;
    }
    mesh.properties = properties;
    Ok(mesh)
}

// ---------------------------------------------------------------------------
// Compact, safe ZIP reader (Store + Deflate + ZIP64)
// ---------------------------------------------------------------------------

struct ZipEntry {
    method: u16,
    compressed_size: u64,
    uncompressed_size: u64,
    local_header_offset: u64,
}

struct ZipArchive<'a> {
    data: &'a [u8],
    entries: HashMap<String, ZipEntry>,
    remaining_budget: usize,
}

impl<'a> ZipArchive<'a> {
    fn parse(data: &'a [u8]) -> io::Result<Self> {
        let eocd = find_eocd(data)?;
        let mut count = read_u16(data, eocd + 10)? as u64;
        let mut cd_size = read_u32(data, eocd + 12)? as u64;
        let mut cd_offset = read_u32(data, eocd + 16)? as u64;

        if count == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_offset == 0xFFFF_FFFF {
            let locator = eocd
                .checked_sub(20)
                .ok_or_else(|| invalid("Missing ZIP64 end of central directory locator"))?;
            if data.get(locator..locator + 4) != Some(b"PK\x06\x07") {
                return Err(invalid("Invalid ZIP64 end of central directory locator"));
            }
            let z64 = usize::try_from(read_u64(data, locator + 8)?)
                .map_err(|_| invalid("ZIP64 offset out of range"))?;
            if z64.checked_add(56).is_none_or(|end| end > data.len())
                || data.get(z64..z64 + 4) != Some(b"PK\x06\x06")
            {
                return Err(invalid("Invalid ZIP64 end of central directory"));
            }
            count = read_u64(data, z64 + 32)?;
            cd_size = read_u64(data, z64 + 40)?;
            cd_offset = read_u64(data, z64 + 48)?;
        }

        let cd_start = usize::try_from(cd_offset).map_err(|_| invalid("ZIP offset out of range"))?;
        let cd_len = usize::try_from(cd_size).map_err(|_| invalid("ZIP directory size overflow"))?;
        let cd_end = cd_start
            .checked_add(cd_len)
            .filter(|&end| end <= data.len())
            .ok_or_else(|| invalid("Truncated ZIP central directory"))?;

        let mut entries = HashMap::default();
        let mut cursor = cd_start;
        for _ in 0..count {
            if cursor >= cd_end {
                break;
            }
            if cursor.checked_add(46).is_none_or(|end| end > cd_end)
                || &data[cursor..cursor + 4] != b"PK\x01\x02"
            {
                return Err(invalid("Corrupt ZIP central directory entry"));
            }
            let method = read_u16(data, cursor + 10)?;
            let mut compressed_size = read_u32(data, cursor + 20)? as u64;
            let mut uncompressed_size = read_u32(data, cursor + 24)? as u64;
            let name_len = read_u16(data, cursor + 28)? as usize;
            let extra_len = read_u16(data, cursor + 30)? as usize;
            let comment_len = read_u16(data, cursor + 32)? as usize;
            let mut local_header_offset = read_u32(data, cursor + 42)? as u64;

            let name_start = cursor + 46;
            let extra_start = name_start
                .checked_add(name_len)
                .ok_or_else(|| invalid("ZIP entry overflow"))?;
            let comment_start = extra_start
                .checked_add(extra_len)
                .ok_or_else(|| invalid("ZIP entry overflow"))?;
            let next = comment_start
                .checked_add(comment_len)
                .filter(|&end| end <= cd_end)
                .ok_or_else(|| invalid("Truncated ZIP central directory entry"))?;

            if uncompressed_size == 0xFFFF_FFFF
                || compressed_size == 0xFFFF_FFFF
                || local_header_offset == 0xFFFF_FFFF
            {
                parse_zip64_extra(
                    &data[extra_start..comment_start],
                    &mut uncompressed_size,
                    &mut compressed_size,
                    &mut local_header_offset,
                )?;
            }

            if let Ok(raw_name) = std::str::from_utf8(&data[name_start..extra_start]) {
                entries.insert(
                    normalize_zip_path(raw_name),
                    ZipEntry {
                        method,
                        compressed_size,
                        uncompressed_size,
                        local_header_offset,
                    },
                );
            }
            cursor = next;
        }

        Ok(Self {
            data,
            entries,
            remaining_budget: MAX_DECOMPRESSED_BYTES,
        })
    }

    fn read_entry(&mut self, path: &str, cancelled: &AtomicBool) -> io::Result<Option<Vec<u8>>> {
        let key = normalize_zip_path(path);
        let Some(entry) = self.entries.get(&key) else {
            return Ok(None);
        };
        let method = entry.method;
        let compressed_size = usize::try_from(entry.compressed_size)
            .map_err(|_| invalid("ZIP entry too large"))?;
        let uncompressed_size = entry.uncompressed_size;
        let lh = usize::try_from(entry.local_header_offset)
            .map_err(|_| invalid("ZIP local header offset out of range"))?;

        if uncompressed_size > self.remaining_budget as u64 {
            return Err(invalid("3MF entry exceeds decompressed size limit"));
        }
        if lh.checked_add(30).is_none_or(|end| end > self.data.len())
            || &self.data[lh..lh + 4] != b"PK\x03\x04"
        {
            return Err(invalid("Corrupt ZIP local file header"));
        }
        let lh_name_len = read_u16(self.data, lh + 26)? as usize;
        let lh_extra_len = read_u16(self.data, lh + 28)? as usize;
        let data_start = lh
            .checked_add(30)
            .and_then(|v| v.checked_add(lh_name_len))
            .and_then(|v| v.checked_add(lh_extra_len))
            .ok_or_else(|| invalid("ZIP local header overflow"))?;
        let data_end = data_start
            .checked_add(compressed_size)
            .filter(|&end| end <= self.data.len())
            .ok_or_else(|| invalid("Truncated ZIP entry data"))?;
        let payload = &self.data[data_start..data_end];

        let out = match method {
            0 => {
                if payload.len() > self.remaining_budget {
                    return Err(invalid("3MF entry exceeds decompressed size limit"));
                }
                payload.to_vec()
            }
            8 => {
                let mut decoder = DeflateDecoder::new(payload);
                let mut out = Vec::with_capacity(
                    usize::try_from(uncompressed_size)
                        .unwrap_or(0)
                        .min(self.remaining_budget)
                        .min(64 * 1024 * 1024),
                );
                let mut buf = [0u8; 64 * 1024];
                loop {
                    check_cancelled(cancelled)?;
                    let n = decoder.read(&mut buf).map_err(invalid)?;
                    if n == 0 {
                        break;
                    }
                    if out.len().saturating_add(n) > self.remaining_budget {
                        return Err(invalid("3MF entry exceeds decompressed size limit"));
                    }
                    out.extend_from_slice(&buf[..n]);
                }
                out
            }
            _ => {
                return Err(invalid(format!(
                    "Unsupported ZIP compression method {method}"
                )));
            }
        };

        self.remaining_budget = self.remaining_budget.saturating_sub(out.len());
        Ok(Some(out))
    }
}

fn find_eocd(data: &[u8]) -> io::Result<usize> {
    if data.len() < 22 {
        return Err(invalid("File is too small to be a valid 3MF ZIP archive"));
    }
    let start = data.len().saturating_sub(65557);
    let mut pos = data.len() - 22;
    loop {
        if &data[pos..pos + 4] == b"PK\x05\x06" {
            let comment_len = read_u16(data, pos + 20)? as usize;
            if pos + 22 + comment_len == data.len() {
                return Ok(pos);
            }
        }
        if pos == start {
            break;
        }
        pos -= 1;
    }
    Err(invalid("Missing ZIP end of central directory record"))
}

fn parse_zip64_extra(
    extra: &[u8],
    uncompressed_size: &mut u64,
    compressed_size: &mut u64,
    local_header_offset: &mut u64,
) -> io::Result<()> {
    let mut cursor = 0;
    while cursor + 4 <= extra.len() {
        let tag = read_u16(extra, cursor)?;
        let len = read_u16(extra, cursor + 2)? as usize;
        let payload_start = cursor + 4;
        let payload_end = payload_start
            .checked_add(len)
            .filter(|&end| end <= extra.len())
            .ok_or_else(|| invalid("Truncated ZIP extra field"))?;
        if tag == 0x0001 {
            let payload = &extra[payload_start..payload_end];
            let mut offset = 0;
            if *uncompressed_size == 0xFFFF_FFFF {
                *uncompressed_size = read_u64(payload, offset)?;
                offset += 8;
            }
            if *compressed_size == 0xFFFF_FFFF {
                *compressed_size = read_u64(payload, offset)?;
                offset += 8;
            }
            if *local_header_offset == 0xFFFF_FFFF {
                *local_header_offset = read_u64(payload, offset)?;
            }
            return Ok(());
        }
        cursor = payload_end;
    }
    Err(invalid("Missing ZIP64 extended information extra field"))
}

fn read_u16(data: &[u8], offset: usize) -> io::Result<u16> {
    let slice = offset
        .checked_add(2)
        .and_then(|end| data.get(offset..end))
        .ok_or_else(|| invalid("Unexpected end of ZIP archive"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(data: &[u8], offset: usize) -> io::Result<u32> {
    let slice = offset
        .checked_add(4)
        .and_then(|end| data.get(offset..end))
        .ok_or_else(|| invalid("Unexpected end of ZIP archive"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64(data: &[u8], offset: usize) -> io::Result<u64> {
    let slice = offset
        .checked_add(8)
        .and_then(|end| data.get(offset..end))
        .ok_or_else(|| invalid("Unexpected end of ZIP archive"))?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn normalize_zip_path(path: &str) -> String {
    path.replace('\\', "/")
        .trim_start_matches('/')
        .to_ascii_lowercase()
}

fn find_root_model(archive: &mut ZipArchive, cancelled: &AtomicBool) -> io::Result<String> {
    if let Some(rels_bytes) = archive.read_entry("_rels/.rels", cancelled)?
        && let Ok(xml) = std::str::from_utf8(&rels_bytes)
        && let Ok(doc) = roxmltree::Document::parse(xml)
    {
        for node in doc
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "Relationship")
        {
            let is_model = node
                .attribute("Type")
                .is_some_and(|t| t.to_ascii_lowercase().ends_with("/3dmodel"));
            if is_model && let Some(target) = node.attribute("Target") {
                return Ok(normalize_zip_path(target));
            }
        }
    }
    Ok(DEFAULT_MODEL_PATH.to_owned())
}

// ---------------------------------------------------------------------------
// 3MF XML Model Parsing
// ---------------------------------------------------------------------------

struct ModelFile {
    scale: f64,
    properties: Vec<(String, String)>,
    materials: HashMap<u32, Vec<[u16; 4]>>,
    objects: HashMap<u32, Object>,
    build: Vec<BuildItem>,
}

struct Object {
    name: Option<String>,
    part_number: Option<String>,
    pid: Option<u32>,
    pindex: Option<usize>,
    body: ObjectBody,
}

enum ObjectBody {
    Mesh(MeshData),
    Components(Vec<ComponentRef>),
}

struct MeshData {
    vertices: Vec<[f64; 3]>,
    triangles: Vec<Triangle>,
}

struct Triangle {
    v: [u32; 3],
    pid: u32,
    p: [u32; 3],
}

struct ComponentRef {
    object_id: u32,
    transform: DMat4,
    path: Option<String>,
}

#[derive(Clone)]
struct BuildItem {
    object_id: u32,
    transform: DMat4,
    path: Option<String>,
    part_number: Option<String>,
}

struct ModelLoader<'a> {
    archive: ZipArchive<'a>,
    models: HashMap<String, ModelFile>,
}

impl ModelLoader<'_> {
    fn load(&mut self, path: &str, cancelled: &AtomicBool) -> io::Result<()> {
        let key = normalize_zip_path(path);
        if self.models.contains_key(&key) {
            return Ok(());
        }
        let bytes = self
            .archive
            .read_entry(&key, cancelled)?
            .ok_or_else(|| invalid(format!("Missing 3MF model part '{path}'")))?;
        let xml = std::str::from_utf8(&bytes)
            .map_err(|_| invalid("3MF model XML is not valid UTF-8"))?;
        let model = parse_model(xml, cancelled)?;
        self.models.insert(key, model);
        Ok(())
    }
}

fn parse_model(xml: &str, cancelled: &AtomicBool) -> io::Result<ModelFile> {
    let doc = roxmltree::Document::parse(xml).map_err(invalid)?;
    let root = doc.root_element();
    if root.tag_name().name() != "model" {
        return Err(invalid("Expected <model> root element in 3MF"));
    }

    let scale = match root
        .attribute("unit")
        .unwrap_or("millimeter")
        .to_ascii_lowercase()
        .as_str()
    {
        "millimeter" => 1.0,
        "centimeter" => 10.0,
        "meter" => 1000.0,
        "inch" => 25.4,
        "foot" => 304.8,
        "micron" => 0.001,
        _ => 1.0,
    };

    let mut properties = Vec::new();
    let mut materials = HashMap::default();
    let mut objects = HashMap::default();
    let mut build = Vec::new();

    for child in root.children().filter(|n| n.is_element()) {
        check_cancelled(cancelled)?;
        match child.tag_name().name() {
            "metadata" => {
                if let (Some(name), Some(value)) = (child.attribute("name"), child.text()) {
                    let name = name.trim();
                    let value = value.trim();
                    if !name.is_empty() && !value.is_empty() {
                        properties.push((name.to_owned(), value.to_owned()));
                    }
                }
            }
            "resources" => parse_resources(child, &mut materials, &mut objects, cancelled)?,
            "build" => parse_build(child, &mut build)?,
            _ => {}
        }
    }

    Ok(ModelFile {
        scale,
        properties,
        materials,
        objects,
        build,
    })
}

fn parse_resources(
    node: roxmltree::Node,
    materials: &mut HashMap<u32, Vec<[u16; 4]>>,
    objects: &mut HashMap<u32, Object>,
    cancelled: &AtomicBool,
) -> io::Result<()> {
    for child in node.children().filter(|n| n.is_element()) {
        check_cancelled(cancelled)?;
        match child.tag_name().name() {
            "basematerials" => {
                if let Some(id) = parse_u32_attr(child, "id")? {
                    let colors = child
                        .children()
                        .filter(|n| n.is_element() && n.tag_name().name() == "base")
                        .map(|n| parse_srgb_color(n.attribute("displaycolor")))
                        .collect();
                    materials.insert(id, colors);
                }
            }
            "colorgroup" => {
                if let Some(id) = parse_u32_attr(child, "id")? {
                    let colors = child
                        .children()
                        .filter(|n| n.is_element() && n.tag_name().name() == "color")
                        .map(|n| parse_srgb_color(n.attribute("color")))
                        .collect();
                    materials.insert(id, colors);
                }
            }
            "object" => {
                let id = parse_u32_attr(child, "id")?
                    .ok_or_else(|| invalid("3MF <object> missing id"))?;
                if let Some(object) = parse_object(child, cancelled)? {
                    objects.insert(id, object);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn parse_object(node: roxmltree::Node, cancelled: &AtomicBool) -> io::Result<Option<Object>> {
    let name = node
        .attribute("name")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let part_number = node
        .attribute("partnumber")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let pid = parse_u32_attr(node, "pid")?;
    let pindex = parse_usize_attr(node, "pindex")?;

    let mut body = None;
    for child in node.children().filter(|n| n.is_element()) {
        match child.tag_name().name() {
            "mesh" => {
                body = Some(ObjectBody::Mesh(parse_mesh(child, cancelled)?));
                break;
            }
            "components" => {
                body = Some(ObjectBody::Components(parse_components(child)?));
                break;
            }
            _ => {}
        }
    }

    Ok(body.map(|body| Object {
        name,
        part_number,
        pid,
        pindex,
        body,
    }))
}

fn parse_mesh(node: roxmltree::Node, cancelled: &AtomicBool) -> io::Result<MeshData> {
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();

    for child in node.children().filter(|n| n.is_element()) {
        match child.tag_name().name() {
            "vertices" => {
                for (i, v) in child
                    .children()
                    .filter(|n| n.is_element() && n.tag_name().name() == "vertex")
                    .enumerate()
                {
                    if i & 4095 == 0 {
                        check_cancelled(cancelled)?;
                    }
                    let x = parse_finite_f64(v, "x")?;
                    let y = parse_finite_f64(v, "y")?;
                    let z = parse_finite_f64(v, "z")?;
                    vertices.push([x, y, z]);
                }
            }
            "triangles" => {
                for (i, t) in child
                    .children()
                    .filter(|n| n.is_element() && n.tag_name().name() == "triangle")
                    .enumerate()
                {
                    if i & 4095 == 0 {
                        check_cancelled(cancelled)?;
                    }
                    let v1 = parse_u32_attr(t, "v1")?
                        .ok_or_else(|| invalid("3MF <triangle> missing v1"))?;
                    let v2 = parse_u32_attr(t, "v2")?
                        .ok_or_else(|| invalid("3MF <triangle> missing v2"))?;
                    let v3 = parse_u32_attr(t, "v3")?
                        .ok_or_else(|| invalid("3MF <triangle> missing v3"))?;
                    let pid = parse_u32_attr(t, "pid")?.unwrap_or(NONE_INDEX);
                    let p1 = parse_u32_attr(t, "p1")?.unwrap_or(NONE_INDEX);
                    let p2 = parse_u32_attr(t, "p2")?.unwrap_or(p1);
                    let p3 = parse_u32_attr(t, "p3")?.unwrap_or(p1);
                    triangles.push(Triangle {
                        v: [v1, v2, v3],
                        pid,
                        p: [p1, p2, p3],
                    });
                }
            }
            _ => {}
        }
    }

    Ok(MeshData {
        vertices,
        triangles,
    })
}

fn parse_components(node: roxmltree::Node) -> io::Result<Vec<ComponentRef>> {
    let mut list = Vec::new();
    for child in node
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "component")
    {
        let object_id = parse_u32_attr(child, "objectid")?
            .ok_or_else(|| invalid("3MF <component> missing objectid"))?;
        let transform = match child.attribute("transform") {
            Some(s) => parse_transform(s)?,
            None => DMat4::IDENTITY,
        };
        let path = child
            .attributes()
            .find(|a| a.name() == "path")
            .map(|a| normalize_zip_path(a.value()))
            .filter(|s| !s.is_empty());
        list.push(ComponentRef {
            object_id,
            transform,
            path,
        });
    }
    Ok(list)
}

fn parse_build(node: roxmltree::Node, build: &mut Vec<BuildItem>) -> io::Result<()> {
    for child in node
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "item")
    {
        let object_id = parse_u32_attr(child, "objectid")?
            .ok_or_else(|| invalid("3MF <item> missing objectid"))?;
        let transform = match child.attribute("transform") {
            Some(s) => parse_transform(s)?,
            None => DMat4::IDENTITY,
        };
        let path = child
            .attributes()
            .find(|a| a.name() == "path")
            .map(|a| normalize_zip_path(a.value()))
            .filter(|s| !s.is_empty());
        let part_number = child
            .attribute("partnumber")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        build.push(BuildItem {
            object_id,
            transform,
            path,
            part_number,
        });
    }
    Ok(())
}

/// 3MF transforms are 12 floats in row-vector convention:
/// `m00 m01 m02 m10 m11 m12 m20 m21 m22 m30 m31 m32`, where `p' = p * M`.
/// In column-vector `DMat4` form (`p' = M^T * p`), each row triplet becomes a column.
fn parse_transform(s: &str) -> io::Result<DMat4> {
    let mut vals = [0.0f64; 12];
    let mut iter = s.split_whitespace();
    for slot in &mut vals {
        let token = iter
            .next()
            .ok_or_else(|| invalid("3MF transform requires 12 numbers"))?;
        let v: f64 = token
            .parse()
            .map_err(|_| invalid("Invalid float in 3MF transform"))?;
        if !v.is_finite() {
            return Err(invalid("Non-finite float in 3MF transform"));
        }
        *slot = v;
    }
    if iter.next().is_some() {
        return Err(invalid("3MF transform has more than 12 numbers"));
    }
    Ok(DMat4::from_cols(
        DVec4::new(vals[0], vals[1], vals[2], 0.0),
        DVec4::new(vals[3], vals[4], vals[5], 0.0),
        DVec4::new(vals[6], vals[7], vals[8], 0.0),
        DVec4::new(vals[9], vals[10], vals[11], 1.0),
    ))
}

fn parse_srgb_color(hex: Option<&str>) -> [u16; 4] {
    let Some(raw) = hex.and_then(|s| s.trim().strip_prefix('#')) else {
        return pack_color(None);
    };
    if !raw.is_ascii() || (raw.len() != 6 && raw.len() != 8) {
        return pack_color(None);
    }
    let Ok(r) = u8::from_str_radix(&raw[0..2], 16) else {
        return pack_color(None);
    };
    let Ok(g) = u8::from_str_radix(&raw[2..4], 16) else {
        return pack_color(None);
    };
    let Ok(b) = u8::from_str_radix(&raw[4..6], 16) else {
        return pack_color(None);
    };
    let linear = [r, g, b].map(|c| rune::color::extended_srgb_decode(c as f32 / 255.0));
    pack_color(Some(linear))
}

fn parse_finite_f64(node: roxmltree::Node, attr: &str) -> io::Result<f64> {
    let raw = node
        .attribute(attr)
        .ok_or_else(|| invalid(format!("Missing '{attr}' attribute in 3MF")))?;
    let v: f64 = raw
        .trim()
        .parse()
        .map_err(|_| invalid(format!("Invalid float '{attr}' in 3MF")))?;
    if !v.is_finite() {
        return Err(invalid(format!("Non-finite '{attr}' coordinate in 3MF")));
    }
    Ok(v)
}

fn parse_u32_attr(node: roxmltree::Node, attr: &str) -> io::Result<Option<u32>> {
    node.attribute(attr)
        .map(|s| {
            s.trim()
                .parse::<u32>()
                .map_err(|_| invalid(format!("Invalid integer '{attr}' in 3MF")))
        })
        .transpose()
}

fn parse_usize_attr(node: roxmltree::Node, attr: &str) -> io::Result<Option<usize>> {
    node.attribute(attr)
        .map(|s| {
            s.trim()
                .parse::<usize>()
                .map_err(|_| invalid(format!("Invalid index '{attr}' in 3MF")))
        })
        .transpose()
}

// ---------------------------------------------------------------------------
// Scene Traversal & Mesh Emission
// ---------------------------------------------------------------------------

struct SceneEmitter<'a> {
    loader: ModelLoader<'a>,
    builder: MeshBuilder,
    components: Vec<Component>,
    cancelled: &'a AtomicBool,
    any_named: bool,
    instances: usize,
    triangles: usize,
    visiting: Vec<(String, u32)>,
    transformed: Vec<DVec3>,
}

impl SceneEmitter<'_> {
    fn emit_object(
        &mut self,
        model_path: &str,
        object_id: u32,
        transform: DMat4,
        prefix: &str,
        item_part_number: Option<&str>,
        depth: usize,
    ) -> io::Result<()> {
        if depth > MAX_COMPONENT_DEPTH {
            return Err(invalid("3MF component nesting exceeds maximum depth"));
        }
        self.instances += 1;
        if self.instances > MAX_INSTANCES {
            return Err(invalid("3MF scene exceeds maximum component instance count"));
        }
        let key = (model_path.to_owned(), object_id);
        if self.visiting.contains(&key) {
            return Err(invalid("Cyclic 3MF component reference"));
        }
        check_cancelled(self.cancelled)?;

        let model = self
            .loader
            .models
            .get(model_path)
            .ok_or_else(|| invalid(format!("Missing loaded 3MF model '{model_path}'")))?;
        let object = model
            .objects
            .get(&object_id)
            .ok_or_else(|| invalid(format!("Unresolved 3MF object id {object_id}")))?;

        let explicit_name = object.name.as_deref();
        if explicit_name.is_some() {
            self.any_named = true;
        }
        let display_name = explicit_name
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Object {object_id}"));
        let safe_name = display_name.replace(['/', '@'], "∕");
        let unique_segment = format!("{safe_name}@{}", self.instances);
        let path = if prefix.is_empty() {
            safe_name
        } else {
            format!("{prefix}/{safe_name}")
        };
        let group_prefix = if prefix.is_empty() {
            unique_segment
        } else {
            format!("{prefix}/{unique_segment}")
        };

        self.visiting.push(key);
        let result = match &object.body {
            ObjectBody::Mesh(mesh) => {
                self.triangles = self.triangles.saturating_add(mesh.triangles.len());
                if self.triangles > MAX_TRIANGLES {
                    Err(invalid("3MF scene exceeds maximum triangle count"))
                } else {
                    self.transformed.clear();
                    self.transformed.reserve(mesh.vertices.len());
                    for (i, &v) in mesh.vertices.iter().enumerate() {
                        if i & 4095 == 0 {
                            check_cancelled(self.cancelled)?;
                        }
                        let p = transform.transform_point3(DVec3::from_array(v));
                        if !p.is_finite() {
                            return Err(invalid("Non-finite transformed 3MF vertex"));
                        }
                        self.transformed.push(p);
                    }

                    let start = self.builder.vertices.len() as u32;
                    let object_mat_group = object
                        .pid
                        .and_then(|id| model.materials.get(&id))
                        .map(Vec::as_slice);
                    let default_color = object_mat_group
                        .zip(object.pindex)
                        .and_then(|(group, idx)| group.get(idx).copied())
                        .unwrap_or_else(|| pack_color(None));
                    let mirrored = transform.determinant() < 0.0;
                    let verts = self.transformed.as_slice();
                    let n_verts = verts.len();

                    for (i, tri) in mesh.triangles.iter().enumerate() {
                        if i & 4095 == 0 {
                            check_cancelled(self.cancelled)?;
                        }
                        let [i0, i1, i2] = tri.v.map(|idx| idx as usize);
                        if i0 >= n_verts || i1 >= n_verts || i2 >= n_verts {
                            return Err(invalid("3MF triangle vertex index out of bounds"));
                        }
                        let a = verts[i0];
                        let b = verts[i1];
                        let c = verts[i2];

                        let mat_group = if tri.pid != NONE_INDEX {
                            model.materials.get(&tri.pid).map(Vec::as_slice)
                        } else {
                            object_mat_group
                        };
                        let [c0, c1, c2] = match mat_group {
                            Some(group) if tri.p != [NONE_INDEX; 3] => {
                                let lookup = |idx: u32| -> [u16; 4] {
                                    if idx != NONE_INDEX {
                                        group.get(idx as usize).copied().unwrap_or(default_color)
                                    } else {
                                        default_color
                                    }
                                };
                                [lookup(tri.p[0]), lookup(tri.p[1]), lookup(tri.p[2])]
                            }
                            _ => [default_color; 3],
                        };

                        // Flip winding for negative-determinant transforms so normals remain outward.
                        let (pts, cols) = if mirrored {
                            ([a, c, b], [c0, c2, c1])
                        } else {
                            ([a, b, c], [c0, c1, c2])
                        };

                        let Some(face) = (pts[1] - pts[0]).cross(pts[2] - pts[0]).try_normalize()
                        else {
                            continue;
                        };
                        let normal = pack_normal(face);
                        for (pt, col) in pts.into_iter().zip(cols) {
                            self.builder.vertex(pt, normal, col)?;
                        }
                    }

                    let end = self.builder.vertices.len() as u32;
                    if end > start {
                        let mut details = Vec::new();
                        if let Some(pn) = item_part_number.or(object.part_number.as_deref()) {
                            details.push(("Part Number".into(), pn.to_owned()));
                        }
                        self.components.push(Component {
                            name: display_name,
                            path,
                            details,
                            indices: start..end,
                            vertices: start..end,
                            bounds: Default::default(),
                        });
                    }
                    Ok(())
                }
            }
            ObjectBody::Components(children) => {
                // Snapshot child descriptors before potentially loading external model files.
                let children: Vec<_> = children
                    .iter()
                    .map(|c| (c.object_id, c.transform, c.path.clone()))
                    .collect();
                let mut res = Ok(());
                for (child_id, child_transform, ext_path) in children {
                    let target_path = if let Some(ext) = ext_path {
                        if let Err(err) = self.loader.load(&ext, self.cancelled) {
                            res = Err(err);
                            break;
                        }
                        ext
                    } else {
                        model_path.to_owned()
                    };
                    if let Err(err) = self.emit_object(
                        &target_path,
                        child_id,
                        transform * child_transform,
                        &group_prefix,
                        item_part_number,
                        depth + 1,
                    ) {
                        res = Err(err);
                        break;
                    }
                }
                res
            }
        };
        self.visiting.pop();
        result
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::DeflateEncoder};
    use std::io::Write;

    /// Builds a minimal valid ZIP archive with Deflate-compressed entries.
    fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();

        for &(name, data) in entries {
            let local_offset = out.len() as u32;
            let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(data).unwrap();
            let compressed = encoder.finish().unwrap();

            // Local file header
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&20u16.to_le_bytes()); // version
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&8u16.to_le_bytes()); // Deflate
            out.extend_from_slice(&0u16.to_le_bytes()); // mod time
            out.extend_from_slice(&0u16.to_le_bytes()); // mod date
            out.extend_from_slice(&0u32.to_le_bytes()); // crc32 (unused by reader)
            out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra len
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&compressed);

            // Central directory header
            central.extend_from_slice(b"PK\x01\x02");
            central.extend_from_slice(&20u16.to_le_bytes()); // version made by
            central.extend_from_slice(&20u16.to_le_bytes()); // version needed
            central.extend_from_slice(&0u16.to_le_bytes()); // flags
            central.extend_from_slice(&8u16.to_le_bytes()); // Deflate
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes()); // extra len
            central.extend_from_slice(&0u16.to_le_bytes()); // comment len
            central.extend_from_slice(&0u16.to_le_bytes()); // disk
            central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
            central.extend_from_slice(&local_offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }

        let cd_offset = out.len() as u32;
        let cd_size = central.len() as u32;
        out.extend_from_slice(&central);

        // End of central directory
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // comment len
        out
    }

    #[test]
    fn reads_deflated_3mf_with_units_transforms_and_colors() {
        let rels = br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Target="/3D/custom.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/>
</Relationships>"#;

        // Unit is inch (1 in = 25.4 mm).
        // Object 1 is a unit tetrahedron with default red basematerial and one green override triangle.
        // Object 2 is an assembly placing Object 1 with a translation (+2, 0, 0) in inches.
        // Build places Object 1 mirrored across X (-1 0 0  0 1 0  0 0 1  0 0 0) and Object 2 translated (+1, 0, 0).
        let model = br##"<?xml version="1.0" encoding="UTF-8"?>
<model unit="inch" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"
       xmlns:m="http://schemas.microsoft.com/3dmanufacturing/material/2015/02">
  <metadata name="Title">Test Bracket</metadata>
  <resources>
    <basematerials id="1">
      <base name="Red" displaycolor="#FF0000"/>
    </basematerials>
    <m:colorgroup id="2">
      <m:color color="#00FF00"/>
    </m:colorgroup>
    <object id="10" name="Tetra" pid="1" pindex="0">
      <mesh>
        <vertices>
          <vertex x="0" y="0" z="0"/>
          <vertex x="1" y="0" z="0"/>
          <vertex x="0" y="1" z="0"/>
          <vertex x="0" y="0" z="1"/>
        </vertices>
        <triangles>
          <triangle v1="0" v2="2" v3="1"/>
          <triangle v1="0" v2="1" v3="3" pid="2" p1="0"/>
          <triangle v1="1" v2="2" v3="3"/>
          <triangle v1="2" v2="0" v3="3"/>
        </triangles>
      </mesh>
    </object>
    <object id="20" name="Assembly">
      <components>
        <component objectid="10" transform="1 0 0 0 1 0 0 0 1 2 0 0"/>
      </components>
    </object>
  </resources>
  <build>
    <item objectid="10" transform="-1 0 0 0 1 0 0 0 1 0 0 0"/>
    <item objectid="20" transform="1 0 0 0 1 0 0 0 1 1 0 0"/>
  </build>
</model>"##;

        let zip = build_zip(&[("_rels/.rels", rels), ("3D/custom.model", model)]);
        let mesh = read_bytes(&zip, 0, &AtomicBool::new(false)).unwrap();

        assert!(matches!(mesh.info.units, Units::Millimeters));
        assert_eq!(mesh.info.triangles, 8);
        // X spans from -1 in (mirrored item 1) to +4 in (1 + 2 + 1 from item 2) = 5 in = 127 mm.
        assert!((mesh.info.dimensions[0] - 127.0).abs() < 1e-6);
        assert!((mesh.info.dimensions[1] - 25.4).abs() < 1e-6);
        assert!((mesh.info.dimensions[2] - 25.4).abs() < 1e-6);
        assert_eq!(mesh.properties, vec![("Title".into(), "Test Bracket".into())]);
        assert_eq!(mesh.components.len(), 2);
        assert_eq!(mesh.components[0].indices, 0..12);
        assert_eq!(mesh.components[1].indices, 12..24);
        assert_eq!(mesh.components[1].path, "Assembly@2/Tetra");

        // Triangle 0 uses red (#FF0000), triangle 1 uses green (#00FF00) override.
        assert_eq!(mesh.vertices[0].color, [65535, 0, 0, 65535]);
        assert_eq!(mesh.vertices[3].color, [0, 65535, 0, 65535]);
        // Mirrored bottom triangle (v0, v2, v1) in XY plane must still face -Z after winding flip.
        assert!(mesh.vertices[0].normal().z < -0.99);
    }

    #[test]
    fn reads_external_production_model_and_rejects_cycles() {
        let external = br#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
  <resources>
    <object id="5" name="ExternalPart">
      <mesh>
        <vertices>
          <vertex x="0" y="0" z="0"/>
          <vertex x="10" y="0" z="0"/>
          <vertex x="0" y="10" z="0"/>
        </vertices>
        <triangles>
          <triangle v1="0" v2="1" v3="2"/>
        </triangles>
      </mesh>
    </object>
  </resources>
</model>"#;

        let root = br#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"
       xmlns:p="http://schemas.microsoft.com/3dmanufacturing/production/2015/06">
  <resources>
    <object id="1">
      <components>
        <component objectid="5" p:path="/3D/Objects/part.model"/>
      </components>
    </object>
  </resources>
  <build>
    <item objectid="1"/>
  </build>
</model>"#;

        let zip = build_zip(&[
            ("3D/3dmodel.model", root),
            ("3D/Objects/part.model", external),
        ]);
        let mesh = read_bytes(&zip, 0, &AtomicBool::new(false)).unwrap();
        assert_eq!(mesh.info.triangles, 1);
        assert_eq!(mesh.info.dimensions, [10.0, 10.0, 0.0]);
        assert_eq!(mesh.components.len(), 1);
        assert_eq!(mesh.components[0].name, "ExternalPart");

        // Self-referencing cycle must fail cleanly rather than overflow the stack.
        let cyclic = br#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
  <resources>
    <object id="1">
      <components>
        <component objectid="1"/>
      </components>
    </object>
  </resources>
  <build>
    <item objectid="1"/>
  </build>
</model>"#;
        let cyclic_zip = build_zip(&[("3D/3dmodel.model", cyclic)]);
        let err = read_bytes(&cyclic_zip, 0, &AtomicBool::new(false))
            .err()
            .unwrap();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }
}
