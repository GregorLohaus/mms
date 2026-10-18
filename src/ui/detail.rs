use eframe::egui::{self, Rect, RichText, Sense, Stroke, Ui, pos2};

use super::arranger::Arranger;
use super::automation::lane_editor;
use super::axis;
use super::piano_roll::PianoRoll;
use super::{devices, theme};
use crate::model::{ClipKind, ParamTarget, Project};
use crate::plugin::PluginHost;
use crate::history::History;
use crate::media_cache::MediaCache;
use crate::session::{DetailTab, Focus, Session};

const LIST_W: f32 = 210.0;

#[derive(Default)]
pub struct Detail {
    piano_roll: PianoRoll,
    audio: super::audio_editor::AudioEditor,
}

impl Detail {
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        project: &mut Project,
        session: &mut Session,
        arranger: &mut Arranger,
        plugins: &mut PluginHost,
        video: &mut MediaCache,
        history: &History,
    ) {
        ui.horizontal(|ui| {
            for (tab, label) in [
                (DetailTab::Clip, "CLIP"),
                (DetailTab::Devices, "DEVICES"),
                (DetailTab::Automation, "AUTOMATION"),
                (DetailTab::History, "HISTORY"),
            ] {
                let selected = session.detail_tab == tab;
                let text = RichText::new(label).size(11.0).strong().color(if selected { theme::ACCENT } else { theme::TEXT_DIM });
                if ui.selectable_label(selected, text).clicked() {
                    session.detail_tab = tab;
                }
            }
            ui.separator();
            let context = match session.detail_tab {
                DetailTab::Clip => session
                    .selection
                    .detail_clip
                    .and_then(|id| project.clip(id))
                    .map(|c| format!("{} · {}", c.kind().label(), c.name)),
                _ => session.selection.track.and_then(|id| project.track(id)).map(|t| t.name.clone()),
            };
            if let Some(text) = context {
                ui.label(RichText::new(text).color(theme::TEXT));
            }
        });
        let rect = ui.available_rect_before_wrap();
        ui.painter().line_segment([rect.left_top(), rect.right_top()], Stroke::new(1.0, theme::SEPARATOR));
        ui.add_space(2.0);

        let hovered = ui.rect_contains_pointer(ui.available_rect_before_wrap());
        if hovered && ui.input(|i| i.pointer.any_pressed()) {
            session.focus = Focus::Detail;
        }

        match session.detail_tab {
            DetailTab::Clip => self.clip_tab(ui, project, session, video),
            DetailTab::Devices => devices::show(ui, project, session, plugins),
            DetailTab::Automation => automation_tab(ui, project, session, arranger),
            DetailTab::History => history_tab(ui, session, history),
        }
    }

    fn clip_tab(&mut self, ui: &mut Ui, project: &mut Project, session: &mut Session, video: &mut MediaCache) {
        let Some(id) = session.selection.detail_clip else {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new("Double-click a clip to edit it here").color(theme::TEXT_DIM));
            });
            return;
        };
        match project.clip(id).map(|c| c.kind()) {
            Some(ClipKind::Midi) => self.piano_roll.show(ui, project, session, id),
            Some(_) => self.audio.show(ui, project, session, id, video),
            None => {}
        }
    }
}

fn automation_tab(ui: &mut Ui, project: &mut Project, session: &mut Session, arranger: &mut Arranger) {
    let Some(track_id) = session.selection.track else {
        ui.centered_and_justified(|ui| {
            ui.label(RichText::new("Select a track to edit its automation").color(theme::TEXT_DIM));
        });
        return;
    };
    let bpb = project.beats_per_bar;
    let snap = session.snap;
    let Some(track) = project.track_mut(track_id) else { return };

    let full = ui.available_rect_before_wrap();
    ui.allocate_rect(full, Sense::hover());
    let list = Rect::from_min_max(full.min, pos2(full.left() + LIST_W, full.bottom()));
    let ruler = Rect::from_min_max(pos2(list.right(), full.top()), pos2(full.right(), full.top() + 20.0));
    let editor = Rect::from_min_max(pos2(list.right(), ruler.bottom()), full.max);

    let mut list_ui = ui.new_child(egui::UiBuilder::new().max_rect(list.shrink(6.0)));
    list_ui.set_clip_rect(list);
    let selected_lane = match session.selection.lane {
        Some((t, l)) if t == track_id && l < track.automation.len() => Some(l),
        _ => None,
    };
    let mut select = None;
    let mut add = None;
    egui::ScrollArea::vertical().id_salt("lanes").show(&mut list_ui, |ui| {
        for (i, lane) in track.automation.iter().enumerate() {
            let label = format!("{}  ({} pts)", track.param_label(lane.target), lane.points.len());
            if ui.selectable_label(selected_lane == Some(i), label).clicked() {
                select = Some(i);
            }
        }
        ui.menu_button("+ Lane", |ui| {
            let mut targets = vec![ParamTarget::Volume, ParamTarget::Pan];
            for d in &track.devices {
                for p in 0..d.params.len() {
                    targets.push(ParamTarget::Device { device: d.id, param: p });
                }
            }
            for target in targets {
                if track.lane_index(target).is_none() && ui.button(track.param_label(target)).clicked() {
                    add = Some(target);
                    ui.close();
                }
            }
        });
    });
    if let Some(target) = add {
        let lane = track.ensure_lane(target);
        track.automation_open = true;
        session.open_lane(track_id, lane);
    } else if let Some(i) = select {
        session.open_lane(track_id, i);
    }
    let selected_lane = selected_lane.or(select).or(if track.automation.is_empty() { None } else { Some(0) });

    let mut view = arranger.axis;
    view.left = editor.left();
    let mut dummy = 0.0;
    axis::wheel(ui, Rect::from_min_max(ruler.min, editor.max), &mut view, &mut dummy);
    arranger.axis.scroll = view.scroll;
    arranger.axis.px_per_beat = view.px_per_beat;

    let painter = ui.painter_at(ruler);
    axis::draw_ruler(&painter, ruler, &view, bpb, None, false);

    match selected_lane {
        Some(index) => {
            let target = track.automation[index].target;
            let Some(param) = track.param(target).cloned() else { return };
            let color = track.color;
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(editor));
            child.set_clip_rect(editor);
            let response = lane_editor(&mut child, editor, ui.id().with(("detail_lane", track_id, index)), &mut track.automation[index], &param, &view, snap, color, bpb);
            if response.is_pointer_button_down_on() {
                session.focus = Focus::Detail;
            }
            let painter = ui.painter_at(editor);
            painter.text(
                editor.left_top() + egui::vec2(8.0, 6.0),
                egui::Align2::LEFT_TOP,
                format!("{}  ·  click to add · drag to move · right-click to delete", track.param_label(target)),
                egui::FontId::proportional(10.5),
                theme::TEXT_DIM,
            );
            axis::draw_playhead(&painter, editor, &view, session.transport.playhead);
        }
        None => {
            ui.painter_at(editor).text(editor.center(), egui::Align2::CENTER_CENTER, "No automation lanes. Add one, or right-click a knob.", egui::FontId::proportional(12.0), theme::TEXT_DIM);
        }
    }
    ui.painter().line_segment([list.right_top(), list.right_bottom()], Stroke::new(1.0, theme::SEPARATOR));
}

fn history_tab(ui: &mut Ui, session: &mut Session, history: &History) {
    let entries = history.entries();
    let cursor = history.cursor();
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.label(RichText::new(format!("{} steps", entries.len())).color(theme::TEXT_DIM));
        if ui.add_enabled(cursor > 0, egui::Button::new("Undo").small()).clicked() {
            session.history_jump = Some(cursor - 1);
        }
        if ui.add_enabled(cursor < entries.len(), egui::Button::new("Redo").small()).clicked() {
            session.history_jump = Some(cursor + 1);
        }
    });
    let row_h = 20.0;
    egui::ScrollArea::vertical()
        .id_salt("history")
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        .show_rows(ui, row_h, entries.len() + 1, |ui, range| {
            for i in range {
                let (label, ops, time) = match i {
                    0 => ("Empty Project".to_string(), 0, None),
                    n => {
                        let e = &entries[n - 1];
                        (e.label.clone(), e.ops.len(), Some(e.time))
                    }
                };
                let current = i == cursor;
                let future = i > cursor;
                let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), row_h), Sense::click());
                let painter = ui.painter_at(rect);
                if current {
                    painter.rect_filled(rect, 2.0, theme::ACCENT.gamma_multiply(0.25));
                } else if response.hovered() {
                    painter.rect_filled(rect, 2.0, theme::ROW_SELECTED);
                }
                let color = if future { theme::TEXT_DIM.gamma_multiply(0.7) } else { theme::TEXT };
                painter.text(pos2(rect.left() + 10.0, rect.center().y), egui::Align2::LEFT_CENTER, format!("{i:>4}"), egui::FontId::monospace(10.5), theme::TEXT_DIM);
                painter.text(pos2(rect.left() + 52.0, rect.center().y), egui::Align2::LEFT_CENTER, &label, egui::FontId::proportional(12.0), color);
                let detail = match time {
                    Some(ms) => {
                        let secs = (ms / 1000) % 86400;
                        format!("{} ops · {:02}:{:02}:{:02}", ops, secs / 3600, (secs / 60) % 60, secs % 60)
                    }
                    None => String::new(),
                };
                painter.text(pos2(rect.right() - 10.0, rect.center().y), egui::Align2::RIGHT_CENTER, detail, egui::FontId::proportional(10.5), theme::TEXT_DIM);
                if response.clicked() {
                    session.history_jump = Some(i);
                }
            }
        });
}
