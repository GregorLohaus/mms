//! Plugins rest as built-in devices do (`audio::rest`): one that is given nothing and has been silent for a good
//! while isn't run until something comes. What it makes of what it was given isn't known, so it takes longer than
//! with those, and it is looked in on now and then, for one that plays by itself.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use super::NoteTracker;
use crate::audio::dsp::{Block, Context, Expression, NoteOn, PluginProcessor, SLICE, peak};
use crate::audio::rest::{After, Rest, SILENT};

/// How long an instrument and an effect are silent before they rest, in seconds, and at least given nothing. An
/// effect may have an echo in it that is yet to come.
const INSTRUMENT: f64 = 5.0;
const EFFECT: f64 = 10.0;
/// The same for one that says it needn't be run.
const ASLEEP: f64 = 1.0;
/// How much longer than the tail it tells of, in seconds.
const PAST_TAIL: f64 = 1.0;
/// One that rests is run every so many slices all the same, 12 times a second at 48 kHz.
const LOOKS_IN: u32 = 64;
/// How long it is run as the song starts, in seconds, for one that then plays by itself.
const STARTS: f64 = 1.0;
/// From here on what comes of one that was given nothing is a sound of its own.
const SOUNDS: f32 = 1e-4;

/// What the thread a plugin is on tells its processor.
#[derive(Default)]
pub struct Word {
    /// Its editor is open: what that shows is live.
    watched: AtomicBool,
    /// It was put into another state, or did something by itself.
    stirred: AtomicBool,
    /// How long it goes on after the last that went into it, in seconds.
    tail: AtomicU64,
}

impl Word {
    pub fn watch(&self, watched: bool) {
        self.watched.store(watched, Ordering::Relaxed);
    }

    pub fn stir(&self) {
        self.stirred.store(true, Ordering::Relaxed);
    }

    pub fn set_tail(&self, seconds: f64) {
        self.tail.store(seconds.to_bits(), Ordering::Relaxed);
    }

    fn tail(&self) -> f64 {
        f64::from_bits(self.tail.load(Ordering::Relaxed))
    }
}

/// The tail a plugin tells of in samples, in seconds: from `endless` on it has no end.
pub fn tail_of(samples: u32, endless: u32, sample_rate: f32) -> f64 {
    if samples >= endless { f64::INFINITY } else { samples as f64 / sample_rate.max(1.0) as f64 }
}

/// A plugin's processor as the engine has it. Its slot tells by `word` when the engine has let go of it, too.
pub struct Resting {
    processor: Box<dyn PluginProcessor>,
    word: Arc<Word>,
    instrument: bool,
    rest: Rest,
    /// The notes it holds.
    notes: NoteTracker,
    values: Vec<f32>,
    /// It was sent a controller or an expression since it was last run.
    given: bool,
    playing: bool,
    /// It was heard with nothing given to it for so long that it would rest: it plays by itself, and never does.
    alone: bool,
    /// How many slices ago it was looked in on.
    looked: u32,
}

impl Resting {
    /// `params` is how many parameters it has.
    pub fn new(processor: Box<dyn PluginProcessor>, word: Arc<Word>, instrument: bool, params: usize) -> Self {
        // Those that rest are looked in on one after the other.
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let looked = NEXT.fetch_add(1, Ordering::Relaxed) % LOOKS_IN;
        Self { processor, word, instrument, rest: Rest::running(), notes: NoteTracker::default(), values: vec![f32::NAN; params], given: false, playing: false, alone: false, looked }
    }

    fn after(&self) -> After {
        if self.processor.sleeps() {
            return After { fed: ASLEEP, heard: ASLEEP };
        }
        let quiet = if self.instrument { INSTRUMENT } else { EFFECT };
        After { fed: quiet.max(self.word.tail() + PAST_TAIL), heard: quiet }
    }
}

impl PluginProcessor for Resting {
    fn process(&mut self, ctx: &Context, notes: &[NoteOn], params: &[f32], buf: &mut Block, key: Option<&Block>) {
        let len = ctx.len;
        self.notes.offs(ctx.beat, |_, _| {});
        self.notes.ons(notes, |_, _| {}, |_, _, _| {});
        let known = params.len().min(self.values.len());
        if self.values[..known] != params[..known] {
            self.values[..known].copy_from_slice(&params[..known]);
            self.rest.moved();
        }
        if ctx.playing && !self.playing {
            self.rest.stays((STARTS * ctx.sample_rate as f64) as u32);
        }
        self.playing = ctx.playing;
        let asked = self.processor.asks() | self.word.stirred.swap(false, Ordering::Relaxed) | std::mem::take(&mut self.given);
        let fed = asked || !notes.is_empty() || peak(buf, len) > SILENT || key.is_some_and(|key| peak(key, len) > SILENT);
        let stays = self.alone || self.word.watched.load(Ordering::Relaxed) || self.notes.holds();
        let after = (!stays).then(|| self.after());
        let due = !fed && after.is_some_and(|after| self.rest.due(after, ctx.sample_rate));
        if self.rest.rests(fed, after, ctx) {
            self.looked += 1;
            if self.looked < LOOKS_IN {
                if !self.instrument {
                    buf.clear();
                }
                return;
            }
            self.looked = 0;
        }
        self.processor.process(ctx, notes, params, buf, key);
        let heard = peak(buf, len);
        self.alone |= due && heard > SOUNDS;
        self.rest.ran(heard, len);
    }

    fn release_all(&mut self) {
        self.notes.release_all();
        self.processor.release_all();
    }

    fn release_timed(&mut self) {
        self.notes.release_timed();
        self.processor.release_timed();
    }

    fn stop(&mut self) {
        self.processor.stop();
    }

    fn resting(&self) -> bool {
        self.rest.resting()
    }

    fn midi(&mut self, message: [u8; 3]) {
        self.given = true;
        self.processor.midi(message);
    }

    fn expression(&mut self, e: Expression) {
        self.given = true;
        self.processor.expression(e);
    }
}

/// Which channels of a plugin's input have nothing in them in the first `len` samples, a bit for each.
pub fn silent_channels(channels: &[[f32; SLICE]], len: usize) -> u64 {
    channels.iter().take(64).enumerate().filter(|(_, c)| c[..len].iter().all(|x| *x == 0.0)).fold(0, |bits, (i, _)| bits | 1 << i)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    const RATE: f32 = 48000.0;
    const PER_SAMPLE: f64 = 2.0 / RATE as f64;

    /// Rings for a second after each note's end, as loud as its parameter says, and what comes in sounds again
    /// `echo` seconds later. Counts how often it is run.
    #[derive(Default)]
    struct Bell {
        ran: Arc<AtomicU32>,
        level: f32,
        end: f64,
        echo: usize,
        line: Vec<f32>,
        at: usize,
        /// Plays by itself where the song is there, in beats.
        plays: Option<(f64, f64)>,
        sleeps: bool,
        asks: Arc<AtomicBool>,
        heard: Arc<Mutex<Vec<[u8; 3]>>>,
    }

    impl PluginProcessor for Bell {
        fn process(&mut self, ctx: &Context, notes: &[NoteOn], params: &[f32], buf: &mut Block, _: Option<&Block>) {
            self.ran.fetch_add(1, Ordering::Relaxed);
            for i in 0..ctx.len {
                let beat = ctx.beat + i as f64 * ctx.beats_per_sample;
                if let Some(n) = notes.iter().find(|n| !n.is_off() && ctx.sample_at(n.beat) == i) {
                    (self.level, self.end) = (params[0], n.end);
                }
                if beat >= self.end {
                    self.level = if self.level < 1e-5 { 0.0 } else { self.level * 0.9998 };
                }
                let own = if self.plays.is_some_and(|(from, to)| ctx.playing && (from..to).contains(&beat)) { 0.5 } else { self.level };
                let mut out = buf.l[i] + own;
                if self.echo > 0 {
                    self.line.resize(self.echo, 0.0);
                    out += std::mem::replace(&mut self.line[self.at], buf.l[i]);
                    self.at = (self.at + 1) % self.echo;
                }
                (buf.l[i], buf.r[i]) = (out, out);
            }
        }
        fn release_all(&mut self) {
            self.end = f64::NEG_INFINITY;
        }
        fn stop(&mut self) {}
        fn midi(&mut self, message: [u8; 3]) {
            self.heard.lock().unwrap().push(message);
        }
        fn sleeps(&self) -> bool {
            self.sleeps
        }
        fn asks(&mut self) -> bool {
            self.asks.swap(false, Ordering::Relaxed)
        }
    }

    fn note(at: f64, long: f64) -> NoteOn {
        NoteOn { pitch: 60, velocity: 0.8, beat: at * 2.0, end: (at + long) * 2.0, channel: 0 }
    }

    /// What `processor` plays from `from` to `to`, in seconds: given `notes`, a sound of a tenth of a second at each
    /// of `sounds`, and its parameter as `value` has it by then.
    fn play(processor: &mut dyn PluginProcessor, (from, to): (f64, f64), playing: bool, notes: &[NoteOn], sounds: &[f64], value: impl Fn(f64) -> f32) -> Vec<f32> {
        let mut out = Vec::new();
        for slice in (from * RATE as f64) as usize / SLICE..(to * RATE as f64) as usize / SLICE {
            let at = slice * SLICE;
            let beat = at as f64 * PER_SAMPLE;
            let ctx = Context { sample_rate: RATE, beat, position: beat, beats_per_sample: PER_SAMPLE, len: SLICE, tempo: 120.0, playing, frame: at as u64, scale: 0, swing: Default::default(), oversample: 1, behind: 0.0 };
            let mut block = Block::default();
            for i in 0..SLICE {
                let t = (at + i) as f64 / RATE as f64;
                if sounds.iter().any(|s| (*s..s + 0.1).contains(&t)) {
                    block.l[i] = 0.3;
                }
            }
            let here: Vec<NoteOn> = notes.iter().filter(|n| (beat..beat + SLICE as f64 * PER_SAMPLE).contains(&n.beat)).copied().collect();
            processor.process(&ctx, &here, &[value(at as f64 / RATE as f64)], &mut block, None);
            out.extend_from_slice(&block.l);
        }
        out
    }

    fn resting(bell: Bell, instrument: bool) -> (Resting, Arc<Word>, Arc<AtomicU32>) {
        let (word, ran) = (Arc::<Word>::default(), bell.ran.clone());
        (Resting::new(Box::new(bell), word.clone(), instrument, 1), word, ran)
    }

    /// The share of the slices from `from` to `to` that `processor` is run in, with nothing given to it.
    fn runs(processor: &mut Resting, ran: &AtomicU32, (from, to): (f64, f64), playing: bool) -> f64 {
        ran.store(0, Ordering::Relaxed);
        let slices = play(processor, (from, to), playing, &[], &[], |_| 0.5).len() / SLICE;
        ran.load(Ordering::Relaxed) as f64 / slices as f64
    }

    #[test]
    fn a_plugin_that_rests_sounds_as_one_that_never_does() {
        let notes = [note(0.5, 0.5), note(9.0, 0.3), note(30.0, 12.0), note(60.0003, 0.2)];
        let value = |t: f64| if t < 20.0 { 0.5 } else { 0.8 };
        for (instrument, notes, sounds) in [(true, &notes[..], &[][..]), (false, &[][..], &[0.5, 9.0, 30.0, 60.0][..])] {
            let bell = || Bell { echo: if instrument { 0 } else { (RATE * 6.0) as usize }, ..Default::default() };
            let always = play(&mut bell(), (0.0, 70.0), true, notes, sounds, value);
            let (mut processor, _, ran) = resting(bell(), instrument);
            let rested = play(&mut processor, (0.0, 70.0), true, notes, sounds, value);
            assert!(always.iter().any(|x| *x > 0.2) && always == rested, "sample for sample, instrument {instrument}");
            let share = ran.load(Ordering::Relaxed) as f64 / (always.len() / SLICE) as f64;
            assert!(share < 0.75, "it ran {share} of the time");
        }
    }

    #[test]
    fn it_rests_whether_the_song_plays_or_not_and_hears_what_comes() {
        for playing in [false, true] {
            let bell = Bell::default();
            let heard = bell.heard.clone();
            let (mut processor, word, ran) = resting(bell, true);
            assert_eq!(runs(&mut processor, &ran, (0.0, 4.9), playing), 1.0, "not before a good while");
            assert!(runs(&mut processor, &ran, (6.0, 20.0), playing) < 0.04);
            processor.midi([0xB0, 1, 64]);
            assert_eq!(runs(&mut processor, &ran, (20.0, 21.0), playing), 1.0);
            assert_eq!(*heard.lock().unwrap(), [[0xB0, 1, 64]]);
            runs(&mut processor, &ran, (21.0, 26.0), playing);
            assert!(runs(&mut processor, &ran, (26.0, 30.0), playing) < 0.04);
            word.stir();
            assert_eq!(runs(&mut processor, &ran, (30.0, 31.0), playing), 1.0, "put into another state");
        }
    }

    #[test]
    fn it_does_not_rest_where_it_must_not() {
        // A key held down, though nothing is heard of it.
        let (mut processor, _, ran) = resting(Bell::default(), true);
        play(&mut processor, (0.0, 0.1), false, &[NoteOn { end: f64::INFINITY, ..note(0.0, 0.0) }], &[], |_| 0.0);
        assert_eq!(runs(&mut processor, &ran, (0.1, 20.0), false), 1.0);
        processor.release_all();
        assert!(runs(&mut processor, &ran, (20.0, 40.0), false) < 0.5);
        // Its editor is open.
        let (mut processor, word, ran) = resting(Bell::default(), true);
        word.watch(true);
        assert_eq!(runs(&mut processor, &ran, (0.0, 20.0), false), 1.0);
        word.watch(false);
        runs(&mut processor, &ran, (20.0, 26.0), false);
        assert!(runs(&mut processor, &ran, (26.0, 30.0), false) < 0.04);
        // Its tail isn't over.
        for (tail, rests) in [(0.0, true), (30.0, false), (f64::INFINITY, false)] {
            let (mut processor, word, ran) = resting(Bell::default(), false);
            word.set_tail(tail);
            runs(&mut processor, &ran, (0.0, 11.0), false);
            assert_eq!(runs(&mut processor, &ran, (11.0, 25.0), false) < 0.04, rests, "a tail of {tail} s");
        }
        assert_eq!((tail_of(0, u32::MAX, RATE), tail_of(96000, u32::MAX, RATE), tail_of(u32::MAX, u32::MAX, RATE)), (0.0, 2.0, f64::INFINITY));
    }

    #[test]
    fn one_that_says_it_needs_no_running_rests_sooner_and_is_run_when_it_asks() {
        let bell = Bell { sleeps: true, ..Default::default() };
        let asks = bell.asks.clone();
        let (mut processor, _, ran) = resting(bell, true);
        runs(&mut processor, &ran, (0.0, 1.1), false);
        assert!(runs(&mut processor, &ran, (1.1, 4.0), false) < 0.04);
        asks.store(true, Ordering::Relaxed);
        assert_eq!(runs(&mut processor, &ran, (4.0, 4.5), false), 1.0);
    }

    #[test]
    fn one_that_plays_by_itself_does_not_rest_any_more() {
        // From where the song starts nothing of it is lost.
        let (mut processor, _, _) = resting(Bell { plays: Some((40.0, 41.0)), ..Default::default() }, true);
        play(&mut processor, (0.0, 20.0), false, &[], &[], |_| 0.5);
        assert_eq!(play(&mut processor, (20.0, 21.0), true, &[], &[], |_| 0.5)[0], 0.5);
        // Later on a moment is, once.
        let (mut processor, _, ran) = resting(Bell { plays: Some((40.0, 41.0)), ..Default::default() }, true);
        let heard = play(&mut processor, (0.0, 21.0), true, &[], &[], |_| 0.5);
        let lost = heard[(20.0 * RATE as f64) as usize..].iter().position(|x| *x > 0.0).expect("it is heard");
        assert!(lost as f32 / RATE < 0.09, "{lost} samples");
        assert_eq!(runs(&mut processor, &ran, (21.0, 60.0), true), 1.0);
    }
}
