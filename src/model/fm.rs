//! The FM Synth's parameters: six operators, each a wave at a ratio of the note (or a fixed pitch)
//! with an envelope of its own; how much each moves the phase of every other and of itself, and how
//! much of it is heard; and what goes over them all. The 32 algorithms of the six-operator synths of
//! the eighties are settings of that matrix.
//!
//! Levels are in points, 100 the loudest, every eight fewer half as much: a modulator's level is how
//! far it moves a phase, and the ear hears that, as it does loudness, by how many times over it is.

use super::device::{Curve, Param, poly};
use super::lfo::{Wave, labels};

pub const OPS: usize = 6;

pub const VOLUME: usize = 0;
/// Moves how far every operator pushes the others, up or down: 24 points at full, eight times as far.
pub const BRIGHTNESS: usize = 1;
pub const TUNE: usize = 2;
/// As the Polysynth's: how notes share the voices (`poly::VOICE_MODES`), and how one glides on.
pub const VOICES: usize = 3;
pub const GLIDE: usize = 4;
pub const UNISON: usize = 5;
pub const DETUNE: usize = 6;
pub const WIDTH: usize = 7;
pub const BLEND: usize = 8;
/// Whether every note starts its operators at the same place (`poly::PHASES`).
pub const PHASE: usize = 9;
pub const DRIFT: usize = 10;
pub const TUNING: usize = 11;
pub const TUNING_ROOT: usize = 12;
/// Each note's LFO: how far it moves the pitch, in cents, and the operators' levels, each as much as
/// it follows (`FOLLOW`).
pub const LFO_SHAPE: usize = 13;
pub const LFO_RATE: usize = 14;
pub const LFO_SYNC: usize = 15;
pub const LFO_DELAY: usize = 16;
pub const LFO_PITCH: usize = 17;
pub const LFO_LEVEL: usize = 18;
/// The pitch envelope: how far it goes at full, in semitones, and its times and levels, as an
/// operator's.
pub const PITCH_ENV: usize = 19;
pub const PITCH_TIMES: usize = 20;
pub const PITCH_LEVELS: usize = 24;
/// How much of each operator is heard.
pub const OUT_BASE: usize = 28;
/// How far each operator moves each one's phase (`amount`).
pub const MATRIX_BASE: usize = OUT_BASE + OPS;
pub const OP_BASE: usize = MATRIX_BASE + OPS * OPS;

pub const ON: usize = 0;
/// Its pitch: a ratio of the note's (`RATIOS`), as much as Fine more; or, Fixed, one in Hz.
pub const RATIO: usize = 1;
pub const FINE: usize = 2;
pub const OP_DETUNE: usize = 3;
pub const FIXED: usize = 4;
pub const FREQ: usize = 5;
pub const WAVE: usize = 6;
/// Where in its cycle it starts.
pub const START: usize = 7;
pub const LEVEL: usize = 8;
/// How much its level goes by velocity (about 100 of 127 plays it as it is set), and by the LFO.
pub const VELOCITY: usize = 9;
pub const FOLLOW: usize = 10;
pub const PAN: usize = 11;
/// Its level by the key: how far it goes, down or up, left and right of the Key Point, as many points
/// an octave (`LINEAR`) or slowly at first and then twice as many each octave.
pub const KEY_POINT: usize = 12;
pub const KEY_LEFT: usize = 13;
pub const KEY_RIGHT: usize = 14;
pub const LEFT_CURVE: usize = 15;
pub const RIGHT_CURVE: usize = 16;
/// How much sooner its envelope goes by the key: at full, twice as fast each octave up.
pub const KEY_RATE: usize = 17;
/// Its envelope: to the Peak over the Attack, to the Break over the Decay, to the Sustain over the
/// Fade, and, let go, to the End over the Release. A time is how long it takes there; falling, it goes
/// as many decibels each moment.
pub const TIMES: usize = 18;
pub const LEVELS: usize = 22;
pub const OP_PARAMS: usize = 26;

pub const RATIOS: usize = 33;
pub const CURVES: [&str; 2] = ["Exp", "Linear"];
pub const LINEAR: usize = 1;
pub const TIME_NAMES: [&str; 4] = ["Attack", "Decay", "Fade", "Release"];
pub const LEVEL_NAMES: [&str; 4] = ["Peak", "Break", "Sustain", "End"];
/// What an operator turns through: a sine; a sine squared, its sign kept; a sine's first half and then
/// nothing; two cycles of a sine in the first half; the Polysynth's three; and noise, sixteen new
/// values a cycle.
pub const WAVES: [&str; 8] = ["Sine", "Peaked", "Half", "Pulsed", "Triangle", "Saw", "Square", "Noise"];
pub const SINE: usize = 0;
pub const NOISE: usize = 7;
pub const LFO_WAVES: [Wave; 6] = [Wave::Sine, Wave::Triangle, Wave::Square, Wave::Saw, Wave::Ramp, Wave::Random];
/// How far a level of 100 moves a phase, in cycles: 4π, as far as those synths went.
pub const FURTHEST: f64 = 2.0;
/// Velocity that plays an operator at its level, whatever its sensitivity.
pub const NOMINAL_VELOCITY: f64 = 100.0 / 127.0;

pub fn op(index: usize, field: usize) -> usize {
    OP_BASE + index * OP_PARAMS + field
}

/// How far operator `from` moves operator `to`'s phase; `from` itself, its feedback.
pub fn amount(from: usize, to: usize) -> usize {
    MATRIX_BASE + from * OPS + to
}

/// How many times the note's pitch the ratio picked as `index` is.
pub fn ratio(index: usize) -> f64 {
    match index {
        0 => 0.25,
        1 => 0.5,
        n => (n - 1) as f64,
    }
}

/// What the points of a level that is off count for: taken from every level, so that it goes to
/// nothing there and not to -75 dB.
fn off() -> f64 {
    2f64.powf(-12.5)
}

/// How loud `points` are, 1 at 100, half at eight fewer, nothing at none.
pub fn gain(points: f64) -> f64 {
    if points <= 0.0 { 0.0 } else { (2f64.powf((points - 100.0) / 8.0) - off()) / (1.0 - off()) }
}

/// The points that are `gain` loud.
pub fn points(gain: f64) -> f64 {
    if gain <= 0.0 { 0.0 } else { 100.0 + 8.0 * (gain * (1.0 - off()) + off()).log2() }
}

/// How many points a level goes by `octaves` away from its Key Point, at full depth.
pub fn key_points(octaves: f64, curve: usize) -> f64 {
    match curve {
        LINEAR => 31.8 * octaves,
        _ if octaves < 1.0 => 4.0 * octaves,
        _ => 2f64.powf(octaves + 1.0),
    }
}

/// An algorithm: which operators (from 1) move which others' phases, the one that feeds back among
/// them, and which are heard.
pub struct Algorithm {
    pub links: &'static [(usize, usize)],
    pub out: &'static [usize],
}

const fn algorithm(links: &'static [(usize, usize)], out: &'static [usize]) -> Algorithm {
    Algorithm { links, out }
}

/// The 32 of the DX7, by its numbers. The last link of each is its feedback.
pub const ALGORITHMS: [Algorithm; 32] = [
    algorithm(&[(2, 1), (4, 3), (5, 4), (6, 5), (6, 6)], &[1, 3]),
    algorithm(&[(2, 1), (4, 3), (5, 4), (6, 5), (2, 2)], &[1, 3]),
    algorithm(&[(2, 1), (3, 2), (5, 4), (6, 5), (6, 6)], &[1, 4]),
    algorithm(&[(2, 1), (3, 2), (5, 4), (6, 5), (4, 6)], &[1, 4]),
    algorithm(&[(2, 1), (4, 3), (6, 5), (6, 6)], &[1, 3, 5]),
    algorithm(&[(2, 1), (4, 3), (6, 5), (5, 6)], &[1, 3, 5]),
    algorithm(&[(2, 1), (4, 3), (5, 3), (6, 5), (6, 6)], &[1, 3]),
    algorithm(&[(2, 1), (4, 3), (5, 3), (6, 5), (4, 4)], &[1, 3]),
    algorithm(&[(2, 1), (4, 3), (5, 3), (6, 5), (2, 2)], &[1, 3]),
    algorithm(&[(2, 1), (3, 2), (5, 4), (6, 4), (3, 3)], &[1, 4]),
    algorithm(&[(2, 1), (3, 2), (5, 4), (6, 4), (6, 6)], &[1, 4]),
    algorithm(&[(2, 1), (4, 3), (5, 3), (6, 3), (2, 2)], &[1, 3]),
    algorithm(&[(2, 1), (4, 3), (5, 3), (6, 3), (6, 6)], &[1, 3]),
    algorithm(&[(2, 1), (4, 3), (5, 4), (6, 4), (6, 6)], &[1, 3]),
    algorithm(&[(2, 1), (4, 3), (5, 4), (6, 4), (2, 2)], &[1, 3]),
    algorithm(&[(2, 1), (3, 1), (5, 1), (4, 3), (6, 5), (6, 6)], &[1]),
    algorithm(&[(2, 1), (3, 1), (5, 1), (4, 3), (6, 5), (2, 2)], &[1]),
    algorithm(&[(2, 1), (3, 1), (4, 1), (5, 4), (6, 5), (3, 3)], &[1]),
    algorithm(&[(2, 1), (3, 2), (6, 4), (6, 5), (6, 6)], &[1, 4, 5]),
    algorithm(&[(3, 1), (3, 2), (5, 4), (6, 4), (3, 3)], &[1, 2, 4]),
    algorithm(&[(3, 1), (3, 2), (6, 4), (6, 5), (3, 3)], &[1, 2, 4, 5]),
    algorithm(&[(2, 1), (6, 3), (6, 4), (6, 5), (6, 6)], &[1, 3, 4, 5]),
    algorithm(&[(3, 2), (6, 4), (6, 5), (6, 6)], &[1, 2, 4, 5]),
    algorithm(&[(6, 3), (6, 4), (6, 5), (6, 6)], &[1, 2, 3, 4, 5]),
    algorithm(&[(6, 4), (6, 5), (6, 6)], &[1, 2, 3, 4, 5]),
    algorithm(&[(3, 2), (5, 4), (6, 4), (6, 6)], &[1, 2, 4]),
    algorithm(&[(3, 2), (5, 4), (6, 4), (3, 3)], &[1, 2, 4]),
    algorithm(&[(2, 1), (4, 3), (5, 4), (5, 5)], &[1, 3, 6]),
    algorithm(&[(4, 3), (6, 5), (6, 6)], &[1, 2, 3, 5]),
    algorithm(&[(4, 3), (5, 4), (5, 5)], &[1, 2, 3, 6]),
    algorithm(&[(6, 5), (6, 6)], &[1, 2, 3, 4, 5]),
    algorithm(&[(6, 6)], &[1, 2, 3, 4, 5, 6]),
];

/// The feedback an algorithm is picked with where there was none: enough to hear.
const SOME_FEEDBACK: f32 = 60.0;

fn real(params: &[Param], index: usize) -> f32 {
    params.get(index).map_or(0.0, |p| p.denormalize(p.value))
}

fn set(params: &mut [Param], index: usize, value: f64) {
    if let Some(p) = params.get_mut(index) {
        p.value = p.normalize(value as f32);
    }
}

/// How much of each of `count` operators is heard, for them to be as loud together as one.
fn share(count: usize) -> f64 {
    points(1.0 / (count.max(1) as f64).sqrt())
}

/// Joins the operators as `ALGORITHMS[index]` has them: at full, its feedback as much as there was
/// (`feedback` points, given), and those heard as loud together as one.
pub fn set_algorithm(params: &mut [Param], index: usize, feedback: Option<f64>) {
    let Some(algorithm) = ALGORITHMS.get(index) else { return };
    let was = self::algorithm_of(params).and_then(|i| ALGORITHMS[i].links.last()).map(|(from, to)| real(params, amount(from - 1, to - 1))).filter(|v| *v > 0.0);
    for i in OUT_BASE..OP_BASE {
        set(params, i, 0.0);
    }
    for (k, (from, to)) in algorithm.links.iter().enumerate() {
        let back = k + 1 == algorithm.links.len();
        set(params, amount(from - 1, to - 1), if back { feedback.unwrap_or(was.unwrap_or(SOME_FEEDBACK) as f64) } else { 100.0 });
    }
    for o in algorithm.out {
        set(params, OUT_BASE + o - 1, share(algorithm.out.len()));
    }
}

/// The algorithm the matrix is, by which operators it joins, however much: its feedback may be at none.
pub fn algorithm_of(params: &[Param]) -> Option<usize> {
    let joined = |from: usize, to: usize| real(params, amount(from, to)) > 0.0;
    let is = |a: &Algorithm, back: bool| {
        let links = if back { a.links } else { &a.links[..a.links.len() - 1] };
        (0..OPS).all(|o| (real(params, OUT_BASE + o) > 0.0) == a.out.contains(&(o + 1))) && (0..OPS).all(|from| (0..OPS).all(|to| joined(from, to) == links.contains(&(from + 1, to + 1))))
    };
    ALGORITHMS.iter().position(|a| is(a, true)).or_else(|| ALGORITHMS.iter().position(|a| is(a, false)))
}

/// An electric piano to start with: a body that mellows as it rings, a tine that is gone soon, both
/// brighter the harder they are played.
pub(super) fn params() -> Vec<Param> {
    let mut params = vec![
        Param::new("Volume", -24.0, 6.0, 0.0, "dB"),
        Param::new("Brightness", -100.0, 100.0, 0.0, "%"),
        Param::new("Tune", -24.0, 24.0, 0.0, "st"),
        Param::choice("Voices", &poly::VOICE_MODES, poly::POLY),
        Param::with_curve("Glide", 0.0, 1000.0, 0.0, "ms", Curve::Square),
        Param::with_curve("Unison", 1.0, poly::MOST_UNISON as f32, 1.0, "", Curve::Steps),
        Param::new("Detune", 0.0, 100.0, 10.0, "ct"),
        Param::new("Width", 0.0, 100.0, 70.0, "%"),
        Param::new("Blend", 0.0, 100.0, 100.0, "%"),
        Param::choice("Phase", &poly::PHASES, 1),
        Param::with_curve("Drift", 0.0, 100.0, 0.0, "ct", Curve::Square),
        Param::choice("Tuning", &poly::TUNINGS, 0),
        Param::with_curve("Tuning Root", 0.0, 11.0, 0.0, "", Curve::Steps),
        Param::choice("LFO Shape", &labels(LFO_WAVES), 0),
        Param::with_curve("LFO Rate", 0.05, 50.0, 5.0, "Hz", Curve::Log),
        Param::choice("LFO Sync", &poly::lfo_sync_names(), 0),
        Param::with_curve("LFO Delay", 0.0, 5000.0, 0.0, "ms", Curve::Square),
        Param::with_curve("LFO Pitch", 0.0, 1200.0, 0.0, "ct", Curve::Square),
        Param::new("LFO Level", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Pitch Env", 0.0, 48.0, 0.0, "st", Curve::Square),
    ];
    let time = |name: String, ms: f32| Param::with_curve(&name, 1.0, 120000.0, ms, "ms", Curve::Log);
    for (name, ms) in TIME_NAMES.iter().zip([1.0, 100.0, 100.0, 100.0]) {
        params.push(time(format!("Pitch {name}"), ms));
    }
    for name in LEVEL_NAMES {
        params.push(Param::new(&format!("Pitch {name}"), -100.0, 100.0, 0.0, "%"));
    }
    let start = &ALGORITHMS[4];
    let heard = share(start.out.len()) as f32;
    for o in 1..=OPS {
        params.push(Param::new(&format!("Op{o} Out"), 0.0, 100.0, if start.out.contains(&o) { heard } else { 0.0 }, ""));
    }
    for from in 1..=OPS {
        for to in 1..=OPS {
            let name = if from == to { format!("Op{from} Feedback") } else { format!("Op{from} to Op{to}") };
            let set = match start.links.contains(&(from, to)) {
                true if from == to => SOME_FEEDBACK,
                true => 100.0,
                false => 0.0,
            };
            params.push(Param::new(&name, 0.0, 100.0, set, ""));
        }
    }
    let ratios: Vec<String> = (0..RATIOS).map(|i| ratio(i).to_string()).collect();
    // Each operator to start: on, its ratio, detune, level, velocity, key rate, how far the keys above
    // take it down, and its envelope's times and levels.
    type Start = (bool, usize, f32, f32, f32, f32, f32, [f32; 4], [f32; 4]);
    let starts: [Start; OPS] = [
        (true, 1, 0.0, 96.0, 30.0, 40.0, 0.0, [1.0, 1800.0, 6000.0, 180.0], [100.0, 80.0, 0.0, 0.0]),
        (true, 14, 0.0, 62.0, 80.0, 50.0, -60.0, [1.0, 120.0, 600.0, 120.0], [100.0, 45.0, 0.0, 0.0]),
        (true, 1, 2.0, 96.0, 30.0, 40.0, 0.0, [1.0, 1800.0, 6000.0, 180.0], [100.0, 80.0, 0.0, 0.0]),
        (true, 1, -2.0, 74.0, 60.0, 40.0, -30.0, [1.0, 900.0, 4000.0, 180.0], [100.0, 82.0, 0.0, 0.0]),
        (false, 1, 0.0, 96.0, 30.0, 0.0, 0.0, [1.0, 400.0, 1000.0, 200.0], [100.0, 100.0, 100.0, 0.0]),
        (false, 1, 0.0, 70.0, 30.0, 0.0, 0.0, [1.0, 400.0, 1000.0, 200.0], [100.0, 100.0, 100.0, 0.0]),
    ];
    for (i, (on, times_over, detune, level, velocity, key_rate, right, times, levels)) in starts.into_iter().enumerate() {
        let n = |s: &str| format!("Op{} {s}", i + 1);
        params.push(Param::choice(&n("On"), &["Off", "On"], on as usize));
        params.push(Param::choice(&n("Ratio"), &ratios, times_over + 1));
        params.push(Param::new(&n("Fine"), 0.0, 100.0, 0.0, "%"));
        params.push(Param::new(&n("Detune"), -50.0, 50.0, detune, "ct"));
        params.push(Param::choice(&n("Fixed"), &["Off", "On"], 0));
        params.push(Param::with_curve(&n("Freq"), 1.0, 10000.0, 440.0, "Hz", Curve::Log));
        params.push(Param::choice(&n("Wave"), &WAVES, SINE));
        params.push(Param::new(&n("Start"), 0.0, 100.0, 0.0, "%"));
        params.push(Param::new(&n("Level"), 0.0, 100.0, level, ""));
        params.push(Param::new(&n("Velocity"), -100.0, 100.0, velocity, "%"));
        params.push(Param::new(&n("LFO"), 0.0, 100.0, 0.0, "%"));
        params.push(Param::new(&n("Pan"), -100.0, 100.0, 0.0, "%"));
        params.push(Param::with_curve(&n("Key Point"), 12.0, 120.0, 60.0, "", Curve::Steps));
        params.push(Param::new(&n("Key Left"), -100.0, 100.0, 0.0, "%"));
        params.push(Param::new(&n("Key Right"), -100.0, 100.0, right, "%"));
        params.push(Param::choice(&n("Left Curve"), &CURVES, 0));
        params.push(Param::choice(&n("Right Curve"), &CURVES, 0));
        params.push(Param::new(&n("Key Rate"), 0.0, 100.0, key_rate, "%"));
        for (name, ms) in TIME_NAMES.iter().zip(times) {
            params.push(time(n(name), ms));
        }
        for (name, level) in LEVEL_NAMES.iter().zip(levels) {
            params.push(Param::new(&n(name), 0.0, 100.0, level, ""));
        }
    }
    params
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_level_halves_every_eight_points_and_is_nothing_at_none() {
        assert_eq!((gain(100.0), gain(0.0)), (1.0, 0.0));
        for level in [92.0, 76.0, 60.0] {
            assert!((gain(level) / gain(level - 8.0) - 2.0).abs() < 0.02, "{level}");
        }
        assert!(gain(0.5) < 1e-4, "it comes in from nothing");
        for level in [1.0, 33.0, 80.0, 100.0] {
            assert!((points(gain(level)) - level).abs() < 1e-9);
        }
    }

    #[test]
    fn the_algorithms_are_told_apart_and_keep_the_feedback() {
        let mut params = params();
        assert_eq!(algorithm_of(&params), Some(4), "it starts as one");
        for i in 0..ALGORITHMS.len() {
            for j in 0..i {
                let sorted = |a: &Algorithm| {
                    let mut links = a.links.to_vec();
                    links.sort();
                    links
                };
                assert!(sorted(&ALGORITHMS[i]) != sorted(&ALGORITHMS[j]) || ALGORITHMS[i].out != ALGORITHMS[j].out, "{} is {}", i + 1, j + 1);
            }
        }
        // As much feedback as before, from another operator to another; those heard as loud as one.
        set_algorithm(&mut params, 5, Some(71.0));
        assert!((real(&params, amount(4, 5)) - 71.0).abs() < 1e-3);
        set_algorithm(&mut params, 31, None);
        assert!((real(&params, amount(5, 5)) - 71.0).abs() < 1e-3 && real(&params, amount(4, 5)) == 0.0);
        let power: f64 = (0..OPS).map(|o| gain(real(&params, OUT_BASE + o) as f64).powi(2)).sum();
        assert!((power - 1.0).abs() < 1e-3, "{power}");
        // Its feedback turned down it is still that one, and joined some other way it is none.
        set_algorithm(&mut params, 0, Some(0.0));
        assert_eq!(algorithm_of(&params), Some(0));
        set(&mut params, amount(0, 5), 40.0);
        assert_eq!(algorithm_of(&params), None);
    }
}
