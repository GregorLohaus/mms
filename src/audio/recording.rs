//! Writing what comes in to files while recording, on a thread of its own: the audio thread hands
//! over what it read of the inputs, each stretch with where in the song it was heard, and this
//! writes each recording track's channels into its file and says how far it got.

use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::model::Uid;

/// Where what is recorded comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Input {
    /// The input device.
    #[default]
    Device,
    /// The system's sound.
    System,
    /// What one program plays.
    Program(crate::model::Program),
    /// What this track takes of another.
    Inside(Uid),
}

/// A stretch of what came in, as the audio thread hands it over: `frames` frames of every
/// channel of its input (`width` of them) follow it in the samples' ring.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Piece {
    pub frames: u32,
    pub width: u16,
    pub source: Input,
    /// Where in the song its first frame was heard, and how far on each next one is (0 when the
    /// song wasn't playing there: it isn't recorded).
    pub beat: f64,
    pub beats_per_sample: f64,
    pub lap: u32,
    /// Recording has ended: nothing follows.
    pub end: bool,
}

/// What a track records: which channels of its input, into which file.
#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub track: Uid,
    /// The input it records from, and its channels there.
    pub source: Input,
    pub channels: (usize, usize),
    pub mono: bool,
    pub path: PathBuf,
    /// The beat the file starts at: silence is written up to where recording begins after it, so
    /// the file lines up with the song from there (the start of a loop recorded over).
    pub origin: Option<f64>,
}

/// Where the song was when the file was at `frame`: where recording began, and each time it went
/// on from elsewhere (round the loop).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
    pub frame: u64,
    pub beat: f64,
    pub lap: u32,
}

/// How many frames of a file go into a frame of its outline.
pub const OUTLINE: usize = 48;

/// A track's file as written so far.
#[derive(Clone, Debug, Default)]
pub struct Written {
    pub track: Uid,
    pub path: PathBuf,
    pub frames: u64,
    pub marks: Vec<Mark>,
    /// Where the song is at the end of what is written.
    pub end: f64,
    /// The lowest and highest sample of every `OUTLINE` frames, for drawing it while it grows.
    pub outline: Vec<[f32; 2]>,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct Progress {
    pub rate: u32,
    pub takes: Vec<Written>,
    /// The files are complete and closed.
    pub done: bool,
}

enum Order {
    Start(Vec<Spec>, u32),
    Stop,
}

/// The thread that writes the files, and what it says of them.
pub struct Writer {
    orders: Sender<Order>,
    pub progress: Arc<Mutex<Progress>>,
}

/// A WAV file of 32-bit floats being written, its sizes put in once it is done.
struct Wav {
    file: std::io::BufWriter<std::fs::File>,
    channels: u16,
    frames: u64,
}

impl Wav {
    fn create(path: &std::path::Path, channels: u16, rate: u32) -> std::io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut file = std::io::BufWriter::with_capacity(1 << 16, std::fs::File::create(path)?);
        file.write_all(&header(channels, rate, 0))?;
        Ok(Self { file, channels, frames: 0 })
    }

    fn finish(mut self) -> std::io::Result<()> {
        let data = self.frames * self.channels as u64 * 4;
        self.file.flush()?;
        let file = self.file.get_mut();
        file.seek(SeekFrom::Start(4))?;
        file.write_all(&(36u32.saturating_add(data.min(u32::MAX as u64 - 36) as u32)).to_le_bytes())?;
        file.seek(SeekFrom::Start(40))?;
        file.write_all(&(data.min(u32::MAX as u64) as u32).to_le_bytes())?;
        file.sync_all()
    }
}

fn header(channels: u16, rate: u32, data: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(44);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&3u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * channels as u32 * 4).to_le_bytes());
    out.extend_from_slice(&(channels * 4).to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    out
}

/// Reads a WAV file this writes: its rate, and its frames' samples a channel each.
#[cfg(test)]
pub fn read_wav(path: &std::path::Path) -> (u32, Vec<Vec<f32>>) {
    let bytes = std::fs::read(path).unwrap();
    let channels = u16::from_le_bytes([bytes[22], bytes[23]]) as usize;
    let rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    let data = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]) as usize;
    let mut out = vec![Vec::new(); channels];
    for (k, s) in bytes[44..44 + data].as_chunks::<4>().0.iter().enumerate() {
        out[k % channels].push(f32::from_le_bytes([s[0], s[1], s[2], s[3]]));
    }
    (rate, out)
}

/// What a round of the writer added to one file, for its progress.
#[derive(Default)]
struct Grown {
    frames: u64,
    marks: Vec<Mark>,
    end: f64,
    outline: Vec<[f32; 2]>,
}

struct Open {
    spec: Spec,
    wav: Option<Wav>,
    /// The last mark: the frame, the beat and the lap there. A frame elsewhere than it goes on to
    /// is marked afresh.
    next: Option<(u64, f64, u32)>,
    low: f32,
    high: f32,
    gathered: usize,
}

impl Writer {
    pub fn start(samples: rtrb::Consumer<f32>, pieces: rtrb::Consumer<Piece>) -> Self {
        let (tx, rx) = channel();
        let progress = Arc::new(Mutex::new(Progress::default()));
        let shared = progress.clone();
        let _ = std::thread::Builder::new().name("recording".into()).spawn(move || run(rx, samples, pieces, shared));
        Self { orders: tx, progress }
    }

    /// Begins writing `specs` at `rate` from what comes in next.
    pub fn begin(&self, specs: Vec<Spec>, rate: u32) {
        *self.progress.lock().unwrap() = Progress { rate, ..Default::default() };
        let _ = self.orders.send(Order::Start(specs, rate));
    }

    /// Ends the files once the audio thread says recording has ended (or soon, if it doesn't).
    pub fn end(&self) {
        let _ = self.orders.send(Order::Stop);
    }
}

fn run(orders: Receiver<Order>, mut samples: rtrb::Consumer<f32>, mut pieces: rtrb::Consumer<Piece>, progress: Arc<Mutex<Progress>>) {
    let mut open: Vec<Open> = Vec::new();
    let mut stopping: Option<Instant> = None;
    let mut ended = false;
    let mut frame = Vec::new();
    loop {
        match orders.recv_timeout(Duration::from_millis(5)) {
            Ok(Order::Start(specs, rate)) => {
                close(&mut open, &progress);
                let mut p = progress.lock().unwrap();
                *p = Progress { rate, ..Default::default() };
                for spec in specs {
                    let channels = if spec.mono { 1 } else { 2 };
                    let (wav, error) = match Wav::create(&spec.path, channels, rate) {
                        Ok(w) => (Some(w), None),
                        Err(e) => (None, Some(format!("{}: {e}", spec.path.display()))),
                    };
                    p.takes.push(Written { track: spec.track, path: spec.path.clone(), error, ..Default::default() });
                    open.push(Open { spec, wav, next: None, low: 0.0, high: 0.0, gathered: 0 });
                }
                stopping = None;
                ended = false;
            }
            Ok(Order::Stop) => stopping = Some(Instant::now()),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                close(&mut open, &progress);
                return;
            }
        }
        // What is written goes to the progress in one go, after each round.
        let mut grown: Vec<Grown> = open.iter().map(|_| Grown::default()).collect();
        while let Ok(piece) = pieces.peek().copied() {
            if piece.end {
                let _ = pieces.pop();
                ended = true;
                continue;
            }
            let n = piece.frames as usize * piece.width as usize;
            if samples.slots() < n {
                break;
            }
            let _ = pieces.pop();
            let Ok(chunk) = samples.read_chunk(n) else { break };
            let (a, b) = chunk.as_slices();
            let recorded = piece.beats_per_sample > 0.0;
            if recorded && !open.is_empty() {
                let width = piece.width as usize;
                for (o, g) in open.iter_mut().zip(grown.iter_mut()) {
                    let Some(wav) = o.wav.as_mut().filter(|_| o.spec.source == piece.source) else { continue };
                    let (l, r) = o.spec.channels;
                    if r >= width {
                        continue;
                    }
                    // Read a little early or late as the callbacks come (a few milliseconds), it
                    // goes on from the last mark; further off, it is marked afresh.
                    let slack = piece.beats_per_sample * rate_of(&progress) as f64 * 0.005;
                    let continues = o.next.is_some_and(|(frame, beat, lap)| lap == piece.lap && (beat + (wav.frames - frame) as f64 * piece.beats_per_sample - piece.beat).abs() < slack + 1e-9);
                    frame.clear();
                    if wav.frames == 0
                        && let Some(origin) = o.spec.origin
                    {
                        // At most ten minutes of it: a beat that far off is a mistake.
                        let lead = (((piece.beat - origin) / piece.beats_per_sample).round().max(0.0) as u64).min(rate_of(&progress) as u64 * 600);
                        let zeros = lead as usize * if o.spec.mono { 1 } else { 2 };
                        frame.resize(zeros * 4, 0);
                        g.outline.extend(std::iter::repeat_n([0.0, 0.0], lead as usize / OUTLINE));
                        wav.frames = lead;
                    }
                    if !continues {
                        g.marks.push(Mark { frame: wav.frames, beat: piece.beat, lap: piece.lap });
                        o.next = Some((wav.frames, piece.beat, piece.lap));
                    }
                    let at = |k: usize| if k < a.len() { a[k] } else { b[k - a.len()] };
                    for f in 0..piece.frames as usize {
                        let (x, y) = (at(f * width + l), at(f * width + r));
                        if o.spec.mono {
                            frame.extend_from_slice(&x.to_le_bytes());
                        } else {
                            frame.extend_from_slice(&x.to_le_bytes());
                            frame.extend_from_slice(&y.to_le_bytes());
                        }
                        o.low = o.low.min(x).min(y);
                        o.high = o.high.max(x).max(y);
                        o.gathered += 1;
                        if o.gathered == OUTLINE {
                            g.outline.push([o.low, o.high]);
                            (o.low, o.high, o.gathered) = (0.0, 0.0, 0);
                        }
                    }
                    if wav.file.write_all(&frame).is_err() {
                        o.wav = None;
                        continue;
                    }
                    wav.frames += piece.frames as u64;
                    g.frames = wav.frames;
                    g.end = piece.beat + piece.frames as f64 * piece.beats_per_sample;
                }
            }
            chunk.commit_all();
        }
        if !open.is_empty() {
            let mut p = progress.lock().unwrap();
            for ((w, g), o) in p.takes.iter_mut().zip(grown).zip(&open) {
                if g.frames > 0 {
                    w.frames = g.frames;
                    w.end = g.end;
                }
                w.marks.extend(g.marks);
                w.outline.extend(g.outline);
                if o.wav.is_none() && w.error.is_none() {
                    w.error = Some(format!("{}: could not write", w.path.display()));
                }
            }
        }
        // The audio thread says when it has handed over all it will; if it doesn't (stopped, its
        // device gone), the files are closed a little later all the same.
        if let Some(asked) = stopping
            && (ended || asked.elapsed() > Duration::from_millis(600))
        {
            close(&mut open, &progress);
            stopping = None;
        }
    }
}

fn rate_of(progress: &Arc<Mutex<Progress>>) -> u32 {
    progress.lock().unwrap().rate
}

fn close(open: &mut Vec<Open>, progress: &Arc<Mutex<Progress>>) {
    let mut errors = Vec::new();
    for o in open.drain(..) {
        if let Some(wav) = o.wav
            && let Err(e) = wav.finish()
        {
            errors.push((o.spec.track, e.to_string()));
        }
    }
    let mut p = progress.lock().unwrap();
    for (track, e) in errors {
        if let Some(w) = p.takes.iter_mut().find(|w| w.track == track) {
            w.error = Some(e);
        }
    }
    p.done = true;
}
