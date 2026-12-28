//! Samples read at any pitch, for every instrument that plays them (the Polysynth's Sample and
//! Granular oscillators, the Sampler): what one holds between its frames (`read_frames`), its halvings
//! for playing it higher without what is above the output's Nyquist frequency folding back
//! (`SampleMips`), and a loop of it to go round without a seam (`Loop`). Reading allocates nothing;
//! what is read is made beforehand, off the audio thread.

use std::sync::{Arc, Mutex, OnceLock};

use super::oversample::{halve, kaiser};
use crate::audio_data::AudioBuffer;

/// A sample at its own rate and at each half of it, for playing it higher without what it holds
/// above the output's Nyquist frequency folding back.
pub struct SampleMips {
    whole: Arc<AudioBuffer>,
    halved: Vec<[Vec<f32>; 2]>,
    /// Both sides are the same, so one is read for both.
    mono: bool,
}

/// The most times a sample is halved: read 64 times as fast.
const HALVINGS: usize = 6;
/// What a place in a sample is multiplied by for the same in each halving.
const HALVED: [f64; HALVINGS + 1] = [1.0, 0.5, 0.25, 0.125, 0.0625, 0.03125, 0.015625];

impl SampleMips {
    pub fn build(buffer: &Arc<AudioBuffer>) -> Self {
        let mut mips = Self::whole(buffer);
        while mips.halved.len() < HALVINGS && mips.level(mips.halved.len())[0].len() > 64 {
            let next = mips.level(mips.halved.len()).map(halve);
            mips.halved.push(next);
        }
        mips
    }

    /// The sample alone, for one never played much higher than it was recorded.
    pub fn whole(buffer: &Arc<AudioBuffer>) -> Self {
        Self { whole: buffer.clone(), halved: Vec::new(), mono: buffer.left[..] == buffer.right[..] }
    }

    /// Both sides halved `level` times.
    fn level(&self, level: usize) -> [&[f32]; 2] {
        match level.checked_sub(1) {
            None => [&self.whole.left, &self.whole.right],
            Some(half) => [&self.halved[half][0], &self.halved[half][1]],
        }
    }

    pub fn buffer(&self) -> &Arc<AudioBuffer> {
        &self.whole
    }

    /// Both sides at `pos` (in the sample's own frames) when it moves `step` of them a sample: from
    /// the halving that holds no more than a frame a step, crossfaded with the next fuller one so the
    /// choice never jumps.
    pub fn read<const TAPS: usize>(&self, kernel: &Kernel<TAPS>, pos: f64, step: f64) -> (f64, f64) {
        self.read_up(kernel, pos, octaves(step))
    }

    /// The same, `up` being how many octaves up that is, for one that goes on moving as fast.
    pub fn read_up<const TAPS: usize>(&self, kernel: &Kernel<TAPS>, pos: f64, up: f64) -> (f64, f64) {
        let x = up.min(self.halved.len() as f64);
        let level = x.ceil() as usize;
        let fuller = (level as f64 - x).clamp(0.0, 1.0);
        let at = |l: usize| {
            let (sides, pos) = (self.level(l), pos * HALVED[l]);
            if self.mono {
                let one = read_side(kernel, sides[0], pos);
                return (one, one);
            }
            read_frames(kernel, sides, pos)
        };
        let (l, r) = at(level);
        if level == 0 || fuller < 1e-3 {
            return (l, r);
        }
        let (fl, fr) = at(level - 1);
        (l + (fl - l) * fuller, r + (fr - r) * fuller)
    }
}

/// How many octaves higher than it was recorded a sample moving `step` frames a sample is heard, 0 for one
/// that is no higher.
pub fn octaves(step: f64) -> f64 {
    step.max(1.0).log2()
}

/// How many places between two frames a `Kernel` holds weights for.
const PLACES: usize = 256;

/// The weights of the `TAPS` frames around each place between two of them: a windowed sinc. Through
/// the four frames of a cubic, a sample played lower than recorded got the mirror image of its top
/// over it, a hat at half its speed at -22 dB, and lost 2 dB of the top itself.
pub struct Kernel<const TAPS: usize>(Box<[[f64; TAPS]; PLACES + 1]>);

impl<const TAPS: usize> Kernel<TAPS> {
    /// Cutting at `cut` of the frames' own Nyquist frequency, a little under it for the slope of so
    /// few frames, under `window` (from its middle at 0 to its edges at 1).
    fn new(cut: f64, window: impl Fn(f64) -> f64) -> Self {
        let mut table = Box::new([[0.0; TAPS]; PLACES + 1]);
        for (place, weights) in table.iter_mut().enumerate() {
            for (k, w) in weights.iter_mut().enumerate() {
                let x = k as f64 - (TAPS / 2 - 1) as f64 - place as f64 / PLACES as f64;
                let turn = std::f64::consts::PI * cut * x;
                let sinc = if x == 0.0 { 1.0 } else { turn.sin() / turn };
                *w = sinc * window((2.0 * x / TAPS as f64).abs());
            }
            let sum: f64 = weights.iter().sum();
            weights.iter_mut().for_each(|w| *w /= sum);
        }
        Self(table)
    }
}

/// For many readings at once, as grains and unisons are: 0.8 dB down at 18 kHz of a sample at 48 kHz,
/// the mirror image of its top 60 dB down.
pub fn quick() -> &'static Kernel<12> {
    static QUICK: OnceLock<Kernel<12>> = OnceLock::new();
    QUICK.get_or_init(|| Kernel::new(0.92, |x| 0.5 + 0.5 * (std::f64::consts::PI * x).cos()))
}

/// For a sample as good as it was recorded: level to 18 kHz, 0.5 dB down at 20, any image 86 dB down.
pub fn fine() -> &'static Kernel<24> {
    static FINE: OnceLock<Kernel<24>> = OnceLock::new();
    FINE.get_or_init(|| Kernel::new(0.95, |x| kaiser(x, 8.0)))
}

/// Both sides of a sample at `pos`, between its frames (see `Kernel`); silence past either end.
pub fn read_frames<const TAPS: usize>(kernel: &Kernel<TAPS>, [left, right]: [&[f32]; 2], pos: f64) -> (f64, f64) {
    let between = Between::new(kernel, pos);
    (between.of(left), between.of(right))
}

/// One side of it alone.
fn read_side<const TAPS: usize>(kernel: &Kernel<TAPS>, side: &[f32], pos: f64) -> f64 {
    Between::new(kernel, pos).of(side)
}

/// A place between frames: the first of those around it, and the weights either side of it with how far
/// it is from the one to the other.
struct Between<'a, const TAPS: usize> {
    from: isize,
    weights: [&'a [[f64; 4]]; 2],
    t: f64,
}

impl<'a, const TAPS: usize> Between<'a, TAPS> {
    #[inline]
    fn new(kernel: &'a Kernel<TAPS>, pos: f64) -> Self {
        let whole = pos.floor();
        let place = (pos - whole) * PLACES as f64;
        let at = place as usize;
        let weights = [&kernel.0[at.min(PLACES)], &kernel.0[(at + 1).min(PLACES)]].map(|w| w.as_chunks().0);
        Self { from: whole as isize - (TAPS / 2 - 1) as isize, weights, t: place.fract() }
    }

    /// What `side` is there.
    #[inline]
    fn of(&self, side: &[f32]) -> f64 {
        match usize::try_from(self.from).ok().and_then(|from| side.get(from..from + TAPS)) {
            Some(near) => self.add(near),
            None => {
                let near: [f32; TAPS] = std::array::from_fn(|k| usize::try_from(self.from + k as isize).ok().and_then(|i| side.get(i)).copied().unwrap_or(0.0));
                self.add(&near)
            }
        }
    }

    /// The frames around it by their weights, added up: in one go and in four sums side by side, as the
    /// processor does it. Laid out first, the frames took twice as long as the sum.
    #[inline]
    fn add(&self, near: &[f32]) -> f64 {
        let ([a, b], mut sums) = (self.weights, [0.0; 4]);
        for ((near, a), b) in near.as_chunks::<4>().0.iter().zip(a).zip(b) {
            for k in 0..4 {
                sums[k] += near[k] as f64 * (a[k] + (b[k] - a[k]) * self.t);
            }
        }
        sums.iter().sum::<f64>()
    }
}

/// The halvings made, each holding the sample they are of.
static SAMPLE_MIPS: Mutex<Vec<Arc<SampleMips>>> = Mutex::new(Vec::new());

/// Builds (or finds) a sample's halvings. Call from the UI or when preparing a render, never from the
/// audio thread.
pub fn ensure_sample_mips(buffer: &Arc<AudioBuffer>) -> Arc<SampleMips> {
    if let Some(mips) = sample_mips(buffer) {
        return mips;
    }
    let mips = Arc::new(SampleMips::build(buffer));
    let mut cache = SAMPLE_MIPS.lock().unwrap_or_else(|e| e.into_inner());
    // Those whose sample nothing but its halvings holds any more go.
    cache.retain(|m| Arc::strong_count(&m.whole) > 1);
    cache.push(mips.clone());
    mips
}

/// A sample's ready halvings, without waiting: the audio thread gets None while they're being built.
pub fn sample_mips(buffer: &Arc<AudioBuffer>) -> Option<Arc<SampleMips>> {
    let cache = SAMPLE_MIPS.try_lock().ok()?;
    cache.iter().find(|m| Arc::ptr_eq(&m.whole, buffer)).cloned()
}

/// How a loop goes round.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Round {
    /// From its start to its end, over and over.
    Forward,
    /// To its end, back to its start and so on.
    PingPong,
}

/// Where a sample loops: from frame `start` up to `end`, its last `fade` frames crossfaded with
/// those before its start.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct LoopAt {
    pub start: usize,
    pub end: usize,
    pub fade: usize,
    pub round: Round,
}

/// The shortest a loop is, in frames.
pub const SHORTEST_LOOP: usize = 4;

/// A sample's loop laid out to be read round: a round of it, crossfaded, with as much of the rounds
/// before and after it as reading at any pitch reaches. So nothing changes where one round goes over
/// into the next, however few frames the loop has and even at the very end of its file, where what
/// is after it is silence.
pub struct Loop {
    laid: SampleMips,
    /// How many frames a round is.
    length: f64,
    /// How far into the first round the sample itself is played before going over to this.
    enter: f64,
    /// Whether it comes back the way it went.
    back: bool,
}

/// How far either side of a frame anything is read or filtered from, the halvings' own filters with
/// it (31 frames of each one before).
const REACH: usize = 2560;

impl Loop {
    /// Lays out the loop of `buffer` at `at`; none where there is too little of it.
    pub fn build(buffer: &AudioBuffer, at: LoopAt) -> Option<Self> {
        let end = at.end.min(buffer.len());
        let frames = end.checked_sub(at.start).filter(|n| *n >= SHORTEST_LOOP)?;
        let sides = [&buffer.left[..], &buffer.right[..]];
        let fade = if at.round == Round::Forward { at.fade.min(at.start).min(frames) } else { 0 };
        let alike = if fade > 0 { alike(sides.map(|s| &s[end - fade..end]), sides.map(|s| &s[at.start - fade..at.start])) } else { 0.0 };
        let round = sides.map(|side| {
            let mut round = side[at.start..end].to_vec();
            if at.round == Round::PingPong {
                round.extend(side[at.start + 1..end - 1].iter().rev());
            }
            for (k, x) in round[frames - fade..frames].iter_mut().enumerate() {
                let (out, back) = crossfade((k as f64 + 0.5) / fade as f64, alike);
                *x = (*x as f64 * out + side[at.start - fade + k] as f64 * back) as f32;
            }
            round
        });
        let length = round[0].len();
        // The first of what is laid out is `REACH` frames before the round.
        let from = length - REACH % length;
        let [left, right] = round.map(|round| round.iter().cycle().skip(from).take(length + 2 * REACH).copied().collect());
        // Where both hold the same as far as reading reaches; a loop too short for that is left to
        // start in here, where at least what comes after is right.
        let enter = if frames - fade >= 2 * REACH { REACH } else { 0 };
        Some(Self { laid: SampleMips::build(&Arc::new(AudioBuffer::bare(buffer.rate, left, right))), length: length as f64, enter: enter as f64, back: at.round == Round::PingPong })
    }

    pub fn length(&self) -> f64 {
        self.length
    }

    /// How far past the loop's start the sample itself is played before going over to the loop.
    pub fn enter(&self) -> f64 {
        self.enter
    }

    /// How far past the loop's start the sample is `pos` frames into a round.
    pub fn shown(&self, pos: f64) -> f64 {
        if self.back { pos.min(self.length - pos) } else { pos }
    }

    /// Both sides `pos` frames (0 to its length) into a round, moving `step` a sample.
    pub fn read<const TAPS: usize>(&self, kernel: &Kernel<TAPS>, pos: f64, step: f64) -> (f64, f64) {
        self.laid.read(kernel, pos + REACH as f64, step)
    }
}

/// How alike two stretches of sound are, from 0 (nothing to do with one another) to 1 (the same).
fn alike(a: [&[f32]; 2], b: [&[f32]; 2]) -> f64 {
    let (mut both, mut of_a, mut of_b) = (0.0, 0.0, 0.0);
    for (a, b) in a.iter().zip(&b) {
        for (a, b) in a.iter().zip(*b) {
            let (a, b) = (*a as f64, *b as f64);
            both += a * b;
            of_a += a * a;
            of_b += b * b;
        }
    }
    if of_a * of_b > 0.0 { (both / (of_a * of_b).sqrt()).clamp(0.0, 1.0) } else { 0.0 }
}

/// How loud what goes and what comes are `t` of the way (0 to 1) through a crossfade of two sounds so
/// much `alike`: as loud together all the way, where the same sound twice would swell by 3 dB at a
/// crossfade for two others, and those would dip by as much at one for it.
pub fn crossfade(t: f64, alike: f64) -> (f64, f64) {
    let (come, go) = (t.clamp(0.0, 1.0) * std::f64::consts::FRAC_PI_2).sin_cos();
    let level = 1.0 / (1.0 + 2.0 * alike * come * go).sqrt();
    (go * level, come * level)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crossfade_is_as_loud_all_the_way_however_alike_the_two_are() {
        for alike in [0.0, 0.3, 0.8, 1.0] {
            assert_eq!(crossfade(0.0, alike), (1.0, 0.0));
            for k in 0..=20 {
                let (go, come) = crossfade(k as f64 / 20.0, alike);
                // The power of two sounds added that are so much alike.
                let power = go * go + come * come + 2.0 * alike * go * come;
                assert!((power - 1.0).abs() < 1e-9, "{alike} alike, {k}: {power}");
            }
        }
    }

    #[test]
    fn a_sample_with_both_sides_the_same_reads_as_one_whose_sides_differ() {
        let side: Vec<f32> = (0..4000).map(|i| (0.21 * i as f32).sin() * 0.7).collect();
        // The other differs only past where it is read.
        let mut other = side.clone();
        other[3999] += 0.5;
        let of = |right: Vec<f32>| SampleMips::build(&Arc::new(AudioBuffer::bare(48000, side.clone(), right)));
        let (one, two) = (of(side.clone()), of(other));
        assert!(one.mono && !two.mono);
        for (pos, step) in [(0.0, 1.0), (2.3, 0.4), (700.77, 1.0), (801.5, 1.7), (1200.1, 5.0)] {
            assert_eq!(one.read(quick(), pos, step), two.read(quick(), pos, step), "{pos} at {step}");
        }
    }

    #[test]
    fn a_loop_holds_the_samples_it_goes_round_in() {
        // On a crest where the loop starts, so many frames long: it goes on over the loop's end as
        // it began.
        let wave = |length: f64| {
            let side: Vec<f32> = (0..9000).map(|i| (0.5 * (std::f64::consts::TAU * 70.0 * (i as f64 - 1000.0) / length).cos()) as f32).collect();
            AudioBuffer::bare(48000, side.clone(), side.iter().map(|v| -v).collect())
        };
        let (round, to_and_fro) = (wave(7000.0), wave(6999.0));
        let kernel = fine();
        let forward = Loop::build(&round, LoopAt { start: 1000, end: 8000, fade: 0, round: Round::Forward }).unwrap();
        let back = Loop::build(&to_and_fro, LoopAt { start: 1000, end: 8000, fade: 0, round: Round::PingPong }).unwrap();
        assert_eq!((forward.length(), back.length()), (7000.0, 13998.0), "to and fro neither end is played twice");
        for (of, sound) in [(&forward, &round), (&back, &to_and_fro)] {
            for k in [0, 1, 6999] {
                let (l, r) = of.read(kernel, k as f64, 1.0);
                assert!((l - sound.left[1000 + k] as f64).abs() < 1e-4 && (l + r).abs() < 1e-9, "frame {k}: {l}");
            }
        }
        let (l, _) = back.read(kernel, 7010.0, 1.0);
        assert!((l - to_and_fro.left[7988] as f64).abs() < 1e-4, "and back: {l}");
        assert_eq!((back.shown(6999.0), back.shown(7000.0), forward.shown(6999.0)), (6999.0, 6998.0, 6999.0));
        assert!(Loop::build(&round, LoopAt { start: 8999, end: 9000, fade: 0, round: Round::Forward }).is_none());
    }
}
