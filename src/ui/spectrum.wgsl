// An effect's spectrum before and after it, one fragment per pixel of the plot. Row 0 of `levels`
// is the input, row 1 the output: one height (0 bottom, 1 top) per column, evenly spaced across
// the plot, with a smooth curve through them. The input is a faint fill; the output a fill in its
// band's colour with a glowing line along its top. Both fade toward the bottom.

struct Spectrum {
    // premultiplied, in the framebuffer's encoding
    before: vec4<f32>,
    low: vec4<f32>,
    mid: vec4<f32>,
    high: vec4<f32>,
    // the two crossovers across the plot (0..1), columns, unused
    bands: vec4<f32>,
    // plot width and height in pixels, line width in pixels, unused
    size: vec4<f32>,
};

@group(0) @binding(0) var<uniform> spectrum: Spectrum;
@group(0) @binding(1) var levels: texture_2d<f32>;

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

// The height of `row` at `x` (0..1 across the plot): a Catmull-Rom curve through the columns, so
// peaks come out round rather than as corners.
fn level(row: i32, x: f32) -> f32 {
    let at = clamp(x, 0.0, 1.0) * (spectrum.bands.z - 1.0);
    let i = i32(floor(at));
    let t = at - f32(i);
    let p0 = column(row, i - 1);
    let p1 = column(row, i);
    let p2 = column(row, i + 1);
    let p3 = column(row, i + 2);
    let curve = 0.5 * (2.0 * p1 + (p2 - p0) * t + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t * t + (3.0 * p1 - p0 - 3.0 * p2 + p3) * t * t * t);
    return clamp(curve, 0.0, 1.0);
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

// A fill under `top`: full just under the curve, fading to `floor` further down. The fade goes by
// depth below the curve, the same in every column, so neighbouring columns blend smoothly.
fn fill(h: f32, top: f32, floor: f32) -> f32 {
    if h > top || top <= 0.0 {
        return 0.0;
    }
    return mix(floor, 1.0, exp(-(top - h) / 0.35));
}

// How far the pixel at `x` (0..1 across) and `h` (0..1 up) is from the curve of `row`, in pixels:
// the nearest of the curve's segments within a few pixels either side.
fn distance(row: i32, x: f32, h: f32) -> f32 {
    let size = spectrum.size.xy;
    let p = vec2<f32>(0.0, h * size.y);
    var best = 1e9;
    var a = vec2<f32>(-8.0, level(row, x - 8.0 / size.x) * size.y);
    for (var k = -7; k <= 8; k++) {
        let b = vec2<f32>(f32(k), level(row, x + f32(k) / size.x) * size.y);
        let ab = b - a;
        let t = clamp(dot(p - a, ab) / max(dot(ab, ab), 1e-6), 0.0, 1.0);
        best = min(best, length(p - (a + ab * t)));
        a = b;
    }
    return best;
}

@fragment
fn fs_spectrum(in: Varying) -> @location(0) vec4<f32> {
    let x = in.uv.x;
    let h = 1.0 - in.uv.y;
    let before = level(0, x);
    let after = level(1, x);

    let out = spectrum.before * 0.35 * fill(h, before, 0.1);

    let across = distance(1, x, h);
    let line = clamp(spectrum.size.z * 0.5 + 0.5 - across, 0.0, 1.0);
    let glow = exp(-across / 5.0) * 0.25 * step(0.002, after);
    let alpha = clamp(0.45 * fill(h, after, 0.08) + line + glow, 0.0, 1.0);
    let color = band(x) * alpha;
    return color + out * (1.0 - color.a);
}
