use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Rect, RichText, Sense, Shape, Stroke, Ui, pos2, vec2,
};

use super::axis::{self, TimeAxis};
use super::{theme, widgets};
use crate::media_cache::{Flow, MediaCache};
use crate::model::{ClipContent, PictureMode, Project, StretchMode, Uid};
use crate::session::{Focus, Session, Snap};

const CONTROLS_W: f32 = 240.0;
const RULER_H: f32 = 18.0;
const HANDLE_H: f32 = 14.0;
const HIT: f32 = 6.0;

pub struct AudioEditor {
    axis: TimeAxis,
    clip: Option<Uid>,
    drag: Option<u32>,
    show_transients: bool,
    strength: f32,
    scroll: f32,
    panning: bool,
}

impl Default for AudioEditor {
    fn default() -> Self {
        Self {
            axis: TimeAxis::new(60.0),
            clip: None,
            drag: None,
            show_transients: true,
            strength: 1.0,
            scroll: 0.0,
            panning: false,
        }
    }
}

impl AudioEditor {
    pub fn show(&mut self, ui: &mut Ui, project: &mut Project, session: &mut Session, clip_id: Uid, media: &mut MediaCache) {
        let spb = 60.0 / project.tempo;
        let playhead = session.transport.playhead;
        let bars = project.bars();
        let Some(clip) = project.clip(clip_id) else { return };
        let bars = bars.shifted(clip.start - clip.offset);
        let (ClipContent::Audio(m) | ClipContent::Video(m)) = &clip.content else { return };
        let path = m.path.clone();
        let video = matches!(clip.content, ClipContent::Video(_));
        let flow = match (video && m.picture == PictureMode::Flow, path.as_deref()) {
            (true, Some(p)) => Some(media.flow(p)),
            _ => None,
        };
        let film = if video { path.as_deref().and_then(|p| media.thumbnails(ui.ctx(), p)) } else { None };
        let has_audio = path.as_deref().and_then(|p| media.info(p)).is_none_or(|i| i.has_audio);
        let buffer = if has_audio { path.as_deref().and_then(|p| media.audio(p)) } else { None };
        let transients = path.as_deref().and_then(|p| media.transients(p));
        let grid = if has_audio { path.as_deref().and_then(|p| media.beat_grid(p)) } else { Some(None) };
        let bpb = project.beats_per_bar;
        let error = path.as_deref().and_then(|p| media.audio_error(p));

        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        let controls = Rect::from_min_max(full.min, pos2(full.left() + CONTROLS_W, full.bottom()));
        let canvas = Rect::from_min_max(pos2(controls.right() + 6.0, full.top()), full.max);
        let ruler = Rect::from_min_max(canvas.min, pos2(canvas.right(), canvas.top() + RULER_H));
        let handles = Rect::from_min_max(pos2(canvas.left(), ruler.bottom()), pos2(canvas.right(), ruler.bottom() + HANDLE_H));
        let wave = Rect::from_min_max(pos2(canvas.left(), handles.bottom()), canvas.max);

        let mut label = None;
        let mut new_length = None;
        {
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(controls.shrink2(vec2(8.0, 2.0))));
            let Some(clip) = project.clip_mut(clip_id) else { return };
            let (length, offset) = (clip.length, clip.offset);
            let (ClipContent::Audio(m) | ClipContent::Video(m)) = &mut clip.content else { return };
            widgets::section_label(&mut ui, if video { "Video clip" } else { "Audio clip" });
            let name = m.path.as_ref().and_then(|p| p.file_name()).map_or("No file".into(), |n| n.to_string_lossy().into_owned());
            ui.add(egui::Label::new(RichText::new(name).color(theme::TEXT)).truncate());
            match (&buffer, &error) {
                (Some(b), _) => {
                    ui.label(RichText::new(format!("{} Hz · 32-bit float · {}", b.rate, axis::format_time(b.duration()))).size(11.0).color(theme::TEXT_DIM));
                }
                (None, _) if !has_audio => {
                    ui.label(RichText::new("No audio stream").size(11.0).color(theme::TEXT_DIM));
                }
                (None, Some(e)) => {
                    ui.add(egui::Label::new(RichText::new(e).size(11.0).color(theme::ARM)).truncate());
                }
                _ => {
                    ui.label(RichText::new("Decoding…").size(11.0).color(theme::TEXT_DIM));
                }
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new("Gain").color(theme::TEXT_DIM));
                ui.add(egui::Slider::new(&mut m.gain, 0.0..=2.0).fixed_decimals(2));
            });
            let mut looped = clip.loop_region.is_some();
            if ui.checkbox(&mut looped, "Loop clip").on_hover_text("Repeat the loop region shown in the ruler").changed() {
                clip.loop_region = looped.then_some((offset, offset + length));
                label = Some("Clip Loop");
            }
            ui.add_space(4.0);
            widgets::section_label(&mut ui, "Stretch");
            ui.horizontal_wrapped(|ui| {
                for mode in StretchMode::ALL {
                    if ui.selectable_label(m.stretch == mode, mode.label()).clicked() && m.stretch != mode {
                        m.stretch = mode;
                        if mode != StretchMode::Off {
                            m.ensure_markers(offset + length, spb);
                        }
                        label = Some("Stretch Mode");
                    }
                }
            });
            if video {
                ui.add_space(4.0);
                widgets::section_label(&mut ui, "Picture");
                ui.horizontal(|ui| {
                    for mode in PictureMode::ALL {
                        let hint = match mode {
                            PictureMode::Hold => "Show the nearest frame",
                            PictureMode::Blend => "Cross-fade neighbouring frames",
                            PictureMode::Flow => "Optical-flow interpolation (rendered in the background)",
                        };
                        if ui.selectable_label(m.picture == mode, mode.label()).on_hover_text(hint).clicked() && m.picture != mode {
                            m.picture = mode;
                            label = Some("Picture Mode");
                        }
                    }
                });
                match &flow {
                    Some(Flow::Rendering(p)) => {
                        ui.label(RichText::new(format!("Rendering optical flow {:.0}% (blending meanwhile)", p * 100.0)).size(11.0).color(theme::TEXT_DIM));
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
                    }
                    Some(Flow::Ready(_)) => {
                        ui.label(RichText::new("Optical flow ready").size(11.0).color(theme::LIVE));
                    }
                    Some(Flow::Failed(e)) => {
                        ui.add(egui::Label::new(RichText::new(format!("Optical flow failed: {e}")).size(11.0).color(theme::ARM)).truncate());
                    }
                    None => {}
                }
            }
            ui.add_space(4.0);
            widgets::section_label(&mut ui, "Tempo");
            let detected = match &grid {
                None => "Detecting tempo…".to_string(),
                Some(None) => "No steady tempo found".to_string(),
                Some(Some(g)) => format!("{:.2} BPM {} · {} beats", g.bpm, if g.steady { "steady" } else { "varying" }, g.beats.len()),
            };
            ui.label(RichText::new(detected).size(11.0).color(theme::TEXT_DIM));
            if ui
                .add_enabled(matches!(grid, Some(Some(_))), egui::Button::new("Warp to Grid"))
                .on_hover_text("Track the beats (kick-weighted) and stretch them onto the project grid")
                .clicked()
                && let Some(Some(g)) = &grid
                && let Some(b) = &buffer
            {
                let end = m.warp_to_beats(&g.beats, g.downbeat(bpb as usize), g.bpm, bpb, b.duration());
                new_length = Some((end - offset).max(1.0 / 32.0));
                label = Some("Warp to Grid");
            }
            ui.add_space(4.0);
            widgets::section_label(&mut ui, "Quantize hits");
            ui.horizontal(|ui| {
                ui.label(RichText::new("Strength").color(theme::TEXT_DIM));
                ui.add(egui::Slider::new(&mut self.strength, 0.0..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
            });
            let grid = match session.snap {
                Snap::Grid(g) => g,
                Snap::Off => 0.25,
            };
            ui.horizontal(|ui| {
                let ready = transients.is_some();
                if ui
                    .add_enabled(ready, egui::Button::new(match (ready, has_audio) {
                        (true, _) => "Quantize Hits",
                        (false, true) => "Analysing…",
                        (false, false) => "Quantize needs audio",
                    }))
                    .on_hover_text(format!("Snap transients to the {} grid", session.snap.label()))
                    .clicked()
                    && let Some(t) = &transients
                {
                    m.quantize(t, offset + length, grid, self.strength as f64, spb);
                    label = Some("Quantize Audio");
                }
                if ui.add_enabled(!m.markers.is_empty(), egui::Button::new("Reset")).on_hover_text("Remove all stretch markers").clicked() {
                    m.markers.clear();
                    if m.stretch != StretchMode::Off {
                        m.ensure_markers(offset + length, spb);
                    }
                    label = Some("Reset Stretch");
                }
            });
            ui.checkbox(&mut self.show_transients, "Show transients");
            ui.label(
                RichText::new(format!(
                    "{} markers · {} transients",
                    m.markers.len(),
                    transients.as_ref().map_or(0, |t| t.len())
                ))
                .size(11.0)
                .color(theme::TEXT_DIM),
            );
            ui.label(RichText::new("Drag the waveform to warp. Double-click adds a marker, right-click removes one.").size(10.5).color(theme::TEXT_DIM));
        }

        if let Some(length) = new_length
            && let Some(clip) = project.clip_mut(clip_id)
        {
            clip.length = length;
        }
        let Some(clip) = project.clip(clip_id) else { return };
        let (start, length, offset, color) = (clip.start, clip.length, clip.offset, clip.color);
        if self.clip != Some(clip_id) {
            self.clip = Some(clip_id);
            self.axis.px_per_beat = ((wave.width() - 20.0) / length.max(0.25) as f32).clamp(TimeAxis::MIN_ZOOM, TimeAxis::MAX_ZOOM * 8.0);
            self.axis.scroll = offset.max(0.0) - 0.25;
            self.drag = None;
        }
        self.axis.left = wave.left();
        axis::wheel(ui, canvas, &mut self.axis, &mut self.scroll);
        let mut vertical = 0.0;
        axis::middle_pan(ui, canvas, &mut self.axis, &mut vertical, &mut self.panning);
        self.axis.px_per_beat = self.axis.px_per_beat.clamp(TimeAxis::MIN_ZOOM, 40000.0);

        let response = ui.interact(Rect::from_min_max(handles.min, wave.max), ui.id().with(("audio_editor", clip_id)), Sense::click_and_drag());
        if response.is_pointer_button_down_on() || response.clicked() {
            session.focus = Focus::Detail;
        }
        let bypass = ui.input(|i| i.modifiers.alt);
        let pointer = response.interact_pointer_pos().or(response.hover_pos());
        let markers_x = |p: &Project| -> Vec<(u32, f32)> {
            match p.clip(clip_id).map(|c| &c.content) {
                Some(ClipContent::Audio(m) | ClipContent::Video(m)) if m.warped() => m.markers.iter().map(|w| (w.id, self.axis.x(w.beat))).collect(),
                _ => Vec::new(),
            }
        };
        let near = |p: &Project, x: f32| markers_x(p).into_iter().filter(|(_, mx)| (mx - x).abs() <= HIT).min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs())).map(|m| m.0);

        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            self.drag = near(project, origin.x);
            if self.drag.is_none()
                && let Some(c) = project.clip_mut(clip_id)
            {
                let end = c.offset + c.length;
                if let ClipContent::Audio(m) | ClipContent::Video(m) = &mut c.content {
                    m.enable_warp(end, spb);
                    let mut beat = self.axis.beat(origin.x);
                    if self.show_transients
                        && let Some(t) = &transients
                        && let Some(snapped) = t
                            .iter()
                            .map(|t| m.beat_at(*t, spb))
                            .filter(|b| (self.axis.x(*b) - origin.x).abs() <= 8.0)
                            .min_by(|a, b| (a - beat).abs().total_cmp(&(b - beat).abs()))
                    {
                        beat = snapped;
                    }
                    self.drag = m.add_marker(beat, spb).or_else(|| m.markers.iter().find(|w| (w.beat - beat).abs() < 1e-6).map(|w| w.id));
                }
            }
            label = Some("Warp");
        }
        if response.dragged()
            && let (Some(id), Some(pos)) = (self.drag, pointer)
            && let Some(ClipContent::Audio(m) | ClipContent::Video(m)) = project.clip_mut(clip_id).map(|c| &mut c.content)
        {
            let beat = session.snap.apply(self.axis.beat(pos.x), bypass);
            m.move_marker(id, beat);
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            label = Some("Warp");
        }
        if response.drag_stopped() {
            self.drag = None;
        }
        if response.double_clicked()
            && let Some(pos) = pointer
            && near(project, pos.x).is_none()
            && let Some(c) = project.clip_mut(clip_id)
        {
            let end = c.offset + c.length;
            if let ClipContent::Audio(m) | ClipContent::Video(m) = &mut c.content {
                m.enable_warp(end, spb);
                m.add_marker(self.axis.beat(pos.x), spb);
                label = Some("Add Stretch Marker");
            }
        }
        if response.secondary_clicked()
            && let Some(pos) = pointer
            && let Some(id) = near(project, pos.x)
            && let Some(ClipContent::Audio(m) | ClipContent::Video(m)) = project.clip_mut(clip_id).map(|c| &mut c.content)
            && m.markers.len() > 2
        {
            m.markers.retain(|w| w.id != id);
            label = Some("Remove Stretch Marker");
        }
        if self.drag.is_none()
            && let Some(pos) = response.hover_pos()
            && near(project, pos.x).is_some()
        {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        if let Some(label) = label {
            session.action_label = Some(label.into());
        }

        let painter = ui.painter_at(canvas);
        painter.rect_filled(canvas, 0.0, theme::BG);
        let mut region = project.clip(clip_id).and_then(|c| c.loop_region);
        axis::draw_ruler(&painter, ruler, &self.axis, &bars, region.is_none().then_some((offset, offset + length)), true);
        if axis::loop_bar(ui, ruler, &self.axis, &mut region, session.snap, ui.id().with(("clip_loop", clip_id)))
            && let Some(c) = project.clip_mut(clip_id)
        {
            c.loop_region = region;
            session.action_label = Some("Clip Loop".into());
        }
        painter.rect_filled(handles, 0.0, theme::PANEL_DARK);
        axis::draw_grid(&painter, wave, &self.axis, &bars);
        let outside = Color32::from_black_alpha(110);
        let (vs, ve) = region.unwrap_or((offset, offset + length));
        let (cs, ce) = (self.axis.x(vs), self.axis.x(ve));
        painter.rect_filled(Rect::from_min_max(wave.min, pos2(cs.max(wave.left()), wave.bottom())), 0.0, outside);
        painter.rect_filled(Rect::from_min_max(pos2(ce.min(wave.right()), wave.top()), wave.max), 0.0, outside);

        let Some(clip) = project.clip(clip_id) else { return };
        let (ClipContent::Audio(m) | ClipContent::Video(m)) = &clip.content else { return };
        let strip = film.as_ref().map(|_| Rect::from_min_max(wave.min, pos2(wave.right(), wave.top() + 46.0)));
        let wave = match strip {
            Some(s) => Rect::from_min_max(pos2(wave.left(), s.bottom() + 2.0), wave.max),
            None => wave,
        };
        if let (Some(strip), Some((frames, interval, aspect))) = (strip, &film)
            && !frames.is_empty()
        {
            let w = (strip.height() * aspect).max(8.0);
            let mut x = strip.left() - (strip.left() - self.axis.x(offset)).rem_euclid(w);
            while x < strip.right() {
                let source = m.source_at(self.axis.beat(x + w * 0.5), spb);
                if source >= 0.0 {
                    let index = ((source / interval).floor() as usize).min(frames.len() - 1);
                    let r = Rect::from_min_size(pos2(x, strip.top()), vec2(w - 1.0, strip.height()));
                    painter.image(frames[index], r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
                x += w;
            }
        }
        let ink = Color32::from_rgb(
            (color.r() as u16 / 2 + 110) as u8,
            (color.g() as u16 / 2 + 110) as u8,
            (color.b() as u16 / 2 + 110) as u8,
        );
        match &buffer {
            Some(b) => {
                let rate = b.rate as f64;
                let pos_at = |x: f32| m.source_at(self.axis.beat(x), spb) * rate;
                super::preview::paint_samples(&painter, wave.shrink2(vec2(0.0, 6.0)), b, &pos_at, ink);
                if self.show_transients
                    && let Some(t) = &transients
                {
                    for &t in t.iter() {
                        let x = self.axis.x(m.beat_at(t, spb));
                        if x >= wave.left() && x <= wave.right() {
                            painter.line_segment([pos2(x, wave.top()), pos2(x, wave.bottom())], Stroke::new(1.0, Color32::from_white_alpha(40)));
                        }
                    }
                }
            }
            None => {
                let text = if !has_audio {
                    "No audio stream (stretch markers still apply to the picture)".to_string()
                } else {
                    error.clone().unwrap_or_else(|| if path.is_some() { "Decoding…".into() } else { "No media".into() })
                };
                painter.text(wave.center(), Align2::CENTER_CENTER, text, FontId::proportional(12.0), theme::TEXT_DIM);
            }
        }
        if m.warped() {
            for w in &m.markers {
                let x = self.axis.x(w.beat);
                if x < canvas.left() - 8.0 || x > canvas.right() + 8.0 {
                    continue;
                }
                let active = self.drag == Some(w.id);
                let c = if active { theme::SELECT } else { theme::MUTE };
                painter.line_segment([pos2(x, handles.top()), pos2(x, wave.bottom())], Stroke::new(if active { 1.5 } else { 1.0 }, c.gamma_multiply(0.8)));
                painter.add(Shape::convex_polygon(
                    vec![pos2(x - 5.0, handles.top() + 1.0), pos2(x + 5.0, handles.top() + 1.0), pos2(x, handles.bottom() - 1.0)],
                    c,
                    Stroke::NONE,
                ));
            }
        }
        if playhead >= start && playhead <= start + length {
            axis::draw_playhead(&painter, Rect::from_min_max(handles.min, wave.max), &self.axis, clip.content_at(playhead - start));
        }
        painter.text(
            pos2(wave.left() + 6.0, wave.top() + 4.0),
            Align2::LEFT_TOP,
            if m.warped() { m.stretch.label() } else { "Unwarped" },
            FontId::proportional(10.5),
            theme::TEXT_DIM,
        );
    }
}
