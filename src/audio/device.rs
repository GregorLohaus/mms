//! Opening what the engine plays on, asking what there is, and showing an ASIO driver's own window. A driver may
//! take seconds for each, so on Windows all of it is done on a thread of its own, and mms goes on drawing
//! meanwhile. An ASIO driver belongs to the thread that loads it, too, and its window needs that to see to its
//! messages. Elsewhere it is done at once.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use cpal::HostId;

use super::{Opened, Playing, Settings, capture};

/// How long mms waits, when it quits, for what plays to be let go of.
const QUIT: Duration = Duration::from_secs(5);

/// The devices of a host, by their names.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Devices {
    pub outputs: Vec<String>,
    pub inputs: Vec<String>,
}

/// What came of what was asked for.
pub enum News {
    /// What was opened, by which opening it was.
    Opened(u64, Result<Box<Opened>, String>),
    Listed(HostId, Devices),
    /// A driver's window couldn't be shown.
    #[cfg(all(windows, feature = "asio"))]
    NoPanel(String),
}

/// Opens what the settings say to, on the drivers' thread: what plays, which stays there, and the engine's ends
/// of it.
pub type Open = Box<dyn FnOnce(&Settings) -> Result<(Playing, Opened), String> + Send>;

#[cfg(windows)]
type Job = Box<dyn FnOnce(&mut Here) + Send>;

/// What both threads have.
struct Shared {
    news: Mutex<Vec<News>>,
    /// The last opening that was asked for. One before it that hasn't begun is left out.
    wanted: AtomicU64,
    /// How many jobs are yet to be done.
    left: AtomicUsize,
    waker: super::Waker,
}

impl Shared {
    fn say(&self, news: News) {
        self.news.lock().unwrap_or_else(PoisonError::into_inner).push(news);
        (self.waker)();
    }
}

/// What is on the drivers' thread.
#[derive(Default)]
struct Here {
    playing: Option<Playing>,
    /// The ASIO driver whose window is open while nothing plays on it.
    #[cfg(all(windows, feature = "asio"))]
    panel: Option<super::asio::Loaded>,
}

impl Here {
    fn close(&mut self) {
        self.playing = None;
        #[cfg(all(windows, feature = "asio"))]
        {
            self.panel = None;
        }
    }
}

enum At {
    Here(Here),
    #[cfg(windows)]
    Aside(aside::Thread),
}

pub struct Drivers {
    shared: Arc<Shared>,
    at: At,
}

impl Drivers {
    pub fn new(waker: super::Waker) -> Self {
        let shared = Arc::new(Shared { news: Mutex::default(), wanted: AtomicU64::new(0), left: AtomicUsize::new(0), waker });
        #[cfg(windows)]
        if !cfg!(test) {
            return Self::aside(shared);
        }
        Self { shared, at: At::Here(Here::default()) }
    }

    #[cfg(windows)]
    fn aside(shared: Arc<Shared>) -> Self {
        Self { shared, at: At::Aside(aside::Thread::start()) }
    }

    fn tell(&mut self, job: impl FnOnce(&mut Here) + Send + 'static) {
        self.shared.left.fetch_add(1, SeqCst);
        let shared = self.shared.clone();
        let job = move |here: &mut Here| {
            job(here);
            shared.left.fetch_sub(1, SeqCst);
        };
        match &mut self.at {
            At::Here(here) => job(here),
            #[cfg(windows)]
            At::Aside(thread) => thread.tell(Box::new(job)),
        }
    }

    /// Lets go of what plays, and opens what `settings` say to. Says which opening it is.
    pub fn open(&mut self, settings: Settings, open: Open) -> u64 {
        let ticket = self.shared.wanted.fetch_add(1, SeqCst) + 1;
        let shared = self.shared.clone();
        self.tell(move |here| {
            here.close();
            if shared.wanted.load(SeqCst) != ticket {
                return;
            }
            let opened = open(&settings).map(|(playing, opened)| {
                here.playing = Some(playing);
                Box::new(opened)
            });
            shared.say(News::Opened(ticket, opened));
        });
        ticket
    }

    /// Lets go of what plays, and doesn't open what was to be.
    pub fn close(&mut self) {
        self.shared.wanted.fetch_add(1, SeqCst);
        self.tell(Here::close);
    }

    /// Looks for the devices of `host`.
    pub fn list(&mut self, host: HostId) {
        let shared = self.shared.clone();
        self.tell(move |_| {
            #[cfg(all(windows, feature = "asio"))]
            if capture::one_at_a_time(Some(host)) {
                let outputs = super::asio::names();
                return shared.say(News::Listed(host, Devices { inputs: outputs.clone(), outputs }));
            }
            shared.say(News::Listed(host, Devices { outputs: super::output_devices(host), inputs: capture::input_devices(host) }));
        });
    }

    /// Shows the window of the ASIO driver that plays, or of `device` where none does.
    #[cfg(all(windows, feature = "asio"))]
    pub fn show_panel(&mut self, device: Option<String>) {
        let shared = self.shared.clone();
        self.tell(move |here| {
            let shown = match &here.playing {
                None if here.panel.is_none() => super::asio::Loaded::new(device.as_deref()).map(|driver| here.panel = Some(driver)),
                _ => Ok(()),
            };
            if let Err(e) = shown.and_then(|()| super::asio::show_panel()) {
                shared.say(News::NoPanel(e));
            }
        });
    }

    pub fn take_news(&mut self) -> Vec<News> {
        std::mem::take(&mut *self.shared.news.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Waits until all that was asked for is done, but not longer than a driver should take; says whether it is.
    pub fn settle(&self) -> bool {
        let until = std::time::Instant::now() + QUIT;
        while self.shared.left.load(SeqCst) > 0 {
            if std::time::Instant::now() >= until {
                return false;
            }
            #[cfg(windows)]
            aside::see_to_sent();
            std::thread::sleep(Duration::from_millis(2));
        }
        true
    }
}

#[cfg(windows)]
mod aside {
    use std::ptr;
    use std::sync::Arc;
    use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Ole::{OleInitialize, OleUninitialize};
    use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_NOREMOVE, PM_QS_SENDMESSAGE, PM_REMOVE, PeekMessageW, QS_ALLINPUT, TranslateMessage,
    };

    use super::{Here, Job};

    /// An event of the system's, set when there is something to do.
    struct Event(HANDLE);

    unsafe impl Send for Event {}
    unsafe impl Sync for Event {}

    impl Drop for Event {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    /// The drivers' thread, which ends once this is gone and what it was told is done.
    pub struct Thread {
        jobs: Option<Sender<Job>>,
        told: Arc<Event>,
    }

    impl Thread {
        pub fn start() -> Self {
            let (jobs, to_do) = channel();
            let told = Arc::new(Event(unsafe { CreateEventW(ptr::null(), 0, 0, ptr::null()) }));
            let theirs = told.clone();
            let _ = std::thread::Builder::new().name("audio drivers".into()).stack_size(4 << 20).spawn(move || run(&to_do, &theirs));
            Self { jobs: Some(jobs), told }
        }

        pub fn tell(&self, job: Job) {
            if let Some(jobs) = &self.jobs {
                let _ = jobs.send(job);
                unsafe { SetEvent(self.told.0) };
            }
        }
    }

    impl Drop for Thread {
        fn drop(&mut self) {
            self.jobs = None;
            unsafe { SetEvent(self.told.0) };
        }
    }

    fn run(jobs: &Receiver<Job>, told: &Event) {
        // As the thread that a driver is loaded on is to be, and its window is on.
        unsafe { OleInitialize(ptr::null()) };
        let mut here = Here::default();
        loop {
            match jobs.try_recv() {
                Ok(job) => {
                    job(&mut here);
                    continue;
                }
                Err(TryRecvError::Disconnected) => break,
                Err(TryRecvError::Empty) => {}
            }
            unsafe {
                MsgWaitForMultipleObjectsEx(1, &told.0, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        drop(here);
        unsafe { OleUninitialize() };
    }

    /// Lets this thread's windows have what is sent to them, which the drivers' may wait for.
    pub fn see_to_sent() {
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_NOREMOVE | PM_QS_SENDMESSAGE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nothing_there() -> Open {
        Box::new(|settings| Err(format!("no {}", settings.device.as_deref().unwrap_or("device"))))
    }

    fn settings(device: &str) -> Settings {
        Settings { device: Some(device.into()), ..Default::default() }
    }

    fn opened(news: Vec<News>) -> Vec<(u64, String)> {
        news.into_iter().filter_map(|n| match n {
            News::Opened(ticket, result) => Some((ticket, result.err().unwrap())),
            _ => None,
        }).collect()
    }

    #[test]
    fn elsewhere_than_on_windows_it_is_done_at_once() {
        let mut drivers = Drivers::new(Arc::new(|| {}));
        let ticket = drivers.open(settings("speaker"), nothing_there());
        assert_eq!(opened(drivers.take_news()), [(ticket, "no speaker".to_string())]);
    }

    #[test]
    #[cfg(windows)]
    fn mms_doesnt_wait_for_a_driver_and_only_the_last_one_chosen_is_opened() {
        let shared = Drivers::new(Arc::new(|| {})).shared;
        let mut drivers = Drivers::aside(shared);
        // The first takes as long as this holds it, and has begun before another is chosen.
        let (go, held) = std::sync::mpsc::channel::<()>();
        let (begins, begun) = std::sync::mpsc::channel::<()>();
        let first = drivers.open(settings("slow"), Box::new(move |_| {
            begins.send(()).unwrap();
            held.recv().unwrap();
            Err("no slow".into())
        }));
        begun.recv().unwrap();
        drivers.open(settings("passed over"), Box::new(|_| panic!("was opened though another was chosen since")));
        let last = drivers.open(settings("last"), nothing_there());
        assert!(opened(drivers.take_news()).is_empty(), "asked for and gone on");
        go.send(()).unwrap();
        assert!(drivers.settle());
        assert_eq!(opened(drivers.take_news()), [(first, "no slow".to_string()), (last, "no last".to_string())]);
        // Nor is one that was to be opened when all is closed.
        let (go, held) = std::sync::mpsc::channel::<()>();
        drivers.tell(move |_| held.recv().unwrap());
        drivers.open(settings("closed"), Box::new(|_| panic!("was opened though all was closed since")));
        drivers.close();
        go.send(()).unwrap();
        assert!(drivers.settle());
        assert!(opened(drivers.take_news()).is_empty());
    }
}
