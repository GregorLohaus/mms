// The Nebula's points. Each is a quad that `vs_star` puts where it lies, on its way from where it lay
// before, with a sharp round point in it. They lie over one another as anything drawn does, so a crowd
// of one kind is never brighter than its colour. Only what is meant has a light about it: what the
// pointer is on, what plays, and what was searched for.

struct Sky {
    // from where something lies to the panel's clip space: how much it is stretched, then what is added
    scale: vec2<f32>,
    offset: vec2<f32>,
    // the panel in pixels
    size: vec2<f32>,
    // the radius of a point of size 1 in pixels, and how far the points are on their way, 0 to 1
    radius: f32,
    way: f32,
    // the numbers of the point the pointer is on and of the one that plays, below 0 for none; how many
    // pixels a light reaches
    pointed: f32,
    playing: f32,
    reach: f32,
    unused: f32,
};

@group(0) @binding(0) var<uniform> sky: Sky;

struct Star {
    @builtin(position) position: vec4<f32>,
    @location(0) off: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) radius: f32,
    @location(3) light: f32,
};

@vertex
fn vs_star(@builtin(vertex_index) i: u32, @builtin(instance_index) number: u32, @location(0) before: vec2<f32>, @location(1) at: vec2<f32>, @location(2) color: vec4<f32>, @location(3) sizes: vec3<f32>) -> Star {
    let corner = vec2<f32>(f32(i & 1u), f32(i >> 1u)) * 2.0 - 1.0;
    // Slowing down as it gets there.
    let left = 1.0 - sky.way;
    let way = 1.0 - left * left * left;
    let meant = f32(number) == sky.pointed || f32(number) == sky.playing;
    let light = select(sizes.z, 0.6, meant);
    let radius = sky.radius * mix(sizes.x, sizes.y, way);
    let off = corner * (radius + 1.0 + select(0.0, sky.reach, light > 0.0));
    var out: Star;
    out.position = vec4<f32>(mix(before, at, way) * sky.scale + sky.offset + off * 2.0 / sky.size, 0.0, 1.0);
    out.off = off;
    out.color = color;
    out.radius = radius;
    out.light = light;
    return out;
}

@fragment
fn fs_star(in: Star) -> @location(0) vec4<f32> {
    let d = length(in.off);
    // One smaller than a pixel covers only some of it.
    let point = clamp(in.radius + 0.5 - d, 0.0, 1.0) * min(in.radius * 2.0, 1.0);
    let about = clamp(1.0 - (d - in.radius) / sky.reach, 0.0, 1.0);
    return in.color * max(point, in.light * about * about);
}
