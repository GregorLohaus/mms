// A sound's wave, inside egui's own render pass (see waveform.rs). `columns` holds, for all the waves of a
// frame, a texel for each column of pixels: how low and how high the wave gets in it, its colour's two weights in one number,
// and how solid its fill is, from 0 to 1. A column with nothing in it has its low above its high.
//
// The trace joins the columns' middles by straight segments, so it is one smooth trace however close:
// a line along the highest and the lowest, anti-aliased by its distance from the pixel with a faint
// halo around it, over a fill between them. Each column is a strip of its own, one pixel wide and no
// higher than what is drawn in it. All the columns beside it have to do with it is found once for the strip,
// in the vertex shader: from where to where each line goes in it, as the line is a graph and so covers
// one stretch of each column. A pixel only has to see where between those it is, which costs the same
// however dense the wave is.
//
// An area is what is between two lines, and has two texels for each column: how far down each line is
// where the area begins in it, at one place on the way and where it ends, with how much of the column is
// before that place, and after it. Both lines go straight between those, so how much of each pixel is
// between them is found exactly, however steep they are and where they cross too.

struct Wave {
    // premultiplied, in the framebuffer's encoding; the colours the weights mix: spectrum: bass, mids,
    // highs; loudness: quiet, unused, loud
    color: vec4<f32>,
    c1: vec4<f32>,
    c2: vec4<f32>,
    c3: vec4<f32>,
    // width and height in pixels, columns across the width, columns before the first of them
    size: vec4<f32>,
    // columns in all, tint (0 flat, 1 spectrum, 2 loudness), where in `columns` the first is, unused
    count: vec4<f32>,
    // half the line's width in pixels, how strong its halo is, how far that goes, unused
    line: vec4<f32>,
    // how opaque the fill is where it is the least and the most solid, and all of it, unused
    fill: vec4<f32>,
};

@group(0) @binding(0) var<uniform> wave: Wave;
@group(0) @binding(1) var columns: texture_2d<f32>;

const ROW: i32 = 1024;
// How many columns on either side a line's edge is looked for in: as far as the widest reaches.
const NEAR: i32 = 3;

fn column(i: i32) -> vec4<f32> {
    let k = i32(wave.count.z) + clamp(i, 0, i32(wave.count.x) - 1);
    return textureLoad(columns, vec2<i32>(k % ROW, k / ROW), 0);
}

// A level's height in pixels from the top.
fn height(v: f32) -> f32 {
    return (0.5 - v * 0.5) * wave.size.y;
}

// The colour of a column by its weights.
fn tinted(weights: f32) -> vec4<f32> {
    let first = floor(weights) / 4095.0;
    if wave.count.y > 1.5 {
        return mix(wave.c1, wave.c3, first);
    } else if wave.count.y > 0.5 {
        let last = min(fract(weights) / 0.999, 1.0 - first);
        return wave.c1 * first + wave.c2 * (1.0 - first - last) + wave.c3 * last;
    }
    return wave.color;
}

fn place(across: f32, y: f32) -> vec4<f32> {
    return vec4<f32>(across / wave.size.z * 2.0 - 1.0, 1.0 - y / wave.size.y * 2.0, 0.0, 1.0);
}

struct Strip {
    @builtin(position) position: vec4<f32>,
    // in pixels from the top
    @location(0) y: f32,
    // for the line along the highest and the one along the lowest: from where, and until where, it is
    // whole (x), it is fainter by a third and by two, and it is gone (w)
    @location(1) @interpolate(flat) high_top: vec4<f32>,
    @location(2) @interpolate(flat) high_foot: vec4<f32>,
    @location(3) @interpolate(flat) low_top: vec4<f32>,
    @location(4) @interpolate(flat) low_foot: vec4<f32>,
    // from where to where it is filled, and how opaque
    @location(5) @interpolate(flat) fill: vec3<f32>,
    @location(6) @interpolate(flat) color: vec4<f32>,
};

// From where to where what is within `r` of the segment from `a` to `b` reaches in the column at 0,
// taken together with `reach`.
fn within(reach: vec2<f32>, a: vec2<f32>, b: vec2<f32>, r: f32) -> vec2<f32> {
    let start = max(a.x, -r);
    let end = min(b.x, r);
    if start > end {
        return reach;
    }
    // A circle as large going along the segment gets the furthest up and down in the column where the
    // segment is square to the way there, or at an end.
    let slope = (b.y - a.y) / max(b.x - a.x, 1.0);
    let square = slope * r / sqrt(1.0 + slope * slope);
    let up = clamp(-square, start, end);
    let down = clamp(square, start, end);
    return vec2<f32>(
        min(reach.x, a.y + (up - a.x) * slope - sqrt(max(r * r - up * up, 0.0))),
        max(reach.y, a.y + (down - a.x) * slope + sqrt(max(r * r - down * down, 0.0))),
    );
}

// From where to where what is within `r` of the line along the highest reaches in the column `here`,
// which is `own`, and what is within it of the one along the lowest.
fn edges(here: i32, own: vec4<f32>, r: f32) -> vec4<f32> {
    var high = vec2<f32>(1e9, -1e9);
    var low = high;
    let near = min(i32(ceil(r)), NEAR);
    // To the right, and to the left as in a mirror.
    for (var side = -1; side <= 1; side += 2) {
        var a = own;
        for (var k = 1; k <= max(near, 1); k++) {
            var b = column(here + side * k);
            // At a gap the trace ends in the column before it.
            let there = b.x <= b.y;
            b = select(a, b, there);
            let x = vec2<f32>(f32(k - 1), select(f32(k - 1), f32(k), there));
            high = within(high, vec2<f32>(x.x, height(a.y)), vec2<f32>(x.y, height(b.y)), r);
            low = within(low, vec2<f32>(x.x, height(a.x)), vec2<f32>(x.y, height(b.x)), r);
            if !there {
                break;
            }
            a = b;
        }
    }
    return vec4<f32>(high, low);
}

@vertex
fn vs_trace(@builtin(vertex_index) corner: u32, @builtin(instance_index) strip: u32) -> Strip {
    let here = i32(strip) + i32(wave.size.w);
    let own = column(here);
    var out: Strip;
    if own.x > own.y {
        // A gap: no strip.
        out.position = vec4<f32>(-1.0, 1.0, 0.0, 1.0);
        return out;
    }
    let whole = max(wave.line.x - 0.5, 0.0);
    let gone = wave.line.x + 0.5;
    let first = edges(here, own, whole);
    let second = edges(here, own, mix(whole, gone, 1.0 / 3.0));
    let third = edges(here, own, mix(whole, gone, 2.0 / 3.0));
    let last = edges(here, own, gone);
    out.high_top = vec4<f32>(first.x, second.x, third.x, last.x);
    out.high_foot = vec4<f32>(first.y, second.y, third.y, last.y);
    out.low_top = vec4<f32>(first.z, second.z, third.z, last.z);
    out.low_foot = vec4<f32>(first.w, second.w, third.w, last.w);
    let middle = vec2<f32>(height(own.y), height(own.x));
    out.fill = vec3<f32>(middle, mix(wave.fill.x, wave.fill.y, own.w));
    out.color = tinted(own.z) * wave.fill.z;
    // As high as what is drawn, with the halo until it has died away.
    let past = 1.0 + select(0.0, 6.0 * wave.line.z, wave.line.y > 0.0);
    let top = max(min(out.high_top.w, out.low_top.w) - past, 0.0);
    let bottom = min(max(out.high_foot.w, out.low_foot.w) + past, wave.size.y);
    out.y = select(top, bottom, corner > 1u);
    out.position = place(f32(strip) + f32(corner & 1u), out.y);
    return out;
}

// How far a pixel is from the middle of a line, `past` saying how far it is past where the line is
// whole, fainter by a third and by two, and gone. Past that it is as far as it looks, up or down.
fn away(past: vec4<f32>, whole: f32, gone: f32) -> f32 {
    let share = clamp(past.xyz / max(past.xyz - past.yzw, vec3<f32>(1e-3)), vec3<f32>(0.0), vec3<f32>(1.0));
    return whole + (share.x + share.y + share.z) * (gone - whole) / 3.0 + max(past.w, 0.0);
}

// How much of a line covers a pixel at `y`, and its halo.
fn line(y: f32, top: vec4<f32>, foot: vec4<f32>) -> f32 {
    let whole = max(wave.line.x - 0.5, 0.0);
    let gone = wave.line.x + 0.5;
    let d = max(away(top - y, whole, gone), away(y - foot, whole, gone));
    return clamp(gone - d, 0.0, 1.0) + wave.line.y * exp(-d / wave.line.z);
}

@fragment
fn fs_trace(in: Strip) -> @location(0) vec4<f32> {
    let fill = in.fill.z * clamp(in.y - in.fill.x + 0.5, 0.0, 1.0) * clamp(in.fill.y - in.y + 0.5, 0.0, 1.0);
    return in.color * min(fill + line(in.y, in.high_top, in.high_foot) + line(in.y, in.low_top, in.low_foot), 1.0);
}

struct Between {
    @builtin(position) position: vec4<f32>,
    // in pixels from the top
    @location(0) y: f32,
    // the two texels
    @location(1) @interpolate(flat) one: vec4<f32>,
    @location(2) @interpolate(flat) other: vec4<f32>,
};

@vertex
fn vs_area(@builtin(vertex_index) corner: u32, @builtin(instance_index) strip: u32) -> Between {
    let k = i32(wave.count.z) + 2 * i32(strip);
    var out: Between;
    out.one = textureLoad(columns, vec2<i32>(k % ROW, k / ROW), 0);
    out.other = textureLoad(columns, vec2<i32>((k + 1) % ROW, (k + 1) / ROW), 0);
    let high = min(out.one.xyz, out.other.xyz);
    let low = max(out.one.xyz, out.other.xyz);
    let top = floor(min(min(high.x, high.y), high.z));
    let foot = ceil(max(max(low.x, low.y), low.z));
    out.y = clamp(select(top, foot, corner > 1u), 0.0, wave.size.y);
    out.position = place(f32(strip) + f32(corner & 1u), out.y);
    return out;
}

// How much of the pixel at `y` is below a line that goes from `a` to `b` across it.
fn below(y: f32, a: f32, b: f32) -> f32 {
    let left = y + 0.5 - a;
    let right = y + 0.5 - b;
    if abs(right - left) < 0.05 {
        return clamp((left + right) * 0.5, 0.0, 1.0);
    }
    // What the share at one place adds up to on the way.
    let start = clamp(left, 0.0, 1.0);
    let end = clamp(right, 0.0, 1.0);
    return ((end * end - start * start) * 0.5 + max(right - 1.0, 0.0) - max(left - 1.0, 0.0)) / (right - left);
}

// How much of the pixel at `y` is between two lines, each from its x to its y.
fn between(y: f32, one: vec2<f32>, other: vec2<f32>) -> f32 {
    let apart = other - one;
    if apart.x * apart.y >= 0.0 {
        return abs(below(y, one.x, one.y) - below(y, other.x, other.y));
    }
    let share = apart.x / (apart.x - apart.y);
    let meet = mix(one.x, one.y, share);
    return share * abs(below(y, one.x, meet) - below(y, other.x, meet)) + (1.0 - share) * abs(below(y, meet, one.y) - below(y, meet, other.y));
}

@fragment
fn fs_area(in: Between) -> @location(0) vec4<f32> {
    return wave.color * (in.one.w * between(in.y, in.one.xy, in.other.xy) + in.other.w * between(in.y, in.one.yz, in.other.yz));
}
