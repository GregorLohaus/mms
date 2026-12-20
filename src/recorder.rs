use std::collections::BTreeMap;

use crate::audio::Played;
use crate::model::{ids, Bars, ClipContent, Section, ClipKind, CompSegment, Curve, ExpressionKind, Note, Project, Take, Uid};

const MIN_LENGTH: f64 = 1.0 / 64.0;

#[derive(Clone, Copy, Debug)]
enum Shape {
    Key { mode: usize },
    Quantize { grid: f64, amount: f64, length: f64, forgiveness: f64 },
}

fn shapes(project: &Project, track: Uid) -> Vec<Shape> {
    let Some(track) = project.track(track) else { return Vec::new() };
    track
        .devices
        .iter()
        .filter(|d| d.enabled && d.plugin.is_none())
        .filter_map(|d| {
            let value = |i: usize| d.params.get(i).map_or(0.0, |p| p.denormalize(p.value));
            match d.name.as_str() {
                "Key Filter" => Some(Shape::Key { mode: value(0).round().max(0.0) as usize }),
                "Quantize" => Some(Shape::Quantize {
                    grid: crate::model::note_value(value(0), value(3)),
                    amount: (value(1) as f64 / 100.0).clamp(0.0, 1.0),
                    length: (value(2) as f64 / 100.0).clamp(0.0, 1.0),
                    forgiveness: (value(4) as f64 / 100.0).clamp(0.0, 0.5),
                }),
                _ => None,
            }
        })
        .collect()
}

fn shape(shapes: &[Shape], meters: &[Section], mut pitch: u8, mut start: f64, mut length: f64) -> Option<(u8, f64, f64)> {
    let meter = meters[meters.partition_point(|m| m.start <= start + 1e-9).saturating_sub(1)];
    for s in shapes {
        match *s {
            Shape::Key { mode } => pitch = crate::audio::dsp::snap_to_scale(pitch, meter.scale.map_or(0, |s| s.mask()), mode)?,
            // In written time, where the grid is straight, on the line the device played it on.
            Shape::Quantize { grid, amount, length: snap, forgiveness } => {
                start += (crate::audio::dsp::live_line(start, grid, forgiveness) - start) * amount;
                if snap > 0.0 {
                    length = crate::audio::dsp::snap_length(length, grid, snap);
                }
            }
        }
    }
    Some((pitch, start, length))
}

const MAX_HEARD: usize = 512;

/// What one kind of expression did while a note was held: (beat, value).
type Heard = [Vec<(f64, f32)>; 3];

/// Turns expression heard during a note into its curve, as fractions of the note's length, with
/// only the points it needs to keep its shape, so it stays easy to edit. A note held without it
/// moving from rest gets none.
fn curve_from(heard: &[(f64, f32)], start: f64, end: f64, kind: ExpressionKind) -> Curve {
    if heard.iter().all(|h| (h.1 - kind.rest()).abs() < kind.step()) {
        return Vec::new();
    }
    let span = (end - start).max(1e-9);
    let pairs: Vec<(f32, f32)> = heard.iter().map(|(beat, v)| (((beat - start) / span).clamp(0.0, 1.0) as f32, *v)).collect();
    let mut curve = kind.curve(&pairs);
    crate::model::simplify_curve(&mut curve, kind);
    curve
}

pub struct Recorder {
    pub track: Uid,
    pub clip: Uid,
    pub comp: bool,
    created: bool,
    range: Option<(f64, f64)>,
    clip_start: f64,
    offset: f64,
    region: Option<(f64, f64)>,
    base: Vec<Note>,
    base_takes: Vec<Take>,
    base_comp: Vec<CompSegment>,
    first_take: u32,
    lap_base: u32,
    lap: u32,
    laps: BTreeMap<u32, Vec<Note>>,
    open: [Option<(f64, f32, u32)>; 128],
    /// MPE expression heard while each open note was held, by kind.
    heard: Vec<Heard>,
    shapes: Vec<Shape>,
    meters: Vec<Section>,
    swing: crate::model::Swing,
    bars: Bars,
}

pub struct Options {
    pub playhead: f64,
    pub looping: bool,
    pub comping: bool,
    pub lap_base: u32,
}

impl Recorder {
    pub fn kept_notes(&self) -> std::collections::HashSet<u32> {
        if self.comp { Default::default() } else { self.base.iter().map(|n| n.id).collect() }
    }

    pub fn start(project: &mut Project, track: Uid, options: Options) -> Option<Self> {
        let index = project.track_index(track)?;
        let (ls, le) = project.loop_range;
        let range = (options.looping && le > ls).then_some((ls, le));
        let bars = project.bars();
        let existing = project.tracks[index].clips.iter().find(|c| {
            c.kind() == ClipKind::Midi
                && match range {
                    Some((s, e)) => (c.start - s).abs() < 1e-6 && (c.end() - e).abs() < 1e-6,
                    None => options.playhead >= c.start && options.playhead < c.end(),
                }
        });
        let (clip, created) = match existing {
            Some(c) => (c.id, false),
            None => {
                let (start, length) = match range {
                    Some((s, e)) => (s, e - s),
                    None => {
                        let (_, start, _) = bars.bar_at(options.playhead);
                        (start, bars.bar_end(start) - start)
                    }
                };
                let mut clip = project.new_clip(ClipKind::Midi, start, length);
                clip.name = "Recording".into();
                let id = clip.id;
                project.tracks[index].clips.push(clip);
                (id, true)
            }
        };
        let comp = range.is_some() && options.comping;
        let shapes = shapes(project, track);
        let c = project.clip_mut(clip)?;
        let (clip_start, offset, region) = (c.start, c.offset, c.active_loop());
        let ClipContent::Midi(midi) = &mut c.content else { return None };
        Some(Self {
            track,
            clip,
            comp,
            created,
            range,
            clip_start,
            offset,
            region,
            base: midi.notes.clone(),
            base_takes: midi.takes.clone(),
            base_comp: midi.comp.clone(),
            first_take: midi.next_take_id(),
            lap_base: options.lap_base,
            lap: 0,
            laps: BTreeMap::new(),
            open: [None; 128],
            heard: vec![Heard::default(); 128],
            shapes,
            meters: project.meters(),
            bars: project.bars(),
            swing: project.swing(),
        })
    }

    fn local(&self, beat: f64) -> f64 {
        let c = beat - self.clip_start + self.offset;
        match self.region {
            Some((a, b)) => a + (c - a).rem_euclid(b - a),
            None => c,
        }
    }

    /// The note played from `start` to `end` (as heard), as written: the swing taken back out, so
    /// it plays as it was played.
    fn note(&self, pitch: usize, start: f64, end: f64, velocity: f32) -> Option<Note> {
        let (start, end) = (self.swing.written(start), self.swing.written(end));
        let (pitch, mut start, length) = shape(&self.shapes, &self.meters, pitch as u8, start, end - start)?;
        if let Some((s, e)) = self.range
            && start >= e
        {
            start -= e - s;
        }
        Some(Note::new(pitch, self.local(start), length.max(MIN_LENGTH), velocity))
    }

    fn close(&mut self, pitch: usize, end: f64) {
        let Some((start, velocity, lap)) = self.open[pitch].take() else { return };
        let end = match self.range {
            Some((_, e)) if end < start => e,
            _ => end,
        };
        let heard = std::mem::take(&mut self.heard[pitch]);
        if let Some(mut note) = self.note(pitch, start, end, velocity) {
            for kind in ExpressionKind::ALL {
                *note.curve_mut(kind) = curve_from(&heard[kind as usize], start, end, kind);
            }
            self.laps.entry(lap).or_default().push(note);
        }
    }

    fn advance(&mut self, lap: u32) {
        while self.lap < lap {
            let next = self.lap + 1;
            if let Some((s, e)) = self.range {
                for pitch in 0..128 {
                    if let Some((_, velocity, held)) = self.open[pitch]
                        && held < next
                    {
                        self.close(pitch, e);
                        self.open[pitch] = Some((s, velocity, next));
                    }
                }
            }
            self.lap = next;
        }
    }

    pub fn feed(&mut self, events: &[Played], lap: u32) {
        let track = self.track;
        for e in events.iter().filter(|e| e.track == track && e.playing) {
            let lap = e.lap.saturating_sub(self.lap_base);
            self.advance(lap);
            let p = e.pitch as usize & 127;
            if let Some((kind, value)) = e.expression {
                let heard = &mut self.heard[p][kind as usize];
                if self.open[p].is_some() && heard.len() < MAX_HEARD && heard.last().is_none_or(|h| (h.1 - value).abs() >= kind.step()) {
                    heard.push((e.beat, value));
                }
            } else if e.velocity > 0.0 {
                self.close(p, e.beat);
                self.open[p] = Some((e.beat, e.velocity, self.lap));
            } else {
                self.close(p, e.beat);
            }
        }
        self.advance(lap.saturating_sub(self.lap_base));
    }

    fn sounding(&self, playhead: f64) -> Vec<(u32, Note)> {
        self.open
            .iter()
            .enumerate()
            .filter_map(|(pitch, o)| {
                let (start, velocity, lap) = (*o)?;
                let end = if playhead >= start { playhead } else { self.range.map_or(start, |r| r.1) };
                Some((lap, self.note(pitch, start, end, velocity)?))
            })
            .collect()
    }

    fn takes(&self, playhead: Option<f64>) -> BTreeMap<u32, Vec<Note>> {
        let mut laps = self.laps.clone();
        if let Some(playhead) = playhead {
            for (lap, note) in self.sounding(playhead) {
                laps.entry(lap).or_default().push(note);
            }
        }
        for notes in laps.values_mut() {
            notes.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.pitch.cmp(&b.pitch)));
            for (i, n) in notes.iter_mut().enumerate() {
                n.id = i as u32 + 1;
            }
        }
        laps.retain(|_, notes| !notes.is_empty());
        laps
    }

    fn write(&self, project: &mut Project, playhead: Option<f64>, grow_to: Option<f64>) -> usize {
        let laps = self.takes(playhead);
        let Some(clip) = project.clip_mut(self.clip) else { return 0 };
        if self.range.is_none()
            && let Some(beat) = grow_to
        {
            let end = if self.bars.is_bar_line(beat) { beat } else { self.bars.bar_end(beat) }.max(clip.end());
            clip.length = end - clip.start;
        }
        let (offset, length) = (clip.offset, clip.length);
        let ClipContent::Midi(midi) = &mut clip.content else { return 0 };
        if self.comp {
            // Each lap a take of its own beside the drawn notes and the takes before; the comp
            // picks the last over the clip. Nothing is copied: the comp only chooses.
            midi.takes = self.base_takes.clone();
            midi.comp = self.base_comp.clone();
            midi.notes = self.base.clone();
            for (lap, notes) in &laps {
                midi.takes.push(Take { id: ids::later(self.first_take, *lap), notes: notes.clone() });
            }
            if let Some(lap) = laps.keys().last() {
                midi.comp_range(ids::later(self.first_take, *lap), offset, offset + length);
            }
        } else {
            let mut notes = self.base.clone();
            for n in laps.values().flatten() {
                let mut n = n.clone();
                n.id = crate::model::fresh_note_id(&notes);
                notes.push(n);
            }
            midi.notes = notes;
        }
        laps.len()
    }

    pub fn update(&self, project: &mut Project, playhead: f64) {
        self.write(project, Some(playhead), Some(playhead));
    }

    pub fn finish(mut self, project: &mut Project, playhead: f64, quantize: Option<f64>) -> Option<String> {
        let end = match self.range {
            Some((s, e)) if playhead < s || playhead > e => e,
            _ => playhead,
        };
        for pitch in 0..128 {
            self.close(pitch, end);
        }
        if let Some(grid) = quantize.filter(|g| *g > 0.0) {
            for n in self.laps.values_mut().flatten() {
                n.start = (n.start / grid).round() * grid;
            }
        }
        let count = self.write(project, None, Some(end));
        if count == 0 {
            if self.created {
                project.remove_clips(&[self.clip]);
            }
            return None;
        }
        // A single take where nothing was before is simply the clip's notes.
        if let Some(clip) = project.clip_mut(self.clip)
            && let ClipContent::Midi(midi) = &mut clip.content
            && midi.takes.len() == 1
            && midi.notes.is_empty()
            && self.base_takes.is_empty()
        {
            let take = midi.takes.remove(0);
            midi.notes = take.notes;
            midi.comp.clear();
        }
        Some(if self.comp && count > 1 { format!("Record {count} Takes") } else { "Record MIDI".into() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MidiData;

    fn played(track: Uid, pitch: u8, velocity: f32, beat: f64, lap: u32) -> Played {
        Played { track, pitch, velocity, beat, lap, playing: true, expression: None }
    }

    fn setup(looping: bool, comping: bool) -> (Project, Uid, Recorder) {
        let mut project = Project::empty();
        let track = project.add_track("Keys");
        project.loop_range = (4.0, 8.0);
        let rec = Recorder::start(&mut project, track, Options { playhead: 4.0, looping, comping, lap_base: 0 }).unwrap();
        (project, track, rec)
    }

    fn midi(project: &Project, id: Uid) -> &MidiData {
        match &project.clip(id).unwrap().content {
            ClipContent::Midi(m) => m,
            _ => panic!(),
        }
    }

    #[test]
    fn recording_bakes_the_tracks_key_filter_and_quantize() {
        let mut project = Project::empty();
        let track = project.add_track("Keys");
        project.loop_range = (4.0, 8.0);
        project.scale = Some(crate::model::Scale { root: 9, kind: crate::model::ScaleKind::Minor });
        for name in ["Key Filter", "Quantize"] {
            let id = project.new_id();
            let device = crate::model::Device::create(name, id).unwrap();
            project.track_mut(track).unwrap().devices.push(device);
        }
        let mut rec = Recorder::start(&mut project, track, Options { playhead: 4.0, looping: true, comping: false, lap_base: 0 }).unwrap();
        rec.feed(
            &[
                // Within the forgiveness after the 16th at 4.25, so played at once and meant for it.
                played(track, 61, 0.8, 4.27, 0),
                played(track, 61, 0.0, 4.6, 0),
                // Later than that: it waited for the next.
                played(track, 64, 0.8, 5.3, 0),
                played(track, 64, 0.0, 5.6, 0),
                played(track, 69, 0.8, 7.95, 0),
                played(track, 69, 0.0, 8.0, 0),
            ],
            0,
        );
        let clip = rec.clip;
        rec.finish(&mut project, 7.99, None).unwrap();
        let notes: Vec<(u8, f64)> = midi(&project, clip).notes.iter().map(|n| (n.pitch, n.start)).collect();
        assert_eq!(notes, vec![(69, 0.0), (60, 0.25), (64, 1.5)]);
    }

    #[test]
    fn recording_follows_the_scale_and_swing_of_each_section() {
        let mut project = Project::empty();
        let track = project.add_track("Keys");
        project.scale = Some(crate::model::Scale { root: 0, kind: crate::model::ScaleKind::Major });
        project.add_section(8.0);
        let mut m = project.meter_at(8.0);
        m.scale = Some(crate::model::Scale { root: 1, kind: crate::model::ScaleKind::Major });
        m.swing = 1.0;
        project.set_meter_at(8.0, m);
        for (name, grid) in [("Key Filter", None), ("Quantize", Some(4.0))] {
            let id = project.new_id();
            let mut device = crate::model::Device::create(name, id).unwrap();
            if let Some(g) = grid {
                device.params[0].value = device.params[0].normalize(g);
            }
            project.track_mut(track).unwrap().devices.push(device);
        }
        let mut rec = Recorder::start(&mut project, track, Options { playhead: 4.0, looping: false, comping: false, lap_base: 0 }).unwrap();
        // Played a little after the swung 16th at 9.25, which is heard at 9 1/3.
        rec.feed(&[played(track, 61, 0.8, 5.5, 0), played(track, 61, 0.0, 5.9, 0), played(track, 62, 0.8, 9.35, 0), played(track, 62, 0.0, 9.8, 0)], 0);
        let clip = rec.clip;
        rec.finish(&mut project, 10.0, None).unwrap();
        let c = project.clip(clip).unwrap();
        let notes: Vec<(u8, f64)> = midi(&project, clip).notes.iter().map(|n| (n.pitch, c.start + n.start - c.offset)).collect();
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[0].0, 60);
        assert!((notes[0].1 - 5.5).abs() < 1e-9);
        assert_eq!(notes[1].0, 61);
        assert!((notes[1].1 - 9.25).abs() < 1e-9, "written straight, so the swing plays it where it was played: {notes:?}");
    }

    #[test]
    fn linear_recording_grows_the_clip_and_quantizes() {
        let (mut project, track, mut rec) = setup(false, true);
        rec.feed(&[played(track, 60, 0.8, 4.1, 0), played(track, 60, 0.0, 5.0, 0), played(track, 64, 0.5, 9.9, 0)], 0);
        rec.update(&mut project, 10.5);
        let id = rec.clip;
        assert_eq!(project.clip(id).unwrap().length, 8.0);
        assert_eq!(midi(&project, id).notes.len(), 2);
        let label = rec.finish(&mut project, 11.0, Some(0.25)).unwrap();
        assert_eq!(label, "Record MIDI");
        let notes = &midi(&project, id).notes;
        assert_eq!(notes[0].start, 0.0);
        assert!((notes[0].length - 0.9).abs() < 1e-9);
        assert_eq!(notes[1].start, 6.0);
        assert!((notes[1].length - 1.1).abs() < 1e-9);
    }

    #[test]
    fn loop_recording_makes_one_take_per_lap_and_carries_held_notes() {
        let (mut project, track, mut rec) = setup(true, true);
        rec.feed(&[played(track, 60, 0.8, 4.0, 0), played(track, 60, 0.0, 5.0, 0)], 0);
        rec.feed(&[played(track, 62, 0.8, 7.0, 0)], 0);
        rec.feed(&[played(track, 62, 0.0, 4.5, 1), played(track, 65, 0.8, 6.0, 1), played(track, 65, 0.0, 6.5, 1)], 1);
        rec.feed(&[], 2);
        let id = rec.clip;
        assert_eq!(rec.finish(&mut project, 5.0, None).unwrap(), "Record 2 Takes");
        let m = midi(&project, id);
        assert_eq!(m.takes.len(), 2);
        assert_eq!(m.takes[0].notes.len(), 2);
        assert_eq!(m.takes[1].notes.len(), 2);
        assert!((m.takes[0].notes[1].length - 1.0).abs() < 1e-9);
        assert!((m.takes[1].notes[0].start - 0.0).abs() < 1e-9 && (m.takes[1].notes[0].length - 0.5).abs() < 1e-9);
        assert_eq!(m.comp, vec![CompSegment { start: 0.0, end: 4.0, take: m.takes[1].id }]);
        assert_eq!(m.comped().iter().map(|n| n.pitch).collect::<Vec<_>>(), vec![62, 65]);
    }

    #[test]
    fn comping_a_range_swaps_notes_from_another_take() {
        let (mut project, track, mut rec) = setup(true, true);
        rec.feed(&[played(track, 60, 0.8, 4.0, 0), played(track, 60, 0.0, 4.5, 0), played(track, 61, 0.8, 6.0, 0), played(track, 61, 0.0, 6.5, 0)], 0);
        rec.feed(&[played(track, 70, 0.8, 4.0, 1), played(track, 70, 0.0, 4.5, 1), played(track, 71, 0.8, 6.0, 1), played(track, 71, 0.0, 6.5, 1)], 1);
        let id = rec.clip;
        rec.finish(&mut project, 7.0, None);
        let Some(clip) = project.clip_mut(id) else { panic!() };
        let ClipContent::Midi(m) = &mut clip.content else { panic!() };
        let first = m.takes[0].id;
        m.comp_range(first, 0.0, 2.0);
        assert_eq!(m.comped().iter().map(|n| n.pitch).collect::<Vec<_>>(), vec![60, 71]);
        assert_eq!(m.comp.len(), 2);
        assert_eq!(m.take_at(1.0), first);
        assert_eq!(m.take_at(3.0), m.takes[1].id);
        assert!(m.notes.is_empty() && m.takes.iter().all(|t| t.notes.len() == 2), "comping copies nothing: the takes stay whole");
    }

    #[test]
    fn comped_ranges_cut_notes_at_the_selection_edges() {
        let (mut project, track, mut rec) = setup(true, true);
        rec.feed(&[played(track, 60, 0.8, 4.0, 0), played(track, 60, 0.0, 7.0, 0)], 0);
        rec.feed(&[played(track, 72, 0.6, 4.5, 1), played(track, 72, 0.0, 7.5, 1)], 1);
        let id = rec.clip;
        rec.finish(&mut project, 7.9, None);
        let Some(clip) = project.clip_mut(id) else { panic!() };
        let ClipContent::Midi(m) = &mut clip.content else { panic!() };
        let (first, second) = (m.takes[0].id, m.takes[1].id);
        m.comp_range(first, 1.0, 2.0);
        let notes: Vec<(u8, f64, f64)> = m.comped().iter().map(|n| (n.pitch, n.start, n.end())).collect();
        assert_eq!(notes, vec![(72, 0.5, 1.0), (60, 1.0, 2.0), (72, 2.0, 3.5)]);
        let mut ids: Vec<u32> = m.comped().iter().map(|n| n.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 3);
        m.comp_range(first, 2.0, 2.5);
        let notes: Vec<(u8, f64, f64)> = m.comped().iter().map(|n| (n.pitch, n.start, n.end())).collect();
        assert_eq!(notes, vec![(72, 0.5, 1.0), (60, 1.0, 2.5), (72, 2.5, 3.5)]);
        m.comp_range(second, 0.0, 4.0);
        let comped = m.comped();
        assert_eq!(comped.len(), 1);
        assert_eq!((comped[0].start, comped[0].end()), (0.5, 3.5));
    }

    #[test]
    fn overdub_loop_merges_laps_into_existing_clip() {
        let (mut project, track, mut rec) = setup(true, false);
        rec.feed(&[played(track, 36, 1.0, 4.0, 0), played(track, 36, 0.0, 4.25, 0)], 0);
        rec.feed(&[played(track, 38, 1.0, 5.0, 1), played(track, 38, 0.0, 5.25, 1)], 1);
        let id = rec.clip;
        rec.finish(&mut project, 6.0, None);
        let m = midi(&project, id);
        assert!(m.takes.is_empty());
        assert_eq!(m.notes.len(), 2);
    }

    #[test]
    fn empty_recording_removes_new_clip() {
        let (mut project, _, rec) = setup(true, true);
        let id = rec.clip;
        assert!(rec.finish(&mut project, 6.0, None).is_none());
        assert!(project.clip(id).is_none());
    }

    #[test]
    fn mpe_bends_become_the_note_slide() {
        let (mut project, track, mut rec) = setup(false, false);
        let bend = |semitones: f32, beat: f64| Played { expression: Some((ExpressionKind::Pitch, semitones)), ..played(track, 60, 0.0, beat, 0) };
        rec.feed(&[played(track, 60, 0.8, 4.0, 0), bend(0.0, 4.0), bend(1.0, 5.0), bend(2.0, 6.0), played(track, 60, 0.0, 6.0, 0)], 0);
        rec.feed(&[played(track, 64, 0.8, 6.0, 0), bend(0.02, 6.5), played(track, 64, 0.0, 7.0, 0)], 0);
        let id = rec.clip;
        rec.finish(&mut project, 7.0, None);
        let m = midi(&project, id);
        let slid = m.notes.iter().find(|n| n.pitch == 60).unwrap();
        assert_eq!(ExpressionKind::Pitch.pairs(&slid.slide), vec![(0.0, 0.0), (1.0, 2.0)], "a steady bend needs only its ends");
        assert!(m.notes.iter().find(|n| n.pitch == 64).unwrap().slide.is_empty(), "a held note that barely bends gets no slide");
    }

    #[test]
    fn mpe_pressure_and_timbre_become_the_note_curves() {
        let (mut project, track, mut rec) = setup(false, false);
        let heard = |kind, value: f32, beat: f64| Played { expression: Some((kind, value)), ..played(track, 60, 0.0, beat, 0) };
        rec.feed(
            &[
                played(track, 60, 0.8, 4.0, 0),
                heard(ExpressionKind::Pressure, 0.0, 4.0),
                heard(ExpressionKind::Pressure, 1.0, 5.0),
                heard(ExpressionKind::Timbre, 0.5, 5.0),
                played(track, 60, 0.0, 6.0, 0),
            ],
            0,
        );
        let id = rec.clip;
        rec.finish(&mut project, 7.0, None);
        let note = midi(&project, id).notes.iter().find(|n| n.pitch == 60).unwrap().clone();
        assert_eq!(ExpressionKind::Pressure.pairs(&note.pressure), vec![(0.0, 0.0), (0.5, 1.0)]);
        assert!(note.timbre.is_empty(), "timbre that stays at its centre is no curve");
        assert!(note.slide.is_empty());
    }
}
