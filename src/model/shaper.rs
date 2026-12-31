use super::{AutomationPoint, AutomationShape, Cycle, Param, ParamCurve};
use super::filter::{KINDS, STEEP};

pub const SMOOTH: usize = 0;
pub const MIX: usize = 1;
pub const TIME_ON: usize = 2;
pub const DRIVE_ON: usize = 3;
pub const DRIVE: usize = 4;
pub const CRUSH_ON: usize = 5;
pub const CRUSH_BITS: usize = 6;
pub const CRUSH_RATE: usize = 7;
pub const FILTER_ON: usize = 8;
pub const FILTER_KIND: usize = 9;
pub const FILTER_LOW: usize = 10;
pub const FILTER_HIGH: usize = 11;
pub const FILTER_RESONANCE: usize = 12;
pub const VOLUME_ON: usize = 13;
pub const VOLUME: usize = 14;
pub const PAN_ON: usize = 15;
pub const PAN: usize = 16;
pub const WIDTH_ON: usize = 17;
pub const WIDTH: usize = 18;

pub const LONGEST_BARS: u32 = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Time,
    Drive,
    Crush,
    Filter,
    Volume,
    Pan,
    Width,
}

impl Part {
    pub const ALL: [Part; 7] = [Part::Time, Part::Drive, Part::Crush, Part::Filter, Part::Volume, Part::Pan, Part::Width];

    pub fn label(self) -> &'static str {
        match self {
            Part::Time => "Time",
            Part::Drive => "Drive",
            Part::Crush => "Crush",
            Part::Filter => "Filter",
            Part::Volume => "Volume",
            Part::Pan => "Pan",
            Part::Width => "Width",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Part::Time => "time",
            Part::Drive => "drive",
            Part::Crush => "crush",
            Part::Filter => "filter",
            Part::Volume => "volume",
            Part::Pan => "pan",
            Part::Width => "width",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == key)
    }

    pub fn on(self) -> usize {
        match self {
            Part::Time => TIME_ON,
            Part::Drive => DRIVE_ON,
            Part::Crush => CRUSH_ON,
            Part::Filter => FILTER_ON,
            Part::Volume => VOLUME_ON,
            Part::Pan => PAN_ON,
            Part::Width => WIDTH_ON,
        }
    }

    pub fn knobs(self) -> &'static [(usize, &'static str)] {
        match self {
            Part::Time => &[],
            Part::Drive => &[(DRIVE, "Amount")],
            Part::Crush => &[(CRUSH_BITS, "Bits"), (CRUSH_RATE, "Rate")],
            Part::Filter => &[(FILTER_LOW, "Low"), (FILTER_HIGH, "High"), (FILTER_RESONANCE, "Resonance")],
            Part::Volume => &[(VOLUME, "Amount")],
            Part::Pan => &[(PAN, "Amount")],
            Part::Width => &[(WIDTH, "Amount")],
        }
    }

    pub fn of(param: usize) -> Option<Self> {
        Self::ALL.into_iter().rev().find(|p| param >= p.on())
    }

    pub fn rests_at(self) -> f32 {
        match self {
            Part::Time | Part::Filter | Part::Volume => 1.0,
            Part::Drive | Part::Crush => 0.0,
            Part::Pan | Part::Width => 0.5,
        }
    }

    fn starter(self) -> Cycle {
        let line = |points: &[(f64, f32)]| points.iter().map(|(beat, value)| AutomationPoint::new(*beat, *value)).collect();
        match self {
            Part::Time => Cycle::straight(4.0),
            Part::Volume => Cycle { length: 1.0, points: vec![AutomationPoint::new(0.0, 0.0), AutomationPoint { shape: AutomationShape::Bezier, handles: [[0.3, 0.0], [0.4, 0.0]], ..AutomationPoint::new(0.75, 1.0) }, AutomationPoint::new(1.0, 1.0)] },
            Part::Filter => Cycle { length: 4.0, points: line(&[(0.0, 0.2), (2.0, 1.0), (4.0, 0.2)]) },
            Part::Drive | Part::Crush => Cycle { length: 4.0, points: line(&[(0.0, 0.0), (4.0, 1.0)]) },
            Part::Pan | Part::Width => Cycle { length: 2.0, points: line(&[(0.0, 0.5), (0.5, 1.0), (1.5, 0.0), (2.0, 0.5)]) },
        }
    }
}

pub fn starters() -> Vec<Cycle> {
    Part::ALL.into_iter().map(Part::starter).collect()
}

pub fn params() -> Vec<Param> {
    let switch = |name: &str, on: usize| Param::choice(name, &["Off", "On"], on);
    vec![
        Param::with_curve("Smooth", 0.0, 50.0, 3.0, "ms", ParamCurve::Square),
        Param::new("Mix", 0.0, 100.0, 100.0, "%"),
        switch("Time", 0),
        switch("Drive", 0),
        Param::new("Drive Amount", 0.0, 36.0, 18.0, "dB"),
        switch("Crush", 0),
        Param::new("Crush Bits", 1.0, 16.0, 6.0, "bit"),
        Param::with_curve("Crush Rate", 500.0, 20000.0, 4000.0, "Hz", ParamCurve::Log),
        switch("Filter", 0),
        Param::choice("Filter Type", &KINDS, STEEP),
        Param::with_curve("Filter Low", 20.0, 20000.0, 80.0, "Hz", ParamCurve::Log),
        Param::with_curve("Filter High", 20.0, 20000.0, 18000.0, "Hz", ParamCurve::Log),
        Param::new("Filter Resonance", 0.0, 100.0, 20.0, "%"),
        switch("Volume", 1),
        Param::new("Volume Amount", 0.0, 100.0, 100.0, "%"),
        switch("Pan", 0),
        Param::new("Pan Amount", 0.0, 100.0, 100.0, "%"),
        switch("Width", 0),
        Param::new("Width Amount", 0.0, 100.0, 100.0, "%"),
    ]
}

pub const QUICK: [&str; 7] = ["Flat", "Rise", "Fall", "Pump", "Gate", "Triangle", "Steps"];

pub fn quick(which: usize, part: Part, length: f64) -> Vec<AutomationPoint> {
    let at = |along: f64, value: f32| AutomationPoint::new(along * length, value);
    let hold = |along: f64, value: f32| AutomationPoint { shape: AutomationShape::Hold, ..at(along, value) };
    match which {
        1 => vec![at(0.0, 0.0), at(1.0, 1.0)],
        2 => vec![at(0.0, 1.0), at(1.0, 0.0)],
        3 => vec![at(0.0, 0.0), AutomationPoint { shape: AutomationShape::Bezier, handles: [[0.3, 0.0], [0.4, 0.0]], ..at(0.75, 1.0) }, at(1.0, 1.0)],
        4 => vec![at(0.0, 1.0), hold(0.5, 0.0), hold(1.0, 0.0)],
        5 => vec![at(0.0, 0.0), at(0.5, 1.0), at(1.0, 0.0)],
        6 => vec![at(0.0, 1.0), hold(0.25, 0.7), hold(0.5, 0.4), hold(0.75, 0.1), hold(1.0, 0.1)],
        _ => vec![at(0.0, part.rests_at()), at(1.0, part.rests_at())],
    }
}
