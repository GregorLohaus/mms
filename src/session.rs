use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

use crate::model::{Branch, Project, Uid};
use crate::ui::window::Standing;

pub struct FileDrag(pub PathBuf);

/// A folder dragged out of the browser, for what takes all the files in one.
pub struct FolderDrag(pub PathBuf);

/// Clips dragged in the arranger.
pub struct ClipDrag {
    pub clips: Vec<Uid>,
    /// Those that can be samples (see `clip_sample`).
    pub sounding: Vec<Uid>,
}

pub struct TrackDrag(pub Vec<Uid>);

/// An entry of the clip bank being dragged, by its id: where it is dropped takes it as a new clip
/// (`Project::clip_from_bank`).
pub struct BankDrag(pub Uid);

/// A slot of the Clip Launcher being dragged, by its track and row: where it is dropped on another
/// slot takes its clip (moved, or copied with the copy modifier held).
pub struct SlotDrag(pub Uid, pub usize);

pub enum PreviewCommand {
    /// Plays the file previewed from a point of its loop, in beats; None starts it on the song's
    /// next beat.
    Play(PathBuf, Option<f64>),
    Stop,
}

/// How a previewed file plays: stretched to the song's tempo and looped, at least a grid long.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PreviewTake {
    /// The tempo found in the file, if any.
    pub found: Option<f64>,
    /// How many times as fast as it is the file plays.
    pub speed: f64,
    /// How long the loop is, in beats.
    pub beats: f64,
    /// The song's tempo it was made for.
    pub tempo: f64,
}

impl PreviewTake {
    /// A file `duration` seconds long, found to be at `found` BPM, in a song at `tempo` whose grid
    /// is `snap`: stretched as little as can be to the song, its loop a whole number of grid steps.
    pub fn new(found: Option<f64>, duration: f64, tempo: f64, snap: Snap) -> Self {
        let speed = found.map_or(1.0, |bpm| tempo / crate::model::fit_tempo(bpm, duration, tempo));
        let beats = crate::model::seconds_to_beats(duration / speed, tempo);
        let beats = match snap {
            Snap::Grid(g) => (beats / g).round().max(1.0) * g,
            Snap::Off => beats.max(1e-3),
        };
        Self { found: found.map(|bpm| crate::model::file_tempo(bpm, duration)), speed, beats, tempo }
    }

    /// The loop's length in frames at `rate`.
    pub fn frames(&self, rate: u32) -> usize {
        (crate::model::beats_to_seconds(self.beats, self.tempo) * rate as f64).round().max(1.0) as usize
    }

    /// The beat of the loop at frame `frame` of it, at `rate`.
    pub fn beat(&self, frame: u64, rate: u32) -> f64 {
        crate::model::seconds_to_beats(frame as f64 / rate.max(1) as f64, self.tempo)
    }

    /// The second of the file played on beat `beat` of the loop.
    pub fn source(&self, beat: f64) -> f64 {
        crate::model::beats_to_seconds(beat, self.tempo) * self.speed
    }
}

pub struct FilePreview {
    pub path: PathBuf,
    pub playing: bool,
    /// Where it was paused, in beats of its loop.
    pub position: f64,
    /// How it plays, once its tempo is known.
    pub take: Option<PreviewTake>,
    /// Where it is now, in beats of its loop, while it plays.
    pub at: Option<f64>,
}

impl FilePreview {
    pub fn new(path: PathBuf) -> Self {
        Self { path, playing: false, position: 0.0, take: None, at: None }
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    /// Where it is, in beats of its loop.
    pub fn now(&self) -> f64 {
        if self.playing { self.at.unwrap_or(0.0) } else { self.position }
    }

    /// Starts it on the song's next beat, or where it was paused.
    pub fn play(&mut self) -> PreviewCommand {
        let from = (self.position > 1e-9).then_some(self.position);
        self.playing = true;
        self.at = None;
        PreviewCommand::Play(self.path.clone(), from)
    }

    pub fn pause(&mut self) -> PreviewCommand {
        self.position = self.now();
        self.playing = false;
        self.at = None;
        PreviewCommand::Stop
    }

    /// Moves to beat `position` of its loop.
    pub fn seek(&mut self, position: f64) -> Option<PreviewCommand> {
        self.position = position.max(0.0);
        if self.playing {
            self.at = Some(self.position);
            Some(PreviewCommand::Play(self.path.clone(), Some(self.position)))
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Pointer,
    Time,
    Pen,
    Erase,
    Slice,
    /// Draws a note of the grid's length in every step it is dragged over; for the rest it is the pen.
    Brush,
}

impl Tool {
    pub const ALL: [(Tool, &'static str); 6] = [
        (Tool::Pointer, "Select"),
        (Tool::Time, "Time"),
        (Tool::Pen, "Pen"),
        (Tool::Erase, "Erase"),
        (Tool::Slice, "Slice"),
        (Tool::Brush, "Brush"),
    ];

    pub fn key(self) -> &'static str {
        match self {
            Tool::Pointer => "pointer",
            Tool::Time => "time",
            Tool::Pen => "pen",
            Tool::Erase => "erase",
            Tool::Slice => "slice",
            Tool::Brush => "brush",
        }
    }

    /// The shortcut that picks it.
    pub fn action(self) -> crate::keymap::Action {
        use crate::keymap::Action;
        match self {
            Tool::Pointer => Action::ToolSelect,
            Tool::Time => Action::ToolTime,
            Tool::Pen => Action::ToolPen,
            Tool::Erase => Action::ToolErase,
            Tool::Slice => Action::ToolSlice,
            Tool::Brush => Action::ToolBrush,
        }
    }

    /// Whether it puts something where it is clicked: the pen or the brush.
    pub fn draws(self) -> bool {
        matches!(self, Tool::Pen | Tool::Brush)
    }

    pub fn from_key(key: &str) -> Option<Tool> {
        Tool::ALL.iter().map(|t| t.0).find(|t| t.key() == key)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileAction {
    New,
    Open,
    Save,
    SaveAs,
    Close,
    Quit,
}

/// What the project tabs asked for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProjectRequest {
    Show(usize),
    Close(usize),
}

/// A project tab as the bar shows it.
#[derive(Clone, PartialEq, Debug)]
pub struct ProjectTab {
    pub name: String,
    pub path: Option<PathBuf>,
    pub dirty: bool,
}

/// What a device editor's window is of: a device, or the sound of one of a drum machine's pads.
pub type EditorOf = (Uid, Option<usize>);

/// A plugin being loaded, to be the device `id`.
#[derive(Clone, Debug)]
pub struct Arriving {
    pub id: Uid,
    pub name: String,
    pub goes: Goes,
}

/// Where a device goes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Goes {
    /// To a track: into one of its chains, so many devices along it, or where it fits last.
    To(Uid, Option<(Option<Branch>, usize)>),
    /// Into the place of a device.
    InsteadOf(Uid),
    /// Beside a plugin that isn't installed, to stand in for it.
    StandIn(Uid),
}

/// The part of the session that belongs to one project, kept with it while another is in front.
#[derive(Default)]
pub struct ProjectView {
    selection: Selection,
    transport: Transport,
    synth_editors: BTreeSet<Uid>,
    pad_editors: BTreeSet<(Uid, usize)>,
    standing: HashMap<EditorOf, Standing>,
    open_outputs: BTreeSet<crate::model::Branch>,
    editors_seen: BTreeSet<Uid>,
    editor_focus: Option<Uid>,
    midi_device: Option<Uid>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ClipView {
    Clip,
    /// The notes sung in an audio clip on its own; a clip of another kind as `Clip`.
    Pitch,
    Timeline,
}

/// Where the keyboard's editing shortcuts go: the arranger, or the Editor (also taken by
/// clicking the Automation view, so the arranger's shortcuts stay out of the way there).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    Arranger,
    Editor,
    /// A clip clicked in the arranger, which the editor shows: the editor has the keys first, and those it
    /// has no use for are the arranger's.
    Clip,
    /// The device panel, whose keys copy, paste and remove the devices picked in it.
    Devices,
    /// The Paint panel, whose keys step through frames and pick tools.
    Paint,
}

impl Focus {
    /// Whether the editor's shortcuts are heard.
    pub fn edits(self) -> bool {
        matches!(self, Focus::Editor | Focus::Clip)
    }

    /// Whether the arranger's are.
    pub fn arranges(self) -> bool {
        matches!(self, Focus::Arranger | Focus::Clip)
    }
}

/// Notes copied in the note editor, from the step of the grid the first is in, to paste from another.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct NoteBoard(pub Vec<crate::model::Note>);

/// The snap grid as picked: off, a note value, or one that follows each view's zoom.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Grid {
    Off,
    Fixed(f64),
    /// The finest note value whose lines stand far enough apart where it shows, at a density from
    /// `Grid::DENSITIES` (higher is finer).
    Auto(i32),
}

impl Grid {
    /// How far apart, in points, an automatic grid's lines stand at least at density 0; each step
    /// denser halves it.
    const AUTO_SPACING: f32 = 24.0;
    const DENSITIES: std::ops::RangeInclusive<i32> = -2..=2;

    /// The grids offered: a whole note down to a 32nd, each also dotted or a triplet.
    pub fn values() -> Vec<crate::model::division::Value> {
        crate::model::division::notes(1, 32)
    }

    /// What it snaps to in a view showing `px_per_beat`.
    pub fn snap(self, px_per_beat: f32) -> Snap {
        match self {
            Grid::Off => Snap::Off,
            Grid::Fixed(g) => Snap::Grid(g),
            Grid::Auto(density) => {
                let spacing = Self::AUTO_SPACING / 2f32.powi(density);
                let values = Self::values();
                let fits = values.iter().rev().map(|v| v.beats).find(|b| *b as f32 * px_per_beat >= spacing);
                Snap::Grid(fits.unwrap_or(values[0].beats))
            }
        }
    }

    /// The next finer grid, played as this one is, stopping at the finest (an automatic one denser);
    /// with snapping off it switches on as `last`.
    pub fn finer(self, last: Grid) -> Grid {
        match self {
            Grid::Off => last,
            Grid::Fixed(g) => Grid::Fixed(crate::model::division::step(g, &Self::values(), 1)),
            Grid::Auto(d) => Grid::Auto((d + 1).min(*Self::DENSITIES.end())),
        }
    }

    /// The next coarser grid, played as this one is, stopping at a whole note (an automatic one
    /// sparser); with snapping off it switches on as `last`.
    pub fn coarser(self, last: Grid) -> Grid {
        match self {
            Grid::Off => last,
            Grid::Fixed(g) => Grid::Fixed(crate::model::division::step(g, &Self::values(), -1)),
            Grid::Auto(d) => Grid::Auto((d - 1).max(*Self::DENSITIES.start())),
        }
    }

    pub fn label(self) -> String {
        match self {
            Grid::Off => "Off".into(),
            Grid::Fixed(g) => crate::model::division::label(g, &Self::values()),
            Grid::Auto(_) => "Auto".into(),
        }
    }

    /// Reads a grid as `label` writes it ("Off", "Auto", "1/8", "1/8T").
    pub fn parse(text: &str) -> Option<Grid> {
        match text.to_lowercase().as_str() {
            "off" => Some(Grid::Off),
            "auto" => Some(Grid::Auto(0)),
            _ => crate::model::division::parse(text, &Self::values()).map(Grid::Fixed),
        }
    }
}

/// What a view snaps to: its grid at its zoom.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Snap {
    Off,
    Grid(f64),
}

impl Snap {
    pub fn label(self) -> String {
        match self {
            Snap::Off => "Off".into(),
            Snap::Grid(g) => crate::model::division::label(g, &Grid::values()),
        }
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

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TimeSelection {
    pub start: f64,
    pub end: f64,
}

#[derive(Default, Clone, PartialEq, Debug)]
pub struct Selection {
    pub track: Option<Uid>,
    pub tracks: BTreeSet<Uid>,
    pub clips: BTreeSet<Uid>,
    /// The clip the Editor shows on its own.
    pub editor_clip: Option<Uid>,
    pub lane: Option<(Uid, usize)>,
    pub notes: BTreeSet<u32>,
    /// The notes are the timeline editor's ids for notes from several clips, which it checks
    /// against the clips itself, rather than ids in the editor clip.
    pub merged_notes: bool,
    pub time: Option<TimeSelection>,
    /// The tracks a time selection takes the clips of.
    pub time_tracks: BTreeSet<Uid>,
    /// Or the automation lanes it takes the curves of, by track and lane index.
    pub time_lanes: BTreeSet<(Uid, usize)>,
    /// The devices picked in the device panel, all on one track.
    pub devices: BTreeSet<Uid>,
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

    pub fn selected_tracks(&self) -> Vec<Uid> {
        match self.track {
            Some(t) if self.tracks.len() > 1 && self.tracks.contains(&t) => self.tracks.iter().copied().collect(),
            Some(t) => vec![t],
            None => Vec::new(),
        }
    }

    pub fn toggle_track(&mut self, id: Uid) {
        if self.tracks.len() < 2 || !self.track.is_some_and(|t| self.tracks.contains(&t)) {
            self.tracks = self.track.into_iter().collect();
        }
        if self.tracks.remove(&id) {
            if self.track == Some(id) {
                self.track = self.tracks.iter().next().copied();
            }
        } else {
            self.tracks.insert(id);
            self.track = Some(id);
        }
    }

    /// Picks the device `id` on `track` alone, or with `additive` adds it to those picked on that
    /// track, or takes it out.
    pub fn select_device(&mut self, track: &crate::model::Track, id: Uid, additive: bool) {
        if additive {
            self.devices.retain(|d| track.devices.iter().any(|x| x.id == *d));
            if !self.devices.remove(&id) {
                self.devices.insert(id);
            }
        } else {
            self.devices = BTreeSet::from([id]);
        }
    }

    /// The devices picked that are on `track`, in its order.
    pub fn devices_on<'a>(&self, track: &'a crate::model::Track) -> Vec<&'a crate::model::Device> {
        track.devices.iter().filter(|d| self.devices.contains(&d.id)).collect()
    }

    pub fn prune(&mut self, project: &Project) {
        self.clips.retain(|id| project.locate_clip(*id).is_some());
        self.devices.retain(|id| project.tracks.iter().chain(std::iter::once(&project.master)).any(|t| t.devices.iter().any(|d| d.id == *id)));
        self.tracks.retain(|id| project.track(*id).is_some());
        if let Some(id) = self.editor_clip
            && project.clip(id).is_none()
        {
            self.editor_clip = None;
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
        match self.editor_clip.and_then(|id| project.clip(id)).map(|c| &c.content) {
            _ if self.merged_notes => {}
            // A sliced clip's notes are named in the editor as heard, through each slice: it keeps
            // its own ids, which the clip's notes don't have.
            Some(crate::model::ClipContent::Midi(m)) if !m.slices.is_empty() => {}
            Some(crate::model::ClipContent::Midi(m)) => {
                let shown: std::collections::HashSet<u32> = m.comped().iter().map(|n| n.id).collect();
                self.notes.retain(|n| shown.contains(n));
            }
            _ => self.notes.clear(),
        }
        self.time_tracks.retain(|id| project.track(*id).is_some());
        self.time_lanes.retain(|(id, lane)| project.track(*id).is_some_and(|t| *lane < t.automation.len()));
        if self.time.is_none() {
            self.time_tracks.clear();
            self.time_lanes.clear();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum TransportCommand {
    Play(f64),
    Pause,
    Seek(f64),
}

pub struct Transport {
    pub playing: bool,
    pub looping: bool,
    pub follow: bool,
    pub playhead: f64,
    pub play_origin: f64,
    pub cue: Option<f64>,
    pub commands: Vec<TransportCommand>,
    pub recording: bool,
    pub recording_clip: Option<Uid>,
    pub counting: bool,
    pub record_request: bool,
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
            cue: None,
            commands: Vec::new(),
            recording: false,
            recording_clip: None,
            counting: false,
            record_request: false,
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

    /// Plays from the remembered position (where the time tool, the ruler or a clip last put it),
    /// else from the playhead; playing, pauses.
    pub fn toggle_from_cue(&mut self) {
        if !self.playing
            && let Some(cue) = self.cue
        {
            self.seek(cue);
        }
        self.toggle();
    }

    /// Puts the playhead at `beat` and remembers it as where playing starts.
    pub fn locate(&mut self, beat: f64) {
        self.seek(beat);
        self.cue = Some(self.playhead);
    }

    /// Remembers `beat` as where playing starts, leaving the playhead where it is.
    pub fn cue_at(&mut self, beat: f64) {
        self.cue = Some(beat.max(0.0));
    }

    pub fn play(&mut self) {
        self.play_with(0.0);
    }

    pub fn play_with(&mut self, count_in: f64) {
        self.playing = true;
        self.play_origin = self.playhead;
        self.last_tick = Some(Instant::now());
        self.commands.push(TransportCommand::Play(count_in));
    }

    pub fn toggle_record(&mut self) {
        self.record_request = true;
    }

    pub fn pause(&mut self) {
        self.playing = false;
        self.last_tick = None;
        self.commands.push(TransportCommand::Pause);
    }

    pub fn stop(&mut self) {
        let target = if self.playing { self.play_origin } else { 0.0 };
        if self.playing {
            self.pause();
        }
        self.seek(target);
    }

    pub fn seek(&mut self, beat: f64) {
        self.playhead = beat.max(0.0);
        self.play_origin = self.playhead;
        self.commands.push(TransportCommand::Seek(self.playhead));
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
        self.playhead += crate::model::seconds_to_beats(dt, tempo);
        let (start, end) = loop_range;
        if self.looping && end > start && before < end && self.playhead >= end {
            self.playhead = start + (self.playhead - end) % (end - start);
        }
    }
}

/// What the Paint panel draws with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PaintTool {
    Brush,
    /// Strokes that take away what is under them.
    Eraser,
    /// Straight strokes from where the pen goes down to where it comes up.
    Line,
}

impl PaintTool {
    pub const ALL: [PaintTool; 3] = [PaintTool::Brush, PaintTool::Eraser, PaintTool::Line];

    pub fn label(self) -> &'static str {
        match self {
            PaintTool::Brush => "Brush",
            PaintTool::Eraser => "Eraser",
            PaintTool::Line => "Line",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            PaintTool::Brush => "brush",
            PaintTool::Eraser => "eraser",
            PaintTool::Line => "line",
        }
    }
}

/// What the Paint panel shows behind the frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Backdrop {
    Paper,
    /// The rest of the song's picture at the playhead.
    Song,
}

/// The Paint panel's brush: the tool, its colour (straight RGBA), its width in pixels of a
/// 1080-line frame, how much it steadies a shaky hand and how much its strokes thin toward their
/// ends (0 to 1 each), and what shows behind the frame: the song as strong as `song_opacity`
/// (0 to 1) over the paper.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Brush {
    pub tool: PaintTool,
    pub color: [u8; 4],
    pub size: f32,
    pub smoothing: f32,
    pub taper: f32,
    pub backdrop: Backdrop,
    pub song_opacity: f32,
}

impl Default for Brush {
    fn default() -> Self {
        Self { tool: PaintTool::Brush, color: [20, 20, 24, 255], size: 8.0, smoothing: 0.4, taper: 0.6, backdrop: Backdrop::Paper, song_opacity: 0.6 }
    }
}

/// What a key played with the mouse is on.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Keyboard {
    /// The keyboard in a device's editor.
    Device(Uid),
    /// The piano roll of a track's clips. It is asked for anew each frame the note is held.
    Track(Uid),
}

pub struct Session {
    pub selection: Selection,
    pub transport: Transport,
    pub grid: Grid,
    /// The layout tabs: which panels are where.
    pub layouts: crate::ui::layout::Layouts,
    /// The panels of several views as tabs, from the configuration.
    pub tabbed_panels: Vec<crate::ui::layout::TabbedPanel>,
    /// The tab open in each tabbed panel, by its name.
    pub tabs: HashMap<String, crate::ui::layout::View>,
    /// The panel (by key) each view was last clicked in. When several panels could show a view,
    /// this one does.
    pub view_owners: HashMap<crate::ui::layout::View, String>,
    /// The tabbed panel clicked last, whose tabs Next Tab steps through.
    pub recent_tabbed: Option<String>,
    pub clip_view: ClipView,
    pub focus: Focus,
    pub show_audio_settings: bool,
    pub file_request: Option<FileAction>,
    /// The report box is asked for.
    pub report_request: bool,
    pub action_label: Option<String>,
    /// The entry of the clip bank chosen last.
    pub bank_chosen: Option<Uid>,
    /// What the Clip Launcher plays, each person's own.
    pub launch: crate::launch::Launch,
    /// The playhead of the slot open in the editor while it doesn't play (see `playhead_in`).
    pub slot_beat: f64,
    /// The groups folded in the Clip Launcher, their tracks' columns out of it: apart from how they
    /// are folded in the arranger, and none at first.
    pub launcher_folded: BTreeSet<Uid>,
    pub tool: Tool,
    pub history_jump: Option<usize>,
    pub preview_file: Option<FilePreview>,
    pub preview_command: Option<PreviewCommand>,
    pub show_settings: bool,
    /// How agents reach mms, and which did.
    pub agents: crate::mcp::server::Shown,
    pub show_render: bool,
    pub render_request: Option<PathBuf>,
    pub bounce_request: Option<crate::bounce::Bounce>,
    /// Clips to make samples of and say the files of (see `clip_sample`).
    pub sample_requests: Vec<Uid>,
    /// Slices to join that take a file for it (see `joining`).
    pub join_request: Option<crate::joining::Join>,
    /// Clips copied. What of clips, a time in them and notes was copied last is the only one there is, so
    /// that a paste is of that: `keep_clips`, `keep_time` and `keep_notes` put it here.
    pub clipboard: Option<crate::ops::Clipboard>,
    pub note_clipboard: Option<NoteBoard>,
    /// How each edit of notes was last set: the grid it was opened on, the one picked, and the rest.
    pub note_edits: HashMap<crate::model::note_ops::LayerKind, (f64, f64, crate::model::note_ops::LayerSettings)>,
    /// Devices copied in the device panel, for pasting onto a track.
    pub device_clipboard: Option<crate::model::DeviceBoard>,
    pub synth_editors: std::collections::BTreeSet<Uid>,
    /// The drum machine pads whose sounds are open in their synth's editor: the machine and the pad.
    pub pad_editors: std::collections::BTreeSet<(Uid, usize)>,
    /// How the windows of the devices' editors stand, also of those closed since.
    pub standing: HashMap<EditorOf, Standing>,
    /// The device outputs whose parallel chains are unfolded in the device panel.
    pub open_outputs: std::collections::BTreeSet<crate::model::Branch>,
    /// The drum machine pattern played from its editor (the machine and the pattern), held as a
    /// live note on its track for as long as it plays.
    pub pattern_play: Option<(Uid, usize)>,
    /// Since when that pattern has played from its first step.
    pub pattern_play_since: Option<std::time::Instant>,
    /// The key the mouse holds down on a keyboard, or the note it draws or drags: whose, the pitch and
    /// how hard.
    pub key_play: Option<(Keyboard, u8, f32)>,
    /// The modulator (its device, and its place there) mapping parameters: clicking one maps or
    /// unmaps it.
    pub mapping: Option<(Uid, usize)>,
    /// The modulator used last, whose amount Alt-dragging a parameter sets.
    pub modulator: Option<(Uid, usize)>,
    /// What the Paint panel draws with.
    pub brush: Brush,
    /// The Chroma Key whose screen colour the next click in the preview picks.
    pub key_pick: Option<Uid>,
    /// The Mask or Transform whose handles are in the preview.
    pub placing: Option<Uid>,
    /// The plugins being loaded for the project in front, which has them once they are (`ui::devices::land`).
    pub arriving: Vec<Arriving>,
    /// A screen colour picked in the preview, for the app to give its Chroma Key.
    pub picked_key: Option<(Uid, [u8; 3])>,
    pub render_cancel: bool,
    pub render_status: Option<(f32, String)>,
    pub export_requests: Vec<(Vec<Uid>, PathBuf)>,
    pub auto_stretch: Vec<Uid>,
    pub status: Option<(String, Instant)>,
    pub plugin_list: Vec<crate::plugin::PluginInfo>,
    pub scanning_plugins: bool,
    pub rescan_plugins: bool,
    pub plugin_paths: Vec<PathBuf>,
    pub plugin_disabled: HashMap<Uid, std::sync::Arc<std::collections::HashSet<u32>>>,
    pub plugin_error: Option<String>,
    pub meters: HashMap<Uid, [f32; 2]>,
    pub scope: std::collections::VecDeque<[f32; 2]>,
    /// The Scope panel: its window and what it shows, and what the Scope devices sent it.
    pub scope_panel: crate::ui::scope::ScopePanel,
    pub meters_panel: crate::ui::meters::MetersPanel,
    pub probes: HashMap<Uid, std::collections::VecDeque<crate::audio::Probe>>,
    /// The devices that rest: nothing goes into them and nothing comes out, so they aren't run.
    pub resting: HashSet<Uid>,
    /// How many probes each device has sent in total, so scopes can group them by a fixed count.
    pub probes_seen: HashMap<Uid, u64>,
    /// When each device last sent a probe.
    pub probes_heard: HashMap<Uid, std::time::Instant>,
    /// The recent input and output of the effects whose editors show a spectrum.
    pub taps: HashMap<Uid, crate::audio::Tap>,
    /// What each open Polysynth's Granular oscillators and each open Freeze's grains were last doing,
    /// and when it came.
    pub grains: HashMap<(Uid, usize), (crate::audio::grains::GrainView, std::time::Instant)>,
    /// Files asked to go into Samplers, and those being gone through (see `sampling`).
    pub sampler_asked: Vec<crate::sampling::Asked>,
    pub sampler_loading: Vec<crate::sampling::Asked>,
    /// What each open Vocoder's bands were last doing, and when it came.
    pub bands: HashMap<Uid, (crate::audio::vocoder::BandView, std::time::Instant)>,
    /// What went through the note effects whose editors are open, while sound runs.
    pub flows: HashMap<Uid, crate::audio::note_fx::Flow>,
    /// The sample rate the taps were recorded at.
    pub tap_rate: f32,
    /// Each track's plugin latency and how long it is held back for slower ones, and how late the
    /// whole mix is; in samples at `tap_rate`.
    pub latency: HashMap<Uid, (u32, u32)>,
    /// What a track's input can be on this computer, as the engine finds it.
    pub inputs: Option<crate::audio::Inputs>,
    pub mix_latency: u32,
    /// Tracks the arranger asked to duplicate; the app does it once plugin states are synced.
    /// When a script was last written in, until that is a step of the history.
    pub script_written: Option<Instant>,
    /// The Script whose notes are to be written into a clip.
    pub notes_to_clip: Option<Uid>,
    pub duplicate_tracks: Vec<Uid>,
    /// The grid to come back to when snapping is switched on again: never off.
    pub last_grid: Grid,
    /// How far apart beats are in the arranger, in points: what snaps outside a view of its own
    /// (recording, the paint view's frame keys, agents) snaps to the grid as it shows there.
    pub arranger_zoom: f32,
    /// Slices copied or cut, to paste into a sliced clip.
    /// Slices copied with what each plays, to paste as slices of their own.
    pub slice_clipboard: crate::model::SliceBoard,
    /// A time range of a clip copied, to paste as written or sliced.
    pub range_clipboard: Option<crate::model::TimeBoard>,
    /// The slices picked in the editor: the clip and its slices' ids.
    pub slices: Option<(crate::model::Uid, std::collections::BTreeSet<u32>)>,
    /// Automation lanes are shown under tracks (and in the timeline editor) when this is on.
    pub show_automation: bool,
    /// The device editor that takes live MIDI: the last one opened or clicked, while it stays open.
    pub editor_focus: Option<Uid>,
    /// Editors open last frame, to notice newly opened ones.
    pub editors_seen: BTreeSet<Uid>,
    /// The device whose editor currently receives live MIDI, if any.
    pub midi_device: Option<Uid>,
    /// Note layers are drawn (and can be edited) in the arranger.
    pub show_layers: bool,
    /// Notes' expression curves are drawn (and can be edited) over them in the note editor.
    pub show_expression: bool,
    /// Clicks on the notes edit the shown expression curve's points instead of the notes.
    pub expression_edit: bool,
    /// Whether the piano roll shows only the rows that matter: what the instrument plays, else the
    /// scale's notes, and always the notes there are.
    pub fold: bool,
    /// Which expression curve the note editor draws over the notes.
    pub expression: crate::model::ExpressionKind,
    /// What the lane under the note editor shows and edits.
    pub note_lane: NoteLane,
    pub midi_activity: (u64, Option<Instant>),
    /// The computer keyboard played as a MIDI keyboard.
    pub keys: crate::keyboard_midi::KeyboardMidi,
    /// The open projects, in tab order, and which one is in front.
    pub projects: Vec<ProjectTab>,
    pub front_project: usize,
    pub project_request: Option<ProjectRequest>,
    /// What the preset menu of a plugin asked for.
    pub preset_request: Option<(Uid, crate::app::presets::PresetRequest)>,
    /// The windows for editing together, and what they asked for.
    pub multiplayer: crate::ui::multiplayer::Windows,
    /// The others in the session of the project in front, and their cursors.
    pub people: crate::ui::people::People,
}

impl Session {
    /// What snaps outside a view of its own snaps to: the grid as the arranger shows it.
    pub fn snap(&self) -> Snap {
        self.grid.snap(self.arranger_zoom)
    }

    /// Whether a device's live views (scopes, spectra) follow it now: while the song plays, or
    /// while it is hearing anything, as when a key or an editor's Play sounds through it.
    pub fn hearing(&self, device: Uid) -> bool {
        let recent = |t: &std::time::Instant| t.elapsed().as_secs_f32() < 0.3;
        self.transport.playing || self.probes_heard.get(&device).is_some_and(recent) || self.taps.get(&device).and_then(|t| t.heard.as_ref()).is_some_and(recent)
    }

    /// Unfolds the parallel chain on `branch` in the device panel, folding the others on its
    /// device's outputs: one shows at a time.
    pub fn show_output(&mut self, branch: crate::model::Branch) {
        self.open_outputs.retain(|b| b.source != branch.source);
        self.open_outputs.insert(branch);
    }

    /// A latency in samples as milliseconds, for showing.
    pub fn latency_text(&self, samples: u32) -> String {
        format!("{:.1} ms", samples as f32 / self.tap_rate.max(1.0) * 1000.0)
    }

    /// What a track's latency means, for its hover text.
    pub fn latency_hint(&self, track: Uid) -> Option<String> {
        let (own, wait) = self.latency.get(&track).copied()?;
        let mut lines = Vec::new();
        if own > 0 {
            lines.push(format!("Its plugins delay it {} ({own} samples)", self.latency_text(own)));
        }
        if wait > 0 {
            lines.push(format!("Held back {} to line up with slower tracks", self.latency_text(wait)));
        }
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    /// Takes out what belongs to the project in front, for it to go into the background, and
    /// forgets what the engine reported about it.
    pub fn park(&mut self) -> ProjectView {
        let mut transport = std::mem::take(&mut self.transport);
        if transport.playing {
            transport.pause();
        }
        transport.commands.clear();
        self.meters.clear();
        self.scope.clear();
        self.probes.clear();
        self.probes_seen.clear();
        self.probes_heard.clear();
        self.taps.clear();
        self.flows.clear();
        self.plugin_disabled.clear();
        self.history_jump = None;
        self.auto_stretch.clear();
        self.duplicate_tracks.clear();
        self.action_label = None;
        self.placing = None;
        self.arriving.clear();
        ProjectView {
            selection: std::mem::take(&mut self.selection),
            transport,
            synth_editors: std::mem::take(&mut self.synth_editors),
            pad_editors: std::mem::take(&mut self.pad_editors),
            standing: std::mem::take(&mut self.standing),
            open_outputs: std::mem::take(&mut self.open_outputs),
            editors_seen: std::mem::take(&mut self.editors_seen),
            editor_focus: self.editor_focus.take(),
            midi_device: self.midi_device.take(),
        }
    }

    /// Puts back what `park` took out, for its project coming to the front.
    pub fn unpark(&mut self, view: ProjectView) {
        self.selection = view.selection;
        self.transport = view.transport;
        self.synth_editors = view.synth_editors;
        self.pad_editors = view.pad_editors;
        self.standing = view.standing;
        self.open_outputs = view.open_outputs;
        self.editors_seen = view.editors_seen;
        self.editor_focus = view.editor_focus;
        self.midi_device = view.midi_device;
    }
}

impl Default for Session {
    fn default() -> Self {
        Self {
            selection: Selection::default(),
            transport: Transport::default(),
            grid: Grid::Auto(0),
            layouts: crate::ui::layout::Layouts::default(),
            tabbed_panels: crate::ui::layout::TabbedPanel::defaults(),
            tabs: HashMap::new(),
            view_owners: HashMap::new(),
            recent_tabbed: None,
            clip_view: ClipView::Clip,
            focus: Focus::Arranger,
            show_audio_settings: false,
            file_request: None,
            report_request: false,
            action_label: None,
            bank_chosen: None,
            launch: Default::default(),
            slot_beat: 0.0,
            launcher_folded: BTreeSet::new(),
            tool: Tool::Pointer,
            history_jump: None,
            preview_file: None,
            preview_command: None,
            show_settings: false,
            agents: Default::default(),
            show_render: false,
            render_request: None,
            bounce_request: None,
            sample_requests: Vec::new(),
            join_request: None,
            clipboard: None,
            note_clipboard: None,
            note_edits: HashMap::new(),
            device_clipboard: None,
            synth_editors: Default::default(),
            pad_editors: Default::default(),
            standing: Default::default(),
            open_outputs: Default::default(),
            pattern_play: None,
            pattern_play_since: None,
            key_play: None,
            mapping: None,
            modulator: None,
            key_pick: None,
            placing: None,
            arriving: Vec::new(),
            brush: Brush::default(),
            picked_key: None,
            render_cancel: false,
            render_status: None,
            export_requests: Vec::new(),
            auto_stretch: Vec::new(),
            status: None,
            plugin_list: Vec::new(),
            scanning_plugins: false,
            rescan_plugins: false,
            plugin_paths: crate::plugin::scan::extra_paths(),
            plugin_disabled: HashMap::new(),
            plugin_error: None,
            meters: HashMap::new(),
            scope: std::collections::VecDeque::new(),
            scope_panel: Default::default(),
            meters_panel: Default::default(),
            probes: HashMap::new(),
            resting: HashSet::new(),
            probes_seen: HashMap::new(),
            probes_heard: HashMap::new(),
            taps: HashMap::new(),
            grains: HashMap::new(),
            sampler_asked: Vec::new(),
            sampler_loading: Vec::new(),
            bands: HashMap::new(),
            flows: HashMap::new(),
            tap_rate: 48000.0,
            latency: HashMap::new(),
            inputs: None,
            mix_latency: 0,
            script_written: None,
            notes_to_clip: None,
            duplicate_tracks: Vec::new(),
            last_grid: Grid::Auto(0),
            arranger_zoom: 40.0,
            slice_clipboard: Default::default(),
            range_clipboard: None,
            slices: None,
            show_automation: true,
            editor_focus: None,
            editors_seen: BTreeSet::new(),
            midi_device: None,
            show_layers: true,
            show_expression: true,
            expression_edit: false,
            fold: false,
            expression: crate::model::ExpressionKind::Pitch,
            note_lane: NoteLane::Velocity,
            midi_activity: (0, None),
            keys: Default::default(),
            projects: Vec::new(),
            front_project: 0,
            project_request: None,
            preset_request: None,
            multiplayer: Default::default(),
            people: Default::default(),
        }
    }
}

impl Session {
    /// Opens the editor of `device`, or of the sound of its `pad`, whole.
    pub fn open_editor(&mut self, device: Uid, pad: Option<usize>) {
        if let Some(standing) = self.standing.get_mut(&(device, pad)) {
            standing.collapsed = false;
        }
        match pad {
            Some(pad) => self.pad_editors.insert((device, pad)),
            None => self.synth_editors.insert(device),
        };
    }

    pub fn close_editor(&mut self, device: Uid, pad: Option<usize>) {
        match pad {
            Some(pad) => self.pad_editors.remove(&(device, pad)),
            None => self.synth_editors.remove(&device),
        };
    }

    /// Has the window of an editor stand as `standing` says.
    pub fn stand_editor(&mut self, device: Uid, pad: Option<usize>, standing: Standing) {
        if standing != self.standing.get(&(device, pad)).copied().unwrap_or_default() {
            self.standing.insert((device, pad), standing);
        }
    }

    /// Whether a click in the panel `clicked` closes the editors whose windows are neither pinned nor
    /// collapsed: in any but the one of the devices, whose modulators are mapped onto an editor's knobs.
    pub fn closes_editors(&self, clicked: &crate::ui::layout::Panel) -> bool {
        self.shown_in(clicked) != Some(crate::ui::layout::View::Devices)
    }

    /// Whether the window of an editor stays through such a click.
    pub fn editor_stays(&self, of: EditorOf) -> bool {
        self.standing.get(&of).is_some_and(|s| s.stays())
    }

    /// Closes those that such a click in `clicked` closes, but for plugins', which `PluginHost` has.
    pub fn close_unpinned_editors(&mut self, clicked: &crate::ui::layout::Panel) {
        if !self.closes_editors(clicked) {
            return;
        }
        let stays = |of: EditorOf| self.standing.get(&of).is_some_and(|s| s.stays());
        self.synth_editors.retain(|device| stays((*device, None)));
        self.pad_editors.retain(|(device, pad)| stays((*device, Some(*pad))));
    }

    /// Has clip `id` be the one the editor shows, where that is in sight, and brings nothing up: what
    /// a drag of it does, which a window coming up would be in the way of.
    pub fn pick_clip(&mut self, project: &Project, id: Uid) {
        // A slot's clip isn't on the timeline: nothing picked there goes with it, nor does the view of
        // a track's timeline show it.
        if project.slot_of(id).is_some() {
            if self.selection.editor_clip != Some(id) {
                self.slot_beat = 0.0;
            }
            self.selection.clips.clear();
            self.selection.time = None;
            self.selection.time_tracks.clear();
            if self.clip_view == ClipView::Timeline {
                self.clip_view = ClipView::Clip;
            }
            self.focus = Focus::Editor;
        }
        self.selection.editor_clip = Some(id);
        self.selection.track = project.clip_track(id).map(|t| t.id);
    }

    /// Opens clip `id` in the editor. `from`, the view it was opened from (a click there): the
    /// editor shows only in another panel, never in place of that view (see `show_view_beside`). An
    /// animation clip brings the window of the Paint panel up as well, where there is one.
    pub fn open_clip(&mut self, project: &Project, id: Uid, from: Option<crate::ui::layout::View>) {
        self.pick_clip(project, id);
        // One of several picked is the arranger's still.
        if self.focus == Focus::Arranger && self.selection.clips.iter().eq([&id]) {
            self.focus = Focus::Clip;
        }
        self.show_from(crate::ui::layout::View::Editor, from);
        if project.clip(id).is_some_and(|c| c.kind() == crate::model::ClipKind::Animation) {
            self.show_paint_window();
        }
    }

    /// Brings up the window the Paint panel is in, unless a docked panel shows it. One the Editor is
    /// a tab of too stays on the Editor.
    fn show_paint_window(&mut self) {
        use crate::ui::layout::{Panel, View};
        let layout = self.layouts.current();
        let views = |p: &Panel| p.views(&self.tabbed_panels);
        let docked = layout.slots().any(|s| self.shown_in(&s.panel) == Some(View::Paint));
        let windows: Vec<Panel> = layout.windows.iter().map(|w| &w.panel).filter(|p| views(p).contains(&View::Paint) && !views(p).contains(&View::Editor)).cloned().collect();
        if !docked {
            self.bring_up(View::Paint, windows);
        }
    }

    /// The view `panel` shows, or would once its window is shown.
    fn shown_in(&self, panel: &crate::ui::layout::Panel) -> Option<crate::ui::layout::View> {
        use crate::ui::layout::Panel;
        match panel {
            Panel::View(v) => Some(*v),
            Panel::Tabs(name) => self.tabbed_panels.iter().find(|t| t.name == *name).and_then(|t| self.open_tab(t)),
        }
    }

    /// The playhead for clip `id`: the song's for one on the timeline. A launcher's slot has one of
    /// its own, in beats of its clip: where it plays, or while it doesn't, where it was last put.
    pub fn playhead_in(&self, project: &Project, id: Uid) -> f64 {
        match project.slot_of(id) {
            Some(_) => self.launch.beat_in(id, self.transport.playhead).unwrap_or(self.slot_beat),
            None => self.transport.playhead,
        }
    }

    /// Puts the playhead of clip `id` (see `playhead_in`) at `beat`, for the song to play from
    /// there where it is the song's.
    pub fn locate_in(&mut self, project: &Project, id: Uid, beat: f64) {
        match project.slot_of(id) {
            Some(_) => self.slot_beat = beat.max(0.0),
            None => self.transport.locate(beat.max(0.0)),
        }
    }

    /// The same, leaving where the song plays from as it was.
    pub fn seek_in(&mut self, project: &Project, id: Uid, beat: f64) {
        match project.slot_of(id) {
            Some(_) => self.slot_beat = beat.max(0.0),
            None => self.transport.seek(beat),
        }
    }

    pub fn keep_clips(&mut self, board: crate::ops::Clipboard) {
        (self.clipboard, self.range_clipboard, self.note_clipboard) = (Some(board), None, None);
    }

    pub fn keep_time(&mut self, board: crate::model::TimeBoard) {
        (self.clipboard, self.range_clipboard, self.note_clipboard) = (None, Some(board), None);
    }

    pub fn keep_notes(&mut self, board: NoteBoard) {
        (self.clipboard, self.range_clipboard, self.note_clipboard) = (None, None, Some(board));
    }

    /// Opens a track's automation lane in the automation editor, as `open_clip` does a clip.
    pub fn open_lane(&mut self, track: Uid, lane: usize, from: Option<crate::ui::layout::View>) {
        self.selection.track = Some(track);
        self.selection.lane = Some((track, lane));
        self.show_from(crate::ui::layout::View::Automation, from);
    }

    fn show_from(&mut self, view: crate::ui::layout::View, from: Option<crate::ui::layout::View>) {
        match from {
            Some(from) => self.show_view_beside(view, from),
            None => self.show_view(view),
        }
    }

    /// Brings `view` up from a click in `from`: in the panels placed now that have it, but not in one
    /// showing `from`, which goes on showing it. With no other panel to show it in, nothing changes.
    /// A click is what egui says is one (`Response::clicked`), let go where it was pressed and within
    /// `max_click_duration`: a press, which may yet be a drag, brings nothing up.
    pub fn show_view_beside(&mut self, view: crate::ui::layout::View, from: crate::ui::layout::View) {
        use crate::ui::layout::Panel;
        let layout = self.layouts.current();
        let hidden = |panel: &Panel| layout.window(panel).is_some_and(|w| !w.open());
        let others: Vec<Panel> = layout.panels().filter(|p| p.views(&self.tabbed_panels).contains(&view) && (hidden(p) || self.shown_in(p) != Some(from))).cloned().collect();
        self.bring_up(view, others);
    }

    /// Opens the tab of `view` in those of `panels` that have tabs, and shows the first in a window
    /// if none is docked.
    fn bring_up(&mut self, view: crate::ui::layout::View, panels: Vec<crate::ui::layout::Panel>) {
        use crate::ui::layout::Panel;
        let layout = self.layouts.current();
        // One in sight rather than one hidden or collapsed.
        let window = panels.iter().filter(|p| layout.window(p).is_some()).min_by_key(|p| layout.window(p).is_some_and(|w| !w.open())).cloned();
        let docked = panels.iter().any(|p| layout.window(p).is_none());
        for panel in panels {
            if let Panel::Tabs(name) = panel {
                self.tabs.insert(name, view);
            }
        }
        if let Some(window) = window.filter(|_| !docked) {
            self.layouts.show_window(&window, true);
        }
    }

    /// Shows the window `panel` is in, or hides it when it is in sight.
    pub fn toggle_window(&mut self, panel: &crate::ui::layout::Panel) {
        match self.layouts.current().window(panel).map(|w| w.hidden) {
            Some(hidden) => self.layouts.show_window(panel, hidden),
            None => self.status = Some((format!("{} is in no window here: Panels puts it in one", panel.label()), std::time::Instant::now())),
        }
    }

    /// Brings a view up: the tab of every tabbed panel that has it, placing a panel with it when
    /// the layout has none.
    pub fn show_view(&mut self, view: crate::ui::layout::View) {
        for panel in self.tabbed_panels.iter().filter(|t| t.tabs.contains(&view)) {
            self.tabs.insert(panel.name.clone(), view);
        }
        self.layouts.reveal(view, &self.tabbed_panels);
        let having = self.layouts.current().panels().filter(|p| p.views(&self.tabbed_panels).contains(&view)).cloned().collect();
        self.bring_up(view, having);
    }

    /// Brings a view up as `show_view` does, but from another layout that has it rather than adding
    /// it to this one.
    pub fn go_to_view(&mut self, view: crate::ui::layout::View) {
        self.layouts.go_to(view, &self.tabbed_panels);
        self.show_view(view);
    }

    /// Which panel (by key) shows each view in the current layout: of the panels that have it open,
    /// the one it was last clicked in, else the first.
    pub fn view_homes(&self) -> HashMap<crate::ui::layout::View, String> {
        let mut open: Vec<(crate::ui::layout::View, String)> = Vec::new();
        for panel in self.layouts.current().visible().filter(|p| p.shown(&self.tabbed_panels)) {
            if let Some(view) = self.shown_in(panel) {
                open.push((view, panel.key()));
            }
        }
        let mut homes = HashMap::new();
        for (view, key) in &open {
            let owner = self.view_owners.get(view).filter(|o| open.contains(&(*view, (*o).clone())));
            homes.entry(*view).or_insert_with(|| owner.cloned().unwrap_or_else(|| key.clone()));
        }
        homes
    }

    /// Opens the next tab of the tabbed panel clicked last (or the first one placed), and shows
    /// its view there.
    pub fn next_tab(&mut self) {
        use crate::ui::layout::Panel;
        let placed = |name: &str| self.layouts.current().visible().any(|p| *p == Panel::Tabs(name.into()));
        let Some(panel) = self.recent_tabbed.as_deref().filter(|n| placed(n)).and_then(|n| self.tabbed_panels.iter().find(|t| t.name == n)).or_else(|| self.tabbed_panels.iter().find(|t| placed(&t.name))) else { return };
        let Some(open) = self.open_tab(panel) else { return };
        let next = panel.tabs[(panel.tabs.iter().position(|v| *v == open).unwrap_or(0) + 1) % panel.tabs.len()];
        let name = panel.name.clone();
        self.tabs.insert(name.clone(), next);
        self.view_owners.insert(next, name.clone());
        self.recent_tabbed = Some(name);
    }

    /// The tab open in a tabbed panel: the one last chosen, else its first.
    pub fn open_tab(&self, panel: &crate::ui::layout::TabbedPanel) -> Option<crate::ui::layout::View> {
        self.tabs.get(&panel.name).copied().filter(|v| panel.tabs.contains(v)).or(panel.tabs.first().copied())
    }
}

#[cfg(test)]
mod snap_tests {
    use super::{Grid, Snap};

    #[test]
    fn grid_steps_finer_and_coarser_within_the_options() {
        let last = Grid::Fixed(1.0);
        assert_eq!(Grid::Fixed(1.0).finer(last), Grid::Fixed(0.5));
        assert_eq!(Grid::Fixed(0.125).finer(last), Grid::Fixed(0.125));
        assert_eq!(Grid::Fixed(1.0).coarser(last), Grid::Fixed(2.0));
        assert_eq!(Grid::Fixed(4.0).coarser(last), Grid::Fixed(4.0));
        assert_eq!(Grid::Off.coarser(Grid::Fixed(0.25)), Grid::Fixed(0.25));
        assert_eq!(Grid::Off.finer(Grid::Auto(1)), Grid::Auto(1), "switching on comes back to the last grid");
    }

    #[test]
    fn an_automatic_grid_follows_the_zoom() {
        assert_eq!(Grid::Auto(0).snap(24.0), Snap::Grid(1.0), "a beat 24 points wide: lines a beat apart");
        assert_eq!(Grid::Auto(0).snap(96.0), Snap::Grid(0.25), "zoomed in 4×, a 16th");
        assert_eq!(Grid::Auto(1).snap(24.0), Snap::Grid(0.5), "denser");
        assert_eq!(Grid::Auto(-1).snap(24.0), Snap::Grid(2.0), "sparser");
        assert_eq!(Grid::Auto(0).snap(1.0), Snap::Grid(4.0), "no coarser than a whole note");
        assert_eq!(Grid::Auto(0).snap(10000.0), Snap::Grid(0.125), "no finer than a 32nd");
        assert_eq!(Grid::Auto(2).finer(Grid::Off), Grid::Auto(2), "at its densest");
        assert_eq!(Grid::Auto(-2).coarser(Grid::Off), Grid::Auto(-2), "at its sparsest");
        assert_eq!(Grid::parse("Auto"), Some(Grid::Auto(0)));
        assert_eq!(Grid::parse("1/8T"), Some(Grid::Fixed(1.0 / 3.0)));
    }
}

#[cfg(test)]
mod panel_tests {
    use super::*;
    use crate::ui::layout::{Dock, Panel, TabbedPanel, View};

    #[test]
    fn a_clip_opened_brings_back_the_editors_hidden_window_and_the_docked_editor_leaves_it() {
        let mut session = Session::default();
        let (editor, detail) = (Panel::View(View::Editor), Panel::Tabs("Detail".into()));
        let at = eframe::egui::pos2(0.0, 0.0);
        session.layouts.current_mut().place(editor.clone(), Dock::Window, at);
        session.layouts.current_mut().hide_unpinned(&[]);
        let hidden = |s: &Session, p: &Panel| s.layouts.current().window(p).unwrap().hidden;
        session.show_view_beside(View::Editor, View::Arranger);
        assert!(hidden(&session, &editor) && session.tabs["Detail"] == View::Editor, "the docked panel has it");
        session.layouts.current_mut().remove(&detail);
        session.show_view_beside(View::Editor, View::Arranger);
        assert!(!hidden(&session, &editor) && session.layouts.asked == [editor.clone()]);
        // Hidden, a window's open tab is no view that shows.
        session.layouts.current_mut().remove(&editor);
        session.layouts.current_mut().place(detail.clone(), Dock::Window, at);
        session.tabs.insert("Detail".into(), View::Devices);
        session.layouts.show_window(&detail, false);
        assert!(!session.view_homes().contains_key(&View::Devices));
        session.show_view(View::Automation);
        assert!(!hidden(&session, &detail) && session.tabs["Detail"] == View::Automation);
        session.toggle_window(&detail);
        assert!(hidden(&session, &detail));
    }

    #[test]
    fn a_collapsed_windows_title_bar_stays_and_it_opens_for_what_is_asked_of_it() {
        let mut session = Session::default();
        let paint = Panel::View(View::Paint);
        session.layouts.current_mut().place(paint.clone(), Dock::Window, eframe::egui::pos2(0.0, 0.0));
        session.layouts.current_mut().remove(&Panel::Tabs("Detail".into()));
        let window = |s: &mut Session| s.layouts.current_mut().window_mut(&paint).unwrap().clone();
        session.layouts.current_mut().window_mut(&paint).unwrap().standing.collapsed = true;
        session.layouts.current_mut().hide_unpinned(&[]);
        assert!(!window(&mut session).hidden && !session.view_homes().contains_key(&View::Paint));
        session.show_view(View::Paint);
        assert!(window(&mut session).open());
    }

    #[test]
    fn a_click_in_a_panel_closes_the_editors_that_arent_pinned_or_collapsed() {
        let mut session = Session::default();
        let [pinned, collapsed, loose] = [Uid(1), Uid(2), Uid(3)];
        for id in [pinned, collapsed, loose] {
            session.open_editor(id, None);
        }
        session.open_editor(loose, Some(4));
        session.stand_editor(pinned, None, Standing { pinned: true, ..Default::default() });
        session.stand_editor(collapsed, None, Standing { collapsed: true, ..Default::default() });
        session.close_unpinned_editors(&Panel::View(View::Devices));
        assert_eq!((session.synth_editors.len(), session.pad_editors.len()), (3, 1), "modulators are mapped from there");
        session.close_unpinned_editors(&Panel::View(View::Arranger));
        assert!(session.synth_editors.iter().eq([&pinned, &collapsed]) && session.pad_editors.is_empty());
        session.close_editor(pinned, None);
        session.open_editor(pinned, None);
        session.open_editor(collapsed, None);
        assert!(session.standing[&(pinned, None)].pinned && !session.standing[&(collapsed, None)].collapsed);
    }

    #[test]
    fn an_animation_clip_brings_up_the_paint_panels_window() {
        use crate::model::ClipKind;
        let mut project = Project::empty();
        let track = project.add_track("Drawing");
        let [notes, drawing] = [ClipKind::Midi, ClipKind::Animation].map(|kind| {
            let clip = project.new_clip(kind, 0.0, 4.0);
            let id = clip.id;
            project.track_mut(track).unwrap().clips.push(clip);
            id
        });
        let mut session = Session::default();
        let (paint, at) = (Panel::View(View::Paint), eframe::egui::pos2(0.0, 0.0));
        let hidden = |s: &Session| s.layouts.current().window(&paint).unwrap().hidden;
        session.layouts.current_mut().place(paint.clone(), Dock::Window, at);
        session.layouts.current_mut().hide_unpinned(&[]);
        session.open_clip(&project, notes, Some(View::Arranger));
        assert!(hidden(&session), "notes aren't painted");
        session.open_clip(&project, drawing, Some(View::Arranger));
        assert!(!hidden(&session) && session.tabs["Detail"] == View::Editor);
        // Docked and in sight, it needs no window.
        session.layouts.current_mut().hide_unpinned(&[]);
        session.tabbed_panels.push(TabbedPanel { name: "Drawing".into(), tabs: vec![View::Paint] });
        session.layouts.current_mut().place(Panel::Tabs("Drawing".into()), Dock::Right, at);
        session.open_clip(&project, drawing, Some(View::Arranger));
        assert!(hidden(&session));
    }

    #[test]
    fn the_panel_clicked_last_shows_a_view_and_next_tab_steps_through_its_tabs() {
        let mut session = Session::default();
        session.tabbed_panels.push(TabbedPanel { name: "Tools".into(), tabs: vec![View::Browser, View::History, View::Devices] });
        session.layouts.current_mut().place(Panel::Tabs("Tools".into()), Dock::Right, eframe::egui::pos2(0.0, 0.0));
        session.show_view(View::Devices);
        assert_eq!(session.view_homes()[&View::Devices], "Tools", "both have it open: the first placed shows it");
        session.view_owners.insert(View::Devices, "Detail".into());
        assert_eq!(session.view_homes()[&View::Devices], "Detail", "until the other is clicked");

        session.recent_tabbed = Some("Tools".into());
        session.next_tab();
        assert_eq!(session.tabs["Tools"], View::Browser, "from the last tab back to the first");
        session.next_tab();
        assert_eq!(session.tabs["Tools"], View::History);
        assert_eq!(session.view_owners[&View::History], "Tools");
    }
}

/// The lane under the note editor: each note's velocity or its pan.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NoteLane {
    Velocity,
    Pan,
}

impl NoteLane {
    pub const ALL: [NoteLane; 2] = [NoteLane::Velocity, NoteLane::Pan];

    pub fn label(self) -> &'static str {
        match self {
            NoteLane::Velocity => "Velocity",
            NoteLane::Pan => "Pan",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            NoteLane::Velocity => "velocity",
            NoteLane::Pan => "pan",
        }
    }

    pub fn of(self, note: &crate::model::Note) -> f32 {
        match self {
            NoteLane::Velocity => note.velocity,
            NoteLane::Pan => note.pan,
        }
    }

    pub fn set(self, note: &mut crate::model::Note, value: f32) {
        match self {
            NoteLane::Velocity => note.velocity = value.clamp(0.0, 1.0),
            NoteLane::Pan => note.pan = value.clamp(-1.0, 1.0),
        }
    }

    /// How much of a drag with the ramp's shortcut goes to a note that is at `place` in its chord, from 0,
    /// the lowest, to 1: a strum gets louder or softer from its first note on, and its notes go apart to
    /// both sides.
    pub fn share(self, place: f32) -> f32 {
        match self {
            NoteLane::Velocity => place,
            NoteLane::Pan => place * 2.0 - 1.0,
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.key() == key)
    }
}
