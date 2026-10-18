use super::Uid;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum ParamTarget {
    Volume,
    Pan,
    Device { device: Uid, param: usize },
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct AutomationPoint {
    pub beat: f64,
    pub value: f32,
}

impl AutomationPoint {
    pub fn new(beat: f64, value: f32) -> Self {
        Self { beat, value }
    }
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
                let t = ((beat - a.beat) / span) as f32;
                return Some(a.value + (b.value - a.value) * t);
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
