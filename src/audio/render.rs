use std::sync::{Arc, Mutex};
use std::sync::atomic::Ordering;
use std::time::Instant;

use cpal::{FromSample, SizedSample};
use rtrb::{Consumer, Producer};

use super::crew::Crew;
use super::dsp::{self, Block, Context, NoteBuffer, NoteOn, Processor, SLICE};
use super::ears::{Ear, Listens, Reports};
use super::snapshot::{DelayLine, DeviceSlot, SendSlot, Snapshot, TrackSnapshot};
use super::{rest, Command, LiveEvent, Meter, PROGRAMS, Played, Shared, Tapped};
use super::input::{MOST_CHANNELS, Reader};
use super::recording::{Input, Piece};
use super::sink::Sink;
use super::tap::{self, At, Tap};
use crate::audio_data::AudioBuffer;
use crate::model::{Param, TrackInput, Turn, Uid};

#[cfg(test)]
pub mod profile {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::time::Instant;

    use crate::model::Uid;

    thread_local! {
        static SPENT: RefCell<HashMap<(Uid, u8), (u64, u64)>> = RefCell::new(HashMap::new());
        static ON: Cell<bool> = const { Cell::new(false) };
    }

    pub struct Timed(Option<(Uid, u8, Instant)>);

    impl Timed {
        pub fn new(id: Uid, kind: u8) -> Self {
            Self(ON.with(Cell::get).then(|| (id, kind, Instant::now())))
        }
    }

    impl Drop for Timed {
        fn drop(&mut self) {
            let Some((id, kind, at)) = self.0 else { return };
            let ns = at.elapsed().as_nanos() as u64;
            SPENT.with(|s| {
                let mut s = s.borrow_mut();
                let e = s.entry((id, kind)).or_default();
                e.0 += ns;
                e.1 += 1;
            });
        }
    }

    pub fn start() {
        SPENT.with(|s| s.borrow_mut().clear());
        ON.with(|on| on.set(true));
    }

    pub fn take() -> HashMap<(Uid, u8), (u64, u64)> {
        ON.with(|on| on.set(false));
        SPENT.with(|s| std::mem::take(&mut *s.borrow_mut()))
    }
}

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
    unclipped: bool,
    channels: usize,
    playing: bool,
    beat: f64,
    snapshot: Box<Snapshot>,
    commands: Consumer<Command>,
    garbage: Producer<Box<Snapshot>>,
    meters: Producer<Meter>,
    shared: Arc<Shared>,
    /// What each thread that plays tracks works with, this one's first.
    work: Vec<Work>,
    /// Those that help, when they are wanted; and whether they are now.
    crew: Option<Crew>,
    together: bool,
    /// They always are, rather than when there is much to do.
    eager: bool,
    master: Block,
    frame: u64,
    halted: bool,
    preview: Option<PreviewLoop>,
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
    sinks: Sinks,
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

/// What comes in: an input device's channels, the system's sound and what programs play, each read a
/// slice at a time into the bus, and handed over to be written while recording.
struct Inputs {
    device: Option<Box<Reader>>,
    system: Option<Box<Reader>>,
    programs: [Option<(crate::model::Playing, Box<Reader>)>; PROGRAMS],
    /// The device's channels, then the system's two, then two for each program.
    bus: Box<[[f32; SLICE]; MOST_CHANNELS + 2 + 2 * PROGRAMS]>,
    /// How long ago each was heard, in output frames, for this slice: the device, the system and the
    /// programs; None when it had nothing.
    ages: [Option<f64>; 2 + PROGRAMS],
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

    fn incoming(&self) -> Incoming<'_> {
        let programs = std::array::from_fn(|k| self.programs[k].as_ref().map(|(p, _)| *p));
        Incoming { bus: &self.bus[..], device: self.device_channels(), there: self.ages.map(|a| a.is_some()), programs, recording: self.recording }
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

/// What comes in during a slice, for the tracks to let through.
struct Incoming<'a> {
    bus: &'a [[f32; SLICE]],
    /// How many channels of it are the device's, and whether that, the system and each program had anything.
    device: usize,
    there: [bool; 2 + PROGRAMS],
    programs: [Option<crate::model::Playing>; PROGRAMS],
    recording: bool,
}

impl Incoming<'_> {
    /// The left and right channels of the bus `input` takes.
    fn pick(&self, input: TrackInput) -> Option<(usize, usize)> {
        if let Some(playing) = input.playing() {
            let k = self.programs.iter().position(|p| *p == Some(playing))?;
            let left = self.device + 2 + 2 * k;
            return self.there[2 + k].then_some((left, left + 1));
        }
        let (l, r) = input.channels(self.device)?;
        self.there[(l >= self.device) as usize].then_some((l, r))
    }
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
            slot.key_delay.go_on(&mut previous.key_delay);
            slot.meets.go_on(&mut previous.meets);
            slot.beside.go_on(&mut previous.beside);
            if let (Some(gather), Some(previous)) = (&mut slot.gather, &mut previous.gather) {
                gather.line.go_on(&mut previous.line);
            }
            let several = |lines: &mut [DelayLine], before: &mut [DelayLine]| lines.iter_mut().zip(before).for_each(|(line, before)| line.go_on(before));
            several(&mut slot.output_delays, &mut previous.output_delays);
            several(&mut slot.own, &mut previous.own);
            slot.switches = std::mem::take(&mut previous.switches);
            if let (Some(projector), Some(previous)) = (&mut slot.projector, &previous.projector) {
                projector.showed = previous.showed;
            }
            slot.rest = previous.rest;
            slot.rest.moved();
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
        new.delay.go_on(&mut old.delay);
        new.clips.go_on(&mut old.clips);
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
            // What the line before still holds is heard while it goes over.
            send.held = if old.held > 0 && old.delay.len() != send.delay.len() { old.held + old.delay.len() + send.delay.len() } else { old.held };
            send.delay.go_on(&mut old.delay);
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

pub(super) fn update_values(track: &mut TrackSnapshot, beat: f64) {
    let expression = track.state.expression;
    for slot in &mut track.devices {
        for &i in &slot.moving {
            let (value, source) = (&mut slot.values[i], &slot.params[i]);
            let now = source.at(beat, expression, &track.ears);
            if *value != now {
                *value = now;
                slot.rest.moved();
            }
        }
    }
}

/// Has the ears of the track at `to` hear what they listen to on others.
fn hear_others<'a>(ears: &mut [Ear], to: usize, track: impl Fn(usize) -> &'a TrackSnapshot, ctx: &Context, reports: &Reports) {
    for ear in ears {
        match ear.listens {
            Listens::To(from) if from.track != to => ear.hear_tap(&track(from.track).taps[from.tap], ctx, reports),
            Listens::Nothing => ear.hear(&Block::default(), ctx, reports),
            _ => {}
        }
    }
}

/// Has the ears of the track at `to` hear what they listen to on it, once it has played: what they
/// move goes by that from the next slice on.
fn hear_within(ears: &mut [Ear], to: usize, taps: &[Tap], ctx: &Context, reports: &Reports) {
    for ear in ears {
        if let Listens::To(from) = ear.listens
            && from.track == to
        {
            ear.hear_tap(&taps[from.tap], ctx, reports);
        }
    }
}

/// Tells what an instrument that has just played shows of its films.
fn project(slot: &mut DeviceSlot, ctx: &Context, reports: &Reports) {
    if let (Some(projector), Some(Processor::Instrument(inst))) = (&mut slot.projector, &slot.processor) {
        let film = inst.film(&projector.pads);
        projector.show(slot.id, film, ctx, reports);
    }
}

/// Has the ears that listen to their own track at `place` hear `block`, and moves what they move
/// for the devices yet to play, at `beat` as it is written.
fn hear_own(ears: &mut [Ear], place: Listens, block: &Block, devices: &mut [DeviceSlot], (beat, expression): (f64, [f32; 3]), ctx: &Context, reports: &Reports) {
    let mut moved = false;
    for ear in ears.iter_mut().filter(|e| e.listens == place) {
        ear.hear(block, ctx, reports);
        moved = true;
    }
    if !moved {
        return;
    }
    for slot in devices {
        for (i, source) in slot.moving.iter().map(|&i| (i, &slot.params[i])).filter(|(_, p)| p.follows()) {
            let value = &mut slot.values[i];
            let now = source.at(beat, expression, ears);
            if *value != now {
                *value = now;
                slot.rest.moved();
            }
        }
    }
}

/// The gain a level of `db` is: none from where it is off.
fn level(db: f32) -> f32 {
    if db <= Param::OFF + 0.1 { 0.0 } else { dsp::db_to_gain(db as f64) as f32 }
}

/// The gain at each sample of a slice, going evenly from one to another so a change makes no noise. From
/// none, which isn't a number, it is there at once.
pub(super) fn ramp(from: f32, to: f32, len: usize) -> impl Fn(usize) -> f32 {
    let from = if from.is_nan() { to } else { from };
    let step = (to - from) / len.max(1) as f32;
    move |i| from + step * (i + 1) as f32
}

fn mix(into: &mut Block, block: &Block, len: usize) {
    for i in 0..len {
        into.l[i] += block.l[i];
        into.r[i] += block.r[i];
    }
}

/// Puts into its `block` what a track sends to a return, `out` being what its devices play and `fader`
/// the gains of its fader. Says whether there is anything.
fn send(slot: &mut SendSlot, out: &Block, fader: [f32; 2], expression: [f32; 3], ears: &[Ear], ctx: &Context, beat: f64) -> bool {
    let amount = if slot.heard { level(slot.amount.at(beat, expression, ears)) } else { 0.0 };
    let target = if slot.pre { [amount; 2] } else { fader.map(|gain| gain * amount) };
    let from = std::mem::replace(&mut slot.gains, target);
    if from == [0.0; 2] && target == [0.0; 2] && slot.held == 0 {
        return false;
    }
    slot.held = if target == [0.0; 2] && from == target { slot.held.saturating_sub(ctx.len) } else { slot.delay.len() };
    let into = &mut slot.block;
    for (ch, (out, into)) in [(&out.l, &mut into.l), (&out.r, &mut into.r)].into_iter().enumerate() {
        let gain = ramp(from[ch], target[ch], ctx.len);
        for (i, (x, y)) in out.iter().zip(into).take(ctx.len).enumerate() {
            *y = x * gain(i);
        }
    }
    slot.delay.process(&mut slot.block, ctx.len);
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
fn send_metered(to: &Sink<[f32; 2]>, block: &Block, len: usize) {
    to.with(|tx| {
        let n = len.min(tx.slots());
        if let Ok(mut chunk) = tx.write_chunk(n) {
            let (a, b) = chunk.as_mut_slices();
            for (i, slot) in a.iter_mut().chain(b.iter_mut()).enumerate() {
                *slot = [block.l[i], block.r[i]];
            }
            chunk.commit_all();
        }
    });
}

/// Tells an effect about to run how long it rested before.
fn wake(rest: &mut rest::Rest, fx: &mut dyn dsp::Effect) {
    match rest.wakes() {
        0 => {}
        samples => fx.rested(samples),
    }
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
    sinks: &'a Sinks,
    /// Where an instrument renders the stretches between its notes, one block an output.
    scratch: &'a mut [Block],
    tap_input: &'a mut Block,
    shared: &'a Shared,
    notes: &'a NoteBuffer,
    expressions: &'a dsp::ExpressionBuffer,
    controls: &'a [[u8; 3]],
    bars: &'a crate::model::Bars,
    playing: bool,
}

impl Sinks {
    /// Tells the app whether the device in `slot` rests, when that changed.
    fn rest(&self, slot: &mut DeviceSlot) {
        if self.rests.on() {
            let id = slot.id;
            slot.rest.tell(|resting| {
                let mut there = false;
                self.rests.with(|tx| there = tx.push((id, resting)).is_ok());
                there
            });
        }
    }

    fn scope(&self, id: Uid, gather: &mut super::scope::Gather, block: &Block, ctx: &Context) {
        if let Ok(mut scopes) = self.scopes.lock() {
            scopes.feed(id, gather, block, ctx);
        }
    }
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
                if !slot.rest.rests(!self.notes.as_slice().is_empty(), inst.rests(ctx, &slot.values), ctx) {
                    // Apart from what is there, to know what comes of it.
                    let mut own = Block::default();
                    self.play(inst.as_mut(), &slot.values, &slot.samples, ctx, std::slice::from_mut(&mut own), false);
                    slot.rest.ran(dsp::peak(&own, len), len);
                    mix(block, &own, len);
                }
                if let Some(p) = inst.probe()
                    && (self.playing || p.output > SILENT)
                {
                    self.sinks.probes.push((slot.id, p));
                }
                if self.sinks.grains.on() && self.pictured(slot.id, ctx) {
                    for osc in 0..crate::model::poly::OSC_COUNT {
                        if let Some(view) = inst.grains(osc) {
                            self.sinks.grains.push((slot.id, osc, view));
                        }
                    }
                }
            }
            Some(Processor::Effect(fx)) => {
                let watched = self.sinks.taps.on() && self.shared.tapped(slot.id);
                if watched {
                    self.tap_input.l[..len].copy_from_slice(&block.l[..len]);
                    self.tap_input.r[..len].copy_from_slice(&block.r[..len]);
                }
                let heard = dsp::peak(block, len);
                let keyed = slot.sidechain.is_some() && dsp::peak(&slot.key, len) > rest::SILENT;
                fx.hear(ctx, self.notes.as_slice());
                if slot.rest.rests(heard > rest::SILENT || keyed, fx.rests(ctx, &slot.values, &slot.samples), ctx) {
                    block.clear();
                } else {
                    wake(&mut slot.rest, fx.as_mut());
                    fx.comes_late(slot.late);
                    fx.follow_bars(self.bars);
                    if let Some(cycle) = &slot.cycle {
                        fx.follow(cycle);
                    }
                    fx.follow_shapes(&slot.shapes);
                    fx.process_with(ctx, &slot.values, block, slot.sidechain.map(|_| &slot.key), &slot.samples);
                    slot.rest.ran(dsp::peak(block, len), len);
                }
                if let Some(gather) = &mut slot.gather {
                    self.sinks.scope(slot.id, gather, block, ctx);
                }
                // While the song plays, or for a while after sound came in or out of it.
                slot.hearing = if heard.max(dsp::peak(block, len)) > SILENT { (ctx.sample_rate * HEARING) as u32 } else { slot.hearing.saturating_sub(len as u32) };
                let live = self.playing || slot.hearing > 0;
                if watched && live {
                    let frame = |b: &Block, i: usize| [b.l[i], b.r[i]];
                    let shown = fx.shown().unwrap_or(block);
                    let at = |i: usize, late: u32| ctx.swing.written(ctx.beat + (i as f64 - late as f64) * ctx.beats_per_sample);
                    self.sinks.taps.with(|tx| {
                        for i in 0..len {
                            let at = ctx.playing.then(|| [at(i, slot.late), at(i, slot.late + slot.latency)]);
                            if tx.push(Tapped { device: slot.id, input: frame(self.tap_input, i), output: frame(shown, i), at }).is_err() {
                                break;
                            }
                        }
                    });
                }
                if live
                    && let Some(p) = if slot.rest.resting() { fx.probe_resting(ctx) } else { fx.probe() }
                {
                    self.sinks.probes.push((slot.id, p));
                }
                if live && self.pictured(slot.id, ctx) {
                    if let Some(view) = fx.bands().filter(|_| self.sinks.bands.on()) {
                        self.sinks.bands.push((slot.id, view));
                    }
                    if let Some(view) = fx.grains().filter(|_| self.sinks.grains.on()) {
                        self.sinks.grains.push((slot.id, 0, view));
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
                block.only_numbers(len);
                slot.rest.set_resting(plugin.resting());
            }
            _ => {}
        }
        self.sinks.rest(slot);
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
fn monitor(inputs: &Incoming, taken: Option<&Block>, track: &mut TrackSnapshot, len: usize, playing: bool) {
    if !track.monitor.hears(track.armed, playing, inputs.recording) {
        return;
    }
    if let Some(taken) = taken {
        mix(&mut track.state.block, taken, len);
    }
    let Some((l, r)) = inputs.pick(track.input).filter(|_| !track.input.is_video()) else { return };
    for i in 0..len {
        track.state.block.l[i] += inputs.bus[l][i];
        track.state.block.r[i] += inputs.bus[r][i];
    }
}

/// A slice as it is played, for all the tracks alike.
struct Slice<'a> {
    ctx: Context,
    /// Where automation and modulators are read: the playhead as it is written.
    written: f64,
    /// Where notes are taken from, where the slice ends, and the loop, while the song is before its end.
    from: f64,
    end: f64,
    wrap: Option<(f64, f64)>,
    loop_range: (f64, f64),
    playing: bool,
    /// The song has just come round its loop; notes that go on from before are to be started.
    rounded: bool,
    chase: bool,
    /// It plays or is counted in.
    sounds: bool,
    rounds: u32,
    bars: &'a crate::model::Bars,
    scales: &'a [(f64, Option<crate::model::Scale>)],
    swing: &'a crate::model::Swing,
    live: Option<Playing<'a>>,
    incoming: Incoming<'a>,
    shared: &'a Shared,
    sinks: &'a Sinks,
}

/// What is played live in a slice, and on which track; and the ends of notes on the one before.
struct Playing<'a> {
    target: Option<Uid>,
    notes: &'a NoteBuffer,
    expressions: &'a dsp::ExpressionBuffer,
    controls: &'a [[u8; 3]],
    release: Option<(Uid, &'a NoteBuffer)>,
}

/// Where what is told of the sound for the app's pictures goes.
#[derive(Default)]
struct Sinks {
    /// The sound of the track the Meters panel shows.
    metered: Sink<[f32; 2]>,
    /// The Scope devices' sound, for the Scope panel.
    scopes: Mutex<super::scope::Tap>,
    probes: Sink<(Uid, super::Probe)>,
    /// Which devices rest from now on and which no longer do.
    rests: Sink<(Uid, bool)>,
    taps: Sink<Tapped>,
    /// Watched devices' grains, for their pictures.
    grains: Sink<(Uid, usize, super::grains::GrainView)>,
    /// What the Audio modulators and Visualizers hear.
    reports: Reports,
    /// Watched effects' bands, for their editors' pictures.
    bands: Sink<(Uid, super::vocoder::BandView)>,
    /// What goes through watched note effects.
    flows: Sink<(Uid, super::note_fx::Seen)>,
}

/// What one thread that plays tracks works with.
struct Work {
    notes_a: NoteBuffer,
    notes_b: NoteBuffer,
    expressions: dsp::ExpressionBuffer,
    scratch: Block,
    /// What a region would play from the file it read before (see `Region::was`).
    changing: Block,
    /// Where an instrument renders between its notes: a block for each of the most outputs one has.
    between: Box<[Block; MOST_OUTPUTS]>,
    tap_input: Block,
}

impl Work {
    fn new() -> Self {
        Self {
            notes_a: NoteBuffer::default(),
            notes_b: NoteBuffer::default(),
            expressions: dsp::ExpressionBuffer::default(),
            scratch: Block::default(),
            changing: Block::default(),
            between: Box::new(std::array::from_fn(|_| Block::default())),
            tap_input: Block::default(),
        }
    }
}

/// Things of which each thread has some to itself while a slice is played: the tracks, and what the
/// threads work with.
struct Apart<'a, T> {
    first: *mut T,
    len: usize,
    _of: std::marker::PhantomData<&'a mut [T]>,
}

// SAFETY: a thread has one to itself or only reads it, as `get` and `peek` ask.
unsafe impl<T: Send> Sync for Apart<'_, T> {}

impl<'a, T> Apart<'a, T> {
    fn new(of: &'a mut [T]) -> Self {
        Self { first: of.as_mut_ptr(), len: of.len(), _of: std::marker::PhantomData }
    }

    /// # Safety
    /// No other thread has or reads the one at `i` meanwhile, nor does this one otherwise.
    #[allow(clippy::mut_from_ref)]
    unsafe fn get(&self, i: usize) -> &mut T {
        assert!(i < self.len);
        unsafe { &mut *self.first.add(i) }
    }

    /// # Safety
    /// No thread has the one at `i` to itself meanwhile.
    unsafe fn peek(&self, i: usize) -> &T {
        assert!(i < self.len);
        unsafe { &*self.first.add(i) }
    }
}

/// The other tracks, as the one being played may look at them: the plan has those it takes something of
/// played before it, or not until it has been.
struct Others<'a> {
    tracks: &'a Apart<'a, TrackSnapshot>,
    but: usize,
}

impl Others<'_> {
    fn peek(&self, i: usize) -> &TrackSnapshot {
        assert!(i != self.but);
        // SAFETY: whatever goes from one track to another is an edge of the project's graph, and those
        // are the plan's ties: neither end of one is played while the other is.
        unsafe { self.tracks.peek(i) }
    }

    /// What came out of a tap last; `own` being this track's.
    fn tap(&self, from: tap::From, own: &[Tap]) -> Block {
        if from.track == self.but { own[from.tap].block.clone() } else { self.peek(from.track).taps[from.tap].block.clone() }
    }
}

/// Gives the device in `slot` of the track at `ti` what keys it from that track, whose `taps` have it by now.
fn own_key(slot: &mut DeviceSlot, ti: usize, taps: &[Tap], len: usize) {
    if let Some(from) = slot.sidechain.filter(|from| from.track == ti) {
        slot.key = taps[from.tap].block.clone();
        slot.key_delay.process(&mut slot.key, len);
    }
}

/// Plays what is on the track at `ti`, or the master, past its note effects: its instruments, with what goes
/// into them in `effects`, and its effects over what is in its block, up to its fader. Gives the fader's gains.
fn play_devices(ti: usize, track: &mut TrackSnapshot, effects: &mut Effects, ctx: &Context, written: f64) -> [f32; 2] {
    let (len, reports) = (ctx.len, &effects.sinks.reports);
    let TrackSnapshot { devices, state, taps, ears, .. } = track;
    let at = (written, state.expression);
    for j in 0..devices.len() {
        if devices[j].branch.is_some() {
            continue;
        }
        #[cfg(test)]
        let _timed = profile::Timed::new(devices[j].id, 0);
        hear_own(ears, Listens::Before(j), &state.block, devices, at, ctx, reports);
        let slot = &mut devices[j];
        own_key(slot, ti, taps, len);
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
                if !slot.rest.rests(!effects.notes.as_slice().is_empty(), inst.rests(ctx, &slot.values), ctx) {
                    effects.play(inst.as_mut(), &slot.values, &slot.samples, ctx, &mut blocks, true);
                    slot.rest.ran(blocks.iter().map(|b| dsp::peak(b, len)).fold(0.0, f32::max), len);
                }
                outputs = Some(blocks);
            }
            // Its input split into its outputs, which come back mixed in its place.
            Some(Processor::Effect(fx)) if !slot.outputs.is_empty() => {
                let mut blocks = std::mem::take(&mut slot.outputs);
                if slot.rest.rests(dsp::peak(&state.block, len) > rest::SILENT, fx.rests(ctx, &slot.values, &slot.samples), ctx) {
                    blocks.iter_mut().for_each(Block::clear);
                } else {
                    wake(&mut slot.rest, fx.as_mut());
                    fx.split(ctx, &slot.values, &state.block, &mut blocks);
                    slot.rest.ran(blocks.iter().map(|b| dsp::peak(b, len)).fold(0.0, f32::max), len);
                }
                state.block.clear();
                outputs = Some(blocks);
            }
            _ => effects.run(j, slot, ctx, &mut state.block, taps),
        }
        effects.sinks.rest(slot);
        project(slot, ctx, reports);
        // Each output through the parallel chain on it, then lined up and mixed in.
        let Some(mut blocks) = outputs else { continue };
        for (block, line) in blocks.iter_mut().zip(&mut slot.own) {
            line.process(block, len);
        }
        let mut own = Block::default();
        let turns = std::mem::take(&mut devices[j].turns);
        for turn in &turns {
            match *turn {
                Turn::Device(k) => {
                    let Some(block) = devices[k].branch.and_then(|(_, output)| blocks.get_mut(output)) else { continue };
                    devices[k].meets.process(block, len);
                    hear_own(ears, Listens::Before(k), block, devices, at, ctx, reports);
                    let fx = &mut devices[k];
                    own_key(fx, ti, taps, len);
                    if fx.enabled {
                        effects.run(k, fx, ctx, block, taps);
                        project(fx, ctx, reports);
                    } else if !fx.instrument {
                        tap::give(taps, At::Device(k), block);
                    }
                }
                Turn::Output(k) => {
                    let slot = &mut devices[j];
                    let (Some(block), Some(delay)) = (blocks.get_mut(k), slot.output_delays.get_mut(k)) else { continue };
                    match &mut slot.processor {
                        Some(Processor::Instrument(inst)) => inst.mix_output(ctx, &slot.values, k, block),
                        Some(Processor::Effect(fx)) => fx.mix_output(ctx, &slot.values, k, block),
                        _ => {}
                    }
                    tap::give(taps, At::Output(j, k), block);
                    if let Some(mix) = slot.mix {
                        slot.switches.weigh(ctx, k, [1.0; 2], mix.heard(&slot.values, k), block);
                    }
                    delay.process(block, len);
                    mix(if slot.apart { &mut own } else { &mut state.block }, block, len);
                }
            }
        }
        let slot = &mut devices[j];
        (slot.turns, slot.outputs) = (turns, blocks);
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
    hear_own(ears, Listens::After, &state.block, devices, at, ctx, reports);
    let gains = fader(track, ctx, written);
    tap::give_faded(&mut track.taps, &track.state.out, gains, len);
    hear_within(&mut track.ears, ti, &track.taps, ctx, reports);
    gains
}

/// Plays a slice of the track at `ti`, all that goes into it having been played.
fn play_track(ti: usize, track: &mut TrackSnapshot, tracks: &Others, slice: &Slice, work: &mut Work) {
    #[cfg(test)]
    let _timed = profile::Timed::new(track.id, 1);
    let Slice { ctx, written, from, end, wrap, loop_range: (loop_start, loop_end), playing, rounded, chase, .. } = *slice;
    let (len, beats_per_sample) = (ctx.len, ctx.beats_per_sample);
    for slot in &mut track.devices {
        // One on this track is still to be played (see `own_key`).
        if let Some(from) = slot.sidechain.filter(|from| from.track != ti) {
            slot.key = tracks.peek(from.track).taps[from.tap].block.clone();
            slot.key_delay.process(&mut slot.key, len);
        }
    }
    hear_others(&mut track.ears, ti, |i| tracks.peek(i), &ctx, &slice.sinks.reports);
    let taken = track.takes.map(|(from, _)| tracks.tap(from, &track.taps));
    tap::begin(&mut track.taps);
    update_values(track, written);
    if track.fed {
        track.state.block.clear();
        for feed in &track.feeds {
            let from = tracks.peek(feed.track);
            match feed.send {
                None => mix(&mut track.state.block, &from.state.block, len),
                Some(k) if from.sends[k].sent => mix(&mut track.state.block, &from.sends[k].block, len),
                Some(_) => {}
            }
        }
    } else {
        track.state.block.clear();
    }
    if playing {
        let samples_per_beat = ctx.sample_rate as f64 * crate::model::seconds_per_beat(ctx.tempo);
        let spb = crate::model::seconds_per_beat(ctx.tempo);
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
            work.scratch.clear();
            stretcher.render(buffer, n0, len, &map, slices, *gain, &mut work.scratch);
            if let Some((was, faded)) = was.as_mut().filter(|(_, faded)| *faded < super::snapshot::CHANGED)
                && !stretcher.blends()
            {
                // Its file came with other notes: from the one it was into it.
                work.changing.clear();
                stretcher.render(was, n0, len, &map, slices, *gain, &mut work.changing);
                for j in 0..len {
                    let k = ((*faded + j) as f32 / super::snapshot::CHANGED as f32).min(1.0);
                    work.scratch.l[j] = work.changing.l[j] + (work.scratch.l[j] - work.changing.l[j]) * k;
                    work.scratch.r[j] = work.changing.r[j] + (work.scratch.r[j] - work.changing.r[j]) * k;
                }
                *faded += len;
            }
            let faded = !fades.is_empty();
            // Where it is cut it fades for a moment, so it doesn't click. Played from where
            // its file begins it isn't cut there, and keeps its attack.
            let whole = n0 < 64 && map(0.0).abs() < 0.5;
            for j in 0..len {
                let n = (n0 + j as i64) as f64;
                let rise = if whole && n >= 0.0 { 1.0 } else { n / 64.0 };
                let mut env = rise.min((total - n) / 64.0).clamp(0.0, 1.0) as f32;
                if faded {
                    let beat = *start + n / samples_per_beat;
                    env *= fade(beat, fades);
                }
                track.state.block.l[j] += work.scratch.l[j] * env;
                track.state.block.r[j] += work.scratch.r[j] * env;
            }
        }
    }
    track.clips.process(&mut track.state.block, len);
    monitor(&slice.incoming, taken.as_ref(), track, len, slice.sounds);
    tap::give(&mut track.taps, At::Before, &track.state.block);
    work.notes_a.clear();
    if chase {
        let first = track.notes.partition_point(|(b, _)| *b < from);
        // Given from where they were struck: the note effects draw from there.
        for (_, note) in &track.notes[..first] {
            if note.end > from + 1e-6 {
                work.notes_a.push(*note);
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
                gather(&track.notes, from, e, 0.0, &mut work.notes_a);
                gather(&track.notes, from.max(e) - (e - s), to - (e - s), e - s, &mut work.notes_a);
            }
            _ => gather(&track.notes, from, to, 0.0, &mut work.notes_a),
        }
        track.state.ahead = (to > end).then_some(Given { far: to - end, round: wrap });
    } else {
        track.state.ahead = None;
    }
    work.expressions.clear();
    if playing {
        for e in track.expressions.iter().take_while(|e| e.start < end).filter(|e| e.end > ctx.beat) {
            work.expressions.push(dsp::Expression { channel: e.channel, kind: e.kind, value: e.value(ctx.beat) });
        }
    }
    let mut controls: &[[u8; 3]] = &[];
    if let Some(live) = &slice.live {
        if let Some((id, offs)) = live.release
            && id == track.id
        {
            for n in offs.as_slice() {
                work.notes_a.push(*n);
            }
        }
        if live.target == Some(track.id) {
            for n in live.notes.as_slice() {
                work.notes_a.push(NoteOn { beat: ctx.beat, ..*n });
            }
            controls = live.controls;
            for e in live.expressions.as_slice() {
                work.expressions.push(*e);
            }
        }
    }
    // The latest of each, for what follows it on devices that don't play notes apart (from
    // the next block).
    for e in work.expressions.as_slice() {
        match e.kind {
            dsp::ExpressionKind::Pitch => track.state.expression[0] = e.value,
            dsp::ExpressionKind::Pressure => track.state.expression[1] = e.value,
            dsp::ExpressionKind::Timbre => track.state.expression[2] = (e.value - 0.5) * 2.0,
            _ => {}
        }
    }
    let TrackSnapshot { devices, state, notes, .. } = track;
    let score = dsp::Score { bars: slice.bars, scales: slice.scales, round: wrap.filter(|_| playing), lap: slice.rounds, known, wanted: 0.0 };
    if chase || round {
        let given = ahead_of_time(devices, ctx.tempo, known);
        if chase {
            recall(devices, &ctx, &score, slice.swing, notes, from, if rounded { given } else { 0 });
        }
        if round {
            recall(&mut devices[..given], &ctx, &score, slice.swing, notes, loop_start, 0);
        }
    }
    for n in state.let_go.as_slice() {
        work.notes_a.push(*n);
    }
    state.let_go.clear();
    for j in 0..devices.len() {
        let (slot, after) = devices[j..].split_first_mut().expect("a device");
        if let Some(Processor::NoteEffect(fx)) = &mut slot.processor {
            if !slot.enabled {
                // Switched off with keys held: what it made of them ends here, as their ends
                // no longer pass through it.
                fx.let_go(&mut work.notes_a);
                continue;
            }
            work.notes_b.clear();
            fx.follow(slot.pattern.as_ref());
            let wanted = lookahead(after, ctx.tempo);
            fx.process_in(&ctx, &dsp::Score { known, wanted, ..score }, &slot.values, &work.notes_a, &mut work.notes_b);
            fx.express(&ctx, &mut work.expressions);
            known = known_after(fx.as_mut(), &slot.values, ctx.tempo, known, wanted);
            if slice.sinks.flows.on() && slice.shared.tapped(slot.id) {
                let flows = &slice.sinks.flows;
                use super::note_fx::Seen;
                if rounded {
                    flows.push((slot.id, Seen::Round(loop_end, loop_start)));
                }
                let (went_in, came_out) = (work.notes_a.as_slice().iter(), work.notes_b.as_slice().iter());
                for seen in went_in.map(|n| Seen::In(*n)).chain(came_out.map(|n| Seen::Out(*n))) {
                    flows.push((slot.id, seen));
                }
                // Where it is, every fourth block: plenty for a picture.
                if (ctx.frame / dsp::SLICE as u64).is_multiple_of(4) {
                    flows.push((slot.id, Seen::Now(ctx.beat + len as f64 * beats_per_sample, fx.arpeggio())));
                }
            }
            std::mem::swap(&mut work.notes_a, &mut work.notes_b);
        }
    }
    if chase {
        // An instrument starts what began before playback did here.
        work.notes_a.as_mut_slice().iter_mut().filter(|n| !n.is_off()).for_each(|n| n.beat = n.beat.max(from));
    }
    let mut effects = Effects {
        sinks: slice.sinks,
        scratch: &mut work.between[..],
        tap_input: &mut work.tap_input,
        shared: slice.shared,
        notes: &work.notes_a,
        expressions: &work.expressions,
        controls,
        bars: slice.bars,
        playing,
    };
    let gains = play_devices(ti, track, &mut effects, &ctx, written);
    track.delay.process(&mut track.state.block, len);
    if slice.shared.metered(track.id) {
        send_metered(&slice.sinks.metered, &track.state.block, len);
    }
    let TrackSnapshot { sends, state, ears, .. } = track;
    for slot in sends {
        slot.sent = send(slot, &state.out, gains, state.expression, ears, &ctx, written);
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
            work: vec![Work::new()],
            unclipped: false,
            crew: None,
            together: false,
            eager: false,
            master: Block::default(),
            frame: 0,
            halted: false,
            preview: None,
            idle_beat: 0.0,
            count_in: None,
            lap: 0,
            rounds: 0,
            chase: false,
            wrap_from: None,
            live: None,
            scope: None,
            sinks: Sinks::default(),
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
                programs: Default::default(),
                bus: Box::new([[0.0; SLICE]; MOST_CHANNELS + 2 + 2 * PROGRAMS]),
                ages: [None; 2 + PROGRAMS],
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
        let Inputs { device: reader, system, programs, bus, ages, .. } = &mut self.inputs;
        ages[0] = reader.as_mut().and_then(|r| r.read(len, now, &mut bus[..r.channels]));
        let (_, rest) = bus.split_at_mut(device);
        let pairs = std::iter::once(system.as_mut()).chain(programs.iter_mut().map(|p| p.as_mut().map(|(_, r)| r)));
        for ((k, reader), pair) in pairs.enumerate().zip(rest.chunks_exact_mut(2)) {
            ages[1 + k] = reader.and_then(|r| r.read(len, now, pair));
            if ages[1 + k].is_none() {
                pair.iter_mut().for_each(|c| c[..len].fill(0.0));
            }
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
        let sources: [Option<(usize, Input, usize, usize)>; 2 + PROGRAMS] = std::array::from_fn(|k| match k {
            0 => Some((0, Input::Device, 0, device)),
            1 => Some((1, Input::System, device, 2)),
            k => self.inputs.programs[k - 2].as_ref().map(|(p, _)| (k, Input::Program(*p), device + 2 * (k - 1), 2)),
        });
        for (k, source, from, width) in sources.into_iter().flatten() {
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

    /// Lets out what is louder than full scale as it is.
    pub fn unclipped(&mut self) {
        self.unclipped = true;
    }

    /// Has `crew` help with the tracks: always, or when there is much to do. It sounds the same.
    pub fn share(&mut self, crew: Option<Crew>, eager: bool) {
        self.work.resize_with(crew.as_ref().map_or(1, Crew::lanes), Work::new);
        (self.crew, self.eager, self.together) = (crew, eager, eager);
    }

    fn scopes(&mut self) -> &mut super::scope::Tap {
        self.sinks.scopes.get_mut().unwrap_or_else(|e| e.into_inner())
    }

    pub fn connect_scope(&mut self, scope: Producer<[f32; 2]>) {
        self.scope = Some(scope);
    }

    pub fn connect_metered(&mut self, metered: Producer<[f32; 2]>) {
        self.sinks.metered = metered.into();
    }

    pub fn connect_scopes(&mut self, scopes: Producer<super::scope::Point>) {
        self.scopes().connect(scopes);
    }

    pub fn connect_probes(&mut self, probes: Producer<(Uid, super::Probe)>) {
        self.sinks.probes = probes.into();
    }

    pub fn connect_rests(&mut self, rests: Producer<(Uid, bool)>) {
        self.sinks.rests = rests.into();
    }

    pub fn connect_grains(&mut self, grains: Producer<(Uid, usize, super::grains::GrainView)>) {
        self.sinks.grains = grains.into();
    }

    pub fn connect_heard(&mut self, reports: Reports) {
        self.sinks.reports = reports;
    }

    pub fn connect_bands(&mut self, bands: Producer<(Uid, super::vocoder::BandView)>) {
        self.sinks.bands = bands.into();
    }

    pub fn connect_flows(&mut self, flows: Producer<(Uid, super::note_fx::Seen)>) {
        self.sinks.flows = flows.into();
    }

    pub fn connect_taps(&mut self, taps: Producer<Tapped>) {
        self.sinks.taps = taps.into();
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
                        if !self.eager && let Some(crew) = &mut self.crew {
                            crew.starts();
                            self.together = true;
                        }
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
                Command::ProgramInput(k, program) => {
                    if let Some(slot) = self.inputs.programs.get_mut(k) {
                        let old = std::mem::replace(slot, program);
                        self.inputs.put_away(old.map(|(_, r)| r));
                    }
                }
                Command::Halt => {
                    stop_plugins(&mut self.snapshot);
                    // It goes back, with the plugins' processors in it: the driver may keep this for a while yet.
                    let old = std::mem::replace(&mut self.snapshot, Snapshot::empty());
                    let _ = self.garbage.push(old);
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
                    new.click.go_on(&mut self.snapshot.click);
                    if self.eager {
                        // Rendered to a file it is all there from the first sample, as when it goes on playing.
                        for track in new.tracks.iter_mut().chain([&mut new.master]) {
                            track.state.gains = [f32::NAN; 2];
                            track.sends.iter_mut().for_each(|send| send.gains = [f32::NAN; 2]);
                        }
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
        #[cfg(test)]
        let _timed = profile::Timed::new(Uid(0), 3);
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
        let (window, buckets) = (f64::from_bits(self.shared.scope_window.load(Ordering::Relaxed)), self.shared.scope_buckets.load(Ordering::Relaxed) as usize);
        let late = self.snapshot.latency;
        self.scopes().begin(window, buckets, late);
        let live = self.live.as_ref().map(|live| Playing {
            target: live.target,
            notes: &live.notes,
            expressions: &live.expressions,
            controls: &live.controls[..live.control_count],
            release: live.release.as_ref().map(|(id, offs)| (*id, offs)),
        });
        let Snapshot { bars, scales, swing, tracks, plan, .. } = &mut *self.snapshot;
        let slice = Slice {
            ctx,
            written,
            from,
            end,
            wrap,
            loop_range: (loop_start, loop_end),
            playing,
            rounded,
            chase,
            sounds: self.playing || self.count_in.is_some(),
            rounds: self.rounds,
            bars,
            scales,
            swing,
            live,
            incoming: self.inputs.incoming(),
            shared: &self.shared,
            sinks: &self.sinks,
        };
        let ends = slice.live.as_ref().and_then(|l| l.release).is_some_and(|(id, _)| tracks.iter().any(|t| t.id == id));
        let (tracks, work) = (Apart::new(tracks), Apart::new(&mut self.work));
        let play = |ti: usize, lane: usize| {
            // SAFETY: each track is played once, by one thread, and each thread has a lane of its own.
            // What else looks at a track is another tied to it, which the plan keeps from being played
            // at the same time.
            let (track, work) = unsafe { (tracks.get(ti), work.get(lane)) };
            play_track(ti, track, &Others { tracks: &tracks, but: ti }, &slice, work);
        };
        match self.crew.as_mut().filter(|_| self.together) {
            Some(crew) => crew.play(plan, &play),
            None => plan.order().iter().for_each(|ti| play(*ti, 0)),
        }
        if ends && let Some(live) = &mut self.live {
            live.release = None;
        }
        for &ti in &self.snapshot.mixed {
            mix(&mut self.master, &self.snapshot.tracks[ti].state.block, len);
        }
        self.record_inputs(ctx.frame, len);
        let master = &mut self.snapshot.master;
        hear_others(&mut master.ears, self.snapshot.tracks.len(), |i| &self.snapshot.tracks[i], &ctx, &self.sinks.reports);
        update_values(master, written);
        master.state.block = self.master.clone();
        // No notes come to the master.
        let work = &mut self.work[0];
        work.notes_a.clear();
        work.expressions.clear();
        let mut effects = Effects {
            sinks: &self.sinks,
            scratch: &mut work.between[..],
            tap_input: &mut work.tap_input,
            shared: &self.shared,
            notes: &work.notes_a,
            expressions: &work.expressions,
            controls: &[],
            bars: &self.snapshot.bars,
            playing,
        };
        {
            #[cfg(test)]
            let _timed = profile::Timed::new(Uid(0), 2);
            play_devices(self.snapshot.tracks.len(), master, &mut effects, &ctx, written);
        }
        self.scopes().finish(&ctx);
        let master = &mut self.snapshot.master;
        if self.shared.metered(master.id) {
            send_metered(&self.sinks.metered, &master.state.block, len);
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
        if let Some(crew) = self.crew.as_ref().filter(|_| self.together) {
            crew.wake(&self.snapshot.plan);
        }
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
                if !self.unclipped {
                    (l, r) = (dsp::soft_clip(l), dsp::soft_clip(r));
                }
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
        if let Some(crew) = self.crew.as_ref().filter(|_| self.together) {
            crew.rest();
        }
        self.publish_meters();
        self.shared.preview_frame.store(self.preview.as_ref().map_or(-1, |p| p.at), Ordering::Relaxed);
        let (beat, lap) = self.heard(self.sounding());
        self.shared.tell_heard(beat, self.inputs.now);
        self.shared.playhead.store(beat.to_bits(), Ordering::Relaxed);
        self.shared.sounding.store(self.sounding(), Ordering::Relaxed);
        self.shared.lap.store(lap, Ordering::Release);
        let budget = frames as f32 / self.sample_rate;
        if budget > 0.0 {
            let load = started.elapsed().as_secs_f32() / budget;
            let previous = f32::from_bits(self.shared.load.load(Ordering::Relaxed));
            let smoothed = previous * 0.98 + load * 0.02;
            self.shared.load.store(smoothed.to_bits(), Ordering::Relaxed);
            if !self.eager && self.together && let Some(crew) = &mut self.crew {
                crew.adapt(load, budget);
            }
            // With little to do, waking the others costs more than they save; while the song plays the crew
            // sees to that itself.
            self.together = self.crew.is_some() && (self.eager || self.playing || smoothed > if self.together { 0.05 } else { 0.2 });
        }
    }
}
