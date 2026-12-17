use cadrum::{DVec3, Solid};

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
    let mesh = super::read(bytes.as_slice()).unwrap();

    assert_eq!(mesh.info.dimensions, [4., 1., 1.]);

    // The fitted assembly spans four units along X, with a two-unit gap.
    let radius = 4.5_f32.sqrt();
    for (color, expected) in [([1., 0., 0.], [-2., -1.]), ([0., 0., 1.], [1., 2.])] {
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        for v in mesh.vertices.iter().filter(|v| v.color == color) {
            min = min.min(v.position[0] * radius);
            max = max.max(v.position[0] * radius);
        }
        assert!((min - expected[0]).abs() < 1e-5 && (max - expected[1]).abs() < 1e-5);
    }
}
