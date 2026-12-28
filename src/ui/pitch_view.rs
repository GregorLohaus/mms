//! The notes sung in an audio clip, in the clip editor: each a bar as thick as it is loud, on the
//! piano roll's rows, with the pitch it goes through over it and the clip's sound under them. They
//! are picked and dragged as notes are, and worked on in the panel beside. What is changed is the
//! clip's (`model::PitchEdits`), heard as it plays.

use std::sync::Arc;

use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Mesh, PointerButton, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};

use super::axis::{self, TimeAxis};
use super::clip_editor::{Span, shade_outside, spans};
use super::piano_roll::{PianoRoll, note_name};
use super::{theme, widgets};
use crate::audio_data::AudioBuffer;
use crate::keymap::{self, Action};
use crate::media_cache::MediaCache;
use crate::model::melody;
use crate::model::{Clip, ClipContent, Correction, MediaRef, Melody, PitchEdits, PitchNote, Project, Sung, Uid};
use crate::session::{Focus, Session, Tool};

/// How tall the strip of the clip's sound under the notes is, and the least left for them.
const WAVE_H: f32 = 44.0;
const ROWS_H: f32 = 120.0;
/// How far a press moves before it drags.
const GRIP: f32 = 3.0;
/// How far a key moves a note finely, in semitones.
const FINE: f64 = 0.1;
/// How thick a note is, in rows: where it is silent, and what the loudest there is adds.
const THIN: f32 = 0.3;
const THICK: f32 = 1.5;

/// A note picked: the take whose file it is in, and where it starts there.
type Picked = (u32, f64);

enum Drag {
    /// Notes moved, from the clip's as they were.
    Notes { from: Pos2, before: Vec<(u32, PitchEdits)>, moved: bool },
    Marquee { from: Pos2, before: Vec<Picked> },
}

/// A file a clip plays, as far as it is known.
struct Voice {
    take: u32,
    buffer: Arc<AudioBuffer>,
    melody: Option<Arc<Melody>>,
}

pub struct PitchView {
    picked: Vec<Picked>,
    drag: Option<Drag>,
    /// How notes are corrected: how much of the way, how much of their drift goes, and whether to the
    /// notes of the song's scale, which dragging snaps to as well.
    amount: f64,
    drift: f64,
    to_scale: bool,
    /// The clip whose notes were scrolled to.
    fitted: Option<Uid>,
    voices: Vec<Voice>,
    /// Why there are none.
    waits: Option<String>,
}

impl Default for PitchView {
    fn default() -> Self {
        Self { picked: Vec::new(), drag: None, amount: 1.0, drift: 0.0, to_scale: true, fitted: None, voices: Vec::new(), waits: None }
    }
}

fn media(clip: &Clip) -> Option<&MediaRef> {
    match &clip.content {
        ClipContent::Audio(m) | ClipContent::Video(m) => Some(m),
        _ => None,
    }
}

fn media_mut(project: &mut Project, id: Uid) -> Option<&mut MediaRef> {
    match &mut project.clip_mut(id)?.content {
        ClipContent::Audio(m) | ClipContent::Video(m) => Some(m),
        _ => None,
    }
}

/// A pitch as a note and how many cents it is off it.
fn named(pitch: f64) -> String {
    let key = pitch.round().clamp(0.0, 127.0);
    format!("{} {:+.0} ct", note_name(key as u8), (pitch - key) * 100.0)
}

impl PitchView {
    pub fn reset(&mut self) {
        self.picked.clear();
        self.drag = None;
        self.fitted = None;
    }

    /// Has what is sung in the clip's files looked for.
    pub fn listen(&mut self, project: &Project, media_cache: &mut MediaCache, id: Uid) {
        self.voices.clear();
        self.waits = None;
        let Some(m) = project.clip(id).and_then(media) else { return };
        for (take, path, _) in m.files() {
            if let Some(buffer) = media_cache.audio(path) {
                self.voices.push(Voice { take, buffer, melody: media_cache.melody(path) });
            }
        }
        let Some(path) = m.path.as_deref() else {
            self.waits = Some("No media".into());
            return;
        };
        self.waits = if media_cache.info(path).is_some_and(|i| !i.has_audio) {
            Some("No audio stream".into())
        } else if let Some(error) = media_cache.audio_error(path) {
            Some(error)
        } else if self.voices.is_empty() {
            Some("Decoding…".into())
        } else if self.voices.iter().any(|v| v.melody.is_none()) {
            Some("Finding the notes…".into())
        } else {
            None
        };
    }

    /// The notes heard in what the clip shows of its content.
    fn sung(&self, project: &Project, id: Uid) -> Vec<Sung> {
        let Some(clip) = project.clip(id) else { return Vec::new() };
        let Some(m) = media(clip) else { return Vec::new() };
        let (a, b) = clip.visible_content();
        let spb = project.seconds_per_beat();
        self.voices.iter().filter_map(|v| Some(m.sung(v.take, v.melody.as_ref()?, a, b - a, spb))).flatten().collect()
    }

    fn is_picked(&self, s: &Sung) -> bool {
        self.picked.contains(&(s.take, s.note.start))
    }

    /// Changes the notes `of` with `change`, given each one's take's melody. Says whether any was.
    fn each(&self, project: &mut Project, id: Uid, of: &[Picked], change: impl Fn(&mut PitchEdits, &Melody, &[f64], u32) -> bool) -> bool {
        let Some(m) = media_mut(project, id) else { return false };
        let mut changed = false;
        for v in &self.voices {
            let at: Vec<f64> = of.iter().filter(|p| p.0 == v.take).map(|p| p.1).collect();
            if let (false, Some(melody), Some(edits)) = (at.is_empty(), &v.melody, m.pitch_of_mut(v.take)) {
                changed |= change(edits, melody, &at, v.take);
            }
        }
        changed
    }

    /// The notes a moved or corrected one goes to, where it is sung.
    fn scale(&self, project: &Project, id: Uid, sung: &[Sung], take: u32, note: &PitchNote) -> u16 {
        let at = sung.iter().find(|s| s.take == take && s.note.start == note.start).map(|s| s.start);
        at.filter(|_| self.to_scale).map_or(0xfff, |at| project.scale_in(id, at))
    }

    /// Those picked, or all there are.
    fn chosen(&self, sung: &[Sung]) -> Vec<Picked> {
        if self.picked.is_empty() { sung.iter().map(|s| (s.take, s.note.start)).collect() } else { self.picked.clone() }
    }

    fn correct(&self, project: &mut Project, id: Uid, sung: &[Sung]) -> bool {
        let scales: Vec<(Picked, u16)> = sung.iter().map(|s| ((s.take, s.note.start), self.scale(project, id, sung, s.take, &s.note))).collect();
        let by = Correction { amount: self.amount, drift: self.drift };
        self.each(project, id, &self.chosen(sung), |edits, melody, at, take| edits.correct(&melody.notes, at, by, |n| scales.iter().find(|s| s.0 == (take, n.start)).map_or(0xfff, |s| s.1)))
    }

    fn join(&mut self, project: &mut Project, id: Uid) -> bool {
        self.each(project, id, &self.picked, |edits, melody, at, _| edits.join(melody, at).is_some())
    }

    fn restore(&self, project: &mut Project, id: Uid, of: &[Picked]) -> bool {
        self.each(project, id, of, |edits, _, at, _| edits.reset(at))
    }

    /// The keys pressed for the notes.
    pub fn keys(&mut self, ui: &Ui, project: &mut Project, session: &mut Session, id: Uid) {
        if session.focus != Focus::Editor || ui.ctx().wants_keyboard_input() {
            return;
        }
        let pressed = |action| ui.ctx().input_mut(|i| keymap::pressed(i, action));
        let sung = self.sung(project, id);
        if pressed(Action::NoteSelectAll) {
            self.picked = sung.iter().map(|s| (s.take, s.note.start)).collect();
        }
        if pressed(Action::NoteDeselect) {
            self.picked.clear();
        }
        if pressed(Action::PitchCorrect) && self.correct(project, id, &sung) {
            session.action_label = Some("Correct Pitch".into());
        }
        if pressed(Action::PitchJoin) && self.join(project, id) {
            session.action_label = Some("Join Sung Notes".into());
        }
        if pressed(Action::PitchReset) && !self.picked.is_empty() && self.restore(project, id, &self.picked) {
            session.action_label = Some("Reset Pitch".into());
        }
        // A semitone goes to the next key, an octave and a finer step from where the note is.
        for (action, by, onto_key) in [(Action::OctaveUp, 12.0, false), (Action::OctaveDown, -12.0, false), (Action::PitchFineUp, FINE, false), (Action::PitchFineDown, -FINE, false), (Action::NoteUp, 1.0, true), (Action::NoteDown, -1.0, true)] {
            if !pressed(action) {
                continue;
            }
            let moved = |n: &mut PitchNote| {
                let to = n.out() + by;
                n.move_to(if onto_key { to.round() } else { to });
            };
            if self.each(project, id, &self.picked, |edits, melody, at, _| edits.change(&melody.notes, at, moved)) {
                session.action_label = Some("Move Pitch".into());
            }
        }
    }

    /// The panel beside: what is made of the notes picked, and how notes are corrected.
    pub fn controls(&mut self, ui: &mut Ui, rect: Rect, project: &mut Project, session: &mut Session, id: Uid) {
        let sung = self.sung(project, id);
        self.picked.retain(|p| sung.iter().any(|s| (s.take, s.note.start) == *p));
        let first = sung.iter().find(|s| self.is_picked(s)).map(|s| s.note);
        let edited = project.clip(id).and_then(media).is_some_and(|m| m.files().any(|f| !f.2.is_empty()));
        let mut label = None;
        widgets::table_in(ui, ("pitch_controls", id), rect, |table| {
            widgets::List::new("rows").show(table, |table| {
                table.title_with("Pitch", "", |_| {});
                let count = match (&self.waits, sung.len(), self.picked.len()) {
                    (Some(waits), ..) => waits.clone(),
                    (None, 0, _) => "None found".into(),
                    (None, n, 0) => n.to_string(),
                    (None, n, picked) => format!("{picked} of {n} picked"),
                };
                table.text("Notes", count);
                if let Some(note) = first {
                    let mut edit = note.edit;
                    table.text("Sung", named(note.pitch));
                    table.text("Heard", named(note.out()));
                    let percent = |v: f64, _: std::ops::RangeInclusive<usize>| format!("{:.0}%", v * 100.0);
                    let slider = |value, range| egui::Slider::new(value, range);
                    let (shift, formant) = (melody::SHIFT, melody::FORMANT);
                    let moved = table.row("Move", |ui| widgets::fill(ui, egui::DragValue::new(&mut edit.shift).range(-shift..=shift).speed(0.01).fixed_decimals(2).suffix(" st"))).on_hover_text("How far the note is from where it was sung. Of several, each moves as far").changed();
                    let drift = table.row("Drift", |ui| widgets::fill_slider(ui, slider(&mut edit.drift, 0.0..=melody::KEPT).custom_formatter(percent))).on_hover_text("How much is left of how the note wanders off its pitch, slowly").changed();
                    let vibrato = table.row("Vibrato", |ui| widgets::fill_slider(ui, slider(&mut edit.vibrato, 0.0..=melody::KEPT).custom_formatter(percent))).on_hover_text("How much is left of its vibrato and all that is as quick").changed();
                    let formants = table.row("Formants", |ui| widgets::fill_slider(ui, slider(&mut edit.formant, -formant..=formant).fixed_decimals(1).suffix(" st"))).on_hover_text("Moves the voice's formants: the size of the throat and mouth it is sung with. They stay as they were when the note moves").changed();
                    let gain = table.row("Gain", |ui| widgets::fill_slider(ui, slider(&mut edit.gain, -melody::GAIN..=melody::GAIN).fixed_decimals(1).suffix(" dB"))).changed();
                    let by = edit.shift - note.edit.shift;
                    let change = |n: &mut PitchNote| {
                        n.edit.shift += if moved { by } else { 0.0 };
                        n.edit.drift = if drift { edit.drift } else { n.edit.drift };
                        n.edit.vibrato = if vibrato { edit.vibrato } else { n.edit.vibrato };
                        n.edit.formant = if formants { edit.formant } else { n.edit.formant };
                        n.edit.gain = if gain { edit.gain } else { n.edit.gain };
                    };
                    let what = [(moved, "Move Pitch"), (drift, "Pitch Drift"), (vibrato, "Pitch Vibrato"), (formants, "Note Formants"), (gain, "Note Gain")].into_iter().find(|w| w.0);
                    if let Some((_, what)) = what
                        && self.each(project, id, &self.picked, |edits, melody, at, _| edits.change(&melody.notes, at, change))
                    {
                        label = Some(what);
                    }
                    if table.button("Join Notes", self.picked.len() > 1).on_hover_text(format!("Makes one note of those picked and all between them. The Slice tool cuts one in two. {}", keymap::hint(Action::PitchJoin))).clicked() && self.join(project, id) {
                        label = Some("Join Sung Notes");
                    }
                    if table.button("Reset Notes", true).on_hover_text(format!("As they were sung and found. {}", keymap::hint(Action::PitchReset))).clicked() && self.restore(project, id, &self.picked) {
                        label = Some("Reset Pitch");
                    }
                }
                table.heading("Correct");
                if let Some(i) = table.choices(&["Scale", "Semitones"], Some(!self.to_scale as usize)) {
                    self.to_scale = i == 0;
                }
                let percent = |v: f64, _: std::ops::RangeInclusive<usize>| format!("{:.0}%", v * 100.0);
                table.row("Amount", |ui| widgets::fill_slider(ui, egui::Slider::new(&mut self.amount, 0.0..=1.0).custom_formatter(percent))).on_hover_text("How far each note goes to the nearest one of the song's scale, or the nearest semitone");
                table.row("Drift", |ui| widgets::fill_slider(ui, egui::Slider::new(&mut self.drift, 0.0..=1.0).custom_formatter(percent))).on_hover_text("How much of the drift goes from each");
                let what = if self.picked.is_empty() { "Correct All" } else { "Correct Picked" };
                if table.button(what, !sung.is_empty()).on_hover_text(keymap::hint(Action::PitchCorrect)).clicked() && self.correct(project, id, &sung) {
                    label = Some("Correct Pitch");
                }
                if table.button("Reset All", edited).on_hover_text("Every note as it was sung and found").clicked()
                    && let Some(m) = media_mut(project, id)
                {
                    let takes: Vec<u32> = m.files().map(|f| f.0).collect();
                    takes.into_iter().filter_map(|t| m.pitch_of_mut(t).map(PitchEdits::clear)).count();
                    label = Some("Reset Pitch");
                }
                table.explain("Finds one voice at a time: a singer, a bass, a lead. Chords and drums have no notes here.");
            });
        });
        if let Some(label) = label {
            session.action_label = Some(label.into());
        }
    }

    /// Where the notes are in `area`, and where the clip's sound is under them.
    pub fn parts(area: Rect) -> (Rect, Rect) {
        let y = area.bottom() - WAVE_H.min((area.height() - ROWS_H).max(0.0));
        (Rect::from_min_max(area.min, pos2(area.right(), y)), Rect::from_min_max(pos2(area.left(), y), area.max))
    }

    /// Has the rows in sight show the clip's notes, once they are found.
    pub fn fit(&mut self, roll: &mut PianoRoll, project: &Project, grid: Rect, id: Uid) {
        (roll.rows, roll.grid) = (None, grid);
        let sung = self.sung(project, id);
        if self.fitted != Some(id) && !sung.is_empty() {
            self.fitted = Some(id);
            let rows = sung.iter().map(|s| roll.row_of(s.note.pitch as f32));
            let (top, bottom) = rows.fold((f32::MAX, f32::MIN), |(a, b), r| (a.min(r), b.max(r)));
            roll.note_h = (grid.height() / (bottom - top + 5.0)).clamp(8.0, 22.0);
            roll.scroll_y = ((top + bottom + 1.0) * roll.note_h - grid.height()) / 2.0;
        }
        roll.scroll_y = roll.scroll_y.clamp(0.0, (roll.row_count() as f32 * roll.note_h - grid.height()).max(0.0));
    }

    /// The notes on their rows, worked on where they are.
    pub fn lane(&mut self, ui: &mut Ui, area: Rect, project: &mut Project, session: &mut Session, id: Uid, roll: &PianoRoll) {
        let (grid, wave) = Self::parts(area);
        let response = ui.interact(area, ui.id().with(("pitch_lane", id)), Sense::click_and_drag());
        widgets::name_area(&response, "Sung notes");
        if response.is_pointer_button_down_on() || response.clicked() {
            session.focus = Focus::Editor;
        }
        let Some(clip) = project.clip(id) else { return };
        let Some(Span { shift, .. }) = spans(clip, true).first().copied() else { return };
        let local = roll.axis.for_clip(clip).shifted(shift);
        let song = clip.start - clip.offset;
        if let Some(beat) = axis::click_beat(ui, &response, &roll.axis, session) {
            let near = session.playhead_in(project, id);
            session.locate_in(project, id, project.clip(id).map_or(beat, |c| c.project_beat(beat - song, near)));
        }
        let cut = self.edit(ui, &response, grid, project, session, id, roll, &local);
        self.paint(ui, grid, wave, project, session, id, roll, &local, cut, &response);
    }

    /// What the pointer does to the notes. Gives where the slice tool would cut one.
    #[allow(clippy::too_many_arguments)]
    fn edit(&mut self, ui: &Ui, response: &egui::Response, grid: Rect, project: &mut Project, session: &mut Session, id: Uid, roll: &PianoRoll, local: &TimeAxis) -> Option<(Sung, f32)> {
        let sung = self.sung(project, id);
        let rect = |s: &Sung| {
            let y = roll.y_at(grid, s.note.out() as f32);
            Rect::from_x_y_ranges(local.x_written(s.start)..=local.x_written(s.end), y - 0.5 * roll.note_h..=y + 0.5 * roll.note_h)
        };
        let hit = |at: Pos2| sung.iter().filter(|s| grid.contains(at) && rect(s).expand2(vec2(0.0, 2.0)).contains(at)).min_by(|a, b| (rect(a).center().y - at.y).abs().total_cmp(&(rect(b).center().y - at.y).abs())).copied();
        let over = response.hover_pos().and_then(|p| hit(p).map(|s| (s, p)));
        if session.tool == Tool::Slice {
            let (s, at) = over?;
            ui.ctx().set_cursor_icon(CursorIcon::Cell);
            if response.clicked() {
                // Where in the file the clip plays that moment.
                let spb = project.seconds_per_beat();
                let source = project.clip(id).and_then(media).and_then(|m| m.heard_of(s.take, local.written(at.x), 1e-6, spb).first().map(|h| h.source.0));
                if let Some(source) = source
                    && self.each(project, id, &[(s.take, s.note.start)], |edits, melody, _, _| edits.split(melody, source).is_some())
                {
                    session.action_label = Some("Split Sung Note".into());
                }
            }
            return Some((s, at.x));
        }
        if session.tool == Tool::Time {
            return None;
        }
        if over.is_some() && self.drag.is_none() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
        }
        let adds = keymap::active(ui, Action::AddToSelection);
        let key = |s: &Sung| (s.take, s.note.start);
        let (pressed, down, pointer) = ui.input(|i| (i.pointer.button_pressed(PointerButton::Primary), i.pointer.button_down(PointerButton::Primary), i.pointer.interact_pos()));
        if pressed && response.is_pointer_button_down_on() {
            let Some(at) = pointer.filter(|p| grid.contains(*p)) else { return None };
            match hit(at) {
                Some(s) => {
                    if adds && self.is_picked(&s) {
                        self.picked.retain(|p| *p != key(&s));
                        return None;
                    }
                    if !adds && !self.is_picked(&s) {
                        self.picked.clear();
                    }
                    if !self.is_picked(&s) {
                        self.picked.push(key(&s));
                    }
                    let before = project.clip(id).and_then(media).map(|m| m.files().map(|(take, _, edits)| (take, edits.clone())).collect()).unwrap_or_default();
                    self.drag = Some(Drag::Notes { from: at, before, moved: false });
                }
                None => {
                    if !adds {
                        self.picked.clear();
                    }
                    self.drag = Some(Drag::Marquee { from: at, before: self.picked.clone() });
                }
            }
        }
        if !down {
            // A click on one of several picks it alone.
            if let Some(Drag::Notes { moved: false, .. }) = self.drag.take()
                && !adds
                && let Some((s, _)) = over
            {
                self.picked = vec![key(&s)];
            }
            return None;
        }
        let at = pointer?;
        match &mut self.drag {
            Some(Drag::Marquee { from, before }) => {
                let area = Rect::from_two_pos(*from, at);
                let mut picked = before.clone();
                picked.extend(sung.iter().filter(|s| rect(s).intersects(area)).map(key).filter(|k| !before.contains(k)));
                picked.dedup();
                self.picked = picked;
            }
            Some(Drag::Notes { from, before, moved }) => {
                *moved |= (at.y - from.y).abs() > GRIP;
                if !*moved {
                    return None;
                }
                let by = (roll.pitch_at(grid, at.y) - roll.pitch_at(grid, from.y)) as f64;
                let free = keymap::active(ui, Action::SnapBypass);
                let before = before.clone();
                if let Some(m) = media_mut(project, id) {
                    for (take, edits) in before {
                        m.pitch_of_mut(take).into_iter().for_each(|e| *e = edits.clone());
                    }
                }
                let scales: Vec<(Picked, u16)> = sung.iter().filter(|s| self.is_picked(s)).map(|s| (key(s), self.scale(project, id, &sung, s.take, &s.note))).collect();
                let moved = self.each(project, id, &self.picked, |edits, melody, at, take| {
                    edits.change(&melody.notes, at, |n| {
                        let to = n.out() + by;
                        let scale = scales.iter().find(|s| s.0 == (take, n.start)).map_or(0xfff, |s| s.1);
                        n.move_to(if free { to } else { crate::model::nearest_note(scale, to) });
                    })
                });
                if moved {
                    session.action_label = Some("Move Pitch".into());
                }
            }
            None => {}
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn paint(&self, ui: &Ui, grid: Rect, wave: Rect, project: &Project, session: &Session, id: Uid, roll: &PianoRoll, local: &TimeAxis, cut: Option<(Sung, f32)>, response: &egui::Response) {
        let Some(clip) = project.clip(id) else { return };
        let Some(m) = media(clip) else { return };
        let spb = project.seconds_per_beat();
        let time = axis::SongTime::of(project);
        let color = clip.tint(project.clip_track(id).map_or(theme::accent(), |t| t.color));
        let painter = ui.painter_at(grid.union(wave));
        let rows = painter.with_clip_rect(grid);
        roll.paint_rows(&rows, grid, &project.meters(), 0.0);
        painter.rect_filled(wave, 0.0, theme::panel_dark());
        let snap = session.grid.snap(roll.axis.px_per_beat);
        axis::draw_grid(&painter, grid.union(wave), &roll.axis, &time.bars, snap);
        let (first, last) = clip.visible_content();
        let ink = theme::text_dim();
        for v in &self.voices {
            let rate = v.buffer.rate as f64;
            let at = |x: f32| {
                let c = local.written(x);
                let gain = clip.content_gain(c);
                m.sounding_takes(c, spb).into_iter().filter(|t| t.0 == v.take).map(|(_, s, g)| (s * rate, g * gain)).collect()
            };
            super::preview::paint_mix(&painter, wave, &v.buffer, &at, ink);
        }
        painter.hline(wave.x_range(), wave.top() + 0.5, Stroke::new(1.0_f32, theme::separator()));

        let (from, to) = (local.written(grid.left()).max(first), local.written(grid.right()).min(last));
        let loudest = self.voices.iter().flat_map(|v| v.buffer.range(0.0, v.buffer.len() as f64)).fold(1e-4, |a: f32, [lo, hi]| a.max(-lo).max(hi));
        let sung = self.sung(project, id);
        for s in sung.iter().filter(|s| s.end > from && s.start < to) {
            let Some(v) = self.voices.iter().find(|v| v.take == s.take) else { continue };
            let picked = self.is_picked(s);
            let fill = if picked { theme::select() } else { color };
            let (x0, x1) = (local.x_written(s.start), local.x_written(s.end).max(local.x_written(s.start) + 2.0));
            let y = roll.y_at(grid, s.note.out() as f32);
            if s.note.edit.shift.abs() > 0.005 {
                // Where it was sung.
                let y = roll.y_at(grid, s.note.pitch as f32);
                rows.rect_stroke(Rect::from_x_y_ranges(x0..=x1, y - 0.5 * THIN * roll.note_h..=y + 0.5 * THIN * roll.note_h), 0.0, Stroke::new(1.0_f32, color.gamma_multiply(0.35)), StrokeKind::Inside);
            }
            let gain = crate::audio::dsp::db_to_gain(s.note.edit.gain) as f32;
            let half = |x: f32| {
                let c = local.written(x);
                let rate = v.buffer.rate as f64;
                let loud = m.sounding_takes(c, spb).into_iter().find(|t| t.0 == s.take).and_then(|(_, at, _)| v.buffer.range(at * rate - 0.004 * rate, at * rate + 0.004 * rate)).map_or(0.0, |[lo, hi]| (-lo).max(hi));
                0.5 * roll.note_h * (THIN + THICK * (loud * gain / loudest).min(1.2))
            };
            rows.add(blob(x0.max(grid.left() - 4.0), x1.min(grid.right() + 4.0), y, &half, fill.gamma_multiply(if picked { 0.75 } else { 0.6 })));
            for x in [x0, x1] {
                let h = half(x);
                rows.line_segment([pos2(x, y - h), pos2(x, y + h)], Stroke::new(1.0_f32, fill));
            }
        }
        // The pitch it goes through, as it was and as it is made.
        for v in &self.voices {
            let (Some(melody), Some(edits)) = (&v.melody, m.pitch_of(v.take)) else { continue };
            for heard in m.heard_of(v.take, from, (to - from).max(0.0), spb) {
                let shift = m.take_file(v.take).map_or(0.0, |f| f.1);
                let place = |at: f64, pitch: f64| pos2(local.x_written(heard.content_of(m.beat_at(at - shift, spb))), roll.y_at(grid, pitch as f32));
                let line = |curve: &[crate::model::Heard], stroke: Stroke| {
                    let mut points: Vec<Pos2> = Vec::new();
                    let draw = |points: &mut Vec<Pos2>| {
                        let points = std::mem::take(points);
                        if points.len() > 1 {
                            rows.add(Shape::line(points, stroke));
                        }
                    };
                    for h in curve {
                        if h.pitch <= 0.0 {
                            draw(&mut points);
                            continue;
                        }
                        let p = place(h.at, h.pitch);
                        if points.last().is_none_or(|last| (last.x - p.x).abs() >= 0.75) {
                            points.push(p);
                        }
                    }
                    draw(&mut points);
                };
                let (a, b) = heard.source;
                line(melody.over(a, b), Stroke::new(1.0_f32, theme::text_dim().gamma_multiply(if edits.is_empty() { 1.0 } else { 0.6 })));
                if !edits.silent() {
                    line(&crate::audio::retune::curve(melody, edits, a, b), Stroke::new(1.5_f32, theme::text()));
                }
            }
        }
        shade_outside(&painter, grid.union(wave), &roll.axis, vec![(first + clip.start - clip.offset, last + clip.start - clip.offset)], Color32::from_black_alpha(110));
        if let Some((s, x)) = cut {
            let y = roll.y_at(grid, s.note.out() as f32);
            super::time_tools::paint_slice(&rows, x, y - roll.note_h, y + roll.note_h);
        }
        if let (Some(Drag::Marquee { from, .. }), Some(at)) = (&self.drag, ui.input(|i| i.pointer.interact_pos())) {
            let area = Rect::from_two_pos(*from, at);
            rows.rect_filled(area, 0.0, theme::select().gamma_multiply(0.06));
            rows.rect_stroke(area, 0.0, Stroke::new(1.0_f32, theme::select().gamma_multiply(0.5)), StrokeKind::Inside);
        }
        if sung.is_empty() {
            widgets::placeholder(&rows, grid, self.waits.as_deref().unwrap_or("No notes found: it finds those of one voice at a time, a singer, a bass or a lead"));
        }
        // The note under the pointer, or being moved, says what it is.
        let shown = match &self.drag {
            Some(Drag::Notes { .. }) => sung.iter().find(|s| self.is_picked(s)),
            _ => response.hover_pos().and_then(|p| sung.iter().find(|s| (local.x_written(s.start)..=local.x_written(s.end)).contains(&p.x) && (roll.y_at(grid, s.note.out() as f32) - p.y).abs() <= 0.5 * roll.note_h + 2.0)),
        };
        if let (Some(s), Some(p)) = (shown, ui.input(|i| i.pointer.hover_pos())) {
            rows.text(pos2(p.x + 12.0, roll.y_at(grid, s.note.out() as f32) - 0.5 * roll.note_h - 4.0), Align2::LEFT_BOTTOM, named(s.note.out()), FontId::proportional(10.0), theme::text());
        }
    }

    /// The keys beside the notes, and what is beside their sound.
    pub fn gutter(ui: &mut Ui, area: Rect, project: &Project, session: &Session, roll: &PianoRoll) {
        let (keys, below) = Self::parts(area);
        let grid = Rect::from_min_max(pos2(keys.right(), keys.top()), pos2(keys.right() + 1.0, keys.bottom()));
        roll.keyboard(ui, keys, grid, project.meter_at(session.transport.playhead).scale);
        ui.painter_at(below).rect_filled(below, 0.0, theme::panel());
    }
}

/// A bar from `x0` to `x1` about `y`, as thick at each place as `half` says, twice.
fn blob(x0: f32, x1: f32, y: f32, half: &dyn Fn(f32) -> f32, color: Color32) -> Shape {
    let mut mesh = Mesh::default();
    let steps = ((x1 - x0) / 2.0).ceil().max(1.0) as u32;
    for k in 0..=steps {
        let x = x0 + (x1 - x0) * k as f32 / steps as f32;
        let h = half(x);
        mesh.colored_vertex(pos2(x, y - h), color);
        mesh.colored_vertex(pos2(x, y + h), color);
        if k > 0 {
            let i = 2 * k;
            mesh.add_triangle(i - 2, i - 1, i);
            mesh.add_triangle(i - 1, i, i + 1);
        }
    }
    Shape::mesh(mesh)
}
