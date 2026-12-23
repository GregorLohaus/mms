//! The server as agents meet it: over HTTP, at a port that is free.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use super::agents::Agent;
use super::server::{Address, Found, Server, Setup, Shown, State, listed, new_key};
use super::tool::{Action, Answer, Effect, Kind, Param, Tool};

const NEWEST: &str = "2026-07-28";

/// What came back for a request.
pub struct Said {
    pub status: u16,
    /// In small letters.
    pub headers: String,
    pub body: String,
}

impl Said {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("{e}: {} {}", self.status, self.body))
    }
}

/// Sends a request to the server at `address` as it is given: a header given here comes instead of
/// the one there would be.
pub fn send(address: &Address, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Said {
    let mut request = format!("{method} {path} HTTP/1.1\r\n");
    let host = format!("127.0.0.1:{}", address.port);
    let length = body.len().to_string();
    let usual = [("Host", host.as_str()), ("Connection", "close"), ("Content-Type", "application/json"), ("Accept", "application/json, text/event-stream"), ("Content-Length", &length)];
    for (name, value) in usual.iter().filter(|(name, _)| !headers.iter().any(|(n, _)| n == name)).chain(headers) {
        request += &format!("{name}: {value}\r\n");
    }
    let mut stream = TcpStream::connect(("127.0.0.1", address.port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    stream.write_all(format!("{request}\r\n{body}").as_bytes()).unwrap();
    let mut said = Vec::new();
    stream.read_to_end(&mut said).unwrap();
    let said = String::from_utf8(said).unwrap();
    let (head, body) = said.split_once("\r\n\r\n").unwrap();
    Said { status: head.split(' ').nth(1).unwrap().parse().unwrap(), headers: head.to_lowercase(), body: body.into() }
}

fn path(address: &Address) -> String {
    address.url().split_once(&format!(":{}", address.port)).unwrap().1.to_string()
}

/// A request as an agent that speaks the newest version sends it. `more` headers come instead of
/// those it has to have.
pub fn ask(address: &Address, method: &str, mut params: Value, more: &[(&str, &str)]) -> Said {
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion": NEWEST,
        "io.modelcontextprotocol/clientInfo": { "name": "tester", "version": "1" },
        "io.modelcontextprotocol/clientCapabilities": {},
    });
    let name = params["name"].as_str().unwrap_or_default().to_string();
    let mut headers = vec![("MCP-Protocol-Version", NEWEST), ("Mcp-Method", method)];
    if !name.is_empty() {
        headers.push(("Mcp-Name", &name));
    }
    headers.retain(|(name, _)| !more.iter().any(|(n, _)| n == name));
    headers.extend(more);
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    send(address, "POST", &path(address), &headers, &body.to_string())
}

/// Calls a tool, and gives the result.
pub fn call(address: &Address, tool: &str, arguments: Value) -> Value {
    let said = ask(address, "tools/call", json!({ "name": tool, "arguments": arguments }), &[]);
    assert_eq!(said.status, 200, "{}", said.body);
    said.json()["result"].clone()
}

/// A request as those that shook hands first send it.
fn ask_old(address: &Address, body: Value) -> Said {
    send(address, "POST", &path(address), &[("MCP-Protocol-Version", "2025-06-18"), ("User-Agent", "old-agent/2.0 (test)")], &body.to_string())
}

static TOOLS: &[&Tool<()>] = &[
    &Tool {
        name: "clips",
        title: "Clips",
        about: "Works on clips.",
        open: false,
        actions: &[Action { name: "add", about: "adds one", takes: &[Param::new("beat", Kind::from_zero("beats"), "Where").needed()], effect: Effect::Changes, run: () }],
    },
    &Tool { name: "screenshot", title: "Screenshot", about: "Gives a picture.", open: false, actions: &[Action { name: "", about: "", takes: &[], effect: Effect::Reads, run: () }] },
];

fn start(port: Option<u16>, key: &str) -> (Server, Shown) {
    let shown = Shown::default();
    let setup = Setup { port, key: key.into(), tools: listed(TOOLS), about: "A studio.".into() };
    (Server::start(setup, shown.clone(), std::sync::Arc::new(|| {})), shown)
}

/// Where a server is once `right` goes for how it found its port.
pub fn found(shown: &Shown, right: impl Fn(Found) -> bool) -> (Address, Found) {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        match shown.get().state.clone() {
            State::On(address, found) if right(found) => return (address, found),
            State::Failed(why) => panic!("{why}"),
            _ => {}
        }
        assert!(Instant::now() < until, "the server isn't there");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn started() -> (Server, Shown, Address) {
    let (server, shown) = start(None, &new_key());
    let (address, found) = found(&shown, |_| true);
    assert_eq!(found, Found::Right);
    (server, shown, address)
}

#[test]
fn an_agent_of_the_newest_version_asks_without_a_handshake() {
    let (_server, shown, address) = started();
    let said = ask(&address, "server/discover", json!({}), &[]).json()["result"].clone();
    assert!(said["supportedVersions"].as_array().unwrap().contains(&NEWEST.into()), "{said}");
    assert_eq!(said["instructions"], "A studio.");
    assert!(said["capabilities"]["tools"].is_object());

    let listed = ask(&address, "tools/list", json!({}), &[]);
    assert!(listed.headers.contains("content-type: application/json"), "{}", listed.headers);
    let listed = listed.json()["result"].clone();
    assert_eq!((&listed["resultType"], &listed["cacheScope"]), (&json!("complete"), &json!("private")));
    assert!(listed["ttlMs"].as_u64().unwrap() > 0);
    let clips = &listed["tools"][0];
    assert_eq!((&clips["name"], &clips["title"]), (&json!("clips"), &json!("Clips")));
    assert_eq!(clips["inputSchema"]["required"], json!(["action", "beat"]));
    assert_eq!(clips["annotations"], json!({ "title": "Clips", "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false }));
    assert_eq!(listed["tools"][1]["annotations"]["readOnlyHint"], true);
    assert_eq!(shown.get().seen[0].0, "tester");
}

#[test]
fn an_older_agent_shakes_hands_and_is_known_by_its_name_from_then_on() {
    let (_server, shown, address) = started();
    let hello = json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "old", "version": "2" } } });
    let said = send(&address, "POST", &path(&address), &[("User-Agent", "old-agent/2.0 (test)")], &hello.to_string());
    assert!(!said.headers.contains("mcp-session-id"), "it has no session that a restart could end");
    let said = said.json()["result"].clone();
    assert_eq!((&said["protocolVersion"], &said["serverInfo"]["name"]), (&json!("2025-06-18"), &json!("mms")));

    let ready = ask_old(&address, json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
    assert_eq!((ready.status, ready.body.as_str()), (202, ""));
    let listed = ask_old(&address, json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).json();
    assert_eq!(listed["result"]["tools"].as_array().unwrap().len(), 2);
    assert!(listed["result"]["resultType"].is_null(), "that version doesn't have it");
    let seen: Vec<String> = shown.get().seen.iter().map(|s| s.0.clone()).collect();
    assert_eq!(seen, ["old"]);
}

#[test]
fn what_is_asked_wrongly_is_answered_as_the_protocol_has_it() {
    let (_server, _, address) = started();
    let error = |said: Said| (said.status, said.json()["error"]["code"].as_i64().unwrap());
    let other = ask(&address, "tools/list", json!({}), &[("Mcp-Method", "tools/call")]);
    assert_eq!(error(other), (400, -32020), "the header says something else than the body");
    let unknown = ask(&address, "tools/dance", json!({}), &[]);
    assert_eq!(error(unknown), (404, -32601));
    let future = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": { "_meta": { "io.modelcontextprotocol/protocolVersion": "2099-01-01", "io.modelcontextprotocol/clientCapabilities": {} } } });
    let headers = [("MCP-Protocol-Version", "2099-01-01"), ("Mcp-Method", "tools/list")];
    let said = send(&address, "POST", &path(&address), &headers, &future.to_string());
    assert!(said.json()["error"]["data"]["supported"].as_array().unwrap().contains(&NEWEST.into()), "{}", said.body);
    assert_eq!(error(said), (400, -32022));
    assert_eq!(send(&address, "POST", &path(&address), &[], "{").status / 100, 4);
    for method in ["GET", "DELETE"] {
        assert_eq!(send(&address, method, &path(&address), &[], "").status, 405);
    }
    let missing = ask(&address, "tools/call", json!({ "name": "dance", "arguments": {} }), &[]);
    assert_eq!(missing.json()["error"]["code"], -32602);
}

#[test]
fn only_those_with_the_key_get_in_and_no_web_page() {
    let (server, shown, address) = started();
    assert!(address.key.len() == 32 && address.key != new_key());
    let list = |to: &str, headers: &[(&str, &str)]| {
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
        send(&address, "POST", to, headers, &body.to_string())
    };
    for wrong in ["/", "/mcp", "/mcp/", "/mcp/00000000000000000000000000000000"] {
        let said = list(wrong, &[]);
        assert_eq!(said.status, 404, "{wrong}");
        assert!(!said.headers.contains(&address.key) && !said.body.contains(&address.key));
    }
    let right = path(&address);
    assert_eq!(list(&right, &[]).status, 200);
    // A name that a web page had point here.
    assert_eq!(list(&right, &[("Host", "evil.example")]).status, 403);
    assert_eq!(list(&right, &[("Host", &format!("evil.example:{}", address.port))]).status, 403);
    for origin in ["https://evil.example", "http://localhost:3000", "null"] {
        assert_eq!(list(&right, &[("Origin", origin)]).status, 403, "{origin}");
    }
    assert!(server.calls().is_empty());
    assert_eq!(shown.get().seen.len(), 1);
    // It is there for this computer only.
    assert!(address.url().starts_with("http://127.0.0.1:"));
}

#[test]
fn a_call_goes_to_the_app_and_its_answer_back() {
    let (server, _, address) = started();
    let app = std::thread::spawn(move || {
        let mut given = Vec::new();
        for answer in [Ok(json!({ "clip": 7 }).into()), Err("no clip 7".into()), Ok(Answer { value: json!({ "shows": [0, 0, 2, 2] }), picture: Some(vec![1, 2, 3]) })] {
            let call = server.wait().unwrap();
            assert!(call.wanted());
            given.push((call.tool.clone(), Value::Object(call.given.clone()), call.by.clone()));
            call.answer(answer);
        }
        // The server stays until the last answer is there.
        (server, given)
    });
    let made = call(&address, "clips", json!({ "action": "add", "beat": 4 }));
    assert_eq!((&made["structuredContent"], &made["isError"]), (&json!({ "clip": 7 }), &json!(false)));
    assert_eq!(serde_json::from_str::<Value>(made["content"][0]["text"].as_str().unwrap()).unwrap(), json!({ "clip": 7 }), "for agents that read only text");

    let failed = call(&address, "clips", json!({}));
    assert_eq!((&failed["isError"], &failed["content"][0]["text"]), (&json!(true), &json!("no clip 7")));

    let picture = call(&address, "screenshot", json!({}));
    assert_eq!(picture["content"][1], json!({ "type": "image", "data": "AQID", "mimeType": "image/png" }));

    let (_server, given) = app.join().unwrap();
    assert_eq!(given[0], ("clips".into(), json!({ "action": "add", "beat": 4 }), "tester".into()));
}

#[test]
fn the_port_stays_the_one_agents_were_told() {
    let key = new_key();
    let (first, shown) = start(None, &key);
    let (address, _) = found(&shown, |_| true);
    assert!((20_000..32_000).contains(&address.port));
    drop(first);
    assert!(TcpStream::connect(("127.0.0.1", address.port)).is_err(), "a server that is dropped is gone");
    let (_again, shown) = start(Some(address.port), &key);
    assert_eq!(found(&shown, |_| true), (address, Found::Right));
}

#[test]
fn a_port_another_program_has_is_left_to_it() {
    // One that says nothing, and one that listens on every address of the computer.
    for everywhere in [false, true] {
        let other = std::net::TcpListener::bind((if everywhere { "0.0.0.0" } else { "127.0.0.1" }, 0)).unwrap();
        let taken = other.local_addr().unwrap().port();
        let (_server, shown) = start(Some(taken), &new_key());
        let (address, how) = found(&shown, |_| true);
        assert_eq!(how, Found::Moved);
        assert_ne!(address.port, taken);
        assert_eq!(ask(&address, "tools/list", json!({}), &[]).status, 200);
    }
    // Someone else's mms is another program too.
    let (_theirs, _, theirs) = started();
    let (_server, shown) = start(Some(theirs.port), &new_key());
    assert_eq!(found(&shown, |_| true).1, Found::Moved);
}

#[test]
fn a_second_mms_steps_aside_until_the_first_is_closed() {
    let key = new_key();
    let (first, shown) = start(None, &key);
    let (told, _) = found(&shown, |_| true);
    let (_second, shown) = start(Some(told.port), &key);
    let (aside, how) = found(&shown, |_| true);
    assert_eq!(how, Found::Aside);
    assert_ne!(aside.port, told.port);
    drop(first);
    let (now, _) = found(&shown, |found| found == Found::Right);
    assert_eq!(now, told);
    for address in [&told, &aside] {
        assert_eq!(ask(address, "tools/list", json!({}), &[]).status, 200, "both do then");
    }
}

#[test]
fn every_agent_has_a_command_with_the_address() {
    let url = Address { port: 23456, key: "k".into() }.url();
    assert_eq!(url, "http://127.0.0.1:23456/mcp/k");
    for agent in Agent::ALL {
        for again in [false, true] {
            let command = agent.command(&url, again);
            assert!(command.ends_with(&url), "{command}");
            assert!(command.contains(" mcp add ") && command.contains(" mms "), "{command}");
        }
        assert!(!agent.label().is_empty() && !agent.note().is_empty());
    }
    assert_eq!(Agent::Claude.command("U", false), "claude mcp add --transport http --scope user mms U");
    assert_eq!(Agent::Claude.command("U", true), "claude mcp remove --scope user mms; claude mcp add --transport http --scope user mms U");
}

/// Whoever stops waiting for an answer doesn't have it happen later.
#[test]
fn a_call_that_was_given_up_on_is_not_wanted() {
    let (server, _, address) = started();
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "screenshot", "arguments": Map::new() } }).to_string();
    let mut stream = TcpStream::connect(("127.0.0.1", address.port)).unwrap();
    let request = format!("POST {} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\n\r\n{body}", path(&address), body.len());
    stream.write_all(request.as_bytes()).unwrap();
    let call = server.wait().unwrap();
    assert!(call.wanted());
    drop(stream);
    let until = Instant::now() + Duration::from_secs(10);
    while call.wanted() {
        assert!(Instant::now() < until, "it is still wanted");
        std::thread::sleep(Duration::from_millis(10));
    }
}
