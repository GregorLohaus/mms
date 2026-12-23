use eframe::egui::{self, Align2, Color32, FontId, Rect, ScrollArea, Sense, Stroke, Ui, UiBuilder, pos2, vec2};

use super::arranger::{ADD_RETURN, GroupAction, apply_group_action, return_items};
use super::devices::param_knob;
use super::{theme, widgets};
use crate::model::{ParamTarget, Project, Uid};
use crate::multiplayer::On;
use crate::session::Session;

const STRIP_W: f32 = 100.0;
const MASTER_W: f32 = 210.0;
const NEST_H: f32 = 4.0;
/// What keeps the returns, and the master, apart from the tracks.
const GAP: f32 = 8.0;
/// The column for adding a return, after them.
const ADD_W: f32 = 30.0;
/// The least of a strip its knob, fader and buttons under it need, over which its sends go.
const CONTROLS_H: f32 = 250.0;
/// A row of a strip's input and monitoring.
const INPUT_H: f32 = 18.0;

fn header(ui: &mut Ui, rect: Rect, project: &mut Project, index: Option<usize>, session: &Session) -> f32 {
    let (id, name, color, group, collapsed, members, devices) = {
        let t = match index {
            Some(i) => &project.tracks[i],
            None => &project.master,
        };
        let members = index.map_or(0, |i| project.block_end(i) - i - 1);
        (t.id, t.name.clone(), t.color, t.group, t.collapsed, members, t.devices.len())
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(Rect::from_min_size(rect.min, vec2(rect.width(), 4.0)), 0.0, color);
    let mut x = rect.left() + 8.0;
    if group && let Some(i) = index {
        if widgets::fold_toggle(ui, &painter, pos2(x + 6.0, rect.top() + 18.0), ui.id().with(("mixer_toggle", id)), collapsed).clicked() {
            project.tracks[i].collapsed = !collapsed;
        }
        x += 16.0;
    }
    let clip = painter.with_clip_rect(Rect::from_min_max(pos2(x, rect.top()), pos2(rect.right() - 4.0, rect.top() + 44.0)));
    clip.text(pos2(x, rect.top() + 18.0), Align2::LEFT_CENTER, name, FontId::proportional(12.5), theme::text());
    let mut subtitle = if group {
        format!("Group · {members} tracks")
    } else if index.is_some_and(|i| project.tracks[i].is_return) {
        format!("Return · {devices} fx")
    } else if index.is_none() {
        format!("Output · {devices} fx")
    } else {
        format!("{devices} devices")
    };
    // The master shows how late the whole mix is; a track, what its own plugins add.
    let (latency, hint) = match index {
        None => (session.mix_latency, (session.mix_latency > 0).then(|| format!("The mix comes out {} late; the playhead, metronome and video are held back to match", session.latency_text(session.mix_latency)))),
        Some(_) => (session.latency.get(&id).map_or(0, |l| l.0), session.latency_hint(id)),
    };
    if latency > 0 {
        subtitle = format!("{subtitle} · {}", session.latency_text(latency));
    }
    clip.text(pos2(x, rect.top() + 34.0), Align2::LEFT_CENTER, subtitle, FontId::proportional(10.0), if group { theme::accent() } else { theme::text_dim() });
    if let Some(hint) = hint {
        let line = Rect::from_min_max(pos2(x, rect.top() + 27.0), pos2(rect.right() - 4.0, rect.top() + 41.0));
        ui.interact(line, ui.id().with(("latency", id)), Sense::hover()).on_hover_text(hint);
    }
    rect.top() + 46.0
}

fn controls(ui: &mut Ui, rect: Rect, project: &mut Project, index: Option<usize>, session: &mut Session, top: f32, reserve: f32) {
    let bottom_bars = reserve;
    let area = Rect::from_min_max(pos2(rect.left() + 6.0, top), pos2(rect.right() - 6.0, rect.bottom() - 6.0 - bottom_bars));
    let mut child = ui.new_child(UiBuilder::new().max_rect(area).layout(egui::Layout::top_down(egui::Align::Center)));
    let ui = &mut child;
    let track = match index {
        Some(i) => &mut project.tracks[i],
        None => &mut project.master,
    };
    widgets::name(ui, rect, &track.name);
    let id = track.id;
    param_knob(ui, track, ParamTarget::Pan, theme::accent(), session);
    let chips_h = if index.is_some() { 26.0 } else { 0.0 };
    let height = (ui.available_height() - 40.0 - chips_h).max(60.0);
    let automated = track.live_value(ParamTarget::Volume, session.transport.playhead);
    let peak = session.meters.get(&id).copied().unwrap_or_default();
    let mut peak_db = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let row = ui.available_width();
        ui.add_space(((row - 26.0 - 14.0 - 22.0 - 8.0) * 0.5).max(0.0));
        let fader = widgets::fader(ui, &mut track.volume, automated, height);
        session.people.place_whole(ui, On::Param(id, ParamTarget::Volume), fader.rect, ui.clip_rect());
        let (meter, _) = ui.allocate_exact_size(vec2(14.0, height), Sense::hover());
        peak_db = widgets::level_meter(ui, meter.shrink2(vec2(0.0, 6.0)), egui::Id::new(("meter_hold", id)), widgets::Level { peak, rms: None });
        let (scale, _) = ui.allocate_exact_size(vec2(22.0, height), Sense::hover());
        widgets::meter_scale(ui.painter(), scale.shrink2(vec2(0.0, 6.0)));
    });
    let shown = automated.unwrap_or(track.volume.value);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let row = ui.available_width();
        ui.add_space(((row - 84.0) * 0.5).max(0.0));
        widgets::readout(ui, track.volume.format(shown));
        let (text, color) = match peak_db {
            Some(db) if db >= 0.0 => (format!("{db:+.1}"), theme::arm()),
            Some(db) => (format!("{db:.1}"), theme::text()),
            None => ("-inf".to_string(), theme::text_dim()),
        };
        widgets::readout_in(ui, text, color).on_hover_text("Peak");
    });
    if index.is_some() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let count = if track.takes_clips() { 4.0 } else { 3.0 };
            ui.add_space(((ui.available_width() - count * 21.0) * 0.5).max(0.0));
            widgets::chip(ui, &mut track.invert, "Ø", theme::accent()).on_hover_text("Invert phase: the track's output turned upside down");
            widgets::chip(ui, &mut track.mute, "M", theme::mute()).on_hover_text("Mute");
            widgets::chip(ui, &mut track.solo, "S", theme::solo()).on_hover_text("Solo");
            if track.takes_clips() {
                widgets::chip(ui, &mut track.arm, "R", theme::arm()).on_hover_text("Record arm");
            }
        });
    }
}

/// `returns` are all there are, each a row of the strip's sends; `action` is what its menu says to do
/// with one.
#[allow(clippy::too_many_arguments)]
fn strip(ui: &mut Ui, rect: Rect, project: &mut Project, index: usize, session: &mut Session, reserve: f32, returns: &[Uid], action: &mut Option<GroupAction>) {
    let (id, group, returned) = (project.tracks[index].id, project.tracks[index].group, project.tracks[index].is_return);
    let selected = session.selection.track == Some(id);
    session.people.place_whole(ui, On::Strip(id), rect, ui.clip_rect());
    let response = ui.interact(rect, ui.id().with(("strip", id)), Sense::click());
    widgets::name_area(&response, &format!("Strip of {}", project.tracks[index].name));
    if response.clicked() {
        session.selection.track = Some(id);
        session.show_view_beside(crate::ui::layout::View::Devices, crate::ui::layout::View::Mixer);
    }
    if returned {
        response.context_menu(|ui| return_items(ui, id, ["Move Left", "Move Right"], action));
    }
    let fill = if selected {
        theme::row_selected()
    } else if group || returned {
        theme::panel_dark()
    } else {
        theme::panel()
    };
    ui.painter().rect_filled(rect, 0.0, fill);
    if returned {
        ui.painter().line_segment([rect.left_top(), rect.left_bottom()], Stroke::new(1.0_f32, theme::separator()));
    }
    ui.painter().line_segment([rect.right_top(), rect.right_bottom()], Stroke::new(1.0_f32, theme::separator()));
    let mut colors: Vec<Color32> = Vec::new();
    if group {
        colors.push(project.tracks[index].color);
    }
    let mut at = project.tracks[index].parent;
    while let Some(p) = at {
        let Some(t) = project.track(p) else { break };
        colors.push(t.color);
        at = t.parent;
        if colors.len() > project.tracks.len() {
            break;
        }
    }
    for (level, color) in colors.iter().rev().enumerate() {
        let y = rect.bottom() - (level + 1) as f32 * NEST_H;
        ui.painter().rect_filled(Rect::from_min_max(pos2(rect.left(), y), pos2(rect.right(), y + NEST_H - 1.0)), 0.0, color.gamma_multiply(0.8));
    }
    let top = header(ui, rect, project, Some(index), session);
    // Its input and monitoring, a row each; a group's strip and a return's keep their room so faders
    // line up.
    let row = |k: f32| Rect::from_min_size(pos2(rect.left() + 4.0, top + k * INPUT_H), vec2(rect.width() - 8.0, INPUT_H));
    if project.tracks[index].takes_clips() {
        crate::ui::track_input::cells(ui, row(0.0), row(1.0), &mut project.tracks[index], session.inputs.as_ref());
    }
    let mut top = top + 2.0 * INPUT_H + 4.0;
    if !returns.is_empty() {
        // As many as there is room for, the rest scrolled to.
        let most = (rect.bottom() - reserve - top - CONTROLS_H).max(widgets::rows_height(1));
        let sends = Rect::from_min_size(pos2(rect.left() + 4.0, top), vec2(rect.width() - 8.0, (widgets::rows_height(returns.len()) + 1.0).min(most)));
        widgets::table_in(ui, ("sends", id), sends, |table| {
            table.name("Sends");
            widgets::List::new(("sends", id)).show(table, |table| super::sends::rows(table, &mut project.tracks[index], returns, session));
        });
        top = sends.bottom() + 6.0;
    }
    controls(ui, rect, project, Some(index), session, top, reserve);
}

fn master(ui: &mut Ui, rect: Rect, project: &mut Project, session: &mut Session, reserve: f32) {
    let master: Uid = project.master.id;
    let selected = session.selection.track == Some(master);
    session.people.place_whole(ui, On::Strip(master), rect, ui.clip_rect());
    let response = ui.interact(rect, ui.id().with("master_strip"), Sense::click());
    widgets::name_area(&response, "Strip of the master");
    if response.clicked() {
        session.selection.track = Some(master);
        session.show_view_beside(crate::ui::layout::View::Devices, crate::ui::layout::View::Mixer);
    }
    ui.painter().rect_filled(rect, 0.0, if selected { theme::row_selected() } else { theme::panel() });
    ui.painter().line_segment([rect.left_top(), rect.left_bottom()], Stroke::new(1.0_f32, theme::separator()));
    let top = header(ui, rect, project, None, session);
    let size = (rect.width() - 16.0).min((rect.height() - 250.0).max(80.0));
    let scope = Rect::from_min_size(pos2(rect.center().x - size * 0.5, top), vec2(size, size));
    widgets::stereo_scope(ui, scope, &[], &session.scope);
    ui.painter().text(
        pos2(rect.left() + 8.0, scope.bottom() + 10.0),
        Align2::LEFT_CENTER,
        match widgets::correlation(&session.scope) {
            Some(k) => format!("Correlation {k:+.2}"),
            None => "Correlation —".to_string(),
        },
        FontId::proportional(10.0),
        theme::text_dim(),
    );
    controls(ui, rect, project, None, session, scope.bottom() + 20.0, reserve);
}

pub fn show(ui: &mut Ui, project: &mut Project, session: &mut Session) {
    let rect = ui.available_rect_before_wrap();
    ui.painter().rect_filled(rect, 0.0, theme::bg());
    let visible: Vec<usize> = (0..project.tracks.len()).filter(|i| !project.hidden(*i)).collect();
    let returns: Vec<Uid> = project.returns().iter().map(|t| t.id).collect();
    // The returns are at the end, apart from the tracks, and the master after them.
    let tracks = visible.len() - returns.len();
    let returns_at = tracks as f32 * STRIP_W + GAP;
    let add_at = returns_at + returns.len() as f32 * STRIP_W;
    let width = add_at + ADD_W + MASTER_W;
    let reserve = visible.iter().map(|i| project.depth(*i) + project.tracks[*i].group as usize).max().unwrap_or(0) as f32 * NEST_H;
    let mut action = None;
    ScrollArea::horizontal().auto_shrink([false, false]).show(ui, |ui| {
        let height = ui.available_height();
        let (area, _) = ui.allocate_exact_size(vec2(width.max(ui.available_width()), height), Sense::hover());
        let column = |x: f32, width: f32| Rect::from_min_size(pos2(area.left() + x, area.top()), vec2(width, height));
        for (slot, index) in visible.iter().enumerate() {
            let x = if slot < tracks { slot as f32 * STRIP_W } else { returns_at + (slot - tracks) as f32 * STRIP_W };
            strip(ui, column(x, STRIP_W), project, *index, session, reserve, &returns, &mut action);
        }
        let button = Rect::from_min_size(column(add_at, ADD_W).min, vec2(ADD_W, theme::ROW_H));
        widgets::bar(ui, "add_return", button, |ui| {
            if widgets::fill_segment(ui, false, "+").on_hover_text(ADD_RETURN).clicked() {
                action = Some(GroupAction::AddReturn);
            }
        });
        master(ui, column(add_at + ADD_W, MASTER_W), project, session, reserve);
    });
    if let Some(action) = action {
        apply_group_action(project, session, action);
    }
    if !session.scope.is_empty() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
    }
}
