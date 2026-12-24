// A wide blur as a pyramid: `fs_halve` makes each level from the one before it, `fs_gather` adds
// them up again from the smallest.

struct Gather {
    // how much of the level itself, how much of what is gathered of the smaller ones, unused, unused
    amounts: vec4<f32>,
};

@group(0) @binding(0) var<uniform> gather: Gather;
@group(0) @binding(1) var level: texture_2d<f32>;
@group(0) @binding(2) var smaller: texture_2d<f32>;

// Six by six texels weighed 1 5 10 10 5 1 each way, in nine reads between them: wide enough that a
// point keeps its light and its shape wherever it falls between the texels of the smaller level.
@fragment
fn fs_halve(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    var sum = vec4<f32>(0.0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let weights = select(vec2<f32>(0.1875), vec2<f32>(0.625), vec2<i32>(x, y) == vec2<i32>(0));
            sum += weights.x * weights.y * at_linear(level, at.xy * 2.0 + vec2<f32>(f32(x), f32(y)) * (5.0 / 3.0));
        }
    }
    return sum;
}

@fragment
fn fs_gather(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(level, vec2<i32>(at.xy), 0) * gather.amounts.x + at_smooth(smaller, at.xy * 0.5) * gather.amounts.y;
}

// A picture at half its size, or as near as whole texels come: four by four of them weighed
// 1 3 3 1 each way, in four reads.
@fragment
fn fs_shrink(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(level));
    let middle = at.xy * size / max(floor(size * 0.5), vec2<f32>(1.0));
    var sum = vec4<f32>(0.0);
    for (var k = 0; k < 4; k++) {
        let off = vec2<f32>(f32(k & 1), f32(k >> 1u)) * 1.5 - 0.75;
        sum += 0.25 * textureSampleLevel(level, linear_clamp, (middle + off) / size, 0.0);
    }
    return sum;
}
