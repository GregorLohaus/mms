//! The Auto Filter: the shared filters (`filter`) on a sound, their cutoff moved by the shared LFO,
//! for each side its own way round, and by the envelope follower, which hears the sound or a key.
//!
//! The drive and the ladder's limit make what the output can't hold, so it all runs as many times
//! faster than the output as the settings let it, and is `LATENCY` samples late. The filters pass the
//! same there at any output rate, too, up to its top.

use super::dsp::{Block, Context, Effect, Glides, SLICE, STRETCH, db_to_gain, param, peak};
use super::filter::{Drive, Filter, FilterState};
use super::follower::Follower;
use super::lfo::{Lfo, Rate};
use super::oversample::{self, Decimator, Held, Interpolator};
use crate::model::auto_filter as a;
use crate::model::filter::KINDS;

/// How late it is, in samples: going up to the filters' rate and back down again.
pub const LATENCY: usize = 2 * oversample::DELAY;

/// How long the cutoff takes most of the way to where it is moved, in seconds: a jump, a square LFO's
/// or a turned knob's, would click, and is still a jump to the ear.
const SETTLE: f64 = 0.003;

/// How long another filter takes to fade in over the last one, in seconds.
const CROSS: f64 = 0.02;

/// One filter for both sides, each with a cutoff of its own.
#[derive(Default)]
struct Pair {
    kind: usize,
    /// Whether it has run: its settings glide on from where they are, and start where they belong.
    begun: bool,
    filters: [Filter; 2],
    states: [FilterState; 2],
}

impl Pair {
    fn new(rate: f64) -> Self {
        let mut pair = Self::default();
        pair.states.iter_mut().for_each(|state| state.room(rate));
        pair
    }

    /// From silence, as `kind`.
    fn start(&mut self, kind: usize) {
        (self.kind, self.begun) = (kind, false);
        self.states.iter_mut().for_each(FilterState::clear);
    }

    fn aim(&mut self, hz: [f64; 2], resonance: f64, rate: f64, samples: usize) {
        for (filter, hz) in self.filters.iter_mut().zip(hz) {
            filter.aim(self.kind, hz, resonance, rate, self.begun.then_some(samples));
        }
        self.begun = true;
    }

    fn run(&mut self, side: usize, x: f64) -> f64 {
        let tuned = self.filters[side].next();
        self.states[side].run(x, &tuned)
    }
}

pub struct AutoFilter {
    up: Interpolator,
    down: Decimator,
    /// What came in, for the mix.
    dry: Held,
    drives: [Drive; 2],
    /// The filter heard and the one before it, and how far the first has faded in over the other.
    pairs: [Pair; 2],
    faded: f64,
    lfo: Lfo,
    follower: Follower,
    /// Where each side's cutoff has settled to, in octaves above 1 Hz; None before the first block.
    pitch: Option<[f64; 2]>,
    /// How many samples late the sound comes to it.
    late: u32,
    glides: Glides,
    last: Option<super::Probe>,
}

impl AutoFilter {
    pub fn new(rate: f64) -> Self {
        let fastest = rate * oversample::FASTEST as f64;
        Self {
            up: Interpolator::default(),
            down: Decimator::default(),
            dry: Held::default(),
            drives: [Drive::default(); 2],
            pairs: [Pair::new(fastest), Pair::new(fastest)],
            faded: 1.0,
            lfo: Lfo::default(),
            follower: Follower::new(rate),
            pitch: None,
            late: 0,
            glides: Glides::new(),
            last: None,
        }
    }
}

impl Effect for AutoFilter {
    fn comes_late(&mut self, samples: u32) {
        self.late = samples;
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        self.process_keyed(ctx, params, buf, None);
    }

    /// Follows the key if one is sidechained, or its own input.
    fn process_keyed(&mut self, ctx: &Context, params: &[f32], buf: &mut Block, key: Option<&Block>) {
        let rate = ctx.sample_rate as f64;
        let n = ctx.len;
        let input = peak(buf, n);
        let glide = self.glides.begin(params, n);
        let f = ctx.oversample.clamp(1, oversample::FASTEST);
        self.up.set(f);
        self.down.set(f);
        let kind = (param(params, a::FILTER, 0.0).round() as usize).min(KINDS.len() - 1);
        if self.pitch.is_none() {
            self.pairs[0].start(kind);
        } else if kind != self.pairs[0].kind && self.faded >= 1.0 {
            self.pairs.swap(0, 1);
            self.pairs[0].start(kind);
            self.faded = 0.0;
        }
        let wave = a::wave(param(params, a::LFO_WAVE, 0.0));
        self.follower.set(param(params, a::ENV_ATTACK, 5.0), param(params, a::ENV_RELEASE, 150.0));
        let mut fast = [[0f64; SLICE * oversample::FASTEST]; 2];
        let [fast_l, fast_r] = &mut fast;
        let slow = [&buf.l, &buf.r].map(|side| side.map(|x| x as f64));
        self.up.run([&slow[0][..n], &slow[1][..n]], [&mut fast_l[..n * f], &mut fast_r[..n * f]]);
        let heard = key.unwrap_or(buf);
        let (mut hz, mut loud) = ([0f64; 2], 0f64);
        for start in (0..n).step_by(STRETCH) {
            let end = (start + STRETCH).min(n);
            let at = |index: usize, fallback: f64| glide.at(index, end - 1, fallback);
            for i in start..end {
                // Bent toward 1, so what is louder than it takes to open the filter whole opens it no
                // further, and lets go as soon.
                let sensitivity = db_to_gain(glide.at(a::ENV_SENSITIVITY, i, 6.0));
                loud = self.follower.hear([heard.l[i], heard.r[i]].map(|x| (x as f64 * sensitivity).tanh()));
            }
            // What is filtered now came in as long ago as it took on its way up.
            let speed = Rate::of(param(params, a::LFO_SYNC, 1.0) >= 0.5, param(params, a::LFO_DIVISION, 4.0), param(params, a::LFO_FEEL, 0.0), at(a::LFO_RATE, 0.5));
            self.lfo.place(ctx, end - 1, (self.late as usize + oversample::DELAY) as f64, speed);
            let (depth, amount) = (at(a::LFO_DEPTH, 1.5), at(a::ENV_AMOUNT, 0.0));
            let turned = [0.0, at(a::LFO_STEREO, 0.0)].map(|stereo| (at(a::LFO_PHASE, 0.0) + stereo) / 360.0);
            let to = turned.map(|offset| a::moved(at(a::CUTOFF, 700.0), self.lfo.at(wave, offset) * depth + loud * amount).log2());
            let settle = 1.0 - (-((end - start) as f64) / (SETTLE * rate)).exp();
            let from = self.pitch.unwrap_or(to);
            let pitch = [0, 1].map(|side| from[side] + (to[side] - from[side]) * settle);
            self.pitch = Some(pitch);
            hz = pitch.map(f64::exp2);
            let resonance = (at(a::RESONANCE, 35.0) / 100.0).clamp(0.0, 1.0);
            let fading = self.faded < 1.0;
            for pair in &mut self.pairs[..if fading { 2 } else { 1 }] {
                pair.aim(hz, resonance, rate * f as f64, (end - start) * f);
            }
            for i in start..end {
                let drive = (glide.at(a::DRIVE, i, 0.0) / 100.0).clamp(0.0, 1.0);
                for j in i * f..(i + 1) * f {
                    for (side, fast) in [&mut *fast_l, &mut *fast_r].into_iter().enumerate() {
                        let x = self.drives[side].run(fast[j], drive);
                        let y = self.pairs[0].run(side, x);
                        fast[j] = if fading { y * self.faded + self.pairs[1].run(side, x) * (1.0 - self.faded) } else { y };
                    }
                }
                if fading {
                    self.faded = (self.faded + 1.0 / (CROSS * rate)).min(1.0);
                }
            }
        }
        let mut wet = [[0f64; SLICE]; 2];
        let [wet_l, wet_r] = &mut wet;
        self.down.run([&fast_l[..n * f], &fast_r[..n * f]], [&mut wet_l[..n], &mut wet_r[..n]]);
        for i in 0..n {
            let dry = self.dry.pass([slow[0][i], slow[1][i]]);
            let (mix, output) = ((glide.at(a::MIX, i, 100.0) / 100.0).clamp(0.0, 1.0), db_to_gain(glide.at(a::OUTPUT, i, 0.0)));
            let [l, r] = [0, 1].map(|side| ((dry[side] + (wet[side][i] - dry[side]) * mix) * output) as f32);
            (buf.l[i], buf.r[i]) = (l, r);
        }
        self.last = Some(super::Probe { key: loud as f32, input, output: peak(buf, n), gain: 1.0, phase: self.lfo.phase(), turn: self.lfo.turn(), swept: hz.map(|hz| hz as f32), ..Default::default() });
    }

    fn rested(&mut self, _samples: u32) {
        // The LFO moved on: it starts from where the cutoff is now, not from where it was.
        self.pitch = None;
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }
}

#[cfg(test)]
mod tests {
    use super::super::dsp::Biquad;
    use super::super::filter::response;
    use super::super::measure::{db as share_db, folded};
    use super::*;
    use crate::model::filter::{COMB, LADDER};
    use crate::model::{Device, Uid};
    use std::f64::consts::TAU;

    const RATE: f64 = 48000.0;

    /// The Auto Filter as it is added, but for `edits`.
    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let device = Device::create("Auto Filter", Uid(1)).unwrap();
        let mut values: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
        edits.iter().for_each(|(index, value)| values[*index] = *value);
        values
    }

    /// Without the LFO, which is on as it is added.
    fn still(edits: &[(usize, f32)]) -> Vec<f32> {
        values(&[&[(a::LFO_DEPTH, 0.0)], edits].concat())
    }

    /// One playing at 120 bpm.
    struct Player {
        fx: AutoFilter,
        rate: f64,
        /// How long its blocks are, over and over.
        lens: Vec<usize>,
        /// Samples played, and where in the song the first was, in beats.
        at: u64,
        from: f64,
        oversample: usize,
        /// The cutoffs after each block.
        cutoffs: Vec<[f32; 2]>,
    }

    impl Player {
        fn new(rate: f64) -> Self {
            Self { fx: AutoFilter::new(rate), rate, lens: vec![SLICE], at: 0, from: 0.0, oversample: 4, cutoffs: Vec::new() }
        }

        /// So many seconds of `input` on both sides and `key` at `params`, by the time in seconds.
        fn play(&mut self, params: &[f32], seconds: f64, input: impl Fn(f64) -> f64, key: Option<&dyn Fn(f64) -> f64>) -> [Vec<f32>; 2] {
            let mut out = [Vec::new(), Vec::new()];
            let (end, bps) = (self.at + (seconds * self.rate) as u64, 2.0 / self.rate);
            for k in 0.. {
                if self.at >= end {
                    break;
                }
                let len = self.lens[k % self.lens.len()].min((end - self.at) as usize);
                let beat = self.from + self.at as f64 * bps;
                let ctx = Context { sample_rate: self.rate as f32, beat, position: beat, beats_per_sample: bps, len, tempo: 120.0, playing: true, frame: self.at, scale: 0, swing: Default::default(), oversample: self.oversample, behind: 0.0 };
                let fill = |sound: &dyn Fn(f64) -> f64| {
                    let mut b = Block::default();
                    for i in 0..len {
                        b.l[i] = sound((self.at + i as u64) as f64 / self.rate) as f32;
                        b.r[i] = b.l[i];
                    }
                    b
                };
                let mut b = fill(&input);
                self.fx.process_keyed(&ctx, params, &mut b, key.map(fill).as_ref());
                out[0].extend_from_slice(&b.l[..len]);
                out[1].extend_from_slice(&b.r[..len]);
                self.cutoffs.push(self.fx.probe().unwrap().swept);
                self.at += len as u64;
            }
            out
        }
    }

    fn play(params: &[f32], seconds: f64, input: impl Fn(f64) -> f64) -> [Vec<f32>; 2] {
        Player::new(RATE).play(params, seconds, input, None)
    }

    fn tone(hz: f64, loud: f64) -> impl Fn(f64) -> f64 {
        move |t| (TAU * hz * t).sin() * loud
    }

    /// Two saws a fifth apart and an octave below, as a held chord is.
    fn chord(t: f64) -> f64 {
        [55.0, 110.0, 164.8, 220.0].iter().map(|f| (1..40).map(|h| (TAU * f * h as f64 * t).sin() / h as f64).sum::<f64>()).sum::<f64>() * 0.1
    }

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
    }

    fn db(x: f64) -> f64 {
        20.0 * x.max(1e-12).log10()
    }

    fn octaves(from: f64, to: f32) -> f64 {
        (to as f64 / from).log2()
    }

    #[test]
    fn at_mix_0_the_sound_passes_as_it_came() {
        let params = values(&[(a::MIX, 0.0), (a::DRIVE, 80.0), (a::ENV_AMOUNT, 3.0), (a::FILTER, LADDER as f32)]);
        let [l, r] = play(&params, 0.2, chord);
        for (i, (l, r)) in l.iter().zip(&r).enumerate().skip(LATENCY) {
            let x = chord((i - LATENCY) as f64 / RATE) as f32;
            assert!(*l == x && *r == x, "sample {i}: {l} for {x}");
        }
        assert_eq!(Device::create("Auto Filter", Uid(1)).unwrap().builtin_latency(RATE as f32), LATENCY as u32);
    }

    #[test]
    fn every_filter_passes_what_is_drawn_of_it_at_any_rate() {
        for rate in [44100.0, 48000.0, 96000.0] {
            for (kind, name) in KINDS.iter().enumerate() {
                let params = still(&[(a::FILTER, kind as f32), (a::CUTOFF, 1000.0), (a::RESONANCE, 50.0)]);
                for hz in [150.0f32, 700.0, 1000.0, 3000.0, 11000.0] {
                    let [y, _] = Player::new(rate).play(&params, 0.5, tone(hz as f64, 0.01), None);
                    let (heard, drawn) = (db(rms(&y[rate as usize / 4..]) / 0.01 * 2f64.sqrt()), db(response(kind, 1000.0, 0.5, rate * 4.0, &[hz])[0].norm()));
                    assert!((heard - drawn).abs() < 0.3 || heard.max(drawn) < -70.0, "{name} at {rate}: {hz} Hz at {heard:.2} dB, drawn at {drawn:.2}");
                }
            }
        }
    }

    #[test]
    fn the_lfo_is_where_the_song_has_it_and_the_other_side_as_far_round_as_set() {
        // Half a turn between the sides, a turn a beat (120 bpm, so half a second).
        let params = values(&[(a::LFO_DEPTH, 2.0), (a::LFO_DIVISION, 5.0), (a::LFO_STEREO, 180.0)]);
        let mut whole = Player::new(RATE);
        whole.play(&params, 4.0, chord, None);
        let most = whole.cutoffs[200..].iter().map(|c| (octaves(700.0, c[0]) + octaves(700.0, c[1])).abs()).fold(0.0, f64::max);
        assert!(most < 0.01, "one side as far up as the other is down: {most:.4} octaves off");
        let (least, top) = whole.cutoffs[200..].iter().map(|c| octaves(700.0, c[0])).fold((9.0, -9.0), |(a, b): (f64, f64), v| (a.min(v), b.max(v)));
        assert!((least + 2.0).abs() < 0.02 && (top - 2.0).abs() < 0.02, "from {least:.2} to {top:.2} octaves");
        // Playback from beat 4 has it where playback from the start does.
        let mut part = Player::new(RATE);
        part.from = 4.0;
        part.play(&params, 2.0, chord, None);
        let most = whole.cutoffs[1500..].iter().zip(&part.cutoffs).skip(20).map(|(a, b)| octaves(a[0] as f64, b[0]).abs()).fold(0.0, f64::max);
        assert!(most < 0.01, "{most:.4} octaves off from another start");
        // A sound that comes a quarter of a beat late is moved a quarter of a beat late.
        let mut late = Player::new(RATE);
        late.fx.comes_late(6000);
        late.play(&params, 4.0, chord, None);
        let k = 6000 / SLICE;
        let most = late.cutoffs[k + 200..].iter().zip(&whole.cutoffs[200..]).map(|(a, b)| octaves(a[0] as f64, b[0]).abs()).fold(0.0, f64::max);
        assert!(most < 0.12, "{most:.4} octaves off when late");
    }

    #[test]
    fn the_envelope_moves_it_either_way_by_the_input_or_a_key() {
        let hit = |t: f64| if (0.2..0.6).contains(&t) { (TAU * 80.0 * t).sin() } else { 0.0 };
        let quiet = tone(80.0, 0.001);
        for amount in [3.0, -3.0] {
            let params = still(&[(a::ENV_AMOUNT, amount), (a::ENV_SENSITIVITY, 24.0), (a::ENV_ATTACK, 5.0), (a::ENV_RELEASE, 60.0)]);
            for keyed in [false, true] {
                let mut player = Player::new(RATE);
                if keyed { player.play(&params, 1.5, &quiet, Some(&hit)) } else { player.play(&params, 1.5, hit, None) };
                let at = |seconds: f64| octaves(700.0, player.cutoffs[(seconds * RATE) as usize / SLICE][0]);
                assert!(at(0.19).abs() < 0.05, "closed before: {:.2}", at(0.19));
                assert!((at(0.5) - amount as f64).abs() < 0.05, "{amount} octaves while it is loud: {:.2}", at(0.5));
                assert!(at(1.2).abs() < 0.05, "back after: {:.2}", at(1.2));
            }
            // A key that is silent leaves it be, however loud the input.
            let mut player = Player::new(RATE);
            player.play(&params, 0.6, hit, Some(&|_| 0.0));
            assert!(player.cutoffs.iter().all(|c| octaves(700.0, c[0]).abs() < 0.001));
        }
    }

    /// How high what is above 2 kHz reaches, in dB, once it has begun.
    fn above(x: &[f32]) -> f64 {
        let mut stages = [Biquad::default(); 3];
        stages.iter_mut().for_each(|b| b.highpass(2000.0, RATE));
        let y = x.iter().map(|x| stages.iter_mut().fold(*x as f64, |v, b| b.run(v, 0)));
        db(y.skip(RATE as usize / 10).fold(0.0, |m, v| m.max(v.abs())))
    }

    #[test]
    fn jumps_and_other_filters_make_no_clicks() {
        let bass = tone(100.0, 0.5);
        for kind in (0..KINDS.len()).filter(|kind| *kind != COMB) {
            for wave in [2.0, 3.0, 5.0] {
                let [y, _] = play(&values(&[(a::FILTER, kind as f32), (a::LFO_WAVE, wave), (a::CUTOFF, 400.0), (a::LFO_DIVISION, 6.0)]), 2.0, &bass);
                assert!(above(&y) < -65.0, "{} moved by a {}: {:.1} dB", KINDS[kind], a::WAVE_NAMES[wave as usize], above(&y));
            }
            // To this filter from the one before, and its cutoff turned four octaves at once.
            let mut player = Player::new(RATE);
            let mut y = Vec::new();
            for (kind, cutoff) in [((kind + KINDS.len() - 1) % KINDS.len(), 300.0), (kind, 300.0), (kind, 4800.0), (kind, 300.0)] {
                y.extend_from_slice(&player.play(&still(&[(a::FILTER, kind as f32), (a::CUTOFF, cutoff), (a::RESONANCE, 0.0)]), 0.25, &bass, None)[0]);
            }
            assert!(above(&y) < -45.0, "to {} and up and down: {:.1} dB", KINDS[kind], above(&y));
        }
    }

    #[test]
    fn it_sounds_the_same_however_blocks_fall() {
        let params = values(&[(a::DRIVE, 40.0), (a::ENV_AMOUNT, 2.0), (a::LFO_DIVISION, 6.0)]);
        let [whole, _] = play(&params, 1.0, chord);
        let mut split = Player::new(RATE);
        split.lens = vec![64, 5, 41, 18, 64, 1];
        let [split, _] = split.play(&params, 1.0, chord, None);
        let off: Vec<f32> = whole.iter().zip(&split).map(|(a, b)| a - b).collect();
        assert!(db(rms(&off) / rms(&whole)) < -50.0, "{:.1} dB apart", db(rms(&off) / rms(&whole)));
    }

    #[test]
    fn the_drive_and_the_ladder_fold_nothing_back() {
        for (what, edits) in [("driven whole", vec![(a::DRIVE, 100.0), (a::CUTOFF, 20000.0), (a::RESONANCE, 0.0)]), ("a ladder", vec![(a::FILTER, LADDER as f32), (a::CUTOFF, 6000.0), (a::RESONANCE, 70.0)])] {
            for hz in [1244.5, 4978.0] {
                let [y, _] = play(&still(&edits), 0.6, tone(hz, 0.5));
                let away = share_db(folded(&y, hz as f32, RATE as f32));
                assert!(away < -75.0, "{what}, {hz} Hz: {away:.1} dB");
            }
        }
    }

    #[test]
    fn the_presets_keep_the_level() {
        let presets = crate::presets::built_in("Auto Filter");
        assert!(presets.len() >= 4, "{}", presets.len());
        let pulse = |t: f64| chord(t) * (-(t * 4.0).fract() * 5.0).exp() * 2.0;
        for preset in presets {
            let mut device = Device::create("Auto Filter", Uid(1)).unwrap();
            assert!(preset.apply(&mut device).is_empty(), "{}", preset.name);
            let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
            for (what, sound) in [("a chord", &chord as &dyn Fn(f64) -> f64), ("plucks", &pulse)] {
                let dry = rms(&play(&values(&[(a::MIX, 0.0)]), 4.0, sound)[0]);
                let [l, r] = play(&params, 4.0, sound);
                let ratio = db((rms(&l).powi(2) + rms(&r).powi(2)).sqrt() / 2f64.sqrt() / dry);
                assert!(ratio.abs() < 4.0, "{}: {what} {ratio:.1} dB from the sound", preset.name);
            }
        }
    }

    #[test]
    fn extremes_stay_sound() {
        let noise = |t: f64| ((t * RATE * 12.9898).sin() * 43758.5453).fract() * 1.5;
        for kind in 0..KINDS.len() {
            let params = values(&[(a::FILTER, kind as f32), (a::RESONANCE, 100.0), (a::DRIVE, 100.0), (a::LFO_DEPTH, 5.0), (a::LFO_SYNC, 0.0), (a::LFO_RATE, 30.0), (a::LFO_WAVE, 5.0), (a::ENV_AMOUNT, 6.0), (a::ENV_SENSITIVITY, 36.0), (a::ENV_ATTACK, 0.1), (a::ENV_RELEASE, 5.0)]);
            for oversample in [1, 4] {
                let mut player = Player::new(RATE);
                player.oversample = oversample;
                let [l, r] = player.play(&params, 1.5, noise, None);
                let most = l.iter().chain(&r).fold(0f32, |m, v| if v.is_finite() { m.max(v.abs()) } else { f32::INFINITY });
                assert!(most < 40.0, "{} at {oversample}×: {most}", KINDS[kind]);
            }
        }
    }
}
