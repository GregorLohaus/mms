use std::path::{Path, PathBuf};

use eframe::egui::Color32;

use super::{Uid, ids};
use super::automation::{AutomationPoint, AutomationShape, segment as automation_segment, sort as automation_sort, value_at as automation_value};
use super::device::Param;
use super::slices::Slices;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum ClipKind {
    Midi,
    Audio,
    Video,
    Animation,
}

impl ClipKind {
    pub const ALL: [ClipKind; 4] = [ClipKind::Midi, ClipKind::Audio, ClipKind::Video, ClipKind::Animation];

    pub fn label(self) -> &'static str {
        match self {
            ClipKind::Midi => "MIDI",
            ClipKind::Audio => "Audio",
            ClipKind::Video => "Video",
            ClipKind::Animation => "Animation",
        }
    }

    /// Three letters saying what it is, before its name in a list.
    pub fn badge(self) -> &'static str {
        match self {
            ClipKind::Midi => "MID",
            ClipKind::Audio => "AUD",
            ClipKind::Video => "VID",
            ClipKind::Animation => "ANI",
        }
    }

    /// Clips whose picture is composited: video and animation.
    pub fn is_picture(self) -> bool {
        matches!(self, ClipKind::Video | ClipKind::Animation)
    }

    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            ClipKind::Midi => &["mid", "midi"],
            ClipKind::Audio => &["wav", "flac", "mp3", "ogg", "opus", "aif", "aiff", "m4a"],
            ClipKind::Video => &["mp4", "mov", "mkv", "webm", "avi", "m4v", "mpg", "mpeg"],
            ClipKind::Animation => &[],
        }
    }

    pub fn from_path(path: &Path) -> Option<ClipKind> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        [ClipKind::Audio, ClipKind::Video]
            .into_iter()
            .find(|k| k.extensions().contains(&ext.as_str()))
    }

    pub fn default_color(self) -> Color32 {
        match self {
            ClipKind::Midi => Color32::from_rgb(222, 147, 95),
            ClipKind::Audio => Color32::from_rgb(129, 162, 190),
            ClipKind::Video => Color32::from_rgb(178, 148, 187),
            ClipKind::Animation => Color32::from_rgb(138, 190, 183),
        }
    }
}

/// Points of (fraction of a note's length, value), joined by straight lines; the value holds
/// before the first point and after the last. Empty for none, when the kind's rest value holds.
/// A note's expression through it: automation points, their beats fractions of the note (0 at its
/// start, 1 at its end) and their values 0 to 1 over the expression's range (see `ExpressionKind`),
/// shaped between them as automation is.
pub type Curve = Vec<AutomationPoint>;

/// What a note can change while it sounds, each carried per note as MPE does: pitch, pressure
/// and timbre as curves through the note, pan as one value the note keeps.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ExpressionKind {
    /// Semitones away from the note's pitch: its slide.
    Pitch,
    /// 0 to 1.
    Pressure,
    /// 0 to 1, centred on 0.5 (MPE's CC 74).
    Timbre,
    /// -1 (left) to 1 (right), set once per note.
    Pan,
}

impl ExpressionKind {
    /// The ones a note carries as curves.
    pub const ALL: [ExpressionKind; 3] = [ExpressionKind::Pitch, ExpressionKind::Pressure, ExpressionKind::Timbre];

    /// Its name in files and on the control socket.
    pub fn key(self) -> &'static str {
        match self {
            ExpressionKind::Pitch => "slide",
            ExpressionKind::Pressure => "pressure",
            ExpressionKind::Timbre => "timbre",
            ExpressionKind::Pan => "pan",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "pitch" => Some(ExpressionKind::Pitch),
            _ => Self::ALL.into_iter().find(|k| k.key() == key),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ExpressionKind::Pitch => "Pitch",
            ExpressionKind::Pressure => "Pressure",
            ExpressionKind::Timbre => "Timbre",
            ExpressionKind::Pan => "Pan",
        }
    }

    /// The values it can take.
    pub fn range(self) -> (f32, f32) {
        match self {
            ExpressionKind::Pitch => (-48.0, 48.0),
            ExpressionKind::Pressure | ExpressionKind::Timbre => (0.0, 1.0),
            ExpressionKind::Pan => (-1.0, 1.0),
        }
    }

    /// The smallest change in it worth keeping.
    pub fn step(self) -> f32 {
        match self {
            ExpressionKind::Pitch => 0.05,
            ExpressionKind::Pressure | ExpressionKind::Timbre | ExpressionKind::Pan => 1.0 / 127.0,
        }
    }

    /// Its value when a note has no curve for it.
    pub fn rest(self) -> f32 {
        match self {
            ExpressionKind::Timbre => 0.5,
            ExpressionKind::Pitch | ExpressionKind::Pressure | ExpressionKind::Pan => 0.0,
        }
    }

    /// A value of it as a curve keeps it: 0 to 1 over its range.
    pub fn normalize(self, value: f32) -> f32 {
        let (lo, hi) = self.range();
        ((value - lo) / (hi - lo)).clamp(0.0, 1.0)
    }

    /// The value a curve's `normalized` one stands for.
    pub fn value(self, normalized: f32) -> f32 {
        let (lo, hi) = self.range();
        lo + normalized.clamp(0.0, 1.0) * (hi - lo)
    }

    /// It as a parameter, for the editor's lane: shown and stepped in its own units.
    pub fn param(self) -> Param {
        match self {
            ExpressionKind::Pitch => Param::new("Pitch", -48.0, 48.0, 0.0, "st"),
            ExpressionKind::Pressure => Param::new("Pressure", 0.0, 100.0, 0.0, "%"),
            ExpressionKind::Timbre => Param::new("Timbre", 0.0, 100.0, 50.0, "%"),
            ExpressionKind::Pan => Param::new("Pan", -100.0, 100.0, 0.0, "%"),
        }
    }

    /// A curve straight through `pairs` of (fraction of the note, value).
    pub fn curve(self, pairs: &[(f32, f32)]) -> Curve {
        pairs.iter().map(|&(at, v)| AutomationPoint::new(at as f64, self.normalize(v))).collect()
    }

    /// A curve's points as (fraction of the note, value), rounded to a ten-thousandth.
    pub fn pairs(self, curve: &[AutomationPoint]) -> Vec<(f32, f32)> {
        let round = |v: f32| (v * 1e4).round() / 1e4;
        curve.iter().map(|p| (round(p.beat as f32), round(self.value(p.value)))).collect()
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Note {
    pub id: u32,
    pub pitch: u8,
    pub start: f64,
    pub length: f64,
    pub velocity: f32,
    /// Where it sits, -1 (left) to 1 (right), as velocity is set: once for the whole note.
    pub pan: f32,
    /// A pitch slide through the note, in semitones from its pitch. Played back as per-note pitch
    /// bend (MPE), like the pressure and timbre curves.
    pub slide: Curve,
    pub pressure: Curve,
    pub timbre: Curve,
}

impl Note {
    pub fn new(pitch: u8, start: f64, length: f64, velocity: f32) -> Self {
        Self {
            id: 0,
            pitch,
            start,
            length,
            velocity,
            pan: 0.0,
            slide: Vec::new(),
            pressure: Vec::new(),
            timbre: Vec::new(),
        }
    }
    pub fn end(&self) -> f64 {
        self.start + self.length
    }

    /// Its curve of `kind`, one of `ExpressionKind::ALL`: pan is no curve.
    pub fn curve(&self, kind: ExpressionKind) -> &Curve {
        match kind {
            ExpressionKind::Pitch => &self.slide,
            ExpressionKind::Pressure => &self.pressure,
            ExpressionKind::Timbre => &self.timbre,
            ExpressionKind::Pan => unreachable!("a note's pan is one value, not a curve"),
        }
    }

    pub fn curve_mut(&mut self, kind: ExpressionKind) -> &mut Curve {
        match kind {
            ExpressionKind::Pitch => &mut self.slide,
            ExpressionKind::Pressure => &mut self.pressure,
            ExpressionKind::Timbre => &mut self.timbre,
            ExpressionKind::Pan => unreachable!("a note's pan is one value, not a curve"),
        }
    }

    /// Whether it plays anything of its own beyond pitch and velocity, and so needs a channel of
    /// its own.
    pub fn expressive(&self) -> bool {
        self.pan.abs() > 1e-4 || ExpressionKind::ALL.into_iter().any(|k| !self.curve(k).is_empty())
    }

    /// A simple two-point slide (the Slide layer makes them): hold, then glide from `knee` (a fraction of
    /// the note) to `semitones` at its end.
    pub fn set_slide(&mut self, knee: f32, semitones: f32) {
        self.slide = ExpressionKind::Pitch.curve(&[(knee.clamp(0.0, 0.98), 0.0), (1.0, semitones)]);
    }

    /// Its `kind` of expression at `at`, a fraction of its length.
    pub fn expression(&self, kind: ExpressionKind, at: f32) -> f32 {
        curve_at(self.curve(kind), at, kind)
    }

    /// The note cut at `beat` into the part before and the part after, each with its share of the
    /// curves. Both keep this note's id.
    pub fn split_at(&self, beat: f64) -> (Note, Note) {
        let at = (beat - self.start) / self.length;
        let (mut left, mut right) = (self.clone(), self.clone());
        left.length = beat - self.start;
        right.start = beat;
        right.length = self.end() - beat;
        for kind in ExpressionKind::ALL {
            let (a, b) = split_curve(self.curve(kind), at, kind);
            *left.curve_mut(kind) = a;
            *right.curve_mut(kind) = b;
        }
        (left, right)
    }
}

/// A curve's value at `at`, a fraction of the note's length; at rest when it has no points.
pub fn curve_at(curve: &[AutomationPoint], at: f32, kind: ExpressionKind) -> f32 {
    automation_value(curve, at as f64).map_or(kind.rest(), |v| kind.value(v))
}

/// What a curve comes into `x` with: at a step, the value before it.
fn value_into(curve: &[AutomationPoint], x: f64, rest: f32) -> f32 {
    automation_value(curve, x).unwrap_or(rest)
}

/// What a curve goes on from `x` with: at a step, the value after it.
fn value_from(curve: &[AutomationPoint], x: f64, rest: f32) -> f32 {
    let i = curve.partition_point(|p| p.beat <= x + 1e-9);
    match (i.checked_sub(1).map(|k| curve[k]), curve.get(i)) {
        (Some(a), Some(b)) => automation_segment(a.value, b, (x - a.beat) / (b.beat - a.beat).max(1e-12)),
        (Some(a), None) => a.value,
        (None, Some(b)) => b.value,
        (None, None) => rest,
    }
}

/// Cuts a curve at `at` (a fraction of the note) into the curves of the two halves, each ending
/// where the curve is on its side of the cut (a step there stays between them); a half that stays
/// at rest throughout has none.
pub fn split_curve(curve: &[AutomationPoint], at: f64, kind: ExpressionKind) -> (Curve, Curve) {
    if curve.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let rest = kind.normalize(kind.rest());
    // A point at the cut, give or take rounding from earlier cuts, is the cut's on either side.
    let mut left: Curve = curve.iter().filter(|p| p.beat < at - 1e-9).map(|p| AutomationPoint { beat: p.beat / at, ..*p }).collect();
    left.push(AutomationPoint::new(1.0, value_into(curve, at, rest)));
    let mut right = vec![AutomationPoint::new(0.0, value_from(curve, at, rest))];
    right.extend(curve.iter().filter(|p| p.beat > at + 1e-9).map(|p| AutomationPoint { beat: (p.beat - at) / (1.0 - at), ..*p }));
    let rest = kind.normalize(kind.rest());
    let flat = |c: &[AutomationPoint]| c.iter().all(|p| (p.value - rest).abs() < 1e-4);
    (if flat(&left) { Vec::new() } else { left }, if flat(&right) { Vec::new() } else { right })
}

/// A note's `curve` with the stretch of it from `from` to `to` (fractions of the note) given by
/// `part`, the curve over just that stretch, read backwards when `reversed`: how a slice heard
/// playing only some of a note, or playing it backwards, writes what was drawn over it. The rest of
/// the curve stays as it was, a step at either end of the stretch where they differ.
pub fn write_curve_part(curve: &[AutomationPoint], from: f64, to: f64, part: &[AutomationPoint], reversed: bool, kind: ExpressionKind) -> Curve {
    let (from, to) = (from.clamp(0.0, 1.0), to.clamp(0.0, 1.0));
    if to - from < 1e-9 {
        return curve.to_vec();
    }
    let rest = kind.normalize(kind.rest());
    let mut out: Curve = curve.iter().filter(|p| p.beat < from - 1e-9).copied().collect();
    if from > 1e-9 {
        out.push(AutomationPoint::new(from, value_into(curve, from, rest)));
    }
    let resting = [AutomationPoint::new(0.0, rest), AutomationPoint::new(1.0, rest)];
    let part = if part.is_empty() { &resting[..] } else { part };
    let mut placed: Curve = part
        .iter()
        .map(|p| {
            let u = if reversed { 1.0 - p.beat } else { p.beat };
            AutomationPoint { beat: from + u * (to - from), ..*p }
        })
        .collect();
    if reversed {
        placed.reverse();
    }
    out.extend(placed);
    if to < 1.0 - 1e-9 {
        out.push(AutomationPoint::new(to, value_from(curve, to, rest)));
        out.extend(curve.iter().filter(|p| p.beat > to + 1e-9).copied());
    }
    // Points on one another with the same value are one; a step keeps its two.
    out.dedup_by(|b, a| (b.beat - a.beat).abs() < 1e-9 && (b.value - a.value).abs() < 1e-6);
    if out.iter().all(|p| (p.value - rest).abs() < 1e-4) { Vec::new() } else { out }
}

/// Drops the points a straight line through their neighbours already gives to within the smallest
/// change worth keeping, where the line to them and on from them is straight; a curve that never
/// leaves rest goes altogether.
pub fn simplify_curve(curve: &mut Curve, kind: ExpressionKind) {
    let tolerance = kind.step() / (kind.range().1 - kind.range().0);
    let straight = |p: &AutomationPoint| p.shape == AutomationShape::Curve && p.tension == 0.0;
    let mut i = 1;
    while i + 1 < curve.len() {
        let (a, p, b) = (curve[i - 1], curve[i], curve[i + 1]);
        let line = if b.beat - a.beat < 1e-6 { a.value } else { a.value + (b.value - a.value) * ((p.beat - a.beat) / (b.beat - a.beat)) as f32 };
        if straight(&p) && straight(&b) && (line - p.value).abs() <= tolerance {
            curve.remove(i);
        } else {
            i += 1;
        }
    }
    if curve.len() == 2 && straight(&curve[1]) && (curve[0].value - curve[1].value).abs() <= tolerance {
        curve.truncate(1);
    }
    let rest = kind.normalize(kind.rest());
    if curve.iter().all(|p| (p.value - rest).abs() <= tolerance) {
        curve.clear();
    }
}

/// Writes a curve as "fraction:value" pairs separated by spaces, in the expression's own units, a
/// point shaped otherwise than straight with its shape after (":sine").
pub fn curve_text(curve: &[AutomationPoint], kind: ExpressionKind) -> String {
    let pairs = kind.pairs(curve);
    curve
        .iter()
        .zip(pairs)
        .map(|(p, (a, v))| match p.shape {
            AutomationShape::Curve => format!("{a}:{v}"),
            shape => format!("{a}:{v}:{}", shape.key()),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn parse_curve(text: &str, kind: ExpressionKind) -> Option<Curve> {
    let (lo, hi) = kind.range();
    let mut curve: Curve = text
        .split_whitespace()
        .map(|word| {
            let mut parts = word.split(':');
            let at = parts.next()?.parse::<f64>().ok()?.clamp(0.0, 1.0);
            let value = parts.next()?.parse::<f32>().ok()?.clamp(lo, hi);
            let shape = match parts.next() {
                Some(key) => AutomationShape::from_key(key)?,
                None => AutomationShape::Curve,
            };
            Some(AutomationPoint { shape, ..AutomationPoint::new(at, kind.normalize(value)) })
        })
        .collect::<Option<_>>()?;
    automation_sort(&mut curve);
    Some(curve)
}

#[derive(Clone, PartialEq, Debug)]
pub struct Take {
    pub id: u32,
    pub notes: Vec<Note>,
}

/// A range of a MIDI clip's content where the comp picks a take.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CompSegment {
    pub start: f64,
    pub end: f64,
    pub take: u32,
}

impl super::slices::Span for CompSegment {
    fn span(&self) -> (f64, f64) {
        (self.start, self.end)
    }

    fn part(&self, from: f64, to: f64) -> Self {
        CompSegment { start: from, end: to, ..*self }
    }
}

/// A comp: which take plays over each range of a clip's material, the clip's own (take 0) wherever
/// it picks none. MIDI and audio clips comp alike.
pub mod comp {
    use super::CompSegment;

    /// How long a switch from one take to another in an audio clip crossfades, in seconds, so it
    /// doesn't click: half of it before where the switch is, half after.
    pub const CROSSFADE: f64 = 0.01;

    /// Where take `take` plays: its segments, or for the clip's own (0) everywhere no other take is
    /// picked.
    pub fn ranges(comp: &[CompSegment], take: u32) -> Vec<(f64, f64)> {
        if take != 0 {
            return comp.iter().filter(|s| s.take == take).map(|s| (s.start, s.end)).collect();
        }
        let mut out = Vec::new();
        let mut from = f64::NEG_INFINITY;
        for s in comp {
            if s.start > from + 1e-9 {
                out.push((from, s.start));
            }
            from = from.max(s.end);
        }
        out.push((from, f64::INFINITY));
        out
    }

    /// The take playing at `at`: 0 where none is picked.
    pub fn take_at(comp: &[CompSegment], at: f64) -> u32 {
        comp.iter().find(|s| at >= s.start - 1e-9 && at < s.end - 1e-9).map_or(0, |s| s.take)
    }

    /// Which take plays from `a` to `b`, from `a`: each stretch of it, the clip's own (0) too.
    pub fn over(comp: &[CompSegment], a: f64, b: f64) -> Vec<CompSegment> {
        let mut out = Vec::new();
        let mut from = a;
        for s in comp.iter().filter(|s| s.end > a + 1e-9 && s.start < b - 1e-9) {
            if s.start > from + 1e-9 {
                out.push(CompSegment { start: from - a, end: s.start - a, take: 0 });
            }
            out.push(CompSegment { start: s.start.max(a) - a, end: s.end.min(b) - a, take: s.take });
            from = s.end.min(b);
        }
        if b > from + 1e-9 {
            out.push(CompSegment { start: from - a, end: b - a, take: 0 });
        }
        out
    }

    /// Picks take `take` from `start` to `end` (0 the clip's own) over what was picked there, as a
    /// slice placed over others makes room.
    pub fn pick(comp: &mut Vec<CompSegment>, take: u32, start: f64, end: f64) {
        if end <= start + 1e-9 {
            return;
        }
        let (mut segments, tails) = super::super::slices::make_room(std::mem::take(comp), (start, end), |_| false, 1e-9);
        segments.extend(tails);
        if take != 0 {
            segments.push(CompSegment { start, end, take });
        }
        segments.sort_by(|a, b| a.start.total_cmp(&b.start));
        super::super::slices::merge(&mut segments, |l, r| (l.take == r.take).then_some(CompSegment { end: r.end, ..*l }));
        *comp = segments;
    }

    /// The takes sounding at `at`, with their gains: one, or two crossfading within `half` of where
    /// the comp switches from one to the other.
    pub fn sounding(comp: &[CompSegment], at: f64, half: f64) -> Vec<(u32, f32)> {
        let here = take_at(comp, at);
        if half <= 0.0 {
            return vec![(here, 1.0)];
        }
        let edges = comp.iter().flat_map(|s| [s.start, s.end]);
        let Some(edge) = edges.filter(|e| (e - at).abs() < half).min_by(|x, y| (x - at).abs().total_cmp(&(y - at).abs())) else {
            return vec![(here, 1.0)];
        };
        let (before, after) = (take_at(comp, edge - 1e-6), take_at(comp, edge + 1e-6));
        if before == after {
            return vec![(here, 1.0)];
        }
        let rising = super::fade_curve(((at - (edge - half)) / (2.0 * half)).clamp(0.0, 1.0)) as f32;
        let falling = super::fade_curve((((edge + half) - at) / (2.0 * half)).clamp(0.0, 1.0)) as f32;
        vec![(before, falling), (after, rising)]
    }
}

/// A recording laid over an audio clip's file, playing where the clip's comp picks it: its own
/// file, timed as the clip's file is, `shift` seconds later into it.
#[derive(Clone, PartialEq, Debug)]
pub struct AudioTake {
    pub id: u32,
    pub path: Option<PathBuf>,
    /// The media's id, as `MediaRef::id`.
    pub media: Option<String>,
    /// How far into its file it is where the clip's file is at its start, in seconds.
    pub shift: f64,
}

/// A MIDI clip's notes, as the model builds what it plays: its takes (the drawn notes, and each
/// recording), comped (which take plays where), then cut and arranged by its slices, then reworked
/// by its layers. A loop repeats all of that.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct MidiData {
    /// The drawn notes: take 0, playing wherever the comp picks no other take.
    pub notes: Vec<Note>,
    pub slices: Slices,
    /// The recorded takes besides the drawn notes.
    pub takes: Vec<Take>,
    /// Which take plays where, in the clip's content before its slices; the drawn notes elsewhere.
    pub comp: Vec<CompSegment>,
    /// Non-destructive edits over stretches of the clip's content, applied in order to what the
    /// slices play.
    pub layers: Vec<super::note_ops::NoteLayer>,
}

pub fn fresh_note_id(notes: &[Note]) -> u32 {
    ids::past(notes.iter().map(|n| n.id))
}

/// Cuts note `index` in two at `beat`, its curves split with it: the part after gets a new id,
/// given back. Nothing when `beat` isn't inside the note.
pub fn cut_note(notes: &mut Vec<Note>, index: usize, beat: f64) -> Option<u32> {
    let n = notes.get(index)?;
    if beat <= n.start + 1e-9 || beat >= n.end() - 1e-9 {
        return None;
    }
    let (left, mut right) = n.split_at(beat);
    right.id = fresh_note_id(notes);
    notes[index] = left;
    notes.push(right);
    Some(notes[notes.len() - 1].id)
}

/// A comped note's id: its take above `TAKE_SHIFT`, which part of the note it is (a note playing
/// in two of its take's ranges sounds in both) above `PART_SHIFT`, its id in its take below.
const TAKE_SHIFT: u32 = 20;
const PART_SHIFT: u32 = 16;

impl MidiData {
    pub fn add(&mut self, mut note: Note) -> u32 {
        note.id = fresh_note_id(&self.notes);
        let id = note.id;
        self.notes.push(note);
        id
    }

    pub fn next_take_id(&self) -> u32 {
        ids::past(self.takes.iter().map(|t| t.id))
    }

    /// The id among the comped notes of part `part` of note `note` of take `take`: a drawn note's
    /// first part keeps its own.
    pub fn comped_id(take: u32, note: u32, part: u32) -> u32 {
        (take << TAKE_SHIFT) | ((part & 0xF) << PART_SHIFT) | (note & ((1 << PART_SHIFT) - 1))
    }

    /// The take and note a comped note's id names.
    fn take_of(id: u32) -> (u32, u32) {
        (id >> TAKE_SHIFT, id & ((1 << PART_SHIFT) - 1))
    }

    /// Where take `take` plays: the comp's segments of it, or for the drawn notes (0) everywhere
    /// the comp picks no other take.
    fn ranges(&self, take: u32) -> Vec<(f64, f64)> {
        comp::ranges(&self.comp, take)
    }

    /// The take the comp plays at `beat`: 0, the drawn notes, where it picks none.
    pub fn take_at(&self, beat: f64) -> u32 {
        comp::take_at(&self.comp, beat)
    }

    /// Which take the comp plays from `a` to `b`, from `a`: each stretch of it, the drawn notes'
    /// (0) too.
    pub fn comp_over(&self, a: f64, b: f64) -> Vec<CompSegment> {
        comp::over(&self.comp, a, b)
    }

    fn take_notes_mut(&mut self, take: u32) -> Option<&mut Vec<Note>> {
        if take == 0 { Some(&mut self.notes) } else { self.takes.iter_mut().find(|t| t.id == take).map(|t| &mut t.notes) }
    }

    /// Sets the comp as it was saved, leaving out takes there are none of.
    pub fn set_comp(&mut self, mut segments: Vec<CompSegment>) {
        segments.retain(|s| self.takes.iter().any(|t| t.id == s.take));
        super::slices::untangle(&mut segments);
        self.comp = segments;
    }

    /// Picks take `take` to play from `start` to `end` of the content (0 the drawn notes), over
    /// what the comp picked there, as a slice placed over others makes room. Nothing is copied: the
    /// takes stay as they were.
    pub fn comp_range(&mut self, take: u32, start: f64, end: f64) {
        if take != 0 && !self.takes.iter().any(|t| t.id == take) {
            return;
        }
        comp::pick(&mut self.comp, take, start, end);
    }

    /// The notes as the comp plays them, in the content before the slices: each take's where it
    /// plays (the drawn notes wherever no other take is picked), cut to those ranges. Each part is
    /// named by `comped_id`.
    pub fn comped(&self) -> Vec<Note> {
        if self.comp.is_empty() {
            return self.notes.clone();
        }
        let mut out = Vec::new();
        let takes = std::iter::once((0, &self.notes)).chain(self.takes.iter().map(|t| (t.id, &t.notes)));
        for (take, notes) in takes {
            let ranges = self.ranges(take);
            for n in notes {
                let parts = ranges.iter().filter(|(a, b)| n.start < b - 1e-9 && n.end() > a + 1e-9);
                for (part, (a, b)) in parts.enumerate() {
                    let mut p = if n.start < *a { n.split_at(*a).1 } else { n.clone() };
                    if p.end() > *b {
                        p = p.split_at(*b).0;
                    }
                    p.id = Self::comped_id(take, n.id, part as u32);
                    out.push(p);
                }
            }
        }
        out.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.pitch.cmp(&b.pitch)));
        out
    }

    /// An id for a note new at `beat` among the comped notes: in the take playing there, past the
    /// ids `taken` already holds.
    pub fn fresh_comped_id(&self, beat: f64, taken: &[u32]) -> u32 {
        let take = self.take_at(beat);
        let notes = if take == 0 { Some(&self.notes) } else { self.takes.iter().find(|t| t.id == take).map(|t| &t.notes) };
        let mut local = notes.map_or(1, |n| fresh_note_id(n));
        while taken.contains(&Self::comped_id(take, local, 0)) {
            local = ids::next_inside(local + 1);
        }
        Self::comped_id(take, local, 0)
    }

    /// Takes the comped notes as edited back into the takes they come from: a changed note changes
    /// its take's (only as it moved, grew and was re-pitched where only part of it plays), a missing
    /// one leaves its take, and a new one goes into the take playing where it starts. A note
    /// lengthened past where its take plays takes its take along: the comp picks it as far as the
    /// note now reaches, so it is heard as it was drawn.
    pub fn set_comped(&mut self, edited: Vec<Note>) {
        if self.comp.is_empty() {
            self.notes = edited;
            return;
        }
        let before: std::collections::HashMap<u32, Note> = self.comped().into_iter().map(|n| (n.id, n)).collect();
        let mut seen = std::collections::HashSet::new();
        // A note playing in parts changes once, however many of its parts were edited.
        let mut changed = std::collections::HashSet::new();
        let mut reached = Vec::new();
        for n in edited {
            let Some(old) = before.get(&n.id) else {
                self.add_comped(n);
                continue;
            };
            seen.insert(n.id);
            if &n == old || !changed.insert(Self::take_of(old.id)) {
                continue;
            }
            let (take, id) = Self::take_of(old.id);
            let Some(t) = self.take_notes_mut(take).and_then(|notes| notes.iter_mut().find(|x| x.id == id)) else { continue };
            let lengthened = (n.start - old.start).abs() < 1e-9 && n.end() > old.end() + 1e-9;
            if lengthened {
                reached.push((take, old.end(), n.end()));
            }
            if (t.start - old.start).abs() < 1e-9 && (t.length - old.length).abs() < 1e-9 {
                *t = Note { id, ..n };
            } else if lengthened && t.end() > old.end() + 1e-9 {
                // Its part was cut where another take's stretch began: the comp shows more of it,
                // and only past its own end does it get longer.
                t.length = t.length.max(n.end() - t.start);
                t.pitch = n.pitch;
                t.velocity = n.velocity;
                t.pan = n.pan;
            } else {
                let (moved, grown) = (n.start - old.start, n.end() - old.end());
                t.start += moved;
                t.length = (t.length + grown - moved).max(1e-3);
                t.pitch = n.pitch;
                t.velocity = n.velocity;
                t.pan = n.pan;
            }
        }
        for id in before.keys().filter(|id| !seen.contains(id)) {
            let (take, local) = Self::take_of(*id);
            if let Some(notes) = self.take_notes_mut(take) {
                notes.retain(|x| x.id != local);
            }
        }
        for (take, from, to) in reached {
            self.comp_range(take, from, to);
        }
    }

    fn add_comped(&mut self, mut n: Note) {
        let take = self.take_at(n.start);
        let (named, local) = Self::take_of(n.id);
        let Some(notes) = self.take_notes_mut(take) else { return };
        n.id = if named == take && local > 0 && !notes.iter().any(|x| x.id == local) { local } else { fresh_note_id(notes) };
        notes.push(n);
    }

    /// Writes `notes` (from 0) at `at` of the content for `length`, as drawn, over the notes heard
    /// starting there: through the slices into the takes they play from, as an edit through the
    /// editor goes (a gap getting a slice of its own, inside `extent`). With `takes` (from 0, see
    /// `comp_over`), unsliced, the comp first picks those takes there, so the notes go into them.
    /// Says whether anything changed.
    pub fn write_notes(&mut self, at: f64, length: f64, notes: &[Note], extent: (f64, f64), takes: &[CompSegment]) -> bool {
        let comp = self.comp.clone();
        if self.slices.is_empty() {
            for s in takes {
                self.comp_range(s.take, at + s.start, at + s.end);
            }
        }
        let comped = self.comped();
        let inside = |n: &Note| n.start >= at - 1e-9 && n.start < at + length - 1e-9;
        let mut edited = comped.clone();
        if self.slices.is_empty() {
            edited.retain(|n| !inside(n));
            for n in notes {
                let taken: Vec<u32> = edited.iter().map(|x| x.id).collect();
                let id = self.fresh_comped_id(at + n.start, &taken);
                edited.push(Note { id, start: at + n.start, ..n.clone() });
            }
        } else {
            // The notes heard starting inside give way, as in an unsliced clip. A slice starting in
            // there plays a note held into its part from earlier as starting with it: only that
            // part gives way, the rest of the note kept, so wherever else it is heard is as it was.
            // A note held over where the range begins inside a slice was heard before it, and stays.
            let mut gone = std::collections::HashSet::new();
            let mut cuts: Vec<(u32, f64, f64)> = Vec::new();
            for (g, slice) in self.slices.parts(at, at + length) {
                let (lo, hi) = g.source();
                let opens = slice.is_some_and(|s| (s.start - g.start).abs() < 1e-9);
                for n in comped.iter().filter(|n| n.start < hi - 1e-9 && n.end() > lo + 1e-9) {
                    let held = if g.reversed { n.end() > hi + 1e-9 } else { n.start < lo - 1e-9 };
                    if !held {
                        gone.insert(n.id);
                    } else if opens {
                        cuts.push((n.id, lo, hi));
                    }
                }
            }
            edited.retain(|n| !gone.contains(&n.id));
            let held: std::collections::BTreeSet<u32> = cuts.iter().map(|c| c.0).collect();
            for id in held {
                let Some(i) = edited.iter().position(|n| n.id == id) else { continue };
                let mut parts = vec![edited.remove(i)];
                for &(_, lo, hi) in cuts.iter().filter(|c| c.0 == id) {
                    parts = parts
                        .into_iter()
                        .flat_map(|p| {
                            if p.end() <= lo + 1e-9 || p.start >= hi - 1e-9 {
                                return vec![p];
                            }
                            let before = (p.start < lo - 1e-9).then(|| p.split_at(lo).0);
                            let after = (p.end() > hi + 1e-9).then(|| p.split_at(hi).1);
                            before.into_iter().chain(after).collect()
                        })
                        .collect();
                }
                for (k, mut p) in parts.into_iter().enumerate() {
                    if k > 0 {
                        let taken: Vec<u32> = edited.iter().map(|x| x.id).collect();
                        p.id = self.fresh_comped_id(p.start, &taken);
                    }
                    edited.push(p);
                }
            }
            for n in notes {
                let c = at + n.start;
                let past = edited.iter().map(|x| x.end()).fold(self.material_end(), f64::max);
                let Some(s) = self.slices.at(c).copied().or_else(|| self.slices.fill_gap(c, extent, past).and_then(|id| self.slices.get(id).copied())) else { continue };
                let start = if s.reversed { s.play(c + n.length) } else { s.play(c) };
                let taken: Vec<u32> = edited.iter().map(|x| x.id).collect();
                let id = self.fresh_comped_id(start, &taken);
                edited.push(Note { id, start, ..n.clone() });
            }
        }
        if edited == comped {
            return self.comp != comp;
        }
        self.set_comped(edited);
        true
    }

    /// Deletes what plays from `at` for `length` of the content, cutting the notes that cross its
    /// edges: through the slices, from what each plays there, out of the takes the comp plays
    /// there. Says whether anything changed.
    pub fn delete_range(&mut self, at: f64, length: f64) -> bool {
        let comped = self.comped();
        let ranges: Vec<(f64, f64)> = if self.slices.is_empty() { vec![(at, at + length)] } else { self.slices.parts(at, at + length).into_iter().map(|(g, _)| g.source()).collect() };
        let mut edited = comped.clone();
        for (a, b) in ranges {
            let mut tails = Vec::new();
            edited.retain_mut(|n| {
                if n.end() <= a + 1e-9 || n.start >= b - 1e-9 {
                    return true;
                }
                if n.end() > b + 1e-9 {
                    tails.push(n.split_at(b).1);
                }
                if n.start < a - 1e-9 {
                    *n = n.split_at(a).0;
                    return true;
                }
                false
            });
            for n in tails {
                let taken: Vec<u32> = edited.iter().map(|x| x.id).collect();
                let id = self.fresh_comped_id(n.start, &taken);
                edited.push(Note { id, ..n });
            }
        }
        if edited == comped {
            return false;
        }
        self.set_comped(edited);
        true
    }

    /// Where everything its slices can play from has ended: every take's notes, and the comp.
    pub fn material_end(&self) -> f64 {
        let notes = self.notes.iter().chain(self.takes.iter().flat_map(|t| &t.notes)).map(|n| n.end()).fold(0.0, f64::max);
        notes.max(self.comp.iter().map(|s| s.end).fold(0.0, f64::max))
    }

    /// The notes as they play from `a` to `b` of the content, `keep` choosing among the comped
    /// ones: the comp, through the slices, reworked by the layers.
    pub fn played_with(&self, a: f64, b: f64, keep: &dyn Fn(u32) -> bool) -> Vec<Note> {
        let mut comped = self.comped();
        comped.retain(|n| keep(n.id));
        let heard = if self.slices.is_empty() { comped } else { self.slices.notes(&comped, a, b) };
        if self.layers.iter().any(|l| l.enabled && l.end > l.start) { super::note_ops::layered(&self.layers, heard) } else { heard }
    }

    /// The notes as they play from `a` to `b` of the content.
    pub fn played(&self, a: f64, b: f64) -> Vec<Note> {
        self.played_with(a, b, &|_| true)
    }
}


#[derive(Clone, PartialEq, Debug)]
pub struct MediaRef {
    pub path: Option<PathBuf>,
    pub id: Option<String>,
    pub gain: f32,
    /// How the clip is played when warped or stretched; Off plays the file as it is.
    pub stretch: StretchMode,
    pub picture: PictureMode,
    pub markers: Vec<WarpMarker>,
    /// The tempo the file is taken to be in when it is stretched: the whole file is played at the
    /// song's tempo, sped up or slowed down evenly. Warp markers, when there are any, take over.
    pub tempo: Option<f64>,
    pub slices: Slices,
    /// Recordings over an audio clip's file (take 0), each its own take: the comp picks which
    /// plays where in the material, before the slices.
    pub takes: Vec<AudioTake>,
    pub comp: Vec<CompSegment>,
}

impl Default for MediaRef {
    fn default() -> Self {
        Self {
            path: None,
            id: None,
            gain: 1.0,
            stretch: StretchMode::Tonal,
            picture: PictureMode::Hold,
            markers: Vec::new(),
            tempo: None,
            slices: Slices::default(),
            takes: Vec::new(),
            comp: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum PictureMode {
    Hold,
    Blend,
    Flow,
}

impl PictureMode {
    pub const ALL: [PictureMode; 3] = [PictureMode::Hold, PictureMode::Blend, PictureMode::Flow];

    pub fn key(self) -> &'static str {
        match self {
            PictureMode::Hold => "hold",
            PictureMode::Blend => "blend",
            PictureMode::Flow => "flow",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PictureMode::Hold => "Hold",
            PictureMode::Blend => "Blend",
            PictureMode::Flow => "Flow",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.key() == key)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum StretchMode {
    Off,
    Repitch,
    Beats,
    Stretch,
    Tonal,
}

impl StretchMode {
    pub const ALL: [StretchMode; 5] = [
        StretchMode::Off,
        StretchMode::Repitch,
        StretchMode::Beats,
        StretchMode::Stretch,
        StretchMode::Tonal,
    ];

    pub fn key(self) -> &'static str {
        match self {
            StretchMode::Off => "off",
            StretchMode::Repitch => "repitch",
            StretchMode::Beats => "beats",
            StretchMode::Stretch => "stretch",
            StretchMode::Tonal => "tonal",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            StretchMode::Off => "Off",
            StretchMode::Repitch => "Repitch",
            StretchMode::Beats => "Beats",
            StretchMode::Stretch => "Stretch",
            StretchMode::Tonal => "Tonal",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.key() == key)
    }
}

/// A tempo as shown: whole when it is, else to a tenth.
pub fn format_tempo(bpm: f64) -> String {
    if (bpm - bpm.round()).abs() < 0.05 { format!("{:.0}", bpm.round()) } else { format!("{bpm:.1}") }
}

/// A tempo written in a file's name or its folder's, as sample packs do ("Loop_126_BPM.wav",
/// "techno-120bpm/"), and whether it was marked as one: a number next to "bpm", or else a lone
/// number from 60 to 200 in the file's own name ("loop126.wav").
pub fn named_tempo(path: &std::path::Path) -> Option<(f64, bool)> {
    let marked = |name: &str| -> Option<f64> {
        let name = name.to_lowercase();
        let bytes = name.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if !bytes[i].is_ascii_digit() {
                i += 1;
                continue;
            }
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            let after = name[i..].trim_start_matches([' ', '_', '-']);
            let before = name[..start].trim_end_matches([' ', '_', '-']);
            if (after.starts_with("bpm") || before.ends_with("bpm"))
                && let Ok(bpm) = name[start..i].trim_end_matches('.').parse::<f64>()
                && (40.0..=300.0).contains(&bpm)
            {
                return Some(bpm);
            }
        }
        None
    };
    let lone = |name: &str| -> Option<f64> {
        let numbers: Vec<f64> = name.split(|c: char| !c.is_ascii_digit()).filter(|n| (2..=3).contains(&n.len())).filter_map(|n| n.parse().ok()).filter(|n| (60.0..=200.0).contains(n)).collect();
        (numbers.len() == 1).then(|| numbers[0])
    };
    let stem = path.file_stem()?.to_string_lossy();
    if let Some(bpm) = marked(&stem) {
        return Some((bpm, true));
    }
    let folders = path.ancestors().skip(1).take(3).filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
    for folder in folders {
        if let Some(bpm) = marked(&folder) {
            return Some((bpm, true));
        }
    }
    lone(&stem).map(|bpm| (bpm, false))
}

/// The tempo of a file from the one `detected` in its sound and the one in its name (see
/// `named_tempo`): the name's when it is marked as a tempo, when it agrees with the detection
/// (doubled or halved) or when nothing was detected; else the detected one.
pub fn tempo_of(detected: Option<f64>, named: Option<(f64, bool)>) -> Option<f64> {
    match (detected, named) {
        (_, Some((bpm, true))) | (None, Some((bpm, false))) => Some(bpm),
        (Some(found), Some((bpm, false))) => {
            let agrees = (-2..=2).any(|k| (found / (bpm * 2f64.powi(k)) - 1.0).abs() < 0.04);
            Some(if agrees { bpm } else { found })
        }
        (found, None) => found,
    }
}

/// The tempo of a file `duration` seconds long found to be at about `bpm`: a loop whose length is
/// a whole number of beats (a power of two) at about that tempo gets the tempo that makes it so,
/// which the detection can only come close to.
pub fn file_tempo(bpm: f64, duration: f64) -> f64 {
    if duration <= 0.0 {
        return bpm;
    }
    (0..8).map(|k| 60.0 * (1u32 << k) as f64 / duration).find(|t| (t / bpm - 1.0).abs() < 0.02).unwrap_or(bpm)
}

/// The tempo to stretch a file found to be at `bpm` (see `file_tempo`) to: doubled or halved
/// toward `song`, so it is sped up or slowed down as little as can be (a 87 BPM loop in a 174 BPM
/// song plays twice as many beats rather than twice as fast).
pub fn fit_tempo(bpm: f64, duration: f64, song: f64) -> f64 {
    let mut fitted = file_tempo(bpm, duration);
    while fitted * std::f64::consts::SQRT_2 < song {
        fitted *= 2.0;
    }
    while fitted / std::f64::consts::SQRT_2 > song {
        fitted /= 2.0;
    }
    fitted
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct WarpMarker {
    pub id: u32,
    pub beat: f64,
    pub source: f64,
}

fn segment(markers: &[WarpMarker], i: usize) -> (f64, f64, f64) {
    let (a, b) = (markers[i], markers[i + 1]);
    let slope = (b.source - a.source) / (b.beat - a.beat).max(1e-9);
    (a.beat, a.source, slope)
}

pub fn warp_source(markers: &[WarpMarker], beat: f64, seconds_per_beat: f64) -> f64 {
    if markers.len() < 2 {
        let base = markers.first().map_or((0.0, 0.0), |m| (m.beat, m.source));
        return base.1 + (beat - base.0) * seconds_per_beat;
    }
    let i = markers.partition_point(|m| m.beat <= beat).saturating_sub(1).min(markers.len() - 2);
    let (b0, s0, slope) = segment(markers, i);
    s0 + (beat - b0) * slope
}

pub fn warp_beat(markers: &[WarpMarker], source: f64, seconds_per_beat: f64) -> f64 {
    if markers.len() < 2 {
        let base = markers.first().map_or((0.0, 0.0), |m| (m.beat, m.source));
        return base.0 + (source - base.1) / seconds_per_beat.max(1e-9);
    }
    let i = markers.partition_point(|m| m.source <= source).saturating_sub(1).min(markers.len() - 2);
    let (b0, s0, slope) = segment(markers, i);
    b0 + (source - s0) / slope.max(1e-12)
}

/// `markers` as they were saved, in order: of two that cross, as two people's can, the later goes.
pub fn saved_markers(mut markers: Vec<WarpMarker>) -> Vec<WarpMarker> {
    markers.sort_by(|a, b| a.beat.total_cmp(&b.beat));
    markers.dedup_by(|b, a| b.beat <= a.beat || b.source <= a.source);
    markers
}

/// A fresh id for a marker among `markers`.
pub fn next_marker_id(markers: &[WarpMarker]) -> u32 {
    ids::past(markers.iter().map(|m| m.id))
}

/// Puts a marker at `beat` holding `source` there, in order; None when one is there already.
pub fn add_warp_marker(markers: &mut Vec<WarpMarker>, beat: f64, source: f64) -> Option<u32> {
    if markers.iter().any(|m| (m.beat - beat).abs() < 1e-6) {
        return None;
    }
    let id = next_marker_id(markers);
    let at = markers.partition_point(|m| m.beat < beat);
    markers.insert(at, WarpMarker { id, beat, source });
    Some(id)
}

/// Moves marker `id` to `beat`, no further than its neighbours.
pub fn move_warp_marker(markers: &mut [WarpMarker], id: u32, beat: f64) {
    let Some(i) = markers.iter().position(|m| m.id == id) else { return };
    let lo = if i > 0 { markers[i - 1].beat + 1e-3 } else { f64::MIN };
    let hi = markers.get(i + 1).map_or(f64::MAX, |m| m.beat - 1e-3);
    markers[i].beat = beat.clamp(lo, hi.max(lo));
}

impl MediaRef {
    pub fn set_path(&mut self, path: PathBuf) {
        self.id = Some(crate::media_store::id_for(&path));
        self.path = Some(path);
    }

    pub fn warped(&self) -> bool {
        self.stretch != StretchMode::Off && self.markers.len() >= 2
    }

    /// Played evenly at the song's tempo from the tempo it is in, and not warped.
    pub fn stretched(&self) -> bool {
        self.stretch != StretchMode::Off && !self.warped() && self.tempo.is_some()
    }

    /// The mode the clip is played in: its own when warped or stretched, else as the file is.
    pub fn playback(&self) -> StretchMode {
        if self.warped() || self.stretched() { self.stretch } else { StretchMode::Off }
    }

    /// Seconds of the file a beat plays when the clip isn't warped: the file's own beat when it is
    /// stretched, else the song's (`seconds_per_beat`), which plays it as it is.
    pub fn pace(&self, seconds_per_beat: f64) -> f64 {
        match self.tempo {
            Some(tempo) if self.stretched() => super::seconds_per_beat(tempo.max(1e-3)),
            _ => seconds_per_beat,
        }
    }

    pub fn source_at(&self, beat: f64, seconds_per_beat: f64) -> f64 {
        if self.warped() {
            warp_source(&self.markers, beat, seconds_per_beat)
        } else {
            beat * self.pace(seconds_per_beat)
        }
    }

    pub fn beat_at(&self, source: f64, seconds_per_beat: f64) -> f64 {
        if self.warped() {
            warp_beat(&self.markers, source, seconds_per_beat)
        } else {
            source / self.pace(seconds_per_beat)
        }
    }

    /// What the clip shows of how it is timed: "Warped" or "Stretched" with the file's tempo, and
    /// the mode; None when the file plays as it is.
    pub fn timing_label(&self) -> Option<String> {
        if self.warped() {
            Some(format!("Warped · {}", self.stretch.label()))
        } else {
            self.tempo.filter(|_| self.stretched()).map(|t| format!("Stretched · {} BPM · {}", format_tempo(t), self.stretch.label()))
        }
    }

    /// The moment of the file `c` of the content plays, in seconds; None in a gap.
    pub fn heard_at(&self, c: f64, seconds_per_beat: f64) -> Option<f64> {
        self.slices.play(c).map(|p| self.source_at(p, seconds_per_beat))
    }

    /// What sounds at `c` of the content: each slice playing there, as the second of the file and
    /// its gain from its fades and crossfades.
    pub fn sounding_at(&self, c: f64, seconds_per_beat: f64) -> Vec<(f64, f32)> {
        self.slices.sounding(c).into_iter().map(|(p, g)| (self.source_at(p, seconds_per_beat), g)).collect()
    }

    pub fn next_take_id(&self) -> u32 {
        ids::past(self.takes.iter().map(|t| t.id))
    }

    /// The file take `take` plays (0 the clip's own) and how far into it it is, in seconds.
    pub fn take_file(&self, take: u32) -> Option<(&Path, f64)> {
        if take == 0 {
            return self.path.as_deref().map(|p| (p, 0.0));
        }
        let t = self.takes.iter().find(|t| t.id == take)?;
        Some((t.path.as_deref()?, t.shift))
    }

    /// Picks take `take` (0 the clip's own file) to play from `start` to `end` of the material.
    pub fn comp_range(&mut self, take: u32, start: f64, end: f64) {
        if take != 0 && !self.takes.iter().any(|t| t.id == take) {
            return;
        }
        comp::pick(&mut self.comp, take, start, end);
    }

    /// Sets the comp as it was saved, leaving out takes there are none of.
    pub fn set_comp(&mut self, mut segments: Vec<CompSegment>) {
        segments.retain(|s| self.takes.iter().any(|t| t.id == s.take));
        super::slices::untangle(&mut segments);
        self.comp = segments;
    }

    /// Half the crossfade between takes, in beats of the material.
    pub fn comp_half(&self, seconds_per_beat: f64) -> f64 {
        if self.takes.is_empty() { 0.0 } else { comp::CROSSFADE * 0.5 / self.pace(seconds_per_beat).max(1e-9) }
    }

    /// What sounds at `c` of the content, comped: each slice playing there, and each take the comp
    /// plays there (two where it switches), as the take, the second of its file and the gain.
    pub fn sounding_takes(&self, c: f64, seconds_per_beat: f64) -> Vec<(u32, f64, f32)> {
        let half = self.comp_half(seconds_per_beat);
        let mut out = Vec::new();
        for (p, g) in self.slices.sounding(c) {
            let source = self.source_at(p, seconds_per_beat);
            for (take, gain) in comp::sounding(&self.comp, p, half) {
                if let Some((_, shift)) = self.take_file(take) {
                    out.push((take, source + shift, g * gain));
                }
            }
        }
        out
    }

    pub fn source_of(&self, c: f64, seconds_per_beat: f64) -> f64 {
        self.source_at(self.slices.play(c).unwrap_or(c), seconds_per_beat)
    }

    pub fn ensure_markers(&mut self, length: f64, seconds_per_beat: f64) {
        if self.markers.len() >= 2 {
            return;
        }
        // Warping a stretched clip starts from its stretch.
        let end = length.max(1e-3);
        let pace = self.pace(seconds_per_beat);
        self.markers = vec![
            WarpMarker { id: 1, beat: 0.0, source: 0.0 },
            WarpMarker { id: 2, beat: end, source: end * pace },
        ];
    }

    pub fn add_marker(&mut self, beat: f64, seconds_per_beat: f64) -> Option<u32> {
        let source = self.source_at(beat, seconds_per_beat);
        add_warp_marker(&mut self.markers, beat, source)
    }

    pub fn enable_warp(&mut self, length: f64, seconds_per_beat: f64) {
        if self.stretch == StretchMode::Off {
            self.stretch = StretchMode::Tonal;
        }
        self.ensure_markers(length, seconds_per_beat);
    }

    pub fn quantize_target(&self, source: f64, grid: f64, strength: f64, seconds_per_beat: f64, origin: f64) -> f64 {
        let beat = self.beat_at(source, seconds_per_beat);
        let target = if grid > 0.0 { ((origin + beat) / grid).round() * grid - origin } else { beat };
        beat + (target - beat) * strength.clamp(0.0, 1.0)
    }

    pub fn quantize(&mut self, transients: &[f64], length: f64, grid: f64, strength: f64, seconds_per_beat: f64, origin: f64) -> usize {
        self.enable_warp(length, seconds_per_beat);
        let first = self.markers[0];
        let last = *self.markers.last().unwrap();
        let mut placed: Vec<WarpMarker> = vec![first];
        for &t in transients {
            if t <= first.source + 1e-4 || t >= last.source - 1e-4 {
                continue;
            }
            let new_beat = self.quantize_target(t, grid, strength, seconds_per_beat, origin);
            let prev = placed.last().unwrap();
            if new_beat <= prev.beat + 1e-3 || new_beat >= last.beat - 1e-3 {
                continue;
            }
            placed.push(WarpMarker { id: 0, beat: new_beat, source: t });
        }
        placed.push(last);
        let count = placed.len() - 2;
        let mut next = next_marker_id(&self.markers);
        for m in placed.iter_mut().filter(|m| m.id == 0) {
            m.id = next;
            next = ids::next_inside(next + 1);
        }
        self.markers = placed;
        count
    }

    pub fn beat_targets(beats: &[f64], downbeat: Option<usize>, bpm: f64, beats_per_bar: u32, origin: f64) -> Vec<f64> {
        let Some(&first) = beats.first() else { return Vec::new() };
        let bpb = beats_per_bar.max(1) as i64;
        let natural = origin + first * bpm / 60.0;
        let base = natural.round() as i64;
        let start = (base - bpb..=base + bpb)
            .filter(|t| downbeat.is_none_or(|d| (t + d as i64).rem_euclid(bpb) == 0))
            .min_by(|a, b| (*a as f64 - natural).abs().total_cmp(&(*b as f64 - natural).abs()))
            .unwrap_or(base);
        (0..beats.len()).map(|k| (start + k as i64) as f64 - origin).collect()
    }

    pub fn warp_to_beats(&mut self, beats: &[f64], downbeat: Option<usize>, bpm: f64, beats_per_bar: u32, origin: f64) {
        let targets = Self::beat_targets(beats, downbeat, bpm, beats_per_bar, origin);
        self.markers = beats
            .iter()
            .zip(targets)
            .enumerate()
            .map(|(k, (&source, beat))| WarpMarker { id: k as u32 + 1, beat, source })
            .collect();
        if self.stretch == StretchMode::Off {
            self.stretch = StretchMode::Tonal;
        }
    }

    pub fn move_marker(&mut self, id: u32, beat: f64) {
        move_warp_marker(&mut self.markers, id, beat);
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum ClipContent {
    Midi(MidiData),
    Audio(MediaRef),
    Video(MediaRef),
    Animation(super::Drawing),
}

/// What one slice plays, taken with it when it is copied: a MIDI clip's notes or a drawing's frames
/// from its start, or for a file, or a warped drawing, nothing to copy: its slices play the same.
#[derive(Clone, PartialEq, Debug)]
pub enum Material {
    Notes(Vec<Note>),
    Frames(Vec<super::Frame>),
    /// The file the slices play (none for a warped drawing's frames).
    Shared(Option<PathBuf>),
}

impl Material {
    /// A drawing with nothing drawn.
    fn blank_frame() -> Self {
        Material::Frames(vec![super::Frame { beat: 0.0, strokes: Default::default(), tween: false }])
    }
}

/// Slices copied, each with what it plays.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct SliceBoard {
    pub slices: Vec<super::Slice>,
    pub material: Vec<Material>,
    /// The beat of the content they were copied from that a paste puts where it pastes.
    pub origin: f64,
    /// The clip they were copied from: pasted back into it, they play the same material, linked.
    pub from: Option<super::Uid>,
}

/// A stretch of a clip's content copied: what plays there as written, to paste as notes or frames
/// (none for a file, which can't be written), and as slices with what they play, to paste sliced;
/// with the layers over it. All from its start.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct RangeBoard {
    pub length: f64,
    pub played: Option<Material>,
    pub sliced: SliceBoard,
    pub layers: Vec<super::note_ops::NoteLayer>,
    /// Which take the notes played from over the range, an unsliced MIDI clip's (0 the drawn
    /// notes): pasted back into that clip, they go into those takes, which the comp picks there.
    pub takes: Vec<CompSegment>,
    /// The clip it was taken from no longer has it as material (see `ClipContent::delete_range`):
    /// pasted sliced there too, it brings its own.
    pub gone: bool,
}

/// What a clip's slices play from, shared by every kind of clip: copying slices with it, setting it
/// down for slices of their own, and giving a slice a copy of its own.
impl ClipContent {
    /// The material from `a` to `b` of what the slices play from, starting at 0.
    pub fn material(&self, a: f64, b: f64) -> Material {
        match self {
            ClipContent::Midi(m) => Material::Notes(
                m.comped()
                    .into_iter()
                    .filter(|n| n.start < b - 1e-9 && n.end() > a + 1e-9)
                    .enumerate()
                    .map(|(i, n)| {
                        let mut part = if n.start < a { n.split_at(a).1 } else { n };
                        if part.end() > b {
                            part = part.split_at(b).0;
                        }
                        Note { id: i as u32 + 1, start: part.start - a, ..part }
                    })
                    .collect(),
            ),
            ClipContent::Animation(d) if !d.warped() => {
                // The frame showing at the start, then those changing inside.
                let mut frames: Vec<super::Frame> = d.strokes_at(a).map(|strokes| super::Frame { beat: 0.0, strokes, tween: false }).into_iter().collect();
                frames.extend(d.frames.iter().filter(|f| f.beat > a + 1e-9 && f.beat < b - 1e-9).map(|f| super::Frame { beat: f.beat - a, ..f.clone() }));
                Material::Frames(frames)
            }
            ClipContent::Animation(_) => Material::Shared(None),
            ClipContent::Audio(m) | ClipContent::Video(m) => Material::Shared(m.path.clone()),
        }
    }

    /// Sets `material`, `length` of it, down past everything the slices play from: where it starts.
    /// None when it is shared (a file), which the slices play where it is.
    fn place_material(&mut self, material: &Material, length: f64) -> Option<f64> {
        match (self, material) {
            (ClipContent::Midi(m), Material::Notes(notes)) => {
                let past = m.material_end();
                let start = m.slices.fresh_material(length, past);
                for n in notes {
                    let id = fresh_note_id(&m.notes);
                    m.notes.push(Note { id, start: start + n.start, ..n.clone() });
                }
                Some(start)
            }
            (ClipContent::Animation(d), Material::Frames(frames)) => {
                let past = d.frames.last().map_or(0.0, |f| f.beat);
                let start = d.slices.fresh_material(length, past);
                d.frames.extend(frames.iter().map(|f| super::Frame { beat: start + f.beat, ..f.clone() }));
                d.sort();
                Some(start)
            }
            _ => None,
        }
    }

    /// Copies of slices `ids`, each with what it plays.
    pub fn copy_slices(&self, ids: &std::collections::BTreeSet<u32>) -> SliceBoard {
        let slices: Vec<super::Slice> = self.slices().iter().filter(|s| ids.contains(&s.id)).copied().collect();
        let material = slices.iter().map(|s| self.material(s.source, s.source_end())).collect();
        let origin = slices.iter().map(|s| s.start).fold(f64::INFINITY, f64::min);
        SliceBoard { slices, material, origin, from: None }
    }

    /// The content from `a` to `b` copied (see `RangeBoard`).
    pub fn copy_range(&self, a: f64, b: f64) -> RangeBoard {
        use super::slices::Span;
        let played = match self {
            ClipContent::Midi(m) => {
                let comped = m.comped();
                let heard = if m.slices.is_empty() { comped } else { m.slices.notes(&comped, a, b) };
                Some(Material::Notes(
                    heard
                        .into_iter()
                        .filter(|n| n.start >= a - 1e-9 && n.start < b - 1e-9)
                        .enumerate()
                        .map(|(i, n)| {
                            let n = if n.end() > b { n.split_at(b).0 } else { n };
                            Note { id: i as u32 + 1, start: n.start - a, ..n }
                        })
                        .collect(),
                ))
            }
            ClipContent::Animation(d) if d.slices.is_empty() && !d.warped() => Some(self.material(a, b)),
            _ => None,
        };
        // As slices: the clip's there, cut to the range, or one playing it as it is.
        let slices: Vec<super::Slice> = if self.slices().is_empty() {
            vec![super::Slice { id: 0, start: a, length: b - a, source: a, reversed: false, fade_in: 0.0, fade_out: 0.0, crossfade: 0.0 }]
        } else {
            self.slices().iter().filter(|s| s.start < b - 1e-9 && s.end() > a + 1e-9).map(|s| s.part(s.start.max(a), s.end().min(b))).collect()
        };
        let material = slices.iter().map(|s| self.material(s.source, s.source_end())).collect();
        let layers = match self {
            ClipContent::Midi(m) => m
                .layers
                .iter()
                .filter(|l| l.start < b - 1e-9 && l.end > a + 1e-9)
                .map(|l| super::note_ops::NoteLayer { start: l.start.max(a) - a, end: l.end.min(b) - a, ..l.clone() })
                .collect(),
            _ => Vec::new(),
        };
        let takes = match self {
            ClipContent::Midi(m) if m.slices.is_empty() => m.comp_over(a, b),
            _ => Vec::new(),
        };
        RangeBoard { length: b - a, played, sliced: SliceBoard { slices, material, origin: a, from: None }, layers, takes, gone: false }
    }

    /// Pastes `board` at `at` of the content: as written, notes or frames over what was there, or
    /// `sliced`, as slices (see `paste_slices`, and `linked`). What can't be written (a file, a
    /// sliced or warped drawing) pastes sliced. The content runs over `extent`. Says whether
    /// anything was pasted. The layers are the caller's to add, with ids of their own.
    pub fn paste_range(&mut self, board: &RangeBoard, at: f64, extent: (f64, f64), sliced: bool, linked: bool) -> bool {
        match (sliced, &board.played, &mut *self) {
            (false, Some(Material::Notes(notes)), ClipContent::Midi(m)) => m.write_notes(at, board.length, notes, extent, if linked { &board.takes } else { &[] }),
            (false, Some(Material::Frames(frames)), ClipContent::Animation(d)) if d.slices.is_empty() && !d.warped() => {
                let end = at + board.length;
                // What shows after the range shows on there as it did.
                let after = d.strokes_at(end);
                d.frames.retain(|f| f.beat < at - 1e-9 || f.beat >= end - 1e-9);
                if let Some(strokes) = after.filter(|_| !d.frames.iter().any(|f| (f.beat - end).abs() < 1e-9)) {
                    d.frames.push(super::Frame { beat: end, strokes, tween: false });
                }
                d.frames.extend(frames.iter().map(|f| super::Frame { beat: at + f.beat, ..f.clone() }));
                d.sort();
                true
            }
            _ => !self.paste_slices(&board.sliced, at, extent, linked).is_empty(),
        }
    }

    /// Makes the content from `a` to `b` silent, the rest playing as it did. Notes and frames go
    /// from what plays there; a file, or a sliced or warped drawing, which can't be written, is
    /// opened there (see `open_range`). Says whether it could.
    pub fn delete_range(&mut self, a: f64, b: f64, extent: (f64, f64)) -> bool {
        match self {
            ClipContent::Midi(m) => {
                m.delete_range(a, b - a);
                true
            }
            ClipContent::Animation(d) if d.slices.is_empty() && !d.warped() => {
                let blank = RangeBoard { length: b - a, played: Some(Material::blank_frame()), ..Default::default() };
                self.paste_range(&blank, a, extent, false, false)
            }
            _ => self.open_range(a, b, extent),
        }
    }

    /// Leaves no slice from `a` to `b` of the content, what the slices play staying as it is (see
    /// `Slices::open`). Notes or frames of which no slice would be left get one of their own there,
    /// with nothing in it. Says whether it could: a file nothing of which would be left stays as it was.
    pub fn open_range(&mut self, a: f64, b: f64, extent: (f64, f64)) -> bool {
        let before = self.slices().clone();
        if self.slices_mut().open(a, b, extent) {
            return true;
        }
        let nothing = match self {
            ClipContent::Midi(_) => Material::Notes(Vec::new()),
            _ => Material::blank_frame(),
        };
        match self.place_material(&nothing, b - a) {
            Some(start) => {
                self.slices_mut().insert(a, b - a, start);
                true
            }
            None => {
                *self.slices_mut() = before;
                false
            }
        }
    }

    /// Duplicates the content from `a` to `b` sliced: cuts it into slices there and places linked
    /// copies of them from `b`, playing the same material. Says whether it did.
    pub fn duplicate_range_sliced(&mut self, a: f64, b: f64, extent: (f64, f64)) -> bool {
        let slices = self.slices_mut();
        slices.begin(extent);
        slices.cut(a, extent);
        slices.cut(b, extent);
        let range: Vec<super::Slice> = slices.iter().filter(|s| s.start >= a - 1e-9 && s.end() <= b + 1e-9).copied().collect();
        !range.is_empty() && !slices.paste_from(&range, b, a).is_empty()
    }

    /// Pastes `board` from `at` of the content, over what is there. `linked`, into the clip they
    /// were copied from, the slices play the same material as the ones copied, as duplicates do;
    /// otherwise each gets a copy of what it plays of its own (a file's slices play the same file,
    /// so they go only into a clip of it). The content runs over `extent` when the clip isn't sliced
    /// yet. Gives the new slices' ids.
    pub fn paste_slices(&mut self, board: &SliceBoard, at: f64, extent: (f64, f64), linked: bool) -> Vec<u32> {
        let file = |c: &ClipContent| match c {
            ClipContent::Audio(m) | ClipContent::Video(m) => Some(m.path.clone()),
            _ => None,
        };
        let fits = board.material.iter().all(|m| match m {
            Material::Shared(Some(path)) => file(self) == Some(Some(path.clone())),
            Material::Shared(None) => matches!(self, ClipContent::Animation(_)),
            Material::Notes(_) => matches!(self, ClipContent::Midi(_)),
            Material::Frames(_) => matches!(self, ClipContent::Animation(_)),
        });
        if !fits || board.slices.is_empty() {
            return Vec::new();
        }
        self.slices_mut().begin(extent);
        let mut placed = Vec::new();
        for (s, m) in board.slices.iter().zip(&board.material) {
            let mut s = *s;
            if !linked && let Some(start) = self.place_material(m, s.length) {
                s.source = start;
            }
            placed.push(s);
        }
        self.slices_mut().paste_from(&placed, at, board.origin)
    }

    /// Joins slices `ids` into one (see `Slices::join`). A MIDI clip's slices that don't play on from
    /// each other join as what they play: the notes heard over them set down as material of the
    /// joined slice's own. Gives the joined slice's id: none when they can't be joined (a file's or
    /// a drawing's slices that don't play on from each other).
    pub fn join_slices(&mut self, ids: &[u32]) -> Option<u32> {
        if let Some(id) = self.slices_mut().join(ids, None) {
            return Some(id);
        }
        let ClipContent::Midi(m) = &*self else { return None };
        let picked: Vec<super::Slice> = m.slices.iter().filter(|s| ids.contains(&s.id)).copied().collect();
        if picked.len() < 2 {
            return None;
        }
        let a = picked.iter().map(|s| s.start).fold(f64::INFINITY, f64::min);
        let b = picked.iter().map(|s| s.end()).fold(f64::NEG_INFINITY, f64::max);
        let heard: Vec<Note> = m
            .slices
            .notes(&m.comped(), a, b)
            .into_iter()
            .filter(|n| n.start >= a - 1e-9 && n.start < b - 1e-9)
            .map(|n| {
                let n = if n.end() > b { n.split_at(b).0 } else { n };
                Note { start: n.start - a, ..n }
            })
            .collect();
        let source = self.place_material(&Material::Notes(heard), b - a)?;
        self.slices_mut().join(ids, Some(source))
    }

    /// Makes the content from `a` to `b` one slice: cut at both, the slices between joined (see
    /// `join_slices`). The content runs over `extent` when the clip isn't sliced yet. Gives the
    /// slice's id: none where it can't be one (a file's slices there that don't play on).
    pub fn slice_range(&mut self, a: f64, b: f64, extent: (f64, f64)) -> Option<u32> {
        let slices = self.slices_mut();
        slices.begin(extent);
        slices.cut(a, extent);
        slices.cut(b, extent);
        let inside: Vec<u32> = slices.iter().filter(|s| s.start >= a - 1e-9 && s.end() <= b + 1e-9).map(|s| s.id).collect();
        match inside[..] {
            [only] => Some(only),
            [] => None,
            _ => self.join_slices(&inside),
        }
    }

    /// Gives slice `id` a copy of what it plays of its own, so editing it no longer changes the
    /// slices it shared that with. Says whether it did: a file's slices play the file as it is.
    pub fn unlink_slice(&mut self, id: u32) -> bool {
        let Some(s) = self.slices().get(id).copied() else { return false };
        let material = self.material(s.source, s.source_end());
        let Some(start) = self.place_material(&material, s.length) else { return false };
        self.slices_mut().slip_to(id, start)
    }
}

impl ClipContent {
    /// Its slices: every kind of clip has them.
    pub fn slices(&self) -> &Slices {
        match self {
            ClipContent::Midi(m) => &m.slices,
            ClipContent::Audio(m) | ClipContent::Video(m) => &m.slices,
            ClipContent::Animation(d) => &d.slices,
        }
    }

    pub fn slices_mut(&mut self) -> &mut Slices {
        match self {
            ClipContent::Midi(m) => &mut m.slices,
            ClipContent::Audio(m) | ClipContent::Video(m) => &mut m.slices,
            ClipContent::Animation(d) => &mut d.slices,
        }
    }
}

/// Warping, alike for every clip played from a source of its own: an audio or video file, or a
/// drawing's frames.
impl ClipContent {
    /// The markers of a warped clip.
    pub fn warp_markers(&self) -> Option<&[WarpMarker]> {
        match self {
            ClipContent::Audio(m) | ClipContent::Video(m) => m.warped().then_some(&m.markers[..]),
            ClipContent::Animation(d) => d.warped().then_some(&d.markers[..]),
            ClipContent::Midi(_) => None,
        }
    }

    /// Puts a marker at `beat`, warping the clip first (from 0 to `end`) when it isn't yet; the
    /// marker there when there is one already.
    pub fn add_warp_marker(&mut self, beat: f64, end: f64, seconds_per_beat: f64) -> Option<u32> {
        let markers = match self {
            ClipContent::Audio(m) | ClipContent::Video(m) => {
                m.enable_warp(end, seconds_per_beat);
                m.add_marker(beat, seconds_per_beat);
                &m.markers
            }
            ClipContent::Animation(d) => {
                d.enable_warp(end);
                d.add_marker(beat);
                &d.markers
            }
            ClipContent::Midi(_) => return None,
        };
        markers.iter().find(|w| (w.beat - beat).abs() < 1e-6).map(|w| w.id)
    }

    pub fn move_warp_marker(&mut self, id: u32, beat: f64) {
        match self {
            ClipContent::Audio(m) | ClipContent::Video(m) => m.move_marker(id, beat),
            ClipContent::Animation(d) => move_warp_marker(&mut d.markers, id, beat),
            ClipContent::Midi(_) => {}
        }
    }

    /// Takes marker `id` away, keeping the two a warp needs.
    pub fn remove_warp_marker(&mut self, id: u32) -> bool {
        let markers = match self {
            ClipContent::Audio(m) | ClipContent::Video(m) => &mut m.markers,
            ClipContent::Animation(d) => &mut d.markers,
            ClipContent::Midi(_) => return false,
        };
        let before = markers.len();
        if before > 2 {
            markers.retain(|w| w.id != id);
        }
        markers.len() < before
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Clip {
    pub id: Uid,
    /// Clips with the same link are clones: editing one edits all of them (see `Shared`).
    pub link: Option<Uid>,
    pub name: String,
    pub color: Option<Color32>,
    pub start: f64,
    pub length: f64,
    pub offset: f64,
    pub muted: bool,
    pub content: ClipContent,
    pub loop_region: Option<(f64, f64)>,
    pub fade_in: f64,
    pub fade_out: f64,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Piece {
    pub start: f64,
    pub end: f64,
    pub content: f64,
}

impl Clip {
    /// Its slices `ids` copied, marked as its own (see `SliceBoard::from`).
    pub fn copy_slices(&self, ids: &std::collections::BTreeSet<u32>) -> SliceBoard {
        SliceBoard { from: Some(self.id), ..self.content.copy_slices(ids) }
    }

    /// Its content from `a` to `b` copied, the slices marked as its own.
    pub fn copy_range(&self, a: f64, b: f64) -> RangeBoard {
        let mut board = self.content.copy_range(a, b);
        board.sliced.from = Some(self.id);
        board
    }

    pub fn new(id: Uid, name: String, kind: ClipKind, start: f64, length: f64) -> Self {
        let content = match kind {
            ClipKind::Midi => ClipContent::Midi(MidiData::default()),
            ClipKind::Audio => ClipContent::Audio(MediaRef::default()),
            ClipKind::Video => ClipContent::Video(MediaRef::default()),
            ClipKind::Animation => ClipContent::Animation(super::Drawing::default()),
        };
        Self {
            id,
            link: None,
            name,
            color: None,
            start,
            length,
            offset: 0.0,
            muted: false,
            content,
            loop_region: None,
            fade_in: 0.0,
            fade_out: 0.0,
        }
    }

    /// Whether it is on the grid, and so plays swung: notes and drawings always, a file when it is
    /// warped or stretched to the song.
    pub fn on_grid(&self) -> bool {
        match &self.content {
            ClipContent::Midi(_) | ClipContent::Animation(_) => true,
            ClipContent::Audio(m) | ClipContent::Video(m) => m.warped() || m.stretched(),
        }
    }

    pub fn fades(&self) -> (f64, f64) {
        let fin = self.fade_in.clamp(0.0, self.length);
        (fin, self.fade_out.clamp(0.0, self.length - fin))
    }

    pub fn fade_gain(&self, beat: f64) -> f32 {
        let (fin, fout) = self.fades();
        let t = beat - self.start;
        let mut g = 1.0;
        if fin > 1e-9 && t < fin {
            g *= fade_curve((t / fin).clamp(0.0, 1.0));
        }
        if fout > 1e-9 && t > self.length - fout {
            g *= fade_curve(((self.length - t) / fout).clamp(0.0, 1.0));
        }
        g as f32
    }

    pub fn next_jump(&self, t: f64, horizon: f64) -> Option<f64> {
        let (ClipContent::Audio(m) | ClipContent::Video(m)) = &self.content else { return None };
        let c0 = self.content_at(t);
        let (p0, r0) = (m.slices.play(c0), m.slices.reversed_at(c0));
        let continuous = |dt: f64| {
            let c = self.content_at(t + dt);
            m.slices.reversed_at(c) == r0
                && match (m.slices.play(c), p0) {
                    (Some(p), Some(p0)) => (p - if r0 { p0 - dt } else { p0 + dt }).abs() < 1e-6,
                    (None, None) => true,
                    _ => false,
                }
        };
        let steps = 24;
        let mut previous = 0.0;
        for k in 1..=steps {
            let dt = horizon * k as f64 / steps as f64;
            if t + dt >= self.length {
                return None;
            }
            if !continuous(dt) {
                let (mut lo, mut hi) = (previous, dt);
                for _ in 0..40 {
                    let mid = (lo + hi) * 0.5;
                    if continuous(mid) {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                return Some(self.content_at(t + hi));
            }
            previous = dt;
        }
        None
    }

    pub fn visible_content(&self) -> (f64, f64) {
        self.active_loop().unwrap_or((self.offset, self.offset + self.length))
    }

    pub fn reverse_range(&mut self, start: f64, end: f64) -> bool {
        let ranges: Vec<(f64, f64)> = self
            .pieces()
            .into_iter()
            .filter_map(|p| {
                let (s, e) = (start.max(p.start), end.min(p.end));
                (e - s > 1e-9).then_some((p.content + s - p.start, p.content + e - p.start))
            })
            .collect();
        let mut done = Vec::new();
        for (a, b) in ranges {
            if done.iter().any(|(x, y): &(f64, f64)| (x - a).abs() < 1e-9 && (y - b).abs() < 1e-9) {
                continue;
            }
            done.push((a, b));
            self.reverse_content(a, b);
        }
        !done.is_empty()
    }

    pub fn reverse_content(&mut self, a: f64, b: f64) {
        let extent = self.visible_content();
        self.content.slices_mut().reverse(a, b, extent);
    }

    pub fn active_loop(&self) -> Option<(f64, f64)> {
        self.loop_region.filter(|(a, b)| b - a > 1e-6)
    }

    /// Makes a looped clip's loop reach `end` of its content, so what was put there plays: a range
    /// duplicated or pasted past the loop's end grows the loop. Says whether it grew.
    pub fn grow_loop_to(&mut self, end: f64) -> bool {
        match self.active_loop() {
            Some((a, b)) if end > b + 1e-9 => {
                self.loop_region = Some((a, end));
                true
            }
            _ => false,
        }
    }

    pub fn retime(&mut self, seconds_per_beat: f64, change: impl FnOnce(&mut MediaRef, f64)) {
        let origin = self.start - self.offset;
        let (offset, length, region) = (self.offset, self.length, self.loop_region);
        let (ClipContent::Audio(m) | ClipContent::Video(m)) = &mut self.content else { return };
        let window = (m.source_at(offset, seconds_per_beat), m.source_at(offset + length, seconds_per_beat));
        let looped = region.map(|(a, b)| (m.source_at(a, seconds_per_beat), m.source_at(b, seconds_per_beat)));
        let before = m.clone();
        change(m, origin);
        // The slices keep the moments of the file they start and play from.
        let after = m.clone();
        m.slices.remap(&|beat| after.beat_at(before.source_at(beat, seconds_per_beat), seconds_per_beat));
        let from = m.beat_at(window.0, seconds_per_beat);
        let to = m.beat_at(window.1, seconds_per_beat);
        let looped = looped.map(|(a, b)| (m.beat_at(a, seconds_per_beat), m.beat_at(b, seconds_per_beat)));
        self.start = (origin + from).max(0.0);
        self.offset = self.start - origin;
        self.length = (to - self.offset).max(1.0 / 32.0);
        self.loop_region = looped;
    }

    /// Stretches the clip to `length` from its start: its file plays evenly faster or slower, the
    /// same part of it filling the new length. A clip that isn't stretched or warped yet starts
    /// from the file as it plays now (`seconds_per_beat`); a warped one keeps its warp, scaled.
    pub fn stretch_to(&mut self, length: f64, seconds_per_beat: f64) {
        let k = length / self.length.max(1e-9);
        if !(k.is_finite() && k > 0.0) || (k - 1.0).abs() < 1e-12 {
            return;
        }
        match &mut self.content {
            ClipContent::Audio(m) | ClipContent::Video(m) => {
                if m.stretch == StretchMode::Off {
                    m.stretch = StretchMode::Tonal;
                }
                if m.warped() {
                    for w in &mut m.markers {
                        w.beat *= k;
                    }
                } else {
                    let tempo = m.tempo.filter(|_| m.stretched()).unwrap_or(super::tempo_from_beat(seconds_per_beat));
                    m.tempo = Some(tempo * k);
                }
                m.slices.scale(k);
            }
            // A drawing's frames come further apart or closer together, or its warp does.
            ClipContent::Animation(d) if d.warped() => {
                for w in &mut d.markers {
                    w.beat *= k;
                }
                d.slices.scale(k);
            }
            ClipContent::Animation(d) => {
                for f in &mut d.frames {
                    f.beat *= k;
                }
                d.slices.scale(k);
            }
            ClipContent::Midi(_) => return,
        }
        self.offset *= k;
        self.length = length;
        self.loop_region = self.loop_region.map(|(a, b)| (a * k, b * k));
        self.fade_in *= k;
        self.fade_out *= k;
    }

    pub fn content_at(&self, t: f64) -> f64 {
        let c = self.offset + t;
        match self.active_loop() {
            Some((a, b)) => a + (c - a).rem_euclid(b - a),
            None => c,
        }
    }

    pub fn pieces(&self) -> Vec<Piece> {
        let Some((a, b)) = self.active_loop() else {
            return vec![Piece { start: self.start, end: self.end(), content: self.offset }];
        };
        let mut out = Vec::new();
        let mut t = 0.0;
        while t < self.length - 1e-9 && out.len() < 4096 {
            let mut c = self.content_at(t);
            if b - c < 1e-9 {
                c = a;
            }
            let len = (b - c).min(self.length - t);
            out.push(Piece { start: self.start + t, end: self.start + t + len, content: c });
            t += len;
        }
        out
    }

    /// What a MIDI clip plays, in song beats: its notes as it plays them (see `MidiData::played`),
    /// repeated by its loop and cut where each piece of it ends; `keep` choosing among its comped
    /// notes. Nothing for other clips.
    pub fn laid_notes(&self, keep: &dyn Fn(u32) -> bool) -> Vec<Note> {
        let ClipContent::Midi(midi) = &self.content else { return Vec::new() };
        let pieces = self.pieces();
        let Some((a, b)) = pieces.iter().map(|p| (p.content, p.content + p.end - p.start)).reduce(|x, y| (x.0.min(y.0), x.1.max(y.1))) else { return Vec::new() };
        let played = midi.played_with(a, b, keep);
        let mut laid = Vec::new();
        for piece in pieces {
            let span = piece.end - piece.start;
            for note in &played {
                let rel = note.start - piece.content;
                if rel < 0.0 || rel >= span {
                    continue;
                }
                let start = piece.start + rel;
                laid.push(Note { start, length: (start + note.length).min(piece.end) - start, ..note.clone() });
            }
        }
        laid
    }

    pub fn project_beat(&self, content: f64, near: f64) -> f64 {
        self.pieces()
            .iter()
            .filter(|p| content >= p.content - 1e-9 && content <= p.content + (p.end - p.start) + 1e-9)
            .map(|p| p.start + content - p.content)
            .min_by(|a, b| (a - near).abs().total_cmp(&(b - near).abs()))
            .unwrap_or(self.start + content - self.offset)
    }

    pub fn end(&self) -> f64 {
        self.start + self.length
    }

    pub fn tint(&self, track: Color32) -> Color32 {
        self.color.unwrap_or(track)
    }

    pub fn kind(&self) -> ClipKind {
        match self.content {
            ClipContent::Midi(_) => ClipKind::Midi,
            ClipContent::Audio(_) => ClipKind::Audio,
            ClipContent::Video(_) => ClipKind::Video,
            ClipContent::Animation(_) => ClipKind::Animation,
        }
    }

    pub fn allows_negative_offset(&self) -> bool {
        matches!(self.content, ClipContent::Midi(_)) || self.active_loop().is_some()
    }

    /// What linked clones have in common. Where each one sits (start, length, offset), its fades and
    /// whether it's muted stay its own, so trimming one placement doesn't trim the others.
    pub fn shared(&self) -> Shared {
        Shared { name: self.name.clone(), color: self.color, content: self.content.clone(), loop_region: self.loop_region }
    }

    pub fn set_shared(&mut self, shared: &Shared) {
        self.name = shared.name.clone();
        self.color = shared.color;
        self.content = shared.content.clone();
        self.loop_region = shared.loop_region;
    }

    /// Same content, loop and placement window: what "identical" means when linking clips.
    pub fn identical(&self, other: &Clip) -> bool {
        self.content == other.content && self.loop_region == other.loop_region && (self.length - other.length).abs() < 1e-9 && (self.offset - other.offset).abs() < 1e-9
    }

    pub fn trimmed(&self, start: f64, end: f64) -> Option<Clip> {
        let s = start.max(self.start);
        let e = end.min(self.end());
        if e - s <= 1e-9 {
            return None;
        }
        let mut clip = self.clone();
        clip.offset += s - self.start;
        clip.start = s;
        clip.length = e - s;
        if s > self.start + 1e-9 {
            clip.fade_in = 0.0;
        }
        if e < self.end() - 1e-9 {
            clip.fade_out = 0.0;
        }
        Some(clip)
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Shared {
    pub name: String,
    pub color: Option<Color32>,
    pub content: ClipContent,
    pub loop_region: Option<(f64, f64)>,
}

pub fn fade_curve(x: f64) -> f64 {
    (x * std::f64::consts::FRAC_PI_2).sin()
}

#[cfg(test)]
mod comp_tests {
    use super::*;

    fn note(id: u32, pitch: u8, start: f64, length: f64) -> Note {
        Note { id, ..Note::new(pitch, start, length, 0.8) }
    }

    fn shape(notes: &[Note]) -> Vec<(u8, f64, f64)> {
        notes.iter().map(|n| (n.pitch, n.start, n.end())).collect()
    }

    /// Drawn notes held over the bar, and a take picked over its second beat.
    fn comped() -> MidiData {
        let mut m = MidiData { notes: vec![note(1, 60, 0.0, 4.0)], ..Default::default() };
        m.takes.push(Take { id: 1, notes: vec![note(1, 72, 0.0, 4.0), note(2, 74, 1.25, 0.5)] });
        m.comp_range(1, 1.0, 2.0);
        m
    }

    #[test]
    fn the_comp_picks_takes_without_copying_them() {
        let m = comped();
        assert_eq!(shape(&m.comped()), vec![(60, 0.0, 1.0), (72, 1.0, 2.0), (74, 1.25, 1.75), (60, 2.0, 4.0)], "the drawn note resumes after the take's stretch");
        assert_eq!(shape(&m.notes), vec![(60, 0.0, 4.0)], "the drawn notes stay as they were");
        let mut back = m.clone();
        back.comp_range(0, 0.0, 4.0);
        assert!(back.comp.is_empty());
        assert_eq!(shape(&back.comped()), vec![(60, 0.0, 4.0)], "picking the drawn notes again brings them back whole");
    }

    #[test]
    fn edits_go_to_the_take_they_came_from_and_new_notes_to_the_take_playing_there() {
        let mut m = comped();
        let mut edited = m.comped();
        let high = edited.iter_mut().find(|n| n.pitch == 74).unwrap();
        high.pitch = 76;
        edited.retain(|n| !(n.pitch == 60 && n.start > 1.0));
        let id = m.fresh_comped_id(1.5, &edited.iter().map(|n| n.id).collect::<Vec<_>>());
        edited.push(Note { id, ..Note::new(79, 1.5, 0.25, 0.8) });
        edited.push(Note { id: 999, ..Note::new(48, 3.0, 0.5, 0.8) });
        m.set_comped(edited);
        assert_eq!(m.takes[0].notes.iter().map(|n| n.pitch).collect::<Vec<_>>(), vec![72, 76, 79], "the edit and the note drawn in the take's stretch are the take's");
        assert_eq!(shape(&m.notes), vec![(48, 3.0, 3.5)], "taking a part away takes its note; one drawn elsewhere is a drawn note");
    }

    #[test]
    fn notes_pasted_go_into_the_takes_they_were_copied_from_which_the_comp_then_picks() {
        // Take 1 over the first bar, take 2 over the second, the drawn notes after.
        let notes = |ns: &[(u32, u8, f64)]| ns.iter().map(|(id, p, s)| note(*id, *p, *s, 0.5)).collect::<Vec<_>>();
        let mut m = MidiData { notes: notes(&[(1, 48, 8.0), (2, 50, 9.0)]), ..Default::default() };
        m.takes.push(Take { id: 1, notes: notes(&[(1, 60, 0.0), (2, 62, 1.0), (3, 64, 5.0)]) });
        m.takes.push(Take { id: 2, notes: notes(&[(1, 72, 4.0), (2, 74, 5.0), (3, 76, 6.5)]) });
        m.comp_range(1, 0.0, 4.0);
        m.comp_range(2, 4.0, 8.0);
        let mut c = ClipContent::Midi(m);
        let midi = |c: &ClipContent| match c {
            ClipContent::Midi(m) => m.clone(),
            _ => unreachable!(),
        };
        let take = |m: &MidiData, t: u32| shape(&m.takes.iter().find(|x| x.id == t).unwrap().notes);
        let board = c.copy_range(0.0, 2.0);
        assert_eq!(board.takes, vec![CompSegment { start: 0.0, end: 2.0, take: 1 }]);
        // Into the clip it came from, at the second bar, where take 2 plays.
        assert!(c.paste_range(&board, 4.0, (0.0, 16.0), false, true));
        let m = midi(&c);
        assert_eq!(take(&m, 1), vec![(60, 0.0, 0.5), (62, 1.0, 1.5), (60, 4.0, 4.5), (62, 5.0, 5.5)], "the take they came from has them, its 64 at 5 gone under them");
        assert_eq!(take(&m, 2), vec![(72, 4.0, 4.5), (74, 5.0, 5.5), (76, 6.5, 7.0)], "the take that played there keeps its notes");
        assert_eq!(m.comp_over(4.0, 8.0), vec![CompSegment { start: 0.0, end: 2.0, take: 1 }, CompSegment { start: 2.0, end: 4.0, take: 2 }], "and the comp picks it over the pasted range");
        assert_eq!(shape(&m.comped()).into_iter().filter(|n| n.1 >= 4.0 && n.1 < 6.0).collect::<Vec<_>>(), vec![(60, 4.0, 4.5), (62, 5.0, 5.5)], "what plays is what was pasted");
        // Drawn notes copied and pasted over take 1: into the drawn notes, which then play there.
        let board = c.copy_range(8.0, 10.0);
        assert_eq!(board.takes, vec![CompSegment { start: 0.0, end: 2.0, take: 0 }]);
        assert!(c.paste_range(&board, 1.0, (0.0, 16.0), false, true));
        let m = midi(&c);
        let mut drawn = shape(&m.notes);
        drawn.sort_by(|a, b| a.1.total_cmp(&b.1));
        assert_eq!(drawn, vec![(48, 1.0, 1.5), (50, 2.0, 2.5), (48, 8.0, 8.5), (50, 9.0, 9.5)]);
        assert_eq!(take(&m, 1)[1], (62, 1.0, 1.5), "take 1's note there stays in it, no longer picked");
        assert_eq!(m.take_at(0.5), 1);
        assert_eq!(m.take_at(1.5), 0);
        assert_eq!(m.take_at(3.5), 1);
        // A range over two takes pastes each part into its own.
        let board = c.copy_range(5.0, 7.0);
        assert_eq!(board.takes, vec![CompSegment { start: 0.0, end: 1.0, take: 1 }, CompSegment { start: 1.0, end: 2.0, take: 2 }]);
        assert!(c.paste_range(&board, 12.0, (0.0, 16.0), false, true));
        let m = midi(&c);
        assert_eq!(take(&m, 1).last(), Some(&(62, 12.0, 12.5)));
        assert_eq!(take(&m, 2).last(), Some(&(76, 13.5, 14.0)));
        assert_eq!(m.comp_over(12.0, 14.0), board.takes);
        // Into another clip, which hasn't those takes, they go where its comp plays, as before.
        let mut other = ClipContent::Midi(MidiData { takes: vec![Take { id: 2, notes: Vec::new() }], comp: vec![CompSegment { start: 0.0, end: 8.0, take: 2 }], ..Default::default() });
        let board = c.copy_range(0.0, 2.0);
        assert!(other.paste_range(&board, 0.0, (0.0, 8.0), false, false));
        let o = midi(&other);
        assert_eq!(o.comp, vec![CompSegment { start: 0.0, end: 8.0, take: 2 }]);
        assert_eq!(take(&o, 2), vec![(60, 0.0, 0.5), (48, 1.0, 1.5)], "what played there, from take 1 and the drawn notes");
    }

    #[test]
    fn a_note_lengthened_past_where_its_take_plays_takes_its_take_along() {
        let mut m = comped();
        // The take's 74 lengthened from 1.75 to 2.5, past the end of its take's stretch (2), frame
        // after frame as a drag does: each from what the comp played the frame before.
        for _ in 0..5 {
            let mut edited = m.comped();
            let high = edited.iter_mut().find(|n| n.pitch == 74).unwrap();
            high.length = 1.25;
            m.set_comped(edited);
        }
        assert_eq!(shape(&m.takes[0].notes), vec![(72, 0.0, 4.0), (74, 1.25, 2.5)], "lengthened once, not again each frame");
        assert_eq!(m.comp, vec![CompSegment { start: 1.0, end: 2.5, take: 1 }], "its take plays as far as it now does");
        assert_eq!(shape(&m.comped()), vec![(60, 0.0, 1.0), (72, 1.0, 2.5), (74, 1.25, 2.5), (60, 2.5, 4.0)]);
        // Shortened, it ends sooner; moved, it goes where it is put.
        let mut edited = m.comped();
        edited.iter_mut().find(|n| n.pitch == 74).unwrap().length = 0.25;
        m.set_comped(edited);
        assert_eq!(shape(&m.takes[0].notes)[1], (74, 1.25, 1.5));
        assert_eq!(m.comp, vec![CompSegment { start: 1.0, end: 2.5, take: 1 }], "the comp stays");
        // A drawn note lengthened into a take's stretch gets it back for the drawn notes.
        let mut edited = m.comped();
        edited.iter_mut().find(|n| n.pitch == 60 && n.start < 1.0).unwrap().length = 1.5;
        m.set_comped(edited);
        assert_eq!(shape(&m.notes), vec![(60, 0.0, 4.0)], "the drawn note was cut by the comp, so it grows by what was added to its part");
        assert_eq!(m.comp, vec![CompSegment { start: 1.5, end: 2.5, take: 1 }]);
    }

    #[test]
    fn a_looped_clip_plays_its_comp_through_its_slices_and_layers_in_every_pass() {
        use super::super::note_ops::{LayerKind, NoteLayer};
        let mut clip = Clip::new(super::super::Uid(1), "Loop".into(), ClipKind::Midi, 0.0, 8.0);
        clip.loop_region = Some((0.0, 4.0));
        let ClipContent::Midi(m) = &mut clip.content else { unreachable!() };
        m.notes = vec![note(1, 60, 0.1, 0.5), note(2, 62, 2.1, 0.5)];
        m.takes.push(Take { id: 1, notes: vec![note(1, 70, 2.3, 0.5)] });
        m.comp_range(1, 2.0, 4.0);
        // The first beat's slice plays again over the second.
        m.slices.cut(1.0, (0.0, 4.0));
        m.slices.cut(2.0, (0.0, 4.0));
        let second = m.slices.at(1.5).unwrap().id;
        m.slices.slip(second, 0.0);
        m.layers.push(NoteLayer::new(super::super::Uid(2), LayerKind::Quantize, 0.0, 4.0, 0.5));
        let laid: Vec<(u8, f64)> = clip.laid_notes(&|_| true).iter().map(|n| (n.pitch, n.start)).collect();
        assert_eq!(laid, vec![(60, 0.0), (60, 1.0), (70, 2.5), (60, 4.0), (60, 5.0), (70, 6.5)], "take, slices, quantize, then the loop");
    }
}

#[cfg(test)]
mod curve_part_tests {
    use super::*;

    fn at(curve: &[AutomationPoint], x: f64) -> f32 {
        automation_value(curve, x).unwrap_or(0.0)
    }

    #[test]
    fn a_stretch_of_a_curve_takes_what_was_drawn_and_the_rest_stays() {
        let kind = ExpressionKind::Pressure;
        let rising = vec![AutomationPoint::new(0.0, 0.0), AutomationPoint::new(1.0, 1.0)];
        let held = vec![AutomationPoint::new(0.0, 0.2), AutomationPoint::new(1.0, 0.2)];
        // The second half drawn flat: the first half rises as it did.
        let c = write_curve_part(&rising, 0.5, 1.0, &held, false, kind);
        assert!((at(&c, 0.25) - 0.25).abs() < 1e-4 && (at(&c, 0.75) - 0.2).abs() < 1e-4, "{c:?}");
        // A middle stretch, neither start nor end: both sides stay.
        let c = write_curve_part(&rising, 0.25, 0.75, &held, false, kind);
        assert!((at(&c, 0.1) - 0.1).abs() < 1e-4 && (at(&c, 0.5) - 0.2).abs() < 1e-4 && (at(&c, 0.9) - 0.9).abs() < 1e-4, "{c:?}");
        // Heard backwards, a rise drawn over it falls in the note.
        let c = write_curve_part(&[], 0.0, 0.5, &rising, true, kind);
        assert!((at(&c, 0.0) - 1.0).abs() < 1e-4 && (at(&c, 0.25) - 0.5).abs() < 1e-4 && at(&c, 0.75).abs() < 1e-4, "{c:?}");
        // Drawn again and again over a stretch ending where a step is, as a drag does: the rest of
        // the note goes on as it was, and no points pile up.
        let mut c = write_curve_part(&[], 0.0, 0.5, &[AutomationPoint::new(1.0, 0.4)], false, kind);
        for v in [0.5, 0.6, 0.7] {
            let shown = split_curve(&c, 0.5, kind).0;
            let mut drawn = shown.clone();
            drawn.last_mut().unwrap().value = v;
            c = write_curve_part(&c, 0.0, 0.5, &drawn, false, kind);
        }
        assert!(c.len() <= 3 && (at(&c, 0.5) - 0.7).abs() < 1e-4 && at(&c, 0.75).abs() < 1e-4, "{c:?}");
        // A stretch in the middle read back, as the editor reads a part each frame, is what was
        // written, its first point too.
        let part = vec![AutomationPoint::new(0.0, 0.9), AutomationPoint::new(0.5, 0.3), AutomationPoint::new(1.0, 0.6)];
        let c = write_curve_part(&rising, 0.25, 0.75, &part, false, kind);
        let (_, after) = split_curve(&c, 0.25, kind);
        let (back, _) = split_curve(&after, 2.0 / 3.0, kind);
        let values: Vec<(f64, f32)> = back.iter().map(|p| ((p.beat * 1e6).round() / 1e6, (p.value * 1e4).round() / 1e4)).collect();
        assert_eq!(values, vec![(0.0, 0.9), (0.5, 0.3), (1.0, 0.6)]);
        // Drawn back to rest everywhere, the note has no curve.
        assert!(write_curve_part(&[], 0.3, 0.6, &[], false, kind).is_empty());
    }
}

#[cfg(test)]
mod material_tests {
    use super::*;
    use std::collections::BTreeSet;

    fn sliced() -> ClipContent {
        let mut m = MidiData { notes: vec![Note { id: 1, ..Note::new(60, 0.5, 0.5, 0.8) }, Note { id: 2, ..Note::new(64, 2.5, 0.5, 0.8) }], ..Default::default() };
        m.slices.cut(2.0, (0.0, 4.0));
        ClipContent::Midi(m)
    }

    fn played(c: &ClipContent) -> Vec<(u8, f64)> {
        let ClipContent::Midi(m) = c else { unreachable!() };
        m.played(0.0, 16.0).iter().map(|n| (n.pitch, n.start)).collect()
    }

    fn raise_first(c: &mut ClipContent) {
        let ClipContent::Midi(m) = c else { unreachable!() };
        m.notes.iter_mut().find(|n| n.id == 1).unwrap().pitch = 61;
    }

    #[test]
    fn slices_pasted_into_their_clip_are_linked_and_elsewhere_get_a_copy() {
        let mut c = sliced();
        let first = c.slices().at(1.0).unwrap().id;
        let board = c.copy_slices(&BTreeSet::from([first]));
        let linked = c.paste_slices(&board, 4.0, (0.0, 4.0), true);
        assert_eq!(linked.len(), 1);
        // As a paste into another clip is: with a copy of its own.
        let copy = c.paste_slices(&board, 8.0, (0.0, 4.0), false);
        assert_eq!(copy.len(), 1);
        assert_eq!(played(&c), vec![(60, 0.5), (64, 2.5), (60, 4.5), (60, 8.5)]);
        raise_first(&mut c);
        assert_eq!(played(&c), vec![(61, 0.5), (64, 2.5), (61, 4.5), (60, 8.5)], "the linked paste follows the edit, the copy keeps its own");
        assert!(c.unlink_slice(linked[0]));
        let ClipContent::Midi(m) = &mut c else { unreachable!() };
        m.notes.iter_mut().find(|n| n.id == 1).unwrap().pitch = 62;
        assert_eq!(played(&c), vec![(62, 0.5), (64, 2.5), (61, 4.5), (60, 8.5)], "unlinked, it keeps what it played");
    }

    #[test]
    fn midi_slices_that_dont_play_on_join_as_what_they_play() {
        let mut c = sliced();
        let (first, second) = (c.slices().at(1.0).unwrap().id, c.slices().at(3.0).unwrap().id);
        // The second plays the first's beats again: they no longer play on from each other.
        c.slices_mut().slip(second, 0.0);
        let before = played(&c);
        let joined = c.join_slices(&[first, second]).unwrap();
        assert_eq!(c.slices().len(), 1);
        assert_eq!(played(&c), before, "what plays is what played");
        raise_first(&mut c);
        assert_eq!(played(&c), before, "on material of its own");
        assert_eq!(c.slices().get(joined).map(|s| (s.start, s.length)), Some((0.0, 4.0)));
    }

    #[test]
    fn a_range_becomes_one_slice() {
        let mut c = sliced();
        let before = played(&c);
        let made = c.slice_range(1.0, 3.0, (0.0, 4.0)).unwrap();
        assert_eq!(c.slices().get(made).map(|s| (s.start, s.length)), Some((1.0, 2.0)));
        assert_eq!(c.slices().iter().map(|s| (s.start, s.end())).collect::<Vec<_>>(), vec![(0.0, 1.0), (1.0, 3.0), (3.0, 4.0)]);
        assert_eq!(played(&c), before, "what plays is what played");
    }

    #[test]
    fn linking_makes_slices_share_what_the_chosen_one_plays() {
        let mut c = sliced();
        let first = c.slices().at(1.0).unwrap().id;
        let board = c.copy_slices(&BTreeSet::from([first]));
        let pasted = c.paste_slices(&board, 8.0, (0.0, 4.0), false)[0];
        assert!(c.slices_mut().link(first, &[pasted]));
        raise_first(&mut c);
        assert_eq!(played(&c), vec![(61, 0.5), (64, 2.5), (61, 8.5)], "linked again, it follows the first");
        assert!(!c.slices_mut().link(first, &[pasted]), "already sharing it");
    }

    #[test]
    fn a_files_slices_paste_only_into_a_clip_of_that_file() {
        let mut media = MediaRef::default();
        media.set_path("/tmp/a.wav".into());
        let mut a = ClipContent::Audio(media.clone());
        a.slices_mut().cut(2.0, (0.0, 4.0));
        let board = a.copy_slices(&BTreeSet::from([a.slices().at(1.0).unwrap().id]));
        let mut same = ClipContent::Audio(media);
        assert_eq!(same.paste_slices(&board, 0.0, (0.0, 4.0), false).len(), 1, "same file: the slice plays the same stretch");
        let mut other_media = MediaRef::default();
        other_media.set_path("/tmp/b.wav".into());
        let mut other = ClipContent::Audio(other_media);
        assert!(other.paste_slices(&board, 0.0, (0.0, 4.0), false).is_empty(), "another file has none of it");
        assert!(!a.unlink_slice(a.slices().at(1.0).unwrap().id), "a file plays as it is");
        assert!(sliced().copy_slices(&BTreeSet::from([1])).material.iter().all(|m| matches!(m, Material::Notes(_))));
    }
}

#[cfg(test)]
mod range_tests {
    use super::*;

    fn clip(spec: &[(u8, f64, f64)]) -> ClipContent {
        let notes = spec.iter().enumerate().map(|(i, &(p, s, l))| Note { id: i as u32 + 1, ..Note::new(p, s, l, 0.8) }).collect();
        ClipContent::Midi(MidiData { notes, ..Default::default() })
    }

    fn played(c: &ClipContent) -> Vec<(u8, f64)> {
        let ClipContent::Midi(m) = c else { unreachable!() };
        m.played(0.0, 32.0).iter().map(|n| (n.pitch, n.start)).collect()
    }

    /// Raises the clip's first drawn note, as an edit to it does.
    fn raise(c: &mut ClipContent) {
        let ClipContent::Midi(m) = c else { unreachable!() };
        m.notes.iter_mut().filter(|n| n.id == 1).for_each(|n| n.pitch += 1);
    }

    #[test]
    fn a_range_pastes_as_written_or_sliced() {
        let mut c = clip(&[(60, 0.5, 0.5), (62, 1.5, 0.5)]);
        let board = c.copy_range(0.0, 2.0);
        // As written: notes of their own, no slices.
        assert!(c.paste_range(&board, 4.0, (0.0, 8.0), false, false));
        assert!(c.slices().is_empty());
        assert_eq!(played(&c), vec![(60, 0.5), (62, 1.5), (60, 4.5), (62, 5.5)]);
        // Sliced into another clip: a slice with a copy of its own, so the original's edit leaves it be.
        assert!(c.paste_range(&board, 8.0, (0.0, 8.0), true, false));
        // Sliced into its own: linked, playing the same notes, so the edit reaches it too.
        assert!(c.paste_range(&board, 12.0, (0.0, 16.0), true, true));
        raise(&mut c);
        let notes = played(&c);
        assert!(notes.contains(&(61, 0.5)) && notes.contains(&(60, 4.5)) && notes.contains(&(60, 8.5)) && notes.contains(&(61, 12.5)), "{notes:?}");
    }

    fn written(notes: &[(u8, f64, f64)], slices: Vec<crate::model::Slice>, at: f64, pasted: &[Note]) -> Vec<(u8, f64, f64)> {
        let mut m = MidiData { notes: notes.iter().enumerate().map(|(i, (p, s, l))| Note { id: i as u32 + 1, ..Note::new(*p, *s, *l, 0.8) }).collect(), ..Default::default() };
        m.slices = crate::model::Slices::from_saved(slices, (0.0, 8.0), Vec::new());
        assert!(m.write_notes(at, 1.0, pasted, (0.0, 8.0), &[]));
        let mut out: Vec<(u8, f64, f64)> = m.notes.iter().map(|n| (n.pitch, n.start, n.length)).collect();
        out.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        out
    }

    #[test]
    fn notes_written_into_slices_take_only_what_starts_there() {
        let slice = |id, start, length, source, reversed| crate::model::Slice { id, start, length, source, reversed, fade_in: 0.0, fade_out: 0.0, crossfade: 0.0 };
        let pasted = [Note::new(62, 0.0, 1.0, 0.8)];
        // Held over where the range begins inside a slice, it was heard before it: it stays, as
        // in an unsliced clip.
        assert_eq!(written(&[(60, 0.0, 4.0)], vec![slice(1, 0.0, 6.0, 0.0, false), slice(2, 6.0, 2.0, 6.0, false)], 2.0, &pasted), vec![(60, 0.0, 4.0), (62, 2.0, 1.0)]);
        // A slice playing backwards from the range on plays a note held into it as starting
        // there: only the part it plays gives way.
        assert_eq!(written(&[(60, 0.0, 7.0)], vec![slice(1, 0.0, 4.0, 0.0, false), slice(2, 4.0, 4.0, 2.0, true)], 4.0, &pasted), vec![(60, 0.0, 5.0), (62, 5.0, 1.0), (60, 6.0, 1.0)]);
        // One starting in the range gives way as a whole.
        assert_eq!(written(&[(60, 2.5, 3.0)], vec![slice(1, 0.0, 6.0, 0.0, false), slice(2, 6.0, 2.0, 6.0, false)], 2.0, &pasted), vec![(62, 2.0, 1.0)]);
    }

    #[test]
    fn duplicating_sliced_places_linked_copies_after_the_range() {
        let mut c = clip(&[(60, 0.5, 0.5), (64, 3.0, 0.5)]);
        assert!(c.duplicate_range_sliced(0.0, 2.0, (0.0, 4.0)));
        assert_eq!(c.slices().len(), 2, "the range, and its copy over the rest of the clip");
        assert_eq!(played(&c), vec![(60, 0.5), (60, 2.5)], "the copy plays the range again, over the rest");
        raise(&mut c);
        assert_eq!(played(&c), vec![(61, 0.5), (61, 2.5)], "linked: both follow an edit");
    }

    #[test]
    fn writing_notes_into_a_sliced_clip_goes_through_its_slices_and_fills_gaps() {
        let mut c = clip(&[(60, 0.5, 0.5)]);
        c.slices_mut().cut(2.0, (0.0, 4.0));
        let second = c.slices().at(3.0).unwrap().id;
        c.slices_mut().remove(second);
        let board = clip(&[(72, 0.25, 0.5)]).copy_range(0.0, 1.0);
        assert!(c.paste_range(&board, 2.0, (0.0, 4.0), false, false));
        assert_eq!(played(&c), vec![(60, 0.5), (72, 2.25)], "into the gap, through a slice that fills it");
        assert!(c.slices().at(3.0).is_some());
    }
}
