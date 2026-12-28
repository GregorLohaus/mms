//! The key a sample was played at, from its sound, for one whose file says nothing of it.
//!
//! The pitch is found all along it as Pitch Correct finds it (`psola::Yin`), over a wider range as
//! basses and bells are samples too, and is the sample's where nearly all that is loud in it stays
//! on it. So a phrase, a slide, noise and most drums have none. Neither has a chord: what it
//! repeats at is a note far under it that isn't sounding.

use super::psola::{Yin, note};
use crate::audio_data::AudioBuffer;

/// The lowest and the highest pitch looked for, in Hz.
const LOWEST: f64 = 28.0;
const HIGHEST: f64 = 4400.0;
/// How often it is looked for, and in how much of the sample, in seconds.
const HOP: f64 = 0.01;
const MOST: f64 = 20.0;
/// How far from the pitch, in semitones, still is on it (a vibrato is), and how much of the sample,
/// by its amplitude, has to be.
const ON: f64 = 0.6;
const SHARE: f64 = 0.7;
/// The least steps on it: fewer are a click.
const STEPS: usize = 4;
/// How faint the pitch itself may be against the loudest of its first harmonics (−45 dB), how many
/// of those are looked at, and over how many periods.
const FAINT: f64 = 0.0056;
const HARMONICS: usize = 12;
const PERIODS: f64 = 16.0;

/// The pitch `buffer` stays at, as a MIDI note number with its cents behind the point.
pub fn find(buffer: &AudioBuffer) -> Option<f64> {
    let rate = buffer.rate as f64;
    let count = buffer.len().min((MOST * rate) as usize);
    let mix: Vec<f64> = (0..count).map(|i| buffer.sample(i) as f64).collect();
    let mut yin = Yin::between(rate, LOWEST, HIGHEST);
    let mut frame = vec![0.0; yin.frame()];
    let (mut before, mut all) = (0.0, 0.0);
    // Where each pitch was found, what it is and how loud it is there.
    let mut found: Vec<(usize, f64, f64)> = Vec::new();
    for from in (0..count).step_by(((HOP * rate) as usize).max(1)) {
        let there = &mix[from..count.min(from + frame.len())];
        // The last ones are the same end again, with ever less of it.
        if from > 0 && there.len() < frame.len() {
            break;
        }
        frame.fill(0.0);
        frame[..there.len()].copy_from_slice(there);
        let loud = (there.iter().map(|v| v * v).sum::<f64>() / there.len() as f64).sqrt();
        all += loud;
        before = yin.period(&frame, before).unwrap_or(0.0);
        if before > 0.0 {
            found.push((from, note(rate / before), loud));
        }
    }
    let middle = median(&found)?;
    found.retain(|(_, pitch, _)| (pitch - middle).abs() <= ON);
    let on: f64 = found.iter().map(|(.., loud)| loud).sum();
    let pitch = median(&found)?;
    let loudest = found.iter().max_by(|a, b| a.2.total_cmp(&b.2))?.0;
    let long_enough = found.len() >= STEPS || count < frame.len() + STEPS * (HOP * rate) as usize && count as f64 >= 0.5 * frame.len() as f64;
    (long_enough && on >= SHARE * all && sounds(&mix[loudest..], super::dsp::midi_hz(pitch) / rate)).then_some(pitch)
}

/// The pitch half of what was found, by how loud it is, is under.
fn median(found: &[(usize, f64, f64)]) -> Option<f64> {
    let mut by_pitch: Vec<(f64, f64)> = found.iter().map(|(_, pitch, loud)| (*pitch, *loud)).collect();
    by_pitch.sort_by(|a, b| a.0.total_cmp(&b.0));
    let half = 0.5 * by_pitch.iter().map(|(_, loud)| loud).sum::<f64>();
    let mut sum = 0.0;
    by_pitch.into_iter().find_map(|(pitch, loud)| {
        sum += loud;
        (sum >= half).then_some(pitch)
    })
}

/// Whether `x` has something at `f` (a share of its rate) itself, and not only at multiples of it.
fn sounds(x: &[f64], f: f64) -> bool {
    let x = &x[..x.len().min((PERIODS / f) as usize)];
    let level = |f: f64| {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, v) in x.iter().enumerate() {
            let window = 0.5 - 0.5 * (std::f64::consts::TAU * (i as f64 + 0.5) / x.len() as f64).cos();
            let (sin, cos) = (std::f64::consts::TAU * f * i as f64).sin_cos();
            re += window * v * cos;
            im += window * v * sin;
        }
        re.hypot(im)
    };
    let most = (2..=HARMONICS).map(|k| k as f64 * f).filter(|f| *f < 0.5).map(level).fold(0.0, f64::max);
    level(f) > FAINT * most
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::dsp::midi_hz;
    use crate::audio::measure::{hiss, sung, vowel};
    use std::f64::consts::TAU;

    const RATE: f64 = 48000.0;

    fn heard(x: &[f64]) -> Option<f64> {
        let side: Vec<f32> = x.iter().map(|v| *v as f32).collect();
        find(&AudioBuffer::bare(RATE as u32, side.clone(), side))
    }

    /// `seconds` of what `at` says at each moment.
    fn made(seconds: f64, at: impl Fn(f64) -> f64) -> Vec<f64> {
        (0..(seconds * RATE) as usize).map(|i| at(i as f64 / RATE)).collect()
    }

    /// A struck note: harmonics that die away, the higher the sooner.
    fn struck(pitch: f64, t: f64) -> f64 {
        let hz = midi_hz(pitch);
        (1..=8).filter(|k| *k as f64 * hz < 0.45 * RATE).map(|k| k as f64).map(|k| (TAU * k * hz * t).sin() / k * (-t * (2.0 + k)).exp()).sum::<f64>() * 0.3
    }

    #[test]
    fn a_note_is_heard_from_the_lowest_to_the_highest_within_five_cents() {
        for pitch in [23.0, 28.3, 36.0, 45.0, 57.1, 60.0, 69.45, 84.0, 96.2, 107.0] {
            for (what, x) in [
                ("a sine", made(0.6, |t| 0.3 * (TAU * midi_hz(pitch) * t).sin())),
                ("struck", made(1.2, |t| struck(pitch, t))),
                ("a square", made(0.6, |t| (0..20).map(|k| (2 * k + 1) as f64).filter(|k| k * midi_hz(pitch) < 0.45 * RATE).map(|k| (TAU * k * midi_hz(pitch) * t).sin() / k * 0.3).sum())),
            ] {
                let found = heard(&x);
                assert!(found.is_some_and(|f| (f - pitch).abs() < 0.05), "{what} at {pitch}: {found:?}");
            }
        }
    }

    #[test]
    fn a_voice_with_a_vibrato_is_at_the_middle_of_it() {
        let (x, _) = sung(RATE, 1.5, |t| midi_hz(57.2 + 0.4 * (TAU * 5.5 * t).sin()), 1.0, 60);
        let found = heard(&vowel(&x, RATE));
        assert!(found.is_some_and(|f| (f - 57.2).abs() < 0.12), "{found:?}");
    }

    #[test]
    fn what_has_no_one_pitch_has_none() {
        let noise = hiss(RATE, 0.5, 200.0, 12000.0, 7);
        let kick = |t: f64| 0.8 * (TAU * (45.0 * t + 12.0 * (1.0 - (-t * 25.0).exp()))).sin() * (-t * 14.0).exp();
        for (what, x) in [
            ("noise", noise.iter().map(|v| v * 0.2).collect()),
            ("a kick", made(0.35, kick)),
            ("a major chord", made(1.0, |t| [60.0, 64.0, 67.0].iter().map(|p| struck(*p, t)).sum())),
            ("a minor chord", made(1.0, |t| [57.0, 60.0, 64.0].iter().map(|p| struck(*p, t)).sum())),
            ("a phrase", made(1.6, |t| struck([60.0, 62.0, 64.0, 67.0][(t / 0.4) as usize % 4], t % 0.4))),
            ("a slide", made(1.0, |t| 0.3 * (TAU * 200.0 * ((2.0 * t).exp2() - 1.0) / 2f64.ln() / 2.0).sin())),
            ("a click", made(0.004, |t| struck(60.0, t))),
            ("silence", vec![0.0; 24000]),
            ("nothing", Vec::new()),
        ] {
            assert_eq!(heard(&x), None, "{what}");
        }
    }
}
