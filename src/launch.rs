//! Playing the Clip Launcher's slots. This is each person's own, as the transport is: not part of
//! the project, not shared, not in the history. A slot launched plays from the next bar (or what
//! the launch quantize says) over and over until it is stopped, one at a time on a track. The
//! launcher plays on its own: from when its first slot starts until its last one stops, nothing of
//! the timeline plays, on any track, and its automation moves nothing. Launched with the song
//! stopped, a slot starts at once, the song running for the launcher alone: nothing of the timeline is
//! heard then either before it or after it, and once the last slot stops the song does.
//!
//! What plays reaches the audio engine and the picture as clips of the arranger do: `heard` lays
//! the slots playing out as clips on their tracks, in a copy of the project with the timeline's
//! clips taken out and its automation held where they play, that the engine, the plugins and the
//! compositor are given in place of the project itself. So a slot goes through its track's
//! instruments, effects and picture as the track's own clips do.

use crate::model::{Clip, Project, Uid, lap, looped};
use crate::session::Transport;

/// Where launches and stops land: on the next of these from when they are made.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Quantize {
    /// At once.
    Off,
    Beat,
    #[default]
    Bar,
    TwoBars,
    FourBars,
}

impl Quantize {
    pub const ALL: [Quantize; 5] = [Quantize::Off, Quantize::Beat, Quantize::Bar, Quantize::TwoBars, Quantize::FourBars];

    pub fn label(self) -> &'static str {
        match self {
            Quantize::Off => "None",
            Quantize::Beat => "1 Beat",
            Quantize::Bar => "1 Bar",
            Quantize::TwoBars => "2 Bars",
            Quantize::FourBars => "4 Bars",
        }
    }

    /// As agents say it.
    pub fn key(self) -> &'static str {
        match self {
            Quantize::Off => "off",
            Quantize::Beat => "beat",
            Quantize::Bar => "bar",
            Quantize::TwoBars => "2bars",
            Quantize::FourBars => "4bars",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|q| q.key() == key)
    }
}

/// The ids of the clips laid out for slots playing: far above any a project gives out.
const HEARD: u64 = 1 << 62;
/// The id of the second part of one laid out in two.
const SECOND: u64 = 1 << 61;
/// How far a slot playing on is laid out at a time, in beats: once the song gets that far, further.
const AHEAD: f64 = 256.0;
/// How many times round its clip a slot is laid out at a time at most: a clip far shorter than a beat
/// goes round so often that further it would be more than a clip is played in (see `Clip::pieces`).
const ROUNDS: f64 = 1024.0;
/// How long before its beat a launch has to be made while the song plays, so the engine has it in
/// time.
const LEAD_SECONDS: f64 = 0.05;

/// A slot playing.
#[derive(Clone, PartialEq, Debug)]
pub struct Playing {
    pub track: Uid,
    pub row: usize,
    /// Its clip, as the slot has it now.
    pub clip: Clip,
    /// Where it started: its loop goes round from there.
    pub at: f64,
    /// From where it is heard: where it started, or earlier where the song went back (its loop
    /// came round, or it was moved), so it plays on there.
    pub from: f64,
    /// The id of its clip as it is laid out for the engine.
    pub heard: Uid,
    /// While the song records: from when this is recorded.
    pub taken: Option<f64>,
}

/// A launch or stop waiting for its beat.
#[derive(Clone, PartialEq, Debug)]
pub struct Queued {
    pub track: Uid,
    /// The row launched, None for a stop.
    pub row: Option<usize>,
    pub at: f64,
    /// The beat comes once the song's loop has come round: it was past the loop's end.
    pub wraps: bool,
    pub heard: Uid,
}

/// What a slot played while the song recorded, to write into the timeline.
#[derive(Clone, PartialEq, Debug)]
pub struct Taken {
    pub track: Uid,
    pub clip: Clip,
    pub at: f64,
    pub from: f64,
    pub to: f64,
}

/// How a slot plays, to show on it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum State {
    #[default]
    Idle,
    /// Launched, waiting for its beat.
    Queued,
    Playing,
    /// Playing, and recorded into the timeline.
    Recording,
    /// Playing until a stop or another slot on its track takes over.
    Stopping,
}

#[derive(Default)]
pub struct Launch {
    pub playing: Vec<Playing>,
    pub queued: Vec<Queued>,
    /// The computer keyboard launches slots: four rows of ten keys, over `window`.
    pub keys: bool,
    pub quantize: Quantize,
    /// The column and row the keys' first key launches; the launcher shows where they reach.
    pub window: (usize, usize),
    /// What was recorded, written into the timeline once the recording ends.
    pub taken: Vec<Taken>,
    /// The song runs for the launcher alone: a launch started it.
    alone: bool,
    next: u64,
    /// Where the song was last frame.
    last: Option<f64>,
    /// The song's bar then, in beats: what is in a slot goes round in whole ones.
    bar: f64,
    /// Whether the computer keyboard played notes, and launched slots, last frame: the one turned
    /// on turns the other off.
    seen: (bool, bool),
}

/// The last beat up to `beat` where `quantize` lets a launch land.
fn boundary_before(project: &Project, beat: f64, quantize: Quantize) -> f64 {
    let every = match quantize {
        Quantize::Off => return beat,
        Quantize::Beat => return (beat + 1e-9).floor(),
        Quantize::Bar => 1,
        Quantize::TwoBars => 2,
        Quantize::FourBars => 4,
    };
    let bars = project.bars();
    let (mut index, mut start, _) = bars.bar_at(beat + 1e-9);
    while index.rem_euclid(every) != 0 && start > 1e-9 {
        (index, start, _) = bars.bar_at(start - 1e-6);
    }
    start.max(0.0)
}

/// The first beat from `beat` on where `quantize` lets a launch land.
pub fn boundary(project: &Project, beat: f64, quantize: Quantize) -> f64 {
    let every = match quantize {
        Quantize::Off => return beat,
        Quantize::Beat => return (beat - 1e-9).ceil(),
        Quantize::Bar => 1,
        Quantize::TwoBars => 2,
        Quantize::FourBars => 4,
    };
    let bars = project.bars();
    let (mut index, mut start, _) = bars.bar_at(beat);
    for _ in 0..64 {
        if start >= beat - 1e-9 && index.rem_euclid(every) == 0 {
            break;
        }
        start = bars.bar_end(start);
        index = bars.bar_at(start).0;
    }
    start
}

impl Launch {
    fn fresh(&mut self) -> Uid {
        self.next += 1;
        Uid(HEARD | self.next)
    }

    /// Where something done now lands: the next beat the quantize allows, a moment ahead while the
    /// song plays so the engine has it in time; round the song's loop at its start.
    fn landing(&self, project: &Project, transport: &Transport) -> (f64, bool) {
        let playhead = transport.playhead;
        // Starting this frame: what is launched starts with the song.
        let starting = transport.commands.iter().any(|c| matches!(c, crate::session::TransportCommand::Play(_)));
        if !transport.playing || starting {
            return (boundary(project, playhead, self.quantize), false);
        }
        let at = boundary(project, playhead + project.seconds_to_beats(LEAD_SECONDS), self.quantize);
        match looping(project, transport) {
            Some((start, end)) if at >= end - 1e-9 => (boundary(project, start, self.quantize).min(end), true),
            _ => (at, false),
        }
    }

    fn queue(&mut self, track: Uid, row: Option<usize>, (at, wraps): (f64, bool)) {
        self.queued.retain(|q| q.track != track);
        let heard = self.fresh();
        self.queued.push(Queued { track, row, at, wraps, heard });
    }

    /// The tracks a column launches: its own, or for a group the tracks in it.
    fn tracks_of(project: &Project, track: Uid) -> Vec<Uid> {
        let Some(index) = project.track_index(track) else { return Vec::new() };
        if !project.tracks[index].group {
            return vec![track];
        }
        (index + 1..project.block_end(index)).map(|i| &project.tracks[i]).filter(|t| t.takes_clips()).map(|t| t.id).collect()
    }

    /// Starts the song for what is about to be launched, if it is stopped: from the beat a launch
    /// could have landed on last, so it is heard at once and later ones land in time with it.
    fn start(&mut self, project: &Project, transport: &mut Transport) {
        if transport.playing {
            return;
        }
        let from = boundary_before(project, transport.playhead, self.quantize);
        if from != transport.playhead {
            transport.seek(from);
        }
        transport.play();
        self.alone = true;
    }

    /// Launches the slot at `row` of `track` (for a group, those of its tracks), the song starting
    /// with it if it is stopped. Says whether there was anything to launch.
    pub fn launch(&mut self, project: &Project, transport: &mut Transport, track: Uid, row: usize) -> bool {
        let tracks: Vec<Uid> = Self::tracks_of(project, track).into_iter().filter(|t| project.slot(*t, row).is_some()).collect();
        if tracks.is_empty() {
            return false;
        }
        self.start(project, transport);
        let landing = self.landing(project, transport);
        for t in tracks {
            self.queue(t, Some(row), landing);
        }
        true
    }

    /// What a click on the slot at `row` of `track` (or a press of its key) does: launches it, or
    /// where it plays or waits to (for a group, where any of its tracks' does), takes it back: one
    /// waiting to start doesn't, and one playing stops at the next beat the quantize allows, as its
    /// column's stop does. One already stopping (or giving way to another slot) plays on instead.
    pub fn toggle(&mut self, project: &Project, transport: &mut Transport, track: Uid, row: usize) -> bool {
        let tracks = Self::tracks_of(project, track);
        let waits = |l: &Self, t: Uid| l.queued.iter().any(|q| q.track == t && q.row == Some(row));
        let plays = |l: &Self, t: Uid| l.playing.iter().any(|p| p.track == t && p.row == row);
        let goes_on = |l: &Self, t: Uid| plays(l, t) && !l.queued.iter().any(|q| q.track == t);
        if tracks.iter().any(|t| waits(self, *t) || goes_on(self, *t)) {
            let landing = self.landing(project, transport);
            for t in tracks {
                if waits(self, t) {
                    self.queued.retain(|q| q.track != t);
                } else if goes_on(self, t) {
                    self.queue(t, None, landing);
                }
            }
            return true;
        }
        let stopping: Vec<Uid> = tracks.iter().copied().filter(|t| plays(self, *t)).collect();
        if stopping.is_empty() {
            return self.launch(project, transport, track, row);
        }
        self.queued.retain(|q| !stopping.contains(&q.track));
        true
    }

    /// Launches every slot of `row`, and stops the tracks with none there: the row is what plays.
    pub fn launch_row(&mut self, project: &Project, transport: &mut Transport, row: usize) -> usize {
        if project.tracks.iter().any(|t| t.takes_clips() && project.slot(t.id, row).is_some()) {
            self.start(project, transport);
        }
        let landing = self.landing(project, transport);
        let mut launched = 0;
        for t in project.tracks.iter().filter(|t| t.takes_clips()) {
            if project.slot(t.id, row).is_some() {
                self.queue(t.id, Some(row), landing);
                launched += 1;
            } else if self.playing.iter().any(|p| p.track == t.id) {
                self.queue(t.id, None, landing);
            } else {
                self.queued.retain(|q| q.track != t.id);
            }
        }
        launched
    }

    /// Stops what plays on `track` (for a group, on its tracks) at the next beat the quantize
    /// allows; what waits to be launched there doesn't.
    pub fn stop(&mut self, project: &Project, transport: &Transport, track: Uid) {
        let landing = self.landing(project, transport);
        for t in Self::tracks_of(project, track) {
            self.queued.retain(|q| q.track != t);
            if self.playing.iter().any(|p| p.track == t) {
                self.queue(t, None, landing);
            }
        }
    }

    pub fn stop_all(&mut self, project: &Project, transport: &Transport) {
        let landing = self.landing(project, transport);
        self.queued.clear();
        let tracks: Vec<Uid> = self.playing.iter().map(|p| p.track).collect();
        for t in tracks {
            self.queue(t, None, landing);
        }
    }

    /// Whether anything plays or waits to.
    pub fn busy(&self) -> bool {
        !self.playing.is_empty() || !self.queued.is_empty()
    }

    fn end(&mut self, index: usize, beat: f64) {
        let p = self.playing.remove(index);
        if let Some(from) = p.taken
            && beat > from + 1e-6
        {
            self.taken.push(Taken { track: p.track, clip: p.clip, at: p.at, from, to: beat });
        }
    }

    /// Stops everything at once, as the song stops: where it was last.
    pub fn halt(&mut self, playhead: f64) {
        let at = self.last.unwrap_or(playhead);
        while !self.playing.is_empty() {
            self.end(0, at);
        }
        self.queued.clear();
        self.last = None;
    }

    /// Brings what plays up to where the song is: launches and stops whose beat has come, the song
    /// gone back, slots emptied, and what is recorded. Stops the song once the last slot has, where
    /// it ran for them alone.
    pub fn advance(&mut self, project: &Project, transport: &mut Transport) {
        self.follow(project, transport);
        // One that records goes on until that ends.
        self.alone &= transport.playing && !transport.recording;
        if self.alone && !self.busy() {
            self.alone = false;
            self.last = None;
            transport.pause();
        }
    }

    fn follow(&mut self, project: &Project, transport: &Transport) {
        self.bar = project.bar();
        let playhead = transport.playhead;
        if !transport.playing {
            if self.busy() {
                self.halt(playhead);
            }
            self.last = None;
            return;
        }
        let last = self.last.replace(playhead);
        // A slot emptied, or its track gone: it stops.
        let mut i = 0;
        while i < self.playing.len() {
            match project.slot(self.playing[i].track, self.playing[i].row) {
                Some(slot) => {
                    if self.playing[i].clip != slot.clip {
                        self.playing[i].clip = slot.clip.clone();
                    }
                    i += 1;
                }
                None => self.end(i, playhead),
            }
        }
        self.queued.retain(|q| q.row.is_none_or(|row| project.slot(q.track, row).is_some()));
        let loop_range = looping(project, transport);
        // The song went back: its loop came round, or it was moved. What plays goes on from there,
        // a recording of it as a new piece.
        if let Some(last) = last
            && playhead < last - 1e-6
        {
            let ended = match loop_range {
                Some((_, end)) if last <= end + 1e-6 => end,
                _ => last,
            };
            let mut pieces = Vec::new();
            let bar = project.bars().bar_at(playhead).1;
            for p in &mut self.playing {
                if let Some(from) = p.taken {
                    if ended > from + 1e-6 {
                        pieces.push(Taken { track: p.track, clip: p.clip.clone(), at: p.at, from, to: ended });
                    }
                    p.taken = Some(playhead);
                }
                if playhead < p.from - 1e-9 {
                    p.from = bar.min(playhead);
                }
            }
            self.taken.extend(pieces);
            for q in &mut self.queued {
                q.wraps = false;
            }
        }
        // Launches and stops whose beat has come.
        let mut due: Vec<Queued> = Vec::new();
        self.queued.retain(|q| {
            let now = !q.wraps && q.at <= playhead + 1e-9;
            if now {
                due.push(q.clone());
            }
            !now
        });
        due.sort_by(|a, b| a.at.total_cmp(&b.at));
        for q in due {
            if let Some(i) = self.playing.iter().position(|p| p.track == q.track) {
                self.end(i, q.at);
            }
            if let Some(row) = q.row
                && let Some(slot) = project.slot(q.track, row)
            {
                let taken = transport.recording.then_some(q.at);
                self.playing.push(Playing { track: q.track, row, clip: slot.clip.clone(), at: q.at, from: q.at, heard: q.heard, taken });
            }
        }
        // The recording begins or ends while they play.
        let mut pieces = Vec::new();
        for p in &mut self.playing {
            match (transport.recording, p.taken) {
                (true, None) => p.taken = Some(playhead.max(p.at)),
                (false, Some(from)) => {
                    if playhead > from + 1e-6 {
                        pieces.push(Taken { track: p.track, clip: p.clip.clone(), at: p.at, from, to: playhead });
                    }
                    p.taken = None;
                }
                _ => {}
            }
        }
        self.taken.extend(pieces);
        // In the song's loop, a slot is heard from the loop's start, so it plays on as the loop
        // comes round.
        if let Some((start, end)) = loop_range {
            for p in &mut self.playing {
                let wrapping = self.queued.iter().any(|q| q.track == p.track && q.wraps);
                if !wrapping && p.from > start && p.from < end {
                    p.from = start;
                }
            }
        }
    }

    /// The clips laid out for what plays and waits to, by track: each a clip of the arranger over
    /// the stretch of song it is heard in (see `heard`).
    pub fn heard_clips(&self, project: &Project, transport: &Transport) -> Vec<(Uid, Clip)> {
        let playhead = transport.playhead;
        let (song_loop, bar) = (looping(project, transport), project.bar());
        let mut out = Vec::new();
        let mut lay = |track: Uid, clip: &Clip, origin: f64, from: f64, to: f64, id: Uid| {
            // What plays on is laid out so far ahead, and what is long past no more, unless the song's
            // loop comes back to it.
            let (mut from, mut to) = (from, to);
            if to == f64::INFINITY {
                let far = AHEAD.min(ROUNDS * lap(clip, bar));
                let gone = ((playhead - from).max(0.0) / far).floor();
                to = from + (gone + 2.0) * far;
                match song_loop {
                    Some((_, end)) => to = to.max(end),
                    None => from += (gone - 1.0).max(0.0) * far,
                }
            }
            if to - from > 1e-9 {
                out.push((track, Clip { id, ..looped(clip, bar, origin, from, to) }));
            }
        };
        let slot_clip = |q: &Queued| q.row.and_then(|row| project.slot(q.track, row)).map(|s| &s.clip);
        let second = |id: Uid| Uid(id.0 | SECOND);
        for p in &self.playing {
            match self.queued.iter().find(|q| q.track == p.track) {
                None => lay(p.track, &p.clip, p.at, p.from, f64::INFINITY, p.heard),
                Some(q) if !q.wraps => {
                    lay(p.track, &p.clip, p.at, p.from, q.at, p.heard);
                    if let Some(clip) = slot_clip(q) {
                        lay(q.track, clip, q.at, q.at, f64::INFINITY, q.heard);
                    }
                }
                // What follows comes once the song's loop has come round: till its end this plays
                // on, then from the loop's start till that beat.
                Some(q) => {
                    let (start, end) = looping(project, transport).unwrap_or((q.at, f64::INFINITY));
                    let cut = project.bars().bar_at(playhead).1.max(start).max(q.at);
                    lay(p.track, &p.clip, p.at, p.from.max(cut), end, p.heard);
                    lay(p.track, &p.clip, p.at, start, q.at, second(p.heard));
                    if let Some(clip) = slot_clip(q) {
                        lay(q.track, clip, q.at, q.at, cut, q.heard);
                    }
                }
            }
        }
        for q in self.queued.iter().filter(|q| !self.playing.iter().any(|p| p.track == q.track)) {
            let Some(clip) = slot_clip(q) else { continue };
            let to = match q.wraps {
                false => f64::INFINITY,
                true => project.bars().bar_at(playhead).1.max(q.at),
            };
            lay(q.track, clip, q.at, q.at, to, q.heard);
        }
        out
    }

    /// How the slot at `row` of `track` plays, and how far round its clip is while it does (0 to 1).
    pub fn state(&self, track: Uid, row: usize, playhead: f64) -> (State, Option<f32>) {
        let queued = self.queued.iter().find(|q| q.track == track);
        if let Some(p) = self.playing.iter().find(|p| p.track == track && p.row == row) {
            let progress = ((playhead - p.at).rem_euclid(lap(&p.clip, self.bar)) / lap(&p.clip, self.bar)) as f32;
            let state = if queued.is_some() {
                State::Stopping
            } else if p.taken.is_some() {
                State::Recording
            } else {
                State::Playing
            };
            return (state, Some(progress));
        }
        match queued {
            Some(q) if q.row == Some(row) => (State::Queued, None),
            _ => (State::Idle, None),
        }
    }

    /// Where slot clip `id` is as it plays: the beat of the clip on its own. None while it doesn't.
    pub fn beat_in(&self, id: Uid, playhead: f64) -> Option<f64> {
        let p = self.playing.iter().find(|p| p.clip.id == id)?;
        let since = playhead - p.at;
        // Before where it started, the song's loop has come round and it plays on.
        let since = if since < 0.0 { since.rem_euclid(lap(&p.clip, self.bar)) } else { since };
        let content = looped(&p.clip, self.bar, 0.0, 0.0, since + 1.0).content_at(since);
        Some(p.clip.project_beat(content, 0.0))
    }

    /// Keeps the computer keyboard to one of its modes: turning on launching turns off playing notes
    /// and the other way round.
    pub fn one_mode(&mut self, notes: &mut bool) {
        let (was_notes, was_keys) = self.seen;
        if *notes && self.keys {
            if !was_keys {
                *notes = false;
            } else if !was_notes {
                self.keys = false;
            }
        }
        self.seen = (*notes, self.keys);
    }
}

/// The song's loop while the song plays in it.
fn looping(project: &Project, transport: &Transport) -> Option<(f64, f64)> {
    let (start, end) = project.loop_range;
    (transport.looping && end > start && transport.playhead >= start - 1e-9 && transport.playhead < end).then_some((start, end))
}

/// `project` as it is heard while the launcher plays: wherever `clips` play, the launcher alone.
/// Over those stretches of the song no clip of the timeline plays, on any track, and no lane of its
/// automation moves anything: each parameter stays at its own value, as with no lane. Outside them
/// the timeline plays as it is, so it stops where the first slot starts and comes back where the
/// last one stops; but not where the song runs for the launcher `alone`.
pub fn heard(project: &Project, clips: &[(Uid, Clip)], alone: bool) -> Project {
    let mut heard = project.clone();
    let tracks: Vec<Uid> = heard.tracks.iter().map(|t| t.id).collect();
    let silent = match alone {
        true => vec![(0.0, clips.iter().map(|(_, c)| c.end()).fold(project.end_beat(), f64::max) + AHEAD)],
        false => stretches(clips),
    };
    for (start, end) in silent {
        heard.delete_range(start, end, &tracks);
        for track in heard.tracks.iter_mut().chain(std::iter::once(&mut heard.master)) {
            let own: Vec<Option<f32>> = track.automation.iter().map(|l| track.param(l.target).map(|p| p.value)).collect();
            for (lane, own) in track.automation.iter_mut().zip(own) {
                if let Some(value) = own {
                    lane.hold(start, end, value);
                }
            }
        }
    }
    for (track, clip) in clips {
        if let Some(index) = heard.track_index(*track) {
            heard.tracks[index].clips.push(clip.clone());
        }
    }
    heard
}

/// The stretches of the song where `clips` play: each from where one starts as far as they go on
/// one after another.
fn stretches(clips: &[(Uid, Clip)]) -> Vec<(f64, f64)> {
    let mut spans: Vec<(f64, f64)> = clips.iter().map(|(_, c)| (c.start, c.end())).collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (start, end) in spans {
        match out.last_mut() {
            Some(last) if start <= last.1 + 1e-9 => last.1 = last.1.max(end),
            _ => out.push((start, end)),
        }
    }
    out
}

/// The project heard, made again only when the project or what plays changes.
#[derive(Default)]
pub struct Heard {
    source: Option<Project>,
    clips: Vec<(Uid, Clip)>,
    alone: bool,
    project: Option<Project>,
}

impl Heard {
    /// What the engine, the plugins and the picture are given: `project` as `heard` has it with
    /// what `launch` plays, or None while nothing plays from the launcher or waits to.
    pub fn update(&mut self, project: &Project, launch: &Launch, transport: &Transport) -> Option<&Project> {
        let clips = launch.heard_clips(project, transport);
        if clips.is_empty() {
            *self = Self::default();
            return None;
        }
        if self.clips != clips || self.alone != launch.alone || self.source.as_ref() != Some(project) {
            self.project = Some(heard(project, &clips, launch.alone));
            self.source = Some(project.clone());
            (self.clips, self.alone) = (clips, launch.alone);
        }
        self.project.as_ref()
    }

    pub fn get(&self) -> Option<&Project> {
        self.project.as_ref()
    }

    /// Puts its Audio modulators where the sound now heard has them.
    pub fn hear(&mut self, followed: &crate::model::Followed) {
        if let Some(project) = &mut self.project {
            project.hear(followed);
        }
    }
}

/// Writes what was recorded into the timeline, each on its track. Gives the clips' ids.
pub fn write(project: &mut Project, taken: Vec<Taken>) -> Vec<Uid> {
    taken.into_iter().filter_map(|t| project.take_from_launcher(t.track, &t.clip, t.at, t.from, t.to)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ClipKind;

    /// A project with tracks "A" and "B" (each with a clip of `kind` on the timeline) and a group, a
    /// slot of `kind` four beats long in rows 0 and 1 of A and row 0 of B.
    fn project(kind: ClipKind) -> Project {
        let mut project = Project::empty();
        let (a, b) = (project.add_track("A"), project.add_track("B"));
        let group = project.add_track("Group");
        project.track_mut(group).unwrap().group = true;
        for (t, n) in [(0, 1), (1, 2)] {
            let mut clip = project.new_clip(kind, 0.0, 64.0);
            crate::model::launcher_fill(&mut clip, n);
            project.tracks[t].clips.push(clip);
        }
        for (t, row, n) in [(a, 0, 3), (a, 1, 4), (b, 0, 5)] {
            let mut clip = project.new_clip(kind, 0.0, 4.0);
            crate::model::launcher_fill(&mut clip, n);
            project.set_slot(t, row, clip);
        }
        project
    }

    fn playing(transport: &mut Transport, at: f64) {
        transport.playhead = at;
        transport.playing = true;
        transport.commands.clear();
    }

    #[test]
    fn launches_land_on_the_next_bar_one_slot_a_track() {
        for kind in ClipKind::ALL {
            let project = project(kind);
            let (a, b) = (project.tracks[0].id, project.tracks[1].id);
            let mut launch = Launch::default();
            let mut transport = Transport::default();
            // Stopped: the song starts, the slot on the bar the playhead is on.
            transport.playhead = 4.0;
            assert!(launch.launch(&project, &mut transport, a, 0));
            assert!(transport.playing, "{kind:?}: launching starts the song");
            assert_eq!(launch.queued[0].at, 4.0);
            launch.advance(&project, &mut transport);
            assert_eq!(launch.state(a, 0, 4.0).0, State::Playing, "{kind:?}");
            // Playing: the next bar, not the one the song is in.
            playing(&mut transport, 5.5);
            launch.advance(&project, &mut transport);
            launch.launch(&project, &mut transport, a, 1);
            assert_eq!((launch.queued[0].at, launch.state(a, 0, 5.5).0, launch.state(a, 1, 5.5).0), (8.0, State::Stopping, State::Queued), "{kind:?}");
            // Just before a bar: too late for it, the one after.
            playing(&mut transport, 7.99);
            launch.advance(&project, &mut transport);
            launch.launch(&project, &mut transport, b, 0);
            assert_eq!(launch.queued.iter().find(|q| q.track == b).unwrap().at, 12.0, "{kind:?}");
            playing(&mut transport, 8.1);
            launch.advance(&project, &mut transport);
            assert_eq!(launch.playing.iter().filter(|p| p.track == a).count(), 1, "{kind:?}: one a track");
            assert_eq!((launch.state(a, 0, 8.1).0, launch.state(a, 1, 8.1).0), (State::Idle, State::Playing), "{kind:?}");
            // The progress round its clip, from where it started.
            assert!((launch.state(a, 1, 10.0).1.unwrap() - 0.5).abs() < 1e-6);
            // Other quantizes.
            launch.quantize = Quantize::Beat;
            assert_eq!(launch.landing(&project, &transport).0, 9.0);
            launch.quantize = Quantize::FourBars;
            assert_eq!(launch.landing(&project, &transport).0, 16.0);
            launch.quantize = Quantize::TwoBars;
            assert_eq!(launch.landing(&project, &transport).0, 16.0, "bars 1, 3, 5: beats 0, 8, 16");
            launch.quantize = Quantize::Off;
            assert!((launch.landing(&project, &transport).0 - 8.2).abs() < 0.01);
            // Stopped where the stop lands; the song stopping stops everything.
            launch.quantize = Quantize::Bar;
            launch.stop(&project, &transport, a);
            playing(&mut transport, 12.0);
            launch.advance(&project, &mut transport);
            assert!(launch.playing.iter().all(|p| p.track == b), "{kind:?}");
            transport.playing = false;
            launch.advance(&project, &mut transport);
            assert!(!launch.busy());
        }
    }

    #[test]
    fn launched_with_the_song_stopped_only_the_launcher_is_heard() {
        for kind in ClipKind::ALL {
            let mut project = project(kind);
            project.loop_range = (8.0, 32.0);
            let (a, b) = (project.tracks[0].id, project.tracks[1].id);
            for (quantize, from) in [(Quantize::Off, 27.5), (Quantize::Beat, 27.0), (Quantize::Bar, 24.0), (Quantize::TwoBars, 24.0), (Quantize::FourBars, 16.0)] {
                let mut launch = Launch { quantize, ..Default::default() };
                let mut transport = Transport::default();
                (transport.playhead, transport.looping) = (27.5, true);
                assert!(!launch.launch(&project, &mut transport, a, 5) && !transport.playing, "nothing there: the song stays stopped");
                // Stopped inside a bar, the timeline was heard until the next one.
                launch.launch(&project, &mut transport, a, 0);
                assert_eq!((transport.playing, transport.playhead, launch.queued[0].at), (true, from, from), "{kind:?} {quantize:?}: it starts at once, on the beat a launch lands on");
                launch.advance(&project, &mut transport);
                assert_eq!(launch.state(a, 0, from).0, State::Playing, "{kind:?} {quantize:?}");
                // Stopped again: until then and after it nothing of the timeline, wherever the song is.
                launch.quantize = Quantize::Bar;
                playing(&mut transport, 28.5);
                launch.advance(&project, &mut transport);
                launch.stop(&project, &transport, a);
                let laid = super::heard(&project, &launch.heard_clips(&project, &transport), launch.alone);
                assert!(laid.tracks.iter().flat_map(|t| &t.clips).all(|c| c.id.0 >= HEARD), "{kind:?} {quantize:?}");
                assert!(transport.playing, "it plays on to where it stops");
                playing(&mut transport, 8.01);
                launch.advance(&project, &mut transport);
                assert!(!transport.playing && !launch.busy(), "{kind:?} {quantize:?}: the song stops with the last slot");
            }
            // Launched as the song plays, it plays on after the last slot, as does one that records.
            for (played, recording) in [(true, false), (false, true)] {
                let mut launch = Launch::default();
                let mut transport = Transport::default();
                transport.recording = recording;
                if played {
                    playing(&mut transport, 1.0);
                }
                launch.launch(&project, &mut transport, b, 0);
                playing(&mut transport, 5.0);
                launch.advance(&project, &mut transport);
                assert!(!launch.alone);
                launch.stop(&project, &transport, b);
                playing(&mut transport, 8.5);
                launch.advance(&project, &mut transport);
                assert!(transport.playing && !launch.busy(), "{kind:?}: the song goes on");
            }
        }
    }

    #[test]
    fn a_clip_far_shorter_than_a_beat_goes_round_until_it_is_stopped() {
        let mut project = Project::empty();
        let track = project.add_track("Short");
        for length in [0.07, 0.0206] {
            let mut clip = project.new_clip(ClipKind::Audio, 0.0, length);
            clip.offset = 44.0;
            project.set_slot(track, 0, clip);
            let mut launch = Launch::default();
            let mut transport = Transport::default();
            launch.launch(&project, &mut transport, track, 0);
            // It fell silent after 4096 times round: 84 beats of the shorter one.
            for beat in [0.0, 50.0, 100.0, 500.0, 1000.3, 5000.7] {
                playing(&mut transport, beat);
                launch.advance(&project, &mut transport);
                let laid = launch.heard_clips(&project, &transport);
                let pieces = laid[0].1.pieces();
                for ahead in [0.0, 10.0] {
                    let at = beat + ahead;
                    let piece = pieces.iter().find(|p| p.start <= at + 1e-9 && at < p.end).unwrap_or_else(|| panic!("{length}: silent at {at}"));
                    let content = piece.content + at - piece.start;
                    let lap = lap(&project.slot(track, 0).unwrap().clip, 4.0);
                    let round = (content - 44.0 - at).rem_euclid(lap);
                    assert!(round.min(lap - round) < 1e-6, "{length}: out of step at {at} by {round}");
                }
            }
        }
    }

    #[test]
    fn a_row_launches_its_slots_and_stops_the_rest() {
        let project = project(ClipKind::Midi);
        let (a, b, group) = (project.tracks[0].id, project.tracks[1].id, project.tracks[2].id);
        let mut launch = Launch::default();
        let mut transport = Transport::default();
        assert_eq!(launch.launch_row(&project, &mut transport, 0), 2);
        launch.advance(&project, &mut transport);
        assert_eq!(launch.playing.len(), 2);
        playing(&mut transport, 1.0);
        launch.launch_row(&project, &mut transport, 1);
        assert_eq!(launch.queued.iter().map(|q| (q.track, q.row)).collect::<Vec<_>>(), [(a, Some(1)), (b, None)]);
        // A group's column launches its tracks' slots.
        let mut grouped = project.clone();
        let index = grouped.track_index(b).unwrap();
        grouped.tracks[index].parent = Some(group);
        let at = grouped.track_index(group).unwrap();
        let t = grouped.tracks.remove(index);
        grouped.tracks.insert(at, t);
        let mut launch = Launch::default();
        assert!(launch.launch(&grouped, &mut transport, group, 0));
        assert_eq!(launch.queued.iter().map(|q| q.track).collect::<Vec<_>>(), [b]);
        assert!(!launch.launch(&grouped, &mut transport, group, 5), "nothing there");
    }

    #[test]
    fn a_slot_clicked_again_is_taken_back() {
        for kind in ClipKind::ALL {
            let project = project(kind);
            let (a, b) = (project.tracks[0].id, project.tracks[1].id);
            let mut launch = Launch::default();
            let mut transport = Transport::default();
            playing(&mut transport, 1.0);
            // Waiting to start, it doesn't.
            assert!(launch.toggle(&project, &mut transport, a, 0));
            assert_eq!(launch.state(a, 0, 1.0).0, State::Queued, "{kind:?}");
            launch.toggle(&project, &mut transport, a, 0);
            assert!(launch.queued.is_empty(), "{kind:?}");
            // Playing, it stops at the next bar.
            launch.toggle(&project, &mut transport, a, 0);
            launch.toggle(&project, &mut transport, b, 0);
            playing(&mut transport, 4.0);
            launch.advance(&project, &mut transport);
            assert_eq!(launch.playing.len(), 2, "{kind:?}");
            playing(&mut transport, 5.0);
            launch.toggle(&project, &mut transport, a, 0);
            assert_eq!(launch.state(a, 0, 5.0).0, State::Stopping, "{kind:?}");
            assert_eq!(launch.queued.iter().map(|q| (q.track, q.row, q.at)).collect::<Vec<_>>(), [(a, None, 8.0)], "{kind:?}");
            // Clicked once more before the bar, it plays on.
            launch.toggle(&project, &mut transport, a, 0);
            assert!(launch.queued.is_empty(), "{kind:?}");
            assert_eq!(launch.state(a, 0, 5.0).0, State::Playing, "{kind:?}");
            // Another of its slots waiting: clicking that takes it back, and this plays on.
            launch.toggle(&project, &mut transport, a, 1);
            assert_eq!((launch.state(a, 0, 5.0).0, launch.state(a, 1, 5.0).0), (State::Stopping, State::Queued), "{kind:?}");
            launch.toggle(&project, &mut transport, a, 1);
            assert_eq!((launch.state(a, 0, 5.0).0, launch.state(a, 1, 5.0).0), (State::Playing, State::Idle), "{kind:?}");
            launch.toggle(&project, &mut transport, a, 0);
            playing(&mut transport, 8.0);
            launch.advance(&project, &mut transport);
            assert_eq!(launch.playing.iter().map(|p| p.track).collect::<Vec<_>>(), [b], "{kind:?}");
        }
        // A group's slot stops its tracks' where they play.
        let mut grouped = project(ClipKind::Midi);
        let (a, b, group) = (grouped.tracks[0].id, grouped.tracks[1].id, grouped.tracks[2].id);
        for t in [a, b] {
            grouped.track_mut(t).unwrap().parent = Some(group);
        }
        let g = grouped.tracks.remove(2);
        grouped.tracks.insert(0, g);
        let mut launch = Launch::default();
        let mut transport = Transport::default();
        playing(&mut transport, 1.0);
        launch.toggle(&grouped, &mut transport, group, 0);
        playing(&mut transport, 4.0);
        launch.advance(&grouped, &mut transport);
        assert_eq!(launch.playing.len(), 2);
        launch.toggle(&grouped, &mut transport, group, 0);
        assert_eq!(launch.queued.iter().map(|q| q.row).collect::<Vec<_>>(), [None, None]);
    }

    #[test]
    fn the_track_is_heard_from_its_slot_while_it_plays() {
        for kind in ClipKind::ALL {
            let project = project(kind);
            let (a, b) = (project.tracks[0].id, project.tracks[1].id);
            let mut launch = Launch::default();
            let mut transport = Transport::default();
            playing(&mut transport, 2.0);
            launch.advance(&project, &mut transport);
            launch.launch(&project, &mut transport, a, 0);
            let laid = super::heard(&project, &launch.heard_clips(&project, &transport), launch.alone);
            // Until the bar the timeline plays, then the slot over and over.
            let clips: Vec<(f64, f64, bool)> = laid.tracks[0].clips.iter().map(|c| (c.start, c.end(), c.id.0 >= HEARD)).collect();
            assert_eq!(clips, [(0.0, 4.0, false), (4.0, 4.0 + 2.0 * AHEAD, true)], "{kind:?}");
            let slot = &laid.tracks[0].clips[1];
            assert_eq!((slot.kind(), slot.loop_region), (kind, Some((0.0, 4.0))));
            let others: Vec<(f64, f64)> = laid.tracks[1].clips.iter().map(|c| (c.start, c.end())).collect();
            assert_eq!(others, [(0.0, 4.0)], "{kind:?}: the other tracks' timeline as silent");
            // Stopped at bar 3: the timeline again from there.
            playing(&mut transport, 5.0);
            launch.advance(&project, &mut transport);
            launch.stop(&project, &transport, a);
            let laid = super::heard(&project, &launch.heard_clips(&project, &transport), launch.alone);
            let clips: Vec<(f64, f64)> = laid.tracks[0].clips.iter().map(|c| (c.start, c.end())).collect();
            assert_eq!(clips, [(0.0, 4.0), (8.0, 64.0), (4.0, 8.0)], "{kind:?}");
            assert_eq!(laid.tracks[0].clips[1].offset, 8.0, "{kind:?}: the timeline's clip from where it is");
            // Another slot launched on a track that plays one: one after the other.
            let mut launch = Launch::default();
            launch.launch(&project, &mut transport, b, 0);
            playing(&mut transport, 8.5);
            launch.advance(&project, &mut transport);
            launch.launch(&project, &mut transport, b, 0);
            let laid = super::heard(&project, &launch.heard_clips(&project, &transport), launch.alone);
            let laid: Vec<(f64, f64, f64)> = laid.tracks[1].clips.iter().filter(|c| c.id.0 >= HEARD).map(|c| (c.start, c.end(), c.offset)).collect();
            assert_eq!(laid, [(8.0, 12.0, 0.0), (12.0, 12.0 + 2.0 * AHEAD, 0.0)], "{kind:?}: launched again, from its start");
        }
    }

    #[test]
    fn the_launcher_plays_alone_from_its_first_slot_to_its_last() {
        use crate::model::{AutomationPoint, Device, ParamTarget};
        for kind in ClipKind::ALL {
            let mut project = project(kind);
            let (a, b) = (project.tracks[0].id, project.tracks[1].id);
            // A fade on the master and a sweep of a device's parameter on B, all through the song.
            let lane = project.master.ensure_lane(ParamTarget::Volume);
            project.master.automation[lane].points = vec![AutomationPoint::new(0.0, 1.0), AutomationPoint::new(64.0, 0.0)];
            let id = project.new_id();
            project.tracks[1].devices.push(Device::create("Polysynth", id).unwrap());
            let cutoff = ParamTarget::Device { device: id, param: 0 };
            let own = project.tracks[1].param(cutoff).unwrap().value;
            let lane = project.tracks[1].ensure_lane(cutoff);
            project.tracks[1].automation[lane].points = vec![AutomationPoint::new(0.0, 0.0), AutomationPoint::new(64.0, 1.0)];
            let master_own = project.master.volume.value;
            let mut launch = Launch::default();
            let mut transport = Transport::default();
            playing(&mut transport, 2.0);
            launch.advance(&project, &mut transport);
            launch.launch(&project, &mut transport, a, 0);
            // Waiting for its bar: the timeline and its automation as they are until then.
            let laid = super::heard(&project, &launch.heard_clips(&project, &transport), launch.alone);
            let at = |p: &Project, t: usize, beat: f64| match t {
                9 => p.master.live_value(ParamTarget::Volume, beat).unwrap(),
                _ => p.tracks[t].live_value(cutoff, beat).unwrap(),
            };
            for beat in [0.5, 2.0, 3.9] {
                assert!((at(&laid, 9, beat) - at(&project, 9, beat)).abs() < 1e-6 && (at(&laid, 1, beat) - at(&project, 1, beat)).abs() < 1e-6, "{kind:?}: before the slot starts, at {beat}");
            }
            // From the bar on: nothing of the timeline on any track, every parameter at its own value.
            for t in 0..2 {
                assert!(laid.tracks[t].clips.iter().all(|c| c.id.0 >= HEARD || c.end() <= 4.0 + 1e-9), "{kind:?}: track {t}");
            }
            for beat in [4.0 + 1e-6, 30.0, 63.0, 200.0] {
                assert_eq!((at(&laid, 9, beat), at(&laid, 1, beat)), (master_own, own), "{kind:?}: held at {beat}");
            }
            // A slot on B too, stopped with A at bar 5 (beat 16): from there the timeline and its
            // automation, on every track, as they would be.
            playing(&mut transport, 5.0);
            launch.advance(&project, &mut transport);
            launch.launch(&project, &mut transport, b, 0);
            playing(&mut transport, 13.0);
            launch.advance(&project, &mut transport);
            launch.stop_all(&project, &transport);
            let laid = super::heard(&project, &launch.heard_clips(&project, &transport), launch.alone);
            for t in 0..2 {
                let timeline: Vec<(f64, f64)> = laid.tracks[t].clips.iter().filter(|c| c.id.0 < HEARD).map(|c| (c.start, c.end())).collect();
                assert_eq!(timeline, [(0.0, 4.0), (16.0, 64.0)], "{kind:?}: track {t}");
            }
            for beat in [16.5, 40.0] {
                assert!((at(&laid, 9, beat) - at(&project, 9, beat)).abs() < 1e-6 && (at(&laid, 1, beat) - at(&project, 1, beat)).abs() < 1e-6, "{kind:?}: back at {beat}");
            }
            assert_eq!(at(&laid, 9, 15.9), master_own, "{kind:?}");
            // Once the last has stopped, the project as it is.
            playing(&mut transport, 16.1);
            launch.advance(&project, &mut transport);
            assert!(launch.heard_clips(&project, &transport).is_empty() && !launch.busy(), "{kind:?}");
        }
    }

    #[test]
    fn the_picture_shows_the_slot_as_the_track_s_clips_would() {
        for kind in [ClipKind::Video, ClipKind::Animation] {
            let project = project(kind);
            let a = project.tracks[0].id;
            let mut launch = Launch::default();
            let mut transport = Transport::default();
            playing(&mut transport, 2.0);
            launch.advance(&project, &mut transport);
            launch.launch(&project, &mut transport, a, 0);
            let laid = super::heard(&project, &launch.heard_clips(&project, &transport), launch.alone);
            let slot = &project.slot(a, 0).unwrap().clip;
            // What the compositor draws of a track at a beat: the picture clip there.
            let shown = |beat: f64| crate::ui::preview::active_clip(&laid.tracks[0], beat).unwrap();
            assert!(shown(3.0).id.0 < HEARD, "{kind:?}: the timeline's before the bar");
            // Of the other track, with no slot playing: its timeline until the bar, then nothing.
            let other = |beat: f64| crate::ui::preview::active_clip(&laid.tracks[1], beat);
            assert!(other(3.0).is_some(), "{kind:?}");
            for beat in [4.0, 6.0, 9.5, 103.0] {
                assert!(other(beat).is_none(), "{kind:?}: no timeline picture while the slot plays, at {beat}");
            }
            for (beat, content) in [(6.0, 2.0), (9.5, 1.5), (103.0, 3.0)] {
                let clip = shown(beat);
                assert!(clip.id.0 >= HEARD, "{kind:?} at {beat}");
                assert_eq!(clip.content_at(beat - clip.start), content, "{kind:?}: round its clip from where it started");
                if kind == ClipKind::Animation {
                    assert_eq!(crate::ui::preview::drawn_frame(clip, beat), crate::ui::preview::drawn_frame(slot, content), "the slot's drawing");
                    assert!(crate::ui::preview::drawn_frame(clip, beat).is_some());
                }
            }
        }
    }

    #[test]
    fn a_slot_plays_on_round_the_songs_loop() {
        let mut project = project(ClipKind::Audio);
        project.loop_range = (0.0, 8.0);
        let a = project.tracks[0].id;
        let mut launch = Launch::default();
        let mut transport = Transport::default();
        transport.looping = true;
        playing(&mut transport, 2.0);
        launch.advance(&project, &mut transport);
        launch.launch(&project, &mut transport, a, 0);
        playing(&mut transport, 4.5);
        launch.advance(&project, &mut transport);
        assert_eq!(launch.playing[0].from, 0.0, "heard from the loop's start, to come round");
        // Launched again past the loop's end: once round, at its start.
        playing(&mut transport, 7.99);
        launch.advance(&project, &mut transport);
        launch.launch(&project, &mut transport, a, 1);
        assert_eq!((launch.queued[0].at, launch.queued[0].wraps), (0.0, true));
        let laid: Vec<(f64, f64)> = launch.heard_clips(&project, &transport).iter().map(|(_, c)| (c.start, c.end())).collect();
        assert_eq!(laid, [(4.0, 8.0), (0.0, 4.0)], "this lap played on, the next from the loop's start");
        playing(&mut transport, 7.995);
        launch.advance(&project, &mut transport);
        assert_eq!(launch.playing[0].row, 0, "not before it comes round");
        playing(&mut transport, 0.02);
        launch.advance(&project, &mut transport);
        assert_eq!((launch.playing[0].row, launch.playing[0].at), (1, 0.0));
    }

    #[test]
    fn what_plays_while_recording_is_taken_as_it_played() {
        for kind in ClipKind::ALL {
            let mut project = project(kind);
            let (a, b) = (project.tracks[0].id, project.tracks[1].id);
            let mut launch = Launch::default();
            let mut transport = Transport::default();
            transport.recording = true;
            launch.launch(&project, &mut transport, a, 0);
            launch.launch(&project, &mut transport, b, 0);
            assert!(launch.queued.iter().all(|q| q.at == 0.0), "{kind:?}: both with the song starting");
            launch.advance(&project, &mut transport);
            // A switched to its other slot at bar 3, B stopped at bar 4.
            playing(&mut transport, 6.0);
            launch.advance(&project, &mut transport);
            launch.launch(&project, &mut transport, a, 1);
            playing(&mut transport, 9.0);
            launch.advance(&project, &mut transport);
            launch.stop(&project, &transport, b);
            playing(&mut transport, 13.0);
            launch.advance(&project, &mut transport);
            // The recording ends at 14 while A plays on.
            playing(&mut transport, 14.0);
            transport.recording = false;
            launch.advance(&project, &mut transport);
            assert_eq!(launch.playing.len(), 1);
            let taken: Vec<(Uid, f64, f64)> = launch.taken.iter().map(|t| (t.track, t.from, t.to)).collect();
            assert_eq!(taken, [(a, 0.0, 8.0), (b, 0.0, 12.0), (a, 8.0, 14.0)], "{kind:?}");
            let ids = write(&mut project, std::mem::take(&mut launch.taken));
            assert_eq!(ids.len(), 3);
            for (id, (track, from, to)) in ids.iter().zip(taken) {
                let clip = project.clip(*id).unwrap();
                assert_eq!((project.clip_track(*id).unwrap().id, clip.start, clip.end(), clip.kind()), (track, from, to, kind), "{kind:?}");
            }
            // A's first slot twice round, looped; B's three times; A's second cut short.
            let first = project.clip(ids[0]).unwrap();
            assert_eq!((first.loop_region, first.pieces().len()), (Some((0.0, 4.0)), 2), "{kind:?}");
            assert_eq!(project.clip(ids[2]).unwrap().pieces().len(), 2, "{kind:?}");
            // Over what was there: A's timeline clip from 14 on, B's from 12 on.
            let rest: Vec<(f64, f64)> = project.tracks[0].clips.iter().filter(|c| !ids.contains(&c.id)).map(|c| (c.start, c.end())).collect();
            assert_eq!(rest, [(14.0, 64.0)], "{kind:?}");
        }
    }

    #[test]
    fn a_recording_round_the_loop_takes_each_lap() {
        let mut project = project(ClipKind::Midi);
        project.loop_range = (0.0, 8.0);
        let a = project.tracks[0].id;
        let mut launch = Launch::default();
        let mut transport = Transport::default();
        (transport.looping, transport.recording) = (true, true);
        launch.launch(&project, &mut transport, a, 0);
        launch.advance(&project, &mut transport);
        playing(&mut transport, 7.9);
        launch.advance(&project, &mut transport);
        playing(&mut transport, 0.1);
        launch.advance(&project, &mut transport);
        transport.playing = false;
        launch.advance(&project, &mut transport);
        let taken: Vec<(f64, f64)> = launch.taken.iter().map(|t| (t.from, t.to)).collect();
        assert_eq!(taken, [(0.0, 8.0)], "the lap round, then the moment of the next");
    }

    #[test]
    fn the_keyboard_plays_notes_or_launches_not_both() {
        let mut launch = Launch::default();
        let mut notes = true;
        launch.one_mode(&mut notes);
        launch.keys = true;
        launch.one_mode(&mut notes);
        assert!(!notes, "launching turned on turns notes off");
        notes = true;
        launch.one_mode(&mut notes);
        assert!(!launch.keys && notes, "and the other way round");
    }

    #[test]
    fn the_editor_follows_a_slot_round_its_loop() {
        let mut project = Project::empty();
        let track = project.add_track("Keys");
        let mut clip = project.new_clip(crate::model::ClipKind::Midi, 0.0, 16.0);
        clip.loop_region = Some((2.0, 6.0));
        let id = project.set_slot(track, 0, clip.clone()).unwrap();
        let mut launch = Launch::default();
        assert_eq!(launch.beat_in(id, 40.0), None, "it doesn't play");
        launch.playing.push(Playing { track, row: 0, clip: project.slot(track, 0).unwrap().clip.clone(), at: 40.0, from: 40.0, heard: Uid(HEARD), taken: None });
        for (song, content) in [(40.0, 4.0), (45.0, 5.0), (46.5, 2.5), (100.0, 4.0)] {
            let beat = launch.beat_in(id, song).unwrap();
            assert!((clip.content_at(beat) - content).abs() < 1e-9, "at {song} it plays {content}, not {}", clip.content_at(beat));
        }
    }
}
