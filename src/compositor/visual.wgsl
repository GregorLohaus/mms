// The Visualizer: a sound as a line, bars, bars around a circle or a disc, over a picture or alone.
// Every shape is a distance in pixels, covering a pixel at its edge by how much of it is inside.

struct Visual {
    // the shape (0 a line, 1 bars, 2 a circle of bars, 3 a disc), how many values, mix toward image
    // b, comes premultiplied
    shape: vec4<f32>,
    // its middle and half its size, in pixels
    place: vec4<f32>,
    // a line's thickness in pixels, a bar's as a share of its place, the turn's cosine and sine
    line: vec4<f32>,
    // mirrored, keeps the picture, opacity, a pixel of a 1080-line picture in this one's
    flags: vec4<f32>,
    // the colour where it is quiet, and where it is loud
    quiet: vec4<f32>,
    loud: vec4<f32>,
    values: array<vec4<f32>, 128>,
};

@group(0) @binding(0) var<uniform> visual: Visual;
@group(0) @binding(1) var picture_a: texture_2d<f32>;
@group(0) @binding(2) var picture_b: texture_2d<f32>;

const PI = 3.14159265;

fn value(i: i32) -> f32 {
    return visual.values[i >> 2u][i & 3];
}

fn count() -> i32 {
    return i32(visual.shape.y);
}

// How much of a pixel `d` pixels outside an edge is covered.
fn cover(d: f32) -> f32 {
    return clamp(0.5 - d, 0.0, 1.0);
}

fn segment(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let along = b - a;
    let t = clamp(dot(p - a, along) / max(dot(along, along), 1e-9), 0.0, 1.0);
    return length(p - a - along * t);
}

// A box from `low` to `high` with its corners rounded, as far as it is wide.
fn bar(p: vec2<f32>, low: vec2<f32>, high: vec2<f32>) -> f32 {
    let half = (high - low) * 0.5;
    let round = min(min(half.x, half.y), 4.0 * visual.flags.w);
    let q = abs(p - (low + high) * 0.5) - half + vec2<f32>(round);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - round;
}

// The distance to the line through the values, and how loud it is there.
fn wave(p: vec2<f32>, half: vec2<f32>) -> vec2<f32> {
    let thick = visual.line.x * 0.5;
    let last = count() - 1;
    if abs(p.x) > half.x + thick + 1.0 || abs(p.y) > half.y + thick + 1.0 {
        return vec2<f32>(1e6, 0.0);
    }
    let spacing = 2.0 * half.x / f32(last);
    let at = (p.x + half.x) / spacing;
    let reach = (thick + 1.0) / spacing;
    let first = clamp(i32(floor(at - reach)), 0, last - 1);
    let furthest = clamp(i32(floor(at + reach)), 0, last - 1);
    var d = 1e6;
    for (var i = first; i <= furthest; i++) {
        let a = vec2<f32>(f32(i) * spacing - half.x, value(i) * half.y);
        let b = vec2<f32>(f32(i + 1) * spacing - half.x, value(i + 1) * half.y);
        d = min(d, segment(p, a, b));
        if visual.flags.x > 0.5 {
            d = min(d, segment(p, vec2<f32>(a.x, -a.y), vec2<f32>(b.x, -b.y)));
        }
    }
    return vec2<f32>(d - thick, abs(p.y) / max(half.y, 1.0));
}

// Bars side by side, from the foot up or, mirrored, both ways from the middle.
fn bars(p: vec2<f32>, half: vec2<f32>) -> vec2<f32> {
    let n = count();
    let place = 2.0 * half.x / f32(n);
    let least = visual.flags.w;
    let at = i32(floor((p.x + half.x) / place));
    let wide = max(place * visual.line.y, 1.0) * 0.5;
    let mirrored = visual.flags.x > 0.5;
    var d = 1e6;
    for (var i = max(at - 1, 0); i <= min(at + 1, n - 1); i++) {
        let middle = (f32(i) + 0.5) * place - half.x;
        let tall = select(2.0, 1.0, mirrored) * half.y * value(i) + least;
        let foot = select(-half.y, -tall, mirrored);
        d = min(d, bar(p, vec2<f32>(middle - wide, foot), vec2<f32>(middle + wide, select(foot, 0.0, mirrored) + tall)));
    }
    let high = select((p.y + half.y) * 0.5, abs(p.y), mirrored);
    return vec2<f32>(d, high / max(half.y, 1.0));
}

// Bars outward from a circle half as big, the lowest at the top and on clockwise, or, mirrored, the
// lowest at the foot and up both sides.
fn circle(p: vec2<f32>, half: vec2<f32>) -> vec2<f32> {
    let n = count();
    let outer = min(half.x, half.y);
    let inner = outer * 0.5;
    let r = length(p);
    if r > outer + 2.0 || r < inner - 4.0 * visual.flags.w - 2.0 {
        return vec2<f32>(1e6, 0.0);
    }
    let mirrored = visual.flags.x > 0.5;
    let turn = select(2.0 * PI, PI, mirrored) / f32(n);
    // From the top clockwise, or from the foot up.
    var angle = select(atan2(p.x, p.y), atan2(abs(p.x), -p.y), mirrored);
    if angle < 0.0 {
        angle += 2.0 * PI;
    }
    let at = i32(floor(angle / turn));
    let wide = max(inner * turn * visual.line.y, 1.0) * 0.5;
    var d = 1e6;
    for (var k = at - 1; k <= at + 1; k++) {
        let i = select((k + n) % n, clamp(k, 0, n - 1), mirrored);
        let middle = (f32(i) + 0.5) * turn;
        // The pixel as it lies to the bar standing up from the circle's middle.
        let away = angle - middle;
        let q = r * vec2<f32>(sin(away), cos(away));
        d = min(d, bar(q, vec2<f32>(-wide, inner - visual.flags.w), vec2<f32>(wide, inner + visual.flags.w + (outer - inner) * value(i))));
    }
    return vec2<f32>(d, (r - inner) / max(outer - inner, 1.0));
}

@fragment
fn fs_visual(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let here = vec2<i32>(at.xy);
    var under = mix(textureLoad(picture_a, here, 0), textureLoad(picture_b, here, 0), visual.shape.z);
    if visual.shape.w < 0.5 {
        under = vec4<f32>(under.rgb * under.a, under.a);
    }
    under *= visual.flags.y;
    // Up from its middle, turned back.
    let away = vec2<f32>(at.x - visual.place.x, visual.place.y - at.y);
    let p = vec2<f32>(away.x * visual.line.z - away.y * visual.line.w, away.x * visual.line.w + away.y * visual.line.z);
    let half = visual.place.zw;
    let shape = i32(visual.shape.x);
    // How far outside it the pixel is, how loud the sound is there, and how much of it to see.
    var hit = vec2<f32>(1e6, 0.0);
    var fill = 0.0;
    if shape == 0 {
        hit = wave(p, half);
    } else if shape == 1 {
        hit = bars(p, half);
    } else if shape == 2 {
        hit = circle(p, half);
    } else {
        // A disc from a third of its size out to all of it, thin in the middle, within a line.
        let level = value(0);
        let radius = min(half.x, half.y) * (1.0 + 2.0 * level) / 3.0;
        let r = length(p);
        hit = vec2<f32>(abs(r - radius + visual.line.x * 0.5) - visual.line.x * 0.5, level);
        let out = clamp(r / max(radius, 1.0), 0.0, 1.0);
        fill = cover(r - radius) * mix(0.15, 0.7, out * out) * mix(0.35, 1.0, level);
    }
    let color = mix(visual.quiet.rgb, visual.loud.rgb, clamp(hit.y, 0.0, 1.0));
    let alpha = max(cover(hit.x), fill) * visual.flags.z;
    return vec4<f32>(color * alpha, alpha) + under * (1.0 - alpha);
}
