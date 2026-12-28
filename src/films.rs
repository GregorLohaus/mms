//! Films played as samples, by a Drum Machine's pads or a Sampler: what is heard of one is seen too,
//! as its track's picture. The samplers tell where in which film they are as it is heard
//! (`audio::heard`), at whatever pitch, round loops and from slice to slice.

use std::path::PathBuf;

use crate::audio::heard::Heard;
use crate::media_cache::MediaCache;
use crate::model::{Device, MediaRef, Track, drum_machine, sampler};
use crate::script::sound::Node;

/// What `track` shows of the films on it now, and where in its file that is, in seconds: of all that
/// sound, the one struck last.
pub fn showing<'a>(track: &'a Track, heard: &Heard) -> Option<(&'a MediaRef, f64)> {
    let films = track.devices.iter().filter(|d| d.on()).filter_map(|d| {
        let film = heard.film(d.id)?;
        Some((film.struck, d.film(film.sample)?, film.at))
    });
    films.max_by_key(|(struck, ..)| *struck).map(|(_, media, at)| (media, at))
}

/// Has the first pictures of all `track`'s films ready, so that one struck shows at once.
pub fn stand_by(track: &Track, media: &mut MediaCache) {
    for device in track.devices.iter().filter(|d| d.on() && d.plays_films()) {
        for (path, at) in starts(device, media) {
            media.stand_by(&path, at);
        }
    }
}

/// Where in which files `device` starts its films, in seconds.
fn starts(device: &Device, media: &mut MediaCache) -> Vec<(PathBuf, f64)> {
    if let Some(kit) = &device.kit {
        let share = |pad: usize| kit.pads[pad].real().get(drum_machine::sample::START).map_or(0.0, |s| *s as f64 / 100.0);
        return (0..kit.pads.len()).filter_map(|pad| start(device.film(pad as u32)?, 0.0, None, share(pad), media)).collect();
    }
    if let Some(script) = &device.script {
        let said = script.said();
        let Some(plan) = said.as_ref().as_ref().ok().and_then(|s| s.instrument()) else { return Vec::new() };
        // Where each starts to be played, as far as that is said by a number.
        let from = |read: usize| plan.voice.parts().find_map(|(_, n)| match n {
            Node::Sample { read: r, from: at, .. } | Node::Grains { read: r, position: at, .. } if *r == read => at.still(),
            _ => None,
        });
        return (0..plan.reads.len()).filter_map(|read| start(device.film(read as u32)?, 0.0, None, from(read).unwrap_or(0.0), media)).collect();
    }
    let Some(of) = &device.sampler else { return Vec::new() };
    let share = device.params.get(sampler::START).map_or(0.0, |p| p.denormalize(p.value) as f64 / 100.0);
    let sliced = if of.slices { crate::audio::sampler::slice_zones(&of.slicing, media) } else { Vec::new() };
    let zones = if of.slices { &sliced } else { &of.zones };
    zones.iter().filter_map(|z| start(z.media.as_ref().filter(|m| m.is_film())?, z.start, z.end, share, media)).collect()
}

/// `share` of the way into `film`, played from `from` to `to`, or to its end.
fn start(film: &MediaRef, from: f64, to: Option<f64>, share: f64, media: &mut MediaCache) -> Option<(PathBuf, f64)> {
    let (path, from) = (film.path.clone()?, from.max(0.0));
    let to = to.or_else(|| Some(media.info(&path)?.duration))?;
    Some((path, from + (to - from) * share))
}

#[cfg(test)]
pub mod tests {
    use std::io::Write;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;
    use crate::audio::heard::{Film, Replay, Spool};
    use crate::audio::offline::{Offline, prepare};
    use crate::model::sampler::{Cuts, LoopMode, Zone};
    use crate::model::{ClipContent, ClipKind, Note, Project, Uid};

    pub const FPS: f64 = 10.0;

    /// A silent film at `path`, ten pictures a second, `from` grey getting lighter by 10 each.
    pub fn film(path: &Path, from: u8, pictures: u8) {
        let (width, height) = (64, 36);
        let mut child = crate::platform::command("ffmpeg")
            .args(["-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", &format!("{width}x{height}"), "-r", "10", "-i", "-"])
            .args(crate::ffmpeg::h264(10, "medium", crate::ffmpeg::Picture { width, height, fps: FPS }))
            .arg(path)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        for k in 0..pictures {
            let grey = from + k * 10;
            stdin.write_all(&[grey, grey, grey, 255].repeat((width * height) as usize)).unwrap();
        }
        drop(stdin);
        assert!(child.wait().unwrap().success());
    }

    fn media_ref(path: &Path) -> MediaRef {
        let mut media = MediaRef::default();
        media.set_path(path.to_path_buf());
        media
    }

    /// A track in `project` with `device` playing `notes`: their pitches, where they start and how
    /// long they are, in beats.
    pub fn playing(project: &mut Project, device: Device, notes: &[(u8, f64, f64)]) -> (Uid, Uid) {
        let track = project.add_track("Films");
        let mut clip = project.new_clip(ClipKind::Midi, 0.0, 8.0);
        let ClipContent::Midi(m) = &mut clip.content else { unreachable!() };
        for (pitch, start, length) in notes {
            m.add(Note::new(*pitch, *start, *length, 1.0));
        }
        let id = device.id;
        let t = project.track_mut(track).unwrap();
        t.clips.push(clip);
        t.devices = vec![device];
        (track, id)
    }

    /// A Drum Machine with `films` on its first pads, tuned so many semitones up, and its pads' notes.
    pub fn drums(project: &mut Project, films: &[(&Path, f32)]) -> (Device, Vec<u8>) {
        let mut device = Device::create("Drum Machine", project.new_id()).unwrap();
        let mut notes = Vec::new();
        for (pad, (path, tune)) in films.iter().enumerate() {
            device.samples[pad] = Some(media_ref(path));
            let pad = &mut device.kit.as_mut().unwrap().pads[pad];
            pad.source = drum_machine::Source::Sample;
            pad.choke = 0;
            let mut params = pad.params(pad.source);
            let tuned = &mut params[drum_machine::sample::TUNE];
            tuned.value = tuned.normalize(*tune);
            pad.set_params(pad.source, &params);
            notes.push(pad.note);
        }
        (device, notes)
    }

    pub fn loaded(project: &Project) -> MediaCache {
        let mut media = MediaCache::new(Arc::new(|| {}));
        for _ in 0..500 {
            media.poll_audio();
            if crate::render::decoding(project, &mut media) == 0 {
                return media;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the films don't load");
    }

    /// What `device` shows at each of `times`, in seconds of `project` played from its start.
    fn shown(project: &Project, device: Uid, times: &[f64]) -> Vec<Option<Film>> {
        let mut media = loaded(project);
        let (snapshot, _instances) = prepare(project, 48000.0, &mut crate::plugin::PluginHost::new(Arc::new(|| {})), &mut media);
        let (telling, latency) = (snapshot.telling(), snapshot.latency as u64);
        let mut engine = Offline::new(snapshot, 48000.0, 0.0);
        engine.keep_heard(telling);
        let mut spool = Spool(Vec::new());
        engine.render_heard(&mut vec![0.0; 48000 * 2 * 4], Some(&mut spool)).unwrap();
        let mut replay = Replay::new(&spool.0[..], 48000.0);
        let at = |t: &f64| {
            replay.advance(latency + (t * 48000.0) as u64).unwrap();
            replay.heard.film(device)
        };
        times.iter().map(at).collect()
    }

    /// Asserts which sample shows, and how far in it is, at each time.
    fn assert_shown(project: &Project, device: Uid, expected: &[(f64, Option<(u32, f64)>)]) {
        let times: Vec<f64> = expected.iter().map(|e| e.0).collect();
        for (film, (time, expected)) in shown(project, device, &times).iter().zip(expected) {
            let film = film.map(|f| (f.sample, f.at));
            let near = match (film, expected) {
                (Some(film), Some(expected)) => film.0 == expected.0 && (film.1 - expected.1).abs() < 0.004,
                (film, expected) => film.is_none() && expected.is_none(),
            };
            assert!(near, "at {time} s it shows {film:?}, not {expected:?}");
        }
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mms-films-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_pads_film_is_where_its_hit_is_however_it_is_tuned_and_however_late_the_mix() {
        let dir = folder("pads");
        let (one, two) = (dir.join("one.mp4"), dir.join("two.mp4"));
        film(&one, 0, 20);
        film(&two, 50, 10);
        for late in [false, true] {
            let mut project = Project::empty();
            project.tempo = 120.0;
            let (device, notes) = drums(&mut project, &[(&one, 0.0), (&two, 12.0)]);
            // The first at 0.5 s, the second, twice as fast, over it at 1 s; the first again at 3 s.
            let (track, id) = playing(&mut project, device, &[(notes[0], 1.0, 0.25), (notes[1], 2.0, 0.25), (notes[0], 6.0, 0.25), (notes[0], 6.5, 0.25)]);
            if late {
                let mut limiter = Device::create("Limiter", project.new_id()).unwrap();
                let lookahead = limiter.latency_params()[0];
                limiter.params[lookahead].value = 1.0;
                project.track_mut(track).unwrap().devices.push(limiter);
            }
            assert_shown(
                &project,
                id,
                &[
                    (0.49, None),
                    (0.6, Some((0, 0.1))),
                    (0.95, Some((0, 0.45))),
                    (1.1, Some((1, 0.2))),
                    (1.45, Some((1, 0.9))),
                    // Over, and the first plays on under it.
                    (1.6, Some((0, 1.1))),
                    (2.6, None),
                    (3.2, Some((0, 0.2))),
                    (3.3, Some((0, 0.05))),
                ],
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_samplers_film_follows_its_key_goes_round_its_loop_and_ends_with_its_note() {
        let dir = folder("zones");
        let path = dir.join("film.mp4");
        film(&path, 0, 20);
        let mut project = Project::empty();
        project.tempo = 120.0;
        let mut device = Device::create("Sampler", project.new_id()).unwrap();
        let zone = Zone { media: Some(media_ref(&path)), root: 60, keys: [0, 127], start: 0.5, end: Some(1.0), looping: LoopMode::Forward, loop_start: 0.5, loop_end: Some(1.0), ..Zone::default() };
        let zone = device.sampler.as_mut().unwrap().add([zone])[0];
        let (_, id) = playing(&mut project, device, &[(60, 0.0, 3.0), (72, 4.0, 1.0)]);
        assert_shown(&project, id, &[(0.2, Some((zone, 0.7))), (0.6, Some((zone, 0.6))), (1.4, Some((zone, 0.9))), (1.8, None), (2.1, Some((zone, 0.7))), (2.35, Some((zone, 0.7))), (3.0, None)]);

        // Cut into four parts, a key each from C1.
        let track = project.tracks.iter_mut().find(|t| t.devices.iter().any(|d| d.id == id)).unwrap();
        let sampler = track.devices[0].sampler.as_mut().unwrap();
        sampler.slice(path);
        (sampler.slicing.cuts, sampler.slicing.parts, sampler.slicing.first) = (Cuts::Equal, 4, 60);
        let ClipContent::Midi(m) = &mut track.clips[0].content else { unreachable!() };
        m.notes[0].pitch = 63;
        m.notes[1].pitch = 61;
        let at: Vec<_> = shown(&project, id, &[0.2, 2.2]).iter().map(|f| (f.unwrap().at * 100.0).round()).collect();
        assert_eq!(at, [170.0, 70.0], "each key's own part");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_scripts_film_is_where_its_note_reads_it() {
        let dir = folder("script");
        let path = dir.join("film.mp4");
        film(&path, 0, 20);
        let mut project = Project::empty();
        project.tempo = 120.0;
        let mut device = Device::create("Instrument Script", project.new_id()).unwrap();
        let script = "local s = sample('Film')\nreturn instrument { voice = function(note) return mix { s:play { pitch = note.pitch, from = 0.25 } }:amp { release = 20 } end }";
        let script = crate::model::Script { language: crate::script::Language::Instrument, text: script.into(), plays: script.into() };
        device.set_script(script);
        assert!(device.load_script_sample(0, path.clone()) && !device.load_script_sample(1, path.clone()));
        assert_eq!((device.films().count(), device.params[0].name.as_str()), (1, "Film Root"));
        let (_, id) = playing(&mut project, device, &[(60, 0.0, 1.0), (72, 4.0, 1.0)]);
        assert_shown(&project, id, &[(0.2, Some((0, 0.7))), (0.4, Some((0, 0.9))), (1.0, None), (2.2, Some((0, 0.9)))]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_film_struck_again_shows_its_start_at_once() {
        let dir = folder("opening");
        let path = dir.join("film.mp4");
        film(&path, 0, 20);
        let ctx = eframe::egui::Context::default();
        let mut media = MediaCache::new(Arc::new(|| {}));
        media.set_live(true);
        let mut project = Project::empty();
        let (device, _) = drums(&mut project, &[(&path, 0.0)]);
        let (track, _) = playing(&mut project, device, &[]);
        for _ in 0..200 {
            stand_by(project.track(track).unwrap(), &mut media);
            media.collect();
            std::thread::sleep(Duration::from_millis(5));
        }
        let grey = |media: &mut MediaCache, at: f64| media.film_frame(&ctx, &path, at).map(|f| f.pixels[0] as i32);
        for hit in 0..5 {
            // With no time at all to decode anything.
            for (at, expected) in [(0.0, 0), (0.1, 10), (0.2, 20)] {
                let shown = grey(&mut media, at).unwrap();
                assert!((shown - expected).abs() <= 5, "hit {hit}: {shown} at {at} s, not {expected}");
            }
        }
        // And what comes after goes on from there.
        for _ in 0..200 {
            grey(&mut media, 0.5);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!((grey(&mut media, 0.5).unwrap() - 50).abs() <= 5);
        // Windows keeps a file for as long as something has it open.
        drop(media);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
