use super::*;

mod displace;
mod glow;

pub(super) fn compositor() -> Option<Compositor> {
    match Gpu::headless() {
        Ok(gpu) => Some(Compositor::new(gpu)),
        Err(e) => {
            eprintln!("skipping: {e}");
            None
        }
    }
}

pub(super) fn image(slot: u64, pixel: [u8; 4], size: [u32; 2]) -> Image {
    Image::raw(slot, Arc::new(pixel.repeat((size[0] * size[1]) as usize)), size)
}

pub(super) fn layer(image: Image) -> Layer {
    let aspect = image.size[0] as f32 / image.size[1] as f32;
    Layer { image, blend: None, aspect, effects: Vec::new(), opacity: 1.0 }
}

pub(super) fn scene(size: [u32; 2], layers: Vec<Layer>) -> Scene {
    Scene { size, camera: Camera::default(), layers, finish: None }
}

fn red(out: &[u8], w: u32, x: u32, y: u32) -> u8 {
    out[((y * w + x) * 4) as usize]
}

#[test]
fn layers_fit_scale_and_fade_like_the_2d_compositor() {
    let Some(mut c) = compositor() else { return };
    let grey = layer(image(1, [200, 200, 200, 255], [4, 4]));
    let out = c.read(&scene([8, 4], vec![grey.clone()])).unwrap();
    assert_eq!((red(&out, 8, 0, 0), red(&out, 8, 2, 0), red(&out, 8, 5, 3), red(&out, 8, 6, 3)), (0, 200, 200, 0));
    assert!(out.chunks(4).all(|p| p[3] == 255), "the canvas stays opaque");
    let clear = layer(image(2, [200, 200, 200, 0], [4, 4]));
    assert!(c.read(&scene([8, 4], vec![clear])).unwrap().chunks(4).all(|p| p[..3] == [0, 0, 0]));
    let faded = c.read(&scene([8, 4], vec![Layer { opacity: 0.5, ..grey.clone() }])).unwrap();
    assert!(red(&faded, 8, 3, 1).abs_diff(100) <= 1);
    let small = Layer { effects: vec![Effect::Transform(Transform { scale: 0.5, ..Default::default() })], ..grey };
    let out = c.read(&scene([8, 4], vec![small])).unwrap();
    assert_eq!((red(&out, 8, 2, 0), red(&out, 8, 3, 1), red(&out, 8, 4, 2)), (0, 200, 200));
}

#[test]
fn grading_matches_the_color_and_blur_devices() {
    let Some(mut c) = compositor() else { return };
    let graded = |c: &mut Compositor, grade: Grade| c.read(&scene([2, 2], vec![Layer { effects: vec![Effect::Grade(grade)], ..layer(image(1, [220, 30, 30, 255], [2, 2])) }])).unwrap();
    let neutral = graded(&mut c, Grade::default());
    assert_eq!(&neutral[..4], &[220, 30, 30, 255]);
    let turned = graded(&mut c, Grade { hue: 180.0, ..Default::default() });
    assert!(turned[0] < turned[1] && turned[0] < turned[2], "{:?}", &turned[..3]);
    let gray = graded(&mut c, Grade { saturation: 0.0, ..Default::default() });
    assert!(gray[0].abs_diff(gray[1]) <= 1 && gray[1].abs_diff(gray[2]) <= 1);
    let flat = graded(&mut c, Grade { contrast: -1.0, ..Default::default() });
    assert!(flat[..3].iter().all(|v| v.abs_diff(128) <= 1));
    let dark = graded(&mut c, Grade { brightness: -0.5, ..Default::default() });
    assert!(dark[0].abs_diff(110) <= 1, "{}", dark[0]);

    let (w, h) = (21u32, 1080u32);
    let mut dot = vec![0u8; (w * h * 4) as usize];
    for p in dot.chunks_mut(4) {
        p[3] = 255;
    }
    dot[((540 * w + 10) * 4) as usize] = 255;
    let soft = Layer { effects: vec![Effect::Blur(2.0)], ..layer(Image::raw(3, Arc::new(dot), [w, h])) };
    let out = c.read(&scene([w, h], vec![soft])).unwrap();
    let at = |x: u32, y: u32| red(&out, w, x, y);
    assert!(at(10, 540) < 255 && at(10, 540) > 0 && at(11, 540) > 0 && at(10, 541) > 0 && at(0, 0) == 0);
}

#[test]
fn blend_frames_cross_fade() {
    let Some(mut c) = compositor() else { return };
    let mut l = layer(image(1, [0, 0, 0, 255], [2, 2]));
    l.blend = Some((image(2, [200, 100, 50, 255], [2, 2]), 0.25));
    let out = c.read(&scene([2, 2], vec![l])).unwrap();
    assert!(out[0].abs_diff(50) <= 1 && out[1].abs_diff(25) <= 1, "{:?}", &out[..3]);
}

#[test]
fn the_resting_camera_shows_flat_layers_exactly_where_the_2d_compositor_did() {
    let size = [1920, 1080];
    let flat = Transform { position: [0.5, -0.25, 0.0], rotation: [0.0, 0.0, 0.0], scale: 0.5 };
    let c = corners(size, &Camera::default(), 16.0 / 9.0, &[flat]).unwrap();
    let close = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 0.01 && (a[1] - b[1]).abs() < 0.01;
    assert!(close(c[0], [1440.0 - 480.0, 675.0 - 270.0]) && close(c[2], [1440.0 + 480.0, 675.0 + 270.0]), "{c:?}");
    let rolled = corners(size, &Camera::default(), 1.0, &[Transform { rotation: [0.0, 0.0, 90f32.to_radians()], ..Default::default() }]).unwrap();
    assert!(close(rolled[0], [1500.0, 0.0]), "a positive roll turns clockwise on screen: {rolled:?}");
}

#[test]
fn depth_tilt_and_camera_move_layers_in_3d() {
    let size = [1920, 1080];
    let width = |c: [[f32; 2]; 4]| c[1][0] - c[0][0];
    let at_rest = corners(size, &Camera::default(), 16.0 / 9.0, &[Transform::default()]).unwrap();
    let far = corners(size, &Camera::default(), 16.0 / 9.0, &[Transform { position: [0.0, 0.0, -1.0], ..Default::default() }]).unwrap();
    assert!(width(far) < width(at_rest) * 0.7, "pushed back layers get smaller");
    let turned = corners(size, &Camera::default(), 16.0 / 9.0, &[Transform { rotation: [0.0, 45f32.to_radians(), 0.0], ..Default::default() }]).unwrap();
    let (left, right) = (turned[3][1] - turned[0][1], turned[2][1] - turned[1][1]);
    assert!(width(turned) < width(at_rest) && (left - right).abs() > 50.0, "turning about y foreshortens in perspective: {turned:?}");
    let closer = corners(size, &Camera { position: [0.0, 0.0, -0.5], ..Default::default() }, 16.0 / 9.0, &[Transform::default()]).unwrap();
    assert!(width(closer) > width(at_rest), "moving the camera in enlarges the picture");
    let zoomed = corners(size, &Camera { zoom: 2.0, ..Default::default() }, 16.0 / 9.0, &[Transform::default()]).unwrap();
    assert!((width(zoomed) - 2.0 * width(at_rest)).abs() < 0.5);
    assert!(corners(size, &Camera::default(), 16.0 / 9.0, &[Transform { position: [0.0, 0.0, 2.0], ..Default::default() }]).is_none(), "behind the camera");
}

#[test]
fn a_tilted_layer_renders_as_a_trapezoid() {
    let Some(mut c) = compositor() else { return };
    let (w, h) = (160u32, 90u32);
    let mut l = layer(image(1, [255, 255, 255, 255], [16, 9]));
    l.effects = vec![Effect::Transform(Transform { scale: 0.5, rotation: [0.0, 50f32.to_radians(), 0.0], ..Default::default() })];
    let out = c.read(&scene([w, h], vec![l])).unwrap();
    let column = |x: u32| (0..h).filter(|y| red(&out, w, x, *y) > 128).count();
    let lit: Vec<u32> = (0..w).filter(|x| column(*x) > 0).collect();
    let (first, last) = (*lit.first().unwrap(), *lit.last().unwrap());
    assert!(first > 30 && last < w - 30 && last - first < 70, "the turned layer is narrower than its 80px: {first}..{last}");
    assert!(column(first + 2).abs_diff(column(last - 2)) > 8, "one edge is nearer the camera and taller: {} vs {}", column(first + 2), column(last - 2));
}

/// A picture of `pixels` (rows of RGB) keyed with `key` over a red layer, read back.
fn keyed(c: &mut Compositor, pixels: &[[u8; 3]], width: u32, key: Key) -> Vec<[u8; 3]> {
    let height = pixels.len() as u32 / width;
    let rgba: Vec<u8> = pixels.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect();
    let picture = Layer { effects: vec![Effect::Key(key)], ..layer(Image::raw(2, Arc::new(rgba), [width, height])) };
    let backdrop = layer(image(1, [255, 0, 0, 255], [width, height]));
    let out = c.read(&scene([width, height], vec![backdrop, picture])).unwrap();
    out.chunks(4).map(|p| [p[0], p[1], p[2]]).collect()
}

/// Each colour as a patch of 5 by 5 pixels side by side, keyed over red; the middle of each patch.
fn patches(c: &mut Compositor, colors: &[[u8; 3]], key: Key) -> Vec<[u8; 3]> {
    let width = colors.len() as u32 * 5;
    let pixels: Vec<[u8; 3]> = (0..width * 5).map(|i| colors[(i % width / 5) as usize]).collect();
    let out = keyed(c, &pixels, width, key);
    (0..colors.len()).map(|i| out[(2 * width + i as u32 * 5 + 2) as usize]).collect()
}

const GREEN: [u8; 3] = [0, 177, 64];
const SKIN: [u8; 3] = [224, 172, 140];

#[test]
fn a_green_screen_goes_and_the_person_in_front_of_it_stays() {
    let Some(mut c) = compositor() else { return };
    let hair = [70, 50, 35];
    let blond = [220, 200, 120];
    let white = [240, 240, 240];
    let pixels = [GREEN, SKIN, hair, blond, white, [20, 20, 20]];
    let out = patches(&mut c, &pixels, Key::default());
    assert_eq!(out[0], [255, 0, 0], "the screen shows what is behind it");
    let matte = patches(&mut c, &pixels, Key { matte: true, ..Default::default() });
    // Yellows lean a little from green as any despill leans them; the rest keep their colour.
    for (i, (kept, room)) in [(SKIN, 3), (hair, 3), (blond, 8), (white, 3), ([20, 20, 20], 3)].into_iter().enumerate() {
        let got = out[i + 1];
        assert_eq!(matte[i + 1], [255, 255, 255], "{kept:?} stays whole");
        assert!(got.iter().zip(kept).all(|(a, b)| a.abs_diff(b) <= room), "{kept:?} keeps its colour: {got:?}");
    }
}

#[test]
fn a_blue_screen_keys_as_well() {
    let Some(mut c) = compositor() else { return };
    let blue = [20, 70, 190];
    let key = Key { color: blue.map(|v| v as f32 / 255.0), ..Default::default() };
    let out = patches(&mut c, &[blue, SKIN, [30, 160, 60]], key);
    assert_eq!(out[0], [255, 0, 0]);
    assert!(out[1].iter().zip(SKIN).all(|(a, b)| a.abs_diff(b) <= 3), "{:?}", out[1]);
    assert!(out[2][1] > 120, "a green shirt survives a blue screen: {:?}", out[2]);
}

#[test]
fn edges_half_over_the_screen_are_half_see_through_without_its_green() {
    let Some(mut c) = compositor() else { return };
    let half: [u8; 3] = std::array::from_fn(|i| ((SKIN[i] as u16 + GREEN[i] as u16) / 2) as u8);
    let out = keyed(&mut c, &[half], 1, Key::default())[0];
    // Over red, a half see-through pixel shows red through it.
    assert!(out[0] > 150 && out[0] < 250, "about half see-through: {out:?}");
    assert!(out[1] < out[0], "with no green fringe left: {out:?}");
}

#[test]
fn spill_on_the_person_is_taken_out_keeping_its_brightness() {
    let Some(mut c) = compositor() else { return };
    let spilled = [200, 205, 140];
    let out = keyed(&mut c, &[spilled], 1, Key::default())[0];
    assert!(out[1] < spilled[1] && out[1] <= out[0], "less green: {out:?}");
    let luma = |p: [u8; 3]| 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32;
    assert!((luma(out) - luma(spilled)).abs() < 4.0, "as bright as before: {out:?}");
    let untouched = keyed(&mut c, &[spilled], 1, Key { despill: 0.0, ..Default::default() })[0];
    assert!(untouched.iter().zip(spilled).all(|(a, b)| a.abs_diff(b) <= 2), "no despill leaves it be: {untouched:?}");
}

#[test]
fn clip_black_cleans_up_a_shadowed_screen() {
    let Some(mut c) = compositor() else { return };
    let shadow = [0, 110, 40];
    let out = keyed(&mut c, &[shadow], 1, Key::default())[0];
    assert!(out[0] < 230 && out[1] < 10, "a shadow on the screen is only partly keyed at first, a dark veil without its green: {out:?}");
    let out = keyed(&mut c, &[shadow], 1, Key { clip_black: 0.5, ..Default::default() })[0];
    assert_eq!(out, [255, 0, 0], "clip black takes it all the way");
    let out = keyed(&mut c, &[shadow], 1, Key { strength: 1.7, ..Default::default() })[0];
    assert_eq!(out, [255, 0, 0], "and so does more strength");
    // Over grey, what is left of the shadow must not turn the opposite of green.
    let grey = layer(image(1, [128, 128, 128, 255], [1, 1]));
    let picture = Layer { effects: vec![Effect::Key(Key::default())], ..layer(Image::raw(2, Arc::new(vec![0, 110, 40, 255]), [1, 1])) };
    let out = c.read(&scene([1, 1], vec![grey, picture])).unwrap();
    assert!(out[0] <= out[1] + 2 && out[2] <= out[1] + 2, "no pink fringe: {:?}", &out[..3]);
}

#[test]
fn the_device_starts_as_the_key_does() {
    let d = crate::model::Device::create("Chroma Key", crate::model::Uid(1)).unwrap();
    let mut track = crate::model::Track::new(crate::model::Uid(2), "Key", eframe::egui::Color32::WHITE);
    track.devices.push(d);
    let Some(Effect::Key(key)) = look(&track, 0.0, &Default::default()).effects.first().cloned() else { panic!("a Chroma Key keys") };
    let close = |a: f32, b: f32| (a - b).abs() < 1e-4;
    let want = Key::default();
    assert!(key.color.iter().zip(want.color).all(|(a, b)| close(*a, b)) && close(key.strength, want.strength) && close(key.balance, want.balance));
    assert!(close(key.clip_black, want.clip_black) && close(key.clip_white, want.clip_white) && close(key.despill, want.despill) && !key.matte);
}

#[test]
fn the_matte_can_be_viewed_cropped_shrunk_and_grown() {
    let Some(mut c) = compositor() else { return };
    // A 1080-line picture, so pixels of Shrink are pixels here: the person 20 pixels wide in the middle.
    let (w, h) = (60u32, 1080u32);
    let pixels: Vec<[u8; 3]> = (0..w * h).map(|i| if (20..40).contains(&(i % w)) { SKIN } else { GREEN }).collect();
    let row = |out: &[[u8; 3]]| (0..w as usize).map(|x| out[540 * w as usize + x]).collect::<Vec<_>>();
    let kept = |out: &[[u8; 3]]| row(out).iter().filter(|p| p[1] > 100).count();
    let solid = |out: &[[u8; 3]]| row(out).iter().filter(|p| p[1] > 200).count();
    let matte = keyed(&mut c, &pixels, w, Key { matte: true, ..Default::default() });
    assert_eq!(row(&matte)[30], [255, 255, 255], "white where the picture stays");
    assert_eq!(row(&matte)[5], [0, 0, 0], "black where it goes");
    assert_eq!(kept(&keyed(&mut c, &pixels, w, Key::default())), 20);
    assert_eq!(kept(&keyed(&mut c, &pixels, w, Key { shrink: 3.0, ..Default::default() })), 14, "shrinking chokes each side");
    assert_eq!(solid(&keyed(&mut c, &pixels, w, Key { shrink: -3.0, matte: true, ..Default::default() })), 26, "growing spreads it");
    let cropped = keyed(&mut c, &pixels, w, Key { crop: [0.5, 0.0, 0.0, 0.0], ..Default::default() });
    assert_eq!(kept(&cropped), 10, "the crop takes the left half away");
    let soft = keyed(&mut c, &pixels, w, Key { soften: 2.0, matte: true, ..Default::default() });
    let edge = row(&soft)[20][0];
    assert!(edge > 30 && edge < 230, "softening blurs the edge: {edge}");
}

#[test]
fn a_noisy_screen_keys_clean_as_it_starts() {
    let Some(mut c) = compositor() else { return };
    // Camera noise: each channel of each pixel up to 14 off the screen's colour.
    let mut seed = 7u32;
    let mut noise = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 24) as i32 % 29 - 14
    };
    let (w, h) = (32u32, 32u32);
    let pixels: Vec<[u8; 3]> = (0..w * h).map(|_| GREEN.map(|v| (v as i32 + noise()).clamp(0, 255) as u8)).collect();
    let out = keyed(&mut c, &pixels, w, Key::default());
    let left = out.iter().filter(|p| **p != [255, 0, 0]).count();
    assert_eq!(left, 0, "{left} pixels of the screen stay");
}

#[test]
fn effects_run_in_the_order_of_the_chain() {
    let Some(mut c) = compositor() else { return };
    let grey = Effect::Grade(Grade { saturation: 0.0, ..Default::default() });
    let key = Effect::Key(Key::default());
    let run = |c: &mut Compositor, effects: Vec<Effect>| {
        let width = 10u32;
        let pixels: Vec<u8> = (0..width * 5).flat_map(|i| { let p = if i % width < 5 { GREEN } else { SKIN }; [p[0], p[1], p[2], 255] }).collect();
        let picture = Layer { effects, ..layer(Image::raw(2, Arc::new(pixels), [width, 5])) };
        let out = c.read(&scene([width, 5], vec![layer(image(1, [255, 0, 0, 255], [width, 5])), picture])).unwrap();
        ([out[(2 * 10 + 2) * 4], out[(2 * 10 + 2) * 4 + 1]], [out[(2 * 10 + 7) * 4], out[(2 * 10 + 7) * 4 + 1], out[(2 * 10 + 7) * 4 + 2]])
    };
    let (screen, person) = run(&mut c, vec![key.clone(), grey.clone()]);
    assert_eq!(screen, [255, 0], "keyed first, the screen goes");
    assert!(person[0].abs_diff(person[1]) <= 2 && person[1].abs_diff(person[2]) <= 2, "and what stays is greyed: {person:?}");
    let (screen, _) = run(&mut c, vec![grey, key]);
    assert!(screen[1] > 60, "greyed first, there is no green left to key: {screen:?}");
}

#[test]
fn transforms_in_a_row_move_what_the_last_one_made() {
    let size = [1920, 1080];
    let half = Transform { scale: 0.5, ..Default::default() };
    let right = Transform { position: [0.5, 0.0, 0.0], ..Default::default() };
    let centre = |t: &[Transform]| {
        let c = corners(size, &Camera::default(), 16.0 / 9.0, t).unwrap();
        (c[0][0] + c[2][0]) / 2.0
    };
    assert!((centre(&[half, right]) - 1440.0).abs() < 0.5, "shrunk, then moved a quarter of the canvas");
    assert!((centre(&[right, half]) - 1200.0).abs() < 0.5, "moved, then shrunk toward the middle with the move");
}

#[test]
fn an_effect_after_a_move_works_on_the_moved_picture() {
    let Some(mut c) = compositor() else { return };
    // Moved right by half the canvas, then cropped of its left half: the crop is of the canvas, so
    // the moved picture, in the right half, stays whole.
    let (w, h) = (20u32, 10u32);
    let right = Effect::Transform(Transform { position: [0.5, 0.0, 0.0], scale: 0.5, ..Default::default() });
    let crop = Effect::Key(Key { color: [0.0, 0.0, 1.0], crop: [0.5, 0.0, 0.0, 0.0], ..Default::default() });
    let lit = |c: &mut Compositor, effects: Vec<Effect>| {
        let out = c.read(&scene([w, h], vec![Layer { effects, ..layer(image(1, [200, 200, 200, 255], [w, h])) }])).unwrap();
        out.chunks(4).filter(|p| p[0] > 100).count()
    };
    let whole = lit(&mut c, vec![right.clone()]);
    assert!(whole > 0);
    assert_eq!(lit(&mut c, vec![right.clone(), crop.clone()]), whole, "cropped after the move: nothing of it lies in the left half");
    assert!(lit(&mut c, vec![crop, right]) < whole, "cropped before the move: it lost its left half");
}

#[test]
fn effects_between_plugins_run_on_a_picture_of_their_own() {
    let Some(mut c) = compositor() else { return };
    // Green on the left half, the person on the right.
    let pixels: Vec<u8> = (0..16).flat_map(|i| { let p = if i % 4 < 2 { GREEN } else { SKIN }; [p[0], p[1], p[2], 255] }).collect();
    let picture = Image::raw(9, Arc::new(pixels), [4, 4]);
    let keyed = c.process(&picture, &[Effect::Key(Key::default())]).unwrap();
    assert_eq!(keyed.len(), 4 * 4 * 4);
    assert_eq!((keyed[3], keyed[3 * 4 + 3]), (0, 255), "the key's alpha comes back");
    assert!(keyed[3 * 4..3 * 4 + 3].iter().zip(SKIN).all(|(a, b)| a.abs_diff(b) <= 3), "with what stays as it was: {:?}", &keyed[12..15]);
    let shrunk = c.process(&Image::raw(9, Arc::new([200u8, 200, 200, 255].repeat(64)), [8, 8]), &[Effect::Transform(Transform { scale: 0.5, ..Default::default() })]).unwrap();
    assert_eq!((shrunk[3], shrunk[(4 * 8 + 4) * 4 + 3]), (0, 255), "a move is drawn into the picture: clear at the corner, solid in the middle");
}

fn line(color: [u8; 4], points: &[[f32; 2]]) -> crate::model::Stroke {
    // 108 pixels wide on a 1080-line frame: 10.8 wide on these 108-line pictures, a radius of 5.4.
    crate::model::Stroke::plain(color, 108.0, points.to_vec())
}

fn drawn(c: &mut Compositor, strokes: Vec<crate::model::Stroke>) -> Vec<u8> {
    c.process(&Image { slot: 11, pixels: Pixels::Drawn(Arc::new(strokes)), size: [192, 108] }, &[]).unwrap()
}

#[test]
fn strokes_draw_round_soft_lines_on_a_clear_picture() {
    let Some(mut c) = compositor() else { return };
    let w = 192;
    let px = drawn(&mut c, vec![line([255, 0, 0, 255], &[[0.25, 0.5], [0.75, 0.5]])]);
    let at = |x: usize, y: usize| px[(y * w + x) * 4..(y * w + x) * 4 + 4].to_vec();
    assert_eq!(at(96, 54), [255, 0, 0, 255], "solid on the line");
    assert_eq!(at(96, 54 + 8)[3], 0, "clear beyond it");
    assert_eq!(at(10, 54)[3], 0, "and before it");
    assert!(at(47, 54)[3] > 0 && at(41, 54)[3] == 0, "with a round end");
    assert!((1..255).contains(&at(96, 54 + 5)[3]) || (1..255).contains(&at(96, 54 - 6)[3]), "and a soft edge");
    let dot = drawn(&mut c, vec![line([0, 0, 255, 255], &[[0.5, 0.5]])]);
    assert_eq!(dot[(54 * w + 96) * 4..(54 * w + 96) * 4 + 4], [0, 0, 255, 255], "a single point is a dot");
}

#[test]
fn a_line_never_doubles_up_on_itself() {
    let Some(mut c) = compositor() else { return };
    let w = 192;
    let crossing = drawn(&mut c, vec![line([255, 255, 255, 128], &[[0.25, 0.5], [0.75, 0.5], [0.25, 0.5]])]);
    assert!(crossing[(54 * w + 96) * 4 + 3].abs_diff(128) <= 1, "a see-through line back over itself stays as see-through");
    // A hand-drawn line is many short segments; its soft edge stays as soft as one segment's.
    let one = drawn(&mut c, vec![line([255, 255, 255, 255], &[[0.25, 0.5], [0.75, 0.5]])]);
    let many: Vec<[f32; 2]> = (0..=100).map(|i| [0.25 + 0.5 * i as f32 / 100.0, 0.5]).collect();
    let many = drawn(&mut c, vec![line([255, 255, 255, 255], &many)]);
    for y in 46..62 {
        let (a, b) = (one[(y * w + 96) * 4 + 3], many[(y * w + 96) * 4 + 3]);
        assert!(a.abs_diff(b) <= 1, "row {y}: {a} against {b}");
    }
    // Strokes lie over each other in the order they were drawn.
    let over = drawn(&mut c, vec![line([255, 0, 0, 255], &[[0.25, 0.5], [0.75, 0.5]]), line([0, 0, 255, 255], &[[0.5, 0.2], [0.5, 0.8]])]);
    assert_eq!(over[(54 * w + 96) * 4..(54 * w + 96) * 4 + 4], [0, 0, 255, 255]);
}

#[test]
fn onion_skins_tint_a_frame_keeping_its_shape() {
    let Some(mut c) = compositor() else { return };
    let strokes = Arc::new(vec![line([255, 0, 0, 255], &[[0.25, 0.5], [0.75, 0.5]])]);
    let skin = c.process(&Image { slot: 12, pixels: Pixels::Drawn(strokes), size: [192, 108] }, &[Effect::Tint([0.5, 0.75, 1.0, 0.5])]).unwrap();
    let at = (54 * 192 + 96) * 4;
    assert_eq!(skin[at + 3], 128, "half see-through");
    assert!(skin[at].abs_diff(128) <= 1 && skin[at + 1].abs_diff(191) <= 1 && skin[at + 2] == 255, "in the tint: {:?}", &skin[at..at + 4]);
    assert_eq!(skin[(5 * 192 + 5) * 4 + 3], 0, "and clear where nothing is drawn");
}

#[test]
fn tapered_strokes_thin_toward_their_ends_and_erasers_take_away() {
    let Some(mut c) = compositor() else { return };
    let w = 192;
    let thick = |px: &[u8], x: usize| (0..108).filter(|y| px[(y * w + x) * 4 + 3] > 128).count();
    let tapered = drawn(&mut c, vec![crate::model::Stroke { taper: 1.0, ..line([255, 255, 255, 255], &[[0.1, 0.5], [0.3, 0.5], [0.5, 0.5], [0.7, 0.5], [0.9, 0.5]]) }]);
    let (middle, near_end) = (thick(&tapered, 96), thick(&tapered, 25));
    assert!((10..=12).contains(&middle), "full in the middle: {middle}");
    assert!(near_end > 0 && near_end < middle / 2, "thin near the end: {near_end}");
    // An eraser across a line cuts it in two.
    let cut = drawn(&mut c, vec![line([255, 0, 0, 255], &[[0.25, 0.5], [0.75, 0.5]]), crate::model::Stroke { erase: true, ..line([255, 255, 255, 255], &[[0.5, 0.2], [0.5, 0.8]]) }]);
    assert_eq!(cut[(54 * w + 96) * 4 + 3], 0, "where the eraser went, nothing");
    assert_eq!(cut[(54 * w + 60) * 4..(54 * w + 60) * 4 + 4], [255, 0, 0, 255], "beside it, the line");
}

#[test]
fn a_scene_over_nothing_keeps_what_no_layer_covers_see_through() {
    let Some(mut c) = compositor() else { return };
    let half = Layer { opacity: 0.5, ..layer(image(1, [200, 100, 50, 255], [4, 4])) };
    let out = c.read_clear(&scene([8, 4], vec![half])).unwrap();
    assert_eq!(out[3], 0, "outside the picture, see-through");
    let inside = &out[(8 + 4) * 4..(8 + 4) * 4 + 4];
    assert!(inside[3].abs_diff(128) <= 1 && inside[0].abs_diff(200) <= 2 && inside[1].abs_diff(100) <= 2, "half see-through, its colour kept: {inside:?}");
}

/// What a Visualizer set by `edits` makes of a frame of `grey`, hearing a sine of `hz` at full level:
/// 160 by 90 pixels, over nothing.
fn visualized(c: &mut Compositor, edits: &[(usize, f32)], hz: f32, grey: u8) -> Vec<u8> {
    use crate::audio::heard::{Heard, Sound};
    let id = crate::model::Uid(9);
    let mut device = crate::model::Device::create("Visualizer", id).unwrap();
    for (index, value) in edits {
        device.params[*index].value = device.params[*index].normalize(*value);
    }
    let mut heard = Heard::default();
    for k in 0..300u64 {
        let mono = std::array::from_fn(|i| (std::f32::consts::TAU * hz * (k * 64 + i as u64) as f32 / 48000.0).sin());
        heard.sound(&Sound { device: id, frame: (k + 1) * 64, len: 64, mono });
    }
    heard.look(300 * 64);
    let mut track = crate::model::Track::new(crate::model::Uid(1), "Picture", eframe::egui::Color32::WHITE);
    track.devices.push(device);
    let effects = look(&track, 0.0, &heard).effects;
    c.read(&scene([160, 90], vec![Layer { effects, ..layer(image(1, [grey, grey, grey, 255], [160, 90])) }])).unwrap()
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

#[test]
fn a_visualizer_draws_its_sound_over_the_picture_or_in_its_place() {
    use crate::model::visualizer as v;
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
    use crate::model::visualizer as v;
    let Some(mut c) = compositor() else { return };
    let bars = [(v::MODE, v::SPECTRUM as f32), (v::WIDTH, 100.0), (v::HEIGHT, 100.0), (v::BARS, 16.0), (v::LOW, 20.0), (v::HIGH, 20480.0), (v::THICKNESS, 100.0), (v::SMOOTH, 0.0)];
    let tall = |out: &[u8], x: u32| (0..90).filter(|y| out[((y * 160 + x) * 4) as usize..][..3].iter().any(|v| *v > 20)).count();
    // Of 16 bars over ten octaves, 1131 Hz is in the middle of the tenth.
    let out = visualized(&mut c, &bars, 1131.0, 0);
    let highest = (0..16).max_by_key(|k| tall(&out, k * 10 + 5)).unwrap();
    assert_eq!(highest, 9, "{:?}", (0..16).map(|k| tall(&out, k * 10 + 5)).collect::<Vec<_>>());
    assert!(tall(&out, 95) > 80 && tall(&out, 15) < 5, "{} at it, {} far below it", tall(&out, 95), tall(&out, 15));
    // Mirrored, it goes both ways from the middle.
    let both = visualized(&mut c, &[&bars[..], &[(v::MIRROR, 1.0), (v::HEIGHT, 50.0)]].concat(), 1131.0, 0);
    let lit: Vec<u32> = (0..90).filter(|y| both[((y * 160 + 95) * 4 + 2) as usize] > 20).collect();
    assert!((lit[0] + lit[lit.len() - 1]).abs_diff(89) <= 1 && lit.len().abs_diff(44) <= 6, "{lit:?}");
    // Round a circle, bars from half of it out: the tenth of sixteen lies past the foot.
    let round = visualized(&mut c, &[&bars[..], &[(v::MODE, v::CIRCLE as f32)]].concat(), 1131.0, 0);
    let angle = 9.5 / 16.0 * std::f32::consts::TAU;
    let at = |r: f32| (80.0 + angle.sin() * r, 45.0 - angle.cos() * r);
    let lit = |(x, y): (f32, f32)| round[(((y as u32) * 160 + x as u32) * 4) as usize..][..3].iter().any(|v| *v > 40);
    assert!(lit(at(26.0)) && lit(at(40.0)) && !lit(at(16.0)), "up from the ring");
    assert!(!lit((80.0, 5.0)), "the lowest, at the top, stay down");
}

#[test]
fn a_pulse_is_as_big_as_its_sound_is_loud() {
    use crate::model::visualizer as v;
    let Some(mut c) = compositor() else { return };
    let mut wide = |gain: f32| {
        let out = visualized(&mut c, &[(v::MODE, v::PULSE as f32), (v::WIDTH, 100.0), (v::HEIGHT, 100.0), (v::GAIN, gain)], 200.0, 0);
        let [left, _, right, _] = reach(&out, 0);
        right - left + 1
    };
    let sizes = [wide(-24.0), wide(-12.0), wide(0.0)];
    assert!(sizes[0] < sizes[1] && sizes[1] < sizes[2] && sizes[2].abs_diff(90) <= 2, "{sizes:?}");
}

#[test]
fn effects_draw_into_the_textures_of_the_frame_before() {
    let Some(mut c) = compositor() else { return };
    let effects = vec![Effect::Blur(20.0), Effect::Key(Key { shrink: 2.0, soften: 3.0, ..Default::default() }), Effect::Grade(Grade { hue: 40.0, ..Default::default() })];
    let picture = Layer { effects, ..layer(image(1, [90, 60, 200, 255], [64, 36])) };
    c.read(&scene([64, 36], vec![picture.clone()])).unwrap();
    let kept = c.passes.pooled();
    assert!((1..=3).contains(&kept), "an effect's picture and two textures in turn do for any number of passes: {kept}");
    for _ in 0..5 {
        c.render(&scene([64, 36], vec![picture.clone()]));
    }
    assert_eq!(c.passes.pooled(), kept, "and for every frame after");
    for _ in 0..100 {
        c.render(&scene([64, 36], vec![layer(image(1, [90, 60, 200, 255], [64, 36]))]));
    }
    assert_eq!(c.passes.pooled(), 0, "with no effect left they go");
}
