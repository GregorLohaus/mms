// The Displace: `fs_whole` makes the picture one image that can be read smaller, `fs_map` what of
// another track's picture moves it, and `fs_move` draws it with its pixels moved. Places and
// distances are in lines of a 1080-line picture, across as well as down.

struct Octave {
    // which cell of the noise the picture's middle is in, how far its gradients are turned, how much
    // of the noise this octave is
    cell: vec4<f32>,
    // where in that cell, how large a cell is, unused
    at: vec4<f32>,
};

struct Displace {
    // where the movement comes from, which form or cut or map it takes, what is past the edges, how
    // much further red is moved
    what: vec4<f32>,
    // how far at most, across and down, and the middle of what goes round one
    amount: vec4<f32>,
    // size, reach, twist (radians), bulge
    shape: vec4<f32>,
    // the way it runs, how far through a turn it is, how many of the blocks move
    run: vec4<f32>,
    // the picture's width and height in lines, and in texels
    picture: vec4<f32>,
    // which pattern, which step, mix toward image b, comes premultiplied
    pattern: vec4<f32>,
    // how much of the other track's canvas the picture covers, across and down, and how big what
    // moves it is, in texels
    map: vec4<f32>,
    octaves: array<Octave, 5>,
};

@group(0) @binding(0) var<uniform> displace: Displace;
@group(0) @binding(1) var image_a: texture_2d<f32>;
@group(0) @binding(2) var image_b: texture_2d<f32>;

// What moves the picture where that is another track's.
@group(0) @binding(2) var map: texture_2d<f32>;

const TURN: f32 = 6.2831853;

@fragment
fn fs_whole(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let q = vec2<i32>(at.xy);
    let c = mix(textureLoad(image_a, q, 0), textureLoad(image_b, q, 0), displace.pattern.z);
    return vec4<f32>(c.rgb * select(c.a, 1.0, displace.pattern.w > 0.5), c.a);
}

// Three even random numbers for three whole ones (Jarzynski and Olano's pcg3d).
fn drawn(seed: vec3<u32>) -> vec3<u32> {
    var v = seed * 1664525u + 1013904223u;
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v ^= v >> vec3<u32>(16u);
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    return v;
}

fn share(v: vec3<u32>) -> vec3<f32> {
    return vec3<f32>(v >> vec3<u32>(8u)) / 16777216.0;
}

// Which way a corner of the noise slopes: each turns at a pace of its own, half as fast to half as
// fast again as the noise, one way or the other. So it is as lively at every moment, and comes round
// to where it was after 64 turns, which is why it is as smooth late in a song as at its start.
fn sloped(random: u32, turned: f32) -> vec2<f32> {
    let pace = f32(32u + ((random >> 8u) & 63u)) * select(-1.0, 1.0, (random & 1u) == 1u);
    let angle = fract(f32(random >> 16u) / 65536.0 + pace * turned) * TURN;
    return vec2<f32>(cos(angle), sin(angle));
}

// Two noises on one grid, one for each way the picture is moved.
fn noise(q: vec2<f32>) -> vec2<f32> {
    var sum = vec2<f32>(0.0);
    var p = q;
    for (var o = 0; o < 5; o++) {
        let octave = displace.octaves[o];
        if octave.cell.w <= 0.0 {
            break;
        }
        let c = p / octave.at.z + octave.at.xy;
        let cell = floor(c);
        let f = c - cell;
        let ease = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
        var here = vec2<f32>(0.0);
        for (var k = 0; k < 4; k++) {
            let corner = vec2<f32>(f32(k & 1), f32(k >> 1u));
            let id = vec2<u32>(vec2<i32>(cell + corner) + vec2<i32>(octave.cell.xy)) & vec2<u32>(0xfffffu);
            let random = drawn(vec3<u32>(id, u32(displace.pattern.x) * 8u + u32(o)));
            let weights = select(1.0 - ease, ease, corner > vec2<f32>(0.5));
            let away = f - corner;
            here += weights.x * weights.y * vec2<f32>(dot(sloped(random.x, octave.cell.z), away), dot(sloped(random.y, octave.cell.z), away));
        }
        sum += here * octave.cell.w;
        // The next is turned, so no two have their grid the same way.
        p = vec2<f32>(p.x * 0.8 - p.y * 0.6, p.x * 0.6 + p.y * 0.8);
    }
    return sum;
}

fn waves(q: vec2<f32>) -> vec2<f32> {
    if displace.what.y < 0.5 {
        let along = dot(q - displace.picture.xy * 0.5, displace.run.xy);
        return vec2<f32>(sin(TURN * (along / displace.shape.x - displace.run.z)));
    }
    let off = q - displace.amount.zw;
    let r = length(off);
    let left = clamp(1.0 - r * r / (displace.shape.y * displace.shape.y), 0.0, 1.0);
    // The middle has no way outward of its own: the waves rise from it.
    let risen = smoothstep(0.0, 0.5, r / displace.shape.x);
    return off / max(r, 1e-3) * (sin(TURN * (r / displace.shape.x - displace.run.z)) * left * left * risen) * vec2<f32>(1.0, -1.0);
}

// How far what a twist and a bulge put at `q` has come.
fn twisted(q: vec2<f32>) -> vec2<f32> {
    let off = q - displace.amount.zw;
    let left = clamp(1.0 - dot(off, off) / (displace.shape.y * displace.shape.y), 0.0, 1.0);
    let much = left * left;
    let angle = -displace.shape.z * much;
    let c = cos(angle);
    let s = sin(angle);
    let start = vec2<f32>(c * off.x - s * off.y, s * off.x + c * off.y) * (1.0 - displace.shape.w * much);
    return off - start;
}

// How far the block at `q` is moved, among tiles or rows across the whole picture. Each is cut in
// two, and that again, or not, so they are of all sizes.
fn block(q: vec2<f32>, tiles: bool) -> vec2<f32> {
    let step = vec2<u32>(u32(displace.pattern.y), u32(displace.pattern.x) * 2u + select(0u, 1u, tiles));
    let places = share(drawn(vec3<u32>(step, 7u)));
    var p = q / displace.shape.x + places.xy;
    let row = share(drawn(vec3<u32>(u32(i32(floor(p.y)) + 4096), step)));
    // Two to four times as wide as high.
    p.x = select(0.5, p.x / (2.0 + 2.0 * row.x) + row.y, tiles);
    var random = vec3<f32>(0.0);
    for (var cut = 0u; cut < 3u; cut++) {
        let cell = vec2<u32>(vec2<i32>(floor(p)) + 4096);
        random = share(drawn(vec3<u32>(cell.x * 8u + cut, cell.y, step.x * 128u + step.y)));
        if random.z > 0.5 {
            break;
        }
        p = select(vec2<f32>(p.x, p.y * 2.0), p * 2.0, tiles && cut == 0u);
    }
    let moves = share(drawn(vec3<u32>(vec3<f32>(random.xy, places.z) * 16777216.0)));
    return select(vec2<f32>(0.0), moves.xy * 2.0 - 1.0, moves.z < displace.run.w);
}

// How many of a normal curve's widths nine tenths of it lie within, all round.
const WITHIN: f32 = 2.146;

// How far the other track's picture moves this one, right and up, at most by 1: what is grey, or
// clear, moves nothing. It is softened by a normal curve, five by five reads of the smaller copy
// whose texels are as wide as they are apart, which leaves no edge in it. Every texel has a 1 in
// alpha, for how much of the map there is around one it is read at.
@fragment
fn fs_map(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = 0.5 + (at.xy / displace.map.zw - 0.5) * displace.map.xy;
    let apart = displace.shape.x / WITHIN / displace.picture.xy * displace.map.xy;
    let wide = max(apart, displace.map.xy / displace.map.zw);
    let reads = select(0, 2, displace.shape.x > 0.0);
    var by = vec2<f32>(0.0);
    var all = 0.0;
    for (var y = -reads; y <= reads; y++) {
        for (var x = -reads; x <= reads; x++) {
            let off = vec2<f32>(f32(x), f32(y));
            let weight = exp(-0.5 * dot(off, off));
            let c = textureSampleGrad(image_a, shrunk_clamp, uv + off * apart, vec2<f32>(wide.x, 0.0), vec2<f32>(0.0, wide.y));
            all += weight;
            let brightness = dot(c.rgb, LUMA);
            if displace.what.y == 2.0 {
                // Up its slopes, by how much brighter it gets over the length it is softened by.
                by += weight * brightness * vec2<f32>(off.x, -off.y) * WITHIN;
            } else {
                by += weight * (select(c.rg, vec2<f32>(brightness), displace.what.y == 0.0) * 2.0 - c.a);
            }
        }
    }
    return vec4<f32>(by / all, 0.0, 1.0);
}

fn moved(q: vec2<f32>) -> vec2<f32> {
    let source = i32(displace.what.x);
    if source == 0 {
        return noise(q - displace.picture.xy * 0.5) * displace.amount.xy;
    }
    if source == 1 {
        return waves(q) * displace.amount.xy;
    }
    if source == 2 {
        return twisted(q);
    }
    if source == 4 {
        let by = at_smooth(map, q / displace.picture.xy * displace.map.zw);
        return by.xy / max(by.w, 1e-3) * displace.amount.xy;
    }
    var by = vec2<f32>(0.0);
    if displace.what.y != 1.0 {
        by += block(q, false);
    }
    if displace.what.y != 0.0 {
        by += block(q, true);
    }
    return by * displace.amount.xy;
}

// The picture at `s`, in texels, where one drawn is `dx` across and `dy` down of them: read sharp
// where it is as it was or drawn larger, and from its smaller copies where it is drawn smaller.
fn read(past: sampler, s: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
    let size = displace.picture.zw;
    let smaller = smoothstep(1.0, 1.7, max(length(dx), length(dy)));
    var c = vec4<f32>(0.0);
    if smaller < 1.0 {
        c += (1.0 - smaller) * at_sharp(image_a, past, s);
    }
    if smaller > 0.0 {
        c += smaller * textureSampleGrad(image_a, past, s / size, dx / size, dy / size);
    }
    return c;
}

fn picture_at(s: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
    let past = i32(displace.what.z);
    if past == 2 {
        return read(shrunk_repeat, s, dx, dy);
    }
    if past == 3 {
        return read(shrunk_mirror, s, dx, dy);
    }
    let c = read(shrunk_clamp, s, dx, dy);
    if past == 1 {
        return c;
    }
    // As much of it as lies within the picture.
    let wide = max(abs(dx) + abs(dy), vec2<f32>(1.0));
    let inside = clamp(min(s, displace.picture.zw - s) / wide + 0.5, vec2<f32>(0.0), vec2<f32>(1.0));
    return c * inside.x * inside.y;
}

@fragment
fn fs_move(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let texels = displace.picture.zw / displace.picture.xy;
    let by = moved(at.xy / texels) * texels;
    // How the movement stretches and squeezes what it moves; blocks move whole.
    var bx = vec2<f32>(0.0);
    var down = vec2<f32>(0.0);
    if displace.what.x != 3.0 {
        bx = dpdx(by);
        down = dpdy(by);
    }
    let x = vec2<f32>(1.0, 0.0);
    let y = vec2<f32>(0.0, 1.0);
    let c = picture_at(at.xy - by, x - bx, y - down);
    let fringe = displace.what.w;
    if fringe <= 0.0 {
        return c;
    }
    let further = 1.0 + fringe;
    let less = 1.0 - fringe;
    let red = picture_at(at.xy - by * further, x - bx * further, y - down * further);
    let blue = picture_at(at.xy - by * less, x - bx * less, y - down * less);
    return vec4<f32>(red.r, c.g, blue.b, max(c.a, max(red.a, blue.a)));
}
