use std::f64::consts::{FRAC_1_SQRT_2, PI, TAU};

use crate::model::eq;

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
    /// 0 for an ordinary note. Notes with their own expression (MPE input, slides) each get a member
    /// channel, 1 to 15, that their [`Expression`]s address.
    pub channel: u8,
}

impl NoteOn {
    pub fn held(pitch: u8, velocity: f32) -> Self {
        Self { pitch, velocity: velocity.max(1.0 / 127.0), beat: f64::NEG_INFINITY, end: f64::INFINITY, channel: 0 }
    }

    pub fn off(pitch: u8) -> Self {
        Self { pitch, velocity: 0.0, beat: f64::NEG_INFINITY, end: f64::NEG_INFINITY, channel: 0 }
    }

    pub fn on_channel(self, channel: u8) -> Self {
        Self { channel, ..self }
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
            notes: [NoteOn::off(0); 128],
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

#[derive(Clone, Copy)]
pub struct Context {
    pub sample_rate: f32,
    /// The clock events are timed by: the song's beat while playing; stopped, a clock of its own
    /// that keeps live notes' effects (an arpeggiator's steps) moving.
    pub beat: f64,
    /// Where the song is: the same as `beat` while playing, the playhead while stopped. What
    /// plugins are told as the song position.
    pub position: f64,
    pub beats_per_sample: f64,
    /// How far behind `beat` what comes out of the speakers now is, in beats: the device's output
    /// delay and the mix's latency. A note played live now was played to what was heard, that much
    /// before `beat`.
    pub behind: f64,
    pub len: usize,
    pub tempo: f64,
    pub playing: bool,
    pub frame: u64,
    pub scale: u16,
    /// How the section at the playhead swings: what is written at a beat is heard at
    /// `swing.heard` of it.
    pub swing: crate::model::Groove,
    /// The most times faster than the output a built-in device may run what it shapes: 1, 2 or 4,
    /// as the settings ask (see `config::Oversampling`).
    pub oversample: usize,
}

pub use crate::model::ExpressionKind;

/// Expression for the notes on `channel`, or for every note when `channel` is 0.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Expression {
    pub channel: u8,
    pub kind: ExpressionKind,
    pub value: f32,
}

/// The pitch-bend range MPE member channels use, in semitones.
pub const MPE_BEND_RANGE: f32 = 48.0;

impl Expression {
    /// The MIDI message an MPE instrument expects for this.
    pub fn message(self) -> [u8; 3] {
        let ch = self.channel & 15;
        match self.kind {
            ExpressionKind::Pitch => {
                let range = if self.channel == 0 { 2.0 } else { MPE_BEND_RANGE };
                let v = (8192.0 + self.value / range * 8192.0).round().clamp(0.0, 16383.0) as u16;
                [0xE0 | ch, (v & 127) as u8, (v >> 7) as u8]
            }
            ExpressionKind::Pressure => [0xD0 | ch, (self.value.clamp(0.0, 1.0) * 127.0).round() as u8, 0],
            ExpressionKind::Timbre => [0xB0 | ch, 74, (self.value.clamp(0.0, 1.0) * 127.0).round() as u8],
            ExpressionKind::Pan => [0xB0 | ch, 10, ((self.value.clamp(-1.0, 1.0) + 1.0) * 63.5).round() as u8],
        }
    }
}

pub struct ExpressionBuffer {
    items: [Expression; 64],
    len: usize,
}

impl Default for ExpressionBuffer {
    fn default() -> Self {
        Self { items: [Expression { channel: 0, kind: ExpressionKind::Pitch, value: 0.0 }; 64], len: 0 }
    }
}

impl ExpressionBuffer {
    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// Adds an expression, replacing an earlier one for the same channel and kind so a full block
    /// keeps the latest value of each.
    pub fn push(&mut self, e: Expression) {
        if let Some(old) = self.items[..self.len].iter_mut().find(|o| o.channel == e.channel && o.kind == e.kind) {
            *old = e;
        } else if self.len < self.items.len() {
            self.items[self.len] = e;
            self.len += 1;
        }
    }

    pub fn as_slice(&self) -> &[Expression] {
        &self.items[..self.len]
    }
}

/// A parameter a note's expression moves for that note alone: which, by which expression, how far
/// at the expression's full (a share of its whole range, either way), and how its knob runs.
#[derive(Clone, Copy, Debug)]
pub struct Route {
    pub param: usize,
    pub source: crate::model::ModSource,
    pub amount: f32,
    pub scale: crate::model::ParamScale,
}

/// The routes an instrument was given, ready for its notes: how each parameter they move runs
/// over its knob.
pub struct Routes<'a> {
    list: &'a [Route],
    scales: [Option<crate::model::ParamScale>; MOST_PARAMS],
}

impl<'a> Routes<'a> {
    pub fn new(list: &'a [Route]) -> Self {
        let mut scales = [None; MOST_PARAMS];
        for r in list.iter().filter(|r| r.param < MOST_PARAMS) {
            scales[r.param] = Some(r.scale);
        }
        Self { list, scales }
    }

    /// What one note's expressions do: its pressure (0 to 1), timbre (−1 to 1 around its middle)
    /// and pitch bend in semitones.
    pub fn note(&self, pressure: f64, timbre: f64, bend: f64) -> NoteShift<'_> {
        let mut shift = [0f32; MOST_PARAMS];
        for r in self.list.iter().filter(|r| r.param < MOST_PARAMS) {
            let by = match r.source {
                crate::model::ModSource::Pressure => pressure.clamp(0.0, 1.0),
                crate::model::ModSource::Timbre => timbre.clamp(-1.0, 1.0),
                crate::model::ModSource::Pitch => (bend / 12.0).clamp(-1.0, 1.0),
                crate::model::ModSource::Cycle => 0.0,
            };
            shift[r.param] += r.amount * by as f32;
        }
        let moved = self.list.iter().any(|r| r.param < MOST_PARAMS && shift[r.param] != 0.0);
        NoteShift { routes: self, shift, moved }
    }

    pub fn moves(&self, param: usize) -> bool {
        self.list.iter().any(|r| r.param == param)
    }
}

/// How far one note's expressions move each parameter, as a share of its range.
pub struct NoteShift<'a> {
    routes: &'a Routes<'a>,
    shift: [f32; MOST_PARAMS],
    moved: bool,
}

impl NoteShift<'_> {
    /// Parameter `index` for this note: `knob`, where its knob is, moved by the note's expressions.
    pub fn value(&self, index: usize, knob: f64) -> f64 {
        match self.routes.scales.get(index).copied().flatten() {
            Some(scale) if self.shift[index] != 0.0 => scale.denormalize((scale.normalize(knob as f32) + self.shift[index]).clamp(0.0, 1.0)) as f64,
            _ => knob,
        }
    }

    /// Whether the note's expressions move anything.
    pub fn moved(&self) -> bool {
        self.moved
    }
}

pub trait Instrument: Send {
    fn note_on(&mut self, note: NoteOn, params: &[f32]);
    /// The parameters each note's expressions move, for an instrument that plays them note by
    /// note; given before each block.
    fn express(&mut self, _routes: &[Route]) {}
    /// The device's step pattern, for an instrument that plays one; given before each block.
    fn follow_pattern(&mut self, _pattern: &crate::model::Pattern) {}
    /// The device's kit, for a drum machine; given before each block.
    fn follow_kit(&mut self, _kit: &super::drum_machine::Compiled) {}
    /// The device's drawn cycle, for an instrument that reads one (the Polysynth's additive
    /// oscillators' table); given before each block.
    fn follow_cycle(&mut self, _cycle: &crate::model::Cycle) {}
    /// The tuning the device plays in from a scale file, its degrees in cents; given before each
    /// block, None without one.
    fn follow_tuning(&mut self, _cents: Option<&std::sync::Arc<Vec<f64>>>) {}
    /// Cuts off what is sounding, quickly but without a click: another pad in its choke group hit.
    fn choke(&mut self) {
        self.kill_all();
    }
    fn expression(&mut self, _e: Expression) {}
    fn release_all(&mut self);
    fn release_timed(&mut self) {
        self.release_all();
    }
    fn kill_all(&mut self);
    fn render(&mut self, ctx: &Context, params: &[f32], samples: &[Option<std::sync::Arc<crate::audio_data::AudioBuffer>>], out: &mut Block);
    /// Renders each of its outputs into its own block, for the parallel chains on them; a device
    /// with one output renders into the first.
    fn render_outputs(&mut self, ctx: &Context, params: &[f32], samples: &[Option<std::sync::Arc<crate::audio_data::AudioBuffer>>], outs: &mut [Block]) {
        if let Some(out) = outs.first_mut() {
            self.render(ctx, params, samples, out);
        }
    }
    /// Weighs `output` as it comes out of its parallel chain, before the outputs are mixed: a
    /// layer's level and pan; most leave it as it is.
    fn mix_output(&mut self, _ctx: &Context, _params: &[f32], _output: usize, _block: &mut Block) {}

    /// What oscillator `osc`'s grains are doing, for its picture, when it plays grains.
    fn grains(&self, _osc: usize) -> Option<super::synth::GrainView> {
        None
    }
}

pub trait Effect: Send {
    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block);
    /// The device's cycle, for an effect shaped by one; given before each block.
    fn follow(&mut self, _cycle: &crate::model::Cycle) {}
    fn process_keyed(&mut self, ctx: &Context, params: &[f32], buf: &mut Block, _key: Option<&Block>) {
        self.process(ctx, params, buf);
    }
    /// With the device's samples too: a reverb's impulse response.
    fn process_with(&mut self, ctx: &Context, params: &[f32], buf: &mut Block, key: Option<&Block>, _samples: &[Option<std::sync::Arc<crate::audio_data::AudioBuffer>>]) {
        self.process_keyed(ctx, params, buf, key);
    }
    fn probe(&self) -> Option<super::Probe> {
        None
    }
    /// Splits `input` into its outputs, for the parallel chains on them; an effect with one output
    /// gives the first what it makes of it.
    fn split(&mut self, ctx: &Context, params: &[f32], input: &Block, outs: &mut [Block]) {
        if let Some(out) = outs.first_mut() {
            *out = input.clone();
            self.process(ctx, params, out);
        }
    }
    /// Weighs `output` as it comes out of its parallel chain, before the outputs are mixed: a
    /// layer's level and pan; most leave it as it is.
    fn mix_output(&mut self, _ctx: &Context, _params: &[f32], _output: usize, _block: &mut Block) {}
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
    fn process(&mut self, ctx: &Context, notes: &[NoteOn], params: &[f32], buf: &mut Block, key: Option<&Block>);
    fn release_all(&mut self);
    fn stop(&mut self);
    fn midi(&mut self, _message: [u8; 3]) {}
    /// Per-note expression for a note on a member channel; only called with `channel` above 0.
    fn expression(&mut self, e: Expression) {
        self.midi(e.message());
    }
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
        "Polysynth" => Processor::Instrument(Box::new(super::synth::Polysynth::new(sample_rate as f64))),
        "Kick Synth" => Processor::Instrument(Box::new(super::kick::KickSynth::new())),
        "Drum Synth" => Processor::Instrument(Box::new(super::drum::DrumSynth::new())),
        "Acid Synth" => Processor::Instrument(Box::new(super::acid::AcidSynth::new())),
        "String Synth" => Processor::Instrument(Box::new(super::strings::StringSynth::new(sample_rate))),
        "Wind Synth" => Processor::Instrument(Box::new(super::winds::WindSynth::new(sample_rate))),
        "Drum Machine" => Processor::Instrument(Box::new(super::drum_machine::DrumMachine::new())),
        "Instrument Layer" => Processor::Instrument(Box::<super::layer::InstrumentLayer>::default()),
        "Audio Layer" => Processor::Effect(Box::<super::layer::AudioLayer>::default()),
        "Distortion" => Processor::Effect(Box::new(super::distortion::Distortion::new())),
        "Transpose" => Processor::NoteEffect(Box::new(Transpose)),
        "Arpeggiator" => Processor::NoteEffect(Box::new(Arpeggiator::default())),
        "Quantize" => Processor::NoteEffect(Box::new(Quantize::new())),
        "Key Filter" => Processor::NoteEffect(Box::new(KeyFilter::default())),
        "EQ" => Processor::Effect(Box::new(Eq::new(sample_rate as f64))),
        "Compressor" => Processor::Effect(Box::new(Compressor::new(sample_rate as f64))),
        "Limiter" => Processor::Effect(Box::new(Limiter::new(sample_rate as f64))),
        "Transient Shaper" => Processor::Effect(Box::new(TransientShaper::new(sample_rate as f64))),
        "Scope" => Processor::Effect(Box::new(super::scope::Pass)),
        "Ducker" => Processor::Effect(Box::new(Ducker::default())),
        "Chorus" => Processor::Effect(Box::new(super::chorus::Chorus::new(sample_rate as f64))),
        "Delay" => Processor::Effect(Box::new(Delay::new(sample_rate as f64))),
        "Reverb" => Processor::Effect(Box::new(super::reverb::Reverb::new(sample_rate as f64))),
        "Time" => Processor::Effect(Box::new(super::time::Time::new(sample_rate as f64))),
        "Multiband" => Processor::Effect(Box::new(Multiband::new(sample_rate as f64))),
        "Band Split" => Processor::Effect(Box::new(super::split::BandSplit::new(sample_rate as f64))),
        _ => return None,
    })
}

/// Where what a note plays at random (noise, unison phases, grains) starts: from where the note
/// falls in the song and its pitch, so every copy of an instrument plays it the same, whatever it
/// played before, and a render as it played live. Never 0, which xorshift would keep.
pub fn note_seed(note: &NoteOn) -> u32 {
    let mut h = note.beat.to_bits() ^ ((note.pitch as u64) << 56) ^ 0x9E37_79B9_7F4A_7C15;
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^= h >> 33;
    h = h.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    h ^= h >> 33;
    (h as u32) | 1
}

/// The next white noise sample from `state`, from -1 to 1.
pub fn white(state: &mut u32) -> f64 {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
    *state as f64 / u32::MAX as f64 * 2.0 - 1.0
}

/// The output's last guard: as it is up to 0.9, then bent smoothly toward 1 rather than cut off there,
/// so what goes over is softened instead of clipped hard.
pub fn soft_clip(x: f32) -> f32 {
    const KNEE: f32 = 0.9;
    let a = x.abs();
    if a <= KNEE { x } else { x.signum() * (KNEE + (1.0 - KNEE) * ((a - KNEE) / (1.0 - KNEE)).tanh()) }
}

pub fn db_to_gain(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

/// The correction that takes the step out of a naive saw or square where it jumps: `t` is where the
/// wave is in its cycle (0 to 1), `dt` how far it moves a sample. Added at the jump up, taken away
/// at a jump down, it rounds the step over the samples either side, so it doesn't fold back.
pub(super) fn blep(t: f64, dt: f64) -> f64 {
    if t < dt {
        let x = t / dt;
        2.0 * x - x * x - 1.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        x * x + 2.0 * x + 1.0
    } else {
        0.0
    }
}

pub(super) fn midi_hz(pitch: f64) -> f64 {
    440.0 * 2f64.powf((pitch - 69.0) / 12.0)
}

/// Parameter `index` as the device computes with it (64 bit), or `fallback` when there is none.
pub(super) fn param(params: &[f32], index: usize, fallback: f64) -> f64 {
    params.get(index).map_or(fallback, |v| *v as f64)
}

/// Each parameter of a device as it was at the end of the last block, so the next can glide from
/// there to where it is now rather than stepping: an automated or modulated gain or cutoff would
/// otherwise move every 64 samples, buzzing at the block rate.
pub(super) struct Glides {
    /// Each one's value at the last block's end; NaN before there was one.
    last: [f64; MOST_PARAMS],
}

/// More parameters than a built-in device has.
const MOST_PARAMS: usize = 320;

impl Glides {
    pub(super) fn new() -> Self {
        Self { last: [f64::NAN; MOST_PARAMS] }
    }

    /// Starts a block of `len` samples with `params`, gliding from each one's value at the last.
    pub(super) fn begin<'a>(&mut self, params: &'a [f32], len: usize) -> Glide<'a> {
        let mut from = [0.0; MOST_PARAMS];
        for (i, (to, last)) in params.iter().zip(&mut self.last).enumerate() {
            from[i] = if last.is_nan() { *to as f64 } else { *last };
            *last = *to as f64;
        }
        Glide { from, to: params, len: len.max(1) as f64 }
    }
}

/// A block's parameters, each gliding from where it was to where it is.
pub(super) struct Glide<'a> {
    from: [f64; MOST_PARAMS],
    to: &'a [f32],
    len: f64,
}

impl Glide<'_> {
    /// Parameter `index` at sample `i` of the block (where it is asked to be by the block's last),
    /// or `fallback` when the device has none.
    pub(super) fn at(&self, index: usize, i: usize, fallback: f64) -> f64 {
        let Some(to) = self.to.get(index).filter(|_| index < MOST_PARAMS).map(|v| *v as f64) else { return fallback };
        let from = self.from[index];
        from + (to - from) * ((i + 1) as f64 / self.len).min(1.0)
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
        let step_len = crate::model::note_value(param(params, 0, 4.0) as f32, param(params, 3, 0.0) as f32);
        let gate = (param(params, 1, 50.0) / 100.0).clamp(0.05, 1.0);
        let octaves = param(params, 2, 1.0).round().clamp(1.0, 4.0) as usize;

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

        // The steps are on the grid, so they swing: stepped straight, heard swung.
        let groove = ctx.swing;
        let end = ctx.beat + ctx.len as f64 * ctx.beats_per_sample;
        let mut t = step_after(ctx.beat, step_len, &groove);
        while t < end {
            let count = self.held.len * octaves;
            let index = (self.step as usize) % count;
            let note = self.held.notes[index % self.held.len];
            let octave = (index / self.held.len) as i32;
            output.push(NoteOn {
                pitch: (note.pitch as i32 + octave * 12).clamp(0, 127) as u8,
                velocity: note.velocity,
                beat: t,
                end: steps_on(t, step_len * gate, &groove),
                channel: note.channel,
            });
            self.step += 1;
            t = steps_on(t, step_len, &groove);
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

/// The grid line at or after `t`, heard as `groove` swings it: the next step of an arpeggio.
pub fn step_after(t: f64, grid: f64, groove: &crate::model::Groove) -> f64 {
    groove.heard((groove.written(t) / grid).ceil() * grid)
}

/// `length` of the grid on from the step heard at `t`, heard as `groove` swings it: where a step's
/// gate closes, or the step after it.
pub fn steps_on(t: f64, length: f64, groove: &crate::model::Groove) -> f64 {
    groove.heard(groove.written(t) + length)
}

/// The grid line (in written time, where the grid is straight) a note played live at `t` was
/// meant for: the one before it when it came no more than `forgiveness` of the grid after it, only
/// late, else the one after, which it waits for. At half the grid it is the nearest.
pub fn live_line(t: f64, grid: f64, forgiveness: f64) -> f64 {
    let steps = t / grid;
    let line = if steps - steps.floor() <= forgiveness { steps.floor() } else { steps.ceil() };
    line * grid
}

pub fn snap_length(length: f64, grid: f64, amount: f64) -> f64 {
    let snapped = (length / grid).round().max(1.0) * grid;
    length + (snapped - length) * amount
}

impl NoteEffect for Quantize {
    fn process(&mut self, ctx: &Context, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        let grid = crate::model::note_value(param(params, 0, 4.0) as f32, param(params, 3, 0.0) as f32);
        let amount = (param(params, 1, 100.0) / 100.0).clamp(0.0, 1.0);
        let swing = ctx.swing;
        let length = (param(params, 2, 0.0) / 100.0).clamp(0.0, 1.0);
        let forgiveness = (param(params, 4, 10.0) / 100.0).clamp(0.0, 0.5);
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
            let target = if n.end.is_infinite() {
                // Played live, to what was heard: the line it was meant for is judged there, and one
                // already gone by (a late note's, or an early one's the output's delay has passed)
                // is as near as it gets now.
                let heard = ctx.beat - ctx.behind;
                heard + (swing.heard(live_line(swing.written(heard), grid, forgiveness)) - heard) * amount
            } else {
                at + (swing.snap(at, grid) - at) * amount
            };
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
        if param(params, 1, 100.0) > 0.0 { crate::model::note_value(param(params, 0, 4.0) as f32, param(params, 3, 0.0) as f32) } else { 0.0 }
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

/// The pitch a note plays at after Key Filters in `modes`, one after the other, with the scale
/// `mask`: None where one of them drops it.
pub fn key_filtered(pitch: u8, mask: u16, modes: &[usize]) -> Option<u8> {
    modes.iter().try_fold(pitch, |p, mode| snap_to_scale(p, mask, *mode))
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
pub(super) struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: [f64; 2],
    z2: [f64; 2],
}

impl Biquad {
    /// One with these coefficients, `a[0]` the one the rest are divided by.
    pub(super) fn with(b: [f64; 3], a: [f64; 3]) -> Self {
        let mut biquad = Self::default();
        biquad.set(b[0], b[1], b[2], a[0], a[1], a[2]);
        biquad
    }

    fn set(&mut self, b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) {
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    /// The textbook (RBJ) band an EQ band at 12 dB an octave is, for its tests.
    #[cfg(test)]
    fn low_shelf(&mut self, freq: f64, gain_db: f64, q: f64, sr: f64) {
        let a = 10f64.powf(gain_db / 40.0);
        let w = TAU * freq / sr;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * q);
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

    /// The textbook (RBJ) band an EQ band at 12 dB an octave is, for its tests.
    #[cfg(test)]
    fn high_shelf(&mut self, freq: f64, gain_db: f64, q: f64, sr: f64) {
        let a = 10f64.powf(gain_db / 40.0);
        let w = TAU * freq / sr;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * q);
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

    /// The textbook (RBJ) band an EQ band at 12 dB an octave is, for its tests.
    #[cfg(test)]
    fn peak(&mut self, freq: f64, gain_db: f64, q: f64, sr: f64) {
        let a = 10f64.powf(gain_db / 40.0);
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

    pub(super) fn lowpass(&mut self, freq: f64, sr: f64) {
        self.lowpass_q(freq, std::f64::consts::FRAC_1_SQRT_2, sr);
    }

    pub(super) fn highpass(&mut self, freq: f64, sr: f64) {
        self.highpass_q(freq, std::f64::consts::FRAC_1_SQRT_2, sr);
    }

    pub(super) fn lowpass_q(&mut self, freq: f64, q: f64, sr: f64) {
        let w = TAU * freq.clamp(10.0, sr * 0.45) / sr;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * q);
        self.set((1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha);
    }

    fn highpass_q(&mut self, freq: f64, q: f64, sr: f64) {
        let w = TAU * freq.clamp(10.0, sr * 0.45) / sr;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * q);
        self.set((1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha);
    }

    /// Two poles `radius` from the centre either side of `freq`, and `gain` in: a resonance.
    pub(super) fn resonator(&mut self, freq: f64, radius: f64, gain: f64, sr: f64) {
        let theta = TAU * freq / sr;
        self.set(gain, 0.0, 0.0, 1.0, -2.0 * radius * theta.cos(), radius * radius);
    }

    /// Passes `freq` as it is and less either side, the more so the higher `q`.
    pub(super) fn bandpass(&mut self, freq: f64, q: f64, sr: f64) {
        self.analog([0.0, 1.0 / q, 0.0], [1.0, 1.0 / q, 1.0], freq, sr);
    }

    /// An analog section, (b2 s² + b1 s + b0) / (a2 s² + a1 s + a0) with its frequencies as
    /// multiples of `freq`, made digital by the bilinear transform with `freq` where it belongs.
    pub(super) fn analog(&mut self, b: [f64; 3], a: [f64; 3], freq: f64, sr: f64) {
        let k = (PI * freq.clamp(10.0, sr * 0.45) / sr).tan();
        let z = |[c2, c1, c0]: [f64; 3]| (c2 + c1 * k + c0 * k * k, 2.0 * (c0 * k * k - c2), c2 - c1 * k + c0 * k * k);
        let ((b0, b1, b2), (a0, a1, a2)) = (z(b), z(a));
        self.set(b0, b1, b2, a0, a1, a2);
    }

    /// An analog first-order section, (b1 s + b0) / (a1 s + a0), made digital as `analog` does. Its
    /// own order, rather than a second-order section with a pole and a zero cancelling at Nyquist.
    pub(super) fn analog_first(&mut self, [b1, b0]: [f64; 2], [a1, a0]: [f64; 2], freq: f64, sr: f64) {
        let k = (PI * freq.clamp(10.0, sr * 0.45) / sr).tan();
        self.set(b1 + b0 * k, b0 * k - b1, 0.0, a1 + a0 * k, a0 * k - a1, 0.0);
    }

    /// How much it passes `freq`, and how many samples it holds it back by (its phase delay there).
    pub(super) fn at(&self, freq: f64, sr: f64) -> (f64, f64) {
        let w = TAU * freq / sr;
        let num = rustfft::num_complex::Complex64::new(self.b0 + self.b1 * w.cos() + self.b2 * (2.0 * w).cos(), -(self.b1 * w.sin() + self.b2 * (2.0 * w).sin()));
        let den = rustfft::num_complex::Complex64::new(1.0 + self.a1 * w.cos() + self.a2 * (2.0 * w).cos(), -(self.a1 * w.sin() + self.a2 * (2.0 * w).sin()));
        let h = num / den;
        (h.norm(), -h.arg() / w)
    }

    /// Gain in dB at a frequency.
    fn response(&self, freq: f64, sr: f64) -> f64 {
        let w = TAU * freq / sr;
        let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
        let (nr, ni) = (self.b0 + self.b1 * c1 + self.b2 * c2, -(self.b1 * s1 + self.b2 * s2));
        let (dr, di) = (1.0 + self.a1 * c1 + self.a2 * c2, -(self.a1 * s1 + self.a2 * s2));
        10.0 * ((nr * nr + ni * ni) / (dr * dr + di * di).max(1e-12)).max(1e-12).log10()
    }

    pub(super) fn run(&mut self, x: f64, ch: usize) -> f64 {
        let y = self.b0 * x + self.z1[ch];
        self.z1[ch] = self.b1 * x - self.a1 * y + self.z2[ch];
        self.z2[ch] = self.b2 * x - self.a2 * y;
        y
    }
}

/// The most biquads an EQ band runs: a band-pass or a flat-topped bell at 48 dB an octave.
const SECTIONS: usize = 8;

/// An EQ band as biquads one after another, designed from analog sections.
#[derive(Default, Clone, Copy)]
struct Cascade {
    sections: [Biquad; SECTIONS],
    count: usize,
}

impl Cascade {
    fn push(&mut self, b: [f64; 3], a: [f64; 3], freq: f64, sr: f64) {
        if self.count < SECTIONS {
            self.sections[self.count].analog(b, a, freq, sr);
            self.count += 1;
        }
    }

    /// A Butterworth shelf of `order` at `freq` (its step halfway there, in dB), `gain` dB below
    /// it for a low shelf, above it for a high one: its poles and zeros on circles either side of
    /// `freq`, the gain's `order`-th root apart, so the step is as steep as a filter of that order.
    /// The sharpest section's damping goes as `q` has it (Butterworth at 0.707); at order 2 it is
    /// the textbook shelf.
    fn shelf(&mut self, high: bool, freq: f64, gain: f64, q: f64, order: usize, sr: f64) {
        let g = 10f64.powf(gain / 20.0);
        let g = if high { 1.0 / g } else { g };
        let (rz, rp) = (g.powf(0.5 / order as f64), g.powf(-0.5 / order as f64));
        let first = self.count;
        for (zeta, second) in butterworth(order, q) {
            if second {
                self.push([1.0, 2.0 * zeta * rz, rz * rz], [1.0, 2.0 * zeta * rp, rp * rp], freq, sr);
            } else {
                self.push([0.0, 1.0, rz], [0.0, 1.0, rp], freq, sr);
            }
        }
        // A high shelf is a low one of the inverse gain, lifted by the gain.
        if high && first < self.count {
            let s = &mut self.sections[first];
            let lift = 1.0 / g;
            (s.b0, s.b1, s.b2) = (s.b0 * lift, s.b1 * lift, s.b2 * lift);
        }
    }

    /// Sets the band, keeping what its sections hold.
    fn set(&mut self, band: &EqBand, sr: f64) {
        let freq = (band.freq as f64).clamp(10.0, sr * 0.45);
        let (gain, q) = (band.gain as f64, (band.q as f64).max(0.05));
        let order = ((band.slope / 6.0).round() as usize).clamp(1, SECTIONS);
        self.count = 0;
        match band.kind {
            eq::LOW_SHELF | eq::HIGH_SHELF => self.shelf(band.kind == eq::HIGH_SHELF, freq, gain, q, order, sr),
            eq::LOW_CUT | eq::HIGH_CUT => {
                let low = band.kind == eq::HIGH_CUT;
                for (zeta, second) in butterworth(order, q) {
                    match (second, low) {
                        (true, true) => self.push([0.0, 0.0, 1.0], [1.0, 2.0 * zeta, 1.0], freq, sr),
                        (true, false) => self.push([1.0, 0.0, 0.0], [1.0, 2.0 * zeta, 1.0], freq, sr),
                        (false, true) => self.push([0.0, 0.0, 1.0], [0.0, 1.0, 1.0], freq, sr),
                        (false, false) => self.push([0.0, 1.0, 0.0], [0.0, 1.0, 1.0], freq, sr),
                    }
                }
            }
            eq::BAND_PASS => {
                // A section falls 6 dB an octave each side; as many as the slope takes, each wider so
                // they still pass half the power a Q's width apart.
                let q = q * (2f64.powf(1.0 / order as f64) - 1.0).sqrt();
                for _ in 0..order {
                    self.push([0.0, 1.0 / q, 0.0], [1.0, 1.0 / q, 1.0], freq, sr);
                }
            }
            eq::NOTCH => {
                // Deeper and squarer the steeper: a notch for each 12 dB an octave, each narrower so
                // they still let through half the power a Q's width apart.
                let n = order.div_ceil(2);
                let half = 2f64.powf(-1.0 / n as f64);
                let q = q * (half / (1.0 - half)).sqrt();
                for _ in 0..n {
                    self.push([1.0, 0.0, 1.0], [1.0, 1.0 / q, 1.0], freq, sr);
                }
            }
            _ if order == 2 => {
                let a = 10f64.powf(gain / 40.0);
                self.push([1.0, a / q, 1.0], [1.0, 1.0 / (a * q), 1.0], freq, sr);
            }
            _ => self.band_shelf(freq, gain, q, order, sr),
        }
    }

    /// A bell at another slope than 12: the band a Q's width either side of `freq` lifted or cut
    /// flat across by two shelves of `order`, made up so `freq` has the whole `gain` though their
    /// steps overlap.
    fn band_shelf(&mut self, freq: f64, gain: f64, q: f64, order: usize, sr: f64) {
        let low = freq * ((1.0 + 0.25 / (q * q)).sqrt() - 0.5 / q);
        let high = freq * freq / low;
        let mut shelves = gain;
        for _ in 0..8 {
            self.count = 0;
            self.shelf(false, high, shelves, FRAC_1_SQRT_2, order, sr);
            self.shelf(false, low, -shelves, FRAC_1_SQRT_2, order, sr);
            let reached = self.response(freq, sr);
            if gain == 0.0 || reached.abs() < 1e-9 {
                break;
            }
            shelves = (shelves * gain / reached).clamp(-8.0 * gain.abs(), 8.0 * gain.abs());
        }
    }

    fn response(&self, freq: f64, sr: f64) -> f64 {
        self.sections[..self.count].iter().map(|s| s.response(freq, sr)).sum()
    }

    fn run(&mut self, x: f64, ch: usize) -> f64 {
        self.sections[..self.count].iter_mut().fold(x, |x, s| s.run(x, ch))
    }
}

/// A Butterworth filter of `order` as its sections: each one's damping and whether it is of the
/// second order (the first-order one, for an odd order, last). The sharpest, nearest the cutoff,
/// is damped as `q` has it, Butterworth at 0.707.
fn butterworth(order: usize, q: f64) -> impl Iterator<Item = (f64, bool)> {
    let pairs = (1..=order / 2).map(move |k| {
        let zeta = ((2 * k - 1) as f64 * PI / (2 * order) as f64).sin();
        (if k == 1 { zeta * FRAC_1_SQRT_2 / q } else { zeta }, true)
    });
    pairs.chain((order % 2 == 1).then_some((1.0, false)))
}

/// One EQ band's settings, as the effect and its editor read them from the parameters.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct EqBand {
    pub kind: usize,
    pub freq: f32,
    pub gain: f32,
    pub q: f32,
    /// How steep its sides are, in dB an octave.
    pub slope: f32,
    /// Where it works: both sides, the middle, the sides, the left or the right.
    pub place: usize,
}

impl EqBand {
    /// Each slot's band, when it is switched on, from an EQ's parameter values.
    pub fn read(params: &[f32]) -> [Option<EqBand>; eq::BANDS] {
        std::array::from_fn(|i| {
            let p = |field: usize, fallback: f64| param(params, eq::band(i, field), fallback) as f32;
            (p(eq::ON, 0.0) >= 0.5).then(|| EqBand { kind: p(eq::TYPE, 0.0).round() as usize, freq: p(eq::FREQ, 1000.0), gain: p(eq::GAIN, 0.0), q: p(eq::Q, 0.7), slope: slope_db(p(eq::SLOPE, eq::SLOPE_12 as f64)), place: p(eq::PLACE, 0.0).round() as usize })
        })
    }

    /// This band's response in dB at each frequency.
    pub fn curve(&self, freqs: &[f32], sample_rate: f32) -> Vec<f32> {
        let mut filter = Cascade::default();
        filter.set(self, sample_rate as f64);
        freqs.iter().map(|f| filter.response(*f as f64, sample_rate as f64) as f32).collect()
    }
}

/// A slope's dB an octave from its choice.
fn slope_db(choice: f32) -> f32 {
    eq::SLOPE_DB[(choice.round().max(0.0) as usize).min(eq::SLOPE_DB.len() - 1)]
}

/// The EQ's combined response in dB at each frequency, as the editor draws it.
pub fn eq_curve(bands: &[EqBand], freqs: &[f32], sample_rate: f32) -> Vec<f32> {
    let mut total = vec![0.0; freqs.len()];
    for band in bands {
        for (t, db) in total.iter_mut().zip(band.curve(freqs, sample_rate)) {
            *t += db;
        }
    }
    total
}

pub struct Eq {
    sample_rate: f64,
    filters: [Cascade; eq::BANDS],
    /// What each filter is set to.
    bands: [Option<EqBand>; eq::BANDS],
    glides: Glides,
    last: Option<super::Probe>,
}

/// How many samples a filter keeps its coefficients while what sets them glides: a quarter of a block.
const STRETCH: usize = 16;
/// How long the compressor's RMS looks back, in seconds; how long the delay's echoes take to come
/// back up after the dry stops.
const RMS_WINDOW: f64 = 0.01;
const DUCK_RELEASE: f64 = 0.15;

/// Peak level of a block, for probes.
pub(super) fn peak(buf: &Block, len: usize) -> f32 {
    buf.l[..len].iter().chain(&buf.r[..len]).fold(0f32, |m, v| m.max(v.abs()))
}

impl Eq {
    fn new(sample_rate: f64) -> Self {
        Self { sample_rate, filters: [Cascade::default(); eq::BANDS], bands: [None; eq::BANDS], glides: Glides::new(), last: None }
    }
}

impl Effect for Eq {
    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let input = peak(buf, ctx.len);
        let glide = self.glides.begin(params, ctx.len);
        // Each band as it is at sample `i`: on and its kind as they are, the rest gliding.
        let band_at = |b: usize, i: usize| {
            let at = |field: usize, fallback: f64| glide.at(eq::band(b, field), i, fallback) as f32;
            (param(params, eq::band(b, eq::ON), 0.0) >= 0.5).then(|| EqBand { kind: param(params, eq::band(b, eq::TYPE), 0.0).round() as usize, freq: at(eq::FREQ, 1000.0), gain: at(eq::GAIN, 0.0), q: at(eq::Q, 0.7), slope: slope_db(param(params, eq::band(b, eq::SLOPE), eq::SLOPE_12 as f64) as f32), place: param(params, eq::band(b, eq::PLACE), 0.0).round() as usize })
        };
        for start in (0..ctx.len).step_by(STRETCH) {
            let end = (start + STRETCH).min(ctx.len);
            // A filter changes (keeping what it holds) where its settings do, a stretch at a time.
            for b in 0..eq::BANDS {
                let band = band_at(b, end - 1);
                if band != self.bands[b]
                    && let Some(band) = band
                {
                    self.filters[b].set(&band, self.sample_rate);
                }
                self.bands[b] = band;
            }
            for i in start..end {
                let (mut l, mut r) = (buf.l[i] as f64, buf.r[i] as f64);
                for (filter, band) in self.filters.iter_mut().zip(&self.bands) {
                    let Some(band) = band else { continue };
                    match band.place {
                        // The middle or the sides alone: the two taken apart, one filtered, put back.
                        1 | 2 => {
                            let (mid, side) = ((l + r) * 0.5, (l - r) * 0.5);
                            let (mid, side) = if band.place == 1 { (filter.run(mid, 0), side) } else { (mid, filter.run(side, 1)) };
                            (l, r) = (mid + side, mid - side);
                        }
                        3 => l = filter.run(l, 0),
                        4 => r = filter.run(r, 1),
                        _ => {
                            l = filter.run(l, 0);
                            r = filter.run(r, 1);
                        }
                    }
                }
                let out = db_to_gain(glide.at(eq::OUTPUT, i, 0.0));
                buf.l[i] = (l * out) as f32;
                buf.r[i] = (r * out) as f32;
            }
        }
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: 1.0, ..Default::default() });
    }
}

pub fn duck_gain(t: f64, attack: f64, length: f64, curve: f64, amount: f64) -> f64 {
    let depth = if t < attack {
        t / attack.max(1e-6)
    } else {
        let x = ((t - attack) / length.max(1e-6)).min(1.0);
        (1.0 - x).powf(2f64.powf(curve.clamp(-1.0, 1.0) * 3.0))
    };
    1.0 - amount.clamp(0.0, 1.0) * depth
}

#[derive(Default)]
pub struct Ducker {
    fast: f64,
    slow: f64,
    latched: bool,
    t: Option<f64>,
    gain: f64,
    /// What of the key it listens to.
    key_low: Biquad,
    key_high: Biquad,
    last: Option<super::Probe>,
}

impl Effect for Ducker {
    fn process(&mut self, _ctx: &Context, _params: &[f32], _buf: &mut Block) {}

    fn process_keyed(&mut self, ctx: &Context, params: &[f32], buf: &mut Block, key: Option<&Block>) {
        let Some(key) = key else {
            self.last = None;
            return;
        };
        let mut probe = super::Probe { gain: 1.0, ..Default::default() };
        let amount = param(params, crate::model::duck::AMOUNT, 80.0) / 100.0;
        let length = param(params, crate::model::duck::LENGTH, 220.0) / 1000.0;
        let curve = param(params, crate::model::duck::CURVE, 40.0) / 100.0;
        let attack = param(params, crate::model::duck::ATTACK, 2.0) / 1000.0;
        let threshold = 10f64.powf(param(params, crate::model::duck::THRESHOLD, -30.0) / 20.0);
        let dt = 1.0 / ctx.sample_rate as f64;
        let (low, high) = (param(params, crate::model::duck::KEY_LOW, 20.0), param(params, crate::model::duck::KEY_HIGH, 20000.0));
        let (cut_low, cut_high) = (low > 21.0, high < 19999.0);
        if cut_low {
            self.key_low.highpass(low, ctx.sample_rate as f64);
        }
        if cut_high {
            self.key_high.lowpass(high, ctx.sample_rate as f64);
        }
        let release = (-dt / 0.005).exp();
        let follow = 1.0 - (-dt / 0.06).exp();
        for i in 0..ctx.len {
            let mut heard = [key.l[i] as f64, key.r[i] as f64];
            for (ch, x) in heard.iter_mut().enumerate() {
                if cut_low {
                    *x = self.key_low.run(*x, ch);
                }
                if cut_high {
                    *x = self.key_high.run(*x, ch);
                }
            }
            let peak = heard[0].abs().max(heard[1].abs());
            self.fast = if peak > self.fast { peak } else { self.fast * release };
            self.slow += (self.fast - self.slow) * follow;
            if !self.latched && self.fast >= threshold && self.fast > self.slow * 2.0 + 1e-5 {
                self.latched = true;
                self.t = Some(0.0);
            } else if self.latched && self.fast < self.slow * 1.3 {
                self.latched = false;
            }
            let target = match &mut self.t {
                Some(t) => {
                    let g = duck_gain(*t, attack, length, curve, amount);
                    *t += dt;
                    if *t > attack + length {
                        self.t = None;
                    }
                    g
                }
                None => 1.0,
            };
            if self.gain == 0.0 && self.t.is_none() {
                self.gain = 1.0;
            }
            self.gain += (target - self.gain) * 0.25;
            probe.key = probe.key.max(peak as f32);
            probe.input = probe.input.max(buf.l[i].abs().max(buf.r[i].abs()));
            buf.l[i] = (buf.l[i] as f64 * self.gain) as f32;
            buf.r[i] = (buf.r[i] as f64 * self.gain) as f32;
            probe.output = probe.output.max(buf.l[i].abs().max(buf.r[i].abs()));
            probe.gain = probe.gain.min(self.gain as f32);
        }
        self.last = Some(probe);
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }
}

/// Turns down what goes over its threshold, feeding forward: its level (the highest of the last
/// `HOLD`, so a fast release lets go after a low tone's cycle rather than within it, which would bend
/// its waveform) goes through the curve, and what the curve asks for, in dB, is smoothed (see `Smooth`).
pub struct Compressor {
    /// Each side's level, held, and its mean square in RMS; how far each is turned down.
    holds: [PeakHold; 2],
    rms: [f64; 2],
    smooth: [Smooth; 2],
    key_cut: Biquad,
    glides: Glides,
    last: Option<super::Probe>,
    ahead: Lookahead<[f64; 2]>,
}

impl Compressor {
    fn new(sample_rate: f64) -> Self {
        Self {
            holds: std::array::from_fn(|_| PeakHold::new(sample_rate)),
            rms: [0.0; 2],
            smooth: Default::default(),
            key_cut: Biquad::default(),
            glides: Glides::new(),
            last: None,
            ahead: Lookahead::new(sample_rate),
        }
    }
}

/// With Auto Release, how much slower the release is after long compression than after a hit, and
/// how long (its time constant, in seconds) compressing takes to slow it.
const AUTO_SLOWER: f64 = 10.0;
const AUTO_CHARGE: f64 = 0.5;

/// A compressor's attack and release as one-pole coefficients, each reaching 1 − 1/e of a step in its
/// time: `exp(-1 / (time · rate))`.
#[derive(Clone, Copy)]
struct Times {
    attack: f64,
    /// The release stage's: the release less the attack, which the attack stage after it adds back.
    release: f64,
    /// With Auto Release, how quickly the slow stage fills and lets go; None without.
    auto: Option<(f64, f64)>,
}

impl Times {
    fn new(attack_ms: f64, release_ms: f64, auto: bool, sample_rate: f64) -> Self {
        let coef = |seconds: f64| if seconds * sample_rate < 1.0 { 0.0 } else { (-1.0 / (seconds * sample_rate)).exp() };
        let (attack, release) = (attack_ms / 1000.0, release_ms / 1000.0);
        Self { attack: coef(attack), release: coef(release - attack), auto: auto.then(|| (coef(AUTO_CHARGE), coef(release * AUTO_SLOWER))) }
    }
}

/// How far a compressor turns down, smoothed in dB after the curve: the smooth decoupled peak
/// detector Giannoulis, Massberg and Reiss recommend (JAES 2012). Smoothing what the curve asks for,
/// rather than the level before it, takes as long to come down or back whatever the level and
/// however far it is turned down, starts turning down the moment the level crosses the threshold, and
/// eases off as the knee does. A release stage takes each rise at once and lets go at the release's
/// pace; an attack stage follows it at the attack's, so the gain never turns sharply. With Auto
/// Release a slow stage fills while it keeps compressing (as the SSL's second capacitor does) and
/// lets go ten times slower than the release: after a hit the gain comes back at the release's pace,
/// after long compression slower.
#[derive(Default, Clone, Copy)]
struct Smooth {
    release: f64,
    slow: f64,
    out: f64,
}

impl Smooth {
    /// Takes how many dB the curve asks to turn down (0 or more) and gives how many to.
    fn next(&mut self, asked: f64, times: &Times) -> f64 {
        self.release = asked.max(times.release * self.release + (1.0 - times.release) * asked);
        let held = match times.auto {
            Some((charge, slow)) => {
                let coef = if self.release > self.slow { charge } else { slow };
                self.slow = coef * self.slow + (1.0 - coef) * self.release;
                self.release.max(self.slow)
            }
            None => self.release,
        };
        self.out = times.attack * self.out + (1.0 - times.attack) * held;
        // Silence leaves the stages dying away for ever: below this, nothing is turned down.
        if self.out < 1e-9 {
            *self = Self::default();
        }
        self.out
    }
}

/// How many dB a level `over_db` above the threshold is turned down by at `ratio`, the knee
/// `knee` dB wide round the threshold.
pub fn reduction_db(over_db: f64, ratio: f64, knee: f64) -> f64 {
    let slope = 1.0 - 1.0 / ratio.max(1.0);
    if knee > 0.0 && over_db.abs() < knee / 2.0 {
        let into = over_db + knee / 2.0;
        -slope * into * into / (2.0 * knee)
    } else if over_db > 0.0 {
        -slope * over_db
    } else {
        0.0
    }
}

/// Holds back what a compressor turns down while it hears it ahead, by its lookahead (at most
/// `lookahead::MOST`): it hears each frame as it comes and lets it out that much later.
struct Lookahead<T> {
    frames: Vec<T>,
    write: usize,
    delay: usize,
}

impl<T: Copy + Default> Lookahead<T> {
    fn new(sample_rate: f64) -> Self {
        Self::with_room(sample_rate, 0)
    }

    /// Room for the longest lookahead and `extra` samples more.
    fn with_room(sample_rate: f64, extra: usize) -> Self {
        let len = (crate::model::lookahead::MOST as f64 * sample_rate).ceil() as usize + 1 + extra;
        Self { frames: vec![T::default(); len], write: 0, delay: 0 }
    }

    /// Sets the lookahead from the device's choice; a change starts it again from silence.
    fn set(&mut self, choice: f64, sample_rate: f64) {
        self.hold(crate::model::lookahead::samples(choice as f32, sample_rate as f32));
    }

    /// Holds frames back `delay` samples; a change starts it again from silence.
    fn hold(&mut self, delay: usize) {
        let delay = delay.min(self.frames.len() - 1);
        if delay != self.delay {
            self.delay = delay;
            self.frames.fill(T::default());
        }
    }

    /// Takes a frame in and gives back the one from `delay` frames before.
    fn pass(&mut self, frame: T) -> T {
        if self.delay == 0 {
            return frame;
        }
        let len = self.frames.len();
        self.frames[self.write] = frame;
        let out = self.frames[(self.write + len - self.delay) % len];
        self.write = (self.write + 1) % len;
        out
    }
}

/// Output level in dB of a compressor for an input level, as the editor's transfer curve draws it.
pub fn compressor_curve(input_db: f32, threshold: f32, ratio: f32, makeup: f32, knee: f32) -> f32 {
    input_db + reduction_db((input_db - threshold) as f64, ratio as f64, knee as f64) as f32 + makeup
}

impl Effect for Compressor {
    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        self.process_keyed(ctx, params, buf, None);
    }

    /// Listens to the key if one is sidechained, or to its own input.
    fn process_keyed(&mut self, ctx: &Context, params: &[f32], buf: &mut Block, key: Option<&Block>) {
        use crate::model::compressor as c;
        let sr = ctx.sample_rate as f64;
        let input = peak(buf, ctx.len);
        let mut least = 1f64;
        let auto = param(params, c::AUTO_RELEASE, 0.0).round() as usize == 1;
        let times = Times::new(param(params, c::ATTACK, 10.0), param(params, c::RELEASE, 100.0), auto, sr);
        let rms = param(params, c::DETECT, 0.0).round() as usize == c::RMS;
        let rms_c = 1.0 - (-1.0 / (RMS_WINDOW * sr)).exp();
        let cut = param(params, c::KEY_CUT, 20.0);
        if cut > 21.0 {
            self.key_cut.highpass(cut, sr);
        }
        let glide = self.glides.begin(params, ctx.len);
        self.ahead.set(param(params, c::LOOKAHEAD, 0.0), sr);
        let window = (HOLD * sr).round() as u64;
        for i in 0..ctx.len {
            let mut keys = match key {
                Some(k) => [k.l[i] as f64, k.r[i] as f64],
                None => [buf.l[i] as f64, buf.r[i] as f64],
            };
            if cut > 21.0 {
                keys = [self.key_cut.run(keys[0], 0), self.key_cut.run(keys[1], 1)];
            }
            // Each side's peaks, or its RMS (whose mean square rises and falls with a low tone's
            // cycles, so it is held as the peaks are).
            let levels: [f64; 2] = std::array::from_fn(|side| {
                let level = if rms {
                    self.rms[side] += (keys[side] * keys[side] - self.rms[side]) * rms_c;
                    if self.rms[side] < 1e-20 {
                        self.rms[side] = 0.0;
                    }
                    self.rms[side].sqrt()
                } else {
                    keys[side].abs()
                };
                self.holds[side].next(level, window)
            });
            let louder = levels[0].max(levels[1]);
            let link = (glide.at(c::LINK, i, 100.0) / 100.0).clamp(0.0, 1.0);
            let (threshold, ratio, makeup, knee) = (glide.at(c::THRESHOLD, i, -12.0), glide.at(c::RATIO, i, 4.0).max(1.0), glide.at(c::MAKEUP, i, 0.0), glide.at(c::KNEE, i, 0.0));
            let mix = (glide.at(c::MIX, i, 100.0) / 100.0).clamp(0.0, 1.0);
            let frame = self.ahead.pass([buf.l[i] as f64, buf.r[i] as f64]);
            let mut out = [0f64; 2];
            for side in 0..2 {
                // Each side by its own level, and by the louder as far as linked.
                let level = levels[side] + (louder - levels[side]) * link;
                let asked = -reduction_db(20.0 * level.max(1e-6).log10() - threshold, ratio, knee);
                let reduction = db_to_gain(-self.smooth[side].next(asked, &times));
                least = least.min(reduction);
                out[side] = frame[side] * ((1.0 - mix) + reduction * db_to_gain(makeup) * mix);
            }
            buf.l[i] = out[0] as f32;
            buf.r[i] = out[1] as f32;
        }
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: least as f32, ..Default::default() });
    }
}

/// The highest of the levels given it over the last few samples: steady for a steady tone, whose
/// level a follower would otherwise ride up and down each cycle (turning its gain with the waveform,
/// which bends it), and up at once when something louder comes.
struct PeakHold {
    /// The levels that could still be the highest, highest first: (sample, level), each later and lower.
    recent: std::collections::VecDeque<(u64, f64)>,
    sample: u64,
}

/// Long enough to hold through half a cycle of 20 Hz, where a rectified tone peaks again.
const HOLD: f64 = 0.025;

impl PeakHold {
    /// Room for `HOLD` at `sample_rate`, so it never grows on the audio thread.
    fn new(sample_rate: f64) -> Self {
        Self { recent: std::collections::VecDeque::with_capacity((HOLD * sample_rate).ceil() as usize + 2), sample: 0 }
    }

    /// Takes `level` and gives the highest over the last `window` samples, this one's included.
    fn next(&mut self, level: f64, window: u64) -> f64 {
        while self.recent.back().is_some_and(|b| b.1 <= level) {
            self.recent.pop_back();
        }
        self.recent.push_back((self.sample, level));
        while self.recent.front().is_some_and(|f| f.0 + window <= self.sample) {
            self.recent.pop_front();
        }
        self.sample += 1;
        self.recent.front().map_or(level, |f| f.1)
    }
}

/// Brings a hit's attack up or down, and its sustain, on their own. Its level is the highest the input
/// reached over the last `HOLD`: steady for a steady tone, whose every cycle the followers would
/// otherwise ride up and down (turning its level and bending its waveform), and up at once when a hit
/// comes. That is followed four ways: quickly and slowly up (a hit's attack is where the quick one is
/// above the slow), and quickly and slowly down (its sustain is where the slow one is above the
/// quick). Each difference, in dB and scaled by its amount, is gain; a steady tone, or both at 0,
/// passes as it is.
pub struct TransientShaper {
    /// Up quickly, up slowly, down quickly, down slowly.
    env: [f64; 4],
    hold: PeakHold,
    glides: Glides,
    last: Option<super::Probe>,
}

impl TransientShaper {
    pub fn new(sample_rate: f64) -> Self {
        Self { env: [0.0; 4], hold: PeakHold::new(sample_rate), glides: Glides::new(), last: None }
    }

    /// How the followers move each sample at `sample_rate`: (up, down) for each.
    fn rates(sample_rate: f64) -> [(f64, f64); 4] {
        let coef = |ms: f64| (-1.0 / (ms / 1000.0 * sample_rate).max(1.0)).exp();
        [(coef(0.5), coef(40.0)), (coef(20.0), coef(40.0)), (coef(0.5), coef(25.0)), (coef(0.5), coef(250.0))]
    }

    /// The gain in dB for the followers where they are.
    fn gain_db(&self, attack: f64, sustain: f64) -> f64 {
        let db = |x: f64| 20.0 * x.max(1e-6).log10();
        let hit = (db(self.env[0]) - db(self.env[1])).max(0.0);
        let tail = (db(self.env[3]) - db(self.env[2])).max(0.0);
        (attack * hit + sustain * tail).clamp(-24.0, 24.0)
    }

    fn follow(&mut self, level: f64, rates: &[(f64, f64); 4]) {
        for (env, (up, down)) in self.env.iter_mut().zip(rates) {
            let coef = if level > *env { *up } else { *down };
            *env = level + coef * (*env - level);
        }
    }
}

impl Effect for TransientShaper {
    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        use crate::model::transient as t;
        let glide = self.glides.begin(params, ctx.len);
        let rates = Self::rates(ctx.sample_rate as f64);
        let window = (HOLD * ctx.sample_rate as f64).round() as u64;
        let input = peak(buf, ctx.len);
        let mut least = f64::MAX;
        for i in 0..ctx.len {
            let level = self.hold.next(buf.l[i].abs().max(buf.r[i].abs()) as f64, window);
            self.follow(level, &rates);
            let (attack, sustain) = (glide.at(t::ATTACK, i, 0.0) / 100.0, glide.at(t::SUSTAIN, i, 0.0) / 100.0);
            let output = db_to_gain(glide.at(t::OUTPUT, i, 0.0));
            let mix = (glide.at(t::MIX, i, 100.0) / 100.0).clamp(0.0, 1.0);
            let gain = if attack == 0.0 && sustain == 0.0 { 1.0 } else { db_to_gain(self.gain_db(attack, sustain)) };
            least = least.min(gain);
            let gain = (1.0 - mix) + gain * mix;
            buf.l[i] = (buf.l[i] as f64 * gain * output) as f32;
            buf.r[i] = (buf.r[i] as f64 * gain * output) as f32;
        }
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: least.min(1.0) as f32, ..Default::default() });
    }
}

/// A hit (a low sine dying away) and what a Transient Shaper set to `params` makes of it, each as its
/// level over `points` steps of `seconds`, for the editor to draw.
pub fn transient_preview(params: &[f32], seconds: f32, points: usize) -> (Vec<f32>, Vec<f32>) {
    let rate = 48000.0;
    let total = (seconds * rate) as usize;
    let mut shaper = TransientShaper::new(rate as f64);
    let (mut before, mut after) = (vec![0f32; points], vec![0f32; points]);
    let mut n = 0;
    while n < total {
        let len = SLICE.min(total - n);
        let mut block = Block::default();
        for i in 0..len {
            let t = (n + i) as f32 / rate;
            let x = (std::f32::consts::TAU * 90.0 * t).sin() * (-t / 0.09).exp() * (t / 0.002).min(1.0);
            block.l[i] = x;
            block.r[i] = x;
        }
        let dry = block.clone();
        let ctx = Context { sample_rate: rate, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len, tempo: 120.0, playing: true, frame: n as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
        shaper.process(&ctx, params, &mut block);
        for i in 0..len {
            let p = ((n + i) * points / total).min(points - 1);
            before[p] = before[p].max(dry.l[i].abs());
            after[p] = after[p].max(block.l[i].abs());
        }
        n += len;
    }
    (before, after)
}

/// Keeps every peak under its ceiling, between samples too. Each sample asks for the gain that would
/// bring the highest the sound reaches by the next one down to the ceiling, found on a copy brought
/// up to as many times the output's rate as the Oversampling setting lets it (a sample peak alone
/// misses what a converter or a codec makes between them); the least asked for over the lookahead is
/// held, lets go at the release's pace, and is averaged over the lookahead again, so the gain slides
/// down to meet a peak (rather than jumping) and is there when the peak comes out, the lookahead
/// (and the copy's own `oversample::DELAY`) later.
pub struct Limiter {
    ahead: Lookahead<[f64; 2]>,
    glides: Glides,
    detect: super::oversample::Interpolator,
    /// The gains asked for over the lookahead, least first: (sample, gain), each later and larger.
    held: [std::collections::VecDeque<(u64, f64)>; 2],
    /// The gains to average, a lookahead's worth, and their sum.
    smooth: [Vec<f64>; 2],
    sum: [f64; 2],
    at: usize,
    /// Where the gain is, letting go.
    released: [f64; 2],
    sample: u64,
    last: Option<super::Probe>,
}

impl Limiter {
    fn new(sample_rate: f64) -> Self {
        let most = (crate::model::lookahead::MOST as f64 * sample_rate).ceil() as usize + 1;
        Self {
            ahead: Lookahead::with_room(sample_rate, super::oversample::DELAY),
            glides: Glides::new(),
            detect: Default::default(),
            held: [std::collections::VecDeque::with_capacity(most + 1), std::collections::VecDeque::with_capacity(most + 1)],
            smooth: [Vec::with_capacity(most + 1), Vec::with_capacity(most + 1)],
            sum: [0.0; 2],
            at: 0,
            released: [1.0; 2],
            sample: 0,
            last: None,
        }
    }

    /// Starts over for a lookahead of `delay` samples: the gain at rest, nothing held.
    fn reset(&mut self, delay: usize) {
        for side in 0..2 {
            self.held[side].clear();
            self.smooth[side].clear();
            self.smooth[side].resize(delay + 1, 1.0);
            self.sum[side] = (delay + 1) as f64;
            self.released[side] = 1.0;
        }
        self.at = 0;
    }
}

impl Effect for Limiter {
    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        use crate::model::limiter as l;
        let glide = self.glides.begin(params, ctx.len);
        let release = (-1.0 / (param(params, l::RELEASE, 100.0) / 1000.0 * ctx.sample_rate as f64).max(1.0)).exp();
        let lookahead = crate::model::lookahead::samples(param(params, l::LOOKAHEAD, 1.0) as f32, ctx.sample_rate);
        let before = self.ahead.delay;
        self.ahead.hold(lookahead + super::oversample::DELAY);
        if self.ahead.delay != before || self.smooth[0].is_empty() {
            self.reset(lookahead);
        }
        let link = (param(params, l::LINK, 100.0) / 100.0).clamp(0.0, 1.0);
        let window = self.smooth[0].len() as u64;
        let n = ctx.len;
        let gain: [f64; SLICE] = std::array::from_fn(|i| db_to_gain(glide.at(l::GAIN, i, 0.0)));
        let gained = [&buf.l, &buf.r].map(|side| std::array::from_fn::<f64, SLICE, _>(|i| side[i] as f64 * gain[i]));
        let input = gained[0][..n].iter().chain(&gained[1][..n]).fold(0f64, |m, v| m.max(v.abs())) as f32;
        let f = ctx.oversample.clamp(1, super::oversample::FASTEST);
        self.detect.set(f);
        let mut between = [[0f64; SLICE * super::oversample::FASTEST]; 2];
        let [up_l, up_r] = &mut between;
        self.detect.run([&gained[0][..n], &gained[1][..n]], [&mut up_l[..n * f], &mut up_r[..n * f]]);
        let mut least = 1f64;
        for i in 0..n {
            let frame = [gained[0][i], gained[1][i]];
            // The highest each side reaches from a sample to the next, `oversample::DELAY` samples ago.
            let levels = [&*up_l, &*up_r].map(|up| up[i * f..(i + 1) * f].iter().fold(0f64, |m, v| m.max(v.abs())));
            let louder = levels[0].max(levels[1]);
            let ceiling = db_to_gain(glide.at(l::CEILING, i, -0.3));
            let mut g = [1.0; 2];
            for side in 0..2 {
                // Each side held down for its own peaks, and by the louder side as far as linked.
                let level = levels[side] + (louder - levels[side]) * link;
                let asked = if level > ceiling { ceiling / level } else { 1.0 };
                let held = &mut self.held[side];
                while held.back().is_some_and(|b| b.1 >= asked) {
                    held.pop_back();
                }
                held.push_back((self.sample, asked));
                while held.front().is_some_and(|f| f.0 + window <= self.sample) {
                    held.pop_front();
                }
                let hold = held.front().map_or(1.0, |f| f.1);
                self.released[side] = if hold < self.released[side] { hold } else { hold + release * (self.released[side] - hold) };
                self.sum[side] += self.released[side] - self.smooth[side][self.at];
                self.smooth[side][self.at] = self.released[side];
                g[side] = (self.sum[side] / window as f64).min(1.0);
            }
            self.at = (self.at + 1) % self.smooth[0].len();
            least = least.min(g[0]).min(g[1]);
            let [left, right] = self.ahead.pass(frame);
            buf.l[i] = (left * g[0]) as f32;
            buf.r[i] = (right * g[1]) as f32;
            self.sample += 1;
        }
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: least as f32, ..Default::default() });
    }
}

pub struct Delay {
    buffer: [Vec<f64>; 2],
    glides: Glides,
    write: usize,
    time: f64,
    /// Where each side read last (for the sinc's speed), the loop's cuts' states, the wobble's
    /// phase and the dry's level the echoes duck under.
    read_at: [f64; 2],
    low_cut: [f64; 2],
    high_cut: [f64; 2],
    phase: f64,
    env: f64,
    last: Option<super::Probe>,
}

impl Delay {
    pub(super) fn new(sample_rate: f64) -> Self {
        let len = (sample_rate * (crate::model::delay::MAX_SECONDS as f64 + 0.1)) as usize + 4;
        Self {
            buffer: [vec![0.0; len], vec![0.0; len]],
            glides: Glides::new(),
            write: 0,
            time: -1.0,
            read_at: [-1.0; 2],
            low_cut: [0.0; 2],
            high_cut: [0.0; 2],
            phase: 0.0,
            env: 0.0,
            last: None,
        }
    }
}

impl Effect for Delay {
    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let input = peak(buf, ctx.len);
        self.run(ctx, params, buf);
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: 1.0, ..Default::default() });
    }
}

impl Delay {
    fn run(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        use crate::model::delay as d;
        let len = self.buffer[0].len();
        let target = (d::seconds(params, ctx.tempo) as f64 * ctx.sample_rate as f64).clamp(1.0, (len - 3) as f64);
        if self.time < 0.0 {
            self.time = target;
        }
        let ping_pong = param(params, d::MODE, 0.0).round() as usize == d::PING_PONG;
        let sr = ctx.sample_rate as f64;
        let glide = self.glides.begin(params, ctx.len);
        let rate = param(params, d::MOD_RATE, 0.5);
        let duck_release = (-1.0 / (DUCK_RELEASE * sr)).exp();
        for i in 0..ctx.len {
            let feedback = (glide.at(d::FEEDBACK, i, 35.0) / 100.0).clamp(0.0, 0.98);
            let mix = (glide.at(d::MIX, i, 25.0) / 100.0).clamp(0.0, 1.0);
            let width = (glide.at(d::WIDTH, i, 100.0) / 100.0).clamp(0.0, 1.0);
            let low = glide.at(d::LOW_CUT, i, 20.0);
            let high = glide.at(d::HIGH_CUT, i, 20000.0);
            let depth = glide.at(d::MOD_DEPTH, i, 0.0) / 1000.0 * sr;
            let duck = (glide.at(d::DUCK, i, 0.0) / 100.0).clamp(0.0, 1.0);
            let offset = (glide.at(d::OFFSET, i, 0.0) / 100.0).clamp(-0.5, 0.5);
            let saturation = (glide.at(d::SATURATION, i, 0.0) / 100.0).clamp(0.0, 1.0);
            self.time += (target - self.time) * 0.001;
            self.phase = (self.phase + rate / sr).fract();
            // Each side's time: the right's later by the offset, both wobbling a quarter turn apart.
            let times = [self.time + depth * (TAU * self.phase).sin(), self.time * (1.0 + offset) + depth * (TAU * (self.phase + 0.25)).sin()].map(|t| t.clamp(1.0, (len - 3) as f64));
            let mut wet = [0.0; 2];
            for side in 0..2 {
                let read = self.write as f64 - times[side] + len as f64;
                let speed = if self.read_at[side] < 0.0 { 1.0 } else { (1.0 - (times[side] - self.read_at[side])).abs() };
                self.read_at[side] = times[side];
                let line = &self.buffer[side];
                wet[side] = super::stretch::sinc(read, speed, |k| [line[k.rem_euclid(len as i64) as usize], 0.0])[0];
            }
            let [wet_l, wet_r] = wet;
            let (dry_l, dry_r) = (buf.l[i] as f64, buf.r[i] as f64);
            // What goes round again: rounded off, and cut below and above.
            let mut fed = [wet_l, wet_r];
            for (side, x) in fed.iter_mut().enumerate() {
                if saturation > 0.0 {
                    let drive = 1.0 + 4.0 * saturation;
                    *x = (*x * drive).tanh() / drive * (1.0 + saturation);
                }
                if low > 21.0 {
                    let c = 1.0 - (-TAU * low / sr).exp();
                    self.low_cut[side] += (*x - self.low_cut[side]) * c;
                    *x -= self.low_cut[side];
                }
                if high < 19999.0 {
                    let c = 1.0 - (-TAU * high / sr).exp();
                    self.high_cut[side] += (*x - self.high_cut[side]) * c;
                    *x = self.high_cut[side];
                }
            }
            if ping_pong {
                self.buffer[0][self.write] = (dry_l + dry_r) * 0.5 + fed[1] * feedback;
                self.buffer[1][self.write] = fed[0] * feedback;
            } else {
                self.buffer[0][self.write] = dry_l + fed[0] * feedback;
                self.buffer[1][self.write] = dry_r + fed[1] * feedback;
            }
            // The echoes duck under the dry while it plays.
            let loud = dry_l.abs().max(dry_r.abs());
            self.env = if loud > self.env { loud } else { self.env * duck_release };
            let heard = 1.0 - duck * ((20.0 * self.env.max(1e-6).log10() + 40.0) / 30.0).clamp(0.0, 1.0);
            let (mid, side) = ((wet_l + wet_r) * 0.5 * heard, (wet_l - wet_r) * 0.5 * width * heard);
            buf.l[i] = (dry_l * (1.0 - mix) + (mid + side) * mix) as f32;
            buf.r[i] = (dry_r * (1.0 - mix) + (mid - side) * mix) as f32;
            self.write = (self.write + 1) % len;
        }
    }
}

/// A three-band compressor: Linkwitz-Riley crossovers split the signal (as the Band Split does, at
/// 24 dB an octave), each band compresses on its own with its own attack and release, and the bands
/// are summed again. Each band's level is the highest over half a cycle of the lowest it holds, so a
/// fast release lets go after a cycle rather than within it; how far it is turned down is smoothed
/// after the curve, as the Compressor's is.
pub struct Multiband {
    splitter: super::split::Splitter,
    smooth: [Smooth; 3],
    holds: [PeakHold; 3],
    glides: Glides,
    last: Option<super::Probe>,
    /// Each band on each side, held back by the lookahead.
    ahead: Lookahead<[[f64; 3]; 2]>,
}

impl Multiband {
    fn new(sample_rate: f64) -> Self {
        Self {
            splitter: super::split::Splitter::new(sample_rate),
            smooth: Default::default(),
            holds: std::array::from_fn(|_| PeakHold::new(sample_rate)),
            glides: Glides::new(),
            last: None,
            ahead: Lookahead::new(sample_rate),
        }
    }
}

impl Effect for Multiband {
    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        use crate::model::multiband as mb;
        use crate::model::split::MOST;
        let sr = ctx.sample_rate as f64;
        let glide = self.glides.begin(params, ctx.len);
        let crossovers_at = |i: usize| {
            let low = glide.at(mb::LOW_CROSS, i, 200.0);
            [low, glide.at(mb::HIGH_CROSS, i, 2500.0).max(low * 1.5)]
        };
        let times: [Times; 3] = std::array::from_fn(|b| Times::new(param(params, mb::band(b, mb::ATTACK), mb::ATTACKS[b] as f64), param(params, mb::band(b, mb::RELEASE), mb::RELEASES[b] as f64), false, sr));
        self.ahead.set(param(params, mb::LOOKAHEAD, 0.0), sr);
        let input = peak(buf, ctx.len);
        let mut least = [1f64; 3];
        let mut each = [[0f64; MOST]; 2];
        for start in (0..ctx.len).step_by(STRETCH) {
            let end = (start + STRETCH).min(ctx.len);
            // The crossovers move a stretch at a time as they glide.
            let crossovers = crossovers_at(end - 1);
            let mut freqs = [f64::INFINITY; MOST - 1];
            freqs[..2].copy_from_slice(&crossovers);
            self.splitter.set(freqs, 1);
            // Half a cycle of the lowest each band holds: 20 Hz for the low band, its crossover for each above.
            let windows = [HOLD, 0.5 / crossovers[0], 0.5 / crossovers[1]].map(|s| (s * sr).round() as u64);
            for i in start..end {
                self.splitter.split(buf.l[i] as f64, 0, 3, &mut each[0]);
                self.splitter.split(buf.r[i] as f64, 1, 3, &mut each[1]);
                let split = each.map(|side| [side[0], side[1], side[2]]);
                let (mut l, mut r) = (0f64, 0f64);
                let late = self.ahead.pass(split);
                let knee = glide.at(mb::KNEE, i, 0.0);
                let mix = (glide.at(mb::MIX, i, 100.0) / 100.0).clamp(0.0, 1.0);
                for b in 0..3 {
                    let level = self.holds[b].next(split[0][b].abs().max(split[1][b].abs()), windows[b]);
                    let threshold = glide.at(mb::band(b, mb::THRESHOLD), i, -18.0);
                    let ratio = glide.at(mb::band(b, mb::RATIO), i, 3.0).max(1.0);
                    let gain = db_to_gain(glide.at(mb::band(b, mb::GAIN), i, 0.0));
                    let asked = -reduction_db(20.0 * level.max(1e-6).log10() - threshold, ratio, knee);
                    let reduction = db_to_gain(-self.smooth[b].next(asked, &times[b]));
                    least[b] = least[b].min(reduction);
                    let through = (1.0 - mix) + reduction * gain * mix;
                    l += late[0][b] * through;
                    r += late[1][b] * through;
                }
                let output = db_to_gain(glide.at(mb::OUTPUT, i, 0.0));
                buf.l[i] = (l * output) as f32;
                buf.r[i] = (r * output) as f32;
            }
        }
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: least.iter().copied().fold(1.0, f64::min) as f32, bands: least.map(|g| g as f32), ..Default::default() });
    }
}

#[cfg(test)]
mod editor_dsp_tests {
    use super::*;

    fn ctx(len: usize) -> Context {
        Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len, tempo: 120.0, playing: true, frame: 0, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 }
    }

    fn level_through(effect: &mut dyn Effect, params: &[f32], hz: f32, amplitude: f32) -> f32 {
        let mut peak_out = 0f32;
        for block in 0..400 {
            let mut buf = Block::default();
            for i in 0..SLICE {
                let t = (block * SLICE + i) as f32 / 48000.0;
                let v = (std::f32::consts::TAU * hz * t).sin() * amplitude;
                (buf.l[i], buf.r[i]) = (v, v);
            }
            effect.process(&ctx(SLICE), params, &mut buf);
            if block > 300 {
                peak_out = peak_out.max(peak(&buf, SLICE));
            }
        }
        peak_out
    }

    fn multiband(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut d = crate::model::Device::create("Multiband", crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    #[test]
    fn a_gain_moved_every_block_glides_rather_than_buzzing() {
        // The EQ's output swung ±6 dB at 6 Hz, as a modulator would, its value given once a block:
        // stepping every 64 samples, it buzzed at 750 Hz each side of a 1 kHz tone, 46 dB under it.
        let mut eq = Eq::new(48000.0);
        let mut params: Vec<f32> = crate::model::Device::create("EQ", crate::model::Uid(1)).unwrap().params.iter().map(|p| p.denormalize(p.value)).collect();
        let mut out = Vec::new();
        for block in 0..1500 {
            params[eq::OUTPUT] = (6.0 * (std::f64::consts::TAU * 6.0 * (block * SLICE) as f64 / 48000.0).sin()) as f32;
            let mut buf = Block::default();
            for i in 0..SLICE {
                let t = (block * SLICE + i) as f64 / 48000.0;
                let v = (0.1 * (std::f64::consts::TAU * 1000.0 * t).sin()) as f32;
                (buf.l[i], buf.r[i]) = (v, v);
            }
            eq.process(&ctx(SLICE), &params, &mut buf);
            out.extend_from_slice(&buf.l);
        }
        // The buzz lies around 1 kHz ± 750 Hz, spread by the swing; the tone and its swing, within 60 Hz of it.
        use rustfft::num_complex::Complex;
        let n = 65536;
        let mut spectrum: Vec<Complex<f64>> = out[out.len() - n..].iter().enumerate().map(|(i, v)| Complex::new(*v as f64 * (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n as f64).cos()), 0.0)).collect();
        rustfft::FftPlanner::new().plan_fft_forward(n).process(&mut spectrum);
        let energy = |from: f64, to: f64| spectrum[(from * n as f64 / 48000.0) as usize..(to * n as f64 / 48000.0) as usize].iter().map(|c| c.norm_sqr()).sum::<f64>();
        let buzz = 10.0 * ((energy(200.0, 300.0) + energy(1700.0, 1800.0)) / energy(940.0, 1060.0)).log10();
        assert!(buzz < -80.0, "the block rate {buzz:.1} dB under the tone");
    }

    #[test]
    fn eq_and_compressor_curves_match_their_settings() {
        let band = |kind, freq, gain| EqBand { kind, freq, gain, q: 0.7, slope: 12.0, place: 0 };
        let shelves = [band(eq::LOW_SHELF, 150.0, 6.0), band(eq::HIGH_SHELF, 6000.0, -6.0)];
        let curve = eq_curve(&shelves, &[40.0, 1000.0, 15000.0], 48000.0);
        assert!((curve[0] - 6.0).abs() < 0.7 && curve[1].abs() < 1.0 && (curve[2] + 6.0).abs() < 0.7, "{curve:?}");
        let bell = eq_curve(&[EqBand { q: 4.0, ..band(eq::BELL, 1000.0, 9.0) }], &[1000.0, 600.0], 48000.0);
        assert!((bell[0] - 9.0).abs() < 0.1 && bell[1] < 2.0, "a narrow bell boosts its frequency and little beside it: {bell:?}");
        let cut = eq_curve(&[band(eq::LOW_CUT, 200.0, 0.0), EqBand { q: 4.0, ..band(eq::NOTCH, 3000.0, 0.0) }], &[50.0, 1000.0, 3000.0], 48000.0);
        assert!(cut[0] < -18.0 && cut[1].abs() < 1.0 && cut[2] < -30.0, "a low cut and a notch take out their frequencies: {cut:?}");
        assert_eq!(compressor_curve(-30.0, -12.0, 4.0, 0.0, 0.0), -30.0);
        assert_eq!(compressor_curve(0.0, -12.0, 4.0, 2.0, 0.0), -12.0 + 3.0 + 2.0);
    }

    /// A band's response in dB at each frequency, at 48 kHz.
    fn band_db(kind: usize, freq: f32, gain: f32, q: f32, slope: f32, at: &[f32]) -> Vec<f64> {
        EqBand { kind, freq, gain, q, slope, place: 0 }.curve(at, 48000.0).into_iter().map(f64::from).collect()
    }

    #[test]
    fn eq_bands_at_12_db_an_octave_are_the_textbook_ones() {
        let freqs: Vec<f32> = (0..60).map(|i| 20.0 * 1.12f32.powi(i)).collect();
        for (freq, gain, q) in [(150.0, 9.0, 0.7), (2000.0, -12.0, 3.0), (9000.0, 4.0, 0.3)] {
            for (kind, set) in [
                (eq::LOW_SHELF, &(|b: &mut Biquad| b.low_shelf(freq as f64, gain as f64, q as f64, 48000.0)) as &dyn Fn(&mut Biquad)),
                (eq::HIGH_SHELF, &|b: &mut Biquad| b.high_shelf(freq as f64, gain as f64, q as f64, 48000.0)),
                (eq::BELL, &|b: &mut Biquad| b.peak(freq as f64, gain as f64, q as f64, 48000.0)),
                (eq::LOW_CUT, &|b: &mut Biquad| b.highpass_q(freq as f64, q as f64, 48000.0)),
                (eq::HIGH_CUT, &|b: &mut Biquad| b.lowpass_q(freq as f64, q as f64, 48000.0)),
            ] {
                let mut textbook = Biquad::default();
                set(&mut textbook);
                for (f, db) in freqs.iter().zip(band_db(kind, freq, gain, q, 12.0, &freqs)) {
                    let want = textbook.response(*f as f64, 48000.0);
                    assert!((db - want).abs() < 1e-3 * want.abs().max(1.0), "{} at {f} Hz: {db} against {want}", eq::TYPES[kind]);
                }
            }
        }
    }

    #[test]
    fn a_bands_slope_sets_how_steep_its_sides_are() {
        for slope in eq::SLOPE_DB {
            let (s, order) = (slope as f64, slope as f64 / 6.0);
            // A cut: 3 dB down at its frequency, then falling as a Butterworth filter of its order.
            let cut = band_db(eq::LOW_CUT, 1000.0, 0.0, FRAC_1_SQRT_2 as f32, slope, &[1000.0, 125.0, 62.5]);
            assert!((cut[0] + 3.01).abs() < 0.05, "{slope} dB: {:.2} dB at the cutoff", cut[0]);
            assert!((cut[1] - cut[2] - s).abs() < 0.5, "{slope} dB: {:.1} dB an octave far below", cut[1] - cut[2]);
            assert!((cut[1] + 10.0 * (1.0 + 8f64.powf(2.0 * order)).log10()).abs() < 0.5, "{slope} dB: {:.1} dB three octaves down", cut[1]);
            let high = band_db(eq::HIGH_CUT, 1000.0, 0.0, FRAC_1_SQRT_2 as f32, slope, &[1000.0, 8000.0]);
            assert!((high[0] + 3.01).abs() < 0.05 && high[1] < -15.0 * order + 3.0, "{slope} dB high cut: {high:?}");
            // A band-pass: all of its frequency, half the power a Q's width apart, then each side falling
            // as steeply as the slope.
            let q = 2.0f32;
            let edge = |up: bool| 1000.0 * ((1.0 + 0.25 / (q * q)).sqrt() + if up { 0.5 / q } else { -0.5 / q });
            let pass = band_db(eq::BAND_PASS, 1000.0, 0.0, q, slope, &[1000.0, edge(false), edge(true), 1000.0 / 32.0, 1000.0 / 64.0]);
            assert!(pass[0].abs() < 0.01 && (pass[1] + 3.01).abs() < 0.05 && (pass[2] + 3.01).abs() < 0.05, "{slope} dB band-pass: {pass:?}");
            assert!((pass[3] - pass[4] - s).abs() < 0.5, "{slope} dB: the band-pass's side falls {:.1} dB an octave", pass[3] - pass[4]);
            // A notch: nothing at its frequency, half the power at the same edges.
            let notch = band_db(eq::NOTCH, 1000.0, 0.0, q, slope, &[1000.0, edge(false), edge(true)]);
            assert!(notch[0] < -60.0 && (notch[1] + 3.01).abs() < 0.05 && (notch[2] + 3.01).abs() < 0.05, "{slope} dB notch: {notch:?}");
            // A shelf: half its step at its frequency, steeper the higher the slope.
            let shelf = band_db(eq::LOW_SHELF, 1000.0, 24.0, FRAC_1_SQRT_2 as f32, slope, &[1000.0, 20.0, 20000.0, 840.0, 1190.0]);
            assert!((shelf[0] - 12.0).abs() < 0.05 && (shelf[1] - 24.0).abs() < 0.5 && shelf[2].abs() < 0.5, "{slope} dB shelf: {shelf:?}");
            assert!(shelf[3] - shelf[4] > 0.9 * s * 0.5 * 0.5, "{slope} dB: the shelf's step falls {:.1} dB in the half-octave around it", shelf[3] - shelf[4]);
            // A bell: all its gain at its frequency; at any slope but 12, flat across its band.
            let bell = band_db(eq::BELL, 1000.0, 12.0, 0.5, slope, &[1000.0, 600.0, 1660.0, 20.0, 20000.0]);
            assert!((bell[0] - 12.0).abs() < 0.05 && bell[3].abs() < 1.0 && bell[4].abs() < 1.0, "{slope} dB bell: {bell:?}");
            if slope >= 24.0 {
                assert!(bell[1] > 10.5 && bell[2] > 10.5, "{slope} dB: flat across its band: {bell:?}");
            }
        }
    }

    #[test]
    fn multiband_passes_quiet_audio_and_compresses_only_the_loud_band() {
        use crate::model::multiband as mb;
        for hz in [80.0, 1000.0, 8000.0] {
            let out = level_through(&mut Multiband::new(48000.0), &multiband(&[]), hz, 0.05);
            assert!((out / 0.05 - 1.0).abs() < 0.2, "{hz} Hz below every threshold comes through: {out}");
        }
        let squash = multiband(&[(mb::band(0, mb::THRESHOLD), -30.0), (mb::band(0, mb::RATIO), 10.0), (mb::band(1, mb::RATIO), 1.0), (mb::band(2, mb::RATIO), 1.0)]);
        let mut fx = Multiband::new(48000.0);
        let bass = level_through(&mut fx, &squash, 80.0, 0.5);
        assert!(bass < 0.25, "the low band is compressed: {bass}");
        assert!(fx.probe().unwrap().bands[0] < 0.5 && fx.probe().unwrap().bands[2] > 0.99, "and only the low band reports reduction");
        let treble = level_through(&mut Multiband::new(48000.0), &squash, 8000.0, 0.5);
        assert!(treble > 0.4, "the highs pass untouched: {treble}");
    }

    #[test]
    fn multiband_bands_add_back_flat_however_close_its_crossovers() {
        use crate::model::multiband as mb;
        let mut edits = vec![(mb::LOW_CROSS, 1000.0), (mb::HIGH_CROSS, 1500.0)];
        for b in 0..3 {
            edits.extend([(mb::band(b, mb::THRESHOLD), 0.0), (mb::band(b, mb::RATIO), 1.0)]);
        }
        let flat = multiband(&edits);
        for hz in [300.0, 800.0, 1000.0, 1200.0, 1500.0, 2000.0, 5000.0] {
            let out = level_through(&mut Multiband::new(48000.0), &flat, hz, 0.1);
            // 0.05 dB: it dipped 6.9 dB at 1200 Hz with the low band's phase left unturned.
            assert!((out / 0.1 - 1.0).abs() < 0.006, "{hz} Hz comes out at its level: {out}");
        }
    }
}

#[cfg(test)]
mod delay_tests {
    use super::*;
    use crate::model::delay as d;

    fn values(edits: &[(usize, f32)]) -> Vec<f32> {
        let mut dev = crate::model::Device::create("Delay", crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            dev.params[*i].value = dev.params[*i].normalize(*v);
        }
        dev.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// A click through the delay at `tempo`, only the echoes (no dry), over `seconds`.
    fn echoes(params: &[f32], tempo: f64, seconds: f32) -> (Vec<f32>, Vec<f32>) {
        let mut delay = Delay::new(48000.0);
        let (mut l, mut r) = (Vec::new(), Vec::new());
        for frame in 0..(seconds * 48000.0 / SLICE as f32) as u64 {
            let mut buf = Block::default();
            if frame == 0 {
                (buf.l[0], buf.r[0]) = (1.0, 1.0);
            }
            let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo, playing: true, frame: frame * SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            delay.process(&ctx, params, &mut buf);
            l.extend_from_slice(&buf.l);
            r.extend_from_slice(&buf.r);
        }
        (l, r)
    }

    #[test]
    fn an_echo_between_samples_keeps_its_top_end() {
        // About 12000.5 samples: read by straight lines halfway between two, an echo of 15 kHz came
        // back 5.1 dB down, and lost as much again on every repeat.
        let params = values(&[(d::SYNC, 0.0), (d::TIME, 250.0104), (d::FEEDBACK, 0.0), (d::MIX, 100.0)]);
        let between = params[d::TIME] as f64 / 1000.0 * 48000.0;
        assert!((between.fract() - 0.5).abs() < 0.05, "{between} samples");
        let mut delay = Delay::new(48000.0);
        let mut out = Vec::new();
        for frame in 0..(1.0 * 48000.0 / SLICE as f32) as u64 {
            let mut buf = Block::default();
            for i in 0..SLICE {
                let n = frame as usize * SLICE + i;
                buf.l[i] = (0.5 * (std::f64::consts::TAU * 15000.0 * n as f64 / 48000.0).sin()) as f32;
                buf.r[i] = buf.l[i];
            }
            let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: true, frame: frame * SLICE as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            delay.process(&ctx, &params, &mut buf);
            out.extend_from_slice(&buf.l);
        }
        let echo = &out[24000..];
        let level = (echo.iter().map(|v| v * v).sum::<f32>() / echo.len() as f32).sqrt() * std::f32::consts::SQRT_2;
        let db = 20.0 * (level / 0.5).log10();
        assert!(db.abs() < 0.1, "the echo at {db:.2} dB");
    }

    /// The sample of the loudest echo between `from` and `to` seconds, and its level.
    fn echo(x: &[f32], from: f32, to: f32) -> (usize, f32) {
        let (a, b) = ((from * 48000.0) as usize, (to * 48000.0) as usize);
        x[a..b].iter().enumerate().map(|(i, v)| (a + i, v.abs())).max_by(|p, q| p.1.total_cmp(&q.1)).unwrap()
    }

    #[test]
    fn synced_echoes_follow_the_tempo_and_unsynced_ones_the_milliseconds() {
        let quarter = values(&[(d::DIVISION, 2.0), (d::MIX, 100.0), (d::FEEDBACK, 50.0)]);
        let (l, _) = echoes(&quarter, 120.0, 1.2);
        assert!(echo(&l, 0.4, 0.6).0.abs_diff(24000) < 3, "a quarter at 120 bpm is half a second");
        let (slow, _) = echoes(&quarter, 60.0, 1.2);
        assert!(echo(&slow, 0.9, 1.1).0.abs_diff(48000) < 3, "and a second at 60");
        let dotted = values(&[(d::DIVISION, 3.0), (d::FEEL, 1.0), (d::MIX, 100.0)]);
        assert!(echo(&echoes(&dotted, 120.0, 0.5).0, 0.3, 0.45).0.abs_diff(18000) < 3, "a dotted eighth at 120 is 0.375 s");
        let free = values(&[(d::SYNC, 0.0), (d::TIME, 100.0), (d::MIX, 100.0)]);
        assert!(echo(&echoes(&free, 120.0, 0.3).0, 0.05, 0.2).0.abs_diff(4800) < 3, "unsynced it is 100 ms whatever the tempo");
    }

    #[test]
    fn ping_pong_bounces_the_echoes_between_the_sides() {
        let ping = values(&[(d::DIVISION, 2.0), (d::MIX, 100.0), (d::FEEDBACK, 60.0), (d::MODE, d::PING_PONG as f32)]);
        let (l, r) = echoes(&ping, 120.0, 1.2);
        let (first, second) = ((0.45, 0.55), (0.95, 1.05));
        assert!(echo(&l, first.0, first.1).1 > 0.3 && echo(&r, first.0, first.1).1 < 1e-3, "the first echo is on the left");
        assert!(echo(&r, second.0, second.1).1 > 0.15 && echo(&l, second.0, second.1).1 < 1e-3, "the second on the right");
        let narrow = values(&[(d::DIVISION, 2.0), (d::MIX, 100.0), (d::FEEDBACK, 60.0), (d::MODE, d::PING_PONG as f32), (d::WIDTH, 0.0)]);
        let (l, r) = echoes(&narrow, 120.0, 0.6);
        assert!((echo(&l, first.0, first.1).1 - echo(&r, first.0, first.1).1).abs() < 1e-6, "no width puts them in the middle");
        let stereo = values(&[(d::DIVISION, 2.0), (d::MIX, 100.0)]);
        let (l, r) = echoes(&stereo, 120.0, 0.6);
        assert!(echo(&l, first.0, first.1).1 > 0.5 && echo(&r, first.0, first.1).1 > 0.5, "stereo echoes each side");
    }
}

#[cfg(test)]
mod lookahead_tests {
    use super::*;
    use crate::model::{Device, Uid, compressor as c, multiband as mb};

    fn ctx() -> Context {
        Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: true, frame: 0, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 }
    }

    fn values(name: &str, edits: &[(usize, f32)]) -> Vec<f32> {
        let mut d = Device::create(name, Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// Runs `fx` over `input` (one side; the other the same) a block at a time.
    fn run(fx: &mut dyn Effect, params: &[f32], input: &[f32]) -> Vec<f32> {
        run_at(4, fx, params, input)
    }

    /// The same with the settings letting devices oversample `oversample` times.
    fn run_at(oversample: usize, fx: &mut dyn Effect, params: &[f32], input: &[f32]) -> Vec<f32> {
        let mut out = Vec::new();
        for chunk in input.chunks(SLICE) {
            let mut block = Block::default();
            block.l[..chunk.len()].copy_from_slice(chunk);
            block.r[..chunk.len()].copy_from_slice(chunk);
            fx.process(&Context { oversample, ..ctx() }, params, &mut block);
            out.extend_from_slice(&block.l[..chunk.len()]);
        }
        out
    }

    #[test]
    fn a_fast_compressor_turns_a_low_tone_down_without_bending_it() {
        // Releasing within a 50 Hz cycle, it rode the waveform: distortion 22 dB under the tone.
        let tone: Vec<f32> = (0..96000).map(|i| (0.5 * (std::f64::consts::TAU * 50.0 * i as f64 / 48000.0).sin()) as f32).collect();
        let fast = values("Compressor", &[(c::THRESHOLD, -24.0), (c::RATIO, 8.0), (c::ATTACK, 0.1), (c::RELEASE, 10.0)]);
        let low = values("Multiband", &[(mb::band(0, mb::THRESHOLD), -30.0), (mb::band(0, mb::RATIO), 8.0), (mb::band(0, mb::ATTACK), 0.1), (mb::band(0, mb::RELEASE), 10.0)]);
        for (name, out) in [("compressor", run(&mut Compressor::new(48000.0), &fast, &tone)), ("multiband", run(&mut Multiband::new(48000.0), &low, &tone))] {
            // What comes out is the tone turned down, and nothing else: against the tone at its best
            // fitting level (and turn, for the multiband's crossovers), what is left over.
            let (out, tone) = (&out[48000..], &tone[48000..]);
            let shifted: Vec<f32> = (0..tone.len()).map(|i| (0.5 * (std::f64::consts::TAU * 50.0 * (48000 + i) as f64 / 48000.0).cos()) as f32).collect();
            let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| *x as f64 * *y as f64).sum::<f64>();
            let (a, b) = (dot(out, tone) / dot(tone, tone), dot(out, &shifted) / dot(&shifted, &shifted));
            let left = out.iter().zip(tone).zip(&shifted).fold(0f64, |m, ((o, s), c)| m.max((*o as f64 - a * *s as f64 - b * *c as f64).abs()));
            let gain = (a * a + b * b).sqrt();
            assert!(gain < 0.5, "{name}: it turns the tone down: {gain}");
            assert!(left < 1e-3 * gain, "{name}: and leaves it a sine: {left} left over");
        }
    }

    #[test]
    fn a_compressor_looking_ahead_lets_its_input_out_that_much_later() {
        // 10 ms at 48 kHz, quiet enough not to be turned down.
        let params = values("Compressor", &[(c::LOOKAHEAD, 3.0)]);
        let input: Vec<f32> = (0..2048).map(|i| if i == 100 { 0.1 } else { 0.0 }).collect();
        let out = run(&mut Compressor::new(48000.0), &params, &input);
        assert_eq!(out.iter().position(|x| x.abs() > 1e-6), Some(580));
        assert!((out[580] - 0.1).abs() < 1e-6);
        let params = values("Multiband", &[(mb::LOOKAHEAD, 3.0)]);
        let out = run(&mut Multiband::new(48000.0), &params, &input);
        assert!(out[..580].iter().all(|x| x.abs() < 1e-6), "the multiband too, every band");
        assert!(out[580..].iter().any(|x| x.abs() > 1e-3));
    }

    #[test]
    fn a_limiter_keeps_every_peak_under_its_ceiling() {
        use crate::model::limiter as l;
        // Bursts of a loud sine out of silence, the first sample of each at its peak.
        let input: Vec<f32> = (0..24000)
            .map(|i| {
                let burst = (i / 3000) % 2 == 1;
                if burst { 3.0 * (std::f32::consts::TAU * 220.0 * (i % 3000) as f32 / 48000.0).cos() } else { 0.01 }
            })
            .collect();
        for ahead in [0.0, 1.0, 2.0, 3.0] {
            let params = values("Limiter", &[(l::GAIN, 6.0), (l::CEILING, -1.0), (l::LOOKAHEAD, ahead)]);
            let out = run(&mut Limiter::new(48000.0), &params, &input);
            let most = out.iter().fold(0f32, |m, x| m.max(x.abs()));
            assert!(most <= db_to_gain(-1.0) as f32 + 1e-4, "lookahead {ahead}: a peak of {most} got past");
            // A burst's sudden start overshoots between its samples, which it turns down too.
            assert!(most > db_to_gain(-1.0) as f32 * 0.9, "and it limits to the ceiling, not far below: {most}");
        }
        let params = values("Limiter", &[]);
        let quiet: Vec<f32> = (0..1024).map(|i| if i == 100 { 0.1 } else { 0.0 }).collect();
        let out = run(&mut Limiter::new(48000.0), &params, &quiet);
        let late = 48 + super::super::oversample::DELAY;
        assert_eq!(out.iter().position(|x| x.abs() > 1e-6), Some(100 + late), "under its ceiling it passes, 1 ms late and as long as finding peaks between samples takes");
        assert!((out[100 + late] - 0.1).abs() < 1e-6);
        assert_eq!(Device::create("Limiter", Uid(1)).unwrap().builtin_latency(48000.0), late as u32, "and says so");
    }

    #[test]
    fn a_limiter_keeps_peaks_between_samples_under_its_ceiling() {
        use crate::model::limiter as l;
        // A tone at a quarter of the rate whose samples fall either side of its peaks, which lie
        // 3 dB above them.
        let input: Vec<f32> = (0..32768).map(|i| 0.9 * (std::f32::consts::FRAC_PI_2 * i as f32 + std::f32::consts::FRAC_PI_4).sin()).collect();
        let params = values("Limiter", &[(l::GAIN, 6.0), (l::CEILING, -0.3)]);
        let peak_at = |oversample: usize| {
            let out = run_at(oversample, &mut Limiter::new(48000.0), &params, &input);
            20.0 * super::super::measure::true_peak(&out[out.len() - 8192..]).log10()
        };
        // Sample peaks alone, it let them out 2.9 dB over.
        let peak = peak_at(4);
        assert!(peak < -0.2, "{peak:.2} dBTP");
        assert!(peak > -0.6, "and not much under: {peak:.2} dBTP");
        assert!(peak_at(1) > 2.0, "with oversampling off, it hears sample peaks alone");
    }

    #[test]
    fn looking_ahead_a_compressor_is_down_before_a_hit_arrives() {
        // A hit out of silence, fast attack and a hard ratio: without lookahead its first moments get
        // through before the compressor reacts.
        let edits = |ahead: f32| values("Compressor", &[(c::THRESHOLD, -20.0), (c::RATIO, 20.0), (c::ATTACK, 1.0), (c::LOOKAHEAD, ahead)]);
        let input: Vec<f32> = (0..4800).map(|i| if i >= 1000 { 1.0 } else { 0.0 }).collect();
        let late = |ahead: f32| {
            let out = run(&mut Compressor::new(48000.0), &edits(ahead), &input);
            let start = 1000 + crate::model::lookahead::samples(ahead, 48000.0);
            out[start..start + 48].iter().copied().fold(0f32, f32::max)
        };
        let (now, ahead) = (late(0.0), late(2.0));
        assert!(now > 0.5, "with no lookahead the hit's start gets through: {now}");
        assert!(ahead < now * 0.5, "5 ms ahead it is turned down as it arrives: {ahead} against {now}");
    }
}

#[cfg(test)]
mod transient_tests {
    use super::*;
    use crate::model::transient as t;

    /// A hit's level in its first 8 ms and in its tail (100 to 300 ms), shaped by `params`, against
    /// as it came in.
    fn shaped(attack: f32, sustain: f32) -> (f32, f32) {
        let (before, after) = transient_preview(&[attack, sustain, 0.0], 0.4, 400);
        let part = |v: &[f32], a: usize, b: usize| v[a..b].iter().sum::<f32>();
        (part(&after, 0, 8) / part(&before, 0, 8), part(&after, 100, 300) / part(&before, 100, 300))
    }

    #[test]
    fn a_transient_shaper_moves_a_hits_attack_and_its_sustain_apart() {
        let (before, after) = transient_preview(&[0.0, 0.0, 0.0], 0.4, 400);
        assert_eq!(before, after, "at rest it passes its input as it is");
        let (hit, tail) = shaped(100.0, 0.0);
        assert!(hit > 1.5 && (tail - 1.0).abs() < 0.1, "attack up: the hit louder ({hit}), the tail as it was ({tail})");
        let (hit, _) = shaped(-100.0, 0.0);
        assert!(hit < 0.7, "attack down: the hit softer ({hit})");
        let (hit, tail) = shaped(0.0, 100.0);
        assert!(tail > 1.5 && (hit - 1.0).abs() < 0.15, "sustain up: the tail louder ({tail}), the hit as it was ({hit})");
        let (_, tail) = shaped(0.0, -100.0);
        assert!(tail < 0.7, "sustain down: the tail softer ({tail})");
        let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: true, frame: 0, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
        let mut block = Block::default();
        block.l[0] = 0.5;
        TransientShaper::new(48000.0).process(&ctx, &[0.0, 0.0, -6.0], &mut block);
        assert!((block.l[0] - 0.5 * db_to_gain(-6.0) as f32).abs() < 1e-6, "and its output level");
    }

    #[test]
    fn a_steady_tone_passes_a_transient_shaper_as_it_came() {
        // Its followers rode each cycle of a low tone: 40 Hz came out 2.4 dB up, its waveform bent
        // (distortion 34 dB under it).
        for hz in [40.0, 60.0, 1000.0] {
            let tone: Vec<f32> = (0..48000).map(|i| (0.5 * (std::f64::consts::TAU * hz * i as f64 / 48000.0).sin()) as f32).collect();
            let mut shaper = TransientShaper::new(48000.0);
            let mut out = Vec::new();
            for (k, chunk) in tone.chunks(SLICE).enumerate() {
                let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: chunk.len(), tempo: 120.0, playing: true, frame: (k * SLICE) as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
                let mut block = Block::default();
                block.l[..chunk.len()].copy_from_slice(chunk);
                block.r[..chunk.len()].copy_from_slice(chunk);
                shaper.process(&ctx, &[100.0, 100.0, 0.0], &mut block);
                out.extend_from_slice(&block.l[..chunk.len()]);
            }
            let apart = out[24000..].iter().zip(&tone[24000..]).fold(0f32, |m, (a, b)| m.max((a - b).abs()));
            assert!(apart < 1e-4, "{hz} Hz comes out as it went in: {apart}");
        }
    }
}

#[cfg(test)]
mod effect_tests {
    use super::*;
    use crate::model::{compressor as c, delay as d, distortion as di, duck, eq, limiter as li, multiband as mb, reverb as r, transient as t};
    use rustfft::FftPlanner;
    use rustfft::num_complex::Complex;

    const RATE: f32 = 48000.0;

    fn values(device: &str, edits: &[(usize, f32)]) -> Vec<f32> {
        let mut dev = crate::model::Device::create(device, crate::model::Uid(1)).unwrap();
        for (i, v) in edits {
            dev.params[*i].value = dev.params[*i].normalize(*v);
        }
        dev.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    fn ctx(len: usize, frame: u64, tempo: f64) -> Context {
        Context { sample_rate: RATE, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len, tempo, playing: true, frame, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 }
    }

    /// `seconds` of `input` (each sample from its time) through `effect`, keyed by `key` if given.
    fn through(effect: &mut dyn Effect, params: &[f32], seconds: f32, input: impl Fn(f32) -> (f32, f32), key: Option<&dyn Fn(f32) -> f32>) -> (Vec<f32>, Vec<f32>) {
        let (mut l, mut r) = (Vec::new(), Vec::new());
        let blocks = (seconds * RATE / SLICE as f32).ceil() as u64;
        for block in 0..blocks {
            let mut buf = Block::default();
            let mut keyed = Block::default();
            for i in 0..SLICE {
                let time = (block * SLICE as u64 + i as u64) as f32 / RATE;
                (buf.l[i], buf.r[i]) = input(time);
                if let Some(k) = key {
                    let v = k(time);
                    (keyed.l[i], keyed.r[i]) = (v, v);
                }
            }
            effect.process_with(&ctx(SLICE, block * SLICE as u64, 120.0), params, &mut buf, key.map(|_| &keyed), &[]);
            l.extend_from_slice(&buf.l);
            r.extend_from_slice(&buf.r);
        }
        (l, r)
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    fn db(x: f32) -> f32 {
        20.0 * x.max(1e-9).log10()
    }

    fn at(seconds: f32) -> usize {
        (seconds * RATE) as usize
    }

    /// The level at `hz` in dB over `x`'s first 8192 samples.
    fn level_at(x: &[f32], hz: f32) -> f32 {
        let n = 8192;
        let mut s: Vec<Complex<f32>> = x[..n].iter().enumerate().map(|(i, v)| Complex::new(*v * (0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos()), 0.0)).collect();
        FftPlanner::new().plan_fft_forward(n).process(&mut s);
        let k = (hz * n as f32 / RATE).round() as usize;
        db(s[k - 2..=k + 2].iter().map(|c| c.norm()).fold(0.0, f32::max) / n as f32 * 4.0)
    }

    fn sine(hz: f32, amplitude: f32) -> impl Fn(f32) -> (f32, f32) {
        move |t| {
            let v = (std::f32::consts::TAU * hz * t).sin() * amplitude;
            (v, v)
        }
    }

    /// A burst of a sine for `length` seconds from the start.
    fn burst(hz: f32, amplitude: f32, length: f32) -> impl Fn(f32) -> (f32, f32) {
        move |t| {
            let v = if t < length { (std::f32::consts::TAU * hz * t).sin() * amplitude } else { 0.0 };
            (v, v)
        }
    }

    #[test]
    fn the_delay_loop_cuts_offsets_wobbles_ducks_and_saturates() {
        let delay = |edits: &[(usize, f32)]| {
            let mut e = vec![(d::SYNC, 0.0), (d::TIME, 200.0), (d::FEEDBACK, 60.0), (d::MIX, 100.0), (d::WIDTH, 0.0)];
            e.extend_from_slice(edits);
            values("Delay", &e)
        };
        // The second echo of a low burst is cut by a low cut, of a high one by a high cut.
        let second = |edits: &[(usize, f32)], hz: f32| {
            let (l, _) = through(&mut Delay::new(RATE as f64), &delay(edits), 0.7, burst(hz, 0.5, 0.05), None);
            db(rms(&l[at(0.4)..at(0.45)]))
        };
        assert!(second(&[(d::LOW_CUT, 800.0)], 100.0) < second(&[], 100.0) - 12.0, "a low cut thins the echoes of a low note: {:.1} against {:.1} dB", second(&[(d::LOW_CUT, 800.0)], 100.0), second(&[], 100.0));
        assert!(second(&[(d::HIGH_CUT, 1500.0)], 6000.0) < second(&[], 6000.0) - 12.0, "a high cut dulls the echoes of a high one");
        // Offset: the right side's echo comes later.
        let (l, r) = through(&mut Delay::new(RATE as f64), &delay(&[(d::OFFSET, 50.0), (d::FEEDBACK, 0.0), (d::WIDTH, 100.0)]), 0.5, burst(1000.0, 0.5, 0.02), None);
        let onset = |x: &[f32]| x[at(0.05)..].iter().position(|v| v.abs() > 0.1).unwrap_or(0) as f32 / RATE + 0.05;
        assert!((onset(&l) - 0.2).abs() < 0.005 && (onset(&r) - 0.3).abs() < 0.005, "left at {:.3} s, right at {:.3}", onset(&l), onset(&r));
        // Modulation wobbles the echo's pitch; without it the echo is a steady tone.
        let wobble = |depth: f32| {
            let (l, _) = through(&mut Delay::new(RATE as f64), &delay(&[(d::MOD_DEPTH, depth), (d::MOD_RATE, 4.0), (d::FEEDBACK, 0.0)]), 0.6, burst(1000.0, 0.5, 0.3), None);
            let echo = &l[at(0.25)..at(0.5)];
            let ups: Vec<usize> = (0..echo.len() - 1).filter(|&i| echo[i] <= 0.0 && echo[i + 1] > 0.0).collect();
            let periods: Vec<f32> = ups.windows(2).map(|w| (w[1] - w[0]) as f32).collect();
            let (lo, hi) = periods.iter().fold((f32::MAX, f32::MIN), |(l, h), p| (l.min(*p), h.max(*p)));
            hi / lo
        };
        assert!(wobble(5.0) > 1.05 && wobble(0.0) < 1.03, "the pitch wobbles {:.2} with it, {:.2} without", wobble(5.0), wobble(0.0));
        // Ducked, the echoes are held down while the dry plays.
        let ducked = |duck: f32| {
            let (l, _) = through(&mut Delay::new(RATE as f64), &delay(&[(d::DUCK, duck)]), 1.0, sine(500.0, 0.5), None);
            db(rms(&l[at(0.5)..]))
        };
        assert!(ducked(100.0) < ducked(0.0) - 15.0, "{:.1} dB ducked against {:.1}", ducked(100.0), ducked(0.0));
        // Saturated, a loud loop's echoes are rounded off and held under.
        let loud = |saturation: f32| {
            let (l, _) = through(&mut Delay::new(RATE as f64), &delay(&[(d::SATURATION, saturation), (d::FEEDBACK, 90.0)]), 0.7, burst(300.0, 0.95, 0.1), None);
            l[at(0.4)..at(0.5)].iter().fold(0.0f32, |m, v| m.max(v.abs()))
        };
        assert!(loud(100.0) < loud(0.0) * 0.8, "{:.2} saturated against {:.2}", loud(100.0), loud(0.0));
    }

    #[test]
    fn the_compressor_knees_detects_rms_listens_above_its_cut_mixes_and_takes_a_key() {
        // The knee: at the threshold itself a 12 dB knee has begun to turn down.
        assert!((compressor_curve(-12.0, -12.0, 4.0, 0.0, 12.0) - (-12.0 - 1.125)).abs() < 0.01);
        assert_eq!(compressor_curve(-12.0, -12.0, 4.0, 0.0, 0.0), -12.0);
        let comp = |edits: &[(usize, f32)]| {
            let mut e = vec![(c::THRESHOLD, -14.0), (c::RATIO, 20.0), (c::ATTACK, 0.1), (c::RELEASE, 10.0)];
            e.extend_from_slice(edits);
            values("Compressor", &e)
        };
        let level = |edits: &[(usize, f32)], hz: f32, amplitude: f32| {
            let (l, _) = through(&mut Compressor::new(RATE as f64), &comp(edits), 0.5, sine(hz, amplitude), None);
            db(rms(&l[at(0.3)..]))
        };
        // A sine 12 dB under full scale peaks over a -14 dB threshold but its RMS (-15 dB) doesn't.
        let a = db_to_gain(-12.0) as f32;
        assert!(level(&[(c::DETECT, 0.0)], 1000.0, a) < level(&[(c::DETECT, 1.0)], 1000.0, a) - 1.5, "peak {:.1} against RMS {:.1} dB", level(&[(c::DETECT, 0.0)], 1000.0, a), level(&[(c::DETECT, 1.0)], 1000.0, a));
        // A low note under the key cut goes uncompressed.
        assert!(level(&[(c::KEY_CUT, 500.0)], 60.0, 0.9) > level(&[], 60.0, 0.9) + 6.0, "the key cut: {:.1} against {:.1}", level(&[(c::KEY_CUT, 500.0)], 60.0, 0.9), level(&[], 60.0, 0.9));
        // Half the mix, half the reduction (in level).
        let (full, half, none) = (level(&[(c::MIX, 100.0)], 1000.0, 0.9), level(&[(c::MIX, 50.0)], 1000.0, 0.9), level(&[(c::MIX, 0.0)], 1000.0, 0.9));
        assert!(half > full + 2.0 && half < none - 1.0 && (none - db(0.9 / 2f32.sqrt())).abs() < 0.2, "{full:.1} {half:.1} {none:.1}");
        // Keyed by a loud sidechain, a quiet input is turned down.
        let keyed = |key: Option<&dyn Fn(f32) -> f32>| {
            let (l, _) = through(&mut Compressor::new(RATE as f64), &comp(&[]), 0.5, sine(1000.0, 0.05), key);
            db(rms(&l[at(0.3)..]))
        };
        let loud = |t: f32| (std::f32::consts::TAU * 200.0 * t).sin() * 0.9;
        assert!(keyed(Some(&loud)) < keyed(None) - 10.0, "keyed {:.1} against {:.1}", keyed(Some(&loud)), keyed(None));
    }

    #[test]
    fn the_multiband_knees_and_mixes_the_limiter_links_and_the_shaper_mixes() {
        let multi = |edits: &[(usize, f32)]| {
            let mut e = vec![(mb::band(1, mb::THRESHOLD), -20.0), (mb::band(1, mb::RATIO), 20.0), (mb::band(1, mb::ATTACK), 0.1)];
            e.extend_from_slice(edits);
            values("Multiband", &e)
        };
        let level = |edits: &[(usize, f32)]| {
            let (l, _) = through(&mut Multiband::new(RATE as f64), &multi(edits), 0.5, sine(1000.0, 0.5), None);
            db(rms(&l[at(0.3)..]))
        };
        assert!((level(&[(mb::MIX, 0.0)]) - db(0.5 / 2f32.sqrt())).abs() < 0.5, "no mix, the sum as it went in: {:.1}", level(&[(mb::MIX, 0.0)]));
        assert!(level(&[(mb::MIX, 100.0)]) < level(&[(mb::MIX, 0.0)]) - 8.0);
        // A knee at the threshold: a tone right at it is turned down a little with one, not without.
        let at_threshold = db_to_gain(-20.0) as f32;
        let knee = |knee: f32| {
            let (l, _) = through(&mut Multiband::new(RATE as f64), &multi(&[(mb::KNEE, knee)]), 0.5, sine(1000.0, at_threshold), None);
            db(rms(&l[at(0.3)..]))
        };
        assert!(knee(12.0) < knee(0.0) - 0.7, "the knee: {:.2} against {:.2}", knee(12.0), knee(0.0));
        // Linked, the quiet right side is held down as the loud left is; unlinked it is left alone.
        let linked = |link: f32| {
            let p = values("Limiter", &[(li::CEILING, -12.0), (li::LINK, link), (li::RELEASE, 1000.0)]);
            let (_, r) = through(&mut Limiter::new(RATE as f64), &p, 0.3, |t| ((std::f32::consts::TAU * 1000.0 * t).sin() * 0.9, (std::f32::consts::TAU * 1000.0 * t).sin() * 0.05), None);
            db(rms(&r[at(0.2)..]))
        };
        assert!(linked(100.0) < linked(0.0) - 10.0, "linked {:.1} against unlinked {:.1} dB", linked(100.0), linked(0.0));
        // The shaper at no mix leaves the hit alone.
        let shaped = |mix: f32| {
            let p = values("Transient Shaper", &[(t::ATTACK, 100.0), (t::MIX, mix)]);
            let (l, _) = through(&mut TransientShaper::new(RATE as f64), &p, 0.2, |t| { let v = (std::f32::consts::TAU * 100.0 * t).sin() * (-t / 0.05).exp(); (v, v) }, None);
            l[..at(0.01)].iter().fold(0.0f32, |m, v| m.max(v.abs()))
        };
        // The hit's own first peak is 0.95 (a 100 Hz sine dying over 50 ms).
        assert!((shaped(0.0) - 0.95).abs() < 0.03 && shaped(100.0) > 1.3, "{:.2} at no mix, {:.2} at full", shaped(0.0), shaped(100.0));
    }

    #[test]
    fn the_ducker_listens_between_its_key_cuts_and_the_distortion_keeps_its_lows_clean() {
        let ducked = |edits: &[(usize, f32)]| {
            let mut e = vec![(duck::THRESHOLD, -30.0)];
            e.extend_from_slice(edits);
            let p = values("Ducker", &e);
            let key = |t: f32| if (t % 0.5) < 0.05 { (std::f32::consts::TAU * 5000.0 * t).sin() * 0.8 } else { 0.0 };
            let (l, _) = through(&mut Ducker::default(), &p, 0.6, sine(300.0, 0.5), Some(&key));
            db(rms(&l[at(0.5)..at(0.55)]))
        };
        assert!(ducked(&[(duck::KEY_HIGH, 300.0)]) > ducked(&[]) + 6.0, "a key above the high cut doesn't duck: {:.1} against {:.1}", ducked(&[(duck::KEY_HIGH, 300.0)]), ducked(&[]));
        assert!(ducked(&[(duck::KEY_LOW, 20.0)]) < ducked(&[(duck::KEY_HIGH, 300.0)]) - 6.0);
        // Clean lows: a bass under a hard drive keeps its harmonics out.
        let third = |clean: f32| {
            let p = values("Distortion", &[(di::MODE, 1.0), (di::DRIVE, 36.0), (di::CLEAN_LOWS, clean), (di::TONE, 20000.0)]);
            let (l, _) = through(&mut super::super::distortion::Distortion::new(), &p, 0.5, |t| { let v = (std::f32::consts::TAU * 60.0 * t).sin() * 0.3 + (std::f32::consts::TAU * 3000.0 * t).sin() * 0.3; (v, v) }, None);
            (level_at(&l[at(0.2)..], 180.0), level_at(&l[at(0.2)..], 60.0))
        };
        let (dirty, clean) = (third(20.0), third(200.0));
        // The bass goes round the shaper as it came in (0.3, -10.5 dB), its harmonics gone.
        assert!(clean.0 < dirty.0 - 20.0 && (clean.1 + 10.5).abs() < 1.5, "the bass's third harmonic {:.0} dB against {:.0}; the bass itself {:.1} dB", clean.0, dirty.0, clean.1);
    }

    #[test]
    fn the_reverb_diffuses_and_freezes_the_eq_places_its_bands_and_the_chorus_syncs() {
        let hall = |edits: &[(usize, f32)]| {
            let mut e = vec![(r::MIX, 100.0), (r::DECAY, 1.0), (r::EARLY, 0.0)];
            e.extend_from_slice(edits);
            values("Reverb", &e)
        };
        let click = |t: f32| if t < 0.001 { (1.0, 1.0) } else { (0.0, 0.0) };
        // Diffused, the tail is dense: its peaks sit nearer its level.
        let crest = |diffusion: f32| {
            let (l, _) = through(&mut super::super::reverb::Reverb::new(RATE as f64), &hall(&[(r::DIFFUSION, diffusion)]), 0.4, click, None);
            let tail = &l[at(0.15)..at(0.3)];
            db(tail.iter().fold(0.0f32, |m, v| m.max(v.abs())) / rms(tail))
        };
        assert!(crest(100.0) < crest(0.0) - 0.8, "crest {:.1} dB diffused against {:.1}", crest(100.0), crest(0.0));
        // Frozen, the hall holds its level instead of dying away.
        let held = |freeze: f32| {
            let p = hall(&[(r::FREEZE, freeze)]);
            let (l, _) = through(&mut super::super::reverb::Reverb::new(RATE as f64), &p, 3.0, |t| if t < 0.3 { ((std::f32::consts::TAU * 440.0 * t).sin() * 0.5, (std::f32::consts::TAU * 440.0 * t).sin() * 0.5) } else { (0.0, 0.0) }, None);
            db(rms(&l[at(2.5)..])) - db(rms(&l[at(0.5)..at(1.0)]))
        };
        assert!(held(1.0) > -3.0 && held(0.0) < -20.0, "frozen it falls {:.1} dB, unfrozen {:.1}", held(1.0), held(0.0));
        // A bell placed in the sides leaves a tone both sides share alone; in the middle it boosts it; on the left, the left.
        let placed = |place: f32| {
            let p = values("EQ", &[(eq::band(0, eq::ON), 1.0), (eq::band(0, eq::TYPE), eq::BELL as f32), (eq::band(0, eq::FREQ), 1000.0), (eq::band(0, eq::GAIN), 12.0), (eq::band(0, eq::Q), 1.0), (eq::band(0, eq::PLACE), place), (eq::band(1, eq::ON), 0.0), (eq::band(2, eq::ON), 0.0)]);
            let (l, r) = through(&mut Eq::new(RATE as f64), &p, 0.3, sine(1000.0, 0.2), None);
            (db(rms(&l[at(0.2)..])), db(rms(&r[at(0.2)..])))
        };
        let (stereo, mid, side, left) = (placed(0.0), placed(1.0), placed(2.0), placed(3.0));
        assert!((stereo.0 - mid.0).abs() < 0.2 && (side.0 - stereo.0 + 12.0).abs() < 0.3, "sides: {:.1}, middle {:.1}, stereo {:.1}", side.0, mid.0, stereo.0);
        assert!((left.0 - stereo.0).abs() < 0.2 && (left.1 - side.1).abs() < 0.3, "left: {:.1}/{:.1}", left.0, left.1);
        // Synced to a beat at 120, the chorus turns twice a second whatever its Rate says.
        let beat = (0..16).map(|k| k as f32).find(|k| (crate::model::note_value(*k, 0.0) - 1.0).abs() < 1e-6).expect("a beat among the note values");
        let p = values("Chorus", &[(crate::model::chorus::SYNC, 1.0), (crate::model::chorus::DIVISION, beat), (crate::model::chorus::RATE, 0.1)]);
        let mut chorus = super::super::chorus::Chorus::new(RATE as f64);
        let mut phases = Vec::new();
        for block in 0..(RATE as u64 / SLICE as u64) {
            let mut buf = Block::default();
            chorus.process_with(&ctx(SLICE, block * SLICE as u64, 120.0), &p, &mut buf, None, &[]);
            phases.push(chorus.probe().map_or(0.0, |pr| pr.phase));
        }
        let turns = phases.windows(2).filter(|w| w[1] < w[0]).count();
        assert_eq!(turns, 2, "turns in a second: {turns}");
    }
}

/// The Compressor and Multiband measured as Giannoulis, Massberg and Reiss measure compressors: the
/// static curve on steady tones, the time constants on steps, the distortion of a low tone.
#[cfg(test)]
mod dynamics_tests {
    use super::*;
    use crate::model::{Device, Uid, compressor as c, multiband as mb};

    const RATE: f64 = 48000.0;

    fn values(name: &str, edits: &[(usize, f32)]) -> Vec<f32> {
        let mut d = Device::create(name, Uid(1)).unwrap();
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// `left` and `right` through `fx`, a block at a time.
    fn run_stereo(fx: &mut dyn Effect, params: &[f32], left: &[f32], right: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let (mut l, mut r) = (Vec::new(), Vec::new());
        for (a, b) in left.chunks(SLICE).zip(right.chunks(SLICE)) {
            let mut block = Block::default();
            block.l[..a.len()].copy_from_slice(a);
            block.r[..b.len()].copy_from_slice(b);
            let ctx = Context { sample_rate: RATE as f32, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: a.len(), tempo: 120.0, playing: true, frame: 0, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            fx.process(&ctx, params, &mut block);
            l.extend_from_slice(&block.l[..a.len()]);
            r.extend_from_slice(&block.r[..b.len()]);
        }
        (l, r)
    }

    fn run(fx: &mut dyn Effect, params: &[f32], input: &[f32]) -> Vec<f32> {
        run_stereo(fx, params, input, input).0
    }

    fn tone(hz: f64, amplitude: f64, seconds: f64) -> Vec<f32> {
        (0..(seconds * RATE) as usize).map(|i| (amplitude * (std::f64::consts::TAU * hz * i as f64 / RATE).sin()) as f32).collect()
    }

    /// The amplitude of `hz` in `x` (which starts at sample `from` of a tone that started at 0), and
    /// what is left besides it against it, in dB: by least squares on a sine and a cosine.
    fn fit(x: &[f32], hz: f64, from: usize) -> (f64, f64) {
        let wave = |i: usize| (std::f64::consts::TAU * hz * (from + i) as f64 / RATE).sin_cos();
        let (mut s, mut c, mut ss, mut cc, mut sc) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for (i, v) in x.iter().enumerate() {
            let (sn, cs) = wave(i);
            (s, c, ss, cc, sc) = (s + *v as f64 * sn, c + *v as f64 * cs, ss + sn * sn, cc + cs * cs, sc + sn * cs);
        }
        let det = ss * cc - sc * sc;
        let (a, b) = ((s * cc - c * sc) / det, (c * ss - s * sc) / det);
        let left = x.iter().enumerate().map(|(i, v)| { let (sn, cs) = wave(i); (*v as f64 - a * sn - b * cs).powi(2) }).sum::<f64>() / x.len() as f64;
        let amplitude = (a * a + b * b).sqrt();
        (amplitude, 10.0 * (left / (amplitude * amplitude / 2.0)).max(1e-30).log10())
    }

    #[test]
    fn the_compressor_follows_its_curve_on_steady_tones() {
        // Threshold −20 dB, 4:1, a 1 kHz tone from −60 to 0 dB: what comes out is what the curve
        // (Giannoulis et al.'s, knee and all) says, within 0.1 dB. It was so before as well.
        for knee in [0.0, 12.0] {
            let params = values("Compressor", &[(c::THRESHOLD, -20.0), (c::RATIO, 4.0), (c::KNEE, knee), (c::ATTACK, 1.0), (c::RELEASE, 50.0)]);
            for db in (-60..=0).step_by(3).map(|d| d as f64) {
                let out = run(&mut Compressor::new(RATE), &params, &tone(1000.0, db_to_gain(db), 0.5));
                let (amplitude, _) = fit(&out[12000..], 1000.0, 12000);
                let want = compressor_curve(db as f32, -20.0, 4.0, 0.0, knee) as f64;
                assert!((20.0 * amplitude.log10() - want).abs() < 0.1, "knee {knee}: {db} dB in, {:.2} out against {want:.2}", 20.0 * amplitude.log10());
            }
        }
    }

    /// How long a step of the level from `from` to `to` dB (a steady level, so the hold doesn't
    /// count) takes to be turned down by 1 − 1/e of what it will be, and, stepped back, to come back
    /// up by as much, in ms; the release counted from when the hold lets go.
    fn step_times(from: f64, to: f64, attack: f32, release: f32) -> (f64, f64) {
        let params = values("Compressor", &[(c::THRESHOLD, -20.0), (c::RATIO, 4.0), (c::ATTACK, attack), (c::RELEASE, release)]);
        let n = 48000;
        let input: Vec<f32> = (0..3 * n).map(|i| db_to_gain(if (n..2 * n).contains(&i) { to } else { from }) as f32).collect();
        let out = run(&mut Compressor::new(RATE), &params, &input);
        let reduction: Vec<f64> = out.iter().zip(&input).map(|(o, i)| 20.0 * (*o as f64 / *i as f64).log10()).collect();
        let full = reduction[2 * n - 1];
        let e = (-1.0f64).exp();
        let down = reduction[n..].iter().position(|g| *g < full * (1.0 - e)).unwrap() as f64;
        let up = reduction[2 * n..].iter().position(|g| *g > full * e).unwrap() as f64 - HOLD * RATE;
        (down / RATE * 1000.0, up / RATE * 1000.0)
    }

    #[test]
    fn attack_and_release_take_as_long_however_far_it_turns_down() {
        // Time constants as Giannoulis et al. define them: to 1 − 1/e of the step in the attack or
        // release time. Before, followed in level ahead of the curve, a 10 ms attack took 5.5 ms on a
        // 40 dB step and 9.6 ms on a 6 dB one, a 100 ms release 149 ms and 95 ms.
        for (attack, release) in [(10.0, 100.0), (1.0, 300.0), (30.0, 300.0)] {
            for (from, to) in [(-40.0, 0.0), (-25.0, -10.0), (-21.0, -15.0)] {
                let (down, up) = step_times(from, to, attack, release);
                assert!((down / attack as f64 - 1.0).abs() < 0.03, "{from}→{to} dB: attack {attack} ms took {down:.2}");
                assert!((up / release as f64 - 1.0).abs() < 0.03, "{from}→{to} dB: release {release} ms took {up:.2}");
            }
        }
    }

    #[test]
    fn auto_release_lets_go_quickly_after_a_hit_and_slowly_after_long_compression() {
        let back = |auto: f32, seconds: f64| {
            let params = values("Compressor", &[(c::THRESHOLD, -20.0), (c::RATIO, 4.0), (c::ATTACK, 1.0), (c::RELEASE, 100.0), (c::AUTO_RELEASE, auto)]);
            let (n, m) = (24000, (seconds * RATE) as usize);
            let input: Vec<f32> = (0..n + m + 4 * n).map(|i| if (n..n + m).contains(&i) { 1.0 } else { 0.01 }).collect();
            let out = run(&mut Compressor::new(RATE), &params, &input);
            let reduction: Vec<f64> = out.iter().zip(&input).map(|(o, i)| 20.0 * (*o as f64 / *i as f64).log10()).collect();
            let full = reduction[n + m - 1];
            reduction[n + m..].iter().position(|g| *g > full * (-1.0f64).exp()).unwrap() as f64 / RATE * 1000.0
        };
        // Measured: 125 ms after a 50 ms hit, 1114 ms after two seconds of it; without, 125 ms both.
        assert!((back(1.0, 0.05) - back(0.0, 0.05)).abs() < 5.0, "after a hit, as without: {:.0} ms", back(1.0, 0.05));
        assert!(back(1.0, 2.0) > 8.0 * back(0.0, 2.0), "after long compression, slower: {:.0} ms against {:.0}", back(1.0, 2.0), back(0.0, 2.0));
    }

    #[test]
    fn a_low_tone_comes_out_a_sine_from_peaks_and_from_rms() {
        // 40 Hz at −6 dB, 8:1 from −24 dB, attack 0.1 ms, release 10 ms. Followed by peaks, held, it
        // was already clean (−150 dB); the RMS rode its own ripple at twice the tone: −33 dB.
        for detect in [0.0, c::RMS as f32] {
            for hz in [40.0, 100.0, 1000.0] {
                let params = values("Compressor", &[(c::THRESHOLD, -24.0), (c::RATIO, 8.0), (c::ATTACK, 0.1), (c::RELEASE, 10.0), (c::DETECT, detect)]);
                let out = run(&mut Compressor::new(RATE), &params, &tone(hz, 0.5, 1.0));
                let (amplitude, left) = fit(&out[24000..], hz, 24000);
                assert!(amplitude < 0.25, "detect {detect}, {hz} Hz: turned down to {amplitude}");
                assert!(left < -100.0, "detect {detect}, {hz} Hz: {left:.1} dB besides the tone");
            }
        }
    }

    #[test]
    fn linked_sides_are_turned_down_together_and_unlinked_each_by_its_own() {
        let quiet = |link: f32| {
            let params = values("Compressor", &[(c::THRESHOLD, -20.0), (c::RATIO, 10.0), (c::LINK, link)]);
            let (_, r) = run_stereo(&mut Compressor::new(RATE), &params, &tone(1000.0, 0.9, 0.5), &tone(1000.0, 0.05, 0.5));
            20.0 * (fit(&r[12000..], 1000.0, 12000).0 / 0.05).log10()
        };
        assert!(quiet(0.0).abs() < 0.01, "unlinked, the quiet side passes: {:.2} dB", quiet(0.0));
        assert!(quiet(100.0) < -15.0, "linked, it is held down with the loud one: {:.2} dB", quiet(100.0));
        assert!(quiet(50.0) < quiet(0.0) - 3.0 && quiet(50.0) > quiet(100.0) + 3.0, "half linked, between: {:.2} dB", quiet(50.0));
    }

    #[test]
    fn the_latency_a_compressor_reports_is_how_late_it_is() {
        for name in ["Compressor", "Multiband"] {
            for choice in 0..crate::model::lookahead::CHOICES.len() {
                let mut device = Device::create(name, Uid(1)).unwrap();
                let index = device.latency_param().unwrap();
                device.params[index].value = device.params[index].normalize(choice as f32);
                let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
                let mut fx = match create(name, RATE as f32) {
                    Some(Processor::Effect(e)) => e,
                    _ => unreachable!(),
                };
                let input: Vec<f32> = (0..2048).map(|i| if i == 100 { 0.01 } else { 0.0 }).collect();
                let out = run(&mut *fx, &params, &input);
                // The Multiband's crossovers smear the click; its peak is where it was put, late.
                let at = out.iter().enumerate().fold((0, 0f32), |m, (i, v)| if v.abs() > m.1 { (i, v.abs()) } else { m }).0;
                let late = if name == "Compressor" { at } else { out.iter().position(|v| v.abs() > 1e-6).unwrap() } - 100;
                assert_eq!(late as u32, device.builtin_latency(RATE as f32), "{name} lookahead {}", crate::model::lookahead::CHOICES[choice]);
            }
        }
    }

    #[test]
    fn silence_and_the_furthest_settings_leave_nothing_odd() {
        // A loud burst, then a minute of silence, at the settings' ends: the output stays finite and
        // nothing is left dying away below the smallest normal number.
        let extremes = [
            values("Compressor", &[(c::THRESHOLD, -60.0), (c::RATIO, 20.0), (c::ATTACK, 0.1), (c::RELEASE, 10.0), (c::KNEE, 24.0), (c::MAKEUP, 24.0), (c::AUTO_RELEASE, 1.0), (c::DETECT, 1.0), (c::KEY_CUT, 1000.0)]),
            values("Compressor", &[(c::THRESHOLD, 0.0), (c::RATIO, 1.0), (c::ATTACK, 100.0), (c::RELEASE, 1000.0), (c::LINK, 0.0)]),
        ];
        for params in &extremes {
            let mut fx = Compressor::new(RATE);
            let mut input = tone(50.0, 1.0, 0.2);
            input.resize((60.0 * RATE) as usize, 0.0);
            let out = run(&mut fx, params, &input);
            assert!(out.iter().all(|v| v.is_finite() && (*v == 0.0 || v.abs() >= f32::MIN_POSITIVE)), "every sample finite and normal");
            assert!(fx.smooth.iter().all(|s| s.out == 0.0 && s.release == 0.0 && s.slow == 0.0) && fx.rms.iter().all(|r| *r == 0.0), "settled to nothing");
        }
        let mut edits: Vec<(usize, f32)> = vec![(mb::LOW_CROSS, 40.0), (mb::HIGH_CROSS, 12000.0), (mb::KNEE, 24.0)];
        for b in 0..3 {
            edits.extend([(mb::band(b, mb::THRESHOLD), -60.0), (mb::band(b, mb::RATIO), 20.0), (mb::band(b, mb::ATTACK), 0.1), (mb::band(b, mb::RELEASE), 10.0), (mb::band(b, mb::GAIN), 18.0)]);
        }
        let mut fx = Multiband::new(RATE);
        let mut input = tone(50.0, 1.0, 0.2);
        input.resize((20.0 * RATE) as usize, 0.0);
        let out = run(&mut fx, &values("Multiband", &edits), &input);
        assert!(out.iter().all(|v| v.is_finite()), "the multiband's output is finite");
        assert!(fx.smooth.iter().all(|s| s.out == 0.0), "and its bands settled to nothing");
    }

    #[test]
    fn the_multiband_adds_its_bands_back_flat_and_each_keeps_its_own_times() {
        // At 1:1, 20 Hz to 20 kHz comes out at its level within 0.01 dB (measured: under 1e-5 dB).
        let mut edits = Vec::new();
        for b in 0..3 {
            edits.push((mb::band(b, mb::RATIO), 1.0));
        }
        let flat = values("Multiband", &edits);
        for k in 0..=30 {
            let hz = 20.0 * 1000f64.powf(k as f64 / 30.0);
            let out = run(&mut Multiband::new(RATE), &flat, &tone(hz, 0.1, 0.5));
            let (amplitude, _) = fit(&out[12000..], hz, 12000);
            assert!((20.0 * (amplitude / 0.1).log10()).abs() < 0.01, "{hz:.0} Hz: {:.4} dB", 20.0 * (amplitude / 0.1).log10());
        }
        // Each band its own attack: a loud tone in the low band only, attack 30 ms there; in the mid,
        // set to 1 ms, nothing changes.
        let params = values("Multiband", &[(mb::band(0, mb::THRESHOLD), -40.0), (mb::band(0, mb::RATIO), 20.0), (mb::band(0, mb::ATTACK), 30.0), (mb::band(1, mb::ATTACK), 1.0)]);
        let mut fx = Multiband::new(RATE);
        let mut reductions = Vec::new();
        for block in tone(60.0, 0.9, 0.2).chunks(SLICE) {
            run(&mut fx, &params, block);
            reductions.push(fx.probe().unwrap().bands);
        }
        let full = 20.0 * reductions.last().unwrap()[0].log10();
        let at = |ms: f64| 20.0 * reductions[(ms / 1000.0 * RATE) as usize / SLICE][0].log10();
        assert!(at(15.0) > full * 0.6 && at(90.0) < full * 0.9, "the low band comes down over its 30 ms: {:.1} at 15 ms, {:.1} at 90, {full:.1} in all", at(15.0), at(90.0));
        assert!(reductions.iter().all(|r| r[1] > 0.99), "the mid band, quiet, is left alone");
    }

    #[test]
    fn the_multibands_parameters_are_where_its_names_say() {
        let device = Device::create("Multiband", Uid(1)).unwrap();
        for (b, band) in mb::BANDS.iter().enumerate() {
            for (field, name) in [(mb::THRESHOLD, "Threshold"), (mb::RATIO, "Ratio"), (mb::ATTACK, "Attack"), (mb::RELEASE, "Release"), (mb::GAIN, "Gain")] {
                assert_eq!(device.params[mb::band(b, field)].name, format!("{band} {name}"));
            }
        }
        for (index, name) in [(mb::OUTPUT, "Output"), (mb::LOOKAHEAD, "Lookahead"), (mb::KNEE, "Knee"), (mb::MIX, "Mix")] {
            assert_eq!(device.params[index].name, name);
        }
        let device = Device::create("Compressor", Uid(1)).unwrap();
        assert_eq!((device.params[c::LINK].name.as_str(), device.params[c::AUTO_RELEASE].name.as_str()), ("Link", "Auto Release"));
    }
}
