// The Mask: how much of each pixel it keeps, with what the masks before it keep, all in alpha.
// Everything is in lines of the picture, as wide as they are high.

struct Mask {
    // shape, inverted, opacity, how many lines a path has
    what: vec4<f32>,
    // its middle, the cosine and sine of its turn
    place: vec4<f32>,
    // half its width and height (for a matte the picture's pixels), its corners' radius, how far
    // it is grown
    size: vec4<f32>,
    // how far inside and outside its edge it fades, how wide and high a pixel is
    edge: vec4<f32>,
    // the box around a path: left, top, right, bottom
    bounds: vec4<f32>,
    // how much is left of a shape smaller than its feather, how it joins what the masks before it
    // keep (added, taken away, or only where both do), and how much that is, below 0 as in `before`
    joins: vec4<f32>,
    // a path's lines, each from where to where
    lines: array<vec4<f32>, 256>,
};

@group(0) @binding(0) var<uniform> mask: Mask;
@group(0) @binding(1) var before: texture_2d<f32>;
@group(0) @binding(2) var matte: texture_2d<f32>;

// How far a point is outside an ellipse: to the nearest point of it, found by going along the
// circle that bends as the ellipse does there, which settles in a few steps from anywhere.
fn outside_ellipse(at: vec2<f32>, radii: vec2<f32>) -> f32 {
    let p = abs(at);
    var t = vec2<f32>(0.7071068, 0.7071068);
    let bend = (radii.x * radii.x - radii.y * radii.y) * vec2<f32>(1.0, -1.0) / radii;
    for (var i = 0; i < 4; i++) {
        let centre = bend * t * t * t;
        let round = length(radii * t - centre);
        let toward = p - centre;
        t = clamp((toward * (round / max(length(toward), 1e-6)) + centre) / radii, vec2<f32>(0.0), vec2<f32>(1.0));
        t = t / max(length(t), 1e-6);
    }
    let away = length(p - radii * t);
    let share = p / radii;
    return select(-away, away, dot(share, share) > 1.0);
}

fn outside_rectangle(p: vec2<f32>, sides: vec2<f32>, corner: f32) -> f32 {
    let q = abs(p) - sides + vec2<f32>(corner);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - corner;
}

fn outside_path(p: vec2<f32>) -> f32 {
    var nearest = 1e12;
    var inside = false;
    let count = i32(mask.what.w);
    for (var i = 0; i < count; i++) {
        let leg = mask.lines[i];
        let along = leg.zw - leg.xy;
        let off = p - leg.xy;
        let short = off - along * clamp(dot(off, along) / max(dot(along, along), 1e-9), 0.0, 1.0);
        nearest = min(nearest, dot(short, short));
        // Inside is where a ray across meets the path an odd number of times.
        if ((leg.y > p.y) != (leg.w > p.y)) && (off.x < along.x * off.y / along.y) {
            inside = !inside;
        }
    }
    return select(sqrt(nearest), -sqrt(nearest), inside);
}


fn shape_at(at: vec2<f32>) -> f32 {
    let shape = i32(mask.what.x);
    if shape == 4 {
        return textureSampleLevel(matte, linear_clamp, at / mask.size.xy, 0.0).a;
    }
    if mask.joins.x <= 0.0 {
        return 0.0;
    }
    let off = at * mask.edge.zw - mask.place.xy;
    let p = vec2<f32>(off.x * mask.place.z + off.y * mask.place.w, off.y * mask.place.z - off.x * mask.place.w);
    var away = p.x;
    if shape == 0 {
        away = outside_ellipse(p, mask.size.xy);
    } else if shape == 1 {
        away = outside_rectangle(p, mask.size.xy, mask.size.z);
    } else if shape == 3 {
        let past = max(mask.bounds.xy - p, p - mask.bounds.zw);
        if max(past.x, past.y) > mask.edge.y + max(mask.size.w, 0.0) {
            return 0.0;
        }
        away = outside_path(p);
    }
    // All of what is as far inside as it fades, none of what is as far outside.
    return clamp((mask.edge.y + mask.size.w - away) / (mask.edge.x + mask.edge.y), 0.0, 1.0) * mask.joins.x;
}

@fragment
fn fs_mask(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let shape = shape_at(at.xy);
    let own = select(shape, 1.0 - shape, mask.what.y > 0.5) * mask.what.z;
    var kept = mask.joins.z;
    if kept < 0.0 {
        kept = textureLoad(before, vec2<i32>(at.xy), 0).a;
    }
    let how = i32(mask.joins.y);
    if how == 0 {
        kept = own + kept * (1.0 - own);
    } else if how == 1 {
        kept *= 1.0 - own;
    } else {
        kept *= own;
    }
    return vec4<f32>(kept);
}

struct Keep {
    // how far a picture is mixed toward its second image, whether it is premultiplied, unused
    picture: vec4<f32>,
};

@group(0) @binding(0) var<uniform> keep: Keep;
@group(0) @binding(1) var image_a: texture_2d<f32>;
@group(0) @binding(2) var image_b: texture_2d<f32>;
@group(0) @binding(3) var masks: texture_2d<f32>;

@fragment
fn fs_keep(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let q = vec2<i32>(at.xy);
    let c = mix(textureLoad(image_a, q, 0), textureLoad(image_b, q, 0), keep.picture.x);
    return vec4<f32>(c.rgb * select(c.a, 1.0, keep.picture.y > 0.5), c.a) * textureLoad(masks, q, 0).a;
}

// Another track's picture, as it lies on the canvas, laid over a picture where that lies at rest
// and moved from there: how opaque or how bright it is, in alpha.
struct Lay {
    // its middle in the picture's lines, the cosine and sine of its turn
    place: vec4<f32>,
    // the picture's width and height in lines, how many of them a pixel drawn here is across and down
    size: vec4<f32>,
    // how much of the canvas the picture covers at rest, across and down; its scale; whether by
    // brightness
    fit: vec4<f32>,
    // samples of each pixel, across and down, where it is drawn smaller than it is; unused
    fine: vec4<f32>,
};

@group(0) @binding(0) var<uniform> lay: Lay;
@group(0) @binding(1) var canvas: texture_2d<f32>;

fn matte_at(at: vec2<f32>) -> f32 {
    let off = at * lay.size.zw - lay.place.xy;
    let p = vec2<f32>(off.x * lay.place.z + off.y * lay.place.w, off.y * lay.place.z - off.x * lay.place.w) / lay.fit.z;
    let c = at_linear(canvas, (p / lay.size.xy * lay.fit.xy + 0.5) * vec2<f32>(textureDimensions(canvas)));
    return select(c.a, dot(LUMA, c.rgb), lay.fit.w > 0.5);
}

@fragment
fn fs_lay(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let n = i32(lay.fine.x);
    var sum = 0.0;
    for (var y = 0; y < n; y++) {
        for (var x = 0; x < n; x++) {
            sum += matte_at(at.xy + (vec2<f32>(f32(x), f32(y)) + 0.5) / f32(n) - 0.5);
        }
    }
    return vec4<f32>(sum / f32(n * n));
}
