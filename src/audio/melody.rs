//! What is sung or played in a file, one note at a time: its pitch from moment to moment, and the
//! notes that makes (see `model::Melody`).
//!
//! The pitch is found as Pitch Correct finds it (`psola::Yin`), but with the file known from end to
//! end: a voice is followed back from where it was found to where it begins, a pitch an octave off
//! those either side is looked for again near them, and one lost for a moment is filled in.
//!
//! Notes are the steps that follow that pitch best: levels of a quarter semitone, being off them
//! costing as much as it is and as long as it lasts, and each step costing the same however far it
//! is. So a vibrato is one note and a run of short ones is many, whatever either is about. A note
//! ends, too, where there is no pitch, and where it dips in level and comes back: struck or sung
//! again.

use super::psola::{Yin, note};
use crate::audio_data::AudioBuffer;
use crate::model::{Heard, Melody, PitchNote};

/// How often the pitch is found, in seconds.
pub const HOP: f64 = 0.004;
/// The longest a pitch may be lost and be filled in, and be off by an octave and be looked for
/// again, in steps of `HOP`.
const LOST: usize = 5;
const LEAPT: usize = 15;
/// How many steps are gone through at once, and how many before them.
const PART: usize = 1000;
const WARM: usize = 25;
/// How far apart a note's levels are, in semitones.
const LEVEL: f64 = 0.25;
/// What a step to another level costs: this many semitones off for a second.
const STEP: f64 = 0.08;
/// How far off is as bad as it gets, in semitones.
const FAR: f64 = 3.0;
/// The shortest a note is, and is after a step, in seconds.
const SHORT: f64 = 0.04;
const PASSING: f64 = 0.06;
/// How far a note must dip in level, in dB, to be two.
const DIP: f64 = 8.0;

/// What is sung in `buffer`.
pub fn find(buffer: &AudioBuffer) -> Melody {
    let rate = buffer.rate as f64;
    let mix: Vec<f64> = buffer.left.iter().zip(&buffer.right).map(|(l, r)| 0.5 * (*l as f64 + *r as f64)).collect();
    let curve = curve(&mix, rate);
    let notes = notes(&mix, rate, &curve);
    Melody { curve, notes }
}

/// The pitch found around each `HOP`, a moment after the other.
fn curve(mix: &[f64], rate: f64) -> Vec<Heard> {
    let count = (mix.len() as f64 / rate / HOP).ceil() as usize;
    let mut found = vec![0.0; count];
    // A stretch at a time, some at once, each from a little before it: from where it is the same as
    // if it had been gone through from the start.
    let parts = std::sync::Mutex::new(found.chunks_mut(PART).enumerate());
    let work = || {
        let mut finder = Finder::new(mix, rate);
        loop {
            let Some((k, part)) = parts.lock().unwrap_or_else(|e| e.into_inner()).next() else { break };
            let from = k * PART;
            let mut before = (from.saturating_sub(WARM)..from).fold(0.0, |before, i| finder.at(i, before));
            for (i, period) in part.iter_mut().enumerate() {
                before = finder.at(from + i, before);
                *period = before;
            }
        }
    };
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 4).min(count.div_ceil(PART).max(1));
    std::thread::scope(|s| {
        (1..workers).for_each(|_| drop(s.spawn(work)));
        work();
    });
    let mut finder = Finder::new(mix, rate);
    // Back from where each voice was found, to where it begins.
    for i in (0..count.saturating_sub(1)).rev() {
        if found[i] <= 0.0 && found[i + 1] > 0.0 {
            found[i] = Some(finder.at(i, found[i + 1])).filter(|p| near(*p, found[i + 1])).unwrap_or(0.0);
        }
    }
    // An octave off for a moment.
    let mut i = 1;
    while i < count {
        let before = found[i - 1];
        let leapt = |p: f64| p > 0.0 && before > 0.0 && !near(p, before) && ((p / before).log2().abs() - 1.0).abs() < 0.1;
        if leapt(found[i])
            && let Some(back) = (i..count.min(i + LEAPT)).find(|&k| near(found[k], before))
        {
            for k in i..back {
                found[k] = Some(finder.at(k, found[k - 1])).filter(|p| near(*p, found[k - 1])).unwrap_or(0.0);
            }
            i = back;
        }
        i += 1;
    }
    // Lost for a moment.
    let mut i = 1;
    while i < count {
        if found[i] <= 0.0 && found[i - 1] > 0.0 {
            let Some(back) = (i..count).find(|&k| found[k] > 0.0) else { break };
            let (a, b) = (found[i - 1], found[back]);
            if back - i <= LOST && near(a, b) {
                let steps = (back - i + 1) as f64;
                (i..back).for_each(|k| found[k] = a + (b - a) * (k - i + 1) as f64 / steps);
            }
            i = back;
        }
        i += 1;
    }
    found.iter().enumerate().map(|(i, period)| Heard { at: i as f64 * HOP, pitch: if *period > 0.0 { note(rate / period) } else { 0.0 } }).collect()
}

/// Whether two periods could follow one another.
fn near(a: f64, b: f64) -> bool {
    a > 0.0 && b > 0.0 && (a / b - 1.0).abs() < 0.15
}

struct Finder<'a> {
    mix: &'a [f64],
    rate: f64,
    yin: Yin,
    frame: Vec<f64>,
}

impl<'a> Finder<'a> {
    fn new(mix: &'a [f64], rate: f64) -> Self {
        let yin = Yin::new(rate);
        Self { mix, rate, frame: vec![0.0; yin.frame()], yin }
    }

    /// The period in samples at step `i`, 0 for no pitch; `before` that beside it. What is compared
    /// is a window and the same a period on, so their middle is put there.
    fn at(&mut self, i: usize, before: f64) -> f64 {
        let about = if before > 0.0 { before } else { 0.5 * self.yin.longest as f64 };
        let from = (i as f64 * HOP * self.rate - 0.5 * (self.yin.window as f64 + about)).round() as i64;
        for (k, v) in self.frame.iter_mut().enumerate() {
            *v = usize::try_from(from + k as i64).ok().and_then(|k| self.mix.get(k)).copied().unwrap_or(0.0);
        }
        self.yin.period(&self.frame, before).unwrap_or(0.0)
    }
}

/// The notes `curve` makes, found in `mix`.
fn notes(mix: &[f64], rate: f64, curve: &[Heard]) -> Vec<PitchNote> {
    let level = levels(mix, rate, curve.len());
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < curve.len() {
        if curve[i].pitch <= 0.0 {
            i += 1;
            continue;
        }
        let end = (i..curve.len()).find(|&k| curve[k].pitch <= 0.0).unwrap_or(curve.len());
        for (a, b) in steps(&curve[i..end]) {
            spans.extend(struck(&level, i + a, i + b));
        }
        i = end;
    }
    let mut melody = Melody { curve: curve.to_vec(), notes: Vec::new() };
    // A step is half of one before what is found at it.
    let time = |k: usize| (k as f64 - 0.5).max(0.0) * HOP;
    melody.notes = spans
        .into_iter()
        .map(|(a, b)| (time(a), time(b)))
        .filter(|(a, b)| b - a >= SHORT - 1e-9)
        .filter_map(|(a, b)| Some(PitchNote::found(a, b, melody.centre(a, b)?)))
        .collect();
    melody.notes
}

/// How loud it is at each step, in dB, over the 20 ms about it.
fn levels(mix: &[f64], rate: f64, count: usize) -> Vec<f64> {
    let mut sum = Vec::with_capacity(mix.len() + 1);
    sum.push(0.0);
    for v in mix {
        sum.push(sum[sum.len() - 1] + v * v);
    }
    let at = |t: f64| ((t * rate).max(0.0) as usize).min(mix.len());
    (0..count)
        .map(|i| {
            let (a, b) = (at(i as f64 * HOP - 0.01), at(i as f64 * HOP + 0.01));
            10.0 * ((sum[b] - sum[a]) / (b - a).max(1) as f64 + 1e-12).log10()
        })
        .collect()
}

/// The stretches of a voice each at one level, by dynamic programming: the cheapest way through
/// all levels at all moments.
fn steps(voice: &[Heard]) -> Vec<(usize, usize)> {
    let (lo, hi) = voice.iter().fold((f64::MAX, f64::MIN), |(a, b), h| (a.min(h.pitch), b.max(h.pitch)));
    let count = ((hi - lo) / LEVEL).ceil() as usize + 1;
    let off = |h: &Heard, s: usize| (h.pitch - (lo + s as f64 * LEVEL)).abs().min(FAR) * HOP;
    let mut cost: Vec<f64> = (0..count).map(|s| off(&voice[0], s)).collect();
    // The level each was on a moment before, where it isn't the same.
    let mut from: Vec<Vec<u16>> = Vec::with_capacity(voice.len());
    for h in &voice[1..] {
        let best = (0..count).min_by(|a, b| cost[*a].total_cmp(&cost[*b])).unwrap_or(0);
        let least = cost[best] + STEP;
        from.push(
            (0..count)
                .map(|s| {
                    let stays = cost[s] <= least;
                    cost[s] = cost[s].min(least) + off(h, s);
                    if stays { s as u16 } else { best as u16 }
                })
                .collect(),
        );
    }
    let mut level = (0..count).min_by(|a, b| cost[*a].total_cmp(&cost[*b])).unwrap_or(0) as u16;
    let mut at = vec![level];
    for from in from.iter().rev() {
        level = from[level as usize];
        at.push(level);
    }
    at.reverse();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for (i, level) in at.iter().enumerate() {
        match spans.last_mut() {
            Some(last) if at[last.0] == *level => last.1 = i + 1,
            _ => spans.push((i, i + 1)),
        }
    }
    // A level passed on the way to another is part of the note it is nearer.
    let pitch = |s: &(usize, usize)| at[s.0] as f64;
    while spans.len() > 1
        && let Some(i) = (0..spans.len()).filter(|i| ((spans[*i].1 - spans[*i].0) as f64) * HOP < PASSING).min_by_key(|i| spans[*i].1 - spans[*i].0)
    {
        let away = |k: Option<&(usize, usize)>| k.map_or(f64::MAX, |k| (pitch(k) - pitch(&spans[i])).abs());
        let (before, after) = (away(i.checked_sub(1).and_then(|k| spans.get(k))), away(spans.get(i + 1)));
        let gone = spans.remove(i);
        if before <= after { spans[i - 1].1 = gone.1 } else { spans[i].0 = gone.0 }
    }
    spans
}

/// A note from `a` to `b` in as many as it is struck: cut where its `level` dips and comes back.
fn struck(level: &[f64], a: usize, b: usize) -> Vec<(usize, usize)> {
    let mut cuts = vec![a];
    // The loudest since the last cut, and the quietest since that.
    let (mut high, mut low) = (f64::MIN, (a, f64::MAX));
    for i in a..b {
        if level[i] > high && low.1 > high - DIP {
            (high, low) = (level[i], (i, level[i]));
        } else if level[i] < low.1 {
            low = (i, level[i]);
        }
        if low.1 <= high - DIP && level[i] >= low.1 + DIP {
            let whole = |from: usize, to: usize| (to - from) as f64 * HOP >= PASSING;
            if whole(cuts[cuts.len() - 1], low.0) && whole(low.0, b) {
                cuts.push(low.0);
            }
            (high, low) = (level[i], (i, level[i]));
        }
    }
    cuts.push(b);
    cuts.windows(2).map(|w| (w[0], w[1])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::dsp::midi_hz;
    use crate::audio::measure::{hiss, sung, vowel};

    const RATE: f64 = 48000.0;

    fn heard(x: &[f64]) -> Melody {
        let side: Vec<f32> = x.iter().map(|v| *v as f32).collect();
        find(&AudioBuffer::bare(RATE as u32, side.clone(), side))
    }

    #[test]
    fn a_sung_line_is_its_notes() {
        // Three notes gliding into one another, the second with a deep vibrato, then the last again
        // after a dip.
        let line = |t: f64| match t {
            t if t < 0.6 => 57.1,
            t if t < 0.66 => 57.1 + (t - 0.6) / 0.06 * 3.0,
            t if t < 1.6 => 60.1 + 0.8 * (std::f64::consts::TAU * 5.5 * (t - 0.66)).sin(),
            t if t < 1.64 => 60.1 - (t - 1.6) / 0.04 * 5.0,
            _ => 55.1,
        };
        let (x, _) = sung(RATE, 2.6, |t| midi_hz(line(t)), 1.0, 60);
        let mut x = vowel(&x, RATE);
        for (i, v) in x.iter_mut().enumerate() {
            let t = i as f64 / RATE;
            *v *= 1.0 - 0.9 * (1.0 - ((t - 2.1) / 0.03).abs()).max(0.0);
        }
        let found = heard(&x).notes;
        let said: Vec<_> = found.iter().map(|n| (n.start, n.end, n.pitch)).collect();
        assert_eq!(found.len(), 4, "{said:?}");
        for (n, (start, end, pitch)) in found.iter().zip([(0.0, 0.63, 57.1), (0.63, 1.62, 60.1), (1.62, 2.1, 55.1), (2.1, 2.6, 55.1)]) {
            assert!((n.start - start).abs() < 0.025 && (n.end - end).abs() < 0.025, "{said:?}");
            assert!((n.pitch - pitch).abs() < 0.1, "{said:?}");
        }
    }

    #[test]
    fn a_voice_is_found_from_where_it_begins_and_noise_is_none() {
        let (x, _) = sung(RATE, 0.5, |_| 220.0, 1.0, 60);
        let ess: Vec<f64> = hiss(RATE, 0.3, 4000.0, 9000.0, 3).iter().map(|v| v * 0.1).collect();
        let all: Vec<f64> = ess.iter().chain(&vowel(&x, RATE)).chain(&ess).copied().collect();
        let found = heard(&all);
        assert_eq!(found.notes.len(), 1, "{:?}", found.notes);
        let n = found.notes[0];
        assert!((n.start - 0.3).abs() < 0.016 && (n.end - 0.8).abs() < 0.016, "from {} to {}", n.start, n.end);
        assert!((n.pitch - 57.0).abs() < 0.03);
        assert!(found.curve.iter().filter(|h| h.at < 0.28 || h.at > 0.82).all(|h| h.pitch == 0.0));
        assert!(heard(&vec![0.0; 9600]).notes.is_empty() && heard(&[]).curve.is_empty());
    }

    #[test]
    fn a_scale_played_fast_is_every_note_of_it() {
        // Eighths at 150: a fifth of a second each, up a scale and half a semitone flat.
        let scale = [60.0, 62.0, 64.0, 65.0, 67.0, 69.0, 71.0, 72.0].map(|p| p - 0.4);
        let (x, _) = sung(RATE, 1.6, |t| midi_hz(scale[((t / 0.2) as usize).min(7)]), 1.0, 60);
        let found = heard(&vowel(&x, RATE)).notes;
        assert_eq!(found.len(), 8, "{found:?}");
        assert!(found.iter().zip(scale).all(|(n, p)| (n.pitch - p).abs() < 0.1), "{found:?}");
    }
}
