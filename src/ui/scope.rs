//! The Scope panel: what the project's Scope devices hear, over a window of the song's time that
//! repeats with it: each device's sound in its track's colour, all of them added up, or both.

use std::collections::HashSet;

use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, Stroke, Ui, pos2, vec2};

use super::theme;
use super::widgets;
use crate::audio::scope::{BUCKETS, SUM, Traces};
use crate::model::{Project, Uid};
use crate::session::Session;

/// The windows offered: a length in beats, or in bars.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Length {
    Beats(f64),
    Bars(u32),
}

pub const LENGTHS: [(&str, Length); 7] = [
    ("1/16", Length::Beats(0.25)),
    ("1/8", Length::Beats(0.5)),
    ("1/4", Length::Beats(1.0)),
    ("1/2", Length::Beats(2.0)),
    ("1 bar", Length::Bars(1)),
    ("2 bars", Length::Bars(2)),
    ("4 bars", Length::Bars(4)),
];

/// What it draws: the devices' sound added up, each on its own, or both.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Show {
    Sum,
    Layers,
    #[default]
    Both,
}

impl Show {
    pub const ALL: [Show; 3] = [Show::Sum, Show::Layers, Show::Both];

    pub fn label(self) -> &'static str {
        match self {
            Show::Sum => "Sum",
            Show::Layers => "Layers",
            Show::Both => "Both",
        }
    }
}

pub const ZOOMS: [f32; 4] = [1.0, 2.0, 4.0, 8.0];

pub struct ScopePanel {
    /// Which of `LENGTHS` the window is.
    pub length: usize,
    pub show: Show,
    /// Which of `ZOOMS` the level is drawn at.
    pub zoom: usize,
    /// The Scope devices left out of the layers.
    pub hidden: HashSet<Uid>,
    pub traces: Traces,
    /// Whether the panel showed in the last frame: only then does the renderer send it anything.
    pub shown: bool,
}

impl Default for ScopePanel {
    fn default() -> Self {
        Self { length: 4, show: Show::Both, zoom: 0, hidden: HashSet::new(), traces: Traces::default(), shown: false }
    }
}

impl ScopePanel {
    /// The window in beats, with bars of `beats_per_bar`.
    pub fn beats(&self, beats_per_bar: u32) -> f64 {
        match LENGTHS[self.length.min(LENGTHS.len() - 1)].1 {
            Length::Beats(b) => b,
            Length::Bars(n) => (n * beats_per_bar) as f64,
        }
    }
}

/// The project's Scope devices, in track order: their id, track and the track's colour.
pub fn devices(project: &Project) -> Vec<(Uid, String, Color32)> {
    project
        .tracks
        .iter()
        .chain(std::iter::once(&project.master))
        .flat_map(|t| t.devices.iter().filter(|d| d.name == "Scope" && d.plugin.is_none()).map(move |d| (d.id, t.name.clone(), t.color)))
        .collect()
}

pub fn show(ui: &mut Ui, project: &Project, session: &mut Session) {
    let panel = &mut session.scope_panel;
    panel.shown = true;
    let window = panel.beats(project.beats_per_bar);
    panel.traces.set_window(window);
    ui.spacing_mut().item_spacing.y = -1.0;
    widgets::heading_row(ui, "Scope", |ui| {
        for (i, (name, _)) in LENGTHS.iter().enumerate() {
            if widgets::segment(ui, panel.length == i, *name).on_hover_text("How much of the song the window spans").clicked() {
                panel.length = i;
            }
        }
    });
    widgets::form(ui, |form| {
        form.line(|ui| {
            for show in Show::ALL {
                let tip = match show {
                    Show::Sum => "Every Scope device's sound added up",
                    Show::Layers => "Each Scope device's sound on its own, in its track's colour",
                    Show::Both => "Each on its own, and their sum's edges over them",
                };
                if widgets::segment(ui, panel.show == show, show.label()).on_hover_text(tip).clicked() {
                    panel.show = show;
                }
            }
            ui.add_space(12.0);
            for (i, zoom) in ZOOMS.iter().enumerate() {
                if widgets::segment(ui, panel.zoom == i, format!("{zoom}×")).on_hover_text("How large the level is drawn").clicked() {
                    panel.zoom = i;
                }
            }
        });
    });
    let devices = devices(project);
    if devices.is_empty() {
        let rest = ui.available_rect_before_wrap();
        ui.painter().text(rest.center(), Align2::CENTER_CENTER, "Add a Scope device to a chain to see its sound here", FontId::proportional(12.0), theme::text_dim());
        return;
    }
    // A chip for each device, in its track's colour: a click shows or hides it, Alt-click shows it alone.
    widgets::form(ui, |form| {
        form.line(|ui| {
            for (id, track, color) in &devices {
                let on = !panel.hidden.contains(id);
                let response = widgets::segment_in(ui, on, egui::RichText::new(track).color(if on { *color } else { theme::text_dim() }), *color)
                    .on_hover_text("Click to show or hide it, Alt-click to show it alone");
                if response.clicked() {
                    if ui.input(|i| i.modifiers.alt) {
                        panel.hidden = devices.iter().map(|d| d.0).filter(|d| d != id).collect();
                    } else if !panel.hidden.remove(id) {
                        panel.hidden.insert(*id);
                    }
                }
            }
        });
    });
    let rect = ui.available_rect_before_wrap();
    ui.allocate_rect(rect, Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::bg());
    // A line on every beat (or every 1/16 in a window shorter than one), stronger on the bars.
    let step = if window >= 1.0 { 1.0 } else { 0.25 };
    let lines = (window / step).round() as usize;
    for k in 0..lines {
        let x = rect.left() + k as f32 / lines as f32 * rect.width();
        let bar = (k as f64 * step) % project.beats_per_bar as f64 == 0.0;
        painter.vline(x.round() + 0.5, rect.y_range(), Stroke::new(1.0_f32, if bar { theme::grid_bar() } else { theme::grid_beat() }));
    }
    let (mid, half) = (rect.center().y, rect.height() / 2.0 - 4.0);
    painter.hline(rect.x_range(), mid.round() + 0.5, Stroke::new(1.0_f32, theme::grid_beat()));
    let zoom = ZOOMS[panel.zoom.min(ZOOMS.len() - 1)];
    let y = |v: f32| mid - (v * zoom).clamp(-1.0, 1.0) * half;
    let width = rect.width() / BUCKETS as f32;
    let x = |b: usize| rect.left() + b as f32 * width;
    let band = |line: &[[f32; 2]], color: Color32| {
        for (b, [lo, hi]) in line.iter().enumerate() {
            let (top, bottom) = (y(*hi), y(*lo));
            painter.rect_filled(Rect::from_min_max(pos2(x(b), top), pos2(x(b) + width.max(1.0), bottom.max(top + 1.0))), 0.0, color);
        }
    };
    if matches!(panel.show, Show::Layers | Show::Both) {
        let alpha = if panel.show == Show::Both { 0.45 } else { 0.7 };
        for (id, _, color) in devices.iter().filter(|d| !panel.hidden.contains(&d.0)) {
            if let Some(line) = panel.traces.lines.get(id) {
                band(line, color.gamma_multiply(alpha));
            }
        }
    }
    if let Some(line) = panel.traces.lines.get(&SUM) {
        match panel.show {
            Show::Sum => band(line, theme::text().gamma_multiply(0.8)),
            // Over the layers, the sum's edges.
            Show::Both => {
                for edge in [0, 1] {
                    let points: Vec<egui::Pos2> = line.iter().enumerate().map(|(b, v)| pos2(x(b) + width / 2.0, y(v[edge]))).collect();
                    painter.add(egui::Shape::line(points, Stroke::new(1.25_f32, theme::text())));
                }
            }
            Show::Layers => {}
        }
    }
    if let Some(head) = panel.traces.head {
        painter.vline(x(head as usize), rect.y_range(), Stroke::new(1.0_f32, theme::playhead().gamma_multiply(0.5)));
    }
    painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, LENGTHS[panel.length.min(LENGTHS.len() - 1)].0, FontId::monospace(10.0), theme::text_dim());
    ui.ctx().request_repaint();
}
