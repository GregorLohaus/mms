//! What a script says, as the device plays it: the knobs it has and the parts its notes go through,
//! each after those it takes its notes from. Read from what `notes.luau` writes; everything the
//! audio thread needs is worked out here.

use serde::Deserialize;

use crate::audio::draw::Draw;
use super::value::{Knob, Span, Value};
use crate::model::{arp, scale};

/// The most parts a script has.
pub const MOST_PARTS: usize = 64;
/// How many steps a generator's picks go on for before they come again.
const PICKS: usize = 1 << 14;
/// The scale of a song without one, for notes made up from it: C major.
const WHITE_KEYS: u16 = 0b1010_1011_0101;
/// The velocity of a note where nothing says it.
pub const PLAIN: f64 = 0.8;

#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Plan {
    pub knobs: Vec<Knob>,
    pub nodes: Vec<Node>,
    /// The part whose notes come out.
    pub plays: usize,
}

/// A part a script's notes go through.
#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Node {
    /// What comes into the device.
    Input,
    Merge {
        of: Vec<usize>,
    },
    /// Something done to each note by itself.
    Each {
        of: usize,
        #[serde(flatten)]
        act: Act,
    },
    Arp {
        of: usize,
        order: String,
        rate: Span,
        octaves: Value,
        gate: Value,
        swing: Value,
        hold: bool,
    },
    Quantize {
        of: usize,
        grid: Span,
        amount: Value,
    },
    Echo {
        of: usize,
        every: Span,
        times: Value,
        fade: Value,
        transpose: f64,
    },
    Strum {
        of: usize,
        time: Value,
        down: bool,
    },
    Humanize {
        of: usize,
        timing: Value,
        velocity: Value,
        seed: f64,
    },
    Pattern(Pattern),
    Generate(Generate),
}

impl Node {
    /// The parts it takes its notes from.
    pub fn takes(&self) -> &[usize] {
        match self {
            Node::Input => &[],
            Node::Merge { of } => of,
            Node::Each { of, .. } | Node::Arp { of, .. } | Node::Quantize { of, .. } | Node::Echo { of, .. } | Node::Strum { of, .. } | Node::Humanize { of, .. } => std::slice::from_ref(of),
            // The keys held, which are the device's.
            Node::Pattern(p) if p.line.runs == Run::WhileHeld => &[0],
            Node::Generate(g) if g.line.runs == Run::WhileHeld => &[0],
            Node::Pattern(_) | Node::Generate(_) => &[],
        }
    }
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(tag = "act", content = "by", rename_all = "snake_case")]
pub enum Act {
    Where(Value),
    Transpose(i32),
    ScaleSteps(i32),
    Snap,
    /// Written in C in a scale of these notes, to be played in the song's.
    InSongKey(Vec<u8>),
    Harmonize(Vec<i32>),
    Velocity(Value),
    Length(Span),
    Delay(Span),
    Rhythm(Rhythm),
}

/// What each step of a rhythm does.
#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Rhythm {
    pub steps: Beats,
    pub step: Span,
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Beats(Vec<u8>);

impl Beats {
    /// How much louder a note on step `k` is than it would be, or None where it has none.
    pub fn on(&self, k: i64) -> Option<f64> {
        match self.0.get(k.rem_euclid(self.0.len().max(1) as i64) as usize) {
            Some(1) => Some(1.0),
            Some(2) => Some(1.3),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize)]
pub enum Run {
    WithSong,
    WhileHeld,
    Always,
}

/// What a pattern and a generator have in common: steps through time, and how their notes are.
#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Line {
    pub runs: Run,
    pub step: Span,
    pub root: Option<u8>,
    pub velocity: Option<Value>,
    pub gate: Value,
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Pattern {
    #[serde(flatten)]
    pub line: Line,
    pub steps: Vec<Step>,
}

#[derive(Clone, PartialEq, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Step {
    pub keys: Vec<u8>,
    pub hold: bool,
    pub velocity: Option<Value>,
    pub chance: Option<Value>,
    pub length: Option<Span>,
    pub slide: bool,
    pub strikes: u32,
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Generate {
    #[serde(flatten)]
    pub line: Line,
    pub notes: Keys,
    pick: Pick,
    furthest: i32,
    pub chance: Option<Value>,
    pub rhythm: Option<Beats>,
    pub seed: f64,
    pub repeats: Option<Span>,
    /// Which of its notes each step takes, worked out beforehand (`Plan::read`).
    #[serde(skip)]
    pub picks: Vec<u16>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize)]
enum Pick {
    Random,
    Up,
    Down,
    UpDown,
    Walk,
}

/// The notes a generator takes.
#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(untagged)]
pub enum Keys {
    List { keys: Vec<u8> },
    /// The song's scale from a note on, over so many octaves; the white keys where it has none.
    Song { song: u8, octaves: i32 },
}

impl Keys {
    fn count(&self) -> usize {
        match self {
            Keys::List { keys } => keys.len().max(1),
            Keys::Song { octaves, .. } => *octaves as usize * 7 + 1,
        }
    }

    /// The `pick`th of them, where the song's scale is `mask`.
    pub fn key(&self, pick: usize, mask: u16) -> Option<u8> {
        match self {
            Keys::List { keys } => keys.get(pick).copied(),
            Keys::Song { song, octaves } => {
                let mask = if mask == 0 { WHITE_KEYS } else { mask };
                let first = crate::audio::note_fx::snap_to_scale(*song, mask, 1)? as i32;
                // A scale has as many notes as it has: past the octaves asked for they start over.
                let size = mask.count_ones() as i32;
                let steps = pick as i32 % (octaves * size + 1);
                u8::try_from(scale::stepped(first, steps, mask)).ok().filter(|p| *p < 128)
            }
        }
    }
}

impl Generate {
    fn picks(&self) -> Vec<u16> {
        let (count, draw) = (self.notes.count() as i64, Draw::new(self.seed as u32));
        let mut at = draw.of(1).even() * count as f64;
        (0..PICKS as i64)
            .map(|k| {
                let one = draw.of(2).at(k as f64).even();
                let turn = (2 * count - 2).max(1);
                let pick = match self.pick {
                    Pick::Random => (one * count as f64) as i64,
                    Pick::Up => k % count,
                    Pick::Down => count - 1 - k % count,
                    Pick::UpDown => (count - 1) - (count - 1 - k % turn).abs(),
                    Pick::Walk => {
                        // On to one that isn't the same, back in from the ends.
                        let far = (one * 2.0 * self.furthest as f64).floor() as i64 - self.furthest as i64;
                        let to = at as i64 + if far >= 0 { far + 1 } else { far };
                        let to = if to < 0 { -to } else if to >= count { 2 * count - 2 - to } else { to };
                        at = to.clamp(0, count - 1) as f64;
                        at as i64
                    }
                };
                pick.clamp(0, count - 1) as u16
            })
            .collect()
    }

    /// Which note step `k` takes.
    pub fn pick(&self, k: i64) -> usize {
        self.picks[k.rem_euclid(PICKS as i64) as usize] as usize
    }
}

/// The index of an arpeggio's order among `arp::PATTERNS`.
pub fn order(name: &str) -> usize {
    match name {
        "Down" => arp::DOWN,
        "UpDown" => arp::UP_DOWN,
        "DownUp" => arp::DOWN_UP,
        "Converge" => arp::CONVERGE,
        "Diverge" => arp::DIVERGE,
        "AsPlayed" => arp::AS_PLAYED,
        "Random" => arp::RANDOM,
        "Shuffle" => arp::SHUFFLE,
        "Chord" => arp::CHORD,
        _ => arp::UP,
    }
}

impl Plan {
    /// Lets notes through as they are.
    pub fn nothing() -> Self {
        Self { knobs: Vec::new(), nodes: vec![Node::Input], plays: 0 }
    }

    /// What `text`, which the prelude wrote, says.
    pub fn read(text: &str) -> Result<Self, String> {
        let mut plan: Plan = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let count = plan.nodes.len();
        let in_order = plan.nodes.iter().enumerate().all(|(i, n)| n.takes().iter().all(|from| *from < i));
        let merged: usize = plan.nodes.iter().map(|n| if let Node::Merge { of } = n { of.len() } else { 0 }).sum();
        if merged > MOST_PARTS {
            return Err(format!("There is more to merge than the device plays: {MOST_PARTS} at the most"));
        }
        if count > MOST_PARTS || plan.plays >= count || !in_order || plan.nodes[0] != Node::Input {
            return Err("its parts don't fit together".into());
        }
        for node in &mut plan.nodes {
            if let Node::Generate(g) = node {
                g.picks = g.picks();
            }
        }
        Ok(plan)
    }
}
