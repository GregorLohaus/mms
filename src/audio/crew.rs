//! Playing the tracks on several cores: threads that help the one that renders, a slice at a time.
//!
//! What has to be played before what is laid down in a `Plan`, made with the snapshot. Whoever is free
//! takes the next track that is ready, the thread that renders among them, so with no helper come yet
//! it plays them all itself. The tracks sound the same whichever thread plays them and in whatever
//! order they come to be ready (see `Plan::new`).
//!
//! Nothing here waits on a lock: a slice is over in less time than it takes to put a thread to sleep and
//! wake it, so between the slices of a buffer the helpers spin, and they sleep between buffers.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::thread::{JoinHandle, Thread};

const NONE: u32 = u32::MAX;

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

    /// Plays what is ready until all is taken.
    fn work(&self, play: &(dyn Fn(usize, usize) + Sync), lane: usize) {
        loop {
            let at = self.taken.fetch_add(1, Ordering::Relaxed);
            let Some(ready) = self.ready.get(at) else { return };
            // One will be: whatever isn't done yet is waited for by what is being played.
            let mut i = ready.load(Ordering::Acquire);
            while i == NONE {
                std::hint::spin_loop();
                i = ready.load(Ordering::Acquire);
            }
            let _done = Done { plan: self, i: i as usize };
            play(i as usize, lane);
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
        while !self.over.load(Ordering::Acquire) {
            if !self.awake.load(Ordering::Acquire) {
                std::thread::park();
                continue;
            }
            let open = self.open.load(Ordering::SeqCst);
            if open == 0 || open == last {
                std::hint::spin_loop();
                continue;
            }
            last = open;
            self.active.fetch_add(1, Ordering::SeqCst);
            let _here = Here(self);
            // Still open once this is counted, it stays there until this isn't.
            if self.open.load(Ordering::SeqCst) == open {
                // SAFETY: `Crew::play` put it there and doesn't return before `active` is 0 again.
                let job = unsafe { &*self.job.load(Ordering::Acquire).cast::<Job<'_>>() };
                job.plan.work(job.play, lane);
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

/// The threads that help one renderer.
pub struct Crew {
    board: Arc<Board>,
    helpers: Vec<JoinHandle<()>>,
    wake: Vec<Thread>,
    jobs: u64,
}

impl Crew {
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
        let board = Arc::new(Board::default());
        let start = |lane: usize| {
            let board = board.clone();
            std::thread::Builder::new().name(format!("mms audio {lane}")).spawn(move || {
                super::denormal::flush_to_zero();
                // Without it (the system may not let it) it helps as well as it can.
                let _first = rate.map(|rate| audio_thread_priority::promote_current_thread_to_real_time(512, rate));
                board.help(lane);
            })
        };
        let helpers: Vec<_> = (1..lanes).map_while(|lane| start(lane).ok()).collect();
        let wake = helpers.iter().map(|h| h.thread().clone()).collect();
        (!helpers.is_empty()).then_some(Self { board, helpers, wake, jobs: 0 })
    }

    pub fn lanes(&self) -> usize {
        self.helpers.len() + 1
    }

    /// A buffer is about to be rendered by `plan`: wakes as many as it has something for. The others
    /// would only spin, on cores that something else has use for.
    pub fn wake(&self, plan: &Plan) {
        self.board.awake.store(true, Ordering::Release);
        self.wake.iter().take(plan.wide.saturating_sub(1)).for_each(Thread::unpark);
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
        while plan.done.load(Ordering::Acquire) < plan.order.len() {
            std::hint::spin_loop();
        }
        drop(closing);
        assert!(!self.board.broken.load(Ordering::Acquire), "a thread that plays tracks panicked");
    }
}

struct Closing<'a>(&'a Board);

impl Drop for Closing<'_> {
    fn drop(&mut self) {
        self.0.open.store(0, Ordering::SeqCst);
        while self.0.active.load(Ordering::SeqCst) > 0 {
            std::hint::spin_loop();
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
