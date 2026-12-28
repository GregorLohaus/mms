// The Visualizer: a sound as lines, bars, ridges, a spectrogram, a disc or many beads, over a picture
// or alone, in passes: `fs_form` or the beads draw it by itself as light, premultiplied, `fs_shine`
// takes that at half its size for the passes' spread to make its glow of, and `fs_lay` lays both over
// the picture. Every shape is a distance in pixels, covering a pixel at its edge by how much of it is
// inside.

struct Visual {
    // the form (0 lines, 1 bars, 2 a terrain, 3 a spectrogram, 4 a disc), how many values a row has,
    // how many rows, a pixel of a 1080-line picture in this one's
    form: vec4<f32>,
    // its middle and half its size, in pixels
    place: vec4<f32>,
    // the turn's cosine and sine, a line's thickness in pixels, a bar's as a share of its place
    line: vec4<f32>,
    // round, in blocks, mirrored up and down, mirrored to the sides
    flags: vec4<f32>,
    // how round a bar's corners are, where a circle starts, how much of what is under a line is
    // filled, a line stands on the foot
    shape: vec4<f32>,
    // how old the second row is and how much older each after it (1 the oldest), how much a trail
    // grows, how deep a terrain is
    past: vec4<f32>,
    // how much ripples out from a disc, coloured by place, unused, unused
    more: vec4<f32>,
    // its colours as light, the first to the last
    colors: array<vec4<f32>, 32>,
};

@group(0) @binding(0) var<uniform> visual: Visual;
@group(0) @binding(1) var values: texture_2d<f32>;

const PI = 3.14159265;

fn value(row: i32, i: i32) -> f32 {
    return value_at(values, row, i);
}

fn pixel() -> f32 {
    return visual.form.w;
}

fn on(flag: f32) -> bool {
    return flag > 0.5;
}

fn color(level: f32, place: f32) -> vec3<f32> {
    // Round a whole circle there and back, so that the last meets the first.
    let whole = on(visual.flags.x) && !on(visual.flags.w);
    let along = select(place, 1.0 - abs(2.0 * place - 1.0), whole);
    let at = clamp(select(level, along, on(visual.more.y)), 0.0, 1.0) * 31.0;
    let i = i32(at);
    return mix(visual.colors[i].rgb, visual.colors[min(i + 1, 31)].rgb, fract(at));
}

// How much of a pixel `d` pixels outside an edge is covered.
fn cover(d: f32) -> f32 {
    return clamp(0.5 - d, 0.0, 1.0);
}

// Draws `share` of a colour behind what is drawn so far.
fn behind(so_far: vec4<f32>, light: vec3<f32>, share: f32) -> vec4<f32> {
    return so_far + vec4<f32>(light, 1.0) * share * (1.0 - so_far.a);
}

fn segment(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let along = b - a;
    let t = clamp(dot(p - a, along) / max(dot(along, along), 1e-9), 0.0, 1.0);
    return length(p - a - along * t);
}

// How old a row is, 0 to 1.
fn age_of(row: i32) -> f32 {
    return select(visual.past.x + f32(row - 1) * visual.past.y, 0.0, row == 0);
}

// Where a pixel is round a circle, 0 to 1: from the top clockwise, or mirrored from the foot up both
// sides.
fn round_at(p: vec2<f32>) -> f32 {
    if on(visual.flags.w) {
        return atan2(abs(p.x), -p.y) / PI;
    }
    return fract(atan2(p.x, p.y) / (2.0 * PI) + 1.0);
}

fn round_point(at: f32, r: f32) -> vec2<f32> {
    if on(visual.flags.w) {
        return r * vec2<f32>(sin(at * PI), -cos(at * PI));
    }
    return r * vec2<f32>(sin(at * 2.0 * PI), cos(at * 2.0 * PI));
}

// Lines through the values, the one now over those of its trail.
fn curves(pixel_at: vec2<f32>, half: vec2<f32>) -> vec4<f32> {
    // After its points a row has how far it goes at most.
    let last = i32(visual.form.y) - 2;
    let round = on(visual.flags.x);
    let sides = on(visual.flags.w);
    let both = on(visual.flags.z);
    let stands = on(visual.shape.w);
    let outer = min(half.x, half.y);
    // Where a value of 0 is, and how far from there one of 1.
    var base = select(0.0, -half.y, stands && !both);
    var tall = select(half.y, 2.0 * half.y, stands && !both);
    if round {
        base = outer * visual.shape.y;
        tall = outer - base;
    }
    var out = vec4<f32>(0.0);
    for (var row = 0; row < i32(visual.form.z) && out.a < 0.995; row++) {
        let age = age_of(row);
        if age >= 1.0 {
            break;
        }
        let strength = select(0.7 * pow(1.0 - age, 1.5), 1.0, row == 0);
        let grown = max(1.0 + visual.past.z * age, 0.02);
        let p = pixel_at / grown;
        let thick = max(visual.line.z * mix(1.0, 0.6, age), 1.0) * 0.5 / grown;
        let edge = (thick + 1.0 / grown);
        // How far along the line the pixel is, how far off the base, and how long a step along it is.
        var along: f32;
        var off: f32;
        var spacing: f32;
        var q = p;
        if round {
            let r = length(p);
            along = round_at(p);
            off = r - base;
            spacing = max(r, 1.0) * select(2.0 * PI, PI, sides) / f32(last);
            q = vec2<f32>(select(p.x, abs(p.x), sides), p.y);
        } else {
            let span = select(2.0 * half.x, half.x, sides);
            q = vec2<f32>(select(p.x + half.x, abs(p.x), sides), p.y - base);
            along = q.x / span;
            off = q.y;
            spacing = span / f32(last);
            if q.x > span + edge || q.x < -edge {
                continue;
            }
        }
        if abs(off) > value(row, last + 1) * tall + edge + 1.0 {
            continue;
        }
        let at = along * f32(last);
        let reach = min(edge / spacing, 24.0);
        let first = i32(floor(at - reach));
        let furthest = i32(floor(at + reach));
        var d = 1e6;
        // The value the last segment ended at, and which that is.
        var known = -1;
        var end = 0.0;
        for (var k = first; k <= furthest; k++) {
            var i = k;
            if round && !sides {
                i = (k + last) % last;
            } else if k < 0 || k >= last {
                continue;
            }
            let u = f32(i) / f32(last);
            let v = f32(i + 1) / f32(last);
            let a = select(end, value(row, i) * tall, known != i);
            let b = value(row, i + 1) * tall;
            known = i + 1;
            end = b;
            if round {
                d = min(d, segment(q, round_point(u, base + a), round_point(v, base + b)));
                if both {
                    d = min(d, segment(q, round_point(u, max(base - a, 0.0)), round_point(v, max(base - b, 0.0))));
                }
            } else {
                let x = vec2<f32>(f32(i), f32(i + 1)) * spacing;
                d = min(d, segment(q, vec2<f32>(x.x, a), vec2<f32>(x.y, b)));
                if both {
                    d = min(d, segment(q, vec2<f32>(x.x, -a), vec2<f32>(x.y, -b)));
                }
            }
        }
        let loud = abs(off) / max(tall, 1.0);
        let light = color(loud, along);
        out = behind(out, light, cover((d - thick) * grown) * strength);
        if visual.shape.z > 0.0 && along >= 0.0 && along <= 1.0 {
            let i = clamp(i32(at), 0, last - 1);
            let line = mix(value(row, i), value(row, i + 1), clamp(at - f32(i), 0.0, 1.0)) * tall;
            // Between the base and the line, thinner toward the base.
            let within = select(min(off * sign(line), abs(line) - off * sign(line)), abs(line) - abs(off), both);
            let body = cover(-within * grown) * mix(0.35, 1.0, clamp(abs(off) / max(abs(line), 1.0), 0.0, 1.0));
            out = behind(out, light, body * visual.shape.z * strength);
        }
    }
    return out;
}

// How far a pixel is outside a box from `low` to `high`, its corners rounded.
fn box(p: vec2<f32>, low: vec2<f32>, high: vec2<f32>) -> f32 {
    let half = (high - low) * 0.5;
    let round = min(half.x, half.y) * visual.shape.x;
    let q = abs(p - (low + high) * 0.5) - half + vec2<f32>(round);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - round;
}

// A bar standing on 0, `q` across it and up: its share of a pixel, and how loud it is there. It can
// be `long`, is `tall`, and its peak is held at `peak`.
fn standing(q: vec2<f32>, wide: f32, gap: f32, long: f32, tall: f32, peak: f32) -> vec2<f32> {
    let least = pixel();
    var covered: f32;
    var loud = q.y / max(long, 1.0);
    // What is held is a bar of its own, lying on what is under it.
    var step = clamp(wide * 0.4, 2.0 * pixel(), 6.0 * pixel());
    var under = max(tall * long, least) + max(pixel() * 2.0, 1.0);
    if on(visual.flags.y) {
        // Blocks about half as high as they are wide, as far apart as the bars are.
        step = max(wide, 3.0 * pixel());
        let pitch = step + clamp(gap, 1.5 * pixel(), step * 0.6);
        let block = max(floor(q.y / pitch), 0.0);
        // The topmost comes in as the level rises through it.
        let lit = select(clamp(tall * long / pitch - block, 0.0, 1.0), 1.0, block < 0.5 && tall > 0.0);
        covered = cover(box(q, vec2<f32>(-wide, block * pitch), vec2<f32>(wide, block * pitch + step))) * lit;
        loud = (block + 0.5) * pitch / max(long, 1.0);
        under = max(floor(peak * long / pitch), 0.0) * pitch;
    } else {
        covered = cover(box(q, vec2<f32>(-wide, 0.0), vec2<f32>(wide, max(tall * long, least))));
        under = max(peak * long, under);
    }
    if peak > 0.004 {
        let held = cover(box(q, vec2<f32>(-wide, under), vec2<f32>(wide, under + step))) * smoothstep(0.004, 0.03, peak);
        if held > covered {
            return vec2<f32>(held, peak);
        }
    }
    return vec2<f32>(covered, loud);
}

fn bars(p: vec2<f32>, half: vec2<f32>) -> vec4<f32> {
    let n = i32(visual.form.y);
    let round = on(visual.flags.x);
    let sides = on(visual.flags.w);
    let both = on(visual.flags.z);
    let outer = min(half.x, half.y);
    let inner = outer * visual.shape.y;
    let r = length(p);
    var along: f32;
    var place: f32;
    if round {
        if r > outer + 12.0 * pixel() + 2.0 {
            return vec4<f32>(0.0);
        }
        along = round_at(p) * f32(n);
        place = max(inner, outer * 0.15) * select(2.0 * PI, PI, sides) / f32(n);
    } else {
        let span = select(2.0 * half.x, half.x, sides);
        place = span / f32(n);
        along = select(p.x + half.x, abs(p.x), sides) / place;
    }
    let wide = max(place * visual.line.w, 1.0) * 0.5;
    let at = i32(floor(along));
    var best = vec2<f32>(0.0);
    var at_place = 0.0;
    for (var k = at - 1; k <= at + 1; k++) {
        var i = k;
        if round && !sides {
            i = (k + n) % n;
        } else if k < 0 || k >= n {
            continue;
        }
        let tall = value(0, i);
        let peak = value(1, i);
        var drawn: vec2<f32>;
        if round {
            // The pixel as it lies to the bar standing out from the circle's middle.
            let away = (along - (f32(k) + 0.5)) / f32(n) * select(2.0 * PI, PI, sides);
            let q = r * vec2<f32>(sin(away), cos(away)) - vec2<f32>(0.0, inner);
            drawn = standing(q, wide, place - 2.0 * wide, outer - inner, tall, peak);
            if both {
                let inward = standing(vec2<f32>(q.x, -q.y), wide, place - 2.0 * wide, min(outer - inner, inner * 0.8), tall * 0.8, peak * 0.8);
                drawn = select(drawn, inward, inward.x > drawn.x);
            }
        } else {
            let x = (along - (f32(k) + 0.5)) * place;
            if both {
                drawn = standing(vec2<f32>(x, abs(p.y) + pixel()), wide, place - 2.0 * wide, half.y, tall, peak);
            } else {
                drawn = standing(vec2<f32>(x, p.y + half.y), wide, place - 2.0 * wide, 2.0 * half.y, tall, peak);
            }
        }
        if drawn.x > best.x {
            best = drawn;
            at_place = (f32(i) + 0.5) / f32(n);
        }
    }
    return vec4<f32>(color(best.y, at_place), 1.0) * best.x;
}

// Ridges from the front back, each hiding what of those behind it lies under it.
fn terrain(at: vec2<f32>, half: vec2<f32>) -> vec4<f32> {
    let last = i32(visual.form.y) - 1;
    let sides = on(visual.flags.w);
    let lake = on(visual.flags.z);
    var p = at;
    var foot = -half.y;
    var high = 2.0 * half.y;
    var shown = 1.0;
    if lake {
        // What stands on a lake, and what is seen of it in there.
        foot = 0.0;
        high = half.y;
        if p.y < 0.0 {
            shown = 0.4 * (1.0 + p.y / half.y);
            p.y = -p.y;
        }
    }
    if shown <= 0.0 || p.y > foot + high + visual.line.z {
        return vec4<f32>(0.0);
    }
    let ground = high * 0.6;
    let peak = high - ground;
    let deep = visual.past.w * 2.5;
    let furthest = 1.0 - 1.0 / (1.0 + deep);
    var out = vec4<f32>(0.0);
    var through = 1.0;
    for (var row = 0; row < i32(visual.form.z) && through > 0.01; row++) {
        let age = age_of(row);
        if age >= 1.0 {
            break;
        }
        let near = 1.0 / (1.0 + deep * age);
        let y = p.y - foot - ground * select((1.0 - near) / max(furthest, 1e-3), age, deep < 0.02);
        let thick = max(visual.line.z * mix(near, 1.0, 0.3), 1.0) * 0.5;
        if y < -thick - 1.0 {
            // Those behind it are higher up still.
            break;
        }
        let tall = peak * mix(near, 1.0, 0.25);
        let x = p.x / near;
        let along = select((x + half.x) / (2.0 * half.x), abs(x) / half.x, sides);
        if y > tall + thick + 1.0 || along < 0.0 || along > 1.0 {
            continue;
        }
        let place = along * f32(last);
        let i = min(i32(place), last - 1);
        let a = value(row, i);
        let b = value(row, i + 1);
        let level = mix(a, b, place - f32(i));
        let slope = (b - a) * tall * f32(last) / (select(2.0, 1.0, sides) * half.x * near);
        let d = (y - level * tall) / sqrt(1.0 + slope * slope);
        let fade = 1.0 - smoothstep(0.55, 1.0, age);
        let line = cover(abs(d) - thick);
        let body = cover(d);
        let light = color(level, along);
        let filled = body * (1.0 - line) * visual.shape.z * mix(0.15, 1.0, clamp(y / max(level * tall, 1.0), 0.0, 1.0));
        out += vec4<f32>(light, 1.0) * through * fade * (line * mix(0.35, 1.0, smoothstep(0.0, 0.25, level)) + filled);
        through *= 1.0 - max(line, body);
    }
    return out * shown;
}

// A spectrum for every moment, the latest at the right, or in the middle and outward from it.
fn spectrogram(p: vec2<f32>, half: vec2<f32>) -> vec4<f32> {
    let sides = on(visual.flags.w);
    let both = on(visual.flags.z);
    var age: f32;
    var pitch: f32;
    var edge: f32;
    if on(visual.flags.x) {
        let outer = min(half.x, half.y);
        let inner = outer * visual.shape.y;
        let r = length(p);
        age = (r - inner) / max(outer - inner, 1.0);
        pitch = round_at(p);
        if both {
            pitch = abs(pitch * 2.0 - 1.0);
        }
        edge = cover(max(r - outer, inner - r));
    } else {
        age = select((half.x - p.x) / (2.0 * half.x), abs(p.x) / half.x, sides);
        pitch = select((p.y + half.y) / (2.0 * half.y), abs(p.y) / half.y, both);
        edge = cover(max(abs(p.x) - half.x, abs(p.y) - half.y));
    }
    if edge <= 0.0 {
        return vec4<f32>(0.0);
    }
    age = clamp(age, 0.0, 1.0);
    // Between the row of now and the next there is less than a whole step.
    let first = visual.past.x;
    let row = select(1.0 + (age - first) / visual.past.y, age / max(first, 1e-5), age < first);
    let at = vec2<f32>(row, pitch * visual.form.y - 0.5);
    // Through a square B-spline, so the steps from one to the next don't show.
    let middle = floor(at + 0.5);
    let f = at - middle;
    let low = 0.5 * (0.5 - f) * (0.5 - f);
    let high = 0.5 * (0.5 + f) * (0.5 + f);
    let weights = array<vec2<f32>, 3>(low, 1.0 - low - high, high);
    var level = 0.0;
    for (var k = 0; k < 3; k++) {
        for (var i = 0; i < 3; i++) {
            level += weights[k].x * weights[i].y * value(clamp(i32(middle.x) + k - 1, 0, i32(visual.form.z) - 1), clamp(i32(middle.y) + i - 1, 0, i32(visual.form.y) - 1));
        }
    }
    let shown = smoothstep(0.02, 0.75, level) * (1.0 - smoothstep(0.7, 1.0, age));
    return vec4<f32>(color(level, pitch), 1.0) * shown * edge;
}

// A disc from a third of its size out to all of it, thin in the middle, within a line, and what
// rippled out from it.
fn pulse(p: vec2<f32>, half: vec2<f32>) -> vec4<f32> {
    let level = value(0, 0);
    let outer = min(half.x, half.y);
    let radius = outer * (1.0 + 2.0 * level) / 3.0;
    let r = length(p);
    let thick = visual.line.z;
    let out_there = clamp(r / max(radius, 1.0), 0.0, 1.0);
    let light = color(level, out_there);
    var out = behind(vec4<f32>(0.0), light, cover(abs(r - radius + thick * 0.5) - thick * 0.5));
    out = behind(out, light, cover(r - radius) * visual.shape.z * mix(0.25, 1.0, out_there * out_there));
    // Sent out as the sound rose, twice as far as the disc goes.
    let gone = (r - outer / 3.0) / (outer * 5.0 / 3.0);
    if visual.more.x > 0.0 && gone > 0.0 && gone < 1.0 {
        let at = gone * f32(i32(visual.form.y) - 2);
        let i = i32(at);
        let rise = mix(value(0, 1 + i), value(0, min(2 + i, i32(visual.form.y) - 1)), fract(at));
        out = behind(out, color(1.0 - gone, gone), min(rise * 1.7, 1.0) * visual.more.x * pow(1.0 - gone, 1.5) * cover(radius - r));
    }
    return out;
}

@fragment
fn fs_form(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    // Up from its middle, turned back.
    let away = vec2<f32>(at.x - visual.place.x, visual.place.y - at.y);
    let p = vec2<f32>(away.x * visual.line.x - away.y * visual.line.y, away.x * visual.line.y + away.y * visual.line.x);
    let half = max(visual.place.zw, vec2<f32>(0.5));
    let form = i32(visual.form.x);
    if form == 0 {
        return curves(p, half);
    } else if form == 1 {
        return bars(p, half);
    } else if form == 2 {
        return terrain(p, half);
    } else if form == 3 {
        return spectrogram(p, half);
    }
    return pulse(p, half);
}

struct Bead {
    @builtin(position) position: vec4<f32>,
    @location(0) at: vec2<f32>,
    @location(1) @interpolate(flat) ends: vec4<f32>,
    @location(2) @interpolate(flat) light: vec4<f32>,
    @location(3) @interpolate(flat) radius: f32,
};

@group(0) @binding(0) var<uniform> canvas: vec4<f32>;

@vertex
fn vs_bead(@builtin(vertex_index) i: u32, @location(0) ends: vec4<f32>, @location(1) light: vec4<f32>, @location(2) radius: f32) -> Bead {
    let along = ends.zw - ends.xy;
    let long = length(along);
    let way = select(vec2<f32>(1.0, 0.0), along / max(long, 1e-6), long > 1e-4);
    let reach = abs(radius) + 1.0;
    let p = ends.xy + way * select(-reach, long + reach, (i & 2u) != 0u) + vec2<f32>(-way.y, way.x) * select(-reach, reach, (i & 1u) != 0u);
    return Bead(vec4<f32>(p.x / canvas.x * 2.0 - 1.0, 1.0 - p.y / canvas.y * 2.0, 0.0, 1.0), p, ends, light, radius);
}

@fragment
fn fs_bead(bead: Bead) -> @location(0) vec4<f32> {
    let along = bead.ends.zw - bead.ends.xy;
    let long = max(length(along), 1e-4);
    var covered = cover(segment(bead.at, bead.ends.xy, bead.ends.zw) - abs(bead.radius));
    if bead.radius < 0.0 {
        // Two that are joined have a pixel at the joint between them, and neither covers it twice.
        let at = dot(bead.at - bead.ends.xy, along) / long;
        covered = cover(abs(dot(bead.at - bead.ends.xy, vec2<f32>(-along.y, along.x)) / long) + bead.radius) * max(cover(-at) + cover(at - long) - 1.0, 0.0);
    }
    return vec4<f32>(bead.light.rgb, 1.0) * covered * bead.light.a;
}

@group(0) @binding(1) var drawn: texture_2d<f32>;

// Two by two pixels, or what there is of them.
@fragment
fn fs_shine(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return at_linear(drawn, at.xy * 2.0);
}

struct Lay {
    // mix toward image b, comes premultiplied, keeps the picture, opacity
    under: vec4<f32>,
    // how bright it glows, unused, unused, unused
    glow: vec4<f32>,
};

@group(0) @binding(0) var<uniform> lay: Lay;
@group(0) @binding(1) var picture_a: texture_2d<f32>;
@group(0) @binding(2) var picture_b: texture_2d<f32>;
@group(0) @binding(3) var form: texture_2d<f32>;
@group(0) @binding(4) var spread: texture_2d<f32>;

// Light past what can be shown goes over into the other colours: the hottest is white.
fn shown(light: vec3<f32>) -> vec3<f32> {
    let over = max(light - 1.0, vec3<f32>(0.0));
    return min(light + dot(over, vec3<f32>(0.3)), vec3<f32>(1.0));
}

@fragment
fn fs_lay(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let here = vec2<i32>(at.xy);
    var under = mix(textureLoad(picture_a, here, 0), textureLoad(picture_b, here, 0), lay.under.x);
    if lay.under.y < 0.5 {
        under = vec4<f32>(under.rgb * under.a, under.a);
    }
    under *= lay.under.z;
    let own = textureLoad(form, here, 0);
    let alpha = min(own.a, 1.0);
    let light = from_light(shown(own.rgb / max(alpha, 1e-4)));
    var out = vec4<f32>(light * alpha, alpha) * lay.under.w;
    out += under * (1.0 - out.a);
    if lay.glow.x <= 0.0 {
        return out;
    }
    let glow = at_smooth(spread, at.xy * 0.5).rgb * lay.glow.x * lay.under.w;
    return shone(vec4<f32>(out.rgb / max(out.a, 1e-4), out.a), glow) + grain(at.xy) * 0.98 / 255.0;
}
