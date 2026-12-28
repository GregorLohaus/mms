//! A project edited by several people at once, each in an mms of their own.
//!
//! One of them hosts it. Their mms keeps the `Room`: the project as everyone has it, which every
//! change goes through, so all are made in one order. Each person's mms, the host's own too, has a
//! `Copy` of it: what is done here shows at once and goes to the room; what others do comes from
//! there and goes under what the room hasn't got yet. Changes are those of the undo history
//! (`crate::changes`), which name what they are about by its id. Where each one's mouse and playhead
//! are goes to the others too (`Cursor`), without being kept anywhere.
//!
//! The others reach the host by a code and a password, from any network and with nothing to set up
//! on a router (`net`). Media files and the states of plugins go along.

mod copy;
mod cursor;
mod net;
mod room;
#[cfg(test)]
mod tests;
mod wire;

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::changes::Op;
use crate::file::xml::Element;

pub use copy::Copy;
pub use cursor::{Cursor, On, Spot};
pub use net::{Event, Hosting, Line, Phase, Route, Transfer, Who, finish, host_over, join};
#[cfg(test)]
pub use net::join_over;
pub use room::states_of;
pub use wire::{Report, Said, State, Told, Welcome};

/// How many can be in a room, the host among them: the first seat is the room's own, for what it
/// puts right.
pub const PLACES: usize = crate::model::ids::SEATS as usize - 1;

/// The host's seat.
pub const HOST: u8 = 1;

/// Someone in a room.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Person {
    pub seat: u8,
    pub name: String,
    /// What they run mms on.
    pub system: String,
    /// How the host is connected to them; None for the host, and until it is known.
    pub way: Option<Way>,
}

/// How two computers are connected.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Way {
    /// Through a relay, where they can't reach one another.
    pub relay: bool,
    /// How long it takes there and back, in milliseconds.
    pub ms: u32,
}

impl std::fmt::Display for Way {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}, {} ms", if self.relay { "relayed" } else { "direct" }, self.ms)
    }
}

/// What each person has for themselves: it goes along with what is new, and isn't passed on when it
/// changes. Without `attr`, whether that goes for everything of a kind.
pub fn personal(kind: &str, attr: Option<&str>) -> bool {
    private(kind, attr)
        || match attr {
            Some(attr) => matches!(
                (kind, attr),
                ("project", "loopStart" | "loopEnd")
                    | ("track" | "master", "height" | "automationOpen" | "ownProcess" | "collapsed")
                    | ("device", "folded" | "modulatorsFolded")
                    | ("clip" | "sample", "file")
            ),
            None => false,
        }
}

/// What is never sent: what is selected, what is heard alone or recorded into, and where on this
/// computer its plugins are.
fn private(kind: &str, attr: Option<&str>) -> bool {
    match attr {
        None => matches!(kind, "selection" | "settings"),
        Some(attr) => matches!((kind, attr), ("project", "nextId") | ("track" | "master", "solo" | "arm") | ("device", "pluginPath" | "state")),
    }
}

/// A project's XML, or a part of it, as others get it.
pub fn shared(mut el: Element) -> Element {
    let kind = std::mem::take(&mut el.name);
    el.attrs.retain(|(k, _)| !private(&kind, Some(k)));
    el.children = el.children.into_iter().filter(|c| !private(&c.name, None)).map(shared).collect();
    Element { name: kind, ..el }
}

/// `ops` as they go to others, and as they are taken from them: only what is in the project, and
/// nothing that is each person's own.
pub fn shareable(ops: Vec<Op>) -> Vec<Op> {
    let goes = |op: &Op| {
        let own = match op {
            Op::Set { key, .. } => personal(op.kind(), Some(key)),
            _ => private(op.kind(), None),
        };
        !own && op.path().first().is_some_and(|key| key == "project")
    };
    ops.into_iter()
        .filter(goes)
        .map(|op| match op {
            Op::Insert { path, key, place, element } => Op::Insert { path, key, place, element: shared(element) },
            // What goes is known where it goes: only what it is called is worth telling.
            Op::Remove { path, key, place, element } => {
                let attrs = element.attrs.into_iter().filter(|(k, _)| k == "type" || k == "name").collect();
                Op::Remove { path, key, place, element: Element { name: element.name, attrs, children: Vec::new() } }
            }
            op => op,
        })
        .collect()
}

/// Raised when what is sent between two mms, or what a project holds, changes.
const PROTOCOL: u32 = 5;

/// What has to be the same in two builds of mms for a project to be the same in both: how they
/// talk, and the built-in devices with their parameters.
pub fn fingerprint() -> &'static str {
    static MADE: OnceLock<String> = OnceLock::new();
    MADE.get_or_init(|| {
        let mut hash = Sha256::new();
        hash.update(PROTOCOL.to_le_bytes());
        for name in crate::model::DeviceKind::ALL.into_iter().flat_map(crate::model::Device::catalog) {
            hash.update(name.as_bytes());
            for p in crate::model::Device::create(name, crate::model::Uid(0)).iter().flat_map(|d| &d.params) {
                hash.update(format!("{} {} {} {} {:?} {:?}\n", p.name, p.min, p.max, p.default, p.curve, p.labels).as_bytes());
            }
        }
        hash.finalize()[..6].iter().map(|b| format!("{b:02x}")).collect()
    })
}

/// What a guest types to find the host: ten letters and digits, without those easily taken for
/// another. The host's address is made from it, so it needs nothing else.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Code(String);

const DIGITS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_LEN: usize = 10;

impl Code {
    pub fn random() -> Self {
        let random = iroh::SecretKey::generate().to_bytes();
        Self(random[..CODE_LEN].iter().map(|b| DIGITS[*b as usize % DIGITS.len()] as char).collect())
    }

    /// Reads one as it was typed, however it was spaced and whatever was taken for another.
    pub fn parse(text: &str) -> Option<Self> {
        let code = text
            .chars()
            .filter(|c| c.is_alphanumeric())
            .map(|c| match c.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                c => c,
            })
            .collect::<String>();
        (code.len() == CODE_LEN && code.bytes().all(|c| DIGITS.contains(&c))).then_some(Self(code))
    }

    /// The key of the host's end of the connection.
    fn key(&self) -> iroh::SecretKey {
        iroh::SecretKey::from_bytes(&Sha256::digest(format!("mms session {}", self.0)).into())
    }
}

impl std::fmt::Display for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}-{}", &self.0[..CODE_LEN / 2], &self.0[CODE_LEN / 2..])
    }
}
