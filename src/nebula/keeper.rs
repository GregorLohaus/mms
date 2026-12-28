//! The thread that keeps the Nebula: see the module above.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::layout::{Point, lay_out};
use super::store::{self, Stamp, Store};
use super::{Cloud, Kind, Known, Nature, Star, Told, VIDEOS_FROM, VIDEOS_WIDE};
use crate::library::{self, Entry, FileKind};
use crate::plugin::Waker;

/// While files are being taken in, how long after one cloud the next comes at least, and for how many
/// times as long as laying one out took nothing is laid out again.
const NEXT: Duration = Duration::from_millis(700);
const RESTS: u32 = 5;
/// How long what was found out isn't on disk at most.
const UNSAVED: Duration = Duration::from_secs(15);

/// The files to be taken in, and whether the threads that do are to end.
#[derive(Default)]
struct Jobs {
    files: VecDeque<(Entry, FileKind, Stamp)>,
    over: bool,
}

struct Keeper {
    jobs: Arc<(Mutex<Jobs>, Condvar)>,
    given: Arc<Mutex<Arc<Cloud>>>,
    kept: Option<PathBuf>,
    waker: Waker,
    store: Store,
    /// Since when the store has what isn't on disk.
    unsaved: Option<Instant>,
    /// The samples and videos there are, by their paths.
    files: Vec<(Entry, FileKind, Stamp)>,
    known: HashMap<PathBuf, (Stamp, Arc<Known>)>,
    /// Those waiting or being taken in.
    waiting: HashSet<PathBuf>,
    /// Whether there is something new since the last cloud, when that was, and how long it took.
    news: bool,
    last: Option<(Instant, Duration)>,
}

pub fn start(tell: Sender<Told>, told: Receiver<Told>, given: Arc<Mutex<Arc<Cloud>>>, kept: Option<PathBuf>, waker: Waker) {
    std::thread::spawn(move || {
        crate::platform::background_thread();
        let jobs: Arc<(Mutex<Jobs>, Condvar)> = Default::default();
        for _ in 0..super::threads() {
            let (jobs, tell) = (jobs.clone(), tell.clone());
            std::thread::spawn(move || take_in(&jobs, &tell));
        }
        let store = kept.as_deref().map(store::load).unwrap_or_default();
        let keeper = Keeper { jobs, given, kept, waker, store, unsaved: None, files: Vec::new(), known: HashMap::new(), waiting: HashSet::new(), news: false, last: None };
        keeper.run(&told);
    });
}

/// Takes in one file after another as they come.
fn take_in(jobs: &(Mutex<Jobs>, Condvar), tell: &Sender<Told>) {
    crate::platform::background_thread();
    loop {
        let mut waiting = jobs.0.lock().unwrap_or_else(|e| e.into_inner());
        let (entry, kind, stamp) = loop {
            if waiting.over {
                return;
            }
            match waiting.files.pop_front() {
                Some(job) => break job,
                None => waiting = jobs.1.wait(waiting).unwrap_or_else(|e| e.into_inner()),
            }
        };
        drop(waiting);
        // Whatever is wrong with a file, it is only that one that isn't taken in.
        let nature = std::panic::catch_unwind(|| Nature::of(&entry.path, kind)).unwrap_or_else(|_| Err("mms can't make anything of it".into()));
        if tell.send(Told::Took(entry, kind, stamp, nature)).is_err() {
            return;
        }
    }
}

impl Keeper {
    fn run(mut self, told: &Receiver<Told>) {
        loop {
            let next = match self.waits() {
                Some(time) => told.recv_timeout(time),
                None => told.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match next {
                Ok(Told::Look(mut roots)) => {
                    // Asked more than once meanwhile, only the last counts; what was taken in is in the store.
                    while let Ok(more) = told.try_recv() {
                        match more {
                            Told::Look(newer) => roots = newer,
                            Told::Took(entry, kind, stamp, nature) => self.took(entry, kind, stamp, nature),
                            Told::Stop => return self.stop(),
                        }
                    }
                    self.look(&roots);
                }
                Ok(Told::Took(entry, kind, stamp, nature)) => self.took(entry, kind, stamp, nature),
                Ok(Told::Stop) | Err(RecvTimeoutError::Disconnected) => return self.stop(),
                Err(RecvTimeoutError::Timeout) => {}
            }
            if self.waits() == Some(Duration::ZERO) {
                self.give();
            }
            if self.unsaved.is_some_and(|since| since.elapsed() > UNSAVED || self.waiting.is_empty()) {
                self.save();
            }
        }
    }

    /// How long until there is a cloud to give, if there is to be one.
    fn waits(&self) -> Option<Duration> {
        let rest = || match self.last {
            // The last one is awaited by whoever looks on.
            Some((when, took)) if !self.waiting.is_empty() => (took * RESTS).max(NEXT).saturating_sub(when.elapsed()),
            _ => Duration::ZERO,
        };
        self.news.then(rest)
    }

    fn look(&mut self, roots: &[PathBuf]) {
        let found = library::files(roots).into_iter().filter_map(|entry| {
            let kind = entry.kind.filter(|k| matches!(k, FileKind::Audio | FileKind::Video))?;
            let stamp = Stamp::of(&entry.path)?;
            Some((entry, kind, stamp))
        });
        self.files = found.collect();
        let there: HashSet<&PathBuf> = self.files.iter().map(|f| &f.0.path).collect();
        self.known.retain(|path, _| there.contains(path));
        // What is gone from a folder that is there is forgotten; a disk may only not be plugged in, and a
        // folder come back into the settings.
        let present: Vec<&PathBuf> = roots.iter().filter(|r| r.is_dir()).collect();
        let before = self.store.len();
        self.store.retain(|path, _| there.contains(path) || !present.iter().any(|r| path.starts_with(r)));
        if self.store.len() != before {
            self.unsaved.get_or_insert_with(Instant::now);
        }
        let mut waiting = HashSet::new();
        let mut files = VecDeque::new();
        for (entry, kind, stamp) in &self.files {
            match self.store.get(&entry.path) {
                Some((of, nature)) if of == stamp => {
                    if let Ok(nature) = nature
                        && self.known.get(&entry.path).is_none_or(|(of, _)| of != stamp)
                    {
                        self.known.insert(entry.path.clone(), (*stamp, known(entry, *kind, nature)));
                    }
                }
                _ => {
                    self.known.remove(&entry.path);
                    waiting.insert(entry.path.clone());
                    files.push_back((entry.clone(), *kind, *stamp));
                }
            }
        }
        self.waiting = waiting;
        let mut jobs = self.jobs.0.lock().unwrap_or_else(|e| e.into_inner());
        jobs.files = files;
        drop(jobs);
        self.jobs.1.notify_all();
        self.news = true;
    }

    fn took(&mut self, entry: Entry, kind: FileKind, stamp: Stamp, nature: Result<Nature, String>) {
        self.waiting.remove(&entry.path);
        // One that is in no folder any more, or was written anew since.
        let there = self.files.binary_search_by(|f| f.0.path.cmp(&entry.path)).is_ok_and(|i| self.files[i].2 == stamp);
        if there && let Ok(nature) = &nature {
            self.known.insert(entry.path.clone(), (stamp, known(&entry, kind, nature)));
        }
        self.store.insert(entry.path, (stamp, nature));
        self.unsaved.get_or_insert_with(Instant::now);
        self.news = true;
    }

    /// Lays out what is known and gives it to who looks on.
    fn give(&mut self) {
        let began = Instant::now();
        let known: Vec<&Arc<Known>> = self.files.iter().filter_map(|f| self.known.get(&f.0.path)).map(|k| &k.1).collect();
        let (videos, sounds): (Vec<_>, Vec<_>) = known.into_iter().partition(|k| k.kind == Kind::Video);
        let laid = |of: Vec<&Arc<Known>>, from: f32, wide: f32| {
            let points: Vec<Point> = of.iter().map(|k| Point { place: k.nature.place(), likeness: &k.likeness }).collect();
            let at = lay_out(&points);
            of.into_iter().zip(at).map(|(of, [x, y])| Star { of: of.clone(), at: [from + x * wide, y] }).collect::<Vec<_>>()
        };
        let mut stars = laid(sounds, 0.0, 1.0);
        stars.extend(laid(videos, VIDEOS_FROM, VIDEOS_WIDE));
        stars.sort_by(|a, b| a.of.entry.path.cmp(&b.of.entry.path));
        let unread = self.files.iter().filter_map(|f| Some((f.0.path.clone(), self.store.get(&f.0.path)?.1.as_ref().err()?.clone()))).collect();
        {
            let mut given = self.given.lock().unwrap_or_else(|e| e.into_inner());
            *given = Arc::new(Cloud { corners: super::corners(&stars), stars, left: self.waiting.len(), looking: false, unread, made: given.made + 1 });
        }
        self.news = false;
        self.last = Some((Instant::now(), began.elapsed()));
        (self.waker)();
    }

    fn save(&mut self) {
        self.unsaved = None;
        if let Some(path) = &self.kept
            && let Err(e) = store::save(path, &self.store)
        {
            eprintln!("The Nebula's cache isn't kept: {e}");
        }
    }

    fn stop(mut self) {
        if self.unsaved.is_some() {
            self.save();
        }
        let mut jobs = self.jobs.0.lock().unwrap_or_else(|e| e.into_inner());
        *jobs = Jobs { files: VecDeque::new(), over: true };
        self.jobs.1.notify_all();
    }
}

fn known(entry: &Entry, file_kind: FileKind, nature: &Nature) -> Arc<Known> {
    Arc::new(Known { entry: entry.clone(), file_kind, kind: nature.kind(), likeness: nature.likeness(), brightness: nature.brightness(), nature: nature.clone() })
}
