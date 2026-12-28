//! What the outputs of a device that has several are mixed at: a layer device's layers, a Band
//! Split's bands, a Drum Machine's pads. Each has a level, a pan, a mute and a solo, which are
//! parameters of the device as any other, so they are automated, modulated and in its presets.

use super::Param;

/// How many parameters an output has here.
const FIELDS: usize = 4;

/// Where a device has them: one output's after another's, from `first` on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct OutputMix {
    first: usize,
    /// The most outputs there can be.
    pub most: usize,
    /// The parameter that says how many there are, a choice from 2 on; none where all always are.
    count: Option<usize>,
}

impl OutputMix {
    pub(super) const fn new(first: usize, most: usize, count: Option<usize>) -> Self {
        Self { first, most, count }
    }

    pub const fn level(self, output: usize) -> usize {
        self.first + output * FIELDS
    }

    pub const fn pan(self, output: usize) -> usize {
        self.level(output) + 1
    }

    pub const fn mute(self, output: usize) -> usize {
        self.level(output) + 2
    }

    pub const fn solo(self, output: usize) -> usize {
        self.level(output) + 3
    }

    /// Whether the parameter `param` is one of them.
    pub fn holds(self, param: usize) -> bool {
        (self.first..self.level(self.most)).contains(&param)
    }

    /// How many outputs there are, by the device's `values` in their own units.
    pub fn count(self, values: &[f32]) -> usize {
        let chosen = self.count.map(|param| values.get(param).copied().unwrap_or(0.0).round().max(0.0) as usize + 2);
        chosen.map_or(self.most, |count| count.min(self.most))
    }

    /// Whether `output` is heard, as a track is: not muted, and soloed where any of those there are is.
    pub fn heard(self, values: &[f32], output: usize) -> bool {
        let on = |param: usize| values.get(param).is_some_and(|v| *v >= 0.5);
        !on(self.mute(output)) && (on(self.solo(output)) || !(0..self.count(values)).any(|other| on(self.solo(other))))
    }

    /// The parameters themselves, each called after its output (a `word` and its number, from 1),
    /// with the `level` and the pan each starts at.
    pub(super) fn params(self, word: &str, start: impl Fn(&str, usize) -> (Param, f32)) -> Vec<Param> {
        (0..self.most)
            .flat_map(|output| {
                let named = |what: &str| format!("{word} {} {what}", output + 1);
                let (level, pan) = start(&named("Level"), output);
                let switch = |what: &str| Param::choice(&named(what), &["Off", "On"], 0);
                [level, Param::new(&named("Pan"), -100.0, 100.0, pan, "%"), switch("Mute"), switch("Solo")]
            })
            .collect()
    }
}
