//! The Beat Repeat's parameters, and what they come to over the song: where it catches (`Settings::
//! line_from`, `fires`) and the pieces what it caught is repeated in (`first`, `after`). All of it
//! follows from where it is in the song alone, what is drawn too, so it is the same every time it is
//! played, rendered and in the editor's picture. Beats here are as written: the song's swing is
//! heard through on top.

use super::division::{self, Feel, Value};
use super::{Bars, Param};
use crate::audio::dsp::scrambled;

/// How often it may catch, and how far into that, in sixteenths; how likely it does, and which of
/// all the ways the dice can fall it takes.
pub const INTERVAL: usize = 0;
pub const OFFSET: usize = 1;
pub const CHANCE: usize = 2;
/// How long a repeat lasts, in sixteenths, what was caught first and all.
pub const LENGTH: usize = 3;
/// How long a piece is, a note value and its feel; how many are cut otherwise; how many times they
/// halve over the repeat (below 0 double), and whether on the grid or evenly.
pub const GRID: usize = 4;
pub const FEEL: usize = 5;
pub const VARIATION: usize = 6;
pub const ACCELERATE: usize = 7;
pub const RAMP: usize = 8;
/// How much of each piece sounds, and what each repeat is against the one before it: quieter, lower
/// or higher; how many play backwards.
pub const GATE: usize = 9;
pub const DECAY: usize = 10;
pub const PITCH: usize = 11;
pub const REVERSE: usize = 12;
/// The filter over the repeats, and how far each moves its cutoff.
pub const FILTER: usize = 13;
pub const CUTOFF: usize = 14;
pub const RESONANCE: usize = 15;
pub const CUTOFF_STEP: usize = 16;
pub const MODE: usize = 17;
/// Catches now, and repeats until it is off.
pub const HOLD: usize = 18;
pub const SMOOTH: usize = 19;
pub const SEED: usize = 20;
pub const MIX: usize = 21;

pub const INTERVALS: [&str; 6] = ["1/8", "1/4", "1/2", "1 bar", "2 bars", "4 bars"];
/// The first interval that is bars, and how many beats those before it are.
const BARS: usize = 3;
const BEATS: [f64; BARS] = [0.5, 1.0, 2.0];
pub const RAMPS: [&str; 2] = ["On Grid", "Even"];
/// The repeats over the sound, in place of it, or alone.
pub const MODES: [&str; 3] = ["Mix", "Insert", "Only Repeats"];
pub const MIXED: usize = 0;
pub const ONLY: usize = 2;

/// A sixteenth, in beats.
pub const SIXTEENTH: f64 = 0.25;
/// The shortest piece, in beats: a 1/128.
const SHORTEST: f64 = 1.0 / 32.0;
/// How far from what it caught a repeat is taken down and up at most, in semitones.
const LOWEST: f64 = -36.0;
const HIGHEST: f64 = 24.0;
/// Nearer than this, in beats, two places are one.
const SAME: f64 = 1e-6;

/// The filter over the repeats: none, or one of the kinds there are.
fn filters() -> Vec<&'static str> {
    std::iter::once("Off").chain(super::filter::KINDS).collect()
}

/// The note values a piece may be: a whole note to a 64th.
pub fn grids() -> Vec<Value> {
    division::notes(1, 64)
}

pub(super) fn params() -> Vec<Param> {
    use super::device::Curve;
    let grids: Vec<String> = grids().into_iter().map(|v| v.name).collect();
    vec![
        Param::choice("Interval", &INTERVALS, 3),
        Param::with_curve("Offset", 0.0, 63.0, 12.0, "× 1/16", Curve::Steps),
        Param::new("Chance", 0.0, 100.0, 100.0, "%"),
        Param::with_curve("Length", 1.0, 64.0, 4.0, "× 1/16", Curve::Steps),
        Param::choice("Grid", &grids, 4),
        Param::choice("Feel", &super::device::feel_names(), 0),
        Param::new("Variation", 0.0, 100.0, 0.0, "%"),
        Param::new("Accelerate", -4.0, 4.0, 0.0, "oct"),
        Param::choice("Ramp", &RAMPS, 0),
        Param::new("Gate", 5.0, 100.0, 100.0, "%"),
        Param::new("Decay", 0.0, 24.0, 0.0, "dB"),
        Param::new("Pitch", -12.0, 12.0, 0.0, "st"),
        Param::new("Reverse", 0.0, 100.0, 0.0, "%"),
        Param::choice("Filter", &filters(), 0),
        Param::with_curve("Cutoff", 20.0, 20000.0, 2000.0, "Hz", Curve::Log),
        Param::new("Resonance", 0.0, 100.0, 20.0, "%"),
        Param::new("Cutoff Step", -24.0, 24.0, 0.0, "st"),
        Param::choice("Mode", &MODES, 1),
        Param::choice("Hold", &["Off", "On"], 0),
        Param::with_curve("Smooth", 1.0, 20.0, 5.0, "ms", Curve::Log),
        Param::with_curve("Seed", 0.0, 99.0, 0.0, "", Curve::Steps),
        Param::new("Mix", 0.0, 100.0, 100.0, "%"),
    ]
}

/// What is drawn for a place in the song, each its own.
#[derive(Clone, Copy)]
enum Dice {
    Catch,
    Cut,
    Parts,
    Backwards,
}

/// What the parameters come to for where it catches and what it makes of it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Settings {
    interval: usize,
    offset: f64,
    chance: f64,
    seed: u64,
    /// How long a repeat lasts and a piece is, in beats.
    pub length: f64,
    pub grid: f64,
    variation: f64,
    accelerate: f64,
    evenly: bool,
    pub gate: f64,
    decay: f64,
    pitch: f64,
    reverse: f64,
    cutoff_step: f64,
    pub hold: bool,
}

/// A piece of a repeat.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Piece {
    /// Which it is; the first, 0, is the sound itself as it is caught.
    pub index: u32,
    /// How far after the repeat's start it starts, and how long it is.
    pub from: f64,
    pub length: f64,
    /// Whether it plays backwards, how loud against what was caught (in dB), how much higher, and
    /// how much further up the filter's cutoff is (in semitones).
    pub backwards: bool,
    pub level: f64,
    pub semitones: f64,
    pub cutoff: f64,
    /// How many more of its length the stretch it was cut from has.
    more: u32,
}

impl Piece {
    pub fn end(&self) -> f64 {
        self.from + self.length
    }
}

impl Settings {
    /// From the real values of a device's parameters.
    pub fn read(params: &[f32]) -> Self {
        let p = |i: usize| params.get(i).copied().unwrap_or(0.0) as f64;
        let share = |i: usize| (p(i) / 100.0).clamp(0.0, 1.0);
        let values = [4.0, 2.0, 1.0, 0.5, 0.25, 0.125, 0.0625];
        let value = values[(p(GRID).round().max(0.0) as usize).min(values.len() - 1)];
        Self {
            interval: (p(INTERVAL).round().max(0.0) as usize).min(INTERVALS.len() - 1),
            offset: p(OFFSET).round().max(0.0) * SIXTEENTH,
            chance: share(CHANCE),
            seed: p(SEED).round().max(0.0) as u64,
            length: p(LENGTH).round().max(1.0) * SIXTEENTH,
            grid: value * Feel::ALL[(p(FEEL).round().max(0.0) as usize).min(2)].factor(),
            variation: share(VARIATION),
            accelerate: p(ACCELERATE).clamp(-4.0, 4.0),
            evenly: p(RAMP) >= 0.5,
            gate: share(GATE),
            decay: p(DECAY).max(0.0),
            pitch: p(PITCH),
            reverse: share(REVERSE),
            cutoff_step: p(CUTOFF_STEP),
            hold: p(HOLD) >= 0.5,
        }
    }

    /// How the dice fall for `at` in the song, from 0 to 1.
    fn draw(&self, at: f64, dice: Dice) -> f64 {
        let tick = (at * 960.0).round() as i64 as u64;
        scrambled(tick ^ ((dice as u64 + 1) << 44) ^ (self.seed << 52)) as f64 / u32::MAX as f64
    }

    /// The interval `beat` is in: note values start over with each bar, bars with each section.
    pub fn interval_at(&self, bars: &Bars, beat: f64) -> (f64, f64) {
        if self.interval >= BARS {
            return bars.group_at(beat, 1 << (self.interval - BARS));
        }
        let (long, (_, bar, _)) = (BEATS[self.interval], bars.bar_at(beat));
        let start = bar + ((beat - bar) / long + 1e-9).floor() * long;
        (start, (start + long).min(bars.bar_end(beat)))
    }

    /// The first place from `beat` on where it may catch.
    pub fn line_from(&self, bars: &Bars, beat: f64) -> f64 {
        let mut at = beat;
        // One cut short by the next bar or section may have none.
        for _ in 0..64 {
            let (start, end) = self.interval_at(bars, at);
            let line = start + self.offset_in(bars, at);
            if line >= beat - SAME && line < end - SAME {
                return line;
            }
            at = end;
        }
        f64::INFINITY
    }

    /// How far into the interval at `beat` it catches: the offset, going round in a shorter one.
    fn offset_in(&self, bars: &Bars, beat: f64) -> f64 {
        let long = if self.interval >= BARS { (1 << (self.interval - BARS)) as f64 * bars.beats_per_bar(beat) } else { BEATS[self.interval] };
        self.offset % long
    }

    /// Whether it catches at `line`, one of its places.
    pub fn fires(&self, line: f64) -> bool {
        self.chance >= 1.0 || self.draw(line, Dice::Catch) < self.chance
    }

    /// Where the repeat going on at `beat` was caught, when one is: each goes on for its length or
    /// until the next is caught.
    pub fn going_on(&self, bars: &Bars, beat: f64) -> Option<f64> {
        let mut found = None;
        let mut at = (beat - self.length).max(0.0);
        loop {
            let line = self.line_from(bars, at);
            if line > beat + SAME {
                return found;
            }
            if self.fires(line) && beat < line + self.length - SAME {
                found = Some(line);
            }
            at = line + SAME * 4.0;
        }
    }

    /// The line of the grid at or before `beat`, counted from its bar's start: where a hold catches.
    pub fn grid_line(&self, bars: &Bars, beat: f64) -> f64 {
        let (_, bar, _) = bars.bar_at(beat);
        bar + ((beat - bar) / self.grid + 1e-6).floor() * self.grid
    }

    /// The first piece of a repeat caught at `start`: the sound itself.
    pub fn first(&self, start: f64) -> Piece {
        self.piece(start, 0, 0.0)
    }

    /// The piece after `piece`.
    pub fn after(&self, start: f64, piece: &Piece) -> Piece {
        if piece.more > 0 {
            return Piece { more: piece.more - 1, ..self.made(start, piece.index + 1, piece.end(), piece.length) };
        }
        self.piece(start, piece.index + 1, piece.end())
    }

    /// Whether `other` cuts what is caught along another grid.
    pub fn recuts(&self, other: &Settings) -> bool {
        let cut = |s: &Settings| (s.grid, s.accelerate, s.evenly);
        cut(self) != cut(other)
    }

    /// Cuts `piece` short at the next line of the grid as it is now, `now` after the repeat's start:
    /// the grid was changed while it played.
    pub fn recut(&self, piece: &mut Piece, now: f64) {
        let grid = self.long(piece.from);
        let next = ((now / grid + 1e-6).floor() + 1.0) * grid;
        if next < piece.end() - SAME && next > piece.from + SAME {
            (piece.length, piece.more) = (next - piece.from, 0);
        }
    }

    /// The piece that starts a stretch of the grid `from` after `start`: all of it, or with
    /// Variation a part of it, or two.
    fn piece(&self, start: f64, index: u32, from: f64) -> Piece {
        let mut long = self.long(from);
        if !self.evenly {
            // From between the grid's lines (it was another until now) on to the next.
            let over = from % long;
            if over > SAME && long - over > SAME {
                long -= over;
            }
        }
        let mut parts = 1;
        if self.variation > 0.0 && self.draw(start + from, Dice::Cut) < self.variation {
            match (self.draw(start + from, Dice::Parts) * 3.0) as u32 {
                0 => long *= 2.0,
                1 => parts = 2,
                _ => parts = 4,
            }
            while parts > 1 && long / parts as f64 <= SHORTEST - SAME {
                parts /= 2;
            }
        }
        Piece { more: parts - 1, ..self.made(start, index, from, long / parts as f64) }
    }

    /// Piece `index`, from `from` after `start` and `length` long.
    fn made(&self, start: f64, index: u32, from: f64, length: f64) -> Piece {
        let k = index as f64;
        Piece {
            index,
            from,
            length,
            backwards: index > 0 && (self.reverse >= 1.0 || self.draw(start + from, Dice::Backwards) < self.reverse),
            level: -self.decay * k,
            semitones: (self.pitch * k).clamp(LOWEST, HIGHEST),
            cutoff: self.cutoff_step * k,
            more: 0,
        }
    }

    /// How long a piece `from` after the start is, as the grid has it by then. On the grid it halves
    /// half way, again half way through the rest, and so on; slowing down, the same backwards.
    /// Evenly it changes with every piece, and as many as nearest fit come out even at the end.
    fn long(&self, from: f64) -> f64 {
        let gone = (from / self.length).clamp(0.0, 1.0);
        if !self.evenly {
            let times = self.accelerate.round();
            let halved = if times >= 0.0 {
                if gone >= 1.0 { times } else { (1e-9 - (1.0 - gone).log2()).floor().min(times) }
            } else if gone <= 0.0 {
                0.0
            } else {
                -(1.0 - times + (gone.log2() + 1e-9).floor()).clamp(0.0, -times)
            };
            return (self.grid * (-halved).exp2()).max(SHORTEST);
        }
        if self.accelerate.abs() < 0.01 {
            return self.grid;
        }
        let bend = self.accelerate * std::f64::consts::LN_2;
        let fit = self.length / self.grid * (self.accelerate.exp2() - 1.0) / bend;
        let grid = self.grid * fit / fit.round().max(1.0);
        if gone >= 1.0 - 1e-6 {
            return (grid * (-self.accelerate).exp2()).max(SHORTEST);
        }
        let ends = (self.accelerate * gone).exp2() + grid * bend / self.length;
        let to = if ends > 0.0 { (self.length * ends.log2() / self.accelerate).min(self.length) } else { self.length };
        // What would be left over at the end belongs to the last one.
        let to = if self.length - to < SHORTEST * 0.5 { self.length } else { to };
        (to - from).max(SHORTEST)
    }

    /// The pieces of a repeat caught at `start` that start within `length` of it, the last cut short
    /// there: for a picture.
    pub fn pieces(&self, start: f64, length: f64) -> Vec<Piece> {
        let mut out = vec![self.first(start)];
        while let Some(last) = out.last()
            && last.end() < length - SAME
            && out.len() < 1024
        {
            out.push(self.after(start, last));
        }
        if let Some(last) = out.last_mut() {
            last.length = last.length.min(length - last.from);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Device, SWING_UNIT, Section, Uid};
    use super::*;

    /// The settings with `edits` in their own units, choices by index.
    fn with(edits: &[(usize, f32)]) -> Settings {
        let mut d = Device::create("Beat Repeat", Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        Settings::read(&d.params.iter().map(|p| p.denormalize(p.value)).collect::<Vec<_>>())
    }

    fn bars(sections: &[(f64, u32)]) -> Bars {
        Bars::new(&sections.iter().map(|(start, beats)| Section { start: *start, beats_per_bar: *beats, swing: 0.0, swing_unit: SWING_UNIT, scale: None }).collect::<Vec<_>>())
    }

    fn lines(s: &Settings, bars: &Bars, to: f64) -> Vec<f64> {
        let mut out = Vec::new();
        let mut at = 0.0;
        loop {
            let line = s.line_from(bars, at);
            if line > to {
                return out;
            }
            out.push(line);
            at = line + 0.01;
        }
    }

    fn lengths(s: &Settings, start: f64) -> Vec<f64> {
        s.pieces(start, s.length).iter().map(|p| (p.length * 1e6).round() / 1e6).collect()
    }

    #[test]
    fn the_grid_read_is_the_one_named() {
        let d = Device::create("Beat Repeat", Uid(1)).unwrap();
        for (i, v) in grids().iter().enumerate() {
            assert_eq!(d.params[GRID].labels[i], v.name);
            assert_eq!(with(&[(GRID, i as f32)]).grid, v.beats);
        }
        assert!((with(&[(FEEL, 2.0)]).grid - 1.0 / 6.0).abs() < 1e-9, "a sixteenth's triplet");
    }

    #[test]
    fn it_catches_where_the_interval_and_offset_have_it_in_every_bar() {
        let four = bars(&[(0.0, 4)]);
        assert_eq!(lines(&with(&[]), &four, 12.0), [3.0, 7.0, 11.0], "the last beat of each bar");
        assert_eq!(lines(&with(&[(INTERVAL, 4.0), (OFFSET, 28.0)]), &four, 20.0), [7.0, 15.0], "of every other one");
        assert_eq!(lines(&with(&[(INTERVAL, 1.0), (OFFSET, 14.0)]), &four, 3.0), [0.5, 1.5, 2.5], "going round in a beat");
        // Two bars of three, then one of four: each section counts from its start, and halves from
        // each bar's.
        let mixed = bars(&[(0.0, 3), (6.0, 4)]);
        assert_eq!(lines(&with(&[(OFFSET, 8.0)]), &mixed, 12.0), [2.0, 5.0, 8.0, 12.0]);
        assert_eq!(lines(&with(&[(INTERVAL, 2.0), (OFFSET, 0.0)]), &mixed, 9.0), [0.0, 2.0, 3.0, 5.0, 6.0, 8.0]);
        assert_eq!(lines(&with(&[(INTERVAL, 2.0), (OFFSET, 6.0)]), &mixed, 8.0), [1.5, 4.5, 7.5], "a half cut short by the bar has no place for it");
    }

    #[test]
    fn chance_is_drawn_from_the_place_in_the_song() {
        let four = bars(&[(0.0, 4)]);
        let s = with(&[(INTERVAL, 0.0), (OFFSET, 0.0), (CHANCE, 30.0)]);
        let caught: Vec<f64> = lines(&s, &four, 2000.0).into_iter().filter(|l| s.fires(*l)).collect();
        let share = caught.len() as f64 / 4001.0;
        assert!((share - 0.3).abs() < 0.03, "{share} of them");
        assert!(caught.iter().all(|l| s.fires(l + 1e-9)), "the same however it was come by");
        let other = with(&[(INTERVAL, 0.0), (OFFSET, 0.0), (CHANCE, 30.0), (SEED, 1.0)]);
        let both = caught.iter().filter(|l| other.fires(**l)).count() as f64 / caught.len() as f64;
        assert!((both - 0.3).abs() < 0.06, "another seed falls otherwise: {both} of them there too");
        // More chance catches where less did, and more.
        let more = with(&[(INTERVAL, 0.0), (OFFSET, 0.0), (CHANCE, 60.0)]);
        assert!(caught.iter().all(|l| more.fires(*l)));
        let never = with(&[(CHANCE, 0.0)]);
        assert!(!(0..4000).any(|k| never.fires(k as f64)));
    }

    #[test]
    fn a_repeat_goes_on_for_its_length_or_until_the_next() {
        let four = bars(&[(0.0, 4)]);
        let s = with(&[]);
        assert_eq!([2.9, 3.0, 3.9, 4.0].map(|b| s.going_on(&four, b)), [None, Some(3.0), Some(3.0), None]);
        let long = with(&[(INTERVAL, 1.0), (OFFSET, 0.0), (LENGTH, 10.0)]);
        assert_eq!(long.going_on(&four, 2.4), Some(2.0), "the one caught last");
    }

    #[test]
    fn pieces_fill_the_length_on_the_grid() {
        assert_eq!(lengths(&with(&[]), 3.0), [0.25; 4]);
        assert_eq!(lengths(&with(&[(GRID, 3.0), (LENGTH, 7.0)]), 0.0), [0.5, 0.5, 0.5, 0.25], "the last cut short");
        assert_eq!(lengths(&with(&[(GRID, 3.0), (LENGTH, 16.0), (ACCELERATE, 1.0)]), 0.0), [0.5, 0.5, 0.5, 0.5, 0.25, 0.25, 0.25, 0.25, 0.25, 0.25, 0.25, 0.25]);
        assert_eq!(lengths(&with(&[(GRID, 2.0), (LENGTH, 16.0), (ACCELERATE, 2.0)]), 0.0), [1.0, 1.0, 0.5, 0.5, 0.25, 0.25, 0.25, 0.25], "half way, then half way through the rest");
        assert_eq!(lengths(&with(&[(GRID, 4.0), (LENGTH, 16.0), (ACCELERATE, -2.0)]), 0.0), [0.25, 0.25, 0.25, 0.25, 0.5, 0.5, 1.0, 1.0], "and backwards");
    }

    #[test]
    fn evenly_they_change_with_each_and_come_out_even() {
        for (accelerate, length, grid) in [(2.0, 16.0, 3.0), (-2.0, 16.0, 5.0), (3.3, 8.0, 2.0), (-0.7, 12.0, 4.0), (4.0, 64.0, 2.0)] {
            let s = with(&[(RAMP, 1.0), (ACCELERATE, accelerate), (LENGTH, length), (GRID, grid)]);
            let all = lengths(&s, 0.0);
            assert!((all.iter().sum::<f64>() - s.length).abs() < 1e-4, "{accelerate}: {all:?}");
            for w in all.windows(2) {
                let k = w[1] / w[0];
                assert!(if accelerate > 0.0 { k < 1.0 + 1e-3 || w[1] <= SHORTEST * 1.5 } else { k > 1.0 - 1e-3 }, "{accelerate}: {all:?}");
            }
            let over = (all[0] / all[all.len() - 1]).log2();
            assert!(all.len() < 4 || (over - accelerate as f64).abs() < 0.8, "{accelerate} octaves: {over}");
        }
    }

    #[test]
    fn variation_cuts_some_of_the_grids_stretches_otherwise_and_stays_on_it() {
        let s = with(&[(GRID, 3.0), (LENGTH, 64.0), (VARIATION, 50.0)]);
        let mut cut = 0;
        let mut all = 0;
        for bar in 0..200 {
            let start = bar as f64 * 16.0;
            let pieces = s.pieces(start, 16.0);
            assert_eq!(pieces, s.pieces(start, 16.0), "the same every time");
            assert!((pieces.last().unwrap().end() - 16.0).abs() < 1e-9);
            for p in &pieces {
                assert!([1.0, 0.5, 0.25, 0.125].iter().any(|l| (p.length - l).abs() < 1e-9), "{p:?}");
                assert!((p.from / p.length.min(0.5)).fract().min(1.0 - (p.from / p.length.min(0.5)).fract()) < 1e-6, "on a line of its own grid: {p:?}");
                if (p.from * 2.0).fract() == 0.0 {
                    all += 1;
                    cut += (p.length != 0.5) as usize;
                }
            }
        }
        let share = cut as f64 / all as f64;
        assert!((share - 0.5).abs() < 0.05, "{share}");
    }

    #[test]
    fn each_repeat_goes_on_from_the_one_before() {
        let s = with(&[(LENGTH, 16.0), (DECAY, 3.0), (PITCH, -5.0), (CUTOFF_STEP, 7.0), (REVERSE, 50.0)]);
        let pieces = s.pieces(4.0, s.length);
        assert_eq!((pieces[0].level, pieces[0].semitones, pieces[0].backwards), (0.0, 0.0, false), "the first is the sound itself");
        assert_eq!((pieces[2].level, pieces[2].semitones, pieces[2].cutoff), (-6.0, -10.0, 14.0));
        assert_eq!(pieces[12].semitones, LOWEST, "no lower than can be heard");
        let backwards = (0..100).flat_map(|k| s.pieces(k as f64 * 4.0, 4.0)).filter(|p| p.backwards).count();
        assert!((backwards as f64 / 1500.0 - 0.5).abs() < 0.05, "{backwards} of 1500");
    }

    #[test]
    fn another_grid_takes_over_at_its_next_line() {
        let (slow, fast) = (with(&[(GRID, 2.0), (LENGTH, 64.0)]), with(&[(GRID, 4.0), (LENGTH, 64.0)]));
        let mut piece = slow.first(0.0);
        fast.recut(&mut piece, 0.3);
        assert_eq!(piece.end(), 0.5);
        let next = fast.after(0.0, &piece);
        assert_eq!((next.from, next.length), (0.5, 0.25));
        // Back to the slow one: up to its next line first.
        assert_eq!(slow.after(0.0, &next).length, 0.25);
    }
}
