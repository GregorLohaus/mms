//! Plugins on a thread of their own, for Windows, so that mms goes on drawing and playing while one takes its
//! time: to load, first of all. A plugin there belongs to the thread that loads it, which its windows get
//! their messages on, and that needn't be the one mms draws on, as it has to be on macOS. All of them are on
//! the one thread: plugins of one maker share more than they should.
//!
//! `Aside` is what mms's thread has of it: it tells the other what to do (`Shared::tell`), knows what that
//! last said of its plugins (`Status`), and only waits for it where there is no way around that (`ask`).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_MESSAGE, MSG, MsgWaitForMultipleObjectsEx, PM_NOREMOVE, PM_QS_SENDMESSAGE, PM_REMOVE,
    PeekMessageW, PostMessageW, QS_SENDMESSAGE, RegisterClassW, SetTimer, TranslateMessage, WM_APP, WM_TIMER, WNDCLASSW,
};

use super::offered::Origin;
use super::{Instance, ParamInfo, Place, PluginEvent, PluginHost, PluginInfo, RESTART_POLL, Waker, live_params, used, window};
use crate::audio::dsp::{Block, Context, Expression, NoteOn, PluginProcessor};
use crate::model::{Device, PluginFormat, Project, Uid};

/// How long mms waits for an answer. The plugins' thread may be loading one, or hang in one.
const ANSWER: Duration = Duration::from_secs(10);

/// How long for a preset to be loaded, which may be a library of samples.
const PRESET: Duration = Duration::from_secs(60);

/// How long for the plugins to be gone when mms quits.
const QUIT: Duration = Duration::from_secs(5);

/// What took longer than this was slow: the other plugins get to draw before the next.
const SLOW: Duration = Duration::from_millis(8);

/// How long they get.
const BREATH: Duration = Duration::from_millis(20);

/// How often those that play apart from the song have their turn, at least.
const APART: Duration = Duration::from_millis(50);

const UNANSWERED: &str = "The plugins don't answer: one of them is still loading, or hangs. How they are set is kept as they last told it.";

/// Something for the plugins' thread to do.
type Job = Box<dyn FnOnce(&mut Here) + Send>;

/// An event of the system's, which one waiting for it takes.
struct Event(HANDLE);

unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl Event {
    fn new() -> Self {
        Self(unsafe { CreateEventW(ptr::null(), 0, 0, ptr::null()) })
    }

    fn set(&self) {
        unsafe { SetEvent(self.0) };
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// What both threads have.
struct Shared {
    jobs: Mutex<VecDeque<Job>>,
    /// The plugins' thread's own window, which is told when there is something to do; 0 until it is there.
    window: AtomicIsize,
    /// Whether it was told, and has yet to look.
    told: AtomicBool,
    /// How many jobs it has done.
    done: AtomicU64,
    /// Whether the thread has ended.
    gone: AtomicBool,
    news: Mutex<News>,
    /// Set with each answer.
    answered: Event,
    waker: Waker,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn tell(&self, job: impl FnOnce(&mut Here) + Send + 'static) {
        if self.gone.load(SeqCst) {
            return;
        }
        lock(&self.jobs).push_back(Box::new(job));
        self.call();
    }

    /// Has the plugins' thread look at what there is to do.
    fn call(&self) {
        if !self.told.swap(true, SeqCst) {
            let window = self.window.load(SeqCst);
            // It looks by itself once it is there.
            if window != 0 {
                unsafe { PostMessageW(window as HWND, WM_APP, 0, 0) };
            }
        }
    }

    /// Waits until `done`, but no longer than `limit`; says whether it is. What a plugin's window sends
    /// mms's meanwhile is seen to: the plugin waits for that, and this would for the plugin.
    fn wait(&self, limit: Duration, mut done: impl FnMut() -> bool) -> bool {
        let until = Instant::now() + limit;
        loop {
            if done() {
                return true;
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            unsafe {
                MsgWaitForMultipleObjectsEx(1, &self.answered.0, left.as_millis().clamp(1, 1000) as u32, QS_SENDMESSAGE, 0);
                let mut msg: MSG = std::mem::zeroed();
                PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_NOREMOVE | PM_QS_SENDMESSAGE);
            }
        }
    }
}

/// What the plugins' thread has to say, until mms's takes it.
#[derive(Default)]
struct News {
    status: Option<Status>,
    made: Vec<(Uid, Result<Device, String>)>,
    processors: Vec<Done>,
    events: Vec<(Uid, PluginEvent)>,
    /// The parameters of those that said to read them again.
    params: HashMap<Uid, Vec<ParamInfo>>,
    failed: Vec<String>,
    clicked: Option<Uid>,
}

/// How the plugins are.
#[derive(Clone, Default, PartialEq)]
struct Status {
    loaded: HashMap<Uid, Loaded>,
    errors: HashMap<Uid, String>,
    latencies: HashMap<Uid, u32>,
    restarting: HashSet<Uid>,
}

#[derive(Clone, PartialEq)]
struct Loaded {
    has_editor: bool,
    editor: bool,
    /// How large the editor is that is in mms's window, and whether that can be changed.
    inside: Option<((u32, u32), bool)>,
}

/// A processor that was asked for, or that there is none.
struct Done {
    id: Uid,
    ticket: u64,
    processor: Option<Returned>,
}

/// A processor that goes back to the plugins' thread when it is let go of: with it may go the last there is of
/// a plugin, which is to be shut down there.
struct Returned {
    processor: Option<Box<dyn PluginProcessor>>,
    to: Arc<Shared>,
}

impl Drop for Returned {
    fn drop(&mut self) {
        let processor = self.processor.take();
        self.to.tell(move |_| drop(processor));
    }
}

impl PluginProcessor for Returned {
    fn process(&mut self, ctx: &Context, notes: &[NoteOn], params: &[f32], buf: &mut Block, key: Option<&Block>) {
        if let Some(p) = &mut self.processor {
            p.process(ctx, notes, params, buf, key);
        }
    }

    fn release_all(&mut self) {
        if let Some(p) = &mut self.processor {
            p.release_all();
        }
    }

    fn stop(&mut self) {
        if let Some(p) = &mut self.processor {
            p.stop();
        }
    }

    fn midi(&mut self, message: [u8; 3]) {
        if let Some(p) = &mut self.processor {
            p.midi(message);
        }
    }

    fn expression(&mut self, e: Expression) {
        if let Some(p) = &mut self.processor {
            p.expression(e);
        }
    }

    fn release_timed(&mut self) {
        if let Some(p) = &mut self.processor {
            p.release_timed();
        }
    }
}

// What is on the plugins' thread.

thread_local! {
    /// Borrowed while a plugin is called. One that shows a dialog of its own then has the thread go on with its
    /// messages from in there, and what comes in meanwhile waits until it is done.
    static HERE: RefCell<Option<Here>> = const { RefCell::new(None) };
}

struct Here {
    host: PluginHost,
    shared: Arc<Shared>,
    window: HWND,
    /// Processors asked for, made one at a time once there is nothing else to do.
    wanted: Vec<Wanted>,
    /// What mms was told last.
    status: Status,
    /// What it is yet to be told.
    news: News,
    /// Which have an editor, asked once.
    editors: HashMap<Uid, bool>,
    /// The plugins that play apart from the song, by what they were loaded for.
    apart: HashMap<u64, Vec<Box<dyn Instance>>>,
    quit: bool,
}

struct Wanted {
    device: Device,
    sample_rate: f32,
    ticket: u64,
}

/// Has the plugins' thread do what there is to do, unless it is in the middle of that.
fn work() {
    HERE.with(|here| {
        if let Ok(mut here) = here.try_borrow_mut()
            && let Some(here) = here.as_mut()
        {
            here.turn();
        }
    });
}

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_APP | WM_TIMER => {
            work();
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// Whether keys go to mms whatever plugin has the focus.
static KEYS_KEPT: AtomicBool = AtomicBool::new(false);

/// Gives a message to the window it is for.
fn hand_out(msg: &MSG) {
    if KEYS_KEPT.load(SeqCst) && window::keep_key(msg) {
        return;
    }
    unsafe {
        TranslateMessage(msg);
        DispatchMessageW(msg);
    }
}

/// Lets the plugins' windows have the messages that wait for them.
fn breathe() {
    let until = Instant::now() + BREATH;
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while Instant::now() < until && PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            hand_out(&msg);
        }
    }
}

/// Says that the thread has ended, however it did.
struct Gone(Arc<Shared>);

impl Drop for Gone {
    fn drop(&mut self) {
        self.0.gone.store(true, SeqCst);
        // Those who wait for an answer from these get none.
        let left = std::mem::take(&mut *lock(&self.0.jobs));
        drop(left);
        self.0.answered.set();
        (self.0.waker)();
    }
}

fn run(shared: Arc<Shared>) {
    let _gone = Gone(shared.clone());
    unsafe {
        // As the thread of a program's windows is, for what plugins have dragged and for their dialogs.
        OleInitialize(ptr::null());
        let class: Vec<u16> = "mms-plugins\0".encode_utf16().collect();
        let instance = GetModuleHandleW(ptr::null());
        let wc = WNDCLASSW { lpfnWndProc: Some(procedure), hInstance: instance, lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
        RegisterClassW(&wc);
        let window = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, HWND_MESSAGE, ptr::null_mut(), instance, ptr::null());
        let host = PluginHost::new({
            let shared = shared.clone();
            Arc::new(move || shared.call())
        });
        let here = Here {
            host,
            shared: shared.clone(),
            window,
            wanted: Vec::new(),
            status: Status::default(),
            news: News::default(),
            editors: HashMap::new(),
            apart: HashMap::new(),
            quit: false,
        };
        HERE.with(|h| *h.borrow_mut() = Some(here));
        shared.window.store(window as isize, SeqCst);
        work();
        let mut msg: MSG = std::mem::zeroed();
        while !HERE.with(|h| h.borrow().as_ref().is_none_or(|h| h.quit)) {
            // None is a plugin saying that the program should end, which isn't for it to say.
            if GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
                hand_out(&msg);
            }
        }
        let here = HERE.with(|h| h.borrow_mut().take());
        drop(here);
        DestroyWindow(window);
        OleUninitialize();
    }
}

impl Here {
    fn turn(&mut self) {
        let wait = loop {
            self.shared.told.store(false, SeqCst);
            self.do_jobs();
            if self.quit {
                return;
            }
            let slow = Instant::now();
            self.make();
            let wait = self.idle();
            self.tell();
            // One that restarts is waited for, by the timer.
            let more = !lock(&self.shared.jobs).is_empty() || self.wanted.iter().any(|w| !self.host.restarting.contains(&w.device.id));
            if !more {
                break wait;
            }
            if slow.elapsed() > SLOW {
                breathe();
            }
        };
        let wait = wait.unwrap_or(Duration::from_millis(250)).clamp(Duration::from_millis(10), Duration::from_secs(1));
        unsafe { SetTimer(self.window, 1, wait.as_millis() as u32, None) };
    }

    fn do_jobs(&mut self) {
        while !self.quit {
            let Some(job) = lock(&self.shared.jobs).pop_front() else { return };
            let start = Instant::now();
            job(self);
            self.shared.done.fetch_add(1, SeqCst);
            if start.elapsed() > SLOW {
                self.tell();
                breathe();
            }
        }
    }

    /// Makes one of the processors asked for.
    fn make(&mut self) {
        for at in 0..self.wanted.len() {
            let Wanted { device, sample_rate, .. } = &self.wanted[at];
            let id = device.id;
            let processor = self.host.processor(device, *sample_rate);
            // The engine has yet to let go of the one it had.
            if processor.is_none() && self.host.restarting.contains(&id) {
                continue;
            }
            let Wanted { device, ticket, .. } = self.wanted.remove(at);
            if let Some(slot) = self.host.slots.get_mut(&id) {
                // Its state has the parameters as they were when it was asked for. What was changed while it
                // loaded is then what differs.
                for param in &device.params {
                    slot.pushed.entry(param.id).or_insert_with(|| param.denormalize(param.value) as f64);
                }
            }
            let processor = processor.map(|p| Returned { processor: Some(p), to: self.shared.clone() });
            self.news.processors.push(Done { id, ticket, processor });
            return;
        }
    }

    fn idle(&mut self) -> Option<Duration> {
        let (events, wait) = self.host.idle();
        for (id, event) in events {
            if matches!(event, PluginEvent::Rescan)
                && let Some(params) = self.host.rescan_params(id)
            {
                self.news.params.insert(id, params);
            }
            self.news.events.push((id, event));
        }
        self.news.clicked = self.host.take_clicked().or(self.news.clicked);
        // One still loading may wait for its turn here.
        self.apart.values_mut().flatten().for_each(|instance| _ = instance.idle(&mut Vec::new()));
        if self.apart.is_empty() { wait } else { Some(wait.map_or(APART, |wait| wait.min(APART))) }
    }

    fn look(&mut self) -> Status {
        let PluginHost { slots, desktop, errors, latencies, restarting, .. } = &mut self.host;
        self.editors.retain(|id, _| slots.contains_key(id));
        let loaded = slots.iter_mut().map(|(id, slot)| {
            let has_editor = *self.editors.entry(*id).or_insert_with(|| slot.instance.has_editor());
            let inside = slot.editor.as_ref().and_then(|e| Some((desktop.as_ref()?.inside(e.window)?, e.resizable)));
            (*id, Loaded { has_editor, editor: slot.editor.is_some(), inside })
        });
        Status { loaded: loaded.collect(), errors: errors.clone(), latencies: latencies.clone(), restarting: restarting.clone() }
    }

    /// Tells mms what is new.
    fn tell(&mut self) {
        let status = self.look();
        let changed = status != self.status;
        let mut new = std::mem::take(&mut self.news);
        if !changed && new.made.is_empty() && new.processors.is_empty() && new.events.is_empty() && new.failed.is_empty() && new.clicked.is_none() {
            return;
        }
        let mut news = lock(&self.shared.news);
        if changed {
            self.status = status.clone();
            news.status = Some(status);
        }
        news.made.append(&mut new.made);
        news.processors.append(&mut new.processors);
        news.events.append(&mut new.events);
        news.params.extend(new.params);
        news.failed.append(&mut new.failed);
        news.clicked = new.clicked.or(news.clicked);
        drop(news);
        (self.shared.waker)();
    }
}

// What is on mms's.

pub struct Aside {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
    status: Status,
    /// Devices being made, which the project hasn't yet.
    begun: HashSet<Uid>,
    made: VecDeque<(Uid, Result<Device, String>)>,
    /// The processors asked for that have yet to come, each with which asking it was and its sample rate.
    coming: HashMap<Uid, (u64, f32)>,
    tickets: u64,
    ready: HashMap<Uid, (f32, Returned)>,
    /// Those that couldn't be had, not asked for again until something changed (`retry`).
    without: HashSet<Uid>,
    reloads: Vec<Uid>,
    /// The parameters as the plugins were told them or told them last.
    pushed: HashMap<Uid, Vec<(u32, f64)>>,
    /// Those the plugins' thread was told to keep.
    kept: HashSet<Uid>,
    /// The editors told to close that haven't said so yet.
    closing: HashSet<Uid>,
    placed: HashMap<Uid, Option<Place>>,
    clicked: Option<Uid>,
    events: Vec<(Uid, PluginEvent)>,
    params: HashMap<Uid, Vec<ParamInfo>>,
    failed: Vec<String>,
    /// The states they were last seen in.
    states: HashMap<Uid, Arc<[u8]>>,
    /// How many jobs were done when one wasn't answered in time.
    hung: Option<u64>,
    /// What a song that is being made ready to be played apart from the one in front takes its processors from.
    apart: Option<Set>,
}

impl Aside {
    pub fn new(waker: Waker) -> Self {
        let shared = Arc::new(Shared {
            jobs: Mutex::default(),
            window: AtomicIsize::new(0),
            told: AtomicBool::new(false),
            done: AtomicU64::new(0),
            gone: AtomicBool::new(false),
            news: Mutex::default(),
            answered: Event::new(),
            waker,
        });
        let theirs = shared.clone();
        // As much stack as plugins can count on where they are on a program's first thread, and more.
        let thread = std::thread::Builder::new().name("plugins".into()).stack_size(8 << 20).spawn(move || run(theirs));
        if thread.is_err() {
            shared.gone.store(true, SeqCst);
        }
        Self {
            shared,
            thread: thread.ok(),
            status: Status::default(),
            begun: HashSet::new(),
            made: VecDeque::new(),
            coming: HashMap::new(),
            tickets: 0,
            ready: HashMap::new(),
            without: HashSet::new(),
            reloads: Vec::new(),
            pushed: HashMap::new(),
            kept: HashSet::new(),
            closing: HashSet::new(),
            placed: HashMap::new(),
            clicked: None,
            events: Vec::new(),
            params: HashMap::new(),
            failed: Vec::new(),
            states: HashMap::new(),
            hung: None,
            apart: None,
        }
    }

    fn tell(&self, job: impl FnOnce(&mut Here) + Send + 'static) {
        self.shared.tell(job);
    }

    /// Asks something of the plugins and waits for the answer. None if there is none in time, and at once from
    /// then on until the plugins' thread does something again.
    fn ask<R: Send + 'static>(&mut self, limit: Duration, what: impl FnOnce(&mut Here) -> R + Send + 'static) -> Option<R> {
        if self.hangs() {
            return None;
        }
        self.hung = None;
        let (tx, rx) = std::sync::mpsc::channel();
        let shared = self.shared.clone();
        self.tell(move |here| {
            let _ = tx.send(what(here));
            shared.answered.set();
        });
        let mut answer = None;
        let come = self.shared.wait(limit, || match rx.try_recv() {
            Ok(a) => {
                answer = Some(a);
                true
            }
            Err(e) => e == std::sync::mpsc::TryRecvError::Disconnected,
        });
        if !come {
            self.hung = Some(self.shared.done.load(SeqCst));
        }
        answer
    }

    /// Waits until the plugins' thread has done all it was told; says whether it has.
    pub fn settle(&mut self) -> bool {
        self.shared.gone.load(SeqCst) || self.ask(QUIT, |_| ()).is_some()
    }

    /// Takes in what the plugins' thread has said.
    fn gather(&mut self) {
        let news = std::mem::take(&mut *lock(&self.shared.news));
        if let Some(status) = news.status {
            self.closing.retain(|id| status.loaded.get(id).is_some_and(|l| l.editor));
            self.placed.retain(|id, _| status.loaded.get(id).is_some_and(|l| l.editor));
            self.pushed.retain(|id, _| status.loaded.contains_key(id));
            self.status = status;
        }
        self.made.extend(news.made);
        for Done { id, ticket, processor } in news.processors {
            // Not one that has been asked for anew since, or isn't wanted any more.
            let Some((_, sample_rate)) = self.coming.get(&id).copied().filter(|c| c.0 == ticket) else { continue };
            self.coming.remove(&id);
            match processor {
                Some(processor) => {
                    self.ready.insert(id, (sample_rate, processor));
                    self.reloads.push(id);
                }
                None => {
                    self.without.insert(id);
                }
            }
        }
        for (id, event) in &news.events {
            if let PluginEvent::Value { id: param, plain } = event
                && let Some(pushed) = self.pushed.get_mut(id).and_then(|p| p.iter_mut().find(|p| p.0 == *param))
            {
                pushed.1 = *plain;
            }
        }
        self.events.extend(news.events);
        self.params.extend(news.params);
        self.failed.extend(news.failed);
        self.clicked = news.clicked.or(self.clicked);
    }

    pub fn begin(&mut self, id: Uid, info: PluginInfo) {
        self.begun.insert(id);
        self.tell(move |here| {
            let made = here.host.create_device(id, &info);
            here.news.made.push((id, made));
        });
    }

    pub fn next_made(&mut self) -> Option<(Uid, Result<Device, String>)> {
        self.gather();
        let made = self.made.pop_front()?;
        self.begun.remove(&made.0);
        Some(made)
    }

    pub fn forget(&mut self, id: Uid) {
        self.begun.remove(&id);
        self.made.retain(|m| m.0 != id);
        self.drop_plugin(id);
        self.tell(move |here| {
            here.host.unload(id);
            here.host.graveyard.remove(&id);
        });
    }

    fn drop_plugin(&mut self, id: Uid) {
        self.coming.remove(&id);
        self.ready.remove(&id);
        self.without.remove(&id);
        self.pushed.remove(&id);
    }

    pub fn loading(&self, id: Uid) -> bool {
        self.coming.contains_key(&id) && !self.loaded(id)
    }

    pub fn hangs(&self) -> bool {
        self.hung.is_some_and(|at| at == self.shared.done.load(SeqCst)) || self.shared.gone.load(SeqCst)
    }

    pub fn busy(&self) -> bool {
        !self.begun.is_empty() || !self.coming.is_empty() || self.hangs()
    }

    pub fn error(&self, id: Uid) -> Option<&String> {
        self.status.errors.get(&id)
    }

    pub fn take_failed(&mut self) -> Vec<String> {
        std::mem::take(&mut self.failed)
    }

    pub fn reload(&mut self, id: Uid) {
        self.drop_plugin(id);
        self.reloads.push(id);
        self.tell(move |here| {
            here.host.reload(id);
            here.host.take_reloads();
        });
    }

    pub fn take_reloads(&mut self) -> Vec<Uid> {
        self.gather();
        std::mem::take(&mut self.reloads)
    }

    /// Has those asked for again that couldn't be had: something changed that may have been why.
    pub fn retry(&mut self) {
        self.without.clear();
    }

    pub fn restarting(&self) -> impl Iterator<Item = Uid> + '_ {
        self.status.restarting.iter().copied()
    }

    pub fn latency(&self, id: Uid) -> u32 {
        let latencies = self.apart.as_ref().map_or(&self.status.latencies, |a| &a.latencies);
        latencies.get(&id).copied().unwrap_or(0)
    }

    pub fn retain(&mut self, project: &Project) {
        let mut live = used(project);
        live.extend(self.begun.iter().chain(self.made.iter().map(|m| &m.0)));
        self.coming.retain(|id, _| live.contains(id));
        self.ready.retain(|id, _| live.contains(id));
        self.without.retain(|id| live.contains(id));
        self.states.retain(|id, _| live.contains(id));
        if live != self.kept {
            self.kept.clone_from(&live);
            self.tell(move |here| {
                here.wanted.retain(|w| live.contains(&w.device.id));
                here.host.keep(&live);
            });
        }
    }

    /// The processor of `device` if it is there. If it isn't, it is asked for, and `take_reloads` says when it is.
    pub fn processor(&mut self, device: &Device, sample_rate: f32) -> Option<Box<dyn PluginProcessor>> {
        let id = device.id;
        if let Some(apart) = &mut self.apart {
            return apart.processors.remove(&id).map(|p| Box::new(p) as _);
        }
        if let Some((_, processor)) = self.ready.remove(&id).filter(|r| r.0 == sample_rate) {
            return Some(Box::new(processor));
        }
        if self.without.contains(&id) || self.coming.get(&id).is_some_and(|c| c.1 == sample_rate) {
            return None;
        }
        self.tickets += 1;
        let ticket = self.tickets;
        self.coming.insert(id, (ticket, sample_rate));
        let device = device.clone();
        self.tell(move |here| {
            here.wanted.retain(|w| w.device.id != id);
            here.wanted.push(Wanted { device, sample_rate, ticket });
        });
        None
    }

    pub fn loaded(&self, id: Uid) -> bool {
        self.status.loaded.contains_key(&id)
    }

    pub fn has_editor(&self, id: Uid) -> bool {
        self.status.loaded.get(&id).is_some_and(|l| l.has_editor)
    }

    pub fn editor_open(&self, id: Uid) -> bool {
        self.status.loaded.get(&id).is_some_and(|l| l.editor) && !self.closing.contains(&id)
    }

    pub fn open_editors(&self) -> Vec<Uid> {
        self.status.loaded.keys().copied().filter(|id| self.editor_open(*id)).collect()
    }

    pub fn editors_inside(&self) -> Vec<(Uid, (u32, u32), bool)> {
        let mut open: Vec<_> = self.status.loaded.iter().filter(|(id, _)| !self.closing.contains(id)).filter_map(|(id, l)| l.inside.map(|(size, resizable)| (*id, size, resizable))).collect();
        open.sort_by_key(|(id, ..)| *id);
        open
    }

    pub fn open_editor(&mut self, id: Uid, title: &str) -> Result<(), String> {
        if !self.loaded(id) {
            return Err(if self.loading(id) { "The plugin is still loading" } else { "Plugin is not loaded" }.into());
        }
        self.closing.remove(&id);
        let title = title.to_string();
        self.tell(move |here| {
            if let Err(e) = here.host.open_editor(id, &title) {
                here.news.failed.push(e);
            }
        });
        Ok(())
    }

    pub fn close_editor(&mut self, id: Uid) {
        if self.editor_open(id) {
            self.closing.insert(id);
            self.placed.remove(&id);
            self.tell(move |here| here.host.close_editor(id));
        }
    }

    pub fn place_editor(&mut self, id: Uid, place: Option<Place>) {
        if self.placed.get(&id) != Some(&place) {
            self.placed.insert(id, place.clone());
            self.tell(move |here| here.host.place_editor(id, place));
        }
    }

    pub fn resize_editor(&self, id: Uid, width: u32, height: u32) {
        self.tell(move |here| here.host.resize_editor(id, width, height));
    }

    pub fn take_keyboard(&self) {
        // Only the plugins' thread takes it from one of its windows, or mms would wait until that had said yes.
        if self.status.loaded.values().any(|l| l.inside.is_some()) {
            self.tell(|here| here.host.take_keyboard());
        }
    }

    pub fn keep_keys(&self, keep: bool) {
        KEYS_KEPT.store(keep, SeqCst);
    }

    pub fn take_clicked(&mut self) -> Option<Uid> {
        self.gather();
        self.clicked.take()
    }

    pub fn idle(&mut self) -> (Vec<(Uid, PluginEvent)>, Option<Duration>) {
        self.gather();
        // The engine lets go of the processor of one that restarts as mms draws.
        (std::mem::take(&mut self.events), (!self.status.restarting.is_empty()).then_some(RESTART_POLL))
    }

    pub fn push_params(&mut self, project: &Project, playhead: f64) {
        let mut all = Vec::new();
        for track in project.with_master() {
            for device in track.devices.iter().filter(|d| d.plugin.is_some() && self.status.loaded.contains_key(&d.id)) {
                let pushed = self.pushed.entry(device.id).or_default();
                let mut new = Vec::new();
                for (at, (id, plain)) in live_params(track, device, playhead).enumerate() {
                    match pushed.get_mut(at) {
                        Some(was) if was.0 == id && (was.1 - plain).abs() <= 1e-9 => continue,
                        Some(was) => *was = (id, plain),
                        None => pushed.push((id, plain)),
                    }
                    new.push((id, plain));
                }
                if !new.is_empty() {
                    all.push((device.id, new));
                }
            }
        }
        if !all.is_empty() {
            self.tell(move |here| all.into_iter().for_each(|(id, values)| here.host.push(id, values)));
        }
    }

    pub fn with_states(&mut self, project: &Project) -> Project {
        let mut project = project.clone();
        self.gather();
        if self.status.loaded.is_empty() {
            return project;
        }
        let states = self.ask(ANSWER, |here| {
            let states = here.host.slots.iter_mut().filter_map(|(id, slot)| Some((*id, Arc::from(slot.instance.save_state()?))));
            states.collect::<HashMap<Uid, Arc<[u8]>>>()
        });
        match states {
            Some(states) => self.states = states,
            None => self.failed.push(UNANSWERED.into()),
        }
        for device in project.with_master_mut().flat_map(|t| &mut t.devices) {
            if let (Some(plugin), Some(state)) = (&mut device.plugin, self.states.get(&device.id)) {
                plugin.state = Some(state.clone());
            }
        }
        project
    }

    pub fn state(&mut self, id: Uid) -> Option<Vec<u8>> {
        if !self.loaded(id) {
            return None;
        }
        let state = self.ask(ANSWER, move |here| here.host.state(id));
        if state.is_none() {
            self.failed.push(UNANSWERED.into());
        }
        state?
    }

    pub fn set_state(&mut self, id: Uid, state: &Arc<[u8]>) {
        self.pushed.remove(&id);
        self.states.insert(id, state.clone());
        let state = state.clone();
        self.tell(move |here| here.host.set_state(id, &state));
    }

    /// Has a plugin loaded with a preset by `what`, and reads its parameters after it.
    fn set_to(&mut self, id: Uid, what: impl FnOnce(&mut PluginHost) -> Result<Vec<u8>, String> + Send + 'static) -> Result<Vec<u8>, String> {
        let done = self.ask(PRESET, move |here| (what(&mut here.host), here.host.rescan_params(id)));
        let (before, params) = done.ok_or("The plugin doesn't answer")?;
        self.pushed.remove(&id);
        self.states.remove(&id);
        self.params.extend(params.map(|p| (id, p)));
        before
    }

    pub fn load_state(&mut self, id: Uid, state: &[u8]) -> Result<Vec<u8>, String> {
        let state = state.to_vec();
        self.set_to(id, move |host| host.load_state(id, &state))
    }

    pub fn load_offered(&mut self, id: Uid, preset: &Origin) -> Result<Vec<u8>, String> {
        let preset = preset.clone();
        self.set_to(id, move |host| host.load_offered(id, &preset))
    }

    pub fn rescan_params(&mut self, id: Uid) -> Option<Vec<ParamInfo>> {
        // Read already, with what said so.
        self.params.remove(&id).or_else(|| self.ask(ANSWER, move |here| here.host.rescan_params(id))?)
    }

    pub fn unload_all(&mut self) -> HashMap<Uid, Arc<[u8]>> {
        for id in self.begun.drain() {
            self.shared.tell(move |here| here.host.unload(id));
        }
        self.ready.clear();
        let states = self.ask(ANSWER, |here| {
            here.wanted.clear();
            let states = here.host.unload_all();
            // What was new of them isn't any more.
            here.news = News::default();
            states
        });
        // Nor what was said and not yet taken in.
        self.gather();
        self.status = Status::default();
        self.made.clear();
        self.coming.clear();
        self.ready.clear();
        self.without.clear();
        self.reloads.clear();
        self.pushed.clear();
        self.kept.clear();
        self.closing.clear();
        self.placed.clear();
        self.clicked = None;
        self.events.clear();
        self.params.clear();
        let last = std::mem::take(&mut self.states);
        states.unwrap_or_else(|| {
            self.failed.push(UNANSWERED.into());
            last
        })
    }

    pub fn restore(&mut self, states: HashMap<Uid, Arc<[u8]>>) {
        self.tell(move |here| here.host.restore(states));
    }

    /// Loads the plugins of `project` once more, to be played apart from the song.
    pub fn load_apart(&mut self, project: &Project, sample_rate: f32) -> Apart {
        self.tickets += 1;
        let devices: Vec<Device> = project.with_master().flat_map(|t| &t.devices).filter(|d| d.plugin.as_ref().is_some_and(|p| p.format != PluginFormat::Ofx)).cloned().collect();
        let apart = Apart { key: self.tickets, left: Arc::new(AtomicUsize::new(devices.len())), set: Arc::default(), shared: self.shared.clone() };
        let key = apart.key;
        for device in devices {
            // Gone with what it was for, it isn't loaded.
            let (set, left) = (Arc::downgrade(&apart.set), Arc::downgrade(&apart.left));
            self.tell(move |here| {
                let (Some(set), Some(left)) = (set.upgrade(), left.upgrade()) else { return };
                if let Some(alone) = here.host.load_alone(&device, sample_rate) {
                    if let Some(processor) = alone.processor {
                        let mut set = lock(&set);
                        set.processors.insert(device.id, Returned { processor: Some(processor), to: here.shared.clone() });
                        set.latencies.insert(device.id, alone.latency);
                    }
                    here.apart.entry(key).or_default().push(alone.instance);
                }
                left.fetch_sub(1, SeqCst);
                here.shared.answered.set();
                (here.shared.waker)();
            });
        }
        apart
    }

    pub fn begin_apart(&mut self, apart: &Apart) {
        self.apart = Some(std::mem::take(&mut *lock(&apart.set)));
    }

    pub fn end_apart(&mut self) {
        self.apart = None;
    }

    /// Does `what` on the plugins' thread, for tests.
    #[cfg(test)]
    pub fn on_host<R: Send + 'static>(&mut self, what: impl FnOnce(&mut PluginHost) -> R + Send + 'static) -> R {
        self.ask(ANSWER, move |here| what(&mut here.host)).expect("the plugins' thread answers")
    }
}

impl Drop for Aside {
    fn drop(&mut self) {
        self.ready.clear();
        self.shared.tell(|here| here.quit = true);
        let shared = self.shared.clone();
        if let Some(thread) = self.thread.take()
            && shared.wait(QUIT, || shared.gone.load(SeqCst))
        {
            let _ = thread.join();
        }
    }
}

#[derive(Default)]
struct Set {
    processors: HashMap<Uid, Returned>,
    latencies: HashMap<Uid, u32>,
}

/// Plugins loaded to be played apart from the song, which go with it.
pub struct Apart {
    key: u64,
    /// How many are yet to load.
    left: Arc<AtomicUsize>,
    set: Arc<Mutex<Set>>,
    shared: Arc<Shared>,
}

impl Apart {
    pub fn left(&self) -> usize {
        if self.shared.gone.load(SeqCst) { 0 } else { self.left.load(SeqCst) }
    }

    pub fn wait(&self) {
        self.shared.wait(Duration::MAX / 4, || self.left() == 0);
    }
}

impl Drop for Apart {
    fn drop(&mut self) {
        let key = self.key;
        self.shared.tell(move |here| drop(here.apart.remove(&key)));
    }
}

#[cfg(test)]
mod tests {
    use super::super::fake::{self, Fake, Sound};
    use super::super::plugins::Plugins;
    use super::*;

    const RATE: f32 = 48_000.0;

    fn aside() -> Aside {
        Aside::new(Arc::new(|| {}))
    }

    fn song() -> Project {
        let mut project = Project::empty();
        project.add_track("Lead");
        project
    }

    /// Waits for what the plugins' thread does by itself.
    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(20), "{what} never happened");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// A project with a plugin of the tests' own on its first track, loaded there.
    fn with_fake(aside: &mut Aside) -> (Project, Device, Fake) {
        let mut project = song();
        let id = project.new_id();
        let (device, fake) = aside.on_host(move |host| fake::load(host, id, PluginFormat::Clap, "com.example.aside"));
        project.tracks[0].devices.push(device.clone());
        until("its loading", || {
            aside.gather();
            aside.loaded(id)
        });
        aside.retain(&project);
        (project, device, fake)
    }

    #[test]
    fn a_processor_is_asked_for_once_and_said_to_be_there() {
        let mut aside = aside();
        let (_, device, _) = with_fake(&mut aside);
        assert!(aside.processor(&device, RATE).is_none(), "not at once");
        assert!(aside.processor(&device, RATE).is_none());
        until("its processor", || aside.take_reloads() == [device.id]);
        assert!(aside.processor(&device, RATE).is_some());
        assert!(aside.take_reloads().is_empty(), "asked for twice, it is made once");
        // At another rate it takes another.
        assert!(aside.processor(&device, RATE * 2.0).is_none());
        until("that at another rate", || aside.take_reloads() == [device.id]);
        assert!(aside.processor(&device, RATE * 2.0).is_some());
    }

    #[test]
    fn mms_goes_on_while_a_plugin_takes_its_time() {
        let mut aside = aside();
        let (mut project, mut device, _) = with_fake(&mut aside);
        let (go, held) = std::sync::mpsc::channel::<()>();
        aside.tell(move |_| held.recv().unwrap());
        let start = Instant::now();
        device.id = project.new_id();
        project.tracks[0].devices.push(device.clone());
        for beat in 0..100 {
            assert!(aside.processor(&device, RATE).is_none());
            aside.retain(&project);
            aside.push_params(&project, beat as f64);
            aside.idle();
            aside.take_reloads();
            aside.take_keyboard();
            assert!(aside.next_made().is_none());
        }
        assert!(aside.loading(device.id), "and says that it loads");
        let took = start.elapsed();
        go.send(()).unwrap();
        assert!(took < Duration::from_secs(1), "a hundred frames took {took:?}");
    }

    #[test]
    fn a_plugin_that_doesnt_answer_is_waited_for_once() {
        let mut aside = aside();
        with_fake(&mut aside);
        let (go, held) = std::sync::mpsc::channel::<()>();
        aside.tell(move |_| held.recv().unwrap());
        assert_eq!(aside.ask(Duration::from_millis(50), |_| 1), None);
        let start = Instant::now();
        assert_eq!(aside.ask(Duration::from_secs(10), |_| 2), None, "nor now, when nothing has moved");
        assert!(start.elapsed() < Duration::from_secs(5), "and that is known");
        go.send(()).unwrap();
        until("an answer", || aside.ask(Duration::from_secs(10), |_| 3) == Some(3));
    }

    #[test]
    fn what_a_plugin_sends_mms_while_that_waits_for_it_arrives() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SMTO_NORMAL, SendMessageTimeoutW, WM_NULL};
        let mut aside = aside();
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let window = unsafe { CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, HWND_MESSAGE, ptr::null_mut(), ptr::null_mut(), ptr::null()) } as isize;
        assert_ne!(window, 0);
        let arrived = aside.ask(Duration::from_secs(20), move |_| unsafe { SendMessageTimeoutW(window as HWND, WM_NULL, 0, 0, SMTO_NORMAL, 10_000, ptr::null_mut()) } != 0);
        unsafe { DestroyWindow(window as HWND) };
        assert_eq!(arrived, Some(true));
    }

    #[test]
    fn a_processor_goes_back_to_the_plugins_thread() {
        struct Tells(std::sync::mpsc::Sender<Option<String>>);
        impl Drop for Tells {
            fn drop(&mut self) {
                let _ = self.0.send(std::thread::current().name().map(str::to_string));
            }
        }
        impl PluginProcessor for Tells {
            fn process(&mut self, _: &Context, _: &[NoteOn], _: &[f32], _: &mut Block, _: Option<&Block>) {}
            fn release_all(&mut self) {}
            fn stop(&mut self) {}
        }
        let aside = aside();
        let (tx, rx) = std::sync::mpsc::channel();
        drop(Returned { processor: Some(Box::new(Tells(tx))), to: aside.shared.clone() });
        assert_eq!(rx.recv_timeout(Duration::from_secs(20)).unwrap().as_deref(), Some("plugins"));
    }

    #[test]
    fn a_plugin_has_the_projects_parameters_and_says_its_own() {
        let mut aside = aside();
        let (mut project, device, fake) = with_fake(&mut aside);
        let cutoff = |fake: &Fake| fake.sound.lock().unwrap().cutoff;
        // It is as the project has it to begin with.
        aside.push_params(&project, 0.0);
        project.tracks[0].devices.last_mut().unwrap().params[0].value = 0.25;
        aside.push_params(&project, 0.0);
        assert!(aside.settle());
        assert_eq!(cutoff(&fake), 0.25);
        // As someone turns a knob in its window: said once, and not said back to it.
        fake.sound.lock().unwrap().cutoff = 0.75;
        aside.on_host(move |host| host.stand_still(device.id));
        fake.says.lock().unwrap().push(PluginEvent::Value { id: 7, plain: 0.75 });
        aside.shared.call();
        let mut said = Vec::new();
        until("what it says", || {
            said.extend(aside.idle().0);
            !said.is_empty()
        });
        assert!(matches!(said[..], [(id, PluginEvent::Value { id: 7, plain: 0.75 })] if id == device.id));
        project.tracks[0].devices.last_mut().unwrap().params[0].value = 0.75;
        fake.sound.lock().unwrap().cutoff = 0.8;
        aside.push_params(&project, 0.0);
        assert!(aside.settle());
        assert_eq!(cutoff(&fake), 0.8);
    }

    #[test]
    fn states_come_with_a_project_and_are_kept_while_it_is_away() {
        let mut aside = aside();
        let (project, device, fake) = with_fake(&mut aside);
        *fake.sound.lock().unwrap() = Sound { cutoff: 0.3, patch: "Growl".into() };
        let saved = aside.with_states(&project);
        let state = |p: &Project| p.tracks[0].devices.last().unwrap().plugin.as_ref().unwrap().state.clone();
        assert_eq!(state(&saved).as_deref(), Some(&fake::state(0.3, "Growl")[..]));
        assert_eq!(aside.state(device.id), Some(fake::state(0.3, "Growl")));
        // One that hangs then costs what was new since, not the whole of it.
        let (go, held) = std::sync::mpsc::channel::<()>();
        aside.tell(move |_| held.recv().unwrap());
        assert_eq!(aside.ask(Duration::from_millis(20), |_| ()), None);
        assert_eq!(state(&aside.with_states(&project)), state(&saved));
        assert_eq!(aside.take_failed(), [UNANSWERED]);
        go.send(()).unwrap();
        until("an answer", || aside.settle());
        let away = aside.unload_all();
        assert_eq!(away.get(&device.id).map(|s| &s[..]), Some(&fake::state(0.3, "Growl")[..]));
        assert!(!aside.loaded(device.id));
    }

    #[test]
    fn one_that_cant_be_loaded_says_why_and_isnt_tried_over_and_over() {
        let mut aside = aside();
        let mut project = song();
        let id = project.new_id();
        let mut device = Device::create("EQ", id).unwrap();
        device.plugin = Some(crate::model::PluginRef { format: PluginFormat::Clap, id: "com.example.nowhere".into(), path: "/nowhere.clap".into(), state: None });
        project.tracks[0].devices.push(device.clone());
        aside.retain(&project);
        assert!(aside.processor(&device, RATE).is_none());
        until("why not", || {
            aside.gather();
            aside.error(id).is_some()
        });
        assert!(!aside.loading(id));
        let asked = aside.tickets;
        assert!(aside.processor(&device, RATE).is_none());
        assert_eq!(aside.tickets, asked);
        aside.retry();
        assert!(aside.processor(&device, RATE).is_none());
        assert_eq!(aside.tickets, asked + 1, "once more, now that something has changed");
        // Nor is one there to be added.
        let info = PluginInfo { path: "/nowhere.clap".into(), id: "com.example.nowhere".into(), name: "Nowhere".into(), vendor: String::new(), format: PluginFormat::Clap, instrument: false };
        aside.begin(Uid(900), info);
        let mut made = None;
        until("its not being made", || {
            made = aside.next_made();
            made.is_some()
        });
        assert!(matches!(made, Some((Uid(900), Err(_)))));
    }

    #[test]
    fn plugins_apart_from_the_song_are_all_waited_for() {
        let mut plugins = Plugins::aside(Arc::new(|| {}));
        let mut project = song();
        for name in ["one", "two"] {
            let mut device = Device::create("EQ", project.new_id()).unwrap();
            device.plugin = Some(crate::model::PluginRef { format: PluginFormat::Clap, id: name.into(), path: "/nowhere.clap".into(), state: None });
            project.tracks[0].devices.push(device);
        }
        let mut apart = plugins.apart(&project, RATE);
        apart.wait();
        assert_eq!(apart.left(), 0, "those that can't be loaded too");
        plugins.begin_apart(&apart);
        assert!(plugins.processor(&project.tracks[0].devices[0], RATE).is_none());
        plugins.end_apart(&mut apart);
    }

    #[test]
    fn the_thread_ends_with_mms() {
        let mut aside = aside();
        let (_, _, fake) = with_fake(&mut aside);
        let shared = aside.shared.clone();
        drop(aside);
        assert!(shared.gone.load(SeqCst));
        assert_eq!(Arc::strong_count(&fake.sound), 1, "its plugins gone with it");
    }
}
