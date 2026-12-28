//! Audio files as instruments take them: at their own rate, every frame as it was recorded, so a loop
//! is cut where its file says and one conversion lies between the recording and what is heard
//! (`read`; clips, which play at the project's rate, take theirs from `audio_data::decode`). And what a
//! file says of how it is to be played: its rate, its root key and its loop (`describe`).

use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use std::process::Stdio;

use crate::audio_data::AudioBuffer;
use crate::model::ClipKind;

/// What a file says of itself.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Description {
    pub rate: u32,
    /// The key it plays at its own pitch, and how many cents above that key it was recorded.
    pub root: Option<(u8, f32)>,
    /// The first loop in it: from this frame up to that one, to and fro or only forward.
    pub looped: Option<(u64, u64, bool)>,
}

/// A WAV's sound: how it is written, and where in the file.
struct Wav {
    float: bool,
    bits: u16,
    channels: u16,
    data: (u64, u64),
    says: Description,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// Goes through a WAV's chunks, leaving its sound unread; None for what isn't one.
fn wav<R: Read + Seek>(file: &mut R) -> Option<Wav> {
    let mut head = [0u8; 12];
    file.read_exact(&mut head).ok()?;
    if &head[..4] != b"RIFF" || &head[8..] != b"WAVE" {
        return None;
    }
    let length = file.seek(SeekFrom::End(0)).ok()?;
    let mut at = 12;
    let (mut format, mut data, mut says) = (None, None, Description::default());
    while at + 8 <= length {
        file.seek(SeekFrom::Start(at)).ok()?;
        let mut head = [0u8; 8];
        file.read_exact(&mut head).ok()?;
        // One written into a pipe doesn't know how long it gets.
        let size = (u32_at(&head, 4)? as u64).min(length - at - 8);
        let mut body = |most: u64| {
            let mut bytes = Vec::new();
            file.by_ref().take(size.min(most)).read_to_end(&mut bytes).ok()?;
            Some(bytes)
        };
        match &head[..4] {
            b"fmt " => {
                let b = body(40)?;
                let kind = u16_at(&b, 0)?;
                // The extensible kind has what it really is in the first two bytes of a longer name.
                let kind = if kind == 0xFFFE { u16_at(&b, 24)? } else { kind };
                format = Some((kind, u16_at(&b, 2)?, u16_at(&b, 14)?));
                says.rate = u32_at(&b, 4)?;
            }
            b"data" => data = Some((at + 8, size)),
            b"smpl" => {
                let b = body(60)?;
                let (note, fraction) = (u32_at(&b, 12)?, u32_at(&b, 16)?);
                says.root = u8::try_from(note).ok().filter(|n| *n < 128).map(|n| (n, (fraction as f64 / 2f64.powi(32) * 100.0) as f32));
                if u32_at(&b, 28)? > 0
                    && let (Some(kind), Some(start), Some(end)) = (u32_at(&b, 40), u32_at(&b, 44), u32_at(&b, 48))
                    && end > start
                {
                    // Its end is the last frame played.
                    says.looped = Some((start as u64, end as u64 + 1, kind == 1));
                }
            }
            _ => {}
        }
        at += 8 + size + size % 2;
    }
    let ((kind, channels, bits), data) = (format?, data?);
    let known = channels > 0 && says.rate > 0 && matches!((kind, bits), (1, 8 | 16 | 24 | 32) | (3, 32 | 64));
    known.then_some(Wav { float: kind == 3, bits, channels, data, says })
}

/// A WAV's sound out of `sound`, the bytes of its data: its first two channels (its one on both sides).
fn frames(wav: &Wav, sound: &[u8]) -> [Vec<f32>; 2] {
    let width = wav.bits as usize / 8;
    let value = |b: &[u8]| match (wav.float, width) {
        (true, 4) => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        (true, _) => f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]) as f32,
        (_, 1) => (b[0] as f32 - 128.0) / 128.0,
        (_, 2) => i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0,
        (_, 3) => (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0,
        (_, _) => (i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64 / 2_147_483_648.0) as f32,
    };
    let each = sound.chunks_exact(width * wav.channels as usize);
    let left: Vec<f32> = each.clone().map(&value).collect();
    let right = if wav.channels > 1 { each.map(|f| value(&f[width..])).collect() } else { left.clone() };
    [left, right]
}

/// The rate of the silence a film without sound is played as: it only has to last as long.
const SILENT_RATE: u32 = 8000;

/// A file's sound at its own rate: a plain WAV as it lies there, anything else through ffmpeg. A film
/// without any is silence as long as it is, so it can be played for its picture.
pub fn read(path: &Path) -> Result<AudioBuffer, String> {
    if let Some((rate, [left, right])) = read_wav(path, None)? {
        return Ok(AudioBuffer::new(rate, left, right));
    }
    if ClipKind::from_path(path) == Some(ClipKind::Video) {
        let info = crate::media_cache::probe(path)?;
        if info.has_video && !info.has_audio {
            let silence = vec![0.0; (info.duration * SILENT_RATE as f64) as usize];
            return Ok(AudioBuffer::new(SILENT_RATE, silence.clone(), silence));
        }
    }
    let (rate, [left, right]) = read_other(path, None)?;
    Ok(AudioBuffer::new(rate, left, right))
}

/// The first `seconds` of a file's sound at its own rate, without what drawing it takes: for having a
/// look at many.
pub fn read_start(path: &Path, seconds: f64) -> Result<AudioBuffer, String> {
    let (rate, [left, right]) = match read_wav(path, Some(seconds))? {
        Some(read) => read,
        None => read_other(path, Some(seconds))?,
    };
    Ok(AudioBuffer::bare(rate, left, right))
}

/// A rate, and both sides at it.
type Sides = (u32, [Vec<f32>; 2]);

/// The sound of a plain WAV, or its first `seconds`; None for what isn't one.
fn read_wav(path: &Path, seconds: Option<f64>) -> Result<Option<Sides>, String> {
    let unread = |e: std::io::Error| format!("{}: {e}", path.display());
    let mut file = BufReader::new(File::open(path).map_err(unread)?);
    let Some(wav) = wav(&mut file) else { return Ok(None) };
    let most = seconds.map_or(u64::MAX, |s| (s * wav.says.rate as f64) as u64 * wav.channels as u64 * (wav.bits / 8) as u64);
    file.seek(SeekFrom::Start(wav.data.0)).map_err(unread)?;
    let mut bytes = Vec::new();
    file.take(wav.data.1.min(most)).read_to_end(&mut bytes).map_err(unread)?;
    let sides = frames(&wav, &bytes);
    if sides[0].is_empty() { Err("no sound in it".into()) } else { Ok(Some((wav.says.rate, sides))) }
}

/// The sound of any file, or its first `seconds`, through ffmpeg.
fn read_other(path: &Path, seconds: Option<f64>) -> Result<Sides, String> {
    let mut command = crate::platform::command("ffmpeg");
    command.args(["-v", "error", "-nostdin"]);
    if let Some(seconds) = seconds {
        command.args(["-t", &seconds.to_string()]);
    }
    crate::ffmpeg::input(&mut command, path)?;
    let output = command.args(["-vn", "-ac", "2", "-c:a", "pcm_f32le", "-f", "wav", "-"]).stderr(Stdio::piped()).output().map_err(|e| format!("ffmpeg: {e}"))?;
    match wav(&mut Cursor::new(&output.stdout)) {
        Some(wav) if wav.data.1 > 0 => {
            let from = wav.data.0 as usize;
            Ok((wav.says.rate, frames(&wav, &output.stdout[from..from + wav.data.1 as usize])))
        }
        _ => Err(String::from_utf8_lossy(&output.stderr).lines().last().unwrap_or("no audio stream").to_string()),
    }
}

/// What the file at `path` says of itself, from the few bytes it is said in; None for one that
/// can't be read or is of a kind that isn't known here.
pub fn describe(path: &Path) -> Option<Description> {
    let mut file = BufReader::with_capacity(512, File::open(path).ok()?);
    let mut head = [0u8; 48];
    let got = file.by_ref().take(48).read(&mut head).ok()?;
    let head = &head[..got];
    let rate = |rate: u32| Some(Description { rate, ..Description::default() }).filter(|d| d.rate > 0);
    match head.get(..4)? {
        b"RIFF" => {
            file.seek(SeekFrom::Start(0)).ok()?;
            wav(&mut file).map(|w| w.says)
        }
        // 20 bits, after the sizes of its blocks and frames.
        b"fLaC" => rate(u32::from_be_bytes(head.get(18..22)?.try_into().ok()?) >> 12),
        b"OggS" if head.get(29..35)? == b"vorbis" => rate(u32_at(head, 40)?),
        b"FORM" => aiff_rate(&mut file).and_then(rate),
        _ => None,
    }
}

/// An AIFF's rate, which it has as an 80 bit float.
fn aiff_rate<R: Read + Seek>(file: &mut R) -> Option<u32> {
    let mut at = 12;
    loop {
        file.seek(SeekFrom::Start(at)).ok()?;
        let mut head = [0u8; 8];
        file.read_exact(&mut head).ok()?;
        if &head[..4] == b"COMM" {
            let mut b = [0u8; 18];
            file.read_exact(&mut b).ok()?;
            let exponent = u16::from_be_bytes([b[8], b[9]]) as i32 - 16383;
            let mantissa = u64::from_be_bytes(b[10..18].try_into().ok()?);
            return Some((mantissa as f64 * 2f64.powi(exponent - 63)).round() as u32);
        }
        let size = u32::from_be_bytes(head[4..].try_into().ok()?) as u64;
        at += 8 + size + size % 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A WAV of `frames` written as `kind` with `bits` to a value, with a `smpl` chunk.
    fn written(kind: u16, bits: u16, frames: &[[f64; 2]], sampler: Option<(u32, u32, Option<(u32, u32, u32)>)>) -> Vec<u8> {
        let mut data = Vec::new();
        for v in frames.iter().flatten() {
            match (kind, bits) {
                (1, 8) => data.push((v * 127.0 + 128.0).round() as u8),
                (1, 16) => data.extend(((v * 32767.0).round() as i16).to_le_bytes()),
                (1, 24) => data.extend(&((v * 8_388_607.0).round() as i32).to_le_bytes()[..3]),
                (1, 32) => data.extend(((v * 2_147_483_647.0).round() as i32).to_le_bytes()),
                (3, 32) => data.extend((*v as f32).to_le_bytes()),
                _ => data.extend(v.to_le_bytes()),
            }
        }
        let chunk = |name: &[u8], body: &[u8]| [name, &(body.len() as u32).to_le_bytes(), body, &[0u8][..body.len() % 2]].concat();
        let width = bits / 8 * 2;
        let format = [&kind.to_le_bytes()[..], &2u16.to_le_bytes(), &44100u32.to_le_bytes(), &(44100 * width as u32).to_le_bytes(), &width.to_le_bytes(), &bits.to_le_bytes()].concat();
        let mut body = [b"WAVE".to_vec(), chunk(b"junk", b"odd"), chunk(b"fmt ", &format), chunk(b"data", &data)].concat();
        if let Some((note, fraction, looped)) = sampler {
            let mut words = vec![0, 0, 0, note, fraction, 0, 0, looped.is_some() as u32, 0];
            if let Some((kind, start, end)) = looped {
                words.extend([0, kind, start, end, 0, 0]);
            }
            body.extend(chunk(b"smpl", &words.iter().flat_map(|w: &u32| w.to_le_bytes()).collect::<Vec<u8>>()));
        }
        [b"RIFF", &(body.len() as u32).to_le_bytes()[..], &body].concat()
    }

    fn put(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("mms-audio-file-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn a_wav_is_read_as_it_was_written_whatever_its_values_are() {
        let sound: Vec<[f64; 2]> = (0..500).map(|i| [(i as f64 * 0.1).sin() * 0.9, (i as f64 * 0.07).cos() * -0.5]).collect();
        for (kind, bits, near) in [(1, 8, 0.012), (1, 16, 1e-4), (1, 24, 1e-6), (1, 32, 1e-6), (3, 32, 1e-7), (3, 64, 1e-7)] {
            let path = put(&format!("{kind}-{bits}.wav"), &written(kind, bits, &sound, None));
            let read = read(&path).unwrap();
            assert_eq!((read.rate, read.len()), (44100, 500), "{bits} bit");
            for (i, frame) in sound.iter().enumerate() {
                assert!((read.left[i] as f64 - frame[0]).abs() < near && (read.right[i] as f64 - frame[1]).abs() < near, "{kind} {bits} bit, frame {i}");
            }
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn a_wav_says_its_root_and_its_loop() {
        let sound = vec![[0.0; 2]; 300];
        let path = put("said.wav", &written(1, 16, &sound, Some((57, 1 << 30, Some((1, 100, 199))))));
        let says = describe(&path).unwrap();
        assert_eq!((says.rate, says.root, says.looped), (44100, Some((57, 25.0)), Some((100, 200, true))), "{says:?}");
        std::fs::remove_file(path).unwrap();
        let path = put("silent.wav", b"RIFF\x04\0\0\0WAVE");
        assert!(describe(&path).is_none() && read(&path).is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn other_files_say_their_rate_and_are_read_at_it() {
        let tone: Vec<i16> = (0..4410).map(|i| ((i as f64 * 0.05).sin() * 16384.0).round() as i16).collect();
        // Written here, as the app's own ffmpeg reads these but writes no AIFF.
        let chunk = |id: &[u8; 4], body: Vec<u8>| [&id[..], &(body.len() as u32).to_be_bytes(), &body].concat();
        let rate = [0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]; // 44100, as the 80 bits of an extended float
        let common = [&2u16.to_be_bytes()[..], &4410u32.to_be_bytes(), &16u16.to_be_bytes(), &rate].concat();
        let samples = [vec![0; 8], tone.iter().flat_map(|s| [s.to_be_bytes(), s.to_be_bytes()].concat()).collect()].concat();
        let aiff = put("tone.aiff", &chunk(b"FORM", [b"AIFF".to_vec(), chunk(b"COMM", common), chunk(b"SSND", samples)].concat()));
        let source = put("tone.wav", &written(1, 16, &tone.iter().map(|s| [*s as f64 / 32768.0; 2]).collect::<Vec<_>>(), None));
        let flac = source.with_extension("flac");
        assert!(crate::platform::command("ffmpeg").args(["-v", "error", "-y", "-i"]).arg(&source).arg(&flac).status().unwrap().success());
        for (kind, path) in [("flac", flac), ("aiff", aiff)] {
            assert_eq!(describe(&path).map(|d| d.rate), Some(44100), "{kind}");
            let read = read(&path).unwrap();
            assert_eq!((read.rate, read.len()), (44100, 4410), "{kind}");
            assert!((read.left[1000] - (50.0f32).sin() * 0.5).abs() < 1e-3, "{kind}");
            std::fs::remove_file(path).unwrap();
        }
        std::fs::remove_file(source).unwrap();
    }
}
