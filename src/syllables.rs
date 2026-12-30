//! Where the syllables of a voice are: each at the start of its vowel, which is what is heard on the
//! beat, whatever consonants lead up to it.
//!
//! A hit is told by a sudden rise anywhere in the spectrum; a sung syllable may come in softly, out of an
//! m or an l that is about as loud, while an s or a breath rises as suddenly as a hit and is none. So
//! this goes by the part of the spectrum that makes a vowel, in bands wide enough not to follow the
//! notes sung or their vibrato, and takes only what has a pitch.

use rustfft::{FftPlanner, num_complex::Complex};

use crate::audio_data::AudioBuffer;

/// How often it looks, and how much at a time, in seconds.
const HOP: f64 = 0.005;
const WINDOW: f64 = 0.032;
/// The middles of the bands, in Hz: each fades into the ones beside it.
const BANDS: [f32; 7] = [250.0, 420.0, 650.0, 950.0, 1400.0, 2000.0, 2800.0];
/// How far under the loudest there is nothing, in dB.
const DEPTH: f32 = 45.0;
/// What is compared to tell a rise: this many looks from there on with as many up to a gap before. The
/// first catch a consonant let go of, the others an r or a w that opens slowly.
const SPANS: [(usize, usize); 2] = [(6, 3), (10, 12)];
/// How much of what the bands fall by is taken off what they rise by: a vowel that turns into another
/// falls in some and rises in others, one that starts only rises.
const FALLS: f32 = 0.6;
/// From where on it counts as having a pitch: not much, as there may be reverb or a second voice on it.
const VOICED: f32 = 0.45;
/// How long the consonants before a vowel are at most, and a vowel at least, in seconds.
const LEADS: f64 = 0.3;
const VOWEL: f64 = 0.06;
/// How far under the vowel it is quiet between two syllables, in dB, and how much of the way up from
/// there a consonant is.
const QUIET: f32 = 20.0;
const RISES: f32 = 0.15;
/// How many looks either side of where a rise was told its steepest is looked for.
const NEAR: usize = 5;

/// What is made of a voice once, to pick its syllables from.
pub struct Voice {
    rate: u32,
    /// How much the vowel's bands rise at each look, in dB on average.
    rise: Vec<f32>,
    /// The same from one look to the next but two, which says best where it was.
    steep: Vec<f32>,
    /// How loud those bands are together, in dB under the loudest.
    level: Vec<f32>,
    /// How loud all of it is, in dB under the loudest.
    whole: Vec<f32>,
    /// Whether what sounds has a pitch, from 0 to 1.
    pitched: Vec<f32>,
}

/// How sensitively syllables are picked to start with, and how far apart they are at least, in seconds.
pub const SENSITIVITY: f32 = 0.4;
pub const MIN_GAP: f64 = 0.09;

/// How much of a frequency's power each band gets.
fn shares(hz: f32) -> [f32; BANDS.len()] {
    std::array::from_fn(|k| {
        let (mid, at) = (BANDS[k].ln(), hz.max(1.0).ln());
        let beside = if at < mid { k.checked_sub(1).map_or(mid - 0.6, |b| BANDS[b].ln()) } else { BANDS.get(k + 1).map_or(mid + 0.3, |b| b.ln()) };
        (1.0 - (at - mid) / (beside - mid)).clamp(0.0, 1.0)
    })
}

pub fn listen(buffer: &AudioBuffer) -> Voice {
    let rate = buffer.rate as f64;
    let (hop, n) = ((HOP * rate) as usize, (WINDOW * rate) as usize);
    let looks = buffer.len() / hop.max(1);
    let mut planner = FftPlanner::<f32>::new();
    let size = (n * 2).next_power_of_two();
    let (fft, back) = (planner.plan_fft_forward(size), planner.plan_fft_inverse(size));
    let window: Vec<f32> = (0..n).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * (i as f32 + 0.5) / n as f32).cos()).collect();
    let hz = rate as f32 / size as f32;
    let shares: Vec<[f32; BANDS.len()]> = (0..size / 2).map(|bin| shares(bin as f32 * hz)).collect();
    // The window's own autocorrelation, which the sound's is held against.
    let mut own: Vec<Complex<f32>> = (0..size).map(|i| Complex::new(window.get(i).copied().unwrap_or(0.0), 0.0)).collect();
    fft.process(&mut own);
    own.iter_mut().for_each(|c| *c = Complex::new(c.norm_sqr(), 0.0));
    back.process(&mut own);
    let lags = (rate / 1000.0) as usize..((rate / 75.0) as usize).min(n * 3 / 4);

    let mut bands: Vec<[f32; BANDS.len()]> = Vec::with_capacity(looks);
    let mut pitched = Vec::with_capacity(looks);
    let mut whole = Vec::with_capacity(looks);
    let mut frame = vec![Complex::new(0f32, 0f32); size];
    for look in 0..looks {
        let from = (look * hop) as isize - n as isize / 2;
        for (i, c) in frame.iter_mut().enumerate() {
            let at = usize::try_from(from + i as isize).ok().filter(|at| i < n && *at < buffer.len());
            *c = Complex::new(at.map_or(0.0, |at| buffer.sample(at) * window[i]), 0.0);
        }
        fft.process(&mut frame);
        let mut power = [0f32; BANDS.len()];
        for (bin, shares) in shares.iter().enumerate() {
            let p = frame[bin].norm_sqr();
            power.iter_mut().zip(shares).for_each(|(sum, share)| *sum += p * share);
        }
        bands.push(power);
        whole.push(frame[(100.0 / hz) as usize..size / 2].iter().map(|c| c.norm_sqr()).sum::<f32>());
        // How much it is the same again a period later, from what is under 2 kHz.
        for (bin, c) in frame.iter_mut().enumerate() {
            let low = (bin.min(size - bin) as f32 * hz) < 2000.0;
            *c = Complex::new(if low { c.norm_sqr() } else { 0.0 }, 0.0);
        }
        back.process(&mut frame);
        let whole = frame[0].re.max(1e-12) / own[0].re;
        // The best lag past the first dip, so that a low rumble isn't its own period.
        let like = |lag: usize| frame[lag].re / own[lag].re.max(1e-9) / whole;
        let dip = (1..lags.end).find(|lag| like(*lag) < 0.3).unwrap_or(lags.end);
        pitched.push((dip.max(lags.start)..lags.end).map(like).fold(0f32, f32::max).clamp(0.0, 1.0));
    }

    let loudest = bands.iter().flatten().copied().fold(0f32, f32::max).max(1e-12);
    let floor = 10f32.powf(-DEPTH / 10.0);
    let db = |p: f32| 10.0 * (p / loudest + floor).log10();
    let most = whole.iter().copied().fold(1e-12f32, f32::max);
    whole.iter_mut().for_each(|p| *p = 10.0 * (*p / most + floor).log10());
    let level = bands.iter().map(|b| db(b.iter().sum())).collect();
    let bands: Vec<[f32; BANDS.len()]> = bands.iter().map(|b| b.map(db)).collect();
    // How far the bands went up, from what they were a moment ago to what they are for a moment from now.
    let mean = |a: usize, b: usize, k: usize| bands[a..b].iter().map(|x| x[k]).sum::<f32>() / (b - a) as f32;
    let over = |t: usize, (span, gap): (usize, usize)| {
        let before = t.saturating_sub(gap / 2 + span)..(t + 1).saturating_sub(gap / 2 + 1);
        let from = t + gap - gap / 2;
        if before.is_empty() || from + span > looks {
            return 0.0;
        }
        let ways = (0..BANDS.len()).map(|k| mean(from, from + span, k) - mean(before.start, before.end, k));
        ways.map(|way| if way > 0.0 { way } else { way * FALLS }).sum::<f32>().max(0.0) / BANDS.len() as f32
    };
    let rise = (0..looks).map(|t| SPANS.iter().map(|s| over(t, *s)).fold(0f32, f32::max)).collect();
    let steep = (0..looks).map(|t| over(t, (2, 2))).collect();
    Voice { rate: buffer.rate, rise, steep, level, whole, pitched }
}

impl Voice {
    /// The syllables as they are picked where nothing else is asked for.
    pub fn plain(&self) -> Vec<f64> {
        self.syllables(SENSITIVITY, MIN_GAP)
    }

    /// Where each syllable's vowel starts, in seconds, at least `min_gap` apart, those as faint against
    /// what they come out of as `sensitivity` (0 to 1) has them.
    pub fn syllables(&self, sensitivity: f32, min_gap: f64) -> Vec<f64> {
        let least = 9.0 * 0.083f32.powf(sensitivity.clamp(0.0, 1.0));
        let gap = ((min_gap / HOP).round() as usize).max(1);
        let n = self.rise.len();
        let mut found: Vec<usize> = Vec::new();
        let mut peaks: Vec<usize> = (1..n.saturating_sub(1)).filter(|t| self.rise[*t] >= least && self.rise[*t] >= self.rise[t - 1] && self.rise[*t] > self.rise[t + 1] && self.sung(*t)).collect();
        // The clearest first, so that of those too near each other it stays.
        peaks.sort_by(|a, b| self.rise[*b].total_cmp(&self.rise[*a]));
        for t in peaks {
            if found.iter().all(|f| f.abs_diff(t) >= gap) {
                found.push(t);
            }
        }
        found.sort();
        let hop = (HOP * self.rate as f64) as usize;
        let steepest = |t: usize| (t.saturating_sub(NEAR)..(t + NEAR + 1).min(n)).max_by(|a, b| self.steep[*a].total_cmp(&self.steep[*b])).unwrap_or(t);
        found.into_iter().map(|t| (steepest(t) * hop) as f64 / self.rate as f64).collect()
    }

    /// Where to cut before each of `syllables`, so that it has the consonants that lead up to its vowel:
    /// after the last quiet before it, as a t has, or else where the vowel before ends.
    pub fn cuts(&self, sensitivity: f32, min_gap: f64) -> Vec<f64> {
        let looks = |seconds: f64| (seconds / HOP).round() as usize;
        let mut before = 0;
        let cut = |vowel: f64| {
            let t = looks(vowel).min(self.level.len() - 1);
            // Not in the vowel before, but where that is long gone.
            let from = before.max(t.saturating_sub(looks(LEADS)));
            before = t + looks(VOWEL);
            if from + 1 >= t {
                return vowel;
            }
            let loud = self.whole[t..(t + looks(VOWEL)).min(self.whole.len())].iter().copied().fold(f32::MIN, f32::max);
            let least = self.whole[from..t].iter().copied().fold(f32::MAX, f32::min);
            let quiet = if loud - least > QUIET { least + (loud - least) * RISES } else { f32::MIN };
            let at = match (from..t).rev().find(|k| self.whole[*k] < quiet) {
                Some(quiet) => quiet + 1,
                None => {
                    let mean = |r: std::ops::Range<usize>| self.level[r.clone()].iter().sum::<f32>() / r.len() as f32;
                    // Two looks before where it falls the most it begins to.
                    let fall = |k: usize| mean(k.saturating_sub(4)..k.max(1)) - mean(k..(k + 4).min(self.level.len()));
                    (from..t).max_by(|a, b| fall(*a).total_cmp(&fall(*b))).map_or(t, |k| k.saturating_sub(2).max(from))
                }
            };
            at as f64 * HOP
        };
        self.syllables(sensitivity, min_gap).into_iter().map(cut).collect()
    }

    /// Whether what follows is a vowel: it has a pitch, and is about as loud as what is around it.
    fn sung(&self, t: usize) -> bool {
        let n = self.level.len();
        let after = t + 2..(t + 10).min(n);
        if after.is_empty() {
            return false;
        }
        let loud = self.level[after.clone()].iter().copied().fold(f32::MIN, f32::max);
        let around = self.level[t.saturating_sub(200)..(t + 200).min(n)].iter().copied().fold(f32::MIN, f32::max);
        let voiced = self.pitched[after.clone()].iter().filter(|p| **p > VOICED).count();
        loud > around - 20.0 && voiced * 2 > after.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48000;

    #[derive(Clone, Copy)]
    enum Sound {
        /// A vowel by its first two formants, in Hz.
        Vowel(f32, f32),
        /// An m: the voice through the nose.
        Hum,
        /// An s or a breath: noise from this many Hz up.
        Hiss(f32),
        Rest,
    }
    use Sound::*;

    const A: Sound = Vowel(750.0, 1250.0);
    const I: Sound = Vowel(300.0, 2300.0);
    const O: Sound = Vowel(450.0, 850.0);

    /// A voice that makes `sounds`, each for so many seconds at a pitch, going over from one to the next
    /// in 20 ms, with some vibrato.
    fn voice(sounds: &[(Sound, f64, f32)]) -> AudioBuffer {
        let gain = |sound: Sound, hz: f32| {
            let near = |f: f32, wide: f32| 1.0 / (1.0 + ((hz - f) / wide).powi(2));
            match sound {
                Vowel(a, b) => near(a, 90.0) + 0.5 * near(b, 120.0) + 0.15 * near(2900.0, 200.0) + 0.002,
                Hum => 0.5 * near(250.0, 80.0) + 0.02 * near(1100.0, 200.0),
                _ => 0.0,
            }
        };
        let (mut out, mut phase, mut seed, mut last, mut at) = (Vec::new(), 0f32, 7u32, 0f32, 0f32);
        let mut before = Rest;
        for (sound, seconds, pitch) in sounds {
            for i in 0..(seconds * RATE as f64) as usize {
                at += 1.0 / RATE as f32;
                let over = (i as f32 / (0.02 * RATE as f32)).min(1.0);
                let hz = pitch * (1.0 + 0.02 * (at * 5.5 * std::f32::consts::TAU).sin());
                phase = (phase + hz / RATE as f32).fract();
                let loud = |s: Sound, share: f32| if share > 0.0 { (1..(4000.0 / hz) as usize).map(|h| gain(s, h as f32 * hz) / (h as f32).sqrt() * (phase * h as f32 * std::f32::consts::TAU).sin()).sum::<f32>() * share } else { 0.0 };
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = seed as f32 / u32::MAX as f32 - 0.5;
                let high = noise - last;
                last = noise;
                let hiss = |s: Sound, share: f32| match s {
                    Hiss(from) => share * if from > 2000.0 { high * 0.2 } else { noise * 0.08 },
                    _ => 0.0,
                };
                out.push(0.3 * (loud(*sound, over) + loud(before, 1.0 - over) + hiss(*sound, over) + hiss(before, 1.0 - over)));
            }
            before = *sound;
        }
        AudioBuffer::new(RATE, out.clone(), out)
    }

    fn near(found: &[f64], want: &[f64]) {
        assert!(found.len() == want.len() && found.iter().zip(want).all(|(f, w)| (f - w).abs() < 0.02), "{found:.3?} for {want:.3?}");
    }

    #[test]
    fn a_syllable_is_where_its_vowel_starts_whatever_leads_up_to_it() {
        for pitch in [110.0, 220.0, 440.0] {
            let sung = voice(&[
                (Rest, 0.2, pitch),
                // sa
                (Hiss(5000.0), 0.15, pitch),
                (A, 0.3, pitch),
                // ma mi, as loud all through
                (Hum, 0.1, pitch),
                (A, 0.3, pitch),
                (Hum, 0.1, pitch * 1.12),
                (I, 0.3, pitch * 1.12),
                // to, after the tongue shuts it
                (Rest, 0.08, pitch),
                (O, 0.4, pitch),
                (Rest, 0.2, pitch),
            ]);
            near(&listen(&sung).syllables(SENSITIVITY, 0.1), &[0.35, 0.75, 1.15, 1.53]);
        }
    }

    #[test]
    fn a_cut_leaves_a_syllable_the_consonants_before_its_vowel() {
        let sung = voice(&[
            (Rest, 0.2, 220.0),
            (Hiss(5000.0), 0.15, 220.0),
            (A, 0.3, 220.0),
            // No rest before this s, nor before the m.
            (Hiss(5000.0), 0.15, 220.0),
            (I, 0.3, 220.0),
            (Hum, 0.1, 220.0),
            (A, 0.3, 220.0),
            (Rest, 0.3, 220.0),
            (O, 0.3, 220.0),
        ]);
        let heard = listen(&sung);
        near(&heard.syllables(SENSITIVITY, 0.1), &[0.35, 0.8, 1.2, 1.8]);
        near(&heard.cuts(SENSITIVITY, 0.1), &[0.2, 0.65, 1.1, 1.8]);
    }

    #[test]
    fn a_vowel_held_over_several_notes_is_one_and_a_breath_is_none() {
        let sung = voice(&[(Rest, 0.2, 220.0), (Hiss(500.0), 0.3, 220.0), (Rest, 0.1, 220.0), (A, 0.4, 220.0), (A, 0.4, 247.0), (A, 0.4, 330.0), (Rest, 0.2, 220.0)]);
        near(&listen(&sung).syllables(SENSITIVITY, 0.1), &[0.6]);
        // Nor is there any in silence, or in next to nothing.
        assert!(listen(&voice(&[(Rest, 0.5, 220.0)])).syllables(1.0, 0.1).is_empty());
        assert!(listen(&AudioBuffer::new(RATE, vec![0.1; 10], vec![0.1; 10])).syllables(1.0, 0.1).is_empty());
    }

    #[test]
    fn syllables_keep_their_distance_and_the_clearest_of_those_too_near_stays() {
        let sung = voice(&[(Rest, 0.3, 220.0), (A, 0.2, 220.0), (Hum, 0.08, 220.0), (A, 0.4, 220.0)]);
        near(&listen(&sung).syllables(SENSITIVITY, 0.05), &[0.3, 0.58]);
        near(&listen(&sung).syllables(SENSITIVITY, 0.4), &[0.3]);
    }
}
