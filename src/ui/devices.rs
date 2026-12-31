use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Rect, Response, ScrollArea, Sense, Stroke, Ui, pos2, vec2};

use super::device_list::{self, Choice, Offer};
use super::theme;
use super::widgets::{self, Handle, List, Pick, Table};
use crate::audio::heard::Heard;
use crate::keymap;
use super::automation::Span;
use crate::model::{AutomationPoint, Branch, Device, DeviceBoard, DeviceKind, KeySources, Param, ParamTarget, Project, Track, Uid};
use crate::multiplayer::On;
use crate::plugin::Plugins;
use crate::session::{Arriving, Focus, Goes, Selection, Session};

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
pub(super) fn sidechain_picker(ui: &mut Ui, device: &mut Device, sources: &KeySources) {
    let hint = "Sidechain source, sent to the device's key input: what another track plays or what comes out of one of its devices, or what comes before this one on its own track";
    super::sources::picker(ui, ("sidechain", device.id), &mut device.sidechain, "No sidechain", hint, sources.of(device.id));
}

/// A keyed device's row for its sidechain in its editor; `end` adds what goes at the row's end (see
/// `at_end`).
pub(super) fn sidechain_row(table: &mut Table<'_>, track: &mut Track, device: Uid, sources: &KeySources, end: impl FnOnce(&mut Ui)) {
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
                        let dialog = crate::platform::file_dialog();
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

/// What a Ducker turns down to: its curve from a hit until it is back up, edited as any other, or in Ring
/// Mod where its sidechain's wave may be, with its depth to drag.
pub(super) fn duck_graph(table: &mut Table<'_>, track: &mut Track, device: Uid, color: Color32, session: &mut Session, time: &super::axis::SongTime, tempo: f64, height: f32) {
    use super::synth_editor::value;
    use crate::model::duck;
    let playhead = session.transport.playhead;
    let values: Vec<f32> = (0..=duck::LOOKAHEAD).map(|i| value(track, device, i, playhead)).collect();
    let live = super::duck_editor::lately(session, device).filter(|_| session.hearing(device));
    let amount = values[duck::AMOUNT] / 100.0;
    if values[duck::MODE].round() as usize == duck::RING {
        return ring_graph(table, track, device, color, live, amount, height);
    }
    let beats = duck::TIMING.beats(&values);
    let ms = beats.map_or(values[duck::LENGTH], |beats| crate::model::beats_to_seconds(beats, tempo) as f32 * 1000.0);
    let said = format!("{:.0}% · {}", amount * 100.0, super::echoes::time_text(track, device, duck::TIMING, playhead, ms));
    let (painter, response) = table.graph("Duck", height, Sense::hover());
    let ui = table.ui();
    let Some(cycle) = track.devices.iter_mut().find(|d| d.id == device).and_then(|d| d.cycle.as_mut()) else { return };
    // Synced, across the song's note values, a dotted one in threes; else in parts of the Length.
    let length = beats.unwrap_or(1.0);
    let dotted = beats.is_some() && values[duck::FEEL].round() as usize == 1;
    let span = Span::new(response.rect, length, length / if dotted { 12.0 } else { 8.0 }, session.grid, None);
    let stretched = |points: &[AutomationPoint], by: f64| points.iter().map(|p| AutomationPoint { beat: p.beat * by, ..*p }).collect::<Vec<_>>();
    let mut points = stretched(&cycle.points, length / cycle.length);
    let id = ui.id().with(("duck_curve", device));
    if span.edit(ui, &painter, id, &mut points, &Param::new("Level", 0.0, 100.0, 100.0, "%"), color, Some(&time.bars), None).changed() {
        cycle.points = stretched(&points, cycle.length / length);
        session.action_label = Some("Edit Ducker Curve".into());
    }
    if let Some(p) = live.filter(|p| p.phase > 0.0) {
        // As far down of what the Amount takes as it is.
        span.mark(&painter, p.phase as f64 * length, 1.0 - (1.0 - p.gain) / amount.max(1e-3));
    }
    painter.text(response.rect.right_bottom() - vec2(6.0, 4.0), Align2::RIGHT_BOTTOM, said, FontId::proportional(9.5), theme::text_dim());
}

/// A Ducker's in Ring Mod: how far it turns down at each place its sidechain's wave may be, from its lowest
/// to its highest.
fn ring_graph(table: &mut Table<'_>, track: &mut Track, device: Uid, color: Color32, live: Option<crate::audio::Probe>, amount: f32, height: f32) {
    use crate::model::duck;
    let (painter, response) = table.graph("Duck", height, Sense::click_and_drag());
    let rect = response.rect;
    let plot = rect.shrink2(vec2(6.0, 5.0));
    let y = |g: f32| plot.top() + (1.0 - g) * plot.height();
    let on = |across: f32| pos2(plot.left() + across * plot.width(), y(crate::audio::dynamics::ring_gain(2.0 * across as f64 - 1.0, amount as f64) as f32));
    painter.hline(plot.x_range(), y(1.0), Stroke::new(1.0_f32, theme::grid_beat()));
    painter.vline(plot.center().x, plot.y_range(), Stroke::new(1.0_f32, theme::grid_sub()));
    let points = [0.0, 0.5, 1.0].map(on);
    super::waveform::under(&painter, &points, plot.top(), color);
    painter.add(egui::Shape::line(points.to_vec(), Stroke::new(1.8_f32, color)));
    if let Some(p) = live {
        // As far to either side as the wave goes now.
        let reach = p.key.min(1.0) * 0.5;
        painter.add(egui::Shape::line(vec![on(0.5 - reach), on(0.5), on(0.5 + reach)], Stroke::new(2.5_f32, theme::arm())));
    }
    let held = widgets::handles(&painter, &response, &[Handle::new(duck::AMOUNT, "Amount", on(1.0), color).anywhere()]);
    if let Some((index, pos)) = held.dragged()
        && let Some(p) = track.param_mut(ParamTarget::Device { device, param: index })
    {
        p.value = p.normalize((1.0 - ((plot.bottom() - pos.y) / plot.height()).clamp(0.0, 1.0)) * 100.0);
    }
    // Between its two sides, where the line hardly comes.
    painter.text(rect.center_bottom() - vec2(0.0, 4.0), Align2::CENTER_BOTTOM, format!("{:.0}%", amount * 100.0), FontId::proportional(9.5), theme::text_dim());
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
        return vec![kick::PITCH, kick::LENGTH, kick::PITCH_START, kick::CLICK_LEVEL, kick::DRIVE, kick::OUTPUT];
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

/// Whether a parameter belongs on the device's card: not one that does nothing in the device's state
/// (a Band Split's crossovers above its bands, what a Visualizer draws otherwise by, what a Ducker's
/// other Mode goes by, the levels of a Delay's echoes that are as they were), nor what its outputs are
/// mixed at, which is on the card of their mix.
fn in_use(device: &Device, param: usize) -> bool {
    use crate::model::{delay, displace, duck, mask, split, visualizer};
    match device.name.as_str() {
        _ if device.plugin.is_some() => true,
        _ if device.output_mix().is_some_and(|mix| mix.holds(param)) => false,
        "Shaper" => crate::model::shaper::Part::of(param).is_none_or(|part| param == part.on() || device.choice(part.on()) == 1),
        "Band Split" => param == split::BANDS || param < split::crossover(device.bands() - 1),
        "Visualizer" => visualizer::used(|index| device.choice(index), param),
        "Ducker" => duck::in_use(device.choice(duck::MODE), device.choice(duck::SYNC) == 1, param),
        "Delay" => param < delay::ECHO || device.params[param].value != device.params[param].default,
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
    let shown = (0..track.devices[index].params.len()).filter(|i| in_use(&track.devices[index], *i)).count();
    if shown > SEARCH_FROM || !disabled.is_empty() {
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
    // An echo of a Delay nothing has moved is found by its name.
    let moves = |param: usize| {
        let target = ParamTarget::Device { device: id, param };
        track.automated_value(target, 0.0).is_some() || track.modulations(target).next().is_some()
    };
    let rows: Vec<usize> = track.devices[index]
        .params
        .iter()
        .enumerate()
        .filter(|(_, p)| needle.is_empty() || p.name.to_lowercase().contains(&needle))
        .filter(|(_, p)| show_inactive || !disabled.contains(&p.id))
        .filter(|(i, _)| in_use(&track.devices[index], *i) || (track.devices[index].name == "Delay" && (!needle.is_empty() || moves(*i))))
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
/// The tallest a plugin's list of parameters gets down a tall panel before it scrolls.
const LIST_MAX_H: f32 = 360.0;
/// A knob's cell, less the line it shares with the next.
const KNOB_W: f32 = widgets::KNOB_CELL.x - 1.0;
const KNOB_H: f32 = widgets::KNOB_CELL.y - 1.0;
/// A device's three rows above its parameters: its name, its kind with its buttons, and its preset.
const HEAD_H: f32 = theme::ROW_H * 3.0 - 1.0;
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
pub(super) type Slot = (Option<Branch>, usize);

enum Action {
    Remove(Uid),
    /// The device at a place in `devices`, to a slot.
    Move(usize, Slot),
    Add(Choice, Slot),
    /// Puts another in the place of a device.
    Replace(Uid, Choice),
    Editor(Uid, bool),
    Reload(Uid),
    /// Doesn't wait for a plugin that is loading.
    Forget(Uid),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Item {
    Track,
    Device(usize),
    /// Where the first device of a chain that has none goes.
    Empty(Option<Branch>),
    /// Where a device's outputs are mixed, past the parallel chains on them, ahead of the track's chain.
    Mix(usize),
    /// A plugin that is loading, by its place in `Session::arriving`.
    Arriving(usize),
}

/// The card of a device's outputs as they are mixed, and that of a chain with nothing in it.
const MIX_W: f32 = 340.0;
const EMPTY_W: f32 = 96.0;
/// That of a plugin that is loading.
const ARRIVING_W: f32 = 180.0;
/// How far either side of the line between two cards adding or dropping a device there reaches,
/// and while a device is dragged. Where one chain ends at that line and another starts, each has a
/// side of it to itself, reaching so far.
const SEAM: f32 = 4.0;
const SEAM_DRAGGING: f32 = 14.0;
const SEAM_SHARED: f32 = 10.0;
/// The room after the last card, for adding a device at the end.
const END_ROOM: f32 = 24.0;

/// The most outputs in the list on a device's card; more scroll.
const OUTPUTS_SHOWN: usize = 6;

use crate::model::{fits, ChainKind, OutputMix};

/// A card's width, of a device that lists so many `outputs`: its own, and its modulators' column when
/// that is open; folded, a strip's.
fn card_width(device: &Device, outputs: usize, card_h: f32, bars: bool) -> f32 {
    if device.folded {
        return widgets::FOLDED_W;
    }
    let column = if shows_modulators(device) { super::modulators::COLUMN_W } else { 0.0 };
    own_width(device, card_h - outputs_height(outputs), bars) + column
}

/// Whether its modulators' column is beside a device that isn't folded.
fn shows_modulators(device: &Device) -> bool {
    !device.modulators.is_empty() && !device.modulators_folded
}

/// How tall the list of a device's outputs is on its card.
fn outputs_height(count: usize) -> f32 {
    widgets::rows_height(count.min(OUTPUTS_SHOWN))
}

fn own_width(device: &Device, card_h: f32, bars: bool) -> f32 {
    if device.plugin.is_none() && (device.takes_key() || device.draws_sound()) {
        // Room for the sidechain's or the sound's picker beside its other buttons.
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
pub(super) enum Flow {
    Across,
    Down,
}

impl Flow {
    pub(super) fn of(size: egui::Vec2) -> Flow {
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

/// The cards in chain order, each with its width across: a device, the chains unfolded on its
/// outputs (`open`) and where those are mixed, one after another; a folded device alone, with none
/// of those. A chain with nothing in it has a card to add to it at.
/// `bars`: built-in devices list their parameters as bars rather than knobs.
fn items(track: &Track, open: &std::collections::BTreeSet<Branch>, card_h: f32, bars: bool, arriving: &[(usize, Slot)]) -> Vec<(Item, f32)> {
    let devices = &track.devices;
    let mut out = vec![(Item::Track, TRACK_W)];
    let main = track.chain(None);
    // Those that are to be `at`th in a chain, and past its end with the last.
    let coming = |chain: Option<Branch>, at: usize, end: bool| arriving.iter().filter(move |(_, slot)| slot.0 == chain && (slot.1 == at || end && slot.1 > at)).map(|(k, _)| (Item::Arriving(*k), ARRIVING_W));
    for (at, &i) in main.iter().enumerate() {
        out.extend(coming(None, at, false));
        let listed: Vec<usize> = track.listed_outputs(i).into_iter().map(|o| o.0).collect();
        out.push((Item::Device(i), card_width(&devices[i], listed.len(), card_h, bars)));
        if devices[i].folded {
            continue;
        }
        let unfolded: Vec<Branch> = open.iter().copied().filter(|b| b.source == devices[i].id && listed.contains(&b.output)).collect();
        for &branch in &unfolded {
            let chain = track.chain(Some(branch));
            for (at, &j) in chain.iter().enumerate() {
                out.extend(coming(Some(branch), at, false));
                out.push((Item::Device(j), card_width(&devices[j], 0, card_h, bars)));
            }
            let before = out.len();
            out.extend(coming(Some(branch), chain.len(), true));
            if chain.is_empty() && out.len() == before {
                out.push((Item::Empty(Some(branch)), EMPTY_W));
            }
        }
        if devices[i].output_mix().is_some() {
            out.push((Item::Mix(i), MIX_W));
        }
    }
    let before = out.len();
    out.extend(coming(None, main.len(), true));
    if main.is_empty() && out.len() == before {
        out.push((Item::Empty(None), EMPTY_W));
    }
    out
}

/// The plugins loading for the track `track`, each with where it goes.
fn arriving_on(track: Uid, session: &Session) -> Vec<(usize, Slot)> {
    let to = |goes: Goes| match goes {
        Goes::To(on, slot) if on == track => Some(slot.unwrap_or((None, usize::MAX))),
        _ => None,
    };
    session.arriving.iter().enumerate().filter_map(|(k, a)| Some((k, to(a.goes)?))).collect()
}

/// The line before a card or after it, where a device is added to a chain or dropped in it.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Seam {
    slot: Slot,
    card: Rect,
    /// Whether it is after the card.
    after: bool,
    reach: Reach,
}

/// Which sides of its line a seam reaches to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Reach {
    Both,
    /// Only its own card's, as the other side is another chain's.
    Own,
    /// Past the last card too.
    Rest,
}

/// The seams among `cards`: before each device, and after the last of each chain.
fn seams(track: &Track, cards: &[(Item, Rect)]) -> Vec<Seam> {
    let chain_of = |item: Item| match item {
        Item::Device(i) => Some(track.devices[i].branch),
        _ => None,
    };
    let mut seams = Vec::new();
    for (k, &(item, card)) in cards.iter().enumerate() {
        let Item::Device(i) = item else { continue };
        let chain = track.devices[i].branch;
        let places = track.chain(chain);
        let Some(at) = places.iter().position(|j| *j == i) else { continue };
        // Another parallel chain that ends or starts at the line there.
        let other = |item: Option<&(Item, Rect)>| item.and_then(|(item, _)| chain_of(*item)).is_some_and(|c| c.is_some() && chain.is_some() && c != chain);
        let side = |other: bool| if other { Reach::Own } else { Reach::Both };
        seams.push(Seam { slot: (chain, at), card, after: false, reach: side(other(k.checked_sub(1).and_then(|k| cards.get(k)))) });
        if chain.is_some() && at + 1 == places.len() {
            seams.push(Seam { slot: (chain, at + 1), card, after: true, reach: side(other(cards.get(k + 1))) });
        }
    }
    // The track's own chain ends after all that comes with its last device.
    if let (count @ 1.., Some((_, card))) = (track.chain(None).len(), cards.last()) {
        seams.push(Seam { slot: (None, count), card: *card, after: true, reach: Reach::Rest });
    }
    seams
}

impl Seam {
    /// Its line, across the flow (an x, or down a y), and what of the flow around it is its own.
    fn span(&self, flow: Flow, dragging: bool) -> (f32, egui::Rangef) {
        let (start, end) = match flow {
            Flow::Across => (self.card.left(), self.card.right()),
            Flow::Down => (self.card.top(), self.card.bottom()),
        };
        // Cards lie a point over one another.
        let line = if self.after { end - 1.0 } else { start };
        let reach = if dragging { SEAM_DRAGGING } else { SEAM };
        let (before, past) = match (self.reach, self.after) {
            (Reach::Both, _) => (reach, reach),
            (Reach::Own, true) => (SEAM_SHARED, 0.0),
            (Reach::Own, false) => (0.0, SEAM_SHARED),
            (Reach::Rest, _) => (reach, END_ROOM),
        };
        (line, egui::Rangef::new(line - before, line + past))
    }

    fn zone(&self, flow: Flow, dragging: bool) -> Rect {
        match (flow, self.span(flow, dragging).1) {
            (Flow::Across, along) => Rect::from_x_y_ranges(along, self.card.y_range()),
            (Flow::Down, along) => Rect::from_x_y_ranges(self.card.x_range(), along),
        }
    }
}

/// Where each card goes from `origin`, sharing its line with the next: across, each `size.y` tall at
/// its width; down, each `size.x` wide and as tall as `height` says.
fn place(list: &[(Item, f32)], flow: Flow, origin: egui::Pos2, size: egui::Vec2, height: &dyn Fn(Item) -> f32) -> Vec<(Item, Rect)> {
    let mut at = origin;
    list.iter()
        .map(|&(item, w)| {
            let rect = match flow {
                Flow::Across => Rect::from_min_size(at, vec2(w, size.y)),
                Flow::Down => Rect::from_min_size(at, vec2(size.x, height(item))),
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
        Item::Track => theme::ROW_H * 2.0 + KNOB_H,
        Item::Mix(_) | Item::Empty(_) | Item::Arriving(_) => theme::ROW_H * 2.0,
        _ => CARD_MIN_H,
    }
}

/// A device's outputs (a layer device's layers, a splitter's bands, a drum machine's pads) as rows of
/// its card: a click on one unfolds the parallel chain on it after the card, and folds it again. At
/// its end it is muted and soloed.
fn output_rows(table: &mut Table<'_>, track: &mut Track, index: usize, accent: Color32, session: &mut Session) {
    let listed = track.listed_outputs(index);
    if listed.is_empty() {
        return;
    }
    let device = &track.devices[index];
    let (id, mix) = (device.id, device.output_mix());
    let word = device.output_word().to_lowercase();
    let adds = if device.chain_kind() == ChainKind::Instruments { "an instrument" } else { "effects" };
    let heard = track.heard_outputs(index, session.transport.playhead);
    List::new(("outputs", id)).up_to(outputs_height(OUTPUTS_SHOWN)).rows(table, listed.len(), |table, row| {
        let (output, name, on) = &listed[row];
        let branch = Branch { source: id, output: *output };
        let open = session.open_outputs.contains(&branch);
        let count = track.chain(Some(branch)).len();
        let label = format!("{} {name}{}", output + 1, if *on { "" } else { " (off)" });
        let detail = if count > 0 { count.to_string() } else { String::new() };
        let tip = match (open, count) {
            (true, _) => format!("Fold this {word}'s chain; it keeps playing"),
            (false, 0) => format!("Show this {word}'s chain, to add {adds} to it"),
            (false, n) => format!("Show this {word}'s chain of {n}"),
        };
        table.line(|ui| {
            // One it has no more isn't mixed.
            if let (Some(mix), Some(heard), true) = (mix, &heard, *on) {
                output_switches(ui, track, id, mix, *output, session);
                widgets::unheard(ui, !heard[*output]);
            }
            if widgets::ListRow::new(&label).selected(open).accent(accent).dim(count == 0).detail(detail).cell(ui).on_hover_text(tip).clicked() {
                if open {
                    session.open_outputs.remove(&branch);
                } else {
                    session.show_output(branch);
                }
            }
        });
    });
}

/// The switches at the end of an output's row that mute and solo it among its device's, wherever it
/// has one.
pub(super) fn output_switches(ui: &mut Ui, track: &mut Track, device: Uid, mix: OutputMix, output: usize, session: &mut Session) {
    widgets::at_end(ui, |ui| {
        ui.add_space(4.0);
        for (param, label, color) in [(mix.solo(output), "S", theme::solo()), (mix.mute(output), "M", theme::mute())] {
            param_control(ui, track, ParamTarget::Device { device, param }, session, |ui, param, automated, _, editable| widgets::param_chip(ui, param, automated, label, color, editable));
            ui.add_space(4.0);
        }
    });
}

/// The rows of the card where the outputs of the device at `index` are mixed: each one's level and pan,
/// and whether it is muted or soloed.
fn mix_rows(table: &mut Table<'_>, track: &mut Track, index: usize, accent: Color32, session: &mut Session, flow: Flow) {
    let device = track.devices[index].id;
    let Some(mix) = track.devices[index].output_mix() else { return };
    table.heading("Mix");
    table.explain("What comes out of each chain goes on through the track's chain at its level and pan. M mutes it, S solos it among these");
    let heard = track.heard_outputs(index, session.transport.playhead).unwrap_or_default();
    let outputs: Vec<(usize, String)> = track.listed_outputs(index).into_iter().filter(|o| o.2).map(|(output, name, _)| (output, format!("{} {name}", output + 1))).collect();
    flow.list(("mix", device), f32::INFINITY).rows(table, outputs.len(), |table, row| {
        let (output, name) = &outputs[row];
        let of = |param: usize| ParamTarget::Device { device, param };
        table.line(|ui| {
            output_switches(ui, track, device, mix, *output, session);
            widgets::unheard(ui, !heard[*output]);
            widgets::columns(ui, 2, |ui, k| match k {
                0 => param_cell(ui, track, of(mix.level(*output)), name, accent, session),
                _ => param_cell(ui, track, of(mix.pan(*output)), "Pan", accent, session),
            });
        });
    });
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
/// fits there moves there; otherwise a click opens the list of what fits. Says how to
/// show it: not at all while a device that can't go there is dragged, else whether the pointer is
/// on it.
#[allow(clippy::too_many_arguments)]
fn insert_point(ui: &Ui, track: &Track, slot: Slot, response: &Response, dragging: Option<usize>, master: bool, session: &mut Session, action: &mut Option<Action>) -> Option<bool> {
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
            let of = chain.map_or(String::new(), |branch| output_name(track, branch));
            let hint = match (track.chain_kind(chain), places.get(at).map(|i| track.devices[*i].kind)) {
                (ChainKind::Instruments, _) => format!("Add an instrument or audio effect to {of}"),
                (ChainKind::Effects, _) if chain.is_none() => "Add an audio effect for what is sent here".into(),
                (ChainKind::Effects, _) => format!("Add an audio effect to {of}"),
                (_, Some(DeviceKind::Instrument)) => "Add a note effect or instrument here".into(),
                (_, None) => "Add a device at the end".into(),
                _ => "Insert a device here".into(),
            };
            let response = response.clone().on_hover_text(hint);
            let offer = Offer { kinds: &kinds, chain: track.chain_kind(chain), slot, instead: None, master };
            let picked = widgets::panel(&response, response.id.with("devices"), widgets::Opener::AtPointer(egui::PointerButton::Primary), |ui| device_list::show(ui, &offer, response.clicked(), session));
            if let Some(choice) = picked.flatten() {
                *action = Some(Action::Add(choice, slot));
            }
        }
    }
    Some(hot)
}

/// What the output a parallel chain is on is called.
fn output_name(track: &Track, branch: Branch) -> String {
    track.devices.iter().find(|d| d.id == branch.source).map_or(String::new(), |d| d.output_name(branch.output))
}

/// The list of what can take the place of the device at `index`, which a click on its `title` opens.
fn replacement(ui: &Ui, track: &Track, index: usize, title: &Response, master: bool, session: &mut Session) -> Option<Choice> {
    let device = &track.devices[index];
    let offer = Offer { kinds: &[], chain: track.chain_kind(device.branch), slot: (device.branch, 0), instead: Some(device), master };
    widgets::panel(title, ui.id().with(("replace", device.id)), widgets::Opener::Below, |ui| device_list::show(ui, &offer, title.clicked(), session)).flatten()
}

/// Puts what was picked where it `goes`, as a step of the history. Gives the id it has. A plugin gets there once it
/// is loaded (`land`), until when it is among `Session::arriving`.
pub fn bring(project: &mut Project, session: &mut Session, plugins: &mut Plugins, choice: &Choice, goes: Goes) -> Result<Uid, String> {
    let id = project.new_id();
    match choice {
        Choice::Own(name) => settle(project, session, Device::create(name, id).ok_or_else(|| format!("no device {name}"))?, goes, session.arriving.len())?,
        Choice::Plugin(info) => {
            plugins.begin(id, info);
            session.arriving.push(Arriving { id, name: info.name.clone(), goes });
        }
    }
    Ok(id)
}

/// Puts the next plugin that has loaded where it goes, as a step of the history. Says which it was, and why it isn't
/// there if it isn't.
pub fn land(project: &mut Project, session: &mut Session, plugins: &mut Plugins) -> Option<(Uid, Result<(), String>)> {
    let (id, device) = plugins.next_made()?;
    let place = session.arriving.iter().position(|a| a.id == id);
    let done = match place.map(|k| (k, session.arriving.remove(k))) {
        Some((k, arriving)) => device.map_err(|e| format!("Could not load {}: {e}", arriving.name)).and_then(|device| settle(project, session, device, arriving.goes, k)),
        None => Err("it isn't wanted any more".into()),
    };
    if done.is_err() {
        plugins.forget(id);
    }
    Some((id, done))
}

/// Doesn't wait any more for a plugin that is loading.
pub fn forget(session: &mut Session, plugins: &mut Plugins, id: Uid) {
    session.arriving.retain(|a| a.id != id);
    plugins.forget(id);
}

/// Puts a device where it `goes`, asked for after so many of those still arriving.
fn settle(project: &mut Project, session: &mut Session, device: Device, goes: Goes, after: usize) -> Result<(), String> {
    match goes {
        Goes::To(track, slot) => {
            let (id, placed) = (device.id, device.is_placed());
            let track = project.track_mut(track).ok_or("its track is gone")?;
            match slot {
                Some((chain, at)) => {
                    track.insert_in_chain(device, chain, at);
                    // What comes after it there now does so by one more.
                    for (k, other) in session.arriving.iter_mut().enumerate() {
                        if let Goes::To(on, Some((branch, place))) = &mut other.goes
                            && (*on, *branch) == (track.id, chain)
                            && (*place > at || *place == at && k >= after)
                        {
                            *place += 1;
                        }
                    }
                }
                None => track.insert_device(device),
            }
            if placed {
                session.placing = Some(id);
            }
        }
        Goes::InsteadOf(old) => replace(project, session, old, device)?,
        Goes::StandIn(original) => {
            let track = project.with_master_mut().find(|t| t.devices.iter().any(|d| d.id == original));
            track.ok_or_else(|| format!("no device {}", original.0))?.set_stand_in(original, Some(device));
            session.action_label = Some("Replace Plugin".into());
        }
    }
    Ok(())
}

/// Puts a device in the place of the device `old`, and picks it.
fn replace(project: &mut Project, session: &mut Session, old: Uid, device: Device) -> Result<(), String> {
    let (id, placed) = (device.id, device.is_placed());
    let label = format!("Replace {} with {}", project.with_master().flat_map(|t| &t.devices).find(|d| d.id == old).map_or("Device", |d| &d.name), device.name);
    project.replace_device(old, device)?;
    // The chains it has of the old one stay in sight.
    session.open_outputs = session.open_outputs.iter().map(|b| if b.source == old { Branch { source: id, ..*b } } else { *b }).collect();
    if placed {
        session.placing = Some(id);
    }
    session.selection.prune(project);
    session.selection.devices = std::iter::once(id).collect();
    session.action_label = Some(label);
    Ok(())
}

pub fn show(ui: &mut Ui, project: &mut Project, session: &mut Session, plugins: &mut Plugins, heard: &Heard) {
    let Some(track_id) = session.selection.track else {
        widgets::empty_panel(ui, "Select a track to see its device chain");
        return;
    };
    let mut action = None;
    let master = track_id == project.master.id;
    let sources = video_sources(project, track_id);
    let (keys, sounds) = (project.key_sources(track_id), project.ear_sources(track_id));
    let (time, beats_per_bar, tempo) = (super::axis::SongTime::of(project), project.beats_per_bar, project.tempo);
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
        let cards = place(&items(track, &session.open_outputs, size.y, bars, &arriving_on(track_id, session)), flow, pos2(0.0, 0.0), size, &height);
        let content = cards.iter().fold(Rect::NOTHING, |r, c| r.union(c.1));
        let mut measured = std::collections::HashMap::new();
        // Whether a device is run now.
        let mut works = false;
        let dragging = egui::DragAndDrop::payload::<DeviceDrag>(ui.ctx()).map(|p| p.0);
        if let Some(device) = dragging.and_then(|i| track.devices.get(i)) {
            widgets::drag_label(ui.ctx(), &device.name, kind_color(device.kind));
        }
        ScrollArea::new([flow == Flow::Across, flow == Flow::Down]).auto_shrink([false, false]).show(ui, |ui| {
            let end = match flow {
                Flow::Across => vec2(END_ROOM, 0.0),
                Flow::Down => vec2(0.0, END_ROOM),
            };
            let (frame, _) = ui.allocate_exact_size(vec2((content.width() + end.x).max(ui.available_width()), content.height() + end.y), Sense::hover());
            // The lines between devices, each the place to add one there, taken once every card is
            // in place so they come before the cards' own controls along their edges.
            let seams = seams(track, &cards.iter().map(|(item, rect)| (*item, rect.translate(frame.min.to_vec2()))).collect::<Vec<_>>());
            {
                for &(item, rect) in &cards {
                    let rect = rect.translate(frame.min.to_vec2());
                    let branch = match item {
                        Item::Empty(branch) => branch,
                        Item::Device(i) => track.devices[i].branch,
                        _ => None,
                    };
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
                        Item::Empty(branch) => {
                            widgets::add_card(ui, ("empty_chain", track_id, branch), rect, "Place for a chain's first device", |response| {
                                let hot = insert_point(ui, track, (branch, 0), response, dragging, master, session, &mut action)?;
                                Some(match (dragging.is_some(), hot) {
                                    (true, true) => theme::accent(),
                                    (true, false) => theme::accent().gamma_multiply(0.6),
                                    (false, hot) => widgets::add_color(hot),
                                })
                            });
                            if let Some(branch) = branch.filter(|_| flow == Flow::Across) {
                                widgets::placeholder(ui.painter(), rect.with_min_y(rect.center().y + 12.0).with_max_y(rect.center().y + 60.0).shrink2(vec2(4.0, 0.0)), &output_name(track, branch));
                            }
                            None
                        }
                        Item::Arriving(k) => session.arriving.get(k).map(|a| (a.id, a.name.clone())).map(|(id, name)| {
                            widgets::card(ui, item, rect, &name, theme::text_dim(), Pick::No, |ui| card(ui, rect, flow, item, &name, |table| {
                                table.line(|ui| {
                                    widgets::at_end(ui, |ui| {
                                        if widgets::segment(ui, false, "×").on_hover_text("Do without it").clicked() {
                                            action = Some(Action::Forget(id));
                                        }
                                    });
                                    widgets::title_cell(ui, &name, false);
                                });
                                table.note("Loading…");
                            })).0
                        }),
                        Item::Mix(index) => {
                            let name = format!("Mix of {}", track.devices[index].name);
                            let accent = kind_color(track.devices[index].kind);
                            Some(widgets::card(ui, item, rect, &name, accent, Pick::No, |ui| card(ui, rect, flow, item, &name, |table| mix_rows(table, track, index, accent, session, flow))).0)
                        }
                        Item::Device(index) => {
                            let (id, kind, name, format) = {
                                let d = &track.devices[index];
                                (d.id, d.kind, d.name.clone(), d.plugin.as_ref().map(|p| p.format))
                            };
                            let accent = kind_color(kind);
                            // One that is off isn't run either, and looks it.
                            let resting = track.devices[index].enabled && session.resting.contains(&id);
                            works |= track.devices[index].enabled && !resting && matches!(kind, DeviceKind::Instrument | DeviceKind::AudioFx);
                            session.people.place_whole(ui, On::Device(id), rect, ui.clip_rect());
                            let top = if dragging == Some(index) { theme::select() } else { widgets::at_work(accent, resting) };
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
                                let (arrow, label) = widgets::folded_strip(ui, ("folded_device", id), rect, &name, !enabled, resting, |ui| {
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
                                let rect = if folded || !shows_modulators(&track.devices[index]) {
                                    rect
                                } else {
                                    // On the card's own lines, as its rows are.
                                    let column = Rect::from_min_max(pos2(rect.right() - super::modulators::COLUMN_W, rect.top()), rect.max);
                                    super::modulators::column(ui, column, track, index, session, &super::modulators::Around { time: &time, beats_per_bar, sounds: &sounds, heard });
                                    // A point over the column, so the card's edge and the column's are one line.
                                    Rect::from_min_max(rect.min, pos2(column.left() + 1.0, rect.bottom()))
                                };
                                Some(card(ui, rect, flow, item, &name, |table| {
                                    table.line(|ui| {
                                        if widgets::fold_cell(ui, folded).clicked() {
                                            super::modulators::fold_device(&mut track.devices[index], !folded, session);
                                        }
                                        let enabled = track.devices[index].enabled;
                                        if widgets::segment_in(ui, enabled, "I", accent).on_hover_text("Enable").clicked() {
                                            track.devices[index].enabled = !enabled;
                                        }
                                        widgets::at_end(ui, |ui| {
                                            if widgets::segment(ui, false, "×").on_hover_text("Remove").clicked() {
                                                action = Some(Action::Remove(id));
                                            }
                                            let device = &mut track.devices[index];
                                            if device.modulators.is_empty() {
                                                if widgets::segment(ui, false, "+ Mod").on_hover_text("Add a modulator: a shape repeating in time with the song that moves parameters").clicked() {
                                                    super::modulators::add(track, index, session, beats_per_bar);
                                                }
                                            } else if !folded {
                                                let shown = shows_modulators(device);
                                                let tip = if shown { "Hide the modulators; they go on" } else { "Show the modulators" };
                                                if widgets::segment(ui, shown, format!("Mod {}", device.modulators.len())).on_hover_text(tip).clicked() {
                                                    super::modulators::fold(device, shown, session);
                                                }
                                            }
                                            if resting {
                                                widgets::resting_cell(ui);
                                            }
                                        });
                                        let title = widgets::title_handle(ui, &name, enabled && !resting, DeviceDrag(index)).on_hover_text("Click to put another in its place, Shift-click to pick more; drag to reorder");
                                        named |= title.clicked();
                                        // Picking several, it opens nothing over them.
                                        if !(title.clicked() && adds)
                                            && let Some(choice) = replacement(ui, track, index, &title, master, session)
                                        {
                                            action = Some(Action::Replace(id, choice));
                                        }
                                    });
                                    if folded {
                                        return;
                                    }
                                    if let Some(next) = session.arriving.iter().find(|a| a.goes == Goes::InsteadOf(id) || a.goes == Goes::StandIn(id)) {
                                        table.note(format!("Loading {}, which takes its place…", next.name));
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
                                        super::presets::line(table, track, id, session);
                                        output_rows(table, track, index, accent, session);
                                        if track.devices[index].takes_key() {
                                            sidechain_row(table, track, id, &keys, |_| {});
                                        }
                                        if kind == DeviceKind::VideoFx {
                                            if track.devices[index].generator() {
                                                table.explain("Generator: draws its own picture where the track has no clip");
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
                                        } else if plugins.loading(id) {
                                            table.note("Loading…");
                                        } else if let Some(error) = plugins.error(id) {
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
                                                    session.close_editor(id, None);
                                                } else {
                                                    session.open_editor(id, None);
                                                }
                                            }
                                        }
                                        if keyed {
                                            sidechain_picker(ui, &mut track.devices[index], &keys);
                                        }
                                        if name == "Visualizer" {
                                            super::visualizer_editor::source(ui, &mut track.devices[index], &sounds);
                                        }
                                    });
                                    super::presets::line(table, track, id, session);
                                    output_rows(table, track, index, accent, session);
                                    if name == "Scope" {
                                        table.explain("Draws what it hears in the Scope panel, and passes it on as it came");
                                        return;
                                    }
                                    if name == "Ducker" {
                                        duck_graph(table, track, id, accent, session, &time, tempo, 48.0);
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
                                match (device.folded, shows_modulators(device)) {
                                    (true, _) => (0.0, theme::ROW_H),
                                    (false, false) => (0.0, theme::ROW_H * 2.0),
                                    (false, true) => (super::modulators::natural_height(&device.modulators), theme::ROW_H * 2.0),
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
                        widgets::edge(ui.painter(), rect.with_max_y(rect.bottom() - 0.5), widgets::Edge::Bottom, kind_color(source.kind));
                    }
                }
            }
            for seam in seams {
                let slot = seam.slot;
                let response = ui.interact(seam.zone(flow, dragging.is_some()), ui.id().with(("device_seam", track_id, slot.0, slot.1)), Sense::click());
                widgets::name_area(&response, "Place for a device");
                let Some(hot) = insert_point(ui, track, slot, &response, dragging, master, session, &mut action) else { continue };
                // The line between the cards marks the place: under the pointer, and while a device
                // is dragged, every place it can go.
                if hot || dragging.is_some() {
                    let color = if hot { theme::accent() } else { theme::accent().gamma_multiply(0.45) };
                    let line = seam.span(flow, false).0 + 0.5;
                    // Where the line is two chains', the + is on the side of the one it adds to.
                    let aside = match (seam.reach, seam.after) {
                        (Reach::Own, true) => -SEAM_SHARED,
                        (Reach::Own, false) => SEAM_SHARED,
                        _ => 0.0,
                    };
                    let center = match flow {
                        Flow::Across => {
                            ui.painter().vline(line, seam.card.y_range(), Stroke::new(2.0_f32, color));
                            pos2(line + aside, seam.card.center().y)
                        }
                        Flow::Down => {
                            ui.painter().hline(seam.card.x_range(), line, Stroke::new(2.0_f32, color));
                            pos2(seam.card.center().x, line + aside)
                        }
                    };
                    if hot {
                        ui.painter().circle_filled(center, 8.0, color);
                        widgets::plus(ui.painter(), center, 4.0, 1.6, theme::panel_dark());
                    }
                }
            }
        });
        if works {
            // With the song stopped it comes to rest while nothing else moves.
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
        }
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
        Some(Action::Add(choice, slot)) => {
            if let Err(e) = bring(project, session, plugins, &choice, Goes::To(track_id, Some(slot))) {
                session.plugin_error = Some(e);
            }
        }
        Some(Action::Replace(old, choice)) => {
            if let Err(e) = bring(project, session, plugins, &choice, Goes::InsteadOf(old)) {
                session.plugin_error = Some(e);
            }
        }
        Some(Action::Forget(id)) => forget(session, plugins, id),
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
        None => {}
    }
    if session.focus == Focus::Devices && !ui.ctx().wants_keyboard_input() {
        shortcuts(ui, project, session, plugins, track_id, !leaves_mapping);
    }
}

/// The device panel's keys, on the devices picked on the track `track` it shows.
fn shortcuts(ui: &Ui, project: &mut Project, session: &mut Session, plugins: &mut Plugins, track: Uid, escape: bool) {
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
pub fn copy(project: &Project, track: Uid, selection: &Selection, plugins: &mut Plugins) -> Option<DeviceBoard> {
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
    fn cards_follow_the_chain() {
        let (track, open, _) = kit();
        let order: Vec<Item> = items(&track, &open, CARD_MIN_H, true, &[]).into_iter().map(|i| i.0).collect();
        // The Drum Machine, the chain shown on one of its outputs and where they are all mixed, then on.
        assert_eq!(
            order,
            vec![Item::Track, Item::Device(0), Item::Device(1), Item::Device(2), Item::Mix(1), Item::Device(3)]
        );
    }

    #[test]
    fn every_place_in_a_chain_has_a_line_or_a_card_of_its_own() {
        let (mut track, mut open, kick) = kit();
        let (snare, hat) = (Branch { output: 1, ..kick }, Branch { output: 2, ..kick });
        track.insert_in_chain(Device::create("Delay", Uid(9)).unwrap(), Some(snare), 0);
        open.extend([snare, hat]);
        for flow in [Flow::Across, Flow::Down] {
            let cards = place(&items(&track, &open, CARD_MIN_H, true, &[]), flow, pos2(0.0, 0.0), vec2(300.0, 300.0), &|_| 200.0);
            assert_eq!(cards.iter().filter(|c| matches!(c.0, Item::Empty(_))).map(|c| c.0).collect::<Vec<_>>(), [Item::Empty(Some(hat))], "only where there is nothing");
            let seams = seams(&track, &cards);
            let mut slots: Vec<Slot> = seams.iter().map(|s| s.slot).collect();
            slots.sort();
            assert_eq!(slots, [(None, 0), (None, 1), (None, 2), (None, 3), (Some(kick), 0), (Some(kick), 1), (Some(snare), 0), (Some(snare), 1)]);
            // Where the kick's chain ends and the snare's starts, each has its own side.
            for (k, a) in seams.iter().enumerate() {
                for b in &seams[k + 1..] {
                    let both = a.zone(flow, false).intersect(b.zone(flow, false));
                    assert!(both.width() <= 0.0 || both.height() <= 0.0, "{:?} and {:?} both take {both:?}", a.slot, b.slot);
                }
            }
            let end = seams.iter().find(|s| s.slot == (None, 3)).unwrap();
            assert_eq!(end.card, cards.last().unwrap().1, "the end of the track's chain is after the last card");
        }
        track.devices.clear();
        assert_eq!(items(&track, &open, CARD_MIN_H, true, &[]).last().unwrap().0, Item::Empty(None), "a track with nothing on it");
    }

    #[test]
    fn a_folded_device_takes_the_chains_on_its_outputs_with_it() {
        let (mut track, open, _) = kit();
        track.devices[1].folded = true;
        let list = items(&track, &open, CARD_MIN_H, true, &[]);
        let order: Vec<Item> = list.iter().map(|i| i.0).collect();
        assert_eq!(order, vec![Item::Track, Item::Device(0), Item::Device(1), Item::Device(3)]);
        assert_eq!(list[2].1, widgets::FOLDED_W, "only its strip is left");
    }

    #[test]
    fn across_cards_are_the_panels_height_down_its_width() {
        let (track, open, _) = kit();
        let list = items(&track, &open, CARD_MIN_H, true, &[]);
        let size = vec2(900.0, 300.0);
        let across = place(&list, Flow::Across, pos2(0.0, 0.0), size, &|_| 0.0);
        assert!(across.iter().all(|c| c.1.height() == size.y), "every card the panel's height");
        assert!(across.windows(2).all(|w| w[1].1.left() == w[0].1.right() - 1.0), "side by side, sharing a line");
        let down = place(&list, Flow::Down, pos2(0.0, 0.0), size, &|item| if item == Item::Track { 80.0 } else { 150.0 });
        assert!(down.iter().all(|c| c.1.width() == size.x), "every card the panel's width");
        assert!(down.windows(2).all(|w| w[1].1.top() == w[0].1.bottom() - 1.0), "one under another, sharing a line");
        assert_eq!(down[0].1.height(), 80.0, "as tall as it measured");
        assert_eq!(Flow::of(vec2(900.0, 300.0)), Flow::Across);
        assert_eq!(Flow::of(vec2(300.0, 900.0)), Flow::Down);
    }

    #[test]
    fn a_folded_device_is_a_strip_and_folded_modulators_are_gone() {
        let mut device = Device::create("Reverb", Uid(1)).unwrap();
        let open = card_width(&device, 0, CARD_MIN_H, true);
        device.folded = true;
        assert_eq!(card_width(&device, 0, CARD_MIN_H, true), widgets::FOLDED_W, "folded, a strip");
        device.folded = false;
        device.modulators.push(crate::model::Modulator::new(4.0));
        assert_eq!(card_width(&device, 0, CARD_MIN_H, true), open + super::super::modulators::COLUMN_W, "its modulators' column beside it");
        device.modulators_folded = true;
        assert_eq!(card_width(&device, 0, CARD_MIN_H, true), open, "folded, nothing of them is left beside it");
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

    #[test]
    fn plugins_land_in_the_order_they_were_added_in_whichever_loads_first() {
        let mut session = Session::default();
        let mut project = Project::empty();
        let track = project.add_track("Lead");
        let device = |project: &mut Project, name: &str| Device::create(name, project.new_id()).unwrap();
        let (first, last) = (device(&mut project, "EQ"), device(&mut project, "Limiter"));
        project.track_mut(track).unwrap().devices = vec![first, last];
        // Two between those, then one at the end.
        let coming: Vec<Device> = ["Compressor", "Gate", "Reverb"].into_iter().map(|name| device(&mut project, name)).collect();
        for (device, at) in coming.iter().zip([1, 1, 2]) {
            session.arriving.push(Arriving { id: device.id, name: device.name.clone(), goes: Goes::To(track, Some((None, at))) });
        }
        let shown = |project: &Project, session: &Session| -> Vec<String> {
            let track = project.track(track).unwrap();
            let named = |item: Item| match item {
                Item::Device(i) => Some(track.devices[i].name.clone()),
                Item::Arriving(k) => Some(session.arriving[k].name.clone()),
                _ => None,
            };
            items(track, &Default::default(), CARD_MIN_H, true, &arriving_on(track.id, session)).into_iter().filter_map(|(item, _)| named(item)).collect()
        };
        let order = ["EQ", "Compressor", "Gate", "Limiter", "Reverb"];
        assert_eq!(shown(&project, &session), order);
        for which in ["Gate", "Reverb", "Compressor"] {
            let k = session.arriving.iter().position(|a| a.name == which).unwrap();
            let goes = session.arriving.remove(k).goes;
            settle(&mut project, &mut session, coming.iter().find(|d| d.name == which).unwrap().clone(), goes, k).unwrap();
            assert_eq!(shown(&project, &session), order, "with {which} in place");
        }
        assert!(settle(&mut project, &mut session, coming[0].clone(), Goes::To(Uid(9999), None), 0).is_err(), "its track is gone");
    }
}
