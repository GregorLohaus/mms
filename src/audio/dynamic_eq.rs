//! The Dynamic EQ: six of the EQ's bands, the gain of each moving with how loud its own part of the
//! sound is, or of a key.
//!
//! A band hears through a filter as wide as it works: a band-pass at a bell's frequency and Q, what is
//! below a low shelf, what is above a high one, all of it as it comes in, before any band. The highest
//! of that over half a cycle of the lowest it hears goes through a curve that asks for more of the
//! band's range the further it is past the threshold (see `asked`), and what is asked for is smoothed
//! in dB as the Compressor's gain is (see `Smooth`). The band itself is the EQ's own, designed again
//! for the gain it has got to every `STRETCH` and stepped there a sample at a time, so its curve is
//! the EQ's at every gain between, and at rest it is the band it is set to.

use super::bands::Between;
use super::dsp::{Block, Context, Effect, STRETCH, param, peak};
use super::dynamics::{HOLD, PeakHold, Smooth, Times, hold_above, reduction_db};
use super::eq::{Ease, EqBand, GLIDE, Output, SWITCH, Slot, crossed};
use crate::model::{dynamic_eq as d, eq};

/// How fast a band's gain moves as its part gets louder, as a compressor's ratio (two thirds of a dB
/// for each dB), and how wide the knee is where it starts to and where it has moved all its range, in dB.
const RATIO: f64 = 3.0;
const KNEE: f64 = 6.0;
/// The quietest a band hears, in dB.
const SILENCE: f64 = -120.0;

/// How many dB of its `range` (0 or more) a band is asked to move, `over` dB past its threshold: none
/// up to it, all of it past `range` times one and a half, and round the corners at both.
pub fn asked(over: f64, range: f64) -> f64 {
    let whole = range / (1.0 - 1.0 / RATIO);
    reduction_db(over - whole, RATIO, KNEE) - reduction_db(over, RATIO, KNEE)
}

/// One band's settings: the EQ's band it is at rest, and how its gain moves from there.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Moving {
    pub band: EqBand,
    /// How far its gain moves at most, up or down, in dB.
    pub range: f32,
    pub threshold: f32,
    /// Whether it moves where it hears less than the threshold, rather than more.
    pub below: bool,
    pub attack: f32,
    pub release: f32,
    /// Whether it hears the key, where there is one, rather than the sound itself.
    pub keyed: bool,
}

impl Moving {
    /// Each band that is on, from the parameters.
    pub fn read(params: &[f32]) -> [Option<Self>; d::BANDS] {
        std::array::from_fn(|i| {
            let p = |field: usize, fallback: f64| param(params, d::band(i, field), fallback) as f32;
            let chosen = |field: usize| p(field, 0.0).round() as usize;
            EqBand::at(params, d::band(i, 0)).map(|band| Self { band, range: p(d::RANGE, 0.0), threshold: p(d::THRESHOLD, -30.0), below: chosen(d::WHEN) == d::BELOW, attack: p(d::ATTACK, 10.0), release: p(d::RELEASE, 120.0), keyed: chosen(d::HEARS) == d::KEY })
        })
    }

    /// How far its gain is moved in the end where it hears `level` dB for long.
    pub fn moves(&self, level: f64) -> f64 {
        self.range.signum() as f64 * asked(self.past(level), self.range.abs() as f64)
    }

    /// How far `level` is past its threshold, on the side it moves on.
    fn past(&self, level: f64) -> f64 {
        let over = level - self.threshold as f64;
        if self.below { -over } else { over }
    }

    /// What it hears through.
    pub fn ear(&self) -> EqBand {
        let (kind, q) = match self.band.kind {
            eq::LOW_SHELF => (eq::HIGH_CUT, std::f32::consts::FRAC_1_SQRT_2),
            eq::HIGH_SHELF => (eq::LOW_CUT, std::f32::consts::FRAC_1_SQRT_2),
            _ => (eq::BAND_PASS, self.band.q),
        };
        EqBand { kind, q, gain: 0.0, slope: 12.0, ..self.band }
    }

    /// Half a cycle of the lowest it hears, in seconds, which is how long it holds a peak: any less
    /// and its gain would ride up and down with the wave. A high shelf hears an octave under it still.
    fn hold(&self) -> f64 {
        let (freq, half) = (self.band.freq as f64, 0.5 / self.band.q as f64);
        let lowest = match self.band.kind {
            eq::LOW_SHELF => return HOLD,
            eq::HIGH_SHELF => return hold_above(freq),
            _ => freq * ((1.0 + half * half).sqrt() - half),
        };
        (0.5 / lowest).min(HOLD)
    }
}

/// A band as it plays. What it hears is weighed up a stretch at a time, and its gain is on its way
/// to where that puts it over the next, so it is the same however the blocks fall.
struct Voice {
    set: Option<Moving>,
    filter: Slot,
    ear: Slot,
    between: [Between; 2],
    /// The loudest it has heard this stretch, and over how many stretches it is held.
    loudest: f64,
    holds: PeakHold,
    held: u64,
    level: f64,
    range: Ease,
    times: Times,
    smooth: Smooth,
    /// How far its gain is moved now, in dB.
    by: f64,
}

impl Voice {
    fn new(sample_rate: f64) -> Self {
        let rate = sample_rate / STRETCH as f64;
        Self { set: None, filter: Slot::default(), ear: Slot::default(), between: Default::default(), loudest: 0.0, holds: PeakHold::new(rate), held: 1, level: SILENCE, range: Ease::default(), times: Times::new(0.0, 0.0, false, rate), smooth: Smooth::default(), by: 0.0 }
    }

    /// Has it play `set` over a block of `len` samples and what follows, at once if it is the `first`.
    fn aim(&mut self, set: Option<Moving>, len: usize, first: bool, sr: f64) {
        self.filter.aim(set.map(|s| s.band), len, first, sr);
        self.ear.aim(set.map(|s| s.ear()), len, first, sr);
        if let Some(to) = set {
            let was = self.set;
            if was.is_none() {
                // It starts at rest, having heard nothing.
                (self.smooth, self.by, self.range) = (Smooth::default(), 0.0, Ease::at(to.range as f64));
            }
            self.range.aim(to.range as f64, len, (GLIDE * sr) as usize);
            if was.is_none_or(|w| w != to) {
                let rate = sr / STRETCH as f64;
                self.times = Times::new(to.attack as f64, to.release as f64, false, rate);
                self.held = (to.hold() * rate).ceil() as u64 + 1;
            }
        } else {
            self.by = 0.0;
        }
        self.set = set;
    }

    /// Weighs up what it heard in the last stretch and starts its gain to where that puts it.
    fn move_on(&mut self, sr: f64) {
        let loudest = self.holds.next(std::mem::take(&mut self.loudest), self.held);
        if let Some(set) = &self.set {
            self.level = (20.0 * loudest.log10()).max(SILENCE);
            let range = self.range.step(STRETCH);
            // Never further than the range, which goes through nothing on its way from up to down.
            self.by = range.signum() * self.smooth.next(asked(set.past(self.level), range.abs()), &self.times).min(range.abs());
        }
        self.filter.move_on(self.by, STRETCH, sr);
        self.ear.move_on(0.0, STRETCH, sr);
    }

    /// Takes in the next frame of the sound and of the key; gives what it hears of the one it listens to.
    fn hear(&mut self, sound: (f64, f64), key: (f64, f64), sr: f64) -> (f64, f64) {
        let (l, r) = if self.set.is_some_and(|s| s.keyed) { key } else { sound };
        let heard = self.ear.pick(l, r, sr);
        self.loudest = self.loudest.max(self.between[0].peak(heard.0)).max(self.between[1].peak(heard.1));
        heard
    }
}

/// What is let out: the whole sound, or only what one band hears; and what was let out before, while
/// that fades.
#[derive(Default)]
struct Listening {
    now: Option<usize>,
    was: Option<usize>,
    fading: usize,
}

impl Listening {
    fn aim(&mut self, to: Option<usize>, first: bool, sr: f64) {
        if to != self.now && self.fading == 0 {
            (self.was, self.now) = (self.now, to);
            self.fading = if first { 0 } else { (SWITCH * sr) as usize };
        }
    }

    fn pick(&mut self, whole: (f64, f64), heard: &[(f64, f64); d::BANDS], sr: f64) -> (f64, f64) {
        let of = |band: Option<usize>| band.map_or(whole, |b| heard[b]);
        if self.fading == 0 {
            return of(self.now);
        }
        self.fading -= 1;
        crossed(of(self.was), of(self.now), self.fading + 1, (SWITCH * sr) as usize)
    }
}

pub struct DynamicEq {
    sample_rate: f64,
    voices: [Voice; d::BANDS],
    /// Nothing before there was a block.
    output: Option<Output>,
    listening: Listening,
    /// How many samples of the stretch have been.
    into: usize,
    last: Option<super::Probe>,
}

impl DynamicEq {
    pub(super) fn new(sample_rate: f64) -> Self {
        Self { sample_rate, voices: std::array::from_fn(|_| Voice::new(sample_rate)), output: None, listening: Listening::default(), into: 0, last: None }
    }
}

impl Effect for DynamicEq {
    fn rests(&self, _ctx: &Context, params: &[f32], _samples: &[Option<std::sync::Arc<crate::audio_data::AudioBuffer>>]) -> Option<super::rest::After> {
        let slowest = (0..d::BANDS).map(|b| param(params, b * d::BAND_PARAMS + d::RELEASE, 200.0)).fold(0.0, f64::max);
        Some(super::rest::After::fed(0.5 + 14.0 * slowest / 1000.0))
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        self.process_keyed(ctx, params, buf, None);
    }

    fn process_keyed(&mut self, ctx: &Context, params: &[f32], buf: &mut Block, key: Option<&Block>) {
        let input = peak(buf, ctx.len);
        let (sr, first) = (self.sample_rate, self.output.is_none());
        for (voice, set) in self.voices.iter_mut().zip(Moving::read(params)) {
            voice.aim(set, ctx.len, first, sr);
        }
        let db = param(params, d::OUTPUT, 0.0);
        let output = self.output.get_or_insert_with(|| Output::new(db));
        output.aim(db, ctx.len, sr);
        // A band that is off hears nothing: the whole sound goes on.
        let listened = (param(params, d::LISTEN, 0.0).round() as usize).checked_sub(1).filter(|b| self.voices.get(*b).is_some_and(|v| v.set.is_some()));
        self.listening.aim(listened, first, sr);
        for i in 0..ctx.len {
            if self.into == 0 {
                for voice in &mut self.voices {
                    voice.move_on(sr);
                }
                output.move_on(STRETCH);
            }
            self.into = (self.into + 1) % STRETCH;
            let sound = (buf.l[i] as f64, buf.r[i] as f64);
            let keyed = key.map_or(sound, |k| (k.l[i] as f64, k.r[i] as f64));
            let (mut whole, mut heard) = (sound, [(0.0, 0.0); d::BANDS]);
            for (voice, heard) in self.voices.iter_mut().zip(&mut heard) {
                *heard = voice.hear(sound, keyed, sr);
                whole = voice.filter.run(whole.0, whole.1, sr);
            }
            let (l, r) = self.listening.pick(whole, &heard, sr);
            let gain = output.next();
            buf.l[i] = (l * gain) as f32;
            buf.r[i] = (r * gain) as f32;
        }
        let moving = std::array::from_fn(|b| {
            let voice = &self.voices[b];
            [voice.by as f32, voice.level as f32]
        });
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: 1.0, moving, ..Default::default() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::dsp::{SLICE, white};
    use super::super::eq::Eq;

    const RATE: f64 = 48000.0;

    fn ctx(len: usize, rate: f64) -> Context {
        Context { sample_rate: rate as f32, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len, tempo: 120.0, playing: true, frame: 0, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 }
    }

    fn values(name: &str, edits: &[(usize, f32)]) -> Vec<f32> {
        let mut device = crate::model::Device::create(name, crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            device.params[*i].value = device.params[*i].normalize(*v);
        }
        device.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// The first band alone, a bell at 1 kHz with a Q of 1 but for `edits`, then `others` of any band.
    fn one(edits: &[(usize, f32)], others: &[(usize, f32)]) -> Vec<f32> {
        let off = (1..d::BANDS).map(|b| (d::band(b, d::ON), 0.0));
        let bell = [(eq::TYPE, eq::BELL as f32), (d::FREQ, 1000.0), (d::Q, 1.0)];
        let all: Vec<(usize, f32)> = off.chain(bell).chain(edits.iter().copied()).chain(others.iter().copied()).collect();
        values("Dynamic EQ", &all)
    }

    type Pair = (Vec<f32>, Vec<f32>);

    /// `x` through a new one at `rate` in blocks as long as `lens` has them in turn, keyed by `key`;
    /// and how far each block left its bands moved and how loud they heard their part.
    fn run(rate: f64, lens: &[usize], params: impl Fn(usize) -> Vec<f32>, x: &Pair, key: Option<&Pair>) -> (Pair, Vec<[[f32; 2]; d::BANDS]>) {
        let mut fx = DynamicEq::new(rate);
        let (mut out, mut moving) = ((Vec::new(), Vec::new()), Vec::new());
        let mut at = 0;
        for len in lens.iter().cycle() {
            let len = (*len).min(x.0.len() - at);
            if len == 0 {
                break;
            }
            let block = |of: &Pair| {
                let mut b = Block::default();
                b.l[..len].copy_from_slice(&of.0[at..at + len]);
                b.r[..len].copy_from_slice(&of.1[at..at + len]);
                b
            };
            let (mut buf, key) = (block(x), key.map(block));
            fx.process_keyed(&ctx(len, rate), &params(at), &mut buf, key.as_ref());
            out.0.extend_from_slice(&buf.l[..len]);
            out.1.extend_from_slice(&buf.r[..len]);
            moving.push(fx.probe().unwrap().moving);
            at += len;
        }
        (out, moving)
    }

    fn both(x: Vec<f32>) -> Pair {
        (x.clone(), x)
    }

    /// Tones of (Hz, dBFS) added up.
    fn tones(rate: f64, seconds: f64, of: &[(f64, f64)]) -> Vec<f32> {
        (0..(rate * seconds) as usize).map(|i| of.iter().map(|(hz, db)| 10f64.powf(db / 20.0) * (std::f64::consts::TAU * hz * i as f64 / rate).sin()).sum::<f64>() as f32).collect()
    }

    fn noise(seconds: f64, db: f64) -> Vec<f32> {
        let mut state = 9u32;
        (0..(RATE * seconds) as usize).map(|_| (white(&mut state) * 10f64.powf(db / 20.0)) as f32).collect()
    }

    /// How loud the tone at `hz` is in `x`, its peak in dBFS, by least squares over what is there.
    fn level(x: &[f32], hz: f64, rate: f64) -> f64 {
        let (s, c) = x.iter().enumerate().fold((0.0, 0.0), |(s, c), (i, v)| {
            let (sin, cos) = (std::f64::consts::TAU * hz * i as f64 / rate).sin_cos();
            (s + *v as f64 * sin, c + *v as f64 * cos)
        });
        20.0 * (2.0 * s.hypot(c) / x.len() as f64).log10()
    }

    #[test]
    fn a_band_moves_as_far_as_its_part_is_over_its_threshold_and_no_further_than_its_range() {
        // Two thirds of a dB for each, the corners rounded over 6 dB, at every rate.
        for (range, past, to) in [(-12.0, -3.0, 0.0), (-12.0, 6.0, -4.0), (-12.0, 12.0, -8.0), (-12.0, 21.0, -12.0), (6.0, -3.0, 0.0), (6.0, 4.5, 3.0), (6.0, 12.0, 6.0)] {
            for (below, side) in [(0.0, 1.0), (1.0, -1.0)] {
                let set = Moving::read(&one(&[(d::RANGE, range), (d::THRESHOLD, -40.0), (d::WHEN, below)], &[]))[0].unwrap();
                let moved = set.moves(-40.0 + side * past);
                assert!((moved - to).abs() < 0.01, "{range} dB, {past} past: {moved:.2}, for {to}");
            }
        }
        for rate in [44100.0, 48000.0, 96000.0] {
            for (kind, freq, hz) in [(eq::BELL, 1000.0, 1000.0), (eq::BELL, 60.0, 60.0), (eq::BELL, 9000.0, 9000.0), (eq::LOW_SHELF, 200.0, 50.0), (eq::HIGH_SHELF, 3000.0, 12000.0)] {
                for heard in [-45.0, -24.0, -18.0, -6.0] {
                    let p = one(&[(eq::TYPE, kind as f32), (d::FREQ, freq), (d::RANGE, -12.0), (d::THRESHOLD, -30.0)], &[]);
                    let x = both(tones(rate, 1.0, &[(hz, heard)]));
                    let (out, moving) = run(rate, &[SLICE], |_| p.clone(), &x, None);
                    let set = Moving::read(&p)[0].unwrap();
                    // It stands still through every cycle, where the level heard puts it.
                    let last = &moving[moving.len() / 2..];
                    let (least, most) = last.iter().fold((f32::MAX, f32::MIN), |(l, m), v| (l.min(v[0][0]), m.max(v[0][0])));
                    assert!(most - least < 0.05, "{kind} at {hz} Hz, {heard} dB, {rate}: from {least} to {most} dB");
                    assert!((most as f64 - set.moves(heard)).abs() < 0.4, "{kind} at {hz} Hz, {heard} dB, {rate}: moved {most}, for {:.2}", set.moves(heard));
                    // And the tone comes out as the EQ's band with that gain has it.
                    let half = out.0.len() / 2;
                    let lifted = level(&out.0[half..], hz, rate) - level(&x.0[half..], hz, rate);
                    let drawn = set.band.moved(most).curve(&[hz as f32], rate as f32)[0] as f64;
                    assert!((lifted - drawn).abs() < 0.05, "{kind} at {hz} Hz, {heard} dB, {rate}: {lifted:.2} dB, drawn {drawn:.2}");
                }
            }
        }
    }

    #[test]
    fn a_curve_moves_no_further_than_its_gain() {
        // From one gain to the next a twentieth of a dB on, up and down through nothing, no frequency
        // jumps, at any rate: it is turned up or down by about that, and at the corner of a shelf as
        // sharp as this by up to two and a half times as much, as the analog one is.
        for rate in [44100.0f32, 48000.0, 96000.0] {
            let freqs: Vec<f32> = (0..200).map(|i| 20.0 * 1000f32.powf(i as f32 / 199.0)).collect();
            for kind in [eq::BELL, eq::LOW_SHELF, eq::HIGH_SHELF] {
                for (freq, q) in [(80.0, 0.7), (1000.0, 4.0), (10000.0, 0.7), (16000.0, 1.0)] {
                    let band = EqBand { kind, freq, gain: 0.0, q, slope: 12.0, place: eq::STEREO };
                    let mut last = band.moved(-12.0).curve(&freqs, rate);
                    for k in 1..=480 {
                        let now = band.moved(k as f32 * 0.05 - 12.0).curve(&freqs, rate);
                        let most = now.iter().zip(&last).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
                        assert!(most < 0.14, "{kind} at {freq} Hz, Q {q}, {rate}: {most:.2} dB at {:.2} dB", k as f32 * 0.05 - 12.0);
                        last = now;
                    }
                }
            }
        }
    }

    #[test]
    fn at_rest_a_sound_passes_to_the_bit() {
        // As it starts, on noise 60 dB down; and after a loud second, once its gains are back.
        let start = values("Dynamic EQ", &[]);
        let quiet = both(noise(1.0, -60.0));
        assert_eq!(run(RATE, &[SLICE], |_| start.clone(), &quiet, None).0, quiet);
        let mut x = noise(6.0, -60.0);
        x[..48000].iter_mut().for_each(|v| *v *= 700.0);
        let (out, moving) = run(RATE, &[SLICE], |_| start.clone(), &both(x.clone()), None);
        assert!((2..4).all(|b| moving[700][b][0] < -2.0), "loud, those up high moved: {:?}", moving[700]);
        assert_eq!(out.0[5 * 48000..], x[5 * 48000..]);
    }

    #[test]
    fn with_no_range_its_bands_are_the_eqs() {
        // Bit for bit, whatever its bands hear and wherever they work.
        let bands = [(eq::BELL, 300.0, 6.0, 2.0, 1, eq::STEREO), (eq::LOW_SHELF, 90.0, -5.0, 0.7, 3, eq::MID), (eq::HIGH_SHELF, 7000.0, 8.0, 0.7, 1, eq::SIDE), (eq::BELL, 2500.0, -9.0, 0.5, 4, eq::LEFT)];
        let settings = |first: &dyn Fn(usize) -> usize| -> Vec<(usize, f32)> {
            bands.iter().enumerate().flat_map(|(i, b)| [(first(i) + eq::ON, 1.0), (first(i) + eq::TYPE, b.0 as f32), (first(i) + eq::FREQ, b.1), (first(i) + eq::GAIN, b.2), (first(i) + eq::Q, b.3), (first(i) + eq::SLOPE, b.4 as f32), (first(i) + eq::PLACE, b.5 as f32)]).collect()
        };
        let still = (0..d::BANDS).map(|b| (d::band(b, d::RANGE), 0.0));
        let dynamic = values("Dynamic EQ", &settings(&|i| d::band(i, 0)).into_iter().chain(still).collect::<Vec<_>>());
        let plain = values("EQ", &settings(&|i| eq::band(i, 0)));
        let x = (noise(1.0, -6.0), tones(RATE, 1.0, &[(440.0, -6.0)]));
        let mut fx = Eq::new(RATE);
        let mut expected = (Vec::new(), Vec::new());
        for (l, r) in x.0.chunks(SLICE).zip(x.1.chunks(SLICE)) {
            let mut buf = Block::default();
            buf.l[..l.len()].copy_from_slice(l);
            buf.r[..r.len()].copy_from_slice(r);
            fx.process(&ctx(l.len(), RATE), &plain, &mut buf);
            expected.0.extend_from_slice(&buf.l[..l.len()]);
            expected.1.extend_from_slice(&buf.r[..r.len()]);
        }
        assert_eq!(run(RATE, &[SLICE], |_| dynamic.clone(), &x, None).0, expected);
    }

    #[test]
    fn it_sounds_the_same_however_the_blocks_fall() {
        let x = both(noise(1.0, -8.0));
        let p = values("Dynamic EQ", &(0..d::BANDS).map(|b| (d::band(b, d::ON), 1.0)).collect::<Vec<_>>());
        let whole = run(RATE, &[SLICE], |_| p.clone(), &x, None).0;
        for lens in [&[1][..], &[17, 64, 3, 40], &[15, 16]] {
            assert_eq!(run(RATE, lens, |_| p.clone(), &x, None).0, whole, "{lens:?}");
        }
    }

    #[test]
    fn it_takes_its_attack_to_move_and_its_release_to_come_back() {
        // A tone 24 dB over the threshold from half a second to a second: the gain is 1 − 1/e of the
        // way after each, and the hold and the smoothing's two stages make it no later than 4 ms more.
        for (attack, release) in [(5.0, 100.0), (50.0, 400.0)] {
            let mut x = tones(RATE, 3.0, &[(1000.0, -6.0)]);
            x.iter_mut().enumerate().filter(|(i, _)| !(24000..48000).contains(i)).for_each(|(_, v)| *v *= 0.001);
            let p = one(&[(d::RANGE, -12.0), (d::THRESHOLD, -30.0), (d::ATTACK, attack), (d::RELEASE, release)], &[]);
            // Seen every 16 samples.
            let (_, moving) = run(RATE, &[16], |_| p.clone(), &both(x), None);
            let to = -12.0 * (1.0 - (-1f32).exp());
            let down = moving.iter().position(|m| m[0][0] <= to).unwrap() as f32 / 3.0 - 500.0;
            let up = moving.iter().skip(3000).position(|m| m[0][0] >= -12.0 * (-1f32).exp()).unwrap() as f32 / 3.0;
            assert!((attack..attack + 4.0).contains(&down), "down in {down:.1} ms, for {attack}");
            assert!((release - 1.0..release * 1.1 + 4.0).contains(&up), "back in {up:.1} ms, for {release}");
        }
    }

    #[test]
    fn a_band_hears_its_own_part_and_no_other() {
        // A full-scale bass, 60 dB over the threshold, under a tone that is under it: the tone's band
        // stays where it is.
        let p = one(&[(d::FREQ, 3000.0), (d::RANGE, -12.0), (d::THRESHOLD, -40.0)], &[]);
        let heard = |of: &[(f64, f64)]| run(RATE, &[SLICE], |_| p.clone(), &both(tones(RATE, 3.0, of)), None).1.last().unwrap()[0];
        assert!(heard(&[(60.0, 0.0), (3000.0, -50.0)])[0].abs() < 1e-3);
        assert!(heard(&[(60.0, 0.0), (3000.0, -20.0)])[0] < -11.0);
        // The middle's band hears the middle, the sides' the sides.
        let tone = tones(RATE, 0.5, &[(1000.0, -6.0)]);
        let wide = (tone.clone(), tone.iter().map(|v| -v).collect());
        for (place, x, moves) in [(eq::MID, both(tone.clone()), true), (eq::MID, wide.clone(), false), (eq::SIDE, both(tone.clone()), false), (eq::SIDE, wide, true)] {
            let p = one(&[(eq::PLACE, place as f32), (d::RANGE, -12.0), (d::THRESHOLD, -30.0)], &[]);
            let (out, moving) = run(RATE, &[SLICE], |_| p.clone(), &x, None);
            assert_eq!(moving.last().unwrap()[0][0] < -11.0, moves, "{}", eq::PLACES[place]);
            assert_eq!(out == x, !moves, "{}", eq::PLACES[place]);
        }
    }

    #[test]
    fn a_band_hears_the_key_or_itself() {
        let (sound, key) = (both(tones(RATE, 0.5, &[(1000.0, -50.0)])), both(tones(RATE, 0.5, &[(1000.0, -6.0)])));
        for (hears, keyed, moves) in [(d::KEY, true, true), (d::KEY, false, false), (1, true, false)] {
            let p = one(&[(d::HEARS, hears as f32), (d::RANGE, -12.0), (d::THRESHOLD, -30.0)], &[]);
            let by = run(RATE, &[SLICE], |_| p.clone(), &sound, keyed.then_some(&key)).1.last().unwrap()[0][0];
            assert_eq!(by, if moves { -12.0 } else { 0.0 }, "{} with{} a key", d::HEARD[hears], if keyed { "" } else { "out" });
        }
    }

    /// Of `x`'s power (its middle, through a window), how much lies further than `off` Hz from `hz`, in dB.
    fn beside(x: &[f32], hz: f64, off: f64) -> f64 {
        use rustfft::num_complex::Complex;
        let n = x.len();
        let window = |i: usize| {
            let t = std::f64::consts::TAU * i as f64 / n as f64;
            0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos()
        };
        let mut bins: Vec<Complex<f64>> = x.iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * window(i), 0.0)).collect();
        rustfft::FftPlanner::new().plan_fft_forward(n).process(&mut bins);
        let power: Vec<f64> = bins[..n / 2].iter().map(|c| c.norm_sqr()).collect();
        let far = power.iter().enumerate().filter(|(k, _)| (*k as f64 * RATE / n as f64 - hz).abs() > off).map(|(_, p)| p).sum::<f64>();
        10.0 * (far / power.iter().sum::<f64>()).log10()
    }

    #[test]
    fn a_gain_moving_leaves_nothing_beside_the_sound() {
        // A tone swelling 26 dB three times a second, up through the threshold and down again: what is
        // left more than a kilohertz from it is over 110 dB under it, and with an attack of 1 ms and a
        // release of 10, which bend the swell itself, over 90.
        for (hz, attack, release, most) in [(1000.0, 10.0, 120.0, -110.0), (100.0, 10.0, 120.0, -110.0), (1000.0, 1.0, 10.0, -90.0), (100.0, 1.0, 10.0, -90.0)] {
            let x: Vec<f32> = tones(RATE, 3.0, &[(hz, -12.0)]).iter().enumerate().map(|(i, v)| v * (1.0 - 0.9 * (std::f32::consts::TAU * 3.0 * i as f32 / RATE as f32).cos())).collect();
            let p = one(&[(d::FREQ, hz as f32), (d::RANGE, -12.0), (d::THRESHOLD, -30.0), (d::ATTACK, attack), (d::RELEASE, release)], &[]);
            let (out, moving) = run(RATE, &[SLICE], |_| p.clone(), &both(x), None);
            let (least, most_moved) = moving[1000..].iter().fold((f32::MAX, f32::MIN), |(l, m), v| (l.min(v[0][0]), m.max(v[0][0])));
            assert!(most_moved - least > 3.0, "it moves: {least:.1} to {most_moved:.1} dB");
            let left = beside(&out.0[48000..], hz, 1000.0);
            assert!(left < most, "{hz} Hz, attack {attack}: {left:.1} dB");
        }
    }

    #[test]
    fn listening_lets_out_what_the_band_hears_and_switches_without_a_click() {
        let x = both(tones(RATE, 1.0, &[(100.0, -12.0), (3000.0, -12.0)]));
        let listen = |on: bool| one(&[(d::FREQ, 3000.0), (d::Q, 2.0)], &[(d::LISTEN, on as u8 as f32)]);
        let (out, _) = run(RATE, &[SLICE], |at| listen(at >= 24000), &x, None);
        let half = &out.0[30000..];
        let (heard, not) = (level(half, 3000.0, RATE), level(half, 100.0, RATE));
        assert!((heard + 12.0).abs() < 0.1 && not < -70.0, "3 kHz at {heard:.1} dB, 100 Hz at {not:.1}");
        // Off again, and a band that is off can't be listened to.
        let (out, _) = run(RATE, &[SLICE], |_| one(&[], &[(d::LISTEN, 3.0)]), &x, None);
        assert!((level(&out.0[24000..], 100.0, RATE) + 12.0).abs() < 0.1);
        // Above 8 kHz round the switch, against a jump there.
        let mut high = super::super::dsp::Biquad::default();
        high.highpass(12000.0, RATE);
        let (switched, _) = run(RATE, &[SLICE], |at| listen(at >= 24000), &both(tones(RATE, 1.0, &[(100.0, -6.0)])), None);
        let click = switched.0.iter().map(|v| high.run(*v as f64, 0).abs()).skip(1000).fold(0f64, f64::max);
        assert!(click < 1e-4, "{:.1} dBFS", 20.0 * click.log10());
    }

    #[test]
    fn its_settings_move_and_switch_without_a_click() {
        // A 1 kHz tone held down by its band, whose range, threshold, side and being on at all are
        // changed in the middle of it: what is above 8 kHz.
        let x = both(tones(RATE, 1.0, &[(1000.0, -6.0)]));
        let held = [(d::RANGE, -12.0), (d::THRESHOLD, -30.0)];
        let cases: [(&str, &[(usize, f32)]); 6] = [("range up", &[(d::RANGE, 12.0)]), ("threshold", &[(d::THRESHOLD, 0.0)]), ("below", &[(d::WHEN, 1.0)]), ("off", &[(d::ON, 0.0)]), ("a shelf", &[(eq::TYPE, eq::LOW_SHELF as f32)]), ("to the sides", &[(eq::PLACE, eq::SIDE as f32)])];
        for (name, change) in cases {
            for back in [false, true] {
                let changed: Vec<(usize, f32)> = held.iter().chain(change).copied().collect();
                let (out, _) = run(RATE, &[SLICE], |at| one(if (at >= 24000) != back { &changed } else { &held }, &[]), &x, None);
                let mut high = [super::super::dsp::Biquad::default(); 2];
                high.iter_mut().for_each(|h| h.highpass(8000.0, RATE));
                let click = out.0.iter().map(|v| high.iter_mut().fold(*v as f64, |x, h| h.run(x, 0)).abs()).enumerate().filter(|(i, _)| (20000..40000).contains(i)).fold(0f64, |m, (_, v)| m.max(v));
                // The tone itself comes through the filters 72 dB down.
                assert!(click < 6e-4, "{name}: {:.1} dBFS", 20.0 * click.log10());
            }
        }
    }

    #[test]
    fn silence_and_the_furthest_settings_leave_nothing_odd() {
        let mut state = 5u32;
        let ranges: Vec<(f32, f32)> = crate::model::Device::create("Dynamic EQ", crate::model::Uid(1)).unwrap().params.iter().map(|p| (p.min, p.max)).collect();
        let mut fx = DynamicEq::new(RATE);
        for block in 0..4000 {
            // All at one end or the other, some of them changed every 20 blocks.
            let mut corner = 77u32.wrapping_mul(block / 20 + 1) | 1;
            let p: Vec<f32> = ranges.iter().map(|(min, max)| if white(&mut corner) > 0.0 { *max } else { *min }).collect();
            let mut buf = Block::default();
            if block / 100 % 2 == 0 {
                buf.l.iter_mut().chain(&mut buf.r).for_each(|v| *v = white(&mut state) as f32);
            }
            fx.process(&ctx(SLICE, RATE), &p, &mut buf);
            assert!(buf.l.iter().chain(&buf.r).all(|v| v.is_finite()), "block {block}");
        }
        for _ in 0..4000 {
            fx.process(&ctx(SLICE, RATE), &values("Dynamic EQ", &[]), &mut Block::default());
        }
        let mut buf = Block::default();
        fx.process(&ctx(SLICE, RATE), &values("Dynamic EQ", &[]), &mut buf);
        assert!(buf.l.iter().all(|v| v.abs() < 1e-9), "silence after it all");
    }
}
