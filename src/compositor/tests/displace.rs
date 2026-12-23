use super::super::other::Matte;
use super::*;
use crate::model::{Device, Track, Uid};

/// A Displace set so, by its parameters' names in their own units, as it is at `beat`.
pub fn set_at(set: &[(&str, f32)], beat: f64) -> Effect {
    let mut d = Device::create("Displace", Uid(1)).unwrap();
    for (name, v) in set {
        let p = d.params.iter_mut().find(|p| p.name == *name).unwrap_or_else(|| panic!("no {name}"));
        p.value = p.normalize(*v);
    }
    d.inputs[0].source = Some(Uid(9));
    let mut track = Track::new(Uid(2), "Displace", eframe::egui::Color32::WHITE);
    track.devices.push(d);
    look(&track, beat).effects[0].clone()
}

/// One moved by a track that shows `picture` on a canvas `size` big.
pub fn by_track(set: &[(&str, f32)], picture: &Image, size: [u32; 2]) -> Effect {
    let mut effects = [set_at(&[&[("Source", 4.0)][..], set].concat(), 0.0)];
    let shown = Layer { aspect: picture.size[0] as f32 / picture.size[1] as f32, image: Image { slot: 7, ..picture.clone() }, ..layer(picture.clone()) };
    look::give_mattes(&mut effects, |track| (track == Uid(9)).then(|| Matte { layers: vec![shown.clone()], canvas: size }));
    let [effect] = effects;
    effect
}

/// How far the shader moves each pixel of a picture `size` big, right and down in pixels of a
/// 1080-line one.
fn movement(c: &Compositor, effect: Effect, size: [u32; 2]) -> Vec<[f32; 2]> {
    let Effect::Displace(displace) = &effect else { panic!("{effect:?}") };
    let picture = {
        let frame = c.passes.frame(size, Depth::Picture);
        Picture { a: frame.clone(), b: frame, mix: 0.0, size, aspect: size[0] as f32 / size[1] as f32, premultiplied: true }
    };
    let shader = c.passes.shader("moved", concat!(include_str!("../displace.wgsl"), "\n@fragment fn fs_moved(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> { return vec4<f32>(moved(at.xy * displace.picture.xy / displace.picture.zw), 0.0, 1.0); }"));
    let moved = c.passes.fragment(&shader, "fs_moved", 2, Depth::Light);
    let mut encoder = c.gpu.device.create_command_encoder(&Default::default());
    let map = c.moves(&mut encoder, &picture, displace, &Camera::default()).unwrap_or_else(|| picture.a.clone());
    let frame = c.passes.run(&mut encoder, &moved, &displace.numbers(&picture), &[&picture.a, &map], size);
    c.passes.submit(encoder);
    super::super::passes::tests::texels(&c.passes, &frame).iter().map(|t| [t[0], t[1]]).collect()
}

/// How far on the whole, and at the furthest.
fn far(moved: &[[f32; 2]]) -> [f32; 2] {
    let square: f32 = moved.iter().map(|m| m[0] * m[0]).sum::<f32>() / moved.len() as f32;
    [square.sqrt(), moved.iter().map(|m| m[0].abs()).fold(0.0, f32::max)]
}

/// A picture with something of every size in it, `n` times 16 by 9 pixels big: the same one at any size.
fn varied(n: u32) -> Image {
    let (w, h) = (16 * n, 9 * n);
    let pixel = |i: u32| {
        let (x, y) = (((i % w) as f32 + 0.5) / h as f32, ((i / w) as f32 + 0.5) / h as f32);
        let wave = |a: f32, b: f32| ((a * x + b * y).sin() * 0.5 + 0.5) * 255.0;
        [wave(9.0, 4.0), wave(-7.0, 21.0), wave(31.0, -17.0), 255.0].map(|v| v.round() as u8)
    };
    Image::raw(1, Arc::new((0..w * h).flat_map(pixel).collect()), [w, h])
}

fn through(c: &mut Compositor, image: &Image, effect: Effect) -> Vec<u8> {
    c.process(image, &[effect]).unwrap()
}

#[test]
fn what_isnt_moved_is_untouched() {
    let Some(mut c) = compositor() else { return };
    let picture = varied(20);
    let Pixels::Raw(before) = &picture.pixels else { unreachable!() };
    for rest in [
        &[("Amount X", 0.0), ("Amount Y", 0.0)][..],
        &[("Source", 2.0), ("Twist", 0.0)],
        &[("Source", 3.0), ("Chance", 0.0), ("Fringe", 80.0)],
        &[("Source", 3.0), ("Hold", 25.0)],
    ] {
        // A third into an eighth.
        let effect = set_at(rest, 8.0 + 0.5 / 3.0);
        assert!(matches!(&effect, Effect::Displace(d) if !d.moves()), "{rest:?}");
        assert!(through(&mut c, &picture, effect) == **before, "{rest:?}");
    }
    // Beyond a twist's reach, too, to the bit.
    let made = through(&mut c, &picture, set_at(&[("Source", 2.0), ("Reach", 300.0), ("Fringe", 50.0)], 0.0));
    let (mut same, mut other) = (0, 0);
    for (i, (a, b)) in made.chunks(4).zip(before.chunks(4)).enumerate() {
        let r = ((i % 320) as f32 + 0.5 - 160.0).hypot((i / 320) as f32 + 0.5 - 90.0);
        if r > 51.0 {
            assert_eq!(a, b, "{r} from the middle");
            same += 1;
        } else if a != b {
            other += 1;
        }
    }
    assert!(same > 40_000 && other > 5_000, "{same} {other}");
}

#[test]
fn amounts_go_right_and_up_as_far_as_they_say() {
    let Some(c) = compositor() else { return };
    let size = [320, 180];
    let middle = (90 * 320 + 160) as usize;
    // Waves so long that all of the picture is on the crest of one, a quarter of a turn back.
    let crest = set_at(&[("Source", 1.0), ("Size", 2000.0), ("Speed", -0.25), ("Amount X", 60.0), ("Amount Y", 25.0)], 1.0);
    let [x, y] = movement(&c, crest, size)[middle];
    assert!((x - 60.0).abs() < 0.5 && (y + 25.0).abs() < 0.5, "{x} {y}");
    // Noise about as far, however much Detail is on it, and the same in both ways.
    for detail in [0.0, 50.0, 100.0] {
        let moved = movement(&c, set_at(&[("Size", 100.0), ("Amount X", 100.0), ("Amount Y", 50.0), ("Detail", detail)], 0.7), size);
        let [whole, most] = far(&moved);
        assert!((24.0..37.0).contains(&whole) && (70.0..125.0).contains(&most), "{detail}%: {whole}, {most} at most");
        let up = far(&moved.iter().map(|m| [m[1], 0.0]).collect::<Vec<_>>())[0];
        assert!((up / whole - 0.5).abs() < 0.12, "{up} against {whole}");
    }
    // Blocks no further than their Amount, a share of them moved.
    let moved = movement(&c, set_at(&[("Source", 3.0), ("Cut", 1.0), ("Size", 40.0), ("Amount X", 100.0), ("Chance", 40.0)], 0.0), size);
    let share = moved.iter().filter(|m| **m != [0.0; 2]).count() as f32 / moved.len() as f32;
    assert!((share - 0.4).abs() < 0.08, "{share} of the picture is moved");
    assert!(far(&moved)[1] <= 100.0 && far(&moved)[1] > 80.0, "{:?}", far(&moved));
}

#[test]
fn noise_is_as_lively_at_every_moment_and_as_smooth_late_in_a_song() {
    let Some(c) = compositor() else { return };
    let size = [160, 90];
    let at = |beat: f64| movement(&c, set_at(&[("Size", 100.0), ("Speed", 1.0), ("Drift", 100.0), ("Detail", 60.0)], beat), size);
    let step = |beat: f64| {
        let (a, b) = (at(beat), at(beat + 0.01));
        far(&a.iter().zip(&b).map(|(a, b)| [b[0] - a[0], 0.0]).collect::<Vec<_>>())
    };
    let whole: Vec<f32> = (0..16).map(|k| far(&at(k as f64 / 8.0))[0]).collect();
    let (least, most) = whole.iter().fold((f32::MAX, 0f32), |m, v| (m.0.min(*v), m.1.max(*v)));
    assert!(most / least < 1.35, "from {least} to {most} over two turns");
    // A hundredth of a beat on, everywhere a little further: at the start, over whole turns and
    // cells, and after hours.
    let start = step(0.3);
    for beat in [0.995, 63.995, 64.3, 50_000.3, 1_048_575.995] {
        let [on, furthest] = step(beat);
        assert!((on / start[0] - 1.0).abs() < 0.35 && furthest < start[1] * 2.0, "{on} and {furthest} at beat {beat}, {start:?} at first");
    }
    assert_ne!(at(0.3), at(64.3), "it doesn't come round to where it was");
}

#[test]
fn blocks_jump_on_their_note_value_and_stay_as_long_as_they_are_held() {
    let Some(c) = compositor() else { return };
    let size = [160, 90];
    let at = |beat: f64, hold: f32| {
        let effect = set_at(&[("Source", 3.0), ("Division", 6.0), ("Hold", hold)], beat);
        if matches!(&effect, Effect::Displace(d) if d.moves()) { movement(&c, effect, size) } else { vec![[0.0; 2]; 160 * 90] }
    };
    // An eighth from beat 4: the same all through it, whichever way the beat was counted to.
    let first = at(4.0, 100.0);
    assert!(first.iter().any(|m| *m != [0.0; 2]));
    assert!(first == at(3.999_999_9, 100.0) && first == at(4.49, 100.0));
    let next = at(4.5, 100.0);
    assert!(next != first && next != at(5.0, 100.0));
    assert!(at(4.1, 40.0) == first && at(4.3, 40.0).iter().all(|m| *m == [0.0; 2]), "back in its place after 40% of it");
}

#[test]
fn a_picture_twice_the_size_is_moved_the_same() {
    let Some(mut c) = compositor() else { return };
    for set in [
        &[("Amount X", 90.0), ("Amount Y", 90.0), ("Fringe", 40.0)][..],
        &[("Source", 1.0), ("Angle", 30.0), ("Amount X", 60.0)],
        &[("Source", 1.0), ("Form", 1.0), ("Edges", 0.0)],
        &[("Source", 2.0), ("Twist", 200.0), ("Bulge", 40.0), ("Centre X", 30.0)],
        &[("Source", 3.0), ("Amount X", 200.0), ("Edges", 2.0)],
    ] {
        let effect = set_at(set, 2.6);
        same_at_twice_the_size(&mut c, &format!("{set:?}"), [effect.clone(), effect]);
    }
    // By another track, whose picture and canvas are as much larger.
    for set in [&[("Amount X", 90.0), ("Soften", 0.0)][..], &[("Amount X", 200.0), ("Soften", 60.0), ("Map", 1.0)], &[("Amount X", 150.0), ("Soften", 30.0), ("Map", 2.0)]] {
        let effects = [30, 60].map(|n| by_track(set, &varied(n), [16 * n, 9 * n]));
        same_at_twice_the_size(&mut c, &format!("{set:?} by a track"), effects);
    }
}

/// A picture through `effects`, one for it and one for the same twice as large, looks the same.
fn same_at_twice_the_size(c: &mut Compositor, what: &str, [small, large]: [Effect; 2]) {
    let small = through(c, &varied(30), small);
    let large = through(c, &varied(60), large);
    let mut off = 0.0;
    for (i, v) in small.iter().enumerate() {
        let (x, y, channel) = (i / 4 % 480, i / 4 / 480, i % 4);
        let four = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(a, b)| large[((2 * y + b) * 960 + 2 * x + a) * 4 + channel] as f32);
        off += (*v as f32 - four.iter().sum::<f32>() / 4.0).abs();
    }
    off /= small.len() as f32;
    println!("{what}: {off}");
    assert!(off < 2.0, "{what}: {off} of 255 apart");
}

/// A white picture through waves whose crest is all over it: it is moved right by `amount`.
fn aside(amount: f32, more: &[(&str, f32)]) -> Effect {
    let mut set = vec![("Source", 1.0), ("Size", 2000.0), ("Speed", -0.25), ("Amount X", amount), ("Amount Y", 0.0), ("Angle", 90.0)];
    set.extend(more);
    set_at(&set, 1.0)
}

#[test]
fn past_the_edges_is_what_is_chosen() {
    let Some(mut c) = compositor() else { return };
    // Red's brightness goes up from the left, a level a pixel; moved right by 40 pixels.
    let (w, h) = (192u32, 108u32);
    let ramp = Image::raw(1, Arc::new((0..w * h).flat_map(|i| [(i % w) as u8, 0, 0, 255]).collect()), [w, h]);
    let row = |c: &mut Compositor, edges: f32| {
        let made = through(c, &ramp, aside(400.0, &[("Edges", edges)]));
        [10, 39, 41, 100].map(|x: usize| [made[(54 * 192 + x) * 4], made[(54 * 192 + x) * 4 + 3]])
    };
    let near = |got: [[u8; 2]; 4], want: [[u8; 2]; 4]| assert!(got.as_flattened().iter().zip(want.as_flattened()).all(|(g, w)| g.abs_diff(*w) <= 1), "{got:?}, not {want:?}");
    let stays = [[1, 255], [60, 255]];
    near(row(&mut c, 0.0), [[0, 0], [0, 0], stays[0], stays[1]]);
    near(row(&mut c, 1.0), [[0, 255], [0, 255], stays[0], stays[1]]);
    near(row(&mut c, 2.0), [[162, 255], [191, 255], stays[0], stays[1]]);
    near(row(&mut c, 3.0), [[29, 255], [0, 255], stays[0], stays[1]]);
}

#[test]
fn another_tracks_picture_moves_it_by_what_it_shows() {
    let Some(mut c) = compositor() else { return };
    let (w, h) = (192u32, 108u32);
    let ramp = Image::raw(1, Arc::new((0..w * h).flat_map(|i| [(i % w) as u8, 0, 0, 255]).collect()), [w, h]);
    // From the left white, mid grey, black, and nothing.
    let bands = [[255, 255, 255, 255], [128, 128, 128, 255], [0, 0, 0, 255], [0, 0, 0, 0]];
    let bands = Image::raw(7, Arc::new((0..w * h).flat_map(|i| bands[(i % w / 48) as usize]).collect()), [w, h]);
    let row = |c: &mut Compositor, effect: Effect| {
        let made = through(c, &ramp, effect);
        [36, 72, 120, 168].map(|x: usize| made[(54 * 192 + x) * 4])
    };
    let near = |got: [u8; 4], want: [u8; 4]| assert!(got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 1), "{got:?}, not {want:?}");
    let still = [36, 72, 120, 168];
    // A tenth of the picture's height to the right where it is bright, as far left where it is dark.
    near(row(&mut c, by_track(&[("Amount X", 100.0), ("Amount Y", 0.0), ("Soften", 0.0)], &bands, [w, h])), [26, 72, 130, 168]);
    // Its red across and its green up, softened a little.
    near(row(&mut c, by_track(&[("Amount X", 100.0), ("Amount Y", 100.0), ("Map", 1.0), ("Soften", 10.0)], &bands, [w, h])), [26, 72, 130, 168]);
    // By its slopes only where there are any.
    near(row(&mut c, by_track(&[("Amount X", 100.0), ("Map", 2.0), ("Soften", 10.0)], &bands, [w, h])), still);
    // Where that track shows nothing, nothing moves.
    let Effect::Displace(nothing) = set_at(&[("Source", 4.0)], 0.0) else { unreachable!() };
    assert!(!nothing.moves());
    near(row(&mut c, Effect::Displace(nothing)), still);
    // Softened, what it moves tears nowhere, however hard its edges are.
    through(&mut c, &ramp, by_track(&[], &bands, [w, h]));
    for (map, soften, most) in [(0.0, 60.0, 0.2), (0.0, 200.0, 0.08), (2.0, 60.0, 0.2)] {
        let moved = movement(&c, by_track(&[("Amount X", 100.0), ("Map", map), ("Soften", soften)], &bands, [w, h]), [w, h]);
        let row = &moved[54 * 192..55 * 192];
        let step = row.windows(2).map(|m| (m[1][0] - m[0][0]).abs()).fold(0.0, f32::max) / 100.0;
        println!("map {map}, softened by {soften}: {step} at most from one pixel to the next, {:?}", far(row));
        assert!(step < most, "map {map}, softened by {soften}: {step} from one pixel to the next");
        assert!(far(row)[1] > 15.0);
    }
}

#[test]
fn a_picture_not_as_wide_as_the_canvas_is_moved_by_what_lies_over_it() {
    let Some(mut c) = compositor() else { return };
    let n = 108u32;
    let ramp = Image::raw(1, Arc::new((0..n * n).flat_map(|i| [(i % n) as u8, 0, 0, 255]).collect()), [n, n]);
    // White over the canvas's left half, which is a square picture's left half too.
    let half = Image::raw(7, Arc::new((0..192 * n).flat_map(|i| if i % 192 < 96 { [255; 4] } else { [0; 4] }).collect()), [192, n]);
    let made = through(&mut c, &ramp, by_track(&[("Amount X", 100.0), ("Soften", 0.0)], &half, [192, n]));
    let at = |x: usize| made[(54 * 108 + x) * 4];
    assert!(at(48).abs_diff(38) <= 1 && at(60).abs_diff(60) <= 1, "{} {}", at(48), at(60));
}

#[test]
fn playing_through_it_makes_no_textures() {
    let Some(mut c) = compositor() else { return };
    let picture = varied(20);
    let play = |c: &mut Compositor| {
        for effect in [set_at(&[("Fringe", 20.0)], 1.0), by_track(&[("Soften", 80.0)], &picture, [320, 180])] {
            through(c, &picture, effect);
        }
        c.passes.pooled()
    };
    let first = play(&mut c);
    assert_eq!((0..8).map(|_| play(&mut c)).max(), Some(first));
}

#[test]
fn fringes_move_red_further_and_blue_less() {
    let Some(mut c) = compositor() else { return };
    let (w, h) = (192u32, 108u32);
    let line = Image::raw(1, Arc::new((0..w * h).flat_map(|i| if (60..64).contains(&(i % w)) { [255; 4] } else { [0, 0, 0, 255] }).collect()), [w, h]);
    let made = through(&mut c, &line, aside(200.0, &[("Fringe", 25.0)]));
    let centre = |channel: usize| {
        let row: Vec<f32> = (0..192).map(|x| made[(54 * 192 + x) * 4 + channel] as f32).collect();
        row.iter().zip(0..).map(|(v, x)| v * (x as f32 + 0.5)).sum::<f32>() / row.iter().sum::<f32>()
    };
    let [red, green, blue] = [0, 1, 2].map(centre);
    assert!((red - 87.0).abs() < 0.1 && (green - 82.0).abs() < 0.1 && (blue - 77.0).abs() < 0.1, "{red} {green} {blue}");
}

#[test]
fn what_drifts_keeps_its_look_and_what_shrinks_doesnt_flicker() {
    let Some(mut c) = compositor() else { return };
    let (w, h) = (192u32, 108u32);
    // Lines five pixels apart, moved by parts of a pixel: how strong they are.
    let lines = Image::raw(1, Arc::new((0..w * h).flat_map(|i| { let v = (127.5 + 100.0 * (std::f32::consts::TAU * (i % w) as f32 / 5.0).sin()) as u8; [v, v, v, 255] }).collect()), [w, h]);
    let strength = |c: &mut Compositor, amount: f32| {
        let made = through(c, &lines, aside(amount, &[]));
        let row = &made[54 * 192 * 4..][20 * 4..170 * 4];
        (row.chunks(4).map(|p| (p[0] as f32 - 127.5).powi(2)).sum::<f32>() / 150.0).sqrt()
    };
    let moved: Vec<f32> = (0..=10).map(|k| strength(&mut c, 100.0 + k as f32)).collect();
    let (least, most) = moved.iter().fold((f32::MAX, 0f32), |m, v| (m.0.min(*v), m.1.max(*v)));
    // Read in a line between two pixels they lose a fifth halfway.
    assert!(least / most > 0.93, "{moved:?}");
    // A board of single pixels is grey where it is drawn smaller, the same grey as it moves.
    let board = Image::raw(1, Arc::new((0..w * h).flat_map(|i| { let v = if (i % w + i / w) % 2 == 0 { 255 } else { 0 }; [v, v, v, 255] }).collect()), [w, h]);
    for k in 0..4 {
        let pinch = set_at(&[("Source", 2.0), ("Twist", k as f32), ("Bulge", -100.0), ("Reach", 500.0), ("Centre X", k as f32 * 0.2)], 0.0);
        let made = through(&mut c, &board, pinch);
        let middle: Vec<u8> = (44..64).flat_map(|y| (86..106).map(move |x| (y * 192 + x) * 4)).map(|i| made[i]).collect();
        let (low, high) = (middle.iter().min().unwrap(), middle.iter().max().unwrap());
        assert!(*low > 100 && *high < 155, "{low} to {high} around the middle");
    }
}

pub mod probe {
    use super::*;

    fn out(name: &str) -> std::path::PathBuf {
        std::path::PathBuf::from("/Users/gregir/Dev/mms-suite/scratch/displacement/out").join(name)
    }

    pub fn save(name: &str, rgba: &[u8], size: [u32; 2]) {
        let mut e = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(out(name)).unwrap()), size[0], size[1]);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().unwrap().write_image_data(rgba).unwrap();
    }

    pub fn photo() -> Image {
        Image::raw(1, Arc::new(std::fs::read("/Users/gregir/Dev/mms-suite/scratch/displacement/pics/photo.rgba").unwrap()), [1920, 1080])
    }

    fn grid() -> Image {
        let (w, h) = (1920u32, 1080u32);
        let px: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let (x, y) = (i % w, i / w);
                let line = x % 60 < 3 || y % 60 < 3;
                let c = if line { 230 } else if (x / 60 + y / 60) % 2 == 0 { 60 } else { 90 };
                [c, if x < w / 2 { c } else { c / 2 }, if y < h / 2 { c } else { c / 2 }, 255]
            })
            .collect();
        Image::raw(1, Arc::new(px), [w, h])
    }

    pub fn disc() -> Image {
            Image::raw(9, Arc::new((0..960 * 540u32).flat_map(|i| { let r = (i % 960) as f32 - 480.0; let y = (i / 960) as f32 - 270.0; let v = ((180.0 - r.hypot(y)).clamp(0.0, 1.0) * 255.0) as u8; [v, v, v, 255] }).collect()), [960, 540])
    }

    #[test]
    #[ignore]
    fn probe_displace_looks() {
        let mut c = compositor().unwrap();
        let sets: Vec<(&str, Vec<(&str, f32)>)> = vec![
            ("noise", vec![]),
            ("noise-far", vec![("Amount X", 200.0), ("Amount Y", 200.0), ("Detail", 100.0)]),
            ("noise-fringe", vec![("Amount X", 80.0), ("Amount Y", 80.0), ("Fringe", 60.0), ("Edges", 0.0)]),
            ("straight", vec![("Source", 1.0), ("Amount X", 0.0), ("Angle", 0.0)]),
            ("round", vec![("Source", 1.0), ("Form", 1.0), ("Size", 120.0)]),
            ("twist", vec![("Source", 2.0), ("Edges", 0.0)]),
            ("bulge", vec![("Source", 2.0), ("Twist", 0.0), ("Bulge", 80.0)]),
            ("pinch", vec![("Source", 2.0), ("Twist", 0.0), ("Bulge", -100.0)]),
            ("rows", vec![("Source", 3.0), ("Cut", 0.0), ("Amount X", 200.0), ("Amount Y", 0.0), ("Fringe", 30.0)]),
            ("tiles", vec![("Source", 3.0), ("Cut", 1.0), ("Amount X", 200.0)]),
            ("both", vec![("Source", 3.0), ("Amount X", 200.0), ("Size", 150.0), ("Fringe", 50.0)]),
            ("track", vec![("Source", 4.0), ("Amount X", 100.0), ("Amount Y", 0.0)]),
            ("track-slope", vec![("Source", 4.0), ("Amount X", 100.0), ("Amount Y", 100.0), ("Map", 2.0), ("Soften", 40.0)]),
        ];
        let disc = disc();
        for (what, picture) in [("grid", grid()), ("photo", photo())] {
            for (name, set) in &sets {
                let l = Layer { effects: vec![if name.starts_with("track") { by_track(&set[1..], &disc, [960, 540]) } else { set_at(set, 3.3) }], ..layer(picture.clone()) };
                save(&format!("{what}-{name}.png"), &c.read(&scene([960, 540], vec![l])).unwrap(), [960, 540]);
            }
        }
    }

    #[test]
    #[ignore]
    fn probe_displace_speed() {
        let mut c = compositor().unwrap();
        let size = [1920u32, 1080u32];
        let picture = photo();
        let mut time = |effects: Vec<Effect>| {
            let s = Scene { size, camera: Camera::default(), layers: vec![Layer { effects, ..layer(picture.clone()) }] };
            c.read(&s).unwrap();
            let gpu = c.gpu.clone();
            let mut best = f64::MAX;
            for _ in 0..5 {
                let from = std::time::Instant::now();
                for _ in 0..60 {
                    c.render(&s);
                }
                gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                best = best.min(from.elapsed().as_secs_f64() * 1000.0 / 60.0);
            }
            best
        };
        let none = time(vec![]);
        println!("without: {none:.3} ms");
        for (name, set) in [
            ("noise", vec![]),
            ("noise, full detail", vec![("Detail", 100.0), ("Amount X", 200.0)]),
            ("noise, fringe", vec![("Detail", 100.0), ("Fringe", 50.0)]),
            ("waves", vec![("Source", 1.0)]),
            ("twist", vec![("Source", 2.0)]),
            ("blocks, fringe", vec![("Source", 3.0), ("Fringe", 50.0)]),
        ] {
            println!("{name}: {:.3} ms more", time(vec![set_at(&set, 3.3)]) - none);
        }
        println!("track: {:.3} ms more", time(vec![by_track(&[], &varied(120), size)]) - none);
        {
            let mut track = Track::new(Uid(2), "Displace", eframe::egui::Color32::WHITE);
            track.devices.push(Device::create("Displace", Uid(1)).unwrap());
            let target = crate::model::ParamTarget::Device { device: Uid(1), param: crate::model::displace::SPEED };
            let lane = track.ensure_lane(target);
            track.automation[lane].points = (0..200).map(|k| crate::model::AutomationPoint::new(k as f64 * 10.0, (k % 7) as f32 / 7.0)).collect();
            let from = std::time::Instant::now();
            let far: f64 = (0..20).map(|k| track.summed(target, 2000.0 + k as f64)).sum();
            println!("summed over 2000 beats: {:.3} ms ({far})", from.elapsed().as_secs_f64() * 50.0);
        }
        println!("blur 20: {:.3} ms more", time(vec![Effect::Blur(20.0)]) - none);
        println!("key: {:.3} ms more", time(vec![Effect::Key(Key { soften: 5.0, ..Default::default() })]) - none);
    }
}
