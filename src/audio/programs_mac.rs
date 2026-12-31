//! What one program plays, on macOS (14.2 and later): a process tap (`system_mac`) on the processes it
//! plays through. These come and go, a browser's as its tabs do, so a thread of its own looks for them
//! and has each tap take those that are new.

use std::collections::BTreeSet;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak, mpsc};
use std::time::Duration;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace};
use objc2_core_audio::{
    AudioObjectAddPropertyListenerBlock, AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectID, AudioObjectPropertyAddress, AudioObjectRemovePropertyListenerBlock,
    kAudioHardwarePropertyProcessObjectList, kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal, kAudioObjectSystemObject, kAudioProcessPropertyIsRunningOutput,
    kAudioProcessPropertyPID,
};

use super::Whose;
use super::input::Reader;
use super::system_mac::{self, Tap, Taps};
use crate::screen::plain;

/// How often it is looked which programs play. New ones are told of.
const LOOK: Duration = Duration::from_secs(1);

/// A tap that takes only some processes, to be kept up with them.
struct Recorded {
    id: u64,
    whose: Whose,
    tap: Tap,
    taken: Vec<AudioObjectID>,
}

#[derive(Default)]
struct Shared {
    playing: Mutex<BTreeSet<String>>,
    recorded: Mutex<Vec<Recorded>>,
}

/// The programs that play, and what each of them plays, to be recorded.
pub struct Programs {
    shared: Arc<Shared>,
    opened: AtomicU64,
}

/// What a program plays, open: kept until it is dropped.
pub struct Capture {
    id: u64,
    shared: Arc<Shared>,
    /// The tap of them all, which stays as it is.
    _all: Option<Tap>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.shared.recorded.lock().unwrap_or_else(|e| e.into_inner()).retain(|r| r.id != self.id);
    }
}

impl Programs {
    pub fn start() -> Result<Self, String> {
        system_mac::available(None)?;
        let shared = Arc::new(Shared::default());
        let seen = Arc::downgrade(&shared);
        std::thread::Builder::new().name("mms programs".into()).spawn(move || watch(&seen)).map_err(|e| e.to_string())?;
        Ok(Self { shared, opened: AtomicU64::new(0) })
    }

    /// The names of the programs that play now, but mms.
    pub fn playing(&self) -> Vec<String> {
        self.shared.playing.lock().map(|p| p.iter().cloned().collect()).unwrap_or_default()
    }

    /// Records what `whose` programs play, whenever they do, for an output at `rate`.
    pub fn open(&self, whose: Whose, rate: u32) -> Result<(Capture, Reader), String> {
        let id = self.opened.fetch_add(1, Ordering::Relaxed);
        let taps = match &whose {
            Whose::All => Taps::AllButMms,
            _ => Taps::Only(theirs(&whose, &processes())),
        };
        let (tap, reader) = system_mac::tap(&taps, rate)?;
        let all = match taps {
            Taps::AllButMms => Some(tap),
            Taps::Only(taken) => {
                self.shared.recorded.lock().unwrap_or_else(|e| e.into_inner()).push(Recorded { id, whose, tap, taken });
                None
            }
        };
        Ok((Capture { id, shared: self.shared.clone(), _all: all }, reader))
    }
}

/// Looks for what plays until nobody asks any more.
fn watch(shared: &Weak<Shared>) {
    let (told, news) = mpsc::channel();
    let changed = RcBlock::new(move |_: u32, _: NonNull<AudioObjectPropertyAddress>| {
        let _ = told.send(());
    });
    let (list, system) = (global(kAudioHardwarePropertyProcessObjectList), kAudioObjectSystemObject as AudioObjectID);
    let queue = DispatchQueue::new("mms programs", None);
    // SAFETY: the block takes what it is given, and is taken off again below.
    unsafe { AudioObjectAddPropertyListenerBlock(system, NonNull::from(&list), Some(&queue), RcBlock::as_ptr(&changed)) };
    while let Some(shared) = shared.upgrade() {
        objc2::rc::autoreleasepool(|_| {
            let processes = processes();
            if let Ok(mut playing) = shared.playing.lock() {
                *playing = processes.iter().filter(|p| p.plays && !p.name.is_empty()).map(|p| p.name.clone()).collect();
            }
            for r in shared.recorded.lock().unwrap_or_else(|e| e.into_inner()).iter_mut() {
                let taken = theirs(&r.whose, &processes);
                // Those that are gone make no sound, and every change leaves a gap.
                if taken.iter().any(|p| !r.taken.contains(p)) && r.tap.retake(&Taps::Only(taken.clone())).is_ok() {
                    r.taken = taken;
                }
            }
        });
        drop(shared);
        let _ = news.recv_timeout(LOOK);
        news.try_iter().for_each(drop);
    }
    // SAFETY: as it was put on.
    unsafe { AudioObjectRemovePropertyListenerBlock(system, NonNull::from(&list), Some(&queue), RcBlock::as_ptr(&changed)) };
}

/// A process that Core Audio knows.
struct Process {
    object: AudioObjectID,
    /// It, and those that started it.
    lineage: Vec<u32>,
    /// The program it plays for, where that is another process.
    of: Option<u32>,
    name: String,
    plays: bool,
}

/// A program with a place in the Dock.
struct App {
    pid: u32,
    name: String,
    /// Its bundle.
    path: String,
}

/// The processes `whose` programs play through.
fn theirs(whose: &Whose, processes: &[Process]) -> Vec<AudioObjectID> {
    let takes = |p: &&Process| match whose {
        Whose::Named(name) => p.name == *name,
        Whose::Family { pids, .. } => p.lineage.iter().chain(&p.of).any(|pid| pids.contains(pid)),
        Whose::All => true,
    };
    let mut out: Vec<_> = processes.iter().filter(takes).map(|p| p.object).collect();
    out.sort();
    out
}

fn global(selector: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress { mSelector: selector, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain }
}

/// A number an audio object says of itself.
fn number(object: AudioObjectID, selector: u32) -> Option<u32> {
    let address = global(selector);
    let (mut value, mut size) = (0u32, 4u32);
    // SAFETY: these are all four bytes long.
    let status = unsafe { AudioObjectGetPropertyData(object, NonNull::from(&address), 0, std::ptr::null(), NonNull::from(&mut size), NonNull::from(&mut value).cast::<c_void>()) };
    (status == 0).then_some(value)
}

/// Every process Core Audio knows, but mms.
fn processes() -> Vec<Process> {
    let address = global(kAudioHardwarePropertyProcessObjectList);
    let system = kAudioObjectSystemObject as AudioObjectID;
    let mut size = 0u32;
    // SAFETY: the list is read into as much room as it is said to take.
    let objects = unsafe {
        if AudioObjectGetPropertyDataSize(system, NonNull::from(&address), 0, std::ptr::null(), NonNull::from(&mut size)) != 0 {
            return Vec::new();
        }
        let mut objects: Vec<AudioObjectID> = vec![0; size as usize / 4];
        let Some(room) = NonNull::new(objects.as_mut_ptr()) else {
            return Vec::new();
        };
        if objects.is_empty() || AudioObjectGetPropertyData(system, NonNull::from(&address), 0, std::ptr::null(), NonNull::from(&mut size), room.cast::<c_void>()) != 0 {
            return Vec::new();
        }
        objects.truncate(size as usize / 4);
        objects
    };
    let apps: Vec<App> = NSWorkspace::sharedWorkspace()
        .runningApplications()
        .iter()
        .filter(|a| a.activationPolicy() == NSApplicationActivationPolicy::Regular)
        .filter_map(|a| {
            Some(App { pid: a.processIdentifier() as u32, name: plain(&a.localizedName()?.to_string()), path: a.bundleURL().and_then(|u| u.path()).map(|p| p.to_string()).unwrap_or_default() })
        })
        .collect();
    let own = std::process::id();
    objects
        .into_iter()
        .filter_map(|object| {
            let pid = number(object, kAudioProcessPropertyPID).filter(|pid| *pid != own)?;
            let called = NSRunningApplication::runningApplicationWithProcessIdentifier(pid as i32).and_then(|a| a.localizedName()).map(|n| plain(&n.to_string()));
            let app = app_of(&apps, pid, &path(pid), called.as_deref());
            let name = app.map(|a| a.name.clone()).or(called).unwrap_or_else(|| name(pid));
            Some(Process { object, lineage: lineage(pid), of: app.map(|a| a.pid), name, plays: number(object, kAudioProcessPropertyIsRunningOutput) == Some(1) })
        })
        .collect()
}

/// The program that a process at `path`, which the system calls `called`, plays for: itself, the one whose
/// bundle it is in, as a browser's helpers are, or the one it is named after, as those are that WebKit plays
/// through for Safari ("Safari Graphics and Media").
fn app_of<'a>(apps: &'a [App], pid: u32, path: &str, called: Option<&str>) -> Option<&'a App> {
    let within = |a: &&App| !a.path.is_empty() && path.strip_prefix(a.path.as_str()).is_some_and(|rest| rest.starts_with('/'));
    let named = |a: &&App| called.and_then(|c| c.strip_prefix(a.name.as_str())).is_some_and(|rest| rest.starts_with(' '));
    let longest = |a: &&App| a.name.len();
    apps.iter().find(|a| a.pid == pid).or_else(|| apps.iter().find(within)).or_else(|| if path.contains("/WebKit.framework/") { apps.iter().filter(named).max_by_key(longest) } else { None })
}

fn path(pid: u32) -> String {
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: as much room as is said.
    let len = unsafe { libc::proc_pidpath(pid as i32, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    String::from_utf8_lossy(&buffer[..len.max(0) as usize]).into_owned()
}

fn name(pid: u32) -> String {
    path(pid).rsplit('/').next().unwrap_or_default().to_owned()
}

fn parent(pid: u32) -> Option<u32> {
    // SAFETY: plain numbers, and as much room as is said.
    unsafe {
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let size = size_of::<libc::proc_bsdinfo>() as i32;
        (libc::proc_pidinfo(pid as i32, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) == size).then_some(info.pbi_ppid)
    }
}

fn lineage(mut pid: u32) -> Vec<u32> {
    let mut out = Vec::new();
    while pid > 1 && out.len() < 64 && !out.contains(&pid) {
        out.push(pid);
        let Some(next) = parent(pid) else { break };
        pid = next;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_plays_for_the_program_it_belongs_to() {
        let app = |pid, name: &str, path: &str| App { pid, name: name.into(), path: path.into() };
        let apps = [app(10, "Google Chrome", "/Applications/Google Chrome.app"), app(20, "Safari", "/Applications/Safari.app"), app(30, "Code", "/Applications/Visual Studio Code.app")];
        let of = |pid, path, called| app_of(&apps, pid, path, called).map(|a| a.pid);
        assert_eq!(of(10, "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", Some("Google Chrome")), Some(10));
        assert_eq!(of(11, "/Applications/Google Chrome.app/Contents/Frameworks/Helper.app/Contents/MacOS/Helper", None), Some(10));
        assert_eq!(
            of(21, "/System/Library/Frameworks/WebKit.framework/Versions/A/XPCServices/com.apple.WebKit.GPU.xpc/Contents/MacOS/com.apple.WebKit.GPU", Some("Safari Graphics and Media")),
            Some(20)
        );
        assert_eq!(of(40, "/usr/bin/afplay", None), None);
        assert_eq!(of(41, "/Applications/Google Chrome.app2/x", Some("Codec")), None);
    }

    #[test]
    fn a_window_takes_what_its_program_and_those_it_started_play() {
        let process = |object, lineage: &[u32], of, name: &str| Process { object, lineage: lineage.into(), of, name: name.into(), plays: true };
        let all = [process(3, &[11, 10], None, "Helper"), process(1, &[21], Some(20), "Safari"), process(2, &[40], None, "afplay")];
        let family = |pids: &[u32]| Whose::Family { pids: pids.into(), names: Vec::new() };
        assert_eq!(theirs(&family(&[10]), &all), [3]);
        assert_eq!(theirs(&family(&[20]), &all), [1]);
        assert_eq!(theirs(&Whose::Named("afplay".into()), &all), [2]);
        assert_eq!(theirs(&Whose::All, &all), [1, 2, 3]);
        assert!(lineage(std::process::id()).len() > 1, "a test is started by something");
    }

    /// Plays a sound twice, each time from a new process, and records that program alone: needs leave to
    /// record what the computer plays, and is heard.
    #[test]
    #[ignore]
    fn a_program_that_comes_and_goes_is_recorded() {
        let programs = Programs::start().unwrap();
        let (_open, mut reader) = programs.open(Whose::Named("afplay".into()), 48000).unwrap();
        for _ in 0..2 {
            let mut child = std::process::Command::new("/usr/bin/afplay").args(["-v", "0.05", "/System/Library/Sounds/Submarine.aiff", "-t", "5"]).spawn().unwrap();
            let (began, mut most) = (std::time::Instant::now(), 0f32);
            let (mut named, mut taken) = (false, false);
            while child.try_wait().unwrap().is_none() || began.elapsed() < Duration::from_secs(2) {
                let mut out = [[0f32; super::super::dsp::SLICE]; 2];
                reader.read(super::super::dsp::SLICE, std::time::Instant::now(), &mut out);
                most = out.iter().flatten().fold(most, |m, x| m.max(x.abs()));
                named |= programs.playing().contains(&"afplay".to_string());
                taken |= programs.shared.recorded.lock().unwrap().iter().any(|r| !r.taken.is_empty());
                std::thread::sleep(Duration::from_millis(1));
            }
            let looked = std::time::Instant::now();
            let count = processes().len();
            println!("as loud as {most}, named: {named}, taken: {taken}; {count} processes looked through in {:?}", looked.elapsed());
            assert!(named && taken && most > 0.0);
        }
    }
}
