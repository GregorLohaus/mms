//! The Kick Synth's parameters: one body from beginning to end, its level and its pitch each drawn
//! through points over its Length, partials over it, a click, and two drives. The numbers mean what
//! they do in Sonic Academy's Kick 3, measured from what it renders, so a kick's settings can be read
//! off one and set on the other: the points' times as shares of the length, levels as shares of full,
//! pitches in Hz, curves from -100 to 100 %, partials as shares and ratios, drives in %.

use super::{Param, ParamCurve as Curve};

/// The most points between an envelope's start and its end: eight in all.
pub const POINTS: usize = 6;
/// The partials over the body, which is the first.
pub const PARTIALS: usize = 3;

pub const LENGTH: usize = 0;
pub const SUB_LEVEL: usize = 1;
/// Where the pitch comes to rest, from its last point on.
pub const PITCH: usize = 2;
pub const KEY_TRACK: usize = 3;
/// The level it starts at, how many points it goes through, and those: see `amp`. It ends at
/// nothing, at the Length, by the last curve.
pub const AMP_START: usize = 4;
pub const AMP_POINTS: usize = 5;
const AMP: usize = 6;
pub const AMP_CURVE: usize = AMP + POINTS * 3;
/// The pitch it starts at, how many points it goes through, and those: see `pitch`. It is at the
/// Pitch from the Pitch Time on.
pub const PITCH_START: usize = AMP_CURVE + 1;
pub const PITCH_POINTS: usize = PITCH_START + 1;
const PITCHES: usize = PITCH_POINTS + 1;
pub const PITCH_TIME: usize = PITCHES + POINTS * 3;
pub const PITCH_CURVE: usize = PITCH_TIME + 1;
/// How loud the partials are, all of them, and each one's: see `partial`.
pub const HARMONICS: usize = PITCH_CURVE + 1;
const PARTIAL: usize = HARMONICS + 1;
pub const CLICK_TYPE: usize = PARTIAL + PARTIALS * 3;
pub const CLICK_LEVEL: usize = CLICK_TYPE + 1;
pub const CLICK_DECAY: usize = CLICK_TYPE + 2;
pub const CLICK_TONE: usize = CLICK_TYPE + 3;
/// How long the click takes to come up, and how narrow its noise is around its Tone.
pub const CLICK_ATTACK: usize = CLICK_TYPE + 4;
pub const CLICK_FOCUS: usize = CLICK_TYPE + 5;
/// The short falling tone in it, and the quiet noise it leaves behind.
pub const CLICK_KNOCK: usize = CLICK_TYPE + 6;
pub const KNOCK_PITCH: usize = CLICK_TYPE + 7;
pub const KNOCK_DECAY: usize = CLICK_TYPE + 8;
pub const CLICK_TAIL: usize = CLICK_TYPE + 9;
pub const TAIL_DECAY: usize = CLICK_TYPE + 10;
/// The body's own drive, before the click is on it; then the one on both.
pub const SUB_DRIVE_TYPE: usize = TAIL_DECAY + 1;
pub const SUB_DRIVE: usize = SUB_DRIVE_TYPE + 1;
pub const SUB_MIX: usize = SUB_DRIVE_TYPE + 2;
pub const DRIVE_TYPE: usize = SUB_DRIVE_TYPE + 3;
pub const DRIVE: usize = DRIVE_TYPE + 1;
pub const DRIVE_MIX: usize = DRIVE_TYPE + 2;
pub const TONE: usize = DRIVE_TYPE + 3;
pub const LOW_CUT: usize = TONE + 1;
/// How far the limiter brings a hit up against its ceiling, in dB.
pub const LIMIT: usize = TONE + 2;
/// What velocity moves, and how far every hit wanders from the last.
pub const VELOCITY: usize = LIMIT + 1;
pub const VEL_PITCH: usize = VELOCITY + 1;
pub const VEL_CLICK: usize = VELOCITY + 2;
pub const VEL_DRIVE: usize = VELOCITY + 3;
pub const VEL_DECAY: usize = VELOCITY + 4;
pub const VARIATION: usize = VELOCITY + 5;
pub const GATE: usize = VARIATION + 1;
pub const RELEASE: usize = GATE + 1;
pub const GLIDE: usize = GATE + 2;
pub const RUMBLE_LEVEL: usize = GLIDE + 1;
pub const RUMBLE_DECAY: usize = RUMBLE_LEVEL + 1;
pub const RUMBLE_TONE: usize = RUMBLE_LEVEL + 2;
pub const WIDTH: usize = RUMBLE_LEVEL + 3;
pub const OUTPUT: usize = WIDTH + 1;

/// What a point is made of, from its first parameter: when it is, where, and how the way to it bends.
pub const TIME: usize = 0;
pub const VALUE: usize = 1;
pub const BEND: usize = 2;
/// What a partial is made of, from its first parameter.
pub const LEVEL: usize = 0;
pub const RATIO: usize = 1;
pub const DECAY: usize = 2;

pub const CLICKS: [&str; 5] = ["Noise", "Impulse", "Tok", "Zap", "Sample"];
/// The click type that plays the loaded sample (sample slot 0).
pub const SAMPLE_CLICK: usize = 4;
pub const DRIVES: [&str; 5] = ["Drive", "Tape", "Wave", "Tube", "Clip"];

/// The first parameter of the `k`th point of the level.
pub const fn amp(k: usize) -> usize {
    AMP + k * 3
}

/// The first parameter of the `k`th point of the pitch.
pub const fn pitch(k: usize) -> usize {
    PITCHES + k * 3
}

/// The first parameter of the `k`th partial over the body.
pub const fn partial(k: usize) -> usize {
    PARTIAL + k * 3
}

/// The tone the noise click's level is set at.
pub const CLICK_SET_AT: f64 = 5000.0;

/// How damped the noise click's filter is at a Focus, 0 to 1, and the Focus it is as damped at.
pub fn damping(focus: f64) -> f64 {
    6.0 * 40f64.powf(-focus)
}

fn focus(damping: f64) -> f64 {
    (6.0 / damping).ln() / 40f64.ln()
}

/// The names of a count from 0 to `POINTS`.
const COUNTS: [&str; POINTS + 1] = ["0", "1", "2", "3", "4", "5", "6"];

pub fn params() -> Vec<Param> {
    let share = |name: &str, default: f32| Param::new(name, 0.0, 100.0, default, "%");
    let time = |name: &str, default: f32| Param::with_curve(name, 0.0, 100.0, default, "%", Curve::Square);
    let bend = |name: &str, default: f32| Param::new(name, -100.0, 100.0, default, "%");
    let hertz = |name: &str, default: f32| Param::with_curve(name, 20.0, 20000.0, default, "Hz", Curve::Log);
    let mut params = vec![
        Param::with_curve("Length", 50.0, 5000.0, 350.0, "ms", Curve::Log),
        share("Sub Level", 100.0),
        Param::with_curve("Pitch", 20.0, 250.0, 48.0, "Hz", Curve::Log),
        Param::choice("Key Track", &["Off", "On"], 0),
        share("Amp Start", 15.0),
        Param::choice("Amp Points", &COUNTS, 3),
    ];
    let levels = [(0.6, 88.0, 0.0), (12.0, 100.0, 0.0), (45.0, 75.0, 0.0), (60.0, 50.0, 0.0), (75.0, 25.0, 0.0), (90.0, 10.0, 0.0)];
    for (k, (t, level, curve)) in levels.into_iter().enumerate() {
        params.extend([time(&format!("Amp {} Time", k + 1), t), share(&format!("Amp {} Level", k + 1), level), bend(&format!("Amp {} Curve", k + 1), curve)]);
    }
    params.extend([bend("Amp Curve", 0.0), hertz("Pitch Start", 4000.0), Param::choice("Pitch Points", &COUNTS, 2)]);
    let pitches = [(0.6, 430.0, 0.0), (8.0, 110.0, 0.0), (20.0, 70.0, 0.0), (30.0, 60.0, 0.0), (40.0, 55.0, 0.0), (45.0, 50.0, 0.0)];
    for (k, (t, hz, curve)) in pitches.into_iter().enumerate() {
        params.extend([time(&format!("Pitch {} Time", k + 1), t), hertz(&format!("Pitch {} Hz", k + 1), hz), bend(&format!("Pitch {} Curve", k + 1), curve)]);
    }
    params.extend([time("Pitch Time", 50.0), bend("Pitch Curve", 0.0), share("Harmonics", 0.0)]);
    for k in 0..PARTIALS {
        let n = k + 2;
        params.extend([share(&format!("Partial {n} Level"), if k == 0 { 100.0 } else { 0.0 }), Param::with_curve(&format!("Partial {n} Ratio"), 0.5, 16.0, n as f32, "×", Curve::Log), share(&format!("Partial {n} Decay"), 50.0)]);
    }
    params.extend([
        Param::choice("Click Type", &CLICKS, 0),
        share("Click Level", 45.0),
        Param::with_curve("Click Decay", 0.4, 200.0, 3.5, "ms", Curve::Square),
        Param::with_curve("Click Tone", 200.0, 16000.0, 900.0, "Hz", Curve::Log),
        Param::with_curve("Click Attack", 0.0, 20.0, 2.0, "ms", Curve::Square),
        share("Click Focus", 50.0),
        share("Click Knock", 40.0),
        Param::with_curve("Knock Pitch", 60.0, 2000.0, 220.0, "Hz", Curve::Log),
        Param::with_curve("Knock Decay", 0.5, 100.0, 10.0, "ms", Curve::Square),
        share("Click Tail", 15.0),
        Param::with_curve("Tail Decay", 5.0, 300.0, 30.0, "ms", Curve::Square),
        Param::choice("Sub Drive Type", &DRIVES, 2),
        share("Sub Drive", 20.0),
        share("Sub Mix", 0.0),
        Param::choice("Drive Type", &DRIVES, 0),
        share("Drive", 30.0),
        share("Drive Mix", 100.0),
        Param::with_curve("Tone", 200.0, 20000.0, 20000.0, "Hz", Curve::Log),
        Param::with_curve("Low Cut", 10.0, 120.0, 10.0, "Hz", Curve::Log),
        Param::new("Limit", 0.0, 18.0, 3.0, "dB"),
        share("Velocity", 60.0),
        share("Vel Pitch", 0.0),
        share("Vel Click", 0.0),
        share("Vel Drive", 0.0),
        share("Vel Decay", 0.0),
        share("Variation", 0.0),
        Param::choice("Gate", &["Off", "On"], 0),
        Param::with_curve("Release", 5.0, 1000.0, 60.0, "ms", Curve::Square),
        Param::with_curve("Glide", 0.0, 500.0, 0.0, "ms", Curve::Square),
        share("Rumble Level", 0.0),
        Param::with_curve("Rumble Decay", 50.0, 2000.0, 800.0, "ms", Curve::Square),
        Param::with_curve("Rumble Tone", 60.0, 2000.0, 250.0, "Hz", Curve::Log),
        share("Width", 0.0),
        Param::new("Output", -24.0, 6.0, 0.0, "dB"),
    ]);
    params
}

/// How much more room the start of a line has than its end: its time runs as a logarithm, which this sets
/// the steepness of.
const STEEP: f64 = 59.0;

/// How far along that logarithm a share `x` of the length is: where a line has it, and Kick 3 its points.
pub fn along(x: f64) -> f64 {
    (STEEP * x.clamp(0.0, 1.0)).ln_1p() / STEEP.ln_1p()
}

/// The share of the length that is `u` along the logarithm.
pub fn share(u: f64) -> f64 {
    (u.clamp(0.0, 1.0) * STEEP.ln_1p()).exp_m1() / STEEP
}

/// How far up from the lower of its two ends (0) to the higher (1) a way is once `u` of it along the
/// logarithm: straight there, bent by `curve` (-1 to 1) toward the corner over it, or under it below 0, as a
/// Bézier with one handle.
fn height(u: f64, rises: bool, curve: f64) -> f64 {
    let c = curve.clamp(-1.0, 1.0);
    let aside = 0.16 * c + 0.075 * c * c.abs();
    let (hu, hv) = (if rises { 0.5 - aside } else { 0.5 + aside }, (0.5 + 0.9 * c).clamp(0.0, 1.0));
    // Where the Bézier is at `u`: hu 2t(1-t) + t² = u.
    let a = 1.0 - 2.0 * hu;
    let t = if a.abs() < 1e-9 { u } else { ((hu * hu + a * u).max(0.0).sqrt() - hu) / a };
    let (from, to) = if rises { (0.0, 1.0) } else { (1.0, 0.0) };
    from * (1.0 - t) * (1.0 - t) + 2.0 * hv * t * (1.0 - t) + to * t * t
}

/// A line through points, each a time from 0 to 1, a value there and how the way to it bends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    points: [[f64; 3]; POINTS + 2],
    len: usize,
}

impl Line {
    #[cfg(test)]
    pub fn new(points: &[[f64; 3]]) -> Self {
        let mut line = Self { points: [[0.0; 3]; POINTS + 2], len: points.len().min(POINTS + 2) };
        line.points[..line.len].copy_from_slice(&points[..line.len]);
        line
    }

    fn read(p: &impl Fn(usize) -> f64, start: f64, count: usize, first: usize, end: [f64; 3], value: impl Fn(f64) -> f64) -> Self {
        let mut line = Self { points: [[0.0; 3]; POINTS + 2], len: 1 };
        line.points[0] = [0.0, value(start), 0.0];
        let count = (p(count).round().max(0.0) as usize).min(POINTS);
        let points = (0..count).map(|k| [p(first + k * 3 + TIME) / 100.0, p(first + k * 3 + VALUE), p(first + k * 3 + BEND) / 100.0]);
        for [t, v, c] in points.chain([end]) {
            // One set before the last is at once after it, and none is after the end.
            let t = t.clamp(line.points[line.len - 1][0], end[0].max(line.points[line.len - 1][0]));
            line.points[line.len] = [t, value(v), c];
            line.len += 1;
        }
        line
    }

    /// The level over the length, from the parameters' real values.
    pub fn amp(p: impl Fn(usize) -> f64) -> Self {
        Self::read(&p, p(AMP_START), AMP_POINTS, amp(0), [1.0, 0.0, p(AMP_CURVE) / 100.0], |v| v / 100.0)
    }

    /// The pitch over the length, as the logarithm to 2 of its Hz.
    pub fn pitch(p: impl Fn(usize) -> f64) -> Self {
        Self::read(&p, p(PITCH_START), PITCH_POINTS, pitch(0), [p(PITCH_TIME) / 100.0, p(PITCH), p(PITCH_CURVE) / 100.0], |hz| hz.max(1.0).log2())
    }

    pub fn points(&self) -> &[[f64; 3]] {
        &self.points[..self.len]
    }

    /// How the way to its point `k` bends that is at `value` in its middle.
    pub fn bend_through(&self, k: usize, value: f64) -> f64 {
        let (a, b) = (self.points[k - 1][1], self.points[k][1]);
        let off = |c: f64| (a.min(b) + (b - a).abs() * height(0.5, b > a, c) - value).abs();
        (-100..=100).map(|c| c as f64 / 100.0).min_by(|a, b| off(*a).total_cmp(&off(*b))).unwrap_or(0.0)
    }

    pub fn at(&self, x: f64) -> f64 {
        let points = self.points();
        let Some(k) = points.iter().position(|p| p[0] > x) else { return points[self.len - 1][1] };
        let Some(before) = k.checked_sub(1) else { return points[0][1] };
        let ([from, a, _], [to, b, curve]) = (points[before], points[k]);
        let (from, to) = (along(from), along(to));
        a.min(b) + (b - a).abs() * height((along(x) - from) / (to - from), b > a, curve)
    }
}

/// What the Kick Synth was until it was made anew: its settings, to be read from songs, presets and
/// kits saved with it and drawn as the points they come to.
pub mod old {
    use super::*;

    /// A parameter only it had, by which its settings are told from the ones there are.
    pub const TELLS: &str = "Sweep Time";

    pub fn params() -> Vec<Param> {
        let share = |name: &str, default: f32| Param::new(name, 0.0, 100.0, default, "%");
        let time = |name: &str, min: f32, max: f32, default: f32| Param::with_curve(name, min, max, default, "ms", Curve::Square);
        let hertz = |name: &str, min: f32, max: f32, default: f32| Param::with_curve(name, min, max, default, "Hz", Curve::Log);
        vec![
            Param::choice("Click Type", &CLICKS, 1),
            share("Click Level", 45.0),
            time("Click Decay", 1.0, 200.0, 12.0),
            hertz("Click Tone", 200.0, 16000.0, 4000.0),
            share("Sub Level", 90.0),
            hertz("Pitch", 25.0, 150.0, 48.0),
            Param::choice("Key Track", &["Off", "On"], 0),
            Param::new("Sweep", 0.0, 48.0, 30.0, "st"),
            time(TELLS, 2.0, 400.0, 45.0),
            Param::new("Sweep Curve", -100.0, 100.0, 40.0, "%"),
            share("Shape", 0.0),
            time("Attack", 0.0, 50.0, 0.5),
            time("Hold", 0.0, 500.0, 40.0),
            time("Decay", 10.0, 3000.0, 380.0),
            Param::new("Curve", -100.0, 100.0, 30.0, "%"),
            Param::choice("Drive Mode", &["Soft", "Hard", "Fold"], 0),
            share("Drive", 20.0),
            share("Crush", 0.0),
            hertz("Tone", 200.0, 20000.0, 20000.0),
            share("Velocity", 60.0),
            Param::new("Output", -24.0, 6.0, 0.0, "dB"),
            Param::new("Bend", -36.0, 36.0, 0.0, "st"),
            time("Bend Time", 5.0, 1000.0, 150.0),
            share("Knock Level", 0.0),
            Param::with_curve("Knock Ratio", 1.0, 8.0, 2.5, "×", Curve::Log),
            time("Knock Decay", 2.0, 300.0, 30.0),
            share("Knock FM", 0.0),
            share("Vel Sweep", 0.0),
            share("Vel Click", 0.0),
            share("Vel Drive", 0.0),
            share("Vel Decay", 0.0),
            share("Variation", 0.0),
            Param::choice("Gate", &["Off", "On"], 0),
            time("Release", 5.0, 1000.0, 60.0),
            time("Glide", 0.0, 500.0, 0.0),
            share("Rumble Level", 0.0),
            time("Rumble Decay", 50.0, 2000.0, 800.0),
            hertz("Rumble Tone", 60.0, 2000.0, 250.0),
            share("Punch", 0.0),
            hertz("Low Cut", 10.0, 120.0, 10.0),
            share("Width", 0.0),
        ]
    }

    /// How its falls went: 1 to 0 over their time, bent by a power.
    fn fall(x: f64, curve: f64) -> f64 {
        (1.0 - x.clamp(0.0, 1.0)).powf(2f64.powf(curve * 3.0))
    }

    /// The bend of the way between two points that keeps it nearest to `line`.
    fn nearest(line: &impl Fn(f64) -> f64, [from, to]: [f64; 2]) -> f64 {
        let (a, b, u) = (line(from), line(to), [along(from), along(to)]);
        let off = |curve: f64| (1..8).map(|k| k as f64 / 8.0).map(|x| (a.min(b) + (b - a).abs() * height(x, b > a, curve) - line(share(u[0] + (u[1] - u[0]) * x))).powi(2)).sum::<f64>();
        (-20..=20).map(|c| c as f64 / 20.0).min_by(|a, b| off(*a).total_cmp(&off(*b))).unwrap_or(0.0)
    }

    /// The parameters there are, as near as they come to `was`, its own.
    pub fn converted(was: &[Param]) -> Vec<Param> {
        let v = |name: &str| was.iter().find(|p| p.name == name).map_or(0.0, |p| p.denormalize(p.value) as f64);
        let mut params = super::params();
        // What is called and means the same.
        for p in &mut params {
            if let Some(old) = was.iter().find(|old| old.name == p.name && old.min == p.min && old.max == p.max && p.name != "Drive") {
                p.value = old.value;
            }
        }
        let mut set = |i: usize, real: f64| params[i].value = params[i].normalize(real as f32);
        let (attack, hold, decay) = (v("Attack"), v("Hold"), v("Decay"));
        let length = (attack + hold + decay).clamp(50.0, 5000.0);
        set(PITCH, v("Pitch"));
        set(LENGTH, length);
        set(SUB_LEVEL, v("Sub Level"));
        let level = |x: f64| {
            let t = x * length;
            if t < attack { t / attack } else { fall((t - attack - hold) / decay, v("Curve") / 100.0) }
        };
        let held = attack + hold;
        let at = [attack, held, held + decay * 0.12, held + decay * 0.35, held + decay * 0.65].map(|t| (t / length).min(1.0));
        set(AMP_START, if attack > 0.0 { 0.0 } else { 100.0 });
        set(AMP_POINTS, at.len() as f64);
        let mut from = 0.0;
        for (k, to) in at.into_iter().enumerate() {
            set(amp(k) + TIME, to * 100.0);
            set(amp(k) + VALUE, level(to) * 100.0);
            set(amp(k) + BEND, nearest(&level, [from, to]) * 100.0);
            from = to;
        }
        set(AMP_CURVE, nearest(&level, [from, 1.0]) * 100.0);
        let (sweep, bend, base) = ([v("Sweep"), v(TELLS), v("Sweep Curve") / 100.0], [v("Bend"), v("Bend Time"), 0.6], v("Pitch").max(1.0));
        let semis = |x: f64| [sweep, bend].iter().map(|[by, time, curve]| by * fall(x * length / time.max(1.0), *curve)).sum::<f64>();
        let hz = |x: f64| base * 2f64.powf(semis(x) / 12.0);
        let settles = (sweep[1].max(if bend[0] != 0.0 { bend[1] } else { 0.0 }) / length).min(1.0);
        let shares = if bend[0] != 0.0 { [0.03, 0.08, 0.16, 0.3, 0.5, 0.75] } else { [0.06, 0.16, 0.3, 0.46, 0.64, 0.82] };
        set(PITCH_START, hz(0.0));
        set(PITCH_POINTS, POINTS as f64);
        let log = |x: f64| hz(x).log2();
        let mut from = 0.0;
        for (k, share) in shares.into_iter().enumerate() {
            let to = settles * share;
            set(pitch(k) + TIME, to * 100.0);
            set(pitch(k) + VALUE, hz(to));
            set(pitch(k) + BEND, nearest(&log, [from, to]) * 100.0);
            from = to;
        }
        set(PITCH_TIME, settles * 100.0);
        set(PITCH_CURVE, nearest(&log, [from, settles]) * 100.0);
        // The knock is a partial; it was over a body whose level it didn't take from.
        set(HARMONICS, v("Knock Level") * 0.7);
        set(partial(0) + RATIO, v("Knock Ratio"));
        // It fell by 8.7 dB in its decay, a partial by 60 over the logarithm at 100 %.
        set(partial(0) + DECAY, (8.7 / 60.0 / along(v("Knock Decay") / length) * 100.0).min(100.0));
        set(DRIVE_TYPE, [0.0, 4.0, 2.0][(v("Drive Mode").round() as usize).min(2)]);
        set(DRIVE, v("Drive"));
        set(DRIVE_MIX, if v("Drive") > 0.0 { 100.0 } else { 0.0 });
        set(VEL_PITCH, v("Vel Sweep"));
        set(LIMIT, 3.0 + v("Punch") * 0.03);
        // Its click was at its loudest at once, with nothing under or after it, and its noise louder the
        // higher its tone.
        for i in [CLICK_ATTACK, CLICK_KNOCK, CLICK_TAIL] {
            set(i, 0.0);
        }
        set(CLICK_FOCUS, focus(1.4) * 100.0);
        if v("Click Type").round() as usize == 0 {
            set(CLICK_LEVEL, (v("Click Level") * (v("Click Tone") / CLICK_SET_AT).sqrt()).min(100.0));
        }
        params
    }

    /// Where its Pitch at a share of its range is in that there is, and how much of that is as far.
    pub fn pitch_at(at: f32) -> f32 {
        let (was, is) = (super::params().swap_remove(PITCH), params().swap_remove(5));
        was.normalize(is.denormalize(at))
    }

    pub fn pitch_reach(amount: f32) -> f32 {
        amount * (pitch_at(1.0) - pitch_at(0.0))
    }

    /// `values`, each a share of its range, in the order it had its parameters, as those there are.
    pub fn from_values(values: &[f32]) -> Vec<f32> {
        let mut was = params();
        for (p, v) in was.iter_mut().zip(values) {
            p.value = v.clamp(0.0, 1.0);
        }
        converted(&was).iter().map(|p| p.value).collect()
    }

    /// What a preset or a kit has of it, names and values as written, as what there is has them; none for
    /// what isn't its.
    pub fn from_written<S: AsRef<str>>(written: &[(S, S)]) -> Option<Vec<Param>> {
        written.iter().find(|(name, _)| name.as_ref() == TELLS)?;
        let mut was = params();
        for (name, value) in written {
            if let Some(p) = was.iter_mut().find(|p| p.name == name.as_ref())
                && let Some(value) = p.read(value.as_ref())
            {
                p.value = value;
            }
        }
        Some(converted(&was))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Kick 3 1.x renders of a level from full to nothing over a second and the other way, at
    /// these shares of it.
    #[test]
    fn a_way_between_two_points_goes_as_kick_3_has_it() {
        let near = |curve: f64, rises: bool, at: &[(f64, f64)]| {
            for (x, level) in at {
                let is = height(along(*x), rises, curve);
                assert!((is - level).abs() < 0.012, "{curve} at {x}: {is:.3}, there {level}");
            }
        };
        near(0.0, false, &[(0.05, 0.665), (0.1, 0.529), (0.2, 0.377), (0.3, 0.285), (0.5, 0.165), (0.7, 0.085), (0.9, 0.025)]);
        near(-1.0, true, &[(0.05, 0.062), (0.1, 0.132), (0.2, 0.255), (0.3, 0.363), (0.5, 0.555), (0.7, 0.735), (0.9, 0.909)]);
        near(-0.5, true, &[(0.05, 0.112), (0.1, 0.209), (0.2, 0.360), (0.3, 0.478), (0.5, 0.664), (0.7, 0.815), (0.9, 0.941)]);
        near(0.0, true, &[(0.05, 0.336), (0.1, 0.472), (0.2, 0.622), (0.3, 0.715), (0.5, 0.833), (0.7, 0.915), (0.9, 0.973)]);
        near(0.5, true, &[(0.05, 0.590), (0.1, 0.741), (0.2, 0.861), (0.3, 0.916), (0.5, 0.964), (0.7, 0.987), (0.9, 0.996)]);
        near(1.0, true, &[(0.05, 0.701), (0.1, 0.829), (0.2, 0.919), (0.3, 0.957), (0.5, 0.984), (0.7, 0.996), (0.9, 0.999)]);
    }

    #[test]
    fn a_line_goes_through_its_points_in_order() {
        let line = Line::new(&[[0.0, 1.0, 0.0], [0.2, 0.5, 0.3], [0.2, 0.8, 0.0], [1.0, 0.0, 0.0]]);
        assert_eq!((line.at(0.0), line.at(0.2), line.at(1.0), line.at(2.0)), (1.0, 0.8, 0.0, 0.0));
        assert!((line.at(0.19999) - 0.5).abs() < 0.01, "two at once are a step");
        let mut p = params();
        for (i, v) in [(AMP_POINTS, 2.0), (amp(0) + TIME, 40.0), (amp(1) + TIME, 10.0), (amp(1) + VALUE, 30.0)] {
            p[i].value = p[i].normalize(v);
        }
        let line = Line::amp(|i| p[i].denormalize(p[i].value) as f64);
        assert_eq!(line.points().len(), 4);
        assert!((line.points()[2][0] - 0.4).abs() < 1e-5, "one dragged before the last stays after it");
    }

    #[test]
    fn what_was_saved_before_comes_out_as_it_was() {
        let mut was = old::params();
        for (name, v) in [("Attack", 2.0), ("Hold", 60.0), ("Decay", 700.0), ("Curve", 30.0), ("Sweep", 28.0), (old::TELLS, 60.0), ("Bend", 5.0), ("Bend Time", 200.0), ("Pitch", 44.0), ("Click Level", 33.0), ("Output", -4.0)] {
            let p = was.iter_mut().find(|p| p.name == name).unwrap();
            p.value = p.normalize(v);
        }
        let new = old::converted(&was);
        let v = |i: usize| new[i].denormalize(new[i].value) as f64;
        assert!((v(LENGTH) - 762.0).abs() < 1.0 && (v(CLICK_LEVEL) - 33.0).abs() < 0.01 && (v(OUTPUT) + 4.0).abs() < 0.01 && (v(PITCH) - 44.0).abs() < 0.01);
        assert_eq!(old::from_values(&was.iter().map(|p| p.value).collect::<Vec<_>>()), new.iter().map(|p| p.value).collect::<Vec<_>>());
        let written: Vec<(String, String)> = was.iter().map(|p| (p.name.clone(), p.written())).collect();
        assert!(old::from_written(&written).unwrap().iter().zip(&new).all(|(a, b)| (a.value - b.value).abs() < 1e-3));
        assert!(old::from_written(&new.iter().map(|p| (p.name.clone(), p.written())).collect::<Vec<_>>()).is_none(), "what there is stays");
        assert!((new[PITCH].denormalize(old::pitch_at(0.5)) - (25.0f32 * 150.0).sqrt()).abs() < 0.1);
        let (amp, pitch) = (Line::amp(v), Line::pitch(v));
        for t in [1.0, 20.0, 60.0, 100.0, 200.0, 300.0, 450.0, 600.0, 740.0] {
            let x = t / 762.0;
            let level = if t < 2.0 { t / 2.0 } else if t < 62.0 { 1.0 } else { (1.0 - (t - 62.0) / 700.0f64).powf(2f64.powf(0.9)) };
            assert!((amp.at(x) - level).abs() < 0.03, "{t} ms: {} was {level}", amp.at(x));
            let fall = |time: f64, c: f64| (1.0 - t / time).max(0.0).powf(2f64.powf(c * 3.0));
            let semis = 28.0 * fall(60.0, 0.4) + 5.0 * fall(200.0, 0.6);
            let is = (pitch.at(x) - 44f64.log2()) * 12.0;
            assert!((is - semis).abs() < 0.8, "{t} ms: {is} st was {semis}");
        }
    }
}
