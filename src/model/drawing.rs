//! Animation clips: hand-drawn frames, each a set of brush strokes, held from where it starts in
//! the clip until the next one. Strokes are kept as lines rather than pixels, so they draw sharp at
//! any size and stay small in the project and its history; the GPU draws them (see the compositor).

use std::sync::Arc;

use super::clip::{WarpMarker, add_warp_marker, warp_beat, warp_source};

/// A brush stroke. Points are fractions of the frame, across (0 left, 1 right) and down (0 top,
/// 1 bottom), the frame being 16:9; the size is the brush's width in pixels of a 1080-line frame
/// at its fullest. `taper` (0 to 1) is how far from each end it thins toward a point, as a share
/// of its half length; an `erase` stroke takes away what the frame has under it instead.
#[derive(Clone, PartialEq, Debug)]
pub struct Stroke {
    pub color: [u8; 4],
    pub size: f32,
    pub points: Vec<[f32; 2]>,
    pub taper: f32,
    pub erase: bool,
}

impl Stroke {
    /// A stroke that neither thins nor erases.
    pub fn plain(color: [u8; 4], size: f32, points: Vec<[f32; 2]>) -> Self {
        Self { color, size, points, taper: 0.0, erase: false }
    }

    /// Its width at each point, in the units of `points` (with `scale` converting its size), along
    /// a stroke `aspect` wide for each unit high: thinning toward both ends by its taper, never below
    /// a sixth of its width, so its tips stay visible.
    pub fn widths(&self, points: &[[f32; 2]], scale: f32) -> Vec<f32> {
        let full = self.size * scale;
        let mut along = vec![0f32; points.len()];
        for i in 1..points.len() {
            let (a, b) = (points[i - 1], points[i]);
            along[i] = along[i - 1] + (b[0] - a[0]).hypot(b[1] - a[1]);
        }
        let total = along.last().copied().unwrap_or(0.0);
        let reach = self.taper.clamp(0.0, 1.0) * total * 0.5;
        along
            .iter()
            .map(|&s| {
                if reach <= 1e-6 {
                    return full;
                }
                let k = (s.min(total - s) / reach).clamp(0.0, 1.0);
                full * (1.0 / 6.0 + 5.0 / 6.0 * (k * std::f32::consts::FRAC_PI_2).sin())
            })
            .collect()
    }
}

/// A drawn frame, from `beat` of the drawing on: of the clip's content too, unless it is warped. Its strokes are shared, so copies of the
/// project share them and a frame drawn once is known again by them. A `tween` frame turns into
/// the next one on its way there rather than holding until it.
#[derive(Clone, PartialEq, Debug)]
pub struct Frame {
    pub beat: f64,
    pub strokes: Arc<Vec<Stroke>>,
    pub tween: bool,
}

/// Width over height of every animation frame.
pub const FRAME_ASPECT: f32 = 16.0 / 9.0;

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Drawing {
    /// In order of their beats, at most one at a beat.
    pub frames: Vec<Frame>,
    /// Warp markers, from beats of the clip's content (`beat`) to beats of the drawing (`source`):
    /// with two or more the frames come sooner or later, as a warped file's moments do.
    pub markers: Vec<WarpMarker>,
    /// Cuts through the clip's content, played before the warp (see `super::Slices`).
    pub slices: super::Slices,
}

const SAME: f64 = 1e-6;

impl Drawing {
    pub fn warped(&self) -> bool {
        self.markers.len() >= 2
    }

    /// The beat of the drawing at `beat` of the original clip's content (before its slices):
    /// through its warp.
    pub fn unsliced_time(&self, beat: f64) -> f64 {
        if self.warped() { warp_source(&self.markers, beat, 1.0) } else { beat }
    }

    /// The beat of the clip's content, before its slices, where `time` of the drawing shows.
    pub fn beat_of(&self, time: f64) -> f64 {
        if self.warped() { warp_beat(&self.markers, time, 1.0) } else { time }
    }

    /// What shows at `beat` of the clip's content.
    pub fn shown(&self, beat: f64) -> Option<Arc<Vec<Stroke>>> {
        match &self.slices.voices(beat)[..] {
            [] => None,
            [only] => self.strokes_at(self.unsliced_time(only.source)),
            // A crossfade: both frames, each as strong as its share.
            [out, into, ..] => {
                let strokes = |v: &super::Voice| self.strokes_at(self.unsliced_time(v.source)).map(|s| s.iter().map(|x| faded(x, v.weight)).collect::<Vec<_>>()).unwrap_or_default();
                Some(Arc::new(strokes(out).into_iter().chain(strokes(into)).collect()))
            }
        }
    }

    /// Where its frames show from `a` to `b` of the content, through its slices and warp: the beat
    /// each change comes at and the frame then (see `Slices::frames`).
    pub fn changes(&self, a: f64, b: f64) -> Vec<(f64, Option<usize>)> {
        let starts: Vec<f64> = self.frames.iter().map(|f| self.beat_of(f.beat)).collect();
        self.slices.frames(&starts, a, b)
    }

    /// Starts warping the clip, as it plays now, from its start to `end`.
    pub fn enable_warp(&mut self, end: f64) {
        if !self.warped() {
            let end = end.max(1e-3);
            self.markers = vec![WarpMarker { id: 1, beat: 0.0, source: 0.0 }, WarpMarker { id: 2, beat: end, source: end }];
        }
    }

    /// A marker at `beat` of the content before its slices, holding the moment of the drawing there.
    pub fn add_marker(&mut self, beat: f64) -> Option<u32> {
        let source = self.unsliced_time(beat);
        add_warp_marker(&mut self.markers, beat, source)
    }

    /// What shows at `beat` of the drawing (see `shown` for a beat of the content): the frame there,    /// or on the way from a tweened frame to
    /// the next, its strokes turning into the next's (paired in the order they were drawn, any
    /// without a partner fading out or in).
    pub fn strokes_at(&self, beat: f64) -> Option<Arc<Vec<Stroke>>> {
        let i = self.frames.iter().rposition(|f| f.beat <= beat + SAME)?;
        let from = &self.frames[i];
        let Some(to) = self.frames.get(i + 1).filter(|_| from.tween) else { return Some(from.strokes.clone()) };
        let t = ((beat - from.beat) / (to.beat - from.beat)).clamp(0.0, 1.0) as f32;
        if t <= 0.0 {
            return Some(from.strokes.clone());
        }
        let n = from.strokes.len().max(to.strokes.len());
        Some(Arc::new(
            (0..n)
                .map(|k| match (from.strokes.get(k), to.strokes.get(k)) {
                    (Some(a), Some(b)) => tween(a, b, t),
                    (Some(a), None) => faded(a, 1.0 - t),
                    (None, Some(b)) => faded(b, t),
                    (None, None) => unreachable!("one of the two has a stroke there"),
                })
                .collect(),
        ))
    }

    /// Makes the frame starting at `beat` turn into the next on its way there, or hold.
    pub fn set_tween(&mut self, beat: f64, on: bool) {
        if let Some(frame) = self.frames.iter_mut().find(|f| (f.beat - beat).abs() < SAME) {
            frame.tween = on;
        }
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
                self.frames.insert(at, Frame { beat, strokes: Arc::new(vec![stroke]), tween: false });
            }
        }
    }

    /// Takes the frame starting at `beat` away.
    pub fn remove_frame(&mut self, beat: f64) {
        self.frames.retain(|f| (f.beat - beat).abs() >= SAME);
    }

    pub fn sort(&mut self) {
        self.frames.sort_by(|a, b| a.beat.total_cmp(&b.beat));
    }
}

/// `s` drawn `k` as strong.
fn faded(s: &Stroke, k: f32) -> Stroke {
    Stroke { color: [s.color[0], s.color[1], s.color[2], (s.color[3] as f32 * k).round() as u8], ..s.clone() }
}

/// `a` on its way to `b`, `t` of the way there: both laid out at the same number of points evenly
/// along their lengths, and every point, colour and size in between.
fn tween(a: &Stroke, b: &Stroke, t: f32) -> Stroke {
    let n = a.points.len().max(b.points.len()).max(2);
    let (pa, pb) = (resample(&a.points, n), resample(&b.points, n));
    let mix = |x: f32, y: f32| x + (y - x) * t;
    Stroke {
        color: std::array::from_fn(|i| mix(a.color[i] as f32, b.color[i] as f32).round() as u8),
        size: mix(a.size, b.size),
        points: pa.iter().zip(&pb).map(|(p, q)| [mix(p[0], q[0]), mix(p[1], q[1])]).collect(),
        taper: mix(a.taper, b.taper),
        erase: if t < 0.5 { a.erase } else { b.erase },
    }
}

/// `n` points evenly along a line through `points`, from its first to its last.
fn resample(points: &[[f32; 2]], n: usize) -> Vec<[f32; 2]> {
    let Some(&first) = points.first() else { return Vec::new() };
    let mut along = vec![0f32];
    for pair in points.windows(2) {
        along.push(along.last().unwrap() + (pair[1][0] - pair[0][0]).hypot(pair[1][1] - pair[0][1]));
    }
    let total = *along.last().unwrap();
    if total <= 0.0 {
        return vec![first; n];
    }
    let mut out = Vec::with_capacity(n);
    let mut seg = 0;
    for k in 0..n {
        let s = total * k as f32 / (n - 1).max(1) as f32;
        while seg + 2 < along.len() && along[seg + 1] < s {
            seg += 1;
        }
        let (s0, s1) = (along[seg], along[(seg + 1).min(along.len() - 1)]);
        let (p, q) = (points[seg], points[(seg + 1).min(points.len() - 1)]);
        let f = if s1 > s0 { (s - s0) / (s1 - s0) } else { 0.0 };
        out.push([p[0] + (q[0] - p[0]) * f, p[1] + (q[1] - p[1]) * f]);
    }
    out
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
        Stroke::plain([255, 0, 0, 255], 108.0, points.to_vec())
    }

    #[test]
    fn tweened_frames_turn_into_the_next() {
        let mut d = Drawing::default();
        d.add_stroke(0.0, Stroke { color: [0, 0, 0, 255], ..stroke(&[[0.0, 0.0], [0.5, 0.0]]) });
        d.add_stroke(0.0, stroke(&[[0.9, 0.9]]));
        d.add_stroke(4.0, Stroke { color: [200, 100, 0, 255], size: 8.0, ..stroke(&[[0.0, 1.0], [0.25, 1.0], [1.0, 1.0]]) });
        assert!(Arc::ptr_eq(&d.strokes_at(2.0).unwrap(), &d.frames[0].strokes), "a frame holds until the next unless it tweens");
        d.set_tween(0.0, true);
        let half = d.strokes_at(2.0).unwrap();
        let line = &half[0];
        assert_eq!(line.points.len(), 3, "laid out at the larger count of points");
        assert_eq!((line.points[0], line.points[2]), ([0.0, 0.5], [0.75, 0.5]), "every point half way");
        assert!((line.points[1][0] - 0.375).abs() < 1e-6, "evenly along both lines: {:?}", line.points[1]);
        assert_eq!(line.color, [100, 50, 0, 255]);
        assert_eq!(line.size, 58.0);
        assert_eq!(half[1].color[3], 128, "a stroke without a partner fades");
        assert!(Arc::ptr_eq(&d.strokes_at(4.0).unwrap(), &d.frames[1].strokes), "and the next frame is itself when it comes");
        assert!(Arc::ptr_eq(&d.strokes_at(0.0).unwrap(), &d.frames[0].strokes));
    }

    #[test]
    fn meeting_slices_crossfade_their_frames() {
        let mut d = Drawing::default();
        for (beat, x) in [(0.0, 0.1), (1.5, 0.3), (3.0, 0.9)] {
            d.add_stroke(beat, stroke(&[[x, x]]));
        }
        // After the cut, a beat of the original's fourth beat.
        let right = d.slices.cut(2.0, (0.0, 4.0)).unwrap();
        d.slices.trim_end(right, 3.0);
        assert_eq!(d.slices.slip(right, 3.0), Some(3.0));
        let left = d.slices.at(1.0).unwrap().id;
        assert_eq!(d.slices.crossfade(left, right, 1.0), Some(1.0));
        let at = |beat: f64| d.shown(beat).unwrap().iter().map(|s| (s.points[0][0], s.color[3])).collect::<Vec<_>>();
        assert_eq!(at(1.0), vec![(0.1, 255)]);
        assert_eq!(at(2.0), vec![(0.3, 128), (0.9, 128)], "half way through, half of each");
        assert_eq!(at(2.75), vec![(0.9, 255)]);
    }

    #[test]
    fn strokes_thin_toward_their_ends() {
        let s = Stroke { taper: 1.0, ..stroke(&[[0.0, 0.0], [0.25, 0.0], [0.5, 0.0], [0.75, 0.0], [1.0, 0.0]]) };
        let w = s.widths(&s.points, 1.0);
        assert!((w[2] - 108.0).abs() < 1e-3, "full in the middle");
        assert!((w[0] - 18.0).abs() < 1e-3 && (w[4] - 18.0).abs() < 1e-3, "a sixth at the ends");
        assert!(w[1] > w[0] && w[1] < w[2]);
        let short = Stroke { taper: 0.2, ..s.clone() };
        assert!((short.widths(&s.points, 1.0)[1] - 108.0).abs() < 1e-3, "less taper thins nearer the ends only");
        assert!(stroke(&[[0.0, 0.0], [1.0, 0.0]]).widths(&s.points[..2], 1.0).iter().all(|w| *w == 108.0), "no taper, no thinning");
    }

    #[test]
    fn frames_hold_until_the_next_and_know_their_neighbours() {
        let mut d = Drawing::default();
        d.add_stroke(2.0, stroke(&[[0.5, 0.5]]));
        d.add_stroke(0.0, stroke(&[[0.5, 0.5]]));
        d.add_stroke(2.0, stroke(&[[0.2, 0.2]]));
        assert_eq!(d.frames.iter().map(|f| (f.beat, f.strokes.len())).collect::<Vec<_>>(), vec![(0.0, 1), (2.0, 2)]);
        assert!(Arc::ptr_eq(&d.strokes_at(1.5).unwrap(), &d.frames[0].strokes), "a frame holds until the next");
        assert!(Arc::ptr_eq(&d.strokes_at(2.0).unwrap(), &d.frames[1].strokes));
        assert!(d.frame(1.0).is_none());
        assert_eq!((d.before(1.0).unwrap().beat, d.after(1.0).unwrap().beat), (0.0, 2.0));
        assert_eq!(d.before(2.0).unwrap().beat, 0.0, "the one before, not the one painted");
        assert!(d.after(2.0).is_none());
        d.remove_frame(0.0);
        assert!(d.strokes_at(1.0).is_none(), "with the first frame gone, nothing shows before the second");
    }

    #[test]
    fn a_warp_moves_the_frames_and_their_tweens_with_it() {
        let mut d = Drawing::default();
        for beat in [0.0, 1.0, 2.0, 3.0] {
            d.add_stroke(beat, stroke(&[[beat as f32 / 4.0, 0.0], [1.0, 1.0]]));
        }
        d.set_tween(2.0, true);
        d.enable_warp(4.0);
        let shown = |d: &Drawing, beat: f64| d.shown(beat).unwrap();
        assert!(Arc::ptr_eq(&shown(&d, 1.0), &d.frames[1].strokes), "warped as it is, nothing moves");
        // The second frame comes at beat 0.5 instead of 1, those after it in the room left.
        let id = d.add_marker(1.0).unwrap();
        crate::model::clip::move_warp_marker(&mut d.markers, id, 0.5);
        assert!(Arc::ptr_eq(&shown(&d, 0.5), &d.frames[1].strokes));
        assert!(Arc::ptr_eq(&shown(&d, 0.45), &d.frames[0].strokes));
        assert!((d.beat_of(2.0) - 5.0 / 3.0).abs() < 1e-9, "{}", d.beat_of(2.0));
        assert!((d.unsliced_time(5.0 / 3.0) - 2.0).abs() < 1e-9, "and back");
        // Half way through the tween's warped stretch is half way through the tween.
        let half = shown(&d, (5.0 / 3.0 + 17.0 / 6.0) / 2.0);
        assert!((half[0].points[0][0] - 0.625).abs() < 1e-4, "{:?}", half[0].points[0]);
        assert!(Arc::ptr_eq(&shown(&d, 4.0), &d.frames[3].strokes), "the end stays where it was");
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
