//! The De-esser: finds what hisses in a voice and turns it down.
//!
//! A sung or spoken vowel has nearly all of its sound under 4 kHz; at an "s" that stops and there is
//! only noise over it. So an ess is told by how loud the band it lies in is against what is under it,
//! which is the same however loud the voice: dbx's de-esser (patent CA 1157953) takes the
//! difference of two RMS levels in dB, as slow as each other, and Linhard, Bulling and Wolf ("Frequency
//! Domain De-Essing for Hands-free Applications", DAGA 2017) find esses where the band has a tenth to
//! a quarter of the sound over 200 Hz. A threshold on the band's own level is there as well, for what
//! has other sounds under it all the time.
//!
//! How far it is over asks for as much to be taken off, up to the Amount, so a clear ess goes down by
//! all of it and one just over by little. The Compressor's smoothing takes it there, in the band alone
//! (`bands::Span`) or in the whole sound.

use super::bands::{Contrast, Crossovers, Span};
use super::dsp::{Block, Context, Effect, Glides, db_to_gain, param, peak};
use super::dynamics::{KeyCuts, Lookahead, Mean, PeakHold, Smooth, Times, reduction_db};
use crate::model::de_esser as d;

/// How far back the levels are heard, in seconds: a period of the lowest voices, whose pulses would
/// otherwise each be heard hissing and then not.
const WINDOW: f64 = 0.01;
/// Under this, in Hz, there is no voice: rumble and hum would hide an ess.
const RUMBLE: f64 = 100.0;
/// How wide the bend at the threshold is, in dB.
const KNEE: f64 = 6.0;
/// What is under the band is never heard as less than this power (−90 dB), so silence doesn't hiss.
const FLOOR: f64 = 1e-9;
/// How long something has to hiss before it is an ess, in seconds: a voice setting in is heard hissing
/// for a moment, as its highs come through the filters first, and its start would be turned down.
const LASTS: f64 = 0.002;
/// How long it takes from one mode, or what is listened to, to another, in seconds.
const SWITCH: f64 = 0.02;

pub struct DeEsser {
    crossovers: Crossovers,
    contrast: Contrast,
    /// Takes out what is under `RUMBLE`.
    ears: KeyCuts,
    /// Each side's mean square under the band and in it.
    powers: [[Mean; 2]; 2],
    /// The least each side has asked to be turned down by over the last `LASTS`, below 0.
    lasting: [PeakHold; 2],
    smooth: [Smooth; 2],
    /// The sound held back, and what was heard of it in the band.
    ahead: Lookahead<[[f64; 2]; 2]>,
    span: Span,
    /// How much of what it turns down it turns down in the whole sound, and how much of what comes
    /// out is what was taken out, and the band; None before the first block, which starts where they are.
    shares: Option<[f64; 3]>,
    glides: Glides,
    last: Option<super::Probe>,
}

impl DeEsser {
    pub(super) fn new(sample_rate: f64) -> Self {
        let mut ears = KeyCuts::default();
        ears.set(RUMBLE, 20000.0, sample_rate);
        let window = (WINDOW * sample_rate).round() as usize;
        let powers = std::array::from_fn(|_| {
            std::array::from_fn(|_| {
                let mut mean = Mean::new(window);
                mean.start(window, 0.0);
                mean
            })
        });
        Self {
            crossovers: Crossovers::new(sample_rate),
            contrast: Contrast::default(),
            ears,
            powers,
            lasting: std::array::from_fn(|_| {
                let mut hold = PeakHold::new(sample_rate);
                hold.next(0.0, 1);
                hold
            }),
            smooth: Default::default(),
            ahead: Lookahead::new(sample_rate),
            span: Span::default(),
            shares: None,
            glides: Glides::new(),
            last: None,
        }
    }
}

/// The band's bottom and top in Hz.
pub fn edges(low: f64, high: f64) -> [f64; 2] {
    [low, high.max(low * d::NARROWEST)]
}

impl Effect for DeEsser {
    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        self.process_keyed(ctx, params, buf, None);
    }

    /// Listens to the key if one is sidechained, or to its own input.
    fn process_keyed(&mut self, ctx: &Context, params: &[f32], buf: &mut Block, key: Option<&Block>) {
        let sr = ctx.sample_rate as f64;
        let input = peak(buf, ctx.len);
        let glide = self.glides.begin(params, ctx.len);
        let chosen = |index: usize| param(params, index, 0.0).round() as usize;
        let relative = chosen(d::DETECT) != d::LEVEL;
        let times = Times::new(param(params, d::ATTACK, 1.0), param(params, d::RELEASE, 25.0), false, sr);
        self.ahead.set(param(params, d::LOOKAHEAD, 2.0), sr);
        let shares = [chosen(d::MODE) == d::WHOLE, chosen(d::LISTEN) == d::TAKEN, chosen(d::LISTEN) == d::BAND].map(|on| on as usize as f64);
        let (fade, lasts) = (1.0 / (SWITCH * sr), (LASTS * sr) as u64);
        let [mut whole, mut taken, mut band] = self.shares.unwrap_or(shares);
        // Where an ess starts, in dB, and as a ratio of powers under which nothing is asked for.
        let threshold = |i: usize| {
            let db = if relative { d::over(glide.at(d::SENSITIVITY, i, 50.0)) } else { glide.at(d::THRESHOLD, i, -30.0) };
            (db, 10f64.powf((db - KNEE / 2.0) / 10.0))
        };
        let bends = glide.moved([d::SENSITIVITY, d::THRESHOLD]);
        let mut from = threshold(ctx.len.saturating_sub(1));
        let sweeps = glide.moved([d::LOW, d::HIGH]);
        let (mut most, mut least) = (0f64, 1f64);
        for i in 0..ctx.len {
            if i == 0 || sweeps {
                self.crossovers.ask(edges(glide.at(d::LOW, i, 4000.0), glide.at(d::HIGH, i, 14000.0)));
            }
            self.crossovers.step();
            self.contrast.follow(&self.crossovers);
            self.span.follow(&self.crossovers);
            if bends {
                from = threshold(i);
            }
            let amount = glide.at(d::AMOUNT, i, 8.0);
            let frame = [buf.l[i] as f64, buf.r[i] as f64];
            let keys = self.ears.hear(key.map_or(frame, |k| [k.l[i] as f64, k.r[i] as f64]));
            let mut heard = [0f64; 2];
            let asked: [f64; 2] = std::array::from_fn(|side| {
                let [under, within] = self.contrast.hear(keys[side], side);
                heard[side] = within;
                let [under, within] = [(0, under), (1, within)].map(|(k, x)| self.powers[side][k].next(x * x).max(0.0));
                let level = if relative { within / (under + FLOOR) } else { within };
                most = most.max(level);
                let asked = if level <= from.1 { 0.0 } else { (-reduction_db(10.0 * level.log10() - from.0, f64::INFINITY, KNEE)).min(amount) };
                -self.lasting[side].next(-asked, lasts)
            });
            // Each side by its own esses, and by the louder one's as far as linked, in dB.
            let louder = asked[0].max(asked[1]);
            let link = (glide.at(d::LINK, i, 100.0) / 100.0).clamp(0.0, 1.0);
            let down: [f64; 2] = std::array::from_fn(|side| self.smooth[side].next(asked[side] + (louder - asked[side]) * link, &times));
            let toward = |at: f64, to: f64| at + (to - at).clamp(-fade, fade);
            (whole, taken, band) = (toward(whole, shares[0]), toward(taken, shares[1]), toward(band, shares[2]));
            let gain = |db: f64| if db == 0.0 { 1.0 } else { db_to_gain(-db) };
            let [frame, heard] = self.ahead.pass([frame, heard]);
            let turned = self.span.turn(frame, down.map(|db| gain(db * (1.0 - whole))));
            let out: [f64; 2] = std::array::from_fn(|side| {
                let out = turned[side] * gain(down[side] * whole);
                if taken == 0.0 && band == 0.0 { out } else { out + (frame[side] - 2.0 * out) * taken + (heard[side] - out) * band }
            });
            least = least.min(gain(down[0].max(down[1])));
            (buf.l[i], buf.r[i]) = (out[0] as f32, out[1] as f32);
        }
        self.shares = Some([whole, taken, band]);
        let rest = 1.0 + (least - 1.0) * whole;
        self.last = Some(super::Probe {
            key: most.sqrt() as f32,
            input,
            output: peak(buf, ctx.len),
            gain: least as f32,
            bands: [rest, least, rest].map(|g| g as f32),
            ..Default::default()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::dsp::{Biquad, SLICE};
    use super::super::measure::{hiss, sung, vowel};
    use super::*;
    use crate::model::{Device, Uid};

    const RATE: f64 = 48000.0;

    fn device(edits: &[(usize, f32)]) -> Device {
        let mut device = Device::create("De-esser", Uid(1)).unwrap();
        for (i, v) in edits {
            device.params[*i].value = device.params[*i].normalize(*v);
        }
        device
    }

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        device(edits).params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// `left` and `right` through a De-esser at `rate`, `len` samples at a time, with what it makes of
    /// them put back to where it came in; and its probes.
    fn through(rate: f64, edits: &[(usize, f32)], left: &[f64], right: &[f64], len: usize) -> ([Vec<f64>; 2], Vec<super::super::Probe>) {
        let (params, late) = (values(edits), device(edits).builtin_latency(rate as f32) as usize);
        let mut fx = DeEsser::new(rate);
        let (mut out, mut probes) = ([Vec::new(), Vec::new()], Vec::new());
        let total = left.len() + late;
        for from in (0..total).step_by(len) {
            let len = len.min(total - from);
            let mut block = Block::default();
            for i in 0..len {
                block.l[i] = left.get(from + i).map_or(0.0, |v| *v as f32);
                block.r[i] = right.get(from + i).map_or(0.0, |v| *v as f32);
            }
            let ctx = Context { sample_rate: rate as f32, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len, tempo: 120.0, playing: true, frame: from as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            fx.process(&ctx, &params, &mut block);
            out[0].extend(block.l[..len].iter().map(|v| *v as f64));
            out[1].extend(block.r[..len].iter().map(|v| *v as f64));
            probes.extend(fx.probe());
        }
        (out.map(|side| side[late..].to_vec()), probes)
    }

    fn run(edits: &[(usize, f32)], x: &[f64]) -> Vec<f64> {
        through(RATE, edits, x, x, SLICE).0[0].clone()
    }

    fn rms(x: &[f64]) -> f64 {
        10.0 * (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).max(1e-30).log10()
    }

    /// A vowel at `hz`, its RMS at 1.
    fn ah(rate: f64, hz: f64, seconds: f64) -> Vec<f64> {
        let x = vowel(&sung(rate, seconds, |_| hz, 1.0, 1000).0, rate);
        let level = 10f64.powf(-rms(&x) / 20.0);
        x.iter().map(|v| v * level).collect()
    }

    /// `parts` one after another, each fading into the next over 10 ms.
    fn said(rate: f64, parts: &[Vec<f64>]) -> Vec<f64> {
        let fade = (0.01 * rate) as usize;
        let mut out: Vec<f64> = Vec::new();
        for part in parts {
            let from = out.len().saturating_sub(fade);
            for (i, v) in part.iter().enumerate() {
                let up = if from > 0 { (i as f64 / fade as f64).min(1.0) } else { 1.0 };
                let down = (part.len() - i) as f64 / fade as f64;
                let v = v * (up.min(down) * std::f64::consts::FRAC_PI_2).min(std::f64::consts::FRAC_PI_2).sin();
                match out.get_mut(from + i) {
                    Some(o) => *o += v,
                    None => out.push(v),
                }
            }
        }
        out
    }

    /// `x` times `db`.
    fn at(db: f64, x: &[f64]) -> Vec<f64> {
        x.iter().map(|v| v * 10f64.powf(db / 20.0)).collect()
    }

    /// Two sounds at once.
    fn both(a: &[f64], b: &[f64]) -> Vec<f64> {
        a.iter().zip(b).map(|(a, b)| a + b).collect()
    }

    /// How far `x` came down as `out` from `from` to `to` seconds, in dB.
    fn down(x: &[f64], out: &[f64], from: f64, to: f64) -> f64 {
        let part = (from * RATE) as usize..(to * RATE) as usize;
        rms(&x[part.clone()]) - rms(&out[part])
    }

    /// The furthest `a` is from `b`.
    fn apart(a: &[f64], b: &[f64]) -> f64 {
        a.iter().zip(b).fold(0.0, |m, (a, b)| m.max((a - b).abs()))
    }

    const WHOLE: (usize, f32) = (d::MODE, 1.0);

    #[test]
    fn esses_come_down_by_what_is_asked_and_vowels_stay_however_loud_the_voice() {
        // "Ah", "s", "ah", an "s" of a higher voice, "ah": from -10 dB down to -60.
        let word = said(RATE, &[ah(RATE, 110.0, 0.4), hiss(RATE, 0.2, 5000.0, 10000.0, 1), ah(RATE, 220.0, 0.4), at(-6.0, &hiss(RATE, 0.2, 6500.0, 12000.0, 2)), ah(RATE, 700.0, 0.4)]);
        for loud in [-10.0, -30.0, -60.0] {
            let x = at(loud, &word);
            for amount in [3.0, 8.0, 16.0] {
                // The band alone within a seventh: what an ess has at its edges and past them comes down less.
                for (mode, most) in [((d::MODE, 0.0), amount / 7.0), (WHOLE, 0.05)] {
                    let out = run(&[(d::AMOUNT, amount), mode], &x);
                    for (from, to) in [(0.43, 0.56), (1.01, 1.14)] {
                        let down = down(&x, &out, from, to);
                        assert!((down - amount as f64).abs() < most as f64, "{loud} dB, mode {}: an ess at {from} s came down {down:.2} dB of {amount}", mode.1);
                    }
                    // The vowels but for the ess's fades and its last turning back up.
                    for (from, to) in [(0.05, 0.37), (0.75, 0.94), (1.35, 1.5)] {
                        let part = (from * RATE) as usize..(to * RATE) as usize;
                        let off = apart(&x[part.clone()], &out[part]) * 10f64.powf(-loud / 20.0);
                        assert!(off < 0.02, "{loud} dB, mode {}: the vowel at {from} s is off by {off:.4} of its level", mode.1);
                    }
                }
            }
        }
    }

    #[test]
    fn what_an_ess_is_stands_far_from_what_is_none() {
        // What it goes by, in dB. Vowels low and high, one with breath in it, and bare sawtooths, brighter
        // than a voice ever is; then esses, a "sh", an "f" and a "z", a vowel's voice under it.
        let level = |x: &[f64]| {
            let x = at(-20.0, x);
            let probes = through(RATE, &[], &x, &x, SLICE).1;
            let settled = probes[100..300].iter().map(|p| 20.0 * p.key.log10());
            settled.fold([f32::MAX, f32::MIN], |[a, b], v| [a.min(v), b.max(v)])
        };
        let saw = |hz: f64| sung(RATE, 0.5, |_| hz, 1.0, 1000).0;
        let breath = both(&ah(RATE, 220.0, 0.5), &at(-20.0, &hiss(RATE, 0.5, 1000.0, 16000.0, 3)));
        for (name, x, most) in [("ah at 90 Hz", ah(RATE, 90.0, 0.5), -40.0), ("ah at 880 Hz", ah(RATE, 880.0, 0.5), -40.0), ("a breathy ah", breath, -18.0), ("a sawtooth at 90 Hz", saw(90.0), -11.0), ("a sawtooth at 440 Hz", saw(440.0), -11.0)] {
            let [_, high] = level(&x);
            assert!(high < most, "{name}: {high:.1} dB");
        }
        let z = both(&ah(RATE, 160.0, 0.5), &hiss(RATE, 0.5, 4500.0, 10000.0, 6));
        for (name, x, least) in [("s", hiss(RATE, 0.5, 4500.0, 9000.0, 1), 25.0), ("a high s", hiss(RATE, 0.5, 6000.0, 12000.0, 2), 25.0), ("sh", hiss(RATE, 0.5, 2000.0, 7000.0, 4), 5.0), ("f", hiss(RATE, 0.5, 1000.0, 14000.0, 5), 5.0), ("z", z, -3.0)] {
            let [low, _] = level(&x);
            assert!(low > least, "{name}: {low:.1} dB");
        }
        assert_eq!(d::over(50.0), -8.0, "an ess starts between them");
        assert!((d::sensitivity(d::over(30.0)) - 30.0).abs() < 1e-9);
    }

    #[test]
    fn doing_nothing_it_passes_a_sound_to_the_bit() {
        let vowel = at(-12.0, &ah(RATE, 220.0, 0.5));
        let ess = at(-12.0, &hiss(RATE, 0.5, 5000.0, 11000.0, 4));
        for ahead in 0..4 {
            for mode in [(d::MODE, 0.0), WHOLE] {
                for (name, x, edits) in [("a vowel", &vowel, vec![mode, (d::LOOKAHEAD, ahead as f32)]), ("an ess at no Amount", &ess, vec![mode, (d::AMOUNT, 0.0), (d::LOOKAHEAD, ahead as f32)])] {
                    let input: Vec<f64> = x.iter().map(|v| *v as f32 as f64).collect();
                    assert!(run(&edits, x) == input, "{name}, mode {}, lookahead {ahead}: as late as it says, and as it was", mode.1);
                }
            }
        }
        let quiet = run(&[], &said(RATE, &[ess, vec![0.0; 24000]]));
        assert!(quiet[quiet.len() - 4800..].iter().all(|v| *v == 0.0), "and silence after an ess is silence");
    }

    #[test]
    fn looking_ahead_it_is_down_as_an_ess_starts_and_back_up_soon_after() {
        let x = at(-14.0, &said(RATE, &[ah(RATE, 200.0, 0.3), hiss(RATE, 0.12, 5000.0, 11000.0, 8), ah(RATE, 200.0, 0.3)]));
        // The gain in dB as the ess (fading in from 0.29 s, over by 0.41) comes out, `t` seconds in.
        let gain = |ahead: usize, t: f64| {
            let probes = through(RATE, &[(d::LOOKAHEAD, ahead as f32)], &x, &x, 16).1;
            20.0 * probes[((t + [0.0, 0.001, 0.005, 0.01][ahead]) * RATE / 16.0) as usize].gain.log10()
        };
        // Half way through the fade: with none, still up; the 5 ms it starts with, half way.
        assert!(gain(0, 0.295) > -0.1 && gain(2, 0.295) < -3.0 && gain(2, 0.3) < -7.5 && gain(3, 0.295) < -7.5, "{:.1}, {:.1} and {:.1} dB", gain(0, 0.295), gain(2, 0.295), gain(3, 0.295));
        assert!(gain(2, 0.28) > -0.01, "and not before the ess is near: {:.2} dB", gain(2, 0.28));
        assert!(gain(2, 0.4) < -7.9 && gain(2, 0.45) > -2.5 && gain(2, 0.55) > -0.05, "back up after it: {:.1}, {:.1} and {:.2} dB", gain(2, 0.4), gain(2, 0.45), gain(2, 0.55));
    }

    #[test]
    fn a_vowel_setting_in_is_no_ess() {
        // From silence, at once or over a few milliseconds: its highs come through the filters first, and
        // heard as an ess they had its start turned down by up to 8 dB, back up 50 ms on.
        for hz in [100.0, 200.0, 400.0] {
            for fade in [1e-6, 0.002, 0.01] {
                let sung = ah(RATE, hz, 0.3);
                let mut x = vec![0.0; 4800];
                x.extend(sung.iter().enumerate().map(|(i, v)| v * 0.2 * (i as f64 / RATE / fade).min(1.0)));
                let least = through(RATE, &[], &x, &x, SLICE).1.iter().map(|p| p.gain).fold(1.0, f32::min);
                assert_eq!(least, 1.0, "{hz} Hz over {fade} s");
            }
        }
    }

    #[test]
    fn listening_gives_what_it_takes_out_and_the_band_it_hears() {
        let x = at(-14.0, &said(RATE, &[ah(RATE, 200.0, 0.3), hiss(RATE, 0.3, 5000.0, 11000.0, 8), ah(RATE, 200.0, 0.3)]));
        for mode in [(d::MODE, 0.0), WHOLE] {
            let (out, taken) = (run(&[mode], &x), run(&[mode, (d::LISTEN, d::TAKEN as f32)], &x));
            assert!(apart(&both(&out, &taken), &x) < 1e-6, "mode {}: what comes out and what was taken out are the sound", mode.1);
            assert!(rms(&taken[2400..12000]) < -120.0 && rms(&taken[16800..26400]) > -30.0, "nothing of the vowel, and of the ess {:.1} dB", rms(&taken[16800..26400]));
        }
        let heard = run(&[(d::LISTEN, d::BAND as f32)], &x);
        assert!(rms(&heard[2400..12000]) < -50.0 && (rms(&heard[16800..26400]) - rms(&x[16800..26400])).abs() < 0.5, "the vowel's {:.1} dB, the ess's {:.1} of {:.1}", rms(&heard[2400..12000]), rms(&heard[16800..26400]), rms(&x[16800..26400]));
    }

    #[test]
    fn linked_sides_go_down_together_and_unlinked_each_by_its_own_esses() {
        let (ess, vowel) = (at(-20.0, &hiss(RATE, 0.5, 5000.0, 11000.0, 4)), at(-20.0, &ah(RATE, 220.0, 0.5)));
        let right = |link: f32| down(&vowel, &through(RATE, &[WHOLE, (d::LINK, link)], &ess, &vowel, SLICE).0[1], 0.1, 0.45);
        assert!(right(0.0).abs() < 1e-6 && (right(50.0) - 4.0).abs() < 0.05 && (right(100.0) - 8.0).abs() < 0.05, "{:.2}, {:.2} and {:.2} dB", right(0.0), right(50.0), right(100.0));
    }

    #[test]
    fn it_goes_by_a_key_in_place_of_what_it_turns_down() {
        let (ess, vowel) = (at(-20.0, &hiss(RATE, 0.5, 5000.0, 11000.0, 4)), at(-20.0, &ah(RATE, 220.0, 0.5)));
        for (x, key, down) in [(&vowel, &ess, 8.0), (&ess, &vowel, 0.0)] {
            let (mut fx, params) = (DeEsser::new(RATE), values(&[WHOLE]));
            let block = |x: &[f64]| {
                let mut block = Block::default();
                x.iter().enumerate().for_each(|(i, v)| (block.l[i], block.r[i]) = (*v as f32, *v as f32));
                block
            };
            for (n, (x, key)) in x.chunks_exact(SLICE).zip(key.chunks_exact(SLICE)).enumerate() {
                let ctx = Context { sample_rate: RATE as f32, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: true, frame: 0, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
                fx.process_keyed(&ctx, &params, &mut block(x), Some(&block(key)));
                let gain = -20.0 * fx.probe().unwrap().gain.log10();
                assert!(n < 50 || (gain - down).abs() < 0.05, "block {n}: {gain:.2} dB of {down}");
            }
        }
    }

    #[test]
    fn by_its_level_it_finds_an_ess_with_other_sounds_under_it() {
        // Under a bass 15 dB louder, relative, it is no ess.
        let bass = at(-9.0, &sung(RATE, 0.6, |_| 110.0, 1.0, 4).0);
        let ess = at(-24.0, &hiss(RATE, 0.6, 5000.0, 11000.0, 4));
        let bass = at(-9.0 - rms(&bass), &bass);
        let taken = |edits: &[(usize, f32)], x: &[f64]| {
            let edits: Vec<(usize, f32)> = edits.iter().copied().chain([WHOLE]).collect();
            down(x, &run(&edits, x), 0.2, 0.55)
        };
        let x = both(&bass, &ess);
        assert!(taken(&[], &x) < 0.1, "relative: {:.2} dB", taken(&[], &x));
        let level = [(d::DETECT, d::LEVEL as f32), (d::THRESHOLD, -30.0)];
        // It is brought down to the threshold, and one under it is left.
        assert!((taken(&level, &x) - 6.0).abs() < 0.7, "by level: {:.2} dB", taken(&level, &x));
        assert!(taken(&level, &both(&bass, &at(-12.0, &ess))) < 0.05);
        // And rumble under a voice hides no ess.
        let rumble: Vec<f64> = (0..x.len()).map(|i| (std::f64::consts::TAU * 25.0 * i as f64 / RATE).sin() * 0.25).collect();
        let heard = through(RATE, &[], &both(&rumble, &ess), &both(&rumble, &ess), SLICE).1[300];
        assert!(heard.gain < 0.45, "over rumble as loud as a voice: {:.2}", heard.gain);
    }

    #[test]
    fn it_does_the_same_at_every_rate_and_however_the_blocks_fall() {
        let word = |rate: f64| at(-14.0, &said(rate, &[ah(rate, 200.0, 0.3), hiss(rate, 0.2, 5000.0, 8000.0, 8), ah(rate, 200.0, 0.3)]));
        let x = word(RATE);
        let whole = run(&[], &x);
        for len in [1, 7, 33] {
            assert!(through(RATE, &[], &x, &x, len).0[0] == whole, "in blocks of {len}");
        }
        let down = |rate: f64| {
            let x = word(rate);
            let out = through(rate, &[], &x, &x, SLICE).0[0].clone();
            let part = (0.33 * rate) as usize..(0.46 * rate) as usize;
            rms(&x[part.clone()]) - rms(&out[part])
        };
        for rate in [44100.0, 96000.0] {
            assert!((down(rate) - down(RATE)).abs() < 0.1, "at {rate}: {:.2} dB against {:.2}", down(rate), down(RATE));
        }
    }

    #[test]
    fn switching_what_it_turns_down_and_what_is_heard_does_not_click() {
        // Over 6 kHz under a full-scale 100 Hz sine with an ess turned down on the key, where each choice
        // changes: a jump would be a click of as much as the sine changes by.
        let tone: Vec<f64> = (0..48000).map(|i| (std::f64::consts::TAU * 100.0 * i as f64 / RATE).sin()).collect();
        let key = hiss(RATE, 1.0, 5000.0, 11000.0, 4);
        for (index, to) in [(d::MODE, 1.0), (d::LISTEN, d::TAKEN as f32), (d::LISTEN, d::BAND as f32), (d::AMOUNT, 0.0)] {
            let mut fx = DeEsser::new(RATE);
            let mut high = [Biquad::default(); 4];
            high.iter_mut().for_each(|b| b.highpass(6000.0, RATE));
            let (mut most, mut whole) = (0f64, values(&[(index, to)]));
            // Heard in the band is the key, not the tone: quiet, so what is measured is the fade.
            let quiet = if to == d::BAND as f32 { 0.0 } else { 0.1 };
            let before = values(&[]);
            whole[index] = to;
            for (n, chunk) in tone.chunks_exact(SLICE).enumerate() {
                let (mut block, mut keyed) = (Block::default(), Block::default());
                for (i, v) in chunk.iter().enumerate() {
                    (block.l[i], block.r[i]) = (*v as f32, *v as f32);
                    keyed.l[i] = (key[n * SLICE + i] * quiet) as f32;
                    keyed.r[i] = keyed.l[i];
                }
                let ctx = Context { sample_rate: RATE as f32, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: true, frame: 0, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
                fx.process_keyed(&ctx, if n < 375 { &before } else { &whole }, &mut block, Some(&keyed));
                for v in &block.l {
                    let left = high.iter_mut().fold(*v as f64, |x, b| b.run(x, 0));
                    most = if n < 300 { 0.0 } else { most.max(left.abs()) };
                }
            }
            assert!(most < 1e-3, "parameter {index} to {to}: {:.1} dB", 20.0 * most.log10());
        }
    }
}
