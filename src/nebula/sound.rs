//! What a sound is like, in a few numbers: how long it is and how it comes and goes, where in the
//! spectrum it lies, now and as it starts, how noisy it is, what it is tuned to and how often it is
//! struck. Two sounds with about the same numbers sound about the same.

use rustfft::num_complex::Complex;
use serde::{Deserialize, Serialize};

use super::Kind;
use crate::audio::stft::Transform;
use crate::audio_data::AudioBuffer;

/// How much of a file is listened to, in seconds: what goes on for longer is a song or a long loop,
/// and like others that start as it does.
pub const HEARD: f64 = 12.0;

/// The bands a spectrum is told in, evenly spread by pitch from `LOWEST` to `HIGHEST` Hz.
pub const BANDS: usize = 24;
const LOWEST: f32 = 40.0;
const HIGHEST: f32 = 16000.0;

/// Seconds from one look at the spectrum to the next, and how long what is looked at is.
const STEP: f64 = 0.01;
const FRAME: f64 = 0.043;
/// The levels under its loudest moment where a sound starts and where it has died away, in dB.
const STARTS: f32 = -50.0;
const GONE: f32 = -40.0;
/// How much of its start makes how it is struck, in seconds.
const STRIKE: f64 = 0.04;
/// How far under a band's loudest moment, or the whole sound, still counts, in dB.
const FLOOR: f32 = -60.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sound {
    /// Seconds until it has died away.
    pub length: f32,
    /// Seconds until it is loudest.
    pub attack: f32,
    /// For how many seconds it is within 20 dB of that.
    pub ring: f32,
    /// How loud it is while it rings, in dB under full scale.
    pub level: f32,
    /// Its spectrum by `BANDS`, each in dB against the sum of all: over the whole of it, and as it starts.
    pub body: [f32; BANDS],
    pub strike: [f32; BANDS],
    /// The middle of its spectrum, in Hz.
    pub center: f32,
    /// How noisy it is, from 0 for tones to 1 for noise.
    pub noise: f32,
    /// How surely it has a pitch, from 0 to 1, and which, in Hz.
    pub tone: f32,
    pub pitch: f32,
    /// How often something is struck in it.
    pub hits: u32,
}

fn db(power: f32) -> f32 {
    10.0 * power.max(1e-12).log10()
}

/// The bands of a power spectrum with bins `width` Hz apart.
fn banded(power: &[f32], width: f32) -> [f32; BANDS] {
    let mut bands = [0.0; BANDS];
    let across = (HIGHEST / LOWEST).log2();
    for (k, p) in power.iter().enumerate().skip(1) {
        let at = (k as f32 * width / LOWEST).log2() / across * BANDS as f32;
        // What is under the lowest band is in it: a kick may well be.
        if at < BANDS as f32 {
            bands[at.max(0.0) as usize] += p;
        }
    }
    bands
}

fn levels(bands: &[f32; BANDS]) -> [f32; BANDS] {
    let whole = bands.iter().sum::<f32>().max(1e-12);
    bands.map(|b| db(b / whole).max(FLOOR))
}

impl Sound {
    /// Listens to a sound; None where there is nothing to hear.
    pub fn of(buffer: &AudioBuffer) -> Option<Sound> {
        let rate = buffer.rate as f64;
        let heard = buffer.len().min((HEARD * rate) as usize);
        let mono: Vec<f32> = buffer.left[..heard].iter().zip(&buffer.right[..heard]).map(|(l, r)| (l + r) * 0.5).map(|v| if v.is_finite() { v } else { 0.0 }).collect();
        // Its level by the millisecond: when it starts, is loudest and has died away.
        let ms = (rate / 1000.0).round().max(1.0) as usize;
        let level: Vec<f32> = mono.chunks(ms).map(|c| c.iter().map(|v| v * v).sum::<f32>() / c.len() as f32).collect();
        // Over 5 ms each, so that a low tone doesn't come and go with its own swings.
        let level: Vec<f32> = (0..level.len()).map(|i| level[i.saturating_sub(2)..(i + 3).min(level.len())].iter().sum::<f32>() / 5.0).collect();
        let (peak, loudest) = level.iter().copied().enumerate().max_by(|a, b| a.1.total_cmp(&b.1))?;
        if loudest < 1e-9 {
            return None;
        }
        let over = |v: &f32, under: f32| db(*v / loudest) > under;
        let start = level.iter().position(|v| over(v, STARTS))?;
        let end = level.iter().rposition(|v| over(v, GONE))? + 1;
        let loud: Vec<f32> = level.iter().copied().filter(|v| over(v, -20.0)).collect();

        let size = ((FRAME * rate) as usize).next_power_of_two().max(256);
        let size = if size as f64 > FRAME * rate * 1.5 { size / 2 } else { size };
        let width = (rate / size as f64) as f32;
        let hop = ((STEP * rate) as usize).max(1);
        let mut transform = Transform::new(size);
        // A frame's own correlation at each lag, by which a sound's is seen through its window.
        let correlate = |transform: &mut Transform, frame: &mut Vec<Complex<f32>>| {
            transform.forward(frame);
            frame.iter_mut().for_each(|c| *c = Complex::new(c.norm_sqr(), 0.0));
            let power: Vec<f32> = frame[..size / 2].iter().map(|c| c.re).collect();
            transform.inverse(frame);
            power
        };
        let mut through: Vec<Complex<f32>> = transform.window.iter().map(|w| Complex::new(*w, 0.0)).collect();
        correlate(&mut transform, &mut through);
        let (shortest, longest) = ((rate / 2000.0) as usize, ((rate / 45.0) as usize).min(size * 2 / 3));

        let (mut body, mut strike) = ([0.0f32; BANDS], [0.0f32; BANDS]);
        let (mut noise, mut tone, mut middle, mut weight) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        let mut pitches: Vec<(f32, f32)> = Vec::new();
        let mut before: Option<[f32; BANDS]> = None;
        let mut rises = Vec::new();
        let (from, to) = (start * ms, (end * ms).min(mono.len()));
        let mut at = from;
        let mut frame = Vec::with_capacity(size);
        while at < to {
            // Each frame has what it starts with in its middle, for what is struck to be in one.
            frame.clear();
            frame.extend((0..size).map(|i| Complex::new((at + i).checked_sub(size / 2).and_then(|j| mono.get(j)).copied().unwrap_or(0.0) * transform.window[i], 0.0)));
            let power = correlate(&mut transform, &mut frame);
            let whole: f32 = power[1..].iter().sum();
            let bands = banded(&power, width);
            let early = (at - from) as f64 / rate;
            if early < STRIKE {
                strike.iter_mut().zip(bands).for_each(|(s, b)| *s += b);
            }
            body.iter_mut().zip(bands).for_each(|(s, b)| *s += b);
            // How much its bands rise at once, on average, in dB.
            let now = bands.map(|b| db(b).max(db(loudest * size as f32 * size as f32 * 0.1) + FLOOR));
            rises.push(before.map_or(0.0, |was| now.iter().zip(was).map(|(n, w)| (n - w).max(0.0)).sum::<f32>() / BANDS as f32));
            before = Some(now);
            if whole > 1e-9 {
                // By the root of its power, so the tail has a say.
                let w = whole.sqrt();
                let (first, last) = ((60.0 / width).max(1.0) as usize, ((HIGHEST / width) as usize).min(power.len()));
                let bins = &power[first..last];
                let flat = bins.iter().map(|p| (p + whole * 1e-9).ln()).sum::<f32>() / bins.len() as f32;
                let mean = bins.iter().sum::<f32>() / bins.len() as f32 + whole * 1e-9;
                noise += w * (flat.exp() / mean);
                middle += w * power.iter().enumerate().skip(1).map(|(k, p)| p * (k as f32 * width).max(LOWEST).log2()).sum::<f32>() / whole;
                let alike = |lag: usize| frame[lag].re / frame[0].re * through[0].re / through[lag].re.max(through[0].re * 1e-3);
                // Past where the sound stops being like itself for being the same moment.
                if let Some(apart) = (1..longest).find(|l| alike(*l) < 0.3)
                    && let Some((lag, sure)) = (apart.max(shortest)..longest).map(|l| (l, alike(l))).reduce(|a, b| if b.1 > a.1 + 0.02 { b } else { a })
                {
                    tone += w * sure.clamp(0.0, 1.0);
                    pitches.push(((rate / lag as f64) as f32, w * sure.max(0.0).powi(4)));
                }
                weight += w;
            }
            at += hop;
        }
        if weight <= 0.0 {
            return None;
        }
        // Its pitch is the one with half of what is sure on either side.
        pitches.sort_by(|a, b| a.0.total_cmp(&b.0));
        let half = pitches.iter().map(|p| p.1).sum::<f32>() / 2.0;
        let mut sum = 0.0;
        let pitch = pitches.iter().find(|p| {
            sum += p.1;
            sum >= half
        });
        // Its first moment is struck whatever rises there.
        let apart = (0.06 / STEP) as usize;
        let mut last = 0;
        let mut hits = 1;
        for i in apart..rises.len() {
            let most = rises[i.saturating_sub(3)..(i + 4).min(rises.len())].iter().copied().fold(0.0, f32::max);
            if rises[i] > 5.0 && rises[i] >= most && i - last >= apart {
                hits += 1;
                last = i;
            }
        }
        Some(Sound {
            length: (end - start) as f32 / 1000.0,
            attack: peak.saturating_sub(start) as f32 / 1000.0,
            ring: loud.len() as f32 / 1000.0,
            level: db(loud.iter().sum::<f32>() / loud.len().max(1) as f32),
            body: levels(&body),
            strike: levels(&strike),
            center: (middle / weight).exp2(),
            noise: noise / weight,
            tone: tone / weight,
            pitch: pitch.map_or(0.0, |p| p.0),
            hits,
        })
    }
}

/// A kind's sounds in one respect: what is usual, and how far from there is still like it.
type Usual = (f32, f32);

/// What the sounds of each kind are like. The length, how long it rings, the middle of the spectrum and the
/// hits are as far apart as they are times one another, so how far is in doublings.
struct Likes {
    kind: Kind,
    length: Usual,
    ring: Usual,
    center: Usual,
    tone: Usual,
    /// Of the root of the noise, which tells a little of it from none.
    noise: Usual,
    hits: Usual,
    /// Where the kind lies in the nebula.
    at: [f32; 2],
}

const LIKES: [Likes; 8] = [
    Likes { kind: Kind::Kick, length: (0.35, 1.2), ring: (0.22, 1.1), center: (80.0, 0.7), tone: (0.62, 0.17), noise: (0.02, 0.06), hits: (1.0, 0.5), at: [0.10, 0.22] },
    Likes { kind: Kind::Snare, length: (0.22, 1.1), ring: (0.09, 1.1), center: (850.0, 1.0), tone: (0.4, 0.17), noise: (0.26, 0.13), hits: (1.0, 0.5), at: [0.60, 0.25] },
    Likes { kind: Kind::Hat, length: (0.25, 1.7), ring: (0.1, 1.5), center: (7000.0, 0.7), tone: (0.26, 0.12), noise: (0.38, 0.14), hits: (1.0, 0.7), at: [0.88, 0.22] },
    Likes { kind: Kind::Percussion, length: (0.28, 1.1), ring: (0.14, 1.1), center: (330.0, 1.4), tone: (0.8, 0.15), noise: (0.03, 0.07), hits: (1.0, 0.5), at: [0.36, 0.14] },
    Likes { kind: Kind::Bass, length: (1.6, 1.0), ring: (1.3, 1.2), center: (90.0, 0.6), tone: (0.8, 0.15), noise: (0.01, 0.04), hits: (1.0, 1.0), at: [0.10, 0.62] },
    Likes { kind: Kind::Note, length: (2.4, 1.2), ring: (1.5, 1.3), center: (620.0, 1.1), tone: (0.74, 0.16), noise: (0.11, 0.09), hits: (1.0, 1.0), at: [0.42, 0.55] },
    Likes { kind: Kind::Texture, length: (3.0, 1.3), ring: (2.0, 1.4), center: (1500.0, 2.0), tone: (0.38, 0.18), noise: (0.3, 0.18), hits: (1.0, 1.2), at: [0.86, 0.66] },
    Likes { kind: Kind::Loop, length: (3.8, 1.0), ring: (1.8, 1.3), center: (260.0, 2.2), tone: (0.56, 0.22), noise: (0.13, 0.13), hits: (14.0, 1.1), at: [0.45, 0.90] },
];

/// How much of where a sound lies is where its kind does; the rest is how bright and how long it is.
const BY_KIND: f32 = 0.2;

impl Sound {
    /// How well it fits each of `LIKES`, as the logarithm of a likelihood.
    fn fits(&self) -> [f32; LIKES.len()] {
        let doublings = |is: f32, usual: Usual| ((is / usual.0).log2() / usual.1, usual.1);
        let plain = |is: f32, usual: Usual| ((is - usual.0) / usual.1, usual.1);
        LIKES.each_ref().map(|l| {
            [
                doublings(self.length.max(0.02), l.length),
                doublings(self.ring.max(0.01), l.ring),
                doublings(self.center, l.center),
                plain(self.tone, l.tone),
                plain(self.noise.sqrt(), l.noise),
                doublings(self.hits as f32, l.hits),
            ]
            // One respect it is quite unlike a kind in doesn't rule that out by itself.
            .map(|(off, wide)| -0.5 * (off * off).min(16.0) - wide.ln())
            .iter()
            .sum()
        })
    }

    pub fn kind(&self) -> Kind {
        let fits = self.fits();
        let best = (0..fits.len()).max_by(|a, b| fits[*a].total_cmp(&fits[*b])).unwrap_or(0);
        LIKES[best].kind
    }

    /// Where it lies before those like it are drawn together: dark to bright from left to right, short
    /// to long from below, both from 0 to 1, and near its kind.
    pub fn place(&self) -> [f32; 2] {
        let across = ((self.center / LOWEST).log2() - 0.3) / 7.7;
        // Many loops are as long as one another: above, the more is struck in one the higher it is.
        let hits = (self.hits as f32).log2();
        let beats = hits.min(2.0) * 0.35 + (hits - 2.0).clamp(0.0, 3.0) * 1.2;
        let up = (self.length.max(0.02).log2() * 0.6 + self.ring.max(0.01).log2() * 0.25 + beats + 4.2) / 9.8;
        let own = [across, up].map(|v| v.clamp(-0.1, 1.15));
        let fits = self.fits();
        let best = fits.iter().copied().fold(f32::MIN, f32::max);
        // Softly, so that what is between two kinds lies between them.
        let shares = fits.map(|f| ((f - best) / 3.0).exp());
        let whole: f32 = shares.iter().sum();
        [0, 1].map(|i| own[i] * (1.0 - BY_KIND) + BY_KIND * LIKES.iter().zip(shares).map(|(l, s)| l.at[i] * s).sum::<f32>() / whole)
    }

    /// How loud it is, from 0 to 1, so that most are low and a few high.
    pub fn loudness(&self) -> f32 {
        ((self.level + 30.0) / 24.0).clamp(0.0, 1.0).powf(2.5)
    }

    /// The numbers two sounds are compared by: the closer, the more alike they are.
    pub fn likeness(&self) -> Vec<f32> {
        // How a spectrum is shaped, from its tilt to finer and finer, rather than band by band: a peak
        // a band further up is close by.
        let shape = |bands: &[f32; BANDS], count: usize, scale: f32| {
            let wave = |i: usize, b: usize| (std::f32::consts::PI * (b as f32 + 0.5) * i as f32 / BANDS as f32).cos();
            (1..=count).map(|i| bands.iter().enumerate().map(|(b, v)| v * wave(i, b)).sum::<f32>() * (2.0 / BANDS as f32).sqrt() * scale).collect::<Vec<f32>>()
        };
        let mut out = vec![
            self.tone * 1.6,
            self.length.max(0.02).log2() * 0.45,
            self.noise.sqrt() * 2.5,
            (self.hits as f32).log2().min(3.0) * 0.45,
            (self.center / LOWEST).log2() * 0.35,
            self.ring.max(0.01).log2() * 0.35,
            self.attack.max(0.002).log2() * 0.18,
            (self.pitch.max(40.0) / 40.0).log2() * 0.25 * self.tone,
        ];
        out.splice(1..1, shape(&self.body, 10, 1.0 / 45.0));
        out.extend(shape(&self.strike, 8, 1.0 / 70.0));
        out
    }
}
