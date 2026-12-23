//! Every built-in instrument preset played and measured, for judging how they sound: run with
//! `MMS_AUDITION=<folder> cargo test audition -- --ignored --nocapture` to also get each as a WAV.

use rustfft::FftPlanner;
use rustfft::num_complex::Complex;

use super::dsp::{Block, Context, NoteOn, Processor, SLICE, create};
use crate::model::{Device, DeviceKind, Uid};

const RATE: f32 = 48000.0;

/// `notes` (time, note) played on the preset's device for `seconds`, every held note let go at
/// `release`.
fn play(device: &Device, notes: &[(f32, NoteOn)], release: f32, seconds: f32) -> (Vec<f32>, Vec<f32>) {
    let Some(Processor::Instrument(mut synth)) = create(&device.name, RATE) else { panic!("{} is not an instrument", device.name) };
    let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
    let (mut l, mut r) = (Vec::new(), Vec::new());
    let mut released = false;
    for frame in 0..(seconds * RATE / SLICE as f32) as u64 {
        let time = frame as f32 * SLICE as f32 / RATE;
        for (_, n) in notes.iter().filter(|(t, _)| *t >= time && *t < time + SLICE as f32 / RATE) {
            synth.note_on(*n, &params);
        }
        if !released && time >= release {
            released = true;
            synth.release_all();
        }
        let ctx = Context { sample_rate: RATE, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: true, frame: frame * SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
        let mut block = Block::default();
        synth.render(&ctx, &params, &[], &mut block);
        l.extend_from_slice(&block.l[..SLICE]);
        r.extend_from_slice(&block.r[..SLICE]);
    }
    (l, r)
}

fn db(x: f32) -> f32 {
    20.0 * x.max(1e-9).log10()
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
}

/// The loudest 100 ms, as RMS: how loud a hit or a note feels.
fn loudest(x: &[f32]) -> f32 {
    let n = (0.1 * RATE) as usize;
    x.chunks(n / 4).enumerate().map(|(i, _)| rms(&x[i * n / 4..(i * n / 4 + n).min(x.len())])).fold(0.0, f32::max)
}

/// How alike the two sides are, 1 for mono, and the side's level against the middle's.
fn stereo(l: &[f32], r: &[f32]) -> (f32, f32) {
    let (mut lr, mut ll, mut rr) = (0.0f64, 0.0f64, 0.0f64);
    for (a, b) in l.iter().zip(r) {
        lr += (*a * *b) as f64;
        ll += (*a * *a) as f64;
        rr += (*b * *b) as f64;
    }
    let correlation = (lr / (ll * rr).sqrt().max(1e-12)) as f32;
    let mid: Vec<f32> = l.iter().zip(r).map(|(a, b)| (a + b) / 2.0).collect();
    let side: Vec<f32> = l.iter().zip(r).map(|(a, b)| (a - b) / 2.0).collect();
    (correlation, db(rms(&side)) - db(rms(&mid)))
}

/// The share of power in each band, in percent.
fn bands(x: &[f32], edges: &[f32]) -> Vec<f32> {
    let n = x.len().next_power_of_two();
    let mut spectrum: Vec<Complex<f32>> = (0..n).map(|i| Complex::new(x.get(i).copied().unwrap_or(0.0), 0.0)).collect();
    FftPlanner::new().plan_fft_forward(n).process(&mut spectrum);
    let mut out = vec![0.0f32; edges.len() + 1];
    for (k, c) in spectrum[1..n / 2].iter().enumerate() {
        let hz = (k + 1) as f32 * RATE / n as f32;
        let band = edges.iter().position(|e| hz < *e).unwrap_or(edges.len());
        out[band] += c.norm_sqr();
    }
    let total: f32 = out.iter().sum::<f32>().max(1e-12);
    out.iter().map(|e| e / total * 100.0).collect()
}

/// The level of each of the first harmonics of `hz` in `x`, in dB against the loudest.
fn harmonics(x: &[f32], hz: f32, count: usize) -> Vec<f32> {
    let n = x.len();
    let levels: Vec<f32> = (1..=count)
        .map(|h| {
            let (mut re, mut im) = (0.0f64, 0.0f64);
            for (i, v) in x.iter().enumerate() {
                let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n as f64).cos();
                let a = std::f64::consts::TAU * hz as f64 * h as f64 * i as f64 / RATE as f64;
                re += *v as f64 * w * a.cos();
                im += *v as f64 * w * a.sin();
            }
            ((re * re + im * im).sqrt() * 4.0 / n as f64) as f32
        })
        .collect();
    let top = levels.iter().cloned().fold(1e-9, f32::max);
    levels.iter().map(|v| db(*v / top)).collect()
}

fn line(name: &str, l: &[f32], r: &[f32], low: &[f32], extra: String) {
    let mono: Vec<f32> = l.iter().zip(r).map(|(a, b)| (a + b) / 2.0).collect();
    let peak = l.iter().chain(r).fold(0.0f32, |m, v| m.max(v.abs()));
    let (correlation, side) = stereo(l, r);
    let b = bands(&mono, &[60.0, 120.0, 250.0, 1000.0, 4000.0]);
    let low_b = bands(low, &[60.0, 120.0, 250.0, 1000.0, 4000.0]);
    println!(
        "{name:<22} peak {:>6.1} loud {:>6.1}  corr {:>5.2} side {:>6.1}  bands <60 {:>4.0} <120 {:>4.0} <250 {:>4.0} <1k {:>4.0} <4k {:>4.0} hi {:>4.0}  first100ms <60 {:>3.0} <120 {:>3.0} <250 {:>3.0} {extra}",
        db(peak),
        db(loudest(&mono)),
        correlation,
        side,
        b[0], b[1], b[2], b[3], b[4], b[5],
        low_b[0], low_b[1], low_b[2],
    );
}

#[test]
#[ignore]
fn audition() {
    let folder = std::env::var_os("MMS_AUDITION").map(std::path::PathBuf::from);
    if let Some(dir) = &folder {
        std::fs::create_dir_all(dir).unwrap();
    }
    let presets = crate::presets::all_built_in();
    for preset in presets.iter().filter(|p| Device::create(&p.device, Uid(1)).is_some_and(|d| d.kind == DeviceKind::Instrument && d.name != "Acid Synth")) {
        let mut device = Device::create(&preset.device, Uid(1)).unwrap();
        preset.apply(&mut device);
        let takes: Vec<(String, Vec<(f32, NoteOn)>, f32, f32)> = match device.name.as_str() {
            "Polysynth" | "FM Synth" => vec![
                ("note".into(), vec![(0.0, NoteOn::held(48, 0.9))], 1.5, 3.0),
                ("chord".into(), [48u8, 55, 60, 64].iter().map(|p| (0.0, NoteOn::held(*p, 0.9))).collect(), 1.5, 3.0),
            ],
            "Kick Synth" => vec![("hit".into(), (0..4).map(|k| (k as f32 * 0.5, NoteOn::held(36, 1.0))).collect(), 9.0, 2.0)],
            _ => vec![("hit".into(), (0..4).map(|k| (k as f32 * 0.5, NoteOn::held(60, 1.0))).collect(), 9.0, 2.5)],
        };
        for (take, notes, release, seconds) in takes {
            let (l, r) = play(&device, &notes, release, seconds);
            let name = format!("{} {} ({take})", device.name, preset.name);
            let mono: Vec<f32> = l.iter().zip(&r).map(|(a, b)| (a + b) / 2.0).collect();
            let extra = if matches!(device.name.as_str(), "Polysynth" | "FM Synth") && take == "note" {
                let h = harmonics(&mono[(0.1 * RATE) as usize..(0.4 * RATE) as usize], super::dsp::midi_hz(48.0) as f32, 6);
                format!("harmonics {}", h.iter().map(|v| format!("{v:.0}")).collect::<Vec<_>>().join(" "))
            } else {
                String::new()
            };
            line(&name, &l, &r, &mono[..(0.1 * RATE) as usize], extra);
            if let Some(dir) = &folder {
                let file = format!("{} - {} ({take}).wav", device.name, preset.name).replace('/', "-");
                crate::audio_data::write_wav(&dir.join(file), RATE as u32, &l, &r).unwrap();
            }
        }
    }
}
