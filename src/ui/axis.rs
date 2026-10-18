use eframe::egui::{Align2, FontId, Painter, Pos2, Rect, Stroke, pos2};

use super::theme;

#[derive(Clone, Copy, Debug)]
pub struct TimeAxis {
    pub left: f32,
    pub scroll: f64,
    pub px_per_beat: f32,
}

impl TimeAxis {
    pub const MIN_ZOOM: f32 = 2.0;
    pub const MAX_ZOOM: f32 = 1200.0;

    pub fn new(px_per_beat: f32) -> Self {
        Self {
            left: 0.0,
            scroll: 0.0,
            px_per_beat,
        }
    }

    pub fn x(&self, beat: f64) -> f32 {
        self.left + ((beat - self.scroll) * self.px_per_beat as f64) as f32
    }

    pub fn beat(&self, x: f32) -> f64 {
        self.scroll + ((x - self.left) / self.px_per_beat) as f64
    }

    pub fn width(&self, beats: f64) -> f32 {
        (beats * self.px_per_beat as f64) as f32
    }

    pub fn pan(&mut self, dx: f32) {
        self.scroll = (self.scroll - (dx / self.px_per_beat) as f64).max(0.0);
    }

    pub fn zoom_at(&mut self, x: f32, factor: f32) {
        let anchor = self.beat(x);
        self.px_per_beat = (self.px_per_beat * factor).clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
        self.scroll = (anchor - ((x - self.left) / self.px_per_beat) as f64).max(0.0);
    }

    pub fn visible(&self, rect: Rect) -> (f64, f64) {
        (self.beat(rect.left()), self.beat(rect.right()))
    }

    pub fn follow(&mut self, rect: Rect, beat: f64) {
        let (start, end) = self.visible(rect);
        if beat < start || beat > end {
            self.scroll = (beat - (end - start) * 0.1).max(0.0);
        }
    }

    fn grid_step(&self, beats_per_bar: f64, min_px: f32) -> f64 {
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

pub fn draw_grid(painter: &Painter, rect: Rect, axis: &TimeAxis, beats_per_bar: u32) {
    let bpb = beats_per_bar as f64;
    let step = axis.grid_step(bpb, 10.0);
    let (start, end) = axis.visible(rect);
    let mut beat = (start / step).floor() * step;
    while beat <= end {
        let x = axis.x(beat).round() + 0.5;
        let color = if (beat / bpb).fract().abs() < 1e-9 {
            theme::GRID_BAR
        } else if beat.fract().abs() < 1e-9 {
            theme::GRID_BEAT
        } else {
            theme::GRID_SUB
        };
        painter.line_segment(
            [pos2(x, rect.top()), pos2(x, rect.bottom())],
            Stroke::new(1.0, color),
        );
        beat += step;
    }
}

pub fn draw_ruler(
    painter: &Painter,
    rect: Rect,
    axis: &TimeAxis,
    beats_per_bar: u32,
    loop_range: Option<(f64, f64)>,
    looping: bool,
) {
    painter.rect_filled(rect, 0.0, theme::HEADER);
    if let Some((a, b)) = loop_range {
        let r = Rect::from_x_y_ranges(axis.x(a)..=axis.x(b), rect.top()..=rect.top() + 8.0)
            .intersect(rect);
        let color = if looping {
            theme::ACCENT.gamma_multiply(0.8)
        } else {
            theme::LOOP
        };
        painter.rect_filled(r, 1.0, color);
    }
    let bpb = beats_per_bar as f64;
    let label_step = {
        let mut bars = 1.0;
        while axis.width(bars * bpb) < 48.0 {
            bars *= 2.0;
        }
        bars * bpb
    };
    let tick_step = axis.grid_step(bpb, 8.0);
    let (start, end) = axis.visible(rect);
    let mut beat = (start / tick_step).floor() * tick_step;
    while beat <= end {
        let x = axis.x(beat).round() + 0.5;
        let is_label = (beat / label_step).fract().abs() < 1e-9;
        let h = if is_label {
            rect.height()
        } else if (beat / bpb).fract().abs() < 1e-9 {
            rect.height() * 0.5
        } else {
            rect.height() * 0.25
        };
        painter.line_segment(
            [pos2(x, rect.bottom() - h), pos2(x, rect.bottom())],
            Stroke::new(1.0, theme::GRID_BAR),
        );
        if is_label {
            painter.text(
                pos2(x + 3.0, rect.bottom() - 2.0),
                Align2::LEFT_BOTTOM,
                format_bar(beat, beats_per_bar),
                FontId::proportional(11.0),
                theme::TEXT_DIM,
            );
        }
        beat += tick_step;
    }
    painter.line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        Stroke::new(1.0, theme::SEPARATOR),
    );
}

pub fn draw_playhead(painter: &Painter, rect: Rect, axis: &TimeAxis, beat: f64) {
    let x = axis.x(beat);
    if x >= rect.left() && x <= rect.right() {
        painter.line_segment(
            [pos2(x, rect.top()), pos2(x, rect.bottom())],
            Stroke::new(1.0, theme::PLAYHEAD),
        );
    }
}

pub fn draw_playhead_marker(painter: &Painter, rect: Rect, axis: &TimeAxis, beat: f64) {
    let x = axis.x(beat);
    if x >= rect.left() && x <= rect.right() {
        let b = rect.bottom();
        painter.add(eframe::egui::Shape::convex_polygon(
            vec![Pos2::new(x - 5.0, b - 8.0), Pos2::new(x + 5.0, b - 8.0), Pos2::new(x, b)],
            theme::PLAYHEAD,
            Stroke::NONE,
        ));
    }
}

pub fn format_bar(beat: f64, beats_per_bar: u32) -> String {
    format!("{}", (beat / beats_per_bar as f64).floor() as i64 + 1)
}

pub fn format_position(beat: f64, beats_per_bar: u32) -> String {
    let bpb = beats_per_bar as f64;
    let bar = (beat / bpb).floor();
    let in_bar = beat - bar * bpb;
    let b = in_bar.floor();
    let sixteenth = ((in_bar - b) * 4.0).floor();
    let ticks = (((in_bar - b) * 4.0 - sixteenth) * 100.0).floor();
    format!(
        "{:>3}.{}.{}.{:02}",
        bar as i64 + 1,
        b as i64 + 1,
        sixteenth as i64 + 1,
        ticks as i64
    )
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
