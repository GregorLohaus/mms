//! A device's modulators, in a column at its card's end: each a cycle drawn with automation's
//! points, a length to repeat at, and a Map button; or instead of a cycle a sound it follows, with
//! what it hears of it; or on an instrument that plays each note apart, a note's pressure, timbre or
//! pitch. While one maps, clicking a parameter of the
//! track maps or unmaps it; Alt-dragging a parameter sets how far and which way a modulator moves it.

use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Rect, Sense, Stroke, Ui, pos2, vec2};

use super::axis::{SongTime, TimeAxis};
use super::widgets::{self, Table};
use super::theme;
use crate::audio::heard::Heard;
use crate::keymap::{self, Action};
use crate::model::{Device, Follow, MAP_AMOUNT, ModSource, Modulator, Param, Outlet, ParamTarget, Track, Uid, follow, mod_length_label, mod_lengths};
use crate::session::{Session, Snap};

/// The column's width, beside the card's own.
pub const COLUMN_W: f32 = 232.0;
const EDIT_H: f32 = 60.0;
/// An Audio modulator's settings, as they follow one another from the sound to how far it is, by row.
const FOLLOW_ROWS: [&[usize]; 5] = [&[follow::LOW, follow::HIGH], &[follow::BY, follow::GAIN], &[follow::THRESHOLD, follow::RANGE], &[follow::ATTACK, follow::HOLD], &[follow::RELEASE, follow::SMOOTH]];
/// How much of what an Audio modulator heard its picture shows, in seconds, and the quietest of it, in dB.
const HEARD_SECS: f64 = 3.0;
const HEARD_FLOOR: f32 = -80.0;

/// What a device's modulators are shown by: the song's time, the sounds one of its track can follow
/// (see `Project::ear_sources`) and what was heard of them.
pub struct Around<'a> {
    pub time: &'a SongTime,
    pub beats_per_bar: u32,
    pub sounds: &'a [Outlet],
    pub heard: &'a Heard,
}

/// Each modulator's colour, by its place on its device.
pub fn color(index: usize) -> Color32 {
    const COLORS: [Color32; 6] = [
        Color32::from_rgb(94, 196, 182),
        Color32::from_rgb(233, 120, 160),
        Color32::from_rgb(146, 200, 92),
        Color32::from_rgb(240, 170, 80),
        Color32::from_rgb(120, 150, 240),
        Color32::from_rgb(200, 130, 230),
    ];
    COLORS[index % COLORS.len()]
}

/// How far each modulator moves `target`, in its colour.
pub fn ranges(track: &Track, target: ParamTarget) -> Vec<(f32, Color32)> {
    track
        .devices
        .iter()
        .flat_map(|d| d.modulators.iter().enumerate())
        .filter_map(|(i, m)| Some((m.amount(target)?, color(i))))
        .collect()
}

/// The modulator mapping parameters, when it is on this track: its device's place and its own.
fn mapping(track: &Track, session: &Session) -> Option<(usize, usize)> {
    let (device, m) = session.mapping?;
    let d = track.devices.iter().position(|d| d.id == device)?;
    (m < track.devices[d].modulators.len()).then_some((d, m))
}

/// Whether clicks and drags on the track's parameters go to modulation rather than their values.
pub fn takes_over(ui: &Ui, track: &Track, session: &Session) -> bool {
    mapping(track, session).is_some() || keymap::active(ui, Action::Modulate)
}

/// The modulator an Alt-drag on `target` sets: the one used last if it moves it, else the last
/// one that does, else the one used last (which the drag maps).
fn amount_owner(track: &Track, target: ParamTarget, session: &Session) -> Option<(usize, usize)> {
    let focused = session.modulator.and_then(|(device, m)| {
        let d = track.devices.iter().position(|d| d.id == device)?;
        (m < track.devices[d].modulators.len()).then_some((d, m))
    });
    let moves = |(d, m): (usize, usize)| track.devices[d].modulators[m].amount(target).is_some();
    let mapped = track
        .devices
        .iter()
        .enumerate()
        .flat_map(|(d, dev)| (0..dev.modulators.len()).map(move |m| (d, m)))
        .rfind(|&dm| moves(dm));
    focused.filter(|&dm| moves(dm)).or(mapped).or(focused)
}

/// Map clicks and Alt-drags on a parameter's control. `pixels` is how far a drag goes for the
/// whole range. Says whether anything changed.
pub fn interact(ui: &Ui, response: &egui::Response, track: &mut Track, target: ParamTarget, session: &mut Session, pixels: f32) -> bool {
    if !track.automatable(target) {
        return false;
    }
    if let Some((d, m)) = mapping(track, session) {
        let mapped = track.devices[d].modulators[m].amount(target).is_some();
        let painter = ui.painter();
        let tint = color(m);
        if mapped {
            painter.rect_filled(response.rect, 0.0, tint.gamma_multiply(0.18));
        }
        painter.rect_stroke(response.rect, 0.0, Stroke::new(if response.hovered() { 2.0_f32 } else { 1.0 }, tint), egui::StrokeKind::Inside);
        if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if response.clicked() {
            let modulator = &mut track.devices[d].modulators[m];
            if mapped {
                modulator.unmap(target);
                session.action_label = Some("Unmap Modulator".into());
            } else {
                modulator.set_amount(target, MAP_AMOUNT);
                session.action_label = Some("Map Modulator".into());
            }
            return true;
        }
        return false;
    }
    if !keymap::active(ui, Action::Modulate) {
        return false;
    }
    let Some((d, m)) = amount_owner(track, target, session) else { return false };
    let device = track.devices[d].id;
    let amount = track.devices[d].modulators[m].amount(target);
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
        let text = format!("Mod {} · {}", m + 1, amount.map_or("not mapped".into(), |a| format!("{:+.0}%", a * 100.0)));
        let at = response.rect.right_top() + vec2(4.0, 0.0);
        ui.ctx()
            .layer_painter(egui::LayerId::new(egui::Order::Tooltip, response.id.with("mod_amount")))
            .text(at, Align2::LEFT_TOP, text, FontId::proportional(10.5), color(m));
    }
    if response.dragged() {
        let delta = response.drag_delta();
        let fine = if keymap::active(ui, Action::Fine) { 0.1 } else { 1.0 };
        let next = (amount.unwrap_or(0.0) + (delta.x - delta.y) * fine / pixels).clamp(-1.0, 1.0);
        if Some(next) != amount {
            track.devices[d].modulators[m].set_amount(target, next);
            session.modulator = Some((device, m));
            session.action_label = Some("Modulation Amount".into());
            return true;
        }
    }
    false
}

/// How tall the column of `modulators` is: its heading, and each one's title, the line of what moves
/// it and its picture, with an Audio one's settings, sharing their lines.
pub fn natural_height(modulators: &[Modulator]) -> f32 {
    let rows = |m: &Modulator| if m.source == ModSource::Audio { 3 + FOLLOW_ROWS.len() } else { 2 };
    modulators.iter().fold(theme::ROW_H, |h, m| h + rows(m) as f32 * (theme::ROW_H - 1.0) + EDIT_H - 1.0)
}

/// The modulators of the track's device at `index`, in `rect`. Says whether any changed.
pub fn column(ui: &mut Ui, rect: Rect, track: &mut Track, index: usize, session: &mut Session, around: &Around) -> bool {
    let device = track.devices[index].id;
    let mut changed = false;
    let mut remove = None;
    widgets::table_in(ui, ("modulators", device), rect, |table| {
        table.name(&format!("Modulators of {}", track.devices[index].name));
        table.title_with("Modulators", &track.devices[index].modulators.len().to_string(), |ui| {
            if widgets::segment(ui, false, "+").on_hover_text("Add a modulator").clicked() {
                add(track, index, session, around.beats_per_bar);
                changed = true;
            }
        });
        widgets::List::new("modulators").show(table, |table| {
            for m in 0..track.devices[index].modulators.len() {
                table.part(|table| changed |= modulator(table, track, index, m, &mut remove, session, around));
            }
        });
    });
    if let Some(m) = remove {
        track.devices[index].modulators.remove(m);
        for slot in [&mut session.mapping, &mut session.modulator] {
            *slot = match *slot {
                Some((d, i)) if d == device && i == m => None,
                Some((d, i)) if d == device && i > m => Some((d, i - 1)),
                other => other,
            };
        }
        session.action_label = Some("Remove Modulator".into());
        changed = true;
    }
    changed
}

/// The device's modulator `m`: its name with Map, what moves it, and its cycle. Says whether it
/// changed; its × has it removed.
fn modulator(table: &mut Table<'_>, track: &mut Track, index: usize, m: usize, remove: &mut Option<usize>, session: &mut Session, around: &Around) -> bool {
    let beats_per_bar = around.beats_per_bar;
    let mut changed = false;
    let tint = color(m);
    let device = track.devices[index].id;
    let note_by_note = track.devices[index].takes_expression();
    let mapping = session.mapping == Some((device, m));
    let Modulator { length, source, ref targets, .. } = track.devices[index].modulators[m];
    let map = if targets.is_empty() { "Map".to_string() } else { format!("Map · {}", targets.len()) };
    // Named in its colour, which marks the parameters it moves.
    table.title_in(&format!("Mod {}", m + 1), "", tint, |ui| {
        if widgets::segment(ui, false, "×").on_hover_text("Remove the modulator").clicked() {
            *remove = Some(m);
        }
        if widgets::segment_in(ui, mapping, map, tint)
            .on_hover_text("Click parameters of the track to map or unmap them; Alt-drag a parameter to set how far it moves")
            .clicked()
        {
            session.mapping = if mapping { None } else { Some((device, m)) };
            session.modulator = Some((device, m));
        }
    });
    // What moves it, and for a cycle how long it is, for a sound which.
    let cells = if matches!(source, ModSource::Cycle | ModSource::Audio) { 2 } else { 1 };
    table.line(|ui| {
        widgets::columns(ui, cells, |ui, k| {
            if k == 0 {
                let mut picked = source;
                if widgets::Dropdown::new(("mod_source", device, m))
                    .show_value(ui, &mut picked, ModSource::ALL.map(|s| (s, s.label())))
                    .on_hover_text("What moves it: its cycle, how loud a sound is, or the notes' pressure, timbre or pitch bend (MPE)")
                    .changed()
                {
                    track.devices[index].modulators[m].source = picked;
                    session.modulator = Some((device, m));
                    session.action_label = Some("Modulator Source".into());
                    changed = true;
                }
            } else if source == ModSource::Audio {
                let (none, hint) = if track.devices[index].draws_sound() {
                    ("What it draws", "The sound it follows: the one this device draws, or what a track plays, muted or not, or what comes out of any one device")
                } else {
                    ("Own track", "The sound it follows: what reaches this device, or on a track's picture or notes what its devices play; what another track plays, muted or not; or what comes out of any one device")
                };
                let from = &mut track.devices[index].modulators[m].follow.from;
                if super::sources::picker(ui, ("mod_sound", device, m), from, none, hint, around.sounds).changed() {
                    session.modulator = Some((device, m));
                    session.action_label = Some("Followed Sound".into());
                    changed = true;
                }
            } else {
                widgets::Dropdown::new(("mod_length", device, m))
                    .show(ui, mod_length_label(length, beats_per_bar), |ui| {
                        let mut beats = length;
                        if widgets::division_menu(ui, &mut beats, &mod_lengths(beats_per_bar), true) {
                            track.devices[index].modulators[m].set_length(beats);
                            session.modulator = Some((device, m));
                            session.action_label = Some("Modulator Length".into());
                            changed = true;
                        }
                    })
                    .on_hover_text("How long a cycle is; it repeats from the song's start");
            }
        });
    });
    let (what, how) = match source {
        ModSource::Cycle => {
            let (painter, graph) = table.graph("Cycle", EDIT_H, Sense::hover());
            return changed | cycle_editor(table.ui(), &painter, graph.rect, &mut track.devices[index].modulators[m], (device, m), session, around.time);
        }
        ModSource::Audio => return changed | follow_editor(table, &mut track.devices[index].modulators[m], (device, m), session, around.heard),
        ModSource::Pressure => ("pressure", "from none to its whole amount"),
        ModSource::Timbre => ("timbre (slide)", "either way from its middle"),
        ModSource::Pitch => ("pitch bend", "its whole amount an octave up or down"),
    };
    let what = if note_by_note {
        format!("Each note's {what} moves what this maps {how}: this device's own for that note alone, the rest by the latest note's")
    } else {
        format!("The latest note's {what} on the track moves what this maps, {how}")
    };
    let (painter, graph) = table.graph(source.label(), EDIT_H, Sense::hover());
    widgets::placeholder(&painter, graph.rect, &what);
    changed
}

/// What an Audio modulator follows of its sound and how, with a picture of what it heard lately: how
/// loud that was, between which levels it moves, and where that put it.
fn follow_editor(table: &mut Table<'_>, modulator: &mut Modulator, (device, m): (Uid, usize), session: &mut Session, heard: &Heard) -> bool {
    let tint = color(m);
    let id = modulator.id;
    let follow = &mut modulator.follow;
    let before = follow.params.clone();
    table.line(|ui| {
        let band = follow.band();
        widgets::columns(ui, follow::BANDS.len(), |ui, k| {
            let (name, low, high) = follow::BANDS[k];
            let tip = format!("Hear {low:.0} to {high:.0} Hz of it; Low Cut and High Cut set limits of its own");
            if widgets::fill_segment_in(ui, band == Some(k), name, tint).on_hover_text(tip).clicked() {
                follow.set_band(k);
            }
        });
    });
    follow_graph(table, follow, (device, id), tint, heard);
    for row in FOLLOW_ROWS {
        table.line(|ui| {
            widgets::columns(ui, row.len(), |ui, k| {
                let param = &mut follow.params[row[k]];
                let name = param.name.clone();
                let cell = widgets::param_cell(ui, param, &name, None, tint, &[], true);
                if row[k] == follow::BY {
                    cell.on_hover_text("Level has it as far as the sound is loud; Hits has each hit in the sound send it there and let it go");
                }
            });
        });
    }
    let Some(changed) = before.iter().zip(&follow.params).find(|(a, b)| a.value != b.value) else { return false };
    session.modulator = Some((device, m));
    session.action_label = Some(format!("Modulator {}", changed.1.name));
    true
}

/// The picture of what an Audio modulator heard over the last seconds, with a handle for its
/// threshold and one for where it is all the way.
fn follow_graph(table: &mut Table<'_>, follow: &mut Follow, (device, id): (Uid, u32), tint: Color32, heard: &Heard) {
    let (painter, graph) = table.graph("Heard", EDIT_H, Sense::click_and_drag());
    let rect = graph.rect;
    let y = |db: f32| rect.bottom() - (1.0 - db / HEARD_FLOOR).clamp(0.0, 1.0) * rect.height();
    let (threshold, range) = (follow.value(follow::THRESHOLD), follow.value(follow::RANGE));
    let top = (threshold + range).min(0.0);
    painter.rect_filled(Rect::from_min_max(pos2(rect.left(), y(top)), pos2(rect.right(), y(threshold))), 0.0, tint.gamma_multiply(0.12));
    for db in [threshold, top] {
        painter.hline(rect.x_range(), y(db), Stroke::new(1.0_f32, tint.gamma_multiply(0.5)));
    }
    let trace = heard.trace(device, id, HEARD_SECS, rect.width() as usize / 2 + 1);
    if trace.iter().all(Option::is_none) {
        widgets::placeholder(&painter, rect, "Play the song to see what it hears");
    }
    let x = |i: usize| rect.left() + i as f32 / (trace.len() - 1).max(1) as f32 * rect.width();
    // How loud it was, from the foot up, and where that put it over it, as a line from none to all.
    for (i, t) in trace.iter().enumerate() {
        if let Some((level, _)) = t {
            painter.vline(x(i), egui::Rangef::new(y(*level), rect.bottom()), Stroke::new(2.0_f32, theme::text_dim().gamma_multiply(0.35)));
        }
    }
    for part in trace.iter().enumerate().collect::<Vec<_>>().split(|(_, t)| t.is_none()) {
        let line = part.iter().filter_map(|(i, t)| t.map(|(_, value)| pos2(x(*i), rect.bottom() - 2.0 - value * (rect.height() - 4.0)))).collect();
        painter.add(egui::Shape::line(line, Stroke::new(1.5_f32, tint)));
    }
    // Whole at the edges too.
    let dot = |part: f32, db: f32| pos2(rect.left() + rect.width() * part, y(db).clamp(rect.top() + 6.0, rect.bottom() - 6.0));
    let handles = [widgets::Handle::new(follow::THRESHOLD, "Threshold", dot(1.0 / 3.0, threshold), tint), widgets::Handle::new(follow::RANGE, "Range", dot(2.0 / 3.0, top), tint)];
    if let Some((sets, to)) = widgets::handles(&painter, &graph, &handles).dragged() {
        let db = (1.0 - (rect.bottom() - to.y) / rect.height()) * HEARD_FLOOR;
        follow.set(sets, if sets == follow::THRESHOLD { db } else { db - threshold });
    }
}

/// Folds the device's modulators away, or shows them again. Folded they map nothing: what says that
/// one is mapping, and stops it, is gone with them.
pub fn fold(device: &mut Device, folded: bool, session: &mut Session) {
    device.modulators_folded = folded;
    if folded {
        stop_mapping(device, session);
    }
}

/// Folds the device to its name, its modulators with it, or opens it again.
pub fn fold_device(device: &mut Device, folded: bool, session: &mut Session) {
    device.folded = folded;
    if folded {
        stop_mapping(device, session);
    }
}

fn stop_mapping(device: &Device, session: &mut Session) {
    session.mapping = session.mapping.filter(|m| m.0 != device.id);
}

/// Adds a modulator a bar long to the track's device at `index`, and starts it mapping.
pub fn add(track: &mut Track, index: usize, session: &mut Session, beats_per_bar: u32) {
    let device = &mut track.devices[index];
    let m = device.add_modulator(Modulator::new(beats_per_bar as f64));
    device.modulators_folded = false;
    session.mapping = Some((device.id, m));
    session.modulator = Some((device.id, m));
    session.action_label = Some("Add Modulator".into());
}

/// One cycle of a modulator, edited as automation is, with where the song is in it.
fn cycle_editor(ui: &mut Ui, painter: &egui::Painter, rect: Rect, modulator: &mut Modulator, (device, m): (Uid, usize), session: &mut Session, time: &SongTime) -> bool {
    let length = modulator.length;
    // Edge to edge: the cycle's start and end are the cell's own lines.
    let mut axis = TimeAxis::at(rect.left(), 0.0, (rect.width() / length as f32).max(1e-3));
    // The cycle repeats from the song's start, its points written on the song's grid.
    axis.swing(time.swing.clone());
    // A grid finer than the cycle, so a short one still takes a shape.
    let snap = match session.grid.snap(axis.px_per_beat) {
        Snap::Off => Snap::Off,
        Snap::Grid(grid) => Snap::Grid(grid.min(length / 8.0)),
    };
    // Its middle line halfway up.
    let shape = Param::new("Modulation", 0.0, 100.0, 50.0, "%");
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    child.set_clip_rect(painter.clip_rect());
    let id = egui::Id::new(("modulator", device, m));
    let response = super::automation::lane_editor(&mut child, rect, id, &mut modulator.points, &shape, &axis, snap, color(m), &time.bars, true, true);
    for p in &mut modulator.points {
        p.beat = p.beat.clamp(0.0, length);
    }
    if response.is_pointer_button_down_on() {
        session.modulator = Some((device, m));
    }
    // Modulators are read where the playhead is written.
    let playhead = time.swing.written(session.transport.playhead);
    let x = axis.x_written(modulator.phase(playhead) * length);
    painter.vline(x, rect.y_range(), Stroke::new(1.0_f32, theme::playhead()));
    let y = rect.bottom() - 4.0 - modulator.value_at(playhead) * (rect.height() - 8.0);
    painter.circle_filled(pos2(x, y), 3.0, theme::playhead());
    if response.changed() {
        session.action_label = Some("Edit Modulator".into());
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Device, Project};

    #[test]
    fn a_column_is_as_tall_as_its_rows() {
        let (time, mut session) = (SongTime::of(&Project::empty()), Session::default());
        let heard = Heard::default();
        let around = Around { time: &time, beats_per_bar: 4, sounds: &[], heard: &heard };
        for sources in [&[ModSource::Cycle][..], &[ModSource::Audio], &[ModSource::Pressure, ModSource::Cycle, ModSource::Audio, ModSource::Pitch]] {
            let mut track = Track::new(Uid(1), "Lead", Color32::WHITE);
            track.devices.push(Device::create("Polysynth", Uid(2)).unwrap());
            track.devices[0].modulators.clear();
            for source in sources {
                let m = track.devices[0].add_modulator(Modulator::new(4.0));
                track.devices[0].modulators[m].source = *source;
            }
            let mut height = 0.0;
            let ctx = egui::Context::default();
            theme::apply(&ctx);
            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                    ui.set_width(COLUMN_W);
                    height = widgets::table(ui, |table| {
                        table.heading("Modulators");
                        for m in 0..sources.len() {
                            table.part(|table| modulator(table, &mut track, 0, m, &mut None, &mut session, &around));
                        }
                        table.ui().min_rect().height()
                    });
                });
            });
            assert_eq!(height, natural_height(&track.devices[0].modulators));
        }
    }

    #[test]
    fn folded_modulators_map_nothing() {
        let mut session = Session::default();
        let mut track = Track::new(Uid(1), "Lead", Color32::WHITE);
        track.devices = vec![Device::create("Reverb", Uid(2)).unwrap(), Device::create("Delay", Uid(3)).unwrap()];
        for way in [fold, fold_device] {
            add(&mut track, 0, &mut session, 4);
            way(&mut track.devices[1], true, &mut session);
            assert!(mapping(&track, &session).is_some(), "another device's fold is nothing to it");
            way(&mut track.devices[0], true, &mut session);
            assert!(mapping(&track, &session).is_none(), "nothing says any more that it maps, so it doesn't");
            way(&mut track.devices[0], false, &mut session);
            assert!(mapping(&track, &session).is_none(), "nor by itself once it shows again");
        }
    }
}
