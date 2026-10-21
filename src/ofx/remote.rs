use std::collections::HashMap;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::shm::Segment;
use super::{Description, Done, Feedback, Job, RenderJob, Stage};
use crate::model::Uid;

pub const SUBCOMMAND: &str = "--ofx-host";

static IN_PROCESS: AtomicBool = AtomicBool::new(false);

pub fn set_in_process() {
    IN_PROCESS.store(true, Ordering::Relaxed);
}

pub fn in_process() -> bool {
    cfg!(test) || IN_PROCESS.load(Ordering::Relaxed)
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct Blob {
    segment: String,
    size: usize,
    offset: usize,
    len: usize,
}

#[derive(Serialize, Deserialize, Clone)]
struct WireRender {
    track: Uid,
    key: u64,
    width: u32,
    height: u32,
    pixels: Blob,
    time: f64,
    fps: f64,
    chain: Vec<Stage>,
    images: Vec<(Uid, Blob, [usize; 2])>,
    source: Option<PathBuf>,
    output: Blob,
}

#[derive(Serialize, Deserialize)]
enum Request {
    Describe(u64, PathBuf, String),
    List(u64, PathBuf),
    Render(u64, Box<WireRender>),
    Retain(Vec<Uid>),
    Destroy(Vec<Uid>),
}

#[derive(Serialize, Deserialize)]
struct WireDone {
    track: Uid,
    key: u64,
    size: [usize; 2],
    result: Result<usize, String>,
    warning: Option<String>,
    feedback: Vec<(Uid, Feedback)>,
}

#[derive(Serialize, Deserialize)]
enum Reply {
    Description(u64, Result<Description, String>),
    List(u64, Result<Vec<String>, String>),
    Stage(u64, Uid),
    Done(u64, Box<WireDone>),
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

static OUT: OnceLock<Mutex<BufWriter<std::io::Stdout>>> = OnceLock::new();

fn send(reply: &Reply) {
    if let Some(out) = OUT.get()
        && let Ok(mut out) = out.lock()
        && write_frame(&mut *out, reply).is_err()
    {
        std::process::exit(0);
    }
}

fn announce(seq: u64, device: Uid) {
    send(&Reply::Stage(seq, device));
}

#[derive(Default)]
struct Mappings(HashMap<String, Segment>);

impl Mappings {
    fn get(&mut self, blob: &Blob) -> Option<&mut Segment> {
        if !self.0.contains_key(&blob.segment) {
            if self.0.len() >= 16 {
                self.0.clear();
            }
            let segment = Segment::open(&blob.segment, blob.size).ok()?;
            self.0.insert(blob.segment.clone(), segment);
        }
        self.0.get_mut(&blob.segment)
    }

    fn read(&mut self, blob: &Blob) -> Vec<u8> {
        self.get(blob).and_then(|s| s.bytes().get(blob.offset..blob.offset + blob.len).map(<[u8]>::to_vec)).unwrap_or_default()
    }

    fn write(&mut self, blob: &Blob, data: &[u8]) -> bool {
        let Some(segment) = self.get(blob) else { return false };
        let Some(target) = segment.bytes_mut().get_mut(blob.offset..blob.offset + data.len().min(blob.len)) else { return false };
        target.copy_from_slice(&data[..target.len()]);
        true
    }
}

pub fn run_host() -> i32 {
    set_in_process();
    let _ = OUT.set(Mutex::new(BufWriter::new(std::io::stdout())));
    let _ = super::STAGE_HOOK.set(announce);
    let mappings = Arc::new(Mutex::new(Mappings::default()));
    let outputs: Arc<Mutex<HashMap<u64, Blob>>> = Arc::default();
    let (done_tx, done_rx) = channel::<Done>();
    {
        let (mappings, outputs) = (mappings.clone(), outputs.clone());
        std::thread::spawn(move || {
            for done in done_rx {
                let blob = outputs.lock().unwrap().remove(&done.seq);
                let result = match (done.result, blob) {
                    (Ok(pixels), Some(blob)) if mappings.lock().unwrap().write(&blob, &pixels) => Ok(pixels.len()),
                    (Ok(_), _) => Err("could not hand the rendered frame back".to_string()),
                    (Err(e), _) => Err(e),
                };
                let wire = WireDone { track: done.track, key: done.key, size: done.size, result, warning: done.warning, feedback: done.feedback };
                send(&Reply::Done(done.seq, Box::new(wire)));
            }
        });
    }
    let jobs = super::spawn_worker();
    let mut input = BufReader::new(std::io::stdin());
    while let Ok(request) = read_frame::<Request>(&mut input) {
        let job = match request {
            Request::Describe(seq, path, id) => {
                let (tx, rx) = channel();
                std::thread::spawn(move || {
                    if let Ok(result) = rx.recv() {
                        send(&Reply::Description(seq, result));
                    }
                });
                Job::Describe(path, id, tx)
            }
            Request::List(seq, path) => {
                let (tx, rx) = channel();
                std::thread::spawn(move || {
                    if let Ok(result) = rx.recv() {
                        send(&Reply::List(seq, result));
                    }
                });
                Job::List(path, tx)
            }
            Request::Render(seq, wire) => {
                let mut maps = mappings.lock().unwrap();
                let pixels = Arc::new(maps.read(&wire.pixels));
                let images = wire.images.iter().map(|(track, blob, size)| (*track, Arc::new(maps.read(blob)), *size)).collect();
                drop(maps);
                outputs.lock().unwrap().insert(seq, wire.output.clone());
                Job::Render(Box::new(RenderJob {
                    seq,
                    track: wire.track,
                    key: wire.key,
                    width: wire.width,
                    height: wire.height,
                    pixels,
                    time: wire.time,
                    fps: wire.fps,
                    chain: wire.chain,
                    images,
                    source: wire.source,
                    reply: done_tx.clone(),
                }))
            }
            Request::Retain(live) => Job::Retain(live.into_iter().collect()),
            Request::Destroy(devices) => Job::Destroy(devices),
        };
        if jobs.send(job).is_err() {
            break;
        }
    }
    0
}

enum Event {
    Job(Job),
    Reply(u64, Reply),
    Exit(u64),
}

enum Pending {
    Describe(Sender<Result<Description, String>>),
    List(Sender<Result<Vec<String>, String>>),
    Render { reply: Sender<Done>, size: [usize; 2], segment: usize, wire: Box<WireRender>, warning: Option<String> },
}

struct Running {
    process: Child,
    stdin: BufWriter<ChildStdin>,
}

struct Pool {
    segments: Vec<(Segment, bool)>,
}

impl Pool {
    fn take(&mut self, size: usize) -> Option<usize> {
        let free = self.segments.iter().enumerate().filter(|(_, (s, busy))| !busy && s.len() >= size).min_by_key(|(_, (s, _))| s.len()).map(|(i, _)| i);
        let index = match free {
            Some(i) => i,
            None => {
                let rounded = size.div_ceil(1 << 20).max(1) << 20;
                self.segments.push((Segment::create(rounded).ok()?, false));
                self.segments.len() - 1
            }
        };
        self.segments[index].1 = true;
        Some(index)
    }

    fn release(&mut self, index: usize) {
        if let Some(entry) = self.segments.get_mut(index) {
            entry.1 = false;
        }
        while self.segments.len() > 8 {
            let Some(i) = self.segments.iter().position(|(_, busy)| !busy) else { break };
            self.segments.remove(i);
        }
    }
}

fn fingerprint(stage: &Stage) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    format!("{:?}{:?}{:?}", stage.values, stage.extras, stage.inputs).hash(&mut h);
    h.finish()
}

struct Proxy {
    running: Option<Running>,
    generation: u64,
    seq: u64,
    pending: HashMap<u64, Pending>,
    pool: Pool,
    current: Option<(u64, Uid)>,
    bypassed: HashMap<(PathBuf, String), u64>,
    events: Sender<Event>,
}

impl Proxy {
    fn spawn(&mut self) -> Option<&mut Running> {
        if self.running.is_none() {
            self.generation += 1;
            let generation = self.generation;
            let exe = std::env::current_exe().ok()?;
            let mut process = crate::platform::command(exe).arg(SUBCOMMAND).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().ok()?;
            let stdin = BufWriter::new(process.stdin.take()?);
            let mut stdout = BufReader::new(process.stdout.take()?);
            let events = self.events.clone();
            std::thread::spawn(move || {
                while let Ok(reply) = read_frame::<Reply>(&mut stdout) {
                    if events.send(Event::Reply(generation, reply)).is_err() {
                        return;
                    }
                }
                let _ = events.send(Event::Exit(generation));
            });
            self.running = Some(Running { process, stdin });
        }
        self.running.as_mut()
    }

    fn write(&mut self, request: &Request) -> bool {
        match self.spawn() {
            Some(running) => write_frame(&mut running.stdin, request).is_ok(),
            None => false,
        }
    }

    fn submit(&mut self, job: Job) {
        self.seq += 1;
        let seq = self.seq;
        match job {
            Job::Describe(path, id, reply) => {
                self.pending.insert(seq, Pending::Describe(reply));
                if !self.write(&Request::Describe(seq, path, id)) {
                    self.crashed();
                }
            }
            Job::List(path, reply) => {
                self.pending.insert(seq, Pending::List(reply));
                if !self.write(&Request::List(seq, path)) {
                    self.crashed();
                }
            }
            Job::Retain(live) => {
                if self.running.is_some() {
                    self.write(&Request::Retain(live.into_iter().collect()));
                }
            }
            Job::Destroy(devices) => {
                if self.running.is_some() {
                    self.write(&Request::Destroy(devices));
                }
            }
            Job::Render(job) => self.render(seq, *job),
        }
    }

    fn render(&mut self, seq: u64, mut job: RenderJob) {
        let mut skipped = Vec::new();
        job.chain.retain(|stage| {
            let blocked = self.bypassed.get(&(stage.path.clone(), stage.id.clone())).is_some_and(|f| *f == fingerprint(stage));
            if blocked {
                skipped.push(stage.id.clone());
            }
            !blocked
        });
        let warning = (!skipped.is_empty()).then(|| format!("{} crashed and is bypassed; change one of its settings to try again", skipped.join(", ")));
        let size = [job.width as usize, job.height as usize];
        if job.chain.is_empty() {
            let _ = job.reply.send(Done { seq: 0, track: job.track, key: job.key, size, result: Ok(job.pixels.to_vec()), warning, feedback: Vec::new() });
            return;
        }
        let output_len = size[0] * size[1] * 4;
        let total = job.pixels.len() + job.images.iter().map(|i| i.1.len()).sum::<usize>() + output_len;
        let Some(index) = self.pool.take(total) else {
            let _ = job.reply.send(Done { seq: 0, track: job.track, key: job.key, size, result: Err("could not allocate shared memory for the frame".into()), warning, feedback: Vec::new() });
            return;
        };
        let segment = &mut self.pool.segments[index].0;
        let (name, capacity) = (segment.name().to_string(), segment.len());
        let mut offset = 0;
        let mut place = |data: &[u8], segment: &mut Segment| {
            segment.bytes_mut()[offset..offset + data.len()].copy_from_slice(data);
            let blob = Blob { segment: name.clone(), size: capacity, offset, len: data.len() };
            offset += data.len();
            blob
        };
        let pixels = place(&job.pixels, segment);
        let images = job.images.iter().map(|(track, data, size)| (*track, place(data, segment), *size)).collect();
        let output = Blob { segment: name.clone(), size: capacity, offset, len: output_len };
        let wire = WireRender {
            track: job.track,
            key: job.key,
            width: job.width,
            height: job.height,
            pixels,
            time: job.time,
            fps: job.fps,
            chain: job.chain.clone(),
            images,
            source: job.source,
            output,
        };
        self.pending.insert(seq, Pending::Render { reply: job.reply, size, segment: index, wire: Box::new(wire.clone()), warning });
        if !self.write(&Request::Render(seq, Box::new(wire))) {
            self.crashed();
        }
    }

    fn receive(&mut self, reply: Reply) {
        match reply {
            Reply::Stage(seq, device) => self.current = Some((seq, device)),
            Reply::Description(seq, result) => {
                if let Some(Pending::Describe(reply)) = self.pending.remove(&seq) {
                    let _ = reply.send(result);
                }
            }
            Reply::List(seq, result) => {
                if let Some(Pending::List(reply)) = self.pending.remove(&seq) {
                    let _ = reply.send(result);
                }
            }
            Reply::Done(seq, done) => {
                let Some(Pending::Render { reply, segment, wire, warning, .. }) = self.pending.remove(&seq) else { return };
                let output = &wire.output;
                let result = done.result.map(|len| self.pool.segments.get(segment).map(|s| s.0.bytes()[output.offset..output.offset + len.min(output.len)].to_vec()).unwrap_or_default());
                self.pool.release(segment);
                let warning = done.warning.or(warning);
                let _ = reply.send(Done { seq, track: done.track, key: done.key, size: done.size, result, warning, feedback: done.feedback });
                if self.current.is_some_and(|c| c.0 == seq) {
                    self.current = None;
                }
            }
        }
    }

    fn crashed(&mut self) {
        if let Some(mut running) = self.running.take() {
            let _ = running.process.kill();
            let _ = running.process.wait();
        }
        let culprit = self.current.take();
        let mut retry = Vec::new();
        for (seq, pending) in self.pending.drain().collect::<Vec<_>>() {
            match pending {
                Pending::Describe(reply) => {
                    let _ = reply.send(Err("the OFX plugin crashed while it was being loaded".into()));
                }
                Pending::List(reply) => {
                    let _ = reply.send(Err("the OFX plugin crashed while it was being loaded".into()));
                }
                Pending::Render { reply, size, segment, wire, mut warning } => {
                    if let Some(stage) = culprit.filter(|c| c.0 == seq).and_then(|(_, device)| wire.chain.iter().find(|s| s.device == device)) {
                        self.bypassed.insert((stage.path.clone(), stage.id.clone()), fingerprint(stage));
                        let note = format!("{} crashed and is bypassed; change one of its settings to try again", stage.id);
                        warning = Some(warning.map_or(note.clone(), |w| format!("{w}. {note}")));
                    }
                    retry.push((reply, size, segment, wire, warning));
                }
            }
        }
        for (reply, size, segment, mut wire, warning) in retry {
            let fail = |reply: &Sender<Done>, message: String| {
                let _ = reply.send(Done { seq: 0, track: wire.track, key: wire.key, size, result: Err(message), warning: None, feedback: Vec::new() });
            };
            if culprit.is_none() {
                fail(&reply, "the OFX plugin process crashed".into());
                self.pool.release(segment);
                continue;
            }
            let bypassed = &self.bypassed;
            wire.chain.retain(|stage| bypassed.get(&(stage.path.clone(), stage.id.clone())) != Some(&fingerprint(stage)));
            if wire.chain.is_empty() {
                let input = self.pool.segments.get(segment).map(|s| s.0.bytes()[wire.pixels.offset..wire.pixels.offset + wire.pixels.len].to_vec()).unwrap_or_default();
                self.pool.release(segment);
                let _ = reply.send(Done { seq: 0, track: wire.track, key: wire.key, size, result: Ok(input), warning, feedback: Vec::new() });
                continue;
            }
            self.seq += 1;
            let seq = self.seq;
            let request = Request::Render(seq, wire.clone());
            self.pending.insert(seq, Pending::Render { reply, size, segment, wire, warning });
            if !self.write(&request)
                && let Some(Pending::Render { reply, segment, wire, .. }) = self.pending.remove(&seq)
            {
                self.pool.release(segment);
                let _ = reply.send(Done { seq, track: wire.track, key: wire.key, size, result: Err("the OFX plugin process could not be restarted".into()), warning: None, feedback: Vec::new() });
            }
        }
    }
}

pub(super) fn proxy(jobs: Receiver<Job>) {
    let (events, inbox) = channel::<Event>();
    {
        let events = events.clone();
        std::thread::spawn(move || {
            for job in jobs {
                if events.send(Event::Job(job)).is_err() {
                    return;
                }
            }
        });
    }
    let mut proxy = Proxy { running: None, generation: 0, seq: 0, pending: HashMap::new(), pool: Pool { segments: Vec::new() }, current: None, bypassed: HashMap::new(), events };
    for event in inbox {
        match event {
            Event::Job(job) => proxy.submit(job),
            Event::Reply(generation, reply) if generation == proxy.generation => proxy.receive(reply),
            Event::Exit(generation) if generation == proxy.generation => proxy.crashed(),
            _ => {}
        }
    }
}
