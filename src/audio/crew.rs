//! Playing the tracks on several cores: threads that help the one that renders, a slice at a time.
//!
//! What has to be played before what is laid down in a `Plan`, made with the snapshot. Whoever is free
//! takes the next track that is ready, the thread that renders among them, so with no helper come yet
//! it plays them all itself. The tracks sound the same whichever thread plays them and in whatever
//! order they come to be ready (see `Plan::new`).
//!
//! Nothing here waits on a lock: a slice is over in less time than it takes to put a thread to sleep and
//! wake it, so between the slices of a buffer the helpers spin, and they sleep between buffers. One that
//! has waited for longer sleeps too (`Patience`): Windows takes the priority from threads that play when
//! they use nearly all of the processor, and then whatever else runs holds up the sound.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::thread::{JoinHandle, Thread};
use std::time::{Duration, Instant};

const NONE: u32 = u32::MAX;

/// Waiting for what another thread is about to do, which mostly is over at once.
#[derive(Default)]
struct Patience {
    turns: u32,
    since: Option<Instant>,
}

impl Patience {
    /// How long it spins before others get the core between its looks, and when it has been long.
    const SPINS: Duration = Duration::from_micros(100);
    const ENDS: Duration = Duration::from_micros(300);
    /// How long a helper sleeps then.
    const SLEEPS: Duration = Duration::from_micros(200);

    /// Waits a little; false once that has been going on for long.
    fn wait(&mut self) -> bool {
        self.turns = self.turns.wrapping_add(1);
        // Reading the clock takes longer than a turn.
        if self.since.is_some() && !self.turns.is_multiple_of(32) {
            std::hint::spin_loop();
            return true;
        }
        let waited = self.since.get_or_insert_with(Instant::now).elapsed();
        if waited < Self::SPINS {
            std::hint::spin_loop();
        } else {
            std::thread::yield_now();
        }
        waited < Self::ENDS
    }

    /// Waits for as long as it takes. On Linux a thread that plays has to rest within a limit, or it is
    /// ended, so it sleeps a moment between its looks once it has waited for long.
    fn wait_on(&mut self) {
        if !self.wait() && cfg!(target_os = "linux") {
            std::thread::sleep(Duration::from_micros(20));
        }
    }
}

/// The order things are played in, and which of them wait for which.
#[derive(Default)]
pub struct Plan {
    order: Vec<usize>,
    /// How many each waits for, and which wait for it.
    waits: Vec<u32>,
    after: Vec<Vec<usize>>,
    /// How many there are at the most that could be played at once.
    wide: usize,
    /// How many each still waits for, those that are ready in the order they came to be, and how many
    /// of these there are, have been taken and are done.
    left: Vec<AtomicU32>,
    ready: Vec<AtomicU32>,
    made: AtomicUsize,
    taken: AtomicUsize,
    done: AtomicUsize,
}

impl Plan {
    /// For playing `order` (each of 0 to its length once), where each of `ties` has something of one
    /// used by the other. Whichever comes first in `order` is done first, also where it takes what the
    /// other gave the time before: so it is all as if they were played one after another.
    pub fn new(order: Vec<usize>, ties: impl IntoIterator<Item = (usize, usize)>) -> Self {
        let n = order.len();
        let mut place = vec![0; n];
        order.iter().enumerate().for_each(|(p, i)| place[*i] = p);
        let mut plan = Self { waits: vec![0; n], after: vec![Vec::new(); n], left: (0..n).map(|_| AtomicU32::new(0)).collect(), ready: (0..n).map(|_| AtomicU32::new(NONE)).collect(), order, ..Self::default() };
        for (a, b) in ties {
            if a == b || a >= n || b >= n {
                continue;
            }
            let (first, then) = if place[a] < place[b] { (a, b) } else { (b, a) };
            if !plan.after[first].contains(&then) {
                plan.after[first].push(then);
                plan.waits[then] += 1;
            }
        }
        // By how many are played before each at the least, one after another.
        let (mut depth, mut across) = (vec![0; n], vec![0; n]);
        for &i in &plan.order {
            across[depth[i]] += 1;
            for &then in &plan.after[i] {
                depth[then] = depth[then].max(depth[i] + 1);
            }
        }
        plan.wide = across.into_iter().max().unwrap_or(0);
        plan
    }

    pub fn order(&self) -> &[usize] {
        &self.order
    }

    fn begin(&self) {
        self.made.store(0, Ordering::Relaxed);
        self.taken.store(0, Ordering::Relaxed);
        self.done.store(0, Ordering::Relaxed);
        self.ready.iter().for_each(|r| r.store(NONE, Ordering::Relaxed));
        self.left.iter().zip(&self.waits).for_each(|(left, waits)| left.store(*waits, Ordering::Relaxed));
        self.order.iter().filter(|i| self.waits[**i] == 0).for_each(|i| self.give(*i));
    }

    fn give(&self, i: usize) {
        let at = self.made.fetch_add(1, Ordering::Relaxed);
        self.ready[at].store(i as u32, Ordering::Release);
    }

    /// Plays what is ready until all is taken, which it says; a helper leaves before that when nothing has
    /// been ready for long.
    fn work(&self, play: &(dyn Fn(usize, usize) + Sync), lane: usize) -> bool {
        let mut patience = Patience::default();
        loop {
            let at = self.taken.load(Ordering::Relaxed);
            let Some(ready) = self.ready.get(at) else { return true };
            // One will be: whatever isn't done yet is waited for by what is being played. It is taken only
            // then, by one that is there to play it: one that waits may not be running.
            let i = ready.load(Ordering::Acquire);
            if i == NONE {
                if !patience.wait() && lane > 0 {
                    return false;
                }
                continue;
            }
            if self.taken.compare_exchange(at, at + 1, Ordering::Relaxed, Ordering::Relaxed).is_err() {
                continue;
            }
            let done = Done { plan: self, i: i as usize };
            play(i as usize, lane);
            drop(done);
            patience = Patience::default();
        }
    }
}

/// Says that one is done, also when playing it panicked, or all would wait for it forever.
struct Done<'a> {
    plan: &'a Plan,
    i: usize,
}

impl Drop for Done<'_> {
    fn drop(&mut self) {
        for &then in &self.plan.after[self.i] {
            if self.plan.left[then].fetch_sub(1, Ordering::AcqRel) == 1 {
                self.plan.give(then);
            }
        }
        self.plan.done.fetch_add(1, Ordering::Release);
    }
}

struct Job<'a> {
    plan: &'a Plan,
    play: &'a (dyn Fn(usize, usize) + Sync),
}

#[derive(Default)]
struct Board {
    /// The job there is, and its number; 0 while there is none to join.
    job: AtomicPtr<()>,
    open: AtomicU64,
    /// How many helpers are at it, or finding out whether they still can be.
    active: AtomicUsize,
    /// A buffer is being rendered: more will come soon.
    awake: AtomicBool,
    over: AtomicBool,
    /// A helper panicked.
    broken: AtomicBool,
}

impl Board {
    fn help(&self, lane: usize) {
        let mut last = 0;
        let mut patience = Patience::default();
        while !self.over.load(Ordering::Acquire) {
            if !self.awake.load(Ordering::Acquire) {
                std::thread::park();
                patience = Patience::default();
                continue;
            }
            let open = self.open.load(Ordering::SeqCst);
            if open == 0 || open == last {
                if !patience.wait() {
                    std::thread::sleep(Patience::SLEEPS);
                }
                continue;
            }
            self.active.fetch_add(1, Ordering::SeqCst);
            let here = Here(self);
            let mut all = true;
            // Still open once this is counted, it stays there until this isn't.
            if self.open.load(Ordering::SeqCst) == open {
                // SAFETY: `Crew::play` put it there and doesn't return before `active` is 0 again.
                let job = unsafe { &*self.job.load(Ordering::Acquire).cast::<Job<'_>>() };
                all = job.plan.work(job.play, lane);
            }
            // Not counted while it sleeps, or `Crew::play` would wait for it to wake.
            drop(here);
            if all {
                last = open;
                patience = Patience::default();
            } else {
                std::thread::sleep(Patience::SLEEPS);
            }
        }
    }
}

struct Here<'a>(&'a Board);

impl Drop for Here<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.broken.store(true, Ordering::Release);
        }
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}

/// How many threads this machine runs at once.
pub fn available() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

#[cfg(target_os = "linux")]
pub fn lead(rate: u32) {
    if run_ahead(0) {
        return;
    }
    if let Ok(me) = audio_thread_priority::get_current_thread_info() {
        let _ = std::thread::Builder::new().name("mms lead".into()).spawn(move || {
            let _ = audio_thread_priority::promote_thread_to_real_time(me, 512, rate);
        });
    }
}

fn run_ahead(below: i32) -> bool {
    #[cfg(target_os = "linux")]
    unsafe {
        let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        if libc::getrlimit(libc::RLIMIT_RTPRIO, &mut limit) != 0 {
            return false;
        }
        let priority = limit.rlim_cur.min(70) as i32 - below;
        if priority < 1 {
            return false;
        }
        let param = libc::sched_param { sched_priority: priority };
        libc::pthread_setschedparam(libc::pthread_self(), libc::SCHED_RR | libc::SCHED_RESET_ON_FORK, &param) == 0
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = below;
        false
    }
}

/// How many threads are used, the one that renders among them. All of them spin while they are, on cores
/// that the picture and other programs want too, and past what plays one after another more don't help:
/// so it tries with fewer, and with more where it gets close, and stays with the fewest that are about as fast.
struct Used {
    now: usize,
    most: usize,
    /// How long it has been measured with that many, in seconds, and what of that rendering took.
    since: f32,
    took: f32,
    worst: f32,
    /// How many there were before these, which are being tried, and the load with those.
    before: Option<(usize, f32)>,
    /// Seconds until others are tried, unless it hardly keeps up.
    settled: f32,
    leaner: bool,
}

impl Used {
    /// How long each is measured, and it stays with what it found, in seconds.
    const MEASURES: f32 = 0.4;
    const STAYS: f32 = 3.0;
    const ROOMY: f32 = 0.35;
    const TIGHT: f32 = 0.5;
    const AIM: f32 = 0.1;

    fn of(most: usize) -> Self {
        Self { now: most, most, since: 0.0, took: 0.0, worst: 0.0, before: None, settled: 0.0, leaner: false }
    }

    /// With a quarter of them at least, until it shows how many it takes.
    fn starts(&mut self) {
        self.at_least(self.most.div_ceil(4));
    }

    fn at_least(&mut self, least: usize) {
        *self = Self { now: self.now.max(least), settled: 1.0, ..Self::of(self.most) };
    }

    fn adapt(&mut self, load: f32, seconds: f32) {
        self.since += seconds;
        self.took += load * seconds;
        self.worst = self.worst.max(load);
        self.settled -= seconds;
        if load > 0.95 && self.now < self.most.div_ceil(2) {
            return self.at_least(self.most.div_ceil(2));
        }
        if self.since < Self::MEASURES {
            return;
        }
        let (load, worst) = (self.took / self.since, self.worst);
        (self.since, self.took, self.worst) = (0.0, 0.0, 0.0);
        if let Some((before, was)) = self.before.take() {
            let fewer = self.now < before;
            let worse = if fewer { load > was * 1.08 || worst > Self::TIGHT || (load > Self::AIM && was <= Self::AIM) } else { load > was * 0.92 };
            if worse {
                (self.now, self.settled, self.leaner) = (before, Self::STAYS, !fewer);
            }
            return;
        }
        let fewer = self.now - (self.now / 4).max(1).min(self.now - 1);
        let tries = if load < Self::AIM / 2.0 && worst < Self::ROOMY {
            self.now = fewer;
            return;
        } else if self.settled > 0.0 && worst <= Self::TIGHT {
            return;
        } else if self.now < self.most && (worst > Self::TIGHT || (load > Self::AIM && !self.leaner)) {
            (self.now + (self.now / 4).max(1)).min(self.most)
        } else if fewer < self.now && load * (self.now as f32) < 0.85 * fewer as f32 {
            fewer
        } else {
            return;
        };
        self.before = Some((std::mem::replace(&mut self.now, tries), load));
    }
}

/// The threads that help one renderer.
pub struct Crew {
    board: Arc<Board>,
    helpers: Vec<JoinHandle<()>>,
    wake: Vec<Thread>,
    jobs: u64,
    used: Used,
}

impl Crew {
    /// Fewer that give way to everything else, for what is worked out on the side while the user goes on.
    pub fn aside() -> Option<Self> {
        Self::start((available() / 4).clamp(1, 4), crate::platform::background_thread)
    }

    /// The song starts.
    pub fn starts(&mut self) {
        self.used.starts();
    }

    /// The last buffer, of `seconds`, took `load` of that to render.
    pub fn adapt(&mut self, load: f32, seconds: f32) {
        self.used.adapt(load, seconds);
    }

    /// As many threads as the settings say, or else as this machine runs at once, the one that renders
    /// among them. `rate` is that of the device they play for, which has them run ahead of all else; None for a
    /// render, which needn't keep up with anything.
    pub fn new(rate: Option<u32>) -> Option<Self> {
        let lanes = match crate::config::settings().audio_threads {
            0 => available(),
            n => n as usize,
        };
        Self::of(lanes, rate)
    }

    /// `lanes` threads, the one that renders among them; None when that is all.
    pub fn of(lanes: usize, rate: Option<u32>) -> Option<Self> {
        Self::start(lanes, move || {
            // Without it (the system may not let it) it helps as well as it can.
            rate.map(|rate| run_ahead(1) || audio_thread_priority::promote_current_thread_to_real_time(512, rate).is_ok())
        })
    }

    /// `lanes` threads, each of which does `first` before all else.
    fn start<T>(lanes: usize, first: impl Fn() -> T + Clone + Send + 'static) -> Option<Self> {
        let board = Arc::new(Board::default());
        let start = |lane: usize| {
            let (board, first) = (board.clone(), first.clone());
            std::thread::Builder::new().name(format!("mms audio {lane}")).spawn(move || {
                super::denormal::flush_to_zero();
                let _first = first();
                board.help(lane);
            })
        };
        let helpers: Vec<_> = (1..lanes).map_while(|lane| start(lane).ok()).collect();
        let wake = helpers.iter().map(|h| h.thread().clone()).collect();
        (!helpers.is_empty()).then(|| Self { used: Used::of(helpers.len() + 1), board, helpers, wake, jobs: 0 })
    }

    pub fn lanes(&self) -> usize {
        self.helpers.len() + 1
    }

    /// A buffer is about to be rendered by `plan`: wakes as many as it has something for. The others
    /// would only spin, on cores that something else has use for.
    pub fn wake(&self, plan: &Plan) {
        self.board.awake.store(true, Ordering::Release);
        self.wake.iter().take(plan.wide.min(self.used.now).saturating_sub(1)).for_each(Thread::unpark);
    }

    /// It has been.
    pub fn rest(&self) {
        self.board.awake.store(false, Ordering::Release);
    }

    /// Has `play` called with each in `plan` and the lane it is played in, of which no two are the
    /// same at one time; back when all are done.
    pub fn play(&mut self, plan: &Plan, play: &(dyn Fn(usize, usize) + Sync)) {
        plan.begin();
        let job = Job { plan, play };
        self.jobs += 1;
        self.board.job.store((&raw const job).cast_mut().cast(), Ordering::Release);
        self.board.open.store(self.jobs, Ordering::SeqCst);
        // Closes it and waits for the helpers also when this thread panics: they use what is on its stack.
        let closing = Closing(&self.board);
        plan.work(play, 0);
        let mut patience = Patience::default();
        while plan.done.load(Ordering::Acquire) < plan.order.len() {
            patience.wait_on();
        }
        drop(closing);
        assert!(!self.board.broken.load(Ordering::Acquire), "a thread that plays tracks panicked");
    }
}

struct Closing<'a>(&'a Board);

impl Drop for Closing<'_> {
    fn drop(&mut self) {
        self.0.open.store(0, Ordering::SeqCst);
        let mut patience = Patience::default();
        while self.0.active.load(Ordering::SeqCst) > 0 {
            patience.wait_on();
        }
    }
}

impl Drop for Crew {
    fn drop(&mut self) {
        self.board.over.store(true, Ordering::Release);
        self.wake.iter().for_each(Thread::unpark);
        for helper in self.helpers.drain(..) {
            let _ = helper.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn each_is_played_once_after_what_it_waits_for() {
        let n = 24;
        // Every third takes from the two before it, and the first from the last: that one a time late.
        let order: Vec<usize> = (0..n).rev().collect();
        let ties: Vec<(usize, usize)> = (0..n - 2).step_by(3).flat_map(|i| [(i + 1, i), (i + 2, i)]).chain([(0, n - 1)]).collect();
        let plan = Plan::new(order, ties.clone());
        let mut crew = Crew::of(4, None).expect("threads");
        assert_eq!(plan.wide, 16, "all but the eight that wait for two each");
        crew.wake(&plan);
        for _ in 0..2000 {
            let played = Mutex::new(Vec::new());
            crew.play(&plan, &|i, lane| {
                assert!(lane < 4);
                played.lock().unwrap().push(i);
            });
            let played = played.into_inner().unwrap();
            assert_eq!(played.len(), n);
            let place = |i: usize| played.iter().position(|p| *p == i).unwrap();
            for (a, b) in &ties {
                assert!(place(*a.max(b)) < place(*a.min(b)), "{a} and {b}: the later number is first in the order");
            }
        }
        crew.rest();
    }

    /// Of what one thread takes `load` of the time for, `chain` plays one after another.
    fn settles(used: &mut Used, load: f32, chain: f32) -> usize {
        (0..800).for_each(|_| used.adapt((load / used.now as f32).max(chain), 0.01));
        used.now
    }

    #[test]
    fn as_many_are_used_as_help() {
        let mut used = Used::of(16);
        assert_eq!(settles(&mut used, 0.02, 0.0), 1, "with nothing to do");
        used.starts();
        assert_eq!(used.now, 4);
        assert_eq!(settles(&mut used, 1.3, 0.5), 3, "more than that don't make it faster");
        used.starts();
        assert_eq!(settles(&mut used, 0.05, 0.01), 1, "one keeps up");
        used.starts();
        assert_eq!(settles(&mut used, 0.5, 0.1), 5, "enough for a light load");
        assert!(settles(&mut used, 5.5, 0.1) >= 7, "with much to do");
        assert!(settles(&mut used, 9.0, 0.1) >= 12, "and all where it takes them");
    }

    /// Helpers that have nothing to play for long leave, and are back for what comes to be ready then.
    #[test]
    fn helpers_that_wait_for_long_come_back() {
        // One that takes long, and eight that wait for it and take a while too.
        let plan = Plan::new((0..9).collect(), (1..9).map(|i| (0, i)));
        let mut crew = Crew::of(4, None).expect("threads");
        crew.wake(&plan);
        let lanes = Mutex::new(std::collections::HashSet::new());
        for _ in 0..20 {
            let played = AtomicUsize::new(0);
            crew.play(&plan, &|i, lane| {
                std::thread::sleep(Duration::from_millis(if i == 0 { 5 } else { 2 }));
                let before = played.fetch_add(1, Ordering::SeqCst);
                assert_eq!(i == 0, before == 0, "the one they wait for is first");
                if i > 0 {
                    lanes.lock().unwrap().insert(lane);
                }
            });
            assert_eq!(played.into_inner(), 9);
        }
        crew.rest();
        assert_eq!(lanes.into_inner().unwrap().len(), 4, "all of them play");
    }

    #[test]
    fn it_plays_with_the_helpers_asleep() {
        let plan = Plan::new(vec![0, 1, 2], [(0, 1), (1, 2)]);
        let mut crew = Crew::of(3, None).expect("threads");
        let count = AtomicUsize::new(0);
        crew.play(&plan, &|_, _| {
            count.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(count.into_inner(), 3);
    }
}
