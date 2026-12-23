//! The Drum Machine: sixteen pads, each a Drum Synth, a Kick Synth or a sample, played by their
//! notes, and patterns of those pads played by notes of their own.

use std::sync::Arc;

use super::drum::DrumSynth;
use super::dsp::{Block, Context, Glides, Instrument, NoteOn, db_to_gain, param};
use super::kick::KickSynth;
use crate::audio_data::AudioBuffer;
use crate::model::drum_machine::{self as dm, Kit, LEVELS, MAX_STEPS, PADS, PATTERNS, Source};

/// Room for the most parameters a pad's sound has.
const VALUES: usize = 32;

#[derive(Clone, Copy, PartialEq)]
pub struct CompiledPad {
    source: Source,
    note: u8,
    choke: u8,
    values: [f32; VALUES],
    len: usize,
}

#[derive(Clone, Copy, PartialEq)]
pub struct CompiledPattern {
    note: u8,
    length: usize,
    steps: [[u8; MAX_STEPS]; PADS],
}

/// A kit as the audio thread plays it: no allocations, and a fingerprint so a new copy is taken
/// only when the kit changed.
#[derive(Clone, Copy, PartialEq)]
pub struct Compiled {
    generation: u64,
    pads: [CompiledPad; PADS],
    patterns: [CompiledPattern; PATTERNS],
    /// How many of the patterns the kit has.
    count: usize,
}

impl Compiled {
    pub fn new(kit: &Kit) -> Box<Self> {
        use std::hash::{Hash, Hasher};
        let empty = CompiledPad { source: Source::Synth, note: 0, choke: 0, values: [0.0; VALUES], len: 0 };
        let mut pads = [empty; PADS];
        for (slot, pad) in pads.iter_mut().zip(&kit.pads) {
            let real = pad.real();
            let len = real.len().min(VALUES);
            slot.values[..len].copy_from_slice(&real[..len]);
            *slot = CompiledPad { source: pad.source, note: pad.note, choke: pad.choke, len, ..*slot };
        }
        let mut patterns = [CompiledPattern { note: 0, length: 16, steps: [[0; MAX_STEPS]; PADS] }; PATTERNS];
        for (slot, p) in patterns.iter_mut().zip(&kit.patterns) {
            *slot = CompiledPattern { note: p.note, length: p.length, steps: p.steps };
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for p in &pads {
            (p.source as u8, p.note, p.choke).hash(&mut h);
            p.values.iter().for_each(|v| v.to_bits().hash(&mut h));
        }
        let count = kit.patterns.len().min(PATTERNS);
        for p in &patterns[..count] {
            (p.note, p.length, p.steps).hash(&mut h);
        }
        count.hash(&mut h);
        Box::new(Self { generation: h.finish(), pads, patterns, count })
    }

    fn pad_for(&self, note: u8) -> Option<usize> {
        self.pads.iter().position(|p| p.len > 0 && p.note == note)
    }

    fn pattern_for(&self, note: u8) -> Option<usize> {
        if self.pad_for(note).is_some() {
            return None;
        }
        self.patterns[..self.count].iter().position(|p| p.note == note)
    }
}

/// A pad's sample, played from its start, falling over its decay.
#[derive(Clone, Copy, Default)]
struct Sampler {
    active: bool,
    pos: f64,
    gain: f64,
    env: f64,
    fade: f64,
    fading: bool,
}

impl Sampler {
    fn strike(&mut self, values: &[f32], buffer: Option<&AudioBuffer>, velocity: f64) {
        let Some(buffer) = buffer else { return };
        let sensitivity = param(values, dm::sample::VELOCITY, 70.0) / 100.0;
        let start = param(values, dm::sample::START, 0.0) / 100.0;
        *self = Self { active: true, pos: start * buffer.len() as f64, gain: 1.0 - sensitivity + sensitivity * velocity, env: 1.0, fade: 1.0, fading: false };
    }

    fn render(&mut self, ctx: &Context, values: &[f32], buffer: Option<&AudioBuffer>, out: &mut Block) {
        let Some(buffer) = buffer.filter(|_| self.active) else {
            self.active = false;
            return;
        };
        let step = buffer.rate as f64 / ctx.sample_rate as f64 * 2f64.powf(param(values, dm::sample::TUNE, 0.0) / 12.0);
        let fall = (-1.0 / (param(values, dm::sample::DECAY, 2000.0).max(1.0) / 1000.0 * ctx.sample_rate as f64) * 4.6).exp();
        let len = buffer.len();
        for i in 0..ctx.len {
            let at = self.pos as usize;
            if at + 1 >= len || self.env < 1e-4 || self.fade <= 0.0 {
                self.active = false;
                return;
            }
            // Between its samples as clips are read, lowpassed when tuned up, so neither its top end
            // nor what it holds above the output's Nyquist frequency is lost or folds back.
            let [l, r] = super::stretch::sinc(self.pos, step, |k| super::stretch::frame(buffer, k));
            let g = self.gain * self.env * self.fade;
            out.l[i] += (l * g) as f32;
            out.r[i] += (r * g) as f32;
            self.pos += step;
            self.env *= fall;
            if self.fading {
                self.fade -= 1.0 / (0.004 * ctx.sample_rate as f64);
            }
        }
    }
}

/// A pattern held down: where it began, how hard, and the step it last played.
#[derive(Clone, Copy)]
struct Running {
    pattern: usize,
    /// The note holding it, by which it is found again when the kit's patterns change.
    note: u8,
    velocity: f32,
    /// Where the note starts in the song, if a clip plays it; a key's starts whenever it is pressed.
    at: f64,
    end: f64,
    /// Where it started, as heard.
    from: Option<f64>,
    step: Option<i64>,
}

pub struct DrumMachine {
    kit: Compiled,
    synths: Vec<DrumSynth>,
    kicks: Vec<KickSynth>,
    samplers: [Sampler; PADS],
    running: [Option<Running>; PATTERNS],
    /// Pads struck since the last block, played when it starts with the samples it is given.
    pending: [Option<NoteOn>; PADS],
    scratch: Block,
    glides: Glides,
}

impl DrumMachine {
    pub fn new() -> Self {
        Self {
            kit: *Compiled::new(&Kit::starter()),
            synths: (0..PADS).map(DrumSynth::on_pad).collect(),
            kicks: (0..PADS).map(|_| KickSynth::new()).collect(),
            samplers: [Sampler::default(); PADS],
            running: [None; PATTERNS],
            pending: [None; PADS],
            scratch: Block::default(),
            glides: Glides::new(),
        }
    }

    /// Plays pad `pad` as `note` asks: a hit cuts off the others in its choke group.
    fn hit(&mut self, pad: usize, note: NoteOn, samples: Option<&AudioBuffer>) {
        let p = self.kit.pads[pad];
        if p.choke > 0 {
            for other in (0..PADS).filter(|o| *o != pad && self.kit.pads[*o].choke == p.choke) {
                self.synths[other].choke();
                self.kicks[other].choke();
                self.samplers[other].fading = true;
            }
        }
        let played = NoteOn { pitch: p.source.root(), ..note };
        let v = &p.values[..p.len];
        match p.source {
            Source::Synth => self.synths[pad].note_on(played, v),
            Source::Kick => self.kicks[pad].note_on(played, v),
            Source::Sample => self.samplers[pad].strike(v, samples, note.velocity as f64),
        }
    }

    /// Lets go of a pad's note, for the sounds that end with it.
    fn release(&mut self, pad: usize) {
        let p = self.kit.pads[pad];
        let off = NoteOn::off(p.source.root());
        let v = p.values;
        match p.source {
            Source::Synth => self.synths[pad].note_on(off, &v[..p.len]),
            Source::Kick => self.kicks[pad].note_on(off, &v[..p.len]),
            Source::Sample => {}
        }
    }
}

fn sample(samples: &[Option<Arc<AudioBuffer>>], pad: usize) -> Option<&AudioBuffer> {
    samples.get(pad).and_then(|s| s.as_deref())
}

impl Instrument for DrumMachine {
    fn note_on(&mut self, note: NoteOn, _params: &[f32]) {
        if let Some(pattern) = self.kit.pattern_for(note.pitch) {
            if note.is_off() {
                self.running[pattern] = self.running[pattern].filter(|r| r.end.is_finite());
            } else {
                // From its first step on the next sample, for as long as the note lasts.
                self.running[pattern] = Some(Running { pattern, note: note.pitch, velocity: note.velocity, at: note.beat, end: note.end, from: None, step: None });
            }
            return;
        }
        let Some(pad) = self.kit.pad_for(note.pitch) else { return };
        if note.is_off() {
            self.release(pad);
        } else {
            // Samples are given at render; a sample pad struck here starts in the next block.
            self.pending[pad] = Some(note);
        }
    }

    fn follow_kit(&mut self, kit: &Compiled) {
        if kit.generation != self.kit.generation {
            self.kit = *kit;
            // A pattern added or taken away moves the others; one whose note no longer plays it stops.
            let mut running = [None; PATTERNS];
            for run in self.running.iter().flatten() {
                if let Some(at) = self.kit.pattern_for(run.note) {
                    running[at] = Some(Running { pattern: at, ..*run });
                }
            }
            self.running = running;
        }
    }

    fn release_all(&mut self) {
        // A pattern held with no end (a key down) plays on, from its first step on the clock it
        // is on now; the others stop.
        for r in &mut self.running {
            *r = r.filter(|r| r.end.is_infinite()).map(|r| Running { from: None, step: None, ..r });
        }
        for pad in 0..PADS {
            self.synths[pad].release_all();
            self.kicks[pad].release_all();
        }
    }

    fn release_timed(&mut self) {
        for r in &mut self.running {
            if r.is_some_and(|r| r.end.is_finite()) {
                *r = None;
            }
        }
        for pad in 0..PADS {
            self.synths[pad].release_timed();
            self.kicks[pad].release_timed();
        }
    }

    fn kill_all(&mut self) {
        self.running = [None; PATTERNS];
        for pad in 0..PADS {
            self.synths[pad].kill_all();
            self.kicks[pad].kill_all();
            self.samplers[pad].active = false;
        }
    }

    fn render(&mut self, ctx: &Context, params: &[f32], samples: &[Option<Arc<AudioBuffer>>], out: &mut Block) {
        self.play(ctx, params, samples, std::slice::from_mut(out));
    }

    /// Each pad into its own output, after its level and pan, for the parallel chains on them.
    fn render_outputs(&mut self, ctx: &Context, params: &[f32], samples: &[Option<Arc<AudioBuffer>>], outs: &mut [Block]) {
        self.play(ctx, params, samples, outs);
    }
}

impl DrumMachine {
    /// Plays a block: each pad into `outs[pad]` when there is one for each, else all into the first.
    fn play(&mut self, ctx: &Context, params: &[f32], samples: &[Option<Arc<AudioBuffer>>], outs: &mut [Block]) {
        for pad in 0..PADS {
            if let Some(note) = self.pending[pad].take() {
                self.hit(pad, note, sample(samples, pad));
            }
        }
        // The patterns held: each starts its own clock at its first block and steps on the grid.
        let step_beats = crate::model::note_value(param(params, dm::RATE, 4.0) as f32, param(params, dm::FEEL, 0.0) as f32).max(1e-3);
        let block_end = ctx.beat + ctx.len as f64 * ctx.beats_per_sample;
        for r in 0..PATTERNS {
            let Some(mut run) = self.running[r] else { continue };
            if ctx.beat >= run.end {
                self.running[r] = None;
                continue;
            }
            // A clip's pattern swings on the song's grid; one a key starts, from its own first step.
            let start = *run.from.get_or_insert(if run.at.is_finite() { run.at.max(ctx.beat - 1e-9).min(block_end) } else { ctx.beat });
            let groove = if run.at.is_finite() { ctx.swing } else { crate::model::Groove { origin: start, ..ctx.swing } };
            let from = groove.written(start);
            // The steps starting before this block ends (one starting right at its end belongs to
            // the next), and before the note does.
            let written = groove.written(block_end.min(run.end)) - from;
            let k = (((written - 1e-9) / step_beats).floor() as i64).max(0);
            if run.step.is_none_or(|last| k > last) {
                let first = run.step.map_or(0, |last| last + 1);
                run.step = Some(k);
                let p = self.kit.patterns[run.pattern];
                for step in first..=k {
                    let at = (step as usize) % p.length.max(1);
                    let end = groove.heard(from + (step + 1) as f64 * step_beats);
                    for pad in 0..PADS {
                        let level = LEVELS[p.steps[pad][at] as usize % 4];
                        if level > 0.0 {
                            let note = NoteOn { pitch: self.kit.pads[pad].note, velocity: level * run.velocity, beat: f64::NEG_INFINITY, end, channel: 0 };
                            self.hit(pad, note, sample(samples, pad));
                        }
                    }
                }
            }
            self.running[r] = Some(run);
        }
        // The volume and each pad's level and pan glide from where they were.
        let knobs = self.glides.begin(params, ctx.len);
        for pad in 0..PADS {
            let p = self.kit.pads[pad];
            if p.len == 0 {
                continue;
            }
            self.scratch.clear();
            let v = p.values;
            match p.source {
                Source::Synth => self.synths[pad].render(ctx, &v[..p.len], samples.get(pad..pad + 1).unwrap_or(&[]), &mut self.scratch),
                // A kick's click can be the pad's sample.
                Source::Kick => self.kicks[pad].render(ctx, &v[..p.len], samples.get(pad..pad + 1).unwrap_or(&[]), &mut self.scratch),
                Source::Sample => self.samplers[pad].render(ctx, &v[..p.len], sample(samples, pad), &mut self.scratch),
            }
            let split = outs.len() >= PADS;
            let Some(out) = outs.get_mut(if split { pad } else { 0 }) else { return };
            for i in 0..ctx.len {
                let level = knobs.at(dm::level(pad), i, 80.0) / 100.0 * db_to_gain(knobs.at(dm::VOLUME, i, 0.0));
                let pan = (knobs.at(dm::pan(pad), i, 0.0) / 100.0).clamp(-1.0, 1.0);
                let (gl, gr) = (level * (1.0 - pan.max(0.0)), level * (1.0 + pan.min(0.0)));
                out.l[i] += (self.scratch.l[i] as f64 * gl) as f32;
                out.r[i] += (self.scratch.r[i] as f64 * gr) as f32;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Device, Uid};

    const RATE: f32 = 48000.0;
    const SLICE: usize = super::super::dsp::SLICE;

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut d = Device::create("Drum Machine", Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// Plays `notes` (at their seconds) for `seconds` at 120 bpm, both channels.
    fn play(machine: &mut DrumMachine, params: &[f32], samples: &[Option<Arc<AudioBuffer>>], notes: &[(f32, NoteOn)], seconds: f32) -> (Vec<f32>, Vec<f32>) {
        let bps = 2.0 / RATE as f64;
        let (mut l, mut r) = (Vec::new(), Vec::new());
        for frame in 0..(seconds * RATE / SLICE as f32) as u64 {
            let time = frame as f32 * SLICE as f32 / RATE;
            for (_, n) in notes.iter().filter(|(t, _)| *t >= time && *t < time + SLICE as f32 / RATE) {
                machine.note_on(*n, params);
            }
            let beat = frame as f64 * SLICE as f64 * bps;
            let ctx = Context { sample_rate: RATE, beat, position: beat, beats_per_sample: bps, len: SLICE, tempo: 120.0, playing: true, frame: frame * SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            machine.render(&ctx, params, samples, &mut block);
            l.extend_from_slice(&block.l);
            r.extend_from_slice(&block.r);
        }
        (l, r)
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    fn at(seconds: f32) -> usize {
        (seconds * RATE) as usize
    }

    #[test]
    fn each_pad_plays_on_its_note_and_other_notes_do_nothing() {
        let params = values(&[]);
        for note in [36u8, 38, 42, 49] {
            let (l, _) = play(&mut DrumMachine::new(), &params, &[], &[(0.0, NoteOn::held(note, 1.0))], 0.2);
            assert!(rms(&l[..at(0.1)]) > 0.02, "note {note} plays its pad");
            assert!(l.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
        }
        let (silent, _) = play(&mut DrumMachine::new(), &params, &[], &[(0.0, NoteOn::held(90, 1.0))], 0.2);
        assert!(silent.iter().all(|v| *v == 0.0), "a note with no pad or pattern is silent");
    }

    #[test]
    fn a_closed_hat_chokes_the_open_one() {
        let params = values(&[]);
        let open = [(0.0, NoteOn::held(46, 1.0))];
        let (ringing, _) = play(&mut DrumMachine::new(), &params, &[], &open, 0.6);
        let (choked, _) = play(&mut DrumMachine::new(), &params, &[], &[(0.0, NoteOn::held(46, 1.0)), (0.2, NoteOn::held(42, 1.0))], 0.6);
        // By when the closed one has died away too.
        let window = at(0.35)..at(0.45);
        assert!(rms(&ringing[window.clone()]) > 0.01, "an open hat rings");
        assert!(rms(&choked[window.clone()]) < rms(&ringing[window]) * 0.05, "until a closed one cuts it");
    }

    #[test]
    fn a_held_pattern_note_plays_its_beat_on_the_grid() {
        let params = values(&[]);
        // The first pattern: kicks on the beats. At 120 bpm a beat is half a second.
        let held = NoteOn { pitch: 24, velocity: 1.0, beat: 0.0, end: 4.0, channel: 0 };
        let mut machine = DrumMachine::new();
        let (l, _) = play(&mut machine, &params, &[], &[(0.0, held)], 2.4);
        let beat = |b: f32| rms(&l[at(b * 0.5)..at(b * 0.5 + 0.03)]);
        let between = |b: f32| rms(&l[at(b * 0.5 + 0.36)..at(b * 0.5 + 0.4)]);
        for b in [0.0, 1.0, 2.0, 3.0] {
            assert!(beat(b) > between(b) * 3.0, "a hit on beat {b}: {} against {}", beat(b), between(b));
        }
        assert!(rms(&l[at(2.2)..at(2.4)]) < 0.01, "the pattern stops with its note");
        let (nothing, _) = play(&mut DrumMachine::new(), &params, &[], &[(0.0, NoteOn::held(26, 1.0))], 0.3);
        assert!(nothing.iter().all(|v| *v == 0.0), "an empty pattern plays nothing");
    }

    #[test]
    fn a_held_pattern_follows_its_note_and_plays_on_through_a_reset() {
        let params = values(&[]);
        let mut kit = Kit::starter();
        let mut machine = DrumMachine::new();
        machine.follow_kit(&Compiled::new(&kit));
        let (l, _) = play(&mut machine, &params, &[], &[(0.0, NoteOn::held(25, 1.0))], 0.3);
        assert!(rms(&l) > 0.01, "the second pattern plays while its note is held");
        kit.patterns.remove(0);
        machine.follow_kit(&Compiled::new(&kit));
        assert!(matches!(machine.running[0], Some(Running { pattern: 0, note: 25, .. })), "it is found again at its new place");
        assert!(machine.running[1].is_none());
        machine.release_all();
        let (l, _) = play(&mut machine, &params, &[], &[], 0.3);
        assert!(rms(&l[..at(0.05)]) > 0.01, "a reset starts a held pattern again from its first step");
        machine.note_on(NoteOn::off(25), &params);
        play(&mut machine, &params, &[], &[], 1.5);
        let (l, _) = play(&mut machine, &params, &[], &[], 0.3);
        assert!(rms(&l) < 1e-3, "and letting go of its note stops it");
        kit.patterns[0].note = 30;
        machine.note_on(NoteOn::held(25, 1.0), &params);
        machine.follow_kit(&Compiled::new(&kit));
        assert!(machine.running.iter().all(Option::is_none), "a pattern moved off the held note stops");
    }

    #[test]
    fn a_pattern_a_key_holds_swings_from_its_own_first_step() {
        let params = values(&[]);
        let mut kit = Kit::starter();
        kit.patterns[0].set_line(4, "xxxxxxxx");
        let mut machine = DrumMachine::new();
        machine.follow_kit(&Compiled::new(&kit));
        // Full swing on sixteenths: the second of each pair a third of a sixteenth late.
        let swing = crate::model::Groove { origin: 0.0, unit: 0.25, amount: 1.0 };
        let bps = 2.0 / RATE as f64;
        // Started off the song's grid, as a key or the editor's Play starts it.
        let start = 0.4;
        machine.note_on(NoteOn::held(24, 1.0), &params);
        let step_at = |beats: f64, machine: &mut DrumMachine, frame: &mut u64| {
            while (*frame as f64 * SLICE as f64 * bps) < beats {
                let beat = start + *frame as f64 * SLICE as f64 * bps;
                let ctx = Context { sample_rate: RATE, beat, position: beat, beats_per_sample: bps, len: SLICE, tempo: 120.0, playing: false, frame: *frame * SLICE as u64, scale: 0, swing, oversample: 4, behind: 0.0 };
                machine.render(&ctx, &params, &[], &mut Block::default());
                *frame += 1;
            }
            machine.running[0].and_then(|r| r.step)
        };
        let mut frame = 0;
        assert_eq!(step_at(0.30, &mut machine, &mut frame), Some(0), "straight, the second step would have come at 0.25");
        assert_eq!(step_at(0.345, &mut machine, &mut frame), Some(1), "it comes at a third late, 0.333");
        assert_eq!(step_at(0.51, &mut machine, &mut frame), Some(2), "and the third on time");
    }

    #[test]
    fn a_sample_pad_plays_its_sample_and_pan_places_it() {
        let tone: Vec<f32> = (0..4800).map(|i| (i as f32 * 0.05).sin() * 0.8).collect();
        let mut samples: Vec<Option<Arc<AudioBuffer>>> = vec![None; PADS];
        samples[15] = Some(Arc::new(AudioBuffer::new(48000, tone.clone(), tone)));
        let left = values(&[(dm::pan(15), -100.0)]);
        let (l, r) = play(&mut DrumMachine::new(), &left, &samples, &[(0.0, NoteOn::held(40, 1.0))], 0.2);
        assert!(rms(&l[..at(0.09)]) > 0.1, "the sample plays");
        assert!(r.iter().all(|v| v.abs() < 1e-6), "panned hard left");
        assert!(rms(&l[at(0.12)..]) < 1e-4, "and stops where it ends");
    }

    #[test]
    fn a_sample_at_another_rate_keeps_its_top_end_and_adds_nothing() {
        // A tone in a 44.1 kHz sample, played at 48 kHz: its level, and the share of what comes out that isn't it.
        let heard = |hz: f64| {
            let tone: Vec<f32> = (0..44100).map(|i| ((std::f64::consts::TAU * hz * i as f64 / 44100.0).sin() * 0.5) as f32).collect();
            let mut samples: Vec<Option<Arc<AudioBuffer>>> = vec![None; PADS];
            samples[15] = Some(Arc::new(AudioBuffer::new(44100, tone.clone(), tone)));
            let (l, _) = play(&mut DrumMachine::new(), &values(&[]), &samples, &[(0.0, NoteOn::held(40, 1.0))], 0.5);
            (rms(&l[at(0.2)..at(0.4)]), super::super::measure::folded(&l[..at(0.4)], hz as f32, RATE))
        };
        let (low, _) = heard(1000.0);
        let (high, junk) = heard(15000.0);
        // Read by straight lines, 15 kHz came out 3.4 dB down with what isn't it 11 dB under it.
        let lost = 20.0 * (high / low).log10();
        assert!(lost.abs() < 0.3, "15 kHz against 1 kHz: {lost:.2} dB");
        assert!(junk < 1e-4, "{:.1} dB isn't the tone", super::super::measure::db(junk));
    }
}
