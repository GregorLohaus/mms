//! The Displace: moves the picture's pixels about, by noise, waves, a twist, blocks or another
//! track's picture.

use eframe::egui_wgpu::wgpu;

use super::Picture;
use super::passes::{Depth, Fragment, Passes};
use crate::model::{displace as d, lfo};

/// How many noises of ever half the size the Detail can put on one another.
const OCTAVES: usize = 5;
/// After how many turns the noise is back where it was, as its shader has it.
const ROUND: f64 = 64.0;

/// The Displace device at a moment. Lengths are in pixels of a 1080-line picture, and shares are 1
/// for 100%.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Displace {
    pub source: Source,
    /// How far at most, right and up.
    pub amount: [f32; 2],
    /// How much further red is moved than green, and how much less blue.
    pub fringe: f32,
    /// What is past the picture's edges, of `model::displace::EDGE`.
    pub edges: usize,
}

/// What a picture is moved by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    /// Swirls of a size with finer ones on them, `turned` as many times into others and gone along
    /// `angle` (radians, clockwise from the right) by `drift` of their size a turn.
    Noise { size: f32, detail: f32, turned: f64, drift: f32, angle: f32, pattern: u32 },
    /// Sines of a length going along an angle, `turned` as many waves on.
    Straight { length: f32, turned: f64, angle: f32 },
    /// The same outward from a middle, dying down toward the reach.
    Round { length: f32, turned: f64, middle: [f32; 2], reach: f32 },
    /// Turned round a middle by an angle (radians, clockwise), and swollen there, less and less
    /// toward the reach.
    Twist { angle: f32, bulge: f32, middle: [f32; 2], reach: f32 },
    /// Blocks up to a height, `chance` of them moved to where step `step` has them.
    Blocks { cut: usize, size: f32, chance: f32, step: u32, pattern: u32 },
}

impl Displace {
    /// As a Displace device with these parameters has it at `beat`, by their places in
    /// `model::displace`; `turned` is how far its Speed has brought it by then.
    pub fn new(value: impl Fn(usize) -> f32, turned: f64, beat: f64) -> Self {
        let choice = |index: usize| value(index).round().max(0.0) as usize;
        let share = |index: usize| value(index) / 100.0;
        let (size, reach, angle, pattern) = (value(d::SIZE), value(d::REACH), value(d::ANGLE).to_radians(), choice(d::PATTERN) as u32);
        let middle = [share(d::CENTRE_X), share(d::CENTRE_Y)];
        let source = match choice(d::SOURCE) {
            d::WAVES if choice(d::FORM) == d::ROUND => Source::Round { length: size, turned, middle, reach },
            d::WAVES => Source::Straight { length: size, turned, angle },
            d::TWISTED => Source::Twist { angle: value(d::TWIST).to_radians(), bulge: share(d::BULGE), middle, reach },
            d::BLOCKS => {
                let steps = beat / lfo::beats(choice(d::DIVISION), choice(d::FEEL));
                // Beats as they are counted come out a hair before the step they are on.
                let step = (steps + 1e-6).floor();
                let held = steps - step < share(d::HOLD) as f64 || value(d::HOLD) >= 100.0;
                Source::Blocks { cut: choice(d::CUT), size, chance: if held { share(d::CHANCE) } else { 0.0 }, step: step.rem_euclid((1u32 << 24) as f64) as u32, pattern }
            }
            _ => Source::Noise { size, detail: share(d::DETAIL), turned, drift: share(d::DRIFT), angle, pattern },
        };
        Self { source, amount: [value(d::AMOUNT_X), value(d::AMOUNT_Y)], fringe: share(d::FRINGE), edges: choice(d::EDGES) }
    }

    /// Whether it moves anything.
    pub fn moves(&self) -> bool {
        let far = self.amount != [0.0; 2];
        match self.source {
            Source::Twist { angle, bulge, .. } => angle != 0.0 || bulge != 0.0,
            Source::Blocks { chance, .. } => far && chance > 0.0,
            _ => far,
        }
    }

    /// The shader's numbers, for `picture`.
    pub(super) fn numbers(&self, picture: &Picture) -> Vec<f32> {
        let lines = [1080.0 * picture.aspect, 1080.0];
        let at = |middle: [f32; 2]| [(1.0 + middle[0]) * 0.5 * lines[0], (1.0 - middle[1]) * 0.5 * lines[1]];
        let whole = |turned: f64| turned.rem_euclid(1.0) as f32;
        let mut form = 0.0;
        let (mut middle, mut shape, mut run, mut pattern) = ([0.0; 2], [1.0, 1.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0], [0.0; 2]);
        let mut octaves = [[0.0; 8]; OCTAVES];
        let number = match self.source {
            Source::Noise { size, detail, turned, drift, angle, pattern: which } => {
                pattern[0] = which as f32;
                octaves = noise(size, detail, turned, drift, angle);
                d::NOISE
            }
            Source::Straight { length, turned, angle } => {
                shape[0] = length;
                run = [angle.cos(), angle.sin(), whole(turned), 0.0];
                d::WAVES
            }
            Source::Round { length, turned, middle: m, reach } => {
                form = 1.0;
                middle = at(m);
                shape = [length, reach, 0.0, 0.0];
                run[2] = whole(turned);
                d::WAVES
            }
            Source::Twist { angle, bulge, middle: m, reach } => {
                middle = at(m);
                shape = [1.0, reach, angle, bulge];
                d::TWISTED
            }
            Source::Blocks { cut, size, chance, step, pattern: which } => {
                form = cut as f32;
                shape[0] = size;
                run[3] = chance;
                pattern = [which as f32, step as f32];
                d::BLOCKS
            }
        };
        let mut numbers = vec![number as f32, form, self.edges as f32, self.fringe];
        numbers.extend([self.amount[0], -self.amount[1], middle[0], middle[1]]);
        numbers.extend(shape);
        numbers.extend(run);
        numbers.extend([lines[0], lines[1], picture.size[0] as f32, picture.size[1] as f32]);
        numbers.extend([pattern[0], pattern[1], picture.mix, if picture.premultiplied { 1.0 } else { 0.0 }]);
        numbers.extend([1.0, 1.0, 0.0, 0.0]);
        numbers.extend(octaves.as_flattened());
        numbers
    }
}

/// The noise's octaves as the shader has them. What takes them far in a long song is worked out
/// here, where there are the digits for it.
fn noise(size: f32, detail: f32, turned: f64, drift: f32, angle: f32) -> [[f32; 8]; OCTAVES] {
    /// How strong each octave is against the one before it, at full Detail.
    const FINER: f32 = 0.7;
    /// How large swirls are that are left out, and those that are there whole: finer ones only
    /// flicker.
    const FINEST: [f32; 2] = [4.0, 12.0];
    /// What one octave's noise is multiplied by to come about to 1 at its furthest.
    const FAR: f32 = std::f32::consts::SQRT_2;
    let mut out = [[0.0; 8]; OCTAVES];
    let mut strength = 1.0f32;
    let mut way = [angle.cos() as f64, angle.sin() as f64];
    for (o, octave) in out.iter_mut().enumerate() {
        let cell = size * 0.5f32.powi(o as i32);
        let there = if o == 0 { 1.0 } else { ((cell - FINEST[0]) / (FINEST[1] - FINEST[0])).clamp(0.0, 1.0) };
        // Where the drift has the picture's middle, and each octave a place of its own.
        let far = turned * (drift * size / cell) as f64;
        let at = way.map(|w| 0.37 * (o + 1) as f64 - w * far);
        let [x, y] = at.map(|v| v.floor());
        // Finer swirls change faster.
        let turn = (turned * (1.0 + o as f64 * 0.5) / ROUND).rem_euclid(1.0);
        *octave = [wrapped(x), wrapped(y), turn as f32, strength * there * FAR, (at[0] - x) as f32, (at[1] - y) as f32, cell, 0.0];
        strength *= detail * FINER;
        way = [way[0] * 0.8 - way[1] * 0.6, way[0] * 0.6 + way[1] * 0.8];
    }
    // As far on the whole with more of them.
    let all = out.iter().map(|o| (o[3] / FAR).powi(2)).sum::<f32>().sqrt();
    out.iter_mut().for_each(|o| o[3] /= all);
    out
}

/// A cell's number, within what a float holds whole.
fn wrapped(cell: f64) -> f32 {
    cell.rem_euclid((1u32 << 20) as f64) as f32
}

/// The Displace's passes.
pub(super) struct Shader {
    whole: Fragment,
    moved: Fragment,
}

impl Shader {
    pub fn new(passes: &Passes) -> Self {
        let shader = passes.shader("displace", include_str!("displace.wgsl"));
        Self { whole: passes.fragment(&shader, "fs_whole", 2, Depth::Picture), moved: passes.fragment(&shader, "fs_move", 1, Depth::Picture) }
    }

    pub fn run(&self, passes: &Passes, encoder: &mut wgpu::CommandEncoder, picture: &Picture, displace: &Displace) -> Picture {
        let numbers = displace.numbers(picture);
        let whole = passes.run_shrinking(encoder, &self.whole, &numbers, &[&picture.a, &picture.b], picture.size);
        picture.made(passes.run(encoder, &self.moved, &numbers, &[&whole], picture.size))
    }
}
