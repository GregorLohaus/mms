use eframe::egui::{self, Align2, FontId, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};

use super::arranger::Arranger;
use super::automation::lane_editor;
use super::axis;
use super::clip_editor::{self, ClipEditor};
use super::layout::View;
use super::{devices, hints, theme, widgets};
use crate::model::{ClipKind, ParamTarget, Project};
use crate::plugin::PluginHost;
use crate::media_cache::MediaCache;
use crate::session::{ClipView, Focus, Session};
use crate::keymap::Scope;

const LIST_W: f32 = 210.0;

#[derive(Default)]
pub struct Detail {
    clip: ClipEditor,
    timeline: ClipEditor,
}

impl Detail {
    /// What a detail view is editing, for the header row after its panel's tabs: the clip or
    /// track, and for the editor the switch between one clip and the timeline.
    pub fn header(&mut self, ui: &mut Ui, view: View, project: &Project, session: &mut Session) {
        let whole_track = clip_editor::nothing_selected(session);
        let timeline = view == View::Editor && (session.clip_view == ClipView::Timeline || whole_track);
        let context = match view {
            View::Editor if timeline => {
                let n = match self.timeline.count() {
                    0 => clip_editor::selected_clips(project, session).len(),
                    n => n,
                };
                let clips = format!("{n} clip{}", if n == 1 { "" } else { "s" });
                match session.selection.track.and_then(|id| project.track(id)).filter(|_| whole_track) {
                    Some(track) => Some(format!("Timeline · {} · {clips}", track.name)),
                    None => Some(format!("Timeline · {clips}")),
                }
            }
            View::Editor => session.selection.detail_clip.and_then(|id| project.clip(id)).map(|c| format!("{} · {}", c.kind().label(), c.name)),
            _ => session.selection.track.and_then(|id| project.track(id)).map(|t| t.name.clone()),
        };
        // The editor's Clip/Timeline switch goes at the right end; the text gives way to it.
        let reserve = if view == View::Editor { 130.0 } else { 0.0 };
        if let Some(text) = context {
            ui.scope(|ui| {
                ui.set_max_width((ui.available_width() - reserve).max(0.0));
                ui.add(egui::Label::new(RichText::new(text).color(theme::text())).truncate());
            });
        }
        // In a panel too narrow for it, the switch is left out rather than drawn over the tabs.
        if view == View::Editor && ui.available_width() >= reserve - 10.0 {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for (mode, label, tip) in [
                    (ClipView::Timeline, "Timeline", "Edit every selected clip at its place in the song"),
                    (ClipView::Clip, "Clip", "Edit the focused clip on its own"),
                ] {
                    let on = if whole_track { mode == ClipView::Timeline } else { session.clip_view == mode };
                    let enabled = !(whole_track && mode == ClipView::Clip);
                    let tip = if enabled { tip } else { "Select a clip to edit it on its own" };
                    let clicked = ui.add_enabled_ui(enabled, |ui| super::widgets::bar_button(ui, on, RichText::new(label).size(11.0)).on_hover_text(tip).on_disabled_hover_text(tip).clicked()).inner;
                    if clicked && !on {
                        session.clip_view = mode;
                        session.selection.notes.clear();
                    }
                }
            });
        }
    }

    /// A detail view's contents, with its shortcut hints.
    #[allow(clippy::too_many_arguments)]
    pub fn body(&mut self, ui: &mut Ui, view: View, project: &mut Project, session: &mut Session, arranger: &mut Arranger, plugins: &mut PluginHost, video: &mut MediaCache) {
        let hovered = ui.rect_contains_pointer(ui.available_rect_before_wrap());
        if hovered && ui.input(|i| i.pointer.any_pressed()) {
            session.focus = Focus::Detail;
        }
        let scope = match view {
            View::Editor if session.clip_view == ClipView::Timeline || clip_editor::nothing_selected(session) => Some(Scope::NoteEditor),
            View::Editor => match session.selection.detail_clip.and_then(|id| project.clip(id)).map(|c| c.kind()) {
                Some(ClipKind::Midi) => Some(Scope::NoteEditor),
                Some(_) => Some(Scope::AudioEditor),
                None => None,
            },
            View::Devices => Some(Scope::Devices),
            View::Automation => Some(Scope::Automation),
            _ => None,
        };
        let area = ui.available_rect_before_wrap();
        let (main, bar) = match scope {
            Some(scope) => hints::split(ui, area, scope),
            None => (area, None),
        };
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(main).layout(*ui.layout()));
        match view {
            View::Editor => self.clip_tab(&mut child, project, session, video),
            View::Devices => devices::show(&mut child, project, session, plugins),
            View::Automation => automation_tab(&mut child, project, session, arranger),
            _ => {}
        }
        if let (Some(bar), Some(scope)) = (bar, scope) {
            hints::bar(ui, bar, scope);
        }
        ui.advance_cursor_after_rect(area);
    }

    fn clip_tab(&mut self, ui: &mut Ui, project: &mut Project, session: &mut Session, video: &mut MediaCache) {
        if session.clip_view == ClipView::Timeline || clip_editor::nothing_selected(session) {
            self.timeline.show_timeline(ui, project, session, video);
            return;
        }
        let Some(id) = session.selection.detail_clip else {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new("Click a clip to edit it here").color(theme::text_dim()));
            });
            return;
        };
        if project.clip(id).is_some() {
            self.clip.show_clip(ui, project, session, video, id);
        }
    }
}

fn automation_tab(ui: &mut Ui, project: &mut Project, session: &mut Session, arranger: &mut Arranger) {
    let Some(track_id) = session.selection.track else {
        ui.centered_and_justified(|ui| {
            ui.label(RichText::new("Select a track to edit its automation").color(theme::text_dim()));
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

    let mut list_ui = ui.new_child(egui::UiBuilder::new().max_rect(list));
    list_ui.set_clip_rect(list);
    let selected_lane = match session.selection.lane {
        Some((t, l)) if t == track_id && l < track.automation.len() => Some(l),
        _ => None,
    };
    let shown = selected_lane.or(if track.automation.is_empty() { None } else { Some(0) });
    let mut select = None;
    let mut add = None;
    widgets::form(&mut list_ui, |form| {
        form.line(|ui| {
            let title = RichText::new(format!("LANES · {}", track.automation.len())).size(10.5).color(theme::text_dim());
            widgets::line_with_buttons(ui, title, |ui| {
                let response = widgets::segment(ui, false, "+ Lane").on_hover_text("Automate another parameter");
                egui::Popup::menu(&response).id(response.id.with("lanes")).show(|ui| {
                    egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                        let mut targets = vec![ParamTarget::Volume, ParamTarget::Pan];
                        for d in &track.devices {
                            for p in 0..d.params.len() {
                                targets.push(ParamTarget::Device { device: d.id, param: p });
                            }
                        }
                        for target in targets {
                            if track.lane_index(target).is_none() && widgets::menu_item(ui, track.param_label(target)).clicked() {
                                add = Some(target);
                                ui.close();
                            }
                        }
                    });
                });
            });
        });
    });
    list_ui.add_space(-1.0);
    egui::ScrollArea::vertical().id_salt("lanes").auto_shrink([false, false]).show(&mut list_ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (i, lane) in track.automation.iter().enumerate() {
            let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), theme::ROW_H), Sense::click());
            let painter = ui.painter_at(rect);
            let selected = shown == Some(i);
            if selected {
                painter.rect_filled(rect, 0.0, theme::selection());
                painter.rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), 0.0, theme::accent());
            } else if response.hovered() {
                painter.rect_filled(rect, 0.0, theme::hover().gamma_multiply(0.6));
            }
            painter.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0_f32, theme::separator()));
            let count = format!("{} pts", lane.points.len());
            let count_w = 44.0;
            let color = if selected || response.hovered() { theme::text() } else { theme::text_dim() };
            painter
                .with_clip_rect(Rect::from_min_max(rect.min, pos2(rect.right() - count_w, rect.bottom())))
                .text(pos2(rect.left() + 10.0, rect.center().y), Align2::LEFT_CENTER, track.param_label(lane.target), FontId::proportional(12.0), color);
            painter.text(pos2(rect.right() - 8.0, rect.center().y), Align2::RIGHT_CENTER, count, FontId::proportional(10.0), theme::text_dim());
            if response.clicked() {
                select = Some(i);
            }
        }
    });
    if let Some(target) = add {
        let lane = track.ensure_lane(target);
        track.automation_open = true;
        session.open_lane(track_id, lane);
    } else if let Some(i) = select {
        session.open_lane(track_id, i);
    }
    let selected_lane = select.or(shown);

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
            let response = lane_editor(&mut child, editor, ui.id().with(("detail_lane", track_id, index)), &mut track.automation[index].points, &param, &view, snap, color, &bars, session.tool != crate::session::Tool::Time);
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
                theme::text_dim(),
            );
            axis::draw_playhead(&painter, editor, &view, session.transport.playhead);
        }
        None => {
            ui.painter_at(editor).text(editor.center(), egui::Align2::CENTER_CENTER, "No automation lanes. Add one, or right-click a knob.", egui::FontId::proportional(12.0), theme::text_dim());
        }
    }
    ui.painter().line_segment([list.right_top(), list.right_bottom()], Stroke::new(1.0_f32, theme::separator()));
}

