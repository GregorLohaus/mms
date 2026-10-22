// A wavetable as a stack of frames receding into depth: frame 0 at the front left, the last at the
// back right. Each frame is one instance drawn as a constant-width line strip; one extra instance is
// the waveform at the current position, interpolated between frames and drawn on top.

struct Table {
    // premultiplied, in the framebuffer's encoding
    color: vec4<f32>,
    // rows, points, position 0..1, line width in pixels
    info: vec4<f32>,
    // viewport width and height in pixels, unused, unused
    size: vec4<f32>,
};

@group(0) @binding(0) var<uniform> table: Table;
@group(0) @binding(1) var frames: texture_2d<f32>;

struct Varying {
    @builtin(position) position: vec4<f32>,
    @location(0) alpha: f32,
};

fn value(row: f32, i: i32) -> f32 {
    let rows = i32(table.info.x);
    let points = i32(table.info.y);
    let k = clamp(i, 0, points - 1);
    let a = clamp(i32(floor(row)), 0, rows - 1);
    let b = min(a + 1, rows - 1);
    let t = row - f32(a);
    return mix(textureLoad(frames, vec2<i32>(k, a), 0).x, textureLoad(frames, vec2<i32>(k, b), 0).x, t);
}

// Where a point of a frame at depth d (0 front, 1 back) lands, in pixels from the top left.
fn place(d: f32, i: i32, v: f32) -> vec2<f32> {
    let points = table.info.y;
    let x = 0.04 + d * 0.26 + f32(i) / (points - 1.0) * 0.66;
    let y = 0.72 - d * 0.44 - v * 0.21 * (1.0 - 0.3 * d);
    return vec2<f32>(x, y) * table.size.xy;
}

@vertex
fn vs_table(@builtin(vertex_index) vid: u32, @builtin(instance_index) instance: u32) -> Varying {
    let rows = table.info.x;
    let current = instance == u32(rows);
    let row = select(f32(instance), table.info.z * (rows - 1.0), current);
    let d = row / max(rows - 1.0, 1.0);
    let i = i32(vid / 2u);
    let side = select(-1.0, 1.0, (vid & 1u) == 1u);
    let here = place(d, i, value(row, i));
    let dir = normalize(place(d, i + 1, value(row, i + 1)) - place(d, i - 1, value(row, i - 1)) + vec2<f32>(1e-4, 0.0));
    let width = select(table.info.w, table.info.w * 2.2, current);
    let p = here + vec2<f32>(-dir.y, dir.x) * side * width * 0.5;
    var out: Varying;
    out.position = vec4<f32>(p.x / table.size.x * 2.0 - 1.0, 1.0 - p.y / table.size.y * 2.0, 0.0, 1.0);
    let near = 1.0 - clamp(abs(d - table.info.z) * 4.0, 0.0, 1.0);
    out.alpha = select(0.16 + 0.42 * near * near, 1.0, current) * (1.0 - 0.35 * d);
    return out;
}

@fragment
fn fs_table(in: Varying) -> @location(0) vec4<f32> {
    return table.color * in.alpha;
}
