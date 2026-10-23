//! The app's own mouse cursors. Each is a few shapes around its hot spot. On macOS they are drawn
//! once into images that the system moves with the mouse, so they never trail behind it; elsewhere
//! they are painted on top of every frame, over the hidden system cursor.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};

use eframe::egui::{self, Color32, CursorIcon, Rect, Vec2, pos2, vec2};

const FILL: Color32 = Color32::WHITE;
const OUTLINE: Color32 = Color32::BLACK;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Trim {
    pub right: bool,
    pub looping: bool,
}

fn trim_id() -> egui::Id {
    egui::Id::new("mms_trim_cursor")
}

pub fn trim(ctx: &egui::Context, right: bool, looping: bool) {
    ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
    ctx.data_mut(|d| d.insert_temp(trim_id(), Some(Trim { right, looping })));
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

fn stroked(parts: &mut Parts, points: Vec<Vec2>, closed: bool) {
    for (width, color) in [(3.5_f32, OUTLINE), (1.6_f32, FILL)] {
        parts.push(Part::Line(points.clone(), closed, width, color));
    }
}

fn bracket(parts: &mut Parts, shape: Trim) {
    let dir = if shape.right { -1.0 } else { 1.0 };
    let foot = 5.0 * dir;
    stroked(parts, vec![vec2(foot, -10.0), vec2(0.0, -10.0), vec2(0.0, 10.0), vec2(foot, 10.0)], false);
    if shape.looping {
        let center = vec2(-dir * 9.0, -13.0);
        let r = 4.0;
        let arc: Vec<Vec2> = (0..=14)
            .map(|i| {
                let a = -PI * 0.15 + i as f32 / 14.0 * PI * 1.55;
                center + vec2(a.cos(), a.sin()) * r
            })
            .collect();
        let end = *arc.last().unwrap();
        let tangent = (end - arc[arc.len() - 2]).normalized();
        let normal = vec2(-tangent.y, tangent.x);
        for (width, color) in [(3.2_f32, OUTLINE), (1.6_f32, super::theme::clip_loop())] {
            parts.push(Part::Line(arc.clone(), false, width, color));
        }
        let head = vec![end + tangent * 3.0, end - normal * 2.6, end + normal * 2.6];
        parts.push(Part::Fill(head.clone(), super::theme::clip_loop()));
        parts.push(Part::Line(head, true, 0.8, OUTLINE));
    }
}

fn rotated(points: &[Vec2], angle: f32) -> Vec<Vec2> {
    let rot = egui::emath::Rot2::from_angle(angle);
    points.iter().map(|p| rot * *p).collect()
}

/// A small triangle pointing along `angle`, set a little away from the hot spot.
fn pointer(parts: &mut Parts, angle: f32) {
    parts.push(Part::Fill(rotated(&[vec2(2.0, -4.0), vec2(7.5, 0.0), vec2(2.0, 4.0)], angle), FILL));
}

/// Two triangles pointing away from each other.
fn double_arrow(parts: &mut Parts, angle: f32) {
    pointer(parts, angle);
    pointer(parts, angle + PI);
}

fn arrow(parts: &mut Parts) {
    let outline = vec![vec2(0.0, 0.0), vec2(0.0, 16.0), vec2(4.0, 12.5), vec2(7.0, 18.5), vec2(9.5, 17.5), vec2(6.5, 11.5), vec2(11.5, 11.5)];
    parts.push(Part::Fill(vec![vec2(0.0, 0.0), vec2(0.0, 16.0), vec2(4.0, 12.5), vec2(11.5, 11.5)], FILL));
    parts.push(Part::Fill(vec![vec2(4.0, 12.5), vec2(7.0, 18.5), vec2(9.5, 17.5), vec2(6.5, 11.5)], FILL));
    parts.push(Part::Line(outline, true, 1.0, OUTLINE));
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

fn boxed(parts: &mut Parts, r: Rect, radius: f32) {
    let points = rounded(r, radius);
    parts.push(Part::Fill(points.clone(), FILL));
    parts.push(Part::Line(points, true, 1.0, OUTLINE));
}

fn hand(parts: &mut Parts, closed: bool) {
    let palm = Rect::from_center_size(pos2(0.0, 3.0), vec2(12.0, 9.0));
    boxed(parts, palm.expand(0.5), 3.0);
    let fingers = if closed { 2.5 } else { 6.0 };
    for i in 0..4 {
        let x = palm.left() + 1.5 + i as f32 * 3.0;
        boxed(parts, Rect::from_min_max(pos2(x, palm.top() - fingers), pos2(x + 2.4, palm.top() + 2.0)).expand(0.5), 1.2);
    }
    parts.push(Part::Fill(rounded(Rect::from_min_max(pos2(palm.left() + 0.5, palm.top() - 0.5), pos2(palm.right() - 0.5, palm.top() + 3.5)), 0.0), FILL));
}

fn text_beam(parts: &mut Parts) {
    for (width, color) in [(3.0_f32, OUTLINE), (1.2_f32, FILL)] {
        for line in [[vec2(0.0, -8.0), vec2(0.0, 8.0)], [vec2(-3.5, -8.0), vec2(3.5, -8.0)], [vec2(-3.5, 8.0), vec2(3.5, 8.0)]] {
            parts.push(Part::Line(line.to_vec(), false, width, color));
        }
    }
}

fn crosshair(parts: &mut Parts) {
    for (width, color) in [(3.0_f32, OUTLINE), (1.2_f32, FILL)] {
        parts.push(Part::Line(vec![vec2(-8.0, 0.0), vec2(8.0, 0.0)], false, width, color));
        parts.push(Part::Line(vec![vec2(0.0, -8.0), vec2(0.0, 8.0)], false, width, color));
    }
}

fn tool_shape(parts: &mut Parts, points: &[Vec2], fill: Color32) {
    parts.push(Part::Fill(points.to_vec(), fill));
    parts.push(Part::Line(points.to_vec(), true, 1.0, OUTLINE));
}

fn pen(parts: &mut Parts) {
    tool_shape(parts, &[vec2(0.0, 0.0), vec2(2.0, -6.0), vec2(5.0, -3.0)], FILL);
    tool_shape(parts, &[vec2(2.0, -6.0), vec2(11.0, -15.0), vec2(14.0, -12.0), vec2(5.0, -3.0)], FILL);
    tool_shape(parts, &[vec2(11.0, -15.0), vec2(13.0, -17.0), vec2(16.0, -14.0), vec2(14.0, -12.0)], super::theme::accent());
}

fn eraser(parts: &mut Parts) {
    tool_shape(parts, &[vec2(0.0, 0.0), vec2(6.0, -6.0), vec2(11.0, -1.0), vec2(5.0, 5.0)], Color32::from_rgb(204, 102, 102));
    tool_shape(parts, &[vec2(6.0, -6.0), vec2(12.0, -12.0), vec2(17.0, -7.0), vec2(11.0, -1.0)], FILL);
}

fn knife(parts: &mut Parts) {
    for (width, color) in [(3.0_f32, OUTLINE), (1.2_f32, FILL)] {
        parts.push(Part::Line(vec![vec2(0.0, -9.0), vec2(0.0, 9.0)], false, width, color));
    }
    tool_shape(parts, &[vec2(2.0, -12.0), vec2(9.0, -19.0), vec2(11.0, -17.0), vec2(4.0, -10.0)], FILL);
    tool_shape(parts, &[vec2(9.0, -19.0), vec2(13.0, -23.0), vec2(15.0, -21.0), vec2(11.0, -17.0)], Color32::from_gray(90));
}

fn not_allowed(parts: &mut Parts) {
    parts.push(Part::Ring(Vec2::ZERO, 7.0, 3.5, OUTLINE));
    parts.push(Part::Ring(Vec2::ZERO, 7.0, 2.0, FILL));
    parts.push(Part::Line(vec![vec2(-5.0, -5.0), vec2(5.0, 5.0)], false, 3.5, OUTLINE));
    parts.push(Part::Line(vec![vec2(-5.0, -5.0), vec2(5.0, 5.0)], false, 2.0, FILL));
}

/// The shapes of the cursor for `icon`; the trim bracket when a trim was asked for this frame.
fn shapes(icon: CursorIcon, trim: Option<Trim>) -> Parts {
    let mut parts = Vec::new();
    let p = &mut parts;
    match (icon, trim) {
        (CursorIcon::ResizeHorizontal, Some(shape)) => bracket(p, shape),
        (CursorIcon::None, _) => {}
        (CursorIcon::ResizeHorizontal | CursorIcon::ResizeColumn, _) => double_arrow(p, 0.0),
        (CursorIcon::ResizeVertical | CursorIcon::ResizeRow, _) => double_arrow(p, FRAC_PI_2),
        (CursorIcon::ResizeNeSw, _) => double_arrow(p, -FRAC_PI_4),
        (CursorIcon::ResizeNwSe, _) => double_arrow(p, FRAC_PI_4),
        (CursorIcon::ResizeEast, _) => pointer(p, 0.0),
        (CursorIcon::ResizeSouth, _) => pointer(p, FRAC_PI_2),
        (CursorIcon::ResizeWest, _) => pointer(p, PI),
        (CursorIcon::ResizeNorth, _) => pointer(p, -FRAC_PI_2),
        (CursorIcon::ResizeNorthEast, _) => pointer(p, -FRAC_PI_4),
        (CursorIcon::ResizeSouthEast, _) => pointer(p, FRAC_PI_4),
        (CursorIcon::ResizeSouthWest, _) => pointer(p, 3.0 * FRAC_PI_4),
        (CursorIcon::ResizeNorthWest, _) => pointer(p, -3.0 * FRAC_PI_4),
        (CursorIcon::Move | CursorIcon::AllScroll, _) => {
            double_arrow(p, 0.0);
            double_arrow(p, FRAC_PI_2);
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
        use eframe::egui::{LayerId, Order, Pos2, Shape, Stroke};
        ctx.set_cursor_icon(CursorIcon::None);
        let painter = ctx.layer_painter(LayerId::new(Order::Debug, egui::Id::new("mms_cursor")));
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
