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
