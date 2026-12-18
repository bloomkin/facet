use crate::{Viewer, cube, macos, mesh::Hit, toolbar};
use glam::{Vec2, Vec3};
use rune::{Cx, El, GesturePhase, Phase, PointerButton, el};

#[derive(Clone, Copy)]
struct Cursor {
    point: Vec2,
    size: Vec2,
}

impl Cursor {
    fn hit(self, viewer: &Viewer) -> Option<Hit> {
        let (origin, direction) = viewer.camera.ray(self.point, self.size);
        let doc = viewer.document.as_ref()?;
        doc.mesh.pick_visible(origin, direction, &doc.inspection)
    }

    fn pivot(self, viewer: &Viewer, zoom: bool) -> Vec3 {
        if let Some(hit) = self.hit(viewer) {
            hit.point
        } else if zoom {
            viewer.camera.target_plane(self.point, self.size)
        } else {
            viewer.camera.target()
        }
    }
}

#[derive(Default)]
pub struct State {
    inside: bool,
    pivots: [Option<Vec3>; 4],
}

#[derive(Clone, Copy)]
enum Gesture {
    Drag,
    Wheel,
    Pinch,
    Twist,
}

pub fn align(viewer: &mut Viewer, menu: bool) -> bool {
    if !menu && !viewer.navigation.inside {
        return false;
    }
    macos::pointer::find(menu, |point, window| {
        let size = window - Vec2::Y * toolbar::BOTTOM_INSET;
        !cube::contains(point, window) && align_at(viewer, Cursor { point, size })
    })
}

fn align_at(viewer: &mut Viewer, cursor: Cursor) -> bool {
    let Some(hit) = cursor.hit(viewer) else {
        return false;
    };
    let doc = viewer.document.as_ref().unwrap();
    let mesh = doc.mesh.clone();
    let revision = doc.revision;
    viewer.camera.stop();
    let request = viewer.camera.revision;
    let handle = viewer.handle.clone();
    // A flat STL patch can span thousands of triangles. Keep picking immediate,
    // but walk the connected surface on the model workers.
    crate::reload::WORKERS.spawn(move || {
        let fit = crate::Camera::face_fit(hit.normal, mesh.face_points(hit), cursor.size);
        if let Some(fit) = fit {
            handle.update_if(move |viewer, tx| {
                if viewer.camera.revision != request
                    || !viewer
                        .document
                        .as_ref()
                        .is_some_and(|doc| doc.revision == revision)
                {
                    return false;
                }
                viewer.camera.align(fit);
                tx.instant();
                macos::refresh(viewer);
                true
            });
        }
    });
    toolbar::dismiss(viewer);
    true
}

#[derive(Clone, Copy)]
enum Motion {
    Pan(Vec2),
    Orbit(Vec2),
    Roll(f32),
    Zoom(f32),
}

impl Motion {
    fn apply(self, viewer: &mut Viewer, cursor: Cursor, phase: GesturePhase, gesture: Gesture) {
        if phase == GesturePhase::Began {
            viewer.camera.stop();
            viewer.navigation.pivots[gesture as usize] = match self {
                Self::Pan(_) => None,
                Self::Orbit(_) | Self::Roll(_) => Some(cursor.pivot(viewer, false)),
                Self::Zoom(_) => Some(cursor.pivot(viewer, true)),
            };
        }
        // Unphased wheel notches each use the current cursor position.
        let pivot = &mut viewer.navigation.pivots[gesture as usize];
        let anchor = if phase == GesturePhase::Ended {
            pivot.take()
        } else {
            *pivot
        };
        match self {
            Self::Pan(delta) if delta != Vec2::ZERO => viewer.camera.pan(delta.x, delta.y),
            Self::Orbit(delta) if delta != Vec2::ZERO => {
                let pivot = anchor.unwrap_or_else(|| cursor.pivot(viewer, false));
                if viewer.camera.orbit_at(delta.x, delta.y, pivot) {
                    macos::refresh(viewer);
                }
            }
            Self::Roll(angle) if angle != 0. => {
                let pivot = anchor.unwrap_or_else(|| cursor.pivot(viewer, false));
                viewer.camera.roll_at(angle, pivot);
            }
            Self::Zoom(factor) if factor != 1.0 => {
                let pivot = anchor.unwrap_or_else(|| cursor.pivot(viewer, true));
                viewer.camera.zoom_at(factor, pivot);
            }
            _ => return,
        }
        toolbar::dismiss(viewer);
    }
}

pub fn viewport(cx: &Cx<Viewer>) -> El {
    let window = Vec2::from(cx.window_size());
    let size = (window - Vec2::Y * toolbar::BOTTOM_INSET).max(Vec2::ONE);
    let span = size.min_element();
    el().w_full()
        .h_full()
        .key("viewport")
        .on_hover_change(|viewer: &mut Viewer, inside, tx| {
            viewer.navigation.inside = inside;
            tx.live_only();
        })
        .pointer_buttons([
            PointerButton::Primary,
            PointerButton::Secondary,
            PointerButton::Middle,
        ])
        .on_drag(move |viewer: &mut Viewer, drag, tx| {
            let point = Vec2::new(drag.start_x, drag.start_y);
            if drag.cancelled() || cube::contains(point, window) {
                viewer.navigation.pivots[Gesture::Drag as usize] = None;
                return;
            }
            tx.instant();
            if drag.phase == Phase::Down {
                toolbar::dismiss(viewer);
            }
            if tx.button() == PointerButton::Primary {
                if drag.phase == Phase::Up
                    && drag.dx.hypot(drag.dy) < 4.
                    && viewer
                        .document
                        .as_ref()
                        .is_some_and(|doc| !doc.mesh.components.is_empty())
                {
                    let hit = Cursor { point, size }.hit(viewer);
                    let doc = viewer.document.as_mut().unwrap();

                    doc.inspection.selected = hit.map(|h| doc.mesh.component_at(h.triangle));
                    if let Some(i) = doc.inspection.selected {
                        let path = &doc.mesh.components[i].path;
                        doc.inspection
                            .collapsed
                            .retain(|group| !path.starts_with(group.as_str()));
                        viewer.toolbar.panel = Some(toolbar::Panel::Info);
                        tx.scroll_to_instant("component-details", 0., 0.);
                        tx.scroll_into_view(format!("component-{i}"));
                    }
                    macos::refresh(viewer);
                }
                return;
            }
            let pan = match tx.button() {
                PointerButton::Secondary => drag.press_mods().shift,
                PointerButton::Middle => true,
                _ => return,
            };
            let travel = Vec2::new(drag.dx, drag.dy);
            let delta = (travel - Vec2::from(drag.data_xy())) / span;
            drag.set_data_xy(travel.to_array());
            let motion = if pan {
                Motion::Pan(delta)
            } else {
                Motion::Orbit(delta)
            };
            let phase = match drag.phase {
                Phase::Down => GesturePhase::Began,
                Phase::Move => GesturePhase::Moved,
                Phase::Up => GesturePhase::Ended,
            };
            motion.apply(viewer, Cursor { point, size }, phase, Gesture::Drag);
        })
        .on_wheel(move |viewer: &mut Viewer, event, tx| {
            let point = Vec2::new(event.x, event.y);
            if event.cancelled || cube::contains(point, window) {
                viewer.navigation.pivots[Gesture::Wheel as usize] = None;
                return false;
            }
            tx.instant();
            let delta = Vec2::new(event.dx, event.dy) / span;
            let motion = if !event.precise || event.mods.ctrl {
                let ticks = event.ticks.unwrap_or(event.dy / 40.0);
                Motion::Zoom((ticks * 0.12).exp())
            } else if event.mods.shift {
                Motion::Pan(delta)
            } else {
                Motion::Orbit(delta)
            };
            motion.apply(viewer, Cursor { point, size }, event.phase, Gesture::Wheel);
            true
        })
        .on_rotate(move |viewer: &mut Viewer, event, tx| {
            let point = Vec2::new(event.x, event.y);
            if event.cancelled || cube::contains(point, window) {
                viewer.navigation.pivots[Gesture::Twist as usize] = None;
                return false;
            }
            tx.instant();
            Motion::Roll(event.degrees.to_radians()).apply(
                viewer,
                Cursor { point, size },
                event.phase,
                Gesture::Twist,
            );
            true
        })
        .on_magnify(move |viewer: &mut Viewer, event, tx| {
            let point = Vec2::new(event.x, event.y);
            if event.cancelled || cube::contains(point, window) {
                viewer.navigation.pivots[Gesture::Pinch as usize] = None;
                return false;
            }
            tx.instant();
            let factor = (1.0 + event.delta).max(f32::EPSILON);
            Motion::Zoom(factor).apply(viewer, Cursor { point, size }, event.phase, Gesture::Pinch);
            true
        })
}
