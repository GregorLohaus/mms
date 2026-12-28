//! A file as a clip has its notes (see `model::PitchEdits`): the same sound, as long and each moment
//! of it where it was, with the notes the clip changes laid down again at the pitch they are given.
//! It is made ahead, beside the audio thread, and played in the file's place, so whatever a clip does
//! with its file (warp, stretch, slices, turning round) is as it was, at no cost and no later.
//!
//! What moves a note is what moves it in Pitch Correct (`psola`), told more: where the pitch goes from
//! end to end, so a note is moved from its first period to its last; and what its notes are, so how
//! each wanders about its pitch is known apart from how it is come to and left. Notes that go into
//! one another glide as they did, over [`GLIDE`] from one's own way of being moved to the other's. A
//! note next to one that isn't changed comes back in step with it inside its own time, so that one is
//! the very same samples, as is all that has no pitch: breath, consonants, noise.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::dsp::{db_to_gain, midi_hz};
use super::melody::HOP;
use super::psola::{Found, STILL, Stretch, Voice, longest};
use super::shift::Shift;
use crate::audio_data::AudioBuffer;
use crate::model::{Heard, Melody, PitchEdits, PitchNote, melody::SHORTEST};

/// How long it takes from how one note is moved to how the next is, in seconds.
const GLIDE: f64 = 0.06;
/// The same for how loud they are, where a note is by itself.
const FADE: f64 = 0.01;
/// How far a voice is followed past where its pitch was found, in seconds.
const REACH: f64 = 0.03;
/// How long before a run of notes, and after it, there may be a pitch that isn't another note's.
const EDGE: usize = 3;
/// A note's drift is what is left of its pitch over this long either side, in seconds: a vibrato of
/// five a second is evened out by it.
const DRIFT: f64 = 0.2;
/// How far off its note, in semitones, a pitch is on its way to or from another, not drifting.
const AWAY: f64 = 0.6;

/// A file with a clip's notes.
pub struct Retuned {
    pub edits: PitchEdits,
    pub buffer: Arc<AudioBuffer>,
    runs: Vec<Run>,
}

/// Notes that are changed one after the other with nothing between, and the samples of the file that
/// may be other than they were for it.
#[derive(Clone, PartialEq)]
struct Run {
    notes: Vec<PitchNote>,
    from: usize,
    to: usize,
}

/// How a moment of a file is moved.
#[derive(Clone, Copy)]
struct Point {
    heard: Heard,
    shift: Shift,
}

/// The runs of notes `edits` changes.
fn runs(edits: &PitchEdits) -> Vec<Vec<PitchNote>> {
    let mut runs: Vec<Vec<PitchNote>> = Vec::new();
    for note in edits.iter().filter(|n| n.edit.heard()) {
        match runs.last_mut().filter(|r| note.start - r[r.len() - 1].end < SHORTEST) {
            Some(run) => run.push(*note),
            None => runs.push(vec![*note]),
        }
    }
    runs
}

fn smooth(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// How much each of `notes` counts at `t`: all of the one there, and near where one ends and the
/// next begins some of both. `edges` is how long the first takes to count and the last to stop.
fn shares(notes: &[PitchNote], t: f64, edges: [f64; 2]) -> impl Iterator<Item = (usize, f64)> + '_ {
    let length = |i: usize| notes[i].end - notes[i].start;
    // From before the note at `i` to it.
    let into = move |i: usize| {
        if i == 0 {
            let over = edges[0].min(0.5 * length(0));
            return if over > 0.0 { smooth((t - notes[0].start) / over) } else { 1.0 };
        }
        if i == notes.len() {
            let over = edges[1].min(0.5 * length(i - 1));
            return if over > 0.0 { 1.0 - smooth((notes[i - 1].end - t) / over) } else { 0.0 };
        }
        let over = GLIDE.min(0.6 * length(i - 1).min(length(i)));
        smooth((t - 0.5 * (notes[i - 1].end + notes[i].start)) / over + 0.5)
    };
    (0..notes.len()).map(move |i| (i, into(i) * (1.0 - into(i + 1)))).filter(|s| s.1 > 0.0)
}

/// How a note's pitch in `heard` is off its own, slowly and quickly, at each moment of it.
fn wander(note: &PitchNote, heard: &[Heard]) -> Vec<(f64, f64)> {
    let off: Vec<f64> = heard.iter().map(|h| h.pitch - note.pitch).collect();
    let weight: Vec<f64> = off.iter().map(|o| 1.0 / (1.0 + (o / AWAY).powi(4))).collect();
    (0..heard.len())
        .map(|i| {
            // A line through what is about it, the nearer the more.
            let (mut w, mut wx, mut wy, mut wxx, mut wxy) = (1e-9, 0.0, 0.0, 0.0, 0.0);
            let from = heard.partition_point(|h| h.at < heard[i].at - DRIFT);
            for k in (from..heard.len()).take_while(|k| heard[*k].at <= heard[i].at + DRIFT) {
                let x = (heard[k].at - heard[i].at) / DRIFT;
                let by = weight[k] * (0.5 + 0.5 * (std::f64::consts::PI * x).cos());
                (w, wx, wy, wxx, wxy) = (w + by, wx + by * x, wy + by * off[k], wxx + by * x * x, wxy + by * x * off[k]);
            }
            let (x, y) = (wx / w, wy / w);
            let slope = (wxy / w - x * y) / (wxx / w - x * x + 0.02);
            let slow = y - slope * x;
            (slow, off[i] - slow)
        })
        .collect()
}

/// How `notes` move each moment of `melody` there is about them, and whether a voice goes on before
/// them and after.
fn points(notes: &[PitchNote], melody: &Melody) -> (Vec<Point>, [bool; 2]) {
    let curve = &melody.curve;
    let (start, end) = (notes[0].start, notes[notes.len() - 1].end);
    let lo = curve.partition_point(|h| h.at < start).saturating_sub(EDGE);
    let hi = (curve.partition_point(|h| h.at < end) + EDGE).min(curve.len());
    let sung = |k: usize| curve.get(k).is_some_and(|h| h.pitch > 0.0);
    let goes_on = [lo > 0 && (lo..lo + EDGE).all(sung), hi < curve.len() && (hi - EDGE..hi).all(sung)];
    let edges = goes_on.map(|on| if on { GLIDE } else { 0.0 });
    // What each note makes of how it wanders, where that isn't what was sung.
    let wanders: Vec<Option<(Vec<Heard>, Vec<(f64, f64)>)>> = notes
        .iter()
        .map(|n| {
            let own: Vec<Heard> = melody.over(n.start, n.end).iter().filter(|h| h.pitch > 0.0).copied().collect();
            (!own.is_empty() && (n.edit.drift, n.edit.vibrato) != (1.0, 1.0)).then(|| {
                let wander = wander(n, &own);
                (own, wander)
            })
        })
        .collect();
    let moved = |i: usize, h: &Heard| {
        let edit = &notes[i].edit;
        let Some((own, wander)) = &wanders[i] else { return edit.shift };
        let k = own.partition_point(|o| o.at < h.at);
        let (slow, quick) = match own.get(k) {
            Some(o) if o.at == h.at => wander[k],
            // Outside it, it goes on as the note was at its edge.
            _ => {
                let quick = wander[k.min(own.len() - 1)].1;
                (h.pitch - notes[i].pitch - quick, quick)
            }
        };
        edit.shift + (edit.drift - 1.0) * slow + (edit.vibrato - 1.0) * quick
    };
    let points = curve[lo..hi]
        .iter()
        .map(|h| {
            let mut shift = Shift { pitch: 0.0, formant: 0.0 };
            if h.pitch > 0.0 {
                for (i, share) in shares(notes, h.at, edges) {
                    shift.pitch += share * moved(i, h);
                    shift.formant += share * notes[i].edit.formant;
                }
            }
            Point { heard: *h, shift }
        })
        .collect();
    (points, goes_on)
}

/// The pitch heard from `from` to `to` seconds of a file with `edits`.
pub fn curve(melody: &Melody, edits: &PitchEdits, from: f64, to: f64) -> Vec<Heard> {
    let mut heard = melody.over(from, to).to_vec();
    for run in runs(edits).iter().filter(|r| r[0].start < to && r[r.len() - 1].end > from) {
        for p in points(run, melody).0.iter().filter(|p| p.heard.pitch > 0.0 && p.shift.pitch != 0.0) {
            if let Ok(i) = heard.binary_search_by(|h| h.at.total_cmp(&p.heard.at)) {
                heard[i].pitch += p.shift.pitch;
            }
        }
    }
    heard
}

/// `source` with the notes of `edits`, whose melody was found in it. What `before` has the same is
/// taken from there.
pub fn render(source: &AudioBuffer, melody: &Melody, edits: &PitchEdits, before: Option<&Retuned>) -> Retuned {
    let rate = source.rate as f64;
    let notes = runs(edits);
    let sample = |t: f64| ((t * rate).round().max(0.0) as usize).min(source.len());
    let runs: Vec<Run> = notes
        .iter()
        .enumerate()
        .map(|(i, run)| {
            // As far as a voice may be followed, and no further than half way to the next that is.
            let (start, end) = (run[0].start, run[run.len() - 1].end);
            let from = i.checked_sub(1).map_or(0.0, |k| 0.5 * (notes[k][notes[k].len() - 1].end + start));
            let to = notes.get(i + 1).map_or(f64::MAX, |n| 0.5 * (end + n[0].start));
            Run { notes: run.clone(), from: sample(from.max(start - REACH)), to: sample(to.min(end + REACH)) }
        })
        .collect();
    let next = AtomicUsize::new(0);
    let work = || {
        let mut made = Vec::new();
        while let Some(run) = runs.get(next.fetch_add(1, Ordering::Relaxed)) {
            let kept = before.filter(|b| b.runs.contains(run)).map(|b| [&b.buffer.left, &b.buffer.right].map(|side| side[run.from..run.to].to_vec()));
            made.push((run.from, kept.unwrap_or_else(|| lay(source, melody, run))));
        }
        made
    };
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 4).min(runs.len().max(1));
    let made: Vec<(usize, [Vec<f32>; 2])> = std::thread::scope(|s| {
        let others: Vec<_> = (1..workers).map(|_| s.spawn(work)).collect();
        let own = work();
        others.into_iter().flat_map(|w| w.join().unwrap_or_default()).chain(own).collect()
    });
    let mut sides = [source.left.clone(), source.right.clone()];
    for (from, laid) in &made {
        for (side, laid) in sides.iter_mut().zip(laid) {
            side[*from..from + laid.len()].copy_from_slice(laid);
        }
    }
    let [left, right] = sides;
    Retuned { edits: edits.clone(), buffer: Arc::new(AudioBuffer::bare(source.rate, left, right)), runs }
}

/// What `run` makes of its samples of `source`.
fn lay(source: &AudioBuffer, melody: &Melody, run: &Run) -> [Vec<f32>; 2] {
    let rate = source.rate as f64;
    let sound = [&source.left[..], &source.right[..]];
    let mut out = sound.map(|side| side[run.from..run.to].to_vec());
    let (points, goes_on) = points(&run.notes, melody);
    let (start, end) = (run.notes[0].start * rate, run.notes[run.notes.len() - 1].end * rate);
    let mut i = 0;
    while i < points.len() {
        let sung = |p: &Point| p.heard.pitch > 0.0;
        if !sung(&points[i]) {
            i += 1;
            continue;
        }
        let to = (i..points.len()).find(|&k| !sung(&points[k])).unwrap_or(points.len());
        let voice = &points[i..to];
        let tied = [i == 0 && goes_on[0], to == points.len() && goes_on[1]];
        i = to;
        if voice.iter().all(|p| p.shift.pitch.abs() < STILL && p.shift.formant.abs() < STILL) {
            continue;
        }
        // The sound about it, counted from a little before it.
        let room = 4 * longest(rate) as i64;
        let at = |p: &Point| p.heard.at * rate;
        let from = if tied[0] { start } else { at(&voice[0]).max(run.from as f64) };
        let to = if tied[1] { end } else { at(&voice[voice.len() - 1]).min(run.to as f64) };
        if to <= from {
            continue;
        }
        let zero = from as i64 - room;
        let found = voice.iter().map(|p| Found { at: at(p) - zero as f64, period: rate / midi_hz(p.heard.pitch), pitch: p.heard.pitch, out: p.heard.pitch, target: p.heard.pitch });
        let known = Voice::known(rate, sound, zero, to as i64 + room, found);
        let stretch = Stretch {
            from: from - zero as f64,
            to: to - zero as f64,
            before: if tied[0] { 0.0 } else { from - run.from as f64 },
            after: if tied[1] { 0.0 } else { run.to as f64 - to },
            glide: (GLIDE * rate).min(0.5 * (to - from)),
        };
        let shift = |t: f64| {
            let k = ((t + zero as f64) / rate - voice[0].heard.at) / HOP;
            let (k, part) = (k.clamp(0.0, (voice.len() - 1) as f64), k.clamp(0.0, (voice.len() - 1) as f64).fract());
            let (a, b) = (voice[k as usize].shift, voice[(k as usize + 1).min(voice.len() - 1)].shift);
            Shift { pitch: a.pitch + (b.pitch - a.pitch) * part, formant: a.formant + (b.formant - a.formant) * part }
        };
        let Some((first, laid)) = known.relaid(stretch, shift) else { continue };
        let first = first + zero - run.from as i64;
        for (side, laid) in out.iter_mut().zip(&laid) {
            for (k, v) in laid.iter().enumerate() {
                if let Some(to) = usize::try_from(first + k as i64).ok().and_then(|k| side.get_mut(k)) {
                    *to = *v;
                }
            }
        }
    }
    if run.notes.iter().any(|n| n.edit.gain != 0.0) {
        for k in 0..run.to - run.from {
            let t = (run.from + k) as f64 / rate;
            let gain: f64 = shares(&run.notes, t, [FADE; 2]).map(|(i, share)| share * run.notes[i].edit.gain).sum();
            if gain != 0.0 {
                let gain = db_to_gain(gain) as f32;
                out.iter_mut().for_each(|side| side[k] *= gain);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::measure::{db, hiss, sung, vowel};
    use crate::audio::melody;
    use crate::model::PitchEdit;

    const RATE: f64 = 48000.0;

    fn buffer(x: &[f64]) -> AudioBuffer {
        let side: Vec<f32> = x.iter().map(|v| *v as f32).collect();
        AudioBuffer::bare(RATE as u32, side.clone(), side)
    }

    /// A vowel sung at `pitch` (a MIDI note number) at each moment.
    fn voice(seconds: f64, pitch: impl Fn(f64) -> f64) -> Vec<f64> {
        vowel(&sung(RATE, seconds, |t| midi_hz(pitch(t)), 1.0, 60).0, RATE)
    }

    fn edited(x: &AudioBuffer, at: &[f64], change: impl Fn(&mut PitchNote)) -> (Melody, Retuned) {
        let melody = melody::find(x);
        let mut edits = PitchEdits::default();
        assert!(edits.change(&melody.notes, at, change), "no note at {at:?} in {:?}", melody.notes);
        let made = render(x, &melody, &edits, None);
        (melody, made)
    }

    /// The most cents what is heard of `made` from `from` to `to` is off `want`, and on average.
    fn off(made: &AudioBuffer, from: f64, to: f64, want: impl Fn(f64) -> f64) -> (f64, f64) {
        let found = melody::find(made);
        let off: Vec<f64> = found.over(from, to).iter().map(|h| (h.pitch - want(h.at)) * 100.0).collect();
        (off.iter().fold(0.0, |a: f64, o| a.max(o.abs())), off.iter().sum::<f64>() / off.len() as f64)
    }

    fn level(x: &[f32]) -> f64 {
        x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64
    }

    fn span(x: &AudioBuffer, from: f64, to: f64) -> &[f32] {
        &x.left[(from * RATE) as usize..(to * RATE) as usize]
    }

    /// How many times as far `x` steps at most from one sample to the next, from `from` to `to`, as
    /// `was` does: a click stands out.
    fn click(x: &AudioBuffer, was: &AudioBuffer, from: f64, to: f64) -> f32 {
        let rough = |b: &AudioBuffer| crate::audio::measure::roughest(span(b, from, to));
        rough(x) / rough(was)
    }

    #[test]
    fn a_moved_note_is_where_it_was_put_and_all_else_is_as_it_was() {
        // An ess, a note that glides into another, and an ess.
        let ess: Vec<f64> = hiss(RATE, 0.2, 4000.0, 9000.0, 3).iter().map(|v| v * 0.1).collect();
        let line = |t: f64| if t < 0.8 { 57.0 } else if t < 0.86 { 57.0 + 4.0 * (t - 0.8) / 0.06 } else { 61.0 };
        let x: Vec<f64> = ess.iter().copied().chain(voice(1.6, line)).chain(ess.iter().copied()).collect();
        let x = buffer(&x);
        for by in [-12.0, -5.0, -1.0, 0.3, 2.0, 7.0, 12.0] {
            let (_, made) = edited(&x, &[0.4], |n| n.edit.shift = by);
            let out = &made.buffer;
            assert_eq!(out.len(), x.len());
            let (worst, _) = off(out, 0.25, 0.9, |_| 57.0 + by);
            assert!(worst < 4.0, "{by:+} st: {worst:.1} ct off");
            for (a, b) in [(0.0, 0.17), (1.06, 2.0)] {
                assert!(span(out, a, b) == span(&x, a, b), "{by:+} st: other samples from {a} to {b} s");
            }
            let level = db(level(span(out, 0.3, 0.9)) / level(span(&x, 0.3, 0.9)));
            assert!(level.abs() < 5.0, "{by:+} st: {level:.1} dB louder");
            // Down an octave each period is as loud again for there being half as many.
            let within = click(out, &x, 0.3, 0.9);
            assert!(within < 1.5, "{by:+} st: steps {within:.2} times as far");
            for (a, b) in [(0.17, 0.25), (0.95, 1.1)] {
                let click = click(out, &x, a, b);
                assert!(click < 1.1 * within.max(1.0), "{by:+} st: steps {click:.2} times as far from {a} to {b} s");
            }
        }
    }

    #[test]
    fn drift_and_vibrato_are_kept_as_much_as_is_asked() {
        let vibrato = |t: f64| 0.5 * (std::f64::consts::TAU * 5.5 * t).sin();
        let drift = |t: f64| 0.4 * (t / 2.0 - 0.5);
        let x = buffer(&voice(2.0, |t| 57.0 + vibrato(t) + drift(t)));
        for (slow, quick) in [(1.0, 0.0), (0.0, 1.0), (1.0, 0.5), (0.0, 0.0), (1.0, 1.5)] {
            let (_, made) = edited(&x, &[0.4], |n| n.edit = PitchEdit { drift: slow, vibrato: quick, ..n.edit });
            let (worst, mean) = off(&made.buffer, 0.2, 1.8, |t| 57.0 + quick * vibrato(t) + slow * drift(t));
            assert!(worst < 15.0 && mean.abs() < 4.0, "drift {slow}, vibrato {quick}: {worst:.1} ct off, {mean:.1} on average");
        }
    }

    #[test]
    fn notes_changed_one_after_the_other_go_into_each_other() {
        let line = |t: f64| if t < 0.8 { 57.3 } else if t < 0.84 { 57.3 + 2.4 * (t - 0.8) / 0.04 } else { 59.7 };
        let x = buffer(&voice(1.6, line));
        let melody = melody::find(&x);
        let mut edits = PitchEdits::default();
        edits.change(&melody.notes, &[0.4], |n| n.move_to(57.0));
        edits.change(&melody.notes, &[1.2], |n| n.move_to(60.0));
        let made = render(&x, &melody, &edits, None);
        let ((first, _), (second, _)) = (off(&made.buffer, 0.05, 0.75, |_| 57.0), off(&made.buffer, 0.9, 1.55, |_| 60.0));
        assert!(first < 3.0 && second < 3.0, "{first:.1} and {second:.1} ct off");
        assert!(click(&made.buffer, &x, 0.7, 0.95) < 1.2);
        // What is drawn of it is what is heard.
        for (drawn, heard) in curve(&melody, &edits, 0.05, 1.55).iter().zip(melody::find(&made.buffer).over(0.05, 1.55)).filter(|(d, _)| (d.at - 0.82).abs() > 0.06) {
            assert!((drawn.pitch - heard.pitch).abs() < 0.05, "at {}: {} drawn, {} heard", drawn.at, drawn.pitch, heard.pitch);
        }
        // One of them changed again, the other is taken from what was made, and it is the same.
        let mut more = edits.clone();
        more.change(&melody.notes, &[1.2], |n| n.edit.gain = 6.0);
        let (again, afresh) = (render(&x, &melody, &more, Some(&made)), render(&x, &melody, &more, None));
        assert!(again.buffer.left == afresh.buffer.left && again.buffer.right == afresh.buffer.right);
        let louder = db(level(span(&again.buffer, 1.0, 1.5)) / level(span(&made.buffer, 1.0, 1.5)));
        assert!((louder - 6.0).abs() < 0.1, "{louder:.2} dB louder");
        assert!(render(&x, &melody, &PitchEdits::default(), Some(&made)).buffer.left == x.left);
    }

    #[test]
    fn formants_move_alone_and_a_note_with_only_gain_is_the_same_but_louder() {
        let x = buffer(&voice(1.0, |_| 50.0));
        let (_, made) = edited(&x, &[0.4], |n| n.edit.formant = 4.0);
        let (worst, _) = off(&made.buffer, 0.1, 0.9, |_| 50.0);
        assert!(worst < 4.0, "{worst:.1} ct off");
        let bright = |b: &AudioBuffer| {
            let x = span(b, 0.2, 0.8);
            x.windows(2).map(|w| ((w[1] - w[0]) as f64).powi(2)).sum::<f64>() / level(x)
        };
        assert!(bright(&made.buffer) > 1.3 * bright(&x), "no brighter");
        let (_, made) = edited(&x, &[0.4], |n| n.edit.gain = -6.0);
        let half = 10f32.powf(-0.3);
        assert!(span(&made.buffer, 0.1, 0.9).iter().zip(span(&x, 0.1, 0.9)).all(|(a, b)| (a - b * half).abs() < 1e-6));
    }

    #[test]
    #[ignore = "a measurement, for listening: MMS_PITCH_OUT a folder, MMS_PITCH_IN a WAV"]
    fn a_voice_moved_and_how_long_it_takes() {
        let path = std::path::PathBuf::from(std::env::var("MMS_PITCH_IN").unwrap());
        let x = crate::audio_data::decode(&path, 48000).unwrap();
        let started = std::time::Instant::now();
        let melody = melody::find(&x);
        println!("{:.1} s of sound gone through in {:?}: {} notes", x.duration(), started.elapsed(), melody.notes.len());
        melody.notes.iter().for_each(|n| println!("  {:.3} to {:.3}: {:.2}", n.start, n.end, n.pitch));
        let all: Vec<f64> = melody.notes.iter().map(|n| n.start).collect();
        for (name, edit) in [("up4", PitchEdit { shift: 4.0, ..Default::default() }), ("down5", PitchEdit { shift: -5.0, ..Default::default() }), ("flat", PitchEdit { drift: 0.0, vibrato: 0.0, ..Default::default() })] {
            let mut edits = PitchEdits::default();
            edits.change(&melody.notes, &all, |n| n.edit = edit);
            let started = std::time::Instant::now();
            let made = render(&x, &melody, &edits, None);
            println!("{name} made in {:?}", started.elapsed());
            let (mut off, heard) = (Vec::new(), melody::find(&made.buffer));
            for (want, got) in curve(&melody, &edits, 0.0, x.duration()).iter().zip(&heard.curve).filter(|(w, g)| w.pitch > 0.0 && g.pitch > 0.0) {
                off.push((want.pitch - got.pitch).abs() * 100.0);
            }
            off.sort_by(f64::total_cmp);
            println!("  off by {:.1} ct in the middle, {:.1} for nine in ten", off[off.len() / 2], off[off.len() * 9 / 10]);
            crate::audio_data::write_wav(&std::path::PathBuf::from(std::env::var("MMS_PITCH_OUT").unwrap()).join(format!("{name}.wav")), 48000, &made.buffer.left, &made.buffer.right).unwrap();
        }
    }
}
