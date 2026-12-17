use cadrum::{DVec3, Solid};
use glam::Vec3;
use std::sync::atomic::AtomicBool;

#[test]
fn places_and_colors_step_assembly_parts() {
    let parts = [
        Solid::cube(DVec3::ZERO, DVec3::ONE).color("#ff0000"),
        Solid::cube(DVec3::ZERO, DVec3::ONE)
            .translate(DVec3::X * 3.0)
            .color("#0000ff"),
    ];
    let mut bytes = Vec::new();
    Solid::write_step(&parts, &mut bytes, Default::default()).unwrap();
    let mesh = super::read(bytes.as_slice(), 0, &AtomicBool::new(false)).unwrap();

    assert_eq!(mesh.info.dimensions, [4., 1., 1.]);

    // The fitted assembly spans four units along X, with a two-unit gap.
    let radius = 4.5_f32.sqrt();
    for (color, expected) in [
        ([65535, 0, 0, 65535], [-2., -1.]),
        ([0, 0, 65535, 65535], [1., 2.]),
    ] {
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        for v in mesh.vertices.iter().filter(|v| v.color == color) {
            min = min.min(v.position[0] * radius);
            max = max.max(v.position[0] * radius);
        }
        assert!((min - expected[0]).abs() < 1e-5 && (max - expected[1]).abs() < 1e-5);
    }
}

#[test]
fn tangent_normal_and_fit_stay_on_the_selected_sphere_instance() {
    let sphere = Solid::sphere(1.);
    let parts = [
        sphere.shallow().translate(-DVec3::X * 2.),
        sphere.translate(DVec3::X * 2.),
    ];
    let mut bytes = Vec::new();
    Solid::write_step(&parts, &mut bytes, Default::default()).unwrap();
    let mesh = super::read(bytes.as_slice(), 0, &AtomicBool::new(false)).unwrap();
    assert!(mesh.vertices.len() < mesh.indices.len());
    let ray = Vec3::new(-0.5, 0., 2.);
    let hit = mesh.pick(ray, -Vec3::Z).unwrap();
    assert!(hit.normal.x > 0.4 && hit.normal.z > 0.8);
    let mut bounds = (f32::INFINITY, f32::NEG_INFINITY);
    for p in mesh.face_points(hit) {
        bounds = (bounds.0.min(p.x), bounds.1.max(p.x));
    }
    assert!(bounds.0 < -0.95 && bounds.1 > -0.4 && bounds.1 < -0.3);
}
