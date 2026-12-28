//! The Compressor's, Multiband's and Saturator's automatic makeup: it brings what they let out back to
//! the loudness of what came in, as Ma, De Man, Pestana, Black and Reiss set it ("the loudness difference
//! between the input and output of the DRC, measured following the EBU loudness standard", JAES
//! 2015), the input and the compressed signal (before any makeup) both measured as BS.1770 does
//! (`meter::KPower`). See docs/research/dynamics-and-crossovers.md for why it is set as it is.
//!
//! It only ever uses what it has heard so far, so it makes its device no later than it was.

use super::meter::{ABSOLUTE_GATE, KPower, lufs};

/// The steps of 100 ms a block of BS.1770 spans (400 ms), a block ending at every step.
const BLOCK: usize = 4;
/// How long (its time constant, in seconds of what counted) it remembers how loud the two were:
/// long against the 3 s of the short-term loudness, so it doesn't follow how hard each passage is
/// compressed and undo it, as Ma et al. warn a makeup that moves with time does.
const MEMORY: f64 = 10.0;
/// How quickly (time constant, in seconds) the makeup glides to what the measurement says, once
/// it has measured for `WARM` steps; quicker before, from a tenth of it, so a fresh measurement
/// (a new device, or settings just changed) is followed at once rather than a few seconds late.
const GLIDE: f64 = 1.0;
const WARM: f64 = 10.0;
/// A step whose block is this many LU under the loudness of what it remembers doesn't count, nor
/// one whose block is under BS.1770's absolute gate: a pause, a tail or silence holds the makeup
/// where it is.
const RELATIVE_GATE: f64 = -20.0;
/// The most it makes up, in dB; and, for a device that can come out louder than it went in, takes off.
pub const MOST: f64 = 24.0;

pub struct AutoMakeup {
    dry: KPower,
    wet: KPower,
    /// The power in of the last steps, the newest at `next - 1`, and how many there are since it
    /// started measuring.
    steps: [f64; BLOCK],
    next: usize,
    count: usize,
    /// The powers in and out of the steps that counted, each the older weighed down by `forget` a
    /// step, and how many steps they are worth.
    sums: [f64; 2],
    weight: f64,
    forget: f64,
    /// While the settings that change what it lets out are being changed, and samples since
    /// they last were: once they have stayed for a block, it measures afresh.
    moved: bool,
    still: usize,
    block: usize,
    /// What the measurement asks for and the makeup now, in dB.
    target: f64,
    gain: f64,
    glide: f64,
    /// The least it makes up, in dB.
    least: f64,
    rate: f64,
}

impl AutoMakeup {
    pub fn new(rate: f64) -> Self {
        let dry = KPower::new(rate);
        Self {
            wet: dry.clone(),
            dry,
            steps: [0.0; BLOCK],
            next: 0,
            count: 0,
            sums: [0.0; 2],
            weight: 0.0,
            forget: (-0.1 / MEMORY).exp(),
            moved: false,
            still: 0,
            block: (rate * 0.1 * BLOCK as f64).round() as usize,
            target: 0.0,
            gain: 0.0,
            glide: 0.0,
            least: 0.0,
            rate,
        }
    }

    /// One that turns down too what comes out louder than it went in.
    pub fn either_way(rate: f64) -> Self {
        Self { least: -MOST, ..Self::new(rate) }
    }

    /// Before a block of `len` samples: whether the settings that change what it lets out (not the
    /// makeup's own trim) moved in it.
    pub fn settings(&mut self, moved: bool, len: usize) {
        if moved {
            self.moved = true;
            self.still = 0;
        } else if self.moved {
            self.still += len;
            if self.still >= self.block {
                self.moved = false;
                self.restart();
            }
        }
    }

    /// It heard nothing for `samples`: no step of that counts, and the makeup is as far on its way.
    pub fn rested(&mut self, samples: u32) {
        self.settings(false, samples as usize);
        let ended = self.dry.skip(samples as usize);
        self.wet.skip(samples as usize);
        for _ in 0..ended.min(BLOCK) {
            self.steps[self.next] = 0.0;
            self.next = (self.next + 1) % BLOCK;
            self.count = (self.count + 1).min(BLOCK);
        }
        self.gain = self.target + (self.gain - self.target) * (1.0 - self.glide).powf(samples as f64);
    }

    /// Measures afresh from the next step: what it heard with other settings counts no more. The
    /// makeup glides on from where it is.
    fn restart(&mut self) {
        self.count = 0;
        self.sums = [0.0; 2];
        self.weight = 0.0;
    }

    /// Takes a frame of what came in (as late as what goes out) and of what goes out before any
    /// makeup; gives the makeup for that frame, as a gain.
    pub fn next(&mut self, dry: [f64; 2], wet: [f64; 2]) -> f64 {
        if let (Some(dry), Some(wet)) = (self.dry.feed(dry), self.wet.feed(wet)) {
            self.step([dry, wet]);
        }
        self.gain += (self.target - self.gain) * self.glide;
        if (self.target - self.gain).abs() < 1e-9 {
            self.gain = self.target;
        }
        super::dsp::db_to_gain(self.gain)
    }

    /// A step of 100 ms, its K-weighted power in and out.
    fn step(&mut self, powers: [f64; 2]) {
        self.steps[self.next] = powers[0];
        self.next = (self.next + 1) % BLOCK;
        self.count = (self.count + 1).min(BLOCK);
        // Whether the step counts goes by the block of 400 ms it ends, as BS.1770 gates; what
        // counts is the step, so every sample counts once. Nothing counts before a whole block,
        // as there is no momentary loudness before one: the first 300 ms of a fresh device are its
        // attack from rest, which would weigh on what it makes up for seconds after.
        let block = self.steps.iter().sum::<f64>() / BLOCK as f64;
        let loudness = lufs(block);
        let quiet = self.count < BLOCK || loudness <= ABSOLUTE_GATE || (self.weight > 0.0 && loudness < lufs(self.sums[0] / self.weight) + RELATIVE_GATE);
        if quiet {
            return;
        }
        self.sums = [self.sums[0] * self.forget + powers[0], self.sums[1] * self.forget + powers[1]];
        self.weight = self.weight * self.forget + 1.0;
        let glide = GLIDE * (self.weight / WARM).clamp(0.1, 1.0);
        self.glide = 1.0 - (-1.0 / (glide * self.rate)).exp();
        self.target = (10.0 * (self.sums[0] / self.sums[1].max(1e-30)).log10()).clamp(self.least, MOST);
    }

    /// The makeup now, in dB.
    pub fn db(&self) -> f64 {
        self.gain
    }
}
