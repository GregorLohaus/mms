//! Files on their way into a Sampler: gone through in the background, as a set of samples is hundreds
//! of files and an instrument's text names as many, and then put in as one step.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use crate::file::sfz;
use crate::model::pattern::note_name;
use crate::model::sampler::{self, Said};
use crate::model::{ClipKind, Device, Uid};
use crate::plugin::Waker;

/// Files asked to go into a Sampler: samples, folders of them, or an SFZ instrument.
#[derive(Clone, Debug, PartialEq)]
pub struct Asked {
    pub device: Uid,
    pub paths: Vec<PathBuf>,
    /// The key samples whose names say no note go on, and up from there.
    pub key: Option<u8>,
}

/// What was found in them.
pub enum Found {
    Samples(Vec<Said>),
    Instrument(PathBuf, Box<sfz::Instrument>),
}

/// Files being gone through.
pub struct Loading {
    pub asked: Asked,
    found: Receiver<Result<Found, String>>,
}

fn is_sfz(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("sfz"))
}

/// Whether a Sampler takes the file (or the folder) at `path`.
pub fn takes(path: &Path) -> bool {
    path.is_dir() || is_sfz(path) || ClipKind::from_path(path).is_some()
}

/// The files in `paths`, a folder's in the order of their names.
fn files(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for path in paths {
        if !path.is_dir() {
            files.push(path.clone());
            continue;
        }
        let mut inside: Vec<PathBuf> = std::fs::read_dir(path).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| !p.is_dir() && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'))).collect();
        inside.sort_by_key(|p| p.to_string_lossy().to_lowercase());
        files.extend(inside);
    }
    files
}

/// The note the sound of the file at `path` is, where it is one.
fn listen(path: &Path) -> Option<f64> {
    let rate = crate::audio_file::describe(path).map_or(48000, |says| says.rate).clamp(8000, 192_000);
    crate::audio::root::find(&crate::audio_data::decode(path, rate).ok()?)
}

fn find(paths: &[PathBuf], key: Option<u8>) -> Result<Found, String> {
    let files = files(paths);
    if let Some(sfz) = files.iter().find(|p| is_sfz(p)) {
        return Ok(Found::Instrument(sfz.clone(), Box::new(sfz::read(sfz)?)));
    }
    let mut samples: Vec<Said> = files
        .iter()
        .filter(|p| takes(p))
        .map(|path| Said::of_file(path))
        .collect();
    // One on its own goes over all the keys, so it has to be known which of them it is.
    if let [said] = &mut samples[..]
        && said.note.is_none()
        && key.is_none()
    {
        said.heard = listen(&said.path);
    }
    match samples.is_empty() {
        true => Err("No audio files or SFZ instrument in there".into()),
        false => Ok(Found::Samples(samples)),
    }
}

/// Starts going through what was asked for.
pub fn start(asked: Asked, waker: Waker) -> Loading {
    let (tx, found) = channel();
    let (paths, key) = (asked.paths.clone(), asked.key);
    std::thread::spawn(move || {
        let _ = tx.send(find(&paths, key));
        waker();
    });
    Loading { asked, found }
}

impl Loading {
    /// What was found, once it has been.
    pub fn poll(&self) -> Option<Result<Found, String>> {
        match self.found.try_recv() {
            Ok(found) => Some(found),
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(_) => Some(Err("The files couldn't be gone through".into())),
        }
    }
}

/// Puts what was found into `device`: samples beside the zones there are, an instrument in their
/// place. Says what that is called as a step, and what is to be said of it.
pub fn put(device: &mut Device, asked: &Asked, found: Found) -> (String, String) {
    let Some(of) = device.sampler.as_mut() else { return (String::new(), "Only a Sampler takes those".into()) };
    of.slices = false;
    match found {
        Found::Samples(samples) => {
            let heard = samples.iter().find_map(|said| said.heard);
            let zones = of.lay_out(samples, asked.key);
            let count = zones.len();
            let heard = heard.filter(|_| zones[0].keys == [0, 127]).map(|_| format!("Heard {} as {}, {:+} cents", zones[0].name(), note_name(zones[0].root), -zones[0].tune));
            of.add(zones);
            let samples = if count == 1 { "Sample".to_string() } else { format!("{count} Samples") };
            (format!("Add {samples}"), heard.unwrap_or_default())
        }
        Found::Instrument(path, instrument) => {
            let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let count = instrument.zones.len();
            of.zones.clear();
            of.add(instrument.zones);
            for index in sampler::ATTACK..=sampler::VELOCITY_CURVE {
                device.params[index].value = device.params[index].default;
            }
            for index in sampler::FILTER_ON..=sampler::F_CURVE {
                device.params[index].value = device.params[index].default;
            }
            for (index, value) in instrument.params {
                device.params[index].value = device.params[index].normalize(value);
            }
            device.preset = None;
            let mut said = format!("{name}: {count} zone{}", if count == 1 { "" } else { "s" });
            if !instrument.left_out.is_empty() {
                said = format!("{said}. Left out: {}", instrument.left_out.join("; "));
            }
            (format!("Import {name}"), said)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_of_samples_or_an_instrument_goes_in_as_one_step() {
        let dir = std::env::temp_dir().join(format!("mms-sampling-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("keys")).unwrap();
        for name in ["Keys C2.wav", "Keys C3.wav", "Noise.wav"] {
            crate::audio_data::write_wav(&dir.join("keys").join(name), 48000, &[0.1; 480], &[0.1; 480]).unwrap();
        }
        std::fs::write(dir.join("keys/notes.txt"), "not a sample").unwrap();
        let mut device = Device::create("Sampler", Uid(1)).unwrap();
        let load = |device: &mut Device, path: PathBuf, key: Option<u8>| {
            let loading = start(Asked { device: device.id, paths: vec![path], key }, std::sync::Arc::new(|| {}));
            let found = loop {
                if let Some(found) = loading.poll() {
                    break found;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            };
            found.map(|found| put(device, &loading.asked, found))
        };
        assert_eq!(load(&mut device, dir.join("keys"), Some(96)).unwrap().0, "Add 3 Samples");
        let of = |device: &Device, name: &str| device.sampler.as_ref().unwrap().zones.iter().find(|z| z.name() == name).map(|z| (z.root, z.keys)).unwrap();
        assert_eq!((of(&device, "Keys C2"), of(&device, "Keys C3"), of(&device, "Noise")), ((48, [0, 54]), (60, [55, 127]), (96, [96, 96])));
        std::fs::write(dir.join("one.sfz"), "<region> sample=keys/Keys C3.wav ampeg_attack=0.1 wobble=3").unwrap();
        let (label, said) = load(&mut device, dir.join("one.sfz"), None).unwrap();
        assert_eq!((label.as_str(), said.as_str()), ("Import one", "one: 1 zone. Left out: the opcodes wobble"));
        assert_eq!(device.sampler.as_ref().unwrap().zones.len(), 1);
        let attack = &device.params[sampler::ATTACK];
        assert!((attack.denormalize(attack.value) - 100.0).abs() < 0.1);
        assert!(load(&mut device, dir.join("none.txt"), None).is_err());
    }

    #[test]
    fn one_on_its_own_that_says_no_note_is_listened_to() {
        let dir = std::env::temp_dir().join(format!("mms-listening-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // 20 cents over A2, and as much under it for a name to speak against.
        let tone: Vec<f32> = (0..24000).map(|i| (std::f32::consts::TAU * 220.0 * 2f32.powf(0.2 / 12.0) * i as f32 / 48000.0).sin() * 0.4).collect();
        for name in ["Vox.wav", "Vox C3.wav"] {
            crate::audio_data::write_wav(&dir.join(name), 48000, &tone, &tone).unwrap();
        }
        let load = |device: &mut Device, name: &str, key: Option<u8>| {
            let loading = start(Asked { device: device.id, paths: vec![dir.join(name)], key }, std::sync::Arc::new(|| {}));
            let found = loop {
                if let Some(found) = loading.poll() {
                    break found.unwrap();
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            };
            let said = put(device, &loading.asked, found).1;
            let zone = device.sampler.as_ref().unwrap().zones.last().unwrap();
            (zone.root, zone.tune, zone.keys, said)
        };
        let new = || Device::create("Sampler", Uid(1)).unwrap();
        let mut device = new();
        assert_eq!(load(&mut device, "Vox.wav", None), (57, -20.0, [0, 127], "Heard Vox as A2, +20 cents".into()));
        assert_eq!(load(&mut device, "Vox.wav", None), (36, 0.0, [36, 36], String::new()), "beside another it gets a key and plays as it is");
        assert_eq!(load(&mut new(), "Vox.wav", Some(40)), (40, 0.0, [40, 40], String::new()), "where a key is asked for it is that one");
        assert_eq!(load(&mut new(), "Vox C3.wav", None), (60, 0.0, [0, 127], String::new()), "what its name says goes first");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
