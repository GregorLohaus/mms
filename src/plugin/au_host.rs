//! Audio Units, through the version 2 C API, which every unit has: the system bridges it to version
//! 3 units (app extensions), which it runs in a process of their own, as it can any other.
//!
//! A unit is found by its type, subtype and manufacturer in the system's registry, not by a file:
//! mms goes by those as auval writes them, `aumu dls  appl`. The registry says what there is
//! without loading any of it, so listing them can't crash and needs no cache.

use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::mem::MaybeUninit;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use block2::{DynBlock, RcBlock};
use dispatch2::{DispatchQueue, DispatchQueueAttr, DispatchRetained};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyObject, Sel};
use objc2::{MainThreadMarker, msg_send, sel};
use objc2_app_kit::{NSAutoresizingMaskOptions, NSView, NSViewController};
use objc2_audio_toolbox::*;
use objc2_core_audio_types::*;
use objc2_core_foundation::{CFArray, CFData, CFDictionary, CFNumber, CFPropertyList, CFPropertyListCreateData, CFPropertyListCreateWithData, CFPropertyListFormat, CFRetained, CFString, CFURL};
use objc2_foundation::{NSBundle, NSPoint, NSSize, NSString, NSURL};

use super::offered::{Offered, Origin};
use super::window::{self, Desktop};
use super::{Editor, Instance, NoteTracker, ParamInfo, ParamTracker, PluginEvent, PluginInfo, Port, Waker};
use crate::audio::dsp::{Block, Context, NoteOn, PluginProcessor, SLICE};
use crate::model::PluginFormat;

/// What objc2-audio-toolbox leaves out: the event listener, whose event has a union in it.
mod events {
    use super::*;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub union Subject {
        pub parameter: AudioUnitParameter,
        pub property: AudioUnitProperty,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Event {
        pub kind: AudioUnitEventType,
        pub subject: Subject,
    }

    /// Called with the object listening, the event, when it was (host time) and a parameter's value.
    pub type Listener = dyn Fn(*mut c_void, *const c_void, u64, f32);

    unsafe extern "C-unwind" {
        pub fn AUEventListenerCreateWithDispatchQueue(out: *mut AUEventListenerRef, interval: f32, granularity: f32, queue: &DispatchQueue, block: &DynBlock<Listener>) -> i32;
        pub fn AUEventListenerAddEventType(listener: AUEventListenerRef, object: *mut c_void, event: *const Event) -> i32;
    }
}

unsafe extern "C" {
    fn mach_absolute_time() -> u64;
}

/// How long the process of a unit that runs apart may take to start.
const LOAD_TIMEOUT: Duration = Duration::from_secs(30);

/// How often, in seconds, a unit's changes to its parameters are passed on, at most.
const LISTEN_EVERY: f32 = 0.02;

/// How soon to look at an open editor again: for its size, or for its view to come.
const EDITOR_POLL: Duration = Duration::from_millis(10);

const TYPES: [u32; 3] = [kAudioUnitType_MusicDevice, kAudioUnitType_Effect, kAudioUnitType_MusicEffect];

/// A four-character code's text; None for one no one could have meant to be read, which can't be
/// written in a project either.
fn code_text(code: u32) -> Option<String> {
    let bytes = code.to_be_bytes();
    bytes.iter().all(|b| (0x20..0x7f).contains(b)).then(|| bytes.iter().map(|b| *b as char).collect())
}

fn id_of(d: &AudioComponentDescription) -> Option<String> {
    Some(format!("{} {} {}", code_text(d.componentType)?, code_text(d.componentSubType)?, code_text(d.componentManufacturer)?))
}

/// The unit an id names. Codes can have spaces in them, so they are told apart by where they are.
fn parse_id(id: &str) -> Option<AudioComponentDescription> {
    let b = id.as_bytes();
    if b.len() != 14 || b[4] != b' ' || b[9] != b' ' {
        return None;
    }
    let code = |at: usize| u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
    Some(AudioComponentDescription { componentType: code(0), componentSubType: code(5), componentManufacturer: code(10), componentFlags: 0, componentFlagsMask: 0 })
}

/// The component an id names, with its whole description, if it is on this computer.
fn component(id: &str) -> Option<(AudioComponent, AudioComponentDescription)> {
    let mut wanted = parse_id(id)?;
    unsafe {
        let found = AudioComponentFindNext(ptr::null_mut(), NonNull::from(&mut wanted));
        if found.is_null() {
            return None;
        }
        AudioComponentGetDescription(found, NonNull::from(&mut wanted));
        Some((found, wanted))
    }
}

pub fn installed(id: &str) -> bool {
    component(id).is_some()
}

/// The instruments, effects and music effects registered with the system.
pub fn list() -> Vec<PluginInfo> {
    let mut out = Vec::new();
    for kind in TYPES {
        let mut wanted = AudioComponentDescription { componentType: kind, componentSubType: 0, componentManufacturer: 0, componentFlags: 0, componentFlagsMask: 0 };
        let mut found = ptr::null_mut();
        loop {
            unsafe {
                found = AudioComponentFindNext(found, NonNull::from(&mut wanted));
                if found.is_null() {
                    break;
                }
                let mut description = wanted;
                AudioComponentGetDescription(found, NonNull::from(&mut description));
                let Some(id) = id_of(&description) else { continue };
                let mut name: *const CFString = ptr::null();
                AudioComponentCopyName(found, NonNull::from(&mut name));
                let full = owned(name).map_or_else(|| id.clone(), |n| n.to_string());
                // Named "Vendor: Name", by convention.
                let (vendor, name) = full.split_once(':').map_or(("", full.as_str()), |(v, n)| (v.trim(), n.trim()));
                out.push(PluginInfo { format: PluginFormat::Au, id, name: name.into(), vendor: vendor.into(), path: Default::default(), instrument: kind == kAudioUnitType_MusicDevice });
            }
        }
    }
    out
}

/// Takes over a Core Foundation object given with a reference for us to let go of.
unsafe fn owned<T: objc2_core_foundation::Type>(p: *const T) -> Option<CFRetained<T>> {
    NonNull::new(p.cast_mut()).map(|p| unsafe { CFRetained::from_raw(p) })
}

unsafe fn get<T: Copy>(unit: AudioUnit, property: AudioUnitPropertyID, scope: AudioUnitScope, element: u32) -> Option<T> {
    let mut value = MaybeUninit::<T>::zeroed();
    let mut size = size_of::<T>() as u32;
    let status = unsafe { AudioUnitGetProperty(unit, property, scope, element, NonNull::from(&mut value).cast(), NonNull::from(&mut size)) };
    (status == 0 && size as usize == size_of::<T>()).then(|| unsafe { value.assume_init() })
}

unsafe fn set<T>(unit: AudioUnit, property: AudioUnitPropertyID, scope: AudioUnitScope, element: u32, value: &T) -> bool {
    unsafe { AudioUnitSetProperty(unit, property, scope, element, ptr::from_ref(value).cast(), size_of::<T>() as u32) == 0 }
}

unsafe fn property_size(unit: AudioUnit, property: AudioUnitPropertyID) -> Option<usize> {
    let mut size = 0;
    (unsafe { AudioUnitGetPropertyInfo(unit, property, kAudioUnitScope_Global, 0, &mut size, ptr::null_mut()) } == 0).then_some(size as usize)
}

unsafe fn elements(unit: AudioUnit, scope: AudioUnitScope) -> u32 {
    unsafe { get(unit, kAudioUnitProperty_ElementCount, scope, 0) }.unwrap_or(0)
}

/// The unit a state is of, as it says itself: that is what an `.aupreset` is.
pub fn state_owner(state: &[u8]) -> Option<String> {
    unsafe {
        let list = CFPropertyListCreateWithData(None, Some(&CFData::from_bytes(state)), 0, ptr::null_mut(), ptr::null_mut())?;
        let state = list.downcast_ref::<CFDictionary>()?;
        let code = |key: &str| {
            let key = CFString::from_str(key);
            let number = state.value(ptr::from_ref::<CFString>(&key).cast()).cast::<objc2_core_foundation::CFType>().as_ref()?;
            Some(number.downcast_ref::<CFNumber>()?.as_i64()? as u32)
        };
        let description = AudioComponentDescription { componentType: code("type")?, componentSubType: code("subtype")?, componentManufacturer: code("manufacturer")?, componentFlags: 0, componentFlagsMask: 0 };
        id_of(&description)
    }
}

/// 32-bit floats, each channel in a buffer of its own.
fn format(sample_rate: f64, channels: u32) -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        mSampleRate: sample_rate,
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagsNativeFloatPacked | kAudioFormatFlagIsNonInterleaved,
        mBytesPerPacket: 4,
        mFramesPerPacket: 1,
        mBytesPerFrame: 4,
        mChannelsPerFrame: channels,
        mBitsPerChannel: 32,
        mReserved: 0,
    }
}

/// A unit on its way from the thread it was made on.
struct Made(AudioUnit);
unsafe impl Send for Made {}

/// Makes a unit where it can run. A version 3 one runs in a process of the system's. Others run in
/// this one, unless it may not load them: a sandboxed process takes only those that say they are
/// safe in one, and a hardened one only those with a signature it trusts. Those run apart as well.
fn load(component: AudioComponent, v3: bool) -> Result<AudioUnit, i32> {
    if v3 {
        return create(component, true);
    }
    create(component, false).or_else(|refused| create(component, true).map_err(|_| refused))
}

/// Makes a unit: in this process, or in one the system runs for it.
fn create(component: AudioComponent, apart: bool) -> Result<AudioUnit, i32> {
    if !apart {
        let mut unit = ptr::null_mut();
        let status = unsafe { AudioComponentInstanceNew(component, NonNull::from(&mut unit)) };
        return if status == 0 && !unit.is_null() { Ok(unit) } else { Err(status) };
    }
    let (tx, rx) = channel::<Result<Made, i32>>();
    let done = RcBlock::new(move |unit: AudioComponentInstance, status: i32| {
        let made = if status == 0 && !unit.is_null() { Ok(Made(unit)) } else { Err(status) };
        // It came too late for anyone to want it.
        if let Err(late) = tx.send(made)
            && let Ok(Made(unit)) = late.0
        {
            unsafe { AudioComponentInstanceDispose(unit) };
        }
    });
    unsafe { AudioComponentInstantiate(component, AudioComponentInstantiationOptions::LoadOutOfProcess, &done) };
    let start = Instant::now();
    loop {
        // Starting it can take the main thread's run loop, so that isn't held up while waiting.
        if MainThreadMarker::new().is_some() {
            window::run_loop(0.005);
        } else {
            std::thread::sleep(Duration::from_millis(1));
        }
        match rx.try_recv() {
            Ok(made) => return made.map(|m| m.0),
            Err(_) if start.elapsed() > LOAD_TIMEOUT => return Err(kAudioComponentErr_InstanceTimedOut),
            Err(_) => {}
        }
    }
}

pub fn instantiate(id: &str, waker: Waker) -> Result<Box<dyn Instance>, String> {
    let (component, description) = component(id).ok_or_else(|| super::missing(PluginFormat::Au, id))?;
    let v3 = AudioComponentFlags(description.componentFlags).contains(AudioComponentFlags::IsV3AudioUnit);
    let unit = load(component, v3).map_err(|status| format!("macOS could not load the Audio Unit (error {status})"))?;
    Ok(Box::new(AuInstance::new(unit, &description, waker)?))
}

/// The song's position and transport for the slice being rendered, which the unit asks for. In
/// atomics, as nothing keeps a unit from asking on another thread.
#[derive(Default)]
struct Transport {
    position: AtomicU64,
    tempo: AtomicU64,
    beats_per_sample: AtomicU64,
    playing: AtomicBool,
    changed: AtomicBool,
}

impl Transport {
    fn follow(&self, ctx: &Context) {
        let load = |x: &AtomicU64| f64::from_bits(x.load(Ordering::Relaxed));
        let expected = load(&self.position) + if ctx.playing { load(&self.beats_per_sample) * SLICE as f64 } else { 0.0 };
        // A slice can be short, so a step back or one past a whole slice is a jump.
        let jumped = ctx.position < load(&self.position) - 1e-9 || ctx.position > expected + 1e-6;
        let turned = self.playing.swap(ctx.playing, Ordering::Relaxed) != ctx.playing;
        self.changed.store(jumped || turned, Ordering::Relaxed);
        self.position.store(ctx.position.to_bits(), Ordering::Relaxed);
        self.tempo.store(ctx.tempo.to_bits(), Ordering::Relaxed);
        self.beats_per_sample.store(ctx.beats_per_sample.to_bits(), Ordering::Relaxed);
    }

    fn position(&self) -> f64 {
        f64::from_bits(self.position.load(Ordering::Relaxed))
    }

    fn beats_per_sample(&self) -> f64 {
        f64::from_bits(self.beats_per_sample.load(Ordering::Relaxed))
    }

    fn samples(&self, beats: f64) -> f64 {
        let each = self.beats_per_sample();
        if each > 0.0 { (beats / each).round() } else { 0.0 }
    }
}

/// What a unit takes from mms while it renders. It lives as long as the unit, which holds pointers
/// to it; its inputs are laid out while the unit is inactive and used only on the audio thread.
#[derive(Default)]
struct Feed {
    inputs: UnsafeCell<Vec<Port>>,
    /// The sample time the slice started at.
    start: AtomicU64,
    transport: Transport,
}

/// Writes `value` where a unit asked for it; it asks for only what it needs.
unsafe fn answer<T>(out: *mut T, value: T) {
    if !out.is_null() {
        unsafe { out.write(value) };
    }
}

unsafe extern "C-unwind" fn beat_and_tempo(data: *mut c_void, beat: *mut f64, tempo: *mut f64) -> i32 {
    unsafe {
        let t = &(*data.cast::<Feed>()).transport;
        answer(beat, t.position());
        answer(tempo, f64::from_bits(t.tempo.load(Ordering::Relaxed)));
    }
    0
}

unsafe extern "C-unwind" fn musical_time(data: *mut c_void, to_beat: *mut u32, numerator: *mut f32, denominator: *mut u32, downbeat: *mut f64) -> i32 {
    unsafe {
        let t = &(*data.cast::<Feed>()).transport;
        let position = t.position();
        answer(to_beat, t.samples(position.ceil() - position) as u32);
        answer(numerator, 4.0);
        answer(denominator, 4);
        answer(downbeat, (position / 4.0).floor() * 4.0);
    }
    0
}

unsafe extern "C-unwind" fn transport_state(data: *mut c_void, playing: *mut u8, changed: *mut u8, sample: *mut f64, cycling: *mut u8, cycle_start: *mut f64, cycle_end: *mut f64) -> i32 {
    unsafe { transport_state_2(data, playing, ptr::null_mut(), changed, sample, cycling, cycle_start, cycle_end) }
}

#[allow(clippy::too_many_arguments)]
unsafe extern "C-unwind" fn transport_state_2(
    data: *mut c_void,
    playing: *mut u8,
    recording: *mut u8,
    changed: *mut u8,
    sample: *mut f64,
    cycling: *mut u8,
    cycle_start: *mut f64,
    cycle_end: *mut f64,
) -> i32 {
    unsafe {
        let t = &(*data.cast::<Feed>()).transport;
        answer(playing, t.playing.load(Ordering::Relaxed) as u8);
        answer(recording, 0);
        answer(changed, t.changed.load(Ordering::Relaxed) as u8);
        answer(sample, t.samples(t.position()));
        answer(cycling, 0);
        answer(cycle_start, 0.0);
        answer(cycle_end, 0.0);
    }
    0
}

/// Gives the unit an input's samples, as it asks for them while rendering.
unsafe extern "C-unwind" fn input(data: NonNull<c_void>, _flags: NonNull<AudioUnitRenderActionFlags>, time: NonNull<AudioTimeStamp>, bus: u32, frames: u32, list: *mut AudioBufferList) -> i32 {
    unsafe {
        let feed = data.cast::<Feed>().as_ref();
        let ports = &mut *feed.inputs.get();
        let Some(port) = ports.get_mut(bus as usize) else { return kAudioUnitErr_InvalidElement };
        // A unit may take a slice in parts.
        let from = (time.as_ref().mSampleTime - f64::from_bits(feed.start.load(Ordering::Relaxed))).max(0.0) as usize;
        let frames = frames as usize;
        if from + frames > SLICE {
            return kAudioUnitErr_TooManyFramesToProcess;
        }
        let buffers = ptr::addr_of_mut!((*list).mBuffers).cast::<AudioBuffer>();
        for i in 0..(*list).mNumberBuffers as usize {
            let buffer = &mut *buffers.add(i);
            let Some(channel) = port.channels.get_mut(i) else { return kAudioUnitErr_FormatNotSupported };
            let source = channel.as_mut_ptr().add(from);
            if buffer.mData.is_null() {
                buffer.mData = source.cast();
            } else {
                ptr::copy_nonoverlapping(source, buffer.mData.cast(), frames);
            }
            buffer.mDataByteSize = (frames * 4) as u32;
        }
    }
    0
}

/// What the unit did to its own parameters (in its editor, say), for the processor, so it doesn't
/// send them back the values they had before.
enum Touch {
    Value(u32, f64),
    Begin(u32),
    End(u32),
}

/// What the unit has said since it was last asked, filled from the listener's queue.
#[derive(Default)]
struct Heard {
    events: Vec<PluginEvent>,
    touches: Option<rtrb::Producer<Touch>>,
}

struct Inner {
    unit: AudioUnit,
    listener: AUEventListenerRef,
    feed: Box<Feed>,
    active: AtomicBool,
    _queue: DispatchRetained<DispatchQueue>,
}

unsafe impl Send for Inner {}
unsafe impl Sync for Inner {}

impl Inner {
    fn parameter(&self, id: u32) -> AudioUnitParameter {
        AudioUnitParameter { mAudioUnit: self.unit, mParameterID: id, mScope: kAudioUnitScope_Global, mElement: 0 }
    }

    /// Sets a parameter and tells the unit's editor, but not mms, which knows. Fit for the audio
    /// thread, as Apple marks it.
    fn set_param(&self, id: u32, value: f32) {
        let mut parameter = self.parameter(id);
        unsafe { AUParameterSet(self.listener, self.unit.cast(), NonNull::from(&mut parameter), value, 0) };
    }

    fn deactivate(&self) {
        if self.active.swap(false, Ordering::AcqRel) {
            unsafe { AudioUnitUninitialize(self.unit) };
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.deactivate();
        unsafe {
            if !self.listener.is_null() {
                AUListenerDispose(self.listener);
            }
            AudioComponentInstanceDispose(self.unit);
        }
    }
}

/// A view controller on its way to the main thread, holding a reference of its own.
struct Arrived(Option<Retained<NSViewController>>);
unsafe impl Send for Arrived {}

struct View {
    /// The window's content view, which the unit's view goes in.
    parent: Retained<NSView>,
    view: Option<Retained<NSView>>,
    controller: Option<Retained<NSViewController>>,
    /// The view of a unit in another process, which comes once that has made it.
    coming: Option<Receiver<Arrived>>,
    /// The size mms last gave the view or took from it.
    size: (u32, u32),
}

struct AuInstance {
    inner: Arc<Inner>,
    heard: Arc<Mutex<Heard>>,
    params: Vec<u32>,
    /// Whether it plays on its own, rather than on what comes before it.
    instrument: bool,
    midi: bool,
    /// Whether it runs in a process of the system's, which its view then comes from too.
    apart: bool,
    sample_rate: f64,
    view: Option<View>,
    /// The preset it said last it is on.
    present: Option<i32>,
}

impl AuInstance {
    fn new(unit: AudioUnit, description: &AudioComponentDescription, waker: Waker) -> Result<Self, String> {
        let queue = DispatchQueue::new("mms.audio-unit", DispatchQueueAttr::SERIAL);
        let mut inner = Inner { unit, listener: ptr::null_mut(), feed: Default::default(), active: AtomicBool::new(false), _queue: queue.clone() };
        let heard = Arc::new(Mutex::new(Heard::default()));
        let params = unsafe { parameter_ids(unit) };
        unsafe {
            let callbacks = HostCallbackInfo {
                hostUserData: ptr::from_ref::<Feed>(&inner.feed).cast_mut().cast(),
                beatAndTempoProc: Some(beat_and_tempo),
                musicalTimeLocationProc: Some(musical_time),
                transportStateProc: Some(transport_state),
                transportStateProc2: Some(transport_state_2),
            };
            set(unit, kAudioUnitProperty_HostCallbacks, kAudioUnitScope_Global, 0, &callbacks);
            let status = events::AUEventListenerCreateWithDispatchQueue(&mut inner.listener, LISTEN_EVERY, LISTEN_EVERY, &queue, &listener(heard.clone(), waker));
            if status != 0 {
                return Err(format!("Could not listen to the Audio Unit (error {status})"));
            }
            let listen = |kind, subject| events::AUEventListenerAddEventType(inner.listener, unit.cast(), &events::Event { kind, subject });
            for &id in &params {
                for kind in [AudioUnitEventType::ParameterValueChange, AudioUnitEventType::BeginParameterChangeGesture, AudioUnitEventType::EndParameterChangeGesture] {
                    listen(kind, events::Subject { parameter: inner.parameter(id) });
                }
            }
            for id in [kAudioUnitProperty_Latency, kAudioUnitProperty_ParameterList, kAudioUnitProperty_PresentPreset] {
                listen(AudioUnitEventType::PropertyChange, events::Subject { property: AudioUnitProperty { mAudioUnit: unit, mPropertyID: id, mScope: kAudioUnitScope_Global, mElement: 0 } });
            }
        }
        Ok(Self {
            inner: Arc::new(inner),
            heard,
            params,
            instrument: description.componentType == kAudioUnitType_MusicDevice,
            midi: description.componentType != kAudioUnitType_Effect,
            apart: unsafe { get::<u32>(unit, kAudioUnitProperty_LoadedOutOfProcess, kAudioUnitScope_Global, 0) } == Some(1),
            sample_rate: 0.0,
            view: None,
            present: unsafe { present_preset(unit) },
        })
    }

    /// Lays out the unit's buses and readies it to render, stereo where it takes that. False if it
    /// takes none of what mms has to give.
    fn activate(&self, sample_rate: f64) -> bool {
        let unit = self.inner.unit;
        let (input_scope, output_scope) = (kAudioUnitScope_Input, kAudioUnitScope_Output);
        unsafe {
            set(unit, kAudioUnitProperty_MaximumFramesPerSlice, kAudioUnitScope_Global, 0, &(SLICE as u32));
            let (inputs, outputs) = (elements(unit, input_scope), elements(unit, output_scope));
            let lay = |scope, bus, channels| set(unit, kAudioUnitProperty_StreamFormat, scope, bus, &format(sample_rate, channels));
            // The buses mms leaves alone keep their channels, but all run at one rate.
            for bus in 1..inputs {
                if !lay(input_scope, bus, 2) && !lay(input_scope, bus, 1) {
                    set(unit, kAudioUnitProperty_SampleRate, input_scope, bus, &sample_rate);
                }
            }
            for bus in 1..outputs {
                set(unit, kAudioUnitProperty_SampleRate, output_scope, bus, &sample_rate);
            }
            for (i, o) in [(2, 2), (1, 2), (1, 1), (2, 1)] {
                if inputs > 0 && !lay(input_scope, 0, i) || !lay(output_scope, 0, o) {
                    continue;
                }
                // The main input and a sidechain.
                let ports = (0..inputs.min(2)).map(|bus| {
                    let laid: Option<AudioStreamBasicDescription> = get(unit, kAudioUnitProperty_StreamFormat, input_scope, bus);
                    Port::new(laid.map_or(2, |f| f.mChannelsPerFrame))
                });
                *self.inner.feed.inputs.get() = ports.collect();
                for bus in 0..inputs.min(2) {
                    let callback = AURenderCallbackStruct { inputProc: Some(input), inputProcRefCon: ptr::from_ref::<Feed>(&self.inner.feed).cast_mut().cast() };
                    set(unit, kAudioUnitProperty_SetRenderCallback, input_scope, bus, &callback);
                }
                if AudioUnitInitialize(unit) == 0 {
                    return true;
                }
                AudioUnitUninitialize(unit);
            }
        }
        false
    }

    /// Puts `view` in the editor's window, as large as it comes.
    fn attach(&mut self, view: Retained<NSView>, controller: Option<Retained<NSViewController>>) {
        let Some(shown) = &mut self.view else { return };
        let mut size = view.frame().size;
        if let Some(c) = &controller
            && (size.width < 1.0 || size.height < 1.0)
        {
            size = c.preferredContentSize();
        }
        if size.width < 1.0 || size.height < 1.0 {
            size = view.fittingSize();
        }
        // The window follows the view and the view the window, both through mms: AppKit scaling the
        // one with the other as well would have them push each other on.
        shown.parent.setAutoresizesSubviews(false);
        view.setFrameOrigin(NSPoint::new(0.0, 0.0));
        view.setFrameSize(size);
        shown.parent.addSubview(&view);
        shown.view = Some(view);
        shown.controller = controller;
    }

    /// Has an open editor look at the parameters again, which it doesn't by itself.
    fn show_again(&self) {
        let mut every = self.inner.parameter(kAUParameterListener_AnyParameter);
        unsafe { AUParameterListenerNotify(self.inner.listener, self.inner.unit.cast(), NonNull::from(&mut every)) };
    }

    /// The view the unit makes for Cocoa hosts.
    fn cocoa_view(&self) -> Option<Retained<NSView>> {
        let unit = self.inner.unit;
        unsafe {
            let size = property_size(unit, kAudioUnitProperty_CocoaUI)?;
            // The bundle its views' classes are in, and the classes' names, of which the first is
            // enough: each of them is given to be let go of.
            let mut info = vec![ptr::null::<c_void>(); size.div_ceil(size_of::<*const c_void>())];
            let mut size = size as u32;
            if AudioUnitGetProperty(unit, kAudioUnitProperty_CocoaUI, kAudioUnitScope_Global, 0, NonNull::new(info.as_mut_ptr())?.cast(), NonNull::from(&mut size)) != 0 {
                return None;
            }
            let bundle = owned::<CFURL>(info.first()?.cast());
            let classes: Vec<_> = info[1..].iter().map(|c| owned::<CFString>(c.cast())).collect();
            let (bundle, class) = (bundle?, classes.into_iter().next()??);
            let bundle = NSBundle::bundleWithURL(&*CFRetained::as_ptr(&bundle).as_ptr().cast::<NSURL>())?;
            let class = bundle.classNamed(&*CFRetained::as_ptr(&class).as_ptr().cast::<NSString>())?;
            let factory: Option<Retained<AnyObject>> = msg_send![class, new];
            let factory = factory?;
            let make = sel!(uiViewForAudioUnit:withSize:);
            if !factory.class().responds_to(make) {
                return None;
            }
            // Sent by hand, as msg_send! checks types by name in debug builds, and units built with
            // older SDKs have another name for an AudioUnit.
            let send: unsafe extern "C-unwind" fn(*const AnyObject, Sel, AudioUnit, NSSize) -> *mut NSView = std::mem::transmute(objc2::ffi::objc_msgSend as unsafe extern "C-unwind" fn());
            Retained::retain_autoreleased(send(&*factory, make, unit, NSSize::new(640.0, 480.0)))
        }
    }

    /// The view macOS makes of a unit's parameters.
    fn generic_view(&self) -> Option<Retained<NSView>> {
        unsafe {
            // Loaded only for this, as few units need it.
            let kit = NSBundle::bundleWithPath(&NSString::from_str("/System/Library/Frameworks/CoreAudioKit.framework"))?;
            kit.load();
            let class = kit.classNamed(&NSString::from_str("AUGenericView"))?;
            let new: Allocated<NSView> = msg_send![class, alloc];
            msg_send![new, initWithAudioUnit: self.inner.unit]
        }
    }

    /// Asks a unit in another process for its view, which comes later.
    fn request_view(&self) -> Option<Receiver<Arrived>> {
        let (tx, rx) = channel();
        let block = RcBlock::new(move |controller: *mut NSViewController| {
            let _ = tx.send(Arrived(unsafe { Retained::retain(controller) }));
        });
        let block: &DynBlock<dyn Fn(*mut NSViewController)> = &block;
        unsafe { set(self.inner.unit, kAudioUnitProperty_RequestViewController, kAudioUnitScope_Global, 0, &block) }.then_some(rx)
    }
}

/// The number of the preset the unit says it is on: a factory one's, or below zero for another.
unsafe fn present_preset(unit: AudioUnit) -> Option<i32> {
    let preset = unsafe { get::<AUPreset>(unit, kAudioUnitProperty_PresentPreset, kAudioUnitScope_Global, 0) }?;
    // Its name is to be let go of.
    drop(NonNull::new(preset.presetName.cast_mut()).map(|name| unsafe { CFRetained::from_raw(name) }));
    Some(preset.presetNumber)
}

/// The unit's parameters for everything it does, in its order.
unsafe fn parameter_ids(unit: AudioUnit) -> Vec<u32> {
    let mut ids = vec![0u32; unsafe { property_size(unit, kAudioUnitProperty_ParameterList) }.unwrap_or(0) / 4];
    let mut size = (ids.len() * 4) as u32;
    if ids.is_empty() || unsafe { AudioUnitGetProperty(unit, kAudioUnitProperty_ParameterList, kAudioUnitScope_Global, 0, NonNull::from(&mut ids[..]).cast(), NonNull::from(&mut size)) } != 0 {
        return Vec::new();
    }
    ids.truncate(size as usize / 4);
    ids
}

/// Hears what the unit does to its parameters, and what of it changed, on the listener's queue.
fn listener(heard: Arc<Mutex<Heard>>, waker: Waker) -> RcBlock<events::Listener> {
    RcBlock::new(move |_object: *mut c_void, event: *const c_void, _time: u64, value: f32| {
        let event = unsafe { *event.cast::<events::Event>() };
        let mut heard = heard.lock().unwrap();
        let touch = match event.kind {
            AudioUnitEventType::PropertyChange => {
                let latency = unsafe { event.subject.property }.mPropertyID == kAudioUnitProperty_Latency;
                heard.events.push(if latency { PluginEvent::Restart } else { PluginEvent::Rescan });
                None
            }
            kind => {
                let id = unsafe { event.subject.parameter }.mParameterID;
                match kind {
                    AudioUnitEventType::BeginParameterChangeGesture => Some(Touch::Begin(id)),
                    AudioUnitEventType::EndParameterChangeGesture => Some(Touch::End(id)),
                    _ => {
                        heard.events.push(PluginEvent::Value { id, plain: value as f64 });
                        Some(Touch::Value(id, value as f64))
                    }
                }
            }
        };
        if let (Some(touch), Some(touches)) = (touch, &mut heard.touches) {
            let _ = touches.push(touch);
        }
        drop(heard);
        waker();
    })
}

impl Instance for AuInstance {
    fn params(&mut self) -> Vec<ParamInfo> {
        let unit = self.inner.unit;
        let mut out = Vec::new();
        for &id in &self.params {
            unsafe {
                let Some(info) = get::<AudioUnitParameterInfo>(unit, kAudioUnitProperty_ParameterInfo, kAudioUnitScope_Global, id) else { continue };
                // Its name, to be let go of only if it says so, for older units.
                let given = info.flags.contains(AudioUnitParameterOptions::Flag_HasCFNameString).then_some(info.cfNameString).filter(|n| !n.is_null());
                let name = match given {
                    Some(name) if info.flags.contains(AudioUnitParameterOptions::Flag_CFNameRelease) => owned(name).map(|n| n.to_string()),
                    Some(name) => Some((*name).to_string()),
                    None => None,
                };
                let name = name.unwrap_or_else(|| {
                    let bytes: Vec<u8> = info.name.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
                    String::from_utf8_lossy(&bytes).into_owned()
                });
                if !info.flags.contains(AudioUnitParameterOptions::Flag_IsWritable) || info.flags.contains(AudioUnitParameterOptions::Flag_MeterReadOnly) {
                    continue;
                }
                let mut value = info.defaultValue;
                AudioUnitGetParameter(unit, id, kAudioUnitScope_Global, 0, NonNull::from(&mut value));
                out.push(ParamInfo { id, name, min: info.minValue as f64, max: info.maxValue as f64, default: info.defaultValue as f64, value: value as f64 });
            }
        }
        out
    }

    fn processor(&mut self, sample_rate: f32, param_ids: Vec<u32>, send_initial: bool) -> Option<Box<dyn PluginProcessor>> {
        self.inner.deactivate();
        self.sample_rate = sample_rate as f64;
        if !self.activate(self.sample_rate) {
            return None;
        }
        self.inner.active.store(true, Ordering::Release);
        let (tx, touches) = rtrb::RingBuffer::new(4096);
        self.heard.lock().unwrap().touches = Some(tx);
        Some(Box::new(AuProcessor {
            inner: self.inner.clone(),
            instrument: self.instrument,
            midi: self.midi,
            notes: NoteTracker::default(),
            params: ParamTracker::new(param_ids, send_initial),
            touches,
            hold: (sample_rate / 4.0) as u64,
            controls: [[0; 3]; 128],
            control_count: 0,
            output: Port::new(2),
            channels: unsafe { get::<AudioStreamBasicDescription>(self.inner.unit, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Output, 0) }.map_or(2, |f| f.mChannelsPerFrame.clamp(1, 2)),
            time: 0.0,
        }))
    }

    fn latency(&mut self) -> u32 {
        let seconds: f64 = unsafe { get(self.inner.unit, kAudioUnitProperty_Latency, kAudioUnitScope_Global, 0) }.unwrap_or(0.0);
        (seconds * self.sample_rate).round().max(0.0) as u32
    }

    fn tail(&mut self) -> f64 {
        unsafe { get(self.inner.unit, kAudioUnitProperty_TailTime, kAudioUnitScope_Global, 0) }.unwrap_or(0.0)
    }

    /// The property list a unit gives for its state, as one file has it: binary.
    fn save_state(&mut self) -> Option<Vec<u8>> {
        unsafe {
            let info = owned(get::<*const CFPropertyList>(self.inner.unit, kAudioUnitProperty_ClassInfo, kAudioUnitScope_Global, 0)?)?;
            Some(CFPropertyListCreateData(None, Some(&info), CFPropertyListFormat::BinaryFormat_v1_0, 0, ptr::null_mut())?.to_vec())
        }
    }

    fn load_state(&mut self, data: &[u8]) -> bool {
        unsafe {
            let Some(info) = CFPropertyListCreateWithData(None, Some(&CFData::from_bytes(data)), 0, ptr::null_mut(), ptr::null_mut()) else { return false };
            if !set(self.inner.unit, kAudioUnitProperty_ClassInfo, kAudioUnitScope_Global, 0, &CFRetained::as_ptr(&info)) {
                return false;
            }
        }
        self.show_again();
        true
    }

    fn offers(&mut self) -> Vec<Offered> {
        unsafe {
            let Some(list) = get::<*const CFArray>(self.inner.unit, kAudioUnitProperty_FactoryPresets, kAudioUnitScope_Global, 0).and_then(|list| owned(list)) else { return Vec::new() };
            let presets = (0..list.count()).filter_map(|i| list.value_at_index(i).cast::<AUPreset>().as_ref());
            presets
                .filter_map(|p| Some(Offered { name: p.presetName.as_ref()?.to_string().trim().to_string(), group: String::new(), about: String::new(), origin: Origin::Factory(p.presetNumber) }))
                .filter(|p| !p.name.is_empty())
                .collect()
        }
    }

    fn load_offered(&mut self, preset: &Origin) -> Result<(), String> {
        let &Origin::Factory(number) = preset else { return Err("Not a preset of an Audio Unit".into()) };
        // A unit goes by the number.
        let name = CFString::from_str("");
        let preset = AUPreset { presetNumber: number, presetName: CFRetained::as_ptr(&name).as_ptr() };
        if !unsafe { set(self.inner.unit, kAudioUnitProperty_PresentPreset, kAudioUnitScope_Global, 0, &preset) } {
            return Err("The Audio Unit didn't take the preset".into());
        }
        self.show_again();
        Ok(())
    }

    /// Every unit has one: macOS makes one for those that don't.
    fn has_editor(&mut self) -> bool {
        true
    }

    fn open_editor(&mut self, desktop: &Desktop, title: &str) -> Result<Editor, String> {
        let coming = if self.apart { self.request_view() } else { None };
        let view = if coming.is_none() { Some(self.cocoa_view().or_else(|| self.generic_view()).ok_or("The Audio Unit has no editor")?) } else { None };
        let sizable = NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;
        // What a view still to come can do isn't known yet; one that keeps its size keeps the
        // window's too (see `editor_resized`).
        let resizable = view.as_ref().is_none_or(|v| v.autoresizingMask().intersects(sizable));
        let size = view.as_ref().map_or((480, 320), |v| view_size(v));
        let window = desktop.create(title, size.0.max(64), size.1.max(64), resizable)?;
        let parent = unsafe { Retained::retain(window::vst3_parent(window).cast::<NSView>()) }.ok_or("The window has no content view")?;
        self.view = Some(View { parent, view: None, controller: None, coming, size });
        if let Some(view) = view {
            self.attach(view, None);
        }
        Ok(Editor { window, resizable })
    }

    fn close_editor(&mut self) {
        if let Some(View { view: Some(view), .. }) = self.view.take() {
            view.removeFromSuperview();
        }
    }

    fn editor_resized(&mut self, width: u32, height: u32) -> Option<(u32, u32)> {
        let shown = self.view.as_mut()?;
        let view = shown.view.as_ref()?;
        view.setFrameSize(NSSize::new(width as f64, height as f64));
        shown.size = view_size(view);
        Some(shown.size)
    }

    fn take_resize(&mut self) -> Option<(u32, u32)> {
        let shown = self.view.as_mut()?;
        let size = view_size(shown.view.as_ref()?);
        (size != shown.size && size.0 > 0 && size.1 > 0).then(|| {
            shown.size = size;
            size
        })
    }

    fn idle(&mut self, events: &mut Vec<PluginEvent>) -> Option<Duration> {
        events.append(&mut self.heard.lock().unwrap().events);
        // Some say so with every change of theirs, so only another is one picked.
        if events.iter().any(|e| matches!(e, PluginEvent::Rescan)) {
            let present = unsafe { present_preset(self.inner.unit) };
            if present != self.present {
                self.present = present;
                events.extend(present.filter(|number| *number >= 0).map(|number| PluginEvent::Preset(Some(Origin::Factory(number)))));
            }
        }
        let shown = self.view.as_mut()?;
        if let Some(Ok(Arrived(controller))) = shown.coming.as_ref().map(|c| c.try_recv()) {
            shown.coming = None;
            // One without a view of its own can answer with an empty one, a point in size.
            let seen = |size: NSSize| size.width > 1.0 && size.height > 1.0;
            let given = controller.map(|c| (c.view(), c)).filter(|(view, c)| seen(view.frame().size) || seen(c.preferredContentSize())).map(|(view, c)| (view, Some(c)));
            if let Some((view, controller)) = given.or_else(|| self.generic_view().map(|view| (view, None))) {
                self.attach(view, controller);
            }
        }
        Some(EDITOR_POLL)
    }

    fn set_param(&mut self, id: u32, plain: f64) {
        // While it plays, the processor sets them, each on its slice.
        if !self.inner.active.load(Ordering::Acquire) {
            self.inner.set_param(id, plain as f32);
        }
    }
}

fn view_size(view: &NSView) -> (u32, u32) {
    let size = view.frame().size;
    (size.width.round().max(0.0) as u32, size.height.round().max(0.0) as u32)
}

impl Drop for AuInstance {
    fn drop(&mut self) {
        self.close_editor();
    }
}

/// A note starting or stopping, and on which of a slice's samples.
#[derive(Clone, Copy, Debug, PartialEq)]
struct NoteEvent {
    at: u32,
    on: bool,
    pitch: u8,
    velocity: f32,
    channel: u8,
}

/// The most a slice can have: every key let go of, 128 notes each cutting off another, and all of
/// those ending.
const MOST_EVENTS: usize = 512;

impl NoteTracker {
    /// The slice's note starts and stops on the samples they fall on, in that order, stops first
    /// where they share one. Says how many of `out` they fill.
    fn timed(&mut self, ctx: &Context, notes: &[NoteOn], out: &mut [NoteEvent; MOST_EVENTS]) -> usize {
        let last = ctx.len.saturating_sub(1) as u32;
        let at = |beat: f64| if ctx.beats_per_sample > 0.0 { ((beat - ctx.beat) / ctx.beats_per_sample).round().clamp(0.0, last as f64) as u32 } else { 0 };
        let end_of_slice = ctx.beat + ctx.len as f64 * ctx.beats_per_sample;
        let mut count = 0;
        let mut push = |e: NoteEvent| {
            if count < out.len() {
                out[count] = e;
                count += 1;
            }
        };
        let off = |at: u32, pitch: usize, channel: u8| NoteEvent { at, on: false, pitch: pitch as u8, velocity: 0.0, channel };
        // Where in this slice each key was struck, if it was: it can stop only after that.
        let mut struck = [None::<u32>; 128];
        let release = std::mem::take(&mut self.release);
        let timed = std::mem::take(&mut self.release_timed);
        for p in 0..128 {
            if self.on[p] && (release || (timed && self.end[p].is_finite())) {
                self.on[p] = false;
                push(off(0, p, self.channel[p]));
            }
        }
        for n in notes.iter().take(128) {
            let p = n.pitch as usize & 127;
            if n.is_off() {
                // Ended below, with the others.
                if self.on[p] && n.ends(self.end[p]) {
                    self.end[p] = n.beat;
                }
                continue;
            }
            let start = at(n.beat);
            // Struck again while it sounds, it plays on for as long as the longer of the two.
            let sounding = if self.on[p] { self.end[p] } else { f64::NEG_INFINITY };
            if self.on[p] {
                if struck[p].is_some_and(|s| s >= start) {
                    self.end[p] = self.end[p].max(n.end);
                    continue;
                }
                push(off(start.min(at(self.end[p])).max(struck[p].map_or(0, |s| s + 1)), p, self.channel[p]));
            }
            self.on[p] = true;
            self.end[p] = n.end.max(sounding);
            self.channel[p] = n.channel;
            struck[p] = Some(start);
            push(NoteEvent { at: start, on: true, pitch: p as u8, velocity: n.velocity, channel: n.channel });
        }
        for (p, struck) in struck.iter().enumerate() {
            if !self.on[p] || !(self.end[p] <= ctx.beat || self.end[p] < end_of_slice) {
                continue;
            }
            let stop = at(self.end[p]).max(struck.map_or(0, |s| s + 1));
            // One struck on the slice's last sample stops in the next.
            if stop <= last {
                self.on[p] = false;
                push(off(stop, p, self.channel[p]));
            }
        }
        out[..count].sort_unstable_by_key(|e| (e.at, e.on));
        count
    }
}

/// Two buffers, one for each channel, as an `AudioBufferList` has them.
#[repr(C)]
struct Buffers {
    count: u32,
    buffers: [AudioBuffer; 2],
}

struct AuProcessor {
    inner: Arc<Inner>,
    instrument: bool,
    midi: bool,
    notes: NoteTracker,
    params: ParamTracker,
    touches: rtrb::Consumer<Touch>,
    /// How long, in samples, a parameter the unit moved itself isn't sent back to it.
    hold: u64,
    controls: [[u8; 3]; 128],
    control_count: usize,
    output: Port,
    /// How many channels the unit's output has.
    channels: u32,
    /// The samples rendered so far, which is what the unit is told the time is: it takes a time
    /// it had before for the slice it had then.
    time: f64,
}

unsafe impl Send for AuProcessor {}

impl PluginProcessor for AuProcessor {
    fn process(&mut self, ctx: &Context, notes: &[NoteOn], params: &[f32], buf: &mut Block, key: Option<&Block>) {
        let inner = &self.inner;
        let unit = inner.unit;
        while let Ok(touch) = self.touches.pop() {
            match touch {
                Touch::Value(id, value) => self.params.plugin_set(id, value, ctx.frame + self.hold),
                Touch::Begin(id) => self.params.plugin_hold(id, u64::MAX),
                Touch::End(id) => self.params.plugin_hold(id, ctx.frame + self.hold),
            }
        }
        self.params.changes(params, ctx.frame, |id, value| inner.set_param(id, value as f32));
        if self.midi {
            let send = |status: u8, a: u8, b: u8, at: u32| unsafe {
                MusicDeviceMIDIEvent(unit, status as u32, a as u32, b as u32, at);
            };
            // A note's bend and pressure go ahead of it, as MPE has them.
            for m in &self.controls[..self.control_count] {
                send(m[0], m[1], m[2], 0);
            }
            let mut events = [NoteEvent { at: 0, on: false, pitch: 0, velocity: 0.0, channel: 0 }; MOST_EVENTS];
            let count = self.notes.timed(ctx, notes, &mut events);
            for e in &events[..count] {
                let velocity = if e.on { (e.velocity * 127.0).round().clamp(1.0, 127.0) as u8 } else { 0 };
                send(if e.on { 0x90 } else { 0x80 } | e.channel & 15, e.pitch, velocity, e.at);
            }
        }
        self.control_count = 0;

        let feed = &inner.feed;
        feed.transport.follow(ctx);
        feed.start.store(self.time.to_bits(), Ordering::Relaxed);
        {
            let inputs = unsafe { &mut *feed.inputs.get() };
            if self.instrument {
                // An instrument has nothing before it to take: its input is a sidechain.
                match key {
                    Some(key) => super::fill_inputs(inputs, key, None, ctx.len),
                    None => inputs.iter_mut().for_each(|p| p.channels.iter_mut().for_each(|c| c.fill(0.0))),
                }
            } else {
                super::fill_inputs(inputs, buf, key, ctx.len);
            }
        }
        let bytes = (ctx.len * 4) as u32;
        let buffer = |c: usize, data: *mut f32| AudioBuffer { mNumberChannels: 1, mDataByteSize: if (c as u32) < self.channels { bytes } else { 0 }, mData: data.cast() };
        let own = [self.output.channels[0].as_mut_ptr(), self.output.channels[1].as_mut_ptr()];
        let mut list = Buffers { count: self.channels, buffers: [buffer(0, own[0]), buffer(1, own[1])] };
        let mut stamp: AudioTimeStamp = unsafe { std::mem::zeroed() };
        stamp.mSampleTime = self.time;
        stamp.mHostTime = unsafe { mach_absolute_time() };
        stamp.mFlags = AudioTimeStampFlags::SampleHostTimeValid;
        let mut flags = AudioUnitRenderActionFlags(0);
        let status = unsafe { AudioUnitRender(unit, &mut flags, NonNull::from(&mut stamp), 0, ctx.len as u32, NonNull::from(&mut list).cast()) };
        self.time += ctx.len as f64;
        if status != 0 {
            return;
        }
        // A unit can answer with buffers of its own.
        let channels = self.channels as usize;
        for (b, own) in list.buffers.iter().zip(own).take(channels) {
            let given = b.mData.cast::<f32>();
            if !given.is_null() && given != own {
                unsafe { ptr::copy_nonoverlapping(given, own, ctx.len) };
            }
        }
        if channels == 1 {
            let [left, right] = &mut self.output.channels[..] else { return };
            right.copy_from_slice(left);
        }
        super::take_outputs(std::slice::from_ref(&self.output), self.instrument, buf, ctx.len);
    }

    fn release_all(&mut self) {
        self.notes.release_all();
    }

    fn release_timed(&mut self) {
        self.notes.release_timed();
    }

    fn midi(&mut self, message: [u8; 3]) {
        if self.control_count < self.controls.len() {
            self.controls[self.control_count] = message;
            self.control_count += 1;
        }
    }

    /// Nothing to do: a unit isn't told that it won't be rendered for a while.
    fn stop(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(beat: f64, beats_per_sample: f64) -> Context {
        Context { sample_rate: 48000.0, beat, position: beat, beats_per_sample, len: SLICE, tempo: 120.0, playing: true, frame: 0, scale: 0, swing: Default::default(), oversample: 1, behind: 0.0 }
    }

    fn slice(notes: &mut NoteTracker, ctx: &Context, on: &[NoteOn]) -> Vec<(u32, bool, u8)> {
        let mut out = [NoteEvent { at: 0, on: false, pitch: 0, velocity: 0.0, channel: 0 }; MOST_EVENTS];
        let count = notes.timed(ctx, on, &mut out);
        out[..count].iter().map(|e| (e.at, e.on, e.pitch)).collect()
    }

    #[test]
    fn ids_are_told_apart_by_place_as_codes_have_spaces() {
        let d = parse_id("aumu dls  appl").unwrap();
        assert_eq!((d.componentType, d.componentSubType, d.componentManufacturer), (kAudioUnitType_MusicDevice, u32::from_be_bytes(*b"dls "), u32::from_be_bytes(*b"appl")));
        assert_eq!(id_of(&d).unwrap(), "aumu dls  appl");
        assert!(["", "aumu dls appl", "aumu dls  applé", "/x/y.component"].iter().all(|id| parse_id(id).is_none()));
        assert_eq!(code_text(3), None);
    }

    #[test]
    fn notes_start_and_stop_on_their_samples() {
        // A beat a sample, so beats are samples here.
        let note = |pitch, beat: f64, end: f64| NoteOn { pitch, velocity: 0.8, beat, end, channel: 0 };
        let len = SLICE as f64;
        let mut notes = NoteTracker::default();
        let first = [note(60, 10.0, 40.0), note(61, 5.0, len + 3.0), note(62, len - 1.0, len - 1.0)];
        assert_eq!(slice(&mut notes, &context(0.0, 1.0), &first), [(5, true, 61), (10, true, 60), (40, false, 60), (SLICE as u32 - 1, true, 62)]);
        // The one struck on the last sample stops in the next slice, at once.
        assert_eq!(slice(&mut notes, &context(len, 1.0), &[]), [(0, false, 62), (3, false, 61)]);

        // One key again before it ended, and right as it ends: a stop, then the start, which holds.
        assert_eq!(slice(&mut notes, &context(0.0, 1.0), &[note(60, 0.0, 50.0), note(60, 20.0, 500.0)]), [(0, true, 60), (20, false, 60), (20, true, 60)]);
        assert_eq!(slice(&mut notes, &context(len, 1.0), &[]), []);
        // Struck again for less than it had left, it plays on to its end.
        assert_eq!(slice(&mut notes, &context(0.0, 1.0), &[note(63, 0.0, 50.0), note(63, 20.0, 30.0)]), [(0, true, 63), (20, false, 63), (20, true, 63), (50, false, 63)]);

        // Live notes have no time: they start and stop at once, even both in one slice.
        notes.release_all();
        assert_eq!(slice(&mut notes, &context(0.0, 0.0), &[NoteOn::held(70, 1.0)]), [(0, false, 60), (0, true, 70)]);
        assert_eq!(slice(&mut notes, &context(0.0, 0.0), &[]), []);
        notes.release_timed();
        assert_eq!(slice(&mut notes, &context(0.0, 0.0), &[NoteOn::off(70), NoteOn::held(71, 1.0), NoteOn::off(71)]), [(0, false, 70), (0, true, 71), (1, false, 71)]);
    }

    #[test]
    fn a_unit_is_told_where_the_song_is() {
        let feed = Feed::default();
        let data = ptr::from_ref(&feed).cast_mut().cast();
        let (mut beat, mut tempo, mut downbeat, mut sample) = (0.0, 0.0, 0.0, 0.0);
        let (mut to_beat, mut playing, mut changed) = (0, 0, 0);
        let step = 1.0 / 1000.0;
        let mut ask = |position: f64, running: bool| unsafe {
            feed.transport.follow(&Context { playing: running, ..context(position, step) });
            beat_and_tempo(data, &mut beat, &mut tempo);
            musical_time(data, &mut to_beat, ptr::null_mut(), ptr::null_mut(), &mut downbeat);
            transport_state(data, &mut playing, &mut changed, &mut sample, ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
            (beat, tempo, to_beat, downbeat, sample, playing, changed)
        };
        assert_eq!(ask(5.75, true), (5.75, 120.0, 250, 4.0, 5750.0, 1, 1));
        let next = 5.75 + SLICE as f64 * step;
        assert_eq!(ask(next, true).6, 0, "it went on");
        assert_eq!(ask(next + 20.0 * step, true).6, 0, "it went on from a short slice");
        assert_eq!(ask(1.0, true).6, 1, "it jumped back");
        assert_eq!(ask(1.0 + SLICE as f64 * step, false).6, 1, "it stopped");
    }

    #[test]
    fn what_is_done_in_its_editor_reaches_mms_and_isnt_undone() {
        let (component, description) = component("aufx lpas appl").unwrap();
        let mut unit = AuInstance::new(create(component, false).unwrap(), &description, Arc::new(|| {})).expect("load");
        let cutoff = unit.params()[0].id;
        let mut processor = unit.processor(48000.0, vec![cutoff], false).expect("activate");
        let mut play = |value: f32| processor.process(&context(0.0, 0.0), &[], &[value], &mut Block::default(), None);
        play(6900.0);
        // As an editor does it, saying nothing of who it is.
        let mut parameter = unit.inner.parameter(cutoff);
        unsafe { AUParameterSet(ptr::null_mut(), ptr::null_mut(), NonNull::from(&mut parameter), 800.0, 0) };
        let mut told = Vec::new();
        let start = Instant::now();
        while told.is_empty() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
            unit.idle(&mut told);
            // Of itself, a new one says that it is in a preset.
            told.retain(|e| matches!(e, PluginEvent::Value { .. }));
        }
        assert!(matches!(told[..], [PluginEvent::Value { id, plain }] if id == cutoff && (plain - 800.0).abs() < 0.1), "{told:?}");
        // The project's value comes round later; until then the old one leaves the unit's alone.
        play(6900.0);
        assert!((unit.params()[0].value - 800.0).abs() < 0.1);
    }

    /// A unit in a process of the system's, as version 3 units always are.
    #[test]
    fn a_unit_runs_in_a_process_of_the_systems() {
        let (component, description) = component("aufx lpas appl").unwrap();
        let mut unit = AuInstance::new(create(component, true).unwrap(), &description, Arc::new(|| {})).expect("load");
        assert!(unit.apart);
        let cutoff = unit.params()[0].clone();
        unit.set_param(cutoff.id, 500.0);
        let state = unit.save_state().expect("state");
        unit.set_param(cutoff.id, 900.0);
        assert!(unit.load_state(&state));
        assert!((unit.params()[0].value - 500.0).abs() < 1.0, "{}", unit.params()[0].value);
        let mut processor = unit.processor(48000.0, vec![cutoff.id], false).expect("activate");
        let mut left = 0f32;
        for _ in 0..50 {
            let mut block = Block::default();
            (0..SLICE).for_each(|s| block.l[s] = if s % 2 == 0 { 0.5 } else { -0.5 });
            processor.process(&context(0.0, 1e-5), &[], &[500.0], &mut block, None);
            left = block.l.iter().fold(0.0, |a, x| a.max(x.abs()));
        }
        assert!(left < 0.05, "24 kHz came through a 500 Hz lowpass at {left}");
    }
}
