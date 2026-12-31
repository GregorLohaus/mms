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

    /// Silences what isn't a number: one of those would stay in the filters it goes through for good.
    pub fn only_numbers(&mut self, len: usize) {
        for x in self.l[..len].iter_mut().chain(&mut self.r[..len]) {
            if !x.is_finite() {
                *x = 0.0;
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct NoteOn {
    pub pitch: u8,
    pub velocity: f32,
    pub beat: f64,
    /// Where a clip's note ends; infinite for a key's, which an end follows.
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

    /// Cuts the note sounding on `pitch` at `beat`, even a clip's, which was to end later by itself.
    pub fn cut(pitch: u8, beat: f64) -> Self {
        Self { beat, end: beat, ..Self::off(pitch) }
    }

    /// Whether this end of a note ends one lasting to `end`: a key let go of only what it holds
    /// down, not a clip's note on its pitch, a cut either.
    pub fn ends(&self, end: f64) -> bool {
        self.end.is_finite() || end.is_infinite()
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

    pub fn retain(&mut self, keep: impl Fn(&NoteOn) -> bool) {
        let mut kept = 0;
        for i in 0..self.len {
            if keep(&self.notes[i]) {
                self.notes[kept] = self.notes[i];
                kept += 1;
            }
        }
        self.len = kept;
    }

    /// How many more it takes; those past it are left out.
    pub fn room(&self) -> usize {
        self.notes.len() - self.len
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

impl Context {
    /// The sample of the block a note at `beat` falls on.
    pub fn sample_at(&self, beat: f64) -> usize {
        if self.beats_per_sample <= 0.0 {
            return 0;
        }
        (((beat - self.beat) / self.beats_per_sample).round().max(0.0) as usize).min(self.len.saturating_sub(1))
    }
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
                crate::model::ModSource::Cycle | crate::model::ModSource::Audio => 0.0,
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
    /// When it may rest, as an effect's (`Effect::rests`): None while a note sounds or is held, or
    /// something in it is to play notes.
    fn rests(&self, ctx: &Context, params: &[f32]) -> Option<super::rest::After>;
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
    /// The zones a Sampler plays; given before each block.
    fn follow_zones(&mut self, _zones: &std::sync::Arc<super::sampler::Set>) {}
    /// The tuning the device plays in from a scale file, its degrees in cents; given before each
    /// block, None without one.
    fn follow_tuning(&mut self, _cents: Option<&std::sync::Arc<Vec<f64>>>) {}
    /// Where the song's bars are, for an instrument that goes by them; given before each block.
    fn follow_bars(&mut self, _bars: &crate::model::Bars) {}
    /// As an effect's (`Effect::take_over`).
    fn take_over(&mut self, _before: &mut dyn Instrument) {}
    fn instrument_script(&mut self) -> Option<&mut super::instrument_script::InstrumentScript> {
        None
    }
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

    /// What it shows at the end of the block just played, where it plays films as samples: the one
    /// struck last of those sounding. `films` says which of the device's samples are.
    fn film(&self, _films: &[bool]) -> Option<super::heard::Film> {
        None
    }

    /// What oscillator `osc`'s grains are doing, for its picture, when it plays grains.
    fn grains(&self, _osc: usize) -> Option<super::grains::GrainView> {
        None
    }
    /// What it is doing, for its picture.
    fn probe(&self) -> Option<super::Probe> {
        None
    }
}

pub trait Effect: Send {
    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block);
    /// When it may rest, with nothing going into it nor coming out: once nothing is left in it that
    /// could still be heard. None while it does something without being given anything.
    fn rests(&self, _ctx: &Context, _params: &[f32], _samples: &[Option<std::sync::Arc<crate::audio_data::AudioBuffer>>]) -> Option<super::rest::After> {
        Some(super::rest::After::fed(0.5))
    }
    /// What it is doing while it rests, for its picture.
    fn probe_resting(&self, _ctx: &Context) -> Option<super::Probe> {
        self.probe()
    }
    /// It runs again after it rested for `samples`, for an effect that counts what goes by.
    fn rested(&mut self, _samples: u32) {}
    /// The device's cycle, for an effect shaped by one; given before each block.
    fn follow(&mut self, _cycle: &crate::model::Cycle) {}
    fn follow_shapes(&mut self, _shapes: &[crate::model::Cycle]) {}
    /// How many samples late what reaches it is, by the devices before it, for an effect that keeps to
    /// the song; given before each block.
    fn comes_late(&mut self, _samples: u32) {}
    /// The notes its track plays in the block, for an effect tuned by them; given before each block,
    /// once it knows how late what they sound as reaches it.
    fn hear(&mut self, _ctx: &Context, _notes: &[NoteOn]) {}
    /// Where the song's bars are, for an effect that counts from them; given before each block.
    fn follow_bars(&mut self, _bars: &crate::model::Bars) {}
    /// Goes on from the one there was, before it plays: the device was made anew of another script. What
    /// it takes of it, it leaves something in place of, as nothing may be freed here.
    fn take_over(&mut self, _before: &mut dyn Effect) {}
    fn audio_script(&mut self) -> Option<&mut super::audio_script::AudioScript> {
        None
    }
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
    /// What the picture of its spectrum shows as its sound where that isn't all that comes out of it:
    /// what a Freeze holds, without what passes by it.
    fn shown(&self) -> Option<&Block> {
        None
    }
    /// What its grains are doing, for its picture, when it plays any.
    fn grains(&self) -> Option<super::grains::GrainView> {
        None
    }
    /// What its bands are doing, for the picture of one with many: a vocoder.
    fn bands(&self) -> Option<super::vocoder::BandView> {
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

/// The scale the song has at `place`, of `scales` with where each starts.
pub fn scale_at(scales: &[(f64, Option<crate::model::Scale>)], place: f64) -> Option<crate::model::Scale> {
    scales[..scales.partition_point(|s| s.0 <= place + 1e-9)].last().and_then(|s| s.1)
}

/// More of the song than its block, for a note effect: a clip's notes can be known before they play.
#[derive(Clone, Copy)]
pub struct Score<'a> {
    /// The song's bars, as written.
    pub bars: &'a crate::model::Bars,
    /// From where the song has which scale.
    pub scales: &'a [(f64, Option<crate::model::Scale>)],
    /// The loop the song goes round: past its end comes what is at its start.
    pub round: Option<(f64, f64)>,
    /// How often it has gone round since playback started.
    pub lap: u32,
    /// How far past the block's end all there is of a clip's notes has been given, in beats; and how
    /// far past it the note effects after this one want to have what it makes.
    pub known: f64,
    pub wanted: f64,
}

impl Score<'_> {
    /// Where in the song `beat` is, which may be ahead of the playhead and round the loop.
    pub fn place(&self, beat: f64) -> f64 {
        match self.round {
            Some((start, end)) if beat >= end - 1e-9 => beat - (end - start),
            _ => beat,
        }
    }

    /// The scale `n` is played in: the block's, or for a note given ahead of it the one there.
    pub fn scale(&self, ctx: &Context, n: &NoteOn) -> u16 {
        if n.beat < ctx.beat + ctx.len as f64 * ctx.beats_per_sample || !n.beat.is_finite() {
            return ctx.scale;
        }
        if self.scales.is_empty() { ctx.scale } else { self.scale_at(self.place(n.beat)).map_or(0, |s| s.mask()) }
    }

    /// The scale the song has at `place` in it.
    pub fn scale_at(&self, place: f64) -> Option<crate::model::Scale> {
        scale_at(self.scales, place)
    }
}

/// A note effect: it has a `process`, or a `process_in` where it needs to know more of the song.
pub trait NoteEffect: Send {
    fn process(&mut self, ctx: &Context, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        static BARS: std::sync::LazyLock<crate::model::Bars> = std::sync::LazyLock::new(|| crate::model::Bars::new(&[]));
        self.process_in(ctx, &Score { bars: &BARS, scales: &[], round: None, lap: 0, known: 0.0, wanted: 0.0 }, params, input, output);
    }
    /// As `process`, told more of the song than the block.
    fn process_in(&mut self, ctx: &Context, score: &Score, params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        if let Some(played) = self.played() {
            played.heed(score);
        }
        self.process(ctx, params, input, output);
    }
    /// What keeps the notes it plays, for one that has it: all below is done with that.
    fn played(&mut self) -> Option<&mut super::note_fx::Played> {
        None
    }
    fn reset(&mut self) {
        if let Some(played) = self.played() {
            played.clear();
        }
    }
    /// The song goes round its loop: a clip's notes start over, what the keys hold stays.
    fn release_timed(&mut self) {
        if let Some(played) = self.played() {
            played.release_timed();
        }
    }
    /// Takes the place of `before` in its chain, whose notes for the keys held it ends.
    fn take_over(&mut self, _before: &mut dyn NoteEffect) {}
    /// Whether it gives what it makes of a clip's notes as early as it is wanted, rather than as they
    /// fall.
    fn gives_ahead(&mut self) -> bool {
        self.played().is_some()
    }
    /// Ends, into `output`, what it still sounds for the keys held: it is switched off or taken away.
    fn let_go(&mut self, output: &mut NoteBuffer) {
        if let Some(played) = self.played() {
            played.let_go(output);
        }
    }
    /// What the notes express, after `process` had them: one that plays them again later gives those
    /// their own.
    fn express(&mut self, _ctx: &Context, _expressions: &mut ExpressionBuffer) {}
    /// How far ahead it wants to hear a clip's notes, in beats. Those before it that keep their notes
    /// (`played`) let them out as much sooner; one without makes its own only as they fall, so there
    /// is nothing to hear ahead after it.
    fn lookahead(&self, _params: &[f32], _tempo: f64) -> f64 {
        0.0
    }
    /// The device's step pattern, for one that plays one; given before each block.
    fn follow(&mut self, _pattern: Option<&crate::model::Pattern>) {}
    /// Whether it plays by what came before, so that it and those before it are to `recall`.
    fn looks_back(&self, _params: &[f32]) -> bool {
        false
    }
    /// Playback is about to start at `ctx.beat`: `input` is what was struck at one moment before that,
    /// given in the order it was, for one that plays by what came before. `output` gets what it made of
    /// it then, for the note effect after it. (`ctx.scale` and `ctx.swing` are those there.)
    fn recall(&mut self, _ctx: &Context, _score: &Score, _params: &[f32], input: &NoteBuffer, output: &mut NoteBuffer) {
        input.as_slice().iter().for_each(|n| output.push(*n));
    }
    /// That was all there is to `recall`, if anything, and whether it goes on from there: not when the song goes
    /// round its loop and it has been given what comes then already, having recalled what is before
    /// that sooner.
    fn recalled(&mut self, _goes_on: bool) {}
    /// What its arpeggio is doing, for its picture, when it plays one.
    fn arpeggio(&self) -> Option<super::arp::View> {
        None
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
    /// Whether it said, when it last ran, that it needn't until something new comes to it.
    fn sleeps(&self) -> bool {
        false
    }
    /// Whether it rests: it wasn't run for the last block, or only looked in on (`plugin::resting`).
    fn resting(&self) -> bool {
        false
    }
    /// Whether it asked to be run since it was last asked this.
    fn asks(&mut self) -> bool {
        false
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
        "FM Synth" => Processor::Instrument(Box::new(super::fm::FmSynth::new(sample_rate as f64))),
        "Kick Synth" => Processor::Instrument(Box::new(super::kick::KickSynth::new())),
        "Drum Synth" => Processor::Instrument(Box::new(super::drum::DrumSynth::new())),
        "Acid Synth" => Processor::Instrument(Box::new(super::acid::AcidSynth::new())),
        "String Synth" => Processor::Instrument(Box::new(super::strings::StringSynth::new(sample_rate))),
        "Wind Synth" => Processor::Instrument(Box::new(super::winds::WindSynth::new(sample_rate))),
        "Organ" => Processor::Instrument(Box::new(super::organ::Organ::new(sample_rate as f64))),
        "Drum Machine" => Processor::Instrument(Box::new(super::drum_machine::DrumMachine::new())),
        "Sampler" => Processor::Instrument(Box::new(super::sampler::Sampler::new(sample_rate as f64))),
        "Instrument Layer" => Processor::Instrument(Box::<super::layer::InstrumentLayer>::default()),
        "Audio Layer" => Processor::Effect(Box::<super::layer::AudioLayer>::default()),
        "Distortion" => Processor::Effect(Box::new(super::distortion::Distortion::new())),
        "Amp" => Processor::Effect(Box::new(super::amp::Amp::new(sample_rate as f64))),
        "Saturator" => Processor::Effect(Box::new(super::saturator::Saturator::new(sample_rate as f64))),
        "Transpose" => Processor::NoteEffect(Box::<super::note_fx::Transpose>::default()),
        "Arpeggiator" => Processor::NoteEffect(Box::<super::arp::Arpeggiator>::default()),
        "Note Echo" => Processor::NoteEffect(Box::<super::note_echo::NoteEcho>::default()),
        "Chord" => Processor::NoteEffect(Box::<super::chord::Chord>::default()),
        "Quantize" => Processor::NoteEffect(Box::<super::note_fx::Quantize>::default()),
        "Strum" => Processor::NoteEffect(Box::<super::strum::Strum>::default()),
        "Humanize" => Processor::NoteEffect(Box::<super::humanize::Humanize>::default()),
        "Key Filter" => Processor::NoteEffect(Box::<super::note_fx::KeyFilter>::default()),
        "Velocity" => Processor::NoteEffect(Box::<super::velocity::Velocity>::default()),
        "EQ" => Processor::Effect(Box::new(super::eq::Eq::new(sample_rate as f64))),
        "Dynamic EQ" => Processor::Effect(Box::new(super::dynamic_eq::DynamicEq::new(sample_rate as f64))),
        "Compressor" => Processor::Effect(Box::new(super::dynamics::Compressor::new(sample_rate as f64))),
        "Limiter" => Processor::Effect(Box::new(super::dynamics::Limiter::new(sample_rate as f64))),
        "De-esser" => Processor::Effect(Box::new(super::de_esser::DeEsser::new(sample_rate as f64))),
        "Gate" => Processor::Effect(Box::new(super::gate::Gate::new(sample_rate as f64))),
        "Transient Shaper" => Processor::Effect(Box::new(super::transient::TransientShaper::new(sample_rate as f64))),
        "Scope" => Processor::Effect(Box::new(super::scope::Pass)),
        "Utility" => Processor::Effect(Box::new(super::utility::Utility::new(sample_rate as f64))),
        "Ducker" => Processor::Effect(Box::new(super::dynamics::Ducker::new(sample_rate as f64))),
        "Auto Filter" => Processor::Effect(Box::new(super::auto_filter::AutoFilter::new(sample_rate as f64))),
        "Chorus" => Processor::Effect(Box::new(super::chorus::Chorus::new(sample_rate as f64))),
        "Freeze" => Processor::Effect(Box::new(super::freeze::Freeze::new(sample_rate as f64))),
        "Phaser" => Processor::Effect(Box::new(super::phaser::Phaser::new(sample_rate as f64))),
        "Delay" => Processor::Effect(Box::new(super::delay::Delay::new(sample_rate as f64))),
        "Frequency Shifter" => Processor::Effect(Box::new(super::frequency_shifter::FrequencyShifter::new(sample_rate as f64))),
        "Reverb" => Processor::Effect(Box::new(super::reverb::Reverb::new(sample_rate as f64))),
        "Rotary" => Processor::Effect(Box::new(super::rotary::Rotary::new(sample_rate as f64))),
        "Time" => Processor::Effect(Box::new(super::time::Time::new(sample_rate as f64))),
        "Shaper" => Processor::Effect(Box::new(super::shaper::Shaper::new(sample_rate as f64))),
        "Beat Repeat" => Processor::Effect(Box::new(super::beat_repeat::BeatRepeat::new(sample_rate as f64))),
        "Pitch Correct" => Processor::Effect(Box::new(super::pitch_correct::PitchCorrect::new(sample_rate as f64))),
        "Harmonizer" => Processor::Effect(Box::new(super::harmonizer::Harmonizer::new(sample_rate as f64))),
        "Pitch Shifter" => Processor::Effect(Box::new(super::pitch_shifter::PitchShifter::new(sample_rate as f64))),
        "Vocoder" => Processor::Effect(Box::new(super::vocoder::Vocoder::new(sample_rate as f64))),
        "Multiband" => Processor::Effect(Box::new(super::dynamics::Multiband::new(sample_rate as f64))),
        "Band Split" => Processor::Effect(Box::new(super::split::BandSplit::new(sample_rate as f64))),
        _ => return None,
    })
}

/// Where what a note plays at random (noise, unison phases, grains) starts: from where the note
/// falls in the song and its pitch, so every copy of an instrument plays it the same, whatever it
/// played before, and a render as it played live. Never 0, which xorshift would keep.
pub fn note_seed(note: &NoteOn) -> u32 {
    scrambled(note.beat.to_bits() ^ ((note.pitch as u64) << 56))
}

/// A random number that is `h`'s alone, never 0.
pub fn scrambled(h: u64) -> u32 {
    let mut h = h ^ 0x9E37_79B9_7F4A_7C15;
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^= h >> 33;
    h = h.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    h ^= h >> 33;
    (h as u32) | 1
}

/// A straight line from 0 to 1 bent by `c`: e to it times as steep at its start as at its end, a
/// slow start below 0. It is the warping curve of Perrotin and d'Alessandro's Dynamic Pitch Warping,
/// `y = log((e^{2γδ} − 1)(x/δ + 1)/2 + 1)/γ − δ`, put on 0–1 with c = 2γδ.
pub fn bent(u: f64, c: f64) -> f64 {
    if c.abs() < 1e-9 { u } else { (c.exp_m1() * u).ln_1p() / c }
}

/// The next white noise sample from `state`, from -1 to 1.
pub fn white(state: &mut u32) -> f64 {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
    *state as f64 / u32::MAX as f64 * 2.0 - 1.0
}

/// The output's last guard: as it is up to 0.9, then bent smoothly toward 1 rather than cut off there,
/// so what goes over is softened instead of clipped hard. What isn't a number is silence.
pub fn soft_clip(x: f32) -> f32 {
    const KNEE: f32 = 0.9;
    if x.is_nan() {
        return 0.0;
    }
    let a = x.abs();
    if a <= KNEE { x } else { x.signum() * (KNEE + (1.0 - KNEE) * ((a - KNEE) / (1.0 - KNEE)).tanh()) }
}

pub fn db_to_gain(db: f64) -> f64 {
    (db * (std::f64::consts::LN_10 / 20.0)).exp()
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

/// How many times as high `octaves` up is: 2 to that power. By way of `exp`, as `powf` of a 2 ends up in the
/// C library's `exp2`, which is slower on Windows.
pub fn times(octaves: f64) -> f64 {
    (octaves * std::f64::consts::LN_2).exp()
}

pub fn midi_hz(pitch: f64) -> f64 {
    440.0 * times((pitch - 69.0) / 12.0)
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

/// Values on their way to where they are asked to be, through two one-pole stages: what is set in
/// steps (a dragged knob moves sixty times a second, a switch at once) moves without a corner that
/// would buzz or tick. They start where they are first asked to be, and arrive there exactly.
#[derive(Clone, Copy)]
pub(super) struct Eased<const N: usize> {
    /// How much of the way each stage goes in a sample.
    follow: f64,
    /// Where they are, the stage before that, and where they are going (NaN before they are asked).
    at: [f64; N],
    lag: [f64; N],
    to: [f64; N],
}

impl<const N: usize> Eased<N> {
    /// Each stage goes 63% of the way in `seconds`.
    pub(super) fn new(seconds: f64, sample_rate: f64) -> Self {
        Self { follow: 1.0 - (-1.0 / (seconds * sample_rate)).exp(), at: [f64::NAN; N], lag: [f64::NAN; N], to: [f64::NAN; N] }
    }

    /// Asks for them at `to`; whether that is the first they are asked for, where they start.
    pub(super) fn ask(&mut self, to: [f64; N]) -> bool {
        self.to = to;
        let starts = self.at[0].is_nan();
        if starts {
            (self.lag, self.at) = (to, to);
        }
        starts
    }

    /// Moves them a sample on; whether they moved.
    #[inline]
    pub(super) fn step(&mut self) -> bool {
        if self.at == self.to {
            return false;
        }
        for ((at, lag), to) in self.at.iter_mut().zip(&mut self.lag).zip(self.to) {
            *lag += (to - *lag) * self.follow;
            *at += (*lag - *at) * self.follow;
            if (to - *at).abs().max((to - *lag).abs()) < to.abs().max(1e-3) * 1e-9 {
                (*lag, *at) = (to, to);
            }
        }
        true
    }

    #[inline]
    pub(super) fn at(&self) -> [f64; N] {
        self.at
    }

    /// Whether they are at `values` and stay there.
    pub(super) fn rests_at(&self, values: [f64; N]) -> bool {
        self.at == values && self.to == values
    }
}

/// Takes a constant offset off a sound, and with it what is slower than anything to be heard: a
/// first-order highpass.
#[derive(Default, Clone, Copy)]
pub(super) struct DcBlock {
    /// The last sample in, and out.
    last: [f64; 2],
}

impl DcBlock {
    /// What it keeps of its last sample for each to come, for `run`, to cut below `freq`.
    pub(super) fn keep(freq: f64, sample_rate: f64) -> f64 {
        1.0 - TAU * freq / sample_rate
    }

    #[inline]
    pub(super) fn run(&mut self, x: f64, keep: f64) -> f64 {
        let y = x - self.last[0] + keep * self.last[1];
        self.last = [x, y];
        y
    }
}

/// A value gliding to where it is asked to be, a sample at a time.
#[derive(Clone, Copy, Default)]
pub(super) struct Ramp {
    pub(super) at: f64,
    pub(super) step: f64,
}

impl Ramp {
    /// To reach `to` in `samples`, or, with none given, there at once.
    pub(super) fn aim(&mut self, to: f64, samples: Option<usize>) {
        match samples {
            Some(n) => self.step = (to - self.at) / n as f64,
            None => *self = Self { at: to, step: 0.0 },
        }
    }

    pub(super) fn next(&mut self) -> f64 {
        self.at += self.step;
        self.at
    }

    /// The way to `to` over `samples` (or all at once), for a stretch to be worked out by; it is there
    /// itself then.
    pub(super) fn stretch(&mut self, to: f64, samples: Option<usize>) -> Self {
        self.aim(to, samples);
        std::mem::replace(self, Self { at: to, step: 0.0 })
    }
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

    pub(super) fn set(&mut self, b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) {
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

    pub(super) fn highpass_q(&mut self, freq: f64, q: f64, sr: f64) {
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

    /// Turns what is over `freq` up by `db` and what is under it down as much, the more so the further
    /// from it, up to all of it some three octaves away.
    pub(super) fn tilt(&mut self, db: f64, freq: f64, sr: f64) {
        let gain = db_to_gain(db);
        self.analog([0.0, gain, 1.0 / gain], [0.0, 1.0, 1.0], freq, sr);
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

    /// How much of the power of a tone it passes, `cos` the cosine of how far the tone turns in a sample.
    pub(super) fn power(&self, cos: f64) -> f64 {
        let square = |c0: f64, c1: f64, c2: f64| (c0 - c2) * (c0 - c2) + c1 * c1 + 2.0 * cos * (c1 * (c0 + c2) + 2.0 * cos * c0 * c2);
        square(self.b0, self.b1, self.b2) / square(1.0, self.a1, self.a2)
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
/// Peak level of a block, for probes.
pub(crate) fn peak(buf: &Block, len: usize) -> f32 {
    buf.l[..len].iter().chain(&buf.r[..len]).fold(0f32, |m, v| m.max(v.abs()))
}

#[cfg(test)]
mod piece_tests {
    use super::*;

    #[test]
    fn eased_values_start_where_they_are_asked_and_arrive_exactly() {
        for rate in [44100.0, 96000.0] {
            let mut eased = Eased::new(0.002, rate);
            assert!(eased.ask([0.3, -5.0]) && eased.rests_at([0.3, -5.0]) && !eased.step());
            assert!(!eased.ask([0.0, 7.0]));
            let (mut took, mut last, mut fastest) = (0, eased.at()[1], (0.0f64, 0));
            while eased.step() {
                took += 1;
                let step = eased.at()[1] - last;
                last = eased.at()[1];
                assert!(step >= 0.0 && last <= 7.0, "back or past it at sample {took}");
                if step > fastest.0 {
                    fastest = (step, took);
                }
            }
            // It sets off gently: fastest a stage's time in, not at once.
            let ms = |samples: usize| samples as f64 / rate * 1000.0;
            assert!((1.8..2.2).contains(&ms(fastest.1)) && ms(took) < 60.0, "fastest after {:.2} ms, there after {:.1}", ms(fastest.1), ms(took));
            assert!(eased.rests_at([0.0, 7.0]));
        }
    }

    #[test]
    fn an_offset_blocker_cuts_3_db_where_it_is_set() {
        let (mut dc, keep) = (DcBlock::default(), DcBlock::keep(10.0, 48000.0));
        let out: Vec<f64> = (0..96000).map(|i| dc.run(0.5 + (TAU * 10.0 * i as f64 / 48000.0).sin(), keep)).collect();
        let last = &out[48000..];
        let (mean, power) = (last.iter().sum::<f64>() / 48000.0, last.iter().map(|x| x * x).sum::<f64>() / 48000.0);
        assert!(mean.abs() < 1e-6 && (10.0 * (power * 2.0).log10() + 3.01).abs() < 0.02, "{mean} left, {:.3} dB", 10.0 * (power * 2.0).log10());
    }
}

#[cfg(test)]
mod effect_tests {
    use super::*;
    use super::super::dynamics::*;
    use crate::model::{compressor as c, distortion as di, duck, eq, limiter as li, multiband as mb, reverb as r};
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

    /// Every built-in effect that a key makes a difference to says that it takes one, so a sidechain can
    /// be picked for it.
    #[test]
    fn what_listens_to_a_key_can_be_given_one() {
        let mut keyed = Vec::new();
        for name in crate::model::Device::catalog(crate::model::DeviceKind::AudioFx) {
            let play = |key: Option<&dyn Fn(f32) -> f32>| match create(name, RATE) {
                Some(Processor::Effect(mut fx)) => through(&mut *fx, &values(name, &[]), 0.3, sine(300.0, 0.2), key).0,
                _ => Vec::new(),
            };
            if play(None) != play(Some(&|t| (t * 500.0).sin() * (t * 20.0).sin().max(0.0))) {
                keyed.push(*name);
                assert!(crate::model::Device::create(name, crate::model::Uid(1)).unwrap().takes_key(), "{name} listens to a key it can't be given");
            }
        }
        for name in ["Compressor", "Gate", "Ducker", "Dynamic EQ"] {
            assert!(keyed.contains(&name), "{name} takes no notice of its key");
        }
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
            let (l, _) = through(&mut Ducker::new(RATE as f64), &p, 0.6, sine(300.0, 0.5), Some(&key));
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
            let (g, _) = through(&mut Ducker::new(RATE as f64), &values("Ducker", edits), 3.2, |_| (1.0, 1.0), Some(key));
            g.windows(2).filter(|w| w[0] > 0.5 && w[1] <= 0.5).count()
        };
        // Following each half cycle of a low tone, and only what was twice as loud as before, it went
        // down 16, 16, 17, 16, 10 and 10 times, and 5 on the held tone.
        let kick_only = [(duck::KEY_LOW, 40.0), (duck::KEY_HIGH, 200.0)];
        let found: Vec<usize> = [0.1, 0.25, 1.5].iter().flat_map(|decay| [ducks(&[], &kicks(*decay)), ducks(&kick_only, &kicks(*decay))]).collect();
        assert_eq!(found, [8; 6], "short, longer and ringing on, each heard whole and only between 40 and 200 Hz");
        assert_eq!(ducks(&[], &|t| (std::f32::consts::TAU * 40.0 * t).sin() * 0.7), 1, "a held low tone starts once");
    }

    /// Down at once and straight back up.
    const STRAIGHT: [(f64, f32); 2] = [(0.0, 0.0), (1.0, 1.0)];

    /// A Ducker with a curve of straight lines through `points`.
    fn drawn(points: &[(f64, f32)]) -> Ducker {
        let mut ducker = Ducker::new(RATE as f64);
        ducker.follow(&crate::model::Cycle { length: 1.0, points: points.iter().map(|(beat, value)| crate::model::AutomationPoint::new(*beat, *value)).collect() });
        ducker
    }

    #[test]
    fn the_ducker_plays_its_curve_from_each_hit_stretched_over_its_length() {
        use crate::model::{AutomationPoint, AutomationShape, Cycle, automation_from};
        let key = |t: f32| if (0.1..0.105).contains(&t) { 0.8 } else { 0.0 };
        let shaped = |shape: AutomationShape, beat: f64, value: f32| AutomationPoint { shape, tension: 0.2, ..AutomationPoint::new(beat, value) };
        // However long the shape itself is.
        for scale in [1.0, 3.3] {
            let points = vec![AutomationPoint::new(0.0, 0.2), shaped(AutomationShape::Curve, 0.3 * scale, 0.9), shaped(AutomationShape::Sine, 0.6 * scale, 0.4), shaped(AutomationShape::Bezier, scale, 1.0)];
            let mut ducker = Ducker::new(RATE as f64);
            ducker.follow(&Cycle { length: scale, points: points.clone() });
            let (g, _) = through(&mut ducker, &values("Ducker", &[(duck::AMOUNT, 50.0), (duck::LENGTH, 400.0)]), 0.6, |_| (1.0, 1.0), Some(&key));
            let hit = g.iter().position(|g| *g < 0.9999).unwrap();
            // Past the start, and where the wave ends in a step, which take 2.5 ms.
            for i in (130..at(0.4) - 1).filter(|i| !(at(0.24) - 2..at(0.24) + 130).contains(i)) {
                let level = automation_from(&points, (i + 1) as f64 / at(0.4) as f64 * scale).unwrap();
                assert!((g[hit + i] as f64 - (0.5 + 0.5 * level)).abs() < 2e-3, "{i} samples after the hit: {} for {level}", g[hit + i]);
            }
            assert!(g[hit + at(0.4)..].iter().all(|g| *g == 1.0));
        }
        // With no points it leaves the sound alone.
        let (g, _) = through(&mut drawn(&[]), &values("Ducker", &[]), 0.3, |_| (1.0, 1.0), Some(&key));
        assert!(g.iter().all(|g| *g == 1.0));
    }

    #[test]
    fn a_hit_before_the_ducker_is_back_up_takes_it_down_from_where_it_is() {
        let key = |t: f32| if t % 0.1 < 0.005 { (std::f32::consts::TAU * 1000.0 * t).sin() * 0.8 } else { 0.0 };
        let p = values("Ducker", &[(duck::AMOUNT, 100.0), (duck::LENGTH, 500.0)]);
        let (g, _) = through(&mut drawn(&STRAIGHT), &p, 1.0, |_| (1.0, 1.0), Some(&key));
        // It comes back a fifth of the way between hits. Starting each from all the way up, it jumped to
        // 0.89 first, by 0.70 in a millisecond.
        let loudest = g[at(0.103)..].iter().copied().fold(0.0, f32::max);
        let jump = g.windows(48).map(|w| w[47] - w[0]).fold(0.0, f32::max);
        assert!(loudest < 0.22 && jump < 0.01, "up to {loudest:.2}, by {jump:.3} in a millisecond at most");
        // Nor does a curve that starts at the top and takes 30 ms down let it up first.
        let slow = |points: &[(f64, f32)]| through(&mut drawn(points), &p, 1.0, |_| (1.0, 1.0), Some(&key)).0;
        let g = slow(&[(0.0, 1.0), (0.06, 0.0), (1.0, 1.0)]);
        let jump = g.windows(48).map(|w| w[47] - w[0]).fold(0.0, f32::max);
        assert!(g[at(0.14)..].iter().all(|g| *g < 0.2) && jump < 0.01, "by {jump:.3} in a millisecond");
    }

    #[test]
    fn the_ducker_turns_a_low_tone_down_and_back_up_without_a_click() {
        // What is above 1 kHz of a 50 Hz tone ducked at its crest, at its loudest, in dB under the tone: down
        // at once as the curve starts, or in the middle of it, or over 10 ms it is drawn over; let go of at
        // once at the end of 220 ms, and back up along a straight line.
        let click = |points: &[(f64, f32)], from: f32, to: f32| {
            let key = |t: f32| if (0.105..0.11).contains(&t) { 0.8 } else { 0.0 };
            let (l, _) = through(&mut drawn(points), &values("Ducker", &[(duck::AMOUNT, 100.0), (duck::LENGTH, 220.0)]), 0.5, sine(50.0, 1.0), Some(&key));
            let mut high = [Biquad::default(); 2];
            high.iter_mut().for_each(|b| b.highpass(1000.0, RATE as f64));
            let out: Vec<f32> = l.iter().map(|x| high.iter_mut().fold(*x as f64, |v, b| b.run(v, 0)) as f32).collect();
            db(out[at(from)..at(to)].iter().fold(0.0, |m, v| m.max(v.abs())))
        };
        let at_once = click(&STRAIGHT, 0.1, 0.13);
        let stepped = click(&[(0.0, 1.0), (0.05, 1.0), (0.05, 0.0), (1.0, 0.0)], 0.1, 0.13);
        let drawn_out = click(&[(0.0, 1.0), (0.045, 0.0), (1.0, 1.0)], 0.1, 0.13);
        let (let_go, up) = (click(&[(0.0, 0.0), (1.0, 0.0)], 0.31, 0.35), click(&STRAIGHT, 0.31, 0.35));
        assert!([at_once, stepped, drawn_out, let_go].iter().all(|v| *v < -47.0) && up < -60.0, "at once {at_once:.1}, stepped {stepped:.1}, over 10 ms {drawn_out:.1}, let go {let_go:.1}, up {up:.1} dB");
    }

    #[test]
    fn duck_below_turns_only_the_lows_down() {
        let key = |t: f32| if (0.1..0.105).contains(&t) { 0.8 } else { 0.0 };
        let p = values("Ducker", &[(duck::AMOUNT, 100.0), (duck::LENGTH, 500.0), (duck::BELOW, 150.0)]);
        let left = |hz: f32| {
            let input = sine(hz, 0.5);
            let (l, _) = through(&mut drawn(&[(0.0, 0.0), (1.0, 0.0)]), &p, 0.4, &input, Some(&key));
            assert!((0..at(0.1)).all(|i| (l[i] - input(i as f32 / RATE).0).abs() < 1e-6), "at rest {hz} Hz passes as it is");
            db(rms(&l[at(0.2)..at(0.3)])) - db(0.5 / std::f32::consts::SQRT_2)
        };
        let (low, high) = (left(50.0), left(1000.0));
        assert!(low < -18.0 && (left(150.0) + 3.0).abs() < 0.3 && high > -0.1, "50 Hz {low:.1} dB, 1 kHz {high:.2} dB");
    }

    /// Noise between `-top` and `top`, each sample its own by its time and `side`.
    fn hiss(t: f32, side: u64, top: f32) -> f32 {
        (scrambled((t * RATE).round() as u64 * 2 + side) as f32 / u32::MAX as f32 * 2.0 - 1.0) * top
    }

    #[test]
    fn in_ring_mod_the_sound_makes_room_for_its_key_sample_by_sample_and_the_two_stay_within_full_scale() {
        // Loud noise under a key of loud noise, unlike on both sides, as far apart as they come.
        let play = |edits: &[(usize, f32)], loud: f32| {
            let mut e = vec![(duck::MODE, duck::RING as f32), (duck::AMOUNT, 100.0)];
            e.extend_from_slice(edits);
            let (p, mut fx) = (values("Ducker", &e), Ducker::new(RATE as f64));
            let mut frames = Vec::new();
            for block in 0..200u64 {
                let (mut buf, mut key) = (Block::default(), Block::default());
                for i in 0..SLICE {
                    let t = (block * SLICE as u64 + i as u64) as f32 / RATE;
                    (buf.l[i], buf.r[i]) = (hiss(t, 0, 1.0), hiss(t, 1, 1.0));
                    (key.l[i], key.r[i]) = (hiss(t + 1.0, 0, loud), hiss(t + 1.0, 1, loud));
                }
                let input = buf.clone();
                fx.process_with(&ctx(SLICE, block * SLICE as u64, 120.0), &p, &mut buf, Some(&key), &[]);
                frames.extend((0..SLICE).flat_map(|i| [[input.l[i], key.l[i], buf.l[i]], [input.r[i], key.r[i], buf.r[i]]]));
            }
            frames
        };
        let law = |frames: &[[f32; 3]], amount: f32| frames.iter().map(|[x, k, y]| (x * (1.0 - amount * k.abs().min(1.0)) - y).abs()).fold(0.0, f32::max);
        let sum = |frames: &[[f32; 3]]| frames.iter().map(|[_, k, y]| (k + y).abs()).fold(0.0, f32::max);
        let whole = play(&[], 1.0);
        assert!(law(&whole, 1.0) < 1e-6 && sum(&whole) <= 1.0 + 1e-6, "off the law by {:e}, together up to {}", law(&whole, 1.0), sum(&whole));
        assert!(law(&play(&[(duck::AMOUNT, 50.0)], 1.0), 0.5) < 1e-6, "half as far at half the Amount");
        // Past full scale the key leaves no room, and doesn't turn the sound over.
        assert!(law(&play(&[], 2.0), 1.0) < 1e-6);
        // What shapes an envelope, and what a hit has to be over, makes no difference.
        assert_eq!(play(&[(duck::THRESHOLD, 0.0), (duck::LENGTH, 2000.0), (duck::SYNC, 1.0)], 1.0), whole);
        assert!(play(&[], 0.0).iter().all(|[x, _, y]| x == y), "with the key silent it passes to the bit");
    }

    #[test]
    fn looking_ahead_ring_mod_leaves_as_much_room_and_roughens_the_sound_less() {
        let ring = |ahead: usize| values("Ducker", &[(duck::MODE, duck::RING as f32), (duck::AMOUNT, 100.0), (duck::LOOKAHEAD, ahead as f32)]);
        let late = |ahead: usize| crate::model::lookahead::samples(ahead as f32, RATE);
        for ahead in 0..crate::model::lookahead::CHOICES.len() {
            // Noise as loud as it goes, in bursts, under noise as loud: as late as it says, what comes out
            // and the key as late never go past full scale together.
            let burst = |t: f32| (hiss(t + 1.0, 0, if t % 0.1 < 0.03 { 1.0 } else { 0.1 }), hiss(t + 1.0, 1, 1.0));
            let (l, r) = through(&mut Ducker::new(RATE as f64), &ring(ahead), 0.5, |t| (hiss(t, 0, 1.0), hiss(t, 1, 1.0)), Some(&|t| burst(t).0));
            let most = (late(ahead)..l.len()).map(|i| l[i].abs().max(r[i].abs()) + burst((i - late(ahead)) as f32 / RATE).0.abs()).fold(0.0, f32::max);
            assert!(most <= 1.0 + 1e-6, "{ahead}: together up to {most}");
            let (l, _) = through(&mut Ducker::new(RATE as f64), &ring(ahead), 0.1, |t| (hiss(t, 0, 1.0), 0.0), Some(&|_| 0.0));
            assert!((late(ahead)..l.len()).all(|i| l[i] == hiss((i - late(ahead)) as f32 / RATE, 0, 1.0)), "with the key silent it passes to the bit");
            // Nothing keys it: as late as with a key.
            let (l, _) = through(&mut Ducker::new(RATE as f64), &ring(ahead), 0.1, |t| (hiss(t, 0, 1.0), 0.0), None);
            assert!((late(ahead)..l.len()).all(|i| l[i] == hiss((i - late(ahead)) as f32 / RATE, 0, 1.0)));
        }
        // What a key of 80 Hz adds to a tone of 100 Hz above 500 Hz, in dB under what is left of the tone.
        let added = |ahead: usize| {
            let (l, _) = through(&mut Ducker::new(RATE as f64), &ring(ahead), 0.6, sine(100.0, 1.0), Some(&|t| 0.9 * (std::f32::consts::TAU * 80.0 * t).sin()));
            let mut cut = [Biquad::default(); 4];
            cut.iter_mut().for_each(|b| b.highpass(500.0, RATE as f64));
            let high: Vec<f32> = l.iter().map(|x| cut.iter_mut().fold(*x as f64, |v, b| b.run(v, 0)) as f32).collect();
            db(rms(&high[at(0.2)..])) - db(rms(&l[at(0.2)..]))
        };
        let added = [0, 1, 2, 3].map(added);
        assert!(added[0] > -34.0 && added[1] < added[0] - 1.0 && added[2] < -35.0 && added[3] < -80.0, "{added:?}");
    }

    #[test]
    fn the_duckers_key_cuts_and_duck_below_work_in_ring_mod_too() {
        let left = |edits: &[(usize, f32)], hz: f32, key_hz: f32| {
            let mut e = vec![(duck::MODE, duck::RING as f32), (duck::AMOUNT, 100.0)];
            e.extend_from_slice(edits);
            let (l, _) = through(&mut Ducker::new(RATE as f64), &values("Ducker", &e), 0.5, sine(hz, 0.5), Some(&|t| (std::f32::consts::TAU * key_hz * t).sin()));
            db(rms(&l[at(0.2)..])) - db(0.5 / std::f32::consts::SQRT_2)
        };
        // 1 less a sine rectified is 0.476 in the root mean square: 1 - 4/pi + 1/2, its root.
        assert!((left(&[], 1000.0, 50.0) + 6.44).abs() < 0.1, "{:.2}", left(&[], 1000.0, 50.0));
        assert!(left(&[(duck::KEY_HIGH, 200.0)], 1000.0, 5000.0) > -0.1, "a key over the high cut leaves it alone");
        assert!(left(&[(duck::BELOW, 150.0)], 3000.0, 50.0) > -0.1 && left(&[(duck::BELOW, 1000.0)], 60.0, 50.0) < -5.0, "only the lows make room: {:.2} and {:.2}", left(&[(duck::BELOW, 150.0)], 3000.0, 50.0), left(&[(duck::BELOW, 1000.0)], 60.0, 50.0));
    }

    #[test]
    fn the_ducker_goes_from_one_mode_to_the_other_without_a_click() {
        // A steady key holds Ring Mod down by 0.8, and the envelope is long back up: what is above 1 kHz
        // of a 50 Hz tone while it goes over, and back, in dB under the tone. At once it was -5.
        let key = |t: f32| if t > 0.01 { 0.8 } else { 0.0 };
        let mut fx = Ducker::new(RATE as f64);
        let mut high = [Biquad::default(); 2];
        high.iter_mut().for_each(|b| b.highpass(1000.0, RATE as f64));
        let (mut loudest, mut levels) = (0f64, Vec::new());
        for block in 0..(at(1.0) / SLICE) as u64 {
            let time = |i: usize| (block * SLICE as u64 + i as u64) as f32 / RATE;
            let ring = (0.5025..0.7525).contains(&time(0));
            let (mut buf, mut keyed) = (Block::default(), Block::default());
            for i in 0..SLICE {
                (buf.l[i], keyed.l[i]) = (sine(50.0, 1.0)(time(i)).0, key(time(i)));
            }
            let p = values("Ducker", &[(duck::MODE, if ring { 1.0 } else { 0.0 }), (duck::AMOUNT, 100.0)]);
            fx.process_with(&ctx(SLICE, block * SLICE as u64, 120.0), &p, &mut buf, Some(&keyed), &[]);
            for i in 0..SLICE {
                let v = high.iter_mut().fold(buf.l[i] as f64, |v, b| b.run(v, 0)).abs();
                loudest = if time(i) > 0.45 { loudest.max(v) } else { loudest };
            }
            levels.push(peak(&buf, SLICE));
        }
        let most = |from: f32, to: f32| levels[at(from) / SLICE..at(to) / SLICE].iter().copied().fold(0.0, f32::max);
        assert!((most(0.6, 0.7) - 0.2).abs() < 0.01 && most(0.8, 0.9) > 0.99, "it went over and back");
        assert!(db(loudest as f32) < -70.0, "{:.1} dB", db(loudest as f32));
    }

    /// What a Ducker synced to `division` with a `feel` turns down to, sample by sample, after a hit at
    /// 0.1 s, at the tempo `tempo` gives for each moment.
    fn synced_duck(edits: &[(usize, f32)], seconds: f32, tempo: impl Fn(f32) -> f64) -> Vec<f32> {
        let mut e = vec![(duck::SYNC, 1.0), (duck::AMOUNT, 100.0)];
        e.extend_from_slice(edits);
        let (p, mut fx, mut out) = (values("Ducker", &e), drawn(&STRAIGHT), Vec::new());
        for block in 0..(at(seconds) / SLICE) as u64 {
            let (mut buf, mut key) = (Block { l: [1.0; SLICE], r: [1.0; SLICE] }, Block::default());
            for i in 0..SLICE {
                let t = block as usize * SLICE + i;
                key.l[i] = if (at(0.1)..at(0.105)).contains(&t) { 0.8 } else { 0.0 };
            }
            fx.process_with(&ctx(SLICE, block * SLICE as u64, tempo((block * SLICE as u64) as f32 / RATE)), &p, &mut buf, Some(&key), &[]);
            out.extend_from_slice(&buf.l);
        }
        out
    }

    /// How long after the hit it is back up, in seconds.
    fn back_up(gain: &[f32]) -> f64 {
        (gain.iter().rposition(|g| *g < 0.9999).unwrap() + 1 - at(0.1)) as f64 / RATE as f64
    }

    #[test]
    fn a_synced_ducker_is_back_up_on_the_beat_at_any_tempo() {
        for tempo in [60.0, 93.7, 120.0, 174.0, 240.0] {
            for (division, feel, beats) in [(2.0, 0.0, 1.0), (3.0, 0.0, 0.5), (3.0, 1.0, 0.75), (2.0, 2.0, 2.0 / 3.0), (5.0, 0.0, 0.125)] {
                let whole = beats * 60.0 / tempo;
                let gain = synced_duck(&[(duck::DIVISION, division), (duck::FEEL, feel)], 0.2 + whole as f32, |_| tempo);
                let off = (back_up(&gain) - whole) * 1000.0;
                assert!((-0.2..0.05).contains(&off), "{beats} beats at {tempo}: {off:.3} ms off");
                assert!(gain.iter().copied().fold(1.0, f32::min) < 0.15, "and was all the way down");
            }
        }
        // Without Sync the note value makes no difference, and the Length none with it.
        assert_eq!(synced_duck(&[(duck::SYNC, 0.0), (duck::DIVISION, 0.0)], 0.5, |_| 120.0), synced_duck(&[(duck::SYNC, 0.0)], 0.5, |_| 90.0));
        assert_eq!(synced_duck(&[(duck::LENGTH, 1000.0)], 0.5, |_| 120.0), synced_duck(&[], 0.5, |_| 120.0));
    }

    #[test]
    fn a_synced_ducker_keeps_to_the_beat_when_the_tempo_changes_on_its_way() {
        for (before, after) in [(120.0, 60.0), (120.0, 174.0), (90.0, 180.0)] {
            // A quarter of a second after the hit; what of the beat is left is played at the new tempo.
            let change = (at(0.35) / SLICE * SLICE) as f32 / RATE;
            let gone = (change - 0.1) as f64 * before / 60.0;
            let due = (change - 0.1) as f64 + (1.0 - gone) * 60.0 / after;
            let gain = synced_duck(&[], 1.5, |t| if t < change - 1e-4 { before } else { after });
            let off = (back_up(&gain) - due) * 1000.0;
            assert!((-0.6..0.05).contains(&off), "{before} to {after}: {off:.3} ms off");
            let jump = gain[at(0.2)..].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
            assert!(jump < 0.0002, "it goes on from where it was: by {jump} in a sample");
        }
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
