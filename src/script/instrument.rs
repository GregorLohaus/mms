//! What an Instrument Script says, as the device plays it: what one note goes through, which each note
//! played has to itself, and what is done to all of them after. Both are ways of a sound as an Audio
//! Script's is (`sound::Plan`), of the same parts and as late as those are. Read from what
//! `instrument.luau` writes.
//!
//! A note ends when nothing is heard of it any more, so what is heard of it has to die away: by its
//! `Amp`, or by itself, as what is struck or plucked does. One that never would is no script.

use serde::Deserialize;

use super::sound::{Ear, Node, Shape};
use super::value::{Knob, Value};
use super::sound;
use crate::audio::oversample::DELAY;
use crate::model::filter;

/// The most parts a note is made of, as there are as many of each as notes sound.
const MOST_PARTS: usize = 32;
/// Those of them that take the most: how many waves with all of their unisons, and how many are struck
/// or strings.
const MOST_WAVES: usize = 32;
const MOST_RINGING: usize = 6;
/// How many samples it reads at once, and of how many grains.
const MOST_READ: usize = 8;
const MOST_GRAINS: usize = 2;

#[derive(Clone, PartialEq, Debug)]
pub struct Plan {
    pub knobs: Vec<Knob>,
    pub voice: sound::Plan,
    pub after: Option<sound::Plan>,
    pub envelopes: Vec<Rises>,
    /// The samples it has slots for, and what is read of them.
    pub samples: Vec<Slot>,
    pub reads: Vec<Read>,
    /// The parts that play a sample whose own end is all there is to a note's: there may be a silence
    /// in it that is no end.
    pub bare: Vec<usize>,
    /// The envelopes a note is over with: those of its `Amp`s.
    pub ends: Vec<usize>,
    pub voices: usize,
    /// `poly::POLY`, `MONO` or `LEGATO`.
    pub play: usize,
    /// In milliseconds.
    pub glide: Value,
    /// Whether what a note goes through makes overtones the output has no room for, so that it runs
    /// faster than that and is brought down after.
    pub folds: bool,
}

/// A slot for a sample.
#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Slot {
    pub name: String,
    /// The knob that says which key it was recorded at, where it is played at a pitch.
    pub root: Option<usize>,
}

/// What a part of a note reads of a sample, that is made ready before it plays. Places are from 0, its
/// start, to 1, its end; `fade` is in milliseconds.
#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Read {
    pub slot: usize,
    pub to: f64,
    pub backwards: bool,
    pub looping: Looping,
    pub loop_from: f64,
    pub loop_to: f64,
    pub fade: f64,
}

#[derive(Clone, Copy, PartialEq, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Looping {
    None,
    Round,
    Back,
    /// Round while its note is held.
    Held,
}

/// An envelope: its times in milliseconds.
#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Rises {
    pub attack: Value,
    pub hold: Value,
    pub decay: Value,
    pub sustain: Value,
    pub release: Value,
    pub curve: Value,
    pub repeats: bool,
}

impl Rises {
    fn values(&self) -> [&Value; 6] {
        [&self.attack, &self.hold, &self.decay, &self.sustain, &self.release, &self.curve]
    }
}

/// Whether what each part gives dies away by itself, or once its note is let go.
fn dies(nodes: &[Node], reads: &[Read]) -> Vec<bool> {
    let mut dies = Vec::<bool>::with_capacity(nodes.len());
    for node in nodes {
        dies.push(match node {
            Node::Amp { .. } | Node::Struck { .. } => true,
            Node::Pluck { driven, .. } => driven.is_none_or(|d| dies.get(d).copied().unwrap_or(false)),
            // One of the two silent, so are both together.
            Node::Ring { of, with } => [of, with].iter().any(|i| dies.get(**i).copied().unwrap_or(false)),
            Node::Osc { .. } | Node::Noise | Node::Grains { .. } => false,
            Node::Sample { read, .. } => matches!(reads[*read].looping, Looping::None | Looping::Held),
            _ => node.takes().iter().all(|i| dies.get(*i).copied().unwrap_or(false)),
        });
    }
    dies
}

/// Which parts of `voice` play a sample that is heard past every `Amp`.
fn bare(voice: &sound::Plan) -> Vec<usize> {
    let (mut found, mut seen, mut next) = (Vec::new(), vec![false; voice.nodes.len()], vec![voice.plays]);
    while let Some(i) = next.pop() {
        if std::mem::replace(&mut seen[i], true) {
            continue;
        }
        match &voice.nodes[i] {
            Node::Amp { .. } => {}
            Node::Sample { .. } => found.push(i),
            node => next.extend(node.takes()),
        }
    }
    found
}

/// Whether what `node` does makes overtones of its own, or is a wave with more of them than there is
/// room for.
fn folds(node: &Node) -> bool {
    match node {
        Node::Osc { shape, fm, feedback, .. } => *shape != Shape::Sine || fm.is_some() || feedback.still() != Some(0.0),
        // Played faster than it was recorded, it may have more in it than there is room for.
        Node::Sample { pitch, speed, .. } | Node::Grains { pitch, speed, .. } => pitch.is_some() || speed.still().is_none_or(|s| s > 1.0),
        Node::Filter { filter: kind, .. } => *kind == filter::LADDER,
        Node::Ring { .. } | Node::Drive { .. } | Node::Fold { .. } => true,
        _ => false,
    }
}

/// Whether `node` is one a note has, or one of those only all of them together do.
fn of_note(node: &Node) -> bool {
    !matches!(node, Node::Input | Node::Sidechain | Node::Tone { .. } | Node::Delay { .. } | Node::Round { .. } | Node::Feedback { .. } | Node::Effect(_) | Node::Stereo { .. })
}

fn only_of_note(node: &Node) -> bool {
    matches!(node, Node::Noise | Node::Osc { .. } | Node::Struck { .. } | Node::Pluck { .. } | Node::Sample { .. } | Node::Grains { .. } | Node::Amp { .. } | Node::Drive { .. } | Node::Fold { .. })
}

impl Plan {
    pub fn read(text: &str) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct Raw {
            knobs: Vec<Knob>,
            nodes: Vec<Node>,
            ears: Vec<Ear>,
            turns: Vec<Value>,
            envelopes: Vec<Rises>,
            samples: Vec<Slot>,
            reads: Vec<Read>,
            voice: usize,
            after: Option<usize>,
            voices: usize,
            play: usize,
            glide: Value,
        }
        let Raw { knobs, nodes, ears, turns, envelopes, samples, reads, voice, after, voices, play, glide } = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let way = |plays: usize| sound::Plan::new(knobs.clone(), nodes.clone(), ears.clone(), turns.clone(), plays);
        let after = after.map(way).transpose()?;
        let voice = way(voice)?;
        let values = |plan: &sound::Plan| -> Vec<Value> {
            let turning = plan.parts().flat_map(|(i, _)| plan.moved[i].turns.iter().map(|t| plan.turns[*t].clone())).collect::<Vec<_>>();
            plan.parts().flat_map(|(_, n)| n.values().into_iter().cloned()).chain(turning).collect()
        };
        if !voice.parts().all(|(_, n)| of_note(n)) || voice.moved.iter().zip(&voice.used).any(|(m, used)| *used && !m.ears.is_empty()) {
            return Err("What is done to all the notes together, or follows them, is in after, not in voice".into());
        }
        if let Some(after) = &after
            && (after.parts().any(|(_, n)| only_of_note(n)) || values(after).iter().any(Value::of_note))
        {
            return Err("What after does is done to all the notes together, so it can't go by one of them: its pitch, its velocity, its envelopes".into());
        }
        if glide.of_note() || envelopes.iter().enumerate().any(|(i, e)| e.values().iter().any(|v| v.enveloped().any(|of| of >= i))) {
            return Err("How long something takes is a number, a knob or goes by the note's velocity or pitch".into());
        }
        if !dies(&voice.nodes, &reads)[voice.plays] {
            return Err("Its notes never end. Give what a note sounds like an envelope last: :amp { release = 200 }".into());
        }
        let (mut parts, mut waves, mut ringing, mut read, mut grains) = (0, 0, 0, 0, 0);
        for (_, node) in voice.parts() {
            parts += 1;
            match node {
                Node::Osc { unison, .. } => waves += unison,
                Node::Struck { .. } | Node::Pluck { .. } => ringing += 1,
                Node::Sample { .. } => read += 1,
                Node::Grains { .. } => (read, grains) = (read + 1, grains + 1),
                _ => {}
            }
        }
        for (there, most, what) in [(parts, MOST_PARTS, "parts"), (waves, MOST_WAVES, "waves with their unisons"), (ringing, MOST_RINGING, "strings and things struck"), (read, MOST_READ, "samples playing"), (grains, MOST_GRAINS, "clouds of grains")] {
            if there > most {
                return Err(format!("There is more in a note than a device plays: {there} {what}, {most} at the most. What can be is better done in after"));
            }
        }
        let ends = voice.parts().filter_map(|(_, n)| if let Node::Amp { envelope, .. } = n { Some(*envelope) } else { None }).collect();
        let folds = voice.parts().any(|(_, n)| folds(n));
        let bare = bare(&voice);
        Ok(Self { knobs, voice, after, envelopes, samples, reads, bare, ends, voices, play, glide, folds })
    }

    /// How late the notes are before what is done after, in samples.
    pub fn voices_late(&self) -> u32 {
        if self.folds { DELAY as u32 } else { 0 }
    }

    /// How late the device is at the rate `rate`, in samples.
    pub fn latency(&self, rate: f32) -> u32 {
        self.voices_late() + self.after.as_ref().map_or(0, |a| a.latency(rate))
    }

    /// Whether `next` is this with other numbers, so what plays this goes on with it.
    pub fn same(&self, next: &Plan) -> bool {
        let after = match (&self.after, &next.after) {
            (Some(a), Some(b)) => a.same(b),
            (a, b) => a.is_none() && b.is_none(),
        };
        after
            && self.voice.same(&next.voice)
            && (self.envelopes.len(), self.voice.turns.len(), self.voices, self.play, self.folds, &self.ends) == (next.envelopes.len(), next.voice.turns.len(), next.voices, next.play, next.folds, &next.ends)
    }
}
