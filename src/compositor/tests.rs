use super::*;

fn compositor() -> Option<Compositor> {
    match Gpu::headless() {
        Ok(gpu) => Some(Compositor::new(gpu)),
        Err(e) => {
            eprintln!("skipping: {e}");
            None
        }
    }
}

fn image(slot: u64, pixel: [u8; 4], size: [u32; 2]) -> Image {
    Image { slot, pixels: Arc::new(pixel.repeat((size[0] * size[1]) as usize)), size }
}

fn layer(image: Image) -> Layer {
    let aspect = image.size[0] as f32 / image.size[1] as f32;
    Layer { image, blend: None, aspect, transform: Transform::default(), grade: Grade::default(), opacity: 1.0 }
}

fn scene(size: [u32; 2], layers: Vec<Layer>) -> Scene {
    Scene { size, camera: Camera::default(), layers }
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
    let small = Layer { transform: Transform { scale: 0.5, ..Default::default() }, ..grey };
    let out = c.read(&scene([8, 4], vec![small])).unwrap();
    assert_eq!((red(&out, 8, 2, 0), red(&out, 8, 3, 1), red(&out, 8, 4, 2)), (0, 200, 200));
}

#[test]
fn grading_matches_the_color_and_blur_devices() {
    let Some(mut c) = compositor() else { return };
    let graded = |c: &mut Compositor, grade: Grade| c.read(&scene([2, 2], vec![Layer { grade, ..layer(image(1, [220, 30, 30, 255], [2, 2])) }])).unwrap();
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
    let soft = Layer { grade: Grade { blur: 2.0, ..Default::default() }, ..layer(Image { slot: 3, pixels: Arc::new(dot), size: [w, h] }) };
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
    let c = corners(size, &Camera::default(), 16.0 / 9.0, &flat).unwrap();
    let close = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 0.01 && (a[1] - b[1]).abs() < 0.01;
    assert!(close(c[0], [1440.0 - 480.0, 675.0 - 270.0]) && close(c[2], [1440.0 + 480.0, 675.0 + 270.0]), "{c:?}");
    let rolled = corners(size, &Camera::default(), 1.0, &Transform { rotation: [0.0, 0.0, 90f32.to_radians()], ..Default::default() }).unwrap();
    assert!(close(rolled[0], [1500.0, 0.0]), "a positive roll turns clockwise on screen: {rolled:?}");
}

#[test]
fn depth_tilt_and_camera_move_layers_in_3d() {
    let size = [1920, 1080];
    let width = |c: [[f32; 2]; 4]| c[1][0] - c[0][0];
    let at_rest = corners(size, &Camera::default(), 16.0 / 9.0, &Transform::default()).unwrap();
    let far = corners(size, &Camera::default(), 16.0 / 9.0, &Transform { position: [0.0, 0.0, -1.0], ..Default::default() }).unwrap();
    assert!(width(far) < width(at_rest) * 0.7, "pushed back layers get smaller");
    let turned = corners(size, &Camera::default(), 16.0 / 9.0, &Transform { rotation: [0.0, 45f32.to_radians(), 0.0], ..Default::default() }).unwrap();
    let (left, right) = (turned[3][1] - turned[0][1], turned[2][1] - turned[1][1]);
    assert!(width(turned) < width(at_rest) && (left - right).abs() > 50.0, "turning about y foreshortens in perspective: {turned:?}");
    let closer = corners(size, &Camera { position: [0.0, 0.0, -0.5], ..Default::default() }, 16.0 / 9.0, &Transform::default()).unwrap();
    assert!(width(closer) > width(at_rest), "moving the camera in enlarges the picture");
    let zoomed = corners(size, &Camera { zoom: 2.0, ..Default::default() }, 16.0 / 9.0, &Transform::default()).unwrap();
    assert!((width(zoomed) - 2.0 * width(at_rest)).abs() < 0.5);
    assert!(corners(size, &Camera::default(), 16.0 / 9.0, &Transform { position: [0.0, 0.0, 2.0], ..Default::default() }).is_none(), "behind the camera");
}

#[test]
fn a_tilted_layer_renders_as_a_trapezoid() {
    let Some(mut c) = compositor() else { return };
    let (w, h) = (160u32, 90u32);
    let mut l = layer(image(1, [255, 255, 255, 255], [16, 9]));
    l.transform.scale = 0.5;
    l.transform.rotation[1] = 50f32.to_radians();
    let out = c.read(&scene([w, h], vec![l])).unwrap();
    let column = |x: u32| (0..h).filter(|y| red(&out, w, x, *y) > 128).count();
    let lit: Vec<u32> = (0..w).filter(|x| column(*x) > 0).collect();
    let (first, last) = (*lit.first().unwrap(), *lit.last().unwrap());
    assert!(first > 30 && last < w - 30 && last - first < 70, "the turned layer is narrower than its 80px: {first}..{last}");
    assert!(column(first + 2).abs_diff(column(last - 2)) > 8, "one edge is nearer the camera and taller: {} vs {}", column(first + 2), column(last - 2));
}
