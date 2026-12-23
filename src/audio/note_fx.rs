//! The built-in note effects: what turns the notes on a track into others before its instrument.

use super::dsp::{Context, NoteBuffer, NoteEffect, NoteOn, param};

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
        while i < self.held.as_slice().len() {
            if self.held.as_slice()[i].end <= ctx.beat {
                self.held.remove(i);
            } else {
                i += 1;
            }
        }
        for n in input.as_slice() {
            if n.is_off() {
                if let Some(j) = self.held.as_slice().iter().position(|h| h.pitch == n.pitch && h.end.is_infinite()) {
                    self.held.remove(j);
                }
            } else if !self.held.as_slice().iter().any(|h| h.pitch == n.pitch) {
                self.held.push(*n);
            }
        }
        self.held.as_mut_slice().sort_unstable_by_key(|n| n.pitch);
        let held = self.held.as_slice();
        if held.is_empty() {
            return;
        }

        // The steps are on the grid, so they swing: stepped straight, heard swung.
        let groove = ctx.swing;
        let end = ctx.beat + ctx.len as f64 * ctx.beats_per_sample;
        let mut t = step_after(ctx.beat, step_len, &groove);
        while t < end {
            let count = held.len() * octaves;
            let index = (self.step as usize) % count;
            let note = held[index % held.len()];
            let octave = (index / held.len()) as i32;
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
