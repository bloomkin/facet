#include <metal_stdlib>
using namespace metal;

struct Uniforms {
    float4x4 view_projection;
    packed_float3 view_origin;
    uint srgb;
    packed_float3 back;
    float perspective;
    packed_float3 model;
    uint override_color;
    packed_float3 ink;
    float min_z;
    packed_float3 grid;
    uint half_grid;
    packed_float3 background;
    uint wire;
    float2 viewport;
};

float4 output_color(float3 rgb, uint srgb) {
    if (srgb) return float4(rgb, 1.0);
    float3 encoded = 1.055 * pow(max(rgb, 0.0), float3(1.0 / 2.4)) - 0.055;
    return float4(select(encoded, rgb * 12.92, rgb <= float3(0.0031308)), 1.0);
}

struct Vertex {
    float3 position [[attribute(0)]];
    float4 normal [[attribute(1)]];
    float4 color [[attribute(2)]];
};

struct Surface {
    float4 clip [[position]];
    float3 position;
    float3 normal;
    float3 color;
    float highlight [[flat]];
    float2 uv;
};

Surface shaded(Vertex v, uint highlight, constant Uniforms& camera) {
    return {camera.view_projection * float4(v.position, 1.0), v.position, v.normal.xyz, v.color.xyz, float(highlight), float2(0)};
}

vertex Surface vertex_main(Vertex v [[stage_in]], uint highlight [[instance_id]], constant Uniforms& camera [[buffer(0)]]) {
    return shaded(v, highlight, camera);
}

using Stream = texture2d<uint, access::read>;
uint4 texel(Stream data, uint i) {
    return data.read(uint2(i & 16383u, i >> 14u));
}

// Each 28-byte vertex spans two or three adjacent RGBA32 texels.
Vertex unpack_vertex(Stream data, uint id) {
    uint word = id * 7u;
    uint i = word / 4u;
    uint4 a = texel(data, i);
    uint4 b = texel(data, i + 1);
    uint offset = word % 4u;
    uint4 c = offset > 1 ? texel(data, i + 2) : uint4(0);
    uint4 head, tail;
    switch(offset) {
        case 0: head = a; tail = b; break;
        case 1: head = uint4(a.yzw, b.x); tail = uint4(b.yzw, 0u); break;
        case 2: head = uint4(a.zw, b.xy); tail = uint4(b.zw, c.xy); break;
        default: head = uint4(a.w, b.xyz); tail = uint4(b.w, c.xyz); break;
    }
    float4 normal = float4(as_type<short4>(uint2(head.w, tail.x))) / 32767.0;
    float4 color = float4(as_type<ushort4>(tail.yz)) / 65535.0;
    return {as_type<float4>(head).xyz, normal, color};
}

vertex Surface shared_main(uint id [[vertex_id]], uint highlight [[instance_id]], Stream data [[texture(0)]], constant Uniforms& camera [[buffer(0)]]) {
    return shaded(unpack_vertex(data, id), highlight, camera);
}

struct TexturedVertex {
    float3 position [[attribute(0)]];
    float4 normal [[attribute(1)]];
    float4 color [[attribute(2)]];
    float2 uv [[attribute(3)]];
};

vertex Surface textured_main(TexturedVertex v [[stage_in]], uint highlight [[instance_id]], constant Uniforms& camera [[buffer(0)]]) {
    Surface s = shaded({v.position, v.normal, v.color}, highlight, camera);
    s.uv = v.uv;
    return s;
}

struct UV { float2 value [[attribute(3)]]; };

vertex Surface textured_shared(UV uv [[stage_in]], uint id [[vertex_id]], uint highlight [[instance_id]], Stream data [[texture(0)]], constant Uniforms& camera [[buffer(0)]]) {
    Surface s = shaded(unpack_vertex(data, id), highlight, camera);
    s.uv = uv.value;
    return s;
}

struct Segment {
    float3 a [[attribute(0)]];
    float4 color [[attribute(2)]];
    float3 b [[attribute(3)]];
};

struct Stroke {
    float4 clip [[position]];
    float3 color;
    float highlight [[flat]];
};

vertex Stroke profile_vertex(Segment edge [[stage_in]], uint id [[vertex_id]], constant Uniforms& camera [[buffer(0)]]) {
    const float2 corners[] = {{-1,-1},{1,-1},{1,1},{-1,-1},{1,1},{-1,1}};
    float2 corner = corners[id % 6];
    float4 a = camera.view_projection * float4(edge.a, 1);
    float4 b = camera.view_projection * float4(edge.b, 1);
    float2 delta = (b.xy - a.xy) * camera.viewport;
    float2 along = delta / max(length(delta), 1e-8);
    float2 across = float2(-along.y, along.x);
    float4 p = corner.x < 0 ? a : b;
    float width = id < 6 ? 1.15 : 1.85;
    p.xy += (along * corner.x + across * corner.y) * width / camera.viewport;
    return {p, edge.color.rgb, float(id / 6)};
}

fragment float4 profile_fragment(Stroke v [[stage_in]], constant Uniforms& camera [[buffer(0)]]) {
    float3 color = v.color;
    float3 luma = float3(0.213, 0.715, 0.072);
    bool light = dot(float3(camera.background), luma) > 0.35;
    float brightness = dot(color, luma);
    if (light && brightness > 0.42) color *= 0.32 / brightness;
    if (!light && brightness < 0.12) color = mix(color, float3(1), brightness == 0 ? 0.88 : 0.28);
    if (camera.override_color) color = camera.model;
    if (v.highlight == 1) color = float3(0.02, 0.36, 1);
    if (v.highlight == 2) color = float3(1, 0.32, 0.015);
    if (v.highlight == 3) color = mix(float3(camera.background), float3(0.05, 0.55, 1), 0.55);
    return output_color(color, camera.srgb);
}

float4 illuminate(Surface surface, constant Uniforms& camera) {
    float3 view = normalize(float3(camera.view_origin) - camera.perspective * surface.position);
    float3 normal = normalize(surface.normal);
    float3 n = dot(normal, view) >= 0.0 ? normal : -normal;
    float3 albedo = camera.override_color ? float3(camera.model) : surface.color;
    albedo = mix(albedo, float3(0.06, 0.53, 1.0), 0.72 * surface.highlight);
    // Warm softbox above left, cooler fill from the right and a broad skylight.
    auto key = normalize(float3(-0.45, -0.65, 1.0));
    auto fill = normalize(float3(0.85, 0.65, 0.25));
    auto ambient = mix(float3(0.14, 0.15, 0.18), float3(0.32, 0.36, 0.42), n.z * 0.5 + 0.5);
    auto light = ambient + float3(0.62, 0.59, 0.54) * max(dot(n,key),0.0)
                        + float3(0.24, 0.29, 0.36) * max(dot(n,fill),0.0);
    float h = max(dot(n, normalize(key + view)), 0.0);
    float h2 = h * h;
    float h4 = h2 * h2;
    float h8 = h4 * h4;
    float h16 = h8 * h8;
    float shine = 0.22 * (h16 * h16 * h2);
    float r = 1.0 - clamp(dot(n, view), 0.0, 1.0);
    float rim = 0.13 * (r * r * r);
    return output_color(albedo * light + float3(shine + rim), camera.srgb);
}

fragment float4 fragment_main(Surface surface [[stage_in]], constant Uniforms& camera [[buffer(0)]]) {
    return illuminate(surface, camera);
}

fragment float4 textured_fragment(Surface surface [[stage_in]], constant Uniforms& camera [[buffer(0)]],
                                  texture2d<float> image [[texture(0)]], sampler filtering [[sampler(0)]]) {
    surface.color *= image.sample(filtering, surface.uv).rgb;
    return illuminate(surface, camera);
}

// Reserve near depth so both previews reveal parts inside a closed assembly.
// Tree hover covers all samples. Hidden-list ghosts cover two of four samples
// so overlapping surfaces cannot accumulate opacity.
struct Preview {
    float4 color [[color(0)]];
    uint mask [[sample_mask]];
    float depth [[depth(any)]];
};

fragment Preview preview_fragment(Surface surface [[stage_in]], constant Uniforms& camera [[buffer(0)]]) {
    float3 view = normalize(float3(camera.view_origin) - camera.perspective * surface.position);
    float facing = abs(dot(normalize(surface.normal), view));
    if (surface.highlight > 0.5) {
        float3 amber = mix(float3(1.0, 0.78, 0.10), float3(1.0, 0.27, 0.015), facing);
        return {output_color(amber, camera.srgb), 0xfu, surface.clip.z * 0.001};
    }
    float3 tint = mix(float3(0.10, 0.83, 1.0), float3(0.015, 0.28, 0.95), facing);
    return {output_color(tint, camera.srgb), 0x5u, surface.clip.z * 0.001};
}

struct Line {
    float4 clip [[position]];
    float3 color;
};

struct Point {
    float3 position [[attribute(0)]];
};

Line line_point(Point v, uint highlight, constant Uniforms& camera) {
    float4 clip = camera.view_projection * float4(v.position, 1.0);
    // Keep coplanar lines visible against their own surface.
    clip.z -= 0.000002 * clip.w;
    float3 color = camera.ink;
    if (camera.wire) {
        float strength = clamp(0.55 + 0.6 * dot(v.position, float3(camera.back)), 0.12, 1.0);
        color = mix(float3(camera.background), color, strength);
    }
    if (highlight) color = float3(0.03, 0.4, 1.0);
    return {clip, color};
}

vertex Line edge_vertex(Point v [[stage_in]], uint highlight [[instance_id]], constant Uniforms& camera [[buffer(0)]]) {
    return line_point(v, highlight, camera);
}

vertex Line shared_edge(uint id [[vertex_id]], uint highlight [[instance_id]], Stream data [[texture(0)]], constant Uniforms& camera [[buffer(0)]]) {
    // Only the first three words are needed for an outline or wireframe.
    uint word = id * 7u;
    uint4 a = texel(data, word / 4u);
    uint4 b = word % 4u > 1u ? texel(data, word / 4u + 1u) : uint4(0);
    uint3 xyz;
    switch (word % 4u) {
        case 0: xyz = a.xyz; break;
        case 1: xyz = a.yzw; break;
        case 2: xyz = uint3(a.zw, b.x); break;
        default: xyz = uint3(a.w, b.xy); break;
    }
    return line_point({as_type<float3>(xyz)}, highlight, camera);
}

vertex Line guide_vertex(uint id [[vertex_id]], constant Uniforms& camera [[buffer(0)]]) {
    const float extent = 1.2;
    float along = (id % 2u) ? extent : -extent;
    float3 position = 0.0;
    float3 color = camera.grid;
    if (id < 6u) {
        uint axis = id / 2u;
        position[axis] = along;
        if (axis == 0u) color = float3(0.95, 0.07, 0.09);
        if (axis == 1u) color = float3(0.04, 0.66, 0.18);
        if (axis == 2u) color = float3(0.04, 0.33, 1.0);
    } else {
        uint cell = (id - 6u) / 4u;
        float across = (float(cell) / float(camera.half_grid) - 1.0) * extent;
        position = float3(across, along, camera.min_z);
        if (id % 4u >= 2u) position = position.yxz;
    }
    return {camera.view_projection * float4(position, 1.0), color};
}

fragment float4 line_fragment(Line line [[stage_in]], constant Uniforms& camera [[buffer(0)]]) {
    return output_color(line.color, camera.srgb);
}
