//! What one program plays, on Linux with PipeWire. Each program plays through streams of its own, which come
//! and go as it plays; all of them that are of one program are linked into a stream of mms's, which records
//! them mixed. That and finding them is done on a thread of its own, with PipeWire's loop.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use pipewire as pw;
use pw::spa;
use pw::types::ObjectType;

use super::Whose;
use super::input::{self, Feed, Reader};

enum Ask {
    Open { id: u64, whose: Whose, rate: u32, feed: Feed, opened: mpsc::Sender<Result<(), String>> },
    Close(u64),
}

/// The programs that play, and what each of them plays, to be recorded.
pub struct Programs {
    ask: pw::channel::Sender<Ask>,
    playing: Arc<Mutex<BTreeSet<String>>>,
    opened: std::sync::atomic::AtomicU64,
}

/// What a program plays, open: kept until it is dropped.
pub struct Capture {
    id: u64,
    ask: pw::channel::Sender<Ask>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.ask.send(Ask::Close(self.id));
    }
}

impl Programs {
    pub fn start() -> Result<Self, String> {
        let (ask, asked) = pw::channel::channel();
        let playing = Arc::new(Mutex::new(BTreeSet::new()));
        let (ready, started) = mpsc::channel();
        let seen = playing.clone();
        std::thread::Builder::new()
            .name("mms programs".into())
            .spawn(move || {
                if let Err(e) = run(asked, seen, &ready) {
                    let _ = ready.send(Err(format!("PipeWire: {e}")));
                }
            })
            .map_err(|e| e.to_string())?;
        started.recv_timeout(Duration::from_secs(3)).map_err(|_| "PipeWire doesn't answer".to_string())??;
        Ok(Self { ask, playing, opened: Default::default() })
    }

    /// The names of the programs that play now, but mms.
    pub fn playing(&self) -> Vec<String> {
        self.playing.lock().map(|p| p.iter().cloned().collect()).unwrap_or_default()
    }

    /// Records what the program of this name plays, whenever it does, at `rate`.
    pub fn open(&self, whose: Whose, rate: u32) -> Result<(Capture, Reader), String> {
        let id = self.opened.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (feed, reader) = input::ring(2, rate, rate);
        let (opened, said) = mpsc::channel();
        self.ask.send(Ask::Open { id, whose, rate, feed, opened }).map_err(|_| "PipeWire's thread has ended".to_string())?;
        said.recv_timeout(Duration::from_secs(3)).map_err(|_| "PipeWire doesn't answer".to_string())??;
        Ok((Capture { id, ask: self.ask.clone() }, reader))
    }
}

struct Port {
    node: u32,
    out: bool,
    channel: String,
}

#[derive(Clone, Default)]
struct Owner {
    pid: Option<u32>,
    name: Option<String>,
    binary: Option<String>,
}

impl Owner {
    fn of(props: &spa::utils::dict::DictRef) -> Self {
        let text = |key: &str| props.get(key).filter(|v| !v.is_empty()).map(str::to_owned);
        let pid = ["application.process.id", "pipewire.sec.pid"].into_iter().find_map(|k| props.get(k)?.parse::<u32>().ok());
        Self { pid, name: text("application.name"), binary: text("application.process.binary") }
    }

    fn or(self, other: &Owner) -> Self {
        Self { pid: self.pid.or(other.pid), name: self.name.or_else(|| other.name.clone()), binary: self.binary.or_else(|| other.binary.clone()) }
    }
}

struct Stream {
    name: String,
    binary: Option<String>,
    lineage: Vec<u32>,
    own: bool,
}

#[derive(Clone, Default)]
struct Seen {
    told: Owner,
    announced: Owner,
    client: Option<u32>,
    node: Option<String>,
    pulse: bool,
}

impl Seen {
    fn owner(&self, clients: &HashMap<u32, Owner>) -> Owner {
        let owner = self.told.clone().or(&self.announced);
        match self.client.filter(|_| !self.pulse).and_then(|c| clients.get(&c)) {
            Some(client) => owner.or(client),
            None => owner,
        }
    }
}

impl Stream {
    fn new(owner: Owner, node: Option<&str>) -> Self {
        let own = owner.pid == Some(std::process::id());
        let name = owner.name.or_else(|| node.map(str::to_owned)).unwrap_or_default();
        Self { name, binary: owner.binary, lineage: owner.pid.map(lineage).unwrap_or_default(), own }
    }
}

fn takes(whose: &Whose, stream: &Stream) -> bool {
    if stream.own {
        return false;
    }
    match whose {
        Whose::Named(name) => stream.name == *name,
        Whose::Family { pids, names } => stream.lineage.iter().any(|p| pids.contains(p)) || stream.binary.as_deref().is_some_and(|b| names.iter().any(|n| same_program(n, b))),
        Whose::All => !matches!(stream.binary.as_deref(), Some("pipewire" | "wireplumber")),
    }
}

fn same_program(a: &str, b: &str) -> bool {
    let short = |long: &str, cut: &str| cut.len() == 15 && long.len() > 15 && long.is_char_boundary(15) && long[..15].eq_ignore_ascii_case(cut);
    a.eq_ignore_ascii_case(b) || short(a, b) || short(b, a)
}

fn lineage(mut pid: u32) -> Vec<u32> {
    let mut out = Vec::new();
    while pid > 1 && out.len() < 64 && !out.contains(&pid) {
        out.push(pid);
        let Some(parent) = parent(pid) else { break };
        pid = parent;
    }
    out
}

fn parent(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat[stat.rfind(')')? + 1..].split_whitespace().nth(1)?.parse().ok()
}

struct Recorded {
    whose: Whose,
    stream: pw::stream::StreamRc,
    _listener: pw::stream::StreamListener<Feed>,
    links: HashMap<(u32, u32), pw::link::Link>,
}

/// What PipeWire has, as far as it matters here, and what mms records of it.
struct Graph {
    core: pw::core::CoreRc,
    playing: Arc<Mutex<BTreeSet<String>>>,
    /// The streams that programs play through, and whose each is.
    streams: HashMap<u32, Stream>,
    seen: HashMap<u32, Seen>,
    clients: HashMap<u32, Owner>,
    nodes: HashMap<u32, (pw::node::Node, pw::node::NodeListener)>,
    ports: HashMap<u32, Port>,
    recorded: HashMap<u64, Recorded>,
}

fn run(asked: pw::channel::Receiver<Ask>, playing: Arc<Mutex<BTreeSet<String>>>, ready: &mpsc::Sender<Result<(), String>>) -> Result<(), pw::Error> {
    pw::init();
    let main = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&main, None)?;
    let core = context.connect_rc(None)?;
    let registry = core.get_registry_rc()?;
    let graph = Rc::new(RefCell::new(Graph {
        core,
        playing,
        streams: HashMap::new(),
        seen: HashMap::new(),
        clients: HashMap::new(),
        nodes: HashMap::new(),
        ports: HashMap::new(),
        recorded: HashMap::new(),
    }));
    let weak = registry.downgrade();
    let _registry = registry
        .add_listener_local()
        .global({
            let graph = graph.clone();
            move |global| {
                if !graph.borrow_mut().added(global) {
                    return;
                }
                let Some(Ok(node)) = weak.upgrade().map(|r| r.bind::<pw::node::Node, _>(global)) else { return };
                let (id, told) = (global.id, Rc::downgrade(&graph));
                let listener = node
                    .add_listener_local()
                    .info(move |info| {
                        if let (Some(graph), Some(props)) = (told.upgrade(), info.props()) {
                            graph.borrow_mut().described(id, props);
                        }
                    })
                    .register();
                graph.borrow_mut().nodes.insert(id, (node, listener));
            }
        })
        .global_remove({
            let graph = graph.clone();
            move |id| graph.borrow_mut().removed(id)
        })
        .register();
    let _asked = asked.attach(main.loop_(), {
        let graph = graph.clone();
        move |ask| graph.borrow_mut().asked(ask)
    });
    let _ = ready.send(Ok(()));
    main.run();
    Ok(())
}

impl Graph {
    fn added(&mut self, global: &pw::registry::GlobalObject<&spa::utils::dict::DictRef>) -> bool {
        let Some(props) = global.props else { return false };
        match global.type_ {
            ObjectType::Node if props.get("media.class") == Some("Stream/Output/Audio") => {
                let seen = Seen {
                    told: Owner::default(),
                    announced: Owner::of(props),
                    client: props.get("client.id").and_then(|c| c.parse::<u32>().ok()),
                    node: props.get("node.name").map(str::to_owned),
                    pulse: props.get("client.api") == Some("pipewire-pulse"),
                };
                self.seen.insert(global.id, seen);
                self.reckon(global.id);
                self.tell();
                self.link();
                return true;
            }
            ObjectType::Client => {
                self.clients.insert(global.id, Owner::of(props));
                let theirs: Vec<u32> = self.seen.iter().filter(|(_, s)| s.client == Some(global.id)).map(|(id, _)| *id).collect();
                for id in theirs {
                    self.reckon(id);
                }
                self.tell();
                self.link();
            }
            ObjectType::Port => {
                let Some(node) = props.get("node.id").and_then(|n| n.parse().ok()) else { return false };
                let (out, channel) = (props.get("port.direction") == Some("out"), props.get("audio.channel").unwrap_or_default().to_owned());
                self.ports.insert(global.id, Port { node, out, channel });
                self.link();
            }
            _ => {}
        }
        false
    }

    fn reckon(&mut self, id: u32) {
        if let Some(seen) = self.seen.get(&id) {
            let stream = Stream::new(seen.owner(&self.clients), seen.node.as_deref());
            self.streams.insert(id, stream);
        }
    }

    fn described(&mut self, id: u32, props: &spa::utils::dict::DictRef) {
        let Some(seen) = self.seen.get_mut(&id) else { return };
        seen.told = Owner::of(props);
        self.reckon(id);
        self.tell();
        self.link();
    }

    fn removed(&mut self, id: u32) {
        self.clients.remove(&id);
        self.seen.remove(&id);
        self.nodes.remove(&id);
        if self.streams.remove(&id).is_some() {
            self.tell();
        }
        if self.ports.remove(&id).is_some() {
            for recorded in self.recorded.values_mut() {
                recorded.links.retain(|(from, to), _| *from != id && *to != id);
            }
        }
    }

    fn tell(&self) {
        if let Ok(mut playing) = self.playing.lock() {
            *playing = self.streams.values().filter(|s| !s.own).map(|s| s.name.clone()).filter(|n| !n.is_empty()).collect();
        }
    }

    fn asked(&mut self, ask: Ask) {
        match ask {
            Ask::Open { id, whose, rate, feed, opened } => {
                let result = self.record(whose, rate, feed).map_err(|e| format!("PipeWire: {e}"));
                let _ = opened.send(result.map(|recorded| {
                    self.recorded.insert(id, recorded);
                    self.link();
                }));
            }
            Ask::Close(id) => {
                if let Some(recorded) = self.recorded.remove(&id) {
                    let _ = recorded.stream.disconnect();
                }
            }
        }
    }

    /// A stream of mms's that nothing is linked to but by `link`.
    fn record(&self, whose: Whose, rate: u32, feed: Feed) -> Result<Recorded, pw::Error> {
        let name = match &whose {
            Whose::Named(name) => name.clone(),
            Whose::Family { names, .. } => names.first().cloned().unwrap_or_default(),
            Whose::All => "every program".into(),
        };
        let mut props = pw::properties::PropertiesBox::new();
        props.insert(*pw::keys::MEDIA_TYPE, "Audio");
        props.insert(*pw::keys::MEDIA_CATEGORY, "Capture");
        props.insert(*pw::keys::MEDIA_ROLE, "Production");
        props.insert(*pw::keys::NODE_NAME, "mms");
        props.insert(*pw::keys::NODE_DESCRIPTION, format!("mms: {name}"));
        props.insert("node.autoconnect", "false");
        props.insert("audio.position", "FL,FR");
        let stream = pw::stream::StreamRc::new(self.core.clone(), "mms", props)?;
        let listener = stream
            .add_local_listener_with_user_data(feed)
            .process(|stream, feed| {
                let Some(mut buffer) = stream.dequeue_buffer() else { return };
                let Some(data) = buffer.datas_mut().first_mut() else { return };
                let (offset, size) = (data.chunk().offset() as usize, data.chunk().size() as usize);
                let Some(bytes) = data.data().and_then(|d| d.get(offset..offset + size)) else { return };
                let sample = |f: usize, c: usize| bytes.get((f * 2 + c) * 4..(f * 2 + c) * 4 + 4).map_or(0.0, |b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]));
                feed.push(size / 8, Duration::ZERO, sample);
            })
            .register()?;
        let mut info = spa::param::audio::AudioInfoRaw::new();
        info.set_format(spa::param::audio::AudioFormat::F32LE);
        info.set_rate(rate);
        info.set_channels(2);
        let mut position = [0; spa::sys::SPA_AUDIO_MAX_CHANNELS as usize];
        (position[0], position[1]) = (spa::sys::SPA_AUDIO_CHANNEL_FL, spa::sys::SPA_AUDIO_CHANNEL_FR);
        info.set_position(position);
        let format = spa::pod::Object { type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(), id: spa::param::ParamType::EnumFormat.as_raw(), properties: info.into() };
        let bytes = spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &spa::pod::Value::Object(format)).map_err(|_| pw::Error::CreationFailed)?.0.into_inner();
        let mut params = [spa::pod::Pod::from_bytes(&bytes).ok_or(pw::Error::CreationFailed)?];
        stream.connect(spa::utils::Direction::Input, None, pw::stream::StreamFlags::MAP_BUFFERS, &mut params)?;
        Ok(Recorded { whose, stream, _listener: listener, links: HashMap::new() })
    }

    /// Links what each program that is recorded plays to the stream of mms's for it, channel to channel: one
    /// in the middle to both.
    fn link(&mut self) {
        let Graph { core, streams, ports, recorded, .. } = self;
        for recorded in recorded.values_mut() {
            let ours = recorded.stream.node_id();
            let ins: Vec<(u32, &str)> = ports.iter().filter(|(_, p)| p.node == ours && !p.out).map(|(id, p)| (*id, p.channel.as_str())).collect();
            for (&from, port) in ports.iter().filter(|(_, p)| p.out && streams.get(&p.node).is_some_and(|s| takes(&recorded.whose, s))) {
                for &(to, _) in ins.iter().filter(|(_, c)| *c == port.channel || matches!(port.channel.as_str(), "MONO" | "FC" | "")) {
                    if recorded.links.contains_key(&(from, to)) {
                        continue;
                    }
                    let mut props = pw::properties::PropertiesBox::new();
                    props.insert("link.output.node", port.node.to_string());
                    props.insert("link.output.port", from.to_string());
                    props.insert("link.input.node", ours.to_string());
                    props.insert("link.input.port", to.to_string());
                    if let Ok(link) = core.create_object::<pw::link::Link>("link-factory", &props) {
                        recorded.links.insert((from, to), link);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_takes_what_its_program_and_those_it_started_play() {
        let child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        let lineage = lineage(child.id());
        assert_eq!(&lineage[..2], [child.id(), std::process::id()]);
        let stream = |name: &str, binary: &str, lineage: Vec<u32>| Stream { name: name.into(), binary: Some(binary.into()), lineage, own: false };
        let family = Whose::Family { pids: vec![std::process::id()], names: vec!["discord".into()] };
        assert!(takes(&family, &stream("Chromium", "chrome", lineage.clone())));
        assert!(takes(&family, &stream("WEBRTC VoiceEngine", "Discord", vec![4_000_000])));
        assert!(!takes(&family, &stream("Firefox", "firefox-esr", vec![4_000_000])));
        assert!(same_program("gnome-system-mo", "gnome-system-monitor"));
        let named = Whose::Named("Firefox".into());
        assert!(takes(&named, &stream("Firefox", "firefox-esr", vec![])) && !takes(&named, &stream("mpv", "mpv", vec![])));
        assert!(takes(&Whose::All, &stream("mpv", "mpv", vec![])) && !takes(&Whose::All, &stream("loopback", "pipewire", vec![])));
        let owner = |pid: Option<u32>, name: Option<&str>| Owner { pid, name: name.map(str::to_owned), binary: None };
        let ours = Stream::new(owner(None, None).or(&owner(Some(std::process::id()), Some("mms"))), Some("mms"));
        assert!(ours.own && !takes(&Whose::All, &ours) && !takes(&Whose::Named("mms".into()), &ours), "what mms plays itself, its client telling whose it is");
        let theirs = Stream::new(owner(Some(child.id()), None), Some("node"));
        assert!(!theirs.own && theirs.name == "node" && theirs.lineage[0] == child.id());
        let server = 7;
        let clients = HashMap::from([(1, owner(Some(server), Some("ffplay"))), (2, owner(Some(std::process::id()), None))]);
        let pulse = Seen { announced: owner(None, Some("ffplay")), client: Some(1), node: Some("ffplay".into()), pulse: true, ..Seen::default() };
        assert_eq!(pulse.owner(&clients).pid, None, "the PulseAudio server's own process isn't the program's");
        let told = Seen { told: owner(Some(child.id()), None), ..pulse.clone() };
        assert_eq!(told.owner(&clients).pid, Some(child.id()), "what the stream itself tells, once asked");
        let native = Seen { announced: owner(None, None), client: Some(2), node: Some("mms".into()), ..Seen::default() };
        assert!(Stream::new(native.owner(&clients), native.node.as_deref()).own, "a stream of PipeWire's own clients is whose its client is");
        let mut child = child;
        let _ = child.kill();
        let _ = child.wait();
    }

    /// With something playing that isn't mms: `MMS_PROGRAM=pw-play cargo test what_a_program_plays -- --ignored`
    #[test]
    #[ignore]
    fn what_a_program_plays_is_recorded() {
        let programs = Programs::start().expect("PipeWire");
        std::thread::sleep(Duration::from_millis(300));
        let playing = programs.playing();
        let name = std::env::var("MMS_PROGRAM").unwrap_or_else(|_| playing.first().cloned().expect("something plays"));
        assert!(playing.contains(&name), "{name} among {playing:?}");
        let (_capture, mut reader) = programs.open(Whose::Named(name), 48000).expect("opened");
        std::thread::sleep(Duration::from_secs(1));
        let mut bus = [[0.0; crate::audio::dsp::SLICE]; 2];
        let mut loudest = 0.0f32;
        for _ in 0..200 {
            if reader.read(crate::audio::dsp::SLICE, std::time::Instant::now(), &mut bus).is_some() {
                loudest = bus.iter().flatten().fold(loudest, |m, s| m.max(s.abs()));
            }
        }
        assert!(loudest > 1e-4, "heard {loudest}");
    }
}
