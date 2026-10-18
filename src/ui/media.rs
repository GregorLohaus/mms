use std::path::PathBuf;

use eframe::egui::{self, Align2, FontId, RichText, Sense, Stroke, Ui, pos2, vec2};

use super::{theme, widgets};
use crate::model::{ClipContent, ClipKind, Project, Uid};
use crate::session::Session;
use crate::media_cache::MediaCache;

pub fn pick(kind: ClipKind) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title(format!("Choose {} file", kind.label().to_lowercase()))
        .add_filter(format!("{} files", kind.label()), kind.extensions())
        .add_filter("All files", &["*"])
        .pick_file()
}

pub fn import_file(
    project: &mut Project,
    media: &mut MediaCache,
    track: Option<usize>,
    beat: f64,
    path: &std::path::Path,
) -> Result<Uid, String> {
    let stem = path
        .file_stem()
        .map_or("Clip".to_string(), |s| s.to_string_lossy().into_owned());
    let ext = path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default();
    let midi = ClipKind::Midi.extensions().contains(&ext.as_str());
    if !midi && ClipKind::from_path(path).is_none() {
        return Err(format!("{} is not an audio, video or MIDI file", path.display()));
    }
    let index = match track.filter(|t| *t < project.tracks.len()) {
        Some(t) => t,
        None => {
            project.add_track(stem.clone());
            project.tracks.len() - 1
        }
    };
    if midi {
        let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let imported = crate::midi_file::read(&data)?;
        let bar = project.beats_per_bar as f64;
        let length = ((imported.length / bar).ceil() * bar).max(bar);
        let mut clip = project.new_clip(ClipKind::Midi, beat, length);
        clip.name = stem;
        if let ClipContent::Midi(m) = &mut clip.content {
            m.notes = imported.notes;
        }
        let id = clip.id;
        project.tracks[index].clips.push(clip);
        return Ok(id);
    }
    let clip = project
        .media_clip(path, beat, project.beats_per_bar as f64 * 4.0)
        .ok_or("unsupported media")?;
    let id = clip.id;
    project.tracks[index].clips.push(clip);
    fit_length(project, id, media);
    Ok(id)
}

pub fn fit_length(project: &mut Project, clip_id: Uid, video: &mut MediaCache) {
    let tempo = project.tempo;
    let Some(clip) = project.clip_mut(clip_id) else { return };
    let (ClipContent::Audio(media) | ClipContent::Video(media)) = &clip.content else { return };
    let Some(info) = media.path.as_deref().and_then(|p| video.info_blocking(p)) else { return };
    if info.duration > 0.0 {
        clip.length = (info.duration * tempo / 60.0 - clip.offset.max(0.0)).max(1.0 / 32.0);
    }
}

pub fn show(ui: &mut Ui, project: &mut Project, session: &mut Session, clip_id: Uid, video: &mut MediaCache) {
    let playhead = session.transport.playhead;
    let Some((ti, ci)) = project.locate_clip(clip_id) else { return };
    let clip = &mut project.tracks[ti].clips[ci];
    let kind = clip.kind();
    let (color, start, length) = (clip.color, clip.start, clip.length);
    let mut chosen = false;

    let preview = ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(260.0);
            widgets::section_label(ui, &format!("{} clip", kind.label()));
            let media = match &mut clip.content {
                ClipContent::Audio(m) | ClipContent::Video(m) => m,
                ClipContent::Midi(_) => return,
            };
            ui.label(RichText::new("Source").color(theme::TEXT_DIM));
            ui.horizontal(|ui| {
                if ui.button("Choose…").clicked()
                    && let Some(path) = pick(kind)
                {
                    media.path = Some(path);
                    chosen = true;
                }
                if media.path.is_some() && ui.small_button("🗙").on_hover_text("Clear").clicked() {
                    media.path = None;
                }
            });
            let shown = media
                .path
                .as_ref()
                .and_then(|p| p.file_name())
                .map_or("No file".to_string(), |n| n.to_string_lossy().into_owned());
            ui.add(egui::Label::new(RichText::new(shown).color(theme::TEXT).size(11.0)).truncate())
                .on_hover_text(media.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default());
            if let Some(path) = media.path.clone() {
                match (video.info(&path), video.error(&path)) {
                    (Some(info), _) => {
                        let detail = if kind == ClipKind::Video {
                            format!("{}×{} · {:.2} fps · {}", info.width, info.height, info.fps, super::axis::format_time(info.duration))
                        } else {
                            super::axis::format_time(info.duration)
                        };
                        ui.label(RichText::new(detail).color(theme::TEXT_DIM).size(11.0));
                    }
                    (None, Some(e)) => {
                        ui.add(egui::Label::new(RichText::new(e).color(theme::ARM).size(11.0)).truncate());
                    }
                    _ => {
                        ui.label(RichText::new("Probing…").color(theme::TEXT_DIM).size(11.0));
                    }
                }
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(if kind == ClipKind::Audio { "Gain" } else { "Level" }).color(theme::TEXT_DIM));
                ui.add(egui::Slider::new(&mut media.gain, 0.0..=2.0).fixed_decimals(2));
            });
            ui.add_space(4.0);
            ui.label(RichText::new(format!("Source offset  {:.2} beats", clip.offset)).color(theme::TEXT_DIM));
        });
        ui.separator();
        let avail = ui.available_size();
        match kind {
            ClipKind::Video => {
                let h = avail.y.min(avail.x * 9.0 / 16.0).max(60.0);
                let (rect, _) = ui.allocate_exact_size(vec2(h * 16.0 / 9.0, h), Sense::hover());
                Some(rect)
            }
            _ => {
                let (rect, _) = ui.allocate_exact_size(avail, Sense::hover());
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, 4.0, theme::PANEL_DARK);
                painter.line_segment([pos2(rect.left(), rect.center().y), pos2(rect.right(), rect.center().y)], Stroke::new(1.0, color.gamma_multiply(0.6)));
                painter.text(rect.center() - vec2(0.0, 14.0), Align2::CENTER_CENTER, "Audio playback is not wired up yet", FontId::proportional(12.0), theme::TEXT_DIM);
                None
            }
        }
    });
    if let Some(rect) = preview.inner {
        let beat = if playhead >= start && playhead < start + length { playhead } else { start };
        super::preview::composite(ui, rect, project, beat, Some(clip_id), video);
    }
    if chosen {
        fit_length(project, clip_id, video);
        session.action_label = Some("Set Media".into());
    }
}
