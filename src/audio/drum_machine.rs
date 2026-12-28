//! The Drum Machine: sixteen pads, each a Drum Synth, a Kick Synth or a sample, played by their
//! notes, and patterns of those pads played by notes of their own.

use std::sync::Arc;

use super::drum::DrumSynth;
use super::dsp::{Block, Context, Instrument, NoteOn, db_to_gain, param};
use super::heard::Film;
use super::kick::KickSynth;
use super::stereo;
use crate::audio_data::AudioBuffer;
use crate::model::drum_machine::{self as dm, Kit, LEVELS, MAX_STEPS, PADS, PATTERNS, Source};

/// Room for the most parameters a pad's sound has: the Drum Synth's 65.
const VALUES: usize = 72;
/// How long a sample choked or struck again takes to fade out, as the synths' hits do.
const FADE: f64 = 0.004;
/// How long a hit that starts inside its sample takes to come in, and one whose sample ends while
/// it still sounds to go out: just enough not to click.
const EDGE: f64 = 0.0003;
const TAIL: f64 = 0.001;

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

/// One hit of a pad's sample: played from its start, falling over its decay.
#[derive(Clone, Copy, Default)]
struct Hit {
    active: bool,
    pos: f64,
    gain: f64,
    /// The sample's own gain where the last block left it, which the next glides from.
    loud: f64,
    env: f64,
    /// 0 to 1 over the first moment of a hit that starts inside its sample.
    rise: f64,
    /// 1 until choked or struck again, then falling to 0.
    fade: f64,
    fading: bool,
    /// The output frame it was struck at.
    struck: u64,
    /// How far a second of its sample is in it.
    rate: f64,
}

impl Hit {
    fn render(&mut self, ctx: &Context, values: &[f32], buffer: &AudioBuffer, out: &mut Block) {
        let rate = ctx.sample_rate as f64;
        let step = buffer.rate as f64 / rate * 2f64.powf(param(values, dm::sample::TUNE, 0.0) / 12.0);
        // Down 40 dB over the decay; at its longest the sample plays as it is.
        let decay = param(values, dm::sample::DECAY, dm::sample::WHOLE as f64);
        let fall = if decay >= dm::sample::WHOLE as f64 { 1.0 } else { (-100f64.ln() / (decay.max(1.0) / 1000.0 * rate)).exp() };
        let glide = (db_to_gain(param(values, dm::sample::GAIN, 0.0)) - self.loud) / ctx.len.max(1) as f64;
        let len = buffer.len();
        // How much of the sample its end fades over, never much of a short one.
        let tail = (TAIL * buffer.rate as f64).min(len as f64 / 8.0);
        for i in 0..ctx.len {
            if self.pos as usize + 1 >= len || self.env < 1e-4 || self.fade <= 0.0 {
                self.active = false;
                return;
            }
            // Between its samples as clips are read, lowpassed when tuned up, so neither its top end
            // nor what it holds above the output's Nyquist frequency is lost or folds back.
            let [l, r] = super::stretch::sinc(self.pos, step, |k| super::stretch::frame(buffer, k));
            self.loud += glide;
            let g = self.gain * self.loud * self.env * self.fade * self.rise * ((len as f64 - self.pos) / tail).min(1.0);
            out.l[i] += (l * g) as f32;
            out.r[i] += (r * g) as f32;
            self.pos += step;
            self.env *= fall;
            self.rise = (self.rise + 1.0 / (EDGE * rate)).min(1.0);
            if self.fading {
                self.fade -= 1.0 / (FADE * rate);
            }
        }
    }
}

/// A pad's sample: the hit sounding, and the one before it fading out under it.
#[derive(Clone, Copy, Default)]
struct Sampler {
    hits: [Hit; 2],
    current: usize,
}

impl Sampler {
    fn strike(&mut self, values: &[f32], buffer: Option<&AudioBuffer>, velocity: f64, struck: u64) {
        let Some(buffer) = buffer else { return };
        let sensitivity = param(values, dm::sample::VELOCITY, 70.0) / 100.0;
        let start = param(values, dm::sample::START, 0.0) / 100.0;
        self.choke();
        self.current = 1 - self.current;
        self.hits[self.current] = Hit {
            active: true,
            pos: start * buffer.len() as f64,
            gain: 1.0 - sensitivity + sensitivity * velocity,
            loud: db_to_gain(param(values, dm::sample::GAIN, 0.0)),
            env: 1.0,
            rise: if start > 0.0 { 0.0 } else { 1.0 },
            fade: 1.0,
            fading: false,
            struck,
            rate: buffer.rate as f64,
        };
    }

    fn choke(&mut self) {
        self.hits.iter_mut().for_each(|h| h.fading = true);
    }

    fn kill(&mut self) {
        self.hits.iter_mut().for_each(|h| h.active = false);
    }

    fn render(&mut self, ctx: &Context, values: &[f32], buffer: Option<&AudioBuffer>, out: &mut Block) {
        let Some(buffer) = buffer else { return self.kill() };
        for hit in self.hits.iter_mut().filter(|h| h.active) {
            hit.render(ctx, values, buffer, out);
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
    /// Where its note starts, and where it ends; a key's has no end until it is let go.
    at: f64,
    end: f64,
    /// Where it started, as heard.
    from: Option<f64>,
    /// Where the step it last struck fell, as heard.
    struck: Option<f64>,
    /// Where the clock is to be at the next block.
    now: f64,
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
    /// Each pad's gain on each side at the last block's end, which the next glides from; NaN
    /// before there was one.
    gains: [[f64; 2]; PADS],
    /// The output frame it plays from, for the hits struck there.
    now: u64,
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
            gains: [[f64::NAN; 2]; PADS],
            now: 0,
        }
    }

    /// Plays pad `pad` as `note` asks: a hit cuts off the others in its choke group.
    fn hit(&mut self, pad: usize, note: NoteOn, samples: Option<&AudioBuffer>) {
        let p = self.kit.pads[pad];
        if p.choke > 0 {
            for other in (0..PADS).filter(|o| *o != pad && self.kit.pads[*o].choke == p.choke) {
                self.synths[other].choke();
                self.kicks[other].choke();
                self.samplers[other].choke();
            }
        }
        let played = NoteOn { pitch: p.source.root(), ..note };
        let v = &p.values[..p.len];
        match p.source {
            Source::Synth => self.synths[pad].note_on(played, v),
            // What a kick plays at random is drawn from where its note falls (`dsp::note_seed`): each
            // pad's from a place of its own, or kicks struck together would sound the same noise. A
            // drum knows which pad's it is.
            Source::Kick => self.kicks[pad].note_on(NoteOn { beat: note.beat + pad as f64 * 1e-6, ..played }, v),
            Source::Sample => self.samplers[pad].strike(v, samples, note.velocity as f64, self.now),
        }
    }

    /// Lets go of a pad's note, for the sounds that end with it.
    fn release(&mut self, pad: usize, note: NoteOn) {
        let p = self.kit.pads[pad];
        let off = NoteOn { pitch: p.source.root(), ..note };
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
                self.running[pattern] = self.running[pattern].filter(|r| !note.ends(r.end));
            } else {
                // From its first step on the next sample, for as long as the note lasts.
                self.running[pattern] = Some(Running { pattern, note: note.pitch, velocity: note.velocity, at: note.beat, end: note.end, from: None, struck: None, now: f64::NAN });
            }
            return;
        }
        let Some(pad) = self.kit.pad_for(note.pitch) else { return };
        if note.is_off() {
            self.release(pad, note);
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
            *r = r.filter(|r| r.end.is_infinite()).map(|r| Running { from: None, struck: None, ..r });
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
            self.samplers[pad].kill();
        }
    }

    fn rests(&self, ctx: &Context, _params: &[f32]) -> Option<super::rest::After> {
        let struck = self.pending.iter().any(Option::is_some) || self.running.iter().any(Option::is_some) || self.samplers.iter().any(|s| s.hits.iter().any(|h| h.active));
        let drums = self.synths.iter().map(|d| d.rests(ctx, &[])).chain(self.kicks.iter().map(|k| k.rests(ctx, &[])));
        drums.fold((!struck).then(|| super::rest::After::fed(6.5)), |all, one| Some(all?.and(one?)))
    }

    fn render(&mut self, ctx: &Context, params: &[f32], samples: &[Option<Arc<AudioBuffer>>], out: &mut Block) {
        self.play(ctx, params, samples, std::slice::from_mut(out));
    }

    /// Each pad into its own output, after its level and pan, for the parallel chains on them.
    fn render_outputs(&mut self, ctx: &Context, params: &[f32], samples: &[Option<Arc<AudioBuffer>>], outs: &mut [Block]) {
        self.play(ctx, params, samples, outs);
    }

    fn film(&self, films: &[bool]) -> Option<Film> {
        let pads = self.samplers.iter().zip(films).enumerate().filter(|(_, (_, film))| **film);
        let hits = pads.flat_map(|(pad, (sampler, _))| sampler.hits.iter().filter(|h| h.active && !h.fading).map(move |h| (pad, h)));
        hits.max_by_key(|(_, h)| h.struck).map(|(pad, h)| Film { sample: pad as u32, struck: h.struck, at: h.pos / h.rate })
    }
}

/// Pad `pad`'s gain on each side: its level and the volume, panned as a track is, as loud all told
/// wherever it is.
fn gains(params: &[f32], pad: usize) -> [f64; 2] {
    let level = param(params, dm::MIX.level(pad), 80.0) / 100.0 * db_to_gain(param(params, dm::VOLUME, 0.0));
    stereo::pan(param(params, dm::MIX.pan(pad), 0.0) / 100.0).map(|side| side * level)
}

impl DrumMachine {
    /// Strikes the steps of the patterns held that fall `pos` samples into the block, and says where
    /// in it the next ones do. Each starts its own clock at its first block and steps on the grid.
    fn strike_steps(&mut self, ctx: &Context, pos: usize, step_beats: f64, samples: &[Option<Arc<AudioBuffer>>]) -> usize {
        let block_end = ctx.beat + ctx.len as f64 * ctx.beats_per_sample;
        let mut next = ctx.len;
        for r in 0..PATTERNS {
            let Some(mut run) = self.running[r] else { continue };
            if ctx.beat >= run.end {
                self.running[r] = None;
                continue;
            }
            // A clip's pattern swings on the song's grid; one a key starts, from its own first step,
            // and it plays on where the song's clock jumps, as a loop comes round.
            let of_a_key = run.end.is_infinite();
            if of_a_key && pos == 0 && (ctx.beat - run.now).abs() > ctx.beats_per_sample {
                run.from = run.from.map(|from| from + ctx.beat - run.now);
                run.struck = run.struck.map(|struck| struck + ctx.beat - run.now);
            }
            run.now = block_end;
            let start = *run.from.get_or_insert(if of_a_key { ctx.beat } else { run.at.max(ctx.beat - 1e-9).min(block_end) });
            let groove = if of_a_key { crate::model::Groove { origin: start, ..ctx.swing } } else { ctx.swing };
            let from = groove.written(start);
            let steps_to = |beat: f64| (groove.written(beat) - from) / step_beats;
            loop {
                // The step after the last, but none that was to come before this block (the step
                // length may have changed, or the clock jumped).
                let after = run.struck.map_or(0.0, |struck| (steps_to(struck) + 1e-6).floor() + 1.0);
                let step = after.max((steps_to(ctx.beat - ctx.beats_per_sample) - 1e-6).ceil());
                let heard = |step: f64| groove.heard(from + step * step_beats);
                let beat = heard(step);
                if beat >= run.end - 1e-9 {
                    break;
                }
                // On the sample a note there is played on.
                let at = ((beat - ctx.beat) / ctx.beats_per_sample).round().max(0.0) as usize;
                if at > pos {
                    next = next.min(at);
                    break;
                }
                run.struck = Some(beat);
                let p = self.kit.patterns[run.pattern];
                for pad in 0..PADS {
                    let level = LEVELS[p.steps[pad][step as usize % p.length.max(1)] as usize % 4];
                    if level > 0.0 {
                        let note = NoteOn { pitch: self.kit.pads[pad].note, velocity: level * run.velocity, beat, end: heard(step + 1.0), channel: 0 };
                        self.hit(pad, note, sample(samples, pad));
                    }
                }
            }
            self.running[r] = Some(run);
        }
        next
    }

    /// Plays a block: each pad into `outs[pad]` when there is one for each, else all into the first.
    fn play(&mut self, ctx: &Context, params: &[f32], samples: &[Option<Arc<AudioBuffer>>], outs: &mut [Block]) {
        self.now = ctx.frame;
        for pad in 0..PADS {
            if let Some(note) = self.pending[pad].take() {
                self.hit(pad, note, sample(samples, pad));
            }
        }
        let step_beats = crate::model::note_value(param(params, dm::RATE, 4.0) as f32, param(params, dm::FEEL, 0.0) as f32).max(1e-3);
        // The volume and each pad's level and pan glide from where they were.
        // Each in its own output, whether it is heard is up to who mixes them.
        let split = outs.len() >= PADS;
        let to: [[f64; 2]; PADS] = std::array::from_fn(|pad| if split || dm::MIX.heard(params, pad) { gains(params, pad) } else { [0.0; 2] });
        let from = if self.gains[0][0].is_nan() { to } else { self.gains };
        self.gains = to;
        // Up to each step that falls in the block and on from it, so it sounds on its sample.
        let mut pos = 0;
        while pos < ctx.len {
            self.now = ctx.frame + pos as u64;
            let next = self.strike_steps(ctx, pos, step_beats, samples);
            let gone = pos as f64 * ctx.beats_per_sample;
            let part = Context { beat: ctx.beat + gone, position: if ctx.playing { ctx.position + gone } else { ctx.position }, frame: ctx.frame + pos as u64, len: next - pos, ..*ctx };
            for pad in 0..PADS {
                let p = self.kit.pads[pad];
                if p.len == 0 {
                    continue;
                }
                self.scratch.clear();
                let v = &p.values[..p.len];
                match p.source {
                    Source::Synth => self.synths[pad].render(&part, v, samples.get(pad..pad + 1).unwrap_or(&[]), &mut self.scratch),
                    // A kick's click can be the pad's sample.
                    Source::Kick => self.kicks[pad].render(&part, v, samples.get(pad..pad + 1).unwrap_or(&[]), &mut self.scratch),
                    Source::Sample => self.samplers[pad].render(&part, v, sample(samples, pad), &mut self.scratch),
                }
                let Some(out) = outs.get_mut(if split { pad } else { 0 }) else { return };
                for i in 0..part.len {
                    let share = (pos + i + 1) as f64 / ctx.len as f64;
                    let gain = |side: usize| from[pad][side] + (to[pad][side] - from[pad][side]) * share;
                    out.l[pos + i] += (self.scratch.l[i] as f64 * gain(0)) as f32;
                    out.r[pos + i] += (self.scratch.r[i] as f64 * gain(1)) as f32;
                }
            }
            pos = next;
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
        let window = at(0.3)..at(0.4);
        assert!(rms(&ringing[window.clone()]) > 0.005, "an open hat rings");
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
            machine.running[0].and_then(|r| r.struck).map(|struck| struck - start)
        };
        let mut frame = 0;
        for (beats, due, why) in [(0.30, 0.0, "straight, the second step would have come at 0.25"), (0.345, 1.0 / 3.0, "it comes at a third late"), (0.51, 0.5, "and the third on time")] {
            let struck = step_at(beats, &mut machine, &mut frame).unwrap();
            assert!((struck - due).abs() < 1e-6, "{struck} at {beats}: {why}");
        }
    }

    #[test]
    fn a_sample_pad_plays_its_sample_and_pan_places_it() {
        let tone: Vec<f32> = (0..4800).map(|i| (i as f32 * 0.05).sin() * 0.8).collect();
        let mut samples: Vec<Option<Arc<AudioBuffer>>> = vec![None; PADS];
        samples[15] = Some(Arc::new(AudioBuffer::new(48000, tone.clone(), tone)));
        let left = values(&[(dm::MIX.pan(15), -100.0)]);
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

    /// A block of 64 samples as the renderer gives it, starting at `beat`, at 120 bpm.
    fn context(beat: f64, frame: u64) -> Context {
        Context { sample_rate: RATE, beat, position: beat, beats_per_sample: 2.0 / RATE as f64, len: SLICE, tempo: 120.0, playing: true, frame, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 }
    }

    /// A machine whose first pattern strikes `pad` as `line` has it, and nothing else.
    fn striking(pad: usize, line: &str) -> DrumMachine {
        let mut kit = Kit::starter();
        kit.patterns[0].steps = [[0; MAX_STEPS]; PADS];
        kit.patterns[0].set_line(pad, line);
        let mut machine = DrumMachine::new();
        machine.follow_kit(&Compiled::new(&kit));
        machine
    }

    /// The samples of a machine whose last pad has `sample`.
    fn sampled(sample: Vec<f32>) -> Vec<Option<Arc<AudioBuffer>>> {
        let mut samples: Vec<Option<Arc<AudioBuffer>>> = vec![None; PADS];
        samples[15] = Some(Arc::new(AudioBuffer::new(RATE as u32, sample.clone(), sample)));
        samples
    }

    /// A machine whose sample pad has the settings in `edits`.
    fn sampler(edits: &[(usize, f32)]) -> DrumMachine {
        let mut kit = Kit::starter();
        let mut params = kit.pads[15].params(Source::Sample);
        for (i, v) in edits {
            params[*i].value = params[*i].normalize(*v);
        }
        kit.pads[15].set_params(Source::Sample, &params);
        let mut machine = DrumMachine::new();
        machine.follow_kit(&Compiled::new(&kit));
        machine
    }

    fn alike(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>() / (rms(a) * rms(b) * a.len() as f32)
    }

    #[test]
    fn a_pad_sounds_as_its_synth_does_alone() {
        // A pad gave its synth only the first 32 of its settings and left the rest as they start: an
        // acoustic snare had no snares (its spectrum centred at 217 Hz, where it is at 978), and no
        // pad its velocity's, flam's, drive's or output's settings, nor a kick its punch or rumble.
        assert!(Source::ALL.into_iter().all(|s| dm::template(s).len() <= VALUES));
        for preset in crate::presets::built_in("Drum Machine") {
            let mut d = Device::create("Drum Machine", Uid(1)).unwrap();
            preset.apply(&mut d);
            let kit = d.kit.unwrap();
            let params = values(&(0..PADS).flat_map(|pad| [(dm::MIX.level(pad), 100.0), (dm::MIX.pan(pad), 0.0)]).collect::<Vec<_>>());
            for (i, pad) in kit.pads.iter().enumerate() {
                let Some(alone) = pad.as_device(Uid(2), None) else { continue };
                let note = NoteOn { beat: 1.0, ..NoteOn::held(pad.note, 0.6) };
                let mut machine = DrumMachine::new();
                machine.follow_kit(&Compiled::new(&kit));
                let (l, r) = play(&mut machine, &params, &[], &[(0.0, note)], 0.1);
                let (mut synth, beat): (Box<dyn Instrument>, f64) = match pad.source {
                    Source::Synth => (Box::new(DrumSynth::on_pad(i)), 1.0),
                    _ => (Box::new(KickSynth::new()), 1.0 + i as f64 * 1e-6),
                };
                let own: Vec<f32> = alone.params.iter().map(|p| p.denormalize(p.value)).collect();
                synth.note_on(NoteOn { pitch: pad.source.root(), beat, ..note }, &own);
                for frame in 0..l.len() / SLICE {
                    let mut block = Block::default();
                    synth.render(&context(frame as f64 * SLICE as f64 / 24000.0, (frame * SLICE) as u64), &own, &[], &mut block);
                    let here = frame * SLICE..(frame + 1) * SLICE;
                    let off = l[here.clone()].iter().zip(&block.l).chain(r[here].iter().zip(&block.r)).fold(0f32, |m, (a, b)| m.max((a - b).abs()));
                    assert!(off < 1e-5, "{}'s {} is {off} off what its synth plays", preset.name, pad.name);
                }
            }
        }
    }

    #[test]
    fn a_patterns_steps_fall_on_their_sample() {
        // At 133 bpm a sixteenth is no whole number of blocks. Every step was struck at the start of
        // the block it fell in, up to 64 samples (1.4 ms) early.
        let mut click = vec![0.0; 64];
        click[0] = 1.0;
        let (params, samples) = (values(&[]), sampled(click));
        let mut machine = striking(15, "xxxxxxxxxxxxxxxx");
        machine.note_on(NoteOn { pitch: 24, velocity: 1.0, beat: 0.0, end: 4.0, channel: 0 }, &params);
        let bps = 133.0 / 60.0 / RATE as f64;
        let mut hits = Vec::new();
        for frame in (0..(4.0 / bps) as u64).step_by(SLICE) {
            let ctx = Context { beats_per_sample: bps, tempo: 133.0, ..context(frame as f64 * bps, frame) };
            let mut block = Block::default();
            machine.render(&ctx, &params, &samples, &mut block);
            hits.extend((0..SLICE).filter(|i| block.l[*i] > 0.3).map(|i| frame + i as u64));
        }
        assert_eq!(hits.len(), 16);
        for (step, hit) in hits.iter().enumerate() {
            let due = step as f64 * 0.25 / bps;
            assert!((*hit as f64 - due).abs() <= 0.5, "step {step} came at {hit}, due at {due:.1}");
        }
    }

    #[test]
    fn a_pattern_plays_what_its_steps_written_as_notes_would() {
        // Every hit of a pattern had the same noise, whatever step it was on: a snare's were all one
        // recording (alike by 1.000), where those of notes differ.
        let mut params = values(&[]);
        params[dm::RATE] = 2.0;
        let mut patterned = striking(2, "xxxx");
        let held = NoteOn { pitch: 24, velocity: 1.0, beat: 0.0, end: 4.0, channel: 0 };
        let (pattern, _) = play(&mut patterned, &params, &[], &[(0.0, held)], 2.0);
        let written: Vec<(f32, NoteOn)> = (0..4).map(|b| (b as f32 * 0.5, NoteOn { pitch: 38, velocity: LEVELS[2], beat: b as f64, end: b as f64 + 1.0, channel: 0 })).collect();
        let (notes, _) = play(&mut DrumMachine::new(), &params, &[], &written, 2.0);
        assert!(rms(&notes) > 0.01);
        assert!(pattern.iter().zip(&notes).all(|(a, b)| (a - b).abs() < 1e-6));
        let hit = |b: f32| &pattern[at(b * 0.5)..at(b * 0.5 + 0.1)];
        let same = alike(hit(0.0), hit(1.0));
        assert!(same < 0.6, "one hit is like the next by {same}, the drum itself aside");
    }

    #[test]
    fn pads_struck_together_have_noise_of_their_own() {
        // Both were the same noise, filtered: 0.41 alike, and 1.4 dB louder together than two sounds.
        let params = values(&[]);
        let hit = |note: u8| play(&mut DrumMachine::new(), &params, &[], &[(0.0, NoteOn { beat: 1.0, ..NoteOn::held(note, 1.0) })], 0.1).0;
        let same = alike(&hit(38), &hit(39));
        assert!(same.abs() < 0.1, "the snare and the clap are alike by {same}");
    }

    #[test]
    fn a_keys_pattern_plays_on_where_the_song_comes_round() {
        let params = values(&[]);
        let samples = sampled((0..480).map(|i| if i == 0 { 1.0 } else { 0.0 }).collect());
        // Live notes come with the beat they are played at, and no end.
        let key = NoteOn { beat: 1.0, ..NoteOn::held(24, 1.0) };
        // A loop of four beats, the key pressed on the second: it fell silent when the song came
        // round to before that, and stayed so.
        let mut machine = striking(15, "x...x...x...x...");
        machine.note_on(key, &params);
        let mut hits = Vec::new();
        for frame in (24000..10 * 24000u64).step_by(SLICE) {
            let mut block = Block::default();
            machine.render(&context(frame as f64 / 24000.0 % 4.0, frame), &params, &samples, &mut block);
            hits.extend((0..SLICE).filter(|i| block.l[*i] > 0.3).map(|i| frame + i as u64));
        }
        assert_eq!(hits, (1..10).map(|b| b * 24000).collect::<Vec<_>>(), "a hit on every beat");
        // Its swing is its own, from where the key was pressed: with the second sixteenth of each
        // pair late by a third, pressed on the song's second it swung the other way round.
        let mut machine = striking(15, "xxxxxxxxxxxxxxxx");
        machine.note_on(NoteOn { beat: 0.25, ..key }, &params);
        let swing = crate::model::Groove { origin: 0.0, unit: 0.25, amount: 1.0 };
        machine.render(&Context { swing, ..context(0.25, 0) }, &params, &samples, &mut Block::default());
        let mut frame = SLICE as u64;
        while machine.running[0].unwrap().struck == Some(0.25) {
            machine.render(&Context { swing, ..context(0.25 + frame as f64 / 24000.0, frame) }, &params, &samples, &mut Block::default());
            frame += SLICE as u64;
        }
        let second = machine.running[0].unwrap().struck.unwrap() - 0.25;
        assert!((second - 1.0 / 3.0).abs() < 1e-6, "the second step comes {second} beats after the first");
    }

    #[test]
    fn a_patterns_steps_may_change_length_as_it_plays() {
        // A roll: from quarters to 32nds and back. Going slower, no step was struck until the count
        // was back where it had been.
        let samples = sampled((0..480).map(|i| if i == 0 { 1.0 } else { 0.0 }).collect());
        let mut machine = striking(15, &"x".repeat(MAX_STEPS));
        let mut params = values(&[]);
        machine.note_on(NoteOn { pitch: 24, velocity: 1.0, beat: 0.0, end: 12.0, channel: 0 }, &params);
        let mut hits = [0; 3];
        for frame in (0..12 * 24000u64).step_by(SLICE) {
            let beat = frame as f64 / 24000.0;
            params[dm::RATE] = if (4.0..8.0).contains(&beat) { 5.0 } else { 2.0 };
            let mut block = Block::default();
            machine.render(&context(beat, frame), &params, &samples, &mut block);
            hits[(beat / 4.0) as usize] += block.l.iter().filter(|v| **v > 0.3).count();
        }
        assert_eq!(hits, [4, 32, 4]);
    }

    #[test]
    fn a_sample_plays_whole_until_a_decay_is_set() {
        // It fell over a decay of 2 s unless set otherwise: 8 dB down after 400 ms, 18 after 900.
        let tone: Vec<f32> = (0..48000).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        let level = |machine: &mut DrumMachine| {
            let (l, _) = play(machine, &values(&[]), &sampled(tone.clone()), &[(0.0, NoteOn::held(40, 1.0))], 1.0);
            20.0 * (rms(&l[at(0.85)..at(0.95)]) / rms(&l[at(0.05)..at(0.15)])).log10()
        };
        assert!(level(&mut sampler(&[])).abs() < 0.1, "as it is");
        let falling = level(&mut sampler(&[(dm::sample::DECAY, 2000.0)]));
        assert!((falling + 16.0).abs() < 0.2, "40 dB in its decay: {falling} dB over 800 ms of 2 s");
    }

    #[test]
    fn a_sample_pad_is_as_loud_as_its_gain_says() {
        let tone: Vec<f32> = (0..48000).map(|i| (i as f32 * 0.05).sin() * 0.005).collect();
        let level = |gain: f32| {
            let (l, _) = play(&mut sampler(&[(dm::sample::GAIN, gain)]), &values(&[]), &sampled(tone.clone()), &[(0.0, NoteOn::held(40, 1.0))], 0.5);
            20.0 * rms(&l[at(0.1)..at(0.4)]).log10()
        };
        for gain in [-12.0, 12.0, 36.0] {
            let turned = level(gain) - level(0.0);
            assert!((turned - gain).abs() < 0.05, "{gain} dB made it {turned:.2} dB louder");
        }
    }

    #[test]
    fn a_sample_pad_does_not_click() {
        // A low tone's top end where its hit is cut into: struck again it was cut off, a sample that
        // ends as it sounds stopped, and one started inside itself stepped in.
        let tone: Vec<f32> = (0..48000).map(|i| (std::f32::consts::TAU * 60.0 * i as f32 / RATE).sin() * 0.8).collect();
        let click = |machine: &mut DrumMachine, tone: &[f32], again: Option<f32>, from: f32| {
            let hits: Vec<(f32, NoteOn)> = [Some(0.02), again].into_iter().flatten().map(|t| (t, NoteOn::held(40, 1.0))).collect();
            let (l, _) = play(machine, &values(&[]), &sampled(tone.to_vec()), &hits, 0.5);
            let mut high = [super::super::dsp::Biquad::default(); 2];
            high.iter_mut().for_each(|h| h.highpass(2000.0, RATE as f64));
            let [a, b] = &mut high;
            let peak = l.iter().map(|v| b.run(a.run(*v as f64, 0), 0).abs()).skip(at(from)).fold(0.0, f64::max);
            20.0 * peak.log10()
        };
        let quarter = at(0.2042);
        let again = click(&mut sampler(&[]), &tone, Some(0.02 + 0.2042), 0.1);
        assert!(again < -35.0, "struck again at its crest, {again:.1} dB; it was -11");
        let ending = click(&mut sampler(&[]), &tone[..quarter], None, 0.1);
        assert!(ending < -30.0, "ending at its crest, {ending:.1} dB; it was -11");
        let inside = click(&mut sampler(&[(dm::sample::START, 100.0 * quarter as f32 / 48000.0)]), &tone, None, 0.0);
        assert!(inside < -22.0, "starting at its crest, {inside:.1} dB; it was -7");
    }

    #[test]
    fn a_pad_is_as_loud_wherever_it_is_panned() {
        // Panned, it only lost a side: 3 dB down at either end, 2 halfway, where a track or a layer
        // keeps its loudness.
        let power = |pan: f32| {
            let (l, r) = play(&mut DrumMachine::new(), &values(&[(dm::MIX.pan(7), pan)]), &[], &[(0.0, NoteOn::held(41, 1.0))], 0.2);
            10.0 * (rms(&l).powi(2) + rms(&r).powi(2)).log10()
        };
        for pan in [-100.0, -50.0, 50.0, 100.0] {
            let off = power(pan) - power(0.0);
            assert!(off.abs() < 0.1, "panned {pan}: {off:.2} dB from the middle's");
        }
    }

    /// The loudest 100 ms of a sound, K-weighted, in dB.
    fn loudness(l: &[f32], r: &[f32]) -> f64 {
        let mut power = super::super::meter::KPower::new(RATE as f64);
        10.0 * l.iter().zip(r).filter_map(|(l, r)| power.feed([*l as f64, *r as f64])).fold(1e-12, f64::max).log10()
    }

    #[test]
    fn a_kits_drums_are_in_balance() {
        // Every pad was as high as the others, at its peak: an open hat 5 dB louder than the 909's
        // kick and a crash 2 dB, a closed hat only 5 dB under it, and the kits' beats went up to
        // 5.9 dB over full scale.
        let mut kits: Vec<Device> = crate::presets::built_in("Drum Machine").into_iter().map(|p| {
            let mut d = Device::create("Drum Machine", Uid(1)).unwrap();
            p.apply(&mut d);
            d
        }).collect();
        kits.push(Device::create("Drum Machine", Uid(1)).unwrap());
        for d in &kits {
            let name = d.preset.as_deref().unwrap_or("the first kit");
            let params: Vec<f32> = d.params.iter().map(|p| p.denormalize(p.value)).collect();
            let kit = d.kit.as_ref().unwrap();
            let played = |note: NoteOn, seconds: f32| {
                let mut machine = DrumMachine::new();
                machine.follow_kit(&Compiled::new(kit));
                play(&mut machine, &params, &[], &[(0.0, note)], seconds)
            };
            let loud = |note: u8| {
                let (l, r) = played(NoteOn { beat: 1.0, ..NoteOn::held(note, 1.0) }, 0.5);
                loudness(&l, &r)
            };
            let kick = loud(36);
            for (note, least, most) in [(42, -16.0, -7.0), (46, -11.0, -4.0), (49, -8.0, -2.0), (51, -13.0, -6.0)] {
                let off = loud(note) - kick;
                assert!((least..most).contains(&off), "{name}: {} is {off:.1} dB against the kick", kit.pads[kit.pad_for(note).unwrap()].name);
            }
            for pattern in &kit.patterns {
                let (l, r) = played(NoteOn { pitch: pattern.note, velocity: 1.0, beat: 0.0, end: 8.0, channel: 0 }, 4.0);
                let peak = l.iter().chain(&r).fold(0f32, |m, v| m.max(v.abs()));
                assert!(peak < 1.55, "{name}: the pattern on {} reaches {peak}", pattern.note);
            }
        }
    }
}
