//! The Saturator: the colour a sound takes on going through tape, a console or a tube, driven gently
//! where the Distortion drives it hard. Each is a shape (`shaping`) with what comes with it:
//!
//! - Tape is a magnet's curve followed with a loop (`hysteresis`). Before it, highs that are recorded
//!   loud wipe themselves out again, the sooner the slower the tape; after it come the bump its head
//!   gives the lows, what gets lost off the top, and wow and flutter (`wow`).
//! - The Console has each side leaking into the other, more of the highs, and a transformer that bends
//!   the lows, before a stage that bends everything a little.
//! - The Tube is one triode, lopsided, so its second harmonic leads.
//!
//! However hard it is driven it comes out as loud as it went in: by what the shape does to a tone as
//! loud as music is, at once, and by what is measured (`makeup`), which trims that over the next
//! seconds. The dry is held back to meet it.

use rustfft::num_complex::Complex64;

use super::dsp::{Biquad, Block, Context, Effect, Glides, SLICE, STRETCH, db_to_gain, param, peak, scrambled};
use super::hysteresis::Magnet;
use super::makeup::AutoMakeup;
use super::shaping::{self, Core, Held, SOFT, Shape, Shaper, Swing, TAPE, TRIODE};
use super::wow::{self, Motion, Wow};
use crate::model::saturator as s;

/// How late it is, in samples: shaping, and a read between samples after it.
pub const LATENCY: usize = shaping::LATENCY + wow::LATENCY;

/// What a tape does at each of `s::SPEEDS`. The bump is where the head is as long as the wave on the
/// tape, so it goes up with the speed; where the losses are half of it (-3 dB) and how loud, against
/// the most the tape holds, its highs get before they wipe themselves out are as data sheets have it (an
/// SM911 takes 10 kHz at the level of 1 kHz at 30 and 15 ips and 11 dB lower at 7.5).
struct Speed {
    bump: f64,
    top: f64,
    holds: f64,
}

const SPEEDS: [Speed; 3] = [Speed { bump: 30.0, top: 13000.0, holds: 0.3 }, Speed { bump: 55.0, top: 21000.0, holds: 0.8 }, Speed { bump: 105.0, top: 34000.0, holds: 1.3 }];

/// Above this highs wipe themselves out.
const HIGHS: f64 = 4000.0;
/// Where the Tone tilts, and how far, in dB, at either end.
const TILT: f64 = 1000.0;
const TILTS: f64 = 6.0;
/// How loud the tone is that the drive is made up for by: as loud as music at -15 dBFS is.
const MUSIC: f64 = 0.25;
/// How long going from one mode or speed to another takes to get to the dry and back, in seconds.
const SWITCH: f64 = 0.005;

/// How a mode bends what it is given, at one setting of the knobs, shaped at `rate`. `bias` is from -1
/// to 1.
pub fn shape(mode: usize, drive_db: f64, bias: f64, rate: f64) -> Shape {
    let drive = db_to_gain(drive_db);
    match mode {
        // A stage with twice the room of the tape's, a transformer of steel before it.
        s::CONSOLE => Shape::cored(&SOFT, drive * 0.5, 0.08 + 0.3 * bias, Core::new(40.0, 6.0, Magnet { width: 0.2, free: 0.9 }, rate)),
        s::TUBE => Shape::along(&TRIODE, drive, -0.1 - 0.2 * bias),
        // A loop as wide as Chowdhury's tape has it. Bias shakes the magnet loose of it: with this much
        // the third harmonic is 0.2% of a tone 13 dB under one it is 3% of, as data sheets have it.
        _ => Shape::looped(&TAPE, drive, Magnet { width: 0.4, free: 0.8 + if bias > 0.0 { 0.2 } else { 0.45 } * bias }),
    }
}

/// What brings a tone as loud as music back to its level after `shape`.
pub fn matched(shape: &Shape) -> f64 {
    let round = shape.cycle::<32>(MUSIC);
    let power = |k: usize| round.iter().map(|at| at[k] * at[k]).sum::<f64>();
    (power(0) / power(1).max(1e-12)).sqrt()
}

/// A one-pole lowpass (Zavalishin's, by the trapezoidal rule), so what it leaves of the sound is as an
/// analog one's at any rate too.
#[derive(Clone, Copy, Default)]
struct Pole(f64);

impl Pole {
    fn low(&mut self, x: f64, pull: f64) -> f64 {
        let half = (x - self.0) * pull;
        let low = self.0 + half;
        self.0 = low + half;
        low
    }

    /// `x` with its top dulled, `keeps` of it as it is and the rest where it was.
    fn dull(&mut self, x: f64, keeps: f64) -> f64 {
        self.0 += (x - self.0) * keeps;
        self.0
    }
}

/// How far a `Pole` goes to what comes in a sample for its corner to be at `hz`.
fn pull(hz: f64, rate: f64) -> f64 {
    let g = (std::f64::consts::PI * hz / rate).tan();
    g / (1.0 + g)
}

/// How much `Pole::dull` keeps to lose as much of 12 kHz as an analog pole at `hz` would, which can be
/// above what the rate holds.
fn dulls(hz: f64, rate: f64) -> f64 {
    let at = 12000f64.min(rate * 0.4);
    let passes = 1.0 / (1.0 + (at / hz) * (at / hz));
    let (a, b) = (1.0 - passes, 1.0 - passes * (std::f64::consts::TAU * at / rate).cos());
    1.0 - (b - (b * b - a * a).sqrt()) / a
}

/// What each side goes through besides the shaping.
#[derive(Clone, Copy, Default)]
struct Side {
    /// The highs on tape: what is below them, through one pole and another, and how far they swing.
    under: [Pole; 2],
    highs: Swing,
    /// What of the other side leaks into it: its lows.
    leak: Pole,
    top: Pole,
    tilt: Pole,
    hiss: Pole,
}

/// What of the mode and speed the filters are set for.
#[derive(Clone, Copy, PartialEq)]
struct Picked {
    mode: usize,
    speed: usize,
}

pub struct Saturator {
    rate: f64,
    sides: [Side; 2],
    shaper: Shaper,
    dry: Held<LATENCY>,
    /// The mode and speed it plays, none before the first block, and how much of it is heard while it
    /// goes over to others (under 0 while it waits to be).
    picked: Option<Picked>,
    heard: f64,
    /// The shape at the last block's end, the rate it was made for, and what makes up for its drive.
    shape: Shape,
    fast: f64,
    level: f64,
    /// The head's bump, the dip after it and the roll-off under it, and how high the bump is.
    head: [Biquad; 3],
    bump: f64,
    wow: Wow,
    /// Where in the song the hiss is, in samples, whether the song played, and how much of it is heard.
    grain: i64,
    playing: bool,
    hissing: f64,
    makeup: AutoMakeup,
    glides: Glides,
    last: Option<super::Probe>,
}

impl Saturator {
    pub fn new(rate: f64) -> Self {
        let most = [Motion { cents: s::MOST_WOW, hz: s::SLOWEST_WOW }, Motion { cents: s::MOST_FLUTTER, hz: s::SLOWEST_FLUTTER }];
        Self {
            rate,
            sides: [Side::default(); 2],
            shaper: Shaper::new(1),
            dry: Held::default(),
            picked: None,
            heard: 1.0,
            shape: shape(s::TAPE, 0.0, 0.0, rate),
            fast: 0.0,
            level: 1.0,
            head: [Biquad::default(); 3],
            bump: f64::NAN,
            wow: Wow::new(rate, most),
            grain: 0,
            playing: false,
            hissing: 0.0,
            makeup: AutoMakeup::either_way(rate),
            glides: Glides::new(),
            last: None,
        }
    }

    /// Sets the head's filters for a bump `db` high at `hz`.
    fn set_head(&mut self, hz: f64, db: f64) {
        if db == self.bump {
            return;
        }
        self.bump = db;
        let [up, down, under] = &mut self.head;
        bell(up, hz, db, 1.0, self.rate);
        // Past the bump the head picks up a little less, an octave up, and under it ever less.
        bell(down, hz * 2.1, db * -0.3, 1.4, self.rate);
        under.highpass(hz * 0.25, self.rate);
    }
}

fn bell(filter: &mut Biquad, hz: f64, db: f64, q: f64, rate: f64) {
    let a = 10f64.powf(db / 40.0);
    filter.analog([1.0, a / q, 1.0], [1.0, 1.0 / (a * q), 1.0], hz, rate);
}

/// How loud each of `freqs` comes out, in dB, of a quiet sound with the knobs at `params`: what the
/// tape and the Tone do to it. For the editor's picture.
pub fn response(params: &[f32], freqs: &[f32], rate: f64) -> Vec<f32> {
    let mut sound = Saturator::new(rate);
    let speed = &SPEEDS[(param(params, s::SPEED, 1.0).round() as usize).min(SPEEDS.len() - 1)];
    sound.set_head(speed.bump, param(params, s::HEAD_BUMP, 0.0));
    let tape = param(params, s::MODE, 0.0).round() as usize == s::TAPE;
    let tone = param(params, s::TONE, 0.0) / 100.0 * TILTS;
    let (dark, bright) = (db_to_gain(-tone), db_to_gain(tone));
    let warped = |hz: f64| (std::f64::consts::PI * hz / rate).tan();
    let top = dulls(speed.top, rate);
    freqs.iter().map(|hz| {
        let hz = (*hz as f64).min(rate * 0.49);
        let low = (Complex64::new(0.0, warped(hz) / warped(TILT)) + 1.0).inv();
        let tone = (low * dark + (1.0 - low) * bright).norm();
        let dulled = top / (1.0 - (1.0 - top) * Complex64::from_polar(1.0, -std::f64::consts::TAU * hz / rate));
        let tape = if tape { sound.head.iter().map(|f| f.at(hz, rate).0).product::<f64>() * dulled.norm() } else { 1.0 };
        // What the shaping cuts under the lows.
        let cut = 1.0 / (1.0 + (shaping::LOWEST / hz) * (shaping::LOWEST / hz)).sqrt();
        (20.0 * (tone * tape * cut).max(1e-6).log10()) as f32
    }).collect()
}

impl Effect for Saturator {
    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let (rate, n) = (self.rate, ctx.len);
        let input = peak(buf, n);
        let glide = self.glides.begin(params, n);
        let chosen = |index: usize, most: usize| (param(params, index, 0.0).round().max(0.0) as usize).min(most - 1);
        let asked = Picked { mode: chosen(s::MODE, s::MODES.len()), speed: chosen(s::SPEED, SPEEDS.len()) };
        // Another mode or speed is gone over to by way of the dry.
        let turned = self.picked != Some(asked) && (self.picked.is_none() || self.heard <= 0.0);
        let step = 1.0 / (SWITCH * rate);
        if turned {
            // Heard once nothing is left of the last one in what goes up and down between the rates.
            self.heard = if self.picked.is_some() { -((2 * LATENCY) as f64) * step } else { 1.0 };
            self.picked = Some(asked);
            self.shaper.restart();
            self.bump = f64::NAN;
        }
        let picked = self.picked.unwrap_or(asked);
        let hear = if picked == asked { step } else { -step };
        let Picked { mode, speed } = picked;
        let speed = &SPEEDS[speed];

        let fast = rate * Shaper::factor(ctx.oversample) as f64;
        let from = self.level;
        let mut shapes = [self.shape; SLICE];
        if turned || fast != self.fast || glide.moved([s::DRIVE, s::BIAS]) {
            shapes = std::array::from_fn(|i| shape(mode, glide.at(s::DRIVE, i, 6.0), glide.at(s::BIAS, i, 0.0) / 100.0, fast));
            (self.shape, self.fast) = (shapes[n - 1], fast);
            self.level = matched(&self.shape);
        }
        let from = if turned { self.level } else { from };
        let level = |to: f64, i: usize| from + (to - from) * (i + 1) as f64 / n as f64;

        let mut sound = [[0f64; SLICE]; 2];
        for (sound, data) in sound.iter_mut().zip([&buf.l, &buf.r]) {
            for (sound, x) in sound[..n].iter_mut().zip(data) {
                *sound = *x as f64;
            }
        }
        let dry = sound;
        match mode {
            s::TAPE => {
                let under = pull(HIGHS, rate);
                for (side, sound) in self.sides.iter_mut().zip(&mut sound) {
                    for (i, x) in sound[..n].iter_mut().enumerate() {
                        let low = side.under.iter_mut().fold(*x, |x, pole| pole.low(x, under));
                        let high = *x - low;
                        // More bias wipes out more of them.
                        let holds = speed.holds * 2f64.powf(-glide.at(s::BIAS, i, 0.0) / 100.0);
                        let loud = side.highs.run(high, rate) * shapes[i].drive / holds;
                        *x = low + high / (1.0 + loud * loud).sqrt();
                    }
                }
            }
            s::CONSOLE => {
                let leak = pull(4000.0, rate);
                for i in 0..n {
                    let db = glide.at(s::CROSSTALK, i, s::NO_CROSSTALK);
                    let from = [sound[1][i], sound[0][i]];
                    for (side, (sound, other)) in self.sides.iter_mut().zip(sound.iter_mut().zip(from)) {
                        // The highs get across what is between the two the easier: 7 dB more of 10 kHz than
                        // of 1.
                        let low = side.leak.low(other, leak);
                        if db > s::NO_CROSSTALK {
                            sound[i] += (other + (other - low) * 2.0) * db_to_gain(db) * 0.83;
                        }
                    }
                }
            }
            _ => {}
        }
        self.shaper.run(&shapes[..n], &mut sound, n, rate, ctx.oversample);
        for sound in &mut sound {
            for (i, x) in sound[..n].iter_mut().enumerate() {
                *x *= level(self.level, i);
            }
        }
        if mode == s::TAPE {
            let top = dulls(speed.top, rate);
            for start in (0..n).step_by(STRETCH) {
                let end = (start + STRETCH).min(n);
                self.set_head(speed.bump, glide.at(s::HEAD_BUMP, end - 1, 0.0));
                for (c, sound) in sound.iter_mut().enumerate() {
                    for x in &mut sound[start..end] {
                        let y = self.head.iter_mut().fold(*x, |x, f| f.run(x, c));
                        *x = self.sides[c].top.dull(y, top);
                    }
                }
            }
        }
        let motions = |i: usize| [(s::WOW, s::WOW_RATE, 0.8), (s::FLUTTER, s::FLUTTER_RATE, 9.0)].map(|(depth, hz, usual)| Motion { cents: glide.at(depth, i, 0.0), hz: glide.at(hz, i, usual) });
        self.wow.run(ctx, motions, &mut sound, n);

        let auto = param(params, s::MAKEUP_MODE, 0.0).round() as usize == crate::model::makeup::AUTO;
        if auto {
            self.makeup.settings(turned || glide.moved([s::DRIVE, s::BIAS, s::TONE, s::HEAD_BUMP, s::CROSSTALK]), n);
        }
        if ctx.playing && !self.playing {
            self.grain = (crate::model::beats_to_seconds(ctx.beat, ctx.tempo) * rate).round() as i64;
        }
        self.playing = ctx.playing;
        let (tilt, hiss, starting) = (pull(TILT, rate), pull(2000.0, rate), pull(30.0, rate));
        // White, as loud for each Hz at any rate, and of it what is above 2 kHz and under it.
        let grit = (rate / 48000.0).sqrt() * 3f64.sqrt();
        let [over, under] = [[1.12, 0.5], [1.0, 1.0], [0.42, 2.4]][mode];
        for i in 0..n {
            self.heard = (self.heard + hear).min(1.0);
            let tone = glide.at(s::TONE, i, 0.0) / 100.0 * TILTS;
            let (dark, bright) = (db_to_gain(-tone), db_to_gain(tone));
            let dry = self.dry.pass([dry[0][i], dry[1][i]]);
            let mut wet = [sound[0][i], sound[1][i]];
            for (side, x) in self.sides.iter_mut().zip(&mut wet) {
                let low = side.tilt.low(*x, tilt);
                *x = low * dark + (*x - low) * bright;
            }
            if auto {
                let gain = self.makeup.next(dry, wet);
                wet = wet.map(|x| x * gain);
            }
            // The tape runs while the song does.
            let hissing = if ctx.playing { 1.0 } else { 0.0 };
            self.hissing += (hissing - self.hissing) * starting;
            let noise = glide.at(s::NOISE, i, s::NO_NOISE);
            if noise > s::NO_NOISE {
                let loud = db_to_gain(noise) * self.hissing * grit;
                for (c, (side, x)) in self.sides.iter_mut().zip(&mut wet).enumerate() {
                    let grain = scrambled((self.grain * 2 + c as i64) as u64) as f64 / u32::MAX as f64 * 2.0 - 1.0;
                    let low = side.hiss.low(grain, hiss);
                    *x += ((grain - low) * over + low * under) * loud;
                }
            }
            self.grain += 1;
            let mix = glide.at(s::MIX, i, 100.0) / 100.0 * self.heard.max(0.0);
            let output = db_to_gain(glide.at(s::OUTPUT, i, 0.0));
            for (out, (wet, dry)) in [&mut buf.l[i], &mut buf.r[i]].into_iter().zip(wet.into_iter().zip(dry)) {
                *out = ((dry + (wet - dry) * mix) * output) as f32;
            }
        }
        self.last = Some(super::Probe { input, output: peak(buf, n), gain: 1.0, makeup: auto.then(|| self.makeup.db() as f32), ..Default::default() });
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::measure;
    use crate::audio::meter::Loudness;
    use crate::model::{Device, Uid, makeup};
    use std::f64::consts::TAU;

    const MANUAL: (usize, f32) = (s::MAKEUP_MODE, makeup::MANUAL as f32);

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut dev = Device::create("Saturator", Uid(1)).unwrap();
        for (i, v) in edits {
            dev.params[*i].value = dev.params[*i].normalize(*v);
        }
        dev.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// How it is played: the rate, the oversampling, the seconds into the song it starts at, and how
    /// long its blocks are, in turn.
    #[derive(Clone, Copy)]
    struct Played {
        rate: f64,
        oversample: usize,
        from: f64,
        blocks: &'static [usize],
    }

    const USUAL: Played = Played { rate: 48000.0, oversample: 4, from: 0.0, blocks: &[SLICE] };

    impl Played {
        /// `seconds` of `sound` (each side from its time in the song) with the settings `at` gives for
        /// each block's time.
        fn run(self, seconds: f64, at: impl Fn(f64) -> Vec<f32>, sound: impl Fn(f64) -> [f64; 2]) -> [Vec<f32>; 2] {
            let mut fx = Saturator::new(self.rate);
            let mut out = [Vec::new(), Vec::new()];
            for len in self.blocks.iter().cycle() {
                let done = out[0].len();
                if done as f64 >= seconds * self.rate {
                    break;
                }
                let time = |i: usize| self.from + (done + i) as f64 / self.rate;
                let beat = time(0) * 2.0;
                let ctx = Context { sample_rate: self.rate as f32, beat, position: beat, beats_per_sample: 2.0 / self.rate, len: *len, tempo: 120.0, playing: true, frame: done as u64, scale: 0, swing: Default::default(), oversample: self.oversample, behind: 0.0 };
                let mut block = Block::default();
                for i in 0..*len {
                    [block.l[i], block.r[i]] = sound(time(i)).map(|v| v as f32);
                }
                fx.process(&ctx, &at(time(0)), &mut block);
                out[0].extend_from_slice(&block.l[..*len]);
                out[1].extend_from_slice(&block.r[..*len]);
            }
            out
        }
    }

    /// A second of a tone at `hz`, `level` loud, with `edits`: what comes out on the left.
    fn tone(edits: &[(usize, f32)], hz: f64, level: f64) -> Vec<f32> {
        let p = values(edits);
        let [l, _] = USUAL.run(1.0, |_| p.clone(), sine(hz, level));
        l
    }

    fn sine(hz: f64, level: f64) -> impl Fn(f64) -> [f64; 2] {
        move |t| [(TAU * hz * t).sin() * level; 2]
    }

    /// How loud `hz` is in the last half second of `x`, in dB.
    fn db_of(x: &[f32], hz: f64, rate: f64) -> f64 {
        let x = &x[x.len() - (rate * 0.5) as usize..];
        let (mut re, mut im, mut sum) = (0.0, 0.0, 0.0);
        for (i, v) in x.iter().enumerate() {
            let w = 0.5 - 0.5 * (TAU * i as f64 / x.len() as f64).cos();
            let (sin, cos) = (TAU * hz * i as f64 / rate).sin_cos();
            (re, im, sum) = (re + *v as f64 * w * cos, im + *v as f64 * w * sin, sum + w);
        }
        20.0 * (2.0 * f64::hypot(re, im) / sum).max(1e-9).log10()
    }

    /// How far under the tone its `harmonic`th is, in dB.
    fn harmonic(x: &[f32], hz: f64, harmonic: usize) -> f64 {
        db_of(x, hz * harmonic as f64, 48000.0) - db_of(x, hz, 48000.0)
    }

    /// A kick, a hat and a chord.
    fn music(t: f64) -> [f64; 2] {
        let beat = t % 0.5;
        let kick = (TAU * (50.0 * beat + 6.0 * (1.0 - (-beat / 0.03).exp()))).sin() * (-beat / 0.15).exp() * 0.5;
        let hat = scrambled((t * 48000.0).round() as u64) as f64 / u32::MAX as f64 * 2.0 - 1.0;
        let hat = hat * (-((t + 0.25) % 0.5) / 0.03).exp() * 0.15;
        let chord = [130.8, 196.0, 261.6, 329.6].iter().map(|f| (1..8).map(|h| (TAU * f * h as f64 * t).sin() / h as f64).sum::<f64>()).sum::<f64>() * 0.05;
        [kick + hat + chord, kick + chord - hat * 0.5]
    }

    fn loudness(out: &[Vec<f32>; 2]) -> f64 {
        let mut meter = Loudness::new(48000.0);
        out[0].iter().zip(&out[1]).for_each(|(l, r)| meter.feed([*l, *r]));
        meter.integrated().unwrap() as f64
    }

    fn apart(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b).fold(0.0, |m, (a, b)| m.max((a - b).abs()))
    }

    #[test]
    fn each_mode_has_its_harmonics_and_more_of_them_the_harder_it_is_driven() {
        let of = |mode: usize, drive: f32, hz: f64| tone(&[(s::MODE, mode as f32), (s::DRIVE, drive), MANUAL], hz, 0.25);
        // Tape's are odd: the third 1% undriven, 3% at the drive it starts with, as loud as a third at most.
        let thirds = [-12.0, 0.0, 6.0, 12.0, 24.0].map(|drive| {
            let y = of(s::TAPE, drive, 1000.0);
            assert!(harmonic(&y, 1000.0, 2) < -100.0, "tape has no second: {:.1} dB", harmonic(&y, 1000.0, 2));
            harmonic(&y, 1000.0, 3)
        });
        assert!(thirds.windows(2).all(|w| w[1] > w[0] + 6.0), "{thirds:.1?}");
        assert!((-43.0..-38.0).contains(&thirds[1]) && (-33.0..-27.0).contains(&thirds[2]) && thirds[4] < -9.5, "{thirds:.1?}");
        // The tube's second leads until it is driven flat out.
        for (drive, second) in [(-12.0, -44.0), (0.0, -32.0), (6.0, -26.0), (12.0, -20.0)] {
            let y = of(s::TUBE, drive, 1000.0);
            let (two, three) = (harmonic(&y, 1000.0, 2), harmonic(&y, 1000.0, 3));
            assert!((two - second).abs() < 2.0 && two > three + 2.0, "the tube at {drive} dB: second {two:.1}, third {three:.1} dB");
        }
        // The console's transformer bends the lows: the third 15 dB more of 40 Hz than of 1 kHz.
        let (low, middle) = (harmonic(&of(s::CONSOLE, 6.0, 40.0), 40.0, 3), harmonic(&of(s::CONSOLE, 6.0, 1000.0), 1000.0, 3));
        assert!(low > middle + 15.0 && low > -30.0 && middle < -42.0, "{low:.1} dB at 40 Hz, {middle:.1} at 1 kHz");
    }

    #[test]
    fn bias_opens_tapes_loop_and_makes_the_others_lopsided() {
        let of = |mode: usize, bias: f32, harm: usize| harmonic(&tone(&[(s::MODE, mode as f32), (s::BIAS, bias), (s::DRIVE, 0.0), MANUAL], 1000.0, 0.1), 1000.0, harm);
        let [little, usual, much] = [-100.0, 0.0, 100.0].map(|bias| of(s::TAPE, bias, 3));
        assert!(little > usual + 6.0 && usual > much + 4.0, "tape's third: {little:.1}, {usual:.1}, {much:.1} dB");
        for mode in [s::CONSOLE, s::TUBE] {
            let [_, usual, much] = [-100.0, 0.0, 100.0].map(|bias| of(mode, bias, 2));
            assert!(much > usual + 6.0, "{}'s second: {usual:.1}, {much:.1} dB", s::MODES[mode]);
        }
    }

    #[test]
    fn what_it_makes_above_the_output_folds_back_little() {
        for mode in 0..s::MODES.len() {
            for (hz, drive, most) in [(1760.0, 24.0, -80.0), (1760.0, 36.0, -70.0), (5000.0, 24.0, -78.0), (5000.0, 36.0, -54.0)] {
                let y = tone(&[(s::MODE, mode as f32), (s::DRIVE, drive), MANUAL], hz, 0.5);
                let share = measure::db(measure::folded(&y, hz as f32, 48000.0));
                assert!(share < most, "{} at {drive} dB: {share:.1} dB of {hz} Hz folds back", s::MODES[mode]);
            }
        }
    }

    #[test]
    fn it_comes_out_as_loud_as_it_went_in_however_hard_it_is_driven() {
        let dry = USUAL.run(5.0, |_| values(&[(s::MIX, 0.0)]), music);
        let second = |x: &[Vec<f32>; 2]| [0, 1].map(|c| x[c][..48000].to_vec());
        for mode in 0..s::MODES.len() {
            for drive in [-12.0, 0.0, 6.0, 12.0, 24.0, 36.0] {
                let p = values(&[(s::MODE, mode as f32), (s::DRIVE, drive)]);
                let wet = USUAL.run(5.0, |_| p.clone(), music);
                let (whole, first) = (loudness(&wet) - loudness(&dry), loudness(&second(&wet)) - loudness(&second(&dry)));
                assert!(whole.abs() < 1.0 && first.abs() < 2.0, "{} at {drive} dB: {whole:.2} LU louder, {first:.2} in the first second", s::MODES[mode]);
            }
        }
    }

    #[test]
    fn a_tapes_speed_sets_its_bump_its_top_and_how_soon_loud_highs_wipe_themselves_out() {
        let quiet = |speed: usize, hz: f64| db_of(&tone(&[(s::SPEED, speed as f32), (s::DRIVE, -12.0), (s::HEAD_BUMP, 3.0), MANUAL], hz, 0.01), hz, 48000.0) + 40.0;
        for (speed, bump) in SPEEDS.iter().enumerate() {
            let (at, middle) = (quiet(speed, bump.bump), quiet(speed, 700.0));
            assert!((2.0..3.3).contains(&(at - middle)), "{}: {:.1} dB at {} Hz", s::SPEEDS[speed], at - middle, bump.bump);
        }
        let tops = [0, 1, 2].map(|speed| quiet(speed, 15000.0) - quiet(speed, 700.0));
        assert!(tops[0] < tops[1] - 1.0 && tops[1] < tops[2] - 0.5 && tops[0] > -5.0, "15 kHz: {tops:.1?} dB");
        // How much less of 10 kHz than of 1 comes out loud, against quiet.
        let lost = [0, 1, 2].map(|speed| {
            let of = |hz: f64, level: f64| db_of(&tone(&[(s::SPEED, speed as f32), (s::DRIVE, 12.0), MANUAL], hz, level), hz, 48000.0);
            (of(1000.0, 0.3) - of(10000.0, 0.3)) - (of(1000.0, 0.003) - of(10000.0, 0.003))
        });
        assert!(lost[0] > 4.0 && lost[0] > lost[1] + 2.0 && lost[1] > lost[2], "10 kHz goes down {lost:.1?} dB further than 1 kHz");
        // The picture of it is of the same.
        let p = values(&[(s::HEAD_BUMP, 3.0), (s::TONE, 40.0)]);
        let freqs = [30.0f32, 55.0, 200.0, 1000.0, 5000.0, 15000.0];
        let drawn = response(&p, &freqs, 48000.0);
        for (hz, at) in freqs.iter().zip(&drawn) {
            let heard = |hz: f64| db_of(&tone(&[(s::HEAD_BUMP, 3.0), (s::TONE, 40.0), (s::DRIVE, -12.0), MANUAL], hz, 0.01), hz, 48000.0);
            let (heard, drawn) = (heard(*hz as f64) - heard(1000.0), at - drawn[3]);
            assert!((heard - drawn as f64).abs() < 0.4, "{hz} Hz: {heard:.2} dB heard, {drawn:.2} drawn");
        }
    }

    #[test]
    fn a_consoles_sides_leak_into_one_another_the_highs_the_most() {
        let p = values(&[(s::MODE, s::CONSOLE as f32), (s::CROSSTALK, -40.0), (s::DRIVE, 0.0), MANUAL]);
        for (hz, asked) in [(200.0, -41.6), (1000.0, -40.0), (10000.0, -32.7)] {
            let [l, r] = USUAL.run(1.0, |_| p.clone(), |t| [0.0, sine(hz, 0.1)(t)[0]]);
            let leaks = db_of(&l, hz, 48000.0) - db_of(&r, hz, 48000.0);
            assert!((leaks - asked).abs() < 0.7, "{hz} Hz leaks at {leaks:.1} dB");
        }
        let none = values(&[(s::MODE, s::CONSOLE as f32), (s::CROSSTALK, -80.0), MANUAL]);
        let [l, _] = USUAL.run(0.5, |_| none.clone(), |t| [0.0, sine(1000.0, 0.1)(t)[0]]);
        assert_eq!(l.iter().fold(0f32, |m, v| m.max(v.abs())), 0.0);
    }

    #[test]
    fn the_dry_waits_for_it_so_a_mix_doesnt_comb() {
        let late = Device::create("Saturator", Uid(1)).unwrap().builtin_latency(48000.0) as usize;
        assert_eq!(late, LATENCY);
        let dry = USUAL.run(1.0, |_| values(&[(s::MIX, 0.0), (s::DRIVE, 30.0)]), music);
        for i in 0..40000 {
            assert_eq!(dry[0][i + late], music(i as f64 / 48000.0)[0] as f32, "sample {i} dry");
        }
        for mode in 0..s::MODES.len() {
            for hz in [300.0, 1000.0, 5000.0, 12000.0] {
                let of = |mix: f32| db_of(&tone(&[(s::MODE, mode as f32), (s::DRIVE, -12.0), (s::SPEED, 2.0), (s::MIX, mix), MANUAL], hz, 0.01), hz, 48000.0) + 40.0;
                // Between the two, as loud as they are on average.
                let off = of(50.0) - (of(0.0) + of(100.0)) * 0.5;
                assert!(off.abs() < 0.15, "{} half mixed: {hz} Hz at {off:.2} dB", s::MODES[mode]);
            }
        }
    }

    #[test]
    fn a_render_is_what_was_heard_live_from_anywhere_and_in_any_blocks() {
        for mode in 0..s::MODES.len() {
            let p = values(&[(s::MODE, mode as f32), (s::DRIVE, 12.0), (s::WOW, 15.0), (s::FLUTTER, 6.0), (s::NOISE, -40.0), MANUAL]);
            let whole = USUAL.run(4.0, |_| p.clone(), music);
            let part = Played { from: 2.5, ..USUAL }.run(1.5, |_| p.clone(), music);
            // Once a kick has been by, which takes the magnet round its loop.
            let off = apart(&whole[0][168000..], &part[0][48000..]);
            assert!(off < 3e-3, "{} from the middle: {off}", s::MODES[mode]);
            let auto: Vec<f32> = p.iter().enumerate().map(|(i, v)| if i == s::MAKEUP_MODE { makeup::AUTO as f32 } else { *v }).collect();
            let even = USUAL.run(2.0, |_| auto.clone(), music);
            let odd = Played { blocks: &[64, 1, 17, 40, 33, 5], ..USUAL }.run(2.0, |_| auto.clone(), music);
            assert!(apart(&even[1], &odd[1]) < 1e-6, "{} in other blocks: {}", s::MODES[mode], apart(&even[1], &odd[1]));
        }
    }

    #[test]
    fn it_sounds_the_same_at_any_rate() {
        for mode in 0..s::MODES.len() {
            let p = values(&[(s::MODE, mode as f32), (s::DRIVE, 12.0), MANUAL]);
            let of = |rate: f64, hz: f64| {
                let [y, _] = Played { rate, ..USUAL }.run(1.0, |_| p.clone(), sine(hz, 0.25));
                [1, 2, 3, 5].map(|h| db_of(&y, hz * h as f64, rate))
            };
            for hz in [50.0, 1000.0, 3000.0] {
                let usual = of(48000.0, hz);
                for rate in [44100.0, 96000.0] {
                    for (h, (a, b)) in [1, 2, 3, 5].iter().zip(usual.iter().zip(of(rate, hz))) {
                        assert!((a - b).abs() < 0.6 || a.max(b) < -70.0, "{} at {rate} Hz: harmonic {h} of {hz} Hz at {b:.1} dB, {a:.1} at 48 kHz", s::MODES[mode]);
                    }
                }
            }
        }
    }

    #[test]
    fn it_hisses_only_when_asked_to_and_only_while_the_song_plays() {
        let quiet = USUAL.run(0.5, |_| values(&[(s::DRIVE, 36.0)]), |_| [0.0; 2]);
        assert!(quiet.iter().flatten().all(|v| *v == 0.0), "silence stays silent");
        for rate in [44100.0, 96000.0] {
            for mode in 0..s::MODES.len() {
                let p = values(&[(s::MODE, mode as f32), (s::NOISE, -40.0)]);
                let [l, r] = Played { rate, ..USUAL }.run(2.0, |_| p.clone(), |_| [0.0; 2]);
                let mut hear = [Biquad::default(); 2];
                hear.iter_mut().for_each(|f| f.lowpass(18000.0, rate));
                let mut power = |x: &[f32], c: usize| x.iter().map(|v| hear[c].run(*v as f64, 0).powi(2)).sum::<f64>() / x.len() as f64;
                let level = 10.0 * power(&l, 0).log10();
                assert!((level + 40.5).abs() < 1.2, "{} at {rate} Hz hisses at {level:.1} dB", s::MODES[mode]);
                let alike = l.iter().zip(&r).map(|(a, b)| (a * b) as f64).sum::<f64>() / l.len() as f64 / power(&r, 1);
                assert!(alike.abs() < 0.05, "each side hisses by itself: {alike:.3} alike");
            }
        }
        let p = values(&[(s::NOISE, -40.0)]);
        let mut fx = Saturator::new(48000.0);
        let mut last = Block::default();
        for k in 0..2000u64 {
            let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: k < 1000, frame: k * SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            last.clear();
            fx.process(&ctx, &p, &mut last);
            assert!(k < 20 || k >= 1000 || peak(&last, SLICE) > 1e-3, "block {k}");
        }
        assert!(peak(&last, SLICE) < 1e-6);
    }

    #[test]
    fn neither_a_moving_knob_nor_another_mode_clicks() {
        // How sharply a 100 Hz tone turns at most, from one sample to the next.
        let sharpest = |x: &[f32]| x[9600..].windows(3).map(|w| (w[0] - 2.0 * w[1] + w[2]).abs()).fold(0f32, f32::max);
        for mode in 0..s::MODES.len() {
            let at = |drive: f64| values(&[(s::MODE, mode as f32), (s::DRIVE, drive as f32)]);
            let held = sharpest(&USUAL.run(1.0, |_| at(18.0), sine(100.0, 0.3))[0]);
            let swept = sharpest(&USUAL.run(1.0, |t| at(6.0 + 12.0 * (t * 20.0).sin()), sine(100.0, 0.3))[0]);
            assert!(swept < held * 1.5, "{} swept turns by {swept}, held by {held}", s::MODES[mode]);
            // To the next mode and speed and back, ten times a second.
            let there = |t: f64| values(&[(s::MODE, if t % 0.2 < 0.1 { mode } else { (mode + 1) % 3 } as f32), (s::SPEED, if t % 0.2 < 0.1 { 0.0 } else { 2.0 })]);
            let switched = sharpest(&USUAL.run(1.0, there, sine(100.0, 0.3))[0]);
            assert!(switched < 1.5e-3, "from {} to the next turns by {switched}", s::MODES[mode]);
        }
    }

    #[test]
    fn the_presets_colour_the_sound_and_keep_its_loudness() {
        let presets = crate::presets::built_in("Saturator");
        assert!(presets.len() >= 8);
        let dry = USUAL.run(4.0, |_| values(&[(s::MIX, 0.0)]), music);
        for preset in presets {
            let mut dev = Device::create("Saturator", Uid(1)).unwrap();
            assert!(preset.apply(&mut dev).is_empty() && !preset.description.is_empty(), "{}", preset.name);
            let p: Vec<f32> = dev.params.iter().map(|p| p.denormalize(p.value)).collect();
            let wet = USUAL.run(4.0, |_| p.clone(), music);
            let louder = loudness(&wet) - loudness(&dry);
            assert!(louder.abs() < 1.0, "{} is {louder:.2} LU louder", preset.name);
            assert!(wet.iter().flatten().all(|v| v.is_finite() && v.abs() < 1.0), "{} stays in range", preset.name);
            let [y, _] = USUAL.run(1.0, |_| p.clone(), sine(100.0, 0.25));
            let added = harmonic(&y, 100.0, 2).max(harmonic(&y, 100.0, 3));
            assert!(added > -45.0, "{} adds {added:.1} dB", preset.name);
        }
    }
}
