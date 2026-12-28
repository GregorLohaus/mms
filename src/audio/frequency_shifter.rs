//! The Frequency Shifter: every partial moved by the same number of Hz, so what was in tune with
//! itself no longer is. It is H. Bode's: the sound and the same a quarter of a cycle behind (see
//! `hilbert`), each multiplied by a carrier's own two quarters, add up to the one sideband and cancel
//! in the other. Moved by less than a Hz and mixed with the sound itself, the chains' phases notch it,
//! and the shift slides the notches up or down without end (the barber pole of F. Esqueda, V. Välimäki
//! and J. Parker, "Barberpole phasing and flanging illusions", DAFx-15). In Ring the sound is multiplied
//! by the carrier alone, which makes both sidebands of each of the carrier's partials.
//!
//! What comes out goes in again after the Delay, moved once more each time round. It is all done at
//! twice the output's rate (as the Oversampling setting lets it), so a partial moved past the highest
//! the output holds is filtered away rather than folding back; one moved past zero comes back up from
//! it, as it does in Bode's.

use std::f64::consts::{FRAC_PI_2, SQRT_2, TAU};

use super::dsp::{Block, Context, Effect, Glides, NoteOn, db_to_gain, param, peak};
use super::echo_line::{Cuts, EchoLine, HIGHEST, LOWEST, STRETCH, contain};
use super::hilbert::{Pair, Quarter};
use super::lfo::{Lfo, Rate};
use super::oversample::{self, Decimator, Held, Interpolator};
use super::synth::{band_limited_square, band_limited_triangle, level_for};
use crate::model::frequency_shifter as f;

/// How late it is, in samples: going up to the rate it runs at and back down again.
pub const LATENCY: usize = 2 * oversample::DELAY;
/// How many times the output's rate it runs at: the highest the output holds, moved as far as it goes,
/// is still under half of that.
const FASTEST: usize = 2;
/// How many sections each chain has, and what they turn a quarter apart, in Hz: the other sideband is
/// 70 dB down or more from the one to the other.
const SECTIONS: usize = 9;
const BAND: [f64; 2] = [16.0, 20000.0];
/// The longest its feedback takes to come round, in seconds.
const LONGEST: f64 = crate::model::delay::MAX_SECONDS as f64;
/// What the feedback takes besides its line, in samples: what comes out is kept for a stretch, as it
/// is made a stretch at a time.
const AROUND: usize = LATENCY + STRETCH;
/// How long another Mode or Carrier takes to come in most of the way, and a carrier to get to where it
/// is to be in its turn, in seconds.
const SWITCH: f64 = 0.005;
const CATCH_UP: f64 = 0.01;
/// How long the key's peak is held for most of, in seconds.
const KEY_RELEASE: f64 = 0.05;

/// What the sound is made into: its shift, and its ring modulation by each of `CARRIERS`.
const WAYS: usize = 1 + f::CARRIERS.len();
/// How much louder than reaching 1 each of those carriers is, for what it makes to be as loud as the
/// sound: a sine's, a triangle's and a square's level, and the key as it comes.
const TRIANGLE: f64 = 1.732_050_807_568_877_2;

/// One side's carrier: its turns, and how far from there it still is after a jump.
#[derive(Clone, Copy, Default)]
struct Carrier {
    turns: f64,
    off: f64,
}

impl Carrier {
    /// Goes to `turns`, from where it is without a jump.
    fn jump(&mut self, turns: f64) {
        let off = self.off + self.turns - turns;
        (self.turns, self.off) = (turns.rem_euclid(1.0), off - off.round());
    }
}

pub struct FrequencyShifter {
    rate: f64,
    up: Interpolator,
    key_up: Interpolator,
    down: Decimator,
    factor: usize,
    quarter: Quarter<SECTIONS>,
    pairs: [Pair<SECTIONS>; 2],
    carriers: [Carrier; 2],
    /// How far each goes in a sample.
    paces: [f64; 2],
    playing: bool,
    /// How much of each of the `WAYS` is heard; none before the first block.
    ways: Option<[f64; WAYS]>,
    /// The note the Shift follows, and the one it will once its sound is here, that many samples on.
    note: f64,
    next: Option<(usize, f64)>,
    lfo: Lfo,
    /// How many samples late what reaches it is, by the devices before it.
    late: f64,
    line: EchoLine,
    cuts: Cuts,
    /// What came out over the last stretch, not on the line yet, and the sample it is at.
    made: [[f64; 2]; STRETCH],
    at: usize,
    /// The sound held back to meet what is made of it.
    dry: Held,
    /// How far the key reaches.
    key: f64,
    glides: Glides,
    last: Option<super::Probe>,
}

impl FrequencyShifter {
    pub fn new(rate: f64) -> Self {
        // The carriers' waves, made here rather than when one is first heard.
        super::synth::tables();
        Self {
            rate,
            up: Interpolator::default(),
            key_up: Interpolator::default(),
            down: Decimator::default(),
            factor: 0,
            quarter: Quarter::new(BAND[0], BAND[1], rate),
            pairs: [Pair::default(); 2],
            carriers: [Carrier::default(); 2],
            paces: [0.0; 2],
            playing: false,
            ways: None,
            note: f::ROOT as f64,
            next: None,
            lfo: Lfo::default(),
            late: 0.0,
            line: EchoLine::new(LONGEST, rate),
            cuts: Cuts::default(),
            made: [[0.0; 2]; STRETCH],
            at: 0,
            dry: Held::default(),
            key: 0.0,
            glides: Glides::new(),
            last: None,
        }
    }
}

impl Effect for FrequencyShifter {
    fn hear(&mut self, ctx: &Context, notes: &[NoteOn]) {
        // The latest of them; it stays with that once the note is let go.
        if let Some(note) = notes.iter().filter(|n| !n.is_off()).max_by(|a, b| a.beat.total_cmp(&b.beat)) {
            let from = ctx.sample_at(note.beat) + self.late as usize + oversample::DELAY;
            if let Some((_, before)) = self.next.replace((from, note.pitch as f64)) {
                self.note = before;
            }
        }
    }

    fn comes_late(&mut self, samples: u32) {
        self.late = samples as f64;
    }

    fn rests(&self, _ctx: &Context, params: &[f32], _samples: &[Option<std::sync::Arc<crate::audio_data::AudioBuffer>>]) -> Option<super::rest::After> {
        let turn = crate::model::delay::lasts(None, param(params, f::TIME, 0.0), _ctx.tempo) + 0.05;
        Some(super::rest::After::echoes(turn, (param(params, f::FEEDBACK, 0.0) / 100.0).abs().min(0.98)))
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        self.process_keyed(ctx, params, buf, None);
    }

    fn process_keyed(&mut self, ctx: &Context, params: &[f32], buf: &mut Block, key: Option<&Block>) {
        let (n, rate) = (ctx.len, self.rate);
        let input = peak(buf, n);
        let factor = ctx.oversample.clamp(1, FASTEST);
        if factor != self.factor {
            self.factor = factor;
            self.up.set(factor);
            self.key_up.set(factor);
            self.down.set(factor);
            self.quarter = Quarter::new(BAND[0], BAND[1], rate * factor as f64);
            self.pairs = [Pair::default(); 2];
        }
        let ring = param(params, f::MODE, 0.0).round() as usize == f::RING;
        let way = if ring { 1 + (param(params, f::CARRIER, 0.0).round() as usize).min(f::CARRIERS.len() - 1) } else { 0 };
        let is = |k: usize| if k == way { 1.0 } else { 0.0 };
        let mut ways = self.ways.unwrap_or(std::array::from_fn(is));
        // What the carriers and the LFO meet is as late as going up to their rate makes it besides.
        let late = self.late + oversample::DELAY as f64;
        let wave = f::WAVES[(param(params, f::LFO_SHAPE, 0.0).round() as usize).min(f::WAVES.len() - 1)];
        let turning = |hz: f64| Rate::of(param(params, f::LFO_SYNC, 0.0) >= 0.5, param(params, f::LFO_DIVISION, 3.0), param(params, f::LFO_FEEL, 0.0), hz);
        let time = param(params, f::TIME, 20.0) / 1000.0;
        self.line.set(f::beats(params), |beats| [crate::model::delay::lasts(beats, time * 1000.0, ctx.tempo) - AROUND as f64 / rate; 2]);
        let glide = self.glides.begin(params, n);
        let settles = |seconds: f64, samples: f64| 1.0 - (-samples / (seconds * rate)).exp();
        let (switch, catch_up) = (settles(SWITCH, 1.0), 1.0 - settles(CATCH_UP, 1.0));
        let key_release = 1.0 - settles(KEY_RELEASE, STRETCH as f64);
        // Playback starts with each carrier where it would have come to from the song's start, so it is
        // the same there live and in a render.
        let starts = ctx.playing && !self.playing;
        self.playing = ctx.playing;
        let mut sides = [0.0; 2];
        for start in (0..n).step_by(STRETCH) {
            let m = (n - start).min(STRETCH);
            // The key, or without one the sound itself, on its way up.
            let mut keyed = [[0.0; STRETCH * FASTEST]; 2];
            if ways[1 + f::KEY] > 0.0 || way == 1 + f::KEY {
                let from = key.unwrap_or(buf);
                let mut slow = [[0.0; STRETCH]; 2];
                let [l, r] = &mut slow;
                for (at, (l, r)) in (start..start + m).zip(l.iter_mut().zip(r)) {
                    let gain = db_to_gain(glide.at(f::KEY_GAIN, at, 12.0));
                    (*l, *r) = (from.l[at] as f64 * gain, from.r[at] as f64 * gain);
                }
                self.key = slow.iter().flatten().fold(self.key * key_release, |most, x| most.max(x.abs()));
                let [l, r] = &mut keyed;
                self.key_up.run([&slow[0][..m], &slow[1][..m]], [&mut l[..m * factor], &mut r[..m * factor]]);
            }
            // What goes in, with what came out the Delay ago: that turned down by as much as the carrier
            // may turn it up, so it never grows from one time round to the next.
            let mut sound = [[0.0; STRETCH]; 2];
            let [l, r] = &mut sound;
            for (i, (l, r)) in l.iter_mut().zip(r).enumerate().take(m) {
                let at = start + i;
                if self.line.run() {
                    self.cuts.set(glide.at(f::LOW_CUT, at, LOWEST), glide.at(f::HIGH_CUT, at, HIGHEST), rate);
                }
                let feedback = (glide.at(f::FEEDBACK, at, 0.0) / 100.0).clamp(0.0, 0.98);
                let other = other(glide.at(f::OTHER, at, 0.0));
                let most = ways[0] * (other[0] + other[1]) + ways[1] * SQRT_2 + ways[2] * TRIANGLE + ways[3] * 1.2 + ways[4] * self.key;
                let round = if feedback > 0.0 { self.line.read([0.0; 2]).map(|x| contain(x * feedback / most.max(1.0))) } else { [0.0; 2] };
                self.line.write(self.made[(self.at + i) % STRETCH]);
                (*l, *r) = (buf.l[at] as f64 + round[0], buf.r[at] as f64 + round[1]);
            }
            let mut fast = [[0.0; STRETCH * FASTEST]; 2];
            {
                let [l, r] = &mut fast;
                self.up.run([&sound[0][..m], &sound[1][..m]], [&mut l[..m * factor], &mut r[..m * factor]]);
            }
            let mut levels = None;
            for i in 0..m {
                let at = start + i;
                for (k, has) in ways.iter_mut().enumerate() {
                    *has += (is(k) - *has) * switch;
                    if (is(k) - *has).abs() < 1e-4 {
                        *has = is(k);
                    }
                }
                if let Some((_, note)) = self.next.filter(|(from, _)| *from <= at) {
                    (self.note, self.next) = (note, None);
                }
                let track = 2f64.powf((self.note - f::ROOT as f64) / 12.0 * glide.at(f::KEY_TRACK, at, 0.0) / 100.0);
                self.lfo.place(ctx, at, late, turning(glide.at(f::LFO_RATE, at, 0.2)));
                let depth = glide.at(f::LFO_DEPTH, at, 0.0);
                let apart = glide.at(f::LFO_PHASE, at, 0.0) / 360.0;
                let waves = if depth > 0.0 { [self.lfo.at(wave, 0.0), self.lfo.at(wave, apart)] } else { [0.0; 2] };
                let (shift, spread) = (glide.at(f::SHIFT, at, 0.3) * track, glide.at(f::SPREAD, at, 0.0));
                sides = f::sides(shift, spread, depth, waves);
                if starts && at == 0 {
                    let seconds = crate::model::beats_to_seconds(ctx.beat, ctx.tempo) - late / rate;
                    let from = f::sides(shift, spread, 0.0, [0.0; 2]);
                    for (carrier, hz) in self.carriers.iter_mut().zip(from) {
                        carrier.jump(seconds * hz);
                        if self.ways.is_none() {
                            carrier.off = 0.0;
                        }
                    }
                } else if sides[0] == sides[1] && self.carriers[0].turns != self.carriers[1].turns {
                    // Moved alike, both sides come back together.
                    let to = self.carriers[0].turns;
                    self.carriers[1].jump(to);
                }
                // The waves' tables for how fast each side goes, only as full as the rate it runs at holds.
                let levels = *levels.get_or_insert_with(|| sides.map(|hz| level_for(hz.abs(), rate * factor as f64 * 0.5)));
                let other = other(glide.at(f::OTHER, at, 0.0));
                for side in 0..2 {
                    let (carrier, step) = (&mut self.carriers[side], sides[side] / (rate * factor as f64));
                    for (x, key) in fast[side][i * factor..(i + 1) * factor].iter_mut().zip(&keyed[side][i * factor..(i + 1) * factor]) {
                        let turns = carrier.turns + carrier.off;
                        carrier.turns += step;
                        let mut y = 0.0;
                        let (sin, cos) = if ways[0] + ways[1] > 0.0 { (TAU * turns).sin_cos() } else { (0.0, 0.0) };
                        if ways[0] > 0.0 {
                            let [this, behind] = self.pairs[side].run(&self.quarter, *x);
                            // The one sideband is what the two make less each other, the other their sum.
                            y += ways[0] * (this * cos * (other[0] + other[1]) - behind * sin * (other[0] - other[1]));
                        }
                        if ways[0] < 1.0 {
                            let mut by = ways[1] * SQRT_2 * cos + ways[4] * key;
                            if ways[2] > 0.0 {
                                by += ways[2] * TRIANGLE * band_limited_triangle(turns + 0.25, levels[side]);
                            }
                            if ways[3] > 0.0 {
                                by += ways[3] * band_limited_square(turns + 0.25, levels[side]);
                            }
                            y += *x * by;
                        }
                        *x = y;
                    }
                    carrier.turns = carrier.turns.rem_euclid(1.0);
                    carrier.off = if carrier.off.abs() < 1e-9 { 0.0 } else { carrier.off * catch_up };
                }
            }
            if ways[0] == 0.0 {
                self.pairs = [Pair::default(); 2];
            }
            let mut wet = [[0.0; STRETCH]; 2];
            {
                let [l, r] = &mut wet;
                self.down.run([&fast[0][..m * factor], &fast[1][..m * factor]], [&mut l[..m], &mut r[..m]]);
            }
            for (i, (l, r)) in wet[0].iter().zip(&wet[1]).enumerate().take(m) {
                let at = start + i;
                let made = [self.cuts.run(*l, 0), self.cuts.run(*r, 1)];
                self.made[(self.at + i) % STRETCH] = made;
                let dry = self.dry.pass([buf.l[at] as f64, buf.r[at] as f64]);
                // As loud together at any Mix, the two being about as unlike as two sounds.
                let (loud, left) = ((glide.at(f::MIX, at, 50.0) / 100.0).clamp(0.0, 1.0) * FRAC_PI_2).sin_cos();
                buf.l[at] = (dry[0] * left + made[0] * loud) as f32;
                buf.r[at] = (dry[1] * left + made[1] * loud) as f32;
            }
            self.at = (self.at + m) % STRETCH;
        }
        if let Some((from, _)) = &mut self.next {
            *from = from.saturating_sub(n);
        }
        self.ways = Some(ways);
        self.paces = sides.map(|hz| hz / rate);
        self.last = Some(super::Probe { input, output: peak(buf, n), gain: 1.0, phase: self.lfo.phase(), turn: self.lfo.turn(), swept: sides.map(|hz| hz as f32), ..Default::default() });
    }

    fn rested(&mut self, samples: u32) {
        for (carrier, pace) in self.carriers.iter_mut().zip(self.paces) {
            *carrier = Carrier { turns: (carrier.turns + pace * samples as f64).rem_euclid(1.0), off: 0.0 };
        }
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }
}

/// How loud the sound moved one way and the other are with the Other Sideband at `percent`: together as
/// loud as one alone.
fn other(percent: f64) -> [f64; 2] {
    let other = (percent / 100.0).clamp(0.0, 1.0);
    let whole = 1.0 / (1.0 + other * other).sqrt();
    [whole, other * whole]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::dsp::SLICE;

    /// How a test runs one: the rate, how many times it the settings let it run at, and the tempo.
    #[derive(Clone, Copy)]
    struct At {
        rate: f64,
        oversample: usize,
        beat: f64,
        len: usize,
    }

    const USUAL: At = At { rate: 48000.0, oversample: 4, beat: 0.0, len: SLICE };

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut dev = crate::model::Device::create("Frequency Shifter", crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            dev.params[*i].value = dev.params[*i].normalize(*v);
        }
        dev.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// Only what is made of the sound, none of it as it was.
    fn wet(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut e = vec![(f::MIX, 100.0)];
        e.extend_from_slice(edits);
        values(&e)
    }

    /// `seconds` of `input` through one at 120 BPM, with the settings `params` gives for each moment.
    fn moving(at: At, seconds: f64, params: impl Fn(f64) -> Vec<f32>, input: impl Fn(f64) -> [f64; 2], key: Option<&dyn Fn(f64) -> f64>, note: Option<u8>) -> [Vec<f64>; 2] {
        let mut fx = FrequencyShifter::new(at.rate);
        let mut out = [Vec::new(), Vec::new()];
        let mut frame = 0;
        let per_sample = 2.0 / at.rate;
        while (frame as f64) < seconds * at.rate {
            let time = |i: usize| (frame + i) as f64 / at.rate;
            let (mut buf, mut keyed) = (Block::default(), Block::default());
            for i in 0..at.len {
                let [l, r] = input(time(i));
                (buf.l[i], buf.r[i]) = (l as f32, r as f32);
                let k = key.map_or(0.0, |k| k(time(i))) as f32;
                (keyed.l[i], keyed.r[i]) = (k, k);
            }
            let beat = at.beat + frame as f64 * per_sample;
            let ctx = Context { sample_rate: at.rate as f32, beat, position: beat, beats_per_sample: per_sample, len: at.len, tempo: 120.0, playing: true, frame: frame as u64, scale: 0, swing: Default::default(), oversample: at.oversample, behind: 0.0 };
            if let Some(pitch) = note.filter(|_| frame == 0) {
                fx.hear(&ctx, &[NoteOn { beat, ..NoteOn::held(pitch, 1.0) }]);
            }
            fx.process_with(&ctx, &params(time(0)), &mut buf, key.map(|_| &keyed), &[]);
            out[0].extend(buf.l[..at.len].iter().map(|v| *v as f64));
            out[1].extend(buf.r[..at.len].iter().map(|v| *v as f64));
            frame += at.len;
        }
        out
    }

    fn run(at: At, seconds: f64, params: &[f32], input: impl Fn(f64) -> [f64; 2]) -> [Vec<f64>; 2] {
        moving(at, seconds, |_| params.to_vec(), input, None, None)
    }

    fn tone(hz: f64, amplitude: f64) -> impl Fn(f64) -> [f64; 2] {
        move |t| [(TAU * hz * t).sin() * amplitude; 2]
    }

    /// Noise, each sample its own by its time.
    fn noise(t: f64) -> [f64; 2] {
        let n = |k: u64| super::super::dsp::scrambled((t * 192000.0).round() as u64 * 2 + k) as f64 / u32::MAX as f64 * 2.0 - 1.0;
        [n(0) * 0.3, n(1) * 0.3]
    }

    fn db(x: f64) -> f64 {
        20.0 * x.max(1e-12).log10()
    }

    fn rms(x: &[f64]) -> f64 {
        (x.iter().map(|v| v * v).sum::<f64>() / x.len().max(1) as f64).sqrt()
    }

    /// `x`'s spectrum from its last samples (a power of two of them), a tone at full scale reading 1
    /// at its bin, through a window whose sides are 92 dB down three bins out.
    fn spectrum(x: &[f64]) -> Vec<f64> {
        use rustfft::num_complex::Complex;
        let n = 1 << (x.len() as f64 * 0.7).log2() as usize;
        let mut s: Vec<Complex<f64>> = x[x.len() - n..].iter().enumerate().map(|(i, v)| {
            let t = TAU * i as f64 / n as f64;
            Complex::new(v * (0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos()) / 0.35875 * 2.0 / n as f64, 0.0)
        }).collect();
        rustfft::FftPlanner::new().plan_fft_forward(n).process(&mut s);
        s[..n / 2].iter().map(|c| c.norm()).collect()
    }

    /// How loud a tone at `hz` is, in dB, wherever between two bins it falls: what is in the few round
    /// it together, which the window spreads one over as 2.0044 whole ones.
    fn near(spectrum: &[f64], hz: f64, rate: f64) -> f64 {
        let bin = hz / rate * 2.0 * spectrum.len() as f64;
        let (from, to) = ((bin - 3.0).max(0.0) as usize, ((bin + 4.0) as usize).min(spectrum.len()));
        db((spectrum[from..to].iter().map(|v| v * v).sum::<f64>() / 2.0044).sqrt())
    }

    /// The loudest away from all of `wanted`, in dB, and where: up to 0.4 of the rate, over which what
    /// is past the top folds back as far as `oversample` lets it.
    fn stray(spectrum: &[f64], wanted: &[f64], rate: f64) -> (f64, f64) {
        let bin = rate / 2.0 / spectrum.len() as f64;
        let (level, hz) = spectrum.iter().enumerate().map(|(k, v)| (*v, k as f64 * bin)).filter(|(_, hz)| *hz < (0.4 * rate).min(20000.0) && wanted.iter().all(|w| (hz - w.abs()).abs() > 6.0 * bin)).fold((0.0, 0.0), |m, v| if v.0 > m.0 { v } else { m });
        (db(level), hz)
    }

    /// Every partial moved by the same number of Hz, as loud as it was, and next to nothing where the
    /// other sideband would be, from 20 Hz to 17 kHz, at any rate and with the oversampling off.
    #[test]
    fn a_tone_comes_out_moved_and_nowhere_else() {
        let by = values(&[(f::SHIFT, 7.0)])[f::SHIFT] as f64;
        for (rate, oversample) in [(44100.0, 1), (44100.0, 4), (48000.0, 4), (96000.0, 4)] {
            for hz in [20.0, 35.0, 60.0, 110.0, 440.0, 1000.0, 5000.0, 12000.0, 17000.0] {
                let [l, r] = run(At { rate, oversample, ..USUAL }, 6.0, &wet(&[(f::SHIFT, 7.0)]), tone(hz, 0.5));
                assert_eq!(l[l.len() / 2..], r[r.len() / 2..]);
                let s = spectrum(&l);
                let (moved, other) = (near(&s, hz + by, rate) - db(0.5), near(&s, hz - by, rate) - db(0.5));
                assert!((-0.35..0.1).contains(&moved), "{hz} Hz at {rate} comes out {moved:.2} dB louder");
                assert!(other < -68.0, "{hz} Hz at {rate}: {other:.1} dB of the other sideband");
            }
        }
        // Down, and both ways at once.
        let level = |edits: &[(usize, f32)], hz: f64| near(&spectrum(&run(USUAL, 3.0, &wet(edits), tone(1000.0, 0.5))[0]), hz, 48000.0) - db(0.5);
        let down = values(&[(f::SHIFT, -200.0)])[f::SHIFT] as f64;
        assert!(level(&[(f::SHIFT, -200.0)], 1000.0 + down).abs() < 0.1 && level(&[(f::SHIFT, -200.0)], 1000.0 - down) < -68.0);
        for hz in [1000.0 + down, 1000.0 - down] {
            let each = level(&[(f::SHIFT, -200.0), (f::OTHER, 100.0)], hz);
            assert!((each + 3.0).abs() < 0.1, "both sidebands, each at {each:.2} dB");
        }
    }

    /// A partial moved past the highest the output holds is gone rather than folded back, and one moved
    /// past zero comes back up from it, whole.
    #[test]
    fn partials_go_past_the_top_and_come_back_from_zero() {
        let up = values(&[(f::SHIFT, 5000.0)])[f::SHIFT] as f64;
        for rate in [44100.0, 48000.0] {
            for hz in [16000.0, 19500.0, 21000.0] {
                let [l, _] = run(At { rate, ..USUAL }, 2.0, &wet(&[(f::SHIFT, 5000.0)]), tone(hz, 0.5));
                let (level, at) = stray(&spectrum(&l), &[hz + up], rate);
                assert!(level < -70.0, "{hz} Hz moved to {} at {rate} leaves {level:.1} dB at {at:.0} Hz", hz + up);
            }
        }
        let down = values(&[(f::SHIFT, -500.0)])[f::SHIFT] as f64;
        for hz in [120.0, 400.0, 620.0] {
            let [l, _] = run(USUAL, 4.0, &wet(&[(f::SHIFT, -500.0)]), tone(hz, 0.5));
            let s = spectrum(&l);
            let (level, at) = stray(&s, &[hz + down], 48000.0);
            assert!((near(&s, (hz + down).abs(), 48000.0) - db(0.5)).abs() < 0.2, "{hz} Hz comes back at {}", (hz + down).abs());
            assert!(level < -70.0, "{hz} Hz past zero leaves {level:.1} dB at {at:.0} Hz too");
        }
        // Moved to a standstill it is an offset, which is taken out.
        let [l, _] = run(USUAL, 4.0, &wet(&[(f::SHIFT, -500.0)]), tone(-down, 0.5));
        assert!(rms(&l[l.len() - 4800..]) < 0.01, "an offset of {} stays", rms(&l[l.len() - 4800..]));
    }

    /// Ring puts a tone on both sides of each of the carrier's partials, as loud as it was altogether,
    /// and what those make past the top doesn't fold back.
    #[test]
    fn a_ring_makes_sums_and_differences_and_little_else() {
        for (carrier, most) in [(0, -75.0), (1, -70.0), (2, -60.0)] {
            for (at_hz, hz) in [(440.0, 1000.0), (3100.0, 7000.0), (4990.0, 12000.0)] {
                let edits = [(f::MODE, f::RING as f32), (f::CARRIER, carrier as f32), (f::SHIFT, at_hz)];
                let by = values(&edits)[f::SHIFT] as f64;
                let [l, _] = run(USUAL, 2.0, &wet(&edits), tone(hz, 0.5));
                let s = spectrum(&l);
                let wanted: Vec<f64> = (1..200).step_by(2).filter(|k| carrier > 0 || *k == 1).flat_map(|k| [hz + k as f64 * by, hz - k as f64 * by]).collect();
                let (level, at) = stray(&s, &wanted, 48000.0);
                assert!(level < most, "a {} at {by:.0} Hz on {hz} Hz leaves {level:.1} dB at {at:.0} Hz", f::CARRIERS[carrier]);
                let whole = db(rms(&l[l.len() / 2..])) - db(0.5 / SQRT_2);
                assert!(whole.abs() < 1.0, "a {} at {by:.0} Hz on {hz} Hz comes out {whole:.1} dB louder", f::CARRIERS[carrier]);
            }
        }
    }

    /// The key as the carrier: the sound's partials moved by each of the key's, more the louder it is;
    /// without one the sound itself.
    #[test]
    fn a_key_carries_it() {
        let edits = [(f::MODE, f::RING as f32), (f::CARRIER, f::KEY as f32), (f::KEY_GAIN, 0.0)];
        let key = |t: f64| (TAU * 300.0 * t).sin();
        let [l, _] = moving(USUAL, 2.0, |_| wet(&edits), tone(1000.0, 0.5), Some(&key), None);
        let s = spectrum(&l);
        for hz in [700.0, 1300.0] {
            assert!((near(&s, hz, 48000.0) - db(0.25)).abs() < 0.2, "{hz} Hz at {:.1} dB", near(&s, hz, 48000.0));
        }
        assert!(stray(&s, &[700.0, 1300.0], 48000.0).0 < -80.0);
        let [l, _] = run(USUAL, 2.0, &wet(&edits), tone(1000.0, 0.5));
        assert!((near(&spectrum(&l), 2000.0, 48000.0) - db(0.125)).abs() < 0.2, "itself: an octave up");
    }

    /// At no Mix it is what went in, only as late as it says it is.
    #[test]
    fn dry_it_is_untouched() {
        assert_eq!(crate::model::Device::create("Frequency Shifter", crate::model::Uid(1)).unwrap().builtin_latency(48000.0), LATENCY as u32);
        let [l, r] = run(USUAL, 0.5, &values(&[(f::MIX, 0.0), (f::SHIFT, 300.0), (f::FEEDBACK, 60.0)]), noise);
        for (i, (l, r)) in l.iter().zip(&r).enumerate().skip(LATENCY) {
            let [x, y] = noise((i - LATENCY) as f64 / 48000.0).map(|v| v as f32 as f64);
            assert!(*l == x && *r == y, "sample {i}: {l} and {r} for {x} and {y}");
        }
    }

    /// As it starts, notches climb through the sound without end: a tone goes from louder than it was to
    /// next to nothing and back once a turn of the shift, a higher one a while after a lower.
    #[test]
    fn slowly_shifted_and_mixed_with_itself_it_is_a_barber_pole() {
        let params = values(&[]);
        let turn = 1.0 / params[f::SHIFT] as f64;
        let lowest = |hz: f64| {
            let [l, _] = run(USUAL, 2.0 + turn * 2.0, &params, tone(hz, 0.5));
            let levels: Vec<f64> = l[96000..].chunks(480).map(|w| db(rms(w) / (0.5 / SQRT_2))).collect();
            let first = &levels[..(turn * 100.0) as usize];
            let again = &levels[(turn * 100.0).round() as usize..];
            assert!(first.iter().zip(again).all(|(a, b)| (a - b).abs() < 1.5 || a.min(*b) < -12.0), "{hz} Hz goes the same way each turn");
            let (at, low) = first.iter().enumerate().fold((0, 0.0f64), |m, (i, v)| if *v < m.1 { (i, *v) } else { m });
            let high = first.iter().fold(f64::NEG_INFINITY, |m, v| m.max(*v));
            assert!(low < -25.0 && (2.5..3.5).contains(&high), "{hz} Hz goes from {high:.1} to {low:.1} dB");
            at as f64 / 100.0 / turn
        };
        let (a, b, c) = (lowest(800.0), lowest(900.0), lowest(1010.0));
        for (low, high) in [(a, b), (b, c)] {
            assert!((0.02..0.4).contains(&(high - low).rem_euclid(1.0)), "the notch gets from one to the other in {:.2} of a turn", (high - low).rem_euclid(1.0));
        }
    }

    /// However much is sent round and however it is moved, what comes round never grows, and once the
    /// sound stops it dies away.
    #[test]
    fn the_feedback_never_runs_away() {
        let ring = |carrier: usize, hz: f32| vec![(f::MODE, f::RING as f32), (f::CARRIER, carrier as f32), (f::SHIFT, hz)];
        let ways = [
            vec![(f::SHIFT, 0.0)],
            vec![(f::SHIFT, 1.0)],
            vec![(f::SHIFT, -120.0)],
            vec![(f::SHIFT, 5000.0), (f::LFO_DEPTH, 2000.0), (f::LFO_RATE, 20.0)],
            vec![(f::SHIFT, 50.0), (f::OTHER, 100.0)],
            ring(0, 50.0),
            ring(1, 0.0),
            ring(2, 500.0),
            ring(3, 0.0),
        ];
        for way in ways {
            for ms in [2.0, 40.0] {
                let mut edits = way.clone();
                edits.extend([(f::FEEDBACK, 100.0), (f::TIME, ms)]);
                let [l, r] = run(USUAL, 12.0, &wet(&edits), |t| if t < 6.0 { noise(t) } else { [0.0; 2] });
                let top = l.iter().chain(&r).fold(0.0f64, |m, v| m.max(v.abs()));
                let level = |from: usize| rms(&l[from * 48000..(from + 1) * 48000]);
                assert!(top < 14.0 && top.is_finite(), "{edits:?} reaches {top}");
                assert!(level(5) < level(2) * 1.5, "{edits:?} grows from {} to {}", level(2), level(5));
                assert!(level(11) < level(5) * 0.7, "{edits:?} still sounds at {} after {}", level(11), level(5));
            }
        }
    }

    /// Each time round it is moved once more, the Delay after the last: a spiral.
    #[test]
    fn echoes_spiral() {
        let edits = [(f::SHIFT, 200.0), (f::FEEDBACK, 80.0), (f::SYNC, 1.0), (f::DIVISION, 2.0)];
        // A quarter note at 120 BPM: half a second.
        let [l, _] = run(USUAL, 2.2, &wet(&edits), |t| tone(1000.0, if t < 0.1 { 0.5 } else { 0.0 })(t));
        let by = values(&edits)[f::SHIFT] as f64;
        for round in 0..4 {
            let from = (round as f64 * 0.5 * 48000.0) as usize + LATENCY;
            let echo = &l[from + 480..from + 4320];
            let loudest = |hz: f64| {
                let (a, b) = echo.iter().enumerate().fold((0.0, 0.0), |(a, b), (i, v)| (a + v * (TAU * hz * i as f64 / 48000.0).cos(), b + v * (TAU * hz * i as f64 / 48000.0).sin()));
                2.0 * a.hypot(b) / echo.len() as f64
            };
            let level = loudest(1000.0 + (round + 1) as f64 * by);
            let is = 0.5 * 0.8f64.powi(round);
            assert!((level / is - 1.0).abs() < 0.08, "round {round} is at {level:.3}, not {is:.3}");
            assert!(loudest(1000.0 + round as f64 * by) < is * 0.1, "and none of it where it was");
            let gap = &l[from + 9600..from + 21600];
            assert!(rms(gap) < 0.005, "between them {}", rms(gap));
        }
    }

    /// The Spread moves the sides apart, the LFO round its wave, and the notes the Shift in their
    /// interval from C3.
    #[test]
    fn the_sides_the_lfo_and_the_notes_move_it() {
        let pitches = |edits: &[(usize, f32)], note: Option<u8>| {
            let out = moving(USUAL, 3.0, |_| wet(edits), tone(1000.0, 0.5), None, note);
            out.map(|side| {
                let s = spectrum(&side);
                let top = (0..s.len()).max_by(|a, b| s[*a].total_cmp(&s[*b])).unwrap();
                top as f64 * 24000.0 / s.len() as f64
            })
        };
        let near = |[l, r]: [f64; 2], [a, b]: [f64; 2]| assert!((l - a).abs() < 1.5 && (r - b).abs() < 1.5, "{l:.1} and {r:.1} Hz for {a} and {b}");
        near(pitches(&[(f::SHIFT, 100.0), (f::SPREAD, 30.0)], None), [1070.0, 1130.0]);
        near(pitches(&[(f::SHIFT, 100.0), (f::KEY_TRACK, 100.0)], Some(72)), [1200.0; 2]);
        near(pitches(&[(f::SHIFT, 100.0), (f::KEY_TRACK, 100.0)], Some(48)), [1050.0; 2]);
        near(pitches(&[(f::SHIFT, 100.0)], Some(72)), [1100.0; 2]);
        // A square LFO at half a Hz, the right half way round from the left: one up while the other is
        // down.
        let edits = [(f::SHIFT, 100.0), (f::LFO_SHAPE, 2.0), (f::LFO_DEPTH, 50.0), (f::LFO_RATE, 0.5), (f::LFO_PHASE, 180.0)];
        let out = run(USUAL, 2.0, &wet(&edits), tone(1000.0, 0.5));
        let pitch = |x: &[f64]| x.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f64 / x.len() as f64 * 48000.0;
        near([pitch(&out[0][9600..38400]), pitch(&out[1][9600..38400])], [1150.0, 1050.0]);
        near([pitch(&out[0][57600..86400]), pitch(&out[1][57600..86400])], [1050.0, 1150.0]);
    }

    fn off(a: &[f64], b: &[f64]) -> f64 {
        let apart: Vec<f64> = a.iter().zip(b).map(|(a, b)| a - b).collect();
        db(rms(&apart) / rms(a))
    }

    /// The same however the blocks fall, at another rate, and played from halfway as from the start: a
    /// render is what is heard.
    #[test]
    fn it_is_the_same_however_it_is_played() {
        let sound = |t: f64| [220.0, 1330.0, 5210.0].map(|hz| tone(hz, 0.2)(t)[0]).iter().sum::<f64>();
        let music = |t: f64| [sound(t); 2];
        // How far off at another rate each may be, in dB: made for that, the chains turn these tones 9 to
        // 13° less far (13.9 dB under them, once round), and nothing else is unlike.
        for (edits, apart) in [
            (vec![(f::SHIFT, 0.4), (f::FEEDBACK, 50.0), (f::TIME, 5.0)], -11.0),
            (vec![(f::SHIFT, -310.0), (f::SPREAD, 2.0), (f::LFO_DEPTH, 40.0), (f::LFO_SYNC, 1.0), (f::MIX, 100.0)], -13.0),
            (vec![(f::MODE, f::RING as f32), (f::SHIFT, 660.0), (f::MIX, 100.0)], -50.0),
        ] {
            let params = values(&edits);
            let [whole, _] = run(USUAL, 6.0, &params, music);
            let [cut, _] = run(At { len: 37, ..USUAL }, 6.0, &params, music);
            let n = whole.len().min(cut.len());
            assert!(off(&whole[48000..n], &cut[48000..n]) < -80.0, "{edits:?} in other blocks is {:.1} dB off", off(&whole[48000..n], &cut[48000..n]));
            let [fast, _] = run(At { rate: 96000.0, ..USUAL }, 6.0, &params, music);
            // Each as late in samples, half as late in time: read half as far on.
            let slow = &whole[48000 + LATENCY..280000];
            let fast: Vec<f64> = fast[96000 + LATENCY..].iter().step_by(2).copied().collect();
            assert!(off(slow, &fast) < apart, "{edits:?} at 96 kHz is {:.1} dB off", off(slow, &fast));
            // From beat 4, two seconds in.
            let [later, _] = run(At { beat: 4.0, ..USUAL }, 4.0, &params, |t| music(t + 2.0));
            assert!(off(&whole[96000 * 2..280000], &later[96000..280000 - 96000]) < -40.0, "{edits:?} from halfway is {:.1} dB off", off(&whole[96000 * 2..280000], &later[96000..280000 - 96000]));
        }
    }

    /// Nothing clicks when a choice or a knob jumps: no step steeper than the sounds either side have.
    #[test]
    fn it_changes_without_a_click() {
        let hz = 300.0;
        let steepest = |x: &[f64]| x.windows(3).map(|w| (w[2] - 2.0 * w[1] + w[0]).abs()).fold(0.0, f64::max);
        for (before, after) in [
            (vec![(f::MODE, 0.0)], vec![(f::MODE, 1.0)]),
            (vec![(f::MODE, 1.0)], vec![(f::MODE, 1.0), (f::CARRIER, 1.0)]),
            (vec![(f::SHIFT, 20.0)], vec![(f::SHIFT, -400.0)]),
            (vec![(f::SPREAD, 5.0)], vec![(f::SPREAD, 0.0)]),
            (vec![(f::OTHER, 0.0)], vec![(f::OTHER, 100.0)]),
            (vec![(f::MIX, 0.0)], vec![(f::MIX, 100.0)]),
            (vec![(f::FEEDBACK, 0.0)], vec![(f::FEEDBACK, 90.0)]),
            (vec![(f::FEEDBACK, 60.0), (f::SYNC, 1.0)], vec![(f::FEEDBACK, 60.0), (f::SYNC, 1.0), (f::DIVISION, 3.0)]),
        ] {
            let with = |edits: &[(usize, f32)]| {
                let mut e = vec![(f::MIX, 100.0), (f::SHIFT, 50.0)];
                e.extend_from_slice(edits);
                values(&e)
            };
            let [l, _] = moving(USUAL, 1.0, |t| with(if t < 0.5 { before.as_slice() } else { after.as_slice() }), tone(hz, 0.4), None, None);
            // What the fastest of what is there could do: three partials at 1 kHz, all the way up.
            let most = 0.4 * 3.0 * (TAU * 1000.0 / 48000.0).powi(2);
            assert!(steepest(&l[12000..36000]) < most, "from {before:?} to {after:?} it bends by {:.4}, {most:.4} at most", steepest(&l[12000..36000]));
        }
    }

    /// Every preset keeps a sound about as loud as it was.
    #[test]
    fn the_presets_keep_the_level() {
        let presets = crate::presets::built_in("Frequency Shifter");
        assert!(presets.len() >= 10, "{}", presets.len());
        let input = |t: f64| [110.0, 523.0, 1567.0, 4100.0].iter().zip([0.2, 0.3, 0.15, 0.08]).map(|(hz, a)| tone(*hz, a)(t)[0]).sum::<f64>();
        for preset in presets {
            let mut device = crate::model::Device::create("Frequency Shifter", crate::model::Uid(1)).unwrap();
            assert_eq!(preset.apply(&mut device), Vec::<String>::new(), "{}", preset.name);
            assert!(!preset.description.is_empty());
            let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
            for side in run(USUAL, 6.0, &params, |t| [input(t); 2]) {
                let louder = db(rms(&side[96000..])) - db(rms(&(0..192000).map(|i| input(i as f64 / 48000.0)).collect::<Vec<_>>()));
                assert!(louder.abs() < 3.0, "{} comes out {louder:.1} dB louder", preset.name);
            }
        }
    }
}
