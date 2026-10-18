use std::collections::BTreeSet;
use std::time::Instant;

use crate::model::{Project, Uid};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MainView {
    Arrange,
    Mix,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DetailTab {
    Clip,
    Devices,
    Automation,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    Arranger,
    Detail,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Snap {
    Off,
    Grid(f64),
}

impl Snap {
    pub const OPTIONS: [(Snap, &'static str); 7] = [
        (Snap::Off, "Off"),
        (Snap::Grid(4.0), "1 Bar"),
        (Snap::Grid(2.0), "1/2"),
        (Snap::Grid(1.0), "1/4"),
        (Snap::Grid(0.5), "1/8"),
        (Snap::Grid(0.25), "1/16"),
        (Snap::Grid(0.125), "1/32"),
    ];

    pub fn label(self) -> &'static str {
        Self::OPTIONS
            .iter()
            .find(|(s, _)| *s == self)
            .map_or("?", |(_, l)| l)
    }

    pub fn apply(self, beat: f64, bypass: bool) -> f64 {
        match self {
            Snap::Grid(g) if !bypass => (beat / g).round() * g,
            _ => beat,
        }
    }

    pub fn floor(self, beat: f64, bypass: bool) -> f64 {
        match self {
            Snap::Grid(g) if !bypass => (beat / g).floor() * g,
            _ => beat,
        }
    }

    pub fn min_length(self) -> f64 {
        match self {
            Snap::Off => 1.0 / 32.0,
            Snap::Grid(g) => g,
        }
    }
}

#[derive(Default)]
pub struct Selection {
    pub track: Option<Uid>,
    pub clips: BTreeSet<Uid>,
    pub detail_clip: Option<Uid>,
    pub lane: Option<(Uid, usize)>,
}

impl Selection {
    pub fn select_clip(&mut self, id: Uid, additive: bool) {
        if additive {
            if !self.clips.remove(&id) {
                self.clips.insert(id);
            }
        } else {
            self.clips.clear();
            self.clips.insert(id);
        }
    }

    pub fn prune(&mut self, project: &Project) {
        self.clips.retain(|id| project.locate_clip(*id).is_some());
        if let Some(id) = self.detail_clip
            && project.locate_clip(id).is_none()
        {
            self.detail_clip = None;
        }
        if let Some(id) = self.track
            && project.track(id).is_none()
        {
            self.track = None;
        }
        if let Some((track, lane)) = self.lane
            && project.track(track).is_none_or(|t| lane >= t.automation.len())
        {
            self.lane = None;
        }
    }
}

pub struct Transport {
    pub playing: bool,
    pub looping: bool,
    pub follow: bool,
    pub playhead: f64,
    pub play_origin: f64,
    last_tick: Option<Instant>,
}

impl Default for Transport {
    fn default() -> Self {
        Self {
            playing: false,
            looping: false,
            follow: true,
            playhead: 0.0,
            play_origin: 0.0,
            last_tick: None,
        }
    }
}

impl Transport {
    pub fn toggle(&mut self) {
        if self.playing {
            self.pause();
        } else {
            self.play();
        }
    }

    pub fn play(&mut self) {
        self.playing = true;
        self.play_origin = self.playhead;
        self.last_tick = Some(Instant::now());
    }

    pub fn pause(&mut self) {
        self.playing = false;
        self.last_tick = None;
    }

    pub fn stop(&mut self) {
        if self.playing {
            self.pause();
            self.playhead = self.play_origin;
        } else {
            self.playhead = 0.0;
        }
    }

    pub fn seek(&mut self, beat: f64) {
        self.playhead = beat.max(0.0);
        self.play_origin = self.playhead;
    }

    pub fn tick(&mut self, tempo: f64, loop_range: (f64, f64)) {
        if !self.playing {
            return;
        }
        let now = Instant::now();
        let dt = self
            .last_tick
            .map_or(0.0, |t| now.duration_since(t).as_secs_f64());
        self.last_tick = Some(now);
        let before = self.playhead;
        self.playhead += dt * tempo / 60.0;
        let (start, end) = loop_range;
        if self.looping && end > start && before < end && self.playhead >= end {
            self.playhead = start + (self.playhead - end) % (end - start);
        }
    }
}

pub struct Session {
    pub selection: Selection,
    pub transport: Transport,
    pub snap: Snap,
    pub main_view: MainView,
    pub detail_tab: DetailTab,
    pub focus: Focus,
    pub show_inspector: bool,
    pub show_detail: bool,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            selection: Selection::default(),
            transport: Transport::default(),
            snap: Snap::Grid(1.0),
            main_view: MainView::Arrange,
            detail_tab: DetailTab::Clip,
            focus: Focus::Arranger,
            show_inspector: true,
            show_detail: true,
        }
    }
}

impl Session {
    pub fn open_clip(&mut self, project: &Project, id: Uid) {
        self.selection.detail_clip = Some(id);
        self.selection.track = project.clip_track(id).map(|t| t.id);
        self.detail_tab = DetailTab::Clip;
        self.show_detail = true;
    }

    pub fn open_lane(&mut self, track: Uid, lane: usize) {
        self.selection.track = Some(track);
        self.selection.lane = Some((track, lane));
        self.detail_tab = DetailTab::Automation;
        self.show_detail = true;
    }
}
