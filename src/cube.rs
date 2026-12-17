use crate::{
    Viewer,
    camera::{Camera, View},
};
use glam::{Vec2, Vec3, Vec3Swizzles};
use rune::{Color, Cursor, El, LineCap, Phase, Shape, TextStyle, canvas, el, text};

const SIZE: f32 = 120.0;
const HALF_EDGE: f32 = 33.0;
const FACES: [(View, &str); 6] = [
    (View::Front, "Front"),
    (View::Back, "Back"),
    (View::Left, "Left"),
    (View::Right, "Right"),
    (View::Top, "Top"),
    (View::Bottom, "Bottom"),
];

fn project(camera: &Camera, p: Vec3) -> Vec2 {
    Vec2::splat(SIZE / 2.0) + Vec2::new(camera.right().dot(p), -camera.up().dot(p)) * HALF_EDGE
}

fn corners(normal: Vec3) -> [Vec3; 4] {
    let u = normal.yzx();
    let v = normal.zxy();
    [
        normal - u - v,
        normal + u - v,
        normal + u + v,
        normal - u + v,
    ]
}

// Intersect the pointer's orthographic ray with the visible faces. Corners
// get a wider screen-space target so they remain usable at oblique angles.
fn hit(camera: &Camera, pointer: Vec2) -> Option<Vec3> {
    let offset = (pointer - SIZE / 2.0) / HALF_EDGE;
    let origin = camera.right() * offset.x - camera.up() * offset.y;
    let mut best = 9.0;
    let mut result = None;
    for (view, _) in FACES {
        let normal = view.direction();
        let facing = normal.dot(camera.back());
        if facing <= 0.0 {
            continue;
        }
        let p = origin + camera.back() * ((1.0 - origin.dot(normal)) / facing);
        if p.abs().max_element() <= 1.0001 {
            result.get_or_insert(normal);
        }
        for corner in corners(normal) {
            let distance = pointer.distance(project(camera, corner));
            if distance < best {
                best = distance;
                result = Some(corner);
            }
        }
    }
    result
}

pub fn view(viewer: &Viewer, dark: bool) -> El {
    let camera = &viewer.camera;
    let ink = Color::srgb(if dark { 0xf4f1f7 } else { 0x2b2532 });
    let accent = Color::srgb(if dark { 0xff96c7 } else { 0xae2364 });
    let mut shape = Shape::new();
    let mut labels = el().size(SIZE, SIZE).absolute(0.0, 0.0);
    for (view, name) in FACES {
        let normal = view.direction();
        let facing = normal.dot(camera.back());
        if facing <= 0.0 {
            continue;
        }
        let points = corners(normal).map(|p| project(camera, p).to_array());
        let hover = viewer.cube_hover == Some(normal);
        let mut fill = Color::srgb(match (dark, normal.abs()) {
            (true, Vec3::Z) => 0x544e60,
            (true, Vec3::X) => 0x322e3b,
            (true, _) => 0x423d4d,
            (false, Vec3::Z) => 0xfaf9fc,
            (false, Vec3::X) => 0xcac5d4,
            (false, _) => 0xe7e3ed,
        });
        if hover {
            fill = fill.mix(accent, 0.24);
        }
        shape = shape.fill(points, fill).stroke_with(
            points,
            true,
            1.0,
            LineCap::Round,
            ink.alpha(0.45),
        );
        if facing > 0.4 {
            let center = project(camera, normal);
            labels = labels.child(
                el().absolute(center.x - 24., center.y - 8.)
                    .size(48., 16.)
                    .center()
                    .child(text(name).font(TextStyle::new(10., 650.)).color(ink)),
            );
        }
    }
    if let Some(corner) = viewer.cube_hover.filter(|p| p.length_squared() > 1.0) {
        let p = project(camera, corner);
        labels = labels.child(
            el().absolute(p.x - 5., p.y - 5.)
                .size(10., 10.)
                .radius(5.)
                .fill(accent),
        );
    }
    el().key("orientation-cube")
        .size(SIZE, SIZE)
        .pin(None, Some(12.), Some(12.), None)
        .cursor(Cursor::Pointer)
        .child(canvas(shape).size(SIZE, SIZE))
        .child(labels)
        .on_pointer_move_local(|viewer: &mut Viewer, event, _| {
            viewer.cube_hover = hit(&viewer.camera, Vec2::new(event.x, event.y));
        })
        .on_hover_change(|viewer: &mut Viewer, inside, _| {
            if !inside {
                viewer.cube_hover = None;
            }
        })
        .on_drag(|viewer: &mut Viewer, drag, tx| {
            if drag.cancelled() {
                return;
            }
            if crate::toolbar::dismiss(viewer) {
                tx.instant();
            }
            if drag.data == 0.0 && drag.dx.hypot(drag.dy) < 4.0 {
                if drag.phase == Phase::Up
                    && let Some(direction) =
                        hit(&viewer.camera, Vec2::new(drag.start_x, drag.start_y))
                {
                    tx.instant();
                    viewer.camera.face(direction);
                    viewer.cube_hover = None;
                }
                return;
            }
            drag.data = 1.0;
            let [x, y] = drag.data_xy();
            viewer
                .camera
                .orbit((drag.dx - x) / (SIZE * 2.0), (drag.dy - y) / (SIZE * 2.0));
            drag.set_data_xy([drag.dx, drag.dy]);
            viewer.cube_hover = None;
        })
}
