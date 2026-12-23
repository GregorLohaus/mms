//! `cargo xtask irgen` makes the impulse responses of the Reverb's built-in convolution presets
//! (IR · Wooden Room, Concert Hall, Stone Church, Steel Plate) again, as 32 kHz 16-bit FLAC in
//! target/irgen, and prints how each decays. It needs ffmpeg.
//!
//! The rooms: early reflections by image sources in a shoebox room (per-band wall reflection), a late
//! tail of independent noise per side split into octave bands, each decaying over its own T60, faded
//! in where the reflections thin out and matched to their level and colour there.
//!
//! The plate: every note a steel plate of its size rings on up to 15 kHz, some 20,000, each as loud
//! as it is where the plate is driven and where it is picked up. Bending waves run faster the higher
//! they are, so the highs of a click come first and the lows some hundredths of a second later: the
//! sound of a plate, which noise dying away hasn't. The notes of one are few enough for some to stand
//! out, so it is three of them at once.
//!
//! To put new ones into a preset, load each into a Reverb (`mms --send reverb-impulse <device>
//! <file>`), save the preset (`preset <device> save <name>`), keep in its preset.xml only Mode, Mix,
//! Pre-delay, Low Cut, High Cut, Width, Length and the sample, with a description, and put the .mmsd
//! under presets/devices/audio/reverb/.

use std::f64::consts::PI;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::run::{Result, fresh_dir, remove, run, write};

/// What the spaces are rendered at, and what the presets carry.
const RENDERED: u32 = 48000;
const KEPT: u32 = 32000;

const C: f64 = 343.0;
/// Crossover points between the octave bands (9 bands centred 63 .. 16k).
const SPLITS: [f64; 8] = [88.0, 177.0, 354.0, 707.0, 1414.0, 2828.0, 5657.0, 11314.0];

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    fn gauss(&mut self) -> f64 {
        let (u, v) = (self.next().max(1e-12), self.next());
        (-2.0 * u.ln()).sqrt() * (2.0 * PI * v).cos()
    }
}

/// Butterworth 2nd-order lowpass, run twice (LR4), over a buffer.
fn lowpass(x: &[f64], fc: f64, rate: f64) -> Vec<f64> {
    let w = 2.0 * PI * fc / rate;
    let (s, c) = (w.sin(), w.cos());
    let alpha = s / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
    let a0 = 1.0 + alpha;
    let (b0, b1, b2) = ((1.0 - c) / 2.0 / a0, (1.0 - c) / a0, (1.0 - c) / 2.0 / a0);
    let (a1, a2) = (-2.0 * c / a0, (1.0 - alpha) / a0);
    let mut y = x.to_vec();
    for _ in 0..2 {
        let (mut x1, mut x2, mut y1, mut y2) = (0.0, 0.0, 0.0, 0.0);
        for v in y.iter_mut() {
            let x0 = *v;
            let out = b0 * x0 + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
            x2 = x1;
            x1 = x0;
            y2 = y1;
            y1 = out;
            *v = out;
        }
    }
    y
}

/// Splits into bands that sum back to exactly `x`.
fn split(x: &[f64], rate: f64) -> Vec<Vec<f64>> {
    let mut rest = x.to_vec();
    let mut bands = Vec::new();
    for &f in SPLITS.iter() {
        let low = lowpass(&rest, f, rate);
        for (r, l) in rest.iter_mut().zip(&low) {
            *r -= l;
        }
        bands.push(low);
    }
    bands.push(rest);
    bands
}

/// A room's dimensions, and where in it the source and the two microphones are, in metres.
struct Room {
    dims: [f64; 3],
    src: [f64; 3],
    mics: [[f64; 3]; 2],
}

struct Space {
    name: &'static str,
    room: Room,
    /// Wall reflection (amplitude) per band.
    beta: [f64; 9],
    t60: [f64; 9],
    /// When the tail has taken over from the reflections, in seconds.
    mix: f64,
    /// Length, in seconds.
    length: f64,
    /// What the floor gives back of a bounce (seats, pews), beside the walls' beta.
    floor: f64,
    /// How loud the reflections are against the tail they lead into.
    early: f64,
    seed: u64,
}

/// Plates of steel hung by their corners in a frame, as an EMT 140's is.
struct Plates {
    name: &'static str,
    /// The sides of each, in metres.
    dims: [f64; 2],
    /// Where each is driven, and where it is picked up for the left and for the right.
    places: [[[f64; 2]; 3]; 3],
    /// How stiff it is for what it weighs, in m²/s: a wave of frequency f runs along it at
    /// 2·√(2πf · this).
    stiffness: f64,
    t60: [f64; 9],
    /// How loud each band is.
    tilt: [f64; 9],
    /// Length, in seconds.
    length: f64,
    /// How far each note is off what a plate even all over would have, as a share of it: even, they
    /// would come together again and again, as echoes.
    uneven: f64,
    seed: u64,
}

/// `bands`, a value for each octave band's centre, at `hz` between them.
fn between(bands: &[f64; 9], hz: f64) -> f64 {
    let at = (hz / 62.5).log2().clamp(0.0, 8.0);
    let i = (at as usize).min(7);
    bands[i] + (bands[i + 1] - bands[i]) * (at - i as f64)
}

/// The end of a response fading to nothing over its last 15%.
fn fade_out(t: f64, length: f64) -> f64 {
    let left = 1.0 - ((t - length * 0.85) / (length * 0.15)).clamp(0.0, 1.0);
    0.5 - 0.5 * (PI * left).cos()
}

fn ring(plates: &Plates, rate: f64) -> [Vec<f32>; 2] {
    /// Where the notes end, and from where they fade towards it.
    const TOP: f64 = 15500.0;
    const FADE: f64 = 12500.0;
    let n = (plates.length * rate) as usize;
    let mut rng = Rng(plates.seed);
    let mut out: [Vec<f64>; 2] = [vec![0.0; n], vec![0.0; n]];
    let [width, height] = plates.dims;
    // How many half waves of each note lie across and along a plate, and its frequency.
    let hz = |m: usize, k: usize| plates.stiffness * PI / 2.0 * ((m as f64 / width).powi(2) + (k as f64 / height).powi(2));
    let notes: Vec<_> = (1..).take_while(|m| hz(*m, 1) < TOP).flat_map(|m| (1..).map(move |k| (m, k)).take_while(|(m, k)| hz(*m, *k) < TOP)).collect();
    for places in plates.places {
        for (m, k) in &notes {
            let hz = hz(*m, *k);
            let top = ((TOP - hz) / (TOP - FADE)).min(1.0);
            let level = between(&plates.tilt, hz) * (0.5 - 0.5 * (PI * top).cos());
            let [driven, l, r] = places.map(|[x, y]| (PI * *m as f64 * x / width).sin() * (PI * *k as f64 * y / height).sin());
            // A turn and a fall each sample.
            let (sin, cos) = (2.0 * PI * hz * (1.0 + plates.uneven * rng.gauss()) / rate).sin_cos();
            let fall = (-6.907755 / (between(&plates.t60, hz) * rate)).exp();
            let (re, im) = (cos * fall, sin * fall);
            let (mut x, mut y) = (driven * level, 0.0);
            let [left, right] = &mut out;
            for (a, b) in left.iter_mut().zip(right) {
                *a += x * l;
                *b += x * r;
                (x, y) = (x * re - y * im, x * im + y * re);
            }
        }
    }
    for side in &mut out {
        for (i, v) in side.iter_mut().enumerate() {
            *v *= fade_out(i as f64 / rate, plates.length);
        }
    }
    finish(out, rate)
}

fn render(space: &Space, rate: f64) -> [Vec<f32>; 2] {
    let n = (space.length * rate) as usize;
    let mut rng = Rng(space.seed);
    let mut out: [Vec<f64>; 2] = [vec![0.0; n], vec![0.0; n]];
    // Early reflections, per band, per side.
    let mut er_bands: [Vec<Vec<f64>>; 2] = [vec![vec![0.0; n]; 9], vec![vec![0.0; n]; 9]];
    let mut first: f64 = space.mix;
    let Room { dims, src, mics } = space.room;
    let tmax = space.mix * 1.3;
    for side in 0..2 {
        let mic = mics[side];
        let direct = (0..3).map(|a| (src[a] - mic[a]).powi(2)).sum::<f64>().sqrt();
        let mut taps: Vec<Vec<f64>> = vec![vec![0.0; n]; 9];
        let lim: Vec<i64> = (0..3).map(|a| (C * tmax / (2.0 * dims[a])).ceil() as i64 + 1).collect();
        for mx in -lim[0]..=lim[0] {
            for my in -lim[1]..=lim[1] {
                for mz in -lim[2]..=lim[2] {
                    for p in 0..8 {
                        let m = [mx, my, mz];
                        let q = [p & 1, (p >> 1) & 1, (p >> 2) & 1];
                        let mut order = 0;
                        let mut d2 = 0.0;
                        let mut floors = 0;
                        for a in 0..3 {
                            let img = (1.0 - 2.0 * q[a] as f64) * src[a] + 2.0 * m[a] as f64 * dims[a];
                            d2 += (img - mic[a]).powi(2);
                            order += (m[a] - q[a] as i64).abs() + m[a].abs();
                            if a == 2 {
                                floors = (m[a] - q[a] as i64).abs();
                            }
                        }
                        if order == 0 {
                            continue; // no direct sound: the device's Mix has the dry
                        }
                        let d = d2.sqrt();
                        // From when the direct sound would be heard.
                        let t = (d - direct) / C;
                        if t > tmax {
                            continue;
                        }
                        first = first.min(t);
                        // Fades out as the tail takes over.
                        let fade = if t < space.mix * 0.7 { 1.0 } else { (1.0 - (t - space.mix * 0.7) / (tmax - space.mix * 0.7)).clamp(0.0, 1.0) };
                        let at = t * rate;
                        let i = at.floor() as usize;
                        let frac = at - i as f64;
                        if i + 1 >= n {
                            continue;
                        }
                        // Random sign of the scatter, a little.
                        let sign = if rng.next() < 0.15 { -1.0 } else { 1.0 };
                        for (tap, beta) in taps.iter_mut().zip(space.beta) {
                            let g = beta.powi(order as i32) * space.floor.powi(floors as i32) * direct / d * fade * sign;
                            tap[i] += g * (1.0 - frac);
                            tap[i + 1] += g * frac;
                        }
                    }
                }
            }
        }
        for b in 0..9 {
            er_bands[side][b] = split(&taps[b], rate).swap_remove(b);
        }
    }
    // The tail: per band, matched to the reflections' level just before they fade.
    let w0 = ((space.mix * 0.4) * rate) as usize;
    let w1 = ((space.mix * 0.7) * rate) as usize;
    for side in 0..2 {
        // Each band from noise of its own, so neighbours decaying apart don't cancel where they meet.
        let bands: Vec<Vec<f64>> = (0..9).map(|b| {
            let noise: Vec<f64> = (0..n).map(|_| rng.gauss()).collect();
            split(&noise, rate).swap_remove(b)
        }).collect();
        for (b, band) in bands.iter().enumerate() {
            let k = 6.907755 / space.t60[b];
            let er = &er_bands[side][b][w0..w1];
            let er_rms = (er.iter().map(|v| v * v).sum::<f64>() / er.len() as f64).sqrt();
            let nb = &band[w0..w1];
            let nb_rms = (nb.iter().map(|v| v * v).sum::<f64>() / nb.len() as f64).sqrt();
            // The reflections' level at the middle of the window, carried back to t=0 of the tail's
            // decay, so the tail meets them.
            let mid = space.mix * 0.55;
            let level = er_rms / nb_rms * (k * mid).exp();
            for i in 0..n {
                let t = i as f64 / rate;
                let x = ((t - first) / (space.mix - first)).clamp(0.0, 1.0);
                let onset = x * x * (3.0 - 2.0 * x);
                out[side][i] += band[i] * level * (-k * t).exp() * onset * fade_out(t, space.length);
            }
        }
        for band in &er_bands[side] {
            for (v, er) in out[side].iter_mut().zip(band) {
                *v += er * space.early;
            }
        }
    }
    finish(out, rate)
}

/// Lows under 30 Hz off, then the peak to -0.5 dBFS.
fn finish(mut out: [Vec<f64>; 2], rate: f64) -> [Vec<f32>; 2] {
    for side in &mut out {
        let low = lowpass(side, 30.0, rate);
        for (v, l) in side.iter_mut().zip(&low) {
            *v -= l;
        }
    }
    let peak = out.iter().flat_map(|s| s.iter()).fold(0.0f64, |m, v| m.max(v.abs()));
    let g = 10f64.powf(-0.5 / 20.0) / peak;
    [out[0].iter().map(|v| (v * g) as f32).collect(), out[1].iter().map(|v| (v * g) as f32).collect()]
}

/// Prints per band the T30 from the Schroeder decay of stereo f32le samples; and the sides' correlation.
fn analyze(name: &str, samples: &[u8], rate: f64) {
    let v: Vec<f64> = samples.as_chunks().0.iter().map(|&c| f32::from_le_bytes(c) as f64).collect();
    let l: Vec<f64> = v.iter().step_by(2).copied().collect();
    let r: Vec<f64> = v.iter().skip(1).step_by(2).copied().collect();
    let (ll, rr, lr) = l.iter().zip(&r).fold((0.0, 0.0, 0.0), |(a, b, c), (x, y)| (a + x * x, b + y * y, c + x * y));
    let n50 = (0.05 * rate) as usize;
    let e50: f64 = l[..n50].iter().chain(&r[..n50]).map(|v| v * v).sum();
    let peak = l.iter().chain(&r).fold(0.0f64, |m, v| m.max(v.abs()));
    let rms = ((ll + rr) / (2.0 * l.len() as f64)).sqrt();
    print!("{name}: {:.2}s corr {:.2} C50 {:.1} dB crest {:.1} dB | T30", l.len() as f64 / rate, lr / (ll * rr).sqrt(), 10.0 * (e50 / (ll + rr - e50)).log10(), 20.0 * (peak / rms).log10());
    let bl = split(&l, rate);
    let br = split(&r, rate);
    let centres = ["63", "125", "250", "500", "1k", "2k", "4k", "8k", "16k"];
    for b in 0..9 {
        let e: Vec<f64> = bl[b].iter().zip(&br[b]).map(|(x, y)| x * x + y * y).collect();
        let mut edc = vec![0.0; e.len()];
        let mut acc = 0.0;
        for i in (0..e.len()).rev() {
            acc += e[i];
            edc[i] = acc;
        }
        let total = edc[0].max(1e-30);
        let db = |i: usize| 10.0 * (edc[i] / total).log10();
        let t5 = (0..e.len()).find(|&i| db(i) < -5.0);
        let t35 = (0..e.len()).find(|&i| db(i) < -35.0);
        match (t5, t35) {
            (Some(from), Some(to)) => print!(" {}:{:.2}", centres[b], (to - from) as f64 / rate * 2.0),
            _ => print!(" {}:-", centres[b]),
        }
    }
    println!();
}

fn spaces() -> [Space; 3] {
    [
        Space {
            name: "wooden-room",
            room: Room { dims: [6.5, 5.0, 3.2], src: [2.1, 1.6, 1.5], mics: [[4.3, 3.2, 1.6], [4.6, 3.5, 1.6]] },
            beta: [0.72, 0.78, 0.84, 0.86, 0.86, 0.84, 0.8, 0.72, 0.62],
            t60: [0.7, 0.68, 0.6, 0.55, 0.5, 0.46, 0.4, 0.32, 0.24],
            mix: 0.035,
            length: 0.9,
            floor: 0.8,
            early: 0.8,
            seed: 0x9e3779b97f4a7c15,
        },
        Space {
            name: "concert-hall",
            room: Room { dims: [40.0, 26.0, 17.0], src: [8.0, 13.0, 2.0], mics: [[24.0, 12.0, 4.0], [24.0, 14.0, 4.0]] },
            beta: [0.9, 0.9, 0.9, 0.89, 0.88, 0.86, 0.83, 0.76, 0.66],
            t60: [2.5, 2.4, 2.25, 2.1, 2.0, 1.8, 1.5, 1.1, 0.7],
            mix: 0.09,
            length: 2.8,
            floor: 0.5,
            early: 1.0,
            seed: 0x2545f4914f6cdd1d,
        },
        Space {
            name: "stone-church",
            room: Room { dims: [55.0, 22.0, 20.0], src: [10.0, 11.0, 2.0], mics: [[32.0, 10.0, 3.0], [32.0, 12.0, 3.0]] },
            beta: [0.94, 0.95, 0.95, 0.95, 0.94, 0.92, 0.88, 0.8, 0.7],
            t60: [4.0, 4.3, 4.3, 4.0, 3.7, 3.2, 2.5, 1.7, 1.0],
            mix: 0.12,
            length: 4.2,
            floor: 0.7,
            early: 1.0,
            seed: 0x853c49e6748fea9b,
        },
    ]
}

/// Of about the size of an EMT 140's, 2 m by 1 and half a millimetre thick; its sides in no simple
/// ratio, which would have many of its notes fall together.
fn plates() -> Plates {
    Plates {
        name: "steel-plate",
        dims: [2.03, 0.99],
        places: [
            [[0.87, 0.43], [0.31, 0.62], [1.58, 0.71]],
            [[1.13, 0.58], [0.52, 0.29], [1.71, 0.33]],
            [[0.95, 0.36], [0.36, 0.77], [1.49, 0.79]],
        ],
        stiffness: 0.764,
        t60: [1.3, 1.6, 1.85, 2.0, 2.0, 1.95, 1.8, 1.5, 1.1],
        // About pink, the highs lifted a little: a plate is bright.
        tilt: [2.8, 2.0, 1.41, 1.0, 0.75, 0.6, 0.5, 0.42, 0.3],
        length: 2.3,
        uneven: 0.003,
        seed: 0xda942042e4dd58b5,
    }
}

pub fn make() -> Result<()> {
    let dir = Path::new("target/irgen");
    fresh_dir(dir)?;
    let mut responses: Vec<_> = spaces().iter().map(|space| (space.name, render(space, RENDERED.into()))).collect();
    responses.push((plates().name, ring(&plates(), RENDERED.into())));
    for (name, [l, r]) in responses {
        let samples: Vec<u8> = l.iter().zip(&r).flat_map(|(l, r)| [l.to_le_bytes(), r.to_le_bytes()]).flatten().collect();
        let raw = dir.join(name).with_extension("f32");
        let flac = raw.with_extension("flac");
        write(&raw, samples)?;
        run(ffmpeg().args(["-f", "f32le", "-ar", &RENDERED.to_string(), "-ac", "2", "-i"]).arg(&raw)
            .args(["-ar", &KEPT.to_string(), "-sample_fmt", "s16", "-compression_level", "12"]).arg(&flac))?;
        // Measured as the preset has it, over the samples it was made from.
        run(ffmpeg().arg("-i").arg(&flac).args(["-f", "f32le", "-ac", "2"]).arg(&raw))?;
        let kept = std::fs::read(&raw).map_err(|e| format!("{}: {e}", raw.display()))?;
        remove(&raw)?;
        analyze(name, &kept, KEPT.into());
    }
    println!("They are in {}.", dir.display());
    Ok(())
}

fn ffmpeg() -> Command {
    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg.args(["-v", "error", "-y"]).stdin(Stdio::null());
    ffmpeg
}
