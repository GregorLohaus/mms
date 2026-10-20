use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Rect, RichText, Sense, Shape, Stroke, Ui, pos2, vec2,
};

use super::axis::{self, TimeAxis};
use super::{theme, widgets};
use crate::media_cache::{Flow, MediaCache};
use std::sync::Arc;

use crate::audio_data::{Band, BeatGrid};
use crate::model::{ClipContent, MediaRef, PictureMode, Project, StretchMode, Uid};
use crate::session::{Focus, Session, Snap, Tool};
use crate::keymap::{self, Action};

const CONTROLS_W: f32 = 240.0;
const RULER_H: f32 = 18.0;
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

fn clip_span(clip: &crate::model::Clip) -> (f64, f64) {
    let pieces = clip.pieces();
    let first = pieces.first().map_or(clip.offset, |p| p.content);
    let last = pieces.last().map_or(clip.offset + clip.length, |p| p.content + p.end - p.start);
    (first, last)
}

fn fade_handles(clip: &crate::model::Clip) -> Vec<(FadeHandle, f64)> {
    let (fin, fout) = clip.fades();
    let (first, last) = clip_span(clip);
    let mut out = vec![(FadeHandle::ClipIn, first + fin), (FadeHandle::ClipOut, last - fout)];
    if let ClipContent::Audio(m) | ClipContent::Video(m) = &clip.content {
        for s in &m.slices {
            out.push((FadeHandle::CutOut(s.at), s.at - s.fade_out));
            out.push((FadeHandle::CutIn(s.at), s.at + s.fade_in));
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
}

type HitsKey = (std::path::PathBuf, Band, u32, u32);

pub struct AudioEditor {
    axis: TimeAxis,
    clip: Option<Uid>,
    drag: Option<u32>,
    preview: bool,
    strength: f32,
    scroll: f32,
    panning: bool,
    time_anchor: Option<(f64, f32)>,
    groove: Groove,
    band: Band,
    sensitivity: f32,
    gap_ms: f32,
    tempo_factor: i32,
    downbeat_shift: i32,
    align_bars: bool,
    hits: Option<(HitsKey, Arc<Vec<f64>>)>,
    segment: Option<f64>,
    cut_drag: Option<f64>,
    fade_drag: Option<FadeHandle>,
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

impl Default for AudioEditor {
    fn default() -> Self {
        Self {
            axis: TimeAxis::new(60.0),
            clip: None,
            drag: None,
            preview: true,
            strength: 1.0,
            scroll: 0.0,
            panning: false,
            time_anchor: None,
            groove: Groove::Beats,
            band: Band::Full,
            sensitivity: 0.5,
            gap_ms: 50.0,
            tempo_factor: 0,
            downbeat_shift: 0,
            align_bars: true,
            hits: None,
            segment: None,
            cut_drag: None,
            fade_drag: None,
        }
    }
}

impl AudioEditor {
    pub fn show(&mut self, ui: &mut Ui, project: &mut Project, session: &mut Session, clip_id: Uid, media: &mut MediaCache) {
        let spb = 60.0 / project.tempo;
        let playhead = session.transport.playhead;
        let bars = project.bars();
        if let Some(op) = super::time_tools::time_op(ui, session, Action::ClipDelete, Action::ClipDuplicate) {
            match (op, session.selection.time) {
                (super::time_tools::TimeOp::Split, Some(time)) => {
                    if let Some(c) = project.clip_mut(clip_id) {
                        let cuts: Vec<f64> = c.pieces().iter().flat_map(|p| [time.start, time.end].into_iter().filter(move |t| *t > p.start + 1e-9 && *t < p.end - 1e-9).map(move |t| p.content + t - p.start)).collect();
                        if let ClipContent::Audio(m) | ClipContent::Video(m) = &mut c.content {
                            for at in cuts {
                                m.cut(at, false);
                            }
                        }
                        session.action_label = Some("Slice".into());
                    }
                }
                _ => super::time_tools::apply(project, session, &[clip_id], op),
            }
        }
        let on_track = project.clip_track(clip_id).is_some_and(|t| session.selection.time_tracks.contains(&t.id));
        if session.focus == Focus::Detail
            && !ui.ctx().wants_keyboard_input()
            && ui.input_mut(|i| keymap::pressed(i, Action::Reverse))
            && let Some(c) = project.clip_mut(clip_id)
        {
            let (va, vb) = c.visible_content();
            let segment = match &c.content {
                ClipContent::Audio(m) | ClipContent::Video(m) => self.segment.filter(|_| self.clip == Some(clip_id)).map(|at| m.segment_around(at, va, vb)),
                ClipContent::Midi(_) => None,
            };
            match (segment, session.selection.time.filter(|_| on_track)) {
                (Some((a, b)), _) => c.reverse_content(a, b),
                (None, Some(t)) => {
                    c.reverse_range(t.start, t.end);
                }
                (None, None) => {
                    let (a, b) = c.visible_content();
                    c.reverse_content(a, b);
                }
            }
            session.action_label = Some("Reverse".into());
        }
        let Some(clip) = project.clip(clip_id) else { return };
        let bars = bars.shifted(clip.start - clip.offset);
        let (ClipContent::Audio(m) | ClipContent::Video(m)) = &clip.content else { return };
        let path = m.path.clone();
        let video = matches!(clip.content, ClipContent::Video(_));
        let flow = match (video && m.picture == PictureMode::Flow, path.as_deref()) {
            (true, Some(p)) => Some(media.flow(p)),
            _ => None,
        };
        let film = if video { path.as_deref().and_then(|p| media.thumbnails(ui.ctx(), p)) } else { None };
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
        let bpb = project.beats_per_bar;
        let error = path.as_deref().and_then(|p| media.audio_error(p));

        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        let controls = Rect::from_min_max(full.min, pos2(full.left() + CONTROLS_W, full.bottom()));
        let canvas = Rect::from_min_max(pos2(controls.right() + 6.0, full.top()), full.max);
        let ruler = Rect::from_min_max(canvas.min, pos2(canvas.right(), canvas.top() + RULER_H));
        let handles = Rect::from_min_max(pos2(canvas.left(), ruler.bottom()), pos2(canvas.right(), ruler.bottom() + HANDLE_H));
        let wave = Rect::from_min_max(pos2(canvas.left(), handles.bottom()), canvas.max);

        let mut label = None;
        let mut apply: Option<Apply> = None;
        {
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(controls.shrink2(vec2(8.0, 2.0))));
            egui::ScrollArea::vertical().id_salt(("audio_controls", clip_id)).auto_shrink([false, false]).show(&mut child, |ui| {
            let Some(clip) = project.clip_mut(clip_id) else { return };
            let (length, offset) = (clip.length, clip.offset);
            let (ClipContent::Audio(m) | ClipContent::Video(m)) = &mut clip.content else { return };
            widgets::section_label(ui, if video { "Video clip" } else { "Audio clip" });
            let name = m.path.as_ref().and_then(|p| p.file_name()).map_or("No file".into(), |n| n.to_string_lossy().into_owned());
            ui.add(egui::Label::new(RichText::new(name).color(theme::TEXT)).truncate());
            match (&buffer, &error) {
                (Some(b), _) => {
                    ui.label(RichText::new(format!("{} Hz · 32-bit float · {}", b.rate, axis::format_time(b.duration()))).size(11.0).color(theme::TEXT_DIM));
                }
                (None, _) if !has_audio => {
                    ui.label(RichText::new("No audio stream").size(11.0).color(theme::TEXT_DIM));
                }
                (None, Some(e)) => {
                    ui.add(egui::Label::new(RichText::new(e).size(11.0).color(theme::ARM)).truncate());
                }
                _ => {
                    ui.label(RichText::new("Decoding…").size(11.0).color(theme::TEXT_DIM));
                }
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new("Gain").color(theme::TEXT_DIM));
                ui.add(egui::Slider::new(&mut m.gain, 0.0..=2.0).fixed_decimals(2));
            });
            let mut looped = clip.loop_region.is_some();
            if ui.checkbox(&mut looped, "Loop clip").on_hover_text("Repeat the loop region shown in the ruler").changed() {
                clip.loop_region = looped.then_some((offset, offset + length));
                label = Some("Clip Loop");
            }
            ui.add_space(4.0);
            widgets::section_label(ui, "Stretch");
            ui.horizontal_wrapped(|ui| {
                for mode in StretchMode::ALL {
                    if ui.selectable_label(m.stretch == mode, mode.label()).clicked() && m.stretch != mode {
                        m.stretch = mode;
                        if mode != StretchMode::Off {
                            m.ensure_markers(offset + length, spb);
                        }
                        label = Some("Stretch Mode");
                    }
                }
            });
            if video {
                ui.add_space(4.0);
                widgets::section_label(ui, "Picture");
                ui.horizontal(|ui| {
                    for mode in PictureMode::ALL {
                        let hint = match mode {
                            PictureMode::Hold => "Show the nearest frame",
                            PictureMode::Blend => "Cross-fade neighbouring frames",
                            PictureMode::Flow => "Optical-flow interpolation (rendered in the background)",
                        };
                        if ui.selectable_label(m.picture == mode, mode.label()).on_hover_text(hint).clicked() && m.picture != mode {
                            m.picture = mode;
                            label = Some("Picture Mode");
                        }
                    }
                });
                match &flow {
                    Some(Flow::Rendering(p)) => {
                        ui.label(RichText::new(format!("Rendering optical flow {:.0}% (blending meanwhile)", p * 100.0)).size(11.0).color(theme::TEXT_DIM));
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
                    }
                    Some(Flow::Ready(_)) => {
                        ui.label(RichText::new("Optical flow ready").size(11.0).color(theme::LIVE));
                    }
                    Some(Flow::Failed(e)) => {
                        ui.add(egui::Label::new(RichText::new(format!("Optical flow failed: {e}")).size(11.0).color(theme::ARM)).truncate());
                    }
                    None => {}
                }
            }
            ui.add_space(4.0);
            widgets::section_label(ui, "Groove");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.groove, Groove::Beats, "Beats").on_hover_text("Track the beat (kick-weighted) and warp it onto the grid");
                ui.selectable_value(&mut self.groove, Groove::Hits, "Hits").on_hover_text("Detect individual hits and quantize them to the grid");
            });
            let grid_size = match session.snap {
                Snap::Grid(g) => g,
                Snap::Off => 0.25,
            };
            match self.groove {
                Groove::Beats => {
                    let detected = match &grid {
                        None => "Detecting beats…".to_string(),
                        Some(None) => "No steady beat found".to_string(),
                        Some(Some(g)) => {
                            let (beats, _, bpm) = warp_beats(g, self.tempo_factor, self.downbeat_shift, bpb);
                            format!("{bpm:.2} BPM {} · {} beats", if g.steady { "steady" } else { "varying" }, beats.len())
                        }
                    };
                    ui.label(RichText::new(detected).size(11.0).color(theme::TEXT_DIM));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Tempo").color(theme::TEXT_DIM));
                        for (factor, text) in [(-1, "½×"), (0, "1×"), (1, "2×")] {
                            ui.selectable_value(&mut self.tempo_factor, factor, text).on_hover_text("Fix half- or double-time detection");
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Downbeat").color(theme::TEXT_DIM));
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
                        .add_enabled(matches!(grid, Some(Some(_))), egui::Button::new("Warp to Grid"))
                        .on_hover_text("Stretch the detected beats onto the project grid (the preview shows where they land)")
                        .clicked()
                        && let Some(Some(g)) = &grid
                    {
                        let (beats, down, bpm) = warp_beats(g, self.tempo_factor, self.downbeat_shift, bpb);
                        apply = Some(Apply::Warp(beats, self.align_bars.then_some(down), bpm));
                        label = Some("Warp to Grid");
                    }
                }
                Groove::Hits => {
                    egui::ComboBox::from_id_salt("hit_band").selected_text(self.band.label()).show_ui(ui, |ui| {
                        for band in Band::ALL {
                            ui.selectable_value(&mut self.band, band, band.label());
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Sensitivity").color(theme::TEXT_DIM));
                        ui.add(egui::Slider::new(&mut self.sensitivity, 0.0..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Min gap").color(theme::TEXT_DIM));
                        ui.add(egui::Slider::new(&mut self.gap_ms, 10.0..=500.0).logarithmic(true).suffix(" ms").fixed_decimals(0));
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Strength").color(theme::TEXT_DIM));
                        ui.add(egui::Slider::new(&mut self.strength, 0.0..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
                    });
                    let found = match (&transients, has_audio) {
                        (Some(t), _) => format!("{} hits → {} grid", t.len(), session.snap.label()),
                        (None, true) => "Analysing…".to_string(),
                        (None, false) => "Needs audio".to_string(),
                    };
                    ui.label(RichText::new(found).size(11.0).color(theme::TEXT_DIM));
                    if ui
                        .add_enabled(transients.is_some(), egui::Button::new("Quantize Hits"))
                        .on_hover_text("Move the detected hits toward the grid by the chosen strength")
                        .clicked()
                        && let Some(t) = &transients
                    {
                        apply = Some(Apply::Quantize(t.clone(), grid_size));
                        label = Some("Quantize Audio");
                    }
                }
            }
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.preview, "Preview");
                if ui.add_enabled(!m.markers.is_empty(), egui::Button::new("Reset")).on_hover_text("Remove all stretch markers").clicked() {
                    m.markers.clear();
                    if m.stretch != StretchMode::Off {
                        m.ensure_markers(offset + length, spb);
                    }
                    label = Some("Reset Stretch");
                }
            });
            ui.label(RichText::new(format!("{} stretch markers", m.markers.len())).size(11.0).color(theme::TEXT_DIM));
            ui.label(RichText::new("Drag the waveform to warp. Double-click adds a marker, right-click removes one.").size(10.5).color(theme::TEXT_DIM));
            ui.add_space(4.0);
            widgets::section_label(ui, "Slices & Fades");
            let reversed = m.slices.iter().filter(|s| s.reversed).count();
            ui.label(RichText::new(format!("{} slices{}", m.slices.iter().filter(|s| !s.auto).count(), if reversed > 0 { " · reversed parts" } else { "" })).size(11.0).color(theme::TEXT_DIM));
            ui.label(RichText::new(format!("The slice tool cuts the clip, click a slice to select it, {} reverses it (or the whole clip). Drag the handles above the waveform to move a cut, right-click removes it. Drag the dots along the top for fades at the clip edges and on either side of every cut.", keymap::text(Action::Reverse))).size(10.5).color(theme::TEXT_DIM));
            ui.horizontal(|ui| {
                ui.label(RichText::new("Fade").color(theme::TEXT_DIM));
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
        }

        if let Some(apply) = apply.take()
            && let Some(clip) = project.clip_mut(clip_id)
        {
            let end = clip.offset + clip.length;
            let strength = self.strength as f64;
            clip.retime(spb, |m, origin| match apply {
                Apply::Warp(beats, down, bpm) => m.warp_to_beats(&beats, down, bpm, bpb, origin),
                Apply::Quantize(hits, grid) => {
                    m.quantize(&hits, end, grid, strength, spb, origin);
                }
            });
        }
        let Some(clip) = project.clip(clip_id) else { return };
        let color = clip.tint(project.clip_track(clip_id).map_or(theme::ACCENT, |t| t.color));
        let (start, length, offset) = (clip.start, clip.length, clip.offset);
        if self.clip != Some(clip_id) {
            self.clip = Some(clip_id);
            let (a, b) = clip.visible_content();
            self.axis.px_per_beat = ((wave.width() - 20.0) / ((b - a).max(0.25) + 0.5) as f32).clamp(TimeAxis::MIN_ZOOM, TimeAxis::MAX_ZOOM * 8.0);
            self.axis.scroll = a - 0.25;
            self.drag = None;
            self.segment = None;
            self.cut_drag = None;
            self.fade_drag = None;
        }
        self.axis.left = wave.left();
        axis::wheel(ui, canvas, &mut self.axis, &mut self.scroll);
        let mut vertical = 0.0;
        axis::middle_pan(ui, canvas, &mut self.axis, &mut vertical, &mut self.panning);
        self.axis.px_per_beat = self.axis.px_per_beat.clamp(TimeAxis::MIN_ZOOM, 40000.0);

        let response = ui.interact(Rect::from_min_max(handles.min, wave.max), ui.id().with(("audio_editor", clip_id)), Sense::click_and_drag());
        if response.is_pointer_button_down_on() || response.clicked() {
            session.focus = Focus::Detail;
        }
        let bypass = keymap::active(ui, Action::SnapBypass);
        let pointer = response.interact_pointer_pos().or(response.hover_pos());
        let markers_x = |p: &Project| -> Vec<(u32, f32)> {
            match p.clip(clip_id).map(|c| &c.content) {
                Some(ClipContent::Audio(m) | ClipContent::Video(m)) if m.warped() => m.markers.iter().map(|w| (w.id, self.axis.x(w.beat))).collect(),
                _ => Vec::new(),
            }
        };
        let near = |p: &Project, x: f32| markers_x(p).into_iter().filter(|(_, mx)| (mx - x).abs() <= HIT).min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs())).map(|m| m.0);

        let origin_beat = start - offset;
        let cuts_x = |p: &Project| -> Vec<(f64, f32)> {
            match p.clip(clip_id).map(|c| &c.content) {
                Some(ClipContent::Audio(m) | ClipContent::Video(m)) => m.slices.iter().map(|s| (s.at, self.axis.x(s.at))).collect(),
                _ => Vec::new(),
            }
        };
        let near_cut = |p: &Project, x: f32| cuts_x(p).into_iter().filter(|(_, cx)| (cx - x).abs() <= HIT).min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs())).map(|c| c.0);
        let fade_y = wave.top() + FADE_Y;
        let near_fade = |p: &Project, at: egui::Pos2| -> Option<FadeHandle> {
            let c = p.clip(clip_id)?;
            let rank = |h: FadeHandle, x: f32| {
                let side = match h {
                    FadeHandle::CutIn(_) | FadeHandle::ClipIn => at.x < x,
                    FadeHandle::CutOut(_) | FadeHandle::ClipOut => at.x > x,
                };
                pos2(x, fade_y).distance(at) + if side { 0.5 } else { 0.0 }
            };
            fade_handles(c)
                .into_iter()
                .map(|(h, c)| (h, rank(h, self.axis.x(c))))
                .filter(|(_, d)| *d <= 8.5)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|h| h.0)
        };

        let warp_tool = matches!(session.tool, Tool::Pointer | Tool::Pen);
        if warp_tool
            && response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            self.fade_drag = near_fade(project, origin);
            self.cut_drag = if self.fade_drag.is_none() && handles.contains(origin) { near_cut(project, origin.x) } else { None };
        }
        if response.dragged()
            && let Some(pos) = pointer
        {
            let content = session.snap.apply(origin_beat + self.axis.beat(pos.x), bypass) - origin_beat;
            if let Some(handle) = self.fade_drag
                && let Some(c) = project.clip_mut(clip_id)
            {
                let (first, last) = clip_span(c);
                let length = c.length;
                match handle {
                    FadeHandle::ClipIn => c.fade_in = (content - first).clamp(0.0, length),
                    FadeHandle::ClipOut => c.fade_out = (last - content).clamp(0.0, length),
                    FadeHandle::CutIn(at) | FadeHandle::CutOut(at) => {
                        if let ClipContent::Audio(m) | ClipContent::Video(m) = &mut c.content
                            && let Some(i) = m.slice_index(at)
                        {
                            let prev = if i > 0 { m.slices[i - 1].at } else { first.min(at) };
                            let next = m.slices.get(i + 1).map_or(last.max(at), |s| s.at);
                            let s = &mut m.slices[i];
                            match handle {
                                FadeHandle::CutIn(_) => s.fade_in = (content - at).clamp(0.0, next - at),
                                _ => s.fade_out = (at - content).clamp(0.0, at - prev),
                            }
                        }
                    }
                }
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                label = Some("Fade");
            }
            if let Some(at) = self.cut_drag
                && let Some(ClipContent::Audio(m) | ClipContent::Video(m)) = project.clip_mut(clip_id).map(|c| &mut c.content)
            {
                self.cut_drag = m.move_cut(at, content).or(Some(at));
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                label = Some("Move Slice");
            }
        }
        if warp_tool
            && self.fade_drag.is_none()
            && self.cut_drag.is_none()
            && response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            self.drag = near(project, origin.x);
            if self.drag.is_none()
                && let Some(c) = project.clip_mut(clip_id)
            {
                let end = c.offset + c.length;
                if let ClipContent::Audio(m) | ClipContent::Video(m) = &mut c.content {
                    m.enable_warp(end, spb);
                    let mut beat = self.axis.beat(origin.x);
                    if self.preview
                        && let Some(t) = &transients
                        && let Some(snapped) = t
                            .iter()
                            .map(|t| m.beat_at(*t, spb))
                            .filter(|b| (self.axis.x(*b) - origin.x).abs() <= 8.0)
                            .min_by(|a, b| (a - beat).abs().total_cmp(&(b - beat).abs()))
                    {
                        beat = snapped;
                    }
                    self.drag = m.add_marker(beat, spb).or_else(|| m.markers.iter().find(|w| (w.beat - beat).abs() < 1e-6).map(|w| w.id));
                }
            }
            label = Some("Warp");
        }
        if response.dragged()
            && let (Some(id), Some(pos)) = (self.drag, pointer)
            && let Some(ClipContent::Audio(m) | ClipContent::Video(m)) = project.clip_mut(clip_id).map(|c| &mut c.content)
        {
            let beat = session.snap.apply(self.axis.beat(pos.x), bypass);
            m.move_marker(id, beat);
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            label = Some("Warp");
        }
        if response.drag_stopped() {
            self.drag = None;
            self.cut_drag = None;
            self.fade_drag = None;
        }
        if warp_tool
            && response.clicked()
            && let Some(pos) = pointer
            && !handles.contains(pos)
            && near_fade(project, pos).is_none()
            && let Some(c) = project.clip(clip_id)
        {
            let (a, b) = c.visible_content();
            let at = self.axis.beat(pos.x);
            self.segment = (at >= a && at <= b).then_some(at);
        }
        if warp_tool
            && response.secondary_clicked()
            && let Some(pos) = pointer
            && near(project, pos.x).is_none()
            && let Some(at) = near_cut(project, pos.x)
            && let Some(ClipContent::Audio(m) | ClipContent::Video(m)) = project.clip_mut(clip_id).map(|c| &mut c.content)
            && m.remove_cut(at)
        {
            self.segment = None;
            label = Some("Remove Slice");
        }
        if warp_tool
            && response.double_clicked()
            && let Some(pos) = pointer
            && near(project, pos.x).is_none()
            && let Some(c) = project.clip_mut(clip_id)
        {
            let end = c.offset + c.length;
            if let ClipContent::Audio(m) | ClipContent::Video(m) = &mut c.content {
                m.enable_warp(end, spb);
                m.add_marker(self.axis.beat(pos.x), spb);
                label = Some("Add Stretch Marker");
            }
        }
        if warp_tool
            && response.secondary_clicked()
            && let Some(pos) = pointer
            && let Some(id) = near(project, pos.x)
            && let Some(ClipContent::Audio(m) | ClipContent::Video(m)) = project.clip_mut(clip_id).map(|c| &mut c.content)
            && m.markers.len() > 2
        {
            m.markers.retain(|w| w.id != id);
            label = Some("Remove Stretch Marker");
        }
        if warp_tool
            && self.drag.is_none()
            && let Some(pos) = response.hover_pos()
            && (near(project, pos.x).is_some() || near_fade(project, pos).is_some() || handles.contains(pos) && near_cut(project, pos.x).is_some())
        {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        if let Some(label) = label {
            session.action_label = Some(label.into());
        }
        if let Some(clip) = project.clip(clip_id) {
            axis::click_locate(ui, &response, &self.axis, session, |c| clip.project_beat(c, playhead));
        }
        let track = project.clip_track(clip_id).map(|t| t.id);
        super::time_tools::time_drag(ui, &response, &self.axis, session, start - offset, &mut self.time_anchor, &|_, _| track.into_iter().collect());
        let mut slice_x = None;
        if session.tool == Tool::Slice
            && let Some(pos) = response.hover_pos()
            && let Some(at) = project.clip(clip_id).map(|c| c.project_beat(self.axis.beat(pos.x), playhead))
        {
            let snapped = session.snap.apply(at, bypass);
            slice_x = Some(self.axis.x(self.axis.beat(pos.x) + snapped - at));
            ui.ctx().set_cursor_icon(CursorIcon::Cell);
            let content = self.axis.beat(pos.x) + snapped - at;
            if response.clicked()
                && let Some(ClipContent::Audio(m) | ClipContent::Video(m)) = project.clip_mut(clip_id).map(|c| &mut c.content)
                && m.cut(content, false)
            {
                session.action_label = Some("Slice".into());
            }
        }

        let painter = ui.painter_at(canvas);
        painter.rect_filled(canvas, 0.0, theme::BG);
        let mut region = project.clip(clip_id).and_then(|c| c.loop_region);
        axis::draw_ruler(&painter, ruler, &self.axis, &bars, region.is_none().then_some((offset, offset + length)), true);
        if axis::loop_bar(ui, ruler, &self.axis, &mut region, session.snap, ui.id().with(("clip_loop", clip_id)))
            && let Some(c) = project.clip_mut(clip_id)
        {
            c.loop_region = region;
            session.action_label = Some("Clip Loop".into());
        }
        painter.rect_filled(handles, 0.0, theme::PANEL_DARK);
        axis::draw_grid(&painter, wave, &self.axis, &bars);
        let outside = Color32::from_black_alpha(110);
        let (vs, ve) = region.unwrap_or((offset, offset + length));
        let (cs, ce) = (self.axis.x(vs), self.axis.x(ve));
        painter.rect_filled(Rect::from_min_max(wave.min, pos2(cs.max(wave.left()), wave.bottom())), 0.0, outside);
        painter.rect_filled(Rect::from_min_max(pos2(ce.min(wave.right()), wave.top()), wave.max), 0.0, outside);

        let Some(clip) = project.clip(clip_id) else { return };
        let (ClipContent::Audio(m) | ClipContent::Video(m)) = &clip.content else { return };
        let strip = film.as_ref().map(|_| Rect::from_min_max(wave.min, pos2(wave.right(), wave.top() + 46.0)));
        let wave = match strip {
            Some(s) => Rect::from_min_max(pos2(wave.left(), s.bottom() + 2.0), wave.max),
            None => wave,
        };
        if let (Some(strip), Some((frames, interval, aspect))) = (strip, &film)
            && !frames.is_empty()
        {
            let w = (strip.height() * aspect).max(8.0);
            let mut x = strip.left() - (strip.left() - self.axis.x(offset)).rem_euclid(w);
            while x < strip.right() {
                let source = m.source_of(self.axis.beat(x + w * 0.5), spb);
                if source >= 0.0 {
                    let index = ((source / interval).floor() as usize).min(frames.len() - 1);
                    let r = Rect::from_min_size(pos2(x, strip.top()), vec2(w - 1.0, strip.height()));
                    painter.image(frames[index], r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
                x += w;
            }
        }
        let ink = Color32::from_rgb(
            (color.r() as u16 / 2 + 110) as u8,
            (color.g() as u16 / 2 + 110) as u8,
            (color.b() as u16 / 2 + 110) as u8,
        );
        match &buffer {
            Some(b) => {
                let rate = b.rate as f64;
                let pos_at = |x: f32| m.source_of(self.axis.beat(x), spb) * rate;
                super::preview::paint_samples(&painter, wave.shrink2(vec2(0.0, 6.0)), b, &pos_at, ink);
                if self.preview {
                    let origin = start - offset;
                    let grid_size = match session.snap {
                        Snap::Grid(g) => g,
                        Snap::Off => 0.25,
                    };
                    let marks: Vec<(f64, f64, bool)> = match (self.groove, &grid, &transients) {
                        (Groove::Beats, Some(Some(g)), _) => {
                            let (beats, down, bpm) = warp_beats(g, self.tempo_factor, self.downbeat_shift, bpb);
                            let targets = MediaRef::beat_targets(&beats, self.align_bars.then_some(down), bpm, bpb, origin);
                            beats
                                .iter()
                                .zip(targets)
                                .enumerate()
                                .map(|(k, (t, target))| (m.beat_at(*t, spb), target, (k + down) % bpb.max(1) as usize == 0))
                                .collect()
                        }
                        (Groove::Hits, _, Some(t)) => t.iter().map(|t| (m.beat_at(*t, spb), m.quantize_target(*t, grid_size, self.strength as f64, spb, origin), false)).collect(),
                        _ => Vec::new(),
                    };
                    let tick = match self.groove {
                        Groove::Beats => theme::ACCENT,
                        Groove::Hits => theme::CLIP_LOOP,
                    };
                    let lane = wave.bottom() - 10.0;
                    for (now, target, strong) in marks {
                        let (x, tx) = (self.axis.x(now), self.axis.x(target));
                        if x.max(tx) < wave.left() || x.min(tx) > wave.right() {
                            continue;
                        }
                        let alpha = if strong { 0.9 } else { 0.45 };
                        painter.line_segment([pos2(x, wave.top()), pos2(x, lane)], Stroke::new(if strong { 1.5 } else { 1.0 }, tick.gamma_multiply(alpha)));
                        if (tx - x).abs() > 1.5 {
                            painter.line_segment([pos2(x, lane), pos2(tx, lane + 6.0)], Stroke::new(1.0, tick.gamma_multiply(alpha)));
                        }
                        painter.circle_filled(pos2(tx, lane + 6.0), 2.0, tick.gamma_multiply(alpha));
                    }
                }
            }
            None => {
                let text = if !has_audio {
                    "No audio stream (stretch markers still apply to the picture)".to_string()
                } else {
                    error.clone().unwrap_or_else(|| if path.is_some() { "Decoding…".into() } else { "No media".into() })
                };
                painter.text(wave.center(), Align2::CENTER_CENTER, text, FontId::proportional(12.0), theme::TEXT_DIM);
            }
        }
        let view = (self.axis.beat(canvas.left()), self.axis.beat(canvas.right()));
        super::slices::paint_segments(&painter, wave, m, view.0, view.1, &|c| self.axis.x(c), ink.gamma_multiply(0.9));
        if let Some((a, b)) = self.segment.filter(|_| self.clip == Some(clip_id)).map(|at| {
            let (va, vb) = clip.visible_content();
            m.segment_around(at, va, vb)
        }) {
            let r = Rect::from_x_y_ranges(self.axis.x(a)..=self.axis.x(b), wave.y_range());
            painter.rect_filled(r, 0.0, theme::SELECT.gamma_multiply(0.08));
            painter.rect_stroke(r, 0.0, Stroke::new(1.0, theme::SELECT.gamma_multiply(0.7)), egui::StrokeKind::Inside);
        }
        for cut in &m.slices {
            let x = self.axis.x(cut.at);
            if x < canvas.left() - 8.0 || x > canvas.right() + 8.0 {
                continue;
            }
            let active = self.cut_drag.is_some_and(|c| (c - cut.at).abs() < 1e-6);
            let r = Rect::from_center_size(pos2(x, handles.center().y), vec2(5.0, handles.height() - 4.0));
            painter.rect_filled(r, 1.0, if active { theme::SELECT } else { ink });
        }
        let (first, last) = clip_span(clip);
        super::slices::paint_fades(&painter, wave, clip, &|b| self.axis.x(first + b - clip.start), &|b| self.axis.x(last - (clip.end() - b)), ink);
        let hot = self.fade_drag.or_else(|| response.hover_pos().and_then(|h| near_fade(project, h)));
        for (handle, c) in fade_handles(clip) {
            let p = pos2(self.axis.x(c), fade_y);
            let lit = hot == Some(handle);
            let r = if lit { 5.0 } else { 3.5 };
            painter.circle_filled(p, r, if lit { theme::SELECT } else { ink });
            painter.circle_stroke(p, r, Stroke::new(1.0, theme::BG));
        }
        if m.warped() {
            for w in &m.markers {
                let x = self.axis.x(w.beat);
                if x < canvas.left() - 8.0 || x > canvas.right() + 8.0 {
                    continue;
                }
                let active = self.drag == Some(w.id);
                let c = if active { theme::SELECT } else { theme::MUTE };
                painter.line_segment([pos2(x, handles.top()), pos2(x, wave.bottom())], Stroke::new(if active { 1.5 } else { 1.0 }, c.gamma_multiply(0.8)));
                painter.add(Shape::convex_polygon(
                    vec![pos2(x - 5.0, handles.top() + 1.0), pos2(x + 5.0, handles.top() + 1.0), pos2(x, handles.bottom() - 1.0)],
                    c,
                    Stroke::NONE,
                ));
            }
        }
        if track.is_some_and(|t| session.selection.time_tracks.contains(&t)) {
            super::time_tools::paint_band(&painter, Rect::from_min_max(handles.min, wave.max), &self.axis, session.selection.time, start - offset);
        }
        if let Some(x) = slice_x {
            super::time_tools::paint_slice(&painter, x, handles.top(), wave.bottom());
        }
        if playhead >= start && playhead <= start + length {
            axis::draw_playhead(&painter, Rect::from_min_max(handles.min, wave.max), &self.axis, clip.content_at(playhead - start));
        }
        painter.text(
            pos2(wave.left() + 6.0, wave.top() + 4.0),
            Align2::LEFT_TOP,
            if m.warped() { m.stretch.label() } else { "Unwarped" },
            FontId::proportional(10.5),
            theme::TEXT_DIM,
        );
    }
}
