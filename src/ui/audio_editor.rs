use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2,
};

use super::fades::{self, Handle};
use super::gain_drag::GainDrag;
use super::slip_drag::SlipDrag;
use super::axis::{self, TimeAxis};
use super::clip_editor::{Span, shade_outside, spans};
use super::{theme, widgets};
use crate::syllables;
use crate::audio_data::{AudioBuffer, Band, BeatGrid};
use crate::keymap::{self, Action};
use crate::media_cache::{Flow, MediaCache};
use crate::model::{gain, Clip, ClipContent, MediaRef, PictureMode, Project, StretchMode, Uid};
use crate::session::{Focus, Session, Snap, Tool};

pub const CONTROLS_W: f32 = 240.0;
const HEADER_H: f32 = 14.0;
const HANDLE_H: f32 = 14.0;
/// Tall enough for fade dots along its top, crossfade diamonds along its bottom and the edges
/// between them to grab.
const STRIP_H: f32 = 22.0;
const HIT: f32 = 6.0;

fn within(s: &Span, content: f64) -> bool {
    content >= s.start - s.shift - 1e-9 && content <= s.end - s.shift + 1e-9
}

/// The handle drawn closest to `x`, if it is within reach.
fn nearest<T>(found: Vec<(f32, T)>, x: f32) -> Option<T> {
    found.into_iter().filter(|f| (f.0 - x).abs() <= HIT).min_by(|a, b| (a.0 - x).abs().total_cmp(&(b.0 - x).abs())).map(|f| f.1)
}

/// Where the clip's fade handles show: at its own edges or, looped, at its loop's in each pass there is
/// room for them in. A slice's own fades, away from those edges, are in the strip.
fn fade_points(clip: &Clip, spans: &[Span], axis: &TimeAxis) -> Vec<(Handle, f64, f64)> {
    let ((fin, fout), (a, b)) = (clip.fades(), clip.visible_content());
    if spans.len() > 1 && axis.x(b) - axis.x(a) < HIT * 4.0 {
        return Vec::new();
    }
    let handles = [(Handle::In, a + fin), (Handle::Out, b - fout)];
    spans.iter().flat_map(|s| handles.into_iter().filter(|(_, c)| within(s, *c)).map(|(handle, c)| (handle, c, s.shift))).collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Groove {
    Beats,
    Hits,
    /// Of a voice, each where its vowel starts.
    Syllables,
}

enum Apply {
    Warp(Vec<f64>, Option<usize>, f64),
    Quantize(Arc<Vec<f64>>, f64),
    /// Stretches the whole file from this tempo to the song's, or stops stretching it.
    Stretch(Option<f64>),
    /// Takes the stretched file to be at this tempo, the clip growing or shrinking from its start.
    Tempo(f64),
}

/// What hits were picked by: the file, the band or the syllables of a voice, how sensitively and how far apart.
type HitsKey = (PathBuf, Option<Band>, u32, u32);

/// How hits, or syllables, are picked.
#[derive(Clone, Copy)]
struct Picking {
    sensitivity: f32,
    gap_ms: f32,
}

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
    /// What its content is laid out on: through the swing when it is on the grid.
    axis: TimeAxis,
}

pub struct AudioEditor {
    pub focus: Option<Uid>,
    pub move_from: Option<Uid>,
    preview: bool,
    strength: f32,
    groove: Groove,
    band: Band,
    by_hits: Picking,
    by_syllables: Picking,
    tempo_factor: i32,
    downbeat_shift: i32,
    align_bars: bool,
    hits: Option<(HitsKey, Arc<Vec<f64>>)>,
    /// The warp marker dragged: its clip, id, the pass it was grabbed in, and the slice it shows in
    /// there.
    marker: Option<(Uid, u32, f64, Option<u32>)>,
    strip: super::slices::Strip,
    fade_drag: Option<(Uid, Handle, f64)>,
    gain: Option<GainDrag>,
    slip: Option<SlipDrag>,
    moving: Option<(Uid, f64)>,
    /// What the lane snaps to as it last showed, for warping to its grid.
    snap: Snap,
    takes: super::takes_lane::TakesLane,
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
    let bar = axis::loop_steps(ui, session, project);
    widgets::table_in(ui, ("animation_controls", clip_id), rect, |table| {
        let Some(clip) = project.clip_mut(clip_id) else { return };
        widgets::List::new("rows").show(table, |table| {
            close = panel_heading(table, "Animation clip", closable);
            if closable {
                table.text("Name", &clip.name);
            }
            let ClipContent::Animation(drawing) = &clip.content else { return };
            table.text("Frames", drawing.frames.len().to_string());
            let mut looped = clip.loop_region.is_some();
            if table.switch("Loop", &mut looped).changed() {
                clip.set_looping(looped, bar);
                label = Some("Clip Loop");
            }
            table.heading("Warp");
            let ClipContent::Animation(drawing) = &mut clip.content else { return };
            table.row("Markers", |ui| {
                let some = !drawing.markers.is_empty();
                if widgets::at_end(ui, |ui| ui.add_enabled_ui(some, |ui| widgets::segment(ui, false, "Reset")).inner.on_hover_text("Remove every warp marker: the frames come where they were drawn").clicked()) {
                    drawing.markers.clear();
                    label = Some("Reset Warp");
                }
                widgets::note_cell(ui, drawing.markers.len().to_string());
            });
            let changed = fade_rows(table, clip);
            if changed.set(clip) {
                label = Some("Fade");
            }
        });
    });
    if let Some(label) = label {
        session.action_label = Some(label.into());
    }
    close
}

/// The panel's first row: what it is, and a cross that closes it when it can be.
fn panel_heading(table: &mut widgets::Table<'_>, text: &str, closable: bool) -> bool {
    let mut close = false;
    table.title_with(text, "", |ui| close = closable && widgets::segment(ui, false, "×").on_hover_text("Close the clip settings").clicked());
    close
}

/// What a clip's fades were changed to: those of what it plays, and those at its ends.
#[derive(Default)]
struct Fades {
    pass: [Option<f64>; 2],
    ends: [Option<f64>; 2],
}

impl Fades {
    /// Sets them. Says whether there were any.
    fn set(&self, clip: &mut Clip) -> bool {
        clip.set_fades(self.pass[0], self.pass[1]);
        clip.set_end_fades(self.ends[0], self.ends[1]);
        self.pass.iter().chain(&self.ends).any(Option::is_some)
    }
}

/// A clip's fades, in beats, each a row: in and out, and where it is looped those of each pass and
/// those at the clip's ends apart. Gives what each was changed to.
fn fade_rows(table: &mut widgets::Table<'_>, clip: &Clip) -> Fades {
    table.heading("Fades");
    let mut rows = |names: [&str; 2], fades: (f64, f64), length: f64| {
        [(names[0], fades.0, length - fades.1), (names[1], fades.1, length - fades.0)].map(|(name, mut fade, most)| {
            let changed = table.row(name, |ui| widgets::fill(ui, egui::DragValue::new(&mut fade).range(0.0..=most).speed(0.01).fixed_decimals(2).suffix(" beats")).changed());
            changed.then_some(fade)
        })
    };
    let (a, b) = clip.visible_content();
    if clip.active_loop().is_none() {
        return Fades { pass: rows(["Fade in", "Fade out"], clip.fades(), b - a), ..Default::default() };
    }
    let pass = rows(["Loop fade in", "Loop fade out"], clip.fades(), b - a);
    Fades { pass, ends: rows(["Clip fade in", "Clip fade out"], clip.end_fades(), clip.length) }
}

/// A warped clip's markers in span `s`, `active` the one being dragged.
/// Where `p` of a clip's original shows in span `s`: in each slice playing it, as heard, with
/// the slice.
fn heard_in(clip: &Clip, s: &Span, p: f64) -> Vec<(f64, Option<u32>)> {
    clip.content.slices().heard_at(p).into_iter().filter(|(c, _)| within(s, *c)).collect()
}

/// The beat of a clip's original heard at `c` of its content, through the slice `slice` (where a
/// marker shown in it is dragged), or the slice there.
fn original_at(clip: &Clip, c: f64, slice: Option<u32>) -> Option<f64> {
    let slices = clip.content.slices();
    match slice.and_then(|id| slices.get(id)) {
        Some(s) => Some(s.play(c)),
        None => slices.play(c),
    }
}

/// A clip's warp markers as heard: in every slice playing their moment.
fn paint_markers(painter: &egui::Painter, handles: Rect, wave: Rect, clip: &Clip, s: &Span, local: &TimeAxis, active: Option<u32>) {
    for (w, c) in clip.content.warp_markers().unwrap_or_default().iter().flat_map(|w| heard_in(clip, s, w.beat).into_iter().map(move |(c, _)| (w, c))) {
        let x = local.x_written(c);
        let active = active == Some(w.id);
        let c = if active { theme::select() } else { theme::mute() };
        painter.line_segment([pos2(x, handles.top()), pos2(x, wave.bottom())], Stroke::new(if active { 1.5_f32 } else { 1.0_f32 }, c.gamma_multiply(0.8)));
        painter.add(Shape::convex_polygon(vec![pos2(x - 5.0, handles.top() + 1.0), pos2(x + 5.0, handles.top() + 1.0), pos2(x, handles.bottom() - 1.0)], c, Stroke::NONE));
    }
}
/// A clip's fades over the lane and their handles, `hot` the one under the pointer or dragged.
#[allow(clippy::too_many_arguments)]
fn paint_fades(painter: &egui::Painter, wave: Rect, clip: &Clip, spans: &[Span], hot: Option<(Uid, Handle, f64)>, ink: Color32, axis: &TimeAxis, fade_y: f32, single: bool) {
    for s in spans {
        let part = Rect::from_x_y_ranges(axis.x(s.start).max(wave.left())..=axis.x(s.end).min(wave.right()), wave.y_range());
        fades::paint(painter, part, clip, &|c| axis.x(c + s.shift), ink);
        if !single {
            fades::paint_ends(painter, part, clip, &|beat| axis.x(beat), ink);
        }
    }
    for (handle, c, shift) in fade_points(clip, spans, axis) {
        let p = pos2(axis.x(c + shift), fade_y);
        let lit = hot.is_some_and(|h| h.0 == clip.id && h.1 == handle && (h.2 - shift).abs() < 1e-9);
        handle.paint(painter, p, lit, ink);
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
            by_hits: Picking { sensitivity: 0.5, gap_ms: 50.0 },
            by_syllables: Picking { sensitivity: syllables::SENSITIVITY, gap_ms: syllables::MIN_GAP as f32 * 1000.0 },
            tempo_factor: 0,
            downbeat_shift: 0,
            align_bars: true,
            hits: None,
            marker: None,
            strip: Default::default(),
            fade_drag: None,
            gain: None,
            slip: None,
            moving: None,
            snap: Snap::Off,
            takes: Default::default(),
        }
    }
}

impl AudioEditor {
    pub fn reset(&mut self) {
        self.gain = None;
        self.slip = None;
        self.marker = None;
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
        let sung = self.groove == Groove::Syllables;
        let Picking { sensitivity, gap_ms } = if sung { self.by_syllables } else { self.by_hits };
        let transients = path.as_ref().filter(|_| has_audio).zip(buffer.as_ref()).and_then(|(p, b)| {
            let key = (p.clone(), (!sung).then_some(self.band), sensitivity.to_bits(), gap_ms.to_bits());
            if let Some((_, hits)) = self.hits.as_ref().filter(|(k, _)| *k == key) {
                return Some(hits.clone());
            }
            let gap = gap_ms as f64 / 1000.0;
            let hits = if sung { media.voice(p)?.syllables(sensitivity, gap) } else { crate::audio_data::pick_onsets(media.onset_curves(p)?.as_ref(), b, self.band, sensitivity, gap) };
            let hits = Arc::new(hits);
            self.hits = Some((key, hits.clone()));
            Some(hits)
        });
        let grid = if has_audio { path.as_deref().and_then(|p| media.beat_grid(p)) } else { Some(None) };
        let error = path.as_deref().and_then(|p| media.audio_error(p));
        Some(Analysis { clip: id, animation: false, video, has_audio, buffer, error, flow, grid, transients })
    }

    /// A clip's picked slices, outlined over the lane.
    fn paint_picked(painter: &egui::Painter, session: &Session, clip: &Clip, s: &Span, local: &TimeAxis, wave: Rect) {
        let Some((_, ids)) = session.slices.as_ref().filter(|p| p.0 == clip.id) else { return };
        for slice in clip.content.slices().iter().filter(|x| ids.contains(&x.id)) {
            let (a, b) = (slice.start.max(s.start - s.shift), slice.end().min(s.end - s.shift));
            if b <= a {
                continue;
            }
            let r = Rect::from_x_y_ranges(local.x_written(a)..=local.x_written(b), wave.y_range());
            painter.rect_filled(r, 0.0, theme::select().gamma_multiply(0.08));
            painter.rect_stroke(r, 0.0, Stroke::new(1.0_f32, theme::select().gamma_multiply(0.7)), egui::StrokeKind::Inside);
        }
    }

    /// The settings panel for the focused clip; returns true when the user closes it.
    pub fn controls(&mut self, ui: &mut Ui, rect: Rect, project: &mut Project, session: &mut Session, a: &Analysis, closable: bool) -> bool {
        if a.animation {
            return animation_controls(ui, rect, project, session, a.clip, closable);
        }
        let spb = project.seconds_per_beat();
        let project_tempo = project.tempo;
        let (bpb, bar) = (project.beats_per_bar, axis::loop_steps(ui, session, project));
        let clip_id = a.clip;
        let video = a.video;
        let mut label = None;
        let mut apply: Option<Apply> = None;
        let mut close = false;
        let picked = session.slices.as_ref().filter(|(c, _)| *c == clip_id).map(|(_, ids)| ids);
        widgets::table_in(ui, ("audio_controls", clip_id), rect, |table| {
            let Some(clip) = project.clip_mut(clip_id) else { return };
            let clip_name = clip.name.clone();
            let before = clip.clone();
            let mut changed = Fades::default();
            let mut looped = clip.loop_region.is_some();
            let (ClipContent::Audio(m) | ClipContent::Video(m)) = &mut clip.content else { return };
            widgets::List::new("rows").show(table, |table| {
                close = panel_heading(table, if video { "Video clip" } else { "Audio clip" }, closable);
                if closable {
                    table.text("Name", clip_name);
                }
                let name = m.path.as_ref().and_then(|p| p.file_name()).map_or("No file".into(), |n| n.to_string_lossy().into_owned());
                table.text("File", name);
                match (&a.buffer, &a.error) {
                    (Some(b), _) => table.text("Audio", format!("{} Hz · {}", b.rate, axis::format_time(b.duration()))),
                    (None, _) if !a.has_audio => table.text("Audio", "No audio"),
                    (None, Some(e)) => table.row("Audio", |ui| widgets::warning_cell(ui, e)),
                    _ => table.text("Audio", "Decoding…"),
                };
                let mut db = gain::db(m.gain);
                if table.row("Gain", |ui| widgets::gain_cell(ui, &mut db)).changed() {
                    m.gain = gain::of_db(db);
                    label = Some("Clip Gain");
                }
                // The slices picked, all by as much as the first.
                if let Some(ids) = picked
                    && let Some(was) = m.slices.iter().find(|s| ids.contains(&s.id)).map(|s| gain::db(s.gain))
                {
                    let mut db = was;
                    if table.row("Slice gain", |ui| widgets::gain_cell(ui, &mut db)).changed() {
                        for id in ids {
                            let now = m.slices.get(*id).map_or(was, |s| gain::db(s.gain));
                            m.slices.set_gain(*id, gain::of_db(now + db - was));
                        }
                        label = Some("Slice Gain");
                    }
                }
                if table.switch("Loop", &mut looped).changed() {
                    label = Some("Clip Loop");
                }

                table.heading("Stretch");
                let modes: Vec<&str> = StretchMode::ALL.iter().map(|m| m.label()).collect();
                if let Some(i) = table.choices(&modes, StretchMode::ALL.iter().position(|x| *x == m.stretch))
                    && m.stretch != StretchMode::ALL[i]
                {
                    m.stretch = StretchMode::ALL[i];
                    label = Some("Stretch Mode");
                }
                if m.warped() {
                    table.row("Timing", |ui| {
                        if widgets::at_end(ui, |ui| widgets::segment(ui, false, "Reset").on_hover_text("Remove every warp marker: back to the stretch").clicked()) {
                            m.markers.clear();
                            label = Some("Reset Warp");
                        }
                        widgets::note_cell(ui, "Warped");
                    });
                } else if let Some(mut tempo) = m.tempo.filter(|_| m.stretched()) {
                    table.row("File tempo", |ui| {
                        if widgets::at_end(ui, |ui| widgets::segment(ui, false, "Unstretch").on_hover_text("Play the file as it is").clicked()) {
                            apply = Some(Apply::Stretch(None));
                            label = Some("Unstretch");
                        }
                        if widgets::fill(ui, egui::DragValue::new(&mut tempo).range(20.0..=400.0).speed(0.05).fixed_decimals(2).suffix(" BPM")).on_hover_text("The tempo the file is played from").changed() {
                            apply = Some(Apply::Tempo(tempo));
                            label = Some("Stretch Tempo");
                        }
                    });
                } else {
                    let found = match &a.grid {
                        Some(Some(g)) => Some(warp_beats(g, self.tempo_factor, self.downbeat_shift, bpb).2),
                        _ => None,
                    };
                    if table.button("Stretch to Song", found.is_some() && m.stretch != StretchMode::Off).on_hover_text("Play the whole file at the song's tempo, from the tempo found in it").clicked()
                        && let Some(bpm) = found
                    {
                        let duration = a.buffer.as_ref().map_or(0.0, |b| b.duration());
                        apply = Some(Apply::Stretch(Some(crate::model::fit_tempo(bpm, duration, project_tempo))));
                        label = Some("Stretch to Song");
                    }
                }

                if video {
                    table.heading("Picture");
                    let modes: Vec<&str> = PictureMode::ALL.iter().map(|m| m.label()).collect();
                    if let Some(i) = table.choices(&modes, PictureMode::ALL.iter().position(|x| *x == m.picture))
                        && m.picture != PictureMode::ALL[i]
                    {
                        m.picture = PictureMode::ALL[i];
                        label = Some("Picture Mode");
                    }
                    match &a.flow {
                        Some(Flow::Rendering(p)) => {
                            table.text("Flow", format!("Rendering {:.0}%", p * 100.0));
                            table.ui().ctx().request_repaint_after(std::time::Duration::from_millis(250));
                        }
                        Some(Flow::Ready(_)) => {
                            table.text("Flow", "Ready");
                        }
                        Some(Flow::Failed(e)) => {
                            table.row("Flow", |ui| widgets::warning_cell(ui, e.to_string()));
                        }
                        None => {}
                    }
                }

                table.heading("Groove");
                let current = match self.groove {
                    Groove::Beats => 0,
                    Groove::Hits => 1,
                    Groove::Syllables => 2,
                };
                if let Some(i) = table.choices(&["Beats", "Hits", "Syllables"], Some(current)) {
                    self.groove = [Groove::Beats, Groove::Hits, Groove::Syllables][i];
                }
                let grid_size = match self.snap {
                    Snap::Grid(g) => g,
                    Snap::Off => 0.25,
                };
                match self.groove {
                    Groove::Beats => {
                        let detected = match &a.grid {
                            None => "Detecting…".to_string(),
                            Some(None) => "No steady beat".to_string(),
                            Some(Some(g)) => {
                                let (beats, _, bpm) = warp_beats(g, self.tempo_factor, self.downbeat_shift, bpb);
                                format!("{bpm:.2} BPM {} · {} beats", if g.steady { "steady" } else { "varying" }, beats.len())
                            }
                        };
                        table.text("Found", detected);
                        table.row("Tempo", |ui| {
                            for (factor, text) in [(-1, "½×"), (0, "1×"), (1, "2×")] {
                                if widgets::segment(ui, self.tempo_factor == factor, text).on_hover_text("Fix half- or double-time detection").clicked() {
                                    self.tempo_factor = factor;
                                }
                            }
                        });
                        table.row("Downbeat", |ui| {
                            if widgets::segment(ui, false, "◀").clicked() {
                                self.downbeat_shift -= 1;
                            }
                            widgets::readout_cell(ui, format!("{:+}", self.downbeat_shift));
                            if widgets::segment(ui, false, "▶").clicked() {
                                self.downbeat_shift += 1;
                            }
                        });
                        table.switch("Align to bar", &mut self.align_bars);
                        if table.button("Warp to Grid", matches!(a.grid, Some(Some(_)))).on_hover_text("Stretch the detected beats onto the song's grid").clicked()
                            && let Some(Some(g)) = &a.grid
                        {
                            let (beats, down, bpm) = warp_beats(g, self.tempo_factor, self.downbeat_shift, bpb);
                            apply = Some(Apply::Warp(beats, self.align_bars.then_some(down), bpm));
                            label = Some("Warp to Grid");
                        }
                    }
                    Groove::Hits | Groove::Syllables => {
                        let sung = self.groove == Groove::Syllables;
                        if !sung {
                            table.row("Band", |ui| {
                                widgets::Dropdown::new("hit_band").picks_on_enter().show_value(ui, &mut self.band, Band::ALL.map(|b| (b, b.label())));
                            });
                        }
                        let picking = if sung { &mut self.by_syllables } else { &mut self.by_hits };
                        table.row("Sensitivity", |ui| widgets::fill_slider(ui, egui::Slider::new(&mut picking.sensitivity, 0.0..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0))));
                        table.row("Min gap", |ui| widgets::fill_slider(ui, egui::Slider::new(&mut picking.gap_ms, 10.0..=500.0).logarithmic(true).suffix(" ms").fixed_decimals(0)));
                        table.row("Strength", |ui| widgets::fill_slider(ui, egui::Slider::new(&mut self.strength, 0.0..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0))));
                        let found = match (&a.transients, a.has_audio) {
                            (Some(t), _) => format!("{} {} → {} grid", t.len(), if sung { "syllables" } else { "hits" }, self.snap.label()),
                            (None, true) => "Analysing…".to_string(),
                            (None, false) => "Needs audio".to_string(),
                        };
                        table.text("Found", found);
                        if table.button(if sung { "Quantize Syllables" } else { "Quantize Hits" }, a.transients.is_some()).on_hover_text(if sung { "Move the syllables found toward the grid by the strength, each by where its vowel starts" } else { "Move the detected hits toward the grid by the strength" }).clicked()
                            && let Some(t) = &a.transients
                        {
                            apply = Some(Apply::Quantize(t.clone(), grid_size));
                            label = Some("Quantize Audio");
                        }
                    }
                }
                table.switch("Preview", &mut self.preview);
                table.row("Markers", |ui| {
                    let some = !m.markers.is_empty();
                    if widgets::at_end(ui, |ui| ui.add_enabled_ui(some, |ui| widgets::segment(ui, false, "Reset")).inner.on_hover_text("Remove every warp marker").clicked()) {
                        m.markers.clear();
                        label = Some("Reset Warp");
                    }
                    widgets::note_cell(ui, m.markers.len().to_string());
                });

                table.heading("Slices");
                let reversed = m.slices.iter().filter(|s| s.reversed).count();
                let count = if m.slices.is_empty() { "None".to_string() } else { format!("{}{}", m.slices.len(), if reversed > 0 { " · some reversed" } else { "" }) };
                table.row("Slices", |ui| {
                    let some = !m.slices.is_empty();
                    if widgets::at_end(ui, |ui| ui.add_enabled_ui(some, |ui| widgets::segment(ui, false, "Unslice")).inner.on_hover_text("Take every slice away: the clip plays its original as it is").clicked()) {
                        m.slices.clear();
                        label = Some("Clear Slices");
                    }
                    widgets::note_cell(ui, count);
                });
                changed = fade_rows(table, &before);
            });
            if looped != clip.loop_region.is_some() {
                clip.set_looping(looped, bar);
            }
            if changed.set(clip) {
                label = Some("Fade");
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
            (Groove::Hits | Groove::Syllables, _, Some(t)) => t.iter().map(|t| (m.beat_at(*t, spb), m.quantize_target(*t, grid_size, self.strength as f64, spb, origin), false)).collect(),
            _ => Vec::new(),
        }
    }

    /// The takes an audio clip is comped from, in clip mode: its own file first, then each take
    /// laid over it, each drawn where its content is and lit where the comp picks it.
    #[allow(clippy::too_many_arguments)]
    pub fn takes_panel(&mut self, ui: &mut Ui, rect: Rect, project: &mut Project, session: &mut Session, media: &mut MediaCache, id: Uid, axis: &TimeAxis) {
        let spb = project.seconds_per_beat();
        let snap = session.grid.snap(axis.px_per_beat);
        let bypass = keymap::active(ui, Action::SnapBypass);
        let track_color = project.clip_track(id).map_or(theme::accent(), |t| t.color);
        let Some(clip) = project.clip(id) else { return };
        let ClipContent::Audio(m) = &clip.content else { return };
        let color = clip.tint(track_color);
        let Some(span) = spans(clip, true).first().copied() else { return };
        let local = axis.for_clip(clip).shifted(span.shift);
        let range = (clip.offset, clip.offset + clip.length);
        let buffers = super::arranger::audio_of(media, m);
        let rows: Vec<u32> = std::iter::once(0).chain(m.takes.iter().map(|t| t.id)).collect();
        let paint = |painter: &egui::Painter, lane: Rect, take: u32, segments: &[(f64, f64)]| {
            let Some((_, buffer)) = buffers.iter().find(|(t, _)| *t == take) else { return };
            let shift = m.take_file(take).map_or(0.0, |(_, s)| s);
            let rate = buffer.rate as f64;
            let at = |x: f32| vec![((m.source_at(local.written(x), spb) + shift) * rate, 1.0)];
            super::preview::paint_mix(painter, lane.shrink2(vec2(0.0, 1.0)), buffer, &at, theme::text_dim().gamma_multiply(0.6));
            for &(a, b) in segments {
                let lit = Rect::from_x_y_ranges(local.x_written(a)..=local.x_written(b), lane.y_range()).intersect(painter.clip_rect());
                if lit.width() > 0.0 {
                    super::preview::paint_mix(&painter.with_clip_rect(lit), lane.shrink2(vec2(0.0, 1.0)), buffer, &at, color);
                }
            }
        };
        let picked = self.takes.show(ui, rect, &rows, &m.comp, color, snap, bypass, range, &local, &paint);
        if let Some((take, a, b)) = picked
            && let Some(ClipContent::Audio(m)) = project.clip_mut(id).map(|c| &mut c.content)
        {
            m.comp_range(take, a, b);
            session.action_label = Some("Comp Takes".into());
        }
    }

    /// The takes an audio clip has, its own file counted: none when it isn't comped.
    pub fn take_count(project: &Project, id: Uid) -> usize {
        match project.clip(id).map(|c| &c.content) {
            Some(ClipContent::Audio(m)) if !m.takes.is_empty() => m.takes.len() + 1,
            _ => 0,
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
        let snap = session.grid.snap(axis.px_per_beat);
        self.snap = snap;
        let spb = project.seconds_per_beat();
        let bpb = project.beats_per_bar;
        let time = axis::SongTime::of(project);
        let playhead = ids.first().filter(|_| single).map_or(session.transport.playhead, |id| session.playhead_in(project, *id));
        let bypass = keymap::active(ui, Action::SnapBypass);
        let header_h = if single { 0.0 } else if collapsed { canvas.height() - 1.0 } else { HEADER_H };
        let header = Rect::from_min_max(canvas.min, pos2(canvas.right(), canvas.top() + header_h));
        let handles = Rect::from_min_max(pos2(canvas.left(), header.bottom()), pos2(canvas.right(), (header.bottom() + HANDLE_H).min(canvas.bottom())));
        // A sliced clip's slices get a strip of their own under the handles.
        let sliced = !collapsed && ids.iter().any(|id| project.clip(*id).is_some_and(|c| c.kind() != crate::model::ClipKind::Midi && !c.content.slices().is_empty()));
        let strip = Rect::from_min_max(pos2(canvas.left(), handles.bottom()), pos2(canvas.right(), (handles.bottom() + if sliced { STRIP_H } else { 0.0 }).min(canvas.bottom())));
        let wave = Rect::from_min_max(pos2(canvas.left(), strip.bottom()), pos2(canvas.right(), (canvas.bottom() - 1.0).max(strip.bottom())));
        let fade_y = wave.top() + fades::TOP;

        let track_color = project.track(track_id).map_or(theme::accent(), |t| t.color);
        let items: Vec<Item> = ids
            .iter()
            .filter_map(|id| {
                let c = project.clip(*id)?;
                (c.kind() != crate::model::ClipKind::Midi).then(|| Item { id: *id, start: c.start, end: c.end(), color: c.tint(track_color), name: c.name.clone(), spans: spans(c, single), axis: axis.for_clip(c) })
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
        let near_marker = |p: &Project, x: f32| -> Option<(Uid, u32, f64, Option<u32>)> {
            let mut found = Vec::new();
            for it in &items {
                let Some(clip) = p.clip(it.id) else { continue };
                let Some(markers) = clip.content.warp_markers() else { continue };
                for s in &it.spans {
                    for w in markers {
                        found.extend(heard_in(clip, s, w.beat).into_iter().map(|(c, slice)| (it.axis.x_written(c + s.shift), (it.id, w.id, s.shift, slice))));
                    }
                }
            }
            nearest(found, x)
        };
        let near_fade = |p: &Project, at: Pos2| -> Option<(Uid, Handle, f64)> {
            items
                .iter()
                .filter_map(|it| p.clip(it.id).map(|c| (it, c)))
                .flat_map(|(it, c)| fade_points(c, &it.spans, axis).into_iter().filter_map(move |(h, c, shift)| Some((it.id, h, shift, h.reach(pos2(axis.x(c + shift), fade_y), at)?))))
                .min_by(|a, b| a.3.total_cmp(&b.3))
                .map(|f| (f.0, f.1, f.2))
        };

        let response = ui.interact(canvas, ui.id().with(("media_lane", track_id)), Sense::click_and_drag());
        super::widgets::name_area(&response, "Audio and video clips");
        if response.is_pointer_button_down_on() || response.clicked() {
            session.focus = Focus::Editor;
        }
        let mut label: Option<&'static str> = None;
        if let Some(b) = axis::click_beat(ui, &response, axis, session) {
            match unrolled {
                Some((id, _)) => session.locate_in(project, id, to_song(project, b)),
                None => session.transport.locate(b.max(0.0)),
            }
        }
        super::time_tools::time_drag(ui, &response, axis, session, 0.0, time_anchor, tracks_in);

        let mut slice_x = None;
        if session.tool == Tool::Slice
            && !collapsed
            && let Some(pos) = response.hover_pos()
            && let Some((i, s)) = hit(pos.x)
        {
            let grid = &items[i].axis;
            let beat = grid.written(pos.x);
            let song = to_song(project, beat);
            let content = beat - s.shift + snap.apply(song, bypass) - song;
            slice_x = Some(grid.x_written(content + s.shift));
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
                    if project.clip_mut(id).is_some_and(|clip| clip.cut_slice(c)) {
                        label = Some("Slice");
                    }
                }
            }
        }

        let editing = session.tool == Tool::Pointer || session.tool.draws();
        if editing
            && response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            let target = hit(origin.x);
            let gesture = keymap::gesture_held(ui, &[Action::ClipGain, Action::Slip]);
            if gesture == Some(Action::Slip) {
                // Over a sliced clip's sound, the slice there; by its title, all of it.
                let slice = |i: usize, s: &Span| project.clip(items[i].id).and_then(|c| c.content.slices().at(items[i].axis.written(origin.x) - s.shift)).map(|s| s.id);
                self.slip = target.map(|(i, s)| SlipDrag::start(project, session, items[i].id, slice(i, &s).filter(|_| origin.y >= header.bottom()), axis.beat(origin.x)));
            } else if gesture == Some(Action::ClipGain) {
                self.gain = target.and_then(|(i, s)| GainDrag::start(project, session, items[i].id, items[i].axis.written(origin.x) - s.shift, origin.y));
            } else if origin.y < header.bottom()
                && let Some((i, _)) = target
            {
                self.moving = Some((items[i].id, axis.beat(origin.x) - items[i].start));
                self.move_from = Some(track_id);
                self.focus = Some(items[i].id);
                label = Some("Move Clip");
            } else if !collapsed {
                self.fade_drag = near_fade(project, origin);
                if self.fade_drag.is_none() {
                    self.marker = near_marker(project, origin.x);
                    if self.marker.is_none()
                        && let Some((i, s)) = target
                        && let Some(c) = project.clip_mut(items[i].id)
                    {
                        let id = items[i].id;
                        let end = c.offset + c.length;
                        let heard = items[i].axis.written(origin.x) - s.shift;
                        let slice = c.content.slices().at(heard).map(|x| x.id);
                        // A grab near a hit (as heard) warps from the hit.
                        let mut beat = original_at(c, heard, slice);
                        if let ClipContent::Audio(m) | ClipContent::Video(m) = &c.content
                            && self.preview
                            && let Some(t) = analysis.filter(|a| a.clip == id).and_then(|a| a.transients.as_ref())
                            && let Some(snapped) = t
                                .iter()
                                .map(|t| m.beat_at(*t, spb))
                                .filter(|b| heard_in(c, &s, *b).iter().any(|(h, _)| (items[i].axis.x_written(h + s.shift) - origin.x).abs() <= 8.0))
                                .min_by(|a, b| (a - heard).abs().total_cmp(&(b - heard).abs()))
                        {
                            beat = Some(snapped);
                        }
                        self.marker = beat.and_then(|beat| c.content.add_warp_marker(beat, end, spb)).map(|w| (id, w, s.shift, slice));
                    }
                    label = Some("Warp");
                }
            }
        }
        if response.dragged()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let content = |shift: f64| snap.apply(axis.beat(pos.x), bypass) - shift;
            if let Some(gain) = &self.gain {
                label = Some(gain.drag(ui.ctx(), project, pos.y));
            }
            if let Some(slip) = &self.slip {
                let by = snap.apply(axis.beat(pos.x) - slip.from(), bypass);
                // On its own a clip's content stays, and what the clip shows of it moves.
                let by = if single && !slip.of_slices() { -by } else { by };
                label = Some(slip.drag(project, by, &mut |file| media.info(file).map(|i| i.duration)));
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            }
            if let Some((cid, grab)) = self.moving {
                let start = snap.apply(axis.beat(pos.x) - grab, bypass).max(0.0);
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
                let (first, last) = c.visible_content();
                match handle {
                    Handle::In => c.set_fades(Some(at_content - first), None),
                    Handle::Out => c.set_fades(None, Some(last - at_content)),
                }
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                label = Some("Fade");
            }
            if let Some((cid, wid, shift, slice)) = self.marker {
                // A marker is in the clip's content, laid out on the clip's axis.
                let at = items.iter().find(|it| it.id == cid).map_or_else(|| content(shift), |it| snap.apply(it.axis.written(pos.x), bypass) - shift);
                if let Some(c) = project.clip_mut(cid)
                    && let Some(to) = original_at(c, at, slice)
                {
                    c.content.move_warp_marker(wid, to);
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                    label = Some("Warp");
                }
            }
        }
        if response.drag_stopped() {
            self.gain = None;
            self.slip = None;
            self.marker = None;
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
                    // A click on a sliced clip's sound picks the slice playing there.
                    if wave.contains(pos)
                        && near_fade(project, pos).is_none()
                        && let Some(clip) = project.clip(id)
                    {
                        session.slices = None;
                        super::slices::pick_at(session, clip, items[i].axis.written(pos.x) - s.shift, keymap::active(ui, Action::AddToSelection));
                    }
                }
                None => session.slices = None,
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
            // At the moment of the original heard there.
            if let Some(beat) = original_at(c, items[i].axis.written(pos.x) - s.shift, None)
                && c.content.add_warp_marker(beat, end, spb).is_some()
            {
                label = Some("Add Stretch Marker");
            }
        }
        if editing
            && !collapsed
            && response.secondary_clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && let Some((cid, wid, _, _)) = near_marker(project, pos.x)
            && project.clip_mut(cid).is_some_and(|c| c.content.remove_warp_marker(wid))
        {
            label = Some("Remove Stretch Marker");
        }
        if editing
            && self.marker.is_none()
            && self.moving.is_none()
            && let Some(pos) = response.hover_pos()
        {
            if pos.y < header.bottom() && hit(pos.x).is_some() {
                ui.ctx().set_cursor_icon(CursorIcon::Grab);
            } else if !collapsed && (near_marker(project, pos.x).is_some() || near_fade(project, pos).is_some()) {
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
            axis::draw_grid(&painter, wave, axis, &time.bars, snap);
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
                    let local = item.axis.shifted(s.shift);
                    if !single {
                        inside.rect_filled(Rect::from_x_y_ranges(x0..=x1, wave.y_range()), 0.0, item.color.gamma_multiply(0.12));
                        inside.line_segment([pos2(x0, header.top()), pos2(x0, wave.bottom())], Stroke::new(1.0_f32, Color32::from_black_alpha(140)));
                    }
                    let (from, to) = if single { (local.written(canvas.left()), local.written(canvas.right())) } else { (s.start - s.shift, s.end - s.shift) };
                    let strip = Rect::from_min_max(wave.min, pos2(wave.right(), wave.top() + (wave.height() * 0.6).min(90.0)));
                    super::arranger::paint_frames(&inside, strip.shrink2(vec2(0.0, 2.0)), drawing, (from, to), &|c| local.x_written(c), ink);
                    super::slices::paint_segments(&inside, wave, &drawing.slices, from, to, &|c| local.x_written(c), ink.gamma_multiply(0.9), Some(clip.visible_content()));
                    Self::paint_picked(&inside, session, clip, s, &local, wave);
                    paint_markers(&inside, handles, wave, clip, s, &local, self.marker.filter(|m| m.0 == item.id).map(|m| m.1));
                }
                if single {
                    painter.text(pos2(wave.left() + 6.0, wave.bottom() - 4.0), Align2::LEFT_BOTTOM, if drawing.warped() { "Warped" } else { "As drawn" }, FontId::proportional(10.5), theme::text_dim());
                }
                paint_fades(&painter, wave, clip, &item.spans, hot_fade, ink, axis, fade_y, single);
                continue;
            };
            let video = matches!(clip.content, ClipContent::Video(_));
            let path = m.path.clone();
            let film = if video { path.as_deref().and_then(|p| media.thumbnails(ui.ctx(), p)) } else { None };
            let has_audio = path.as_deref().and_then(|p| media.info(p)).is_none_or(|i| i.has_audio);
            let buffer = if has_audio { path.as_deref().and_then(|p| media.audio(p)) } else { None };
            // A comped clip's takes, drawn each where the comp picks it.
            let takes = if m.takes.is_empty() { Vec::new() } else { super::arranger::audio_of(media, m) };
            let marks = match analysis.filter(|a| a.clip == item.id && self.preview) {
                Some(a) => self.groove_marks(a, m, clip.start - clip.offset, snap, spb, bpb),
                None => Vec::new(),
            };
            for s in &item.spans {
                let (x0, x1) = (axis.x(s.start).max(canvas.left()), axis.x(s.end).min(canvas.right()));
                if x1 <= x0 {
                    continue;
                }
                let span = Rect::from_x_y_ranges(x0..=x1, wave.y_range());
                let inside = painter.with_clip_rect(Rect::from_x_y_ranges(x0..=x1, canvas.y_range()).intersect(canvas));
                let local = item.axis.shifted(s.shift);
                if !single {
                    inside.rect_filled(span, 0.0, item.color.gamma_multiply(0.12));
                    inside.line_segment([pos2(x0, header.top()), pos2(x0, wave.bottom())], Stroke::new(1.0_f32, Color32::from_black_alpha(140)));
                }
                let mut wave_rect = wave;
                // In the song through the fades at its ends too, which its content on its own hasn't.
                let sounds = |c: f64| if single { clip.sounding(c, spb) } else { clip.sounding_at(c + s.shift, spb) };
                if let Some((frames, interval, aspect)) = film.as_ref().filter(|f| !f.0.is_empty()) {
                    let strip_h = if buffer.is_some() { (wave.height() * 0.5).min(46.0) } else { wave.height() };
                    let strip = Rect::from_min_max(wave.min, pos2(wave.right(), wave.top() + strip_h));
                    wave_rect = Rect::from_min_max(pos2(wave.left(), strip.bottom() + 1.0), wave.max);
                    let w = (strip.height() * aspect).max(8.0);
                    let anchor = if single { clip.offset } else { s.start - s.shift };
                    let mut x = span.left() - (span.left() - local.x_written(anchor)).rem_euclid(w);
                    while x < span.right() {
                        let source = m.heard_at(local.written(x + w * 0.5), spb).unwrap_or(-1.0);
                        if source >= 0.0 {
                            let index = ((source / interval).floor() as usize).min(frames.len() - 1);
                            inside.image(frames[index], Rect::from_min_size(pos2(x, strip.top()), vec2(w - 1.0, strip.height())), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                        }
                        x += w;
                    }
                }
                if !takes.is_empty() && wave_rect.height() > 6.0 {
                    for (take, b) in &takes {
                        let rate = b.rate as f64;
                        let at = |x: f32| {
                            sounds(local.written(x)).into_iter().filter(|t| t.0 == *take).map(|(_, s, g)| (s * rate, g)).collect()
                        };
                        super::preview::paint_mix(&inside, wave_rect, b, &at, ink);
                    }
                } else if let Some(b) = &buffer
                    && wave_rect.height() > 6.0
                {
                    let rate = b.rate as f64;
                    // As it sounds: through its slices' fades and crossfades and, inside the clip,
                    // its own fades.
                    let at = |x: f32| sounds(local.written(x)).into_iter().map(|(_, s, g)| (s * rate, g)).collect();
                    super::preview::paint_mix(&inside, wave_rect, b, &at, ink);
                } else if single && buffer.is_none() {
                    let error = path.as_deref().and_then(|p| media.audio_error(p));
                    let text = if !has_audio {
                        "No audio stream (stretch markers still apply to the picture)".to_string()
                    } else {
                        error.unwrap_or_else(|| if path.is_some() { "Decoding…".into() } else { "No media".into() })
                    };
                    super::widgets::placeholder(&painter, wave_rect, &text);
                }
                let (from, to) = if single { (local.written(canvas.left()), local.written(canvas.right())) } else { (s.start - s.shift, s.end - s.shift) };
                super::slices::paint_segments(&inside, wave, &m.slices, from, to, &|c| local.x_written(c), ink.gamma_multiply(0.9), Some(clip.visible_content()));
                Self::paint_picked(&inside, session, clip, s, &local, wave);
                if !marks.is_empty() {
                    let tick = match self.groove {
                        Groove::Beats => theme::accent(),
                        Groove::Hits | Groove::Syllables => theme::clip_loop(),
                    };
                    let lane = wave.bottom() - 10.0;
                    // The hits and beats as heard, each pointing where warping would take it.
                    let heard_marks: Vec<(f64, f64, bool)> = marks
                        .iter()
                        .flat_map(|&(now, target, strong)| {
                            heard_in(clip, s, now).into_iter().map(move |(c, slice)| {
                                let backwards = slice.and_then(|id| clip.content.slices().get(id)).is_some_and(|x| x.reversed);
                                (c, if backwards { c - (target - now) } else { c + (target - now) }, strong)
                            })
                        })
                        .collect();
                    for &(now, target, strong) in &heard_marks {
                        let (x, tx) = (local.x_written(now), local.x_written(target));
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
            paint_fades(&painter, wave, clip, &item.spans, hot_fade, ink, axis, fade_y, single);
            if !single {
                super::clip_editor::paint_passes(&painter, wave, clip, axis, item.color);
            }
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
        // The strip goes over the lane, drawn and taking the clicks along it.
        if sliced {
            let lanes: Vec<super::slices::Lane> = items.iter().map(|it| super::slices::Lane { id: it.id, spans: &it.spans, color: it.color }).collect();
            let audible = items.iter().any(|it| project.clip(it.id).is_some_and(|c| matches!(c.content, ClipContent::Audio(_) | ClipContent::Video(_))));
            // Sound fades and crossfades; pictures crossfade too.
            if let Some(done) = self.strip.show(ui, strip, axis, project, session, &lanes, audible, true) {
                session.action_label = Some(done.into());
            }
        }
    }
}
