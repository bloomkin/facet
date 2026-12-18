use super::*;
use std::time::Duration;

fn screen(camera: &Camera, size: Vec2, world: Vec3) -> Vec2 {
    let point = camera
        .view_projection(size.x / size.y)
        .project_point3(world);
    (Vec2::new(point.x, -point.y) + Vec2::ONE) * size * 0.5
}

#[test]
fn ray_zoom_and_orbit_agree_even_during_projection_changes() {
    let mut camera = Camera::default();
    camera.orbit_at(0.1, 0.1, camera.eye());
    assert!(camera.view_projection(1.).is_finite());
    for size in [Vec2::new(900., 500.), Vec2::new(480., 720.)] {
        let pointer = size * Vec2::new(0.65, 0.3);
        for elapsed in [0, 100, 300] {
            let mut camera = Camera::default();
            camera.toggle_projection();
            camera.advance(
                camera.projection.as_ref().unwrap().start + Duration::from_millis(elapsed),
            );
            let (origin, ray) = camera.ray(pointer, size);
            let depth = (camera.eye() - origin).dot(camera.back());
            assert!((depth - Camera::NEAR).abs() < 1e-5);
            let pivot = origin + ray * 3.4;
            let fallback = camera.target_plane(pointer, size);
            for point in [pivot, fallback] {
                assert!(screen(&camera, size, point).abs_diff_eq(pointer, 0.001));
            }
            camera.zoom_at(2.5, pivot);
            camera.orbit_at(0.2, -0.3, pivot);
            assert!(screen(&camera, size, pivot).abs_diff_eq(pointer, 0.001));
            camera.finish_animation();
            assert!(screen(&camera, size, pivot).abs_diff_eq(pointer, 0.001));
        }
    }
}

#[test]
fn face_fit_preserves_manual_projection_and_free_orbit_restores_perspective() {
    let size = Vec2::new(900., 500.);
    for manual in [false, true] {
        let mut camera = Camera::default();
        if manual {
            camera.toggle_projection();
        }
        let center = Vec3::new(0.1, 0.3, 0.4);
        let half = Vec3::new(0.8, 0.1, 0.);
        camera.align(
            Camera::face_fit(Vec3::Z, [center - half, center + half].into_iter(), size).unwrap(),
        );
        camera.finish_animation();
        assert_eq!(camera.back(), Vec3::Z);
        assert!(camera.orthographic);
        let edge = screen(&camera, size, center + half);
        assert!((edge.x - size.x * (0.5 + 0.5 / 1.1)).abs() < 0.001);
        assert!(screen(&camera, size, center).abs_diff_eq(size * 0.5, 0.001));
        camera.pan(0.1, 0.2);
        camera.zoom_at(1.5, center);
        let before = camera.pose.scale;
        let tiny = half * 0.001;
        camera.align(
            Camera::face_fit(Vec3::Z, [center - tiny, center + tiny].into_iter(), size).unwrap(),
        );
        camera.finish_animation();
        assert!((before / camera.pose.scale - 3.0).abs() < 1e-5);
        assert!(camera.orthographic);
        camera.orbit(0.1, -0.1);
        camera.finish_animation();
        assert_eq!(camera.orthographic, manual);
    }
}

#[test]
fn interrupt_then_snap_to_opposite_pole_without_losing_fit_or_orientation() {
    let mut camera = Camera::default();
    camera.set_view(View::Top);
    camera.finish_animation();
    camera.set_view(View::Bottom);
    let start = camera.motion.as_ref().unwrap().start;
    assert!(camera.advance(start + Duration::from_millis(125)));
    assert!(camera.back().abs_diff_eq(-Vec3::Y, 1e-5));
    camera.pan(0.1, 0.2);
    assert!(!camera.advance(start + Duration::from_secs(1)));
    assert!(camera.back().abs_diff_eq(-Vec3::Y, 1e-5));
    camera.set_view(View::Bottom);
    assert!(!camera.advance(Instant::now() + Duration::from_secs(1)));
    camera.fit((Vec3::ZERO, 1.));
    camera.finish_animation();
    assert_eq!(camera.back(), -Vec3::Z);
    assert_eq!(camera.right(), Vec3::X);
    assert_eq!(camera.target(), Vec3::ZERO);
    assert!(camera.view_projection(1.).is_finite());
}

#[test]
fn turntable_crosses_both_poles_without_rolling() {
    let mut camera = Camera::default();
    camera.set_view(View::Front);
    camera.finish_animation();
    for direction in [Vec3::Z, Vec3::Y, -Vec3::Z, -Vec3::Y] {
        for _ in 0..32 {
            camera.orbit(0., 1. / 128.);
        }
        assert!(camera.back().abs_diff_eq(direction, 1e-5));
        assert!(camera.right().abs_diff_eq(Vec3::X, 1e-5));
        // Fit must preserve the current orientation throughout its animation.
        camera.fit((Vec3::ZERO, 1.));
        let start = camera.motion.as_ref().unwrap().start;
        camera.advance(start + Duration::from_millis(125));
        assert!(camera.back().abs_diff_eq(direction, 1e-5));
        camera.orbit(0.25, 0.);
        if direction.z == 0. {
            assert!(camera.back().abs_diff_eq(-Vec3::X, 1e-5));
        } else {
            assert!(camera.back().abs_diff_eq(direction, 1e-5));
        }
        camera.orbit(-0.25, 0.);
    }
    for _ in 0..20 {
        camera.orbit(0.01, 0.005);
        assert!(camera.right().z.abs() < 1e-6);
    }
}

#[test]
fn twist_rotates_about_cursor_and_fit_keeps_the_roll() {
    let mut camera = Camera::default();
    camera.set_view(View::Front);
    camera.finish_animation();
    camera.pan(0.1, -0.2);
    let size = Vec2::new(800., 600.);
    let pivot = Vec3::new(0.3, -0.5, 0.2);
    let cursor = screen(&camera, size, pivot);
    let point = pivot + Vec3::X;
    let radius = screen(&camera, size, point).x - cursor.x;
    for _ in 0..8 {
        camera.roll_at(PI / 16., pivot);
        assert!(screen(&camera, size, pivot).abs_diff_eq(cursor, 0.001));
    }
    let after = screen(&camera, size, point);
    assert!(after.abs_diff_eq(cursor - Vec2::Y * radius, 0.001));
    camera.fit((Vec3::ZERO, 1.));
    camera.finish_animation();
    assert!(camera.up().abs_diff_eq(Vec3::X, 1e-5));
    let pivot = Vec3::new(0.2, 0., 0.3);
    let anchor = screen(&camera, size, pivot);
    camera.orbit_at(0.125, 0., pivot);
    assert!(screen(&camera, size, pivot).abs_diff_eq(anchor, 0.001));
    assert!(camera.back().z > 0.7);
    assert!(camera.up().abs_diff_eq(Vec3::X, 1e-5));
    camera.set_view(View::Front);
    camera.finish_animation();
    assert_eq!(camera.up(), Vec3::Z);
}

#[test]
fn reset_restores_the_initial_camera_during_a_view_transition() {
    let mut camera = Camera::default();
    camera.roll_at(1., Vec3::ZERO);
    camera.pan(0.3, -0.2);
    camera.zoom_at(3., Vec3::X);
    camera.toggle_projection();
    camera.finish_animation();
    camera.set_view(View::Bottom);
    camera.advance(camera.motion.as_ref().unwrap().start + Duration::from_millis(100));
    camera.reset();
    camera.finish_animation();
    assert!(!camera.orthographic);
    assert_eq!(
        camera.view_projection(1.5),
        Camera::default().view_projection(1.5)
    );
}
