use eframe::egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Stroke, pos2};

use super::theme;
use crate::model::Bars;

/// Time across the screen. `x` and `beat` place what is heard (the playhead, clips' edges, a
/// selection); `x_written` and `written` place what is written on the grid (notes, automation and
/// modulators' points, a pattern's steps, the grid's lines), which is heard through the swing, so
/// every view of the grid shows it swung alike.
#[derive(Clone, Debug)]
pub struct TimeAxis {
    pub left: f32,
    pub scroll: f64,
    pub px_per_beat: f32,
    /// The swing the grid plays through; none, straight.
    swing: Option<std::sync::Arc<crate::model::Swing>>,
    /// Where this axis's beat 0 is in the song's time, which the swing is in: a clip's content
    /// time is the song's shifted.
    origin: f64,
    /// How large a pixel of the screen is, in points, for a view to scroll by whole ones; 0 where
    /// that isn't known, for one that doesn't.
    pixel: f32,
    /// How far, in beats, it has been scrolled past the pixel it is on.
    rest: f64,
    /// What it stays within, where what it shows has an end.
    within: Option<Within>,
}

/// The ends of what an axis shows.
#[derive(Clone, Copy, Debug)]
struct Within {
    length: f64,
    /// How wide what is in sight is drawn.
    width: f32,
    /// How much is in sight at the closest.
    least: f64,
}

impl TimeAxis {
    pub const MIN_ZOOM: f32 = 2.0;
    pub const MAX_ZOOM: f32 = 1200.0;

    pub fn new(px_per_beat: f32) -> Self {
        Self { left: 0.0, scroll: 0.0, px_per_beat, swing: None, origin: 0.0, pixel: 0.0, rest: 0.0, within: None }
    }

    /// From `left`, `px_per_beat` across, scrolled to `scroll`.
    pub fn at(left: f32, scroll: f64, px_per_beat: f32) -> Self {
        Self { left, scroll, px_per_beat, swing: None, origin: 0.0, pixel: 0.0, rest: 0.0, within: None }
    }

    /// Swinging the grid as `swing` does, from the song's start.
    pub fn swing(&mut self, swing: crate::model::Swing) {
        self.swing = (!swing.straight()).then(|| std::sync::Arc::new(swing));
    }

    /// The same, the grid straight: for what doesn't play through the swing.
    pub fn straight(&self) -> Self {
        Self { swing: None, ..self.clone() }
    }

    /// The axis `clip`'s content is laid out on: through the swing when it is on the grid (notes,
    /// drawings, warped or stretched media), straight when it plays as recorded.
    pub fn for_clip(&self, clip: &crate::model::Clip) -> Self {
        if clip.on_grid() { self.clone() } else { self.straight() }
    }

    pub fn x(&self, beat: f64) -> f32 {
        self.left + ((beat - self.scroll) * self.px_per_beat as f64) as f32
    }

    /// Where a line at `beat` is drawn to be sharp: `x` on a pixel's edge. As the view scrolls by
    /// whole pixels too, all that is drawn in it moves as one, rather than each line at a moment of
    /// its own.
    pub fn line(&self, beat: f64) -> f32 {
        let pixel = if self.pixel > 0.0 { self.pixel } else { 1.0 };
        // What is right between two pixels always goes to the same one, however its place comes out.
        (self.x(beat) / pixel + 1e-3).round() * pixel
    }

    /// Has it scroll by whole pixels, of a screen with so many `per_point`.
    pub fn on_pixels(&mut self, per_point: f32) {
        self.pixel = 1.0 / per_point;
    }

    /// Scrolls to `scroll`, the pixel nearest to it, keeping what is left over for the next time.
    fn scroll_to(&mut self, scroll: f64) {
        let end = self.within.map_or(f64::INFINITY, |w| w.length - (w.width / self.px_per_beat) as f64);
        let scroll = scroll.min(end).max(0.0);
        self.scroll = if self.pixel > 0.0 {
            let pixels = self.px_per_beat as f64 / self.pixel as f64;
            (scroll * pixels).round() / pixels
        } else {
            scroll
        };
        self.rest = scroll - self.scroll;
    }

    pub fn beat(&self, x: f32) -> f64 {
        self.scroll + ((x - self.left) / self.px_per_beat) as f64
    }

    /// Where `beat` as written is heard.
    pub fn heard(&self, beat: f64) -> f64 {
        match &self.swing {
            Some(s) => s.heard(beat + self.origin) - self.origin,
            None => beat,
        }
    }

    /// Where something written at `beat` is drawn: where it is heard.
    pub fn x_written(&self, beat: f64) -> f32 {
        self.x(self.heard(beat))
    }

    /// The beat as written that is heard at `beat`.
    pub fn written_of(&self, beat: f64) -> f64 {
        match &self.swing {
            Some(s) => s.written(beat + self.origin) - self.origin,
            None => beat,
        }
    }

    /// The beat as written that is heard at `x`.
    pub fn written(&self, x: f32) -> f64 {
        self.written_of(self.beat(x))
    }

    /// The same view measured in a clip's content time, where song = content + `by`.
    pub fn shifted(&self, by: f64) -> Self {
        Self { scroll: self.scroll - by, origin: self.origin + by, ..self.clone() }
    }

    /// The beat on the grid nearest to `beat`: on the song's, whose lines the view shows, wherever
    /// in it this axis starts.
    pub fn on_grid(&self, beat: f64, snap: crate::session::Snap, bypass: bool) -> f64 {
        snap.apply(beat + self.origin, bypass) - self.origin
    }

    pub fn width(&self, beats: f64) -> f32 {
        (beats * self.px_per_beat as f64) as f32
    }

    pub fn pan(&mut self, dx: f32) {
        self.scroll_to(self.scroll + self.rest - (dx / self.px_per_beat) as f64);
    }

    pub fn zoom_at(&mut self, x: f32, factor: f32) {
        let anchor = self.beat(x) + self.rest;
        let (least, most) = self.within.map_or((Self::MIN_ZOOM, Self::MAX_ZOOM), |w| ((w.width as f64 / w.length) as f32, (w.width as f64 / w.least) as f32));
        self.px_per_beat = (self.px_per_beat * factor).clamp(least, most);
        self.scroll_to(anchor - ((x - self.left) / self.px_per_beat) as f64);
    }

    pub fn visible(&self, rect: Rect) -> (f64, f64) {
        (self.beat(rect.left()), self.beat(rect.right()))
    }

    /// Scrolls to have `beat` in the middle of `rect`, always on the same pixel there.
    pub fn follow(&mut self, rect: Rect, beat: f64) {
        let pixel = if self.pixel > 0.0 { self.pixel } else { 1.0 };
        let middle = ((rect.center().x - self.left) / pixel).round() * pixel;
        self.scroll_to(beat - (middle / self.px_per_beat) as f64);
        self.rest = 0.0;
    }

    /// Scrolls to `beat` unless it is well in sight in `rect` already.
    pub fn reveal(&mut self, rect: Rect, beat: f64) {
        let (start, end) = self.visible(rect);
        let edge = (end - start) * 0.05;
        if beat < start + edge || beat > end - edge {
            self.follow(rect, beat);
        }
    }

    /// How far apart lines are, at least `min_px`: a power of two of a beat, or bars.
    pub fn grid_step(&self, beats_per_bar: f64, min_px: f32) -> f64 {
        let mut step = 1.0 / 64.0;
        while self.width(step) < min_px {
            step *= 2.0;
            if step >= beats_per_bar {
                let mut bars = beats_per_bar;
                while self.width(bars) < min_px {
                    bars *= 2.0;
                }
                return bars;
            }
        }
        step
    }
}

/// How much of something with an end (a sample, a window of the song) is in sight across a graph: from
/// one share of it to another.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Sight {
    pub from: f64,
    pub to: f64,
}

impl Default for Sight {
    fn default() -> Self {
        Self { from: 0.0, to: 1.0 }
    }
}

impl Sight {
    pub fn whole(self) -> bool {
        self == Self::default()
    }

    /// How many times closer it is than all of it.
    pub fn closer(self) -> f64 {
        1.0 / (self.to - self.from)
    }

    /// The axis it is laid out on across `rect`, all of it `length` long. `go` can move that as any
    /// other (`wheel`, `middle_pan`), but not past its ends, nor closer than `least` in sight.
    pub fn go(&mut self, rect: Rect, length: f64, least: f64, go: impl FnOnce(&mut TimeAxis)) -> TimeAxis {
        let width = rect.width().max(1.0);
        let mut axis = TimeAxis::at(rect.left(), self.from * length, (width as f64 / (length * (self.to - self.from))) as f32);
        axis.within = Some(Within { length, width, least: least.min(length) });
        let before = (axis.scroll, axis.px_per_beat);
        go(&mut axis);
        if (axis.scroll, axis.px_per_beat) != before {
            let from = axis.scroll / length;
            let to = (from + width as f64 / axis.px_per_beat as f64 / length).min(1.0);
            *self = if to - from > 1.0 - 1e-6 { Self::default() } else { Self { from, to } };
        }
        axis
    }
}

fn bar_every(axis: &TimeAxis, bpb: f64, min_px: f32) -> i64 {
    let mut n = 1i64;
    while axis.width(n as f64 * bpb) < min_px && n < 1 << 20 {
        n *= 2;
    }
    n
}

/// The lines across `rect`: (beat, 0 bar / 1 beat / 2 between, bar). With a `grid` they fall on
/// it, every other one dropped (and so on) while they would come closer than `min_px`; without, as
/// fine as `min_px` allows.
fn lines(axis: &TimeAxis, rect: Rect, bars: &Bars, min_px: f32, grid: Option<f64>) -> Vec<(f64, u8, i64)> {
    let (start, end) = axis.visible(rect);
    let bpb = bars.beats_per_bar(start);
    let step = match grid.filter(|g| *g > 1e-9) {
        Some(mut g) => {
            while axis.width(g) < min_px {
                g *= 2.0;
            }
            g
        }
        None => axis.grid_step(bpb, min_px),
    };
    let mut out = Vec::new();
    if step >= bpb {
        let every = bar_every(axis, bpb, min_px);
        for (bar, at) in bars.bar_lines(start, end) {
            if bar.rem_euclid(every) == 0 {
                out.push((at, 0, bar));
            }
        }
        return out;
    }
    for (bar, at) in bars.bar_lines(start, end) {
        out.push((at, 0, bar));
        let stop = bars.bar_end(at);
        let mut k = 1.0;
        while at + k * step < stop - 1e-9 && at + k * step <= end {
            let off = k * step;
            out.push((at + off, if off.fract().abs() < 1e-9 { 1 } else { 2 }, bar));
            k += 1.0;
        }
    }
    out
}

/// The song's time: its bars, and the swing everything on the grid plays through, for the views
/// that lay out a time of their own (a cycle, a pattern) to take theirs from.
pub struct SongTime {
    pub bars: Bars,
    pub swing: crate::model::Swing,
}

impl SongTime {
    pub fn of(project: &crate::model::Project) -> Self {
        let meters = project.meters();
        Self { bars: Bars::new(&meters), swing: crate::model::Swing::new(&meters) }
    }
}

/// The bar, beat and grid lines behind a lane: on the snap grid when there is one, so its size
/// shows. The steps `axis`'s swing moves are drawn where they are heard, tinted.
pub fn draw_grid(painter: &Painter, rect: Rect, axis: &TimeAxis, bars: &Bars, snap: crate::session::Snap) {
    let grid = match snap {
        crate::session::Snap::Grid(g) => Some(g),
        crate::session::Snap::Off => None,
    };
    // Lines on the snap grid between beats stand out a little more than the theme's faintest, so
    // the grid's size can be told at a glance.
    let sub = match grid {
        Some(_) => theme::grid_sub().lerp_to_gamma(theme::grid_beat(), 0.5),
        None => theme::grid_sub(),
    };
    for (beat, level, _) in lines(axis, rect, bars, 4.0, grid) {
        // A line the swing moves is drawn where it is heard, tinted; the swing adds none, so the
        // grid's size still shows.
        let heard = axis.heard(beat);
        let color = match level {
            _ if (heard - beat).abs() > 1e-9 => theme::accent().gamma_multiply(0.3),
            0 => theme::grid_bar(),
            1 => theme::grid_beat(),
            _ => sub,
        };
        let x = axis.line(heard) + 0.5;
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0_f32, color));
    }
}

/// A pattern's steps across a rect (a drum machine's, an Acid Synth's, an arpeggio's): `count` steps of `beats`
/// each from its first, written straight and heard through the swing as the instruments play
/// them, on an axis of their own and drawn as every timeline's grid is.
pub struct Steps {
    axis: TimeAxis,
    bars: Bars,
    beats: f64,
    count: usize,
}

impl Steps {
    /// Across `left` to `right`, swinging from its first step as the song swings at `at`, after a
    /// swing of its `own`.
    pub fn new(song: &SongTime, at: f64, left: f32, right: f32, count: usize, beats: f64, own: crate::model::Groove) -> Self {
        let mut axis = TimeAxis::at(left, 0.0, (right - left) / (count as f64 * beats) as f32);
        axis.swing(crate::model::Swing::only(crate::model::Groove { origin: 0.0, ..song.swing.at(at) }).after(own));
        Self { axis, bars: song.bars.clone(), beats, count }
    }

    /// Where step `step` starts (`count` for where the last ends), as it is heard.
    pub fn x(&self, step: usize) -> f32 {
        self.within(step as f64)
    }

    /// Where `steps` from the first is, between steps too.
    pub fn within(&self, steps: f64) -> f32 {
        self.axis.x_written(steps * self.beats)
    }

    /// The step heard at `x`.
    pub fn at(&self, x: f32) -> usize {
        ((self.axis.written(x) / self.beats).floor().max(0.0) as usize).min(self.count.saturating_sub(1))
    }

    /// The step heard `beats` after the first started.
    pub fn after(&self, beats: f64) -> usize {
        ((self.axis.written_of(beats) / self.beats).floor() as i64).rem_euclid(self.count.max(1) as i64) as usize
    }

    /// The step lines down `rect`, as a timeline's grid: beats and bars stronger, swung steps tinted.
    pub fn draw(&self, painter: &Painter, rect: Rect) {
        draw_grid(painter, rect, &self.axis, &self.bars, crate::session::Snap::Grid(self.beats));
    }
}

pub fn draw_ruler(
    painter: &Painter,
    rect: Rect,
    axis: &TimeAxis,
    bars: &Bars,
    loop_range: Option<(f64, f64)>,
    looping: bool,
) {
    painter.rect_filled(rect, 0.0, theme::header());
    if let Some((a, b)) = loop_range {
        let r = Rect::from_x_y_ranges(axis.x(a)..=axis.x(b), rect.top()..=rect.top() + 8.0)
            .intersect(rect);
        let color = if looping {
            theme::accent().gamma_multiply(0.8)
        } else {
            theme::loop_range()
        };
        painter.rect_filled(r, 0.0, color);
    }
    let (start, _) = axis.visible(rect);
    let label_every = bar_every(axis, bars.beats_per_bar(start), 48.0);
    for (beat, level, bar) in lines(axis, rect, bars, 8.0, None) {
        let x = axis.line(beat) + 0.5;
        let is_label = level == 0 && bar.rem_euclid(label_every) == 0;
        let h = if is_label {
            rect.height()
        } else if level == 0 {
            rect.height() * 0.5
        } else {
            rect.height() * 0.25
        };
        painter.line_segment(
            [pos2(x, rect.bottom() - h), pos2(x, rect.bottom())],
            Stroke::new(1.0_f32, theme::grid_bar()),
        );
        if is_label {
            painter.text(
                pos2(x + 3.0, rect.bottom() - 2.0),
                Align2::LEFT_BOTTOM,
                format!("{}", bar + 1),
                FontId::proportional(11.0),
                theme::text_dim(),
            );
        }
    }
    painter.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0_f32, theme::separator()));
}

/// The playhead's line down `rect`, on a pixel's middle as the grid's lines are, so that moving it
/// stays one sharp line rather than smearing across two.
pub fn draw_playhead(painter: &Painter, rect: Rect, axis: &TimeAxis, beat: f64) {
    draw_playhead_in(painter, rect, axis, beat, theme::playhead());
}

/// A playhead's line in `color`, as someone else's has theirs.
pub fn draw_playhead_in(painter: &Painter, rect: Rect, axis: &TimeAxis, beat: f64, color: Color32) {
    let x = axis.line(beat) + 0.5;
    if x >= rect.left() && x <= rect.right() {
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0_f32, color));
    }
}

pub fn draw_playhead_marker(painter: &Painter, rect: Rect, axis: &TimeAxis, beat: f64, color: Color32) {
    let x = axis.line(beat) + 0.5;
    if x >= rect.left() && x <= rect.right() {
        let b = rect.bottom();
        painter.add(eframe::egui::Shape::convex_polygon(
            vec![Pos2::new(x - 5.0, b - 8.0), Pos2::new(x + 5.0, b - 8.0), Pos2::new(x, b)],
            color,
            Stroke::NONE,
        ));
    }
}

/// Where playing starts from (the remembered position): a flag at the top of the ruler, under
/// the loop strip, on a line down it.
pub fn draw_cue_marker(painter: &Painter, rect: Rect, axis: &TimeAxis, beat: f64) {
    let x = axis.line(beat) + 0.5;
    if x < rect.left() || x > rect.right() {
        return;
    }
    let color = theme::accent();
    painter.vline(x, (rect.top() + 9.0)..=rect.bottom(), eframe::egui::Stroke::new(1.0_f32, color));
    let top = rect.top() + 9.0;
    painter.add(eframe::egui::Shape::convex_polygon(vec![Pos2::new(x, top), Pos2::new(x + 7.0, top + 3.5), Pos2::new(x, top + 7.0)], color, eframe::egui::Stroke::NONE));
}

pub fn format_time(seconds: f64) -> String {
    let total_ms = (seconds * 1000.0).max(0.0) as u64;
    let m = total_ms / 60_000;
    let s = (total_ms / 1000) % 60;
    let ms = total_ms % 1000;
    format!("{m}:{s:02}.{ms:03}")
}

pub fn format_length(beats: f64, beats_per_bar: u32) -> String {
    let bpb = beats_per_bar as f64;
    let bars = (beats / bpb).floor();
    let rest = beats - bars * bpb;
    format!("{}.{:.2}", bars as i64, rest)
}

pub fn wheel(
    ui: &eframe::egui::Ui,
    rect: Rect,
    axis: &mut TimeAxis,
    vertical: &mut f32,
) -> bool {
    let hovered = ui.rect_contains_pointer(rect);
    if !hovered {
        return false;
    }
    let (scroll, zoom, pointer) = ui.input(|i| {
        (
            i.smooth_scroll_delta,
            i.zoom_delta(),
            i.pointer.hover_pos(),
        )
    });
    if zoom != 1.0
        && let Some(p) = pointer
    {
        axis.zoom_at(p.x, zoom);
    }
    if scroll.x != 0.0 {
        axis.pan(scroll.x);
    }
    if scroll.y != 0.0 {
        *vertical -= scroll.y;
    }
    zoom != 1.0 || scroll != eframe::egui::Vec2::ZERO
}

/// A click with the time tool puts the playhead there and remembers it as where playing starts;
/// clicks with the other tools leave both be.
pub fn click_locate(ui: &eframe::egui::Ui, response: &eframe::egui::Response, axis: &TimeAxis, session: &mut crate::session::Session) {
    if let Some(beat) = click_beat(ui, response, axis, session) {
        session.transport.locate(beat.max(0.0));
    }
}

/// The bar, in beats, a loop turned on now is fitted to (see `Clip::natural_loop`): none while nothing
/// snaps to the grid, when it is as long as what it is of.
pub fn loop_steps(ui: &eframe::egui::Ui, session: &crate::session::Session, project: &crate::model::Project) -> Option<f64> {
    let free = session.grid == crate::session::Grid::Off || crate::keymap::active(ui, crate::keymap::Action::SnapBypass);
    (!free).then(|| project.bar())
}

/// The beat a click with the Time tool puts the playhead at, on the grid.
pub fn click_beat(ui: &eframe::egui::Ui, response: &eframe::egui::Response, axis: &TimeAxis, session: &crate::session::Session) -> Option<f64> {
    if session.tool != crate::session::Tool::Time || !response.clicked() {
        return None;
    }
    let pos = response.interact_pointer_pos()?;
    let bypass = crate::keymap::active(ui, crate::keymap::Action::SnapBypass);
    Some(session.grid.snap(axis.px_per_beat).apply(axis.beat(pos.x), bypass))
}

pub fn alt_zoom(ui: &eframe::egui::Ui, area: Rect, top: f32, scroll_y: &mut f32, size: &mut f32, min: f32, max: f32) -> bool {
    let alt = crate::keymap::active(ui, crate::keymap::Action::VerticalZoom);
    let (dy, pos) = ui.input(|i| (i.smooth_scroll_delta.y + i.smooth_scroll_delta.x, i.pointer.hover_pos()));
    match pos {
        Some(p) if alt && dy != 0.0 && area.contains(p) => {
            let before = *size;
            *size = (*size * (dy * 0.004).exp()).clamp(min, max);
            let anchor = p.y - top + *scroll_y;
            *scroll_y = anchor * *size / before - (p.y - top);
            true
        }
        _ => false,
    }
}

pub fn middle_pan(ui: &eframe::egui::Ui, area: Rect, axis: &mut TimeAxis, scroll_y: &mut f32, panning: &mut bool) {
    let (pressed, down, delta, pos) = ui.input(|i| {
        (i.pointer.button_pressed(eframe::egui::PointerButton::Middle), i.pointer.middle_down(), i.pointer.delta(), i.pointer.hover_pos())
    });
    if pressed && pos.is_some_and(|p| area.contains(p)) && crate::keymap::active(ui, crate::keymap::Action::Pan) {
        *panning = true;
    }
    if !down {
        *panning = false;
    }
    if *panning {
        axis.pan(delta.x);
        *scroll_y -= delta.y;
        ui.ctx().set_cursor_icon(eframe::egui::CursorIcon::Grabbing);
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum LoopGrab {
    Start,
    End,
    Body(f64, f64, f64),
    New(f64),
}

pub fn loop_bar(
    ui: &mut eframe::egui::Ui,
    ruler: Rect,
    axis: &TimeAxis,
    region: &mut Option<(f64, f64)>,
    snap: crate::session::Snap,
    id: eframe::egui::Id,
) -> bool {
    use eframe::egui::{CursorIcon, Sense, StrokeKind};
    let bypass = crate::keymap::active(ui, crate::keymap::Action::SnapBypass);
    let response = ui.interact(ruler, id, Sense::click_and_drag());
    crate::ui::widgets::name_area(&response, "Loop of the clip");
    let on_grid = |beat: f64| axis.on_grid(beat, snap, bypass);
    let before = *region;
    let edge_at = |x: f32, r: Option<(f64, f64)>| -> Option<LoopGrab> {
        let (a, b) = r?;
        let (xa, xb) = (axis.x(a), axis.x(b));
        if (x - xa).abs() <= 5.0 {
            Some(LoopGrab::Start)
        } else if (x - xb).abs() <= 5.0 {
            Some(LoopGrab::End)
        } else if x > xa && x < xb {
            Some(LoopGrab::Body(axis.beat(x), a, b))
        } else {
            None
        }
    };
    let key = id.with("grab");
    if response.drag_started_by(eframe::egui::PointerButton::Primary)
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
    {
        let grab = edge_at(origin.x, *region).unwrap_or(LoopGrab::New(on_grid(axis.beat(origin.x))));
        ui.data_mut(|d| d.insert_temp(key, grab));
    }
    let grab: Option<LoopGrab> = ui.data(|d| d.get_temp(key));
    if response.dragged()
        && let (Some(grab), Some(pos)) = (grab, response.interact_pointer_pos())
    {
        let beat = on_grid(axis.beat(pos.x));
        let min = snap.min_length();
        *region = match (grab, *region) {
            (LoopGrab::Start, Some((_, b))) => Some((beat.min(b - min), b)),
            (LoopGrab::End, Some((a, _))) => Some((a, beat.max(a + min))),
            (LoopGrab::Body(anchor, a, b), _) => {
                let shift = on_grid(a + axis.beat(pos.x) - anchor) - a;
                Some((a + shift, b + shift))
            }
            (LoopGrab::New(anchor), _) if (beat - anchor).abs() >= min => Some((anchor.min(beat), anchor.max(beat))),
            (_, r) => r,
        };
    }
    if response.drag_stopped() {
        ui.data_mut(|d| d.remove::<LoopGrab>(key));
    }
    if response.double_clicked() {
        *region = None;
    }
    let active = grab.or_else(|| response.hover_pos().and_then(|p| edge_at(p.x, *region)));
    match active {
        Some(LoopGrab::Start) => crate::ui::cursor::trim(ui.ctx(), false, crate::ui::cursor::Grip::Loop),
        Some(LoopGrab::End) => crate::ui::cursor::trim(ui.ctx(), true, crate::ui::cursor::Grip::Loop),
        Some(LoopGrab::Body(..)) if response.dragged() => ui.ctx().set_cursor_icon(CursorIcon::Grabbing),
        Some(LoopGrab::Body(..)) => ui.ctx().set_cursor_icon(CursorIcon::Grab),
        _ => {}
    }
    if let Some((a, b)) = *region {
        let painter = ui.painter_at(ruler);
        let band = Rect::from_x_y_ranges(axis.x(a)..=axis.x(b), ruler.bottom() - 7.0..=ruler.bottom() - 1.0);
        painter.rect_filled(band, 0.0, theme::clip_loop().gamma_multiply(0.75));
        for (x, dir) in [(band.left(), 1.0), (band.right(), -1.0)] {
            painter.line_segment([pos2(x, ruler.top() + 3.0), pos2(x, ruler.bottom())], Stroke::new(1.5_f32, theme::clip_loop()));
            painter.line_segment([pos2(x, ruler.top() + 3.0), pos2(x + 4.0 * dir, ruler.top() + 3.0)], Stroke::new(1.5_f32, theme::clip_loop()));
        }
        painter.rect_stroke(band, 0.0, Stroke::new(1.0_f32, theme::clip_loop()), StrokeKind::Inside);
    }
    response.on_hover_text("Clip loop · drag to draw · drag ends or middle to adjust · double-click to remove");
    *region != before
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Bars, Groove, Swing};

    #[test]
    fn a_sight_goes_closer_at_the_pointer_and_stays_within_its_ends() {
        let rect = Rect::from_min_max(pos2(100.0, 0.0), pos2(900.0, 100.0));
        let (length, least) = (16.0, 0.01);
        let mut sight = Sight::default();
        let at = |sight: &mut Sight, x: f32| sight.go(rect, length, least, |_| ()).beat(x);
        let under = at(&mut sight, 700.0);
        for factor in [1.3, 2.0, 7.0] {
            sight.go(rect, length, least, |axis| axis.zoom_at(700.0, factor));
            assert!((at(&mut sight, 700.0) - under).abs() < 1e-4, "what is under the pointer stays there");
        }
        assert!((sight.closer() - 18.2).abs() < 1e-3);
        let size = sight.to - sight.from;
        sight.go(rect, length, least, |axis| axis.pan(-80.0));
        assert!((at(&mut sight, 700.0) - under - size * length * 0.1).abs() < 1e-4);
        for (dx, end) in [(1e7, 0.0), (-1e7, 1.0)] {
            sight.go(rect, length, least, |axis| axis.pan(dx));
            assert!(((if end == 0.0 { sight.from } else { sight.to }) - end).abs() < 1e-6 && (sight.to - sight.from - size).abs() < 1e-6, "{sight:?}");
        }
        sight.go(rect, length, least, |axis| axis.zoom_at(500.0, 1e9));
        assert!(((sight.to - sight.from) * length / least - 1.0).abs() < 1e-3, "{sight:?}");
        sight.go(rect, length, least, |axis| axis.zoom_at(500.0, 1e-9));
        assert!(sight.whole(), "{sight:?}");
    }

    #[test]
    fn a_view_following_the_playhead_moves_all_it_shows_by_the_same_whole_pixels() {
        let rect = Rect::from_min_max(pos2(210.0, 0.0), pos2(1163.0, 100.0));
        for (per_point, zoom) in [(1.0, 5.83), (2.0, 5.83), (2.0, 28.0), (1.5, 61.7)] {
            let mut axis = TimeAxis::new(zoom);
            axis.left = rect.left();
            axis.on_pixels(per_point);
            let marks = [200.0, 208.0, 212.25, 215.0 + 1.0 / 3.0, 231.6];
            let mut before: Option<(Vec<f32>, f32)> = None;
            // A few seconds of playing, a frame at a time.
            for frame in 0..400 {
                let playhead = 200.0 + frame as f64 * 0.0389;
                axis.follow(rect, playhead);
                let lines: Vec<f32> = marks.iter().map(|b| axis.line(*b) * per_point).collect();
                let at = axis.line(playhead);
                if let Some((was, playhead_was)) = before {
                    let moved: Vec<f32> = lines.iter().zip(&was).map(|(a, b)| a - b).collect();
                    assert!(moved.iter().all(|m| (m - moved[0]).abs() < 1e-2 && (m - m.round()).abs() < 1e-2), "{per_point} {zoom}: {moved:?}");
                    assert!((at - playhead_was).abs() < 1e-2, "the playhead stays: {at} after {playhead_was}");
                }
                before = Some((lines, at));
            }
        }
    }

    #[test]
    fn a_slow_scroll_by_less_than_a_pixel_at_a_time_gets_there() {
        let mut axis = TimeAxis::new(30.0);
        axis.on_pixels(2.0);
        (0..100).for_each(|_| axis.pan(-0.2));
        assert!((axis.scroll * 30.0 - 20.0).abs() <= 0.25 + 1e-6, "{}", axis.scroll * 30.0);
    }

    #[test]
    fn a_clips_loop_snaps_to_the_grid_it_is_seen_on() {
        // A clip at beat 80 playing from 68.96 of its content, as one trimmed off the grid does.
        let content = TimeAxis::new(200.0).shifted(80.0 - 68.96);
        let snap = crate::session::Snap::Grid(0.25);
        assert!((content.on_grid(69.0, snap, false) - 68.96).abs() < 1e-9, "beat 80 of the song, where the line is");
        assert_eq!(content.on_grid(69.0, snap, true), 69.0);
    }

    #[test]
    fn a_patterns_steps_are_heard_through_the_swing_and_clicked_where_heard() {
        // Full swing on sixteenths, from beat 1 of the song: each second sixteenth a third of one late.
        let song = SongTime { bars: Bars::new(&[]), swing: Swing::only(Groove { origin: 1.0, unit: 0.25, amount: 1.0 }) };
        // Sixteen sixteenths across 400 points: 25 a step, straight.
        let steps = Steps::new(&song, 2.0, 0.0, 400.0, 16, 0.25, Default::default());
        assert_eq!(steps.x(0), 0.0, "from its first step");
        assert!((steps.x(1) - 25.0 * 4.0 / 3.0).abs() < 1e-3, "the second step comes late: {}", steps.x(1));
        assert!((steps.x(2) - 50.0).abs() < 1e-3, "the third on time: {}", steps.x(2));
        assert!((steps.x(16) - 400.0).abs() < 1e-3, "the last ends at the end");
        assert_eq!(steps.at(30.0), 0, "the first step reaches past where it would end straight");
        assert_eq!(steps.at(35.0), 1);
        assert_eq!(steps.after(0.25 * 4.0 / 3.0 + 1e-6), 1, "playing, the second step starts when it is heard");
        assert_eq!(steps.after(4.0 + 1e-6), 0, "and round again");
    }
}
