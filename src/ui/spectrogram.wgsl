// A scrolling spectrogram, one fragment per pixel. `levels` is a ring of spectra, a row each in
// the order they came, `bins` texels of dB a row, linear in frequency; the newest row is the one
// before `ring.x`. Across the plot runs time (oldest at the left), up it frequency on a log scale
// from `freqs.x` to `freqs.y` Hz. Each pixel takes the loudest of a few points of the bins it
// covers, so the highs, where many bins share a pixel, keep their peaks, and is coloured from the
// theme's ramp by where its level lies between `range.x` and `range.y` dB (squared).

struct Spectrogram {
    // next row to write, rows in the ring, bins a row, Hz a bin
    ring: vec4<f32>,
    // lowest and highest frequency shown, tilt in dB an octave around 1 kHz, stops in the ramp
    freqs: vec4<f32>,
    // floor and ceiling in dB, plot height in pixels, unused
    range: vec4<f32>,
    // the colour ramp, from the floor up: premultiplied, in the framebuffer's encoding
    ramp: array<vec4<f32>, 8>,
};

@group(0) @binding(0) var<uniform> spectrogram: Spectrogram;
@group(0) @binding(1) var levels: texture_2d<f32>;

struct Varying {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_spectrogram(@builtin(vertex_index) i: u32) -> Varying {
    let uv = vec2<f32>(f32(i & 1u), f32(i >> 1u));
    var out: Varying;
    out.position = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.uv = uv;
    return out;
}

// The level of `bin` (fractional, between two bins) in ring row `row`.
fn level(row: i32, bin: f32) -> f32 {
    let last = i32(spectrogram.ring.z) - 1;
    let i = clamp(i32(floor(bin)), 0, last);
    let t = clamp(bin - f32(i), 0.0, 1.0);
    let a = textureLoad(levels, vec2<i32>(i, row), 0).x;
    let b = textureLoad(levels, vec2<i32>(min(i + 1, last), row), 0).x;
    return mix(a, b, t);
}

fn hz(h: f32) -> f32 {
    return spectrogram.freqs.x * pow(spectrogram.freqs.y / spectrogram.freqs.x, clamp(h, 0.0, 1.0));
}

fn ramp(t: f32) -> vec4<f32> {
    let stops = i32(spectrogram.freqs.w);
    let at = clamp(t, 0.0, 1.0) * f32(stops - 1);
    let i = min(i32(floor(at)), stops - 2);
    return mix(spectrogram.ramp[i], spectrogram.ramp[i + 1], at - f32(i));
}

@fragment
fn fs_spectrogram(in: Varying) -> @location(0) vec4<f32> {
    let rows = i32(spectrogram.ring.y);
    // The oldest row is the next one to be written.
    let age = clamp(i32(floor(in.uv.x * f32(rows))), 0, rows - 1);
    let row = (i32(spectrogram.ring.x) + age) % rows;
    let h = 1.0 - in.uv.y;
    let pixel = 1.0 / max(spectrogram.range.z, 1.0);
    let low = hz(h - pixel * 0.5) / spectrogram.ring.w;
    let high = hz(h + pixel * 0.5) / spectrogram.ring.w;
    var db = -1000.0;
    for (var k = 0; k < 4; k++) {
        db = max(db, level(row, mix(low, high, (f32(k) + 0.5) / 4.0)));
    }
    db += spectrogram.freqs.z * log2(hz(h) / 1000.0);
    // Squared, so the ramp's dark end takes the quiet half of the range, where most bins of a mix
    // lie, and its colours are left for what stands out.
    let t = clamp((db - spectrogram.range.x) / (spectrogram.range.y - spectrogram.range.x), 0.0, 1.0);
    return ramp(t * t);
}
