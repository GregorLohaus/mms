use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, pos2, vec2,
};

use super::axis::{self, TimeAxis};
use super::clip_editor::{Span, shade_outside, spans};
use super::{theme, widgets};
use crate::audio_data::{AudioBuffer, Band, BeatGrid};
use crate::keymap::{self, Action};
use crate::media_cache::{Flow, MediaCache};
use crate::model::{Clip, ClipContent, MediaRef, PictureMode, Project, StretchMode, Uid};
use crate::session::{Focus, Session, Snap, Tool};

pub const CONTROLS_W: f32 = 240.0;
const HEADER_H: f32 = 14.0;
const HANDLE_H: f32 = 14.0;
const HIT: f32 = 6.0;
const FADE_Y: f32 = 7.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum FadeHandle {
    ClipIn,
    ClipOut,
    CutIn(f64),
    CutOut(f64),
}

fn clip_span(clip: &Clip) -> (f64, f64) {
    let pieces = clip.pieces();
    let first = pieces.first().map_or(clip.offset, |p| p.content);
    let last = pieces.last().map_or(clip.offset + clip.length, |p| p.content + p.end - p.start);
    (first, last)
}

fn fade_handles(clip: &Clip) -> Vec<(FadeHandle, f64)> {
    let (fin, fout) = clip.fades();
    let (first, last) = clip_span(clip);
    let mut out = vec![(FadeHandle::ClipIn, first + fin), (FadeHandle::ClipOut, last - fout)];
    if let ClipContent::Audio(m) | ClipContent::Video(m) = &clip.content {
        for s in m.slices.iter() {
            out.push((FadeHandle::CutOut(s.at), s.at - s.fade_out));
            out.push((FadeHandle::CutIn(s.at), s.at + s.fade_in));
        }
    }
    out
}

fn within(s: &Span, content: f64) -> bool {
    content >= s.start - s.shift - 1e-9 && content <= s.end - s.shift + 1e-9
}

/// The handle drawn closest to `x`, if it is within reach.
fn nearest<T>(found: Vec<(f32, T)>, x: f32) -> Option<T> {
    found.into_iter().filter(|f| (f.0 - x).abs() <= HIT).min_by(|a, b| (a.0 - x).abs().total_cmp(&(b.0 - x).abs())).map(|f| f.1)
}

/// Every place a fade handle shows: clip fades only at the clip's own edges, cut fades in each repeat.
fn fade_points(clip: &Clip, spans: &[Span]) -> Vec<(FadeHandle, f64, f64)> {
    let (Some(first), Some(last)) = (spans.first(), spans.last()) else { return Vec::new() };
    let mut out = Vec::new();
    for (handle, c) in fade_handles(clip) {
        match handle {
            FadeHandle::ClipIn => out.push((handle, c, first.shift)),
            FadeHandle::ClipOut => out.push((handle, c, last.shift)),
            _ => out.extend(spans.iter().filter(|s| within(s, c)).map(|s| (handle, c, s.shift))),
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Groove {
    Beats,
    Hits,
}

enum Apply {
    Warp(Vec<f64>, Option<usize>, f64),
    Quantize(Arc<Vec<f64>>, f64),
    /// Stretches the whole file from this tempo to the song's, or stops stretching it.
    Stretch(Option<f64>),
    /// Takes the stretched file to be at this tempo, the clip growing or shrinking from its start.
    Tempo(f64),
}

type HitsKey = (PathBuf, Band, u32, u32);

/// Media analysis of the clip whose settings are open, shared by the panel and the lane's groove preview.
pub struct Analysis {
    clip: Uid,
    /// An animation clip, which has only its frames to time.
    animation: bool,
    video: bool,
    has_audio: bool,
    buffer: Option<Arc<AudioBuffer>>,
    error: Option<String>,
    flow: Option<Flow>,
    grid: Option<Option<Arc<BeatGrid>>>,
    transients: Option<Arc<Vec<f64>>>,
}

struct Item {
    id: Uid,
    start: f64,
    end: f64,
    color: Color32,
    name: String,
    spans: Vec<Span>,
}

pub struct AudioEditor {
    pub focus: Option<Uid>,
    pub move_from: Option<Uid>,
    preview: bool,
    strength: f32,
    groove: Groove,
    band: Band,
    sensitivity: f32,
    gap_ms: f32,
    tempo_factor: i32,
    downbeat_shift: i32,
    align_bars: bool,
    hits: Option<(HitsKey, Arc<Vec<f64>>)>,
    segment: Option<(Uid, f64)>,
    marker: Option<(Uid, u32, f64)>,
    cut_drag: Option<(Uid, f64, f64)>,
    fade_drag: Option<(Uid, FadeHandle, f64)>,
    moving: Option<(Uid, f64)>,
}

fn warp_beats(g: &BeatGrid, factor: i32, shift: i32, bpb: u32) -> (Vec<f64>, usize, f64) {
    let mut down = g.downbeat(bpb as usize);
    let (beats, bpm) = match factor {
        1 => {
            let mut out = Vec::with_capacity(g.beats.len() * 2);
            for w in g.beats.windows(2) {
                out.push(w[0]);
                out.push((w[0] + w[1]) * 0.5);
            }
            out.extend(g.beats.last());
            down *= 2;
            (out, g.bpm * 2.0)
        }
        -1 => {
            let phase = down % 2;
            down = (down - phase) / 2;
            (g.beats.iter().skip(phase).step_by(2).copied().collect(), g.bpm / 2.0)
        }
        _ => (g.beats.clone(), g.bpm),
    };
    let down = (down as i32 + shift).rem_euclid(bpb.max(1) as i32) as usize;
    (beats, down, bpm)
}

/// The settings panel for an animation clip: its loop, its warp and its fades.
fn animation_controls(ui: &mut Ui, rect: Rect, project: &mut Project, session: &mut Session, clip_id: Uid, closable: bool) -> bool {
    let mut label = None;
    let mut close = false;
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(8.0, 2.0))));
    egui::ScrollArea::vertical().id_salt(("animation_controls", clip_id)).auto_shrink([false, false]).show(&mut child, |ui| {
        let Some(clip) = project.clip_mut(clip_id) else { return };
        let (length, offset) = (clip.length, clip.offset);
        ui.horizontal(|ui| {
            widgets::section_label(ui, "Animation clip");
            if closable {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = widgets::close_button(ui).on_hover_text("Close the clip settings").clicked();
                });
            }
        });
        if closable {
            ui.add(egui::Label::new(RichText::new(&clip.name).color(theme::text()).strong()).truncate());
        }
        let ClipContent::Animation(drawing) = &mut clip.content else { return };
        let frames = drawing.frames.len();
        ui.label(RichText::new(format!("{frames} frame{}", if frames == 1 { "" } else { "s" })).size(11.0).color(theme::text_dim()));
        let mut looped = clip.loop_region.is_some();
        if ui.checkbox(&mut looped, "Loop clip").on_hover_text("Repeat the loop region shown in the ruler").changed() {
            clip.loop_region = looped.then_some((offset, offset + length));
            label = Some("Clip Loop");
        }
        ui.add_space(4.0);
        widgets::section_label(ui, "Warp");
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{} stretch markers", drawing.markers.len())).size(11.0).color(theme::text_dim()));
            if ui.add_enabled(!drawing.markers.is_empty(), egui::Button::new("Reset")).on_hover_text("Remove all warp markers: the frames come where they were drawn").clicked() {
                drawing.markers.clear();
                label = Some("Reset Warp");
            }
        });
        ui.label(RichText::new("Drag the frames to warp them: the ones between come sooner or later, tweens with them. Double-click adds a marker, right-click removes one.").size(10.5).color(theme::text_dim()));
        ui.add_space(4.0);
        widgets::section_label(ui, "Fades");
        ui.horizontal(|ui| {
            ui.label(RichText::new("Fade").color(theme::text_dim()));
            let (mut fin, mut fout) = (clip.fade_in, clip.fade_out);
            let a = ui.add(egui::DragValue::new(&mut fin).range(0.0..=length).speed(0.01).fixed_decimals(2).prefix("in "));
            let b = ui.add(egui::DragValue::new(&mut fout).range(0.0..=length).speed(0.01).fixed_decimals(2).prefix("out "));
            if a.changed() || b.changed() {
                clip.fade_in = fin;
                clip.fade_out = fout;
                label = Some("Fade");
            }
        });
    });
    if let Some(label) = label {
        session.action_label = Some(label.into());
    }
    close
}

/// A warped clip's markers in span `s`, `active` the one being dragged.
fn paint_markers(painter: &egui::Painter, handles: Rect, wave: Rect, clip: &Clip, s: &Span, local: &TimeAxis, active: Option<u32>) {
    for w in clip.content.warp_markers().unwrap_or_default().iter().filter(|w| within(s, w.beat)) {
        let x = local.x(w.beat);
        let active = active == Some(w.id);
        let c = if active { theme::select() } else { theme::mute() };
        painter.line_segment([pos2(x, handles.top()), pos2(x, wave.bottom())], Stroke::new(if active { 1.5_f32 } else { 1.0_f32 }, c.gamma_multiply(0.8)));
        painter.add(Shape::convex_polygon(vec![pos2(x - 5.0, handles.top() + 1.0), pos2(x + 5.0, handles.top() + 1.0), pos2(x, handles.bottom() - 1.0)], c, Stroke::NONE));
    }
}
/// A clip's fades over the lane and their handles, `hot` the one under the pointer or dragged.
#[allow(clippy::too_many_arguments)]
fn paint_fades(painter: &egui::Painter, wave: Rect, clip: &Clip, spans: &[Span], hot: Option<(Uid, FadeHandle, f64)>, ink: Color32, axis: &TimeAxis, fade_y: f32) {
    let (first, last) = clip_span(clip);
    let (Some(head), Some(tail)) = (spans.first(), spans.last()) else { return };
    super::slices::paint_fades(painter, wave, clip, &|b| axis.x(first + b - clip.start + head.shift), &|b| axis.x(last - (clip.end() - b) + tail.shift), ink);
    for (handle, c, shift) in fade_points(clip, spans) {
        let p = pos2(axis.x(c + shift), fade_y);
        let lit = hot.is_some_and(|h| h.0 == clip.id && h.1 == handle);
        let r = if lit { 5.0 } else { 3.5 };
        painter.circle_filled(p, r, if lit { theme::select() } else { ink });
        painter.circle_stroke(p, r, Stroke::new(1.0_f32, theme::bg()));
    }
}

impl Default for AudioEditor {
    fn default() -> Self {
        Self {
            focus: None,
            move_from: None,
            preview: true,
            strength: 1.0,
            groove: Groove::Beats,
            band: Band::Full,
            sensitivity: 0.5,
            gap_ms: 50.0,
            tempo_factor: 0,
            downbeat_shift: 0,
            align_bars: true,
            hits: None,
            segment: None,
            marker: None,
            cut_drag: None,
            fade_drag: None,
            moving: None,
        }
    }
}

impl AudioEditor {
    pub fn reset(&mut self) {
        self.segment = None;
        self.marker = None;
        self.cut_drag = None;
        self.fade_drag = None;
        self.moving = None;
        self.move_from = None;
    }

    pub fn analyse(&mut self, project: &Project, media: &mut MediaCache) -> Option<Analysis> {
        let id = self.focus?;
        let clip = project.clip(id)?;
        if let ClipContent::Animation(_) = clip.content {
            return Some(Analysis { clip: id, animation: true, video: false, has_audio: false, buffer: None, error: None, flow: None, grid: Some(None), transients: None });
        }
        let (ClipContent::Audio(m) | ClipContent::Video(m)) = &clip.content else { return None };
        let path = m.path.clone();
        let video = matches!(clip.content, ClipContent::Video(_));
        let flow = match (video && m.picture == PictureMode::Flow, path.as_deref()) {
            (true, Some(p)) => Some(media.flow(p)),
            _ => None,
        };
        let has_audio = path.as_deref().and_then(|p| media.info(p)).is_none_or(|i| i.has_audio);
        let buffer = if has_audio { path.as_deref().and_then(|p| media.audio(p)) } else { None };
        let curves = if has_audio { path.as_deref().and_then(|p| media.onset_curves(p)) } else { None };
        let transients = match (&path, &curves, &buffer) {
            (Some(p), Some(c), Some(b)) => {
                let key = (p.clone(), self.band, self.sensitivity.to_bits(), self.gap_ms.to_bits());
                match &self.hits {
                    Some((k, hits)) if *k == key => Some(hits.clone()),
                    _ => {
                        let hits = Arc::new(crate::audio_data::pick_onsets(c, b, self.band, self.sensitivity, self.gap_ms as f64 / 1000.0));
                        self.hits = Some((key, hits.clone()));
                        Some(hits)
                    }
                }
            }
            _ => None,
        };
        let grid = if has_audio { path.as_deref().and_then(|p| media.beat_grid(p)) } else { Some(None) };
        let error = path.as_deref().and_then(|p| media.audio_error(p));
        Some(Analysis { clip: id, animation: false, video, has_audio, buffer, error, flow, grid, transients })
    }

    /// A clip's selected slice, outlined, and the handles of its cuts above the lane.
    #[allow(clippy::too_many_arguments)]
    fn paint_slices(&self, painter: &egui::Painter, id: Uid, clip: &Clip, s: &Span, local: &TimeAxis, handles: Rect, wave: Rect, ink: Color32) {
        let slices = clip.content.slices();
        if let Some((_, at)) = self.segment.filter(|g| g.0 == id) {
            let (va, vb) = clip.visible_content();
            let (a, b) = slices.segment_around(at, va, vb);
            let r = Rect::from_x_y_ranges(local.x(a)..=local.x(b), wave.y_range());
            painter.rect_filled(r, 0.0, theme::select().gamma_multiply(0.08));
            painter.rect_stroke(r, 0.0, Stroke::new(1.0_f32, theme::select().gamma_multiply(0.7)), egui::StrokeKind::Inside);
        }
        for cut in slices.iter().filter(|c| within(s, c.at)) {
            let x = local.x(cut.at);
            let active = self.cut_drag.is_some_and(|(c, at, _)| c == id && (at - cut.at).abs() < 1e-6);
            let r = Rect::from_center_size(pos2(x, handles.center().y), vec2(5.0, handles.height() - 4.0));
            painter.rect_filled(r, 0.0, if active { theme::select() } else { ink });
        }
    }

    /// Reverses the clicked slice; false when there is none or the shortcut wasn't pressed.
    pub fn reverse_segment(&mut self, ui: &Ui, project: &mut Project, session: &mut Session) -> bool {
        let Some((id, at)) = self.segment else { return false };
        if session.focus != Focus::Editor || ui.ctx().wants_keyboard_input() || !ui.ctx().input_mut(|i| keymap::pressed(i, Action::Reverse)) {
            return false;
        }
        if let Some(c) = project.clip_mut(id) {
            let (va, vb) = c.visible_content();
            let (a, b) = c.content.slices().segment_around(at, va, vb);
            c.reverse_content(a, b);
            session.action_label = Some("Reverse".into());
        }
        true
    }

    /// The settings panel for the focused clip; returns true when the user closes it.
    pub fn controls(&mut self, ui: &mut Ui, rect: Rect, project: &mut Project, session: &mut Session, a: &Analysis, closable: bool) -> bool {
        if a.animation {
            return animation_controls(ui, rect, project, session, a.clip, closable);
        }
        let spb = 60.0 / project.tempo;
        let project_tempo = project.tempo;
        let bpb = project.beats_per_bar;
        let clip_id = a.clip;
        let video = a.video;
        let mut label = None;
        let mut apply: Option<Apply> = None;
        let mut close = false;
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(8.0, 2.0))));
        egui::ScrollArea::vertical().id_salt(("audio_controls", clip_id)).auto_shrink([false, false]).show(&mut child, |ui| {
            let Some(clip) = project.clip_mut(clip_id) else { return };
            let (length, offset) = (clip.length, clip.offset);
            let clip_name = clip.name.clone();
            let (ClipContent::Audio(m) | ClipContent::Video(m)) = &mut clip.content else { return };
            ui.horizontal(|ui| {
                widgets::section_label(ui, if video { "Video clip" } else { "Audio clip" });
                if closable {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = widgets::close_button(ui).on_hover_text("Close the clip settings").clicked();
                    });
                }
            });
            if closable {
                ui.add(egui::Label::new(RichText::new(clip_name).color(theme::text()).strong()).truncate());
            }
            let name = m.path.as_ref().and_then(|p| p.file_name()).map_or("No file".into(), |n| n.to_string_lossy().into_owned());
            ui.add(egui::Label::new(RichText::new(name).color(theme::text())).truncate());
            match (&a.buffer, &a.error) {
                (Some(b), _) => {
                    ui.label(RichText::new(format!("{} Hz · 32-bit float · {}", b.rate, axis::format_time(b.duration()))).size(11.0).color(theme::text_dim()));
                }
                (None, _) if !a.has_audio => {
                    ui.label(RichText::new("No audio stream").size(11.0).color(theme::text_dim()));
                }
                (None, Some(e)) => {
                    ui.add(egui::Label::new(RichText::new(e).size(11.0).color(theme::arm())).truncate());
                }
                _ => {
                    ui.label(RichText::new("Decoding…").size(11.0).color(theme::text_dim()));
                }
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new("Gain").color(theme::text_dim()));
                ui.add(egui::Slider::new(&mut m.gain, 0.0..=2.0).fixed_decimals(2));
            });
            let mut looped = clip.loop_region.is_some();
            if ui.checkbox(&mut looped, "Loop clip").on_hover_text("Repeat the loop region shown in the ruler").changed() {
                clip.loop_region = looped.then_some((offset, offset + length));
                label = Some("Clip Loop");
            }
            ui.add_space(4.0);
            widgets::section_label(ui, "Stretch");
            widgets::segments(ui, |ui| {
                for mode in StretchMode::ALL {
                    if widgets::segment(ui, m.stretch == mode, mode.label()).clicked() && m.stretch != mode {
                        m.stretch = mode;
                        label = Some("Stretch Mode");
                    }
                }
            });
            if m.warped() {
                ui.label(RichText::new("Warped: its markers time it. Reset them to go back to the stretch.").size(10.5).color(theme::text_dim()));
            } else if let Some(mut tempo) = m.tempo.filter(|_| m.stretched()) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("File tempo").color(theme::text_dim()));
                    if ui.add(egui::DragValue::new(&mut tempo).range(20.0..=400.0).speed(0.05).fixed_decimals(2).suffix(" BPM")).on_hover_text("The tempo the file is played from: the clip grows or shrinks from its start").changed() {
                        apply = Some(Apply::Tempo(tempo));
                        label = Some("Stretch Tempo");
                    }
                    if ui.button("Unstretch").on_hover_text("Play the file as it is").clicked() {
                        apply = Some(Apply::Stretch(None));
                        label = Some("Unstretch");
                    }
                });
            } else {
                let found = match &a.grid {
                    Some(Some(g)) => Some(warp_beats(g, self.tempo_factor, self.downbeat_shift, bpb).2),
                    _ => None,
                };
                if ui
                    .add_enabled(found.is_some() && m.stretch != StretchMode::Off, egui::Button::new("Stretch to Song"))
                    .on_hover_text("Play the whole file at the song's tempo from the tempo found in it")
                    .clicked()
                    && let Some(bpm) = found
                {
                    let duration = a.buffer.as_ref().map_or(0.0, |b| b.duration());
                    apply = Some(Apply::Stretch(Some(crate::model::fit_tempo(bpm, duration, project_tempo))));
                    label = Some("Stretch to Song");
                }
            }
            if video {
                ui.add_space(4.0);
                widgets::section_label(ui, "Picture");
                widgets::segments(ui, |ui| {
                    for mode in PictureMode::ALL {
                        let hint = match mode {
                            PictureMode::Hold => "Show the nearest frame",
                            PictureMode::Blend => "Cross-fade neighbouring frames",
                            PictureMode::Flow => "Optical-flow interpolation (rendered in the background)",
                        };
                        if widgets::segment(ui, m.picture == mode, mode.label()).on_hover_text(hint).clicked() && m.picture != mode {
                            m.picture = mode;
                            label = Some("Picture Mode");
                        }
                    }
                });
                match &a.flow {
                    Some(Flow::Rendering(p)) => {
                        ui.label(RichText::new(format!("Rendering optical flow {:.0}% (blending meanwhile)", p * 100.0)).size(11.0).color(theme::text_dim()));
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
                    }
                    Some(Flow::Ready(_)) => {
                        ui.label(RichText::new("Optical flow ready").size(11.0).color(theme::live()));
                    }
                    Some(Flow::Failed(e)) => {
                        ui.add(egui::Label::new(RichText::new(format!("Optical flow failed: {e}")).size(11.0).color(theme::arm())).truncate());
                    }
                    None => {}
                }
            }
            ui.add_space(4.0);
            widgets::section_label(ui, "Groove");
            widgets::segments(ui, |ui| {
                for (groove, label, tip) in [(Groove::Beats, "Beats", "Track the beat (kick-weighted) and warp it onto the grid"), (Groove::Hits, "Hits", "Detect individual hits and quantize them to the grid")] {
                    if widgets::segment(ui, self.groove == groove, label).on_hover_text(tip).clicked() {
                        self.groove = groove;
                    }
                }
            });
            let grid_size = match session.snap {
                Snap::Grid(g) => g,
                Snap::Off => 0.25,
            };
            match self.groove {
                Groove::Beats => {
                    let detected = match &a.grid {
                        None => "Detecting beats…".to_string(),
                        Some(None) => "No steady beat found".to_string(),
                        Some(Some(g)) => {
                            let (beats, _, bpm) = warp_beats(g, self.tempo_factor, self.downbeat_shift, bpb);
                            format!("{bpm:.2} BPM {} · {} beats", if g.steady { "steady" } else { "varying" }, beats.len())
                        }
                    };
                    ui.label(RichText::new(detected).size(11.0).color(theme::text_dim()));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Tempo").color(theme::text_dim()));
                        widgets::segments(ui, |ui| {
                            for (factor, text) in [(-1, "½×"), (0, "1×"), (1, "2×")] {
                                if widgets::segment(ui, self.tempo_factor == factor, text).on_hover_text("Fix half- or double-time detection").clicked() {
                                    self.tempo_factor = factor;
                                }
                            }
                        });
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Downbeat").color(theme::text_dim()));
                        if ui.small_button("◀").clicked() {
                            self.downbeat_shift -= 1;
                        }
                        ui.label(RichText::new(format!("{:+}", self.downbeat_shift)).monospace());
                        if ui.small_button("▶").clicked() {
                            self.downbeat_shift += 1;
                        }
                    });
                    ui.checkbox(&mut self.align_bars, "Align downbeat to bar")
                        .on_hover_text("Off: snap to the nearest beat so the clip barely moves (useful for slices)");
                    if ui
                        .add_enabled(matches!(a.grid, Some(Some(_))), egui::Button::new("Warp to Grid"))
                        .on_hover_text("Stretch the detected beats onto the project grid (the preview shows where they land)")
                        .clicked()
                        && let Some(Some(g)) = &a.grid
                    {
                        let (beats, down, bpm) = warp_beats(g, self.tempo_factor, self.downbeat_shift, bpb);
                        apply = Some(Apply::Warp(beats, self.align_bars.then_some(down), bpm));
                        label = Some("Warp to Grid");
                    }
                }
                Groove::Hits => {
                    egui::ComboBox::from_id_salt("hit_band").selected_text(self.band.label()).show_ui(ui, |ui| {
                        for band in Band::ALL {
                            crate::ui::widgets::menu_value(ui, &mut self.band, band, band.label());
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Sensitivity").color(theme::text_dim()));
                        ui.add(egui::Slider::new(&mut self.sensitivity, 0.0..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Min gap").color(theme::text_dim()));
                        ui.add(egui::Slider::new(&mut self.gap_ms, 10.0..=500.0).logarithmic(true).suffix(" ms").fixed_decimals(0));
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Strength").color(theme::text_dim()));
                        ui.add(egui::Slider::new(&mut self.strength, 0.0..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
                    });
                    let found = match (&a.transients, a.has_audio) {
                        (Some(t), _) => format!("{} hits → {} grid", t.len(), session.snap.label()),
                        (None, true) => "Analysing…".to_string(),
                        (None, false) => "Needs audio".to_string(),
                    };
                    ui.label(RichText::new(found).size(11.0).color(theme::text_dim()));
                    if ui
                        .add_enabled(a.transients.is_some(), egui::Button::new("Quantize Hits"))
                        .on_hover_text("Move the detected hits toward the grid by the chosen strength")
                        .clicked()
                        && let Some(t) = &a.transients
                    {
                        apply = Some(Apply::Quantize(t.clone(), grid_size));
                        label = Some("Quantize Audio");
                    }
                }
            }
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.preview, "Preview");
                if ui.add_enabled(!m.markers.is_empty(), egui::Button::new("Reset")).on_hover_text("Remove all warp markers").clicked() {
                    m.markers.clear();
                    label = Some("Reset Warp");
                }
            });
            ui.label(RichText::new(format!("{} stretch markers", m.markers.len())).size(11.0).color(theme::text_dim()));
            ui.label(RichText::new("Drag the waveform to warp. Double-click adds a marker, right-click removes one.").size(10.5).color(theme::text_dim()));
            ui.add_space(4.0);
            widgets::section_label(ui, "Slices & Fades");
            let reversed = m.slices.iter().filter(|s| s.reversed).count();
            ui.label(RichText::new(format!("{} slices{}", m.slices.iter().filter(|s| !s.auto).count(), if reversed > 0 { " · reversed parts" } else { "" })).size(11.0).color(theme::text_dim()));
            ui.label(RichText::new(format!("The slice tool cuts the clip, click a slice to select it, {} reverses it (or the whole clip). Drag the handles above the waveform to move a cut, right-click removes it. Drag the dots along the top for fades at the clip edges and on either side of every cut.", keymap::text(Action::Reverse))).size(10.5).color(theme::text_dim()));
            ui.horizontal(|ui| {
                ui.label(RichText::new("Fade").color(theme::text_dim()));
                let mut fin = clip.fade_in;
                let mut fout = clip.fade_out;
                let a = ui.add(egui::DragValue::new(&mut fin).range(0.0..=length).speed(0.01).fixed_decimals(2).prefix("in "));
                let b = ui.add(egui::DragValue::new(&mut fout).range(0.0..=length).speed(0.01).fixed_decimals(2).prefix("out "));
                if a.changed() || b.changed() {
                    clip.fade_in = fin;
                    clip.fade_out = fout;
                    label = Some("Fade");
                }
            });
            if ui.add_enabled(!m.slices.is_empty(), egui::Button::new("Clear Slices")).on_hover_text("Remove every cut and undo reversed parts").clicked() {
                m.slices.clear();
                label = Some("Clear Slices");
            }
        });

        if let Some(apply) = apply.take()
            && let Some(clip) = project.clip_mut(clip_id)
        {
            let end = clip.offset + clip.length;
            let strength = self.strength as f64;
            if let Apply::Tempo(tempo) = apply {
                let now = match &clip.content {
                    ClipContent::Audio(m) | ClipContent::Video(m) => m.tempo,
                    ClipContent::Midi(_) | ClipContent::Animation(_) => None,
                };
                if let Some(now) = now {
                    clip.stretch_to(clip.length * tempo / now, spb);
                }
            } else {
                clip.retime(spb, |m, origin| match apply {
                    Apply::Warp(beats, down, bpm) => m.warp_to_beats(&beats, down, bpm, bpb, origin),
                    Apply::Quantize(hits, grid) => {
                        m.quantize(&hits, end, grid, strength, spb, origin);
                    }
                    Apply::Stretch(tempo) => m.tempo = tempo,
                    Apply::Tempo(_) => {}
                });
            }
        }
        if let Some(label) = label {
            session.action_label = Some(label.into());
        }
        close
    }

    /// Where the groove tools would move each beat or hit of the focused clip, in content beats.
    fn groove_marks(&self, a: &Analysis, m: &MediaRef, origin: f64, snap: Snap, spb: f64, bpb: u32) -> Vec<(f64, f64, bool)> {
        let grid_size = match snap {
            Snap::Grid(g) => g,
            Snap::Off => 0.25,
        };
        match (self.groove, &a.grid, &a.transients) {
            (Groove::Beats, Some(Some(g)), _) => {
                let (beats, down, bpm) = warp_beats(g, self.tempo_factor, self.downbeat_shift, bpb);
                let targets = MediaRef::beat_targets(&beats, self.align_bars.then_some(down), bpm, bpb, origin);
                beats.iter().zip(targets).enumerate().map(|(k, (t, target))| (m.beat_at(*t, spb), target, (k + down) % bpb.max(1) as usize == 0)).collect()
            }
            (Groove::Hits, _, Some(t)) => t.iter().map(|t| (m.beat_at(*t, spb), m.quantize_target(*t, grid_size, self.strength as f64, spb, origin), false)).collect(),
            _ => Vec::new(),
        }
    }

    /// One track's audio and video clips. `single` is clip mode: one clip, unrolled to show its whole source.
    #[allow(clippy::too_many_arguments)]
    pub fn lane(
        &mut self,
        ui: &mut Ui,
        canvas: Rect,
        project: &mut Project,
        session: &mut Session,
        media: &mut MediaCache,
        track_id: Uid,
        ids: &[Uid],
        axis: &TimeAxis,
        single: bool,
        collapsed: bool,
        analysis: Option<&Analysis>,
        time_anchor: &mut Option<(f64, f32)>,
        tracks_in: &dyn Fn(f32, f32) -> BTreeSet<Uid>,
        lane_at: &dyn Fn(f32) -> Option<Uid>,
    ) {
        let spb = 60.0 / project.tempo;
        let bpb = project.beats_per_bar;
        let bars = project.bars();
        let playhead = session.transport.playhead;
        let bypass = keymap::active(ui, Action::SnapBypass);
        let header_h = if single { 0.0 } else if collapsed { canvas.height() - 1.0 } else { HEADER_H };
        let header = Rect::from_min_max(canvas.min, pos2(canvas.right(), canvas.top() + header_h));
        let handles = Rect::from_min_max(pos2(canvas.left(), header.bottom()), pos2(canvas.right(), (header.bottom() + HANDLE_H).min(canvas.bottom())));
        let wave = Rect::from_min_max(pos2(canvas.left(), handles.bottom()), pos2(canvas.right(), (canvas.bottom() - 1.0).max(handles.bottom())));
        let fade_y = wave.top() + FADE_Y;

        let track_color = project.track(track_id).map_or(theme::accent(), |t| t.color);
        let items: Vec<Item> = ids
            .iter()
            .filter_map(|id| {
                let c = project.clip(*id)?;
                (c.kind() != crate::model::ClipKind::Midi).then(|| Item { id: *id, start: c.start, end: c.end(), color: c.tint(track_color), name: c.name.clone(), spans: spans(c, single) })
            })
            .collect();
        let hit = |x: f32| -> Option<(usize, Span)> {
            let beat = axis.beat(x);
            items.iter().enumerate().rev().find_map(|(i, it)| it.spans.iter().find(|s| beat >= s.start && beat < s.end).map(|s| (i, *s)))
        };
        let unrolled = if single { items.first().map(|i| (i.id, i.spans[0].shift)) } else { None };
        let to_song = |p: &Project, beat: f64| match unrolled {
            Some((id, shift)) => p.clip(id).map_or(beat, |c| c.project_beat(beat - shift, playhead)),
            None => beat,
        };
        let near_marker = |p: &Project, x: f32| -> Option<(Uid, u32, f64)> {
            let mut found = Vec::new();
            for it in &items {
                let Some(markers) = p.clip(it.id).and_then(|c| c.content.warp_markers()) else { continue };
                for s in &it.spans {
                    found.extend(markers.iter().filter(|w| within(s, w.beat)).map(|w| (axis.x(w.beat + s.shift), (it.id, w.id, s.shift))));
                }
            }
            nearest(found, x)
        };
        let near_cut = |p: &Project, x: f32| -> Option<(Uid, f64, f64)> {
            let mut found = Vec::new();
            for it in &items {
                let Some(slices) = p.clip(it.id).map(|c| c.content.slices()) else { continue };
                for s in &it.spans {
                    found.extend(slices.iter().filter(|c| within(s, c.at)).map(|c| (axis.x(c.at + s.shift), (it.id, c.at, s.shift))));
                }
            }
            nearest(found, x)
        };
        let near_fade = |p: &Project, at: Pos2| -> Option<(Uid, FadeHandle, f64)> {
            let rank = |h: FadeHandle, x: f32| {
                let side = match h {
                    FadeHandle::CutIn(_) | FadeHandle::ClipIn => at.x < x,
                    FadeHandle::CutOut(_) | FadeHandle::ClipOut => at.x > x,
                };
                pos2(x, fade_y).distance(at) + if side { 0.5 } else { 0.0 }
            };
            items
                .iter()
                .filter_map(|it| p.clip(it.id).map(|c| (it, c)))
                .flat_map(|(it, c)| fade_points(c, &it.spans).into_iter().map(move |(h, c, shift)| (it.id, h, shift, rank(h, axis.x(c + shift)))))
                .filter(|f| f.3 <= 8.5)
                .min_by(|a, b| a.3.total_cmp(&b.3))
                .map(|f| (f.0, f.1, f.2))
        };

        let response = ui.interact(canvas, ui.id().with(("media_lane", track_id)), Sense::click_and_drag());
        if response.is_pointer_button_down_on() || response.clicked() {
            session.focus = Focus::Editor;
        }
        let mut label: Option<&'static str> = None;
        axis::click_locate(ui, &response, axis, session, |b| to_song(project, b));
        super::time_tools::time_drag(ui, &response, axis, session, 0.0, time_anchor, tracks_in);

        let mut slice_x = None;
        if session.tool == Tool::Slice
            && !collapsed
            && let Some(pos) = response.hover_pos()
            && let Some((i, s)) = hit(pos.x)
        {
            let beat = axis.beat(pos.x);
            let song = to_song(project, beat);
            let content = beat - s.shift + session.snap.apply(song, bypass) - song;
            slice_x = Some(axis.x(content + s.shift));
            ui.ctx().set_cursor_icon(CursorIcon::Cell);
            if response.clicked() {
                // A cut inside a looped clip repeats in every pass. With the shortcut held, every
                // clip shown there is cut.
                let at = content + s.shift;
                let cuts: Vec<(Uid, f64)> = if keymap::active(ui, Action::SliceAll) {
                    items.iter().filter_map(|it| it.spans.iter().find(|s| at >= s.start && at < s.end).map(|s| (it.id, at - s.shift))).collect()
                } else {
                    vec![(items[i].id, content)]
                };
                for (id, c) in cuts {
                    if project.clip_mut(id).is_some_and(|clip| clip.content.slices_mut().cut(c, false)) {
                        label = Some("Slice");
                    }
                }
            }
        }

        let editing = matches!(session.tool, Tool::Pointer | Tool::Pen);
        if editing
            && response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            let target = hit(origin.x);
            if origin.y < header.bottom()
                && let Some((i, _)) = target
            {
                self.moving = Some((items[i].id, axis.beat(origin.x) - items[i].start));
                self.move_from = Some(track_id);
                self.focus = Some(items[i].id);
                label = Some("Move Clip");
            } else if !collapsed {
                self.fade_drag = near_fade(project, origin);
                self.cut_drag = if self.fade_drag.is_none() && handles.contains(origin) { near_cut(project, origin.x) } else { None };
                if self.fade_drag.is_none() && self.cut_drag.is_none() {
                    self.marker = near_marker(project, origin.x);
                    if self.marker.is_none()
                        && let Some((i, s)) = target
                        && let Some(c) = project.clip_mut(items[i].id)
                    {
                        let id = items[i].id;
                        let end = c.offset + c.length;
                        let mut beat = axis.beat(origin.x) - s.shift;
                        // A grab near a hit warps from the hit.
                        if let ClipContent::Audio(m) | ClipContent::Video(m) = &c.content
                            && self.preview
                            && let Some(t) = analysis.filter(|a| a.clip == id).and_then(|a| a.transients.as_ref())
                            && let Some(snapped) = t
                                .iter()
                                .map(|t| m.beat_at(*t, spb))
                                .filter(|b| (axis.x(b + s.shift) - origin.x).abs() <= 8.0)
                                .min_by(|a, b| (a - beat).abs().total_cmp(&(b - beat).abs()))
                        {
                            beat = snapped;
                        }
                        self.marker = c.content.add_warp_marker(beat, end, spb).map(|w| (id, w, s.shift));
                    }
                    label = Some("Warp");
                }
            }
        }
        if response.dragged()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let content = |shift: f64| session.snap.apply(axis.beat(pos.x), bypass) - shift;
            if let Some((cid, grab)) = self.moving {
                let start = session.snap.apply(axis.beat(pos.x) - grab, bypass).max(0.0);
                if let Some(clip) = project.clip_mut(cid) {
                    clip.start = start;
                }
                if let Some(target) = lane_at(pos.y)
                    && project.clip_track(cid).map(|t| t.id) != Some(target)
                    && let Some(index) = project.track_index(target)
                {
                    project.move_clip_to_track(cid, index);
                }
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                label = Some("Move Clip");
            }
            if let Some((cid, handle, shift)) = self.fade_drag
                && let Some(c) = project.clip_mut(cid)
            {
                let at_content = content(shift);
                let (first, last) = clip_span(c);
                let length = c.length;
                match handle {
                    FadeHandle::ClipIn => c.fade_in = (at_content - first).clamp(0.0, length),
                    FadeHandle::ClipOut => c.fade_out = (last - at_content).clamp(0.0, length),
                    FadeHandle::CutIn(at) | FadeHandle::CutOut(at) => {
                        if let ClipContent::Audio(m) | ClipContent::Video(m) = &mut c.content
                            && let Some(i) = m.slices.index(at)
                        {
                            let prev = if i > 0 { m.slices[i - 1].at } else { first.min(at) };
                            let next = m.slices.get(i + 1).map_or(last.max(at), |s| s.at);
                            let s = &mut m.slices[i];
                            match handle {
                                FadeHandle::CutIn(_) => s.fade_in = (at_content - at).clamp(0.0, next - at),
                                _ => s.fade_out = (at - at_content).clamp(0.0, at - prev),
                            }
                        }
                    }
                }
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                label = Some("Fade");
            }
            if let Some((cid, at, shift)) = self.cut_drag
                && let Some(c) = project.clip_mut(cid)
            {
                self.cut_drag = Some((cid, c.content.slices_mut().move_cut(at, content(shift)).unwrap_or(at), shift));
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                label = Some("Move Slice");
            }
            if let Some((cid, wid, shift)) = self.marker
                && let Some(c) = project.clip_mut(cid)
            {
                c.content.move_warp_marker(wid, content(shift));
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                label = Some("Warp");
            }
        }
        if response.drag_stopped() {
            self.marker = None;
            self.cut_drag = None;
            self.fade_drag = None;
            self.moving = None;
            self.move_from = None;
        }
        if editing
            && response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            match hit(pos.x) {
                Some((i, s)) => {
                    let id = items[i].id;
                    self.focus = Some(id);
                    if wave.contains(pos) && near_fade(project, pos).is_none() {
                        let at = axis.beat(pos.x) - s.shift;
                        let (a, b) = project.clip(id).map_or((0.0, 0.0), |c| c.visible_content());
                        self.segment = (at >= a && at <= b).then_some((id, at));
                    }
                }
                None => self.segment = None,
            }
        }
        if editing
            && !collapsed
            && response.double_clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && pos.y >= handles.top()
            && near_marker(project, pos.x).is_none()
            && let Some((i, s)) = hit(pos.x)
            && let Some(c) = project.clip_mut(items[i].id)
        {
            let end = c.offset + c.length;
            if c.content.add_warp_marker(axis.beat(pos.x) - s.shift, end, spb).is_some() {
                label = Some("Add Stretch Marker");
            }
        }
        if editing
            && !collapsed
            && response.secondary_clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            if let Some((cid, wid, _)) = near_marker(project, pos.x) {
                if project.clip_mut(cid).is_some_and(|c| c.content.remove_warp_marker(wid)) {
                    label = Some("Remove Stretch Marker");
                }
            } else if let Some((cid, at, _)) = near_cut(project, pos.x)
                && project.clip_mut(cid).is_some_and(|c| c.content.slices_mut().remove_cut(at))
            {
                self.segment = None;
                label = Some("Remove Slice");
            }
        }
        if editing
            && self.marker.is_none()
            && self.moving.is_none()
            && let Some(pos) = response.hover_pos()
        {
            if pos.y < header.bottom() && hit(pos.x).is_some() {
                ui.ctx().set_cursor_icon(CursorIcon::Grab);
            } else if !collapsed && (near_marker(project, pos.x).is_some() || near_fade(project, pos).is_some() || handles.contains(pos) && near_cut(project, pos.x).is_some()) {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            }
        }
        if let Some(label) = label {
            session.action_label = Some(label.into());
        }

        let painter = ui.painter_at(canvas);
        painter.rect_filled(canvas, 0.0, theme::bg());
        if !collapsed {
            painter.rect_filled(Rect::from_min_max(header.min, handles.max), 0.0, theme::panel_dark());
            axis::draw_grid(&painter, wave, axis, &bars, session.snap);
            let covered = items
                .iter()
                .filter_map(|it| match single {
                    true => project.clip(it.id).map(|c| {
                        let (a, b) = c.visible_content();
                        (a + it.spans[0].shift, b + it.spans[0].shift)
                    }),
                    false => Some((it.start, it.end)),
                })
                .collect();
            shade_outside(&painter, wave, axis, covered, Color32::from_black_alpha(110));
        }
        let hot_fade = self.fade_drag.or_else(|| response.hover_pos().and_then(|h| near_fade(project, h)));
        for item in &items {
            let Some(clip) = project.clip(item.id) else { continue };
            let focused = self.focus == Some(item.id);
            if !single {
                let (x0, x1) = (axis.x(item.start).max(canvas.left()), axis.x(item.end).min(canvas.right()));
                if x1 > x0 {
                    let moving = self.moving.is_some_and(|(c, _)| c == item.id);
                    let bar = Rect::from_x_y_ranges(x0..=x1, header.top() + 1.0..=header.bottom() - 1.0);
                    painter.rect_filled(bar, 0.0, if moving || focused { item.color } else { item.color.gamma_multiply(0.8) });
                    if focused {
                        painter.rect_stroke(bar, 0.0, Stroke::new(1.0_f32, theme::select()), egui::StrokeKind::Inside);
                    }
                    painter.with_clip_rect(bar).text(pos2(bar.left() + 4.0, bar.top() + 7.0), Align2::LEFT_CENTER, &item.name, FontId::proportional(9.5), theme::contrast_text(item.color));
                }
            }
            if collapsed {
                continue;
            }
            let ink = Color32::from_rgb((item.color.r() as u16 / 2 + 110) as u8, (item.color.g() as u16 / 2 + 110) as u8, (item.color.b() as u16 / 2 + 110) as u8);
            let (ClipContent::Audio(m) | ClipContent::Video(m)) = &clip.content else {
                // An animation clip: its frames where the warp puts them, and its markers.
                let ClipContent::Animation(drawing) = &clip.content else { continue };
                for s in &item.spans {
                    let (x0, x1) = (axis.x(s.start).max(canvas.left()), axis.x(s.end).min(canvas.right()));
                    if x1 <= x0 {
                        continue;
                    }
                    let inside = painter.with_clip_rect(Rect::from_x_y_ranges(x0..=x1, canvas.y_range()).intersect(canvas));
                    let local = axis.shifted(s.shift);
                    if !single {
                        inside.rect_filled(Rect::from_x_y_ranges(x0..=x1, wave.y_range()), 0.0, item.color.gamma_multiply(0.12));
                        inside.line_segment([pos2(x0, header.top()), pos2(x0, wave.bottom())], Stroke::new(1.0_f32, Color32::from_black_alpha(140)));
                    }
                    let (from, to) = if single { (local.beat(canvas.left()), local.beat(canvas.right())) } else { (s.start - s.shift, s.end - s.shift) };
                    let strip = Rect::from_min_max(wave.min, pos2(wave.right(), wave.top() + (wave.height() * 0.6).min(90.0)));
                    super::arranger::paint_frames(&inside, strip.shrink2(vec2(0.0, 2.0)), drawing, (from, to), &|c| local.x(c), ink);
                    super::slices::paint_segments(&inside, wave, &drawing.slices, from, to, &|c| local.x(c), ink.gamma_multiply(0.9));
                    self.paint_slices(&inside, item.id, clip, s, &local, handles, wave, ink);
                    paint_markers(&inside, handles, wave, clip, s, &local, self.marker.filter(|m| m.0 == item.id).map(|m| m.1));
                }
                if single {
                    painter.text(pos2(wave.left() + 6.0, wave.bottom() - 4.0), Align2::LEFT_BOTTOM, if drawing.warped() { "Warped" } else { "As drawn" }, FontId::proportional(10.5), theme::text_dim());
                }
                paint_fades(&painter, wave, clip, &item.spans, hot_fade, ink, axis, fade_y);
                continue;
            };
            let video = matches!(clip.content, ClipContent::Video(_));
            let path = m.path.clone();
            let film = if video { path.as_deref().and_then(|p| media.thumbnails(ui.ctx(), p)) } else { None };
            let has_audio = path.as_deref().and_then(|p| media.info(p)).is_none_or(|i| i.has_audio);
            let buffer = if has_audio { path.as_deref().and_then(|p| media.audio(p)) } else { None };
            let marks = match analysis.filter(|a| a.clip == item.id && self.preview) {
                Some(a) => self.groove_marks(a, m, clip.start - clip.offset, session.snap, spb, bpb),
                None => Vec::new(),
            };
            for s in &item.spans {
                let (x0, x1) = (axis.x(s.start).max(canvas.left()), axis.x(s.end).min(canvas.right()));
                if x1 <= x0 {
                    continue;
                }
                let span = Rect::from_x_y_ranges(x0..=x1, wave.y_range());
                let inside = painter.with_clip_rect(Rect::from_x_y_ranges(x0..=x1, canvas.y_range()).intersect(canvas));
                let local = axis.shifted(s.shift);
                if !single {
                    inside.rect_filled(span, 0.0, item.color.gamma_multiply(0.12));
                    inside.line_segment([pos2(x0, header.top()), pos2(x0, wave.bottom())], Stroke::new(1.0_f32, Color32::from_black_alpha(140)));
                }
                let mut wave_rect = wave;
                if let Some((frames, interval, aspect)) = film.as_ref().filter(|f| !f.0.is_empty()) {
                    let strip_h = if buffer.is_some() { (wave.height() * 0.5).min(46.0) } else { wave.height() };
                    let strip = Rect::from_min_max(wave.min, pos2(wave.right(), wave.top() + strip_h));
                    wave_rect = Rect::from_min_max(pos2(wave.left(), strip.bottom() + 1.0), wave.max);
                    let w = (strip.height() * aspect).max(8.0);
                    let anchor = if single { clip.offset } else { s.start - s.shift };
                    let mut x = span.left() - (span.left() - local.x(anchor)).rem_euclid(w);
                    while x < span.right() {
                        let source = m.heard_at(local.beat(x + w * 0.5), spb).unwrap_or(-1.0);
                        if source >= 0.0 {
                            let index = ((source / interval).floor() as usize).min(frames.len() - 1);
                            inside.image(frames[index], Rect::from_min_size(pos2(x, strip.top()), vec2(w - 1.0, strip.height())), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                        }
                        x += w;
                    }
                }
                if let Some(b) = &buffer
                    && wave_rect.height() > 6.0
                {
                    let rate = b.rate as f64;
                    let pos_at = |x: f32| m.heard_at(local.beat(x), spb).map_or(f64::NAN, |s| s * rate);
                    super::preview::paint_samples(&inside, wave_rect.shrink2(vec2(0.0, 3.0)), b, &pos_at, ink);
                } else if single && buffer.is_none() {
                    let error = path.as_deref().and_then(|p| media.audio_error(p));
                    let text = if !has_audio {
                        "No audio stream (stretch markers still apply to the picture)".to_string()
                    } else {
                        error.unwrap_or_else(|| if path.is_some() { "Decoding…".into() } else { "No media".into() })
                    };
                    painter.text(wave_rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(12.0), theme::text_dim());
                }
                let (from, to) = if single { (local.beat(canvas.left()), local.beat(canvas.right())) } else { (s.start - s.shift, s.end - s.shift) };
                super::slices::paint_segments(&inside, wave, &m.slices, from, to, &|c| local.x(c), ink.gamma_multiply(0.9));
                self.paint_slices(&inside, item.id, clip, s, &local, handles, wave, ink);
                if !marks.is_empty() {
                    let tick = match self.groove {
                        Groove::Beats => theme::accent(),
                        Groove::Hits => theme::clip_loop(),
                    };
                    let lane = wave.bottom() - 10.0;
                    for &(now, target, strong) in &marks {
                        if !within(s, now) {
                            continue;
                        }
                        let (x, tx) = (local.x(now), local.x(target));
                        if x.max(tx) < wave.left() || x.min(tx) > wave.right() {
                            continue;
                        }
                        let alpha = if strong { 0.9 } else { 0.45 };
                        inside.line_segment([pos2(x, wave.top()), pos2(x, lane)], Stroke::new(if strong { 1.5_f32 } else { 1.0_f32 }, tick.gamma_multiply(alpha)));
                        if (tx - x).abs() > 1.5 {
                            inside.line_segment([pos2(x, lane), pos2(tx, lane + 6.0)], Stroke::new(1.0_f32, tick.gamma_multiply(alpha)));
                        }
                        inside.circle_filled(pos2(tx, lane + 6.0), 2.0, tick.gamma_multiply(alpha));
                    }
                }
                paint_markers(&inside, handles, wave, clip, s, &local, self.marker.filter(|m| m.0 == item.id).map(|m| m.1));
            }
            paint_fades(&painter, wave, clip, &item.spans, hot_fade, ink, axis, fade_y);
            if single {
                painter.text(pos2(wave.left() + 6.0, wave.top() + 4.0), Align2::LEFT_TOP, m.timing_label().unwrap_or_else(|| "As recorded".into()), FontId::proportional(10.5), theme::text_dim());
            }
        }
        if session.selection.time_tracks.contains(&track_id) {
            super::time_tools::paint_band(&painter, Rect::from_min_max(handles.min, canvas.max), axis, session.selection.time, 0.0);
        }
        if let Some(x) = slice_x {
            super::time_tools::paint_slice(&painter, x, handles.top(), wave.bottom());
        }
    }
}
