//! What the instruments that play each note on a voice of its own share: which voice takes a note and
//! which goes back to the key still held (`Keys`), what a voice plays (`Note`: its pitch gliding on,
//! its expression coming to it), envelopes, each note's own LFO and drift, the voices of a unison, and
//! values that glide from one stretch of samples to the next.

use std::f64::consts::{PI, TAU};

use super::dsp::{Expression, ExpressionKind, NoteOn};
use crate::model::poly;

/// How long a taken voice takes to fade out, in seconds.
pub const STEAL_FADE: f64 = 0.005;
/// The shortest a note's release gets, in milliseconds: at none it was cut off wherever its wave was,
/// with a click.
pub const LEAST_RELEASE: f64 = 2.0;
/// What moves a voice (the knobs, its LFOs, envelopes and expression) is worked out this many output
/// samples apart, and glides from each to the next.
pub const STRETCH: usize = 16;
/// The most voices a unison has.
pub const UNISON: usize = poly::MOST_UNISON;
/// The most held keys an instrument playing one note at a time, or an arpeggiator, remembers.
pub const HELD: usize = 64;

/// A value gliding to where it is asked to be, a sample at a time.
#[derive(Clone, Copy, Default)]
pub struct Ramp {
    pub at: f64,
    pub step: f64,
}

impl Ramp {
    /// To reach `to` in `samples`, or, with none given, there at once.
    pub fn aim(&mut self, to: f64, samples: Option<usize>) {
        match samples {
            Some(n) => self.step = (to - self.at) / n as f64,
            None => *self = Self { at: to, step: 0.0 },
        }
    }

    pub fn next(&mut self) -> f64 {
        self.at += self.step;
        self.at
    }

    /// The way to `to` over `samples` (or all at once), for a stretch to be worked out by; it is there
    /// itself then.
    pub fn stretch(&mut self, to: f64, samples: Option<usize>) -> Self {
        self.aim(to, samples);
        std::mem::replace(self, Self { at: to, step: 0.0 })
    }
}

/// An envelope: over three stages from wherever it was, holding where the last goes to while the note
/// is held, and let go over a fourth.
#[derive(Clone, Copy, Default)]
pub struct Envelope {
    level: f64,
    stage: u8,
    /// Output samples into the stage, and the level it started from.
    t: f64,
    from: f64,
}

/// A stage of an envelope: how long it takes, in output samples, where it goes and how it gets there.
#[derive(Clone, Copy)]
struct Stage {
    time: f64,
    to: f64,
    way: Way,
}

/// How a stage gets from where it starts to where it goes.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// Bent by the envelope's curve: a rise by a power of it, a fall as an exponential.
    Rise,
    Fall,
    Straight,
    /// In points (0 to 1, each twelfth twice as loud): a fall straight, which is as many decibels each
    /// moment; a rise as a DX7's, quick at first and ever slower toward a place past the top.
    Points,
    /// The same, its time that of a fall all the way from the top: sooner there from lower.
    Drop,
}

/// An envelope's settings.
#[derive(Clone, Copy)]
pub struct EnvShape {
    stages: [Stage; 3],
    release: Stage,
    /// How its curve bends it: the power its rise takes, and how many times over its fall is an e-th.
    rise: f64,
    fall: f64,
    looping: bool,
}

impl EnvShape {
    /// Up over the attack, held, down to the sustain over the decay (all in output samples), and let go
    /// over the release; the attack and decay repeating while the note is held if it loops. Bent by
    /// `curve`: a rise toward a fast start below zero, a slow one above; a fall an exponential (60 dB
    /// down, as a decay was) at no curve, steeper above zero and nearer a straight line below.
    pub fn new(attack: f64, hold: f64, decay: f64, sustain: f64, release: f64, curve: f64, looping: bool) -> Self {
        let stage = |time, to, way| Stage { time, to, way };
        Self { stages: [stage(attack, 1.0, Way::Rise), stage(hold, 1.0, Way::Straight), stage(decay, sustain, Way::Fall)], release: stage(release, 0.0, Way::Fall), rise: 2f64.powf(2.0 * curve), fall: 6.9 * 2f64.powf(1.5 * curve), looping }
    }

    /// Through three levels in as many times, and let go to a fourth: in points of loudness (0 to 1,
    /// see `Way::Points`), the last time that of a fall all the way from the top.
    pub fn points(times: [f64; 4], levels: [f64; 4]) -> Self {
        let mut shape = Self::even(times, levels);
        shape.stages.iter_mut().for_each(|s| s.way = Way::Points);
        shape.release.way = Way::Drop;
        shape
    }

    /// The same in straight lines, for what may go either way of nothing.
    pub fn even(times: [f64; 4], levels: [f64; 4]) -> Self {
        let stage = |k: usize| Stage { time: times[k], to: levels[k], way: Way::Straight };
        Self { stages: [stage(0), stage(1), stage(2)], release: stage(3), rise: 1.0, fall: 1.0, looping: false }
    }

    /// The same, let go over `release`.
    pub fn releasing(mut self, release: f64) -> Self {
        self.release.time = release;
        self
    }

    /// A rise from 0 to 1 over `x` (0 to 1).
    fn rise(&self, x: f64) -> f64 {
        if self.rise == 1.0 { x } else { x.powf(self.rise) }
    }

    /// A fall from 1 to 0 over `x`.
    fn fall(&self, x: f64) -> f64 {
        let floor = (-self.fall).exp();
        ((-self.fall * x).exp() - floor) / (1.0 - floor)
    }

    /// Where `stage` is, `x` of the way through, from `from`.
    fn at(&self, stage: &Stage, from: f64, x: f64) -> f64 {
        let to = stage.to;
        match stage.way {
            Way::Rise => from + (to - from) * self.rise(x),
            Way::Fall => to + (from - to) * self.fall(x),
            Way::Points | Way::Drop if to > from => {
                let start = from.max(FIRST).min(to);
                PAST_TOP - (PAST_TOP - start) * ((PAST_TOP - to) / (PAST_TOP - start)).powf(x)
            }
            _ => from + (to - from) * x,
        }
    }
}

/// Where a DX7's attack heads, a sixth past the top, and where it starts at once, 50 dB down: its chip
/// steps by what is left to there.
const PAST_TOP: f64 = 1.16;
const FIRST: f64 = 0.336;

impl Envelope {
    /// One not started, at `level`.
    pub fn at(level: f64) -> Self {
        Self { level, from: level, ..Self::default() }
    }

    pub fn start(&mut self) {
        self.stage = 1;
        self.t = 0.0;
        self.from = self.level;
    }

    pub fn release(&mut self) {
        if self.stage != 0 && self.stage != 5 {
            self.stage = 5;
            self.t = 0.0;
            self.from = self.level;
        }
    }

    pub fn level(&self) -> f64 {
        self.level
    }

    /// Whether it has run out, or hasn't started.
    pub fn over(&self) -> bool {
        self.stage == 0
    }

    /// On by `by` output samples (a part of one, or a stretch of them), through every stage that ends
    /// within them.
    pub fn advance(&mut self, s: &EnvShape, by: f64) -> f64 {
        self.t += by;
        let stage = loop {
            let stage = match self.stage {
                k @ 1..=3 => &s.stages[k as usize - 1],
                5 => &s.release,
                _ => break None,
            };
            let length = if stage.way == Way::Drop && stage.to <= self.from { stage.time * (self.from - stage.to) } else { stage.time };
            if self.t < length {
                break Some((stage, self.t / length));
            }
            self.t -= length;
            self.from = stage.to;
            self.stage = match self.stage {
                3 if s.looping => 1,
                5 => 0,
                k => k + 1,
            };
        };
        self.level = match stage {
            Some((stage, x)) => s.at(stage, self.from, x),
            // Held where the last stage goes to, wherever that is by now.
            None if self.stage == 4 => s.stages[2].to,
            None => self.from,
        };
        if self.stage == 5 && s.release.way == Way::Fall && self.level < 1e-4 {
            (self.level, self.from, self.stage) = (0.0, 0.0, 0);
        }
        self.level
    }
}

/// A note's own LFO: where in its cycle, how long it has run (for its delay), and the value a Random
/// one holds for this cycle.
#[derive(Clone, Copy, Default)]
pub struct Lfo {
    phase: f64,
    t: f64,
    held: f64,
}

impl Lfo {
    /// Its value, from -1 to 1, `n` output samples (at `sr`) on: turning `rate` times a second in
    /// `shape` (one of `poly::LFO_SHAPES`), coming in over `delay` seconds, a Random one drawing a new
    /// value from `seed` each cycle.
    pub fn advance(&mut self, rate: f64, delay: f64, shape: usize, n: usize, sr: f64, seed: &mut u32) -> f64 {
        let was = self.phase;
        self.phase = (self.phase + rate * n as f64 / sr).fract();
        if self.phase < was {
            self.held = random(seed) * 2.0 - 1.0;
        }
        self.t += n as f64 / sr;
        let came_in = if delay > 0.0 { (self.t / delay).min(1.0) } else { 1.0 };
        lfo_wave(shape, self.phase, self.held) * came_in
    }
}

/// An LFO's wave at `phase` (0 to 1), from -1 to 1, by `poly::LFO_SHAPES` and one more, a saw going
/// up; a Random one holds `held`.
pub fn lfo_wave(shape: usize, phase: f64, held: f64) -> f64 {
    match shape {
        0 => (TAU * phase).sin(),
        1 => triangle(phase),
        2 => if phase < 0.5 { 1.0 } else { -1.0 },
        3 => 1.0 - 2.0 * phase,
        5 => 2.0 * phase - 1.0,
        _ => held,
    }
}

/// How fast an LFO turns, in Hz: a note value at `tempo` when `sync` picks one (from 1, as
/// `poly::lfo_sync_names` has them), or `hz`, following the key by as much as `track` (0 to 1).
pub fn lfo_rate(sync: usize, hz: f64, track: f64, pitch: f64, tempo: f64) -> f64 {
    if sync > 0 { 1.0 / crate::model::beats_to_seconds(crate::model::note_value((sync - 1) as f32, 0.0).max(1e-3), tempo) } else { hz * 2f64.powf(track * (pitch - 60.0) / 12.0) }
}

/// A triangle from -1 to 1, starting up from 0 as a sine does.
pub fn triangle(p: f64) -> f64 {
    1.0 - 4.0 * ((p + 0.25).fract() - 0.5).abs()
}

/// How a pitch drifts: off true by an amount of its own, and slowly round it.
#[derive(Clone, Copy, Default)]
pub struct Drift {
    off: f64,
    at: f64,
}

impl Drift {
    /// As many as asked for, each by luck of its own.
    pub fn several<const N: usize>(seed: &mut u32) -> [Self; N] {
        let mut drifts = [Self::default(); N];
        drifts.iter_mut().for_each(|d| d.off = random(seed) * 2.0 - 1.0);
        drifts.iter_mut().for_each(|d| d.at = random(seed));
        drifts
    }

    /// How far off it is, up to one and a half either way, `turns` further round.
    pub fn advance(&mut self, turns: f64) -> f64 {
        self.at = (self.at + turns).fract();
        self.off + 0.5 * (TAU * self.at).sin()
    }
}

/// Where a unison's voices lie, for each number of them from one: each one's pitch across the detune
/// and its place across the width, the middle one (two of an even number) first, then outward in
/// pairs. Evenly apart in pitch they all fell back in step together as often as two neighbours do, a
/// swell over and over at one tempo; at these pitches, five or more go long without doing so. And from
/// four on both sides hear low and high ones alike, as neither did with the lowest on the left and the
/// highest on the right.
const SPREADS: [&[(f64, f64)]; UNISON] = [
    &[(0.0, 0.0)],
    &[(-1.0, -1.0), (1.0, 1.0)],
    &[(-0.12, 0.0), (-1.0, -1.0), (1.0, 1.0)],
    &[(-0.37, 1.0), (0.47, -1.0), (-1.0, -0.42), (1.0, 0.42)],
    &[(0.0, 0.0), (-0.27, 1.0), (0.4, -1.0), (-1.0, -0.35), (1.0, 0.35)],
    &[(-0.11, 0.2), (0.16, -0.2), (-0.54, 1.0), (0.49, -1.0), (-1.0, -0.55), (1.0, 0.55)],
    &[(0.0, 0.0), (-0.36, 0.3), (0.25, -0.3), (-0.53, 1.0), (0.67, -1.0), (-1.0, -0.7), (1.0, 0.7)],
    &[(-0.2, -0.14), (0.16, 0.14), (-0.51, 0.35), (0.57, -0.35), (-0.72, 0.9), (0.75, -0.9), (-1.0, -0.85), (1.0, 0.85)],
];

/// A unison of so many voices, the middle one (two of an even number) against the rest by a blend, as
/// loud together as one.
#[derive(Clone, Copy)]
pub struct Unison {
    /// Each voice's pitch across the detune and place across the width, both -1 to 1.
    pub places: &'static [(f64, f64)],
    blend: f64,
    norm: f64,
}

impl Unison {
    pub fn new(count: usize, blend: f64) -> Self {
        let mut unison = Self { places: SPREADS[count.clamp(1, UNISON) - 1], blend, norm: 1.0 };
        unison.norm = 1.0 / (0..count).map(|u| unison.weight(u) * unison.weight(u)).sum::<f64>().sqrt().max(1e-6);
        unison
    }

    fn weight(&self, voice: usize) -> f64 {
        if voice < 2 - self.places.len() % 2 { 1.0 } else { self.blend }
    }

    /// How loud `voice` is, of a unison playing at `level`.
    pub fn level(&self, voice: usize, level: f64) -> f64 {
        level * self.weight(voice) * self.norm
    }
}

/// Keys held, oldest first.
#[derive(Clone, Copy)]
struct Held {
    keys: [u8; HELD],
    count: usize,
}

impl Held {
    /// Remembers `key` as the latest held (once), making room by forgetting the oldest.
    fn hold(&mut self, key: u8) {
        self.let_go(key);
        if self.count == HELD {
            self.keys.copy_within(1.., 0);
            self.count -= 1;
        }
        self.keys[self.count] = key;
        self.count += 1;
    }

    fn let_go(&mut self, key: u8) {
        if let Some(i) = self.keys[..self.count].iter().position(|k| *k == key) {
            self.keys.copy_within(i + 1..self.count, i);
            self.count -= 1;
        }
    }

    fn last(&self) -> Option<u8> {
        (self.count > 0).then(|| self.keys[self.count - 1])
    }
}

/// What a voice plays, and how far it has got with it.
#[derive(Clone, Copy, Default)]
pub struct Note {
    pub active: bool,
    pub releasing: bool,
    /// Whether it has played: what moves it glides on from where it was, and starts where it is.
    pub begun: bool,
    /// Its pitch now, and the key it glides to.
    pub pitch: f64,
    pub target: f64,
    pub velocity: f64,
    pub end: f64,
    pub age: u64,
    /// The key that started it (a chord's notes share one), and whether an arpeggiator did.
    pub root: u8,
    pub arp: bool,
    /// Taken for a new note: it fades out over a few milliseconds, `fade` of its level left.
    pub stolen: bool,
    pub fade: f64,
    /// The member channel the note came on (0 for none) and its expression: semitones of bend,
    /// pressure, timbre relative to centre and pan; and where they are on their way there.
    pub channel: u8,
    pub expression: [f64; 4],
    pub expressed: [f64; 4],
}

impl Note {
    /// Brings its expression, and what every note is given (`everywhere`, see `Keys`), on by `near` of
    /// the way: it comes a block at a time, and goes evenly over it.
    pub fn follow(&mut self, everywhere: &[f64; 4], near: f64) {
        for (k, e) in self.expressed.iter_mut().enumerate() {
            *e += (self.expression[k] + everywhere[k] - *e) * near;
        }
    }

    /// Glides `n` samples (at `sr`) on toward its key, all but there in `glide` milliseconds.
    pub fn slide(&mut self, glide: f64, n: usize, sr: f64) {
        let slide = (-6.9 / ms(glide, sr)).exp();
        self.pitch = self.target + (self.pitch - self.target) * slide.powi(n as i32);
    }
}

/// A voice of an instrument, by the note it plays.
pub trait Voice {
    fn note(&self) -> &Note;
    fn note_mut(&mut self) -> &mut Note;
}

/// The voice that took a note, and what is asked of it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Took {
    /// A free one, to start from nothing (its `Note` set already).
    Free(usize),
    /// The one playing, to start again from where it is.
    Again(usize),
    /// The one playing, sliding on to the new note without starting over.
    Slid(usize),
}

/// The keys of an instrument: which voice takes a note, one of its own each (`poly::POLY`), or one at a
/// time, each starting afresh (`poly::MONO`) or sliding into the next while a key is held
/// (`poly::LEGATO`), a let-go one going back to the last still held; and each channel's expression.
pub struct Keys {
    counter: u64,
    /// The last key played, which the next glides from.
    last: Option<f64>,
    held: Held,
    /// Expression per channel; channel 0 applies to every voice, the rest seed new notes.
    channels: [[f64; 4]; 16],
}

impl Default for Keys {
    fn default() -> Self {
        Self { counter: 0, last: None, held: Held { keys: [0; HELD], count: 0 }, channels: [[0.0; 4]; 16] }
    }
}

impl Keys {
    /// Gives `note`, playing `pitch` for the key `root`, a voice: in Mono and Legato the one playing;
    /// otherwise a free one, the oldest (one already let go first) taken when `most` play. There are
    /// more `voices` than `most`, for the taken ones to fade out in. It glides there with `glides`;
    /// `arp` says an arpeggiator plays it.
    #[allow(clippy::too_many_arguments)]
    pub fn start<V: Voice>(&mut self, voices: &mut [V], most: usize, mode: usize, glides: bool, pitch: u8, root: u8, note: NoteOn, arp: bool) -> Took {
        self.counter += 1;
        let key = pitch as f64;
        if matches!(mode, poly::MONO | poly::LEGATO) {
            if note.end.is_infinite() && !arp {
                self.held.hold(root);
            }
            if let Some((i, v)) = voices.iter_mut().map(|v| v.note_mut()).enumerate().filter(|(_, v)| v.active && !v.stolen).max_by_key(|(_, v)| v.age) {
                let slides = mode == poly::LEGATO && !v.releasing;
                (v.target, v.root, v.arp, v.velocity, v.end, v.age, v.releasing, v.channel) = (key, root, arp, note.velocity as f64, note.end, self.counter, false, note.channel);
                if note.channel > 0 {
                    v.expression = self.channels[note.channel as usize & 15];
                }
                if !slides && !glides {
                    v.pitch = key;
                }
                self.last = Some(key);
                return if slides { Took::Slid(i) } else { Took::Again(i) };
            }
        }
        if voices.iter().filter(|v| v.note().active && !v.note().stolen).count() >= most
            && let Some(v) = voices.iter_mut().map(|v| v.note_mut()).filter(|v| v.active && !v.stolen).min_by_key(|v| (!v.releasing, v.age))
        {
            v.stolen = true;
            v.fade = 1.0;
        }
        let slot = voices.iter().position(|v| !v.note().active).unwrap_or_else(|| {
            // Every slot busy fading: the one furthest faded.
            voices.iter().map(|v| v.note()).enumerate().filter(|(_, v)| v.stolen).min_by(|a, b| a.1.fade.total_cmp(&b.1.fade)).map_or(0, |(i, _)| i)
        });
        // Legato slides only from a key still held: a note on its own starts at its pitch.
        let from = if glides && mode != poly::LEGATO { self.last.unwrap_or(key) } else { key };
        let expression = if note.channel > 0 { self.channels[note.channel as usize & 15] } else { [0.0; 4] };
        *voices[slot].note_mut() = Note { active: true, pitch: from, target: key, root, arp, velocity: note.velocity as f64, end: note.end, age: self.counter, channel: note.channel, expression, ..Note::default() };
        self.last = Some(key);
        Took::Free(slot)
    }

    /// Lets go of the voices the key `root` started (a key's, not a clip's timed ones), or in Mono
    /// and Legato sends the one playing back to the last key still held.
    pub fn release<V: Voice>(&mut self, voices: &mut [V], root: u8, mode: usize, arp: bool) {
        let voices = voices.iter_mut().map(|v| v.note_mut()).filter(|v| v.active && v.root == root);
        if matches!(mode, poly::MONO | poly::LEGATO) && !arp {
            self.held.let_go(root);
            let back = self.held.last();
            for v in voices.filter(|v| !v.stolen && v.end.is_infinite() && !v.arp) {
                match back {
                    Some(key) => (v.target, v.root) = (key as f64, key),
                    None => v.releasing = true,
                }
            }
            return;
        }
        for v in voices.filter(|v| v.arp == arp && (arp || v.end.is_infinite())) {
            v.releasing = true;
        }
    }

    pub fn express<V: Voice>(&mut self, voices: &mut [V], e: Expression) {
        let (slot, value) = match e.kind {
            ExpressionKind::Pitch => (0, e.value as f64),
            ExpressionKind::Pressure => (1, e.value as f64),
            ExpressionKind::Timbre => (2, e.value as f64 - 0.5),
            ExpressionKind::Pan => (3, e.value as f64),
        };
        self.channels[e.channel as usize & 15][slot] = value;
        if e.channel > 0 {
            for v in voices.iter_mut().map(|v| v.note_mut()).filter(|v| v.active && v.channel == e.channel) {
                v.expression[slot] = value;
            }
        }
    }

    /// The expression every note is given, whichever channel it came on.
    pub fn everywhere(&self) -> [f64; 4] {
        self.channels[0]
    }

    pub fn release_all<V: Voice>(&mut self, voices: &mut [V]) {
        self.held.count = 0;
        for v in voices {
            v.note_mut().releasing = true;
        }
    }

    /// Lets go of the notes a clip plays, not those of keys held.
    pub fn release_timed<V: Voice>(&mut self, voices: &mut [V]) {
        for v in voices.iter_mut().map(|v| v.note_mut()).filter(|v| v.end.is_finite()) {
            v.releasing = true;
        }
    }

    pub fn kill_all<V: Voice>(&mut self, voices: &mut [V]) {
        self.held.count = 0;
        for v in voices {
            v.note_mut().active = false;
        }
    }
}

/// A random number from 0 to 1, moving `seed` on.
pub fn random(seed: &mut u32) -> f64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    *seed as f64 / u32::MAX as f64
}

/// Each side's gain at `pan` (-1 to 1), as loud wherever it is, 1 in the middle.
pub fn pan_gains(pan: f64) -> (f64, f64) {
    let a = (pan.clamp(-1.0, 1.0) + 1.0) * PI / 4.0;
    (a.cos() * std::f64::consts::SQRT_2, a.sin() * std::f64::consts::SQRT_2)
}

/// `ms` milliseconds in samples, at least one.
pub fn ms(ms: f64, sample_rate: f64) -> f64 {
    (ms / 1000.0 * sample_rate).max(1.0)
}
