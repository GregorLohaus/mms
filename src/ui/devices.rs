use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Rect, Response, ScrollArea, Sense, Stroke, Ui, pos2, vec2};

use super::theme;
use super::widgets::{self, Handle, List, Pick, Table};
use crate::keymap;
use crate::model::{Branch, Device, DeviceBoard, DeviceKind, Outlet, Param, ParamTarget, Project, Track, Uid};
use crate::multiplayer::On;
use crate::plugin::{PluginHost, PluginInfo};
use crate::session::{Focus, Selection, Session};

fn kind_color(kind: DeviceKind) -> Color32 {
    match kind {
        DeviceKind::Instrument => Color32::from_rgb(222, 147, 95),
        DeviceKind::NoteFx => Color32::from_rgb(240, 198, 116),
        DeviceKind::AudioFx => Color32::from_rgb(129, 162, 190),
        DeviceKind::VideoFx => Color32::from_rgb(178, 148, 187),
    }
}

pub fn param_knob(
    ui: &mut Ui,
    track: &mut Track,
    target: ParamTarget,
    color: Color32,
    session: &mut Session,
) {
    let Some(name) = track.param(target).map(|p| p.name.clone()) else { return };
    param_knob_labeled(ui, track, target, color, session, &name);
}

pub fn param_knob_labeled(ui: &mut Ui, track: &mut Track, target: ParamTarget, color: Color32, session: &mut Session, label: &str) {
    // A drum machine pad's sound, edited on a stand-in track, has nothing to automate or modulate.
    if track.id == crate::model::drum_machine::STAND_IN {
        if let Some(param) = track.param_mut(target) {
            widgets::knob_labeled(ui, param, None, color, label, &[], true).on_hover_text(param.name.clone());
        }
        return;
    }
    param_control(ui, track, target, session, |ui, param, automated, mods, editable| widgets::knob_labeled(ui, param, automated, color, label, mods, editable));
}

/// An organ's drawbar for `target` in `rect`, `label` over it.
pub fn param_drawbar(ui: &mut Ui, rect: Rect, track: &mut Track, target: ParamTarget, color: Color32, session: &mut Session, label: &str) {
    param_control(ui, track, target, session, |ui, param, automated, mods, editable| widgets::drawbar(ui, rect, param, automated, color, label, mods, editable));
}

/// A knob for `target` as `draw` draws it, given where automation and modulators have the parameter,
/// how far each modulator moves it and whether it may be changed: with its menu, and what else goes
/// with every knob.
pub fn param_control(ui: &mut Ui, track: &mut Track, target: ParamTarget, session: &mut Session, draw: impl FnOnce(&mut Ui, &mut Param, Option<f32>, &[(f32, Color32)], bool) -> Response) {
    let automated = track.live_value(target, session.transport.playhead);
    let mods = super::modulators::ranges(track, target);
    let modulating = super::modulators::takes_over(ui, track, session);
    let on = On::Param(track.id, target);
    let Some(param) = track.param_mut(target) else { return };
    let mut response = draw(ui, param, automated, &mods, !modulating);
    session.people.place_whole(ui, on, response.rect, ui.clip_rect());
    if !modulating {
        response = response.on_hover_text(param.name.clone());
    }
    if super::modulators::interact(ui, &response, track, target, session, 180.0) {
        response.mark_changed();
    }
    param_menu(response, track, target, session);
}

/// Picks a device's sidechain from `sources` (see `Project::key_sources`).
pub(super) fn sidechain_picker(ui: &mut Ui, device: &mut Device, sources: &[Outlet]) {
    let names = device.sidechain.map(|key| sources.iter().map(|o| o.names_to(key)).find(|names| !names.is_empty()).unwrap_or_default());
    let text = names.as_ref().map_or("No sidechain".into(), |names| super::sources::short(names));
    let response = widgets::Dropdown::new(("sidechain", device.id)).show(ui, text, |ui| {
        widgets::menu_value(ui, &mut device.sidechain, None, "No sidechain");
        if let Some(key) = super::sources::rows(ui, sources, device.sidechain) {
            device.sidechain = Some(key);
        }
    });
    let from = names.map_or(String::new(), |names| format!("\nFrom {}", names.join(" › ")));
    response.on_hover_text(format!("Sidechain source, sent to the device's key input: what another track plays, or what comes out of one of its devices{from}"));
}

/// A keyed device's row for its sidechain in its editor; `end` adds what goes at the row's end (see
/// `at_end`).
pub(super) fn sidechain_row(table: &mut Table<'_>, track: &mut Track, device: Uid, sources: &[Outlet], end: impl FnOnce(&mut Ui)) {
    table.heading_with("Sidechain", |ui| {
        end(ui);
        if let Some(d) = track.devices.iter_mut().find(|d| d.id == device) {
            sidechain_picker(ui, d, sources);
        }
    });
}

/// The settings a plugin has that aren't parameters: its curves, texts and files. Whether one changed.
fn extras_editor(table: &mut Table<'_>, device: &mut Device) -> bool {
    let id = device.id;
    let mut changed = false;
    for (slot, extra) in device.extras.iter_mut().enumerate() {
        match extra.mode.as_str() {
            "curves" => {
                table.heading(&extra.label);
                changed |= super::curve_editor::show(table, extra, (id, slot));
            }
            "label" => {
                table.note(&extra.text);
            }
            "multi" => {
                table.heading(&extra.label);
                changed |= table.line(|ui| widgets::text_area(ui, &mut extra.text)).changed();
            }
            mode => {
                table.row(&extra.label.clone(), |ui| {
                    if matches!(mode, "file" | "folder") && widgets::at_end(ui, |ui| widgets::segment(ui, false, "…").on_hover_text("Browse").clicked()) {
                        let dialog = rfd::FileDialog::new();
                        let picked = if mode == "file" { dialog.pick_file() } else { dialog.pick_folder() };
                        if let Some(path) = picked {
                            crate::sandbox::keep(&path);
                            extra.text = path.display().to_string();
                            changed = true;
                        }
                    }
                    changed |= widgets::text_field(ui, &mut extra.text, "").changed();
                });
            }
        }
    }
    changed
}

pub(super) fn input_pickers(table: &mut Table<'_>, device: &mut Device, sources: &[(Uid, String)]) {
    let (id, own) = (device.id, device.takes_track());
    for (slot, input) in device.inputs.iter_mut().enumerate().filter(|(_, i)| !i.main) {
        let label = if input.mask && !input.label.to_lowercase().contains("mask") { format!("{} (mask)", input.label) } else { input.label.clone() };
        table.row(&label, |ui| {
            let none = if input.optional { "None" } else { "None (required)" };
            let choices = std::iter::once((None, none.to_string())).chain(sources.iter().map(|(t, n)| (Some(*t), n.clone())));
            widgets::Dropdown::new(("video_input", id, slot))
                .show_value(ui, &mut input.source, choices)
                .on_hover_text(if own && !input.mask {
                    "The picture of the chosen track, with its own effects, moves this one, as it lies on the canvas. Mute the track to use it only for that."
                } else if own {
                    "The picture of the chosen track, with its own effects, is the mask, as it lies on the canvas. Mute the track to use it only as one."
                } else if input.mask {
                    "The chosen track's picture drives this mask: its alpha, or its brightness when the picture has no transparency. Mute the track to use it only as a mask."
                } else {
                    "The chosen track's picture is fed into this input. Mute the track to use it only as an input."
                });
        });
    }
}

pub(super) fn duck_graph(table: &mut Table<'_>, track: &mut Track, device: Uid, color: Color32, live: Option<crate::audio::Probe>, height: f32) {
    use crate::model::duck;
    let (painter, response) = table.graph("Duck", height, Sense::click_and_drag());
    let rect = response.rect;
    let get = |track: &Track, i: usize| track.param(ParamTarget::Device { device, param: i }).map_or(0.0, |p| p.denormalize(p.value));
    let (amount, length, curve, down) = (get(track, duck::AMOUNT) / 100.0, get(track, duck::LENGTH) / 1000.0, get(track, duck::CURVE) / 100.0, crate::audio::dynamics::duck_down(get(track, duck::ATTACK) as f64 / 1000.0) as f32);
    let plot = rect.shrink2(vec2(6.0, 5.0));
    let span = down + length;
    let x = |t: f32| plot.left() + (t / span.max(1e-6)) * plot.width();
    let y = |g: f32| plot.top() + (1.0 - g) * plot.height();
    let mid = down + length * 0.5;
    let depth = pos2(x(down), y(1.0 - amount));
    let bend = pos2(x(mid), y(crate::audio::dynamics::duck_gain(mid as f64, down as f64, length as f64, curve as f64, amount as f64) as f32));
    painter.line_segment([pos2(plot.left(), y(1.0)), pos2(plot.right(), y(1.0))], Stroke::new(1.0_f32, theme::grid_beat()));
    let points: Vec<egui::Pos2> = (0..=64)
        .map(|i| {
            let t = i as f32 / 64.0 * span;
            pos2(x(t), y(crate::audio::dynamics::duck_gain(t as f64, down as f64, length as f64, curve as f64, amount as f64) as f32))
        })
        .collect();
    for pair in points.windows(2) {
        painter.add(egui::Shape::convex_polygon(vec![pos2(pair[0].x, plot.top()), pos2(pair[1].x, plot.top()), pair[1], pair[0]], color.gamma_multiply(0.15), Stroke::NONE));
    }
    painter.add(egui::Shape::line(points, Stroke::new(1.8_f32, color)));
    if let Some(p) = live {
        let gy = y(p.gain);
        painter.line_segment([pos2(plot.left(), gy), pos2(plot.right(), gy)], Stroke::new(1.0_f32, theme::text().gamma_multiply(0.7)));
        if p.gain < 0.98 {
            painter.circle_filled(pos2(plot.left() + 3.0, plot.bottom() - 3.0), 3.0, theme::arm());
        }
    }
    let held = widgets::handles(&painter, &response, &[Handle::new(duck::AMOUNT, "Amount", depth, color).anywhere(), Handle::new(duck::CURVE, "Curve", bend, color).bends().anywhere()]);
    if let Some((index, pos)) = held.dragged() {
        let level = ((plot.bottom() - pos.y) / plot.height()).clamp(0.0, 1.0);
        let value = if index == duck::AMOUNT {
            1.0 - level
        } else {
            let depth_at = (1.0 - level).clamp(0.01, amount.max(0.02) - 0.01) / amount.max(0.02);
            ((depth_at.max(0.01).ln() / 0.5f32.ln()).log2() / 3.0).clamp(-1.0, 1.0)
        };
        if let Some(p) = track.param_mut(ParamTarget::Device { device, param: index }) {
            p.value = p.normalize(value * 100.0);
        }
    }
    painter.text(rect.right_top() + vec2(-6.0, 4.0), Align2::RIGHT_TOP, format!("{:.0}% · {:.0} ms", amount * 100.0, length * 1000.0), FontId::proportional(9.5), theme::text_dim());
}

pub fn card_params(device: &Device) -> Vec<usize> {
    if device.plugin.is_none() && device.name == "Polysynth" {
        use crate::model::poly;
        return vec![poly::VOLUME, poly::CUTOFF, poly::RESONANCE, poly::FILTER_ENV, poly::ATTACK, poly::RELEASE];
    }
    if device.plugin.is_none() && device.name == "FM Synth" {
        use crate::model::fm;
        return vec![fm::VOLUME, fm::BRIGHTNESS, fm::UNISON, fm::DETUNE, fm::LFO_PITCH, fm::LFO_LEVEL];
    }
    if device.plugin.is_none() && device.name == "Sampler" {
        use crate::model::sampler;
        return vec![sampler::VOLUME, sampler::ATTACK, sampler::RELEASE, sampler::FILTER_ON, sampler::CUTOFF, sampler::RESONANCE];
    }
    if device.plugin.is_none() && device.name == "Kick Synth" {
        use crate::model::kick;
        return vec![kick::PITCH, kick::DECAY, kick::SWEEP, kick::CLICK_LEVEL, kick::DRIVE, kick::OUTPUT];
    }
    if device.plugin.is_none() && device.name == "Frequency Shifter" {
        use crate::model::frequency_shifter as f;
        return vec![f::MODE, f::SHIFT, f::SPREAD, f::LFO_RATE, f::LFO_DEPTH, f::FEEDBACK, f::TIME, f::MIX];
    }
    if device.plugin.is_none() && device.name == "Dynamic EQ" {
        use crate::model::dynamic_eq as d;
        let on = |b: &usize| device.params.get(d::band(*b, d::ON)).is_some_and(|p| p.value >= 0.5);
        return (0..d::BANDS).filter(on).flat_map(|b| [d::GAIN, d::RANGE, d::THRESHOLD].map(|f| d::band(b, f))).chain([d::OUTPUT]).collect();
    }
    if device.plugin.is_none() && device.name == "Chord" {
        use crate::model::chord;
        return vec![chord::CHORD, chord::SCALE, chord::INVERSION, chord::VOICING, chord::LEADING, chord::BASS];
    }
    if device.plugin.is_none() && device.name == "Note Echo" {
        use crate::model::note_echo as echo;
        let time = echo::TIMING.knobs(device.params[echo::SYNC].value >= 0.5).into_iter().map(|(param, _)| param);
        return time.chain([echo::REPEATS, echo::VELOCITY, echo::LENGTH, echo::TRANSPOSE]).collect();
    }
    if device.plugin.is_none() && device.name == "Vocoder" {
        use crate::model::vocoder;
        return vec![vocoder::CARRIER, vocoder::NOTE, vocoder::BANDS, vocoder::RELEASE, vocoder::FORMANT, vocoder::SIBILANCE, vocoder::FREEZE, vocoder::MIX];
    }
    if device.plugin.is_none() && device.name == "Freeze" {
        use crate::model::freeze;
        return vec![freeze::FREEZE, freeze::MODE, freeze::WHEN, freeze::FADE_IN, freeze::FADE_OUT, freeze::PITCH, freeze::LEVEL, freeze::MIX];
    }
    if device.plugin.is_none() && device.name == "Velocity" {
        use crate::model::velocity as v;
        if device.params[v::MODE].value >= 0.5 {
            return vec![v::VELOCITY, v::IN_LOW, v::IN_HIGH, v::KEY_TILT, v::RANDOM, v::AMOUNT];
        }
        return vec![v::DRIVE, v::COMPAND, v::OUT_LOW, v::OUT_HIGH, v::RANDOM, v::AMOUNT];
    }
    // A path's points are moved in the picture, or one at a time in the editor.
    let own = if device.is_mask() { crate::model::mask::POINT_BASE } else { device.params.len() };
    (0..own).filter(|p| in_use(device, *p)).collect()
}

/// Whether a parameter does anything in the device's state: a Band Split's crossovers above its
/// bands, or a layer device's levels and pans past its layers, do not.
fn in_use(device: &Device, param: usize) -> bool {
    use crate::model::{displace, layer, mask, split};
    match device.name.as_str() {
        _ if device.plugin.is_some() => true,
        "Band Split" => param == split::BANDS || param < split::crossover(device.bands() - 1),
        _ if device.is_layer() => param < layer::level(device.layers()),
        "Displace" => displace::in_use(device.choice(displace::SOURCE), device.choice(displace::FORM), param),
        "Mask" => mask::in_use(device.choice(mask::SHAPE), device.choice(mask::POINTS) + mask::LEAST, param),
        _ => true,
    }
}

fn param_menu(response: Response, track: &mut Track, target: ParamTarget, session: &mut Session) {
    let track_id = track.id;
    let response = if track.automated_value(target, 0.0).is_some() {
        response.on_hover_text("Automated")
    } else {
        response
    };
    let automatable = track.automatable(target);
    response.context_menu(|ui| {
        if automatable && crate::ui::widgets::menu_item(ui, "Show Automation").clicked() {
            let lane = track.ensure_lane(target);
            track.automation_open = true;
            session.open_lane(track_id, lane, Some(crate::ui::layout::View::Devices));
            ui.close();
        }
        if crate::ui::widgets::menu_item(ui, "Reset").clicked() {
            if let Some(p) = track.param_mut(target) {
                p.value = p.default;
            }
            ui.close();
        }
        if let ParamTarget::Send(to) = target
            && let Some(send) = track.send_mut(to)
            && crate::ui::widgets::menu_choice(ui, send.pre, "Before the Fader").clicked()
        {
            send.pre = !send.pre;
            ui.close();
        }
        for device in &mut track.devices {
            let name = device.name.clone();
            for (m, modulator) in device.modulators.iter_mut().enumerate() {
                if let Some(amount) = modulator.amount(target)
                    && crate::ui::widgets::menu_item(ui, format!("Unmap {name} Mod {} ({:+.0}%)", m + 1, amount * 100.0)).clicked()
                {
                    modulator.unmap(target);
                    session.action_label = Some("Unmap Modulator".into());
                    ui.close();
                }
            }
        }
    });
}

/// A row for a parameter of a device, on its card or in its editor: see `widgets::param_row`.
pub fn param_row(table: &mut Table<'_>, track: &mut Track, target: ParamTarget, accent: Color32, session: &mut Session) {
    let automated = track.live_value(target, session.transport.playhead);
    let mods = super::modulators::ranges(track, target);
    // While modulators are being mapped, clicks and drags map the parameter or set how far they move it.
    let modulating = super::modulators::takes_over(table.ui(), track, session);
    let Some(param) = track.param_mut(target) else { return };
    let response = widgets::param_row(table, param, automated, accent, &mods, !modulating);
    param_bar(table.ui(), response, track, target, session);
}

/// A parameter as a bar across a cell of `columns`, all its row and column say it is but for `name`.
pub(super) fn param_cell(ui: &mut Ui, track: &mut Track, target: ParamTarget, name: &str, accent: Color32, session: &mut Session) {
    let automated = track.live_value(target, session.transport.playhead);
    let mods = super::modulators::ranges(track, target);
    let modulating = super::modulators::takes_over(ui, track, session);
    let Some(param) = track.param_mut(target) else { return };
    let mut response = widgets::param_cell(ui, param, name, automated, accent, &mods, !modulating);
    if !modulating {
        response = response.on_hover_text(param.name.clone());
    }
    param_bar(ui, response, track, target, session);
}

/// What the bar of a parameter does besides setting it: who else is at it, its modulators and its menu.
fn param_bar(ui: &mut Ui, mut response: Response, track: &mut Track, target: ParamTarget, session: &mut Session) {
    let on = On::Param(track.id, target);
    session.people.place_whole(ui, on, response.rect, ui.clip_rect());
    if super::modulators::interact(ui, &response, track, target, session, response.rect.width()) {
        response.mark_changed();
    }
    param_menu(response, track, target, session);
}

/// The button that picks a Chroma Key's screen colour from the preview, and the colour: at the end of
/// their row.
fn key_picker(ui: &mut Ui, device: &Device, session: &mut Session) {
    let picking = session.key_pick == Some(device.id);
    if widgets::segment(ui, picking, "Pick").on_hover_text("Click the screen in the Preview to key its colour").clicked() {
        session.key_pick = if picking { None } else { Some(device.id) };
    }
    let [r, g, b] = device.key_color();
    widgets::caption_cell_of(ui, Color32::from_rgb(r, g, b), "Screen");
}

/// The button that puts a Mask's or a Transform's handles over the picture in the Preview.
fn placing_segment(ui: &mut Ui, device: Uid, session: &mut Session) {
    let on = session.placing == Some(device);
    if widgets::segment(ui, on, "Handles").on_hover_text("Move it by hand in the Preview").clicked() {
        session.placing = if on { None } else { Some(device) };
    }
}

/// The tracks whose pictures a device on `track` can take in.
pub(super) fn video_sources(project: &Project, track: Uid) -> Vec<(Uid, String)> {
    project.tracks.iter().filter(|t| t.id != track).map(|t| (t.id, t.name.clone())).collect()
}

/// Each OFX device has its own process; says when it is not loaded or has crashed.
fn ofx_status(table: &mut Table<'_>, id: Uid) {
    match crate::ofx::status(id) {
        crate::ofx::HostStatus::Crashed(why) => {
            table.warning(format!("The plugin {why}; its video passes through unchanged."));
            if table.button("Restart", true).on_hover_text("Start the plugin again from its saved settings").clicked() {
                crate::ofx::restart(id);
            }
        }
        crate::ofx::HostStatus::Unloaded => {
            table
                .note("Unloaded until its video is near the playhead")
                .on_hover_text("Each OFX plugin runs in a process of its own, started ahead of the playhead and stopped when idle or disabled");
        }
        _ => {}
    }
}

/// A device's parameters, as knobs or (a plugin's, and by a setting all) as a list of bars.
#[allow(clippy::too_many_arguments)]
fn controls(table: &mut Table<'_>, track: &mut Track, index: usize, accent: Color32, session: &mut Session, flow: Flow, bars: bool) {
    if bars {
        param_list(table, track, index, accent, session, flow);
        return;
    }
    let device = track.devices[index].id;
    let params = card_params(&track.devices[index]);
    flow.list(("device_knobs", device), f32::INFINITY).show(table, |table| {
        table.grid(params.len(), |ui, k| param_knob(ui, track, ParamTarget::Device { device, param: params[k] }, accent, session));
    });
}

/// A device's parameters as a scrollable list of bars, with a search field when there are many.
fn param_list(table: &mut Table<'_>, track: &mut Track, index: usize, accent: Color32, session: &mut Session, flow: Flow) {
    let id = track.devices[index].id;
    let (search_id, inactive_id) = (egui::Id::new(("plugin_search", id)), egui::Id::new(("plugin_inactive", id)));
    let (mut search, mut show_inactive) = table.ui().data(|d| (d.get_temp::<String>(search_id).unwrap_or_default(), d.get_temp::<bool>(inactive_id).unwrap_or(false)));
    let disabled = session.plugin_disabled.get(&id).cloned().unwrap_or_default();
    if track.devices[index].params.len() > SEARCH_FROM || !disabled.is_empty() {
        table.line(|ui| {
            let switch = |ui: &mut Ui| {
                let off = format!("{} parameters are switched off by the plugin in its current mode", disabled.len());
                widgets::segment(ui, show_inactive, "Inactive").on_hover_text(off).clicked()
            };
            if !disabled.is_empty() && widgets::at_end(ui, switch) {
                show_inactive = !show_inactive;
            }
            widgets::text_field(ui, &mut search, "Search parameters");
        });
    }
    table.ui().data_mut(|d| {
        d.insert_temp(search_id, search.clone());
        d.insert_temp(inactive_id, show_inactive);
    });
    let needle = search.to_lowercase();
    let rows: Vec<usize> = track.devices[index]
        .params
        .iter()
        .enumerate()
        .filter(|(_, p)| needle.is_empty() || p.name.to_lowercase().contains(&needle))
        .filter(|(_, p)| show_inactive || !disabled.contains(&p.id))
        .filter(|(i, _)| in_use(&track.devices[index], *i))
        .map(|(i, _)| i)
        .collect();
    flow.list(("plugin_params", id), LIST_MAX_H).rows(table, rows.len(), |table, row| {
        let param = rows[row];
        let off = disabled.contains(&track.devices[index].params[param].id);
        table.part(|table| {
            if off {
                table.ui().disable();
            }
            param_row(table, track, ParamTarget::Device { device: id, param }, accent, session);
        });
    });
}

const CARD_MIN_H: f32 = 176.0;
const SLOT_W: f32 = 18.0;
/// The tallest a plugin's list of parameters gets down a tall panel before it scrolls.
const LIST_MAX_H: f32 = 360.0;
/// A knob's cell, less the line it shares with the next.
const KNOB_W: f32 = widgets::KNOB_CELL.x - 1.0;
const KNOB_H: f32 = widgets::KNOB_CELL.y - 1.0;
/// A card's two rows above its parameters: its name, and its kind with its buttons.
const HEAD_H: f32 = theme::ROW_H * 2.0 - 1.0;
const TRACK_W: f32 = 150.0;
/// The most knobs side by side on a card; more scroll. And the fewest, for its heading's room.
const KNOB_COLS: usize = 5;
const MIN_COLS: usize = 3;
/// A card with a list of bars, as a plugin's.
const LIST_W: f32 = 280.0;
/// Parameter lists longer than this get a search field.
const SEARCH_FROM: usize = 8;

#[derive(Clone, Copy)]
struct DeviceDrag(usize);

/// A place in a chain: the parallel chain on a device's output, or the track's own (`None`), and
/// how many of its devices are before it.
type Slot = (Option<Branch>, usize);

enum Action {
    Remove(Uid),
    /// The device at a place in `devices`, to a slot.
    Move(usize, Slot),
    Add(&'static str, Slot),
    AddPlugin(PluginInfo, Slot),
    Editor(Uid, bool),
    Reload(Uid),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Item {
    Track,
    Gap(Slot),
    Device(usize),
    /// A multi-output device's outputs, each unfolding the parallel chain on it.
    Outputs(usize),
    /// The start of an unfolded parallel chain.
    Branch(Branch),
    /// Where the parallel chains on a device's outputs are mixed, ahead of the track's chain.
    Mix(usize),
}

/// The card marking where parallel chains are mixed.
const MIX_W: f32 = 96.0;
/// How far either side of the line between two cards adding or dropping a device there reaches,
/// and while a device is dragged.
const SEAM: f32 = 4.0;
const SEAM_DRAGGING: f32 = 14.0;

/// The card listing a device's outputs.
const OUTPUTS_W: f32 = 128.0;
/// The card heading an unfolded parallel chain.
const BRANCH_W: f32 = 104.0;

use crate::model::{fits, ChainKind};

fn insert_menu(ui: &mut Ui, kinds: &[DeviceKind], chain: ChainKind, slot: Slot, session: &mut Session, action: &mut Option<Action>) {
    let mut any = false;
    for kind in DeviceKind::ALL {
        if !fits(kinds, chain, slot.1, kind, None) {
            continue;
        }
        let builtins = Device::catalog(kind);
        let plugins: Vec<&PluginInfo> = session.plugin_list.iter().filter(|p| p.kind() == kind).collect();
        if builtins.is_empty() && plugins.is_empty() {
            continue;
        }
        any = true;
        widgets::submenu(ui, kind.label(), |ui| {
            // A parallel chain can't hold a device with chains of its own.
            let nests = |name: &str| slot.0.is_some() && Device::create(name, Uid(0)).is_some_and(|d| d.output_capacity() > 0);
            for name in builtins.iter().filter(|n| !nests(n)) {
                if crate::ui::widgets::menu_item(ui, *name).clicked() {
                    *action = Some(Action::Add(name, slot));
                    ui.close();
                }
            }
            if !plugins.is_empty() {
                for info in plugins {
                    let text = format!("{}  ·  {}  ·  {}", info.name, info.vendor, info.format.label());
                    if crate::ui::widgets::menu_item(ui, text).clicked() {
                        *action = Some(Action::AddPlugin(info.clone(), slot));
                        ui.close();
                    }
                }
            }
        });
    }
    if !any {
        widgets::caption(ui, "Nothing fits here");
    }
    ui.separator();
    let rescan = if session.scanning_plugins { "Scanning plugins…" } else { "Rescan Plugins" };
    if ui.add_enabled_ui(!session.scanning_plugins, |ui| widgets::menu_item(ui, rescan)).inner.clicked() {
        session.rescan_plugins = true;
        ui.close();
    }
}

/// A card's width: its own, and its modulators' column when it has any; folded, a strip's.
fn card_width(device: &Device, card_h: f32, bars: bool) -> f32 {
    if device.folded {
        return widgets::FOLDED_W;
    }
    let column = match () {
        _ if device.modulators.is_empty() => 0.0,
        _ if device.modulators_folded => widgets::FOLDED_W,
        _ => super::modulators::COLUMN_W,
    };
    own_width(device, card_h, bars) + column
}

fn own_width(device: &Device, card_h: f32, bars: bool) -> f32 {
    if device.plugin.is_none() && device.takes_key() {
        // Room for the sidechain's picker beside its other buttons.
        return 350.0;
    }
    if device.plugin.is_some() || bars {
        return LIST_W;
    }
    let rows = ((card_h - HEAD_H) / KNOB_H).floor().max(1.0) as usize;
    // At least `MIN_COLS` across, so its heading's buttons fit beside its kind.
    let cols = card_params(device).len().div_ceil(rows).clamp(MIN_COLS, KNOB_COLS);
    cols as f32 * KNOB_W + 1.0
}

/// How the cards are laid out: across a wide panel in one row, each its whole height, scrolling
/// sideways; down a tall one in one column, each its whole width, scrolling down.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Flow {
    Across,
    Down,
}

impl Flow {
    fn of(size: egui::Vec2) -> Flow {
        if size.y > size.x { Flow::Down } else { Flow::Across }
    }

    /// A list on a card: across, it fills the card; down, it is as tall as its rows, up to `most`,
    /// past which it scrolls.
    fn list(self, id_salt: impl std::hash::Hash, most: f32) -> List {
        match self {
            Flow::Across => List::new(id_salt),
            Flow::Down => List::new(id_salt).up_to(most),
        }
    }
}

/// The cards in chain order, each with its width across: a device with its outputs, the chains
/// unfolded on them (`open`) and where they are mixed, one after another; a folded device alone,
/// with none of those. A chain's + is at its end.
/// `bars`: built-in devices list their parameters as bars rather than knobs.
fn items(track: &Track, open: &std::collections::BTreeSet<Branch>, card_h: f32, bars: bool) -> Vec<(Item, f32)> {
    let devices = &track.devices;
    let mut out = vec![(Item::Track, TRACK_W)];
    let main = track.chain(None);
    for &i in &main {
        out.push((Item::Device(i), card_width(&devices[i], card_h, bars)));
        if devices[i].folded {
            continue;
        }
        let listed: Vec<usize> = track.listed_outputs(i).into_iter().map(|o| o.0).collect();
        if listed.is_empty() {
            continue;
        }
        out.push((Item::Outputs(i), OUTPUTS_W));
        let unfolded: Vec<Branch> = open.iter().copied().filter(|b| b.source == devices[i].id && listed.contains(&b.output)).collect();
        for &branch in &unfolded {
            out.push((Item::Branch(branch), BRANCH_W));
            let chain = track.chain(Some(branch));
            for &j in &chain {
                out.push((Item::Device(j), card_width(&devices[j], card_h, bars)));
            }
            out.push((Item::Gap((Some(branch), chain.len())), SLOT_W));
        }
        if !unfolded.is_empty() {
            out.push((Item::Mix(i), MIX_W));
        }
    }
    out.push((Item::Gap((None, main.len())), SLOT_W));
    out
}

/// Where each card goes from `origin`, sharing its line with the next: across, each `size.y` tall at
/// its width; down, each `size.x` wide and as tall as `height` says (a + a row's height).
fn place(list: &[(Item, f32)], flow: Flow, origin: egui::Pos2, size: egui::Vec2, height: &dyn Fn(Item) -> f32) -> Vec<(Item, Rect)> {
    let mut at = origin;
    list.iter()
        .map(|&(item, w)| {
            let rect = match flow {
                Flow::Across => Rect::from_min_size(at, vec2(w, size.y)),
                Flow::Down => Rect::from_min_size(at, vec2(size.x, if matches!(item, Item::Gap(_)) { theme::ROW_H } else { height(item) })),
            };
            match flow {
                Flow::Across => at.x += rect.width() - 1.0,
                Flow::Down => at.y += rect.height() - 1.0,
            }
            (item, rect)
        })
        .collect()
}

/// A card's height down a tall panel before it has been measured.
fn first_height(item: Item) -> f32 {
    match item {
        Item::Track => HEAD_H + KNOB_H + 1.0,
        Item::Mix(_) => theme::ROW_H * 2.0,
        Item::Branch(_) => theme::ROW_H * 3.0,
        Item::Outputs(_) => theme::ROW_H * 4.0,
        _ => CARD_MIN_H,
    }
}

/// A + drawn as two strokes, so it sits exactly on `center`.
fn plus(painter: &egui::Painter, center: egui::Pos2, half: f32, width: f32, color: Color32) {
    painter.line_segment([center - vec2(half, 0.0), center + vec2(half, 0.0)], Stroke::new(width, color));
    painter.line_segment([center - vec2(0.0, half), center + vec2(0.0, half)], Stroke::new(width, color));
}

/// The rows of the `item`'s card called `name`, edge to edge, sharing their lines with each other and
/// the card's. Gives where they end: down a tall panel they may run past the card, which is then made
/// as tall as they are.
fn card(ui: &mut Ui, rect: Rect, flow: Flow, item: Item, name: &str, add: impl FnOnce(&mut Table<'_>)) -> f32 {
    let room = match flow {
        Flow::Across => rect,
        Flow::Down => Rect::from_min_size(rect.min, vec2(rect.width(), 1e5)),
    };
    let around = ui.clip_rect();
    ui.set_clip_rect(rect.intersect(around));
    let bottom = widgets::table_in(ui, item, room, |table| {
        table.name(name);
        add(table);
        table.ui().min_rect().bottom()
    });
    ui.set_clip_rect(around);
    bottom
}

/// A place a device can be added or dropped (`slot`), by `response`: a device dragged onto it that
/// fits there moves there; otherwise a click opens the menu of what fits, at `menu_at`. Says how to
/// show it: not at all while a device that can't go there is dragged, else whether the pointer is
/// on it.
#[allow(clippy::too_many_arguments)]
fn insert_point(ui: &Ui, track: &Track, slot: Slot, response: &Response, dragging: Option<usize>, menu_at: egui::Pos2, session: &mut Session, action: &mut Option<Action>) -> Option<bool> {
    let (chain, at) = slot;
    let places = track.chain(chain);
    let kinds: Vec<DeviceKind> = places.iter().map(|i| track.devices[*i].kind).collect();
    let hot = response.contains_pointer();
    match dragging {
        Some(from) => {
            // Dropping a device just before or after itself moves nothing.
            let own = places.iter().position(|i| *i == from);
            let still = own.is_some_and(|p| p == at || p + 1 == at);
            let valid = from < track.devices.len() && !still && fits(&kinds, track.chain_kind(chain), at, track.devices[from].kind, own) && (chain.is_none() || track.devices[from].output_capacity() == 0);
            if !valid {
                return None;
            }
            if widgets::released::<DeviceDrag>(response).is_some() {
                *action = Some(Action::Move(from, slot));
            }
        }
        None => {
            if hot {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            let hint = match (track.chain_kind(chain), places.get(at).map(|i| track.devices[*i].kind)) {
                (ChainKind::Instruments, _) => "Add an instrument or audio effect to this layer",
                (ChainKind::Effects, _) if chain.is_none() => "Add an audio effect for what is sent here",
                (ChainKind::Effects, _) => "Add an audio effect to this output's chain",
                (_, Some(DeviceKind::Instrument)) => "Add a note effect or instrument here",
                (_, None) => "Add a device at the end",
                _ => "Insert a device here",
            };
            let response = response.clone().on_hover_text(hint);
            // Beside the pointer, not under it: a menu opening with its first item (a submenu) under
            // the pointer opens that submenu at once, and the click that opened them counts as a
            // click outside it, shutting both again.
            egui::Popup::menu(&response)
                .open_memory(response.clicked().then_some(egui::SetOpenCommand::Bool(true)))
                .at_position(menu_at)
                .show(|ui| insert_menu(ui, &kinds, track.chain_kind(chain), slot, session, action));
        }
    }
    Some(hot)
}

pub fn show(ui: &mut Ui, project: &mut Project, session: &mut Session, plugins: &mut PluginHost) {
    let Some(track_id) = session.selection.track else {
        widgets::empty_panel(ui, "Select a track to see its device chain");
        return;
    };
    let mut action = None;
    let sources = video_sources(project, track_id);
    let keys = project.key_sources(track_id);
    let (time, beats_per_bar) = (super::axis::SongTime::of(project), project.beats_per_bar);
    // Escape leaves mapping modulators first, and only then lets the devices go.
    let leaves_mapping = session.mapping.is_some() && ui.input(|i| i.key_pressed(egui::Key::Escape));
    if leaves_mapping {
        session.mapping = None;
    }
    {
        let Some(track) = project.track_mut(track_id) else { return };
        let area = ui.available_rect_before_wrap();
        let bars = crate::config::settings().device_params == crate::config::DeviceParams::Bars;
        let flow = Flow::of(area.size());
        // Across, the scroll bar floats over the cards: they take the panel's whole height, and a
        // line more, so their last line is the one under them (the shortcuts' bar's). Down, each
        // is as tall as it last measured.
        let size = vec2(area.width(), area.height() + 1.0);
        let heights_id = egui::Id::new(("device_heights", track_id));
        let known: std::collections::HashMap<Item, f32> = ui.data(|d| d.get_temp(heights_id)).unwrap_or_default();
        let height = |item: Item| match item {
            // A folded device is its name's row.
            Item::Device(i) if track.devices[i].folded => theme::ROW_H,
            _ => known.get(&item).copied().unwrap_or_else(|| first_height(item)),
        };
        let cards = place(&items(track, &session.open_outputs, size.y, bars), flow, pos2(0.0, 0.0), size, &height);
        let content = cards.iter().fold(Rect::NOTHING, |r, c| r.union(c.1));
        let mut measured = std::collections::HashMap::new();
        let dragging = egui::DragAndDrop::payload::<DeviceDrag>(ui.ctx()).map(|p| p.0);
        if let Some(device) = dragging.and_then(|i| track.devices.get(i)) {
            widgets::drag_label(ui.ctx(), &device.name, kind_color(device.kind));
        }
        ScrollArea::new([flow == Flow::Across, flow == Flow::Down]).auto_shrink([false, false]).show(ui, |ui| {
            let (frame, _) = ui.allocate_exact_size(vec2(content.width().max(ui.available_width()), content.height()), Sense::hover());
            // The lines between devices, each the place to add one there, taken once every card is
            // in place so they come before the cards' own controls along their edges.
            let mut seams: Vec<(Rect, Slot)> = Vec::new();
            {
                for &(item, rect) in &cards {
                    let rect = rect.translate(frame.min.to_vec2());
                    let branch = match item {
                        Item::Branch(b) | Item::Gap((Some(b), _)) => Some(b),
                        Item::Device(i) => track.devices[i].branch,
                        _ => None,
                    };
                    if let Item::Device(i) = item {
                        let chain = track.devices[i].branch;
                        let at = track.chain(chain).iter().position(|j| *j == i).unwrap_or(0);
                        seams.push((rect, (chain, at)));
                    }
                    // Each card's content, where it ends: down a tall panel, the card is as tall as that.
                    let bottom = match item {
                        Item::Track => {
                            let name = track.name.clone();
                            Some(widgets::card(ui, item, rect, &name, track.color, Pick::No, |ui| card(ui, rect, flow, item, &name, |table| {
                                table.line(|ui| widgets::title_cell(ui, &track.name, true));
                                table.heading("Track");
                                let targets = [ParamTarget::Volume, ParamTarget::Pan];
                                table.grid(targets.len(), |ui, k| param_knob(ui, track, targets[k], theme::accent(), session));
                                if !track.sends.is_empty() {
                                    table.heading("Sends");
                                    let sends: Vec<Uid> = track.sends.iter().map(|s| s.to).collect();
                                    flow.list(("sends", track.id), f32::INFINITY).show(table, |table| super::sends::rows(table, track, &sends, session));
                                }
                            })).0)
                        }
                        Item::Gap(slot) => {
                            let response = ui.interact(rect, ui.id().with(("device_slot", track_id, slot.0, slot.1)), Sense::click());
                            widgets::name_area(&response, "Place for a device");
                            widgets::outline(ui.painter(), rect);
                            if let Some(hot) = insert_point(ui, track, slot, &response, dragging, rect.center() + vec2(10.0, 10.0), session, &mut action) {
                                let color = match (dragging.is_some(), hot) {
                                    (true, true) => theme::accent(),
                                    (true, false) => theme::accent().gamma_multiply(0.6),
                                    (false, true) => Color32::WHITE,
                                    (false, false) => Color32::from_white_alpha(120),
                                };
                                plus(ui.painter(), rect.center(), 4.5, 1.5, color);
                            }
                            None
                        }
                        Item::Outputs(index) => {
                            let id = track.devices[index].id;
                            let accent = kind_color(track.devices[index].kind);
                            let word = track.devices[index].output_word();
                            let adds = if track.devices[index].chain_kind() == ChainKind::Instruments { "an instrument" } else { "effects" };
                            let name = format!("{word}s of {}", track.devices[index].name);
                            Some(widgets::card(ui, item, rect, &name, accent, Pick::No, |ui| card(ui, rect, flow, item, &name, |table| {
                                table.title_with(&format!("{word}s"), "", |ui| {
                                    let open = session.open_outputs.iter().any(|b| b.source == id);
                                    if open && widgets::segment(ui, false, "Fold").on_hover_text("Fold the chain shown").clicked() {
                                        session.open_outputs.retain(|b| b.source != id);
                                    }
                                });
                                let listed = track.listed_outputs(index);
                                flow.list(("outputs", id), f32::INFINITY).show(table, |table| {
                                    for (output, name, on) in listed {
                                        let name = if on { name } else { format!("{name} (off)") };
                                        let branch = Branch { source: id, output };
                                        let open = session.open_outputs.contains(&branch);
                                        let count = track.chain(Some(branch)).len();
                                        let label = format!("{} {name}", output + 1);
                                        let detail = if count > 0 { count.to_string() } else { String::new() };
                                        let response = widgets::ListRow::new(&label).selected(open).accent(accent).dim(count == 0).detail(detail).show(table);
                                        let word = word.to_lowercase();
                                        let tip = match (open, count) {
                                            (true, _) => format!("Fold this {word}'s chain"),
                                            (false, 0) => format!("Show this {word}'s chain, to add {adds} to it"),
                                            (false, n) => format!("Show this {word}'s chain of {n}"),
                                        };
                                        if response.on_hover_text(tip).clicked() {
                                            if open {
                                                session.open_outputs.remove(&branch);
                                            } else {
                                                session.show_output(branch);
                                            }
                                        }
                                    }
                                });
                            })).0)
                        }
                        Item::Mix(index) => {
                            let name = format!("Mix of {}", track.devices[index].name);
                            Some(widgets::card(ui, item, rect, &name, kind_color(track.devices[index].kind), Pick::No, |ui| card(ui, rect, flow, item, &name, |table| {
                                table.heading("Mix");
                                table.note("The outputs, mixed, go on through the track's chain");
                            })).0)
                        }
                        Item::Branch(branch) => {
                            let source = track.devices.iter().find(|d| d.id == branch.source);
                            let accent = source.map_or(theme::accent(), |d| kind_color(d.kind));
                            let word = source.map_or("Output", Device::output_word);
                            let instruments = source.is_some_and(|d| d.chain_kind() == ChainKind::Instruments);
                            let name = track.devices.iter().position(|d| d.id == branch.source).and_then(|i| track.listed_outputs(i).into_iter().find(|o| o.0 == branch.output)).map_or(String::new(), |o| o.1);
                            Some(widgets::card(ui, item, rect, &name, accent, Pick::No, |ui| card(ui, rect, flow, item, &name, |table| {
                                table.title_with(&format!("{word} {}", branch.output + 1), "", |ui| {
                                    if widgets::segment(ui, false, "Fold").on_hover_text("Fold this output's chain; its effects keep playing").clicked() {
                                        session.open_outputs.remove(&branch);
                                    }
                                });
                                table.line(|ui| widgets::title_cell(ui, &name, true));
                                table.note(match (instruments, track.chain(Some(branch)).len()) {
                                    (true, 0) => "No instrument yet: + adds one".to_string(),
                                    (false, 0) => "No effects yet: + adds one".to_string(),
                                    (true, 1) => "1 device, then mixed".to_string(),
                                    (true, n) => format!("{n} devices, then mixed"),
                                    (false, 1) => "1 effect, then mixed".to_string(),
                                    (false, n) => format!("{n} effects, then mixed"),
                                });
                            })).0)
                        }
                        Item::Device(index) => {
                            let (id, kind, name, format) = {
                                let d = &track.devices[index];
                                (d.id, d.kind, d.name.clone(), d.plugin.as_ref().map(|p| p.format))
                            };
                            let accent = kind_color(kind);
                            session.people.place_whole(ui, On::Device(id), rect, ui.clip_rect());
                            let top = if dragging == Some(index) { theme::select() } else { accent };
                            let picked = Pick::By(session.selection.devices.contains(&id));
                            let adds = keymap::active(ui, keymap::Action::AddToSelection);
                            // Its title clicked, or Shift-clicked a folded device's name, which a
                            // click unfolds: they take the clicks the card would.
                            let mut named = false;
                            let (bottom, clicked) = widgets::card(ui, item, rect, &name, top, picked, |ui| {
                            let folded = track.devices[index].folded;
                            if folded && flow == Flow::Across {
                                // A strip: its arrow, its switch and its name, which unfolds it or drags it.
                                let mut enabled = track.devices[index].enabled;
                                let (arrow, label) = widgets::folded_strip(ui, ("folded_device", id), rect, &name, !enabled, |ui| {
                                    if widgets::fill_segment_in(ui, enabled, "I", accent).on_hover_text("Enable").clicked() {
                                        enabled = !enabled;
                                    }
                                });
                                track.devices[index].enabled = enabled;
                                label.dnd_set_drag_payload(DeviceDrag(index));
                                let label = label.on_hover_cursor(CursorIcon::Grab).on_hover_text("Click to expand, Shift-click to pick; drag to reorder");
                                if label.clicked() && adds {
                                    named = true;
                                } else if arrow.clicked() || label.clicked() {
                                    track.devices[index].folded = false;
                                }
                                None
                            } else {
                                let rect = if track.devices[index].modulators.is_empty() || folded {
                                    rect
                                } else if track.devices[index].modulators_folded {
                                    // Folded to a strip along the card's end, on the card's own lines.
                                    let column = Rect::from_min_max(pos2(rect.right() - widgets::FOLDED_W, rect.top()), rect.max);
                                    let count = track.devices[index].modulators.len();
                                    let (arrow, label) = widgets::folded_strip(ui, ("folded_modulators", id), column, &format!("Modulators · {count}"), false, |_| {});
                                    if arrow.clicked() || label.on_hover_text("Expand the modulators").clicked() {
                                        track.devices[index].modulators_folded = false;
                                    }
                                    Rect::from_min_max(rect.min, pos2(column.left() + 1.0, rect.bottom()))
                                } else {
                                    // On the card's own lines, as its rows are.
                                    let column = Rect::from_min_max(pos2(rect.right() - super::modulators::COLUMN_W, rect.top()), rect.max);
                                    super::modulators::column(ui, column, track, index, session, &time, beats_per_bar);
                                    // A point over the column, so the card's edge and the column's are one line.
                                    Rect::from_min_max(rect.min, pos2(column.left() + 1.0, rect.bottom()))
                                };
                                Some(card(ui, rect, flow, item, &name, |table| {
                                    table.line(|ui| {
                                        if widgets::fold_cell(ui, folded).clicked() {
                                            track.devices[index].folded = !folded;
                                        }
                                        let enabled = track.devices[index].enabled;
                                        if widgets::segment_in(ui, enabled, "I", accent).on_hover_text("Enable").clicked() {
                                            track.devices[index].enabled = !enabled;
                                        }
                                        widgets::at_end(ui, |ui| {
                                            if widgets::segment(ui, false, "×").on_hover_text("Remove").clicked() {
                                                action = Some(Action::Remove(id));
                                            }
                                            if track.devices[index].modulators.is_empty()
                                                && widgets::segment(ui, false, "+ Mod").on_hover_text("Add a modulator: a shape repeating in time with the song that moves parameters").clicked()
                                            {
                                                super::modulators::add(track, index, session, beats_per_bar);
                                            }
                                        });
                                        named |= widgets::title_handle(ui, &name, enabled, DeviceDrag(index)).on_hover_text("Click to pick, Shift-click to pick more; drag to reorder").clicked();
                                    });
                                    if folded {
                                        return;
                                    }
                                    super::multiplayer::stand_in_rows(table, track, &track.devices[index], session);
                                    if let Some(format) = format {
                                        table.title_with(&format!("{} · {}", format.label(), kind.label()), "", |ui| {
                                            let open = plugins.editor_open(id);
                                            if plugins.has_editor(id) && widgets::segment(ui, open, "Editor").clicked() {
                                                action = Some(Action::Editor(id, !open));
                                            }
                                            if let Some(plugin) = track.devices[index].plugin.as_ref().filter(|p| cfg!(unix) && p.format != crate::model::PluginFormat::Ofx) {
                                                if track.own_process {
                                                    ui.add_enabled_ui(false, |ui| widgets::segment(ui, true, "Track's process"))
                                                        .response
                                                        .on_disabled_hover_text("This track runs its plugins in a process of their own (Inspector → Plugins)");
                                                } else {
                                                    let own = crate::plugin::isolated(plugin);
                                                    if widgets::segment(ui, own, "Own process")
                                                        .on_hover_text(format!("Run every {} in a process of its own: if it crashes, only it stops", track.devices[index].name))
                                                        .clicked()
                                                    {
                                                        crate::plugin::set_isolated(plugin, !own);
                                                    }
                                                }
                                            }
                                        });
                                        if track.devices[index].takes_key() {
                                            sidechain_row(table, track, id, &keys, |_| {});
                                        }
                                        if kind == DeviceKind::VideoFx {
                                            if track.devices[index].generator() {
                                                table.note("Generator: draws its own picture where the track has no clip");
                                            }
                                            input_pickers(table, &mut track.devices[index], &sources);
                                            if extras_editor(table, &mut track.devices[index]) {
                                                session.action_label = Some("Edit Plugin Setting".into());
                                            }
                                        }
                                        let installed = track.devices[index]
                                            .plugin
                                            .as_ref()
                                            .is_some_and(crate::plugin::installed);
                                        if !installed && !session.scanning_plugins {
                                            super::multiplayer::missing_rows(table, track, &track.devices[index], session);
                                        } else if let Some(error) = plugins.errors.get(&id) {
                                            table.warning(error);
                                            if plugins.crashed(id) && table.button("Reload", true).on_hover_text("Start it again, in the state it was last saved in").clicked() {
                                                action = Some(Action::Reload(id));
                                            }
                                        } else if format == crate::model::PluginFormat::Ofx && track.devices[index].enabled {
                                            ofx_status(table, id);
                                        } else if plugins.latency(id) > 0 {
                                            // The plugin's output arrives late; other tracks are delayed by the same amount so everything stays in time.
                                            table.note(format!("Latency {} samples, compensated", plugins.latency(id)));
                                        }
                                        param_list(table, track, index, accent, session, flow);
                                        return;
                                    }
                                    let keyed = track.devices[index].takes_key();
                                    table.title_with(kind.label(), "", |ui| {
                                        if name == "Scope" && widgets::segment(ui, false, "Show").on_hover_text("Show the Scope panel").clicked() {
                                            session.show_view(crate::ui::layout::View::Scope);
                                        }
                                        if name == "Chroma Key" {
                                            key_picker(ui, &track.devices[index], session);
                                        }
                                        if track.devices[index].is_placed() {
                                            placing_segment(ui, id, session);
                                        }
                                        if super::synth_editor::has_editor(&track.devices[index]) {
                                            let open = session.synth_editors.contains(&id);
                                            let tip = if keyed { "Live view of the sidechain and the result" } else { "Open the editor window" };
                                            if widgets::segment(ui, open, "Editor").on_hover_text(tip).clicked() {
                                                if open {
                                                    session.synth_editors.remove(&id);
                                                } else {
                                                    session.synth_editors.insert(id);
                                                }
                                            }
                                        }
                                        if keyed {
                                            sidechain_picker(ui, &mut track.devices[index], &keys);
                                        }
                                        super::presets::menu(ui, track, id, session);
                                    });
                                    if name == "Scope" {
                                        table.note("Draws what it hears in the Scope panel, and passes it on as it came");
                                        return;
                                    }
                                    if name == "Ducker" {
                                        let live = session.probes.get(&id).and_then(|h| h.back().copied()).filter(|_| session.hearing(id));
                                        duck_graph(table, track, id, accent, live, 48.0);
                                    }
                                    if track.devices[index].takes_track() {
                                        input_pickers(table, &mut track.devices[index], &sources);
                                    }
                                    controls(table, track, index, accent, session, flow, bars);
                                }))
                            }
                            });
                            if named || clicked.is_some_and(|c| c.clicked()) {
                                session.selection.select_device(track, id, adds);
                            }
                            bottom
                        }
                    };
                    if flow == Flow::Down
                        && let Some(bottom) = bottom
                    {
                        // Folded, a device is its name's row; open, at least two rows, and as tall as its
                        // modulators' column when that is open.
                        let (mods, least) = match item {
                            Item::Device(i) => {
                                let device = &track.devices[i];
                                match (device.folded, device.modulators_folded) {
                                    (true, _) => (0.0, theme::ROW_H),
                                    (false, true) => (0.0, theme::ROW_H * 2.0),
                                    (false, false) => (super::modulators::natural_height(device.modulators.len()), theme::ROW_H * 2.0),
                                }
                            }
                            _ => (0.0, theme::ROW_H * 2.0),
                        };
                        // Its last row's line is its own: the card ends on it.
                        measured.insert(item, (bottom - rect.top()).max(mods).max(least).ceil());
                    }
                    // A parallel chain's cards are underlined in the colour of the device it follows,
                    // over each card's last line so it runs unbroken from one to the next.
                    if let Some(source) = branch.and_then(|b| track.devices.iter().find(|d| d.id == b.source)) {
                        let y = rect.bottom() - 1.5;
                        ui.painter().line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], Stroke::new(2.0_f32, kind_color(source.kind)));
                    }
                }
            }
            // Across, the line before each card; down, the line above it.
            for (card, slot) in seams {
                let reach = if dragging.is_some() { SEAM_DRAGGING } else { SEAM };
                let (zone, menu_at) = match flow {
                    Flow::Across => (Rect::from_x_y_ranges(card.left() - reach..=card.left() + reach, card.y_range()), pos2(card.left() + 10.0, card.center().y + 10.0)),
                    Flow::Down => (Rect::from_x_y_ranges(card.x_range(), card.top() - reach..=card.top() + reach), pos2(card.center().x + 10.0, card.top() + 10.0)),
                };
                let response = ui.interact(zone, ui.id().with(("device_seam", track_id, slot.0, slot.1)), Sense::click());
                widgets::name_area(&response, "Place for a device");
                let Some(hot) = insert_point(ui, track, slot, &response, dragging, menu_at, session, &mut action) else { continue };
                // The line between the cards marks the place: under the pointer, and while a device
                // is dragged, every place it can go.
                if hot || dragging.is_some() {
                    let color = if hot { theme::accent() } else { theme::accent().gamma_multiply(0.45) };
                    let center = match flow {
                        Flow::Across => {
                            let x = card.left() + 0.5;
                            ui.painter().vline(x, card.y_range(), Stroke::new(2.0_f32, color));
                            pos2(x, card.center().y)
                        }
                        Flow::Down => {
                            let y = card.top() + 0.5;
                            ui.painter().hline(card.x_range(), y, Stroke::new(2.0_f32, color));
                            pos2(card.center().x, y)
                        }
                    };
                    if hot {
                        ui.painter().circle_filled(center, 8.0, color);
                        plus(ui.painter(), center, 4.0, 1.6, theme::panel_dark());
                    }
                }
            }
        });
        // Down a tall panel the cards take the heights they measured, from the next frame on.
        if flow == Flow::Down {
            if measured.iter().any(|(item, h)| known.get(item).is_none_or(|k| (k - h).abs() > 0.5)) {
                ui.ctx().request_repaint();
            }
            ui.data_mut(|d| d.insert_temp(heights_id, measured));
        }
    }
    match action {
        Some(Action::Remove(id)) => {
            if let Some(t) = project.track_mut(track_id) {
                t.remove_device(id);
            }
            session.selection.prune(project);
        }
        Some(Action::Move(from, (chain, at))) => {
            if let Some(t) = project.track_mut(track_id)
                && from < t.devices.len()
            {
                t.move_to_chain(from, chain, at);
                session.action_label = Some("Move Device".into());
            }
        }
        Some(Action::AddPlugin(info, slot)) => {
            let id = project.new_id();
            match plugins.create_device(id, &info) {
                Ok(device) => {
                    if let Some(t) = project.track_mut(track_id) {
                        t.insert_in_chain(device, slot.0, slot.1);
                    }
                }
                Err(e) => session.plugin_error = Some(format!("Could not load {}: {e}", info.name)),
            }
        }
        Some(Action::Reload(id)) => plugins.reload(id),
        Some(Action::Editor(id, open)) => {
            if open {
                let title = project
                    .track(track_id)
                    .and_then(|t| t.devices.iter().find(|d| d.id == id).map(|d| format!("{} — {}", d.name, t.name)))
                    .unwrap_or_default();
                if let Err(e) = plugins.open_editor(id, &title) {
                    session.plugin_error = Some(e);
                }
            } else {
                plugins.close_editor(id);
            }
        }
        Some(Action::Add(name, slot)) => {
            let id = project.new_id();
            if let (Some(device), Some(t)) = (Device::create(name, id), project.track_mut(track_id)) {
                if device.is_placed() {
                    session.placing = Some(id);
                }
                t.insert_in_chain(device, slot.0, slot.1);
            }
        }
        None => {}
    }
    if session.focus == Focus::Devices && !ui.ctx().wants_keyboard_input() {
        shortcuts(ui, project, session, plugins, track_id, !leaves_mapping);
    }
}

/// The device panel's keys, on the devices picked on the track `track` it shows.
fn shortcuts(ui: &Ui, project: &mut Project, session: &mut Session, plugins: &mut PluginHost, track: Uid, escape: bool) {
    let pressed = |action| ui.input_mut(|i| keymap::pressed(i, action));
    let now = std::time::Instant::now();
    let cut = pressed(keymap::Action::DeviceCut);
    if cut || pressed(keymap::Action::DeviceCopy) {
        match copy(project, track, &session.selection, plugins) {
            Some(board) => {
                session.status = Some((format!("{} {}", if cut { "Cut" } else { "Copied" }, board.describe()), now));
                session.device_clipboard = Some(board);
                if cut {
                    let n = remove_picked(project, session, track);
                    session.action_label = Some(counted("Cut", n));
                }
            }
            None => session.status = Some(("Click a device to pick it, Shift-click to pick more".into(), now)),
        }
    }
    if pressed(keymap::Action::DevicePaste) {
        let after = project.track(track).and_then(|t| session.selection.devices_on(t).last().map(|d| d.id));
        if let Err(e) = paste(project, session, track, after) {
            session.status = Some((e.into(), now));
        }
    }
    if pressed(keymap::Action::DeviceDelete) {
        let n = remove_picked(project, session, track);
        if n > 0 {
            session.action_label = Some(counted("Remove", n));
        }
    }
    if pressed(keymap::Action::DeviceSelectAll)
        && let Some(t) = project.track(track)
    {
        session.selection.devices = t.devices.iter().map(|d| d.id).collect();
    }
    if escape && pressed(keymap::Action::DeviceDeselect) {
        session.selection.devices.clear();
    }
}

/// "Paste Device", "Paste 3 Devices".
pub fn counted(verb: &str, n: usize) -> String {
    if n == 1 { format!("{verb} Device") } else { format!("{verb} {n} Devices") }
}

/// Copies the devices picked on the track `track`, each plugin in the state it is in now, with
/// what goes along with each (see `Track::copy_devices`).
pub fn copy(project: &Project, track: Uid, selection: &Selection, plugins: &mut PluginHost) -> Option<DeviceBoard> {
    let mut board = project.track(track)?.copy_devices(&selection.devices)?;
    for device in &mut board.devices {
        if let (Some(plugin), Some(state)) = (device.plugin.as_mut(), plugins.state(device.id)) {
            plugin.state = Some(state.into());
        }
    }
    Some(board)
}

/// Pastes the devices last copied onto the track `track` (after `after`, see
/// `Project::paste_devices`) as a step of the history, and picks the copies.
pub fn paste(project: &mut Project, session: &mut Session, track: Uid, after: Option<Uid>) -> Result<Vec<Uid>, &'static str> {
    let board = session.device_clipboard.clone().ok_or("No devices copied: pick some and copy them first")?;
    let made = project.paste_devices(track, &board, after);
    let t = project.track(track).ok_or("No such track")?;
    // The parallel chain they went into shows.
    for branch in t.devices.iter().filter(|d| made.contains(&d.id)).filter_map(|d| d.branch) {
        session.show_output(branch);
    }
    session.selection.devices = made.iter().copied().collect();
    session.action_label = Some(counted("Paste", made.len()));
    Ok(made)
}

/// Removes the devices picked on the track `track`, with their parallel chains; says how many.
pub fn remove_picked(project: &mut Project, session: &mut Session, track: Uid) -> usize {
    let Some(t) = project.track_mut(track) else { return 0 };
    let ids: Vec<Uid> = session.selection.devices_on(t).iter().map(|d| d.id).collect();
    for id in &ids {
        t.remove_device(*id);
    }
    session.selection.prune(project);
    ids.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kit() -> (Track, std::collections::BTreeSet<Branch>, Branch) {
        let mut track = Track::new(Uid(1), "Kit", Color32::WHITE);
        for (i, name) in ["Arpeggiator", "Drum Machine", "EQ", "Compressor"].into_iter().enumerate() {
            track.devices.push(Device::create(name, Uid(i as u64 + 2)).unwrap());
        }
        let branch = Branch { source: Uid(3), output: 0 };
        track.devices[2].branch = Some(branch);
        (track, std::collections::BTreeSet::from([branch]), branch)
    }

    #[test]
    fn cards_follow_the_chain_each_chain_ending_in_its_plus() {
        let (track, open, branch) = kit();
        let order: Vec<Item> = items(&track, &open, CARD_MIN_H, true).into_iter().map(|i| i.0).collect();
        // The Drum Machine with its outputs, the chain shown on one and where they are mixed, then on.
        assert_eq!(
            order,
            vec![Item::Track, Item::Device(0), Item::Device(1), Item::Outputs(1), Item::Branch(branch), Item::Device(2), Item::Gap((Some(branch), 1)), Item::Mix(1), Item::Device(3), Item::Gap((None, 3))]
        );
    }

    #[test]
    fn a_folded_device_takes_its_outputs_and_their_chains_with_it() {
        let (mut track, open, _) = kit();
        track.devices[1].folded = true;
        let list = items(&track, &open, CARD_MIN_H, true);
        let order: Vec<Item> = list.iter().map(|i| i.0).collect();
        assert_eq!(order, vec![Item::Track, Item::Device(0), Item::Device(1), Item::Device(3), Item::Gap((None, 3))]);
        assert_eq!(list[2].1, widgets::FOLDED_W, "only its strip is left");
    }

    #[test]
    fn across_cards_are_the_panels_height_down_its_width() {
        let (track, open, _) = kit();
        let list = items(&track, &open, CARD_MIN_H, true);
        let size = vec2(900.0, 300.0);
        let across = place(&list, Flow::Across, pos2(0.0, 0.0), size, &|_| 0.0);
        assert!(across.iter().all(|c| c.1.height() == size.y), "every card the panel's height");
        assert!(across.windows(2).all(|w| w[1].1.left() == w[0].1.right() - 1.0), "side by side, sharing a line");
        let down = place(&list, Flow::Down, pos2(0.0, 0.0), size, &|item| if item == Item::Track { 80.0 } else { 150.0 });
        assert!(down.iter().all(|c| c.1.width() == size.x), "every card the panel's width");
        assert!(down.windows(2).all(|w| w[1].1.top() == w[0].1.bottom() - 1.0), "one under another, sharing a line");
        assert_eq!(down[0].1.height(), 80.0, "as tall as it measured");
        assert!(down.iter().filter(|c| matches!(c.0, Item::Gap(_))).all(|c| c.1.height() == theme::ROW_H), "a chain's + a row");
        assert_eq!(Flow::of(vec2(900.0, 300.0)), Flow::Across);
        assert_eq!(Flow::of(vec2(300.0, 900.0)), Flow::Down);
    }

    #[test]
    fn a_folded_device_is_a_strip_and_folded_modulators_one_beside_it() {
        let mut device = Device::create("Reverb", Uid(1)).unwrap();
        let open = card_width(&device, CARD_MIN_H, true);
        device.folded = true;
        assert_eq!(card_width(&device, CARD_MIN_H, true), widgets::FOLDED_W, "folded, a strip");
        device.folded = false;
        device.modulators.push(crate::model::Modulator::new(4.0));
        assert_eq!(card_width(&device, CARD_MIN_H, true), open + super::super::modulators::COLUMN_W, "its modulators' column beside it");
        device.modulators_folded = true;
        assert_eq!(card_width(&device, CARD_MIN_H, true), open + widgets::FOLDED_W, "folded, a strip beside it");
    }

    #[test]
    fn slots_only_accept_kinds_that_keep_the_chain_order() {
        let chain: Vec<DeviceKind> = ["Arpeggiator", "Polysynth", "EQ", "Transform"].iter().enumerate().map(|(i, n)| Device::create(n, Uid(i as u64 + 1)).unwrap().kind).collect();
        let fits = |slot, kind, skip| fits(&chain, ChainKind::Track, slot, kind, skip);
        assert!(fits(0, DeviceKind::NoteFx, None));
        assert!(!fits(0, DeviceKind::AudioFx, None));
        assert!(fits(2, DeviceKind::AudioFx, None));
        assert!(fits(2, DeviceKind::Instrument, None));
        assert!(!fits(2, DeviceKind::NoteFx, None));
        assert!(fits(4, DeviceKind::VideoFx, None));
        assert!(!fits(4, DeviceKind::AudioFx, None));
        assert!(fits(4, DeviceKind::AudioFx, Some(3)));
        assert!(!fits(0, DeviceKind::AudioFx, Some(2)));
        assert!(super::fits(&[], ChainKind::Effects, 0, DeviceKind::AudioFx, None) && !super::fits(&[], ChainKind::Effects, 0, DeviceKind::Instrument, None), "a parallel chain takes audio effects");
        assert!(super::fits(&[], ChainKind::Instruments, 0, DeviceKind::Instrument, None) && !super::fits(&[DeviceKind::Instrument], ChainKind::Instruments, 0, DeviceKind::NoteFx, None), "an instrument layer's chain takes instruments and audio effects");
    }
}
