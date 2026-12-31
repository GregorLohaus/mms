//! What a click shows, and a drag or a long press doesn't, in the whole app: the windows of panels and
//! of devices that come up over what was clicked.

use eframe::App as _;
use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2, Rect, Vec2, pos2, vec2};

use super::App;
use crate::model::{ClipKind, Device, ParamTarget, Uid};
use crate::ui::layout::{Dock, Panel, View};

/// Seconds from one frame to the next.
const FRAME: f64 = 0.02;
/// Longer than egui takes a press for a click.
const LONG: f64 = 1.0;
const SIZE: Vec2 = vec2(1400.0, 900.0);
/// The views in windows, which start hidden.
const FLOATING: [View; 5] = [View::Editor, View::Paint, View::Automation, View::Devices, View::Scope];

/// The app with one view docked, those of `FLOATING` in windows, and a pointer.
struct Desk {
    app: App,
    ctx: egui::Context,
    time: f64,
    modifiers: Modifiers,
    /// What the last frame showed that has a name, and where.
    named: Vec<(String, Rect)>,
}

impl Desk {
    fn new(docked: View) -> Self {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = App::new(&eframe::CreationContext::_new_kittest(ctx.clone()), None);
        app.new_document();
        let layout = app.session.layouts.current_mut();
        let placed: Vec<Panel> = layout.panels().cloned().collect();
        placed.iter().for_each(|p| layout.remove(p));
        layout.place(Panel::View(docked), Dock::Center, Pos2::ZERO);
        for view in FLOATING.into_iter().filter(|v| *v != docked) {
            layout.place(Panel::View(view), Dock::Window, pos2(500.0, 450.0));
        }
        layout.hide_unpinned(&[]);
        Self { app, ctx, time: 0.0, modifiers: Modifiers::NONE, named: Vec::new() }
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.time += FRAME;
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SIZE)), time: Some(self.time), modifiers: self.modifiers, events, ..Default::default() };
        let output = self.ctx.run(input, |ctx| self.app.update(ctx, &mut eframe::Frame::_new_kittest()));
        let nodes = output.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
        self.named = nodes.iter().filter_map(|(_, n)| Some((n.label()?.to_string(), n.bounds()?))).map(|(name, b)| (name, Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)))).collect();
    }

    fn button(&mut self, at: Pos2, pressed: bool) {
        let button = Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: self.modifiers };
        self.frame(vec![button]);
    }

    fn press(&mut self, at: Pos2) {
        self.frame(vec![Event::PointerMoved(at)]);
        self.button(at, true);
        self.frame(vec![]);
    }

    fn release(&mut self, at: Pos2) {
        self.button(at, false);
        self.frame(vec![]);
    }

    fn click(&mut self, at: Pos2) {
        self.press(at);
        self.release(at);
    }

    /// Lets go of what is at `at` only after `LONG`, having looked at it all the while.
    fn long_press(&mut self, at: Pos2) {
        self.press(at);
        for _ in 0..(LONG / FRAME) as usize {
            self.frame(vec![]);
            assert_eq!(self.shown(), [], "while it is held");
        }
        self.release(at);
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.press(from);
        for step in 1..=5 {
            self.frame(vec![Event::PointerMoved(from.lerp(to, step as f32 / 5.0))]);
            assert_eq!(self.shown(), [], "while it is dragged");
        }
        self.release(to);
    }

    /// Lets egui forget the last click, so that the next isn't the second of a double click.
    fn rest(&mut self) {
        self.time += 1.0;
        self.frame(vec![]);
    }

    /// Where what is called `name` is.
    fn find(&mut self, name: &str) -> Rect {
        self.frame(vec![]);
        self.frame(vec![]);
        self.named.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("no {name} among {:?}", self.named.iter().map(|(n, _)| n).collect::<Vec<_>>())).1
    }

    /// The windows in sight.
    fn shown(&self) -> Vec<View> {
        let layout = self.app.session.layouts.current();
        FLOATING.into_iter().filter(|v| layout.window(&Panel::View(*v)).is_some_and(|w| !w.hidden)).collect()
    }

    fn hide(&mut self) {
        self.app.session.layouts.current_mut().hide_unpinned(&[]);
        self.rest();
    }

    /// A long press and a drag of what is at `at` show nothing; a click on it shows `views`, once the
    /// button is let go.
    fn shows(&mut self, at: Pos2, views: &[View]) {
        self.long_press(at);
        assert_eq!(self.shown(), [], "after a long press");
        self.rest();
        self.drag(at, at + vec2(0.0, 12.0));
        assert_eq!(self.shown(), [], "after a drag");
        self.rest();
        self.press(at);
        assert_eq!(self.shown(), [], "pressed");
        self.release(at);
        assert_eq!(self.shown(), views, "clicked");
        self.hide();
    }

    fn add_clip(&mut self, kind: ClipKind, track: usize, start: f64) -> Uid {
        let clip = self.app.project.new_clip(kind, start, 4.0);
        let id = clip.id;
        self.app.project.tracks[track].clips.push(clip);
        self.frame(vec![]);
        id
    }

    /// Where `beat` is on a track in the arranger, both given by their number.
    fn at(&self, track: usize, beat: f64) -> Pos2 {
        let arranger = &self.app.arranger;
        let above: f32 = self.app.project.tracks[..track].iter().map(|t| t.height).sum();
        pos2(arranger.axis.x(beat), arranger.content_rect.top() + above + 24.0)
    }
}

#[test]
fn a_clip_of_each_kind_shows_its_windows_when_it_is_clicked_and_not_when_dragged_or_held() {
    for kind in ClipKind::ALL {
        let mut desk = Desk::new(View::Arranger);
        let id = desk.add_clip(kind, 0, 4.0);
        let views: &[View] = if kind == ClipKind::Animation { &[View::Editor, View::Paint] } else { &[View::Editor] };
        let at = desk.at(0, 6.0);

        desk.long_press(at);
        assert_eq!(desk.shown(), [], "{kind:?} held");
        let selection = &desk.app.session.selection;
        assert!(selection.clips.contains(&id) && selection.editor_clip == Some(id), "it is picked all the same");
        desk.rest();

        desk.press(at);
        assert_eq!(desk.shown(), [], "{kind:?} pressed");
        desk.release(at);
        assert_eq!(desk.shown(), views, "{kind:?} clicked");
        desk.hide();

        desk.modifiers = Modifiers::SHIFT;
        desk.click(at);
        assert_eq!(desk.shown(), [], "added to the selection, or taken out of it");
        desk.modifiers = Modifiers::NONE;
        desk.rest();

        desk.drag(at, desk.at(1, 10.0));
        assert_eq!(desk.shown(), [], "{kind:?} dragged");
        let clip = &desk.app.project.tracks[1].clips[0];
        assert_eq!((clip.id, clip.start), (id, 8.0));
        desk.rest();

        let end = desk.at(1, 12.0) - vec2(2.0, 0.0);
        desk.drag(end, end + vec2(60.0, 0.0));
        assert_eq!(desk.shown(), [], "its end dragged");
        assert!(desk.app.project.tracks[1].clips[0].length > 4.5);
    }
}

#[test]
fn a_clip_looped_by_its_edge_goes_round_in_whole_beats_but_with_option_held() {
    for (kind, free) in [(ClipKind::Audio, false), (ClipKind::Midi, false), (ClipKind::Animation, false), (ClipKind::Video, true)] {
        let mut desk = Desk::new(View::Arranger);
        let id = desk.add_clip(kind, 0, 0.0);
        desk.app.project.clip_mut(id).unwrap().length = 1.0054;
        desk.frame(vec![]);
        if free {
            desk.modifiers = Modifiers::ALT;
        }
        let end = desk.at(0, 1.0054) - vec2(1.0, 20.0);
        desk.drag(end, vec2(desk.at(0, 8.0).x, end.y).to_pos2());
        let clip = desk.app.project.clip(id).unwrap();
        assert_eq!(clip.loop_region, Some((0.0, if free { 1.0054 } else { 1.0 })), "{kind:?}");
        assert!((clip.length - 8.0).abs() < if free { 0.2 } else { 1e-9 }, "{kind:?}: {}", clip.length);
        assert_eq!(desk.app.history.entries().last().unwrap().label, "Loop Clip");
    }
}

#[test]
fn a_window_in_sight_shows_the_clip_dragged_and_stays_where_it_is() {
    let mut desk = Desk::new(View::Arranger);
    let (first, second) = (desk.add_clip(ClipKind::Midi, 0, 0.0), desk.add_clip(ClipKind::Midi, 0, 8.0));
    desk.click(desk.at(0, 2.0));
    assert_eq!((desk.shown(), desk.app.session.selection.editor_clip), (vec![View::Editor], Some(first)));
    // Another is brought in front of it.
    desk.app.session.show_view(View::Scope);
    desk.frame(vec![]);
    let front = |desk: &Desk| desk.ctx.memory(|m| m.layer_ids().filter(|l| l.order == egui::Order::Middle).last());
    let before = front(&desk);
    desk.press(desk.at(0, 10.0));
    for x in [11.0, 12.0, 14.0] {
        desk.frame(vec![Event::PointerMoved(desk.at(0, x))]);
    }
    assert_eq!(desk.app.session.selection.editor_clip, Some(second), "while it is dragged");
    desk.release(desk.at(0, 14.0));
    assert_eq!((desk.shown(), front(&desk)), (vec![View::Editor, View::Scope], before));
    assert_eq!(desk.app.project.tracks[0].clips[1].start, 12.0);
}

#[test]
fn a_double_click_shows_the_clip_it_is_on_or_makes() {
    let mut desk = Desk::new(View::Arranger);
    desk.add_clip(ClipKind::Midi, 0, 4.0);
    for at in [desk.at(0, 6.0), desk.at(1, 6.0)] {
        desk.click(at);
        desk.click(at);
        assert_eq!(desk.shown(), [View::Editor]);
        desk.hide();
    }
    assert_eq!(desk.app.project.tracks[1].clips.len(), 1);
}

#[test]
fn keys_and_notes_of_the_piano_roll_are_heard_on_the_clips_track_while_they_are_held() {
    let mut desk = Desk::new(View::Editor);
    let clip = desk.add_clip(ClipKind::Midi, 1, 0.0);
    let track = desk.app.project.tracks[1].id;
    desk.app.session.selection.select_clip(clip, false);
    desk.app.session.selection.editor_clip = Some(clip);
    // Live notes would go elsewhere.
    desk.app.session.selection.track = Some(desk.app.project.tracks[0].id);
    let (keys, notes) = (desk.find("Piano keys"), desk.find("Notes"));
    let key = |desk: &Desk| desk.app.key_note.map(|(on, pitch)| {
        assert_eq!(on, track);
        pitch
    });
    let quiet = |desk: &mut Desk| {
        for _ in 0..10 {
            desk.frame(vec![]);
        }
        assert_eq!(key(desk), None, "let go");
    };

    // A key, then the ones dragged over, higher up.
    desk.press(keys.center());
    let low = key(&desk).expect("the key pressed");
    for _ in 0..20 {
        desk.frame(vec![]);
        assert_eq!(key(&desk), Some(low), "as long as it is held");
    }
    desk.frame(vec![Event::PointerMoved(keys.center() - vec2(0.0, 60.0))]);
    desk.frame(vec![]);
    let high = key(&desk).expect("the key dragged to");
    assert!(high > low);
    desk.release(keys.center() - vec2(0.0, 60.0));
    quiet(&mut desk);

    // A note clicked with the pen is heard for a moment after, on the row it is drawn on.
    desk.rest();
    desk.app.session.tool = crate::session::Tool::Pen;
    let at = pos2(notes.left() + 40.0, keys.center().y);
    desk.click(at);
    assert_eq!(key(&desk), Some(low));
    quiet(&mut desk);
    let drawn = |desk: &Desk| {
        let Some(crate::model::ClipContent::Midi(m)) = desk.app.project.clip(clip).map(|c| &c.content) else { panic!("no notes") };
        m.notes.iter().map(|n| n.pitch).collect::<Vec<_>>()
    };
    assert_eq!(drawn(&desk), [low]);

    // Dragged up it is heard where it has got to.
    desk.rest();
    desk.app.session.tool = crate::session::Tool::Pointer;
    desk.press(at);
    assert_eq!(key(&desk), Some(low));
    desk.frame(vec![Event::PointerMoved(at - vec2(0.0, 30.0))]);
    desk.frame(vec![Event::PointerMoved(at - vec2(0.0, 60.0))]);
    desk.frame(vec![]);
    let moved = key(&desk).expect("the note dragged");
    assert!(moved > low);
    assert_eq!(drawn(&desk), [moved]);
    desk.release(at - vec2(0.0, 60.0));
    quiet(&mut desk);

    // Out of sight, nothing goes on sounding.
    desk.press(keys.center());
    assert_eq!(key(&desk), Some(low));
    desk.app.session.selection = Default::default();
    desk.app.session.selection.editor_clip = None;
    desk.frame(vec![]);
    desk.frame(vec![]);
    assert_eq!(key(&desk), None);
}

#[test]
fn a_track_and_a_lane_in_the_arranger_show_their_windows_when_clicked() {
    let mut desk = Desk::new(View::Arranger);
    let track = &mut desk.app.project.tracks[0];
    track.name = "Lead".into();
    track.ensure_lane(ParamTarget::Volume);
    track.automation_open = true;
    let name = desk.find("Lead").left_top() + vec2(60.0, 24.0);
    desk.shows(name, &[View::Devices]);
    let lane = name + vec2(0.0, desk.app.project.tracks[0].height);
    desk.shows(lane, &[View::Automation]);
    desk.shows(pos2(desk.at(0, 6.0).x, lane.y), &[View::Automation]);
    let master = desk.find("Master").left_top() + vec2(60.0, 12.0);
    desk.shows(master, &[View::Devices]);
}

#[test]
fn a_strip_of_the_mixer_shows_its_devices_when_clicked() {
    let mut desk = Desk::new(View::Mixer);
    desk.app.project.tracks[0].name = "Lead".into();
    for strip in ["Strip of Lead", "Strip of the master"] {
        let strip = desk.find(strip);
        desk.shows(strip.left_top() + vec2(40.0, 6.0), &[View::Devices]);
    }
}

#[test]
fn a_slot_of_the_launcher_shows_its_clip_when_clicked_for_it() {
    let mut desk = Desk::new(View::Launcher);
    let track = desk.app.project.tracks[0].id;
    for kind in ClipKind::ALL {
        let mut clip = desk.app.project.new_clip(kind, 0.0, 4.0);
        clip.name = "Loop".into();
        desk.app.project.set_slot(track, 0, clip);
        let slot = desk.find("Slot Loop").center();
        desk.modifiers = Modifiers::SHIFT;
        desk.shows(slot, if kind == ClipKind::Animation { &[View::Editor, View::Paint] } else { &[View::Editor] });
        desk.modifiers = Modifiers::NONE;
        desk.click(slot);
        assert_eq!(desk.shown(), [], "launched");
        desk.rest();
    }
}

#[test]
fn a_devices_editor_opens_when_its_button_is_clicked() {
    let mut desk = Desk::new(View::Devices);
    let id = desk.app.project.new_id();
    let device = Device::create("Drum Machine", id).unwrap();
    let track = &mut desk.app.project.tracks[0];
    track.devices.push(device);
    desk.app.session.selection.track = Some(track.id);
    let button = desk.find("Editor").center();
    desk.long_press(button);
    desk.rest();
    desk.drag(button, button + vec2(0.0, 60.0));
    desk.rest();
    desk.press(button);
    assert!(desk.app.session.synth_editors.is_empty());
    desk.release(button);
    assert!(desk.app.session.synth_editors.contains(&id));

    // In it, the sound of a pad.
    let pads = |desk: &Desk| desk.app.session.pad_editors.len();
    desk.rest();
    let pad = desk.find("Snare").center();
    desk.long_press(pad);
    desk.click(pad);
    assert_eq!(pads(&desk), 0);
    desk.press(pad);
    assert_eq!(pads(&desk), 0);
    desk.release(pad);
    assert_eq!(pads(&desk), 1, "clicked twice");
}

/// The devices on the first track, by their names.
fn chain(desk: &Desk) -> Vec<String> {
    desk.app.project.tracks[0].devices.iter().map(|d| d.name.clone()).collect()
}

fn with_devices(names: &[&str]) -> Desk {
    let mut desk = Desk::new(View::Devices);
    for name in names {
        let id = desk.app.project.new_id();
        desk.app.project.tracks[0].devices.push(Device::create(name, id).unwrap());
    }
    desk.app.session.selection.track = Some(desk.app.project.tracks[0].id);
    desk.frame(vec![]);
    desk
}

#[test]
fn a_devices_name_clicked_puts_another_in_its_place_and_dragged_moves_it() {
    let mut desk = with_devices(&["EQ", "Limiter"]);
    let title = |desk: &mut Desk, k: usize| {
        desk.frame(vec![]);
        desk.frame(vec![]);
        desk.named.iter().filter(|(name, _)| name == "Title").nth(k).unwrap().1.center()
    };
    let first = title(&mut desk, 0);
    let was = desk.app.project.tracks[0].devices.clone();
    desk.click(first);
    assert_eq!(desk.app.session.selection.devices, [was[0].id].into(), "it is picked too");
    for key in "Gate".chars() {
        desk.frame(vec![Event::Text(key.to_string())]);
    }
    let enter = |pressed| Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
    let steps = desk.app.history.entries().len();
    desk.frame(vec![enter(true)]);
    desk.frame(vec![enter(false)]);
    desk.frame(vec![]);
    assert_eq!(chain(&desk), ["Gate", "Limiter"]);
    assert_eq!(desk.app.history.entries()[steps..].iter().map(|e| e.label.as_str()).collect::<Vec<_>>(), ["Replace EQ with Gate"]);
    desk.app.call_tool(&desk.ctx.clone(), "edit", serde_json::from_str("{\"action\": \"undo\"}").unwrap(), "tester").unwrap();
    desk.frame(vec![]);
    assert!(desk.app.project.tracks[0].devices == was, "and undone it is as it was");
    desk.rest();

    // Dragged past the other one it moves there, and nothing opens.
    let (from, to) = (title(&mut desk, 0), desk.find("Limiter"));
    desk.drag(from, pos2(to.right() + 4.0, to.center().y));
    assert_eq!(chain(&desk), ["Limiter", "EQ"]);
    assert!(!crate::ui::widgets::popup_open(&desk.ctx));
}

#[test]
fn an_empty_chain_has_a_card_to_add_to_and_one_with_devices_a_line_at_its_end() {
    use crate::model::Branch;
    let mut desk = with_devices(&["Band Split"]);
    let split = desk.app.project.tracks[0].devices[0].id;
    desk.app.session.show_output(Branch { source: split, output: 1 });
    let add = |desk: &mut Desk, at: Pos2, name: &str| {
        desk.click(at);
        desk.frame(name.chars().map(|c| Event::Text(c.to_string())).collect());
        desk.frame(vec![Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
        desk.frame(vec![]);
        desk.rest();
    };
    let empty = desk.find("Place for a chain's first device").center();
    add(&mut desk, empty, "Gate");
    let gate = desk.find("Gate");
    assert!(!desk.named.iter().any(|(name, _)| name == "Place for a chain's first device"), "it has one now");
    add(&mut desk, gate.right_center() - vec2(1.0, 0.0), "Limiter");
    let track = &desk.app.project.tracks[0];
    let on_mid: Vec<&str> = track.chain(Some(Branch { source: split, output: 1 })).iter().map(|i| track.devices[*i].name.as_str()).collect();
    assert_eq!(on_mid, ["Gate", "Limiter"]);
}

#[test]
fn a_devices_outputs_are_mixed_on_their_card_whose_question_mark_answers() {
    let mut desk = with_devices(&["Band Split", "Limiter"]);
    let mix = crate::model::split::MIX;
    let mute = desk.find("Band 1 Mute").center();
    desk.click(mute);
    let on = |desk: &Desk, param: usize| desk.app.project.tracks[0].devices[0].params[param].value >= 0.5;
    assert!(on(&desk, mix.mute(0)) && !on(&desk, mix.mute(1)));
    desk.rest();
    let solo = desk.find("Band 1 Solo").center();
    desk.click(solo);
    assert!(on(&desk, mix.solo(0)));
    desk.rest();
    // Pointed at or clicked, also near the line where another device is added.
    let mark = desk.find("What this does");
    let says = |desk: &Desk| desk.ctx.memory(|m| m.layer_ids().any(|l| l.order == egui::Order::Tooltip && m.areas().is_visible(&l)));
    let places = [mark.center(), pos2(mark.right() - 6.0, mark.center().y)];
    let leave = |desk: &mut Desk| {
        desk.frame(vec![Event::PointerMoved(pos2(5.0, 5.0))]);
        desk.rest();
        assert!(!says(desk), "left");
    };
    for at in places {
        desk.frame(vec![Event::PointerMoved(at)]);
        assert!(!says(&desk));
        for _ in 0..60 {
            desk.frame(vec![]);
        }
        assert!(says(&desk), "pointed at {at:?} for a while");
        leave(&mut desk);
    }
    for at in places {
        desk.click(at);
        assert!(says(&desk), "clicked at {at:?}");
        leave(&mut desk);
    }
}

#[test]
fn a_chain_is_muted_and_soloed_at_its_row_and_a_pad_on_it_in_one_step_each() {
    for (name, output) in [("Audio Layer", "Layer 1"), ("Instrument Layer", "Layer 1"), ("Band Split", "Band 1"), ("Drum Machine", "Pad 1")] {
        let mut desk = with_devices(&[name]);
        let device = desk.app.project.tracks[0].devices[0].id;
        let mix = desk.app.project.tracks[0].devices[0].output_mix().unwrap();
        if name == "Drum Machine" {
            desk.app.session.open_editor(device, None);
            desk.rest();
        }
        for (what, param, unheard) in [("Mute", mix.mute(0), 0), ("Solo", mix.solo(0), 1)] {
            let switch = format!("{output} {what}");
            desk.find(&switch);
            // At its row, on the card of the mix, and on the pad in the editor.
            let places: Vec<Rect> = desk.named.iter().filter(|(n, _)| *n == switch).map(|(_, r)| *r).collect();
            assert_eq!(places.len(), if name == "Drum Machine" { 3 } else { 2 }, "{switch} of {name}");
            for at in places {
                let before = desk.app.project.clone();
                let steps = desk.app.history.entries().len();
                desk.click(at.center());
                desk.rest();
                let heard = |desk: &Desk| desk.app.project.tracks[0].heard_outputs(0, 0.0).unwrap();
                assert!(desk.app.project != before, "{switch} of {name} at {at:?}");
                assert!(desk.app.project.tracks[0].devices[0].params[param].value >= 0.5 && !heard(&desk)[unheard]);
                assert_eq!(desk.app.history.entries().len(), steps + 1);
                assert_eq!(desk.app.history.entries().last().unwrap().label, format!("Set {switch}"));
                assert!(desk.app.session.open_outputs.is_empty(), "the row itself wasn't clicked");
                desk.app.undo();
                desk.rest();
                assert!(desk.app.project == before && heard(&desk)[unheard], "undone");
            }
        }
    }
}

#[test]
fn a_view_moves_to_another_panel_that_has_it_when_that_is_clicked() {
    let mut desk = Desk::new(View::Arranger);
    let (tabs, alone) = (Panel::Tabs("Detail".into()), Panel::View(View::Mixer));
    desk.app.session.tabbed_panels[0].tabs = vec![View::Mixer, View::Devices];
    let layout = desk.app.session.layouts.current_mut();
    layout.place(alone.clone(), Dock::Center, Pos2::ZERO);
    layout.place(tabs.clone(), Dock::Right, Pos2::ZERO);
    let home = |desk: &Desk| desk.app.session.view_homes()[&View::Mixer].clone();
    let other = if home(&desk) == alone.key() { tabs } else { alone };
    let at = if other.key() == "Detail" { pos2(SIZE.x - 60.0, 600.0) } else { pos2(300.0, 700.0) };
    desk.press(at);
    assert_ne!(home(&desk), other.key(), "pressed");
    desk.release(at);
    assert_eq!(home(&desk), other.key());
}

/// A second of a rising tone, as a file in a folder of its own.
fn tone(name: &str) -> std::path::PathBuf {
    let folder = std::env::temp_dir().join(format!("mms-tone-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("Tone.wav");
    let sound: Vec<f32> = (0..48000).map(|i| i as f32 / 48000.0).map(|t| (std::f32::consts::TAU * (200.0 + 400.0 * t) * t).sin() * (0.2 + 0.5 * t)).collect();
    crate::audio_data::write_wav(&path, 48000, &sound, &sound).unwrap();
    path
}

impl Desk {
    /// An audio clip of all of `file`, a second long, on the first track.
    fn add_file(&mut self, file: &std::path::Path, start: f64) -> Uid {
        let project = &mut self.app.project;
        let clip = project.media_clip(file, start, 1.0 / project.seconds_per_beat()).unwrap();
        let id = clip.id;
        project.tracks[0].clips.push(clip);
        self.frame(vec![]);
        id
    }

    /// Goes on until `done`, which takes other threads.
    fn until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        for _ in 0..1000 {
            self.frame(vec![]);
            if done(&self.app) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("{what} never came: {:?}", self.app.session.status.as_ref().map(|s| &s.0));
    }

    fn key(&mut self, key: egui::Key, modifiers: Modifiers) {
        self.modifiers = modifiers;
        self.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
        self.modifiers = Modifiers::NONE;
        self.frame(vec![]);
    }

    /// The first track with `device` on it, its editor open.
    fn open(&mut self, device: &str) -> Uid {
        let id = self.app.project.new_id();
        self.app.project.tracks[0].devices.push(Device::create(device, id).unwrap());
        self.app.session.open_editor(id, None);
        (0..3).for_each(|_| self.frame(vec![]));
        id
    }

    fn device(&self, id: Uid) -> &Device {
        self.app.project.tracks[0].devices.iter().find(|d| d.id == id).unwrap()
    }
}

/// The sound of a file, on the left.
fn sound(path: &std::path::Path) -> Vec<f32> {
    crate::audio_data::decode(path, 48000).unwrap().left.clone()
}

/// How far apart two sounds as long as each other are at most, but for their ends, which are eased
/// into and out of each time they are played.
fn differ(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).skip(80).take(a.len() - 160).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max)
}

#[test]
fn a_clip_dropped_on_a_devices_editor_is_its_sample_and_stays_where_it_was() {
    let file = tone("drop");
    let mut desk = Desk::new(View::Arranger);
    let id = desk.add_file(&file, 1.0);
    let length = desk.app.project.clip(id).unwrap().length;
    let from = desk.at(0, 1.0 + length / 2.0);

    // A pad of a Drum Machine gets the file itself, as the clip plays all of it.
    let drums = desk.open("Drum Machine");
    let pad = desk.find("Snare").center();
    assert!(desk.app.arranger.content_rect.contains(pad), "the window is over the clips");
    let index = desk.device(drums).samples.len();
    assert!(index > 0);
    desk.drag(from, pad);
    desk.until("the pad's sample", |app| app.project.tracks[0].devices[0].samples.iter().flatten().any(|m| m.path.as_deref() == Some(&*file)));
    let there = |desk: &Desk| desk.app.project.tracks.iter().flat_map(|t| t.clips.iter().map(|c| (t.id, c.id, c.start))).collect::<Vec<_>>();
    let before = vec![(desk.app.project.tracks[0].id, id, 1.0)];
    assert_eq!(there(&desk), before, "it stays");
    desk.app.session.close_editor(drums, None);
    desk.rest();

    // Cut to its second half, turned down and dropped as slices, it is that alone.
    let half = length / 2.0;
    let clip = desk.app.project.clip_mut(id).unwrap();
    (clip.offset, clip.length) = (half, half);
    if let crate::model::ClipContent::Audio(m) = &mut clip.content {
        m.gain = 0.5;
    }
    let sampler = desk.open("Sampler");
    desk.app.project.tracks[0].devices.iter_mut().find(|d| d.id == sampler).unwrap().sampler.as_mut().unwrap().slices = true;
    let onto = desk.find("Load Loop…").center_bottom() + vec2(0.0, 60.0);
    let from = desk.at(0, 1.0 + half / 2.0);
    // Dragged as a copy, no copy is left behind either.
    desk.modifiers = Modifiers::COMMAND;
    desk.drag(from, onto);
    desk.modifiers = Modifiers::NONE;
    let loaded = |app: &App| app.project.tracks[0].devices.last().and_then(|d| d.sampler.as_ref()).and_then(|s| s.slicing.media.as_ref()).and_then(|m| m.path.clone());
    desk.until("the loop", |app| loaded(app).is_some());
    let made = loaded(&desk.app).unwrap();
    assert_eq!(made.file_name().unwrap(), "Tone.wav");
    let (made, whole) = (sound(&made), sound(&file));
    assert_eq!(made.len(), 24000);
    let expected: Vec<f32> = whole[24000..].iter().map(|s| s * 0.5).collect();
    assert!(differ(&made, &expected) < 0.01, "{}", differ(&made, &expected));
    assert_eq!(there(&desk), before);

    // On the map of its zones, the key it is dropped on is its own.
    let device = desk.app.project.tracks[0].devices.iter_mut().find(|d| d.id == sampler).unwrap();
    device.sampler.as_mut().unwrap().slices = false;
    desk.find("Zones");
    // Its tab is called so too, and the list beside it.
    let map = desk.named.iter().filter(|(n, _)| n == "Zones").map(|n| n.1).max_by(|a, b| a.area().total_cmp(&b.area())).unwrap();
    desk.rest();
    desk.drag(from, map.center());
    desk.until("the zone", |app| app.project.tracks[0].devices.last().and_then(|d| d.sampler.as_ref()).is_some_and(|s| s.zones.len() == 1));
    assert_eq!(there(&desk), before);
}

#[test]
fn notes_are_not_dropped_as_a_sample() {
    let mut desk = Desk::new(View::Arranger);
    let id = desk.add_clip(ClipKind::Midi, 0, 1.0);
    desk.open("Drum Machine");
    let pad = desk.find("Snare").center();
    desk.drag(desk.at(0, 3.0), pad);
    (0..5).for_each(|_| desk.frame(vec![]));
    assert!(desk.app.project.tracks[0].devices[0].samples.iter().all(Option::is_none));
    assert_eq!(desk.app.project.tracks[0].clips.iter().map(|c| (c.id, c.start)).collect::<Vec<_>>(), [(id, 1.0)]);
}

#[test]
fn a_clips_slices_join_into_one_that_sounds_as_they_did() {
    let file = tone("join");
    let mut desk = Desk::new(View::Arranger);
    let id = desk.add_file(&file, 1.0);
    let track = desk.app.project.tracks[0].id;
    let clip = desk.app.project.clip_mut(id).unwrap();
    let length = clip.length;
    let slices = clip.content.slices_mut();
    slices.cut(length / 4.0, (0.0, length)).unwrap();
    slices.cut(length / 2.0, (0.0, length)).unwrap();
    // The middle one backwards: none plays on from the one before it.
    let middle = slices.at(length * 0.4).unwrap().id;
    slices.flip(middle);
    clip.set_fades(Some(length / 8.0), None);
    if let crate::model::ClipContent::Audio(m) = &mut clip.content {
        m.gain = 0.5;
    }
    desk.rest();
    // What the clip is heard as, before and after.
    let heard = |desk: &mut Desk| {
        let clip = desk.app.project.tracks[0].clips[0].id;
        let mut sample = crate::clip_sample::Sample::start(&desk.app.project, clip, &mut desk.app.video).unwrap();
        loop {
            if let Some(made) = sample.poll(&mut desk.app.audio.plugins, &mut desk.app.video, &desk.app.waker) {
                return sound(&made.unwrap());
            }
            desk.frame(vec![]);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let before = heard(&mut desk);
    let was = desk.app.project.clone();
    let selection = &mut desk.app.session.selection;
    selection.time = Some(crate::session::TimeSelection { start: 1.0, end: 1.0 + length });
    selection.time_tracks = [track].into();
    desk.app.session.focus = crate::session::Focus::Arranger;
    desk.rest();
    let steps = desk.app.history.entries().len();
    desk.key(egui::Key::J, Modifiers::COMMAND);
    desk.until("the joined clip", |app| app.project.tracks[0].clips[0].content.slices().is_empty());
    desk.frame(vec![]);
    let clip = &desk.app.project.tracks[0].clips[0];
    assert_eq!((clip.start, clip.length, clip.fades()), (1.0, length, (length / 8.0, 0.0)), "its fade is still its own to set");
    let labels: Vec<_> = desk.app.history.entries()[steps - 1..].iter().map(|e| e.label.clone()).collect();
    assert_eq!(labels[1..], ["Join Slices"], "one step after {}", labels[0]);
    let after = heard(&mut desk);
    assert!(differ(&before, &after) < 0.01, "{}", differ(&before, &after));
    let _ = desk.app.go_to_step(steps - 1);
    desk.frame(vec![]);
    assert_eq!(desk.app.project.tracks[0].clips, was.tracks[0].clips, "taken back at once");

    // A part of the one open on its own: the clip made of that part is open then.
    let selection = &mut desk.app.session.selection;
    selection.editor_clip = Some(id);
    selection.time = Some(crate::session::TimeSelection { start: 1.0, end: 1.0 + length * 0.6 });
    selection.time_tracks = [track].into();
    desk.app.session.focus = crate::session::Focus::Arranger;
    desk.key(egui::Key::J, Modifiers::COMMAND);
    desk.until("the part joined", |app| app.project.tracks[0].clips.len() == 2);
    let part = desk.app.project.tracks[0].clips.iter().find(|c| c.start == 1.0).map(|c| c.id);
    assert_eq!(desk.app.session.selection.editor_clip, part);
}

#[test]
fn a_drag_with_its_keys_held_sets_how_loud_a_clip_is_and_nothing_else() {
    let file = tone("gain");
    let mut desk = Desk::new(View::Arranger);
    let id = desk.add_file(&file, 1.0);
    let other = desk.add_file(&file, 5.0);
    desk.app.arranger.axis.px_per_beat = 80.0;
    desk.rest();
    let keys = Modifiers::COMMAND | Modifiers::SHIFT;
    let drag = |desk: &mut Desk, beat: f64, up: f32| {
        let from = desk.at(0, beat);
        desk.modifiers = keys;
        desk.drag(from, from - vec2(-40.0, up));
        desk.modifiers = Modifiers::NONE;
        desk.rest();
    };
    let gain = |desk: &Desk, id: Uid| desk.app.project.clip(id).unwrap().gain_db(None).unwrap();
    let near = |a: f32, b: f32| (a - b).abs() < 0.01;
    let steps = desk.app.history.entries().len();
    drag(&mut desk, 2.0, 15.0);
    assert!(near(gain(&desk, id), 3.0) && near(gain(&desk, other), 0.0), "{}", gain(&desk, id));
    let clips: Vec<_> = desk.app.project.tracks[0].clips.iter().map(|c| (c.id, c.start, c.offset)).collect();
    assert_eq!(clips, [(id, 1.0, 0.0), (other, 5.0, 0.0)], "it stays, and none is copied");
    assert!(desk.app.history.entries()[steps..].iter().filter(|e| e.label == "Clip Gain").count() == 1);

    // Both picked: by as much each, as far down as nothing.
    desk.app.session.selection.clips = [id, other].into();
    drag(&mut desk, 2.0, -10.0);
    assert!(near(gain(&desk, id), 1.0) && near(gain(&desk, other), -2.0));
    drag(&mut desk, 2.0, -700.0);
    let silent = |id: Uid| matches!(&desk.app.project.clip(id).unwrap().content, crate::model::ClipContent::Audio(m) if m.gain == 0.0);
    assert!(silent(id) && silent(other));

    // In a sliced one the slice under the pointer.
    let clip = desk.app.project.clip_mut(id).unwrap();
    clip.set_gain_db(None, 0.0);
    assert!(clip.cut_slice(1.0));
    desk.app.session.selection.clips = [id].into();
    desk.rest();
    drag(&mut desk, 2.5, 20.0);
    let slices = desk.app.project.clip(id).unwrap().content.slices();
    let slices: Vec<f32> = slices.iter().map(|s| crate::model::gain::db(s.gain)).collect();
    assert!(near(slices[0], 0.0) && near(slices[1], 4.0) && near(gain(&desk, id), 0.0), "{slices:?}");
}

#[test]
fn a_clip_slips_over_what_it_plays_with_shift_held_and_stays_where_it_is() {
    let file = tone("slip");
    let mut desk = Desk::new(View::Arranger);
    let (id, other) = (desk.add_file(&file, 1.0), desk.add_file(&file, 5.0));
    let length = desk.app.project.clip(id).unwrap().length;
    assert_eq!(length, 2.0, "a second at 120 BPM");
    for (id, offset, cut) in [(id, 0.5, 1.0), (other, 1.0, 1.0)] {
        let clip = desk.app.project.clip_mut(id).unwrap();
        (clip.offset, clip.length) = (offset, cut);
    }
    desk.app.arranger.axis.px_per_beat = 100.0;
    desk.app.session.grid = crate::session::Grid::Fixed(0.25);
    desk.rest();
    for _ in 0..1000 {
        if desk.app.video.info(&file).is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let drag = |desk: &mut Desk, beat: f64, by: f32, keys: Modifiers| {
        let from = desk.at(0, beat);
        desk.modifiers = keys;
        desk.drag(from, from + vec2(by, 6.0));
        desk.modifiers = Modifiers::NONE;
        desk.rest();
    };
    let placed = |desk: &Desk| desk.app.project.tracks[0].clips.iter().map(|c| (c.start, c.length, (c.offset * 1000.0).round() / 1000.0)).collect::<Vec<_>>();
    let steps = desk.app.history.entries().len();
    // To the left, later in the file: by the grid.
    drag(&mut desk, 1.5, -28.0, Modifiers::SHIFT);
    assert_eq!(placed(&desk), [(1.0, 1.0, 0.75), (5.0, 1.0, 1.0)]);
    assert_eq!(desk.app.history.entries()[steps..].iter().filter(|e| e.label == "Slip Clip").count(), 1);
    drag(&mut desk, 1.5, -10.0, Modifiers::SHIFT | Modifiers::ALT);
    assert_eq!(placed(&desk)[0].2, 0.85, "freely");
    // Both, each as far as its file goes.
    desk.app.session.selection.clips = [id, other].into();
    drag(&mut desk, 1.5, 90.0, Modifiers::SHIFT | Modifiers::ALT);
    assert_eq!(placed(&desk), [(1.0, 1.0, 0.0), (5.0, 1.0, 0.1)]);
    drag(&mut desk, 1.5, -95.0, Modifiers::SHIFT | Modifiers::ALT);
    assert_eq!(placed(&desk), [(1.0, 1.0, 0.95), (5.0, 1.0, 1.0)]);
    // A click with it held still picks.
    desk.app.session.selection.clips = [id].into();
    desk.modifiers = Modifiers::SHIFT;
    desk.click(desk.at(0, 5.5));
    desk.modifiers = Modifiers::NONE;
    assert_eq!(desk.app.session.selection.clips, [id, other].into());
}

#[test]
fn a_clips_ends_have_fade_handles_in_the_arranger_that_leave_its_edges_free() {
    let file = tone("fades");
    let mut desk = Desk::new(View::Arranger);
    let (id, other) = (desk.add_file(&file, 1.0), desk.add_file(&file, 5.0));
    desk.app.arranger.axis.px_per_beat = 100.0;
    desk.app.session.grid = crate::session::Grid::Fixed(0.25);
    let looped = desk.app.project.clip_mut(id).unwrap();
    looped.set_loop(Some((0.0, 1.0)));
    desk.rest();
    // Just inside of its ends, under its title: at the top of its row, `at` pixels from beat `beat`.
    let handle = |desk: &Desk, beat: f64, at: f32| {
        let middle = desk.at(0, beat);
        let half = desk.app.project.tracks[0].height / 2.0;
        pos2(middle.x + at, middle.y - half + 14.0 + 7.0)
    };
    let drag = |desk: &mut Desk, from: Pos2, by: f32| {
        desk.drag(from, from + vec2(by, 0.0));
        desk.rest();
    };
    let fades = |desk: &Desk, id: Uid| desk.app.project.clip(id).map(|c| (c.end_fades(), c.loop_fades)).unwrap();
    let steps = desk.app.history.entries().len();
    let from = handle(&desk, 1.0, 12.0);
    drag(&mut desk, from, 48.0);
    assert_eq!(fades(&desk, id), ((0.5, 0.0), (0.0, 0.0)), "on the grid, at its end and not in its loop");
    assert_eq!(desk.app.history.entries()[steps..].iter().filter(|e| e.label == "Fade").count(), 1);
    let clip = desk.app.project.clip(id).unwrap();
    assert_eq!((clip.start, clip.length), (1.0, 2.0));

    // Both picked: by as much each, and never into the other fade.
    desk.app.session.selection.clips = [id, other].into();
    let from = handle(&desk, 3.0, -12.0);
    drag(&mut desk, from, -75.0);
    assert_eq!((fades(&desk, id).0, fades(&desk, other).0), ((0.5, 0.75), (0.0, 0.75)));
    let from = handle(&desk, 2.25, 0.0);
    drag(&mut desk, from, -120.0);
    assert_eq!((fades(&desk, id).0, fades(&desk, other).0), ((0.5, 1.5), (0.0, 2.0)));

    // At the edge itself it is trimmed.
    desk.app.session.selection.clips = [other].into();
    let from = handle(&desk, 5.0, 2.0) + vec2(0.0, 30.0);
    drag(&mut desk, from, 50.0);
    assert_eq!(desk.app.project.clip(other).unwrap().start, 5.5);
}

#[test]
fn the_editors_timeline_is_the_arrangers_time_wherever_its_window_is() {
    let mut desk = Desk::new(View::Arranger);
    let id = desk.add_clip(ClipKind::Midi, 0, 4.0);
    desk.click(desk.at(0, 6.0));
    assert_eq!(desk.app.session.selection.editor_clip, Some(id));
    desk.app.session.clip_view = crate::session::ClipView::Timeline;
    let scroll = desk.app.arranger.axis.scroll;
    let mut seen = Vec::new();
    for at in [pos2(300.0, 300.0), pos2(700.0, 420.0)] {
        desk.app.session.layouts.current_mut().place(Panel::View(View::Editor), Dock::Window, at);
        desk.app.session.layouts.current_mut().window_mut(&Panel::View(View::Editor)).unwrap().rect = [at.x, at.y, 600.0, 300.0];
        desk.ctx.memory_mut(|m| *m = Default::default());
        desk.app.session.show_view(View::Editor);
        (0..5).for_each(|_| desk.frame(vec![]));
        let (axis, arranger) = (desk.app.editor.timeline_axis(), &desk.app.arranger.axis);
        assert_eq!((axis.scroll, axis.px_per_beat), (arranger.scroll, arranger.px_per_beat), "at {at:?}");
        assert_eq!(arranger.scroll, scroll, "and the arranger stays where it is");
        seen.push(axis.left);
    }
    assert!((seen[0] - seen[1]).abs() > 100.0, "the window was moved: {seen:?}");

    // Docked under the arranger, each beat is under the same one there.
    desk.app.session.layouts.current_mut().place(Panel::View(View::Editor), Dock::Bottom, Pos2::ZERO);
    (0..5).for_each(|_| desk.frame(vec![]));
    let (axis, arranger) = (desk.app.editor.timeline_axis(), &desk.app.arranger.axis);
    assert!((axis.x(6.0) - arranger.x(6.0)).abs() < 1.0, "{} under {}", axis.x(6.0), arranger.x(6.0));
}

/// The Nebula beside the arranger, with a kick, a hat and a note in the browser's folder.
struct Sky {
    desk: Desk,
    folder: std::path::PathBuf,
    before: crate::config::Settings,
    _alone: std::sync::MutexGuard<'static, ()>,
}

impl Sky {
    fn new(name: &str) -> Self {
        use crate::nebula::tests::{folder, write};
        // The settings are all tests' own.
        static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
        let folder = folder(name);
        for (file, kind) in [("low.wav", crate::nebula::Kind::Kick), ("high.wav", crate::nebula::Kind::Hat), ("long.wav", crate::nebula::Kind::Note)] {
            write(&folder.join(file), kind, 0);
        }
        let before = crate::config::settings();
        crate::config::edit_settings(|s| s.browser_folders = vec![folder.clone()]);
        let mut desk = Desk::new(View::Arranger);
        desk.app.session.layouts.current_mut().place(Panel::View(View::Nebula), Dock::Right, Pos2::ZERO);
        let mut sky = Self { desk, folder, before, _alone: alone };
        sky.wait(3);
        sky
    }

    /// Until there are `count` points.
    fn wait(&mut self, count: usize) {
        let began = std::time::Instant::now();
        loop {
            self.desk.frame(vec![]);
            let cloud = self.desk.app.nebula.nebula.cloud();
            if cloud.stars.len() == count && cloud.left == 0 {
                break;
            }
            assert!(began.elapsed().as_secs() < 60, "{} points", cloud.stars.len());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        self.desk.frame(vec![]);
    }

    fn at(&self, file: &str) -> Pos2 {
        self.desk.app.nebula.seen_at(&self.folder.join(file)).unwrap()
    }

    /// A place in the cloud with no point near.
    fn empty(&self) -> Pos2 {
        let points = ["low.wav", "high.wav", "long.wav"].map(|f| self.at(f));
        let graph = self.desk.app.nebula.graph().shrink(30.0);
        let places = (0..100).map(|i| graph.lerp_inside(vec2((i % 10) as f32 / 9.0, (i / 10) as f32 / 9.0)));
        let room = |p: &Pos2| points.iter().map(|q| q.distance(*p)).fold(f32::MAX, f32::min);
        places.max_by(|a, b| room(a).total_cmp(&room(b))).unwrap()
    }

    fn picked(&self) -> Option<String> {
        Some(self.desk.app.browser.selected.as_ref()?.file_name()?.to_string_lossy().into_owned())
    }

    /// The file listened to, and whether it plays.
    fn heard(&self) -> Option<(String, bool)> {
        let preview = self.desk.app.session.preview_file.as_ref()?;
        Some((preview.path.file_name()?.to_string_lossy().into_owned(), preview.playing()))
    }
}

impl Drop for Sky {
    fn drop(&mut self) {
        // Only what these tests change: others, running beside them, have settings of theirs.
        crate::config::edit_settings(|s| {
            s.browser_folders.clone_from(&self.before.browser_folders);
            s.preview_autoplay = self.before.preview_autoplay;
        });
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn a_point_of_the_nebula_is_heard_put_in_and_dragged_as_a_file_of_the_browser_is() {
    let mut sky = Sky::new("points");
    let (low, high) = (sky.at("low.wav"), sky.at("high.wav"));
    sky.desk.click(low);
    assert_eq!((sky.picked(), sky.heard()), (Some("low.wav".into()), Some(("low.wav".into(), true))));
    sky.desk.rest();
    crate::config::edit_settings(|s| s.preview_autoplay = false);
    sky.desk.click(high);
    assert_eq!(sky.heard(), Some(("high.wav".into(), false)), "shown, but not played where that is off");
    crate::config::edit_settings(|s| s.preview_autoplay = true);
    sky.desk.rest();

    let clips = |sky: &Sky| sky.desk.app.project.tracks.iter().map(|t| t.clips.iter().map(|c| c.name.clone()).collect::<Vec<_>>()).collect::<Vec<_>>();
    sky.desk.click(high);
    sky.desk.click(high);
    assert_eq!(clips(&sky)[0], ["high"], "a double-click puts it on the selected track");
    sky.desk.rest();

    let to = sky.desk.at(1, 8.0);
    let from = sky.at("low.wav");
    sky.desk.drag(from, to);
    let dropped = &sky.desk.app.project.tracks[1].clips;
    assert_eq!(dropped.iter().map(|c| (c.name.as_str(), c.start)).collect::<Vec<_>>(), [("low", 8.0)]);
    assert_eq!(sky.at("low.wav"), from, "the cloud stays where it is");
}

#[test]
fn sweeping_over_the_nebula_plays_what_is_under_the_pointer() {
    let mut sky = Sky::new("sweep");
    let (low, high) = (sky.at("low.wav"), sky.at("high.wav"));
    sky.desk.frame(vec![Event::PointerMoved(low)]);
    sky.desk.frame(vec![]);
    assert_eq!(sky.heard(), None, "only pointed at");
    let rest = || std::thread::sleep(std::time::Duration::from_millis(100));
    sky.desk.modifiers = Modifiers::SHIFT;
    for (at, name) in [(low, "low.wav"), (high, "high.wav"), (low, "low.wav")] {
        rest();
        sky.desk.frame(vec![Event::PointerMoved(at)]);
        sky.desk.frame(vec![]);
        assert_eq!(sky.heard(), Some((name.into(), true)));
    }
    sky.desk.modifiers = Modifiers::NONE;
    let button = sky.desk.find("Sweep").center();
    sky.desk.click(button);
    rest();
    sky.desk.frame(vec![Event::PointerMoved(high)]);
    sky.desk.frame(vec![]);
    assert_eq!(sky.heard(), Some(("high.wav".into(), true)), "without Shift once it is switched on");
    // A click where there is nothing ends it.
    let beside = sky.empty();
    sky.desk.rest();
    sky.desk.click(beside);
    assert_eq!(sky.heard(), Some(("high.wav".into(), false)));
}

#[test]
fn the_nebula_is_filtered_zoomed_and_moved_and_follows_the_folders() {
    let mut sky = Sky::new("view");
    let (low, high) = (sky.at("low.wav"), sky.at("high.wav"));
    let hats = sky.desk.find("Hats").center();
    sky.desk.click(hats);
    sky.desk.rest();
    sky.desk.click(high);
    assert_eq!(sky.picked(), None, "what is hidden can't be picked");
    sky.desk.click(hats);
    sky.desk.rest();
    // Under the title.
    let field = sky.desk.find("Fit").center() + vec2(-60.0, 22.0);
    sky.desk.click(field);
    sky.desk.frame(vec![Event::Text("LOW".into())]);
    sky.desk.click(high);
    assert_eq!(sky.picked(), None, "nor what the filter hasn't");
    sky.desk.rest();
    sky.desk.click(low);
    assert_eq!(sky.picked().as_deref(), Some("low.wav"));
    sky.desk.rest();

    // Zoomed about the pointer, what is under it stays there.
    sky.desk.frame(vec![Event::PointerMoved(low)]);
    sky.desk.frame(vec![Event::Zoom(3.0)]);
    sky.desk.frame(vec![]);
    let (near, off) = (sky.at("low.wav"), sky.at("high.wav"));
    assert!(near.distance(low) < 30.0 && off.distance(near) > 2.0 * high.distance(low), "{low} {near}, {high} {off}");
    // Towards what is out of sight, as it can't be moved further than its edge.
    let (empty, by) = (sky.empty(), (near - off).normalized() * 16.0);
    sky.desk.drag(empty, empty + by);
    assert!(sky.at("low.wav").distance(near + by) < 4.0, "{near} {}", sky.at("low.wav"));
    let fit = sky.desk.find("Fit").center();
    sky.desk.click(fit);
    sky.desk.frame(vec![]);
    assert_eq!(sky.at("low.wav"), low);

    crate::nebula::tests::write(&sky.folder.join("other.wav"), crate::nebula::Kind::Bass, 0);
    let refresh = sky.desk.find("⟳").center();
    sky.desk.click(refresh);
    sky.wait(4);
    let frames = sky.desk.app.nebula.nebula.cloud().made;
    for _ in 0..20 {
        sky.desk.frame(vec![]);
    }
    assert_eq!(sky.desk.app.nebula.nebula.cloud().made, frames, "nothing is done again while nothing changes");
}

#[test]
fn the_picture_fits_its_panel_wherever_the_line_under_it_is_dragged() {
    let mut desk = Desk::new(View::Editor);
    desk.app.session.layouts.current_mut().right = [View::Preview, View::Browser].map(|v| crate::ui::layout::Slot { panel: Panel::View(v), share: 0.5 }).to_vec();
    let name = "Line between Preview and Browser";
    for to in [180.0, 700.0, 330.0] {
        let line = desk.find(name).center();
        desk.press(line);
        for _ in 0..2 {
            desk.frame(vec![Event::PointerMoved(pos2(line.x, to))]);
        }
        desk.release(pos2(line.x, to));
        desk.rest();
        let (line, picture) = (desk.find(name), desk.find("Picture"));
        assert!((line.center().y - to).abs() < 3.0, "the line is at {line} and not {to}");
        assert!((picture.bottom() - line.center().y).abs() < 3.0, "{picture} to the line at {line}");
        let canvas = crate::ui::preview::canvas(picture);
        assert!(picture.expand(0.5).contains_rect(canvas));
        let browser = desk.find("Browser");
        assert!((browser.top() - line.center().y).abs() < 3.0, "the browser starts at {browser}");
    }
}

#[test]
fn a_dragged_slice_plays_where_it_is_while_it_is_dragged() {
    let file = tone("slice-drag");
    let mut desk = Desk::new(View::Editor);
    let id = desk.add_file(&file, 0.0);
    let second = desk.app.project.clip_mut(id).unwrap().content.slices_mut().cut(1.0, (0.0, 2.0)).unwrap();
    desk.app.session.selection.select_clip(id, false);
    desk.app.session.selection.editor_clip = Some(id);
    desk.app.session.grid = crate::session::Grid::Fixed(0.25);
    desk.rest();
    desk.find("Slices");
    let strip = desk.named.iter().filter(|(n, _)| n == "Slices").map(|n| n.1).max_by(|a, b| a.width().total_cmp(&b.width())).unwrap();
    let axis = desk.app.editor.clip_axis().clone();
    let at = |beat: f64| pos2(axis.x(beat), strip.center().y);
    let spans = |desk: &Desk| desk.app.project.clip(id).unwrap().content.slices().iter().map(|s| (s.start, s.length)).collect::<Vec<_>>();
    let steps = desk.app.history.entries().len();
    desk.press(at(1.5));
    for (to, expected) in [(1.0, vec![(0.0, 0.5), (0.5, 1.0)]), (0.5, vec![(0.0, 1.0)]), (1.25, vec![(0.0, 0.75), (0.75, 1.0)])] {
        for _ in 0..2 {
            desk.frame(vec![Event::PointerMoved(at(to))]);
        }
        assert_eq!(spans(&desk), expected, "held at {to}");
    }
    desk.release(at(1.25));
    desk.rest();
    assert_eq!(spans(&desk), [(0.0, 0.75), (0.75, 1.0)]);
    assert_eq!(desk.app.history.entries().last().unwrap().label, "Move Slice");
    assert_eq!(desk.app.history.entries().len(), steps + 1, "one step");

    desk.modifiers = egui::Modifiers::COMMAND;
    desk.press(at(1.0));
    desk.frame(vec![Event::PointerMoved(at(0.5))]);
    desk.frame(vec![Event::PointerMoved(at(0.25))]);
    let made = spans(&desk);
    desk.release(at(0.25));
    desk.modifiers = Default::default();
    desk.rest();
    assert_eq!(made, spans(&desk), "a copy too");
    assert!(desk.app.project.clip(id).unwrap().content.slices().get(second).is_some());
    assert_eq!(desk.app.history.entries().last().unwrap().label, "Duplicate Slice");
}

#[test]
fn a_crossfade_is_dragged_where_only_one_of_the_slices_has_more_to_play() {
    let file = tone("crossfade");
    let mut desk = Desk::new(View::Editor);
    let id = desk.add_file(&file, 0.0);
    let slices = desk.app.project.clip_mut(id).unwrap().content.slices_mut();
    let second = slices.cut(1.0, (0.0, 2.0)).unwrap();
    // It starts with the last of the file.
    slices.flip(second);
    let first = slices.at(0.5).unwrap().id;
    desk.app.session.selection.select_clip(id, false);
    desk.app.session.selection.editor_clip = Some(id);
    desk.app.session.grid = crate::session::Grid::Fixed(0.25);
    desk.rest();
    let strip = |desk: &mut Desk| {
        desk.find("Slices");
        desk.named.iter().filter(|(n, _)| n == "Slices").map(|n| n.1).max_by(|a, b| a.width().total_cmp(&b.width())).unwrap()
    };
    let drag = |desk: &mut Desk, by: f64| {
        let (y, axis) = (strip(desk).bottom() - 4.5, desk.app.editor.clip_axis().clone());
        desk.drag(pos2(axis.x(1.0), y), pos2(axis.x(1.0 + by), y));
        desk.rest();
    };
    let crossing = |desk: &Desk| desk.app.project.clip(id).unwrap().content.slices().crossing(second);
    drag(&mut desk, 0.5);
    assert_eq!(crossing(&desk), (0.0, 0.5), "to where it was dragged");
    assert_eq!(desk.app.history.entries().last().unwrap().label, "Crossfade");
    drag(&mut desk, 0.0);
    // The first one plays the last of it as well.
    desk.app.project.clip_mut(id).unwrap().content.slices_mut().slip(first, 1.0);
    drag(&mut desk, 0.5);
    assert_eq!(crossing(&desk), (0.0, 0.0));
    assert!(desk.app.session.status.as_ref().is_some_and(|s| s.0.contains("can't crossfade")), "it says why");
}

impl Desk {
    /// The arranger with the editor in a window, and a clip on the first track with `notes` (pitch, start, length).
    fn with_notes(notes: &[(u8, f64, f64)]) -> (Self, Uid) {
        let mut desk = Desk::new(View::Arranger);
        let clip = desk.add_clip(ClipKind::Midi, 0, 0.0);
        desk.fill(clip, notes);
        desk.frame(vec![]);
        desk.app.session.grid = crate::session::Grid::Fixed(0.25);
        (desk, clip)
    }

    fn fill(&mut self, clip: Uid, notes: &[(u8, f64, f64)]) {
        let Some(crate::model::ClipContent::Midi(m)) = self.app.project.clip_mut(clip).map(|c| &mut c.content) else { panic!("no notes") };
        m.notes = (1..).zip(notes).map(|(id, (pitch, start, length))| crate::model::Note { id, ..crate::model::Note::new(*pitch, *start, *length, 0.8) }).collect();
    }

    fn midi(&self, clip: Uid) -> &crate::model::MidiData {
        let Some(crate::model::ClipContent::Midi(m)) = self.app.project.clip(clip).map(|c| &c.content) else { panic!("no notes") };
        m
    }

    fn notes(&self, clip: Uid) -> Vec<(u8, f64, f64)> {
        let mut notes: Vec<_> = self.midi(clip).notes.iter().map(|n| (n.pitch, n.start, n.length)).collect();
        notes.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        notes
    }
}

#[test]
fn a_clip_clicked_has_the_editors_keys_and_those_it_has_no_use_for_are_the_arrangers() {
    let (mut desk, first) = Desk::with_notes(&[(60, 1.0, 0.5), (64, 1.5, 0.5), (67, 2.0, 1.0)]);
    let second = desk.add_clip(ClipKind::Midi, 0, 8.0);
    desk.click(desk.at(0, 2.0));
    assert_eq!(desk.app.session.focus, crate::session::Focus::Clip);
    // Everything is every note, not every clip.
    desk.key(egui::Key::A, Modifiers::COMMAND);
    assert_eq!((desk.app.session.selection.notes.len(), desk.app.session.selection.clips.len()), (3, 1));
    // Copied they go into the other clip once that is clicked, from where it begins.
    desk.key(egui::Key::C, Modifiers::COMMAND);
    desk.rest();
    desk.click(desk.at(0, 10.0));
    desk.key(egui::Key::V, Modifiers::COMMAND);
    assert_eq!(desk.notes(second), [(60, 0.0, 0.5), (64, 0.5, 0.5), (67, 1.0, 1.0)]);
    assert_eq!((desk.notes(first).len(), desk.app.project.tracks[0].clips.len()), (3, 2));
    // They are picked, so they are what is deleted, and after them the clip.
    assert_eq!(desk.app.session.selection.notes.len(), 3);
    desk.key(egui::Key::Delete, Modifiers::NONE);
    assert!(desk.notes(second).is_empty());
    desk.app.undo();
    desk.frame(vec![]);
    assert_eq!(desk.notes(second).len(), 3, "deleted in a step of its own");
    desk.key(egui::Key::Escape, Modifiers::NONE);
    desk.key(egui::Key::Delete, Modifiers::NONE);
    assert!(desk.app.project.clip(second).is_none() && desk.app.project.clip(first).is_some());
    // A clip copied after notes is what is pasted.
    desk.rest();
    desk.click(desk.at(0, 2.0));
    desk.key(egui::Key::C, Modifiers::COMMAND);
    desk.app.session.transport.playhead = 12.0;
    desk.key(egui::Key::V, Modifiers::COMMAND);
    assert_eq!(desk.app.project.tracks[0].clips.iter().map(|c| c.start).collect::<Vec<_>>(), [0.0, 12.0]);
    assert_eq!(desk.notes(first).len(), 3);
}

#[test]
fn a_layers_key_sets_what_it_does_and_then_does_it_to_the_notes() {
    let written = [(60, 0.1, 0.5), (64, 1.05, 0.5)];
    let (mut desk, clip) = Desk::with_notes(&written);
    desk.click(desk.at(0, 2.0));
    let settings = |desk: &mut Desk| {
        desk.frame(vec![]);
        desk.named.iter().any(|(name, _)| name == "Make It a Layer")
    };
    assert!(!settings(&mut desk));

    // Escape leaves the notes as they are.
    desk.key(egui::Key::Q, Modifiers::NONE);
    assert!(settings(&mut desk));
    assert_eq!(desk.notes(clip), written, "not before it is said how");
    desk.key(egui::Key::Escape, Modifiers::NONE);
    assert!(!settings(&mut desk));
    assert_eq!(desk.notes(clip), written);

    // Enter does it, and so do the key again and a click elsewhere.
    let quantized = [(60, 0.0, 0.5), (64, 1.0, 0.5)];
    for way in 0..3 {
        desk.key(egui::Key::Q, Modifiers::NONE);
        assert!(settings(&mut desk));
        match way {
            0 => desk.key(egui::Key::Enter, Modifiers::NONE),
            1 => desk.key(egui::Key::Q, Modifiers::NONE),
            _ => {
                desk.rest();
                desk.click(pos2(SIZE.x - 5.0, SIZE.y / 2.0));
            }
        }
        assert!(!settings(&mut desk), "way {way}");
        assert_eq!(desk.notes(clip), quantized, "way {way}");
        assert!(desk.midi(clip).layers.is_empty());
        desk.app.undo();
        desk.frame(vec![]);
        assert_eq!(desk.notes(clip), written, "one step, way {way}");
        desk.rest();
        desk.click(desk.at(0, 2.0));
    }

    // Cut into steps of the grid, those picked.
    desk.key(egui::Key::A, Modifiers::COMMAND);
    desk.key(egui::Key::C, Modifiers::NONE);
    desk.key(egui::Key::Enter, Modifiers::NONE);
    assert_eq!((desk.notes(clip).len(), desk.app.session.selection.notes.len()), (4, 4));
    desk.app.undo();
    desk.frame(vec![]);

    // Or a layer does it, with what was set.
    desk.key(egui::Key::Q, Modifiers::NONE);
    let layer = desk.find("Make It a Layer").center();
    desk.rest();
    desk.click(layer);
    assert_eq!((desk.notes(clip), desk.midi(clip).layers.len()), (written.to_vec(), 1));
    assert!(!settings(&mut desk));
}

#[test]
fn the_brush_draws_a_note_in_every_step_it_crosses_and_its_right_button_erases() {
    let (mut desk, clip) = Desk::with_notes(&[]);
    desk.click(desk.at(0, 2.0));
    desk.app.session.tool = crate::session::Tool::Brush;
    let notes = desk.find("Notes");
    desk.rest();
    let at = pos2(notes.left() + 40.0, notes.center().y);
    desk.press(at);
    for x in [60.0, 160.0, 161.0] {
        desk.frame(vec![Event::PointerMoved(pos2(notes.left() + x, at.y))]);
    }
    desk.release(pos2(notes.left() + 161.0, at.y));
    let drawn = desk.notes(clip);
    assert!(drawn.len() > 2, "{drawn:?}");
    assert!(drawn.iter().all(|n| n.0 == drawn[0].0 && n.2 == 0.25) && drawn.windows(2).all(|w| w[1].1 - w[0].1 == 0.25), "{drawn:?}");
    // Over them again it draws no more, and a click draws one.
    desk.rest();
    desk.click(at);
    assert_eq!(desk.notes(clip), drawn);
    desk.rest();
    desk.click(at + vec2(0.0, 40.0));
    assert_eq!(desk.notes(clip).len(), drawn.len() + 1);
    desk.app.undo();
    desk.frame(vec![]);
    assert_eq!(desk.notes(clip), drawn);
    let right = |pressed| Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
    desk.frame(vec![Event::PointerMoved(at)]);
    desk.frame(vec![right(true)]);
    desk.frame(vec![right(false)]);
    desk.frame(vec![]);
    assert_eq!(desk.notes(clip).len(), drawn.len() - 1);
}

#[test]
fn picked_notes_bars_are_dragged_together_or_over_their_chord_and_a_chord_is_strummed() {
    let (mut desk, clip) = Desk::with_notes(&[(60, 1.0, 1.0), (64, 1.0, 1.0), (67, 1.0, 1.0), (72, 3.0, 0.5)]);
    desk.click(desk.at(0, 2.0));
    let values = |desk: &Desk, of: fn(&crate::model::Note) -> f32| {
        let mut notes = desk.midi(clip).notes.clone();
        notes.sort_by_key(|n| n.pitch);
        notes.iter().map(|n| (of(n) * 100.0).round() / 100.0).collect::<Vec<_>>()
    };
    let near = |got: f32, want: f32| assert!((got - want).abs() < 0.03, "{got} for {want}");
    let pull = |desk: &mut Desk, from: Pos2, to: Pos2, modifiers: Modifiers| {
        desk.rest();
        desk.modifiers = modifiers;
        desk.press(from);
        for step in 1..=5 {
            desk.frame(vec![Event::PointerMoved(from.lerp(to, step as f32 / 5.0))]);
        }
        desk.release(to);
        desk.modifiers = Modifiers::NONE;
        desk.frame(vec![]);
    };
    let velocity = |n: &crate::model::Note| n.velocity;
    let pan = |n: &crate::model::Note| n.pan;
    desk.key(egui::Key::A, Modifiers::COMMAND);
    let lane = desk.find("Velocity");
    let lane = if lane.width() > 100.0 { lane } else { desk.named.iter().filter(|(n, _)| n == "Velocity").map(|(_, r)| *r).max_by(|a, b| a.width().total_cmp(&b.width())).unwrap() };
    let x = |desk: &Desk, beat: f64| desk.app.editor.clip.place(60, beat).x;
    let at = pos2(x(&desk, 3.0), lane.center().y);
    let reach = lane.height() - 6.0;
    // All by as much, in one step.
    pull(&mut desk, at, at + vec2(0.0, reach * 0.3), Modifiers::NONE);
    values(&desk, velocity).iter().for_each(|v| near(*v, 0.5));
    // With Shift by how high in the chord they are; what is on its own stays.
    pull(&mut desk, at, at - vec2(0.0, reach * 0.4), Modifiers::SHIFT);
    let ramped = values(&desk, velocity);
    ramped.iter().zip([0.5, 0.7, 0.9, 0.5]).for_each(|(v, w)| near(*v, w));
    desk.app.undo();
    desk.app.undo();
    desk.frame(vec![]);
    assert_eq!(values(&desk, velocity), [0.8; 4]);
    // One with nothing picked stays in hand wherever the pointer goes, past the others too.
    desk.key(egui::Key::Escape, Modifiers::NONE);
    let far = pos2(x(&desk, 0.5), at.y);
    pull(&mut desk, at - vec2(0.0, reach * 0.3), far, Modifiers::NONE);
    values(&desk, velocity).iter().zip([0.8, 0.8, 0.8, 0.5]).for_each(|(v, w)| near(*v, w));
    desk.app.undo();
    desk.frame(vec![]);
    desk.key(egui::Key::A, Modifiers::COMMAND);
    // The pan goes apart.
    desk.app.session.note_lane = crate::session::NoteLane::Pan;
    desk.frame(vec![]);
    pull(&mut desk, at, at - vec2(0.0, reach * 0.25), Modifiers::SHIFT);
    values(&desk, pan).iter().zip([-0.5, 0.0, 0.5, 0.0]).for_each(|(v, w)| near(*v, w));

    // A note of the chord pulled sideways, with nothing picked, strums it.
    desk.key(egui::Key::Escape, Modifiers::NONE);
    let note = desk.app.editor.clip.place(67, 1.5);
    let by = vec2(x(&desk, 1.2) - x(&desk, 1.0), 0.0);
    pull(&mut desk, note, note + by, Modifiers::COMMAND | Modifiers::SHIFT);
    let strummed = desk.notes(clip);
    for (got, want) in strummed.iter().zip([(60, 1.0), (64, 1.1), (67, 1.2), (72, 3.0)]) {
        assert!(got.0 == want.0 && (got.1 - want.1).abs() < 0.02, "{strummed:?}");
        assert!((got.1 + got.2 - if want.0 == 72 { 3.5 } else { 2.0 }).abs() < 1e-6);
    }
    desk.app.undo();
    desk.frame(vec![]);
    assert_eq!(desk.notes(clip)[2], (67, 1.0, 1.0));
}
