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

use super::input::{self, Feed, Reader};

enum Ask {
    Open { name: String, rate: u32, feed: Feed, opened: mpsc::Sender<Result<(), String>> },
    Close(String),
}

/// The programs that play, and what each of them plays, to be recorded.
pub struct Programs {
    ask: pw::channel::Sender<Ask>,
    playing: Arc<Mutex<BTreeSet<String>>>,
}

/// What a program plays, open: kept until it is dropped.
pub struct Capture {
    name: String,
    ask: pw::channel::Sender<Ask>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.ask.send(Ask::Close(self.name.clone()));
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
        Ok(Self { ask, playing })
    }

    /// The names of the programs that play now, but mms.
    pub fn playing(&self) -> Vec<String> {
        self.playing.lock().map(|p| p.iter().cloned().collect()).unwrap_or_default()
    }

    /// Records what the program of this name plays, whenever it does, at `rate`.
    pub fn open(&self, name: &str, rate: u32) -> Result<(Capture, Reader), String> {
        let (feed, reader) = input::ring(2, rate, rate);
        let (opened, said) = mpsc::channel();
        self.ask.send(Ask::Open { name: name.into(), rate, feed, opened }).map_err(|_| "PipeWire's thread has ended".to_string())?;
        said.recv_timeout(Duration::from_secs(3)).map_err(|_| "PipeWire doesn't answer".to_string())??;
        Ok((Capture { name: name.into(), ask: self.ask.clone() }, reader))
    }
}

struct Port {
    node: u32,
    out: bool,
    channel: String,
}

struct Recorded {
    stream: pw::stream::StreamRc,
    _listener: pw::stream::StreamListener<Feed>,
    links: HashMap<(u32, u32), pw::link::Link>,
}

/// What PipeWire has, as far as it matters here, and what mms records of it.
struct Graph {
    core: pw::core::CoreRc,
    playing: Arc<Mutex<BTreeSet<String>>>,
    /// The streams that programs play through, and whose each is.
    streams: HashMap<u32, String>,
    ports: HashMap<u32, Port>,
    recorded: HashMap<String, Recorded>,
}

fn run(asked: pw::channel::Receiver<Ask>, playing: Arc<Mutex<BTreeSet<String>>>, ready: &mpsc::Sender<Result<(), String>>) -> Result<(), pw::Error> {
    pw::init();
    let main = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&main, None)?;
    let core = context.connect_rc(None)?;
    let registry = core.get_registry_rc()?;
    let graph = Rc::new(RefCell::new(Graph { core, playing, streams: HashMap::new(), ports: HashMap::new(), recorded: HashMap::new() }));
    let _registry = registry
        .add_listener_local()
        .global({
            let graph = graph.clone();
            move |global| graph.borrow_mut().added(global)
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
    fn added(&mut self, global: &pw::registry::GlobalObject<&spa::utils::dict::DictRef>) {
        let Some(props) = global.props else { return };
        match global.type_ {
            ObjectType::Node if props.get("media.class") == Some("Stream/Output/Audio") => {
                if props.get("application.process.id").and_then(|p| p.parse::<u32>().ok()) == Some(std::process::id()) {
                    return;
                }
                let Some(name) = props.get("application.name").or(props.get("node.name")).filter(|n| !n.is_empty()) else { return };
                self.streams.insert(global.id, name.to_owned());
                self.tell();
            }
            ObjectType::Port => {
                let Some(node) = props.get("node.id").and_then(|n| n.parse().ok()) else { return };
                let (out, channel) = (props.get("port.direction") == Some("out"), props.get("audio.channel").unwrap_or_default().to_owned());
                self.ports.insert(global.id, Port { node, out, channel });
                self.link();
            }
            _ => {}
        }
    }

    fn removed(&mut self, id: u32) {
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
            *playing = self.streams.values().cloned().collect();
        }
    }

    fn asked(&mut self, ask: Ask) {
        match ask {
            Ask::Open { name, rate, feed, opened } => {
                let result = self.record(&name, rate, feed).map_err(|e| format!("PipeWire: {e}"));
                let _ = opened.send(result.map(|recorded| {
                    self.recorded.insert(name, recorded);
                    self.link();
                }));
            }
            Ask::Close(name) => {
                if let Some(recorded) = self.recorded.remove(&name) {
                    let _ = recorded.stream.disconnect();
                }
            }
        }
    }

    /// A stream of mms's that nothing is linked to but by `link`.
    fn record(&self, name: &str, rate: u32, feed: Feed) -> Result<Recorded, pw::Error> {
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
        Ok(Recorded { stream, _listener: listener, links: HashMap::new() })
    }

    /// Links what each program that is recorded plays to the stream of mms's for it, channel to channel: one
    /// in the middle to both.
    fn link(&mut self) {
        let Graph { core, streams, ports, recorded, .. } = self;
        for (name, recorded) in recorded.iter_mut() {
            let ours = recorded.stream.node_id();
            let ins: Vec<(u32, &str)> = ports.iter().filter(|(_, p)| p.node == ours && !p.out).map(|(id, p)| (*id, p.channel.as_str())).collect();
            for (&from, port) in ports.iter().filter(|(_, p)| p.out && streams.get(&p.node) == Some(name)) {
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

    /// With something playing that isn't mms: `MMS_PROGRAM=pw-play cargo test what_a_program_plays -- --ignored`
    #[test]
    #[ignore]
    fn what_a_program_plays_is_recorded() {
        let programs = Programs::start().expect("PipeWire");
        std::thread::sleep(Duration::from_millis(300));
        let playing = programs.playing();
        let name = std::env::var("MMS_PROGRAM").unwrap_or_else(|_| playing.first().cloned().expect("something plays"));
        assert!(playing.contains(&name), "{name} among {playing:?}");
        let (_capture, mut reader) = programs.open(&name, 48000).expect("opened");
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
