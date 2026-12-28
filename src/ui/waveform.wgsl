// Each column is (low, high, a, b): its band, plus colour weights. Spectrum columns carry the bass
// and high shares in a and b (mids are the rest); loudness columns carry the level in a.
// Draws one filled min/max band per pixel column, inside egui's own render pass. The viewport is the
// widget's rectangle, so uv spans it; +1 is the top edge and -1 the bottom.

struct Wave {
    // premultiplied, already in the framebuffer's encoding
    color: vec4<f32>,
    // column count, height in pixels, tint (0 flat, 1 spectrum, 2 loudness), opacity of a tinted one
    info: vec4<f32>,
    // spectrum: bass, mids, highs; loudness: quiet, unused, loud
    c1: vec4<f32>,
    c2: vec4<f32>,
    c3: vec4<f32>,
};

@group(0) @binding(0) var<uniform> wave: Wave;
@group(0) @binding(1) var columns: texture_2d<f32>;

const ROW: i32 = 1024;

struct Varying {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_wave(@builtin(vertex_index) i: u32) -> Varying {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0;
    var out: Varying;
    out.position = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>((p.x + 1.0) * 0.5, (1.0 - p.y) * 0.5);
    return out;
}

@fragment
fn fs_wave(in: Varying) -> @location(0) vec4<f32> {
    let n = i32(wave.info.x);
    let i = clamp(i32(floor(in.uv.x * f32(n))), 0, n - 1);
    let column = textureLoad(columns, vec2<i32>(i % ROW, i / ROW), 0);
    let v = column.xy;
    // An empty column is stored with its bottom above its top.
    if v.x > v.y {
        discard;
    }
    let y = 1.0 - in.uv.y * 2.0;
    let px = 2.0 / max(wave.info.y, 1.0);
    var lo = v.x;
    var hi = v.y;
    if hi - lo < px {
        let c = (lo + hi) * 0.5;
        lo = c - px * 0.5;
        hi = c + px * 0.5;
    }
    let coverage = clamp((hi - y) / px + 0.5, 0.0, 1.0) * clamp((y - lo) / px + 0.5, 0.0, 1.0);
    if coverage <= 0.0 {
        discard;
    }
    var color = wave.color;
    if wave.info.z > 1.5 {
        color = mix(wave.c1, wave.c3, clamp(column.z, 0.0, 1.0));
    } else if wave.info.z > 0.5 {
        let low = clamp(column.z, 0.0, 1.0);
        let high = clamp(column.w, 0.0, 1.0 - low);
        color = wave.c1 * low + wave.c2 * (1.0 - low - high) + wave.c3 * high;
    }
    return color * coverage * wave.info.w;
}
