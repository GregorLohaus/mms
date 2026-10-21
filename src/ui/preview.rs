use std::sync::Arc;
use eframe::egui::{
    self, Align2, Color32, FontId, Mesh, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2,
};

use super::theme;
use crate::audio_data::AudioBuffer;
use crate::media_cache::{Flow, MediaCache, Peaks};
use crate::model::{Clip, ClipContent, ClipKind, ParamTarget, PictureMode, Project, Track, Uid};
use crate::session::{PreviewCommand, Session};

pub struct Look {
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    pub rotation: f32,
    pub opacity: f32,
    pub brightness: f32,
    pub saturation: f32,
    pub contrast: f32,
    pub hue: f32,
    pub blur: f32,
}

impl Look {
    pub fn graded(&self) -> bool {
        self.brightness.abs() > 1e-3 || self.contrast.abs() > 1e-3 || (self.saturation - 1.0).abs() > 1e-3 || self.hue.abs() > 0.05 || self.blur > 0.05
    }
}

fn device_value(track: &Track, device: &str, param: &str, beat: f64, fallback: f32) -> f32 {
    let Some(d) = track.devices.iter().find(|d| d.enabled && d.name == device) else {
        return fallback;
    };
    let Some(index) = d.params.iter().position(|p| p.name == param) else {
        return fallback;
    };
    let p = &d.params[index];
    let v = track
        .automated_value(ParamTarget::Device { device: d.id, param: index }, beat)
        .unwrap_or(p.value);
    p.denormalize(v)
}

pub fn look(track: &Track, beat: f64) -> Look {
    Look {
        x: device_value(track, "Transform", "X", beat, 0.0) / 100.0,
        y: device_value(track, "Transform", "Y", beat, 0.0) / 100.0,
        scale: device_value(track, "Transform", "Scale", beat, 100.0) / 100.0,
        rotation: device_value(track, "Transform", "Rotation", beat, 0.0).to_radians(),
        opacity: (device_value(track, "Transform", "Opacity", beat, 100.0) / 100.0).clamp(0.0, 1.0),
        brightness: device_value(track, "Color", "Brightness", beat, 0.0) / 100.0,
        saturation: device_value(track, "Color", "Saturation", beat, 100.0) / 100.0,
        contrast: device_value(track, "Color", "Contrast", beat, 0.0) / 100.0,
        hue: device_value(track, "Color", "Hue", beat, 0.0),
        blur: device_value(track, "Blur", "Radius", beat, 0.0),
    }
}

fn quad(canvas: Rect, aspect: f32, look: &Look) -> [Pos2; 4] {
    let fit = if aspect >= canvas.aspect_ratio() {
        vec2(canvas.width(), canvas.width() / aspect)
    } else {
        vec2(canvas.height() * aspect, canvas.height())
    };
    let half = fit * 0.5 * look.scale;
    let center = canvas.center() + vec2(look.x * canvas.width() / 2.0, -look.y * canvas.height() / 2.0);
    let rot = egui::emath::Rot2::from_angle(look.rotation);
    [
        center + rot * vec2(-half.x, -half.y),
        center + rot * vec2(half.x, -half.y),
        center + rot * vec2(half.x, half.y),
        center + rot * vec2(-half.x, half.y),
    ]
}

fn tint(look: &Look) -> Color32 {
    let b = (1.0 + look.brightness.min(0.0)).clamp(0.0, 1.0);
    let a = look.opacity;
    Color32::from_rgba_unmultiplied((255.0 * b) as u8, (255.0 * b) as u8, (255.0 * b) as u8, (255.0 * a) as u8)
}

fn textured(painter: &egui::Painter, texture: egui::TextureId, corners: [Pos2; 4], color: Color32) {
    let mut mesh = Mesh::with_texture(texture);
    let uvs = [pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)];
    for (p, uv) in corners.iter().zip(uvs) {
        mesh.vertices.push(egui::epaint::Vertex { pos: *p, uv, color });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    painter.add(Shape::mesh(mesh));
}

fn graded_texture(ctx: &egui::Context, track: Uid, frame: &crate::media_cache::Frame, look: &Look) -> egui::TextureId {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (std::sync::Arc::as_ptr(&frame.pixels) as usize).hash(&mut h);
    for v in [look.brightness, look.contrast, look.saturation, look.hue, look.blur] {
        v.to_bits().hash(&mut h);
    }
    let key = h.finish();
    let id = egui::Id::new(("graded_frame", track));
    let cached = ctx.data(|d| d.get_temp::<(u64, egui::TextureHandle)>(id));
    if let Some((k, texture)) = &cached
        && *k == key
    {
        return texture.id();
    }
    let pixels = crate::render::grade(&frame.pixels, frame.size[0], frame.size[1], look).unwrap_or_else(|| frame.pixels.to_vec());
    let image = egui::ColorImage::from_rgba_unmultiplied(frame.size, &pixels);
    let texture = match cached {
        Some((_, mut texture)) => {
            texture.set(image, egui::TextureOptions::LINEAR);
            texture
        }
        None => ctx.load_texture(format!("graded-{}", track.0), image, egui::TextureOptions::LINEAR),
    };
    let id_out = texture.id();
    ctx.data_mut(|d| d.insert_temp(id, (key, texture)));
    id_out
}

fn active_clip(track: &Track, beat: f64) -> Option<&Clip> {
    track.clips.iter().find(|c| !c.muted && c.kind() == crate::model::ClipKind::Video && beat >= c.start && beat < c.end())
}

type SourceFrame = (Arc<Vec<u8>>, [usize; 2], f64, f64, Option<std::path::PathBuf>);

fn source_frame(ui: &Ui, project: &Project, track: &Track, beat: f64, video: &mut MediaCache) -> Option<SourceFrame> {
    let clip = active_clip(track, beat)?;
    let ClipContent::Video(media) = &clip.content else { return None };
    let local = media.source_of(clip.content_at(beat - clip.start), 60.0 / project.tempo).max(0.0);
    let frame = video.frame(ui.ctx(), media.path.as_deref()?, local)?;
    Some((frame.pixels, frame.size, (local * frame.fps).floor(), frame.fps, media.path.clone()))
}

fn hidden_output(ui: &Ui, project: &Project, track: &Track, beat: f64, video: &mut MediaCache) -> Option<crate::ofx::Image> {
    let stages = ofx_stages(track, beat);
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

fn input_images(ui: &Ui, project: &Project, stages: &[crate::ofx::Stage], beat: f64, video: &mut MediaCache) -> Vec<crate::ofx::Image> {
    let mut images: Vec<crate::ofx::Image> = Vec::new();
    let audible = project.audible();
    for (_, source) in stages.iter().flat_map(|s| &s.inputs) {
        if images.iter().any(|i| i.0 == *source) {
            continue;
        }
        let Some(index) = project.tracks.iter().position(|t| t.id == *source) else { continue };
        let track = &project.tracks[index];
        let shown = audible[index] && (active_clip(track, beat).is_some() || generates(track));
        let processed = !ofx_stages(track, beat).is_empty();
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

pub const GENERATOR_SIZE: [usize; 2] = [1280, 720];
pub const GENERATOR_FPS: f64 = 30.0;

pub fn generates(track: &Track) -> bool {
    track.devices.iter().find(|d| d.enabled && d.plugin.as_ref().is_some_and(|p| p.format == crate::model::PluginFormat::Ofx)).is_some_and(|d| d.generator())
}

fn generator_layer(ui: &Ui, painter: &egui::Painter, canvas: Rect, project: &Project, track: &Track, beat: f64, video: &mut MediaCache) {
    let look = look(track, beat);
    if look.opacity <= 0.001 {
        return;
    }
    let stages = ofx_stages(track, beat);
    let images = input_images(ui, project, &stages, beat, video);
    let time = (project.beats_to_seconds(beat) * GENERATOR_FPS).floor();
    let (texture, error) = video.ofx.process(
        ui.ctx(),
        crate::ofx::Frame { track: track.id, pixels: blank(GENERATOR_SIZE), size: GENERATOR_SIZE, time, fps: GENERATOR_FPS, chain: &stages, images, source: None },
    );
    let corners = quad(canvas, GENERATOR_SIZE[0] as f32 / GENERATOR_SIZE[1] as f32, &look);
    if let Some(texture) = texture {
        textured(painter, texture, corners, tint(&look));
    }
    if let Some(error) = error {
        notice(painter, canvas, &error);
    }
}

pub fn ofx_stages(track: &Track, beat: f64) -> Vec<crate::ofx::Stage> {
    track
        .devices
        .iter()
        .filter(|d| d.enabled)
        .filter_map(|d| {
            let plugin = d.plugin.as_ref().filter(|p| p.format == crate::model::PluginFormat::Ofx)?;
            let values = d
                .params
                .iter()
                .enumerate()
                .map(|(index, p)| {
                    let v = track.automated_value(ParamTarget::Device { device: d.id, param: index }, beat).unwrap_or(p.value);
                    (p.id, p.denormalize(v) as f64)
                })
                .collect();
            let path = crate::plugin::locate(plugin.format, &plugin.id, &plugin.path).unwrap_or_else(|| plugin.path.clone());
            Some(crate::ofx::Stage { device: d.id, path, id: plugin.id.clone(), values, state: plugin.state.clone(), inputs: crate::ofx::stage_inputs(d), main: d.main_input().map(String::from), extras: crate::ofx::stage_extras(d) })
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn layer(ui: &Ui, painter: &egui::Painter, canvas: Rect, project: &Project, track: &Track, clip: &Clip, beat: f64, video: &mut MediaCache) {
    let ClipContent::Video(media) = &clip.content else { return };
    let mut look = look(track, beat);
    look.opacity *= clip.fade_gain(beat);
    if look.opacity <= 0.001 {
        return;
    }
    let content = clip.content_at(beat - clip.start);
    let local = media.source_of(content, 60.0 / project.tempo).max(0.0);
    let reversed = video.live() && media.reversed_at(content);
    if video.live()
        && let Some(path) = media.path.as_deref()
        && let Some(next) = clip.next_jump(beat - clip.start, project.tempo / 60.0)
    {
        let target = media.source_of(next, 60.0 / project.tempo).max(0.0);
        video.prefetch(path, target, media.reversed_at(next));
    }
    let frame = media.path.as_deref().and_then(|p| match media.picture {
        PictureMode::Flow => match video.flow(p) {
            Flow::Ready(flow) => video.frame_toward(ui.ctx(), &flow, local, reversed).or_else(|| video.frame_toward(ui.ctx(), p, local, reversed)),
            _ => video.frame_toward(ui.ctx(), p, local, reversed),
        },
        _ => video.frame_toward(ui.ctx(), p, local, reversed),
    });
    let stages = ofx_stages(track, beat);
    let images = if stages.iter().any(|s| !s.inputs.is_empty()) { input_images(ui, project, &stages, beat, video) } else { Vec::new() };
    match frame {
        Some(frame) => {
            let corners = quad(canvas, frame.aspect, &look);
            let processed = (!stages.is_empty()).then(|| {
                video.ofx.process(
                    ui.ctx(),
                    crate::ofx::Frame { track: track.id, pixels: frame.pixels.clone(), size: frame.size, time: (local * frame.fps).floor(), fps: frame.fps, chain: &stages, images, source: media.path.clone() },
                )
            });
            let ofx = processed.as_ref().and_then(|p| p.0);
            let graded = ofx.is_none() && look.graded();
            match media.picture {
                _ if ofx.is_some() => textured(painter, ofx.unwrap(), corners, tint(&look)),
                _ if graded => {
                    let opacity = Color32::from_rgba_unmultiplied(255, 255, 255, (255.0 * look.opacity) as u8);
                    textured(painter, graded_texture(ui.ctx(), track.id, &frame, &look), corners, opacity);
                }
                PictureMode::Hold => textured(painter, frame.nearest(), corners, tint(&look)),
                PictureMode::Blend | PictureMode::Flow => {
                    textured(painter, frame.older, corners, tint(&look));
                    if frame.mix > 0.0 && frame.newer != frame.older {
                        textured(painter, frame.newer, corners, tint(&look).gamma_multiply(frame.mix));
                    }
                }
            }
            if ofx.is_some() && look.brightness > 0.0 {
                let glow = Color32::from_white_alpha((look.brightness.min(1.0) * look.opacity * 200.0) as u8);
                painter.add(Shape::convex_polygon(corners.to_vec(), glow, Stroke::NONE));
            }
            if ofx.is_some() && look.saturation < 0.99 {
                let gray = Color32::from_gray(128).gamma_multiply((1.0 - look.saturation).clamp(0.0, 1.0) * 0.6 * look.opacity);
                painter.add(Shape::convex_polygon(corners.to_vec(), gray, Stroke::NONE));
            }
            if let Some((_, Some(error))) = &processed {
                notice(painter, canvas, error);
            }
            if video.ofx.busy(track.id) {
                let at = Rect::from_points(&corners).left_top() + vec2(8.0, 8.0);
                painter.text(at, Align2::LEFT_TOP, "Rendering…", FontId::proportional(11.0), Color32::from_white_alpha(200));
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        None => {
            let corners = quad(canvas, 16.0 / 9.0, &look);
            let fill = clip.tint(track.color).gamma_multiply(0.8 * look.opacity);
            painter.add(Shape::convex_polygon(corners.to_vec(), fill, Stroke::new(1.0, Color32::from_white_alpha(60))));
            let status = match media.path.as_deref() {
                None => "No media".to_string(),
                Some(p) => video.error(p).map_or("Loading…".into(), |e| e.lines().next().unwrap_or("Error").to_string()),
            };
            let center = Rect::from_points(&corners).center();
            painter.text(center - vec2(0.0, 8.0), Align2::CENTER_CENTER, &clip.name, FontId::proportional(14.0), Color32::WHITE);
            painter.text(center + vec2(0.0, 10.0), Align2::CENTER_CENTER, status, FontId::proportional(11.0), Color32::from_white_alpha(170));
        }
    }
}

fn notice(painter: &egui::Painter, canvas: Rect, text: &str) {
    let galley = painter.layout(text.to_string(), FontId::proportional(11.0), theme::ARM, canvas.width() - 24.0);
    let size = galley.size();
    let at = pos2(canvas.center().x - size.x * 0.5, canvas.bottom() - size.y - 12.0);
    painter.rect_filled(Rect::from_min_size(at - vec2(6.0, 4.0), size + vec2(12.0, 8.0)), 4.0, Color32::from_black_alpha(190));
    painter.galley(at, galley, theme::ARM);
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

pub fn composite(ui: &mut Ui, rect: Rect, project: &Project, beat: f64, only: Option<Uid>, video: &mut MediaCache) {
    let canvas = canvas(rect);
    let painter = ui.painter_at(canvas);
    painter.rect_filled(canvas, 0.0, Color32::BLACK);
    let audible = project.audible();
    for (track, audible) in project.tracks.iter().zip(audible).rev() {
        if only.is_none() && !audible {
            continue;
        }
        let mut drawn = false;
        for clip in &track.clips {
            let inside = match only {
                Some(id) => clip.id == id,
                None => !clip.muted && clip.kind() == crate::model::ClipKind::Video && beat >= clip.start && beat < clip.end(),
            };
            if inside {
                let at = if only.is_some() { beat.clamp(clip.start, clip.end() - 1e-6) } else { beat };
                layer(ui, &painter, canvas, project, track, clip, at, video);
                drawn = true;
            }
        }
        if !drawn && only.is_none() && generates(track) {
            generator_layer(ui, &painter, canvas, project, track, beat, video);
        }
    }
    painter.rect_stroke(canvas, 0.0, Stroke::new(1.0, theme::SEPARATOR), StrokeKind::Inside);
}

pub fn paint_samples(painter: &egui::Painter, rect: Rect, buffer: &AudioBuffer, pos_at: &dyn Fn(f32) -> f64, color: Color32) {
    let visible = painter.clip_rect().intersect(rect);
    if visible.width() <= 0.0 {
        return;
    }
    let mid = rect.center().y;
    let half = rect.height() * 0.48;
    let y = |v: f32| mid - v.clamp(-1.0, 1.0) * half;
    let x0 = visible.left().floor() as i32;
    let x1 = visible.right().ceil() as i32;
    let step = |x: i32| (pos_at(x as f32 + 1.0) - pos_at(x as f32)).abs();
    let span = [x0, (x0 + x1) / 2, (x1 - 1).max(x0)].into_iter().map(step).fold(f64::INFINITY, f64::min);
    if span >= 1.0 {
        for x in x0..x1 {
            let a = pos_at(x as f32);
            let b = pos_at(x as f32 + 1.0);
            if let Some([lo, hi]) = buffer.range(a.min(b), a.max(b)) {
                let px = x as f32 + 0.5;
                painter.line_segment([pos2(px, y(hi)), pos2(px, y(lo).max(y(hi) + 1.0))], Stroke::new(1.0, color));
            }
        }
        return;
    }
    let mut points = Vec::new();
    for x in x0 - 1..=x1 {
        let a = pos_at(x as f32);
        let b = pos_at(x as f32 + 1.0);
        if (b - a).abs() > 64.0 || (b - a).abs() < 1e-12 {
            continue;
        }
        let ks: Box<dyn Iterator<Item = i64>> = if b > a { Box::new(a.ceil() as i64..b.ceil() as i64) } else { Box::new((b.floor() as i64 + 1..=a.floor() as i64).rev()) };
        for k in ks {
            if k >= 0 && (k as usize) < buffer.len() {
                let px = x as f32 + ((k as f64 - a) / (b - a)) as f32;
                points.push(pos2(px, y(buffer.sample(k as usize))));
            }
        }
    }
    if points.len() > 1 {
        painter.add(Shape::line(points.clone(), Stroke::new(1.2, color)));
    }
    if span < 1.0 / 6.0 {
        for p in points {
            painter.circle_filled(p, 2.0, color);
        }
    }
    painter.line_segment([pos2(visible.left(), mid), pos2(visible.right(), mid)], Stroke::new(1.0, color.gamma_multiply(0.25)));
}

pub fn paint_waveform(painter: &egui::Painter, rect: Rect, peaks: &Peaks, t0: f64, t1: f64, color: Color32) {
    let width = rect.width().max(1.0) as usize;
    let span = (t1 - t0) / width as f64;
    let mid = rect.center().y;
    let half = rect.height() / 2.0;
    for i in 0..width {
        let from = t0 + i as f64 * span;
        if let Some([lo, hi]) = peaks.range(from, from + span) {
            let x = rect.left() + i as f32 + 0.5;
            let top = mid - hi.clamp(-1.0, 1.0) * half;
            let bottom = mid - lo.clamp(-1.0, 1.0) * half;
            painter.line_segment([pos2(x, top), pos2(x, bottom.max(top + 1.0))], Stroke::new(1.0, color));
        }
    }
}

fn format(seconds: f64) -> String {
    let s = seconds.max(0.0);
    format!("{}:{:04.1}", (s / 60.0).floor() as u64, s % 60.0)
}

fn file_panel(ui: &mut Ui, session: &mut Session, media: &mut MediaCache) {
    let Some(preview) = session.preview_file.as_mut() else { return };
    let path = preview.path.clone();
    let name = path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
    let mut close = false;
    ui.horizontal(|ui| {
        ui.add(egui::Label::new(egui::RichText::new(&name).strong().color(theme::TEXT)).truncate())
            .on_hover_text(path.display().to_string());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("Timeline").on_hover_text("Back to the timeline preview").clicked() {
                close = true;
            }
        });
    });
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, width * 9.0 / 16.0), Sense::hover());
    let canvas = canvas(rect);
    let painter = ui.painter_at(canvas);
    painter.rect_filled(canvas, 0.0, Color32::BLACK);
    let info = media.info(&path);
    let mut command = None;
    let duration = info.map_or(0.0, |i| i.duration);
    let mut now = preview.now();
    if preview.playing() && duration > 0.0 && now >= duration {
        preview.anchor = None;
        preview.position = duration;
        now = duration;
        command = Some(PreviewCommand::Stop);
    }
    match info {
        Some(i) if i.has_video => {
            media.set_live(preview.playing());
            if let Some(frame) = media.frame(ui.ctx(), &path, now) {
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
                paint_waveform(&painter, wave, &peaks, 0.0, duration, ClipKind::Audio.default_color());
                let x = wave.left() + wave.width() * (now / duration.max(1e-6)) as f32;
                painter.line_segment([pos2(x, canvas.top()), pos2(x, canvas.bottom())], Stroke::new(1.0, theme::PLAYHEAD));
            }
            None => {
                painter.text(canvas.center(), Align2::CENTER_CENTER, "Reading audio…", FontId::proportional(12.0), theme::TEXT_DIM);
            }
        },
        None => {
            let text = media.error(&path).map_or("Probing…".to_string(), |e| e.lines().next().unwrap_or("Error").to_string());
            painter.text(canvas.center(), Align2::CENTER_CENTER, text, FontId::proportional(12.0), theme::TEXT_DIM);
        }
    }
    painter.rect_stroke(canvas, 0.0, Stroke::new(1.0, theme::SEPARATOR), StrokeKind::Inside);
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let label = if preview.playing() { "⏸" } else { "▶" };
        if ui.button(label).clicked() {
            command = Some(if preview.playing() {
                preview.pause()
            } else {
                if duration > 0.0 && now >= duration - 0.01 {
                    preview.position = 0.0;
                }
                preview.play()
            });
        }
        ui.label(egui::RichText::new(format!("{} / {}", format(now), format(duration))).monospace().size(11.0).color(theme::TEXT_DIM));
    });
    let (bar, response) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::click_and_drag());
    let painter = ui.painter_at(bar);
    painter.rect_filled(bar, 3.0, theme::PANEL_DARK);
    if duration > 0.0 {
        let frac = (now / duration).clamp(0.0, 1.0) as f32;
        painter.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * frac, bar.height())), 3.0, theme::ACCENT.gamma_multiply(0.6));
        if (response.clicked() || response.dragged())
            && let Some(p) = response.interact_pointer_pos()
        {
            let t = ((p.x - bar.left()) / bar.width()).clamp(0.0, 1.0) as f64 * duration;
            if let Some(c) = preview.seek(t) {
                command = Some(c);
            }
        }
    }
    if preview.playing() {
        ui.ctx().request_repaint();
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

pub fn panel(ui: &mut Ui, project: &Project, session: &mut Session, media: &mut MediaCache) {
    if session.preview_file.is_some() {
        file_panel(ui, session, media);
        return;
    }
    let playhead = session.transport.playhead;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, width * 9.0 / 16.0), Sense::hover());
    media.set_live(session.transport.playing);
    composite(ui, rect, project, playhead, None, media);
    ui.add_space(4.0);
    let seconds = project.beats_to_seconds(playhead);
    ui.label(
        egui::RichText::new(super::axis::format_time(seconds))
            .monospace()
            .color(theme::TEXT_DIM),
    );
    let active: Vec<String> = project
        .tracks
        .iter()
        .flat_map(|t| t.clips.iter().map(move |c| (t, c)))
        .filter(|(_, c)| c.kind() == crate::model::ClipKind::Video && playhead >= c.start && playhead < c.end())
        .map(|(t, c)| format!("{} · {}", t.name, c.name))
        .collect();
    for line in active {
        ui.add(egui::Label::new(egui::RichText::new(line).size(11.0).color(theme::TEXT_DIM)).truncate());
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
            egui::CentralPanel::default().show(ctx, |ui| paint_samples(&ui.painter().with_clip_rect(rect), rect, &buffer, &pos_at, Color32::WHITE));
        });
        assert!(output.shapes.len() < 2000, "{} shapes", output.shapes.len());
    }
}
