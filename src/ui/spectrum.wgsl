// An effect's spectrum before and after it, one fragment per pixel of the plot. Row 0 of `levels`
// is the input, row 1 the output: one height (0 bottom, 1 top) per column, evenly spaced across
// the plot, with a smooth curve through them. The input is a faint fill; the output a fill in its
// band's colour with a line along its top. Each fill is the same all the way down.

struct Spectrum {
    // premultiplied, in the framebuffer's encoding
    before: vec4<f32>,
    low: vec4<f32>,
    mid: vec4<f32>,
    high: vec4<f32>,
    // the two crossovers across the plot (0..1), columns, how opaque the input's fill is
    bands: vec4<f32>,
    // plot width and height in pixels, line width in pixels, how opaque the output's fill is
    size: vec4<f32>,
};

@group(0) @binding(0) var<uniform> spectrum: Spectrum;
@group(0) @binding(1) var levels: texture_2d<f32>;

// How many pixels to either side the line is looked for in: further than half its width.
const NEAR: i32 = 4;

struct Varying {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_spectrum(@builtin(vertex_index) i: u32) -> Varying {
    let uv = vec2<f32>(f32(i & 1u), f32(i >> 1u));
    var out: Varying;
    out.position = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.uv = uv;
    return out;
}

fn column(row: i32, i: i32) -> f32 {
    return textureLoad(levels, vec2<i32>(clamp(i, 0, i32(spectrum.bands.z) - 1), row), 0).x;
}

// How many pixels high `row` is at `x` pixels across: a Catmull-Rom curve through the columns, so
// peaks come out round rather than as corners.
fn level(row: i32, x: f32) -> f32 {
    let at = clamp(x / spectrum.size.x, 0.0, 1.0) * (spectrum.bands.z - 1.0);
    let i = i32(floor(at));
    let t = at - f32(i);
    let p0 = column(row, i - 1);
    let p1 = column(row, i);
    let p2 = column(row, i + 1);
    let p3 = column(row, i + 2);
    let curve = 0.5 * (2.0 * p1 + (p2 - p0) * t + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t * t + (3.0 * p1 - p0 - 3.0 * p2 + p3) * t * t * t);
    return clamp(curve, 0.0, 1.0) * spectrum.size.y;
}

fn band(x: f32) -> vec4<f32> {
    if x < spectrum.bands.x {
        return spectrum.low;
    }
    if x < spectrum.bands.y {
        return spectrum.mid;
    }
    return spectrum.high;
}

// How much of the pixel `p` is under the curve of `row`: all of it but along the edge, which a steep
// curve leaves as soft as a level one.
fn under(row: i32, p: vec2<f32>) -> f32 {
    let slope = (level(row, p.x + 1.0) - level(row, p.x - 1.0)) * 0.5;
    return clamp((level(row, p.x) - p.y) / sqrt(1.0 + slope * slope) + 0.5, 0.0, 1.0);
}

// How far the pixel `p` is from the curve of `row`, in pixels: from the nearest of its segments close by.
fn distance(row: i32, p: vec2<f32>) -> f32 {
    var best = 1e9;
    var a = vec2<f32>(f32(-NEAR), level(row, p.x - f32(NEAR)) - p.y);
    for (var k = 1 - NEAR; k <= NEAR; k++) {
        let b = vec2<f32>(f32(k), level(row, p.x + f32(k)) - p.y);
        let ab = b - a;
        let t = clamp(-dot(a, ab) / dot(ab, ab), 0.0, 1.0);
        best = min(best, length(a + ab * t));
        a = b;
    }
    return best;
}

@fragment
fn fs_spectrum(in: Varying) -> @location(0) vec4<f32> {
    let p = vec2<f32>(in.uv.x, 1.0 - in.uv.y) * spectrum.size.xy;
    let line = clamp(spectrum.size.z * 0.5 + 0.5 - distance(1, p), 0.0, 1.0);
    let color = band(in.uv.x) * max(spectrum.size.w * under(1, p), line);
    let behind = spectrum.before * spectrum.bands.w * under(0, p);
    return color + behind * (1.0 - color.a);
}
