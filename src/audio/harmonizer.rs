//! The Harmonizer: up to four voices added to a sung or played line, each a fixed interval from it or
//! so many steps of a scale, so that a third stays the scale's third over every note.
//!
//! What moves them is the shifter (`shift`): for a line its Voice way, which knows the line's pitch and
//! leaves each voice the throat it was sung with, or gives it a larger or smaller one; for chords its
//! Tonal way, which knows no note, so there every step is the same interval all through. A voice goes
//! where the line goes, its vibrato, scoops and all, the interval over it changing with the note the
//! line is on. Which note that is is `on_note`'s to say, from the pitch as it is found, a little
//! before it is heard. While there is no pitch (a breath, a consonant) the interval changes at once,
//! as nothing is heard of it there.
//!
//! What has no pitch the shifter leaves as it is, so every voice's breath is the line's own: added up
//! they would come out as many times as loud as there are voices, where notes a third apart are
//! only as loud as so many singers. It is turned down to be no louder than those, by as much as the
//! voices are alike there (`alike`): not at all where each comes at its own time.
//!
//! No two people sing at once and in tune: singers in a choir are 16 to 30 cents apart (Cuesta,
//! Gómez, Martorell and Loáiciga, "Analysis of intonation in unison choir singing", ICMPC 2018). Each
//! voice comes later by up to its Timing and is off by up to its Drift, both wandering slowly by where
//! the song is. A voice that falls behind or catches up is bent as by a Doppler shift, by up to half a
//! semitone at the longest Timing, which its pitch is moved against as it is made.

use std::f64::consts::{FRAC_PI_4, SQRT_2};

use super::dsp::{Block, Context, Eased, Effect, Glides, Ramp, STRETCH, db_to_gain, param, peak};
use super::lfo::{Lfo, Rate};
use super::on_note::OnNote;
use super::shift::{Modes, Shift, Way};
use super::stretch;
use crate::model::{harmonizer as h, lfo::Wave};

/// What moves the voices, in the order of the Mode's choices.
const WAYS: [Way; 2] = [Way::Voice, Way::Tonal];
/// How far ahead of where it is a voice's line is read, in samples (as far as `stretch::near` reaches).
const AHEAD: usize = 8;
/// How long a change of how late a voice is takes to get most of the way, each half of one of how loud
/// it is, and of one from what has a pitch to what has none, in seconds.
const SETTLE: f64 = 0.03;
const SETTLE_GAIN: f64 = 0.003;
const SETTLE_BREATH: f64 = 0.0015;
/// How often what the Timing and the Drift do turns another way, in Hz: about once a word, and once a
/// note.
const SLOW: f64 = 0.45;
const QUICK: f64 = 1.3;
/// How far apart two voices' breaths are half alike, in seconds, and how far apart their formants, in
/// semitones.
const APART: f64 = 0.0001;
const APART_FORMANT: f64 = 0.2;

/// How late it is in `mode` at `rate`, in samples.
pub fn latency(mode: usize, rate: f64) -> usize {
    WAYS[mode.min(WAYS.len() - 1)].latency(rate) + AHEAD
}

struct Voice {
    /// How far it is from the line, in semitones, as it glides to where it is going, and how many
    /// samples from there.
    interval: Ramp,
    going: f64,
    left: usize,
    /// How far off that it sings (its Detune and Drift), and how far off it is made, against how
    /// falling behind bends it.
    off: f64,
    made: Ramp,
    formant: Ramp,
    /// How late it is, in samples, and how loud on each side.
    late: Ramp,
    gain: Eased<2>,
}

impl Voice {
    fn new(rate: f64) -> Self {
        let rests = Ramp::default();
        Self { interval: rests, going: 0.0, left: 0, off: 0.0, made: rests, formant: rests, late: rests, gain: Eased::new(SETTLE_GAIN, rate) }
    }

    /// Whether it is heard, or on its way to be.
    fn sings(&self) -> bool {
        !self.gain.at()[0].is_nan() && !self.gain.rests_at([0.0; 2])
    }

    /// Sets it on its way to `interval`, there in `samples`.
    fn go(&mut self, interval: f64, samples: usize) {
        if interval == self.going && (samples > 0 || self.left == 0) {
            return;
        }
        self.going = interval;
        self.left = samples;
        self.interval.aim(interval, (samples > 0).then_some(samples));
    }

    /// How far it is moved now.
    fn shift(&mut self) -> Shift {
        if self.left > 0 {
            self.left -= 1;
            self.interval.next();
            if self.left == 0 {
                self.interval.aim(self.going, None);
            }
        }
        Shift { pitch: self.interval.at + self.made.next(), formant: self.formant.next() }
    }
}

pub struct Harmonizer {
    rate: f64,
    modes: Modes<2>,
    /// The note the line is on, where the pitch it was last told of was found, and how many samples
    /// ago.
    on: OnNote,
    found: f64,
    since: usize,
    /// What came in and what each voice sang, by sample (a ring), and how many came.
    dry: Vec<[f64; 2]>,
    sung: Vec<[[f64; 2]; h::COUNT]>,
    taken: usize,
    /// The pitch each voice sang, by stretch (a ring), 0 for none.
    pitches: Vec<[f32; h::COUNT]>,
    voices: [Voice; h::COUNT],
    dry_gain: Eased<1>,
    /// How loud what they have of what comes in is: less where that has no pitch.
    breath: Eased<1>,
    slow: Lfo,
    quick: Lfo,
    /// Samples until all that is worked out again.
    left: usize,
    /// How many samples late what comes in is.
    late: f64,
    glides: Glides,
    last: Option<super::Probe>,
}

impl Harmonizer {
    pub fn new(rate: f64) -> Self {
        let most = (0..WAYS.len()).map(|mode| latency(mode, rate)).max().unwrap_or(0);
        let longest = ((h::MOST_DELAY + h::MOST_TIMING) as f64 / 1000.0 * rate) as usize + 4 * AHEAD;
        let ring = longest.next_power_of_two();
        Self {
            rate,
            modes: Modes::new(WAYS, rate, h::COUNT),
            on: OnNote::default(),
            found: 0.0,
            since: 0,
            dry: vec![[0.0; 2]; (most + 1).next_power_of_two()],
            sung: vec![[[0.0; 2]; h::COUNT]; ring],
            taken: 0,
            pitches: vec![[0.0; h::COUNT]; ring / STRETCH],
            voices: std::array::from_fn(|_| Voice::new(rate)),
            dry_gain: Eased::new(SETTLE_GAIN, rate),
            breath: Eased::new(SETTLE_BREATH, rate),
            slow: Lfo::default(),
            quick: Lfo::default(),
            left: 0,
            late: 0.0,
            glides: Glides::new(),
            last: None,
        }
    }

    /// Works out what the voices do over the next `samples`, by the parameters `now` gives.
    fn aim(&mut self, ctx: &Context, mode: usize, samples: usize, params: &[f32], now: impl Fn(usize) -> f64) {
        let rate = self.rate;
        let settled = 1.0 - (-(samples as f64) / (SETTLE * rate)).exp();
        let level = |db: f64| if db <= h::SILENT + 0.1 { 0.0 } else { db_to_gain(db) };
        let mask = h::mask(params, ctx.scale);
        let note = self.on.note().unwrap_or(60.0) as i64;
        let pitch = self.modes.shifter().pitch();
        let (glide, spread, voices) = ((now(h::GLIDE) / 1000.0 * rate).round() as usize, now(h::SPREAD) / 100.0, level(now(h::VOICES)));
        let stretch = self.taken / STRETCH;
        let mut pitches = [0.0; h::COUNT];
        for (k, voice) in self.voices.iter_mut().enumerate() {
            let own = |field: usize| now(h::voice(k, field));
            let interval = h::interval(params, k, mask, note);
            let loud = if interval.is_some() { level(own(h::LEVEL)) * voices * SQRT_2 } else { 0.0 };
            let angle = ((own(h::PAN) / 100.0 * spread).clamp(-1.0, 1.0) + 1.0) * FRAC_PI_4;
            let unheard = !voice.sings();
            voice.gain.ask([angle.cos(), angle.sin()].map(|side| side * loud));
            if let Some(interval) = interval {
                let at_once = unheard || mode == h::LINE && pitch.is_none();
                voice.go(interval as f64, if at_once { 0 } else { glide });
            }
            // Each is somewhere else in the same waves, and not where they turn together.
            let place = 1000.0 * (k + 1) as f64 + 0.27 * k as f64;
            let timing = own(h::TIMING) / 1000.0 * rate;
            let late = (own(h::DELAY) / 1000.0 * rate).round() + timing * (0.5 + 0.5 * self.slow.at(Wave::Wander, place));
            let left = late - voice.late.at;
            if unheard || left.abs() < 1e-6 {
                voice.late.aim(late, None);
            } else {
                voice.late.aim(voice.late.at + left * settled, Some(samples));
            }
            // By when what is made now is heard, how much of a sample it falls behind a sample.
            let ahead = place + (late / rate - SETTLE) * SLOW;
            let behind = timing * 0.5 * (self.slow.at(Wave::Wander, ahead + 0.01) - self.slow.at(Wave::Wander, ahead - 0.01)) / 0.02 * SLOW / rate;
            let drift = own(h::DRIFT) / 100.0 * (0.6 * self.quick.at(Wave::Wander, place) + 0.4 * self.slow.at(Wave::Wander, place + 500.0));
            voice.off = own(h::DETUNE) / 100.0 + drift;
            voice.made.aim(voice.off - 12.0 * (1.0 - behind).log2(), (!unheard).then_some(samples));
            voice.formant.aim(own(h::FORMANT), (!unheard).then_some(samples));
            if let Some(pitch) = pitch.filter(|_| voice.sings()) {
                pitches[k] = (pitch + voice.interval.at + voice.off) as f32;
            }
        }
        let kept = self.pitches.len();
        self.pitches[stretch % kept] = pitches;
        let dry = level(now(h::DRY));
        self.dry_gain.ask([dry]);
        let breath = if mode == h::LINE && pitch.is_none() { now(h::BREATH) / 100.0 * alike(&self.voices, dry, rate) } else { 1.0 };
        self.breath.ask([breath]);
    }
}

/// How loud the voices' breaths are to be for them and the `dry` one, all the line's own, to be as
/// loud together as so many people's: where two are heard within a tenth of a millisecond they add up
/// to twice one of them, not to √2.
fn alike(voices: &[Voice; h::COUNT], dry: f64, rate: f64) -> f64 {
    let near = |late: f64, formant: f64| 1.0 / (1.0 + (late / (APART * rate)).powi(2) + (formant / APART_FORMANT).powi(2));
    // The power of the voices among themselves, with the dry, and by themselves each.
    let (mut among, mut with, mut each) = (0.0, 0.0, 0.0);
    for a in voices {
        for side in 0..2 {
            with += 2.0 * dry * a.gain.at()[side] * near(a.late.at, a.formant.at);
            each += a.gain.at()[side].powi(2);
            among += voices.iter().map(|b| a.gain.at()[side] * b.gain.at()[side] * near(a.late.at - b.late.at, a.formant.at - b.formant.at)).sum::<f64>();
        }
    }
    if among <= 0.0 { 1.0 } else { ((with * with + 4.0 * among * each).sqrt() - with) / (2.0 * among) }
}

impl Effect for Harmonizer {
    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn comes_late(&mut self, samples: u32) {
        self.late = samples as f64;
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let input = peak(buf, ctx.len);
        let asked = (param(params, h::MODE, 0.0).round().max(0.0) as usize).min(WAYS.len() - 1);
        let glide = self.glides.begin(params, ctx.len);
        let scale = h::mask(params, ctx.scale);
        let (dry_mask, mask) = (self.dry.len() - 1, self.sung.len() - 1);
        for i in 0..ctx.len {
            let (mode, takes) = self.modes.run(asked);
            if self.left == 0 {
                // To the next frame that is a multiple of `STRETCH`, however the blocks fall.
                self.left = STRETCH - ((ctx.frame + i as u64) % STRETCH as u64) as usize;
                let end = i + self.left - 1;
                let late = self.late + latency(mode, self.rate) as f64;
                self.slow.place(ctx, end, late, Rate::Hz(SLOW));
                self.quick.place(ctx, end, late, Rate::Hz(QUICK));
                self.aim(ctx, mode, self.left, params, |index| glide.at(index, end.min(ctx.len - 1), 0.0));
            }
            self.left -= 1;
            let dry = [buf.l[i] as f64, buf.r[i] as f64];
            self.dry[self.taken & dry_mask] = dry;
            let held = self.dry[self.taken.wrapping_sub(latency(mode, self.rate)) & dry_mask];
            // As many as there are up to the last that is heard.
            let sing = self.voices.iter().rposition(Voice::sings).map_or(0, |k| k + 1);
            let mut shifts = [[Shift::default(); 2]; h::COUNT];
            for (shifts, voice) in shifts.iter_mut().zip(&mut self.voices) {
                *shifts = [voice.shift(); 2];
            }
            let mut moved = [[0.0; 2]; h::COUNT];
            let shifter = self.modes.shifter();
            shifter.tick(dry.map(|v| v * takes), &shifts[..sing], &mut moved);
            self.since += 1;
            if let Some(found) = shifter.found().filter(|f| f.at != self.found) {
                self.on.hear((found.period > 0.0).then_some(found.pitch), self.since as f64 / self.rate, scale);
                (self.found, self.since) = (found.at, 0);
            }
            self.breath.step();
            let [breath] = self.breath.at();
            self.sung[self.taken & mask] = moved.map(|v| v.map(|v| v * breath));
            self.dry_gain.step();
            let [level] = self.dry_gain.at();
            let mut out = held.map(|v| v * level);
            for (k, voice) in self.voices.iter_mut().enumerate().take(sing) {
                let late = voice.late.next();
                // Between samples only where it is.
                let late = if (late - late.round()).abs() < 1e-6 { late.round() } else { late };
                let at = AHEAD as f64 + late;
                let base = at.ceil();
                let from = self.taken.wrapping_sub(base as usize);
                let pace = 1.0 - voice.late.step;
                let read = stretch::near(base - at, pace.abs().clamp(1.0, 1.0 + late / AHEAD as f64), |j| self.sung[from.wrapping_add_signed(j as isize) & mask][k]);
                voice.gain.step();
                for ((out, read), gain) in out.iter_mut().zip(read).zip(voice.gain.at()) {
                    *out += read * gain;
                }
            }
            self.taken += 1;
            let heard = self.modes.heard();
            (buf.l[i], buf.r[i]) = ((out[0] * heard) as f32, (out[1] * heard) as f32);
        }
        // Each where it is heard, which is as late as it is.
        let stretch = self.taken.saturating_sub(1) / STRETCH;
        let kept = self.pitches.len();
        let voices = std::array::from_fn(|k| {
            let back = (self.voices[k].late.at / STRETCH as f64) as usize;
            if self.voices[k].sings() && back <= stretch { self.pitches[(stretch - back) % kept][k] } else { 0.0 }
        });
        let sung = self.modes.shifter().pitch().unwrap_or(0.0) as f32;
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: 1.0, pitch: [sung, 0.0, 0.0], voices, ..Default::default() });
    }
}

#[cfg(test)]
mod tests {
    use super::super::dsp::{Biquad, SLICE, white};
    use super::super::pitch_correct::tests::{cents, detect, sung, vowel};
    use super::*;
    use crate::model::{Device, Scale, ScaleKind, Uid};
    use std::f64::consts::TAU;

    const RATE: f64 = 48000.0;

    fn device(edits: &[(usize, f32)]) -> Device {
        let mut device = Device::create("Harmonizer", Uid(1)).unwrap();
        for (i, v) in edits {
            device.params[*i].value = device.params[*i].normalize(*v);
        }
        device
    }

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        device(edits).params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// Voice `k` alone, in the middle and as exact as it can sing, with `own` of its parameters set;
    /// nothing else is heard.
    fn only(k: usize, own: &[(usize, f32)]) -> Vec<(usize, f32)> {
        let off = (0..h::COUNT).filter(|v| *v != k).map(|v| (h::voice(v, h::BY), h::OFF as f32));
        let exact = [(h::BY, h::BY_STEPS as f32), (h::PAN, 0.0), (h::TIMING, 0.0), (h::DRIFT, 0.0)];
        off.chain([(h::DRY, -60.0), (h::VOICES, 0.0)]).chain(exact.iter().chain(own).map(|(field, v)| (h::voice(k, *field), *v))).collect()
    }

    /// Every voice off.
    fn none() -> Vec<(usize, f32)> {
        (0..h::COUNT).map(|k| (h::voice(k, h::BY), h::OFF as f32)).collect()
    }

    fn c_major() -> u16 {
        Scale { root: 0, kind: ScaleKind::Major }.mask()
    }

    struct Song {
        rate: f64,
        block: usize,
        scale: u16,
        /// The beat it starts at.
        beat: f64,
    }

    const SONG: Song = Song { rate: RATE, block: SLICE, scale: 0, beat: 0.0 };

    /// `x` through it, with the parameters `at` gives for each second, and its probes.
    fn play(song: &Song, x: &[[f64; 2]], at: impl Fn(f64) -> Vec<f32>) -> (Vec<[f64; 2]>, Vec<super::super::Probe>) {
        let mut fx = Harmonizer::new(song.rate);
        let (mut out, mut probes) = (Vec::with_capacity(x.len()), Vec::new());
        let bps = 2.0 / song.rate;
        for chunk in x.chunks(song.block) {
            let mut b = Block::default();
            for (i, v) in chunk.iter().enumerate() {
                (b.l[i], b.r[i]) = (v[0] as f32, v[1] as f32);
            }
            let beat = song.beat + out.len() as f64 * bps;
            let ctx = Context { sample_rate: song.rate as f32, beat, position: beat, beats_per_sample: bps, len: chunk.len(), tempo: 120.0, playing: true, frame: out.len() as u64, scale: song.scale, swing: Default::default(), oversample: 4, behind: 0.0 };
            fx.process(&ctx, &at(out.len() as f64 / song.rate), &mut b);
            out.extend((0..chunk.len()).map(|i| [b.l[i] as f64, b.r[i] as f64]));
            probes.extend(fx.probe());
        }
        (out, probes)
    }

    /// What comes out for `x` on both sides, as long as it, what it is late taken off.
    fn sides(song: &Song, x: &[f64], params: &[f32]) -> Vec<[f64; 2]> {
        let late = latency(params[h::MODE] as usize, song.rate);
        let x: Vec<[f64; 2]> = x.iter().copied().chain(std::iter::repeat_n(0.0, late)).map(|v| [v; 2]).collect();
        play(song, &x, |_| params.to_vec()).0.split_off(late)
    }

    /// The left of it at 48 kHz in C major.
    fn run(x: &[f64], params: &[f32]) -> Vec<f64> {
        sides(&Song { scale: c_major(), ..SONG }, x, params).iter().map(|v| v[0]).collect()
    }

    fn hz(note: f64) -> f64 {
        440.0 * 2f64.powf((note - 69.0) / 12.0)
    }

    fn level(x: impl IntoIterator<Item = f64>) -> f64 {
        let (sum, n) = x.into_iter().fold((0.0, 0.0), |(s, n), v| (s + v * v, n + 1.0));
        10.0 * (sum / n).max(1e-20).log10()
    }

    /// The scale of C major sung up out of a throat, half a second on each note.
    const UP: [i64; 8] = [60, 62, 64, 65, 67, 69, 71, 72];
    const EACH: f64 = 0.5;

    fn sung_up() -> Vec<f64> {
        vowel(&sung(UP.len() as f64 * EACH, |t| hz(UP[((t / EACH) as usize).min(UP.len() - 1)] as f64), 1.0).0)
    }

    /// How far `x` is from `want` (a note for each of `UP`'s) in cents, on average over the note it
    /// is furthest from and at worst, but for each note's first 150 ms and last 50.
    fn off_tune(x: &[f64], want: impl Fn(i64) -> f64) -> (f64, f64) {
        let found = detect(x);
        UP.iter().enumerate().fold((0.0, 0.0), |(most, worst), (k, note)| {
            let start = k as f64 * EACH;
            let off: Vec<f64> = found.iter().filter(|(c, _)| (start + 0.15..start + EACH - 0.05).contains(&(c / RATE))).map(|(_, p)| p.map_or(1200.0, |p| cents(p, hz(want(*note))))).collect();
            let mean = off.iter().sum::<f64>() / off.len() as f64;
            (f64::max(most, mean.abs()), off.iter().fold(worst, |m, v| f64::max(m, v.abs())))
        })
    }

    #[test]
    #[ignore]
    fn probe_series() {
        let x: Vec<[f64; 2]> = vowel(&sung(8.0, |_| 220.0, 1.0).0).iter().map(|v| [*v; 2]).collect();
        let p = values(&only(0, &[(h::STEPS, 0.0), (h::TIMING, 60.0), (h::DRIFT, 0.0)]));
        let mut fx = Harmonizer::new(RATE);
        let (mut out, mut inner) = (Vec::new(), Vec::new());
        let bps = 2.0 / RATE;
        for chunk in x.chunks(64) {
            let mut b = Block::default();
            for (i, v) in chunk.iter().enumerate() {
                (b.l[i], b.r[i]) = (v[0] as f32, v[1] as f32);
            }
            let beat = out.len() as f64 * bps;
            fx.process(&Context { sample_rate: RATE as f32, beat, position: beat, beats_per_sample: bps, len: chunk.len(), tempo: 120.0, playing: true, frame: out.len() as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 }, &p, &mut b);
            out.extend((0..chunk.len()).map(|i| b.l[i] as f64));
            inner.push((fx.voices[0].late.at, fx.voices[0].made.at));
        }
        for (c, p) in detect(&out).into_iter().skip(100).step_by(4) {
            let k = (c / 64.0) as usize;
            let late = |k: usize| inner[k.min(inner.len() - 1)].0;
            let bend = 1200.0 * (1.0 - (late(k + 3) - late(k - 3)) / 384.0).log2();
            let made = inner[((c - late(k) - 8.0) / 64.0) as usize].1 * 100.0;
            println!("{:.3} s: {:+.1} ct, late {:.0}, bent {bend:+.1}, made {made:+.1}", c / RATE, p.map_or(999.0, |p| cents(p, 220.0)), late(k));
        }
        let p = values(&only(0, &[(h::STEPS, 2.0)]).into_iter().chain([(h::GLIDE, 0.0)]).collect::<Vec<_>>());
        let x: Vec<[f64; 2]> = vowel(&sung(1.2, |t| hz(if t < 0.6 { 60.0 } else { 62.0 }), 1.0).0).iter().map(|v| [*v; 2]).collect();
        for (k, p) in play(&Song { scale: c_major(), ..SONG }, &x, |_| p.clone()).1.iter().enumerate() {
            let t = ((k + 1) as f64 * 64.0 - 1556.0) / RATE - 0.6;
            if (-0.02..0.15).contains(&t) {
                println!("{:.0} ms: sung {:.2}, voice {:.2}", t * 1000.0, p.pitch[0], p.voices[0]);
            }
        }
    }

    #[test]
    #[ignore]
    fn probe_cost() {
        let x: Vec<[f64; 2]> = vowel(&sung(4.0, |_| 220.0, 1.0).0).iter().map(|v| [*v; 2]).collect();
        let all: Vec<(usize, f32)> = (0..4).map(|k| (h::voice(k, h::BY), 1.0)).collect();
        let with = |more: Vec<(usize, f32)>| values(&all.iter().copied().chain(more).collect::<Vec<_>>());
        let blocks = x.len() as f64 / 64.0;
        for (name, p) in [("no voices", values(&none())), ("two", values(&[])), ("four", with(vec![])), ("four, exact", with((0..4).map(|k| (h::voice(k, h::TIMING), 0.0)).collect())), ("four, formants", with((0..4).map(|k| (h::voice(k, h::FORMANT), 2.0)).collect())), ("chords, two", values(&[(h::MODE, 1.0)])), ("chords, four", with(vec![(h::MODE, 1.0)]))] {
            let t = std::time::Instant::now();
            play(&SONG, &x, |_| p.clone());
            println!("{name}: {:.1} us a block", t.elapsed().as_secs_f64() * 1e6 / blocks);
        }
        let mut fx = super::super::pitch_correct::PitchCorrect::new(RATE);
        let p: Vec<f32> = Device::create("Pitch Correct", Uid(0)).unwrap().params.iter().map(|p| p.denormalize(p.value)).collect();
        let t = std::time::Instant::now();
        for chunk in x.chunks(64) {
            let mut b = Block::default();
            for (i, v) in chunk.iter().enumerate() {
                (b.l[i], b.r[i]) = (v[0] as f32, v[1] as f32);
            }
            fx.process(&Context { sample_rate: RATE as f32, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: chunk.len(), tempo: 120.0, playing: true, frame: 0, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 }, &p, &mut b);
        }
        println!("Pitch Correct: {:.1} us", t.elapsed().as_secs_f64() * 1e6 / blocks);
    }

    /// Up a scale, a voice by steps is on the scale's note that many over or under each, and one by
    /// semitones as far over every note.
    #[test]
    fn every_voice_is_in_tune_over_every_note() {
        let x = sung_up();
        for steps in [2, -3, 4, -7, 7] {
            for k in [0, 3] {
                let (mean, worst) = off_tune(&run(&x, &values(&only(k, &[(h::STEPS, steps as f32)]))), |note| (note + crate::model::steps_from(c_major(), note, steps) as i64) as f64);
                assert!(mean < 1.0 && worst < 3.0, "voice {} {steps:+} steps: {mean:.2} ct off on average, {worst:.2} at worst", k + 1);
            }
        }
        for (semitones, detune, formant) in [(7, 0.0, 0.0), (-5, 12.0, 2.0), (12, -20.0, -3.0)] {
            let p = values(&only(1, &[(h::BY, h::BY_SEMITONES as f32), (h::SEMITONES, semitones as f32), (h::DETUNE, detune), (h::FORMANT, formant)]));
            let (mean, worst) = off_tune(&run(&x, &p), |note| note as f64 + semitones as f64 + detune as f64 / 100.0);
            assert!(mean < 1.0 && worst < 3.0, "{semitones:+} semitones and {detune} ct: {mean:.2} ct off on average, {worst:.2} at worst");
        }
    }

    /// Without a scale, and for chords, two steps are a major third over any note.
    #[test]
    fn without_a_scale_a_third_is_a_major_one() {
        let x = sung_up();
        let p = values(&only(0, &[(h::STEPS, 2.0)]));
        let out: Vec<f64> = sides(&SONG, &x, &p).iter().map(|v| v[0]).collect();
        let (mean, _) = off_tune(&out, |note| note as f64 + 4.0);
        assert!(mean < 1.0, "{mean:.2} ct off");
    }

    /// The intervals voice 1 is at over a line, one after the other, by its probes, gone to at once.
    fn intervals(x: &[f64], own: &[(usize, f32)]) -> Vec<f64> {
        let p = values(&only(0, own).into_iter().chain([(h::GLIDE, 0.0)]).collect::<Vec<_>>());
        let x: Vec<[f64; 2]> = x.iter().map(|v| [*v; 2]).collect();
        let mut seen: Vec<f64> = play(&Song { scale: c_major(), ..SONG }, &x, |_| p.clone()).1.iter().filter(|p| p.pitch[0] > 0.0 && p.voices[0] > 0.0).map(|p| (p.voices[0] - p.pitch[0]).round() as f64).collect();
        seen.dedup();
        seen
    }

    /// Over E with a vibrato that reaches F and D sharp, and over breaths and a scoop back to it, the
    /// third stays the one it is there.
    #[test]
    fn vibrato_and_breaths_change_no_interval() {
        for depth in [30.0, 60.0, 90.0] {
            let x = vowel(&sung(2.5, |t| hz(64.0) * 2f64.powf(depth * ((t - 0.3) / 0.4).clamp(0.0, 1.0) * (TAU * 5.5 * t).sin() / 1200.0), 1.0).0);
            assert_eq!(intervals(&x, &[(h::STEPS, 2.0)]), [3.0], "a vibrato of {depth} ct");
        }
        let mut s = 11;
        let steady = vowel(&sung(0.6, |_| hz(64.0), 1.0).0);
        let scooped = vowel(&sung(0.6, |t| hz(64.0 - 0.8 * (1.0 - t / 0.08).max(0.0)), 1.0).0);
        let mut breath = || (0..9600).map(|_| white(&mut s) * 0.03).collect::<Vec<f64>>();
        let x = [steady, breath(), scooped.clone(), breath(), scooped].concat();
        assert_eq!(intervals(&x, &[(h::STEPS, 2.0)]), [3.0], "breaths and scoops");
        // And a line that does move is followed to each note and to none between.
        let line = |t: f64| [60.0, 64.0, 62.0, 65.0, 60.0][((t / 0.4) as usize).min(4)];
        let legato = vowel(&sung(2.0, |t| hz((0..20).map(|k| line((t - 0.003 * k as f64).max(0.0))).sum::<f64>() / 20.0), 1.0).0);
        assert_eq!(intervals(&legato, &[(h::STEPS, 2.0)]), [4.0, 3.0, 4.0], "C, E and D, F and C");
    }

    /// A voice is at the interval of the line's next note as the line gets there, or 50 ms after where
    /// that is only a semitone off, as far as a vibrato goes.
    #[test]
    fn an_interval_changes_as_the_line_gets_to_its_note() {
        let p = values(&only(0, &[(h::STEPS, 2.0)]).into_iter().chain([(h::GLIDE, 0.0)]).collect::<Vec<_>>());
        for (from, to, slide, most) in [(60, 62, 0.0, 0.01), (62, 60, 0.03, 0.03), (60, 64, 0.0, 0.01), (60, 64, 0.08, 0.08), (64, 65, 0.0, 0.05), (72, 71, 0.03, 0.07)] {
            let at = |t: f64| from as f64 + (to - from) as f64 * if t < 0.6 { 0.0 } else { ((t - 0.6) / f64::max(slide, 1e-9)).min(1.0) };
            let x: Vec<[f64; 2]> = vowel(&sung(1.2, |t| hz(at(t)), 1.0).0).iter().map(|v| [*v; 2]).collect();
            let probes = play(&Song { scale: c_major(), ..SONG }, &x, |_| p.clone()).1;
            let by = crate::model::steps_from(c_major(), to, 2) as f32;
            let last = probes.iter().rposition(|p| p.pitch[0] > 0.0 && (p.voices[0] - p.pitch[0] - by).abs() > 0.05).unwrap();
            let took = ((last + 1) * SLICE - latency(h::LINE, RATE)) as f64 / RATE - 0.6;
            assert!(took < most, "{from} to {to} over {slide} s: its third is there after {:.0} ms", took * 1000.0);
        }
    }

    /// With no voices, or none of them heard, it passes everything to the bit, as late as the device
    /// says, at any rate and in either mode.
    #[test]
    fn without_voices_it_is_untouched_and_as_late_as_it_says() {
        let mut s = 5;
        for mode in [h::LINE, h::CHORDS] {
            for rate in [44100.0, 48000.0, 96000.0] {
                let x: Vec<[f64; 2]> = (0..rate as usize / 2).map(|_| [white(&mut s) * 0.5, white(&mut s) * 0.3].map(|v| v as f32 as f64)).collect();
                for (what, edits) in [("no voices", none()), ("voices at nothing", vec![(h::VOICES, -60.0)])] {
                    let edits: Vec<(usize, f32)> = edits.into_iter().chain([(h::MODE, mode as f32)]).collect();
                    let late = device(&edits).builtin_latency(rate as f32) as usize;
                    assert_eq!(late, latency(mode, rate));
                    let y = play(&Song { rate, ..SONG }, &x, |_| values(&edits)).0;
                    assert!(y[late..] == x[..x.len() - late] && y[..late].iter().all(|v| *v == [0.0; 2]), "{what} in {} at {rate}", h::MODES[mode]);
                }
            }
        }
        assert_eq!([h::LINE, h::CHORDS].map(|mode| latency(mode, 48000.0)), [1556, 6151]);
        assert_eq!(device(&[]).latency_param(), Some(h::MODE), "the mode isn't automated: its latency is planned");
    }

    /// A voice in unison comes when the dry does, to the sample, and one with a Delay that much later.
    #[test]
    fn voices_line_up_with_the_dry() {
        let x = vowel(&sung(1.0, |_| 220.0, 1.0).0);
        for mode in [h::LINE, h::CHORDS] {
            for ms in [0.0, 20.0] {
                let edits: Vec<(usize, f32)> = only(0, &[(h::STEPS, 0.0), (h::DELAY, ms)]).into_iter().chain([(h::MODE, mode as f32)]).collect();
                let y = run(&x, &values(&edits));
                let by = (values(&edits)[h::voice(0, h::DELAY)] as f64 / 1000.0 * RATE).round() as usize;
                let worst = (12000 + by..36000).fold(0.0f64, |m, i| m.max((y[i] - x[i - by]).abs()));
                assert!(worst < 1e-5, "{}, {ms} ms: off by {worst}", h::MODES[mode]);
            }
        }
    }

    /// Four voices and the line are as loud over a breath as over a note: seven decibels over it, as
    /// five people are, not fourteen. The Breath turns the voices' down from there.
    #[test]
    fn a_breath_is_no_louder_than_as_many_people_are() {
        let mut s = 21;
        let breath: Vec<f64> = (0..48000).map(|_| white(&mut s) * 0.1).collect();
        let all = |timing: f32, delay: f32, more: &[(usize, f32)]| {
            let own = (0..h::COUNT).flat_map(|k| [(h::BY, 1.0), (h::PAN, 0.0), (h::TIMING, timing), (h::DELAY, delay * k as f32)].map(|(field, v)| (h::voice(k, field), v)));
            values(&own.chain([(h::VOICES, 0.0)]).chain(more.iter().copied()).collect::<Vec<_>>())
        };
        for (what, p, want) in [("at once", all(0.0, 0.0, &[]), 7.0), ("each at its time", all(25.0, 0.0, &[]), 7.0), ("one after the other", all(0.0, 60.0, &[]), 7.0), ("without", all(0.0, 0.0, &[(h::BREATH, 0.0)]), 0.0)] {
            let y = run(&breath, &p);
            let over = level(y[14400..].iter().copied()) - level(breath[14400..].iter().copied());
            assert!((over - want).abs() < 1.0, "{what}: {over:.1} dB over the line's own");
        }
    }

    /// A Drift goes up to as far as it says and no further, a Timing doesn't bend the pitch, and each
    /// voice wanders its own way, the same whenever that place in the song is played.
    #[test]
    fn looseness_wanders_with_the_song() {
        let x: Vec<[f64; 2]> = vowel(&sung(8.0, |_| 220.0, 1.0).0).iter().map(|v| [*v; 2]).collect();
        let loose = |k: usize, timing: f32, drift: f32| values(&only(k, &[(h::STEPS, 0.0), (h::TIMING, timing), (h::DRIFT, drift)]));
        // From half a second after beat `from` on, every 5 ms.
        let heard = |from: f64, x: &[[f64; 2]], p: &[f32]| -> Vec<f64> {
            let out: Vec<f64> = play(&Song { beat: from, ..SONG }, x, |_| p.to_vec()).0.iter().map(|v| v[0]).collect();
            let found = detect(&out);
            let at = |t: f64| found.iter().min_by(|a, b| (a.0 - t).abs().total_cmp(&(b.0 - t).abs())).and_then(|(_, p)| *p).map_or(1200.0, |p| cents(p, 220.0));
            (100..(x.len() as f64 / RATE / 0.005) as usize - 10).map(|k| at(k as f64 * 0.005 * RATE)).collect()
        };
        let most = |x: &[f64]| x.iter().fold(0.0f64, |m, v| m.max(v.abs()));
        let rms = |x: &[f64]| (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).sqrt();
        let drifts = [0, 1].map(|k| heard(0.0, &x, &loose(k, 0.0, 30.0)));
        for drift in &drifts {
            assert!(most(drift) < 32.0 && rms(drift) > 6.0, "a Drift of 30 ct: {:.1} at most, {:.1} on average", most(drift), rms(drift));
        }
        let apart: Vec<f64> = drifts[0].iter().zip(&drifts[1]).map(|(a, b)| a - b).collect();
        assert!(rms(&apart) > 8.0, "two voices are {:.1} ct apart", rms(&apart));
        // From beat 8 on, four seconds in, as it is there from the start.
        let later = heard(8.0, &x[..4 * 48000], &loose(0, 0.0, 30.0));
        let same = rms(&drifts[0][800..].iter().zip(&later).map(|(a, b)| a - b).collect::<Vec<_>>());
        assert!(same < 1.0, "the same place in the song is {same:.2} ct off");
        let timed = heard(0.0, &x, &loose(0, 60.0, 0.0));
        assert!(most(&timed) < 6.0 && rms(&timed) < 2.0, "a Timing of 60 ms bends it by up to {:.1} ct, {:.1} on average", most(&timed), rms(&timed));
    }

    /// However the blocks fall it is the same, but for what settles between them.
    #[test]
    fn it_is_the_same_however_the_blocks_fall() {
        let x: Vec<[f64; 2]> = sung_up().iter().map(|v| [*v; 2]).collect();
        let p = values(&[(h::voice(2, h::BY), 1.0), (h::voice(0, h::FORMANT), 1.0)]);
        let one = play(&Song { scale: c_major(), ..SONG }, &x, |_| p.clone()).0;
        for block in [1, 37, 48] {
            let other = play(&Song { scale: c_major(), block, ..SONG }, &x, |_| p.clone()).0;
            let worst = one.iter().zip(&other).fold(0.0f64, |m, (a, b)| m.max((a[0] - b[0]).abs()).max((a[1] - b[1]).abs()));
            assert!(worst < 1e-5, "in blocks of {block}: {worst} off");
        }
    }

    /// In a scale of its own and at other rates, voices are where they are at 48 kHz.
    #[test]
    fn it_sings_alike_at_any_rate() {
        for rate in [44100.0, 96000.0] {
            let x: Vec<f64> = (0..rate as usize).map(|i| (1..=20).map(|k| (TAU * hz(62.0) * k as f64 * i as f64 / rate).sin() / k as f64).sum::<f64>() * 0.2).collect();
            let p = values(&only(0, &[(h::STEPS, 2.0)]).into_iter().chain([(h::SCALE, 2.0), (h::ROOT, 2.0)]).collect::<Vec<_>>());
            let song = Song { rate, ..SONG };
            let late = latency(h::LINE, rate);
            let padded: Vec<[f64; 2]> = x.iter().map(|v| [*v; 2]).collect();
            let (y, probes) = play(&song, &padded, |_| p.clone());
            let last = probes[probes.len() - 10];
            assert!((last.pitch[0] - 62.0).abs() < 0.02 && (last.voices[0] - 66.0).abs() < 0.02, "at {rate}: a third over D in D major at {:?}", last.voices);
            // As loud as what it is made of.
            let louder = level(y[late + rate as usize / 4..].iter().map(|v| v[0])) - level(x[rate as usize / 4..].iter().copied());
            assert!(louder.abs() < 1.5, "at {rate}: {louder:.1} dB louder");
        }
    }

    /// Voices panned apart are on their own sides, as loud together as in the middle, and the Spread
    /// brings them in.
    #[test]
    fn voices_have_their_places() {
        let x = vowel(&sung(0.8, |_| 220.0, 1.0).0);
        let at = |pan: f32, spread: f32| {
            let y = sides(&SONG, &x, &values(&only(0, &[(h::PAN, pan)]).into_iter().chain([(h::SPREAD, spread)]).collect::<Vec<_>>()));
            [0, 1].map(|side| level(y[12000..36000].iter().map(|v| v[side])))
        };
        let (middle, left) = (at(0.0, 100.0), at(-100.0, 100.0));
        assert!((middle[0] - middle[1]).abs() < 0.01 && left[1] < -100.0 && (left[0] - middle[0] - 3.01).abs() < 0.05, "{middle:?}, {left:?}");
        assert_eq!(at(-100.0, 0.0), middle);
    }

    /// A triad moves whole: each of its notes goes up a fifth and down an octave as one alone would.
    #[test]
    fn chords_move_as_they_are() {
        let notes = [48.0, 51.0, 55.0];
        let x: Vec<f64> = (0..144000).map(|i| notes.iter().map(|note| (TAU * hz(*note) * i as f64 / RATE).sin()).sum::<f64>() * 0.15).collect();
        let tone = |y: &[f64], hz: f64| {
            let y = &y[48000..112000];
            let (re, im) = y.iter().enumerate().fold((0.0, 0.0), |(re, im), (i, v)| {
                let (s, c) = (TAU * hz * i as f64 / RATE).sin_cos();
                let w = 1.0 - (TAU * i as f64 / y.len() as f64).cos();
                (re + v * w * c, im + v * w * s)
            });
            20.0 * (re.hypot(im) * 2.0 / y.len() as f64 / 0.15).max(1e-9).log10()
        };
        for semitones in [7.0, -12.0] {
            let p = values(&only(0, &[(h::BY, h::BY_SEMITONES as f32), (h::SEMITONES, semitones), (h::FORMANT, semitones)]).into_iter().chain([(h::MODE, h::CHORDS as f32)]).collect::<Vec<_>>());
            let y = run(&x, &p);
            for note in notes {
                let (to, was) = (tone(&y, hz(note + semitones as f64)), tone(&y, hz(note)));
                assert!(to.abs() < 2.0, "{note} moved {semitones:+}: {to:.1} dB");
                if !notes.iter().any(|n| (n + semitones as f64 - note).abs() < 0.5) {
                    assert!(was < -40.0, "{note} moved {semitones:+} is still there: {was:.1} dB");
                }
            }
        }
    }

    /// Voices coming and going, other intervals, places, delays and modes click no louder than the
    /// line itself is up there.
    #[test]
    fn nothing_that_is_turned_clicks() {
        let x: Vec<[f64; 2]> = (0..96000).map(|i| [(TAU * 220.0 * i as f64 / RATE).sin() * 0.5; 2]).collect();
        let turned = |edits: Vec<(usize, f32)>| values(&only(0, &[(h::STEPS, 2.0)]).into_iter().chain([(h::DRY, 0.0)]).chain(edits).collect::<Vec<_>>());
        let one = |field| h::voice(0, field);
        let mut loud = false;
        for (what, edits) in [("a voice", vec![(h::voice(1, h::BY), 1.0)]), ("its interval", vec![(one(h::STEPS), 4.0)]), ("its place", vec![(one(h::PAN), -100.0)]), ("its delay", vec![(one(h::DELAY), 30.0)]), ("its formants", vec![(one(h::FORMANT), 3.0)]), ("its level", vec![(one(h::LEVEL), -30.0)]), ("the mode", vec![(h::MODE, 1.0)]), ("all of them", vec![(h::VOICES, -60.0)])] {
            // Turned every quarter of a second and back.
            let y = play(&Song { scale: c_major(), ..SONG }, &x, |t| turned(if (t * 4.0) as usize % 2 == 1 { edits.clone() } else { Vec::new() })).0;
            let mut high = [Biquad::default(); 3];
            high.iter_mut().for_each(|b| b.highpass(6000.0, RATE));
            let (at, worst) = y.iter().map(|v| high.iter_mut().fold(v[0], |v, b| b.run(v, 0))).enumerate().skip(9000).fold((0, 0.0f64), |m, (i, v)| if v.abs() > m.1 { (i, v.abs()) } else { m });
            println!("{what}: {:.1} dB over 6 kHz at {:.4} s", 20.0 * worst.log10(), at as f64 / RATE);
            loud |= worst > 0.003;
        }
        assert!(!loud);
    }

    /// Every preset's voices are heard with the line, and none of them clips one as loud as people
    /// are recorded.
    #[test]
    fn the_presets_are_heard_and_stay_under_full_scale() {
        let x = sung_up();
        let loudest = x.iter().fold(0.0f64, |m, v| m.max(v.abs()));
        let x: Vec<f64> = x.iter().map(|v| v * 0.35 / loudest).collect();
        let presets = crate::presets::built_in("Harmonizer");
        assert!(presets.len() >= 10, "{}", presets.len());
        for preset in presets {
            let mut device = device(&[]);
            preset.apply(&mut device);
            let p: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
            let y = sides(&Song { scale: c_major(), ..SONG }, &x, &p);
            let most = y.iter().flatten().fold(0.0f64, |m, v| m.max(v.abs()));
            let over = level(y.iter().flatten().copied()) - level(x.iter().copied());
            println!("{}: {over:.1} dB over the line, {:.1} dB at most", preset.name, 20.0 * most.log10());
            assert!(most < 1.0 && (0.5..5.5).contains(&over), "{}: {over:.1} dB over the line, {:.1} dB at most", preset.name, 20.0 * most.log10());
        }
    }

    /// Silence stays silent, and noise and a square at full scale stay finite and within reach.
    #[test]
    fn extremes_stay_finite() {
        let mut s = 3;
        let loud: Vec<f64> = (0..48000).map(|_| white(&mut s)).collect();
        let square: Vec<f64> = (0..48000).map(|i| if (i / 100) % 2 == 0 { 1.0 } else { -1.0 }).collect();
        let wild: Vec<(usize, f32)> = (0..h::COUNT).flat_map(|k| [(h::BY, 2.0), (h::SEMITONES, [24.0, -24.0, 19.0, -7.0][k]), (h::FORMANT, [12.0, -12.0, 0.0, 5.0][k]), (h::TIMING, 60.0), (h::DELAY, 500.0), (h::DRIFT, 50.0), (h::DETUNE, 50.0)].map(|(field, v)| (h::voice(k, field), v))).collect();
        for mode in [h::LINE, h::CHORDS] {
            let p = values(&wild.iter().copied().chain([(h::MODE, mode as f32)]).collect::<Vec<_>>());
            for x in [&loud, &square] {
                assert!(run(x, &p).iter().all(|v| v.is_finite() && v.abs() < 12.0), "{}", h::MODES[mode]);
            }
            assert!(run(&vec![0.0; 24000], &p).iter().all(|v| *v == 0.0));
        }
    }
}
