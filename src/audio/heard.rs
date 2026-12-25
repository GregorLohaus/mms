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

use crate::model::{Followed, Uid};
use super::dsp::SLICE;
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
    pub mono: [f32; SLICE],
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

/// How long after the last that came of it something is taken to have stopped, in seconds: longer
/// than any buffer of the engine's.
const GONE: f64 = 0.25;

#[derive(Default)]
struct Recent {
    /// The frame of the last sample.
    end: u64,
    mono: VecDeque<f32>,
}

/// The spectrum a Visualizer last drew of its sound: at which frequencies, how fast it falls, up to
/// which of the evenly spaced moments it was taken, and how high each frequency stood then.
struct Fallen {
    freqs: Vec<f32>,
    fall: f64,
    step: u64,
    heights: Vec<f32>,
}

pub struct Heard {
    rate: f64,
    now: u64,
    levels: HashMap<(Uid, u32), VecDeque<Level>>,
    sounds: HashMap<Uid, Recent>,
    shots: HashMap<Uid, VecDeque<Shot>>,
    fallen: RefCell<HashMap<Uid, Fallen>>,
    followed: Followed,
}

impl Default for Heard {
    fn default() -> Self {
        Self::new(48000.0)
    }
}

impl Heard {
    pub fn new(rate: f64) -> Self {
        Self { rate, now: 0, levels: HashMap::new(), sounds: HashMap::new(), shots: HashMap::new(), fallen: RefCell::default(), followed: Followed::default() }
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
        let gap = start.saturating_sub(recent.end) as usize;
        if start < recent.end || gap > most {
            recent.mono.clear();
        } else {
            recent.mono.extend(std::iter::repeat_n(0.0, if recent.mono.is_empty() { 0 } else { gap }));
        }
        recent.mono.extend(&sound.mono[..sound.len as usize]);
        recent.end = sound.frame;
        let over = recent.mono.len().saturating_sub(most);
        recent.mono.drain(..over);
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
        self.fallen.get_mut().retain(|device, _| self.sounds.contains_key(device));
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

    /// How high each of `freqs` stands in what a Visualizer heard up to now, 0 to 1 as a spectrum is
    /// drawn, what was higher falling from the top to the bottom in `fall` seconds. None when it has
    /// heard nothing lately.
    ///
    /// It is by the sound alone: what fell is taken from it at evenly spaced moments, however often
    /// this is asked. Those looked at before are kept, for one more or two from picture to picture.
    pub fn spectrum(&self, device: Uid, freqs: &[f32], fall: f64) -> Option<Vec<f32>> {
        let heights = |ago: u64| -> Option<Vec<f32>> {
            let samples = VecDeque::from(self.last(device, spectrum::SIZE, ago)?);
            Some(spectrum::levels(&samples, self.rate as f32, freqs)?.into_iter().map(spectrum::height).collect())
        };
        let mut now = heights(0)?;
        const STEP: u64 = spectrum::SIZE as u64 / 4;
        let whole = (fall * self.rate) as u64;
        if whole < STEP {
            return Some(now);
        }
        let fallen = |frames: u64| frames as f32 / whole as f32;
        // The last of the moments before now, and how many of them back something may still show.
        let (last, back) = (self.now / STEP, whole / STEP + 1);
        let mut kept = self.fallen.borrow_mut();
        let from = kept.remove(&device).filter(|k| k.freqs == freqs && k.fall == fall && k.step <= last && k.step + back > last);
        let mut state = from.unwrap_or_else(|| Fallen { freqs: freqs.to_vec(), fall, step: last.saturating_sub(back), heights: vec![0.0; freqs.len()] });
        while state.step < last {
            state.step += 1;
            let fresh = heights(self.now - state.step * STEP);
            for (i, h) in state.heights.iter_mut().enumerate() {
                *h = (*h - fallen(STEP)).max(fresh.as_ref().map_or(0.0, |f| f[i]));
            }
        }
        for (n, h) in now.iter_mut().zip(&state.heights) {
            *n = n.max(h - fallen(self.now - last * STEP));
        }
        kept.insert(device, state);
        Some(now)
    }

    /// The last `count` samples a Visualizer heard up to `ago` samples before now, silence where
    /// there are none; None when it has heard nothing lately.
    pub fn last(&self, device: Uid, count: usize, ago: u64) -> Option<Vec<f32>> {
        let recent = self.sounds.get(&device)?;
        let to = self.now.saturating_sub(ago) as i64;
        // Where in what is kept the first of them is.
        let first = to - count as i64 - (recent.end as i64 - recent.mono.len() as i64);
        if first + count as i64 <= 0 || first >= recent.mono.len() as i64 {
            return None;
        }
        Some((first..first + count as i64).map(|i| if i < 0 { 0.0 } else { recent.mono.get(i as usize).copied().unwrap_or(0.0) }).collect())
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
        s.mono[..s.len as usize].iter().try_for_each(|x| self.0.write_all(&x.to_le_bytes()))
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
                    let mut mono = [0.0; SLICE];
                    for x in &mut mono[..(len as usize).min(SLICE)] {
                        *x = f32::from_le_bytes(self.take()?);
                    }
                    self.heard.sound(&Sound { device, frame, len, mono });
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
            let mono = std::array::from_fn(|i| (k * 50 + i as u64) as f32);
            heard.sound(&Sound { device: DEVICE, frame: (k + 1) * 50, len: 50, mono });
        }
        heard.look(300);
        assert_eq!(heard.last(DEVICE, 4, 0), Some(vec![296.0, 297.0, 298.0, 299.0]), "what comes later isn't heard yet");
        assert_eq!(heard.last(DEVICE, 2, 100), Some(vec![198.0, 199.0]));
        assert_eq!(heard.last(DEVICE, 4, 298), Some(vec![0.0, 0.0, 0.0, 1.0]), "silence before the first");
        heard.look(10_000);
        assert_eq!(heard.last(DEVICE, 4, 0), None);
    }

    #[test]
    fn what_was_written_comes_back_at_its_frames() {
        let mut spool = Spool(Vec::new());
        for k in 0..20u64 {
            // The modulator hears 30 frames later than it is played, the Visualizer at once.
            spool.level(&level((k + 1) * 50 + 30, k as f32 / 20.0)).unwrap();
            spool.sound(&Sound { device: DEVICE, frame: (k + 1) * 50, len: 50, mono: std::array::from_fn(|i| (k * 50 + i as u64) as f32) }).unwrap();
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
