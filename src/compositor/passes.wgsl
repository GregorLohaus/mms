// What stands in front of every shader made of passes (see passes.rs). A pass is a fragment
// function drawing over the whole of a texture: its numbers at binding 0 of group 0, the textures
// it reads from binding 1 up.

@group(1) @binding(0) var linear_clamp: sampler;
// For frames with smaller copies of themselves: past the edges as they are, the picture again, and
// the picture mirrored.
@group(1) @binding(1) var shrunk_clamp: sampler;
@group(1) @binding(2) var shrunk_repeat: sampler;
@group(1) @binding(3) var shrunk_mirror: sampler;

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

// The same, as sharp as the texture is wherever between the texels it falls (Catmull-Rom's cubic),
// where reading in a line between them is softer halfway: what drifts slowly keeps its look. Past
// the edges is what `past` has there. The sixteen texels it takes come in nine reads.
fn at_sharp(image: texture_2d<f32>, past: sampler, p: vec2<f32>) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(image));
    let first = floor(p - 0.5) + 0.5;
    let f = p - first;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    var w = array<vec2<f32>, 3>(w0, w1 + w2, w3);
    var at = array<vec2<f32>, 3>((first - 1.0) / size, (first + w2 / (w1 + w2)) / size, (first + 2.0) / size);
    var sum = vec4<f32>(0.0);
    for (var y = 0; y < 3; y++) {
        for (var x = 0; x < 3; x++) {
            sum += w[x].x * w[y].y * textureSampleLevel(image, past, vec2<f32>(at[x].x, at[y].y), 0.0);
        }
    }
    // It goes a little past what is there beside an edge: not past what a colour can be.
    let a = clamp(sum.a, 0.0, 1.0);
    return vec4<f32>(clamp(sum.rgb, vec3<f32>(0.0), vec3<f32>(a)), a);
}

// A picture of colours `c`, straight, lit by `light` as well: where it covers their light together,
// where it doesn't the light alone, covering what is behind as much as its brightest colour is bright.
// It comes premultiplied.
fn shone(c: vec4<f32>, light: vec3<f32>) -> vec4<f32> {
    return over_nothing(c.a, min(to_light(c.rgb) + light, vec3<f32>(1.0)), min(light, vec3<f32>(1.0)));
}

// The same of what `lit` is where the picture covers, as light, `a` of it.
fn over_nothing(a: f32, lit: vec3<f32>, light: vec3<f32>) -> vec4<f32> {
    let alone = from_light(light);
    let cover = max(alone.r, max(alone.g, alone.b));
    return vec4<f32>(from_light(lit) * a + alone * (1.0 - a), a + cover * (1.0 - a));
}

// The number `i` of a row that `Passes::values` put into a frame, -1 to 1.
fn value_at(values: texture_2d<f32>, row: i32, i: i32) -> f32 {
    return dot(textureLoad(values, vec2<i32>(i, row), 0).rg, vec2<f32>(65280.0, 255.0)) / 65535.0 * 2.0 - 1.0;
}

// Even noise between -0.5 and 0.5, the same at a pixel every time: a step of 8 bits of it added to
// what is written into them hides the bands a slow gradient has otherwise, and leaves what is a
// whole step as it is.
fn grain(at: vec2<f32>) -> f32 {
    var h = vec2<u32>(at) * vec2<u32>(1597334677u, 3812015801u);
    let n = (h.x ^ h.y) * 1597334677u;
    return f32((n ^ (n >> 15u)) >> 8u) / 16777216.0 - 0.5;
}
