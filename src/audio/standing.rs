//! What the app shows of what is heard: while the song plays, or something is played over it
//! standing still, what comes out of the engine; else what playing up to where it stands would have
//! been heard doing. That is worked out beside, rendering the few seconds before the playhead as an
//! export does, of only those tracks whose sound is followed or drawn: so the picture where the song
//! is stopped, or scrubbed to, is the one that plays there and is exported.

use std::collections::HashSet;
use std::ops::Deref;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use super::heard::{Heard, Replay, Spool};
use super::offline::Offline;
use super::{AudioEngine, snapshot};
use crate::media_cache::MediaCache;
use crate::model::{Project, Uid, visualizer};

/// How much before the playhead is rendered, in seconds: what a card shows of it. A Visualizer that
/// draws more of the past has as much as it does.
const LEAD: f64 = 3.0;

/// And at most, where a film may have been struck that long before, to show on until then.
const FILM_LEAD: f64 = 60.0;

/// How much louder than what dies away after a stop something has to be to be more of it, in dB.
const RISE: f32 = 12.0;

/// What was asked to be worked out: where the song stands, in what project, with which files loaded.
#[derive(PartialEq)]
struct Asked {
    project: Project,
    beat: f64,
    files: u64,
}

#[derive(Default)]
pub struct Listening {
    live: Heard,
    still: Heard,
    /// Whether what is shown is `still`.
    stands: bool,
    /// The quietest of what died away since the song stopped; None once that has, when whatever
    /// comes is something played.
    dying: Option<f32>,
    asked: Option<Asked>,
    job: Option<Receiver<Heard>>,
    /// Whether it was just played on from where it stood.
    begins: bool,
    /// Where the song's start was heard and how far into the song it was, in seconds, as it was
    /// played on from where it stood, until what was before that is known.
    began: Option<(Option<i64>, f64)>,
}

impl Deref for Listening {
    type Target = Heard;

    fn deref(&self) -> &Heard {
        if self.stands { &self.still } else { &self.live }
    }
}

impl Listening {
    /// Goes on to what is heard now of `project`. Says whether that may show anything else than before.
    pub fn update(&mut self, project: &Project, engine: &mut AudioEngine, playing: bool) -> bool {
        let told = engine.take_heard(&mut self.live);
        let (now, playhead) = (engine.sounding(), engine.playhead());
        self.begins = playing && (self.begins || self.asked.is_some());
        let changed = self.go_on(told, now, playing && engine.is_running());
        if playing && let Some(beat) = playhead {
            self.live.place(project.beats_to_seconds(beat));
            self.lead_in();
        }
        changed
    }

    /// The same with the loudest of what the engine `told`, in dB, and the output frame sounding `now`.
    fn go_on(&mut self, told: Option<f32>, now: u64, playing: bool) -> bool {
        if playing {
            self.dying = Some(f32::INFINITY);
            self.asked = None;
            self.live.look(now);
            // Until the first of it is heard, what was shown stays.
            self.stands &= !self.live.hears();
            return true;
        }
        if self.receive() {
            self.stands |= self.dying.is_some();
            return true;
        }
        if let Some(lowest) = self.dying {
            self.dying = match told {
                Some(level) if level > lowest + RISE => None,
                Some(level) => Some(lowest.min(level)),
                None if self.live.over(now) => None,
                None => Some(lowest),
            };
            if self.dying.is_some() {
                return false;
            }
        }
        self.live.look(now);
        let stood = std::mem::replace(&mut self.stands, !self.live.hears());
        told.is_some() || stood != self.stands
    }

    /// Takes what was worked out, once it is. Says whether it was.
    fn receive(&mut self) -> bool {
        let heard = match self.job.as_ref().map(Receiver::try_recv) {
            Some(Ok(heard)) => heard,
            Some(Err(TryRecvError::Disconnected)) => Heard::default(),
            Some(Err(TryRecvError::Empty)) | None => return false,
        };
        self.job = None;
        self.still = heard;
        true
    }

    /// Puts what was worked out for where the song stood until just now before what is heard of it as
    /// it plays, for the pictures that look back; later where it is still being worked out.
    fn lead_in(&mut self) {
        if std::mem::take(&mut self.begins) {
            self.began = Some((self.live.origin(), self.live.song()));
        }
        let Some((origin, song)) = self.began else { return };
        if origin != self.live.origin() {
            self.began = None;
            return;
        }
        self.receive();
        if self.job.is_none() && self.live.hears() {
            self.began = None;
            // Not what is of where it stood before that.
            if self.still.rate() == self.live.rate() && (self.still.song() - song).abs() < 0.5 {
                self.live.follow(&self.still);
            }
        }
    }

    /// Has what is heard at `beat` of `project`, where the song stands, worked out, unless it is the
    /// same as last asked for; one at a time, so while the playhead is dragged it follows as fast as
    /// that goes. `rate` is the engine's.
    pub fn stand(&mut self, project: &Project, beat: f64, rate: f32, silent: &snapshot::Silent, media: &mut MediaCache) {
        let needed = project.heard_tracks(|_| true);
        if needed.is_empty() {
            self.asked = None;
            self.still.restart(rate as f64);
            return;
        }
        if self.job.is_some() || self.asked.as_ref().is_some_and(|a| a.beat == beat && a.files == media.generation() && a.project == *project) {
            return;
        }
        self.asked = Some(Asked { project: project.clone(), beat, files: media.generation() });
        let (tx, rx) = channel();
        self.job = Some(rx);
        let work = heard_at(project, &needed, beat, rate, silent, media);
        let waker = media.waker();
        let thread = std::thread::Builder::new().name("heard".into()).spawn(move || {
            crate::platform::background_thread();
            let _ = tx.send(work());
            waker();
        });
        if thread.is_err() {
            self.job = None;
        }
    }
}

/// What plays before `beat` of `project` on the tracks `needed` as it is heard when the song gets
/// there by what listens to them, for a thread to work out. Plugins are left out: an instrument's track is silent, an effect
/// passes on what goes in.
fn heard_at(project: &Project, needed: &HashSet<Uid>, beat: f64, rate: f32, silent: &snapshot::Silent, media: &mut MediaCache) -> impl FnOnce() -> Heard + Send + 'static {
    // A film played an octave down lasts twice as long; one that hasn't been looked at yet may be any length.
    let films = project.tracks.iter().filter(|t| needed.contains(&t.id)).flat_map(|t| &t.devices).filter(|d| d.on()).flat_map(|d| d.films());
    let longest = films.filter_map(|film| film.path.as_deref()).map(|path| media.info(path).map_or(FILM_LEAD, |i| i.duration * 2.0)).fold(0.0, f64::max);
    let drawn = project.with_master().flat_map(|t| &t.devices).filter(|d| d.on() && d.draws_sound()).map(visualizer::looks_back).fold(LEAD, f64::max);
    let from = (beat - project.seconds_to_beats(longest.clamp(drawn, FILM_LEAD))).max(0.0);
    let mut part = project.clone();
    for track in &mut part.tracks {
        if needed.contains(&track.id) {
            track.clips.retain(|c| c.start < beat && c.end() > from);
        } else {
            // One that only listens is there without a sound of its own.
            track.clips.clear();
            if !track.goes_by_sound() {
                track.devices.clear();
            }
        }
    }
    let snapshot = snapshot::build(&part, false, silent.clone(), rate, &mut Default::default(), None, Some(media), &mut HashSet::new());
    let stands = project.beats_to_seconds(beat);
    let frames = (project.beats_to_seconds(beat - from) * rate as f64).round().max(0.0) as usize;
    move || {
        let (telling, latency) = (snapshot.telling(), snapshot.latency as u64);
        let mut engine = Offline::aside(snapshot, rate, from);
        engine.keep_heard(telling);
        let mut spool = Spool(Vec::new());
        // Written into memory and read from there, neither of which fails.
        let _ = engine.render_heard(&mut vec![0.0; frames * 2], Some(&mut spool));
        let mut replay = Replay::new(&spool.0[..], rate as f64);
        let _ = replay.advance(latency + frames as u64);
        replay.heard.place(stands);
        replay.heard
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::ears::Reports;
    use super::super::heard::Level;
    use super::*;
    use crate::model::{AudioSource, ClipContent, ClipKind, Device, Modulation, Modulator, Note, ParamTarget, follow};

    /// What a Visualizer hears of the project mms opens with, all of it as it is mixed, `seconds` in.
    pub fn demo_at(device: Uid, seconds: f64) -> Heard {
        let (mut project, _) = crate::demo::open();
        project.with_master_mut().for_each(|t| t.devices.retain(|d| !d.draws_sound()));
        let mut visualizer = Device::create("Visualizer", device).unwrap();
        for (index, value) in [(visualizer::MODE, visualizer::SPECTROGRAM), (visualizer::HISTORY, 4)] {
            visualizer.params[index].value = visualizer.params[index].normalize(value as f32);
        }
        project.master.devices.push(visualizer);
        let mut media = MediaCache::new(std::sync::Arc::new(|| {}));
        while crate::render::decoding(&project, &mut media) > 0 {
            media.poll_audio();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let needed = project.heard_tracks(|_| true);
        heard_at(&project, &needed, project.seconds_to_beats(seconds), 48000.0, &None, &mut media)()
    }

    /// A kick on every beat, muted unless `heard`, and a tone turned down by it and drawn: the
    /// project, the kick's track, the tone's and the Visualizer. `late` puts a Limiter, which looks
    /// ahead, on the kick, the tone or neither.
    fn pumped(heard: bool, late: [bool; 2]) -> (Project, Uid, Uid, Uid) {
        let mut project = Project::empty();
        project.tempo = 120.0;
        let (kick, tone) = (project.add_track("Kick"), project.add_track("Tone"));
        for (track, name, pitch, notes, late) in [(kick, "Kick Synth", 36, 8, late[0]), (tone, "Polysynth", 69, 1, late[1])] {
            let mut clip = project.new_clip(ClipKind::Midi, 0.0, 8.0);
            let ClipContent::Midi(m) = &mut clip.content else { unreachable!() };
            for k in 0..notes {
                m.add(Note::new(pitch, k as f64, if notes == 1 { 8.0 } else { 0.25 }, 1.0));
            }
            let mut devices = vec![Device::create(name, project.new_id()).unwrap()];
            if late {
                let mut limiter = Device::create("Limiter", project.new_id()).unwrap();
                let lookahead = limiter.latency_params()[0];
                limiter.params[lookahead].value = 1.0;
                assert!(limiter.builtin_latency(48000.0) > 200, "late enough to tell");
                devices.push(limiter);
            }
            let track = project.track_mut(track).unwrap();
            track.clips.push(clip);
            track.devices = devices;
        }
        project.track_mut(kick).unwrap().mute = !heard;
        let mut visualizer = Device::create("Visualizer", project.new_id()).unwrap();
        visualizer.sidechain = Some(AudioSource::Track(kick));
        let mut follower = Modulator::audio(Some(AudioSource::Track(kick)), vec![Modulation { target: ParamTarget::Volume, amount: -0.6 }]);
        follower.follow.set(follow::ATTACK, 0.0);
        follower.follow.set(follow::RELEASE, 60.0);
        visualizer.add_modulator(follower);
        let id = visualizer.id;
        project.track_mut(tone).unwrap().devices.push(visualizer);
        (project, kick, tone, id)
    }

    /// The sound of `project` from its start, and what was heard at each `every` frames of it.
    fn rendered(project: &Project, frames: usize, every: usize, mut at: impl FnMut(usize, &Heard)) -> Vec<f32> {
        let snapshot = snapshot::build(project, false, None, 48000.0, &mut Default::default(), None, None, &mut HashSet::new());
        let (telling, latency) = (snapshot.telling(), snapshot.latency as u64);
        let mut engine = Offline::new(snapshot, 48000.0, 0.0);
        engine.keep_heard(telling);
        let (mut spool, mut out) = (Spool(Vec::new()), vec![0.0; frames * 2]);
        engine.render_heard(&mut out, Some(&mut spool)).unwrap();
        let mut replay = Replay::new(&spool.0[..], 48000.0);
        for i in (0..frames).step_by(every) {
            replay.advance(latency + i as u64).unwrap();
            replay.heard.place(i as f64 / 48000.0);
            at(i, &replay.heard);
        }
        out.iter().step_by(2).copied().collect()
    }

    fn rms(sound: &[f32]) -> f32 {
        (sound.iter().map(|x| x * x).sum::<f32>() / sound.len() as f32).sqrt()
    }

    #[test]
    fn a_muted_kick_turns_another_track_down_on_each_beat() {
        let (project, _, _, id) = pumped(false, [false; 2]);
        let mut way = Vec::new();
        let out = rendered(&project, 96_000, 480, |_, heard| way.push(heard.followed().at(id, 1)));
        for beat in [24_000, 48_000, 72_000] {
            let (under, over) = (rms(&out[beat + 1_000..beat + 3_000]), rms(&out[beat - 4_000..beat]));
            assert!(under < over * 0.2, "{under:.4} under the kick, {over:.4} before it");
            assert!(way[beat / 480 + 3] > 0.9 && way[beat / 480 - 1] < 0.1, "the picture has it at {:.2} and {:.2}", way[beat / 480 + 3], way[beat / 480 - 1]);
        }
    }

    #[test]
    fn with_none_picked_a_visualizers_modulator_follows_what_that_draws() {
        let (mut project, kick, tone, id) = pumped(false, [false; 2]);
        let device = &mut project.track_mut(tone).unwrap().devices[1];
        device.modulators[0].follow.from = None;
        assert_eq!(device.followed(&device.modulators[0]), Some(AudioSource::Track(kick)));
        let mut way = Vec::new();
        rendered(&project, 48_000, 480, |_, heard| way.push(heard.followed().at(id, 1)));
        assert!(way[53] > 0.9 && way[49] < 0.1, "the kick's beats, not the tone: {:.2} and {:.2}", way[53], way[49]);
    }

    #[test]
    fn a_return_is_followed_by_what_is_sent_to_it_from_tracks_not_heard_in_a_clips_export_too() {
        let (mut project, kick, tone, id) = pumped(true, [true, false]);
        let back = project.add_return(None);
        let send = &mut project.track_mut(kick).unwrap().send_mut(back).unwrap().amount;
        send.value = send.normalize(0.0);
        let device = &mut project.track_mut(tone).unwrap().devices[1];
        device.sidechain = Some(AudioSource::Track(back));
        device.modulators[0].follow.from = None;
        assert_eq!(project.heard_tracks(|_| true), HashSet::from([back, kick]));
        let mut way = Vec::new();
        rendered(&project, 96_000, 480, |_, heard| way.push(heard.followed().at(id, 1)));
        let clip = project.track(tone).unwrap().clips[0].id;
        let mut alone = Vec::new();
        let out = rendered(&crate::render::clip_project(&project, clip), 96_000, 480, |_, heard| alone.push(heard.followed().at(id, 1)));
        for beat in [24_000, 48_000, 72_000] {
            let at = beat / 480;
            assert!(way[at + 3] > 0.9 && way[at - 1] < 0.1, "{:.2} on the beat, {:.2} before", way[at + 3], way[at - 1]);
            let (under, over) = (rms(&out[beat + 1_000..beat + 3_000]), rms(&out[beat - 4_000..beat]));
            assert!(under < over * 0.2, "the tone turned down and no kick: {under:.4} on the beat, {over:.4} before it");
        }
        assert!(way.iter().zip(&alone).all(|(a, b)| (a - b).abs() < 0.01), "in the clip's export it goes as in the song");
    }

    #[test]
    fn it_moves_the_picture_as_its_sound_is_heard_however_late_a_track_is() {
        for late in [[false; 2], [true, false], [false, true]] {
            let (mut project, _, tone, id) = pumped(true, late);
            project.track_mut(tone).unwrap().mute = true;
            let (mut moved, mut drawn) = (None, None);
            let out = rendered(&project, 36_000, 24, |i, heard| {
                if i > 12_000 {
                    moved = moved.or((heard.followed().at(id, 1) > 0.5).then_some(i));
                    drawn = drawn.or(heard.last(id, 24, 0).is_some_and(|s| s.iter().any(|x| x.abs() > 0.1)).then_some(i));
                }
            });
            let heard = 12_000 + out[12_000..].iter().position(|x| x.abs() > 0.1).unwrap();
            for (what, at) in [("moved", moved.unwrap()), ("drawn", drawn.unwrap())] {
                assert!(at.abs_diff(heard) < 150, "{late:?}: heard at {heard}, {what} at {at}");
            }
        }
    }

    #[test]
    fn one_device_is_followed_and_drawn_from_another_track_and_its_own_as_it_is_heard() {
        let (mut project, kick, tone, id) = pumped(true, [true, false]);
        project.track_mut(tone).unwrap().mute = true;
        let out = rendered(&project, 36_000, 36_000, |_, _| {});
        let heard = 12_000 + out[12_000..].iter().position(|x| x.abs() > 0.1).unwrap();
        // Turned off after that, the kick is nowhere but where it is made.
        let mut utility = Device::create("Utility", project.new_id()).unwrap();
        utility.params[crate::model::utility::GAIN].value = 0.0;
        let track = project.track_mut(kick).unwrap();
        track.devices.push(utility);
        let synth = track.devices[0].id;
        for own in [false, true] {
            if own {
                let visualizer = project.track_mut(tone).unwrap().devices.pop().unwrap();
                project.track_mut(kick).unwrap().devices.push(visualizer);
            }
            for (from, hears) in [(AudioSource::Device(synth), true), (AudioSource::Track(kick), false)] {
                let visualizer = project.track_mut(if own { kick } else { tone }).unwrap().devices.last_mut().unwrap();
                (visualizer.sidechain, visualizer.modulators[0].follow.from) = (Some(from), Some(from));
                let (mut moved, mut drawn) = (None, None);
                let out = rendered(&project, 36_000, 24, |i, heard| {
                    if i > 12_000 {
                        moved = moved.or((heard.followed().at(id, 1) > 0.5).then_some(i));
                        drawn = drawn.or(heard.last(id, 24, 0).is_some_and(|s| s.iter().any(|x| x.abs() > 0.1)).then_some(i));
                    }
                });
                assert_eq!(rms(&out), 0.0, "nothing is heard of either track");
                for (what, at) in [("moved", moved), ("drawn", drawn)] {
                    assert!(if hears { at.is_some_and(|at| at.abs_diff(heard) < 150) } else { at.is_none() }, "{from:?}, on its own track {own}: heard at {heard}, {what} at {at:?}");
                }
            }
        }
    }

    #[test]
    fn played_live_in_any_buffers_it_is_what_an_export_has() {
        let (project, _, _, id) = pumped(true, [false, true]);
        let mut exported = Vec::new();
        rendered(&project, 48_000, 64, |_, heard| exported.push((heard.followed().at(id, 1), heard.last(id, 64, 1))));
        for buffer in [128, 1_000] {
            let snapshot = snapshot::build(&project, false, None, 48000.0, &mut Default::default(), None, None, &mut HashSet::new());
            let latency = snapshot.latency as usize;
            let mut engine = Offline::new(snapshot, 48000.0, 0.0);
            let (reports, mut told) = Reports::new(1 << 14, 1 << 12, 1);
            engine.connect_heard(reports);
            let mut heard = Heard::new(48000.0);
            let mut out = vec![0.0; buffer * 2];
            let (mut played, mut next) = (0, 0);
            while next < exported.len() - 1 {
                engine.play(&mut out);
                played += buffer;
                while let Ok(level) = told.levels.pop() {
                    heard.level(level);
                }
                while let Ok(sound) = told.sounds.pop() {
                    heard.sound(&sound);
                }
                while next < exported.len() - 1 && latency + next * 64 <= played {
                    heard.look((latency + next * 64) as u64);
                    let (value, sound) = &exported[next];
                    let live = heard.followed().at(id, 1);
                    // Each block tells where it ends, and those fall elsewhere: as of a block sooner or later.
                    let near = exported[next.saturating_sub(1)..=next + 1].iter().fold((1f32, 0f32), |m, (v, _)| (m.0.min(*v), m.1.max(*v)));
                    assert!(live > near.0 - 0.01 && live < near.1 + 0.01, "in {buffer}s, at {next}: {live:.3}, exported at {value:.3}");
                    // A note may start a sample sooner or later with where the blocks fall.
                    let same = |ago: u64| match (heard.last(id, 64, ago), sound) {
                        (Some(a), Some(b)) => a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3),
                        (a, b) => a.is_none() && b.is_none(),
                    };
                    assert!((0..=2).any(same), "in {buffer}s, at {next}: {:?}, exported as {sound:?}", heard.last(id, 64, 1));
                    next += 1;
                }
            }
        }
    }

    #[test]
    fn where_the_song_stands_is_as_it_is_when_it_plays_there() {
        let (project, _, _, id) = pumped(true, [true, false]);
        // How high the lows and the middle stand now and over the last second.
        let drawn = |heard: &Heard| -> Vec<f32> { heard.spectra(id, 0.3, &heard.past(1.0, 8)).iter().flat_map(|s| [s[38], s[136]]).map(crate::ui::spectrum::height).collect() };
        let mut exported = Vec::new();
        rendered(&project, 96_000, 2_400, |_, heard| exported.push((heard.followed().at(id, 1), drawn(heard))));
        let mut media = MediaCache::new(std::sync::Arc::new(|| {}));
        let needed = project.heard_tracks(|_| true);
        for picture in [0, 1, 11, 21, 33, 39] {
            let stood = heard_at(&project, &needed, picture as f64 * 0.1, 48000.0, &None, &mut media)();
            let (value, spectrum) = &exported[picture];
            assert!((stood.followed().at(id, 1) - value).abs() < 0.02, "picture {picture}: {:.3}, played {value:.3}", stood.followed().at(id, 1));
            let drawn = drawn(&stood);
            assert!(drawn.len() == spectrum.len() && drawn.iter().zip(spectrum).all(|(a, b)| (a - b).abs() < 0.02), "picture {picture} draws {drawn:?}, played {spectrum:?}");
        }
    }

    #[test]
    fn a_film_struck_long_before_the_playhead_shows_where_the_song_stands() {
        use crate::films::tests::{drums, film, loaded, playing};
        let path = std::env::temp_dir().join(format!("mms-standing-film-{}.mp4", std::process::id()));
        film(&path, 0, 25);
        let mut project = Project::empty();
        project.tempo = 120.0;
        // An octave down it lasts 5 s.
        let (device, notes) = drums(&mut project, &[(&path, -12.0)]);
        let (track, id) = playing(&mut project, device, &[(notes[0], 1.0, 0.25)]);
        let mut media = loaded(&project);
        let needed = project.heard_tracks(|_| true);
        assert_eq!(needed, HashSet::from([track]));
        for (seconds, at) in [(0.4, None), (0.7, Some(0.1)), (5.0, Some(2.25)), (5.6, None)] {
            let stood = heard_at(&project, &needed, seconds * 2.0, 48000.0, &None, &mut media)();
            let film = stood.film(id).map(|f| f.at);
            assert!(film.is_some() == at.is_some() && film.zip(at).is_none_or(|(a, b)| (a - b).abs() < 0.004), "at {seconds} s: {film:?}, not {at:?}");
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_film_played_while_the_song_is_stopped_takes_over_from_where_it_stands() {
        use super::super::heard::{Film, Shot};
        let shot = |listening: &mut Listening, frame: u64, struck: u64| {
            let film = Film { sample: 0, struck, at: (frame - struck) as f64 / 48000.0 };
            Some(if listening.live.shot(Shot { device: Uid(1), frame, film: Some(film) }) { f32::INFINITY } else { -120.0 })
        };
        let mut listening = Listening::default();
        for frame in (1_000..48_000).step_by(1_000) {
            let told = shot(&mut listening, frame, 1_000);
            listening.go_on(told, frame, true);
        }
        // Stopped, it rings on, but the picture stays.
        for frame in (48_000..60_000).step_by(1_000) {
            let told = shot(&mut listening, frame, 1_000);
            assert!(!listening.go_on(told, frame, false));
        }
        assert_eq!(listening.film(Uid(1)).unwrap().at, 46_000.0 / 48_000.0);
        let told = shot(&mut listening, 61_000, 60_500);
        assert!(listening.go_on(told, 61_000, false));
        assert_eq!(listening.film(Uid(1)).unwrap().struck, 60_500);
    }

    fn tell(listening: &mut Listening, frame: u64, level: f32, value: f32) -> Option<f32> {
        listening.live.level(Level { device: Uid(1), modulator: 0, frame, level, value });
        Some(level)
    }

    fn shown(listening: &Listening) -> f32 {
        listening.followed().at(Uid(1), 0)
    }

    #[test]
    fn what_dies_away_after_a_stop_leaves_the_picture_be_and_what_is_played_then_moves_it() {
        let mut listening = Listening::default();
        for frame in (0..48_000).step_by(1_000) {
            let told = tell(&mut listening, frame, -10.0, 0.8);
            listening.go_on(told, frame, true);
        }
        assert_eq!(shown(&listening), 0.8);
        // Stopped: it fades, and where the song stands is worked out meanwhile.
        let (tx, rx) = channel();
        listening.job = Some(rx);
        for k in 1..10 {
            let told = tell(&mut listening, 48_000 + k * 1_000, -10.0 - 5.0 * k as f32, 0.8 - 0.08 * k as f32);
            listening.go_on(told, 48_000 + k * 1_000, false);
            assert_eq!(shown(&listening), 0.8, "where it was as it stopped");
        }
        let mut still = Heard::new(48_000.0);
        still.level(Level { device: Uid(1), modulator: 0, frame: 500, level: -12.0, value: 0.7 });
        still.look(500);
        tx.send(still).unwrap();
        assert!(listening.go_on(None, 58_000, false));
        assert_eq!(shown(&listening), 0.7, "where the song stands");
        listening.go_on(None, 90_000, false);
        assert_eq!(shown(&listening), 0.7);
        // A note played over it.
        let told = tell(&mut listening, 91_000, -8.0, 0.9);
        assert!(listening.go_on(told, 91_000, false));
        assert_eq!(shown(&listening), 0.9);
        assert!(listening.go_on(None, 120_000, false), "once it is over");
        assert_eq!(shown(&listening), 0.7);
        // Played on, the engine's first word takes over.
        listening.go_on(None, 121_000, true);
        assert_eq!(shown(&listening), 0.7);
        let told = tell(&mut listening, 122_000, -8.0, 0.3);
        listening.go_on(told, 122_000, true);
        assert_eq!(shown(&listening), 0.3);
    }
}
