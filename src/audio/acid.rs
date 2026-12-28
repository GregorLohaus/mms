//! The Acid Synth: a 303-style bass line. One saw or square through a four-pole resonant filter
//! whose envelope is short and sharp; accented notes hit louder with a sharper sweep, and a run of
//! them pushes the filter further each time. Notes that slide glide into the next without striking
//! it. It plays its own step pattern, with the song or while a key is held, or the notes it is sent.

use std::sync::Arc;

use super::dsp::{Block, Context, DcBlock, Glides, Instrument, NoteOn, SLICE, blep, db_to_gain, midi_hz, param};
use super::filter::{Ladder, warped};
use super::note_fx::snap_to_scale;
use super::oversample::{self, Decimator};
use crate::audio_data::AudioBuffer;
use crate::model::pattern::{Pattern, Play};
use crate::model::{acid, note_value};

/// A filter envelope's decay on an accented note, whatever the Decay knob says, as on a 303.
const ACCENT_DECAY: f64 = 0.2;
/// How much louder a full accent makes a note where it is struck. It falls with the filter's
/// envelope, which a 303 adds to its volume there, so an accent is a hit, not a louder note.
const ACCENT_LEVEL: f64 = 1.3;
/// How far behind the envelope that follows, so an accent coming or going under a note held on by a
/// slide doesn't click.
const ACCENT_ONSET: f64 = 0.0015;
/// How loud the oscillator goes into the ladder, whose soft limit holds the resonance down the more
/// the louder that is: at full level it stopped it 3 to 5 dB lower.
const INTO_LADDER: f64 = 0.7;
const ATTACK: f64 = 0.002;
const RELEASE: f64 = 0.008;
const HELD: usize = 16;

#[derive(Clone, Copy)]
struct Held {
    pitch: u8,
    velocity: f64,
    /// The beat a timed note ends at; infinite for a key held down.
    end: f64,
}

#[derive(Clone, Copy)]
struct Settings {
    square: bool,
    /// The seconds a slide takes to get within a twentieth of the way of its note.
    slide: f64,
    sequencer: usize,
    step: f64,
    gate: f64,
    snap: bool,
}

impl Settings {
    fn read(params: &[f32]) -> Self {
        let p = |i: usize, fallback: f64| param(params, i, fallback);
        Self {
            square: p(acid::WAVE, 0.0) >= 0.5,
            slide: p(acid::SLIDE, 60.0).max(1.0) / 1000.0,
            sequencer: p(acid::SEQUENCER, acid::SONG as f64).round() as usize,
            step: note_value(p(acid::RATE, 4.0) as f32, p(acid::FEEL, 0.0) as f32).max(1e-3),
            gate: (p(acid::GATE, 55.0) / 100.0).clamp(0.05, 1.0),
            snap: p(acid::SNAP, 0.0) >= 0.5,
        }
    }
}

pub struct AcidSynth {
    pattern: Pattern,
    held: [Held; HELD],
    count: usize,
    /// The step last started, while the sequencer runs.
    step: Option<i64>,
    /// Where the pattern's time began in Keys mode, set on the first sample after the first key.
    keys_from: Option<f64>,
    /// Where in the pattern's time the gate drops; infinite while it holds into the next step.
    gate_until: f64,
    gate: bool,
    pitch: f64,
    target: f64,
    gliding: bool,
    phase: f64,
    amp: f64,
    env: f64,
    accented: bool,
    /// The accent circuit's charge: a run of accents builds it up.
    charge: f64,
    /// How much louder than plain the accent has the note now.
    punch: f64,
    ladder: Ladder,
    /// Brings the oscillator, ladder and drive down from the rate they run at.
    down: Decimator,
    dc: DcBlock,
    glides: Glides,
    /// The project's scale where it plays, as the notes in it.
    scale: u16,
}

impl AcidSynth {
    pub fn new() -> Self {
        Self {
            pattern: Pattern::starter(),
            held: [Held { pitch: 0, velocity: 0.0, end: 0.0 }; HELD],
            count: 0,
            step: None,
            keys_from: None,
            gate_until: f64::INFINITY,
            gate: false,
            pitch: 36.0,
            target: 36.0,
            gliding: false,
            phase: 0.0,
            amp: 0.0,
            env: 0.0,
            accented: false,
            charge: 0.0,
            punch: 0.0,
            ladder: Ladder::default(),
            down: Decimator::default(),
            dc: DcBlock::default(),
            glides: Glides::new(),
            scale: 0,
        }
    }

    /// The pitch a note plays at: moved into the scale when it snaps to it.
    fn played(&self, note: i32, s: &Settings) -> f64 {
        let note = note.clamp(0, 127) as u8;
        (if s.snap { snap_to_scale(note, self.scale, 0).unwrap_or(note) } else { note }) as f64
    }

    fn held(&self) -> &[Held] {
        &self.held[..self.count]
    }

    /// Lets go of the note `off` ends, if it is held.
    fn release(&mut self, off: NoteOn) -> bool {
        let ended = self.held().iter().position(|h| h.pitch == off.pitch && off.ends(h.end));
        if let Some(i) = ended {
            self.held.copy_within(i + 1..self.count, i);
            self.count -= 1;
        }
        ended.is_some()
    }

    /// Strikes a note: the envelopes start again, the pitch jumps.
    fn strike(&mut self, note: f64, accent: bool) {
        self.gate = true;
        self.pitch = note;
        self.target = note;
        self.gliding = false;
        self.env = 1.0;
        self.accented = accent;
    }

    /// Goes on to a note without striking it.
    fn glide(&mut self, note: f64, accent: bool) {
        self.target = note;
        self.gliding = true;
        self.accented = accent;
    }

    /// How far the most recent held key moves the pattern.
    fn transpose(&self) -> i32 {
        self.held().last().map_or(0, |h| h.pitch as i32 - acid::ROOT as i32)
    }

    /// Starts step `k` of the pattern, at `at` in the pattern's time.
    fn start_step(&mut self, k: i64, s: &Settings) {
        let steps = self.pattern.playing();
        let n = steps.len() as i64;
        let at = |i: i64| steps[i.rem_euclid(n) as usize];
        let (step, before, after) = (at(k), at(k - 1), at(k + 1));
        match step.play {
            Play::Rest => self.gate = false,
            Play::Tie => {}
            Play::Note => {
                let note = self.played(step.note as i32 + self.transpose(), s);
                if self.gate && before.slide && before.play != Play::Rest {
                    self.glide(note, step.accent);
                } else {
                    self.strike(note, step.accent);
                }
            }
        }
        // The gate stays up into the next step when this one slides or the next ties to it.
        let holds = step.play != Play::Rest && (step.slide || after.play == Play::Tie);
        self.gate_until = if holds { f64::INFINITY } else { (k as f64 + s.gate) * s.step };
    }

    /// Where the pattern is at song beat `beat`, if it is running.
    fn pattern_time(&mut self, ctx: &Context, s: &Settings, beat: f64) -> Option<f64> {
        match s.sequencer {
            acid::SONG if ctx.playing => Some(ctx.swing.written(beat)),
            // Swung from its own first step, which a key starts anywhere.
            acid::KEYS if self.count > 0 => {
                let from = *self.keys_from.get_or_insert(beat);
                Some(crate::model::Groove { origin: 0.0, ..ctx.swing }.written(beat - from))
            }
            _ => None,
        }
    }
}

impl Instrument for AcidSynth {
    fn note_on(&mut self, note: NoteOn, params: &[f32]) {
        let s = Settings::read(params);
        if note.is_off() {
            let top = self.held().last().map(|h| h.pitch);
            // A key let go of leaves a clip's note on its pitch.
            if !self.release(note) && self.count > 0 {
                return;
            }
            if s.sequencer == acid::OFF {
                match self.held().last().copied() {
                    Some(h) if top == Some(note.pitch) => self.glide(self.played(h.pitch as i32, &s), h.velocity > 0.79),
                    None => self.gate = false,
                    _ => {}
                }
            }
            return;
        }
        if s.sequencer == acid::KEYS && self.count == 0 {
            // The pattern starts again from its first step on the next sample.
            self.keys_from = None;
            self.step = None;
        }
        self.release(NoteOn::cut(note.pitch, note.beat));
        if self.count == HELD {
            self.held.copy_within(1.., 0);
            self.count -= 1;
        }
        self.held[self.count] = Held { pitch: note.pitch, velocity: note.velocity as f64, end: note.end };
        self.count += 1;
        if s.sequencer == acid::OFF {
            // A note pressed while another is held slides to it, as legato notes do on a 303.
            let accent = note.velocity as f64 > 0.79;
            let pitch = self.played(note.pitch as i32, &s);
            if self.gate && self.count > 1 { self.glide(pitch, accent) } else { self.strike(pitch, accent) }
        }
    }

    fn follow_pattern(&mut self, pattern: &Pattern) {
        self.pattern = *pattern;
    }

    fn release_all(&mut self) {
        self.count = 0;
        self.gate = false;
        self.step = None;
    }

    fn release_timed(&mut self) {
        let mut i = 0;
        while i < self.count {
            if self.held[i].end.is_finite() {
                self.held.copy_within(i + 1..self.count, i);
                self.count -= 1;
            } else {
                i += 1;
            }
        }
        if self.count == 0 {
            self.gate = false;
        }
    }

    fn kill_all(&mut self) {
        self.release_all();
        self.amp = 0.0;
        self.ladder = Ladder::default();
    }

    fn rests(&self, ctx: &Context, params: &[f32]) -> Option<super::rest::After> {
        // Its steps go with the song, or with the keys held.
        let steps = param(params, acid::SEQUENCER, acid::SONG as f64).round() as usize != acid::OFF && ctx.playing;
        (!steps && !self.gate && self.count == 0).then(|| super::rest::After::fed(1.0))
    }

    fn render(&mut self, ctx: &Context, params: &[f32], _samples: &[Option<Arc<AudioBuffer>>], out: &mut Block) {
        let s = Settings::read(params);
        self.scale = ctx.scale;
        let rate = ctx.sample_rate as f64;
        let dt = 1.0 / rate;
        // Timed notes end where their notes do.
        while let Some(i) = self.held().iter().position(|h| ctx.beat >= h.end) {
            let pitch = self.held[i].pitch;
            self.note_on(NoteOn::cut(pitch, ctx.beat), params);
        }
        let attack = 1.0 - (-dt / ATTACK).exp();
        let release = 1.0 - (-dt / RELEASE).exp();
        let glide = 1.0 - (-3.0 * dt / s.slide).exp();
        let charge = 1.0 - (-dt / 0.06).exp();
        let onset = 1.0 - (-dt / ACCENT_ONSET).exp();
        // The knobs a line is played with, gliding from where they were to where they are.
        let knobs = self.glides.begin(params, ctx.len);
        // The oscillator, the ladder (whose soft limit, with the resonance up, shapes hard) and the
        // drive run as many times faster than the output as the settings let them, and are filtered
        // back down, so what they make above the output's Nyquist frequency doesn't fold back.
        let f = ctx.oversample.clamp(1, oversample::FASTEST);
        self.down.set(f);
        let fast_dt = dt / f as f64;
        let mut fast = [0f64; SLICE * oversample::FASTEST];
        for i in 0..ctx.len {
            let beat = ctx.beat + i as f64 * ctx.beats_per_sample;
            match self.pattern_time(ctx, &s, beat) {
                Some(time) => {
                    let k = (time / s.step).floor() as i64;
                    if self.step != Some(k) {
                        self.step = Some(k);
                        self.start_step(k, &s);
                    }
                    if self.gate && time >= self.gate_until {
                        self.gate = false;
                    }
                }
                None if s.sequencer != acid::OFF && self.step.is_some() => {
                    self.step = None;
                    self.gate = false;
                }
                None => {}
            }
            if self.gliding {
                self.pitch += (self.target - self.pitch) * glide;
            }
            let k = knobs.at(acid::RESONANCE, i, 70.0) / 100.0 * 3.9;
            let drive = 1.0 + knobs.at(acid::DRIVE, i, 15.0) / 100.0 * 5.0;
            let level = db_to_gain(knobs.at(acid::VOLUME, i, -3.0)) * 0.7 / drive.tanh();
            let freq = midi_hz(self.pitch + knobs.at(acid::TUNE, i, 0.0));
            let step = (freq * fast_dt).min(0.5);
            self.amp += ((if self.gate { 1.0 } else { 0.0 }) - self.amp) * if self.gate { attack } else { release };
            let decay = if self.accented { ACCENT_DECAY } else { knobs.at(acid::DECAY, i, 500.0).max(10.0) / 1000.0 };
            self.env *= (-dt / decay).exp();
            let accent = if self.accented { knobs.at(acid::ACCENT, i, 60.0) / 100.0 } else { 0.0 };
            self.charge += (self.env * accent - self.charge) * charge;
            let octaves = self.env * knobs.at(acid::ENV_MOD, i, 55.0) / 100.0 * (3.5 + accent * 1.5) + self.charge * 2.5;
            let hz = (knobs.at(acid::CUTOFF, i, 420.0) * 2f64.powf(octaves)).min(rate * 0.42);
            let g = warped(hz, rate * f as f64);
            let part = g / (1.0 + g);
            let solve = 1.0 / (1.0 + k * part.powi(4));
            // The passband drops as the feedback rises: made up for in part.
            let makeup = (1.0 + k * 0.45) / INTO_LADDER;
            self.punch += (self.env * accent * ACCENT_LEVEL - self.punch) * onset;
            let gain = self.amp * (1.0 + self.punch) * drive * makeup;
            for y in &mut fast[i * f..(i + 1) * f] {
                self.phase += step;
                if self.phase >= 1.0 {
                    self.phase -= 1.0;
                }
                let osc = if s.square {
                    let half = (self.phase + 0.5).fract();
                    (if self.phase < 0.5 { 1.0 } else { -1.0 }) + blep(self.phase, step) - blep(half, step)
                } else {
                    2.0 * self.phase - 1.0 - blep(self.phase, step)
                };
                // The ladder with its last stage fed back, through a soft limit. What comes back is
                // this sample's, solved for, not the last one's: that weakened the resonance the
                // higher the cutoff and the fewer times faster it runs.
                let x = ((osc * INTO_LADDER - k * self.ladder.back(g, part)) * solve).tanh();
                *y = (self.ladder.run(x, part) * gain).tanh() * level;
            }
        }
        let mut voice = [0f64; SLICE];
        self.down.run_mono(&fast[..ctx.len * f], &mut voice[..ctx.len]);
        // With the resonance up, the ladder's soft limit leaves an offset that would thump in and out
        // with every note; below 10 Hz goes, as a 303's output is coupled.
        let keep = DcBlock::keep(10.0, rate);
        for (i, y) in voice[..ctx.len].iter().enumerate() {
            let centred = self.dc.run(*y, keep);
            out.l[i] += centred as f32;
            out.r[i] += centred as f32;
        }
        // An idle ladder can be left ringing; let it settle so silence is silence.
        if !self.gate && self.amp < 1e-5 {
            self.ladder = Ladder::default();
            self.amp = 0.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;
    use crate::model::pattern::Step;
    use crate::model::{Device, Groove, Uid};

    const RATE: f32 = 48000.0;
    const SLICE: usize = super::super::dsp::SLICE;

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut d = Device::create("Acid Synth", Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// Plays `seconds` at 120 bpm (a sixteenth is an eighth of a second), with `swing`.
    fn play(synth: &mut AcidSynth, params: &[f32], seconds: f32, playing: bool, swing: Groove) -> Vec<f32> {
        let bps = 2.0 / RATE as f64;
        let mut out = Vec::new();
        for frame in 0..(seconds * RATE / SLICE as f32) as u64 {
            let beat = frame as f64 * SLICE as f64 * bps;
            let ctx = Context { sample_rate: RATE, beat, position: beat, beats_per_sample: bps, len: SLICE, tempo: 120.0, playing, frame: frame * SLICE as u64, scale: 0, swing, oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            synth.render(&ctx, params, &[], &mut block);
            out.extend_from_slice(&block.l);
        }
        out
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    fn at(seconds: f32) -> usize {
        (seconds * RATE) as usize
    }

    /// A held C5, unaccented, at most `oversample` times the output's rate.
    fn held(params: &[f32], oversample: usize) -> Vec<f32> {
        let mut synth = AcidSynth::new();
        synth.note_on(NoteOn::held(72, 0.7), params);
        let mut out = Vec::new();
        for frame in 0..(0.5 * RATE / SLICE as f32) as u64 {
            let ctx = Context { sample_rate: RATE, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: false, frame: frame * SLICE as u64, scale: 0, swing: Groove::default(), oversample, behind: 0.0 };
            let mut block = Block::default();
            synth.render(&ctx, params, &[], &mut block);
            out.extend_from_slice(&block.l);
        }
        out
    }

    #[test]
    fn resonance_and_drive_fold_back_little_and_leave_no_offset() {
        // Wide open, all the resonance and drive: what the ladder's soft limit and the drive make
        // above the output's Nyquist is filtered away (at the output's rate it folded back at −33 dB).
        let hard = values(&[(acid::SEQUENCER, acid::OFF as f32), (acid::CUTOFF, 6000.0), (acid::RESONANCE, 100.0), (acid::ENV_MOD, 0.0), (acid::DRIVE, 100.0)]);
        let f0 = midi_hz(72.0) as f32;
        let share = super::super::measure::folded(&held(&hard, 4), f0, RATE);
        assert!(share < 1e-5, "oversampled: {:.1} dB", super::super::measure::db(share));
        let off = super::super::measure::folded(&held(&hard, 1), f0, RATE);
        assert!(off > share * 10.0, "and off it folds back more: {:.1} dB", super::super::measure::db(off));
        // The resonance left an offset 17 dB under the note, which thumped in and out with it.
        let res = values(&[(acid::SEQUENCER, acid::OFF as f32), (acid::CUTOFF, 2000.0), (acid::RESONANCE, 90.0), (acid::ENV_MOD, 0.0)]);
        let x = held(&res, 4);
        let tail = &x[x.len() - 8192..];
        let mean = tail.iter().sum::<f32>() / tail.len() as f32;
        assert!(mean.abs() < rms(tail) * 1e-2, "offset {mean} against {}", rms(tail));
    }

    fn synth(steps: &[Step]) -> AcidSynth {
        let mut s = AcidSynth::new();
        s.follow_pattern(&Pattern::from_steps(steps));
        s
    }

    #[test]
    fn with_snap_its_notes_play_in_the_projects_scale() {
        use crate::model::{Scale, ScaleKind};
        let pentatonic = Scale { root: 0, kind: ScaleKind::MinorPentatonic }.mask();
        let block = |synth: &mut AcidSynth, params: &[f32], scale: u16| {
            let ctx = Context { sample_rate: RATE, beat: 0.0, position: 0.0, beats_per_sample: 2.0 / RATE as f64, len: SLICE, tempo: 120.0, playing: true, frame: 0, scale, swing: Groove::default(), oversample: 4, behind: 0.0 };
            synth.render(&ctx, params, &[], &mut Block::default());
        };
        // D isn't in C minor pentatonic: E flat, a semitone up, is nearer than C.
        let d = Pattern::ROOT + 2;
        for (snap, heard) in [(0.0, d), (1.0, d + 1)] {
            let params = values(&[(acid::SNAP, snap)]);
            let mut s = synth(&[Step::note(d)]);
            block(&mut s, &params, pentatonic);
            assert_eq!(s.target, heard as f64, "snap {snap}");
        }
        // Without a scale there is nothing to snap to.
        let params = values(&[(acid::SNAP, 1.0)]);
        let mut s = synth(&[Step::note(d)]);
        block(&mut s, &params, 0);
        assert_eq!(s.target, d as f64);
        // Notes played on it snap too: with the sequencer off, a key held down plays in the scale.
        let params = values(&[(acid::SNAP, 1.0), (acid::SEQUENCER, acid::OFF as f32)]);
        let mut s = AcidSynth::new();
        block(&mut s, &params, pentatonic);
        s.note_on(NoteOn::held(Pattern::ROOT + 4, 0.5), &params);
        assert_eq!(s.target, (Pattern::ROOT + 3) as f64, "E to E flat");
    }

    #[test]
    fn the_pattern_plays_with_the_song_and_rests_are_quiet() {
        let params = values(&[(acid::GATE, 50.0)]);
        let c = Pattern::ROOT;
        let mut s = synth(&[Step::note(c), Step::rest(c), Step::note(c + 7), Step::rest(c)]);
        let out = play(&mut s, &params, 1.0, true, Groove::default());
        assert!(out.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
        // Each step is 125 ms: a note for half of it, then nothing through the rest.
        assert!(rms(&out[at(0.01)..at(0.05)]) > 0.05, "the first step sounds");
        assert!(rms(&out[at(0.09)..at(0.24)]) < rms(&out[at(0.01)..at(0.05)]) * 0.05, "the gate and the rest are quiet");
        assert!(rms(&out[at(0.26)..at(0.3)]) > 0.05, "the third step sounds");
        let mut stopped = synth(&[Step::note(c)]);
        assert!(play(&mut stopped, &params, 0.3, false, Groove::default()).iter().all(|v| *v == 0.0), "nothing while the song is stopped");
    }

    #[test]
    fn slides_glide_and_accents_stand_out() {
        let params = values(&[]);
        let c = Pattern::ROOT;
        let mut s = synth(&[Step::note(c).sliding(), Step::note(c + 12), Step::rest(c), Step::rest(c)]);
        play(&mut s, &params, 0.13, true, Groove::default());
        assert!(s.gliding && s.target == (c + 12) as f64 && s.pitch < s.target, "the second note is glided to, not struck");
        let loud = |accent: bool| {
            let step = if accent { Step::note(c).accented() } else { Step::note(c) };
            let mut s = synth(&[step, Step::rest(c)]);
            let out = play(&mut s, &params, 0.1, true, Groove::default());
            rms(&out[at(0.005)..at(0.06)])
        };
        assert!(loud(true) > loud(false) * 1.3, "accented {} plain {}", loud(true), loud(false));
    }

    /// How strong `hz` is in `x`, Hann-windowed.
    fn strength(x: &[f32], hz: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, v) in x.iter().enumerate() {
            let w = 0.5 - 0.5 * (TAU * i as f64 / x.len() as f64).cos();
            let a = TAU * hz * i as f64 / RATE as f64;
            (re, im) = (re + *v as f64 * w * a.cos(), im + *v as f64 * w * a.sin());
        }
        re.hypot(im)
    }

    #[test]
    fn the_resonance_is_at_the_cutoff_and_as_strong_wherever_that_is() {
        // How far the harmonics of a low note stand out where the filter rings, over the saw's own.
        let peak = |cutoff: f32, oversample: usize| {
            let params = values(&[(acid::SEQUENCER, acid::OFF as f32), (acid::CUTOFF, cutoff), (acid::RESONANCE, 90.0), (acid::ENV_MOD, 0.0), (acid::DRIVE, 0.0)]);
            let mut synth = AcidSynth::new();
            synth.note_on(NoteOn::held(24, 0.7), &params);
            let mut out = Vec::new();
            for _ in 0..(RATE as usize / SLICE) {
                let ctx = Context { sample_rate: RATE, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: false, frame: 0, scale: 0, swing: Groove::default(), oversample, behind: 0.0 };
                let mut block = Block::default();
                synth.render(&ctx, &params, &[], &mut block);
                out.extend_from_slice(&block.l);
            }
            let (x, f0) = (&out[out.len() / 2..], midi_hz(24.0));
            let over_saw = |h: usize| strength(x, h as f64 * f0) * h as f64;
            let near = (cutoff as f64 * 0.6 / f0) as usize..(cutoff as f64 * 1.6 / f0) as usize;
            let top = near.max_by(|a, b| over_saw(*a).total_cmp(&over_saw(*b))).unwrap();
            (20.0 * (over_saw(top) / over_saw(1)).log10(), top as f64 * f0 / cutoff as f64)
        };
        let (low, _) = peak(500.0, 4);
        for (cutoff, oversample) in [(2000.0, 4), (6000.0, 4), (500.0, 1), (2000.0, 1), (6000.0, 1)] {
            let (high, at) = peak(cutoff, oversample);
            // With the feedback a sample late it was 14 dB at 420 Hz, 8 at 6 kHz, and 3 there with
            // Oversampling off.
            assert!((high - low).abs() < 1.5, "{high:.1} dB at {cutoff} Hz, {oversample}×, {low:.1} at 500");
            assert!((at - 0.96).abs() < 0.04, "{oversample}×: rings at {at:.2} of {cutoff} Hz");
        }
    }

    #[test]
    fn a_slide_gets_to_its_note_within_the_step() {
        // An octave in a sixteenth at 120 bpm: at the Slide it starts with it was still 148 cents
        // short when the next step came, at 120 ms 421.
        for (slide, short) in [(60.0, 5.0), (120.0, 60.0)] {
            let params = values(&[(acid::SLIDE, slide)]);
            let c = Pattern::ROOT;
            let mut s = synth(&[Step::note(c).sliding(), Step::note(c + 12), Step::rest(c)]);
            play(&mut s, &params, 0.249, true, Groove::default());
            assert!(s.gliding && s.target - s.pitch < short / 100.0, "Slide {slide} ms: {} cents short", (s.target - s.pitch) * 100.0);
        }
    }

    #[test]
    fn an_accent_is_a_hit_that_fades_and_comes_without_a_click() {
        let params = values(&[(acid::SEQUENCER, acid::OFF as f32), (acid::ACCENT, 100.0)]);
        let level = |velocity: f32, from: f32| {
            let mut s = AcidSynth::new();
            s.note_on(NoteOn::held(36, velocity), &params);
            let out = play(&mut s, &params, 0.8, false, Groove::default());
            rms(&out[at(from)..at(from + 0.1)])
        };
        // It held the note 1.4 times as loud for as long as it lasted.
        let (struck, later) = (level(1.0, 0.0) / level(0.5, 0.0), level(1.0, 0.6) / level(0.5, 0.6));
        assert!(struck > 1.4 && later < 1.1, "an accent is {struck} as loud as a plain note where it is struck, {later} later");
        // Slid to with the filter low, so what is quick in it is the change of level: it came
        // within a sample, a hundred times this.
        let params = values(&[(acid::CUTOFF, 100.0), (acid::RESONANCE, 0.0), (acid::ENV_MOD, 0.0), (acid::DRIVE, 0.0), (acid::ACCENT, 100.0)]);
        let c = Pattern::ROOT;
        let mut s = synth(&[Step::note(c).sliding(), Step::note(c).accented().sliding(), Step::note(c)]);
        let mut quick = play(&mut s, &params, 0.2, true, Groove::default());
        for _ in 0..4 {
            quick = quick.windows(2).map(|w| w[1] - w[0]).collect();
        }
        let jump = quick[at(0.12)..].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(jump < 0.01, "the accent clicks: {jump}");
    }

    #[test]
    fn keys_start_and_transpose_the_pattern_and_notes_play_it_without_one() {
        let keys = values(&[(acid::SEQUENCER, acid::KEYS as f32)]);
        let c = Pattern::ROOT;
        let mut s = synth(&[Step::note(c), Step::note(c + 3)]);
        assert!(play(&mut s, &keys, 0.2, true, Groove::default()).iter().all(|v| *v == 0.0), "Keys waits for a key");
        s.note_on(NoteOn::held(acid::ROOT + 12, 1.0), &keys);
        play(&mut s, &keys, 0.01, true, Groove::default());
        assert_eq!((s.step, s.target), (Some(0), (c + 12) as f64), "a key an octave up starts it an octave up");
        let off = values(&[(acid::SEQUENCER, acid::OFF as f32)]);
        let mut mono = AcidSynth::new();
        mono.note_on(NoteOn::held(40, 0.5), &off);
        assert!(mono.gate && !mono.gliding && !mono.accented);
        mono.note_on(NoteOn::held(43, 1.0), &off);
        assert!(mono.gliding && mono.accented && mono.target == 43.0, "a legato note slides, a hard one is accented");
        mono.note_on(NoteOn::off(43), &off);
        assert_eq!(mono.target, 40.0, "letting go goes back to the note still held");
        mono.note_on(NoteOn::off(40), &off);
        assert!(!mono.gate);
    }

    #[test]
    fn steps_swing_with_the_song() {
        let params = values(&[]);
        let c = Pattern::ROOT;
        let swung = Groove { origin: 0.0, unit: 0.25, amount: 1.0 };
        let mut s = synth(&[Step::note(c), Step::note(c + 5)]);
        // The second sixteenth is heard a third of a sixteenth late: still the first step at 0.27 beats.
        play(&mut s, &params, 0.27 / 2.0, true, swung);
        assert_eq!(s.step, Some(0));
        let mut straight = synth(&[Step::note(c), Step::note(c + 5)]);
        play(&mut straight, &params, 0.27 / 2.0, true, Groove::default());
        assert_eq!(straight.step, Some(1));
        // Run by a key, it swings from the key's first step, wherever the song's grid is.
        let keys = values(&[(acid::SEQUENCER, acid::KEYS as f32)]);
        let off_grid = Groove { origin: 0.125, ..swung };
        for (beats, step) in [(0.27, 0), (0.345, 1)] {
            let mut held = synth(&[Step::note(c), Step::note(c + 5)]);
            held.note_on(NoteOn::held(60, 0.8), &keys);
            play(&mut held, &keys, beats / 2.0, false, off_grid);
            assert_eq!(held.step, Some(step), "at {beats} beats: the second step comes a third of a sixteenth late");
        }
    }
}
