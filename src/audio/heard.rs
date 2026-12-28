//! What the ears heard (`ears`), kept until it comes out of the speakers: how far each Audio
//! modulator is for the picture, for the plugins' windows and for what the panels show, the sound a
//! Visualizer draws, and where in its films a sampler plays.
//!
//! Everything in it is by the output frame it is heard at. The app takes it in from the engine as it
//! plays and looks at the frame sounding now, the one the playhead is at; a video export reads back
//! what its audio pass wrote and looks at each picture's frame. So both see the same.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::sync::{Arc, LazyLock};

use crate::model::{Followed, Uid};
use super::dsp::SLICE;
use super::dynamics::KeyCuts;
use crate::ui::spectrum;

/// Where an Audio modulator had come to at an output frame, and how loud what it follows was, in dB
/// with its gain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
    pub device: Uid,
    pub modulator: u32,
    pub frame: u64,
    pub level: f32,
    pub value: f32,
}

/// Some of the sound a Visualizer draws, the last of it at `frame`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sound {
    pub device: Uid,
    pub frame: u64,
    pub len: u8,
    /// Left and right.
    pub sides: [[f32; 2]; SLICE],
}

/// What a sampler shows of its films as its output frame `frame` is heard: the one struck last of
/// those sounding, or none.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shot {
    pub device: Uid,
    pub frame: u64,
    pub film: Option<Film>,
}

/// A film an instrument plays as a sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Film {
    /// Which of its samples (see `Device::film`).
    pub sample: u32,
    /// The output frame it was struck at.
    pub struck: u64,
    /// Where in the file it is, in seconds.
    pub at: f64,
}

/// How much of what was heard is kept, in seconds.
pub const KEPT: f64 = 4.0;

/// The level of no sound at all in a spectrum, in dB.
const SILENT: f32 = -200.0;

/// How long after the last that came of it something is taken to have stopped, in seconds: longer
/// than any buffer of the engine's.
const GONE: f64 = 0.25;

/// How many samples lie between two of the moments a sound's spectrum is taken at.
const STEP: i64 = spectrum::SIZE as i64 / 4;

/// How many times a second it is noted how loud each band of a sound is.
const LOUD_RATE: f64 = 400.0;

/// The bands a sound's loudness is told of, in Hz, as an Audio modulator picks them: all of it, the
/// lows, the mids and the highs.
const BANDS: [[f64; 2]; 4] = [[20.0, 20000.0], [20.0, 150.0], [250.0, 2500.0], [5000.0, 20000.0]];

/// How many pitches a spectrum tells of in an octave, from 20 Hz up, and in all.
pub const PITCHES_AN_OCTAVE: f32 = 24.0;
pub const PITCHES: usize = 240;

/// The spectra kept of a sound, by the output frame each ends at.
type Spectra = HashMap<i64, Arc<[f32]>>;

#[derive(Clone, Default)]
struct Recent {
    /// The frame of the last sample.
    end: u64,
    sides: VecDeque<[f32; 2]>,
    /// The highest sample in each of `BANDS`, `LOUD_RATE` times a second, and what there is of the
    /// next so far, from how many samples.
    loud: VecDeque<[f32; 4]>,
    next: [f32; 4],
    count: usize,
    cuts: [KeyCuts; 4],
}

impl Recent {
    /// How many samples each of `loud` is of.
    fn stretch(rate: f64) -> usize {
        (rate / LOUD_RATE).round().max(1.0) as usize
    }

    fn hear(&mut self, sides: &[[f32; 2]], rate: f64) {
        if self.sides.is_empty() {
            for (cut, [low, high]) in self.cuts.iter_mut().zip(BANDS) {
                *cut = KeyCuts::default();
                cut.set(low, high, rate);
            }
        }
        for side in sides {
            for (most, cut) in self.next.iter_mut().zip(&mut self.cuts) {
                let [l, r] = cut.hear(side.map(f64::from));
                *most = most.max(l.abs().max(r.abs()) as f32);
            }
            self.count += 1;
            if self.count == Self::stretch(rate) {
                self.loud.push_back(std::mem::take(&mut self.next));
                self.count = 0;
            }
        }
        self.sides.extend(sides);
    }

    /// Goes on after `gap` samples of silence.
    fn rest(&mut self, gap: usize, rate: f64) {
        let gap = if self.sides.is_empty() { 0 } else { gap };
        self.sides.extend(std::iter::repeat_n([0.0; 2], gap));
        let count = self.count + gap;
        for _ in 0..count / Self::stretch(rate) {
            self.loud.push_back(std::mem::take(&mut self.next));
        }
        self.count = count % Self::stretch(rate);
    }

    fn forget(&mut self) {
        *self = Self { end: self.end, ..Self::default() };
    }

    /// Lets go of all but the last `most` samples.
    fn trim(&mut self, most: usize, rate: f64) {
        self.sides.drain(..self.sides.len().saturating_sub(most));
        self.loud.drain(..self.loud.len().saturating_sub(most / Self::stretch(rate)));
    }

    /// Lets go of what comes after output frame `now`.
    fn end_at(&mut self, now: u64, rate: f64) {
        let over = (self.end.saturating_sub(now) as usize).min(self.sides.len());
        self.sides.truncate(self.sides.len() - over);
        let left = (self.count as i64 - over as i64).div_euclid(Self::stretch(rate) as i64);
        self.loud.truncate((self.loud.len() as i64 + left.min(0)).max(0) as usize);
        self.count = (self.count as i64 - over as i64).rem_euclid(Self::stretch(rate) as i64) as usize;
        self.end = self.end.min(now);
    }
}

/// Moments before now, evenly spaced and the latest first, that a picture has of a sound.
#[derive(Clone, Copy, Debug)]
pub struct Past {
    pub count: usize,
    /// How many `STEP`s lie between two of them.
    every: i64,
    /// How long ago the latest is and how long lies between two, in seconds.
    pub latest: f64,
    pub apart: f64,
}

impl Past {
    pub fn ago(&self, k: usize) -> f64 {
        self.latest + k as f64 * self.apart
    }
}

/// How loud a band of a sound was, up to now.
pub struct Loudness {
    /// The highest sample in each stretch, the latest first.
    peaks: Vec<f32>,
    /// How long ago the latest ended, and how long each is, in seconds.
    latest: f64,
    stretch: f64,
}

impl Loudness {
    /// The highest sample about `ago` seconds ago, going evenly from one stretch to the next.
    pub fn at(&self, ago: f64) -> f32 {
        let at = ((ago - self.latest) / self.stretch).max(0.0);
        let of = |i: usize| self.peaks.get(i).copied().unwrap_or(0.0);
        let i = at as usize;
        of(i) + (of(i + 1) - of(i)) * (at - i as f64) as f32
    }
}

pub struct Heard {
    rate: f64,
    now: u64,
    /// The output frame the song's start was heard at, or would have been, by where it is now.
    origin: Option<i64>,
    levels: HashMap<(Uid, u32), VecDeque<Level>>,
    sounds: HashMap<Uid, Recent>,
    shots: HashMap<Uid, VecDeque<Shot>>,
    spectra: RefCell<HashMap<Uid, Spectra>>,
    followed: Followed,
}

impl Default for Heard {
    fn default() -> Self {
        Self::new(48000.0)
    }
}

impl Heard {
    pub fn new(rate: f64) -> Self {
        Self { rate, now: 0, origin: None, levels: HashMap::new(), sounds: HashMap::new(), shots: HashMap::new(), spectra: RefCell::default(), followed: Followed::default() }
    }

    pub fn rate(&self) -> f64 {
        self.rate
    }

    /// Takes in what a modulator was at, in the order it came.
    pub fn level(&mut self, level: Level) {
        self.levels.entry((level.device, level.modulator)).or_default().push_back(level);
    }

    /// Takes in more of what a Visualizer hears; what is missing between was silence.
    pub fn sound(&mut self, sound: &Sound) {
        let most = (self.rate * KEPT * 2.0) as usize;
        let recent = self.sounds.entry(sound.device).or_default();
        let start = sound.frame.saturating_sub(sound.len as u64);
        let gap = start.saturating_sub(recent.end);
if start < recent.end || gap as usize > most {
            recent.forget();
            self.spectra.get_mut().remove(&sound.device);
        } else {
            recent.rest(gap as usize, self.rate);
        }
        recent.hear(&sound.sides[..sound.len as usize], self.rate);
        recent.end = sound.frame;
        recent.trim(most, self.rate);
    }

    /// The song was played on from where it stands in `still`: what was heard up to there comes before
    /// what has been heard since. Both have been told their `place`.
    pub fn follow(&mut self, still: &Heard) {
        let most = (self.rate * KEPT * 2.0) as usize;
        let join = (self.origin.unwrap_or(0) + (still.song() * self.rate).round() as i64).max(0) as u64;
        for (device, before) in &still.sounds {
            let Some(recent) = self.sounds.get_mut(device).filter(|r| r.end > join) else { continue };
            let first = recent.end - recent.sides.len() as u64;
            let from = join.max(first);
            let mut whole = before.clone();
            whole.end_at(still.now, self.rate);
            whole.rest((still.now - whole.end + from - join) as usize, self.rate);
            let since: Vec<[f32; 2]> = recent.sides.range((from - first) as usize..).copied().collect();
            whole.hear(&since, self.rate);
            whole.end = recent.end;
            whole.trim(most, self.rate);
            *recent = whole;
            self.spectra.get_mut().remove(device);
        }
    }

    /// Where the song's start was heard, to tell when it has gone elsewhere.
    pub fn origin(&self) -> Option<i64> {
        self.origin
    }

    /// The frame it looks at is `seconds` into the song. Where the moments lie that a picture has of
    /// a sound goes by that, so they are the same ones whenever playback began.
    pub fn place(&mut self, seconds: f64) {
        let origin = self.now as i64 - (seconds * self.rate).round() as i64;
        // Told in beats, and from another thread, it strays by a little.
        let slack = (self.rate * 0.002) as i64;
        if self.origin.is_none_or(|o| (o - origin).abs() > slack) {
            self.origin = Some(origin);
        }
    }

    /// How far into the song it looks, in seconds.
    pub fn song(&self) -> f64 {
        (self.now as i64 - self.origin.unwrap_or(0)) as f64 / self.rate
    }

    /// Takes in what a sampler shows, in the order it came. Says whether that was struck anew.
    pub fn shot(&mut self, shot: Shot) -> bool {
        let shots = self.shots.entry(shot.device).or_default();
        let struck = |s: &Shot| s.film.map(|f| f.struck);
        let anew = shot.film.is_some() && shots.back().and_then(struck) != struck(&shot);
        shots.push_back(shot);
        anew
    }

    /// The film `device` shows now.
    pub fn film(&self, device: Uid) -> Option<Film> {
        self.shows(self.shots.get(&device)?)?.film
    }

    /// The last of `shots` up to now, unless that is long ago.
    fn shows(&self, shots: &VecDeque<Shot>) -> Option<Shot> {
        let last = shots.partition_point(|s| s.frame <= self.now).checked_sub(1)?;
        shots.get(last).copied().filter(|s| s.frame + self.gone() >= self.now)
    }

    /// Whether anything was there to hear at the frame it looks at.
    pub fn hears(&self) -> bool {
        self.shots.values().any(|s| self.shows(s).is_some()) || self.followed != Followed::default() || self.sounds.values().any(|s| s.end + self.gone() > self.now)
    }

    /// Whether the last of what it was told is over by `frame`.
    pub fn over(&self, frame: u64) -> bool {
        let last = self.levels.values().filter_map(|l| Some(l.back()?.frame)).chain(self.sounds.values().map(|s| s.end)).chain(self.shots.values().filter_map(|s| Some(s.back()?.frame))).max();
        last.is_none_or(|last| last + self.gone() < frame)
    }

    fn gone(&self) -> u64 {
        (self.rate * GONE) as u64
    }

    /// Looks at output frame `now`.
    pub fn look(&mut self, now: u64) {
        self.now = now;
        let (kept, gone) = ((self.rate * KEPT) as u64, self.gone());
        self.followed.clear();
        self.levels.retain(|key, levels| {
            while levels.front().is_some_and(|l| l.frame + kept < now) {
                levels.pop_front();
            }
            if let Some(level) = at(levels, now, gone) {
                self.followed.set(key.0, key.1, level.value);
            }
            !levels.is_empty()
        });
        self.sounds.retain(|_, recent| recent.end + kept > now);
        self.shots.retain(|_, shots| {
            // The last up to now is what shows.
            while shots.get(1).is_some_and(|s| s.frame <= now) {
                shots.pop_front();
            }
            shots.back().is_some_and(|s| s.frame + kept > now)
        });
        let oldest = now as i64 - (self.rate * KEPT * 2.0) as i64;
        self.spectra.get_mut().retain(|device, spectra| {
            spectra.retain(|frame, _| *frame > oldest);
            self.sounds.contains_key(device)
        });
    }

    /// Forgets everything, for another engine that counts its frames from nothing at `rate`.
    pub fn restart(&mut self, rate: f64) {
        *self = Self::new(rate);
    }

    /// How far each modulator is now.
    pub fn followed(&self) -> &Followed {
        &self.followed
    }

    /// How a modulator got to where it is over the last `seconds`, in `count` steps up to now: how
    /// loud what it follows was, in dB, and how far that put it; nothing where nothing was heard.
    pub fn trace(&self, device: Uid, modulator: u32, seconds: f64, count: usize) -> Vec<Option<(f32, f32)>> {
        let levels = self.levels.get(&(device, modulator));
        let gone = self.gone();
        (0..count)
            .map(|i| {
                let ago = (count - 1 - i) as f64 / (count - 1).max(1) as f64 * seconds;
                let level = at(levels?, self.now.checked_sub((ago * self.rate) as u64)?, gone)?;
                Some((level.level, level.value))
            })
            .collect()
    }

    /// The moments of the last `seconds`, `most` of them at most. They lie at whole steps of the
    /// song, so as it goes on they are the same ones, further and further back.
    pub fn past(&self, seconds: f64, most: usize) -> Past {
        let steps = seconds * self.rate / STEP as f64;
        let every = (steps / most.max(1) as f64).ceil().max(1.0) as i64;
        let since = (self.now as i64 - self.origin.unwrap_or(0)).rem_euclid(STEP * every);
        let count = (steps / every as f64 - since as f64 / (STEP * every) as f64).floor() + 1.0;
        Past { count: count.clamp(0.0, most as f64) as usize, every, latest: since as f64 / self.rate, apart: (STEP * every) as f64 / self.rate }
    }

    /// The spectrum of what a Visualizer heard up to now, and then of the moments of `past`; none
    /// when it has heard nothing lately. What was louder falls by all of a spectrum's height in `fall`
    /// seconds, and what sounded between two of the moments is in the later one.
    ///
    /// It is by the sound alone, however often this is asked. The spectra taken are kept, for one
    /// more or two from picture to picture.
    pub fn spectra(&self, device: Uid, fall: f64, past: &Past) -> Vec<Vec<f32>> {
        let Some(mut now) = self.spectrum(device, self.now as i64) else { return Vec::new() };
        let (count, every) = (past.count, past.every);
        let song = self.now as i64 - self.origin.unwrap_or(0);
        let (step, past) = (song.div_euclid(STEP), song.rem_euclid(STEP));
        let falls = |samples: i64| if fall > 0.0 { (samples as f64 / self.rate / fall) as f32 * (spectrum::db_at(1.0) - spectrum::db_at(0.0)) } else { f32::INFINITY };
        // How many of them back one still shows that has been falling since.
        let lasting = (fall * self.rate) as i64 / STEP + 1;
        // The last whole one, and the earliest of the moments.
        let newest = step.div_euclid(every);
        let oldest = (newest - count as i64) * every;
        let mut kept = self.spectra.borrow_mut();
        let kept = kept.entry(device).or_default();
        let mut moments = Vec::with_capacity(count + 1);
        let (mut state, mut most) = (vec![SILENT; PITCHES], vec![SILENT; PITCHES]);
        let drop = falls(STEP);
        let first = if count == 0 { step - lasting } else { oldest - lasting };
        for k in first..=step {
            let frame = self.now as i64 - past - (step - k) * STEP;
            let fresh = kept.entry(frame).or_insert_with(|| self.spectrum(device, frame).unwrap_or_else(|| vec![SILENT; PITCHES]).into());
            for ((s, m), f) in state.iter_mut().zip(&mut most).zip(fresh.iter()) {
                *s = (*s - drop).max(*f);
                *m = m.max(*s);
            }
            if k.rem_euclid(every) == 0 {
                if k > oldest && count > 0 {
                    moments.push(most.clone());
                }
                most.fill(SILENT);
            }
        }
        let since = falls(past);
        for (n, s) in now.iter_mut().zip(&state) {
            *n = n.max(s - since);
        }
        moments.push(now);
        moments.reverse();
        moments
    }

    /// The spectrum of what a Visualizer heard up to output frame `frame`: how loud each of `PITCHES`
    /// is, in dB as a spectrum is drawn, tilted.
    fn spectrum(&self, device: Uid, frame: i64) -> Option<Vec<f32>> {
        static AT: LazyLock<Vec<f32>> = LazyLock::new(|| (0..PITCHES).map(|k| 20.0 * 2f32.powf(k as f32 / PITCHES_AN_OCTAVE)).collect());
        let samples = VecDeque::from(self.last(device, spectrum::SIZE, u64::try_from(self.now as i64 - frame).ok()?)?);
        spectrum::levels(&samples, self.rate as f32, &AT)
    }

    /// How loud what a Visualizer heard was over the last `seconds`: all of it (0), or its lows, mids
    /// or highs. None when it has heard nothing lately.
    pub fn loudness(&self, device: Uid, band: usize, seconds: f64) -> Option<Loudness> {
        let recent = self.sounds.get(&device)?;
        let stretch = Recent::stretch(self.rate) as f64;
        // How long before now the last stretch noted ended, in samples.
        let latest = self.now as f64 - (recent.end as f64 - recent.count as f64);
        let skip = (-latest / stretch).ceil().max(0.0);
        let count = (seconds * self.rate / stretch).ceil() as usize + 2;
        let peaks = recent.loud.iter().rev().skip(skip as usize).take(count).map(|l| l[band]).collect();
        Some(Loudness { peaks, latest: (latest + skip * stretch) / self.rate, stretch: stretch / self.rate })
    }

    /// The last `count` samples a Visualizer heard up to `ago` samples before now, both sides as
    /// one, silence where there are none; None when it has heard nothing lately.
    pub fn last(&self, device: Uid, count: usize, ago: u64) -> Option<Vec<f32>> {
        Some(self.last_sides(device, count, ago)?.map(|[l, r]| (l + r) * 0.5).collect())
    }

    /// The same, left and right.
    pub fn last_sides(&self, device: Uid, count: usize, ago: u64) -> Option<impl Iterator<Item = [f32; 2]>> {
        let recent = self.sounds.get(&device)?;
        let to = self.now.saturating_sub(ago) as i64;
        // Where in what is kept the first of them is.
        let first = to - count as i64 - (recent.end as i64 - recent.sides.len() as i64);
        if first + count as i64 <= 0 || first >= recent.sides.len() as i64 {
            return None;
        }
        Some((first..first + count as i64).map(|i| usize::try_from(i).ok().and_then(|i| recent.sides.get(i).copied()).unwrap_or([0.0; 2])))
    }
}

/// Writes what was heard for `Replay` to read back: each thing that was, then a mark wherever
/// everything heard up to a frame has been written.
pub struct Spool<W: Write>(pub W);

/// What comes next in it.
const LEVEL: u8 = 0;
const SOUND: u8 = 1;
const MARK: u8 = 2;
const SHOT: u8 = 3;
/// A `Shot` of no film.
const DARK: u8 = 4;

impl<W: Write> Spool<W> {
    pub fn level(&mut self, l: &Level) -> io::Result<()> {
        self.head(LEVEL, l.device, l.frame)?;
        self.0.write_all(&l.modulator.to_le_bytes())?;
        self.0.write_all(&l.level.to_le_bytes())?;
        self.0.write_all(&l.value.to_le_bytes())
    }

    pub fn sound(&mut self, s: &Sound) -> io::Result<()> {
        self.head(SOUND, s.device, s.frame)?;
        self.0.write_all(&[s.len])?;
        s.sides[..s.len as usize].iter().flatten().try_for_each(|x| self.0.write_all(&x.to_le_bytes()))
    }

    pub fn shot(&mut self, s: &Shot) -> io::Result<()> {
        let Some(film) = s.film else { return self.head(DARK, s.device, s.frame) };
        self.head(SHOT, s.device, s.frame)?;
        self.0.write_all(&film.sample.to_le_bytes())?;
        self.0.write_all(&film.struck.to_le_bytes())?;
        self.0.write_all(&film.at.to_le_bytes())
    }

    /// All there is up to output frame `frame` has been written.
    pub fn mark(&mut self, frame: u64) -> io::Result<()> {
        self.head(MARK, Uid(0), frame)
    }

    fn head(&mut self, kind: u8, device: Uid, frame: u64) -> io::Result<()> {
        self.0.write_all(&[kind])?;
        self.0.write_all(&device.0.to_le_bytes())?;
        self.0.write_all(&frame.to_le_bytes())
    }
}

/// Reads back what a `Spool` wrote as the frames it was heard at come round.
pub struct Replay<R: Read> {
    from: R,
    /// How far what has been read goes.
    read: u64,
    pub heard: Heard,
}

impl<R: Read> Replay<R> {
    pub fn new(from: R, rate: f64) -> Self {
        Self { from, read: 0, heard: Heard::new(rate) }
    }

    /// Goes on to output frame `now`.
    pub fn advance(&mut self, now: u64) -> io::Result<()> {
        while self.read < now {
            let [kind] = self.take()?;
            let (device, frame) = (Uid(u64::from_le_bytes(self.take()?)), u64::from_le_bytes(self.take()?));
            match kind {
                LEVEL => {
                    let (modulator, level, value) = (u32::from_le_bytes(self.take()?), f32::from_le_bytes(self.take()?), f32::from_le_bytes(self.take()?));
                    self.heard.level(Level { device, modulator, frame, level, value });
                }
                SOUND => {
                    let [len] = self.take()?;
                    let mut sides = [[0.0; 2]; SLICE];
                    for x in sides[..(len as usize).min(SLICE)].iter_mut().flatten() {
                        *x = f32::from_le_bytes(self.take()?);
                    }
                    self.heard.sound(&Sound { device, frame, len, sides });
                }
                SHOT => {
                    let film = Film { sample: u32::from_le_bytes(self.take()?), struck: u64::from_le_bytes(self.take()?), at: f64::from_le_bytes(self.take()?) };
                    self.heard.shot(Shot { device, frame, film: Some(film) });
                }
                DARK => {
                    self.heard.shot(Shot { device, frame, film: None });
                }
                _ => self.read = frame,
            }
        }
        self.heard.look(now);
        Ok(())
    }

    fn take<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let mut bytes = [0; N];
        self.from.read_exact(&mut bytes)?;
        Ok(bytes)
    }
}

/// Where a modulator was at `frame`, between the two it told of on either side; None before the first,
/// and once nothing has come for `gone` frames.
fn at(levels: &VecDeque<Level>, frame: u64, gone: u64) -> Option<Level> {
    let after = levels.partition_point(|l| l.frame <= frame);
    let before = levels.get(after.checked_sub(1)?)?;
    let Some(next) = levels.get(after).filter(|n| n.frame - before.frame <= gone) else {
        return (before.frame + gone >= frame).then_some(*before);
    };
    let part = (frame - before.frame) as f32 / (next.frame - before.frame).max(1) as f32;
    let between = |a: f32, b: f32| a + (b - a) * part;
    Some(Level { frame, level: between(before.level, next.level), value: between(before.value, next.value), ..*before })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICE: Uid = Uid(7);

    fn level(frame: u64, value: f32) -> Level {
        Level { device: DEVICE, modulator: 1, frame, level: -20.0, value }
    }

    #[test]
    fn a_modulator_is_where_the_sound_now_heard_put_it() {
        let mut heard = Heard::new(1000.0);
        for i in 0..20 {
            heard.level(level(i * 100, i as f32 / 20.0));
        }
        for (now, value) in [(100, 0.05), (150, 0.075), (1900, 0.95), (2100, 0.95), (2200, 0.0)] {
            heard.look(now);
            assert!((heard.followed().at(DEVICE, 1) - value).abs() < 1e-6, "{} at {now}", heard.followed().at(DEVICE, 1));
        }
        assert_eq!(heard.followed().at(DEVICE, 2), 0.0, "one never heard of is at rest");
        heard.look(1000);
        let trace = heard.trace(DEVICE, 1, 0.5, 6);
        assert_eq!(trace.iter().map(|t| (t.unwrap().1 * 100.0).round()).collect::<Vec<_>>(), [25.0, 30.0, 35.0, 40.0, 45.0, 50.0]);
    }

    #[test]
    fn a_sound_comes_back_as_long_ago_as_asked_for() {
        let mut heard = Heard::new(1000.0);
        for k in 0..10u64 {
            let sides = std::array::from_fn(|i| [(k * 50 + i as u64) as f32; 2]);
            heard.sound(&Sound { device: DEVICE, frame: (k + 1) * 50, len: 50, sides });
        }
        heard.look(300);
        assert_eq!(heard.last(DEVICE, 4, 0), Some(vec![296.0, 297.0, 298.0, 299.0]), "what comes later isn't heard yet");
        assert_eq!(heard.last(DEVICE, 2, 100), Some(vec![198.0, 199.0]));
        assert_eq!(heard.last(DEVICE, 4, 298), Some(vec![0.0, 0.0, 0.0, 1.0]), "silence before the first");
        heard.look(10_000);
        assert_eq!(heard.last(DEVICE, 4, 0), None);
    }

    #[test]
    fn played_on_from_where_it_stood_a_song_has_what_was_before() {
        let device = Uid(1);
        // A second of a tone heard while it stood, then the same tone from an engine that starts anew.
        let hear = |heard: &mut Heard, from: u64, song: u64, blocks: u64| {
            for k in 0..blocks {
                let sides = std::array::from_fn(|i| [((song + k * SLICE as u64 + i as u64) as f32 * 0.05).sin(); 2]);
                heard.sound(&Sound { device, frame: from + (k + 1) * SLICE as u64, len: SLICE as u8, sides });
            }
            heard.look(from + blocks * SLICE as u64);
            heard.place((song + blocks * SLICE as u64) as f64 / 48000.0);
        };
        let (mut still, mut live, mut whole) = (Heard::new(48000.0), Heard::new(48000.0), Heard::new(48000.0));
        hear(&mut still, 0, 0, 750);
        hear(&mut live, 1_000_000, 48000, 75);
        live.follow(&still);
        hear(&mut whole, 0, 0, 825);
        assert_eq!(live.last(device, 20_000, 0), whole.last(device, 20_000, 0));
        let spectra = |heard: &Heard| heard.spectra(device, 0.3, &heard.past(1.0, 16));
        let (live, whole) = (spectra(&live), spectra(&whole));
        assert!(whole.len() > 8 && live.len() == whole.len());
        assert!(live.iter().flatten().zip(whole.iter().flatten()).all(|(a, b)| (a - b).abs() < 0.01));
    }

    #[test]
    fn what_was_written_comes_back_at_its_frames() {
        let mut spool = Spool(Vec::new());
        for k in 0..20u64 {
            // The modulator hears 30 frames later than it is played, the Visualizer at once.
            spool.level(&level((k + 1) * 50 + 30, k as f32 / 20.0)).unwrap();
            spool.sound(&Sound { device: DEVICE, frame: (k + 1) * 50, len: 50, sides: std::array::from_fn(|i| [(k * 50 + i as u64) as f32; 2]) }).unwrap();
            let film = (k >= 10).then(|| Film { sample: 3, struck: 501, at: (k - 10) as f64 * 0.05 });
            spool.shot(&Shot { device: DEVICE, frame: (k + 1) * 50, film }).unwrap();
            spool.mark((k + 1) * 50).unwrap();
        }
        let mut replay = Replay::new(&spool.0[..], 1000.0);
        for now in [0, 33, 80, 105, 400, 1000] {
            replay.advance(now).unwrap();
            let expected = if now < 80 { 0.0 } else { (now - 80) as f32 / 1000.0 };
            assert!((replay.heard.followed().at(DEVICE, 1) - expected).abs() < 1e-6, "{} at {now}", replay.heard.followed().at(DEVICE, 1));
            assert_eq!(replay.heard.last(DEVICE, 1, 0), (now > 0).then(|| vec![now as f32 - 1.0]));
            assert_eq!(replay.heard.film(DEVICE), (now >= 550).then_some(Film { sample: 3, struck: 501, at: 0.45 }), "at {now}");
        }
        assert!(replay.advance(1001).is_err(), "nothing was written past the end");
    }
}
