//! The Velocity note effect: how hard notes play. What comes in within one range goes out within
//! another, along a curve between them, or all of it at one velocity; keys up or down the keyboard
//! play harder, and each note a little off as it falls in the song.
//!
//! The curve is C. Schlick's bias and gain ("Fast Alternatives to Perlin's Bias and Gain Functions",
//! Graphics Gems IV, 1994): unlike a power it leaves both of its ends at a slope, so the softest notes
//! stay apart however far it is driven, and what one drive does the opposite one takes back.

use super::draw::Draw;
use super::dsp::{Context, NoteBuffer, NoteEffect, NoteOn, Score, param};
use super::note_fx::Played;
use crate::model::velocity as v;

const HARDEST: f64 = v::HARDEST as f64;

/// How far along the input range the handles that bend the curve are in its picture: the Drive's in
/// the middle, which the Compand leaves alone, and the Compand's half way to it.
pub const DRIVE_AT: f64 = 0.5;
pub const COMPAND_AT: f64 = 0.25;

/// The device's parameters as it plays by them, velocities in steps from 1 to 127.
#[derive(Clone, Copy, Debug)]
pub struct Settings {
    fixed: Option<f64>,
    input: [f64; 2],
    output: [f64; 2],
    drops: bool,
    drive: f64,
    compand: f64,
    pub random: f64,
    tilt: f64,
    center: f64,
    amount: f64,
}

/// From 0 to 1 as `x` goes there, over the straight line for a `drive` above 0 (to 1) and as far
/// under it for one below: Schlick's bias. A drive of `d` starts out 16^d times as steep, and ends as
/// much flatter.
fn driven(x: f64, drive: f64) -> f64 {
    x / (x + (1.0 - x) * 16f64.powf(-drive))
}

/// As `driven`, either half the other turned round: apart from the middle for a `compand` above 0,
/// towards it for one below.
fn companded(x: f64, compand: f64) -> f64 {
    if x < 0.5 { driven(2.0 * x, -compand) / 2.0 } else { 1.0 - driven(2.0 * (1.0 - x), -compand) / 2.0 }
}

/// `x` turned back at `low` and at `high` for as far as it goes past them, so what is drawn round a
/// velocity at the edge doesn't pile up there.
fn folded(x: f64, [low, high]: [f64; 2]) -> f64 {
    let width = high - low;
    if width <= 0.0 {
        return low;
    }
    let along = (x - low).rem_euclid(2.0 * width);
    low + along.min(2.0 * width - along)
}

impl Settings {
    pub fn read(params: &[f32]) -> Self {
        let velocity = |i: usize, start: f64| param(params, i, start).clamp(1.0, HARDEST);
        let share = |i: usize, start: f64| param(params, i, start) / 100.0;
        Self {
            fixed: (param(params, v::MODE, 0.0).round() as usize == v::FIXED).then(|| velocity(v::VELOCITY, 100.0)),
            input: [velocity(v::IN_LOW, 1.0), velocity(v::IN_HIGH, HARDEST)],
            output: [velocity(v::OUT_LOW, 1.0), velocity(v::OUT_HIGH, HARDEST)],
            drops: param(params, v::OUTSIDE, 0.0).round() as usize == v::DROP,
            drive: share(v::DRIVE, 0.0).clamp(-1.0, 1.0),
            compand: share(v::COMPAND, 0.0).clamp(-1.0, 1.0),
            random: param(params, v::RANDOM, 0.0).max(0.0),
            tilt: param(params, v::KEY_TILT, 0.0),
            center: param(params, v::KEY_CENTER, 60.0),
            amount: share(v::AMOUNT, 100.0).clamp(0.0, 1.0),
        }
    }

    /// Whether a note coming in at `velocity` plays. By the nearest step, so of two devices with one's
    /// range starting where the other's ends each note plays in one.
    pub fn takes(&self, velocity: f64) -> bool {
        let [a, b] = self.input;
        !self.drops || self.amount <= 0.0 || (a.min(b)..=a.max(b)).contains(&velocity.round())
    }

    /// What nothing goes out softer or harder than, at the full amount.
    fn limits(&self) -> [f64; 2] {
        let [a, b] = self.output;
        if self.fixed.is_some() { [1.0, HARDEST] } else { [a.min(b), a.max(b)] }
    }

    /// Where a note of `pitch` coming in at `velocity` goes out before chance and the amount.
    fn set(&self, velocity: f64, pitch: f64) -> f64 {
        let ([from, to], [low, high]) = (self.input, self.output);
        let set = self.fixed.unwrap_or_else(|| {
            // A range of one step is a switch: what is as hard as that goes out at the top.
            let along = if from == to { (velocity.round() >= to) as u8 as f64 } else { ((velocity - from) / (to - from)).clamp(0.0, 1.0) };
            low + driven(companded(along, self.compand), self.drive) * (high - low)
        });
        let [least, most] = self.limits();
        (set + self.tilt * (pitch - self.center) / 12.0).clamp(least, most)
    }

    /// How hard a note of `pitch` coming in at `velocity` goes out with `chance`, from -1 to 1, on its
    /// side; with 0, where the curve is.
    pub fn out(&self, velocity: f64, pitch: f64, chance: f64) -> f64 {
        let to = folded(self.set(velocity, pitch) + self.random * chance, self.limits());
        velocity + (to - velocity) * self.amount
    }

    /// The softest and the hardest it may go out at by chance.
    pub fn spread(&self, velocity: f64, pitch: f64) -> [f64; 2] {
        let (set, [least, most]) = (self.set(velocity, pitch), self.limits());
        [(set - self.random).max(least), (set + self.random).min(most)].map(|to| velocity + (to - velocity) * self.amount)
    }

    /// The velocity `share` of the way along the input range.
    pub fn along(&self, share: f64) -> f64 {
        self.input[0] + share * (self.input[1] - self.input[0])
    }

    /// The parameter `index`, the Drive or the Compand, with which the curve goes through `to` where
    /// its handle is in the picture, on the centre key at the full amount.
    pub fn bent(&self, index: usize, to: f64) -> f64 {
        let [low, high] = self.output;
        let share = ((to - low) / (high - low)).clamp(1e-4, 1.0 - 1e-4);
        // How far a drive lifts `from` to `to`: by as much as their odds are apart.
        let drive = |from: f64, to: f64| (to / (1.0 - to) * (1.0 - from) / from).log(16.0);
        let bent = if index == v::DRIVE { drive(companded(DRIVE_AT, self.compand), share) } else { -drive(2.0 * COMPAND_AT, (2.0 * driven(share, -self.drive)).min(1.0 - 1e-4)) };
        if bent.is_finite() { (bent * 100.0).clamp(-100.0, 100.0) } else { 0.0 }
    }

    /// How hard `note` plays, struck at `place` in the song; none where it is dropped.
    pub fn plays(&self, note: &NoteOn, place: f64) -> Option<f32> {
        let velocity = (note.velocity as f64 * HARDEST).clamp(1.0, HARDEST);
        // By its velocity too: of two of these in a row the next, where this one moved it, draws
        // another.
        let chance = 2.0 * Draw::new(0).of(note.velocity.to_bits()).at(place).on(note.pitch).even() - 1.0;
        self.takes(velocity).then(|| (self.out(velocity, note.pitch as f64, chance) / HARDEST) as f32)
    }
}

/// `n` as it plays, unless it is dropped.
fn made(settings: &Settings, score: &Score, n: &NoteOn) -> Option<NoteOn> {
    settings.plays(n, score.place(n.beat)).map(|velocity| NoteOn { velocity, ..*n })
}

#[derive(Default)]
pub struct Velocity {
    played: Played,
}

impl NoteEffect for Velocity {
    fn process_in(&mut self, ctx: &Context, score: &Score, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        self.played.heed(score);
        let settings = Settings::read(params);
        for n in input.as_slice() {
            if self.played.ends(ctx, n) {
                continue;
            }
            if let Some(note) = made(&settings, score, n) {
                self.played.play(ctx, n, note);
            }
        }
        self.played.run(ctx, output);
    }

    fn recall(&mut self, _ctx: &Context, score: &Score, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        let settings = Settings::read(params);
        input.as_slice().iter().filter_map(|n| made(&settings, score, n)).for_each(|n| output.push(n));
    }

    fn played(&mut self) -> Option<&mut Played> {
        Some(&mut self.played)
    }
}

#[cfg(test)]
mod tests {
    use super::super::dsp::white;
    use super::super::note_fx::rig::*;
    use super::*;
    use crate::model::{Device, Uid};

    /// The device's parameters with `set` changed.
    fn params(set: &[(usize, f32)]) -> Vec<f32> {
        let mut params: Vec<f32> = Device::create("Velocity", Uid(1)).unwrap().params.iter().map(|p| p.denormalize(p.value)).collect();
        for (i, value) in set {
            params[*i] = *value;
        }
        params
    }

    fn struck(beat: f64, pitch: u8, velocity: f32) -> NoteOn {
        NoteOn { velocity: velocity / 127.0, ..timed(beat, 0.05, pitch) }
    }

    /// What a note on the centre key goes out at, for each velocity from 1 to 127.
    fn curve(set: &[(usize, f32)]) -> Vec<f64> {
        let settings = Settings::read(&params(set));
        (1..=127).map(|velocity| settings.out(velocity as f64, 60.0, 0.0)).collect()
    }

    fn play(set: &[(usize, f32)], notes: &[NoteOn], len: usize) -> Vec<NoteOn> {
        let last = notes.iter().map(|n| n.beat).fold(0.0, f64::max);
        let params = params(set);
        run(&mut Velocity::default(), |_| params.clone(), notes, 0, last + 0.1, len)
    }

    /// `count` notes, forty to a beat, at one velocity.
    fn many(count: usize, velocity: f32) -> Vec<NoteOn> {
        (0..count).map(|k| struck(k as f64 * 0.025, 40 + (k % 40) as u8, velocity)).collect()
    }

    fn steps(notes: &[NoteOn]) -> Vec<f64> {
        notes.iter().map(|n| n.velocity as f64 * 127.0).collect()
    }

    #[test]
    fn at_rest_and_at_no_amount_every_note_comes_out_as_it_went_in() {
        let notes: Vec<NoteOn> = (0..500).map(|k| struck(k as f64 * 0.1, (k % 128) as u8, 1.0 + k as f32 * 0.2525)).collect();
        let everything = [(v::MODE, 1.0), (v::IN_LOW, 60.0), (v::OUTSIDE, 1.0), (v::DRIVE, 80.0), (v::RANDOM, 40.0), (v::KEY_TILT, 9.0), (v::AMOUNT, 0.0)];
        for set in [&[][..], &everything[..]] {
            let heard = play(set, &notes, 64);
            assert_eq!(heard.len(), notes.len());
            for (a, b) in notes.iter().zip(&heard) {
                assert_eq!((a.pitch, a.beat.to_bits(), a.end.to_bits(), a.velocity.to_bits()), (b.pitch, b.beat.to_bits(), b.end.to_bits(), b.velocity.to_bits()));
            }
        }
        // Half the amount goes half of the way.
        let half = steps(&play(&[(v::MODE, 1.0), (v::VELOCITY, 100.0), (v::AMOUNT, 50.0)], &[struck(0.0, 60, 40.0)], 64));
        assert!((half[0] - 70.0).abs() < 1e-4, "{half:?}");
    }

    #[test]
    fn what_is_recalled_is_what_was_played() {
        let set = [(v::IN_LOW, 40.0), (v::OUTSIDE, 1.0), (v::RANDOM, 30.0)];
        let notes: Vec<NoteOn> = (0..40).map(|k| struck(k as f64 * 0.1, 60, 10.0 + 2.0 * k as f32)).collect();
        let (mut input, mut recalled) = (NoteBuffer::default(), NoteBuffer::default());
        notes.iter().for_each(|n| input.push(*n));
        let bars = crate::model::Bars::new(&[]);
        let score = Score { bars: &bars, scales: &[], round: None, lap: 0, known: 0.0, wanted: 0.0 };
        Velocity::default().recall(&context(5.0, 64, 0), &score, &params(&set), &input, &mut recalled);
        let same = |notes: &[NoteOn]| notes.iter().map(|n| (n.beat.to_bits(), n.velocity.to_bits())).collect::<Vec<_>>();
        assert_eq!(recalled.as_slice().len(), 25, "the softer ones are dropped");
        assert_eq!(same(recalled.as_slice()), same(&play(&set, &notes, 64)));
    }

    #[test]
    fn the_curve_keeps_its_ends_and_one_drive_takes_back_the_other() {
        for (drive, compand) in [(50.0, 0.0), (-50.0, 0.0), (100.0, 0.0), (-100.0, 0.0), (0.0, 60.0), (0.0, -60.0), (70.0, -100.0), (-30.0, 100.0)] {
            let c = curve(&[(v::DRIVE, drive), (v::COMPAND, compand), (v::OUT_LOW, 20.0), (v::OUT_HIGH, 110.0)]);
            assert!((c[0] - 20.0).abs() < 1e-9 && (c[126] - 110.0).abs() < 1e-9, "{drive} {compand}: {} to {}", c[0], c[126]);
            assert!(c.windows(2).all(|w| w[1] > w[0]), "{drive} {compand}: harder in is always harder out");
        }
        // 64, the middle: four times as steep a start lifts it to four fifths.
        let middle = |set: &[(usize, f32)]| (curve(set)[63] - 1.0) / 126.0;
        assert!((middle(&[(v::DRIVE, 50.0)]) - 0.8).abs() < 1e-9 && (middle(&[(v::DRIVE, -50.0)]) - 0.2).abs() < 1e-9);
        // Companded it stays, and those either side go to the ends or to it, as far each way.
        for (compand, apart) in [(50.0, true), (-50.0, false)] {
            let c = curve(&[(v::COMPAND, compand)]);
            assert!((c[63] - 64.0).abs() < 1e-9);
            for k in 1..63 {
                assert!((c[k] < k as f64 + 1.0) == apart && ((128.0 - c[126 - k]) - c[k]).abs() < 1e-9, "{compand} at {k}: {} and {}", c[k], c[126 - k]);
            }
        }
        for velocity in 1..=127 {
            let there = Settings::read(&params(&[(v::DRIVE, 64.0)])).out(velocity as f64, 60.0, 0.0);
            let back = Settings::read(&params(&[(v::DRIVE, -64.0)])).out(there, 60.0, 0.0);
            assert!((back - velocity as f64).abs() < 1e-9, "{velocity}: {there} and back {back}");
        }
    }

    #[test]
    fn a_handle_takes_the_curve_to_where_it_is_dragged() {
        for (index, at, to) in [(v::DRIVE, DRIVE_AT, 90.0), (v::DRIVE, DRIVE_AT, 40.0), (v::COMPAND, COMPAND_AT, 45.0), (v::COMPAND, COMPAND_AT, 66.0)] {
            let mut set = vec![(v::IN_LOW, 20.0), (v::OUT_LOW, 30.0), (v::OUT_HIGH, 120.0), (v::DRIVE, 25.0), (v::COMPAND, 10.0)];
            let bent = Settings::read(&params(&set)).bent(index, to);
            set.push((index, bent as f32));
            let settings = Settings::read(&params(&set));
            let out = settings.out(settings.along(at), 60.0, 0.0);
            assert!((out - to).abs() < 1e-3 && bent.abs() < 100.0, "{index} at {bent}: {out}, not {to}");
        }
        // Dragged past where it can go it stops at its end; with no range to bend it stays a number.
        let settings = |set: &[(usize, f32)]| Settings::read(&params(set));
        assert_eq!(settings(&[]).bent(v::DRIVE, 500.0), 100.0);
        assert_eq!(settings(&[]).bent(v::COMPAND, -20.0), 100.0);
        assert!(settings(&[(v::OUT_LOW, 127.0)]).bent(v::DRIVE, 50.0).is_finite());
    }

    #[test]
    fn a_range_clamps_or_drops_and_two_that_meet_share_every_note_out() {
        let all: Vec<NoteOn> = (0..1270).map(|k| struck(k as f64 * 0.1, 60, 1.0 + k as f32 * 0.0995)).collect();
        let heard = steps(&play(&[(v::IN_LOW, 40.0), (v::IN_HIGH, 90.0)], &all, 64));
        assert_eq!(heard.len(), all.len());
        for (came, out) in steps(&all).iter().zip(&heard) {
            let wanted = ((came - 40.0) / 50.0).clamp(0.0, 1.0) * 126.0 + 1.0;
            assert!((wanted - out).abs() < 1e-3, "{came} goes out at {out}, not {wanted}");
        }
        let soft = play(&[(v::OUTSIDE, 1.0), (v::IN_HIGH, 89.0)], &all, 64);
        let hard = play(&[(v::OUTSIDE, 1.0), (v::IN_LOW, 90.0)], &all, 64);
        let mut beats: Vec<u64> = soft.iter().chain(&hard).map(|n| n.beat.to_bits()).collect();
        beats.sort_unstable();
        assert_eq!(beats, all.iter().map(|n| n.beat.to_bits()).collect::<Vec<_>>(), "each in one of them");
        assert!(soft.len() > 800 && hard.len() > 300, "{} and {}", soft.len(), hard.len());
        // A range of a single step, and one the other way round.
        assert_eq!(play(&[(v::OUTSIDE, 1.0), (v::IN_LOW, 64.0), (v::IN_HIGH, 64.0)], &(1..128).map(|k| struck(k as f64 * 0.1, 60, k as f32)).collect::<Vec<_>>(), 64).len(), 1);
        let over = curve(&[(v::OUT_LOW, 120.0), (v::OUT_HIGH, 30.0)]);
        assert!((over[0] - 120.0).abs() < 1e-9 && (over[126] - 30.0).abs() < 1e-9 && over.windows(2).all(|w| w[1] < w[0]), "soft plays loud and loud soft");
        assert_eq!(curve(&[(v::IN_LOW, 127.0), (v::IN_HIGH, 1.0)]).iter().map(|x| (x * 1e6).round()).collect::<Vec<_>>(), (1..=127).rev().map(|x| x as f64 * 1e6).collect::<Vec<_>>());
    }

    #[test]
    fn chance_spreads_evenly_within_the_range_and_is_the_songs_own() {
        let notes = many(4000, 80.0);
        let set = [(v::RANDOM, 12.0)];
        let heard = play(&set, &notes, 64);
        let off: Vec<f64> = steps(&heard).iter().map(|x| x - 80.0).collect();
        let mean = off.iter().sum::<f64>() / off.len() as f64;
        let deviation = (off.iter().map(|x| x * x).sum::<f64>() / off.len() as f64).sqrt();
        assert!(mean.abs() < 0.4 && (deviation - 12.0 / 3f64.sqrt()).abs() < 0.2, "even from -12 to 12: {mean} mean, {deviation} deviation");
        assert!(off.iter().all(|x| x.abs() <= 12.001) && off.iter().any(|x| *x > 11.5) && off.iter().any(|x| *x < -11.5));
        // The same again, to the bit, however the blocks fall; other notes draw others.
        for len in [1, 17, 64] {
            let again = play(&set, &notes[..80], len);
            assert!(again.len() == 80 && again.iter().zip(&heard).all(|(a, b)| a.velocity.to_bits() == b.velocity.to_bits()));
        }
        // At the top of the range they turn back, rather than half of them playing at the top.
        let top = steps(&play(&[(v::RANDOM, 20.0), (v::OUT_HIGH, 100.0)], &many(2000, 127.0), 64));
        assert!(top.iter().all(|x| (79.99..=100.001).contains(x)));
        assert_eq!(Settings::read(&params(&[(v::RANDOM, 20.0), (v::OUT_HIGH, 100.0)])).spread(127.0, 60.0), [80.0, 100.0]);
        assert!(top.iter().filter(|x| **x > 99.0).count() < 200, "{}", top.iter().filter(|x| **x > 99.0).count());
        // One known ahead, past the end of the loop, is the one at its start.
        let bars = crate::model::Bars::new(&[]);
        let known = |now: f64, beat: f64, round: Option<(f64, f64)>| {
            let (mut input, mut output) = (NoteBuffer::default(), NoteBuffer::default());
            input.push(NoteOn { beat, end: beat + 0.05, ..notes[20] });
            let score = Score { bars: &bars, scales: &[], round, lap: 1, known: 1.0, wanted: 1.0 };
            Velocity::default().process_in(&context(now, 64, 0), &score, &params(&set), &input, &mut output);
            output.as_slice()[0].velocity.to_bits()
        };
        assert_eq!(known(7.6, 8.5, Some((0.0, 8.0))), known(0.5, 0.5, Some((0.0, 8.0))));
        assert_ne!(known(7.6, 8.5, None), known(0.5, 0.5, None));
        // Two in a row each draw their own.
        let two = play(&set, &heard, 64);
        let more: Vec<f64> = steps(&two).iter().zip(&steps(&heard)).map(|(a, b)| a - b).collect();
        let together = more.iter().zip(&off).map(|(a, b)| a * b).sum::<f64>() / (off.len() as f64 * deviation * deviation);
        assert!(together.abs() < 0.06, "{together}");
    }

    #[test]
    fn keys_tilt_round_the_centre_and_fixed_is_one_velocity() {
        let at = |set: &[(usize, f32)], pitch: u8, velocity: f32| steps(&play(set, &[struck(0.0, pitch, velocity)], 64))[0];
        let tilt = [(v::KEY_TILT, 10.0), (v::KEY_CENTER, 48.0)];
        for (pitch, wanted) in [(48, 64.0), (60, 74.0), (72, 84.0), (54, 69.0), (24, 44.0), (127, 127.0), (0, 24.0)] {
            assert!((at(&tilt, pitch, 64.0) - wanted).abs() < 1e-4, "{pitch}: {}", at(&tilt, pitch, 64.0));
        }
        let fixed = [(v::MODE, 1.0), (v::VELOCITY, 90.0), (v::OUT_HIGH, 50.0), (v::DRIVE, 70.0)];
        for velocity in [1.0, 64.0, 127.0] {
            assert!((at(&fixed, 60, velocity) - 90.0).abs() < 1e-4, "the curve and its range have no part in it");
        }
        // The input range still says which notes play, and the keys and chance still move them.
        let some = [(v::MODE, 1.0), (v::OUTSIDE, 1.0), (v::IN_LOW, 60.0), (v::KEY_TILT, -12.0)];
        assert_eq!(play(&some, &[struck(0.0, 60, 50.0)], 64).len(), 0);
        assert!((at(&some, 72, 70.0) - 88.0).abs() < 1e-4);
    }

    #[test]
    fn every_note_keeps_its_channel_and_every_key_ends_what_it_played() {
        // Keys at random over few pitches and channels, with everything moving, some of them dropped.
        let mut seed = 7;
        let mut random = move || (white(&mut seed) + 1.0) / 2.0;
        let mut notes: Vec<NoteOn> = Vec::new();
        let mut held = std::collections::BTreeMap::new();
        let mut beat = 0.0;
        for _ in 0..3000 {
            beat += random() * 0.05;
            let pitch = 55 + (random() * 9.0) as u8;
            if let Some(channel) = held.remove(&pitch) {
                notes.push(up(beat, pitch).on_channel(channel));
            } else {
                let channel = (random() * 16.0) as u8;
                held.insert(pitch, channel);
                notes.push(NoteOn { velocity: random().max(0.01) as f32, ..down(beat, pitch) }.on_channel(channel));
            }
        }
        notes.extend(held.iter().map(|(p, c)| up(beat + 0.1, *p).on_channel(*c)));
        let moving = |beat: f64| {
            let swing = |speed: f64| ((beat * speed).sin() * 0.5 + 0.5) as f32;
            params(&[(v::OUTSIDE, swing(3.0).round()), (v::MODE, swing(1.1).round()), (v::IN_LOW, 1.0 + 80.0 * swing(5.0)), (v::DRIVE, 200.0 * swing(7.0) - 100.0), (v::RANDOM, 60.0 * swing(2.0)), (v::AMOUNT, 100.0 * swing(0.7))])
        };
        let heard = run(&mut Velocity::default(), moving, &notes, 0, beat + 0.5, 64);
        assert!(hanging(&heard).is_empty());
        let started: Vec<&NoteOn> = heard.iter().filter(|n| !n.is_off()).collect();
        let ons = notes.iter().filter(|n| !n.is_off()).count();
        assert!(started.len() < ons - 50 && started.len() > ons / 2, "{} of {ons} play", started.len());
        for n in &heard {
            let from = notes.iter().find(|m| m.beat == n.beat && m.pitch == n.pitch).expect("nothing plays that no key did");
            assert_eq!((from.channel, from.is_off()), (n.channel, n.is_off()));
        }
    }
}
