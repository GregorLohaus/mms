//! Animation clips: hand-drawn frames, each a set of brush strokes, held from where it starts in
//! the clip until the next one. Strokes are kept as lines rather than pixels, so they draw sharp at
//! any size and stay small in the project and its history; the GPU draws them (see the compositor).

use std::sync::Arc;

/// A brush stroke. Points are fractions of the frame, across (0 left, 1 right) and down (0 top,
/// 1 bottom), the frame being 16:9; the size is the brush's width in pixels of a 1080-line frame.
#[derive(Clone, PartialEq, Debug)]
pub struct Stroke {
    pub color: [u8; 4],
    pub size: f32,
    pub points: Vec<[f32; 2]>,
}

/// A drawn frame, from `beat` of the clip's content on. Its strokes are shared, so copies of the
/// project share them and a frame drawn once is known again by them.
#[derive(Clone, PartialEq, Debug)]
pub struct Frame {
    pub beat: f64,
    pub strokes: Arc<Vec<Stroke>>,
}

/// Width over height of every animation frame.
pub const FRAME_ASPECT: f32 = 16.0 / 9.0;

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Drawing {
    /// In order of their beats, at most one at a beat.
    pub frames: Vec<Frame>,
}

const SAME: f64 = 1e-6;

impl Drawing {
    /// The frame showing at `beat` of the content: the last to start at or before it.
    pub fn frame_at(&self, beat: f64) -> Option<&Frame> {
        self.frames.iter().rev().find(|f| f.beat <= beat + SAME)
    }

    /// The frame starting at `beat`, if one does.
    pub fn frame(&self, beat: f64) -> Option<&Frame> {
        self.frames.iter().find(|f| (f.beat - beat).abs() < SAME)
    }

    /// The last frame starting before `beat`.
    pub fn before(&self, beat: f64) -> Option<&Frame> {
        self.frames.iter().rev().find(|f| f.beat < beat - SAME)
    }

    /// The first frame starting after `beat`.
    pub fn after(&self, beat: f64) -> Option<&Frame> {
        self.frames.iter().find(|f| f.beat > beat + SAME)
    }

    /// Adds a stroke to the frame starting at `beat`, starting one there if none does.
    pub fn add_stroke(&mut self, beat: f64, stroke: Stroke) {
        match self.frames.iter_mut().find(|f| (f.beat - beat).abs() < SAME) {
            Some(frame) => Arc::make_mut(&mut frame.strokes).push(stroke),
            None => {
                let at = self.frames.partition_point(|f| f.beat < beat);
                self.frames.insert(at, Frame { beat, strokes: Arc::new(vec![stroke]) });
            }
        }
    }

    /// Takes the frame starting at `beat` away.
    pub fn remove_frame(&mut self, beat: f64) {
        self.frames.retain(|f| (f.beat - beat).abs() >= SAME);
    }

    /// Plays the stretch from `a` to `b` backwards: each frame in it starts where its last moment was.
    pub fn reverse(&mut self, a: f64, b: f64) {
        let inside: Vec<usize> = (0..self.frames.len()).filter(|&i| self.frames[i].beat >= a - SAME && self.frames[i].beat < b - SAME).collect();
        let ends: Vec<f64> = inside.iter().map(|&i| self.frames.get(i + 1).map_or(b, |f| f.beat.min(b))).collect();
        for (&i, end) in inside.iter().zip(ends) {
            self.frames[i].beat = a + b - end;
        }
        self.sort();
    }

    pub fn sort(&mut self) {
        self.frames.sort_by(|a, b| a.beat.total_cmp(&b.beat));
    }
}

/// Follows a pointer with some lag, so a shaky hand draws a smooth line: `smoothing` from 0 (none)
/// to 1 (very smooth).
#[derive(Clone, Copy, Debug)]
pub struct Steady {
    at: [f32; 2],
    follow: f32,
}

impl Steady {
    pub fn new(start: [f32; 2], smoothing: f32) -> Self {
        Self { at: start, follow: 1.0 - smoothing.clamp(0.0, 1.0) * 0.92 }
    }

    /// Moves toward where the pointer is and says where the line goes.
    pub fn toward(&mut self, target: [f32; 2]) -> [f32; 2] {
        for (at, to) in self.at.iter_mut().zip(target) {
            *at += (to - *at) * self.follow;
        }
        self.at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(points: &[[f32; 2]]) -> Stroke {
        Stroke { color: [255, 0, 0, 255], size: 108.0, points: points.to_vec() }
    }

    #[test]
    fn frames_hold_until_the_next_and_know_their_neighbours() {
        let mut d = Drawing::default();
        d.add_stroke(2.0, stroke(&[[0.5, 0.5]]));
        d.add_stroke(0.0, stroke(&[[0.5, 0.5]]));
        d.add_stroke(2.0, stroke(&[[0.2, 0.2]]));
        assert_eq!(d.frames.iter().map(|f| (f.beat, f.strokes.len())).collect::<Vec<_>>(), vec![(0.0, 1), (2.0, 2)]);
        assert_eq!(d.frame_at(1.5).unwrap().beat, 0.0, "a frame holds until the next");
        assert_eq!(d.frame_at(2.0).unwrap().beat, 2.0);
        assert!(d.frame(1.0).is_none());
        assert_eq!((d.before(1.0).unwrap().beat, d.after(1.0).unwrap().beat), (0.0, 2.0));
        assert_eq!(d.before(2.0).unwrap().beat, 0.0, "the one before, not the one painted");
        assert!(d.after(2.0).is_none());
        d.remove_frame(0.0);
        assert_eq!(d.frame_at(1.0).map(|f| f.beat), None, "with the first frame gone, nothing shows before the second");
    }

    #[test]
    fn steadying_lags_by_the_smoothing() {
        let mut none = Steady::new([0.0, 0.0], 0.0);
        assert_eq!(none.toward([1.0, 1.0]), [1.0, 1.0]);
        let mut smooth = Steady::new([0.0, 0.0], 1.0);
        let first = smooth.toward([1.0, 0.0])[0];
        assert!(first > 0.0 && first < 0.2, "{first}");
        for _ in 0..100 {
            smooth.toward([1.0, 0.0]);
        }
        assert!((smooth.toward([1.0, 0.0])[0] - 1.0).abs() < 1e-3, "and catches up");
    }
}
