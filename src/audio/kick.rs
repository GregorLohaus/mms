use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use super::dsp::{Block, Context, Instrument, NoteOn, param};
use crate::audio_data::AudioBuffer;
use crate::model::kick;

const FADE: f64 = 0.003;

#[derive(Clone, Copy)]
struct Settings {
    click: usize,
    click_level: f64,
    click_decay: f64,
    click_tone: f64,
    sub_level: f64,
    pitch: f64,
    key_track: bool,
    sweep: f64,
    sweep_time: f64,
    sweep_curve: f64,
    shape: f64,
    attack: f64,
    hold: f64,
    decay: f64,
    curve: f64,
    drive_mode: usize,
    drive: f64,
    crush: f64,
    tone: f64,
    velocity: f64,
    output: f64,
}

impl Settings {
    fn read(params: &[f32]) -> Self {
        let p = |i: usize, fallback: f64| param(params, i, fallback);
        Self {
            click: p(kick::CLICK_TYPE, 1.0).round() as usize,
            click_level: p(kick::CLICK_LEVEL, 45.0) / 100.0,
            click_decay: p(kick::CLICK_DECAY, 12.0).max(0.5) / 1000.0,
            click_tone: p(kick::CLICK_TONE, 4000.0),
            sub_level: p(kick::SUB_LEVEL, 90.0) / 100.0,
            pitch: p(kick::PITCH, 48.0),
            key_track: p(kick::KEY_TRACK, 0.0) >= 0.5,
            sweep: p(kick::SWEEP, 30.0),
            sweep_time: p(kick::SWEEP_TIME, 45.0).max(0.5) / 1000.0,
            sweep_curve: p(kick::SWEEP_CURVE, 40.0) / 100.0,
            shape: p(kick::SHAPE, 0.0) / 100.0,
            attack: p(kick::ATTACK, 0.5) / 1000.0,
            hold: p(kick::HOLD, 40.0) / 1000.0,
            decay: p(kick::DECAY, 380.0).max(1.0) / 1000.0,
            curve: p(kick::CURVE, 30.0) / 100.0,
            drive_mode: p(kick::DRIVE_MODE, 0.0).round() as usize,
            drive: p(kick::DRIVE, 20.0) / 100.0,
            crush: p(kick::CRUSH, 0.0) / 100.0,
            tone: p(kick::TONE, 20000.0),
            velocity: p(kick::VELOCITY, 60.0) / 100.0,
            output: 10f64.powf(p(kick::OUTPUT, 0.0) / 20.0),
        }
    }
}

pub fn amp_at(t: f64, attack: f64, hold: f64, decay: f64, curve: f64) -> f64 {
    if t < attack {
        return t / attack.max(1e-6);
    }
    let t = t - attack;
    if t < hold {
        return 1.0;
    }
    let x = (t - hold) / decay.max(1e-6);
    if x >= 1.0 { 0.0 } else { (1.0 - x).powf(2f64.powf(curve.clamp(-1.0, 1.0) * 3.0)) }
}

pub fn sweep_at(t: f64, time: f64, curve: f64) -> f64 {
    let x = (t / time.max(1e-6)).min(1.0);
    (1.0 - x).powf(2f64.powf(curve.clamp(-1.0, 1.0) * 3.0))
}

#[derive(Clone, Copy, Default)]
struct Voice {
    active: bool,
    t: f64,
    gain: f64,
    base: f64,
    phase: f64,
    click_phase: f64,
    fade: f64,
    fading: bool,
    band: [f64; 2],
    sample_tone: f64,
    /// Its click's noise, from its note.
    noise: u32,
}

/// A sampled click plays in full for a few decay lengths, then fades over one, so short decays still
/// keep the transient of the sample.
fn sample_click(buffer: &AudioBuffer, t: f64, decay: f64, sample_rate: f64) -> f64 {
    let pos = t * buffer.rate as f64;
    if pos as usize + 1 >= buffer.len() {
        return 0.0;
    }
    // Between its samples as clips are read, so its top end isn't dulled.
    let [l, r] = super::stretch::sinc(pos, buffer.rate as f64 / sample_rate, |k| super::stretch::frame(buffer, k));
    let x = (l + r) * 0.5;
    let hold = decay * 4.0;
    if t < hold { x } else { x * (-(t - hold) / decay).exp() }
}

pub struct KickSynth {
    voices: [Voice; 2],
    current: usize,
    lowpass: f64,
    held: f64,
    /// The crush's step it last held, counted from the renderer's first frame, so every copy holds
    /// the same samples.
    held_step: u64,
}

impl KickSynth {
    pub fn new() -> Self {
        Self { voices: [Voice::default(); 2], current: 0, lowpass: 0.0, held: 0.0, held_step: u64::MAX }
    }
}

fn drive(x: f64, mode: usize, amount: f64) -> f64 {
    if amount <= 0.0 {
        return x;
    }
    let g = 1.0 + amount * amount * 7.0;
    match mode {
        1 => (x * g).clamp(-1.0, 1.0) / g.sqrt(),
        2 => (x * g * PI / 2.0).sin() / (1.0 + amount),
        _ => (x * g).tanh() / g.tanh(),
    }
}

impl Instrument for KickSynth {
    fn note_on(&mut self, note: NoteOn, params: &[f32]) {
        if note.is_off() {
            return;
        }
        let s = Settings::read(params);
        let old = self.current;
        if self.voices[old].active {
            self.voices[old].fading = true;
        }
        self.current = 1 - old;
        let base = if s.key_track { s.pitch * 2f64.powf((note.pitch as f64 - 36.0) / 12.0) } else { s.pitch };
        let gain = 1.0 - s.velocity + s.velocity * note.velocity as f64;
        self.voices[self.current] = Voice { active: true, gain, base, fade: 1.0, noise: super::dsp::note_seed(&note), ..Voice::default() };
    }

    fn release_all(&mut self) {}

    fn choke(&mut self) {
        for v in self.voices.iter_mut().filter(|v| v.active) {
            v.fading = true;
        }
    }

    fn kill_all(&mut self) {
        for v in &mut self.voices {
            v.active = false;
        }
    }

    fn render(&mut self, ctx: &Context, params: &[f32], samples: &[Option<Arc<AudioBuffer>>], out: &mut Block) {
        let s = Settings::read(params);
        let sample = samples.first().and_then(|b| b.as_ref()).filter(|_| s.click == kick::SAMPLE_CLICK);
        let sample_end = sample.map_or(0.0, |b| b.duration()).min(s.click_decay * 10.0);
        let sample_lp = 1.0 - (-TAU * s.click_tone.min(ctx.sample_rate as f64 * 0.49) / ctx.sample_rate as f64).exp();
        let sr = ctx.sample_rate as f64;
        let dt = 1.0 / sr;
        let end = s.attack + s.hold + s.decay;
        let click_g = (PI * s.click_tone.clamp(20.0, sr * 0.45) / sr).tan();
        let lp = 1.0 - (-TAU * s.tone.min(sr * 0.49) / sr).exp();
        let bits = 2f64.powf(16.0 - s.crush * 13.0);
        let step = 1.0 + s.crush * s.crush * 15.0;
        for i in 0..ctx.len {
            let mut mix = 0.0;
            for k in 0..2 {
                if !self.voices[k].active {
                    continue;
                }
                let v = &mut self.voices[k];
                let white = super::dsp::white(&mut v.noise);
                if v.fading {
                    v.fade -= dt / FADE;
                    if v.fade <= 0.0 {
                        v.active = false;
                        continue;
                    }
                }
                let t = v.t;
                let freq = v.base * 2f64.powf(s.sweep * sweep_at(t, s.sweep_time, s.sweep_curve) / 12.0);
                v.phase = (v.phase + freq * dt).fract();
                let sine = (TAU * v.phase).sin();
                let body = if s.shape > 0.0 { (sine * (1.0 + s.shape * 8.0)).tanh() / (1.0 + s.shape * 8.0).tanh() } else { sine };
                let sub = body * amp_at(t, s.attack, s.hold, s.decay, s.curve) * s.sub_level;
                let env = (-t / s.click_decay).exp();
                let click = match (sample, s.click) {
                    (Some(buffer), _) => {
                        v.sample_tone += (sample_click(buffer, t, s.click_decay, sr) - v.sample_tone) * sample_lp;
                        v.sample_tone
                    }
                    (None, 0) => {
                        let k = 1.4;
                        let a1 = 1.0 / (1.0 + click_g * (click_g + k));
                        let a2 = click_g * a1;
                        let a3 = click_g * a2;
                        let v3 = white - v.band[1];
                        let v1 = a1 * v.band[0] + a2 * v3;
                        let v2 = v.band[1] + a2 * v.band[0] + a3 * v3;
                        v.band[0] = 2.0 * v1 - v.band[0];
                        v.band[1] = 2.0 * v2 - v.band[1];
                        v1 * 2.0 * env
                    }
                    (None, 1) => {
                        let n = t * s.click_tone;
                        if n < 1.0 { (1.0 - n) * (PI * n * 2.0).cos() } else { 0.0 }
                    }
                    (None, 2) => {
                        v.click_phase = (v.click_phase + s.click_tone * 0.5 * dt).fract();
                        (TAU * v.click_phase).sin() * env * env
                    }
                    (None, kick::SAMPLE_CLICK) => 0.0,
                    _ => {
                        let f = 80.0 + s.click_tone * 2.0 * env * env;
                        v.click_phase = (v.click_phase + f * dt).fract();
                        (TAU * v.click_phase).sin() * env
                    }
                };
                let mut x = (sub + click * s.click_level) * v.gain;
                if v.fading {
                    x *= v.fade;
                }
                mix += x;
                v.t += dt;
                if v.t > end && v.t > s.click_decay * 8.0 && v.t > sample_end {
                    v.active = false;
                }
            }
            let mut x = drive(mix, s.drive_mode, s.drive);
            if s.crush > 0.0 {
                let at = ((ctx.frame + i as u64) as f64 / step) as u64;
                // Made in the middle of a step, it held the silence it had at its start.
                if self.held_step == u64::MAX {
                    self.held_step = at;
                }
                if at != self.held_step {
                    self.held_step = at;
                    self.held = (x * bits).round() / bits;
                }
                x = self.held;
            }
            self.lowpass += (x - self.lowpass) * lp;
            let y = self.lowpass * s.output * 0.8;
            out.l[i] += y as f32;
            out.r[i] += y as f32;
        }
    }
}

pub fn preview(params: &[f32], samples: &[Option<Arc<AudioBuffer>>], seconds: f32, rate: f32) -> Vec<f32> {
    let mut synth = KickSynth::new();
    synth.note_on(NoteOn::held(36, 1.0), params);
    let mut out = Vec::new();
    let blocks = (seconds * rate / super::dsp::SLICE as f32).ceil() as u64;
    for frame in 0..blocks {
        let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: super::dsp::SLICE, tempo: 120.0, playing: true, frame: frame * super::dsp::SLICE as u64, scale: 0, swing: Default::default(), oversample: 4 };
        let mut block = Block::default();
        synth.render(&ctx, params, samples, &mut block);
        out.extend_from_slice(&block.l);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut d = crate::model::Device::create("Kick Synth", crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    #[test]
    fn the_sub_follows_its_envelope_and_lands_on_pitch() {
        let rate = 48000.0;
        let dry = values(&[(kick::DRIVE, 0.0), (kick::CLICK_LEVEL, 0.0), (kick::SWEEP, 0.0), (kick::HOLD, 300.0), (kick::DECAY, 200.0)]);
        let out = preview(&dry, &[], 0.7, rate);
        let s = |t: f32| (t * rate) as usize;
        let body = &out[s(0.05)..s(0.3)];
        let crossings = body.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f32 / 0.25;
        assert!((crossings - 48.0).abs() < 3.0, "{crossings} Hz");
        assert!(rms(body) > 0.3);
        assert!(rms(&out[s(0.55)..]) < 1e-4, "tail should be silent after hold + decay");
        assert!(out.iter().all(|x| x.is_finite() && x.abs() <= 1.0));
    }

    #[test]
    fn the_sweep_starts_high_and_the_click_adds_a_transient() {
        let rate = 48000.0;
        let swept = preview(&values(&[(kick::CLICK_LEVEL, 0.0), (kick::SWEEP, 36.0), (kick::SWEEP_TIME, 100.0)]), &[], 0.3, rate);
        let early = swept[..(0.02 * rate) as usize].windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        let late = swept[(0.2 * rate) as usize..(0.22 * rate) as usize].windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        assert!(early > late * 3, "{early} vs {late}");
        for click in 0..4 {
            let with = preview(&values(&[(kick::CLICK_TYPE, click as f32), (kick::CLICK_LEVEL, 100.0), (kick::SUB_LEVEL, 0.0)]), &[], 0.05, rate);
            assert!(rms(&with[..(0.005 * rate) as usize]) > 0.01, "click {click} silent");
        }
    }

    #[test]
    fn retriggering_chokes_the_previous_hit_without_jumps() {
        let params = values(&[]);
        let mut synth = KickSynth::new();
        synth.note_on(NoteOn::held(36, 1.0), &params);
        let mut out = Vec::new();
        for frame in 0..40 {
            if frame == 20 {
                synth.note_on(NoteOn::held(36, 1.0), &params);
            }
            let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: super::super::dsp::SLICE, tempo: 120.0, playing: true, frame: frame * super::super::dsp::SLICE as u64, scale: 0, swing: Default::default(), oversample: 4 };
            let mut block = Block::default();
            synth.render(&ctx, &params, &[], &mut block);
            out.extend_from_slice(&block.l);
        }
        assert!(synth.voices.iter().filter(|v| v.active).count() == 1);
        assert!(out.iter().all(|x| x.is_finite()));
    }

    #[test]
    fn the_presets_punch_in_their_first_moments() {
        use rustfft::FftPlanner;
        use rustfft::num_complex::Complex;
        let rate = 48000.0;
        // The share of the power in the first 100 ms between 60 and 250 Hz, where a kick's punch
        // is: below it most speakers play little, so a kick all sub has no weight on them.
        let punch = |params: &[f32]| {
            let out = preview(params, &[], 0.1, rate);
            let n = out.len().next_power_of_two();
            let mut spectrum: Vec<Complex<f32>> = (0..n).map(|i| Complex::new(out.get(i).copied().unwrap_or(0.0), 0.0)).collect();
            FftPlanner::new().plan_fft_forward(n).process(&mut spectrum);
            let (mut band, mut total) = (0.0, 0.0);
            for (k, c) in spectrum[1..n / 2].iter().enumerate() {
                let hz = (k + 1) as f32 * rate / n as f32;
                total += c.norm_sqr();
                if (60.0..250.0).contains(&hz) {
                    band += c.norm_sqr();
                }
            }
            band / total
        };
        for preset in crate::presets::built_in("Kick Synth") {
            let mut device = crate::model::Device::create("Kick Synth", crate::model::Uid(1)).unwrap();
            preset.apply(&mut device);
            let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
            let share = punch(&params);
            assert!(share > 0.3, "{} has {:.0}% of its first moments in the punch", preset.name, share * 100.0);
            let peak = preview(&params, &[], 1.0, rate).iter().fold(0.0f32, |m, v| m.max(v.abs()));
            assert!(peak > 0.7 && peak <= 1.0, "{} peaks at {peak}", preset.name);
        }
    }

    #[test]
    fn a_loaded_sample_becomes_the_click() {
        let rate = 48000.0;
        let blip: Vec<f32> = (0..480).map(|i| if i < 240 { 0.8 } else { -0.8 }).collect();
        let sample = vec![Some(Arc::new(AudioBuffer::new(48000, blip.clone(), blip)))];
        let click_only = |extra: &[(usize, f32)]| {
            let mut edits = vec![(kick::SUB_LEVEL, 0.0), (kick::CLICK_LEVEL, 100.0), (kick::DRIVE, 0.0), (kick::CLICK_TONE, 16000.0)];
            edits.extend_from_slice(extra);
            preview(&values(&edits), &sample, 0.05, rate)
        };
        let off = click_only(&[]);
        let on = click_only(&[(kick::CLICK_TYPE, kick::SAMPLE_CLICK as f32)]);
        assert!(on.iter().zip(&off).any(|(a, b)| (a - b).abs() > 0.05), "switching to the sample changes the click");
        assert!(on[100] > 0.2 && on[400] < -0.2, "the click follows the sample's shape: {} {}", on[100], on[400]);
        assert!(on[2000].abs() < 1e-3, "and stops when the sample ends");
        let unloaded = preview(&values(&[(kick::SUB_LEVEL, 0.0), (kick::CLICK_LEVEL, 100.0), (kick::DRIVE, 0.0), (kick::CLICK_TYPE, kick::SAMPLE_CLICK as f32)]), &[], 0.02, rate);
        assert!(unloaded.iter().all(|v| v.abs() < 1e-6), "without a sample loaded there is no click");
    }
}
