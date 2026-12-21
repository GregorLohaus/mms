//! The system's sound on macOS (14.2 and later): a Core Audio process tap on everything played,
//! but mms's own sound, read through a private aggregate device the tap feeds. macOS asks the
//! first time whether mms may record what the computer plays ("System Audio Recording").

use std::ffi::{CStr, c_void};
use std::ptr::NonNull;

use objc2::AnyThread;
use objc2_core_audio::{
    AudioDeviceCreateIOProcID, AudioDeviceDestroyIOProcID, AudioDeviceIOProcID, AudioDeviceStart, AudioDeviceStop, AudioHardwareCreateAggregateDevice, AudioHardwareCreateProcessTap,
    AudioHardwareDestroyAggregateDevice, AudioHardwareDestroyProcessTap, AudioObjectGetPropertyData, AudioObjectID, AudioObjectPropertyAddress, CATapDescription, CATapMuteBehavior,
    kAudioAggregateDeviceIsPrivateKey, kAudioAggregateDeviceNameKey, kAudioAggregateDeviceTapAutoStartKey, kAudioAggregateDeviceTapListKey, kAudioAggregateDeviceUIDKey,
    kAudioHardwarePropertyTranslatePIDToProcessObject, kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal, kAudioObjectSystemObject, kAudioSubTapDriftCompensationKey,
    kAudioSubTapUIDKey, kAudioTapPropertyFormat,
};
use objc2_core_audio_types::{AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp};
use objc2_core_foundation::{CFArray, CFDictionary, CFMutableDictionary, kCFTypeArrayCallBacks, CFRetained, CFString, kCFAllocatorDefault, kCFTypeDictionaryKeyCallBacks, kCFTypeDictionaryValueCallBacks};
use objc2_foundation::{NSArray, NSNumber, NSString};

use super::input::{self, Feed, Reader};

pub fn available(_: Option<cpal::HostId>) -> Result<(), String> {
    if objc2::runtime::AnyClass::get(c"CATapDescription").is_none() {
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

/// The tap, its aggregate device and the proc reading it: taken down when dropped.
struct Tap {
    tap: AudioObjectID,
    device: AudioObjectID,
    proc_id: AudioDeviceIOProcID,
    sink: *mut Sink,
}

impl Drop for Tap {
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
            if !self.sink.is_null() {
                drop(Box::from_raw(self.sink));
            }
        }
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
    let own = own_process()?;
    let description = unsafe {
        let leave_out = NSArray::from_retained_slice(&[NSNumber::new_u32(own)]);
        let d = CATapDescription::initStereoGlobalTapButExcludeProcesses(CATapDescription::alloc(), &leave_out);
        d.setPrivate(true);
        d.setMuteBehavior(CATapMuteBehavior::Unmuted);
        d.setName(&NSString::from_str("mms system audio"));
        d
    };
    let mut tap: AudioObjectID = 0;
    check(unsafe { AudioHardwareCreateProcessTap(Some(&description), &mut tap) }, "Tapping the system's sound")?;
    let mut guard = Tap { tap, device: 0, proc_id: None, sink: std::ptr::null_mut() };
    let tap_uid = unsafe { description.UUID().UUIDString() };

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
    guard.device = device;

    let address = AudioObjectPropertyAddress { mSelector: kAudioTapPropertyFormat, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain };
    let mut format: AudioStreamBasicDescription = unsafe { std::mem::zeroed() };
    let mut size = std::mem::size_of::<AudioStreamBasicDescription>() as u32;
    check(unsafe { AudioObjectGetPropertyData(tap, NonNull::from(&address), 0, std::ptr::null(), NonNull::from(&mut size), NonNull::from(&mut format).cast()) }, "Reading the system's sound's format")?;
    let in_rate = if format.mSampleRate > 0.0 { format.mSampleRate.round() as u32 } else { rate };
    let (feed, reader) = input::ring(2, in_rate, rate);
    guard.sink = Box::into_raw(Box::new(Sink { feed, rate: in_rate as f64 }));
    let mut proc_id: AudioDeviceIOProcID = None;
    check(unsafe { AudioDeviceCreateIOProcID(device, Some(read), guard.sink as *mut c_void, NonNull::from(&mut proc_id)) }, "Reading the system's sound")?;
    guard.proc_id = proc_id;
    check(unsafe { AudioDeviceStart(device, proc_id) }, "Starting the system's sound")?;
    Ok((Box::new(guard), reader))
}
