use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::model::{Monitor, Project, TrackInput, Uid};

#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
use x11 as system;
#[cfg(windows)]
mod win;
#[cfg(windows)]
use win as system;

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
use mac as system;
#[cfg(target_os = "macos")]
pub use mac::plain;

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod system {
    use crate::model::TrackInput;

    const ONLY: &str = "Screens and windows are recorded on Linux, macOS and Windows only";

    pub fn sources() -> Result<super::Sources, String> {
        Err(ONLY.into())
    }

    pub struct Grabber;

    impl Grabber {
        pub fn new(_: TrackInput) -> Result<Self, String> {
            Err(ONLY.into())
        }

        pub fn grab(&mut self, _: &mut Vec<u8>) -> Result<[usize; 2], String> {
            Err(ONLY.into())
        }
    }
}

const SHOWN_WIDTH: usize = 960;

type Sources = (usize, Vec<(String, Vec<u32>)>);

#[derive(Clone)]
pub struct Shot {
    pub pixels: Arc<Vec<u8>>,
    pub size: [usize; 2],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Offered {
    pub screens: usize,
    pub windows: Vec<String>,
    pub why_not: Option<String>,
    pub errors: Vec<(TrackInput, String)>,
}

impl Offered {
    pub fn error(&self, input: TrackInput) -> Option<&str> {
        self.errors.iter().find(|(i, _)| *i == input).map(|(_, e)| e.as_str())
    }
}

#[derive(Clone, Debug, Default)]
struct Found {
    screens: usize,
    windows: Vec<(String, Vec<u32>, Vec<String>)>,
}

static FOUND: Mutex<Option<(Instant, Result<Found, String>)>> = Mutex::new(None);

fn found() -> Result<Found, String> {
    let mut cached = FOUND.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, found)) = cached.as_ref()
        && at.elapsed() < Duration::from_secs(2)
    {
        return found.clone();
    }
    let found = system::sources().map(|(screens, windows)| Found { screens, windows: windows.into_iter().map(|(class, pids)| named(class, pids)).collect() });
    *cached = Some((Instant::now(), found.clone()));
    found
}

fn named(class: String, pids: Vec<u32>) -> (String, Vec<u32>, Vec<String>) {
    let mut names = vec![class.to_lowercase()];
    for pid in &pids {
        if let Ok(comm) = std::fs::read_to_string(format!("/proc/{pid}/comm")) {
            let comm = comm.trim().to_owned();
            if !comm.is_empty() && !names.contains(&comm) {
                names.push(comm);
            }
        }
    }
    (class, pids, names)
}

pub fn family(class: &str) -> Option<(Vec<u32>, Vec<String>)> {
    let found = found().ok()?;
    found.windows.into_iter().find(|(c, ..)| c == class).map(|(_, pids, names)| (pids, names))
}

struct Shared {
    stop: AtomicBool,
    wanted: Mutex<Option<Instant>>,
    shot: Mutex<Option<Shot>>,
    size: Mutex<[usize; 2]>,
    error: Mutex<Option<String>>,
    tapes: Mutex<Vec<(u64, Tape)>>,
}

struct Open {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    fps: u32,
}

impl Open {
    fn start(input: TrackInput, fps: u32) -> Result<Self, String> {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            wanted: Mutex::new(None),
            shot: Mutex::new(None),
            size: Mutex::new([0, 0]),
            error: Mutex::new(None),
            tapes: Mutex::new(Vec::new()),
        });
        let running = shared.clone();
        let thread = std::thread::Builder::new()
            .name("mms screen".into())
            .spawn(move || match system::Grabber::new(input) {
                Ok(grabber) => run(grabber, &running, fps),
                Err(e) => *running.error.lock().unwrap() = Some(e),
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { shared, thread: Some(thread), fps })
    }

    fn ended(&self) -> bool {
        self.thread.as_ref().is_none_or(|t| t.is_finished())
    }

    fn taping(&self) -> bool {
        !self.shared.tapes.lock().unwrap().is_empty()
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub struct Captures {
    open: HashMap<TrackInput, Open>,
    failed: HashMap<TrackInput, (String, Instant)>,
    showing: HashMap<Uid, TrackInput>,
    tapes: u64,
}

impl Captures {
    pub fn sync(&mut self, project: &Project, playing: bool, recording: bool, taping: &[TrackInput]) {
        let fps = project.settings.render_fps.clamp(10, 60);
        let mut wanted: HashSet<TrackInput> = taping.iter().copied().collect();
        self.showing.clear();
        for track in project.tracks.iter().filter(|t| t.input.is_video() && t.takes_clips()) {
            if track.arm || track.monitor == Monitor::In {
                wanted.insert(track.input);
            }
            if track.monitor.hears(track.arm, playing, recording) {
                self.showing.insert(track.id, track.input);
            }
        }
        let failed = &mut self.failed;
        self.open.retain(|input, open| {
            if open.ended() {
                let e = open.shared.error.lock().unwrap().take().unwrap_or_else(|| "The recording of it ended".into());
                failed.insert(*input, (e, Instant::now()));
                return false;
            }
            wanted.contains(input) && (open.fps == fps || open.taping())
        });
        self.failed.retain(|_, (_, at)| at.elapsed() < Duration::from_secs(3));
        if wanted.is_empty() {
            return;
        }
        if let Err(e) = found() {
            for input in wanted {
                self.failed.entry(input).or_insert_with(|| (e.clone(), Instant::now()));
            }
            return;
        }
        for input in wanted {
            if self.open.contains_key(&input) || self.failed.contains_key(&input) {
                continue;
            }
            match Open::start(input, fps) {
                Ok(open) => {
                    self.open.insert(input, open);
                }
                Err(e) => {
                    self.failed.insert(input, (e, Instant::now()));
                }
            }
        }
    }

    pub fn showing(&self, track: Uid) -> Option<Shot> {
        let open = self.open.get(self.showing.get(&track)?)?;
        *open.shared.wanted.lock().unwrap() = Some(Instant::now());
        open.shared.shot.lock().unwrap().clone()
    }

    pub fn shows(&self, track: Uid) -> bool {
        self.showing.contains_key(&track)
    }

    pub fn record(&mut self, input: TrackInput, path: &Path, height: u32) -> Result<u64, String> {
        if let Some((e, _)) = self.failed.get(&input) {
            return Err(e.clone());
        }
        let open = self.open.get(&input).ok_or("It isn't being recorded from: arm the track")?;
        let asked = Instant::now();
        while *open.shared.size.lock().unwrap() == [0, 0] && open.shared.error.lock().unwrap().is_none() && !open.ended() && asked.elapsed() < Duration::from_millis(300) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let size = *open.shared.size.lock().unwrap();
        if size[0] < 2 || size[1] < 2 {
            return Err(open.shared.error.lock().unwrap().clone().unwrap_or_else(|| "Nothing has come of it yet".into()));
        }
        let tape = Tape::start(path, size, open.fps, height)?;
        self.tapes += 1;
        open.shared.tapes.lock().unwrap().push((self.tapes, tape));
        Ok(self.tapes)
    }

    pub fn stop(&mut self, input: TrackInput, tape: u64) -> Option<Tape> {
        let mut tapes = self.open.get(&input)?.shared.tapes.lock().unwrap();
        let k = tapes.iter().position(|(id, _)| *id == tape)?;
        Some(tapes.remove(k).1)
    }

    pub fn offered(&self) -> Offered {
        let (screens, windows, why_not) = match found() {
            Ok(found) => (found.screens, found.windows.into_iter().map(|(class, ..)| class).collect(), None),
            Err(e) => (0, Vec::new(), Some(e)),
        };
        let mut errors: Vec<(TrackInput, String)> = self.failed.iter().map(|(i, (e, _))| (*i, e.clone())).collect();
        for (input, open) in &self.open {
            if let Some(e) = open.shared.error.lock().unwrap().clone() {
                errors.push((*input, e));
            }
        }
        errors.sort_by_key(|(i, _)| i.key());
        Offered { screens, windows, why_not, errors }
    }
}

fn run(mut grabber: system::Grabber, shared: &Shared, fps: u32) {
    let period = 1.0 / fps as f64;
    let began = Instant::now();
    let mut slot = 0u64;
    let mut frame: Option<Arc<Vec<u8>>> = None;
    let mut spare = Vec::new();
    let mut size = [0, 0];
    while !shared.stop.load(Ordering::Relaxed) {
        let at = began + Duration::from_secs_f64(slot as f64 * period);
        let now = Instant::now();
        if at > now {
            std::thread::sleep(at - now);
        }
        let busy = shared.tapes.lock().unwrap().iter().any(|(_, t)| t.busy());
        if frame.is_none() || !busy {
            let mut buffer = std::mem::take(&mut spare);
            match grabber.grab(&mut buffer) {
                Ok(grabbed) => {
                    size = grabbed;
                    *shared.size.lock().unwrap() = size;
                    if let Some(old) = frame.replace(Arc::new(buffer)) {
                        spare = Arc::try_unwrap(old).unwrap_or_default();
                    }
                    *shared.error.lock().unwrap() = None;
                }
                Err(e) => {
                    spare = buffer;
                    *shared.error.lock().unwrap() = Some(e);
                }
            }
        }
        let late = Instant::now().saturating_duration_since(at).as_secs_f64();
        let count = 1 + (late / period).floor() as u64;
        if let Some(frame) = &frame {
            let wanted = shared.wanted.lock().unwrap().is_some_and(|w| w.elapsed() < Duration::from_secs(1));
            if wanted {
                let (pixels, shown) = shrunk(frame, size, SHOWN_WIDTH);
                *shared.shot.lock().unwrap() = Some(Shot { pixels: Arc::new(pixels), size: shown });
            }
            for (_, tape) in shared.tapes.lock().unwrap().iter_mut() {
                tape.put(at, frame, size, count);
            }
        }
        slot += count;
    }
}

fn shrunk(bgra: &[u8], [w, h]: [usize; 2], most: usize) -> (Vec<u8>, [usize; 2]) {
    let k = w.div_ceil(most.max(1)).max(1);
    let (sw, sh) = ((w / k).max(1), (h / k).max(1));
    let mut out = vec![255u8; sw * sh * 4];
    let n = (k * k) as u32;
    for y in 0..sh {
        for x in 0..sw {
            let mut sum = [0u32; 3];
            for dy in 0..k {
                let row = ((y * k + dy).min(h - 1) * w) * 4;
                for dx in 0..k {
                    let i = row + (x * k + dx).min(w - 1) * 4;
                    sum[0] += bgra[i + 2] as u32;
                    sum[1] += bgra[i + 1] as u32;
                    sum[2] += bgra[i] as u32;
                }
            }
            let o = (y * sw + x) * 4;
            for c in 0..3 {
                out[o + c] = (sum[c] / n) as u8;
            }
        }
    }
    (out, [sw, sh])
}

fn fitted(frame: &[u8], [w, h]: [usize; 2], [tw, th]: [usize; 2]) -> Vec<u8> {
    let mut out = vec![0u8; tw * th * 4];
    let (cw, ch) = (w.min(tw), h.min(th));
    for y in 0..ch {
        out[y * tw * 4..(y * tw + cw) * 4].copy_from_slice(&frame[y * w * 4..(y * w + cw) * 4]);
    }
    out
}

pub struct Tape {
    path: PathBuf,
    size: [usize; 2],
    fps: u32,
    first: Option<Instant>,
    frames: u64,
    sender: Option<mpsc::Sender<Arc<Vec<u8>>>>,
    pending: Arc<AtomicUsize>,
    writer: Option<JoinHandle<Result<(), String>>>,
}

pub struct Taped {
    pub path: PathBuf,
    pub frames: u64,
    pub first: Option<Instant>,
    pub fps: u32,
}

impl Tape {
    pub fn start(path: &Path, [w, h]: [usize; 2], fps: u32, height: u32) -> Result<Self, String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let scale = (height.max(2) as f64 / h as f64).min(1.0);
        let even = |n: f64| ((n / 2.0).round() as usize * 2).max(2);
        let (ow, oh) = if scale < 1.0 { (even(w as f64 * scale), even(h as f64 * scale)) } else { (w & !1, h & !1) };
        let mut command = crate::platform::command("ffmpeg");
        command.args(["-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "bgr0", "-s", &format!("{w}x{h}"), "-r", &fps.to_string(), "-i", "-"]);
        if scale < 1.0 {
            command.args(["-vf", &format!("scale={ow}:{oh}:flags=area")]);
        } else if (ow, oh) != (w, h) {
            command.args(["-vf", &format!("crop={ow}:{oh}:0:0")]);
        }
        command.args(crate::ffmpeg::h264(20, "veryfast", crate::ffmpeg::Picture { width: ow as u32, height: oh as u32, fps: fps as f64 }));
        command.args(["-g", &(fps * 2).to_string(), "-f", "matroska"]).arg(path);
        command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};
            command.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
        }
        #[cfg(target_os = "linux")]
        unsafe {
            use std::os::unix::process::CommandExt;
            command.pre_exec(|| {
                libc::setpriority(libc::PRIO_PROCESS, 0, 10);
                Ok(())
            });
        }
        let mut child = command.spawn().map_err(|e| format!("ffmpeg: {e}"))?;
        let stdin = child.stdin.take().ok_or("ffmpeg takes nothing in")?;
        let stderr = child.stderr.take();
        let said = std::thread::spawn(move || {
            let mut text = String::new();
            if let Some(mut stderr) = stderr {
                let _ = stderr.read_to_string(&mut text);
            }
            text
        });
        let (sender, frames) = mpsc::channel();
        let pending = Arc::new(AtomicUsize::new(0));
        let written = pending.clone();
        let writer = std::thread::Builder::new()
            .name("mms screen writer".into())
            .spawn(move || write(child, stdin, frames, &written, said))
            .map_err(|e| e.to_string())?;
        Ok(Self { path: path.to_path_buf(), size: [w, h], fps, first: None, frames: 0, sender: Some(sender), pending, writer: Some(writer) })
    }

    fn busy(&self) -> bool {
        self.pending.load(Ordering::Relaxed) >= 3
    }

    pub fn put(&mut self, at: Instant, frame: &Arc<Vec<u8>>, size: [usize; 2], count: u64) {
        let Some(sender) = &self.sender else { return };
        self.first.get_or_insert(at);
        let frame = if size == self.size { frame.clone() } else { Arc::new(fitted(frame, size, self.size)) };
        for _ in 0..count {
            self.pending.fetch_add(1, Ordering::Relaxed);
            if sender.send(frame.clone()).is_err() {
                self.sender = None;
                return;
            }
            self.frames += 1;
        }
    }

    pub fn finish(mut self) -> Result<Taped, String> {
        self.sender = None;
        if let Some(writer) = self.writer.take() {
            writer.join().unwrap_or_else(|_| Err("The recording's writer stopped".into()))?;
        }
        Ok(Taped { path: self.path.clone(), frames: self.frames, first: self.first, fps: self.fps })
    }
}

impl Drop for Tape {
    fn drop(&mut self) {
        self.sender = None;
    }
}

fn write(mut child: Child, mut stdin: ChildStdin, frames: mpsc::Receiver<Arc<Vec<u8>>>, pending: &AtomicUsize, said: JoinHandle<String>) -> Result<(), String> {
    let mut failed = None;
    for frame in frames {
        if failed.is_none()
            && let Err(e) = stdin.write_all(&frame)
        {
            failed = Some(e.to_string());
        }
        pending.fetch_sub(1, Ordering::Relaxed);
    }
    drop(stdin);
    let status = child.wait().map_err(|e| format!("ffmpeg: {e}"))?;
    let said = said.join().unwrap_or_default();
    if status.success() && failed.is_none() {
        return Ok(());
    }
    let why = said.lines().rev().find(|l| !l.trim().is_empty()).map(str::to_owned).or(failed).unwrap_or_else(|| status.to_string());
    Err(format!("ffmpeg: {why}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bgra(pixels: &[[u8; 3]]) -> Vec<u8> {
        pixels.iter().flat_map(|[r, g, b]| [*b, *g, *r, 0]).collect()
    }

    #[test]
    fn a_picture_is_made_smaller_to_be_shown_and_its_colours_put_in_order() {
        let frame = bgra(&[[200, 0, 0], [100, 0, 0], [0, 40, 0], [0, 0, 20], [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0]]);
        let (out, size) = shrunk(&frame, [4, 2], 2);
        assert_eq!(size, [2, 1]);
        assert_eq!(out, [75, 0, 0, 255, 0, 10, 5, 255]);
        let (same, size) = shrunk(&frame, [4, 2], 960);
        assert_eq!((size, &same[..4]), ([4, 2], &[200, 0, 0, 255][..]));
    }

    #[test]
    fn a_frame_of_another_size_is_cut_to_or_put_in_the_first() {
        let frame = bgra(&[[1, 1, 1], [2, 2, 2], [3, 3, 3], [4, 4, 4]]);
        assert_eq!(fitted(&frame, [2, 2], [1, 1]), bgra(&[[1, 1, 1]]));
        assert_eq!(fitted(&frame, [2, 2], [3, 1]), bgra(&[[1, 1, 1], [2, 2, 2], [0, 0, 0]]));
    }

    #[test]
    fn frames_put_on_tape_come_out_as_a_film() {
        let dir = std::env::temp_dir().join(format!("mms-screen-tape-{}", std::process::id()));
        let path = dir.join("tape.mkv");
        let mut tape = Tape::start(&path, [64, 48], 10, 1080).unwrap();
        let red = Arc::new(bgra(&[[255, 0, 0]; 64 * 48]));
        let small = Arc::new(bgra(&[[0, 255, 0]; 4]));
        let at = Instant::now();
        tape.put(at, &red, [64, 48], 1);
        tape.put(at, &small, [2, 2], 2);
        tape.put(at, &red, [64, 48], 7);
        let taped = tape.finish().unwrap();
        assert_eq!((taped.frames, taped.first, taped.fps), (10, Some(at), 10));
        let info = crate::media_cache::probe(&path).unwrap();
        assert_eq!((info.width, info.height, info.has_audio), (64, 48, false));
        assert!((info.duration - 1.0).abs() < 0.11, "{}", info.duration);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
