//! The Arpeggiator's parameters, and the order an arpeggio takes its notes in: the device's, the
//! Polysynth's own and a clip layer's (`audio::arp` plays the first two). A pattern goes over the
//! ladder of the keys held in each of the octaves there are, `ORDERS` saying how those follow one
//! another.

use super::Param;
use super::device::{Curve, feel_names, note_value_names};

pub const PATTERN: usize = 0;
pub const RATE: usize = 1;
pub const FEEL: usize = 2;
/// On top of the song's: how late every second step comes, from straight to a triplet's feel.
pub const SWING: usize = 3;
pub const GATE: usize = 4;
pub const OCTAVES: usize = 5;
pub const ORDER: usize = 6;
/// How often each note is struck before the next one.
pub const REPEATS: usize = 7;
pub const HOLD: usize = 8;
pub const RESTART: usize = 9;

pub const PATTERNS: [&str; 11] = ["Up", "Down", "Up-Down", "Up-Down Double", "Down-Up", "Converge", "Diverge", "As Played", "Random", "Shuffle", "Chord"];
pub const UP: usize = 0;
pub const DOWN: usize = 1;
pub const UP_DOWN: usize = 2;
pub const UP_DOWN_DOUBLE: usize = 3;
pub const DOWN_UP: usize = 4;
pub const CONVERGE: usize = 5;
pub const DIVERGE: usize = 6;
pub const AS_PLAYED: usize = 7;
pub const RANDOM: usize = 8;
pub const SHUFFLE: usize = 9;
pub const CHORD: usize = 10;
/// What each pattern does.
pub const ABOUT: [&str; 11] = [
    "From the lowest note to the highest",
    "From the highest note to the lowest",
    "Up and back down, the highest and the lowest played once",
    "Up and back down, the highest and the lowest played twice",
    "Down and back up, the lowest and the highest played once",
    "From the outside in: the lowest, the highest, the second lowest and so on",
    "From the middle out, as Converge backwards",
    "In the order the keys were pressed",
    "Any note each time, the same ones each time the song plays there",
    "Every note once in an order drawn anew each time round, none twice in a row",
    "Every key at once, the octaves one after another",
];

pub const ORDERS: [&str; 5] = ["Up", "Down", "Up-Down", "Each Note", "Random"];
pub const OCTAVES_UP: usize = 0;
pub const OCTAVES_DOWN: usize = 1;
pub const OCTAVES_UP_DOWN: usize = 2;
pub const EACH_NOTE: usize = 3;
pub const OCTAVES_RANDOM: usize = 4;
pub const ORDERS_ABOUT: [&str; 5] = [
    "The keys as played, then an octave up, and so on",
    "The keys at the top octave, then an octave down, and so on",
    "Up through the octaves and back down",
    "Each key through all the octaves before the next one",
    "Any octave each time, the same ones each time the song plays there",
];

pub const RESTARTS: [&str; 3] = ["Song", "Keys", "Bar"];
pub const SONG: usize = 0;
pub const KEYS: usize = 1;
pub const BAR: usize = 2;
pub const RESTARTS_ABOUT: [&str; 3] = [
    "Never: the notes and the steps are where they would be had they played since the song's start",
    "With the first key pressed when none was held, on the nearest sixteenth",
    "At every bar line",
];
pub const MOST_OCTAVES: usize = 4;
pub const MOST_REPEATS: usize = 8;

pub fn params() -> Vec<Param> {
    vec![
        Param::choice("Pattern", &PATTERNS, UP),
        Param::choice("Rate", &note_value_names(), 4),
        Param::choice("Feel", &feel_names(), 0),
        Param::new("Swing", 0.0, 100.0, 0.0, "%"),
        Param::new("Gate", 1.0, 200.0, 60.0, "%"),
        Param::with_curve("Octaves", 1.0, MOST_OCTAVES as f32, 1.0, "", Curve::Steps),
        Param::choice("Octave Order", &ORDERS, OCTAVES_UP),
        Param::with_curve("Repeats", 1.0, MOST_REPEATS as f32, 1.0, "", Curve::Steps),
        Param::choice("Hold", &["Off", "On"], 0),
        Param::choice("Restart", &RESTARTS, KEYS),
    ]
}

/// The `n`th number drawn from `seed` (splitmix64), the same whatever was drawn before it.
fn draw(seed: u64, n: u64) -> u64 {
    let mut z = seed.wrapping_add(n.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The keys held, each in every octave: what a pattern climbs.
#[derive(Clone, Copy, Debug)]
pub struct Ladder {
    pub keys: usize,
    pub octaves: usize,
    /// Of `ORDERS`.
    pub order: usize,
}

impl Ladder {
    /// How many octaves follow one another before they begin again.
    fn turn(&self) -> usize {
        match self.order {
            OCTAVES_UP_DOWN => (2 * self.octaves).saturating_sub(2).max(1),
            OCTAVES_RANDOM => 1,
            _ => self.octaves.max(1),
        }
    }

    /// The `turn`th octave of them, from 0 for the keys' own.
    fn octave(&self, turn: usize) -> usize {
        match self.order {
            OCTAVES_DOWN => self.octaves.saturating_sub(1 + turn),
            OCTAVES_UP_DOWN if turn >= self.octaves => 2 * self.octaves - 2 - turn,
            _ => turn,
        }
    }

    /// Which key (from 0) the `strike`th note of `pattern` plays, and how many octaves up. What is
    /// random is drawn from `seed` and the strike, so it doesn't matter what was played before.
    pub fn note(&self, pattern: usize, strike: u64, seed: u64) -> (usize, usize) {
        let keys = self.keys.max(1);
        let chord = pattern == CHORD;
        let rungs = if chord { self.turn() } else { keys * self.turn() };
        let rung = rung(if chord { UP } else { pattern }, rungs, strike, seed);
        let (key, turn) = match self.order {
            _ if chord => (0, rung),
            EACH_NOTE => (rung / self.turn(), rung % self.turn()),
            _ => (rung % keys, rung / keys),
        };
        if self.order == OCTAVES_RANDOM {
            return (key, (draw(!seed, strike) % self.octaves.max(1) as u64) as usize);
        }
        (key, self.octave(turn))
    }
}

/// The most rungs a ladder has: 64 keys in every octave there and back.
const MOST_RUNGS: usize = 64 * (2 * MOST_OCTAVES - 2);

/// Which of `count` rungs, from the lowest, the `strike`th note of `pattern` is on.
pub fn rung(pattern: usize, count: usize, strike: u64, seed: u64) -> usize {
    let count = count.clamp(1, MOST_RUNGS);
    let top = count - 1;
    let at = |length: usize| (strike % length.max(1) as u64) as usize;
    // There and back, each end once.
    let there_and_back = || {
        let i = at(2 * top);
        if i <= top { i } else { 2 * top - i }
    };
    let inward = |i: usize| if i.is_multiple_of(2) { i / 2 } else { top - i / 2 };
    match pattern {
        DOWN => top - at(count),
        UP_DOWN => there_and_back(),
        UP_DOWN_DOUBLE => {
            let i = at(2 * count);
            if i <= top { i } else { 2 * count - 1 - i }
        }
        DOWN_UP => top - there_and_back(),
        CONVERGE => inward(at(count)),
        DIVERGE => inward(top - at(count)),
        RANDOM => (draw(seed, strike) % count as u64) as usize,
        SHUFFLE => shuffled(count, strike, seed),
        _ => at(count),
    }
}

/// Every rung once each time round, in an order drawn for that time, which never begins with the
/// one the time before ended with. Two just take turns.
fn shuffled(count: usize, strike: u64, seed: u64) -> usize {
    let place = (strike % count as u64) as usize;
    if count < 3 {
        return place;
    }
    let round = strike / count as u64;
    let drawn = |round: u64| {
        let mut order = [0u16; MOST_RUNGS];
        for (i, slot) in order[..count].iter_mut().enumerate() {
            *slot = i as u16;
        }
        for i in (1..count).rev() {
            order.swap(i, (draw(seed ^ round.wrapping_mul(0xD1B5_4A32_D192_ED03), i as u64) % (i as u64 + 1)) as usize);
        }
        order
    };
    let mut order = drawn(round);
    // Swapping the first two leaves the last as it was drawn, so the next time round can go by it.
    if round > 0 && drawn(round - 1)[count - 1] == order[0] {
        order.swap(0, 1);
    }
    order[place] as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rungs(pattern: usize, count: usize, strikes: u64) -> Vec<usize> {
        (0..strikes).map(|i| rung(pattern, count, i, 7)).collect()
    }

    #[test]
    fn each_pattern_climbs_the_rungs_its_way() {
        assert_eq!(rungs(UP, 4, 6), [0, 1, 2, 3, 0, 1]);
        assert_eq!(rungs(DOWN, 4, 6), [3, 2, 1, 0, 3, 2]);
        assert_eq!(rungs(UP_DOWN, 4, 8), [0, 1, 2, 3, 2, 1, 0, 1]);
        assert_eq!(rungs(UP_DOWN_DOUBLE, 4, 9), [0, 1, 2, 3, 3, 2, 1, 0, 0]);
        assert_eq!(rungs(DOWN_UP, 4, 8), [3, 2, 1, 0, 1, 2, 3, 2]);
        assert_eq!(rungs(CONVERGE, 5, 6), [0, 4, 1, 3, 2, 0]);
        assert_eq!(rungs(DIVERGE, 5, 6), [2, 3, 1, 4, 0, 2]);
        assert_eq!(rungs(AS_PLAYED, 3, 4), [0, 1, 2, 0]);
        for pattern in 0..PATTERNS.len() {
            assert_eq!(rungs(pattern, 1, 3), [0, 0, 0], "{} on one key", PATTERNS[pattern]);
        }
    }

    #[test]
    fn random_takes_every_rung_alike_and_a_shuffle_each_once_a_round() {
        let mut counts = [0; 6];
        rungs(RANDOM, 6, 6000).into_iter().for_each(|r| counts[r] += 1);
        assert!(counts.iter().all(|c| (850..1150).contains(c)), "{counts:?}");
        for count in 2..9 {
            let all = rungs(SHUFFLE, count, 40 * count as u64);
            for round in all.chunks(count) {
                let mut sorted = round.to_vec();
                sorted.sort();
                assert_eq!(sorted, (0..count).collect::<Vec<_>>(), "{round:?}");
            }
            assert!(all.windows(2).all(|w| w[0] != w[1]), "none twice in a row over {count}");
            assert!(count < 4 || all.chunks(count).any(|r| r != &all[..count]), "not the same round each time");
        }
        let other: Vec<usize> = (0..50).map(|i| rung(RANDOM, 6, i, 8)).collect();
        assert_ne!(rungs(RANDOM, 6, 50), other, "another seed, another line");
    }

    #[test]
    fn octaves_follow_one_another_as_ordered() {
        let notes = |pattern, order, strikes| {
            let ladder = Ladder { keys: 2, octaves: 3, order };
            (0..strikes).map(|i| ladder.note(pattern, i, 7)).map(|(k, o)| k + 10 * o).collect::<Vec<_>>()
        };
        assert_eq!(notes(UP, OCTAVES_UP, 7), [0, 1, 10, 11, 20, 21, 0]);
        assert_eq!(notes(DOWN, OCTAVES_UP, 6), [21, 20, 11, 10, 1, 0]);
        assert_eq!(notes(UP, OCTAVES_DOWN, 6), [20, 21, 10, 11, 0, 1]);
        assert_eq!(notes(UP, OCTAVES_UP_DOWN, 9), [0, 1, 10, 11, 20, 21, 10, 11, 0]);
        assert_eq!(notes(UP, EACH_NOTE, 7), [0, 10, 20, 1, 11, 21, 0]);
        assert_eq!(notes(CHORD, OCTAVES_UP_DOWN, 5), [0, 10, 20, 10, 0], "a chord goes through the octaves");
        let random = notes(UP, OCTAVES_RANDOM, 60);
        assert!(random.iter().enumerate().all(|(i, n)| n % 10 == i % 2) && (0..3).all(|o| random.iter().any(|n| n / 10 == o)), "{random:?}");
    }
}
