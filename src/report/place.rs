//! What of the project something is, in words: by its name, and by the id that its file, its history
//! and the control socket know it by.

use eframe::egui::Rect;

use super::screen::{Screen, mostly_in};
use crate::model::{ParamTarget, Project, Uid};
use crate::multiplayer::{On, Spot};
use crate::session::Selection;
use crate::ui::people::Shown;
use crate::ui::piano_roll::note_name;

/// How many of a kind are named.
const NAMED: usize = 24;

/// The words for what is in a project.
pub struct Words<'a>(pub &'a Project);

/// `all` after one another, those past `NAMED` counted.
fn listed(all: impl IntoIterator<Item = String>) -> String {
    let mut all: Vec<String> = all.into_iter().collect();
    let more = all.len().saturating_sub(NAMED);
    all.truncate(NAMED);
    if more > 0 {
        all.push(format!("{more} more"));
    }
    all.join(", ")
}

impl Words<'_> {
    pub fn track(&self, id: Uid) -> String {
        self.0.track(id).map_or(format!("track {} (gone)", id.0), |t| format!("track {} \"{}\"", id.0, t.name))
    }

    pub fn clip(&self, id: Uid) -> String {
        self.0.clip(id).map_or(format!("clip {} (gone)", id.0), |c| format!("clip {} \"{}\"", id.0, c.name))
    }

    pub fn device(&self, id: Uid) -> String {
        let device = self.0.tracks.iter().chain([&self.0.master]).find_map(|t| t.devices.iter().find(|d| d.id == id));
        device.map_or(format!("device {} (gone)", id.0), |d| format!("device {} \"{}\"", id.0, d.name))
    }

    fn param(&self, track: Uid, target: ParamTarget) -> String {
        let name = self.0.track(track).map_or(String::new(), |t| t.param_label(target));
        match target {
            ParamTarget::Device { device, param } => format!("parameter {param} \"{name}\" of device {}", device.0),
            ParamTarget::Send(to) => format!("the send of {} to {}", self.track(track), self.track(to)),
            _ => format!("the {} of {}", name.to_lowercase(), self.track(track)),
        }
    }

    pub fn on(&self, on: On) -> String {
        match on {
            On::Ruler => "the ruler".into(),
            On::Below => "the room under the last track".into(),
            On::Track(id) => self.track(id),
            On::Clips(id) => format!("the clips of {}", self.track(id)),
            On::Notes(id) => format!("the notes of {}", self.track(id)),
            On::Velocity(id) => format!("the velocities of {}", self.track(id)),
            On::Lane(id, lane) => {
                let target = self.0.track(id).and_then(|t| t.automation.get(lane)).map(|l| l.target);
                format!("automation lane {lane} ({}) of {}", target.map_or("gone".into(), |t| self.param(id, t)), self.track(id))
            }
            On::Head(id) => format!("the name of {}", self.track(id)),
            On::Strip(id) => format!("the mixer strip of {}", self.track(id)),
            On::Device(id) => self.device(id),
            On::Window(id) => format!("the window of {}", self.device(id)),
            On::Param(track, target) => self.param(track, target),
            On::Picture => "the song's picture".into(),
            On::Frame(clip) => format!("the drawing of {}", self.clip(clip)),
        }
    }

    /// `5.1.1.00 (beat 16.00)`
    pub fn time(&self, beat: f64) -> String {
        format!("{} (beat {beat:.2})", self.0.bars().format_position(beat.max(0.0)).trim())
    }

    /// The clips `on` a track's row that are there from beat `from` to beat `to`.
    fn clips(&self, on: On, from: f64, to: f64) -> Option<String> {
        let (On::Track(id) | On::Clips(id)) = on else { return None };
        let there = self.0.track(id)?.clips.iter().filter(|c| c.start <= to && c.end() > from);
        Some(listed(there.map(|c| self.clip(c.id)))).filter(|clips| !clips.is_empty())
    }

    pub fn spot(&self, spot: Spot) -> String {
        let mut out = self.on(spot.on);
        if matches!(spot.on, On::Notes(_)) {
            out += &format!(" at {}", pitch(spot.y));
        }
        if let Some(beat) = spot.beat() {
            out += &format!(", bar {}", self.time(beat));
            out += &self.clips(spot.on, beat, beat).map_or(String::new(), |clips| format!(", {clips}"));
        }
        out
    }

    /// What of the project a frame showed in `area`, a line each.
    pub fn shown(&self, shown: &[Shown], screen: &Screen, area: Rect) -> String {
        let mut lines: Vec<String> = Vec::new();
        // A device's parameters come together.
        let mut params: Vec<(Uid, Vec<String>)> = Vec::new();
        for shown in shown.iter().filter(|s| mostly_in(s.rect, area)) {
            let Some(part) = shown.within(area).filter(|p| screen.in_sight(p.layer, p.rect)) else { continue };
            let on = part.from.on;
            if let On::Param(track, ParamTarget::Device { device, param }) = on {
                let name = self.0.track(track).and_then(|t| t.param(ParamTarget::Device { device, param })).map_or(String::new(), |p| p.name.clone());
                let text = format!("{param} \"{name}\"");
                match params.iter_mut().find(|(d, _)| *d == device) {
                    Some((_, names)) if names.contains(&text) => {}
                    Some((_, names)) => names.push(text),
                    None => params.push((device, vec![text])),
                }
                continue;
            }
            let mut line = self.on(on);
            if matches!(on, On::Notes(_)) {
                line += &format!(" from {} to {}", pitch(part.to.y), pitch(part.from.y));
            }
            if let (Some(from), Some(to)) = (part.from.beat(), part.to.beat()) {
                line += &format!(", bars {} to {}", self.time(from), self.time(to));
                line += &self.clips(on, from, to).map_or(String::new(), |clips| format!(", with {clips}"));
            }
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
        lines.extend(params.into_iter().map(|(device, names)| format!("parameters of {}: {}", self.device(device), names.join(", "))));
        lines.join("\n")
    }

    /// What is selected, a line each.
    pub fn selection(&self, s: &Selection) -> String {
        let mut lines = Vec::new();
        lines.extend(s.track.map(|id| format!("in front: {}", self.track(id))));
        if s.tracks.len() > 1 {
            lines.push(format!("tracks: {}", listed(s.tracks.iter().map(|id| self.track(*id)))));
        }
        if !s.clips.is_empty() {
            let clip = |id: &Uid| format!("{}{}", self.clip(*id), self.0.clip(*id).map_or(String::new(), |c| format!(" at bar {}, {} beats long", self.time(c.start), c.length)));
            lines.push(format!("clips: {}", listed(s.clips.iter().map(clip))));
        }
        lines.extend(s.editor_clip.map(|id| format!("the Editor shows {} of {}", self.clip(id), self.0.clip_track(id).map_or("no track".into(), |t| self.track(t.id)))));
        lines.extend(s.lane.map(|(track, lane)| format!("lane: {}", self.on(On::Lane(track, lane)))));
        if !s.notes.is_empty() {
            // Several clips' notes, and a sliced clip's, go by ids that only the Editor knows.
            let notes = s.editor_clip.filter(|_| !s.merged_notes).and_then(|id| self.0.clip(id)).map_or(Vec::new(), |c| match &c.content {
                crate::model::ClipContent::Midi(m) if m.slices.is_empty() => m.comped(),
                _ => Vec::new(),
            });
            let note = |id: &u32| match notes.iter().find(|n| n.id == *id) {
                Some(n) => format!("{id} ({} at {} for {} beats)", note_name(n.pitch), n.start, n.length),
                None => id.to_string(),
            };
            lines.push(format!("{} notes: {}", s.notes.len(), listed(s.notes.iter().map(note))));
        }
        if !s.devices.is_empty() {
            lines.push(format!("devices: {}", listed(s.devices.iter().map(|id| self.device(*id)))));
        }
        if let Some(time) = s.time {
            let on = s.time_tracks.iter().map(|id| self.track(*id)).chain(s.time_lanes.iter().map(|(id, lane)| self.on(On::Lane(*id, *lane))));
            lines.push(format!("time: bars {} to {} on {}", self.time(time.start), self.time(time.end), listed(on)));
        }
        if lines.is_empty() {
            lines.push("nothing is selected".into());
        }
        lines.join("\n")
    }
}

/// The pitch a place on a track's notes is at.
fn pitch(y: f32) -> String {
    note_name(y.round().clamp(0.0, 127.0) as u8)
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Context, LayerId, pos2};

    use super::*;
    use crate::model::{ClipKind, Device, Note};
    use crate::report::screen::tests::{App, WINDOW};
    use crate::session::TimeSelection;

    /// A track with a synth and two clips, the first with a note.
    fn song() -> (Project, Uid, [Uid; 2], Uid) {
        let mut project = Project::empty();
        let track = project.add_track("Bass");
        let mut clips = [("Verse", 0.0), ("Hook", 8.0)].map(|(name, start)| {
            let mut clip = project.new_clip(ClipKind::Midi, start, 8.0);
            clip.name = name.into();
            clip
        });
        if let crate::model::ClipContent::Midi(m) = &mut clips[0].content {
            m.notes = vec![Note { id: 7, ..Note::new(36, 2.0, 1.0, 0.8) }];
        }
        let ids = [clips[0].id, clips[1].id];
        let device = Device::create("Polysynth", project.new_id()).unwrap();
        let synth = device.id;
        let t = project.track_mut(track).unwrap();
        t.clips.extend(clips);
        t.devices.push(device);
        (project, track, ids, synth)
    }

    #[test]
    fn a_place_is_told_by_name_id_and_time() {
        let (project, track, [verse, _], synth) = song();
        let words = Words(&project);
        let spot = |on, x, y| words.spot(Spot { on, x, y });
        assert_eq!(spot(On::Track(track), 4.5, 0.5), format!("track {} \"Bass\", bar 2.1.3.00 (beat 4.50), clip {} \"Verse\"", track.0, verse.0));
        assert_eq!(spot(On::Notes(track), 1.0, 59.8), format!("the notes of track {} \"Bass\" at {}, bar 1.2.1.00 (beat 1.00)", track.0, note_name(60)));
        let name = &project.track(track).unwrap().devices[0].params[2].name;
        assert_eq!(spot(On::Param(track, ParamTarget::Device { device: synth, param: 2 }), 0.1, 0.1), format!("parameter 2 \"Polysynth · {name}\" of device {}", synth.0));
        assert_eq!(spot(On::Param(track, ParamTarget::Volume), 0.1, 0.1), format!("the volume of track {} \"Bass\"", track.0));
        assert_eq!(words.track(Uid(999)), "track 999 (gone)");
    }

    #[test]
    fn an_area_tells_the_bars_the_pitches_and_the_parameters_in_it() {
        let (project, track, [_, hook], synth) = song();
        let screen = App::seen(&Context::default());
        let shown = |on, rect, from: (f64, f32), to: (f64, f32)| Shown { view: None, layer: LayerId::background(), rect, from: Spot { on, x: from.0, y: from.1 }, to: Spot { on, x: to.0, y: to.1 } };
        let rect = |x, y, to_x, to_y| Rect::from_min_max(pos2(x, y), pos2(to_x, to_y));
        let knob = |param, x| shown(On::Param(track, ParamTarget::Device { device: synth, param }), rect(x, 500.0, x + 40.0, 540.0), (0.0, 0.0), (1.0, 1.0));
        // The row shows 32 beats, 25 points to each.
        let all = [
            shown(On::Track(track), rect(0.0, 0.0, 800.0, 60.0), (0.0, 0.0), (32.0, 1.0)),
            shown(On::Notes(track), rect(0.0, 400.0, 400.0, 480.0), (0.0, 72.0), (16.0, 32.0)),
            knob(0, 0.0),
            knob(1, 50.0),
            knob(0, 100.0),
        ];
        let words = Words(&project);
        assert_eq!(words.shown(&all, &screen, rect(300.0, 0.0, 400.0, 60.0)), format!("track {} \"Bass\", bars 4.1.1.00 (beat 12.00) to 5.1.1.00 (beat 16.00), with clip {} \"Hook\"", track.0, hook.0));
        let notes = words.shown(&all, &screen, rect(0.0, 400.0, 100.0, 440.0));
        assert!(notes.starts_with(&format!("the notes of track {} \"Bass\" from {} to {}, bars 1.1.1.00", track.0, note_name(52), note_name(72))), "{notes}");
        let params = &project.track(track).unwrap().devices[0].params;
        let knobs = words.shown(&all, &screen, rect(0.0, 490.0, 200.0, 560.0));
        assert_eq!(knobs, format!("parameters of device {} \"Polysynth\": 0 \"{}\", 1 \"{}\"", synth.0, params[0].name, params[1].name));
        assert_eq!(words.shown(&all, &screen, WINDOW).lines().count(), 3, "the parameters in one line, each once");
        // What it only touches isn't in it.
        assert_eq!(words.shown(&all, &screen, rect(0.0, 50.0, 400.0, 480.0)).lines().count(), 1);
    }

    #[test]
    fn what_is_selected_is_told() {
        let (project, track, [verse, _], _) = song();
        let words = Words(&project);
        assert_eq!(words.selection(&Selection::default()), "nothing is selected");
        let selection = Selection {
            track: Some(track),
            clips: [verse].into(),
            editor_clip: Some(verse),
            notes: [7].into(),
            time: Some(TimeSelection { start: 4.0, end: 8.0 }),
            time_tracks: [track].into(),
            ..Default::default()
        };
        let text = words.selection(&selection);
        let expected = [
            format!("in front: track {} \"Bass\"", track.0),
            format!("clips: clip {} \"Verse\" at bar 1.1.1.00 (beat 0.00), 8 beats long", verse.0),
            format!("the Editor shows clip {} \"Verse\" of track {} \"Bass\"", verse.0, track.0),
            format!("1 notes: 7 ({} at 2 for 1 beats)", note_name(36)),
            format!("time: bars 2.1.1.00 (beat 4.00) to 3.1.1.00 (beat 8.00) on track {} \"Bass\"", track.0),
        ];
        assert_eq!(text.lines().collect::<Vec<_>>(), expected);
    }
}
