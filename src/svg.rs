use crate::{
    components::Component,
    mesh::{Mesh, MeshBuilder, Units, check_cancelled, pack_color, pack_normal},
};
use foldhash::HashMap;
use glam::{DAffine2, DVec2, DVec3, Vec3};
use roxmltree::{Document, Node, ParsingOptions};
use rune::color::extended_srgb_decode;
use std::{
    f64::consts::{FRAC_PI_2, PI, TAU},
    io,
    path::Path,
    sync::atomic::AtomicBool,
};

const INKSCAPE_NS: &str = "http://www.inkscape.org/namespaces/inkscape";
const XLINK_NS: &str = "http://www.w3.org/1999/xlink";

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub fn read(path: &Path, capacity: usize, cancelled: &AtomicBool) -> io::Result<Mesh> {
    let text = std::fs::read_to_string(path)?;
    let parsed = parse_svg(&text, capacity, cancelled)?;
    drop(text);
    parsed.build(cancelled)
}

#[cfg(test)]
fn convert(text: &str, capacity: usize, cancelled: &AtomicBool) -> io::Result<Mesh> {
    parse_svg(text, capacity, cancelled)?.build(cancelled)
}

struct ParsedSvg {
    builder: MeshBuilder,
    units: Units,
    parts: Vec<Component>,
    hidden_layers: Vec<usize>,
    skipped: usize,
}

impl ParsedSvg {
    fn build(mut self, cancelled: &AtomicBool) -> io::Result<Mesh> {
        let mut mesh = self.builder.build(self.units, cancelled, true)?;
        for part in &mut self.parts {
            part.update_bounds(&mesh);
        }
        if self.hidden_layers.len() == self.parts.len() {
            self.hidden_layers.clear();
        }
        mesh.hidden_layers = self.hidden_layers;
        mesh.components = self.parts;
        if self.skipped > 0 {
            mesh.properties
                .push(("Skipped elements".into(), self.skipped.to_string()));
        }
        Ok(mesh)
    }
}

fn parse_svg(text: &str, capacity: usize, cancelled: &AtomicBool) -> io::Result<ParsedSvg> {
    check_cancelled(cancelled)?;
    let doc = Document::parse_with_options(
        text,
        ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        },
    )
    .map_err(|e| invalid(&format!("Cannot read SVG: {e}")))?;
    let root = doc.root_element();
    if root.tag_name().name() != "svg" {
        return Err(invalid("Not an SVG document"));
    }

    let (units, scale, viewport) = root_units_and_scale(root);
    // Flip Y because SVG Y points down whereas Facet's 2D view has Y pointing up.
    let root_transform = DAffine2::from_scale(DVec2::new(scale.x, -scale.y));

    let ids: HashMap<&str, Node<'_, '_>> = if text.contains("<use") || text.contains(":use") {
        doc.descendants()
            .filter(|n| n.is_element())
            .filter_map(|n| n.attribute("id").filter(|id| !id.is_empty()).map(|id| (id, n)))
            .collect()
    } else {
        HashMap::default()
    };

    let mut collector = Collector {
        ids,
        layers: vec![Layer {
            name: "0".into(),
            hidden: false,
            items: Vec::new(),
        }],
        skipped: 0,
        remaining: 2_000_000,
        cancelled,
    };
    let root_style = Style::default().inherit(&InlineStyle::parse(root));
    let base_transform = root_transform * parse_transform(root.attribute("transform"));
    for child in root.children().filter(|n| n.is_element()) {
        collector.visit(
            child,
            base_transform,
            viewport,
            0,
            root_style,
            false,
            false,
            0,
        )?;
    }

    let mut builder = MeshBuilder::with_capacity(capacity)?;
    let mut parts = Vec::new();
    let mut hidden_layers = Vec::new();
    for layer in collector.layers {
        let start = builder.vertices.len() as u32;
        let mut count = 0;
        for item in layer.items {
            check_cancelled(cancelled)?;
            let mut pen = Pen {
                builder: &mut builder,
                transform: item.transform,
                viewport: item.viewport,
                color: pack_color(Some(item.rgb)),
                cancelled,
            };
            if pen.draw(item.node)? {
                count += 1;
            }
        }
        let end = builder.vertices.len() as u32;
        if end > start {
            if layer.hidden {
                hidden_layers.push(parts.len());
            }
            let name = layer.name;
            parts.push(Component {
                name: name.clone(),
                path: name,
                details: vec![
                    ("Entities".into(), count.to_string()),
                    ("Segments".into(), ((end - start) / 2).to_string()),
                ],
                indices: start..end,
                vertices: start..end,
                bounds: [Vec3::ZERO; 2],
            });
        }
    }

    if builder.vertices.is_empty() {
        return Err(invalid("No supported SVG profile geometry"));
    }
    Ok(ParsedSvg {
        builder,
        units,
        parts,
        hidden_layers,
        skipped: collector.skipped,
    })
}

fn unit_to_mm(unit: &str) -> Option<f64> {
    match unit {
        " mm" => Some(1.0),
        " cm" => Some(10.0),
        " in" => Some(25.4),
        " pt" => Some(25.4 / 72.0),
        " pc" => Some(25.4 / 6.0),
        " px" => Some(25.4 / 96.0),
        _ => None,
    }
}

fn unit_to_px(unit: &str) -> f64 {
    unit_to_mm(unit).map_or(1.0, |mm| mm * (96.0 / 25.4))
}

fn parse_length(s: &str) -> Option<(f64, Option<&'static str>)> {
    let s = s.trim();
    let mut c = Cursor::new(s);
    let val = c.next_number()?;
    if !val.is_finite() {
        return None;
    }
    let rest = c.rest().trim();
    let unit = match rest {
        "" => None,
        "mm" => Some(" mm"),
        "cm" => Some(" cm"),
        "in" => Some(" in"),
        "pt" => Some(" pt"),
        "pc" => Some(" pc"),
        "px" => Some(" px"),
        "%" => Some("%"),
        _ => return None,
    };
    Some((val, unit))
}

fn resolve_length(raw: &str, reference: f64) -> Option<f64> {
    let (val, unit) = parse_length(raw)?;
    let resolved = match unit {
        None => val,
        Some("%") => val * 0.01 * reference,
        Some(u) => val * unit_to_px(u),
    };
    resolved.is_finite().then_some(resolved)
}

fn attr_len(node: Node<'_, '_>, name: &str, reference: f64) -> Option<f64> {
    resolve_length(node.attribute(name)?, reference)
}

fn diag_ref(viewport: DVec2) -> f64 {
    viewport.length() / std::f64::consts::SQRT_2
}

fn parse_viewbox(s: &str) -> Option<[f64; 4]> {
    let mut c = Cursor::new(s);
    let vals = [
        c.next_number()?,
        c.next_number()?,
        c.next_number()?,
        c.next_number()?,
    ];
    (vals.iter().all(|v| v.is_finite()) && vals[2] > 0.0 && vals[3] > 0.0).then_some(vals)
}

fn viewbox_scale(
    w: Option<f64>,
    h: Option<f64>,
    vb: [f64; 4],
    preserve_aspect: Option<&str>,
) -> DVec2 {
    let sx = w.filter(|&v| v > 0.0).map(|v| v / vb[2]);
    let sy = h.filter(|&v| v > 0.0).map(|v| v / vb[3]);
    let none = preserve_aspect
        .map(|p| p.split_whitespace().any(|t| t == "none"))
        .unwrap_or(false);
    match (sx, sy) {
        (Some(x), Some(y)) if none => DVec2::new(x, y),
        (Some(x), Some(y)) => DVec2::splat(x.min(y)),
        (Some(x), None) => DVec2::splat(x),
        (None, Some(y)) => DVec2::splat(y),
        (None, None) => DVec2::ONE,
    }
}

fn root_units_and_scale(root: Node<'_, '_>) -> (Units, DVec2, DVec2) {
    let w = root
        .attribute("width")
        .and_then(parse_length)
        .filter(|(_, u)| *u != Some("%"));
    let h = root
        .attribute("height")
        .and_then(parse_length)
        .filter(|(_, u)| *u != Some("%"));
    let unit = w.and_then(|(_, u)| u).or_else(|| h.and_then(|(_, u)| u));
    let units = Units::Drawing(unit.unwrap_or(" units"));

    let Some(vb) = root.attribute("viewBox").and_then(parse_viewbox) else {
        // Without a viewBox, SVG user coordinates are CSS pixels (96 DPI).
        let scale = unit
            .and_then(unit_to_mm)
            .map_or(DVec2::ONE, |mm| DVec2::splat((25.4 / 96.0) / mm));
        let vp_w = w
            .map(|(v, u)| v * u.map_or(1.0, unit_to_px))
            .filter(|&v| v > 0.0)
            .unwrap_or(300.0);
        let vp_h = h
            .map(|(v, u)| v * u.map_or(1.0, unit_to_px))
            .filter(|&v| v > 0.0)
            .unwrap_or(150.0);
        return (units, scale, DVec2::new(vp_w, vp_h));
    };
    let w_val = w.map(|(v, _)| v);
    let h_val = h.map(|(v, u_h)| match (unit, u_h) {
        (Some(target), Some(src)) if target != src => {
            if let (Some(src_mm), Some(dst_mm)) = (unit_to_mm(src), unit_to_mm(target)) {
                v * (src_mm / dst_mm)
            } else {
                v
            }
        }
        _ => v,
    });
    let scale = viewbox_scale(w_val, h_val, vb, root.attribute("preserveAspectRatio"));
    (units, scale, DVec2::new(vb[2], vb[3]))
}

#[derive(Clone, Copy)]
enum Paint {
    None,
    Color([f32; 3]),
}

#[derive(Clone, Copy)]
struct Style {
    stroke: Option<Paint>,
    fill: Option<Paint>,
    color: [f32; 3],
}

impl Default for Style {
    fn default() -> Self {
        Self {
            stroke: None,
            fill: None,
            color: [0.0; 3],
        }
    }
}

#[derive(Default)]
struct InlineStyle<'a> {
    color: Option<&'a str>,
    stroke: Option<&'a str>,
    fill: Option<&'a str>,
    display: Option<&'a str>,
    visibility: Option<&'a str>,
}

impl<'a> InlineStyle<'a> {
    fn parse(node: Node<'a, 'a>) -> Self {
        let mut inline = Self::default();
        let mut attr_style = None;
        for attr in node.attributes() {
            if attr.namespace().is_some() {
                continue;
            }
            let val = attr.value().trim();
            if val.is_empty() {
                continue;
            }
            match attr.name() {
                "style" => attr_style = Some(val),
                "color" => inline.color = Some(val),
                "stroke" => inline.stroke = Some(val),
                "fill" => inline.fill = Some(val),
                "display" => inline.display = Some(val),
                "visibility" => inline.visibility = Some(val),
                _ => {}
            }
        }
        if let Some(style) = attr_style {
            for decl in style.split(';') {
                let Some((k, v)) = decl.split_once(':') else {
                    continue;
                };
                let v = v.trim();
                let v = v.strip_suffix("!important").map(str::trim).unwrap_or(v);
                if v.is_empty() {
                    continue;
                }
                let k = k.trim();
                if k.eq_ignore_ascii_case("color") {
                    inline.color = Some(v);
                } else if k.eq_ignore_ascii_case("stroke") {
                    inline.stroke = Some(v);
                } else if k.eq_ignore_ascii_case("fill") {
                    inline.fill = Some(v);
                } else if k.eq_ignore_ascii_case("display") {
                    inline.display = Some(v);
                } else if k.eq_ignore_ascii_case("visibility") {
                    inline.visibility = Some(v);
                }
            }
        }
        inline
    }

    fn is_display_none(&self) -> bool {
        self.display.is_some_and(|v| v.eq_ignore_ascii_case("none"))
    }

    fn visibility_hidden(&self) -> Option<bool> {
        self.visibility.and_then(|v| {
            if v.eq_ignore_ascii_case("hidden") || v.eq_ignore_ascii_case("collapse") {
                Some(true)
            } else if v.eq_ignore_ascii_case("visible") {
                Some(false)
            } else {
                None
            }
        })
    }
}

impl Style {
    fn inherit(mut self, inline: &InlineStyle<'_>) -> Self {
        if let Some(c) = inline.color
            && let Some(Paint::Color(rgb)) = parse_color(c, self.color)
        {
            self.color = rgb;
        }
        if let Some(s) = inline.stroke
            && let Some(paint) = parse_color(s, self.color)
        {
            self.stroke = Some(paint);
        }
        if let Some(f) = inline.fill
            && let Some(paint) = parse_color(f, self.color)
        {
            self.fill = Some(paint);
        }
        self
    }

    fn resolve_rgb(self) -> [f32; 3] {
        match self.stroke {
            Some(Paint::Color(c)) => c,
            _ => match self.fill {
                Some(Paint::Color(c)) => c,
                _ => [0.0; 3],
            },
        }
    }
}

fn decode_srgb(rgb: [f32; 3]) -> [f32; 3] {
    rgb.map(|c| extended_srgb_decode(c.clamp(0.0, 1.0)))
}

fn parse_color(raw: &str, current: [f32; 3]) -> Option<Paint> {
    let s = raw.trim();
    if s.eq_ignore_ascii_case("none") || s.eq_ignore_ascii_case("transparent") {
        return Some(Paint::None);
    }
    if s.eq_ignore_ascii_case("inherit") {
        return None;
    }
    if s.eq_ignore_ascii_case("currentcolor") {
        return Some(Paint::Color(current));
    }
    if let Some(hex) = s.strip_prefix('#') {
        let bytes = hex.as_bytes();
        let hex_digit = |b: u8| -> Option<u8> {
            match b {
                b'0'..=b'9' => Some(b - b'0'),
                b'a'..=b'f' => Some(b - b'a' + 10),
                b'A'..=b'F' => Some(b - b'A' + 10),
                _ => None,
            }
        };
        let rgb = match bytes.len() {
            3 | 4 => [
                hex_digit(bytes[0])? * 17,
                hex_digit(bytes[1])? * 17,
                hex_digit(bytes[2])? * 17,
            ],
            6 | 8 => [
                (hex_digit(bytes[0])? << 4) | hex_digit(bytes[1])?,
                (hex_digit(bytes[2])? << 4) | hex_digit(bytes[3])?,
                (hex_digit(bytes[4])? << 4) | hex_digit(bytes[5])?,
            ],
            _ => return None,
        };
        return Some(Paint::Color(decode_srgb(rgb.map(|v| v as f32 / 255.0))));
    }
    if let Some(inner) = s
        .strip_prefix("rgb(")
        .or_else(|| s.strip_prefix("RGB("))
        .or_else(|| s.strip_prefix("rgba("))
        .or_else(|| s.strip_prefix("RGBA("))
        .and_then(|rest| rest.strip_suffix(')'))
    {
        let mut channels = [0.0f32; 3];
        let mut parts = inner
            .split(|c: char| c == ',' || c == '/' || c.is_ascii_whitespace())
            .filter(|t| !t.is_empty());
        for ch in &mut channels {
            let tok = parts.next()?;
            *ch = if let Some(pct) = tok.strip_suffix('%') {
                pct.parse::<f32>().ok()? / 100.0
            } else {
                tok.parse::<f32>().ok()? / 255.0
            };
        }
        return Some(Paint::Color(decode_srgb(channels)));
    }
    named_color(s).map(|rgb| Paint::Color(decode_srgb(rgb.map(|v| v as f32 / 255.0))))
}

fn named_color(name: &str) -> Option<[u8; 3]> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 24 || !bytes.is_ascii() {
        return None;
    }
    let mut buf = [0u8; 24];
    for (dst, &src) in buf.iter_mut().zip(bytes) {
        *dst = src.to_ascii_lowercase();
    }
    let lower = std::str::from_utf8(&buf[..bytes.len()]).ok()?;
    Some(match lower {
        "black" => [0, 0, 0],
        "white" => [255, 255, 255],
        "red" => [255, 0, 0],
        "green" => [0, 128, 0],
        "lime" => [0, 255, 0],
        "blue" => [0, 0, 255],
        "yellow" => [255, 255, 0],
        "cyan" | "aqua" => [0, 255, 255],
        "magenta" | "fuchsia" => [255, 0, 255],
        "silver" => [192, 192, 192],
        "gray" | "grey" => [128, 128, 128],
        "darkgray" | "darkgrey" => [169, 169, 169],
        "lightgray" | "lightgrey" => [211, 211, 211],
        "dimgray" | "dimgrey" => [105, 105, 105],
        "maroon" => [128, 0, 0],
        "olive" => [128, 128, 0],
        "purple" => [128, 0, 128],
        "teal" => [0, 128, 128],
        "navy" => [0, 0, 128],
        "orange" => [255, 165, 0],
        "darkorange" => [255, 140, 0],
        "orangered" => [255, 69, 0],
        "pink" => [255, 192, 203],
        "hotpink" => [255, 105, 180],
        "deeppink" => [255, 20, 147],
        "brown" => [165, 42, 42],
        "gold" => [255, 215, 0],
        "coral" => [255, 127, 80],
        "crimson" => [220, 20, 60],
        "tomato" => [255, 99, 71],
        "salmon" => [250, 128, 114],
        "darkred" => [139, 0, 0],
        "firebrick" => [178, 34, 34],
        "darkgreen" => [0, 100, 0],
        "forestgreen" => [34, 139, 34],
        "seagreen" => [46, 139, 87],
        "limegreen" => [50, 205, 50],
        "yellowgreen" => [154, 205, 50],
        "darkblue" => [0, 0, 139],
        "mediumblue" => [0, 0, 205],
        "royalblue" => [65, 105, 225],
        "dodgerblue" => [30, 144, 255],
        "deepskyblue" => [0, 191, 255],
        "skyblue" => [135, 206, 235],
        "steelblue" => [70, 130, 180],
        "cornflowerblue" => [100, 149, 237],
        "midnightblue" => [25, 25, 112],
        "indigo" => [75, 0, 130],
        "violet" => [238, 130, 238],
        "orchid" => [218, 112, 214],
        "plum" => [221, 160, 221],
        "rebeccapurple" => [102, 51, 153],
        "turquoise" => [64, 224, 208],
        "slategray" | "slategrey" => [112, 128, 144],
        "chocolate" => [210, 105, 30],
        "sienna" => [160, 82, 45],
        "goldenrod" => [218, 165, 32],
        "khaki" => [240, 230, 140],
        "tan" => [210, 180, 140],
        "beige" => [245, 245, 220],
        "ivory" => [255, 255, 240],
        "lavender" => [230, 230, 250],
        _ => return None,
    })
}

struct Instance<'a> {
    node: Node<'a, 'a>,
    transform: DAffine2,
    viewport: DVec2,
    rgb: [f32; 3],
}

struct Layer<'a> {
    name: String,
    hidden: bool,
    items: Vec<Instance<'a>>,
}

struct Collector<'a> {
    ids: HashMap<&'a str, Node<'a, 'a>>,
    layers: Vec<Layer<'a>>,
    skipped: usize,
    remaining: usize,
    cancelled: &'a AtomicBool,
}

impl<'a> Collector<'a> {
    #[allow(clippy::too_many_arguments)]
    fn visit(
        &mut self,
        node: Node<'a, 'a>,
        transform: DAffine2,
        viewport: DVec2,
        layer_id: usize,
        style: Style,
        in_use: bool,
        inherited_hidden: bool,
        depth: usize,
    ) -> io::Result<()> {
        check_cancelled(self.cancelled)?;
        if depth > 64 || self.remaining == 0 {
            return Err(invalid("Recursive or excessively large SVG"));
        }
        self.remaining -= 1;

        let tag = node.tag_name().name();
        match tag {
            "defs" | "clipPath" | "mask" | "pattern" | "marker" | "symbol" | "filter"
            | "linearGradient" | "radialGradient" | "style" | "script" | "title" | "desc"
            | "metadata" => return Ok(()),
            _ => {}
        }

        let inline = InlineStyle::parse(node);
        let style = style.inherit(&inline);
        let transform = transform * parse_transform(node.attribute("transform"));
        let display_none = inline.is_display_none();
        let vis_hidden = inline.visibility_hidden();

        match tag {
            "g" => {
                let layer_hidden = display_none || vis_hidden.unwrap_or(inherited_hidden);
                let child_layer = if in_use && layer_id != 0 {
                    layer_id
                } else {
                    let name = node
                        .attribute((INKSCAPE_NS, "label"))
                        .filter(|s| !s.is_empty())
                        .or_else(|| node.attribute("id").filter(|s| !s.is_empty()))
                        .map(str::to_owned)
                        .unwrap_or_else(|| {
                            if layer_id == 0 {
                                "Layer".into()
                            } else {
                                self.layers[layer_id].name.clone()
                            }
                        });
                    let id = self.layers.len();
                    self.layers.push(Layer {
                        name,
                        hidden: layer_hidden,
                        items: Vec::new(),
                    });
                    id
                };
                for child in node.children().filter(|n| n.is_element()) {
                    self.visit(
                        child,
                        transform,
                        viewport,
                        child_layer,
                        style,
                        in_use,
                        layer_hidden,
                        depth + 1,
                    )?;
                }
            }
            "a" | "switch" => {
                if display_none {
                    return Ok(());
                }
                let hidden_here = vis_hidden.unwrap_or(inherited_hidden);
                for child in node.children().filter(|n| n.is_element()) {
                    self.visit(
                        child,
                        transform,
                        viewport,
                        layer_id,
                        style,
                        in_use,
                        hidden_here,
                        depth + 1,
                    )?;
                }
            }
            "svg" => {
                if display_none {
                    return Ok(());
                }
                let x = attr_len(node, "x", viewport.x).unwrap_or(0.0);
                let y = attr_len(node, "y", viewport.y).unwrap_or(0.0);
                let w = attr_len(node, "width", viewport.x);
                let h = attr_len(node, "height", viewport.y);
                let mut local = DAffine2::from_translation(DVec2::new(x, y));
                let child_vp = if let Some(vb) = node.attribute("viewBox").and_then(parse_viewbox) {
                    let s = viewbox_scale(w, h, vb, node.attribute("preserveAspectRatio"));
                    local *= DAffine2::from_scale(s)
                        * DAffine2::from_translation(DVec2::new(-vb[0], -vb[1]));
                    DVec2::new(vb[2], vb[3])
                } else {
                    DVec2::new(w.unwrap_or(viewport.x), h.unwrap_or(viewport.y))
                };
                let t = transform * local;
                let hidden_here = vis_hidden.unwrap_or(inherited_hidden);
                for child in node.children().filter(|n| n.is_element()) {
                    self.visit(
                        child,
                        t,
                        child_vp,
                        layer_id,
                        style,
                        in_use,
                        hidden_here,
                        depth + 1,
                    )?;
                }
            }
            "use" => {
                if display_none || vis_hidden == Some(true) {
                    return Ok(());
                }
                let href = node
                    .attribute("href")
                    .or_else(|| node.attribute((XLINK_NS, "href")));
                let Some(target) = href
                    .and_then(|h| h.trim().strip_prefix('#'))
                    .and_then(|id| self.ids.get(id).copied())
                else {
                    self.skipped += 1;
                    return Ok(());
                };
                let x = attr_len(node, "x", viewport.x).unwrap_or(0.0);
                let y = attr_len(node, "y", viewport.y).unwrap_or(0.0);
                let mut t = transform * DAffine2::from_translation(DVec2::new(x, y));
                if target.tag_name().name() == "symbol" {
                    let w = attr_len(node, "width", viewport.x);
                    let h = attr_len(node, "height", viewport.y);
                    let child_vp =
                        if let Some(vb) = target.attribute("viewBox").and_then(parse_viewbox) {
                            let s = viewbox_scale(w, h, vb, target.attribute("preserveAspectRatio"));
                            t *= DAffine2::from_scale(s)
                                * DAffine2::from_translation(DVec2::new(-vb[0], -vb[1]));
                            DVec2::new(vb[2], vb[3])
                        } else {
                            DVec2::new(w.unwrap_or(viewport.x), h.unwrap_or(viewport.y))
                        };
                    let sym_style = style.inherit(&InlineStyle::parse(target));
                    for child in target.children().filter(|n| n.is_element()) {
                        self.visit(
                            child,
                            t,
                            child_vp,
                            layer_id,
                            sym_style,
                            true,
                            inherited_hidden,
                            depth + 1,
                        )?;
                    }
                } else {
                    self.visit(
                        target,
                        t,
                        viewport,
                        layer_id,
                        style,
                        true,
                        inherited_hidden,
                        depth + 1,
                    )?;
                }
            }
            "path" | "line" | "polyline" | "polygon" | "rect" | "circle" | "ellipse" => {
                if display_none || vis_hidden == Some(true) {
                    return Ok(());
                }
                self.layers[layer_id].items.push(Instance {
                    node,
                    transform,
                    viewport,
                    rgb: style.resolve_rgb(),
                });
            }
            "text" | "image" | "foreignObject" if !display_none && vis_hidden != Some(true) => {
                self.skipped += 1;
            }
            _ => {}
        }
        Ok(())
    }
}

fn parse_transform(raw: Option<&str>) -> DAffine2 {
    let Some(mut s) = raw else {
        return DAffine2::IDENTITY;
    };
    let mut mat = DAffine2::IDENTITY;
    while let Some(open) = s.find('(') {
        let name = s[..open]
            .trim_matches(|c: char| c.is_ascii_whitespace() || c == ',')
            .trim();
        let rest = &s[open + 1..];
        let Some(close) = rest.find(')') else {
            break;
        };
        let (args, len) = parse_transform_args(&rest[..close]);
        s = &rest[close + 1..];
        let next = match name {
            "matrix" if len >= 6 => DAffine2::from_cols(
                DVec2::new(args[0], args[1]),
                DVec2::new(args[2], args[3]),
                DVec2::new(args[4], args[5]),
            ),
            "translate" if len >= 1 => {
                DAffine2::from_translation(DVec2::new(args[0], if len >= 2 { args[1] } else { 0.0 }))
            }
            "scale" if len >= 1 => {
                DAffine2::from_scale(DVec2::new(args[0], if len >= 2 { args[1] } else { args[0] }))
            }
            "rotate" if len >= 1 => {
                let rad = args[0].to_radians();
                if len >= 3 {
                    let c = DVec2::new(args[1], args[2]);
                    DAffine2::from_translation(c)
                        * DAffine2::from_angle(rad)
                        * DAffine2::from_translation(-c)
                } else {
                    DAffine2::from_angle(rad)
                }
            }
            "skewX" if len >= 1 => DAffine2::from_cols(
                DVec2::X,
                DVec2::new(args[0].to_radians().tan(), 1.0),
                DVec2::ZERO,
            ),
            "skewY" if len >= 1 => DAffine2::from_cols(
                DVec2::new(1.0, args[0].to_radians().tan()),
                DVec2::Y,
                DVec2::ZERO,
            ),
            _ => continue,
        };
        mat *= next;
    }
    mat
}

fn parse_transform_args(s: &str) -> ([f64; 6], usize) {
    let mut c = Cursor::new(s);
    let mut args = [0.0; 6];
    let mut len = 0;
    while len < args.len()
        && let Some(v) = c.next_number()
    {
        args[len] = v;
        len += 1;
    }
    (args, len)
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(s: &'a str) -> Self {
        Self {
            bytes: s.as_bytes(),
            pos: 0,
        }
    }

    fn rest(&self) -> &'a str {
        std::str::from_utf8(&self.bytes[self.pos..]).unwrap_or("")
    }

    fn skip_sep(&mut self) {
        while self.pos < self.bytes.len()
            && (self.bytes[self.pos].is_ascii_whitespace() || self.bytes[self.pos] == b',')
        {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_sep();
        self.bytes.get(self.pos).copied()
    }

    fn next_command(&mut self) -> Option<u8> {
        let b = self.peek()?;
        if b.is_ascii_alphabetic() {
            self.pos += 1;
            Some(b)
        } else {
            None
        }
    }

    fn next_flag(&mut self) -> Option<bool> {
        let b = self.peek()?;
        match b {
            b'0' => {
                self.pos += 1;
                Some(false)
            }
            b'1' => {
                self.pos += 1;
                Some(true)
            }
            _ => None,
        }
    }

    fn next_number(&mut self) -> Option<f64> {
        self.skip_sep();
        let start = self.pos;
        if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'+' | b'-') {
            self.pos += 1;
        }
        let int_start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        let has_int = self.pos > int_start;
        let mut has_frac = false;
        if self.pos < self.bytes.len() && self.bytes[self.pos] == b'.' {
            self.pos += 1;
            let frac_start = self.pos;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
            has_frac = self.pos > frac_start;
        }
        if !has_int && !has_frac {
            self.pos = start;
            return None;
        }
        if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'e' | b'E') {
            let exp_pos = self.pos;
            self.pos += 1;
            if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'+' | b'-') {
                self.pos += 1;
            }
            let exp_digits = self.pos;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
            if self.pos == exp_digits {
                self.pos = exp_pos;
            }
        }
        std::str::from_utf8(&self.bytes[start..self.pos])
            .ok()
            .and_then(|s| s.parse::<f64>().ok())
    }

    fn next_vec2(&mut self) -> Option<DVec2> {
        let x = self.next_number()?;
        let y = self.next_number()?;
        Some(DVec2::new(x, y))
    }
}

struct Pen<'a> {
    builder: &'a mut MeshBuilder,
    transform: DAffine2,
    viewport: DVec2,
    color: [u16; 4],
    cancelled: &'a AtomicBool,
}

impl Pen<'_> {
    fn transform_point(&self, p: DVec2) -> io::Result<DVec2> {
        let p = self.transform.transform_point2(p);
        if !p.is_finite() {
            return Err(invalid("Invalid SVG coordinates"));
        }
        Ok(p)
    }

    fn emit_segment(&mut self, a: DVec2, b: DVec2) -> io::Result<()> {
        if a == b {
            return Ok(());
        }
        if self.builder.vertices.len() >= 20_000_000 {
            return Err(invalid("SVG exceeds 10 million line segments"));
        }
        let normal = pack_normal(DVec3::Z);
        self.builder.vertex(a.extend(0.0), normal, self.color)?;
        self.builder.vertex(b.extend(0.0), normal, self.color)?;
        Ok(())
    }

    fn line(&mut self, a: DVec2, b: DVec2) -> io::Result<()> {
        if a == b {
            return Ok(());
        }
        let ta = self.transform_point(a)?;
        let tb = self.transform_point(b)?;
        self.emit_segment(ta, tb)
    }

    fn curve(&mut self, steps: usize, mut point: impl FnMut(f64) -> DVec2) -> io::Result<()> {
        let mut prev = self.transform_point(point(0.0))?;
        let inv_steps = 1.0 / steps as f64;
        for i in 1..=steps {
            let p = self.transform_point(point(i as f64 * inv_steps))?;
            self.emit_segment(prev, p)?;
            prev = p;
        }
        Ok(())
    }

    fn arc(&mut self, center: DVec2, x: DVec2, y: DVec2, start: f64, sweep: f64) -> io::Result<()> {
        let steps = (sweep.abs() / TAU * 128.0).ceil().clamp(1.0, 128.0) as usize;
        self.curve(steps, |t| {
            let (s, c) = (start + t * sweep).sin_cos();
            center + x * c + y * s
        })
    }

    fn quad_bezier(&mut self, p0: DVec2, p1: DVec2, p2: DVec2) -> io::Result<()> {
        let dev = p1 - (p0 + p2) * 0.5;
        if dev.length_squared() <= 1e-12 * (p2 - p0).length_squared() {
            return self.line(p0, p2);
        }
        self.curve(16, |t| {
            let u = 1.0 - t;
            p0 * (u * u) + p1 * (2.0 * u * t) + p2 * (t * t)
        })
    }

    fn cubic_bezier(&mut self, p0: DVec2, p1: DVec2, p2: DVec2, p3: DVec2) -> io::Result<()> {
        let chord_sq = (p3 - p0).length_squared();
        let d1 = 3.0 * p1 - 2.0 * p0 - p3;
        let d2 = 3.0 * p2 - p0 - 2.0 * p3;
        if d1.length_squared().max(d2.length_squared()) <= 1e-12 * chord_sq {
            return self.line(p0, p3);
        }
        self.curve(24, |t| {
            let u = 1.0 - t;
            p0 * (u * u * u) + p1 * (3.0 * u * u * t) + p2 * (3.0 * u * t * t) + p3 * (t * t * t)
        })
    }

    // W3C SVG 1.1 Appendix F.6.5 / F.6.6 endpoint-to-center arc conversion.
    fn svg_arc(
        &mut self,
        p1: DVec2,
        p2: DVec2,
        radii: DVec2,
        x_rot_deg: f64,
        large_arc: bool,
        sweep: bool,
    ) -> io::Result<()> {
        if p1 == p2 {
            return Ok(());
        }
        let (mut rx, mut ry) = (radii.x.abs(), radii.y.abs());
        if rx == 0.0 || ry == 0.0 {
            return self.line(p1, p2);
        }
        let (sin_phi, cos_phi) = x_rot_deg.to_radians().sin_cos();
        let d = (p1 - p2) * 0.5;
        let x1p = cos_phi * d.x + sin_phi * d.y;
        let y1p = -sin_phi * d.x + cos_phi * d.y;

        let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
        if lambda > 1.0 {
            let scale = lambda.sqrt();
            rx *= scale;
            ry *= scale;
        }

        let (rx2, ry2) = (rx * rx, ry * ry);
        let (x1p2, y1p2) = (x1p * x1p, y1p * y1p);
        let num = (rx2 * ry2 - rx2 * y1p2 - ry2 * x1p2).max(0.0);
        let den = rx2 * y1p2 + ry2 * x1p2;
        let coef = if den > 0.0 {
            (num / den).sqrt() * if large_arc == sweep { -1.0 } else { 1.0 }
        } else {
            0.0
        };
        let cxp = coef * (rx * y1p / ry);
        let cyp = coef * (-ry * x1p / rx);

        let mid = (p1 + p2) * 0.5;
        let center = DVec2::new(
            cos_phi * cxp - sin_phi * cyp + mid.x,
            sin_phi * cxp + cos_phi * cyp + mid.y,
        );

        let v1 = DVec2::new((x1p - cxp) / rx, (y1p - cyp) / ry);
        let v2 = DVec2::new((-x1p - cxp) / rx, (-y1p - cyp) / ry);
        let theta1 = DVec2::X.perp_dot(v1).atan2(DVec2::X.dot(v1));
        let mut dtheta = v1.perp_dot(v2).atan2(v1.dot(v2));
        if !sweep && dtheta > 0.0 {
            dtheta -= TAU;
        } else if sweep && dtheta < 0.0 {
            dtheta += TAU;
        }

        let x_axis = DVec2::new(cos_phi, sin_phi) * rx;
        let y_axis = DVec2::new(-sin_phi, cos_phi) * ry;
        self.arc(center, x_axis, y_axis, theta1, dtheta)
    }

    fn draw(&mut self, node: Node<'_, '_>) -> io::Result<bool> {
        let before = self.builder.vertices.len();
        match node.tag_name().name() {
            "line" => {
                let a = DVec2::new(
                    attr_len(node, "x1", self.viewport.x).unwrap_or(0.0),
                    attr_len(node, "y1", self.viewport.y).unwrap_or(0.0),
                );
                let b = DVec2::new(
                    attr_len(node, "x2", self.viewport.x).unwrap_or(0.0),
                    attr_len(node, "y2", self.viewport.y).unwrap_or(0.0),
                );
                self.line(a, b)?;
            }
            "polyline" | "polygon" => {
                if let Some(pts) = node.attribute("points") {
                    self.polyline(pts, node.tag_name().name() == "polygon")?;
                }
            }
            "rect" => self.rect(node)?,
            "circle" => {
                let r = attr_len(node, "r", diag_ref(self.viewport)).unwrap_or(0.0);
                if r > 0.0 {
                    let c = DVec2::new(
                        attr_len(node, "cx", self.viewport.x).unwrap_or(0.0),
                        attr_len(node, "cy", self.viewport.y).unwrap_or(0.0),
                    );
                    self.arc(c, DVec2::X * r, DVec2::Y * r, 0.0, TAU)?;
                }
            }
            "ellipse" => {
                let rx = attr_len(node, "rx", self.viewport.x).unwrap_or(0.0);
                let ry = attr_len(node, "ry", self.viewport.y).unwrap_or(0.0);
                if rx > 0.0 && ry > 0.0 {
                    let c = DVec2::new(
                        attr_len(node, "cx", self.viewport.x).unwrap_or(0.0),
                        attr_len(node, "cy", self.viewport.y).unwrap_or(0.0),
                    );
                    self.arc(c, DVec2::X * rx, DVec2::Y * ry, 0.0, TAU)?;
                }
            }
            "path" => {
                if let Some(d) = node.attribute("d") {
                    self.path(d)?;
                }
            }
            _ => return Ok(false),
        }
        Ok(self.builder.vertices.len() > before)
    }

    fn polyline(&mut self, pts: &str, closed: bool) -> io::Result<()> {
        let mut c = Cursor::new(pts);
        let Some(first) = c.next_vec2() else {
            return Ok(());
        };
        let first_t = self.transform_point(first)?;
        let mut prev_t = first_t;
        while let Some(p) = c.next_vec2() {
            let curr_t = self.transform_point(p)?;
            self.emit_segment(prev_t, curr_t)?;
            prev_t = curr_t;
        }
        if closed {
            self.emit_segment(prev_t, first_t)?;
        }
        Ok(())
    }

    fn rect(&mut self, node: Node<'_, '_>) -> io::Result<()> {
        let w = attr_len(node, "width", self.viewport.x).unwrap_or(0.0);
        let h = attr_len(node, "height", self.viewport.y).unwrap_or(0.0);
        if w <= 0.0 || h <= 0.0 {
            return Ok(());
        }
        let x = attr_len(node, "x", self.viewport.x).unwrap_or(0.0);
        let y = attr_len(node, "y", self.viewport.y).unwrap_or(0.0);
        let rx_attr = attr_len(node, "rx", self.viewport.x).filter(|&v| v >= 0.0);
        let ry_attr = attr_len(node, "ry", self.viewport.y).filter(|&v| v >= 0.0);
        let rx = rx_attr.or(ry_attr).unwrap_or(0.0).min(w * 0.5);
        let ry = ry_attr.or(rx_attr).unwrap_or(0.0).min(h * 0.5);

        if rx == 0.0 || ry == 0.0 {
            let corners = [
                self.transform_point(DVec2::new(x, y))?,
                self.transform_point(DVec2::new(x + w, y))?,
                self.transform_point(DVec2::new(x + w, y + h))?,
                self.transform_point(DVec2::new(x, y + h))?,
            ];
            for i in 0..4 {
                self.emit_segment(corners[i], corners[(i + 1) % 4])?;
            }
            return Ok(());
        }

        let ax = DVec2::X * rx;
        let ay = DVec2::Y * ry;
        self.line(DVec2::new(x + rx, y), DVec2::new(x + w - rx, y))?;
        self.arc(DVec2::new(x + w - rx, y + ry), ax, ay, -FRAC_PI_2, FRAC_PI_2)?;
        self.line(DVec2::new(x + w, y + ry), DVec2::new(x + w, y + h - ry))?;
        self.arc(DVec2::new(x + w - rx, y + h - ry), ax, ay, 0.0, FRAC_PI_2)?;
        self.line(DVec2::new(x + w - rx, y + h), DVec2::new(x + rx, y + h))?;
        self.arc(DVec2::new(x + rx, y + h - ry), ax, ay, FRAC_PI_2, FRAC_PI_2)?;
        self.line(DVec2::new(x, y + h - ry), DVec2::new(x, y + ry))?;
        self.arc(DVec2::new(x + rx, y + ry), ax, ay, PI, FRAC_PI_2)
    }

    fn path(&mut self, d: &str) -> io::Result<()> {
        let mut c = Cursor::new(d);
        let mut cmd = 0u8;
        let mut cur = DVec2::ZERO;
        let mut start = DVec2::ZERO;
        let mut last_cubic: Option<DVec2> = None;
        let mut last_quad: Option<DVec2> = None;

        loop {
            check_cancelled(self.cancelled)?;
            if let Some(next) = c.next_command() {
                cmd = next;
            } else if cmd == 0 || c.peek().is_none() {
                break;
            }
            let rel = cmd.is_ascii_lowercase();
            let abs = |p: DVec2, cur: DVec2| if rel { cur + p } else { p };

            match cmd {
                b'M' | b'm' => {
                    let Some(p) = c.next_vec2() else { break };
                    cur = abs(p, cur);
                    start = cur;
                    last_cubic = None;
                    last_quad = None;
                    cmd = if rel { b'l' } else { b'L' };
                }
                b'L' | b'l' => {
                    let Some(p) = c.next_vec2() else { break };
                    let next = abs(p, cur);
                    self.line(cur, next)?;
                    cur = next;
                    last_cubic = None;
                    last_quad = None;
                }
                b'H' | b'h' => {
                    let Some(x) = c.next_number() else { break };
                    let next = DVec2::new(if rel { cur.x + x } else { x }, cur.y);
                    self.line(cur, next)?;
                    cur = next;
                    last_cubic = None;
                    last_quad = None;
                }
                b'V' | b'v' => {
                    let Some(y) = c.next_number() else { break };
                    let next = DVec2::new(cur.x, if rel { cur.y + y } else { y });
                    self.line(cur, next)?;
                    cur = next;
                    last_cubic = None;
                    last_quad = None;
                }
                b'C' | b'c' => {
                    let (Some(c1), Some(c2), Some(p)) = (c.next_vec2(), c.next_vec2(), c.next_vec2())
                    else {
                        break;
                    };
                    let (c1, c2, next) = (abs(c1, cur), abs(c2, cur), abs(p, cur));
                    self.cubic_bezier(cur, c1, c2, next)?;
                    cur = next;
                    last_cubic = Some(c2);
                    last_quad = None;
                }
                b'S' | b's' => {
                    let (Some(c2), Some(p)) = (c.next_vec2(), c.next_vec2()) else {
                        break;
                    };
                    let c1 = last_cubic.map_or(cur, |prev| cur * 2.0 - prev);
                    let (c2, next) = (abs(c2, cur), abs(p, cur));
                    self.cubic_bezier(cur, c1, c2, next)?;
                    cur = next;
                    last_cubic = Some(c2);
                    last_quad = None;
                }
                b'Q' | b'q' => {
                    let (Some(c1), Some(p)) = (c.next_vec2(), c.next_vec2()) else {
                        break;
                    };
                    let (c1, next) = (abs(c1, cur), abs(p, cur));
                    self.quad_bezier(cur, c1, next)?;
                    cur = next;
                    last_quad = Some(c1);
                    last_cubic = None;
                }
                b'T' | b't' => {
                    let Some(p) = c.next_vec2() else { break };
                    let c1 = last_quad.map_or(cur, |prev| cur * 2.0 - prev);
                    let next = abs(p, cur);
                    self.quad_bezier(cur, c1, next)?;
                    cur = next;
                    last_quad = Some(c1);
                    last_cubic = None;
                }
                b'A' | b'a' => {
                    let (Some(rx), Some(ry), Some(rot), Some(large), Some(sweep), Some(p)) = (
                        c.next_number(),
                        c.next_number(),
                        c.next_number(),
                        c.next_flag(),
                        c.next_flag(),
                        c.next_vec2(),
                    ) else {
                        break;
                    };
                    let next = abs(p, cur);
                    self.svg_arc(cur, next, DVec2::new(rx, ry), rot, large, sweep)?;
                    cur = next;
                    last_cubic = None;
                    last_quad = None;
                }
                b'Z' | b'z' => {
                    self.line(cur, start)?;
                    cur = start;
                    last_cubic = None;
                    last_quad = None;
                    cmd = 0;
                }
                _ => break,
            }
        }
        Ok(())
    }
}

#[test]
fn physical_units_transforms_and_layers() {
    let svg = r##"
    <svg xmlns="http://www.w3.org/2000/svg"
         xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape"
         width="100mm" height="50mm" viewBox="0 0 200 100">
      <defs>
        <line id="bar" x1="0" y1="0" x2="10" y2="0"/>
      </defs>
      <g inkscape:label="Cut" stroke="#ff0000">
        <use href="#bar" x="5" y="10" transform="translate(50, 20) rotate(90) scale(2)"/>
      </g>
      <g id="Guide" style="display:none; stroke:rgb(0, 128, 255)">
        <rect x="0" y="0" width="200" height="100"/>
      </g>
      <text x="5" y="5">Note</text>
    </svg>
    "##;
    let mesh = convert(svg, 0, &false.into()).unwrap();
    assert!(matches!(mesh.info.units, Units::Drawing(" mm")));
    // Guide rect spans 200x100 viewBox -> 100x50 mm.
    assert!((mesh.info.dimensions[0] - 100.0).abs() < 1e-3);
    assert!((mesh.info.dimensions[1] - 50.0).abs() < 1e-3);
    let names: Vec<_> = mesh.components.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, vec!["Cut", "Guide"]);
    assert_eq!(mesh.hidden_layers, vec![1]);
    assert_eq!(
        mesh.properties,
        vec![("Skipped elements".into(), "1".into())]
    );
}

#[test]
fn path_curves_arcs_and_rounded_rect() {
    let svg = r##"
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 20">
      <path d="M0 10 A1e1 10 0 0120 10 Q25 0 30 10 T40 10 C40 15 35 20 30 20 S20 15 20 10 H0 Z"/>
      <rect x="2" y="2" width="16" height="8" rx="2"/>
    </svg>
    "##;
    let mesh = convert(svg, 0, &false.into()).unwrap();
    assert!(matches!(mesh.info.units, Units::Drawing(" units")));
    assert!((mesh.info.dimensions[0] - 40.0).abs() < 1e-2);
    assert!((mesh.info.dimensions[1] - 20.0).abs() < 1e-2);
    assert!(mesh.info.segments > 100);
}
