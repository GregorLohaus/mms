//! What one program plays, on Windows 10 version 2004 and later: WASAPI's process loopback has what a
//! process and those it started play, or what every other one does. A program may have been started several
//! times, and may end and come back while it is recorded, so a thread looks which of its processes there are
//! and mixes what each plays.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, ActivateAudioInterfaceAsync, AudioSessionStateActive, DEVICE_STATE_ACTIVE, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator,
    PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0, eRender,
};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0};
use windows::Win32::System::Com::{BLOB, CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IAgileObject, IAgileObject_Impl};
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{GUID, HRESULT, IUnknown, Interface, implement};

use super::Whose;
use super::input::{self, Feed, Reader};
use crate::processes::{self, Processes};

/// How often is looked for the processes of a program, and for the programs that play.
const LOOK: Duration = Duration::from_secs(1);
/// How often what came in is fetched.
const TURN: Duration = Duration::from_millis(5);
/// How long one brings nothing before it isn't waited for, and silence is put in its place.
const QUIET: Duration = Duration::from_millis(60);
/// How much is kept in hand: Windows brings 10 ms at a time, now and then one of them late.
const IN_HAND: Duration = Duration::from_millis(30);
/// How many speakers it is asked for, and which, a bit each: the front two, the middle, the low one, the
/// back two and the side two. Asked for two on an output with more, Windows leaves out what goes to the
/// others: all of a program that plays one channel, which goes to the middle.
const SPEAKERS: usize = 8;
const WHICH: u32 = 0x63f;
/// How loud each of them but the front two is in the two sides, in the order they come: the low one, which
/// has only what is in the others too, isn't.
const IN_LEFT: [f32; SPEAKERS] = [1.0, 0.0, HALF, 0.0, HALF, 0.0, HALF, 0.0];
const IN_RIGHT: [f32; SPEAKERS] = [0.0, 1.0, HALF, 0.0, 0.0, HALF, 0.0, HALF];
const HALF: f32 = std::f32::consts::FRAC_1_SQRT_2;
/// Samples as 32-bit floats (KSDATAFORMAT_SUBTYPE_IEEE_FLOAT), and the tag of a format that says so by this.
const FLOATS: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
const EXTENSIBLE: u16 = 0xfffe;
/// What is said where Windows hasn't it.
const TOO_OLD: &str = "What one program plays can be had from Windows 10 version 2004 on";

/// What is heard of all the speakers in two.
fn folded(all: &[f32; SPEAKERS]) -> [f32; 2] {
    [IN_LEFT, IN_RIGHT].map(|side| all.iter().zip(side).map(|(x, much)| x * much).sum())
}

/// This thread's use of COM.
struct Com;

impl Com {
    fn new() -> Self {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

/// The programs that play, and what each of them plays, to be recorded.
pub struct Programs {
    playing: Arc<Mutex<BTreeSet<String>>>,
    /// When it was last asked who plays: not looked for while nobody wants to know.
    asked: Arc<Mutex<Instant>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Programs {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// What a program plays, open: kept until it is dropped.
pub struct Capture {
    stop: Arc<AtomicBool>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Programs {
    pub fn start() -> Result<Self, String> {
        let programs = Self { playing: Default::default(), asked: Arc::new(Mutex::new(Instant::now())), stop: Default::default() };
        let (playing, asked, stop) = (programs.playing.clone(), programs.asked.clone(), programs.stop.clone());
        std::thread::Builder::new()
            .name("mms programs".into())
            .spawn(move || {
                let _com = Com::new();
                while !stop.load(Ordering::Relaxed) {
                    if asked.lock().is_ok_and(|at| at.elapsed() < LOOK * 3) {
                        let found = who_plays().unwrap_or_default();
                        if let Ok(mut playing) = playing.lock() {
                            *playing = found;
                        }
                    }
                    std::thread::sleep(LOOK);
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(programs)
    }

    /// The names of the programs that play now, but mms.
    pub fn playing(&self) -> Vec<String> {
        if let Ok(mut asked) = self.asked.lock() {
            *asked = Instant::now();
        }
        self.playing.lock().map(|p| p.iter().cloned().collect()).unwrap_or_default()
    }

    /// Records what the program of this name plays, whenever it does, at `rate`.
    pub fn open(&self, whose: Whose, rate: u32) -> Result<(Capture, Reader), String> {
        let (feed, reader) = input::ring(2, rate, rate);
        let stop = Arc::new(AtomicBool::new(false));
        let (opened, said) = mpsc::channel();
        let stopped = stop.clone();
        std::thread::Builder::new()
            .name("mms program".into())
            .spawn(move || {
                let _com = Com::new();
                // However busy the computer is, what comes is to be fetched before Windows drops it.
                let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
                record(&whose, rate, feed, &stopped, &opened);
            })
            .map_err(|e| e.to_string())?;
        let capture = Capture { stop };
        said.recv_timeout(Duration::from_secs(3)).map_err(|_| "Windows doesn't answer".to_string())??;
        Ok((capture, reader))
    }
}

/// The programs with a stream that plays, on any output.
fn who_plays() -> windows::core::Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for d in 0..devices.GetCount()? {
            let Ok(sessions) = devices.Item(d).and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)).and_then(|m| m.GetSessionEnumerator()) else { continue };
            for s in 0..sessions.GetCount().unwrap_or(0) {
                let Ok(session) = sessions.GetSession(s) else { continue };
                if session.GetState() != Ok(AudioSessionStateActive) {
                    continue;
                }
                let pid = session.cast::<IAudioSessionControl2>().and_then(|s| s.GetProcessId()).unwrap_or(0);
                if pid != 0 && pid != std::process::id() {
                    out.extend(processes::name(pid));
                }
            }
        }
    }
    Ok(out)
}

/// Told when what was asked for is there.
#[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
struct Done(mpsc::Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Done_Impl {
    fn ActivateCompleted(&self, _: windows::core::Ref<IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

impl IAgileObject_Impl for Done_Impl {}

/// What a process and those it started play, or what all but those do.
struct Heard {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    waiting: VecDeque<[f32; 2]>,
    came: Instant,
}

impl Heard {
    fn open(pid: u32, others: bool, rate: u32) -> Result<Self, String> {
        let text = |e: windows::core::Error| match e.code() {
            // E_NOTIMPL, E_INVALIDARG: a Windows that hasn't it.
            HRESULT(-2147467263 | -2147024809) => TOO_OLD.to_string(),
            _ => e.message(),
        };
        let mode = if others { PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE } else { PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE };
        let mut asks = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 { ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS { TargetProcessId: pid, ProcessLoopbackMode: mode } },
        };
        let blob = BLOB { cbSize: size_of_val(&asks) as u32, pBlobData: (&raw mut asks).cast() };
        let inner = PROPVARIANT_0_0 { vt: VT_BLOB, wReserved1: 0, wReserved2: 0, wReserved3: 0, Anonymous: PROPVARIANT_0_0_0 { blob } };
        // What it points at is on the stack: it isn't to be freed.
        let params = std::mem::ManuallyDrop::new(PROPVARIANT { Anonymous: PROPVARIANT_0 { Anonymous: std::mem::ManuallyDrop::new(inner) } });
        let (done, is_done) = mpsc::channel();
        let handler: IActivateAudioInterfaceCompletionHandler = Done(done).into();
        let client: IAudioClient = unsafe {
            let asked = ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&raw const *params), &handler).map_err(text)?;
            if is_done.recv_timeout(Duration::from_secs(2)).is_err() {
                // Windows may still read what it was asked.
                std::mem::forget(asked);
                return Err("Windows doesn't answer".into());
            }
            let (mut result, mut made) = (HRESULT(0), None::<IUnknown>);
            asked.GetActivateResult(&mut result, &mut made).map_err(text)?;
            result.ok().map_err(text)?;
            made.ok_or("Windows gives nothing to record")?.cast().map_err(text)?
        };
        let block = (SPEAKERS * size_of::<f32>()) as u16;
        let format = WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX { wFormatTag: EXTENSIBLE, nChannels: SPEAKERS as u16, nSamplesPerSec: rate, nAvgBytesPerSec: rate * block as u32, nBlockAlign: block, wBitsPerSample: 32, cbSize: (size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()) as u16 },
            Samples: WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: 32 },
            dwChannelMask: WHICH,
            SubFormat: FLOATS,
        };
        let capture = unsafe {
            let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 1_000_000, 0, (&raw const format).cast(), None).map_err(text)?;
            let capture = client.GetService::<IAudioCaptureClient>().map_err(text)?;
            client.Start().map_err(text)?;
            capture
        };
        Ok(Self { client, capture, waiting: VecDeque::new(), came: Instant::now() })
    }

    fn fetch(&mut self, most: usize) -> windows::core::Result<()> {
        unsafe {
            while self.capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    self.waiting.extend(std::iter::repeat_n([0.0; 2], frames as usize));
                } else {
                    self.waiting.extend((0..frames as usize).map(|k| folded(&data.cast::<[f32; SPEAKERS]>().add(k).read_unaligned())));
                }
                self.capture.ReleaseBuffer(frames)?;
                self.came = Instant::now();
            }
        }
        if self.waiting.len() > most {
            self.waiting.drain(..self.waiting.len() - most);
        }
        Ok(())
    }
}

impl Drop for Heard {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

/// The processes that are recorded with those they started.
fn roots(whose: &Whose) -> Vec<u32> {
    let own = std::process::id();
    let all = Processes::now();
    match whose {
        Whose::All => vec![own],
        Whose::Named(name) => all.roots(&all.named(name), own),
        Whose::Family { pids, names } => {
            let theirs: Vec<u32> = names.iter().flat_map(|n| all.named(n)).chain(pids.iter().copied()).collect();
            all.roots(&theirs, own)
        }
    }
}

fn record(whose: &Whose, rate: u32, mut feed: Feed, stop: &AtomicBool, opened: &mpsc::Sender<Result<(), String>>) {
    let others = matches!(whose, Whose::All);
    let mut heard: HashMap<u32, Heard> = HashMap::new();
    let mut looked: Option<Instant> = None;
    let mut fed = Instant::now();
    let most = rate as usize / 5;
    let mut mixed: Vec<[f32; 2]> = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        if looked.is_none_or(|at| at.elapsed() >= LOOK) {
            let wanted: HashSet<u32> = roots(whose).into_iter().collect();
            heard.retain(|pid, _| wanted.contains(pid));
            let mut error = None;
            for pid in wanted {
                if let std::collections::hash_map::Entry::Vacant(place) = heard.entry(pid) {
                    match Heard::open(pid, others, rate) {
                        Ok(open) => {
                            place.insert(open);
                        }
                        Err(e) => error = Some(e),
                    }
                }
            }
            if looked.is_none() {
                // One that has just started, or is ending, can't be opened yet: it is tried again.
                let result = error.filter(|e| heard.is_empty() && e == TOO_OLD).map_or(Ok(()), Err);
                let failed = result.is_err();
                if opened.send(result).is_err() || failed {
                    return;
                }
                // As much at once as is to be in hand: the reader keeps what comes at once, at the most.
                feed.push((IN_HAND.as_secs_f64() * rate as f64) as usize, Duration::ZERO, |_, _| 0.0);
                fed = Instant::now();
            }
            looked = Some(Instant::now());
        }
        // One that fails is opened again when next looked for.
        heard.retain(|_, h| h.fetch(most).is_ok());
        let now = Instant::now();
        let ready = heard.values().filter(|h| now.duration_since(h.came) < QUIET).map(|h| h.waiting.len()).min();
        let frames = match ready {
            Some(ready) => {
                fed = now;
                ready
            }
            // Nothing comes: silence, so that what is recorded has no hole there.
            None if now.duration_since(fed) >= QUIET => {
                let frames = (now.duration_since(fed).as_secs_f64() * rate as f64) as usize;
                fed += Duration::from_secs_f64(frames as f64 / rate as f64);
                frames.min(most)
            }
            None => 0,
        };
        if frames > 0 {
            mixed.clear();
            mixed.resize(frames, [0.0; 2]);
            for h in heard.values_mut() {
                let theirs = h.waiting.len().min(frames);
                for (into, from) in mixed.iter_mut().zip(h.waiting.drain(..theirs)) {
                    into[0] += from[0];
                    into[1] += from[1];
                }
            }
            feed.push(frames, Duration::ZERO, |f, c| mixed[f][c]);
        }
        std::thread::sleep(TURN);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::dsp::SLICE;

    fn listen(reader: &mut Reader, seconds: f64) -> Vec<f32> {
        let (mut bus, mut out) = ([[0.0; SLICE]; 2], Vec::new());
        let began = Instant::now();
        while began.elapsed().as_secs_f64() < seconds {
            while (out.len() as f64) < began.elapsed().as_secs_f64() * 48000.0 {
                match reader.read(SLICE, Instant::now(), &mut bus) {
                    Some(_) => out.extend_from_slice(&bus[0]),
                    None => out.extend_from_slice(&[0.0; SLICE]),
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        out
    }

    #[test]
    fn what_goes_to_the_other_speakers_is_heard_in_two() {
        let one = |k: usize| folded(&std::array::from_fn(|i| if i == k { 1.0 } else { 0.0 }));
        assert_eq!((one(0), one(1), one(3)), ([1.0, 0.0], [0.0, 1.0], [0.0; 2]));
        assert_eq!((one(2), one(4), one(7)), ([HALF; 2], [HALF, 0.0], [0.0, HALF]));
    }

    /// Plays a quiet tone with ffplay, one channel, which an output with more than two has in the middle: `cargo test what_a_program_plays -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn what_a_program_plays_is_recorded() {
        let programs = Programs::start().unwrap();
        let mut player = crate::platform::command("ffplay").args(["-v", "error", "-nodisp", "-autoexit", "-f", "lavfi", "-i", "sine=f=1000:d=7,volume=0.05"]).spawn().expect("ffplay");
        std::thread::sleep(Duration::from_millis(2500));
        println!("playing: {:?}", programs.playing());
        assert!(programs.playing().iter().any(|p| p == "ffplay"));
        let (_named, mut reader) = programs.open(Whose::Named("ffplay".into()), 48000).unwrap();
        let (_others, mut without) = programs.open(Whose::All, 48000).unwrap();
        let tone = |x: &[f32]| {
            let (s, c) = x.iter().enumerate().fold((0.0f64, 0.0f64), |(s, c), (i, x)| {
                let p = i as f64 * std::f64::consts::TAU * 1000.0 / 48000.0;
                (s + *x as f64 * p.sin(), c + *x as f64 * p.cos())
            });
            (s * s + c * c).sqrt() * 2.0 / x.len() as f64
        };
        let heard = listen(&mut reader, 2.0);
        let last = &heard[heard.len() - 48000..];
        let holes = last.windows(48).filter(|w| w.iter().all(|x| *x == 0.0)).count();
        println!("tone {} holes {holes} lost {}", tone(last), reader.lost());
        assert!((tone(last) / 0.0044 - 1.0).abs() < 0.1 && holes == 0, "as loud as it is played");
        let other = listen(&mut without, 1.0);
        println!("without mms and what it started: {}", tone(&other[24000..]));
        assert!(tone(&other[24000..]) < tone(last) * 0.05);
        let _ = player.kill();
        let _ = player.wait();
    }
}
