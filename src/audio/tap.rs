//! Listening in on a track as it plays: what one of its devices, an output of one or the track itself
//! gives is copied out a slice at a time, for what takes it elsewhere: another track that has it for
//! its input, a device keyed by it. A track nothing listens to has no taps, and does nothing more.

use super::dsp::{Block, SLICE};
use super::render::ramp;
use crate::model::AudioSource;

/// Where on its track something is taken, by position in the snapshot.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum At {
    /// Before the track's devices.
    Before,
    /// Out of the device in a slot.
    Device(usize),
    /// Out of the chain on an output of the device in a slot.
    Output(usize, usize),
    /// Out of the track's devices.
    Track,
    /// Out of its fader.
    Fader,
}

pub struct Tap {
    pub source: AudioSource,
    pub at: At,
    /// What came out of there last, for those that take it: played after the track where that makes
    /// no loop.
    pub block: Block,
    /// After the fader: whether the track isn't muted, and the gains it goes at.
    pub open: bool,
    gains: [f32; 2],
}

impl Tap {
    pub fn new(source: AudioSource, at: At) -> Self {
        Self { source, at, block: Block::default(), open: true, gains: [0.0; 2] }
    }

    /// Goes on from where the same one was in the snapshot before.
    pub fn follow(&mut self, old: &mut Tap) {
        std::mem::swap(&mut self.block, &mut old.block);
        self.gains = old.gains;
    }
}

/// Which tap of which track something takes, by position in the snapshot.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct From {
    pub track: usize,
    pub tap: usize,
}

/// Before the track plays: what gives nothing this time (a device in a chain that is off) is silent.
pub fn begin(taps: &mut [Tap]) {
    taps.iter_mut().for_each(|t| t.block.clear());
}

/// Has the taps `at` a place take what comes out there.
pub fn give(taps: &mut [Tap], at: At, block: &Block) {
    for tap in taps.iter_mut().filter(|t| t.at == at) {
        tap.block.clone_from(block);
    }
}

/// Has those after the fader take what comes out of the devices, `out`, at its gains. A solo
/// elsewhere, which leaves the track out of the mix, isn't in them.
pub fn give_faded(taps: &mut [Tap], out: &Block, gains: [f32; 2], len: usize) {
    for tap in taps.iter_mut().filter(|t| t.at == At::Fader) {
        let target = if tap.open { gains } else { [0.0; 2] };
        let from = std::mem::replace(&mut tap.gains, target);
        for (ch, (out, into)) in [(&out.l, &mut tap.block.l), (&out.r, &mut tap.block.r)].into_iter().enumerate() {
            let gain = ramp(from[ch], target[ch], len);
            for (i, (x, y)) in out.iter().zip(into).take(len).enumerate() {
                *y = x * gain(i);
            }
        }
    }
}

/// How long the outputs of sound cards take at the most, in seconds, for what is kept to be there yet.
const SLOWEST: f32 = 0.5;

/// What an armed track takes of another, kept until it sounds. It is played ahead of that, by the
/// mix's latency and the output's, and is recorded as what comes from outside is: from where the
/// song was heard as recording began to where it was as it ended.
pub struct Kept {
    /// By the output frame each sounds at, round and round.
    frames: Vec<[f32; 2]>,
    /// The frame after the last one kept.
    next: u64,
}

impl Kept {
    /// For a mix `latency` samples late.
    pub fn new(latency: u32, sample_rate: f32) -> Self {
        let most = latency as usize + (sample_rate * SLOWEST) as usize + SLICE;
        Self { frames: vec![[0.0; 2]; most.next_power_of_two()], next: 0 }
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// Keeps what sounds from the output frame `at` on. Where that isn't right after what it had, as
    /// the mix has become later, there is silence between.
    pub fn put(&mut self, at: u64, block: &Block, len: usize) {
        let mask = self.frames.len() - 1;
        for missing in self.next.max((at + 1).saturating_sub(self.frames.len() as u64))..at {
            self.frames[missing as usize & mask] = [0.0; 2];
        }
        for i in 0..len {
            self.frames[(at as usize + i) & mask] = [block.l[i], block.r[i]];
        }
        self.next = at + len as u64;
    }

    pub fn get(&self, at: u64) -> [f32; 2] {
        let there = at < self.next && at + self.frames.len() as u64 >= self.next;
        if there { self.frames[at as usize & (self.frames.len() - 1)] } else { [0.0; 2] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(from: f32) -> Block {
        let mut b = Block::default();
        for i in 0..SLICE {
            (b.l[i], b.r[i]) = (from + i as f32, -(from + i as f32));
        }
        b
    }

    #[test]
    fn what_is_kept_is_there_by_the_frame_it_sounds_at() {
        let mut kept = Kept::new(100, 1000.0);
        assert_eq!(kept.len(), 1024);
        for k in 0..40u64 {
            kept.put(500 + k * SLICE as u64, &block(1.0 + (k * SLICE as u64) as f32), SLICE);
        }
        let end = 500 + 40 * SLICE as u64;
        assert_eq!(kept.get(end - 1), [(40 * SLICE) as f32, -((40 * SLICE) as f32)]);
        assert_eq!(kept.get(end - 700)[0], (40 * SLICE - 699) as f32);
        assert_eq!((kept.get(end), kept.get(end - 1025)), ([0.0; 2], [0.0; 2]), "not come yet, and gone");
        // The mix a little later than it was: nothing was heard in between.
        kept.put(end + 10, &block(7.0), SLICE);
        assert_eq!((kept.get(end - 1)[0], kept.get(end)[0], kept.get(end + 9)[0], kept.get(end + 10)[0]), ((40 * SLICE) as f32, 0.0, 0.0, 7.0));
    }
}
