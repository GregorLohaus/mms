//! What sounds and looks alike lies together, always in the same place, and is found out once.

use std::f32::consts::TAU;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::layout::{Point, lay_out};
use super::*;
use crate::audio_data::{AudioBuffer, write_wav};

const RATE: u32 = 48000;

/// The same noise for the same `seed`, a sample at a time.
fn noise(seed: u32) -> impl FnMut() -> f32 {
    let mut x = seed.wrapping_mul(2_654_435_761).max(1);
    move || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

fn made(seconds: f32, mut at: impl FnMut(f32) -> f32) -> Vec<f32> {
    (0..(seconds * RATE as f32) as usize).map(|i| at(i as f32 / RATE as f32)).collect()
}

/// A sound of `kind`, one of many: `n` has each a little different.
fn sound(kind: Kind, n: u32) -> Vec<f32> {
    let mut hiss = noise(n * 97 + kind as u32 + 1);
    let by = 1.0 + (n % 7) as f32 * 0.05;
    let mut phase = 0.0f32;
    let mut low = 0.0f32;
    match kind {
        Kind::Kick => made(0.4, |t| {
            phase += TAU * (48.0 * by + 160.0 * (-t * 45.0).exp()) / RATE as f32;
            phase.sin() * (-t * 11.0 / by).exp()
        }),
        Kind::Snare => made(0.25, |t| (TAU * 190.0 * by * t).sin() * (-t * 28.0).exp() * 0.5 + hiss() * (-t * 20.0 / by).exp() * 0.5),
        Kind::Hat => {
            let mut before = 0.0;
            made(0.2, |t| {
                let v = hiss();
                let high = v - before;
                before = v;
                high * (-t * 35.0 / by).exp() * 0.4
            })
        }
        Kind::Percussion => made(0.3, |t| (TAU * 330.0 * by * t).sin() * (-t * 22.0).exp()),
        Kind::Bass => made(1.8, |t| ((TAU * 62.0 * by * t).sin() + 0.4 * (TAU * 124.0 * by * t).sin()) * (-t * 1.6).exp() * 0.6),
        Kind::Note => made(2.5, |t| (1..7).map(|h| (TAU * 330.0 * by * h as f32 * t).sin() / h as f32).sum::<f32>() * (-t * 1.4).exp() * 0.4),
        Kind::Texture => made(3.0, |t| {
            low += (hiss() - low) * 0.35 * by;
            low * (t * 3.0).min(1.0) * 0.6
        }),
        Kind::Loop => {
            let (kick, hat) = (sound(Kind::Kick, n), sound(Kind::Hat, n));
            let step = (0.25 / by * RATE as f32) as usize;
            let mut out = vec![0.0; step * 16];
            for beat in 0..16 {
                for (o, v) in out[beat * step..].iter_mut().zip(if beat % 4 == 0 { &kick } else { &hat }) {
                    *o += v;
                }
            }
            out
        }
        Kind::Video => unreachable!(),
    }
}

const SOUNDS: [Kind; 8] = [Kind::Kick, Kind::Snare, Kind::Hat, Kind::Percussion, Kind::Bass, Kind::Note, Kind::Texture, Kind::Loop];

fn heard(kind: Kind, n: u32) -> Sound {
    let mono = sound(kind, n);
    Sound::of(&AudioBuffer::bare(RATE, mono.clone(), mono)).unwrap()
}

#[test]
fn each_kind_of_sound_is_told_by_how_it_sounds() {
    for kind in SOUNDS {
        for n in 0..5 {
            let heard = heard(kind, n);
            assert_eq!(heard.kind(), kind, "{n}: {heard:?}");
        }
    }
}

#[test]
fn a_sounds_numbers_are_what_was_made() {
    let note = heard(Kind::Note, 0);
    assert!((note.pitch - 330.0).abs() < 4.0 && note.tone > 0.9, "{note:?}");
    assert!(note.attack < 0.03 && (2.0..2.6).contains(&note.length), "{note:?}");
    let hiss = heard(Kind::Hat, 0);
    assert!(hiss.noise > 0.2 && hiss.tone < 0.4 && hiss.center > 5000.0, "{hiss:?}");
    let beat = heard(Kind::Loop, 0);
    assert_eq!(beat.hits, 16);
    // The same at another rate and level, and with silence round it.
    let mono: Vec<f32> = made(2.5, |t| if t < 0.4 { 0.0 } else { (TAU * 330.0 * t).sin() * (-(t - 0.4) * 9.0).exp() * 0.05 });
    let twice: Vec<f32> = mono.iter().step_by(2).copied().collect();
    let [one, half] = [(RATE, mono), (RATE / 2, twice)].map(|(rate, m)| Sound::of(&AudioBuffer::bare(rate, m.clone(), m)).unwrap());
    assert!((one.pitch - half.pitch).abs() < 5.0 && (one.length - half.length).abs() < 0.01 && (one.ring - half.ring).abs() < 0.01, "{one:?} {half:?}");
    assert!((one.length - 0.51).abs() < 0.03, "{one:?}");
}

#[test]
fn what_cannot_be_heard_is_no_sound() {
    let of = |v: Vec<f32>| Sound::of(&AudioBuffer::bare(RATE, v.clone(), v));
    assert!(of(vec![]).is_none());
    assert!(of(vec![0.0; 5000]).is_none());
    assert!(of(vec![f32::NAN; 5000]).is_none());
    for odd in [vec![1.0], vec![0.5; 100], vec![1.0; 30000], (0..64).map(|i| (i % 2) as f32 * 2.0 - 1.0).collect()] {
        let sound = of(odd).unwrap();
        assert!(sound.likeness().iter().chain(&sound.place()).all(|v| v.is_finite()), "{sound:?}");
        sound.kind();
    }
}

/// `each` of every kind, laid out.
fn library(each: u32) -> (Vec<Kind>, Vec<Sound>) {
    SOUNDS.into_iter().flat_map(|k| (0..each).map(move |n| (k, heard(k, n)))).unzip()
}

fn placed(sounds: &[Sound]) -> Vec<[f32; 2]> {
    let likeness: Vec<Vec<f32>> = sounds.iter().map(|s| s.likeness()).collect();
    lay_out(&sounds.iter().zip(&likeness).map(|(s, likeness)| Point { place: s.place(), likeness }).collect::<Vec<_>>())
}

fn far(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

#[test]
fn sounds_of_a_kind_lie_together_and_always_in_the_same_place() {
    let (kinds, sounds) = library(12);
    let at = placed(&sounds);
    for (i, here) in at.iter().enumerate() {
        let mut others: Vec<usize> = (0..at.len()).filter(|k| *k != i).collect();
        others.sort_by(|a, b| far(at[*a], *here).total_cmp(&far(at[*b], *here)));
        let same = others[..6].iter().filter(|k| kinds[**k] == kinds[i]).count();
        assert!(same >= 5, "{:?} at {here:?} has only {same} of its kind next to it", kinds[i]);
    }
    assert_eq!(at, placed(&sounds), "to the last digit");
    let middle = |kind: Kind| {
        let of: Vec<[f32; 2]> = kinds.iter().zip(&at).filter(|(k, _)| **k == kind).map(|(_, p)| *p).collect();
        [0, 1].map(|c| of.iter().map(|p| p[c]).sum::<f32>() / of.len() as f32)
    };
    assert!(middle(Kind::Kick)[0] < middle(Kind::Snare)[0] && middle(Kind::Snare)[0] < middle(Kind::Hat)[0], "dark to bright");
    assert!(middle(Kind::Kick)[1] < middle(Kind::Bass)[1] && middle(Kind::Percussion)[1] < middle(Kind::Note)[1], "short to long");
}

#[test]
fn a_few_more_files_leave_the_others_where_they_are() {
    let (_, sounds) = library(40);
    let before = placed(&sounds);
    let mut more = sounds.clone();
    more.extend([Kind::Kick, Kind::Note, Kind::Hat].map(|k| heard(k, 77)));
    let after = placed(&more);
    let mut moved: Vec<f32> = before.iter().zip(&after).map(|(a, b)| far(*a, *b)).collect();
    moved.sort_by(f32::total_cmp);
    assert!(moved[moved.len() / 2] < 0.004 && moved[moved.len() * 95 / 100] < 0.03, "half by {}, most by {}", moved[moved.len() / 2], moved[moved.len() * 95 / 100]);
}

#[test]
fn copies_of_a_file_lie_side_by_side_not_on_one_another() {
    let one = heard(Kind::Snare, 1);
    let at = placed(&vec![one; 5]);
    for i in 0..5 {
        for k in 0..i {
            assert!((0.001..0.1).contains(&far(at[i], at[k])), "{at:?}");
        }
    }
    assert!(placed(&[]).is_empty());
    assert_eq!(placed(&[heard(Kind::Kick, 0)]).len(), 1);
}

/// A folder of its own for a test, empty.
pub(crate) fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mms-nebula-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub(crate) fn write(path: &Path, kind: Kind, n: u32) {
    let mono = sound(kind, n);
    write_wav(path, RATE, &mono, &mono).unwrap();
}

/// A nebula that has looked in `roots`, once it knows all there is.
fn known(nebula: &mut Nebula, roots: &[PathBuf]) -> Arc<Cloud> {
    let before = nebula.cloud().made;
    nebula.look(roots);
    let began = Instant::now();
    loop {
        let cloud = nebula.cloud();
        if cloud.made > before && cloud.left == 0 {
            return cloud;
        }
        assert!(began.elapsed() < Duration::from_secs(60), "{} are left", cloud.left);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn names(cloud: &Cloud) -> Vec<&str> {
    cloud.stars.iter().map(|s| s.of.entry.name.as_str()).collect()
}

#[test]
fn the_cloud_follows_the_folders_and_takes_each_file_in_once() {
    let dir = folder("follows");
    let (music, kept) = (dir.join("music"), dir.join("cache/nebula.bin"));
    std::fs::create_dir_all(music.join("drums")).unwrap();
    write(&music.join("drums/a kick.wav"), Kind::Kick, 0);
    write(&music.join("b note.wav"), Kind::Note, 0);
    std::fs::write(music.join("broken.wav"), b"RIFF....WAVEfmt what").unwrap();
    std::fs::write(music.join("broken.mp3"), [7u8; 900]).unwrap();
    std::fs::write(music.join("empty.wav"), b"").unwrap();
    std::fs::write(music.join("broken.mp4"), b"no video").unwrap();
    std::fs::write(music.join("notes.txt"), b"not for here").unwrap();
    std::fs::write(music.join(".hidden.wav"), b"nor this").unwrap();
    let roots = [music.clone()];
    let mut nebula = Nebula::kept_in(Arc::new(|| {}), Some(kept.clone()));
    assert!(nebula.cloud().stars.is_empty() && !nebula.looks_in(&roots), "nothing is done before it is asked to");
    let cloud = known(&mut nebula, &roots);
    assert_eq!(names(&cloud), ["b note.wav", "a kick.wav"]);
    assert_eq!(cloud.unread.len(), 4, "{:?}", cloud.unread);
    assert_eq!(cloud.stars[1].of.kind, Kind::Kick);

    write(&music.join("drums/c hat.wav"), Kind::Hat, 0);
    std::fs::remove_file(music.join("b note.wav")).unwrap();
    // The same file, with something else in it.
    write(&music.join("drums/a kick.wav"), Kind::Loop, 0);
    let cloud = known(&mut nebula, &roots);
    assert_eq!(names(&cloud), ["a kick.wav", "c hat.wav"]);
    assert_eq!(cloud.stars[0].of.kind, Kind::Loop);
    assert_eq!(names(&known(&mut nebula, &[music.join("nowhere")])), [""; 0], "other folders, other files");
    known(&mut nebula, &roots);
    drop(nebula);

    let saved = || {
        let began = Instant::now();
        while !kept.exists() || store::load(&kept).len() != 6 {
            assert!(began.elapsed() < Duration::from_secs(10), "it isn't kept");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    saved();
    // What is kept is taken as it is: here, a kick for what is a loop by now.
    let mut store = store::load(&kept);
    store.get_mut(&music.join("drums/a kick.wav")).unwrap().1 = Ok(Nature::Sound(heard(Kind::Kick, 0)));
    store::save(&kept, &store).unwrap();
    let mut nebula = Nebula::kept_in(Arc::new(|| {}), Some(kept.clone()));
    let again = known(&mut nebula, &roots);
    assert_eq!(again.stars[0].of.kind, Kind::Kick, "it isn't listened to again");
    assert_eq!(again.unread.len(), 4, "nor is what is broken tried again");
    drop(nebula);

    // A cache that is none is as if there were none.
    std::fs::write(&kept, b"\x01\0\0\0rubbish").unwrap();
    let cloud = known(&mut Nebula::kept_in(Arc::new(|| {}), Some(kept.clone())), &roots);
    assert_eq!(cloud.stars[0].of.kind, Kind::Loop);
    // Not while it is still being written.
    saved();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_most_alike_are_told_by_more_than_where_they_lie() {
    let dir = folder("alike");
    for kind in SOUNDS {
        for n in 0..4 {
            write(&dir.join(format!("{} {n}.wav", kind.key())), kind, n);
        }
    }
    let cloud = known(&mut Nebula::kept_in(Arc::new(|| {}), None), &[dir.clone()]);
    for (i, star) in cloud.stars.iter().enumerate() {
        let alike = cloud.alike(i, 3);
        assert!(alike.iter().all(|(k, _)| cloud.stars[*k].of.kind == star.of.kind), "{}", star.of.entry.name);
        assert!(alike.is_sorted_by(|a, b| a.1 <= b.1));
        assert_eq!(cloud.find(&star.of.entry.path), Some(i));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A film of two seconds whose dots `dot` gives by frame, column and row.
fn film(path: &Path, dot: impl Fn(usize, usize, usize) -> [u8; 3]) {
    let (width, height) = (160, 90);
    let raw = path.with_extension("rgb");
    let dots = (0..20).flat_map(|n| (0..height).flat_map(move |y| (0..width).map(move |x| (n, x, y)))).flat_map(|(n, x, y)| dot(n, x, y));
    std::fs::write(&raw, dots.collect::<Vec<u8>>()).unwrap();
    let made = crate::platform::command("ffmpeg")
        .args(["-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", "160x90", "-r", "10", "-i"])
        .arg(&raw)
        .args(crate::ffmpeg::h264(20, "veryfast", crate::ffmpeg::Picture { width: 160, height: 90, fps: 10.0 }))
        .arg(path)
        .status()
        .unwrap();
    assert!(made.success());
}

#[test]
fn videos_lie_apart_by_their_light_and_motion() {
    let dir = folder("videos");
    for (name, color) in [("dark.mp4", [16, 16, 24]), ("night.mp4", [24, 16, 32]), ("light.mp4", [240, 240, 224])] {
        film(&dir.join(name), |_, _, _| color);
    }
    // Wide bars that run across it.
    film(&dir.join("lively.mp4"), |n, x, _| if (x + n * 7) / 20 % 2 == 0 { [230, 60, 40] } else { [20, 40, 90] });
    write(&dir.join("kick.wav"), Kind::Kick, 0);
    let cloud = known(&mut Nebula::kept_in(Arc::new(|| {}), None), &[dir.clone()]);
    let star = |name: &str| cloud.stars.iter().find(|s| s.of.entry.name == name).unwrap_or_else(|| panic!("no {name}, but {:?}", cloud.unread));
    assert!(cloud.stars.iter().all(|s| (s.of.kind == Kind::Video) == (s.at[0] > 1.05)), "beside the samples");
    assert!(star("dark.mp4").at[0] < star("light.mp4").at[0]);
    assert!(star("dark.mp4").at[1] + 0.2 < star("lively.mp4").at[1]);
    let first = cloud.alike(cloud.find(&dir.join("dark.mp4")).unwrap(), 9);
    assert_eq!(first.len(), 3, "only videos are like a video");
    assert_eq!(cloud.stars[first[0].0].of.entry.name, "night.mp4");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// How long it takes: `MMS_NEBULA=<folder> cargo test nebula_takes -- --ignored --nocapture`.
#[test]
#[ignore]
fn how_long_the_nebula_takes() {
    if let Some(folder) = std::env::var_os("MMS_NEBULA") {
        let began = Instant::now();
        let mut nebula = Nebula::kept_in(Arc::new(|| {}), None);
        let cloud = known(&mut nebula, &[folder.into()]);
        println!("{} files, {} unread, in {:.1} s", cloud.stars.len(), cloud.unread.len(), began.elapsed().as_secs_f64());
    }
    let (_, few) = library(32);
    for count in [1000, 5000, 20000, 50000] {
        let likeness: Vec<Vec<f32>> = (0..count).map(|i| few[i % few.len()].likeness().iter().enumerate().map(|(k, v)| v + ((i * 31 + k * 17) % 101) as f32 * 0.004).collect()).collect();
        let points: Vec<Point> = (0..count).map(|i| Point { place: few[i % few.len()].place(), likeness: &likeness[i] }).collect();
        let began = Instant::now();
        lay_out(&points);
        println!("{count} laid out in {:.2} s", began.elapsed().as_secs_f64());
    }
}
