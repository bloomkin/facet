struct Uniforms {
    view_projection: mat4x4f,
    eye: vec3f,
    srgb: u32,
    back: vec3f,
    orthographic: u32,
    model: vec3f,
    override_color: u32,
    ink: vec3f,
    min_z: f32,
    grid: vec3f,
    half_grid: u32,
    background: vec3f,
    wire: u32,
}

@group(0) @binding(0) var<uniform> camera: Uniforms;

fn output_color(rgb: vec3f) -> vec4f {
    if camera.srgb != 0u {
        return vec4f(rgb, 1.0);
    }
    let encoded = 1.055 * pow(rgb, vec3f(1.0 / 2.4)) - 0.055;
    return vec4f(select(encoded, rgb * 12.92, rgb <= vec3f(0.0031308)), 1.0);
}

struct Surface {
    @builtin(position) clip: vec4f,
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    @location(2) color: vec3f,
}

@vertex
fn vertex_main(
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    @location(2) color: vec3f,
) -> Surface {
    return Surface(camera.view_projection * vec4f(position, 1.0), position, normal, color);
}

@fragment
fn fragment_main(surface: Surface) -> @location(0) vec4f {
    let view = select(normalize(camera.eye - surface.position), camera.back, camera.orthographic != 0u);
    let normal = normalize(surface.normal);
    let n = select(-normal, normal, dot(normal, view) >= 0.0);
    let albedo = select(surface.color, camera.model, camera.override_color != 0u);
    // Warm softbox above left, cooler fill from the right and a broad skylight.
    let key = normalize(vec3f(-0.45, -0.65, 1.0));
    let fill = normalize(vec3f(0.85, 0.65, 0.25));
    let ambient = mix(vec3f(0.14, 0.15, 0.18), vec3f(0.32, 0.36, 0.42), n.z * 0.5 + 0.5);
    let light = ambient + vec3f(0.62, 0.59, 0.54) * max(dot(n,key),0.0)
                        + vec3f(0.24, 0.29, 0.36) * max(dot(n,fill),0.0);
    let shine = 0.22 * pow(max(dot(n, normalize(key + view)), 0.0), 34.0);
    let rim = 0.13 * pow(1.0 - clamp(dot(n, view),0.0,1.0), 3.0);
    return output_color(albedo * light + vec3f(shine + rim));
}

struct Line {
    @builtin(position) clip: vec4f,
    @location(0) color: vec3f,
}

@vertex
fn edge_vertex(@location(0) position: vec3f) -> Line {
    var clip = camera.view_projection * vec4f(position, 1.0);
    // Keep coplanar lines visible against their own surface.
    clip.z -= 0.000002 * clip.w;
    // Give the near side of a transparent wireframe more contrast.
    if camera.wire != 0u {
        let strength = clamp(0.55 + 0.6 * dot(position, camera.back), 0.12, 1.0);
        return Line(clip, mix(camera.background, camera.ink, strength));
    }
    return Line(clip, camera.ink);
}

@vertex
fn guide_vertex(@builtin(vertex_index) id: u32) -> Line {
    let extent = 1.2;
    let endpoint = f32(id % 2u);
    var position = vec3f(0.0);
    var color = camera.grid;
    if id < 6u {
        let axis = id / 2u;
        let length = mix(-extent, extent, endpoint);
        if axis == 0u { position.x = length; color = vec3f(0.95, 0.07, 0.09); }
        if axis == 1u { position.y = length; color = vec3f(0.04, 0.66, 0.18); }
        if axis == 2u { position.z = length; color = vec3f(0.04, 0.33, 1.0); }
    } else {
        let cell = (id - 6u) / 4u;
        let along = mix(-extent, extent, endpoint);
        let across = (f32(cell) / f32(camera.half_grid) - 1.0) * extent;
        position = vec3f(across, along, camera.min_z);
        if id % 4u >= 2u { position = position.yxz; }
    }
    return Line(camera.view_projection * vec4f(position, 1.0), color);
}

@fragment
fn line_fragment(line: Line) -> @location(0) vec4f {
    return output_color(line.color);
}
