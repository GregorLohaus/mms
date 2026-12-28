//! What the Glow promises, measured in the pictures it makes.

use super::*;
use crate::model::{Device, Track, Uid};
use eframe::egui::ecolor::linear_from_gamma;

/// The Glow of a device set to `set`, by its parameters' names, the rest as it starts.
fn glow(set: &[(&str, f32)]) -> Effect {
    let mut device = Device::create("Glow", Uid(1)).unwrap();
    for (name, v) in set {
        let p = device.params.iter_mut().find(|p| p.name == *name).unwrap();
        p.value = p.normalize(*v);
    }
    let mut track = Track::new(Uid(2), "Glow", eframe::egui::Color32::WHITE);
    track.devices.push(device);
    look(&track, 0.0, &Default::default()).effects.remove(0)
}

const ALONE: (&str, f32) = ("View", 1.0);

/// A picture with round lights in it, each `(x, y, radius, colour)` in pixels, its edge a pixel soft.
fn lights(size: [u32; 2], ground: [u8; 3], lights: &[(f32, f32, f32, [u8; 3])]) -> Image {
    let pixels = (0..size[0] * size[1]).flat_map(|i| {
        let (x, y) = ((i % size[0]) as f32 + 0.5, (i / size[0]) as f32 + 0.5);
        let mut c = ground.map(f32::from);
        for (cx, cy, r, color) in lights {
            let cover = (r - (x - cx).hypot(y - cy) + 0.5).clamp(0.0, 1.0);
            for (a, b) in c.iter_mut().zip(color) {
                *a += (*b as f32 - *a) * cover;
            }
        }
        [c[0].round() as u8, c[1].round() as u8, c[2].round() as u8, 255]
    });
    Image::raw(1, Arc::new(pixels.collect()), size)
}

/// A picture through `effects`, in a frame of its own size.
fn seen(c: &mut Compositor, image: &Image, effects: Vec<Effect>) -> Vec<u8> {
    c.read(&scene(image.size, vec![Layer { effects, ..layer(image.clone()) }])).unwrap()
}

/// The light of the pixel at `x`, `y`: how much of each colour, 0..1.
fn light(out: &[u8], w: u32, x: u32, y: u32) -> [f32; 3] {
    let at = ((y * w + x) * 4) as usize;
    [0, 1, 2].map(|k| linear_from_gamma(out[at + k] as f32 / 255.0))
}

/// Whether two pictures are the same but for the last bit, which GPUs round each their own way where a
/// pass goes over a pixel without changing it.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 1)
}

const WHITE: [u8; 3] = [255; 3];

#[test]
fn a_light_glows_over_what_is_around_it_and_the_rest_stays_as_it_is() {
    let Some(mut c) = compositor() else { return };
    let (w, h) = (640u32, 360u32);
    let picture = lights([w, h], [40, 44, 50], &[(200.0, 180.0, 12.0, WHITE)]);
    let as_it_is = seen(&mut c, &picture, vec![]);
    let out = seen(&mut c, &picture, vec![glow(&[("Radius", 90.0)])]);
    let at = |x: u32| light(&out, w, x, 180)[1] - light(&as_it_is, w, x, 180)[1];
    assert!(at(216) > 0.03 && at(216) > at(230) && at(230) > at(250) && at(250) > 0.0, "{} {} {}", at(216), at(230), at(250));
    // Nothing of it is left ten times as far as it reaches (30 pixels of these 360 lines).
    let far = |x: usize, y: usize| (y * w as usize + x) * 4;
    assert!(same(&out[far(520, 20)..far(640, 20)], &as_it_is[far(520, 20)..far(640, 20)]), "far from it nothing changes");
    // Where nothing is bright enough, and at no intensity, nothing changes.
    let mut seed = 3u32;
    let dim: Vec<u8> = (0..w * h * 4).map(|i| { seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); if i % 4 == 3 { 255 } else { (seed >> 24) as u8 % 76 } }).collect();
    let dim = Image::raw(1, Arc::new(dim), [w, h]);
    assert!(same(&seen(&mut c, &dim, vec![glow(&[])]), &seen(&mut c, &dim, vec![])), "under the knee nothing glows");
    assert!(same(&seen(&mut c, &picture, vec![glow(&[("Intensity", 0.0)])]), &as_it_is));
}

#[test]
fn an_even_picture_glows_evenly_as_much_as_the_threshold_lets_it() {
    let Some(mut c) = compositor() else { return };
    let (w, h) = (161u32, 91u32);
    for (threshold, knee) in [(60.0, 50.0), (0.0, 0.0), (80.0, 0.0), (90.0, 100.0)] {
        let set = [("Threshold", threshold), ("Knee", knee), ("Radius", 400.0), ALONE];
        let effect = glow(&set);
        let Effect::Glow(device) = effect.clone() else { panic!() };
        for v in [30u8, 90, 140, 170, 210, 240, 255] {
            let out = seen(&mut c, &Image::raw(1, Arc::new([v, v, v, 255].repeat((w * h) as usize)), [w, h]), vec![effect.clone()]);
            let want = device.over(v as f32 / 255.0) * 255.0;
            // In its corners and at its edges too.
            for (x, y) in [(0, 0), (80, 45), (160, 0), (160, 90), (0, 45)] {
                let got = out[((y * w + x) * 4) as usize] as f32;
                assert!((got - want).abs() <= 1.6, "threshold {threshold}, knee {knee}: {v} glows {got} at {x}, {y}, not {want}");
            }
        }
    }
}

#[test]
fn it_looks_the_same_at_any_size() {
    let Some(mut c) = compositor() else { return };
    for set in [vec![("Radius", 60.0)], vec![("Radius", 300.0)], vec![("Radius", 90.0), ("Stretch", 70.0), ("Angle", 30.0)]] {
        let set: Vec<_> = set.into_iter().chain([ALONE, ("Intensity", 300.0), ("Tint", 0.0)]).collect();
        let along = |c: &mut Compositor, lines: u32| -> Vec<f32> {
            let k = lines as f32 / 1080.0;
            let size = [lines * 16 / 9, lines];
            let out = seen(c, &lights(size, [0; 3], &[(700.0 * k, 500.0 * k, 30.0 * k, WHITE)]), vec![glow(&set)]);
            (0..12).map(|i| light(&out, size[0], ((700 + i * 40) as f32 * k) as u32, ((500 + i * 20) as f32 * k) as u32)[0]).collect()
        };
        let full = along(&mut c, 1080);
        for lines in [360, 540, 720, 1440] {
            for (i, (a, b)) in full.iter().zip(along(&mut c, lines)).enumerate() {
                assert!((a - b).abs() < 0.012 + 0.06 * a, "{set:?} on {lines} lines: {b} for {a} at {i}");
            }
        }
    }
}

#[test]
fn a_small_light_moving_by_less_than_a_pixel_doesnt_flicker() {
    let Some(mut c) = compositor() else { return };
    let (w, h) = (320u32, 180u32);
    for set in [vec![("Radius", 80.0)], vec![("Radius", 80.0), ("Stretch", 60.0), ("Angle", 20.0)]] {
        let effect = glow(&[set.clone(), vec![ALONE, ("Intensity", 1000.0)]].concat());
        let sums: Vec<f32> = (0..24).map(|i| {
            let x = 150.0 + i as f32 * 0.37;
            let out = seen(&mut c, &lights([w, h], [0; 3], &[(x, 90.0 + i as f32 * 0.21, 1.5, WHITE)]), vec![effect.clone()]);
            (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| light(&out, w, x, y)[1]).sum()
        }).collect();
        // Its own light, by how its edges fall on the pixels, isn't quite even either.
        let own: Vec<f32> = (0..24).map(|i| {
            let out = seen(&mut c, &lights([w, h], [0; 3], &[(150.0 + i as f32 * 0.37, 90.0 + i as f32 * 0.21, 1.5, WHITE)]), vec![]);
            (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| light(&out, w, x, y)[1]).sum()
        }).collect();
        let swing = |v: &[f32]| v.iter().copied().fold(0f32, f32::max) / v.iter().copied().fold(f32::MAX, f32::min);
        assert!(swing(&sums) < swing(&own) + 0.12, "{set:?}: the glow goes up and down by {}, the light by {}", swing(&sums), swing(&own));
    }
}

#[test]
fn a_wide_faint_glow_has_no_bands() {
    let Some(mut c) = compositor() else { return };
    let (w, h) = (1280u32, 720u32);
    let out = seen(&mut c, &lights([w, h], [0; 3], &[(640.0, 360.0, 60.0, WHITE)]), vec![glow(&[("Radius", 500.0), ALONE])]);
    let row: Vec<u8> = (760..1200).map(|x| out[((360 * w + x) * 4) as usize]).collect();
    let steps = row[0] as f32 - row[row.len() - 1] as f32;
    assert!(steps > 20.0, "it falls off over {steps} steps of 8 bits");
    // A band is a stretch of one value, then of the next: there, what is around a place averages to
    // something else close by than further out. In a slope with grain over it, it doesn't.
    let mean = |x: u32, by: u32| (x - by..=x + by).flat_map(|x| (340..=380).map(move |y| (x, y))).map(|(x, y)| out[((y * w + x) * 4) as usize] as f32).sum::<f32>() / ((2 * by + 1) * 41) as f32;
    let off = (800..1180).map(|x| (mean(x, 1) - mean(x, 14)).abs()).fold(0f32, f32::max);
    let slope = (row[0] as f32 - row[row.len() - 1] as f32) / row.len() as f32;
    assert!(slope < 0.2, "each value lasts five pixels and more: {slope} a pixel");
    assert!(off < 0.2, "{off} of a step off the slope");
}

#[test]
fn it_reaches_over_what_is_see_through_and_covers_what_is_behind() {
    let Some(mut c) = compositor() else { return };
    let strokes = Arc::new(vec![crate::model::Stroke::plain([90, 220, 255, 255], 40.0, vec![[0.3, 0.5], [0.7, 0.5]])]);
    let drawn = Image { slot: 4, pixels: Pixels::Drawn(strokes), size: [640, 360] };
    let effect = glow(&[("Threshold", 0.0), ("Intensity", 300.0)]);
    let at = |px: &[u8], x: usize, y: usize| <[u8; 4]>::try_from(&px[(y * 640 + x) * 4..][..4]).unwrap();
    // As a picture for a plugin or a film with an alpha: the light is there, and its colour.
    let out = c.process(&drawn, std::slice::from_ref(&effect)).unwrap();
    let (line, near, far) = (at(&out, 320, 180), at(&out, 320, 200), at(&out, 320, 20));
    assert_eq!(line[3], 255);
    assert!(near[3] > 60 && near[3] < 250 && near[2] > 240 && near[2] > near[1] && near[1] > near[0], "around the line it is see-through, in its colour at full: {near:?}");
    assert!(far[3] < near[3] / 4, "and less and less: {far:?}");
    // Over another picture it shines, and a keyed-out part of a picture glows no more than a clear one.
    let over = |c: &mut Compositor, effects: Vec<Effect>| c.read(&scene([640, 360], vec![layer(image(9, [60, 60, 60, 255], [16, 9])), Layer { effects, ..layer(drawn.clone()) }])).unwrap();
    let (bare, lit) = (over(&mut c, vec![]), over(&mut c, vec![effect]));
    assert_eq!(at(&bare, 320, 200)[2], 60);
    assert!(at(&lit, 320, 200)[2] > 120 && at(&lit, 320, 200)[0] < 100, "{:?}", at(&lit, 320, 200));
    let green = lights([640, 360], GREEN, &[(320.0, 180.0, 20.0, WHITE)]);
    let keyed = c.process(&green, &[Effect::Key(Key::default()), glow(&[("Threshold", 0.0)])]).unwrap();
    let around = at(&keyed, 320, 210);
    assert!(around[3] > 20 && around[1] <= around[0].saturating_add(8), "white light round the keyed ball, none of the screen's green: {around:?}");
}

/// How far a glow alone spreads along the way it spreads furthest and across it, and which way that
/// is in degrees, clockwise.
fn spread(out: &[u8], w: u32) -> (f32, f32, f32) {
    let (mut sum, mut x1, mut y1) = (0f64, 0f64, 0f64);
    let lit: Vec<(f64, f64, f64)> = out.chunks(4).enumerate().map(|(i, p)| ((i as u32 % w) as f64, (i as u32 / w) as f64, linear_from_gamma(p[1] as f32 / 255.0) as f64)).filter(|p| p.2 > 0.0).collect();
    for (x, y, v) in &lit {
        (sum, x1, y1) = (sum + v, x1 + x * v, y1 + y * v);
    }
    let (x1, y1) = (x1 / sum, y1 / sum);
    let (mut xx, mut yy, mut xy) = (0f64, 0f64, 0f64);
    for (x, y, v) in &lit {
        (xx, yy, xy) = (xx + (x - x1).powi(2) * v / sum, yy + (y - y1).powi(2) * v / sum, xy + (x - x1) * (y - y1) * v / sum);
    }
    let (half, apart) = ((xx + yy) / 2.0, (((xx - yy) / 2.0).powi(2) + xy * xy).sqrt());
    ((half + apart).sqrt() as f32, (half - apart).max(0.0).sqrt() as f32, ((2.0 * xy).atan2(xx - yy) / 2.0).to_degrees() as f32)
}

#[test]
fn a_stretched_glow_is_a_streak_the_way_its_angle_says() {
    let Some(mut c) = compositor() else { return };
    let (w, h) = (960u32, 960u32);
    let dot = lights([w, h], [0; 3], &[(480.0, 480.0, 8.0, WHITE)]);
    let mut run = |stretch: f32, angle: f32| {
        let out = seen(&mut c, &dot, vec![glow(&[("Radius", 60.0), ("Intensity", 300.0), ("Stretch", stretch), ("Angle", angle), ALONE])]);
        let light: f32 = (0..w * h).map(|i| linear_from_gamma(out[i as usize * 4 + 1] as f32 / 255.0)).sum();
        (spread(&out, w), light)
    };
    let ((long, wide, _), round) = run(0.0, 0.0);
    assert!(long / wide < 1.05, "round to start with: {long} by {wide}");
    for angle in [0.0f32, 25.0, -60.0, 90.0] {
        let ((long, wide, turned), light) = run(50.0, angle);
        assert!((3.0..8.0).contains(&(long / wide)), "at half stretch {long} by {wide}");
        let off = (turned - angle + 90.0).rem_euclid(180.0) - 90.0;
        assert!(off.abs() < 1.5, "asked for {angle}°, it runs at {turned}°");
        assert!((light / round - 1.0).abs() < 0.12, "with as much light as the round one: {light} for {round}");
    }
    let ((long, wide, _), _) = run(100.0, 0.0);
    assert!(long / wide > 12.0, "a thin line at full: {long} by {wide}");
}

#[test]
fn its_colour_can_be_paler_or_another() {
    let Some(mut c) = compositor() else { return };
    let red = lights([320, 180], [0; 3], &[(160.0, 90.0, 10.0, [255, 30, 20])]);
    let mut near = |set: &[(&str, f32)]| light(&seen(&mut c, &red, vec![glow(&[set, &[("Intensity", 300.0)]].concat())]), 320, 160, 106);
    let own = near(&[]);
    assert!(own[0] > 0.05 && own[1] < own[0] * 0.05, "in the light's own colour to start: {own:?}");
    let grey = near(&[("Saturation", 0.0)]);
    assert!(grey.iter().all(|v| (v - grey[0]).abs() < 0.01) && grey[0] > 0.01, "white of a red light: {grey:?}");
    let blue = near(&[("Tint", 100.0), ("Tint Hue", 240.0)]);
    assert!((blue[2] - own[0]).abs() < 0.02 && blue[0] < 0.005 && blue[1] < 0.005, "as bright, in blue: {blue:?}");
    let half = near(&[("Tint", 50.0), ("Tint Hue", 240.0)]);
    assert!((half[2] - own[0] / 2.0).abs() < 0.02 && (half[0] - own[0] / 2.0).abs() < 0.02, "half of each: {half:?}");
}

#[test]
fn lighten_is_no_brighter_than_screen_nor_screen_than_add() {
    let Some(mut c) = compositor() else { return };
    let picture = lights([320, 180], [110, 120, 130], &[(160.0, 90.0, 20.0, WHITE)]);
    let [add, screen, lighten] = [0.0, 1.0, 2.0].map(|blend| {
        let out = seen(&mut c, &picture, vec![glow(&[("Blend", blend), ("Intensity", 300.0)])]);
        light(&out, 320, 160, 114)[1]
    });
    let own = linear_from_gamma(120.0 / 255.0);
    assert!(own < lighten && lighten + 0.02 < screen && screen + 0.02 < add, "{own} under {lighten}, {screen}, {add}");
    let light = add - own;
    assert!((screen - (own + light - own * light)).abs() < 0.01 && (lighten - light.max(own)).abs() < 0.01, "of one light");
}

#[test]
fn behind_a_picture_it_shows_only_where_that_is_see_through() {
    let Some(mut c) = compositor() else { return };
    let green = lights([320, 180], GREEN, &[(160.0, 90.0, 30.0, [200, 170, 150])]);
    let keyed = c.process(&green, &[Effect::Key(Key::default())]).unwrap();
    let out = c.process(&green, &[Effect::Key(Key::default()), glow(&[("Blend", 3.0), ("Threshold", 0.0), ("Intensity", 300.0)])]).unwrap();
    let row = |px: &[u8], x: std::ops::Range<usize>| px[(90 * 320 + x.start) * 4..(90 * 320 + x.end) * 4].to_vec();
    assert!(same(&row(&out, 133..187), &row(&keyed, 133..187)), "the ball is as it was");
    assert!(row(&keyed, 194..195)[3] == 0 && row(&out, 194..195)[3] > 40, "and has light round it: {:?}", row(&out, 194..195));
}

#[test]
fn a_glow_between_two_frames_is_of_both() {
    let Some(mut c) = compositor() else { return };
    let ball = |x: f32| Image { slot: 1 + x as u64, ..lights([320, 180], [0; 3], &[(x, 90.0, 10.0, WHITE)]) };
    let picture = Layer { blend: Some((ball(220.0), 0.5)), effects: vec![glow(&[("Threshold", 0.0), ("Intensity", 300.0)])], ..layer(ball(100.0)) };
    let out = c.read(&scene([320, 180], vec![picture])).unwrap();
    let (left, right) = (light(&out, 320, 100, 106)[1], light(&out, 320, 219, 106)[1]);
    assert!(left > 0.01 && (left - right).abs() < 0.1 * left, "{left} and {right}");
}

#[test]
fn a_streak_turning_as_it_plays_fills_no_memory() {
    let Some(mut c) = compositor() else { return };
    let picture = lights([640, 360], [0; 3], &[(320.0, 180.0, 10.0, WHITE)]);
    let mut most = 0;
    for i in 0..180 {
        let effects = vec![glow(&[("Stretch", 30.0 + 20.0 * (i as f32 / 20.0).sin()), ("Angle", i as f32 - 90.0)])];
        c.render(&scene([640, 360], vec![Layer { effects, ..layer(picture.clone()) }]));
        // Drawn without a graphics card, frames nobody waits for pile up, and wgpu gives up on them at the end.
        c.gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        most = most.max(c.passes.pooled());
    }
    assert!(most < 60, "{most} textures at once");
}
