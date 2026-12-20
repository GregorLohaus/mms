//! How a guest's mms reaches the host's.
//!
//! The two connect straight to one another over the internet (iroh, QUIC): a server introduces them
//! and both call the other at once, which routers let through, so nobody has to open a port. Where
//! that fails, what they say goes through a relay, which can't read it. The host is found by the key
//! of its end of the connection, made from the code the guest types, and each shows the other that
//! it knows the password without saying anything that tells it (SPAKE2).
//!
//! A connection has one stream for what is said, in order, and one for each file or other long
//! thing, which give way to it. A guest whose connection is lost comes back by itself.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use iroh::endpoint::{Connection, ConnectionError, Incoming, QuicTransportConfig, RecvStream, SendStream, presets};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, SecretKey};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, Semaphore, oneshot};
use tokio::time::{sleep, timeout};

use super::room::{Input, Out, Room};
use super::wire::{APART, Head, LARGE, Report, SMALL, Said, Told, packed, receive, send};
use super::{Code, HOST, Person, Way, fingerprint};
use crate::media_store;
use crate::model::Project;
use crate::plugin::Waker;

const ALPN: &[u8] = b"mms/session";

/// How a connection that is over for good is closed; its reason is what to say about it. One ended
/// any other way was lost.
const OVER: u32 = 1;

/// How long a connection lasts without a sign of life, and how often there is one.
const SILENCE: Duration = Duration::from_secs(20);
const SIGN: Duration = Duration::from_secs(4);
/// How long what was said last has to arrive before a connection is closed.
const PARTING: Duration = Duration::from_millis(700);
/// How long someone has to say who they are.
const GREETING: Duration = Duration::from_secs(20);
/// How long a guest looks for the host, and for one it was connected to before it gives up.
const LOOKING: Duration = Duration::from_secs(25);
const COMING_BACK: Duration = Duration::from_secs(300);
/// How many can be at the door at once, and how many files are on their way to someone.
const AT_THE_DOOR: usize = 8;
const FILES: usize = 3;
/// Files give way to other long things, and those to what is said.
const LATER: i32 = -1;
const LAST: i32 = -2;

fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("multiplayer").enable_all().build().expect("threads for the network"))
}

/// The connections still open, which leaving mms waits for a moment for (see `finish`).
static OPEN: AtomicU32 = AtomicU32::new(0);

struct Opened;

impl Opened {
    fn new() -> Self {
        OPEN.fetch_add(1, Ordering::Relaxed);
        Self
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        OPEN.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Waits until the others have been told that those who left did, or for a second.
pub fn finish() {
    let since = Instant::now();
    while OPEN.load(Ordering::Relaxed) > 0 && since.elapsed() < Duration::from_secs(1) {
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// What the room has for the app.
pub enum Event {
    Told(Arc<Told>),
    /// A media's file has come.
    File(#[cfg_attr(not(test), expect(dead_code))] String),
    /// To the host: what went wrong for someone.
    Report(Person, Box<Report>),
}

/// How a session is going.
#[derive(Clone, PartialEq, Debug)]
pub enum Phase {
    /// The host isn't to be reached yet; a guest is looking for them.
    Starting,
    /// The project is on its way to a guest: how much of it is there.
    Coming(f32),
    Open,
    /// The connection is lost, and being made again.
    Trouble(String),
    Over(String),
}

/// A file on its way.
#[derive(Clone, PartialEq, Debug)]
pub struct Transfer {
    pub name: String,
    pub size: u64,
    pub done: u64,
    /// From here.
    pub up: bool,
}

struct Moving {
    name: String,
    size: u64,
    done: Arc<AtomicU64>,
    up: bool,
}

/// What the app sees of the threads that talk to others.
struct Seen {
    phase: Mutex<Phase>,
    moving: Mutex<Vec<Moving>>,
    /// The media whose files are coming in.
    coming: Mutex<HashSet<String>>,
    waker: Waker,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Seen {
    fn new(waker: Waker) -> Arc<Self> {
        Arc::new(Self { phase: Mutex::new(Phase::Starting), moving: Mutex::default(), coming: Mutex::default(), waker })
    }

    fn set(&self, phase: Phase) {
        let mut now = lock(&self.phase);
        if *now != phase {
            *now = phase;
            drop(now);
            (self.waker)();
        }
    }

    /// Shows a file on its way until what this gives is dropped, which counts what has gone.
    fn moving(self: &Arc<Self>, name: &str, size: u64, up: bool) -> Progress {
        let done = Arc::new(AtomicU64::new(0));
        lock(&self.moving).push(Moving { name: name.into(), size, done: done.clone(), up });
        (self.waker)();
        Progress { seen: self.clone(), done, shown: Instant::now() }
    }
}

struct Progress {
    seen: Arc<Seen>,
    done: Arc<AtomicU64>,
    shown: Instant,
}

impl Progress {
    fn add(&mut self, bytes: usize) {
        self.done.fetch_add(bytes as u64, Ordering::Relaxed);
        if self.shown.elapsed() > Duration::from_millis(250) {
            self.shown = Instant::now();
            (self.seen.waker)();
        }
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        lock(&self.seen.moving).retain(|m| !Arc::ptr_eq(&m.done, &self.done));
        (self.seen.waker)();
    }
}

/// Something to send: the visit it belongs to (see `Line`), and what.
enum Outgoing<M> {
    Message(M),
    File(String),
    Close(String),
}

enum Say {
    /// In the host's own mms.
    Here(Sender<Input>),
    There(UnboundedSender<(u32, Outgoing<Said>)>),
}

/// The app's line to a room. A guest is out once it is dropped.
pub struct Line {
    say: Say,
    events: Receiver<(u32, Event)>,
    seen: Arc<Seen>,
    /// Counts the times a guest has come in. What was said in an earlier visit and didn't arrive
    /// isn't said in the next: the app says again what the room hadn't confirmed.
    visit: u32,
}

impl Line {
    pub fn say(&self, said: Said) {
        match &self.say {
            Say::Here(room) => {
                let _ = room.send(Input::Said { seat: HOST, said });
            }
            Say::There(out) => {
                let _ = out.send((self.visit, Outgoing::Message(said)));
            }
        }
    }

    /// For a thread of the host's that has something to say later.
    #[cfg(feature = "report")]
    pub fn speaker(&self) -> Option<impl Fn(Said) + Send + 'static> {
        let Say::Here(room) = &self.say else { return None };
        let room = room.clone();
        Some(move |said| {
            let _ = room.send(Input::Said { seat: HOST, said });
        })
    }

    /// What came since it was last asked.
    pub fn events(&mut self) -> Vec<Event> {
        let events: Vec<(u32, Event)> = self.events.try_iter().collect();
        self.visit = events.last().map_or(self.visit, |(visit, _)| *visit);
        events.into_iter().map(|(_, event)| event).collect()
    }

    pub fn phase(&self) -> Phase {
        lock(&self.seen.phase).clone()
    }

    pub fn transfers(&self) -> Vec<Transfer> {
        lock(&self.seen.moving).iter().map(|m| Transfer { name: m.name.clone(), size: m.size, done: m.done.load(Ordering::Relaxed), up: m.up }).collect()
    }
}

/// How a host is reached.
#[derive(Clone)]
pub enum Route {
    /// From anywhere, with the help of n0's servers, or of a relay of one's own.
    Internet(Option<String>),
    /// On this computer alone, for tests.
    #[cfg(test)]
    Local(std::net::SocketAddr),
}

/// One end of a connection, with `key` or any.
async fn endpoint(route: &Route, key: Option<SecretKey>) -> Result<Endpoint, String> {
    let transport = QuicTransportConfig::builder().max_idle_timeout(Some(SILENCE.try_into().expect("a short time"))).keep_alive_interval(SIGN).build();
    let mut builder = match route {
        Route::Internet(None) => Endpoint::builder(presets::N0),
        Route::Internet(Some(relay)) => {
            let url = relay.parse().map_err(|e| format!("The relay in the settings isn't an address: {e}"))?;
            Endpoint::builder(presets::N0).relay_mode(RelayMode::custom([url]))
        }
        #[cfg(test)]
        Route::Local(_) => Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled).clear_ip_transports().bind_addr("127.0.0.1:0").map_err(|e| e.to_string())?,
    };
    if let Some(key) = key {
        builder = builder.secret_key(key).alpns(vec![ALPN.to_vec()]);
    }
    builder.transport_config(transport).bind().await.map_err(|e| format!("Couldn't open a connection: {e}"))
}

/// What a project is hosted with. It is shared until this is dropped.
pub struct Hosting {
    pub code: Code,
    room: Sender<Input>,
    stop: Arc<Notify>,
    #[cfg(test)]
    address: Receiver<std::net::SocketAddr>,
    #[cfg(test)]
    guests: Arc<Door>,
}

#[cfg(test)]
impl Hosting {
    /// Where on this computer it is reached.
    pub fn address(&self) -> std::net::SocketAddr {
        self.address.recv_timeout(Duration::from_secs(10)).expect("it opens")
    }

    /// Breaks all connections, as a network may.
    pub fn lose_everyone(&self) {
        lock(&self.guests.inside).values().for_each(|(conn, _)| conn.close(0u32.into(), b"lost"));
    }
}

impl Drop for Hosting {
    fn drop(&mut self) {
        let _ = self.room.send(Input::Close);
        self.stop.notify_one();
    }
}

/// Who someone is, as they say.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Who {
    pub name: String,
    pub system: String,
}

/// Starts sharing `project`, called `title`, with whoever has the code this makes and `password`.
/// `reports` says whether the host takes reports of what went wrong. Gives the host's own line to
/// the room too.
pub fn host(project: &Project, title: String, who: Who, password: &str, reports: bool, relay: Option<String>, waker: Waker) -> (Hosting, Line) {
    host_over(Route::Internet(relay), project, title, who, password, reports, waker)
}

pub fn host_over(route: Route, project: &Project, title: String, who: Who, password: &str, reports: bool, waker: Waker) -> (Hosting, Line) {
    let code = Code::random();
    let room = Room::new(project, title, reports).start();
    let seen = Seen::new(waker.clone());
    let (tx, events) = channel();
    let out = move |out| {
        let event = match out {
            Out::Told(told) => Event::Told(told),
            Out::File(id) => Event::File(id),
            Out::Report(from, report) => Event::Report(from, report),
            Out::Close(_) => return false,
        };
        let sent = tx.send((0, event)).is_ok();
        waker();
        sent
    };
    let _ = room.send(Input::Join { key: None, name: who.name, system: who.system, out: Box::new(out), seat: oneshot::channel().0 });
    let stop = Arc::new(Notify::new());
    #[cfg(test)]
    let (address_tx, address) = channel();
    let door = Arc::new(Door {
        password: key_of(password),
        room: room.clone(),
        seen: seen.clone(),
        places: Semaphore::new(AT_THE_DOOR),
        wrong: Mutex::default(),
        inside: Mutex::default(),
    });
    #[cfg(test)]
    let guests = door.clone();
    let (key, stopped, opened) = (code.key(), stop.clone(), Opened::new());
    runtime().spawn(async move {
        let _opened = opened;
        let open = async {
            loop {
                match endpoint(&route, Some(key.clone())).await {
                    Ok(endpoint) => return endpoint,
                    Err(e) => door.seen.set(Phase::Trouble(e)),
                }
                sleep(Duration::from_secs(5)).await;
            }
        };
        let endpoint = tokio::select! {
            endpoint = open => endpoint,
            _ = stopped.notified() => return,
        };
        #[cfg(test)]
        let _ = address_tx.send(endpoint.bound_sockets()[0]);
        let serve = async {
            while let Some(incoming) = endpoint.accept().await {
                tokio::spawn(admit(incoming, endpoint.id(), door.clone()));
            }
        };
        tokio::select! {
            _ = serve => {}
            _ = watch_reach(&route, &endpoint, &door.seen) => {}
            _ = stopped.notified() => {}
        }
        // The room tells everyone that it is over.
        let emptied = async {
            while !lock(&door.inside).is_empty() {
                sleep(Duration::from_millis(5)).await;
            }
        };
        let _ = timeout(PARTING, emptied).await;
        let _ = timeout(PARTING, endpoint.close()).await;
    });
    let hosting = Hosting {
        code,
        room: room.clone(),
        stop,
        #[cfg(test)]
        address,
        #[cfg(test)]
        guests,
    };
    (hosting, Line { say: Say::Here(room), events, seen, visit: 0 })
}

/// Follows whether the host can be reached, for as long as it hosts.
async fn watch_reach(route: &Route, endpoint: &Endpoint, seen: &Seen) {
    if !matches!(route, Route::Internet(_)) {
        seen.set(Phase::Open);
        std::future::pending::<()>().await;
    }
    let mut patience = Duration::from_secs(15);
    loop {
        // There at once while it is connected to a relay, by which others find it.
        let reached = timeout(patience, endpoint.online()).await.is_ok();
        seen.set(if reached { Phase::Open } else { Phase::Trouble("No one can join: this computer can't reach the internet".into()) });
        patience = Duration::from_secs(3);
        sleep(Duration::from_secs(5)).await;
    }
}

/// Where guests come in.
struct Door {
    password: Password,
    room: Sender<Input>,
    seen: Arc<Seen>,
    places: Semaphore,
    /// How many wrong passwords there were since the last right one.
    wrong: Mutex<u32>,
    /// The guests that are in, each with what is done once they are out.
    inside: Mutex<HashMap<EndpointId, (Connection, oneshot::Receiver<()>)>>,
}

impl Door {
    /// How long the next one to try waits: longer with each wrong password, so nobody can go through
    /// many.
    fn wait(&self) -> Duration {
        Duration::from_millis(match *lock(&self.wrong) {
            0..3 => 0,
            n => 500 << (n - 3).min(6),
        })
    }
}

/// A password as it is used, however it was spaced.
fn key_of(password: &str) -> Password {
    Password::new(password.trim())
}

/// What shows that someone has come to the same key, so knows the password.
fn proof(key: &[u8], whose: &str) -> [u8; 32] {
    Sha256::new().chain_update(key).chain_update(whose).finalize().into()
}

/// What a guest says first.
#[derive(Serialize, Deserialize)]
struct Hello {
    version: String,
    fingerprint: String,
    spake: Vec<u8>,
}

fn version() -> String {
    format!("{} ({})", env!("CARGO_PKG_VERSION"), fingerprint())
}

fn identities(guest: EndpointId, host: EndpointId) -> (Identity, Identity) {
    (Identity::new(guest.as_bytes()), Identity::new(host.as_bytes()))
}

async fn admit(incoming: Incoming, me: EndpointId, door: Arc<Door>) {
    let Ok(place) = door.places.try_acquire() else { return incoming.refuse() };
    let Ok(Ok(conn)) = timeout(GREETING, incoming).await else { return };
    let greeted = timeout(GREETING + door.wait(), greet(&conn, me, &door)).await.unwrap_or_else(|_| Err("It took too long".into()));
    drop(place);
    match greeted {
        Ok((tx, rx, who)) => attend(conn, tx, rx, who, &door).await,
        Err(why) => conn.close(OVER.into(), why.as_bytes()),
    }
}

/// Finds out whether someone at the door knows the password, and who they are.
async fn greet(conn: &Connection, me: EndpointId, door: &Door) -> Result<(SendStream, RecvStream, Who), String> {
    let gone = || "The connection was lost".to_string();
    let (mut tx, mut rx) = conn.accept_bi().await.map_err(|e| e.to_string())?;
    let hello: Hello = receive(&mut rx, SMALL, |_, _| {}).await?.ok_or_else(gone)?;
    if hello.fingerprint != fingerprint() {
        return Err(format!("The host runs another version of mms: theirs is {}, yours {}. Both need the same", version(), hello.version));
    }
    sleep(door.wait()).await;
    let (guest, host) = identities(conn.remote_id(), me);
    let (spake, mine) = Spake2::<Ed25519Group>::start_b(&door.password, &guest, &host);
    send(&mut tx, &mine).await?;
    let key = spake.finish(&hello.spake).map_err(|e| e.to_string())?;
    let shown: [u8; 32] = receive(&mut rx, SMALL, |_, _| {}).await?.ok_or_else(gone)?;
    if shown != proof(&key, "guest") {
        *lock(&door.wrong) += 1;
        return Err(WRONG.into());
    }
    *lock(&door.wrong) = 0;
    send(&mut tx, &proof(&key, "host")).await?;
    let who = receive(&mut rx, SMALL, |_, _| {}).await?.ok_or_else(gone)?;
    Ok((tx, rx, who))
}

pub const WRONG: &str = "That isn't the password";

/// Lets a guest into the room, and carries what is said until they are gone.
async fn attend(conn: Connection, tx: SendStream, rx: RecvStream, who: Who, door: &Door) {
    let (out, left) = oneshot::channel();
    let before = lock(&door.inside).insert(conn.remote_id(), (conn.clone(), left));
    if let Some((before, left)) = before {
        // They have come back before their last connection was known to be lost.
        before.close(0u32.into(), b"");
        let _ = timeout(PARTING, left).await;
    }
    let_in(&conn, tx, rx, who, door).await;
    let _ = out.send(());
    let mut inside = lock(&door.inside);
    if inside.get(&conn.remote_id()).is_some_and(|(c, _)| c.stable_id() == conn.stable_id()) {
        inside.remove(&conn.remote_id());
    }
}

async fn let_in(conn: &Connection, tx: SendStream, rx: RecvStream, who: Who, door: &Door) {
    let (out, outgoing) = unbounded_channel();
    let outbox = {
        let out = out.clone();
        move |o| {
            let o = match o {
                Out::Told(told) => Outgoing::Message(told),
                Out::File(id) => Outgoing::File(id),
                Out::Close(why) => Outgoing::Close(why),
                Out::Report(..) => return true,
            };
            out.send((0, o)).is_ok()
        }
    };
    let (seat_tx, seat) = oneshot::channel();
    let _ = door.room.send(Input::Join { key: Some(conn.remote_id()), name: who.name, system: who.system, out: Box::new(outbox), seat: seat_tx });
    let seat = match seat.await {
        Ok(Ok(seat)) => seat,
        Ok(Err(why)) => return conn.close(OVER.into(), why.as_bytes()),
        Err(_) => return conn.close(OVER.into(), b"The session is over"),
    };
    let room = door.room.clone();
    let heard = move |heard| {
        let _ = room.send(match heard {
            Heard::Message(said) => Input::Said { seat, said },
            Heard::File(id) => Input::File(id),
            Heard::Way(way) => Input::Way { seat, way },
        });
    };
    let mut outgoing = outgoing;
    talk(conn, tx, rx, &mut outgoing, 0, &door.seen, |_, _| {}, heard).await;
    let _ = door.room.send(Input::Left(seat));
}

/// What comes over a connection.
enum Heard<M> {
    Message(M),
    File(String),
    Way(Way),
}

/// Something said over a connection.
trait Message: Serialize + Send + Sync + 'static {
    /// It can go beside what else is said, not in order with it.
    fn apart(&self) -> bool;
}

impl Message for Said {
    fn apart(&self) -> bool {
        matches!(self, Said::State(_) | Said::Report(_))
    }
}

impl Message for Arc<Told> {
    fn apart(&self) -> bool {
        matches!(**self, Told::State(_))
    }
}

/// Carries what is said both ways, and files, until the connection ends or `outgoing` does. Of what
/// is to go out, only that of `visit` does.
#[allow(clippy::too_many_arguments)]
async fn talk<S: Message, R: DeserializeOwned + Send + 'static>(
    conn: &Connection,
    mut tx: SendStream,
    mut rx: RecvStream,
    outgoing: &mut UnboundedReceiver<(u32, Outgoing<S>)>,
    visit: u32,
    seen: &Arc<Seen>,
    progress: impl Fn(usize, usize),
    heard: impl Fn(Heard<R>) + Clone + Send + 'static,
) {
    let files = Arc::new(Semaphore::new(FILES));
    let speak = async {
        while let Some((of, out)) = outgoing.recv().await {
            if of != visit {
                continue;
            }
            match out {
                Outgoing::Message(message) => {
                    let Ok(bytes) = packed(&message) else { continue };
                    if message.apart() && bytes.len() > APART {
                        let conn = conn.clone();
                        tokio::spawn(async move { send_apart(conn, bytes).await });
                    } else if tx.write_all(&bytes).await.is_err() {
                        return None;
                    }
                }
                Outgoing::File(id) => {
                    let (conn, seen, files) = (conn.clone(), seen.clone(), files.clone());
                    tokio::spawn(async move {
                        let _place = files.acquire_owned().await;
                        send_file(conn, &id, &seen).await
                    });
                }
                Outgoing::Close(why) => return Some(why),
            }
        }
        // Nobody is there to say anything any more: whoever was has left.
        Some(String::new())
    };
    let listen = async {
        while let Ok(Some(message)) = receive(&mut rx, LARGE, &progress).await {
            heard(Heard::Message(message));
        }
    };
    let listen_apart = async {
        while let Ok(stream) = conn.accept_uni().await {
            let (seen, heard) = (seen.clone(), heard.clone());
            tokio::spawn(async move {
                if let Ok(Some(came)) = take_apart(stream, &seen).await {
                    heard(came);
                }
            });
        }
    };
    let follow = async {
        let mut told: Option<Way> = None;
        loop {
            let way = conn.paths().iter().find(|p| p.is_selected()).map(|p| Way { relay: p.is_relay(), ms: p.rtt().as_millis() as u32 });
            if let Some(way) = way {
                // Told again only where it is another, not for every millisecond.
                let same = |t: &Way| t.relay == way.relay && t.ms.abs_diff(way.ms) <= 5 + t.ms / 4;
                if !told.as_ref().is_some_and(same) {
                    told = Some(way);
                    heard(Heard::Way(way));
                }
            }
            sleep(Duration::from_secs(2)).await;
        }
    };
    let over = tokio::select! {
        over = speak => over,
        _ = listen => None,
        _ = listen_apart => None,
        _ = follow => None,
        _ = conn.closed() => None,
    };
    // What was said before arrives first.
    if let Some(why) = over {
        if tx.finish().is_ok() {
            let _ = timeout(PARTING, tx.stopped()).await;
        }
        conn.close(OVER.into(), why.as_bytes());
    }
}

async fn send_apart(conn: Connection, bytes: Vec<u8>) -> Option<()> {
    let mut stream = conn.open_uni().await.ok()?;
    stream.set_priority(LATER).ok()?;
    send(&mut stream, &Head::Message).await.ok()?;
    stream.write_all(&bytes).await.ok()?;
    stream.finish().ok()
}

async fn send_file(conn: Connection, id: &str, seen: &Arc<Seen>) -> Option<()> {
    let path = media_store::resolve(id)?;
    let name = path.file_name()?.to_string_lossy().into_owned();
    let mut file = tokio::fs::File::open(&path).await.ok()?;
    let size = file.metadata().await.ok()?.len();
    let mut stream = conn.open_uni().await.ok()?;
    stream.set_priority(LAST).ok()?;
    send(&mut stream, &Head::File { id: id.into(), name: name.clone(), size }).await.ok()?;
    let mut progress = seen.moving(&name, size, true);
    let mut part = vec![0; 64 << 10];
    loop {
        let n = file.read(&mut part).await.ok()?;
        if n == 0 {
            break;
        }
        stream.write_all(&part[..n]).await.ok()?;
        progress.add(n);
    }
    stream.finish().ok()?;
    // Shown until it has arrived, not only until it is on its way.
    let _ = stream.stopped().await;
    Some(())
}

async fn take_apart<R: DeserializeOwned>(mut stream: RecvStream, seen: &Arc<Seen>) -> Result<Option<Heard<R>>, String> {
    match receive(&mut stream, SMALL, |_, _| {}).await? {
        Some(Head::Message) => Ok(receive(&mut stream, LARGE, |_, _| {}).await?.map(Heard::Message)),
        Some(Head::File { id, name, size }) => {
            // One that is here, or coming from someone else.
            if media_store::resolve(&id).is_some() || !lock(&seen.coming).insert(id.clone()) {
                let _ = stream.stop(0u32.into());
                return Ok(None);
            }
            let took = take_file(stream, &id, &name, size, seen).await;
            lock(&seen.coming).remove(&id);
            took.map(|()| Some(Heard::File(id)))
        }
        None => Ok(None),
    }
}

/// Writes a file that comes in to the media store: whole, or not at all.
async fn take_file(mut stream: RecvStream, id: &str, name: &str, size: u64, seen: &Arc<Seen>) -> Result<(), String> {
    let target = media_store::extract_target(id, name).ok_or("not a media's id")?;
    let part = PathBuf::from(format!("{}.part", target.display()));
    let failed = |e: std::io::Error| format!("{}: {e}", target.display());
    tokio::fs::create_dir_all(target.parent().ok_or("no folder for it")?).await.map_err(failed)?;
    let write = async {
        let mut file = tokio::fs::File::create(&part).await.map_err(failed)?;
        let mut progress = seen.moving(&target.file_name().unwrap_or_default().to_string_lossy(), size, false);
        let mut left = size;
        let mut bytes = vec![0; 64 << 10];
        while let Some(n) = stream.read(&mut bytes).await.map_err(|e| e.to_string())? {
            left = left.checked_sub(n as u64).ok_or("more came than there was to come")?;
            file.write_all(&bytes[..n]).await.map_err(failed)?;
            progress.add(n);
        }
        file.flush().await.map_err(failed)?;
        if left > 0 { Err("not all of it came".to_string()) } else { Ok(()) }
    };
    let written = write.await;
    if written.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
        return written;
    }
    tokio::fs::rename(&part, &target).await.map_err(failed)?;
    media_store::adopt(id, &target);
    Ok(())
}

/// Joins the session whose host gave out `code` and `password`.
pub fn join(code: &Code, password: &str, who: Who, relay: Option<String>, waker: Waker) -> Line {
    join_over(Route::Internet(relay), code, password, who, waker)
}

pub fn join_over(route: Route, code: &Code, password: &str, who: Who, waker: Waker) -> Line {
    let seen = Seen::new(waker.clone());
    let (events_tx, events) = channel();
    let (say, outgoing) = unbounded_channel();
    let visitor = Visitor { route, host: code.key().public(), password: key_of(password), who, seen: seen.clone(), events: events_tx, say: say.downgrade(), waker };
    let opened = Opened::new();
    runtime().spawn(async move {
        let _opened = opened;
        let over = visitor.visit(outgoing).await;
        visitor.seen.set(Phase::Over(over));
    });
    Line { say: Say::There(say), events, seen, visit: 0 }
}

/// A guest, from looking for the host until they leave.
struct Visitor {
    route: Route,
    host: EndpointId,
    password: Password,
    who: Who,
    seen: Arc<Seen>,
    events: Sender<(u32, Event)>,
    /// To send what the room asks for, for as long as the app has its end of the line.
    say: tokio::sync::mpsc::WeakUnboundedSender<(u32, Outgoing<Said>)>,
    waker: Waker,
}

/// How a visit ended.
enum End {
    /// For good, and what to say about it.
    Over(String),
    /// Or it may go on.
    Lost(String),
}

impl Visitor {
    /// Goes to the host, and back whenever the connection is lost. Says why it is over.
    async fn visit(&self, mut outgoing: UnboundedReceiver<(u32, Outgoing<Said>)>) -> String {
        let endpoint = match endpoint(&self.route, None).await {
            Ok(endpoint) => endpoint,
            Err(e) => return e,
        };
        let mut visit = 0;
        let mut since = Instant::now();
        let mut wait = Duration::from_millis(500);
        let over = loop {
            let why = match self.go(&endpoint, visit + 1, &mut outgoing).await {
                End::Over(why) => break why,
                End::Lost(_) if self.say.upgrade().is_none() => break String::new(),
                End::Lost(why) => why,
            };
            let been = matches!(*lock(&self.seen.phase), Phase::Open);
            if been {
                // It was connected until now.
                (since, wait) = (Instant::now(), Duration::from_millis(500));
                visit += 1;
            }
            let patience = if visit > 0 { COMING_BACK } else { LOOKING };
            if since.elapsed() > patience {
                break if visit > 0 { "The connection to the host was lost".into() } else { self.not_found(&endpoint, why).await };
            }
            if visit > 0 {
                self.seen.set(Phase::Trouble("The connection was lost. Trying again…".into()));
            }
            tokio::select! {
                _ = sleep(wait) => {}
                _ = self.dropped() => break String::new(),
            }
            wait = (wait * 2).min(Duration::from_secs(10));
        };
        let _ = timeout(PARTING, endpoint.close()).await;
        over
    }

    /// Until the app has let go of its end of the line.
    async fn dropped(&self) {
        while self.say.upgrade().is_some() {
            sleep(Duration::from_millis(200)).await;
        }
    }

    /// Why the host wasn't found.
    async fn not_found(&self, endpoint: &Endpoint, why: String) -> String {
        match timeout(Duration::from_secs(3), endpoint.online()).await {
            Ok(()) => format!("No one shares a project under this code just now. Check the code, and that the host's mms is open and online ({why})"),
            Err(_) => "This computer can't reach the internet".into(),
        }
    }

    async fn go(&self, endpoint: &Endpoint, visit: u32, outgoing: &mut UnboundedReceiver<(u32, Outgoing<Said>)>) -> End {
        let address = match &self.route {
            Route::Internet(_) => EndpointAddr::from(self.host),
            #[cfg(test)]
            Route::Local(at) => EndpointAddr::from(self.host).with_ip_addr(*at),
        };
        let conn = tokio::select! {
            conn = timeout(Duration::from_secs(10), endpoint.connect(address, ALPN)) => match conn {
                Ok(Ok(conn)) => conn,
                Ok(Err(e)) => return End::Lost(e.to_string()),
                Err(_) => return End::Lost("no answer".into()),
            },
            _ = self.dropped() => return End::Over(String::new()),
        };
        let ended = |conn: &Connection, otherwise: String| match conn.close_reason() {
            Some(ConnectionError::ApplicationClosed(close)) if close.error_code == OVER.into() => End::Over(String::from_utf8_lossy(&close.reason).into_owned()),
            Some(e) => End::Lost(e.to_string()),
            None => End::Lost(otherwise),
        };
        let (tx, rx) = match timeout(GREETING * 2, self.introduce(endpoint, &conn)).await {
            Ok(Ok(streams)) => streams,
            // Not the host, or not what they said the password is.
            Ok(Err(Some(why))) => return End::Over(why),
            Ok(Err(None)) => {
                // Why it ended may be on its way still.
                let _ = timeout(Duration::from_secs(2), conn.closed()).await;
                return ended(&conn, "the connection was lost".into());
            }
            Err(_) => return End::Lost("no answer".into()),
        };
        let (events, waker, say, seen) = (self.events.clone(), self.waker.clone(), self.say.clone(), self.seen.clone());
        let heard = move |heard| {
            let event = match heard {
                Heard::Message(Told::Want(media)) => {
                    if let Some(say) = say.upgrade() {
                        media.into_iter().for_each(|id| {
                            let _ = say.send((visit, Outgoing::File(id)));
                        });
                    }
                    return;
                }
                Heard::Message(told) => {
                    if matches!(told, Told::Welcome(_)) {
                        seen.set(Phase::Open);
                    }
                    Event::Told(Arc::new(told))
                }
                Heard::File(id) => Event::File(id),
                Heard::Way(_) => return,
            };
            let _ = events.send((visit, event));
            waker();
        };
        // The project itself is what may take long to come.
        let progress = |done: usize, size: usize| {
            if size > APART && !matches!(*lock(&self.seen.phase), Phase::Open) {
                self.seen.set(Phase::Coming((done as f32 / size as f32 * 100.0).floor() / 100.0));
            }
        };
        talk(&conn, tx, rx, outgoing, visit, &self.seen, progress, heard).await;
        // The last that was said comes before why it is over.
        let _ = timeout(PARTING * 3, conn.closed()).await;
        ended(&conn, "the connection was lost".into())
    }

    /// Shows the host that this guest knows the password, and finds out whether they do. Fails with
    /// why they aren't the host, or with nothing where the connection ended.
    async fn introduce(&self, endpoint: &Endpoint, conn: &Connection) -> Result<(SendStream, RecvStream), Option<String>> {
        let (mut tx, mut rx) = conn.open_bi().await.map_err(|_| None)?;
        let (guest, host) = identities(endpoint.id(), self.host);
        let (spake, mine) = Spake2::<Ed25519Group>::start_a(&self.password, &guest, &host);
        send(&mut tx, &Hello { version: version(), fingerprint: fingerprint().into(), spake: mine }).await.map_err(|_| None)?;
        let theirs: Vec<u8> = receive(&mut rx, SMALL, |_, _| {}).await.ok().flatten().ok_or(None)?;
        let key = spake.finish(&theirs).map_err(|e| Some(e.to_string()))?;
        send(&mut tx, &proof(&key, "guest")).await.map_err(|_| None)?;
        let shown: [u8; 32] = receive(&mut rx, SMALL, |_, _| {}).await.ok().flatten().ok_or(None)?;
        if shown != proof(&key, "host") {
            return Err(Some("Whoever answers to this code doesn't know the password: they aren't the host".into()));
        }
        send(&mut tx, &self.who).await.map_err(|_| None)?;
        Ok((tx, rx))
    }
}
