//! Screens and windows on macOS (12.3 and later), by ScreenCaptureKit: a stream for each screen, or
//! one of a window, which hands over a picture whenever something in it changes. The last is kept, and
//! `grab` copies it. What there is to record is asked of the window server instead, which says so
//! without the user's leave; macOS asks for that the first time something is recorded.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send, sel};
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication};
use objc2_core_foundation::{CFRetained, CGRect};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayMode, CGGetActiveDisplayList, CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess, CGWindowID,
    CGWindowListCopyWindowInfo, CGWindowListOption,
};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress,
};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSString};
use objc2_screen_capture_kit::{SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamDelegate, SCStreamOutput, SCStreamOutputType};

use super::Sources;
use crate::model::TrackInput;

/// The most pictures a second it asks for: `run` takes as many of them as it needs.
const FASTEST: i32 = 60;
/// How often it is looked whether a window is still there and as large.
const LOOK: Duration = Duration::from_millis(500);
/// How long a picture is waited for before there is said to be none.
const PATIENCE: Duration = Duration::from_millis(1500);
/// A window that isn't on view is offered from this size on: programs keep small ones that never are.
const HIDDEN_LEAST: [f64; 2] = [300.0, 200.0];
/// Such a window most programs have, never on view.
const UNUSED: [f64; 2] = [500.0, 500.0];
const NOTHING: &str = "Nothing has come of it yet";
const BGRA: u32 = u32::from_be_bytes(*b"BGRA");

/// A program's name without where it may be parted at a line's end, as some have that said.
pub fn plain(name: &str) -> String {
    name.replace('\u{ad}', "")
}

fn usable() -> Result<(), String> {
    if AnyClass::get(c"SCStream").is_none() { Err("Recording a screen or a window needs macOS 12.3 or later".into()) } else { Ok(()) }
}

/// Whether macOS lets mms see the screen: asked for once, which has it ask the user.
fn allowed() -> Result<(), String> {
    static ASKED: AtomicBool = AtomicBool::new(false);
    if CGPreflightScreenCaptureAccess() || (!ASKED.swap(true, Ordering::Relaxed) && CGRequestScreenCaptureAccess()) {
        return Ok(());
    }
    Err("macOS doesn't let mms record the screen: allow it under Privacy & Security → Screen & System Audio Recording, then start mms again".into())
}

/// The screens, the main one first.
fn displays() -> Vec<CGDirectDisplayID> {
    let mut ids = [0; 32];
    let mut count = 0;
    // SAFETY: room for as many as are asked for.
    unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    ids[..count as usize].to_vec()
}

/// How many pixels a point is on a screen.
fn density(display: CGDirectDisplayID) -> f64 {
    let mode = CGDisplayCopyDisplayMode(display);
    let (pixels, points) = (CGDisplayMode::pixel_width(mode.as_deref()), CGDisplayMode::width(mode.as_deref()));
    if points > 0 { pixels as f64 / points as f64 } else { 1.0 }
}

struct Window {
    id: CGWindowID,
    pid: u32,
    /// Its program's name.
    owner: String,
    bounds: CGRect,
    /// Whether it is on view: neither minimised nor on another desktop.
    shows: bool,
}

/// The windows of programs with a place in the Dock, but mms, front to back as far as they show.
fn windows() -> Vec<Window> {
    let Some(list) = CGWindowListCopyWindowInfo(CGWindowListOption::ExcludeDesktopElements, 0) else {
        return Vec::new();
    };
    // SAFETY: an array of dictionaries with strings for keys, as is said of it.
    let list: Retained<NSArray<NSDictionary<NSString, AnyObject>>> =
        unsafe { Retained::cast_unchecked(Retained::<AnyObject>::from(objc2::rc::Retained::retain(CFRetained::as_ptr(&list).as_ptr().cast::<AnyObject>()).unwrap())) };
    let number = |d: &NSDictionary<NSString, AnyObject>, key: &str| d.objectForKey(&NSString::from_str(key)).and_then(|v| v.downcast::<NSNumber>().ok()).map(|n| n.as_f64());
    let mut out: Vec<Window> = list
        .iter()
        .filter_map(|d| {
            let pid = number(&d, "kCGWindowOwnerPID")? as u32;
            if number(&d, "kCGWindowLayer")? != 0.0 || number(&d, "kCGWindowAlpha")? <= 0.0 || pid == std::process::id() {
                return None;
            }
            let bounds = d.objectForKey(&NSString::from_str("kCGWindowBounds"))?;
            // SAFETY: a rectangle written as a dictionary of numbers.
            let bounds: Retained<NSDictionary<NSString, AnyObject>> = unsafe { Retained::cast_unchecked(bounds) };
            let [x, y, w, h] = ["X", "Y", "Width", "Height"].map(|key| number(&bounds, key).unwrap_or(0.0));
            let shows = number(&d, "kCGWindowIsOnscreen").is_some_and(|on| on != 0.0);
            if w < 2.0 || h < 2.0 || (!shows && (w < HIDDEN_LEAST[0] || h < HIDDEN_LEAST[1] || [w, h] == UNUSED)) {
                return None;
            }
            let owner = d.objectForKey(&NSString::from_str("kCGWindowOwnerName"))?.downcast::<NSString>().ok()?;
            let owner = plain(&owner.to_string());
            let bounds = CGRect { origin: objc2_core_foundation::CGPoint { x, y }, size: objc2_core_foundation::CGSize { width: w, height: h } };
            Some(Window { id: number(&d, "kCGWindowNumber")? as CGWindowID, pid, owner, bounds, shows })
        })
        .collect();
    let mut regular = std::collections::HashMap::new();
    out.retain(|w| {
        *regular
            .entry(w.pid)
            .or_insert_with(|| NSRunningApplication::runningApplicationWithProcessIdentifier(w.pid as i32).is_some_and(|app| app.activationPolicy() == NSApplicationActivationPolicy::Regular))
    });
    out
}

/// The window of `program` to record: the front one on view, or else the largest there is.
fn window_of(windows: Vec<Window>, program: &str) -> Option<Window> {
    let area = |w: &Window| w.bounds.size.width * w.bounds.size.height;
    let mut theirs: Vec<Window> = windows.into_iter().filter(|w| w.owner == program).collect();
    let k = theirs.iter().position(|w| w.shows).or_else(|| (0..theirs.len()).max_by(|a, b| area(&theirs[*a]).total_cmp(&area(&theirs[*b]))))?;
    Some(theirs.swap_remove(k))
}

/// How many pixels a window at `bounds` is, on the screen its middle is on.
fn pixels(bounds: CGRect) -> [usize; 2] {
    let (x, y) = (bounds.origin.x + bounds.size.width / 2.0, bounds.origin.y + bounds.size.height / 2.0);
    let on = |d: &CGDirectDisplayID| {
        let b = CGDisplayBounds(*d);
        (b.origin.x..b.origin.x + b.size.width).contains(&x) && (b.origin.y..b.origin.y + b.size.height).contains(&y)
    };
    let screens = displays();
    let k = screens.iter().find(|d| on(d)).or(screens.first()).map_or(1.0, |d| density(*d));
    [bounds.size.width, bounds.size.height].map(|n| (n * k).round() as usize)
}

pub fn sources() -> Result<Sources, String> {
    usable()?;
    let mut programs: Vec<(String, Vec<u32>)> = Vec::new();
    for w in windows() {
        match programs.iter_mut().find(|(name, _)| *name == w.owner) {
            Some((_, pids)) if pids.contains(&w.pid) => {}
            Some((_, pids)) => pids.push(w.pid),
            None => programs.push((w.owner, vec![w.pid])),
        }
    }
    programs.sort_by_key(|(name, _)| name.to_lowercase());
    programs.iter_mut().for_each(|(_, pids)| pids.sort());
    Ok((displays().len(), programs))
}

/// A picture as it came.
struct Picture(CFRetained<CVPixelBuffer>);
// SAFETY: a picture is only read, under its own lock, and what counts its users may be told from any thread.
unsafe impl Send for Picture {}

/// What a stream hands over.
#[derive(Default)]
struct Latest {
    picture: Mutex<Option<Picture>>,
    came: Condvar,
    /// Why it stopped, if it did.
    stopped: Mutex<Option<String>>,
}

define_class!(
    /// What a stream hands its pictures to.
    // SAFETY: NSObject has no subclassing requirements, and there is no Drop.
    #[unsafe(super(NSObject))]
    #[name = "MmsScreenOutput"]
    #[ivars = Arc<Latest>]
    struct Output;

    unsafe impl NSObjectProtocol for Output {}

    unsafe impl SCStreamOutput for Output {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn took(&self, _: &SCStream, sample: &CMSampleBuffer, _: SCStreamOutputType) {
            // Without one nothing has changed.
            // SAFETY: a live sample buffer.
            if let Some(picture) = unsafe { sample.image_buffer() } {
                *self.ivars().picture.lock().unwrap_or_else(|e| e.into_inner()) = Some(Picture(picture));
                self.ivars().came.notify_all();
            }
        }
    }

    unsafe impl SCStreamDelegate for Output {
        #[unsafe(method(stream:didStopWithError:))]
        fn stopped(&self, _: &SCStream, error: &NSError) {
            *self.ivars().stopped.lock().unwrap_or_else(|e| e.into_inner()) = Some(error.localizedDescription().to_string());
            self.ivars().came.notify_all();
        }
    }
);

/// A stream of a screen or a window, and where its pictures go in what is grabbed.
struct View {
    stream: Retained<SCStream>,
    _output: Retained<Output>,
    _queue: DispatchRetained<DispatchQueue>,
    latest: Arc<Latest>,
    at: [usize; 2],
    size: [usize; 2],
}

impl View {
    fn start(filter: &SCContentFilter, at: [usize; 2], size: [usize; 2]) -> Result<Self, String> {
        let latest = Arc::new(Latest::default());
        let output = Output::alloc().set_ivars(latest.clone());
        // SAFETY: NSObject's init.
        let output: Retained<Output> = unsafe { msg_send![super(output), init] };
        let queue = DispatchQueue::new("mms screen", None);
        let (told, started) = mpsc::channel();
        // SAFETY: the stream is made and started as ScreenCaptureKit asks, on a queue of its own.
        let stream = unsafe {
            let stream = SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), filter, &configuration(size), Some(ProtocolObject::from_ref(&*output)));
            stream.addStreamOutput_type_sampleHandlerQueue_error(ProtocolObject::from_ref(&*output), SCStreamOutputType::Screen, Some(&queue)).map_err(|e| e.localizedDescription().to_string())?;
            stream.startCaptureWithCompletionHandler(Some(&RcBlock::new(move |error: *mut NSError| {
                let _ = told.send(error.as_ref().map(|e| e.localizedDescription().to_string()));
            })));
            stream
        };
        let view = Self { stream, _output: output, _queue: queue, latest, at, size };
        match started.recv_timeout(Duration::from_secs(5)) {
            Ok(None) => Ok(view),
            Ok(Some(e)) => Err(e),
            Err(_) => Err("macOS doesn't answer".into()),
        }
    }

    fn resize(&mut self, size: [usize; 2]) {
        self.size = size;
        // SAFETY: a stream that runs may be told.
        unsafe { self.stream.updateConfiguration_completionHandler(&configuration(size), None) };
    }

    /// Lays the last picture into `out`, which is `whole` large, and gives how large the picture is.
    fn copy(&self, out: &mut [u8], whole: [usize; 2]) -> Result<[usize; 2], String> {
        let picture = self.wait()?;
        let picture = &*picture.0;
        let locked = CVPixelBufferLockFlags::ReadOnly;
        // SAFETY: its pixels are read between locking and unlocking them, within its rows.
        unsafe {
            if CVPixelBufferLockBaseAddress(picture, locked) != 0 {
                return Err("The picture can't be read".into());
            }
            let (w, h, row) = (CVPixelBufferGetWidth(picture), CVPixelBufferGetHeight(picture), CVPixelBufferGetBytesPerRow(picture));
            let from = CVPixelBufferGetBaseAddress(picture).cast::<u8>();
            let (cw, ch) = (w.min(whole[0].saturating_sub(self.at[0])), h.min(whole[1].saturating_sub(self.at[1])));
            if !from.is_null() {
                for y in 0..ch {
                    let to = ((self.at[1] + y) * whole[0] + self.at[0]) * 4;
                    out[to..to + cw * 4].copy_from_slice(std::slice::from_raw_parts(from.add(y * row), cw * 4));
                }
            }
            CVPixelBufferUnlockBaseAddress(picture, locked);
            Ok([w, h])
        }
    }

    /// The last picture, or the first once it comes.
    fn wait(&self) -> Result<Picture, String> {
        let asked = Instant::now();
        let mut picture = self.latest.picture.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(why) = self.latest.stopped.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                return Err(why.clone());
            }
            if let Some(there) = picture.as_ref() {
                return Ok(Picture(there.0.clone()));
            }
            let Some(left) = PATIENCE.checked_sub(asked.elapsed()) else {
                return Err(NOTHING.into());
            };
            picture = self.latest.came.wait_timeout(picture, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        // SAFETY: stopping one that has stopped is only answered with an error.
        unsafe { self.stream.stopCaptureWithCompletionHandler(None) };
    }
}

fn configuration([w, h]: [usize; 2]) -> Retained<SCStreamConfiguration> {
    // SAFETY: values it takes.
    unsafe {
        let c = SCStreamConfiguration::new();
        c.setWidth(w);
        c.setHeight(h);
        c.setPixelFormat(BGRA);
        c.setShowsCursor(true);
        c.setMinimumFrameInterval(CMTime::new(1, FASTEST));
        // macOS 14.
        if c.respondsToSelector(sel!(setIgnoreShadowsSingleWindow:)) {
            c.setIgnoreShadowsSingleWindow(true);
        }
        c
    }
}

/// What ScreenCaptureKit has to record.
fn content() -> Result<Retained<SCShareableContent>, String> {
    struct Sent(Retained<SCShareableContent>);
    // SAFETY: it is a list that is only read, on one thread after the other.
    unsafe impl Send for Sent {}
    let (told, answer) = mpsc::channel();
    let block = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
        // SAFETY: either is there or null.
        let said = unsafe { Retained::retain(content).map(Sent).ok_or_else(|| error.as_ref().map_or("macOS says nothing of the screens".into(), |e| e.localizedDescription().to_string())) };
        let _ = told.send(said);
    });
    // SAFETY: the block takes what it is given.
    unsafe { SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(true, false, &block) };
    answer.recv_timeout(Duration::from_secs(5)).map_err(|_| "macOS doesn't answer".to_string())?.map(|s| s.0)
}

/// Where each of `bounds`, in points with their pixels to a point, goes in one picture of them all, and
/// how large that is: as fine as the finest of them.
fn laid_out(bounds: &[(CGRect, f64)]) -> (Vec<([usize; 2], [usize; 2])>, [usize; 2]) {
    let k = bounds.iter().fold(1.0, |k: f64, b| k.max(b.1));
    let least = |f: &dyn Fn(&CGRect) -> f64| bounds.iter().map(|b| f(&b.0)).fold(f64::INFINITY, f64::min);
    let (left, top) = (least(&|b| b.origin.x), least(&|b| b.origin.y));
    let px = |n: f64| (n * k).round() as usize;
    let places: Vec<_> = bounds.iter().map(|(b, _)| ([px(b.origin.x - left), px(b.origin.y - top)], [px(b.size.width), px(b.size.height)])).collect();
    let whole = [0, 1].map(|axis| places.iter().map(|(at, size)| at[axis] + size[axis]).max().unwrap_or(0));
    (places, whole)
}

pub struct Grabber {
    input: TrackInput,
    views: Vec<View>,
    /// How large what is grabbed is.
    whole: [usize; 2],
    /// The window recorded, and when it was last looked for or at.
    window: Option<CGWindowID>,
    looked: Option<Instant>,
}

impl Grabber {
    pub fn new(input: TrackInput) -> Result<Self, String> {
        usable()?;
        allowed()?;
        let mut grabber = Self { input, views: Vec::new(), whole: [0, 0], window: None, looked: None };
        match input {
            TrackInput::Window(_) => {}
            TrackInput::Screens => grabber.screens(&displays())?,
            TrackInput::Screen(k) => {
                let display = *displays().get(k as usize).ok_or_else(|| format!("There is no screen {}", u16::from(k) + 1))?;
                grabber.screens(&[display])?;
            }
            _ => return Err("Not a screen or a window".into()),
        }
        Ok(grabber)
    }

    fn screens(&mut self, ids: &[CGDirectDisplayID]) -> Result<(), String> {
        let content = content()?;
        let (places, whole) = laid_out(&ids.iter().map(|d| (CGDisplayBounds(*d), density(*d))).collect::<Vec<_>>());
        for (id, (at, size)) in ids.iter().zip(places) {
            // SAFETY: a filter of a screen that is there, leaving nothing out.
            let filter = unsafe {
                let display = content.displays().iter().find(|d| d.displayID() == *id).ok_or("The screen has gone")?;
                SCContentFilter::initWithDisplay_excludingWindows(SCContentFilter::alloc(), &display, &NSArray::new())
            };
            self.views.push(View::start(&filter, at, size)?);
        }
        self.whole = whole;
        Ok(())
    }

    /// Finds the window, and keeps up with it as it is sized.
    fn follow(&mut self, program: &str) -> Result<(), String> {
        let none = || format!("No window of {program} is open");
        if self.looked.is_some_and(|at| at.elapsed() < LOOK) {
            return if self.window.is_some() { Ok(()) } else { Err(none()) };
        }
        self.looked = Some(Instant::now());
        let all = windows();
        if let Some(id) = self.window {
            if let Some(now) = all.iter().find(|w| w.id == id) {
                let size = pixels(now.bounds);
                if let Some(view) = self.views.first_mut().filter(|v| v.size != size) {
                    view.resize(size);
                }
                return Ok(());
            }
            self.views.clear();
            self.window = None;
            return Err(format!("The window of {program} has closed"));
        }
        let found = window_of(all, program).ok_or_else(none)?;
        let content = content()?;
        // SAFETY: a filter of a window that is there.
        let filter = unsafe {
            let window = content.windows().iter().find(|w| w.windowID() == found.id).ok_or_else(none)?;
            SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window)
        };
        self.views = vec![View::start(&filter, [0, 0], pixels(found.bounds))?];
        self.window = Some(found.id);
        Ok(())
    }

    /// The picture as it is now, into `out`: blue, green, red and one byte more for each pixel.
    pub fn grab(&mut self, out: &mut Vec<u8>) -> Result<[usize; 2], String> {
        if let TrackInput::Window(program) = self.input {
            self.follow(program.name())?;
            // A picture from before the window was sized is as large as it was then.
            let view = self.views.first().ok_or(NOTHING)?;
            let picture = view.wait().map_err(|e| if e == NOTHING { format!("The window of {} shows nothing: it may be minimised", program.name()) } else { e })?;
            self.whole = [CVPixelBufferGetWidth(&picture.0), CVPixelBufferGetHeight(&picture.0)];
        }
        let size = self.whole[0] * self.whole[1] * 4;
        if out.len() != size {
            // Where there is no screen it is black.
            out.clear();
            out.resize(size, 0);
        }
        for view in &self.views {
            view.copy(out, self.whole)?;
        }
        Ok(self.whole)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_foundation::{CGPoint, CGSize};

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect { origin: CGPoint { x, y }, size: CGSize { width: w, height: h } }
    }

    #[test]
    fn screens_lie_beside_one_another_as_fine_as_the_finest() {
        let (places, whole) = laid_out(&[(rect(0.0, 0.0, 1512.0, 982.0), 2.0), (rect(-1920.0, -98.0, 1920.0, 1080.0), 1.0)]);
        assert_eq!(places, [([3840, 196], [3024, 1964]), ([0, 0], [3840, 2160])]);
        assert_eq!(whole, [6864, 2160]);
    }

    #[test]
    fn a_programs_front_window_is_taken_or_else_its_largest() {
        let window = |id, owner: &str, w: f64, shows| Window { id, pid: 1, owner: owner.into(), bounds: rect(0.0, 0.0, w, 300.0), shows };
        let some = || vec![window(1, "Other", 900.0, true), window(2, "Notes", 400.0, false), window(3, "Notes", 500.0, true), window(4, "Notes", 800.0, true)];
        assert_eq!(window_of(some(), "Notes").map(|w| w.id), Some(3));
        assert_eq!(window_of(some().into_iter().map(|w| Window { shows: false, ..w }).collect(), "Notes").map(|w| w.id), Some(4));
        assert!(window_of(some(), "Mail").is_none());
    }

    /// What is there now, and how fast it comes: needs leave to record the screen.
    #[test]
    #[ignore]
    fn the_screen_and_a_window_are_recorded() {
        let began = Instant::now();
        let (screens, programs) = sources().unwrap();
        println!("{screens} screens, {programs:?} in {:?}", began.elapsed());
        let began = Instant::now();
        (0..5).for_each(|_| drop(sources().unwrap()));
        println!("{:?} each after that", began.elapsed() / 5);
        let first = std::env::var("MMS_TEST_WINDOW").ok().or(programs.first().map(|p| p.0.clone()));
        for input in [Some(TrackInput::Screen(0)), first.and_then(|p| TrackInput::from_key(&format!("window:{p}")))].into_iter().flatten() {
            let mut grabber = Grabber::new(input).unwrap();
            let mut out = Vec::new();
            let size = grabber.grab(&mut out).unwrap();
            assert_eq!(out.len(), size[0] * size[1] * 4);
            let began = Instant::now();
            for _ in 0..20 {
                grabber.grab(&mut out).unwrap();
            }
            println!("{}: {size:?}, {:?} each", input.label(), began.elapsed() / 20);
            assert!(out.iter().any(|b| *b != out[0]), "there is something to see");
            if let Ok(dir) = std::env::var("MMS_TEST_OUT") {
                let rgb: Vec<u8> = out.chunks(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
                std::fs::write(format!("{dir}/{}.ppm", input.label().replace(' ', "-")), [format!("P6 {} {} 255\n", size[0], size[1]).into_bytes(), rgb].concat()).unwrap();
            }
        }
    }
}
