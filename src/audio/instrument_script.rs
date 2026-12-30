//! The Instrument Script: plays the plan a script made of a note (`script::instrument::Plan`). Each note
//! goes through parts of its own, the same an Audio Script is made of (`audio_script::Wiring`) and those
//! only a note has (`sources`), a stretch of samples at a time; all of them together then go through
//! what is done after. Which note has which voice is as in the other instruments (`voices::Keys`).
//!
//! Where a note's parts make overtones there is no room for, they run faster than the output, and are
//! brought down after; the device is as late as that takes, and what is done after.
//!
//! A script changed by its numbers alone goes on as it was. Before another one, what sounds is played to
//! its end by the one that began it, while new notes are the new one's.

use std::sync::Arc;

use super::audio_script::{FADE, FALLS, Here, MOST_TURNS, RINGS, SECTIONS, Voicing, Wiring, held};
use super::draw::Draw;
use super::heard::Film;
use super::sampler::Set;
use super::dsp::{Biquad, Block, Context, Expression, Glides, Instrument, NoteOn, Processor, Route, Routes, SLICE, note_seed, scrambled};
use super::oversample::{Decimator, FASTEST};
use super::snapshot::DelayLine;
use super::voices::{self, EnvShape, Envelope, Keys, LEAST_RELEASE, Note, STEAL_FADE, STRETCH, Took, ms, pan_gains};
use crate::audio_data::AudioBuffer;
use crate::model::Bars;
use crate::script::instrument::{Plan, Rises};
use crate::script::sound;
use crate::script::value::{At, Played, Song, Value};
use crate::script::{Language, Made};

/// Room for voices taken by new notes to fade out in.
const SPARE: usize = 4;
/// The most parameters notes' expressions move.
const ROUTES: usize = 64;
/// How loud a note as loud as can be is: so that a chord fits.
const LOUD: f64 = 0.25;
/// Below this a note, or what is done after, is silent, and how long it is before a note is over and
/// before what is done after rests: longer than its longest echo, in seconds.
const SILENT: f32 = 1e-5;
const OVER: f64 = 0.06;
const RESTS: f64 = sound::LONGEST + 1.0;
/// Below this what comes out is taken away: waves that move one another stand off the middle.
const LOWEST: f64 = 8.0;
/// How many scripts before this one still play what was begun with them.
const LEAVING: usize = 2;
/// The longest a stage of an envelope or a glide takes, in milliseconds.
const LONGEST: f64 = 60_000.0;

fn plan(made: &Made) -> Option<&Plan> {
    made.as_ref().ok()?.instrument()
}

/// A note, and the parts it goes through.
struct Voice {
    note: Note,
    wiring: Wiring,
    envelopes: Vec<Envelope>,
    levels: Vec<f64>,
    turns: Vec<f64>,
    draw: Draw,
    /// What it is to begin with, by what luck and whether from where it is.
    due: Option<(u32, bool)>,
    /// The output frame it was struck at.
    began: u64,
    /// How many samples it has been silent.
    quiet: usize,
}

impl voices::Voice for Voice {
    fn note(&self) -> &Note {
        &self.note
    }

    fn note_mut(&mut self) -> &mut Note {
        &mut self.note
    }
}

/// A stretch of samples, for every voice alike.
struct Stretch<'a> {
    /// Output samples in it, and how it is counted at the rate the voices run at.
    n: usize,
    sr: f64,
    fast: Context,
    faster: usize,
    bars: &'a Bars,
    set: Option<&'a Set>,
    knobs: &'a [f32],
}

impl Voice {
    fn new(plan: &Plan, fast: f64) -> Self {
        Self { note: Note::default(), wiring: Wiring::new(&plan.voice, fast), envelopes: vec![Envelope::default(); plan.envelopes.len()], levels: vec![0.0; plan.envelopes.len()], turns: vec![0.0; plan.voice.turns.len()], draw: Draw::new(0), due: None, began: 0, quiet: 0 }
    }

    /// Starts what its note begins with: all of it anew, or `again` from where it is.
    fn start(&mut self, plan: &Plan, seed: u32, again: bool, fast: f64) {
        if !again {
            self.envelopes.fill(Envelope::default());
            self.turns.fill(0.0);
            self.draw = Draw::new(seed);
        }
        self.levels.iter_mut().zip(&self.envelopes).for_each(|(level, envelope)| *level = envelope.level());
        self.envelopes.iter_mut().for_each(Envelope::start);
        self.quiet = 0;
        self.wiring.start(&plan.voice, seed, again, fast);
    }

    /// A stretch of it, added to `mix`.
    fn play(&mut self, plan: &Plan, stretch: &Stretch, mix: [&mut [f64]; 2]) {
        let Stretch { n, sr, ref fast, faster, bars, set, knobs } = *stretch;
        if let Some((seed, again)) = self.due.take() {
            self.start(plan, seed, again, fast.sample_rate as f64);
            self.began = fast.frame;
        }
        self.wiring.knobs.copy_from_slice(knobs);
        let song = Song { bars, tempo: fast.tempo };
        let place = fast.swing.written(fast.beat + fast.len as f64 * fast.beats_per_sample);
        let [bend, pressure, slide, pan] = self.note.expressed;
        let (velocity, pressure, slide, draw) = (self.note.velocity, pressure.clamp(0.0, 1.0), (0.5 + slide).clamp(0.0, 1.0), self.draw);
        let number = |value: &Value, key: f64, levels: &[f64], turns: &[f64]| {
            let played = Played { key, pressure, slide, envelopes: levels };
            value.at(&At { knobs, song, place, drawn: 0.0, pitch: 60, velocity, draw, heard: &[], turns, played })
        };
        self.note.slide(number(&plan.glide, self.note.target, &[], &[]).clamp(0.0, LONGEST), n, sr);
        let key = self.note.pitch + bend;
        for (i, rises) in plan.envelopes.iter().enumerate() {
            let shape = shape(rises, sr, |value| number(value, key, &self.levels, &self.turns));
            let envelope = &mut self.envelopes[i];
            if self.note.releasing {
                envelope.release();
            }
            self.levels[i] = envelope.advance(&shape, n as f64);
        }
        for i in 0..self.turns.len() {
            let hz = number(&plan.voice.turns[i], key, &self.levels, &self.turns).clamp(0.0, MOST_TURNS);
            self.turns[i] = (self.turns[i] + hz * n as f64 / sr).fract();
        }
        let voicing = Voicing { played: Played { key, pressure, slide, envelopes: &self.levels }, velocity, draw, turns: &self.turns, faster, held: !self.note.releasing, set };
        let out = self.wiring.run(&plan.voice, &Here { ctx: fast, bars, late: 0, input: &Block::default(), key: None, voice: Some(voicing) });
        let was = self.note.fade;
        if self.note.stolen {
            self.note.fade = (was - n as f64 / (STEAL_FADE * sr)).max(0.0);
        }
        let (from, to) = if self.note.stolen { (was, self.note.fade) } else { (1.0, 1.0) };
        let (left, right) = pan_gains(pan);
        let [l, r] = mix;
        let mut loudest = 0f32;
        for k in 0..fast.len {
            let gain = LOUD * (from + (to - from) * (k + 1) as f64 / fast.len as f64);
            l[k] += out.l[k] as f64 * left * gain;
            r[k] += out.r[k] as f64 * right * gain;
            loudest = loudest.max(out.l[k].abs()).max(out.r[k].abs());
        }
        self.quiet = if loudest < SILENT { self.quiet + n } else { 0 };
        self.note.begun = true;
        // One that still rises, or is only down for now, isn't over.
        let ended = plan.ends.iter().all(|e| self.levels[*e] < 1e-6 && (self.envelopes[*e].over() || self.envelopes[*e].stays()));
        if (self.note.stolen && self.note.fade <= 0.0) || (ended && self.quiet as f64 > OVER * sr && !self.wiring.reads(&plan.bare)) {
            self.note.active = false;
            self.wiring.rest();
        }
    }
}

/// What an envelope is by now, each of its numbers by `now`.
fn shape(rises: &Rises, sr: f64, now: impl Fn(&Value) -> f64) -> EnvShape {
    let time = |value: &Value, least: f64| ms(now(value).clamp(least, LONGEST), sr);
    EnvShape::new(time(&rises.attack, 0.0), time(&rises.hold, 0.0), time(&rises.decay, 0.0), now(&rises.sustain).clamp(0.0, 1.0), time(&rises.release, LEAST_RELEASE), now(&rises.curve).clamp(-1.0, 1.0), rises.repeats)
}

/// A script at work: its voices, and what is done to them after.
struct Playing {
    made: Arc<Made>,
    voices: Vec<Voice>,
    keys: Keys,
    after: Option<Wiring>,
    /// Holds what comes out back where it would be sooner than the notes.
    line: DelayLine,
    decimator: Decimator,
    middle: Biquad,
    /// The samples it reads.
    set: Option<Arc<Set>>,
    /// Its knobs as they were last, which they stay once another script plays.
    knobs: Vec<f32>,
    /// How many samples neither a voice nor what is done after has been heard.
    quiet: usize,
    /// How many samples it still has, once another script plays, and over how many it goes at their end.
    leaves: usize,
    falls: usize,
}

impl Playing {
    fn new(made: Arc<Made>, rate: f64) -> Self {
        let plan = plan(&made);
        let fast = plan.map_or(rate, |p| if p.folds { rate * FASTEST as f64 } else { rate });
        // As the rate the voices run at is a setting, their lines have room for the fastest.
        let voices = plan.map_or(Vec::new(), |p| (0..p.voices + SPARE).map(|_| Voice::new(p, fast)).collect());
        let after = plan.and_then(|p| p.after.as_ref()).map(|a| (Wiring::new(a, rate), a));
        let line = after.as_ref().map_or(DelayLine::default(), |(wiring, plan)| held(-wiring.gives(plan)));
        let mut middle = Biquad::default();
        middle.highpass(LOWEST, rate);
        Self { voices, keys: Keys::default(), after: after.map(|a| a.0), line, decimator: Decimator::default(), middle, set: None, knobs: plan.map_or(Vec::new(), |p| vec![0.0; p.knobs.len()]), quiet: usize::MAX, leaves: usize::MAX, falls: 1, made }
    }

    fn sounds(&self) -> bool {
        self.voices.iter().any(|v| v.note.active)
    }

    fn note_on(&mut self, note: NoteOn, knobs: &[f32]) {
        let Some(plan) = plan(&self.made) else { return };
        if note.is_off() {
            self.keys.release(&mut self.voices, note, plan.play, false);
            return;
        }
        static BARS: std::sync::LazyLock<Bars> = std::sync::LazyLock::new(|| Bars::new(&[]));
        let glide = plan.glide.at(&At { knobs, song: Song { bars: &BARS, tempo: 120.0 }, place: 0.0, drawn: 0.0, pitch: 60, velocity: 0.0, draw: Draw::new(0), heard: &[], turns: &[], played: Played::default() });
        let (i, again) = match self.keys.start(&mut self.voices, plan.voices, plan.play, glide > 0.5, note.pitch, note.pitch, note, false) {
            Took::Slid(_) => return,
            Took::Again(i) => (i, true),
            Took::Free(i) => (i, false),
        };
        // A key's note falls nowhere in the song: what it leaves to chance goes by how many there were.
        let v = &mut self.voices[i];
        let count = if note.beat.is_finite() { 0 } else { v.note.age };
        v.due = Some((scrambled((note_seed(&note) as u64) << 32 ^ count), again));
    }

    /// A block of it, added to `out`, with its knobs at `knobs` and its notes' expressions doing what
    /// `routes` say.
    fn render(&mut self, ctx: &Context, knobs: Option<&super::dsp::Glide>, routes: &Routes, bars: &Bars, out: &mut Block) {
        let Some(plan) = plan(&self.made) else { return };
        let sr = ctx.sample_rate as f64;
        let sounding = self.voices.iter().any(|v| v.note.active);
        if self.leaves == 0 || (!sounding && self.quiet as f64 > RESTS * sr) {
            return;
        }
        let faster = if plan.folds { ctx.oversample.clamp(1, FASTEST) } else { 1 };
        let mut fast = [[0f64; SLICE * FASTEST]; 2];
        let everywhere = self.keys.everywhere();
        let mut own = [0f32; MOST_KNOBS];
        let count = self.knobs.len().min(MOST_KNOBS);
        let mut i = 0;
        while sounding && i < ctx.len {
            let left = ctx.len - i;
            let n = left.min(STRETCH);
            // Where the knobs are by the end of this stretch.
            if let Some(knobs) = knobs {
                self.knobs.iter_mut().enumerate().for_each(|(k, now)| *now = knobs.at(k, i + n - 1, 0.0) as f32);
            }
            let beat = ctx.beat + i as f64 * ctx.beats_per_sample;
            let ctx = Context { sample_rate: ctx.sample_rate * faster as f32, beat, beats_per_sample: ctx.beats_per_sample / faster as f64, len: n * faster, ..*ctx };
            let span = i * faster..(i + n) * faster;
            for v in self.voices.iter_mut().filter(|v| v.note.active) {
                // The note's expression comes a block at a time: evenly over it, to where it is now.
                v.note.follow(&everywhere, if v.note.begun { n as f64 / left as f64 } else { 1.0 });
                if beat >= v.note.end {
                    v.note.releasing = true;
                }
                let shift = routes.note(v.note.expressed[1], v.note.expressed[2] * 2.0, v.note.expressed[0]);
                let knobs = if shift.moved() {
                    own[..count].iter_mut().enumerate().for_each(|(k, own)| *own = shift.value(k, self.knobs[k] as f64) as f32);
                    &own[..count]
                } else {
                    &self.knobs[..count]
                };
                let [l, r] = &mut fast;
                v.play(plan, &Stretch { n, sr, fast: ctx, faster, bars, set: self.set.as_deref(), knobs }, [&mut l[span.clone()], &mut r[span.clone()]]);
            }
            i += n;
        }
        let late = plan.voices_late() as i64;
        let mut mix = [[0f64; SLICE]; 2];
        let [l, r] = &mut mix;
        if plan.folds {
            self.decimator.set(faster);
            let m = ctx.len * faster;
            self.decimator.run([&fast[0][..m], &fast[1][..m]], [&mut l[..ctx.len], &mut r[..ctx.len]]);
        } else {
            l.copy_from_slice(&fast[0][..SLICE]);
            r.copy_from_slice(&fast[1][..SLICE]);
        }
        let mut block = Block::default();
        for (side, (into, mix)) in [&mut block.l, &mut block.r].into_iter().zip(&mix).enumerate() {
            for (into, x) in into.iter_mut().zip(&mix[..ctx.len]) {
                *into = self.middle.run(*x, side) as f32;
            }
        }
        if let (Some(after), Some(plan)) = (&mut self.after, &plan.after) {
            after.knobs.copy_from_slice(&self.knobs);
            block = after.run(plan, &Here { ctx, bars, late, input: &block, key: None, voice: None }).clone();
            self.line.process(&mut block, ctx.len);
        }
        let mut loudest = 0f32;
        for k in 0..ctx.len {
            let left = ((self.leaves.saturating_sub(k)) as f32 / self.falls as f32).min(1.0);
            out.l[k] += block.l[k] * left;
            out.r[k] += block.r[k] * left;
            loudest = loudest.max(block.l[k].abs()).max(block.r[k].abs());
        }
        self.quiet = if sounding || loudest > SILENT { 0 } else { self.quiet.saturating_add(ctx.len) };
        // One that leaves plays its notes to their end, and what is done after rings out.
        if self.leaves != usize::MAX {
            let ringing = (RINGS * sr) as usize;
            self.leaves = if sounding && self.leaves == ringing { ringing } else { self.leaves.saturating_sub(ctx.len) };
        }
    }

    /// Has it end what it plays, as another script plays from now on.
    fn leave(&mut self, rate: f64) {
        (self.leaves, self.falls) = ((RINGS * rate) as usize, (FALLS * rate) as usize);
    }

    /// Has it go at once.
    fn go(&mut self, rate: f64) {
        let fade = (FADE * rate) as usize;
        (self.leaves, self.falls) = (self.leaves.min(fade), fade);
    }
}

/// The most knobs a script has.
const MOST_KNOBS: usize = 32;

/// The device.
pub struct InstrumentScript {
    rate: f64,
    now: Option<Box<Playing>>,
    /// The scripts there were before, the last one first, as long as they are heard.
    leaving: [Option<Box<Playing>>; LEAVING],
    glides: Glides,
    routes: Vec<Route>,
    bars: Bars,
}

impl InstrumentScript {
    /// One that plays what came of a script, or nothing where that is nothing.
    pub fn new(made: Arc<Made>, rate: f64) -> Self {
        // Made here, not while playing.
        super::synth::tables();
        super::modal::prepare();
        Self { rate, now: Some(Box::new(Playing::new(made, rate))), leaving: Default::default(), glides: Glides::new(), routes: Vec::with_capacity(ROUTES), bars: Bars::with_room(SECTIONS) }
    }

    fn all(&mut self) -> impl Iterator<Item = &mut Playing> {
        self.now.iter_mut().chain(self.leaving.iter_mut().flatten()).map(|p| &mut **p)
    }
}

impl Instrument for InstrumentScript {
    fn note_on(&mut self, note: NoteOn, params: &[f32]) {
        // Those before play no new ones, but may have begun the one that ends.
        self.all().take(if note.is_off() { 1 + LEAVING } else { 1 }).for_each(|p| p.note_on(note, params));
    }

    fn express(&mut self, routes: &[Route]) {
        self.routes.clear();
        self.routes.extend(routes.iter().take(ROUTES));
    }

    fn follow_bars(&mut self, bars: &Bars) {
        self.bars.copy(bars);
    }

    fn rests(&self, _ctx: &Context, _params: &[f32]) -> Option<super::rest::After> {
        let mut all = self.now.iter().chain(self.leaving.iter().flatten());
        (!all.any(|p| p.sounds())).then_some(super::rest::After { fed: RESTS, heard: RESTS })
    }


    fn follow_zones(&mut self, set: &Arc<Set>) {
        let Some(now) = self.now.as_mut().filter(|now| now.set.as_ref().is_none_or(|s| !Arc::ptr_eq(s, set))) else { return };
        now.voices.iter_mut().filter(|v| v.note.active).for_each(|v| v.wiring.follow(set));
        now.set = Some(set.clone());
    }

    /// Of the notes that play one, the last one's.
    fn film(&self, _films: &[bool]) -> Option<Film> {
        let sounding = self.now.iter().flat_map(|now| &now.voices).filter(|v| v.note.active && !v.note.stolen);
        sounding.filter_map(|v| v.wiring.film().map(|(sample, at)| (v.note.age, Film { sample, struck: v.began, at }))).max_by_key(|(age, _)| *age).map(|(_, film)| film)
    }

    fn expression(&mut self, e: Expression) {
        self.all().for_each(|p| p.keys.express(&mut p.voices, e));
    }

    fn release_all(&mut self) {
        self.all().for_each(|p| p.keys.release_all(&mut p.voices));
    }

    fn release_timed(&mut self) {
        self.all().for_each(|p| p.keys.release_timed(&mut p.voices));
    }

    fn kill_all(&mut self) {
        self.all().for_each(|p| p.keys.kill_all(&mut p.voices));
    }

    fn render(&mut self, ctx: &Context, params: &[f32], _samples: &[Option<Arc<AudioBuffer>>], out: &mut Block) {
        let knobs = self.glides.begin(params, ctx.len);
        let routes = Routes::new(&self.routes);
        if let Some(now) = &mut self.now {
            now.render(ctx, Some(&knobs), &routes, &self.bars, out);
            if let Some(set) = &now.set {
                set.show(now.voices.iter().filter(|v| v.note.active && !v.note.stolen).flat_map(|v| {
                    v.wiring.places().map(|(zone, at)| (zone, v.note.root, at))
                }));
            }
        }
        for before in self.leaving.iter_mut().flatten() {
            before.render(ctx, None, &Routes::new(&[]), &self.bars, out);
        }
    }

    fn take_over(&mut self, before: &mut dyn Instrument) {
        let Some(before) = before.instrument_script().filter(|b| b.rate == self.rate) else { return };
        std::mem::swap(&mut self.leaving, &mut before.leaving);
        let (Some(was), Some(now)) = (&mut before.now, &mut self.now) else { return };
        if plan(&was.made).zip(plan(&now.made)).is_some_and(|(a, b)| a.same(b)) {
            // All of it but the script itself, and how many knobs that has.
            std::mem::swap(was, now);
            std::mem::swap(&mut was.made, &mut now.made);
            std::mem::swap(&mut was.knobs, &mut now.knobs);
            if let (Some(was), Some(now)) = (&mut was.after, &mut now.after) {
                std::mem::swap(&mut was.knobs, &mut now.knobs);
            }
            was.voices.iter_mut().zip(&mut now.voices).for_each(|(was, now)| std::mem::swap(&mut was.wiring.knobs, &mut now.wiring.knobs));
        } else if was.sounds() || (was.quiet as f64) < RESTS * self.rate {
            // It leaves, and the one that left longest ago is let go of where all of `before` is.
            was.leave(self.rate);
            self.leaving.iter_mut().flatten().for_each(|p| p.go(self.rate));
            self.leaving.rotate_right(1);
            before.leaving[0] = std::mem::replace(&mut self.leaving[0], before.now.take());
        }
    }

    fn instrument_script(&mut self) -> Option<&mut InstrumentScript> {
        Some(self)
    }
}

/// The processor of an Instrument Script that plays `script`.
pub fn processor(script: &Arc<str>, rate: f32) -> Processor {
    Processor::Instrument(Box::new(InstrumentScript::new(Language::Instrument.make(script), rate as f64)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::measure::{db, folded, rms, roughest};
    use crate::model::Groove;

    const RATE: f64 = 48000.0;

    fn made(script: &str) -> Arc<Made> {
        let made = Language::Instrument.make(&script.into());
        assert!(made.is_ok(), "{script}: {made:#?}");
        made
    }

    fn device(script: &str) -> InstrumentScript {
        InstrumentScript::new(made(script), RATE)
    }

    /// One whose notes sound like `voice`.
    fn note(voice: &str) -> String {
        format!("return instrument {{ voice = function(note) return {voice} end }}")
    }

    fn on(key: u8) -> NoteOn {
        NoteOn::held(key, 1.0)
    }

    /// `synth` from `from` samples into a song at 120 beats a minute, with `notes` at theirs, up to `to`.
    fn play_on(synth: &mut InstrumentScript, notes: &[(usize, NoteOn)], knobs: &[f32], from: usize, to: usize) -> Vec<[f32; 2]> {
        let beats = 2.0 / RATE;
        synth.follow_bars(&Bars::new(&[]));
        let (mut out, mut at) = (Vec::new(), from);
        while at < to {
            notes.iter().filter(|n| n.0 == at).for_each(|n| synth.note_on(n.1, knobs));
            let next = notes.iter().map(|n| n.0).filter(|n| *n > at).min().unwrap_or(to).min(to).min((at / SLICE + 1) * SLICE);
            let ctx = Context { sample_rate: RATE as f32, beat: at as f64 * beats, position: at as f64 * beats, beats_per_sample: beats, behind: 0.0, len: next - at, tempo: 120.0, playing: true, frame: at as u64, scale: 0, swing: Groove::default(), oversample: 2 };
            let mut block = Block::default();
            synth.render(&ctx, knobs, &[], &mut block);
            out.extend((0..ctx.len).map(|i| [block.l[i], block.r[i]]));
            at = next;
        }
        out
    }

    fn play(script: &str, notes: &[(usize, NoteOn)], len: usize) -> Vec<[f32; 2]> {
        play_on(&mut device(script), notes, &[], 0, len)
    }

    fn left(x: &[[f32; 2]]) -> Vec<f32> {
        x.iter().map(|x| x[0]).collect()
    }

    /// The pitch of `x` in Hz, near `hz`: how fast a tone there turns against it.
    fn pitch(x: &[f32], hz: f64) -> f64 {
        let turned = |part: &[f32], first: usize| {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, x) in part.iter().enumerate() {
                let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / part.len() as f64).cos();
                let (sin, cos) = (std::f64::consts::TAU * hz * (first + i) as f64 / RATE).sin_cos();
                (re, im) = (re + *x as f64 * w * cos, im - *x as f64 * w * sin);
            }
            im.atan2(re)
        };
        let half = x.len() / 2;
        let turn = (turned(&x[half..], half) - turned(&x[..half], 0)) / std::f64::consts::TAU;
        hz + (turn - turn.round()) * RATE / half as f64
    }

    const WAVES: [&str; 8] = [
        "sine { pitch = note.pitch }",
        "triangle { pitch = note.pitch }",
        "saw { pitch = note.pitch }",
        "square { pitch = note.pitch }",
        "square { pitch = note.pitch, width = 0.1 }",
        "wavetable { table = Wavetable.Harmonic, pitch = note.pitch, position = 0.5 }",
        "sine { pitch = note.pitch, fm = sine { pitch = note.pitch:partial(2) }, depth = 2 }",
        "sine { pitch = note.pitch, feedback = 0.6 }",
    ];

    #[test]
    fn everything_sounds_at_the_note_played() {
        let ringing = ["pluck { pitch = note.pitch, decay = 20 }", "pluck { pitch = note.pitch, decay = 20, damping = 0, stiffness = 0.4 }", "struck { pitch = note.pitch, decay = 10 }", "struck { shape = Struck.Skin, pitch = note.pitch, decay = 10 }"];
        for voice in WAVES.iter().map(|w| format!("{w}:amp {{}}")).chain(ringing.map(String::from)) {
            for key in [36, 60, 84, 96] {
                let out = left(&play(&note(&voice), &[(0, on(key))], 24000));
                let hz = super::super::dsp::midi_hz(key as f64);
                let cents = 1200.0 * (pitch(&out[8000..16192], hz) / hz).log2();
                assert!(cents.abs() < 3.0, "{voice} at {key}: {cents:.2} cents off");
                let loud = rms(&out[1000..9000]);
                assert!((0.004..0.3).contains(&loud), "{voice} at {key}: {:.1} dB", db(loud * loud));
            }
        }
    }

    #[test]
    fn waves_have_nothing_in_them_that_folded_back() {
        let mut worst = f64::MIN;
        for (wave, most) in WAVES.iter().zip([-80.0, -80.0, -80.0, -80.0, -80.0, -80.0, -45.0, -45.0]) {
            for key in [60, 91, 103] {
                let out = left(&play(&note(&format!("{wave}:amp {{}}")), &[(0, on(key))], 24000));
                let off = db(folded(&out, super::super::dsp::midi_hz(key as f64) as f32, RATE as f32));
                println!("{wave} at {key}: {off:.1} dB");
                worst = worst.max(off - most);
            }
        }
        assert!(worst < 0.0, "{worst:.1} dB more than there may be");
    }

    #[test]
    fn a_note_is_over_once_nothing_is_heard_of_it() {
        for (voice, let_go) in [
            ("saw { pitch = note.pitch }:amp { release = 50 }", true),
            ("saw { pitch = note.pitch }:amp { decay = 100 }", false),
            ("struck { pitch = note.pitch, decay = 0.2 }", false),
            ("pluck { pitch = note.pitch, decay = 0.2 }", false),
            ("saw { pitch = note.pitch }:amp { release = 50 }:comb { cutoff = 300, resonance = 0.5 }", true),
        ] {
            let mut synth = device(&note(voice));
            let off = if let_go { 12000 } else { 90000 };
            let out = play_on(&mut synth, &[(0, on(60)), (off, NoteOn::off(60))], &[], 0, 48000);
            assert!(rms(&left(&out[1000..4000])) > 1e-3 && !synth.now.as_ref().unwrap().sounds(), "{voice}");
        }
        // One that comes up slowly isn't over before it did, nor one between two of its swells.
        for voice in ["saw { pitch = note.pitch }:amp { attack = 2000, curve = 1 }", "saw { pitch = note.pitch }:amp { attack = 300, decay = 200, curve = 1, repeats = true }"] {
            let mut synth = device(&note(voice));
            play_on(&mut synth, &[(0, on(60))], &[], 0, 96000);
            assert!(synth.now.as_ref().unwrap().sounds(), "{voice}");
        }
        // And without one to do so it is no script.
        for voice in ["saw { pitch = note.pitch }", "mix { noise(), struck { pitch = note.pitch } }", "pluck { pitch = note.pitch, driven = noise() }"] {
            let wrong = Language::Instrument.make(&note(voice).as_str().into());
            assert!(wrong.as_ref().as_ref().is_err_and(|p| p[0].text.contains("never end")), "{voice}: {wrong:?}");
        }
    }

    /// Notes as late as the device says: the same sound a way that takes time and one that takes none, one
    /// held back by as much as they differ, leaves nothing.
    #[test]
    fn it_is_as_late_as_it_says() {
        let plain = "sine { pitch = note.pitch }:amp { attack = 5 }";
        let after = |after: &str| format!("return instrument {{ voice = function(note) return {plain} end, after = function(sound) return {after} end }}");
        // A ladder a note doesn't reach, and a square that isn't there, have the voices run faster.
        let folding = note(&format!("mix {{ {plain}, square {{ pitch = note.pitch }}:amp {{ by = 0 }} }}"));
        let late = |script: &str| made(script).as_ref().as_ref().unwrap().latency(RATE as f32) as usize;
        let notes = [(500, on(69))];
        let bare = play(&note(plain), &notes, 40000);
        assert_eq!(late(&note(plain)), 0);
        for script in [folding, after("sound:limit { gain = 0 }"), after("sound:pitch { by = 0 }"), after("mix { sound:level(0.5), sound:limit {}:level(0.5) }")] {
            let (says, out) = (late(&script), play(&script, &notes, 40000));
            assert!(says > 0);
            let whole = rms(&left(&bare[12000..20000]));
            let rest: Vec<f32> = (12000..20000).map(|i| out[i + says][0] - bare[i][0]).collect();
            assert!(rms(&rest) < whole * 0.02, "{script}: {:.1} dB", 2.0 * db(rms(&rest) / whole));
        }
    }

    #[test]
    fn a_harder_note_is_louder_and_one_let_go_dies_away() {
        let script = note("saw { pitch = note.pitch }:amp { sustain = 0.5, decay = 50, release = 100 }");
        let at = |velocity: f32| left(&play(&script, &[(0, NoteOn::held(60, velocity)), (24000, NoteOn::off(60))], 36000));
        let (soft, hard) = (at(0.25), at(1.0));
        assert!((rms(&hard[12000..20000]) / rms(&soft[12000..20000]) - 4.0).abs() < 0.05);
        assert!(rms(&hard[30000..]) < 1e-5);
        assert!(roughest(&hard[24000..30000]) <= roughest(&hard[12000..24000]) * 1.05, "no click as it goes");
    }

    #[test]
    fn notes_share_the_voices_as_they_are_told() {
        let script = |play: &str| format!("return instrument {{ voices = 2, glide = 200, play = Playing.{play}, voice = function(note) return sine {{ pitch = note.pitch }}:amp {{ release = 20 }} end }}");
        let sounding = |synth: &InstrumentScript| synth.now.as_ref().unwrap().voices.iter().filter(|v| v.note.active).count();
        let mut poly = device(&script("Poly"));
        play_on(&mut poly, &[(0, on(60)), (100, on(64)), (200, on(67))], &[], 0, 4800);
        assert_eq!(sounding(&poly), 2, "the first is taken for the third");
        for mode in ["Mono", "Legato"] {
            let mut synth = device(&script(mode));
            let hz = |key: f64| super::super::dsp::midi_hz(key);
            let out = left(&play_on(&mut synth, &[(0, on(60)), (24000, on(72)), (60000, NoteOn::off(72))], &[], 0, 96000));
            assert_eq!(sounding(&synth), 1);
            let now = pitch(&out[24600..25624], 300.0);
            assert!(now > hz(60.0) * 1.02 && now < hz(71.0), "{mode} is on its way: {now}");
            assert!((pitch(&out[44000..52192], hz(72.0)) / hz(72.0) - 1.0).abs() < 1e-3);
            assert!((pitch(&out[80000..88192], hz(60.0)) / hz(60.0) - 1.0).abs() < 1e-3, "back to the one still held");
        }
    }

    #[test]
    fn what_a_note_is_played_with_moves_it() {
        let bent = |kind, value| {
            let mut synth = device(&note("sine { pitch = note.pitch }:level(note.pressure + note.slide):amp {}"));
            synth.note_on(NoteOn::held(69, 1.0).on_channel(3), &[]);
            synth.expression(Expression { channel: 3, kind, value });
            left(&play_on(&mut synth, &[], &[], 0, 24000))
        };
        use crate::audio::dsp::ExpressionKind::{Pitch, Pressure, Timbre};
        assert!((pitch(&bent(Pitch, 12.0)[8000..16192], 880.0) - 880.0).abs() < 0.5);
        let loud = |x: &[f32]| rms(&x[8000..16000]);
        let still = loud(&bent(Pitch, 0.0));
        assert!((loud(&bent(Pressure, 1.0)) / still - 3.0).abs() < 0.02 && (loud(&bent(Timbre, 1.0)) / still - 2.0).abs() < 0.02);
        // What is left to chance is another for each note, and the same each time the song plays.
        let script = note("sine { pitch = note.pitch }:level(note:random(0, 1)):amp { release = 5 }");
        let struck = |beat: f64, at: usize| (at, NoteOn { pitch: 60, velocity: 1.0, beat, end: beat + 0.4, channel: 0 });
        let notes: Vec<_> = (0..6).map(|k| struck(k as f64 * 0.5, k * 12000)).collect();
        let louds = |_: usize| (0..6).map(|k| rms(&left(&play(&script, &notes, 72000))[k * 12000 + 2000..k * 12000 + 8000])).collect::<Vec<_>>();
        let once = louds(0);
        assert_eq!(once, louds(1));
        assert!(once.windows(2).all(|w| (w[0] - w[1]).abs() > 1e-3), "{once:?}");
    }

    #[test]
    fn another_script_plays_what_comes_next_while_what_sounds_goes_on() {
        let one = note("sine { pitch = note.pitch }:amp { release = 50 }");
        let (louder, other) = (note("sine { pitch = note.pitch }:amp { release = 60 }"), note("sine { pitch = note.pitch }:gain(-6):amp { release = 50 }"));
        for (next, same) in [(&louder, true), (&other, false)] {
            let mut before = device(&one);
            let mut out = play_on(&mut before, &[(0, on(69))], &[], 0, 12000);
            let mut after = device(next);
            after.take_over(&mut before);
            assert_eq!(after.leaving.iter().flatten().count(), !same as usize);
            out.extend(play_on(&mut after, &[(12100, on(81)), (24000, NoteOn::off(69)), (24000, NoteOn::off(81))], &[], 12000, 48000));
            let out = left(&out);
            let whole = play_on(&mut device(&one), &[(0, on(69))], &[], 0, 12100);
            assert!((11000..12050).all(|i| (out[i] - whole[i][0]).abs() < 0.02), "it goes on, whatever is written");
            assert!(crate::audio::measure::level(&out[14000..22000], 440.0, RATE as f32) > 0.2 && crate::audio::measure::level(&out[14000..22000], 880.0, RATE as f32) > 0.1);
            assert!(rms(&out[40000..]) < 1e-5, "and both end");
        }
        // Written over and over while notes are held, nothing clicks and nothing stays.
        let mut synth = device(&one);
        let mut out = play_on(&mut synth, &[(0, on(57))], &[], 0, 4800);
        for k in 1..12 {
            let mut next = device(&note(&format!("sine {{ pitch = note.pitch }}{}:amp {{ release = 50 }}", ":gain(0)".repeat(k % 5 + 1))));
            next.take_over(&mut synth);
            synth = next;
            let at = k * 4800;
            out.extend(play_on(&mut synth, &[(at, NoteOn::off(57)), (at, on(57))], &[], at, at + 4800));
        }
        let turn = std::f64::consts::TAU * 220.0 / RATE * 0.25;
        assert!((roughest(&left(&out)) as f64) < turn * 3.0, "{} against {turn}", roughest(&left(&out)));
    }

    #[test]
    fn strings_and_bars_struck_again_go_on_without_a_click() {
        for voice in ["pluck { pitch = note.pitch, hardness = 0.1 }", "struck { pitch = note.pitch, hardness = 0 }"] {
            let script = format!("return instrument {{ play = Playing.Mono, voice = function(note) return {voice} end }}");
            let out = left(&play(&script, &[(0, on(48)), (14001, on(48)), (20011, on(48))], 30000));
            assert!(roughest(&out[14000..]) < roughest(&out[..14000]) * 2.2, "{voice}: {} then {}", roughest(&out[..14000]), roughest(&out[14000..]));
        }
    }

    /// A file of `wave` at 48 kHz, `seconds` long, on both sides.
    fn recorded(name: &str, seconds: f64, wave: impl Fn(f64) -> f64) -> (std::path::PathBuf, Vec<f32>) {
        let path = std::env::temp_dir().join(format!("mms-script-{name}-{}.wav", std::process::id()));
        let side: Vec<f32> = (0..(seconds * RATE) as usize).map(|i| wave(i as f64 / RATE) as f32).collect();
        crate::audio_data::write_wav(&path, 48000, &side, &side).unwrap();
        (path, side)
    }

    /// Has `synth` read `media` in its script's slots, once that is ready.
    fn fill(synth: &mut InstrumentScript, media: &[Option<crate::model::MediaRef>]) {
        let mut cache = crate::media_cache::MediaCache::new(Arc::new(|| {}));
        let made = synth.now.as_ref().unwrap().made.clone();
        let plan = plan(&made).unwrap();
        for _ in 0..1000 {
            cache.poll_audio();
            let set = Set::of_script(crate::model::Uid(1), plan, media, &mut cache);
            if crate::audio::sampler::script_waiting(plan, media, &mut cache) == 0 {
                synth.follow_zones(&set);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the samples don't load");
    }

    fn file(path: &std::path::Path) -> Option<crate::model::MediaRef> {
        let mut media = crate::model::MediaRef::default();
        media.set_path(path.to_path_buf());
        Some(media)
    }

    /// One whose notes are `voice` of a sample `s`, that at `path`, recorded at C3.
    fn sampled(path: &std::path::Path, voice: &str) -> InstrumentScript {
        let mut synth = device(&format!("local s = sample('S')\n{}", note(voice)));
        fill(&mut synth, &[file(path)]);
        synth
    }

    const C3: f64 = 261.6255653;

    /// `side` as loud as a note is and with what is below hearing taken away, as all that comes out is.
    fn as_heard(side: &[f32]) -> Vec<f32> {
        let mut middle = Biquad::default();
        middle.highpass(LOWEST, RATE);
        side.iter().map(|x| middle.run(*x as f64 * LOUD, 0) as f32).collect()
    }

    #[test]
    fn a_sample_is_what_was_recorded_and_follows_the_keys_where_it_is_told_to() {
        let (path, side) = recorded("tone", 1.0, |t| 0.5 * (std::f64::consts::TAU * C3 * t).sin());
        // As it was, on any key.
        let mut synth = sampled(&path, "s:play {}");
        let out = play_on(&mut synth, &[(0, on(72))], &[], 0, 60000);
        let side = as_heard(&side);
        assert!((100..47000).all(|i| (out[i][0] - side[i]).abs() < 1e-3));
        assert!(!synth.now.as_ref().unwrap().sounds(), "it ends with its sample");
        for (voice, key, root, hz) in [("s:play { pitch = note.pitch }", 72, 60.0, 2.0 * C3), ("s:play { pitch = note.pitch }", 60, 72.0, 0.5 * C3), ("s:play { pitch = note.pitch, speed = 1.5 }", 60, 60.0, 1.5 * C3), ("s:play { speed = 0.5 }", 90, 0.0, 0.5 * C3)] {
            let mut synth = sampled(&path, voice);
            let out = left(&play_on(&mut synth, &[(0, on(key))], &[root], 0, 24000));
            let is = pitch(&out[4000..12192], hz);
            assert!((1200.0 * (is / hz).log2()).abs() < 2.0, "{voice} at {key}: {is} for {hz}");
        }
        // Grains of it are as high, wherever they are taken from, and go on for as long as they are held.
        let mut synth = sampled(&path, "s:grains { pitch = note.pitch, position = 0.5, spray = 0 }:amp { release = 20 }");
        let out = left(&play_on(&mut synth, &[(0, on(67)), (96000, NoteOn::off(67))], &[60.0], 0, 120000));
        let loudest = (300..500).max_by(|a, b| crate::audio::measure::level(&out[60000..80000], *a as f64, RATE as f32).total_cmp(&crate::audio::measure::level(&out[60000..80000], *b as f64, RATE as f32))).unwrap();
        assert!((375..410).contains(&loudest) && rms(&out[80000..95000]) > 0.01 && rms(&out[110000..]) < 1e-4, "{loudest}");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_sample_is_played_from_where_and_as_it_is_told_to() {
        // Rising from 0 to 1, so that how far it is can be read off it; silent from 0.4 to 0.6 of it.
        let (path, side) = recorded("ramp", 1.0, |t| if (0.4..0.6).contains(&t) { 0.0 } else { 0.8 * t * (std::f64::consts::TAU * 1000.0 * t).sin() });
        let play = |voice: &str, off: usize, len: usize| {
            let mut synth = sampled(&path, voice);
            let out = left(&play_on(&mut synth, &[(0, on(60)), (off, NoteOn::off(60))], &[], 0, len));
            (out, synth.now.as_ref().unwrap().sounds())
        };
        let near = |out: &[f32], at: &dyn Fn(usize) -> usize, range: std::ops::Range<usize>| {
            let should = as_heard(&(0..range.end).map(|i| side[at(i)]).collect::<Vec<_>>());
            range.into_iter().all(|i| (out[i] - should[i]).abs() < 2e-3)
        };
        let (out, on) = play("s:play {}", 100, 60000);
        assert!(near(&out, &|i| i, 0..47000) && !on, "a silence in it is not its end");
        // From where it sounds on, once it has come in.
        let (out, on) = play("s:play { from = 0.65, to = 0.8 }", 100, 24000);
        assert!(near(&out, &|i| 31200 + i, 250..7000) && rms(&out[9000..]) < 1e-4 && !on);
        let (out, _) = play("s:play { backwards = true }", 100, 60000);
        assert!(near(&out, &|i| 47999 - i, 100..47000));
        let (out, on) = play("s:play { backwards = true, from = 0.3, to = 0.1 }", 100, 24000);
        assert!(near(&out, &|i| 14399 - i, 250..9000) && rms(&out[11500..]) < 1e-4 && !on);
        assert!(!play("s:play { from = 0.9, to = 0.5 }", 100, 9600).1);
        // Round and round, and out of it to the end.
        let round = "loop = Looping.WhileHeld, loopFrom = 0.7, loopTo = 0.9, fade = 0";
        let (out, on) = play(&format!("s:play {{ {round} }}"), 96000, 120000);
        assert!(near(&out, &|i| if i < 43200 { i } else { 33600 + (i - 33600) % 9600 }, 100..95000) && !on, "held it goes round, let go it ends");
        assert!(play("s:play { loop = Looping.Round }:amp {}", 200000, 120000).1);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_sample_goes_on_while_the_script_changes_and_starts_again_without_a_click() {
        let (path, _) = recorded("held", 4.0, |t| 0.5 * (std::f64::consts::TAU * 200.0 * t).cos());
        let script = |level: f64, mono: &str| format!("local s = sample('S')\nreturn instrument {{ {mono} voice = function(note) return s:play {{}}:level({level}):amp {{ release = 20 }} end }}");
        let mut before = device(&script(1.0, ""));
        fill(&mut before, &[file(&path)]);
        let mut out = play_on(&mut before, &[(0, on(60))], &[], 0, 9600);
        let mut after = device(&script(0.9, ""));
        after.take_over(&mut before);
        fill(&mut after, &[file(&path)]);
        out.extend(play_on(&mut after, &[(20000, NoteOn::off(60))], &[], 9600, 24000));
        let smooth = 0.5 * LOUD * std::f64::consts::TAU * 200.0 / RATE;
        assert!((roughest(&left(&out)[10..]) as f64) < smooth * 1.6 && rms(&left(&out[12000..20000])) > 0.05 && rms(&left(&out[22000..])) < 1e-4);
        std::fs::remove_file(path).unwrap();
        // One that starts from nothing, so that a jump is only ever the note before it cut off.
        let (path, _) = recorded("rising", 4.0, |t| 0.5 * (std::f64::consts::TAU * 200.0 * t).sin());
        let mut synth = device(&script(1.0, "play = Playing.Mono,"));
        fill(&mut synth, &[file(&path)]);
        let out = left(&play_on(&mut synth, &[(0, on(60)), (12060, on(60)), (12190, on(60))], &[], 0, 24000));
        assert!((roughest(&out[10..]) as f64) < smooth * 2.5, "{} against {smooth}", roughest(&out[10..]));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn nothing_of_a_sample_folds_back_however_high_it_is_played() {
        let (path, _) = recorded("saw", 4.0, |t| (1..=100).map(|k| (std::f64::consts::TAU * 200.0 * k as f64 * t).sin() / k as f64).sum::<f64>() * 0.4);
        for (key, times) in [(60, 1.0), (67, 1.498307), (79, 2.996614), (91, 5.993228)] {
            let out = left(&play_on(&mut sampled(&path, "s:play { pitch = note.pitch }"), &[(0, on(key))], &[60.0], 0, 20000));
            let off = db(folded(&out, (200.0 * times) as f32, RATE as f32));
            assert!(off < -65.0, "{key}: {off:.1} dB");
        }
        std::fs::remove_file(path).unwrap();
    }

    /// With HEAR a folder: a phrase of each preset is written there. All are as loud as other instruments' are,
    /// none clips, and each dies away.
    #[test]
    fn the_presets_play() {
        let presets = crate::presets::built_in("Instrument Script");
        assert!(presets.len() >= 12);
        let run = |preset: &crate::presets::Preset| {
            let mut d = crate::model::Device::create("Instrument Script", crate::model::Uid(1)).unwrap();
            preset.apply(&mut d);
            let knobs: Vec<f32> = d.params.iter().map(|p| p.denormalize(p.value)).collect();
            let mut synth = device(&d.script.as_ref().unwrap().plays);
            fill(&mut synth, &d.samples);
            let low = ["Bass", "Sub", "808", "Growl"].iter().any(|w| preset.name.contains(w));
            let single = plan(&synth.now.as_ref().unwrap().made).unwrap().play != crate::model::poly::POLY;
            let mut notes = Vec::new();
            let chords: [&[u8]; 4] = if low { [&[36], &[39], &[34], &[36]] } else if single { [&[60], &[67], &[63], &[72]] } else { [&[48, 60, 63, 67], &[44, 60, 63, 68], &[51, 58, 63, 67], &[46, 58, 62, 65]] };
            for (k, chord) in chords.iter().enumerate() {
                for key in *chord {
                    notes.extend([(k * 36000, NoteOn::held(*key, 0.8)), (k * 36000 + 30000, NoteOn::off(*key))]);
                }
            }
            let begun = std::time::Instant::now();
            let len = 144000 + 48000 * 12;
            let out = play_on(&mut synth, &notes, &knobs, 0, 144000);
            let cost = begun.elapsed().as_secs_f64() / 3.0;
            let tail = play_on(&mut synth, &[], &knobs, 144000, len);
            (preset.name.clone(), out, tail, cost)
        };
        let all: Vec<_> = std::thread::scope(|s| presets.iter().map(|p| s.spawn(move || run(p))).collect::<Vec<_>>().into_iter().map(|t| t.join().unwrap()).collect());
        if std::env::var("HEAR").is_ok() {
            for preset in &presets {
                let mut d = crate::model::Device::create("Instrument Script", crate::model::Uid(1)).unwrap();
                preset.apply(&mut d);
                let knobs: Vec<f32> = d.params.iter().map(|p| p.denormalize(p.value)).collect();
                let each = |key: u8, velocity: f32| {
                    let mut synth = device(&d.script.as_ref().unwrap().plays);
                    fill(&mut synth, &d.samples);
                    let out = left(&play_on(&mut synth, &[(0, NoteOn::held(key, velocity))], &knobs, 0, 48000));
                    format!("{:.0}/{:.2}", 2.0 * db(rms(&out)), out.iter().fold(0f32, |m, x| m.max(x.abs())))
                };
                println!("{}: {:?} soft {}", preset.name, [28, 40, 52, 64, 76, 88].map(|k| each(k, 1.0)), each(60, 0.3));
            }
        }
        let mut wrong = Vec::new();
        for (name, out, tail, cost) in all {
            let both: Vec<f32> = out.iter().flatten().copied().collect();
            let (peak, loud) = (both.iter().fold(0f32, |m, x| m.max(x.abs())), 2.0 * db(rms(&both)));
            println!("{name}: {loud:.1} dB, peak {peak:.2}, {:.1} % of the time", cost * 100.0);
            if let Ok(folder) = std::env::var("HEAR") {
                let bytes: Vec<u8> = out.iter().chain(&tail[..96000]).flatten().flat_map(|x| x.to_le_bytes()).collect();
                std::fs::write(std::path::Path::new(&folder).join(format!("{name}.f32")), bytes).unwrap();
            }
            if !(-30.0..-9.0).contains(&loud) || peak >= 1.0 {
                wrong.push(format!("{name}: {loud:.1} dB, peak {peak:.2}"));
            }
            if rms(&left(&tail[tail.len() - 48000..])) > 1e-3 {
                wrong.push(format!("{name} never ends"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}
