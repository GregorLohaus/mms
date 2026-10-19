use super::Uid;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum ParamTarget {
    Volume,
    Pan,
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
}

impl AutomationShape {
    pub const ALL: [AutomationShape; 7] = [
        AutomationShape::Curve,
        AutomationShape::Hold,
        AutomationShape::Stairs,
        AutomationShape::Sine,
        AutomationShape::Triangle,
        AutomationShape::Square,
        AutomationShape::Saw,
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
        }
    }

    pub fn periodic(self) -> bool {
        matches!(self, AutomationShape::Stairs | AutomationShape::Sine | AutomationShape::Triangle | AutomationShape::Square | AutomationShape::Saw)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct AutomationPoint {
    pub beat: f64,
    pub value: f32,
    pub shape: AutomationShape,
    pub tension: f32,
}

impl AutomationPoint {
    pub fn new(beat: f64, value: f32) -> Self {
        Self { beat, value, shape: AutomationShape::Curve, tension: 0.0 }
    }

    pub fn cycles(&self) -> u32 {
        2f32.powf(2.0 + self.tension.clamp(-1.0, 1.0) * 4.0).round().max(1.0) as u32
    }
}

pub fn segment(from: f32, to: &AutomationPoint, t: f64) -> f32 {
    let t = t.clamp(0.0, 1.0) as f32;
    let (a, b) = (from, to.value);
    let n = to.cycles() as f32;
    let phase = (t * n).fract();
    let k = match to.shape {
        AutomationShape::Curve => t.powf(2f32.powf(to.tension.clamp(-1.0, 1.0) * 3.0)),
        AutomationShape::Hold => {
            if t >= 1.0 { 1.0 } else { 0.0 }
        }
        AutomationShape::Stairs => {
            let steps = n + 1.0;
            ((t * steps).floor() / (steps - 1.0)).min(1.0)
        }
        AutomationShape::Sine => 0.5 - 0.5 * (std::f32::consts::TAU * t * n).cos(),
        AutomationShape::Triangle => 1.0 - (2.0 * phase - 1.0).abs(),
        AutomationShape::Square => {
            if phase < 0.5 { 1.0 } else { 0.0 }
        }
        AutomationShape::Saw => {
            if t >= 1.0 { 1.0 } else { phase }
        }
    };
    a + (b - a) * k
}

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
        let first = self.points.first()?;
        if beat <= first.beat {
            return Some(first.value);
        }
        for pair in self.points.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if beat <= b.beat {
                let span = b.beat - a.beat;
                if span <= f64::EPSILON {
                    return Some(b.value);
                }
                return Some(segment(a.value, &b, (beat - a.beat) / span));
            }
        }
        self.points.last().map(|p| p.value)
    }

    pub fn insert(&mut self, point: AutomationPoint) -> usize {
        let index = self.points.partition_point(|p| p.beat <= point.beat);
        self.points.insert(index, point);
        index
    }

    pub fn sort(&mut self) {
        self.points.sort_by(|a, b| a.beat.total_cmp(&b.beat));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lane(shape: AutomationShape, tension: f32) -> AutomationLane {
        let mut lane = AutomationLane::new(ParamTarget::Volume);
        lane.points = vec![AutomationPoint::new(0.0, 0.0), AutomationPoint { beat: 4.0, value: 1.0, shape, tension }];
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
}
