//! CLAP, VST3 and Audio Unit plugins in a process of their own, `mms --plugin-host`, so one that crashes or hangs
//! takes down only that process: its plugins go quiet and can be reloaded, and the rest plays on.
//!
//! A host process holds any number of instances. Everything but audio goes over its stdin and
//! stdout, one request and one reply at a time, with a timeout. Each instance has a block of shared
//! memory for the audio, notes and parameter values of one slice, and two FIFOs: mms writes a byte
//! to wake the instance's thread in the host, which processes the slice and writes a byte back. mms
//! waits for that until the slice's deadline, then goes on without it.

use std::collections::HashMap;
use std::ffi::CString;
use std::io::{BufReader, BufWriter, Read, Write};
use std::os::fd::RawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::window::{Desktop, WindowEvent};
use super::offered::{Offered, Origin};
use super::{Editor, Instance, ParamInfo, PluginEvent, PluginProcessor};
use crate::audio::dsp::{Block, Context, Expression, NoteOn, SLICE};
use crate::model::PluginFormat;
use crate::ofx::shm::Segment;

pub const SUBCOMMAND: &str = "--plugin-host";

const MAX_NOTES: usize = 128;
const MAX_MIDI: usize = 64;
const MAX_EXPRESSIONS: usize = 64;
const MAX_PARAMS: usize = 8192;

/// How long a request may take before the host is taken for hung.
const LOAD_TIMEOUT: Duration = Duration::from_secs(30);
const CALL_TIMEOUT: Duration = Duration::from_secs(5);

/// One slice's worth of what a plugin processes, shared between mms and the host. mms writes the
/// inputs and bumps `seq`; the host processes, writes `buf` back and sets `done` to `seq`. Both
/// processes run the same executable, so the layout matches.
#[repr(C)]
struct Exchange {
    seq: AtomicU64,
    done: AtomicU64,
    quit: AtomicBool,
    sample_rate: f32,
    len: u32,
    beat: f64,
    position: f64,
    beats_per_sample: f64,
    tempo: f64,
    swing: f64,
    frame: u64,
    scale: u16,
    playing: bool,
    keyed: bool,
    release_all: bool,
    release_timed: bool,
    stop: bool,
    /// The plugin said that it needn't be run until something comes.
    sleeps: bool,
    notes_len: u32,
    midi_len: u32,
    expressions_len: u32,
    params_len: u32,
    notes: [NoteOn; MAX_NOTES],
    midi: [[u8; 3]; MAX_MIDI],
    expressions: [Expression; MAX_EXPRESSIONS],
    buf: Block,
    key: Block,
    params: [f32; MAX_PARAMS],
}

#[derive(Serialize, Deserialize)]
enum Request {
    /// Loads a plugin into slot `slot`, with the shared memory and FIFOs its slices come through.
    Load { slot: u64, format: PluginFormat, path: PathBuf, id: String, segment: String, wake: PathBuf, done: PathBuf },
    Params(u64),
    SaveState(u64),
    LoadState(u64, Vec<u8>),
    SetParam(u64, u32, f64),
    Offers(u64),
    LoadOffered(u64, Origin),
    Activate { slot: u64, sample_rate: f32, params: Vec<u32>, send_initial: bool },
    Idle(u64),
    Latency(u64),
    HasEditor(u64),
    /// Opens the editor in a window of the host process, with this title.
    OpenEditor(u64, String),
    CloseEditor(u64),
    /// Shows or hides every editor window, as mms comes to the front or goes behind another app.
    ShowEditors(bool),
    Destroy(u64),
}

#[derive(Serialize, Deserialize, Clone)]
struct WireParam {
    id: u32,
    name: String,
    min: f64,
    max: f64,
    default: f64,
    value: f64,
}

#[derive(Serialize, Deserialize)]
enum Reply {
    Loaded(Result<(), String>),
    Params(Vec<WireParam>),
    State(Option<Vec<u8>>),
    Done(bool),
    Offers(Vec<Offered>),
    Took(Result<(), String>),
    /// How late it is, and its tail.
    Activated(Result<(u32, f64), String>),
    Latency(u32),
    /// Parameter changes; whether it asked for its parameters to be read again, and to be
    /// restarted; whether the user closed its editor window; and its tail.
    Events { values: Vec<(u32, f64)>, rescan: bool, restart: bool, preset: Option<Origin>, closed: bool, tail: f64 },
    /// The editor opened, and whether it can be resized.
    Editor(Result<bool, String>),
}

fn write_frame<T: Serialize>(out: &mut impl Write, value: &T) -> std::io::Result<()> {
    let bytes = bincode::serialize(value).map_err(std::io::Error::other)?;
    out.write_all(&(bytes.len() as u32).to_le_bytes())?;
    out.write_all(&bytes)?;
    out.flush()
}

fn read_frame<T: DeserializeOwned>(input: &mut impl Read) -> std::io::Result<T> {
    let mut len = [0u8; 4];
    input.read_exact(&mut len)?;
    let mut bytes = vec![0u8; u32::from_le_bytes(len) as usize];
    input.read_exact(&mut bytes)?;
    bincode::deserialize(&bytes).map_err(std::io::Error::other)
}

fn exchange(segment: &Segment) -> *mut Exchange {
    assert!(segment.len() >= std::mem::size_of::<Exchange>());
    segment.bytes().as_ptr() as *mut Exchange
}

fn open_fifo(path: &Path) -> std::io::Result<RawFd> {
    let c = CString::new(path.as_os_str().as_encoded_bytes()).map_err(std::io::Error::other)?;
    // Read-write, so opening never waits for the other end.
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDWR) };
    if fd < 0 { Err(std::io::Error::last_os_error()) } else { Ok(fd) }
}

fn make_fifo(path: &Path) -> std::io::Result<()> {
    let c = CString::new(path.as_os_str().as_encoded_bytes()).map_err(std::io::Error::other)?;
    if unsafe { libc::mkfifo(c.as_ptr(), 0o600) } != 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}

fn set_nonblocking(fd: RawFd) {
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
    }
}

fn poke(fd: RawFd) {
    unsafe {
        libc::write(fd, [1u8].as_ptr() as *const libc::c_void, 1);
    }
}

/// Reads whatever bytes are waiting on a non-blocking FIFO.
fn drain(fd: RawFd) {
    let mut sink = [0u8; 64];
    while unsafe { libc::read(fd, sink.as_mut_ptr() as *mut libc::c_void, sink.len()) } > 0 {}
}

// The host process.

/// The plugins of a host process, its loaders, and the windows of their editors.
struct Hosting {
    slots: HashMap<u64, Hosted>,
    loaders: super::Loaders,
    waker: super::Waker,
    desktop: Option<Desktop>,
    /// Whether to give the main thread's run loop its turns with no editor open too: Audio Units
    /// may count on it.
    run_loop: bool,
}

pub fn run_host() -> i32 {
    // Requests come in on a thread of their own, so the main thread can keep editor windows going
    // while it waits for them.
    let (tx, rx) = channel::<Request>();
    std::thread::spawn(move || {
        let mut input = BufReader::new(std::io::stdin());
        while let Ok(request) = read_frame::<Request>(&mut input) {
            if tx.send(request).is_err() {
                break;
            }
        }
        // mms is gone. The main thread winds down on its next turn, unless a plugin holds it (an
        // editor that never stops redrawing has kept a host alive for days), so it gets a moment,
        // then the process ends without running anything else of the plugin's.
        drop(tx);
        std::thread::sleep(Duration::from_secs(2));
        unsafe { libc::_exit(0) }
    });
    let mut hosting = Hosting { slots: HashMap::new(), loaders: Default::default(), waker: Arc::new(|| {}), desktop: None, run_loop: false };
    let mut out = BufWriter::new(std::io::stdout());
    while super::window::with_pool(|| hosting.turn(&rx, &mut out)) {}
    0
}

impl Hosting {
    /// One turn of the host process's loop: the requests waiting (or the next within a moment),
    /// then the editor windows' events. Says whether to go on.
    fn turn(&mut self, rx: &Receiver<Request>, out: &mut impl Write) -> bool {
        let hosting = self;
        let editing = hosting.slots.values().any(|h| h.editor.is_some());
        let first = if editing {
            match rx.try_recv() {
                Ok(request) => Some(request),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => return false,
            }
        } else {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(request) => Some(request),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return false,
            }
        };
        let mut next = first;
        while let Some(request) = next {
            let reply = hosting.handle(request);
            if write_frame(out, &reply).is_err() {
                return false;
            }
            next = rx.try_recv().ok();
        }
        if hosting.run_loop {
            super::window::run_loop(0.0);
        }
        // Without an editor open there is nothing to wait for, but a window just closed is only let go
        // of on the next turn of the event loop.
        if let Some(desktop) = &hosting.desktop {
            desktop.pump(if editing { 0.005 } else { 0.0 });
        }
        hosting.windows();
        true
    }
}

impl Hosting {
    fn handle(&mut self, request: Request) -> Reply {
        let slots = &mut self.slots;
        match request {
            Request::Load { slot, format, path, id, segment, wake, done } => {
                self.run_loop |= format == PluginFormat::Au;
                let instance = self.loaders.instantiate(format, &path, &id, self.waker.clone());
                Reply::Loaded(instance.and_then(|instance| {
                    let hosted = Hosted::start(instance, &segment, &wake, &done)?;
                    slots.insert(slot, hosted);
                    Ok(())
                }))
            }
            Request::Params(slot) => Reply::Params(slots.get_mut(&slot).map(|h| h.instance.params().into_iter().map(wire_param).collect()).unwrap_or_default()),
            Request::SaveState(slot) => Reply::State(slots.get_mut(&slot).and_then(|h| h.instance.save_state())),
            Request::LoadState(slot, data) => Reply::Done(slots.get_mut(&slot).is_some_and(|h| h.instance.load_state(&data))),
            Request::SetParam(slot, id, plain) => {
                if let Some(h) = slots.get_mut(&slot) {
                    h.instance.set_param(id, plain);
                }
                Reply::Done(true)
            }
            Request::Offers(slot) => Reply::Offers(slots.get_mut(&slot).map(|h| h.instance.offers()).unwrap_or_default()),
            Request::LoadOffered(slot, preset) => Reply::Took(slots.get_mut(&slot).ok_or("No such plugin".to_string()).and_then(|h| h.instance.load_offered(&preset))),
            Request::Activate { slot, sample_rate, params, send_initial } => Reply::Activated(match slots.get_mut(&slot) {
                Some(h) => match h.instance.processor(sample_rate, params, send_initial) {
                    Some(p) => {
                        *h.processor.lock().unwrap() = Some(p);
                        Ok((h.instance.latency(), h.instance.tail()))
                    }
                    None => Err("Plugin failed to activate".into()),
                },
                None => Err("No such plugin".into()),
            }),
            Request::Idle(slot) => {
                let mut events = Vec::new();
                let (mut closed, mut tail) = (false, 0.0);
                if let Some(h) = slots.get_mut(&slot) {
                    h.instance.idle(&mut events);
                    tail = h.instance.tail();
                    closed = std::mem::take(&mut h.editor_closed);
                }
                let values = events.iter().filter_map(|e| if let PluginEvent::Value { id, plain } = e { Some((*id, *plain)) } else { None }).collect();
                Reply::Events {
                    values,
                    rescan: events.iter().any(|e| matches!(e, PluginEvent::Rescan)),
                    restart: events.iter().any(|e| matches!(e, PluginEvent::Restart)),
                    preset: events.into_iter().rev().find_map(|e| if let PluginEvent::Preset(preset) = e { preset } else { None }),
                    closed,
                    tail,
                }
            }
            Request::Latency(slot) => Reply::Latency(slots.get_mut(&slot).map_or(0, |h| h.instance.latency())),
            Request::HasEditor(slot) => Reply::Done(slots.get_mut(&slot).is_some_and(|h| h.instance.has_editor())),
            Request::OpenEditor(slot, title) => Reply::Editor(self.open_editor(slot, &title)),
            Request::CloseEditor(slot) => {
                self.close_editor(slot);
                Reply::Done(true)
            }
            Request::ShowEditors(show) => {
                if let Some(desktop) = &self.desktop {
                    desktop.show_all(show);
                }
                Reply::Done(true)
            }
            Request::Destroy(slot) => {
                self.close_editor(slot);
                self.slots.remove(&slot);
                self.loaders.release_unused();
                Reply::Done(true)
            }
        }
    }

    /// Opens a plugin's editor in a window of this process; says whether it can be resized.
    fn open_editor(&mut self, slot: u64, title: &str) -> Result<bool, String> {
        if self.desktop.is_none() {
            self.desktop = Some(Desktop::connect_for_host()?);
        }
        let desktop = self.desktop.as_ref().unwrap();
        let hosted = self.slots.get_mut(&slot).ok_or("No such plugin")?;
        if hosted.editor.is_none() {
            hosted.editor = Some(hosted.instance.open_editor(desktop, title)?);
        }
        Ok(hosted.editor.as_ref().is_some_and(|e| e.resizable))
    }

    fn close_editor(&mut self, slot: u64) {
        let Some(hosted) = self.slots.get_mut(&slot) else { return };
        if let Some(editor) = hosted.editor.take() {
            hosted.instance.close_editor();
            if let Some(desktop) = &self.desktop {
                desktop.destroy(editor.window);
            }
        }
    }

    /// Follows what happened to the editor windows: closed by the user, resized either way.
    fn windows(&mut self) {
        let Some(desktop) = &self.desktop else { return };
        for event in desktop.poll() {
            let (window, size) = match event {
                WindowEvent::Close(w) => (w, None),
                WindowEvent::Resized(w, width, height) => (w, Some((width, height))),
                // Only of those in mms's window.
                #[cfg(editors_inside)]
                WindowEvent::Clicked(_) => continue,
            };
            let Some(hosted) = self.slots.values_mut().find(|h| h.editor.as_ref().is_some_and(|e| e.window == window)) else { continue };
            match size {
                None => {
                    hosted.instance.close_editor();
                    hosted.editor = None;
                    hosted.editor_closed = true;
                    desktop.destroy(window);
                }
                Some((w, h)) => {
                    if let Some((aw, ah)) = hosted.instance.editor_resized(w, h)
                        && (aw, ah) != (w, h)
                    {
                        desktop.resize(window, aw, ah, true);
                    }
                }
            }
        }
        for hosted in self.slots.values_mut() {
            if let Some(editor) = &hosted.editor
                && let Some((w, h)) = hosted.instance.take_resize()
            {
                desktop.resize(editor.window, w, h, editor.resizable);
            }
        }
    }
}

fn wire_param(p: ParamInfo) -> WireParam {
    WireParam { id: p.id, name: p.name, min: p.min, max: p.max, default: p.default, value: p.value }
}

/// An instance in the host, with the thread that processes its slices.
struct Hosted {
    instance: Box<dyn Instance>,
    editor: Option<Editor>,
    /// The user closed the editor's window, which mms hasn't heard yet.
    editor_closed: bool,
    processor: Arc<Mutex<Option<Box<dyn PluginProcessor>>>>,
    exchange: Arc<SharedSegment>,
    wake: RawFd,
    thread: Option<std::thread::JoinHandle<()>>,
}

struct SharedSegment(Segment);
unsafe impl Sync for SharedSegment {}

impl Hosted {
    fn start(instance: Box<dyn Instance>, segment: &str, wake: &Path, done: &Path) -> Result<Self, String> {
        let segment = Segment::open(segment, std::mem::size_of::<Exchange>()).map_err(|e| format!("could not map the audio exchange: {e}"))?;
        let exchange = Arc::new(SharedSegment(segment));
        let wake = open_fifo(wake).map_err(|e| e.to_string())?;
        let done = open_fifo(done).map_err(|e| e.to_string())?;
        let processor: Arc<Mutex<Option<Box<dyn PluginProcessor>>>> = Arc::new(Mutex::new(None));
        let thread = {
            let (exchange, processor) = (exchange.clone(), processor.clone());
            std::thread::Builder::new().name("plugin".into()).spawn(move || serve_slices(&exchange.0, &processor, wake, done)).map_err(|e| e.to_string())?
        };
        Ok(Self { instance, editor: None, editor_closed: false, processor, exchange, wake, thread: Some(thread) })
    }
}

impl Drop for Hosted {
    fn drop(&mut self) {
        unsafe { (*exchange(&self.exchange.0)).quit.store(true, Ordering::Release) };
        poke(self.wake);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        *self.processor.lock().unwrap() = None;
    }
}

fn serve_slices(segment: &Segment, processor: &Mutex<Option<Box<dyn PluginProcessor>>>, wake: RawFd, done: RawFd) {
    #[cfg(target_os = "macos")]
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0);
    }
    let ex = exchange(segment);
    let mut byte = [0u8; 1];
    loop {
        if unsafe { libc::read(wake, byte.as_mut_ptr() as *mut libc::c_void, 1) } <= 0 {
            break;
        }
        let x = unsafe { &mut *ex };
        if x.quit.load(Ordering::Acquire) {
            break;
        }
        let seq = x.seq.load(Ordering::Acquire);
        if seq == x.done.load(Ordering::Acquire) {
            continue;
        }
        if let Some(p) = processor.lock().unwrap().as_mut() {
            if std::mem::take(&mut x.stop) {
                p.stop();
            }
            if std::mem::take(&mut x.release_all) {
                p.release_all();
            }
            if std::mem::take(&mut x.release_timed) {
                p.release_timed();
            }
            for m in &x.midi[..(x.midi_len as usize).min(MAX_MIDI)] {
                p.midi(*m);
            }
            for e in &x.expressions[..(x.expressions_len as usize).min(MAX_EXPRESSIONS)] {
                p.expression(*e);
            }
            let ctx = Context {
                sample_rate: x.sample_rate,
                beat: x.beat,
                position: x.position,
                beats_per_sample: x.beats_per_sample,
                len: (x.len as usize).min(SLICE),
                tempo: x.tempo,
                playing: x.playing,
                frame: x.frame,
                scale: x.scale,
                swing: crate::model::Groove { amount: x.swing, ..Default::default() },
                // Plugins oversample as they see fit.
                oversample: 1,
                behind: 0.0,
            };
            let notes = &x.notes[..(x.notes_len as usize).min(MAX_NOTES)];
            let params = &x.params[..(x.params_len as usize).min(MAX_PARAMS)];
            let key = x.keyed.then(|| x.key.clone());
            p.process(&ctx, notes, params, &mut x.buf, key.as_ref());
            x.sleeps = p.sleeps();
        }
        x.done.store(seq, Ordering::Release);
        poke(done);
    }
}

// mms's side.

/// A host process, shared by the instances placed in it, and stopped when the last one goes.
pub struct Host {
    child: Mutex<Child>,
    calls: Mutex<(BufWriter<ChildStdin>, Receiver<Reply>)>,
    dead: AtomicBool,
    next_slot: AtomicU64,
    /// Whether its editor windows are showing, as last told.
    shown: AtomicBool,
}

impl Host {
    pub fn pid(&self) -> u32 {
        self.child.lock().unwrap().id()
    }

    /// Shows or hides its plugins' editor windows, telling the process only when that changes.
    pub fn show_editors(&self, show: bool) {
        if self.shown.swap(show, Ordering::Relaxed) != show {
            let _ = self.call(&Request::ShowEditors(show), CALL_TIMEOUT);
        }
    }

    pub fn spawn() -> Result<Arc<Self>, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut child = std::process::Command::new(exe)
            .arg(SUBCOMMAND)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("Could not start a plugin process: {e}"))?;
        let stdin = child.stdin.take().ok_or("no stdin")?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("plugin host replies".into())
            .spawn(move || {
                let mut input = BufReader::new(stdout);
                while let Ok(reply) = read_frame::<Reply>(&mut input) {
                    if tx.send(reply).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Arc::new(Self { child: Mutex::new(child), calls: Mutex::new((BufWriter::new(stdin), rx)), dead: AtomicBool::new(false), next_slot: AtomicU64::new(1), shown: AtomicBool::new(true) }))
    }

    /// Whether the process has ended or stopped answering.
    pub fn dead(&self) -> bool {
        if !self.dead.load(Ordering::Relaxed) && self.child.lock().unwrap().try_wait().ok().flatten().is_some() {
            self.dead.store(true, Ordering::Relaxed);
        }
        self.dead.load(Ordering::Relaxed)
    }

    fn call(&self, request: &Request, timeout: Duration) -> Result<Reply, String> {
        if self.dead.load(Ordering::Relaxed) {
            return Err("The plugin's process has crashed".into());
        }
        let mut calls = self.calls.lock().unwrap();
        if write_frame(&mut calls.0, request).is_err() {
            self.dead.store(true, Ordering::Relaxed);
            return Err("The plugin's process has crashed".into());
        }
        match calls.1.recv_timeout(timeout) {
            Ok(reply) => Ok(reply),
            Err(RecvTimeoutError::Timeout) => {
                // A hung plugin: the process goes, as if it had crashed.
                self.dead.store(true, Ordering::Relaxed);
                let _ = self.child.lock().unwrap().kill();
                Err("The plugin stopped responding".into())
            }
            Err(RecvTimeoutError::Disconnected) => {
                self.dead.store(true, Ordering::Relaxed);
                Err("The plugin's process has crashed".into())
            }
        }
    }

    pub fn instantiate(self: &Arc<Self>, format: PluginFormat, path: &Path, id: &str) -> Result<Box<dyn Instance>, String> {
        let slot = self.next_slot.fetch_add(1, Ordering::Relaxed);
        let channel = Channel::new()?;
        let request = Request::Load {
            slot,
            format,
            path: path.to_path_buf(),
            id: id.to_string(),
            segment: channel.segment.name().to_string(),
            wake: channel.wake_path.clone(),
            done: channel.done_path.clone(),
        };
        let loaded = self.call(&request, LOAD_TIMEOUT);
        channel.unlink();
        match loaded? {
            Reply::Loaded(Ok(())) => Ok(Box::new(RemoteInstance { host: self.clone(), slot, channel: Arc::new(channel), state: None, latency: 0, tail: 0.0, has_editor: None, editor_closed: false })),
            Reply::Loaded(Err(e)) => Err(e),
            _ => Err("Unexpected reply from the plugin process".into()),
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let mut child = self.child.lock().unwrap();
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// The shared memory and FIFOs of one instance, on mms's side.
struct Channel {
    segment: Segment,
    wake_path: PathBuf,
    done_path: PathBuf,
    wake: RawFd,
    done: RawFd,
    /// The last slice sent.
    sent: AtomicU64,
}

unsafe impl Sync for Channel {}

impl Channel {
    fn new() -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!("mms-{}-{n}", std::process::id()));
        let (wake_path, done_path) = (base.with_extension("wake"), base.with_extension("done"));
        let segment = Segment::create(std::mem::size_of::<Exchange>()).map_err(|e| format!("could not share memory with the plugin process: {e}"))?;
        for path in [&wake_path, &done_path] {
            let _ = std::fs::remove_file(path);
            make_fifo(path).map_err(|e| format!("could not make a pipe to the plugin process: {e}"))?;
        }
        let wake = open_fifo(&wake_path).map_err(|e| e.to_string())?;
        let done = open_fifo(&done_path).map_err(|e| e.to_string())?;
        set_nonblocking(wake);
        set_nonblocking(done);
        Ok(Self { segment, wake_path, done_path, wake, done, sent: AtomicU64::new(0) })
    }

    /// Removes the FIFOs' names once both ends have them open.
    fn unlink(&self) {
        let _ = std::fs::remove_file(&self.wake_path);
        let _ = std::fs::remove_file(&self.done_path);
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        self.unlink();
        unsafe {
            libc::close(self.wake);
            libc::close(self.done);
        }
    }
}

struct RemoteInstance {
    host: Arc<Host>,
    slot: u64,
    channel: Arc<Channel>,
    /// The state it was last saved in, which is all there is to reload it from if it crashes.
    state: Option<Vec<u8>>,
    latency: u32,
    tail: f64,
    has_editor: Option<bool>,
    /// The user closed its editor window, in the host process.
    editor_closed: bool,
}

impl Instance for RemoteInstance {
    fn params(&mut self) -> Vec<ParamInfo> {
        match self.host.call(&Request::Params(self.slot), CALL_TIMEOUT) {
            Ok(Reply::Params(params)) => params.into_iter().map(|p| ParamInfo { id: p.id, name: p.name, min: p.min, max: p.max, default: p.default, value: p.value }).collect(),
            _ => Vec::new(),
        }
    }

    fn processor(&mut self, sample_rate: f32, param_ids: Vec<u32>, send_initial: bool) -> Option<Box<dyn PluginProcessor>> {
        let request = Request::Activate { slot: self.slot, sample_rate, params: param_ids, send_initial };
        match self.host.call(&request, LOAD_TIMEOUT) {
            Ok(Reply::Activated(Ok((latency, tail)))) => {
                (self.latency, self.tail) = (latency, tail);
                Some(Box::new(RemoteProcessor::new(self.channel.clone())))
            }
            _ => None,
        }
    }

    fn save_state(&mut self) -> Option<Vec<u8>> {
        if let Ok(Reply::State(Some(state))) = self.host.call(&Request::SaveState(self.slot), CALL_TIMEOUT) {
            self.state = Some(state);
        }
        self.state.clone()
    }

    fn load_state(&mut self, data: &[u8]) -> bool {
        self.state = Some(data.to_vec());
        matches!(self.host.call(&Request::LoadState(self.slot, data.to_vec()), LOAD_TIMEOUT), Ok(Reply::Done(true)))
    }

    fn has_editor(&mut self) -> bool {
        if self.has_editor.is_none() {
            self.has_editor = Some(matches!(self.host.call(&Request::HasEditor(self.slot), CALL_TIMEOUT), Ok(Reply::Done(true))));
        }
        self.has_editor == Some(true)
    }

    /// The editor opens in a window of the plugin's own process, which mms doesn't hold: its
    /// handle here is 0, which mms's windows ignore.
    fn open_editor(&mut self, _desktop: &Desktop, title: &str) -> Result<Editor, String> {
        match self.host.call(&Request::OpenEditor(self.slot, title.to_string()), LOAD_TIMEOUT)? {
            Reply::Editor(Ok(resizable)) => Ok(Editor { window: 0, resizable }),
            Reply::Editor(Err(e)) => Err(e),
            _ => Err("Unexpected reply from the plugin process".into()),
        }
    }

    fn close_editor(&mut self) {
        let _ = self.host.call(&Request::CloseEditor(self.slot), CALL_TIMEOUT);
    }

    fn editor_closed(&mut self) -> bool {
        std::mem::take(&mut self.editor_closed)
    }

    fn editor_resized(&mut self, _width: u32, _height: u32) -> Option<(u32, u32)> {
        None
    }

    fn take_resize(&mut self) -> Option<(u32, u32)> {
        None
    }

    fn idle(&mut self, events: &mut Vec<PluginEvent>) -> Option<Duration> {
        if let Ok(Reply::Events { values, rescan, restart, preset, closed, tail }) = self.host.call(&Request::Idle(self.slot), CALL_TIMEOUT) {
            self.editor_closed |= closed;
            self.tail = tail;
            events.extend(values.into_iter().map(|(id, plain)| PluginEvent::Value { id, plain }));
            if rescan {
                events.push(PluginEvent::Rescan);
            }
            if restart {
                events.push(PluginEvent::Restart);
            }
            events.extend(preset.map(|preset| PluginEvent::Preset(Some(preset))));
        }
        Some(Duration::from_millis(100))
    }

    fn set_param(&mut self, id: u32, plain: f64) {
        let _ = self.host.call(&Request::SetParam(self.slot, id, plain), CALL_TIMEOUT);
    }

    fn offers(&mut self) -> Vec<Offered> {
        match self.host.call(&Request::Offers(self.slot), CALL_TIMEOUT) {
            Ok(Reply::Offers(presets)) => presets,
            _ => Vec::new(),
        }
    }

    fn load_offered(&mut self, preset: &Origin) -> Result<(), String> {
        match self.host.call(&Request::LoadOffered(self.slot, preset.clone()), LOAD_TIMEOUT)? {
            Reply::Took(took) => took,
            _ => Err("Unexpected reply from the plugin process".into()),
        }
    }

    fn latency(&mut self) -> u32 {
        if let Ok(Reply::Latency(latency)) = self.host.call(&Request::Latency(self.slot), CALL_TIMEOUT) {
            self.latency = latency;
        }
        self.latency
    }

    fn tail(&mut self) -> f64 {
        self.tail
    }

    fn crashed(&mut self) -> bool {
        self.host.dead()
    }
}

impl Drop for RemoteInstance {
    fn drop(&mut self) {
        let _ = self.host.call(&Request::Destroy(self.slot), CALL_TIMEOUT);
    }
}

/// Stands in for the plugin's processor on the audio thread: hands each slice to the host and
/// waits for it until the slice's time is up.
struct RemoteProcessor {
    channel: Arc<Channel>,
    midi: Vec<[u8; 3]>,
    expressions: Vec<Expression>,
    release_all: bool,
    release_timed: bool,
    stop: bool,
    sleeps: bool,
}

impl RemoteProcessor {
    fn new(channel: Arc<Channel>) -> Self {
        Self { channel, midi: Vec::with_capacity(MAX_MIDI), expressions: Vec::with_capacity(MAX_EXPRESSIONS), release_all: false, release_timed: false, stop: false, sleeps: false }
    }
}

impl PluginProcessor for RemoteProcessor {
    fn process(&mut self, ctx: &Context, notes: &[NoteOn], params: &[f32], buf: &mut Block, key: Option<&Block>) {
        let x = unsafe { &mut *exchange(&self.channel.segment) };
        let sent = self.channel.sent.load(Ordering::Relaxed);
        // Still busy with an earlier slice that ran late, or gone: this one goes by untouched.
        if x.done.load(Ordering::Acquire) != sent {
            return;
        }
        x.sample_rate = ctx.sample_rate;
        x.len = ctx.len as u32;
        x.beat = ctx.beat;
        x.position = ctx.position;
        x.beats_per_sample = ctx.beats_per_sample;
        x.tempo = ctx.tempo;
        x.swing = ctx.swing.amount;
        x.frame = ctx.frame;
        x.scale = ctx.scale;
        x.playing = ctx.playing;
        x.release_all = std::mem::take(&mut self.release_all);
        x.release_timed = std::mem::take(&mut self.release_timed);
        x.stop = std::mem::take(&mut self.stop);
        let n = notes.len().min(MAX_NOTES);
        x.notes[..n].copy_from_slice(&notes[..n]);
        x.notes_len = n as u32;
        let n = self.midi.len().min(MAX_MIDI);
        x.midi[..n].copy_from_slice(&self.midi[..n]);
        x.midi_len = n as u32;
        self.midi.clear();
        let n = self.expressions.len().min(MAX_EXPRESSIONS);
        x.expressions[..n].copy_from_slice(&self.expressions[..n]);
        x.expressions_len = n as u32;
        self.expressions.clear();
        let n = params.len().min(MAX_PARAMS);
        x.params[..n].copy_from_slice(&params[..n]);
        x.params_len = n as u32;
        x.buf.l[..ctx.len].copy_from_slice(&buf.l[..ctx.len]);
        x.buf.r[..ctx.len].copy_from_slice(&buf.r[..ctx.len]);
        x.keyed = key.is_some();
        if let Some(key) = key {
            x.key.l[..ctx.len].copy_from_slice(&key.l[..ctx.len]);
            x.key.r[..ctx.len].copy_from_slice(&key.r[..ctx.len]);
        }
        let seq = sent + 1;
        self.channel.sent.store(seq, Ordering::Relaxed);
        x.seq.store(seq, Ordering::Release);
        poke(self.channel.wake);

        let deadline = Instant::now() + Duration::from_secs_f32(ctx.len.max(1) as f32 / ctx.sample_rate.max(1.0));
        let spin_until = Instant::now() + Duration::from_micros(30);
        while x.done.load(Ordering::Acquire) != seq {
            let now = Instant::now();
            if now >= deadline {
                return;
            }
            if now < spin_until {
                std::hint::spin_loop();
                continue;
            }
            let mut fd = libc::pollfd { fd: self.channel.done, events: libc::POLLIN, revents: 0 };
            unsafe { libc::poll(&mut fd, 1, 1) };
            drain(self.channel.done);
        }
        drain(self.channel.done);
        buf.l[..ctx.len].copy_from_slice(&x.buf.l[..ctx.len]);
        buf.r[..ctx.len].copy_from_slice(&x.buf.r[..ctx.len]);
        self.sleeps = x.sleeps;
    }

    fn sleeps(&self) -> bool {
        self.sleeps
    }

    fn release_all(&mut self) {
        self.release_all = true;
    }

    fn release_timed(&mut self) {
        self.release_timed = true;
    }

    fn stop(&mut self) {
        self.stop = true;
    }

    fn midi(&mut self, message: [u8; 3]) {
        if self.midi.len() < MAX_MIDI {
            self.midi.push(message);
        }
    }

    fn expression(&mut self, e: Expression) {
        if self.expressions.len() < MAX_EXPRESSIONS {
            self.expressions.push(e);
        }
    }
}
