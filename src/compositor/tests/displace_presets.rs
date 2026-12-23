//! TEMPORARY: writes the Displace's presets and draws each.
use super::*;
use crate::model::{Device, Uid};
use crate::model::displace as d;

fn list() -> Vec<(&'static str, &'static str, Vec<(usize, f32)>)> {
    let (waves, twist, blocks, track) = ((d::SOURCE, 1.0), (d::SOURCE, 2.0), (d::SOURCE, 3.0), (d::SOURCE, 4.0));
    vec![
        ("Heat Haze", "Hot air rising: small quick swirls going up through the picture.", vec![(d::AMOUNT_X, 14.0), (d::AMOUNT_Y, 9.0), (d::SIZE, 90.0), (d::DETAIL, 60.0), (d::SPEED, 0.8), (d::DRIFT, 120.0), (d::ANGLE, -90.0)]),
        ("Underwater", "Seen through slow, wide swells.", vec![(d::AMOUNT_X, 70.0), (d::AMOUNT_Y, 40.0), (d::SIZE, 480.0), (d::DETAIL, 30.0), (d::SPEED, 0.3), (d::DRIFT, 40.0), (d::ANGLE, 15.0)]),
        ("Liquid", "The picture folds and flows as oil does on water, its colours parting a little.", vec![(d::AMOUNT_X, 320.0), (d::AMOUNT_Y, 320.0), (d::SIZE, 700.0), (d::DETAIL, 45.0), (d::SPEED, 0.12), (d::FRINGE, 5.0)]),
        ("Ripples", "Rings run outward from the middle, as from a stone in a pond. Its Centre moves them.", vec![waves, (d::FORM, 1.0), (d::AMOUNT_X, 18.0), (d::AMOUNT_Y, 18.0), (d::SIZE, 120.0), (d::SPEED, 1.0), (d::REACH, 900.0)]),
        ("Flag", "Long waves run across the picture as over a flag, one every two beats.", vec![waves, (d::AMOUNT_X, 10.0), (d::AMOUNT_Y, 36.0), (d::SIZE, 760.0), (d::SPEED, 0.5), (d::ANGLE, 12.0), (d::EDGES, 0.0)]),
        ("Whirlpool", "Turned round its middle, further and further in. Automate the Twist from 0.", vec![twist, (d::TWIST, 300.0), (d::REACH, 720.0)]),
        ("Fisheye", "The middle swells toward you.", vec![twist, (d::TWIST, 0.0), (d::BULGE, 60.0), (d::REACH, 1000.0)]),
        ("Glitch", "Rows and tiles jump aside for a moment at every eighth, their colours apart.", vec![blocks, (d::AMOUNT_X, 240.0), (d::AMOUNT_Y, 0.0), (d::FRINGE, 25.0), (d::SIZE, 160.0), (d::CHANCE, 30.0), (d::HOLD, 60.0)]),
        ("Broken Signal", "Thin rows torn sideways at every sixteenth, as by a bad cable.", vec![blocks, (d::CUT, 0.0), (d::AMOUNT_X, 90.0), (d::AMOUNT_Y, 0.0), (d::FRINGE, 60.0), (d::EDGES, 2.0), (d::SIZE, 60.0), (d::CHANCE, 55.0), (d::DIVISION, 7.0)]),
        ("Shattered", "Broken into tiles that lie a little differently on every beat.", vec![blocks, (d::CUT, 1.0), (d::AMOUNT_X, 70.0), (d::AMOUNT_Y, 70.0), (d::SIZE, 270.0), (d::CHANCE, 100.0), (d::DIVISION, 5.0)]),
        ("Lens Fringe", "Colours part toward the sides, as in a cheap lens; nothing else moves much.", vec![twist, (d::TWIST, 0.0), (d::BULGE, 1.0), (d::REACH, 3000.0), (d::FRINGE, 100.0), (d::EDGES, 1.0)]),
        ("Glass", "Seen through glass in the shape of what another track shows. Choose the track in Moved by.", vec![track, (d::AMOUNT_X, 140.0), (d::AMOUNT_Y, 140.0), (d::MAP, 2.0), (d::SOFTEN, 30.0), (d::FRINGE, 8.0)]),
    ]
}

#[test]
#[ignore]
fn write_displace_presets() {
    for (name, description, set) in list() {
        let mut device = Device::create("Displace", Uid(1)).unwrap();
        for (param, value) in set {
            device.params[param].value = device.params[param].normalize(value);
        }
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("presets/devices/video/displace").join(format!("{}.mmsd", name.to_lowercase().replace(' ', "-")));
        crate::file::preset::save(&crate::presets::Preset { description: description.into(), ..crate::presets::Preset::capture(&device, name) }, &path).unwrap();
    }
}

#[test]
#[ignore]
fn draw_displace_presets() {
    let Some(mut c) = compositor() else { return };
    let photo = super::displace::probe::photo();
    for (name, _, set) in list() {
        let set: Vec<(String, f32)> = set.iter().map(|(p, v)| (d::params()[*p].name.clone(), *v)).collect();
        let set: Vec<(&str, f32)> = set.iter().map(|(n, v)| (n.as_str(), *v)).collect();
        for beat in [2.1, 2.6] {
            let effect = if name == "Glass" { super::displace::by_track(&set[1..], &super::displace::probe::disc(), [960, 540]) } else { super::displace::set_at(&set, beat) };
            let l = Layer { effects: vec![effect], ..layer(photo.clone()) };
            super::displace::probe::save(&format!("preset-{}-{beat}.png", name.to_lowercase().replace(' ', "-")), &c.read(&scene([960, 540], vec![l])).unwrap(), [960, 540]);
        }
    }
}
