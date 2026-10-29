//! The Wind Synth: a bore as a digital waveguide, blown through a reed, across a jet or between the
//! lips (the STK's clarinet, flute and brass, after J. O. Smith and P. Cook). The pressure in the
//! bore runs to its open end and back, losing some of its highs there; at the mouthpiece the breath
//! meets it through something that opens and closes by the difference between them, and that keeps
//! the bore sounding at its note. Its filters are set in Hz and its delays less what they turn the
//! phase by at the note, so it plays in tune and alike at any rate.

use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use super::dsp::{Biquad, Block, Context, Expression, ExpressionKind, Glides, Instrument, NoteOn, Route, Routes, db_to_gain, midi_hz, param, white};
use super::strings::Line;
use crate::audio_data::AudioBuffer;
use crate::model::winds as w;

const VOICES: usize = 8;
/// The most parameters notes' expressions move.
const ROUTES: usize = 64;
const SPARE: usize = 2;
const LOWEST: f64 = 20.0;
const SHORTEST: f64 = 2.5;
const STEAL_FADE: f64 = 0.005;
const SILENT: f64 = 1e-5;
/// How much of each instrument reaches the output, and how much its open end reflects.
const REED_OUT: f64 = 0.35;
const FLUTE_OUT: f64 = 0.14;
/// How far off the edge the flute's jet hits it (straight at it, as the STK's, it sounds only odd
/// harmonics), how sharply the softest and hardest notes swing it, its bore's round trip in periods
/// of the note, and where what it sounds starts to fall away, in harmonics of the note.
const JET_OFFSET: f64 = 0.1;
const FLUTE_DRIVE: (f64, f64) = (3.0, 6.0);
const FLUTE_TRIP: f64 = 1.5;
const FLUTE_TOP: f64 = 2.0;
const BRASS_OUT: f64 = 3.0;
/// The lips' resonance: its Q, and how far a steady push opens them, the same at every note and
/// rate. (The STK's lips are 42 Hz wide at any note with a fixed input gain: two octaves under C4 a
/// steady push opened them sixteen times as far, holding them wide open, and they never spoke.)
/// Damped this much (a Q of 3) they follow the bore: sharper (a Q of 12.5) they rang at their own frequency
/// and beat against it, the note warbling 30 Hz either side (its off-harmonic energy 10 dB under
/// it at C4, more than it above C5).
const LIP_Q: f64 = 3.0;
const LIP_OPEN: f64 = 3.0;
/// Brass played harder: its bell lifting the highs over 1.2 kHz from 6 dB down (barely blown) to
/// 15 dB up (blown as hard as it goes), as the wave steepening in a loud bore brightens it; and
/// louder, by its force to this power.
const BRASSY_AT: f64 = 1200.0;
const BRASSY: (f64, f64) = (-6.0, 15.0);
const LOUDER: f64 = 1.2;

struct Voice {
    active: bool,
    age: u64,
    note: u8,
    velocity: f64,
    end: f64,
    channel: u8,
    bend: f64,
    released: bool,
    stolen: bool,
    fade: f64,
    /// The bore, and the flute's jet across its mouth.
    bore: Line,
    jet: Line,
    /// The open end's loss filter, the lips' resonance, and what holds back an offset.
    end_filter: Biquad,
    lips: Biquad,
    /// Brass's bell: what it radiates better the higher (a first-order highpass at twice the note),
    /// and how much brighter it is blown harder.
    radiate: Biquad,
    brassy: Biquad,
    dc: f64,
    /// How much longer than worked out its bore is, so it plays at its note: learned from its own
    /// period, a player lipping it into tune (a flute's jet and brass lips pull it off by tens of
    /// cents, more the further from the middle). The fundamental it listens to, the last sample of
    /// it, and when it last rose through zero, in samples.
    tuning: f64,
    listen: [Biquad; 3],
    heard: f64,
    rose: f64,
    /// The period before, so one is only believed when the next agrees with it.
    measured: f64,
    /// The breath from 0 to 1, how long it has been blown, and its noise.
    breath: f64,
    t: f64,
    noise: u32,
    level: f64,
}

impl Voice {
    fn new(len: usize) -> Self {
        Self { active: false, age: 0, note: 0, velocity: 0.0, end: 0.0, channel: 0, bend: 0.0, released: false, stolen: false, fade: 1.0, bore: Line::new(len), jet: Line::new(len), end_filter: Biquad::default(), lips: Biquad::default(), radiate: Biquad::default(), brassy: Biquad::default(), dc: 0.0, tuning: 1.0, listen: [Biquad::default(); 3], heard: 0.0, rose: f64::NAN, measured: 0.0, breath: 0.0, t: 0.0, noise: 1, level: 0.0 }
    }
}

pub struct WindSynth {
    rate: f64,
    voices: Vec<Voice>,
    counter: u64,
    /// Each member channel's pitch bend, pressure and timbre.
    channels: [[f64; 3]; 16],
    /// The parameters each note's expressions move (room kept, so taking them allocates nothing).
    routes: Vec<Route>,
    /// Holds back the offset a bore's pressure has.
    dc: f64,
    glides: Glides,
}

impl WindSynth {
    pub fn new(sample_rate: f32) -> Self {
        let rate = sample_rate as f64;
        let len = ((2.0 * rate / LOWEST) as usize + 8).next_power_of_two();
        Self { rate, voices: (0..VOICES + SPARE).map(|_| Voice::new(len)).collect(), counter: 0, channels: [[0.0; 3]; 16], routes: Vec::with_capacity(ROUTES), dc: 0.0, glides: Glides::new() }
    }

    fn start(&mut self, slot: usize, note: NoteOn) {
        let v = &mut self.voices[slot];
        v.bore.clear();
        v.jet.clear();
        (v.active, v.age, v.note, v.velocity, v.end, v.channel) = (true, self.counter, note.pitch, note.velocity as f64, note.end, note.channel);
        v.bend = if note.channel > 0 { self.channels[note.channel as usize & 15][0] } else { 0.0 };
        (v.released, v.stolen, v.fade, v.end_filter, v.lips, v.dc, v.breath, v.t, v.level) = (false, false, 1.0, Biquad::default(), Biquad::default(), 0.0, 0.0, 0.0, 1.0);
        (v.radiate, v.brassy) = (Biquad::default(), Biquad::default());
        (v.tuning, v.listen, v.heard, v.rose, v.measured) = (1.0, [Biquad::default(); 3], 0.0, f64::NAN, 0.0);
        v.noise = super::dsp::note_seed(&note);
    }
}

/// How many samples a one-pole highpass (`x` less a one-pole lowpass of it, `cut` per sample) holds
/// back a frequency `w` radians a sample: less than none, as it leads.
fn highpass_delay(cut: f64, w: f64) -> f64 {
    use rustfft::num_complex::Complex64;
    let z = Complex64::from_polar(1.0, -w);
    let h = (1.0 - cut) * (1.0 - z) / (1.0 - (1.0 - cut) * z);
    -h.arg() / w
}

/// The reed: how far open it is, by the difference in pressure across it (STK's reed table).
fn reed(difference: f64, slope: f64) -> f64 {
    (0.7 + slope * difference).clamp(-1.0, 1.0)
}

/// The jet: how much of it goes into the bore as the bore's sound deflects it, swinging smoothly
/// from one side of the edge to the other, `drive` how sharply. (The STK's jet table, x³ − x,
/// turns back on itself past ±1: a wavefolder, and the flute sounded like a folded sine.)
fn jet(x: f64, drive: f64) -> f64 {
    (drive * x).tanh()
}

impl Instrument for WindSynth {
    fn note_on(&mut self, note: NoteOn, _params: &[f32]) {
        if note.is_off() {
            for v in self.voices.iter_mut().filter(|v| v.active && v.note == note.pitch && v.end.is_infinite()) {
                v.released = true;
            }
            return;
        }
        self.counter += 1;
        if self.voices.iter().filter(|v| v.active && !v.stolen).count() >= VOICES
            && let Some(v) = self.voices.iter_mut().filter(|v| v.active && !v.stolen).min_by_key(|v| v.age)
        {
            (v.stolen, v.fade) = (true, 1.0);
        }
        let slot = self.voices.iter().position(|v| !v.active).unwrap_or_else(|| self.voices.iter().enumerate().filter(|(_, v)| v.stolen).min_by(|a, b| a.1.fade.total_cmp(&b.1.fade)).map_or(0, |(i, _)| i));
        self.start(slot, note);
    }

    fn express(&mut self, routes: &[Route]) {
        self.routes.clear();
        self.routes.extend(routes.iter().take(ROUTES));
    }

    fn expression(&mut self, e: Expression) {
        let (slot, value) = match e.kind {
            ExpressionKind::Pitch => (0, e.value as f64),
            ExpressionKind::Pressure => (1, e.value as f64),
            // Around its middle.
            ExpressionKind::Timbre => (2, e.value as f64 - 0.5),
            _ => return,
        };
        self.channels[e.channel as usize & 15][slot] = value;
        if slot == 0 && e.channel > 0 {
            for v in self.voices.iter_mut().filter(|v| v.active && v.channel == e.channel) {
                v.bend = e.value as f64;
            }
        }
    }

    fn release_all(&mut self) {
        for v in &mut self.voices {
            v.released = true;
        }
    }

    fn release_timed(&mut self) {
        for v in self.voices.iter_mut().filter(|v| v.end.is_finite()) {
            v.released = true;
        }
    }

    fn kill_all(&mut self) {
        for v in &mut self.voices {
            v.active = false;
        }
    }

    fn render(&mut self, ctx: &Context, params: &[f32], _samples: &[Option<Arc<AudioBuffer>>], out: &mut Block) {
        let rate = self.rate;
        let dt = 1.0 / rate;
        let knobs = self.glides.begin(params, ctx.len);
        let kind = param(params, w::INSTRUMENT, 0.0).round() as usize;
        let routes = Routes::new(&self.routes);
        let bps = if ctx.playing { ctx.beats_per_sample } else { 0.0 };
        let global = self.channels[0];
        let mut mix = [0f64; super::dsp::SLICE];
        for v in self.voices.iter_mut().filter(|v| v.active) {
            let channel = self.channels[v.channel as usize & 15];
            let pressure = (channel[1] + global[1]).clamp(0.0, 1.0);
            let mut i = 0;
            while i < ctx.len {
                let n = (ctx.len - i).min(16);
                // Each setting for this note, moved by its expressions.
                let shift = routes.note(pressure, (channel[2] + global[2]) * 2.0, v.bend + global[0]);
                let p = |index: usize, fallback: f64| shift.value(index, param(params, index, fallback));
                let blow = (p(w::BREATH, 70.0) / 100.0).clamp(0.0, 1.0);
                let embouchure = (p(w::EMBOUCHURE, 50.0) / 100.0).clamp(0.0, 1.0);
                let tone = (p(w::TONE, 50.0) / 100.0).clamp(0.0, 1.0);
                let hiss = p(w::NOISE, 15.0) / 100.0;
                let attack = p(w::ATTACK, 40.0).max(0.5) / 1000.0;
                let release = p(w::RELEASE, 120.0).max(1.0) / 1000.0;
                let vibrato = p(w::VIBRATO, 0.0) / 100.0;
                let vibrato_rate = p(w::VIBRATO_RATE, 5.0);
                let tune = p(w::TUNE, 0.0);
                let sensitivity = p(w::VELOCITY, 70.0) / 100.0;
                // A note's pressure blows harder, besides what it is mapped to.
                let gain = (1.0 - sensitivity + sensitivity * v.velocity) * (0.75 + 0.5 * pressure);
                // The open end keeps more of the highs the brighter the tone: from 1.5 to 10 kHz.
                let end_cutoff = 1500.0 * (10000.0f64 / 1500.0).powf(tone);
                if ctx.beat + i as f64 * bps >= v.end {
                    v.released = true;
                }
                let freq = midi_hz(v.note as f64 + tune + v.bend + global[0]).clamp(LOWEST, rate * 0.2);
                v.end_filter.lowpass_q(end_cutoff.min(rate * 0.45), std::f64::consts::FRAC_1_SQRT_2, rate);
                let (_, turned) = v.end_filter.at(freq, rate);
                // The bore's round trip, less what its open end's filter holds back: a reed's half
                // the note's period (the bore closed at the reed, its odd harmonics), a flute's one
                // and a half (overblown, as the STK has it), brass's two (the lips sound its second
                // mode).
                let trip = match kind {
                    w::REED => rate / (2.0 * freq),
                    w::FLUTE => FLUTE_TRIP * rate / freq,
                    _ => 2.0 * rate / freq,
                };
                // Brass has no end filter in its loop (the lips do its filtering); the flute and brass block an
                // offset in the loop, which leads the phase at the bore's lowest note.
                let lowest = rate / trip;
                let blocked = match kind {
                    w::FLUTE => highpass_delay(1.0 - (-TAU * 10.0 / rate).exp(), TAU * lowest / rate),
                    w::BRASS => highpass_delay(1.0 - (-TAU * 70.0 / rate).exp(), TAU * lowest / rate),
                    _ => 0.0,
                };
                let bore = ((trip - blocked - if kind == w::BRASS { 0.0 } else { turned }) * v.tuning).max(SHORTEST);
                // Its fundamental alone, to time its period by: brass's next harmonics are louder
                // than it, and its bore's mode an octave down is there too.
                v.listen[0].highpass(freq * 0.6, rate);
                v.listen[1].lowpass_q(freq * 1.15, std::f64::consts::FRAC_1_SQRT_2, rate);
                v.listen[2].lowpass_q(freq * 1.15, std::f64::consts::FRAC_1_SQRT_2, rate);
                let period = rate / freq;
                let jet_delay = (bore * (0.08 + 0.48 * embouchure)).max(SHORTEST);
                if kind == w::FLUTE {
                    // What it sounds falls away past its second harmonic, as a flute's does.
                    v.radiate.lowpass_q(freq * FLUTE_TOP, std::f64::consts::FRAC_1_SQRT_2, rate);
                }
                if kind == w::BRASS {
                    // The lips' resonance at the note, a little sharp or flat by their tension, and
                    // moved with the bore as it is tuned (they pull the note more than it does).
                    let lip = freq * 2f64.powf((embouchure - 0.5) * 0.5) / v.tuning;
                    let (radius, theta) = ((-PI * lip / (LIP_Q * rate)).exp(), TAU * lip / rate);
                    v.lips.resonator(lip, radius, LIP_OPEN * (1.0 - 2.0 * radius * theta.cos() + radius * radius), rate);
                    // The bell: rising 6 dB an octave to twice the note, then flat; and a shelf
                    // over 1.2 kHz as bright as it is blown hard.
                    v.radiate.analog([0.0, 1.0, 0.0], [0.0, 1.0, 1.0], 2.0 * freq, rate);
                    // As hard as it is blown, a full note with no pressure on it all of it.
                    let force = (blow * gain / 0.75).clamp(0.0, 1.0);
                    let shelf = 10f64.powf((BRASSY.0 + (BRASSY.1 - BRASSY.0) * force * force) / 20.0);
                    v.brassy.analog([0.0, shelf, 1.0], [0.0, 1.0, 1.0], BRASSY_AT, rate);
                }
                // Let go, the bore itself dies away over the Release, whatever its ends keep: as
                // much lost each trip through it (and through the jet) as that trip takes.
                let damp = |trip: f64| if v.released { 10f64.powf(-3.0 * trip * dt / release) } else { 1.0 };
                let (damp, jet_damp) = (damp(bore), damp(jet_delay));
                for sample in &mut mix[i..i + n] {
                    v.breath = if v.released { (v.breath - dt / release).max(0.0) } else { (v.breath + dt / attack).min(1.0) };
                    let swell = 1.0 + vibrato * 0.1 * (TAU * vibrato_rate * v.t).sin() + hiss * 0.2 * white(&mut v.noise);
                    let back = v.bore.read(bore);
                    let y = match kind {
                        w::REED => {
                            // Blown from 0.5 (barely speaking) to 0.9.
                            let breath = (0.5 + 0.4 * blow * gain) * v.breath * swell;
                            let difference = -0.95 * v.end_filter.run(back, 0) - breath;
                            v.bore.write((breath + difference * reed(difference, -0.44 + 0.26 * embouchure)) * damp);
                            back * REED_OUT
                        }
                        w::FLUTE => {
                            // Blown harder, the jet carries more air and swings more sharply.
                            let force = (blow * gain / 0.75).clamp(0.0, 1.0);
                            let drive = FLUTE_DRIVE.0 + (FLUTE_DRIVE.1 - FLUTE_DRIVE.0) * force;
                            let breath = v.breath * swell;
                            let reflected = -v.end_filter.run(back, 0);
                            v.dc += (reflected - v.dc) * (1.0 - (-TAU * 10.0 / rate).exp());
                            let reflected = reflected - v.dc;
                            // What deflects the jet reaches the edge a moment later.
                            v.jet.write(-0.5 * reflected * jet_damp);
                            let pushed = breath * jet(v.jet.read(jet_delay) + JET_OFFSET, drive) + 0.5 * reflected;
                            v.bore.write(pushed * damp);
                            v.radiate.run(back, 0) * FLUTE_OUT * (0.35 + 0.65 * force)
                        }
                        _ => {
                            // The bell keeps 0.85 of what reaches it, the lips doing the filtering.
                            let mouth = 0.3 * (0.5 + 0.5 * blow * gain) * v.breath * swell;
                            let returning = 0.85 * back;
                            let opening = v.lips.run(mouth - returning, 0).powi(2).min(1.0);
                            let into = opening * mouth + (1.0 - opening) * returning;
                            // The mouth's steady pressure kept out of the bore, below 70 Hz (STK's).
                            v.dc += (into - v.dc) * (1.0 - (-TAU * 70.0 / rate).exp());
                            v.bore.write((into - v.dc) * damp);
                            // What leaves the bell, as bright as the tone: outside the loop, so it
                            // doesn't move the note.
                            let force = (blow * gain / 0.75).clamp(0.0, 1.0);
                            let bell = v.brassy.run(v.radiate.run(v.end_filter.run(back, 0), 0), 0);
                            bell * BRASS_OUT * force.powf(LOUDER)
                        }
                    };
                    let fade = if v.stolen {
                        v.fade = (v.fade - dt / STEAL_FADE).max(0.0);
                        v.fade
                    } else {
                        1.0
                    };
                    *sample += y * fade;
                    v.level = y.abs().max(v.level * (1.0 - dt / 0.05));
                    // Each time its fundamental rises through zero, the bore goes a tenth of the way
                    // to the length that would have made that period its note's.
                    // The bore itself, before any bell takes its fundamental down.
                    let heard = v.listen.iter_mut().fold(back, |x, f| f.run(x, 0));
                    let now = v.t * rate;
                    if v.heard < 0.0 && heard >= 0.0 {
                        let rose = now - 1.0 + v.heard / (v.heard - heard);
                        let measured = rose - v.rose;
                        if !v.released && back.abs().max(v.level) > 1e-3 && (0.75 * period..1.33 * period).contains(&measured) && (measured / v.measured - 1.0).abs() < 0.05 {
                            v.tuning = (v.tuning * (period / measured).powf(0.1)).clamp(0.8, 1.25);
                        }
                        (v.rose, v.measured) = (rose, measured);
                    }
                    v.heard = heard;
                    v.t += dt;
                }
                i += n;
            }
            if (v.released && v.breath <= 0.0 && v.level < SILENT) || (v.stolen && v.fade <= 0.0) {
                v.active = false;
            }
        }
        for (j, x) in mix.iter().take(ctx.len).enumerate() {
            // The bore's mean pressure isn't heard: below 10 Hz goes.
            self.dc += (x - self.dc) * (1.0 - (-TAU * 10.0 / rate).exp());
            let y = (x - self.dc) * db_to_gain(knobs.at(w::VOLUME, j, 0.0));
            out.l[j] += y as f32;
            out.r[j] += y as f32;
        }
    }
}

/// One note at C3 blown for a second and let go, `seconds` long at `rate`, both sides: for the
/// editor to draw.
pub fn preview(params: &[f32], seconds: f32, rate: f32) -> (Vec<f32>, Vec<f32>) {
    let mut synth = WindSynth::new(rate);
    synth.note_on(NoteOn::held(60, 1.0), params);
    let (mut l, mut r) = (Vec::new(), Vec::new());
    let slice = super::dsp::SLICE;
    for frame in 0..(seconds * rate / slice as f32).ceil() as u64 {
        if frame as f32 * slice as f32 / rate >= 1.0 {
            synth.note_on(NoteOn::off(60), params);
        }
        let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: slice, tempo: 120.0, playing: true, frame: frame * slice as u64, scale: 0, swing: Default::default(), oversample: 4 };
        let mut block = Block::default();
        synth.render(&ctx, params, &[], &mut block);
        l.extend_from_slice(&block.l);
        r.extend_from_slice(&block.r);
    }
    (l, r)
}

/// How long the editor draws a note for: blown a second, then let go.
pub fn length(params: &[f32]) -> f32 {
    1.0 + (param(params, w::RELEASE, 120.0) / 1000.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustfft::FftPlanner;
    use rustfft::num_complex::Complex;

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut d = crate::model::Device::create("Wind Synth", crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    fn play(params: &[f32], note: u8, rate: f32, seconds: f32, release: f32) -> Vec<f32> {
        let mut synth = WindSynth::new(rate);
        synth.note_on(NoteOn::held(note, 1.0), params);
        let mut out = Vec::new();
        let slice = super::super::dsp::SLICE;
        for frame in 0..(seconds * rate / slice as f32) as u64 {
            if frame as f32 * slice as f32 / rate >= release {
                synth.note_on(NoteOn::off(note), params);
            }
            let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: slice, tempo: 120.0, playing: true, frame: frame * slice as u64, scale: 0, swing: Default::default(), oversample: 4 };
            let mut block = Block::default();
            synth.render(&ctx, params, &[], &mut block);
            out.extend_from_slice(&block.l);
        }
        out
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    /// The strongest frequency in `x` between half and twice `near`, refined between bins.
    fn frequency(x: &[f32], near: f64, rate: f64) -> f64 {
        let n = x.len().next_power_of_two() / 2;
        let mut s: Vec<Complex<f64>> = x[..n].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        let bin = rate / n as f64;
        let k = ((near * 0.7 / bin) as usize..(near * 1.4 / bin) as usize).max_by(|a, b| s[*a].norm().total_cmp(&s[*b].norm())).unwrap();
        let (l, c, r) = (s[k - 1].norm().ln(), s[k].norm().ln(), s[k + 1].norm().ln());
        (k as f64 + 0.5 * (l - r) / (l - 2.0 * c + r)) * bin
    }

    #[test]
    fn each_instrument_speaks_in_tune_holds_and_stops() {
        for (kind, name) in w::INSTRUMENTS.iter().enumerate() {
            let params = values(&[(w::INSTRUMENT, kind as f32), (w::NOISE, 0.0)]);
            for rate in [48000.0f32, 96000.0] {
                for note in [48u8, 60, 72] {
                    let x = play(&params, note, rate, 2.0, 1.2);
                    let at = |a: f32, b: f32| rms(&x[(a * rate) as usize..(b * rate) as usize]);
                    assert!(at(0.6, 0.8) > 0.02, "{name} {note} at {rate} speaks: {}", at(0.6, 0.8));
                    assert!((at(0.9, 1.1) / at(0.6, 0.8) - 1.0).abs() < 0.25, "{name} {note} holds: {} then {}", at(0.6, 0.8), at(0.9, 1.1));
                    assert!(at(1.7, 2.0) < 1e-3 * at(0.6, 0.8), "{name} {note} stops once let go: {}", at(1.7, 2.0));
                    let want = midi_hz(note as f64);
                    let got = frequency(&x[(0.4 * rate) as usize..(1.15 * rate) as usize], want, rate as f64);
                    let cents = 1200.0 * (got / want).log2();
                    assert!(cents.abs() < 10.0, "{name} {note} at {rate}: {cents:.1} cents off ({got:.2} Hz)");
                    assert!(x.iter().all(|v| v.is_finite() && v.abs() < 1.0), "{name} {note} stays under full scale");
                }
            }
        }
    }

    #[test]
    fn the_presets_speak_and_stay_under_full_scale() {
        let presets = crate::presets::built_in("Wind Synth");
        assert!(presets.len() >= 8, "{}", presets.len());
        for preset in presets {
            let mut device = crate::model::Device::create("Wind Synth", crate::model::Uid(1)).unwrap();
            preset.apply(&mut device);
            let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
            for note in [48u8, 60, 72] {
                let x = play(&params, note, 48000.0, 1.5, 1.0);
                let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
                let level = rms(&x[24000..48000]);
                assert!(peak < 1.0 && level > 0.02, "{} at {note}: peak {peak}, {level}", preset.name);
            }
        }
    }


    #[test]
    fn a_notes_timbre_moves_what_it_maps_for_that_note_alone() {
        use crate::model::ModSource;
        let device = crate::model::Device::create("Wind Synth", crate::model::Uid(1)).unwrap();
        // Timbre at its top takes a note up an octave (Tune's range is four).
        let routes = [Route { param: w::TUNE, source: ModSource::Timbre, amount: 0.25, scale: device.params[w::TUNE].scale() }];
        let params = values(&[(w::NOISE, 0.0)]);
        let note = |timbre: f32| {
            let mut synth = WindSynth::new(48000.0);
            synth.express(&routes);
            synth.note_on(NoteOn::held(57, 1.0).on_channel(2), &params);
            synth.expression(Expression { channel: 2, kind: ExpressionKind::Timbre, value: timbre });
            let mut out = Vec::new();
            for frame in 0..(1.2 * 48000.0 / 64.0) as u64 {
                let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: frame * 64, scale: 0, swing: Default::default(), oversample: 4 };
                let mut block = Block::default();
                synth.render(&ctx, &params, &[], &mut block);
                out.extend_from_slice(&block.l);
            }
            out
        };
        let (up, middle) = (note(1.0), note(0.5));
        let hz = |x: &[f32], near: f64| frequency(&x[(0.4 * 48000.0) as usize..], near, 48000.0);
        assert!((hz(&middle, 220.0) - 220.0).abs() < 2.0, "in the middle it stays: {}", hz(&middle, 220.0));
        assert!((hz(&up, 440.0) - 440.0).abs() < 4.0, "at the top an octave up: {}", hz(&up, 440.0));
    }

    #[test]
    fn brass_blown_harder_is_louder_and_brighter() {
        use rustfft::FftPlanner;
        use rustfft::num_complex::Complex;
        let preset = crate::presets::built_in("Wind Synth").into_iter().find(|p| p.name == "Trumpet").unwrap();
        let mut device = crate::model::Device::create("Wind Synth", crate::model::Uid(1)).unwrap();
        preset.apply(&mut device);
        let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
        let blown = |velocity: f32| {
            let mut synth = WindSynth::new(48000.0);
            synth.note_on(NoteOn::held(60, velocity), &params);
            let mut out = Vec::new();
            for frame in 0..(48000 / 64) as u64 {
                let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: 64, tempo: 120.0, playing: true, frame: frame * 64, scale: 0, swing: Default::default(), oversample: 4 };
                let mut block = Block::default();
                synth.render(&ctx, &params, &[], &mut block);
                out.extend_from_slice(&block.l);
            }
            let x = out[16384..32768].to_vec();
            let n = x.len();
            let mut s: Vec<Complex<f64>> = x.iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()), 0.0)).collect();
            FftPlanner::new().plan_fft_forward(n).process(&mut s);
            let (w, t) = s[1..n / 2].iter().enumerate().fold((0.0, 0.0), |(w, t), (k, c)| (w + c.norm_sqr() * (k + 1) as f64, t + c.norm_sqr()));
            (rms(&x), w / t * 48000.0 / n as f64)
        };
        let ((soft, dull), (loud, bright)) = (blown(0.3), blown(1.0));
        // It was 1.6 dB louder and 10% brighter.
        assert!(20.0 * (loud / soft).log10() > 9.0, "{:.1} dB louder", 20.0 * (loud / soft).log10());
        assert!(bright > 1.3 * dull, "{bright:.0} Hz against {dull:.0} Hz");
    }

    #[test]
    fn a_flute_is_round_not_a_square_buzz() {
        use rustfft::FftPlanner;
        use rustfft::num_complex::Complex;
        for note in [48u8, 60, 72] {
            let x = play(&values(&[(w::INSTRUMENT, 1.0), (w::NOISE, 0.0)]), note, 48000.0, 1.0, 9.0);
            let n = 16384;
            let mut s: Vec<Complex<f64>> = x[16384..16384 + n].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()), 0.0)).collect();
            FftPlanner::new().plan_fft_forward(n).process(&mut s);
            let level = |h: f64| {
                let k = (h * midi_hz(note as f64) * n as f64 / 48000.0).round() as usize;
                20.0 * s[k - 2..=k + 2].iter().map(|c| c.norm()).fold(0.0, f64::max).log10()
            };
            // A jet clipped straight at the edge sounded a square wave's: 10, 16 and 21 dB under.
            let (third, fifth) = (level(3.0) - level(1.0), level(5.0) - level(1.0));
            assert!(third < -15.0 && fifth < -28.0, "{note}: the third {third:.1} dB, the fifth {fifth:.1} dB under the note");
        }
    }

    #[test]
    fn flute_and_brass_hold_their_note_without_warbling() {
        // Brass's lips rang at their own frequency and beat against the bore: 10 dB under the note
        // at C4 away from its harmonics, more than the note above C5.
        for (kind, notes) in [(w::FLUTE, [60u8, 72, 84]), (w::BRASS, [48, 60, 72])] {
            for note in notes {
                let x = play(&values(&[(w::INSTRUMENT, kind as f32), (w::NOISE, 0.0)]), note, 48000.0, 1.0, 9.0);
                let off = super::super::measure::db(super::super::measure::folded(&x, midi_hz(note as f64) as f32, 48000.0));
                assert!(off < -50.0, "{} {note}: {off:.1} dB away from its harmonics", w::INSTRUMENTS[kind]);
            }
        }
    }

    #[test]
    fn a_reed_sounds_its_odd_harmonics() {
        let rate = 48000.0;
        let x = play(&values(&[(w::NOISE, 0.0)]), 48, rate, 1.5, 9.0);
        let n = 32768;
        let mut s: Vec<Complex<f64>> = x[x.len() - n..].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        let level = |h: f64| {
            let k = (h * midi_hz(48.0) * n as f64 / rate as f64).round() as usize;
            s[k - 3..=k + 3].iter().map(|c| c.norm()).fold(0.0, f64::max)
        };
        assert!(level(2.0) < 0.2 * level(1.0) && level(3.0) > level(2.0), "the second {} against the first {} and third {}", level(2.0), level(1.0), level(3.0));
    }
}
