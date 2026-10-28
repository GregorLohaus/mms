// The Scope panel's plot, one fragment per pixel. `data` row 0 holds each layer's colour; rows 1 to
// `layers` each layer's stretches, lowest and highest (x, y); the row after them the sum's. Layers
// are bands over one another in their colours; the sum is a band of its own, or its two edges over
// the layers. Under them the beat and bar lines; over them the head where the sound last came.

struct Scope {
    // plot width and height in pixels, stretches across, zoom
    size: vec4<f32>,
    // layers, what to show (0 the sum, 1 the layers, 2 both), whether there is a sum, the head (0..1, below 0 none)
    counts: vec4<f32>,
    // lines across, lines to a bar, unused, unused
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

// The lowest and highest of `row` over the pixel column starting at `x` (0..1 across): every
// stretch the column covers, so no peak is lost in a narrow plot.
fn span(row: i32, x: f32) -> vec2<f32> {
    let n = scope.size.z;
    let first = i32(floor(x * n));
    let last = max(first, i32(ceil((x + 1.0 / scope.size.x) * n)) - 1);
    var lo = 1e9;
    var hi = -1e9;
    for (var i = first; i <= min(last, first + 16); i++) {
        let v = textureLoad(data, vec2<i32>(clamp(i, 0, i32(n) - 1), row), 0).xy;
        lo = min(lo, v.x);
        hi = max(hi, v.y);
    }
    return vec2<f32>(lo, hi);
}

// A level's height in pixels from the top, enlarged by the zoom and kept inside the plot.
fn height(v: f32) -> f32 {
    let half = scope.size.y * 0.5 - 4.0;
    return scope.size.y * 0.5 - clamp(v * scope.size.w, -1.0, 1.0) * half;
}

// Whether pixel row `y` is in the band from the lowest to the highest of `s`, at least a pixel thick.
fn inside(s: vec2<f32>, y: f32) -> bool {
    let top = height(s.y);
    let bottom = max(height(s.x), top + 1.0);
    return y >= top - 0.5 && y <= bottom + 0.5;
}

// Whether pixel row `y` is on the line from the previous column's `a` to this column's `b`.
fn on_edge(a: f32, b: f32, y: f32) -> bool {
    let ya = height(a);
    let yb = height(b);
    return y >= min(ya, yb) - 0.7 && y <= max(ya, yb) + 0.7;
}

@fragment
fn fs_scope(in: Varying) -> @location(0) vec4<f32> {
    let p = in.uv * scope.size.xy;
    var color = scope.background;
    let lines = scope.grid.x;
    let at = in.uv.x * lines;
    let k = round(at);
    if abs(at - k) * scope.size.x / lines < 0.5 && k < lines {
        let bar = scope.grid.y > 0.0 && (k - floor(k / scope.grid.y) * scope.grid.y) < 0.5;
        color = select(scope.beat, scope.bar, bar);
    }
    if abs(p.y - scope.size.y * 0.5) < 0.5 {
        color = over(scope.beat, color);
    }
    let layers = i32(scope.counts.x);
    let show = i32(scope.counts.y);
    if show != 0 {
        for (var l = 0; l < layers; l++) {
            if inside(span(1 + l, in.uv.x), p.y) {
                color = over(textureLoad(data, vec2<i32>(l, 0), 0), color);
            }
        }
    }
    if scope.counts.z > 0.5 {
        let s = span(1 + layers, in.uv.x);
        if show == 0 && inside(s, p.y) {
            color = over(scope.sum, color);
        }
        if show == 2 {
            let before = span(1 + layers, in.uv.x - 1.0 / scope.size.x);
            if on_edge(before.y, s.y, p.y) || on_edge(before.x, s.x, p.y) {
                color = over(scope.sum, color);
            }
        }
    }
    if scope.counts.w >= 0.0 && abs(p.x - scope.counts.w * scope.size.x) < 0.5 {
        color = over(scope.head, color);
    }
    return color;
}
