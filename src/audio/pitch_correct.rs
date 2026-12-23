//! Pitch Correct: pulls a sung (or any one-voiced) line to the notes of a scale.
//!
//! It finds the pitch, and moves it, as `psola` does: by YIN, and by laying a voice's pulses down again
//! closer or further apart, its formants where they were. Where there is no pitch, and where it moves
//! nothing, the sound passes as it is.
//!
//! What pitch it makes of it follows Dynamic Pitch Warping (Perrotin and d'Alessandro, ACM TOCHI
//! 23(3), 2016): the pitch is warped toward the nearest note of the scale by a curve through that
//! note and the scale's notes either side of it (its eq. 1), bent so that the pitch sung comes out
//! on the note (eq. 2, here for notes unevenly apart). The correction starts only once the pitch
//! has stayed within the Tolerance (the paper's detection interval) for long enough (its critical
//! time): a third of the Humanize time as it is sung, or all of it on average, for one with a
//! vibrato. It bends in over the Speed (its transition time). Reaching the next note of the scale
//! lets the correction go, where the curve meets the line again so nothing jumps; coming to rest
//! nearer another note than the one it was on, the pitch is pulled to that one. The paper warps
//! the pitch itself; here the curve moves the pitch as it is on average over the Humanize time,
//! and the pitch with it, so a vibrato or a scoop, faster than that, is kept as it was sung around
//! a centre that is put on the note.

use std::collections::VecDeque;

use super::dsp::{Block, Context, Effect, Glides, param};
use super::psola::{Found, Grains, Voice};
use super::shift::Shift;
use crate::model::pitch_correct as pc;

pub use super::psola::latency;

/// What the correction is asked for.
#[derive(Clone, Copy)]
struct Settings {
    /// The notes it pulls to, a bit for each of the twelve.
    mask: u16,
    /// How long a correction takes to bend in, and how long a pitch must hold before it starts,
    /// in seconds.
    speed: f64,
    humanize: f64,
    /// The width of the bands a pitch must hold within, in semitones.
    tolerance: f64,
    amount: f64,
}

impl Settings {
    fn has(&self, note: f64) -> bool {
        self.mask & 1 << (note.round() as i64).rem_euclid(12) != 0
    }

    /// The note of the scale nearest `x`.
    fn nearest(&self, x: f64) -> f64 {
        let base = x.round();
        (0..=12).flat_map(|d| [base - d as f64, base + d as f64]).filter(|p| self.has(*p)).min_by(|a, b| (a - x).abs().total_cmp(&(b - x).abs())).unwrap_or(base)
    }

    /// The scale's notes below and above `note`.
    fn around(&self, note: f64) -> (f64, f64) {
        let below = (1..=12).map(|d| note - d as f64).find(|p| self.has(*p)).unwrap_or(note - 12.0);
        let above = (1..=12).map(|d| note + d as f64).find(|p| self.has(*p)).unwrap_or(note + 12.0);
        (below, above)
    }
}

/// The warping curve on 0–1 (the scale's note below to the one above): bent by `c`, straight at 0.
/// It is the paper's eq. 1, `y = log((e^{2γδ} − 1)(x/δ + 1)/2 + 1)/γ − δ`, put on 0–1 with c = 2γδ.
fn warp(u: f64, c: f64) -> f64 {
    if c.abs() < 1e-9 { u } else { (c.exp_m1() * u).ln_1p() / c }
}

/// The bend that takes `u` to `v` (the paper's eq. 2, for any two notes either side): the curve
/// rises with `c` from 0 toward 1 wherever it is, so it is found by halving.
fn bend(u: f64, v: f64) -> f64 {
    let (mut lo, mut hi) = (-60.0, 60.0);
    for _ in 0..80 {
        let mid = 0.5 * (lo + hi);
        if warp(u, mid) < v { lo = mid } else { hi = mid }
    }
    0.5 * (lo + hi)
}

/// How much nearer another note must be than the one it is on, in semitones, for a pitch held there
/// to be pulled to it: one right between two doesn't flicker.
const HOLD_ON: f64 = 0.1;
/// How long a pitch may be lost and still be the same note, in seconds.
const GAP: f64 = 0.03;
/// The share of the Humanize time a pitch must stay within the Tolerance as it is sung, not on
/// average, to be taken as held: longer than a vibrato stays about where it turns.
const REST: f64 = 1.0 / 3.0;

/// How many pitches found a note's average is taken over at most (two seconds of them).
const HEARD: usize = 512;

/// Dynamic Pitch Warping: what pitch to give each pitch found, as the paper's algorithms 1 to 3
/// do, for the pitch as it is on average over the Humanize time.
#[derive(Default)]
struct Dpw {
    /// The pitches found since the note started, newest last (at most `HEARD`).
    heard: VecDeque<f64>,
    /// The note it pulls to and the scale's notes either side of it.
    target: f64,
    below: f64,
    above: f64,
    /// The curve's bend now; while it bends, from what toward what and for how long so far.
    bend: f64,
    from: f64,
    goal: f64,
    elapsed: f64,
    bending: bool,
    /// Where the average was when it last moved more than the Tolerance, how long it has stayed
    /// within it since, and whether that was the Humanize time, so it is held to the note.
    anchor: f64,
    held: f64,
    holding: bool,
    /// The same of the pitch as it is sung, and how long ago it came to rest: what the average is
    /// taken over until that is the Humanize time.
    spot: f64,
    rested: f64,
    since: f64,
    /// How far the average was moved last.
    moved: f64,
    /// How long there has been no pitch.
    gone: f64,
}

impl Dpw {
    fn aim(&mut self, x: f64, s: &Settings) {
        self.target = s.nearest(x);
        (self.below, self.above) = s.around(self.target);
    }

    /// Whether `x` is clearly nearer another note of the scale than the one it pulls to.
    fn nearer(&self, x: f64, s: &Settings) -> bool {
        (s.nearest(x) - x).abs() + HOLD_ON < (self.target - x).abs()
    }

    /// Where on the curve's span `x` is, and where the note is.
    fn place(&self, x: f64) -> (f64, f64) {
        let span = self.above - self.below;
        (((x - self.below) / span).clamp(1e-9, 1.0 - 1e-9), (self.target - self.below) / span)
    }

    /// The curve through the scale's notes either side, bent by `bend`, at `x`.
    fn curve(&self, x: f64, bend: f64) -> f64 {
        self.below + (self.above - self.below) * warp(self.place(x).0, bend)
    }

    /// The pitch as it was on average over the last `seconds`, but no longer than `since` (found
    /// `dt` apart): weighted most in the middle (a triangle, which lets the least of a vibrato
    /// through, to tell whether it holds), and weighted most now, a third as long ago e times less.
    /// The second is what is moved: what is left of a vibrato about it is never more than was sung,
    /// where about the first, which lags it by half the time, it can be half as much again.
    fn average(&self, seconds: f64, since: f64, dt: f64) -> (f64, f64) {
        let k = ((seconds.min(since) / dt).round() as usize).clamp(1, self.heard.len());
        let fade = (-3.0 * dt / seconds.max(1e-6)).exp();
        let (mut even, mut even_weight, mut now, mut now_weight, mut w) = (0.0, 0.0, 0.0, 0.0, 1.0);
        for (i, x) in self.heard.iter().rev().take(k).enumerate() {
            let middle = 1.0 - ((2.0 * i as f64 + 1.0) / k as f64 - 1.0).abs();
            even += middle * x;
            even_weight += middle;
            now += w * x;
            now_weight += w;
            w *= fade;
        }
        (even / even_weight, now / now_weight)
    }

    /// The pitch to make of `x` (a MIDI note number, between notes), found `dt` seconds after the
    /// last; none for no pitch, which lets it go.
    fn step(&mut self, x: Option<f64>, dt: f64, s: &Settings) -> f64 {
        let Some(x) = x else {
            self.gone += dt;
            if self.gone > GAP {
                self.heard.clear();
            }
            return 0.0;
        };
        self.gone = 0.0;
        let fresh = self.heard.is_empty();
        if self.heard.len() == HEARD {
            self.heard.pop_front();
        }
        self.heard.push_back(x);
        if fresh || (x - self.spot).abs() > s.tolerance {
            (self.spot, self.rested) = (x, 0.0);
        } else {
            self.rested += dt;
        }
        self.since += dt;
        // A pitch at rest is taken for the note sooner than one that moves about it, by its average
        // since then: what came before (a scoop, the note before) is no part of it.
        let rests = !self.holding && self.rested >= s.humanize * REST;
        if rests && !fresh {
            self.since = self.rested + dt;
        }
        // What is moved stays by what tells whether it holds: a pitch leaving for another note
        // would else be held back by the way it has gone until that shows it.
        let (mean, centre) = self.average(s.humanize, self.since, dt);
        let centre = centre.clamp(mean - s.tolerance, mean + s.tolerance);
        if fresh || !s.has(self.target) {
            // A note's start (or the scale changed under it): aimed at the note nearest, not yet
            // corrected.
            *self = Self { heard: std::mem::take(&mut self.heard), anchor: mean, spot: self.spot, rested: self.rested, since: f64::MAX, ..Self::default() };
            self.aim(centre, s);
        } else if rests {
            (self.anchor, self.held) = (mean, s.humanize);
        } else if centre <= self.below || centre >= self.above {
            // Reached the next note of the scale: the curve is straight there, so letting go of it
            // and aiming at the note nearest now doesn't jump.
            self.aim(centre, s);
            (self.bend, self.bending, self.anchor, self.held, self.holding, self.moved) = (0.0, false, mean, 0.0, false, 0.0);
        } else if (mean - self.anchor).abs() > s.tolerance {
            (self.anchor, self.held, self.holding) = (mean, 0.0, false);
        } else {
            self.held += dt;
        }
        if !self.holding && self.held >= s.humanize {
            // Held within the Tolerance for the Humanize time: corrected, the curve bending in
            // over the Speed from where it was (the paper's trigger). It may have come to rest
            // short of the next note of the scale, nearer it than the note it was on: then it is
            // aimed at that one, from where the last curve had put it.
            if self.nearer(centre, s) {
                self.aim(centre, s);
            }
            self.bend = bend(self.place(centre).0, self.place(centre + self.moved).0);
            self.holding = true;
            (self.from, self.elapsed, self.bending) = (self.bend, 0.0, true);
        }
        if self.holding {
            // While it holds, the curve follows it so it stays on the note.
            let (u, v) = self.place(centre);
            self.goal = bend(u, v);
        }
        if self.bending {
            self.elapsed += dt;
            let k = if s.speed <= 0.0 { 1.0 } else { (self.elapsed / s.speed).min(1.0) };
            self.bend = self.from + (self.goal - self.from) * k;
            self.bending = k < 1.0;
        } else if self.holding {
            self.bend = self.goal;
        }
        // The average is moved by the curve, and the pitch with it: what moves faster than the
        // Humanize time (a vibrato, a scoop) is kept as it was sung.
        self.moved = self.curve(centre, self.bend) - centre;
        x + self.moved * s.amount
    }
}

pub struct PitchCorrect {
    voice: Voice,
    grains: Grains,
    dpw: Dpw,
    /// A shift in semitones that replaces the correction, for tests.
    fixed: Option<f64>,
    glides: Glides,
    last: Option<super::Probe>,
}

/// How far, in semitones, the pitch is moved at `t`.
fn shift(voice: &Voice, fixed: Option<f64>, t: f64) -> f64 {
    if let Some(shift) = fixed {
        return if voice.period(t) > 0.0 { shift } else { 0.0 };
    }
    let moved = |f: &Found| (f.period > 0.0).then_some(f.out - f.pitch);
    voice.about(t).map_or(0.0, |(a, b, k)| match (moved(&a), moved(&b)) {
        (Some(a), Some(b)) => a + (b - a) * k,
        (a, b) => a.or(b).unwrap_or(0.0),
    })
}

impl PitchCorrect {
    pub fn new(rate: f64) -> Self {
        Self {
            voice: Voice::new(rate),
            grains: Grains::new(rate, 0..2, true),
            dpw: Dpw { heard: VecDeque::with_capacity(HEARD), ..Dpw::default() },
            fixed: None,
            glides: Glides::new(),
            last: None,
        }
    }

    /// One sample: takes in `x` and gives what comes out `latency` samples later.
    fn tick(&mut self, x: [f64; 2], settings: &Settings) -> [f64; 2] {
        let dpw = &mut self.dpw;
        self.voice.take(x, |pitch, dt| {
            let out = dpw.step(pitch, dt, settings);
            [out, if pitch.is_some() { dpw.target } else { 0.0 }]
        });
        let fixed = self.fixed;
        self.grains.next(&mut self.voice, |voice, t| Shift { pitch: shift(voice, fixed, t), formant: 0.0 })
    }

    /// The pitch found, what is made of it and the note it is pulled to as they are heard now (MIDI
    /// note numbers, 0 for no pitch).
    fn heard(&self) -> [f32; 3] {
        let t = self.voice.now() as f64;
        match self.voice.about(t) {
            Some((a, b, k)) => {
                let f = if k < 0.5 { a } else { b };
                if f.period <= 0.0 {
                    return [0.0; 3];
                }
                let shift = shift(&self.voice, self.fixed, t);
                let pitch = if a.period > 0.0 && b.period > 0.0 { a.pitch + (b.pitch - a.pitch) * k } else { f.pitch };
                [pitch as f32, (pitch + shift) as f32, f.target as f32]
            }
            None => [0.0; 3],
        }
    }
}

impl Effect for PitchCorrect {
    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let input = super::dsp::peak(buf, ctx.len);
        let glide = self.glides.begin(params, ctx.len);
        let choice = |i: usize| param(params, i, 0.0).round().max(0.0) as usize;
        let settings = Settings {
            mask: crate::model::scale::mask(choice(pc::SCALE), choice(pc::ROOT), ctx.scale),
            speed: param(params, pc::SPEED, 60.0) / 1000.0,
            humanize: param(params, pc::HUMANIZE, 300.0) / 1000.0,
            tolerance: param(params, pc::TOLERANCE, 15.0) / 100.0,
            amount: (param(params, pc::AMOUNT, 100.0) / 100.0).clamp(0.0, 1.0),
        };
        for i in 0..ctx.len {
            let wet = self.tick([buf.l[i] as f64, buf.r[i] as f64], &settings);
            let dry = self.voice.dry();
            let mix = (glide.at(pc::MIX, i, 100.0) / 100.0).clamp(0.0, 1.0);
            buf.l[i] = (dry[0] + (wet[0] - dry[0]) * mix) as f32;
            buf.r[i] = (dry[1] + (wet[1] - dry[1]) * mix) as f32;
        }
        self.last = Some(super::Probe { input, output: super::dsp::peak(buf, ctx.len), gain: 1.0, pitch: self.heard(), ..Default::default() });
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::audio::psola::{Yin, note};
    use rustfft::FftPlanner;
    use rustfft::num_complex::Complex;

    const RATE: f64 = 48000.0;

    /// A voice-like source at `hz` with a vibrato of `depth` cents at `rate` Hz: a band-limited
    /// pulse train, its phase kept exactly, and the pitch it has at each sample.
    pub fn source(hz: f64, seconds: f64, depth: f64, rate: f64) -> (Vec<f64>, Vec<f64>) {
        sung(seconds, |t| hz * 2f64.powf(depth / 1200.0 * (std::f64::consts::TAU * rate * t).sin()), 1.0)
    }

    /// The same at the pitch `hz` has at each moment, the lowest partial `first` times as loud.
    fn sung(seconds: f64, hz: impl Fn(f64) -> f64, first: f64) -> (Vec<f64>, Vec<f64>) {
        let n = (RATE * seconds) as usize;
        let (mut phase, mut x, mut f) = (0.0f64, Vec::with_capacity(n), Vec::with_capacity(n));
        for i in 0..n {
            let freq = hz(i as f64 / RATE);
            let harmonics = ((RATE * 0.45) / freq).floor() as usize;
            // A sawtooth's partials: every harmonic, each as loud as 1/k.
            let v: f64 = (1..=harmonics.min(60)).map(|k| (k as f64 * phase).sin() / k as f64 * if k == 1 { first } else { 1.0 }).sum();
            x.push(v * 0.3);
            f.push(freq);
            phase += std::f64::consts::TAU * freq / RATE;
        }
        (x, f)
    }

    /// The same through three formants (two-pole resonators at a vowel's F1–F3), as a voice's
    /// throat and mouth shape its pulses.
    pub fn vowel(x: &[f64]) -> Vec<f64> {
        let mut out = x.to_vec();
        for (f, bw) in [(700.0, 110.0), (1220.0, 120.0), (2600.0, 160.0)] {
            let r = (-std::f64::consts::PI * bw / RATE).exp();
            let (a1, a2) = (2.0 * r * (std::f64::consts::TAU * f / RATE).cos(), -r * r);
            let gain = 1.0 - r;
            let (mut y1, mut y2) = (0.0, 0.0);
            let input = out.clone();
            for (o, v) in out.iter_mut().zip(&input) {
                let y = gain * v + a1 * y1 + a2 * y2;
                (y2, y1) = (y1, y);
                *o = y;
            }
        }
        let peak = out.iter().fold(0f64, |m, v| m.max(v.abs()));
        out.iter().map(|v| v / peak * 0.5).collect()
    }

    fn detect(x: &[f64]) -> Vec<(f64, Option<f64>)> {
        let mut yin = Yin::new(RATE);
        let frame = yin.frame();
        let hop = 192;
        (0..)
            .map(|k| k * hop)
            .take_while(|s| s + frame <= x.len())
            .map(|s| {
                let found = yin.period(&x[s..s + frame], 0.0);
                let centre = s as f64 + (yin.window as f64 + found.unwrap_or(yin.longest as f64)) * 0.5;
                (centre, found.map(|p| RATE / p))
            })
            .collect()
    }

    fn cents(a: f64, b: f64) -> f64 {
        1200.0 * (a / b).log2()
    }

    /// YIN finds the pitch of a sawtooth and of a vowel from 80 to 1000 Hz within 5 cents, steady
    /// and through a 5.5 Hz vibrato of ±30 cents (against the pitch at the middle of what it heard).
    #[test]
    fn the_pitch_is_found_within_five_cents() {
        for hz in [80.0, 110.0, 165.0, 220.0, 330.0, 440.0, 660.0, 1000.0] {
            for depth in [0.0, 30.0] {
                let (saw, f) = source(hz, 1.0, depth, 5.5);
                for (name, x) in [("saw", saw.clone()), ("vowel", vowel(&saw))] {
                    let found = detect(&x);
                    let mut worst = 0f64;
                    for (centre, pitch) in found.iter().skip(4) {
                        let pitch = pitch.unwrap_or_else(|| panic!("{name} {hz} Hz: no pitch at {centre}"));
                        worst = worst.max(cents(pitch, f[*centre as usize]).abs());
                    }
                    assert!(worst < 5.0, "{name} at {hz} Hz, vibrato {depth} ct: off by {worst:.2} ct");
                }
            }
        }
    }

    /// Noise and silence have no pitch.
    #[test]
    fn noise_and_silence_have_no_pitch() {
        let mut state = 99u32;
        let noise: Vec<f64> = (0..48000).map(|_| super::super::dsp::white(&mut state) * 0.3).collect();
        assert!(detect(&noise).iter().all(|(_, p)| p.is_none()), "noise found a pitch");
        let silence = vec![0.0; 48000];
        assert!(detect(&silence).iter().all(|(_, p)| p.is_none()));
        let hiss: Vec<f64> = noise.iter().map(|v| v * 1e-4).collect();
        assert!(detect(&hiss).iter().all(|(_, p)| p.is_none()), "hiss found a pitch");
    }

    fn params(values: &[(usize, f32)]) -> Vec<f32> {
        let device = crate::model::Device::create("Pitch Correct", crate::model::Uid(0)).unwrap();
        let mut p: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
        for (i, v) in values {
            p[*i] = *v;
        }
        p
    }

    fn ctx(len: usize, scale: u16) -> Context {
        Context { sample_rate: RATE as f32, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len, tempo: 120.0, playing: true, frame: 0, scale, swing: Default::default(), oversample: 4, behind: 0.0 }
    }

    /// Runs `x` through a Pitch Correct with `params` (a shift instead of a correction when
    /// `fixed`), in blocks; gives what comes out with the latency taken off, and the probes.
    fn run(x: &[f64], params: &[f32], fixed: Option<f64>) -> (Vec<f64>, Vec<super::super::Probe>) {
        let mut device = PitchCorrect::new(RATE);
        device.fixed = fixed;
        let late = latency(RATE);
        let mut out = Vec::with_capacity(x.len() + late);
        let mut probes = Vec::new();
        let padded: Vec<f64> = x.iter().copied().chain(std::iter::repeat_n(0.0, late + 64)).collect();
        for chunk in padded.chunks(64) {
            let mut block = Block::default();
            for (i, v) in chunk.iter().enumerate() {
                block.l[i] = *v as f32;
                block.r[i] = *v as f32;
            }
            device.process(&ctx(chunk.len(), 0), params, &mut block);
            out.extend(block.l[..chunk.len()].iter().map(|v| *v as f64));
            probes.extend(device.probe());
        }
        (out[late..late + x.len()].to_vec(), probes)
    }

    /// The pitch found over `x` at `hz` roughly, in cents from `hz`, at each hop after the first
    /// quarter second.
    fn track(x: &[f64], hz: f64) -> Vec<f64> {
        detect(x).into_iter().filter(|(c, _)| *c > RATE * 0.25 && *c < x.len() as f64 - RATE * 0.05).filter_map(|(_, p)| p).map(|p| cents(p, hz)).collect()
    }

    /// The latency it reports is what it is: a correction of nothing (Amount 0) gives a vowel
    /// back exactly that late, and noise (no pitch) the same, to the sample.
    #[test]
    fn it_is_as_late_as_it_says() {
        let (saw, _) = source(220.0, 1.0, 0.0, 5.5);
        let x = vowel(&saw);
        let (out, _) = run(&x, &params(&[(pc::AMOUNT, 0.0)]), None);
        let err = out.iter().zip(&x).fold(0f64, |m, (a, b)| m.max((a - b).abs()));
        let worst = out.iter().zip(&x).position(|(a, b)| (a - b).abs() == err);
        assert!(err < 1e-6, "a vowel came back off by {err} at {worst:?}");
        let mut state = 7u32;
        let noise: Vec<f64> = (0..48000).map(|_| super::super::dsp::white(&mut state) * 0.3).collect();
        let (out, _) = run(&noise, &params(&[]), None);
        let err = out.iter().zip(&noise).fold(0f64, |m, (a, b)| m.max((a - b).abs()));
        assert!(err < 1e-6, "noise came back off by {err}");
        let device = crate::model::Device::create("Pitch Correct", crate::model::Uid(0)).unwrap();
        assert_eq!(device.builtin_latency(RATE as f32) as usize, latency(RATE));
        assert_eq!(latency(RATE), 1548);
    }

    /// A note sung 35 cents sharp of A comes out on A within 5 cents at full Speed and Amount (Hard
    /// Tune), and with the Natural settings once it has held; the probe says so.
    #[test]
    fn a_detuned_note_is_pulled_onto_the_scale() {
        let hz = 440.0 * 2f64.powf(35.0 / 1200.0);
        let (saw, _) = source(hz, 1.5, 0.0, 5.5);
        let x = vowel(&saw);
        let a_minor = (crate::model::scale::choices().iter().position(|s| *s == "Minor").unwrap() as f32, 9.0);
        for (name, p) in [
            ("hard", params(&[(pc::SCALE, a_minor.0), (pc::ROOT, a_minor.1), (pc::SPEED, 0.0), (pc::HUMANIZE, 0.0), (pc::TOLERANCE, 1.0)])),
            ("natural", params(&[(pc::SCALE, a_minor.0), (pc::ROOT, a_minor.1)])),
        ] {
            let (out, probes) = run(&x, &p, None);
            let after = &out[(RATE * 0.5) as usize..];
            let found = track(after, 440.0);
            let mean = found.iter().sum::<f64>() / found.len() as f64;
            let worst = found.iter().fold(0f64, |m, c| m.max(c.abs()));
            assert!(worst < 5.0, "{name}: {mean:+.2} ct on average, {worst:.2} at worst");
            let last = probes[probes.len() * 2 / 3].pitch;
            assert!((last[2] - 69.0).abs() < 1e-6 && (last[1] - 69.0).abs() < 0.05 && (last[0] - 69.35).abs() < 0.05, "{name}: probe {last:?}");
        }
    }

    /// A note sung 25 cents flat with a 5.5 Hz vibrato of ±30 cents, and one that reaches past half
    /// way to the notes either side: slow settings centre it on the note and keep the vibrato (at
    /// least 80% of its depth); Hard Tune flattens the first.
    #[test]
    fn slow_correction_keeps_vibrato() {
        let depth = |c: &[f64]| {
            let mean = c.iter().sum::<f64>() / c.len() as f64;
            ((c.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / c.len() as f64).sqrt() * std::f64::consts::SQRT_2, mean)
        };
        // Once it has settled.
        let late = |x: &[f64]| x[(RATE * 1.0) as usize..].to_vec();
        let sung = |wide: f64| vowel(&source(220.0 * 2f64.powf(-25.0 / 1200.0), 3.0, wide, 5.5).0);
        for wide in [30.0, 80.0] {
            let x = sung(wide);
            let (input, _) = depth(&track(&late(&x), 220.0));
            let (out, _) = run(&x, &params(&[(pc::SPEED, 120.0), (pc::HUMANIZE, 300.0)]), None);
            let (kept, centre) = depth(&track(&late(&out), 220.0));
            assert!(kept > 0.8 * input && kept < 1.25 * input, "vibrato of {input:.1} ct came out {kept:.1}");
            assert!(centre.abs() < 5.0, "centred {centre:+.1} ct off");
        }
        let x = sung(30.0);
        let (input, _) = depth(&track(&late(&x), 220.0));
        let (out, _) = run(&x, &params(&[(pc::SPEED, 0.0), (pc::HUMANIZE, 0.0), (pc::TOLERANCE, 1.0)]), None);
        let (flat, flat_centre) = depth(&track(&late(&out), 220.0));
        assert!(flat < 0.25 * input && flat_centre.abs() < 5.0, "hard tune left {flat:.1} ct of {input:.1}, {flat_centre:+.1} off");
    }

    /// The vowel's three formants' response at `f`, in dB, with the sawtooth's fall of 6 dB an
    /// octave: what a voice's harmonics at `f` are as loud as, wherever its pitch.
    pub fn shape(f: f64) -> f64 {
        let z = Complex::from_polar(1.0, -std::f64::consts::TAU * f / RATE);
        let h: f64 = [(700.0, 110.0), (1220.0, 120.0), (2600.0, 160.0)].iter().map(|(c, bw): &(f64, f64)| {
            let r = (-std::f64::consts::PI * bw / RATE).exp();
            let (a1, a2) = (2.0 * r * (std::f64::consts::TAU * c / RATE).cos(), -r * r);
            ((1.0 - r) / (1.0 - a1 * z - a2 * z * z)).norm()
        }).product();
        20.0 * (h / f).log10()
    }

    /// How far, in dB on average, the harmonics of `x` (at `hz`) from 300 Hz to 3.5 kHz are from
    /// following `want` (each level against the mean of both, so loudness doesn't count).
    pub fn off(x: &[f64], hz: f64, want: impl Fn(f64) -> f64) -> f64 {
        let n = 16384;
        let mid = x.len() / 2 - n / 2;
        let mut s: Vec<Complex<f64>> = (0..n).map(|i| Complex::new(x[mid + i] * (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n as f64).cos()), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        let pairs: Vec<(f64, f64)> = (1..).map(|k| k as f64 * hz).skip_while(|f| *f < 300.0).take_while(|f| *f <= 3500.0).map(|f| {
            let b = (f * n as f64 / RATE).round() as usize;
            let m = (b - 3..=b + 3).map(|k| s[k].norm()).fold(0.0, f64::max);
            (20.0 * m.max(1e-12).log10(), want(f))
        }).collect();
        let mean = |i: usize| pairs.iter().map(|p| if i == 0 { p.0 } else { p.1 }).sum::<f64>() / pairs.len() as f64;
        let (ma, mb) = (mean(0), mean(1));
        pairs.iter().map(|(a, b)| ((a - ma) - (b - mb)).abs()).sum::<f64>() / pairs.len() as f64
    }

    /// Moved four semitones up or down, a vowel keeps its formants: the harmonics it comes out
    /// with follow the formants it went in with, within 2 dB on average from 300 Hz to 3.5 kHz,
    /// where a resampler's (the formants moved with the pitch) are far off.
    #[test]
    fn formants_stay_where_they_were() {
        for hz in [130.0, 220.0] {
            let (saw, _) = source(hz, 1.5, 0.0, 5.5);
            let x = vowel(&saw);
            let own = off(&x, hz, shape);
            assert!(own < 0.5, "{hz} Hz: the measure is {own:.2} dB off on the input itself");
            for shift in [-4.0, 4.0] {
                let ratio = 2f64.powf(shift / 12.0);
                let (out, _) = run(&x, &params(&[]), Some(shift));
                let moved = hz * ratio;
                let found = track(&out, moved);
                let mean = found.iter().sum::<f64>() / found.len() as f64;
                assert!(mean.abs() < 5.0, "{hz} Hz moved {shift} st: {mean:+.1} ct off");
                let kept = off(&out, moved, shape);
                let scaled = off(&out, moved, |f| shape(f / ratio));
                assert!(kept < 2.0, "{hz} Hz moved {shift} st: {kept:.2} dB off the formants");
                assert!(scaled > kept * 2.0, "{hz} Hz moved {shift} st: as near a resampler's ({scaled:.2} dB)");
            }
        }
    }

    /// A voice glides from one note to the next and stays 30 cents short of it: it is pulled to
    /// that one, a step up or down, by Hard Tune and by Natural. It was held to the note it came
    /// from, 200 cents off, for as long as it lasted.
    #[test]
    fn a_note_short_of_the_next_is_pulled_to_that_one() {
        let major = crate::model::scale::choices().iter().position(|s| *s == "Major").unwrap() as f32;
        for (from, to, off) in [(60.0, 62.0, -0.3), (62.0, 60.0, 0.3), (60.0, 64.0, -0.3)] {
            let (saw, _) = sung(1.6, |t| 440.0 * 2f64.powf((from + (to + off - from) * ((t - 0.6) / 0.07).clamp(0.0, 1.0) - 69.0) / 12.0), 1.0);
            for (name, p) in [("hard", params(&[(pc::SCALE, major), (pc::SPEED, 0.0), (pc::HUMANIZE, 0.0), (pc::TOLERANCE, 1.0)])), ("natural", params(&[(pc::SCALE, major)]))] {
                let (_, probes) = run(&vowel(&saw), &p, None);
                for t in [1.0, 1.5] {
                    let [_, out, target] = probes[((t * RATE) as usize + latency(RATE)) / 64].pitch;
                    assert!((target - to as f32).abs() < 1e-6 && (out - to as f32).abs() < 0.05, "{name}, {from} to {to}: {out} at {t} s, pulled to {target}");
                }
            }
        }
    }

    /// The first formant on the second harmonic of a voice with little of the first: it is that far
    /// louder than the note, and was taken for it, an octave up, all through.
    #[test]
    fn a_strong_second_harmonic_is_not_taken_for_the_note() {
        for hz in [330.0, 350.0, 370.0] {
            let (saw, _) = sung(0.6, |_| hz, 0.35);
            let (_, probes) = run(&vowel(&saw), &params(&[]), None);
            let found: Vec<f64> = probes.iter().map(|p| p.pitch[0] as f64).filter(|p| *p > 0.0).collect();
            let up = found.iter().filter(|p| (*p - note(hz)).abs() > 0.5).count();
            assert!(up * 50 < found.len(), "{hz} Hz: another note {up} times of {}", found.len());
        }
    }

    /// The share of the energy of `x` (at `hz`) from half of that up to 16 kHz that is away from
    /// its harmonics, in dB.
    fn between(x: &[f64], hz: f64) -> f64 {
        let n = 32768;
        let mid = x.len() / 2 - n / 2;
        let window = |i: usize| {
            let t = std::f64::consts::TAU * i as f64 / n as f64;
            0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos()
        };
        let mut s: Vec<Complex<f64>> = (0..n).map(|i| Complex::new(x[mid + i] * window(i), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        let bin = RATE / n as f64;
        let (mut on, mut off) = (0.0, 0.0);
        for (k, c) in s.iter().enumerate().take((16000.0 / bin) as usize).skip((0.5 * hz / bin) as usize) {
            let f = k as f64 * bin;
            *if ((f / hz).round() * hz - f).abs() < 6.0 * bin { &mut on } else { &mut off } += c.norm_sqr();
        }
        super::super::measure::db(off / (on + off))
    }

    /// A vowel moved by a third of a semitone is as clean as it was: next to nothing between its
    /// harmonics. Grains taken at whole samples, a little to and fro about its pulses, and read by
    /// a cubic, left −30 to −40 dB there.
    #[test]
    fn a_moved_vowel_stays_clean() {
        for hz in [75.0, 110.0, 220.0, 440.0, 800.0] {
            let (saw, _) = source(hz, 1.2, 0.0, 5.5);
            let x = vowel(&saw);
            for shift in [-0.35, 0.35] {
                let (out, _) = run(&x, &params(&[]), Some(shift));
                let off = between(&out, hz * 2f64.powf(shift / 12.0));
                assert!(off < -58.0, "{hz} Hz moved {shift} st: {off:.1} dB between its harmonics");
            }
        }
    }

    /// What follows a corrected note (a sibilant) comes out as it went in from 25 ms after it on.
    /// It came back into step a hundredth of a grain at a time, which combed the first 313 ms.
    #[test]
    fn a_sibilant_after_a_moved_note_is_as_it_was() {
        let (saw, _) = source(220.0 * 2f64.powf(0.35 / 12.0), 0.5, 0.0, 5.5);
        let mut state = 5u32;
        let x: Vec<f64> = vowel(&saw).into_iter().chain((0..24000).map(|_| super::super::dsp::white(&mut state) * 0.1)).collect();
        let (out, probes) = run(&x, &params(&[(pc::SPEED, 0.0), (pc::HUMANIZE, 0.0)]), None);
        let moved = probes[(24000 / 2 + latency(RATE)) / 64].pitch;
        assert!((moved[1] - 57.0).abs() < 0.05, "it isn't moved: {moved:?}");
        let from = 24000 + (0.025 * RATE) as usize;
        let last = (from..x.len()).rev().find(|i| (out[*i] - x[*i]).abs() > 1e-6);
        assert!(last.is_none(), "still off {:.0} ms after the note", (last.unwrap() - 24000) as f64 / RATE * 1000.0);
    }

    /// Natural settings on a note sung 22 cents sharp after a scoop from 50 cents under, a vibrato
    /// growing on it: on the note within a third of a second. It took 0.65 s, longer than most
    /// notes last, and was 14 cents off until then.
    #[test]
    fn a_note_at_rest_is_corrected_soon() {
        let cents_at = |t: f64| 22.0 - 50.0 * (1.0 - t / 0.08).max(0.0) + 30.0 * ((t - 0.25) / 0.4).clamp(0.0, 1.0) * (std::f64::consts::TAU * 5.5 * t).sin();
        let (saw, _) = sung(1.2, |t| 261.626 * 2f64.powf(cents_at(t) / 1200.0), 1.0);
        let (_, probes) = run(&vowel(&saw), &params(&[(pc::SCALE, 2.0)]), None);
        for (from, to) in [(0.33, 0.5), (0.5, 0.86), (0.7, 1.06)] {
            let within: Vec<f64> = probes[((from * RATE) as usize + latency(RATE)) / 64..((to * RATE) as usize + latency(RATE)) / 64].iter().map(|p| (p.pitch[1] as f64 - 60.0) * 100.0).collect();
            let mean = within.iter().sum::<f64>() / within.len() as f64;
            assert!(mean.abs() < 6.0, "{mean:+.1} ct off from {from} to {to} s");
        }
    }

    /// The shorter Humanize, the less is left of a vibrato, and never more than was sung: what was
    /// moved lagged it, so that it came out 1.15 times as deep at 80 ms.
    #[test]
    fn humanize_never_deepens_a_vibrato() {
        let (saw, _) = source(261.626, 2.0, 30.0, 5.5);
        let x = vowel(&saw);
        let mut least = 0.0;
        for humanize in [0.0, 40.0, 80.0, 120.0, 200.0, 300.0, 600.0] {
            let (_, probes) = run(&x, &params(&[(pc::SCALE, 2.0), (pc::SPEED, 10.0), (pc::HUMANIZE, humanize), (pc::TOLERANCE, 50.0)]), None);
            let late: Vec<[f32; 3]> = probes[(RATE as usize + latency(RATE)) / 64..(1.9 * RATE) as usize / 64].iter().map(|p| p.pitch).collect();
            let depth = |i: usize| {
                let mean = late.iter().map(|p| p[i] as f64).sum::<f64>() / late.len() as f64;
                (late.iter().map(|p| (p[i] as f64 - mean).powi(2)).sum::<f64>() / late.len() as f64).sqrt()
            };
            let kept = depth(1) / depth(0);
            assert!(kept < 1.02 && kept > least - 0.05, "Humanize {humanize} ms leaves {kept:.2} of the vibrato, {least:.2} with less");
            least = kept.max(least);
        }
        assert!(least > 0.9, "never more than {least:.2} of it");
    }

    /// Silence, full-scale noise and a full-scale square stay finite, and silence stays silent.
    #[test]
    fn extremes_stay_finite() {
        let mut state = 3u32;
        let loud: Vec<f64> = (0..48000).map(|_| super::super::dsp::white(&mut state)).collect();
        let square: Vec<f64> = (0..48000).map(|i| if (i / 100) % 2 == 0 { 1.0 } else { -1.0 }).collect();
        for x in [vec![0.0; 48000], loud, square] {
            let (out, probes) = run(&x, &params(&[(pc::SPEED, 0.0), (pc::HUMANIZE, 0.0)]), None);
            assert!(out.iter().all(|v| v.is_finite() && v.abs() < 4.0));
            assert!(probes.iter().all(|p| p.pitch.iter().all(|v| v.is_finite())));
        }
        let (out, _) = run(&vec![0.0; 48000], &params(&[]), None);
        assert!(out.iter().all(|v| *v == 0.0));
    }
}
