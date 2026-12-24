//! The server agents talk to: the Model Context Protocol over HTTP, for this computer only.
//!
//! `rmcp`, the protocol's own implementation for Rust, does the talking, for agents that speak its
//! newest version (each request on its own) and for those that still shake hands first. Neither kind
//! has a session here: what an agent asks next is answered also when mms was started again since.
//!
//! Whoever is on this computer can reach a port, and so can a web page in its browser. So the server
//! listens on 127.0.0.1 alone, answers no request that a web page made or that was sent to another
//! name (DNS rebinding), and none without the key that is part of its address.
//!
//! An agent is told the address once. So the port is a free one the first time and the same from then
//! on, unless something else has taken it.

use std::collections::HashMap;
use std::convert::Infallible;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::{HeaderValue, SERVER, USER_AGENT};
use hyper::{Request, Response, StatusCode};
use rmcp::model::{
    CacheScope, CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation, InitializeRequestParams, InitializeResult, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
    ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;

use super::tool::{Answer, Tool};
use crate::plugin::Waker;

/// How long the app has for an answer. It may be waiting for the user, in a system dialog.
const PATIENCE: Duration = Duration::from_secs(30);
/// How long an agent may go by the list of tools it has, which a newer mms may have others in.
const LISTED: Duration = Duration::from_secs(300);
/// How long whoever has a port has to say who they are.
const KNOCK: Duration = Duration::from_millis(300);
/// Where the port is looked for: above the well-known ones, and below those that systems give to
/// whatever asks for any, which would have it when mms starts next.
const PORTS: std::ops::Range<u16> = 20_000..32_000;
const TRIES: u32 = 200;
/// How often the port agents were told is tried again while another mms has it.
const AGAIN: Duration = Duration::from_secs(2);

/// An agent's call of a tool, for the app to answer.
pub struct Call {
    pub tool: String,
    pub given: Map<String, Value>,
    /// Who calls.
    pub by: String,
    reply: oneshot::Sender<Result<Answer, String>>,
}

impl Call {
    /// Whether someone still waits for the answer: what was given up on is not to happen later.
    pub fn wanted(&self) -> bool {
        !self.reply.is_closed()
    }

    pub fn answer(self, answer: Result<Answer, String>) {
        let _ = self.reply.send(answer);
    }
}

/// Where agents find mms.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Address {
    pub port: u16,
    /// Known to those who were given the address only.
    pub key: String,
}

impl Address {
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}{}", self.port, self.path())
    }

    fn path(&self) -> String {
        format!("/mcp/{}", self.key)
    }
}

/// How the port that was found stands to the one agents were told.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Found {
    /// It is that one, or none was told yet.
    Right,
    /// Another program has that one: this is the port from now on, and agents have to be told.
    Moved,
    /// Another mms has it, with the same settings. This is a port for as long as this one is open.
    Aside,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub enum State {
    #[default]
    Off,
    Starting,
    On(Address, Found),
    Failed(String),
}

/// How it goes, for the settings to show.
#[derive(Default)]
pub struct Status {
    pub state: State,
    /// The agents that were here since mms started, and when each was last.
    pub seen: Vec<(String, Instant)>,
}

#[cfg(feature = "report")]
impl Status {
    /// Where agents reach this mms, if they do.
    pub fn url(&self) -> Option<String> {
        match &self.state {
            State::On(at, _) => Some(at.url()),
            _ => None,
        }
    }
}

/// The server's `Status`, shared with it.
#[derive(Clone, Default)]
pub struct Shown(Arc<Mutex<Status>>);

impl Shown {
    pub fn get(&self) -> MutexGuard<'_, Status> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A key nobody guesses.
pub fn new_key() -> String {
    iroh::SecretKey::generate().to_bytes()[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// What the server says of itself to whoever comes, which tells another mms with the same settings
/// from other programs and gives the key to nobody.
fn mark(key: &str) -> String {
    format!("mms/{} ({})", env!("CARGO_PKG_VERSION"), Sha256::digest(key).iter().take(8).map(|b| format!("{b:02x}")).collect::<String>())
}

/// Whether something listens at `port`. The first bytes of what it says to a request without the key,
/// if it does.
fn knock(port: u16) -> Option<String> {
    let mut stream = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), KNOCK).ok()?;
    let _ = stream.set_read_timeout(Some(KNOCK));
    let _ = stream.write_all(format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes());
    let mut said = Vec::new();
    let _ = stream.take(1024).read_to_end(&mut said);
    Some(String::from_utf8_lossy(&said).into_owned())
}

/// Listens at `port`, or gives what whoever has it says. Asks there first: where a program listens on
/// every address of the computer, macOS lets another have the same port on one of them.
fn listen(port: u16) -> Result<TcpListener, String> {
    match knock(port) {
        Some(said) => Err(said),
        None => TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(|_| String::new()),
    }
}

/// Listens at the port agents were told, or else at a free one.
fn find(told: Option<u16>, key: &str) -> Result<(TcpListener, u16, Found), String> {
    let found = match told.map(|port| (port, listen(port))) {
        Some((port, Ok(listener))) => return Ok((listener, port, Found::Right)),
        Some((_, Err(said))) if said.contains(&mark(key)) => Found::Aside,
        Some(_) => Found::Moved,
        None => Found::Right,
    };
    let random = iroh::SecretKey::generate().to_bytes();
    let start = u32::from(u16::from_le_bytes([random[0], random[1]]));
    let count = u32::from(PORTS.end - PORTS.start);
    // Far apart, as programs that take several take neighbours.
    (0..TRIES)
        .map(|i| PORTS.start + ((start + i * 367) % count) as u16)
        .find_map(|port| Some((listen(port).ok()?, port, found)))
        .ok_or_else(|| "No port on this computer could be opened".into())
}

/// The tools as the protocol lists them, always in the same order.
pub fn listed<R>(tools: &[&Tool<R>]) -> Vec<rmcp::model::Tool> {
    let listed = |tool: &&Tool<R>| {
        let hints = ToolAnnotations::with_title(tool.title).read_only(tool.reads_only()).destructive(tool.may_lose()).open_world(tool.open);
        rmcp::model::Tool::new(tool.name, tool.description(), tool.schema()).with_title(tool.title).with_annotations(hints)
    };
    tools.iter().map(listed).collect()
}

/// The server, for as long as this is kept.
pub struct Server {
    calls: Receiver<Call>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Server {
    /// Leaves with the port free, for the next to find.
    fn drop(&mut self) {
        self.stop = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What a server is started with.
pub struct Setup {
    /// The port agents were told.
    pub port: Option<u16>,
    pub key: String,
    pub tools: Vec<rmcp::model::Tool>,
    /// What an agent is told of mms as a whole.
    pub about: String,
}

impl Server {
    /// Starts on a thread of its own, as finding a port can take a moment. `shown` says when it is on.
    pub fn start(setup: Setup, shown: Shown, waker: Waker) -> Self {
        let (calls_tx, calls) = channel();
        let (stop_tx, stop) = oneshot::channel();
        shown.get().state = State::Starting;
        let failed = shown.clone();
        let thread = std::thread::Builder::new().name("mcp".into()).spawn(move || {
            if let Err(e) = serve(setup, &shown, &waker, calls_tx, stop) {
                shown.get().state = State::Failed(e);
                waker();
            }
        });
        let thread = thread.inspect_err(|e| failed.get().state = State::Failed(e.to_string())).ok();
        Self { calls, stop: Some(stop_tx), thread }
    }

    pub fn calls(&self) -> Vec<Call> {
        self.calls.try_iter().collect()
    }

    #[cfg(test)]
    pub fn wait(&self) -> Option<Call> {
        self.calls.recv_timeout(Duration::from_secs(10)).ok()
    }
}

/// Serves until `stop` is dropped.
fn serve(setup: Setup, shown: &Shown, waker: &Waker, calls: Sender<Call>, mut stop: oneshot::Receiver<()>) -> Result<(), String> {
    let (listener, port, found) = find(setup.port, &setup.key)?;
    let at = |port| Address { port, key: setup.key.clone() };
    let mms = Mms { tools: setup.tools.into(), about: setup.about.into(), calls, waker: waker.clone(), shown: shown.clone(), names: Default::default() };
    let config = StreamableHttpServerConfig::default().with_legacy_session_mode(false).with_json_response(true).enforce_origin_validation();
    let door = Door {
        service: StreamableHttpService::new(move || Ok(mms.clone()), Arc::new(NeverSessionManager::default()), config),
        path: at(port).path().into(),
        mark: HeaderValue::from_str(&mark(&setup.key)).map_err(|e| e.to_string())?,
    };
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    let told = |state| {
        shown.get().state = state;
        waker();
    };
    runtime.block_on(async {
        door.clone().open(listener)?;
        told(State::On(at(port), found));
        // The other mms may be on its way out, as when this one was started right after it.
        if let (Found::Aside, Some(port)) = (found, setup.port) {
            while tokio::time::timeout(AGAIN, &mut stop).await.is_err() {
                if let Ok(listener) = listen(port) {
                    door.open(listener)?;
                    told(State::On(at(port), Found::Right));
                    break;
                }
            }
        }
        if !stop.is_terminated() {
            let _ = stop.await;
        }
        Ok(())
    })
}

/// What lets those in who have the key.
#[derive(Clone)]
struct Door {
    service: StreamableHttpService<Mms, NeverSessionManager>,
    path: Arc<str>,
    mark: HeaderValue,
}

impl Door {
    /// Answers whoever comes to `listener`, for as long as the runtime lasts.
    fn open(self, listener: TcpListener) -> Result<(), String> {
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let listener = tokio::net::TcpListener::from_std(listener).map_err(|e| e.to_string())?;
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    // Too many files are open, say: it may be better in a moment.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                let door = self.clone();
                let answer = hyper::service::service_fn(move |request| {
                    let door = door.clone();
                    async move { Ok::<_, Infallible>(door.answer(request).await) }
                });
                tokio::spawn(hyper::server::conn::http1::Builder::new().serve_connection(hyper_util::rt::TokioIo::new(stream), answer));
            }
        });
        Ok(())
    }

    async fn answer(self, request: Request<Incoming>) -> Response<BoxBody<Bytes, Infallible>> {
        let mut response = if request.uri().path() == &*self.path { self.service.handle(request).await } else { nothing_here() };
        response.headers_mut().insert(SERVER, self.mark);
        response
    }
}

/// For those without the key, who learn no more than that.
fn nothing_here() -> Response<BoxBody<Bytes, Infallible>> {
    let mut response = Response::new(Full::new(Bytes::from_static(b"Not found: the address in mms's settings, under Agents, has a key at its end\n")).boxed());
    *response.status_mut() = StatusCode::NOT_FOUND;
    response
}

/// mms as the protocol sees it.
#[derive(Clone)]
struct Mms {
    tools: Arc<[rmcp::model::Tool]>,
    about: Arc<str>,
    calls: Sender<Call>,
    waker: Waker,
    shown: Shown,
    /// What the agents that shake hands called themselves then, by what their requests are sent with:
    /// they say it only once.
    names: Arc<Mutex<HashMap<String, String>>>,
}

impl Mms {
    /// Notes that an agent was here, and says which.
    fn seen(&self, context: &RequestContext<RoleServer>, hello: Option<&InitializeRequestParams>) -> String {
        let sent_with = context.extensions.get::<hyper::http::request::Parts>().and_then(|parts| parts.headers.get(USER_AGENT)?.to_str().ok()).unwrap_or_default().to_string();
        let mut names = self.names.lock().unwrap_or_else(|e| e.into_inner());
        let said = hello.map(|h| h.client_info.clone()).or_else(|| context.meta.client_info());
        let name = match said {
            Some(client) => {
                let name = client.title.filter(|t| !t.is_empty()).unwrap_or(client.name);
                names.insert(sent_with, name.clone());
                name
            }
            None => names.get(&sent_with).cloned().unwrap_or_else(|| sent_with.split(['/', ' ']).next().filter(|n| !n.is_empty()).unwrap_or("An agent").to_string()),
        };
        let mut status = self.shown.get();
        status.seen.retain(|(n, _)| *n != name);
        status.seen.insert(0, (name.clone(), Instant::now()));
        name
    }
}

impl ServerHandler for Mms {
    fn get_info(&self) -> ServerConfig {
        let mut mms = Implementation::new("mms", env!("CARGO_PKG_VERSION"));
        mms.title = Some("mms".into());
        mms.description = Some("A music studio with video, as it is open on this computer".into());
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_server_info(mms).with_instructions(&*self.about)
    }

    async fn initialize(&self, request: InitializeRequestParams, context: RequestContext<RoleServer>) -> Result<InitializeResult, ErrorData> {
        self.seen(&context, Some(&request));
        (self.waker)();
        let result = self.negotiate_initialize(&request);
        context.peer.set_peer_info(request);
        result
    }

    async fn list_tools(&self, _: Option<PaginatedRequestParams>, context: RequestContext<RoleServer>) -> Result<ListToolsResult, ErrorData> {
        self.seen(&context, None);
        (self.waker)();
        Ok(ListToolsResult::with_all_items(self.tools.to_vec()).with_ttl_ms(LISTED.as_millis() as u64).with_cache_scope(CacheScope::Private))
    }

    async fn call_tool(&self, request: CallToolRequestParams, context: RequestContext<RoleServer>) -> Result<CallToolResponse, ErrorData> {
        let by = self.seen(&context, None);
        if !self.tools.iter().any(|t| t.name == request.name) {
            return Err(ErrorData::invalid_params(format!("Unknown tool: {}", request.name), None));
        }
        let (reply, answer) = oneshot::channel();
        let call = Call { tool: request.name.into_owned(), given: request.arguments.unwrap_or_default(), by, reply };
        self.calls.send(call).map_err(|_| ErrorData::internal_error("mms is closing", None))?;
        (self.waker)();
        let answered = tokio::select! {
            answered = tokio::time::timeout(PATIENCE, answer) => answered,
            // The agent hung up, which takes the call back.
            _ = context.ct.cancelled() => return Err(ErrorData::internal_error("given up on", None)),
        };
        let answer = match answered {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err("mms closed before it was done".into()),
            Err(_) => Err(format!("mms didn't answer for {} seconds: it is busy, shows a system dialog, or its window is hidden. What was asked for may have been begun, so look before asking again", PATIENCE.as_secs())),
        };
        Ok(match answer {
            Ok(Answer { value, picture }) => {
                let mut result = CallToolResult::structured(value);
                result.content.extend(picture.map(|png| ContentBlock::image(STANDARD.encode(png), "image/png")));
                result
            }
            Err(why) => CallToolResult::error(vec![ContentBlock::text(why)]),
        }
        .into())
    }
}
