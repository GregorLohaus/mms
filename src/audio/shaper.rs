use super::beat_repeat::Tone;
use super::dsp::{Block, Context, Effect, Glides, SLICE, STRETCH, db_to_gain, param, peak};
use super::oversample::Held;
use super::shaping::{self, SOFT, Shape, Shaper as Bender};
use super::tape::Clock;
use super::time::{self, Time};
use crate::model::shaper::{self as s, Part};
use crate::model::{AutomationPoint, Cycle, automation_from};

pub const LATENCY: usize = time::LATENCY + shaping::LATENCY;
const POINTS: usize = 512;
const LONGEST_SMOOTH: f64 = 0.05;
const PAST: f64 = 1e-9;
const CROSS: f64 = 0.005;
const FULL_BITS: f64 = 16.0;
const COUNT: usize = Part::ALL.len();

struct Control {
    length: f64,
    points: Vec<AutomationPoint>,
    asked: Vec<f64>,
    next: usize,
    sum: f64,
    span: usize,
    from: f64,
    to: f64,
}

impl Control {
    fn new(rate: f64) -> Self {
        Self { length: 1.0, points: Vec::with_capacity(POINTS), asked: vec![0.0; (LONGEST_SMOOTH * rate / STRETCH as f64).ceil() as usize + 1], next: 0, sum: 0.0, span: 0, from: 0.0, to: 0.0 }
    }

    fn follow(&mut self, cycle: &Cycle) {
        self.length = cycle.length.max(1e-6);
        self.points.clear();
        self.points.extend(cycle.points.iter().take(POINTS));
    }

    fn value(&self, written: f64, rests_at: f32) -> f64 {
        automation_from(&self.points, (written + PAST).rem_euclid(self.length)).unwrap_or(rests_at as f64).clamp(0.0, 1.0)
    }

    fn aim(&mut self, target: f64, span: usize, fresh: bool) {
        let span = span.clamp(1, self.asked.len());
        if fresh || span != self.span {
            let held = if fresh { target } else { self.to };
            self.asked[..span].fill(held);
            (self.span, self.next, self.sum) = (span, 0, held * span as f64);
            if fresh {
                self.to = target;
            }
        }
        self.sum += target - self.asked[self.next];
        self.asked[self.next] = target;
        self.next += 1;
        if self.next == span {
            (self.next, self.sum) = (0, self.asked[..span].iter().sum());
        }
        self.from = self.to;
        self.to = self.sum / span as f64;
    }

    fn at(&self, tick: usize) -> f64 {
        self.from + (self.to - self.from) * (tick + 1) as f64 / STRETCH as f64
    }
}

#[derive(Default)]
struct Crusher {
    held: [f64; 2],
    phase: f64,
}

impl Crusher {
    fn run(&mut self, x: [f64; 2], amount: f64, bits: f64, slowest: f64, rate: f64) -> [f64; 2] {
        self.phase += (slowest / rate).min(1.0).powf(amount);
        if self.phase >= 1.0 {
            self.phase = self.phase.fract();
            let steps = (FULL_BITS + (bits - FULL_BITS) * amount - 1.0).exp2();
            self.held = x.map(|x| (x * steps).round() / steps);
        }
        let share = (amount * 20.0).min(1.0);
        [0, 1].map(|side| x[side] + (self.held[side] - x[side]) * share)
    }
}

pub struct Shaper {
    rate: f64,
    clock: Clock,
    time: Time,
    dry: Held<LATENCY>,
    controls: [Control; COUNT],
    tick: usize,
    fresh: bool,
    bender: Bender,
    straight: Held,
    bent: Held,
    bending: usize,
    crusher: Crusher,
    tone: Tone,
    glides: Glides,
    last: Option<super::Probe>,
}

impl Shaper {
    pub fn new(rate: f64) -> Self {
        let mut made = Self {
            rate,
            clock: Clock::new(LATENCY, 0),
            time: Time::new(rate),
            dry: Held::default(),
            controls: std::array::from_fn(|_| Control::new(rate)),
            tick: 0,
            fresh: true,
            bender: Bender::new(STRETCH),
            straight: Held::default(),
            bent: Held::default(),
            bending: 0,
            crusher: Crusher::default(),
            tone: Tone::new(rate),
            glides: Glides::new(),
            last: None,
        };
        made.follow_shapes(&s::starters());
        made
    }
}

impl Effect for Shaper {
    fn comes_late(&mut self, samples: u32) {
        self.time.comes_late(samples);
        self.clock.set_late(samples as usize + LATENCY);
    }

    fn follow_shapes(&mut self, shapes: &[Cycle]) {
        for (control, shape) in self.controls.iter_mut().zip(shapes) {
            control.follow(shape);
        }
        if let Some(shape) = shapes.first() {
            self.time.follow(shape);
        }
    }

    fn rests(&self, ctx: &Context, params: &[f32], samples: &[Option<std::sync::Arc<crate::audio_data::AudioBuffer>>]) -> Option<super::rest::After> {
        if param(params, s::TIME_ON, 0.0) >= 0.5 { self.time.rests(ctx, params, samples) } else { Some(super::rest::After::fed(0.5)) }
    }

    fn rested(&mut self, samples: u32) {
        self.time.rested(samples);
        self.clock.skip(samples as u64);
        self.tone.clear();
        (self.fresh, self.tick) = (true, 0);
    }

    fn probe(&self) -> Option<super::Probe> {
        self.last
    }

    fn process(&mut self, ctx: &Context, params: &[f32], buf: &mut Block) {
        let (n, rate) = (ctx.len, self.rate);
        let input = peak(buf, n);
        let glide = self.glides.begin(params, n);
        let on = |part: Part| param(params, part.on(), 0.0) >= 0.5;
        let news = self.clock.follow(ctx);
        self.fresh |= news.woke || news.started;
        if self.fresh {
            self.tick = 0;
        }

        let whole: [[f64; 2]; SLICE] = std::array::from_fn(|i| if i < n { self.dry.pass([buf.l[i] as f64, buf.r[i] as f64]) } else { [0.0; 2] });
        self.time.process(ctx, &[param(params, s::SMOOTH, 3.0) as f32, if on(Part::Time) { 100.0 } else { 0.0 }], buf);

        let smooth = (param(params, s::SMOOTH, 3.0) / 1000.0).min(LONGEST_SMOOTH);
        let span = ((smooth * rate / STRETCH as f64).round() as usize).max(1);
        let ahead = (span * STRETCH + STRETCH - 1) as f64;
        let mut set = [[0f64; COUNT]; SLICE];
        let mut turned = [None; SLICE];
        for i in 0..n {
            if self.tick == 0 {
                let beat = self.clock.beat(i);
                for (part, control) in Part::ALL.into_iter().zip(&mut self.controls) {
                    if part == Part::Time {
                        continue;
                    }
                    let early = if part == Part::Drive { shaping::LATENCY as f64 } else { 0.0 };
                    let amount = |index: usize| glide.at(index, i, 100.0) / 100.0;
                    let target = if on(part) {
                        let v = control.value(self.clock.swing.written(beat + (ahead + early) * self.clock.pace), part.rests_at());
                        match part {
                            Part::Volume => 1.0 - amount(s::VOLUME) * (1.0 - v),
                            Part::Pan => (v * 2.0 - 1.0) * amount(s::PAN),
                            Part::Width => 1.0 + (v * 2.0 - 1.0) * amount(s::WIDTH),
                            _ => v,
                        }
                    } else {
                        match part {
                            Part::Volume | Part::Width | Part::Filter => 1.0,
                            _ => 0.0,
                        }
                    };
                    control.aim(target, span, self.fresh);
                }
                self.fresh = false;
                turned[i] = Some(self.controls[Part::Filter as usize].to);
            }
            set[i] = std::array::from_fn(|k| self.controls[k].at(self.tick));
            self.tick = (self.tick + 1) % STRETCH;
            self.clock.pass();
        }

        let mut sound = [[0f64; SLICE]; 2];
        let mut straight = [[0f64; 2]; SLICE];
        let mut bent = [[0f64; 2]; SLICE];
        let mut shapes = [Shape::along(&SOFT, 1.0, 0.0); SLICE];
        for i in 0..n {
            let x = [buf.l[i] as f64, buf.r[i] as f64];
            (sound[0][i], sound[1][i]) = (x[0], x[1]);
            let amount = set[i][Part::Drive as usize];
            let db = amount * glide.at(s::DRIVE, i, 18.0);
            shapes[i] = Shape::along(&SOFT, db_to_gain(db), 0.0);
            straight[i] = self.straight.pass(x);
            bent[i] = self.bent.pass([(amount * 20.0).min(1.0), db_to_gain(-0.5 * db)]);
        }
        if on(Part::Drive) {
            self.bending = 4 * shaping::LATENCY + span * STRETCH + SLICE;
        }
        if self.bending > 0 {
            self.bender.run(&shapes[..n], &mut sound, n, rate, ctx.oversample);
            self.bending = self.bending.saturating_sub(n);
        }

        let kind = if on(Part::Filter) { param(params, s::FILTER_KIND, 0.0).round() as usize + 1 } else { 0 };
        let mut least = 1f64;
        for i in 0..n {
            let [share, makeup] = bent[i];
            let mut x = [0, 1].map(|side| if share > 0.0 { straight[i][side] + (sound[side][i] * makeup - straight[i][side]) * share } else { straight[i][side] });
            let crush = set[i][Part::Crush as usize];
            if crush > 0.0 {
                x = self.crusher.run(x, crush, glide.at(s::CRUSH_BITS, i, 6.0), glide.at(s::CRUSH_RATE, i, 4000.0), rate);
            }
            if let Some(v) = turned[i] {
                let (low, high) = (glide.at(s::FILTER_LOW, i, 80.0), glide.at(s::FILTER_HIGH, i, 18000.0));
                let hz = (low * (high / low).powf(v)).clamp(20.0, rate * 0.45);
                self.tone.aim(kind, hz, glide.at(s::FILTER_RESONANCE, i, 20.0) / 100.0, rate, CROSS * rate);
            }
            x = self.tone.run(x);
            let volume = set[i][Part::Volume as usize];
            least = least.min(volume);
            let (pan, width) = (set[i][Part::Pan as usize], set[i][Part::Width as usize]);
            if pan != 0.0 {
                let turn = (pan + 1.0) * std::f64::consts::FRAC_PI_4;
                x = [x[0] * turn.cos() * std::f64::consts::SQRT_2, x[1] * turn.sin() * std::f64::consts::SQRT_2];
            }
            if width != 1.0 {
                let (mid, apart) = ((x[0] + x[1]) * 0.5, (x[0] - x[1]) * 0.5 * width);
                x = [mid + apart, mid - apart];
            }
            let mix = (glide.at(s::MIX, i, 100.0) / 100.0).clamp(0.0, 1.0);
            let [l, r] = [0, 1].map(|side| (whole[i][side] * (1.0 - mix) + x[side] * volume * mix) as f32);
            (buf.l[i], buf.r[i]) = (l, r);
        }
        self.last = Some(super::Probe { input, output: peak(buf, n), gain: least as f32, ..Default::default() });
    }
}

#[cfg(test)]
mod tests {
    use super::super::measure::rms;
    use super::*;
    use crate::model::{Device, Uid};

    const RATE: f64 = 48000.0;
    const BEAT: usize = 24000;

    fn device(edits: &[(usize, f32)]) -> Device {
        let mut d = Device::create("Shaper", Uid(1)).unwrap();
        for part in Part::ALL {
            d.params[part.on()].value = 0.0;
        }
        for (i, v) in edits {
            d.params[*i].value = d.params[*i].normalize(*v);
        }
        d
    }

    fn drawn(mut d: Device, part: Part, length: f64, points: &[(f64, f32)]) -> Device {
        d.shapes[part as usize] = Cycle { length, points: points.iter().map(|(b, v)| AutomationPoint::new(*b, *v)).collect() };
        d
    }

    fn play(d: &Device, beats: f64, lens: &[usize], input: impl Fn(usize) -> [f64; 2]) -> [Vec<f32>; 2] {
        let mut fx = Shaper::new(RATE);
        let values: Vec<f32> = d.params.iter().map(|p| p.denormalize(p.value)).collect();
        let (mut at, mut out) = (0usize, [Vec::new(), Vec::new()]);
        for len in lens.iter().cycle() {
            if at >= (beats * BEAT as f64) as usize {
                break;
            }
            let beat = at as f64 / BEAT as f64;
            let ctx = Context { sample_rate: RATE as f32, beat, position: beat, beats_per_sample: 1.0 / BEAT as f64, len: *len, tempo: 120.0, playing: true, frame: at as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
            let mut block = Block::default();
            for i in 0..*len {
                let [l, r] = input(at + i);
                (block.l[i], block.r[i]) = (l as f32, r as f32);
            }
            fx.comes_late(0);
            fx.follow_shapes(&d.shapes);
            fx.process(&ctx, &values, &mut block);
            out[0].extend_from_slice(&block.l[..*len]);
            out[1].extend_from_slice(&block.r[..*len]);
            at += len;
        }
        out
    }

    fn tone(hz: f64) -> impl Fn(usize) -> [f64; 2] {
        move |k| [(std::f64::consts::TAU * hz * k as f64 / RATE).sin() * 0.5; 2]
    }

    #[test]
    fn with_every_part_off_the_sound_passes_as_it_came() {
        let [l, _] = play(&device(&[]), 2.0, &[SLICE], tone(300.0));
        assert!(l.iter().enumerate().skip(LATENCY).all(|(i, x)| *x == tone(300.0)(i - LATENCY)[0] as f32));
        assert_eq!(device(&[]).builtin_latency(RATE as f32), LATENCY as u32);
    }

    #[test]
    fn a_drawn_gate_opens_on_its_beat_with_all_of_the_attack() {
        let gate = drawn(device(&[(s::VOLUME_ON, 1.0)]), Part::Volume, 2.0, &[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (2.0, 1.0)]);
        for lens in [&[SLICE][..], &[SLICE, 13, 1, 40]] {
            let [l, _] = play(&gate, 6.0, lens, |_| [1.0; 2]);
            let at = |beat: usize| beat * BEAT + LATENCY;
            for beat in [1, 3, 5] {
                assert!((l[at(beat)] - 1.0).abs() < 1e-4, "{}", l[at(beat)]);
                assert!(l[at(beat) - 200].abs() < 1e-4 && (l[at(beat) + BEAT / 2] - 1.0).abs() < 1e-4);
            }
            assert!(l[at(2) + 10].abs() < 1e-4 && l[at(4) + BEAT / 2].abs() < 1e-4);
            assert!(l[SLICE..].windows(2).all(|w| (w[1] - w[0]).abs() < 0.02), "no clicks");
        }
    }

    #[test]
    fn the_filter_goes_from_low_to_high_as_drawn() {
        let d = drawn(device(&[(s::FILTER_ON, 1.0), (s::FILTER_LOW, 100.0), (s::FILTER_HIGH, 15000.0)]), Part::Filter, 4.0, &[(0.0, 0.0), (4.0, 1.0)]);
        let [l, _] = play(&d, 4.0, &[SLICE], tone(2000.0));
        let level = |beat: f64| rms(&l[(beat * BEAT as f64) as usize..][..BEAT / 4]);
        assert!(level(0.5) < 0.01 && level(3.5) > 0.3, "{} then {}", level(0.5), level(3.5));
    }

    #[test]
    fn pan_goes_side_to_side_and_width_from_mono_to_twice() {
        let pan = drawn(device(&[(s::PAN_ON, 1.0)]), Part::Pan, 2.0, &[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (2.0, 1.0)]);
        let [l, r] = play(&pan, 2.0, &[SLICE], tone(300.0));
        let part = |x: &[f32], beat: f64| rms(&x[(beat * BEAT as f64) as usize..][..BEAT / 4]);
        assert!(part(&l, 0.5) > 0.4 && part(&r, 0.5) < 1e-3 && part(&l, 1.5) < 1e-3 && part(&r, 1.5) > 0.4);
        let width = drawn(device(&[(s::WIDTH_ON, 1.0)]), Part::Width, 2.0, &[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (2.0, 1.0)]);
        let [l, r] = play(&width, 2.0, &[SLICE], |k| [tone(300.0)(k)[0], 0.0]);
        let apart: Vec<f32> = l.iter().zip(&r).map(|(l, r)| l - r).collect();
        assert!(part(&apart, 0.5) < 1e-3 && (part(&apart, 1.5) / 0.3536 - 2.0).abs() < 0.02, "{}", part(&apart, 1.5));
    }

    #[test]
    fn drive_and_crush_do_nothing_at_the_bottom_and_more_the_further_up() {
        for (part, on) in [(Part::Drive, s::DRIVE_ON), (Part::Crush, s::CRUSH_ON)] {
            let off = |value: f32| {
                let d = drawn(device(&[(on, 1.0), (s::CRUSH_BITS, 3.0)]), part, 4.0, &[(0.0, value), (4.0, value)]);
                let [l, _] = play(&d, 2.0, &[SLICE], tone(300.0));
                let (mut xy, mut xx) = (0.0, 0.0);
                let pairs = || l.iter().enumerate().skip(BEAT).map(|(i, y)| (tone(300.0)(i - LATENCY)[0], *y as f64));
                for (x, y) in pairs() {
                    xy += x * y;
                    xx += x * x;
                }
                (pairs().map(|(x, y)| (y - x * xy / xx).powi(2)).sum::<f64>() / xx).sqrt()
            };
            let (none, some, all) = (off(0.0), off(0.5), off(1.0));
            assert!(none < 1e-6 && some > 0.005 && all > some * 1.3, "{}: {none:.6} {some:.4} {all:.4}", part.label());
        }
    }

    #[test]
    fn the_time_part_plays_as_the_time_device_does() {
        let d = drawn(device(&[(s::TIME_ON, 1.0)]), Part::Time, 4.0, &[(0.0, 1.0), (4.0, 0.0)]);
        let [l, _] = play(&d, 8.0, &[SLICE], |k| [k as f64 / 1e6; 2]);
        let at = 5 * BEAT + LATENCY;
        assert!(((l[at] as f64 * 1e6) - 3.0 * BEAT as f64).abs() < 40.0, "backwards from the bar before: {}", l[at] * 1e6);
        assert!(l[at + 1000] < l[at]);
    }

    #[test]
    fn every_preset_sounds_and_none_is_too_loud() {
        let presets = crate::presets::built_in("Shaper");
        assert!(presets.len() >= 10);
        for preset in presets {
            let mut d = Device::create("Shaper", Uid(1)).unwrap();
            assert!(preset.apply(&mut d).is_empty());
            let chord = |k: usize| [[110.0, 165.0, 1760.0].map(|hz| tone(hz)(k)[0] * 0.4).iter().sum::<f64>(); 2];
            let [l, r] = play(&d, 16.0, &[SLICE], chord);
            let (level, top) = (rms(&l).max(rms(&r)), l.iter().chain(&r).fold(0f32, |m, x| m.max(x.abs())));
            println!("{}: {level:.3}, at most {top:.3}", preset.name);
            assert!(level > 0.05 && top < 1.4, "{}: {level:.3}, at most {top:.3}", preset.name);
        }
    }
}
