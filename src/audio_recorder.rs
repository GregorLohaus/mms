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

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::audio::recording::{Progress, Spec, Written};
use crate::audio_data::AudioBuffer;
use crate::media_cache::MediaCache;
use crate::model::{AudioTake, Clip, ClipContent, ClipKind, Project, TrackInput, Uid};
use crate::screen::{Captures, Tape, Taped};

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
    film: Option<Film>,
}

pub struct AudioRecorder {
    lanes: Vec<Lane>,
    range: Option<(f64, f64)>,
    progress: Arc<Mutex<Progress>>,
    /// Recording has ended and the files are being closed.
    pub stopping: bool,
    outlined: Instant,
    pub problems: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Made {
    first: f64,
    beats: f64,
}

struct Film {
    input: TrackInput,
    tape: Option<u64>,
    taped: Option<Tape>,
    path: PathBuf,
    picture: PathBuf,
    sound: PathBuf,
    started: f64,
    heard: Vec<(Instant, f64)>,
    turned: bool,
    making: Option<JoinHandle<Result<Made, String>>>,
    made: Option<Result<Made, String>>,
}

struct Job {
    tape: Tape,
    written: Option<Written>,
    rate: u32,
    tempo: f64,
    clock: Option<(Instant, f64, f64)>,
    started: f64,
    path: PathBuf,
    picture: PathBuf,
    sound: PathBuf,
}

impl Film {
    fn hear(&mut self, beat: f64, at: Instant, tempo: f64) {
        if self.turned {
            return;
        }
        if let Some(&(was_at, was)) = self.heard.last() {
            if at <= was_at {
                return;
            }
            let most = at.duration_since(was_at).as_secs_f64() * tempo / 60.0 * 1.5 + 0.25;
            if beat < was - 1e-9 || beat - was > most {
                self.turned = true;
                return;
            }
            if beat <= was + 1e-12 {
                if self.heard.len() == 1 {
                    self.heard[0] = (at, beat);
                }
                return;
            }
        }
        self.heard.push((at, beat));
    }

    fn job(&mut self, written: Option<Written>, rate: u32, tempo: f64) -> Result<Job, String> {
        let tape = self.taped.take().ok_or("The picture wasn't recorded")?;
        let (path, picture, sound) = (self.path.clone(), self.picture.clone(), self.sound.clone());
        Ok(Job { tape, written, rate, tempo, clock: fit(&self.heard, tempo), started: self.started, path, picture, sound })
    }

    fn settle(&mut self, captures: &mut Captures, written: Option<Written>, rate: u32, tempo: f64) -> Result<Made, String> {
        if let Some(made) = self.made.take() {
            return made;
        }
        if let Some(making) = self.making.take() {
            return making.join().unwrap_or_else(|_| Err("Making the film stopped".into()));
        }
        if let Some(tape) = self.tape.take() {
            self.taped = captures.stop(self.input, tape);
        }
        self.job(written, rate, tempo)?.make()
    }
}

impl Job {
    fn make(self) -> Result<Made, String> {
        let made = self.tape.finish().and_then(|taped| assemble(&taped, self.written.as_ref(), self.rate, self.tempo, self.clock, self.started, &self.sound, &self.path));
        let _ = std::fs::remove_file(&self.picture);
        let _ = std::fs::remove_file(&self.sound);
        if made.is_err() {
            let _ = std::fs::remove_file(&self.path);
        }
        made
    }
}

fn seconds_between(from: Instant, to: Instant) -> f64 {
    if to >= from { (to - from).as_secs_f64() } else { -(from - to).as_secs_f64() }
}

fn fit(heard: &[(Instant, f64)], tempo: f64) -> Option<(Instant, f64, f64)> {
    let heard = if heard.len() > 2 { &heard[1..] } else { heard };
    let &(at, beat) = heard.first()?;
    let speed = tempo / 60.0;
    if heard.len() < 8 {
        return Some((at, beat, speed));
    }
    let n = heard.len() as f64;
    let xs: Vec<f64> = heard.iter().map(|(t, _)| seconds_between(at, *t)).collect();
    let (mx, my) = (xs.iter().sum::<f64>() / n, heard.iter().map(|(_, b)| b - beat).sum::<f64>() / n);
    let (mut sxy, mut sxx) = (0.0, 0.0);
    for (x, (_, b)) in xs.iter().zip(heard) {
        sxy += (x - mx) * (b - beat - my);
        sxx += (x - mx) * (x - mx);
    }
    if sxx <= 1e-9 {
        return Some((at, beat, speed));
    }
    let fitted = (sxy / sxx).clamp(speed * 0.995, speed * 1.005);
    Some((at, beat + my - fitted * mx, fitted))
}

#[allow(clippy::too_many_arguments)]
fn assemble(taped: &Taped, written: Option<&Written>, rate: u32, tempo: f64, clock: Option<(Instant, f64, f64)>, started: f64, sound: &Path, path: &Path) -> Result<Made, String> {
    let first = taped.first.filter(|_| taped.frames > 0).ok_or("No picture came in")?;
    let bps = tempo / 60.0;
    let (at, beat, speed) = clock.unwrap_or((first, started, bps));
    let first_beat = beat + speed * seconds_between(at, first);
    let scale = speed / bps;
    let seconds = taped.frames as f64 / taped.fps.max(1) as f64 * scale;
    let heard = match written {
        Some(w) if w.frames > 0 && w.error.is_none() => {
            place(w, rate, first_beat, seconds, bps, sound)?;
            Some(sound)
        }
        _ => None,
    };
    mux(&taped.path, heard, rate, scale, path)?;
    Ok(Made { first: first_beat, beats: seconds * bps })
}

fn place(w: &Written, rate: u32, first: f64, seconds: f64, bps: f64, out: &Path) -> Result<(), String> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let fail = |e: std::io::Error| format!("{}: {e}", out.display());
    let total = (seconds * rate as f64).round().max(0.0) as u64;
    let mut input = std::io::BufReader::new(std::fs::File::open(&w.path).map_err(|e| format!("{}: {e}", w.path.display()))?);
    let mut output = std::io::BufWriter::new(std::fs::File::create(out).map_err(fail)?);
    let silence = [0u8; 8 * 1024];
    let quiet = |output: &mut std::io::BufWriter<std::fs::File>, mut frames: u64| -> std::io::Result<()> {
        while frames > 0 {
            let n = frames.min(1024);
            output.write_all(&silence[..n as usize * 8])?;
            frames -= n;
        }
        Ok(())
    };
    let mut done = 0u64;
    let mut end = f64::NEG_INFINITY;
    for (k, mark) in w.marks.iter().enumerate() {
        let until = w.marks.get(k + 1).map_or(w.frames, |m| m.frame).min(w.frames);
        if mark.beat < end - bps * 0.1 {
            break;
        }
        end = mark.beat + until.saturating_sub(mark.frame) as f64 / rate as f64 * bps;
        let to = ((mark.beat - first) / bps * rate as f64).round() as i64;
        let skip = (done as i64 - to).max(0) as u64;
        let (from, to) = (mark.frame + skip, to.max(done as i64) as u64);
        if from >= until || to >= total {
            continue;
        }
        let n = (until - from).min(total - to);
        quiet(&mut output, to - done).map_err(fail)?;
        input.seek(SeekFrom::Start(44 + from * 8)).map_err(fail)?;
        let copied = std::io::copy(&mut (&mut input).take(n * 8), &mut output).map_err(fail)?;
        quiet(&mut output, n - copied / 8).map_err(fail)?;
        done = to + n;
    }
    quiet(&mut output, total.saturating_sub(done)).map_err(fail)?;
    output.flush().map_err(fail)
}

fn mux(picture: &Path, sound: Option<&Path>, rate: u32, scale: f64, out: &Path) -> Result<(), String> {
    let mut command = crate::platform::command("ffmpeg");
    command.args(["-v", "error", "-nostdin", "-y"]);
    if (scale - 1.0).abs() > 1e-9 {
        command.args(["-itsscale", &format!("{scale:.12}")]);
    }
    command.arg("-i").arg(picture);
    if let Some(sound) = sound {
        command.args(["-f", "f32le", "-ar", &rate.to_string(), "-ac", "2", "-i"]).arg(sound);
    }
    command.args(["-map", "0:v:0", "-c:v", "copy"]);
    if sound.is_some() {
        command.args(["-map", "1:a:0", "-c:a", "pcm_f32le"]);
    }
    command.args(["-f", "matroska"]).arg(out);
    let output = command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).output().map_err(|e| format!("ffmpeg: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    Err(format!("ffmpeg: {}", said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("failed")))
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
    pub fn start(project: &mut Project, tracks: &[Uid], playhead: f64, looping: bool, comping: bool, progress: Arc<Mutex<Progress>>, captures: &mut Captures) -> Result<(Self, Vec<Spec>), String> {
        let (ls, le) = project.loop_range;
        let range = (looping && le > ls).then_some((ls, le));
        let mut lanes = Vec::new();
        let mut specs = Vec::new();
        let mut problems = Vec::new();
        for &id in tracks {
            let Some(track) = project.track(id) else { continue };
            let Some((source, channels, mono)) = crate::audio::record_source(track) else { continue };
            let Some(path) = file_for(&track.name, id) else { continue };
            let name = track.name.clone();
            let film = if track.input.is_video() {
                let picture = path.with_extension("picture.mkv");
                match captures.record(track.input, &picture, project.settings.render_height) {
                    Ok(tape) => Some(Film {
                        input: track.input,
                        tape: Some(tape),
                        taped: None,
                        path: path.with_extension("mkv"),
                        picture,
                        sound: path.with_extension("sound.f32"),
                        started: playhead,
                        heard: Vec::new(),
                        turned: false,
                        making: None,
                        made: None,
                    }),
                    Err(e) => {
                        problems.push(format!("{name}: {e}"));
                        continue;
                    }
                }
            } else {
                None
            };
            let plain = |c: &&Clip| c.active_loop().is_none() && matches!(&c.content, ClipContent::Audio(m) if m.slices.is_empty());
            let over = match range {
                _ if film.is_some() => None,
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
                    let (start, length) = match range {
                        Some((s, e)) if film.is_none() => (s, e - s),
                        _ => (playhead, 1.0 / 16.0),
                    };
                    let mut clip = project.new_clip(if film.is_some() { ClipKind::Video } else { ClipKind::Audio }, start, length);
                    clip.name = name;
                    if let (ClipContent::Audio(m), None) = (&mut clip.content, &film) {
                        m.set_path(path.clone());
                    }
                    let clip_id = clip.id;
                    let Some(track) = project.track_mut(id) else { continue };
                    track.clips.push(clip);
                    (Target::Fresh(clip_id), 1)
                }
            };
            let origin = range.filter(|_| film.is_none()).map(|r| r.0);
            specs.push(Spec { track: id, source, channels, mono, path: path.clone(), origin });
            lanes.push(Lane { track: id, path, target, first_take, drawn: 0, film });
        }
        if lanes.is_empty() {
            return Err(problems.into_iter().next().unwrap_or_else(|| "Nothing to record into".into()));
        }
        Ok((Self { lanes, range, progress, stopping: false, outlined: Instant::now() - Duration::from_secs(1), problems }, specs))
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

    pub fn filming(&self) -> Vec<TrackInput> {
        self.lanes.iter().filter_map(|l| l.film.as_ref().filter(|f| f.tape.is_some()).map(|f| f.input)).collect()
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
    pub fn update(&mut self, project: &mut Project, media: &mut MediaCache, heard: Option<(f64, Instant)>) {
        let progress = self.progress.lock().unwrap();
        let rate = progress.rate.max(1);
        let redraw = self.outlined.elapsed() > Duration::from_millis(200);
        let tempo = project.tempo;
        for lane in &mut self.lanes {
            if let Some(film) = &mut lane.film {
                if self.stopping {
                    if let Some(tape) = film.tape.take() {
                        film.taped = media.captures.stop(film.input, tape);
                    }
                } else if let Some((beat, at)) = heard {
                    film.hear(beat, at, tempo);
                }
                if let (Target::Fresh(id), Some(&(_, last))) = (&lane.target, film.heard.last())
                    && let Some(clip) = project.clip_mut(*id)
                {
                    clip.start = film.started;
                    clip.length = (last - film.started).max(1.0 / 16.0);
                }
                if self.stopping && progress.done && film.making.is_none() && film.made.is_none() {
                    let written = progress.takes.iter().find(|w| w.track == lane.track).cloned();
                    match film.job(written, rate, tempo) {
                        Ok(job) => match std::thread::Builder::new().name("mms film".into()).spawn(move || job.make()) {
                            Ok(making) => film.making = Some(making),
                            Err(e) => film.made = Some(Err(e.to_string())),
                        },
                        Err(e) => film.made = Some(Err(e)),
                    }
                }
                if film.making.as_ref().is_some_and(|m| m.is_finished()) {
                    film.made = film.making.take().map(|m| m.join().unwrap_or_else(|_| Err("Making the film stopped".into())));
                }
                continue;
            }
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
        self.stopping && self.progress.lock().unwrap().done && self.lanes.iter().all(|l| l.film.as_ref().is_none_or(|f| f.made.is_some()))
    }

    /// Lays the recordings into their clips for good, taking away what recorded nothing. Gives
    /// back the history's label, or why nothing was recorded.
    pub fn finish(mut self, project: &mut Project, media: &mut MediaCache) -> Result<String, String> {
        let progress = std::mem::take(&mut *self.progress.lock().unwrap());
        let rate = progress.rate.max(1);
        let mut made = 0;
        let mut takes = 0;
        let mut films = 0;
        let mut errors = Vec::new();
        let tempo = project.tempo;
        for lane in &mut self.lanes {
            media.forget(&lane.path);
            let written = progress.takes.iter().find(|w| w.track == lane.track);
            if let Some(film) = &mut lane.film {
                let result = film.settle(&mut media.captures, written.cloned(), rate, tempo);
                let _ = std::fs::remove_file(&lane.path);
                media.forget(&film.path);
                let Target::Fresh(id) = lane.target else { continue };
                let last = film.heard.last().map(|h| h.1).filter(|_| film.turned);
                let laid = result.and_then(|m| {
                    let (start, end) = (film.started.max(m.first), last.map_or(m.first + m.beats, |l| l.min(m.first + m.beats)));
                    (end - start > 1e-3).then_some((m, start, end)).ok_or_else(|| "Nothing came in to record".to_string())
                });
                match (laid, project.clip_mut(id)) {
                    (Ok((m, start, end)), Some(clip)) => {
                        clip.start = start;
                        clip.length = end - start;
                        clip.offset = start - m.first;
                        if let ClipContent::Video(media) = &mut clip.content {
                            media.set_path(film.path.clone());
                        }
                        project.settle(&[id]);
                        made += 1;
                        films += 1;
                    }
                    (laid, _) => {
                        project.remove_clips(&[id]);
                        let _ = std::fs::remove_file(&film.path);
                        if let Err(e) = laid {
                            errors.push(e);
                        }
                    }
                }
                continue;
            }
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
        Ok(match films {
            0 if takes > 1 => format!("Record {takes} Takes"),
            0 => "Record Audio".into(),
            _ if films == made => "Record Video".into(),
            _ => "Record".into(),
        })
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::recording::Mark;

    fn wav(path: &Path, rate: u32, frames: &[[f32; 2]]) {
        let data = (frames.len() * 8) as u32;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&3u16.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * 8).to_le_bytes());
        out.extend_from_slice(&8u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data.to_le_bytes());
        out.extend(frames.iter().flatten().flat_map(|s| s.to_le_bytes()));
        std::fs::write(path, out).unwrap();
    }

    fn sound_of(path: &Path, rate: u32) -> Vec<f32> {
        let out = crate::platform::command("ffmpeg")
            .args(["-v", "error", "-nostdin", "-i"])
            .arg(path)
            .args(["-map", "0:a", "-ac", "1", "-ar", &rate.to_string(), "-f", "f32le", "-"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        out.stdout.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
    }

    #[test]
    fn the_song_s_clock_is_found_through_what_was_heard() {
        let at = Instant::now();
        let heard: Vec<(Instant, f64)> = (0..200).map(|k| {
            let t = k as f64 * 0.016 + if k % 3 == 0 { 0.002 } else { 0.0 };
            (at + Duration::from_secs_f64(t), 10.0 + 2.0004 * (k as f64 * 0.016))
        }).collect();
        let (from, beat, speed) = fit(&heard, 120.0).unwrap();
        let at_start = beat + speed * seconds_between(from, at);
        assert!((speed - 2.0004).abs() < 2e-4, "{speed}");
        assert!((at_start - 10.0).abs() < 2e-3, "{at_start}");
        let few = fit(&heard[..4], 120.0).unwrap();
        assert_eq!(few.2, 2.0);
        assert!(fit(&[], 120.0).is_none());
    }

    #[test]
    fn a_film_s_sound_is_laid_where_the_song_heard_it() {
        let dir = std::env::temp_dir().join(format!("mms-film-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (rate, fps) = (8000, 10);
        let mut tape = Tape::start(&dir.join("picture.mkv"), [64, 48], fps, 1080).unwrap();
        let grey = Arc::new(vec![128u8; 64 * 48 * 4]);
        let first = Instant::now();
        tape.put(first, &grey, [64, 48], 20);
        let taped = tape.finish().unwrap();
        let path = dir.join("take.wav");
        let tone: Vec<[f32; 2]> = (0..rate).map(|_| [0.5, 0.5]).collect();
        wav(&path, rate, &tone);
        let marks = vec![Mark { frame: 0, beat: 5.0, lap: 0 }, Mark { frame: 4000, beat: 6.5, lap: 0 }];
        let written = Written { path: path.clone(), frames: rate as u64, marks, ..Default::default() };
        let clock = Some((first, 4.0, 2.0));
        let film = dir.join("film.mkv");
        let made = assemble(&taped, Some(&written), rate, 120.0, clock, 4.0, &dir.join("sound.f32"), &film).unwrap();
        assert_eq!(made, Made { first: 4.0, beats: 4.0 });
        let info = crate::media_cache::probe(&film).unwrap();
        assert!(info.has_video && info.has_audio && (info.duration - 2.0).abs() < 0.05, "{info:?}");
        let sound = sound_of(&film, rate);
        assert_eq!(sound.len(), 2 * rate as usize);
        let heard: Vec<usize> = sound.iter().enumerate().filter(|(_, s)| **s > 0.25).map(|(k, _)| k).collect();
        assert_eq!((heard[0], heard.len()), (4000, 8000));
        assert_eq!(heard[3999] + 1, 8000);
        assert_eq!(heard[4000], 10000, "the second stretch where its mark says, after the gap");

        let mut tape = Tape::start(&dir.join("picture.mkv"), [64, 48], fps, 1080).unwrap();
        tape.put(first, &grey, [64, 48], 20);
        let taped = tape.finish().unwrap();
        let faster = Some((first, 4.0, 2.0 * 1.005));
        let made = assemble(&taped, None, rate, 120.0, faster, 4.0, &dir.join("sound.f32"), &film).unwrap();
        assert!((made.beats - 4.02).abs() < 1e-9, "{made:?}");
        let info = crate::media_cache::probe(&film).unwrap();
        assert!(!info.has_audio && (info.duration - 2.01).abs() < 0.006, "the picture runs as long as the song heard it: {info:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
