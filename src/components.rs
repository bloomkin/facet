use std::ops::Range;

pub struct Component {
    pub name: String,
    pub path: String,
    pub details: Vec<(String, String)>,
    pub indices: Range<u32>,
    pub vertices: Range<u32>,
    pub bounds: [glam::Vec3; 2],
}

#[derive(Default)]
pub struct Inspection {
    pub selected: Option<usize>,
    hidden: std::collections::BTreeSet<usize>,
    pub isolated: Option<usize>,
    pub collapsed: std::collections::HashSet<String>,
}

impl Inspection {
    pub fn visible(&self, index: usize) -> bool {
        self.isolated
            .map_or_else(|| !self.hidden.contains(&index), |only| only == index)
    }

    pub fn filtered(&self) -> bool {
        self.isolated.is_some() || !self.hidden.is_empty()
    }

    pub fn hidden(&self) -> impl ExactSizeIterator<Item = usize> + '_ {
        self.hidden.iter().copied()
    }

    pub fn toggle_row(&mut self, i: usize) {
        if !self.hidden.remove(&i) {
            self.hidden.insert(i);
        }
    }

    pub fn show_all(&mut self) {
        self.hidden.clear();
        self.isolated = None;
    }

    pub fn toggle_isolation(&mut self) {
        self.isolated = self.selected.filter(|i| Some(*i) != self.isolated);
    }

    pub fn can_toggle_hidden(&self, count: usize) -> bool {
        self.selected.is_some_and(|i| {
            !self.visible(i) || self.hidden.len() + 1 < count || self.hidden.contains(&i)
        })
    }

    pub fn toggle_hidden(&mut self, count: usize) {
        if !self.can_toggle_hidden(count) {
            return;
        }
        let i = self.selected.unwrap();
        // Leave isolation before hiding its only visible part. Keep earlier hides.
        if self.visible(i) {
            self.hidden.insert(i);
        } else {
            self.hidden.remove(&i);
        }
        self.isolated = None;
    }

    pub fn draw(
        &self,
        count: u32,
        range: impl Fn(usize) -> Range<u32>,
        mut draw: impl FnMut(Range<u32>),
    ) {
        if let Some(i) = self.isolated {
            draw(range(i));
            return;
        }
        let mut start = 0;
        for &i in &self.hidden {
            let skip = range(i);
            if start < skip.start {
                draw(start..skip.start);
            }
            start = skip.end;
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
            bounds: Default::default(),
        });
    }
    let mut mesh = builder.finish(Units::Millimeters, &false.into()).unwrap();
    mesh.components = parts;
    let state = Inspection {
        hidden: [0, 3].into(),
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

#[test]
fn isolation_preserves_hides_and_never_leaves_an_empty_model() {
    let mut state = Inspection {
        selected: Some(0),
        ..Default::default()
    };
    state.toggle_hidden(3);
    assert!(!state.visible(0));
    state.toggle_hidden(3);
    assert!(state.visible(0));
    state.toggle_hidden(3);
    state.selected = Some(1);
    state.toggle_isolation();
    assert!(!state.visible(2));
    state.toggle_isolation();
    assert!(!state.visible(0) && state.visible(2));
    state.toggle_isolation();
    state.toggle_hidden(3);
    assert!(!state.visible(1) && state.visible(2));
    state.selected = Some(2);
    state.toggle_hidden(3);
    assert!(state.visible(2));
    state.show_all();
    assert!(!state.filtered());
}
