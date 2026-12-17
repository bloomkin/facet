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
        viewer.document.as_ref()?.mesh.pick(origin, direction)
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
    drag_pivot: Option<Vec3>,
    scroll_pivot: Option<Vec3>,
    pinch_pivot: Option<Vec3>,
}

impl State {
    pub fn clear_pointer(&mut self) {
        self.inside = false;
    }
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
    Zoom(f32),
}

impl Motion {
    fn apply(
        self,
        viewer: &mut Viewer,
        cursor: Cursor,
        phase: GesturePhase,
        pivot: &mut Option<Vec3>,
    ) {
        if phase == GesturePhase::Began {
            viewer.camera.stop();
            *pivot = match self {
                Self::Pan(_) => None,
                Self::Orbit(_) => Some(cursor.pivot(viewer, false)),
                Self::Zoom(_) => Some(cursor.pivot(viewer, true)),
            };
        }
        // Unphased wheel notches each use the current cursor position.
        let anchor = if phase == GesturePhase::Ended {
            pivot.take()
        } else {
            *pivot
        };
        match self {
            Self::Pan(delta) if delta != Vec2::ZERO => viewer.camera.pan(delta.x, delta.y),
            Self::Orbit(delta) if delta != Vec2::ZERO => {
                let pivot = anchor.unwrap_or_else(|| cursor.pivot(viewer, false));
                let was_ortho = viewer.camera.orthographic;
                viewer.camera.orbit_at(delta.x, delta.y, pivot);
                if viewer.camera.orthographic != was_ortho {
                    macos::refresh(viewer);
                }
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
        .pointer_buttons([PointerButton::Secondary, PointerButton::Middle])
        .on_drag(move |viewer: &mut Viewer, drag, tx| {
            if drag.cancelled() {
                return;
            }
            let point = Vec2::new(drag.start_x, drag.start_y);
            if cube::contains(point, window) {
                return;
            }
            tx.instant();
            if drag.phase == Phase::Down {
                toolbar::dismiss(viewer);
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
            let mut pivot = viewer.navigation.drag_pivot;
            motion.apply(viewer, Cursor { point, size }, phase, &mut pivot);
            viewer.navigation.drag_pivot = pivot;
        })
        .on_wheel(move |viewer: &mut Viewer, event, tx| {
            let point = Vec2::new(event.x, event.y);
            if event.cancelled || cube::contains(point, window) {
                viewer.navigation.scroll_pivot = None;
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
            let mut pivot = viewer.navigation.scroll_pivot;
            motion.apply(viewer, Cursor { point, size }, event.phase, &mut pivot);
            viewer.navigation.scroll_pivot = pivot;
            true
        })
        .on_magnify(move |viewer: &mut Viewer, event, tx| {
            let point = Vec2::new(event.x, event.y);
            if event.cancelled || cube::contains(point, window) {
                viewer.navigation.pinch_pivot = None;
                return false;
            }
            tx.instant();
            let mut pivot = viewer.navigation.pinch_pivot;
            Motion::Zoom(1.0 + event.delta).apply(
                viewer,
                Cursor { point, size },
                event.phase,
                &mut pivot,
            );
            viewer.navigation.pinch_pivot = pivot;
            true
        })
}
