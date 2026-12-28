//! The Nebula: every sample and video in the browser's folders, listened to and looked at once, and
//! laid out so that those alike are close together.
//!
//! A thread of its own (`Keeper`) looks for the files, has a few others take in those it doesn't know
//! yet (`Nature::of`), keeps what they found on disk (`store`) and gives out what there is as a
//! `Cloud`, again and again while it grows. Nothing is done before the first `Nebula::look`.

mod keeper;
mod layout;
mod picture;
mod sound;
mod store;
#[cfg(test)]
pub(crate) mod tests;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::library::{Entry, FileKind};
use crate::plugin::Waker;
pub use picture::Picture;
pub use sound::Sound;

/// What a file is of, by how it sounds.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Kick,
    Snare,
    Hat,
    Percussion,
    Bass,
    Note,
    Texture,
    Loop,
    Video,
}

impl Kind {
    pub const ALL: [Kind; 9] = [Kind::Kick, Kind::Snare, Kind::Hat, Kind::Percussion, Kind::Bass, Kind::Note, Kind::Texture, Kind::Loop, Kind::Video];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Kick => "Kicks",
            Kind::Snare => "Snares",
            Kind::Hat => "Hats",
            Kind::Percussion => "Percussion",
            Kind::Bass => "Bass",
            Kind::Note => "Notes",
            Kind::Texture => "Textures",
            Kind::Loop => "Loops",
            Kind::Video => "Videos",
        }
    }

    /// What is in it, for who wonders.
    pub fn about(self) -> &'static str {
        match self {
            Kind::Kick => "Short, deep hits",
            Kind::Snare => "Short hits with noise in them: snares, claps, rims",
            Kind::Hat => "Bright noise: hats, shakers, cymbals",
            Kind::Percussion => "Short hits with a pitch: toms, congas, blocks",
            Kind::Bass => "Deep notes",
            Kind::Note => "Notes and chords: keys, plucks, pads, voices",
            Kind::Texture => "Long sounds without a clear pitch: noise, rooms, effects",
            Kind::Loop => "What is struck again and again: beats, lines, songs",
            Kind::Video => "Videos, dark to bright and still to lively",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Kind::Kick => "kick",
            Kind::Snare => "snare",
            Kind::Hat => "hat",
            Kind::Percussion => "percussion",
            Kind::Bass => "bass",
            Kind::Note => "note",
            Kind::Texture => "texture",
            Kind::Loop => "loop",
            Kind::Video => "video",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.key() == key)
    }
}

/// What a file was found to be like.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Nature {
    Sound(Sound),
    Picture(Picture),
}

impl Nature {
    /// Listens to or looks at a file, or says why that can't be.
    fn of(path: &Path, kind: FileKind) -> Result<Nature, String> {
        match kind {
            FileKind::Video => Picture::of(path).map(Nature::Picture),
            _ => {
                let heard = crate::audio_file::read_start(path, sound::HEARD)?;
                Sound::of(&heard).map(Nature::Sound).ok_or_else(|| "nothing to hear in it".into())
            }
        }
    }

    pub fn kind(&self) -> Kind {
        match self {
            Nature::Sound(s) => s.kind(),
            Nature::Picture(_) => Kind::Video,
        }
    }

    fn place(&self) -> [f32; 2] {
        match self {
            Nature::Sound(s) => s.place(),
            Nature::Picture(p) => p.place(),
        }
    }

    fn brightness(&self) -> f32 {
        match self {
            Nature::Sound(s) => s.loudness(),
            Nature::Picture(p) => p.light,
        }
    }

    fn likeness(&self) -> Vec<f32> {
        match self {
            Nature::Sound(s) => s.likeness(),
            Nature::Picture(p) => p.likeness(),
        }
    }
}

/// A file that was taken in.
pub struct Known {
    pub entry: Entry,
    pub file_kind: FileKind,
    pub kind: Kind,
    pub nature: Nature,
    likeness: Vec<f32>,
    /// How bright its point is, from 0 to 1: how loud a sound is, how light a video.
    pub brightness: f32,
}

/// A file and where it lies.
#[derive(Clone)]
pub struct Star {
    pub of: Arc<Known>,
    pub at: [f32; 2],
}

/// Where the videos begin and how wide their field is; the samples lie from 0 to 1.
const VIDEOS_FROM: f32 = 1.12;
const VIDEOS_WIDE: f32 = 0.42;

/// All that is known so far.
#[derive(Default)]
pub struct Cloud {
    /// By their paths.
    pub stars: Vec<Star>,
    /// Its lower left and its upper right corner.
    pub corners: [[f32; 2]; 2],
    /// How many files are still to be taken in, and whether they are still being looked for.
    pub left: usize,
    pub looking: bool,
    /// Those that couldn't be read, and why.
    pub unread: Vec<(PathBuf, String)>,
    /// Another number for every cloud.
    pub made: u64,
}

/// The corners of what holds all of `stars`, and is never without a size.
fn corners(stars: &[Star]) -> [[f32; 2]; 2] {
    let edge = |c: usize, pick: fn(f32, f32) -> f32| stars.iter().map(|s| s.at[c]).reduce(pick).unwrap_or(0.5);
    let sides = [0, 1].map(|c| {
        let (low, high) = (edge(c, f32::min), edge(c, f32::max));
        let lacks = (0.1 - (high - low)).max(0.0) / 2.0;
        (low - lacks, high + lacks)
    });
    [sides.map(|s| s.0), sides.map(|s| s.1)]
}

impl Cloud {
    pub fn find(&self, path: &Path) -> Option<usize> {
        self.stars.binary_search_by(|s| s.of.entry.path.as_path().cmp(path)).ok()
    }

    /// The `count` files most like star `index`, the most first, and how far off they are: samples to
    /// a sample, videos to a video. By all that is known of them, which is more than where they lie says.
    pub fn alike(&self, index: usize, count: usize) -> Vec<(usize, f32)> {
        let one = &self.stars[index].of;
        let others = self.stars.iter().enumerate().filter(|(i, s)| *i != index && (s.of.kind == Kind::Video) == (one.kind == Kind::Video));
        let mut far: Vec<(usize, f32)> = others.map(|(i, s)| (i, layout::apart(&one.likeness, &s.of.likeness).sqrt())).collect();
        far.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        far.truncate(count);
        far
    }

}

/// How many threads take files in: few enough that all else goes on as if they weren't there.
fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get() / 3).clamp(1, 4)
}

/// What `Keeper` is told.
enum Told {
    /// Look for the files in these folders again.
    Look(Vec<PathBuf>),
    /// What a file was found to be like.
    Took(Entry, FileKind, store::Stamp, Result<Nature, String>),
    Stop,
}

pub struct Nebula {
    waker: Waker,
    keeper: Option<Sender<Told>>,
    cloud: Arc<Mutex<Arc<Cloud>>>,
    /// Where what was found is kept.
    kept: Option<PathBuf>,
    /// The folders last looked in.
    roots: Vec<PathBuf>,
}

impl Nebula {
    pub fn new(waker: Waker) -> Self {
        // Tests leave the user's own alone.
        let kept = if cfg!(test) { None } else { crate::platform::cache_dir().map(|d| d.join("nebula.bin")) };
        Self::kept_in(waker, kept)
    }

    fn kept_in(waker: Waker, kept: Option<PathBuf>) -> Self {
        Self { waker, keeper: None, cloud: Default::default(), kept, roots: Vec::new() }
    }

    /// Looks for the files in `roots`, now or once what is being done is, and takes in the new ones.
    pub fn look(&mut self, roots: &[PathBuf]) {
        self.roots = roots.to_vec();
        let keeper = self.keeper.get_or_insert_with(|| {
            let (tx, rx) = channel();
            keeper::start(tx.clone(), rx, self.cloud.clone(), self.kept.clone(), self.waker.clone());
            tx
        });
        // Until the keeper says otherwise.
        let mut cloud = self.cloud.lock().unwrap_or_else(|e| e.into_inner());
        if cloud.made == 0 {
            *cloud = Arc::new(Cloud { looking: true, ..Cloud::default() });
        }
        let _ = keeper.send(Told::Look(self.roots.clone()));
    }

    /// Whether it was told to look in `roots`.
    pub fn looks_in(&self, roots: &[PathBuf]) -> bool {
        self.keeper.is_some() && self.roots == roots
    }

    pub fn cloud(&self) -> Arc<Cloud> {
        self.cloud.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Drop for Nebula {
    fn drop(&mut self) {
        if let Some(keeper) = &self.keeper {
            let _ = keeper.send(Told::Stop);
        }
    }
}
