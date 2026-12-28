use std::sync::Arc;
use eframe::egui::{
    self, Align2, Color32, FontId, Mesh, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2,
};

use super::widgets::{self, Table};
use super::theme;
use crate::compositor::{self, look};
use crate::audio::heard::Heard;
use crate::audio_data::AudioBuffer;
use crate::films;
use crate::media_cache::{Flow, Frame, MediaCache, Peaks};
use crate::model::{Clip, ClipContent, ClipKind, MediaRef, ParamTarget, PictureMode, Project, Track, Uid};
use crate::multiplayer::On;
use crate::session::{PreviewCommand, Session};

fn textured(painter: &egui::Painter, texture: egui::TextureId, corners: [Pos2; 4], color: Color32) {
    let mut mesh = Mesh::with_texture(texture);
    let uvs = [pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)];
    for (p, uv) in corners.iter().zip(uvs) {
        mesh.vertices.push(egui::epaint::Vertex { pos: *p, uv, color });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    painter.add(Shape::mesh(mesh));
}

pub fn active_clip(track: &Track, beat: f64) -> Option<&Clip> {
    track.clips.iter().find(|c| !c.muted && c.kind().is_picture() && beat >= c.start && beat < c.end())
}

type SourceFrame = (Arc<Vec<u8>>, [usize; 2], f64, f64, Option<std::path::PathBuf>);

/// An animation clip's frame at `beat` of the song as written (see `Project::written_beat`): the
/// strokes of the frame showing then.
pub fn drawn_frame(clip: &Clip, beat: f64) -> Option<Arc<Vec<crate::model::Stroke>>> {
    let ClipContent::Animation(drawing) = &clip.content else { return None };
    drawing.shown(clip.content_at(beat - clip.start))
}

/// An animation clip's frame as pixels, for plugins: drawn at the generators' size and frame rate.
pub fn drawn_pixels(project: &Project, clip: &Clip, beat: f64) -> Option<SourceFrame> {
    let size = GENERATOR_SIZE;
    let beat = project.written_beat(clip, beat);
    let pixels = match drawn_frame(clip, beat) {
        Some(strokes) => compositor::rasterize(&strokes, [size[0] as u32, size[1] as u32]).ok()?,
        None => blank(size),
    };
    let time = (project.beats_to_seconds(clip.content_at(beat - clip.start).max(0.0)) * GENERATOR_FPS).floor();
    Some((pixels, size, time, GENERATOR_FPS, None))
}

fn source_frame(ui: &Ui, project: &Project, track: &Track, beat: f64, video: &mut MediaCache) -> Option<SourceFrame> {
    let Some(clip) = active_clip(track, beat) else {
        let (film, at) = films::showing(track, &video.heard)?;
        let frame = video.film_frame(ui.ctx(), film.path.as_deref()?, at)?;
        return Some((frame.pixels, frame.size, (at * frame.fps).floor(), frame.fps, film.path.clone()));
    };
    if clip.kind() == crate::model::ClipKind::Animation {
        return drawn_pixels(project, clip, beat);
    }
    let ClipContent::Video(media) = &clip.content else { return None };
    let local = media.heard_at(clip.content_at(project.written_beat(clip, beat) - clip.start), project.seconds_per_beat())?.max(0.0);
    let frame = video.frame(ui.ctx(), media.path.as_deref()?, local)?;
    Some((frame.pixels, frame.size, (local * frame.fps).floor(), frame.fps, media.path.clone()))
}

fn hidden_output(ui: &Ui, project: &Project, track: &Track, beat: f64, video: &mut MediaCache) -> Option<crate::ofx::Image> {
    let stages = matted_steps(ui, project, track, beat, video);
    let frame = source_frame(ui, project, track, beat, video);
    if stages.is_empty() {
        return frame.map(|(pixels, size, ..)| (track.id, pixels, size));
    }
    let (pixels, size, time, fps, source) = match frame {
        Some(frame) => frame,
        None if generates(track) => (blank(GENERATOR_SIZE), GENERATOR_SIZE, (project.beats_to_seconds(beat) * GENERATOR_FPS).floor(), GENERATOR_FPS, None),
        None => return None,
    };
    video.ofx.process(ui.ctx(), crate::ofx::Frame { track: track.id, pixels, size, time, fps, chain: &stages, images: Vec::new(), source });
    video.ofx.image(track.id)
}

fn input_images(ui: &Ui, project: &Project, stages: &[crate::ofx::Step], beat: f64, video: &mut MediaCache) -> Vec<crate::ofx::Image> {
    let mut images: Vec<crate::ofx::Image> = Vec::new();
    let audible = project.audible();
    for (_, source) in stages.iter().flat_map(|s| s.inputs()) {
        if images.iter().any(|i| i.0 == *source) {
            continue;
        }
        let Some(index) = project.tracks.iter().position(|t| t.id == *source) else { continue };
        let track = &project.tracks[index];
        let shown = audible[index] && (active_clip(track, beat).is_some() || films::showing(track, &video.heard).is_some() || generates(track));
        let processed = !ofx_steps(track, beat, &video.heard).is_empty();
        let image = match (shown, processed) {
            (true, true) => video.ofx.image(track.id).or_else(|| source_frame(ui, project, track, beat, video).map(|(p, s, ..)| (track.id, p, s))),
            (true, false) => source_frame(ui, project, track, beat, video).map(|(p, s, ..)| (track.id, p, s)),
            (false, _) => hidden_output(ui, project, track, beat, video),
        };
        if let Some(image) = image {
            images.push(image);
        }
    }
    images
}

fn blank(size: [usize; 2]) -> Arc<Vec<u8>> {
    thread_local! {
        static BLANK: std::cell::RefCell<Option<crate::ofx::Image>> = const { std::cell::RefCell::new(None) };
    }
    BLANK.with(|b| {
        let mut b = b.borrow_mut();
        match &*b {
            Some((_, pixels, s)) if *s == size => pixels.clone(),
            _ => {
                let pixels = Arc::new(vec![0u8; size[0] * size[1] * 4]);
                *b = Some((crate::model::Uid(0), pixels.clone(), size));
                pixels
            }
        }
    })
}

/// An empty drawing, the same one each time, so it is drawn once.
pub fn no_strokes() -> Arc<Vec<crate::model::Stroke>> {
    static NONE: std::sync::LazyLock<Arc<Vec<crate::model::Stroke>>> = std::sync::LazyLock::new(Default::default);
    NONE.clone()
}

/// The beat whose frame a track with OFX plugins should be asked for now while playing: as far
/// past `beat` as its frames take to render.
fn ahead(project: &Project, track: &Track, beat: f64, video: &MediaCache) -> f64 {
    beat + project.seconds_to_beats(video.ofx.lead(track.id))
}

pub const GENERATOR_SIZE: [usize; 2] = [1280, 720];
pub const GENERATOR_FPS: f64 = 30.0;

/// Whether a track makes a picture of its own where none of its clips has one: by a plugin that makes
/// one, or a Visualizer, which draws its sound.
pub fn generates(track: &Track) -> bool {
    track.devices.iter().any(|d| d.on() && d.draws_sound())
        || track.devices.iter().find(|d| d.on() && d.plugin.as_ref().is_some_and(|p| p.format == crate::model::PluginFormat::Ofx)).is_some_and(|d| d.generator())
}

fn generator_layer(ui: &Ui, project: &Project, track: &Track, beat: f64, video: &mut MediaCache, size: [u32; 2], overlays: &mut Vec<Overlay>) -> Option<compositor::Layer> {
    let look = look(track, beat, &video.heard);
    if look.opacity <= 0.001 {
        return None;
    }
    let at = if video.live() { ahead(project, track, beat, video) } else { beat };
    let stages = matted_steps(ui, project, track, at, video);
    if stages.is_empty() {
        // Drawn over nothing, by the compositor alone.
        let image = compositor::Image { slot: track.id.0 * 4, pixels: compositor::Pixels::Drawn(no_strokes()), size };
        return Some(compositor::Layer { image, blend: None, aspect: size[0] as f32 / size[1] as f32, effects: look.effects, opacity: look.opacity });
    }
    let images = input_images(ui, project, &stages, at, video);
    let time = (project.beats_to_seconds(at) * GENERATOR_FPS).floor();
    let (texture, error) = video.ofx.process(
        ui.ctx(),
        crate::ofx::Frame { track: track.id, pixels: blank(GENERATOR_SIZE), size: GENERATOR_SIZE, time, fps: GENERATOR_FPS, chain: &stages, images, source: None },
    );
    if let Some(error) = error {
        overlays.push(Overlay::Notice(error));
    }
    let aspect = GENERATOR_SIZE[0] as f32 / GENERATOR_SIZE[1] as f32;
    let busy = video.ofx.busy(track.id);
    let (_, pixels, image_size) = texture.and_then(|_| video.ofx.image(track.id))?;
    if busy {
        overlays.push(Overlay::Busy(top_left(size, aspect, &look)));
    }
    Some(compositor::Layer { image: image(track.id, 0, pixels, image_size), blend: None, aspect, effects: look.effects, opacity: look.opacity })
}

/// The part of a track's video chain run before its picture is composited: its OFX plugins and
/// the built-in effects up to the last of them. Empty when it has no plugins.
pub fn ofx_steps(track: &Track, beat: f64, heard: &Heard) -> Vec<crate::ofx::Step> {
    compositor::look::steps(track, beat, heard, |d| {
        let plugin = d.plugin.as_ref()?;
        let values = d
            .params
            .iter()
            .enumerate()
            .map(|(index, p)| {
                let v = track.live_value(ParamTarget::Device { device: d.id, param: index }, beat).unwrap_or(p.value);
                (p.id, p.denormalize(v) as f64)
            })
            .collect();
        let path = crate::plugin::locate(plugin.format, &plugin.id, &plugin.path).unwrap_or_else(|| plugin.path.clone());
        Some(crate::ofx::Stage { device: d.id, path, id: plugin.id.clone(), values, state: plugin.state.clone(), inputs: crate::ofx::stage_inputs(d), main: d.main_input().map(String::from), extras: crate::ofx::stage_extras(d) })
    })
}

/// The size of the canvas other tracks' pictures are put on for effects that come before a plugin,
/// as pictures there aren't the preview's size.
const MATTE_SIZE: [u32; 2] = [1920, 1080];

/// `ofx_steps`, the effects that take in other tracks' pictures given those.
fn matted_steps(ui: &Ui, project: &Project, track: &Track, beat: f64, video: &mut MediaCache) -> Vec<crate::ofx::Step> {
    let mut steps = ofx_steps(track, beat, &video.heard);
    for step in &mut steps {
        give_mattes(ui, project, step.effects_mut(), track.id, beat, video, MATTE_SIZE);
    }
    steps
}

/// Gives those among `effects` on `track` that take in other tracks' pictures those: what each track
/// shows at `beat` with all its effects, whether it is heard and seen itself or muted. A track that
/// in the end takes in itself has nothing there.
pub fn give_mattes(ui: &Ui, project: &Project, effects: &mut [compositor::Effect], track: Uid, beat: f64, video: &mut MediaCache, canvas: [u32; 2]) {
    look::give_mattes(effects, |source| {
        if source == track || video.matting.contains(&track) {
            return None;
        }
        let source = project.track(source)?;
        video.matting.push(track);
        let mut layers = track_layers(ui, project, source, beat, None, video, canvas, &mut Vec::new());
        video.matting.pop();
        // What stands in for a picture still to come is no picture.
        layers.retain(|l| l.image.slot % 4 != PLACEHOLDER);
        Some(compositor::other::Matte { layers, canvas })
    });
}

/// Text egui draws over the composited picture, at canvas pixel positions.
enum Overlay {
    Missing { at: [f32; 2], title: String, status: String },
    Busy([f32; 2]),
    Notice(String),
}

/// The slot of a track's that stands in for a picture it hasn't got yet.
const PLACEHOLDER: u64 = 2;

/// Each track owns a few compositor texture slots: its picture, the frame it cross-fades to, a placeholder.
fn image(track: Uid, k: u64, pixels: Arc<Vec<u8>>, size: [usize; 2]) -> compositor::Image {
    compositor::Image::raw(track.0 * 4 + k, pixels, [size[0] as u32, size[1] as u32])
}

fn top_left(size: [u32; 2], aspect: f32, look: &compositor::Look) -> [f32; 2] {
    compositor::corners(size, &compositor::Camera::default(), aspect, &look.transforms()).map_or([8.0, 8.0], |c| [c[0][0] + 8.0, c[0][1] + 8.0])
}

#[allow(clippy::too_many_arguments)]
fn layer(ui: &Ui, project: &Project, track: &Track, clip: &Clip, beat: f64, video: &mut MediaCache, size: [u32; 2], overlays: &mut Vec<Overlay>) -> Option<compositor::Layer> {
    let ClipContent::Video(media) = &clip.content else { return None };
    let mut look = look(track, beat, &video.heard);
    look.opacity *= clip.fade_gain(beat);
    if look.opacity <= 0.001 {
        return None;
    }
    // An OFX chain takes a while to render, so while playing its frames are asked for that far
    // ahead (within the clip) and come back about when their moment is heard.
    let processed_track = !ofx_steps(track, beat, &video.heard).is_empty();
    let at = if processed_track && video.live() { ahead(project, track, beat, video).min(clip.end() - 1e-6) } else { beat };
    let content = clip.content_at(project.written_beat(clip, at) - clip.start);
    // Where no slice is nothing shows; where two crossfade, both do.
    let voices = media.slices.voices(content);
    let first = voices.first()?;
    let local = media.source_at(first.source, project.seconds_per_beat()).max(0.0);
    let reversed = video.live() && first.reversed;
    if video.live()
        && let Some(path) = media.path.as_deref()
        && let Some(next) = clip.next_jump(project.written_beat(clip, at) - clip.start, project.seconds_to_beats(1.0))
    {
        let target = media.source_of(next, project.seconds_per_beat()).max(0.0);
        video.prefetch(path, target, media.slices.reversed_at(next));
    }
    let frame = media.path.as_deref().and_then(|p| match media.picture {
        PictureMode::Flow => match video.flow(p) {
            Flow::Ready(flow) => video.frame_toward(ui.ctx(), &flow, local, reversed).or_else(|| video.frame_toward(ui.ctx(), p, local, reversed)),
            _ => video.frame_toward(ui.ctx(), p, local, reversed),
        },
        _ => video.frame_toward(ui.ctx(), p, local, reversed),
    });
    let Some(frame) = frame else {
        let aspect = 16.0 / 9.0;
        let status = match media.path.as_deref() {
            None => "No media".to_string(),
            Some(p) => video.error(p).map_or("Loading…".into(), |e| e.lines().next().unwrap_or("Error").to_string()),
        };
        if let Some(c) = compositor::corners(size, &compositor::Camera::default(), aspect, &look.transforms()) {
            let at = [(c[0][0] + c[2][0]) / 2.0, (c[0][1] + c[2][1]) / 2.0];
            overlays.push(Overlay::Missing { at, title: clip.name.clone(), status });
        }
        let fill = clip.tint(track.color).gamma_multiply(0.8).to_srgba_unmultiplied();
        // A placeholder takes the track's moves but none of its other effects.
        let effects = look.transforms().into_iter().map(compositor::Effect::Transform).collect();
        return Some(compositor::Layer { image: image(track.id, PLACEHOLDER, Arc::new(fill.to_vec()), [1, 1]), blend: None, aspect, effects, opacity: look.opacity });
    };
    let partner = voices.get(1).and_then(|v| {
        let at = media.source_at(v.source, project.seconds_per_beat()).max(0.0);
        let f = video.frame_toward(ui.ctx(), media.path.as_deref()?, at, video.live() && v.reversed)?;
        Some((image(track.id, 3, f.pixels.clone(), f.size), v.weight))
    });
    Some(frame_layer(ui, project, track, media, (frame, local), partner, look, at, video, size, overlays))
}

/// The picture of a film an instrument on `track` plays as a sample, `local` seconds into it.
#[allow(clippy::too_many_arguments)]
fn film_layer(ui: &Ui, project: &Project, track: &Track, film: &MediaRef, local: f64, beat: f64, video: &mut MediaCache, size: [u32; 2], overlays: &mut Vec<Overlay>) -> Option<compositor::Layer> {
    let look = look(track, beat, &video.heard);
    if look.opacity <= 0.001 {
        return None;
    }
    let frame = video.film_frame(ui.ctx(), film.path.as_deref()?, local)?;
    Some(frame_layer(ui, project, track, film, (frame, local), None, look, beat, video, size, overlays))
}

/// The layer of a `frame` of the file `media`, `local` seconds into it, through the track's plugins:
/// `partner` is the one it crossfades to and how far.
#[allow(clippy::too_many_arguments)]
fn frame_layer(ui: &Ui, project: &Project, track: &Track, media: &MediaRef, (frame, local): (Frame, f64), partner: Option<(compositor::Image, f32)>, look: compositor::Look, at: f64, video: &mut MediaCache, size: [u32; 2], overlays: &mut Vec<Overlay>) -> compositor::Layer {
    let stages = matted_steps(ui, project, track, at, video);
    let images = if stages.iter().any(|s| !s.inputs().is_empty()) { input_images(ui, project, &stages, at, video) } else { Vec::new() };
    let processed = (!stages.is_empty()).then(|| {
        video.ofx.process(
            ui.ctx(),
            crate::ofx::Frame { track: track.id, pixels: frame.pixels.clone(), size: frame.size, time: (local * frame.fps).floor(), fps: frame.fps, chain: &stages, images, source: media.path.clone() },
        )
    });
    if let Some((_, Some(error))) = &processed {
        overlays.push(Overlay::Notice(error.clone()));
    }
    if video.ofx.busy(track.id) {
        overlays.push(Overlay::Busy(top_left(size, frame.aspect, &look)));
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    }
    let ofx = processed.and_then(|p| p.0).and_then(|_| video.ofx.image(track.id));
    let (picture, blend) = match (ofx, media.picture) {
        (Some((_, pixels, size)), _) => (image(track.id, 0, pixels, size), None),
        // A crossfade between slices takes the blend: the frame of the slice it turns to.
        (None, _) if partner.is_some() => (image(track.id, 0, frame.pixels.clone(), frame.size), partner),
        (None, PictureMode::Hold) => (image(track.id, 0, frame.pixels.clone(), frame.size), None),
        (None, _) => {
            let newer = (!Arc::ptr_eq(&frame.older_pixels, &frame.newer_pixels) && frame.mix > 0.0).then(|| (image(track.id, 1, frame.newer_pixels.clone(), frame.size), frame.mix));
            (image(track.id, 0, frame.older_pixels.clone(), frame.size), newer)
        }
    };
    compositor::Layer { image: picture, blend, aspect: frame.aspect, effects: look.effects, opacity: look.opacity }
}

/// An animation clip's picture: its frame drawn on the GPU at the canvas's size, or, when the
/// track has plugins, drawn as pixels and passed through them.
#[allow(clippy::too_many_arguments)]
fn animation_layer(ui: &Ui, project: &Project, track: &Track, clip: &Clip, beat: f64, video: &mut MediaCache, size: [u32; 2], overlays: &mut Vec<Overlay>) -> Option<compositor::Layer> {
    let mut look = look(track, beat, &video.heard);
    look.opacity *= clip.fade_gain(beat);
    if look.opacity <= 0.001 {
        return None;
    }
    let aspect = crate::model::FRAME_ASPECT;
    let stages = matted_steps(ui, project, track, beat, video);
    if stages.is_empty() {
        let strokes = drawn_frame(clip, project.written_beat(clip, beat))?;
        let image = compositor::Image { slot: track.id.0 * 4, pixels: compositor::Pixels::Drawn(strokes), size };
        return Some(compositor::Layer { image, blend: None, aspect, effects: look.effects, opacity: look.opacity });
    }
    let (pixels, frame_size, time, fps, _) = drawn_pixels(project, clip, beat)?;
    let images = if stages.iter().any(|s| !s.inputs().is_empty()) { input_images(ui, project, &stages, beat, video) } else { Vec::new() };
    let (texture, error) = video.ofx.process(ui.ctx(), crate::ofx::Frame { track: track.id, pixels, size: frame_size, time, fps, chain: &stages, images, source: None });
    if let Some(error) = error {
        overlays.push(Overlay::Notice(error));
    }
    if video.ofx.busy(track.id) {
        overlays.push(Overlay::Busy(top_left(size, aspect, &look)));
    }
    let (_, pixels, image_size) = texture.and_then(|_| video.ofx.image(track.id))?;
    Some(compositor::Layer { image: image(track.id, 0, pixels, image_size), blend: None, aspect, effects: look.effects, opacity: look.opacity })
}

fn notice(painter: &egui::Painter, canvas: Rect, text: &str) {
    let galley = painter.layout(text.to_string(), FontId::proportional(11.0), theme::arm(), canvas.width() - 24.0);
    let size = galley.size();
    let at = pos2(canvas.center().x - size.x * 0.5, canvas.bottom() - size.y - 12.0);
    painter.rect_filled(Rect::from_min_size(at - vec2(6.0, 4.0), size + vec2(12.0, 8.0)), 0.0, Color32::from_black_alpha(190));
    painter.galley(at, galley, theme::arm());
}

pub fn canvas(rect: Rect) -> Rect {
    let aspect = 16.0 / 9.0;
    let size = if rect.aspect_ratio() > aspect {
        vec2(rect.height() * aspect, rect.height())
    } else {
        vec2(rect.width(), rect.width() / aspect)
    };
    Rect::from_center_size(rect.center(), size)
}

/// A track's picture as the compositor got it, before its look, and where its corners landed
/// on screen (top-left, top-right, bottom-right, bottom-left).
pub struct Shown {
    pub track: Uid,
    pub image: compositor::Image,
    pub corners: [Pos2; 4],
    /// How wide it is, as many times as high.
    pub aspect: f32,
}

/// The average colour of a picture around a point (0..1 across and down), five pixels across: a
/// drawn frame drawn into pixels first.
fn sample(image: &compositor::Image, at: [f32; 2]) -> Option<[u8; 3]> {
    let pixels = match &image.pixels {
        compositor::Pixels::Raw(pixels) => pixels.clone(),
        compositor::Pixels::Drawn(strokes) => compositor::rasterize(strokes, image.size).ok()?,
    };
    let [w, h] = [image.size[0] as i64, image.size[1] as i64];
    let (cx, cy) = ((at[0] * w as f32) as i64, (at[1] * h as f32) as i64);
    let mut sum = [0u32; 3];
    let mut n = 0;
    for y in (cy - 2).max(0)..=(cy + 2).min(h - 1) {
        for x in (cx - 2).max(0)..=(cx + 2).min(w - 1) {
            let i = ((y * w + x) * 4) as usize;
            for (s, v) in sum.iter_mut().zip(&pixels[i..i + 3]) {
                *s += *v as u32;
            }
            n += 1;
        }
    }
    Some(sum.map(|s| (s / n.max(1)) as u8))
}

/// The song's picture at `beat` as layers, back to front, for a canvas `size` pixels big: every
/// audible track's but `except`, or `only` one clip's.
#[allow(clippy::too_many_arguments)]
fn song_layers(ui: &Ui, project: &Project, beat: f64, only: Option<Uid>, except: Option<Uid>, video: &mut MediaCache, size: [u32; 2], overlays: &mut Vec<Overlay>) -> Vec<compositor::Layer> {
    let mut layers = Vec::new();
    let audible = project.audible();
    for (track, audible) in project.tracks.iter().zip(audible).rev() {
        if (only.is_none() && !audible) || Some(track.id) == except {
            continue;
        }
        layers.extend(track_layers(ui, project, track, beat, only, video, size, overlays));
    }
    layers
}

/// What a track shows at `beat`, or `only` one clip of it.
#[allow(clippy::too_many_arguments)]
fn track_layers(ui: &Ui, project: &Project, track: &Track, beat: f64, only: Option<Uid>, video: &mut MediaCache, size: [u32; 2], overlays: &mut Vec<Overlay>) -> Vec<compositor::Layer> {
    let mut layers = Vec::new();
    let mut drawn = false;
    for clip in &track.clips {
        let inside = match only {
            Some(id) => clip.id == id,
            None => !clip.muted && clip.kind().is_picture() && beat >= clip.start && beat < clip.end(),
        };
        if inside {
            let at = if only.is_some() { beat.clamp(clip.start, clip.end() - 1e-6) } else { beat };
            layers.extend(match clip.kind() {
                crate::model::ClipKind::Animation => animation_layer(ui, project, track, clip, at, video, size, overlays),
                _ => layer(ui, project, track, clip, at, video, size, overlays),
            });
            drawn = true;
        }
    }
    if !drawn && only.is_none() {
        films::stand_by(track, video);
        if let Some((film, at)) = films::showing(track, &video.heard) {
            layers.extend(film_layer(ui, project, track, film, at, beat, video, size, overlays));
        } else if generates(track) {
            layers.extend(generator_layer(ui, project, track, beat, video, size, overlays));
        }
    }
    for layer in &mut layers {
        give_mattes(ui, project, &mut layer.effects, track.id, beat, video, size);
    }
    layers
}

/// What `track` shows at `beat`, where it has a picture there.
pub fn track_picture(ui: &Ui, project: &Project, track: &Track, beat: f64, video: &mut MediaCache) -> Option<compositor::Layer> {
    track_layers(ui, project, track, beat, None, video, MATTE_SIZE, &mut Vec::new()).into_iter().rfind(|l| l.image.slot % 4 != PLACEHOLDER)
}

/// What the master's effects do to the song's picture at `beat`.
pub fn finish(ui: &Ui, project: &Project, beat: f64, video: &mut MediaCache, size: [u32; 2]) -> compositor::Look {
    let mut finish = look::finish(&project.master, beat, &video.heard);
    give_mattes(ui, project, &mut finish.effects, project.master.id, beat, video, size);
    finish
}

/// The song's picture behind a painted frame: every audible track's but `except`'s.
pub fn backdrop(ui: &Ui, project: &Project, beat: f64, except: Uid, video: &mut MediaCache, size: [u32; 2]) -> Vec<compositor::Layer> {
    song_layers(ui, project, beat, None, Some(except), video, size, &mut Vec::new())
}

pub fn composite(ui: &mut Ui, rect: Rect, project: &Project, beat: f64, only: Option<Uid>, video: &mut MediaCache) -> Vec<Shown> {
    let canvas = canvas(rect);
    let painter = ui.painter_at(canvas);
    painter.rect_filled(canvas, 0.0, Color32::BLACK);
    let ppp = ui.ctx().pixels_per_point();
    let size = [((canvas.width() * ppp).round() as u32).max(1), ((canvas.height() * ppp).round() as u32).max(1)];
    let mut overlays = Vec::new();
    let layers = song_layers(ui, project, beat, only, None, video, size, &mut overlays);
    let at = |p: [f32; 2]| canvas.min + vec2(p[0], p[1]) / ppp;
    let shown = layers
        .iter()
        .filter_map(|l| {
            let corners = compositor::corners(size, &compositor::Camera::default(), l.aspect, &l.transforms())?;
            Some(Shown { track: Uid(l.image.slot / 4), image: l.image.clone(), corners: corners.map(at), aspect: l.aspect })
        })
        .collect();
    // The master's effects are the whole song's, not a clip's on its own.
    let finish = only.is_none().then(|| finish(ui, project, beat, video, size));
    let scene = compositor::Scene { size, camera: compositor::Camera::default(), layers, finish };
    match video.screen.as_mut() {
        Some(screen) => {
            let texture = screen.show(&scene);
            painter.image(texture, canvas, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        None => overlays.push(Overlay::Notice("The video preview needs a GPU".into())),
    }
    for overlay in overlays {
        match overlay {
            Overlay::Missing { at: p, title, status } => {
                painter.text(at(p) - vec2(0.0, 8.0), Align2::CENTER_CENTER, title, FontId::proportional(14.0), Color32::WHITE);
                painter.text(at(p) + vec2(0.0, 10.0), Align2::CENTER_CENTER, status, FontId::proportional(11.0), Color32::from_white_alpha(170));
            }
            Overlay::Busy(p) => {
                painter.text(at(p), Align2::LEFT_TOP, "Rendering…", FontId::proportional(11.0), Color32::from_white_alpha(200));
            }
            Overlay::Notice(text) => notice(&painter, canvas, &text),
        }
    }
    widgets::outline(&painter, canvas);
    shown
}

/// Bass and highs shares for spectrum colouring. Amplitudes rather than energies, with the upper bands
/// lifted, so a full mix doesn't read as solid bass.
fn spectrum_weights(low: f32, mid: f32, high: f32) -> (f32, f32) {
    let (l, m, h) = (low.sqrt(), mid.sqrt() * 1.6, high.sqrt() * 3.0);
    let total = l + m + h;
    if total <= 1e-9 { (0.0, 0.0) } else { (l / total, h / total) }
}

/// 0 at -48 dB RMS up to 1 at full scale.
fn loudness(energy: f32) -> f32 {
    if energy <= 1e-12 {
        return 0.0;
    }
    ((10.0 * energy.log10() + 48.0) / 48.0).clamp(0.0, 1.0)
}

/// How waveforms are coloured, by the setting: `color` (the track's) or by their spectrum or loudness,
/// as see-through as `color` is.
fn wave_tint(color: Color32) -> super::waveform::Tint {
    let opacity = color.a() as f32 / 255.0;
    match theme::wave_colors() {
        theme::WaveColors::Track => super::waveform::Tint::Flat(color),
        theme::WaveColors::Spectrum => super::waveform::Tint::Spectrum(opacity),
        theme::WaveColors::Loudness => super::waveform::Tint::Loudness(opacity),
    }
}

/// The weights a column of `tint` carries, from the energy of its bass, mids and highs.
fn tint_weights(tint: super::waveform::Tint, [low, mid, high]: [f32; 3]) -> (f32, f32) {
    match tint {
        super::waveform::Tint::Spectrum(_) => spectrum_weights(low, mid, high),
        super::waveform::Tint::Loudness(_) => (loudness(low + mid + high), 0.0),
        super::waveform::Tint::Flat(_) => (0.0, 0.0),
    }
}

/// Draws `buffer` across `rect` by the GPU at any zoom, `pos_at` giving the sample each x plays (NaN
/// where nothing does): a pixel holding less than a sample spans what the line through the samples
/// crosses there, so a wave whose time is stretched unevenly (closer in at its start) stays one band
/// in waveforms' colours.
pub fn paint_columns(painter: &egui::Painter, rect: Rect, buffer: &AudioBuffer, pos_at: &dyn Fn(f32) -> f64, color: Color32) {
    let visible = painter.clip_rect().intersect(rect);
    if visible.width() <= 0.0 {
        return;
    }
    let band = Rect::from_x_y_ranges(visible.x_range(), rect.y_range());
    let px = 1.0 / painter.ctx().pixels_per_point();
    let tint = wave_tint(color);
    // Both sides between their samples, by straight lines.
    let at = |p: f64| -> Option<[f32; 2]> {
        let i = p.floor();
        if i < 0.0 || i as usize + 1 >= buffer.len() {
            return None;
        }
        let (i, f) = (i as usize, (p - i) as f32);
        Some([buffer.left[i] + (buffer.left[i + 1] - buffer.left[i]) * f, buffer.right[i] + (buffer.right[i + 1] - buffer.right[i]) * f])
    };
    let gap = [super::waveform::GAP[0], super::waveform::GAP[1], 0.0, 0.0];
    let columns = (0..super::waveform::columns_for(painter, band))
        .map(|k| {
            let x = band.left() + k as f32 * px;
            let (p, q) = (pos_at(x), pos_at(x + px));
            if !p.is_finite() || !q.is_finite() {
                return gap;
            }
            let (a, b) = (p.min(q), p.max(q));
            let ends = [at(a), at(b)].into_iter().flatten().flatten();
            let inside = if a.ceil() <= b.floor() { buffer.range(a.ceil(), b.floor() + 1.0) } else { None };
            let (lo, hi) = ends.chain(inside.into_iter().flatten()).fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
            if lo > hi {
                return gap;
            }
            let (wa, wb) = tint_weights(tint, buffer.bands(a, b).unwrap_or_default());
            [lo.clamp(-1.0, 1.0) * 0.96, hi.clamp(-1.0, 1.0) * 0.96, wa, wb]
        })
        .collect();
    super::waveform::paint_tinted(painter, band, columns, tint);
}

/// Draws `buffer` across `rect`, `gain` dB louder than it is, `pos_at` giving the sample each x plays
/// (NaN where nothing does).
pub fn paint_samples(painter: &egui::Painter, rect: Rect, buffer: &AudioBuffer, pos_at: &dyn Fn(f32) -> f64, gain: f32, color: Color32) {
    let gain = crate::audio::dsp::db_to_gain(gain as f64) as f32;
    paint_mix(painter, rect, buffer, &|x| {
        let p = pos_at(x);
        if p.is_finite() { vec![(p, gain)] } else { Vec::new() }
    }, color);
}

/// The bands of `paint_mix`, a column each `px` wide from `left`: each from the lowest to the highest
/// it goes between its edges, so it meets the ones beside it.
fn mix_columns(buffer: &AudioBuffer, at: &dyn Fn(f32) -> Vec<(f64, f32)>, left: f32, px: f32, count: usize, tint: super::waveform::Tint) -> Vec<[f32; 4]> {
    let gap = [super::waveform::GAP[0], super::waveform::GAP[1], 0.0, 0.0];
    (0..count)
        .map(|k| {
            let x = left + k as f32 * px;
            let (now, next) = (at(x), at(x + px));
            let (mut lo, mut hi, mut bands, mut any) = (0.0f32, 0.0f32, [0.0f32; 3], false);
            for (i, &(p, gain)) in now.iter().enumerate() {
                let q = next.get(i).map_or(p, |v| v.0);
                let (a, b) = (p.min(q), p.max(q));
                // As far as the next column starts, so the two always meet.
                let Some([l, h]) = buffer.range(a, b.floor() + 1.0) else { continue };
                any = true;
                lo += l * gain;
                hi += h * gain;
                let [bl, bm, bh] = buffer.bands(a, b).unwrap_or_default();
                let energy = gain * gain;
                bands = [bands[0] + bl * energy, bands[1] + bm * energy, bands[2] + bh * energy];
            }
            if !any {
                return gap;
            }
            let (wa, wb) = tint_weights(tint, bands);
            [lo.clamp(-1.0, 1.0) * 0.96, hi.clamp(-1.0, 1.0) * 0.96, wa, wb]
        })
        .collect()
}

/// Draws `buffer` across `rect` as it sounds: `at` gives, for each x, every stretch of it sounding
/// there (two where slices crossfade), as the sample it plays and its gain, so fades and crossfades
/// show in the wave as they are heard.
pub fn paint_mix(painter: &egui::Painter, rect: Rect, buffer: &AudioBuffer, at: &dyn Fn(f32) -> Vec<(f64, f32)>, color: Color32) {
    let visible = painter.clip_rect().intersect(rect);
    if visible.width() <= 0.0 {
        return;
    }
    let mid = rect.center().y;
    let half = rect.height() * 0.48;
    let y = |v: f32| mid - v.clamp(-1.0, 1.0) * half;
    let px = 1.0 / painter.ctx().pixels_per_point();
    let first = |x: f32| at(x).first().map_or(f64::NAN, |v| v.0);
    let step = |x: f32| (first(x + px) - first(x)).abs();
    // A gap (nothing sounding there) says nothing about how much a pixel holds.
    let span = [visible.left(), visible.center().x, visible.right() - px].into_iter().map(step).filter(|s| s.is_finite()).fold(f64::INFINITY, f64::min);
    if span >= 1.0 {
        // At least a sample per pixel: min/max bands, drawn by the GPU, each stretch sounding there
        // added in at its gain.
        let band = Rect::from_x_y_ranges(visible.x_range(), rect.y_range());
        let tint = wave_tint(color);
        let columns = mix_columns(buffer, at, band.left(), px, super::waveform::columns_for(painter, band), tint);
        super::waveform::paint_tinted(painter, band, columns, tint);
        return;
    }
    // Zoomed in past a sample a pixel: the line through what sounds, a stretch at a time added in.
    let value = |p: f64| {
        let i = p.floor();
        if i < 0.0 || i as usize + 1 >= buffer.len() {
            return None;
        }
        let (a, b) = (buffer.sample(i as usize), buffer.sample(i as usize + 1));
        Some(a + (b - a) * (p - i) as f32)
    };
    let mix = |x: f32| -> Option<f32> {
        let voices = at(x);
        let mut sum = None;
        for (p, gain) in voices {
            if let Some(v) = value(p) {
                sum = Some(sum.unwrap_or(0.0) + v * gain);
            }
        }
        sum
    };
    let mut lines: Vec<Vec<Pos2>> = vec![Vec::new()];
    let mut x = visible.left() - px;
    while x <= visible.right() + px {
        match mix(x) {
            Some(v) => lines.last_mut().unwrap().push(pos2(x, y(v))),
            None if !lines.last().unwrap().is_empty() => lines.push(Vec::new()),
            None => {}
        }
        x += px * 0.5;
    }
    for line in lines.into_iter().filter(|l| l.len() > 1) {
        painter.add(Shape::line(line, Stroke::new(1.2_f32, color)));
    }
    // Close enough to see them, the samples themselves, where one stretch sounds.
    if span / (px as f64) < 1.0 / 6.0 {
        let (x0, x1) = (visible.left().floor() as i32, visible.right().ceil() as i32);
        for x in x0 - 1..=x1 {
            let (now, next) = (at(x as f32), at(x as f32 + 1.0));
            let (Some(&(a, gain)), Some(&(b, _))) = (now.first(), next.first()) else { continue };
            if now.len() != 1 || (b - a).abs() > 64.0 || (b - a).abs() < 1e-12 {
                continue;
            }
            let ks: Box<dyn Iterator<Item = i64>> = if b > a { Box::new(a.ceil() as i64..b.ceil() as i64) } else { Box::new((b.floor() as i64 + 1..=a.floor() as i64).rev()) };
            for k in ks {
                if k >= 0 && (k as usize) < buffer.len() {
                    let px = x as f32 + ((k as f64 - a) / (b - a)) as f32;
                    painter.circle_filled(pos2(px, y(buffer.sample(k as usize) * gain)), 2.0, color);
                }
            }
        }
    }
    painter.line_segment([pos2(visible.left(), mid), pos2(visible.right(), mid)], Stroke::new(1.0_f32, color.gamma_multiply(0.25)));
}

pub fn paint_waveform(painter: &egui::Painter, rect: Rect, peaks: &Peaks, t0: f64, t1: f64, color: Color32) {
    let n = super::waveform::columns_for(painter, rect);
    let span = (t1 - t0) / n as f64;
    let columns = (0..n)
        .map(|i| {
            let from = t0 + i as f64 * span;
            peaks.range(from, from + span).map_or(super::waveform::GAP, |[lo, hi]| [lo.clamp(-1.0, 1.0), hi.clamp(-1.0, 1.0)])
        })
        .collect();
    super::waveform::paint(painter, rect, columns, color);
}

/// The file selected in the browser, its picture or its wave, and the loop it plays as.
fn file_panel(table: &mut Table<'_>, session: &mut Session, media: &mut MediaCache) {
    let Some(preview) = session.preview_file.as_mut() else { return };
    let path = preview.path.clone();
    let name = path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
    let (mut close, mut command) = (false, None);
    table.title_with("Preview", &name, |ui| {
        if widgets::segment(ui, false, "Timeline").on_hover_text("Back to the timeline preview").clicked() {
            close = true;
        }
    })
    .on_hover_text(path.display().to_string());
    // Leaves room under the picture for the rows of controls.
    let height = (table.width() * 9.0 / 16.0).min(table.room() - widgets::rows_height(2)).max(40.0);
    let (painter, graph) = table.graph("Picture", height, Sense::hover());
    let canvas = graph.rect;
    painter.rect_filled(canvas, 0.0, Color32::BLACK);
    let info = media.info(&path);
    let duration = info.map_or(0.0, |i| i.duration);
    // Where the loop is, in its beats, and the second of the file playing there.
    let take = preview.take;
    let beat = preview.now();
    let now = take.map_or(0.0, |t| t.source(beat)).min(duration);
    match info {
        Some(i) if i.has_video => {
            media.set_live(preview.playing());
            if let Some(frame) = media.frame(table.ui().ctx(), &path, now) {
                let (texture, aspect) = (frame.nearest(), frame.aspect);
                let fit = if aspect >= canvas.aspect_ratio() {
                    vec2(canvas.width(), canvas.width() / aspect)
                } else {
                    vec2(canvas.height() * aspect, canvas.height())
                };
                let r = Rect::from_center_size(canvas.center(), fit);
                textured(&painter, texture, [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()], Color32::WHITE);
            }
        }
        Some(_) => match media.peaks(&path) {
            Some(peaks) => {
                let wave = canvas.shrink2(vec2(8.0, canvas.height() * 0.15));
                let x_at = |t: f64| wave.left() + wave.width() * (t / duration.max(1e-6)) as f32;
                paint_waveform(&painter, wave, &peaks, 0.0, duration, ClipKind::Audio.default_color());
                // What the loop leaves out of the file is dimmed.
                if let Some(t) = take {
                    let end = t.source(t.beats);
                    if end < duration {
                        painter.rect_filled(Rect::from_min_max(pos2(x_at(end), canvas.top()), canvas.max), 0.0, Color32::from_black_alpha(150));
                    }
                }
                painter.line_segment([pos2(x_at(now), canvas.top()), pos2(x_at(now), canvas.bottom())], Stroke::new(1.0_f32, theme::playhead()));
            }
            None => {
                widgets::placeholder(&painter, canvas, "Reading audio…");
            }
        },
        None => {
            let text = media.error(&path).map_or("Probing…".to_string(), |e| e.lines().next().unwrap_or("Error").to_string());
            widgets::placeholder(&painter, canvas, &text);
        }
    }
    table.line(|ui| {
        if widgets::toggle_segment(ui, preview.playing(), "⏸", "▶").on_hover_text(if preview.playing() { "Pause" } else { "Play, from the song's next beat" }).clicked() {
            command = Some(if preview.playing() { preview.pause() } else { preview.play() });
        }
        let cell = |ui: &mut Ui, text: String, hint: String| {
            widgets::readout_cell(ui, text).on_hover_text(hint);
        };
        let (tempo, hint) = match take {
            None => ("Finding tempo…".to_string(), "Looking for the file's tempo".to_string()),
            Some(t) => match t.found {
                Some(bpm) if (t.speed - 1.0).abs() < 1e-4 => (format!("{} BPM", crate::model::format_tempo(bpm)), "Found in the file; it plays as it is".to_string()),
                Some(bpm) => (format!("{} BPM", crate::model::format_tempo(bpm)), format!("Found in the file; it plays {:.1}% {} to fit the song", (t.speed - 1.0).abs() * 100.0, if t.speed > 1.0 { "faster" } else { "slower" })),
                None => ("No tempo".to_string(), "No steady beat found; it plays as it is".to_string()),
            },
        };
        cell(ui, tempo, hint);
        let beats = take.map_or(0.0, |t| t.beats);
        cell(ui, format!("{:.1} / {}", beat, crate::model::format_tempo(beats)), "Where it is in its loop, and how long the loop is, in beats".to_string());
        // The rest of the row is the position in the loop, to click or drag.
        let (bar, response) = ui.allocate_exact_size(vec2(ui.available_width(), theme::ROW_H), Sense::click_and_drag());
        response.widget_info(|| egui::WidgetInfo::slider(true, beat, "Place in the loop"));
        if beats > 0.0 {
            let frac = (beat / beats).clamp(0.0, 1.0) as f32;
            ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * frac, bar.height())), 0.0, theme::accent().gamma_multiply(0.35));
            if (response.clicked() || response.dragged())
                && let Some(p) = response.interact_pointer_pos()
            {
                let to = ((p.x - bar.left()) / bar.width()).clamp(0.0, 1.0) as f64 * beats;
                if let Some(c) = preview.seek(to) {
                    command = Some(c);
                }
            }
            if response.hovered() || response.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
        }
    });
    // How loud it plays, the setting's; heard at once.
    let mut volume = crate::config::settings().preview_volume;
    if table.row("Volume", |ui| widgets::volume_slider(ui, &mut volume)).on_hover_text("How loud files play here, kept in the settings").changed() {
        crate::config::edit_settings(|s| s.preview_volume = volume);
    }
    if preview.playing() {
        table.ui().ctx().request_repaint();
    }
    if close {
        if preview.playing() {
            command = Some(PreviewCommand::Stop);
        }
        session.preview_file = None;
    }
    if command.is_some() {
        session.preview_command = command;
    }
}

/// What a click or a drag in the picture does now, over its corner.
fn hint(painter: &egui::Painter, rect: Rect, text: String) {
    let galley = painter.layout(text, FontId::proportional(11.0), Color32::WHITE, rect.width() - 24.0);
    let place = Rect::from_min_size(rect.left_top() + vec2(8.0, 8.0), galley.size() + vec2(12.0, 8.0));
    painter.rect_filled(place, 0.0, Color32::from_black_alpha(170));
    painter.galley(place.min + vec2(6.0, 4.0), galley, Color32::WHITE);
}

/// Moving a Mask or a Transform by its handles over its track's picture, until Esc.
fn place(ui: &Ui, response: &egui::Response, rect: Rect, project: &mut Project, session: &mut Session, device: Uid, shown: &[Shown]) {
    let beat = session.transport.playhead;
    let found = project.with_master_mut().find_map(|t| {
        let d = t.devices.iter().find(|d| d.id == device && d.is_placed())?;
        let (name, paths, on) = (d.name.clone(), d.is_mask() && d.choice(crate::model::mask::SHAPE) == crate::model::mask::PATH, d.on());
        Some((t, name, paths, on))
    });
    let Some((track, name, paths, on)) = found.filter(|_| !ui.input(|i| i.key_pressed(egui::Key::Escape))) else {
        session.placing = None;
        return;
    };
    let canvas = canvas(rect);
    let size = [canvas.width().round().max(1.0) as u32, canvas.height().round().max(1.0) as u32];
    // Where the track shows nothing now, as over a picture as wide as the song's.
    let aspect = shown.iter().rev().find(|s| s.track == track.id && s.image.slot % 4 != PLACEHOLDER).map_or(crate::model::FRAME_ASPECT, |s| s.aspect);
    let painter = ui.painter_at(rect);
    let text = match look::placing(track, device, beat, aspect, size) {
        Some(placing) => {
            let over = super::placing::Over { canvas, placing, beat, playing: session.transport.playing };
            if let Some(label) = super::placing::handles(&painter, response, track, device, &over) {
                session.action_label = Some(label);
            }
            let points = if paths { " · Double-click the line for a point, a point to curve it; right-click takes one out" } else { "" };
            format!("{name} on {}{points} · Shift turns by 15° · Esc to stop", track.name)
        }
        None if !on => format!("{name} on {} is off", track.name),
        None => format!("{name} on {} is out of sight", track.name),
    };
    // Out of the way of what is dragged.
    if !response.dragged() {
        hint(&painter, rect, text);
    }
}

/// Picking a Chroma Key's screen colour: a click on its track's picture takes the colour there,
/// as the key sees it.
fn pick_key(ui: &Ui, response: &egui::Response, rect: Rect, project: &Project, session: &mut Session, device: Uid, shown: &[Shown]) {
    let Some(track) = project.track_of_device(device) else {
        session.key_pick = None;
        return;
    };
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        session.key_pick = None;
        return;
    }
    let picture = shown.iter().rev().find(|s| s.track == track.id);
    let text = match picture {
        Some(_) => format!("Click the screen in {} to key its colour · Esc to stop", track.name),
        None => format!("{} shows no picture here", track.name),
    };
    let painter = ui.painter_at(rect);
    hint(&painter, rect, text);
    let Some(pointer) = response.hover_pos() else { return };
    let under = picture.and_then(|s| Some((s, compositor::Plane::new(s.corners.map(|c| [c.x, c.y])).at([pointer.x, pointer.y])?))).filter(|(_, at)| at.iter().all(|v| (0.0..=1.0).contains(v)));
    if let Some((s, at)) = under
        && let Some(color) = sample(&s.image, at)
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        painter.circle(pointer + vec2(18.0, 18.0), 9.0, Color32::from_rgb(color[0], color[1], color[2]), Stroke::new(1.5_f32, Color32::WHITE));
        if response.clicked() {
            session.picked_key = Some((device, color));
            session.key_pick = None;
        }
    }
}

/// The picture of the song at the playhead, or of the file selected in the browser: a table, its
/// rows meeting the picture and the panel's edges.
/// `heard` is the project as the Clip Launcher has it heard, which it then shows.
pub fn panel(ui: &mut Ui, project: &mut Project, heard: Option<&Project>, session: &mut Session, media: &mut MediaCache) {
    widgets::table(ui, |table| {
        if session.preview_file.is_some() {
            file_panel(table, session, media);
        } else {
            song_panel(table, project, heard, session, media);
        }
    });
}

fn song_panel(table: &mut Table<'_>, edited: &mut Project, heard: Option<&Project>, session: &mut Session, media: &mut MediaCache) {
    let project = heard.unwrap_or(edited);
    let playhead = session.transport.playhead;
    let seconds = project.beats_to_seconds(playhead);
    table.title_with("Preview", "", |ui| {
        widgets::readout_cell(ui, super::axis::format_time(seconds));
    });
    let (painter, response) = table.graph("Picture", table.width() * 9.0 / 16.0, if session.placing.is_some() { Sense::click_and_drag() } else { Sense::click() });
    let (ui, rect) = (table.ui(), response.rect);
    // Black to the panel's edges, the picture letterboxed in it.
    painter.rect_filled(rect, 0.0, Color32::BLACK);
    session.people.place_whole(ui, On::Picture, canvas(rect), rect);
    media.set_live(session.transport.playing);
    let shown = composite(ui, rect, project, playhead, None, media);
    if let Some(device) = session.key_pick {
        pick_key(ui, &response, rect, project, session, device, &shown);
    }
    for track in &project.tracks {
        for clip in track.clips.iter().filter(|c| c.kind().is_picture() && playhead >= c.start && playhead < c.end()) {
            table.note(format!("{} · {}", track.name, clip.name));
        }
    }
    if let Some(device) = session.placing.filter(|_| session.key_pick.is_none()) {
        place(table.ui(), &response, rect, edited, session, device, &shown);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looped_waveforms_stay_cheap_when_the_view_spans_whole_loops() {
        let n = 48000;
        let samples: Vec<f32> = (0..n).map(|i| (i as f32 * 0.01).sin()).collect();
        let buffer = AudioBuffer::new(48000, samples.clone(), samples);
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 60.0));
        let pos_at = |x: f32| (x as f64 / 400.0).fract() * n as f64;
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| paint_samples(&ui.painter().with_clip_rect(rect), rect, &buffer, &pos_at, 0.0, Color32::WHITE));
        });
        assert!(output.shapes.len() < 2000, "{} shapes", output.shapes.len());
    }

    #[test]
    fn a_waveforms_columns_meet_the_ones_beside_them() {
        // A kick driven flat: long flat tops with steep ways between them, then a low tail; and one
        // that jumps from each sample to the next.
        let kick: Vec<f32> = (0..24000).map(|i| ((60.0 * (1.0 - (-(i as f32) / 4000.0).exp())).sin() * 4.0 * (-(i as f32) / 6000.0).exp()).clamp(-1.0, 1.0)).collect();
        let jumps: Vec<f32> = (0..1600).map(|i| if i % 2 == 0 { 0.9 } else { -0.9 }).collect();
        for samples in [kick, jumps] {
            let buffer = AudioBuffer::new(48000, samples.clone(), samples);
            for (scale, width) in [(1.0f32, 200.0f32), (2.0, 200.0), (1.0, 317.0), (2.0, 317.0), (1.0, 800.0), (2.0, 400.0)] {
                let per_point = buffer.len() as f64 / width as f64;
                let columns = mix_columns(&buffer, &|x| vec![((x - 10.0) as f64 * per_point, 1.0)], 10.0, 1.0 / scale, (width * scale) as usize, crate::ui::waveform::Tint::Flat(Color32::WHITE));
                assert!(columns.iter().all(|c| c[0] <= c[1]), "{scale}x, {width} wide: none is empty");
                for (k, pair) in columns.windows(2).enumerate() {
                    assert!(pair[0][0] <= pair[1][1] && pair[1][0] <= pair[0][1], "{scale}x, {width} wide: {:?} at {k} doesn't meet {:?}", pair[0], pair[1]);
                }
            }
        }
    }
}

