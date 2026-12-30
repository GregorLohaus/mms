//! The Sampler: every note a voice reading up to eight samples at once (its zones, laid out over the
//! keys and velocities in `model::sampler`), at any pitch and round their loops (`sample`), through a
//! filter, two envelopes and an LFO of its own. The slices of a loop are zones too, a key each.
//!
//! An Instrument Script reads its samples the same way, each part that plays one a zone (`Set::of_script`).
//!
//! What it plays is made ready off the audio thread, as a `Set`: the samples decoded, their halvings
//! and loops made. A new one is taken up between blocks; notes sounding go on, in the zone they play
//! as it is set now.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use super::dsp::{Block, Context, Expression, Glides, Instrument, NoteOn, Ramp, Route, Routes, SLICE, note_seed, param};
use super::grains::{GrainSettings, GrainView, Granulator};
use super::filter::{self, Drive, Filter, FilterState};
use super::heard::Film;
use super::oversample::{self, Decimator};
use super::sample::{self, Loop, LoopAt, Round, SampleMips};
use super::voices::{self, EnvShape, Envelope, Keys, LEAST_RELEASE, Lfo, Note, STEAL_FADE, STRETCH, Took, lfo_rate, ms, pan_gains};
use crate::audio_data::AudioBuffer;
use crate::media_cache::MediaCache;
use crate::model::filter::{COMB, KINDS};
use crate::model::sampler::{self as model, LAYERS, LoopMode, Play, Slicing, Zone};
use crate::model::{MediaRef, Uid, poly};
use crate::script::instrument::{self, Looping};

/// How many notes sound at once, and how many that play their samples to the end whatever the note
/// does; and how many more slots there are of each for those taken for new ones to fade out in.
const NOTES: usize = 48;
const WHOLE: usize = 32;
const SPARE: usize = 16;
/// The most parameters notes' expressions move.
const ROUTES: usize = 64;
/// How long a note that starts inside its sample takes to come in, in seconds: where a hit starts
/// there, so it stays as sharp, and where it cuts into what sounds on, which clicked that fast (see
/// `Playing::comes_in`). What ends where it starts goes out past there as it comes in, so the slices
/// of a loop played one after another are the loop again.
const EDGE: f64 = 0.0005;
const INTO: f64 = 0.004;
/// How long on either side of where a note starts it is told by which of the two that is, in seconds.
const AROUND: f64 = 0.006;
/// How long going over from a loop to what comes after it takes, in seconds.
const LEAVE: f64 = 0.005;
/// How long going out at a zone's end takes, in seconds.
const TAIL: f64 = 0.01;
/// How far back what a zone goes out with is taken from, in seconds, and how much of what is before
/// its end is held against what is before there.
const BACK: [f64; 2] = [0.012, 0.03];
const ALIKE: f64 = 0.004;
/// Over how many places from left to right grains are spread.
const SPREAD: usize = 8;
/// How many octaves the filter's envelope, its LFO and velocity move it at full.
const ENV_OCTAVES: f64 = 6.0;
const LFO_OCTAVES: f64 = 3.0;
const VELOCITY_OCTAVES: f64 = 4.0;
/// Round robins start over from a turn of their own this often, in beats: so a song played from the
/// middle, or rendered, comes to take the same turns as one played from its start.
const TURNS: f64 = 4.0;

/// A zone as the voices play it: its settings, in frames of its sample, and the sample itself.
pub struct Playing {
    zone: Zone,
    film: bool,
    /// Whether it is played from its end to its start: where it is is then how far it is from there.
    backwards: bool,
    sample: Arc<SampleMips>,
    looped: Option<Arc<Loop>>,
    rate: f64,
    start: f64,
    /// Where it ends, an `EDGE` before the sample does at the latest.
    end: f64,
    /// How far before its end the sound is most like it is there: it goes out with what came after
    /// that, as what comes after its end may be the next hit, and the start of one ticks.
    back: f64,
    loop_start: f64,
    gains: [f64; 2],
}

impl Playing {
    fn new(zone: &Zone, backwards: bool, sample: Arc<SampleMips>, looped: Option<Arc<Loop>>) -> Self {
        let rate = sample.buffer().rate as f64;
        let len = sample.buffer().len() as f64;
        let (l, r) = pan_gains(zone.pan as f64 / 100.0);
        let gain = 10f64.powf(zone.gain as f64 / 20.0);
        let end = zone.end.map_or(len, |e| e * rate).min(len - EDGE * rate).max(0.0);
        let mut new = Self {
            zone: zone.clone(),
            film: zone.media.as_ref().is_some_and(|m| m.is_film()),
            backwards,
            looped,
            rate,
            start: (zone.start * rate).min(end),
            end,
            back: 1.0,
            loop_start: (zone.loop_start * rate).round(),
            gains: [gain * l, gain * r],
            sample,
        };
        new.back = new.most_alike();
        new
    }

    /// Both sides of the frame `pos` into it, silent outside its file.
    fn frame(&self, pos: isize) -> [f32; 2] {
        let buffer = self.sample.buffer();
        let at = if self.backwards { buffer.len() as isize - 1 - pos } else { pos };
        usize::try_from(at).ok().filter(|at| *at < buffer.len()).map_or([0.0; 2], |at| [buffer.left[at], buffer.right[at]])
    }

    /// See `back`. Never from before its start.
    fn most_alike(&self) -> f64 {
        let end = self.end.floor() as isize;
        let whole = (self.end - self.start.max(0.0)).max(1.0);
        let [least, most] = [(BACK[0] * self.rate).min(whole / 2.0).max(1.0), (BACK[1] * self.rate).min(whole).max(1.0)];
        // Some of the frames are enough to tell.
        let held: Vec<(isize, [f32; 2])> = (0..32).map(|k| end - (k as f64 * ALIKE * self.rate / 32.0) as isize).map(|at| (at, self.frame(at))).collect();
        let apart = |back: isize| {
            let of = |(at, [l, r]): &(isize, [f32; 2])| {
                let [bl, br] = self.frame(at - back);
                (l - bl).powi(2) + (r - br).powi(2)
            };
            held.iter().map(of).sum::<f32>()
        };
        (least as isize..=most as isize).map(|back| (back, apart(back))).min_by(|a, b| a.1.total_cmp(&b.1)).map_or(1.0, |(back, _)| back as f64)
    }

    /// How long a note that starts `pos` frames in takes to come in, in seconds: the longer the less
    /// steep what follows is against what is before, up to as steep, where no hit starts there. By how
    /// steep they are, not how loud, a hat over a bass is one too.
    fn comes_in(&self, pos: f64) -> f64 {
        let (at, around) = (pos.floor() as isize, (AROUND * self.rate) as isize);
        let steepest = |from: isize, to: isize| (from..to).map(|i| (self.frame(i), self.frame(i + 1))).fold(0f32, |m, (a, b)| m.max((b[0] - a[0]).abs()).max((b[1] - a[1]).abs())) as f64;
        let (before, after) = (steepest(at - around, at), steepest(at, at + around));
        let x = if after > 0.0 { (before / after * 2.0 - 0.5).clamp(0.0, 1.0) } else { 0.0 };
        EDGE + (INTO - EDGE) * x
    }

    /// How many of its frames there are to a second.
    pub(super) fn rate(&self) -> f64 {
        self.rate
    }

    pub(super) fn id(&self) -> usize {
        self.zone.id as usize
    }

    /// Its zone's id where it is a film.
    pub(super) fn film(&self) -> Option<u32> {
        self.film.then_some(self.zone.id)
    }

    /// How far from its start to its end `from` is, that being from 0 to 1 of the whole file.
    pub(super) fn share(&self, from: f64) -> f64 {
        let from = if self.backwards { 1.0 - from } else { from }.clamp(0.0, 1.0) * self.sample.buffer().len() as f64;
        (from - self.start) / (self.end - self.start).max(1.0)
    }

    pub(super) fn sample(&self) -> &SampleMips {
        &self.sample
    }

    /// Both sides of it `pos` frames in, moving `step` a sample.
    fn read(&self, pos: f64, step: f64) -> (f64, f64) {
        self.sample.read(sample::fine(), self.placed(pos), step)
    }

    /// Where in the file `pos` frames into what is played is.
    fn placed(&self, pos: f64) -> f64 {
        if self.backwards { self.sample.buffer().len() as f64 - 1.0 - pos } else { pos }
    }

    /// How many of its frames go by a second at `pitch`, `cents` further up.
    fn speed(&self, pitch: f64, cents: f64) -> f64 {
        let semitones = (pitch - self.zone.root as f64) * self.zone.track as f64 / 100.0 + (self.zone.tune as f64 + cents) / 100.0;
        self.rate * 2f64.powf(semitones / 12.0)
    }
}

/// From 0 to 1 as `x` does, slowly at both ends: what comes in by it and what goes out by it make one.
fn eased(x: f64) -> f64 {
    x * x * (3.0 - 2.0 * x)
}

/// How many of the samples sounding an editor is told of.
const HEADS: usize = 24;

/// Everything a Sampler plays, and which of it each key does.
#[derive(Default)]
pub struct Set {
    device: Uid,
    zones: Vec<Arc<Playing>>,
    keys: Vec<Vec<u16>>,
    /// Where in their zones the samples sounding are, for the editor's pictures: a key, a zone (from
    /// 1; 0 for none) and seconds, in 8, 16 and 32 bits.
    heads: [AtomicU64; HEADS],
}

/// A sample sounding: the zone it is of, the key that plays it, and where in the file it is, in
/// seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Head {
    pub zone: u32,
    pub key: u8,
    pub at: f32,
}

impl Set {
    /// Says what sounds: written on the audio thread, for whoever looks.
    pub(super) fn show(&self, sounding: impl Iterator<Item = (usize, u8, f64)>) {
        let mut sounding = sounding.map(|(zone, key, at)| (key as u64) << 48 | (zone as u64 + 1) << 32 | (at as f32).to_bits() as u64);
        for head in &self.heads {
            head.store(sounding.next().unwrap_or(0), Ordering::Relaxed);
        }
    }

    /// Its zone `id`, and where that is among them.
    pub(super) fn zone(&self, id: usize) -> Option<(usize, &Arc<Playing>)> {
        self.zones.iter().enumerate().find(|(_, p)| p.zone.id as usize == id)
    }

    fn shown(&self) -> impl Iterator<Item = Head> {
        self.heads.iter().filter_map(|head| {
            let head = head.load(Ordering::Relaxed);
            let zone = ((head >> 32) as usize & 0xffff).checked_sub(1)?;
            Some(Head { zone: self.zones.get(zone)?.zone.id, key: (head >> 48) as u8, at: f32::from_bits(head as u32) })
        })
    }
}

/// What `device` has sounding now.
pub fn heads(device: Uid) -> Vec<Head> {
    let kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    kept.sets.iter().rfind(|set| set.device == device).map_or_else(Vec::new, |set| set.shown().collect())
}

/// Where a zone loops, in whole frames of a sample at `rate`, `frames` long: its file's own frames, so
/// a loop said by one goes round exactly there.
fn loop_at(zone: &Zone, rate: f64, frames: usize) -> Option<LoopAt> {
    let round = match zone.looping {
        // A sample that plays to its end whatever its note does has to come to it.
        _ if zone.play != Play::Held => return None,
        LoopMode::Off => return None,
        LoopMode::PingPong => Round::PingPong,
        LoopMode::Forward | LoopMode::UntilRelease => Round::Forward,
    };
    let start = (zone.loop_start * rate).round() as usize;
    let end = zone.loop_end.or(zone.end).map_or(frames, |e| (e * rate).round() as usize).min(frames);
    (end >= start + sample::SHORTEST_LOOP).then_some(LoopAt { start, end, fade: (zone.loop_fade * rate).round() as usize, round })
}

/// Whether a zone is ever played so much faster than its sample that what is above the output's
/// Nyquist frequency folds back unless it is read from its halvings: an octave more than its highest
/// key asks for, for the bends.
fn wants_halvings(zone: &Zone, rate: f64, output: f64) -> bool {
    let settings = crate::config::settings();
    let factor = settings.oversampling.factor().min(settings.render_oversampling.factor()).min(2) as f64;
    let up = (zone.keys[1] as f64 - zone.root as f64) * zone.track as f64 / 100.0 + zone.tune as f64 / 100.0 + 12.0;
    rate * 2f64.powf(up / 12.0) / (output * factor) > 1.25
}

/// What was made and may still be playing. It is let go of here, on the thread that makes it, once
/// nothing plays it: never by the audio thread, which would free its samples.
#[derive(Default)]
struct Kept {
    sets: Vec<Arc<Set>>,
    /// Every version of a zone, by its device, whether it is a slice, and its id.
    zones: HashMap<(Uid, bool, u32), Vec<Arc<Playing>>>,
}

static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(Mutex::default);

impl Kept {
    fn let_go(&mut self) {
        // A set holds its zones: those nothing plays go first.
        self.sets.retain(|s| Arc::strong_count(s) > 1);
        self.zones.retain(|_, versions| {
            versions.retain(|p| Arc::strong_count(p) > 1);
            !versions.is_empty()
        });
    }
}

/// Lets go of what no Sampler plays any more.
pub fn let_go() {
    KEPT.lock().unwrap_or_else(|e| e.into_inner()).let_go();
}

impl Set {
    /// What `device`'s `sampler` plays, of what `media` has ready: what it hasn't is on its way, and
    /// `MediaCache::generation` changes once it is there. Asked for again unchanged, it is the same.
    pub fn new(device: Uid, sampler: &model::Sampler, media: &mut MediaCache) -> Arc<Self> {
        let sliced = heard(&sampler.slicing, media).filter(|_| sampler.slices).map_or_else(Vec::new, |(duration, hits)| sampler.slicing.zones(duration, &hits));
        let zones = if sampler.slices { &sliced } else { &sampler.zones };
        Self::made(device, sampler.slices, zones.iter().map(|z| (z, false)), media)
    }

    /// What the parts of `device`'s `plan` that read its `samples` play, each a zone with its number.
    pub fn of_script(device: Uid, plan: &instrument::Plan, samples: &[Option<MediaRef>], media: &mut MediaCache) -> Arc<Self> {
        let zones = script_zones(plan, samples, media);
        Self::made(device, false, zones.iter().map(|(z, backwards)| (z, *backwards)), media)
    }

    /// What `device` plays of `zones`, each forwards or backwards; `sliced` where they are a loop's.
    fn made<'a>(device: Uid, sliced: bool, zones: impl ExactSizeIterator<Item = (&'a Zone, bool)>, media: &mut MediaCache) -> Arc<Self> {
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        kept.let_go();
        let Kept { sets, zones: kept } = &mut *kept;
        let output = media.rate() as f64;
        let mut playing = Vec::with_capacity(zones.len());
        for (zone, backwards) in zones {
            let Some(path) = zone.media.as_ref().and_then(|m| m.path.as_deref()) else { continue };
            let Some(sample) = media.sample(path) else { continue };
            let rate = sample.buffer().rate as f64;
            let sample = if wants_halvings(zone, rate, output) { media.halved(path).unwrap_or(sample) } else { sample };
            let versions = kept.entry((device, sliced, zone.id)).or_default();
            let looped = loop_at(zone, rate, sample.buffer().len()).and_then(|at| {
                // Until a loop just moved is made, the one before it goes on.
                media.looped(path, at).unwrap_or_else(|| versions.last().and_then(|p| p.looped.clone()))
            });
            let same = |p: &&Arc<Playing>| p.zone == *zone && p.backwards == backwards && Arc::ptr_eq(&p.sample, &sample) && p.looped.as_ref().map(Arc::as_ptr) == looped.as_ref().map(Arc::as_ptr);
            let found = versions.iter().find(same).cloned().unwrap_or_else(|| {
                let new = Arc::new(Playing::new(zone, backwards, sample.clone(), looped.clone()));
                versions.push(new.clone());
                new
            });
            playing.push(found);
        }
        let same = |s: &Arc<Set>| s.device == device && s.zones.len() == playing.len() && s.zones.iter().zip(&playing).all(|(a, b)| Arc::ptr_eq(a, b));
        if let Some(at) = sets.iter().position(same) {
            // The last of a device's is what it plays now.
            let set = sets.remove(at);
            sets.push(set.clone());
            return set;
        }
        let mut keys = vec![Vec::new(); 128];
        for (i, p) in playing.iter().enumerate().take(u16::MAX as usize) {
            for key in &mut keys[p.zone.keys[0] as usize..=p.zone.keys[1] as usize] {
                key.push(i as u16);
            }
        }
        let set = Arc::new(Self { device, zones: playing, keys, heads: Default::default() });
        sets.push(set.clone());
        set
    }
}

/// The parts of `plan` that read `samples` as zones, with whether it is backwards: those whose sample is
/// there and decoded.
fn script_zones(plan: &instrument::Plan, samples: &[Option<MediaRef>], media: &mut MediaCache) -> Vec<(Zone, bool)> {
    let zone = |(id, read): (usize, &instrument::Read)| {
        let of = samples.get(read.slot)?.as_ref()?;
        let whole = media.sample(of.path.as_deref()?)?.buffer().duration();
        // How far it is from where it starts to where it ends, from whichever end that is.
        let length = if read.backwards { 1.0 - read.to } else { read.to };
        let looping = match read.looping {
            Looping::None => LoopMode::Off,
            Looping::Round => LoopMode::Forward,
            Looping::Back => LoopMode::PingPong,
            Looping::Held => LoopMode::UntilRelease,
        };
        let zone = Zone { id: id as u32, end: (length < 1.0).then_some(length * whole), looping, loop_start: read.loop_from * whole, loop_end: Some(read.loop_to * whole), loop_fade: read.fade / 1000.0, ..Zone::of(of.clone()) };
        Some((zone, read.backwards))
    };
    plan.reads.iter().enumerate().filter_map(zone).collect()
}

/// How long the loop `slicing` cuts is and where the hits, or syllables, in it are: none until it is decoded and
/// listened to.
fn heard(slicing: &Slicing, media: &mut MediaCache) -> Option<(f64, Arc<Vec<f64>>)> {
    let path = slicing.media.as_ref()?.path.as_deref()?;
    let duration = media.sample(path)?.buffer().duration();
    let hits = if slicing.cuts.heard() { media.cuts(path, slicing.cuts, slicing.sensitivity)? } else { Arc::default() };
    Some((duration, hits))
}

/// Each slice of the loop `slicing` cuts, from where to where in seconds of it.
pub fn cuts(slicing: &Slicing, media: &mut MediaCache) -> Vec<[f64; 2]> {
    heard(slicing, media).map_or_else(Vec::new, |(duration, hits)| slicing.slices(duration, &hits))
}

/// The keys that play a slice of `sampler`'s loop, and which; None where it plays its zones.
pub fn slice_notes(sampler: &model::Sampler, media: &mut MediaCache) -> Option<Vec<(u8, String)>> {
    let name = |k: usize| (sampler.slicing.first + k as u8, format!("Slice {}", k + 1));
    sampler.slices.then(|| (0..cuts(&sampler.slicing, media).len()).map(name).collect())
}

/// The slices of the loop `slicing` cuts as zones, each on its key.
pub fn slice_zones(slicing: &Slicing, media: &mut MediaCache) -> Vec<Zone> {
    heard(slicing, media).map_or_else(Vec::new, |(duration, hits)| slicing.zones(duration, &hits))
}

/// How loud a note as hard as `velocity` (0 to 1) is: `softer` is how far the softest is from the
/// hardest, and `bends` how the way there does, both in percent.
pub fn touch(velocity: f64, softer: f64, bends: f64) -> f64 {
    let softer = (softer / 100.0).clamp(0.0, 1.0);
    1.0 - softer + softer * velocity.clamp(0.0, 1.0).powf(4f64.powf(bends / 100.0))
}

/// How many of the files and loops `sampler` plays are still being made ready.
pub fn waiting(sampler: &model::Sampler, media: &mut MediaCache) -> usize {
    let output = media.rate() as f64;
    if sampler.slices {
        let Some(path) = sampler.slicing.media.as_ref().and_then(|m| m.path.as_deref()) else { return 0 };
        if media.sample_error(path).is_some() {
            return 0;
        }
        return (media.sample(path).is_none() || heard(&sampler.slicing, media).is_none()) as usize;
    }
    sampler.zones.iter().filter(|zone| waits(zone, output, media)).count()
}

/// Whether something of `zone` is still being made ready.
fn waits(zone: &Zone, output: f64, media: &mut MediaCache) -> bool {
    let Some(path) = zone.media.as_ref().and_then(|m| m.path.as_deref()) else { return false };
    let Some(sample) = media.sample(path) else { return media.sample_error(path).is_none() };
    let rate = sample.buffer().rate as f64;
    wants_halvings(zone, rate, output) && media.halved(path).is_none() || loop_at(zone, rate, sample.buffer().len()).is_some_and(|at| media.looped(path, at).is_none())
}

/// How many of the samples and loops `plan` reads of `samples` are still being made ready.
pub fn script_waiting(plan: &instrument::Plan, samples: &[Option<MediaRef>], media: &mut MediaCache) -> usize {
    let output = media.rate() as f64;
    let coming = samples.iter().flatten().filter_map(|m| m.path.as_deref()).filter(|path| media.sample(path).is_none() && media.sample_error(path).is_none()).count();
    coming + script_zones(plan, samples, media).iter().filter(|(zone, _)| waits(zone, output, media)).count()
}

/// One sample of a note: where in it it is, and how loud.
#[derive(Clone, Default)]
pub(super) struct Layer {
    pub(super) zone: Option<Arc<Playing>>,
    /// Which of the set's that is, or was when it changed.
    pub(super) index: usize,
    /// How loud its zone is for the note's key and velocity.
    level: f64,
    pos: f64,
    /// Where in the loop, once it goes round it.
    round: Option<f64>,
    /// How much of the loop is still heard, let go to what comes after it.
    leaving: f64,
    /// 0 to 1 over the first moment of a note that starts inside its sample, and how long that is, in
    /// seconds.
    rise: f64,
    rises: f64,
    /// Once another has started where its zone ends, just as it got there, a loop's next slice: how
    /// long that takes to come in, and how much of it has, from 0 to 1.
    joined: Option<(f64, f64)>,
    /// The grains it plays instead, where its note does, and how far into its zone they are asked for.
    cloud: Option<(Granulator, f64)>,
    pub(super) step: Ramp,
    pub(super) gains: [Ramp; 2],
}

impl Layer {
    /// Where in its file it is, in seconds.
    pub(super) fn shown(&self) -> Option<f64> {
        let zone = self.zone.as_ref()?;
        if let Some((grains, _)) = self.cloud.as_ref().filter(|(grains, _)| grains.started) {
            return Some(grains.at() * zone.sample.buffer().duration());
        }
        let pos = self.round.map_or(self.pos, |round| zone.loop_start + zone.looped.as_ref().map_or(round, |looped| looped.shown(round)));
        Some(zone.placed(pos).max(0.0) / zone.rate)
    }

    /// The film it plays, if it is one, by its zone's id, and where in it it is, in seconds.
    pub(super) fn film(&self) -> Option<(u32, f64)> {
        Some((self.zone.as_ref().filter(|z| z.film)?.zone.id, self.shown()?))
    }

    /// Goes on in its zone as it is in `set`, where the same sample is still in that.
    pub(super) fn follow(&mut self, set: &Set) {
        let Some(old) = &self.zone else { return };
        let Some((index, new)) = set.zone(old.zone.id as usize) else { return };
        self.index = index;
        // Past an end just moved to before it, it plays on to where that was rather than stop dead.
        if self.cloud.is_none() && self.round.is_none() && self.pos > new.end && self.pos < old.end {
            return;
        }
        if Arc::ptr_eq(new.sample.buffer(), old.sample.buffer()) && new.backwards == old.backwards && !Arc::ptr_eq(new, old) {
            if new.looped.is_none() && let Some(round) = self.round.take() {
                // No loop any more: on from there to the end.
                self.pos = old.loop_start + round.min(old.end - old.loop_start);
                self.leaving = 0.0;
            }
            self.zone = Some(new.clone());
        }
    }

    /// From `share` of the way (0 to 1) into its zone.
    pub(super) fn start(zone: &Arc<Playing>, index: usize, level: f64, share: f64) -> Self {
        let pos = zone.start + (zone.end - zone.start) * share.clamp(0.0, 1.0);
        Self { zone: Some(zone.clone()), index, level, pos, rise: if pos > 0.0 { 0.0 } else { 1.0 }, rises: zone.comes_in(pos), ..Self::default() }
    }

    /// Plays grains of it from now on instead of going through it.
    fn scatter(&mut self, share: f64) {
        self.cloud = Some((Granulator::default(), share));
    }

    /// Its part of as many samples in grains, those that start now taken from `share` of the way into
    /// its zone and as far on as they have come since.
    fn scattered(&mut self, fast: f64, share: f64, settings: GrainSettings, seed: &mut u32, out: [&mut [f64]; 2]) {
        let (Some(zone), Some((grains, last))) = (&self.zone, &mut self.cloud) else { return };
        grains.scan += share - std::mem::replace(last, share);
        let [left, right] = out;
        for (l_out, r_out) in left.iter_mut().zip(right) {
            let (gain_l, gain_r) = (self.gains[0].next(), self.gains[1].next());
            let ratio = self.step.next() * fast / zone.rate;
            let (l, r) = grains.next(zone.sample.buffer(), Some(&zone.sample), [zone.start, zone.end], settings, ratio, share, SPREAD, 0.0, fast, seed);
            *l_out += l * gain_l;
            *r_out += r * gain_r;
        }
    }

    /// Its part of the next `out[0].len()` samples of a voice, `fast` of them a second. `held` while
    /// the note is.
    pub(super) fn run(&mut self, fast: f64, held: bool, out: [&mut [f64]; 2]) {
        let Some(zone) = &self.zone else { return };
        let kernel = sample::fine();
        let rise = 1.0 / (self.rises * fast);
        if !held && zone.zone.looping == LoopMode::UntilRelease && self.leaving == 0.0
            && let Some(round) = self.round
        {
            (self.pos, self.leaving) = (zone.loop_start + round, 1.0);
        }
        let [left, right] = out;
        for (l_out, r_out) in left.iter_mut().zip(right) {
            let step = self.step.next();
            let (gain_l, gain_r) = (self.gains[0].next(), self.gains[1].next());
            // Into the loop, once far enough into it for the two to hold the same.
            if self.round.is_none()
                && let Some(looped) = zone.looped.as_ref().filter(|_| held || zone.zone.looping != LoopMode::UntilRelease)
                && self.pos >= zone.loop_start + looped.enter()
            {
                self.round = Some(self.pos - zone.loop_start);
            }
            let mut sound = (0.0, 0.0);
            if let Some(round) = &mut self.round {
                if let Some(looped) = &zone.looped {
                    if *round >= looped.length() {
                        *round %= looped.length();
                    }
                    sound = looped.read(kernel, *round, step);
                    *round += step;
                }
                if self.leaving > 0.0 {
                    let after = zone.read(self.pos, step);
                    self.pos += step;
                    sound = (after.0 + (sound.0 - after.0) * self.leaving, after.1 + (sound.1 - after.1) * self.leaving);
                    self.leaving -= 1.0 / (LEAVE * fast);
                    if self.leaving <= 0.0 {
                        (self.round, self.leaving) = (None, 0.0);
                    }
                }
            } else {
                if let Some((over, come)) = &mut self.joined {
                    // On into what the next slice comes in with, as that does.
                    if *come >= 1.0 {
                        self.zone = None;
                        return;
                    }
                    sound = zone.read(self.pos, step);
                    let left = 1.0 - eased(*come);
                    sound = (sound.0 * left, sound.1 * left);
                    *come += 1.0 / (*over * fast);
                } else if self.pos <= zone.end {
                    sound = zone.read(self.pos, step);
                } else {
                    // On as what it has just played went on where it was as it is here.
                    let past = self.pos - zone.end;
                    let left = 1.0 - past / (TAIL * fast * step).min(zone.back);
                    if left <= 0.0 {
                        self.zone = None;
                        return;
                    }
                    sound = zone.read(self.pos - zone.back, step);
                    let over = 1.0 - past / (EDGE * zone.rate);
                    if over > 0.0 {
                        let on = zone.read(self.pos, step);
                        sound = (sound.0 + (on.0 - sound.0) * over, sound.1 + (on.1 - sound.1) * over);
                    }
                    let level = eased(left);
                    sound = (sound.0 * level, sound.1 * level);
                }
                self.pos += step;
            }
            let come = eased(self.rise);
            *l_out += sound.0 * gain_l * come;
            *r_out += sound.1 * gain_r * come;
            self.rise = (self.rise + rise).min(1.0);
        }
    }
}

#[derive(Clone, Default)]
struct Voice {
    note: Note,
    /// Which of the notes played it is, counted from the first: its samples are one note's.
    struck: u64,
    /// The output frame it started at, once it has.
    began: Option<u64>,
    /// Whether it plays its samples to their ends, whatever its note does.
    whole: bool,
    /// Whether there are samples for its key being let go, and they have been started: it waits for
    /// that, however short its own are.
    awaits: bool,
    let_go: bool,
    /// Samples until it starts.
    wait: usize,
    layers: [Layer; LAYERS],
    amp: Envelope,
    env: Envelope,
    lfo: Lfo,
    seed: u32,
    /// The pitch it was last heard at, which it fades out at once taken.
    heard: f64,
    filter: Filter,
    states: [FilterState; 2],
    driving: [Drive; 2],
    drive: Ramp,
    gains: [Ramp; 2],
}

impl voices::Voice for Voice {
    fn note(&self) -> &Note {
        &self.note
    }

    fn note_mut(&mut self) -> &mut Note {
        &mut self.note
    }
}

impl Voice {
    /// Starts over on its note, playing `picked` from `share` of the way into them.
    fn begin(&mut self, picked: &Picked, set: &Set, share: f64, seed: u32, struck: u64) {
        let states = std::mem::take(&mut self.states);
        *self = Self { note: Note { begun: false, ..self.note }, struck, states, seed, heard: self.note.pitch, ..Self::default() };
        self.states.iter_mut().for_each(FilterState::clear);
        for (layer, (zone, level)) in self.layers.iter_mut().zip(picked.all()) {
            *layer = Layer::start(&set.zones[*zone], *zone, *level, share);
        }
        self.amp.start();
        self.env.start();
    }

    /// Fades it out, quickly: another note takes its place.
    fn take(&mut self) {
        if !self.note.stolen {
            (self.note.stolen, self.note.fade) = (true, 1.0);
        }
    }

    /// Whether all it plays goes over into what comes after it: that ends it, and nothing else.
    fn joined(&self) -> bool {
        let mut playing = self.layers.iter().filter(|l| l.zone.is_some()).peekable();
        playing.peek().is_some() && playing.all(|l| l.joined.is_some())
    }

    fn chokes(&self, group: u8) -> bool {
        self.layers.iter().filter_map(|l| l.zone.as_ref()).any(|p| p.zone.choke == group)
    }
}

/// The zones of a note picked for one of its voices, by where they are in the set, each as loud as it
/// is there.
#[derive(Clone, Copy)]
struct Picked {
    zones: [(usize, f64); LAYERS],
    count: usize,
}

impl Picked {
    fn all(&self) -> &[(usize, f64)] {
        &self.zones[..self.count]
    }
}

pub struct Sampler {
    /// Those of notes, for as long as they are held, and those that play their samples whole.
    notes: Vec<Voice>,
    whole: Vec<Voice>,
    keys: Keys,
    whole_keys: Keys,
    struck: u64,
    set: Arc<Set>,
    /// For each key, the part of the song its last note was in, and how many of its notes were since
    /// that began.
    turns: [(i64, u32); 128],
    glides: Glides,
    /// The parameters each note's expressions move (room kept for `ROUTES`, so taking them
    /// allocates nothing).
    routes: Vec<Route>,
    fast: [[f64; SLICE * oversample::FASTEST]; 2],
    oversampled: usize,
    decimator: Decimator,
    /// How many samples no voice has sounded: silent for as long as the decimator remembers, it rests.
    quiet: usize,
}

impl Sampler {
    pub fn new(sample_rate: f64) -> Self {
        // Made here, not while playing.
        sample::fine();
        let voices = |count: usize| {
            let mut voices = vec![Voice::default(); count + SPARE];
            voices.iter_mut().flat_map(|v| &mut v.states).for_each(|state| state.room(sample_rate * oversample::FASTEST as f64));
            voices
        };
        Self {
            notes: voices(NOTES),
            whole: voices(WHOLE),
            keys: Keys::default(),
            whole_keys: Keys::default(),
            struck: 0,
            set: Arc::default(),
            turns: [(i64::MIN, 0); 128],
            glides: Glides::new(),
            routes: Vec::with_capacity(ROUTES),
            fast: [[0.0; SLICE * oversample::FASTEST]; 2],
            oversampled: 1,
            decimator: Decimator::default(),
            quiet: usize::MAX,
        }
    }

    /// Which turn a note on its key takes: one after the last one's, but for the first in each part of
    /// the song, whose turn is by where that part is.
    fn turn(&mut self, note: &NoteOn) -> u32 {
        // One a hair before a part of the song, by its beat's rounding, is in it.
        let part = (note.beat / TURNS + 1e-6).floor() as i64;
        let turns = &mut self.turns[note.pitch as usize & 127];
        *turns = if note.beat.is_finite() && turns.0 != part { (part, note_seed(&NoteOn { beat: part as f64 * TURNS, ..*note }) >> 8) } else { (turns.0, turns.1.wrapping_add(1)) };
        turns.1
    }

    /// The zones for `note` that play as one of `plays`: of each round robin group, the one whose `turn` it is.
    fn pick(&self, note: &NoteOn, plays: &[Play], turn: u32) -> Picked {
        let mut picked = Picked { zones: [(0, 0.0); LAYERS], count: 0 };
        let Some(of_key) = self.set.keys.get(note.pitch as usize) else { return picked };
        let sounding = || of_key.iter().map(|i| (*i as usize, &self.set.zones[*i as usize].zone)).filter(|(_, z)| plays.contains(&z.play)).map(|(i, z)| (i, z, z.level(note.pitch, note.velocity as f64))).filter(|z| z.2 > 0.0);
        for (i, zone, level) in sounding() {
            if zone.robin > 0 {
                let group = || sounding().filter(|z| z.1.robin == zone.robin);
                let at = group().take_while(|z| z.0 != i).count();
                if at != turn as usize % group().count().max(1) {
                    continue;
                }
            }
            if picked.count < LAYERS {
                picked.zones[picked.count] = (i, level);
                picked.count += 1;
            }
        }
        picked
    }

    /// Cuts off what earlier notes have sounding of the groups that `picked` chokes.
    fn choke(&mut self, picked: &Picked) {
        for (zone, _) in picked.all() {
            let (group, struck) = (self.set.zones[*zone].zone.choke, self.struck);
            for v in self.notes.iter_mut().chain(&mut self.whole).filter(|v| group > 0 && v.note.active && v.struck < struck && v.chokes(group)) {
                v.take();
            }
        }
    }

    /// Has what ends right where and when `picked` starts go over into it.
    fn join(&mut self, picked: &Picked) {
        for next in picked.all().iter().map(|(zone, _)| &self.set.zones[*zone]) {
            // As near as a note's place in the song comes to a sample.
            let near = EDGE * next.rate / 8.0;
            let comes_in = next.comes_in(next.start);
            for layer in self.notes.iter_mut().chain(&mut self.whole).flat_map(|v| &mut v.layers) {
                if let Some(zone) = &layer.zone
                    && Arc::ptr_eq(zone.sample.buffer(), next.sample.buffer())
                    && (zone.end - next.start).abs() < 1.0
                    && (layer.pos - zone.end).abs() < near
                {
                    layer.joined = Some((comes_in, 0.0));
                }
            }
        }
    }

    /// Starts `picked` to be played to its end, `wait` samples on.
    fn start_whole(&mut self, note: NoteOn, picked: &Picked, share: f64, wait: usize) {
        if let Took::Free(slot) = self.whole_keys.start(&mut self.whole, WHOLE, poly::POLY, false, note.pitch, note.pitch, NoteOn { end: f64::INFINITY, ..note }, false) {
            let v = &mut self.whole[slot];
            v.begin(picked, &self.set, share, note_seed(&note), self.struck);
            (v.whole, v.wait) = (true, wait);
            if share == 0.0 && wait == 0 {
                self.join(picked);
            }
            self.choke(picked);
        }
    }
}

impl Instrument for Sampler {
    fn note_on(&mut self, note: NoteOn, params: &[f32]) {
        let mode = param(params, model::VOICES, 0.0).round() as usize;
        if note.is_off() {
            self.keys.release(&mut self.notes, note, mode, false);
            return;
        }
        self.struck += 1;
        let turn = self.turn(&note);
        let share = param(params, model::START, 0.0) / 100.0;
        // Grains have no end to play to: what is played whole lasts as long as its note too.
        let grains = param(params, model::GRAINS, 0.0) >= 0.5;
        let held = self.pick(&note, if grains { &[Play::Held, Play::Whole] } else { &[Play::Held] }, turn);
        let awaits = self.pick(&note, &[Play::Release], turn).count > 0;
        if held.count > 0 || awaits {
            let glides = param(params, model::GLIDE, 0.0) > 0.5;
            let slot = match self.keys.start(&mut self.notes, NOTES, mode, glides, note.pitch, note.pitch, note, false) {
                Took::Free(slot) => Some(slot),
                Took::Slid(_) => None,
                Took::Again(slot) => {
                    // What it played fades out in a slot of its own under the new note.
                    if let Some(free) = self.notes.iter().position(|v| !v.note.active) {
                        self.notes.swap(slot, free);
                        self.notes[slot].note = self.notes[free].note;
                        self.notes[free].take();
                    }
                    Some(slot)
                }
            };
            if let Some(slot) = slot {
                self.notes[slot].begin(&held, &self.set, share, note_seed(&note), self.struck);
                self.notes[slot].awaits = awaits;
                if grains {
                    self.notes[slot].layers.iter_mut().filter(|l| l.zone.is_some()).for_each(|l| l.scatter(share));
                } else if share == 0.0 {
                    self.join(&held);
                }
                self.choke(&held);
            }
        }
        let whole = self.pick(&note, &[Play::Whole], turn);
        if whole.count > 0 && !grains {
            self.start_whole(note, &whole, share, 0);
        }
    }

    fn follow_zones(&mut self, set: &Arc<Set>) {
        if Arc::ptr_eq(set, &self.set) {
            return;
        }
        // What sounds goes on in its zone as it is now, where the same sample is still in it.
        for layer in self.notes.iter_mut().chain(&mut self.whole).filter(|v| v.note.active).flat_map(|v| &mut v.layers) {
            layer.follow(set);
        }
        self.set = set.clone();
    }

    fn express(&mut self, routes: &[Route]) {
        self.routes.clear();
        self.routes.extend(routes.iter().take(ROUTES));
    }

    fn expression(&mut self, e: Expression) {
        self.keys.express(&mut self.notes, e);
        self.whole_keys.express(&mut self.whole, e);
    }

    fn release_all(&mut self) {
        self.keys.release_all(&mut self.notes);
    }

    fn release_timed(&mut self) {
        self.keys.release_timed(&mut self.notes);
    }

    fn kill_all(&mut self) {
        self.keys.kill_all(&mut self.notes);
        self.whole_keys.kill_all(&mut self.whole);
        // None keeps a sample it doesn't play.
        self.notes.iter_mut().chain(&mut self.whole).for_each(|v| v.layers = Default::default());
    }

    fn rests(&self, _ctx: &Context, _params: &[f32]) -> Option<super::rest::After> {
        (!self.notes.iter().chain(&self.whole).any(|v| v.note.active)).then(|| super::rest::After::fed(0.5))
    }

    fn render(&mut self, ctx: &Context, params: &[f32], _samples: &[Option<Arc<AudioBuffer>>], out: &mut Block) {
        let knobs = self.glides.begin(params, ctx.len);
        let len = ctx.len;
        let sr = ctx.sample_rate as f64;
        // Where in the block a note's end falls, or past it.
        let ends = |end: f64| if end.is_finite() && ctx.beats_per_sample > 0.0 { ((end - ctx.beat) / ctx.beats_per_sample).round().max(0.0) as usize } else { usize::MAX };
        // The keys let go in this block start what is played then.
        for i in 0..self.notes.len() {
            let v = &mut self.notes[i];
            let at = if v.note.releasing { 0 } else { ends(v.note.end) };
            if !v.note.active || v.note.stolen || !v.awaits || v.let_go || at >= len {
                continue;
            }
            v.let_go = true;
            let note = NoteOn { pitch: v.note.root, velocity: v.note.velocity as f32, beat: ctx.beat + at as f64 * ctx.beats_per_sample, end: f64::INFINITY, channel: v.note.channel };
            let picked = self.pick(&note, &[Play::Release], self.turns[note.pitch as usize & 127].1);
            if picked.count > 0 {
                self.struck += 1;
                self.start_whole(note, &picked, 0.0, at);
            }
        }
        let filters = param(params, model::FILTER_ON, 0.0) >= 0.5;
        let kind = (param(params, model::FILTER, 0.0).round() as usize).min(KINDS.len() - 1);
        let routes = Routes::new(&self.routes);
        let drive_at = |i: usize| (knobs.at(model::DRIVE, i, 0.0) / 100.0).clamp(0.0, 1.0);
        let driving = filters && (drive_at(0) > 0.0 || drive_at(len - 1) > 0.0 || routes.moves(model::DRIVE));
        // At twice the output's rate, so what a sample played higher holds above its Nyquist frequency
        // is filtered away coming down; at four times where a drive or the ladder adds to it.
        let os = if driving || filters && filter::bends(kind) { ctx.oversample } else { ctx.oversample.min(2) };
        let fast = sr * os as f64;
        if os != self.oversampled {
            self.oversampled = os;
            self.decimator.set(os);
            // What moves the voices counts in samples of the rate they run at: from there anew.
            self.notes.iter_mut().chain(&mut self.whole).for_each(|v| v.note.begun = false);
        }
        for side in &mut self.fast {
            side[..len * os].fill(0.0);
        }
        let shape_of = |value: &dyn Fn(usize) -> f64, [a, h, d, s, r, c]: [usize; 6]| {
            EnvShape::new(ms(value(a), sr), value(h) / 1000.0 * sr, ms(value(d), sr), value(s) / 100.0, ms(value(r).max(LEAST_RELEASE), sr), (value(c) / 100.0).clamp(-1.0, 1.0), false)
        };
        const AMP: [usize; 6] = [model::ATTACK, model::HOLD, model::DECAY, model::SUSTAIN, model::RELEASE, model::CURVE];
        const ENV: [usize; 6] = [model::F_ATTACK, model::F_HOLD, model::F_DECAY, model::F_SUSTAIN, model::F_RELEASE, model::F_CURVE];
        let unmoved = |i: usize| param(params, i, 0.0);
        let still = (shape_of(&unmoved, AMP), shape_of(&unmoved, ENV));
        // The knobs that glide across the block; the rest are where the block has them.
        let glides = |i: usize| matches!(i, model::VOLUME | model::CUTOFF | model::RESONANCE | model::DRIVE | model::KEY_TRACK | model::FILTER_ENV | model::FINE | model::LFO_PITCH | model::LFO_CUTOFF | model::LFO_LEVEL | model::LFO_PAN);
        let everywhere = self.keys.everywhere();
        let out_of_voices = &mut self.fast;
        let fade_step = 1.0 / (STEAL_FADE * fast);
        let wave = poly::LFO_WAVES[(param(params, model::LFO_SHAPE, 0.0).round() as usize).min(poly::LFO_WAVES.len() - 1)];
        let sync = param(params, model::LFO_SYNC, 0.0).round() as usize;
        let lfo_on = [model::LFO_PITCH, model::LFO_CUTOFF, model::LFO_LEVEL, model::LFO_PAN].iter().any(|i| unmoved(*i) != 0.0 || knobs.at(*i, 0, 0.0) != 0.0 || routes.moves(*i));
        let mut sounding = false;
        for v in self.notes.iter_mut().chain(&mut self.whole).filter(|v| v.note.active) {
            sounding = true;
            if v.wait < len {
                v.began.get_or_insert(ctx.frame + v.wait as u64);
            }
            let mut i = v.wait.min(len);
            v.wait -= i;
            if filters && kind == COMB {
                // As long as it needs at this rate, in the room made for the fastest.
                v.states.iter_mut().for_each(|side| side.room(fast));
            }
            let end = if v.whole { usize::MAX } else { ends(v.note.end) };
            while i < len {
                // Up to where it is let go, so that falls on its sample.
                let n = (len - i).min(STRETCH).min(if end > i { end - i } else { STRETCH });
                let m = n * os;
                let at = i + n - 1;
                let glide = v.note.begun.then_some(m);
                // The note's expression comes a block at a time: evenly over it, to where it is now.
                v.note.follow(&everywhere, if v.note.begun { n as f64 / (len - i) as f64 } else { 1.0 });
                v.note.begun = true;
                let [bend, pressure, timbre, pan] = v.note.expressed;
                let shift = routes.note(pressure.clamp(0.0, 1.0), timbre.clamp(-0.5, 0.5) * 2.0, bend);
                let value = |i: usize| shift.value(i, if glides(i) { knobs.at(i, at, 0.0) } else { param(params, i, 0.0) });
                v.note.releasing |= i >= end;
                let joined = v.joined();
                let held = v.whole || joined || !v.note.releasing;
                if !held {
                    v.amp.release();
                    v.env.release();
                }
                let shapes = if shift.moved() { (shape_of(&value, AMP), shape_of(&value, ENV)) } else { still };
                let env = v.env.advance(&shapes.1, n as f64);
                if !v.note.stolen {
                    v.note.slide(value(model::GLIDE), n, sr);
                    v.heard = v.note.pitch;
                }
                let lfo = if lfo_on { v.lfo.advance(lfo_rate(sync, value(model::LFO_RATE), 0.0, v.heard, ctx.tempo.max(1.0)), value(model::LFO_DELAY) / 1000.0, wave, n, sr, &mut v.seed) } else { 0.0 };
                let cents = value(model::TRANSPOSE) * 100.0 + value(model::FINE) + bend * 100.0 + lfo * value(model::LFO_PITCH);
                let mut sound = [[0f64; STRETCH * oversample::FASTEST]; 2];
                let mut left = false;
                for layer in &mut v.layers {
                    let Some(zone) = layer.zone.clone() else { continue };
                    left = true;
                    layer.step.aim(zone.speed(v.heard, cents) / fast, glide);
                    for (ramp, gain) in layer.gains.iter_mut().zip(zone.gains) {
                        ramp.aim(gain * layer.level, glide);
                    }
                    let [l, r] = &mut sound;
                    if layer.cloud.is_some() {
                        let settings = GrainSettings {
                            size: value(model::GRAIN_SIZE).max(1.0),
                            density: value(model::GRAIN_DENSITY),
                            spray: value(model::GRAIN_SPRAY) / 100.0,
                            scan: value(model::GRAIN_SCAN) / 100.0,
                            jitter: value(model::GRAIN_JITTER),
                            width: value(model::GRAIN_WIDTH) / 100.0,
                        };
                        layer.scattered(fast, (value(model::START) / 100.0).clamp(0.0, 0.9999), settings, &mut v.seed, [&mut l[..m], &mut r[..m]]);
                    } else {
                        layer.run(fast, held, [&mut l[..m], &mut r[..m]]);
                    }
                }
                if !left && !(v.awaits && held) {
                    v.note.active = false;
                    break;
                }
                if filters {
                    let velocity = value(model::FILTER_VELOCITY) / 100.0 * (v.note.velocity - 1.0) * VELOCITY_OCTAVES;
                    let octaves = value(model::FILTER_ENV) / 100.0 * env * ENV_OCTAVES + value(model::KEY_TRACK) / 100.0 * (v.heard + bend - 60.0) / 12.0 + lfo * value(model::LFO_CUTOFF) / 100.0 * LFO_OCTAVES + velocity;
                    v.filter.aim(kind, value(model::CUTOFF) * 2f64.powf(octaves), (value(model::RESONANCE) / 100.0).clamp(0.0, 1.0), fast, glide);
                    v.drive.aim((value(model::DRIVE) / 100.0).clamp(0.0, 1.0), glide);
                    for j in 0..m {
                        let (tuned, drive) = (v.filter.next(), v.drive.next());
                        for (side, sound) in sound.iter_mut().enumerate() {
                            sound[j] = v.states[side].run(v.driving[side].run(sound[j], drive), &tuned);
                        }
                    }
                }
                let touch = touch(v.note.velocity, value(model::VELOCITY), value(model::VELOCITY_CURVE));
                let tremolo = 1.0 - value(model::LFO_LEVEL) / 100.0 * (0.5 - 0.5 * lfo);
                let gain = 10f64.powf(value(model::VOLUME) / 20.0) * touch * tremolo;
                let (l, r) = pan_gains(pan + lfo * value(model::LFO_PAN) / 100.0);
                v.gains[0].aim(gain * l, glide);
                v.gains[1].aim(gain * r, glide);
                for j in 0..m {
                    let mut level = v.amp.advance(&shapes.0, 1.0 / os as f64);
                    if v.note.stolen && !joined {
                        level *= v.note.fade.max(0.0);
                        v.note.fade -= fade_step;
                    }
                    for (side, sound) in sound.iter().enumerate() {
                        out_of_voices[side][i * os + j] += sound[j] * level * v.gains[side].next();
                    }
                }
                if v.amp.over() || v.note.stolen && v.note.fade <= 0.0 {
                    v.note.active = false;
                    break;
                }
                i += n;
            }
            if !v.note.active {
                // Its samples are the set's again, and what keeps them's.
                v.layers = Default::default();
            }
        }
        self.set.show(self.notes.iter().chain(&self.whole).filter(|v| v.note.active && !v.note.stolen).flat_map(|v| {
            v.layers.iter().filter_map(|l| Some((l.index, v.note.root, l.shown()?)))
        }));
        self.quiet = if sounding { 0 } else { self.quiet.saturating_add(len) };
        if self.quiet > 4 * oversample::DELAY + SLICE {
            return;
        }
        let mut mix = [[0f64; SLICE]; 2];
        let [l, r] = &mut mix;
        self.decimator.run([&self.fast[0][..len * os], &self.fast[1][..len * os]], [&mut l[..len], &mut r[..len]]);
        for (out, mix) in [&mut out.l, &mut out.r].into_iter().zip(&mix) {
            out[..len].iter_mut().zip(mix).for_each(|(out, mix)| *out += *mix as f32);
        }
    }

    /// The grains of whatever sounds of the sample the last note plays.
    fn grains(&self, osc: usize) -> Option<GrainView> {
        let playing = || self.notes.iter().filter(|v| v.note.active && !v.note.stolen).flat_map(|v| v.layers.iter().filter_map(|l| Some((v.struck, l.level, l.zone.as_ref()?, &l.cloud.as_ref().filter(|(grains, _)| grains.started)?.0))));
        let (_, _, of, newest) = playing().filter(|_| osc == 0).max_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)))?;
        let same = playing().filter(|(_, _, zone, _)| Arc::ptr_eq(zone.sample.buffer(), of.sample.buffer()));
        Some(GrainView { of: of.zone.id, ..GrainView::of(same.flat_map(|(.., grains)| grains.shown()), newest.at() as f32) })
    }

    /// Of the films in a note, the loudest.
    fn film(&self, _films: &[bool]) -> Option<Film> {
        let voices = self.notes.iter().chain(&self.whole).filter(|v| v.note.active && !v.note.stolen);
        let shown = voices.filter_map(|v| {
            let films = v.layers.iter().filter_map(|l| l.film().map(|(id, at)| (id, l.level, at)));
            let (sample, _, at) = films.max_by(|a, b| a.1.total_cmp(&b.1))?;
            Some((v.struck, Film { sample, struck: v.began?, at }))
        });
        shown.max_by_key(|(struck, _)| *struck).map(|(_, film)| film)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::measure::{db, folded};
    use super::*;
    use crate::model::sampler::Cuts;
    use crate::model::{Device, MediaRef};

    const RATE: f32 = 48000.0;

    /// A Sampler and what it needs to be played: its knobs, and a song at 120 going by.
    struct Rig {
        model: model::Sampler,
        media: MediaCache,
        sampler: Sampler,
        device: Device,
        rate: f32,
        oversample: usize,
        beat: f64,
        frame: u64,
    }

    impl Rig {
        fn new(rate: f32) -> Self {
            // What is kept is by the device: each test's is its own.
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let id = Uid(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
            Self { model: model::Sampler::default(), media: MediaCache::new(Arc::new(|| {})), sampler: Sampler::new(rate as f64), device: Device::create("Sampler", id).unwrap(), rate, oversample: 4, beat: 0.0, frame: 0 }
        }

        /// One with `buffer` over all its keys, its root C3, as `change` has the zone.
        fn with(rate: f32, buffer: AudioBuffer, change: impl Fn(&mut Zone)) -> Self {
            let mut rig = Self::new(rate);
            rig.set(model::VELOCITY, 0.0);
            rig.set(model::VOLUME, 0.0);
            rig.set(model::RELEASE, 0.0);
            rig.add("one.wav", buffer, change);
            rig
        }

        fn add(&mut self, name: &str, buffer: AudioBuffer, change: impl Fn(&mut Zone)) {
            self.media.insert_sample(Path::new(name), buffer);
            let mut zone = Zone::of(MediaRef { path: Some(name.into()), ..MediaRef::default() });
            change(&mut zone);
            self.model.add([zone]);
        }

        fn set(&mut self, param: usize, value: f32) {
            let p = &mut self.device.params[param];
            p.value = p.normalize(value);
        }

        fn params(&self) -> Vec<f32> {
            self.device.params.iter().map(|p| p.denormalize(p.value)).collect()
        }

        /// Everything it plays, made ready.
        fn ready(&mut self) {
            for _ in 0..2000 {
                self.media.poll_audio();
                let set = Set::new(self.device.id, &self.model, &mut self.media);
                self.sampler.follow_zones(&set);
                if waiting(&self.model, &mut self.media) == 0 {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            panic!("never ready");
        }

        fn note(&mut self, pitch: u8, velocity: f32, beats: f64) {
            let params = self.params();
            self.sampler.note_on(NoteOn { pitch, velocity, beat: self.beat, end: self.beat + beats, channel: 0 }, &params);
        }

        fn off(&mut self, pitch: u8) {
            let params = self.params();
            self.sampler.note_on(NoteOn::off(pitch), &params);
        }

        /// The next `frames` of both sides, in blocks of `lengths` over and over.
        fn play_in(&mut self, frames: usize, lengths: &[usize]) -> [Vec<f32>; 2] {
            let mut out = [Vec::new(), Vec::new()];
            let params = self.params();
            let bps = 2.0 / self.rate as f64;
            let mut lengths = lengths.iter().cycle();
            while out[0].len() < frames {
                let len = (*lengths.next().unwrap()).min(frames - out[0].len());
                let ctx = Context { sample_rate: self.rate, beat: self.beat, position: self.beat, beats_per_sample: bps, len, tempo: 120.0, playing: true, frame: self.frame, scale: 0, swing: Default::default(), oversample: self.oversample, behind: 0.0 };
                let mut block = Block::default();
                self.sampler.render(&ctx, &params, &[], &mut block);
                out[0].extend_from_slice(&block.l[..len]);
                out[1].extend_from_slice(&block.r[..len]);
                self.beat += len as f64 * bps;
                self.frame += len as u64;
            }
            out
        }

        fn play(&mut self, seconds: f64) -> Vec<f32> {
            self.play_in((seconds * self.rate as f64) as usize, &[SLICE])[0].clone()
        }
    }

    fn mono(rate: u32, frames: usize, wave: impl Fn(f64) -> f64) -> AudioBuffer {
        let side: Vec<f32> = (0..frames).map(|i| wave(i as f64 / rate as f64) as f32).collect();
        AudioBuffer::bare(rate, side.clone(), side)
    }

    fn sine(rate: u32, seconds: f64, hz: f64) -> AudioBuffer {
        mono(rate, (seconds * rate as f64) as usize, |t| 0.5 * (std::f64::consts::TAU * hz * t).sin())
    }

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|v| *v as f64 * *v as f64).sum::<f64>() / x.len().max(1) as f64).sqrt()
    }

    /// The tone at `hz` in `x`, and how loud what is left of it without that is, against it, in dB.
    fn tone(x: &[f32], hz: f64, rate: f32) -> (f64, f64) {
        let turn = |i: usize| std::f64::consts::TAU * hz * i as f64 / rate as f64;
        let (mut s, mut c) = (0.0, 0.0);
        // Over whole turns, to come out as it is.
        let turns = (x.len() as f64 * hz / rate as f64).floor();
        let n = ((turns * rate as f64 / hz).round() as usize).min(x.len());
        for (i, v) in x[..n].iter().enumerate() {
            s += *v as f64 * turn(i).sin();
            c += *v as f64 * turn(i).cos();
        }
        let (s, c) = (2.0 * s / n as f64, 2.0 * c / n as f64);
        let left: f64 = x[..n].iter().enumerate().map(|(i, v)| (*v as f64 - s * turn(i).sin() - c * turn(i).cos()).powi(2)).sum::<f64>() / n as f64;
        let level = (s * s + c * c).sqrt();
        (level, 10.0 * (left / (level * level / 2.0)).log10())
    }

    /// The most `x` moves in one sample, from `from` on.
    fn steepest(x: &[f32]) -> f32 {
        x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
    }

    #[test]
    fn a_sample_is_as_it_was_at_its_root_and_in_tune_everywhere() {
        for file in [44100u32, 48000, 96000] {
            for rate in [44100.0f32, 48000.0, 96000.0] {
                let mut rig = Rig::with(rate, sine(file, 4.0, 1000.0), |_| {});
                rig.ready();
                for key in [60u8, 48, 67, 74] {
                    rig.note(key, 1.0, 1.0);
                    let hz = 1000.0 * 2f64.powf((key as f64 - 60.0) / 12.0);
                    let x = rig.play(0.45);
                    let (level, left) = tone(&x[(rate * 0.05) as usize..], hz, rate);
                    assert!((20.0 * (level / 0.5).log10()).abs() < 0.02 && left < -85.0, "{file} at {rate}, key {key}: {level:.4}, the rest at {left:.1} dB");
                    rig.play(0.1);
                }
            }
        }
    }

    #[test]
    fn nothing_folds_back_however_high_it_is_played() {
        // A saw as full as the file holds it, two octaves up and more.
        let harmonics = |hz: f64| move |t: f64| (1..=(23000.0 / hz) as usize).map(|k| (std::f64::consts::TAU * hz * k as f64 * t).sin() / k as f64).sum::<f64>() * 0.4;
        for (key, most) in [(67u8, -80.0), (72, -80.0), (84, -70.0), (91, -70.0)] {
            let mut rig = Rig::with(RATE, mono(48000, 240000, harmonics(110.0)), |_| {});
            rig.ready();
            rig.note(key, 1.0, 2.0);
            let x = rig.play(0.4);
            let share = db(folded(&x, 110.0 * 2f32.powf((key as f32 - 60.0) / 12.0), RATE));
            assert!(share < most, "key {key}: {share:.1} dB");
        }
    }

    #[test]
    fn a_loop_has_no_seam() {
        // 441 Hz at 44100 Hz is 100 frames a turn: loops of whole turns hold the tone, and to and fro
        // one from a crest to a crest.
        for (looping, start, length, fade, most) in [(LoopMode::Forward, 5000, 10000, 0.0, -80.0), (LoopMode::Forward, 5000, 100, 0.0, -80.0), (LoopMode::Forward, 8000, 12000, 0.05, -80.0), (LoopMode::PingPong, 5025, 10001, 0.0, -80.0)] {
            let mut rig = Rig::with(RATE, sine(44100, 0.6, 441.0), |z| {
                (z.looping, z.loop_start, z.loop_end, z.loop_fade) = (looping, start as f64 / 44100.0, Some((start + length) as f64 / 44100.0), fade);
            });
            rig.ready();
            rig.note(65, 1.0, 100.0);
            let x = rig.play(4.0);
            let (level, left) = tone(&x[24000..], 441.0 * 2f64.powf(5.0 / 12.0), RATE);
            assert!((level - 0.5).abs() < 0.005 && left < most, "{looping:?} of {length} from {start}: {level:.4}, the rest at {left:.1} dB");
        }
    }

    #[test]
    fn a_crossfaded_loop_stays_as_loud() {
        // Noise is like nothing before it; a tone faded with itself where it falls in step is the same.
        let mut seed = 1u32;
        let noise: Vec<f32> = (0..60000).map(|_| voices::random(&mut seed) as f32 - 0.5).collect();
        let mut rig = Rig::with(RATE, AudioBuffer::bare(48000, noise.clone(), noise), |z| {
            (z.looping, z.loop_start, z.loop_end, z.loop_fade) = (LoopMode::Forward, 0.5, Some(1.0), 0.3);
        });
        rig.ready();
        rig.note(60, 1.0, 100.0);
        let x = rig.play(4.0);
        let levels: Vec<f64> = x[4800..].chunks_exact(4800).map(rms).collect();
        let (low, high) = levels.iter().fold((f64::MAX, 0f64), |(l, h), v| (l.min(*v), h.max(*v)));
        assert!(20.0 * (high / low).log10() < 0.8, "from {low:.4} to {high:.4}");
    }

    #[test]
    fn a_loop_until_release_goes_on_to_the_end_of_the_sample() {
        // 200 Hz for half a second, then 1000 Hz.
        let mut rig = Rig::with(RATE, mono(48000, 72000, |t| 0.5 * (std::f64::consts::TAU * if t < 0.5 { 200.0 } else { 1000.0 } * t).sin()), |z| {
            (z.looping, z.loop_start, z.loop_end) = (LoopMode::UntilRelease, 0.2, Some(0.4));
        });
        rig.set(model::RELEASE, 8000.0);
        rig.ready();
        rig.note(60, 1.0, 4.0);
        let held = rig.play(1.99);
        assert!(tone(&held[48000..], 200.0, RATE).1 < -70.0, "round the loop while it is held");
        let after = rig.play(0.8);
        assert!(steepest(&after[..24000]) < 0.08, "over to the rest without a click: {}", steepest(&after));
        let part = &after[20000..30000];
        assert!(tone(part, 1000.0, RATE).0 > 0.1 && tone(part, 200.0, RATE).0 < 0.01, "then on to what comes after it");
    }

    #[test]
    fn it_sounds_the_same_in_any_blocks() {
        let render = |lengths: &[usize]| {
            let mut rig = Rig::with(RATE, sine(44100, 3.0, 300.0), |z| (z.looping, z.loop_start, z.loop_end) = (LoopMode::Forward, 0.1, Some(0.3)));
            for (param, value) in [(model::ATTACK, 30.0), (model::RELEASE, 200.0), (model::FILTER_ON, 1.0), (model::CUTOFF, 900.0), (model::FILTER_ENV, 40.0), (model::F_DECAY, 300.0), (model::LFO_PITCH, 30.0), (model::LFO_RATE, 6.0)] {
                rig.set(param, value);
            }
            rig.ready();
            rig.note(64, 1.0, 1.3);
            rig.note(71, 0.6, 0.77);
            rig.play_in(48000, lengths)[0].clone()
        };
        let whole = render(&[64]);
        for lengths in [&[1usize][..], &[37, 64, 5], &[16]] {
            let other = render(lengths);
            let apart: Vec<f32> = whole.iter().zip(&other).map(|(a, b)| a - b).collect();
            let level = 20.0 * (rms(&apart) / rms(&whole)).log10();
            assert!(level < -50.0, "{lengths:?}: {level:.1} dB apart");
        }
    }

    #[test]
    fn slices_played_one_after_another_are_the_loop_again() {
        let mut seed = 7u32;
        let noise: Vec<f32> = (0..48000).map(|_| (voices::random(&mut seed) as f32 - 0.5) * 0.5).collect();
        let play = |parts: usize| {
            let mut rig = Rig::new(RATE);
            rig.set(model::VELOCITY, 0.0);
            rig.media.insert_sample(Path::new("loop.wav"), AudioBuffer::bare(48000, noise.clone(), noise.clone()));
            rig.model.slices = true;
            rig.model.slicing = Slicing { media: Some(MediaRef { path: Some("loop.wav".into()), ..MediaRef::default() }), cuts: Cuts::Equal, parts, ..Slicing::default() };
            rig.ready();
            let mut played = Vec::new();
            for k in 0..parts {
                // Longer than the slice, which ends by itself.
                rig.note(36 + k as u8, 1.0, 4.0);
                played.extend_from_slice(&rig.play_in(48000 / parts, &[60])[0]);
            }
            played
        };
        let (whole, cut) = (play(1), play(4));
        let apart: Vec<f32> = whole.iter().zip(&cut).map(|(a, b)| a - b).collect();
        let level = 20.0 * (rms(&apart) / rms(&whole)).log10();
        assert!(level < -80.0, "{level:.1} dB apart");
    }

    #[test]
    fn a_slice_on_its_own_ends_without_the_start_of_the_next_hit() {
        // A low tone, and a shrill one all at once where the second slice starts.
        let sound = mono(48000, 48000, |t| if t < 0.5 { 0.3 * (std::f64::consts::TAU * 70.0 * t).cos() } else { 0.9 * (std::f64::consts::TAU * 9000.0 * t).cos() });
        let mut rig = Rig::new(RATE);
        rig.set(model::VELOCITY, 0.0);
        rig.media.insert_sample(Path::new("loop.wav"), sound);
        rig.model.slices = true;
        rig.model.slicing = Slicing { media: Some(MediaRef { path: Some("loop.wav".into()), ..MediaRef::default() }), cuts: Cuts::Equal, parts: 2, ..Slicing::default() };
        rig.ready();
        rig.note(36, 1.0, 4.0);
        let x = rig.play(0.6);
        // The tone moves 0.3 * 2 pi * 70 / 48000 a sample at most.
        let steepest = steepest(&x[4000..]);
        assert!(steepest < 0.004, "it moves {steepest} in a sample");
        assert!(rms(&x[23000..23900]) > 0.1 && x[24600..].iter().all(|v| v.abs() < 1e-4), "it plays to its end, and no further");
    }

    /// One that plays `sound` cut into slices as `cuts` and `parts` have it.
    fn sliced(sound: AudioBuffer, cuts: Cuts, parts: usize) -> Rig {
        let mut rig = Rig::new(RATE);
        for (param, value) in [(model::VELOCITY, 0.0), (model::VOLUME, 0.0)] {
            rig.set(param, value);
        }
        rig.media.insert_sample(Path::new("loop.wav"), sound);
        rig.model.slices = true;
        rig.model.slicing = Slicing { media: Some(MediaRef { path: Some("loop.wav".into()), ..MediaRef::default() }), cuts, parts, sensitivity: 0.7, ..Slicing::default() };
        rig.ready();
        rig
    }

    #[test]
    fn a_vocal_loop_is_cut_at_its_syllables() {
        use super::super::measure::{sung, vowel};
        let voice = |hz: f64| vowel(&sung(RATE as f64, 0.5, |_| hz, 0.0, 40).0, RATE as f64);
        let rest = vec![0.0; 12000];
        let side: Vec<f32> = [rest.clone(), voice(220.0), rest.clone(), voice(247.0), rest].concat().iter().map(|v| *v as f32).collect();
        let mut rig = sliced(AudioBuffer::bare(48000, side.clone(), side), Cuts::Syllables, 1);
        let slicing = rig.model.slicing.clone();
        let starts: Vec<f64> = super::cuts(&slicing, &mut rig.media).iter().map(|c| c[0]).collect();
        assert!(starts.len() == 3 && starts.iter().zip([0.0, 0.25, 1.0]).all(|(a, b)| (a - b).abs() < 0.03), "{starts:?}");
        // The same loop at its hits is listened to for those.
        let hits = Slicing { cuts: Cuts::Hits, ..slicing.clone() };
        assert!(super::waiting(&model::Sampler { slicing: hits, ..rig.model.clone() }, &mut rig.media) == 1 && super::waiting(&rig.model, &mut rig.media) == 0);
    }

    /// The loudest of `x` above 2 kHz, in dB.
    fn ticks(x: &[f32]) -> f64 {
        let mut high = [super::super::dsp::Biquad::default(); 2];
        high.iter_mut().for_each(|h| h.highpass(2000.0, RATE as f64));
        let [a, b] = &mut high;
        20.0 * x.iter().map(|v| b.run(a.run(*v as f64, 0), 0).abs()).skip(200).fold(1e-9, f64::max).log10()
    }

    #[test]
    fn a_slice_starts_and_ends_in_a_tone_without_a_click() {
        // Cut anywhere in a tone that sounds on: its corner at the end, where it turned back over what
        // it had just played, was at -26 dB, and it came in at -34.
        for hz in [60.0, 110.0, 220.0, 440.0] {
            for turn in [0.0, 0.125, 0.25, 0.375] {
                for shift in [-12.0, 0.0, 7.0] {
                    let up = 2f64.powf(shift as f64 / 12.0);
                    // The higher the tone, the more of it going out or coming in is up there.
                    let most = if hz * up < 500.0 { -50.0 } else { -42.0 };
                    let tone = |t: f64| 0.5 * (std::f64::consts::TAU * (hz * (t - 0.25) + turn)).sin();
                    let mut rig = sliced(mono(48000, 48000, tone), Cuts::Equal, 4);
                    rig.set(model::TRANSPOSE, shift);
                    rig.note(37, 1.0, 4.0);
                    let played = [vec![0.0; 300], rig.play(0.25 / up + 0.05)].concat();
                    let heard = ticks(&played);
                    assert!(heard < most, "{hz} Hz, {turn} round, {shift} st: {heard:.1} dB");
                    // Let go early, it goes out over its release.
                    rig.note(37, 1.0, 0.2);
                    let early = ticks(&[vec![0.0; 300], rig.play(0.3)].concat());
                    assert!(early < most, "let go early at {hz} Hz, {turn} round, {shift} st: {early:.1} dB");
                }
            }
        }
    }

    #[test]
    fn backwards_a_zone_ends_without_a_click() {
        let mut rig = Rig::with(RATE, sine(48000, 1.0, 220.0), |_| {});
        let zone = Zone { start: 0.2001, end: Some(0.4013), ..rig.model.zones[0].clone() };
        let set = Set::made(rig.device.id, false, [(&zone, true)].into_iter(), &mut rig.media);
        rig.sampler.follow_zones(&set);
        rig.note(60, 1.0, 4.0);
        let heard = ticks(&[vec![0.0; 300], rig.play(0.4)].concat());
        assert!(heard < -50.0, "{heard:.1} dB");
    }

    #[test]
    fn a_hit_at_a_cut_stays_as_sharp() {
        // A shrill hit over a low tone as loud as it, cut where it starts.
        let sound = |t: f64| {
            let hit = t - 0.5;
            0.4 * (std::f64::consts::TAU * 60.0 * t).sin() + if hit >= 0.0 { 0.4 * (-hit * 60.0).exp() * (std::f64::consts::TAU * 5000.0 * hit).cos() } else { 0.0 }
        };
        let mut rig = sliced(mono(48000, 48000, sound), Cuts::Equal, 2);
        rig.note(37, 1.0, 4.0);
        let x = rig.play(0.1);
        // Just after the hit, which has the lead a slice has before it, it is as it was.
        let lead = 0.0008 * 48000.0;
        let apart = (48..1000).map(|i| (x[i + oversample::DELAY] as f64 - sound(0.5 + (i as f64 - lead) / 48000.0)).abs()).fold(0.0, f64::max);
        assert!(apart < 0.0005, "{apart} apart");
    }

    #[test]
    fn slices_that_follow_each_other_add_up_however_they_are_played() {
        let mut seed = 7u32;
        let noise: Vec<f32> = (0..48000).map(|_| (voices::random(&mut seed) as f32 - 0.5) * 0.5).collect();
        let tone = |t: f64| 0.5 * (std::f64::consts::TAU * 220.0 * t).sin();
        for sound in [AudioBuffer::bare(48000, noise.clone(), noise), mono(48000, 48000, tone)] {
            for (mode, whole, shift, beats) in [(poly::POLY, false, 0.0, 0.5), (poly::POLY, true, 0.0, 0.1), (poly::MONO, false, 0.0, 0.5), (poly::MONO, false, 0.0, 4.0), (poly::POLY, false, 12.0, 0.25)] {
                let play = |parts: usize| {
                    let mut rig = sliced(AudioBuffer::bare(48000, sound.left.to_vec(), sound.right.to_vec()), Cuts::Equal, parts);
                    rig.model.slicing.whole = whole;
                    rig.ready();
                    for (param, value) in [(model::VOICES, mode as f32), (model::TRANSPOSE, shift), (model::RELEASE, 0.0)] {
                        rig.set(param, value);
                    }
                    let frames = 48000 / if shift > 0.0 { 2 } else { 1 } / parts;
                    let mut played = Vec::new();
                    for k in 0..parts {
                        // Each let go of just as the next starts, or too late or early to matter.
                        rig.note(36 + k as u8, 1.0, if parts == 1 { 4.0 } else { beats });
                        played.extend_from_slice(&rig.play_in(frames, &[60])[0]);
                    }
                    played
                };
                let (one, cut) = (play(1), play(4));
                let apart: Vec<f32> = one.iter().zip(&cut).map(|(a, b)| a - b).collect();
                let level = 20.0 * (rms(&apart) / rms(&one)).log10();
                assert!(level < -60.0, "voices {mode}, to its end {whole}, {shift} st, {beats} beats: {level:.1} dB apart");
            }
        }
    }

    #[test]
    fn a_note_starts_and_ends_on_its_sample() {
        let mut rig = Rig::with(RATE, mono(48000, 96000, |_| 0.5), |_| {});
        rig.add("click.wav", mono(48000, 4800, |t| if t < 0.01 { -0.25 } else { 0.0 }), |z| z.play = Play::Release);
        rig.ready();
        // Let go 0.25 beats, 6000 samples, on: over 2 ms, as the sample for that starts.
        rig.note(60, 1.0, 0.25);
        let x = rig.play(0.3);
        let late = oversample::DELAY;
        let first = x.iter().position(|v| *v > 0.25).unwrap();
        assert!((first as isize - late as isize).abs() <= 1, "it starts at {first}, {late} late");
        assert!((x[6000 + late - 30] - 0.5).abs() < 0.01, "held to its end");
        assert!((x[6000 + late + 200] + 0.25).abs() < 0.01, "then what its key being let go plays: {}", x[6000 + late + 200]);
        assert!(x[6000 + late + 600].abs() < 0.001);
    }

    #[test]
    fn a_key_held_sounds_until_it_is_let_go() {
        let mut rig = Rig::with(RATE, sine(48000, 5.0, 300.0), |_| {});
        rig.ready();
        let params = rig.params();
        rig.sampler.note_on(NoteOn::held(60, 1.0), &params);
        assert!(rms(&rig.play(1.0)[40000..]) > 0.3);
        rig.off(60);
        assert!(rms(&rig.play(0.1)[1000..]) < 1e-5);
    }

    #[test]
    fn takes_come_in_turn_and_the_same_from_anywhere_in_the_song() {
        let level = |k: usize| 0.1 * (k + 1) as f64;
        let mut rig = Rig::new(RATE);
        for (param, value) in [(model::VELOCITY, 0.0), (model::VOLUME, 0.0), (model::RELEASE, 0.0)] {
            rig.set(param, value);
        }
        for k in 0..3 {
            rig.add(&format!("take {k}.wav"), mono(48000, 9600, |_| level(k)), |z| z.robin = 1);
        }
        rig.ready();
        let takes = |rig: &mut Rig, count: usize| -> Vec<usize> {
            (0..count)
                .map(|_| {
                    rig.note(60, 1.0, 0.4);
                    let x = rig.play(0.25);
                    (x[4000] as f64 / 0.1).round() as usize
                })
                .collect()
        };
        let all = takes(&mut rig, 24);
        assert!(all.windows(2).enumerate().filter(|(i, _)| (i + 1) % 8 != 0).all(|(_, w)| w[1] % 3 == (w[0] + 1) % 3), "{all:?}");
        let mut from_the_middle = Rig { model: rig.model.clone(), beat: 6.0, ..Rig::new(RATE) };
        from_the_middle.device = rig.device.clone();
        for k in 0..3 {
            from_the_middle.media.insert_sample(Path::new(&format!("take {k}.wav")), mono(48000, 9600, |_| level(k)));
        }
        from_the_middle.ready();
        assert_eq!(takes(&mut from_the_middle, 12)[4..], all[16..], "from beat 8 on, as from the start");
    }

    #[test]
    fn velocity_picks_the_layer_and_a_crossfade_holds_the_level() {
        let mut rig = Rig::new(RATE);
        for (param, value) in [(model::VELOCITY, 0.0), (model::VOLUME, 0.0), (model::RELEASE, 0.0)] {
            rig.set(param, value);
        }
        rig.add("soft.wav", sine(48000, 1.0, 500.0), |z| (z.velocities, z.velocity_fade) = ([1, 80], [0, 20]));
        rig.add("hard.wav", sine(48000, 1.0, 1700.0), |z| (z.velocities, z.velocity_fade) = ([60, 127], [20, 0]));
        rig.ready();
        for (velocity, soft, hard) in [(20, true, false), (110, false, true), (70, true, true)] {
            rig.note(60, velocity as f32 / 127.0, 0.4);
            let x = rig.play(0.25);
            let part = &x[2000..9000];
            let (s, h) = (tone(part, 500.0, RATE).0 > 0.02, tone(part, 1700.0, RATE).0 > 0.02);
            assert_eq!((s, h), (soft, hard), "at {velocity}");
            let loud = 20.0 * (rms(part) / (0.5 / 2f64.sqrt())).log10();
            assert!(loud.abs() < 0.4, "at {velocity}: {loud:.2} dB");
        }
    }

    #[test]
    fn a_choke_group_cuts_off_what_it_has_sounding() {
        let mut rig = Rig::with(RATE, sine(48000, 2.0, 300.0), |z| (z.keys, z.choke, z.play) = ([46, 46], 1, Play::Whole));
        rig.add("closed.wav", mono(48000, 480, |_| 0.0), |z| (z.keys, z.choke, z.play) = ([42, 42], 1, Play::Whole));
        rig.ready();
        rig.note(46, 1.0, 0.1);
        assert!(rms(&rig.play(0.5)[20000..]) > 0.3, "to its end, however short its note");
        rig.note(42, 1.0, 0.1);
        let x = rig.play(0.2);
        assert!(rms(&x[1000..]) < 1e-4 && steepest(&x) < 0.05, "cut off, not clicked off");
    }

    #[test]
    fn one_at_a_time_a_new_note_takes_over_without_a_click() {
        for (mode, glide) in [(poly::MONO, 0.0), (poly::LEGATO, 0.0), (poly::MONO, 120.0), (poly::LEGATO, 120.0)] {
            let mut rig = Rig::with(RATE, sine(48000, 3.0, 220.0), |_| {});
            rig.set(model::VOICES, mode as f32);
            rig.set(model::GLIDE, glide);
            rig.ready();
            rig.note(60, 1.0, 8.0);
            rig.play(0.3);
            rig.note(67, 1.0, 8.0);
            let x = rig.play(0.5);
            assert!(steepest(&x) < 0.045, "{mode} {glide}: {}", steepest(&x));
            assert!(tone(&x[14400..], 220.0 * 2f64.powf(7.0 / 12.0), RATE).1 < -40.0, "{mode} {glide}: only the new note goes on");
        }
    }

    /// A Sampler playing grains of a second of A3 and then a second of A4, its root A3.
    fn grainy(change: impl Fn(&mut Zone)) -> Rig {
        let tone = |i: usize| (std::f32::consts::TAU * if i < 48000 { 220.0 } else { 440.0 } * i as f32 / RATE).sin() * 0.5;
        let side: Vec<f32> = (0..96000).map(tone).collect();
        let mut rig = Rig::with(RATE, AudioBuffer::new(48000, side.clone(), side), |z| {
            z.root = 57;
            change(z);
        });
        rig.set(model::GRAINS, 1.0);
        rig.set(model::GRAIN_SPRAY, 0.0);
        rig.set(model::GRAIN_WIDTH, 0.0);
        rig
    }

    #[test]
    fn grains_are_as_high_as_their_note_from_wherever_they_are_taken() {
        let at = |out: &[f32], hz: f64| db((-20..=20).map(|off| crate::audio::measure::level(out, hz + off as f64, RATE)).sum());
        let mut rig = grainy(|_| {});
        rig.ready();
        rig.note(57, 1.0, 100.0);
        let out = rig.play(1.0);
        assert!(at(&out[24000..], 220.0) - at(&out[24000..], 440.0) > 40.0);
        // Start moves on while the note is held, and what sounds of it with that; its pitch doesn't.
        rig.set(model::START, 70.0);
        let out = rig.play(1.0);
        assert!(at(&out[24000..], 440.0) - at(&out[24000..], 220.0) > 40.0);
        let view = rig.sampler.grains(0).unwrap();
        assert!((view.scan - 0.7).abs() < 0.01 && view.count > 0 && rig.sampler.grains(1).is_none());
        let mut rig = grainy(|_| {});
        rig.ready();
        rig.note(64, 1.0, 100.0);
        let out = rig.play(1.0);
        assert!(at(&out[24000..], 329.6276) - at(&out[24000..], 220.0) > 30.0);
        // Scan goes through it as fast as it was recorded: past the first second into the next.
        let mut rig = grainy(|_| {});
        rig.set(model::GRAIN_SCAN, 100.0);
        rig.ready();
        rig.note(57, 1.0, 100.0);
        let out = rig.play(1.875);
        assert!(at(&out[20000..40000], 220.0) - at(&out[20000..40000], 440.0) > 40.0 && at(&out[60000..84000], 440.0) - at(&out[60000..84000], 220.0) > 40.0);
    }

    #[test]
    fn grains_stay_in_their_zone_and_last_as_long_as_their_note() {
        let at = |out: &[f32], hz: f64| db((-20..=20).map(|off| crate::audio::measure::level(out, hz + off as f64, RATE)).sum());
        // What is after the zone's end is never heard, from however near it they start.
        for play in [Play::Held, Play::Whole] {
            let mut rig = grainy(|z| (z.end, z.play) = (Some(1.0), play));
            rig.set(model::START, 98.0);
            rig.set(model::GRAIN_SPRAY, 30.0);
            rig.set(model::GRAIN_SIZE, 200.0);
            rig.ready();
            rig.note(57, 1.0, 4.0);
            let out = rig.play(2.5);
            assert!(at(&out[24000..90000], 220.0) - at(&out[24000..90000], 440.0) > 35.0, "{play:?}");
            assert!(out[90000..95000].iter().any(|x| x.abs() > 0.05) && out[100000..].iter().all(|x| x.abs() < 1e-4), "{play:?}");
            assert!(rig.sampler.grains(0).is_none());
        }
        // The same each time it is played from the same place in the song.
        let played = || {
            let mut rig = grainy(|_| {});
            rig.set(model::GRAIN_SPRAY, 50.0);
            rig.ready();
            rig.note(57, 1.0, 100.0);
            rig.play(0.4166666666666667)
        };
        assert!(played() == played());
    }

    #[test]
    fn samples_are_let_go_of_off_the_audio_thread() {
        let mut rig = Rig::with(RATE, sine(48000, 1.0, 300.0), |_| {});
        rig.ready();
        rig.note(60, 1.0, 4.0);
        rig.play(0.1);
        let sample = Arc::downgrade(&rig.media.sample(Path::new("one.wav")).unwrap());
        // Its zone is taken away while the note sounds, and the file forgotten.
        rig.model.zones.clear();
        rig.ready();
        rig.media.forget(Path::new("one.wav"));
        assert!(rms(&rig.play(0.1)) > 0.1, "the note goes on");
        rig.sampler.kill_all();
        rig.play(0.1);
        assert!(sample.upgrade().is_some(), "the voice was not the last to hold it");
        let_go();
        assert!(sample.upgrade().is_none(), "and then it is gone");
    }
}
