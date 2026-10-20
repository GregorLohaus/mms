use eframe::egui::{self, Rect, RichText, Sense, Stroke, Ui, pos2};

use super::arranger::Arranger;
use super::automation::lane_editor;
use super::axis;
use super::piano_roll::PianoRoll;
use super::{devices, hints, theme};
use crate::model::{ClipKind, ParamTarget, Project};
use crate::plugin::PluginHost;
use crate::media_cache::MediaCache;
use crate::session::{ClipView, DetailTab, Focus, Session};
use crate::keymap::Scope;

const LIST_W: f32 = 210.0;

#[derive(Default)]
pub struct Detail {
    piano_roll: PianoRoll,
    audio: super::audio_editor::AudioEditor,
    timeline: super::timeline_editor::TimelineEditor,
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
    ) {
        ui.horizontal(|ui| {
            for (tab, label) in [
                (DetailTab::Clip, "EDITOR"),
                (DetailTab::Devices, "DEVICES"),
                (DetailTab::Automation, "AUTOMATION"),
            ] {
                let selected = session.detail_tab == tab;
                let text = RichText::new(label).size(11.0).strong().color(if selected { theme::ACCENT } else { theme::TEXT_DIM });
                if ui.selectable_label(selected, text).clicked() {
                    session.detail_tab = tab;
                }
            }
            ui.separator();
            let whole_track = super::timeline_editor::nothing_selected(session);
            let timeline = session.detail_tab == DetailTab::Clip && (session.clip_view == ClipView::Timeline || whole_track);
            let context = match session.detail_tab {
                DetailTab::Clip if timeline => {
                    let n = match self.timeline.count() {
                        0 => super::timeline_editor::selected_clips(project, session).len(),
                        n => n,
                    };
                    let clips = format!("{n} clip{}", if n == 1 { "" } else { "s" });
                    match session.selection.track.and_then(|id| project.track(id)).filter(|_| whole_track) {
                        Some(track) => Some(format!("Timeline · {} · {clips}", track.name)),
                        None => Some(format!("Timeline · {clips}")),
                    }
                }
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
            if session.detail_tab == DetailTab::Clip {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(8.0);
                    for (view, label, tip) in [
                        (ClipView::Timeline, "Timeline", "Edit every selected clip at its place in the song"),
                        (ClipView::Clip, "Clip", "Edit the focused clip on its own"),
                    ] {
                        let on = if whole_track { view == ClipView::Timeline } else { session.clip_view == view };
                        let text = RichText::new(label).size(11.0).color(if on { theme::ACCENT } else { theme::TEXT_DIM });
                        let enabled = !(whole_track && view == ClipView::Clip);
                        let tip = if enabled { tip } else { "Select a clip to edit it on its own" };
                        if ui.add_enabled(enabled, egui::Button::selectable(on, text)).on_hover_text(tip).on_disabled_hover_text(tip).clicked() && !on {
                            session.clip_view = view;
                            session.selection.notes.clear();
                        }
                    }
                });
            }
        });
        let rect = ui.available_rect_before_wrap();
        ui.painter().line_segment([rect.left_top(), rect.right_top()], Stroke::new(1.0, theme::SEPARATOR));
        ui.add_space(2.0);

        let hovered = ui.rect_contains_pointer(ui.available_rect_before_wrap());
        if hovered && ui.input(|i| i.pointer.any_pressed()) {
            session.focus = Focus::Detail;
        }

        let scope = match session.detail_tab {
            DetailTab::Clip if session.clip_view == ClipView::Timeline || super::timeline_editor::nothing_selected(session) => Some(Scope::NoteEditor),
            DetailTab::Clip => match session.selection.detail_clip.and_then(|id| project.clip(id)).map(|c| c.kind()) {
                Some(ClipKind::Midi) => Some(Scope::NoteEditor),
                Some(_) => Some(Scope::AudioEditor),
                None => None,
            },
            DetailTab::Devices => Some(Scope::Devices),
            DetailTab::Automation => Some(Scope::Automation),
        };
        let area = ui.available_rect_before_wrap();
        let (main, bar) = match scope {
            Some(scope) => hints::split(ui, area, scope),
            None => (area, None),
        };
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(main).layout(*ui.layout()));
        match session.detail_tab {
            DetailTab::Clip => self.clip_tab(&mut child, project, session, video),
            DetailTab::Devices => devices::show(&mut child, project, session, plugins),
            DetailTab::Automation => automation_tab(&mut child, project, session, arranger),
        }
        if let (Some(bar), Some(scope)) = (bar, scope) {
            hints::bar(ui, bar, scope);
        }
        ui.advance_cursor_after_rect(area);
    }

    fn clip_tab(&mut self, ui: &mut Ui, project: &mut Project, session: &mut Session, video: &mut MediaCache) {
        if session.clip_view == ClipView::Timeline || super::timeline_editor::nothing_selected(session) {
            self.timeline.show(ui, project, session, video);
            return;
        }
        let Some(id) = session.selection.detail_clip else {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new("Click a clip to edit it here").color(theme::TEXT_DIM));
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
    let bars = project.bars();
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
    axis::draw_ruler(&painter, ruler, &view, &bars, None, false);

    match selected_lane {
        Some(index) => {
            let target = track.automation[index].target;
            let Some(param) = track.param(target).cloned() else { return };
            let color = track.color;
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(editor));
            child.set_clip_rect(editor);
            let response = lane_editor(&mut child, editor, ui.id().with(("detail_lane", track_id, index)), &mut track.automation[index], &param, &view, snap, color, &bars, session.tool != crate::session::Tool::Time);
            if response.is_pointer_button_down_on() {
                session.focus = Focus::Detail;
            }
            axis::click_locate(ui, &response, &view, session, |b| b);
            let painter = ui.painter_at(editor);
            painter.text(
                editor.left_top() + egui::vec2(8.0, 6.0),
                egui::Align2::LEFT_TOP,
                track.param_label(target),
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

