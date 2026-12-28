//! The picture of echoes after what they are of, over time, for the devices that make them: the
//! Delay and the Pitch Shifter, of the sound, and the Note Echo, of its notes.

use std::ops::Range;

use eframe::egui::{self, Align2, Color32, FontId, Rect, Response, Sense, Stroke, pos2, vec2};

use super::fx_editor::set;
use super::synth_editor::value;
use super::theme;
use super::widgets::{Handle, Table, handles};
use crate::model::delay;
use crate::model::division::Timing;
use crate::model::{ParamTarget, Track, Uid};
use crate::session::Session;

/// How tall it is where it has the width to itself.
pub(super) const HEIGHT: f32 = 120.0;
/// From the graph's sides to the first and last moment, and from its bottom and top to nothing and
/// all of a level.
const SIDE: f32 = 12.0;
const BOTTOM: f32 = 16.0;
const LEVELS: f32 = 28.0;
/// Which echo the feedback's ring would be: between the second and the third, clear of their tops, where
/// it moves about as much as the feedback does.
const RING: f32 = 2.5;

/// The graph they are drawn on.
pub(super) struct Graph {
    pub painter: egui::Painter,
    pub response: Response,
    pub rect: Rect,
    /// How many milliseconds it shows.
    pub span: f32,
}

impl Graph {
    /// A graph `span` milliseconds wide, unless one of its handles is dragged: then it holds still, as
    /// it goes by the time that is being changed.
    pub fn new(table: &mut Table<'_>, device: Uid, height: f32, span: f32) -> Self {
        let (painter, response) = table.graph("Echoes", height, Sense::click_and_drag());
        let key = egui::Id::new(("echoes_span", device));
        let span = if response.dragged() { table.ui().data(|d| d.get_temp::<f32>(key)).unwrap_or(span) } else { span };
        table.ui().data_mut(|d| d.insert_temp(key, span));
        let graph = Self { painter, rect: response.rect, response, span };
        graph.times(&graph.painter, graph.rect);
        graph
    }

    /// Lines at round times down `rect`, in another graph under it too, named at its bottom.
    pub fn times(&self, painter: &egui::Painter, rect: Rect) {
        let mut labelled = f32::NEG_INFINITY;
        for ms in [5.0, 10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0, 32000.0].into_iter().filter(|ms| *ms < self.span && *ms > self.span / 60.0) {
            let x = self.x(ms);
            painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom() - 12.0)], Stroke::new(1.0_f32, theme::grid_sub()));
            // Only where there is room beside the last label.
            if x - labelled > 44.0 {
                let text = if ms >= 1000.0 { format!("{}s", ms / 1000.0) } else { format!("{ms}ms") };
                painter.text(pos2(x + 3.0, rect.bottom() - 2.0), Align2::LEFT_BOTTOM, text, FontId::proportional(9.0), theme::text_dim().gamma_multiply(0.7));
                labelled = x;
            }
        }
    }

    pub fn x(&self, ms: f32) -> f32 {
        self.rect.left() + SIDE + ms / self.span * (self.rect.width() - 2.0 * SIDE)
    }

    pub fn ms(&self, x: f32) -> f32 {
        (x - self.rect.left() - SIDE) / (self.rect.width() - 2.0 * SIDE) * self.span
    }

    pub fn y(&self, level: f32) -> f32 {
        self.rect.bottom() - BOTTOM - level.clamp(0.0, 1.0) * (self.rect.height() - LEVELS)
    }

    pub fn level(&self, y: f32) -> f32 {
        (self.rect.bottom() - BOTTOM - y) / (self.rect.height() - LEVELS)
    }

    /// One as loud as `level` at `ms`.
    pub fn stem(&self, ms: f32, level: f32, color: Color32) {
        let x = self.x(ms);
        self.painter.line_segment([pos2(x, self.y(0.0)), pos2(x, self.y(level))], Stroke::new(4.0_f32, color));
    }

    /// The same going on for `long`, with its name, if it has one, under its top or, where that is too
    /// low, over it.
    pub fn held(&self, ms: f32, long: f32, level: f32, name: Option<String>, color: Color32) {
        self.stem(ms, level, color);
        let y = self.y(level);
        self.painter.line_segment([pos2(self.x(ms), y), pos2(self.x(ms + long), y)], Stroke::new(1.5_f32, color));
        if let Some(name) = name {
            let (off, align) = if y + 14.0 < self.y(0.0) { (3.0, Align2::LEFT_TOP) } else { (-2.0, Align2::LEFT_BOTTOM) };
            self.painter.text(pos2(self.x(ms) + 7.0, y + off), align, name, FontId::proportional(9.0), theme::text_dim());
        }
    }

    /// The handle the first echo, at `ms`, is dragged by for the time: at its foot, a little under where
    /// its top is when it is silent.
    pub fn foot(&self, time: usize, ms: f32) -> Handle<'static, usize> {
        Handle::new(time, "Time", pos2(self.x(ms), self.y(0.0) + 7.0), theme::text())
    }

    /// What they are, in the corner.
    pub fn caption(&self, text: String) {
        self.painter.text(self.rect.right_top() + vec2(-8.0, 6.0), Align2::RIGHT_TOP, text, FontId::monospace(10.0), theme::text_dim());
    }
}

/// Echoes of a sound as `echoes` draws them: the parameters that set them, and where they are now, in
/// ms and as shares of full.
#[derive(Clone)]
pub(super) struct Echoes<'a> {
    /// What dragging one is called in the history.
    pub label: &'a str,
    pub timing: Timing,
    pub feedback: usize,
    /// How late the first is, and each after the last.
    pub first: f32,
    pub every: f32,
    pub level: f32,
    pub mix: f32,
    /// The parameters of the first ones' own levels (see `model::delay::heard`), where they have any.
    pub own: Range<usize>,
}

/// What the picture of such echoes is dragged for.
pub(super) const TIME_TOLD: &str = "Drag the foot of the first echo for the time, and the ring on the line the echoes fall along for the feedback.";

/// How high one as loud as `level` stands, all of the sound half way up: quiet ones can be told apart
/// and there is room for those louder than it.
fn tall(level: f32) -> f32 {
    (level.max(0.0) / delay::LOUDEST as f32).sqrt()
}

/// How loud one as high as `tall` is.
fn loud(tall: f32) -> f32 {
    tall.clamp(0.0, 1.0).powi(2) * delay::LOUDEST as f32
}

/// The dry sound and its echoes over time, each as tall as it is loud, in the colour and with the name
/// `mark` gives the `k`th. The first is dragged by its foot for the time, those with a level of their own
/// by their tops for that, and the line they fall along as the feedback has them for the feedback, by a
/// ring between two of them.
#[allow(clippy::too_many_arguments)]
pub(super) fn echoes(table: &mut Table<'_>, track: &mut Track, device: Uid, session: &mut Session, tempo: f64, height: f32, shape: &Echoes<'_>, mark: impl Fn(usize) -> (Color32, Option<String>)) {
    let Echoes { label, timing, feedback, first, every, level: again, mix, own } = shape.clone();
    let playhead = session.transport.playhead;
    let again = again.min(delay::MOST_FEEDBACK as f32);
    // All that have a level show, or else as many as there are in a while.
    let span = if own.is_empty() { (every * 8.0).clamp(500.0, 8000.0) } else { (first + every * (own.len() - 1) as f32).max(50.0) };
    let graph = Graph::new(table, device, height, span.max((first + every * RING) * 1.1));
    let at = |k: f32| first + every * (k - 1.0);
    let given = |k: f32| mix * again.powf(k - 1.0);
    let y = |level: f32| graph.y(tall(level));
    graph.painter.hline(graph.rect.x_range(), y(1.0), Stroke::new(1.0_f32, theme::grid_sub()));
    graph.stem(0.0, tall(1.0 - mix), theme::text_dim());
    let last = ((graph.ms(graph.rect.right()) - first) / every.max(0.1)).clamp(0.0, 63.0) as usize + 1;
    let falls = (0..(last * 8).min(256)).map(|i| 1.0 + i as f32 / 8.0).map(|k| pos2(graph.x(at(k)), y(given(k)))).collect();
    graph.painter.add(egui::Shape::line(falls, Stroke::new(1.0_f32, theme::accent().gamma_multiply(0.5))));
    let mut tops = Vec::new();
    let mut named = f32::NEG_INFINITY;
    for k in 1..=last {
        let param = own.clone().nth(k - 1);
        let level = match param {
            Some(param) if mix > 0.0 => mix * delay::heard(value(track, device, param, playhead) as f64 / 100.0, (given(k as f32) / mix) as f64) as f32,
            _ => given(k as f32),
        };
        let x = graph.x(at(k as f32));
        let (shade, name) = mark(k);
        if level > 0.005 {
            graph.stem(at(k as f32), tall(level), shade.gamma_multiply(0.4 + 0.6 * (tall(level) / tall(mix).max(1e-3)).min(1.0)));
        }
        if let Some(name) = name.filter(|name| level > 0.005 && x - named > 6.0 * name.chars().count() as f32) {
            // Clear of the handle on it.
            let above = if param.is_some() { 9.0 } else { 3.0 };
            graph.painter.text(pos2(x, y(level) - above), Align2::CENTER_BOTTOM, name, FontId::proportional(9.0), shade);
            named = x;
        }
        tops.extend(param.map(|param| (param, format!("Echo {k}"), pos2(x, y(level)), shade)));
    }
    let mut on = Vec::new();
    // With none mixed in there is nothing to set but the time.
    if mix > 0.0 {
        on.extend(tops.iter().map(|(param, name, at, shade)| Handle::new(*param, name, *at, *shade)));
        on.push(Handle::new(feedback, "Feedback", pos2(graph.x(at(RING)), y(given(RING))), theme::accent()).bends());
    }
    on.push(graph.foot(timing.time, first));
    let held = handles(&graph.painter, &graph.response, &on);
    if let Some(on) = held.on.filter(|_| graph.response.double_clicked()) {
        reset(track, device, timing, on.sets);
        session.action_label = Some(label.into());
    } else if let Some((index, pos)) = held.dragged() {
        let height = loud(graph.level(pos.y)) / mix;
        if index == timing.time {
            set_time(track, device, timing, value(track, device, timing.sync, playhead) >= 0.5, graph.ms(pos.x), tempo);
        } else if own.contains(&index) {
            let given = again.powi((index - own.start) as i32);
            set(track, device, index, delay::level_for(height as f64, given as f64) as f32 * 100.0);
        } else {
            set(track, device, index, height.powf(1.0 / (RING - 1.0)).min(1.0) * 100.0);
        }
        session.action_label = Some(label.into());
    }
    graph.caption(format!("{} · {:.0}% feedback", time_text(track, device, timing, playhead, first), shape.level * 100.0));
}

/// Has what a double-clicked handle sets as it is to start with: the time as a note value too.
pub(super) fn reset(track: &mut Track, device: Uid, timing: Timing, sets: usize) {
    let all = if sets == timing.time { vec![timing.time, timing.division, timing.feel] } else { vec![sets] };
    for param in all {
        if let Some(p) = track.param_mut(ParamTarget::Device { device, param }) {
            p.value = p.default;
        }
    }
}

/// Sets the time of a device's echoes to `ms`, or with Sync on to the note value nearest to it,
/// straight, dotted or a triplet.
pub(super) fn set_time(track: &mut Track, device: Uid, timing: Timing, synced: bool, ms: f32, tempo: f64) {
    if !synced {
        // Held to its own range.
        set(track, device, timing.time, ms);
        return;
    }
    let beats = crate::model::seconds_to_beats(ms.max(1.0) as f64 / 1000.0, tempo);
    let nearest = crate::model::division::notes(1, 32)
        .iter()
        .enumerate()
        .flat_map(|(i, v)| crate::model::division::Feel::ALL.iter().enumerate().map(move |(f, feel)| (i, f, v.beats * feel.factor())))
        .min_by(|a, b| (a.2 / beats).ln().abs().total_cmp(&(b.2 / beats).ln().abs()));
    if let Some((i, f, _)) = nearest {
        set(track, device, timing.division, i as f32);
        set(track, device, timing.feel, f as f32);
    }
}

/// The time of a device's echoes, `ms`, in words: with Sync on its note value too.
pub(super) fn time_text(track: &Track, device: Uid, timing: Timing, playhead: f64, ms: f32) -> String {
    let label = |i: usize| track.param(ParamTarget::Device { device, param: i }).map_or(String::new(), |p| p.labels.get(value(track, device, i, playhead).round().max(0.0) as usize).cloned().unwrap_or_default());
    if value(track, device, timing.sync, playhead) < 0.5 {
        return format!("{ms:.0} ms");
    }
    let feel = label(timing.feel);
    let feel = if feel == "Straight" { String::new() } else { format!(" {}", feel.to_lowercase()) };
    format!("{}{feel} · {ms:.0} ms", label(timing.division))
}

#[cfg(test)]
mod tests {
    use eframe::egui::{CentralPanel, Context, Event, Frame, Modifiers, PointerButton, Pos2, RawInput};

    use super::*;
    use crate::model::Device;
    use crate::ui::widgets;

    /// How wide the picture is, and echoes 250 ms apart: the eighth is at its right end.
    const WIDTH: f32 = 640.0;

    fn delay_with(edits: &[(usize, f32)]) -> Track {
        let mut track = Track::new(Uid(1), "Lead", Color32::WHITE);
        track.devices.push(Device::create("Delay", Uid(2)).unwrap());
        [(delay::SYNC, 0.0), (delay::TIME, 250.0), (delay::MIX, 25.0)].iter().chain(edits).for_each(|(param, to)| set(&mut track, Uid(2), *param, *to));
        track
    }

    fn at(track: &Track, param: usize) -> f32 {
        let p = &track.devices[0].params[param];
        p.denormalize(p.value)
    }

    /// Where the `k`th echo is across, and how high one as loud as `level` is.
    fn place(k: f32, level: f32) -> Pos2 {
        let x = SIDE + k / 8.0 * (WIDTH - 2.0 * SIDE);
        pos2(x, HEIGHT - BOTTOM - tall(level) * (HEIGHT - LEVELS))
    }

    /// The picture's pointer pressed at `from`, moved `to` and let go of there, `times` over.
    fn drag(track: &mut Track, from: Pos2, to: Pos2, times: usize) -> Option<String> {
        let (mut session, ctx) = (Session::default(), Context::default());
        theme::apply(&ctx);
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        // By way of a place far enough off to be a drag and no click.
        let way = (from != to).then(|| [to + vec2(0.0, 20.0), to].map(|at| vec![Event::PointerMoved(at)])).into_iter().flatten();
        let once: Vec<Vec<Event>> = std::iter::once(vec![button(from, true)]).chain(way).chain([vec![button(to, false)]]).collect();
        let steps = [vec![], vec![Event::PointerMoved(from)]].into_iter().chain((0..times).flat_map(|_| once.clone())).chain([vec![]]);
        for (i, events) in steps.enumerate() {
            let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(WIDTH, 400.0))), time: Some(i as f64 * 0.03), events, ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                    widgets::table(ui, |table| {
                        let time = at(track, delay::TIME);
                        let shape = Echoes { label: "Delay", timing: delay::TIMING, feedback: delay::FEEDBACK, first: time, every: time, level: at(track, delay::FEEDBACK) / 100.0, mix: at(track, delay::MIX) / 100.0, own: delay::ECHO..delay::ECHO + delay::ECHOES };
                        echoes(table, track, Uid(2), &mut session, 120.0, HEIGHT, &shape, |_| (Color32::WHITE, None));
                    })
                });
            });
        }
        session.action_label.map(|l| l.to_string())
    }

    #[test]
    fn an_echo_dragged_by_its_top_is_as_loud_as_it_is_left_and_the_others_stay() {
        for feedback in [0.0, 50.0] {
            for k in 1..=delay::ECHOES {
                let given = 0.25 * (feedback / 100.0f32).powi(k as i32 - 1);
                for to in [0.6, 0.0].into_iter().filter(|to| *to != given) {
                    let mut track = delay_with(&[(delay::FEEDBACK, feedback)]);
                    let was: Vec<f32> = track.devices[0].params.iter().map(|p| p.value).collect();
                    assert_eq!(drag(&mut track, place(k as f32, given), place(k as f32, to), 1).as_deref(), Some("Delay"));
                    let is = 0.25 * delay::heard(at(&track, delay::ECHO + k - 1) as f64 / 100.0, (given / 0.25) as f64) as f32;
                    assert!((is - to).abs() < 0.02, "echo {k}, feedback {feedback}: {is}, not {to}");
                    let moved: Vec<usize> = (0..was.len()).filter(|i| track.devices[0].params[*i].value != was[*i]).collect();
                    assert!(moved.iter().all(|i| *i == delay::ECHO + k - 1), "{moved:?}");
                }
            }
        }
    }

    #[test]
    fn the_foot_sets_the_time_the_ring_the_feedback_and_a_double_click_puts_back() {
        let foot = |k| place(k, 0.0) + vec2(0.0, 7.0);
        let mut track = delay_with(&[(delay::ECHO, 40.0), (delay::ECHO + 3, -30.0)]);
        drag(&mut track, foot(1.0), foot(2.0), 1);
        assert!((at(&track, delay::TIME) - 500.0).abs() < 2.0, "{}", at(&track, delay::TIME));
        assert!((at(&track, delay::ECHO) - 40.0).abs() < 1e-3, "its level is another handle");

        let on_line = |feedback: f32| place(RING, 0.25 * feedback.powf(RING - 1.0));
        let mut track = delay_with(&[(delay::FEEDBACK, 50.0)]);
        drag(&mut track, on_line(0.5), on_line(0.8), 1);
        assert!((at(&track, delay::FEEDBACK) - 80.0).abs() < 2.0, "{}", at(&track, delay::FEEDBACK));

        let mut track = delay_with(&[(delay::FEEDBACK, 50.0), (delay::ECHO, -100.0)]);
        drag(&mut track, place(1.0, 0.0), place(1.0, 0.0), 2);
        assert_eq!(at(&track, delay::ECHO), 0.0);
        assert!((at(&track, delay::TIME) - 250.0).abs() < 0.01, "with the time's handle right under it");
    }
}
