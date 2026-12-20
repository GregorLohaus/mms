//! The app's own mouse cursors: a few plain shapes in one colour around the hot spot, without outlines.
//! On macOS they are drawn once into images that the system moves with the mouse, so they never
//! trail behind it; elsewhere they are painted on top of every frame, over the hidden system cursor.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};

use eframe::egui::{self, Color32, CursorIcon, Rect, Vec2, pos2, vec2};

/// Every cursor is plain shapes in one colour, with no outline: white, or the text colour on a
/// light theme, where white would vanish.
fn ink() -> Color32 {
    if super::theme::is_dark() { Color32::WHITE } else { super::theme::text() }
}
/// How wide the cursors' lines are, in points.
const LINE: f32 = 1.6;

/// What dragging a clip's edge does.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Grip {
    /// Moves the edge over the clip's content.
    Trim,
    /// Repeats the clip's content.
    Loop,
    /// Plays the clip's file faster or slower to fill the new length.
    Stretch,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Trim {
    pub right: bool,
    pub grip: Grip,
}

fn trim_id() -> egui::Id {
    egui::Id::new("mms_trim_cursor")
}

pub fn trim(ctx: &egui::Context, right: bool, grip: Grip) {
    ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
    ctx.data_mut(|d| d.insert_temp(trim_id(), Some(Trim { right, grip })));
}

/// One shape of a cursor, in points around its hot spot.
#[derive(Clone, PartialEq, Debug)]
enum Part {
    /// A filled polygon. The painted cursors need it convex.
    Fill(Vec<Vec2>, Color32),
    /// A line through the points, closed back to the first when the flag says so, of a width.
    Line(Vec<Vec2>, bool, f32, Color32),
    /// A circle of a radius, stroked at a width.
    Ring(Vec2, f32, f32, Color32),
}

type Parts = Vec<Part>;

fn fill(parts: &mut Parts, points: &[Vec2]) {
    parts.push(Part::Fill(points.to_vec(), ink()));
}

fn line(parts: &mut Parts, points: &[Vec2]) {
    parts.push(Part::Line(points.to_vec(), false, LINE, ink()));
}

fn bracket(parts: &mut Parts, shape: Trim) {
    let dir = if shape.right { -1.0 } else { 1.0 };
    let foot = 4.5 * dir;
    line(parts, &[vec2(foot, -9.0), vec2(0.0, -9.0), vec2(0.0, 9.0), vec2(foot, 9.0)]);
    if shape.grip == Grip::Stretch {
        // A double arrow outside the bracket: the clip gets longer or shorter.
        let (near, far) = (-dir * 3.5, -dir * 13.0);
        line(parts, &[vec2(near + -dir * 2.5, 0.0), vec2(far - -dir * 2.5, 0.0)]);
        fill(parts, &[vec2(near, 0.0), vec2(near + -dir * 4.0, -3.5), vec2(near + -dir * 4.0, 3.5)]);
        fill(parts, &[vec2(far, 0.0), vec2(far - -dir * 4.0, -3.5), vec2(far - -dir * 4.0, 3.5)]);
    }
    if shape.grip == Grip::Loop {
        let center = vec2(-dir * 8.5, -12.0);
        let r = 3.5;
        let arc: Vec<Vec2> = (0..=14)
            .map(|i| {
                let a = -PI * 0.15 + i as f32 / 14.0 * PI * 1.55;
                center + vec2(a.cos(), a.sin()) * r
            })
            .collect();
        let end = *arc.last().unwrap();
        let tangent = (end - arc[arc.len() - 2]).normalized();
        let normal = vec2(-tangent.y, tangent.x);
        parts.push(Part::Line(arc, false, 1.3, ink()));
        fill(parts, &[end + tangent * 2.8, end - normal * 2.4, end + normal * 2.4]);
    }
}

fn rotated(points: &[Vec2], angle: f32) -> Vec<Vec2> {
    let rot = egui::emath::Rot2::from_angle(angle);
    points.iter().map(|p| rot * *p).collect()
}

/// A small triangle pointing along `angle`, its base `from` the hot spot.
fn pointer(parts: &mut Parts, angle: f32, from: f32) {
    fill(parts, &rotated(&[vec2(from, -4.0), vec2(from + 5.5, 0.0), vec2(from, 4.0)], angle));
}

/// Two triangles pointing away from each other.
fn double_arrow(parts: &mut Parts, angle: f32, from: f32) {
    pointer(parts, angle, from);
    pointer(parts, angle + PI, from);
}

/// The pointer's corners around its tip, which is the hot spot: the notch in its foot between them.
const ARROW: [Vec2; 4] = [vec2(0.0, 0.0), vec2(0.0, 14.5), vec2(4.0, 10.6), vec2(10.4, 10.4)];

/// How far the pointer reaches right and down from its tip.
pub const POINTER_SIZE: Vec2 = vec2(ARROW[3].x, ARROW[1].y);

/// The pointer: a slanted arrowhead with its tip on the hot spot.
fn arrow(parts: &mut Parts) {
    let [tip, foot, notch, wing] = ARROW;
    fill(parts, &[tip, foot, notch]);
    fill(parts, &[tip, notch, wing]);
}

/// Someone else's pointer, its tip at `at`.
pub fn paint_pointer(painter: &egui::Painter, at: egui::Pos2, color: Color32) {
    let [tip, foot, notch, wing] = ARROW.map(|v| at + v);
    for half in [vec![tip, foot, notch], vec![tip, notch, wing]] {
        painter.add(egui::Shape::convex_polygon(half, color, egui::Stroke::NONE));
    }
    // Where the halves meet, both are feathered.
    painter.line_segment([tip + vec2(0.6, 1.6), notch], egui::Stroke::new(1.0_f32, color));
}

/// A rectangle with rounded corners, as a polygon.
fn rounded(r: Rect, radius: f32) -> Vec<Vec2> {
    let radius = radius.min(r.width() / 2.0).min(r.height() / 2.0);
    let corners = [(r.right() - radius, r.bottom() - radius, 0.0), (r.left() + radius, r.bottom() - radius, FRAC_PI_2), (r.left() + radius, r.top() + radius, PI), (r.right() - radius, r.top() + radius, 3.0 * FRAC_PI_2)];
    corners
        .iter()
        .flat_map(|&(x, y, from)| (0..=4).map(move |i| {
            let a = from + i as f32 / 4.0 * FRAC_PI_2;
            vec2(x + a.cos() * radius, y + a.sin() * radius)
        }))
        .collect()
}

/// A rounded palm with four rounded fingers, the middle ones longest, and a thumb at its side;
/// closed, the fingers curl down to knuckles and the thumb tucks in.
fn hand(parts: &mut Parts, closed: bool) {
    let palm = Rect::from_center_size(pos2(0.5, 3.5), vec2(11.0, 9.0));
    fill(parts, &rounded(palm, 4.0));
    let reach: [f32; 4] = if closed { [1.5, 2.0, 2.0, 1.5] } else { [4.5, 6.5, 6.0, 4.5] };
    for (i, reach) in reach.into_iter().enumerate() {
        let x = palm.left() + 0.4 + i as f32 * 2.6;
        // Each a capsule: rounded at its tip, sunk into the palm at its foot.
        fill(parts, &rounded(Rect::from_min_max(pos2(x, palm.top() - reach), pos2(x + 2.5, palm.top() + 2.5)), 1.25));
    }
    let thumb = rounded(Rect::from_min_max(pos2(-1.25, if closed { -3.0 } else { -6.0 }), pos2(1.25, 1.0)), 1.25);
    let at = vec2(palm.left() + 0.6, palm.center().y + 0.5);
    fill(parts, &rotated(&thumb, if closed { -0.4 } else { -0.9 }).into_iter().map(|p| p + at).collect::<Vec<_>>());
}

fn text_beam(parts: &mut Parts) {
    line(parts, &[vec2(0.0, -8.0), vec2(0.0, 8.0)]);
    line(parts, &[vec2(-3.0, -8.0), vec2(3.0, -8.0)]);
    line(parts, &[vec2(-3.0, 8.0), vec2(3.0, 8.0)]);
}

/// Four short lines around the hot spot, which is left clear.
fn crosshair(parts: &mut Parts) {
    for angle in [0.0, FRAC_PI_2, PI, -FRAC_PI_2] {
        line(parts, &rotated(&[vec2(2.5, 0.0), vec2(8.0, 0.0)], angle));
    }
}

/// A pencil writing at the hot spot: its tip apart from its body.
fn pen(parts: &mut Parts) {
    fill(parts, &[vec2(0.0, 0.0), vec2(1.3, -4.2), vec2(4.2, -1.3)]);
    fill(parts, &[vec2(2.2, -5.4), vec2(12.0, -15.2), vec2(15.2, -12.0), vec2(5.4, -2.2)]);
}

/// An eraser rubbing at the hot spot: its rubber end apart from its sleeve.
fn eraser(parts: &mut Parts) {
    fill(parts, &[vec2(0.0, 0.0), vec2(5.5, -5.5), vec2(10.5, -0.5), vec2(5.0, 5.0)]);
    fill(parts, &[vec2(6.6, -6.6), vec2(12.0, -12.0), vec2(17.0, -7.0), vec2(11.6, -1.6)]);
}

/// The cut line through the hot spot, with a blade above it.
fn knife(parts: &mut Parts) {
    line(parts, &[vec2(0.0, -8.0), vec2(0.0, 8.0)]);
    fill(parts, &[vec2(2.5, -10.0), vec2(10.0, -17.5), vec2(12.5, -15.0), vec2(5.0, -7.5)]);
}

fn not_allowed(parts: &mut Parts) {
    parts.push(Part::Ring(Vec2::ZERO, 6.5, LINE, ink()));
    line(parts, &[vec2(-4.6, -4.6), vec2(4.6, 4.6)]);
}

/// The shapes of the cursor for `icon`; the trim bracket when a trim was asked for this frame.
fn shapes(icon: CursorIcon, trim: Option<Trim>) -> Parts {
    let mut parts = Vec::new();
    let p = &mut parts;
    match (icon, trim) {
        (CursorIcon::ResizeHorizontal, Some(shape)) => bracket(p, shape),
        (CursorIcon::None, _) => {}
        (CursorIcon::ResizeHorizontal | CursorIcon::ResizeColumn, _) => double_arrow(p, 0.0, 2.0),
        (CursorIcon::ResizeVertical | CursorIcon::ResizeRow, _) => double_arrow(p, FRAC_PI_2, 2.0),
        (CursorIcon::ResizeNeSw, _) => double_arrow(p, -FRAC_PI_4, 2.0),
        (CursorIcon::ResizeNwSe, _) => double_arrow(p, FRAC_PI_4, 2.0),
        (CursorIcon::ResizeEast, _) => pointer(p, 0.0, 2.0),
        (CursorIcon::ResizeSouth, _) => pointer(p, FRAC_PI_2, 2.0),
        (CursorIcon::ResizeWest, _) => pointer(p, PI, 2.0),
        (CursorIcon::ResizeNorth, _) => pointer(p, -FRAC_PI_2, 2.0),
        (CursorIcon::ResizeNorthEast, _) => pointer(p, -FRAC_PI_4, 2.0),
        (CursorIcon::ResizeSouthEast, _) => pointer(p, FRAC_PI_4, 2.0),
        (CursorIcon::ResizeSouthWest, _) => pointer(p, 3.0 * FRAC_PI_4, 2.0),
        (CursorIcon::ResizeNorthWest, _) => pointer(p, -3.0 * FRAC_PI_4, 2.0),
        (CursorIcon::Move | CursorIcon::AllScroll, _) => {
            double_arrow(p, 0.0, 4.5);
            double_arrow(p, FRAC_PI_2, 4.5);
        }
        (CursorIcon::Grab, _) => hand(p, false),
        (CursorIcon::Grabbing, _) => hand(p, true),
        (CursorIcon::Text | CursorIcon::VerticalText, _) => text_beam(p),
        (CursorIcon::Crosshair, _) => crosshair(p),
        (CursorIcon::Cell, _) => knife(p),
        (CursorIcon::Alias, _) => pen(p),
        (CursorIcon::NoDrop, _) => eraser(p),
        (CursorIcon::NotAllowed, _) => not_allowed(p),
        _ => arrow(p),
    }
    parts
}

/// Where the cursor is painted, where it is: over everything, and what else is painted there before.
pub fn layer() -> egui::LayerId {
    egui::LayerId::new(egui::Order::Debug, egui::Id::new("mms_cursor"))
}

pub fn paint(ctx: &egui::Context) {
    let icon = ctx.output(|o| o.cursor_icon);
    let trim = ctx.data_mut(|d| d.remove_temp::<Option<Trim>>(trim_id())).flatten();
    let Some(at) = ctx.input(|i| i.pointer.latest_pos()) else {
        return;
    };
    if !ctx.input(|i| i.pointer.has_pointer()) {
        return;
    }
    let parts = shapes(icon, trim);
    #[cfg(target_os = "macos")]
    {
        // The window's own cursor stays put, so the system never swaps it back in; ours is set over it.
        let _ = at;
        ctx.set_cursor_icon(CursorIcon::Default);
        let scale = ctx.pixels_per_point();
        mac::show(&parts, scale, scale / ctx.native_pixels_per_point().unwrap_or(scale));
    }
    #[cfg(not(target_os = "macos"))]
    {
        use eframe::egui::{Pos2, Shape, Stroke};
        ctx.set_cursor_icon(CursorIcon::None);
        let painter = ctx.layer_painter(layer());
        let at = pos2(at.x.round() + 0.5, at.y.round() + 0.5);
        for part in parts {
            match part {
                Part::Fill(points, color) => painter.add(Shape::convex_polygon(points.iter().map(|p| at + *p).collect(), color, Stroke::NONE)),
                Part::Line(points, closed, width, color) => {
                    let points: Vec<Pos2> = points.iter().map(|p| at + *p).collect();
                    painter.add(if closed { Shape::closed_line(points, Stroke::new(width, color)) } else { Shape::line(points, Stroke::new(width, color)) })
                }
                Part::Ring(center, radius, width, color) => painter.add(Shape::circle_stroke(at + center, radius, Stroke::new(width, color))),
            };
        }
    }
}

/// A cursor's shapes drawn into premultiplied RGBA pixels, `scale` pixels to the point: the pixels,
/// their width and height, and where the hot spot lands in points from the top left.
fn rasterize(parts: &Parts, scale: f32) -> (Vec<u8>, usize, usize, Vec2) {
    let mut bounds = Rect::from_min_max(pos2(-1.0, -1.0), pos2(1.0, 1.0));
    for part in parts {
        match part {
            Part::Fill(points, _) => points.iter().for_each(|p| bounds.extend_with(p.to_pos2())),
            Part::Line(points, _, width, _) => points.iter().for_each(|p| bounds = bounds.union(Rect::from_center_size(p.to_pos2(), Vec2::splat(*width)))),
            Part::Ring(c, r, width, _) => bounds = bounds.union(Rect::from_center_size(c.to_pos2(), Vec2::splat(2.0 * r + width))),
        }
    }
    let bounds = bounds.expand(1.0);
    let (w, h) = ((bounds.width() * scale).ceil() as usize, (bounds.height() * scale).ceil() as usize);
    const N: usize = 4;
    let segment_distance = |p: Vec2, a: Vec2, b: Vec2| {
        let ab = b - a;
        let t = ((p - a).dot(ab) / ab.length_sq().max(1e-9)).clamp(0.0, 1.0);
        (p - (a + ab * t)).length()
    };
    let inside = |p: Vec2, points: &[Vec2]| {
        let mut odd = false;
        for (i, a) in points.iter().enumerate() {
            let b = points[(i + 1) % points.len()];
            if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
                odd = !odd;
            }
        }
        odd
    };
    let covers = |part: &Part, p: Vec2| match part {
        Part::Fill(points, _) => inside(p, points),
        Part::Line(points, closed, width, _) => {
            let ends = if *closed { points.len() } else { points.len().saturating_sub(1) };
            (0..ends).any(|i| segment_distance(p, points[i], points[(i + 1) % points.len()]) <= width / 2.0)
        }
        Part::Ring(c, r, width, _) => ((p - *c).length() - r).abs() <= width / 2.0,
    };
    let mut pixels = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let mut out = [0.0f32; 4];
            for part in parts {
                let mut hits = 0;
                for sy in 0..N {
                    for sx in 0..N {
                        let p = bounds.min.to_vec2() + vec2((x as f32 + (sx as f32 + 0.5) / N as f32) / scale, (y as f32 + (sy as f32 + 0.5) / N as f32) / scale);
                        hits += covers(part, p) as usize;
                    }
                }
                if hits == 0 {
                    continue;
                }
                let color = match part {
                    Part::Fill(_, c) | Part::Line(_, _, _, c) | Part::Ring(_, _, _, c) => *c,
                };
                let alpha = hits as f32 / (N * N) as f32 * color.a() as f32 / 255.0;
                let src = [color.r(), color.g(), color.b()].map(|v| v as f32 / 255.0 * alpha);
                for k in 0..3 {
                    out[k] = src[k] + out[k] * (1.0 - alpha);
                }
                out[3] = alpha + out[3] * (1.0 - alpha);
            }
            let at = (y * w + x) * 4;
            for k in 0..4 {
                pixels[at + k] = (out[k] * 255.0).round() as u8;
            }
        }
    }
    (pixels, w, h, -bounds.min.to_vec2())
}

#[cfg(target_os = "macos")]
mod mac {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::hash::{Hash, Hasher};

    use objc2::AllocAnyThread;
    use objc2::rc::Retained;
    use objc2_app_kit::{NSBitmapImageRep, NSCursor, NSDeviceRGBColorSpace, NSImage};
    use objc2_foundation::{NSPoint, NSSize};

    use super::{Part, Parts};

    thread_local! {
        static CURSORS: RefCell<HashMap<u64, Retained<NSCursor>>> = RefCell::new(HashMap::new());
    }

    fn key(parts: &Parts, scale: f32, zoom: f32) -> u64 {
        let mut bits: Vec<u32> = vec![scale.to_bits(), zoom.to_bits()];
        let mut float = |v: f32| bits.push(v.to_bits());
        for part in parts {
            let (points, extra, color): (&[eframe::egui::Vec2], [f32; 3], _) = match part {
                Part::Fill(p, c) => (p, [0.0; 3], c),
                Part::Line(p, closed, w, c) => (p, [1.0, *closed as u8 as f32, *w], c),
                Part::Ring(center, r, w, c) => (std::slice::from_ref(center), [2.0, *r, *w], c),
            };
            for p in points {
                float(p.x);
                float(p.y);
            }
            extra.iter().for_each(|v| float(*v));
            float(f32::from_bits(u32::from_le_bytes(color.to_array())));
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        bits.hash(&mut h);
        h.finish()
    }

    /// Makes the cursor with these shapes the system's, `scale` pixels to the point and `zoom`
    /// times the size of a screen point.
    pub fn show(parts: &Parts, scale: f32, zoom: f32) {
        let key = key(parts, scale, zoom);
        let cursor = CURSORS.with(|c| c.borrow().get(&key).cloned()).or_else(|| {
            let cursor = make(parts, scale, zoom)?;
            CURSORS.with(|c| c.borrow_mut().insert(key, cursor.clone()));
            Some(cursor)
        });
        if let Some(cursor) = cursor {
            cursor.set();
        }
    }

    fn make(parts: &Parts, scale: f32, zoom: f32) -> Option<Retained<NSCursor>> {
        let (pixels, w, h, hot) = super::rasterize(parts, scale);
        // SAFETY: a null plane pointer makes the image allocate its own pixels, which are then
        // filled from ours: `w * h` pixels of four 8-bit premultiplied samples, rows packed.
        unsafe {
            let rep = NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(),
                std::ptr::null_mut(),
                w as isize,
                h as isize,
                8,
                4,
                true,
                false,
                NSDeviceRGBColorSpace,
                (w * 4) as isize,
                32,
            )?;
            let data = rep.bitmapData();
            if data.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), data, pixels.len());
            let points = |v: f32| (v / scale * zoom) as f64;
            let size = NSSize::new(points(w as f32), points(h as f32));
            rep.setSize(size);
            let image = NSImage::initWithSize(NSImage::alloc(), size);
            image.addRepresentation(&rep);
            Some(NSCursor::initWithImage_hotSpot(NSCursor::alloc(), &image, NSPoint::new((hot.x * zoom) as f64, (hot.y * zoom) as f64)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_arrows_are_two_bare_triangles_pointing_apart() {
        let parts = shapes(CursorIcon::ResizeHorizontal, None);
        assert_eq!(parts.len(), 2);
        let tips: Vec<f32> = parts
            .iter()
            .map(|p| match p {
                Part::Fill(points, _) => points.iter().map(|v| v.x).fold(0.0, |a: f32, x| if x.abs() > a.abs() { x } else { a }),
                other => panic!("no outline expected, got {other:?}"),
            })
            .collect();
        assert!(tips[0] > 5.0 && tips[1] < -5.0, "{tips:?}");
    }

    #[test]
    fn every_cursor_is_plain_white() {
        let trims = [None, Some(Trim { right: true, grip: Grip::Loop }), Some(Trim { right: true, grip: Grip::Stretch }), Some(Trim { right: false, grip: Grip::Trim })];
        for icon in [CursorIcon::Default, CursorIcon::Grab, CursorIcon::Grabbing, CursorIcon::Text, CursorIcon::Crosshair, CursorIcon::Cell, CursorIcon::Alias, CursorIcon::NoDrop, CursorIcon::NotAllowed, CursorIcon::Move, CursorIcon::ResizeEast] {
            for trim in trims {
                for part in shapes(icon, trim) {
                    let color = match part {
                        Part::Fill(_, c) | Part::Line(_, _, _, c) | Part::Ring(_, _, _, c) => c,
                    };
                    assert_eq!(color, Color32::WHITE, "{icon:?} {trim:?}");
                }
            }
        }
    }

    #[test]
    fn rasterized_cursors_put_the_hot_spot_inside_and_draw_the_shape() {
        let (pixels, w, h, hot) = rasterize(&shapes(CursorIcon::ResizeHorizontal, None), 2.0);
        assert!(hot.x > 0.0 && hot.x * 2.0 < w as f32 && hot.y * 2.0 < h as f32);
        let alpha = |x: usize, y: usize| pixels[(y * w + x) * 4 + 3];
        let (cx, cy) = ((hot.x * 2.0) as usize, (hot.y * 2.0) as usize);
        assert_eq!(alpha(cx, cy), 0, "the gap between the triangles is clear");
        assert_eq!(alpha(cx + 8, cy), 255, "the right triangle is solid");
        assert_eq!(alpha(cx - 8, cy), 255, "and the left one");
    }
}
