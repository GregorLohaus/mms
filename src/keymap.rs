use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};
use crate::model::note_ops::LayerKind;
use crate::ui::layout::View;

use eframe::egui::{self, Event, InputState, Key, Modifiers};


#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Scope {
    Global,
    Arranger,
    NoteEditor,
    AudioEditor,
    /// The notes sung in an audio clip, in the editor.
    PitchEditor,
    /// The editor's timeline view, whatever clips are in it. Where there are notes, the note
    /// editor's shortcuts work there too.
    Timeline,
    Automation,
    Devices,
    Mixer,
    Paint,
    /// The slices picked in a sliced clip, in the editor.
    Slices,
    /// While the computer keyboard plays notes, the only shortcuts that work.
    KeyboardMidi,
    /// While the computer keyboard launches the Clip Launcher's slots: those keys, before any other
    /// shortcut on them.
    Launcher,
    /// The Clip Launcher's panel.
    Slots,
    /// The Scope panel.
    Waves,
}

impl Scope {
    pub const ALL: [Scope; 15] = [Scope::Global, Scope::Arranger, Scope::NoteEditor, Scope::AudioEditor, Scope::PitchEditor, Scope::Timeline, Scope::Automation, Scope::Devices, Scope::Mixer, Scope::Paint, Scope::Slices, Scope::KeyboardMidi, Scope::Slots, Scope::Waves, Scope::Launcher];

    pub fn label(self) -> &'static str {
        match self {
            Scope::Global => "Global",
            Scope::Arranger => "Arranger",
            Scope::NoteEditor => "Note Editor",
            Scope::AudioEditor => "Audio Editor",
            Scope::PitchEditor => "Pitch Editor",
            Scope::Timeline => "Timeline",
            Scope::Automation => "Automation",
            Scope::Devices => "Devices",
            Scope::Mixer => "Mixer",
            Scope::Paint => "Paint",
            Scope::Slices => "Slices",
            Scope::KeyboardMidi => "Keyboard MIDI",
            Scope::Launcher => "Clip Launcher Keys",
            Scope::Slots => "Clip Launcher",
            Scope::Waves => "Scope",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Action {
    Play,
    /// Plays on from where the playhead is, not the remembered position.
    PlayOn,
    Record,
    Undo,
    Redo,
    SwitchView,
    NextTab,
    ToolSelect,
    ToolTime,
    ToolPen,
    ToolErase,
    ToolSlice,
    ToolBrush,
    Render,
    New,
    Open,
    Save,
    SaveAs,
    Quit,
    KeyboardMidi,
    KeysOctaveDown,
    KeysOctaveUp,
    KeysVelocityDown,
    KeysVelocityUp,
    CloseProject,
    NextProject,
    PreviousProject,
    Hints,
    GridFiner,
    GridCoarser,
    GridToggle,
    ToggleAutomation,
    /// Opens the automation lanes of every track that has some, or closes them all.
    ExpandAutomation,
    ToggleLayers,
    ToggleExpression,
    ClipDelete,
    ClipDuplicate,
    ClipSelectAll,
    ClipDeselect,
    ClipMute,
    Reverse,
    Split,
    Join,
    LoopSelection,
    Group,
    Ungroup,
    Bounce,
    BouncePostFx,
    LinkClips,
    UnlinkClips,
    Copy,
    Cut,
    Paste,
    NoteDelete,
    NoteSelectAll,
    NoteDuplicate,
    NoteDeselect,
    NoteUp,
    NoteDown,
    OctaveUp,
    OctaveDown,
    NoteEarlier,
    NoteLater,
    /// Does to the picked notes what a layer of this kind does, once it is said how.
    EditNotes(LayerKind),
    /// Puts a layer of this kind over them.
    AddLayer(LayerKind),
    NoteFold,
    ExpressionEdit,
    PitchFineUp,
    PitchFineDown,
    PitchCorrect,
    PitchJoin,
    PitchReset,
    RangeCopy,
    RangeCut,
    RangeCutSliced,
    RangePaste,
    RangePasteSliced,
    RangeDuplicateSliced,
    SliceCopy,
    SliceCut,
    SlicePaste,
    SliceDuplicate,
    SliceJoin,
    SliceDelete,
    /// A drag of what plays under a clip or a slice, which stays where it is.
    Slip,
    AddToSelection,
    CopyDrag,
    /// A drag up or down of a clip's body for how loud it is, or its slice under the pointer.
    ClipGain,
    /// A click on a slot of the Clip Launcher that opens its clip in the editor.
    SlotOpen,
    NoteStretch,
    /// Dragging the bars of notes' velocity or pan: more the higher in its chord a note is.
    NoteRamp,
    /// Dragging a note of a chord sideways: strums the chord.
    NoteStrum,
    SliceAll,
    SliceClip,
    SnapBypass,
    Tension,
    Modulate,
    Zoom,
    VerticalZoom,
    Pan,
    /// Shows all there is again after a closer look.
    ShowAll,
    Fine,
    FramePrevious,
    FrameNext,
    DrawnPrevious,
    DrawnNext,
    PaintBrush,
    PaintEraser,
    PaintLine,
    PaintSong,
    DeviceCopy,
    DeviceCut,
    DevicePaste,
    DeviceDelete,
    DeviceSelectAll,
    DeviceDeselect,
    Report,
    ReportArea,
    /// The Clip Launcher's computer keyboard mode on or off.
    LauncherKeys,
    /// Launches the slot of the keys' window: ten to a row, `LAUNCH_KEYS` in all.
    Launch(u8),
    /// Shows or hides the window a panel is in.
    PanelWindow(View),
    /// The same for a tabbed panel, by its place among them.
    TabbedWindow(u8),
}

/// How many tabbed panels have a shortcut for their window.
pub const TABBED_KEYS: usize = 8;

/// How many slots the computer keyboard launches: four rows of ten.
pub const LAUNCH_KEYS: usize = 40;
/// How many slots of a row it reaches.
pub const LAUNCH_COLUMNS: usize = 10;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Binding {
    pub mods: Modifiers,
    pub key: Option<Key>,
}

impl Binding {
    fn key(mods: Modifiers, key: Key) -> Self {
        Self { mods, key: Some(key) }
    }

    fn held(mods: Modifiers) -> Self {
        Self { mods, key: None }
    }

    fn same(&self, other: &Binding) -> bool {
        self.key == other.key && self.mods.matches_exact(other.mods)
    }

    fn encode(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if self.mods.command || self.mods.ctrl {
            parts.push("ctrl");
        }
        if self.mods.shift {
            parts.push("shift");
        }
        if self.mods.alt {
            parts.push("alt");
        }
        if let Some(key) = self.key {
            parts.push(key.name());
        }
        parts.join("+")
    }

    pub fn decode(text: &str) -> Option<Self> {
        let mut mods = Modifiers::NONE;
        let mut key = None;
        for part in text.split('+').filter(|p| !p.is_empty()) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "cmd" | "command" => mods |= Modifiers::COMMAND,
                "shift" => mods |= Modifiers::SHIFT,
                "alt" => mods |= Modifiers::ALT,
                _ => key = Some(Key::from_name(part).or_else(|| Key::from_name(&part.to_ascii_uppercase()))?),
            }
        }
        Some(Self { mods, key })
    }
}

impl Action {
    /// Whether it makes a report on the app.
    fn reports(self) -> bool {
        matches!(self, Self::Report | Self::ReportArea)
    }
}

pub struct Spec {
    pub action: Action,
    pub id: &'static str,
    pub label: &'static str,
    pub scopes: &'static [Scope],
    pub gesture: Option<&'static str>,
    pub defaults: Vec<Binding>,
}

const TIMELINES: &[Scope] = &[Scope::Arranger, Scope::NoteEditor, Scope::AudioEditor, Scope::PitchEditor, Scope::Timeline, Scope::Automation];
/// Where the view goes closer.
const ZOOMED: &[Scope] = &[Scope::Arranger, Scope::NoteEditor, Scope::AudioEditor, Scope::PitchEditor, Scope::Timeline, Scope::Automation, Scope::Waves];
const EDITORS: &[Scope] = &[Scope::Arranger, Scope::NoteEditor, Scope::PitchEditor, Scope::Timeline, Scope::Slices];
/// Where things are picked one by one, Shift adding to them.
const PICKING: &[Scope] = &[Scope::Arranger, Scope::NoteEditor, Scope::PitchEditor, Scope::Timeline, Scope::Slices, Scope::Devices];

pub fn specs() -> &'static [Spec] {
    static SPECS: OnceLock<Vec<Spec>> = OnceLock::new();
    SPECS.get_or_init(|| {
        let none = Modifiers::NONE;
        let ctrl = Modifiers::COMMAND;
        let shift = Modifiers::SHIFT;
        let alt = Modifiers::ALT;
        let ctrl_shift = Modifiers::COMMAND | Modifiers::SHIFT;
        let key = |action, id, label, scopes, defaults: &[(Modifiers, Key)]| Spec {
            action,
            id,
            label,
            scopes,
            gesture: None,
            defaults: defaults.iter().map(|(m, k)| Binding::key(*m, *k)).collect(),
        };
        let gesture = |action, id, label, scopes, gesture, mods| Spec { action, id, label, scopes, gesture: Some(gesture), defaults: vec![Binding::held(mods)] };
        let global: &'static [Scope] = &[Scope::Global];
        let keyboard: &'static [Scope] = &[Scope::KeyboardMidi];
        let arranger: &'static [Scope] = &[Scope::Arranger];
        let notes: &'static [Scope] = &[Scope::NoteEditor];
        let sung: &'static [Scope] = &[Scope::PitchEditor];
        let pitched: &'static [Scope] = &[Scope::NoteEditor, Scope::PitchEditor];
        let clips: &'static [Scope] = &[Scope::Arranger, Scope::AudioEditor];
        let ranges: &'static [Scope] = &[Scope::Arranger, Scope::NoteEditor, Scope::AudioEditor, Scope::Timeline, Scope::Slices];
        let slices: &'static [Scope] = &[Scope::Slices];
        // A time range inside clips, in the editors.
        let editing: &'static [Scope] = &[Scope::NoteEditor, Scope::AudioEditor, Scope::Timeline];
        // The picked notes, or else a time range in the timeline view.
        let timed: &'static [Scope] = &[Scope::NoteEditor, Scope::Timeline];
        // What is heard in a time range made one clip, in the arranger and the editors.
        let joins: &'static [Scope] = &[Scope::Arranger, Scope::NoteEditor, Scope::AudioEditor, Scope::Timeline];
        let paint: &'static [Scope] = &[Scope::Paint];
        let devices: &'static [Scope] = &[Scope::Devices];
        let launcher: &'static [Scope] = &[Scope::Launcher];
        // The keys of the launcher's slots: the row of digits and the three of letters below it.
        let rows: [[Key; LAUNCH_COLUMNS]; 4] = [
            [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9, Key::Num0],
            [Key::Q, Key::W, Key::E, Key::R, Key::T, Key::Y, Key::U, Key::I, Key::O, Key::P],
            [Key::A, Key::S, Key::D, Key::F, Key::G, Key::H, Key::J, Key::K, Key::L, Key::Semicolon],
            [Key::Z, Key::X, Key::C, Key::V, Key::B, Key::N, Key::M, Key::Comma, Key::Period, Key::Slash],
        ];
        let slots = (0..LAUNCH_KEYS).map(|n| {
            let (row, column) = (n / LAUNCH_COLUMNS, n % LAUNCH_COLUMNS);
            let id: &'static str = Box::leak(format!("launcher.slot-{}-{}", row + 1, column + 1).into_boxed_str());
            let label: &'static str = Box::leak(format!("Launch Row {} Col {}", row + 1, column + 1).into_boxed_str());
            key(Action::Launch(n as u8), id, label, launcher, &[(none, rows[row][column])])
        });
        let mut specs = vec![
            key(Action::FramePrevious, "paint.previous", "Previous Frame", paint, &[(none, Key::ArrowLeft)]),
            key(Action::FrameNext, "paint.next", "Next Frame", paint, &[(none, Key::ArrowRight)]),
            key(Action::DrawnPrevious, "paint.previous-drawn", "Previous Drawn Frame", paint, &[(shift, Key::ArrowLeft)]),
            key(Action::DrawnNext, "paint.next-drawn", "Next Drawn Frame", paint, &[(shift, Key::ArrowRight)]),
            key(Action::PaintBrush, "paint.brush", "Brush", paint, &[(none, Key::B)]),
            key(Action::PaintEraser, "paint.eraser", "Eraser", paint, &[(none, Key::E)]),
            key(Action::PaintLine, "paint.line", "Line", paint, &[(none, Key::L)]),
            key(Action::PaintSong, "paint.song", "Show Song", paint, &[(none, Key::S)]),
            key(Action::Play, "play", "Play", global, &[(none, Key::Space)]),
            key(Action::PlayOn, "play-on", "Play On", global, &[(shift, Key::Space)]),
            key(Action::Record, "record", "Record", global, &[(none, Key::R)]),
            key(Action::Undo, "undo", "Undo", global, &[(ctrl, Key::Z)]),
            key(Action::Redo, "redo", "Redo", global, &[(ctrl_shift, Key::Z), (ctrl, Key::Y)]),
            key(Action::SwitchView, "view", "Next Layout", global, &[(none, Key::Tab)]),
            key(Action::NextTab, "tab.next", "Next Tab", global, &[(shift, Key::Tab)]),
            key(Action::ToolSelect, "tool.select", "Select", global, &[(none, Key::Num1)]),
            key(Action::ToolTime, "tool.time", "Time", global, &[(none, Key::Num2)]),
            key(Action::ToolPen, "tool.pen", "Pen", global, &[(none, Key::Num3)]),
            key(Action::ToolErase, "tool.erase", "Erase", global, &[(none, Key::Num4)]),
            key(Action::ToolSlice, "tool.slice", "Slice", global, &[(none, Key::Num5)]),
            key(Action::ToolBrush, "tool.brush", "Brush", global, &[(none, Key::Num6)]),
            key(Action::Save, "save", "Save", global, &[(ctrl, Key::S)]),
            key(Action::SaveAs, "save-as", "Save As", global, &[(ctrl_shift, Key::S)]),
            key(Action::Open, "open", "Open", global, &[(ctrl, Key::O)]),
            key(Action::New, "new", "New", global, &[(ctrl, Key::N)]),
            key(Action::Render, "render", "Render", global, &[(ctrl, Key::R)]),
            key(Action::Report, "report", crate::report::BOX, global, &[(ctrl_shift, Key::R)]),
            key(Action::ReportArea, "report.area", if cfg!(feature = "report") { "Screenshot for Claude" } else { "Screenshot for a Report" }, global, &[(ctrl_shift, Key::A)]),
            key(Action::Quit, "quit", "Quit", global, &[(ctrl, Key::Q)]),
            key(Action::CloseProject, "project.close", "Close Project", global, &[(ctrl, Key::W)]),
            key(Action::KeyboardMidi, "keyboard-midi", "Keyboard MIDI", &[Scope::Global, Scope::KeyboardMidi], &[(ctrl_shift, Key::M)]),
            key(Action::KeysOctaveDown, "keyboard.octave-down", "Octave Down", keyboard, &[(shift, Key::Z)]),
            key(Action::KeysOctaveUp, "keyboard.octave-up", "Octave Up", keyboard, &[(shift, Key::X)]),
            key(Action::KeysVelocityDown, "keyboard.velocity-down", "Velocity Down", keyboard, &[(shift, Key::C)]),
            key(Action::KeysVelocityUp, "keyboard.velocity-up", "Velocity Up", keyboard, &[(shift, Key::V)]),
            key(Action::NextProject, "project.next", "Next Project", global, &[(ctrl_shift, Key::CloseBracket)]),
            key(Action::PreviousProject, "project.previous", "Previous Project", global, &[(ctrl_shift, Key::OpenBracket)]),
            key(Action::Hints, "hints", "Shortcut Hints", global, &[(none, Key::F1)]),
            key(Action::GridFiner, "grid.finer", "Finer Grid", global, &[(ctrl, Key::Num1)]),
            key(Action::GridCoarser, "grid.coarser", "Coarser Grid", global, &[(ctrl, Key::Num2)]),
            key(Action::GridToggle, "grid.toggle", "Snap On/Off", global, &[(ctrl, Key::Num4)]),
            key(Action::ToggleAutomation, "automation.toggle", "Show Automation", global, &[(shift, Key::A)]),
            key(Action::ToggleLayers, "layers.toggle", "Show Note Layers", global, &[(shift, Key::L)]),
            key(Action::ToggleExpression, "expression.toggle", "Show Note Expression", global, &[(shift, Key::S)]),
            key(Action::ClipDelete, "clip.delete", "Delete", clips, &[(none, Key::Delete), (none, Key::Backspace)]),
            key(Action::ClipDuplicate, "clip.duplicate", "Duplicate", clips, &[(ctrl, Key::D)]),
            key(Action::Split, "clip.split", "Split", ranges, &[(ctrl, Key::E)]),
            key(Action::Join, "clip.join", "Join Range", joins, &[(ctrl, Key::J)]),
            key(Action::ClipMute, "clip.mute", "Mute Clip", arranger, &[(none, Key::M)]),
            key(Action::Reverse, "clip.reverse", "Reverse", ranges, &[(shift, Key::R)]),
            key(Action::ClipSelectAll, "clip.select-all", "Select All", arranger, &[(ctrl, Key::A)]),
            key(Action::ClipDeselect, "clip.deselect", "Deselect", arranger, &[(none, Key::Escape)]),
            key(Action::LoopSelection, "clip.loop", "Loop Selection", ranges, &[(ctrl, Key::L)]),
            key(Action::Copy, "clip.copy", "Copy", arranger, &[(ctrl, Key::C)]),
            key(Action::Cut, "clip.cut", "Cut", arranger, &[(ctrl, Key::X)]),
            key(Action::Paste, "clip.paste", "Paste", arranger, &[(ctrl, Key::V)]),
            key(Action::Bounce, "clip.bounce", "Bounce Pre-FX", arranger, &[(ctrl, Key::B)]),
            key(Action::BouncePostFx, "clip.bounce-post-fx", "Bounce Post-FX", arranger, &[(ctrl_shift, Key::B)]),
            key(Action::LinkClips, "clip.link", "Link Identical Clips", arranger, &[(ctrl, Key::K)]),
            key(Action::UnlinkClips, "clip.unlink", "Unlink Clips", arranger, &[(ctrl_shift, Key::K)]),
            key(Action::Group, "track.group", "Group", arranger, &[(ctrl, Key::G)]),
            key(Action::Ungroup, "track.ungroup", "Ungroup", arranger, &[(ctrl_shift, Key::G)]),
            key(Action::ExpandAutomation, "automation.expand-all", "Expand All Automation", arranger, &[(none, Key::A)]),
            key(Action::NoteDelete, "note.delete", "Delete", timed, &[(none, Key::Delete), (none, Key::Backspace)]),
            key(Action::NoteDuplicate, "note.duplicate", "Duplicate", timed, &[(ctrl, Key::D)]),
            key(Action::NoteUp, "note.up", "Up", pitched, &[(none, Key::ArrowUp)]),
            key(Action::NoteDown, "note.down", "Down", pitched, &[(none, Key::ArrowDown)]),
            key(Action::OctaveUp, "note.octave-up", "Octave Up", pitched, &[(shift, Key::ArrowUp)]),
            key(Action::OctaveDown, "note.octave-down", "Octave Down", pitched, &[(shift, Key::ArrowDown)]),
            key(Action::PitchFineUp, "pitch.fine-up", "Up 10 Cents", sung, &[(alt, Key::ArrowUp)]),
            key(Action::PitchFineDown, "pitch.fine-down", "Down 10 Cents", sung, &[(alt, Key::ArrowDown)]),
            key(Action::PitchCorrect, "pitch.correct", "Correct Pitch", sung, &[(none, Key::Q)]),
            key(Action::PitchJoin, "pitch.join", "Join Notes", sung, &[(ctrl, Key::J)]),
            key(Action::PitchReset, "pitch.reset", "Reset Notes", sung, &[(none, Key::Delete), (none, Key::Backspace)]),
            key(Action::NoteEarlier, "note.earlier", "Earlier", notes, &[(none, Key::ArrowLeft)]),
            key(Action::NoteLater, "note.later", "Later", notes, &[(none, Key::ArrowRight)]),
            key(Action::EditNotes(LayerKind::Quantize), "note.quantize", "Quantize", notes, &[(none, Key::Q)]),
            key(Action::EditNotes(LayerKind::Arpeggiate), "note.arpeggiate", "Arpeggiate", notes, &[(none, Key::A)]),
            key(Action::EditNotes(LayerKind::Legato), "note.legato", "Legato", notes, &[(none, Key::L)]),
            key(Action::EditNotes(LayerKind::Slide), "note.slide", "Slide", notes, &[(none, Key::S)]),
            key(Action::EditNotes(LayerKind::Strum), "note.strum", "Strum", notes, &[(none, Key::T)]),
            key(Action::EditNotes(LayerKind::Humanize), "note.humanize", "Humanize", notes, &[(none, Key::H)]),
            key(Action::EditNotes(LayerKind::Slice), "note.slice", "Slice Notes", notes, &[(none, Key::C)]),
            key(Action::NoteFold, "note.fold", "Fold", notes, &[(none, Key::F)]),
            key(Action::ExpressionEdit, "note.expression-edit", "Edit Note Expression", notes, &[(none, Key::E)]),
            key(Action::RangeCopy, "time.copy", "Copy", editing, &[(ctrl, Key::C)]),
            key(Action::RangeCut, "time.cut", "Cut", editing, &[(ctrl, Key::X)]),
            key(Action::RangeCutSliced, "time.cut-sliced", "Cut Sliced", editing, &[(ctrl_shift, Key::X)]),
            key(Action::RangePaste, "time.paste", "Paste", editing, &[(ctrl, Key::V)]),
            key(Action::RangePasteSliced, "time.paste-sliced", "Paste Sliced", editing, &[(ctrl_shift, Key::V)]),
            key(Action::RangeDuplicateSliced, "time.duplicate-sliced", "Duplicate Sliced", editing, &[(ctrl_shift, Key::D)]),
            key(Action::NoteSelectAll, "note.select-all", "Select All", pitched, &[(ctrl, Key::A)]),
            key(Action::NoteDeselect, "note.deselect", "Deselect", pitched, &[(none, Key::Escape)]),
            key(Action::SliceCopy, "slice.copy", "Copy", slices, &[(ctrl, Key::C)]),
            key(Action::SliceCut, "slice.cut", "Cut", slices, &[(ctrl, Key::X)]),
            key(Action::SlicePaste, "slice.paste", "Paste", slices, &[(ctrl, Key::V)]),
            key(Action::SliceDuplicate, "slice.duplicate", "Duplicate", slices, &[(ctrl, Key::D)]),
            key(Action::SliceJoin, "slice.join", "Join Slices", slices, &[(ctrl, Key::J)]),
            key(Action::SliceDelete, "slice.delete", "Delete", slices, &[(none, Key::Delete), (none, Key::Backspace)]),
            key(Action::DeviceCopy, "device.copy", "Copy", devices, &[(ctrl, Key::C)]),
            key(Action::DeviceCut, "device.cut", "Cut", devices, &[(ctrl, Key::X)]),
            key(Action::DevicePaste, "device.paste", "Paste", devices, &[(ctrl, Key::V)]),
            key(Action::DeviceDelete, "device.delete", "Delete", devices, &[(none, Key::Delete), (none, Key::Backspace)]),
            key(Action::DeviceSelectAll, "device.select-all", "Select All", devices, &[(ctrl, Key::A)]),
            key(Action::DeviceDeselect, "device.deselect", "Deselect", devices, &[(none, Key::Escape)]),
            // Shift as other drags' variants are; Option frees it from the grid, as it does them.
            gesture(Action::Slip, "slip", "Change Part", &[Scope::Arranger, Scope::AudioEditor, Scope::Timeline, Scope::Slices], "Drag", shift),
            gesture(Action::AddToSelection, "add-to-selection", "Add to Selection", PICKING, "Click", shift),
            gesture(Action::CopyDrag, "copy-drag", "Copy", &[Scope::Arranger, Scope::NoteEditor, Scope::Timeline, Scope::Slices, Scope::Slots], "Drag", ctrl),
            gesture(Action::ClipGain, "clip.gain", "Clip or Slice Gain", &[Scope::Arranger, Scope::AudioEditor, Scope::Timeline, Scope::Slices], "Drag Up/Down", ctrl_shift),
            gesture(Action::SlotOpen, "launcher.open", "Open in Editor", &[Scope::Slots], "Click", shift),
            gesture(Action::NoteStretch, "note.stretch", "Stretch Notes", notes, "Drag End", shift),
            gesture(Action::NoteRamp, "note.ramp", "Ramp Over the Chord", notes, "Drag Velocity or Pan", shift),
            gesture(Action::NoteStrum, "note.strum-drag", "Strum the Chord", notes, "Drag Note", ctrl_shift),
            gesture(Action::SliceAll, "slice-all", "Slice All Tracks", &[Scope::Arranger, Scope::AudioEditor, Scope::Timeline], "Click", shift),
            gesture(Action::SliceClip, "slice-clip", "Slice Only the Clip", notes, "Click", shift),
            gesture(Action::SnapBypass, "snap-bypass", "Free (No Snap)", TIMELINES, "Drag", alt),
            gesture(Action::Tension, "tension", "Curve Tension", &[Scope::Arranger, Scope::Automation], "Drag Segment", alt),
            gesture(Action::Zoom, "zoom", "Zoom", ZOOMED, "Scroll", ctrl),
            gesture(Action::VerticalZoom, "vertical-zoom", "Track Height", EDITORS, "Scroll", alt),
            gesture(Action::Pan, "pan", "Pan View", &[Scope::Arranger, Scope::NoteEditor, Scope::AudioEditor, Scope::PitchEditor, Scope::Timeline, Scope::Waves], "Middle-Drag", none),
            gesture(Action::ShowAll, "show-all", "Show All", &[Scope::Waves], "Double-Click", none),
            gesture(Action::Fine, "fine", "Fine Adjust", &[Scope::Devices, Scope::Mixer], "Drag", shift),
            gesture(Action::Modulate, "modulate", "Modulation Amount", &[Scope::Devices], "Drag", alt),
            key(Action::LauncherKeys, "launcher.keys", "Clip Launcher Keys", &[Scope::Global, Scope::Launcher, Scope::Slots], &[(ctrl_shift, Key::L)]),
        ];
        specs.extend(slots);
        // Nor have layers: the keys do it to the notes at once.
        specs.extend(LayerKind::ALL.into_iter().map(|kind| {
            let id: &'static str = Box::leak(format!("note.{}-layer", kind.key()).into_boxed_str());
            key(Action::AddLayer(kind), id, Box::leak(format!("{} Layer", kind.label()).into_boxed_str()), notes, &[])
        }));
        // None has keys until the user gives it some.
        let window = |action, id: String, name: String| key(action, Box::leak(id.into_boxed_str()), Box::leak(format!("{name} Window").into_boxed_str()), &[Scope::Global], &[]);
        specs.extend(View::ALL.into_iter().map(|v| window(Action::PanelWindow(v), format!("window.{}", v.key()), v.label().into())));
        specs.extend((0..TABBED_KEYS).map(|n| window(Action::TabbedWindow(n as u8), format!("window.tabbed-{}", n + 1), format!("Tabs {}", n + 1))));
        specs
    })
}

pub fn spec(action: Action) -> &'static Spec {
    specs().iter().find(|s| s.action == action).expect("every action has a spec")
}

/// Which keys are for something that is open, and so no shortcuts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Taken {
    Nothing,
    /// Escape, which leaves it: a field typed in, or a menu or a panel of settings that is open.
    Escape,
    /// All of them: a question has to be answered first. Only a report on it can be made.
    All,
    /// Those without Command or Ctrl, and Escape: a drop-down's list is open, and they go through
    /// it (arrows, letters typed to find a choice, Enter).
    List,
}

impl Taken {
    /// Whether a press of `key` with `modifiers` can be a shortcut while this is taken.
    fn lets(self, key: Key, modifiers: Modifiers) -> bool {
        match self {
            Taken::Nothing => true,
            Taken::Escape | Taken::All => key != Key::Escape,
            Taken::List => key != Key::Escape && (modifiers.command || modifiers.ctrl),
        }
    }
}

pub struct Keymap {
    bindings: HashMap<Action, Vec<Binding>>,
    hints: bool,
    capture: Option<Action>,
    seen: Modifiers,
    taken: Taken,
}

fn state() -> MutexGuard<'static, Keymap> {
    static STATE: OnceLock<Mutex<Keymap>> = OnceLock::new();
    STATE
        .get_or_init(|| Mutex::new(Keymap { bindings: HashMap::new(), hints: true, capture: None, seen: Modifiers::NONE, taken: Taken::Nothing }))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Reads the shortcuts changed from the defaults (`[keys]` in the configuration: an action's id
/// and its key combinations) and whether hint bars show.
pub fn load() {
    let config = crate::config::read();
    let mut s = state();
    s.hints = crate::config::settings().shortcut_hints;
    let Some(keys) = config.get("keys").and_then(|v| v.as_table()) else { return };
    for (id, combos) in keys {
        let Some(spec) = specs().iter().find(|s| s.id == id) else { continue };
        let list: Vec<Binding> = combos.as_array().into_iter().flatten().filter_map(|c| c.as_str()).filter_map(Binding::decode).collect();
        s.bindings.insert(spec.action, list);
    }
}

fn save(s: &Keymap) {
    let changed: toml::Table = specs()
        .iter()
        .filter_map(|spec| s.bindings.get(&spec.action).filter(|b| **b != spec.defaults).map(|b| (spec, b)))
        .map(|(spec, list)| (spec.id.to_string(), toml::Value::Array(list.iter().map(|b| toml::Value::String(b.encode())).collect())))
        .collect();
    crate::config::write(|config| {
        match changed.is_empty() {
            true => config.remove("keys"),
            false => config.insert("keys".into(), toml::Value::Table(changed)),
        };
    });
    let hints = s.hints;
    crate::config::edit_settings(|c| c.shortcut_hints = hints);
}

fn current(s: &Keymap, action: Action) -> Vec<Binding> {
    s.bindings.get(&action).cloned().unwrap_or_else(|| spec(action).defaults.clone())
}

pub fn bindings(action: Action) -> Vec<Binding> {
    current(&state(), action)
}

pub fn hints() -> bool {
    state().hints
}

pub fn set_hints(on: bool) {
    let mut s = state();
    s.hints = on;
    save(&s);
}

pub fn capturing() -> Option<Action> {
    state().capture
}

pub fn begin_capture(action: Action) {
    let mut s = state();
    s.capture = Some(action);
    s.seen = Modifiers::NONE;
}

pub fn cancel_capture() {
    state().capture = None;
}

fn conflicts(a: &Spec, b: &Spec) -> bool {
    // The launcher's keys go before every other shortcut while they launch, and are no shortcuts
    // otherwise: they share keys with none.
    let launches = |s: &Spec| s.scopes == [Scope::Launcher];
    a.action != b.action
        && launches(a) == launches(b)
        && a.gesture.is_none()
        && b.gesture.is_none()
        && (a.scopes.contains(&Scope::Global) || b.scopes.contains(&Scope::Global) || a.scopes.iter().any(|s| b.scopes.contains(s)))
}

/// Gives `action` the keys, taking them from what has them where both would hear them.
fn assign_in(s: &mut Keymap, action: Action, binding: Binding) {
    let mine = spec(action);
    for other in specs().iter().filter(|o| conflicts(mine, o)) {
        let list = current(s, other.action);
        if list.iter().any(|b| b.same(&binding)) {
            s.bindings.insert(other.action, list.into_iter().filter(|b| !b.same(&binding)).collect());
        }
    }
    s.bindings.insert(action, vec![binding]);
    s.capture = None;
}

pub fn assign(action: Action, binding: Binding) {
    let mut s = state();
    assign_in(&mut s, action, binding);
    save(&s);
}

/// Leaves `action` without keys.
pub fn unassign(action: Action) {
    let mut s = state();
    s.bindings.insert(action, Vec::new());
    save(&s);
}

pub fn reset(action: Option<Action>) {
    let mut s = state();
    match action {
        Some(a) => {
            s.bindings.remove(&a);
        }
        None => s.bindings.clear(),
    }
    save(&s);
}

/// Moves the shortcuts of the tabbed panels after the `index`th up to where they are now that it is gone.
pub fn tabbed_removed(index: usize) {
    let mut s = state();
    if s.bindings.keys().any(|a| matches!(a, Action::TabbedWindow(n) if *n as usize >= index)) {
        for n in index..TABBED_KEYS {
            let next = s.bindings.remove(&Action::TabbedWindow(n as u8 + 1));
            match next {
                Some(keys) => s.bindings.insert(Action::TabbedWindow(n as u8), keys),
                None => s.bindings.remove(&Action::TabbedWindow(n as u8)),
            };
        }
        save(&s);
    }
}

/// Says, before each frame, which keys are no shortcuts in it.
pub fn set_taken(taken: Taken) {
    state().taken = taken;
}

/// Whether the shortcuts of `action` are listened to now.
fn heard(s: &Keymap, action: Action) -> bool {
    s.capture.is_none() && (s.taken != Taken::All || action.reports())
}

pub fn pressed(i: &mut InputState, action: Action) -> bool {
    let s = state();
    if !heard(&s, action) {
        return false;
    }
    let (list, taken) = (current(&s, action), s.taken);
    drop(s);
    match press_of(&i.events, i.modifiers, &list, taken) {
        Some(index) => {
            i.events.remove(index);
            crate::report::note(format!("  shortcut {} ({})", spec(action).label, spec(action).id));
            true
        }
        None => false,
    }
}

/// Which of `events` presses one of `bindings`, of the keys that are shortcuts while `taken` is.
fn press_of(events: &[Event], held: Modifiers, bindings: &[Binding], taken: Taken) -> Option<usize> {
    let presses = |key, modifiers: Modifiers| bindings.iter().any(|b| b.key == Some(key) && modifiers.matches_exact(b.mods));
    events.iter().position(|e| key_press(e, held).is_some_and(|(key, modifiers)| taken.lets(key, modifiers) && presses(key, modifiers)))
}

fn key_press(e: &Event, held: Modifiers) -> Option<(Key, Modifiers)> {
    let command = if held.command { held } else { held | Modifiers::COMMAND };
    match e {
        Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)),
        Event::Copy => Some((Key::C, command)),
        Event::Cut => Some((Key::X, command)),
        Event::Paste(_) => Some((Key::V, command)),
        _ => None,
    }
}

/// Cmd+V (and Cmd+Shift+V) pastes what mms copied whatever the system clipboard holds. egui-winit
/// makes a paste of it only when the clipboard holds text; otherwise it drops the press, and egui
/// hears nothing but V let go. Only a paste is dropped so, so a V let go of with neither its press
/// nor a paste before it was one: it pastes there.
#[derive(Default)]
pub struct PasteKey {
    pressed: bool,
    pasted: bool,
}

impl PasteKey {
    /// Puts back the pastes dropped from `events`, the input of one frame, in the order of the rest.
    pub fn restore(&mut self, events: &mut Vec<Event>) {
        let mut dropped = Vec::new();
        for (i, e) in events.iter().enumerate() {
            match e {
                Event::Paste(_) => self.pasted = true,
                Event::Key { key: Key::V, pressed: true, .. } => self.pressed = true,
                Event::Key { key: Key::V, pressed: false, .. } => {
                    if !self.pressed && !self.pasted {
                        dropped.push(i);
                    }
                    (self.pressed, self.pasted) = (false, false);
                }
                _ => {}
            }
        }
        for i in dropped.into_iter().rev() {
            events.insert(i, Event::Paste(String::new()));
        }
    }
}

pub fn held(mods: Modifiers, action: Action) -> bool {
    current(&state(), action).iter().any(|b| (!b.mods.alt || mods.alt) && (!b.mods.shift || mods.shift) && (!(b.mods.command || b.mods.ctrl) || mods.command || mods.ctrl))
}

pub fn active(ui: &egui::Ui, action: Action) -> bool {
    let mods = ui.input(|i| i.modifiers);
    held(mods, action)
}

/// Which of `gestures` the keys held make: of those that are held, the one with the most, so that one
/// whose keys are among another's isn't taken for it.
pub fn gesture_held(ui: &egui::Ui, gestures: &[Action]) -> Option<Action> {
    let count = |a: &Action| {
        let m = modifiers(*a);
        m.alt as u8 + m.shift as u8 + (m.command || m.ctrl) as u8
    };
    gestures.iter().filter(|a| active(ui, **a)).max_by_key(|a| count(a)).copied()
}

pub fn modifiers(action: Action) -> Modifiers {
    current(&state(), action).first().map_or(Modifiers::NONE, |b| b.mods)
}

fn key_text(key: Key) -> &'static str {
    match key {
        Key::Escape => "Esc",
        Key::Delete => "Del",
        Key::Backspace => "Backspace",
        Key::ArrowUp => "↑",
        Key::ArrowDown => "↓",
        Key::ArrowLeft => "←",
        Key::ArrowRight => "→",
        other => other.symbol_or_name(),
    }
}

/// An action's name with its first shortcut, for hover text: "Brush (B)".
pub fn hint(action: Action) -> String {
    let spec = spec(action);
    match bindings(action).first() {
        Some(binding) => format!("{} ({})", spec.label, describe(binding, spec.gesture)),
        None => spec.label.to_string(),
    }
}

pub fn describe(binding: &Binding, gesture: Option<&str>) -> String {
    // Bindings use egui's COMMAND, which is the ⌘ key on macOS and Ctrl elsewhere.
    let mac = cfg!(target_os = "macos");
    let mut parts: Vec<&str> = Vec::new();
    if binding.mods.command || binding.mods.ctrl {
        parts.push(if mac && binding.mods.command { "Cmd" } else { "Ctrl" });
    }
    if binding.mods.shift {
        parts.push("Shift");
    }
    if binding.mods.alt {
        parts.push(if mac { "Option" } else { "Alt" });
    }
    if let Some(key) = binding.key {
        parts.push(key_text(key));
    }
    if let Some(g) = gesture {
        parts.push(g);
    }
    parts.join("+")
}

pub fn text(action: Action) -> String {
    let spec = spec(action);
    match bindings(action).first() {
        Some(b) => describe(b, spec.gesture),
        None => String::new(),
    }
}

pub fn label(action: Action) -> String {
    let shortcut = text(action);
    if shortcut.is_empty() { spec(action).label.to_string() } else { format!("{} ({shortcut})", spec(action).label) }
}

pub fn process_capture(ctx: &egui::Context) {
    let Some(action) = capturing() else { return };
    let gesture = spec(action).gesture.is_some();
    enum Outcome {
        Wait,
        Cancel,
        Assign(Binding),
    }
    let outcome = ctx.input_mut(|i| {
        let mut outcome = Outcome::Wait;
        let held = i.modifiers;
        if let Some((key, modifiers)) = i.events.iter().find_map(|e| key_press(e, held)) {
            outcome = match (key, gesture) {
                (Key::Escape, _) => Outcome::Cancel,
                (Key::Backspace | Key::Delete, true) => Outcome::Assign(Binding::held(Modifiers::NONE)),
                (_, true) => Outcome::Wait,
                (k, false) => Outcome::Assign(Binding::key(modifiers, k)),
            };
        }
        i.events.retain(|e| !matches!(e, Event::Key { .. } | Event::Text(_) | Event::Copy | Event::Cut | Event::Paste(_)));
        if matches!(outcome, Outcome::Wait) {
            if gesture {
                let mut s = state();
                let m = i.modifiers;
                if m.any() {
                    s.seen |= m;
                } else if s.seen.any() {
                    outcome = Outcome::Assign(Binding::held(s.seen));
                }
            }
            if i.pointer.any_pressed() {
                outcome = Outcome::Cancel;
            }
        }
        outcome
    });
    match outcome {
        Outcome::Wait => ctx.request_repaint(),
        Outcome::Cancel => cancel_capture(),
        Outcome::Assign(binding) => assign(action, binding),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(pressed: bool, modifiers: Modifiers) -> Event {
        Event::Key { key: Key::V, physical_key: None, pressed, repeat: false, modifiers }
    }

    /// Cmd+V with no text on the clipboard reaches egui as V let go alone: a paste, wherever the
    /// clipboard's text would have made one; V typed, or pasted with text there, is left as it is.
    #[test]
    fn a_paste_dropped_for_want_of_text_is_put_back() {
        let mut keys = PasteKey::default();
        let mut dropped = vec![v(false, Modifiers::COMMAND)];
        keys.restore(&mut dropped);
        assert!(matches!(dropped[..], [Event::Paste(_), Event::Key { pressed: false, .. }]));
        // Pressed in one frame and let go in another, with text there.
        let mut down = vec![Event::Paste("text".into())];
        let mut up = vec![v(false, Modifiers::COMMAND | Modifiers::SHIFT)];
        keys.restore(&mut down);
        keys.restore(&mut up);
        assert_eq!(down.len() + up.len(), 2);
        let mut typed = vec![v(true, Modifiers::NONE), Event::Text("v".into()), v(false, Modifiers::NONE)];
        keys.restore(&mut typed);
        assert_eq!(typed.len(), 3);
        // Dropped again after all that: it pastes again.
        let mut again = vec![v(false, Modifiers::COMMAND)];
        keys.restore(&mut again);
        assert!(matches!(again[0], Event::Paste(_)));
        // What the Cmd+V paste turns into: Paste, or Paste Sliced with Shift held.
        assert_eq!(key_press(&again[0], Modifiers::COMMAND | Modifiers::SHIFT), Some((Key::V, Modifiers::COMMAND | Modifiers::SHIFT)));
    }

    fn keymap(taken: Taken) -> Keymap {
        Keymap { bindings: HashMap::new(), hints: true, capture: None, seen: Modifiers::NONE, taken }
    }

    #[test]
    fn a_question_takes_every_shortcut_but_those_of_a_report_on_it() {
        let heard = |taken| specs().iter().filter(|s| heard(&keymap(taken), s.action)).map(|s| s.id).collect::<Vec<_>>();
        assert_eq!(heard(Taken::All), ["report", "report.area"]);
        assert_eq!((heard(Taken::Nothing).len(), heard(Taken::Escape).len()), (specs().len(), specs().len()));
    }

    #[test]
    fn escape_is_no_shortcut_while_it_leaves_something() {
        let press = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let events = [press(Key::Escape), press(Key::M)];
        let of = |key, taken| press_of(&events, Modifiers::NONE, &[Binding::key(Modifiers::NONE, key)], taken);
        assert_eq!((of(Key::Escape, Taken::Nothing), of(Key::M, Taken::Nothing)), (Some(0), Some(1)));
        assert_eq!((of(Key::Escape, Taken::Escape), of(Key::M, Taken::Escape)), (None, Some(1)));
    }

    #[test]
    fn an_open_list_takes_the_keys_without_command() {
        let press = |key, modifiers| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
        let events = [press(Key::ArrowDown, Modifiers::NONE), press(Key::Space, Modifiers::NONE), press(Key::A, Modifiers::SHIFT), press(Key::Z, Modifiers::COMMAND)];
        let of = |key, mods| press_of(&events, Modifiers::NONE, &[Binding::key(mods, key)], Taken::List);
        assert_eq!((of(Key::ArrowDown, Modifiers::NONE), of(Key::Space, Modifiers::NONE), of(Key::A, Modifiers::SHIFT)), (None, None, None));
        assert_eq!(of(Key::Z, Modifiers::COMMAND), Some(3));
    }

    #[test]
    fn ids_are_unique_and_every_action_but_windows_and_layers_has_a_default() {
        let mut ids: Vec<&str> = specs().iter().map(|s| s.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), specs().len());
        assert!(specs().iter().all(|s| s.defaults.is_empty() == matches!(s.action, Action::PanelWindow(_) | Action::TabbedWindow(_) | Action::AddLayer(_))));
    }

    #[test]
    fn defaults_do_not_collide() {
        for a in specs() {
            for b in specs().iter().filter(|b| conflicts(a, b)) {
                for x in &a.defaults {
                    assert!(!b.defaults.iter().any(|y| y.same(x)), "{} and {} share {}", a.id, b.id, x.encode());
                }
            }
        }
    }

    #[test]
    fn taking_a_used_shortcut_leaves_what_had_it_without() {
        let mut s = keymap(Taken::Nothing);
        let key = |mods, key| Binding::key(mods, key);
        assign_in(&mut s, Action::Record, key(Modifiers::NONE, Key::Space));
        assert_eq!(current(&s, Action::Record), [key(Modifiers::NONE, Key::Space)]);
        assert!(current(&s, Action::Play).is_empty());
        // What is never heard where it is keeps its own.
        assign_in(&mut s, Action::EditNotes(LayerKind::Slice), key(Modifiers::NONE, Key::M));
        assert_eq!(current(&s, Action::ClipMute), [key(Modifiers::NONE, Key::M)]);
        // One of two is taken, the other stays.
        assign_in(&mut s, Action::Undo, key(Modifiers::COMMAND, Key::Y));
        assert_eq!(current(&s, Action::Redo), [key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)]);
        assign_in(&mut s, Action::AddLayer(LayerKind::Quantize), key(Modifiers::NONE, Key::Q));
        assert!(current(&s, Action::EditNotes(LayerKind::Quantize)).is_empty());
    }

    #[test]
    fn bindings_encode_and_decode() {
        for spec in specs() {
            for b in &spec.defaults {
                let back = Binding::decode(&b.encode()).unwrap();
                assert!(back.same(b), "{}", b.encode());
            }
        }
    }
}
