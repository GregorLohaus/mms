//! Where a chord lies on six strings: which fret each is held down at, as a hand can reach it.

/// The strings there are, counted from the lowest.
pub const STRINGS: usize = 6;

/// The tunings to pick from, each string's pitch from the lowest. Nashville has the four lower
/// strings an octave up.
pub const TUNINGS: [(&str, [u8; STRINGS]); 8] = [
    ("Standard", [40, 45, 50, 55, 59, 64]),
    ("Half Step Down", [39, 44, 49, 54, 58, 63]),
    ("Drop D", [38, 45, 50, 55, 59, 64]),
    ("DADGAD", [38, 45, 50, 55, 57, 62]),
    ("Open D", [38, 45, 50, 54, 57, 62]),
    ("Open G", [38, 43, 50, 55, 59, 62]),
    ("Nashville", [52, 57, 62, 67, 59, 64]),
    ("Baritone", [35, 40, 45, 50, 54, 59]),
];

/// The highest fret the hand is put at.
pub const HIGHEST: u8 = 12;
/// How many frets the hand reaches over, the one it is at among them.
const REACH: u8 = 4;
/// How far up from where it is asked for the hand looks for a better grip.
const WANDER: u8 = 4;
const FINGERS: usize = 4;
/// What a note of the chord that isn't there costs.
const LACKING: f32 = 60.0;

/// The fret each string is held down at, 0 open; none for one that isn't struck.
pub type Grip = [Option<u8>; STRINGS];

/// How `chord` (pitches, of which the lowest is its bass) is held on strings tuned to `open`, the
/// hand at fret `position` or a little above it; at 0 strings are open too. As a guitarist would:
/// all its notes there, its bass the lowest, no string between two left out where it can be helped,
/// and no further apart than a hand and its four fingers go.
pub fn grip(chord: &[u8], open: &[u8; STRINGS], position: u8) -> Grip {
    let Some(bass) = chord.iter().min() else { return [None; STRINGS] };
    let wanted = chord.iter().fold(0u16, |m, p| m | 1 << (p % 12));
    let position = position.min(HIGHEST);
    let fifth = 1 << ((bass + 7) % 12);
    let mut search = Search { open, bass: bass % 12, fifth, fewest: (wanted.count_ones() as usize).min(3), from: 0, ways: [[None; REACH as usize + 1]; STRINGS], least: [0.0; STRINGS + 1], frets: [None; STRINGS], best: [None; STRINGS], cost: f32::INFINITY };
    for up in 0..=WANDER {
        search.put(position.max(1) + up, wanted, position == 0);
        search.string(0, 1.5 * up as f32, wanted);
    }
    search.best
}

struct Search<'a> {
    open: &'a [u8; STRINGS],
    /// The chord's bass, of the twelve, and a bit for the fifth over it.
    bass: u8,
    fifth: u16,
    /// The fewest strings that still are the chord: as many as its notes, up to three.
    fewest: usize,
    /// Where the hand is, the frets at which each string has a note of the chord there and what each
    /// costs, and the least that the strings from each on can cost.
    from: u8,
    ways: [[Option<(u8, f32)>; REACH as usize + 1]; STRINGS],
    least: [f32; STRINGS + 1],
    frets: Grip,
    best: Grip,
    cost: f32,
}

/// What it costs to leave out a string at the bottom, which is just not struck, or above others.
const UNSTRUCK: f32 = 3.0;
const MUTED: f32 = 3.5;

impl Search<'_> {
    /// Puts the hand at the fret `from`, for the chord of the notes `wanted`.
    fn put(&mut self, from: u8, wanted: u16, opens: bool) {
        self.from = from;
        for string in (0..STRINGS).rev() {
            let has = |fret: &u8| wanted & 1 << ((self.open[string] + fret) % 12) != 0;
            // A finger further from where the hand is costs a little, an open string nothing.
            let held = (from..from + REACH).filter(has).map(|f| (f, 0.5 + 0.2 * (f - from) as f32));
            let mut ways = (opens && has(&0)).then_some((0, 0.0)).into_iter().chain(held);
            self.ways[string] = std::array::from_fn(|_| ways.next());
            self.least[string] = self.least[string + 1] + self.ways[string].iter().flatten().map(|w| w.1).fold(UNSTRUCK, f32::min);
        }
    }

    /// Tries what `string` can be in every way, those below it held as they are for `cost` so far,
    /// with `missing` of the chord's notes.
    fn string(&mut self, string: usize, cost: f32, missing: u16) {
        // Each string left brings one note at most: no better than the best is no use going on with.
        let short = (missing & !self.fifth).count_ones().saturating_sub((STRINGS - string) as u32);
        if cost + self.least[string] + LACKING * short as f32 >= self.cost {
            return;
        }
        if string == STRINGS {
            let cost = cost + LACKING * short as f32 + self.whole(missing);
            if cost < self.cost {
                (self.best, self.cost) = (self.frets, cost);
            }
            return;
        }
        // Those left out right below it, if any sounds below them, lie between two that sound: they
        // have to be damped, which is harder than to miss them at the top.
        let sounds = self.frets[..string].iter().rposition(Option::is_some);
        let damped = sounds.map_or(0.0, |s| 6.5 * (string - 1 - s) as f32);
        for (fret, more) in self.ways[string].into_iter().flatten() {
            let pitch = (self.open[string] + fret) % 12;
            let turned = if sounds.is_none() && pitch != self.bass { 40.0 } else { 0.0 };
            self.frets[string] = Some(fret);
            self.string(string + 1, cost + damped + turned + more, missing & !(1 << pitch));
        }
        self.frets[string] = None;
        // Three strings are few for a chord.
        self.string(string + 1, cost + if sounds.is_some() { MUTED } else if string < 2 { UNSTRUCK } else { 2.0 * UNSTRUCK }, missing);
    }

    /// What the strings cost together, over what each does.
    fn whole(&self, missing: u16) -> f32 {
        // The fifth is what a chord misses least.
        let mut cost = if missing & self.fifth != 0 { 2.0 } else { 0.0 };
        if self.frets.iter().flatten().count() < self.fewest {
            cost += 10.0;
        }
        let held = || self.frets.iter().flatten().filter(|f| **f > 0);
        let (Some(near), Some(far)) = (held().min().copied(), held().max().copied()) else { return cost };
        // Open strings go with a hand by the nut.
        if far > 3 && self.frets.contains(&Some(0)) {
            cost += 8.0;
        }
        if far - near > 2 {
            cost += 3.0;
        }
        // The first finger lies across all at the lowest fret, unless one between them is open: then
        // each needs one of its own.
        let ends = [self.frets.iter().position(|f| *f == Some(near)), self.frets.iter().rposition(|f| *f == Some(near))].map(|s| s.unwrap_or(0));
        let nearest = if self.frets[ends[0]..=ends[1]].contains(&Some(0)) { self.runs(|f| f == near) } else { 1 };
        cost += 4.0 * (nearest - 1) as f32;
        if nearest + self.runs(|f| f > near) > FINGERS {
            cost += 1000.0;
        }
        cost
    }

    /// How many fingers those frets take that `of` picks: strings side by side at one fret take one.
    fn runs(&self, of: impl Fn(u8) -> bool) -> usize {
        let (mut runs, mut last) = (0, None);
        for fret in self.frets {
            let held = fret.filter(|f| *f > 0 && of(*f));
            runs += (held.is_some() && held != last) as usize;
            last = held;
        }
        runs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(grip: Grip) -> String {
        grip.iter().map(|f| f.map_or("x".to_string(), |f| f.to_string())).collect::<Vec<_>>().join(if grip.iter().flatten().any(|f| *f > 9) { " " } else { "" })
    }

    fn standard(chord: &[u8], position: u8) -> String {
        shown(grip(chord, &TUNINGS[0].1, position))
    }

    #[test]
    fn open_chords_are_held_as_guitarists_hold_them() {
        for (name, chord, held) in [
            ("C", &[60, 64, 67][..], "x32010"),
            ("D", &[62, 66, 69], "xx0232"),
            ("Dm", &[62, 65, 69], "xx0231"),
            ("E", &[64, 68, 71], "022100"),
            ("Em", &[64, 67, 71], "022000"),
            ("F", &[65, 69, 72], "133211"),
            ("A", &[57, 61, 64], "x02220"),
            ("Am7", &[57, 60, 64, 67], "x02010"),
            ("C7", &[60, 64, 67, 70], "x32310"),
            ("A fifth", &[57, 64], "x022xx"),
            ("Am", &[57, 60, 64], "x02210"),
            ("Bm", &[59, 62, 66], "x24432"),
            ("B7", &[59, 63, 66, 69], "x21202"),
            ("D7", &[62, 66, 69, 72], "xx0212"),
            ("G7", &[55, 59, 62, 65], "320001"),
            ("C over E", &[64, 67, 72], "032010"),
        ] {
            assert_eq!(standard(chord, 0), held, "{name}");
        }
    }

    #[test]
    fn any_chord_anywhere_is_within_a_hands_reach() {
        let kinds: [&[u8]; 9] = [&[0, 4, 7], &[0, 3, 7], &[0, 4, 7, 10], &[0, 3, 7, 10], &[0, 4, 7, 11], &[0, 5, 7], &[0, 2, 7], &[0, 3, 6], &[0, 7]];
        let (mut whole, mut rooted, mut count) = (0, 0, 0);
        for (_, open) in &TUNINGS {
            for (position, root, kind) in (0..=HIGHEST).flat_map(|p| (48..60).flat_map(move |r| kinds.map(|k| (p, r, k)))) {
                let chord: Vec<u8> = kind.iter().map(|i| root + i).collect();
                let held = grip(&chord, open, position);
                let pitches: Vec<u8> = held.iter().zip(open).filter_map(|(f, o)| f.map(|f| (f + o) % 12)).collect();
                assert!(pitches.len() >= chord.len().min(3), "{chord:?} at {position}: {}", shown(held));
                assert!(pitches.iter().all(|p| chord.iter().any(|c| c % 12 == *p)), "only its notes");
                let frets: Vec<u8> = held.iter().flatten().copied().filter(|f| *f > 0).collect();
                assert!(frets.iter().max().unwrap_or(&0) - frets.iter().min().unwrap_or(&0) < REACH);
                assert!(position == 0 || held.iter().flatten().all(|f| *f >= position), "no open strings up the neck");
                whole += chord.iter().filter(|c| **c % 12 != (root + 7) % 12).all(|c| pitches.contains(&(c % 12))) as usize;
                rooted += (pitches[0] == root % 12) as usize;
                count += 1;
            }
        }
        assert!(whole * 100 >= count * 99 && rooted * 100 >= count * 99, "of {count}, {whole} whole and {rooted} on their bass");
        assert_eq!(grip(&[], &TUNINGS[0].1, 0), [None; STRINGS]);
    }
}
