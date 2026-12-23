use std::f64::consts::{PI, TAU};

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
    /// The device's cycle, for an effect shaped by one, and how many samples late what reaches it
    /// is, so it can keep to the song all the same; given before each block.
    fn follow(&mut self, _cycle: &crate::model::Cycle, _late: u32) {}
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
        "EQ" => Processor::Effect(Box::new(super::eq::Eq::new(sample_rate as f64))),
        "Compressor" => Processor::Effect(Box::new(Compressor::new(sample_rate as f64))),
        "Limiter" => Processor::Effect(Box::new(Limiter::new(sample_rate as f64))),
        "Transient Shaper" => Processor::Effect(Box::new(super::transient::TransientShaper::new(sample_rate as f64))),
        "Scope" => Processor::Effect(Box::new(super::scope::Pass)),
        "Ducker" => Processor::Effect(Box::new(Ducker::default())),
        "Chorus" => Processor::Effect(Box::new(super::chorus::Chorus::new(sample_rate as f64))),
        "Delay" => Processor::Effect(Box::new(Delay::new(sample_rate as f64))),
        "Reverb" => Processor::Effect(Box::new(super::reverb::Reverb::new(sample_rate as f64))),
        "Time" => Processor::Effect(Box::new(super::time::Time::new(sample_rate as f64))),
        "Pitch Correct" => Processor::Effect(Box::new(super::pitch_correct::PitchCorrect::new(sample_rate as f64))),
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

    /// Whether any of `indices` moves in this block.
    pub(super) fn moved(&self, indices: impl IntoIterator<Item = usize>) -> bool {
        indices.into_iter().any(|i| self.to.get(i).is_some_and(|to| i < MOST_PARAMS && *to as f64 != self.from[i]))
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

    /// How much it passes `freq`, and how many samples it holds it back by (its phase delay there).
    pub(super) fn at(&self, freq: f64, sr: f64) -> (f64, f64) {
        let w = TAU * freq / sr;
        let num = rustfft::num_complex::Complex64::new(self.b0 + self.b1 * w.cos() + self.b2 * (2.0 * w).cos(), -(self.b1 * w.sin() + self.b2 * (2.0 * w).sin()));
        let den = rustfft::num_complex::Complex64::new(1.0 + self.a1 * w.cos() + self.a2 * (2.0 * w).cos(), -(self.a1 * w.sin() + self.a2 * (2.0 * w).sin()));
        let h = num / den;
        (h.norm(), -h.arg() / w)
    }

    pub(super) fn run(&mut self, x: f64, ch: usize) -> f64 {
        let y = self.b0 * x + self.z1[ch];
        self.z1[ch] = self.b1 * x - self.a1 * y + self.z2[ch];
        self.z2[ch] = self.b2 * x - self.a2 * y;
        y
    }
}

/// How many samples a filter keeps its coefficients while what sets them glides: a quarter of a block.
pub(super) const STRETCH: usize = 16;
/// How long the compressor's RMS looks back, in seconds; how long the delay's echoes take to come
/// back up after the dry stops.
const RMS_WINDOW: f64 = 0.01;
const DUCK_RELEASE: f64 = 0.15;

/// Peak level of a block, for probes.
pub(super) fn peak(buf: &Block, len: usize) -> f32 {
    buf.l[..len].iter().chain(&buf.r[..len]).fold(0f32, |m, v| m.max(v.abs()))
}

/// The least time the Ducker takes to go down, in seconds: any faster, turning a low tone down is a click.
const DUCK_LEAST: f64 = 0.001;
/// How long the Ducker takes to come to rest at the end of a return that would stop dead, in seconds.
const DUCK_LAND: f64 = 0.005;

/// How long the Ducker takes all the way down with its Attack at `attack`, in seconds: a quarter longer,
/// as it eases in and out, so it is nine tenths of the way there after the Attack.
pub fn duck_down(attack: f64) -> f64 {
    (attack * 1.25).max(DUCK_LEAST)
}

/// How far down the Ducker is `t` seconds after a hit, as a share of its Amount, from `from`, where the
/// hit found it. Down it eases in and out over `down` (see `duck_down`); up it goes over `length` as a
/// power of what is left, `power` (see `duck_power`), and where that would end in a corner (a power
/// under 2) the last of it bends to a stop.
fn duck_depth(t: f64, down: f64, length: f64, power: f64, from: f64) -> f64 {
    if t < down {
        return from + (1.0 - from) * (0.5 - 0.5 * (PI * t / down).cos());
    }
    let length = length.max(1e-6);
    let (left, last) = ((1.0 - (t - down) / length).max(0.0), (DUCK_LAND / length).min(0.5));
    if left >= last || power >= 2.0 {
        return left.powf(power);
    }
    // The cubic that leaves where the power is, as steep as it is there, and gets to 0 level.
    let u = left / last;
    last.powf(power) * u * u * (3.0 - power + (power - 2.0) * u)
}

/// The power the Ducker comes back up by with its Curve at `curve` (-1 to 1): under 1 it stays down
/// and comes back late, over 1 it comes back at once and settles slowly.
fn duck_power(curve: f64) -> f64 {
    2f64.powf(curve.clamp(-1.0, 1.0) * 3.0)
}

/// What the Ducker turns down to `t` seconds after a hit out of rest, as its editor draws it.
pub fn duck_gain(t: f64, down: f64, length: f64, curve: f64, amount: f64) -> f64 {
    1.0 - amount.clamp(0.0, 1.0) * duck_depth(t, down, length, duck_power(curve), 0.0)
}

/// How long the Ducker holds a peak of its key, and how fast it lets go of it after (a time constant),
/// in seconds: long enough that the cycles of a low tone are one level and not a hit each.
const HIT_HOLD: f64 = 0.03;
const HIT_FALL: f64 = 0.02;
/// How far a hit has to stand out (4 dB), and how fast what it has to stand out from follows the level
/// (a time constant, in seconds).
const HIT_OVER: f64 = 1.6;
const HIT_FLOOR: f64 = 0.03;
/// How long a hit has to come up, in seconds: what gets louder within it is that hit still.
const HIT_RISE: f64 = 0.03;
/// Above what a hit is listened for once more, in Hz: a kick that lands in the tail of the one before
/// is no louder than it, but its start is brighter.
const HIT_HIGHS: f64 = 600.0;

/// The Ducker's paces for a sample.
struct HitPace {
    dt: f64,
    fall: f64,
    floor: f64,
    highs: f64,
}

impl HitPace {
    fn new(sample_rate: f64) -> Self {
        let dt = 1.0 / sample_rate;
        Self { dt, fall: (-dt / HIT_FALL).exp(), floor: 1.0 - (-dt / HIT_FLOOR).exp(), highs: 1.0 - (-TAU * HIT_HIGHS * dt).exp() }
    }
}

/// A level a hit is listened for in.
#[derive(Default)]
struct Ear {
    level: f64,
    /// How long since its last peak, in seconds.
    held: f64,
    /// What the next hit has to stand out from.
    floor: f64,
}

impl Ear {
    /// Takes the next `peak` and says whether it stands out.
    fn hear(&mut self, peak: f64, threshold: f64, pace: &HitPace) -> bool {
        self.held += pace.dt;
        if peak >= self.level {
            (self.level, self.held) = (peak, 0.0);
        } else if self.held > HIT_HOLD {
            self.level = peak.max(self.level * pace.fall);
        }
        self.level >= threshold && self.level > self.floor * HIT_OVER
    }

    fn settle(&mut self, rising: bool, pace: &HitPace) {
        self.floor = if rising { self.level } else { self.floor + (self.level - self.floor) * pace.floor };
    }
}

/// Finds the hits in a key: where it, or what is high in it, is over a threshold and jumps out of
/// what it was.
struct Hits {
    whole: Ear,
    highs: Ear,
    lows: [f64; 2],
    /// How long since the last hit, in seconds.
    since: f64,
}

impl Default for Hits {
    fn default() -> Self {
        Self { whole: Ear::default(), highs: Ear::default(), lows: [0.0; 2], since: f64::INFINITY }
    }
}

impl Hits {
    /// Takes the next frame of the key and says whether a hit starts there.
    fn next(&mut self, [l, r]: [f64; 2], threshold: f64, pace: &HitPace) -> bool {
        self.lows[0] += (l - self.lows[0]) * pace.highs;
        self.lows[1] += (r - self.lows[1]) * pace.highs;
        let whole = self.whole.hear(l.abs().max(r.abs()), threshold, pace);
        let highs = self.highs.hear((l - self.lows[0]).abs().max((r - self.lows[1]).abs()), threshold, pace);
        self.since += pace.dt;
        let hit = (whole || highs) && self.since > HIT_RISE;
        if hit {
            self.since = 0.0;
        }
        let rising = self.since < HIT_RISE;
        self.whole.settle(rising, pace);
        self.highs.settle(rising, pace);
        hit
    }
}

/// Turns what is below a frequency up or down and leaves what is above as it is: a state variable
/// filter (Simper's, from the trapezoidal rule) whose parts are added back up with the low one at the
/// gain and the band one at its root. That is a second-order Butterworth numerator over a
/// second-order Butterworth denominator, so it goes evenly from the one level to the other, is a 12 dB
/// an octave low cut at a gain of 0, and at 1 is the input itself, its phase too, where a crossover's
/// halves would add up to one turned.
#[derive(Default)]
struct LowShelf {
    freq: f64,
    a: [f64; 3],
    z: [[f64; 2]; 2],
}

impl LowShelf {
    /// 1/Q, Butterworth's.
    const K: f64 = std::f64::consts::SQRT_2;

    fn set(&mut self, freq: f64, sr: f64) {
        if freq == self.freq {
            return;
        }
        self.freq = freq;
        let g = (PI * freq.clamp(10.0, sr * 0.45) / sr).tan();
        let a1 = 1.0 / (1.0 + g * (g + Self::K));
        self.a = [a1, g * a1, g * g * a1];
    }

    fn run(&mut self, x: f64, ch: usize, gain: f64) -> f64 {
        let ([a1, a2, a3], [z1, z2]) = (self.a, &mut self.z[ch]);
        let v = x - *z2;
        let band = a1 * *z1 + a2 * v;
        let low = *z2 + a2 * *z1 + a3 * v;
        *z1 = 2.0 * band - *z1;
        *z2 = 2.0 * low - *z2;
        x - (1.0 - gain.sqrt()) * Self::K * band - (1.0 - gain) * low
    }
}

/// Turns down what passes through it at each hit of its key, all of it or what is below a frequency,
/// and lets it back up.
pub struct Ducker {
    hits: Hits,
    /// How long ago the last hit was, in seconds, until it is back up; how far down it is (0 to 1), and
    /// how far that hit found it.
    t: Option<f64>,
    depth: f64,
    from: f64,
    /// What of the key it listens to.
    key_low: Biquad,
    key_high: Biquad,
    shelf: LowShelf,
    glides: Glides,
    last: Option<super::Probe>,
}

impl Default for Ducker {
    fn default() -> Self {
        Self { hits: Hits::default(), t: None, depth: 0.0, from: 0.0, key_low: Biquad::default(), key_high: Biquad::default(), shelf: LowShelf::default(), glides: Glides::new(), last: None }
    }
}

impl Effect for Ducker {
    fn process(&mut self, _ctx: &Context, _params: &[f32], _buf: &mut Block) {}

    fn process_keyed(&mut self, ctx: &Context, params: &[f32], buf: &mut Block, key: Option<&Block>) {
        use crate::model::duck as d;
        let Some(key) = key else {
            self.last = None;
            return;
        };
        let sr = ctx.sample_rate as f64;
        let mut probe = super::Probe { gain: 1.0, ..Default::default() };
        let threshold = db_to_gain(param(params, d::THRESHOLD, -30.0));
        let (low, high) = (param(params, d::KEY_LOW, 20.0), param(params, d::KEY_HIGH, 20000.0));
        let (cut_low, cut_high) = (low > 21.0, high < 19999.0);
        if cut_low {
            self.key_low.highpass(low, sr);
        }
        if cut_high {
            self.key_high.lowpass(high, sr);
        }
        let glide = self.glides.begin(params, ctx.len);
        let shape = |i: usize| {
            let share = |index: usize, fallback: f64| glide.at(index, i, fallback) / 100.0;
            (share(d::AMOUNT, 80.0).clamp(0.0, 1.0), duck_down(glide.at(d::ATTACK, i, 2.0) / 1000.0), glide.at(d::LENGTH, i, 220.0) / 1000.0, duck_power(share(d::CURVE, 40.0)))
        };
        let bends = glide.moved([d::AMOUNT, d::LENGTH, d::CURVE, d::ATTACK]);
        let (mut amount, mut down, mut length, mut power) = shape(ctx.len.saturating_sub(1));
        let sweeps = glide.moved([d::BELOW]);
        let whole = !sweeps && param(params, d::BELOW, 20000.0) > 19999.0;
        let pace = HitPace::new(sr);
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
            if self.hits.next(heard, threshold, &pace) {
                // From where it is: a hit before it is back up doesn't let it up first.
                (self.t, self.from) = (Some(0.0), self.depth);
            }
            if bends {
                (amount, down, length, power) = shape(i);
            }
            if let Some(t) = &mut self.t {
                *t += pace.dt;
                self.depth = duck_depth(*t, down, length, power, self.from);
                if *t > down + length {
                    (self.t, self.depth) = (None, 0.0);
                }
            }
            let gain = 1.0 - amount * self.depth;
            probe.key = probe.key.max(heard[0].abs().max(heard[1].abs()) as f32);
            probe.input = probe.input.max(buf.l[i].abs().max(buf.r[i].abs()));
            if whole {
                buf.l[i] = (buf.l[i] as f64 * gain) as f32;
                buf.r[i] = (buf.r[i] as f64 * gain) as f32;
            } else {
                if i == 0 || sweeps && i.is_multiple_of(STRETCH) {
                    self.shelf.set(glide.at(d::BELOW, i, 20000.0), sr);
                }
                buf.l[i] = self.shelf.run(buf.l[i] as f64, 0, gain) as f32;
                buf.r[i] = self.shelf.run(buf.r[i] as f64, 1, gain) as f32;
            }
            probe.output = probe.output.max(buf.l[i].abs().max(buf.r[i].abs()));
            probe.gain = probe.gain.min(gain as f32);
        }
        self.last = Some(probe);
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }
}

/// Turns down what goes over its threshold, feeding forward: its level (the highest of the last
/// `HOLD`, so a fast release lets go after a low tone's cycle rather than within it, which would bend
/// its waveform) goes through the curve, and what the curve asks for, in dB, is smoothed (see `Smooth`),
/// coming down only as fast as the peaks asking for it last (see `LASTING`).
pub struct Compressor {
    /// Each side's power, held, and its mean square in RMS; its mean square just now, against which
    /// a peak held is known to have been a short one; how far each is turned down.
    holds: [PeakHold; 2],
    rms: [f64; 2],
    now: [f64; 2],
    smooth: [Smooth; 2],
    key_cut: Biquad,
    glides: Glides,
    last: Option<super::Probe>,
    ahead: Lookahead<[f64; 2]>,
    /// With Makeup Mode on Auto, the makeup that brings it back to the loudness of its input.
    makeup: super::makeup::AutoMakeup,
}

impl Compressor {
    fn new(sample_rate: f64) -> Self {
        Self {
            holds: std::array::from_fn(|_| PeakHold::new(sample_rate)),
            rms: [0.0; 2],
            now: [0.0; 2],
            smooth: Default::default(),
            key_cut: Biquad::default(),
            glides: Glides::new(),
            last: None,
            ahead: Lookahead::new(sample_rate),
            makeup: super::makeup::AutoMakeup::new(sample_rate),
        }
    }
}

/// With Auto Release, how much slower the release is after long compression than after a hit, and
/// how long (its time constant, in seconds) compressing takes to slow it.
const AUTO_SLOWER: f64 = 10.0;
const AUTO_CHARGE: f64 = 0.5;

/// How many times as long as it lasts a peak counts for the Compressor's attack. A peak is held for
/// `HOLD`, and the attack would go on coming down for it all the while: a click of one sample turned
/// the sound down as far as 10 ms of noise did. So the attack goes at its pace while the mean square
/// of the last `NOW` (a quarter of the attack, at most so many seconds) is within so many times of
/// the power held, as it is for a tone (half of it) and for noise (a tenth or so), and slower by as
/// much as it is under. It changes when the reduction is reached, not how far it goes.
const LASTING: f64 = 8.0;
const NOW: f64 = 0.002;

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
/// Release a slow stage fills with what it is turned down by while it keeps compressing (as the SSL's
/// second capacitor does) and lets go ten times slower than the release: after a hit the gain comes
/// back at the release's pace, after long compression slower.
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
        self.attack(1.0, times)
    }

    /// As `next`, coming down slower for a peak too short to count in full (`lasting`, 0 to 1), and
    /// letting go from where it has come to once nothing asks for more: what a short peak asked for
    /// and didn't get is over with it, and doesn't go on turning down what comes after.
    fn next_lasting(&mut self, asked: f64, lasting: f64, times: &Times) -> f64 {
        let reached = self.release.min(self.out);
        self.release = asked.max(times.release * reached + (1.0 - times.release) * asked);
        self.attack(lasting, times)
    }

    /// The attack stage (with the slow one's release) after the release stage: on its way down it goes
    /// `pace` (0 to 1) as fast as the attack.
    fn attack(&mut self, pace: f64, times: &Times) -> f64 {
        let held = match times.auto {
            Some((charge, slow)) => {
                let (coef, to) = if self.release > self.slow { (charge, self.release.min(self.out).max(self.slow)) } else { (slow, self.release) };
                self.slow = coef * self.slow + (1.0 - coef) * to;
                self.release.max(self.slow)
            }
            None => self.release,
        };
        let step = (1.0 - times.attack) * (held - self.out);
        self.out += if step > 0.0 { step * pace } else { step };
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
        let attack = param(params, c::ATTACK, 10.0);
        let times = Times::new(attack, param(params, c::RELEASE, 100.0), auto, sr);
        let now_c = 1.0 - (-1.0 / ((attack / 4000.0).min(NOW) * sr)).exp();
        let rms = param(params, c::DETECT, 0.0).round() as usize == c::RMS;
        let rms_c = 1.0 - (-1.0 / (RMS_WINDOW * sr)).exp();
        let cut = param(params, c::KEY_CUT, 20.0);
        if cut > 21.0 {
            self.key_cut.highpass(cut, sr);
        }
        let glide = self.glides.begin(params, ctx.len);
        self.ahead.set(param(params, c::LOOKAHEAD, 0.0), sr);
        let window = (HOLD * sr).round() as u64;
        // Auto measures what comes in (held back as what goes out is) and what goes out before the
        // makeup, afresh once settings that change what it lets out have been changed.
        let auto_makeup = param(params, c::MAKEUP_MODE, 0.0).round() as usize == crate::model::makeup::AUTO;
        if auto_makeup {
            let moved = glide.moved([c::THRESHOLD, c::RATIO, c::ATTACK, c::RELEASE, c::LOOKAHEAD, c::KNEE, c::DETECT, c::KEY_CUT, c::LINK, c::AUTO_RELEASE]);
            self.makeup.settings(moved, ctx.len);
        }
        // The power last heard on each side and what the curve asked for it, which bends while its
        // settings move.
        let mut heard = [(f64::NAN, 0.0); 2];
        let bending = glide.moved([c::THRESHOLD, c::RATIO, c::KNEE]);
        for i in 0..ctx.len {
            let mut keys = match key {
                Some(k) => [k.l[i] as f64, k.r[i] as f64],
                None => [buf.l[i] as f64, buf.r[i] as f64],
            };
            if cut > 21.0 {
                keys = [self.key_cut.run(keys[0], 0), self.key_cut.run(keys[1], 1)];
            }
            let link = (glide.at(c::LINK, i, 100.0) / 100.0).clamp(0.0, 1.0);
            let (threshold, ratio, makeup, knee) = (glide.at(c::THRESHOLD, i, -12.0), glide.at(c::RATIO, i, 4.0).max(1.0), glide.at(c::MAKEUP, i, 0.0), glide.at(c::KNEE, i, 0.0));
            // How far each side's level asks to be turned down, and how far it lasts: its peaks', or
            // its RMS's (whose mean square rises and falls with a low tone's cycles, so it is held as
            // the peaks are).
            let sides: [(f64, f64); 2] = std::array::from_fn(|side| {
                let power = keys[side] * keys[side];
                let follow = |mean: &mut f64, c: f64| {
                    *mean += (power - *mean) * c;
                    if *mean < 1e-20 {
                        *mean = 0.0;
                    }
                    *mean
                };
                let now = follow(&mut self.now[side], now_c);
                let held = self.holds[side].next(if rms { follow(&mut self.rms[side], rms_c) } else { power }, window);
                // A level held stays for many samples, and what it asks for with it.
                if held != heard[side].0 || bending {
                    heard[side] = (held, -reduction_db(10.0 * held.max(1e-12).log10() - threshold, ratio, knee));
                }
                (heard[side].1, (LASTING * now / held.max(1e-12)).min(1.0))
            });
            let louder = if sides[1].0 > sides[0].0 { sides[1] } else { sides[0] };
            let mix = (glide.at(c::MIX, i, 100.0) / 100.0).clamp(0.0, 1.0);
            let frame = self.ahead.pass([buf.l[i] as f64, buf.r[i] as f64]);
            let mut wet = [0f64; 2];
            for side in 0..2 {
                // Each side by its own level, and by the louder's as far as linked: half linked, half
                // the way there in dB.
                let (asked, lasting) = (sides[side].0 + (louder.0 - sides[side].0) * link, sides[side].1 + (louder.1 - sides[side].1) * link);
                let reduction = db_to_gain(-self.smooth[side].next_lasting(asked, lasting, &times));
                least = least.min(reduction);
                wet[side] = frame[side] * reduction;
            }
            let auto = if auto_makeup { self.makeup.next(frame, wet) } else { 1.0 };
            let gain = auto * db_to_gain(makeup) * mix;
            buf.l[i] = (frame[0] * (1.0 - mix) + wet[0] * gain) as f32;
            buf.r[i] = (frame[1] * (1.0 - mix) + wet[1] * gain) as f32;
        }
        let makeup = auto_makeup.then(|| self.makeup.db() as f32);
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: least as f32, makeup, ..Default::default() });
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

/// The mean of the last few values given it.
struct Mean {
    last: Vec<f64>,
    at: usize,
    sum: f64,
}

impl Mean {
    /// Room for `most` values.
    fn new(most: usize) -> Self {
        Self { last: Vec::with_capacity(most), at: 0, sum: 0.0 }
    }

    /// Starts over on the last `count` values, all of them `value`.
    fn start(&mut self, count: usize, value: f64) {
        self.last.clear();
        self.last.resize(count, value);
        self.sum = count as f64 * value;
        self.at = 0;
    }

    fn next(&mut self, value: f64) -> f64 {
        self.sum += value - self.last[self.at];
        self.last[self.at] = value;
        self.at = (self.at + 1) % self.last.len();
        self.sum / self.last.len() as f64
    }
}

/// The gain one side of the Limiter is turned down to, from how far over the ceiling each sample goes.
///
/// It is down as far as the highest peak within the lookahead asks, and lets go after it. Between the
/// peaks of a low tone it would let go and be pulled down again each time, which bends the tone (at
/// a 100 ms release a 40 Hz one had the rest 36 dB under it, at 20 ms 25). So it waits for the next
/// one, for longer than it has lately been between two peaks asking for about the same, at most
/// `HOLD`. A low tone's gain stands still, a dying one's comes up smoothly, and after a lone hit, or a
/// snare, whose peaks lie close together, it lets go at once.
///
/// It lets go in two stages, the lower of them heard: the first in half the release, the second,
/// which fills while it is turned down, in five times it. A lone hit leaves a short dip; what keeps
/// being turned down stays nearer to one gain rather than coming up and going down at every beat.
struct Held {
    near: PeakHold,
    lately: PeakHold,
    /// How many samples ago a peak last asked for about as much as it is turned down by, and over
    /// how many it looks back for one before letting go.
    since: u64,
    reach: u64,
    first: f64,
    second: f64,
    /// The gain over the lookahead, averaged so it slides down to a peak rather than jumping.
    slide: Mean,
}

/// How the Limiter lets go: the coefficients of its first stage, and of its second as it fills and
/// as it lets go; and `HOLD` in samples.
struct LettingGo {
    first: f64,
    fill: f64,
    second: f64,
    hold: u64,
}

impl LettingGo {
    fn new(release_ms: f64, sample_rate: f64) -> Self {
        let release = release_ms / 1000.0;
        let coef = |seconds: f64| (-1.0 / (seconds * sample_rate).max(1.0)).exp();
        // The second stage at most a second and a half, so a slow release doesn't take ten.
        Self { first: coef(release / 2.0), fill: coef(0.2), second: coef((release * 5.0).min(release.max(1.5))), hold: (HOLD * sample_rate) as u64 }
    }
}

impl Held {
    fn new(sample_rate: f64) -> Self {
        let most = (crate::model::lookahead::MOST as f64 * sample_rate).ceil() as usize + 1;
        Self { near: PeakHold::new(sample_rate), lately: PeakHold::new(sample_rate), since: 0, reach: 0, first: 1.0, second: 1.0, slide: Mean::new(most) }
    }

    /// Starts over for a lookahead of `lookahead` samples, its gain at rest.
    fn start(&mut self, lookahead: usize) {
        self.near.recent.clear();
        self.lately.recent.clear();
        (self.since, self.reach, self.first, self.second) = (0, 0, 1.0, 1.0);
        self.slide.start(lookahead + 1, 1.0);
    }

    /// Takes `over`, how many times the ceiling the sound reaches round this sample, and gives the
    /// gain for the one a lookahead ago; `window` samples are the lookahead and those its ends touch.
    fn next(&mut self, over: f64, window: u64, go: &LettingGo) -> f64 {
        let near = self.near.next(over, window);
        // A peak within 2 dB of what it is turned down by is one of the same tone's.
        if near * self.first.min(self.second) >= 0.8 {
            if (1..=go.hold).contains(&self.since) {
                // From one peak to the next, and as much more as the next takes to rise.
                self.reach = ((self.since + window) * 17 / 10).max(self.reach * 9 / 10);
            }
            self.since = 0;
        } else {
            self.since += 1;
        }
        if self.since > go.hold {
            self.reach = 0;
        }
        let lately = self.lately.next(over, self.reach.min(go.hold).max(window));
        // What came lately only keeps the gain from letting go; what is near turns it down.
        let to = (1.0 / near.max(1.0)).min((1.0 / lately.max(1.0)).max(self.first));
        self.first = if to < self.first { to } else { to + go.first * (self.first - to) };
        self.second = if self.first < self.second { self.first + go.fill * (self.second - self.first) } else { 1.0 + go.second * (self.second - 1.0) };
        self.slide.next(self.first.min(self.second)).min(1.0)
    }
}

/// The highest `b` reaches going from `a` to `c`, evenly spaced around it: the top of the parabola
/// through them when it is higher (or lower) than both, else as it is.
fn summit(a: f64, b: f64, c: f64) -> f64 {
    let bend = (2.0 * b - a - c).abs();
    if b.abs() < a.abs().max(c.abs()) || bend < 1e-12 { b.abs() } else { b.abs() + (c - a) * (c - a) / (8.0 * bend) }
}

/// Keeps every peak under its ceiling, between samples too. How high the sound reaches from each
/// sample to the next is found on a copy brought up to as many times the output's rate as the
/// Oversampling setting lets it, and between that copy's samples by the parabola through them (a
/// sample peak alone misses what a converter or a codec makes between them); each side's `Held` turns
/// it down, so the gain slides down to meet a peak (rather than jumping) and is there when the peak
/// comes out, the lookahead (and the copy's own `oversample::DELAY`) later.
pub struct Limiter {
    ahead: Lookahead<[f64; 2]>,
    glides: Glides,
    detect: super::oversample::Interpolator,
    /// The copy's last two samples, for the parabola through them and the next.
    before: [[f64; 2]; 2],
    held: [Held; 2],
    last: Option<super::Probe>,
}

impl Limiter {
    fn new(sample_rate: f64) -> Self {
        let mut held = [Held::new(sample_rate), Held::new(sample_rate)];
        held.iter_mut().for_each(|h| h.start(0));
        Self { ahead: Lookahead::with_room(sample_rate, super::oversample::DELAY), glides: Glides::new(), detect: Default::default(), before: [[0.0; 2]; 2], held, last: None }
    }
}

impl Effect for Limiter {
    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        use crate::model::limiter as l;
        let glide = self.glides.begin(params, ctx.len);
        let go = LettingGo::new(param(params, l::RELEASE, 100.0), ctx.sample_rate as f64);
        let lookahead = crate::model::lookahead::samples(param(params, l::LOOKAHEAD, 1.0) as f32, ctx.sample_rate);
        let before = self.ahead.delay;
        self.ahead.hold(lookahead + super::oversample::DELAY);
        if self.ahead.delay != before {
            self.held.iter_mut().for_each(|h| h.start(lookahead));
        }
        let link = (param(params, l::LINK, 100.0) / 100.0).clamp(0.0, 1.0);
        // The lookahead, the sample itself, and the one after a peak that lies between two.
        let window = lookahead as u64 + 2;
        let n = ctx.len;
        let gain: [f64; SLICE] = std::array::from_fn(|i| db_to_gain(glide.at(l::GAIN, i, 0.0)));
        let gained = [&buf.l, &buf.r].map(|side| std::array::from_fn::<f64, SLICE, _>(|i| side[i] as f64 * gain[i]));
        let input = gained[0][..n].iter().chain(&gained[1][..n]).fold(0f64, |m, v| m.max(v.abs())) as f32;
        let f = ctx.oversample.clamp(1, super::oversample::FASTEST);
        self.detect.set(f);
        // Each side's copy, after its last two samples of the block before.
        let mut copy = [[0f64; 2 + SLICE * super::oversample::FASTEST]; 2];
        let [up_l, up_r] = &mut copy;
        self.detect.run([&gained[0][..n], &gained[1][..n]], [&mut up_l[2..2 + n * f], &mut up_r[2..2 + n * f]]);
        for (up, before) in copy.iter_mut().zip(&mut self.before) {
            up[..2].copy_from_slice(before);
            before.copy_from_slice(&up[n * f..n * f + 2]);
        }
        let mut least = 1f64;
        for i in 0..n {
            let frame = [gained[0][i], gained[1][i]];
            // The highest each side reaches from a sample to the next, `oversample::DELAY` samples ago.
            let levels = copy.each_ref().map(|up| {
                let period = &up[i * f..(i + 1) * f + 2];
                let highest = period[2..].iter().fold(0f64, |m, v| m.max(v.abs()));
                if f > 1 { period.windows(3).fold(highest, |m, w| m.max(summit(w[0], w[1], w[2]))) } else { highest }
            });
            let louder = levels[0].max(levels[1]);
            let ceiling = db_to_gain(glide.at(l::CEILING, i, -0.3));
            // Each side held down for its own peaks, and by the louder side as far as linked.
            let g: [f64; 2] = std::array::from_fn(|side| self.held[side].next((levels[side] + (louder - levels[side]) * link) / ceiling, window, &go));
            least = least.min(g[0]).min(g[1]);
            let [left, right] = self.ahead.pass(frame);
            buf.l[i] = (left * g[0]) as f32;
            buf.r[i] = (right * g[1]) as f32;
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

/// A three-band compressor: each band compresses on its own with its own attack and release, by what
/// it hears between its crossovers (`bands::Ears`), and the sound is turned down in each by shelves
/// that leave it as it was where nothing is (`bands::Shelves`). Each band's level is the highest over
/// half a cycle of the lowest it hears, so a fast release lets go after a cycle rather than within
/// it; how far it is turned down is smoothed after the curve, as the Compressor's is.
pub struct Multiband {
    crossovers: super::bands::Crossovers,
    ears: super::bands::Ears,
    shelves: super::bands::Shelves,
    smooth: [Smooth; 3],
    holds: [PeakHold; 3],
    glides: Glides,
    last: Option<super::Probe>,
    ahead: Lookahead<[f64; 2]>,
    /// With Makeup Mode on Auto, one makeup for all three bands, bringing the sound compressed
    /// (`compressed`: before the bands' Gain, Mix and makeup) back to the loudness of the input: per
    /// band it would undo the change in tone the compression makes.
    makeup: super::makeup::AutoMakeup,
    compressed: super::bands::Shelves,
    /// How far the makeup is in, 0 to 1: it fades in and out as the mode is switched.
    faded: f64,
}

/// How long the Multiband's auto makeup takes to fade in or out when switched, in seconds.
const MAKEUP_FADE: f64 = 0.02;

impl Multiband {
    fn new(sample_rate: f64) -> Self {
        Self {
            crossovers: super::bands::Crossovers::new(sample_rate),
            ears: Default::default(),
            shelves: Default::default(),
            smooth: Default::default(),
            holds: std::array::from_fn(|_| PeakHold::new(sample_rate)),
            glides: Glides::new(),
            last: None,
            ahead: Lookahead::new(sample_rate),
            makeup: super::makeup::AutoMakeup::new(sample_rate),
            compressed: Default::default(),
            faded: 0.0,
        }
    }
}

impl Effect for Multiband {
    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        use crate::model::multiband as mb;
        let sr = ctx.sample_rate as f64;
        let glide = self.glides.begin(params, ctx.len);
        let crossovers_at = |i: usize| {
            let low = glide.at(mb::LOW_CROSS, i, 200.0);
            [low, glide.at(mb::HIGH_CROSS, i, 2500.0).max(low * 1.5)]
        };
        let times: [Times; 3] = std::array::from_fn(|b| Times::new(param(params, mb::band(b, mb::ATTACK), mb::ATTACKS[b] as f64), param(params, mb::band(b, mb::RELEASE), mb::RELEASES[b] as f64), false, sr));
        self.ahead.set(param(params, mb::LOOKAHEAD, 0.0), sr);
        // Auto measures the sound as it comes in (held back as what goes out is) and compressed,
        // afresh once settings that change what the bands let out have been changed.
        let auto_makeup = param(params, mb::MAKEUP_MODE, 0.0).round() as usize == crate::model::makeup::AUTO;
        if auto_makeup {
            // Switched on again, what it measured before may be of other settings.
            let switched = self.faded == 0.0 && self.makeup.db() > 0.0;
            let each_band = (0..3).flat_map(|b| [mb::THRESHOLD, mb::RATIO, mb::ATTACK, mb::RELEASE].map(|f| mb::band(b, f)));
            let moved = glide.moved(each_band.chain([mb::LOW_CROSS, mb::HIGH_CROSS, mb::LOOKAHEAD, mb::KNEE]));
            self.makeup.settings(moved || switched, ctx.len);
        }
        // A gain is worked out sample by sample only while it glides.
        let steady = |index: usize| (!glide.moved([index])).then(|| db_to_gain(glide.at(index, 0, 0.0)));
        let gain = |index: usize, steady: Option<f64>, i: usize| steady.unwrap_or_else(|| db_to_gain(glide.at(index, i, 0.0)));
        let (steady_gains, steady_output) = ([0, 1, 2].map(|b| steady(mb::band(b, mb::GAIN))), steady(mb::OUTPUT));
        let fade = 1.0 / (MAKEUP_FADE * sr);
        let input = peak(buf, ctx.len);
        let mut least = [1f64; 3];
        for start in (0..ctx.len).step_by(STRETCH) {
            let end = (start + STRETCH).min(ctx.len);
            // What the bands hear follows the crossovers a stretch at a time, the shelves a sample at a
            // time.
            let crossovers = crossovers_at(end - 1);
            self.crossovers.ask(crossovers);
            self.ears.follow(&self.crossovers);
            // Half a cycle of the lowest each band hears: 20 Hz for the low band, an octave below
            // its crossover for each above, where it still hears a loud bass.
            let windows = [HOLD, 1.0 / crossovers[0], 1.0 / crossovers[1]].map(|s| (s * sr).round() as u64);
            for i in start..end {
                self.crossovers.step();
                let frame = [buf.l[i] as f64, buf.r[i] as f64];
                let heard = self.ears.hear(frame);
                let late = self.ahead.pass(frame);
                let knee = glide.at(mb::KNEE, i, 0.0);
                let mix = (glide.at(mb::MIX, i, 100.0) / 100.0).clamp(0.0, 1.0);
                let mut reductions = [1f64; 3];
                for (b, reduction) in reductions.iter_mut().enumerate() {
                    let level = self.holds[b].next(heard[b], windows[b]);
                    let threshold = glide.at(mb::band(b, mb::THRESHOLD), i, -18.0);
                    let ratio = glide.at(mb::band(b, mb::RATIO), i, 3.0).max(1.0);
                    let asked = -reduction_db(20.0 * level.max(1e-6).log10() - threshold, ratio, knee);
                    *reduction = db_to_gain(-self.smooth[b].next(asked, &times[b]));
                    least[b] = least[b].min(*reduction);
                }
                let made_up = if auto_makeup {
                    self.faded = (self.faded + fade).min(1.0);
                    self.makeup.next(late, self.compressed.turn(late, reductions, &self.crossovers))
                } else if self.faded > 0.0 {
                    self.faded = (self.faded - fade).max(0.0);
                    db_to_gain(self.makeup.db())
                } else {
                    1.0
                };
                let auto = 1.0 + (made_up - 1.0) * self.faded;
                // Each band's compressed sound against its own dry.
                let gains = std::array::from_fn(|b| (1.0 - mix) + reductions[b] * gain(mb::band(b, mb::GAIN), steady_gains[b], i) * auto * mix);
                let [l, r] = self.shelves.turn(late, gains, &self.crossovers);
                let output = gain(mb::OUTPUT, steady_output, i);
                buf.l[i] = (l * output) as f32;
                buf.r[i] = (r * output) as f32;
            }
        }
        let makeup = auto_makeup.then(|| self.makeup.db() as f32);
        self.last = Some(super::Probe { input, output: peak(buf, ctx.len), gain: least.iter().copied().fold(1.0, f64::min) as f32, bands: least.map(|g| g as f32), makeup, ..Default::default() });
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
    fn compressor_curves_match_their_settings() {
        assert_eq!(compressor_curve(-30.0, -12.0, 4.0, 0.0, 0.0), -30.0);
        assert_eq!(compressor_curve(0.0, -12.0, 4.0, 2.0, 0.0), -12.0 + 3.0 + 2.0);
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
            // fitting level (and turn, for the multiband's shelves), what is left over.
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
        // Tones whose peaks stay at one place between two samples, so between the copy's too, each
        // place in turn: heard at the copy's samples alone, they came out up to 0.42 dB over at 4x and
        // 1.23 at 2x; now 0.03 and 0.23.
        for (oversample, most) in [(4, 0.1), (2, 0.3)] {
            let mut highest = f32::MIN;
            for share in [1.0 / 5.0, 1.0 / 3.0, 2.0 / 5.0] {
                for place in 0..8 {
                    let input: Vec<f32> = (0..15360).map(|i| (0.9 * (std::f64::consts::TAU * ((share * i as f64).fract() + place as f64 / 16.0)).sin()) as f32).collect();
                    let out = run_at(oversample, &mut Limiter::new(48000.0), &params, &input);
                    highest = highest.max(20.0 * super::super::measure::true_peak(&out[7680..]).log10() + 0.3);
                }
            }
            assert!(highest < most, "at {oversample}x: {highest:+.2} dB over");
        }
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
mod effect_tests {
    use super::*;
    use crate::model::{compressor as c, delay as d, distortion as di, duck, eq, limiter as li, multiband as mb, reverb as r};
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
    fn a_kick_ducks_once_however_long_it_rings_and_also_in_the_tail_of_the_last() {
        // Four kicks a bar at 150: a click, then a tone sweeping down to 45 Hz that rings for `decay`.
        let kicks = |decay: f32| {
            move |t: f32| {
                let t = t % 0.4;
                let turns = 45.0 * t + 200.0 * 0.03 * (1.0 - (-t / 0.03).exp());
                (std::f32::consts::TAU * turns).sin() * (-t / decay).exp() * 0.7 + (std::f32::consts::TAU * 3000.0 * t).sin() * (-t / 0.002).exp() * 0.3
            }
        };
        // What passes is steady, so what comes out is the gain: how often it goes down in 8 kicks.
        let ducks = |edits: &[(usize, f32)], key: &dyn Fn(f32) -> f32| {
            let (g, _) = through(&mut Ducker::default(), &values("Ducker", edits), 3.2, |_| (1.0, 1.0), Some(key));
            g.windows(2).filter(|w| w[0] > 0.5 && w[1] <= 0.5).count()
        };
        // Following each half cycle of a low tone, and only what was twice as loud as before, it went
        // down 16, 16, 17, 16, 10 and 10 times, and 5 on the held tone.
        let kick_only = [(duck::KEY_LOW, 40.0), (duck::KEY_HIGH, 200.0)];
        let found: Vec<usize> = [0.1, 0.25, 1.5].iter().flat_map(|decay| [ducks(&[], &kicks(*decay)), ducks(&kick_only, &kicks(*decay))]).collect();
        assert_eq!(found, [8; 6], "short, longer and ringing on, each heard whole and only between 40 and 200 Hz");
        assert_eq!(ducks(&[], &|t| (std::f32::consts::TAU * 40.0 * t).sin() * 0.7), 1, "a held low tone starts once");
    }

    #[test]
    fn a_hit_before_the_ducker_is_back_up_takes_it_down_from_where_it_is() {
        let key = |t: f32| if t % 0.1 < 0.005 { (std::f32::consts::TAU * 1000.0 * t).sin() * 0.8 } else { 0.0 };
        let p = values("Ducker", &[(duck::AMOUNT, 100.0), (duck::LENGTH, 500.0), (duck::CURVE, 0.0)]);
        let (g, _) = through(&mut Ducker::default(), &p, 1.0, |_| (1.0, 1.0), Some(&key));
        // It comes back a fifth of the way between hits. Starting each from all the way up, it jumped to
        // 0.89 first, by 0.70 in a millisecond.
        let loudest = g[at(0.1)..].iter().copied().fold(0.0, f32::max);
        let jump = g.windows(48).map(|w| w[47] - w[0]).fold(0.0, f32::max);
        assert!(loudest < 0.22 && jump < 0.01, "up to {loudest:.2}, by {jump:.3} in a millisecond at most");
    }

    #[test]
    fn the_ducker_turns_a_low_tone_down_and_back_up_without_a_click() {
        // What is above 1 kHz of a 50 Hz tone ducked at its crest, at its loudest, in dB under the tone. It
        // was -11, -38 and -51 going down in a straight line, and -22 coming back up to a corner.
        let click = |edits: &[(usize, f32)], from: f32, to: f32| {
            let key = |t: f32| if (0.105..0.11).contains(&t) { 0.8 } else { 0.0 };
            let (l, _) = through(&mut Ducker::default(), &values("Ducker", edits), 0.5, sine(50.0, 1.0), Some(&key));
            let mut high = [Biquad::default(); 2];
            high.iter_mut().for_each(|b| b.highpass(1000.0, RATE as f64));
            let out: Vec<f32> = l.iter().map(|x| high.iter_mut().fold(*x as f64, |v, b| b.run(v, 0)) as f32).collect();
            db(out[at(from)..at(to)].iter().fold(0.0, |m, v| m.max(v.abs())))
        };
        let down = |attack: f32| click(&[(duck::AMOUNT, 100.0), (duck::ATTACK, attack)], 0.1, 0.13);
        // Held down and let go at the end of 220 ms.
        let up = click(&[(duck::AMOUNT, 100.0), (duck::ATTACK, 2.0), (duck::CURVE, -100.0), (duck::LENGTH, 220.0)], 0.31, 0.35);
        assert!(down(0.0) < -25.0 && down(2.0) < -45.0 && down(10.0) < -65.0 && up < -60.0, "down {:.1}, {:.1} and {:.1} dB, up {up:.1} dB", down(0.0), down(2.0), down(10.0));
    }

    #[test]
    fn duck_below_turns_only_the_lows_down() {
        let key = |t: f32| if (0.1..0.105).contains(&t) { 0.8 } else { 0.0 };
        let p = values("Ducker", &[(duck::AMOUNT, 100.0), (duck::CURVE, -100.0), (duck::LENGTH, 500.0), (duck::BELOW, 150.0)]);
        let left = |hz: f32| {
            let input = sine(hz, 0.5);
            let (l, _) = through(&mut Ducker::default(), &p, 0.4, &input, Some(&key));
            assert!((0..at(0.1)).all(|i| (l[i] - input(i as f32 / RATE).0).abs() < 1e-6), "at rest {hz} Hz passes as it is");
            db(rms(&l[at(0.2)..at(0.3)])) - db(0.5 / std::f32::consts::SQRT_2)
        };
        let (low, high) = (left(50.0), left(1000.0));
        assert!(low < -18.0 && (left(150.0) + 3.0).abs() < 0.3 && high > -0.1, "50 Hz {low:.1} dB, 1 kHz {high:.2} dB");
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
            let (l, r) = through(&mut super::super::eq::Eq::new(RATE as f64), &p, 0.3, sine(1000.0, 0.2), None);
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
    use crate::model::{Device, Uid, compressor as c, limiter as li, makeup, multiband as mb};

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

    /// The deepest the Compressor turns a quiet tone down for `hit` on top of it from half a second
    /// on, in dB, its attack and release `attack` and `release` ms.
    fn dip(hit: &[f64], attack: f32, release: f32) -> f64 {
        let params = values("Compressor", &[(c::THRESHOLD, -20.0), (c::RATIO, 4.0), (c::ATTACK, attack), (c::RELEASE, release)]);
        let mut input = tone(220.0, 0.01, 1.5);
        for (x, h) in input[24000..].iter_mut().zip(hit) {
            *x = *h as f32;
        }
        let out = run(&mut Compressor::new(RATE), &params, &input);
        // Where the tone is near nothing its gain can't be told.
        out.iter().zip(&input).filter(|(_, i)| i.abs() > 1e-3).map(|(o, i)| 20.0 * (*o as f64 / *i as f64).log10()).fold(0.0, f64::min)
    }

    #[test]
    fn a_hit_shorter_than_the_attack_turns_the_sound_down_only_as_far_as_it_lasts() {
        // Hits at 0 dBFS, 15 dB of reduction asked for, attack 30 ms, release 200 ms: one sample, then
        // noise of 1, 3, 10 and 100 ms. Held for 25 ms and then let go slowly, each went on turning
        // down what came after it: by 11.8, 11.9, 12.0, 12.4 and 14.8 dB. Now by 0.1, 1.9, 3.3, 5.9
        // and 14.5 dB.
        let burst = |ms: f64| {
            let mut state = 3u32;
            (0..(ms / 1000.0 * RATE) as usize).map(|_| { let w = white(&mut state); w.signum() * (0.5 + 0.5 * w.abs()) }).collect::<Vec<f64>>()
        };
        let dips: Vec<f64> = [vec![1.0], burst(1.0), burst(3.0), burst(10.0), burst(100.0)].iter().map(|hit| dip(hit, 30.0, 200.0)).collect();
        for (dip, (least, most)) in dips.iter().zip([(-0.5, 0.0), (-3.0, -0.5), (-5.0, -2.0), (-8.0, -4.0), (-15.1, -14.0)]) {
            assert!((least..=most).contains(dip), "{dips:.2?}: {dip:.2} dB outside {least} to {most}");
        }
        // The fastest attack still catches a hit of a fifth of a millisecond.
        assert!(dip(&burst(0.2), 0.1, 200.0) < -13.0, "{:.2} dB", dip(&burst(0.2), 0.1, 200.0));
    }

    #[test]
    fn how_long_peaks_last_sets_how_soon_they_are_turned_down_not_how_far() {
        // Peaks a fiftieth of their cycle long, 100 a second: 17 dB over their RMS, they are turned
        // down as far as a tone as loud, if later.
        let params = values("Compressor", &[(c::THRESHOLD, -20.0), (c::RATIO, 4.0), (c::ATTACK, 30.0), (c::RELEASE, 200.0)]);
        let input: Vec<f32> = (0..96000).map(|i| if i % 480 < 10 { 1.0 } else { 0.0 }).collect();
        let out = run(&mut Compressor::new(RATE), &params, &input);
        let down = 20.0 * (out[95040] as f64).log10();
        assert!((down + 15.0).abs() < 0.1, "turned down {down:.2} dB");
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
        // Partly linked, as far of the way in dB: a quarter linked went 44% of the way, half linked
        // 71%, when it was the levels, not the reductions, that were linked.
        for link in [25.0, 50.0, 75.0] {
            let way = quiet(link) / quiet(100.0);
            assert!((way - link as f64 / 100.0).abs() < 0.01, "{link}% linked goes {:.0}% of the way", way * 100.0);
        }
    }

    /// The Limiter's gain at each sample of `input` in `out`, `late` samples later; none where `input`
    /// is too near nothing to tell.
    fn limited_by(input: &[f32], out: &[f32], late: usize) -> Vec<Option<f64>> {
        input.iter().zip(&out[late..]).map(|(x, y)| (x.abs() > 0.1).then(|| *y as f64 / *x as f64)).collect()
    }

    #[test]
    fn the_limiter_turns_a_low_tone_down_without_bending_it() {
        // 6 dB over the ceiling at 40 Hz. It let go between the tone's peaks and was pulled down again
        // at each: what came out besides the tone was 19, 25 and 36 dB under it at 5, 20 and 100 ms.
        for ahead in [1.0, 2.0] {
            for release in [5.0, 20.0, 100.0] {
                let params = values("Limiter", &[(li::CEILING, -6.0), (li::RELEASE, release), (li::LOOKAHEAD, ahead)]);
                let out = run(&mut Limiter::new(RATE), &params, &tone(40.0, 1.0, 2.0));
                let (amplitude, rest) = fit(&out[48000..], 40.0, 48000);
                assert!((20.0 * amplitude.log10() + 6.0).abs() < 0.05, "it comes out at the ceiling: {amplitude}");
                assert!(rest < -70.0, "lookahead {ahead}, release {release}: the rest {rest:.1} dB under the tone");
            }
        }
        // A dying one, as an 808: its gain follows it up and isn't pulled down again on the way (at a
        // 20 ms release it fell by up to 2.3 dB at a peak).
        let dying: Vec<f32> = tone(40.0, 1.0, 0.6).iter().enumerate().map(|(i, x)| x * db_to_gain(-20.0 * i as f64 / RATE) as f32).collect();
        let params = values("Limiter", &[(li::CEILING, -12.0), (li::RELEASE, 20.0)]);
        let out = run(&mut Limiter::new(RATE), &params, &dying);
        let (mut highest, mut fell) = (0f64, 1f64);
        for g in limited_by(&dying, &out, 60).into_iter().skip(4800).flatten() {
            highest = highest.max(g);
            fell = fell.min(g / highest);
        }
        assert!(20.0 * fell.log10() > -0.3, "its gain fell by {:.2} dB on the way up", 20.0 * fell.log10());
    }

    #[test]
    fn the_limiter_lets_go_quickly_after_a_hit_and_slowly_after_holding_down_for_long() {
        // A level it leaves alone, before it one sample 12 dB over, or two seconds of a tone as loud:
        // how long until the gain is back by 1 - 1/e. At a 100 ms release both took 100 ms.
        let back = |loud: Vec<f32>, release: f32| {
            let params = values("Limiter", &[(li::CEILING, 0.0), (li::RELEASE, release)]);
            let input: Vec<f32> = loud.iter().copied().chain(std::iter::repeat_n(0.25, 3 * 48000)).collect();
            let out = run(&mut Limiter::new(RATE), &params, &input);
            let after = loud.len() + 60;
            let from = 1.0 - out[after + 1] as f64 / 0.25;
            out[after + 1..].iter().position(|y| 1.0 - *y as f64 / 0.25 <= from * (-1f64).exp()).unwrap() as f64 / RATE * 1000.0
        };
        let (hit, long) = (back(vec![0.25, 4.0], 100.0), back(tone(1000.0, 4.0, 2.0), 100.0));
        assert!((45.0..56.0).contains(&hit), "after a hit {hit:.1} ms");
        assert!((400.0..600.0).contains(&long), "after two seconds {long:.1} ms");
        // The slowest release isn't slowed down five times.
        let slowest = back(tone(1000.0, 4.0, 2.0), 1000.0);
        assert!(slowest < 1600.0, "{slowest:.1} ms");
    }

    #[test]
    fn the_limiters_gain_moves_less_at_every_beat() {
        // A kick 12 dB over the ceiling every half second, a quiet tone with it, at a 100 ms release:
        // how far the tone goes up and down with it (one standard deviation of its gain over every
        // 20 ms), 2.9 dB where it let go at one pace, and how far down it is on average, then 2.1 dB.
        let kick = |t: f64| 4.0 * (std::f64::consts::TAU * (50.0 * t + 1.6 * (1.0 - (-t * 40.0).exp()))).sin() * (-t * 40.0).exp();
        let input: Vec<f32> = (0..6 * 48000).map(|i| (kick((i % 24000) as f64 / RATE) + 0.2 * (std::f64::consts::TAU * 3000.0 * i as f64 / RATE).sin()) as f32).collect();
        let params = values("Limiter", &[(li::CEILING, 0.0), (li::RELEASE, 100.0)]);
        let out = run(&mut Limiter::new(RATE), &params, &input);
        let gain: Vec<f64> = limited_by(&input, &out, 60)[2 * 48000..]
            .chunks(960)
            .map(|c| 20.0 * (c.iter().flatten().sum::<f64>() / c.iter().flatten().count() as f64).log10())
            .collect();
        let mean = gain.iter().sum::<f64>() / gain.len() as f64;
        let swing = (gain.iter().map(|g| (g - mean).powi(2)).sum::<f64>() / gain.len() as f64).sqrt();
        assert!(swing < 2.6, "it moves {swing:.2} dB");
        assert!(mean > -2.7, "and isn't kept down instead: {mean:.2} dB");
    }

    /// A fresh `name`, as the engine makes it.
    fn effect(name: &str) -> Box<dyn Effect> {
        match create(name, RATE as f32) {
            Some(Processor::Effect(e)) => e,
            _ => unreachable!(),
        }
    }

    /// `input` (both sides) through `fx` a block at a time, `params` from the sample each starts
    /// at; with the auto makeup the probe shows after each block, in dB (none in Manual).
    fn run_probed(fx: &mut dyn Effect, params: &[(usize, Vec<f32>)], input: &[f32]) -> (Vec<f32>, Vec<Option<f64>>) {
        let (mut out, mut makeup) = (Vec::with_capacity(input.len()), Vec::new());
        for (k, chunk) in input.chunks(SLICE).enumerate() {
            let at = params.iter().rev().find(|(from, _)| *from <= k * SLICE).unwrap_or(&params[0]);
            out.extend(run(fx, &at.1, chunk));
            makeup.push(fx.probe().and_then(|p| p.makeup).map(|m| m as f64));
        }
        (out, makeup)
    }

    #[test]
    fn the_latency_a_compressor_reports_is_how_late_it_is() {
        // At every lookahead, with the makeup by hand and in Auto: two seconds of pink noise turned
        // down well over 10 dB (so Auto makes up as much), half a second of silence, then a click
        // under the threshold. The click comes out exactly as late as the device says it is, and in
        // Auto as much louder than in Manual as the makeup the probe shows: the makeup is found from
        // what has already gone out, so it holds nothing back and adds no latency.
        for name in ["Compressor", "Multiband"] {
            for choice in 0..crate::model::lookahead::CHOICES.len() {
                let mut tails = Vec::new();
                for mode in [makeup::MANUAL, makeup::AUTO] {
                    let mut device = Device::create(name, Uid(1)).unwrap();
                    let mut edits = vec![(device.latency_param().unwrap(), choice as f32)];
                    if name == "Compressor" {
                        edits.extend([(c::THRESHOLD, -36.0), (c::RATIO, 8.0), (c::RELEASE, 10.0), (c::MAKEUP_MODE, mode as f32)]);
                    } else {
                        edits.extend((0..3).flat_map(|b| [(mb::band(b, mb::THRESHOLD), -40.0), (mb::band(b, mb::RATIO), 8.0), (mb::band(b, mb::RELEASE), 10.0)]));
                        edits.push((mb::MAKEUP_MODE, mode as f32));
                    }
                    for (i, v) in &edits {
                        device.params[*i].value = device.params[*i].normalize(*v);
                    }
                    let params: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
                    let mut input = pink(-12.0, 2.0, 1);
                    input.resize(input.len() + RATE as usize / 2, 0.0);
                    let at = input.len() + 100;
                    input.resize(input.len() + 2048, 0.0);
                    input[at] = 0.01;
                    let (out, makeup) = run_probed(&mut *effect(name), &[(0, params)], &input);
                    let tail = &out[at - 100..];
                    // The Multiband's shelves smear the click where its bands are turned down apart.
                    let first = if name == "Compressor" { tail.iter().enumerate().fold((0, 0f32), |m, (i, v)| if v.abs() > m.1 { (i, v.abs()) } else { m }).0 } else { tail.iter().position(|v| v.abs() > 1e-6).unwrap() };
                    let late = first - 100;
                    assert_eq!(late as u32, device.builtin_latency(RATE as f32), "{name} lookahead {}, makeup {}", crate::model::lookahead::CHOICES[choice], makeup::MODES[mode]);
                    let (loudest, peak) = tail.iter().enumerate().fold((0, 0f64), |m, (i, v)| if v.abs() as f64 > m.1 { (i, v.abs() as f64) } else { m });
                    tails.push((peak, makeup[(at - 100 + loudest) / SLICE]));
                }
                let made_up = tails[1].1.unwrap();
                let louder = 20.0 * (tails[1].0 / tails[0].0).log10();
                assert!(made_up > 10.0, "{name}: Auto makes up for the noise turned down: {made_up:.2} dB");
                assert!((louder - made_up).abs() < 0.01, "{name}: the click is made up by {louder:.3} dB, the probe says {made_up:.3}");
            }
        }
    }

    /// `seconds` of pink noise (Kellet's filter on white) at an RMS of `db` dBFS.
    fn pink(db: f64, seconds: f64, seed: u32) -> Vec<f32> {
        let mut state = seed.wrapping_mul(2654435761) | 1;
        let mut b = [0f64; 7];
        let raw: Vec<f64> = (0..(seconds * RATE) as usize)
            .map(|_| {
                let w = white(&mut state);
                b[0] = 0.99886 * b[0] + w * 0.0555179;
                b[1] = 0.99332 * b[1] + w * 0.0750759;
                b[2] = 0.96900 * b[2] + w * 0.1538520;
                b[3] = 0.86650 * b[3] + w * 0.3104856;
                b[4] = 0.55000 * b[4] + w * 0.5329522;
                b[5] = -0.7616 * b[5] - w * 0.0168980;
                let y = b[..6].iter().sum::<f64>() + b[6] + w * 0.5362;
                b[6] = w * 0.115926;
                y
            })
            .collect();
        let rms = (raw.iter().map(|x| x * x).sum::<f64>() / raw.len() as f64).sqrt();
        raw.iter().map(|x| (x / rms * db_to_gain(db)) as f32).collect()
    }

    /// `seconds` of a drum loop at 120 bpm peaking at `db` dBFS: a kick on every beat, a snare on
    /// two and four, a hat between.
    fn drums(db: f64, seconds: f64) -> Vec<f32> {
        let beat = (0.5 * RATE) as usize;
        let mut state = 7u32;
        let raw: Vec<f64> = (0..(seconds * RATE) as usize)
            .map(|i| {
                let t = (i % beat) as f64 / RATE;
                let off = ((i + beat / 2) % beat) as f64 / RATE;
                let noise = white(&mut state);
                let kick = (std::f64::consts::TAU * (50.0 * t + 70.0 * 0.03 * (1.0 - (-t / 0.03).exp()))).sin() * (-t / 0.15).exp();
                let snare = if (i / beat) % 2 == 1 { (0.6 * noise + 0.4 * (std::f64::consts::TAU * 180.0 * t).sin()) * (-t / 0.08).exp() * 0.6 } else { 0.0 };
                kick + snare + noise * (-off / 0.02).exp() * 0.25
            })
            .collect();
        let most = raw.iter().fold(0f64, |m, x| m.max(x.abs()));
        raw.iter().map(|x| (x / most * db_to_gain(db)) as f32).collect()
    }

    /// The integrated loudness of `x` on both sides, in LUFS, as the Meters panel measures it.
    fn loudness(x: &[f32]) -> f64 {
        let mut meter = crate::audio::meter::Loudness::new(RATE as f32);
        for v in x {
            meter.feed([*v, *v]);
        }
        meter.integrated().unwrap()
    }

    /// The settings Auto is measured at on each device, light to heavy.
    fn auto_settings() -> Vec<(&'static str, &'static str, Vec<f32>)> {
        let auto = makeup::AUTO as f32;
        let bands = |threshold: f32, ratio: f32| (0..3).flat_map(move |b| [(mb::band(b, mb::THRESHOLD), threshold), (mb::band(b, mb::RATIO), ratio)]).chain([(mb::MAKEUP_MODE, auto)]).collect::<Vec<_>>();
        vec![
            ("Compressor", "-20 dB 4:1", values("Compressor", &[(c::THRESHOLD, -20.0), (c::RATIO, 4.0), (c::MAKEUP_MODE, auto)])),
            ("Compressor", "-30 dB 8:1 fast", values("Compressor", &[(c::THRESHOLD, -30.0), (c::RATIO, 8.0), (c::ATTACK, 1.0), (c::RELEASE, 50.0), (c::MAKEUP_MODE, auto)])),
            ("Compressor", "-12 dB 2:1 RMS knee", values("Compressor", &[(c::THRESHOLD, -12.0), (c::RATIO, 2.0), (c::KNEE, 12.0), (c::DETECT, c::RMS as f32), (c::AUTO_RELEASE, 1.0), (c::MAKEUP_MODE, auto)])),
            ("Multiband", "-18 dB 3:1", values("Multiband", &bands(-18.0, 3.0))),
            ("Multiband", "-30 dB 6:1", values("Multiband", &bands(-30.0, 6.0))),
        ]
    }

    /// How long from the start the makeup takes to come within `within` dB of where it ends up and
    /// stay there, in seconds.
    fn settled(makeup: &[Option<f64>], within: f64) -> f64 {
        let last = makeup.last().unwrap().unwrap();
        let from = makeup.iter().rposition(|m| (m.unwrap() - last).abs() > within).map_or(0, |k| k + 1);
        (from * SLICE) as f64 / RATE
    }

    #[test]
    fn auto_makeup_brings_it_back_to_the_loudness_it_came_in_at() {
        // Pink noise (by its RMS) and a drum loop (by its peak) at −30, −18 and −6 dBFS through
        // each setting for 15 s: from 5 s on, what comes out is as loud as what went in within
        // 0.5 LU, measured as the Meters panel does (BS.1770, integrated), its makeup settled within
        // 3 s of the start (to 0.5 dB of where it ends) and moving less than 0.2 dB from 5 s on.
        // Measured: within 0.05 LU, settled in 2.7 s at most (drums, 15.6 dB made up), moving
        // 0.11 dB at most (pink noise; 0.08 dB on the drums). Pink noise at −6 dBFS through −30 dB
        // 8:1 is turned down 29.5 dB, more than the 24 dB it makes up at most.
        let (mut worst, mut slowest, mut most_moved) = (0f64, 0f64, 0f64);
        for (name, label, params) in auto_settings() {
            for (kind, signal) in [("pink", pink as fn(f64, f64, u32) -> Vec<f32>), ("drums", |db, s, _| drums(db, s))] {
                for db in [-30.0, -18.0, -6.0] {
                    let input = signal(db, 15.0, 3);
                    let (out, makeup) = run_probed(&mut *effect(name), &[(0, params.clone())], &input);
                    let from = (5.0 * RATE) as usize;
                    let (before, after) = (loudness(&input[from..]), loudness(&out[from..]));
                    let steady: Vec<f64> = makeup[from / SLICE..].iter().map(|m| m.unwrap()).collect();
                    let moved = steady.iter().fold(f64::MIN, |m, v| m.max(*v)) - steady.iter().fold(f64::MAX, |m, v| m.min(*v));
                    let settle = settled(&makeup, 0.5);
                    let made_up = *steady.last().unwrap();
                    println!("{name} {label}, {kind} at {db} dBFS: {before:.2} LUFS in, {after:.2} out, makeup {made_up:.2} dB, settled in {settle:.2} s, moving {moved:.3} dB");
                    if made_up > crate::audio::makeup::MOST - 0.1 {
                        // Turned down more than it makes up for: it makes up all it can.
                        assert!(after < before - 5.0 && moved < 0.05, "{name} {label}, {kind} at {db}: at its most, {made_up:.2} dB");
                        continue;
                    }
                    (worst, slowest, most_moved) = (worst.max((after - before).abs()), slowest.max(settle), most_moved.max(moved));
                }
            }
        }
        println!("worst {worst:.3} LU, slowest {slowest:.2} s, most moved {most_moved:.3} dB");
        assert!(worst < 0.5, "out as loud as in within 0.5 LU: {worst:.3}");
        assert!(slowest < 3.0, "settled within 3 s: {slowest:.2}");
        assert!(most_moved < 0.2, "moving under 0.2 dB over a steady passage: {most_moved:.3}");
        // By hand, the same compressor leaves heavy settings far quieter: it is the makeup that matches.
        let manual = values("Compressor", &[(c::THRESHOLD, -30.0), (c::RATIO, 8.0)]);
        let input = pink(-6.0, 6.0, 3);
        let out = run(&mut *effect("Compressor"), &manual, &input);
        assert!(loudness(&out[48000..]) < loudness(&input[48000..]) - 10.0, "in Manual it comes out quieter");
    }

    #[test]
    fn the_drum_presets_do_what_they_say_at_the_level_they_got() {
        // A drum loop at −3 dBFS through each: how much louder it is, how much louder the last 150 ms
        // of each beat are against that, and how much further the peaks stand over the loudness.
        // Drum Bus was barely compressing (its body came up 1.7 dB); now 6.7 dB. Drum Snap: 4.6 dB.
        let through = |params: &[f32]| {
            let input = drums(-3.0, 8.0);
            let out = run(&mut Compressor::new(RATE), params, &input);
            let (from, beat) = (2 * RATE as usize, (0.5 * RATE) as usize);
            let between = |x: &[f32]| 10.0 * (x[from..].iter().enumerate().filter(|(i, _)| i % beat > beat * 7 / 10).map(|(_, v)| (*v as f64).powi(2)).sum::<f64>()).log10();
            let most = |x: &[f32]| 20.0 * (x[from..].iter().fold(0f32, |m, v| m.max(v.abs())) as f64).log10();
            let louder = loudness(&out[from..]) - loudness(&input[from..]);
            (louder, between(&out) - between(&input) - louder, most(&out) - most(&input) - louder)
        };
        let preset = |name: &str| {
            let mut device = Device::create("Compressor", Uid(1)).unwrap();
            crate::presets::built_in_named("Compressor", name).unwrap().apply(&mut device);
            device.params.iter().map(|p| p.denormalize(p.value)).collect::<Vec<f32>>()
        };
        let (louder, between, _) = through(&preset("Drum Bus"));
        assert!(louder.abs() < 1.5 && between > 3.0, "Drum Bus: {louder:.1} LU louder, {between:.1} dB more between the hits");
        let (louder, _, crack) = through(&preset("Drum Snap"));
        assert!(louder.abs() < 1.5 && crack > 2.0, "Drum Snap: {louder:.1} LU louder, its peaks {crack:.1} dB further out");
    }

    #[test]
    fn auto_makeup_holds_through_silence_and_quiet_passages() {
        // Drums at −3 dBFS for 8 s, then 20 s of silence, then 5 s of them 40 dB down (under the
        // relative gate): the makeup stays where the loud passage left it, and never rises.
        // Measured: it moves 0.03 dB at most after the passage, as its glide finishes.
        for (name, label, params) in auto_settings() {
            let mut input = drums(-3.0, 8.0);
            input.resize(input.len() + (20.0 * RATE) as usize, 0.0);
            input.extend(drums(-43.0, 5.0));
            let (out, makeup) = run_probed(&mut *effect(name), &[(0, params)], &input);
            let end = (8.0 * RATE) as usize / SLICE - 1;
            let left = makeup[end].unwrap();
            let after: Vec<f64> = makeup[end..].iter().map(|m| m.unwrap()).collect();
            let most = after.iter().fold(f64::MIN, |m, v| m.max(*v));
            let least = after.iter().fold(f64::MAX, |m, v| m.min(*v));
            println!("{name} {label}: {left:.3} dB at the end, then {least:.3} to {most:.3}");
            assert!(left > 0.5, "{name} {label}: it made up something: {left:.2} dB");
            assert!(most - left < 0.05 && left - least < 0.05, "{name} {label}: held at {left:.3} dB, went {least:.3} to {most:.3}");
            // The Multiband's filters die away below the smallest normal number in silence; the
            // render thread treats those as zero.
            assert!(out.iter().all(|v| v.is_finite() && (name == "Multiband" || *v == 0.0 || v.abs() >= f32::MIN_POSITIVE)), "every sample finite and normal");
        }
    }

    #[test]
    fn auto_makeup_measures_afresh_once_its_settings_are_changed() {
        // Pink noise at −12 dBFS, 10 s at −20 dB 4:1, then the threshold to −30 dB: once it has stayed
        // there for 400 ms, the makeup is measured afresh and comes within 0.5 dB of what it is at the
        // new threshold from the start within 4 s of the change. Measured: 13.6 to 21.0 dB in 1.8 s.
        let auto = makeup::AUTO as f32;
        let at = |threshold: f32| values("Compressor", &[(c::THRESHOLD, threshold), (c::RATIO, 4.0), (c::MAKEUP_MODE, auto)]);
        let input = pink(-12.0, 25.0, 5);
        let (_, fresh) = run_probed(&mut *effect("Compressor"), &[(0, at(-30.0))], &input);
        let change = (10.0 * RATE) as usize;
        let (_, changed) = run_probed(&mut *effect("Compressor"), &[(0, at(-20.0)), (change, at(-30.0))], &input);
        let want = fresh.last().unwrap().unwrap();
        let after = changed[change / SLICE..].iter().map(|m| m.unwrap()).collect::<Vec<_>>();
        let took = after.iter().rposition(|m| (m - want).abs() > 0.5).map_or(0, |k| k + 1) as f64 * SLICE as f64 / RATE;
        println!("from {:.2} to {want:.2} dB in {took:.2} s", after[0]);
        assert!(took < 4.0, "the makeup took {took:.2} s to follow the change");
    }

    #[test]
    fn silence_and_the_furthest_settings_leave_nothing_odd() {
        // A loud burst, then a minute of silence, at the settings' ends: the output stays finite and
        // nothing is left dying away below the smallest normal number.
        let extremes = [
            values("Compressor", &[(c::THRESHOLD, -60.0), (c::RATIO, 20.0), (c::ATTACK, 0.1), (c::RELEASE, 10.0), (c::KNEE, 24.0), (c::MAKEUP, 24.0), (c::MAKEUP_MODE, makeup::AUTO as f32), (c::AUTO_RELEASE, 1.0), (c::DETECT, 1.0), (c::KEY_CUT, 1000.0)]),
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
        let mut edits: Vec<(usize, f32)> = vec![(mb::LOW_CROSS, 40.0), (mb::HIGH_CROSS, 12000.0), (mb::KNEE, 24.0), (mb::MAKEUP_MODE, makeup::AUTO as f32)];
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
        // At 1:1, 20 Hz to 20 kHz comes out at its level within 0.01 dB.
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
    fn where_nothing_is_turned_down_the_multiband_passes_a_sound_as_it_was() {
        // Drums at −3 dBFS at 1:1, to the bit, at any Mix and while the crossovers sweep. Parted by
        // Linkwitz-Riley crossovers and added up again they peaked 2.4 dB higher, 100 Hz 2.8 ms late,
        // turned over at both crossovers (so beside their dry in a parallel chain they lost 1.8 dB),
        // and a crossover sweeping 3 octaves 8 times a second left sidebands 54 dB under a tone.
        let input = drums(-3.0, 2.0);
        for mix in [100.0, 50.0] {
            let mut fx = Multiband::new(RATE);
            for (k, block) in input.chunks(SLICE).enumerate() {
                let sway = (std::f64::consts::TAU * 8.0 * (k * SLICE) as f64 / RATE).sin() as f32;
                let mut edits = vec![(mb::LOW_CROSS, 200.0 * 2f32.powf(sway)), (mb::HIGH_CROSS, 3000.0 * 2f32.powf(-sway)), (mb::MIX, mix)];
                edits.extend((0..3).map(|b| (mb::band(b, mb::RATIO), 1.0)));
                assert_eq!(run(&mut fx, &values("Multiband", &edits), block), block, "block {k} at {mix}%");
            }
        }
    }

    #[test]
    fn a_note_at_a_multibands_crossover_is_turned_down_as_those_beside_it() {
        // Steady tones at −6 dB from 42 Hz to 11 kHz, every band alike. Each band hearing only what
        // the crossover passed of it, 6 dB down there, a note at 200 or 2500 Hz came out 4.0 dB over
        // those between at −18 dB 3:1, and 4.5 dB at −20 dB 4:1; now 1.7 and 2.1 dB at most.
        for (threshold, ratio, most) in [(-18.0, 3.0, 2.0), (-20.0, 4.0, 2.4)] {
            let bands: Vec<(usize, f32)> = (0..3).flat_map(|b| [(mb::band(b, mb::THRESHOLD), threshold), (mb::band(b, mb::RATIO), ratio)]).collect();
            let params = values("Multiband", &bands);
            let levels: Vec<f64> = (2..=34)
                .map(|k| 30.0 * 2f64.powf(k as f64 / 4.0))
                .map(|hz| 20.0 * (fit(&run(&mut Multiband::new(RATE), &params, &tone(hz, 0.5, 1.2))[43200..], hz, 43200).0 / 0.5).log10())
                .collect();
            let (loud, quiet) = levels.iter().fold((f64::MIN, f64::MAX), |(a, b), v| (a.max(*v), b.min(*v)));
            assert!(loud - quiet < most, "{threshold} dB {ratio}:1: {quiet:.2} to {loud:.2} dB");
        }
    }

    #[test]
    fn the_multibands_upper_bands_leave_a_tone_a_tone() {
        // Attack 0.1 ms, release 10 ms. A bass under the mid band's crossover, which it still hears,
        // was let go within its cycle: 49 dB besides it at 100 Hz, 71 at 150. A tone near a sixth of
        // the rate, heard at its samples alone, beat: 37 dB.
        let bands = |threshold: f32, ratio: f32| (0..3).flat_map(|b| [(mb::band(b, mb::THRESHOLD), threshold), (mb::band(b, mb::RATIO), ratio), (mb::band(b, mb::ATTACK), 0.1), (mb::band(b, mb::RELEASE), 10.0)]).collect::<Vec<_>>();
        for (hz, threshold, ratio, under) in [(100.0, -36.0, 8.0, -110.0), (150.0, -36.0, 8.0, -110.0), (7990.0, -30.0, 20.0, -46.0)] {
            let out = run(&mut Multiband::new(RATE), &values("Multiband", &bands(threshold, ratio)), &tone(hz, 0.5, 1.0));
            let (_, left) = fit(&out[24000..], hz, 24000);
            assert!(left < under, "{hz} Hz: {left:.1} dB besides the tone");
        }
    }

    #[test]
    fn switching_the_multibands_makeup_mode_does_not_click() {
        // A tone turned down and made up by over 10 dB, Auto off after 4 s and on again after 8: how
        // sharply the wave bends there against its own bends. It jumped the whole makeup in a sample,
        // over a thousand times as sharply.
        let mode = |auto: usize| values("Multiband", &[(mb::band(1, mb::THRESHOLD), -30.0), (mb::band(1, mb::RATIO), 4.0), (mb::MAKEUP_MODE, auto as f32)]);
        let input = tone(700.0, 0.5, 12.0);
        let second = RATE as usize;
        let mut fx = Multiband::new(RATE);
        let (out, makeup) = run_probed(&mut fx, &[(0, mode(makeup::AUTO)), (4 * second, mode(makeup::MANUAL)), (8 * second, mode(makeup::AUTO))], &input);
        assert!(makeup[4 * second / SLICE - 1].unwrap() > 10.0, "it made up a good deal");
        let bend = |range: std::ops::Range<usize>| out[range].windows(3).fold(0f32, |m, w| m.max((w[0] - 2.0 * w[1] + w[2]).abs()));
        let own = bend(3 * second..4 * second - 8);
        for at in [4 * second, 8 * second] {
            assert!(bend(at - 8..at + 4800) < own * 1.2, "at {at}: {:.1} times its own", bend(at - 8..at + 4800) / own);
        }
    }

    #[test]
    fn the_multibands_parameters_are_where_its_names_say() {
        let device = Device::create("Multiband", Uid(1)).unwrap();
        for (b, band) in mb::BANDS.iter().enumerate() {
            for (field, name) in [(mb::THRESHOLD, "Threshold"), (mb::RATIO, "Ratio"), (mb::ATTACK, "Attack"), (mb::RELEASE, "Release"), (mb::GAIN, "Gain")] {
                assert_eq!(device.params[mb::band(b, field)].name, format!("{band} {name}"));
            }
        }
        for (index, name) in [(mb::OUTPUT, "Output"), (mb::MAKEUP_MODE, "Makeup Mode"), (mb::LOOKAHEAD, "Lookahead"), (mb::KNEE, "Knee"), (mb::MIX, "Mix")] {
            assert_eq!(device.params[index].name, name);
        }
        let device = Device::create("Compressor", Uid(1)).unwrap();
        for (index, name) in [(c::MAKEUP, "Makeup"), (c::MAKEUP_MODE, "Makeup Mode"), (c::LOOKAHEAD, "Lookahead"), (c::KNEE, "Knee"), (c::DETECT, "Detect"), (c::KEY_CUT, "Key Cut"), (c::MIX, "Mix"), (c::LINK, "Link"), (c::AUTO_RELEASE, "Auto Release")] {
            assert_eq!(device.params[index].name, name);
        }
    }
}
