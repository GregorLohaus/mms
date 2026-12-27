use eframe::egui::{self, Align2, Color32, FontId, Rect, ScrollArea, Sense, Stroke, Ui, UiBuilder, pos2, vec2};

use super::arranger::{ADD_RETURN, GroupAction, apply_group_action, return_items};
use super::devices::{self, Flow, param_knob};
use super::{theme, widgets};
use crate::model::{ParamTarget, Project, Track, Uid};
use crate::multiplayer::On;
use crate::session::Session;

const STRIP_W: f32 = 100.0;
const MASTER_W: f32 = 210.0;
const NEST_H: f32 = 4.0;
/// What keeps the returns, where there are any, apart from the tracks.
const GAP: f32 = 8.0;
/// The column for adding a return, after them.
const ADD_W: f32 = 30.0;
/// The most room the master's goniometer takes down a tall mixer.
const SCOPE_H: f32 = 160.0;
/// The least of a strip its knob, fader and buttons under it need, over which its sends go.
const CONTROLS_H: f32 = 250.0;

/// What a strip says it is, under or beside its name, and what its latency is told by.
fn subtitle(project: &Project, index: Option<usize>, session: &Session) -> (String, Option<String>) {
    let counted = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    let text = match index {
        None => format!("Output · {} fx", project.master.devices.len()),
        Some(i) if project.tracks[i].group => format!("Group · {}", counted(project.block_end(i) - i - 1, "track")),
        Some(i) if project.tracks[i].is_return => format!("Return · {} fx", project.tracks[i].devices.len()),
        Some(i) => counted(project.tracks[i].devices.len(), "device"),
    };
    // The master shows how late the whole mix is; a track, what its own plugins add.
    let (latency, hint) = match index {
        None => (session.mix_latency, (session.mix_latency > 0).then(|| format!("The mix comes out {} late; the playhead, metronome and video are held back to match", session.latency_text(session.mix_latency)))),
        Some(i) => {
            let id = project.tracks[i].id;
            (session.latency.get(&id).map_or(0, |l| l.0), session.latency_hint(id))
        }
    };
    (if latency > 0 { format!("{text} · {}", session.latency_text(latency)) } else { text }, hint)
}

/// The colours of the groups the track at `index` is in, the outermost first, and its own when it is
/// one: what marks its strip as theirs.
fn nest_colors(project: &Project, index: usize) -> Vec<Color32> {
    let track = &project.tracks[index];
    let mut colors: Vec<Color32> = track.group.then_some(track.color).into_iter().collect();
    let mut at = track.parent;
    while let Some(t) = at.and_then(|p| project.track(p)) {
        colors.push(t.color);
        at = t.parent;
        if colors.len() > project.tracks.len() {
            break;
        }
    }
    colors.reverse();
    colors
}

/// How many switches a track has: only one that takes clips records.
fn switch_count(track: &Track) -> usize {
    if track.takes_clips() { 4 } else { 3 }
}

/// How wide a track's switches are.
fn switches_w(track: &Track) -> f32 {
    switch_count(track) as f32 * 21.0
}

/// A track's switches: its phase, mute, solo and, where it takes clips, record arm.
fn switches(ui: &mut Ui, track: &mut Track) {
    ui.spacing_mut().item_spacing.x = 3.0;
    widgets::chip(ui, &mut track.invert, "Ø", theme::accent()).on_hover_text("Invert phase: the track's output turned upside down");
    widgets::chip(ui, &mut track.mute, "M", theme::mute()).on_hover_text("Mute");
    widgets::chip(ui, &mut track.solo, "S", theme::solo()).on_hover_text("Solo");
    if track.takes_clips() {
        widgets::chip(ui, &mut track.arm, "R", theme::arm()).on_hover_text("Record arm");
    }
}

/// The highest peak a meter holds, in dBFS.
fn peak_readout(ui: &mut Ui, peak_db: Option<f32>) {
    let (text, color) = match peak_db {
        Some(db) if db >= 0.0 => (format!("{db:+.1}"), theme::arm()),
        Some(db) => (format!("{db:.1}"), theme::text()),
        None => ("-inf".to_string(), theme::text_dim()),
    };
    widgets::readout_in(ui, text, color).on_hover_text("Peak");
}

/// The strip of track `id` was clicked: it is the one in front, its devices shown beside the mixer.
fn pick(session: &mut Session, id: Uid) {
    session.selection.track = Some(id);
    session.show_view_beside(crate::ui::layout::View::Devices, crate::ui::layout::View::Mixer);
}

fn header(ui: &mut Ui, rect: Rect, project: &mut Project, index: Option<usize>, session: &Session) -> f32 {
    let (id, name, color, group, collapsed) = {
        let t = match index {
            Some(i) => &project.tracks[i],
            None => &project.master,
        };
        (t.id, t.name.clone(), t.color, t.group, t.collapsed)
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
    let (subtitle, hint) = subtitle(project, index, session);
    clip.text(pos2(x, rect.top() + 34.0), Align2::LEFT_CENTER, subtitle, FontId::proportional(10.0), if group { theme::accent() } else { theme::text_dim() });
    if let Some(hint) = hint {
        let line = Rect::from_min_max(pos2(x, rect.top() + 27.0), pos2(rect.right() - 4.0, rect.top() + 41.0));
        ui.interact(line, ui.id().with(("latency", id)), Sense::hover()).on_hover_text(hint);
    }
    rect.top() + 46.0
}

fn controls(ui: &mut Ui, rect: Rect, project: &mut Project, index: Option<usize>, session: &mut Session, top: f32, reserve: f32) {
    let bottom_bars = reserve;
    let area = Rect::from_min_max(pos2(rect.left() + 2.0, top), pos2(rect.right() - 2.0, rect.bottom() - 6.0 - bottom_bars));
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
        ui.add_space(((row - 94.0) * 0.5).max(0.0));
        widgets::readout(ui, track.volume.format(shown));
        peak_readout(ui, peak_db);
    });
    if index.is_some() {
        ui.horizontal(|ui| {
            ui.add_space(((ui.available_width() - switches_w(track)) * 0.5).max(0.0));
            switches(ui, track);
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
        pick(session, id);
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
        ui.painter().vline(rect.left() - 0.5, rect.y_range(), Stroke::new(1.0_f32, theme::separator()));
    }
    ui.painter().vline(rect.right() - 0.5, rect.y_range(), Stroke::new(1.0_f32, theme::separator()));
    for (level, color) in nest_colors(project, index).into_iter().enumerate() {
        let y = rect.bottom() - (level + 1) as f32 * NEST_H;
        ui.painter().rect_filled(Rect::from_min_max(pos2(rect.left(), y), pos2(rect.right(), y + NEST_H - 1.0)), 0.0, color.gamma_multiply(0.8));
    }
    let top = header(ui, rect, project, Some(index), session);
    // Rows go from the line before the strip to its own, sharing both.
    let across = |top: f32, height: f32| Rect::from_min_max(pos2(rect.left() - 1.0, top), pos2(rect.right(), top + height));
    // Its input and monitoring, a row each; a group's strip and a return's keep their room so faders
    // line up.
    let inputs = across(top, widgets::rows_height(2) + 1.0);
    if project.tracks[index].takes_clips() {
        crate::ui::track_input::rows(ui, inputs, project, index, session.inputs.as_ref());
    }
    let mut top = inputs.bottom() + 4.0;
    if !returns.is_empty() {
        // As many as there is room for, the rest scrolled to.
        let most = (rect.bottom() - reserve - top - CONTROLS_H).max(widgets::rows_height(1));
        let sends = across(top, (widgets::rows_height(returns.len()) + 1.0).min(most));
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
        pick(session, master);
    }
    ui.painter().rect_filled(rect, 0.0, if selected { theme::row_selected() } else { theme::panel() });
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

/// How tall a strip is down a tall mixer: its name, fader, meter and pan, and `more` rows, for its
/// input where it takes one and for each of its sends.
fn lying_h(more: usize) -> f32 {
    widgets::rows_height(4 + more) + 1.0
}

/// The `returns` that `track` can send to: those a lying strip has a row for.
fn sends_of(track: &Track, returns: &[Uid]) -> Vec<Uid> {
    returns.iter().copied().filter(|to| track.send(*to).is_some()).collect()
}

/// A strip lying in `rect`, down a tall mixer: what a standing one has, in rows, its fader and meter
/// across it. `index` is none for the master; `sends` are the returns it can send to.
fn lying_strip(ui: &mut Ui, rect: Rect, project: &mut Project, index: Option<usize>, session: &mut Session, sends: &[Uid], action: &mut Option<GroupAction>) {
    let (said, hint) = subtitle(project, index, session);
    let track = index.map_or(&project.master, |i| &project.tracks[i]);
    let (id, color, group, returned, collapsed, title) = (track.id, track.color, track.group, track.is_return, track.collapsed, track.name.clone());
    let name = if index.is_some() { format!("Strip of {title}") } else { "Strip of the master".to_string() };
    session.people.place_whole(ui, On::Strip(id), rect, ui.clip_rect());
    let picked = widgets::Pick::By(session.selection.track == Some(id));
    let (_, response) = widgets::card(ui, ("strip", id), rect, &name, color, picked, |ui| {
        widgets::table_in(ui, ("lying_strip", id), rect, |table| {
            table.name(&name);
            table.line(|ui| {
                if group && widgets::fold_cell(ui, collapsed).clicked() && let Some(i) = index {
                    project.tracks[i].collapsed = !collapsed;
                }
                widgets::at_end(ui, |ui| {
                    if let Some(i) = index {
                        let track = &mut project.tracks[i];
                        let size = vec2(switches_w(track), theme::ROW_H);
                        ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| switches(ui, track));
                    }
                    let note = widgets::end_note(ui, said);
                    if let Some(hint) = hint {
                        note.on_hover_text(hint);
                    }
                });
                widgets::title_cell(ui, &title, true);
            });
            let strip = match index {
                Some(i) => &mut project.tracks[i],
                None => &mut project.master,
            };
            devices::param_row(table, strip, ParamTarget::Volume, theme::accent(), session);
            table.line(|ui| {
                const PEAK_W: f32 = 48.0;
                let (meter, _) = ui.allocate_exact_size(vec2((ui.available_width() - PEAK_W).max(0.0), theme::ROW_H), Sense::hover());
                let peak = session.meters.get(&id).copied().unwrap_or_default();
                let peak_db = widgets::level_meter(ui, meter.shrink2(vec2(6.0, 5.0)), egui::Id::new(("meter_hold", id)), widgets::Level { peak, rms: None });
                ui.add_space(3.0);
                peak_readout(ui, peak_db);
            });
            let strip = match index {
                Some(i) => &mut project.tracks[i],
                None => &mut project.master,
            };
            devices::param_row(table, strip, ParamTarget::Pan, theme::accent(), session);
            if let Some(i) = index.filter(|i| project.tracks[*i].takes_clips()) {
                super::track_input::beside(table, project, i, session.inputs.as_ref());
            }
            if let Some(i) = index {
                super::sends::rows(table, &mut project.tracks[i], sends, session);
            }
        });
    });
    let Some(response) = response else { return };
    if response.clicked() {
        pick(session, id);
    }
    if returned {
        response.context_menu(|ui| return_items(ui, id, ["Move Up", "Move Down"], action));
    }
}

pub fn show(ui: &mut Ui, project: &mut Project, session: &mut Session) {
    let rect = ui.available_rect_before_wrap();
    ui.painter().rect_filled(rect, 0.0, theme::bg());
    let visible: Vec<usize> = (0..project.tracks.len()).filter(|i| !project.hidden(*i)).collect();
    let returns: Vec<Uid> = project.returns().iter().map(|t| t.id).collect();
    // The returns are at the end, apart from the tracks, and the master after them.
    let tracks = visible.len() - returns.len();
    let gap = if returns.is_empty() { 0.0 } else { GAP };
    let mut action = None;
    let add = |ui: &mut Ui, rect: Rect, action: &mut Option<GroupAction>| {
        if widgets::add_card(ui, "add_return", rect, "Add a return", |r| Some(widgets::add_color(r.hovered()))).on_hover_text(ADD_RETURN).clicked() {
            *action = Some(GroupAction::AddReturn);
        }
    };
    match Flow::of(rect.size()) {
        Flow::Across => {
            let returns_at = tracks as f32 * STRIP_W + gap;
            let add_at = returns_at + returns.len() as f32 * STRIP_W;
            let width = add_at + ADD_W + MASTER_W;
            let reserve = visible.iter().map(|i| project.depth(*i) + project.tracks[*i].group as usize).max().unwrap_or(0) as f32 * NEST_H;
            ScrollArea::horizontal().auto_shrink([false, false]).show(ui, |ui| {
                let height = ui.available_height();
                let (area, _) = ui.allocate_exact_size(vec2(width.max(ui.available_width()), height), Sense::hover());
                let column = |x: f32, width: f32| Rect::from_min_size(pos2(area.left() + x, area.top()), vec2(width, height));
                for (slot, index) in visible.iter().enumerate() {
                    let x = if slot < tracks { slot as f32 * STRIP_W } else { returns_at + (slot - tracks) as f32 * STRIP_W };
                    strip(ui, column(x, STRIP_W), project, *index, session, reserve, &returns, &mut action);
                }
                // From the line of the strip before it.
                add(ui, column(add_at - 1.0, ADD_W + 1.0), &mut action);
                master(ui, column(add_at + ADD_W, MASTER_W), project, session, reserve);
            });
        }
        Flow::Down => {
            // Where each goes, from the top, a point over the one before so that they share a line.
            let mut end = 0.0;
            let mut next = |height: f32| {
                let at = end;
                end += height - 1.0;
                (at, height)
            };
            let mut strips = Vec::new();
            for (slot, index) in visible.iter().enumerate() {
                if slot == tracks {
                    next(gap + 1.0);
                }
                let track = &project.tracks[*index];
                let sends = sends_of(track, &returns);
                let at = next(lying_h(track.takes_clips() as usize + sends.len()));
                strips.push((*index, sends, at));
            }
            let (add_at, master_at, scope_at) = (next(theme::ROW_H), next(lying_h(0)), next(rect.width().min(SCOPE_H)));
            ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), scope_at.0 + scope_at.1), Sense::hover());
                let row = |(y, height): (f32, f32)| Rect::from_min_size(pos2(area.left(), area.top() + y), vec2(area.width(), height));
                for (index, sends, at) in strips {
                    let mut rect = row(at);
                    // The groups it is in down its start, one after another.
                    for color in nest_colors(project, index) {
                        ui.painter().rect_filled(Rect::from_min_size(rect.min, vec2(NEST_H - 1.0, rect.height())), 0.0, color.gamma_multiply(0.8));
                        rect.min.x += NEST_H;
                    }
                    lying_strip(ui, rect, project, Some(index), session, &sends, &mut action);
                }
                add(ui, row(add_at), &mut action);
                lying_strip(ui, row(master_at), project, None, session, &[], &mut action);
                widgets::stereo_scope(ui, row(scope_at), &[], &session.scope);
            });
        }
    }
    if let Some(action) = action {
        apply_group_action(project, session, action);
    }
    if !session.scope.is_empty() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{CentralPanel, Context, Event, Frame, Modifiers, PointerButton, Pos2, RawInput};

    use super::*;

    /// Two tracks in a mixer `size` large, and a drag in it from one place to another (a click where
    /// they are one).
    fn after_drag(size: egui::Vec2, from: Pos2, to: Pos2) -> (Project, Session) {
        let (mut project, mut session, ctx) = (Project::empty(), Session::default(), Context::default());
        theme::apply(&ctx);
        project.tracks = vec![Track::new(Uid(101), "Lead", Color32::WHITE), Track::new(Uid(102), "Bass", Color32::WHITE)];
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let steps = [vec![], vec![Event::PointerMoved(from)], vec![button(from, true)], vec![Event::PointerMoved(to)], vec![button(to, false)], vec![]];
        for (i, events) in steps.into_iter().enumerate() {
            let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), time: Some(i as f64 * 0.05), events, ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| show(ui, &mut project, &mut session));
            });
        }
        (project, session)
    }

    #[test]
    fn a_tall_mixer_lays_its_strips_one_under_another() {
        let size = vec2(300.0, 900.0);
        let second = widgets::rows_height(5);
        let at = |x: f32, row: f32| pos2(x, second + (row + 0.5) * (theme::ROW_H - 1.0));
        let (_, session) = after_drag(size, at(60.0, 0.0), at(60.0, 0.0));
        assert_eq!(session.selection.track, Some(Uid(102)), "its name clicked");
        let (project, _) = after_drag(size, at(200.0, 1.0), at(100.0, 1.0));
        assert_eq!(project.tracks[0].volume.value, project.tracks[0].volume.default);
        assert!(project.tracks[1].volume.value < project.tracks[1].volume.default - 0.2, "its fader lies across it");
        let end = 2.0 * second + theme::ROW_H / 2.0;
        assert_eq!(after_drag(size, pos2(150.0, end), pos2(150.0, end)).0.returns().len(), 1, "the + is a row after them");
    }

    #[test]
    fn a_wide_mixer_adds_a_return_anywhere_down_the_column_after_the_tracks() {
        let size = vec2(900.0, 500.0);
        for y in [10.0, 250.0, 490.0] {
            let at = pos2(2.0 * STRIP_W + ADD_W / 2.0, y);
            assert_eq!(after_drag(size, at, at).0.returns().len(), 1);
        }
        let (_, session) = after_drag(size, pos2(150.0, 20.0), pos2(150.0, 20.0));
        assert_eq!(session.selection.track, Some(Uid(102)));
    }
}
