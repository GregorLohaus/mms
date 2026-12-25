//! What a track's video devices do to its picture at one moment, in the order of its chain. The
//! built-in effects up to its last OFX plugin run with the plugins, before the picture is
//! composited; those after it run in the compositor.

use std::sync::Arc;

use super::mask::{Combine, Mask, Shape, Source};
use super::other::{Matte, Other};
use super::{Camera, Displace, Effect, Glow, Grade, Key, Plane, Transform, visual};
use crate::audio::heard::Heard;
use crate::model::{Device, ParamTarget, PluginFormat, Track, Uid, displace, key, mask};
use crate::ofx::Step;

/// The built-in effects after a track's last OFX plugin, and how opaque its Transforms make it.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub effects: Vec<Effect>,
    pub opacity: f32,
}

impl Look {
    /// Where its Transforms put the picture, for drawing over it.
    pub fn transforms(&self) -> Vec<Transform> {
        self.effects.iter().filter_map(|e| if let Effect::Transform(t) = e { Some(*t) } else { None }).collect()
    }
}

fn is_plugin(d: &Device) -> bool {
    d.plugin.as_ref().is_some_and(|p| p.format == PluginFormat::Ofx)
}

/// The switched-on video devices of the track in order, and how many of them run before it is
/// composited: all up to its last OFX plugin.
fn chain(track: &Track) -> (Vec<&Device>, usize) {
    let devices: Vec<&Device> = track.devices.iter().filter(|d| d.on() && (is_plugin(d) || d.plugin.is_none())).collect();
    let before = devices.iter().rposition(|d| is_plugin(d)).map_or(0, |i| i + 1);
    (devices, before)
}

/// A built-in video device's effect at `beat`, drawing the sound `heard` has where it draws one, with
/// the opacity it gives (a Transform's). A plugin has none, whatever its name.
fn effect(track: &Track, d: &Device, beat: f64, heard: &Heard) -> Option<(Effect, f32)> {
    if d.plugin.is_some() {
        return None;
    }
    let value = |name: &str, fallback: f32| {
        let Some(index) = d.params.iter().position(|p| p.name == name) else { return fallback };
        track.device_value(d.id, index, beat)
    };
    Some(match d.name.as_str() {
        "Transform" => (
            Effect::Transform(Transform {
                position: [value("X", 0.0) / 100.0, value("Y", 0.0) / 100.0, value("Z", 0.0) / 100.0],
                rotation: [value("Rotation X", 0.0).to_radians(), value("Rotation Y", 0.0).to_radians(), value("Rotation", 0.0).to_radians()],
                scale: value("Scale", 100.0) / 100.0,
            }),
            (value("Opacity", 100.0) / 100.0).clamp(0.0, 1.0),
        ),
        "Color" => (
            Effect::Grade(Grade {
                brightness: value("Brightness", 0.0) / 100.0,
                saturation: value("Saturation", 100.0) / 100.0,
                contrast: value("Contrast", 0.0) / 100.0,
                hue: value("Hue", 0.0),
            }),
            1.0,
        ),
        "Blur" => (Effect::Blur(value("Radius", 0.0)), 1.0),
        "Chroma Key" => (Effect::Key(chroma_key(track, d, beat)), 1.0),
        "Visualizer" => (Effect::Visual(visual(track, d, beat, heard)), 1.0),
        "Glow" => (Effect::Glow(glowing(track, d, beat)), 1.0),
        "Mask" => (Effect::Mask(mask_of(track, d, beat)?), 1.0),
        "Displace" => (Effect::Displace(displace_of(track, d, beat)?), 1.0),
        _ => return None,
    })
}

fn chroma_key(track: &Track, d: &Device, beat: f64) -> Key {
    let value = |index: usize| track.device_value(d.id, index, beat);
    Key {
        color: [value(key::RED) / 255.0, value(key::GREEN) / 255.0, value(key::BLUE) / 255.0],
        strength: value(key::STRENGTH) / 100.0,
        balance: value(key::BALANCE) / 100.0,
        clip_black: value(key::CLIP_BLACK) / 100.0,
        clip_white: value(key::CLIP_WHITE) / 100.0,
        shrink: value(key::SHRINK),
        soften: value(key::SOFTEN),
        despill: value(key::DESPILL) / 100.0,
        crop: [value(key::CROP_LEFT), value(key::CROP_RIGHT), value(key::CROP_TOP), value(key::CROP_BOTTOM)].map(|c| c / 100.0),
        matte: value(key::VIEW).round() as usize == 1,
    }
}

fn glowing(track: &Track, d: &Device, beat: f64) -> Glow {
    Glow::new(|index| track.device_value(d.id, index, beat))
}

/// A Displace as it is at `beat`; none for one moved by a track that none is chosen for.
fn displace_of(track: &Track, d: &Device, beat: f64) -> Option<Displace> {
    let turned = || track.summed(ParamTarget::Device { device: d.id, param: displace::SPEED }, beat);
    Displace::new(|index| track.device_value(d.id, index, beat), Other::of(d), turned, beat)
}

/// A Mask as it is at `beat`; none for one made of a track that none is chosen for, which leaves
/// the picture as it is.
pub fn mask_of(track: &Track, d: &Device, beat: f64) -> Option<Mask> {
    let value = |index: usize| track.device_value(d.id, index, beat);
    let choice = |index: usize| value(index).round().max(0.0) as usize;
    let share = |index: usize| value(index) / 100.0;
    let shape = match choice(mask::SHAPE) {
        mask::RECTANGLE => Shape::Rectangle(share(mask::CORNER)),
        mask::LINE => Shape::Line,
        mask::PATH => {
            let point = |k: usize| mask::Point { x: share(mask::point(k, mask::POINT_X)), y: share(mask::point(k, mask::POINT_Y)), curve: share(mask::point(k, mask::POINT_CURVE)) };
            Shape::Path((0..choice(mask::POINTS) + mask::LEAST).map(point).collect())
        }
        mask::TRACK => Shape::Track(Source { other: Other::of(d)?, brightness: choice(mask::MATTE) == 1 }),
        _ => Shape::Ellipse,
    };
    Some(Mask {
        shape,
        combine: [Combine::Add, Combine::Subtract, Combine::Intersect][choice(mask::COMBINE).min(2)],
        invert: choice(mask::INVERT) == 1,
        position: [share(mask::X), share(mask::Y)],
        size: [share(mask::WIDTH), share(mask::HEIGHT)],
        scale: share(mask::SCALE),
        rotation: value(mask::ROTATION).to_radians(),
        feather: [value(mask::FEATHER_IN), value(mask::FEATHER_OUT)],
        expand: value(mask::EXPAND),
        opacity: share(mask::OPACITY),
    })
}

/// How a device that puts something somewhere in its track's picture is moved by hand: where the
/// picture it is moved in lies on the canvas (0..1 across and down it), and that it is turned and
/// resized in, which a tilted Transform has apart.
#[derive(Clone, Copy, Debug)]
pub struct Placing {
    pub moved: Plane,
    pub turned: Plane,
    /// How wide those are, as many times as high.
    pub aspect: f32,
    /// Where a Transform puts its picture's corners, on the canvas.
    pub corners: Option<[[f32; 2]; 4]>,
}

impl Placing {
    /// Over the picture itself, `aspect` times as wide as high, on a canvas it fills.
    pub fn flat(aspect: f32) -> Self {
        let whole = Plane::new([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
        Self { moved: whole, turned: whole, aspect, corners: None }
    }
}

/// One picture put into the next by Transforms: as the compositor draws it into one when an effect
/// after them needs it, and onto the canvas in the end.
struct Drawn {
    into: [u32; 2],
    aspect: f32,
    transforms: Vec<Transform>,
}

impl Drawn {
    fn plane(&self, aspect: f32, transforms: &[Transform]) -> Option<Plane> {
        let corners = super::corners(self.into, &Camera::default(), aspect, transforms)?;
        Some(Plane::new(corners.map(|c| [c[0] / self.into[0] as f32, c[1] / self.into[1] as f32])))
    }
}

/// Where `device`, a Mask or a Transform of `track`, puts what it does at `beat`, for a picture of
/// the track's `aspect` times as wide as high on a `canvas` of so many pixels. None where it is
/// behind the camera, and for a device that is off.
pub fn placing(track: &Track, device: Uid, beat: f64, aspect: f32, canvas: [u32; 2]) -> Option<Placing> {
    let (devices, before) = chain(track);
    // What comes before a plugin is drawn into pictures as big as the track's own.
    let own = [(aspect * 1080.0).round().max(1.0) as u32, 1080];
    let mut drawn: Vec<Drawn> = Vec::new();
    let mut now = Drawn { into: own, aspect, transforms: Vec::new() };
    let mut found = None;
    for (i, d) in devices.iter().enumerate() {
        let into = if i < before { own } else { canvas };
        let effect = effect(track, d, beat, &Heard::default());
        // A Visualizer draws into the frame, which the picture is put into first whatever its shape.
        let framed = matches!(effect, Some((Effect::Visual(_), _)));
        let mut done = |now: &mut Drawn, into: [u32; 2]| {
            if framed || !now.transforms.is_empty() {
                let aspect = into[0] as f32 / into[1] as f32;
                drawn.push(std::mem::replace(now, Drawn { into, aspect, transforms: Vec::new() }));
            }
        };
        if i == before {
            done(&mut now, own);
        }
        now.into = into;
        match effect {
            Some((Effect::Transform(t), _)) => {
                if d.id == device {
                    found = Some((drawn.len(), Some(now.transforms.len())));
                }
                now.transforms.push(t);
            }
            None if !is_plugin(d) => {}
            _ => {
                done(&mut now, into);
                if d.id == device {
                    found = Some((drawn.len(), None));
                }
            }
        }
    }
    if before == devices.len() && !now.transforms.is_empty() {
        drawn.push(std::mem::replace(&mut now, Drawn { into: canvas, aspect: own[0] as f32 / own[1] as f32, transforms: Vec::new() }));
    }
    now.into = canvas;
    drawn.push(now);
    let (first, transform) = found?;
    let whole = |drawn: &[Drawn]| {
        let mut planes = drawn.iter().map(|d| d.plane(d.aspect, &d.transforms));
        planes.next()?.and_then(|p| planes.try_fold(p, |p, next| Some(p.within(&next?))))
    };
    let Some(k) = transform else {
        let plane = whole(&drawn[first..])?;
        return Some(Placing { moved: plane, turned: plane, aspect: drawn[first].aspect, corners: None });
    };
    // A Transform moves across the picture its own is drawn into, as deep in it as it is.
    let at = &drawn[first];
    let frame = at.into[0] as f32 / at.into[1] as f32;
    let (t, after) = (at.transforms[k], &at.transforms[k + 1..]);
    let laid = |own: Transform| {
        let plane = at.plane(frame, &[&[own], after].concat())?;
        match &drawn[first + 1..] {
            [] => Some(plane),
            rest => Some(plane.within(&whole(rest)?)),
        }
    };
    let moved = laid(Transform { position: [0.0, 0.0, t.position[2]], ..Default::default() })?;
    let turned = laid(Transform { position: t.position, rotation: [t.rotation[0], t.rotation[1], 0.0], scale: 1.0 })?;
    let picture = whole(&drawn[first..])?;
    let corners = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].map(|c| picture.lies(c));
    let [Some(a), Some(b), Some(c), Some(d)] = corners else { return None };
    Some(Placing { moved, turned, aspect: frame, corners: Some([a, b, c, d]) })
}

/// The Masks `device` makes one mask with at `beat`, those next to it in the chain with it, after
/// what the track's own effects make of its picture before them. One that is off is one of its own.
pub fn masks(track: &Track, device: Uid, beat: f64, heard: &Heard) -> (Vec<Effect>, Vec<Effect>) {
    let (devices, before) = chain(track);
    let (mut earlier, mut run): (Vec<Effect>, Vec<Effect>) = Default::default();
    let mut found = false;
    for (i, d) in devices.iter().enumerate() {
        let mask = mask_of(track, d, beat).filter(|_| d.is_mask());
        // What another effect or a plugin has made of the picture starts a mask anew.
        let other = effect(track, d, beat, heard).map(|(e, _)| e).filter(|_| mask.is_none());
        let plugins = i == before || is_plugin(d);
        if plugins || other.is_some() {
            if found {
                break;
            }
            earlier.append(&mut run);
            // What plugins make comes to those after them as the track's picture.
            if plugins {
                earlier.clear();
            }
            earlier.extend(other);
        }
        found |= d.id == device;
        run.extend(mask.map(Effect::Mask));
    }
    if found {
        return (earlier, run);
    }
    let alone = track.devices.iter().find(|d| d.id == device && d.is_mask()).and_then(|d| mask_of(track, d, beat));
    (Vec::new(), alone.map(Effect::Mask).into_iter().collect())
}

/// The effect of `device`, one of the compositor's own, at `beat`, after those the compositor runs
/// before it. One that is off comes after none.
pub fn alone(track: &Track, device: Uid, beat: f64, heard: &Heard) -> (Vec<Effect>, Option<Effect>) {
    let (devices, before) = chain(track);
    let effect = |d: &Device| effect(track, d, beat, heard).map(|(e, _)| e);
    match devices.iter().position(|d| d.id == device) {
        // What plugins make comes to those after them as the track's picture.
        Some(at) => (devices[if at < before { 0 } else { before }..at].iter().filter(|d| !is_plugin(d)).filter_map(|d| effect(d)).collect(), effect(devices[at])),
        None => (Vec::new(), track.devices.iter().find(|d| d.id == device).and_then(effect)),
    }
}

/// Gives those among `effects` that take in other tracks' pictures those, each what `of` has for its
/// track.
pub fn give_mattes(effects: &mut [Effect], mut of: impl FnMut(Uid) -> Option<Matte>) {
    for other in effects.iter_mut().filter_map(Effect::other_mut) {
        other.matte = of(other.track).map(Arc::new);
    }
}

/// The built-in effects the compositor runs (those after the last OFX plugin). Every Transform's
/// opacity counts, wherever it is, as fading commutes with the rest.
pub fn look(track: &Track, beat: f64, heard: &Heard) -> Look {
    let (devices, before) = chain(track);
    looks(track, &devices, before, beat, heard)
}

/// What the master's built-in effects do to the whole picture. Plugins don't run there.
pub fn finish(master: &Track, beat: f64, heard: &Heard) -> Look {
    looks(master, &chain(master).0, 0, beat, heard)
}

/// What those of `devices` from the `before`th on do, and how opaque all of them make it.
fn looks(track: &Track, devices: &[&Device], before: usize, beat: f64, heard: &Heard) -> Look {
    let mut opacity = 1.0;
    let mut effects = Vec::new();
    for (i, d) in devices.iter().enumerate() {
        let Some((effect, fade)) = effect(track, d, beat, heard) else { continue };
        opacity *= fade;
        if i >= before {
            effects.push(effect);
        }
    }
    Look { effects, opacity }
}

/// The chain run before the picture is composited, up to its last OFX plugin: each plugin made
/// into a stage by `stage`, the built-in effects between them run in turn. Empty without plugins.
pub fn steps(track: &Track, beat: f64, heard: &Heard, stage: impl Fn(&Device) -> Option<crate::ofx::Stage>) -> Vec<Step> {
    let (devices, before) = chain(track);
    let mut steps = Vec::new();
    let mut effects = Vec::new();
    for d in &devices[..before] {
        if is_plugin(d) {
            if !effects.is_empty() {
                steps.push(Step::Builtin(std::mem::take(&mut effects)));
            }
            steps.extend(stage(d).map(Step::Plugin));
        } else if let Some((effect, _)) = effect(track, d, beat, heard) {
            effects.push(effect);
        }
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{PluginRef, Uid};

    #[test]
    fn built_in_effects_before_a_plugin_run_with_it_and_after_it_in_the_compositor() {
        let mut track = Track::new(Uid(1), "Video", eframe::egui::Color32::WHITE);
        let mut plugin = Device::create("Blur", Uid(3)).unwrap();
        plugin.name = "Glow".into();
        plugin.plugin = Some(PluginRef { format: PluginFormat::Ofx, id: "glow".into(), path: "/glow.ofx.bundle".into(), state: None });
        track.devices = vec![Device::create("Color", Uid(2)).unwrap(), Device::create("Chroma Key", Uid(5)).unwrap(), plugin, Device::create("Blur", Uid(4)).unwrap()];
        let stage = |d: &Device| Some(crate::ofx::Stage { device: d.id, path: "/glow.ofx.bundle".into(), id: "glow".into(), values: Vec::new(), state: None, inputs: Vec::new(), main: None, extras: Vec::new() });
        let steps = steps(&track, 0.0, &Heard::default(), stage);
        assert!(matches!(&steps[..], [Step::Builtin(e), Step::Plugin(s)] if matches!(e[..], [Effect::Grade(_), Effect::Key(_)]) && s.device == Uid(3)), "{steps:?}");
        assert!(matches!(look(&track, 0.0, &Heard::default()).effects[..], [Effect::Blur(_)]));
        track.devices[2].enabled = false;
        assert!(steps_of(&track).is_empty(), "with the plugin off, everything is the compositor's");
        assert!(matches!(look(&track, 0.0, &Heard::default()).effects[..], [Effect::Grade(_), Effect::Key(_), Effect::Blur(_)]));
    }

    fn steps_of(track: &Track) -> Vec<Step> {
        steps(track, 0.0, &Heard::default(), |_| None)
    }

    fn set(track: &mut Track, device: u64, name: &str, value: f32) {
        let d = track.devices.iter_mut().find(|d| d.id == Uid(device)).unwrap();
        let p = d.params.iter_mut().find(|p| p.name == name).unwrap();
        p.value = p.normalize(value);
    }

    fn chained(names: &[&str]) -> Track {
        let mut track = Track::new(Uid(1), "Video", eframe::egui::Color32::WHITE);
        track.devices = names.iter().zip(2..).map(|(name, id)| Device::create(name, Uid(id)).unwrap()).collect();
        track
    }

    #[test]
    fn a_mask_is_as_its_device_is_set() {
        let mut track = chained(&["Mask"]);
        let start = |shape| Mask { shape, combine: Combine::Add, invert: false, position: [0.0; 2], size: [0.6; 2], scale: 1.0, rotation: 0.0, feather: [0.0; 2], expand: 0.0, opacity: 1.0 };
        let mask = |t: &Track| mask_of(t, &t.devices[0], 0.0);
        let Some(got) = mask(&track) else { panic!("a mask") };
        assert_eq!(got.shape, Shape::Ellipse);
        assert!((got.size[0] - 0.6).abs() < 1e-4 && got.feather == [0.0; 2] && got.opacity == 1.0 && got.expand.abs() < 1e-3, "{got:?}, not {:?}", start(Shape::Ellipse));
        for (name, value) in [("Shape", mask::PATH as f32), ("Combine", 1.0), ("Invert", 1.0), ("Points", 0.0), ("Point 2 Curve", 50.0), ("Rotation", 90.0)] {
            set(&mut track, 2, name, value);
        }
        let got = mask(&track).unwrap();
        let Shape::Path(points) = &got.shape else { panic!("{got:?}") };
        assert_eq!((points.len(), got.combine, got.invert), (3, Combine::Subtract, true));
        assert!((points[1].curve - 0.5).abs() < 1e-4 && (points[0].x + 0.5).abs() < 1e-4 && (got.rotation - std::f32::consts::FRAC_PI_2).abs() < 1e-4);
        // Made of a track, it does nothing until there is one.
        set(&mut track, 2, "Shape", mask::TRACK as f32);
        assert!(look(&track, 0.0, &Heard::default()).effects.is_empty());
        track.devices[0].inputs[0].source = Some(Uid(9));
        let mut effects = look(&track, 0.0, &Heard::default()).effects;
        give_mattes(&mut effects, |track| (track == Uid(9)).then(|| Matte { layers: Vec::new(), canvas: [4, 2] }));
        let [Effect::Mask(Mask { shape: Shape::Track(source), .. })] = &effects[..] else { panic!("{effects:?}") };
        assert_eq!(source.other.matte.as_ref().map(|m| m.canvas), Some([4, 2]));
    }

    #[test]
    fn masks_side_by_side_are_one_and_what_is_between_parts_them() {
        let mut track = chained(&["Blur", "Mask", "Mask", "Color", "Mask"]);
        let of = |t: &Track, id: u64| masks(t, Uid(id), 0.0, &Heard::default());
        assert_eq!((of(&track, 3).1.len(), of(&track, 4).1.len(), of(&track, 6).1.len()), (2, 2, 1));
        assert!(matches!(of(&track, 4).0[..], [Effect::Blur(_)]));
        assert!(matches!(of(&track, 6).0[..], [Effect::Blur(_), Effect::Mask(_), Effect::Mask(_), Effect::Grade(_)]));
        track.devices[3].enabled = false;
        assert_eq!(of(&track, 6).1.len(), 3, "with what was between them off");
        track.devices[2].enabled = false;
        assert_eq!((of(&track, 6).1.len(), of(&track, 4).1.len()), (2, 1), "one that is off is alone");
    }

    #[test]
    fn what_comes_after_a_visualizer_is_placed_in_the_frame_it_draws_into() {
        let mut track = Track::new(Uid(1), "Picture", eframe::egui::Color32::WHITE);
        track.devices = [(2, "Visualizer"), (3, "Mask")].map(|(id, name)| Device::create(name, Uid(id)).unwrap()).to_vec();
        let aspect = |track: &Track| placing(track, Uid(3), 0.0, 1.0, [1920, 1080]).unwrap().aspect;
        assert!((aspect(&track) - 16.0 / 9.0).abs() < 1e-3, "over a square picture: {}", aspect(&track));
        track.devices[0].enabled = false;
        assert_eq!(aspect(&track), 1.0);
    }

    #[test]
    fn devices_are_placed_where_the_compositor_draws_what_they_do() {
        let canvas = [960, 540];
        let mut track = chained(&["Mask", "Transform"]);
        for (name, value) in [("X", 40.0), ("Y", -20.0), ("Z", -80.0), ("Scale", 70.0), ("Rotation", 25.0), ("Rotation X", 30.0), ("Rotation Y", -40.0)] {
            set(&mut track, 3, name, value);
        }
        let moves = look(&track, 0.0, &Heard::default()).transforms();
        let corners = super::super::corners(canvas, &Camera::default(), 1.0, &moves).unwrap().map(|c| [c[0] / 960.0, c[1] / 540.0]);
        let close = |a: [f32; 2], b: [f32; 2]| assert!((a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3, "{a:?}, not {b:?}");
        // The mask's picture, before the Transform, is what that moves.
        let placed = placing(&track, Uid(2), 0.0, 1.0, canvas).unwrap();
        assert_eq!(placed.aspect, 1.0);
        close(placed.moved.lies([1.0, 1.0]).unwrap(), corners[2]);
        // The Transform's own: its middle at its X and Y as deep as it is, its corner turned from there.
        let placed = placing(&track, Uid(3), 0.0, 1.0, canvas).unwrap();
        close(placed.corners.unwrap()[2], corners[2]);
        close(placed.moved.lies([0.7, 0.6]).unwrap(), placed.turned.lies([0.5, 0.5]).unwrap());
        let (s, c) = 25f32.to_radians().sin_cos();
        // Half as wide and high as the canvas is high, at its scale.
        let half = 0.7 * 0.5;
        let [x, y] = [half * c - half * s, half * s + half * c];
        close(placed.turned.lies([0.5 + x * 540.0 / 960.0, 0.5 + y]).unwrap(), corners[2]);
        // After it, a mask is on the canvas; and what is drawn there is moved on by a second one.
        let mut track = chained(&["Transform", "Mask", "Transform"]);
        set(&mut track, 2, "X", 50.0);
        set(&mut track, 4, "Scale", 50.0);
        let placed = placing(&track, Uid(3), 0.0, 1.0, canvas).unwrap();
        assert!((placed.aspect - 960.0 / 540.0).abs() < 1e-4);
        close(placed.moved.lies([0.0, 0.0]).unwrap(), [0.25, 0.25]);
        let first = placing(&track, Uid(2), 0.0, 1.0, canvas).unwrap();
        // A quarter of the canvas right of the middle, at half the size: an eighth.
        close(first.turned.lies([0.5, 0.5]).unwrap(), [0.625, 0.5]);
        track.devices[1].enabled = false;
        assert!(placing(&track, Uid(3), 0.0, 1.0, canvas).is_none(), "off, it is nowhere");
    }
}
