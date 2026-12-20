//! What two mms say to one another, and how it goes over a stream.

use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_bytes::ByteBuf;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::{Cursor, Person};
use crate::changes::Op;
use crate::file::xml::Element;

/// The most a message takes before someone has shown they know the password, and after: a project
/// with the states of its plugins goes as one.
pub const SMALL: usize = 4 << 10;
pub const LARGE: usize = 1 << 30;
/// Messages above this go on a stream of their own, so changes don't wait for them.
pub const APART: usize = 64 << 10;
/// Shorter ones aren't worth compressing.
const WORTH_IT: usize = 256;

/// A plugin's own state, as the plugin gave it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub device: u64,
    /// Counts up for each device: one that comes after a later one is old.
    pub number: u64,
    pub state: ByteBuf,
}

/// What went wrong for someone, for the host's report box: what it has on the host's own, from
/// their mms.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub message: String,
    /// The report as their mms wrote it: what was done last, and the state it was in.
    pub text: String,
    /// Their project's file without its media, or why there is none.
    pub project: Result<ByteBuf, String>,
    /// A picture of their window, as a PNG.
    pub window: Option<ByteBuf>,
    /// Those of parts of it that the message speaks of by their numbers.
    pub shots: Vec<(u32, ByteBuf)>,
}

/// What a person's mms tells the room.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Said {
    /// What was done, and what the steps of the history that did it are called.
    Change { ops: Vec<Op>, label: String },
    State(State),
    /// It lacks the files of these media.
    Want(Vec<String>),
    /// Where they are now.
    Cursor(Cursor),
    Report(Box<Report>),
    /// The host alone: someone is to leave.
    Remove(u8),
    /// The host alone: whether someone's report was taken, or why not.
    Reported { seat: u8, result: Result<(), String> },
    /// The host alone: something to show someone until they close it.
    Tell { seat: u8, title: String, text: String },
}

/// The project for someone who has come in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Welcome {
    pub seat: u8,
    /// The project's name.
    pub project: String,
    pub doc: Element,
    /// Every id given so far is below it.
    pub next_id: u64,
    pub states: Vec<State>,
    /// The host takes reports of what went wrong.
    pub reports: bool,
}

/// What the room tells a person's mms.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Told {
    Welcome(Box<Welcome>),
    /// Someone else changed the project, by the steps `label` names.
    Change { by: u8, ops: Vec<Op>, label: String },
    /// Its own oldest change on the way went in, with what was put right after it.
    Taken(Vec<Op>),
    /// That change wasn't taken, and why.
    Refused(String),
    State(State),
    People(Vec<Person>),
    /// Where someone else is now.
    Cursor { seat: u8, cursor: Cursor },
    /// The room wants the files of these media, if it has them.
    Want(Vec<String>),
    Reported(Result<(), String>),
    Notice { title: String, text: String },
}

/// How a stream for one thing starts: a file's bytes follow, or a message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Head {
    File { id: String, name: String, size: u64 },
    Message,
}

/// A message as it is sent: its length, then itself, compressed where the length says so.
pub fn packed(message: &impl Serialize) -> Result<Vec<u8>, String> {
    let plain = bincode::serialize(message).map_err(|e| e.to_string())?;
    let mut compressed = false;
    let mut body = plain;
    if body.len() >= WORTH_IT {
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(&body).map_err(|e| e.to_string())?;
        let smaller = encoder.finish().map_err(|e| e.to_string())?;
        if smaller.len() < body.len() {
            (body, compressed) = (smaller, true);
        }
    }
    if body.len() > LARGE {
        return Err("too much for one message".into());
    }
    let length = (body.len() as u32) << 1 | compressed as u32;
    let mut out = Vec::with_capacity(body.len() + 4);
    out.extend(length.to_le_bytes());
    out.append(&mut body);
    Ok(out)
}

pub async fn send(to: &mut (impl AsyncWrite + Unpin), message: &impl Serialize) -> Result<(), String> {
    to.write_all(&packed(message)?).await.map_err(|e| e.to_string())
}

/// Reads a message of up to `most` bytes, telling `progress` how much of how much has come. None
/// where the stream ends.
pub async fn receive<T: DeserializeOwned>(from: &mut (impl AsyncRead + Unpin), most: usize, progress: impl Fn(usize, usize)) -> Result<Option<T>, String> {
    let mut length = [0; 4];
    match from.read_exact(&mut length).await {
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        read => read.map_err(|e| e.to_string())?,
    };
    let length = u32::from_le_bytes(length);
    let (size, compressed) = ((length >> 1) as usize, length & 1 == 1);
    if size > most {
        return Err("a message too long to be one".into());
    }
    // As it comes: what it says of its length isn't believed before.
    let mut body = Vec::new();
    let mut part = vec![0; 64 << 10];
    while body.len() < size {
        let room = part.len().min(size - body.len());
        let n = from.read(&mut part[..room]).await.map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("the connection ended inside a message".into());
        }
        body.extend_from_slice(&part[..n]);
        progress(body.len(), size);
    }
    if compressed {
        let mut plain = Vec::new();
        DeflateDecoder::new(body.as_slice()).take(most as u64 + 1).read_to_end(&mut plain).map_err(|e| e.to_string())?;
        if plain.len() > most {
            return Err("a message too long to be one".into());
        }
        body = plain;
    }
    bincode::deserialize(&body).map(Some).map_err(|e| e.to_string())
}
