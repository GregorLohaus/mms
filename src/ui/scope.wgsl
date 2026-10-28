// The Scope panel's plot, one fragment per pixel. `data` row 0 holds each layer's colour; rows 1 to
// `layers` each layer's stretches, lowest and highest (x, y); the row after them the sum's. Each
// stretch is a point at the middle of its column, joined to its neighbours by straight segments, so
// a window with fewer samples than pixels still draws one smooth trace. A line is drawn along the
// highest and the lowest, anti-aliased by its distance from the pixel with a soft glow around it,
// over a faint fill between them. Layers draw in their colours under the sum.

struct Scope {
    // plot width and height in pixels, stretches across, zoom
    size: vec4<f32>,
    // layers, what to show (0 the sum, 1 the layers, 2 both), whether there is a sum, the head (0..1, below 0 none)
    counts: vec4<f32>,
    // lines across, lines to a bar, pixels per point, unused
    grid: vec4<f32>,
    // premultiplied, in the framebuffer's encoding
    background: vec4<f32>,
    bar: vec4<f32>,
    beat: vec4<f32>,
    sum: vec4<f32>,
    head: vec4<f32>,
};

@group(0) @binding(0) var<uniform> scope: Scope;
@group(0) @binding(1) var data: texture_2d<f32>;

struct Varying {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_scope(@builtin(vertex_index) i: u32) -> Varying {
    let uv = vec2<f32>(f32(i & 1u), f32(i >> 1u));
    var out: Varying;
    out.position = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.uv = uv;
    return out;
}

fn over(top: vec4<f32>, under: vec4<f32>) -> vec4<f32> {
    return top + under * (1.0 - top.a);
}

// A level's height in pixels from the top, enlarged by the zoom and kept inside the plot.
fn height(v: f32) -> f32 {
    let half = scope.size.y * 0.5 - 4.0;
    return scope.size.y * 0.5 - clamp(v * scope.size.w, -1.0, 1.0) * half;
}

// How far `p` is from the segment from `a` to `b`.
fn segment(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let ab = b - a;
    let t = clamp(dot(p - a, ab) / max(dot(ab, ab), 1e-6), 0.0, 1.0);
    return length(p - (a + ab * t));
}

// How much of a line `width` pixels wide covers a pixel `d` from its middle, and its glow.
fn line(d: f32, width: f32) -> f32 {
    return clamp(width * 0.5 + 0.5 - d, 0.0, 1.0) + 0.18 * exp(-d / (2.5 * scope.grid.z));
}

// How much `row` covers pixel `p`: its fill between its highest and lowest, at `fill`, and the lines
// along them, `width` pixels wide.
fn trace(row: i32, p: vec2<f32>, fill: f32, width: f32) -> f32 {
    let n = scope.size.z;
    let spacing = scope.size.x / n;
    let at = p.x / spacing - 0.5;
    let first = i32(floor(at)) - 3;
    // The column's neighbourhood: seven points each side of it, highest and lowest, in pixels.
    var hi: array<vec2<f32>, 8>;
    var lo: array<vec2<f32>, 8>;
    var top = 1e9;
    var bottom = -1e9;
    for (var k = 0; k < 8; k++) {
        let i = first + k;
        let v = textureLoad(data, vec2<i32>(clamp(i, 0, i32(n) - 1), row), 0).xy;
        let x = (f32(i) + 0.5) * spacing;
        hi[k] = vec2<f32>(x, height(v.y));
        lo[k] = vec2<f32>(x, height(v.x));
        top = min(top, hi[k].y);
        bottom = max(bottom, lo[k].y);
    }
    // The fill: between the lines through the two points either side of the pixel.
    let t = fract(at);
    let upper = mix(hi[3].y, hi[4].y, t);
    let lower = mix(lo[3].y, lo[4].y, t);
    var cover = fill * clamp(p.y - upper + 0.5, 0.0, 1.0) * clamp(lower - p.y + 0.5, 0.0, 1.0);
    // The lines, only near the neighbourhood's reach: past it the glow has died away.
    let reach = 12.0 * scope.grid.z;
    if p.y > top - reach && p.y < bottom + reach {
        var near_hi = 1e9;
        var near_lo = 1e9;
        for (var k = 0; k < 7; k++) {
            near_hi = min(near_hi, segment(p, hi[k], hi[k + 1]));
            near_lo = min(near_lo, segment(p, lo[k], lo[k + 1]));
        }
        cover = cover + line(near_hi, width) + line(near_lo, width);
    }
    return clamp(cover, 0.0, 1.0);
}

@fragment
fn fs_scope(in: Varying) -> @location(0) vec4<f32> {
    let p = in.uv * scope.size.xy;
    var color = scope.background;
    // The beat and bar lines, a point wide, and the line through the middle.
    let lines = scope.grid.x;
    let at = in.uv.x * lines;
    let k = round(at);
    let across = abs(at - k) * scope.size.x / lines;
    let grid = clamp(scope.grid.z * 0.5 + 0.5 - across, 0.0, 1.0);
    if grid > 0.0 && k < lines {
        let bar = scope.grid.y > 0.0 && (k - floor(k / scope.grid.y) * scope.grid.y) < 0.5;
        color = over(select(scope.beat, scope.bar, bar) * grid, color);
    }
    let middle = clamp(scope.grid.z * 0.5 + 0.5 - abs(p.y - scope.size.y * 0.5), 0.0, 1.0);
    color = over(scope.beat * middle, color);
    let layers = i32(scope.counts.x);
    let show = i32(scope.counts.y);
    let width = 1.25 * scope.grid.z;
    if show != 0 {
        let fill = select(0.3, 0.18, show == 2);
        for (var l = 0; l < layers; l++) {
            let cover = trace(1 + l, p, fill, width);
            if cover > 0.0 {
                color = over(textureLoad(data, vec2<i32>(l, 0), 0) * cover, color);
            }
        }
    }
    // The sum: over the layers, a little thinner and dimmer, so their colours show at its edges.
    if scope.counts.z > 0.5 {
        let both = show == 2;
        let cover = trace(1 + layers, p, select(0.0, 0.3, show == 0), select(width, 0.9 * scope.grid.z, both));
        color = over(scope.sum * cover * select(1.0, 0.8, both), color);
    }
    if scope.counts.w >= 0.0 {
        let head = clamp(scope.grid.z * 0.5 + 0.5 - abs(p.x - scope.counts.w * scope.size.x), 0.0, 1.0);
        color = over(scope.head * head, color);
    }
    return color;
}
