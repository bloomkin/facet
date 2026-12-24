use crate::mesh::{Mesh, MeshBuilder, Units, check_cancelled, pack_color, pack_normal};
use glam::DVec3;
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read},
    path::Path,
    sync::atomic::AtomicBool,
};

const MAX_HEADER_LINES: usize = 10_000;
const MAX_ELEMENTS: usize = 100_000_000;
const MAX_FACE_VERTICES: usize = 1_000_000;

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

pub fn read(path: &Path, capacity: usize, cancelled: &AtomicBool) -> io::Result<Mesh> {
    let file = File::open(path)?;
    read_from(BufReader::with_capacity(64 * 1024, file), capacity, cancelled)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Ascii,
    BinaryLittleEndian,
    BinaryBigEndian,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scalar {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
}

impl Scalar {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "char" | "int8" => Some(Self::I8),
            "uchar" | "uint8" => Some(Self::U8),
            "short" | "int16" => Some(Self::I16),
            "ushort" | "uint16" => Some(Self::U16),
            "int" | "int32" => Some(Self::I32),
            "uint" | "uint32" => Some(Self::U32),
            "float" | "float32" => Some(Self::F32),
            "double" | "float64" => Some(Self::F64),
            _ => None,
        }
    }

    fn size(self) -> usize {
        match self {
            Self::I8 | Self::U8 => 1,
            Self::I16 | Self::U16 => 2,
            Self::I32 | Self::U32 | Self::F32 => 4,
            Self::F64 => 8,
        }
    }

    fn is_int(self) -> bool {
        !matches!(self, Self::F32 | Self::F64)
    }

    #[inline]
    fn decode_f64(self, bytes: &[u8], big_endian: bool) -> f64 {
        match self {
            Self::I8 => f64::from(bytes[0] as i8),
            Self::U8 => f64::from(bytes[0]),
            Self::I16 => f64::from(if big_endian {
                i16::from_be_bytes(bytes[..2].try_into().unwrap())
            } else {
                i16::from_le_bytes(bytes[..2].try_into().unwrap())
            }),
            Self::U16 => f64::from(if big_endian {
                u16::from_be_bytes(bytes[..2].try_into().unwrap())
            } else {
                u16::from_le_bytes(bytes[..2].try_into().unwrap())
            }),
            Self::I32 => f64::from(if big_endian {
                i32::from_be_bytes(bytes[..4].try_into().unwrap())
            } else {
                i32::from_le_bytes(bytes[..4].try_into().unwrap())
            }),
            Self::U32 => f64::from(if big_endian {
                u32::from_be_bytes(bytes[..4].try_into().unwrap())
            } else {
                u32::from_le_bytes(bytes[..4].try_into().unwrap())
            }),
            Self::F32 => f64::from(if big_endian {
                f32::from_be_bytes(bytes[..4].try_into().unwrap())
            } else {
                f32::from_le_bytes(bytes[..4].try_into().unwrap())
            }),
            Self::F64 => {
                if big_endian {
                    f64::from_be_bytes(bytes[..8].try_into().unwrap())
                } else {
                    f64::from_le_bytes(bytes[..8].try_into().unwrap())
                }
            }
        }
    }

    #[inline]
    fn decode_usize(self, bytes: &[u8], big_endian: bool) -> io::Result<usize> {
        let value = match self {
            Self::I8 => i64::from(bytes[0] as i8),
            Self::U8 => i64::from(bytes[0]),
            Self::I16 => i64::from(if big_endian {
                i16::from_be_bytes(bytes[..2].try_into().unwrap())
            } else {
                i16::from_le_bytes(bytes[..2].try_into().unwrap())
            }),
            Self::U16 => i64::from(if big_endian {
                u16::from_be_bytes(bytes[..2].try_into().unwrap())
            } else {
                u16::from_le_bytes(bytes[..2].try_into().unwrap())
            }),
            Self::I32 => i64::from(if big_endian {
                i32::from_be_bytes(bytes[..4].try_into().unwrap())
            } else {
                i32::from_le_bytes(bytes[..4].try_into().unwrap())
            }),
            Self::U32 => i64::from(if big_endian {
                u32::from_be_bytes(bytes[..4].try_into().unwrap())
            } else {
                u32::from_le_bytes(bytes[..4].try_into().unwrap())
            }),
            Self::F32 | Self::F64 => return Err(invalid("Expected integer PLY property")),
        };
        usize::try_from(value).map_err(|_| invalid("Negative PLY index or count"))
    }

    fn read_binary_f64(self, input: &mut impl Read, big_endian: bool) -> io::Result<f64> {
        let mut buf = [0u8; 8];
        input.read_exact(&mut buf[..self.size()])?;
        Ok(self.decode_f64(&buf, big_endian))
    }

    fn read_binary_usize(self, input: &mut impl Read, big_endian: bool) -> io::Result<usize> {
        if !self.is_int() {
            return Err(invalid("Expected integer PLY property"));
        }
        let mut buf = [0u8; 8];
        input.read_exact(&mut buf[..self.size()])?;
        self.decode_usize(&buf, big_endian)
    }

    fn normalize_color(self, value: f64) -> io::Result<f32> {
        if !value.is_finite() {
            return Err(invalid("Non-finite PLY color"));
        }
        let normalized = match self {
            Self::U8 | Self::I8 | Self::I16 | Self::I32 | Self::U32 => value / 255.0,
            Self::U16 => value / 65535.0,
            Self::F32 | Self::F64 => value,
        };
        Ok(normalized.clamp(0.0, 1.0) as f32)
    }
}

#[derive(Clone, Copy)]
enum PropertyKind {
    Scalar(Scalar),
    List { count: Scalar, item: Scalar },
}

struct Property {
    name: String,
    kind: PropertyKind,
}

struct Element {
    name: String,
    count: usize,
    properties: Vec<Property>,
}

struct Header {
    format: Format,
    elements: Vec<Element>,
}

fn skip_bytes(input: &mut impl Read, mut count: usize, cancelled: &AtomicBool) -> io::Result<()> {
    let mut buf = [0u8; 4096];
    while count > 0 {
        check_cancelled(cancelled)?;
        let n = count.min(buf.len());
        input.read_exact(&mut buf[..n])?;
        count -= n;
    }
    Ok(())
}

fn trim_line(mut line: &[u8]) -> &[u8] {
    if let Some(stripped) = line.strip_suffix(b"\n") {
        line = stripped;
    }
    if let Some(stripped) = line.strip_suffix(b"\r") {
        line = stripped;
    }
    line.trim_ascii()
}

fn is_ignored_header_line(line: &[u8]) -> bool {
    for keyword in [b"comment".as_slice(), b"obj_info".as_slice()] {
        if let Some(rest) = line.strip_prefix(keyword)
            && (rest.is_empty() || rest[0].is_ascii_whitespace())
        {
            return true;
        }
    }
    false
}

fn read_header(input: &mut impl BufRead) -> io::Result<Header> {
    let mut raw = Vec::new();
    if input.read_until(b'\n', &mut raw)? == 0 {
        return Err(invalid("Empty PLY file"));
    }
    if trim_line(&raw) != b"ply" {
        return Err(invalid("Missing PLY magic header"));
    }

    let mut format = None;
    let mut elements: Vec<Element> = Vec::new();
    let mut ended = false;

    for _ in 0..MAX_HEADER_LINES {
        raw.clear();
        if input.read_until(b'\n', &mut raw)? == 0 {
            return Err(invalid("Unexpected EOF in PLY header"));
        }
        let trimmed = trim_line(&raw);
        if trimmed.is_empty() || is_ignored_header_line(trimmed) {
            continue;
        }
        let line = std::str::from_utf8(trimmed)
            .map_err(|_| invalid("Invalid UTF-8 in PLY header"))?;
        let tokens: Vec<_> = line.split_ascii_whitespace().collect();
        match tokens.as_slice() {
            ["end_header"] => {
                ended = true;
                break;
            }
            ["format", kind, "1.0"] => {
                if format.is_some() {
                    return Err(invalid("Duplicate PLY format line"));
                }
                format = Some(match *kind {
                    "ascii" => Format::Ascii,
                    "binary_little_endian" => Format::BinaryLittleEndian,
                    "binary_big_endian" => Format::BinaryBigEndian,
                    _ => return Err(invalid(format!("Unsupported PLY format: {kind}"))),
                });
            }
            ["element", name, count] => {
                let count = count
                    .parse::<usize>()
                    .map_err(|_| invalid("Invalid PLY element count"))?;
                if count > MAX_ELEMENTS {
                    return Err(invalid("PLY element count exceeds limit"));
                }
                elements.push(Element {
                    name: (*name).to_owned(),
                    count,
                    properties: Vec::new(),
                });
            }
            ["property", "list", count_ty, item_ty, name] => {
                let elem = elements
                    .last_mut()
                    .ok_or_else(|| invalid("PLY property before element"))?;
                let count = Scalar::parse(count_ty)
                    .filter(|s| s.is_int())
                    .ok_or_else(|| invalid(format!("Invalid PLY list count type: {count_ty}")))?;
                let item = Scalar::parse(item_ty)
                    .ok_or_else(|| invalid(format!("Invalid PLY list item type: {item_ty}")))?;
                elem.properties.push(Property {
                    name: (*name).to_owned(),
                    kind: PropertyKind::List { count, item },
                });
            }
            ["property", ty, name] => {
                let elem = elements
                    .last_mut()
                    .ok_or_else(|| invalid("PLY property before element"))?;
                let scalar = Scalar::parse(ty)
                    .ok_or_else(|| invalid(format!("Invalid PLY property type: {ty}")))?;
                elem.properties.push(Property {
                    name: (*name).to_owned(),
                    kind: PropertyKind::Scalar(scalar),
                });
            }
            _ => return Err(invalid("Malformed PLY header line")),
        }
    }

    if !ended {
        return Err(invalid("PLY header missing end_header"));
    }
    let format = format.ok_or_else(|| invalid("PLY header missing format line"))?;
    Ok(Header { format, elements })
}

fn next_ascii_line<'a>(
    input: &mut impl BufRead,
    buf: &'a mut String,
) -> io::Result<std::str::SplitAsciiWhitespace<'a>> {
    loop {
        buf.clear();
        if input.read_line(buf)? == 0 {
            return Err(invalid("Unexpected EOF in ASCII PLY"));
        }
        if !buf.trim_ascii().is_empty() {
            return Ok(buf.split_ascii_whitespace());
        }
    }
}

fn parse_ascii_f64(token: Option<&str>) -> io::Result<f64> {
    token
        .ok_or_else(|| invalid("Truncated ASCII PLY row"))?
        .parse::<f64>()
        .map_err(|_| invalid("Invalid ASCII PLY number"))
}

fn parse_ascii_usize(token: Option<&str>) -> io::Result<usize> {
    token
        .ok_or_else(|| invalid("Truncated ASCII PLY row"))?
        .parse::<usize>()
        .map_err(|_| invalid("Invalid ASCII PLY integer"))
}

fn pack_srgb(rgb: [f32; 3]) -> [u16; 4] {
    pack_color(Some(rgb.map(rune::color::extended_srgb_decode)))
}

#[derive(Clone, Copy)]
enum VertexProp {
    X(Scalar),
    Y(Scalar),
    Z(Scalar),
    Nx(Scalar),
    Ny(Scalar),
    Nz(Scalar),
    R(Scalar),
    G(Scalar),
    B(Scalar),
    Skip(PropertyKind),
}

struct FixedVertexLayout {
    stride: usize,
    pos: [(usize, Scalar); 3],
    norm: Option<[(usize, Scalar); 3]>,
    color: Option<[(usize, Scalar); 3]>,
}

struct VertexLayout {
    props: Vec<VertexProp>,
    has_normals: bool,
    has_colors: bool,
}

impl VertexLayout {
    fn from_element(element: &Element) -> io::Result<Self> {
        let has = |names: &[&str]| {
            element.properties.iter().any(|p| {
                matches!(p.kind, PropertyKind::Scalar(_)) && names.contains(&p.name.as_str())
            })
        };
        if !has(&["x"]) || !has(&["y"]) || !has(&["z"]) {
            return Err(invalid("PLY vertex element missing x/y/z coordinates"));
        }
        let has_normals = has(&["nx"]) && has(&["ny"]) && has(&["nz"]);
        let has_colors = has(&["red", "r"]) && has(&["green", "g"]) && has(&["blue", "b"]);
        let props = element
            .properties
            .iter()
            .map(|p| match (p.name.as_str(), p.kind) {
                ("x", PropertyKind::Scalar(s)) => VertexProp::X(s),
                ("y", PropertyKind::Scalar(s)) => VertexProp::Y(s),
                ("z", PropertyKind::Scalar(s)) => VertexProp::Z(s),
                ("nx", PropertyKind::Scalar(s)) if has_normals => VertexProp::Nx(s),
                ("ny", PropertyKind::Scalar(s)) if has_normals => VertexProp::Ny(s),
                ("nz", PropertyKind::Scalar(s)) if has_normals => VertexProp::Nz(s),
                ("red" | "r", PropertyKind::Scalar(s)) if has_colors => VertexProp::R(s),
                ("green" | "g", PropertyKind::Scalar(s)) if has_colors => VertexProp::G(s),
                ("blue" | "b", PropertyKind::Scalar(s)) if has_colors => VertexProp::B(s),
                (_, kind) => VertexProp::Skip(kind),
            })
            .collect();
        Ok(Self {
            props,
            has_normals,
            has_colors,
        })
    }

    fn fixed_binary_layout(&self) -> io::Result<Option<FixedVertexLayout>> {
        let mut offset = 0usize;
        let mut pos = [(0usize, Scalar::F32); 3];
        let mut norm = [(0usize, Scalar::F32); 3];
        let mut color = [(0usize, Scalar::U8); 3];
        for &prop in &self.props {
            let size = match prop {
                VertexProp::X(s) => {
                    pos[0] = (offset, s);
                    s.size()
                }
                VertexProp::Y(s) => {
                    pos[1] = (offset, s);
                    s.size()
                }
                VertexProp::Z(s) => {
                    pos[2] = (offset, s);
                    s.size()
                }
                VertexProp::Nx(s) => {
                    norm[0] = (offset, s);
                    s.size()
                }
                VertexProp::Ny(s) => {
                    norm[1] = (offset, s);
                    s.size()
                }
                VertexProp::Nz(s) => {
                    norm[2] = (offset, s);
                    s.size()
                }
                VertexProp::R(s) => {
                    color[0] = (offset, s);
                    s.size()
                }
                VertexProp::G(s) => {
                    color[1] = (offset, s);
                    s.size()
                }
                VertexProp::B(s) => {
                    color[2] = (offset, s);
                    s.size()
                }
                VertexProp::Skip(PropertyKind::Scalar(s)) => s.size(),
                VertexProp::Skip(PropertyKind::List { .. }) => return Ok(None),
            };
            offset = offset
                .checked_add(size)
                .ok_or_else(|| invalid("PLY vertex stride overflow"))?;
        }
        Ok(Some(FixedVertexLayout {
            stride: offset,
            pos,
            norm: self.has_normals.then_some(norm),
            color: self.has_colors.then_some(color),
        }))
    }
}

#[derive(Clone, Copy)]
enum FaceProp {
    Indices { count: Scalar, item: Scalar },
    R(Scalar),
    G(Scalar),
    B(Scalar),
    Skip(PropertyKind),
}

struct FaceLayout {
    props: Vec<FaceProp>,
    has_colors: bool,
}

impl FaceLayout {
    fn from_element(element: &Element) -> io::Result<Self> {
        let mut has_indices = false;
        let has_scalar = |names: &[&str]| {
            element.properties.iter().any(|p| {
                matches!(p.kind, PropertyKind::Scalar(_)) && names.contains(&p.name.as_str())
            })
        };
        let has_colors =
            has_scalar(&["red", "r"]) && has_scalar(&["green", "g"]) && has_scalar(&["blue", "b"]);
        let mut props = Vec::with_capacity(element.properties.len());
        for p in &element.properties {
            let prop = match (p.name.as_str(), p.kind) {
                ("vertex_indices" | "vertex_index", PropertyKind::List { count, item }) => {
                    if !item.is_int() {
                        return Err(invalid("PLY vertex_indices must use an integer item type"));
                    }
                    has_indices = true;
                    FaceProp::Indices { count, item }
                }
                ("red" | "r", PropertyKind::Scalar(s)) if has_colors => FaceProp::R(s),
                ("green" | "g", PropertyKind::Scalar(s)) if has_colors => FaceProp::G(s),
                ("blue" | "b", PropertyKind::Scalar(s)) if has_colors => FaceProp::B(s),
                (_, kind) => FaceProp::Skip(kind),
            };
            props.push(prop);
        }
        if !has_indices {
            return Err(invalid("PLY face element missing vertex_indices property"));
        }
        Ok(Self { props, has_colors })
    }
}

struct VertexData {
    positions: Vec<DVec3>,
    normals: Vec<Option<[i16; 4]>>,
    colors: Vec<[u16; 4]>,
}

fn read_vertices(
    input: &mut impl BufRead,
    format: Format,
    element: &Element,
    cancelled: &AtomicBool,
) -> io::Result<VertexData> {
    let layout = VertexLayout::from_element(element)?;
    let cap = element.count.min(4_000_000);
    let mut positions = Vec::with_capacity(cap);
    let mut normals = Vec::with_capacity(if layout.has_normals { cap } else { 0 });
    let mut colors = Vec::with_capacity(if layout.has_colors { cap } else { 0 });
    let big_endian = format == Format::BinaryBigEndian;

    if format != Format::Ascii
        && let Some(fixed) = layout.fixed_binary_layout()?
    {
        const VERTEX_CHUNK: usize = 4096;
        let chunk_verts = (256 * 1024 / fixed.stride.max(1)).clamp(1, VERTEX_CHUNK);
        let mut buf = vec![0u8; chunk_verts.min(element.count) * fixed.stride];
        let mut remaining = element.count;

        while remaining > 0 {
            check_cancelled(cancelled)?;
            let n = remaining.min(chunk_verts);
            let bytes = &mut buf[..n * fixed.stride];
            input.read_exact(bytes)?;
            for record in bytes.chunks_exact(fixed.stride) {
                let point = DVec3::new(
                    fixed.pos[0]
                        .1
                        .decode_f64(&record[fixed.pos[0].0..], big_endian),
                    fixed.pos[1]
                        .1
                        .decode_f64(&record[fixed.pos[1].0..], big_endian),
                    fixed.pos[2]
                        .1
                        .decode_f64(&record[fixed.pos[2].0..], big_endian),
                );
                if !point.is_finite() {
                    return Err(invalid("Non-finite PLY vertex coordinate"));
                }
                positions.push(point);

                if let Some(norm_props) = fixed.norm {
                    let n = DVec3::new(
                        norm_props[0]
                            .1
                            .decode_f64(&record[norm_props[0].0..], big_endian),
                        norm_props[1]
                            .1
                            .decode_f64(&record[norm_props[1].0..], big_endian),
                        norm_props[2]
                            .1
                            .decode_f64(&record[norm_props[2].0..], big_endian),
                    );
                    if !n.is_finite() {
                        return Err(invalid("Non-finite PLY vertex normal"));
                    }
                    normals.push(n.try_normalize().map(pack_normal));
                }
                if let Some(color_props) = fixed.color {
                    let rgb = [
                        color_props[0].1.normalize_color(
                            color_props[0]
                                .1
                                .decode_f64(&record[color_props[0].0..], big_endian),
                        )?,
                        color_props[1].1.normalize_color(
                            color_props[1]
                                .1
                                .decode_f64(&record[color_props[1].0..], big_endian),
                        )?,
                        color_props[2].1.normalize_color(
                            color_props[2]
                                .1
                                .decode_f64(&record[color_props[2].0..], big_endian),
                        )?,
                    ];
                    colors.push(pack_srgb(rgb));
                }
            }
            remaining -= n;
        }

        return Ok(VertexData {
            positions,
            normals,
            colors,
        });
    }

    let mut line = String::new();
    for i in 0..element.count {
        if i % 4096 == 0 {
            check_cancelled(cancelled)?;
        }
        let mut pos = [0.0; 3];
        let mut norm = [0.0; 3];
        let mut rgb = [0.0f32; 3];

        if format == Format::Ascii {
            let mut tokens = next_ascii_line(input, &mut line)?;
            for &prop in &layout.props {
                match prop {
                    VertexProp::X(_) => pos[0] = parse_ascii_f64(tokens.next())?,
                    VertexProp::Y(_) => pos[1] = parse_ascii_f64(tokens.next())?,
                    VertexProp::Z(_) => pos[2] = parse_ascii_f64(tokens.next())?,
                    VertexProp::Nx(_) => norm[0] = parse_ascii_f64(tokens.next())?,
                    VertexProp::Ny(_) => norm[1] = parse_ascii_f64(tokens.next())?,
                    VertexProp::Nz(_) => norm[2] = parse_ascii_f64(tokens.next())?,
                    VertexProp::R(s) => rgb[0] = s.normalize_color(parse_ascii_f64(tokens.next())?)?,
                    VertexProp::G(s) => rgb[1] = s.normalize_color(parse_ascii_f64(tokens.next())?)?,
                    VertexProp::B(s) => rgb[2] = s.normalize_color(parse_ascii_f64(tokens.next())?)?,
                    VertexProp::Skip(PropertyKind::Scalar(_)) => {
                        tokens
                            .next()
                            .ok_or_else(|| invalid("Truncated ASCII PLY vertex"))?;
                    }
                    VertexProp::Skip(PropertyKind::List { .. }) => {
                        let n = parse_ascii_usize(tokens.next())?;
                        for _ in 0..n {
                            tokens
                                .next()
                                .ok_or_else(|| invalid("Truncated ASCII PLY vertex list"))?;
                        }
                    }
                }
            }
        } else {
            for &prop in &layout.props {
                match prop {
                    VertexProp::X(s) => pos[0] = s.read_binary_f64(input, big_endian)?,
                    VertexProp::Y(s) => pos[1] = s.read_binary_f64(input, big_endian)?,
                    VertexProp::Z(s) => pos[2] = s.read_binary_f64(input, big_endian)?,
                    VertexProp::Nx(s) => norm[0] = s.read_binary_f64(input, big_endian)?,
                    VertexProp::Ny(s) => norm[1] = s.read_binary_f64(input, big_endian)?,
                    VertexProp::Nz(s) => norm[2] = s.read_binary_f64(input, big_endian)?,
                    VertexProp::R(s) => {
                        rgb[0] = s.normalize_color(s.read_binary_f64(input, big_endian)?)?;
                    }
                    VertexProp::G(s) => {
                        rgb[1] = s.normalize_color(s.read_binary_f64(input, big_endian)?)?;
                    }
                    VertexProp::B(s) => {
                        rgb[2] = s.normalize_color(s.read_binary_f64(input, big_endian)?)?;
                    }
                    VertexProp::Skip(PropertyKind::Scalar(s)) => {
                        let mut scratch = [0u8; 8];
                        input.read_exact(&mut scratch[..s.size()])?;
                    }
                    VertexProp::Skip(PropertyKind::List { count, item }) => {
                        let n = count.read_binary_usize(input, big_endian)?;
                        let bytes = n
                            .checked_mul(item.size())
                            .ok_or_else(|| invalid("PLY list size overflow"))?;
                        skip_bytes(input, bytes, cancelled)?;
                    }
                }
            }
        }

        let point = DVec3::from_array(pos);
        if !point.is_finite() {
            return Err(invalid("Non-finite PLY vertex coordinate"));
        }
        positions.push(point);

        if layout.has_normals {
            let n = DVec3::from_array(norm);
            if !n.is_finite() {
                return Err(invalid("Non-finite PLY vertex normal"));
            }
            normals.push(n.try_normalize().map(pack_normal));
        }
        if layout.has_colors {
            colors.push(pack_srgb(rgb));
        }
    }

    Ok(VertexData {
        positions,
        normals,
        colors,
    })
}

fn skip_element(
    input: &mut impl BufRead,
    format: Format,
    element: &Element,
    cancelled: &AtomicBool,
) -> io::Result<()> {
    if element.count == 0 {
        return Ok(());
    }
    if format == Format::Ascii {
        let mut line = String::new();
        for i in 0..element.count {
            if i % 4096 == 0 {
                check_cancelled(cancelled)?;
            }
            next_ascii_line(input, &mut line)?;
        }
        return Ok(());
    }

    let has_list = element
        .properties
        .iter()
        .any(|p| matches!(p.kind, PropertyKind::List { .. }));
    if !has_list {
        let stride = element
            .properties
            .iter()
            .try_fold(0usize, |acc, p| match p.kind {
                PropertyKind::Scalar(s) => acc.checked_add(s.size()),
                PropertyKind::List { .. } => unreachable!(),
            })
            .ok_or_else(|| invalid("PLY element stride overflow"))?;
        let total = element
            .count
            .checked_mul(stride)
            .ok_or_else(|| invalid("PLY element byte size overflow"))?;
        return skip_bytes(input, total, cancelled);
    }

    let big_endian = format == Format::BinaryBigEndian;
    for i in 0..element.count {
        if i % 4096 == 0 {
            check_cancelled(cancelled)?;
        }
        for prop in &element.properties {
            match prop.kind {
                PropertyKind::Scalar(s) => {
                    let mut scratch = [0u8; 8];
                    input.read_exact(&mut scratch[..s.size()])?;
                }
                PropertyKind::List { count, item } => {
                    let n = count.read_binary_usize(input, big_endian)?;
                    let bytes = n
                        .checked_mul(item.size())
                        .ok_or_else(|| invalid("PLY list size overflow"))?;
                    skip_bytes(input, bytes, cancelled)?;
                }
            }
        }
    }
    Ok(())
}

fn emit_face(
    builder: &mut MeshBuilder,
    vertices: &VertexData,
    remap: &mut [(u32, [u16; 4])],
    poly_points: &mut Vec<DVec3>,
    face_verts: &[usize],
    face_color: Option<[u16; 4]>,
) -> io::Result<()> {
    for &idx in face_verts {
        if idx >= vertices.positions.len() {
            return Err(invalid("PLY face vertex index out of bounds"));
        }
    }
    if face_verts.len() < 3 {
        return Ok(());
    }
    let default_color = pack_color(None);
    let has_normals = !vertices.normals.is_empty();
    let has_vertex_colors = !vertices.colors.is_empty();

    let mut emit_tri = |ids: [usize; 3]| -> io::Result<()> {
        let [a, b, c] = ids.map(|i| vertices.positions[i]);
        let Some(flat) = (b - a).cross(c - a).try_normalize() else {
            return Ok(());
        };
        let flat_packed = pack_normal(flat);
        for i in ids {
            let color = face_color.unwrap_or_else(|| {
                if has_vertex_colors {
                    vertices.colors[i]
                } else {
                    default_color
                }
            });
            if has_normals {
                let id = if let Some(normal) = vertices.normals[i] {
                    let (cached, cached_color) = remap[i];
                    if cached != u32::MAX && cached_color == color {
                        cached
                    } else {
                        let id = builder.vertex(vertices.positions[i], normal, color)?;
                        if cached == u32::MAX {
                            remap[i] = (id, color);
                        }
                        id
                    }
                } else {
                    builder.vertex(vertices.positions[i], flat_packed, color)?
                };
                builder.indices.push(id)?;
            } else {
                builder.vertex(vertices.positions[i], flat_packed, color)?;
            }
        }
        Ok(())
    };

    match *face_verts {
        [v0, v1, v2] => emit_tri([v0, v1, v2])?,
        [v0, v1, v2, v3] => {
            let quad = [
                vertices.positions[v0],
                vertices.positions[v1],
                vertices.positions[v2],
                vertices.positions[v3],
            ];
            crate::mesh::triangulate_polygon_with(&quad, |[a_i, b_i, c_i]| {
                emit_tri([face_verts[a_i], face_verts[b_i], face_verts[c_i]])
            })?;
        }
        _ => {
            poly_points.clear();
            poly_points.extend(face_verts.iter().map(|&i| vertices.positions[i]));
            crate::mesh::triangulate_polygon_with(poly_points, |[a_i, b_i, c_i]| {
                emit_tri([face_verts[a_i], face_verts[b_i], face_verts[c_i]])
            })?;
        }
    }
    Ok(())
}

fn read_faces(
    input: &mut impl BufRead,
    format: Format,
    element: &Element,
    cancelled: &AtomicBool,
    mut on_face: impl FnMut(&[usize], Option<[u16; 4]>) -> io::Result<()>,
) -> io::Result<()> {
    let layout = FaceLayout::from_element(element)?;
    let mut face_verts = Vec::new();
    let mut list_buf = Vec::new();
    let mut line = String::new();
    let big_endian = format == Format::BinaryBigEndian;

    for i in 0..element.count {
        if i % 4096 == 0 {
            check_cancelled(cancelled)?;
        }
        face_verts.clear();
        let mut rgb = [0.0f32; 3];

        if format == Format::Ascii {
            let mut tokens = next_ascii_line(input, &mut line)?;
            for &prop in &layout.props {
                match prop {
                    FaceProp::Indices { .. } => {
                        let n = parse_ascii_usize(tokens.next())?;
                        if n > MAX_FACE_VERTICES {
                            return Err(invalid("PLY face has too many vertices"));
                        }
                        face_verts.reserve(n);
                        for _ in 0..n {
                            face_verts.push(parse_ascii_usize(tokens.next())?);
                        }
                    }
                    FaceProp::R(s) => rgb[0] = s.normalize_color(parse_ascii_f64(tokens.next())?)?,
                    FaceProp::G(s) => rgb[1] = s.normalize_color(parse_ascii_f64(tokens.next())?)?,
                    FaceProp::B(s) => rgb[2] = s.normalize_color(parse_ascii_f64(tokens.next())?)?,
                    FaceProp::Skip(PropertyKind::Scalar(_)) => {
                        tokens
                            .next()
                            .ok_or_else(|| invalid("Truncated ASCII PLY face"))?;
                    }
                    FaceProp::Skip(PropertyKind::List { .. }) => {
                        let n = parse_ascii_usize(tokens.next())?;
                        for _ in 0..n {
                            tokens
                                .next()
                                .ok_or_else(|| invalid("Truncated ASCII PLY face list"))?;
                        }
                    }
                }
            }
        } else {
            for &prop in &layout.props {
                match prop {
                    FaceProp::Indices { count, item } => {
                        let n = count.read_binary_usize(input, big_endian)?;
                        if n > MAX_FACE_VERTICES {
                            return Err(invalid("PLY face has too many vertices"));
                        }
                        let item_size = item.size();
                        let byte_len = n * item_size;
                        if list_buf.len() < byte_len {
                            list_buf.resize(byte_len, 0);
                        }
                        let bytes = &mut list_buf[..byte_len];
                        input.read_exact(bytes)?;
                        face_verts.reserve(n);
                        for chunk in bytes.chunks_exact(item_size) {
                            face_verts.push(item.decode_usize(chunk, big_endian)?);
                        }
                    }
                    FaceProp::R(s) => {
                        rgb[0] = s.normalize_color(s.read_binary_f64(input, big_endian)?)?;
                    }
                    FaceProp::G(s) => {
                        rgb[1] = s.normalize_color(s.read_binary_f64(input, big_endian)?)?;
                    }
                    FaceProp::B(s) => {
                        rgb[2] = s.normalize_color(s.read_binary_f64(input, big_endian)?)?;
                    }
                    FaceProp::Skip(PropertyKind::Scalar(s)) => {
                        let mut scratch = [0u8; 8];
                        input.read_exact(&mut scratch[..s.size()])?;
                    }
                    FaceProp::Skip(PropertyKind::List { count, item }) => {
                        let n = count.read_binary_usize(input, big_endian)?;
                        let bytes = n
                            .checked_mul(item.size())
                            .ok_or_else(|| invalid("PLY list size overflow"))?;
                        skip_bytes(input, bytes, cancelled)?;
                    }
                }
            }
        }

        let face_color = layout.has_colors.then(|| pack_srgb(rgb));
        on_face(&face_verts, face_color)?;
    }

    Ok(())
}

fn read_from(mut input: impl BufRead, capacity: usize, cancelled: &AtomicBool) -> io::Result<Mesh> {
    check_cancelled(cancelled)?;
    let header = read_header(&mut input)?;

    let mut vertex_count = None;
    let mut face_count = None;
    for elem in &header.elements {
        match elem.name.as_str() {
            "vertex" => {
                if vertex_count.replace(elem.count).is_some() {
                    return Err(invalid("Duplicate PLY vertex element"));
                }
            }
            "face" => {
                if face_count.replace(elem.count).is_some() {
                    return Err(invalid("Duplicate PLY face element"));
                }
            }
            _ => {}
        }
    }

    let vertices_total = vertex_count.unwrap_or(0);
    let faces_total = face_count.unwrap_or(0);
    if vertices_total > 0 && faces_total == 0 {
        return Err(invalid(
            "PLY file contains no faces (point clouds are not supported)",
        ));
    }
    if vertices_total == 0 {
        return Err(invalid("PLY file contains no vertices"));
    }

    let last_needed = header
        .elements
        .iter()
        .rposition(|e| e.name == "vertex" || e.name == "face")
        .unwrap();

    let mut builder = MeshBuilder::with_capacity(capacity)?;
    let mut vertices: Option<VertexData> = None;
    let mut remap: Vec<(u32, [u16; 4])> = Vec::new();
    let mut deferred_faces: Vec<(Vec<usize>, Option<[u16; 4]>)> = Vec::new();
    let mut poly_points: Vec<DVec3> = Vec::new();

    for elem in &header.elements[..=last_needed] {
        check_cancelled(cancelled)?;
        match elem.name.as_str() {
            "vertex" => {
                let data = read_vertices(&mut input, header.format, elem, cancelled)?;
                if !data.normals.is_empty() {
                    remap = vec![(u32::MAX, [0; 4]); data.positions.len()];
                }
                vertices = Some(data);
            }
            "face" => {
                if let Some(verts) = vertices.as_ref() {
                    read_faces(&mut input, header.format, elem, cancelled, |ids, color| {
                        emit_face(
                            &mut builder,
                            verts,
                            &mut remap,
                            &mut poly_points,
                            ids,
                            color,
                        )
                    })?;
                } else {
                    read_faces(&mut input, header.format, elem, cancelled, |ids, color| {
                        deferred_faces.push((ids.to_vec(), color));
                        Ok(())
                    })?;
                }
            }
            _ => skip_element(&mut input, header.format, elem, cancelled)?,
        }
    }

    if let Some(verts) = vertices.as_ref() {
        for (i, (ids, color)) in deferred_faces.iter().enumerate() {
            if i % 4096 == 0 {
                check_cancelled(cancelled)?;
            }
            emit_face(
                &mut builder,
                verts,
                &mut remap,
                &mut poly_points,
                ids,
                *color,
            )?;
        }
    }

    drop(poly_points);
    drop(deferred_faces);
    drop(remap);
    drop(vertices);
    drop(input);
    drop(header);

    builder.finish(Units::Unspecified, cancelled)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(bytes: &[u8]) -> io::Result<Mesh> {
        read_from(io::Cursor::new(bytes), 0, &AtomicBool::new(false))
    }

    #[test]
    fn parses_ascii_and_binary_ply_with_colors_normals_and_polygons() {
        // ASCII PLY with CRLF, comments, preceding skipped element, smooth normals,
        // uchar vertex colors, extra vertex properties, and a quad face.
        let ascii = concat!(
            "ply\r\n",
            "format ascii 1.0\r\n",
            "comment test fixture\r\n",
            "obj_info ignored metadata\r\n",
            "element edge 1\r\n",
            "property int v1\r\n",
            "property int v2\r\n",
            "element vertex 4\r\n",
            "property float x\r\n",
            "property float y\r\n",
            "property float z\r\n",
            "property float nx\r\n",
            "property float ny\r\n",
            "property float nz\r\n",
            "property uchar red\r\n",
            "property uchar green\r\n",
            "property uchar blue\r\n",
            "property float confidence\r\n",
            "element face 1\r\n",
            "property list uchar int vertex_indices\r\n",
            "end_header\r\n",
            "0 1\r\n",
            "0 0 0 0 0 1 255 0 0 1.0\r\n",
            "1 0 0 0 0 1 0 255 0 1.0\r\n",
            "1 1 0 0 0 1 0 0 255 1.0\r\n",
            "0 1 0 0 0 1 255 255 0 1.0\r\n",
            "4 0 1 2 3\r\n",
        );
        let mesh = parse(ascii.as_bytes()).unwrap();
        assert_eq!(mesh.info.triangles, 2);
        // Smooth normals share all 4 vertices across the 2 fan-triangulated triangles.
        assert_eq!(mesh.vertices.len(), 4);
        assert_eq!(mesh.indices.len(), 6);

        // Binary little-endian PLY with smooth normals and two distinct per-face colors
        // sharing an edge, ensuring vertices with different face colors are not merged.
        let mut le = Vec::from(
            "ply\n\
             format binary_little_endian 1.0\n\
             element vertex 4\n\
             property float32 x\n\
             property float32 y\n\
             property float32 z\n\
             property float32 nx\n\
             property float32 ny\n\
             property float32 nz\n\
             element face 2\n\
             property list uint8 int32 vertex_index\n\
             property float32 r\n\
             property float32 g\n\
             property float32 b\n\
             end_header\n",
        );
        for v in [
            [0.0f32, 0.0, 0.0, 0.0, 0.0, 1.0],
            [1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            [0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        ] {
            for f in v {
                le.extend_from_slice(&f.to_le_bytes());
            }
        }
        // Face 0 (red) and Face 1 (blue) share vertices 0 and 2.
        for (ids, rgb) in [
            ([0i32, 1, 2], [1.0f32, 0.0, 0.0]),
            ([0i32, 2, 3], [0.0f32, 0.0, 1.0]),
        ] {
            le.push(3u8);
            for id in ids {
                le.extend_from_slice(&id.to_le_bytes());
            }
            for c in rgb {
                le.extend_from_slice(&c.to_le_bytes());
            }
        }
        let mesh = parse(&le).unwrap();
        assert_eq!(mesh.info.triangles, 2);
        assert_eq!(mesh.vertices.len(), 6);
        assert_eq!(mesh.indices.len(), 6);

        // Binary big-endian PLY without normals (flat shading) and a quad face.
        let mut be = Vec::from(
            "ply\n\
             format binary_big_endian 1.0\n\
             element vertex 4\n\
             property double x\n\
             property double y\n\
             property double z\n\
             element face 1\n\
             property list uchar uint16 vertex_indices\n\
             end_header\n",
        );
        for v in [
            [0.0f64, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [2.0, 2.0, 0.0],
            [0.0, 2.0, 0.0],
        ] {
            for f in v {
                be.extend_from_slice(&f.to_be_bytes());
            }
        }
        be.push(4u8);
        for id in [0u16, 1, 2, 3] {
            be.extend_from_slice(&id.to_be_bytes());
        }
        let mesh = parse(&be).unwrap();
        assert_eq!(mesh.info.triangles, 2);
        assert!(mesh.indices.is_empty());
        assert_eq!(mesh.vertices.len(), 6);
    }

    #[test]
    fn rejects_point_clouds_and_malformed_ply() {
        let point_cloud = "ply\nformat ascii 1.0\nelement vertex 2\nproperty float x\nproperty float y\nproperty float z\nend_header\n0 0 0\n1 0 0\n";
        let err = parse(point_cloud.as_bytes()).err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("point clouds"));

        let bad_index = "ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0\n1 0 0\n0 1 0\n3 0 1 9\n";
        assert_eq!(
            parse(bad_index.as_bytes()).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );

        let non_finite = "ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0\nNaN 0 0\n0 1 0\n3 0 1 2\n";
        assert_eq!(
            parse(non_finite.as_bytes()).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );

        let truncated_bin = b"ply\nformat binary_little_endian 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n\x00\x00";
        assert!(parse(truncated_bin).is_err());
    }
}
