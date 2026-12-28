//! Recording armed tracks' inputs into audio clips: each track's input is written to a file of its
//! own (see `audio::recording`), and the clip it goes into grows as it comes in.
//!
//! Where it goes:
//! - Looping, into a clip over the loop: the one there already (an audio clip starting and ending
//!   with the loop), else a new one. Each pass round the loop is a take of it, and the comp picks
//!   the newest where it was recorded: the first pass from where recording began, the last up to
//!   where it stopped, every one between over the whole loop. A new clip's own file is the first
//!   pass, the file starting with the loop.
//! - Not looping, with comping on and the playhead inside an audio clip: a take of that clip, which
//!   the comp picks where it was recorded; the clip grows to hold it.
//! - Otherwise into a new clip from where recording began, which pushes aside what it covers.
//!
//! A take plays its file timed as the clip's own file is (`AudioTake`). While recording, the engine
//! hears the clips as they were before (`engine_view`), and what is drawn is an outline of what has
//! been written.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::audio::recording::{Progress, Spec, Written};
use crate::audio_data::AudioBuffer;
use crate::media_cache::MediaCache;
use crate::model::{AudioTake, Clip, ClipContent, ClipKind, Project, Uid};

/// Where a track's recording goes.
#[derive(Clone)]
enum Target {
    /// A clip of its own, made for it.
    Fresh(Uid),
    /// Takes of a clip that was there, as it was.
    Over(Box<Clip>),
}

struct Lane {
    track: Uid,
    path: PathBuf,
    target: Target,
    /// The take ids its passes get, from here on.
    first_take: u32,
    /// How many of the outline's points were drawn last.
    drawn: usize,
}

pub struct AudioRecorder {
    lanes: Vec<Lane>,
    range: Option<(f64, f64)>,
    progress: Arc<Mutex<Progress>>,
    /// Recording has ended and the files are being closed.
    pub stopping: bool,
    outlined: Instant,
}

/// A recording's file in the media folder, named after its track, apart from every other.
fn file_for(track: &str, id: Uid) -> Option<PathBuf> {
    static MADE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = crate::media_store::store_dir()?.join("recordings");
    let clean: String = track.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == ' ' { c } else { '_' }).collect();
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let n = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Some(dir.join(format!("{} {stamp:x}-{}-{n}.wav", clean.trim(), id.0)))
}

/// The tracks that record: armed, not groups, with an input.
pub fn armed(project: &Project) -> Vec<Uid> {
    project.tracks.iter().filter(|t| t.arm && t.takes_clips() && crate::audio::record_source(t).is_some()).map(|t| t.id).collect()
}

/// The passes a file holds, as the song was where each began: (first frame, frames, beat). A
/// pass goes on until the loop comes round (or the song jumps elsewhere); a mark of a little
/// drift or a dropout within it doesn't begin another.
fn passes(w: &Written, rate: u32, beats_per_frame: f64) -> Vec<(u64, u64, f64)> {
    let slack = 0.05 * rate as f64 * beats_per_frame;
    let mut out: Vec<(u64, u64, f64, u32)> = Vec::new();
    for m in &w.marks {
        if let Some(&(frame, _, beat, lap)) = out.last()
            && lap == m.lap
            && (beat + (m.frame - frame) as f64 * beats_per_frame - m.beat).abs() < slack
        {
            continue;
        }
        out.push((m.frame, 0, m.beat, m.lap));
    }
    let ends: Vec<u64> = out.iter().skip(1).map(|p| p.0).chain(std::iter::once(w.frames)).collect();
    out.into_iter().zip(ends).map(|((frame, _, beat, _), end)| (frame, end.saturating_sub(frame), beat)).filter(|p| p.1 > 0).collect()
}

impl AudioRecorder {
    /// Sets up recording each of `tracks` from `playhead`; the engine is asked to begin by the
    /// caller with the specs given back.
    pub fn start(project: &mut Project, tracks: &[Uid], playhead: f64, looping: bool, comping: bool, progress: Arc<Mutex<Progress>>) -> Option<(Self, Vec<Spec>)> {
        let (ls, le) = project.loop_range;
        let range = (looping && le > ls).then_some((ls, le));
        let mut lanes = Vec::new();
        let mut specs = Vec::new();
        for &id in tracks {
            let Some(track) = project.track(id) else { continue };
            let Some((source, channels, mono)) = crate::audio::record_source(track) else { continue };
            let Some(path) = file_for(&track.name, id) else { continue };
            let name = track.name.clone();
            let plain = |c: &&Clip| c.active_loop().is_none() && matches!(&c.content, ClipContent::Audio(m) if m.slices.is_empty());
            let over = match range {
                Some((s, e)) => track.clips.iter().filter(plain).find(|c| (c.start - s).abs() < 1e-6 && (c.end() - e).abs() < 1e-6),
                None if comping => track.clips.iter().filter(plain).find(|c| playhead >= c.start - 1e-9 && playhead < c.end()),
                None => None,
            };
            let (target, first_take) = match over {
                Some(c) => {
                    let ClipContent::Audio(m) = &c.content else { continue };
                    (Target::Over(Box::new(c.clone())), m.next_take_id())
                }
                None => {
                    let (start, length) = range.map_or((playhead, 1.0 / 16.0), |(s, e)| (s, e - s));
                    let mut clip = project.new_clip(ClipKind::Audio, start, length);
                    clip.name = name;
                    if let ClipContent::Audio(m) = &mut clip.content {
                        m.set_path(path.clone());
                    }
                    let clip_id = clip.id;
                    project.track_mut(id)?.clips.push(clip);
                    (Target::Fresh(clip_id), 1)
                }
            };
            specs.push(Spec { track: id, source, channels, mono, path: path.clone(), origin: range.map(|r| r.0) });
            lanes.push(Lane { track: id, path, target, first_take, drawn: 0 });
        }
        if lanes.is_empty() {
            return None;
        }
        Some((Self { lanes, range, progress, stopping: false, outlined: Instant::now() - Duration::from_secs(1) }, specs))
    }

    /// The clips recorded into.
    pub fn clips(&self) -> Vec<Uid> {
        self.lanes
            .iter()
            .map(|l| match &l.target {
                Target::Fresh(id) => *id,
                Target::Over(c) => c.id,
            })
            .collect()
    }

    pub fn tracks(&self) -> Vec<Uid> {
        self.lanes.iter().map(|l| l.track).collect()
    }

    /// The project as the engine is to hear it while recording: the clips recorded into as they
    /// were before, and no new ones.
    pub fn engine_view(&self, project: &Project) -> Project {
        let mut p = project.clone();
        for lane in &self.lanes {
            match &lane.target {
                Target::Fresh(id) => p.remove_clips(&[*id]),
                Target::Over(base) => {
                    if let Some(c) = p.clip_mut(base.id) {
                        *c = (**base).clone();
                    }
                }
            }
        }
        p
    }

    /// Lays what has been written so far into the clips, its outline drawn where its file is.
    pub fn update(&mut self, project: &mut Project, media: &mut MediaCache) {
        let progress = self.progress.lock().unwrap();
        let rate = progress.rate.max(1);
        let redraw = self.outlined.elapsed() > Duration::from_millis(200);
        for lane in &mut self.lanes {
            let Some(w) = progress.takes.iter().find(|w| w.track == lane.track) else { continue };
            write(project, lane, self.range, w, rate);
            if redraw && w.outline.len() != lane.drawn {
                lane.drawn = w.outline.len();
                let points: Vec<f32> = w.outline.iter().flat_map(|p| [p[0], p[1]]).collect();
                media.insert_audio(&lane.path, AudioBuffer::new(rate * 2 / crate::audio::recording::OUTLINE as u32, points.clone(), points));
            }
        }
        if redraw {
            self.outlined = Instant::now();
        }
    }

    /// Whether the files are closed, once recording has ended.
    pub fn done(&self) -> bool {
        self.stopping && self.progress.lock().unwrap().done
    }

    /// Lays the recordings into their clips for good, taking away what recorded nothing. Gives
    /// back the history's label, or why nothing was recorded.
    pub fn finish(mut self, project: &mut Project, media: &mut MediaCache) -> Result<String, String> {
        let progress = std::mem::take(&mut *self.progress.lock().unwrap());
        let rate = progress.rate.max(1);
        let mut made = 0;
        let mut takes = 0;
        let mut errors = Vec::new();
        for lane in &mut self.lanes {
            media.forget(&lane.path);
            let written = progress.takes.iter().find(|w| w.track == lane.track);
            if let Some(e) = written.and_then(|w| w.error.clone()) {
                errors.push(e);
            }
            let count = written.map_or(0, |w| write(project, lane, self.range, w, rate));
            if count == 0 {
                match &lane.target {
                    Target::Fresh(id) => project.remove_clips(&[*id]),
                    Target::Over(base) => {
                        if let Some(c) = project.clip_mut(base.id) {
                            *c = (**base).clone();
                        }
                    }
                }
                // Only the file this recording made, which nothing plays.
                let _ = std::fs::remove_file(&lane.path);
                continue;
            }
            made += 1;
            takes = takes.max(count);
            if let Target::Fresh(id) = lane.target {
                project.settle(&[id]);
            }
        }
        if made == 0 {
            return Err(errors.into_iter().next().unwrap_or_else(|| "Nothing came in to record".into()));
        }
        Ok(if takes > 1 { format!("Record {takes} Takes") } else { "Record Audio".into() })
    }
}

/// Lays what `w` holds into the lane's clip: how many passes it holds.
fn write(project: &mut Project, lane: &Lane, range: Option<(f64, f64)>, w: &Written, rate: u32) -> usize {
    let tempo = project.tempo;
    let spb = crate::model::seconds_per_beat(tempo);
    let seconds = |frames: u64| frames as f64 / rate as f64;
    let beats = |frames: u64| crate::model::seconds_to_beats(seconds(frames), tempo);
    // Each pass as heard: where in the file it starts, the beat it starts at, how many beats.
    let mut heard: Vec<(u64, f64, f64)> = Vec::new();
    for (frame, frames, beat) in passes(w, rate, beats(1)) {
        let (a, b) = (beat, beat + beats(frames));
        let (a2, b2) = match range {
            Some((s, e)) => (a.max(s), b.min(e)),
            None => (a, b),
        };
        if b2 - a2 > 1e-6 {
            heard.push((frame + (crate::model::beats_to_seconds(a2 - a, tempo) * rate as f64).round() as u64, a2, b2 - a2));
        }
        // Not looping, the clip is what was recorded from where it began.
        if range.is_none() {
            break;
        }
    }
    if heard.is_empty() {
        return 0;
    }
    let first = w.marks.first().copied();
    // A pass starts and ends with the loop give or take a few samples of timing: its comp then
    // starts and ends exactly there, not a crossfade from the pass before a hair inside the clip.
    let near = crate::model::seconds_to_beats(0.001, tempo);
    let snap = |a: f64, b: f64, lo: f64, hi: f64| {
        let a = if (a - lo).abs() < near { lo } else { a };
        let b = if (b - hi).abs() < near { hi } else { b };
        (a, b)
    };
    match &lane.target {
        Target::Fresh(id) => {
            let Some(clip) = project.clip_mut(*id) else { return 0 };
            let ClipContent::Audio(m) = &mut clip.content else { return 0 };
            m.takes.clear();
            m.comp.clear();
            match range {
                None => {
                    let (_, start, length) = heard[0];
                    clip.start = start;
                    clip.length = length;
                    clip.offset = 0.0;
                }
                Some((s, e)) => {
                    // The file starts with the loop, or before it where recording began before it.
                    let origin = first.map_or(s, |f| f.beat - beats(f.frame));
                    let offset = Some(s - origin).filter(|o| *o >= beats(1)).unwrap_or(0.0);
                    clip.start = s;
                    clip.length = e - s;
                    clip.offset = offset;
                    for (k, &(frame, at, length)) in heard[1..].iter().enumerate() {
                        let id = k as u32 + 1;
                        let material = offset + (at - s);
                        let shift = seconds(frame) - m.source_at(material, spb);
                        m.takes.push(AudioTake { id, path: Some(lane.path.clone()), media: m.id.clone(), shift, pitch: Default::default() });
                        let (a, b) = snap(material, material + length, offset, offset + e - s);
                        m.comp_range(id, a, b);
                    }
                }
            }
        }
        Target::Over(base) => {
            let Some(clip) = project.clip_mut(base.id) else { return 0 };
            *clip = (**base).clone();
            let (start, offset) = (clip.start, clip.offset);
            let end = heard.iter().map(|h| h.1 + h.2).fold(clip.end(), f64::max);
            clip.length = end - start;
            let ClipContent::Audio(m) = &mut clip.content else { return 0 };
            let media = Some(crate::media_store::id_for(&lane.path));
            for (k, &(frame, at, length)) in heard.iter().enumerate() {
                let id = lane.first_take + k as u32;
                let material = offset + (at - start);
                let shift = seconds(frame) - m.source_at(material, spb);
                m.takes.push(AudioTake { id, path: Some(lane.path.clone()), media: media.clone(), shift, pitch: Default::default() });
                let (a, b) = range.map_or((material, material + length), |(s, e)| snap(material, material + length, offset + (s - start), offset + (e - start)));
                m.comp_range(id, a, b);
            }
        }
    }
    heard.len()
}
