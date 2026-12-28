//! Note values, as every length picked from a list is picked: a value such as 1/8 (or bars, for a
//! long cycle), and whether it is played straight, dotted or as a triplet. Lengths are kept in
//! beats; these name them, read them back and step through them.

/// How a note value is played: as written, half as long again, or three in the time of two.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Feel {
    #[default]
    Straight,
    Dotted,
    Triplet,
}

impl Feel {
    pub const ALL: [Feel; 3] = [Feel::Straight, Feel::Dotted, Feel::Triplet];

    /// How much longer than the note value it makes it.
    pub fn factor(self) -> f64 {
        match self {
            Feel::Straight => 1.0,
            Feel::Dotted => 1.5,
            Feel::Triplet => 2.0 / 3.0,
        }
    }

    /// What follows the note value in its name: 1/8D, 1/8T.
    pub fn suffix(self) -> &'static str {
        match self {
            Feel::Straight => "",
            Feel::Dotted => "D",
            Feel::Triplet => "T",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Feel::Straight => "Straight",
            Feel::Dotted => "Dotted",
            Feel::Triplet => "Triplet",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Feel::Straight => "As written",
            Feel::Dotted => "Dotted: half as long again",
            Feel::Triplet => "Triplet: three in the time of two",
        }
    }
}

/// A note value offered: its name and its beats, played straight.
#[derive(Clone, PartialEq, Debug)]
pub struct Value {
    pub name: String,
    pub beats: f64,
}

/// The note values from 1/`longest` down to 1/`shortest` (1 a whole note, 4 beats).
pub fn notes(longest: u32, shortest: u32) -> Vec<Value> {
    let mut out = Vec::new();
    let mut n = longest.max(1);
    while n <= shortest {
        out.push(Value { name: format!("1/{n}"), beats: 4.0 / n as f64 });
        n *= 2;
    }
    out
}

/// The beats of the value `index` of `notes(longest, shortest)`, with the feel `feel` of `Feel::ALL`:
/// for the audio thread, where no list can be made.
pub fn beats(longest: u32, shortest: u32, index: usize, feel: usize) -> f64 {
    let n = (longest.max(1) << index.min(16)).min(shortest);
    4.0 / n as f64 * Feel::ALL[feel.min(2)].factor()
}

/// Bars of `beats_per_bar` from one to `most`, doubling.
pub fn bars(most: u32, beats_per_bar: u32) -> Vec<Value> {
    let mut out = Vec::new();
    let mut n = 1;
    while n <= most {
        out.push(Value { name: if n == 1 { "1 bar".into() } else { format!("{n} bars") }, beats: (n * beats_per_bar) as f64 });
        n *= 2;
    }
    out
}

/// Which of `values`, played how, `beats` is; straight first, so a length both ways reads straight.
pub fn split(beats: f64, values: &[Value]) -> Option<(usize, Feel)> {
    Feel::ALL.into_iter().find_map(|feel| values.iter().position(|v| (v.beats * feel.factor() - beats).abs() < 1e-9).map(|i| (i, feel)))
}

/// `beats` named as one of `values` played some way, else in beats.
pub fn label(beats: f64, values: &[Value]) -> String {
    match split(beats, values) {
        Some((i, feel)) => format!("{}{}", values[i].name, feel.suffix()),
        None => format!("{} beats", (beats * 1000.0).round() / 1000.0),
    }
}

/// Reads a length: one of `values` by name ("1/8", "2 bars", "2bars"), dotted or a triplet after it
/// ("1/8D", "1/8.", "1/8T"), or beats.
pub fn parse(text: &str, values: &[Value]) -> Option<f64> {
    let squash = |s: &str| s.replace(' ', "").to_lowercase();
    let wanted = squash(text);
    let (base, feel) = match wanted.strip_suffix('t') {
        Some(b) => (b, Feel::Triplet),
        None => match wanted.strip_suffix('d').or_else(|| wanted.strip_suffix('.')) {
            Some(b) => (b, Feel::Dotted),
            None => (wanted.as_str(), Feel::Straight),
        },
    };
    let named = values.iter().find(|v| {
        let name = squash(&v.name);
        name == base || name.trim_end_matches('s') == base.trim_end_matches('s')
    });
    match named {
        Some(v) => Some(v.beats * feel.factor()),
        None => text.trim().parse::<f64>().ok().filter(|b| *b > 0.0 && b.is_finite()),
    }
}

/// Where a device has how late its echoes are, or how long what it does lasts, by the indices of its
/// parameters: a time in milliseconds, or with Sync on a note value at the song's tempo, played as its
/// Feel says.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Timing {
    pub time: usize,
    pub sync: usize,
    pub division: usize,
    pub feel: usize,
}

impl Timing {
    /// The note value it takes with Sync on, in beats, from the parameters' real values; none
    /// with it off.
    pub fn beats(&self, params: &[f32]) -> Option<f64> {
        let p = |i: usize, fallback: f32| params.get(i).copied().unwrap_or(fallback);
        (p(self.sync, 1.0) >= 0.5).then(|| super::note_value(p(self.division, 3.0), p(self.feel, 0.0)))
    }

    /// The parameters that set it, synced or not, with their names.
    pub fn knobs(&self, synced: bool) -> Vec<(usize, &'static str)> {
        if synced { vec![(self.division, "Division"), (self.feel, "Feel")] } else { vec![(self.time, "Time")] }
    }
}

/// `beats` as value `index` of `values`, played as it was (straight when it was none of them).
pub fn with_value(beats: f64, values: &[Value], index: usize) -> f64 {
    let feel = split(beats, values).map_or(Feel::Straight, |s| s.1);
    values[index].beats * feel.factor()
}

/// `beats` played `feel` instead (its value straight when it was none of `values`).
pub fn with_feel(beats: f64, values: &[Value], feel: Feel) -> f64 {
    split(beats, values).map_or(beats, |(i, _)| values[i].beats) * feel.factor()
}

/// The next of `values` from `beats`, `step` along (negative for longer when `values` go from long
/// to short), played the same way; it stays at either end.
pub fn step(beats: f64, values: &[Value], step: isize) -> f64 {
    match split(beats, values) {
        Some((i, feel)) => values[(i as isize + step).clamp(0, values.len() as isize - 1) as usize].beats * feel.factor(),
        None => beats,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_name_parse_and_step_with_their_feel() {
        let values = notes(1, 32);
        assert_eq!(values.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["1/1", "1/2", "1/4", "1/8", "1/16", "1/32"]);
        assert_eq!(label(0.75, &values), "1/8D");
        assert_eq!(label(1.0 / 3.0, &values), "1/8T");
        assert_eq!(label(1.0, &values), "1/4", "straight before dotted and triplet");
        assert_eq!(label(0.3, &values), "0.3 beats");
        for (text, beats) in [("1/8", 0.5), ("1/8d", 0.75), ("1/8.", 0.75), ("1/4T", 2.0 / 3.0), ("0.3", 0.3)] {
            assert!((parse(text, &values).unwrap() - beats).abs() < 1e-9, "{text}");
        }
        assert!((step(0.75, &values, 1) - 0.375).abs() < 1e-9, "finer keeps it dotted");
        assert!((step(4.0, &values, -1) - 4.0).abs() < 1e-9, "and stops at the longest");
        assert!((with_feel(0.75, &values, Feel::Triplet) - 1.0 / 3.0).abs() < 1e-9);
        assert!((with_value(1.0 / 3.0, &values, 2) - 2.0 / 3.0).abs() < 1e-9);
        let long = bars(32, 3);
        assert_eq!((label(6.0, &long), parse("2bars", &long)), ("2 bars".into(), Some(6.0)));
    }
}
