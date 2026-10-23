// An effect's spectrum before and after it, one fragment per pixel of the plot. Row 0 of `levels`
// is the input, row 1 the output: one height (0 bottom, 1 top) per column, evenly spaced across
// the plot and interpolated between. The input is a faint fill; the output a fill in its band's
// colour with a glowing line along its top. Both fade toward the bottom.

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

// The height of `row` at `x` (0..1 across the plot).
fn level(row: i32, x: f32) -> f32 {
    let columns = spectrum.bands.z;
    let at = clamp(x, 0.0, 1.0) * (columns - 1.0);
    let a = i32(floor(at));
    let b = min(a + 1, i32(columns) - 1);
    return mix(textureLoad(levels, vec2<i32>(a, row), 0).x, textureLoad(levels, vec2<i32>(b, row), 0).x, at - f32(a));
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

// A fill under `top`, strongest at the curve and fading to `floor` of that at the bottom.
fn fill(h: f32, top: f32, floor: f32) -> f32 {
    if h > top || top <= 0.0 {
        return 0.0;
    }
    return mix(floor, 1.0, h / top);
}

@fragment
fn fs_spectrum(in: Varying) -> @location(0) vec4<f32> {
    let size = spectrum.size.xy;
    let x = in.uv.x;
    let h = 1.0 - in.uv.y;
    let before = level(0, x);
    let after = level(1, x);

    var out = spectrum.before * 0.35 * fill(h, before, 0.1);

    // The line's distance across the curve rather than straight down, so steep slopes stay as thick.
    let px = 1.0 / size.x;
    let slope = (level(1, x + px) - level(1, x - px)) * 0.5 * size.y;
    let across = abs(h - after) * size.y / sqrt(1.0 + slope * slope);
    let line = clamp(spectrum.size.z * 0.5 + 0.5 - across, 0.0, 1.0);
    let glow = exp(-across / 5.0) * 0.25;
    let alpha = clamp(0.45 * fill(h, after, 0.08) + line + glow * step(0.002, after), 0.0, 1.0);
    let color = band(x) * alpha;
    return color + out * (1.0 - color.a);
}
