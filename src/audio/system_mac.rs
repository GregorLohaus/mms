//! The system's sound on macOS (14.2 and later): a Core Audio process tap on everything played but
//! mms's own sound, or on what some programs play (`programs_mac`), read through a private aggregate
//! device the tap feeds. macOS asks the first time whether mms may record what the computer plays
//! ("System Audio Recording").

use std::cell::UnsafeCell;
use std::ffi::{CStr, c_void};
use std::ptr::NonNull;

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_core_audio::{
    AudioDeviceCreateIOProcID, AudioDeviceDestroyIOProcID, AudioDeviceIOProcID, AudioDeviceStart, AudioDeviceStop, AudioHardwareCreateAggregateDevice, AudioHardwareCreateProcessTap,
    AudioHardwareDestroyAggregateDevice, AudioHardwareDestroyProcessTap, AudioObjectGetPropertyData, AudioObjectID, AudioObjectPropertyAddress, CATapDescription, CATapMuteBehavior,
    kAudioAggregateDeviceIsPrivateKey, kAudioAggregateDeviceNameKey, kAudioAggregateDeviceTapAutoStartKey, kAudioAggregateDeviceTapListKey, kAudioAggregateDeviceUIDKey,
    kAudioHardwarePropertyTranslatePIDToProcessObject, kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal, kAudioObjectSystemObject, kAudioSubTapDriftCompensationKey,
    kAudioSubTapUIDKey, kAudioTapPropertyFormat,
};
use objc2_core_audio_types::{AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp};
use objc2_core_foundation::{
    CFArray, CFDictionary, CFMutableDictionary, CFRetained, CFString, kCFAllocatorDefault, kCFTypeArrayCallBacks, kCFTypeDictionaryKeyCallBacks, kCFTypeDictionaryValueCallBacks,
};
use objc2_foundation::{NSArray, NSNumber, NSString};

use super::input::{self, Feed, Reader};

pub fn available(_: Option<cpal::HostId>) -> Result<(), String> {
    // The class is older than what makes a tap of it.
    // SAFETY: only looked for.
    let taps = unsafe { !libc::dlsym(libc::RTLD_DEFAULT, c"AudioHardwareCreateProcessTap".as_ptr()).is_null() };
    if !taps || objc2::runtime::AnyClass::get(c"CATapDescription").is_none() {
        return Err("Needs macOS 14.2 or later".into());
    }
    own_process().map(|_| ())
}

/// The audio object of mms itself, to leave its own sound out.
fn own_process() -> Result<AudioObjectID, String> {
    let address = AudioObjectPropertyAddress { mSelector: kAudioHardwarePropertyTranslatePIDToProcessObject, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain };
    let pid = std::process::id() as i32;
    let mut object: AudioObjectID = 0;
    let mut size = std::mem::size_of::<AudioObjectID>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            kAudioObjectSystemObject as AudioObjectID,
            NonNull::from(&address),
            std::mem::size_of::<i32>() as u32,
            (&pid as *const i32).cast(),
            NonNull::from(&mut size),
            NonNull::from(&mut object).cast(),
        )
    };
    if status != 0 || object == 0 {
        return Err("mms's own sound can't be told apart yet".into());
    }
    Ok(object)
}

fn check(status: i32, what: &str) -> Result<(), String> {
    if status == 0 { Ok(()) } else { Err(format!("{what} failed ({status})")) }
}

fn key(name: &CStr) -> CFRetained<CFString> {
    CFString::from_str(name.to_str().unwrap_or_default())
}

/// What the tap's IO proc writes into.
struct Sink {
    feed: Feed,
    rate: f64,
}

/// A tap, its aggregate device and the proc reading it: taken down when dropped.
struct Line {
    tap: AudioObjectID,
    device: AudioObjectID,
    proc_id: AudioDeviceIOProcID,
    /// How many frames a second come.
    rate: u32,
}

impl Drop for Line {
    fn drop(&mut self) {
        unsafe {
            if self.proc_id.is_some() {
                AudioDeviceStop(self.device, self.proc_id);
                AudioDeviceDestroyIOProcID(self.device, self.proc_id);
            }
            if self.device != 0 {
                AudioHardwareDestroyAggregateDevice(self.device);
            }
            AudioHardwareDestroyProcessTap(self.tap);
        }
    }
}

/// What a tap takes, on its way to its reader.
pub(super) struct Tap {
    // Before what it writes into, so that it is gone first.
    line: Line,
    sink: Box<UnsafeCell<Sink>>,
}
// SAFETY: only the line's proc is ever in the sink, and it has ended before another starts or the sink goes.
unsafe impl Send for Tap {}

impl Tap {
    /// Takes the sound of these from now on, into the same reader. The system has no tap change what it
    /// takes (it says it may be, and refuses), so it is another.
    pub fn retake(&mut self, taps: &Taps) -> Result<(), String> {
        let mut line = Line::of(taps, self.line.rate)?;
        if line.rate != self.line.rate {
            return Err("The output's rate has changed".into());
        }
        let was = &mut self.line;
        // SAFETY: a proc that runs; it isn't called once it has been destroyed.
        unsafe {
            AudioDeviceStop(was.device, was.proc_id);
            AudioDeviceDestroyIOProcID(was.device, was.proc_id);
        }
        was.proc_id = None;
        line.start(&self.sink)?;
        self.line = line;
        Ok(())
    }
}

unsafe extern "C-unwind" fn read(
    _device: AudioObjectID,
    now: NonNull<AudioTimeStamp>,
    input: NonNull<AudioBufferList>,
    input_time: NonNull<AudioTimeStamp>,
    _output: NonNull<AudioBufferList>,
    _output_time: NonNull<AudioTimeStamp>,
    data: *mut c_void,
) -> i32 {
    let sink = unsafe { &mut *(data as *mut Sink) };
    let list = unsafe { input.as_ref() };
    let count = list.mNumberBuffers as usize;
    if count == 0 {
        return 0;
    }
    let buffers = unsafe { std::slice::from_raw_parts(list.mBuffers.as_ptr(), count) };
    // One buffer of interleaved channels, or one buffer a channel.
    let (width, frames) = if count == 1 {
        let b = &buffers[0];
        let width = b.mNumberChannels.max(1) as usize;
        (width, b.mDataByteSize as usize / 4 / width)
    } else {
        (1, buffers[0].mDataByteSize as usize / 4)
    };
    if frames == 0 || buffers.iter().any(|b| b.mData.is_null()) {
        return 0;
    }
    let frames_ago = unsafe { now.as_ref().mSampleTime - input_time.as_ref().mSampleTime };
    let delay = std::time::Duration::from_secs_f64((frames_ago / sink.rate).clamp(0.0, 1.0));
    let sample = |f: usize, c: usize| -> f32 {
        if count == 1 {
            let data = buffers[0].mData as *const f32;
            unsafe { *data.add(f * width + c.min(width - 1)) }
        } else {
            let data = buffers[c.min(count - 1)].mData as *const f32;
            unsafe { *data.add(f) }
        }
    };
    sink.feed.push(frames, delay, sample);
    0
}

pub fn open(_: Option<cpal::HostId>, rate: u32) -> Result<(Box<dyn std::any::Any>, Reader), String> {
    available(None)?;
    let (tap, reader) = tap(&Taps::AllButMms, rate)?;
    Ok((Box::new(tap), reader))
}

/// Which processes a tap takes the sound of.
pub(super) enum Taps {
    AllButMms,
    /// These alone, by their audio objects.
    Only(Vec<AudioObjectID>),
}

/// How a tap of them is asked for: both sides of all they play, mixed, and still heard.
pub(super) fn description(taps: &Taps) -> Retained<CATapDescription> {
    let list = |objects: &[AudioObjectID]| NSArray::from_retained_slice(&objects.iter().map(|o| NSNumber::new_u32(*o)).collect::<Vec<_>>());
    unsafe {
        let d = match taps {
            Taps::AllButMms => CATapDescription::initStereoGlobalTapButExcludeProcesses(CATapDescription::alloc(), &list(&own_process().into_iter().collect::<Vec<_>>())),
            Taps::Only(objects) => CATapDescription::initStereoMixdownOfProcesses(CATapDescription::alloc(), &list(objects)),
        };
        d.setPrivate(true);
        d.setMuteBehavior(CATapMuteBehavior::Unmuted);
        d.setName(&NSString::from_str("mms system audio"));
        d
    }
}

/// Opens a tap of them for an output at `rate`.
pub(super) fn tap(taps: &Taps, rate: u32) -> Result<(Tap, Reader), String> {
    let line = Line::of(taps, rate)?;
    let (feed, reader) = input::ring(2, line.rate, rate);
    let mut tap = Tap { sink: Box::new(UnsafeCell::new(Sink { feed, rate: line.rate as f64 })), line };
    tap.line.start(&tap.sink)?;
    Ok((tap, reader))
}

impl Line {
    /// A tap of them with its device, not read yet. `rate` is taken where it doesn't say its own.
    fn of(taps: &Taps, rate: u32) -> Result<Self, String> {
        if matches!(taps, Taps::AllButMms) {
            // Without that it would record itself.
            own_process()?;
        }
        let description = description(taps);
        let mut tap: AudioObjectID = 0;
        check(unsafe { AudioHardwareCreateProcessTap(Some(&description), &mut tap) }, "Tapping the system's sound")?;
        let mut line = Self { tap, device: 0, proc_id: None, rate };
        let tap_uid = unsafe { description.UUID() }.UUIDString();

        // A private aggregate device with the tap in it, started with it.
        let pid = std::process::id();
        let entry = unsafe {
            let d = CFMutableDictionary::new(kCFAllocatorDefault, 0, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks).ok_or("no dictionary")?;
            CFMutableDictionary::set_value(Some(&d), &*key(kAudioSubTapUIDKey) as *const _ as *const c_void, &*tap_uid as *const _ as *const c_void);
            CFMutableDictionary::set_value(Some(&d), &*key(kAudioSubTapDriftCompensationKey) as *const _ as *const c_void, &*NSNumber::new_bool(true) as *const _ as *const c_void);
            d
        };
        let taps = unsafe {
            let list = [CFRetained::as_ptr(&entry).as_ptr() as *const c_void];
            CFArray::new(kCFAllocatorDefault, list.as_ptr() as *mut *const c_void, 1, &kCFTypeArrayCallBacks).ok_or("no tap list")?
        };
        let properties = unsafe {
            let d = CFMutableDictionary::new(kCFAllocatorDefault, 0, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks).ok_or("no dictionary")?;
            let set = |k: &CStr, v: *const c_void| CFMutableDictionary::set_value(Some(&d), &*key(k) as *const _ as *const c_void, v);
            set(kAudioAggregateDeviceNameKey, &*CFString::from_str(&format!("mms system audio {pid}")) as *const _ as *const c_void);
            set(kAudioAggregateDeviceUIDKey, &*CFString::from_str(&format!("mms.system-audio.{pid}.{tap}")) as *const _ as *const c_void);
            set(kAudioAggregateDeviceTapListKey, &*taps as *const _ as *const c_void);
            set(kAudioAggregateDeviceTapAutoStartKey, &*NSNumber::new_bool(true) as *const _ as *const c_void);
            set(kAudioAggregateDeviceIsPrivateKey, &*NSNumber::new_bool(true) as *const _ as *const c_void);
            CFRetained::cast_unchecked::<CFDictionary>(d)
        };
        let mut device: AudioObjectID = 0;
        check(unsafe { AudioHardwareCreateAggregateDevice(&properties, NonNull::from(&mut device)) }, "Making a device of the system's sound")?;
        line.device = device;

        let address = AudioObjectPropertyAddress { mSelector: kAudioTapPropertyFormat, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain };
        let mut format: AudioStreamBasicDescription = unsafe { std::mem::zeroed() };
        let mut size = std::mem::size_of::<AudioStreamBasicDescription>() as u32;
        check(
            unsafe { AudioObjectGetPropertyData(tap, NonNull::from(&address), 0, std::ptr::null(), NonNull::from(&mut size), NonNull::from(&mut format).cast()) },
            "Reading the system's sound's format",
        )?;
        if format.mSampleRate > 0.0 {
            line.rate = format.mSampleRate.round() as u32;
        }
        Ok(line)
    }

    /// Has what comes written into `sink`, which stays where it is until this is gone.
    fn start(&mut self, sink: &UnsafeCell<Sink>) -> Result<(), String> {
        check(unsafe { AudioDeviceCreateIOProcID(self.device, Some(read), sink.get().cast(), NonNull::from(&mut self.proc_id)) }, "Reading the system's sound")?;
        check(unsafe { AudioDeviceStart(self.device, self.proc_id) }, "Starting the system's sound")
    }
}
