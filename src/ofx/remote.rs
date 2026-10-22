//! Every OFX device instance runs in its own `mms --ofx-host` process. A crash or hang takes down only that
//! device: it is bypassed until a setting changes or it is restarted. Disabled devices have no process, and
//! ones the preview will not need soon are unloaded after a while and loaded again ahead of the playhead.

use std::collections::{HashMap, HashSet};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::shm::Segment;
use super::{Description, Done, EXPORT, Feedback, Image, Inputs, RenderJob, Stage};
use crate::model::Uid;

pub const SUBCOMMAND: &str = "--ofx-host";

static IN_PROCESS: AtomicBool = AtomicBool::new(false);

pub fn set_in_process() {
    IN_PROCESS.store(true, Ordering::Relaxed);
}

pub fn in_process() -> bool {
    cfg!(test) || IN_PROCESS.load(Ordering::Relaxed)
}

/// One stage of a chain. The input and output frames sit at the start of the shared segment as RGBA floats,
/// followed by the 8-bit images of other tracks the stage reads.
#[derive(Serialize, Deserialize)]
struct WireStage {
    stage: Stage,
    width: u32,
    height: u32,
    time: f64,
    fps: f64,
    premult: String,
    segment: String,
    capacity: usize,
    images: Vec<(Uid, usize, usize, [usize; 2])>,
    source: Option<PathBuf>,
}

#[derive(Serialize, Deserialize)]
enum Request {
    Describe(PathBuf, String),
    List(PathBuf),
    Load(PathBuf, String),
    Render(Box<WireStage>),
    Destroy(Uid),
}

#[derive(Serialize, Deserialize)]
enum Reply {
    Description(Result<Description, String>),
    List(Result<Vec<String>, String>),
    Loaded(Result<(), String>),
    Rendered(Result<String, String>, Option<Feedback>),
    Destroyed,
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

fn floats(bytes: &[u8]) -> &[f32] {
    assert!(bytes.as_ptr().align_offset(4) == 0 && bytes.len().is_multiple_of(4));
    unsafe { std::slice::from_raw_parts(bytes.as_ptr() as *const f32, bytes.len() / 4) }
}

fn floats_mut(bytes: &mut [u8]) -> &mut [f32] {
    assert!(bytes.as_ptr().align_offset(4) == 0 && bytes.len().is_multiple_of(4));
    unsafe { std::slice::from_raw_parts_mut(bytes.as_mut_ptr() as *mut f32, bytes.len() / 4) }
}

fn as_bytes(data: &[f32]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(data.as_ptr() as *const u8, std::mem::size_of_val(data)) }
}

pub fn run_host() -> i32 {
    set_in_process();
    let server = std::thread::Builder::new().name("ofx".into()).stack_size(super::host::STACK).spawn(serve);
    match server.map(|t| t.join()) {
        Ok(Ok(())) => 0,
        _ => 1,
    }
}

fn serve() {
    super::host::background();
    let _ = super::host::FETCH.set(super::fetch);
    let mut worker = super::Worker::default();
    let mut mapping: Option<Segment> = None;
    let mut input = BufReader::new(std::io::stdin());
    let mut out = BufWriter::new(std::io::stdout());
    while let Ok(request) = read_frame::<Request>(&mut input) {
        let reply = match request {
            Request::Describe(path, id) => Reply::Description(worker.describe(&path, &id)),
            Request::List(path) => Reply::List(worker.identifiers(&path)),
            Request::Load(path, id) => Reply::Loaded(worker.plugin(&path, &id).map(|_| ())),
            Request::Destroy(device) => {
                worker.destroy(device);
                Reply::Destroyed
            }
            Request::Render(wire) => {
                let result = render_here(&mut worker, &mut mapping, &wire);
                Reply::Rendered(result, worker.feedback.pop().map(|f| f.1))
            }
        };
        if write_frame(&mut out, &reply).is_err() {
            break;
        }
    }
}

fn render_here(worker: &mut super::Worker, mapping: &mut Option<Segment>, wire: &WireStage) -> Result<String, String> {
    if mapping.as_ref().is_none_or(|m| m.name() != wire.segment) {
        *mapping = None;
        *mapping = Some(Segment::open(&wire.segment, wire.capacity).map_err(|e| format!("could not map the frame: {e}"))?);
    }
    let bytes = mapping.as_mut().unwrap().bytes_mut();
    let (w, h) = (wire.width as usize, wire.height as usize);
    let len = w * h * 4 * 4;
    let images: Vec<Image> = wire.images.iter().filter_map(|(track, offset, n, size)| Some((*track, Arc::new(bytes.get(*offset..offset + n)?.to_vec()), *size))).collect();
    let (input, rest) = bytes.split_at_mut(len);
    let output = floats_mut(&mut rest[..len]);
    output.fill(0.0);
    let frame = Inputs { time: wire.time, fps: wire.fps, images: &images, source: wire.source.as_deref() };
    worker.run_stage(&wire.stage, &frame, floats_mut(input), &wire.premult, output, w as i32, h as i32)
}

/// Processes are keyed by device, so a device's export instance shares the process of its preview instance.
fn key(device: Uid) -> Uid {
    Uid(device.0 & !EXPORT)
}

/// Describing and listing plugins happens in a process of its own.
const PROBE: Uid = Uid(EXPORT - 1);
/// A process the preview does not expect to need is unloaded after this long without work.
const IDLE: Duration = Duration::from_secs(20);
/// After a crash, a changed setting retries the plugin, but not more often than this.
const COOLDOWN: Duration = Duration::from_secs(2);

struct Host {
    process: Child,
    stdin: BufWriter<ChildStdin>,
    replies: Receiver<Reply>,
    segment: Option<Segment>,
    used: Instant,
}

impl Host {
    fn spawn() -> Result<Self, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut process = crate::platform::command(exe)
            .arg(SUBCOMMAND)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("could not start an OFX host process: {e}"))?;
        let stdin = BufWriter::new(process.stdin.take().ok_or("no pipe to the OFX host")?);
        let mut stdout = BufReader::new(process.stdout.take().ok_or("no pipe from the OFX host")?);
        let (tx, replies) = channel();
        std::thread::spawn(move || {
            while let Ok(reply) = read_frame::<Reply>(&mut stdout) {
                if tx.send(reply).is_err() {
                    return;
                }
            }
        });
        Ok(Self { process, stdin, replies, segment: None, used: Instant::now() })
    }

    fn call(&mut self, request: &Request, timeout: Duration) -> Result<Reply, String> {
        self.used = Instant::now();
        write_frame(&mut self.stdin, request).map_err(|_| "crashed".to_string())?;
        let reply = match self.replies.recv_timeout(timeout) {
            Ok(reply) => Ok(reply),
            Err(RecvTimeoutError::Timeout) => Err(format!("stopped responding for {} s", timeout.as_secs())),
            Err(RecvTimeoutError::Disconnected) => Err("crashed".to_string()),
        };
        self.used = Instant::now();
        reply
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

struct Crash {
    fingerprint: u64,
    message: String,
    at: Instant,
}

#[derive(Default)]
struct Slot {
    host: Option<Host>,
    crashed: Option<Crash>,
}

impl Slot {
    /// Sends one request, starting the process if needed. A failed exchange kills the process.
    fn exchange(&mut self, request: &Request, timeout: Duration) -> Result<Reply, String> {
        if self.host.is_none() {
            self.host = Some(Host::spawn()?);
        }
        let result = self.host.as_mut().unwrap().call(request, timeout);
        if result.is_err() {
            self.host = None;
        }
        result
    }
}

#[derive(Default)]
struct Registry {
    slots: Mutex<HashMap<Uid, Arc<Mutex<Slot>>>>,
    wanted: Mutex<HashSet<Uid>>,
}

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        std::thread::Builder::new().name("ofx-reaper".into()).spawn(reap).expect("spawn ofx reaper");
        Registry::default()
    })
}

fn slot(device: Uid) -> Arc<Mutex<Slot>> {
    registry().slots.lock().unwrap().entry(device).or_default().clone()
}

fn reap() {
    loop {
        std::thread::sleep(Duration::from_secs(2));
        let registry = registry();
        let wanted = registry.wanted.lock().unwrap().clone();
        let slots: Vec<(Uid, Arc<Mutex<Slot>>)> = registry.slots.lock().unwrap().iter().map(|(d, s)| (*d, s.clone())).collect();
        for (device, slot) in slots {
            if wanted.contains(&device) {
                continue;
            }
            if let Ok(mut slot) = slot.try_lock()
                && slot.host.as_ref().is_some_and(|h| h.used.elapsed() > IDLE)
            {
                slot.host = None;
            }
        }
    }
}

fn fingerprint(stage: &Stage) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    format!("{:?}{:?}{:?}", stage.values, stage.extras, stage.inputs).hash(&mut h);
    h.finish()
}

fn probe(request: Request) -> Result<Reply, String> {
    let slot = slot(PROBE);
    let mut slot = slot.lock().unwrap();
    slot.exchange(&request, Duration::from_secs(60)).map_err(|e| format!("the OFX plugin {e} while it was being loaded"))
}

pub(super) fn describe(bundle: &Path, id: &str) -> Result<Description, String> {
    match probe(Request::Describe(bundle.to_path_buf(), id.to_string()))? {
        Reply::Description(result) => result,
        _ => Err("the OFX host answered out of turn".into()),
    }
}

pub(super) fn identifiers(bundle: &Path) -> Result<Vec<String>, String> {
    match probe(Request::List(bundle.to_path_buf()))? {
        Reply::List(result) => result,
        _ => Err("the OFX host answered out of turn".into()),
    }
}

enum Outcome {
    Rendered(Result<String, String>, Option<Feedback>),
    Bypassed(String),
}

fn bypassed(stage: &Stage, why: &str) -> String {
    format!("{} {why} and is bypassed; change one of its settings or restart it", stage.id)
}

/// Runs a whole chain, handing each stage to its device's process.
pub(super) fn render(job: RenderJob) {
    let mut feedback = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let result = super::run_chain(&job, |stage, input, premult, output| match render_stage(stage, &job, input, premult, output) {
        Outcome::Rendered(result, fb) => {
            feedback.extend(fb.map(|fb| (stage.device, fb)));
            result
        }
        Outcome::Bypassed(note) => {
            output.copy_from_slice(input);
            warnings.push(note);
            Ok(premult.to_string())
        }
    });
    let warning = (!warnings.is_empty()).then(|| warnings.join(". "));
    let size = [job.width as usize, job.height as usize];
    let _ = job.reply.send(Done { track: job.track, key: job.key, size, result, warning, feedback });
}

fn render_stage(stage: &Stage, job: &RenderJob, input: &[f32], premult: &str, output: &mut [f32]) -> Outcome {
    let slot = slot(key(stage.device));
    let mut slot = slot.lock().unwrap();
    let print = fingerprint(stage);
    if let Some(crash) = &slot.crashed {
        if crash.fingerprint == print || crash.at.elapsed() < COOLDOWN {
            return Outcome::Bypassed(bypassed(stage, &crash.message));
        }
        slot.crashed = None;
    }
    let timeout = Duration::from_secs(if stage.device.0 & EXPORT != 0 { 120 } else { 30 });
    match exchange_stage(&mut slot, stage, job, input, premult, output, timeout) {
        Ok(outcome) => outcome,
        Err(message) => {
            let note = bypassed(stage, &message);
            slot.crashed = Some(Crash { fingerprint: print, message, at: Instant::now() });
            Outcome::Bypassed(note)
        }
    }
}

/// Errors are failures of the process; a plugin that reports a failed render still answers `Ok`.
fn exchange_stage(slot: &mut Slot, stage: &Stage, job: &RenderJob, input: &[f32], premult: &str, output: &mut [f32], timeout: Duration) -> Result<Outcome, String> {
    if slot.host.is_none() {
        slot.host = Some(Host::spawn()?);
    }
    let host = slot.host.as_mut().unwrap();
    let frame = std::mem::size_of_val(input);
    let used: Vec<&Image> = job.images.iter().filter(|i| stage.inputs.iter().any(|(_, track)| *track == i.0)).collect();
    let needed = frame * 2 + used.iter().map(|i| i.1.len().next_multiple_of(16)).sum::<usize>();
    if host.segment.as_ref().is_none_or(|s| s.len() < needed) {
        host.segment = None;
        match Segment::create(needed.div_ceil(1 << 20) << 20) {
            Ok(segment) => host.segment = Some(segment),
            Err(e) => return Ok(Outcome::Rendered(Err(format!("could not allocate shared memory for the frame: {e}")), None)),
        }
    }
    let segment = host.segment.as_mut().unwrap();
    let (name, capacity) = (segment.name().to_string(), segment.len());
    let bytes = segment.bytes_mut();
    bytes[..frame].copy_from_slice(as_bytes(input));
    let mut offset = frame * 2;
    let mut images = Vec::new();
    for (track, pixels, size) in used {
        bytes[offset..offset + pixels.len()].copy_from_slice(pixels);
        images.push((*track, offset, pixels.len(), *size));
        offset += pixels.len().next_multiple_of(16);
    }
    let wire = WireStage {
        stage: stage.clone(),
        width: job.width,
        height: job.height,
        time: job.time,
        fps: job.fps,
        premult: premult.to_string(),
        segment: name,
        capacity,
        images,
        source: job.source.clone(),
    };
    let reply = host.call(&Request::Render(Box::new(wire)), timeout);
    let Ok(Reply::Rendered(result, feedback)) = reply else {
        slot.host = None;
        return Err(reply.err().unwrap_or_else(|| "answered out of turn".into()));
    };
    if result.is_ok()
        && let Some(segment) = &slot.host.as_ref().unwrap().segment
    {
        output.copy_from_slice(floats(&segment.bytes()[frame..frame * 2]));
    }
    Ok(Outcome::Rendered(result, feedback))
}

/// Ends the processes of devices that are gone or disabled.
pub(super) fn retain(live: &HashSet<Uid>) {
    let dead: Vec<Arc<Mutex<Slot>>> = {
        let mut slots = registry().slots.lock().unwrap();
        let gone: Vec<Uid> = slots.keys().filter(|d| **d != PROBE && !live.contains(d)).copied().collect();
        gone.iter().filter_map(|d| slots.remove(d)).collect()
    };
    if !dead.is_empty() {
        std::thread::spawn(move || drop(dead));
    }
}

pub(super) fn destroy(devices: Vec<Uid>) {
    for device in devices {
        let Some(slot) = registry().slots.lock().unwrap().get(&key(device)).cloned() else { continue };
        let mut slot = slot.lock().unwrap();
        if slot.host.is_some() {
            let _ = slot.exchange(&Request::Destroy(device), Duration::from_secs(10));
        }
    }
}

/// Tells which devices the preview is about to use. Those are kept loaded, and started now if they are not.
pub(super) fn want(devices: Vec<(Uid, PathBuf, String)>) {
    let mut wanted = registry().wanted.lock().unwrap();
    for (device, path, id) in devices.iter().filter(|d| !wanted.contains(&d.0)).cloned() {
        std::thread::spawn(move || {
            let slot = slot(device);
            let mut slot = slot.lock().unwrap();
            if slot.host.is_some() || slot.crashed.is_some() {
                return;
            }
            if let Err(message) = slot.exchange(&Request::Load(path, id), Duration::from_secs(60)) {
                slot.crashed = Some(Crash { fingerprint: 0, message, at: Instant::now() });
            }
        });
    }
    *wanted = devices.into_iter().map(|d| d.0).collect();
}

#[derive(Clone, Debug, PartialEq)]
pub enum HostStatus {
    Unloaded,
    Running(u32),
    Busy,
    Crashed(String),
}

pub fn status(device: Uid) -> HostStatus {
    if in_process() {
        return HostStatus::Unloaded;
    }
    let Some(slot) = registry().slots.lock().unwrap().get(&device).cloned() else { return HostStatus::Unloaded };
    let Ok(slot) = slot.try_lock() else { return HostStatus::Busy };
    match (&slot.crashed, &slot.host) {
        (Some(crash), _) => HostStatus::Crashed(crash.message.clone()),
        (None, Some(host)) => HostStatus::Running(host.process.id()),
        (None, None) => HostStatus::Unloaded,
    }
}

/// Every device that has a process or a crash on record.
pub fn statuses() -> Vec<(Uid, HostStatus)> {
    let devices: Vec<Uid> = registry().slots.lock().unwrap().keys().filter(|d| **d != PROBE).copied().collect();
    let mut out: Vec<(Uid, HostStatus)> = devices.into_iter().map(|d| (d, status(d))).filter(|s| s.1 != HostStatus::Unloaded).collect();
    out.sort_by_key(|s| s.0);
    out
}

/// Clears a crash and ends the process, so the next frame starts the plugin fresh from the saved state.
pub fn restart(device: Uid) {
    let Some(slot) = registry().slots.lock().unwrap().get(&device).cloned() else { return };
    std::thread::spawn(move || {
        let mut slot = slot.lock().unwrap();
        slot.crashed = None;
        slot.host = None;
    });
}
