use super::Uid;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, serde::Serialize, serde::Deserialize)]
pub enum ParamTarget {
    Volume,
    Pan,
    /// How much goes to a return.
    Send(Uid),
    Device { device: Uid, param: usize },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum AutomationShape {
    #[default]
    Curve,
    Hold,
    Stairs,
    Sine,
    Triangle,
    Square,
    Saw,
    Bezier,
}

impl AutomationShape {
    pub const ALL: [AutomationShape; 8] = [
        AutomationShape::Curve,
        AutomationShape::Hold,
        AutomationShape::Stairs,
        AutomationShape::Sine,
        AutomationShape::Triangle,
        AutomationShape::Square,
        AutomationShape::Saw,
        AutomationShape::Bezier,
    ];

    pub fn key(self) -> &'static str {
        match self {
            AutomationShape::Curve => "curve",
            AutomationShape::Hold => "hold",
            AutomationShape::Stairs => "stairs",
            AutomationShape::Sine => "sine",
            AutomationShape::Triangle => "triangle",
            AutomationShape::Square => "square",
            AutomationShape::Saw => "saw",
            AutomationShape::Bezier => "bezier",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            AutomationShape::Curve => "Curve",
            AutomationShape::Hold => "Hold",
            AutomationShape::Stairs => "Stairs",
            AutomationShape::Sine => "Sine",
            AutomationShape::Triangle => "Triangle",
            AutomationShape::Square => "Square",
            AutomationShape::Saw => "Saw",
            AutomationShape::Bezier => "Bezier",
        }
    }

    pub fn periodic(self) -> bool {
        matches!(self, AutomationShape::Stairs | AutomationShape::Sine | AutomationShape::Triangle | AutomationShape::Square | AutomationShape::Saw)
    }
}

/// Bezier handles of the segment arriving at a point: the first belongs to the previous point, the
/// second to this one. Each is [time, value]: time as a fraction of the segment (0..1) and value as an
/// offset from its own point's value, so handles move along when their points are dragged.
pub type Handles = [[f32; 2]; 2];

/// Flat handles at a third of the way in from each end: a smooth ease out of one point and into the next.
pub const DEFAULT_HANDLES: Handles = [[1.0 / 3.0, 0.0], [2.0 / 3.0, 0.0]];

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct AutomationPoint {
    pub beat: f64,
    pub value: f32,
    pub shape: AutomationShape,
    pub tension: f32,
    pub handles: Handles,
}

impl AutomationPoint {
    pub fn new(beat: f64, value: f32) -> Self {
        Self { beat, value, shape: AutomationShape::Curve, tension: 0.0, handles: DEFAULT_HANDLES }
    }

    pub fn cycles(&self) -> u32 {
        2f32.powf(2.0 + self.tension.clamp(-1.0, 1.0) * 4.0).round().max(1.0) as u32
    }
}

/// A cubic Bezier through (0, from) and (1, to) with the given handles, read at time `t`. Handle times
/// stay within the segment, which keeps the curve a function of time.
fn bezier(from: f64, to: f64, handles: &Handles, t: f64) -> f64 {
    let [[x1, y1], [x2, y2]] = handles.map(|h| h.map(|v| v as f64));
    let (x1, x2) = (x1.clamp(0.0, 1.0), x2.clamp(0.0, 1.0));
    let cubic = |s: f64, p0: f64, p1: f64, p2: f64, p3: f64| {
        let r = 1.0 - s;
        r * r * r * p0 + 3.0 * r * r * s * p1 + 3.0 * r * s * s * p2 + s * s * s * p3
    };
    // How far along the curve time is `t`: by Newton's steps, halving what is left where the curve
    // stands too still in time for one.
    let (mut lo, mut hi, mut s) = (0.0, 1.0, t);
    for _ in 0..48 {
        let off = cubic(s, 0.0, x1, x2, 1.0) - t;
        if off.abs() < 1e-13 {
            break;
        }
        if off < 0.0 {
            lo = s;
        } else {
            hi = s;
        }
        let r = 1.0 - s;
        let next = s - off / (3.0 * (r * r * x1 + 2.0 * r * s * (x2 - x1) + s * s * (1.0 - x2)));
        s = if next > lo && next < hi { next } else { (lo + hi) * 0.5 };
    }
    cubic(s, from, from + y1, to + y2, to).clamp(0.0, 1.0)
}

pub fn segment(from: f32, to: &AutomationPoint, t: f64) -> f32 {
    level(from, to, t) as f32
}

/// What `segment` gives, in 64 bit: 32 are too few for a place in a sound, which would wander by
/// hundredths of a sample along the line.
fn level(from: f32, to: &AutomationPoint, t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    let (a, b) = (from as f64, to.value as f64);
    if to.shape == AutomationShape::Bezier {
        return bezier(a, b, &to.handles, t);
    }
    let n = to.cycles() as f64;
    let phase = (t * n).fract();
    let k = match to.shape {
        AutomationShape::Curve if to.tension == 0.0 => t,
        AutomationShape::Curve => t.powf(2f64.powf(to.tension.clamp(-1.0, 1.0) as f64 * 3.0)),
        AutomationShape::Hold => {
            if t >= 1.0 { 1.0 } else { 0.0 }
        }
        AutomationShape::Stairs => {
            let steps = n + 1.0;
            ((t * steps).floor() / (steps - 1.0)).min(1.0)
        }
        AutomationShape::Sine => 0.5 - 0.5 * (std::f64::consts::TAU * t * n).cos(),
        AutomationShape::Triangle => 1.0 - (2.0 * phase - 1.0).abs(),
        AutomationShape::Square => {
            if phase < 0.5 { 1.0 } else { 0.0 }
        }
        AutomationShape::Saw => {
            if t >= 1.0 { 1.0 } else { phase }
        }
        AutomationShape::Bezier => unreachable!("handled above"),
    };
    a + (b - a) * k
}

/// How far along the segment arriving at `to` its shape jumps rather than moves, in order.
fn jumps(to: &AutomationPoint) -> impl Iterator<Item = f64> {
    let n = to.cycles();
    let (steps, parts) = match to.shape {
        // The waves come back to the last point's value, and the line goes on from this one's.
        AutomationShape::Hold | AutomationShape::Sine | AutomationShape::Triangle => (1..2, 1),
        AutomationShape::Stairs => (1..n + 1, n + 1),
        AutomationShape::Square => (0..2 * n + 1, 2 * n),
        AutomationShape::Saw => (1..n, n),
        AutomationShape::Curve | AutomationShape::Bezier => (0..0, 1),
    };
    steps.map(move |k| k as f64 / parts as f64)
}

/// Where the line through `points` jumps next after `beat` rather than moving.
pub fn jump_after(points: &[AutomationPoint], beat: f64) -> Option<f64> {
    let next = points.partition_point(|p| p.beat <= beat).max(1);
    points.windows(2).skip(next - 1).find_map(|pair| {
        let (a, b) = (pair[0], pair[1]);
        let span = b.beat - a.beat;
        if span <= f64::EPSILON {
            return (b.value != a.value).then_some(b.beat);
        }
        jumps(&b).map(|t| a.beat + t * span).find(|at| *at > beat)
    })
}

/// The value the line through `points` goes on from at `beat`, in 64 bit: where it jumps there, the
/// one it jumps to (where `value_at` gives the one it comes from).
pub fn value_from(points: &[AutomationPoint], beat: f64) -> Option<f64> {
    let next = points.partition_point(|p| p.beat <= beat);
    let (Some(a), Some(b)) = (next.checked_sub(1).map(|i| points[i]), points.get(next)) else {
        return points.get(next).or(points.last()).map(|p| p.value as f64);
    };
    Some(level(a.value, b, (beat - a.beat) / (b.beat - a.beat)))
}

/// The value of a line through `points` (in order of their beats) at `beat`: held at the first
/// point's value before it and at the last one's after it.
pub fn value_at(points: &[AutomationPoint], beat: f64) -> Option<f32> {
    let first = points.first()?;
    if beat <= first.beat {
        return Some(first.value);
    }
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if beat <= b.beat {
            let span = b.beat - a.beat;
            if span <= f64::EPSILON {
                return Some(b.value);
            }
            return Some(segment(a.value, &b, (beat - a.beat) / span));
        }
    }
    points.last().map(|p| p.value)
}

/// Puts `point` in among `points`, after any at the same beat, and says where.
pub fn insert(points: &mut Vec<AutomationPoint>, point: AutomationPoint) -> usize {
    let index = points.partition_point(|p| p.beat <= point.beat);
    points.insert(index, point);
    index
}

pub fn sort(points: &mut [AutomationPoint]) {
    points.sort_by(|a, b| a.beat.total_cmp(&b.beat));
}

/// How many straight steps follow a cycle of a segment (or a whole segment whose shape has none)
/// where `AutomationLane::hold` cuts it.
const LEAD_IN_STEPS: f64 = 64.0;

#[derive(Clone, PartialEq, Debug)]
pub struct AutomationLane {
    pub target: ParamTarget,
    pub points: Vec<AutomationPoint>,
}

impl AutomationLane {
    pub fn new(target: ParamTarget) -> Self {
        Self {
            target,
            points: Vec::new(),
        }
    }

    pub fn value_at(&self, beat: f64) -> Option<f32> {
        value_at(&self.points, beat)
    }

    pub fn insert(&mut self, point: AutomationPoint) -> usize {
        insert(&mut self.points, point)
    }

    pub fn sort(&mut self) {
        sort(&mut self.points);
    }

    /// The value going on from `beat`: where the lane steps there, the value it steps to (where
    /// `value_at` gives the one it steps from).
    pub fn value_from(&self, beat: f64) -> Option<f32> {
        match self.points.iter().rev().find(|p| (p.beat - beat).abs() < 1e-9) {
            Some(p) => Some(p.value),
            None => self.value_at(beat),
        }
    }

    /// The stretch from `start` to `end`, moved to start at 0: the points inside it, between its
    /// values at both ends so the shape comes whole. Empty for a lane with no points.
    pub fn copy_range(&self, start: f64, end: f64) -> Vec<AutomationPoint> {
        let (Some(first), Some(last)) = (self.value_from(start), self.value_at(end)) else { return Vec::new() };
        let mut out = vec![AutomationPoint::new(0.0, first)];
        out.extend(self.points.iter().filter(|p| p.beat > start && p.beat < end).map(|p| AutomationPoint { beat: p.beat - start, ..*p }));
        out.push(AutomationPoint { shape: self.end_shape(end), ..AutomationPoint::new(end - start, last) });
        out
    }

    /// How a stretch cut at `end` reaches it: held if the segment there holds, else straight.
    fn end_shape(&self, end: f64) -> AutomationShape {
        match self.points.iter().find(|p| p.beat >= end).map(|p| p.shape) {
            Some(AutomationShape::Hold) => AutomationShape::Hold,
            _ => AutomationShape::Curve,
        }
    }

    /// Clears the stretch from `start` to `end` to a straight line between its values at both
    /// ends, leaving the rest of the lane as it was.
    pub fn clear_range(&mut self, start: f64, end: f64) {
        let (Some(first), Some(last)) = (self.value_at(start), self.value_from(end)) else { return };
        self.points.retain(|p| p.beat < start || p.beat > end);
        self.insert(AutomationPoint::new(start, first));
        self.insert(AutomationPoint::new(end, last));
    }

    /// Holds the lane at `value` from `start` to `end`: it steps to it at `start` and back at `end`
    /// to where it would be, and reads before `start` as it did.
    pub fn hold(&mut self, start: f64, end: f64, value: f32) {
        let (Some(before), Some(after)) = (self.value_at(start), self.value_from(end)) else { return };
        let lead = self.lead_in(start, before);
        self.points.retain(|p| p.beat < start || p.beat > end);
        for point in lead {
            self.insert(point);
        }
        self.insert(AutomationPoint::new(start, value));
        self.insert(AutomationPoint::new(end, value));
        self.insert(AutomationPoint::new(end, after));
    }

    /// The points that bring the lane to `beat` (where it is at `value`) as it goes there, to stand
    /// in for the rest of the segment it cuts: one at `beat` of the segment's shape where its shape
    /// cut there is the same (a curve, a hold), else its values along the way.
    fn lead_in(&self, beat: f64, value: f32) -> Vec<AutomationPoint> {
        let next = self.points.partition_point(|p| p.beat < beat);
        let (Some(to), Some(from)) = (self.points.get(next), next.checked_sub(1).map(|i| self.points[i])) else {
            // Before its first point or after its last, the lane holds.
            return vec![AutomationPoint::new(beat, value)];
        };
        if to.beat <= beat || matches!(to.shape, AutomationShape::Curve | AutomationShape::Hold) {
            return vec![AutomationPoint { beat, value, ..*to }];
        }
        // Its values along the way, LEAD_IN_STEPS to each of its cycles (or stairs, or the whole of
        // a Bezier) from where they start, so its edges fall on them; stepping where it steps.
        let span = to.beat - from.beat;
        let pieces = match to.shape {
            AutomationShape::Stairs => to.cycles() + 1,
            shape if shape.periodic() => to.cycles(),
            _ => 1,
        };
        let step = span / (pieces as f64 * LEAD_IN_STEPS);
        let near = span * 1e-7;
        let mut out = Vec::new();
        // Its first step, as a square's, is where it starts.
        let first = self.value_at(from.beat + near).unwrap_or(from.value);
        if (first - from.value).abs() > 1e-4 {
            out.push(AutomationPoint::new(from.beat, first));
        }
        let mut put = |at: f64, value: f32| {
            let left = self.value_at(at - near).unwrap_or(value);
            if (left - value).abs() > 1e-4 {
                out.push(AutomationPoint::new(at, left));
            }
            out.push(AutomationPoint::new(at, value));
        };
        let mut k = 1.0;
        while from.beat + step * k < beat - near {
            let at = from.beat + step * k;
            put(at, self.value_at(at + near).unwrap_or(value));
            k += 1.0;
        }
        put(beat, value);
        out
    }

    /// Lays `points` (a stretch from `copy_range`, `length` long) in at `at`, over what was there.
    /// The lane on either side keeps its values, stepping to the pasted stretch at its ends.
    pub fn paste(&mut self, at: f64, points: &[AutomationPoint], length: f64) {
        if points.is_empty() {
            return;
        }
        let end = at + length;
        let (before, after) = (self.value_at(at), self.value_from(end));
        let shape = self.end_shape(end);
        self.points.retain(|p| p.beat < at || p.beat > end);
        if let Some(value) = before {
            self.insert(AutomationPoint::new(at, value));
        }
        // Points at the same beat keep the order they go in, so the steps come out right.
        for p in points {
            self.insert(AutomationPoint { beat: at + p.beat, ..*p });
        }
        if let Some(value) = after {
            self.insert(AutomationPoint { shape, ..AutomationPoint::new(end, value) });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp() -> AutomationLane {
        let mut lane = AutomationLane::new(ParamTarget::Volume);
        lane.points = vec![AutomationPoint::new(0.0, 0.0), AutomationPoint::new(8.0, 1.0)];
        lane
    }

    #[test]
    fn a_stretch_copies_whole_and_pastes_over_another_place() {
        let at = |l: &AutomationLane, b: f64| l.value_at(b).unwrap();
        let source = ramp();
        let stretch = source.copy_range(2.0, 4.0);
        assert_eq!(stretch.iter().map(|p| (p.beat, p.value)).collect::<Vec<_>>(), vec![(0.0, 0.25), (2.0, 0.5)]);

        let mut target = AutomationLane::new(ParamTarget::Pan);
        target.points = vec![AutomationPoint::new(0.0, 1.0), AutomationPoint::new(16.0, 1.0)];
        target.paste(8.0, &stretch, 2.0);
        assert_eq!(at(&target, 7.9), 1.0, "the lane before the paste is as it was");
        assert!((at(&target, 9.0) - 0.375).abs() < 1e-6, "the pasted ramp plays in the middle");
        assert_eq!(at(&target, 10.5), 1.0, "and after it, the lane goes on as it was");
        assert!((at(&target, 8.0) - 1.0).abs() < 1e-6 && (at(&target, 8.001) - 0.25).abs() < 1e-3, "stepping to the paste at its start");

        let mut cleared = ramp();
        cleared.points.insert(1, AutomationPoint::new(3.0, 0.9));
        cleared.clear_range(2.0, 4.0);
        assert!((at(&cleared, 3.0) - (at(&cleared, 2.0) + at(&cleared, 4.0)) / 2.0).abs() < 1e-6, "a cleared stretch runs straight");
        assert!(cleared.points.iter().all(|p| p.beat <= 2.0 || p.beat >= 4.0));
        assert!(AutomationLane::new(ParamTarget::Volume).copy_range(0.0, 4.0).is_empty());
    }

    #[test]
    fn a_held_stretch_reads_its_value_and_the_lane_around_it_as_it_was() {
        for shape in AutomationShape::ALL {
            for tension in [-0.6, 0.0, 0.45] {
                let mut lane = AutomationLane::new(ParamTarget::Volume);
                lane.points = vec![
                    AutomationPoint::new(0.0, 0.2),
                    AutomationPoint { shape, tension, handles: [[0.1, 0.4], [0.7, -0.2]], ..AutomationPoint::new(8.0, 0.9) },
                    AutomationPoint { shape, tension, ..AutomationPoint::new(16.0, 0.1) },
                ];
                let original = lane.clone();
                lane.hold(5.0, 12.0, 0.6);
                let mut off = 0f32;
                // Off the instants where it steps, which read either side of the step.
                for k in 0..2000 {
                    let beat = k as f64 * 0.01 + 0.003;
                    let (was, is) = (original.value_at(beat).unwrap(), lane.value_at(beat).unwrap());
                    if beat <= 5.0 {
                        off += (was - is).abs() / 500.0;
                        if matches!(shape, AutomationShape::Curve | AutomationShape::Hold) {
                            assert!((was - is).abs() < 1e-5, "{shape:?} {tension}: as it was before the stretch at {beat}: {was} {is}");
                        }
                    } else if beat <= 12.0 {
                        assert_eq!(is, 0.6, "{shape:?}: held at {beat}");
                    }
                }
                // Cut where its shape couldn't be kept, it is followed in small steps.
                assert!(off < 0.0005, "{shape:?} {tension}: before the stretch as it was, {off} off on average");
                assert_eq!(lane.value_from(12.0), original.value_from(12.0), "{shape:?}: and back where it would be");
                assert_eq!(lane.value_at(20.0), Some(0.1), "{shape:?}: past its last point as it was");
            }
        }
        let mut empty = AutomationLane::new(ParamTarget::Pan);
        empty.hold(0.0, 4.0, 0.5);
        assert!(empty.points.is_empty(), "a lane with no points moves nothing, held or not");
        let mut flat = ramp();
        flat.hold(10.0, 20.0, 0.3);
        assert_eq!((flat.value_at(9.0), flat.value_at(15.0), flat.value_from(20.0)), (Some(1.0), Some(0.3), Some(1.0)), "past its last point");
    }

    fn lane(shape: AutomationShape, tension: f32) -> AutomationLane {
        let mut lane = AutomationLane::new(ParamTarget::Volume);
        lane.points = vec![AutomationPoint::new(0.0, 0.0), AutomationPoint { shape, tension, ..AutomationPoint::new(4.0, 1.0) }];
        lane
    }

    #[test]
    fn segment_shapes_shape_the_way_to_a_point() {
        let at = |l: &AutomationLane, b: f64| l.value_at(b).unwrap();
        let linear = lane(AutomationShape::Curve, 0.0);
        assert!((at(&linear, 1.0) - 0.25).abs() < 1e-6);
        assert!(at(&lane(AutomationShape::Curve, -0.5), 1.0) > 0.25);
        assert!(at(&lane(AutomationShape::Curve, 0.5), 1.0) < 0.25);
        let hold = lane(AutomationShape::Hold, 0.0);
        assert_eq!((at(&hold, 3.99), at(&hold, 4.0)), (0.0, 1.0));
        let stairs = lane(AutomationShape::Stairs, 0.0);
        assert_eq!(stairs.points[1].cycles(), 4);
        assert_eq!((at(&stairs, 0.5), at(&stairs, 1.0), at(&stairs, 3.9)), (0.0, 0.25, 1.0));
        let sine = lane(AutomationShape::Sine, 0.0);
        assert!((at(&sine, 0.5) - 1.0).abs() < 1e-5 && at(&sine, 1.0).abs() < 1e-5);
        let square = lane(AutomationShape::Square, -1.0);
        assert_eq!((at(&square, 1.0), at(&square, 3.0)), (1.0, 0.0));
        let saw = lane(AutomationShape::Saw, -1.0);
        assert!((at(&saw, 2.0) - 0.5).abs() < 1e-6);
        assert!((at(&lane(AutomationShape::Triangle, -1.0), 2.0) - 1.0).abs() < 1e-6);
        assert_eq!(at(&linear, 9.0), 1.0);
    }

    #[test]
    fn bezier_segments_follow_their_handles() {
        let mut eased = lane(AutomationShape::Bezier, 0.0);
        let at = |l: &AutomationLane, b: f64| l.value_at(b).unwrap();
        assert_eq!((at(&eased, 0.0), at(&eased, 4.0)), (0.0, 1.0));
        assert!((at(&eased, 2.0) - 0.5).abs() < 1e-3, "default handles ease symmetrically");
        assert!(at(&eased, 0.5) < 0.125 && at(&eased, 3.5) > 0.875, "and flatten at both ends");
        eased.points[1].handles = [[1.0 / 3.0, 1.0 / 3.0], [2.0 / 3.0, -1.0 / 3.0]];
        assert!((at(&eased, 1.0) - 0.25).abs() < 1e-3, "handles on the line make it straight");
        eased.points[1].handles = [[0.0, 1.0], [1.0, 0.0]];
        assert!(at(&eased, 1.0) > 0.6, "a raised first handle shoots up early");
        let mut previous = 0.0;
        for k in 0..=40 {
            let v = at(&eased, k as f64 / 10.0);
            assert!((0.0..=1.0).contains(&v) && v >= previous - 1e-4);
            previous = v;
        }
        eased.points[0].value = 0.5;
        assert!((at(&eased, 0.0) - 0.5).abs() < 1e-6, "handles are relative, so moving a point keeps the curve attached");
    }

    #[test]
    fn a_lines_jumps_are_found_where_it_steps_and_nowhere_else() {
        for shape in AutomationShape::ALL {
            for tension in [-0.5, -0.25, 0.0, 0.3] {
                // Two segments of the shape, a step between two points at one beat, and a line.
                let to = |beat, value, shape| AutomationPoint { shape, tension, ..AutomationPoint::new(beat, value) };
                let points = [AutomationPoint::new(1.0, 0.2), to(3.0, 0.9, shape), to(4.0, 0.4, shape), AutomationPoint::new(4.0, 0.7), AutomationPoint::new(6.0, 0.1)];
                let mut found = Vec::new();
                let mut beat = 0.0;
                while let Some(at) = jump_after(&points, beat) {
                    assert!(at > beat, "{shape:?}: on from {beat}, not {at}");
                    let step = value_from(&points, at + 1e-9).unwrap() - value_from(&points, at - 1e-9).unwrap();
                    assert!(step.abs() > 0.02, "{shape:?} {tension}: no jump at {at}");
                    found.push(at);
                    beat = at;
                }
                // Read finely, it moves by little except at each of those.
                let fine = 1e-4;
                for k in 0..70_000 {
                    let (from, to) = (k as f64 * fine, (k + 1) as f64 * fine);
                    let step = (value_from(&points, to).unwrap() - value_from(&points, from).unwrap()).abs();
                    let jumps = found.iter().any(|at| *at > from - 1e-9 && *at <= to + 1e-9);
                    assert!(jumps || step < 0.04, "{shape:?} {tension}: {step} between {from} and {to}");
                }
                assert!(found.contains(&4.0) && found.windows(2).all(|w| w[0] < w[1]));
            }
        }
    }
}
