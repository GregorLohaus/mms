// The Glow, in passes: `fs_light` takes the light of what is bright enough out of the picture at
// half its size, `fs_squeeze` turns that and squeezes it where the glow is to be stretched, the
// passes' spread blurs it wide, and `fs_lay` lays it over the picture. All of it is in light rather
// than in the picture's own values, as it is in a lens, and its alpha is how much of the picture's
// frame there is around a place: near the frame's edges the glow is of what is in it.

struct Glow {
    // threshold, half its knee, what is left of a full value over it, mix toward image b
    over: vec4<f32>,
    // saturation, how much tint, comes premultiplied, unused
    color: vec4<f32>,
    // the tint as light, intensity
    tint: vec4<f32>,
    // the way it is stretched, how long a texel of what is squeezed is along it and across it (0
    // where nothing is), in texels of half the picture's size
    stretch: vec4<f32>,
    // the picture's size and that of what is squeezed, in texels of half the picture's size
    size: vec4<f32>,
    // how it is laid over the picture (0 add, 1 screen, 2 lighten, 3 behind it), the glow alone, unused, unused
    lay: vec4<f32>,
};

@group(0) @binding(0) var<uniform> glow: Glow;
@group(0) @binding(1) var image_a: texture_2d<f32>;
@group(0) @binding(2) var image_b: texture_2d<f32>;
@group(0) @binding(3) var spread: texture_2d<f32>;

fn most(c: vec3<f32>) -> f32 {
    return max(c.r, max(c.g, c.b));
}

// The picture at a pixel, cross-faded, its colours straight.
fn picture_at(q: vec2<i32>) -> vec4<f32> {
    var c = textureLoad(image_a, q, 0);
    if glow.over.w > 0.0 {
        c = mix(c, textureLoad(image_b, q, 0), glow.over.w);
    }
    if glow.color.z > 0.5 {
        return vec4<f32>(min(c.rgb / max(c.a, 1e-4), vec3<f32>(1.0)), c.a);
    }
    return c;
}

// How far a value is over the threshold, 1 at full: nothing under the knee, bent through it.
fn over(v: f32) -> f32 {
    let knee = glow.over.y;
    let bent = clamp(v - glow.over.x + knee, 0.0, 2.0 * knee);
    return max(bent * bent / (4.0 * knee + 1e-5), v - glow.over.x) * glow.over.z;
}

@fragment
fn fs_light(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(image_a));
    let first = vec2<i32>(at.xy) * 2 - 1;
    // Four by four pixels weighed 1 3 3 1 each way, each held against the threshold on its own: a
    // small light keeps its glow wherever it falls on the pixels.
    var sum = vec4<f32>(0.0);
    for (var y = 0; y < 4; y++) {
        for (var x = 0; x < 4; x++) {
            let q = first + vec2<i32>(x, y);
            if any(q < vec2<i32>(0)) || any(q >= size) {
                continue;
            }
            let weight = select(1.0, 3.0, x == 1 || x == 2) * select(1.0, 3.0, y == 1 || y == 2) / 64.0;
            let c = picture_at(q);
            let value = most(c.rgb);
            // As bright as it is over the threshold, in its own colour.
            let light = to_light(vec3<f32>(over(value), value, 0.0));
            sum += weight * vec4<f32>(to_light(c.rgb) * (light.x / max(light.y, 1e-6) * c.a), 1.0);
        }
    }
    let grey = vec3<f32>(dot(LUMA, sum.rgb));
    let own = max(grey + (sum.rgb - grey) * glow.color.x, vec3<f32>(0.0));
    return vec4<f32>(mix(own, most(sum.rgb) * glow.tint.rgb, glow.color.y), sum.a);
}

// The light turned so the stretch runs along x, and that way as many times smaller as the glow is
// to be longer: spread evenly there, it comes out stretched. (The light is at binding 1.)
@fragment
fn fs_squeeze(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let along = glow.stretch.xy;
    let long = glow.stretch.z;
    let from_middle = (at.xy - glow.size.zw * 0.5) * glow.stretch.zw;
    let middle = glow.size.xy * 0.5 + along * from_middle.x + vec2<f32>(-along.y, along.x) * from_middle.y;
    // Everything between this texel and the next either side counts, by how near it is.
    let reads = i32(ceil(long));
    var sum = vec4<f32>(0.0);
    for (var k = 1 - reads; k < reads; k++) {
        let off = f32(k) / f32(reads);
        sum += (1.0 - abs(off)) * at_linear(image_a, middle + along * (off * long));
    }
    return sum / f32(reads);
}

@fragment
fn fs_lay(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    var p = at.xy * 0.5;
    if glow.stretch.w > 0.0 {
        let along = glow.stretch.xy;
        let from_middle = p - glow.size.xy * 0.5;
        p = vec2<f32>(dot(from_middle, along), dot(from_middle, vec2<f32>(-along.y, along.x))) / glow.stretch.zw + glow.size.zw * 0.5;
    }
    let there = at_smooth(spread, p);
    let light = min(there.rgb / max(there.a, 1e-4) * glow.tint.w, vec3<f32>(1.0));
    // On its own the glow covers what is behind it as much as its brightest colour is bright.
    let alone = from_light(light);
    let cover = most(alone);
    let speck = grain(at.xy) * 0.98 / 255.0;
    if glow.lay.y > 0.5 {
        return vec4<f32>(alone, cover) + speck;
    }
    let c = picture_at(vec2<i32>(at.xy));
    let base = to_light(c.rgb);
    var lit = base;
    if glow.lay.x < 0.5 {
        lit = min(base + light, vec3<f32>(1.0));
    } else if glow.lay.x < 1.5 {
        lit = base + light - base * light;
    } else if glow.lay.x < 2.5 {
        lit = max(base, light);
    }
    // Where the picture covers, its light and the glow's together; where it doesn't, the glow.
    return vec4<f32>(from_light(lit) * c.a + alone * (1.0 - c.a), c.a + cover * (1.0 - c.a)) + speck;
}
