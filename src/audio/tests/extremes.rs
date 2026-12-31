//! What could hurt ears and speakers: a built-in device that gives what isn't a number or runs away,
//! whatever its settings are and however they jump; a preset far louder than what goes into it, or
//! silent; and anything over full scale that reaches the speakers, a plugin's sound too.

use std::f64::consts::TAU;

use super::super::dsp::{self, Block, Context, Effect, NoteOn, PluginProcessor, Processor, SLICE};
use super::super::measure::{context, side_by_side, zones_of};
use super::super::sampler::Set;
use super::*;
use crate::model::{Bars, DeviceKind};

/// How often each device is tried, every time with other settings.
const TRIES: u32 = 8;
/// How often its settings jump in a try, how long it plays with each, and how long it is left alone then.
const JUMPS: usize = 5;
const PLAYS: f64 = 0.3;
const LEFT: f64 = 0.5;
/// 80 dB over full scale: only what runs away gets there.
const RUN_AWAY: f32 = 1e4;
/// But for equalizers, all of whose bands can be turned up on one another.
const ADD_UP: [&str; 2] = ["EQ", "Dynamic EQ"];

/// Throws that are the same in every run.
struct Dice(u64);

impl Dice {
    /// Anywhere from 0 to 1.
    fn roll(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) as f64 / (1u64 << 31) as f64
    }

    /// Settings for `device`, most of them at one of their ends.
    fn settings(&mut self, device: &Device) -> Vec<f32> {
        let mut end = || match self.roll() {
            x if x < 0.35 => 0.0,
            x if x < 0.7 => 1.0,
            _ => self.roll() as f32,
        };
        device.params.iter().map(|p| p.denormalize(end())).collect()
    }
}

/// The slice at `ctx` of all that is hard on an effect, each at full scale for an eighth of a second:
/// noise, a low tone, a chord and clicks; with one side `turned` over or both the same.
fn loud(dice: &mut Dice, ctx: &Context, turned: bool) -> Block {
    let mut block = Block::default();
    for i in 0..ctx.len {
        let at = ctx.frame + i as u64;
        let t = at as f64 / ctx.sample_rate as f64;
        let sine = |hz: f64| (t * hz * TAU).sin();
        let x = match (t * 8.0) as u64 % 4 {
            0 => dice.roll() * 2.0 - 1.0,
            1 => sine(55.0),
            2 => (sine(220.0) + sine(277.2) + sine(329.6)) / 3.0,
            _ => f64::from(at.is_multiple_of(4801)),
        } as f32;
        (block.l[i], block.r[i]) = (x, if turned { -x } else { x });
    }
    block
}

/// Puts `block` through `fx`, which `device` is, set as `values`.
fn through(fx: &mut dyn Effect, device: &Device, ctx: &Context, values: &[f32], block: &mut Block, key: Option<&Block>) {
    fx.follow_bars(&Bars::new(&[]));
    if let Some(cycle) = &device.cycle {
        fx.follow(cycle);
    }
    fx.follow_shapes(&device.shapes);
    fx.process_with(ctx, values, block, key, &[]);
}

/// How loud `device` gets as it plays with settings that jump, and once it is left alone; or what it
/// gives that isn't a number.
fn thrown_about(device: &Device, zones: Option<&Arc<Set>>, seed: u32) -> Result<f32, String> {
    let mut dice = Dice(seed as u64 + 1);
    let rate = [44100.0, 48000.0, 96000.0][seed as usize % 3];
    let mut processor = dsp::create(&device.name, rate).unwrap();
    if let Processor::Instrument(inst) = &mut processor {
        inst.follow_bars(&Bars::new(&[]));
        if let Some(kit) = &device.kit {
            inst.follow_kit(&super::super::drum_machine::Compiled::new(kit));
        }
        if let Some(pattern) = &device.pattern {
            inst.follow_pattern(pattern);
        }
        if let Some(cycle) = &device.cycle {
            inst.follow_cycle(cycle);
        }
        if let Some(zones) = zones {
            inst.follow_zones(zones);
        }
    }
    let slices = |seconds: f64| (seconds * rate as f64) as usize / SLICE;
    let each = slices(PLAYS);
    let (mut values, mut loudest) = (Vec::new(), 0f32);
    for slice in 0..JUMPS * each + slices(LEFT) {
        let ctx = Context { oversample: 1 << (seed / 3 % 3), ..context(rate, slice * SLICE, SLICE) };
        let plays = slice < JUMPS * each;
        if plays && slice % each == 0 {
            values = dice.settings(device);
        }
        let mut block = Block::default();
        match &mut processor {
            Processor::Effect(fx) => {
                if plays {
                    block = loud(&mut dice, &ctx, seed % 2 == 1);
                }
                let key = block.clone();
                through(fx.as_mut(), device, &ctx, &values, &mut block, (seed % 4 < 2).then_some(&key));
            }
            Processor::Instrument(inst) => {
                // Four keys at once, anywhere, as hard as they can be struck.
                if plays && slice % (each / 2) == 0 {
                    for _ in 0..4 {
                        let (pitch, long) = ((dice.roll() * 128.0) as u8, 0.05 + dice.roll());
                        inst.note_on(NoteOn { pitch, velocity: 1.0, beat: ctx.beat, end: ctx.beat + long, channel: 0 }, &values);
                    }
                }
                inst.render(&ctx, &values, &[], &mut block);
            }
            _ => unreachable!("neither an effect nor an instrument"),
        }
        if let Some(x) = block.l.iter().chain(&block.r).find(|x| !x.is_finite()) {
            return Err(format!("{x} after {:.2} s, set as {values:?}", ctx.frame as f64 / rate as f64));
        }
        loudest = loudest.max(dsp::peak(&block, SLICE));
    }
    Ok(loudest)
}

/// The scripts aren't among them: what they play is up to whoever writes one, and `audio_script` and
/// `instrument_script` see to it.
#[test]
fn no_device_runs_away_whatever_its_settings_are_and_however_they_jump() {
    let devices: Vec<_> = [DeviceKind::AudioFx, DeviceKind::Instrument]
        .into_iter()
        .flat_map(|kind| Device::catalog(kind).iter())
        .filter(|name| dsp::create(name, SR).is_some())
        .map(|name| {
            let mut device = Device::create(name, Uid(1)).unwrap();
            // A Sampler plays nothing until it has something to.
            if device.sampler.is_some() {
                crate::presets::built_in(name)[0].apply(&mut device);
            }
            let zones = device.sampler.as_ref().map(zones_of);
            (device, zones)
        })
        .collect();
    let wrong = side_by_side(&devices, |(device, zones)| {
        let most = if ADD_UP.contains(&device.name.as_str()) { f32::MAX } else { RUN_AWAY };
        let wrong = (0..TRIES).filter_map(|seed| match thrown_about(device, zones.as_ref(), seed) {
            Ok(loudest) => (loudest > most).then(|| format!("{}, try {seed}: gets to {loudest}", device.name)),
            Err(what) => Some(format!("{}, try {seed}: gives {what}", device.name)),
        });
        wrong.collect::<Vec<_>>()
    });
    assert!(wrong.iter().all(Vec::is_empty), "{:#?}", wrong.concat());
}

#[test]
fn no_effects_preset_is_silent_or_far_louder_than_what_goes_into_it() {
    let presets: Vec<_> = Device::catalog(DeviceKind::AudioFx).iter().flat_map(|name| crate::presets::built_in(name)).collect();
    let wrong = side_by_side(&presets, |preset| {
        let mut device = Device::create(&preset.device, Uid(1)).unwrap();
        preset.apply(&mut device);
        // A script's are tried in `audio_script`.
        let Processor::Effect(mut fx) = dsp::create(&device.name, SR)? else { unreachable!("an effect") };
        let values: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
        let (mut dice, mut loudest, slices) = (Dice(1), 0f32, SR as usize / SLICE);
        for slice in 0..slices {
            let ctx = context(SR, slice * SLICE, SLICE);
            // The sides alike, then one turned over: some let only the one or the other through.
            let mut block = loud(&mut dice, &ctx, slice > slices / 2);
            let key = block.clone();
            through(fx.as_mut(), &device, &ctx, &values, &mut block, Some(&key));
            loudest = loudest.max(dsp::peak(&block, SLICE));
        }
        (!(0.1..=10.0).contains(&loudest)).then(|| format!("{} ({}) gets to {loudest}", preset.name, preset.device))
    });
    let wrong: Vec<_> = wrong.into_iter().flatten().collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Plays a track with `first` on it and an EQ after that.
fn played(first: Processor, seconds: f32) -> Vec<f32> {
    let mut project = Project::empty();
    let (track, ids) = (project.add_track("Broken"), [project.new_id(), project.new_id()]);
    for (name, id) in ["Utility", "EQ"].into_iter().zip(ids) {
        project.track_mut(track).unwrap().insert_device(Device::create(name, id).unwrap());
    }
    let mut rig = Rig::new();
    let mut snapshot = snapshot::build(&project, false, None, SR, &mut rig.known, None, None, &mut rig.regions);
    snapshot.tracks[0].devices[0].processor = Some(first);
    assert!(rig.commands.push(Command::Snapshot(snapshot)).is_ok());
    capture(&mut rig, seconds)
}

/// A device gone wrong, a built-in one or a plugin: this is all it gives.
struct Broken(f32);

impl Broken {
    fn give(&self, buf: &mut Block) {
        buf.l.fill(self.0);
        buf.r.fill(-self.0);
    }
}

impl Effect for Broken {
    fn process(&mut self, _: &Context, _: &[f32], buf: &mut Block) {
        self.give(buf);
    }

    fn rests(&self, _: &Context, _: &[f32], _: &[Option<Arc<crate::audio_data::AudioBuffer>>]) -> Option<super::super::rest::After> {
        None
    }
}

impl PluginProcessor for Broken {
    fn process(&mut self, _: &Context, _: &[NoteOn], _: &[f32], buf: &mut Block, _: Option<&Block>) {
        self.give(buf);
    }

    fn release_all(&mut self) {}

    fn stop(&mut self) {}
}

#[test]
fn what_reaches_the_speakers_is_within_full_scale_whatever_a_device_gives() {
    for gives in [1e6, f32::MAX, f32::INFINITY, f32::NAN] {
        for first in [Processor::Effect(Box::new(Broken(gives))), Processor::Plugin(Box::new(Broken(gives)))] {
            let out = played(first, 0.2);
            assert_eq!(out.iter().find(|x| !(-1.0..=1.0).contains(*x)), None, "{gives} from a device");
        }
    }
}

/// A plugin that plays a tone, but for one sample that isn't a number.
struct Slips {
    at: usize,
}

impl PluginProcessor for Slips {
    fn process(&mut self, ctx: &Context, _: &[NoteOn], _: &[f32], buf: &mut Block, _: Option<&Block>) {
        for i in 0..ctx.len {
            let x = if self.at == 1000 { f32::NAN } else { (self.at as f32 * 0.05).sin() * 0.5 };
            (buf.l[i], buf.r[i]) = (x, x);
            self.at += 1;
        }
    }

    fn release_all(&mut self) {}

    fn stop(&mut self) {}
}

/// It stayed in the filters of what came after the plugin, which gave nothing any more.
#[test]
fn a_plugins_slip_doesnt_silence_what_comes_after_it() {
    let out = played(Processor::Plugin(Box::new(Slips { at: 0 })), 0.5);
    assert!(rms(&out[out.len() - 4800..]) > 0.1, "it plays on: {}", rms(&out[out.len() - 4800..]));
}
