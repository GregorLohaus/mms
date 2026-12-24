//! A guitar's or a bass's loudspeakers in their box with a microphone in front of them, worked out from
//! how they are built rather than recorded, so everything about them can be moved while they play:
//!
//! - The box and the cone's hanging cut the lows; out of an open back comes the same wave turned over,
//!   which reaches the front a little later and takes the lows with it.
//! - A cone moves as one only in its lows. Above, waves run out across it and back, each loudest in its
//!   middle and turned over from ring to ring (`cone`), and past them it gives out.
//! - The microphone hears the ring it is in front of: the highs come from the middle. Turned away it
//!   hears less of them, close up more of the lows (as much as its kind does), and further off more of
//!   the other loudspeakers and of the floor, each a little later.
//!
//! All of it is filters and a few echoes, so it isn't late, and it is as loud however it is set.

use rustfft::num_complex::Complex64;

use super::convolve::level;
use super::dsp::{Biquad, Eased, Ramp, SLICE, STRETCH, db_to_gain};
use super::filter::Pole;
use super::line::Line;

/// How fast sound is, in metres a second.
const SPEED: f64 = 343.0;
/// How far over the floor the loudspeaker hangs, in metres.
const HEIGHT: f64 = 0.45;
/// How near a microphone gets to where the sound seems to come from, in metres.
const NEAREST: f64 = 0.12;
/// How big a source it is to one close up, in metres.
const SOURCE: f64 = 0.07;
/// How much louder the highs are in front of the cone's middle, in dB.
const BEAM: f64 = 6.0;
/// How much of another loudspeaker is heard of what one as far off in front would give: all its rings
/// at once and out of step, as the microphone is off to its side.
const ASIDE: f64 = 0.5;
/// Within this of the cone a microphone hears the part it is in front of, further off all of it, in
/// metres.
const PART: f64 = 0.15;
/// How long moving the microphone takes, in seconds: the time constant of each of two stages.
const MOVES: f64 = 0.02;

/// A resonance or a hole: where, how much, in dB, and how narrow.
#[derive(Clone, Copy)]
struct Bell(f64, f64, f64);

/// Loudspeakers in a box.
struct Speakers {
    /// Under what they give no lows, in Hz, and how that rings, as its Q.
    low: (f64, f64),
    /// What the box does.
    cabinet: [Bell; 2],
    /// The waves across the cone, from the slowest.
    cone: [Bell; 5],
    /// Over what they give no highs, in Hz.
    high: f64,
    /// How much further what comes out of the back has to come, in metres, and how much of it does; none
    /// from a closed one.
    back: Option<(f64, f64)>,
    /// How far the others are, in metres, and how many.
    others: &'static [(f64, f64)],
}

/// Those of `model::amp::SPEAKERS`, but for the loaded one.
const SPEAKERS: [Speakers; 8] = [
    // 1x12 open: clear and round, little under 100 Hz, a bright middle of the cone.
    Speakers { low: (82.0, 0.8), cabinet: [Bell(190.0, 2.0, 1.2), Bell(620.0, 2.5, 1.2)], cone: [Bell(1150.0, -1.5, 1.4), Bell(2300.0, 4.0, 1.5), Bell(3400.0, -3.0, 4.0), Bell(4600.0, 4.5, 3.0), Bell(6400.0, -4.0, 4.0)], high: 6000.0, back: Some((0.48, 0.6)), others: &[] },
    // 2x12 open: chiming, forward from 2 kHz up.
    Speakers { low: (88.0, 0.8), cabinet: [Bell(230.0, 1.5, 1.4), Bell(520.0, 3.0, 1.2)], cone: [Bell(1500.0, 2.0, 1.6), Bell(2700.0, 5.0, 2.0), Bell(3700.0, -3.5, 4.0), Bell(5000.0, 5.0, 3.0), Bell(7000.0, -3.0, 4.0)], high: 6600.0, back: Some((0.55, 0.55)), others: &[(0.33, 1.0)] },
    // 2x12 closed: round and woody, its middle in front.
    Speakers { low: (92.0, 1.0), cabinet: [Bell(150.0, 1.5, 1.4), Bell(520.0, 1.5, 0.9)], cone: [Bell(1300.0, 2.0, 1.4), Bell(2100.0, -1.5, 3.0), Bell(2900.0, 4.0, 2.2), Bell(4100.0, 2.0, 3.5), Bell(5600.0, -4.0, 3.5)], high: 4900.0, back: None, others: &[(0.33, 1.0)] },
    // 4x12 vintage: a hollow at 450 Hz, a bark at 2.4 kHz.
    Speakers { low: (88.0, 1.1), cabinet: [Bell(125.0, 2.0, 1.6), Bell(430.0, -1.0, 1.1)], cone: [Bell(1450.0, 1.5, 1.8), Bell(2350.0, 5.5, 2.2), Bell(3250.0, -3.5, 4.5), Bell(4200.0, 4.0, 3.5), Bell(6000.0, -5.0, 3.5)], high: 5200.0, back: None, others: &[(0.30, 2.0), (0.43, 1.0)] },
    // 4x12 modern: deeper, scooped, its edge higher up.
    Speakers { low: (76.0, 1.2), cabinet: [Bell(110.0, 2.5, 1.5), Bell(520.0, -2.5, 0.9)], cone: [Bell(1700.0, 1.0, 2.0), Bell(2900.0, 5.0, 2.0), Bell(3800.0, -2.5, 4.5), Bell(4900.0, 4.0, 3.2), Bell(6700.0, -4.0, 3.5)], high: 5600.0, back: None, others: &[(0.31, 2.0), (0.44, 1.0)] },
    // 8x10 bass: tight, its attack at 2 to 3 kHz.
    Speakers { low: (56.0, 0.9), cabinet: [Bell(105.0, 2.0, 1.2), Bell(480.0, -1.0, 0.8)], cone: [Bell(1100.0, 1.5, 1.4), Bell(1900.0, 3.5, 1.8), Bell(2900.0, 2.5, 2.5), Bell(3900.0, -3.0, 4.0), Bell(5200.0, 2.0, 3.0)], high: 5200.0, back: None, others: &[(0.27, 3.0), (0.46, 4.0)] },
    // 1x15 bass: deep and round, dark over 2 kHz.
    Speakers { low: (40.0, 0.9), cabinet: [Bell(78.0, 2.0, 1.2), Bell(330.0, -2.0, 1.0)], cone: [Bell(750.0, 2.0, 1.2), Bell(1500.0, 2.5, 1.8), Bell(2200.0, -2.0, 3.0), Bell(3000.0, 2.0, 3.0), Bell(4200.0, -4.0, 3.0)], high: 3000.0, back: None, others: &[] },
    // Radio: a small one in a box of tin.
    Speakers { low: (330.0, 1.3), cabinet: [Bell(560.0, 4.0, 2.5), Bell(1050.0, -4.0, 2.0)], cone: [Bell(1700.0, 3.0, 2.5), Bell(2600.0, 6.0, 3.0), Bell(3300.0, -5.0, 4.5), Bell(4100.0, 4.0, 4.0), Bell(5400.0, -4.0, 4.0)], high: 4300.0, back: Some((0.12, 0.5)), others: &[] },
];

/// A microphone.
struct Microphone {
    low: (f64, f64),
    tone: [Bell; 2],
    high: (f64, f64),
    /// How much of the lows it gains close up: all that how fast the air moves does, or half, for one
    /// that hears half by the pressure.
    near: f64,
}

/// Those of `model::amp::MICROPHONES`.
const MICROPHONES: [Microphone; 3] = [
    // Dynamic: its lows fall, a lift at 5.5 kHz.
    Microphone { low: (85.0, 0.6), tone: [Bell(300.0, -1.5, 0.7), Bell(5500.0, 5.0, 1.1)], high: (13000.0, 0.8), near: 0.5 },
    // Ribbon: smooth and dark, its lows heavy close up.
    Microphone { low: (30.0, 0.7), tone: [Bell(300.0, -2.0, 0.6), Bell(3300.0, -1.5, 1.0)], high: (8500.0, 0.6), near: 0.8 },
    // Condenser: even, open at the top.
    Microphone { low: (22.0, 0.7), tone: [Bell(250.0, -1.0, 0.7), Bell(9500.0, 3.5, 0.8)], high: (18000.0, 0.7), near: 0.4 },
];

/// Which loudspeakers and which microphone.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Chosen {
    pub speakers: usize,
    pub microphone: usize,
}

/// Where the microphone is: how far out from the cone's middle (0) to its edge (1), how far from it, in
/// metres, and how far it is turned away, in turns of a right angle.
pub(super) type Place = [f64; 3];

/// The most echoes: off the floor, out of the back, and the other loudspeakers'.
const ECHOES: usize = 4;
const FILTERS: usize = 17;

/// What of the sound comes later, on both sides: how late, in samples, and how much of it, on their way
/// from where they were; and what its highs lose.
#[derive(Clone, Copy, Default)]
struct Echo {
    late: Ramp,
    loud: Ramp,
    part: f64,
    dulled: [Pole; 2],
}

pub(super) struct Cabinet {
    rate: f64,
    chosen: Option<Chosen>,
    place: Eased<3>,
    filters: [Biquad; FILTERS],
    echoes: [Echo; ECHOES],
    lines: [Line; 2],
    level: Ramp,
}

fn bell(filter: &mut Biquad, Bell(hz, db, q): Bell, rate: f64) {
    let a = 10f64.powf(db / 40.0);
    filter.analog([1.0, a / q, 1.0], [1.0, 1.0 / (a * q), 1.0], hz, rate);
}

/// The highs over `hz` `db` louder.
fn shelf(filter: &mut Biquad, hz: f64, db: f64, rate: f64) {
    let g = db_to_gain(db);
    filter.analog([0.0, g, 1.0], [0.0, 1.0, 1.0], hz, rate);
}

impl Cabinet {
    pub(super) fn new(rate: f64) -> Self {
        // The furthest an echo has to come more than the sound itself, in metres.
        const FURTHEST: f64 = 1.0;
        Self {
            rate,
            chosen: None,
            place: Eased::new(MOVES, rate),
            filters: [Biquad::default(); FILTERS],
            echoes: [Echo::default(); ECHOES],
            lines: std::array::from_fn(|_| Line::new(FURTHEST / SPEED * rate + 2.0)),
            level: Ramp::default(),
        }
    }

    /// Silences it.
    pub(super) fn clear(&mut self) {
        self.lines.iter_mut().for_each(Line::clear);
        self.filters = [Biquad::default(); FILTERS];
        self.echoes.iter_mut().for_each(|echo| echo.dulled = Default::default());
        self.chosen = None;
    }

    /// Has it be `chosen` with the microphone at `place`, or on its way there from where it was.
    pub(super) fn set(&mut self, chosen: Chosen, place: Place) {
        let starts = self.chosen != Some(chosen);
        if starts {
            self.chosen = Some(chosen);
            self.place = Eased::new(MOVES, self.rate);
        }
        if self.place.ask(place) {
            self.build(None);
        }
    }

    /// Works out the filters and the echoes for where the microphone is now; they get there in `over`
    /// samples.
    fn build(&mut self, over: Option<usize>) {
        let Some(Chosen { speakers, microphone }) = self.chosen else { return };
        let (s, m, rate) = (&SPEAKERS[speakers.min(SPEAKERS.len() - 1)], &MICROPHONES[microphone.min(MICROPHONES.len() - 1)], self.rate);
        let [out, distance, turned] = self.place.at();
        // Which ring of the cone it hears: from further off all of them.
        let near = 1.0 / (1.0 + (distance / PART).powi(2));
        let ring = out * near;
        let away = (turned * std::f64::consts::FRAC_PI_2).sin();
        let [low, box_a, box_b, c0, c1, c2, c3, c4, high_a, high_b, beam, aside, close, mic_low, mic_a, mic_b, mic_high] = &mut self.filters;
        low.highpass_q(s.low.0, s.low.1, rate);
        bell(box_a, s.cabinet[0], rate);
        bell(box_b, s.cabinet[1], rate);
        for (k, (filter, Bell(hz, db, q))) in [c0, c1, c2, c3, c4].into_iter().zip(s.cone).enumerate() {
            // Each wave has one ring more that stays still than the one before.
            let there = (ring * std::f64::consts::PI * (0.35 + 0.3 * k as f64)).cos();
            bell(filter, Bell(hz, db * there, q), rate);
        }
        let high = s.high * 2f64.powf(-0.7 * ring);
        high_a.lowpass_q(high, 0.6, rate);
        high_b.lowpass_q(high, 1.2, rate);
        // The higher the more of a beam it plays out of its middle.
        shelf(beam, 1500.0, BEAM * (1.0 - 1.7 * ring), rate);
        // A cone is the more a beam the higher the sound, and so is what a microphone hears.
        shelf(aside, 1800.0 / away.max(0.1), -15.0 * away, rate);
        let closer = m.near * SPEED / (std::f64::consts::TAU * (distance + NEAREST));
        close.analog([0.0, 1.0, 1.0], [0.0, 1.0, 0.35], closer.max(10.0), rate);
        mic_low.highpass_q(m.low.0, m.low.1, rate);
        bell(mic_a, m.tone[0], rate);
        bell(mic_b, m.tone[1], rate);
        mic_high.lowpass_q(m.high.0, m.high.1, rate);

        let mut echoes = [(0.0, 0.0, 1000.0); ECHOES];
        let [floor, back, others @ ..] = &mut echoes;
        // What comes from `across` beside the one it is in front of: how much later, and how loud, as it is
        // further off and as the microphone, turned to the front, hears less of it.
        let beside = |across: f64| {
            let path = distance.hypot(across);
            (path - distance, distance.hypot(SOURCE) / path * (0.5 + 0.5 * distance / path))
        };
        let (later, loud) = beside(2.0 * HEIGHT);
        *floor = (later, 0.6 * loud, 3000.0);
        if let Some((round, loud)) = s.back {
            *back = (round, -loud, 700.0);
        }
        for (echo, (across, count)) in others.iter_mut().zip(s.others) {
            let (later, loud) = beside(*across);
            // The others are heard from the side, which they are dull to.
            *echo = (later, ASIDE * count * loud, 900.0 * distance.hypot(*across) / across);
        }
        for (echo, (metres, loud, hz)) in self.echoes.iter_mut().zip(echoes) {
            echo.late.aim((metres / SPEED * rate).max(1.0), over);
            echo.loud.aim(loud, over);
            echo.part = Pole::part(hz.min(rate * 0.4), rate);
        }
        let ends = self.echoes.map(|echo| match over {
            Some(n) => (echo.late.at + echo.late.step * n as f64, echo.loud.at + echo.loud.step * n as f64),
            None => (echo.late.at, echo.loud.at),
        });
        let level = 1.0 / level(|hz| self.power(&ends, hz));
        self.level.aim(level, over);
    }

    /// How much of the power of a tone at `hz` it passes with each echo as late and as loud as `echoes`
    /// says.
    fn power(&self, echoes: &[(f64, f64); ECHOES], hz: f64) -> f64 {
        let turn = std::f64::consts::TAU * hz / self.rate;
        let back = Complex64::from_polar(1.0, -turn);
        let heard = echoes.iter().zip(&self.echoes).filter(|((_, loud), _)| *loud != 0.0).map(|((late, loud), echo)| {
            // The pole's, by the bilinear transform.
            let g = echo.part / (1.0 - echo.part);
            let dulled = (1.0 + (1.0 - back) / (1.0 + back) / g).inv();
            dulled * Complex64::from_polar(*loud, -turn * late)
        });
        (1.0 + heard.sum::<Complex64>()).norm_sqr() * self.filters.iter().map(|filter| filter.power(back.re)).product::<f64>()
    }

    /// How loud `hz` comes out, as a gain, once the microphone is where it is going.
    pub(super) fn passes(&self, hz: f64) -> f64 {
        let ends = self.echoes.map(|echo| (echo.late.at, echo.loud.at));
        self.power(&ends, hz.min(self.rate * 0.49)).sqrt() * self.level.at
    }

    /// Plays the first `n` samples of `sound` through it, or of one side of it that both have.
    pub(super) fn run(&mut self, sound: &mut [[f64; SLICE]], n: usize) {
        for start in (0..n).step_by(STRETCH) {
            let end = (start + STRETCH).min(n);
            let mut moved = false;
            for _ in start..end {
                moved |= self.place.step();
            }
            if moved {
                self.build(Some(end - start));
            }
            for i in start..end {
                if moved {
                    for echo in &mut self.echoes {
                        echo.late.next();
                        echo.loud.next();
                    }
                    self.level.next();
                }
                for (side, sound) in sound.iter_mut().enumerate() {
                    let line = &mut self.lines[side];
                    line.write(sound[i]);
                    let mut x = sound[i];
                    for echo in self.echoes.iter_mut().filter(|echo| echo.loud.at != 0.0) {
                        // One more than how late it is, as what just went in is one back.
                        x += echo.dulled[side].run(line.glance(echo.late.at + 1.0), echo.part) * echo.loud.at;
                    }
                    sound[i] = self.filters.iter_mut().fold(x, |x, filter| filter.run(x, side)) * self.level.at;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::amp::{LOADED, MICROPHONES as KINDS, SPEAKERS as NAMES};

    fn at(speakers: usize, microphone: usize, place: Place) -> impl Fn(f64) -> f64 {
        let mut cabinet = Cabinet::new(48000.0);
        cabinet.set(Chosen { speakers, microphone }, place);
        move |hz| 20.0 * cabinet.passes(hz).log10()
    }

    #[test]
    fn there_is_one_of_each_name() {
        assert_eq!((SPEAKERS.len(), LOADED, MICROPHONES.len()), (NAMES.len() - 1, NAMES.len() - 1, KINDS.len()));
    }

    #[test]
    fn a_cabinet_keeps_its_lows_and_its_fizz() {
        for (k, name) in NAMES.iter().enumerate().take(LOADED) {
            let heard = at(k, 0, [0.35, 0.03, 0.0]);
            assert!(heard(25.0) < -12.0 && heard(12000.0) < -20.0, "{name}: {:.1} dB at 25 Hz, {:.1} at 12 kHz", heard(25.0), heard(12000.0));
        }
        // The bass ones go lower than a guitar's, the radio nowhere near.
        let low = |k: usize| at(k, 0, [0.35, 0.03, 0.0])(60.0);
        assert!(low(5) > low(3) + 4.0 && low(6) > low(0) + 8.0 && low(7) < -25.0);
    }

    #[test]
    fn the_microphone_hears_what_it_is_in_front_of() {
        let bright = |heard: &dyn Fn(f64) -> f64| heard(4500.0) - heard(600.0);
        for speakers in 0..LOADED {
            let name = NAMES[speakers];
            let [middle, edge] = [0.0, 1.0].map(|out| bright(&at(speakers, 0, [out, 0.02, 0.0])));
            assert!(middle > edge + 8.0, "{name}: {middle:.1} dB in the middle, {edge:.1} at the edge");
            let turned = bright(&at(speakers, 0, [0.0, 0.02, 0.6]));
            assert!(turned < middle - 2.0, "{name} turned away: {turned:.1} dB for {middle:.1}");
        }
        // A ribbon gets heavier the closer it is, and is the darkest.
        let lows = |microphone: usize, distance: f64| { let heard = at(0, microphone, [0.35, distance, 0.0]); heard(110.0) - heard(1000.0) };
        assert!(lows(1, 0.02) > lows(1, 0.6) + 2.0, "{:.1} and {:.1}", lows(1, 0.02), lows(1, 0.6));
        assert!(bright(&at(0, 1, [0.35, 0.03, 0.0])) < bright(&at(0, 0, [0.35, 0.03, 0.0])) - 4.0);
    }

    #[test]
    fn it_plays_what_its_picture_shows_and_as_loud_wherever_the_microphone_is() {
        for place in [[0.0, 0.0, 0.0], [0.5, 0.1, 0.3], [1.0, 1.0, 0.6]] {
            for rate in [44100.0, 48000.0, 96000.0] {
                let mut cabinet = Cabinet::new(rate);
                let chosen = Chosen { speakers: 1, microphone: 0 };
                cabinet.set(chosen, place);
                let loud = level(|hz| cabinet.passes(hz).powi(2));
                assert!((20.0 * loud.log10()).abs() < 0.1, "{place:?}: {:.2} dB", 20.0 * loud.log10());
                for hz in [90.0, 700.0, 3000.0] {
                    cabinet.clear();
                    cabinet.set(chosen, place);
                    let (mut heard, n) = ([0f64; 2], (rate as usize / 2) / SLICE);
                    for k in 0..n {
                        let mut block = [std::array::from_fn(|i| (std::f64::consts::TAU * hz * (k * SLICE + i) as f64 / rate).sin()); 1];
                        cabinet.run(&mut block, SLICE);
                        if k >= n / 2 {
                            for (i, y) in block[0].iter().enumerate() {
                                let (sin, cos) = (std::f64::consts::TAU * hz * (k * SLICE + i) as f64 / rate).sin_cos();
                                heard = [heard[0] + y * sin, heard[1] + y * cos];
                            }
                        }
                    }
                    let loud = heard[0].hypot(heard[1]) * 2.0 / ((n - n / 2) * SLICE) as f64;
                    let apart = 20.0 * (loud / cabinet.passes(hz)).log10();
                    assert!(apart.abs() < 0.3, "{place:?} at {rate}, {hz} Hz: {apart:.2} dB off its picture");
                }
            }
        }
    }
}
