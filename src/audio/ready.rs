//! Waiting for the plugins that were loaded for a render to play.
//!
//! Some say they are loaded and go on loading their sound on threads of their own, for as long as that takes by
//! the clock. What they are to play meanwhile isn't heard, and as a render is faster than the clock, that was the
//! first seconds of the song. None tells when it is done: so an instrument is given the notes it is to play, one
//! at a time, until one sounds, and that has faded before the render begins.

use std::time::{Duration, Instant};

use super::dsp::{Block, Context, NoteOn, PluginProcessor, Processor, SLICE, peak};
use super::snapshot::Snapshot;

/// How long all are left alone at first, and one that didn't play at once is after it does, for the rest of its sound.
const SETTLES: Duration = Duration::from_millis(300);
/// How long until one that is silent is tried again, and until it is taken to be silent.
const AGAIN: Duration = Duration::from_millis(50);
const LONGEST: Duration = Duration::from_secs(10);
/// How many different notes are tried: one may be of a key with nothing on it.
const NOTES: usize = 8;
/// How long a note is held, in seconds of its sound: the first time, and at the most, for what comes in slowly.
const HELD: (f32, f32) = (0.1, 1.0);
/// How long it may take to fade, and how long it is quiet when it has, in seconds of its sound.
const FADES: f32 = 10.0;
const QUIET: f32 = 0.1;
/// Below this it is silent.
const SILENT: f32 = 1e-4;

/// Whether there is anything in `snapshot` to wait for.
pub fn needed(snapshot: &Snapshot) -> bool {
    snapshot.tracks.iter().chain([&snapshot.master]).flat_map(|t| &t.devices).any(|s| s.enabled && matches!(s.processor, Some(Processor::Plugin(_))))
}

/// Waits until the plugins in `snapshot`, which is to be rendered from the beat `start`, play, or `over` says that
/// it isn't wanted any more. For a thread that may wait: some load on the one they were made on.
pub fn wait(snapshot: &mut Snapshot, sample_rate: f32, start: f64, over: &dyn Fn() -> bool) {
    wait_for(snapshot, sample_rate, start, over, LONGEST);
}

fn wait_for(snapshot: &mut Snapshot, sample_rate: f32, start: f64, over: &dyn Fn() -> bool, longest: Duration) {
    if !needed(snapshot) {
        return;
    }
    std::thread::sleep(SETTLES);
    let until = Instant::now() + longest;
    let tempo = snapshot.tempo;
    for track in &mut snapshot.tracks {
        let mut notes: Vec<NoteOn> = Vec::new();
        for (_, note) in track.notes.iter().filter(|(_, n)| n.end > start) {
            if notes.len() < NOTES && notes.iter().all(|n| n.pitch != note.pitch) {
                notes.push(*note);
            }
        }
        if notes.is_empty() {
            continue;
        }
        super::render::update_values(track, start);
        for slot in track.devices.iter_mut().filter(|s| s.enabled && s.instrument) {
            let Some(Processor::Plugin(plugin)) = &mut slot.processor else { continue };
            Trial { plugin: plugin.as_mut(), values: &slot.values, sample_rate, tempo, start, played: 0 }.run(&notes, until, over);
        }
    }
}

struct Trial<'a> {
    plugin: &'a mut dyn PluginProcessor,
    values: &'a [f32],
    sample_rate: f32,
    tempo: f64,
    start: f64,
    /// How many samples it has played.
    played: u64,
}

impl Trial<'_> {
    fn run(&mut self, notes: &[NoteOn], until: Instant, over: &dyn Fn() -> bool) {
        let mut held = HELD.0;
        for tries in 0.. {
            let note = NoteOn { end: f64::INFINITY, ..notes[tries % notes.len()] };
            let sounds = self.play(Some(note), held, false) > SILENT;
            self.plugin.release_all();
            if sounds {
                if tries > 0 {
                    std::thread::sleep(SETTLES);
                }
                break;
            }
            if over() || Instant::now() >= until {
                break;
            }
            std::thread::sleep(AGAIN);
            if tries % notes.len() == notes.len() - 1 {
                held = (held * 2.0).min(HELD.1);
            }
        }
        self.play(None, FADES, true);
    }

    /// The loudest of what it plays for `seconds`, or until it is quiet.
    fn play(&mut self, note: Option<NoteOn>, seconds: f32, fades: bool) -> f32 {
        let slices = |seconds: f32| (seconds * self.sample_rate / SLICE as f32).ceil() as usize;
        let (all, quiet) = (slices(seconds), slices(QUIET));
        let beats_per_sample = self.tempo / 60.0 / self.sample_rate as f64;
        let (mut most, mut silent) = (0f32, 0);
        for i in 0..all {
            let beat = self.start + self.played as f64 * beats_per_sample;
            // The song stands where it will start. So does the clock by which a parameter that the plugin moves is
            // left to it for a while: it starts anew with the render.
            let ctx = Context {
                sample_rate: self.sample_rate,
                beat,
                position: self.start,
                beats_per_sample,
                behind: 0.0,
                len: SLICE,
                tempo: self.tempo,
                playing: false,
                frame: 0,
                scale: 0,
                swing: Default::default(),
                oversample: 1,
            };
            let note = note.filter(|_| i == 0).map(|n| NoteOn { beat, ..n });
            let mut block = Block::default();
            self.plugin.process(&ctx, note.as_slice(), self.values, &mut block, None);
            self.played += SLICE as u64;
            let loud = peak(&block, SLICE);
            most = most.max(loud);
            silent = if loud > SILENT { 0 } else { silent + 1 };
            if fades && silent >= quiet {
                break;
            }
        }
        most
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::super::offline::Offline;
    use super::*;
    use crate::model::{ClipContent, ClipKind, Device, Note, PluginFormat, PluginRef, Project};

    const RATE: f32 = 48000.0;

    /// Plays nothing before it is `loaded`, by the clock, and forgets the notes it was given until then. A note
    /// rings for a while after its end.
    struct Late {
        loaded: Instant,
        end: f64,
        level: f32,
    }

    impl PluginProcessor for Late {
        fn process(&mut self, ctx: &Context, notes: &[NoteOn], _: &[f32], buf: &mut Block, _: Option<&Block>) {
            let note = notes.iter().find(|n| !n.is_off() && Instant::now() >= self.loaded).map(|n| (ctx.sample_at(n.beat), n.end));
            for i in 0..ctx.len {
                if let Some((_, end)) = note.filter(|(at, _)| *at == i) {
                    (self.end, self.level) = (end, 0.5);
                }
                if ctx.beat + i as f64 * ctx.beats_per_sample >= self.end {
                    self.level *= 0.9995;
                }
                buf.l[i] += self.level;
                buf.r[i] += self.level;
            }
        }
        fn release_all(&mut self) {
            self.end = f64::NEG_INFINITY;
        }
        fn stop(&mut self) {}
    }

    /// Four beats at 120 bpm, a note on each but the first, played by a plugin that takes `loads` ms.
    fn song(loads: u64) -> Box<Snapshot> {
        let mut project = Project::empty();
        project.tempo = 120.0;
        let track = project.add_track("Late");
        let mut clip = project.new_clip(ClipKind::Midi, 0.0, 4.0);
        if let ClipContent::Midi(m) = &mut clip.content {
            for beat in 1..4 {
                m.add(Note::new(36, beat as f64, 0.25, 0.9));
            }
        }
        let id = project.new_id();
        let track = project.track_mut(track).unwrap();
        track.volume.value = track.volume.normalize(0.0);
        track.clips.push(clip);
        let mut device = Device::create("Polysynth", id).unwrap();
        device.plugin = Some(PluginRef { format: PluginFormat::Vst3, id: "late".into(), path: "/nowhere".into(), state: None });
        track.insert_device(device);
        let mut snapshot = super::super::snapshot::build(&project, false, None, RATE, &mut Default::default(), None, None, &mut HashSet::new());
        let slot = snapshot.tracks.iter_mut().flat_map(|t| &mut t.devices).find(|s| s.id == id).unwrap();
        slot.processor = Some(Processor::Plugin(Box::new(Late { loaded: Instant::now() + Duration::from_millis(loads), end: 0.0, level: 0.0 })));
        (slot.enabled, slot.plays) = (true, true);
        snapshot
    }

    /// The loudest of each beat, but for its last slice: a note on the edge of one may begin a sample early.
    fn beats(snapshot: Box<Snapshot>) -> Vec<f32> {
        let mut out = vec![0.0; (2.0 * RATE) as usize * 2];
        Offline::new(snapshot, RATE, 0.0).render(&mut out);
        out.chunks((0.5 * RATE) as usize * 2).map(|beat| beat[..beat.len() - 2 * SLICE].iter().fold(0f32, |m, v| m.max(v.abs()))).collect()
    }

    #[test]
    fn a_render_waits_for_an_instrument_that_is_still_loading_its_sound() {
        assert!(beats(song(60_000)).iter().all(|b| *b == 0.0), "rendered at once it is silent");
        let mut song = song(900);
        wait(&mut song, RATE, 0.0, &|| false);
        let beats = beats(song);
        assert!(beats[0] < SILENT, "nothing is left of the note it was tried with: {beats:?}");
        assert!(beats[1..].iter().all(|b| *b > 0.3), "{beats:?}");
    }

    #[test]
    fn one_that_stays_silent_is_not_waited_for_without_end() {
        let took = |over: bool, longest: u64| {
            let started = Instant::now();
            wait_for(&mut song(60_000), RATE, 0.0, &|| over, Duration::from_millis(longest));
            started.elapsed()
        };
        assert!(took(false, 400) >= Duration::from_millis(700));
        assert!(took(true, 60_000) < Duration::from_secs(20), "nor when it isn't wanted any more");
    }

    #[test]
    fn a_song_without_plugins_is_not_held_up() {
        let mut song = song(0);
        song.tracks.iter_mut().flat_map(|t| &mut t.devices).for_each(|s| s.processor = None);
        assert!(!needed(&song));
        let started = Instant::now();
        wait(&mut song, RATE, 0.0, &|| false);
        assert!(started.elapsed() < SETTLES);
    }
}
