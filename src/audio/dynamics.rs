//! What turns a sound down by how loud it, or its key, is: the Compressor, Limiter, Multiband and
//! Ducker, and the parts they, the De-esser (`de_esser.rs`) and the Gate (`gate.rs`) share.

use std::f64::consts::{PI, TAU};

use super::dsp::{Biquad, Block, Context, Effect, Glides, SLICE, STRETCH, db_to_gain, param, peak};
use crate::model::{AutomationPoint, Cycle, automation_from};

/// How long the compressor's RMS looks back, in seconds.
const RMS_WINDOW: f64 = 0.01;

/// How long the Ducker takes over a step in its curve, in seconds, and to where the curve starts at a hit:
/// any faster, turning a low tone down is a click. At a 50 Hz tone's crest what is above 1 kHz stays 48 dB
/// under it.
const DUCK_STEP: f64 = 0.0025;
/// The most points its curve is followed with.
const DUCK_POINTS: usize = 512;
/// How long the Ducker takes to go from one Mode, or one Lookahead, to another, in seconds.
const DUCK_SWITCH: f64 = 0.01;

/// What the Ducker turns down to in Ring Mod while its key is at `key`: by as much as that takes up of
/// full scale, so the two together never go past it.
pub fn ring_gain(key: f64, amount: f64) -> f64 {
    1.0 - amount * key.abs().min(1.0)
}

/// How long the Ducker holds a peak of its key, and how fast it lets go of it after (a time constant),
/// in seconds: long enough that the cycles of a low tone are one level and not a hit each.
const HIT_HOLD: f64 = 0.03;
const HIT_FALL: f64 = 0.02;
/// How far a hit has to stand out (4 dB), and how fast what it has to stand out from follows the level
/// (a time constant, in seconds).
const HIT_OVER: f64 = 1.6;
const HIT_FLOOR: f64 = 0.03;
/// How long a hit has to come up, in seconds: what gets louder within it is that hit still.
const HIT_RISE: f64 = 0.03;
/// Above what a hit is listened for once more, in Hz: a kick that lands in the tail of the one before
/// is no louder than it, but its start is brighter.
const HIT_HIGHS: f64 = 600.0;

/// The paces hits are found at, for a sample.
pub(super) struct HitPace {
    pub(super) dt: f64,
    fall: f64,
    floor: f64,
    highs: f64,
}

impl HitPace {
    pub(super) fn new(sample_rate: f64) -> Self {
        let dt = 1.0 / sample_rate;
        Self { dt, fall: (-dt / HIT_FALL).exp(), floor: 1.0 - (-dt / HIT_FLOOR).exp(), highs: 1.0 - (-TAU * HIT_HIGHS * dt).exp() }
    }
}

/// A level a hit is listened for in.
#[derive(Default)]
struct Ear {
    level: f64,
    /// How long since its last peak, in seconds.
    held: f64,
    /// What the next hit has to stand out from.
    floor: f64,
}

impl Ear {
    /// Takes the next `peak` and says whether it stands out.
    fn hear(&mut self, peak: f64, threshold: f64, pace: &HitPace) -> bool {
        self.held += pace.dt;
        if peak >= self.level {
            (self.level, self.held) = (peak, 0.0);
        } else if self.held > HIT_HOLD {
            self.level = peak.max(self.level * pace.fall);
        }
        self.level >= threshold && self.level > self.floor * HIT_OVER
    }

    fn settle(&mut self, rising: bool, pace: &HitPace) {
        self.floor = if rising { self.level } else { self.floor + (self.level - self.floor) * pace.floor };
    }
}

/// Finds the hits in a key: where it, or what is high in it, is over a threshold and jumps out of
/// what it was.
pub(super) struct Hits {
    whole: Ear,
    highs: Ear,
    lows: [f64; 2],
    /// How long since the last hit, in seconds.
    since: f64,
}

impl Default for Hits {
    fn default() -> Self {
        Self { whole: Ear::default(), highs: Ear::default(), lows: [0.0; 2], since: f64::INFINITY }
    }
}

impl Hits {
    /// Takes the next frame of the key and says whether a hit starts there.
    pub(super) fn next(&mut self, [l, r]: [f64; 2], threshold: f64, pace: &HitPace) -> bool {
        self.lows[0] += (l - self.lows[0]) * pace.highs;
        self.lows[1] += (r - self.lows[1]) * pace.highs;
        let whole = self.whole.hear(l.abs().max(r.abs()), threshold, pace);
        let highs = self.highs.hear((l - self.lows[0]).abs().max((r - self.lows[1]).abs()), threshold, pace);
        self.since += pace.dt;
        let hit = (whole || highs) && self.since > HIT_RISE;
        if hit {
            self.since = 0.0;
        }
        let rising = self.since < HIT_RISE;
        self.whole.settle(rising, pace);
        self.highs.settle(rising, pace);
        hit
    }
}

/// Turns what is below a frequency up or down and leaves what is above as it is: a state variable
/// filter (Simper's, from the trapezoidal rule) whose parts are added back up with the low one at the
/// gain and the band one at its root. That is a second-order Butterworth numerator over a
/// second-order Butterworth denominator, so it goes evenly from the one level to the other, is a 12 dB
/// an octave low cut at a gain of 0, and at 1 is the input itself, its phase too, where a crossover's
/// halves would add up to one turned.
#[derive(Default)]
struct LowShelf {
    freq: f64,
    a: [f64; 3],
    z: [[f64; 2]; 2],
}

impl LowShelf {
    /// 1/Q, Butterworth's.
    const K: f64 = std::f64::consts::SQRT_2;

    fn set(&mut self, freq: f64, sr: f64) {
        if freq == self.freq {
            return;
        }
        self.freq = freq;
        let g = (PI * freq.clamp(10.0, sr * 0.45) / sr).tan();
        let a1 = 1.0 / (1.0 + g * (g + Self::K));
        self.a = [a1, g * a1, g * g * a1];
    }

    fn run(&mut self, x: f64, ch: usize, gain: f64) -> f64 {
        let ([a1, a2, a3], [z1, z2]) = (self.a, &mut self.z[ch]);
        let v = x - *z2;
        let band = a1 * *z1 + a2 * v;
        let low = *z2 + a2 * *z1 + a3 * v;
        *z1 = 2.0 * band - *z1;
        *z2 = 2.0 * low - *z2;
        x - (1.0 - gain.sqrt()) * Self::K * band - (1.0 - gain) * low
    }
}

/// What of its key, or of its own input, a device listens to: what is between a low and a high cut,
/// 12 dB an octave each. At its end of its range a cut is out of the way.
#[derive(Clone, Default)]
pub(super) struct KeyCuts {
    low: Option<Biquad>,
    high: Option<Biquad>,
}

impl KeyCuts {
    /// Listens between `low` and `high`, in Hz.
    pub(super) fn set(&mut self, low: f64, high: f64, sr: f64) {
        if low > 21.0 {
            self.low.get_or_insert_default().highpass(low, sr);
        } else {
            self.low = None;
        }
        if high < 19999.0 {
            self.high.get_or_insert_default().lowpass(high, sr);
        } else {
            self.high = None;
        }
    }

    /// What it hears of the next frame.
    pub(super) fn hear(&mut self, mut frame: [f64; 2]) -> [f64; 2] {
        for cut in [&mut self.low, &mut self.high].into_iter().flatten() {
            for (side, x) in frame.iter_mut().enumerate() {
                *x = cut.run(*x, side);
            }
        }
        frame
    }
}

/// How far one side of the Ducker is turned down in Ring Mod with a lookahead: the highest its key gets
/// within it, averaged over it. Each of the values averaged is at least as high as the key is where the
/// sound is that comes out now, so there is as much room as without, and what turned down with the wave
/// slides from peak to peak. Under a kick what that adds to a sound above 300 Hz is 26 dB under it with
/// none, 34 at 1 ms, 56 at 5 and 64 at 10; a tone whose half a cycle is within it (50 Hz at 10 ms) holds it
/// down as if it stood still. The mean alone would let the peaks through, up to 3.5 dB over.
struct Room {
    peaks: PeakHold,
    slide: Mean,
}

impl Room {
    fn new(sample_rate: f64) -> Self {
        Self { peaks: PeakHold::new(sample_rate), slide: Mean::new((crate::model::lookahead::MOST as f64 * sample_rate).ceil() as usize + 1) }
    }

    /// Starts over for a lookahead of `ahead` samples.
    fn start(&mut self, ahead: usize) {
        self.peaks.recent.clear();
        self.slide.start(ahead + 1, 0.0);
    }

    fn next(&mut self, level: f64, ahead: usize) -> f64 {
        self.slide.next(self.peaks.next(level, ahead as u64 + 1))
    }
}

/// Turns down what passes through it, all of it or what is below a frequency: at each hit of its key
/// as its curve says, or in Ring Mod by as much as the key's own waveform reaches, sample by
/// sample or ahead of it (see `Room`). The bass music producers' ring mod sidechain is that: the sound multiplied by its key
/// rectified and turned over. The rectified key has partials without end, and those past the highest
/// the output holds fold back: 90 dB under the sound for a kick, 75 for a distorted 808, 45 for a snare's
/// noise, under the noise itself. Run faster to be rid of them it would be late, and what the lowpass on
/// the way back rounds off goes past full scale again.
pub struct Ducker {
    hits: Hits,
    /// Its curve, as `follow` was given it: how long that is, and its points.
    length: f64,
    points: Vec<AutomationPoint>,
    /// How far along it is since the last hit, 0 to 1, each sample its share of what the whole takes just
    /// then: so it ends on the beat, and goes on from where it is, when the tempo or the Length changes.
    gone: Option<f64>,
    /// How far up it is: 1 as the sound comes, 0 down by the Amount.
    level: f64,
    /// Where the curve is, and where a hit found it, until the curve is down there or turns back up: one
    /// that starts high doesn't let it up first.
    drawn: f64,
    found: Option<f64>,
    /// The Mode it is in, and how many samples it looks ahead; none before the first block.
    way: Option<(usize, usize)>,
    ahead: Lookahead<[f64; 2]>,
    rooms: [Room; 2],
    /// What each side is turned down to; where that would have jumped, by how much, how much of that is left
    /// (1 to 0) and how long it takes to go, in seconds.
    gains: [f64; 2],
    off: [f64; 2],
    left: f64,
    over: f64,
    ears: KeyCuts,
    shelf: LowShelf,
    glides: Glides,
    last: Option<super::Probe>,
}

impl Ducker {
    pub fn new(sample_rate: f64) -> Self {
        let curve = crate::model::duck::curve(crate::model::duck::SETTLES);
        let mut points = Vec::with_capacity(DUCK_POINTS);
        points.extend(curve.points);
        Self {
            hits: Hits::default(),
            length: curve.length,
            points,
            gone: None,
            level: 1.0,
            drawn: 1.0,
            found: None,
            way: None,
            ahead: Lookahead::new(sample_rate),
            rooms: [Room::new(sample_rate), Room::new(sample_rate)],
            gains: [1.0; 2],
            off: [0.0; 2],
            left: 0.0,
            over: DUCK_STEP,
            ears: KeyCuts::default(),
            shelf: LowShelf::default(),
            glides: Glides::new(),
            last: None,
        }
    }
}

impl Effect for Ducker {
    fn follow(&mut self, cycle: &Cycle) {
        self.length = cycle.length;
        self.points.clear();
        self.points.extend(cycle.points.iter().take(DUCK_POINTS));
    }

    fn process(&mut self, _ctx: &Context, _params: &[f32], _buf: &mut Block) {}

    fn process_keyed(&mut self, ctx: &Context, params: &[f32], buf: &mut Block, key: Option<&Block>) {
        use crate::model::duck as d;
        let ring = param(params, d::MODE, 0.0).round() as usize == d::RING;
        let ahead = if ring { crate::model::lookahead::samples(param(params, d::LOOKAHEAD, 0.0) as f32, ctx.sample_rate) } else { 0 };
        self.ahead.hold(ahead);
        let Some(key) = key else {
            // As late as with one.
            for (l, r) in buf.l.iter_mut().zip(&mut buf.r).take(ctx.len) {
                [*l, *r] = self.ahead.pass([*l as f64, *r as f64]).map(|v| v as f32);
            }
            self.last = None;
            return;
        };
        let sr = ctx.sample_rate as f64;
        let mut probe = super::Probe { gain: 1.0, ..Default::default() };
        let threshold = db_to_gain(param(params, d::THRESHOLD, -30.0));
        self.ears.set(param(params, d::KEY_LOW, 20.0), param(params, d::KEY_HIGH, 20000.0), sr);
        let beat = d::TIMING.beats(params).map(|beats| crate::model::beats_to_seconds(beats, ctx.tempo.max(1.0)));
        let glide = self.glides.begin(params, ctx.len);
        let shape = |i: usize| {
            let length = beat.unwrap_or_else(|| glide.at(d::LENGTH, i, 220.0) / 1000.0);
            ((glide.at(d::AMOUNT, i, 80.0) / 100.0).clamp(0.0, 1.0), length.max(1e-3))
        };
        let bends = glide.moved([d::AMOUNT, d::LENGTH]);
        let (mut amount, mut length) = shape(ctx.len.saturating_sub(1));
        let sweeps = glide.moved([d::BELOW]);
        let whole = !sweeps && param(params, d::BELOW, 20000.0) > 19999.0;
        let pace = HitPace::new(sr);
        let way = (ring as usize, ahead);
        let turns = self.way.is_some_and(|was| was != way);
        if self.way.replace(way) != Some(way) && ahead > 0 {
            self.rooms.iter_mut().for_each(|room| room.start(ahead));
        }
        for i in 0..ctx.len {
            let heard = self.ears.hear([key.l[i] as f64, key.r[i] as f64]);
            if self.hits.next(heard, threshold, &pace) {
                (self.gone, self.found, self.drawn) = (Some(0.0), Some(self.level), f64::INFINITY);
            }
            if bends {
                (amount, length) = shape(i);
            }
            let before = self.level;
            if let Some(gone) = &mut self.gone {
                *gone += pace.dt / length;
                let drawn = automation_from(&self.points, *gone * self.length).unwrap_or(1.0);
                self.found = self.found.filter(|found| drawn > *found && drawn <= self.drawn);
                (self.drawn, self.level) = (drawn, self.found.unwrap_or(drawn));
                if *gone >= 1.0 {
                    (self.gone, self.level) = (None, 1.0);
                }
            }
            let gain = 1.0 - amount * (1.0 - self.level);
            // Each side makes room for the key's same side, so neither goes past full scale with it.
            let mut gains = match (ring, ahead) {
                (false, _) => [gain; 2],
                (true, 0) => heard.map(|k| ring_gain(k, amount)),
                (true, _) => std::array::from_fn(|side| ring_gain(self.rooms[side].next(heard[side].abs().min(1.0), ahead), amount)),
            };
            let steps = !ring && (self.level - before).abs() > pace.dt / DUCK_STEP;
            if steps || turns && i == 0 {
                self.off = std::array::from_fn(|side| self.gains[side] - gains[side]);
                (self.left, self.over) = (1.0, if turns && i == 0 { DUCK_SWITCH } else { DUCK_STEP });
            }
            if self.left > 0.0 {
                self.left = (self.left - pace.dt / self.over).max(0.0);
                let share = 0.5 - 0.5 * (PI * self.left).cos();
                gains = std::array::from_fn(|side| (gains[side] + self.off[side] * share).clamp(0.0, 1.0));
            }
            self.gains = gains;
            let sound = self.ahead.pass([buf.l[i] as f64, buf.r[i] as f64]);
            probe.key = probe.key.max(heard[0].abs().max(heard[1].abs()) as f32);
            probe.input = probe.input.max(sound[0].abs().max(sound[1].abs()) as f32);
            if whole {
                buf.l[i] = (sound[0] * gains[0]) as f32;
                buf.r[i] = (sound[1] * gains[1]) as f32;
            } else {
                if i == 0 || sweeps && i.is_multiple_of(STRETCH) {
                    self.shelf.set(glide.at(d::BELOW, i, 20000.0), sr);
                }
                buf.l[i] = self.shelf.run(sound[0], 0, gains[0]) as f32;
                buf.r[i] = self.shelf.run(sound[1], 1, gains[1]) as f32;
            }
            probe.output = probe.output.max(buf.l[i].abs().max(buf.r[i].abs()));
            probe.gain = probe.gain.min(gains[0].min(gains[1]) as f32);
            if ring && ahead == 0 {
                probe.most = probe.most.max(gains[0].max(gains[1]) as f32);
            }
        }
        probe.phase = self.gone.unwrap_or(0.0) as f32;
        self.last = Some(probe);
    }

    fn rests(&self, _ctx: &Context, _params: &[f32], _samples: &[Option<std::sync::Arc<crate::audio_data::AudioBuffer>>]) -> Option<super::rest::After> {
        // Once its curve has played, however long that takes at the tempo; with no key it stands still.
        (self.gone.is_none() || self.last.is_none()).then(|| super::rest::After::fed(0.5))
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }
}

/// Turns down what goes over its threshold, feeding forward: its level (the highest of the last
/// `HOLD`, so a fast release lets go after a low tone's cycle rather than within it, which would bend
/// its waveform) goes through the curve, and what the curve asks for, in dB, is smoothed (see `Smooth`),
/// coming down only as fast as the peaks asking for it last (see `LASTING`).
pub struct Compressor {
    /// Each side's power, held, and its mean square in RMS; its mean square just now, against which
    /// a peak held is known to have been a short one; how far each is turned down.
    holds: [PeakHold; 2],
    rms: [f64; 2],
    now: [f64; 2],
    smooth: [Smooth; 2],
    ears: KeyCuts,
    glides: Glides,
    last: Option<super::Probe>,
    ahead: Lookahead<[f64; 2]>,
    /// With Makeup Mode on Auto, the makeup that brings it back to the loudness of its input.
    makeup: super::makeup::AutoMakeup,
}

impl Compressor {
    pub(super) fn new(sample_rate: f64) -> Self {
        Self {
            holds: std::array::from_fn(|_| PeakHold::new(sample_rate)),
            rms: [0.0; 2],
            now: [0.0; 2],
            smooth: Default::default(),
            ears: KeyCuts::default(),
            glides: Glides::new(),
            last: None,
            ahead: Lookahead::new(sample_rate),
            makeup: super::makeup::AutoMakeup::new(sample_rate),
        }
    }
}

/// With Auto Release, how much slower the release is after long compression than after a hit, and
/// how long (its time constant, in seconds) compressing takes to slow it.
const AUTO_SLOWER: f64 = 10.0;
const AUTO_CHARGE: f64 = 0.5;

/// How many times as long as it lasts a peak counts for the Compressor's attack. A peak is held for
/// `HOLD`, and the attack would go on coming down for it all the while: a click of one sample turned
/// the sound down as far as 10 ms of noise did. So the attack goes at its pace while the mean square
/// of the last `NOW` (a quarter of the attack, at most so many seconds) is within so many times of
/// the power held, as it is for a tone (half of it) and for noise (a tenth or so), and slower by as
/// much as it is under. It changes when the reduction is reached, not how far it goes.
const LASTING: f64 = 8.0;
const NOW: f64 = 0.002;

/// A compressor's attack and release as one-pole coefficients, each reaching 1 − 1/e of a step in its
/// time: `exp(-1 / (time · rate))`.
#[derive(Clone, Copy)]
pub(super) struct Times {
    attack: f64,
    /// The release stage's: the release less the attack, which the attack stage after it adds back.
    release: f64,
    /// With Auto Release, how quickly the slow stage fills and lets go; None without.
    auto: Option<(f64, f64)>,
}

impl Times {
    pub(super) fn new(attack_ms: f64, release_ms: f64, auto: bool, sample_rate: f64) -> Self {
        let coef = |seconds: f64| if seconds * sample_rate < 1.0 { 0.0 } else { (-1.0 / (seconds * sample_rate)).exp() };
        let (attack, release) = (attack_ms / 1000.0, release_ms / 1000.0);
        Self { attack: coef(attack), release: coef(release - attack), auto: auto.then(|| (coef(AUTO_CHARGE), coef(release * AUTO_SLOWER))) }
    }
}

/// How far a compressor turns down, smoothed in dB after the curve: the smooth decoupled peak
/// detector Giannoulis, Massberg and Reiss recommend (JAES 2012). Smoothing what the curve asks for,
/// rather than the level before it, takes as long to come down or back whatever the level and
/// however far it is turned down, starts turning down the moment the level crosses the threshold, and
/// eases off as the knee does. A release stage takes each rise at once and lets go at the release's
/// pace; an attack stage follows it at the attack's, so the gain never turns sharply. With Auto
/// Release a slow stage fills with what it is turned down by while it keeps compressing (as the SSL's
/// second capacitor does) and lets go ten times slower than the release: after a hit the gain comes
/// back at the release's pace, after long compression slower.
#[derive(Default, Clone, Copy)]
pub(super) struct Smooth {
    release: f64,
    slow: f64,
    out: f64,
}

impl Smooth {
    /// Takes how many dB the curve asks to turn down (0 or more) and gives how many to.
    pub(super) fn next(&mut self, asked: f64, times: &Times) -> f64 {
        self.release = asked.max(times.release * self.release + (1.0 - times.release) * asked);
        self.attack(1.0, times)
    }

    /// As `next`, coming down slower for a peak too short to count in full (`lasting`, 0 to 1), and
    /// letting go from where it has come to once nothing asks for more: what a short peak asked for
    /// and didn't get is over with it, and doesn't go on turning down what comes after.
    fn next_lasting(&mut self, asked: f64, lasting: f64, times: &Times) -> f64 {
        let reached = self.release.min(self.out);
        self.release = asked.max(times.release * reached + (1.0 - times.release) * asked);
        self.attack(lasting, times)
    }

    /// The attack stage (with the slow one's release) after the release stage: on its way down it goes
    /// `pace` (0 to 1) as fast as the attack.
    fn attack(&mut self, pace: f64, times: &Times) -> f64 {
        let held = match times.auto {
            Some((charge, slow)) => {
                let (coef, to) = if self.release > self.slow { (charge, self.release.min(self.out).max(self.slow)) } else { (slow, self.release) };
                self.slow = coef * self.slow + (1.0 - coef) * to;
                self.release.max(self.slow)
            }
            None => self.release,
        };
        let step = (1.0 - times.attack) * (held - self.out);
        self.out += if step > 0.0 { step * pace } else { step };
        // Silence leaves the stages dying away for ever: below this, nothing is turned down.
        if self.out < 1e-9 {
            *self = Self::default();
        }
        self.out
    }
}

/// How many dB a level `over_db` above the threshold is turned down by at `ratio`, the knee
/// `knee` dB wide round the threshold.
pub fn reduction_db(over_db: f64, ratio: f64, knee: f64) -> f64 {
    let slope = 1.0 - 1.0 / ratio.max(1.0);
    if knee > 0.0 && over_db.abs() < knee / 2.0 {
        let into = over_db + knee / 2.0;
        -slope * into * into / (2.0 * knee)
    } else if over_db > 0.0 {
        -slope * over_db
    } else {
        0.0
    }
}

/// How many dB a level `over_db` above a threshold (less than 0 under it) is turned down by under it:
/// each dB under it becomes `ratio`. The knee is the first `knee` dB under the threshold, over which the
/// ratio comes in, rather than round it as a compressor's: at a gate's ratios that would turn what is
/// right at the threshold down by tens of dB, and it would let through nothing till well over it.
pub fn expansion_db(over_db: f64, ratio: f64, knee: f64) -> f64 {
    let (slope, under) = (ratio.max(1.0) - 1.0, -over_db.min(0.0));
    -slope * if under < knee { under * under / (2.0 * knee) } else { under - knee / 2.0 }
}

/// Hysteresis: a level that is followed up at once and down only by what it falls further than
/// `width` dB, so one going up and down by less than that moves nothing, wherever it is. What a
/// threshold does to it opens at the threshold and closes `width` under it, and in between, where an
/// expander turns it down by degrees, doesn't flutter either.
pub(super) struct Hysteresis(f64);

impl Default for Hysteresis {
    fn default() -> Self {
        Self(f64::NEG_INFINITY)
    }
}

impl Hysteresis {
    pub(super) fn next(&mut self, level_db: f64, width: f64) -> f64 {
        self.0 = self.0.max(level_db).min(level_db + width);
        self.0
    }
}

/// Holds back what a compressor turns down while it hears it ahead, by its lookahead (at most
/// `lookahead::MOST`): it hears each frame as it comes and lets it out that much later.
pub(super) struct Lookahead<T> {
    frames: Vec<T>,
    write: usize,
    delay: usize,
    /// What it was before it was last set to another, and how far over from it it has gone.
    was: usize,
    crossing: super::snapshot::Crossing,
    /// How many frames have gone in since the last that wasn't silent; none before the first.
    silent: Option<usize>,
}

/// What a Lookahead holds back: a frame, or several that go together.
pub(super) trait Frame: Copy + Default {
    /// What is `share` (0 to 1) of the way from this to `to`.
    fn towards(self, to: Self, share: f64) -> Self;
    fn is_silent(&self) -> bool;
}

impl Frame for f64 {
    fn towards(self, to: Self, share: f64) -> Self {
        self + (to - self) * share
    }

    fn is_silent(&self) -> bool {
        *self == 0.0
    }
}

impl<T: Frame> Frame for [T; 2] {
    fn towards(self, to: Self, share: f64) -> Self {
        std::array::from_fn(|i| self[i].towards(to[i], share))
    }

    fn is_silent(&self) -> bool {
        self.iter().all(T::is_silent)
    }
}

impl<T: Frame> Lookahead<T> {
    pub(super) fn new(sample_rate: f64) -> Self {
        Self::with_room(sample_rate, 0)
    }

    /// Room for the longest lookahead and `extra` samples more.
    fn with_room(sample_rate: f64, extra: usize) -> Self {
        let len = (crate::model::lookahead::MOST as f64 * sample_rate).ceil() as usize + 1 + extra;
        Self { frames: vec![T::default(); len], write: 0, delay: 0, was: 0, crossing: Default::default(), silent: None }
    }

    /// Sets the lookahead from the device's choice; while it plays it goes over to another (see `Crossing`).
    pub(super) fn set(&mut self, choice: f64, sample_rate: f64) {
        self.hold(crate::model::lookahead::samples(choice as f32, sample_rate as f32));
    }

    /// Holds frames back `delay` samples.
    fn hold(&mut self, delay: usize) {
        let delay = delay.min(self.frames.len() - 1);
        if delay != self.delay {
            // With nothing in it that is heard, what comes is late at once.
            if self.silent.is_some_and(|silent| silent <= self.frames.len()) {
                // What is heard: one that hasn't gone over yet is still the one before.
                if !self.crossing.waits() {
                    self.was = self.delay;
                }
                self.crossing = super::snapshot::Crossing::to(delay);
            }
            self.delay = delay;
        }
    }

    /// Takes a frame in and gives back the one from `delay` frames before.
    pub(super) fn pass(&mut self, frame: T) -> T {
        let len = self.frames.len();
        self.silent = if frame.is_silent() { self.silent.map(|silent| silent.saturating_add(1)) } else { Some(0) };
        self.frames[self.write] = frame;
        let back = |delay: usize| self.frames[(self.write + len - delay) % len];
        let mut out = back(self.delay);
        if let Some(over) = self.crossing.next() {
            out = back(self.was).towards(out, over);
        }
        self.write = (self.write + 1) % len;
        out
    }
}

/// Output level in dB of a compressor for an input level, as the editor's transfer curve draws it.
pub fn compressor_curve(input_db: f32, threshold: f32, ratio: f32, makeup: f32, knee: f32) -> f32 {
    input_db + reduction_db((input_db - threshold) as f64, ratio as f64, knee as f64) as f32 + makeup
}

impl Effect for Compressor {
    fn rests(&self, _ctx: &Context, params: &[f32], _samples: &[Option<std::sync::Arc<crate::audio_data::AudioBuffer>>]) -> Option<super::rest::After> {
        Some(super::rest::After::fed(1.0 + 14.0 * param(params, crate::model::compressor::RELEASE, 100.0) / 1000.0))
    }

    fn rested(&mut self, samples: u32) {
        self.makeup.rested(samples);
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        self.process_keyed(ctx, params, buf, None);
    }

    /// Listens to the key if one is sidechained, or to its own input.
    fn process_keyed(&mut self, ctx: &Context, params: &[f32], buf: &mut Block, key: Option<&Block>) {
        use crate::model::compressor as c;
        let sr = ctx.sample_rate as f64;
        let input = peak(buf, ctx.len);
        let mut least = 1f64;
        let auto = param(params, c::AUTO_RELEASE, 0.0).round() as usize == 1;
        let attack = param(params, c::ATTACK, 10.0);
        let times = Times::new(attack, param(params, c::RELEASE, 100.0), auto, sr);
        let now_c = 1.0 - (-1.0 / ((attack / 4000.0).min(NOW) * sr)).exp();
        let rms = param(params, c::DETECT, 0.0).round() as usize == c::RMS;
        let rms_c = 1.0 - (-1.0 / (RMS_WINDOW * sr)).exp();
        self.ears.set(param(params, c::KEY_CUT, 20.0), 20000.0, sr);
        let glide = self.glides.begin(params, ctx.len);
        self.ahead.set(param(params, c::LOOKAHEAD, 0.0), sr);
        let window = (HOLD * sr).round() as u64;
        // Auto measures what comes in (held back as what goes out is) and what goes out before the
        // makeup, afresh once settings that change what it lets out have been changed.
        let auto_makeup = param(params, c::MAKEUP_MODE, 0.0).round() as usize == crate::model::makeup::AUTO;
        if auto_makeup {
            let moved = glide.moved([c::THRESHOLD, c::RATIO, c::ATTACK, c::RELEASE, c::LOOKAHEAD, c::KNEE, c::DETECT, c::KEY_CUT, c::LINK, c::AUTO_RELEASE]);
            self.makeup.settings(moved, ctx.len);
        }
        // The power last heard on each side and what the curve asked for it, which bends while its
        // settings move.
        let mut heard = [(f64::NAN, 0.0); 2];
        let bending = glide.moved([c::THRESHOLD, c::RATIO, c::KNEE]);
        for i in 0..ctx.len {
            let heard_from = key.unwrap_or(&*buf);
            let keys = self.ears.hear([heard_from.l[i] as f64, heard_from.r[i] as f64]);
            let link = (glide.at(c::LINK, i, 100.0) / 100.0).clamp(0.0, 1.0);
            let (threshold, ratio, makeup, knee) = (glide.at(c::THRESHOLD, i, -12.0), glide.at(c::RATIO, i, 4.0).max(1.0), glide.at(c::MAKEUP, i, 0.0), glide.at(c::KNEE, i, 0.0));
            // How far each side's level asks to be turned down, and how far it lasts: its peaks', or
            // its RMS's (whose mean square rises and falls with a low tone's cycles, so it is held as
            // the peaks are).
            let sides: [(f64, f64); 2] = std::array::from_fn(|side| {
                let power = keys[side] * keys[side];
                let follow = |mean: &mut f64, c: f64| {
                    *mean += (power - *mean) * c;
                    if *mean < 1e-20 {
                        *mean = 0.0;
                    }
                    *mean
                };
                let now = follow(&mut self.now[side], now_c);
                let held = self.holds[side].next(if rms { follow(&mut self.rms[side], rms_c) } else { power }, window);
                // A level held stays for many samples, and what it asks for with it.
                if held != heard[side].0 || bending {
                    heard[side] = (held, -reduction_db(10.0 * held.max(1e-12).log10() - threshold, ratio, knee));
                }
                (heard[side].1, (LASTING * now / held.max(1e-12)).min(1.0))
            });
            let louder = if sides[1].0 > sides[0].0 { sides[1] } else { sides[0] };
            let mix = (glide.at(c::MIX, i, 100.0) / 100.0).clamp(0.0, 1.0);
            let frame = self.ahead.pass([buf.l[i] as f64, buf.r[i] as f64]);
            let mut wet = [0f64; 2];
            for side in 0..2 {
                // Each side by its own level, and by the louder's as far as linked: half linked, half
                // the way there in dB.
                let (asked, lasting) = (sides[side].0 + (louder.0 - sides[side].0) * link, sides[side].1 + (louder.1 - sides[side].1) * link);
                let reduction = db_to_gain(-self.smooth[side].next_lasting(asked, lasting, &times));
                least = least.min(reduction);
                wet[side] = frame[side] * reduction;
            }
            let auto = if auto_makeup { self.makeup.next(frame, wet) } else { 1.0 };
            let gain = auto * db_to_gain(makeup) * mix;
            buf.l[i] = (frame[0] * (1.0 - mix) + wet[0] * gain) as f32;
            buf.r[i] = (frame[1] * (1.0 - mix) + wet[1] * gain) as f32;
        }
        let makeup = auto_makeup.then(|| self.makeup.db() as f32);
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: least as f32, makeup, ..Default::default() });
    }
}

/// The highest of the levels given it over the last few samples: steady for a steady tone, whose
/// level a follower would otherwise ride up and down each cycle (turning its gain with the waveform,
/// which bends it), and up at once when something louder comes.
pub(super) struct PeakHold {
    /// The levels that could still be the highest, highest first: (sample, level), each later and lower.
    recent: std::collections::VecDeque<(u64, f64)>,
    sample: u64,
}

/// Long enough to hold through half a cycle of 20 Hz, where a rectified tone peaks again.
pub(super) const HOLD: f64 = 0.025;

/// How long to hold a level heard above `lowest` Hz, in seconds: through half a cycle an octave below
/// it, as what is loud there is still heard through a filter.
pub(super) fn hold_above(lowest: f64) -> f64 {
    (1.0 / lowest).min(HOLD)
}

impl PeakHold {
    /// Room for `HOLD` at `sample_rate`, so it never grows on the audio thread.
    pub(super) fn new(sample_rate: f64) -> Self {
        Self::with_room(sample_rate, 0.0)
    }

    /// Room for `HOLD` and `extra` seconds more.
    pub(super) fn with_room(sample_rate: f64, extra: f64) -> Self {
        Self { recent: std::collections::VecDeque::with_capacity(((HOLD + extra) * sample_rate).ceil() as usize + 2), sample: 0 }
    }

    /// Takes `level` and gives the highest over the last `window` samples, this one's included.
    pub(super) fn next(&mut self, level: f64, window: u64) -> f64 {
        while self.recent.back().is_some_and(|b| b.1 <= level) {
            self.recent.pop_back();
        }
        self.recent.push_back((self.sample, level));
        while self.recent.front().is_some_and(|f| f.0 + window <= self.sample) {
            self.recent.pop_front();
        }
        self.sample += 1;
        self.recent.front().map_or(level, |f| f.1)
    }
}

/// The mean of the last few values given it.
pub(super) struct Mean {
    last: Vec<f64>,
    at: usize,
    sum: f64,
}

impl Mean {
    /// Room for `most` values.
    pub(super) fn new(most: usize) -> Self {
        Self { last: Vec::with_capacity(most), at: 0, sum: 0.0 }
    }

    /// Starts over on the last `count` values, all of them `value`.
    pub(super) fn start(&mut self, count: usize, value: f64) {
        self.last.clear();
        self.last.resize(count, value);
        self.sum = count as f64 * value;
        self.at = 0;
    }

    pub(super) fn next(&mut self, value: f64) -> f64 {
        self.sum += value - self.last[self.at];
        self.last[self.at] = value;
        self.at = (self.at + 1) % self.last.len();
        self.sum / self.last.len() as f64
    }
}

/// The gain one side of the Limiter is turned down to, from how far over the ceiling each sample goes.
///
/// It is down as far as the highest peak within the lookahead asks, and lets go after it. Between the
/// peaks of a low tone it would let go and be pulled down again each time, which bends the tone (at
/// a 100 ms release a 40 Hz one had the rest 36 dB under it, at 20 ms 25). So it waits for the next
/// one, for longer than it has lately been between two peaks asking for about the same, at most
/// `HOLD`. A low tone's gain stands still, a dying one's comes up smoothly, and after a lone hit, or a
/// snare, whose peaks lie close together, it lets go at once.
///
/// It lets go in two stages, the lower of them heard: the first in half the release, the second,
/// which fills while it is turned down, in five times it. A lone hit leaves a short dip; what keeps
/// being turned down stays nearer to one gain rather than coming up and going down at every beat.
struct Held {
    near: PeakHold,
    lately: PeakHold,
    /// How many samples ago a peak last asked for about as much as it is turned down by, and over
    /// how many it looks back for one before letting go.
    since: u64,
    reach: u64,
    first: f64,
    second: f64,
    /// The gain over the lookahead, averaged so it slides down to a peak rather than jumping.
    slide: Mean,
}

/// How the Limiter lets go: the coefficients of its first stage, and of its second as it fills and
/// as it lets go; and `HOLD` in samples.
struct LettingGo {
    first: f64,
    fill: f64,
    second: f64,
    hold: u64,
}

impl LettingGo {
    fn new(release_ms: f64, sample_rate: f64) -> Self {
        let release = release_ms / 1000.0;
        let coef = |seconds: f64| (-1.0 / (seconds * sample_rate).max(1.0)).exp();
        // The second stage at most a second and a half, so a slow release doesn't take ten.
        Self { first: coef(release / 2.0), fill: coef(0.2), second: coef((release * 5.0).min(release.max(1.5))), hold: (HOLD * sample_rate) as u64 }
    }
}

impl Held {
    pub(super) fn new(sample_rate: f64) -> Self {
        let most = (crate::model::lookahead::MOST as f64 * sample_rate).ceil() as usize + 1;
        Self { near: PeakHold::new(sample_rate), lately: PeakHold::new(sample_rate), since: 0, reach: 0, first: 1.0, second: 1.0, slide: Mean::new(most) }
    }

    /// Starts over for a lookahead of `lookahead` samples, its gain at rest.
    fn start(&mut self, lookahead: usize) {
        self.near.recent.clear();
        self.lately.recent.clear();
        (self.since, self.reach, self.first, self.second) = (0, 0, 1.0, 1.0);
        self.slide.start(lookahead + 1, 1.0);
    }

    /// Takes `over`, how many times the ceiling the sound reaches round this sample, and gives the
    /// gain for the one a lookahead ago; `window` samples are the lookahead and those its ends touch.
    fn next(&mut self, over: f64, window: u64, go: &LettingGo) -> f64 {
        let near = self.near.next(over, window);
        // A peak within 2 dB of what it is turned down by is one of the same tone's.
        if near * self.first.min(self.second) >= 0.8 {
            if (1..=go.hold).contains(&self.since) {
                // From one peak to the next, and as much more as the next takes to rise.
                self.reach = ((self.since + window) * 17 / 10).max(self.reach * 9 / 10);
            }
            self.since = 0;
        } else {
            self.since += 1;
        }
        if self.since > go.hold {
            self.reach = 0;
        }
        let lately = self.lately.next(over, self.reach.min(go.hold).max(window));
        // What came lately only keeps the gain from letting go; what is near turns it down.
        let to = (1.0 / near.max(1.0)).min((1.0 / lately.max(1.0)).max(self.first));
        self.first = if to < self.first { to } else { to + go.first * (self.first - to) };
        self.second = if self.first < self.second { self.first + go.fill * (self.second - self.first) } else { 1.0 + go.second * (self.second - 1.0) };
        self.slide.next(self.first.min(self.second)).min(1.0)
    }
}

/// The highest `b` reaches going from `a` to `c`, evenly spaced around it: the top of the parabola
/// through them when it is higher (or lower) than both, else as it is.
fn summit(a: f64, b: f64, c: f64) -> f64 {
    let bend = (2.0 * b - a - c).abs();
    if b.abs() < a.abs().max(c.abs()) || bend < 1e-12 { b.abs() } else { b.abs() + (c - a) * (c - a) / (8.0 * bend) }
}

/// Keeps every peak under its ceiling, between samples too. How high the sound reaches from each
/// sample to the next is found on a copy brought up to as many times the output's rate as the
/// Oversampling setting lets it, and between that copy's samples by the parabola through them (a
/// sample peak alone misses what a converter or a codec makes between them); each side's `Held` turns
/// it down, so the gain slides down to meet a peak (rather than jumping) and is there when the peak
/// comes out, the lookahead (and the copy's own `oversample::DELAY`) later.
pub struct Limiter {
    ahead: Lookahead<[f64; 2]>,
    glides: Glides,
    detect: super::oversample::Interpolator,
    /// The copy's last two samples, for the parabola through them and the next.
    before: [[f64; 2]; 2],
    held: [Held; 2],
    last: Option<super::Probe>,
}

impl Limiter {
    pub(super) fn new(sample_rate: f64) -> Self {
        let mut held = [Held::new(sample_rate), Held::new(sample_rate)];
        held.iter_mut().for_each(|h| h.start(0));
        Self { ahead: Lookahead::with_room(sample_rate, super::oversample::DELAY), glides: Glides::new(), detect: Default::default(), before: [[0.0; 2]; 2], held, last: None }
    }
}

impl Effect for Limiter {
    fn rests(&self, _ctx: &Context, params: &[f32], _samples: &[Option<std::sync::Arc<crate::audio_data::AudioBuffer>>]) -> Option<super::rest::After> {
        Some(super::rest::After::fed(1.0 + 14.0 * param(params, crate::model::limiter::RELEASE, 100.0) / 1000.0))
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        use crate::model::limiter as l;
        let glide = self.glides.begin(params, ctx.len);
        let go = LettingGo::new(param(params, l::RELEASE, 100.0), ctx.sample_rate as f64);
        let lookahead = crate::model::lookahead::samples(param(params, l::LOOKAHEAD, 1.0) as f32, ctx.sample_rate);
        let before = self.ahead.delay;
        self.ahead.hold(lookahead + super::oversample::DELAY);
        if self.ahead.delay != before {
            self.held.iter_mut().for_each(|h| h.start(lookahead));
        }
        let link = (param(params, l::LINK, 100.0) / 100.0).clamp(0.0, 1.0);
        // The lookahead, the sample itself, and the one after a peak that lies between two.
        let window = lookahead as u64 + 2;
        let n = ctx.len;
        let gain: [f64; SLICE] = std::array::from_fn(|i| db_to_gain(glide.at(l::GAIN, i, 0.0)));
        let gained = [&buf.l, &buf.r].map(|side| std::array::from_fn::<f64, SLICE, _>(|i| side[i] as f64 * gain[i]));
        let input = gained[0][..n].iter().chain(&gained[1][..n]).fold(0f64, |m, v| m.max(v.abs())) as f32;
        let f = ctx.oversample.clamp(1, super::oversample::FASTEST);
        self.detect.set(f);
        // Each side's copy, after its last two samples of the block before.
        let mut copy = [[0f64; 2 + SLICE * super::oversample::FASTEST]; 2];
        let [up_l, up_r] = &mut copy;
        self.detect.run([&gained[0][..n], &gained[1][..n]], [&mut up_l[2..2 + n * f], &mut up_r[2..2 + n * f]]);
        for (up, before) in copy.iter_mut().zip(&mut self.before) {
            up[..2].copy_from_slice(before);
            before.copy_from_slice(&up[n * f..n * f + 2]);
        }
        let mut least = 1f64;
        for i in 0..n {
            let frame = [gained[0][i], gained[1][i]];
            // The highest each side reaches from a sample to the next, `oversample::DELAY` samples ago.
            let levels = copy.each_ref().map(|up| {
                let period = &up[i * f..(i + 1) * f + 2];
                let highest = period[2..].iter().fold(0f64, |m, v| m.max(v.abs()));
                if f > 1 { period.windows(3).fold(highest, |m, w| m.max(summit(w[0], w[1], w[2]))) } else { highest }
            });
            let louder = levels[0].max(levels[1]);
            let ceiling = db_to_gain(glide.at(l::CEILING, i, -0.3));
            // Each side held down for its own peaks, and by the louder side as far as linked.
            let g: [f64; 2] = std::array::from_fn(|side| self.held[side].next((levels[side] + (louder - levels[side]) * link) / ceiling, window, &go));
            least = least.min(g[0]).min(g[1]);
            let [left, right] = self.ahead.pass(frame);
            buf.l[i] = (left * g[0]) as f32;
            buf.r[i] = (right * g[1]) as f32;
        }
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: least as f32, ..Default::default() });
    }
}

/// A three-band compressor: each band compresses on its own with its own attack and release, by what
/// it hears between its crossovers (`bands::Ears`), and the sound is turned down in each by shelves
/// that leave it as it was where nothing is (`bands::Shelves`). Each band's level is the highest over
/// half a cycle of the lowest it hears, so a fast release lets go after a cycle rather than within
/// it; how far it is turned down is smoothed after the curve, as the Compressor's is.
pub struct Multiband {
    crossovers: super::bands::Crossovers,
    ears: super::bands::Ears,
    shelves: super::bands::Shelves,
    smooth: [Smooth; 3],
    holds: [PeakHold; 3],
    glides: Glides,
    last: Option<super::Probe>,
    ahead: Lookahead<[f64; 2]>,
    /// With Makeup Mode on Auto, one makeup for all three bands, bringing the sound compressed
    /// (`compressed`: before the bands' Gain, Mix and makeup) back to the loudness of the input: per
    /// band it would undo the change in tone the compression makes.
    makeup: super::makeup::AutoMakeup,
    compressed: super::bands::Shelves,
    /// How far the makeup is in, 0 to 1: it fades in and out as the mode is switched.
    faded: f64,
}

/// How long the Multiband's auto makeup takes to fade in or out when switched, in seconds.
const MAKEUP_FADE: f64 = 0.02;

impl Multiband {
    pub(super) fn new(sample_rate: f64) -> Self {
        Self {
            crossovers: super::bands::Crossovers::new(sample_rate),
            ears: Default::default(),
            shelves: Default::default(),
            smooth: Default::default(),
            holds: std::array::from_fn(|_| PeakHold::new(sample_rate)),
            glides: Glides::new(),
            last: None,
            ahead: Lookahead::new(sample_rate),
            makeup: super::makeup::AutoMakeup::new(sample_rate),
            compressed: Default::default(),
            faded: 0.0,
        }
    }
}

impl Effect for Multiband {
    fn rests(&self, _ctx: &Context, params: &[f32], _samples: &[Option<std::sync::Arc<crate::audio_data::AudioBuffer>>]) -> Option<super::rest::After> {
        use crate::model::multiband as m;
        let slowest = (0..3).map(|b| param(params, m::BAND_BASE + b * m::BAND_PARAMS + m::RELEASE, 200.0)).fold(0.0, f64::max);
        Some(super::rest::After::fed(1.0 + 14.0 * slowest / 1000.0))
    }

    fn rested(&mut self, samples: u32) {
        self.makeup.rested(samples);
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        use crate::model::multiband as mb;
        let sr = ctx.sample_rate as f64;
        let glide = self.glides.begin(params, ctx.len);
        let crossovers_at = |i: usize| {
            let low = glide.at(mb::LOW_CROSS, i, 200.0);
            [low, glide.at(mb::HIGH_CROSS, i, 2500.0).max(low * 1.5)]
        };
        let times: [Times; 3] = std::array::from_fn(|b| Times::new(param(params, mb::band(b, mb::ATTACK), mb::ATTACKS[b] as f64), param(params, mb::band(b, mb::RELEASE), mb::RELEASES[b] as f64), false, sr));
        self.ahead.set(param(params, mb::LOOKAHEAD, 0.0), sr);
        // Auto measures the sound as it comes in (held back as what goes out is) and compressed,
        // afresh once settings that change what the bands let out have been changed.
        let auto_makeup = param(params, mb::MAKEUP_MODE, 0.0).round() as usize == crate::model::makeup::AUTO;
        if auto_makeup {
            // Switched on again, what it measured before may be of other settings.
            let switched = self.faded == 0.0 && self.makeup.db() > 0.0;
            let each_band = (0..3).flat_map(|b| [mb::THRESHOLD, mb::RATIO, mb::ATTACK, mb::RELEASE].map(|f| mb::band(b, f)));
            let moved = glide.moved(each_band.chain([mb::LOW_CROSS, mb::HIGH_CROSS, mb::LOOKAHEAD, mb::KNEE]));
            self.makeup.settings(moved || switched, ctx.len);
        }
        // A gain is worked out sample by sample only while it glides.
        let steady = |index: usize| (!glide.moved([index])).then(|| db_to_gain(glide.at(index, 0, 0.0)));
        let gain = |index: usize, steady: Option<f64>, i: usize| steady.unwrap_or_else(|| db_to_gain(glide.at(index, i, 0.0)));
        let (steady_gains, steady_output) = ([0, 1, 2].map(|b| steady(mb::band(b, mb::GAIN))), steady(mb::OUTPUT));
        let fade = 1.0 / (MAKEUP_FADE * sr);
        let input = peak(buf, ctx.len);
        let mut least = [1f64; 3];
        for start in (0..ctx.len).step_by(STRETCH) {
            let end = (start + STRETCH).min(ctx.len);
            // What the bands hear follows the crossovers a stretch at a time, the shelves a sample at a
            // time.
            let crossovers = crossovers_at(end - 1);
            self.crossovers.ask(crossovers);
            self.ears.follow(&self.crossovers);
            // Half a cycle of the lowest each band hears: 20 Hz for the low band, an octave below
            // its crossover for each above, where it still hears a loud bass.
            let windows = [HOLD, hold_above(crossovers[0]), hold_above(crossovers[1])].map(|s| (s * sr).round() as u64);
            for i in start..end {
                self.crossovers.step();
                let frame = [buf.l[i] as f64, buf.r[i] as f64];
                let heard = self.ears.hear(frame);
                let late = self.ahead.pass(frame);
                let knee = glide.at(mb::KNEE, i, 0.0);
                let mix = (glide.at(mb::MIX, i, 100.0) / 100.0).clamp(0.0, 1.0);
                let mut reductions = [1f64; 3];
                for (b, reduction) in reductions.iter_mut().enumerate() {
                    let level = self.holds[b].next(heard[b], windows[b]);
                    let threshold = glide.at(mb::band(b, mb::THRESHOLD), i, -18.0);
                    let ratio = glide.at(mb::band(b, mb::RATIO), i, 3.0).max(1.0);
                    let asked = -reduction_db(20.0 * level.max(1e-6).log10() - threshold, ratio, knee);
                    *reduction = db_to_gain(-self.smooth[b].next(asked, &times[b]));
                    least[b] = least[b].min(*reduction);
                }
                let made_up = if auto_makeup {
                    self.faded = (self.faded + fade).min(1.0);
                    self.makeup.next(late, self.compressed.turn(late, reductions, &self.crossovers))
                } else if self.faded > 0.0 {
                    self.faded = (self.faded - fade).max(0.0);
                    db_to_gain(self.makeup.db())
                } else {
                    1.0
                };
                let auto = 1.0 + (made_up - 1.0) * self.faded;
                // Each band's compressed sound against its own dry.
                let gains = std::array::from_fn(|b| (1.0 - mix) + reductions[b] * gain(mb::band(b, mb::GAIN), steady_gains[b], i) * auto * mix);
                let [l, r] = self.shelves.turn(late, gains, &self.crossovers);
                let output = gain(mb::OUTPUT, steady_output, i);
                buf.l[i] = (l * output) as f32;
                buf.r[i] = (r * output) as f32;
            }
        }
        let makeup = auto_makeup.then(|| self.makeup.db() as f32);
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: least.iter().copied().fold(1.0, f64::min) as f32, bands: least.map(|g| g as f32), makeup, ..Default::default() });
    }
}

#[cfg(test)]
mod editor_dsp_tests {
    use super::*;

    fn ctx(len: usize) -> Context {
        Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len, tempo: 120.0, playing: true, frame: 0, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 }
    }

    fn level_through(effect: &mut dyn Effect, params: &[f32], hz: f32, amplitude: f32) -> f32 {
        let mut peak_out = 0f32;
        for block in 0..400 {
            let mut buf = Block::default();
            for i in 0..SLICE {
                let t = (block * SLICE + i) as f32 / 48000.0;
                let v = (std::f32::consts::TAU * hz * t).sin() * amplitude;
                (buf.l[i], buf.r[i]) = (v, v);
            }
            effect.process(&ctx(SLICE), params, &mut buf);
            if block > 300 {
                peak_out = peak_out.max(peak(&buf, SLICE));
            }
        }
        peak_out
    }

    fn multiband(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut d = crate::model::Device::create("Multiband", crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    #[test]
    fn compressor_curves_match_their_settings() {
        assert_eq!(compressor_curve(-30.0, -12.0, 4.0, 0.0, 0.0), -30.0);
        assert_eq!(compressor_curve(0.0, -12.0, 4.0, 2.0, 0.0), -12.0 + 3.0 + 2.0);
    }

    #[test]
    fn multiband_passes_quiet_audio_and_compresses_only_the_loud_band() {
        use crate::model::multiband as mb;
        for hz in [80.0, 1000.0, 8000.0] {
            let out = level_through(&mut Multiband::new(48000.0), &multiband(&[]), hz, 0.05);
            assert!((out / 0.05 - 1.0).abs() < 0.2, "{hz} Hz below every threshold comes through: {out}");
        }
        let squash = multiband(&[(mb::band(0, mb::THRESHOLD), -30.0), (mb::band(0, mb::RATIO), 10.0), (mb::band(1, mb::RATIO), 1.0), (mb::band(2, mb::RATIO), 1.0)]);
        let mut fx = Multiband::new(48000.0);
        let bass = level_through(&mut fx, &squash, 80.0, 0.5);
        assert!(bass < 0.25, "the low band is compressed: {bass}");
        assert!(fx.probe().unwrap().bands[0] < 0.5 && fx.probe().unwrap().bands[2] > 0.99, "and only the low band reports reduction");
        let treble = level_through(&mut Multiband::new(48000.0), &squash, 8000.0, 0.5);
        assert!(treble > 0.4, "the highs pass untouched: {treble}");
    }
}

#[cfg(test)]
mod lookahead_tests {
    use super::*;
    use crate::model::{Device, Uid, compressor as c, multiband as mb};

    fn ctx() -> Context {
        Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: true, frame: 0, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 }
    }

    fn values(name: &str, edits: &[(usize, f32)]) -> Vec<f32> {
        let mut d = Device::create(name, Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// Runs `fx` over `input` (one side; the other the same) a block at a time.
    fn run(fx: &mut dyn Effect, params: &[f32], input: &[f32]) -> Vec<f32> {
        run_at(4, fx, params, input)
    }

    /// The same with the settings letting devices oversample `oversample` times.
    fn run_at(oversample: usize, fx: &mut dyn Effect, params: &[f32], input: &[f32]) -> Vec<f32> {
        let mut out = Vec::new();
        for chunk in input.chunks(SLICE) {
            let mut block = Block::default();
            block.l[..chunk.len()].copy_from_slice(chunk);
            block.r[..chunk.len()].copy_from_slice(chunk);
            fx.process(&Context { oversample, ..ctx() }, params, &mut block);
            out.extend_from_slice(&block.l[..chunk.len()]);
        }
        out
    }

    #[test]
    fn a_compressor_looking_ahead_lets_its_input_out_that_much_later() {
        // 10 ms at 48 kHz, quiet enough not to be turned down.
        let params = values("Compressor", &[(c::LOOKAHEAD, 3.0)]);
        let input: Vec<f32> = (0..2048).map(|i| if i == 100 { 0.1 } else { 0.0 }).collect();
        let out = run(&mut Compressor::new(48000.0), &params, &input);
        assert_eq!(out.iter().position(|x| x.abs() > 1e-6), Some(580));
        assert!((out[580] - 0.1).abs() < 1e-6);
        let params = values("Multiband", &[(mb::LOOKAHEAD, 3.0)]);
        let out = run(&mut Multiband::new(48000.0), &params, &input);
        assert!(out[..580].iter().all(|x| x.abs() < 1e-6), "the multiband too, every band");
        assert!(out[580..].iter().any(|x| x.abs() > 1e-3));
    }

    #[test]
    fn a_limiter_keeps_every_peak_under_its_ceiling() {
        use crate::model::limiter as l;
        // Bursts of a loud sine out of silence, the first sample of each at its peak.
        let input: Vec<f32> = (0..24000)
            .map(|i| {
                let burst = (i / 3000) % 2 == 1;
                if burst { 3.0 * (std::f32::consts::TAU * 220.0 * (i % 3000) as f32 / 48000.0).cos() } else { 0.01 }
            })
            .collect();
        for ahead in [0.0, 1.0, 2.0, 3.0] {
            let params = values("Limiter", &[(l::GAIN, 6.0), (l::CEILING, -1.0), (l::LOOKAHEAD, ahead)]);
            let out = run(&mut Limiter::new(48000.0), &params, &input);
            let most = out.iter().fold(0f32, |m, x| m.max(x.abs()));
            assert!(most <= db_to_gain(-1.0) as f32 + 1e-4, "lookahead {ahead}: a peak of {most} got past");
            // A burst's sudden start overshoots between its samples, which it turns down too.
            assert!(most > db_to_gain(-1.0) as f32 * 0.9, "and it limits to the ceiling, not far below: {most}");
        }
        let params = values("Limiter", &[]);
        let quiet: Vec<f32> = (0..1024).map(|i| if i == 100 { 0.1 } else { 0.0 }).collect();
        let out = run(&mut Limiter::new(48000.0), &params, &quiet);
        let late = 48 + super::super::oversample::DELAY;
        assert_eq!(out.iter().position(|x| x.abs() > 1e-6), Some(100 + late), "under its ceiling it passes, 1 ms late and as long as finding peaks between samples takes");
        assert!((out[100 + late] - 0.1).abs() < 1e-6);
        assert_eq!(Device::create("Limiter", Uid(1)).unwrap().builtin_latency(48000.0), late as u32, "and says so");
    }

    #[test]
    fn a_limiter_keeps_peaks_between_samples_under_its_ceiling() {
        use crate::model::limiter as l;
        // A tone at a quarter of the rate whose samples fall either side of its peaks, which lie
        // 3 dB above them: by its samples alone, it let them out 2.9 dB over.
        let input: Vec<f32> = (0..32768).map(|i| 0.9 * (std::f32::consts::FRAC_PI_2 * i as f32 + std::f32::consts::FRAC_PI_4).sin()).collect();
        let out = run_at(4, &mut Limiter::new(48000.0), &values("Limiter", &[(l::GAIN, 6.0), (l::CEILING, -0.3)]), &input);
        let peak = 20.0 * super::super::measure::true_peak(&out[out.len() - 8192..]).log10();
        assert!(peak < -0.2, "{peak:.2} dBTP");
        assert!(peak > -0.6, "and not much under: {peak:.2} dBTP");
    }

    #[test]
    fn looking_ahead_a_compressor_is_down_before_a_hit_arrives() {
        // A hit out of silence, fast attack and a hard ratio: without lookahead its first moments get
        // through before the compressor reacts.
        let edits = |ahead: f32| values("Compressor", &[(c::THRESHOLD, -20.0), (c::RATIO, 20.0), (c::ATTACK, 1.0), (c::LOOKAHEAD, ahead)]);
        let input: Vec<f32> = (0..4800).map(|i| if i >= 1000 { 1.0 } else { 0.0 }).collect();
        let late = |ahead: f32| {
            let out = run(&mut Compressor::new(48000.0), &edits(ahead), &input);
            let start = 1000 + crate::model::lookahead::samples(ahead, 48000.0);
            out[start..start + 48].iter().copied().fold(0f32, f32::max)
        };
        let (now, ahead) = (late(0.0), late(2.0));
        assert!(now > 0.5, "with no lookahead the hit's start gets through: {now}");
        assert!(ahead < now * 0.5, "5 ms ahead it is turned down as it arrives: {ahead} against {now}");
    }
}

#[cfg(test)]
mod dynamics_tests {
    use super::*;
    use super::super::dsp::{Processor, create, white};
    use crate::model::{Device, Uid, compressor as c, makeup, multiband as mb};

    const RATE: f64 = 48000.0;

    fn values(name: &str, edits: &[(usize, f32)]) -> Vec<f32> {
        let mut d = Device::create(name, Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// `left` and `right` through `fx`, a block at a time.
    fn run_stereo(fx: &mut dyn Effect, params: &[f32], left: &[f32], right: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let (mut l, mut r) = (Vec::new(), Vec::new());
        for (a, b) in left.chunks(SLICE).zip(right.chunks(SLICE)) {
            let mut block = Block::default();
            block.l[..a.len()].copy_from_slice(a);
            block.r[..b.len()].copy_from_slice(b);
            let ctx = Context { sample_rate: RATE as f32, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: a.len(), tempo: 120.0, playing: true, frame: 0, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            fx.process(&ctx, params, &mut block);
            l.extend_from_slice(&block.l[..a.len()]);
            r.extend_from_slice(&block.r[..b.len()]);
        }
        (l, r)
    }

    fn run(fx: &mut dyn Effect, params: &[f32], input: &[f32]) -> Vec<f32> {
        run_stereo(fx, params, input, input).0
    }

    fn tone(hz: f64, amplitude: f64, seconds: f64) -> Vec<f32> {
        (0..(seconds * RATE) as usize).map(|i| (amplitude * (std::f64::consts::TAU * hz * i as f64 / RATE).sin()) as f32).collect()
    }

    /// The amplitude of `hz` in `x` (which starts at sample `from` of a tone that started at 0), and
    /// what is left besides it against it, in dB: by least squares on a sine and a cosine.
    fn fit(x: &[f32], hz: f64, from: usize) -> (f64, f64) {
        let wave = |i: usize| (std::f64::consts::TAU * hz * (from + i) as f64 / RATE).sin_cos();
        let (mut s, mut c, mut ss, mut cc, mut sc) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for (i, v) in x.iter().enumerate() {
            let (sn, cs) = wave(i);
            (s, c, ss, cc, sc) = (s + *v as f64 * sn, c + *v as f64 * cs, ss + sn * sn, cc + cs * cs, sc + sn * cs);
        }
        let det = ss * cc - sc * sc;
        let (a, b) = ((s * cc - c * sc) / det, (c * ss - s * sc) / det);
        let left = x.iter().enumerate().map(|(i, v)| { let (sn, cs) = wave(i); (*v as f64 - a * sn - b * cs).powi(2) }).sum::<f64>() / x.len() as f64;
        let amplitude = (a * a + b * b).sqrt();
        (amplitude, 10.0 * (left / (amplitude * amplitude / 2.0)).max(1e-30).log10())
    }

    #[test]
    fn the_compressor_follows_its_curve_on_steady_tones() {
        // Threshold −20 dB, 4:1, a 1 kHz tone from −60 to 0 dB: what comes out is what the curve
        // (Giannoulis et al.'s, knee and all) says, within 0.1 dB. It was so before as well.
        for knee in [0.0, 12.0] {
            let params = values("Compressor", &[(c::THRESHOLD, -20.0), (c::RATIO, 4.0), (c::KNEE, knee), (c::ATTACK, 1.0), (c::RELEASE, 50.0)]);
            for db in (-60..=0).step_by(3).map(|d| d as f64) {
                let out = run(&mut Compressor::new(RATE), &params, &tone(1000.0, db_to_gain(db), 0.5));
                let (amplitude, _) = fit(&out[12000..], 1000.0, 12000);
                let want = compressor_curve(db as f32, -20.0, 4.0, 0.0, knee) as f64;
                assert!((20.0 * amplitude.log10() - want).abs() < 0.1, "knee {knee}: {db} dB in, {:.2} out against {want:.2}", 20.0 * amplitude.log10());
            }
        }
    }

    #[test]
    fn linked_sides_are_turned_down_together_and_unlinked_each_by_its_own() {
        let quiet = |link: f32| {
            let params = values("Compressor", &[(c::THRESHOLD, -20.0), (c::RATIO, 10.0), (c::LINK, link)]);
            let (_, r) = run_stereo(&mut Compressor::new(RATE), &params, &tone(1000.0, 0.9, 0.5), &tone(1000.0, 0.05, 0.5));
            20.0 * (fit(&r[12000..], 1000.0, 12000).0 / 0.05).log10()
        };
        assert!(quiet(0.0).abs() < 0.01, "unlinked, the quiet side passes: {:.2} dB", quiet(0.0));
        assert!(quiet(100.0) < -15.0, "linked, it is held down with the loud one: {:.2} dB", quiet(100.0));
        // Partly linked, as far of the way in dB: a quarter linked went 44% of the way, half linked
        // 71%, when it was the levels, not the reductions, that were linked.
        for link in [25.0, 50.0, 75.0] {
            let way = quiet(link) / quiet(100.0);
            assert!((way - link as f64 / 100.0).abs() < 0.01, "{link}% linked goes {:.0}% of the way", way * 100.0);
        }
    }

    /// A fresh `name`, as the engine makes it.
    fn effect(name: &str) -> Box<dyn Effect> {
        match create(name, RATE as f32) {
            Some(Processor::Effect(e)) => e,
            _ => unreachable!(),
        }
    }

    /// `input` (both sides) through `fx` a block at a time, `params` from the sample each starts
    /// at; with the auto makeup the probe shows after each block, in dB (none in Manual).
    fn run_probed(fx: &mut dyn Effect, params: &[(usize, Vec<f32>)], input: &[f32]) -> (Vec<f32>, Vec<Option<f64>>) {
        let (mut out, mut makeup) = (Vec::with_capacity(input.len()), Vec::new());
        for (k, chunk) in input.chunks(SLICE).enumerate() {
            let at = params.iter().rev().find(|(from, _)| *from <= k * SLICE).unwrap_or(&params[0]);
            out.extend(run(fx, &at.1, chunk));
            makeup.push(fx.probe().and_then(|p| p.makeup).map(|m| m as f64));
        }
        (out, makeup)
    }

    #[test]
    fn the_latency_a_compressor_reports_is_how_late_it_is() {
        // At every lookahead, with the makeup by hand and in Auto: two seconds of pink noise turned
        // down well over 10 dB (so Auto makes up as much), half a second of silence, then a click
        // under the threshold. The click comes out exactly as late as the device says it is, and in
        // Auto as much louder than in Manual as the makeup the probe shows: the makeup is found from
        // what has already gone out, so it holds nothing back and adds no latency.
        for name in ["Compressor", "Multiband"] {
            for choice in 0..crate::model::lookahead::CHOICES.len() {
                let mut tails = Vec::new();
                for mode in [makeup::MANUAL, makeup::AUTO] {
                    let mut device = Device::create(name, Uid(1)).unwrap();
                    let mut edits = vec![(device.latency_params()[0], choice as f32)];
                    if name == "Compressor" {
                        edits.extend([(c::THRESHOLD, -36.0), (c::RATIO, 8.0), (c::RELEASE, 10.0), (c::MAKEUP_MODE, mode as f32)]);
                    } else {
                        edits.extend((0..3).flat_map(|b| [(mb::band(b, mb::THRESHOLD), -40.0), (mb::band(b, mb::RATIO), 8.0), (mb::band(b, mb::RELEASE), 10.0)]));
                        edits.push((mb::MAKEUP_MODE, mode as f32));
                    }
                    for (i, v) in &edits {
                        device.params[*i].value = device.params[*i].normalize(*v);
                    }
                    let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
                    let mut input = pink(-12.0, 2.0, 1);
                    input.resize(input.len() + RATE as usize / 2, 0.0);
                    let at = input.len() + 100;
                    input.resize(input.len() + 2048, 0.0);
                    input[at] = 0.01;
                    let (out, makeup) = run_probed(&mut *effect(name), &[(0, params)], &input);
                    let tail = &out[at - 100..];
                    // The Multiband's shelves smear the click where its bands are turned down apart.
                    let first = if name == "Compressor" { tail.iter().enumerate().fold((0, 0f32), |m, (i, v)| if v.abs() > m.1 { (i, v.abs()) } else { m }).0 } else { tail.iter().position(|v| v.abs() > 1e-6).unwrap() };
                    let late = first - 100;
                    assert_eq!(late as u32, device.builtin_latency(RATE as f32), "{name} lookahead {}, makeup {}", crate::model::lookahead::CHOICES[choice], makeup::MODES[mode]);
                    let (loudest, peak) = tail.iter().enumerate().fold((0, 0f64), |m, (i, v)| if v.abs() as f64 > m.1 { (i, v.abs() as f64) } else { m });
                    tails.push((peak, makeup[(at - 100 + loudest) / SLICE]));
                }
                let made_up = tails[1].1.unwrap();
                let louder = 20.0 * (tails[1].0 / tails[0].0).log10();
                assert!(made_up > 10.0, "{name}: Auto makes up for the noise turned down: {made_up:.2} dB");
                assert!((louder - made_up).abs() < 0.01, "{name}: the click is made up by {louder:.3} dB, the probe says {made_up:.3}");
            }
        }
    }

    /// `seconds` of pink noise (Kellet's filter on white) at an RMS of `db` dBFS.
    fn pink(db: f64, seconds: f64, seed: u32) -> Vec<f32> {
        let mut state = seed.wrapping_mul(2654435761) | 1;
        let mut b = [0f64; 7];
        let raw: Vec<f64> = (0..(seconds * RATE) as usize)
            .map(|_| {
                let w = white(&mut state);
                b[0] = 0.99886 * b[0] + w * 0.0555179;
                b[1] = 0.99332 * b[1] + w * 0.0750759;
                b[2] = 0.96900 * b[2] + w * 0.1538520;
                b[3] = 0.86650 * b[3] + w * 0.3104856;
                b[4] = 0.55000 * b[4] + w * 0.5329522;
                b[5] = -0.7616 * b[5] - w * 0.0168980;
                let y = b[..6].iter().sum::<f64>() + b[6] + w * 0.5362;
                b[6] = w * 0.115926;
                y
            })
            .collect();
        let rms = (raw.iter().map(|x| x * x).sum::<f64>() / raw.len() as f64).sqrt();
        raw.iter().map(|x| (x / rms * db_to_gain(db)) as f32).collect()
    }

    /// `seconds` of a drum loop at 120 bpm peaking at `db` dBFS: a kick on every beat, a snare on
    /// two and four, a hat between.
    fn drums(db: f64, seconds: f64) -> Vec<f32> {
        let beat = (0.5 * RATE) as usize;
        let mut state = 7u32;
        let raw: Vec<f64> = (0..(seconds * RATE) as usize)
            .map(|i| {
                let t = (i % beat) as f64 / RATE;
                let off = ((i + beat / 2) % beat) as f64 / RATE;
                let noise = white(&mut state);
                let kick = (std::f64::consts::TAU * (50.0 * t + 70.0 * 0.03 * (1.0 - (-t / 0.03).exp()))).sin() * (-t / 0.15).exp();
                let snare = if (i / beat) % 2 == 1 { (0.6 * noise + 0.4 * (std::f64::consts::TAU * 180.0 * t).sin()) * (-t / 0.08).exp() * 0.6 } else { 0.0 };
                kick + snare + noise * (-off / 0.02).exp() * 0.25
            })
            .collect();
        let most = raw.iter().fold(0f64, |m, x| m.max(x.abs()));
        raw.iter().map(|x| (x / most * db_to_gain(db)) as f32).collect()
    }

    /// The settings Auto is measured at on each device, light to heavy.
    fn auto_settings() -> Vec<(&'static str, &'static str, Vec<f32>)> {
        let auto = makeup::AUTO as f32;
        let bands = |threshold: f32, ratio: f32| (0..3).flat_map(move |b| [(mb::band(b, mb::THRESHOLD), threshold), (mb::band(b, mb::RATIO), ratio)]).chain([(mb::MAKEUP_MODE, auto)]).collect::<Vec<_>>();
        vec![
            ("Compressor", "-20 dB 4:1", values("Compressor", &[(c::THRESHOLD, -20.0), (c::RATIO, 4.0), (c::MAKEUP_MODE, auto)])),
            ("Compressor", "-30 dB 8:1 fast", values("Compressor", &[(c::THRESHOLD, -30.0), (c::RATIO, 8.0), (c::ATTACK, 1.0), (c::RELEASE, 50.0), (c::MAKEUP_MODE, auto)])),
            ("Compressor", "-12 dB 2:1 RMS knee", values("Compressor", &[(c::THRESHOLD, -12.0), (c::RATIO, 2.0), (c::KNEE, 12.0), (c::DETECT, c::RMS as f32), (c::AUTO_RELEASE, 1.0), (c::MAKEUP_MODE, auto)])),
            ("Multiband", "-18 dB 3:1", values("Multiband", &bands(-18.0, 3.0))),
            ("Multiband", "-30 dB 6:1", values("Multiband", &bands(-30.0, 6.0))),
        ]
    }

    #[test]
    fn auto_makeup_holds_through_silence_and_quiet_passages() {
        // Drums at −3 dBFS for 8 s, then 20 s of silence, then 5 s of them 40 dB down (under the
        // relative gate): the makeup stays where the loud passage left it, and never rises.
        // Measured: it moves 0.03 dB at most after the passage, as its glide finishes.
        for (name, label, params) in auto_settings() {
            let mut input = drums(-3.0, 8.0);
            input.resize(input.len() + (20.0 * RATE) as usize, 0.0);
            input.extend(drums(-43.0, 5.0));
            let (out, makeup) = run_probed(&mut *effect(name), &[(0, params)], &input);
            let end = (8.0 * RATE) as usize / SLICE - 1;
            let left = makeup[end].unwrap();
            let after: Vec<f64> = makeup[end..].iter().map(|m| m.unwrap()).collect();
            let most = after.iter().fold(f64::MIN, |m, v| m.max(*v));
            let least = after.iter().fold(f64::MAX, |m, v| m.min(*v));
            println!("{name} {label}: {left:.3} dB at the end, then {least:.3} to {most:.3}");
            assert!(left > 0.5, "{name} {label}: it made up something: {left:.2} dB");
            assert!(most - left < 0.05 && left - least < 0.05, "{name} {label}: held at {left:.3} dB, went {least:.3} to {most:.3}");
            // The Multiband's filters die away below the smallest normal number in silence; the
            // render thread treats those as zero.
            assert!(out.iter().all(|v| v.is_finite() && (name == "Multiband" || *v == 0.0 || v.abs() >= f32::MIN_POSITIVE)), "every sample finite and normal");
        }
    }

    #[test]
    fn silence_and_the_furthest_settings_leave_nothing_odd() {
        // A loud burst, then a minute of silence, at the settings' ends: the output stays finite and
        // nothing is left dying away below the smallest normal number.
        let extremes = [
            values("Compressor", &[(c::THRESHOLD, -60.0), (c::RATIO, 20.0), (c::ATTACK, 0.1), (c::RELEASE, 10.0), (c::KNEE, 24.0), (c::MAKEUP, 24.0), (c::MAKEUP_MODE, makeup::AUTO as f32), (c::AUTO_RELEASE, 1.0), (c::DETECT, 1.0), (c::KEY_CUT, 1000.0)]),
            values("Compressor", &[(c::THRESHOLD, 0.0), (c::RATIO, 1.0), (c::ATTACK, 100.0), (c::RELEASE, 1000.0), (c::LINK, 0.0)]),
        ];
        for params in &extremes {
            let mut fx = Compressor::new(RATE);
            let mut input = tone(50.0, 1.0, 0.2);
            input.resize((60.0 * RATE) as usize, 0.0);
            let out = run(&mut fx, params, &input);
            assert!(out.iter().all(|v| v.is_finite() && (*v == 0.0 || v.abs() >= f32::MIN_POSITIVE)), "every sample finite and normal");
            assert!(fx.smooth.iter().all(|s| s.out == 0.0 && s.release == 0.0 && s.slow == 0.0) && fx.rms.iter().all(|r| *r == 0.0), "settled to nothing");
        }
        let mut edits: Vec<(usize, f32)> = vec![(mb::LOW_CROSS, 40.0), (mb::HIGH_CROSS, 12000.0), (mb::KNEE, 24.0), (mb::MAKEUP_MODE, makeup::AUTO as f32)];
        for b in 0..3 {
            edits.extend([(mb::band(b, mb::THRESHOLD), -60.0), (mb::band(b, mb::RATIO), 20.0), (mb::band(b, mb::ATTACK), 0.1), (mb::band(b, mb::RELEASE), 10.0), (mb::band(b, mb::GAIN), 18.0)]);
        }
        let mut fx = Multiband::new(RATE);
        let mut input = tone(50.0, 1.0, 0.2);
        input.resize((20.0 * RATE) as usize, 0.0);
        let out = run(&mut fx, &values("Multiband", &edits), &input);
        assert!(out.iter().all(|v| v.is_finite()), "the multiband's output is finite");
        assert!(fx.smooth.iter().all(|s| s.out == 0.0), "and its bands settled to nothing");
    }

    #[test]
    fn where_nothing_is_turned_down_the_multiband_passes_a_sound_as_it_was() {
        // Drums at −3 dBFS at 1:1, to the bit, at any Mix and while the crossovers sweep. Parted by
        // Linkwitz-Riley crossovers and added up again they peaked 2.4 dB higher, 100 Hz 2.8 ms late,
        // turned over at both crossovers (so beside their dry in a parallel chain they lost 1.8 dB),
        // and a crossover sweeping 3 octaves 8 times a second left sidebands 54 dB under a tone.
        let input = drums(-3.0, 2.0);
        for mix in [100.0, 50.0] {
            let mut fx = Multiband::new(RATE);
            for (k, block) in input.chunks(SLICE).enumerate() {
                let sway = (std::f64::consts::TAU * 8.0 * (k * SLICE) as f64 / RATE).sin() as f32;
                let mut edits = vec![(mb::LOW_CROSS, 200.0 * 2f32.powf(sway)), (mb::HIGH_CROSS, 3000.0 * 2f32.powf(-sway)), (mb::MIX, mix)];
                edits.extend((0..3).map(|b| (mb::band(b, mb::RATIO), 1.0)));
                assert_eq!(run(&mut fx, &values("Multiband", &edits), block), block, "block {k} at {mix}%");
            }
        }
    }

    #[test]
    fn switching_the_multibands_makeup_mode_does_not_click() {
        // A tone turned down and made up by over 10 dB, Auto off after 4 s and on again after 8: how
        // sharply the wave bends there against its own bends. It jumped the whole makeup in a sample,
        // over a thousand times as sharply.
        let mode = |auto: usize| values("Multiband", &[(mb::band(1, mb::THRESHOLD), -30.0), (mb::band(1, mb::RATIO), 4.0), (mb::MAKEUP_MODE, auto as f32)]);
        let input = tone(700.0, 0.5, 12.0);
        let second = RATE as usize;
        let mut fx = Multiband::new(RATE);
        let (out, makeup) = run_probed(&mut fx, &[(0, mode(makeup::AUTO)), (4 * second, mode(makeup::MANUAL)), (8 * second, mode(makeup::AUTO))], &input);
        assert!(makeup[4 * second / SLICE - 1].unwrap() > 10.0, "it made up a good deal");
        let bend = |range: std::ops::Range<usize>| out[range].windows(3).fold(0f32, |m, w| m.max((w[0] - 2.0 * w[1] + w[2]).abs()));
        let own = bend(3 * second..4 * second - 8);
        for at in [4 * second, 8 * second] {
            assert!(bend(at - 8..at + 4800) < own * 1.2, "at {at}: {:.1} times its own", bend(at - 8..at + 4800) / own);
        }
    }

    #[test]
    fn the_multibands_parameters_are_where_its_names_say() {
        let device = Device::create("Multiband", Uid(1)).unwrap();
        for (b, band) in mb::BANDS.iter().enumerate() {
            for (field, name) in [(mb::THRESHOLD, "Threshold"), (mb::RATIO, "Ratio"), (mb::ATTACK, "Attack"), (mb::RELEASE, "Release"), (mb::GAIN, "Gain")] {
                assert_eq!(device.params[mb::band(b, field)].name, format!("{band} {name}"));
            }
        }
        for (index, name) in [(mb::OUTPUT, "Output"), (mb::MAKEUP_MODE, "Makeup Mode"), (mb::LOOKAHEAD, "Lookahead"), (mb::KNEE, "Knee"), (mb::MIX, "Mix")] {
            assert_eq!(device.params[index].name, name);
        }
        let device = Device::create("Compressor", Uid(1)).unwrap();
        for (index, name) in [(c::MAKEUP, "Makeup"), (c::MAKEUP_MODE, "Makeup Mode"), (c::LOOKAHEAD, "Lookahead"), (c::KNEE, "Knee"), (c::DETECT, "Detect"), (c::KEY_CUT, "Key Cut"), (c::MIX, "Mix"), (c::LINK, "Link"), (c::AUTO_RELEASE, "Auto Release")] {
            assert_eq!(device.params[index].name, name);
        }
    }
}
