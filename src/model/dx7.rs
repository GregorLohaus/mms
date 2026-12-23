//! Reads the voices of a DX7 from the system exclusive messages it sends them in (`.syx` files): one
//! voice, or a bank of 32; and sets an FM Synth as each one is. What the numbers mean (how fast a rate
//! is, how loud a level) is as it was measured on the instrument, whose chips worked at 49096 Hz.
//!
//! What comes out otherwise than there: every note has an LFO of its own, which comes in evenly over
//! its delay; and its steps, in level and in time, are gone.

use super::device::Device;
use super::fm::{self, OPS};
use super::lfo::Wave;

/// A voice's 155 numbers, in the order a message with one voice has them, and its name.
#[derive(Clone, PartialEq, Debug)]
pub struct Voice {
    pub name: String,
    data: [u8; LENGTH],
}

const LENGTH: usize = 155;
/// How many of them each operator has, the sixth first.
const OP: usize = 21;
/// A bank's voices are packed into as many bytes each, an operator's into as many.
const PACKED: usize = 128;
const PACKED_OP: usize = 17;
const BANK: usize = 32;

/// How many samples a second its chips worked at.
const RATE: f64 = 49096.0;

/// The voices in `bytes`, every message of the file read, or what is wrong with it.
pub fn read(bytes: &[u8]) -> Result<Vec<Voice>, String> {
    let mut voices = Vec::new();
    for message in bytes.split(|b| *b == 0xF0).skip(1) {
        // Yamaha's, on any channel; what kind and how long; then what it is, a checksum and the end.
        let [0x43, channel, kind, high, low, rest @ ..] = message else { continue };
        if channel & 0x70 != 0 {
            continue;
        }
        let length = (*high as usize) << 7 | *low as usize;
        let Some(data) = rest.get(..length).filter(|d| d.iter().all(|b| *b < 0x80)) else { continue };
        match (kind, length) {
            (0, LENGTH) => voices.push(Voice::new(data.try_into().map_err(|_| "a voice cut short")?)),
            (9, _) if length == BANK * PACKED => voices.extend(data.as_chunks::<PACKED>().0.iter().map(|packed| Voice::unpack(packed))),
            _ => {}
        }
    }
    if voices.is_empty() { Err("no DX7 voices in that file".into()) } else { Ok(voices) }
}

impl Voice {
    fn new(data: [u8; LENGTH]) -> Self {
        let name: String = data[145..].iter().map(|b| if (0x20..0x7F).contains(b) { *b as char } else { ' ' }).collect();
        Self { name: name.trim().to_string(), data }
    }

    /// One of a bank's: several small numbers to a byte.
    fn unpack(from: &[u8]) -> Self {
        let mut data = [0; LENGTH];
        for o in 0..OPS {
            let (from, to) = (&from[o * PACKED_OP..], &mut data[o * OP..(o + 1) * OP]);
            to[..11].copy_from_slice(&from[..11]);
            (to[11], to[12]) = (from[11] & 3, from[11] >> 2 & 3);
            (to[13], to[20]) = (from[12] & 7, from[12] >> 3 & 15);
            (to[14], to[15]) = (from[13] & 3, from[13] >> 2 & 7);
            to[16] = from[14];
            (to[17], to[18]) = (from[15] & 1, from[15] >> 1 & 31);
            to[19] = from[16];
        }
        let from = &from[OPS * PACKED_OP..];
        let to = &mut data[OPS * OP..];
        to[..8].copy_from_slice(&from[..8]);
        to[8] = from[8] & 31;
        (to[9], to[10]) = (from[9] & 7, from[9] >> 3 & 1);
        to[11..15].copy_from_slice(&from[10..14]);
        (to[15], to[16], to[17]) = (from[14] & 1, from[14] >> 1 & 7, from[14] >> 4 & 7);
        to[18..29].copy_from_slice(&from[15..26]);
        Self::new(data)
    }

    /// Sets `device`, an FM Synth, to sound as it does.
    pub fn set(&self, device: &mut Device) {
        if let Some(new) = Device::create(&device.name, device.id) {
            device.params.iter_mut().zip(new.params).for_each(|(p, new)| p.value = new.value);
        }
        let params = &mut device.params;
        let mut set = |index: usize, value: f64| {
            if let Some(p) = params.get_mut(index) {
                p.value = p.normalize(value as f32);
            }
        };
        let all = &self.data[OPS * OP..];
        let number = |k: usize| all[k].min(99) as f64;
        let transposed = all[18].min(48) as f64 - 24.0;
        set(fm::TUNE, transposed);
        set(fm::PHASE, if all[10] != 0 { 1.0 } else { 0.0 });

        let wave = [Wave::Triangle, Wave::Saw, Wave::Ramp, Wave::Square, Wave::Sine, Wave::Random][all[16].min(5) as usize];
        set(fm::LFO_SHAPE, fm::LFO_WAVES.iter().position(|w| *w == wave).unwrap_or(0) as f64);
        set(fm::LFO_RATE, lfo_hz(all[11].min(99)));
        set(fm::LFO_DELAY, lfo_delay(all[12].min(99)) * 1000.0);
        let sensitivity = [0.0, 10.0, 20.0, 33.0, 55.0, 92.0, 153.0, 255.0][(all[17] & 7) as usize] / 256.0;
        set(fm::LFO_PITCH, 1200.0 * number(13) / 99.0 * sensitivity);
        set(fm::LFO_LEVEL, number(14) / 0.99);

        let bends: [f64; 4] = std::array::from_fn(|k| pitch_steps(number(4 + k)));
        let furthest = bends.iter().fold(0f64, |m, b| m.max(b.abs()));
        if furthest > 0.0 {
            set(fm::PITCH_ENV, furthest * 12.0 / 32.0);
            for k in 0..4 {
                let from = bends[(k + 3) % 4];
                set(fm::PITCH_TIMES + k, 1000.0 * (bends[k] - from).abs() / pitch_speed(number(k)));
                set(fm::PITCH_LEVELS + k, bends[k] / furthest * 100.0);
            }
        }

        for o in 0..OPS {
            // The sixth comes first.
            let op = &self.data[(OPS - 1 - o) * OP..][..OP];
            let mut set = |field: usize, value: f64| set(fm::op(o, field), value);
            let number = |k: usize| op[k].min(99);
            set(fm::ON, 1.0);
            let (coarse, fine) = (op[18] & 31, number(19) as f64);
            if op[17] & 1 == 0 {
                // None is a half; `fm::ratio` has a quarter before that.
                set(fm::RATIO, coarse as f64 + 1.0);
                set(fm::FINE, fine);
            } else {
                set(fm::FIXED, 1.0);
                set(fm::FREQ, 10f64.powf((coarse & 3) as f64 + fine / 100.0));
            }
            set(fm::OP_DETUNE, (op[20].min(14) as f64 - 7.0) * 0.9);
            set(fm::LEVEL, points(number(16)));
            set(fm::VELOCITY, (op[15] & 7) as f64 / 0.07);
            set(fm::FOLLOW, [0.0, 25.9, 42.7, 100.0][(op[14] & 3) as usize]);
            // Its curves are down in lines, down bent, up bent and up in lines.
            set(fm::KEY_POINT, number(8) as f64 + 17.0 - transposed);
            for (depth, curve, (to, bent)) in [(9, 11, (fm::KEY_LEFT, fm::LEFT_CURVE)), (10, 12, (fm::KEY_RIGHT, fm::RIGHT_CURVE))] {
                let curve_is = op[curve] & 3;
                let depth = number(depth) as f64 / 0.99;
                set(to, if curve_is < 2 { -depth } else { depth });
                set(bent, if matches!(curve_is, 0 | 3) { fm::LINEAR as f64 } else { 0.0 });
            }
            let sooner = op[13] & 7;
            set(fm::KEY_RATE, sooner as f64 * 12.5);
            let levels: [f64; 4] = std::array::from_fn(|k| points(number(4 + k)));
            for k in 0..4 {
                let speed = speed(number(k), sooner);
                let from = levels[(k + 3) % 4];
                let seconds = match levels[k] {
                    // Let go, it falls from wherever it is: as long as all the way would take.
                    to if k == 3 && to <= from => 100.0 / speed,
                    to if to <= from => (from - to) / speed,
                    to => rise(from, to) / speed,
                };
                set(fm::TIMES + k, seconds * 1000.0);
                set(fm::LEVELS + k, levels[k]);
            }
        }
        // Its feedback halves with each step from the seventh, half as far as a modulator at full.
        let feedback = all[9] & 7;
        fm::set_algorithm(&mut device.params, (all[8] & 31) as usize, Some(if feedback == 0 { 0.0 } else { 36.0 + 8.0 * feedback as f64 }));
    }
}

/// A level of 0 to 99, an operator's or its envelope's, in points: one is one, but for the lowest
/// twenty, which go down faster. Less than none is nothing.
fn points(level: u8) -> f64 {
    const LOW: [u8; 20] = [0, 5, 9, 13, 17, 20, 23, 25, 27, 29, 31, 33, 35, 37, 39, 41, 42, 43, 45, 46];
    let steps = LOW.get(level as usize).copied().unwrap_or(28 + level);
    (steps as f64 - 27.0).max(0.0)
}

/// How many points a second an envelope falls at `rate` (0 to 99), for the key it is at 60, its rate
/// scaling `sooner`: from 0.28 dB a second to 16 000.
fn speed(rate: u8, sooner: u8) -> f64 {
    // An octave up is four steps of the thirteen a middle C is over the lowest key that counts.
    let step = (((rate as u32 * 41) >> 6) + ((sooner as u32 * 13) >> 3)).min(63);
    (4 + step % 4) as f64 * 2f64.powi(2 + (step / 4) as i32) / 2f64.powi(24) * RATE * 8.0
}

/// How long a rise from one level to another takes, in points of a fall as fast: each step is as many
/// times as large as there are whole doublings left to a place two past the top, and the first 50 dB
/// are skipped.
fn rise(from: f64, to: f64) -> f64 {
    let doublings = |points: f64| 15.0 - (100.0 - points) / 8.0;
    let (mut at, to) = (doublings(from).max(1716.0 / 256.0), doublings(to));
    let mut steps = 0.0;
    while at < to {
        let next = (at.floor() + 1.0).min(to);
        steps += (next - at) / (16.0 - at.floor()).max(1.0);
        at = next;
    }
    steps * 8.0
}

/// How fast its LFO turns at `speed`: evenly faster up to 10 Hz, and from there ever more, to 49.
fn lfo_hz(speed: u8) -> f64 {
    let step = ((165 * speed as u32) >> 6).max(1);
    0.06254 * step as f64 * if step < 160 { 1.0 } else { 1.0 + ((step - 160) / 4) as f64 / 11.0 }
}

/// How long its LFO takes to come in, in seconds: a wait, and then a rise.
fn lfo_delay(delay: u8) -> f64 {
    if delay == 0 {
        return 0.0;
    }
    let left = 99 - delay as u32;
    let step = (16 + left % 16) << (1 + left / 16);
    85.25 / step as f64 + 85.25 / (step & !127).max(128) as f64
}

/// Reads `x` off a line through `places`.
fn along(places: &[(f64, f64)], x: f64) -> f64 {
    let k = places.iter().position(|p| p.0 >= x).unwrap_or(places.len() - 1).max(1);
    let ((x0, y0), (x1, y1)) = (places[k - 1], places[k]);
    y0 + (y1 - y0) * (x - x0) / (x1 - x0)
}

/// How far a level of the pitch envelope bends, in 32nds of an octave: one a level around the middle,
/// more toward the ends, which are four octaves off.
fn pitch_steps(level: f64) -> f64 {
    along(&[(0.0, -128.0), (3.0, -95.0), (7.0, -61.0), (10.0, -49.0), (17.0, -33.0), (85.0, 35.0), (90.0, 49.0), (93.0, 65.0), (96.0, 92.0), (99.0, 127.0)], level)
}

/// How many of those a second it goes at `rate`.
fn pitch_speed(rate: f64) -> f64 {
    1.5 * along(&[(0.0, 1.0), (10.0, 7.0), (25.0, 14.0), (40.0, 27.0), (50.0, 41.0), (60.0, 58.0), (70.0, 79.0), (80.0, 115.0), (90.0, 171.0), (95.0, 211.0), (99.0, 255.0)], rate)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::model::poly;
    use crate::model::Uid;

    /// A voice with everything at `fill` but what `edits` set, by where they are among the 155.
    pub(crate) fn voice(fill: u8, edits: &[(usize, u8)]) -> [u8; LENGTH] {
        let mut data = [fill; LENGTH];
        edits.iter().for_each(|(k, v)| data[*k] = *v);
        data[145..].copy_from_slice(b"TEST VOICE");
        data
    }

    fn message(kind: u8, data: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0xF0, 0x43, 0, kind, (data.len() >> 7) as u8, (data.len() & 127) as u8];
        bytes.extend_from_slice(data);
        let sum = data.iter().fold(0u8, |s, b| s.wrapping_add(*b));
        bytes.extend([sum.wrapping_neg() & 127, 0xF7]);
        bytes
    }

    pub(crate) fn single(data: &[u8; LENGTH]) -> Vec<u8> {
        message(0, data)
    }

    /// Packs a voice as a bank has it: the other way round from `unpack`, from the manual's table.
    fn packed(v: &[u8; LENGTH]) -> Vec<u8> {
        let mut out = Vec::new();
        for op in v[..OPS * OP].chunks_exact(OP) {
            out.extend_from_slice(&op[..11]);
            out.extend([op[11] | op[12] << 2, op[13] | op[20] << 3, op[14] | op[15] << 2, op[16], op[17] | op[18] << 1, op[19]]);
        }
        let all = &v[OPS * OP..];
        out.extend_from_slice(&all[..9]);
        out.push(all[9] | all[10] << 3);
        out.extend_from_slice(&all[11..15]);
        out.push(all[15] | all[16] << 1 | all[17] << 4);
        out.extend_from_slice(&all[18..]);
        out
    }

    fn read_into(data: &[u8; LENGTH]) -> impl Fn(usize) -> f64 + use<> {
        let mut device = Device::create("FM Synth", Uid(1)).unwrap();
        read(&single(data)).unwrap()[0].set(&mut device);
        move |i| device.params[i].denormalize(device.params[i].value) as f64
    }

    #[test]
    fn a_banks_voices_are_the_single_ones_packed() {
        // Every number as large as it can be, and each a different one.
        let most: [u8; OP] = [99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 3, 3, 7, 3, 7, 99, 1, 31, 99, 14];
        let rest: [u8; 19] = [99, 99, 99, 99, 99, 99, 99, 99, 31, 7, 1, 99, 99, 99, 99, 1, 5, 7, 48];
        let limit = |k: usize| if k < OPS * OP { most[k % OP] } else { rest[k - OPS * OP] };
        let voices: Vec<[u8; LENGTH]> = (0..BANK).map(|n| voice(0, &(0..145).map(|k| (k, ((k * 7 + n * 13) % (limit(k) as usize + 1)) as u8)).collect::<Vec<_>>())).collect();
        let bank = message(9, &voices.iter().flat_map(packed).collect::<Vec<u8>>());
        assert_eq!(bank.len(), 4104);
        let read_back = read(&bank).unwrap();
        assert_eq!(read_back.len(), BANK);
        for (a, b) in read_back.iter().zip(&voices) {
            assert_eq!(a, &read(&single(b)).unwrap()[0]);
            assert_eq!((&a.data, a.name.as_str()), (b, "TEST VOICE"));
        }
        assert_eq!(single(&voices[0]).len(), 163);
        // Several messages to a file are read one after the other; what isn't one isn't.
        assert_eq!(read(&[single(&voices[0]), bank.clone()].concat()).unwrap().len(), 33);
        assert!(read(b"RIFF").is_err() && read(&bank[..2000]).is_err() && read(&[]).is_err());
    }

    #[test]
    fn a_dx7s_voice_is_set_as_it_was_there() {
        // The sixth operator is the first in the file; its first at 105.
        let op1 = 105;
        let get = read_into(&voice(0, &[
            (op1, 99), (op1 + 1, 50), (op1 + 2, 30), (op1 + 3, 40),
            (op1 + 4, 99), (op1 + 5, 80), (op1 + 6, 0), (op1 + 7, 0),
            (op1 + 8, 39), (op1 + 9, 99), (op1 + 10, 50), (op1 + 11, 0), (op1 + 12, 2),
            (op1 + 13, 4), (op1 + 14, 3), (op1 + 15, 7), (op1 + 16, 99), (op1 + 18, 14), (op1 + 19, 50), (op1 + 20, 10),
            // The second in Hz: 100 and half way to the next ten times.
            (84 + 16, 20), (84 + 17, 1), (84 + 18, 2), (84 + 19, 50), (84 + 20, 7),
            (126, 99), (127, 99), (128, 99), (129, 99), (130, 85), (131, 50), (132, 50), (133, 50),
            (134, 4), (135, 7), (136, 1), (137, 35), (139, 99), (140, 50), (142, 4), (143, 7), (144, 12),
        ]));
        let near = |i: usize, want: f64, by: f64| assert!((get(i) - want).abs() <= by, "{i}: {} for {want}", get(i));
        near(fm::op(0, fm::RATIO), 15.0, 0.0);
        near(fm::op(0, fm::FINE), 50.0, 0.01);
        near(fm::op(0, fm::OP_DETUNE), 2.7, 0.01);
        near(fm::op(0, fm::LEVEL), 100.0, 0.01);
        near(fm::op(1, fm::LEVEL), 21.0, 0.01);
        near(fm::op(1, fm::FIXED), 1.0, 0.0);
        near(fm::op(1, fm::FREQ), 316.2, 0.5);
        near(fm::op(0, fm::VELOCITY), 100.0, 0.01);
        near(fm::op(0, fm::FOLLOW), 100.0, 0.01);
        near(fm::op(0, fm::KEY_POINT), 68.0, 0.0);
        near(fm::op(0, fm::KEY_LEFT), -100.0, 0.01);
        near(fm::op(0, fm::LEFT_CURVE), fm::LINEAR as f64, 0.0);
        near(fm::op(0, fm::KEY_RIGHT), 50.5, 0.1);
        near(fm::op(0, fm::RIGHT_CURVE), 0.0, 0.0);
        near(fm::op(0, fm::KEY_RATE), 50.0, 0.01);
        near(fm::op(0, fm::LEVELS + 1), 81.0, 0.01);
        // Rate 50 is step 32, and six more by the key's scaling: 216.5 dB a second, 19 points at it.
        near(fm::op(0, fm::TIMES + 1), 1000.0 * 19.0 * 6.0206 / 8.0 / 216.5, 3.0);
        near(fm::TUNE, -12.0, 0.0);
        near(fm::PHASE, 1.0, 0.0);
        near(fm::LFO_RATE, 5.6, 0.1);
        near(fm::LFO_SHAPE, 0.0, 0.0);
        near(fm::LFO_PITCH, 1195.0, 6.0);
        near(fm::LFO_LEVEL, 50.5, 0.1);
        near(fm::PITCH_ENV, 13.1, 0.1);
        near(fm::PITCH_LEVELS, 100.0, 0.01);
        near(fm::PITCH_LEVELS + 1, 0.0, 0.01);
        // Its fifth algorithm, its feedback at the most.
        near(fm::amount(5, 5), 92.0, 0.01);
        near(fm::amount(1, 0), 100.0, 0.01);
        near(fm::amount(5, 0), 0.0, 0.0);
        near(fm::OUT_BASE + 1, 0.0, 0.0);
        assert!(get(fm::OUT_BASE) > 90.0 && get(fm::OUT_BASE) == get(fm::OUT_BASE + 4));
    }

    #[test]
    fn rates_and_speeds_are_those_measured() {
        let db = |rate: u8| speed(rate, 0) / 8.0 * 6.0206;
        assert!((db(0) - 0.2819).abs() < 0.001 && (db(99) - 16165.0).abs() < 20.0, "{} {}", db(0), db(99));
        assert!((lfo_hz(0) - 0.0625).abs() < 0.001 && (lfo_hz(99) - 49.3).abs() < 0.2, "{}", lfo_hz(99));
        assert!((lfo_hz(63) - 10.1).abs() < 0.2, "{}", lfo_hz(63));
        assert_eq!((points(99), points(0), points(20)), (100.0, 0.0, 21.0));
        assert_eq!((pitch_steps(50.0), pitch_steps(99.0), pitch_steps(0.0)), (0.0, 127.0, -128.0));
    }

    #[test]
    fn every_voice_there_can_be_is_read_without_going_wrong() {
        for fill in [0, 1, 50, 99, 127] {
            let get = read_into(&voice(fill, &[]));
            assert!((0..fm::OP_BASE + OPS * fm::OP_PARAMS).all(|i| get(i).is_finite()));
        }
        assert_eq!(poly::PHASES[1], "Reset");
    }
}
