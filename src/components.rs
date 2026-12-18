use crate::mesh::Mesh;
use glam::Vec3;
use std::{collections::BTreeSet, ops::Range};

pub struct Component {
    pub name: String,
    pub path: String,
    pub details: Vec<(String, String)>,
    pub indices: Range<u32>,
    pub vertices: Range<u32>,
    pub bounds: [Vec3; 2],
}

impl Component {
    fn points<'a>(&self, mesh: &'a Mesh) -> impl Iterator<Item = Vec3> + use<'a> {
        mesh.vertices[self.vertices.start as usize..self.vertices.end as usize]
            .iter()
            .map(|v| Vec3::from(v.position))
    }

    pub fn update_bounds(&mut self, mesh: &Mesh) {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = -min;
        for p in self.points(mesh) {
            min = min.min(p);
            max = max.max(p);
        }
        self.bounds = [min, max];
    }
}

#[derive(Default)]
pub struct Inspection {
    pub selected: BTreeSet<usize>,
    hidden: BTreeSet<usize>,
    pub isolated: BTreeSet<usize>,
    pub collapsed: std::collections::HashSet<String>,
}

#[derive(PartialEq)]
pub enum VisibilityAction {
    Hide,
    Show,
}

impl Inspection {
    pub fn select(&mut self, hit: Option<usize>, extend: bool) {
        if !extend {
            self.selected.clear();
        }
        if let Some(i) = hit
            && !self.selected.insert(i)
        {
            self.selected.remove(&i);
        }
    }

    pub fn single_selection(&self) -> Option<usize> {
        self.selected
            .first()
            .copied()
            .filter(|_| self.selected.len() == 1)
    }

    pub fn visible(&self, index: usize) -> bool {
        if self.isolated.is_empty() {
            !self.hidden.contains(&index)
        } else {
            self.isolated.contains(&index)
        }
    }

    pub fn filtered(&self) -> bool {
        !self.isolated.is_empty() || !self.hidden.is_empty()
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
        self.isolated.clear();
    }

    pub fn toggle_isolation(&mut self) {
        if self.isolated == self.selected {
            self.isolated.clear();
        } else {
            self.isolated.clone_from(&self.selected);
        }
    }

    // Mixed selections hide together, unless doing so would empty the view.
    pub fn visibility_action(&self, count: usize) -> Option<VisibilityAction> {
        if self.selected.is_empty() {
            return None;
        }
        if self.selected.iter().any(|&i| self.visible(i))
            && self.hidden.union(&self.selected).count() < count
        {
            Some(VisibilityAction::Hide)
        } else if self.selected.iter().any(|&i| !self.visible(i)) {
            Some(VisibilityAction::Show)
        } else {
            None
        }
    }

    pub fn toggle_hidden(&mut self, count: usize) {
        match self.visibility_action(count) {
            Some(VisibilityAction::Hide) => self.hidden.extend(&self.selected),
            Some(VisibilityAction::Show) => self.hidden.retain(|i| !self.selected.contains(i)),
            None => return,
        }
        self.isolated.clear();
    }

    pub fn fit_sphere(&self, mesh: &Mesh) -> (Vec3, f32) {
        // The entire mesh is already normalized to a unit sphere.
        if !self.filtered() {
            return (Vec3::ZERO, 1.);
        }
        let visible = mesh
            .components
            .iter()
            .enumerate()
            .filter(|(i, _)| self.visible(*i))
            .map(|(_, part)| part);
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = -min;
        for part in visible.clone() {
            min = min.min(part.bounds[0]);
            max = max.max(part.bounds[1]);
        }
        let center = (min + max) * 0.5;
        // Match the initial framing without counting empty corners of the box.
        let radius = visible
            .flat_map(|part| part.points(mesh))
            .map(|p| p.distance_squared(center))
            .fold(0., f32::max)
            .sqrt();
        (center, radius)
    }

    pub fn draw(
        &self,
        count: u32,
        range: impl Fn(usize) -> Range<u32>,
        mut draw: impl FnMut(Range<u32>, Range<u32>),
    ) {
        // Metal's instance ID carries the highlight bit for each draw. Keep
        // unselected geometry in contiguous runs and leave vertex data untouched.
        if !self.isolated.is_empty() {
            for &i in &self.isolated {
                let highlight = u32::from(self.selected.contains(&i));
                draw(range(i), highlight..highlight + 1);
            }
            return;
        }
        let mut start = 0;
        for &i in self.hidden.union(&self.selected) {
            let part = range(i);
            if start < part.start {
                draw(start..part.start, 0..1);
            }
            start = part.end;
            if !self.hidden.contains(&i) {
                draw(part, 1..2);
            }
        }
        if start < count {
            draw(start..count, 0..1);
        }
    }
}

#[test]
fn drawing_picking_and_fit_use_the_same_visible_instances() {
    use crate::mesh::{MeshBuilder, Units};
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
    for part in &mut parts {
        part.update_bounds(&mesh);
    }
    mesh.components = parts;
    let mut state = Inspection {
        hidden: [0, 3].into(),
        ..Default::default()
    };
    let mut draws = Vec::new();
    state.draw(
        12,
        |i| mesh.components[i].indices.clone(),
        |range, _| draws.push(range),
    );
    assert_eq!(draws, vec![3..9]);
    let hit = mesh.pick_visible(Vec3::Z * 2., -Vec3::Z, &state).unwrap();
    assert_eq!(mesh.component_at(hit.triangle), 2);
    let (center, radius) = state.fit_sphere(&mesh);
    assert_eq!(center, Vec3::ZERO);
    assert!(radius < 1.);
    state.isolated.insert(2);
    let (isolated, smaller) = state.fit_sphere(&mesh);
    assert!(smaller < radius);
    assert!(isolated.abs_diff_eq(hit.point, 1e-5));
    state.show_all();
    assert_eq!(state.fit_sphere(&mesh), (Vec3::ZERO, 1.));
}

#[test]
fn isolation_preserves_hides_and_never_leaves_an_empty_model() {
    let mut state = Inspection {
        selected: [0].into(),
        ..Default::default()
    };
    state.toggle_hidden(3);
    assert!(!state.visible(0));
    state.toggle_hidden(3);
    assert!(state.visible(0));
    state.toggle_hidden(3);
    state.select(Some(1), false);
    state.toggle_isolation();
    assert!(!state.visible(2));
    state.toggle_isolation();
    assert!(!state.visible(0) && state.visible(2));
    state.toggle_isolation();
    state.toggle_hidden(3);
    assert!(!state.visible(1) && state.visible(2));
    state.select(Some(2), false);
    state.toggle_hidden(3);
    assert!(state.visible(2));
    state.show_all();
    assert!(!state.filtered());
}

#[test]
fn shift_selection_and_isolation_keep_independent_groups() {
    let mut state = Inspection::default();
    state.select(Some(1), false);
    state.select(Some(3), true);
    state.select(Some(2), true);
    state.select(Some(2), true);
    let draws = |state: &Inspection| {
        let mut result = Vec::new();
        state.draw(
            15,
            |i| i as u32 * 3..i as u32 * 3 + 3,
            |range, instances| result.push((range, instances.start)),
        );
        result
    };
    assert_eq!(
        draws(&state),
        [(0..3, 0), (3..6, 1), (6..9, 0), (9..12, 1), (12..15, 0)]
    );
    state.toggle_hidden(5);
    assert_eq!(draws(&state), [(0..3, 0), (6..9, 0), (12..15, 0)]);
    state.toggle_hidden(5);
    state.toggle_isolation();
    state.select(Some(1), false);
    assert_eq!(draws(&state), [(3..6, 1), (9..12, 0)]);
    state.select(Some(3), true);
    state.toggle_isolation();
    assert!(!state.filtered());
}
