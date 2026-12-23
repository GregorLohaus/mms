//! The Utility: what almost every track needs of its two sides. An offset taken off, a side turned
//! over, one side or what the two share or don't heard alone, how far apart they are, the lows kept
//! in the middle, then how loud it is and where it is panned. Set to do nothing it leaves its input
//! as it is, bit for bit.

use super::dsp::{Block, Context, DcBlock, Eased, Effect, db_to_gain, param, peak};
use super::stereo::{self, LowMono};
use crate::model::utility as u;

/// How long each of the two stages takes that everything here moves through, in seconds: long enough
/// that a knob dragged in steps and a switch don't tick, short enough to follow an automated gate.
const MOVE: f64 = 0.002;

/// Where the offset filter cuts, in Hz: at 20 Hz it takes 0.1 dB, and an offset is 60 dB down in 0.4 s.
const OFFSET: f64 = 3.0;

/// How much of each side that comes in (left, right) is in each side that goes on (the left, then the
/// right): the sides turned over, what is heard of them and how far apart, before the lows are kept in
/// the middle.
fn turned(params: &[f32]) -> [f64; 4] {
    let mode = param(params, u::CHANNELS, 0.0).round() as usize;
    let width = (param(params, u::WIDTH, 100.0) / 100.0).max(0.0);
    let from = |index: usize, side: [f64; 2]| {
        let sign = if param(params, index, 0.0) >= 0.5 { -1.0 } else { 1.0 };
        let [mid, apart] = stereo::mid_side(side);
        let heard = match mode {
            u::LEFT => [side[0]; 2],
            u::RIGHT => [side[1]; 2],
            u::SWAP => [side[1], side[0]],
            u::MONO | u::MID => stereo::left_right([mid, 0.0]),
            u::SIDE => stereo::left_right([0.0, apart]),
            _ => side,
        };
        stereo::widen(heard, width).map(|x| x * sign)
    };
    let (left, right) = (from(u::INVERT_LEFT, [1.0, 0.0]), from(u::INVERT_RIGHT, [0.0, 1.0]));
    [left[0], right[0], left[1], right[1]]
}

/// Where a sound only on the left and one only on the right come out, on each side, whatever the
/// Gain: for its picture. What is below Mono Below comes nearer the middle than that.
pub fn placed(params: &[f32]) -> [[f64; 2]; 2] {
    let ([ll, rl, lr, rr], [left, right]) = (turned(params), stereo::pan(param(params, u::PAN, 0.0) / 100.0));
    [[ll * left, lr * right], [rl * left, rr * right]]
}

pub struct Utility {
    /// Each side's offset filter, how much of each sample they keep, and how much they are heard.
    offsets: [DcBlock; 2],
    keep: f64,
    centred: Eased<1>,
    turned: Eased<4>,
    low: LowMono,
    /// Each side's gain, the pan in it.
    gains: Eased<2>,
    last: Option<super::Probe>,
}

impl Utility {
    pub fn new(sample_rate: f64) -> Self {
        Self {
            offsets: Default::default(),
            keep: DcBlock::keep(OFFSET, sample_rate),
            centred: Eased::new(MOVE, sample_rate),
            turned: Eased::new(MOVE, sample_rate),
            low: LowMono::new(sample_rate),
            gains: Eased::new(MOVE, sample_rate),
            last: None,
        }
    }

    /// Whether it does nothing and nothing in it is on its way anywhere.
    fn idle(&self) -> bool {
        self.centred.rests_at([0.0]) && self.turned.rests_at([1.0, 0.0, 0.0, 1.0]) && self.low.idle() && self.gains.rests_at([1.0; 2])
    }

    fn run(&mut self, frame: [f64; 2]) -> [f64; 2] {
        let moving = self.centred.step();
        let [centred] = self.centred.at();
        let mut frame = frame;
        if centred > 0.0 {
            for (x, offset) in frame.iter_mut().zip(&mut self.offsets) {
                *x += (offset.run(*x, self.keep) - *x) * centred;
            }
        } else if moving {
            self.offsets = Default::default();
        }
        self.turned.step();
        let [ll, rl, lr, rr] = self.turned.at();
        let [left, right] = self.low.run([frame[0] * ll + frame[1] * rl, frame[0] * lr + frame[1] * rr]);
        self.gains.step();
        let gains = self.gains.at();
        [left * gains[0], right * gains[1]]
    }
}

impl Effect for Utility {
    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let input = peak(buf, ctx.len);
        let db = param(params, u::GAIN, 0.0);
        let gain = if db <= -59.9 { 0.0 } else { db_to_gain(db) };
        self.gains.ask(stereo::pan(param(params, u::PAN, 0.0) / 100.0).map(|side| side * gain));
        self.turned.ask(turned(params));
        self.centred.ask([(param(params, u::DC_FILTER, 0.0) >= 0.5) as u8 as f64]);
        let below = param(params, u::MONO_BELOW, u::ALL_WIDE as f64);
        self.low.set((below > u::ALL_WIDE as f64 * 1.01).then_some(below));
        if !self.idle() {
            for (left, right) in buf.l.iter_mut().zip(&mut buf.r).take(ctx.len) {
                [*left, *right] = self.run([*left as f64, *right as f64]).map(|x| x as f32);
            }
        }
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: 1.0, ..Default::default() });
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }
}

#[cfg(test)]
mod tests {
    use super::super::dsp::{Biquad, SLICE, white};
    use super::*;
    use crate::model::{Device, Uid};

    const RATE: f64 = 48000.0;

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut device = Device::create("Utility", Uid(1)).unwrap();
        for (i, v) in edits {
            device.params[*i].value = device.params[*i].normalize(*v);
        }
        device.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// `input` through a Utility at `rate` in blocks of `len`, set as `params` has it at each time.
    fn through(input: &[[f32; 2]], rate: f64, len: usize, params: impl Fn(f64) -> Vec<f32>) -> Vec<[f32; 2]> {
        let mut fx = Utility::new(rate);
        let mut out = Vec::new();
        for (b, frames) in input.chunks(len).enumerate() {
            let mut buf = Block::default();
            for (i, [l, r]) in frames.iter().enumerate() {
                (buf.l[i], buf.r[i]) = (*l, *r);
            }
            let ctx = Context { sample_rate: rate as f32, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: frames.len(), tempo: 120.0, playing: true, frame: (b * len) as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            fx.process(&ctx, &params((b * len) as f64 / rate), &mut buf);
            out.extend((0..frames.len()).map(|i| [buf.l[i], buf.r[i]]));
        }
        out
    }

    fn set(input: &[[f32; 2]], edits: &[(usize, f32)]) -> Vec<[f32; 2]> {
        let params = values(edits);
        through(input, RATE, SLICE, |_| params.clone())
    }

    fn noise(n: usize) -> Vec<[f32; 2]> {
        let mut seed = 7;
        (0..n).map(|_| [white(&mut seed) as f32 * 0.5, white(&mut seed) as f32 * 0.5]).collect()
    }

    fn tone(hz: f64, gains: [f32; 2], seconds: f64) -> Vec<[f32; 2]> {
        (0..(seconds * RATE) as usize).map(|i| (std::f64::consts::TAU * hz * i as f64 / RATE).sin() as f32).map(|x| gains.map(|g| g * x)).collect()
    }

    fn close(a: &[[f32; 2]], b: &[[f32; 2]], within: f32) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a[0] - b[0]).abs() <= within && (a[1] - b[1]).abs() <= within)
    }

    #[test]
    fn untouched_it_passes_its_input_bit_for_bit() {
        let mut input = noise(9600);
        input[5] = [-0.0, f32::MIN_POSITIVE / 4.0];
        let bits = |x: &[[f32; 2]]| x.iter().flatten().map(|v| v.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(&set(&input, &[])), bits(&input));
        // And again once everything has been moved and put back.
        let moved = values(&[(u::GAIN, -20.0), (u::PAN, 40.0), (u::WIDTH, 150.0), (u::MONO_BELOW, 200.0), (u::CHANNELS, u::SWAP as f32), (u::INVERT_LEFT, 1.0), (u::DC_FILTER, 1.0)]);
        let out = through(&input, RATE, SLICE, |t| if t < 0.05 { moved.clone() } else { values(&[]) });
        assert_ne!(bits(&out[..2400]), bits(&input[..2400]));
        assert_eq!(bits(&out[8000..]), bits(&input[8000..]));
    }

    #[test]
    fn it_turns_down_to_silence_and_up_by_what_it_says() {
        let input = noise(4800);
        assert!(set(&input, &[(u::GAIN, -60.0)]).iter().flatten().all(|x| *x == 0.0));
        for db in [-59.0f32, -12.0, 6.0, 24.0] {
            let gain = 10f32.powf(db / 20.0);
            let want: Vec<[f32; 2]> = input.iter().map(|f| f.map(|x| x * gain)).collect();
            assert!(close(&set(&input, &[(u::GAIN, db)]), &want, gain * 1e-5), "{db} dB");
        }
    }

    #[test]
    fn each_channel_mode_width_and_side_turned_over_is_heard_as_it_says() {
        let input = noise(480);
        let cases: [(&[(usize, f32)], fn([f32; 2]) -> [f32; 2]); 12] = [
            (&[(u::CHANNELS, u::LEFT as f32)], |[l, _]| [l, l]),
            (&[(u::CHANNELS, u::RIGHT as f32)], |[_, r]| [r, r]),
            (&[(u::CHANNELS, u::SWAP as f32)], |[l, r]| [r, l]),
            (&[(u::CHANNELS, u::MONO as f32)], |[l, r]| [(l + r) * 0.5; 2]),
            (&[(u::CHANNELS, u::MID as f32)], |[l, r]| [(l + r) * 0.5; 2]),
            (&[(u::CHANNELS, u::SIDE as f32)], |[l, r]| [(l - r) * 0.5, (r - l) * 0.5]),
            (&[(u::WIDTH, 0.0)], |[l, r]| [(l + r) * 0.5; 2]),
            (&[(u::WIDTH, 200.0)], |[l, r]| [l * 1.5 - r * 0.5, r * 1.5 - l * 0.5]),
            (&[(u::INVERT_LEFT, 1.0)], |[l, r]| [-l, r]),
            (&[(u::INVERT_RIGHT, 1.0)], |[l, r]| [l, -r]),
            // A side is turned over before the two are added up, so a pair recorded out of step comes right.
            (&[(u::INVERT_RIGHT, 1.0), (u::CHANNELS, u::MONO as f32)], |[l, r]| [(l - r) * 0.5; 2]),
            (&[(u::PAN, 100.0), (u::CHANNELS, u::LEFT as f32)], |[l, _]| [0.0, l * std::f32::consts::SQRT_2]),
        ];
        for (edits, heard) in cases {
            let want: Vec<[f32; 2]> = input.iter().map(|f| heard(*f)).collect();
            assert!(close(&set(&input, edits), &want, 1e-6), "{edits:?}");
        }
        // The mid and the side of a sound, each in a layer of its own, add up to it.
        let (mid, side) = (set(&input, &[(u::CHANNELS, u::MID as f32)]), set(&input, &[(u::CHANNELS, u::SIDE as f32)]));
        let both: Vec<[f32; 2]> = mid.iter().zip(&side).map(|(m, s)| [m[0] + s[0], m[1] + s[1]]).collect();
        assert!(close(&both, &input, 1e-6));
    }

    #[test]
    fn the_picture_places_each_side_where_it_is_heard() {
        for edits in [&[][..], &[(u::PAN, -35.0), (u::WIDTH, 160.0)], &[(u::CHANNELS, u::SWAP as f32), (u::WIDTH, 40.0), (u::INVERT_RIGHT, 1.0)]] {
            let params = values(edits);
            for (side, alone) in [[1.0, 0.0], [0.0, 1.0]].into_iter().enumerate() {
                let out = set(&[alone; 64], edits)[63];
                assert!(placed(&params)[side].iter().zip(out).all(|(p, o)| (*p as f32 - o).abs() < 1e-6), "{edits:?}: {:?} against {out:?}", placed(&params)[side]);
            }
        }
    }

    #[test]
    fn the_lows_go_to_the_middle_and_the_rest_stays_as_wide() {
        // As wide as can be, the sides opposite: how much of it is left.
        let left = |hz: f64| {
            let out = set(&tone(hz, [0.5, -0.5], 0.5), &[(u::MONO_BELOW, 150.0)]);
            20.0 * (out[12000..].iter().fold(0f32, |m, f| m.max(f[0].abs())) / 0.5).log10()
        };
        assert!(left(40.0) < -44.0 && (left(150.0) + 6.0).abs() < 0.1 && left(1000.0).abs() < 0.05, "{:.1} dB at 40 Hz, {:.1} at 150, {:.2} at 1000", left(40.0), left(150.0), left(1000.0));
    }

    #[test]
    fn the_offset_filter_takes_an_offset_off_and_leaves_the_bass() {
        let input: Vec<[f32; 2]> = tone(40.0, [0.4, 0.4], 1.5).into_iter().map(|f| [f[0] + 0.25, f[1] - 0.1]).collect();
        let out = set(&input, &[(u::DC_FILTER, 1.0)]);
        // The last half second, a whole number of cycles.
        let last = &out[48000..];
        for ch in 0..2 {
            let offset = last.iter().map(|f| f[ch] as f64).sum::<f64>() / last.len() as f64;
            let level = (last.iter().map(|f| (f[ch] as f64 - offset).powi(2)).sum::<f64>() / last.len() as f64).sqrt() * std::f64::consts::SQRT_2;
            let db = 20.0 * (level / 0.4).log10();
            assert!(offset.abs() < 1e-5 && db.abs() < 0.05, "side {ch}: {offset} off, the bass {db:.3} dB");
        }
    }

    #[test]
    fn nothing_moved_or_switched_ticks() {
        // What is over 2 kHz under a full 100 Hz tone, the sides against each other. A gain that
        // goes to each new value over a block, as a track's does, leaves -73 dB dragged so and -39 dB
        // thrown.
        let drag = |t: f64, from: f32, to: f32| from + (to - from) * ((t * 60.0).floor() / 120.0) as f32;
        let flip = |t: f64, a: f32, b: f32| if ((t * 4.0) as usize).is_multiple_of(2) { a } else { b };
        let input = tone(100.0, [1.0, -0.3], 2.0);
        let cases: [(&str, &dyn Fn(f64) -> (usize, f32), f64); 8] = [
            ("the gain dragged", &|t| (u::GAIN, drag(t, -30.0, 0.0)), -100.0),
            ("the gain thrown", &|t| (u::GAIN, flip(t, 0.0, -60.0)), -75.0),
            ("the pan thrown", &|t| (u::PAN, flip(t, -100.0, 100.0)), -75.0),
            ("the width thrown", &|t| (u::WIDTH, flip(t, 0.0, 200.0)), -75.0),
            ("a side turned over", &|t| (u::INVERT_LEFT, flip(t, 0.0, 1.0)), -75.0),
            ("the sides swapped", &|t| (u::CHANNELS, flip(t, 0.0, u::SWAP as f32)), -75.0),
            ("the lows' crossover on and off", &|t| (u::MONO_BELOW, flip(t, 20.0, 120.0)), -90.0),
            ("the offset filter on and off", &|t| (u::DC_FILTER, flip(t, 0.0, 1.0)), -100.0),
        ];
        for (name, at, most) in cases {
            let out = through(&input, RATE, SLICE, |t| values(&[at(t)]));
            let mut above = [Biquad::default(); 4];
            above.iter_mut().for_each(|b| b.highpass(2000.0, RATE));
            let over = out.iter().map(|f| above.iter_mut().fold(f[0] as f64, |x, b| b.run(x, 0)).abs());
            let db = 20.0 * over.skip(2400).fold(1e-12, f64::max).log10();
            assert!(db < most, "{name}: {db:.1} dB over 2 kHz");
        }
    }

    #[test]
    fn it_sounds_the_same_however_the_blocks_fall_and_never_blows_up() {
        let input = noise(9600);
        let edits = [(u::GAIN, -3.0), (u::PAN, 25.0), (u::WIDTH, 150.0), (u::MONO_BELOW, 180.0), (u::INVERT_RIGHT, 1.0), (u::DC_FILTER, 1.0)];
        let params = values(&edits);
        let whole = through(&input, RATE, SLICE, |_| params.clone());
        for len in [1, 17, 48] {
            assert_eq!(through(&input, RATE, len, |_| params.clone()), whole, "in blocks of {len}");
        }
        // Everything somewhere else in its range every block.
        let seed = std::cell::Cell::new(3u32);
        let random = || {
            let mut s = seed.get();
            let x = white(&mut s) * 0.5 + 0.5;
            seed.set(s);
            x as f32
        };
        let device = Device::create("Utility", Uid(1)).unwrap();
        let out = through(&noise(96000), 96000.0, SLICE, |_| device.params.iter().map(|p| p.denormalize(random())).collect());
        // At most 24 dB up, panned over, twice as wide, over a crossover's allpass.
        assert!(out.iter().flatten().all(|x| x.abs() < 0.5 * 15.9 * 1.42 * 2.0 * 2.9), "{}", out.iter().flatten().fold(0f32, |m, x| m.max(x.abs())));
    }
}
