use crate::{
    components::Component,
    mesh::{Mesh, MeshBuilder, Units, check_cancelled, pack_color, pack_normal},
};
use dxf::{
    Drawing, Point,
    entities::{Entity, EntityType as E, Spline},
};
use glam::{DAffine2, DVec2, DVec3, Vec3};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    f64::consts::TAU,
    hash::{Hash, Hasher},
    io,
    path::Path,
    sync::{LazyLock, atomic::AtomicBool},
};

fn xy(p: &Point) -> DVec2 {
    DVec2::new(p.x, p.y)
}

fn units(u: dxf::enums::Units) -> Units {
    use dxf::enums::Units::*;
    Units::Drawing(match u {
        Unitless => " units",
        Inches => " in",
        Feet => " ft",
        Miles => " mi",
        Millimeters => " mm",
        Centimeters => " cm",
        Meters => " m",
        Kilometers => " km",
        Microinches => " µin",
        Mils => " mil",
        Yards => " yd",
        Angstroms => " Å",
        Nanometers => " nm",
        Microns => " µm",
        Decimeters => " dm",
        Decameters => " dam",
        Hectometers => " hm",
        Gigameters => " Gm",
        AstronomicalUnits => " au",
        LightYears => " ly",
        Parsecs => " pc",
        USSurveyFeet => " US ft",
        USSurveyInch => " US in",
        USSurveyYard => " US yd",
        USSurveyMile => " US mi",
    })
}

static SRGB_LUT: LazyLock<[f32; 256]> =
    LazyLock::new(|| std::array::from_fn(|i| (i as f32 / 255.).powf(2.2)));

// AutoCAD indexed colors use 24 hues, each with five brightness levels and two saturations.
fn compute_color(index: u8) -> [f32; 3] {
    match index {
        1..=6 => compute_color(10 + (index - 1) * 40),
        8 => [0.22; 3],
        9 => [0.5; 3],
        10..=249 => {
            let h = (index / 10 - 1) as f32 / 4.;
            let v = [1., 0.8, 0.6, 0.5, 0.3][(index % 10 / 2) as usize];
            [0., 4., 2.].map(|offset| {
                let c = (((h + offset) % 6. - 3.).abs() - 1.).clamp(0., 1.);
                (v * if index % 2 == 0 { c } else { 0.5 + 0.5 * c }).powf(2.2)
            })
        }
        250..=255 => [[0.03, 0.09, 0.18, 0.32, 0.56, 1.][index as usize - 250]; 3],
        _ => [0.; 3],
    }
}

static COLOR_LUT: LazyLock<[[f32; 3]; 256]> =
    LazyLock::new(|| std::array::from_fn(|i| compute_color(i as u8)));

fn color(index: u8) -> [f32; 3] {
    COLOR_LUT[index as usize]
}

#[derive(Clone, Copy)]
struct AsciiKey<'a>(&'a str);

impl PartialEq for AsciiKey<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.0.eq_ignore_ascii_case(other.0)
    }
}

impl Eq for AsciiKey<'_> {}

impl Hash for AsciiKey<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for &b in self.0.as_bytes() {
            state.write_u8(b.to_ascii_uppercase());
        }
        state.write_u8(0xff);
    }
}

struct Instance<'a> {
    entity: &'a Entity,
    transform: DAffine2,
    rgb: [f32; 3],
}
struct Profiles<'a> {
    blocks: HashMap<AsciiKey<'a>, &'a dxf::Block>,
    colors: HashMap<&'a str, [f32; 3]>,
    layers: BTreeMap<&'a str, Vec<Instance<'a>>>,
    skipped: usize,
    remaining: usize,
    cancelled: &'a AtomicBool,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

impl<'a> Profiles<'a> {
    fn add(
        &mut self,
        e: &'a Entity,
        transform: DAffine2,
        parent: &'a str,
        inherited: [f32; 3],
        depth: usize,
    ) -> io::Result<()> {
        check_cancelled(self.cancelled)?;
        if depth > 64 || self.remaining == 0 {
            return Err(invalid("Recursive or excessively large DXF block array"));
        }
        self.remaining -= 1;
        let c = &e.common;
        if c.is_in_paper_space || !c.is_visible {
            return Ok(());
        }
        let layer = if c.layer == "0" { parent } else { &c.layer };
        let rgb = if c.color_24_bit > 0 {
            let lut = &*SRGB_LUT;
            [16, 8, 0].map(|s| lut[((c.color_24_bit >> s) & 255) as usize])
        } else if c.color.is_by_block() {
            inherited
        } else {
            c.color
                .index()
                .map(color)
                .or_else(|| self.colors.get(layer).copied())
                .unwrap_or_default()
        };
        if let E::Insert(i) = &e.specific {
            let Some(&block) = self.blocks.get(&AsciiKey(&i.name)) else {
                self.skipped += 1;
                return Ok(());
            };
            if block.entities.is_empty() {
                self.skipped += 1;
                return Ok(());
            }
            let base = transform
                * ocs(i.extrusion_direction.z)
                * DAffine2::from_angle_translation(i.rotation.to_radians(), xy(&i.location));
            let local = DAffine2::from_scale(DVec2::new(i.x_scale_factor, i.y_scale_factor))
                * DAffine2::from_translation(-xy(&block.base_point));
            for row in 0..i.row_count.max(1) {
                for col in 0..i.column_count.max(1) {
                    let offset =
                        DVec2::new(col as f64 * i.column_spacing, row as f64 * i.row_spacing);
                    let matrix = base * DAffine2::from_translation(offset) * local;
                    for entity in &block.entities {
                        self.add(entity, matrix, layer, rgb, depth + 1)?
                    }
                }
            }
        } else {
            self.layers.entry(layer).or_default().push(Instance {
                entity: e,
                transform,
                rgb,
            });
        }
        Ok(())
    }
}

// In the XY plane a negative extrusion reverses the object coordinate system's X axis.
fn ocs(z: f64) -> DAffine2 {
    DAffine2::from_scale(DVec2::new(if z < 0. { -1. } else { 1. }, 1.))
}

pub fn read(path: &Path, capacity: usize, cancelled: &AtomicBool) -> io::Result<Mesh> {
    let drawing =
        Drawing::load_file(path).map_err(|e| invalid(&format!("Cannot read DXF: {e}")))?;
    convert(drawing, capacity, cancelled)
}
fn convert(drawing: Drawing, capacity: usize, cancelled: &AtomicBool) -> io::Result<Mesh> {
    let drawing_units = units(drawing.header.default_drawing_units);
    let mut builder = MeshBuilder::with_capacity(capacity)?;
    let mut parts = Vec::new();
    let skipped;
    let hidden_layers;
    {
        let mut profiles = Profiles {
            blocks: drawing
                .blocks()
                .map(|b| (AsciiKey(&b.name), b))
                .collect(),
            colors: drawing
                .layers()
                .map(|l| (l.name.as_str(), color(l.color.index().unwrap_or(7))))
                .collect(),
            layers: BTreeMap::new(),
            skipped: 0,
            remaining: 2_000_000,
            cancelled,
        };
        for e in drawing.entities() {
            profiles.add(e, DAffine2::IDENTITY, "0", [0.; 3], 0)?
        }
        let off: HashSet<&str> = drawing
            .layers()
            .filter(|l| !l.is_layer_on)
            .map(|l| l.name.as_str())
            .collect();
        let mut hidden = Vec::new();
        for (name, items) in profiles.layers {
            let start = builder.vertices.len() as u32;
            let mut count = 0;
            for item in items {
                check_cancelled(cancelled)?;
                let mut pen = Pen {
                    builder: &mut builder,
                    transform: item.transform,
                    color: pack_color(Some(item.rgb)),
                };
                if pen.draw(&item.entity.specific)? {
                    count += 1
                } else {
                    profiles.skipped += 1
                }
            }
            let end = builder.vertices.len() as u32;
            if end > start {
                if off.contains(name) {
                    hidden.push(parts.len());
                }
                parts.push(Component {
                    name: name.into(),
                    path: name.into(),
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
        if hidden.len() == parts.len() {
            hidden.clear();
        }
        skipped = profiles.skipped;
        hidden_layers = hidden;
    }
    drop(drawing);
    let mut mesh = builder.build(drawing_units, cancelled, true)?;
    for part in &mut parts {
        part.update_bounds(&mesh)
    }
    mesh.hidden_layers = hidden_layers;
    mesh.components = parts;
    if skipped > 0 {
        mesh.properties
            .push(("Skipped entities".into(), skipped.to_string()))
    }
    Ok(mesh)
}

struct Pen<'a> {
    builder: &'a mut MeshBuilder,
    transform: DAffine2,
    color: [u16; 4],
}
impl Pen<'_> {
    fn transform_point(&self, p: DVec2) -> io::Result<DVec2> {
        let p = self.transform.transform_point2(p);
        if !p.is_finite() {
            return Err(invalid("Invalid DXF coordinates"));
        }
        Ok(p)
    }

    fn emit_segment(&mut self, a: DVec2, b: DVec2) -> io::Result<()> {
        if self.builder.vertices.len() >= 20_000_000 {
            return Err(invalid("DXF exceeds 10 million line segments"));
        }
        let normal = pack_normal(DVec3::Z);
        self.builder.vertex(a.extend(0.), normal, self.color)?;
        self.builder.vertex(b.extend(0.), normal, self.color)?;
        Ok(())
    }

    fn line(&mut self, a: DVec2, b: DVec2) -> io::Result<()> {
        if a == b {
            return Ok(());
        }
        let a = self.transform_point(a)?;
        let b = self.transform_point(b)?;
        self.emit_segment(a, b)
    }

    fn curve(&mut self, steps: usize, mut point: impl FnMut(f64) -> DVec2) -> io::Result<()> {
        let mut prev = point(0.);
        let mut prev_t = self.transform_point(prev)?;
        for i in 1..=steps {
            let p = point(i as f64 / steps as f64);
            if p != prev {
                let p_t = self.transform_point(p)?;
                self.emit_segment(prev_t, p_t)?;
                prev = p;
                prev_t = p_t;
            }
        }
        Ok(())
    }

    fn arc(&mut self, center: DVec2, x: DVec2, y: DVec2, start: f64, sweep: f64) -> io::Result<()> {
        let steps = (sweep.abs() / TAU * 128.).ceil().clamp(1., 128.) as usize;
        self.curve(steps, |t| {
            let (s, c) = (start + t * sweep).sin_cos();
            center + x * c + y * s
        })
    }

    fn poly(
        &mut self,
        mut points: impl Iterator<Item = (DVec2, f64)>,
        closed: bool,
    ) -> io::Result<()> {
        let Some(first) = points.next() else {
            return Ok(());
        };
        let (mut a, mut bulge) = first;
        let mut a_t = None;
        for (b, next) in points.chain(closed.then_some(first)) {
            if bulge.abs() < 1e-10 {
                if a != b {
                    let at = match a_t {
                        Some(t) => t,
                        None => self.transform_point(a)?,
                    };
                    let bt = self.transform_point(b)?;
                    self.emit_segment(at, bt)?;
                    a_t = Some(bt);
                }
            } else {
                // Bulge is tan(signed included angle / 4), including the closing edge.
                let center = (a + b) * 0.5 + (b - a).perp() * ((1. / bulge - bulge) * 0.25);
                let x = a - center;
                self.arc(center, x, x.perp(), 0., 4. * bulge.atan())?;
                a_t = None;
            }
            (a, bulge) = (b, next);
        }
        Ok(())
    }

    fn quad(&mut self, a: &Point, b: &Point, c: &Point, d: &Point) -> io::Result<()> {
        self.poly([a, b, c, d].into_iter().map(|p| (xy(p), 0.)), true)
    }

    fn draw(&mut self, e: &E) -> io::Result<bool> {
        match e {
            E::Line(l) => self.line(xy(&l.p1), xy(&l.p2))?,
            E::LwPolyline(p) => {
                self.transform *= ocs(p.extrusion_direction.z);
                self.poly(
                    p.vertices.iter().map(|v| (DVec2::new(v.x, v.y), v.bulge)),
                    p.is_closed(),
                )?
            }
            E::Polyline(p) if !p.is_3d_polygon_mesh() && !p.is_polyface_mesh() => {
                if !p.is_3d_polyline() {
                    self.transform *= ocs(p.normal.z)
                }
                self.poly(
                    p.vertices().map(|v| (xy(&v.location), v.bulge)),
                    p.is_closed(),
                )?
            }
            E::Circle(c) => {
                self.transform *= ocs(c.normal.z);
                self.arc(
                    xy(&c.center),
                    DVec2::X * c.radius,
                    DVec2::Y * c.radius,
                    0.,
                    TAU,
                )?
            }
            E::Arc(a) => {
                self.transform *= ocs(a.normal.z);
                self.arc(
                    xy(&a.center),
                    DVec2::X * a.radius,
                    DVec2::Y * a.radius,
                    a.start_angle.to_radians(),
                    sweep((a.end_angle - a.start_angle).to_radians()),
                )?
            }
            E::Ellipse(e) => {
                let x = DVec2::new(e.major_axis.x, e.major_axis.y);
                self.arc(
                    xy(&e.center),
                    x,
                    x.perp() * e.minor_axis_ratio * if e.normal.z < 0. { -1. } else { 1. },
                    e.start_parameter,
                    sweep(e.end_parameter - e.start_parameter),
                )?
            }
            E::Face3D(f) => self.quad(
                &f.first_corner,
                &f.second_corner,
                &f.third_corner,
                &f.fourth_corner,
            )?,
            E::Solid(s) => {
                self.transform *= ocs(s.extrusion_direction.z);
                self.quad(
                    &s.first_corner,
                    &s.second_corner,
                    &s.fourth_corner,
                    &s.third_corner,
                )?
            }
            E::Trace(s) => {
                self.transform *= ocs(s.extrusion_direction.z);
                self.quad(
                    &s.first_corner,
                    &s.second_corner,
                    &s.fourth_corner,
                    &s.third_corner,
                )?
            }
            E::Spline(s) => return self.spline(s),
            _ => return Ok(false),
        }
        Ok(true)
    }

    // Evaluate rational B-splines in homogeneous coordinates with de Boor's algorithm.
    fn spline(&mut self, s: &Spline) -> io::Result<bool> {
        let d = s.degree_of_curve as usize;
        let n = s.control_points.len();
        let k = &s.knot_values;
        let w = &s.weight_values;
        if !(1..=25).contains(&d)
            || n <= d
            || k.len() != n + d + 1
            || !k.is_sorted()
            || (!w.is_empty() && w.len() != n)
        {
            return Ok(false);
        }
        let mut p = [DVec3::ZERO; 26];
        for span in d..n {
            if k[span] == k[span + 1] {
                continue;
            }
            self.curve(if d == 1 { 1 } else { 24 }, |t| {
                let u = k[span] + (k[span + 1] - k[span]) * t;
                for (j, a) in p[..=d].iter_mut().enumerate() {
                    let i = span - d + j;
                    *a = xy(&s.control_points[i]).extend(1.) * w.get(i).copied().unwrap_or(1.)
                }
                for r in 1..=d {
                    for j in (r..=d).rev() {
                        let i = span - d + j;
                        p[j] = p[j - 1].lerp(p[j], (u - k[i]) / (k[i + d + 1 - r] - k[i]))
                    }
                }
                p[d].truncate() / p[d].z
            })?;
        }
        Ok(true)
    }
}
fn sweep(angle: f64) -> f64 {
    let a = angle.rem_euclid(TAU);
    if a == 0. { TAU } else { a }
}

#[test]
fn nested_array_scales_in_parent_axes_and_inherits_layer() {
    use dxf::{
        Block,
        entities::{Insert, Line},
    };
    let mut drawing = Drawing::new();
    let mut slot = Block {
        name: "slot".into(),
        base_point: Point::new(1., 1., 0.),
        ..Default::default()
    };
    slot.entities.push(Entity::new(E::Line(Line::new(
        Point::new(1., 1., 0.),
        Point::new(4., 1., 0.),
    ))));
    drawing.add_block(slot);
    let mut bracket = Block {
        name: "bracket".into(),
        ..Default::default()
    };
    bracket.entities.push(Entity::new(E::Insert(Insert {
        name: "slot".into(),
        rotation: 90.,
        ..Default::default()
    })));
    drawing.add_block(bracket);
    let mut array = Entity::new(E::Insert(Insert {
        name: "bracket".into(),
        x_scale_factor: 2.,
        column_count: 3,
        column_spacing: 20.,
        ..Default::default()
    }));
    array.common.layer = "CUT".into();
    drawing.add_entity(array);
    // The 3-unit horizontal slot rotates into Y before its parent scales X.
    let mesh = convert(drawing, 0, &false.into()).unwrap();
    assert_eq!(mesh.components[0].name, "CUT");
    assert_eq!(mesh.info.segments, 3);
    assert_eq!(mesh.info.dimensions, [40., 3., 0.]);
}

#[test]
fn closing_bulge_preserves_signed_semicircle() {
    use dxf::entities::LwPolyline;
    let mut drawing = Drawing::new();
    let mut p = LwPolyline::default();
    p.set_is_closed(true);
    p.vertices.push(Default::default());
    p.vertices.push(Default::default());
    p.vertices[1].x = 10.;
    p.vertices[1].bulge = -1.;
    drawing.add_entity(Entity::new(E::LwPolyline(p)));
    let mesh = convert(drawing, 0, &false.into()).unwrap();
    assert_eq!(mesh.info.dimensions, [10., 5., 0.]);
    assert!(mesh.vertices[0].position[1] > 0.);
}
