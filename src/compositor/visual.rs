//! The Visualizer's picture: what of a sound it draws at a moment, and how `visual.wgsl` is told.
//!
//! What it draws is worked out from nothing but the sound up to that moment, never from what was drawn
//! before: a trail is the sound drawn once more as it was then, a spark flies as far as it has had
//! time to since the sound that threw it. So the preview and an export show the same at the same
//! moment however many frames either draws.

use std::sync::Arc;

use eframe::egui::ecolor::linear_from_gamma;
use eframe::egui_wgpu::wgpu;

use super::Picture;
use super::passes::{Depth, Fragment, Passes, Scatter};
use crate::audio::dsp::db_to_gain;
use crate::audio::heard::{Heard, Loudness, PITCHES_AN_OCTAVE, Past};
use crate::model::{Device, Track, visualizer as v};

/// The points of a line, and the most lines a trail has after the one now.
const POINTS: usize = 512;
const TRAILS: usize = 11;
/// The most ridges a terrain has, the one now among them, and the points of each.
const RIDGES: usize = 48;
const RIDGE: usize = 160;
/// How many pitches a spectrogram and a ridge tell apart, and the most moments a spectrogram has.
const PITCHES: usize = 128;
const SLOPES: usize = 80;
const MOMENTS: usize = 256;
/// How many colours the shader is given between the first and the last.
const COLORS: usize = 32;
/// The most sparks and segments of a scope drawn.
const BEADS: usize = 12000;

/// The level at which a pitch stands all the way up, in dB: a song's loudest are about there.
const HIGHEST: f32 = -18.0;
/// The level at which a pulse is all the way out, in dB, and how much further each band is turned up
/// to be there: the highs of a song are far quieter than its lows.
const TOP: f32 = -3.0;
const LIFTS: [f32; 4] = [0.0, 0.0, 6.0, 16.0];
/// How long it looks at the sound for, in seconds: half a cycle of 25 Hz, so a bass holds it still.
const WINDOW: f64 = 0.02;
/// How far apart it looks, in seconds.
const LOOK: f64 = 0.0025;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Form {
    /// Lines through values, one for each moment of a trail.
    Curve,
    /// Bars, and in a second row where their peaks are held.
    Bars,
    /// Ridges one behind the other, the first the one now.
    Terrain,
    /// A spectrum for every moment, side by side.
    Spectrogram,
    /// A disc as big as its first value, and what rippled out from it since.
    Pulse,
    /// Many short lines, each its own.
    Beads,
}

/// One of many short lines, a spark or a piece of a scope's: its ends in halves of the Visualizer's
/// size, +y up, how thick it is as a share of the thickness, and its colour as light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bead {
    from: [f32; 2],
    to: [f32; 2],
    wide: f32,
    light: [f32; 3],
    /// How bright it is, 1 as its colour is.
    strength: f32,
    /// Whether the next goes on where it ends, so that it is cut off there rather than round.
    joined: bool,
}

/// The Visualizer device at a moment.
#[derive(Clone, Debug, PartialEq)]
pub struct Visual {
    form: Form,
    /// Rows of values, each `row` long.
    values: Arc<[f32]>,
    row: usize,
    /// How old the second row is and how much older each after it, 1 being as old as is drawn.
    ages: [f32; 2],
    beads: Arc<[Bead]>,
    /// Whether they go by its width and its height, each apart, rather than by the smaller.
    stretches: bool,
    round: bool,
    blocks: bool,
    /// Whether a line stands on the foot rather than going both ways from the middle.
    stands: bool,
    /// Mirrored up and down, and to the sides.
    mirror: [bool; 2],
    /// Its middle, in half pictures from the picture's, +y up.
    center: [f32; 2],
    /// As shares of the picture's width and height.
    size: [f32; 2],
    /// Clockwise, in radians.
    rotation: f32,
    /// From 0 to 1: of a bar's place, or of the thickest line.
    thickness: f32,
    corner: f32,
    inner: f32,
    fill: f32,
    /// How much larger the oldest of a trail is.
    drift: f32,
    depth: f32,
    rings: f32,
    by_place: bool,
    colors: [[f32; 3]; 3],
    opacity: f32,
    /// Whether the picture it is drawn over still shows.
    keeps: bool,
    glow: f32,
    /// How far it glows, in pixels of a 1080-line picture.
    glow_size: f32,
}

/// What a Visualizer draws of the sound it hears now.
pub fn visual(track: &Track, d: &Device, beat: f64, heard: &Heard) -> Visual {
    let value = |index: usize| track.device_value(d.id, index, beat);
    let choice = |index: usize| value(index).round().max(0.0) as usize;
    let share = |index: usize| value(index) / 100.0;
    let mode = choice(v::MODE);
    let style = choice(v::STYLE);
    let mirror = choice(v::MIRROR);
    let mirrored = v::used(choice, v::MIRROR);
    let mut visual = Visual {
        form: Form::Curve,
        values: Arc::default(),
        row: POINTS,
        ages: [0.0; 2],
        beads: Arc::default(),
        stretches: mode == v::SPARKS && choice(v::LAYOUT) != v::ROUND,
        round: v::used(choice, v::LAYOUT) && choice(v::LAYOUT) == v::ROUND,
        blocks: style == v::BLOCKS,
        stands: mode != v::WAVEFORM,
        mirror: [v::UP_AND_DOWN, v::SIDES].map(|way| mirrored && (mirror == way || mirror == v::BOTH)),
        center: [share(v::X), share(v::Y)],
        size: [share(v::WIDTH), share(v::HEIGHT)],
        rotation: value(v::ROTATION).to_radians(),
        thickness: share(v::THICKNESS),
        corner: share(v::CORNER),
        inner: share(v::INNER),
        fill: share(v::FILL),
        drift: share(v::DRIFT),
        depth: share(v::DEPTH),
        rings: share(v::RINGS),
        by_place: choice(v::COLOR_BY) == v::PLACE,
        colors: v::COLORS.map(|at| [0, 1, 2].map(|k| value(at + k) / 255.0)),
        opacity: share(v::OPACITY).clamp(0.0, 1.0),
        keeps: choice(v::PICTURE) != v::HIDE,
        glow: share(v::GLOW),
        glow_size: value(v::GLOW_SIZE),
    };
    let listener = Listener {
        heard,
        d,
        gain: value(v::GAIN),
        range: value(v::RANGE).max(1.0),
        fall: v::fall(value(v::SMOOTH)),
        smooth: share(v::SMOOTH) as f64,
        low: value(v::LOW).min(value(v::HIGH)),
        high: value(v::HIGH).max(value(v::LOW) * 1.01),
        band: choice(v::BAND).min(LIFTS.len() - 1),
    };
    let history = value(v::HISTORY) as f64;
    match mode {
        v::WAVEFORM => {
            let ends = match (visual.round, visual.mirror[1]) {
                (true, false) => Ends::Meet,
                (_, true) => Ends::Outer,
                _ => Ends::Both,
            };
            visual.trail(&listener, value(v::TRAIL) as f64, |ago| listener.wave(value(v::TIME) as f64 / 1000.0, ago, ends));
        }
        v::SPECTRUM if style == v::LINE => {
            let past = heard.past(value(v::TRAIL) as f64, TRAILS);
            let rows: Vec<Vec<f32>> = listener.spectra(&past, PITCHES).iter().map(|row| eased_through(&softened(row), POINTS)).collect();
            visual.lines(rows, &past, value(v::TRAIL) as f64);
        }
        v::SCOPE => visual.beads = listener.scope(value(v::TIME) as f64 / 1000.0, choice(v::FIGURE) == v::LOOPS, &visual.colors()).into(),
        v::TERRAIN => {
            let past = heard.past(history, RIDGES - 1);
            let mirrored = visual.mirror[1];
            let rows: Vec<Vec<f32>> = listener.spectra(&past, SLOPES).iter().map(|row| ridge(row, mirrored)).collect();
            visual.rows(rows, &past, history);
            visual.form = Form::Terrain;
        }
        v::SPECTROGRAM => {
            let past = heard.past(history, MOMENTS - 1);
            visual.rows(listener.spectra(&past, PITCHES), &past, history);
            visual.form = Form::Spectrogram;
        }
        v::SPARKS => visual.beads = listener.sparks(history, share(v::DENSITY), share(v::GRAVITY), visual.round, visual.by_place, &visual.colors()).into(),
        v::PULSE => {
            visual.values = listener.pulse(history).into();
            visual.row = visual.values.len();
            visual.form = Form::Pulse;
        }
        _ => {
            let count = choice(v::BARS).clamp(1, v::MOST_BARS);
            let bars = listener.bars(count, value(v::PEAKS) as f64);
            visual.values = bars.concat().into();
            visual.row = count;
            visual.form = Form::Bars;
        }
    }
    if matches!(mode, v::SCOPE | v::SPARKS) {
        visual.form = Form::Beads;
    }
    visual
}

/// Which of a line's ends come to rest: neither round a circle, where they meet, and only the outer
/// one of a line mirrored to the sides.
#[derive(Clone, Copy, PartialEq)]
enum Ends {
    Meet,
    Outer,
    Both,
}

/// How much is left of a line at `at` of its length, 0 to 1, coming to rest over the last `over` of
/// it at each of `ends`.
fn rest(at: f32, over: f32, ends: Ends) -> f32 {
    let from = match ends {
        Ends::Meet => return 1.0,
        Ends::Outer => 1.0 - at,
        Ends::Both => at.min(1.0 - at),
    };
    let t = (from / over).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// What a Visualizer's settings make of the sound it hears.
struct Listener<'a> {
    heard: &'a Heard,
    d: &'a Device,
    gain: f32,
    range: f32,
    fall: f64,
    smooth: f64,
    low: f32,
    high: f32,
    band: usize,
}

impl Listener<'_> {
    /// The last `seconds` of the sound up to `ago` seconds ago as points from −1 to 1, starting where
    /// it comes up through zero into the largest of its waves, so a steady tone stands still.
    /// Smoothing leaves the finest of it out.
    fn wave(&self, seconds: f64, ago: f64, ends: Ends) -> Option<Vec<f32>> {
        let rate = self.heard.rate();
        let window = (seconds * rate).round().max(2.0) as usize;
        // Far enough back for a cycle of 40 Hz, or of what fits twice into what it shows.
        let search = (rate / 40.0).min(window as f64) as usize;
        // Where the ends meet, the last of it goes over into what came before the first.
        let lap = if ends == Ends::Meet { window / 6 } else { 0 };
        let spacing = window as f64 / (POINTS - 1) as f64;
        let wide = self.wide(spacing, window);
        let samples = self.heard.last(self.d.id, lap + window + search + 4 * wide + 1, (ago * rate).round() as u64)?;
        let eased = eased(&eased(&samples, wide), wide);
        let (mut from, mut most) = (lap + search, 0.0);
        for i in lap + 1..=lap + search {
            if eased[i - 1] < 0.0 && eased[i] >= 0.0 {
                let wave: f32 = eased[i..(i + search).min(eased.len())].iter().take_while(|s| **s >= 0.0).sum();
                // Of waves as large as each other the last.
                if wave >= most * 0.98 {
                    (from, most) = (i, wave.max(most));
                }
            }
        }
        let gain = db_to_gain(self.gain as f64) as f32;
        let at = |at: f64| {
            let i = (at as usize).min(eased.len() - 1);
            let next = eased[(i + 1).min(eased.len() - 1)];
            eased[i] + (next - eased[i]) * (at - i as f64) as f32
        };
        Some(
            (0..POINTS)
                .map(|k| {
                    let along = from as f64 + k as f64 * spacing;
                    let share = k as f32 / (POINTS - 1) as f32;
                    let mut y = at(along);
                    if lap > 0 {
                        let over = 1.0 - rest(share, lap as f32 / window as f32, Ends::Outer);
                        if over > 0.0 {
                            y += (at(along - window as f64) - y) * over;
                        }
                    }
                    let y = y * gain * rest(share, 0.06, ends);
                    y * held(y.abs())
                })
                .collect(),
        )
    }

    /// How many samples either side of one it is smoothed over, of a `window` drawn `spacing` apart.
    fn wide(&self, spacing: f64, window: usize) -> usize {
        (spacing * 0.5).max(self.smooth * self.smooth * window as f64 / 24.0).round() as usize
    }

    /// How high `count` bands, evenly spaced to the ear, stand now and at each moment of `past`.
    fn spectra(&self, past: &Past, count: usize) -> Vec<Vec<f32>> {
        let mut rows = self.heard.spectra(self.d.id, self.fall, past);
        if rows.is_empty() {
            rows = vec![vec![f32::MIN; (PITCHES_AN_OCTAVE * 10.0) as usize]; past.count + 1];
        }
        rows.iter().map(|row| self.bands(row, count)).collect()
    }

    /// How high `count` bands stand, 0 to 1, of the levels `row` has by their pitch: each as high as
    /// the highest in it.
    fn bands(&self, row: &[f32], count: usize) -> Vec<f32> {
        let pitch = |hz: f32| (hz / 20.0).log2() * PITCHES_AN_OCTAVE;
        let (low, high) = (pitch(self.low), pitch(self.high));
        let at = |p: f32| {
            let i = (p.max(0.0) as usize).min(row.len() - 2);
            row[i] + (row[i + 1] - row[i]) * (p - i as f32).clamp(0.0, 1.0)
        };
        let edge = |k: usize| low + (high - low) * k as f32 / count as f32;
        (0..count)
            .map(|k| {
                let (from, to) = (edge(k), edge(k + 1));
                let inside = row[(from.ceil().max(0.0) as usize).min(row.len())..].iter().take((to.floor() - from.ceil() + 1.0).max(0.0) as usize);
                self.height(inside.copied().fold(at((from + to) * 0.5), f32::max) - HIGHEST)
            })
            .collect()
    }

    /// How high a level stands that is so many dB from the highest.
    fn height(&self, db: f32) -> f32 {
        ((db + self.gain) / self.range + 1.0).clamp(0.0, 1.0)
    }

    /// How high `count` bars stand, and where each one's peak is: held for so long, then falling
    /// faster and faster. No peaks where they aren't held.
    fn bars(&self, count: usize, hold: f64) -> [Vec<f32>; 2] {
        let bars = self.spectra(&self.heard.past(0.0, 0), count).swap_remove(0);
        let mut peaks = vec![0f32; count];
        if hold > 0.0 {
            let past = self.heard.past(hold + v::PEAK_FALL, usize::MAX);
            for (k, row) in self.heard.spectra(self.d.id, 0.0, &past).iter().enumerate() {
                let ago = if k == 0 { 0.0 } else { past.ago(k - 1) };
                let fallen = ((ago - hold).max(0.0) / v::PEAK_FALL).powi(2) as f32;
                peaks.iter_mut().zip(self.bands(row, count)).for_each(|(peak, h)| *peak = f32::max(*peak, h - fallen));
            }
            peaks.iter_mut().zip(&bars).for_each(|(peak, bar)| *peak = f32::max(*peak, *bar));
        }
        [bars, peaks]
    }

    /// How loud `band` was `ago` seconds ago, 0 to 1.
    fn loud(&self, loudness: &Loudness, band: usize, ago: f64) -> f32 {
        let peak = (0..(WINDOW / LOOK) as usize).map(|k| loudness.at(ago + k as f64 * LOOK)).fold(1e-6, f32::max);
        self.height(20.0 * peak.log10() + LIFTS[band] - TOP)
    }

    /// How loud each of `count` looks into the past was, `LOOK` apart from now back.
    fn louds(&self, band: usize, count: usize) -> Option<Vec<f32>> {
        let loudness = self.heard.loudness(self.d.id, band, count as f64 * LOOK + WINDOW)?;
        Some((0..count).map(|k| self.loud(&loudness, band, k as f64 * LOOK)).collect())
    }

    /// How loud the sound is, falling back as it smooths, and then how much it rose at evenly
    /// spaced moments over the last `history` seconds: what ripples out.
    fn pulse(&self, history: f64) -> Vec<f32> {
        let looks = (history.max(self.fall) / LOOK) as usize + BEFORE;
        let Some(louds) = self.louds(self.band, looks) else { return vec![0.0; POINTS] };
        let level = louds.iter().enumerate().map(|(k, h)| if k == 0 { *h } else { h - (k as f64 * LOOK / self.fall.max(1e-6)) as f32 }).fold(0.0, f32::max);
        let rises = rises(&louds);
        let past = (0..POINTS - 1).map(|k| {
            let at = k as f64 / (POINTS - 2) as f64 * history / LOOK;
            let of = |i: usize| rises.get(i).copied().unwrap_or(0.0);
            of(at as usize) + (of(at as usize + 1) - of(at as usize)) * at.fract() as f32
        });
        std::iter::once(level).chain(past).collect()
    }

    /// The last `seconds` of the sound as a beam draws it, `loops` of it against a moment before or
    /// its left side against its right, `colors` from where it is slow to where it is fast.
    fn scope(&self, seconds: f64, loops: bool, colors: &[[f32; 3]]) -> Vec<Bead> {
        let rate = self.heard.rate();
        let window = (seconds * rate).max(8.0) as usize;
        let before = if loops { (rate * 0.0025) as usize } else { 0 };
        let wide = self.wide(0.0, window.min((rate * 0.05) as usize));
        let Some(sides) = self.heard.last_sides(self.d.id, window + before + 4 * wide, 0) else { return Vec::new() };
        let sides: Vec<[f32; 2]> = sides.collect();
        let [left, right] = [0, 1].map(|side| eased(&eased(&sides.iter().map(|s| s[side]).collect::<Vec<_>>(), wide), wide));
        let gain = db_to_gain(self.gain as f64) as f32;
        let at = |i: usize| {
            let [x, y] = if loops { [left[i + before], right[i]] } else { [(right[i] - left[i]) * 0.5, (left[i] + right[i]) * 0.5] };
            let (x, y) = (x * gain, y * gain);
            let held = held(x.hypot(y));
            [x * held, y * held]
        };
        let every = window.div_ceil(BEADS).max(1);
        let count = window / every;
        (1..count)
            .map(|k| (k, at((k - 1) * every), at(k * every)))
            .filter(|(_, from, to)| from != to)
            .map(|(k, from, to)| {
                let long = (to[0] - from[0]).hypot(to[1] - from[1]);
                let age = 1.0 - k as f32 / count as f32;
                // A beam lights what it goes over slowly more.
                let strength = (0.012 / long.max(1e-5)).clamp(0.12, 1.0) * (1.0 - age).sqrt();
                let along = if self.by_place() { 1.0 - age } else { (to[0].hypot(to[1]) * 1.2).min(1.0) };
                Bead { from, to, wide: 1.0, light: color_at(colors, along), strength, joined: true }
            })
            .collect()
    }

    fn by_place(&self) -> bool {
        self.d.choice(v::COLOR_BY) == v::PLACE
    }

    /// The sparks thrown over the last `history` seconds that still fly. Every so often in the song one
    /// may be, and is as the sound is loud then, many at once where it rises.
    fn sparks(&self, history: f64, density: f32, gravity: f32, round: bool, by_place: bool, colors: &[[f32; 3]]) -> Vec<Bead> {
        let song = self.heard.song();
        let mut beads = Vec::new();
        for (band, rate, [size, speed]) in [(1, 60f64, [1f32, 0.75f32]), (2, 130.0, [0.6, 0.9]), (3, 200.0, [0.4, 1.05])] {
            if self.band != 0 && self.band != band {
                continue;
            }
            let Some(louds) = self.louds(band, (history / LOOK) as usize + BEFORE) else { continue };
            let rises = rises(&louds);
            let last = (song * rate).floor() as i64;
            for slot in (last - (history * rate) as i64..=last).rev() {
                let ago = song - slot as f64 / rate;
                let look = (ago / LOOK) as usize;
                let (Some(loud), Some(rise)) = (louds.get(look), rises.get(look)) else { continue };
                let luck = |k: u32| chance(slot, band as u32, k);
                let thrown = (1.2 * loud * loud + 12.0 * rise * rise) * density * 2.0 + luck(0);
                for n in 0..thrown as u32 {
                    let luck = |k: u32| chance(slot, band as u32 * 64 + n + 1, k);
                    let life = history * (0.35 + 0.65 * luck(1) as f64);
                    let age = (ago / life) as f32;
                    if age >= 1.0 || beads.len() >= BEADS {
                        continue;
                    }
                    let push = speed * (0.25 + 0.75 * luck(2)) * (0.35 + 0.65 * loud);
                    let turn = luck(3) * std::f32::consts::TAU;
                    let sway = (luck(4) - 0.5) * 1.6;
                    let at = |seconds: f64| {
                        // Thrown hard and slowed down by the air.
                        let far = push * (1.0 - (-2.6 * seconds / history.sqrt()).exp()) as f32;
                        let t = (seconds / history) as f32;
                        let fallen = gravity * t * t;
                        if round {
                            let (sin, cos) = (turn + sway * t).sin_cos();
                            [cos * far, sin * far - fallen]
                        } else {
                            [luck(5) * 2.0 - 1.0 + sway * 0.25 * (t * 3.0 + turn).sin() * t, far * 2.0 - 1.0 - fallen * 2.0]
                        }
                    };
                    let place = if by_place { (band - 1) as f32 / 2.0 } else { (loud * (1.0 - age * 0.5)).min(1.0) };
                    let twinkle = 0.75 + 0.25 * (age * 40.0 * luck(6) + turn).sin();
                    let strength = (1.0 - age).powf(1.3) * twinkle * (0.6 + 1.2 * loud);
                    beads.push(Bead { from: at((ago - 0.012).max(0.0)), to: at(ago), wide: size * (0.5 + luck(7)) * (1.0 - 0.6 * age), light: color_at(colors, place), strength, joined: false });
                }
            }
        }
        beads
    }
}

/// How many looks before a moment say what it rose over.
const BEFORE: usize = 32;

/// What keeps something `far` from the middle within 1: nearing it, it goes on more and more slowly.
fn held(far: f32) -> f32 {
    if far > 0.7 { (0.7 + 0.3 * ((far - 0.7) / 0.3).tanh()) / far } else { 1.0 }
}

/// How much louder each of `louds`, the latest first, is than it had been.
fn rises(louds: &[f32]) -> Vec<f32> {
    let before = |i: usize| {
        let part = &louds[(i + 4).min(louds.len())..(i + BEFORE).min(louds.len())];
        if part.is_empty() { 1.0 } else { part.iter().sum::<f32>() / part.len() as f32 }
    };
    louds.iter().enumerate().map(|(i, h)| ((h - before(i)) * 1.6).clamp(0.0, 1.0)).collect()
}

/// A number from 0 to 1 that is anything, the same every time for the same three.
fn chance(slot: i64, of: u32, k: u32) -> f32 {
    let mut h = (slot as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ ((of as u64) << 32 | k as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    h = (h ^ (h >> 31)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((h ^ (h >> 31)) >> 40) as f32 / (1u64 << 24) as f32
}

/// The mean over `wide` samples either side of each, but the first and last that have fewer.
fn eased(samples: &[f32], wide: usize) -> Vec<f32> {
    let mut sums = vec![0f64];
    for s in samples {
        sums.push(sums[sums.len() - 1] + *s as f64);
    }
    let across = 2 * wide + 1;
    (0..samples.len().saturating_sub(2 * wide)).map(|i| ((sums[i + across] - sums[i]) / across as f64) as f32).collect()
}

/// Heights with the small steps between neighbours evened out.
fn softened(heights: &[f32]) -> Vec<f32> {
    let at = |i: isize| heights[i.clamp(0, heights.len() as isize - 1) as usize];
    (0..heights.len() as isize).map(|i| (at(i - 2) + 4.0 * at(i - 1) + 6.0 * at(i) + 4.0 * at(i + 1) + at(i + 2)) / 16.0).collect()
}

/// `count` points along a smooth curve through `heights`.
fn eased_through(heights: &[f32], count: usize) -> Vec<f32> {
    let of = |i: isize| heights[i.clamp(0, heights.len() as isize - 1) as usize];
    (0..count)
        .map(|k| {
            let at = k as f32 / (count - 1) as f32 * (heights.len() - 1) as f32;
            let (i, t) = (at as isize, at.fract());
            let [a, b, c, d] = [of(i - 1), of(i), of(i + 1), of(i + 2)];
            (b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)))).clamp(0.0, 1.0)
        })
        .collect()
}

/// A terrain's ridge of a spectrum: its peaks standing out more, and down to the ground at its ends.
fn ridge(heights: &[f32], mirrored: bool) -> Vec<f32> {
    let ends = if mirrored { Ends::Outer } else { Ends::Both };
    let points = eased_through(&softened(heights), RIDGE);
    points.iter().enumerate().map(|(k, h)| h.powf(1.5) * rest(k as f32 / (RIDGE - 1) as f32, 0.3, ends)).collect()
}

/// Between a colour's values, as light, and Oklab's, in which what lies between two colours is as
/// bright and as full as they are.
fn to_lab(light: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = light;
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s, 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s, 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s]
}

fn from_lab([l, a, b]: [f32; 3]) -> [f32; 3] {
    let x = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let y = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let z = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    [4.076_741_7 * x - 3.307_711_6 * y + 0.230_969_94 * z, -1.268_438 * x + 2.609_757_4 * y - 0.341_319_4 * z, -0.004_196_086_3 * x - 0.703_418_6 * y + 1.707_614_7 * z].map(|c| c.clamp(0.0, 1.0))
}

/// The colour `at` of the way through `colors`.
fn color_at(colors: &[[f32; 3]], at: f32) -> [f32; 3] {
    let at = at.clamp(0.0, 1.0) * (colors.len() - 1) as f32;
    let (i, t) = (at as usize, at.fract());
    let next = colors[(i + 1).min(colors.len() - 1)];
    std::array::from_fn(|k| colors[i][k] + (next[k] - colors[i][k]) * t)
}

impl Visual {
    /// Fills its rows by `of`, what it draws so many seconds ago: now, and at moments of the last
    /// `trail` seconds.
    fn trail(&mut self, listener: &Listener, trail: f64, of: impl Fn(f64) -> Option<Vec<f32>>) {
        let past = listener.heard.past(trail, TRAILS);
        let agos = std::iter::once(0.0).chain((0..past.count).filter(|_| trail > 0.0).map(|k| past.ago(k)));
        let rows = agos.map(|ago| of(ago).unwrap_or_else(|| vec![0.0; POINTS])).collect();
        self.lines(rows, &past, trail);
    }

    /// Takes on rows as `rows` does, each a line, and after its points how far it goes at most: the
    /// pixels it doesn't reach are passed over by that.
    fn lines(&mut self, mut rows: Vec<Vec<f32>>, past: &Past, trail: f64) {
        for row in &mut rows {
            row.push(row.iter().fold(0.0, |most, y| y.abs().max(most)));
        }
        self.rows(rows, past, trail);
    }

    /// Takes on rows, one of now and those of the moments of `past`, the oldest `history` seconds ago.
    fn rows(&mut self, rows: Vec<Vec<f32>>, past: &Past, history: f64) {
        self.row = rows[0].len();
        self.values = rows.concat().into();
        self.ages = [past.latest, past.apart].map(|s| (s / history.max(1e-3)) as f32);
    }

    /// Its colours as light, evenly from the first through the second to the third.
    fn colors(&self) -> Vec<[f32; 3]> {
        let labs = self.colors.map(|c| to_lab(c.map(linear_from_gamma)));
        (0..COLORS).map(|k| from_lab(color_at(&labs, k as f32 / (COLORS - 1) as f32))).collect()
    }

    /// How thick its lines are in a picture `height` high: up to 40 pixels of a 1080-line one, the
    /// thin ones over most of the knob.
    fn line(&self, height: f32) -> f32 {
        (40.0 * self.thickness * self.thickness).max(1.0) * height / 1080.0
    }

    /// Half its size in a picture `size` big, in pixels.
    fn half(&self, size: [f32; 2]) -> [f32; 2] {
        [self.size[0] * size[0] * 0.5, self.size[1] * size[1] * 0.5]
    }

    /// Its middle in a picture `size` big, from the top left.
    fn middle(&self, size: [f32; 2]) -> [f32; 2] {
        [size[0] * 0.5 * (1.0 + self.center[0]), size[1] * 0.5 * (1.0 - self.center[1])]
    }

    /// Its numbers for the shader, drawn into a picture `size` pixels big.
    fn uniform(&self, size: [f32; 2]) -> Vec<f32> {
        let flag = |on: bool| if on { 1.0 } else { 0.0 };
        let (sin, cos) = self.rotation.sin_cos();
        let ([x, y], [across, up]) = (self.middle(size), self.half(size));
        let rows = self.values.len() / self.row.max(1);
        #[rustfmt::skip]
        let mut out = vec![
            self.form as usize as f32, self.row as f32, rows as f32, size[1] / 1080.0,
            x, y, across, up,
            cos, sin, self.line(size[1]), self.thickness,
            flag(self.round), flag(self.blocks), flag(self.mirror[0]), flag(self.mirror[1]),
            self.corner, self.inner, self.fill, flag(self.stands),
            self.ages[0], self.ages[1], self.drift, self.depth,
            self.rings, flag(self.by_place), 0.0, 0.0,
        ];
        out.extend(self.colors().iter().flat_map(|c| [c[0], c[1], c[2], 0.0]));
        out
    }

    /// Its beads for the shader: the ends of each in pixels of a picture `size` big from the top left,
    /// its colour, how strong and half how thick it is, below 0 where it is joined.
    fn instances(&self, size: [f32; 2]) -> Vec<f32> {
        let (sin, cos) = self.rotation.sin_cos();
        let ([x, y], half) = (self.middle(size), self.half(size));
        let round = half[0].min(half[1]);
        let half = if self.stretches { half } else { [round; 2] };
        let at = |p: [f32; 2]| {
            let (px, py) = (p[0] * half[0], p[1] * half[1]);
            [x + px * cos + py * sin, y + px * sin - py * cos]
        };
        let line = self.line(size[1]) * 0.5;
        self.beads
            .iter()
            .flat_map(|b| {
                let ([ax, ay], [bx, by]) = (at(b.from), at(b.to));
                // What is thinner than a pixel is as much fainter.
                let thick = b.wide * line;
                [ax, ay, bx, by, b.light[0], b.light[1], b.light[2], b.strength * (thick / 0.5).min(1.0), thick.max(0.5) * if b.joined { -1.0 } else { 1.0 }]
            })
            .collect()
    }
}

/// The Visualizer's passes.
pub(super) struct Shader {
    form: Fragment,
    beads: Scatter,
    shine: Fragment,
    lay: Fragment,
}

impl Shader {
    pub fn new(passes: &Passes) -> Self {
        let shader = passes.shader("visual", include_str!("visual.wgsl"));
        let pass = |name: &str, frames: usize, depth: Depth| passes.fragment(&shader, name, frames, depth);
        let beads = passes.scattering(&shader, ["vs_bead", "fs_bead"], &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32]);
        Self { form: pass("fs_form", 1, Depth::Light), beads, shine: pass("fs_shine", 1, Depth::Light), lay: pass("fs_lay", 4, Depth::Picture) }
    }

    pub fn run(&self, passes: &Passes, encoder: &mut wgpu::CommandEncoder, picture: &Picture, visual: &Visual) -> Picture {
        let size = picture.size.map(|s| s as f32);
        let form = if visual.form == Form::Beads {
            passes.scatter(encoder, &self.beads, &size, &visual.instances(size), visual.beads.len(), picture.size)
        } else {
            passes.run(encoder, &self.form, &visual.uniform(size), &[&passes.values(&visual.values, visual.row)], picture.size)
        };
        // Its glow, at half the size.
        let glow = if visual.glow > 0.0 {
            let light = passes.run(encoder, &self.shine, &[], &[&form], picture.size.map(|s| s.div_ceil(2)));
            passes.spread(encoder, &light, visual.glow_size * size[1] / 1080.0 / 2.0)
        } else {
            form.clone()
        };
        let flag = |on: bool| if on { 1.0 } else { 0.0 };
        let numbers = [picture.mix, flag(picture.premultiplied), flag(visual.keeps), visual.opacity, visual.glow * 2.0];
        picture.made(passes.run(encoder, &self.lay, &numbers, &[&picture.a, &picture.b, &form, &glow], picture.size))
    }
}
