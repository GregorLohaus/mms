use std::cell::{Cell, UnsafeCell};
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_void};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vst3::Steinberg::Linux::{
    IEventHandler, IEventHandlerTrait, IRunLoop, IRunLoopTrait, ITimerHandler, ITimerHandlerTrait,
};
use vst3::Steinberg::Vst::BusDirections_::{kInput, kOutput};
use vst3::Steinberg::Vst::Event_::EventTypes_::{kNoteExpressionValueEvent, kNoteOffEvent, kNoteOnEvent, kPolyPressureEvent};
use vst3::Steinberg::Vst::NoteExpressionTypeIDs_::{kBrightnessTypeID, kPanTypeID, kTuningTypeID};
use vst3::Steinberg::Vst::MediaTypes_::{kAudio, kEvent};
use vst3::Steinberg::Vst::ParameterInfo_::ParameterFlags_::{kCanAutomate, kIsHidden, kIsProgramChange, kIsReadOnly};
use vst3::Steinberg::Vst::ProcessContext_::StatesAndFlags_::{
    kPlaying, kProjectTimeMusicValid, kTempoValid, kTimeSigValid,
};
use vst3::Steinberg::Vst::ProcessModes_::kRealtime;
use vst3::Steinberg::Vst::RestartFlags_::{kIoChanged, kLatencyChanged, kParamValuesChanged, kReloadComponent};
use vst3::Steinberg::Vst::SymbolicSampleSizes_::kSample32;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef, ComWrapper, Interface};

use super::offered::{Offered, Origin};
use super::window::{self, Desktop};
use super::{Editor, Instance, NoteTracker, ParamInfo, ParamTracker, PluginEvent, PluginInfo, Port, Waker};
use crate::audio::dsp::{Block, Context, Expression, ExpressionBuffer, ExpressionKind, NoteOn, PluginProcessor, SLICE};
use crate::model::PluginFormat;

fn ascii(buf: &[c_char]) -> String {
    let bytes: Vec<u8> = buf.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn utf16(buf: &[TChar]) -> String {
    let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

fn write_utf16(src: &str, dst: &mut [TChar]) {
    let mut n = 0;
    for (d, s) in dst.iter_mut().zip(src.encode_utf16()) {
        *d = s;
        n += 1;
    }
    if let Some(end) = dst.get_mut(n.min(dst.len().saturating_sub(1))) {
        *end = 0;
    }
}

fn tuid_hex(id: &TUID) -> String {
    id.iter().map(|b| format!("{:02X}", *b as u8)).collect()
}

fn parse_tuid(hex: &str) -> Option<TUID> {
    if hex.len() != 32 {
        return None;
    }
    let mut out: TUID = [0; 16];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()? as c_char;
    }
    Some(out)
}

/// A class id between how it is kept and how it is written as text, either way: Windows keeps its first
/// three fields the other way round.
fn turned(mut id: TUID) -> TUID {
    if cfg!(windows) {
        id[..4].reverse();
        id[4..6].reverse();
        id[6..8].reverse();
    }
    id
}

/// The class id a preset file is for, which it has as text.
fn preset_class(header: &[u8]) -> Option<String> {
    if header.get(..4)? != b"VST3" {
        return None;
    }
    let id = parse_tuid(std::str::from_utf8(header.get(8..40)?).ok()?)?;
    Some(tuid_hex(&turned(id)))
}

/// Which plugin the `.vstpreset` at `path` is for.
pub fn preset_owner(path: &Path) -> Option<String> {
    let mut header = [0; 40];
    std::fs::File::open(path).ok()?.read_exact(&mut header).ok()?;
    preset_class(&header)
}

/// What a `.vstpreset` for the plugin `id` has, as `save_state` gives it: the file ends in a list
/// of its parts, among them the states of the component and of the controller.
pub fn state_of_preset(bytes: &[u8], id: &str) -> Result<Vec<u8>, String> {
    let owner = preset_class(bytes).ok_or("Not a VST3 preset")?;
    if owner != id {
        return Err("The preset is for another plugin".into());
    }
    let number = |at: usize| bytes.get(at..at.checked_add(8)?).and_then(|b| usize::try_from(i64::from_le_bytes(b.try_into().ok()?)).ok());
    let part = |wanted: &[u8]| {
        let list = number(40)?;
        let count = u32::from_le_bytes(bytes.get(list.checked_add(4)?..list.checked_add(8)?)?.try_into().ok()?) as usize;
        let mut entries = bytes.get(list..)?.strip_prefix(b"List")?.get(4..)?.chunks_exact(20).take(count);
        entries.position(|e| &e[..4] == wanted).and_then(|i| {
            let at = list + 8 + i * 20;
            let start = number(at + 4)?;
            bytes.get(start..start.checked_add(number(at + 12)?)?)
        })
    };
    Ok(joined(part(b"Comp").ok_or("The preset is damaged")?, part(b"Cont").unwrap_or_default()))
}

/// The states of the component and of the controller in one, each after how long it is.
fn joined(component: &[u8], controller: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(component.len() + controller.len() + 16);
    for part in [component, controller] {
        out.extend_from_slice(&(part.len() as u64).to_le_bytes());
        out.extend_from_slice(part);
    }
    out
}

fn guid(id: &TUID) -> [u8; 16] {
    id.map(|b| b as u8)
}

struct Module {
    factory: Option<ComPtr<IPluginFactory>>,
    exit: Option<unsafe extern "C" fn() -> bool>,
    _lib: libloading::Library,
    _bundle: Bundle,
}

/// The CFBundleRef macOS plugins receive in bundleEntry to find their resources; null elsewhere.
struct Bundle(*mut c_void);

unsafe impl Send for Bundle {}
unsafe impl Sync for Bundle {}

#[cfg(target_os = "macos")]
mod core_foundation {
    use std::ffi::c_void;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        pub fn CFURLCreateFromFileSystemRepresentation(allocator: *const c_void, buffer: *const u8, length: isize, is_directory: u8) -> *const c_void;
        pub fn CFBundleCreate(allocator: *const c_void, url: *const c_void) -> *mut c_void;
        pub fn CFRelease(cf: *const c_void);
    }
}

impl Bundle {
    #[cfg(target_os = "macos")]
    fn open(path: &Path) -> Self {
        use std::os::unix::ffi::OsStrExt;
        if !path.is_dir() {
            return Self(ptr::null_mut());
        }
        let bytes = path.as_os_str().as_bytes();
        unsafe {
            let url = core_foundation::CFURLCreateFromFileSystemRepresentation(ptr::null(), bytes.as_ptr(), bytes.len() as isize, 1);
            if url.is_null() {
                return Self(ptr::null_mut());
            }
            let bundle = core_foundation::CFBundleCreate(ptr::null(), url);
            core_foundation::CFRelease(url);
            Self(bundle)
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn open(_path: &Path) -> Self {
        Self(ptr::null_mut())
    }
}

impl Drop for Bundle {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        if !self.0.is_null() {
            unsafe { core_foundation::CFRelease(self.0) };
        }
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        self.factory = None;
        unsafe {
            if let Some(exit) = self.exit {
                exit();
            }
        }
    }
}

fn binary_path(path: &Path) -> PathBuf {
    if !path.is_dir() {
        return path.to_path_buf();
    }
    let stem = path.file_stem().map(|s| s.to_os_string()).unwrap_or_default();
    let arch = std::env::consts::ARCH;
    let (folder, extension) = if cfg!(windows) {
        (format!("{arch}-win"), "vst3")
    } else if cfg!(target_os = "macos") {
        ("MacOS".to_string(), "")
    } else {
        (format!("{arch}-linux"), "so")
    };
    let mut bin = path.join("Contents").join(folder).join(stem);
    if !extension.is_empty() {
        bin.set_extension(extension);
    }
    bin
}

#[cfg(windows)]
const ENTRY: (&[u8], &[u8]) = (b"InitDll\0", b"ExitDll\0");
#[cfg(target_os = "macos")]
const ENTRY: (&[u8], &[u8]) = (b"bundleEntry\0", b"bundleExit\0");
#[cfg(not(any(windows, target_os = "macos")))]
const ENTRY: (&[u8], &[u8]) = (b"ModuleEntry\0", b"ModuleExit\0");

fn load_module(path: &Path) -> Result<Module, String> {
    unsafe {
        let lib = super::open_library(&binary_path(path))?;
        let bundle = Bundle::open(path);
        let entered = if cfg!(windows) {
            lib.get::<unsafe extern "C" fn() -> bool>(ENTRY.0).map(|f| f()).unwrap_or(true)
        } else {
            lib.get::<unsafe extern "C" fn(*mut c_void) -> bool>(ENTRY.0).map(|f| f(bundle.0)).unwrap_or(true)
        };
        if !entered {
            return Err("Module entry failed".into());
        }
        let exit = lib
            .get::<unsafe extern "C" fn() -> bool>(ENTRY.1)
            .ok()
            .map(|f| *f);
        let get = lib
            .get::<unsafe extern "C" fn() -> *mut IPluginFactory>(b"GetPluginFactory\0")
            .map_err(|e| e.to_string())?;
        let factory = ComPtr::from_raw(get()).ok_or("GetPluginFactory returned null")?;
        Ok(Module {
            factory: Some(factory),
            exit,
            _lib: lib,
            _bundle: bundle,
        })
    }
}

const AUDIO_CLASS: &str = "Audio Module Class";

pub fn scan(path: &Path) -> Result<Vec<PluginInfo>, String> {
    let module = load_module(path)?;
    let mut infos = Vec::new();
    unsafe {
        let f = module.factory.as_ref().ok_or("No factory")?;
        let mut factory_info: PFactoryInfo = std::mem::zeroed();
        f.getFactoryInfo(&mut factory_info);
        let factory_vendor = ascii(&factory_info.vendor);
        let f2 = f.cast::<IPluginFactory2>();
        for i in 0..f.countClasses() {
            let mut info: PClassInfo = std::mem::zeroed();
            if f.getClassInfo(i, &mut info) != kResultOk || ascii(&info.category) != AUDIO_CLASS {
                continue;
            }
            let mut vendor = factory_vendor.clone();
            let mut instrument = false;
            if let Some(f2) = &f2 {
                let mut info2: PClassInfo2 = std::mem::zeroed();
                if f2.getClassInfo2(i, &mut info2) == kResultOk {
                    instrument = ascii(&info2.subCategories).split('|').any(|c| c == "Instrument");
                    let v = ascii(&info2.vendor);
                    if !v.is_empty() {
                        vendor = v;
                    }
                }
            }
            infos.push(PluginInfo {
                format: PluginFormat::Vst3,
                id: tuid_hex(&info.cid),
                name: ascii(&info.name),
                vendor,
                path: path.to_path_buf(),
                instrument,
            });
        }
    }
    Ok(infos)
}

#[derive(Clone)]
enum Attr {
    Int(i64),
    Float(f64),
    String(Vec<TChar>),
    Binary(Vec<u8>),
}

#[derive(Default)]
struct AttributeList {
    values: Mutex<HashMap<String, Attr>>,
}

impl Class for AttributeList {
    type Interfaces = (IAttributeList,);
}

unsafe fn attr_key(id: IAttributeList_::AttrID) -> String {
    if id.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(id) }.to_string_lossy().into_owned()
}

impl IAttributeListTrait for AttributeList {
    unsafe fn setInt(&self, id: IAttributeList_::AttrID, value: int64) -> tresult {
        self.values.lock().unwrap().insert(unsafe { attr_key(id) }, Attr::Int(value));
        kResultOk
    }

    unsafe fn getInt(&self, id: IAttributeList_::AttrID, value: *mut int64) -> tresult {
        match self.values.lock().unwrap().get(&unsafe { attr_key(id) }) {
            Some(Attr::Int(v)) => {
                unsafe { *value = *v };
                kResultOk
            }
            _ => kResultFalse,
        }
    }

    unsafe fn setFloat(&self, id: IAttributeList_::AttrID, value: f64) -> tresult {
        self.values.lock().unwrap().insert(unsafe { attr_key(id) }, Attr::Float(value));
        kResultOk
    }

    unsafe fn getFloat(&self, id: IAttributeList_::AttrID, value: *mut f64) -> tresult {
        match self.values.lock().unwrap().get(&unsafe { attr_key(id) }) {
            Some(Attr::Float(v)) => {
                unsafe { *value = *v };
                kResultOk
            }
            _ => kResultFalse,
        }
    }

    unsafe fn setString(&self, id: IAttributeList_::AttrID, string: *const TChar) -> tresult {
        let mut v = Vec::new();
        let mut p = string;
        unsafe {
            while !p.is_null() && *p != 0 {
                v.push(*p);
                p = p.add(1);
            }
        }
        v.push(0);
        self.values.lock().unwrap().insert(unsafe { attr_key(id) }, Attr::String(v));
        kResultOk
    }

    unsafe fn getString(&self, id: IAttributeList_::AttrID, string: *mut TChar, size: uint32) -> tresult {
        match self.values.lock().unwrap().get(&unsafe { attr_key(id) }) {
            Some(Attr::String(v)) => {
                let n = v.len().min(size as usize / 2);
                unsafe { ptr::copy_nonoverlapping(v.as_ptr(), string, n) };
                if n > 0 {
                    unsafe { *string.add(n - 1) = 0 };
                }
                kResultOk
            }
            _ => kResultFalse,
        }
    }

    unsafe fn setBinary(&self, id: IAttributeList_::AttrID, data: *const c_void, size: uint32) -> tresult {
        let bytes = unsafe { std::slice::from_raw_parts(data as *const u8, size as usize) }.to_vec();
        self.values.lock().unwrap().insert(unsafe { attr_key(id) }, Attr::Binary(bytes));
        kResultOk
    }

    unsafe fn getBinary(&self, id: IAttributeList_::AttrID, data: *mut *const c_void, size: *mut uint32) -> tresult {
        match self.values.lock().unwrap().get(&unsafe { attr_key(id) }) {
            Some(Attr::Binary(v)) => {
                unsafe {
                    *data = v.as_ptr() as *const c_void;
                    *size = v.len() as uint32;
                }
                kResultOk
            }
            _ => kResultFalse,
        }
    }
}

struct Message {
    id: Mutex<Option<CString>>,
    attributes: ComWrapper<AttributeList>,
}

impl Class for Message {
    type Interfaces = (IMessage,);
}

impl IMessageTrait for Message {
    unsafe fn getMessageID(&self) -> FIDString {
        self.id.lock().unwrap().as_ref().map_or(ptr::null(), |s| s.as_ptr())
    }

    unsafe fn setMessageID(&self, id: FIDString) {
        *self.id.lock().unwrap() = (!id.is_null()).then(|| unsafe { CStr::from_ptr(id) }.to_owned());
    }

    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        self.attributes
            .as_com_ref::<IAttributeList>()
            .map_or(ptr::null_mut(), |r| r.as_ptr())
    }
}

struct HostApp;

impl Class for HostApp {
    type Interfaces = (IHostApplication,);
}

impl IHostApplicationTrait for HostApp {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        unsafe { write_utf16("mms", &mut *name) };
        kResultOk
    }

    unsafe fn createInstance(&self, cid: *mut TUID, iid: *mut TUID, obj: *mut *mut c_void) -> tresult {
        let (cid, iid) = unsafe { (guid(&*cid), guid(&*iid)) };
        let created = if cid == IMessage::IID && iid == IMessage::IID {
            ComWrapper::new(Message {
                id: Mutex::new(None),
                attributes: ComWrapper::new(AttributeList::default()),
            })
            .to_com_ptr::<IMessage>()
            .map(|p| p.into_raw() as *mut c_void)
        } else if cid == IAttributeList::IID && iid == IAttributeList::IID {
            ComWrapper::new(AttributeList::default())
                .to_com_ptr::<IAttributeList>()
                .map(|p| p.into_raw() as *mut c_void)
        } else {
            None
        };
        match created {
            Some(p) => {
                unsafe { *obj = p };
                kResultOk
            }
            None => {
                unsafe { *obj = ptr::null_mut() };
                kNoInterface
            }
        }
    }
}

struct Handler {
    events: Arc<Mutex<Vec<PluginEvent>>>,
    waker: Waker,
}

impl Class for Handler {
    type Interfaces = (IComponentHandler,);
}

impl IComponentHandlerTrait for Handler {
    unsafe fn beginEdit(&self, _id: ParamID) -> tresult {
        kResultOk
    }

    unsafe fn performEdit(&self, id: ParamID, value: ParamValue) -> tresult {
        self.events.lock().unwrap().push(PluginEvent::Value { id, plain: value });
        (self.waker)();
        kResultOk
    }

    unsafe fn endEdit(&self, _id: ParamID) -> tresult {
        kResultOk
    }

    unsafe fn restartComponent(&self, flags: int32) -> tresult {
        if flags & (kParamValuesChanged | kReloadComponent) as int32 != 0 {
            self.events.lock().unwrap().push(PluginEvent::Rescan);
            (self.waker)();
        }
        if flags & (kLatencyChanged | kIoChanged) as int32 != 0 {
            self.events.lock().unwrap().push(PluginEvent::Restart);
            (self.waker)();
        }
        kResultOk
    }
}

struct Frame {
    resize: Mutex<Option<(u32, u32)>>,
    fds: Mutex<Vec<(ComPtr<IEventHandler>, i32)>>,
    timers: Mutex<Vec<(ComPtr<ITimerHandler>, Duration, Instant)>>,
    waker: Waker,
}

impl Class for Frame {
    type Interfaces = (IPlugFrame, IRunLoop);
}

impl IPlugFrameTrait for Frame {
    unsafe fn resizeView(&self, _view: *mut IPlugView, size: *mut ViewRect) -> tresult {
        let Some(r) = (unsafe { size.as_ref() }) else { return kInvalidArgument };
        *self.resize.lock().unwrap() = Some(((r.right - r.left).max(1) as u32, (r.bottom - r.top).max(1) as u32));
        (self.waker)();
        kResultOk
    }
}

impl IRunLoopTrait for Frame {
    unsafe fn registerEventHandler(&self, handler: *mut IEventHandler, fd: Linux::FileDescriptor) -> tresult {
        let Some(h) = (unsafe { ComRef::from_raw(handler) }) else { return kInvalidArgument };
        self.fds.lock().unwrap().push((h.to_com_ptr(), fd));
        (self.waker)();
        kResultOk
    }

    unsafe fn unregisterEventHandler(&self, handler: *mut IEventHandler) -> tresult {
        self.fds.lock().unwrap().retain(|(h, _)| h.as_ptr() != handler);
        kResultOk
    }

    unsafe fn registerTimer(&self, handler: *mut ITimerHandler, ms: Linux::TimerInterval) -> tresult {
        let Some(h) = (unsafe { ComRef::from_raw(handler) }) else { return kInvalidArgument };
        let period = Duration::from_millis(ms.max(1));
        self.timers.lock().unwrap().push((h.to_com_ptr(), period, Instant::now() + period));
        (self.waker)();
        kResultOk
    }

    unsafe fn unregisterTimer(&self, handler: *mut ITimerHandler) -> tresult {
        self.timers.lock().unwrap().retain(|(h, _, _)| h.as_ptr() != handler);
        kResultOk
    }
}

struct Stream {
    data: Mutex<(Vec<u8>, usize)>,
}

impl Class for Stream {
    type Interfaces = (IBStream,);
}

impl Stream {
    fn new(data: Vec<u8>) -> ComWrapper<Stream> {
        ComWrapper::new(Stream {
            data: Mutex::new((data, 0)),
        })
    }
}

impl IBStreamTrait for Stream {
    unsafe fn read(&self, buffer: *mut c_void, n: int32, read: *mut int32) -> tresult {
        let mut d = self.data.lock().unwrap();
        let (data, pos) = &mut *d;
        let count = (n.max(0) as usize).min(data.len().saturating_sub(*pos));
        unsafe { ptr::copy_nonoverlapping(data.as_ptr().add(*pos), buffer as *mut u8, count) };
        *pos += count;
        if !read.is_null() {
            unsafe { *read = count as int32 };
        }
        kResultOk
    }

    unsafe fn write(&self, buffer: *mut c_void, n: int32, written: *mut int32) -> tresult {
        let mut d = self.data.lock().unwrap();
        let (data, pos) = &mut *d;
        let bytes = unsafe { std::slice::from_raw_parts(buffer as *const u8, n.max(0) as usize) };
        let end = *pos + bytes.len();
        if data.len() < end {
            data.resize(end, 0);
        }
        data[*pos..end].copy_from_slice(bytes);
        *pos = end;
        if !written.is_null() {
            unsafe { *written = n };
        }
        kResultOk
    }

    unsafe fn seek(&self, offset: int64, mode: int32, result: *mut int64) -> tresult {
        let mut d = self.data.lock().unwrap();
        let (data, pos) = &mut *d;
        use IBStream_::IStreamSeekMode_::{kIBSeekCur, kIBSeekSet};
        let base = match mode as i64 {
            m if m == kIBSeekSet as i64 => 0,
            m if m == kIBSeekCur as i64 => *pos as i64,
            _ => data.len() as i64,
        };
        *pos = (base + offset).clamp(0, data.len() as i64) as usize;
        if !result.is_null() {
            unsafe { *result = *pos as int64 };
        }
        kResultOk
    }

    unsafe fn tell(&self, out: *mut int64) -> tresult {
        if !out.is_null() {
            unsafe { *out = self.data.lock().unwrap().1 as int64 };
        }
        kResultOk
    }
}

struct Queue {
    id: Cell<ParamID>,
    points: UnsafeCell<[(int32, ParamValue); 16]>,
    len: Cell<usize>,
}

impl Class for Queue {
    type Interfaces = (IParamValueQueue,);
}

impl IParamValueQueueTrait for Queue {
    unsafe fn getParameterId(&self) -> ParamID {
        self.id.get()
    }

    unsafe fn getPointCount(&self) -> int32 {
        self.len.get() as int32
    }

    unsafe fn getPoint(&self, index: int32, offset: *mut int32, value: *mut ParamValue) -> tresult {
        if index < 0 || index as usize >= self.len.get() {
            return kInvalidArgument;
        }
        let (o, v) = unsafe { (*self.points.get())[index as usize] };
        unsafe {
            *offset = o;
            *value = v;
        }
        kResultOk
    }

    unsafe fn addPoint(&self, offset: int32, value: ParamValue, index: *mut int32) -> tresult {
        let n = self.len.get();
        if n >= 16 {
            return kResultFalse;
        }
        unsafe { (*self.points.get())[n] = (offset, value) };
        self.len.set(n + 1);
        if !index.is_null() {
            unsafe { *index = n as int32 };
        }
        kResultOk
    }
}

struct Changes {
    queues: Vec<ComWrapper<Queue>>,
    used: Cell<usize>,
}

impl Class for Changes {
    type Interfaces = (IParameterChanges,);
}

impl Changes {
    fn new(capacity: usize) -> ComWrapper<Changes> {
        ComWrapper::new(Changes {
            queues: (0..capacity)
                .map(|_| {
                    ComWrapper::new(Queue {
                        id: Cell::new(0),
                        points: UnsafeCell::new([(0, 0.0); 16]),
                        len: Cell::new(0),
                    })
                })
                .collect(),
            used: Cell::new(0),
        })
    }

    fn clear(&self) {
        self.used.set(0);
    }

    fn queue_ptr(&self, index: usize) -> *mut IParamValueQueue {
        self.queues[index]
            .as_com_ref::<IParamValueQueue>()
            .map_or(ptr::null_mut(), |r| r.as_ptr())
    }
}

impl IParameterChangesTrait for Changes {
    unsafe fn getParameterCount(&self) -> int32 {
        self.used.get() as int32
    }

    unsafe fn getParameterData(&self, index: int32) -> *mut IParamValueQueue {
        if index < 0 || index as usize >= self.used.get() {
            return ptr::null_mut();
        }
        self.queue_ptr(index as usize)
    }

    unsafe fn addParameterData(&self, id: *const ParamID, index: *mut int32) -> *mut IParamValueQueue {
        let id = unsafe { *id };
        let used = self.used.get();
        let slot = match self.queues[..used].iter().position(|q| q.id.get() == id) {
            Some(i) => i,
            None if used < self.queues.len() => {
                let q = &self.queues[used];
                q.id.set(id);
                q.len.set(0);
                self.used.set(used + 1);
                used
            }
            None => return ptr::null_mut(),
        };
        if !index.is_null() {
            unsafe { *index = slot as int32 };
        }
        self.queue_ptr(slot)
    }
}

struct Events {
    events: UnsafeCell<Vec<Event>>,
}

impl Class for Events {
    type Interfaces = (IEventList,);
}

impl IEventListTrait for Events {
    unsafe fn getEventCount(&self) -> int32 {
        unsafe { (*self.events.get()).len() as int32 }
    }

    unsafe fn getEvent(&self, index: int32, e: *mut Event) -> tresult {
        let events = unsafe { &*self.events.get() };
        match events.get(index as usize) {
            Some(ev) if index >= 0 => {
                unsafe { *e = *ev };
                kResultOk
            }
            _ => kInvalidArgument,
        }
    }

    unsafe fn addEvent(&self, e: *mut Event) -> tresult {
        let events = unsafe { &mut *self.events.get() };
        if events.len() < events.capacity() {
            events.push(unsafe { *e });
            kResultOk
        } else {
            kResultFalse
        }
    }
}

struct Inner {
    component: ComPtr<IComponent>,
    processor: ComPtr<IAudioProcessor>,
    controller: Option<ComPtr<IEditController>>,
    separate: bool,
    connections: Option<(ComPtr<IConnectionPoint>, ComPtr<IConnectionPoint>)>,
    active: AtomicBool,
    /// A program picked, for the processor to pass on: the parameter that picks it, and its value.
    program: Mutex<Option<(ParamID, ParamValue)>>,
    _module: Arc<Module>,
}

unsafe impl Send for Inner {}
unsafe impl Sync for Inner {}

impl Inner {
    fn deactivate(&self) {
        if self.active.swap(false, Ordering::AcqRel) {
            unsafe { self.component.setActive(0) };
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.deactivate();
        unsafe {
            if let Some((a, b)) = &self.connections {
                a.disconnect(b.as_ptr());
                b.disconnect(a.as_ptr());
            }
            if let Some(c) = &self.controller {
                c.setComponentHandler(ptr::null_mut());
                if self.separate {
                    c.terminate();
                }
            }
            self.component.terminate();
        }
    }
}

#[derive(Default)]
pub struct Loader {
    modules: HashMap<PathBuf, Arc<Module>>,
}

impl Loader {
    /// Lets go of the libraries no instance uses any more, so they are shut down and, but on macOS, unloaded.
    pub fn release_unused(&mut self) {
        self.modules.retain(|_, m| Arc::strong_count(m) > 1);
    }

    pub fn instantiate(&mut self, path: &Path, id: &str, waker: Waker) -> Result<Box<dyn Instance>, String> {
        let module = match self.modules.get(path) {
            Some(m) => m.clone(),
            None => {
                let m = Arc::new(load_module(path)?);
                self.modules.insert(path.to_path_buf(), m.clone());
                m
            }
        };
        let cid = parse_tuid(id).ok_or("Invalid VST3 class id")?;
        let host = ComWrapper::new(HostApp);
        let host_unknown = host.as_com_ref::<IHostApplication>().unwrap().as_ptr() as *mut FUnknown;
        unsafe {
            let factory = module.factory.as_ref().ok_or("No factory")?;
            let mut obj = ptr::null_mut();
            if factory.createInstance(cid.as_ptr(), IComponent::IID.as_ptr() as *const c_char, &mut obj) != kResultOk {
                return Err("Could not create VST3 component".into());
            }
            let component = ComPtr::<IComponent>::from_raw(obj as *mut IComponent).ok_or("Null component")?;
            if component.initialize(host_unknown) != kResultOk {
                return Err("VST3 component failed to initialize".into());
            }
            let processor = component
                .cast::<IAudioProcessor>()
                .ok_or("Component is not an audio processor")?;
            let mut separate = false;
            let controller = match component.cast::<IEditController>() {
                Some(c) => Some(c),
                None => {
                    let mut ccid: TUID = [0; 16];
                    let mut obj = ptr::null_mut();
                    if component.getControllerClassId(&mut ccid) == kResultOk
                        && factory.createInstance(ccid.as_ptr(), IEditController::IID.as_ptr() as *const c_char, &mut obj)
                            == kResultOk
                    {
                        let c = ComPtr::<IEditController>::from_raw(obj as *mut IEditController);
                        if let Some(c) = &c {
                            c.initialize(host_unknown);
                            separate = true;
                        }
                        c
                    } else {
                        None
                    }
                }
            };
            let connections = match (&controller, separate) {
                (Some(c), true) => match (component.cast::<IConnectionPoint>(), c.cast::<IConnectionPoint>()) {
                    (Some(a), Some(b)) => {
                        a.connect(b.as_ptr());
                        b.connect(a.as_ptr());
                        Some((a, b))
                    }
                    _ => None,
                },
                _ => None,
            };
            let events = Arc::new(Mutex::new(Vec::new()));
            let handler = ComWrapper::new(Handler {
                events: events.clone(),
                waker: waker.clone(),
            });
            if let Some(c) = &controller {
                let state = Stream::new(Vec::new());
                let stream = state.as_com_ref::<IBStream>().unwrap().as_ptr();
                if component.getState(stream) == kResultOk {
                    state.seek(0, IBStream_::IStreamSeekMode_::kIBSeekSet as int32, ptr::null_mut());
                    c.setComponentState(stream);
                }
                c.setComponentHandler(handler.as_com_ref::<IComponentHandler>().unwrap().as_ptr());
            }
            let count = |media, dir| component.getBusCount(media, dir);
            let bus_channels = |dir| -> Vec<u32> {
                (0..count(kAudio as MediaType, dir as BusDirection))
                    .map(|i| {
                        let mut info: BusInfo = std::mem::zeroed();
                        component.getBusInfo(kAudio as MediaType, dir as BusDirection, i, &mut info);
                        info.channelCount.max(0) as u32
                    })
                    .collect()
            };
            let inputs = bus_channels(kInput);
            let outputs = bus_channels(kOutput);
            let event_inputs = count(kEvent as MediaType, kInput as BusDirection);
            Ok(Box::new(Vst3Instance {
                inner: Arc::new(Inner {
                    component,
                    processor,
                    controller,
                    separate,
                    connections,
                    active: AtomicBool::new(false),
                    program: Mutex::new(None),
                    _module: module,
                }),
                _host: host,
                _handler: handler,
                events,
                frame: ComWrapper::new(Frame {
                    resize: Mutex::new(None),
                    fds: Mutex::new(Vec::new()),
                    timers: Mutex::new(Vec::new()),
                    waker,
                }),
                view: None,
                sample_rate: 0.0,
                inputs,
                outputs,
                event_inputs,
                pickers: Vec::new(),
            }))
        }
    }
}

struct Vst3Instance {
    inner: Arc<Inner>,
    _host: ComWrapper<HostApp>,
    _handler: ComWrapper<Handler>,
    events: Arc<Mutex<Vec<PluginEvent>>>,
    frame: ComWrapper<Frame>,
    view: Option<ComPtr<IPlugView>>,
    sample_rate: f32,
    inputs: Vec<u32>,
    outputs: Vec<u32>,
    event_inputs: int32,
    /// The parameters that pick a program.
    pickers: Vec<ParamID>,
}

/// How long the processor has to take a program that was picked, a few slices at most when it runs.
const TAKES: Duration = Duration::from_millis(200);

/// The most programs a list is asked for.
const MOST_PROGRAMS: int32 = 20_000;

impl Vst3Instance {
    fn infos(&self) -> impl Iterator<Item = ParameterInfo> {
        let c = self.inner.controller.as_ref();
        (0..c.map_or(0, |c| unsafe { c.getParameterCount() })).filter_map(move |i| unsafe {
            let mut info: ParameterInfo = std::mem::zeroed();
            (c?.getParameterInfo(i, &mut info) == kResultOk).then_some(info)
        })
    }

    /// The programs the parameter `info` picks from: those of its unit's list, or its own values.
    unsafe fn programs(&self, info: &ParameterInfo, out: &mut Vec<Offered>) {
        let Some(c) = &self.inner.controller else { return };
        let units = c.cast::<IUnitInfo>();
        let mut unit: UnitInfo = unsafe { std::mem::zeroed() };
        let own = units.as_ref().filter(|u| unsafe { (0..u.getUnitCount()).any(|i| u.getUnitInfo(i, &mut unit) == kResultOk && unit.id == info.unitId) });
        let list = own.and_then(|u| unsafe {
            let mut list: ProgramListInfo = std::mem::zeroed();
            (0..u.getProgramListCount()).any(|i| u.getProgramListInfo(i, &mut list) == kResultOk && list.id == unit.programListId).then_some((u, list))
        });
        // More than one parameter picks programs where parts of the plugin each have theirs.
        let part = if own.is_some() { utf16(&unit.name) } else { String::new() };
        let count = list.map_or(info.stepCount + 1, |(_, l)| l.programCount).clamp(0, MOST_PROGRAMS);
        for i in 0..count {
            let value = i as f64 / (count - 1).max(1) as f64;
            let mut text: String128 = [0; 128];
            let named = list.is_some_and(|(u, l)| unsafe { u.getProgramName(l.id, i, &mut text) } == kResultOk && text[0] != 0) || unsafe { c.getParamStringByValue(info.id, value, &mut text) } == kResultOk;
            let name = if named { utf16(&text) } else { String::new() };
            if name.trim().is_empty() {
                continue;
            }
            let mut kind: String128 = [0; 128];
            let sorted = list.is_some_and(|(u, l)| unsafe { u.getProgramInfo(l.id, i, c"MusicalCategory".as_ptr(), &mut kind) } == kResultOk);
            let group = if sorted { utf16(&kind).replace('|', "/") } else { String::new() };
            out.push(Offered { name: name.trim().into(), group: if group.is_empty() { part.clone() } else { group }, about: String::new(), origin: Origin::Program { param: info.id, value } });
        }
    }
}

impl Instance for Vst3Instance {
    fn params(&mut self) -> Vec<ParamInfo> {
        let Some(c) = &self.inner.controller else { return Vec::new() };
        // A program is a preset, not a value to be kept: setting it would undo what was set after.
        let hidden = (kIsHidden | kIsReadOnly | kIsProgramChange) as int32;
        let shown = self.infos().filter(|info| info.flags & kCanAutomate as int32 != 0 && info.flags & hidden == 0);
        shown
            .map(|info| ParamInfo {
                id: info.id,
                name: utf16(&info.title),
                min: 0.0,
                max: 1.0,
                default: info.defaultNormalizedValue,
                value: unsafe { c.getParamNormalized(info.id) },
            })
            .collect()
    }

    fn offers(&mut self) -> Vec<Offered> {
        let mut presets = Vec::new();
        let pickers: Vec<ParameterInfo> = self.infos().filter(|info| info.flags & kIsProgramChange as int32 != 0).collect();
        self.pickers = pickers.iter().map(|p| p.id).collect();
        for info in &pickers {
            unsafe { self.programs(info, &mut presets) };
        }
        // "Prog 1", "Prog 2" and on: places for programs one can pick by MIDI, not presets.
        let bare = |p: &Offered| p.name.trim_end_matches(|c: char| c.is_ascii_digit()).to_string();
        if presets.first().is_some_and(|first| bare(first) != first.name && presets.iter().all(|p| bare(p) == bare(first))) {
            return Vec::new();
        }
        if pickers.len() == 1 && presets.iter().all(|p| p.group == presets[0].group) {
            presets.iter_mut().for_each(|p| p.group.clear());
        }
        presets
    }

    /// The controller shows a program, but the processor is what takes it, on the audio thread; one
    /// that isn't running is run a moment.
    fn load_offered(&mut self, preset: &Origin) -> Result<(), String> {
        let &Origin::Program { param, value } = preset else { return Err("Not a program of a VST3 plugin".into()) };
        self.set_param(param, value);
        *self.inner.program.lock().unwrap() = Some((param, value));
        if !self.inner.active.load(Ordering::Acquire) {
            let mut processor = self.processor(48000.0, Vec::new(), false).ok_or("The plugin couldn't be started")?;
            let still = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: false, frame: 0, scale: 0, swing: Default::default(), oversample: 1, behind: 0.0 };
            processor.process(&still, &[], &[], &mut Block::default(), None);
            drop(processor);
            self.inner.deactivate();
        }
        let start = Instant::now();
        while self.inner.program.lock().unwrap().is_some() && start.elapsed() < TAKES {
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }

    fn processor(&mut self, sample_rate: f32, param_ids: Vec<u32>, send_initial: bool) -> Option<Box<dyn PluginProcessor>> {
        let inner = &self.inner;
        inner.deactivate();
        unsafe {
            let mut ins: Vec<SpeakerArrangement> = self.inputs.iter().map(|_| SpeakerArr::kStereo).collect();
            let mut outs: Vec<SpeakerArrangement> = self.outputs.iter().map(|_| SpeakerArr::kStereo).collect();
            inner.processor.setBusArrangements(ins.as_mut_ptr(), ins.len() as int32, outs.as_mut_ptr(), outs.len() as int32);
            let c = &inner.component;
            for (i, ch) in self.inputs.iter_mut().enumerate() {
                let mut info: BusInfo = std::mem::zeroed();
                c.getBusInfo(kAudio as MediaType, kInput as BusDirection, i as int32, &mut info);
                *ch = info.channelCount.max(0) as u32;
            }
            for (i, ch) in self.outputs.iter_mut().enumerate() {
                let mut info: BusInfo = std::mem::zeroed();
                c.getBusInfo(kAudio as MediaType, kOutput as BusDirection, i as int32, &mut info);
                *ch = info.channelCount.max(0) as u32;
            }
            for bus in 0..self.inputs.len() {
                c.activateBus(kAudio as MediaType, kInput as BusDirection, bus as int32, 1);
            }
            if !self.outputs.is_empty() {
                c.activateBus(kAudio as MediaType, kOutput as BusDirection, 0, 1);
            }
            if self.event_inputs > 0 {
                c.activateBus(kEvent as MediaType, kInput as BusDirection, 0, 1);
            }
            let mut setup = ProcessSetup {
                processMode: kRealtime as int32,
                symbolicSampleSize: kSample32 as int32,
                maxSamplesPerBlock: SLICE as int32,
                sampleRate: sample_rate as f64,
            };
            if inner.processor.setupProcessing(&mut setup) != kResultOk {
                return None;
            }
            if c.setActive(1) != kResultOk {
                return None;
            }
        }
        inner.active.store(true, Ordering::Release);
        self.sample_rate = sample_rate;
        Some(Box::new(Vst3Processor::new(
            inner.clone(),
            &self.inputs,
            &self.outputs,
            param_ids,
            send_initial,
            sample_rate,
        )))
    }

    fn latency(&mut self) -> u32 {
        unsafe { self.inner.processor.getLatencySamples() }
    }

    fn tail(&mut self) -> f64 {
        super::resting::tail_of(unsafe { self.inner.processor.getTailSamples() }, kInfiniteTail, self.sample_rate)
    }

    fn save_state(&mut self) -> Option<Vec<u8>> {
        unsafe {
            let component = Stream::new(Vec::new());
            if self.inner.component.getState(component.as_com_ref::<IBStream>()?.as_ptr()) != kResultOk {
                return None;
            }
            let controller = Stream::new(Vec::new());
            if let Some(c) = &self.inner.controller {
                c.getState(controller.as_com_ref::<IBStream>()?.as_ptr());
            }
            let a = std::mem::take(&mut component.data.lock().unwrap().0);
            let b = std::mem::take(&mut controller.data.lock().unwrap().0);
            Some(joined(&a, &b))
        }
    }

    fn load_state(&mut self, data: &[u8]) -> bool {
        let take = |pos: &mut usize| -> Option<Vec<u8>> {
            let len = u64::from_le_bytes(data.get(*pos..*pos + 8)?.try_into().ok()?) as usize;
            *pos += 8;
            let chunk = data.get(*pos..*pos + len)?.to_vec();
            *pos += len;
            Some(chunk)
        };
        let mut pos = 0;
        let (Some(a), b) = (take(&mut pos), take(&mut pos)) else { return false };
        unsafe {
            let component = Stream::new(a.clone());
            let Some(stream) = component.as_com_ref::<IBStream>() else { return false };
            if self.inner.component.setState(stream.as_ptr()) != kResultOk {
                return false;
            }
            if let Some(c) = &self.inner.controller {
                let sync = Stream::new(a);
                if let Some(s) = sync.as_com_ref::<IBStream>() {
                    c.setComponentState(s.as_ptr());
                }
                if let Some(b) = b.filter(|b| !b.is_empty()) {
                    let ctrl = Stream::new(b);
                    if let Some(s) = ctrl.as_com_ref::<IBStream>() {
                        c.setState(s.as_ptr());
                    }
                }
            }
        }
        true
    }

    fn has_editor(&mut self) -> bool {
        self.inner.controller.is_some()
    }

    fn open_editor(&mut self, desktop: &Desktop, title: &str) -> Result<Editor, String> {
        let c = self.inner.controller.as_ref().ok_or("Plugin has no editor")?;
        unsafe {
            let raw = c.createView(c"editor".as_ptr());
            let view = ComPtr::<IPlugView>::from_raw(raw).ok_or("Plugin has no editor")?;
            if view.isPlatformTypeSupported(window::vst3_platform()) != kResultOk {
                return Err("Editor does not support this platform's windows".into());
            }
            view.setFrame(self.frame.as_com_ref::<IPlugFrame>().unwrap().as_ptr());
            let mut rect: ViewRect = std::mem::zeroed();
            view.getSize(&mut rect);
            let (w, h) = ((rect.right - rect.left).max(64) as u32, (rect.bottom - rect.top).max(64) as u32);
            let resizable = view.canResize() == kResultTrue;
            let handle = desktop.create(title, w, h, resizable)?;
            if view.attached(window::vst3_parent(handle), window::vst3_platform()) != kResultOk {
                view.setFrame(ptr::null_mut());
                desktop.destroy(handle);
                return Err("Editor failed to attach".into());
            }
            self.view = Some(view);
            Ok(Editor { window: handle, resizable })
        }
    }

    fn close_editor(&mut self) {
        if let Some(view) = self.view.take() {
            unsafe {
                view.removed();
                view.setFrame(ptr::null_mut());
            }
        }
    }

    fn editor_resized(&mut self, width: u32, height: u32) -> Option<(u32, u32)> {
        let view = self.view.as_ref()?;
        unsafe {
            if view.canResize() != kResultTrue {
                return None;
            }
            let mut rect = ViewRect {
                left: 0,
                top: 0,
                right: width as int32,
                bottom: height as int32,
            };
            view.checkSizeConstraint(&mut rect);
            view.onSize(&mut rect);
            Some(((rect.right - rect.left) as u32, (rect.bottom - rect.top) as u32))
        }
    }

    fn take_resize(&mut self) -> Option<(u32, u32)> {
        let (w, h) = self.frame.resize.lock().unwrap().take()?;
        if let Some(view) = &self.view {
            let mut rect = ViewRect {
                left: 0,
                top: 0,
                right: w as int32,
                bottom: h as int32,
            };
            unsafe { view.onSize(&mut rect) };
        }
        Some((w, h))
    }

    fn idle(&mut self, events: &mut Vec<PluginEvent>) -> Option<Duration> {
        events.append(&mut self.events.lock().unwrap());
        // A program picked in its window: its processor is told by mms, as of any other value.
        for event in events.iter_mut() {
            if let PluginEvent::Value { id, plain } = *event
                && self.pickers.contains(&id)
            {
                *self.inner.program.lock().unwrap() = Some((id, plain));
                *event = PluginEvent::Preset(Some(Origin::Program { param: id, value: plain }));
            }
        }
        let fds: Vec<(ComPtr<IEventHandler>, i32)> = self.frame.fds.lock().unwrap().clone();
        if !fds.is_empty() {
            let wanted: Vec<(i32, u32)> = fds.iter().map(|(_, fd)| (*fd, crate::platform::FD_READ)).collect();
            let ready = crate::platform::ready_fds(&wanted);
            for (handler, fd) in fds.iter().filter(|(_, fd)| ready.iter().any(|r| r.0 == *fd)) {
                unsafe { handler.onFDIsSet(*fd) };
            }
        }
        let now = Instant::now();
        let due: Vec<ComPtr<ITimerHandler>> = {
            let mut timers = self.frame.timers.lock().unwrap();
            timers
                .iter_mut()
                .filter(|(_, _, next)| *next <= now)
                .map(|(h, period, next)| {
                    *next = now + *period;
                    h.clone()
                })
                .collect()
        };
        for h in due {
            unsafe { h.onTimer() };
        }
        let mut wait = self
            .frame
            .timers
            .lock()
            .unwrap()
            .iter()
            .map(|(_, _, next)| next.saturating_duration_since(now))
            .min();
        if !self.frame.fds.lock().unwrap().is_empty() || self.view.is_some() {
            wait = Some(wait.map_or(Duration::from_millis(10), |w| w.min(Duration::from_millis(10))));
        }
        wait
    }

    fn set_param(&mut self, id: u32, plain: f64) {
        if let Some(c) = &self.inner.controller {
            unsafe { c.setParamNormalized(id, plain) };
        }
    }
}

impl Drop for Vst3Instance {
    fn drop(&mut self) {
        self.close_editor();
    }
}

struct Vst3Processor {
    inner: Arc<Inner>,
    started: bool,
    notes: NoteTracker,
    params: ParamTracker,
    events: ComWrapper<Events>,
    changes: ComWrapper<Changes>,
    out_changes: ComWrapper<Changes>,
    inputs: Vec<Port>,
    outputs: Vec<Port>,
    in_buses: Vec<AudioBusBuffers>,
    out_buses: Vec<AudioBusBuffers>,
    sample_rate: f64,
    midi_map: [Option<u32>; 130],
    controls: [(u32, f64); 64],
    control_count: usize,
    /// Note expression waiting for the next process call, to follow that block's note starts.
    expressions: ExpressionBuffer,
}

unsafe impl Send for Vst3Processor {}

/// Notes on member channels get a VST3 note id of their channel and pitch, so expression can address
/// each of those on it.
fn note_id(channel: u8, pitch: u8) -> int32 {
    if channel > 0 { (channel as int32) << 7 | pitch as int32 } else { -1 }
}

fn midi_map(controller: Option<&ComPtr<IEditController>>) -> [Option<u32>; 130] {
    let mut map = [None; 130];
    let Some(mapping) = controller.and_then(|c| c.cast::<IMidiMapping>()) else { return map };
    for (number, slot) in map.iter_mut().enumerate() {
        let mut id: ParamID = 0;
        if unsafe { mapping.getMidiControllerAssignment(0, 0, number as CtrlNumber, &mut id) } == kResultOk {
            *slot = Some(id);
        }
    }
    map
}

fn bus(port: &mut Port) -> AudioBusBuffers {
    AudioBusBuffers {
        numChannels: port.pointers.len() as int32,
        silenceFlags: 0,
        __field0: AudioBusBuffers__type0 {
            channelBuffers32: port.pointers.as_mut_ptr(),
        },
    }
}

impl Vst3Processor {
    fn new(inner: Arc<Inner>, inputs: &[u32], outputs: &[u32], param_ids: Vec<u32>, send_initial: bool, sample_rate: f32) -> Self {
        let midi_map = midi_map(inner.controller.as_ref());
        let mut inputs: Vec<Port> = inputs.iter().map(|c| Port::new(*c)).collect();
        let mut outputs: Vec<Port> = outputs.iter().map(|c| Port::new(*c)).collect();
        let in_buses = inputs.iter_mut().map(bus).collect();
        let out_buses = outputs.iter_mut().map(bus).collect();
        Self {
            inner,
            started: false,
            notes: NoteTracker::default(),
            params: ParamTracker::new(param_ids, send_initial),
            events: ComWrapper::new(Events {
                events: UnsafeCell::new(Vec::with_capacity(512)),
            }),
            changes: Changes::new(1024),
            out_changes: Changes::new(64),
            inputs,
            outputs,
            in_buses,
            out_buses,
            sample_rate: sample_rate as f64,
            midi_map,
            controls: [(0, 0.0); 64],
            control_count: 0,
            expressions: ExpressionBuffer::default(),
        }
    }
}

impl PluginProcessor for Vst3Processor {
    fn process(&mut self, ctx: &Context, notes: &[NoteOn], params: &[f32], buf: &mut Block, key: Option<&Block>) {
        let processor = &self.inner.processor;
        if !self.started {
            unsafe { processor.setProcessing(1) };
            self.started = true;
        }
        unsafe { (*self.events.events.get()).clear() };
        let events = &self.events;
        let push = |on: bool, p: u8, v: f32, ch: u8| {
            let list = unsafe { &mut *events.events.get() };
            if list.len() < list.capacity() {
                let mut e: Event = unsafe { std::mem::zeroed() };
                e.r#type = if on { kNoteOnEvent } else { kNoteOffEvent } as uint16;
                if on {
                    e.__field0.noteOn = NoteOnEvent {
                        channel: ch as int16,
                        pitch: p as int16,
                        tuning: 0.0,
                        velocity: v,
                        length: 0,
                        noteId: note_id(ch, p),
                    };
                } else {
                    e.__field0.noteOff = NoteOffEvent {
                        channel: ch as int16,
                        pitch: p as int16,
                        velocity: 0.0,
                        noteId: note_id(ch, p),
                        tuning: 0.0,
                    };
                }
                list.push(e);
            }
        };
        self.notes.offs(ctx.beat, |p, ch| push(false, p, 0.0, ch));
        self.notes.ons(notes, |p, ch| push(false, p, 0.0, ch), |p, v, ch| push(true, p, v, ch));
        for (x, pitch) in self.expressions.as_slice().iter().flat_map(|x| self.notes.pitches_on(x.channel).map(move |p| (x, p))) {
            let list = unsafe { &mut *events.events.get() };
            if list.len() >= list.capacity() {
                break;
            }
            let mut e: Event = unsafe { std::mem::zeroed() };
            let id = note_id(x.channel, pitch);
            match x.kind {
                ExpressionKind::Pressure => {
                    e.r#type = kPolyPressureEvent as uint16;
                    e.__field0.polyPressure = PolyPressureEvent { channel: x.channel as int16, pitch: pitch as int16, pressure: x.value, noteId: id };
                }
                kind => {
                    e.r#type = kNoteExpressionValueEvent as uint16;
                    let (type_id, value) = match kind {
                        ExpressionKind::Pitch => (kTuningTypeID, (0.5 + x.value as f64 / 240.0).clamp(0.0, 1.0)),
                        ExpressionKind::Pan => (kPanTypeID, ((x.value as f64 + 1.0) * 0.5).clamp(0.0, 1.0)),
                        _ => (kBrightnessTypeID, x.value.clamp(0.0, 1.0) as f64),
                    };
                    e.__field0.noteExpressionValue = NoteExpressionValueEvent { typeId: type_id, noteId: id, value };
                }
            }
            list.push(e);
        }
        self.expressions.clear();

        self.changes.clear();
        let changes = &self.changes;
        self.params.changes(params, ctx.frame, |id, value| unsafe {
            let mut index = 0;
            if !changes.addParameterData(&id, &mut index).is_null() {
                let q = &changes.queues[index as usize];
                q.len.set(0);
                q.addPoint(0, value, ptr::null_mut());
            }
        });
        let program = self.inner.program.try_lock().ok().and_then(|mut p| p.take());
        for &(id, value) in self.controls[..std::mem::take(&mut self.control_count)].iter().chain(&program) {
            unsafe {
                let mut index = 0;
                if !changes.addParameterData(&id, &mut index).is_null() {
                    let q = &changes.queues[index as usize];
                    q.len.set(0);
                    q.addPoint(0, value, ptr::null_mut());
                }
            }
        }
        self.out_changes.clear();

        super::fill_inputs(&mut self.inputs, buf, key, ctx.len);
        for (bus, port) in self.in_buses.iter_mut().zip(&self.inputs) {
            bus.silenceFlags = super::resting::silent_channels(&port.channels, ctx.len);
        }
        self.out_buses.iter_mut().for_each(|bus| bus.silenceFlags = 0);
        let mut context: ProcessContext = unsafe { std::mem::zeroed() };
        context.state = (kTempoValid | kProjectTimeMusicValid | kTimeSigValid) as uint32
            | if ctx.playing { kPlaying as uint32 } else { 0 };
        context.sampleRate = self.sample_rate;
        context.projectTimeSamples = if ctx.beats_per_sample > 0.0 { (ctx.position / ctx.beats_per_sample).round() as i64 } else { 0 };
        context.continousTimeSamples = ctx.frame as i64;
        context.projectTimeMusic = ctx.position;
        context.tempo = ctx.tempo;
        context.timeSigNumerator = 4;
        context.timeSigDenominator = 4;

        let mut data = ProcessData {
            processMode: kRealtime as int32,
            symbolicSampleSize: kSample32 as int32,
            numSamples: ctx.len as int32,
            numInputs: self.in_buses.len() as int32,
            numOutputs: self.out_buses.len() as int32,
            inputs: self.in_buses.as_mut_ptr(),
            outputs: self.out_buses.as_mut_ptr(),
            inputParameterChanges: self.changes.as_com_ref::<IParameterChanges>().map_or(ptr::null_mut(), |r| r.as_ptr()),
            outputParameterChanges: self
                .out_changes
                .as_com_ref::<IParameterChanges>()
                .map_or(ptr::null_mut(), |r| r.as_ptr()),
            inputEvents: self.events.as_com_ref::<IEventList>().map_or(ptr::null_mut(), |r| r.as_ptr()),
            outputEvents: ptr::null_mut(),
            processContext: &mut context,
        };
        let result = unsafe { processor.process(&mut data) };
        if result == kResultOk {
            super::take_outputs(&self.outputs, self.inputs.is_empty(), buf, ctx.len);
        }
    }

    fn release_all(&mut self) {
        self.notes.release_all();
    }

    fn release_timed(&mut self) {
        self.notes.release_timed();
    }

    /// For a program that was picked.
    fn asks(&mut self) -> bool {
        self.inner.program.try_lock().is_ok_and(|program| program.is_some())
    }

    fn expression(&mut self, e: Expression) {
        self.expressions.push(e);
    }

    fn midi(&mut self, message: [u8; 3]) {
        let (number, value) = match message[0] & 0xF0 {
            0xB0 => (message[1] as usize, message[2] as f64 / 127.0),
            0xD0 => (128, message[1] as f64 / 127.0),
            0xE0 => (129, (((message[2] as u16) << 7) | message[1] as u16) as f64 / 16383.0),
            _ => return,
        };
        if let Some(Some(id)) = self.midi_map.get(number)
            && self.control_count < self.controls.len()
        {
            self.controls[self.control_count] = (*id, value);
            self.control_count += 1;
        }
    }

    fn stop(&mut self) {
        if std::mem::take(&mut self.started) {
            unsafe { self.inner.processor.setProcessing(0) };
        }
    }
}

impl Drop for Vst3Processor {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// As it is kept, and as it is written.
    const ID: &str = if cfg!(windows) { "01EFCDAB8291EBFA574157414F44494E" } else { WRITTEN };
    const WRITTEN: &str = "ABCDEF019182FAEB574157414F44494E";

    /// A `.vstpreset` as hosts write it.
    pub fn preset_file(id: &str, parts: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut file = b"VST3".to_vec();
        file.extend(1i32.to_le_bytes());
        file.extend(tuid_hex(&turned(parse_tuid(id).unwrap())).as_bytes());
        file.extend(0i64.to_le_bytes());
        let mut list = b"List".to_vec();
        list.extend((parts.len() as i32).to_le_bytes());
        for (name, data) in parts {
            list.extend(*name);
            list.extend((file.len() as i64).to_le_bytes());
            list.extend((data.len() as i64).to_le_bytes());
            file.extend(*data);
        }
        let at = file.len() as i64;
        file[40..48].copy_from_slice(&at.to_le_bytes());
        file.extend(list);
        file
    }

    #[test]
    fn a_preset_file_is_a_state_of_its_plugin() {
        let file = preset_file(ID, &[(b"Comp", b"component"), (b"Info", b"<xml/>"), (b"Cont", b"controller")]);
        assert_eq!(&file[8..40], WRITTEN.as_bytes());
        assert_eq!(state_of_preset(&file, ID).unwrap(), joined(b"component", b"controller"));
        assert_eq!(state_of_preset(&preset_file(ID, &[(b"Comp", b"alone")]), ID).unwrap(), joined(b"alone", b""));
        assert!(state_of_preset(&file, "00000000000000000000000000000000").is_err(), "another plugin's");
        assert!(state_of_preset(&preset_file(ID, &[(b"Cont", b"alone")]), ID).is_err());
        assert!(state_of_preset(b"", ID).is_err() && state_of_preset(b"VST3", ID).is_err());
        // However it is damaged, it is read or not, and nothing past it.
        for cut in 0..file.len() {
            let _ = state_of_preset(&file[..cut], ID);
        }
        for at in 40..file.len() {
            let mut bad = file.clone();
            bad[at] = 0xff;
            let _ = state_of_preset(&bad, ID);
        }
    }

    #[test]
    fn preset_files_are_found_by_what_is_in_them() {
        let dir = std::env::temp_dir().join(format!("mms-vstpresets-{}", std::process::id()));
        let write = |path: &str, bytes: &[u8]| {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let ours = preset_file(ID, &[(b"Comp", b"x")]);
        write("Maker/Synth/Zap.vstpreset", &ours);
        let deep = write("Maker/Synth/Bass/Deep/Rumble.vstpreset", &ours);
        write("Maker/Other/Theirs.vstpreset", &preset_file("00000000000000000000000000000001", &[(b"Comp", b"x")]));
        write("Maker/Synth/Broken.vstpreset", b"VST3");
        write("Maker/Synth/Notes.txt", b"");
        let found = crate::plugin::offered::in_files(PluginFormat::Vst3, ID, std::slice::from_ref(&dir));
        let names: Vec<(&str, &str)> = found.iter().map(|o| (o.group.as_str(), o.name.as_str())).collect();
        assert_eq!(names, [("", "Zap"), ("Bass/Deep", "Rumble")]);
        assert_eq!(found[1].origin, Origin::File(deep.clone()));
        assert_eq!(crate::plugin::offered::state_in(PluginFormat::Vst3, ID, &deep).unwrap(), joined(b"x", b""));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A plugin with a program list, as VST3 plugins have them: the parameter picking one is in the
    /// controller, and what does it comes to the processor.
    struct Programs {
        shown: Cell<f64>,
        took: Mutex<Vec<(u32, f64)>>,
    }

    const PROGRAMS: [(&str, &str); 3] = [("Warm Pad", "Pad|Soft"), ("Glass Bell", "Keys"), ("Sub Bass", "Bass")];
    const PICKER: ParamID = 42;

    impl Class for Programs {
        type Interfaces = (IComponent, IAudioProcessor, IEditController, IUnitInfo);
    }

    impl IPluginBaseTrait for Programs {
        unsafe fn initialize(&self, _: *mut FUnknown) -> tresult {
            kResultOk
        }
        unsafe fn terminate(&self) -> tresult {
            kResultOk
        }
    }

    impl IComponentTrait for Programs {
        unsafe fn getControllerClassId(&self, _: *mut TUID) -> tresult {
            kResultFalse
        }
        unsafe fn setIoMode(&self, _: IoMode) -> tresult {
            kResultOk
        }
        unsafe fn getBusCount(&self, _: MediaType, _: BusDirection) -> int32 {
            0
        }
        unsafe fn getBusInfo(&self, _: MediaType, _: BusDirection, _: int32, _: *mut BusInfo) -> tresult {
            kResultFalse
        }
        unsafe fn getRoutingInfo(&self, _: *mut RoutingInfo, _: *mut RoutingInfo) -> tresult {
            kResultFalse
        }
        unsafe fn activateBus(&self, _: MediaType, _: BusDirection, _: int32, _: TBool) -> tresult {
            kResultOk
        }
        unsafe fn setActive(&self, _: TBool) -> tresult {
            kResultOk
        }
        unsafe fn setState(&self, _: *mut IBStream) -> tresult {
            kResultOk
        }
        unsafe fn getState(&self, _: *mut IBStream) -> tresult {
            kResultOk
        }
    }

    impl IAudioProcessorTrait for Programs {
        unsafe fn setBusArrangements(&self, _: *mut SpeakerArrangement, _: int32, _: *mut SpeakerArrangement, _: int32) -> tresult {
            kResultOk
        }
        unsafe fn getBusArrangement(&self, _: BusDirection, _: int32, _: *mut SpeakerArrangement) -> tresult {
            kResultFalse
        }
        unsafe fn canProcessSampleSize(&self, _: int32) -> tresult {
            kResultOk
        }
        unsafe fn getLatencySamples(&self) -> uint32 {
            0
        }
        unsafe fn setupProcessing(&self, _: *mut ProcessSetup) -> tresult {
            kResultOk
        }
        unsafe fn setProcessing(&self, _: TBool) -> tresult {
            kResultOk
        }
        unsafe fn process(&self, data: *mut ProcessData) -> tresult {
            unsafe {
                let changes = ComRef::from_raw((*data).inputParameterChanges).unwrap();
                for i in 0..changes.getParameterCount() {
                    let queue = ComRef::from_raw(changes.getParameterData(i)).unwrap();
                    let (mut offset, mut value) = (0, 0.0);
                    queue.getPoint(queue.getPointCount() - 1, &mut offset, &mut value);
                    self.took.lock().unwrap().push((queue.getParameterId(), value));
                }
            }
            kResultOk
        }
        unsafe fn getTailSamples(&self) -> uint32 {
            0
        }
    }

    impl IEditControllerTrait for Programs {
        unsafe fn setComponentState(&self, _: *mut IBStream) -> tresult {
            kResultOk
        }
        unsafe fn setState(&self, _: *mut IBStream) -> tresult {
            kResultOk
        }
        unsafe fn getState(&self, _: *mut IBStream) -> tresult {
            kResultOk
        }
        unsafe fn getParameterCount(&self) -> int32 {
            2
        }
        unsafe fn getParameterInfo(&self, index: int32, info: *mut ParameterInfo) -> tresult {
            let info = unsafe { &mut *info };
            info.unitId = 5;
            (info.id, info.stepCount, info.flags) = if index == 0 { (7, 0, kCanAutomate as int32) } else { (PICKER, 2, (kCanAutomate | kIsProgramChange) as int32) };
            write_utf16(if index == 0 { "Cutoff" } else { "Program" }, &mut info.title);
            kResultOk
        }
        unsafe fn getParamStringByValue(&self, _: ParamID, _: ParamValue, _: *mut String128) -> tresult {
            kResultFalse
        }
        unsafe fn getParamValueByString(&self, _: ParamID, _: *mut TChar, _: *mut ParamValue) -> tresult {
            kResultFalse
        }
        unsafe fn normalizedParamToPlain(&self, _: ParamID, value: ParamValue) -> ParamValue {
            value
        }
        unsafe fn plainParamToNormalized(&self, _: ParamID, value: ParamValue) -> ParamValue {
            value
        }
        unsafe fn getParamNormalized(&self, _: ParamID) -> ParamValue {
            self.shown.get()
        }
        unsafe fn setParamNormalized(&self, _: ParamID, value: ParamValue) -> tresult {
            self.shown.set(value);
            kResultOk
        }
        unsafe fn setComponentHandler(&self, _: *mut IComponentHandler) -> tresult {
            kResultOk
        }
        unsafe fn createView(&self, _: FIDString) -> *mut IPlugView {
            ptr::null_mut()
        }
    }

    impl IUnitInfoTrait for Programs {
        unsafe fn getUnitCount(&self) -> int32 {
            1
        }
        unsafe fn getUnitInfo(&self, _: int32, info: *mut UnitInfo) -> tresult {
            unsafe { ((*info).id, (*info).programListId) = (5, 9) };
            kResultOk
        }
        unsafe fn getProgramListCount(&self) -> int32 {
            1
        }
        unsafe fn getProgramListInfo(&self, _: int32, info: *mut ProgramListInfo) -> tresult {
            unsafe { ((*info).id, (*info).programCount) = (9, PROGRAMS.len() as int32) };
            kResultOk
        }
        unsafe fn getProgramName(&self, _: ProgramListID, index: int32, name: *mut String128) -> tresult {
            write_utf16(PROGRAMS[index as usize].0, unsafe { &mut *name });
            kResultOk
        }
        unsafe fn getProgramInfo(&self, _: ProgramListID, index: int32, key: vst3::Steinberg::Vst::CString, value: *mut String128) -> tresult {
            assert_eq!(unsafe { CStr::from_ptr(key) }, c"MusicalCategory");
            write_utf16(PROGRAMS[index as usize].1, unsafe { &mut *value });
            kResultOk
        }
        unsafe fn hasProgramPitchNames(&self, _: ProgramListID, _: int32) -> tresult {
            kResultFalse
        }
        unsafe fn getProgramPitchName(&self, _: ProgramListID, _: int32, _: int16, _: *mut String128) -> tresult {
            kResultFalse
        }
        unsafe fn getSelectedUnit(&self) -> UnitID {
            0
        }
        unsafe fn selectUnit(&self, _: UnitID) -> tresult {
            kResultOk
        }
        unsafe fn getUnitByBus(&self, _: MediaType, _: BusDirection, _: int32, _: int32, _: *mut UnitID) -> tresult {
            kResultFalse
        }
        unsafe fn setUnitProgramData(&self, _: int32, _: int32, _: *mut IBStream) -> tresult {
            kResultFalse
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_plugins_programs_are_presets_which_its_processor_is_told_of() {
        let plugin = ComWrapper::new(Programs { shown: Cell::new(0.0), took: Mutex::default() });
        let component = plugin.to_com_ptr::<IComponent>().unwrap();
        let waker: Waker = Arc::new(|| {});
        let events = Arc::new(Mutex::new(Vec::new()));
        let mut instance = Vst3Instance {
            inner: Arc::new(Inner {
                processor: component.cast().unwrap(),
                controller: component.cast(),
                component,
                separate: false,
                connections: None,
                active: AtomicBool::new(false),
                program: Mutex::new(None),
                _module: Arc::new(Module { factory: None, exit: None, _lib: libloading::os::unix::Library::this().into(), _bundle: Bundle(ptr::null_mut()) }),
            }),
            _host: ComWrapper::new(HostApp),
            _handler: ComWrapper::new(Handler { events: events.clone(), waker: waker.clone() }),
            events,
            frame: ComWrapper::new(Frame { resize: Mutex::new(None), fds: Mutex::new(Vec::new()), timers: Mutex::new(Vec::new()), waker }),
            view: None,
            sample_rate: 0.0,
            inputs: Vec::new(),
            outputs: Vec::new(),
            event_inputs: 0,
            pickers: Vec::new(),
        };
        // What picks a program isn't a parameter to automate.
        assert_eq!(instance.params().iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Cutoff"]);
        let offers = instance.offers();
        let names: Vec<(&str, &str)> = offers.iter().map(|o| (o.group.as_str(), o.name.as_str())).collect();
        assert_eq!(names, [("Pad/Soft", "Warm Pad"), ("Keys", "Glass Bell"), ("Bass", "Sub Bass")]);

        // With nothing playing it, it is run a moment to take one.
        instance.load_offered(&offers[1].origin).unwrap();
        assert_eq!((plugin.shown.get(), plugin.took.lock().unwrap().drain(..).collect::<Vec<_>>()), (0.5, vec![(PICKER, 0.5)]));
        assert!(!instance.inner.active.load(Ordering::Acquire));

        // One picked in its window is told of, and passed on to what plays it.
        instance._handler.as_com_ref::<IComponentHandler>().map(|h| unsafe { h.performEdit(PICKER, 1.0) });
        let mut events = Vec::new();
        instance.idle(&mut events);
        assert!(matches!(&events[..], [PluginEvent::Preset(Some(preset))] if preset.is(&offers[2].origin)), "{events:?}");
        assert_eq!(instance.inner.program.lock().unwrap().take(), Some((PICKER, 1.0)));

        // While it plays, whoever plays it passes it on, once.
        let mut processor = instance.processor(48000.0, vec![7], false).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let playing = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    let ctx = Context { sample_rate: 48000.0, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: true, frame: 0, scale: 0, swing: Default::default(), oversample: 1, behind: 0.0 };
                    processor.process(&ctx, &[], &[0.3], &mut Block::default(), None);
                    std::thread::sleep(Duration::from_millis(1));
                }
            })
        };
        instance.load_offered(&offers[2].origin).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        stop.store(true, Ordering::Release);
        playing.join().unwrap();
        assert_eq!(*plugin.took.lock().unwrap(), [(PICKER, 1.0)]);
    }
}
