//! The Mask: how much of each pixel of a picture is kept, by a shape or by another track's picture.
//! Masks next to one another in a chain make one mask: each adds to what those before it keep,
//! takes from it, or keeps only what both do.

use std::sync::Arc;

use eframe::egui_wgpu::wgpu;

use super::{Camera, Compositor, Layer, Picture, Transform, bytes};
use crate::model::Uid;
use crate::model::mask::Point;

/// A Mask device at a moment.
#[derive(Clone, Debug, PartialEq)]
pub struct Mask {
    pub shape: Shape,
    pub combine: Combine,
    pub invert: bool,
    /// Its middle, across and up from the picture's in half pictures.
    pub position: [f32; 2],
    /// How wide and high it is, as shares of the picture.
    pub size: [f32; 2],
    pub scale: f32,
    /// Clockwise, in radians.
    pub rotation: f32,
    /// How far inside its edge and how far outside it fades, and how far it is grown, in pixels of a
    /// 1080-line picture.
    pub feather: [f32; 2],
    pub expand: f32,
    pub opacity: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Ellipse,
    /// Its corners' radius, as a share of half its shorter side.
    Rectangle(f32),
    /// What is left of a line down through its middle, before it is turned.
    Line,
    Path(Vec<Point>),
    Track(Source),
}

/// Another track's picture as a mask.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub track: Uid,
    /// By how bright it is, not how opaque.
    pub brightness: bool,
    /// What that track shows, given to it by whoever has the tracks' pictures; none where it shows
    /// nothing.
    pub matte: Option<Arc<Matte>>,
}

/// A track's picture with all its own effects, on a clear canvas of this size.
#[derive(Clone, Debug, PartialEq)]
pub struct Matte {
    pub layers: Vec<Layer>,
    pub canvas: [u32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Combine {
    Add,
    Subtract,
    Intersect,
}

/// The most lines a path is drawn with, as the shader has room for.
const LINES: usize = 256;
/// How far a path's lines may be from its curves, in pixels.
const FLAT: f32 = 0.1;
/// The furthest a matte is softened, in its own pixels: past that it is made smaller.
const FURTHEST: f32 = 24.0;
const CLEAR: wgpu::LoadOp<wgpu::Color> = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);

/// The number of the shader's shape that is a matte.
const MATTE: f32 = 4.0;
/// How many numbers the shader's mask is.
const VALUES: usize = 24 + LINES * 4;

/// The closed curve through `points` (where each is, and how far it is a curve) as straight lines,
/// with which point each starts at or after. A curve leaves its point along the circle through it
/// and its neighbours, so points round a circle draw that circle.
fn flattened(points: &[([f32; 2], f32)]) -> Vec<([f32; 2], usize)> {
    let n = points.len();
    let (sub, len) = (|a: [f32; 2], b: [f32; 2]| [a[0] - b[0], a[1] - b[1]], |a: [f32; 2]| a[0].hypot(a[1]));
    // Which way the curve goes through each point.
    let ways: Vec<[f32; 2]> = (0..n)
        .map(|i| {
            let (before, after) = (sub(points[i].0, points[(i + n - 1) % n].0), sub(points[(i + 1) % n].0, points[i].0));
            let (d1, d2) = (len(before).max(1e-6), len(after).max(1e-6));
            let way = [before[0] / d1 * d2 + after[0] / d2 * d1, before[1] / d1 * d2 + after[1] / d2 * d1];
            match len(way) {
                l if l > 1e-4 * (d1 + d2) => [way[0] / l, way[1] / l],
                // Straight back on itself: round the end.
                _ => [-before[1] / d1, before[0] / d1],
            }
        })
        .collect();
    let curves: Vec<[[f32; 2]; 4]> = (0..n)
        .map(|i| {
            let j = (i + 1) % n;
            let (a, b) = (points[i].0, points[j].0);
            let (chord, length) = (sub(b, a), len(sub(b, a)));
            // As long a handle as an arc leaving the chord at that angle has.
            let handle = |way: [f32; 2], curve: f32| {
                let cos = if length > 1e-6 { (way[0] * chord[0] + way[1] * chord[1]) / length } else { 1.0 };
                curve * length * 2.0 / (3.0 * (1.0 + cos.max(0.0)))
            };
            let (out, back) = (handle(ways[i], points[i].1), handle(ways[j], points[j].1));
            [a, [a[0] + ways[i][0] * out, a[1] + ways[i][1] * out], [b[0] - ways[j][0] * back, b[1] - ways[j][1] * back], b]
        })
        .collect();
    // Enough lines for each to keep near its curve, all of them within what there is room for.
    let bend = |c: &[[f32; 2]; 4]| {
        let at = |i: usize| len([c[i][0] - 2.0 * c[i + 1][0] + c[i + 2][0], c[i][1] - 2.0 * c[i + 1][1] + c[i + 2][1]]);
        at(0).max(at(1))
    };
    let steps = |flat: f32| curves.iter().map(|c| (0.75 * bend(c) / flat).sqrt().ceil().max(1.0) as usize).collect::<Vec<_>>();
    let mut flat = FLAT;
    let mut counts = steps(flat);
    while counts.iter().sum::<usize>() > LINES {
        flat *= 1.5;
        counts = steps(flat);
    }
    let mut out = Vec::new();
    for (i, (c, count)) in curves.iter().zip(counts).enumerate() {
        // A straight side is one line, whatever its handles.
        let count = if points[i].1 <= 0.0 && points[(i + 1) % n].1 <= 0.0 { 1 } else { count };
        for k in 0..count {
            let t = k as f32 / count as f32;
            let r = 1.0 - t;
            let w = [r * r * r, 3.0 * r * r * t, 3.0 * r * t * t, t * t * t];
            out.push((std::array::from_fn(|axis| (0..4).map(|p| w[p] * c[p][axis]).sum()), i));
        }
    }
    out
}

impl Mask {
    /// Another track's picture it is made of.
    pub(super) fn matte(&self) -> Option<&Matte> {
        if let Shape::Track(source) = &self.shape { source.matte.as_deref() } else { None }
    }

    /// Half its width and height in lines of the picture.
    pub fn half(&self, aspect: f32, lines: f32) -> [f32; 2] {
        let size = match &self.shape {
            Shape::Ellipse | Shape::Rectangle(_) => self.size,
            _ => [1.0, 1.0],
        };
        [size[0] * self.scale * lines * aspect * 0.5, size[1] * self.scale * lines * 0.5]
    }

    /// Its path as lines around its middle, in lines of the picture, each with the point it starts
    /// at or after.
    pub fn path(&self, aspect: f32, lines: f32) -> Vec<([f32; 2], usize)> {
        let Shape::Path(points) = &self.shape else { return Vec::new() };
        let half = [lines * aspect * 0.5 * self.scale, lines * 0.5 * self.scale];
        flattened(&points.iter().map(|p| ([p.x * half[0], -p.y * half[1]], p.curve.clamp(0.0, 1.0))).collect::<Vec<_>>())
    }

    /// The line its edge draws, moved outward by `out`, around its middle in lines of the picture; of
    /// a Line, as far as it is seen.
    pub fn outline(&self, aspect: f32, lines: f32, out: f32) -> Vec<[f32; 2]> {
        const TURN: f32 = std::f32::consts::TAU;
        let [w, h] = self.half(aspect, lines);
        // What is on the edge, and which way is out there.
        let edge: Vec<[[f32; 2]; 2]> = match &self.shape {
            Shape::Ellipse => (0..96)
                .map(|k| {
                    let (s, c) = (TURN * k as f32 / 96.0).sin_cos();
                    [[w * c, h * s], [h * c, w * s]]
                })
                .collect(),
            Shape::Rectangle(corner) => {
                let (w, h) = ((w + out).max(0.0), (h + out).max(0.0));
                let r = (corner * self.half(aspect, lines)[0].min(self.half(aspect, lines)[1]) + out).clamp(0.0, w.min(h));
                let arc = |k: usize, [x, y]: [f32; 2]| {
                    (0..=12).map(move |i| {
                        let (s, c) = (TURN * (k as f32 + i as f32 / 12.0) / 4.0).sin_cos();
                        [x * (w - r) + r * c, y * (h - r) + r * s]
                    })
                };
                let mut line: Vec<[f32; 2]> = [[1.0, 1.0], [-1.0, 1.0], [-1.0, -1.0], [1.0, -1.0]].into_iter().enumerate().flat_map(|(k, corner)| arc(k, corner)).collect();
                line.push(line[0]);
                return line;
            }
            Shape::Line => return (0..=64).map(|k| [out, (k as f32 / 32.0 - 1.0) * lines * (aspect + 1.0) * 2.0]).collect(),
            Shape::Track(_) => return vec![[-w, -h], [w, -h], [w, h], [-w, h], [-w, -h]],
            Shape::Path(_) => {
                let path = self.path(aspect, lines);
                let at = |i: usize| path[i % path.len()].0;
                let area: f32 = (0..path.len()).map(|i| at(i)[0] * at(i + 1)[1] - at(i + 1)[0] * at(i)[1]).sum();
                let outward = area.signum();
                // Each line of it by its ends, both moved the way it faces.
                let line = |i: usize| {
                    let (a, b) = (at(i), at(i + 1));
                    let away = [(b[1] - a[1]) * outward, (a[0] - b[0]) * outward];
                    [[a, away], [b, away]]
                };
                (0..path.len()).flat_map(line).collect()
            }
        };
        let near = |p: [f32; 2]| {
            let ends = edge.iter().zip(edge.iter().cycle().skip(1));
            let apart = |a: [f32; 2], b: [f32; 2]| {
                let (along, off) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
                let t = ((off[0] * along[0] + off[1] * along[1]) / (along[0] * along[0] + along[1] * along[1]).max(1e-9)).clamp(0.0, 1.0);
                (off[0] - along[0] * t).hypot(off[1] - along[1] * t)
            };
            ends.map(|(a, b)| apart(a[0], b[0])).fold(f32::MAX, f32::min)
        };
        let moved = edge.iter().map(|[at, away]| {
            let length = away[0].hypot(away[1]).max(1e-6);
            [at[0] + away[0] / length * out, at[1] + away[1] / length * out]
        });
        // Where two sides are nearer to each other than it is moved, it has none left between them.
        let mut line: Vec<[f32; 2]> = moved.filter(|p| out == 0.0 || near(*p) > out.abs() * 0.98 - 0.5).collect();
        line.extend(line.first().copied());
        line
    }

    /// How far inside its edge and outside it it fades over a picture of so many lines, in those.
    fn faded(&self, lines: f32) -> [f32; 2] {
        self.feather.map(|f| f.max(0.0) * lines / 1080.0)
    }

    /// What the shader needs to know to draw its shape into `size` pixels over a picture of `lines`,
    /// `aspect` as wide as high: all it keeps, fading as far inside and outside its edge as `edge`.
    fn drawn(&self, size: [u32; 2], aspect: f32, lines: f32, edge: [f32; 2]) -> Vec<f32> {
        let grow = self.expand * lines / 1080.0;
        let [mut w, mut h] = self.half(aspect, lines);
        let path = self.path(aspect, lines);
        let bounds = path.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |b, (p, _)| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]);
        if !path.is_empty() {
            [w, h] = [(bounds[2] - bounds[0]) * 0.5, (bounds[3] - bounds[1]) * 0.5];
        }
        // As a shape shrinks to nothing it goes by how far it fades past its edge, where a soft dot
        // would stay and then be gone at once.
        let left = match self.shape {
            Shape::Line => 1.0,
            _ => (2.0 * (w.min(h) + grow) / self.faded(lines)[1].max(1.0)).clamp(0.0, 1.0),
        };
        let corner = if let Shape::Rectangle(corner) = self.shape { corner.clamp(0.0, 1.0) * w.min(h) } else { 0.0 };
        let number = match self.shape {
            Shape::Ellipse => 0.0,
            Shape::Rectangle(_) => 1.0,
            Shape::Line => 2.0,
            Shape::Path(_) => 3.0,
            Shape::Track(_) => MATTE,
        };
        let (s, c) = self.rotation.sin_cos();
        let mut values = vec![number, 0.0, 1.0, path.len() as f32];
        values.extend([(self.position[0] + 1.0) * 0.5 * lines * aspect, (1.0 - self.position[1]) * 0.5 * lines, c, s]);
        values.extend([w.max(1e-3), h.max(1e-3), corner, grow]);
        values.extend([edge[0], edge[1], aspect * lines / size[0] as f32, lines / size[1] as f32]);
        values.extend(if path.is_empty() { [0.0; 4] } else { bounds });
        values.extend([left, 0.0, 0.0, 0.0]);
        for (i, (p, _)) in path.iter().enumerate() {
            let q = path[(i + 1) % path.len()].0;
            values.extend([p[0], p[1], q[0], q[1]]);
        }
        values.resize(VALUES, 0.0);
        values
    }

    /// `values` as it is laid on others: inverted, and as much of it as its opacity has.
    fn laid(&self, mut values: Vec<f32>) -> Vec<f32> {
        values[1] = if self.invert { 1.0 } else { 0.0 };
        values[2] = self.opacity.clamp(0.0, 1.0);
        values
    }
}

/// How big a matte over a picture `size` pixels big is made that is then softened by `soften` of
/// them, and by how much smaller: nothing fine is left in a far softened one.
fn softened(size: [u32; 2], soften: f32) -> ([u32; 2], f32) {
    let smaller = (soften / FURTHEST).ceil().max(1.0);
    (size.map(|s| ((s as f32 / smaller).round() as u32).max(1)), smaller)
}

/// What draws a matte over all of a picture `size` pixels big.
fn matte(size: [u32; 2]) -> Vec<f32> {
    let mut values = vec![MATTE, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, size[0] as f32, size[1] as f32];
    values.resize(VALUES, 0.0);
    values
}

/// The passes of masks, each drawn onto what is there: added to it, keeping as much of it, taking
/// as much away; and those that make mattes: a shape's, and another track's picture's.
pub(super) struct Pipelines {
    add: wgpu::RenderPipeline,
    keep: wgpu::RenderPipeline,
    cut: wgpu::RenderPipeline,
    draw: wgpu::RenderPipeline,
    lay: wgpu::RenderPipeline,
}

impl Pipelines {
    /// `pipeline` makes one of a fragment shader and how it blends.
    pub(super) fn new(pipeline: impl Fn(&str, Option<wgpu::BlendState>) -> wgpu::RenderPipeline) -> Self {
        let blend = |src_factor, dst_factor| {
            let part = wgpu::BlendComponent { src_factor, dst_factor, operation: wgpu::BlendOperation::Add };
            Some(wgpu::BlendState { color: part, alpha: part })
        };
        use wgpu::BlendFactor::{One, OneMinusSrcAlpha, SrcAlpha, Zero};
        Self {
            add: pipeline("fs_mask", blend(One, One)),
            keep: pipeline("fs_mask", blend(Zero, SrcAlpha)),
            cut: pipeline("fs_mask", blend(Zero, OneMinusSrcAlpha)),
            draw: pipeline("fs_mask", None),
            lay: pipeline("fs_lay", None),
        }
    }
}

impl Compositor {
    /// Keeps of a picture what `masks` do, in order: the first of them of the whole of it, or, when
    /// it adds, of nothing.
    pub(super) fn mask(&self, encoder: &mut wgpu::CommandEncoder, picture: &Picture, masks: &[&Mask], camera: &Camera) -> Picture {
        let size = picture.size;
        let [out, together] = self.scratch(size);
        // The picture as it is, premultiplied and in one, over the whole of its own frame.
        let whole = Picture { aspect: size[0] as f32 / size[1] as f32, ..picture.clone() };
        self.draw(encoder, &self.raster_pipeline, &[(&whole, &[], 1.0)], size, &Camera::default(), &out, wgpu::Color::TRANSPARENT);
        // One that only takes away from what is there does so from the picture itself; what adds
        // needs the mask on its own first.
        let straight = masks.iter().skip(1).all(|m| m.combine != Combine::Add);
        let onto = if straight { &out } else { &together };
        for (i, mask) in masks.iter().enumerate() {
            let lines = size[1] as f32;
            let feather = mask.faded(lines);
            let made = match &mask.shape {
                Shape::Track(source) => Some(self.lay(encoder, picture, mask, source, camera)),
                _ if feather[0] + feather[1] > 1.0 => Some(self.feathered(encoder, picture, mask, feather)),
                _ => None,
            };
            let values = match made {
                Some(_) => matte(size),
                // An edge that doesn't fade is as soft as a pixel.
                None => mask.drawn(size, picture.aspect, lines, [0.5; 2]),
            };
            let pipeline = match mask.combine {
                Combine::Add if i > 0 => &self.mask_pipelines.add,
                Combine::Subtract => &self.mask_pipelines.cut,
                Combine::Add | Combine::Intersect => &self.mask_pipelines.keep,
            };
            let load = if i == 0 && !straight { wgpu::LoadOp::Clear(wgpu::Color::WHITE) } else { wgpu::LoadOp::Load };
            self.over(encoder, pipeline, &mask.laid(values), made.as_ref().unwrap_or(&picture.a), onto, load);
        }
        if !straight {
            self.over(encoder, &self.mask_pipelines.keep, &matte(size), &together, &out, wgpu::LoadOp::Load);
        }
        picture.made(out)
    }

    /// A mask's shape as a matte in alpha, fading over its feather. Half of that is how far each
    /// point is from its edge, and the other half a blur of it, which takes away the creases the
    /// first has where two sides are as near.
    fn feathered(&self, encoder: &mut wgpu::CommandEncoder, picture: &Picture, mask: &Mask, feather: [f32; 2]) -> wgpu::TextureView {
        let wide = feather[0] + feather[1];
        let (soften, edge) = (wide / 8.0, feather.map(|f| f - wide / 4.0));
        let (size, smaller) = softened(picture.size, soften);
        let scratch = self.scratch(size);
        self.over(encoder, &self.mask_pipelines.draw, &mask.drawn(size, picture.aspect, picture.size[1] as f32, edge), &picture.a, &scratch[0], CLEAR);
        let at = self.refine(encoder, &scratch, 0, 0.0, soften / smaller);
        scratch[at].clone()
    }

    /// Another track's picture as a matte over `picture`, moved as its mask is, grown and softened,
    /// in alpha.
    fn lay(&self, encoder: &mut wgpu::CommandEncoder, picture: &Picture, mask: &Mask, source: &Source, camera: &Camera) -> wgpu::TextureView {
        let lines = picture.size[1] as f32;
        // Two boxes one after the other blur an edge over twice their width; what is wanted further
        // outside than inside moves it out first.
        let [inside, outside] = mask.faded(lines);
        let soften = (inside + outside) / 4.0;
        let grow = mask.expand * lines / 1080.0 + (outside - inside) / 2.0;
        let (size, smaller) = softened(picture.size, soften);
        let scratch = self.scratch(size);
        let canvas = source.matte.as_ref().map_or([1, 1], |m| m.canvas);
        let frame = self.scratch(canvas)[0].clone();
        let placed: Vec<(Picture, Vec<Transform>, f32)> = source
            .matte
            .iter()
            .flat_map(|m| &m.layers)
            .filter(|l| l.shows())
            .map(|layer| {
                let (made, moves) = self.apply(encoder, self.picture(layer), &layer.effects, canvas, camera);
                (made, moves, layer.opacity)
            })
            .collect();
        let list: Vec<(&Picture, &[Transform], f32)> = placed.iter().map(|(p, m, o)| (p, m.as_slice(), *o)).collect();
        self.draw(encoder, &self.raster_pipeline, &list, canvas, camera, &frame, wgpu::Color::TRANSPARENT);
        let (s, c) = mask.rotation.sin_cos();
        let width = lines * picture.aspect;
        let wide = canvas[0] as f32 / canvas[1] as f32;
        let scale = mask.scale.max(1e-4);
        let fit = [(picture.aspect / wide).min(1.0), (wide / picture.aspect).min(1.0)];
        // How many of the matte's pixels go into one drawn here.
        let fine = (canvas[1] as f32 * fit[1] / (size[1] as f32 * scale)).ceil().clamp(1.0, 8.0);
        let mut values = vec![(mask.position[0] + 1.0) * 0.5 * width, (1.0 - mask.position[1]) * 0.5 * lines, c, s];
        values.extend([width, lines, width / size[0] as f32, lines / size[1] as f32]);
        values.extend([fit[0], fit[1], scale, if source.brightness { 1.0 } else { 0.0 }]);
        values.extend([fine, 0.0, 0.0, 0.0]);
        self.over(encoder, &self.mask_pipelines.lay, &values, &frame, &scratch[0], CLEAR);
        let at = self.refine(encoder, &scratch, 0, -grow / smaller, soften / smaller);
        scratch[at].clone()
    }

    /// One pass over all of `onto`, blended with what is there as `load` leaves it.
    fn over(&self, encoder: &mut wgpu::CommandEncoder, pipeline: &wgpu::RenderPipeline, values: &[f32], texture: &wgpu::TextureView, onto: &wgpu::TextureView, load: wgpu::LoadOp<wgpu::Color>) {
        let uniform = self.uniform(&bytes(values));
        let group = self.layer_group(&uniform, texture, texture);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("mask"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: onto, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load, store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{compositor, image, layer, scene};
    use super::super::{Effect, Image};
    use super::*;

    fn mask(shape: Shape) -> Mask {
        Mask { shape, combine: Combine::Add, invert: false, position: [0.0; 2], size: [0.6; 2], scale: 1.0, rotation: 0.0, feather: [0.0; 2], expand: 0.0, opacity: 1.0 }
    }

    const SIZE: [u32; 2] = [480, 270];

    /// How much is kept (0..1) at each place, across and down from the canvas's top left, of a white
    /// picture of `size` through `effects`.
    fn kept_of(size: [u32; 2], effects: Vec<Effect>, places: &[[u32; 2]]) -> Option<Vec<f32>> {
        let mut c = compositor()?;
        let picture = Layer { effects, ..layer(image(1, [255; 4], size)) };
        let picture = Layer { aspect: size[0] as f32 / size[1] as f32, ..picture };
        let made = c.read(&scene(SIZE, vec![picture])).unwrap();
        Some(places.iter().map(|[x, y]| made[((y * SIZE[0] + x) * 4) as usize] as f32 / 255.0).collect())
    }

    fn kept(masks: Vec<Mask>, places: &[[u32; 2]]) -> Option<Vec<f32>> {
        kept_of(SIZE, masks.into_iter().map(Effect::Mask).collect(), places)
    }

    /// How many of the canvas's pixels are kept, a part of one as that.
    fn area(masks: Vec<Mask>) -> Option<f32> {
        let all: Vec<[u32; 2]> = (0..SIZE[1]).flat_map(|y| (0..SIZE[0]).map(move |x| [x, y])).collect();
        Some(kept(masks, &all)?.iter().sum())
    }

    fn close(got: &[f32], want: &[f32], within: f32) {
        assert!(got.len() == want.len() && got.iter().zip(want).all(|(g, w)| (g - w).abs() <= within), "{got:?}, not {want:?}");
    }

    fn circle(n: usize, radius: f32) -> Vec<Point> {
        let at = |k: usize| std::f32::consts::TAU * k as f32 / n as f32;
        (0..n).map(|k| Point { x: at(k).sin() * radius * SIZE[1] as f32 / SIZE[0] as f32, y: at(k).cos() * radius, curve: 1.0 }).collect()
    }

    #[test]
    fn shapes_keep_as_much_as_they_cover() {
        // 60% of the picture each way: 288 by 162.
        let box_area = 288.0 * 162.0;
        let quarter = std::f32::consts::FRAC_PI_4;
        let Some(ellipse) = area(vec![mask(Shape::Ellipse)]) else { return };
        assert!((ellipse / (box_area * quarter) - 1.0).abs() < 2e-3, "{ellipse}");
        let square = area(vec![mask(Shape::Rectangle(0.0))]).unwrap();
        assert!((square / box_area - 1.0).abs() < 1e-3, "{square}");
        let round = area(vec![Mask { rotation: 0.5, ..mask(Shape::Rectangle(1.0)) }]).unwrap();
        let want = box_area - 162.0 * 162.0 * (1.0 - quarter);
        assert!((round / want - 1.0).abs() < 2e-3, "turned, with its ends round: {round}, not {want}");
        let line = area(vec![Mask { position: [0.5, 0.0], ..mask(Shape::Line) }]).unwrap();
        assert!((line / (360.0 * 270.0) - 1.0).abs() < 1e-3, "{line}");
        // Corners are straight between points, and curves round a circle go round it.
        let corner = |x: f32, y: f32| Point { x, y, curve: 0.0 };
        let diamond = area(vec![mask(Shape::Path(vec![corner(0.0, 0.8), corner(0.6, 0.0), corner(0.0, -0.8), corner(-0.6, 0.0)]))]).unwrap();
        assert!((diamond / (288.0 * 216.0 / 2.0) - 1.0).abs() < 2e-3, "{diamond}");
        let radius = 0.8 * 135.0;
        for n in [3, 4, 7, 16] {
            let round = area(vec![mask(Shape::Path(circle(n, 0.8)))]).unwrap();
            let off = round / (std::f32::consts::PI * radius * radius) - 1.0;
            // Three arcs of a third each are as near as such curves come.
            assert!(off.abs() < if n == 3 { 0.02 } else { 4e-3 }, "{n} points: off by {off}");
        }
        // The same half as big, by its scale.
        let half = area(vec![Mask { scale: 0.5, ..mask(Shape::Ellipse) }]).unwrap();
        assert!((half * 4.0 / ellipse - 1.0).abs() < 5e-3, "{half}");
    }

    #[test]
    fn an_edge_fades_as_far_each_way_as_its_feathers() {
        // A pixel here is four of a 1080-line picture's. The edge is at 240.
        let line = Mask { feather: [160.0, 80.0], ..mask(Shape::Line) };
        let at = [[198, 135], [210, 135], [229, 135], [248, 135], [262, 135]];
        let Some(got) = kept(vec![line.clone()], &at) else { return };
        assert!(got[0] > 0.99 && got[4] < 0.01, "whole 42 pixels inside, gone 22 outside: {got:?}");
        assert!((got[2] - 0.5).abs() < 0.03 && got[1] < 0.98 && got[3] > 0.02, "half in the middle between: {got:?}");
        assert!(got.windows(2).all(|w| w[0] >= w[1]), "{got:?}");
        // As soft without one as a pixel is wide, and moved out by what it is grown.
        let sharp = kept(vec![Mask { expand: 40.0, ..mask(Shape::Line) }], &[[248, 9], [251, 9]]).unwrap();
        close(&sharp, &[1.0, 0.0], 0.01);
        // As far around a shape as along a line, whatever its feather is made with.
        for shape in [Shape::Ellipse, Shape::Rectangle(0.0), Shape::Path(circle(8, 1.2))] {
            let round = Mask { size: [0.6, 0.6 * 16.0 / 9.0], scale: 0.5, feather: [40.0, 40.0], ..mask(shape.clone()) };
            // Its edge on the right, in pixels from the middle.
            let edge = if let Shape::Path(_) = shape { 0.6 * 135.0 } else { 72.0 } as u32;
            let got = kept(vec![round], &[[240 + edge - 12, 135], [240 + edge, 135], [240 + edge + 12, 135]]).unwrap();
            assert!(got[0] > 0.98 && got[2] < 0.02 && (got[1] - 0.5).abs() < 0.08, "{shape:?}: {got:?}");
        }
    }

    #[test]
    fn a_feathered_corner_has_no_crease() {
        // Along a row that crosses the line from a square's corner to its middle, what is kept bends
        // no more at once there than anywhere else.
        let square = Mask { feather: [200.0, 0.0], size: [0.8, 0.8], ..mask(Shape::Rectangle(0.0)) };
        let row: Vec<[u32; 2]> = (48..130).map(|x| [x, 27 + 25]).collect();
        let Some(got) = kept(vec![square], &row) else { return };
        let bend = got.windows(3).map(|w| (w[0] - 2.0 * w[1] + w[2]).abs()).fold(0.0, f32::max);
        // Of a distance alone it is the whole slope at once: a fiftieth.
        assert!(bend < 0.009, "{bend}");
    }

    #[test]
    fn inverted_and_faded_masks_keep_the_rest_of_it() {
        let places = [[240, 135], [10, 10]];
        let Some(got) = kept(vec![Mask { invert: true, ..mask(Shape::Ellipse) }], &places) else { return };
        close(&got, &[0.0, 1.0], 0.01);
        close(&kept(vec![Mask { opacity: 0.4, ..mask(Shape::Ellipse) }], &places).unwrap(), &[0.4, 0.0], 0.01);
        close(&kept(vec![Mask { opacity: 0.0, combine: Combine::Subtract, ..mask(Shape::Ellipse) }], &places).unwrap(), &[1.0, 1.0], 0.0);
    }

    #[test]
    fn masks_in_a_row_make_one() {
        let left = Mask { position: [-0.2, 0.0], size: [0.4, 0.4], ..mask(Shape::Rectangle(0.0)) };
        let right = Mask { position: [0.2, 0.0], ..left.clone() };
        // In the left one alone, in both, in the right one alone, in neither.
        let places = [[120, 135], [240, 135], [360, 135], [240, 20]];
        let with = |combine, opacity| vec![left.clone(), Mask { combine, opacity, ..right.clone() }];
        let Some(got) = kept(with(Combine::Add, 1.0), &places) else { return };
        close(&got, &[1.0, 1.0, 1.0, 0.0], 0.0);
        close(&kept(with(Combine::Subtract, 1.0), &places).unwrap(), &[1.0, 0.0, 0.0, 0.0], 0.0);
        close(&kept(with(Combine::Intersect, 1.0), &places).unwrap(), &[0.0, 1.0, 0.0, 0.0], 0.0);
        // Part of one is part of what it does.
        close(&kept(with(Combine::Subtract, 0.25), &places).unwrap(), &[1.0, 0.75, 0.0, 0.0], 0.01);
        // The first one of all takes away from the whole picture, or keeps only its own of it.
        let first = |combine| vec![Mask { combine, ..left.clone() }];
        close(&kept(first(Combine::Subtract), &places).unwrap(), &[0.0, 0.0, 1.0, 1.0], 0.0);
        close(&kept(first(Combine::Intersect), &places).unwrap(), &[1.0, 1.0, 0.0, 0.0], 0.0);
        // Two halves that fade where they meet leave no more than one over the other does.
        let halves = [left.clone(), right.clone()].map(|m| Mask { opacity: 0.5, ..m });
        close(&kept(halves.to_vec(), &places).unwrap(), &[0.5, 0.75, 0.5, 0.0], 0.01);
        // What comes between them parts them: each is then all there is.
        let between = Effect::Blur(4.0);
        let apart = kept_of(SIZE, vec![Effect::Mask(left.clone()), between, Effect::Mask(right)], &places).unwrap();
        close(&apart, &[0.0, 1.0, 0.0, 0.0], 0.01);
    }

    #[test]
    fn a_mask_is_measured_in_the_picture_it_is_on() {
        // A square picture on the wide canvas: 270 pixels of it, from 105 on. A circle stays one.
        let round = Mask { size: [0.8, 0.8], ..mask(Shape::Ellipse) };
        let places = [[240 - 105, 135], [240 - 111, 135], [240, 135 - 105], [240, 135 - 111]];
        let Some(got) = kept_of([540, 540], vec![Effect::Mask(round.clone())], &places) else { return };
        close(&got, &[1.0, 0.0, 1.0, 0.0], 0.01);
        // It goes along with a picture moved after it, and stays on the canvas where that is before.
        let moved = Effect::Transform(Transform { position: [0.5, 0.0, 0.0], ..Default::default() });
        let places = [[240 + 120, 135], [240, 135 - 105]];
        close(&kept_of([540, 540], vec![Effect::Mask(round.clone()), moved.clone()], &places).unwrap(), &[1.0, 0.0], 0.01);
        close(&kept_of([540, 540], vec![moved, Effect::Mask(Mask { size: [0.3, 1.0], ..round })], &places).unwrap(), &[0.0, 0.0], 0.01);
    }

    #[test]
    fn a_shape_shrinks_to_nothing_without_a_jump() {
        let at = |size: f32| area(vec![Mask { size: [size, size], feather: [0.0, 100.0], ..mask(Shape::Ellipse) }]);
        let Some(none) = at(0.0) else { return };
        assert_eq!(none, 0.0);
        let sizes: Vec<f32> = (0..=20).map(|k| at(k as f32 / 100.0).unwrap()).collect();
        let largest = sizes.windows(2).map(|w| w[1] - w[0]).fold(0.0, f32::max);
        assert!(sizes.windows(2).all(|w| w[1] >= w[0]) && largest < 800.0, "{sizes:?}");
        for shape in [Shape::Rectangle(0.3), Shape::Path(circle(4, 0.5)), Shape::Ellipse] {
            assert_eq!(area(vec![Mask { scale: 0.0, ..mask(shape) }]), Some(0.0));
        }
    }

    /// Another track's: a grey bar down the left half of its canvas, half as opaque as it could be.
    fn bar(brightness: bool, matte: bool) -> Shape {
        let half = Transform { position: [-0.5, 0.0, 0.0], scale: 1.0, ..Default::default() };
        let picture = Layer { aspect: 8.0 / 9.0, opacity: 0.5, effects: vec![Effect::Transform(half)], ..layer(image(9, [128, 128, 128, 255], [240, 270])) };
        Shape::Track(Source { track: Uid(2), brightness, matte: matte.then(|| Arc::new(Matte { layers: vec![picture], canvas: SIZE })) })
    }

    #[test]
    fn another_tracks_picture_masks_by_its_alpha_or_its_brightness() {
        let places = [[100, 135], [230, 5], [250, 135], [400, 135]];
        let Some(got) = kept(vec![mask(bar(false, true))], &places) else { return };
        close(&got, &[0.5, 0.5, 0.0, 0.0], 0.01);
        close(&kept(vec![mask(bar(true, true))], &places).unwrap(), &[0.25, 0.25, 0.0, 0.0], 0.01);
        close(&kept(vec![mask(bar(false, false))], &places).unwrap(), &[0.0; 4], 0.0);
        // Moved, turned and resized as shapes are: over to the right, and half as big in its middle.
        close(&kept(vec![Mask { position: [1.0, 0.0], ..mask(bar(false, true)) }], &places).unwrap(), &[0.0, 0.0, 0.5, 0.5], 0.01);
        close(&kept(vec![Mask { rotation: std::f32::consts::PI, ..mask(bar(false, true)) }], &places).unwrap(), &[0.0, 0.0, 0.5, 0.5], 0.01);
        close(&kept(vec![Mask { scale: 0.5, ..mask(bar(false, true)) }], &places).unwrap(), &[0.0, 0.0, 0.0, 0.0], 0.01);
        close(&kept(vec![Mask { scale: 0.5, ..mask(bar(false, true)) }], &[[130, 135], [230, 135]]).unwrap(), &[0.5, 0.5], 0.01);
        // Its edge fades and grows as theirs do.
        let soft = kept(vec![Mask { feather: [40.0, 40.0], ..mask(bar(false, true)) }], &[[227, 135], [240, 135], [253, 135]]).unwrap();
        close(&soft, &[0.5, 0.25, 0.0], 0.03);
        close(&kept(vec![Mask { expand: 40.0, ..mask(bar(false, true)) }], &[[248, 135], [252, 135]]).unwrap(), &[0.5, 0.0], 0.01);
        // Far softened it is made smaller first, which nothing shows of.
        let far = kept(vec![Mask { feather: [500.0, 500.0], ..mask(bar(false, true)) }], &[[100, 135], [240, 135], [380, 135]]).unwrap();
        close(&far, &[0.5, 0.25, 0.0], 0.04);
    }

    #[test]
    fn a_mask_before_a_plugin_is_the_same() {
        let Some(mut c) = compositor() else { return };
        let soft = vec![Effect::Mask(Mask { feather: [60.0, 60.0], ..mask(Shape::Ellipse) }), Effect::Mask(Mask { combine: Combine::Subtract, ..mask(bar(false, true)) })];
        let own = c.process(&image(1, [255; 4], SIZE), &soft).unwrap();
        let row: Vec<[u32; 2]> = (0..SIZE[0]).map(|x| [x, 135]).collect();
        let composited = kept_of(SIZE, soft, &row).unwrap();
        let alone: Vec<f32> = (0..SIZE[0]).map(|x| own[((135 * SIZE[0] + x) * 4 + 3) as usize] as f32 / 255.0).collect();
        close(&alone, &composited, 0.01);
    }
}
