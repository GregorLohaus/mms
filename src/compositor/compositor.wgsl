// Layers are unit quads placed in 3D by `mvp`, drawn premultiplied. The built-in effects run
// before, each a pass over the layer's picture: grade, blur and key. The grade is the old CPU
// grade exactly (hue rotation, saturation, contrast, brightness, all in gamma-encoded RGB).

struct Layer {
    mvp: mat4x4<f32>,
    // mix toward image_b, premultiplied, opacity, unused
    params: vec4<f32>,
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
    let c = mix(textureSample(image_a, linear_sampler, in.uv), textureSample(image_b, linear_sampler, in.uv), layer.params.x);
    // A picture an effect made comes premultiplied, so its edges filter without what was taken out.
    let a = c.a * layer.params.z;
    if layer.params.y > 0.5 {
        return c * layer.params.z;
    }
    return vec4<f32>(c.rgb * a, a);
}

// One axis of a box blur with clamped edges, run H, V, H, V like the CPU version.
struct Blur {
    // direction x, direction y, radius, mix toward image_b
    params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> blur: Blur;
@group(0) @binding(1) var blur_a: texture_2d<f32>;
@group(0) @binding(2) var blur_b: texture_2d<f32>;

// The Color device, a pass over a picture: premultiplied or not as it comes, premultiplied as it goes.
struct Grade {
    hue0: vec4<f32>,
    hue1: vec4<f32>,
    hue2: vec4<f32>,
    // saturation, contrast (1 + c), brightness, premultiplied
    grade: vec4<f32>,
    // mix toward image b, rotate hue, unused, unused
    flags: vec4<f32>,
};

@group(0) @binding(0) var<uniform> grade: Grade;

@fragment
fn fs_grade(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let here = vec2<i32>(at.xy);
    let c = mix(textureLoad(blur_a, here, 0), textureLoad(blur_b, here, 0), grade.flags.x);
    var v = c.rgb;
    if grade.grade.w > 0.5 {
        v = v / max(c.a, 1e-4);
    }
    if grade.flags.y > 0.5 {
        v = vec3<f32>(dot(grade.hue0.xyz, v), dot(grade.hue1.xyz, v), dot(grade.hue2.xyz, v));
    }
    let luma = dot(vec3<f32>(0.2126, 0.7152, 0.0722), v);
    v = vec3<f32>(luma) + (v - vec3<f32>(luma)) * grade.grade.x;
    v = (v - vec3<f32>(0.5)) * grade.grade.y + vec3<f32>(0.5);
    let b = grade.grade.z;
    if b < 0.0 {
        v = v * (1.0 + b);
    } else {
        v = v + (vec3<f32>(1.0) - v) * b;
    }
    v = clamp(v, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(v * c.a, c.a);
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

// The Chroma Key, in passes. 0 pulls the matte from the picture (keeping the picture's colours,
// the matte in alpha); 1 chokes it (radius > 0) or spreads it (radius < 0) along one axis; 2
// box-blurs it along one axis; 3 takes the screen out of the colours and premultiplies them.
struct Key {
    // stage, direction x, direction y, radius in pixels
    stage: vec4<f32>,
    // the screen's colour, strength
    screen: vec4<f32>,
    // balance, clip black, clip white, despill
    matte: vec4<f32>,
    // crop left, right, top, bottom
    crop: vec4<f32>,
    // show the matte, mix toward image b, comes premultiplied, unused
    view: vec4<f32>,
};

@group(0) @binding(0) var<uniform> key: Key;

// Rec. 709 luma and colour differences, scaled so each runs -0.5..0.5.
fn chroma(c: vec3<f32>) -> vec2<f32> {
    let y = dot(LUMA, c);
    return vec2<f32>((c.b - y) / 1.8556, (c.r - y) / 1.5748);
}

fn from_luma_chroma(y: f32, c: vec2<f32>) -> vec3<f32> {
    let r = y + 1.5748 * c.y;
    let b = y + 1.8556 * c.x;
    return vec3<f32>(r, (y - 0.2126 * r - 0.0722 * b) / 0.7152, b);
}

// How much of the screen a chroma holds, along the screen's own hue, less what strays from that
// hue (by the balance): 1 for the screen itself, 0 or below for anything that isn't it.
fn screen_in(c: vec2<f32>) -> f32 {
    let k = chroma(key.screen.rgb);
    let size = length(k);
    if size < 0.02 {
        return 0.0;
    }
    let u = k / size;
    let along = dot(c, u);
    let across = abs(c.x * u.y - c.y * u.x);
    return (along - key.matte.x * across) / size;
}

fn crop_alpha(at: vec2<f32>, size: vec2<f32>) -> f32 {
    let uv = at / size;
    let inside = uv.x >= key.crop.x && uv.x <= 1.0 - key.crop.y && uv.y >= key.crop.z && uv.y <= 1.0 - key.crop.w;
    return select(0.0, 1.0, inside);
}

// The picture the key is pulled from, unpremultiplied.
fn picture_at(q: vec2<i32>) -> vec4<f32> {
    let c = mix(textureLoad(blur_a, q, 0), textureLoad(blur_b, q, 0), key.view.y);
    if key.view.z > 0.5 {
        return vec4<f32>(c.rgb / max(c.a, 1e-4), c.a);
    }
    return c;
}

@fragment
fn fs_key(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(blur_a));
    let here = vec2<i32>(at.xy);
    let stage = i32(key.stage.x);
    if stage == 0 {
        let c = picture_at(here);
        // The matte is pulled from colour alone, which video keeps at half resolution and
        // noisily, so it is averaged over the pixels around: smoother edges, a cleaner screen.
        var around = vec2<f32>(0.0);
        for (var dy = -1; dy <= 1; dy++) {
            for (var dx = -1; dx <= 1; dx++) {
                let q = clamp(here + vec2<i32>(dx, dy), vec2<i32>(0), size - vec2<i32>(1));
                around += chroma(picture_at(q).rgb);
            }
        }
        let raw = 1.0 - key.screen.a * screen_in(around / 9.0);
        let span = max(key.matte.z - key.matte.y, 1e-4);
        let alpha = clamp((raw - key.matte.y) / span, 0.0, 1.0) * c.a;
        return vec4<f32>(c.rgb, alpha);
    }
    let center = textureLoad(blur_a, here, 0);
    let step = vec2<i32>(i32(key.stage.y), i32(key.stage.z));
    if stage == 1 {
        // As far as the radius's whole pixels, and by what is left of it on to the next.
        let radius = abs(key.stage.w);
        let whole = i32(floor(radius));
        let choke = key.stage.w > 0.0;
        var alpha = center.a;
        var next = center.a;
        for (var k = -i32(ceil(radius)); k <= i32(ceil(radius)); k++) {
            let q = clamp(here + step * k, vec2<i32>(0), size - vec2<i32>(1));
            let a = textureLoad(blur_a, q, 0).a;
            next = select(max(next, a), min(next, a), choke);
            if abs(k) <= whole {
                alpha = select(max(alpha, a), min(alpha, a), choke);
            }
        }
        return vec4<f32>(center.rgb, mix(alpha, next, fract(radius)));
    }
    if stage == 2 {
        let radius = key.stage.w;
        let reach = i32(ceil(radius));
        var sum = 0.0;
        for (var k = -reach; k <= reach; k++) {
            let q = clamp(here + step * k, vec2<i32>(0), size - vec2<i32>(1));
            // The pixels at the ends count as far as the radius reaches into them.
            sum += textureLoad(blur_a, q, 0).a * min(radius + 1.0 - f32(abs(k)), 1.0);
        }
        return vec4<f32>(center.rgb, sum / (2.0 * radius + 1.0));
    }
    let alpha = center.a * crop_alpha(at.xy, vec2<f32>(size));
    if key.view.x > 0.5 {
        return vec4<f32>(vec3<f32>(alpha), 1.0);
    }
    // Where the picture is part screen, that part comes out: as much of the screen's colour as
    // the matte measured in it, what is left of the picture scaled back up to full. A patch of
    // screen darker than its picked colour comes out grey rather than the opposite hue. Then any
    // of the screen's hue still in what stays (spill) is taken out of its hue alone.
    let k = chroma(key.screen.rgb);
    if length(k) < 0.02 {
        return vec4<f32>(center.rgb * alpha, alpha);
    }
    let c = chroma(center.rgb);
    let y = dot(LUMA, center.rgb);
    let screen = clamp(key.screen.a * screen_in(c), 0.0, 1.0);
    let rest = max(1.0 - screen, 1e-3);
    let unmixed = clamp((c - screen * k) / rest, vec2<f32>(-0.5), vec2<f32>(0.5));
    let unmixed_y = clamp((y - screen * dot(LUMA, key.screen.rgb)) / rest, 0.0, 1.0);
    var foreground = mix(c, unmixed, key.matte.w);
    let u = k / length(k);
    foreground -= u * max(dot(foreground, u), 0.0) * key.matte.w;
    let color = clamp(from_luma_chroma(mix(y, unmixed_y, key.matte.w), foreground), vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(color * alpha, alpha);
}

// An onion skin: the picture in one colour, its shape kept.
struct Tint {
    // the colour, straight
    color: vec4<f32>,
    // mix toward image b, unused, unused, unused
    flags: vec4<f32>,
};

@group(0) @binding(0) var<uniform> tint: Tint;

@fragment
fn fs_tint(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let here = vec2<i32>(at.xy);
    let a = mix(textureLoad(blur_a, here, 0), textureLoad(blur_b, here, 0), tint.flags.x).a * tint.color.a;
    return vec4<f32>(tint.color.rgb * a, a);
}

// Brush strokes, in pixels of the picture they are drawn into. Each segment of a stroke is a quad
// around it, shaded by the distance to it: a round brush, soft for a pixel at its edge.
// Up to four strokes that lie over each other are masked at once, each in a channel of its own.
struct StrokeFrame {
    // the picture's width and height
    size: vec4<f32>,
};

@group(0) @binding(0) var<uniform> stroke: StrokeFrame;
@group(0) @binding(1) var stroke_mask: texture_2d<f32>;

fn stroke_clip(p: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(p.x / stroke.size.x * 2.0 - 1.0, 1.0 - p.y / stroke.size.y * 2.0, 0.0, 1.0);
}

struct Segment {
    @builtin(position) position: vec4<f32>,
    @location(0) at: vec2<f32>,
    @location(1) a: vec2<f32>,
    @location(2) b: vec2<f32>,
    @location(3) radii: vec2<f32>,
    @location(4) @interpolate(flat) channel: vec4<f32>,
};

// A segment from `a` to `b`, the brush `radii.x` wide at `a` and `radii.y` at `b`.
@vertex
fn vs_segment(@builtin(vertex_index) i: u32, @location(0) ends: vec4<f32>, @location(1) radii: vec2<f32>, @location(2) channel: vec4<f32>) -> Segment {
    let a = ends.xy;
    let b = ends.zw;
    let reach = max(radii.x, radii.y) + 1.0;
    let length_ab = length(b - a);
    let along = select(vec2<f32>(1.0, 0.0), (b - a) / max(length_ab, 1e-6), length_ab > 1e-4);
    let across = vec2<f32>(-along.y, along.x);
    let forward = select(-reach, length_ab + reach, (i & 2u) != 0u);
    let side = select(-reach, reach, (i & 1u) != 0u);
    let p = a + along * forward + across * side;
    var out: Segment;
    out.position = stroke_clip(p);
    out.at = p;
    out.a = a;
    out.b = b;
    out.radii = radii;
    out.channel = channel;
    return out;
}

// How far a point is outside a capsule whose ends are circles of two sizes, joined by the lines
// touching both: a brush that grows or thins along the segment.
fn uneven_capsule(p: vec2<f32>, r1: f32, r2: f32, h: f32) -> f32 {
    let q = vec2<f32>(abs(p.x), p.y);
    if h < 1e-4 {
        return length(q) - max(r1, r2);
    }
    let b = (r1 - r2) / h;
    if abs(b) >= 1.0 {
        // One end's circle holds the other.
        return min(length(q) - r1, length(q - vec2<f32>(0.0, h)) - r2);
    }
    let a = sqrt(1.0 - b * b);
    let k = dot(q, vec2<f32>(-b, a));
    if k < 0.0 {
        return length(q) - r1;
    }
    if k > a * h {
        return length(q - vec2<f32>(0.0, h)) - r2;
    }
    return dot(q, vec2<f32>(a, b)) - r1;
}

@fragment
fn fs_segment(in: Segment) -> @location(0) vec4<f32> {
    let ab = in.b - in.a;
    let h = length(ab);
    let along = select(vec2<f32>(0.0, 1.0), ab / max(h, 1e-6), h > 1e-4);
    let ap = in.at - in.a;
    // In the segment's own frame: up it, and across it.
    let p = vec2<f32>(ap.x * along.y - ap.y * along.x, dot(ap, along));
    let cover = clamp(0.5 - uneven_capsule(p, in.radii.x, in.radii.y, h), 0.0, 1.0);
    return in.channel * cover;
}

struct Filled {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    @location(1) @interpolate(flat) channel: vec4<f32>,
};

// The box around a stroke (left, top, right, bottom), its colour, straight, and the channel its mask is in.
@vertex
fn vs_fill(@builtin(vertex_index) i: u32, @location(0) rect: vec4<f32>, @location(1) color: vec4<f32>, @location(2) channel: vec4<f32>) -> Filled {
    var out: Filled;
    out.position = stroke_clip(vec2<f32>(select(rect.x, rect.z, (i & 1u) != 0u), select(rect.y, rect.w, (i & 2u) != 0u)));
    out.color = color;
    out.channel = channel;
    return out;
}

@fragment
fn fs_fill(in: Filled) -> @location(0) vec4<f32> {
    let a = dot(textureLoad(stroke_mask, vec2<i32>(in.position.xy), 0), in.channel) * in.color.a;
    return vec4<f32>(in.color.rgb * a, a);
}
