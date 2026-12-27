//! What a script of either kind says things with: its knobs, lengths of time, and the numbers that
//! move and conditions, as the audio thread reckons them.

use serde::Deserialize;
use serde_json::Value as Json;

use crate::audio::draw::Draw;
use crate::model::{Bars, Param, ParamCurve, seconds_to_beats};

/// The most a number is reckoned with.
const MOST_OPS: usize = 256;
/// How deep a number is nested, which is how many are kept while it is reckoned.
const DEEP: usize = 24;

#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Knob {
    name: String,
    #[serde(default)]
    switch: bool,
    /// Whether it is a key of the keyboard.
    #[serde(default)]
    key: bool,
    default: f32,
    #[serde(default)]
    min: f32,
    #[serde(default)]
    max: f32,
    #[serde(default)]
    unit: String,
    #[serde(default)]
    whole: bool,
}

impl Knob {
    /// The parameter it is on the device.
    pub fn param(&self) -> Param {
        if self.switch {
            return Param::choice(&self.name, &["Off", "On"], self.default as usize);
        }
        if self.key {
            return Param::choice(&self.name, &(0..128).map(crate::model::pattern::note_name).collect::<Vec<_>>(), self.default as usize);
        }
        let unit = match self.unit.as_str() {
            "Percent" => "%",
            "Milliseconds" => "ms",
            "Semitones" => "st",
            "Seconds" => "s",
            "Decibels" => "dB",
            "Hertz" => "Hz",
            _ => "",
        };
        if self.whole {
            return Param::whole(&self.name, self.min, self.max, self.default, unit);
        }
        let curve = match unit {
            // An octave is as far on the knob wherever it is.
            "Hz" if self.min > 0.0 => ParamCurve::Log,
            _ => ParamCurve::Linear,
        };
        Param::with_curve(&self.name, self.min, self.max, self.default, unit, curve)
    }
}

/// What lengths of time go by: where the song's bars are, and its tempo.
#[derive(Clone, Copy)]
pub struct Song<'a> {
    pub bars: &'a Bars,
    pub tempo: f64,
}

/// A length of time in beats, bars and seconds; where it is a note value, which one and how it is played, as
/// `model::note_value` takes them.
#[derive(Clone, Copy, PartialEq, Debug, Deserialize)]
pub struct Span {
    beats: f64,
    bars: f64,
    #[serde(default)]
    seconds: f64,
    #[serde(default)]
    pub index: usize,
    #[serde(default)]
    pub feel: usize,
}

impl Span {
    /// The shortest there is, in beats: what is over sooner would be a sound of its own.
    const LEAST: f64 = 1.0 / 64.0;

    /// How many beats it is at `place`.
    pub fn beats(&self, song: &Song, place: f64) -> f64 {
        self.exactly(song, place).max(Self::LEAST)
    }

    /// The same, however short.
    pub fn exactly(&self, song: &Song, place: f64) -> f64 {
        self.beats + if self.bars > 0.0 { self.bars * song.bars.beats_per_bar(place) } else { 0.0 } + seconds_to_beats(self.seconds, song.tempo)
    }

    /// Where the one that `place` is in starts, and how long it is: they follow one another from the
    /// song's start, bars from where their section starts.
    pub fn around(&self, song: &Song, place: f64) -> (f64, f64) {
        if self.bars >= 1.0 && self.bars.fract() == 0.0 {
            let (start, end) = song.bars.group_at(place, self.bars as i64);
            return (start, end - start);
        }
        let origin = if self.bars > 0.0 { song.bars.bar_at(place).1 } else { 0.0 };
        let long = self.beats(song, place);
        (origin + ((place - origin) / long + 1e-9).floor() * long, long)
    }
}

/// Where and for what a number is reckoned.
#[derive(Clone, Copy)]
pub struct At<'a> {
    pub knobs: &'a [f32],
    pub song: Song<'a>,
    /// Where in the song, as it is written.
    pub place: f64,
    /// Where what is drawn is drawn from: the place, or for what repeats that in its first pass.
    pub drawn: f64,
    pub pitch: u8,
    pub velocity: f64,
    pub draw: Draw,
    /// How loud what a sound's script follows is, and how many turns each of its waves has made there.
    pub heard: &'a [f64],
    pub turns: &'a [f64],
    pub played: Played<'a>,
}

/// The note an instrument's script plays, where it is by now: what key it sounds as, gliding and bent,
/// how far that is pressed and slid (0 to 1), and how far each of its envelopes is.
#[derive(Clone, Copy, Default)]
pub struct Played<'a> {
    pub key: f64,
    pub pressure: f64,
    pub slide: f64,
    pub envelopes: &'a [f64],
}

#[derive(Clone, PartialEq, Debug)]
enum Op {
    Number(f64),
    Knob(usize),
    Velocity,
    Pitch,
    Beat,
    Bar,
    Plus,
    Minus,
    Times,
    Above,
    Either,
    Not,
    Draw(u32),
    /// How far through it is, from 0 to 1.
    Phase(Span),
    Wave(Wave, Span),
    Sequence(Vec<f64>, Span),
    InBar(i64, i64),
    OnGrid(Span),
    /// The first number to the power of the second.
    Power,
    /// The lesser of two, and the greater.
    Least,
    Most,
    /// How loud the `n`th of what is followed is, and a wave of so many turns a second.
    Heard(usize),
    Turns(usize, Wave),
    /// Wanders between 0 and 1, to another place each time so long has gone by.
    Drift(u32, Span),
    /// The key the note being played sounds as, how far that is pressed and slid, and how far its `n`th
    /// envelope is.
    Played,
    Pressure,
    Slide,
    Envelope(usize),
}

/// The shape of a wave.
#[derive(Clone, Copy, PartialEq, Debug, Deserialize)]
pub enum Wave {
    Sine,
    Triangle,
    Square,
}

impl Wave {
    fn named(name: &Json) -> Self {
        match name.as_str() {
            Some("Triangle") => Wave::Triangle,
            Some("Square") => Wave::Square,
            _ => Wave::Sine,
        }
    }

    /// Where it is, from 0 to 1, `turn` of the way through it.
    fn at(self, turn: f64) -> f64 {
        match self {
            Wave::Sine => 0.5 - 0.5 * (turn * std::f64::consts::TAU).cos(),
            Wave::Triangle => 1.0 - (2.0 * turn - 1.0).abs(),
            Wave::Square => (turn < 0.5) as u8 as f64,
        }
    }
}

/// How near to a line of a grid a note is on it, in beats.
const NEAR: f64 = 1.0 / 48.0;

/// A number that may move, or a condition (1 where it is so, else 0): what it is reckoned with, in
/// the order it is.
#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(try_from = "Json")]
pub struct Value(Vec<Op>);

impl TryFrom<Json> for Value {
    type Error = String;

    fn try_from(json: Json) -> Result<Self, String> {
        let mut ops = Vec::new();
        reckon(&json, &mut ops, 0)?;
        Ok(Self(ops))
    }
}

fn reckon(json: &Json, ops: &mut Vec<Op>, deep: usize) -> Result<(), String> {
    if deep >= DEEP || ops.len() >= MOST_OPS {
        return Err("A number is made of too much".into());
    }
    if let Some(n) = json.as_f64() {
        ops.push(Op::Number(n));
        return Ok(());
    }
    let part = |key: &str| json.get(key).ok_or_else(|| format!("no {key} in a number"));
    let span = |key: &str| serde_json::from_value::<Span>(part(key)?.clone()).map_err(|e| e.to_string());
    let count = |key: &str| part(key)?.as_f64().map(|n| n as i64).ok_or_else(|| format!("{key} is no number"));
    let op = part("op")?.as_str().unwrap_or_default();
    let two = |op: Op, ops: &mut Vec<Op>| {
        reckon(part("a")?, ops, deep + 1)?;
        reckon(part("b")?, ops, deep + 1)?;
        ops.push(op);
        Ok(())
    };
    let op = match op {
        "plus" => return two(Op::Plus, ops),
        "minus" => return two(Op::Minus, ops),
        "times" => return two(Op::Times, ops),
        "above" => return two(Op::Above, ops),
        "either" => return two(Op::Either, ops),
        "power" => return two(Op::Power, ops),
        "least" => return two(Op::Least, ops),
        "most" => return two(Op::Most, ops),
        "not" => {
            reckon(part("a")?, ops, deep + 1)?;
            Op::Not
        }
        "knob" => Op::Knob(count("a")? as usize),
        "velocity" => Op::Velocity,
        "played" => Op::Played,
        "pressure" => Op::Pressure,
        "slide" => Op::Slide,
        "envelope" => Op::Envelope(count("a")? as usize),
        "pitch" => Op::Pitch,
        "beat" => Op::Beat,
        "bar" => Op::Bar,
        "draw" => Op::Draw(count("a")? as u32),
        "phase" => Op::Phase(span("a")?),
        "wave" => Op::Wave(Wave::named(part("shape")?), span("a")?),
        "heard" => Op::Heard(count("a")? as usize),
        "turns" => Op::Turns(count("a")? as usize, Wave::named(part("shape")?)),
        "drift" => Op::Drift(count("b")? as u32, span("a")?),
        "sequence" => Op::Sequence(part("b")?.as_array().ok_or("a sequence has values")?.iter().filter_map(Json::as_f64).collect(), span("a")?),
        "in_bar" => Op::InBar(count("a")?, count("b")?.max(1)),
        "on_grid" => Op::OnGrid(span("a")?),
        other => return Err(format!("no way to reckon {other}")),
    };
    ops.push(op);
    Ok(())
}

impl Value {
    pub fn at(&self, at: &At) -> f64 {
        let mut kept = [0f64; DEEP + 2];
        let mut n = 0;
        for op in &self.0 {
            let phase = |span: &Span| {
                let (start, long) = span.around(&at.song, at.place);
                ((at.place - start) / long).clamp(0.0, 1.0)
            };
            let truth = |is: bool| is as u8 as f64;
            let two = |f: fn(f64, f64) -> f64| f(kept[n - 2], kept[n - 1]);
            let (took, value) = match op {
                Op::Number(x) => (0, *x),
                Op::Knob(i) => (0, at.knobs.get(*i).copied().unwrap_or(0.0) as f64),
                Op::Velocity => (0, at.velocity),
                Op::Pitch => (0, at.pitch as f64),
                Op::Played => (0, at.played.key),
                Op::Pressure => (0, at.played.pressure),
                Op::Slide => (0, at.played.slide),
                Op::Envelope(i) => (0, at.played.envelopes.get(*i).copied().unwrap_or(0.0)),
                Op::Beat => (0, (at.place - at.song.bars.bar_at(at.place).1).max(0.0)),
                Op::Bar => (0, (at.song.bars.bar_at(at.place).0 + 1) as f64),
                Op::Plus => (2, two(|a, b| a + b)),
                Op::Minus => (2, two(|a, b| a - b)),
                Op::Times => (2, two(|a, b| a * b)),
                Op::Above => (2, two(|a, b| (a > b) as u8 as f64)),
                Op::Either => (2, two(f64::max)),
                Op::Not => (1, 1.0 - kept[n - 1]),
                Op::Draw(which) => (0, at.draw.of(*which).at(at.drawn).on(at.pitch).even()),
                Op::Phase(span) => (0, phase(span)),
                Op::Wave(shape, span) => (0, shape.at(phase(span))),
                Op::Least => (2, two(f64::min)),
                Op::Most => (2, two(f64::max)),
                Op::Power => (2, two(|a, b| a.max(0.0).powf(b))),
                Op::Heard(i) => (0, at.heard.get(*i).copied().unwrap_or(0.0)),
                Op::Turns(i, shape) => (0, shape.at(at.turns.get(*i).map_or(0.0, |t| t.rem_euclid(1.0)))),
                Op::Drift(seed, span) => {
                    let (start, long) = span.around(&at.song, at.place);
                    let there = |beat: f64| at.draw.of(*seed).at(beat).even();
                    let (from, to, t) = (there(start), there(start + long), phase(span));
                    (0, from + (to - from) * t * t * (3.0 - 2.0 * t))
                }
                Op::Sequence(values, step) => {
                    let k = (at.place / step.beats(&at.song, at.place) + 1e-6).floor() as i64;
                    (0, values.get(k.rem_euclid(values.len().max(1) as i64) as usize).copied().unwrap_or(0.0))
                }
                Op::InBar(which, of) => (0, truth(at.song.bars.bar_at(at.place).0.rem_euclid(*of) == which - 1)),
                Op::OnGrid(grid) => {
                    let (start, long) = grid.around(&at.song, at.place);
                    let into = at.place - start;
                    (0, truth(into < NEAR || long - into < NEAR))
                }
            };
            n -= took;
            kept[n] = value;
            n += 1;
        }
        kept[0]
    }

    /// The number it always is, if it doesn't move.
    pub fn still(&self) -> Option<f64> {
        if let [Op::Number(n)] = self.0[..] { Some(n) } else { None }
    }

    /// Which of the sounds followed it goes by, and which waves that turn at their own speed.
    pub fn heard(&self) -> impl Iterator<Item = usize> {
        self.0.iter().filter_map(|op| if let Op::Heard(i) = op { Some(*i) } else { None })
    }

    pub fn turning(&self) -> impl Iterator<Item = usize> {
        self.0.iter().filter_map(|op| if let Op::Turns(i, _) = op { Some(*i) } else { None })
    }

    /// Which of a note's envelopes it goes by.
    pub fn enveloped(&self) -> impl Iterator<Item = usize> {
        self.0.iter().filter_map(|op| if let Op::Envelope(i) = op { Some(*i) } else { None })
    }

    /// Whether it is another one for each note.
    pub fn of_note(&self) -> bool {
        self.0.iter().any(|op| matches!(op, Op::Velocity | Op::Pitch | Op::Draw(_) | Op::Played | Op::Pressure | Op::Slide | Op::Envelope(_)))
    }

    pub fn is(&self, at: &At) -> bool {
        self.at(at) > 0.0
    }
}

