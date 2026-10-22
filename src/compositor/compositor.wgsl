// Layers are unit quads placed in 3D by `mvp`. The grade mirrors the old CPU grade exactly
// (hue rotation, saturation, contrast, brightness, all in gamma-encoded RGB) so exports match.

struct Layer {
    mvp: mat4x4<f32>,
    hue0: vec4<f32>,
    hue1: vec4<f32>,
    hue2: vec4<f32>,
    // saturation, contrast (1 + c), brightness, opacity
    grade: vec4<f32>,
    // mix toward image_b, rotate hue, graded, unused
    flags: vec4<f32>,
};

@group(0) @binding(0) var<uniform> layer: Layer;
@group(0) @binding(1) var image_a: texture_2d<f32>;
@group(0) @binding(2) var image_b: texture_2d<f32>;
@group(0) @binding(3) var linear_sampler: sampler;

struct Varying {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_layer(@builtin(vertex_index) i: u32) -> Varying {
    let corner = vec2<f32>(f32(i & 1u) * 2.0 - 1.0, f32((i >> 1u) & 1u) * 2.0 - 1.0);
    var out: Varying;
    out.position = layer.mvp * vec4<f32>(corner, 0.0, 1.0);
    out.uv = vec2<f32>((corner.x + 1.0) * 0.5, (1.0 - corner.y) * 0.5);
    return out;
}

@fragment
fn fs_layer(in: Varying) -> @location(0) vec4<f32> {
    let c = mix(textureSample(image_a, linear_sampler, in.uv), textureSample(image_b, linear_sampler, in.uv), layer.flags.x);
    var v = c.rgb;
    if layer.flags.z > 0.5 {
        if layer.flags.y > 0.5 {
            v = vec3<f32>(dot(layer.hue0.xyz, v), dot(layer.hue1.xyz, v), dot(layer.hue2.xyz, v));
        }
        let luma = dot(vec3<f32>(0.2126, 0.7152, 0.0722), v);
        v = vec3<f32>(luma) + (v - vec3<f32>(luma)) * layer.grade.x;
        v = (v - vec3<f32>(0.5)) * layer.grade.y + vec3<f32>(0.5);
        let b = layer.grade.z;
        if b < 0.0 {
            v = v * (1.0 + b);
        } else {
            v = v + (vec3<f32>(1.0) - v) * b;
        }
        v = clamp(v, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    return vec4<f32>(v, c.a * layer.grade.w);
}

// One axis of a box blur with clamped edges, run H, V, H, V like the CPU version.
struct Blur {
    // direction x, direction y, radius, mix toward image_b
    params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> blur: Blur;
@group(0) @binding(1) var blur_a: texture_2d<f32>;
@group(0) @binding(2) var blur_b: texture_2d<f32>;

@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_blur(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(blur_a));
    let here = vec2<i32>(at.xy);
    let step = vec2<i32>(i32(blur.params.x), i32(blur.params.y));
    let radius = i32(blur.params.z);
    var sum = vec4<f32>(0.0);
    for (var k = -radius; k <= radius; k++) {
        let q = clamp(here + step * k, vec2<i32>(0), size - vec2<i32>(1));
        sum += mix(textureLoad(blur_a, q, 0), textureLoad(blur_b, q, 0), blur.params.w);
    }
    return sum / f32(2 * radius + 1);
}
