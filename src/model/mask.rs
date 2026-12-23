//! The Mask: which part of the picture it keeps, as a shape or as another track's picture, and how
//! several of them in a row make one mask. Its parameters, and what is done to a path's points,
//! which are parameters too, so each can be automated.

use super::device::{Curve, Param, VideoInput};
use super::{AutomationPoint, ParamTarget, Track, Uid};

pub const SHAPE: usize = 0;
pub const COMBINE: usize = 1;
pub const INVERT: usize = 2;
pub const X: usize = 3;
pub const Y: usize = 4;
pub const WIDTH: usize = 5;
pub const HEIGHT: usize = 6;
pub const SCALE: usize = 7;
pub const ROTATION: usize = 8;
pub const CORNER: usize = 9;
pub const FEATHER_IN: usize = 10;
pub const FEATHER_OUT: usize = 11;
pub const EXPAND: usize = 12;
pub const OPACITY: usize = 13;
pub const MATTE: usize = 14;
pub const POINTS: usize = 15;
/// Where the path's points start, each `POINT_PARAMS` of them.
pub const POINT_BASE: usize = 16;
pub const POINT_PARAMS: usize = 3;
/// A point's own: where it is, and how far it is a curve rather than a corner.
pub const POINT_X: usize = 0;
pub const POINT_Y: usize = 1;
pub const POINT_CURVE: usize = 2;

pub const SHAPES: [&str; 5] = ["Ellipse", "Rectangle", "Line", "Path", "Track"];
pub const ELLIPSE: usize = 0;
pub const RECTANGLE: usize = 1;
pub const LINE: usize = 2;
pub const PATH: usize = 3;
pub const TRACK: usize = 4;

pub const COMBINES: [&str; 3] = ["Add", "Subtract", "Intersect"];
/// What of another track's picture masks: how opaque it is, or how bright.
pub const MATTES: [&str; 2] = ["Alpha", "Brightness"];

/// The fewest and the most points a path has.
pub const LEAST: usize = 3;
pub const MOST: usize = 16;
/// The path a Mask starts with has this many: a box around the middle.
const STARTS: usize = 4;

/// The parameter `field` of point `k` (from 0).
pub fn point(k: usize, field: usize) -> usize {
    POINT_BASE + k * POINT_PARAMS + field
}

/// Where point `k` starts. Those past the box's corners lie along the edge that closes it, so a
/// path given more of them looks as it did until they are moved.
fn starts_at(k: usize) -> [f32; 2] {
    match k {
        0 => [-50.0, 50.0],
        1 => [50.0, 50.0],
        2 => [50.0, -50.0],
        3 => [-50.0, -50.0],
        _ => [-50.0, -50.0 + 100.0 * (k - STARTS + 1) as f32 / (MOST - STARTS + 1) as f32],
    }
}

pub(super) fn params() -> Vec<Param> {
    let counts: Vec<String> = (LEAST..=MOST).map(|n| n.to_string()).collect();
    let mut params = vec![
        Param::choice("Shape", &SHAPES, ELLIPSE),
        Param::choice("Combine", &COMBINES, 0),
        Param::choice("Invert", &["Off", "On"], 0),
        // Past the picture's edges, so a line turned any way, feather and all, can leave it.
        Param::new("X", -200.0, 200.0, 0.0, "%"),
        Param::new("Y", -200.0, 200.0, 0.0, "%"),
        Param::new("Width", 0.0, 200.0, 60.0, "%"),
        Param::new("Height", 0.0, 200.0, 60.0, "%"),
        Param::new("Scale", 0.0, 400.0, 100.0, "%"),
        Param::new("Rotation", -180.0, 180.0, 0.0, "°"),
        Param::new("Corner", 0.0, 100.0, 0.0, "%"),
        Param::with_curve("Feather In", 0.0, 500.0, 0.0, "px", Curve::Square),
        Param::with_curve("Feather Out", 0.0, 500.0, 0.0, "px", Curve::Square),
        Param::new("Expand", -200.0, 200.0, 0.0, "px"),
        Param::new("Opacity", 0.0, 100.0, 100.0, "%"),
        Param::choice("Matte", &MATTES, 0),
        Param::choice("Points", &counts, STARTS - LEAST),
    ];
    for k in 0..MOST {
        let [x, y] = starts_at(k);
        params.push(Param::new(&format!("Point {} X", k + 1), -150.0, 150.0, x, "%"));
        params.push(Param::new(&format!("Point {} Y", k + 1), -150.0, 150.0, y, "%"));
        params.push(Param::new(&format!("Point {} Curve", k + 1), 0.0, 100.0, 0.0, "%"));
    }
    params
}

/// The track whose picture is the mask, chosen as a plugin's inputs are.
pub(super) fn inputs() -> Vec<VideoInput> {
    vec![VideoInput { clip: "Matte".into(), label: "Mask from".into(), mask: true, optional: true, main: false, source: None }]
}

/// Whether `param` does anything for a mask of `shape` with `points`.
pub fn in_use(shape: usize, points: usize, param: usize) -> bool {
    match param {
        WIDTH | HEIGHT => matches!(shape, ELLIPSE | RECTANGLE),
        CORNER => shape == RECTANGLE,
        SCALE => shape != LINE,
        MATTE => shape == TRACK,
        POINTS => shape == PATH,
        _ if param >= POINT_BASE => shape == PATH && param < point(points, 0),
        _ => true,
    }
}

/// A point of a path: across and up from the middle in half pictures, and how far it is a curve.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Point {
    pub x: f32,
    pub y: f32,
    pub curve: f32,
}

impl Track {
    /// Where the parameter `param` of `device` is at `beat`, in its own units.
    pub fn device_value(&self, device: Uid, param: usize, beat: f64) -> f32 {
        let target = ParamTarget::Device { device, param };
        let Some(p) = self.param(target) else { return 0.0 };
        p.denormalize(self.live_value(target, beat).unwrap_or(p.value))
    }

    /// Has a parameter be at `value` (in its own units) at `beat`, as moving what it places in the
    /// picture does: where it is automated by a point of its lane there, else by its own setting,
    /// in both less what modulators add to it.
    pub fn place(&mut self, target: ParamTarget, value: f32, beat: f64) {
        let moved: f32 = self.modulations(target).filter(|(m, _)| !m.source.per_note()).map(|(m, amount)| amount * m.value_at(beat)).sum();
        let Some(p) = self.param_mut(target) else { return };
        let value = (p.normalize(value) - moved).clamp(0.0, 1.0);
        let lane = self.automation.iter_mut().find(|l| l.target == target && !l.points.is_empty());
        match lane {
            Some(lane) => match lane.points.iter_mut().find(|p| (p.beat - beat).abs() < 1e-6) {
                Some(point) => point.value = value,
                None => {
                    // As the line goes there, so what comes before it keeps its shape.
                    let next = lane.points.iter().find(|p| p.beat > beat).copied();
                    let shaped = next.map_or(AutomationPoint::new(beat, value), |n| AutomationPoint { beat, value, ..n });
                    lane.insert(shaped);
                }
            },
            None => {
                if let Some(p) = self.param_mut(target) {
                    p.value = value;
                }
            }
        }
    }

    /// How many points a Mask's path has.
    pub fn mask_points(&self, device: Uid) -> usize {
        let Some(p) = self.param(ParamTarget::Device { device, param: POINTS }) else { return 0 };
        p.denormalize(p.value).round() as usize + LEAST
    }

    /// Puts a point into a Mask's path as its number `k`, the ones from there on moving up with
    /// what automates and modulates them. Says whether there was room.
    pub fn add_mask_point(&mut self, device: Uid, k: usize, new: Point) -> bool {
        let count = self.mask_points(device);
        if !(LEAST..MOST).contains(&count) || k > count {
            return false;
        }
        self.renumber_mask_points(device, count + 1, |from| if from < k { Some(from) } else { Some(from + 1) });
        for (field, value) in [(POINT_X, new.x), (POINT_Y, new.y), (POINT_CURVE, new.curve)] {
            if let Some(p) = self.param_mut(ParamTarget::Device { device, param: point(k, field) }) {
                p.value = p.normalize(value * 100.0);
            }
        }
        true
    }

    /// Takes point `k` out of a Mask's path, with what automates and modulates it. Says whether it
    /// could: a path keeps three.
    pub fn remove_mask_point(&mut self, device: Uid, k: usize) -> bool {
        let count = self.mask_points(device);
        if count <= LEAST || k >= count {
            return false;
        }
        self.renumber_mask_points(device, count - 1, |from| match from.cmp(&k) {
            std::cmp::Ordering::Less => Some(from),
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Greater => Some(from - 1),
        });
        true
    }

    /// Gives a path `count` points, the one that was `from` becoming `to(from)`, or going.
    fn renumber_mask_points(&mut self, device: Uid, count: usize, to: impl Fn(usize) -> Option<usize>) {
        let moved = |param: usize| match param.checked_sub(POINT_BASE) {
            None => Some(param),
            // A point pushed past the last one there can be wasn't used.
            Some(k) => to(k / POINT_PARAMS).filter(|k| *k < MOST).map(|to| point(to, k % POINT_PARAMS)),
        };
        let Some(d) = self.devices.iter_mut().find(|d| d.id == device) else { return };
        let old: Vec<f32> = d.params.iter().map(|p| p.value).collect();
        for p in &mut d.params[POINT_BASE..] {
            p.value = p.default;
        }
        for (param, value) in old.into_iter().enumerate().skip(POINT_BASE) {
            if let Some(p) = moved(param).and_then(|to| d.params.get_mut(to)) {
                p.value = value;
            }
        }
        let points = &mut d.params[POINTS];
        points.value = points.normalize((count - LEAST) as f32);
        let follow = |target: &mut ParamTarget| match *target {
            ParamTarget::Device { device: of, param } if of == device => match moved(param) {
                Some(param) => {
                    *target = ParamTarget::Device { device, param };
                    true
                }
                None => false,
            },
            _ => true,
        };
        self.automation.retain_mut(|lane| follow(&mut lane.target));
        for m in self.devices.iter_mut().flat_map(|d| &mut d.modulators) {
            m.targets.retain_mut(|t| follow(&mut t.target));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Device, Modulation, Modulator};
    use super::*;

    const MASK: Uid = Uid(7);

    fn track() -> Track {
        let mut track = Track::new(Uid(1), "Video", eframe::egui::Color32::WHITE);
        track.devices.push(Device::create("Mask", MASK).unwrap());
        track
    }

    fn at(k: usize, field: usize) -> ParamTarget {
        ParamTarget::Device { device: MASK, param: point(k, field) }
    }

    #[test]
    fn a_path_given_more_points_keeps_its_shape_until_they_are_moved() {
        let track = track();
        for k in STARTS..MOST {
            let [x, y] = [track.device_value(MASK, point(k, POINT_X), 0.0), track.device_value(MASK, point(k, POINT_Y), 0.0)];
            assert!((x + 50.0).abs() < 1e-3 && y > -50.0 && y < 50.0, "point {k} is on the edge from the last corner to the first: {x} {y}");
        }
        let names: std::collections::HashSet<&str> = track.devices[0].params.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names.len(), track.devices[0].params.len(), "each parameter has a name of its own, which files know it by");
        assert_eq!(track.devices[0].params.len(), point(MOST, 0));
    }

    #[test]
    fn points_keep_their_automation_and_modulation_when_others_come_and_go() {
        let mut track = track();
        let lane = track.ensure_lane(at(2, POINT_X));
        track.automation[lane].points.push(AutomationPoint::new(0.0, 0.9));
        let gone = track.ensure_lane(at(1, POINT_Y));
        track.automation[gone].points.push(AutomationPoint::new(0.0, 0.1));
        track.devices[0].add_modulator(Modulator { targets: vec![Modulation { target: at(3, POINT_X), amount: 0.5 }], ..Modulator::new(4.0) });
        assert!(track.add_mask_point(MASK, 1, Point { x: 0.0, y: 0.8, curve: 1.0 }));
        assert_eq!(track.mask_points(MASK), 5);
        let value = |t: &Track, k, field| { let p = t.param(at(k, field)).unwrap(); p.denormalize(p.value).round() };
        assert_eq!((value(&track, 1, POINT_X), value(&track, 1, POINT_Y), value(&track, 1, POINT_CURVE)), (0.0, 80.0, 100.0));
        assert_eq!((value(&track, 0, POINT_X), value(&track, 2, POINT_X), value(&track, 4, POINT_Y)), (-50.0, 50.0, -50.0), "the rest are where they were");
        assert!(track.lane_index(at(3, POINT_X)).is_some() && track.lane_index(at(2, POINT_Y)).is_some(), "their lanes went along");
        assert_eq!(track.devices[0].modulators[0].targets[0].target, at(4, POINT_X));
        assert!(track.remove_mask_point(MASK, 2));
        assert_eq!(track.mask_points(MASK), 4);
        assert!(track.lane_index(at(2, POINT_X)).is_some(), "back down a place");
        assert_eq!(track.automation.len(), 1, "the lane of the point taken out went with it");
        assert_eq!(track.devices[0].modulators[0].targets[0].target, at(3, POINT_X));
        assert!(track.remove_mask_point(MASK, 0) && !track.remove_mask_point(MASK, 0), "a path keeps three points");
        while track.mask_points(MASK) < MOST {
            assert!(track.add_mask_point(MASK, 0, Point::default()));
        }
        assert!(!track.add_mask_point(MASK, 0, Point::default()), "and has no room past sixteen");
    }

    #[test]
    fn moving_what_is_automated_moves_it_at_the_playhead() {
        let mut track = track();
        let x = ParamTarget::Device { device: MASK, param: X };
        track.place(x, 40.0, 2.0);
        assert!((track.device_value(MASK, X, 9.0) - 40.0).abs() < 1e-3, "not automated, it is set");
        let lane = track.ensure_lane(x);
        track.automation[lane].points = vec![AutomationPoint::new(0.0, 0.5), AutomationPoint::new(4.0, 0.5)];
        track.place(x, 100.0, 2.0);
        track.place(x, 80.0, 2.0);
        assert_eq!(track.automation[lane].points.len(), 3, "one point, moved on while it is dragged");
        assert!((track.device_value(MASK, X, 2.0) - 80.0).abs() < 1e-3);
        assert!(track.device_value(MASK, X, 0.0).abs() < 1e-3 && track.device_value(MASK, X, 4.0).abs() < 1e-3, "elsewhere it is as it was");
        track.devices[0].add_modulator(Modulator { targets: vec![Modulation { target: x, amount: 0.1 }], ..Modulator::new(4.0) });
        track.place(x, 60.0, 2.0);
        assert!((track.device_value(MASK, X, 2.0) - 60.0).abs() < 1e-3, "it is where it was put, whatever a modulator adds");
    }
}
