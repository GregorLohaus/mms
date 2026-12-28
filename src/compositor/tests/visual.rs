//! The Visualizer's pictures.

use super::*;
use crate::audio::heard::{Heard, Sound};
use crate::model::{Device, Track, Uid, visualizer as v};

const DEVICE: Uid = Uid(9);
const RATE: f64 = 48000.0;

/// `seconds` of a sound as a Visualizer hears it, the first of it at output frame `from`, heard to
/// its end; `at` gives its left and right side by the second.
fn hearing(from: u64, seconds: f64, at: impl Fn(f64) -> [f64; 2]) -> Heard {
    let mut heard = Heard::new(RATE);
    let blocks = (seconds * RATE / 64.0).round() as u64;
    for k in 0..blocks {
        let sides = std::array::from_fn(|i| at((k * 64 + i as u64) as f64 / RATE).map(|s| s as f32));
        heard.sound(&Sound { device: DEVICE, frame: from + (k + 1) * 64, len: 64, sides });
    }
    heard.look(from + blocks * 64);
    heard.place(blocks as f64 * 64.0 / RATE);
    heard
}

fn sine(hz: f64) -> impl Fn(f64) -> [f64; 2] {
    move |t| [(std::f64::consts::TAU * hz * t).sin(); 2]
}

/// Struck twice a second, bright and then low, a little to one side.
fn struck(t: f64) -> [f64; 2] {
    let since = t.rem_euclid(0.5);
    let tone = |hz: f64, fall: f64| (std::f64::consts::TAU * hz * since).sin() * (-since * fall).exp();
    let hit = 0.6 * tone(70.0, 9.0) + 0.3 * tone(900.0, 14.0) + 0.3 * tone(7300.0, 40.0);
    [hit, 0.6 * hit + 0.2 * tone(1350.0, 14.0)]
}

fn visualizer(edits: &[(usize, f32)]) -> Track {
    let mut device = Device::create("Visualizer", DEVICE).unwrap();
    for (index, value) in edits {
        device.params[*index].value = device.params[*index].normalize(*value);
    }
    let mut track = Track::new(Uid(1), "Picture", eframe::egui::Color32::WHITE);
    track.devices.push(device);
    track
}

/// What a Visualizer set by `edits` makes of a frame of `grey` `size` big, hearing `heard`.
fn drawn(c: &mut Compositor, edits: &[(usize, f32)], heard: &Heard, grey: u8, size: [u32; 2]) -> Vec<u8> {
    let effects = look(&visualizer(edits), 0.0, heard).effects;
    c.read(&scene(size, vec![Layer { effects, ..layer(image(1, [grey, grey, grey, 255], size)) }])).unwrap()
}

/// 160 by 90 pixels of it hearing a sine of `hz` at full level, without a glow.
fn visualized(c: &mut Compositor, edits: &[(usize, f32)], hz: f64, grey: u8) -> Vec<u8> {
    drawn(c, &[&[(v::GLOW, 0.0)], edits].concat(), &hearing(0, 0.4, sine(hz)), grey, [160, 90])
}

/// The pixels that are not `grey`, as the left, top, right and bottom they reach.
fn reach(out: &[u8], grey: u8) -> [u32; 4] {
    let mut found = [u32::MAX, u32::MAX, 0, 0];
    for y in 0..90u32 {
        for x in 0..160u32 {
            let p = &out[((y * 160 + x) * 4) as usize..][..3];
            if p.iter().any(|v| v.abs_diff(grey) > 8) {
                found = [found[0].min(x), found[1].min(y), found[2].max(x), found[3].max(y)];
            }
        }
    }
    found
}

/// Every form there is, by its name and what sets it.
fn forms() -> Vec<(String, Vec<(usize, f32)>)> {
    let mut forms: Vec<(String, Vec<(usize, f32)>)> = Vec::new();
    for mode in 0..v::MODES.len() {
        let of = |param: usize, count: usize| if v::used(|i| if i == v::MODE { mode } else { 0 }, param) { count } else { 1 };
        for layout in 0..of(v::LAYOUT, 2) {
            for style in 0..of(v::STYLE, 3) {
                for figure in 0..of(v::FIGURE, 2) {
                    for mirror in 0..of(v::MIRROR, 4) {
                        let set = [(v::MODE, mode), (v::LAYOUT, layout), (v::STYLE, style), (v::FIGURE, figure), (v::MIRROR, mirror)];
                        let name = format!("{} {layout} {style} {figure} {mirror}", v::MODES[mode]);
                        forms.push((name, set.map(|(i, value)| (i, value as f32)).into_iter().chain([(v::HEIGHT, 80.0), (v::TRAIL, 0.4), (v::DRIFT, 40.0), (v::PEAKS, 0.3)]).collect()));
                    }
                }
            }
        }
    }
    forms
}

/// How much two pictures differ, as a mean over their values.
fn apart(a: &[u8], b: &[u8]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a.abs_diff(*b) as f64).sum::<f64>() / a.len() as f64
}

#[test]
fn a_visualizer_draws_its_sound_over_the_picture_or_in_its_place() {
    let Some(mut c) = compositor() else { return };
    let waveform = [(v::MODE, v::WAVEFORM as f32), (v::WIDTH, 50.0), (v::HEIGHT, 50.0), (v::SMOOTH, 0.0), (v::THICKNESS, 20.0)];
    let out = visualized(&mut c, &waveform, 100.0, 60);
    let [left, top, right, bottom] = reach(&out, 60);
    assert!(left.abs_diff(40) <= 2 && right.abs_diff(119) <= 2 && top.abs_diff(22) <= 2 && bottom.abs_diff(67) <= 2, "half the frame: {left} {top} {right} {bottom}");
    assert_eq!(red(&out, 160, 2, 2), 60, "the picture shows round it");
    let hidden = visualized(&mut c, &[&waveform[..], &[(v::PICTURE, v::HIDE as f32)]].concat(), 100.0, 60);
    assert_eq!(red(&hidden, 160, 2, 2), 0, "and is left out");
    // Moved and turned by a quarter, it is as high as it was wide.
    let turned = visualized(&mut c, &[&waveform[..], &[(v::WIDTH, 25.0), (v::X, 50.0), (v::ROTATION, 90.0)]].concat(), 100.0, 60);
    let [left, top, right, bottom] = reach(&turned, 60);
    assert!((left + right).abs_diff(240) <= 3 && (bottom - top).abs_diff(40) <= 3 && (right - left).abs_diff(45) <= 3, "{left} {top} {right} {bottom}");
}

#[test]
fn a_spectrum_stands_up_where_its_sound_is() {
    let Some(mut c) = compositor() else { return };
    let bars = [(v::MODE, v::SPECTRUM as f32), (v::WIDTH, 100.0), (v::HEIGHT, 100.0), (v::BARS, 16.0), (v::LOW, 20.0), (v::HIGH, 20480.0), (v::THICKNESS, 100.0), (v::SMOOTH, 0.0), (v::RANGE, 84.0)];
    let tall = |out: &[u8], x: u32| (0..90).filter(|y| out[((y * 160 + x) * 4) as usize..][..3].iter().any(|v| *v > 20)).count();
    // Of 16 bars over ten octaves, 1131 Hz is in the middle of the tenth.
    let out = visualized(&mut c, &bars, 1131.0, 0);
    let highest = (0..16).max_by_key(|k| tall(&out, k * 10 + 5)).unwrap();
    assert_eq!(highest, 9, "{:?}", (0..16).map(|k| tall(&out, k * 10 + 5)).collect::<Vec<_>>());
    assert!(tall(&out, 95) > 80 && tall(&out, 15) < 5, "{} at it, {} far below it", tall(&out, 95), tall(&out, 15));
    // Mirrored, it goes both ways from the middle.
    let both = visualized(&mut c, &[&bars[..], &[(v::MIRROR, v::UP_AND_DOWN as f32), (v::HEIGHT, 50.0)]].concat(), 1131.0, 0);
    let lit: Vec<u32> = (0..90).filter(|y| both[((y * 160 + 95) * 4 + 2) as usize] > 20).collect();
    assert!((lit[0] + lit[lit.len() - 1]).abs_diff(89) <= 1 && lit.len().abs_diff(44) <= 6, "{lit:?}");
    // To the sides, half as wide on either: the tenth from the middle out.
    let sides = visualized(&mut c, &[&bars[..], &[(v::MIRROR, v::SIDES as f32)]].concat(), 1131.0, 0);
    assert!(tall(&sides, 80 + 47) > 80 && tall(&sides, 80 - 48) > 80 && tall(&sides, 80) < 5);
    // Round a circle, bars from half of it out: the tenth of sixteen lies past the foot.
    let round = visualized(&mut c, &[&bars[..], &[(v::LAYOUT, v::ROUND as f32)]].concat(), 1131.0, 0);
    let angle = 9.5 / 16.0 * std::f32::consts::TAU;
    let at = |r: f32| (80.0 + angle.sin() * r, 45.0 - angle.cos() * r);
    let lit = |(x, y): (f32, f32)| round[(((y as u32) * 160 + x as u32) * 4) as usize..][..3].iter().any(|v| *v > 40);
    assert!(lit(at(26.0)) && lit(at(40.0)) && !lit(at(16.0)), "up from the ring");
    assert!(!lit((80.0, 5.0)), "the lowest, at the top, stay down");
}

#[test]
fn a_pulse_is_as_big_as_its_sound_is_loud() {
    let Some(mut c) = compositor() else { return };
    let mut wide = |gain: f32| {
        let out = visualized(&mut c, &[(v::MODE, v::PULSE as f32), (v::WIDTH, 100.0), (v::HEIGHT, 100.0), (v::GAIN, gain), (v::RINGS, 0.0)], 200.0, 0);
        let [left, _, right, _] = reach(&out, 0);
        right - left + 1
    };
    let sizes = [wide(-24.0), wide(-12.0), wide(0.0)];
    assert!(sizes[0] < sizes[1] && sizes[1] < sizes[2] && sizes[2].abs_diff(90) <= 2, "{sizes:?}");
}

#[test]
fn every_form_goes_by_its_sound_and_rests_without_one() {
    let Some(mut c) = compositor() else { return };
    let size = [320, 180];
    let (loud, later, silent) = (hearing(0, 3.1, struck), hearing(0, 3.3, struck), hearing(0, 3.1, |_| [0.0; 2]));
    let mut nothing = Heard::new(RATE);
    nothing.look((3.1 * RATE) as u64);
    for (name, set) in forms() {
        let still = drawn(&mut c, &set, &silent, 0, size);
        assert!(still == drawn(&mut c, &set, &nothing, 0, size), "{name}: silence is nothing heard");
        let bright = still.chunks(4).filter(|p| p[..3].iter().any(|v| *v > 40)).count();
        assert!(bright < 320 * 180 / 3, "{name}: at rest {bright} pixels are lit");
        let now = drawn(&mut c, &set, &loud, 0, size);
        let moved = (apart(&now, &still), apart(&now, &drawn(&mut c, &set, &later, 0, size)));
        assert!(moved.0 > 0.3 && moved.1 > 0.1, "{name}: {moved:.2?} from rest and a fifth of a second on");
    }
}

#[test]
fn every_form_is_the_same_wherever_playback_began() {
    let Some(mut c) = compositor() else { return };
    let size = [320, 180];
    // The song from its start, looked at now and then, and from its fourth second on by an engine that
    // has long been running, looked at once.
    let mut whole = hearing(0, 10.0, struck);
    for seconds in [9.0, 9.7, 10.0] {
        whole.look((seconds * RATE) as u64);
        whole.place(seconds);
        for (_, set) in forms().iter().step_by(5) {
            look(&visualizer(set), 0.0, &whole);
        }
    }
    let mut part = hearing(7_777_777, 6.0, |t| struck(t + 4.0));
    part.place(10.0);
    for (name, set) in forms() {
        let set = [&set[..], &[(v::HISTORY, 2.0)]].concat();
        let (a, b) = (drawn(&mut c, &set, &whole, 0, size), drawn(&mut c, &set, &part, 0, size));
        let most = a.iter().zip(&b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(apart(&a, &b) < 0.05, "{name}: {:.3} apart, {most} at most", apart(&a, &b));
    }
}

#[test]
fn every_form_looks_the_same_at_any_size() {
    let Some(mut c) = compositor() else { return };
    let heard = hearing(0, 3.1, struck);
    // A large one made smaller is as good as the same as a small one.
    let (small, times) = ([320u32, 180u32], 4u32);
    for (name, set) in forms() {
        let little = drawn(&mut c, &set, &heard, 0, small);
        let large = drawn(&mut c, &set, &heard, 0, small.map(|s| s * times));
        let shrunk: Vec<u8> = (0..small[0] * small[1] * 4)
            .map(|i| {
                let (x, y, k) = (i / 4 % small[0] * times, i / 4 / small[0] * times, i % 4);
                let of = |n: u32| large[(((y + n / times) * small[0] * times + x + n % times) * 4 + k) as usize] as u32;
                ((0..times * times).map(of).sum::<u32>() / (times * times)) as u8
            })
            .collect();
        let differs = apart(&little, &shrunk);
        assert!(differs < 4.0, "{name}: {differs:.2}");
    }
}

/// Draws every built-in preset into the folder `MMS_VISUALIZER_PICTURES`, with what the project
/// opened with plays there at `MMS_VISUALIZER_AT` seconds, to be looked at, and says how long each
/// takes.
#[test]
fn pictures_of_the_presets() {
    let (Ok(dir), Some(mut c)) = (std::env::var("MMS_VISUALIZER_PICTURES"), compositor()) else { return };
    let times: Vec<f64> = std::env::var("MMS_VISUALIZER_AT").unwrap_or("100".into()).split(',').map(|t| t.parse().unwrap()).collect();
    let only = std::env::var("MMS_VISUALIZER_ONLY").unwrap_or_default();
    let size = [1920, 1080];
    for at in times {
        let heard = crate::audio::standing::tests::demo_at(DEVICE, at);
        for preset in crate::presets::built_in("Visualizer").into_iter().filter(|p| p.name.contains(&only)) {
            let mut track = visualizer(&[]);
            preset.apply(&mut track.devices[0]);
            let looked = std::time::Instant::now();
            for _ in 0..10 {
                look(&track, 0.0, &heard);
            }
            let looking = looked.elapsed().as_secs_f64() * 100.0;
            let of = |heard: &Heard| scene(size, vec![Layer { effects: look(&track, 0.0, heard).effects, ..layer(image(1, [0, 0, 0, 255], size)) }]);
            let scene = of(&heard);
            let out = c.read(&scene).unwrap();
            let drawing = std::time::Instant::now();
            for _ in 0..50 {
                c.render(&scene);
            }
            c.gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            println!("{:24} {:6.2} ms on the GPU, {looking:.2} ms before", preset.name, drawing.elapsed().as_secs_f64() * 20.0);
            let picture = eframe::egui::ColorImage::from_rgba_unmultiplied(size.map(|s| s as usize), &out);
            crate::picture::write_png(&std::path::Path::new(&dir).join(format!("{}-{at}.png", preset.name.replace(' ', "-"))), &picture).unwrap();
        }
    }
}
