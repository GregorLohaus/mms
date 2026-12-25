//! What listens to a track's sound, or another's, for something other than sound: the Audio
//! modulators, each following how loud it is (`model::follow`), and the Visualizers, each drawing it.
//! They hear on the audio thread, where the modulators move the parameters of what plays; what the
//! picture needs of it goes to `heard`, with the moment it comes out of the speakers. So does what the
//! instruments that play films show of them (`Projector`).

use rtrb::{Consumer, Producer, RingBuffer};

use super::dsp::{Block, Context, db_to_gain, peak};
use super::dynamics::{HitPace, Hits, KeyCuts};
use super::follower::Follower;
use super::heard::{Film, Level, Shot, Sound};
use super::snapshot::DelayLine;
use super::tap::{self, Tap};
use crate::model::{Follow, Uid, follow};

/// How many samples go by between one step of a follower and the next: a third of a millisecond.
const STEP: usize = 16;

/// The longest a follower holds a peak, in seconds.
const MOST_HOLD: f64 = 1.0;

/// How long a hit is listened to for how loud it gets, in seconds, when the attack isn't longer.
const STRIKE: f64 = 0.015;

/// How long an ear goes on telling what it hears once there is nothing more and the song stands, in
/// seconds.
const TELLING: f32 = 0.5;

/// Where an ear listens.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Listens {
    /// To its own track, right before the device in this slot.
    Before(usize),
    /// To its own track, once its devices are through with it, before its fader.
    After,
    /// In on a track, another or its own, at one of its taps.
    To(tap::From),
    /// To what isn't there: a device that can't be played here.
    Nothing,
}

pub struct Ear {
    pub device: Uid,
    pub listens: Listens,
    /// Holds what comes from a tap back to when what reaches its device is heard.
    pub delay: DelayLine,
    /// How much later than it is played here what it hears comes out of the mix, in samples.
    pub ahead: u32,
    pub kind: Kind,
    /// Samples left in which it still tells what it hears with the song standing.
    telling: u32,
}

pub enum Kind {
    /// An Audio modulator, by its id on its device.
    Follows(u32, Box<Following>),
    Shows,
}

/// Where what the ears hear goes for the picture and the modulators' cards.
#[derive(Default)]
pub struct Reports {
    levels: Option<Producer<Level>>,
    sounds: Option<Producer<Sound>>,
    shots: Option<Producer<Shot>>,
}

/// What reports are read from, at the other end.
pub struct Reported {
    pub levels: Consumer<Level>,
    pub sounds: Consumer<Sound>,
    pub shots: Consumer<Shot>,
}

impl Reports {
    /// Reports with room for so many of each kind until they are read, and where they are.
    pub fn new(levels: usize, sounds: usize, shots: usize) -> (Self, Reported) {
        let (levels_tx, levels) = RingBuffer::new(levels);
        let (sounds_tx, sounds) = RingBuffer::new(sounds);
        let (shots_tx, shots) = RingBuffer::new(shots);
        (Self { levels: Some(levels_tx), sounds: Some(sounds_tx), shots: Some(shots_tx) }, Reported { levels, sounds, shots })
    }
}

/// For an instrument that plays films as samples: what it shows of them, told of as it plays.
#[derive(Clone, Default)]
pub struct Projector {
    /// Which of a Drum Machine's pads are films (a Sampler's zones say so themselves).
    pub pads: Vec<bool>,
    /// How much later than it is played what it plays comes out of the mix, in samples.
    pub ahead: u32,
    /// Whether it showed anything when it last told.
    pub showed: bool,
}

impl Projector {
    /// Tells that `device` shows `film` after the block it just played. That counts from the block's
    /// start, so a picture right where a film is struck, on a beat, already has it.
    pub fn show(&mut self, device: Uid, film: Option<Film>, ctx: &Context, reports: &mut Reports) {
        let showed = std::mem::replace(&mut self.showed, film.is_some());
        if !ctx.playing && !showed && film.is_none() {
            return;
        }
        if let Some(shots) = &mut reports.shots {
            let ahead = self.ahead as u64;
            let _ = shots.push(Shot { device, frame: ctx.frame + ahead, film: film.map(|f| Film { struck: f.struck + ahead, ..f }) });
        }
    }
}

impl Ear {
    pub fn following(device: Uid, modulator: u32, follow: &Follow, sample_rate: f32) -> Self {
        Self::new(device, Kind::Follows(modulator, Box::new(Following::new(follow, sample_rate as f64))))
    }

    pub fn showing(device: Uid) -> Self {
        Self::new(device, Kind::Shows)
    }

    fn new(device: Uid, kind: Kind) -> Self {
        Self { device, listens: Listens::Nothing, delay: DelayLine::default(), ahead: 0, kind, telling: 0 }
    }

    /// How far the modulator is, 0 to 1.
    pub fn value(&self) -> f32 {
        match &self.kind {
            Kind::Follows(_, following) => following.state.value as f32,
            Kind::Shows => 0.0,
        }
    }

    fn same(&self, other: &Self) -> bool {
        self.device == other.device
            && match (&self.kind, &other.kind) {
                (Kind::Follows(a, _), Kind::Follows(b, _)) => a == b,
                (Kind::Shows, Kind::Shows) => true,
                _ => false,
            }
    }

    /// Goes on where the same one among `old` was.
    pub fn go_on(&mut self, old: &mut [Ear]) {
        let Some(old) = old.iter_mut().find(|o| self.same(o)) else { return };
        if self.listens == old.listens && self.delay.len() == old.delay.len() {
            std::mem::swap(&mut self.delay, &mut old.delay);
        }
        if let (Kind::Follows(_, new), Kind::Follows(_, old)) = (&mut self.kind, &mut old.kind) {
            std::mem::swap(&mut new.state, &mut old.state);
        }
        self.telling = old.telling;
    }

    /// Hears what `tap` gave last.
    pub fn hear_tap(&mut self, tap: &Tap, ctx: &Context, reports: &mut Reports) {
        let mut block = tap.block.clone();
        self.delay.process(&mut block, ctx.len);
        self.hear(&block, ctx, reports);
    }

    /// Hears a block, in time with what reaches its device, and tells of it.
    pub fn hear(&mut self, block: &Block, ctx: &Context, reports: &mut Reports) {
        let len = ctx.len;
        let frame = ctx.frame + len as u64 + self.ahead as u64;
        let loud = peak(block, len);
        let moved = if let Kind::Follows(_, following) = &mut self.kind { following.hear(block, len) } else { 0.0 };
        self.telling = if loud > 1e-4 || moved > 1e-3 { (ctx.sample_rate * TELLING) as u32 } else { self.telling.saturating_sub(len as u32) };
        if !ctx.playing && self.telling == 0 {
            return;
        }
        match (&self.kind, &mut reports.levels, &mut reports.sounds) {
            (Kind::Follows(modulator, following), Some(levels), _) => {
                let State { level, value, .. } = &*following.state;
                let _ = levels.push(Level { device: self.device, modulator: *modulator, frame, level: *level as f32, value: *value as f32 });
            }
            (Kind::Shows, _, Some(sounds)) => {
                let mono = std::array::from_fn(|i| if i < len { (block.l[i] + block.r[i]) * 0.5 } else { 0.0 });
                let _ = sounds.push(Sound { device: self.device, frame, len: len as u8, mono });
            }
            _ => {}
        }
    }
}

/// An Audio modulator's settings and where it is.
pub struct Following {
    settings: Settings,
    state: Box<State>,
}

#[derive(Clone, Copy, PartialEq)]
struct Settings {
    low: f64,
    high: f64,
    hits: bool,
    gain: f64,
    threshold: f64,
    range: f64,
    attack: f64,
    hold: f64,
    release: f64,
    smooth: f64,
}

struct State {
    rate: f64,
    pace: HitPace,
    /// The settings its filters and times were made for.
    set: Option<Settings>,
    /// The band it listens to, each end twice 12 dB an octave.
    cuts: [KeyCuts; 2],
    hits: Hits,
    /// What a hit has to be over, as `hits` hears it.
    over: f64,
    /// How long since the last hit, in seconds.
    since: f64,
    follower: Follower,
    /// The highest of the samples since the last step, and how many there have been.
    peak: f64,
    count: usize,
    /// How much of the way there smoothing goes in a step, and its two stages.
    ease: f64,
    eased: [f64; 2],
    /// How loud what it hears is, in dB with the gain, falling no faster than between a low tone's
    /// waves; and how far that puts the modulator.
    level: f64,
    value: f64,
}

/// Below it a level is silence, in dB.
pub const SILENCE: f64 = -120.0;

/// How fast the level told of falls, in dB a second.
const FALL: f64 = 300.0;

impl Following {
    pub fn new(from: &Follow, rate: f64) -> Self {
        let value = |index: usize| from.value(index) as f64;
        let settings = Settings {
            low: value(follow::LOW),
            high: value(follow::HIGH),
            hits: from.value(follow::BY).round() == follow::HITS,
            gain: value(follow::GAIN),
            threshold: value(follow::THRESHOLD),
            range: value(follow::RANGE),
            attack: value(follow::ATTACK),
            hold: value(follow::HOLD) / 1000.0,
            release: value(follow::RELEASE),
            smooth: value(follow::SMOOTH) / 1000.0,
        };
        let state = State {
            rate,
            pace: HitPace::new(rate),
            set: None,
            cuts: Default::default(),
            hits: Hits::default(),
            over: 0.0,
            since: f64::INFINITY,
            follower: Follower::holding(rate / STEP as f64, MOST_HOLD),
            peak: 0.0,
            count: 0,
            ease: 1.0,
            eased: [0.0; 2],
            level: SILENCE,
            value: 0.0,
        };
        Self { settings, state: Box::new(state) }
    }

    /// Follows the first `len` samples of a block, and gives where that leaves the modulator.
    pub fn hear(&mut self, block: &Block, len: usize) -> f64 {
        let (s, state) = (&self.settings, &mut *self.state);
        if state.set != Some(*s) {
            state.set(s);
        }
        for i in 0..len {
            let frame = [block.l[i] as f64, block.r[i] as f64];
            let frame = state.cuts.iter_mut().fold(frame, |frame, cut| cut.hear(frame));
            if s.hits && state.hits.next(frame, state.over, &state.pace) {
                state.since = 0.0;
            }
            state.peak = state.peak.max(frame[0].abs()).max(frame[1].abs());
            state.count += 1;
            if state.count == STEP {
                state.step(s);
            }
        }
        state.value
    }
}

impl State {
    fn set(&mut self, s: &Settings) {
        for cut in &mut self.cuts {
            cut.set(s.low, s.high, self.rate);
        }
        self.over = db_to_gain(s.threshold - s.gain);
        self.follower.set(s.attack, s.release);
        self.follower.hold(s.hold);
        // Two stages, together 95 % of the way there in the time set.
        self.ease = if s.smooth > 0.0 { 1.0 - (-4.74 * STEP as f64 / (s.smooth * self.rate)).exp() } else { 1.0 };
        self.set = Some(*s);
    }

    fn step(&mut self, s: &Settings) {
        let level = (20.0 * self.peak.max(1e-9).log10() + s.gain).max(SILENCE);
        self.level = level.max(self.level - FALL * STEP as f64 * self.pace.dt);
        (self.peak, self.count) = (0.0, 0);
        // From nothing at the threshold to all the way a range above it; with none, all of it there.
        let mut to = if s.range > 0.0 { ((level - s.threshold) / s.range).clamp(0.0, 1.0) } else if level >= s.threshold { 1.0 } else { 0.0 };
        if s.hits {
            self.since += STEP as f64 * self.pace.dt;
            if self.since > STRIKE.max(s.attack / 1000.0) {
                to = 0.0;
            }
        }
        let mut value = self.follower.next(to);
        for stage in &mut self.eased {
            *stage += (value - *stage) * self.ease;
            value = *stage;
        }
        self.value = value.clamp(0.0, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::dsp::SLICE;

    fn with(edits: &[(usize, f32)]) -> Follow {
        let mut follow = Follow::default();
        for (index, value) in edits {
            follow.set(*index, *value);
        }
        follow
    }

    /// Where the modulator is every millisecond of `sound` (by the time in seconds), heard at `rate`
    /// in blocks of `len`.
    fn run(follow: &Follow, rate: f64, len: usize, seconds: f64, sound: impl Fn(f64) -> f64) -> Vec<f64> {
        let mut following = Following::new(follow, rate);
        let (mut out, mut at) = (Vec::new(), 0usize);
        while (at as f64) < seconds * rate {
            let block = Block { l: std::array::from_fn(|i| sound((at + i) as f64 / rate) as f32), r: [0.0; SLICE] };
            let value = following.hear(&block, len);
            at += len;
            while (out.len() as f64) < at as f64 / rate * 1000.0 {
                out.push(value);
            }
        }
        out
    }

    fn tone(hz: f64, db: f64) -> impl Fn(f64) -> f64 {
        move |t| (std::f64::consts::TAU * hz * t).sin() * db_to_gain(db)
    }

    #[test]
    fn it_goes_from_its_threshold_up_over_its_range_at_any_rate_and_block() {
        for (rate, len) in [(44100.0, 64), (48000.0, 64), (48000.0, 17), (96000.0, 64)] {
            for (db, expected) in [(-50.0, 0.0), (-40.0, 0.0), (-20.0, 0.5), (-10.0, 0.75), (0.0, 1.0), (6.0, 1.0)] {
                let way = run(&with(&[]), rate, len, 0.6, tone(220.0, db));
                assert!((way[599] - expected).abs() < 0.01, "{db} dB at {rate} in {len}s: {:.3}", way[599]);
                let still = way[300..].iter().fold((1f64, 0f64), |(a, b), v| (a.min(*v), b.max(*v)));
                assert!(still.1 - still.0 < 0.005, "a steady tone moves it by {:.4}", still.1 - still.0);
            }
            let louder = run(&with(&[(follow::GAIN, 12.0)]), rate, len, 0.6, tone(220.0, -20.0));
            assert!((louder[599] - 0.8).abs() < 0.01, "12 dB more: {:.3}", louder[599]);
        }
    }

    #[test]
    fn it_hears_only_its_band() {
        let mut low = with(&[]);
        low.set_band(1);
        for (hz, least, most) in [(50.0, 0.98, 1.0), (1000.0, 0.0, 0.01), (6000.0, 0.0, 0.01)] {
            // Past the click of its start, which is in every band.
            let way = run(&low, 48000.0, 64, 1.5, tone(hz, 0.0));
            assert!((least..=most).contains(&way[1499]), "{hz} Hz in the low band: {:.3}", way[1499]);
        }
        let mut high = with(&[]);
        high.set_band(3);
        assert!(run(&high, 48000.0, 64, 1.5, tone(200.0, 0.0))[1499] < 0.01);
        assert!(run(&high, 48000.0, 64, 0.6, tone(9000.0, 0.0))[599] > 0.98);
    }

    #[test]
    fn it_rises_holds_and_lets_go_in_its_times() {
        let follow = with(&[(follow::ATTACK, 40.0), (follow::HOLD, 300.0), (follow::RELEASE, 200.0)]);
        for rate in [44100.0, 96000.0] {
            let burst = tone(500.0, 0.0);
            let way = run(&follow, rate, 64, 1.6, |t| if t < 0.4 { burst(t) } else { 0.0 });
            assert!((way[40] - 0.632).abs() < 0.03, "{:.3} after its attack", way[40]);
            assert!(way[715] > 0.99, "{:.3} at the end of its hold", way[715]);
            assert!((way[925] - 0.368).abs() < 0.04, "{:.3} its release after that", way[925]);
        }
        let smooth = with(&[(follow::ATTACK, 0.0), (follow::SMOOTH, 200.0)]);
        let way = run(&smooth, 48000.0, 64, 0.6, tone(500.0, 0.0));
        assert!(way[20] < 0.1 && (way[200] - 0.95).abs() < 0.03, "smoothed: {:.3} at 20 ms, {:.3} at 200", way[20], way[200]);
    }

    #[test]
    fn as_hits_a_steady_sound_moves_it_only_where_it_starts() {
        let follow = with(&[(follow::BY, follow::HITS), (follow::RELEASE, 60.0)]);
        // A drone with a drum on each half second, 12 dB over it.
        let (drone, drum) = (tone(300.0, -18.0), tone(180.0, 0.0));
        let way = run(&follow, 48000.0, 64, 2.0, |t| drone(t) * 0.5 + drum(t) * (-(t % 0.5) * 30.0).exp());
        for hit in [500, 1000, 1500] {
            assert!(way[hit + 20] > 0.9, "{:.2} at the hit at {hit} ms", way[hit + 20]);
            assert!(way[hit - 20] < 0.05, "{:.2} before it, where the drone sounds on", way[hit - 20]);
        }
        let level = run(&with(&[(follow::RELEASE, 60.0)]), 48000.0, 64, 2.0, |t| drone(t) * 0.5 + drum(t) * (-(t % 0.5) * 30.0).exp());
        assert!(level[980] > 0.3, "by level the drone holds it up: {:.2}", level[980]);
    }
}
