use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use cpal::{FromSample, SizedSample};
use rtrb::{Consumer, Producer};

use super::dsp::{self, Block, Context, NoteBuffer, NoteOn, Processor, SLICE};
use super::ears::{Ear, Listens, Reports};
use super::snapshot::{DelayLine, DeviceSlot, SendSlot, Snapshot, TrackSnapshot};
use super::{Command, LiveEvent, Meter, Played, Shared, Tapped};
use super::input::{MOST_CHANNELS, Reader};
use super::recording::{Input, Piece};
use super::tap::{self, At, Tap};
use crate::audio_data::AudioBuffer;
use crate::model::{Param, TrackInput, Uid};

/// A file being previewed, looping, at the output's rate.
struct PreviewLoop {
    buffer: Arc<AudioBuffer>,
    /// How long the loop is: silent past the end of the buffer.
    frames: i64,
    /// The gain it plays at, gliding to the preview's volume as that is turned.
    gain: f32,
    /// The frame of it played next; below 0 while waiting for the song's next beat.
    at: i64,
}

const MAX_CONTROLS: usize = 64;

struct Live {
    events: Consumer<LiveEvent>,
    played: Producer<Played>,
    target: Option<Uid>,
    down: [bool; 128],
    sounding: [bool; 128],
    sustain: bool,
    /// The channel each sounding pitch came in on, and the pitch last started on each channel.
    channel: [u8; 128],
    pitch_of: [u8; 16],
    notes: NoteBuffer,
    expressions: dsp::ExpressionBuffer,
    controls: [[u8; 3]; MAX_CONTROLS],
    control_count: usize,
    release: Option<(Uid, NoteBuffer)>,
}

struct Click {
    t: f32,
    freq: f32,
    active: bool,
}

pub struct Renderer {
    sample_rate: f32,
    channels: usize,
    playing: bool,
    beat: f64,
    snapshot: Box<Snapshot>,
    commands: Consumer<Command>,
    garbage: Producer<Box<Snapshot>>,
    meters: Producer<Meter>,
    shared: Arc<Shared>,
    notes_a: NoteBuffer,
    notes_b: NoteBuffer,
    expressions: dsp::ExpressionBuffer,
    master: Block,
    frame: u64,
    halted: bool,
    preview: Option<PreviewLoop>,
    scratch: Block,
    /// What a region would play from the file it read before (see `Region::was`).
    changing: Block,
    idle_beat: f64,
    count_in: Option<(f64, f64)>,
    /// How often the loop has come round since the engine started. Never set back, so one who
    /// reads it while stopped reads the count the next playing starts from.
    lap: u32,
    /// How often it has since playback started, for the note effects.
    rounds: u32,
    chase: bool,
    wrap_from: Option<f64>,
    live: Option<Live>,
    scope: Option<Producer<[f32; 2]>>,
    /// Where the sound of the track the Meters panel shows goes.
    metered: Option<Producer<[f32; 2]>>,
    /// Where an instrument renders between its notes: a block for each of the most outputs one has.
    between: Box<[Block; MOST_OUTPUTS]>,
    /// Where the Scope devices' sound goes for the Scope panel.
    scopes: super::scope::Tap,
    probes: Option<Producer<(Uid, super::Probe)>>,
    taps: Option<Producer<Tapped>>,
    /// Where watched devices' grains go, for their pictures.
    grains: Option<Producer<(Uid, usize, super::grains::GrainView)>>,
    /// Where what the Audio modulators and Visualizers hear goes.
    reports: Reports,
    /// Where watched effects' bands go, for their editors' pictures.
    bands: Option<Producer<(Uid, super::vocoder::BandView)>>,
    /// Where what goes through watched note effects goes.
    flows: Option<Producer<(Uid, super::note_fx::Seen)>>,
    tap_input: Block,
    click: Click,
    /// The metronome's slice, which goes through the snapshot's `click` delay to the master.
    clicks: Block,
    /// Where each recent slice started: its frame, the beat read there, how fast the beat moved
    /// (0 when stopped) and the loop lap. The mix comes out `latency` samples later than it is read,
    /// so what is heard now was read that long ago.
    history: Vec<Heard>,
    history_next: usize,
    history_len: usize,
    /// How long the device takes to play a buffer once it has it, in samples.
    output_delay: u64,
    /// The first frame of the buffer being rendered.
    buffer_start: u64,
    inputs: Inputs,
}

/// What comes in: an input device's channels and the system's sound, each read a slice at a time
/// into the bus, and handed over to be written while recording.
struct Inputs {
    device: Option<Box<Reader>>,
    system: Option<Box<Reader>>,
    /// The device's channels, then the system's two.
    bus: Box<[[f32; SLICE]; MOST_CHANNELS + 2]>,
    /// How long ago each of the two was heard, in output frames, for this slice; None when it had
    /// nothing.
    ages: [Option<f64>; 2],
    /// When the buffer being rendered was asked for.
    now: Instant,
    record: Option<(Producer<f32>, Producer<Piece>)>,
    recording: bool,
    /// How long before it is played what is recorded sounds, for what tracks take of each other: the
    /// output's delay as recording began, kept to so nothing is left out or comes twice.
    ahead: u64,
    /// Recording has ended where this output frame sounded, and when that was: what comes in
    /// until the inputs have caught up with it (what was played before then, still on its way) is
    /// recorded yet.
    until: Option<(u64, u64)>,
    /// Readers let go of, to be dropped off the audio thread.
    garbage: Option<Producer<Box<Reader>>>,
}

impl Inputs {
    fn device_channels(&self) -> usize {
        self.device.as_ref().map_or(0, |d| d.channels)
    }

    /// The left and right channels of the bus `input` takes.
    fn pick(&self, input: TrackInput) -> Option<(usize, usize)> {
        let device = self.device_channels();
        let (l, r) = input.channels(device)?;
        let source = if l >= device { 1 } else { 0 };
        self.ages[source].is_some().then_some((l, r))
    }

    fn put_away(&mut self, reader: Option<Box<Reader>>) {
        if let (Some(r), Some(g)) = (reader, self.garbage.as_mut()) {
            let _ = g.push(r);
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Heard {
    frame: u64,
    beat: f64,
    beats_per_sample: f64,
    lap: u32,
}

/// Enough slices for a mix two seconds late at 192 kHz.
const HISTORY: usize = 8192;

fn take_processor(old: &mut Snapshot, id: crate::model::Uid) -> Option<Processor> {
    old.tracks
        .iter_mut()
        .chain(std::iter::once(&mut old.master))
        .flat_map(|t| t.devices.iter_mut())
        .find(|d| d.id == id)
        .and_then(|d| d.processor.take())
}

/// Puts what `take_processor` took back.
fn put_back(old: &mut Snapshot, id: crate::model::Uid, processor: Processor) {
    let slots = old.tracks.iter_mut().chain(std::iter::once(&mut old.master)).flat_map(|t| t.devices.iter_mut());
    if let Some(slot) = slots.into_iter().find(|d| d.id == id) {
        slot.processor = Some(processor);
    }
}

fn fade(beat: f64, fades: &[(f64, f64, bool)]) -> f32 {
    let mut g = 1.0;
    for &(edge, len, rising) in fades {
        if rising && beat < edge + len {
            g *= crate::model::fade_curve(((beat - edge) / len).clamp(0.0, 1.0));
        } else if !rising && beat > edge - len {
            g *= crate::model::fade_curve(((edge - beat) / len).clamp(0.0, 1.0));
        }
    }
    g as f32
}

/// Gives `region` the stretcher it had in `old`, and what it read there where that is another sound
/// now, for one to go into the other.
fn take_stretcher(region: &mut super::snapshot::Region, old: &mut Snapshot) {
    let before = old.tracks.iter_mut().flat_map(|t| t.regions.iter_mut()).find(|r| r.id == region.id && r.piece == region.piece && r.mode == region.mode && r.stretcher.is_some());
    let Some(before) = before else { return };
    region.stretcher = before.stretcher.take();
    if !Arc::ptr_eq(&before.buffer, &region.buffer) {
        region.was = Some((before.buffer.clone(), 0));
    }
}

fn migrate_track(new: &mut TrackSnapshot, old: &mut Snapshot) {
    for region in &mut new.regions {
        if region.stretcher.is_none() {
            take_stretcher(region, old);
        }
    }
    for slot in &mut new.devices {
        match &mut slot.processor {
            None if slot.plays => slot.processor = take_processor(old, slot.id),
            None => {}
            Some(Processor::NoteEffect(fx)) => {
                if let Some(Processor::NoteEffect(mut before)) = take_processor(old, slot.id) {
                    fx.take_over(before.as_mut());
                    // It goes where all of the old snapshot does, to be freed off this thread.
                    put_back(old, slot.id, Processor::NoteEffect(before));
                }
            }
            Some(Processor::Effect(fx)) => {
                if let Some(Processor::Effect(mut before)) = take_processor(old, slot.id) {
                    fx.take_over(before.as_mut());
                    put_back(old, slot.id, Processor::Effect(before));
                }
            }
            Some(Processor::Instrument(inst)) => {
                if let Some(Processor::Instrument(mut before)) = take_processor(old, slot.id) {
                    inst.take_over(before.as_mut());
                    put_back(old, slot.id, Processor::Instrument(before));
                }
            }
            Some(_) => {}
        }
        if let Some(previous) = old.tracks.iter_mut().chain(std::iter::once(&mut old.master)).flat_map(|t| t.devices.iter_mut()).find(|s| s.id == slot.id) {
            if previous.key_delay.len() == slot.key_delay.len() {
                std::mem::swap(&mut slot.key_delay, &mut previous.key_delay);
            }
            let same = |a: &[DelayLine], b: &[DelayLine]| a.iter().map(DelayLine::len).eq(b.iter().map(DelayLine::len));
            if same(&previous.output_delays, &slot.output_delays) {
                std::mem::swap(&mut slot.output_delays, &mut previous.output_delays);
            }
            if same(&previous.own, &slot.own) {
                std::mem::swap(&mut slot.own, &mut previous.own);
            }
            if let (Some(projector), Some(previous)) = (&mut slot.projector, &previous.projector) {
                projector.showed = previous.showed;
            }
            if previous.beside.len() == slot.beside.len() {
                std::mem::swap(&mut slot.beside, &mut previous.beside);
            }
        }
    }
    for ears in old.tracks.iter_mut().chain(std::iter::once(&mut old.master)).map(|t| &mut t.ears) {
        new.ears.iter_mut().for_each(|ear| ear.go_on(ears));
    }
    let state = if old.master.id == new.id {
        Some(&mut old.master.state)
    } else {
        old.tracks.iter_mut().find(|t| t.id == new.id).map(|t| &mut t.state)
    };
    if let Some(state) = state {
        std::mem::swap(&mut new.state, state);
    }
    if let Some(old) = old.tracks.iter_mut().find(|t| t.id == new.id) {
        if old.delay.len() == new.delay.len() {
            std::mem::swap(&mut new.delay, &mut old.delay);
        }
        if old.clips.len() == new.clips.len() {
            std::mem::swap(&mut new.clips, &mut old.clips);
        }
        for tap in &mut new.taps {
            if let Some(old) = old.taps.iter_mut().find(|t| t.source == tap.source) {
                tap.follow(old);
            }
        }
        if let (Some(new), Some(old)) = (&mut new.kept, &mut old.kept)
            && new.len() == old.len()
        {
            std::mem::swap(new, old);
        }
        for send in &mut new.sends {
            let Some(old) = old.sends.iter_mut().find(|s| s.to == send.to) else { continue };
            send.gains = old.gains;
            if old.delay.len() == send.delay.len() {
                std::mem::swap(&mut send.delay, &mut old.delay);
                send.held = old.held;
            }
        }
    }
}

fn stop_plugins(snapshot: &mut Snapshot) {
    for track in snapshot.tracks.iter_mut().chain(std::iter::once(&mut snapshot.master)) {
        for slot in &mut track.devices {
            if let Some(Processor::Plugin(p)) = &mut slot.processor {
                p.stop();
            }
        }
    }
}

fn gather(notes: &[(f64, NoteOn)], from: f64, to: f64, shift: f64, out: &mut NoteBuffer) {
    let first = notes.partition_point(|(b, _)| *b < from);
    for (b, note) in &notes[first..] {
        if *b >= to {
            break;
        }
        out.push(NoteOn { beat: b + shift, end: note.end + shift, ..*note });
    }
}

/// The most notes before where playback starts that the note effects are told of: with no more than
/// that it takes a millisecond or so at worst.
const RECALLED: usize = 1024;

/// Tells the note effects among `devices` what was played before `from`, where playback starts, so
/// what goes by what came before is as it would be had it played up to there. The first `given` of
/// them don't go on from it: they have been given what is played from there already.
fn recall(devices: &mut [DeviceSlot], ctx: &Context, score: &dsp::Score, swing: &crate::model::Swing, notes: &[(f64, NoteOn)], from: f64, given: usize) {
    // Up to the last of them that goes by it.
    let looks_back = |s: &DeviceSlot| s.enabled && matches!(&s.processor, Some(Processor::NoteEffect(fx)) if fx.looks_back(&s.values));
    let told = devices.iter().rposition(looks_back).map_or(0, |last| last + 1);
    let before = &notes[..if told > 0 { notes.partition_point(|(b, _)| *b < from - 1e-6) } else { 0 }];
    let (mut a, mut b) = (NoteBuffer::default(), NoteBuffer::default());
    let (mut past, mut made) = (&mut a, &mut b);
    for together in before[before.len().saturating_sub(RECALLED)..].chunk_by(|a, b| b.0 - a.0 < 1e-6) {
        let at = together[0].0;
        let scale = score.scale_at(at).map_or(0, |s| s.mask());
        let ctx = Context { beat: from, scale, swing: swing.at(at), ..*ctx };
        past.clear();
        together.iter().for_each(|(_, n)| past.push(*n));
        for slot in devices[..told].iter_mut().filter(|s| s.enabled) {
            let Some(Processor::NoteEffect(fx)) = &mut slot.processor else { continue };
            made.clear();
            fx.recall(&ctx, score, &slot.values, past, made);
            // What it moved to where playback starts, or later, is still to come.
            made.retain(|n| n.beat < from - 1e-6);
            std::mem::swap(&mut past, &mut made);
        }
    }
    for (j, slot) in devices.iter_mut().enumerate().filter(|(_, s)| s.enabled) {
        if let Some(Processor::NoteEffect(fx)) = &mut slot.processor {
            fx.recalled(j >= given);
        }
    }
}

/// How many of `devices`, from the first, are given a clip's notes before they fall, `known` as far
/// past the block.
fn ahead_of_time(devices: &mut [DeviceSlot], tempo: f64, mut known: f64) -> usize {
    for j in 0..devices.len() {
        if known <= 0.0 {
            return j;
        }
        let (slot, after) = devices[j..].split_first_mut().expect("a device");
        if let Some(Processor::NoteEffect(fx)) = slot.processor.as_mut().filter(|_| slot.enabled) {
            known = known_after(fx.as_mut(), &slot.values, tempo, known, lookahead(after, tempo));
        }
    }
    devices.len()
}

/// How far past the block a clip's notes are known after `fx`, before which it is `known` and after
/// which it is `wanted`.
pub(super) fn known_after(fx: &mut dyn dsp::NoteEffect, params: &[f32], tempo: f64, known: f64, wanted: f64) -> f64 {
    if fx.gives_ahead() { (known - fx.lookahead(params, tempo)).clamp(0.0, wanted) } else { 0.0 }
}

/// How far ahead of when they fall the first of `devices` wants a clip's notes, in beats: as far as
/// the note effects look ahead one after the other, up to one that only makes its notes as they fall.
fn lookahead(devices: &mut [DeviceSlot], tempo: f64) -> f64 {
    let mut ahead = 0.0;
    for slot in devices.iter_mut().filter(|s| s.enabled) {
        if let Some(Processor::NoteEffect(fx)) = &mut slot.processor {
            ahead += fx.lookahead(&slot.values, tempo);
            if !fx.gives_ahead() {
                break;
            }
        }
    }
    ahead
}

/// How far a track's notes have been given to its devices already.
#[derive(Clone, Copy)]
pub struct Given {
    /// Past the last block's end, in beats.
    far: f64,
    /// The loop the song was going round, as what comes after its end was taken from its start.
    round: Option<(f64, f64)>,
}

impl Given {
    /// Where the notes not given yet start, for a block at `beat` of a song that goes round `round`.
    fn until(self, beat: f64, round: Option<(f64, f64)>) -> f64 {
        let far = beat + self.far;
        if self.round == round {
            return far;
        }
        // The loop has changed: what was given is right up to where either turns.
        [self.round, round].into_iter().flatten().map(|(_, end)| end).filter(|end| *end > beat).fold(far, f64::min)
    }
}

fn reset_track(track: &mut TrackSnapshot, hard: bool) {
    track.state.ahead = None;
    for region in &mut track.regions {
        if let Some(s) = &mut region.stretcher {
            s.reset();
        }
    }
    for slot in &mut track.devices {
        match &mut slot.processor {
            Some(Processor::Instrument(i)) if hard => i.kill_all(),
            Some(Processor::Instrument(i)) => i.release_all(),
            Some(Processor::Plugin(p)) => p.release_all(),
            Some(Processor::NoteEffect(n)) => n.reset(),
            _ => {}
        }
    }
}

fn update_values(track: &mut TrackSnapshot, beat: f64) {
    let expression = track.state.expression;
    for slot in &mut track.devices {
        for (value, source) in slot.values.iter_mut().zip(&slot.params) {
            *value = source.at(beat, expression, &track.ears);
        }
    }
}

/// Has the ears of the track at `to` hear what they listen to on others.
fn hear_others(ears: &mut [Ear], to: usize, tracks: &[TrackSnapshot], ctx: &Context, reports: &mut Reports) {
    for ear in ears {
        match ear.listens {
            Listens::To(from) if from.track != to => ear.hear_tap(&tracks[from.track].taps[from.tap], ctx, reports),
            Listens::Nothing => ear.hear(&Block::default(), ctx, reports),
            _ => {}
        }
    }
}

/// Has the ears of the track at `to` hear what they listen to on it, once it has played: what they
/// move goes by that from the next slice on.
fn hear_within(ears: &mut [Ear], to: usize, taps: &[Tap], ctx: &Context, reports: &mut Reports) {
    for ear in ears {
        if let Listens::To(from) = ear.listens
            && from.track == to
        {
            ear.hear_tap(&taps[from.tap], ctx, reports);
        }
    }
}

/// Tells what an instrument that has just played shows of its films.
fn project(slot: &mut DeviceSlot, ctx: &Context, reports: &mut Reports) {
    if let (Some(projector), Some(Processor::Instrument(inst))) = (&mut slot.projector, &slot.processor) {
        let film = inst.film(&projector.pads);
        projector.show(slot.id, film, ctx, reports);
    }
}

/// Has the ears that listen to their own track at `place` hear `block`, and moves what they move
/// for the devices yet to play, at `beat` as it is written.
fn hear_own(ears: &mut [Ear], place: Listens, block: &Block, devices: &mut [DeviceSlot], (beat, expression): (f64, [f32; 3]), ctx: &Context, reports: &mut Reports) {
    let mut moved = false;
    for ear in ears.iter_mut().filter(|e| e.listens == place) {
        ear.hear(block, ctx, reports);
        moved = true;
    }
    if !moved {
        return;
    }
    for slot in devices {
        for (value, source) in slot.values.iter_mut().zip(&slot.params).filter(|(_, p)| p.follows()) {
            *value = source.at(beat, expression, ears);
        }
    }
}

/// The gain a level of `db` is: none from where it is off.
fn level(db: f32) -> f32 {
    if db <= Param::OFF + 0.1 { 0.0 } else { dsp::db_to_gain(db as f64) as f32 }
}

/// The gain at each sample of a slice, going evenly from one to another so a change makes no noise.
pub(super) fn ramp(from: f32, to: f32, len: usize) -> impl Fn(usize) -> f32 {
    let step = (to - from) / len.max(1) as f32;
    move |i| from + step * (i + 1) as f32
}

fn mix(into: &mut Block, block: &Block, len: usize) {
    for i in 0..len {
        into.l[i] += block.l[i];
        into.r[i] += block.r[i];
    }
}

/// Puts into `into` what a track sends to a return, `out` being what its devices play and `fader`
/// the gains of its fader. Says whether there is anything.
#[allow(clippy::too_many_arguments)]
fn send(slot: &mut SendSlot, out: &Block, fader: [f32; 2], expression: [f32; 3], ears: &[Ear], ctx: &Context, beat: f64, into: &mut Block) -> bool {
    let amount = if slot.heard { level(slot.amount.at(beat, expression, ears)) } else { 0.0 };
    let target = if slot.pre { [amount; 2] } else { fader.map(|gain| gain * amount) };
    let from = std::mem::replace(&mut slot.gains, target);
    if from == [0.0; 2] && target == [0.0; 2] && slot.held == 0 {
        return false;
    }
    slot.held = if target == [0.0; 2] && from == target { slot.held.saturating_sub(ctx.len) } else { slot.delay.len() };
    for (ch, (out, into)) in [(&out.l, &mut into.l), (&out.r, &mut into.r)].into_iter().enumerate() {
        let gain = ramp(from[ch], target[ch], ctx.len);
        for (i, (x, y)) in out.iter().zip(into).take(ctx.len).enumerate() {
            *y = x * gain(i);
        }
    }
    slot.delay.process(into, ctx.len);
    true
}

/// Applies a track's volume and pan, as automated at `beat`, and inverts it when it is set to.
/// Gives the gains it goes to, which are those of what is heard of it elsewhere too.
fn fader(track: &mut TrackSnapshot, ctx: &Context, beat: f64) -> [f32; 2] {
    let expression = track.state.expression;
    let gain = level(track.volume.at(beat, expression, &track.ears));
    // Inverting ramps through silence over a block, as the gain does, so it doesn't click.
    let gain = if track.invert { -gain } else { gain };
    let gains = super::stereo::pan(track.pan.at(beat, expression, &track.ears) as f64 / 100.0).map(|side| gain * side as f32);
    let state = &mut track.state;
    for (ch, gain) in gains.into_iter().enumerate() {
        let target = if track.audible { gain } else { 0.0 };
        let gain = ramp(state.gains[ch], target, ctx.len);
        let data = if ch == 0 { &mut state.block.l } else { &mut state.block.r };
        let mut peak = state.peak[ch];
        for (i, x) in data.iter_mut().take(ctx.len).enumerate() {
            *x *= gain(i);
            peak = peak.max(x.abs());
        }
        state.peak[ch] = peak;
        state.gains[ch] = target;
    }
    gains
}

/// Sends a slice of a track's sound to the Meters panel, as much of it as there is room for.
fn send_metered(to: &mut Option<Producer<[f32; 2]>>, block: &Block, len: usize) {
    let Some(tx) = to else { return };
    let n = len.min(tx.slots());
    if let Ok(mut chunk) = tx.write_chunk(n) {
        let (a, b) = chunk.as_mut_slices();
        for (i, slot) in a.iter_mut().chain(b.iter_mut()).enumerate() {
            *slot = [block.l[i], block.r[i]];
        }
        chunk.commit_all();
    }
}

fn effects(track: &mut TrackSnapshot, ctx: &Context, bars: &crate::model::Bars, beat: f64, scopes: &mut super::scope::Tap, reports: &mut Reports) {
    let TrackSnapshot { devices, state, ears, .. } = track;
    let at = (beat, state.expression);
    for j in 0..devices.len() {
        hear_own(ears, Listens::Before(j), &state.block, devices, at, ctx, reports);
        let slot = &mut devices[j];
        if !slot.enabled {
            continue;
        }
        match &mut slot.processor {
            Some(Processor::Effect(fx)) => {
                fx.comes_late(slot.late);
                fx.follow_bars(bars);
                if let Some(cycle) = &slot.cycle {
                    fx.follow(cycle);
                }
                fx.process(ctx, &slot.values, &mut state.block);
                if let Some(gather) = &mut slot.gather {
                    scopes.feed(slot.id, gather, &state.block, ctx);
                }
            }
            Some(Processor::Plugin(plugin)) => plugin.process(ctx, &[], &slot.values, &mut state.block, None),
            _ => {}
        }
    }
    hear_own(ears, Listens::After, &state.block, devices, at, ctx, reports);
}

/// The most outputs an instrument has (a drum machine's pads), for rendering between its notes.
const MOST_OUTPUTS: usize = 16;

/// Below this a block is silence, for whether a device is hearing anything.
const SILENT: f32 = 1e-4;
/// How long, in seconds, a device goes on reporting what it hears after the last sound.
const HEARING: f32 = 0.5;

/// What an effect needs of the renderer besides its slot: where its sound and probe are copied
/// out, and the block's notes and controls for a plugin.
struct Effects<'a> {
    taps: &'a mut Option<Producer<Tapped>>,
    grains: &'a mut Option<Producer<(Uid, usize, super::grains::GrainView)>>,
    bands: &'a mut Option<Producer<(Uid, super::vocoder::BandView)>>,
    /// Where an instrument renders the stretches between its notes, one block an output.
    scratch: &'a mut [Block],
    scopes: &'a mut super::scope::Tap,
    tap_input: &'a mut Block,
    shared: &'a Shared,
    probes: &'a mut Option<Producer<(Uid, super::Probe)>>,
    notes: &'a NoteBuffer,
    expressions: &'a dsp::ExpressionBuffer,
    controls: &'a [[u8; 3]],
    bars: &'a crate::model::Bars,
    playing: bool,
}

impl Effects<'_> {
    /// Whether a picture of what `device`'s grains or bands do is wanted now: it is watched, and this is
    /// a fourth block, which is plenty.
    fn pictured(&self, device: Uid, ctx: &Context) -> bool {
        (ctx.frame / dsp::SLICE as u64).is_multiple_of(4) && self.shared.tapped(device)
    }

    /// Runs what is in the slot `j` over `block`, and gives what comes out of it to the taps there.
    fn run(&mut self, j: usize, slot: &mut DeviceSlot, ctx: &Context, block: &mut Block, taps: &mut [Tap]) {
        if !slot.apart {
            self.process(slot, ctx, block);
            tap::give(taps, At::Device(j), block);
            return;
        }
        let mut own = Block::default();
        self.process(slot, ctx, &mut own);
        if let Some(line) = slot.own.first_mut() {
            line.process(&mut own, ctx.len);
        }
        slot.beside.process(block, ctx.len);
        mix(block, &own, ctx.len);
        tap::give(taps, At::Device(j), &own);
    }

    /// Runs the effect or plugin in `slot` over `block`; an instrument (in an instrument layer's
    /// chain) or a plugin instrument adds its sound to it.
    fn process(&mut self, slot: &mut DeviceSlot, ctx: &Context, block: &mut Block) {
        let len = ctx.len;
        match &mut slot.processor {
            Some(Processor::Instrument(inst)) => {
                self.feed(inst.as_mut(), &slot.routes, slot.pattern.as_ref(), slot.kit.as_deref(), slot.zones.as_ref(), slot.cycle.as_ref(), slot.tuning.as_ref());
                self.play(inst.as_mut(), &slot.values, &slot.samples, ctx, std::slice::from_mut(block), false);
                if let (Some(p), Some(tx)) = (inst.probe(), self.probes.as_mut())
                    && (self.playing || p.output > SILENT)
                {
                    let _ = tx.push((slot.id, p));
                }
                if self.pictured(slot.id, ctx)
                    && let Some(tx) = self.grains.as_mut()
                {
                    for osc in 0..crate::model::poly::OSC_COUNT {
                        if let Some(view) = inst.grains(osc) {
                            let _ = tx.push((slot.id, osc, view));
                        }
                    }
                }
            }
            Some(Processor::Effect(fx)) => {
                let watched = self.taps.is_some() && self.shared.tapped(slot.id);
                if watched {
                    self.tap_input.l[..len].copy_from_slice(&block.l[..len]);
                    self.tap_input.r[..len].copy_from_slice(&block.r[..len]);
                }
                let heard = dsp::peak(block, len);
                fx.comes_late(slot.late);
                fx.hear(ctx, self.notes.as_slice());
                fx.follow_bars(self.bars);
                if let Some(cycle) = &slot.cycle {
                    fx.follow(cycle);
                }
                fx.process_with(ctx, &slot.values, block, slot.sidechain.map(|_| &slot.key), &slot.samples);
                if let Some(gather) = &mut slot.gather {
                    self.scopes.feed(slot.id, gather, block, ctx);
                }
                // While the song plays, or for a while after sound came in or out of it.
                slot.hearing = if heard.max(dsp::peak(block, len)) > SILENT { (ctx.sample_rate * HEARING) as u32 } else { slot.hearing.saturating_sub(len as u32) };
                let live = self.playing || slot.hearing > 0;
                if watched && live && let Some(tx) = self.taps.as_mut() {
                    let frame = |b: &Block, i: usize| [b.l[i], b.r[i]];
                    let shown = fx.shown().unwrap_or(block);
                    for i in 0..len {
                        if tx.push((slot.id, frame(self.tap_input, i), frame(shown, i))).is_err() {
                            break;
                        }
                    }
                }
                if live
                    && let (Some(p), Some(tx)) = (fx.probe(), self.probes.as_mut())
                {
                    let _ = tx.push((slot.id, p));
                }
                if live && self.pictured(slot.id, ctx) {
                    if let (Some(view), Some(tx)) = (fx.bands(), self.bands.as_mut()) {
                        let _ = tx.push((slot.id, view));
                    }
                    if let (Some(view), Some(tx)) = (fx.grains(), self.grains.as_mut()) {
                        let _ = tx.push((slot.id, 0, view));
                    }
                }
            }
            Some(Processor::Plugin(plugin)) => {
                for message in self.controls {
                    plugin.midi(*message);
                }
                for e in self.expressions.as_slice().iter().filter(|e| e.channel > 0) {
                    plugin.expression(*e);
                }
                if slot.instrument {
                    let mut synth = Block::default();
                    plugin.process(ctx, self.notes.as_slice(), &slot.values, &mut synth, slot.sidechain.map(|_| &slot.key));
                    for i in 0..len {
                        block.l[i] += synth.l[i];
                        block.r[i] += synth.r[i];
                    }
                } else {
                    plugin.process(ctx, self.notes.as_slice(), &slot.values, block, slot.sidechain.map(|_| &slot.key))
                }
            }
            _ => {}
        }
    }

    /// Gives an instrument its pattern, kit or zones and the block's expressions.
    #[allow(clippy::too_many_arguments)]
    fn feed(&self, inst: &mut dyn dsp::Instrument, routes: &[dsp::Route], pattern: Option<&crate::model::Pattern>, kit: Option<&super::drum_machine::Compiled>, zones: Option<&std::sync::Arc<super::sampler::Set>>, cycle: Option<&crate::model::Cycle>, tuning: Option<&std::sync::Arc<Vec<f64>>>) {
        inst.express(routes);
        if let Some(pattern) = pattern {
            inst.follow_pattern(pattern);
        }
        if let Some(kit) = kit {
            inst.follow_kit(kit);
        }
        if let Some(zones) = zones {
            inst.follow_zones(zones);
        }
        if let Some(cycle) = cycle {
            inst.follow_cycle(cycle);
        }
        inst.follow_tuning(tuning);
        inst.follow_bars(self.bars);
        for e in self.expressions.as_slice() {
            inst.expression(*e);
        }
    }

    /// Plays the block's notes into an instrument, each on the sample it falls on: rendered up to a
    /// note, the note started, rendered on, into `outs` (its one block, or each of its outputs with
    /// `multi`). A block whose notes all start it renders straight in.
    #[allow(clippy::too_many_arguments)]
    fn play(&mut self, inst: &mut dyn dsp::Instrument, values: &[f32], samples: &[Option<std::sync::Arc<crate::audio_data::AudioBuffer>>], ctx: &Context, outs: &mut [Block], multi: bool) {
        let notes = self.notes.as_slice();
        let len = ctx.len;
        // In the order they fall; notes on one sample keep theirs (an end before a start). An
        // insertion sort, so nothing is allocated.
        let count = notes.len().min(128);
        let mut order = [(0usize, 0usize); 128];
        for (k, n) in notes.iter().take(count).enumerate() {
            let entry = (ctx.sample_at(n.beat), k);
            let mut p = k;
            while p > 0 && order[p - 1].0 > entry.0 {
                order[p] = order[p - 1];
                p -= 1;
            }
            order[p] = entry;
        }
        let split = count > 0 && order[count - 1].0 > 0 && outs.len() <= self.scratch.len();
        let render = |inst: &mut dyn dsp::Instrument, ctx: &Context, outs: &mut [Block]| {
            if multi {
                inst.render_outputs(ctx, values, samples, outs);
            } else if let Some(out) = outs.first_mut() {
                inst.render(ctx, values, samples, out);
            }
        };
        if !split {
            for &(_, k) in &order[..count] {
                inst.note_on(notes[k], values);
            }
            render(inst, ctx, outs);
            return;
        }
        let (mut pos, mut k) = (0, 0);
        while pos < len {
            while k < count && order[k].0 <= pos {
                inst.note_on(notes[order[k].1], values);
                k += 1;
            }
            let next = if k < count { order[k].0 } else { len };
            let sub = Context {
                beat: ctx.beat + pos as f64 * ctx.beats_per_sample,
                position: if ctx.playing { ctx.position + pos as f64 * ctx.beats_per_sample } else { ctx.position },
                frame: ctx.frame + pos as u64,
                len: next - pos,
                ..*ctx
            };
            let scratch = &mut self.scratch[..outs.len()];
            scratch.iter_mut().for_each(Block::clear);
            render(inst, &sub, scratch);
            for (out, part) in outs.iter_mut().zip(scratch.iter()) {
                for i in 0..sub.len {
                    out.l[pos + i] += part.l[i];
                    out.r[pos + i] += part.r[i];
                }
            }
            pos = next;
        }
    }
}

/// Adds a track's input to its sound when it is heard: `playing` while the song plays or counts in,
/// `taken` being what it takes of another track.
fn monitor(inputs: &Inputs, taken: Option<&Block>, track: &mut TrackSnapshot, len: usize, playing: bool) {
    if !track.monitor.hears(track.armed, playing, inputs.recording) {
        return;
    }
    if let Some(taken) = taken {
        mix(&mut track.state.block, taken, len);
    }
    let Some((l, r)) = inputs.pick(track.input) else { return };
    for i in 0..len {
        track.state.block.l[i] += inputs.bus[l][i];
        track.state.block.r[i] += inputs.bus[r][i];
    }
}

impl Renderer {
    pub fn new(
        sample_rate: f32,
        channels: usize,
        commands: Consumer<Command>,
        garbage: Producer<Box<Snapshot>>,
        meters: Producer<Meter>,
        shared: Arc<Shared>,
    ) -> Self {
        Self {
            sample_rate,
            channels,
            playing: false,
            beat: f64::from_bits(shared.playhead.load(Ordering::Relaxed)),
            snapshot: Snapshot::empty(),
            commands,
            garbage,
            meters,
            shared,
            notes_a: NoteBuffer::default(),
            notes_b: NoteBuffer::default(),
            expressions: dsp::ExpressionBuffer::default(),
            master: Block::default(),
            frame: 0,
            halted: false,
            preview: None,
            scratch: Block::default(),
            changing: Block::default(),
            idle_beat: 0.0,
            count_in: None,
            lap: 0,
            rounds: 0,
            chase: false,
            wrap_from: None,
            live: None,
            scope: None,
            metered: None,
            between: Box::new(std::array::from_fn(|_| Block::default())),
            scopes: Default::default(),
            probes: None,
            taps: None,
            grains: None,
            reports: Reports::default(),
            bands: None,
            flows: None,
            tap_input: Block::default(),
            click: Click { t: 1.0, freq: 1000.0, active: false },
            clicks: Block::default(),
            history: vec![Heard::default(); HISTORY],
            history_next: 0,
            history_len: 0,
            output_delay: 0,
            buffer_start: 0,
            inputs: Inputs {
                device: None,
                system: None,
                bus: Box::new([[0.0; SLICE]; MOST_CHANNELS + 2]),
                ages: [None; 2],
                now: Instant::now(),
                record: None,
                recording: false,
                ahead: 0,
                until: None,
                garbage: None,
            },
        }
    }

    /// Where what is read of the inputs goes while recording, and where readers let go of go.
    pub fn connect_inputs(&mut self, samples: Producer<f32>, pieces: Producer<Piece>, garbage: Producer<Box<Reader>>) {
        self.inputs.record = Some((samples, pieces));
        self.inputs.garbage = Some(garbage);
    }

    /// Reads this slice of the inputs into the bus, and finds out whether they are recorded.
    fn read_inputs(&mut self, len: usize) {
        let now = self.inputs.now;
        let device = self.inputs.device_channels();
        let Inputs { device: reader, system, bus, ages, .. } = &mut self.inputs;
        ages[0] = reader.as_mut().and_then(|r| r.read(len, now, &mut bus[..r.channels]));
        let (_, rest) = bus.split_at_mut(device);
        ages[1] = system.as_mut().and_then(|r| r.read(len, now, &mut rest[..2]));
        if ages[1].is_none() {
            rest[0][..len].fill(0.0);
            rest[1][..len].fill(0.0);
        }
        let recording = self.shared.recording.load(Ordering::Relaxed);
        if recording {
            if !self.inputs.recording {
                self.inputs.ahead = self.output_delay;
            }
            self.inputs.recording = true;
            self.inputs.until = None;
        } else if self.inputs.recording && self.inputs.until.is_none() {
            self.inputs.until = Some((self.sounding(), self.frame));
        }
    }

    /// While recording, hands this slice of the inputs over with where in the song each frame of it
    /// was heard, once the tracks have played it: `frame` is its first.
    fn record_inputs(&mut self, frame: u64, len: usize) {
        for i in 0..self.snapshot.tracks.len() {
            let Some((from, late)) = self.snapshot.tracks[i].takes else { continue };
            let Some(mut kept) = self.snapshot.tracks[i].kept.take() else { continue };
            // It sounds with the mix, which is as late as its slowest path.
            let sounds = frame + self.snapshot.latency.saturating_sub(late) as u64;
            kept.put(sounds, &self.snapshot.tracks[from.track].taps[from.tap].block, len);
            self.snapshot.tracks[i].kept = Some(kept);
        }
        if !self.inputs.recording {
            return;
        }
        let mut behind = false;
        let device = self.inputs.device_channels();
        let sounding = self.sounding() as f64;
        for (k, source, from, width) in [(0, Input::Device, 0, device), (1, Input::System, device, 2)] {
            // Heard when the frame `age` before now was sounding.
            let Some(age) = self.inputs.ages[k] else { continue };
            behind |= self.hand_over(source, (sounding - age).round() as i64, len, width, |r, i, ch| r.inputs.bus[from + ch][i]);
        }
        let at = frame as i64 - self.inputs.ahead as i64;
        for t in 0..self.snapshot.tracks.len() {
            let track = &self.snapshot.tracks[t];
            if track.kept.is_some() {
                let read = |r: &Self, i: usize, ch: usize| r.snapshot.tracks[t].kept.as_ref().map_or(0.0, |k| k.get((at + i as i64) as u64)[ch]);
                behind |= self.hand_over(Input::Inside(track.id), at, len, 2, read);
            }
        }
        // Caught up with where recording ended (or given up after a second): the files can close.
        if let Some((_, asked)) = self.inputs.until
            && (!behind || self.frame.saturating_sub(asked) > self.sample_rate as u64)
        {
            self.inputs.recording = false;
            self.inputs.until = None;
            if let Some((_, pieces)) = &mut self.inputs.record {
                let _ = pieces.push(Piece { end: true, ..Default::default() });
            }
        }
    }

    /// Hands over what `read` gives of an input's `width` channels at each of `len` frames, the first
    /// of which was heard at the output frame `at`, up to where recording ended. Says whether that is
    /// yet to come.
    fn hand_over(&mut self, source: Input, at: i64, len: usize, width: usize, read: impl Fn(&Self, usize, usize) -> f32) -> bool {
        // What was heard before anything sounded isn't recorded.
        let skip = (-at).max(0) as usize;
        if skip >= len {
            return false;
        }
        let first = at.max(0) as u64;
        let mut take = len - skip;
        let mut behind = false;
        if let Some((end, _)) = self.inputs.until {
            take = take.min(end.saturating_sub(first) as usize);
            behind = first + ((len - skip) as u64) < end;
        }
        let mut spans = [(0usize, 0usize, 0f64, 0f64, 0u32); 4];
        let count = if take > 0 { self.spans(first, take, &mut spans) } else { 0 };
        let Some((mut samples, mut pieces)) = self.inputs.record.take() else { return behind };
        for &(offset, n, beat, beats_per_sample, lap) in &spans[..count] {
            let offset = offset + skip;
            if samples.slots() < n * width || pieces.slots() < 2 {
                continue;
            }
            if let Ok(mut chunk) = samples.write_chunk_uninit(n * width) {
                let (a, b) = chunk.as_mut_slices();
                for (k, slot) in a.iter_mut().chain(b.iter_mut()).enumerate() {
                    slot.write(read(self, offset + k / width, k % width));
                }
                unsafe { chunk.commit_all() };
            }
            let _ = pieces.push(Piece { frames: n as u32, width: width as u16, source, beat, beats_per_sample, lap, end: false });
        }
        self.inputs.record = Some((samples, pieces));
        behind
    }

    /// The stretches of output frames from `from` on for `len`, each with the beat and lap heard
    /// at its first and how far on each next is (0 where the song wasn't moving): what was read
    /// the mix's latency before.
    fn spans(&self, from: u64, len: usize, out: &mut [(usize, usize, f64, f64, u32); 4]) -> usize {
        let latency = self.snapshot.latency as u64;
        let entry = |k: usize| self.history[(self.history_next + HISTORY - self.history_len + k) % HISTORY];
        let mut count = 0;
        let mut i = 0;
        while i < len && count < out.len() {
            let at = from + i as u64;
            // Before the mix's latency had passed nothing of the song was heard yet.
            if at < latency {
                let n = ((latency - at) as usize).min(len - i);
                out[count] = (i, n, self.beat, 0.0, self.lap);
                count += 1;
                i += n;
                continue;
            }
            let target = at - latency;
            // The newest entry at or before it (they are in order), and where the one after it begins.
            let (mut lo, mut hi) = (0, self.history_len);
            while lo < hi {
                let mid = (lo + hi) / 2;
                if entry(mid).frame <= target { lo = mid + 1 } else { hi = mid }
            }
            let found = lo.checked_sub(1);
            let (span, value) = match found {
                Some(k) => {
                    let h = entry(k);
                    let until = (k + 1 < self.history_len).then(|| entry(k + 1).frame);
                    let n = until.map_or(len - i, |u| ((u - target) as usize).clamp(1, len - i));
                    (n, (h.beat + (target - h.frame) as f64 * h.beats_per_sample, h.beats_per_sample, h.lap))
                }
                None => {
                    let first = (self.history_len > 0).then(|| entry(0).frame);
                    let n = first.map_or(len - i, |f| ((f - target) as usize).clamp(1, len - i));
                    (n, (self.beat, 0.0, self.lap))
                }
            };
            out[count] = (i, span, value.0, value.1, value.2);
            count += 1;
            i += span;
        }
        count
    }

    pub fn set_output_delay(&mut self, samples: u64) {
        if samples != self.output_delay {
            self.output_delay = samples;
            self.shared.output_delay.store(samples, Ordering::Relaxed);
        }
    }

    /// The frame coming out of the speakers now: this buffer starts playing once the device has
    /// worked through what it was given before.
    fn sounding(&self) -> u64 {
        self.buffer_start.saturating_sub(self.output_delay)
    }

    fn remember(&mut self, heard: Heard) {
        self.history[self.history_next] = heard;
        self.history_next = (self.history_next + 1) % HISTORY;
        self.history_len = (self.history_len + 1).min(HISTORY);
    }

    /// The beat and lap heard at output `frame`: what was read the mix's latency before it.
    fn heard(&self, frame: u64) -> (f64, u32) {
        if self.history_len == 0 {
            return (self.beat, self.lap);
        }
        let target = frame.saturating_sub(self.snapshot.latency as u64);
        let mut oldest = None;
        for k in 1..=self.history_len {
            let h = self.history[(self.history_next + HISTORY - k) % HISTORY];
            if h.frame <= target {
                return (h.beat + (target - h.frame) as f64 * h.beats_per_sample, h.lap);
            }
            oldest = Some(h);
        }
        oldest.map_or((self.beat, self.lap), |h| (h.beat, h.lap))
    }

    pub fn connect_scope(&mut self, scope: Producer<[f32; 2]>) {
        self.scope = Some(scope);
    }

    pub fn connect_metered(&mut self, metered: Producer<[f32; 2]>) {
        self.metered = Some(metered);
    }

    pub fn connect_scopes(&mut self, scopes: Producer<super::scope::Point>) {
        self.scopes.connect(scopes);
    }

    pub fn connect_probes(&mut self, probes: Producer<(Uid, super::Probe)>) {
        self.probes = Some(probes);
    }

    pub fn connect_grains(&mut self, grains: Producer<(Uid, usize, super::grains::GrainView)>) {
        self.grains = Some(grains);
    }

    pub fn connect_heard(&mut self, reports: Reports) {
        self.reports = reports;
    }

    pub fn connect_bands(&mut self, bands: Producer<(Uid, super::vocoder::BandView)>) {
        self.bands = Some(bands);
    }

    pub fn connect_flows(&mut self, flows: Producer<(Uid, super::note_fx::Seen)>) {
        self.flows = Some(flows);
    }

    pub fn connect_taps(&mut self, taps: Producer<Tapped>) {
        self.taps = Some(taps);
    }

    pub fn connect_live(&mut self, events: Consumer<LiveEvent>, played: Producer<Played>, target: Option<Uid>) {
        self.live = Some(Live {
            events,
            played,
            target,
            down: [false; 128],
            sounding: [false; 128],
            sustain: false,
            channel: [0; 128],
            pitch_of: [0; 16],
            notes: NoteBuffer::default(),
            expressions: dsp::ExpressionBuffer::default(),
            controls: [[0; 3]; MAX_CONTROLS],
            control_count: 0,
            release: None,
        });
    }

    fn set_target(&mut self, target: Option<Uid>) {
        let Some(live) = &mut self.live else { return };
        if live.target == target {
            return;
        }
        if let Some(old) = live.target {
            let mut offs = NoteBuffer::default();
            for pitch in 0..128u8 {
                if live.sounding[pitch as usize] {
                    offs.push(dsp::NoteOn::off(pitch).on_channel(live.channel[pitch as usize]));
                }
            }
            live.release = Some((old, offs));
        }
        live.down = [false; 128];
        live.sounding = [false; 128];
        live.sustain = false;
        live.target = target;
    }

    fn gather_live(&mut self) {
        use dsp::{Expression, ExpressionKind};
        let playing = self.playing;
        // What is played now is heard with the mix, so it goes down where the mix is heard.
        let (beat, lap) = self.heard(self.sounding());
        let Some(live) = &mut self.live else { return };
        live.notes.clear();
        live.expressions.clear();
        live.control_count = 0;
        let target = live.target;
        let report = |live_played: &mut Producer<Played>, pitch: u8, velocity: f32, expression: Option<(ExpressionKind, f32)>| {
            if let Some(track) = target {
                let _ = live_played.push(Played { track, pitch, velocity, beat, lap, playing, expression });
            }
        };
        // Expression on a member channel belongs to the note held there, if any.
        let held = |live: &Live, channel: u8| {
            let pitch = live.pitch_of[channel as usize & 15];
            (live.sounding[pitch as usize & 127] && live.channel[pitch as usize & 127] == channel).then_some(pitch)
        };
        let control = |live: &mut Live, message: [u8; 3]| {
            if live.control_count < MAX_CONTROLS {
                live.controls[live.control_count] = message;
                live.control_count += 1;
            }
        };
        while let Ok(event) = live.events.pop() {
            match event {
                LiveEvent::Note { channel, pitch, velocity } => {
                    let p = pitch as usize & 127;
                    if velocity > 0.0 {
                        if live.sounding[p] {
                            live.notes.push(dsp::NoteOn::off(pitch).on_channel(live.channel[p]));
                            report(&mut live.played, pitch, 0.0, None);
                        }
                        live.down[p] = true;
                        live.sounding[p] = true;
                        live.channel[p] = channel;
                        live.pitch_of[channel as usize & 15] = pitch;
                        live.notes.push(dsp::NoteOn::held(pitch, velocity).on_channel(channel));
                        report(&mut live.played, pitch, velocity, None);
                    } else {
                        live.down[p] = false;
                        if live.sounding[p] && !live.sustain {
                            live.sounding[p] = false;
                            live.notes.push(dsp::NoteOn::off(pitch).on_channel(live.channel[p]));
                            report(&mut live.played, pitch, 0.0, None);
                        }
                    }
                }
                LiveEvent::Control { controller: 64, value, .. } => {
                    live.sustain = value >= 64;
                    if !live.sustain {
                        for p in 0..128usize {
                            if live.sounding[p] && !live.down[p] {
                                live.sounding[p] = false;
                                live.notes.push(dsp::NoteOn::off(p as u8).on_channel(live.channel[p]));
                                report(&mut live.played, p as u8, 0.0, None);
                            }
                        }
                    }
                }
                LiveEvent::Control { channel, controller: 74, value } if channel > 0 => {
                    let value = value as f32 / 127.0;
                    live.expressions.push(Expression { channel, kind: ExpressionKind::Timbre, value });
                    if let Some(pitch) = held(live, channel) {
                        report(&mut live.played, pitch, 0.0, Some((ExpressionKind::Timbre, value)));
                    }
                }
                LiveEvent::Bend { channel, value } => {
                    let range = if channel > 0 { dsp::MPE_BEND_RANGE } else { 2.0 };
                    let semitones = (value as f32 - 8192.0) / 8192.0 * range;
                    live.expressions.push(Expression { channel, kind: ExpressionKind::Pitch, value: semitones });
                    if channel > 0 {
                        if let Some(pitch) = held(live, channel) {
                            report(&mut live.played, pitch, 0.0, Some((ExpressionKind::Pitch, semitones)));
                        }
                    } else {
                        control(live, event.message());
                    }
                }
                LiveEvent::Pressure { channel, value } => {
                    let value = value as f32 / 127.0;
                    live.expressions.push(Expression { channel, kind: ExpressionKind::Pressure, value });
                    if channel > 0
                        && let Some(pitch) = held(live, channel)
                    {
                        report(&mut live.played, pitch, 0.0, Some((ExpressionKind::Pressure, value)));
                    }
                    if channel == 0 {
                        control(live, event.message());
                    }
                }
                other => control(live, other.message()),
            }
        }
    }

    fn metronome(&mut self, from: f64, to: f64, len: usize, count: Option<u32>) {
        let bps = (to - from) / len.max(1) as f64;
        let mut next = from.ceil();
        if (from - from.round()).abs() < 1e-9 {
            next = from.round();
        }
        let sr = self.sample_rate;
        let block = &mut self.clicks;
        let at = |beat: f64| (((beat - from) / bps) as usize).min(len.saturating_sub(1));
        let mut trigger = if next < to && bps > 0.0 { Some((at(next), next)) } else { None };
        for i in 0..len {
            if let Some((index, beat)) = trigger
                && i == index
            {
                let accent = match count {
                    Some(bpb) => (beat.round() as i64).rem_euclid(bpb.max(1) as i64) == 0,
                    None => self.snapshot.bars.is_bar_line(beat.round()),
                };
                self.click = Click { t: 0.0, freq: if accent { 1600.0 } else { 1000.0 }, active: true };
                let following = beat + 1.0;
                trigger = if following < to { Some((at(following), following)) } else { None };
            }
            if self.click.active {
                let env = (-self.click.t * 90.0).exp();
                let v = (std::f32::consts::TAU * self.click.freq * self.click.t).sin() * env * 0.35;
                block.l[i] += v;
                block.r[i] += v;
                self.click.t += 1.0 / sr;
                if env < 1e-3 {
                    self.click.active = false;
                }
            }
        }
    }

    fn reset_all(&mut self, hard: bool) {
        for track in &mut self.snapshot.tracks {
            reset_track(track, hard);
        }
        reset_track(&mut self.snapshot.master, hard);
    }

    fn handle_commands(&mut self) {
        while let Ok(command) = self.commands.pop() {
            match command {
                Command::Play { count_in } => {
                    self.reset_all(false);
                    if count_in > 0.0 {
                        self.count_in = Some((count_in, 0.0));
                        self.shared.counting.store(true, Ordering::Release);
                    } else {
                        self.playing = true;
                        // A preview loop starts again with the song, in time with it.
                        let wait = self.frames_to_next_beat();
                        if let Some(p) = &mut self.preview {
                            p.at = -wait;
                        }
                    }
                    self.chase = true;
                    self.rounds = 0;
                }
                Command::Pause => {
                    self.playing = false;
                    self.count_in = None;
                    self.shared.counting.store(false, Ordering::Release);
                    self.reset_all(false);
                }
                Command::LiveTarget(target) => self.set_target(target),
                Command::PreviewLoop { buffer, frames, from, sync } => {
                    let at = if sync && self.playing && self.count_in.is_none() { -self.frames_to_next_beat() } else { (from % frames) as i64 };
                    self.preview = Some(PreviewLoop { buffer, frames: frames as i64, gain: self.shared.preview_gain(), at });
                }
                Command::PreviewStop => self.preview = None,
                Command::DeviceInput(reader) => {
                    let old = std::mem::replace(&mut self.inputs.device, reader);
                    self.inputs.put_away(old);
                }
                Command::SystemInput(reader) => {
                    let old = std::mem::replace(&mut self.inputs.system, reader);
                    self.inputs.put_away(old);
                }
                Command::Halt => {
                    stop_plugins(&mut self.snapshot);
                    self.halted = true;
                    self.shared.halted.store(true, Ordering::Release);
                }
                Command::Seek { beat, seq } => {
                    self.beat = beat.max(0.0);
                    self.history_len = 0;
                    self.reset_all(false);
                    self.shared.seq.store(seq, Ordering::Release);
                    self.chase = true;
                    self.rounds = 0;
                }
                Command::Snapshot(mut new) => {
                    // A note effect taken off its track ends what it made of the keys held.
                    for track in &mut self.snapshot.tracks {
                        let stays = |id| new.tracks.iter().any(|t| t.id == track.id && t.devices.iter().any(|d| d.id == id));
                        for slot in track.devices.iter_mut().filter(|d| !stays(d.id)) {
                            if let Some(Processor::NoteEffect(fx)) = &mut slot.processor {
                                fx.let_go(&mut track.state.let_go);
                            }
                        }
                    }
                    for track in &mut new.tracks {
                        migrate_track(track, &mut self.snapshot);
                    }
                    migrate_track(&mut new.master, &mut self.snapshot);
                    if new.click.len() == self.snapshot.click.len() {
                        std::mem::swap(&mut new.click, &mut self.snapshot.click);
                    }
                    stop_plugins(&mut self.snapshot);
                    let old = std::mem::replace(&mut self.snapshot, new);
                    if let Err(rtrb::PushError::Full(old)) = self.garbage.push(old) {
                        drop(old);
                    }
                }
            }
        }
    }

    /// How many frames from now the song's next beat is (none when it is on one).
    fn frames_to_next_beat(&self) -> i64 {
        let ahead = self.beat.ceil() - self.beat;
        if ahead < 1e-6 {
            return 0;
        }
        (crate::model::beats_to_seconds(ahead, self.snapshot.tempo) * self.sample_rate as f64).round() as i64
    }

    fn render_slice(&mut self, len: usize) {
        let beats_per_sample = crate::model::seconds_to_beats(1.0 / self.sample_rate as f64, self.snapshot.tempo);
        self.gather_live();
        // Stopped, a clock of its own keeps time for what plays live (an arpeggiator's steps), but
        // the song stays where the playhead is: automation and the meter are read there.
        let clock = if self.playing { self.beat } else { self.idle_beat };
        let at = self.beat;
        // Automation and modulators are on the grid: they are read where the playhead is written.
        let written = self.snapshot.swing.written(at);
        if !self.playing {
            self.idle_beat += len as f64 * beats_per_sample;
        }
        let ctx = Context {
            sample_rate: self.sample_rate,
            beat: clock,
            position: at,
            beats_per_sample,
            behind: (self.frame.saturating_sub(self.sounding()) + self.snapshot.latency as u64) as f64 * beats_per_sample,
            len,
            tempo: self.snapshot.tempo,
            playing: self.playing,
            frame: self.frame,
            scale: dsp::scale_at(&self.snapshot.scales, at).map_or(0, |s| s.mask()),
            swing: self.snapshot.swing.at(at),
            oversample: self.shared.oversample(),
        };
        let advancing = self.playing && self.count_in.is_none();
        self.remember(Heard { frame: self.frame, beat: self.beat, beats_per_sample: if advancing { beats_per_sample } else { 0.0 }, lap: self.lap });
        self.read_inputs(len);
        self.frame += len as u64;
        let end = self.beat + len as f64 * beats_per_sample;
        self.master.clear();
        let playing = self.playing;
        let (loop_start, loop_end) = self.snapshot.loop_range;
        let wrap = (self.snapshot.looping && loop_end > loop_start && ctx.beat < loop_end).then_some((loop_start, loop_end));
        let rounded = playing && self.wrap_from.is_some();
        let from = if playing { self.wrap_from.take().unwrap_or(ctx.beat) } else { ctx.beat };
        let chase = playing && self.count_in.is_none() && std::mem::take(&mut self.chase);
        for t in self.snapshot.tracks.iter_mut().filter(|t| t.fed) {
            t.state.bus.clear();
        }
        self.scopes.begin(f64::from_bits(self.shared.scope_window.load(Ordering::Relaxed)), self.shared.scope_buckets.load(Ordering::Relaxed) as usize);
        let order = std::mem::take(&mut self.snapshot.order);
        for &ti in &order {
            for j in 0..self.snapshot.tracks.get(ti).map_or(0, |t| t.devices.len()) {
                if let Some(src) = self.snapshot.tracks[ti].devices[j].sidechain {
                    let key = self.snapshot.tracks[src.track].taps[src.tap].block.clone();
                    let slot = &mut self.snapshot.tracks[ti].devices[j];
                    slot.key = key;
                    slot.key_delay.process(&mut slot.key, len);
                }
            }
            if self.snapshot.tracks.get(ti).is_some_and(|t| !t.ears.is_empty()) {
                let mut ears = std::mem::take(&mut self.snapshot.tracks[ti].ears);
                hear_others(&mut ears, ti, &self.snapshot.tracks, &ctx, &mut self.reports);
                self.snapshot.tracks[ti].ears = ears;
            }
            let taken = self.snapshot.tracks.get(ti).and_then(|t| t.takes).map(|(from, _)| self.snapshot.tracks[from.track].taps[from.tap].block.clone());
            let Some(track) = self.snapshot.tracks.get_mut(ti) else { continue };
            tap::begin(&mut track.taps);
            update_values(track, written);
            if track.fed {
                track.state.block = track.state.bus.clone();
            } else {
                track.state.block.clear();
            }
            if playing {
                let samples_per_beat = self.sample_rate as f64 * crate::model::seconds_per_beat(self.snapshot.tempo);
                let spb = crate::model::seconds_per_beat(self.snapshot.tempo);
                for region in &mut track.regions {
                    if region.end <= ctx.beat || region.start >= end {
                        continue;
                    }
                    let super::snapshot::Region { stretcher, buffer, markers, slices, offset, shift, gain, start, end: stop, fades, swing, was, .. } = region;
                    let Some(stretcher) = stretcher else { continue };
                    let rate = buffer.rate as f64;
                    let offset = *offset;
                    let shift = *shift;
                    let warped = markers.len() >= 2;
                    let start_at = *start;
                    let swing = swing.as_ref();
                    let map = |n: f64| -> f64 {
                        // Swung, the file plays faster and slower so its grid lands where it is heard.
                        let beat = offset
                            + match swing {
                                Some((swing, written)) => swing.written(start_at + n / samples_per_beat) - written,
                                None => n / samples_per_beat,
                            };
                        let seconds = if warped { crate::model::warp_source(markers, beat, spb) } else { beat * spb };
                        (seconds + shift) * rate
                    };
                    let n0 = ((ctx.beat - *start) * samples_per_beat).round() as i64;
                    let total = (*stop - *start) * samples_per_beat;
                    self.scratch.clear();
                    stretcher.render(buffer, n0, len, &map, slices, *gain, &mut self.scratch);
                    if let Some((was, faded)) = was.as_mut().filter(|(_, faded)| *faded < super::snapshot::CHANGED)
                        && !stretcher.blends()
                    {
                        // Its file came with other notes: from the one it was into it.
                        self.changing.clear();
                        stretcher.render(was, n0, len, &map, slices, *gain, &mut self.changing);
                        for j in 0..len {
                            let k = ((*faded + j) as f32 / super::snapshot::CHANGED as f32).min(1.0);
                            self.scratch.l[j] = self.changing.l[j] + (self.scratch.l[j] - self.changing.l[j]) * k;
                            self.scratch.r[j] = self.changing.r[j] + (self.scratch.r[j] - self.changing.r[j]) * k;
                        }
                        *faded += len;
                    }
                    let faded = !fades.is_empty();
                    for j in 0..len {
                        let n = (n0 + j as i64) as f64;
                        let mut env = (n / 64.0).min((total - n) / 64.0).clamp(0.0, 1.0) as f32;
                        if faded {
                            let beat = *start + n / samples_per_beat;
                            env *= fade(beat, fades);
                        }
                        track.state.block.l[j] += self.scratch.l[j] * env;
                        track.state.block.r[j] += self.scratch.r[j] * env;
                    }
                }
            }
            track.clips.process(&mut track.state.block, len);
            monitor(&self.inputs, taken.as_ref(), track, len, self.playing || self.count_in.is_some());
            self.notes_a.clear();
            if chase {
                let first = track.notes.partition_point(|(b, _)| *b < from);
                // Given from where they were struck: the note effects draw from there.
                for (_, note) in &track.notes[..first] {
                    if note.end > from + 1e-6 {
                        self.notes_a.push(*note);
                    }
                }
            }
            let ahead = lookahead(&mut track.devices, ctx.tempo);
            // How far past the block a clip's notes are known, on the way through the devices.
            let mut known = wrap.map_or(ahead, |(s, e)| ahead.min(e - s));
            // What comes round the loop is given from here on, before the song is there.
            let mut round = false;
            if playing {
                let ahead = known;
                let from = track.state.ahead.map_or(from.min(ctx.beat), |g| g.until(ctx.beat, wrap));
                // What is past the loop's end isn't this pass's, unless what comes is wanted ahead; and
                // never back over what was given when the lookahead was longer.
                let now = wrap.map_or(end, |(_, e)| end.min(e));
                let to = if ahead > 0.0 { end + ahead } else { now }.max(from);
                round = ahead > 0.0 && wrap.is_some_and(|(_, e)| from <= e && to > e);
                match wrap {
                    Some((s, e)) if to > e => {
                        gather(&track.notes, from, e, 0.0, &mut self.notes_a);
                        gather(&track.notes, from.max(e) - (e - s), to - (e - s), e - s, &mut self.notes_a);
                    }
                    _ => gather(&track.notes, from, to, 0.0, &mut self.notes_a),
                }
                track.state.ahead = (to > end).then_some(Given { far: to - end, round: wrap });
            } else {
                track.state.ahead = None;
            }
            self.expressions.clear();
            if playing {
                for e in track.expressions.iter().take_while(|e| e.start < end).filter(|e| e.end > ctx.beat) {
                    self.expressions.push(dsp::Expression { channel: e.channel, kind: e.kind, value: e.value(ctx.beat) });
                }
            }
            let mut controls: &[[u8; 3]] = &[];
            if let Some(live) = &mut self.live {
                if let Some((id, offs)) = &live.release
                    && *id == track.id
                {
                    for n in offs.as_slice() {
                        self.notes_a.push(*n);
                    }
                    live.release = None;
                }
                if live.target == Some(track.id) {
                    for n in live.notes.as_slice() {
                        self.notes_a.push(NoteOn { beat: ctx.beat, ..*n });
                    }
                    controls = &live.controls[..live.control_count];
                    for e in live.expressions.as_slice() {
                        self.expressions.push(*e);
                    }
                }
            }
            // The latest of each, for what follows it on devices that don't play notes apart (from
            // the next block).
            for e in self.expressions.as_slice() {
                match e.kind {
                    dsp::ExpressionKind::Pitch => track.state.expression[0] = e.value,
                    dsp::ExpressionKind::Pressure => track.state.expression[1] = e.value,
                    dsp::ExpressionKind::Timbre => track.state.expression[2] = (e.value - 0.5) * 2.0,
                    _ => {}
                }
            }
            let TrackSnapshot { devices, state, notes, taps, ears, .. } = track;
            let score = dsp::Score { bars: &self.snapshot.bars, scales: &self.snapshot.scales, round: wrap.filter(|_| playing), lap: self.rounds, known, wanted: 0.0 };
            if chase || round {
                let given = ahead_of_time(devices, ctx.tempo, known);
                if chase {
                    recall(devices, &ctx, &score, &self.snapshot.swing, notes, from, if rounded { given } else { 0 });
                }
                if round {
                    recall(&mut devices[..given], &ctx, &score, &self.snapshot.swing, notes, loop_start, 0);
                }
            }
            for n in state.let_go.as_slice() {
                self.notes_a.push(*n);
            }
            state.let_go.clear();
            for j in 0..devices.len() {
                let (slot, after) = devices[j..].split_first_mut().expect("a device");
                if let Some(Processor::NoteEffect(fx)) = &mut slot.processor {
                    if !slot.enabled {
                        // Switched off with keys held: what it made of them ends here, as their ends
                        // no longer pass through it.
                        fx.let_go(&mut self.notes_a);
                        continue;
                    }
                    self.notes_b.clear();
                    fx.follow(slot.pattern.as_ref());
                    let wanted = lookahead(after, ctx.tempo);
                    fx.process_in(&ctx, &dsp::Score { known, wanted, ..score }, &slot.values, &self.notes_a, &mut self.notes_b);
                    fx.express(&ctx, &mut self.expressions);
                    known = known_after(fx.as_mut(), &slot.values, ctx.tempo, known, wanted);
                    if let Some(tx) = self.flows.as_mut().filter(|_| self.shared.tapped(slot.id)) {
                        use super::note_fx::Seen;
                        if rounded {
                            let _ = tx.push((slot.id, Seen::Round(loop_end, loop_start)));
                        }
                        let (went_in, came_out) = (self.notes_a.as_slice().iter(), self.notes_b.as_slice().iter());
                        for seen in went_in.map(|n| Seen::In(*n)).chain(came_out.map(|n| Seen::Out(*n))) {
                            let _ = tx.push((slot.id, seen));
                        }
                        // Where it is, every fourth block: plenty for a picture.
                        if (ctx.frame / dsp::SLICE as u64).is_multiple_of(4) {
                            let _ = tx.push((slot.id, Seen::Now(ctx.beat + len as f64 * beats_per_sample, fx.arpeggio())));
                        }
                    }
                    std::mem::swap(&mut self.notes_a, &mut self.notes_b);
                }
            }
            if chase {
                // An instrument starts what began before playback did here.
                self.notes_a.as_mut_slice().iter_mut().filter(|n| !n.is_off()).for_each(|n| n.beat = n.beat.max(from));
            }
            let mut effects = Effects {
                taps: &mut self.taps,
                grains: &mut self.grains,
                bands: &mut self.bands,
                scratch: &mut self.between[..],
                scopes: &mut self.scopes,
                tap_input: &mut self.tap_input,
                shared: &self.shared,
                probes: &mut self.probes,
                notes: &self.notes_a,
                expressions: &self.expressions,
                controls,
                bars: &self.snapshot.bars,
                playing,
            };
            let at = (written, state.expression);
            for j in 0..devices.len() {
                if devices[j].branch.is_some() {
                    continue;
                }
                hear_own(ears, Listens::Before(j), &state.block, devices, at, &ctx, &mut self.reports);
                let slot = &mut devices[j];
                if !slot.enabled {
                    // An effect that is off lets through what comes to it; an instrument plays nothing.
                    if !slot.instrument {
                        tap::give(taps, At::Device(j), &state.block);
                    }
                    continue;
                }
                let mut outputs = None;
                match &mut slot.processor {
                    Some(Processor::Instrument(inst)) if !slot.outputs.is_empty() => {
                        effects.feed(inst.as_mut(), &slot.routes, slot.pattern.as_ref(), slot.kit.as_deref(), slot.zones.as_ref(), slot.cycle.as_ref(), slot.tuning.as_ref());
                        let mut blocks = std::mem::take(&mut slot.outputs);
                        blocks.iter_mut().for_each(Block::clear);
                        effects.play(inst.as_mut(), &slot.values, &slot.samples, &ctx, &mut blocks, true);
                        outputs = Some(blocks);
                    }
                    // Its input split into its outputs, which come back mixed in its place.
                    Some(Processor::Effect(fx)) if !slot.outputs.is_empty() => {
                        let mut blocks = std::mem::take(&mut slot.outputs);
                        fx.split(&ctx, &slot.values, &state.block, &mut blocks);
                        state.block.clear();
                        outputs = Some(blocks);
                    }
                    _ => effects.run(j, slot, &ctx, &mut state.block, taps),
                }
                project(slot, &ctx, &mut self.reports);
                // Each output through the parallel chain on it, then lined up and mixed in.
                let Some(mut blocks) = outputs else { continue };
                for (block, line) in blocks.iter_mut().zip(&mut slot.own) {
                    line.process(block, len);
                }
                for k in 0..devices.len() {
                    if let Some((source, output)) = devices[k].branch
                        && source == j
                        && let Some(block) = blocks.get_mut(output)
                    {
                        hear_own(ears, Listens::Before(k), block, devices, at, &ctx, &mut self.reports);
                        let fx = &mut devices[k];
                        if fx.enabled {
                            effects.run(k, fx, &ctx, block, taps);
                            project(fx, &ctx, &mut self.reports);
                        } else if !fx.instrument {
                            tap::give(taps, At::Device(k), block);
                        }
                    }
                }
                let slot = &mut devices[j];
                let mut own = Block::default();
                let into = if slot.apart { &mut own } else { &mut state.block };
                for (k, (block, delay)) in blocks.iter_mut().zip(&mut slot.output_delays).enumerate() {
                    match &mut slot.processor {
                        Some(Processor::Instrument(inst)) => inst.mix_output(&ctx, &slot.values, k, block),
                        Some(Processor::Effect(fx)) => fx.mix_output(&ctx, &slot.values, k, block),
                        _ => {}
                    }
                    tap::give(taps, At::Output(j, k), block);
                    delay.process(block, len);
                    mix(into, block, len);
                }
                slot.outputs = blocks;
                if slot.apart {
                    slot.beside.process(&mut state.block, len);
                    mix(&mut state.block, &own, len);
                    tap::give(taps, At::Device(j), &own);
                } else {
                    tap::give(taps, At::Device(j), &state.block);
                }
            }
            state.out = state.block.clone();
            tap::give(taps, At::Track, &state.out);
            hear_own(ears, Listens::After, &state.block, devices, at, &ctx, &mut self.reports);
            let gains = fader(track, &ctx, written);
            tap::give_faded(&mut track.taps, &track.state.out, gains, len);
            hear_within(&mut track.ears, ti, &track.taps, &ctx, &mut self.reports);
            track.delay.process(&mut track.state.block, len);
            if self.shared.metered(track.id) {
                send_metered(&mut self.metered, &track.state.block, len);
            }
            let (dest, out) = (track.dest, track.state.block.clone());
            match dest.and_then(|d| self.snapshot.tracks.get_mut(d)) {
                Some(group) => mix(&mut group.state.bus, &out, len),
                None => mix(&mut self.master, &out, len),
            }
            for k in 0..self.snapshot.tracks[ti].sends.len() {
                let TrackSnapshot { sends, state, ears, .. } = &mut self.snapshot.tracks[ti];
                let slot = &mut sends[k];
                if send(slot, &state.out, gains, state.expression, ears, &ctx, written, &mut self.scratch)
                    && let Some(to) = slot.dest.and_then(|d| self.snapshot.tracks.get_mut(d))
                {
                    mix(&mut to.state.bus, &self.scratch, len);
                }
            }
        }
        self.snapshot.order = order;
        self.record_inputs(ctx.frame, len);
        let master = &mut self.snapshot.master;
        hear_others(&mut master.ears, self.snapshot.tracks.len(), &self.snapshot.tracks, &ctx, &mut self.reports);
        update_values(master, written);
        master.state.block = self.master.clone();
        effects(master, &ctx, &self.snapshot.bars, written, &mut self.scopes, &mut self.reports);
        self.scopes.finish(&ctx);
        fader(master, &ctx, written);
        if self.shared.metered(master.id) {
            send_metered(&mut self.metered, &master.state.block, len);
        }
        if let Some(scope) = &mut self.scope {
            for i in 0..len {
                if scope.push([master.state.block.l[i], master.state.block.r[i]]).is_err() {
                    break;
                }
            }
        }

        if let Some((total, done)) = self.count_in {
            let after = done + len as f64 * beats_per_sample;
            let bpb = self.snapshot.bars.beats_per_bar(self.beat) as u32;
            self.metronome(done, after.min(total), len, Some(bpb));
            if after >= total {
                self.count_in = None;
                self.playing = true;
                // What was timed by the clock it was counted in on ends with that.
                self.release_clips();
                self.shared.counting.store(false, Ordering::Release);
            } else {
                self.count_in = Some((total, after));
            }
        } else if self.playing && self.snapshot.metronome {
            let from = self.beat;
            self.metronome(from, end, len, None);
        } else if self.click.active {
            self.metronome(0.5, 0.5, len, None);
        }
        self.snapshot.click.process(&mut self.clicks, len);
        let master = &mut self.snapshot.master.state.block;
        for i in 0..len {
            master.l[i] += self.clicks.l[i];
            master.r[i] += self.clicks.r[i];
        }
        self.clicks.clear();

        if self.playing && self.count_in.is_none() && playing {
            let (loop_start, loop_end) = self.snapshot.loop_range;
            let before = self.beat;
            self.beat = end;
            if self.snapshot.looping && loop_end > loop_start && before < loop_end && self.beat >= loop_end {
                self.beat = loop_start + (self.beat - loop_end);
                self.wrap_from = Some(loop_start);
                self.chase = true;
                self.lap += 1;
                self.rounds += 1;
                self.release_clips();
            }
        }
    }

    fn release_clips(&mut self) {
        for track in self.snapshot.tracks.iter_mut().chain(std::iter::once(&mut self.snapshot.master)) {
            for region in &mut track.regions {
                if let Some(s) = &mut region.stretcher {
                    s.reset();
                }
            }
            for slot in &mut track.devices {
                match &mut slot.processor {
                    Some(Processor::Instrument(i)) => i.release_timed(),
                    Some(Processor::Plugin(p)) => p.release_timed(),
                    Some(Processor::NoteEffect(n)) => n.release_timed(),
                    _ => {}
                }
            }
        }
    }

    fn slice_len(&self, remaining: usize) -> usize {
        let mut len = remaining.min(SLICE);
        let (start, end) = self.snapshot.loop_range;
        if self.playing && self.snapshot.looping && end > start && self.beat < end {
            let bps = crate::model::seconds_to_beats(1.0 / self.sample_rate as f64, self.snapshot.tempo);
            let to_end = ((end - self.beat) / bps).ceil() as usize;
            len = len.min(to_end.max(1));
        }
        len
    }

    fn publish_meters(&mut self) {
        let tracks = self.snapshot.tracks.iter_mut().chain(std::iter::once(&mut self.snapshot.master));
        for track in tracks {
            let peak = track.state.peak;
            track.state.peak = [0.0; 2];
            let _ = self.meters.push(Meter {
                id: track.id,
                peak,
            });
        }
    }

    pub fn process<T: SizedSample + FromSample<f32>>(&mut self, data: &mut [T]) {
        super::denormal::flush_to_zero();
        let started = Instant::now();
        self.handle_commands();
        if self.halted {
            for x in data.iter_mut() {
                *x = T::from_sample(0.0);
            }
            return;
        }
        let channels = self.channels.max(1);
        let frames = data.len() / channels;
        self.buffer_start = self.frame;
        self.inputs.now = Instant::now();
        let mut done = 0;
        // The preview's volume, which it glides to in about 10 ms rather than clicking.
        let (volume, glide) = (self.shared.preview_gain(), 1.0 - (-1.0 / (0.01 * self.sample_rate)).exp());
        while done < frames {
            let len = self.slice_len(frames - done);
            self.render_slice(len);
            let block = &self.snapshot.master.state.block;
            for i in 0..len {
                let (mut l, mut r) = (block.l[i], block.r[i]);
                if let Some(p) = &mut self.preview {
                    p.gain += (volume - p.gain) * glide;
                    if p.at >= 0 && (p.at as usize) < p.buffer.len() {
                        l += p.buffer.left[p.at as usize] * p.gain;
                        r += p.buffer.right[p.at as usize] * p.gain;
                    }
                    p.at += 1;
                    if p.at >= p.frames {
                        p.at = 0;
                    }
                }
                let l = dsp::soft_clip(l);
                let r = dsp::soft_clip(r);
                let frame = &mut data[(done + i) * channels..(done + i + 1) * channels];
                if channels == 1 {
                    frame[0] = T::from_sample((l + r) * 0.5);
                } else {
                    frame[0] = T::from_sample(l);
                    frame[1] = T::from_sample(r);
                    for x in frame.iter_mut().skip(2) {
                        *x = T::from_sample(0.0);
                    }
                }
            }
            done += len;
        }
        self.publish_meters();
        self.shared.preview_frame.store(self.preview.as_ref().map_or(-1, |p| p.at), Ordering::Relaxed);
        let (beat, lap) = self.heard(self.sounding());
        self.shared.playhead.store(beat.to_bits(), Ordering::Relaxed);
        self.shared.sounding.store(self.sounding(), Ordering::Relaxed);
        self.shared.lap.store(lap, Ordering::Release);
        let budget = frames as f32 / self.sample_rate;
        if budget > 0.0 {
            let load = started.elapsed().as_secs_f32() / budget;
            let previous = f32::from_bits(self.shared.load.load(Ordering::Relaxed));
            let smoothed = previous * 0.98 + load * 0.02;
            self.shared.load.store(smoothed.to_bits(), Ordering::Relaxed);
        }
    }
}
