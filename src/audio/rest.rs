//! Devices rest while there is nothing to hear of them, whether the song plays or not: one that
//! no sound goes into and none comes out of is not run until some does, or a note comes. Before it
//! rests what is inside it has to be over too, which each device says how long takes
//! (`Effect::rests`, `Instrument::rests`): echoes still on their way, a compressor letting go. Plugins
//! have rules of their own for that (`plugin::resting`).

use super::dsp::{Context, SLICE};

/// Below this, 120 dB under full scale, a block is silence.
pub const SILENT: f32 = 1e-6;
/// After its settings moved while it rested, a device is run every so many slices, so many times: they
/// glide to where they are, and its next sound doesn't begin with how it was set before.
const EVERY: u64 = 8;
const CATCHES_UP: u32 = 24;
/// How many samples a new device is run for before it may rest: it sets itself up in its first blocks.
const SETS_UP: u32 = 64 * SLICE as u32;

/// When a device may rest, in seconds.
#[derive(Clone, Copy, Debug)]
pub struct After {
    /// Since something last went into it.
    pub fed: f64,
    /// Since something last came out of it.
    pub heard: f64,
}

impl After {
    /// For one that has nothing in it `fed` seconds after its last sound went in.
    pub fn fed(fed: f64) -> Self {
        Self { fed, heard: 0.1 }
    }

    /// For one whose sound comes round again after each `turn` in seconds, `feedback` of it each time.
    pub fn echoes(turn: f64, feedback: f64) -> Self {
        let turns = if feedback > 0.001 { (SILENT as f64).ln() / feedback.min(0.99).ln() } else { 0.0 };
        Self::fed(0.5 + turn * (2.0 + turns))
    }

    /// The same where all that goes round in it is heard once in `turn` seconds, at the `share` its Mix
    /// lets out: with that long nothing to hear, nothing is left.
    pub fn or_silent(self, turn: f64, share: f64) -> Self {
        if share < 0.1 { self } else { Self { fed: self.fed.min(0.5 + turn), heard: 0.1 + turn } }
    }

    /// Whichever is later of this and `other`.
    pub fn and(self, other: Self) -> Self {
        Self { fed: self.fed.max(other.fed), heard: self.heard.max(other.heard) }
    }
}

/// How long a device has had nothing to do.
#[derive(Clone, Copy)]
pub struct Rest {
    fed: u32,
    heard: u32,
    catches_up: u32,
    /// How many samples it has not been run for.
    slept: u32,
    /// How many samples it is still to be run for as a new one.
    sets_up: u32,
    /// Whether it rests now, also while it is run now and then to catch up; and what the app was told
    /// of that last, if anything.
    resting: bool,
    told: Option<bool>,
}

/// One that was never given anything, with nothing in it to wait for.
impl Default for Rest {
    fn default() -> Self {
        Self { fed: u32::MAX, heard: u32::MAX, catches_up: 0, slept: 0, sets_up: SETS_UP, resting: false, told: None }
    }
}

impl Rest {
    /// One that runs until it was silent for long enough, for what may have something in it from the start.
    pub fn running() -> Self {
        Self { fed: 0, heard: 0, sets_up: 0, ..Self::default() }
    }

    /// It is to run for at least so many samples.
    pub fn stays(&mut self, samples: u32) {
        self.sets_up = self.sets_up.max(samples);
    }

    /// Whether it has been given nothing and been silent for as long as `after` says.
    pub fn due(&self, after: After, sample_rate: f32) -> bool {
        let since = |samples: u32| samples as f64 / sample_rate as f64;
        since(self.fed) >= after.fed && since(self.heard) >= after.heard
    }

    /// Its settings moved.
    pub fn moved(&mut self) {
        self.catches_up = CATCHES_UP;
    }

    /// Whether it rests in this slice, which brings it something or not (`fed`).
    pub fn rests(&mut self, fed: bool, after: Option<After>, ctx: &Context) -> bool {
        self.resting = false;
        let Some(after) = after.filter(|_| !fed) else {
            self.fed = 0;
            return false;
        };
        if self.sets_up > 0 || !self.due(after, ctx.sample_rate) {
            return false;
        }
        self.resting = true;
        if self.catches_up > 0 && (ctx.frame / SLICE as u64).is_multiple_of(EVERY) {
            self.catches_up -= 1;
            return false;
        }
        self.slept = self.slept.saturating_add(ctx.len as u32);
        true
    }

    pub fn resting(&self) -> bool {
        self.resting
    }

    /// The same of one that keeps count itself: a plugin.
    pub fn set_resting(&mut self, resting: bool) {
        self.resting = resting;
    }

    /// Whether it rests, where that is news to the app; `tell` says whether that got there.
    pub fn tell(&mut self, tell: impl FnOnce(bool) -> bool) {
        if self.told != Some(self.resting) && tell(self.resting) {
            self.told = Some(self.resting);
        }
    }

    /// It is about to run: for how many samples it has not been, just before.
    pub fn wakes(&mut self) -> u32 {
        std::mem::take(&mut self.slept)
    }

    /// It ran for `len` samples, and the loudest that came out was `peak`.
    pub fn ran(&mut self, peak: f32, len: usize) {
        self.sets_up = self.sets_up.saturating_sub(len as u32);
        self.fed = self.fed.saturating_add(len as u32);
        self.heard = if peak > SILENT { 0 } else { self.heard.saturating_add(len as u32) };
    }
}

#[cfg(test)]
mod tests {
    use super::super::dsp::{self, Block, NoteOn, Processor};
    use super::*;
    use crate::model::{Bars, Device, DeviceKind, Uid};

    const RATE: f32 = 48000.0;
    /// When something is played, in seconds, and for how long: with gaps short and long.
    const PLAYED: [(f64, f64); 4] = [(0.1, 0.4), (1.5, 0.3), (12.0, 0.5), (45.0, 0.5)];
    const LASTS: f64 = 48.0;

    /// What `device` makes of the same sound or notes, resting where it may or not, and the share of the
    /// time it ran.
    fn played(device: &Device, rests: bool) -> Option<(Vec<f32>, f64)> {
        let values: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
        let mut processor = dsp::create(&device.name, RATE)?;
        let bars = Bars::new(&[]);
        let (mut rest, mut out, mut ran, mut slices) = (Rest::default(), Vec::new(), 0, 0);
        let per_sample = 2.0 / RATE as f64;
        for slice in 0..(LASTS * RATE as f64) as usize / SLICE {
            let at = slice * SLICE;
            let beat = at as f64 * per_sample;
            let ctx = Context { sample_rate: RATE, beat, position: beat, beats_per_sample: per_sample, len: SLICE, tempo: 120.0, playing: true, frame: at as u64, scale: 0, swing: Default::default(), oversample: 2, behind: 0.0 };
            let mut block = Block::default();
            slices += 1;
            match &mut processor {
                Processor::Effect(fx) => {
                    for i in 0..SLICE {
                        let t = (at + i) as f64 / RATE as f64;
                        if let Some((from, _)) = PLAYED.iter().find(|(from, long)| (*from..from + long).contains(&t)) {
                            let x = ((t - from) * 220.0 * std::f64::consts::TAU).sin() * 0.4 * (-(t - from) * 5.0).exp();
                            (block.l[i], block.r[i]) = (x as f32, x as f32 * 0.8);
                        }
                    }
                    if rests && rest.rests(dsp::peak(&block, SLICE) > SILENT, fx.rests(&ctx, &values, &[]), &ctx) {
                        block.clear();
                    } else {
                        let slept = rest.wakes();
                        if slept > 0 {
                            fx.rested(slept);
                        }
                        ran += 1;
                        fx.follow_bars(&bars);
                        if let Some(cycle) = &device.cycle {
                            fx.follow(cycle);
                        }
                        fx.follow_shapes(&device.shapes);
                        fx.process_with(&ctx, &values, &mut block, None, &[]);
                        rest.ran(dsp::peak(&block, SLICE), SLICE);
                    }
                }
                Processor::Instrument(inst) => {
                    if let Some(kit) = &device.kit {
                        inst.follow_kit(&super::super::drum_machine::Compiled::new(kit));
                    }
                    if let Some(pattern) = &device.pattern {
                        inst.follow_pattern(pattern);
                    }
                    let end = beat + SLICE as f64 * per_sample;
                    let notes: Vec<_> = PLAYED.iter().filter(|(from, _)| (beat..end).contains(&(from * 2.0))).map(|(from, long)| NoteOn { pitch: 48, velocity: 0.8, beat: from * 2.0, end: (from + long) * 2.0, channel: 0 }).collect();
                    if !rests || !rest.rests(!notes.is_empty(), inst.rests(&ctx, &values), &ctx) {
                        ran += 1;
                        inst.follow_bars(&bars);
                        notes.iter().for_each(|n| inst.note_on(*n, &values));
                        inst.render(&ctx, &values, &[], &mut block);
                        rest.ran(dsp::peak(&block, SLICE), SLICE);
                    }
                }
                _ => return None,
            }
            out.extend_from_slice(&block.l);
        }
        Some((out, ran as f64 / slices as f64))
    }

    /// What is wrong with how each of `devices` sounds when it rests.
    fn wrong(devices: &[(String, Device)]) -> Vec<String> {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let wrong = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|s| {
            for _ in 0..std::thread::available_parallelism().map_or(1, |n| n.get()) {
                s.spawn(|| {
                    while let Some((name, device)) = devices.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                        wrong.lock().unwrap().extend(apart(name, device));
                    }
                });
            }
        });
        wrong.into_inner().unwrap()
    }

    /// How `device` sounds other when it rests, if it does.
    fn apart(name: &str, device: &Device) -> Option<String> {
            let (always, _) = played(device, false)?;
            let (resting, ran) = played(device, true)?;
            let loudest = always.iter().fold(0f32, |a, x| a.max(x.abs()));
            let apart = always.iter().zip(&resting).fold(0f32, |a, (x, y)| a.max((x - y).abs()));
            let db = 20.0 * (apart / loudest.max(1e-9)).max(1e-9).log10();
            // What is made of waves that go by themselves may have them elsewhere in their turns, which beat
            // with one another: that is as loud over a longer time.
            let free = ["Harmonizer", "Frequency Shifter", "Phaser", "Pitch Shifter", "Vocoder"].contains(&device.name.as_str());
            let (long, most) = if free { (12000, 2.0) } else { (2400, 1.0) };
            // How far their loudness is apart at the most, over so long at a time, where they are heard.
            let level = |x: &[f32]| 10.0 * (x.iter().map(|x| x * x).sum::<f32>() / x.len() as f32).max(1e-12).log10();
            let pairs = always.chunks(long).zip(resting.chunks(long)).map(|(a, b)| (level(a), level(b)));
            let louder = pairs.filter(|(a, b)| a.max(*b) > 20.0 * loudest.max(1e-9).log10() - 40.0).fold(0f32, |most, (a, b)| most.max((a - b).abs()));
            println!("{name}: ran {:.0}% of the time, {db:.0} dB apart, its loudness {louder:.2} dB, loudest {loudest:.3}", ran * 100.0);
            (db > -35.0 && louder > most).then(|| format!("{name}: {db:.0} dB apart, its loudness {louder:.2} dB"))
    }

    fn built_in() -> impl Iterator<Item = Device> {
        [DeviceKind::AudioFx, DeviceKind::Instrument].into_iter().flat_map(|kind| Device::catalog(kind).iter()).filter_map(|name| Device::create(name, Uid(1)))
    }

    #[test]
    fn a_device_that_rests_sounds_as_one_that_never_does() {
        let wrong = wrong(&built_in().map(|d| (d.name.clone(), d)).collect::<Vec<_>>());
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn a_delay_rests_only_after_the_last_echo_that_is_turned_up() {
        use crate::model::delay as d;
        // Nothing is heard for seven echoes before the eighth, with the feedback at nothing and with some.
        for (feedback, mix) in [(0.0, 100.0), (0.0, 5.0), (20.0, 50.0)] {
            let mut device = Device::create("Delay", Uid(1)).unwrap();
            let gap = (0..d::ECHOES - 1).map(|k| (d::ECHO + k, -100.0));
            for (param, to) in [(d::SYNC, 0.0), (d::TIME, 800.0), (d::FEEDBACK, feedback), (d::MIX, mix), (d::ECHO + d::ECHOES - 1, 50.0)].into_iter().chain(gap) {
                device.params[param].value = device.params[param].normalize(to);
            }
            assert_eq!(apart("Delay", &device), None);
            assert!(played(&device, true).unwrap().1 < 0.9, "it rests in the end");
        }
    }

    /// The same of every preset, which takes minutes.
    #[test]
    #[ignore]
    fn a_preset_that_rests_sounds_as_one_that_never_does() {
        let mut devices = Vec::new();
        for device in built_in() {
            for preset in crate::presets::built_in(&device.name) {
                let mut device = device.clone();
                preset.apply(&mut device);
                devices.push((format!("{} / {}", device.name, preset.name), device));
            }
        }
        let wrong = wrong(&devices);
        assert!(wrong.is_empty(), "{} of {}: {wrong:#?}", wrong.len(), devices.len());
    }
}
