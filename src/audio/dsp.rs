use std::f32::consts::{PI, TAU};

pub const SLICE: usize = 64;

#[derive(Clone)]
pub struct Block {
    pub l: [f32; SLICE],
    pub r: [f32; SLICE],
}

impl Default for Block {
    fn default() -> Self {
        Self {
            l: [0.0; SLICE],
            r: [0.0; SLICE],
        }
    }
}

impl Block {
    pub fn clear(&mut self) {
        self.l = [0.0; SLICE];
        self.r = [0.0; SLICE];
    }
}

#[derive(Clone, Copy, Debug)]
pub struct NoteOn {
    pub pitch: u8,
    pub velocity: f32,
    pub beat: f64,
    pub end: f64,
}

impl NoteOn {
    pub fn held(pitch: u8, velocity: f32) -> Self {
        Self { pitch, velocity: velocity.max(1.0 / 127.0), beat: f64::NEG_INFINITY, end: f64::INFINITY }
    }

    pub fn off(pitch: u8) -> Self {
        Self { pitch, velocity: 0.0, beat: f64::NEG_INFINITY, end: f64::NEG_INFINITY }
    }

    pub fn is_off(&self) -> bool {
        self.velocity <= 0.0
    }
}

pub struct NoteBuffer {
    notes: [NoteOn; 128],
    len: usize,
}

impl Default for NoteBuffer {
    fn default() -> Self {
        Self {
            notes: [NoteOn { pitch: 0, velocity: 0.0, beat: 0.0, end: 0.0 }; 128],
            len: 0,
        }
    }
}

impl NoteBuffer {
    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn push(&mut self, note: NoteOn) {
        if self.len < self.notes.len() {
            self.notes[self.len] = note;
            self.len += 1;
        }
    }

    pub fn as_slice(&self) -> &[NoteOn] {
        &self.notes[..self.len]
    }

    pub fn as_mut_slice(&mut self) -> &mut [NoteOn] {
        &mut self.notes[..self.len]
    }
}

pub struct Context {
    pub sample_rate: f32,
    pub beat: f64,
    pub beats_per_sample: f64,
    pub len: usize,
    pub tempo: f64,
    pub playing: bool,
    pub frame: u64,
    pub scale: u16,
    pub swing: f64,
}

pub trait Instrument: Send {
    fn note_on(&mut self, note: NoteOn, params: &[f32]);
    fn release_all(&mut self);
    fn release_timed(&mut self) {
        self.release_all();
    }
    fn kill_all(&mut self);
    fn render(&mut self, ctx: &Context, params: &[f32], out: &mut Block);
}

pub trait Effect: Send {
    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block);
}

pub trait NoteEffect: Send {
    fn process(&mut self, ctx: &Context, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer);
    fn reset(&mut self);
    fn release_timed(&mut self) {
        self.reset();
    }
    fn lookahead(&self, _params: &[f32]) -> f64 {
        0.0
    }
}

pub trait PluginProcessor: Send {
    fn process(&mut self, ctx: &Context, notes: &[NoteOn], params: &[f32], buf: &mut Block);
    fn release_all(&mut self);
    fn stop(&mut self);
    fn midi(&mut self, _message: [u8; 3]) {}
    fn release_timed(&mut self) {
        self.release_all();
    }
}

pub enum Processor {
    Instrument(Box<dyn Instrument>),
    Effect(Box<dyn Effect>),
    NoteEffect(Box<dyn NoteEffect>),
    Plugin(Box<dyn PluginProcessor>),
}

pub fn create(name: &str, sample_rate: f32) -> Option<Processor> {
    Some(match name {
        "Polysynth" => Processor::Instrument(Box::new(Polysynth::new())),
        "Drum Synth" => Processor::Instrument(Box::new(DrumSynth::new())),
        "Transpose" => Processor::NoteEffect(Box::new(Transpose)),
        "Arpeggiator" => Processor::NoteEffect(Box::new(Arpeggiator::default())),
        "Quantize" => Processor::NoteEffect(Box::new(Quantize::new())),
        "Key Filter" => Processor::NoteEffect(Box::new(KeyFilter::default())),
        "EQ" => Processor::Effect(Box::new(Eq::new(sample_rate))),
        "Compressor" => Processor::Effect(Box::new(Compressor::new())),
        "Delay" => Processor::Effect(Box::new(Delay::new(sample_rate))),
        "Reverb" => Processor::Effect(Box::new(Reverb::new(sample_rate))),
        _ => return None,
    })
}

pub fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

fn midi_hz(pitch: f32) -> f32 {
    440.0 * 2f32.powf((pitch - 69.0) / 12.0)
}

fn param(params: &[f32], index: usize, fallback: f32) -> f32 {
    params.get(index).copied().unwrap_or(fallback)
}

struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

fn poly_blep(t: f32, dt: f32) -> f32 {
    if t < dt {
        let t = t / dt;
        t + t - t * t - 1.0
    } else if t > 1.0 - dt {
        let t = (t - 1.0) / dt;
        t * t + t + t + 1.0
    } else {
        0.0
    }
}

#[derive(Default, Clone, Copy)]
struct Svf {
    ic1: f32,
    ic2: f32,
}

impl Svf {
    fn coefficients(cutoff: f32, k: f32, sample_rate: f32) -> (f32, f32, f32) {
        let g = (PI * cutoff.clamp(20.0, sample_rate * 0.45) / sample_rate).tan();
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        (a1, a2, g * a2)
    }

    fn lowpass(&mut self, x: f32, (a1, a2, a3): (f32, f32, f32)) -> f32 {
        let v3 = x - self.ic2;
        let v1 = a1 * self.ic1 + a2 * v3;
        let v2 = self.ic2 + a2 * self.ic1 + a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        v2
    }
}

#[derive(Default, Clone, Copy)]
struct SynthVoice {
    active: bool,
    releasing: bool,
    pitch: u8,
    velocity: f32,
    end: f64,
    phase: f32,
    env: f32,
    age: u64,
    filter: Svf,
}

pub struct Polysynth {
    voices: [SynthVoice; 16],
    counter: u64,
}

impl Polysynth {
    fn new() -> Self {
        Self {
            voices: [SynthVoice::default(); 16],
            counter: 0,
        }
    }
}

impl Instrument for Polysynth {
    fn note_on(&mut self, note: NoteOn, _params: &[f32]) {
        if note.is_off() {
            for v in self.voices.iter_mut().filter(|v| v.active && v.pitch == note.pitch && v.end.is_infinite()) {
                v.releasing = true;
            }
            return;
        }
        self.counter += 1;
        let slot = self
            .voices
            .iter()
            .position(|v| !v.active)
            .unwrap_or_else(|| {
                self.voices
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, v)| (!v.releasing, v.age))
                    .map_or(0, |(i, _)| i)
            });
        self.voices[slot] = SynthVoice {
            active: true,
            releasing: false,
            pitch: note.pitch,
            velocity: note.velocity,
            end: note.end,
            phase: 0.0,
            env: 0.0,
            age: self.counter,
            filter: Svf::default(),
        };
    }

    fn release_all(&mut self) {
        for v in &mut self.voices {
            v.releasing = true;
        }
    }

    fn release_timed(&mut self) {
        for v in self.voices.iter_mut().filter(|v| v.end.is_finite()) {
            v.releasing = true;
        }
    }

    fn kill_all(&mut self) {
        for v in &mut self.voices {
            v.active = false;
        }
    }

    fn render(&mut self, ctx: &Context, params: &[f32], out: &mut Block) {
        let mix = param(params, 0, 50.0) / 100.0;
        let cutoff = param(params, 1, 2400.0);
        let resonance = param(params, 2, 20.0) / 100.0;
        let attack = (param(params, 3, 5.0) / 1000.0 * ctx.sample_rate).max(1.0);
        let release = (param(params, 4, 300.0) / 1000.0 * ctx.sample_rate).max(1.0);
        let attack_step = 1.0 / attack;
        let release_coef = (-6.9 / release).exp();
        let k = 2.0 - 1.95 * resonance.clamp(0.0, 1.0);
        for v in self.voices.iter_mut().filter(|v| v.active) {
            if ctx.beat >= v.end {
                v.releasing = true;
            }
            let freq = midi_hz(v.pitch as f32);
            let dt = freq / ctx.sample_rate;
            let coefs = Svf::coefficients(cutoff * (0.6 + 0.6 * v.velocity), k, ctx.sample_rate);
            let gain = 0.3 * v.velocity;
            for i in 0..ctx.len {
                if v.releasing {
                    v.env *= release_coef;
                } else {
                    v.env = (v.env + attack_step).min(1.0);
                }
                let saw = 2.0 * v.phase - 1.0 - poly_blep(v.phase, dt);
                let mut square = if v.phase < 0.5 { 1.0 } else { -1.0 };
                square += poly_blep(v.phase, dt);
                square -= poly_blep((v.phase + 0.5).fract(), dt);
                v.phase += dt;
                if v.phase >= 1.0 {
                    v.phase -= 1.0;
                }
                let osc = saw * (1.0 - mix) + square * mix;
                let s = v.filter.lowpass(osc, coefs) * v.env * gain;
                out.l[i] += s;
                out.r[i] += s;
            }
            if v.releasing && v.env < 1e-4 {
                v.active = false;
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum DrumKind {
    Kick,
    Snare,
    ClosedHat,
    OpenHat,
    Tom,
    Cymbal,
    Blip,
}

#[derive(Clone, Copy)]
struct DrumVoice {
    active: bool,
    kind: DrumKind,
    t: f32,
    phase: f32,
    base: f32,
    decay: f32,
    velocity: f32,
    hp: f32,
    last: f32,
}

impl Default for DrumVoice {
    fn default() -> Self {
        Self {
            active: false,
            kind: DrumKind::Blip,
            t: 0.0,
            phase: 0.0,
            base: 100.0,
            decay: 0.2,
            velocity: 1.0,
            hp: 0.0,
            last: 0.0,
        }
    }
}

pub struct DrumSynth {
    voices: [DrumVoice; 16],
    noise: Noise,
    next: usize,
}

impl DrumSynth {
    fn new() -> Self {
        Self {
            voices: [DrumVoice::default(); 16],
            noise: Noise(0x1234_5678),
            next: 0,
        }
    }
}

impl Instrument for DrumSynth {
    fn note_on(&mut self, note: NoteOn, params: &[f32]) {
        if note.is_off() {
            return;
        }
        let tune = 2f32.powf(param(params, 0, 0.0) / 12.0);
        let decay_scale = param(params, 1, 100.0) / 100.0;
        let (kind, base, decay) = match note.pitch {
            35 | 36 => (DrumKind::Kick, 50.0, 0.45),
            37..=40 => (DrumKind::Snare, 185.0, 0.18),
            42 | 44 => (DrumKind::ClosedHat, 0.0, 0.05),
            46 => (DrumKind::OpenHat, 0.0, 0.35),
            41 | 43 | 45 | 47 | 48 | 50 => (
                DrumKind::Tom,
                midi_hz(note.pitch as f32 + 2.0),
                0.3,
            ),
            49 | 51 | 52 | 53 | 55 | 57 | 59 => (DrumKind::Cymbal, 0.0, 1.2),
            p => (DrumKind::Blip, midi_hz(p as f32), 0.25),
        };
        if kind == DrumKind::ClosedHat {
            for v in &mut self.voices {
                if v.kind == DrumKind::OpenHat {
                    v.decay = v.decay.min(0.02);
                }
            }
        }
        let slot = self.voices.iter().position(|v| !v.active).unwrap_or_else(|| {
            self.next = (self.next + 1) % self.voices.len();
            self.next
        });
        self.voices[slot] = DrumVoice {
            active: true,
            kind,
            t: 0.0,
            phase: 0.0,
            base: base * tune,
            decay: decay * decay_scale,
            velocity: note.velocity,
            hp: 0.0,
            last: 0.0,
        };
    }

    fn release_all(&mut self) {}

    fn kill_all(&mut self) {
        for v in &mut self.voices {
            v.active = false;
        }
    }

    fn render(&mut self, ctx: &Context, params: &[f32], out: &mut Block) {
        let tone = param(params, 2, 50.0) / 100.0;
        let level = db_to_gain(param(params, 3, 0.0)) * 0.28;
        let dt = 1.0 / ctx.sample_rate;
        let hp_coef = 0.55 + 0.4 * tone;
        for v in self.voices.iter_mut().filter(|v| v.active) {
            for i in 0..ctx.len {
                let env = (-v.t / v.decay.max(0.005)).exp();
                let s = match v.kind {
                    DrumKind::Kick | DrumKind::Tom => {
                        let sweep = if v.kind == DrumKind::Kick { 3.0 } else { 1.0 };
                        let freq = v.base * (1.0 + sweep * (-v.t * 30.0).exp());
                        v.phase = (v.phase + freq * dt).fract();
                        let click = if v.t < 0.003 { self.noise.next() * 0.3 * tone } else { 0.0 };
                        ((v.phase * TAU).sin() + click) * env
                    }
                    DrumKind::Snare => {
                        v.phase = (v.phase + v.base * dt).fract();
                        let n = self.noise.next();
                        let body = (v.phase * TAU).sin() * (-v.t * 30.0).exp();
                        (body * 0.5 + n * (0.4 + 0.4 * tone)) * env
                    }
                    DrumKind::ClosedHat | DrumKind::OpenHat | DrumKind::Cymbal => {
                        let n = self.noise.next();
                        v.hp = hp_coef * (v.hp + n - v.last);
                        v.last = n;
                        v.hp * env * 0.6
                    }
                    DrumKind::Blip => {
                        v.phase = (v.phase + v.base * dt).fract();
                        (v.phase * TAU).sin() * env * 0.5
                    }
                };
                let s = s * v.velocity * level;
                out.l[i] += s;
                out.r[i] += s;
                v.t += dt;
            }
            if v.t > v.decay * 8.0 + 0.01 {
                v.active = false;
            }
        }
    }
}

pub struct Transpose;

impl NoteEffect for Transpose {
    fn process(&mut self, _ctx: &Context, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        let shift = param(params, 0, 0.0).round() as i32;
        for n in input.as_slice() {
            output.push(NoteOn {
                pitch: (n.pitch as i32 + shift).clamp(0, 127) as u8,
                ..*n
            });
        }
    }

    fn reset(&mut self) {}
}

#[derive(Default)]
pub struct Arpeggiator {
    held: NoteBuffer,
    step: u64,
}

impl NoteEffect for Arpeggiator {
    fn process(&mut self, ctx: &Context, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        let rate = 2f32.powf(param(params, 0, 16.0).log2().round()).clamp(1.0, 32.0) as f64;
        let gate = (param(params, 1, 50.0) / 100.0).clamp(0.05, 1.0) as f64;
        let octaves = param(params, 2, 1.0).round().clamp(1.0, 4.0) as usize;
        let step_len = 4.0 / rate;

        let mut i = 0;
        while i < self.held.len {
            if self.held.notes[i].end <= ctx.beat {
                self.held.notes[i] = self.held.notes[self.held.len - 1];
                self.held.len -= 1;
            } else {
                i += 1;
            }
        }
        for n in input.as_slice() {
            if n.is_off() {
                if let Some(j) = self.held.as_slice().iter().position(|h| h.pitch == n.pitch && h.end.is_infinite()) {
                    self.held.notes[j] = self.held.notes[self.held.len - 1];
                    self.held.len -= 1;
                }
            } else if !self.held.as_slice().iter().any(|h| h.pitch == n.pitch) {
                self.held.push(*n);
            }
        }
        if self.held.len == 0 {
            return;
        }
        self.held.as_mut_slice().sort_unstable_by_key(|n| n.pitch);

        let end = ctx.beat + ctx.len as f64 * ctx.beats_per_sample;
        let mut t = (ctx.beat / step_len).ceil() * step_len;
        while t < end {
            let count = self.held.len * octaves;
            let index = (self.step as usize) % count;
            let note = self.held.notes[index % self.held.len];
            let octave = (index / self.held.len) as i32;
            output.push(NoteOn {
                pitch: (note.pitch as i32 + octave * 12).clamp(0, 127) as u8,
                velocity: note.velocity,
                beat: t,
                end: t + step_len * gate,
            });
            self.step += 1;
            t += step_len;
        }
    }

    fn reset(&mut self) {
        self.held.clear();
        self.step = 0;
    }

    fn release_timed(&mut self) {
        let live: Vec<NoteOn> = self.held.as_slice().iter().filter(|n| n.end.is_infinite()).copied().collect();
        self.held.clear();
        for n in live {
            self.held.push(n);
        }
    }
}

struct Pending {
    remaining: f64,
    note: NoteOn,
    length: f64,
    age: f64,
}

pub struct Quantize {
    pending: Vec<Pending>,
    sounding: [Option<f64>; 128],
}

impl Quantize {
    pub fn new() -> Self {
        Self { pending: Vec::with_capacity(512), sounding: [None; 128] }
    }

    fn push(&mut self, entry: Pending) {
        if self.pending.len() < self.pending.capacity() {
            self.pending.push(entry);
        }
    }
}

fn swung(index: f64, grid: f64, swing: f64) -> f64 {
    index * grid + if index.rem_euclid(2.0) == 1.0 { swing * grid / 3.0 } else { 0.0 }
}

pub fn snap_time(t: f64, grid: f64, swing: f64) -> f64 {
    let k = (t / grid).round();
    [k - 1.0, k, k + 1.0]
        .into_iter()
        .map(|i| swung(i, grid, swing))
        .min_by(|a, b| (a - t).abs().total_cmp(&(b - t).abs()))
        .unwrap_or(t)
}

pub fn snap_length(length: f64, grid: f64, amount: f64) -> f64 {
    let snapped = (length / grid).round().max(1.0) * grid;
    length + (snapped - length) * amount
}

impl NoteEffect for Quantize {
    fn process(&mut self, ctx: &Context, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        let grid = crate::model::quantize_grid(param(params, 0, 4.0));
        let amount = (param(params, 1, 100.0) / 100.0).clamp(0.0, 1.0) as f64;
        let swing = ctx.swing;
        let length = (param(params, 2, 0.0) / 100.0).clamp(0.0, 1.0) as f64;
        let slice = ctx.len as f64 * ctx.beats_per_sample;

        for n in input.as_slice() {
            if n.is_off() {
                if let Some(on) = self.pending.iter().rev().find(|p| p.note.pitch == n.pitch && p.length.is_infinite() && !p.note.is_off()) {
                    let held = if length > 0.0 { snap_length(on.age, grid, length) } else { on.age };
                    let remaining = on.remaining + held;
                    self.push(Pending { remaining, note: *n, length: 0.0, age: 0.0 });
                } else if let Some(held) = self.sounding[n.pitch as usize].take() {
                    let delay = if length > 0.0 { (snap_length(held, grid, length) - held).max(0.0) } else { 0.0 };
                    self.push(Pending { remaining: delay, note: *n, length: 0.0, age: 0.0 });
                } else {
                    output.push(*n);
                }
                continue;
            }
            let at = n.beat.max(ctx.beat);
            let target = at + (snap_time(at, grid, swing) - at) * amount;
            let mut len = n.end - at;
            if len.is_finite() && length > 0.0 {
                len = snap_length(len, grid, length);
            }
            self.push(Pending { remaining: target - ctx.beat, note: *n, length: len, age: 0.0 });
        }

        let sounding = &mut self.sounding;
        for held in sounding.iter_mut().flatten() {
            *held += slice;
        }
        self.pending.retain_mut(|p| {
            if p.remaining < slice {
                let beat = ctx.beat + p.remaining.max(0.0);
                if p.note.is_off() {
                    output.push(p.note);
                    return false;
                }
                let end = if p.length.is_finite() { beat + p.length.max(1e-3) } else { f64::INFINITY };
                if end.is_infinite() {
                    sounding[p.note.pitch as usize] = Some(ctx.beat + slice - beat);
                }
                output.push(NoteOn { beat, end, ..p.note });
                false
            } else {
                p.remaining -= slice;
                p.age += slice;
                true
            }
        });
    }

    fn reset(&mut self) {
        self.pending.clear();
        self.sounding = [None; 128];
    }

    fn release_timed(&mut self) {}

    fn lookahead(&self, params: &[f32]) -> f64 {
        if param(params, 1, 100.0) > 0.0 { crate::model::quantize_grid(param(params, 0, 4.0)) } else { 0.0 }
    }
}

pub fn snap_to_scale(pitch: u8, mask: u16, mode: usize) -> Option<u8> {
    let inside = |p: i32| (0..=127).contains(&p) && mask & 1 << (p % 12) != 0;
    let p = pitch as i32;
    if mask == 0 || inside(p) {
        return Some(pitch);
    }
    let up = (1..12).map(|d| p + d).find(|q| inside(*q));
    let down = (1..12).map(|d| p - d).find(|q| inside(*q));
    let chosen = match mode {
        0 => match (up, down) {
            (Some(u), Some(d)) => Some(if u - p < p - d { u } else { d }),
            (u, d) => u.or(d),
        },
        1 => up.or(down),
        2 => down.or(up),
        _ => None,
    };
    chosen.map(|q| q as u8)
}

pub struct KeyFilter {
    mapped: [Option<u8>; 128],
    count: [u8; 128],
}

impl Default for KeyFilter {
    fn default() -> Self {
        Self { mapped: [None; 128], count: [0; 128] }
    }
}

impl NoteEffect for KeyFilter {
    fn process(&mut self, ctx: &Context, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        let mode = param(params, 0, 0.0).round().max(0.0) as usize;
        for n in input.as_slice() {
            if n.is_off() {
                let Some(out) = self.mapped[n.pitch as usize].take() else {
                    output.push(NoteOn { pitch: snap_to_scale(n.pitch, ctx.scale, mode).unwrap_or(n.pitch), ..*n });
                    continue;
                };
                let count = &mut self.count[out as usize];
                *count = count.saturating_sub(1);
                if *count == 0 {
                    output.push(NoteOn { pitch: out, ..*n });
                }
                continue;
            }
            let Some(out) = snap_to_scale(n.pitch, ctx.scale, mode) else { continue };
            if n.end.is_infinite() {
                if self.mapped[n.pitch as usize].is_some() {
                    continue;
                }
                self.mapped[n.pitch as usize] = Some(out);
                let count = &mut self.count[out as usize];
                *count += 1;
                if *count > 1 {
                    continue;
                }
            }
            output.push(NoteOn { pitch: out, ..*n });
        }
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn release_timed(&mut self) {}
}

#[derive(Default, Clone, Copy)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: [f32; 2],
    z2: [f32; 2],
}

impl Biquad {
    fn set(&mut self, b0: f32, b1: f32, b2: f32, a0: f32, a1: f32, a2: f32) {
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    fn low_shelf(&mut self, freq: f32, gain_db: f32, sr: f32) {
        let a = 10f32.powf(gain_db / 40.0);
        let w = TAU * freq / sr;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / 2.0 * 2f32.sqrt();
        let sa = 2.0 * a.sqrt() * alpha;
        self.set(
            a * ((a + 1.0) - (a - 1.0) * cos + sa),
            2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
            a * ((a + 1.0) - (a - 1.0) * cos - sa),
            (a + 1.0) + (a - 1.0) * cos + sa,
            -2.0 * ((a - 1.0) + (a + 1.0) * cos),
            (a + 1.0) + (a - 1.0) * cos - sa,
        );
    }

    fn high_shelf(&mut self, freq: f32, gain_db: f32, sr: f32) {
        let a = 10f32.powf(gain_db / 40.0);
        let w = TAU * freq / sr;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / 2.0 * 2f32.sqrt();
        let sa = 2.0 * a.sqrt() * alpha;
        self.set(
            a * ((a + 1.0) + (a - 1.0) * cos + sa),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
            a * ((a + 1.0) + (a - 1.0) * cos - sa),
            (a + 1.0) - (a - 1.0) * cos + sa,
            2.0 * ((a - 1.0) - (a + 1.0) * cos),
            (a + 1.0) - (a - 1.0) * cos - sa,
        );
    }

    fn peak(&mut self, freq: f32, gain_db: f32, q: f32, sr: f32) {
        let a = 10f32.powf(gain_db / 40.0);
        let w = TAU * freq / sr;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * q);
        self.set(
            1.0 + alpha * a,
            -2.0 * cos,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cos,
            1.0 - alpha / a,
        );
    }

    fn run(&mut self, x: f32, ch: usize) -> f32 {
        let y = self.b0 * x + self.z1[ch];
        self.z1[ch] = self.b1 * x - self.a1 * y + self.z2[ch];
        self.z2[ch] = self.b2 * x - self.a2 * y;
        y
    }
}

pub struct Eq {
    sample_rate: f32,
    bands: [Biquad; 3],
    gains: [f32; 3],
}

impl Eq {
    fn new(sample_rate: f32) -> Self {
        let mut eq = Self {
            sample_rate,
            bands: [Biquad::default(); 3],
            gains: [f32::NAN; 3],
        };
        eq.update([0.0; 3]);
        eq
    }

    fn update(&mut self, gains: [f32; 3]) {
        if gains == self.gains {
            return;
        }
        self.gains = gains;
        let sr = self.sample_rate;
        self.bands[0].low_shelf(150.0, gains[0], sr);
        self.bands[1].peak(1000.0, gains[1], 0.7, sr);
        self.bands[2].high_shelf(6000.0, gains[2], sr);
    }
}

impl Effect for Eq {
    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        self.update([param(params, 0, 0.0), param(params, 1, 0.0), param(params, 2, 0.0)]);
        let out = db_to_gain(param(params, 3, 0.0));
        for i in 0..ctx.len {
            let (mut l, mut r) = (buf.l[i], buf.r[i]);
            for band in &mut self.bands {
                l = band.run(l, 0);
                r = band.run(r, 1);
            }
            buf.l[i] = l * out;
            buf.r[i] = r * out;
        }
    }
}

pub struct Compressor {
    env: f32,
}

impl Compressor {
    fn new() -> Self {
        Self { env: 0.0 }
    }
}

impl Effect for Compressor {
    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let threshold = param(params, 0, -12.0);
        let ratio = param(params, 1, 4.0).max(1.0);
        let attack = (-1.0 / (param(params, 2, 10.0) / 1000.0 * ctx.sample_rate).max(1.0)).exp();
        let release = (-1.0 / (param(params, 3, 100.0) / 1000.0 * ctx.sample_rate).max(1.0)).exp();
        let makeup = param(params, 4, 0.0);
        for i in 0..ctx.len {
            let level = buf.l[i].abs().max(buf.r[i].abs());
            let coef = if level > self.env { attack } else { release };
            self.env = level + coef * (self.env - level);
            let env_db = 20.0 * self.env.max(1e-6).log10();
            let over = (env_db - threshold).max(0.0);
            let gain = db_to_gain(-over * (1.0 - 1.0 / ratio) + makeup);
            buf.l[i] *= gain;
            buf.r[i] *= gain;
        }
    }
}

pub struct Delay {
    buffer: [Vec<f32>; 2],
    write: usize,
    time: f32,
}

impl Delay {
    fn new(sample_rate: f32) -> Self {
        let len = (sample_rate * 2.1) as usize + 4;
        Self {
            buffer: [vec![0.0; len], vec![0.0; len]],
            write: 0,
            time: -1.0,
        }
    }
}

impl Effect for Delay {
    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let len = self.buffer[0].len();
        let target = (param(params, 0, 375.0) / 1000.0 * ctx.sample_rate).clamp(1.0, (len - 3) as f32);
        if self.time < 0.0 {
            self.time = target;
        }
        let feedback = (param(params, 1, 35.0) / 100.0).clamp(0.0, 0.98);
        let mix = (param(params, 2, 25.0) / 100.0).clamp(0.0, 1.0);
        for i in 0..ctx.len {
            self.time += (target - self.time) * 0.001;
            let read = self.write as f32 - self.time + len as f32;
            let index = read as usize;
            let frac = read.fract();
            for (ch, x) in [&mut buf.l[i], &mut buf.r[i]].into_iter().enumerate() {
                let line = &mut self.buffer[ch];
                let a = line[index % len];
                let b = line[(index + 1) % len];
                let wet = a + (b - a) * frac;
                line[self.write] = *x + wet * feedback;
                *x = *x * (1.0 - mix) + wet * mix;
            }
            self.write = (self.write + 1) % len;
        }
    }
}

struct Comb {
    buffer: Vec<f32>,
    index: usize,
    store: f32,
}

impl Comb {
    fn run(&mut self, x: f32, len: usize, feedback: f32, damp: f32) -> f32 {
        let len = len.clamp(1, self.buffer.len());
        if self.index >= len {
            self.index = 0;
        }
        let out = self.buffer[self.index];
        self.store = out * (1.0 - damp) + self.store * damp;
        self.buffer[self.index] = x + self.store * feedback;
        self.index += 1;
        out
    }
}

struct Allpass {
    buffer: Vec<f32>,
    index: usize,
}

impl Allpass {
    fn run(&mut self, x: f32) -> f32 {
        let delayed = self.buffer[self.index];
        let out = delayed - x;
        self.buffer[self.index] = x + delayed * 0.5;
        self.index = (self.index + 1) % self.buffer.len();
        out
    }
}

pub struct Reverb {
    sample_rate: f32,
    combs: [Vec<Comb>; 2],
    allpasses: [Vec<Allpass>; 2],
}

const COMB_TUNING: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALLPASS_TUNING: [usize; 4] = [556, 441, 341, 225];

impl Reverb {
    fn new(sample_rate: f32) -> Self {
        let scale = sample_rate / 44100.0;
        let make = |spread: usize| {
            (
                COMB_TUNING
                    .iter()
                    .map(|t| Comb {
                        buffer: vec![0.0; (((t + spread) as f32) * scale * 1.5) as usize + 1],
                        index: 0,
                        store: 0.0,
                    })
                    .collect(),
                ALLPASS_TUNING
                    .iter()
                    .map(|t| Allpass {
                        buffer: vec![0.0; (((t + spread) as f32) * scale) as usize + 1],
                        index: 0,
                    })
                    .collect(),
            )
        };
        let (cl, al) = make(0);
        let (cr, ar) = make(23);
        Self {
            sample_rate,
            combs: [cl, cr],
            allpasses: [al, ar],
        }
    }
}

impl Effect for Reverb {
    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let size = 0.5 + param(params, 0, 50.0) / 100.0;
        let decay = param(params, 1, 2.5).max(0.05);
        let damp = param(params, 2, 40.0) / 100.0 * 0.6;
        let mix = (param(params, 3, 20.0) / 100.0).clamp(0.0, 1.0);
        let scale = self.sample_rate / 44100.0;
        for (ch, (combs, allpasses)) in self.combs.iter_mut().zip(self.allpasses.iter_mut()).enumerate() {
            let spread = if ch == 0 { 0 } else { 23 };
            let mut settings = [(0usize, 0f32); 8];
            for (i, t) in COMB_TUNING.iter().enumerate() {
                let len = ((t + spread) as f32 * scale * size) as usize;
                let feedback = 10f32.powf(-3.0 * len as f32 / (decay * self.sample_rate)).min(0.98);
                settings[i] = (len, feedback);
            }
            let data = if ch == 0 { &mut buf.l } else { &mut buf.r };
            for x in data.iter_mut().take(ctx.len) {
                let input = *x * 0.015;
                let mut wet = 0.0;
                for (comb, (len, fb)) in combs.iter_mut().zip(settings.iter()) {
                    wet += comb.run(input, *len, *fb, damp);
                }
                for ap in allpasses.iter_mut() {
                    wet = ap.run(wet);
                }
                *x = *x * (1.0 - mix) + wet * mix * 3.0;
            }
        }
    }
}
