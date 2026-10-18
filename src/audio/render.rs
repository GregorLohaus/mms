use std::f32::consts::FRAC_PI_4;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use cpal::{FromSample, SizedSample};
use rtrb::{Consumer, Producer};

use super::dsp::{self, Block, Context, NoteBuffer, Processor, SLICE};
use super::snapshot::{Snapshot, TrackSnapshot};
use super::{Command, Meter, Shared};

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
    master: Block,
    frame: u64,
    halted: bool,
    preview: Option<(Consumer<f32>, f32)>,
    scratch: Block,
}

fn take_processor(old: &mut Snapshot, id: crate::model::Uid) -> Option<Processor> {
    old.tracks
        .iter_mut()
        .chain(std::iter::once(&mut old.master))
        .flat_map(|t| t.devices.iter_mut())
        .find(|d| d.id == id)
        .and_then(|d| d.processor.take())
}

fn take_stretcher(old: &mut Snapshot, id: crate::model::Uid, mode: crate::model::StretchMode) -> Option<Box<dyn super::stretch::Stretcher>> {
    old.tracks
        .iter_mut()
        .flat_map(|t| t.regions.iter_mut())
        .find(|r| r.id == id && r.mode == mode && r.stretcher.is_some())
        .and_then(|r| r.stretcher.take())
}

fn migrate_track(new: &mut TrackSnapshot, old: &mut Snapshot) {
    for region in &mut new.regions {
        if region.stretcher.is_none() {
            region.stretcher = take_stretcher(old, region.id, region.mode);
        }
    }
    for slot in &mut new.devices {
        if slot.processor.is_none() {
            slot.processor = take_processor(old, slot.id);
        }
    }
    let state = if old.master.id == new.id {
        Some(&mut old.master.state)
    } else {
        old.tracks.iter_mut().find(|t| t.id == new.id).map(|t| &mut t.state)
    };
    if let Some(state) = state {
        std::mem::swap(&mut new.state, state);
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

fn reset_track(track: &mut TrackSnapshot, hard: bool) {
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
    for slot in &mut track.devices {
        for (value, source) in slot.values.iter_mut().zip(&slot.params) {
            *value = source.at(beat);
        }
    }
}

fn fader(track: &mut TrackSnapshot, ctx: &Context) {
    let db = track.volume.at(ctx.beat);
    let gain = if db <= -59.9 || !track.audible { 0.0 } else { dsp::db_to_gain(db) };
    let pan = (track.pan.at(ctx.beat) / 100.0).clamp(-1.0, 1.0);
    let angle = (pan + 1.0) * FRAC_PI_4;
    let target = [
        gain * angle.cos() * std::f32::consts::SQRT_2,
        gain * angle.sin() * std::f32::consts::SQRT_2,
    ];
    let state = &mut track.state;
    let n = ctx.len.max(1) as f32;
    for (ch, target) in target.into_iter().enumerate() {
        let start = state.gains[ch];
        let step = (target - start) / n;
        let data = if ch == 0 { &mut state.block.l } else { &mut state.block.r };
        let mut peak = state.peak[ch];
        for (i, x) in data.iter_mut().take(ctx.len).enumerate() {
            *x *= start + step * (i + 1) as f32;
            peak = peak.max(x.abs());
        }
        state.peak[ch] = peak;
        state.gains[ch] = target;
    }
}

fn effects(track: &mut TrackSnapshot, ctx: &Context) {
    let TrackSnapshot { devices, state, .. } = track;
    for slot in devices.iter_mut().filter(|s| s.enabled) {
        match &mut slot.processor {
            Some(Processor::Effect(fx)) => fx.process(ctx, &slot.values, &mut state.block),
            Some(Processor::Plugin(plugin)) => plugin.process(ctx, &[], &slot.values, &mut state.block),
            _ => {}
        }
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
            master: Block::default(),
            frame: 0,
            halted: false,
            preview: None,
            scratch: Block::default(),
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
                Command::Play => self.playing = true,
                Command::Pause => {
                    self.playing = false;
                    self.reset_all(false);
                }
                Command::Preview(samples, gain) => self.preview = Some((samples, gain)),
                Command::PreviewStop => self.preview = None,
                Command::Halt => {
                    stop_plugins(&mut self.snapshot);
                    self.halted = true;
                    self.shared.halted.store(true, Ordering::Release);
                }
                Command::Seek { beat, seq } => {
                    self.beat = beat.max(0.0);
                    self.reset_all(false);
                    self.shared.seq.store(seq, Ordering::Release);
                }
                Command::Snapshot(mut new) => {
                    for track in &mut new.tracks {
                        migrate_track(track, &mut self.snapshot);
                    }
                    migrate_track(&mut new.master, &mut self.snapshot);
                    stop_plugins(&mut self.snapshot);
                    let old = std::mem::replace(&mut self.snapshot, new);
                    if let Err(rtrb::PushError::Full(old)) = self.garbage.push(old) {
                        drop(old);
                    }
                }
            }
        }
    }

    fn render_slice(&mut self, len: usize) {
        let beats_per_sample = self.snapshot.tempo / 60.0 / self.sample_rate as f64;
        let ctx = Context {
            sample_rate: self.sample_rate,
            beat: self.beat,
            beats_per_sample,
            len,
            tempo: self.snapshot.tempo,
            playing: self.playing,
            frame: self.frame,
        };
        self.frame += len as u64;
        let end = self.beat + len as f64 * beats_per_sample;
        self.master.clear();
        let playing = self.playing;
        for track in &mut self.snapshot.tracks {
            update_values(track, ctx.beat);
            track.state.block.clear();
            if playing {
                let samples_per_beat = self.sample_rate as f64 * 60.0 / self.snapshot.tempo;
                let spb = 60.0 / self.snapshot.tempo;
                for region in &mut track.regions {
                    if region.end <= ctx.beat || region.start >= end {
                        continue;
                    }
                    let super::snapshot::Region { stretcher, buffer, markers, slices, offset, gain, start, end: stop, .. } = region;
                    let Some(stretcher) = stretcher else { continue };
                    let rate = buffer.rate as f64;
                    let offset = *offset;
                    let warped = markers.len() >= 2;
                    let map = |n: f64| -> f64 {
                        let beat = offset + n / samples_per_beat;
                        let seconds = if warped { crate::model::warp_source(markers, beat, spb) } else { beat * spb };
                        seconds * rate
                    };
                    let n0 = ((ctx.beat - *start) * samples_per_beat).round() as i64;
                    let total = (*stop - *start) * samples_per_beat;
                    self.scratch.clear();
                    stretcher.render(buffer, n0, len, &map, slices, *gain, &mut self.scratch);
                    for j in 0..len {
                        let n = (n0 + j as i64) as f64;
                        let env = (n / 64.0).min((total - n) / 64.0).clamp(0.0, 1.0) as f32;
                        track.state.block.l[j] += self.scratch.l[j] * env;
                        track.state.block.r[j] += self.scratch.r[j] * env;
                    }
                }
            }
            self.notes_a.clear();
            if playing {
                let first = track.notes.partition_point(|(b, _)| *b < ctx.beat);
                for (b, note) in &track.notes[first..] {
                    if *b >= end {
                        break;
                    }
                    self.notes_a.push(*note);
                }
            }
            let TrackSnapshot { devices, state, .. } = track;
            if playing {
                for slot in devices.iter_mut().filter(|s| s.enabled) {
                    if let Some(Processor::NoteEffect(fx)) = &mut slot.processor {
                        self.notes_b.clear();
                        fx.process(&ctx, &slot.values, &self.notes_a, &mut self.notes_b);
                        std::mem::swap(&mut self.notes_a, &mut self.notes_b);
                    }
                }
            }
            for slot in devices.iter_mut().filter(|s| s.enabled) {
                match &mut slot.processor {
                    Some(Processor::Instrument(inst)) => {
                        for note in self.notes_a.as_slice() {
                            inst.note_on(*note, &slot.values);
                        }
                        inst.render(&ctx, &slot.values, &mut state.block);
                    }
                    Some(Processor::Effect(fx)) => fx.process(&ctx, &slot.values, &mut state.block),
                    Some(Processor::Plugin(plugin)) => {
                        plugin.process(&ctx, self.notes_a.as_slice(), &slot.values, &mut state.block)
                    }
                    _ => {}
                }
            }
            fader(track, &ctx);
            for i in 0..len {
                self.master.l[i] += track.state.block.l[i];
                self.master.r[i] += track.state.block.r[i];
            }
        }
        let master = &mut self.snapshot.master;
        update_values(master, ctx.beat);
        master.state.block = self.master.clone();
        effects(master, &ctx);
        fader(master, &ctx);

        if self.playing {
            let (loop_start, loop_end) = self.snapshot.loop_range;
            let before = self.beat;
            self.beat = end;
            if self.snapshot.looping && loop_end > loop_start && before < loop_end && self.beat >= loop_end {
                self.beat = loop_start + (self.beat - loop_end);
                self.reset_all(false);
            }
        }
    }

    fn slice_len(&self, remaining: usize) -> usize {
        let mut len = remaining.min(SLICE);
        let (start, end) = self.snapshot.loop_range;
        if self.playing && self.snapshot.looping && end > start && self.beat < end {
            let bps = self.snapshot.tempo / 60.0 / self.sample_rate as f64;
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
        let mut done = 0;
        while done < frames {
            let len = self.slice_len(frames - done);
            self.render_slice(len);
            let block = &self.snapshot.master.state.block;
            for i in 0..len {
                let (mut l, mut r) = (block.l[i], block.r[i]);
                if let Some((samples, gain)) = &mut self.preview
                    && samples.slots() >= 2
                    && let (Ok(a), Ok(b)) = (samples.pop(), samples.pop())
                {
                    l += a * *gain;
                    r += b * *gain;
                }
                let l = l.clamp(-1.0, 1.0);
                let r = r.clamp(-1.0, 1.0);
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
        self.shared.playhead.store(self.beat.to_bits(), Ordering::Relaxed);
        let budget = frames as f32 / self.sample_rate;
        if budget > 0.0 {
            let load = started.elapsed().as_secs_f32() / budget;
            let previous = f32::from_bits(self.shared.load.load(Ordering::Relaxed));
            let smoothed = previous * 0.98 + load * 0.02;
            self.shared.load.store(smoothed.to_bits(), Ordering::Relaxed);
        }
    }
}
