struct Uniforms {
    view_projection: mat4x4f,
    eye: vec3f,
    srgb: u32,
}

@group(0) @binding(0) var<uniform> camera: Uniforms;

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
    let view = normalize(camera.eye - surface.position);
    // Keep open shells and reversed facets visible from either side.
    let normal = normalize(surface.normal);
    let n = select(-normal, normal, dot(normal, view) >= 0.0);
    let key = normalize(vec3f(-0.45, -0.6, 1.0));
    let diffuse = 0.16 + 0.6 * max(dot(n, key), 0.0) + 0.22 * dot(n, view);
    let gloss = 0.18 * pow(max(dot(n, normalize(key + view)), 0.0), 24.0);
    let rim = 0.16 * pow(1.0 - clamp(dot(n, view), 0.0, 1.0), 3.0);
    let color = surface.color * diffuse + vec3f(gloss + rim);
    if camera.srgb != 0u {
        return vec4f(color, 1.0);
    }
    return vec4f(pow(color, vec3f(1.0 / 2.2)), 1.0);
}
