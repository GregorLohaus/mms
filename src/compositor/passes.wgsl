// What stands in front of every shader made of passes (see passes.rs). A pass is a fragment
// function drawing over the whole of a texture: its numbers at binding 0 of group 0, the textures
// it reads from binding 1 up.

@group(1) @binding(0) var linear_clamp: sampler;

@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

const LUMA = vec3<f32>(0.2126, 0.7152, 0.0722);

// Between a picture's own values and the light they stand for (sRGB's curve), 0..1 both.
fn to_light(c: vec3<f32>) -> vec3<f32> {
    return select(pow((max(c, vec3<f32>(0.0)) + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

fn from_light(c: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3<f32>(0.0031308));
}

// A texture between its texels, at `p` in texels (the first one's middle is at 0.5), with nothing
// around it: past its edges it fades out over half a texel rather than going on as the edge is.
fn at_linear(image: texture_2d<f32>, p: vec2<f32>) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(image));
    let inside = clamp(p + 0.5, vec2<f32>(0.0), vec2<f32>(1.0)) * clamp(size - p + 0.5, vec2<f32>(0.0), vec2<f32>(1.0));
    return textureSampleLevel(image, linear_clamp, p / size, 0.0) * inside.x * inside.y;
}

// The same through a cubic B-spline: no texel of a texture drawn larger shows. The sixteen texels
// it takes come in four reads, each between two by two of them.
fn at_smooth(image: texture_2d<f32>, p: vec2<f32>) -> vec4<f32> {
    let first = floor(p - 0.5);
    let f = p - 0.5 - first;
    let g = 1.0 - f;
    let w0 = g * g * g / 6.0;
    let w1 = (4.0 - 6.0 * f * f + 3.0 * f * f * f) / 6.0;
    let w3 = f * f * f / 6.0;
    let near = w0 + w1;
    let far = 1.0 - near;
    let a = first - 0.5 + w1 / near;
    let b = first + 1.5 + w3 / far;
    return near.y * (near.x * at_linear(image, a) + far.x * at_linear(image, vec2<f32>(b.x, a.y)))
        + far.y * (near.x * at_linear(image, vec2<f32>(a.x, b.y)) + far.x * at_linear(image, b));
}

// Even noise between -0.5 and 0.5, the same at a pixel every time: a step of 8 bits of it added to
// what is written into them hides the bands a slow gradient has otherwise, and leaves what is a
// whole step as it is.
fn grain(at: vec2<f32>) -> f32 {
    var h = vec2<u32>(at) * vec2<u32>(1597334677u, 3812015801u);
    let n = (h.x ^ h.y) * 1597334677u;
    return f32((n ^ (n >> 15u)) >> 8u) / 16777216.0 - 0.5;
}
