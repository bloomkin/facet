use std::ops::Range;

pub struct Component {
    pub name: String,
    pub path: String,
    pub details: Vec<(String, String)>,
    pub indices: Range<u32>,
    pub vertices: Range<u32>,
}

#[derive(Default)]
pub struct Inspection {
    pub selected: Option<usize>,
    pub hidden: Vec<bool>,
    pub collapsed: std::collections::HashSet<String>,
}

impl Inspection {
    pub fn visible(&self, index: usize) -> bool {
        !self.hidden.get(index).copied().unwrap_or(false)
    }

    pub fn draw(
        &self,
        count: u32,
        range: impl Fn(usize) -> Range<u32>,
        mut draw: impl FnMut(Range<u32>),
    ) {
        let mut start = 0;
        for (i, &hidden) in self.hidden.iter().enumerate() {
            if hidden {
                let skip = range(i);
                if start < skip.start {
                    draw(start..skip.start);
                }
                start = skip.end;
            }
        }
        if start < count {
            draw(start..count);
        }
    }
}

#[test]
fn hidden_instances_are_skipped_by_drawing_and_picking() {
    use crate::mesh::{MeshBuilder, Units};
    use glam::Vec3;
    let mut builder = MeshBuilder::with_capacity(0).unwrap();
    let mut parts = Vec::new();
    for i in 0..4 {
        let z = i as f64;
        builder
            .triangle([[-1., -1., z], [1., -1., z], [0., 1., z]])
            .unwrap();
        parts.push(Component {
            name: format!("Plate-{i}"),
            path: String::new(),
            details: vec![],
            indices: i * 3..i * 3 + 3,
            vertices: i * 3..i * 3 + 3,
        });
    }
    let mut mesh = builder.finish(Units::Millimeters, &false.into()).unwrap();
    mesh.components = parts;
    let state = Inspection {
        hidden: vec![true, false, false, true],
        ..Default::default()
    };
    let mut draws = Vec::new();
    state.draw(
        12,
        |i| mesh.components[i].indices.clone(),
        |range| draws.push(range),
    );
    assert_eq!(draws, vec![3..9]);
    let hit = mesh.pick_visible(Vec3::Z * 2., -Vec3::Z, &state).unwrap();
    assert_eq!(mesh.component_at(hit.triangle), 2);
}
