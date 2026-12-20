//! Where people in a room are: what each one's mouse points at, and their playhead. The others see it
//! while it is so; it is no part of the project, its history or its file.

use serde::{Deserialize, Serialize};

use crate::model::{ParamTarget, Uid};
use crate::ui::layout::View;

/// Something of the project's that shows on screen, however each has scrolled, zoomed and laid out
/// theirs.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum On {
    /// The song's time, above what shows it.
    Ruler,
    /// The song's time under the arranger's last track; `y` is in points from there.
    Below,
    /// A track's row in the arranger.
    Track(Uid),
    /// A track's audio and video clips in the Editor.
    Clips(Uid),
    /// A track's notes in the Editor; `y` is a pitch, its row reaching half a semitone either way.
    Notes(Uid),
    /// How hard a track's notes are played, or where they pan, under them.
    Velocity(Uid),
    /// One of a track's automation lanes, by its place among them.
    Lane(Uid, usize),
    /// A track's name and buttons in the arranger.
    Head(Uid),
    /// A track's strip in the mixer.
    Strip(Uid),
    /// A device's card.
    Device(Uid),
    /// A device's window; in points from its top left.
    Window(Uid),
    /// A parameter of something on a track, wherever it shows.
    Param(Uid, ParamTarget),
    /// The song's picture.
    Picture,
    /// An animation clip's frame, where it is drawn.
    Frame(Uid),
}

/// A place on something.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Spot {
    pub on: On,
    /// A beat of the song on what shows its time; else how much of the width is left of it.
    pub x: f64,
    /// How much of the height is above it, where `on` doesn't say otherwise.
    pub y: f32,
}

impl Spot {
    /// The beat of the song it is at, on what shows the song's time.
    pub fn beat(&self) -> Option<f64> {
        matches!(self.on, On::Ruler | On::Below | On::Track(_) | On::Clips(_) | On::Notes(_) | On::Velocity(_) | On::Lane(..)).then_some(self.x)
    }
}

/// Nobody is farther than this, in beats or in anything else.
const FAR: f64 = 1e9;

/// Where someone is.
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct Cursor {
    /// The view their mouse is in; None while it is in none.
    pub view: Option<View>,
    /// What it points at there, where that is something of the project's.
    pub spot: Option<Spot>,
    /// Their playhead, a beat of the song.
    pub playhead: f64,
    pub playing: bool,
}

impl Cursor {
    /// Whether there is a place it says: what comes from others may be anything.
    pub fn is_somewhere(&self) -> bool {
        let near = |x: f64| x.abs() < FAR;
        near(self.playhead) && self.spot.is_none_or(|s| near(s.x) && near(s.y.into()))
    }
}
