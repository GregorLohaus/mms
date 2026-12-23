//! The others in a session as one sees them: each in a colour of their own, their cursor on what it
//! points at, wherever that is on this screen. What the views say for that is also how a report to
//! Claude knows what of the project is where (`Shown`).
//!
//! The views say, while they are drawn, what of the project they show where (`People::place`). That
//! finds both what one's own mouse points at, for the others to know, and where theirs go here: a
//! cursor is on the same beat, note or knob for everyone, however each has scrolled, zoomed and laid
//! out theirs. What isn't shown here is stood in for by the next best that is: the track's row in the
//! arranger, or its name. Looking for someone (`People::look_for`) has their view bring that into
//! sight.

use eframe::egui::{self, Color32, FontId, LayerId, Painter, Pos2, Rect, Ui, pos2, vec2};

use super::axis::TimeAxis;
use super::layout::View;
use super::theme;
use crate::model::{ParamTarget, Project, Uid};
use crate::multiplayer::{Cursor, On, Spot};

/// How quickly a cursor glides to where it is: in this many seconds it makes most of the way.
const GLIDE: f32 = 0.035;

/// People's colours, by their seat: stronger than those of tracks and clips, which their cursors are
/// seen over.
const COLORS: [Color32; 7] = [
    Color32::from_rgb(74, 144, 255),
    Color32::from_rgb(255, 86, 160),
    Color32::from_rgb(86, 220, 84),
    Color32::from_rgb(255, 138, 36),
    Color32::from_rgb(172, 112, 255),
    Color32::from_rgb(38, 208, 240),
    Color32::from_rgb(255, 226, 52),
];

pub fn color(seat: u8) -> Color32 {
    COLORS[(seat as usize).saturating_sub(1) % COLORS.len()]
}

/// Where a cursor goes in this frame.
#[derive(Clone, Copy)]
struct Found {
    /// How far down what they point at and its stand-ins this is: 0 is the thing itself, in the view
    /// they see it in.
    rank: usize,
    spot: Spot,
    at: Pos2,
    /// The part of the screen that shows it.
    within: Rect,
    layer: LayerId,
}

/// Where a cursor was drawn last, on its way to where it goes.
struct Drawn {
    to: Found,
    at: Pos2,
}

/// Something of the project where a frame showed it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Shown {
    pub view: Option<View>,
    pub layer: LayerId,
    /// As far as it was in sight.
    pub rect: Rect,
    /// The places on it at the top left and at the bottom right of that.
    pub from: Spot,
    pub to: Spot,
}

impl Shown {
    /// As much of it as is in `area`.
    pub fn within(&self, area: Rect) -> Option<Shown> {
        let rect = self.rect.intersect(area);
        let at = |p: Pos2| Spot {
            on: self.from.on,
            x: self.from.x + (self.to.x - self.from.x) * (p.x - self.rect.left()) as f64 / self.rect.width() as f64,
            y: self.from.y + (self.to.y - self.from.y) * (p.y - self.rect.top()) / self.rect.height(),
        };
        rect.is_positive().then(|| Shown { rect, from: at(rect.min), to: at(rect.max), ..*self })
    }
}

/// What to bring into sight, in the view someone looked for sees it in.
struct Sought {
    view: View,
    spot: Spot,
    /// For how many frames more: a view that has just come up isn't drawn at once.
    frames: u8,
}

struct Other {
    seat: u8,
    name: String,
    cursor: Cursor,
    /// What they point at, then what stands in for it.
    spots: Vec<Spot>,
    found: Option<Found>,
    drawn: Option<Drawn>,
}

/// The others in the session of the project in front, and where one is oneself.
#[derive(Default)]
pub struct People {
    others: Vec<Other>,
    /// The view being drawn.
    view: Option<View>,
    /// Where one's own mouse is, as far as the views drawn have said.
    mine: (Option<View>, Option<Spot>),
    sought: Option<Sought>,
    /// All that the views drawn since `gather` have shown.
    gathered: Option<Vec<Shown>>,
}

impl People {
    /// Takes who the others are, and where they are now.
    pub fn set(&mut self, others: impl Iterator<Item = (u8, String, Cursor)>, project: &Project) {
        let mut before = std::mem::take(&mut self.others);
        self.others = others
            .map(|(seat, name, cursor)| {
                let was = before.iter().position(|o| o.seat == seat).map(|i| before.swap_remove(i));
                let (found, drawn) = was.map_or((None, None), |o| (o.found, o.drawn));
                Other { seat, name, cursor, spots: cursor.spot.map_or(Vec::new(), |spot| with_stand_ins(spot, project)), found, drawn }
            })
            .collect();
    }

    /// Where one is oneself, as the views drawn since the last `paint` have it.
    pub fn mine(&self) -> (Option<View>, Option<Spot>) {
        self.mine
    }

    /// Has the views drawn next tell all they show, for `gathered`.
    pub fn gather(&mut self) {
        self.gathered = Some(Vec::new());
    }

    /// All that was shown since `gather`, if that was asked for.
    pub fn gathered(&mut self) -> Option<Vec<Shown>> {
        self.gathered.take()
    }

    /// Has `view` bring `spot` into sight.
    pub fn look_for(&mut self, view: View, spot: Spot) {
        self.sought = Some(Sought { view, spot, frames: 4 });
    }

    /// What the view being drawn is to bring into sight, where it doesn't scroll as a whole.
    pub fn sought(&self) -> Option<Spot> {
        self.sought.as_ref().filter(|s| Some(s.view) == self.view).map(|s| s.spot)
    }

    /// `view` is drawn next, in `rect`.
    pub fn enter(&mut self, ui: &Ui, view: View, rect: Rect) {
        self.view = Some(view);
        if points_at(ui, rect) {
            self.mine = (Some(view), None);
        }
    }

    /// Says that `on` shows in `rect`, as far as that is `within` a part of the screen. `to` gives the
    /// place on it at a point of the screen, `from` the point of a place. What lies on something else
    /// comes after it.
    pub fn place(&mut self, ui: &Ui, on: On, rect: Rect, within: Rect, to: impl Fn(Pos2) -> (f64, f32), from: impl Fn(f64, f32) -> Pos2) {
        // These scroll as a whole, and a device's card its parameters too.
        if matches!(self.view, Some(View::Mixer | View::Devices)) && self.sought().is_some_and(|s| holds(on, s.on)) {
            ui.scroll_to_rect(rect.expand(theme::ROW_H), None);
        }
        let within = within.intersect(ui.clip_rect());
        if points_at(ui, rect.intersect(within))
            && let Some(pos) = ui.input(|i| i.pointer.latest_pos())
        {
            let (x, y) = to(pos);
            self.mine = (self.view, Some(Spot { on, x, y }));
        }
        let layer = ui.layer_id();
        if let Some(gathered) = &mut self.gathered {
            let rect = rect.intersect(within);
            if rect.is_positive() {
                let [from, to] = [rect.min, rect.max].map(|p| {
                    let (x, y) = to(p);
                    Spot { on, x, y }
                });
                gathered.push(Shown { view: self.view, layer, rect, from, to });
            }
        }
        if !within.is_positive() {
            return;
        }
        for other in &mut self.others {
            // What was scrolled or zoomed here takes the cursors on it along at once.
            if let Some(drawn) = other.drawn.as_mut().filter(|d| d.to.spot.on == on && d.to.layer == layer && d.to.within == within) {
                let now = in_sight(within, from(drawn.to.spot.x, drawn.to.spot.y));
                drawn.at += now - drawn.to.at;
                drawn.to.at = now;
            }
            let Some(step) = other.spots.iter().position(|s| s.on == on) else { continue };
            let spot = other.spots[step];
            let mut rank = step * 2 + (other.cursor.view != self.view) as usize;
            let at = from(spot.x, spot.y);
            // Scrolled out of sight, it is at the edge towards it, after all that is in sight.
            if !within.contains(at) {
                rank += 2 * other.spots.len();
            }
            if other.found.is_none_or(|f| rank < f.rank) {
                other.found = Some(Found { rank, spot, at: in_sight(within, at), within, layer });
            }
        }
    }

    /// `place` for what shows the song's time on `axis`, its height being the same for everyone.
    pub fn place_in_time(&mut self, ui: &Ui, on: On, rect: Rect, within: Rect, axis: &TimeAxis) {
        let height = rect.height().max(1.0);
        self.place(ui, on, rect, within, |p| (axis.beat(p.x), (p.y - rect.top()) / height), |x, y| pos2(axis.x(x), rect.top() + y * height));
    }

    /// `place` for the song's time on `axis` under the arranger's last track, from `top` down to the
    /// bottom of `within`. However far down others point, here it is as far down as there is room;
    /// where a pointer doesn't fit, it is out of sight.
    pub fn place_below(&mut self, ui: &Ui, top: f32, within: Rect, axis: &TimeAxis) {
        let rect = Rect::from_x_y_ranges(within.x_range(), top..=within.bottom().max(top));
        let lowest = rect.bottom() - super::cursor::POINTER_SIZE.y;
        let y = move |y: f32| if lowest < top { rect.bottom() + 1.0 } else { (top + y).min(lowest) };
        self.place(ui, On::Below, rect, within, |p| (axis.beat(p.x), p.y - top), |x, dy| pos2(axis.x(x), y(dy)));
    }

    /// `place` for what is the same for everyone, if not as large.
    pub fn place_whole(&mut self, ui: &Ui, on: On, rect: Rect, within: Rect) {
        let size = rect.size().max(vec2(1.0, 1.0));
        self.place(
            ui,
            on,
            rect,
            within,
            |p| (((p.x - rect.left()) / size.x) as f64, (p.y - rect.top()) / size.y),
            |x, y| rect.min + vec2(x as f32 * size.x, y * size.y),
        );
    }

    /// The others' playheads: in whose colour, the beat, and whether they are playing.
    pub fn playheads(&self) -> impl Iterator<Item = (Color32, f64, bool)> + '_ {
        self.others.iter().map(|o| (color(o.seat), o.cursor.playhead, o.cursor.playing))
    }

    /// Where in the song the others point: in whose colour, the track and the beat.
    pub fn in_the_song<'a>(&'a self, project: &'a Project) -> impl Iterator<Item = (Color32, Uid, f64)> + 'a {
        self.others.iter().filter_map(|o| {
            let spot = o.cursor.spot?;
            Some((color(o.seat), track_of(spot.on, project)?, spot.beat()?))
        })
    }

    /// Draws the others' cursors over what the views have shown since the last time.
    pub fn paint(&mut self, ctx: &egui::Context) {
        self.mine = (None, None);
        self.sought = self.sought.take().filter(|s| s.frames > 0).map(|s| Sought { frames: s.frames - 1, ..s });
        if self.sought.is_some() {
            ctx.request_repaint();
        }
        let dt = ctx.input(|i| i.stable_dt).min(0.1);
        for other in &mut self.others {
            let Some(to) = other.found.take() else {
                other.drawn = None;
                continue;
            };
            let at = match &other.drawn {
                Some(d) if d.to.layer == to.layer && d.to.within == to.within && d.at.distance(to.at) > 0.5 => {
                    ctx.request_repaint();
                    d.at + (to.at - d.at) * (1.0 - (-dt / GLIDE).exp())
                }
                _ => to.at,
            };
            let painter = ctx.layer_painter(to.layer).with_clip_rect(to.within);
            // Fainter on what only stands in for what they point at.
            let color = color(other.seat);
            let color = if to.rank < 2 { color } else { color.lerp_to_gamma(theme::panel(), 0.45) };
            paint_cursor(&painter, at, &other.name, color);
            other.drawn = Some(Drawn { to, at });
        }
    }
}

/// Whether one's own mouse is on `rect`, with nothing over it.
fn points_at(ui: &Ui, rect: Rect) -> bool {
    ui.input(|i| i.pointer.has_pointer()) && ui.rect_contains_pointer(rect)
}

/// `at`, or where it is out of `within`, the nearest place there where a pointer shows whole.
fn in_sight(within: Rect, at: Pos2) -> Pos2 {
    if within.contains(at) {
        return at;
    }
    let size = super::cursor::POINTER_SIZE.min(within.size());
    Rect::from_min_max(within.min, within.max - size).clamp(at)
}

/// Someone's cursor, their name beside it on the side that has room.
fn paint_cursor(painter: &Painter, at: Pos2, name: &str, color: Color32) {
    super::cursor::paint_pointer(painter, at, color);
    let text = painter.layout_no_wrap(name.to_string(), FontId::proportional(10.5), theme::contrast_text(color));
    let size = text.size() + vec2(8.0, 2.0);
    let room = painter.clip_rect();
    let x = if at.x + 9.0 + size.x > room.right() { at.x - 3.0 - size.x } else { at.x + 9.0 };
    let y = if at.y + 13.0 + size.y > room.bottom() { at.y - 3.0 - size.y } else { at.y + 13.0 };
    let label = Rect::from_min_size(pos2(x.round(), y.round()), size);
    painter.rect_filled(label, 0.0, color);
    painter.galley(label.min + vec2(4.0, 1.0), text, color);
}

/// Whether `what` is `on` something, or that itself.
fn holds(on: On, what: On) -> bool {
    on == what
        || match (on, what) {
            (On::Device(device), On::Window(of) | On::Param(_, ParamTarget::Device { device: of, .. })) => device == of,
            (On::Strip(track), On::Param(of, ParamTarget::Volume | ParamTarget::Pan | ParamTarget::Send(_))) => track == of,
            _ => false,
        }
}

/// The track something is on, if it is here.
pub fn track_of(on: On, project: &Project) -> Option<Uid> {
    match on {
        On::Ruler | On::Below | On::Picture => None,
        On::Track(id) | On::Clips(id) | On::Notes(id) | On::Velocity(id) | On::Lane(id, _) | On::Head(id) | On::Strip(id) | On::Param(id, _) => project.track(id).map(|t| t.id),
        On::Device(id) | On::Window(id) => project.tracks.iter().chain(std::iter::once(&project.master)).find(|t| t.devices.iter().any(|d| d.id == id)).map(|t| t.id),
        On::Frame(clip) => project.clip_track(clip).map(|t| t.id),
    }
}

/// `spot`, then what stands in for it on a screen that doesn't show it, the best first. On a thing
/// it is in, it is at that thing's name.
fn with_stand_ins(spot: Spot, project: &Project) -> Vec<Spot> {
    let mut out = vec![spot];
    let mut add = |on: On, x: f64, y: f32| out.push(Spot { on, x, y });
    if let On::Window(device) | On::Param(_, ParamTarget::Device { device, .. }) = spot.on {
        add(On::Device(device), 0.5, 0.04);
    }
    // The groups it is in show for it where they are folded; under the tracks, the last one does.
    let mut tracks: Vec<Uid> = Vec::new();
    let mut next = match spot.on {
        On::Below => project.tracks.last().map(|t| t.id),
        on => track_of(on, project),
    };
    while let Some(id) = next.filter(|id| !tracks.contains(id)) {
        tracks.push(id);
        next = project.track(id).and_then(|t| t.parent);
    }
    if let Some(beat) = spot.beat() {
        for track in &tracks {
            add(On::Track(*track), beat, 0.5);
            add(On::Clips(*track), beat, 0.5);
        }
    }
    for track in &tracks {
        add(On::Head(*track), 0.4, 0.3);
        add(On::Strip(*track), 0.4, 0.03);
    }
    out
}

/// Where someone is, in words.
pub fn describe(cursor: &Cursor, project: &Project) -> String {
    let mut words: Vec<String> = cursor.view.iter().map(|v| v.label().to_string()).collect();
    if let Some(spot) = cursor.spot {
        let track = track_of(spot.on, project).and_then(|id| project.track(id));
        words.extend(track.map(|t| t.name.clone()));
        words.extend(track.and_then(|t| match spot.on {
            On::Param(_, target) => t.param(target).is_some().then(|| t.param_label(target)),
            On::Device(id) | On::Window(id) => t.devices.iter().find(|d| d.id == id).map(|d| d.name.clone()),
            On::Lane(_, lane) => t.automation.get(lane).map(|l| t.param_label(l.target)),
            On::Notes(_) => Some(super::piano_roll::note_name(spot.y.round().clamp(0.0, 127.0) as u8)),
            _ => None,
        }));
        words.extend(spot.beat().map(|b| format!("bar {}", project.bars().bar_at(b.max(0.0)).0 + 1)));
    }
    if cursor.playing {
        words.push(format!("playing bar {}", project.bars().bar_at(cursor.playhead.max(0.0)).0 + 1));
    }
    words.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect { min: Pos2::ZERO, max: pos2(1000.0, 600.0) };

    /// Draws one frame, `view` saying what shows where, with the mouse at `mouse` if it is in the
    /// window. Gives where one is oneself, and where the other's cursor was drawn.
    fn frame(ctx: &egui::Context, people: &mut People, mouse: Option<Pos2>, view: impl Fn(&mut Ui, &mut People)) -> ((Option<View>, Option<Spot>), Option<Pos2>) {
        let event = mouse.map_or(egui::Event::PointerGone, egui::Event::PointerMoved);
        let input = egui::RawInput { screen_rect: Some(SCREEN), events: vec![event], predicted_dt: 1.0 / 60.0, ..Default::default() };
        let mut mine = Default::default();
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                people.enter(ui, View::Arranger, SCREEN);
                view(ui, people);
            });
            mine = people.mine();
            people.paint(ctx);
        });
        (mine, people.others.first().and_then(|o| o.drawn.as_ref()).map(|d| d.at))
    }

    fn ben(cursor: Cursor) -> std::iter::Once<(u8, String, Cursor)> {
        std::iter::once((2, "Ben".into(), cursor))
    }

    fn at(on: On, x: f64, y: f32) -> Cursor {
        Cursor { view: Some(View::Arranger), spot: Some(Spot { on, x, y }), ..Default::default() }
    }

    /// Two tracks, the second in a group of its own.
    fn song() -> (Project, [Uid; 3]) {
        let mut project = Project::empty();
        let ids = ["Drums", "Group", "Bass"].map(|name| project.add_track(name));
        project.track_mut(ids[1]).unwrap().group = true;
        project.track_mut(ids[2]).unwrap().parent = Some(ids[1]);
        (project, ids)
    }

    #[test]
    fn a_cursor_is_on_the_same_beat_however_each_has_zoomed() {
        let (project, [drums, ..]) = song();
        let ctx = egui::Context::default();
        let mut people = People::default();
        people.set(ben(Cursor::default()), &project);
        // Here, beat 4 is at the left and beats are 40 points apart.
        let (row, axis) = (Rect::from_min_max(pos2(100.0, 50.0), pos2(900.0, 110.0)), TimeAxis::at(100.0, 4.0, 40.0));
        let (mine, _) = frame(&ctx, &mut people, Some(pos2(300.0, 65.0)), |ui, people| people.place_in_time(ui, On::Track(drums), row, SCREEN, &axis));
        assert_eq!(mine, (Some(View::Arranger), Some(Spot { on: On::Track(drums), x: 9.0, y: 0.25 })));
        // There, the song is seen from its start at half the size, and the row is elsewhere.
        people.set(ben(at(On::Track(drums), 9.0, 0.25)), &project);
        let (row, axis) = (Rect::from_min_max(pos2(200.0, 300.0), pos2(900.0, 340.0)), TimeAxis::at(200.0, 0.0, 20.0));
        let (mine, theirs) = frame(&ctx, &mut people, None, |ui, people| people.place_in_time(ui, On::Track(drums), row, SCREEN, &axis));
        assert_eq!(theirs, Some(pos2(380.0, 310.0)));
        assert_eq!(mine, (None, None), "the mouse has left the window");
        // Scrolled past, it is at the row's edge towards it, paler, not over what is beside the row.
        let axis = TimeAxis::at(200.0, 20.0, 20.0);
        let (_, theirs) = frame(&ctx, &mut people, None, |ui, people| people.place_in_time(ui, On::Track(drums), row, row, &axis));
        assert_eq!(theirs, Some(pos2(200.0, 310.0)));
        assert!(people.others[0].drawn.as_ref().is_some_and(|d| d.to.rank > 1));
    }

    #[test]
    fn a_track_out_of_sight_is_at_the_edge_towards_it() {
        let (project, [drums, group, bass]) = song();
        let ctx = egui::Context::default();
        let mut people = People::default();
        let axis = TimeAxis::at(100.0, 0.0, 10.0);
        // An arranger scrolled down so far that only the last track's row shows, its name beside it.
        let (headers, content) = (Rect::from_min_max(Pos2::ZERO, pos2(100.0, 300.0)), Rect::from_min_max(pos2(100.0, 0.0), pos2(1000.0, 300.0)));
        let arranger = |ui: &mut Ui, people: &mut People| {
            for (i, id) in [drums, group, bass].into_iter().enumerate() {
                let top = (i as f32 - 2.0) * 100.0;
                people.place_in_time(ui, On::Track(id), Rect::from_min_max(pos2(100.0, top), pos2(1000.0, top + 100.0)), content, &axis);
                people.place_whole(ui, On::Head(id), Rect::from_min_max(pos2(0.0, top), pos2(100.0, top + 100.0)), headers);
            }
        };
        // Ben points at the first track, whose row and name are above.
        people.set(ben(at(On::Track(drums), 8.0, 0.5)), &project);
        assert_eq!(frame(&ctx, &mut people, None, arranger).1, Some(pos2(180.0, 0.0)));
        // At his own track it is itself.
        people.set(ben(at(On::Track(bass), 8.0, 0.5)), &project);
        for _ in 0..60 {
            frame(&ctx, &mut people, None, arranger);
        }
        assert_eq!(frame(&ctx, &mut people, None, arranger).1, Some(pos2(180.0, 50.0)));
    }

    #[test]
    fn what_isnt_shown_here_is_stood_in_for() {
        let (mut project, [drums, group, bass]) = song();
        let ctx = egui::Context::default();
        let mut people = People::default();
        let axis = TimeAxis::at(0.0, 0.0, 10.0);
        let rows = [(drums, 0.0), (group, 100.0), (bass, 200.0)].map(|(id, top)| (id, Rect::from_min_size(pos2(0.0, top), vec2(1000.0, 100.0))));
        let show = |shown: usize| move |ui: &mut Ui, people: &mut People| {
            for (id, rect) in &rows[..shown] {
                people.place_in_time(ui, On::Track(*id), *rect, SCREEN, &TimeAxis::at(0.0, 0.0, 10.0));
            }
        };
        // Ben points at a note in the Editor, which shows something else here: his track's row does.
        people.set(ben(at(On::Notes(bass), 8.0, 60.0)), &project);
        assert_eq!(frame(&ctx, &mut people, None, show(3)).1, Some(pos2(80.0, 250.0)));
        // The thing itself is better wherever it is, also when it is drawn after.
        let notes = Rect::from_min_max(pos2(0.0, 400.0), pos2(1000.0, 600.0));
        let both = |ui: &mut Ui, people: &mut People| {
            show(3)(ui, people);
            people.place(ui, On::Notes(bass), notes, notes, |_| (0.0, 0.0), |x, pitch| pos2(axis.x(x), 400.0 + pitch));
        };
        assert_eq!(frame(&ctx, &mut people, None, both).1, Some(pos2(80.0, 460.0)));
        // Where its group is folded, the group's row.
        project.track_mut(group).unwrap().collapsed = true;
        assert_eq!(frame(&ctx, &mut people, None, show(2)).1, Some(pos2(80.0, 150.0)));
        // A knob of a device whose card isn't shown: the name of its track.
        let device = crate::model::Device::create("Polysynth", project.new_id()).unwrap();
        let target = ParamTarget::Device { device: device.id, param: 3 };
        project.track_mut(bass).unwrap().devices.push(device);
        let mut people = People::default();
        people.set(ben(at(On::Param(bass, target), 0.2, 0.5)), &project);
        let head = Rect::from_min_max(pos2(0.0, 200.0), pos2(100.0, 300.0));
        let (_, theirs) = frame(&ctx, &mut people, None, |ui, people| people.place_whole(ui, On::Head(bass), head, SCREEN));
        assert!(theirs.is_some_and(|p| head.contains(p)));
        // And nothing where nothing of it shows.
        assert_eq!(frame(&ctx, &mut people, None, |_, _| {}).1, None);
    }

    #[test]
    fn under_the_tracks_is_as_far_down_as_there_is_room() {
        let (project, [drums, group, bass]) = song();
        let ctx = egui::Context::default();
        let mut people = People::default();
        let axis = TimeAxis::at(0.0, 0.0, 10.0);
        let arranger = |bottom: f32| {
            let axis = axis.clone();
            move |ui: &mut Ui, people: &mut People| {
                let content = Rect::from_min_max(Pos2::ZERO, pos2(1000.0, bottom));
                for (i, id) in [drums, group, bass].into_iter().enumerate() {
                    people.place_in_time(ui, On::Track(id), Rect::from_min_size(pos2(0.0, i as f32 * 100.0), vec2(1000.0, 100.0)), content, &axis);
                }
                people.place_below(ui, 300.0, content, &axis);
            }
        };
        // Ben has room under his tracks, and points far down there.
        people.set(ben(at(On::Below, 8.0, 250.0)), &project);
        // Here there is less of it.
        assert_eq!(frame(&ctx, &mut people, None, arranger(400.0)).1, Some(pos2(80.0, 400.0 - super::super::cursor::POINTER_SIZE.y)));
        // And none: the last track's row stands in for it.
        let drawn = frame(&ctx, &mut people, None, arranger(300.0)).1;
        assert_eq!(drawn, Some(pos2(80.0, 250.0)));
        assert_eq!(people.others[0].drawn.as_ref().map(|d| d.to.rank > 1), Some(true), "paler");
    }

    #[test]
    fn a_cursor_glides_but_scrolls_with_what_it_is_on() {
        let (project, [drums, _, bass]) = song();
        let ctx = egui::Context::default();
        let mut people = People::default();
        let rows = |scroll: f64| {
            move |ui: &mut Ui, people: &mut People| {
                let axis = TimeAxis::at(0.0, scroll, 10.0);
                people.place_in_time(ui, On::Track(drums), Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 100.0)), SCREEN, &axis);
                people.place_in_time(ui, On::Track(bass), Rect::from_min_size(pos2(0.0, 100.0), vec2(1000.0, 100.0)), SCREEN, &axis);
            }
        };
        people.set(ben(at(On::Track(drums), 50.0, 0.5)), &project);
        assert_eq!(frame(&ctx, &mut people, None, rows(0.0)).1, Some(pos2(500.0, 50.0)), "it comes up where it is");
        people.set(ben(at(On::Track(bass), 60.0, 0.5)), &project);
        let on_its_way = frame(&ctx, &mut people, None, rows(0.0)).1.unwrap();
        assert!(on_its_way.x > 500.0 && on_its_way.x < 600.0 && on_its_way.y > 50.0 && on_its_way.y < 150.0, "{on_its_way:?}");
        for _ in 0..60 {
            frame(&ctx, &mut people, None, rows(0.0));
        }
        assert_eq!(frame(&ctx, &mut people, None, rows(0.0)).1, Some(pos2(600.0, 150.0)), "it gets there");
        // The song scrolled by ten beats takes it along at once.
        assert_eq!(frame(&ctx, &mut people, None, rows(10.0)).1, Some(pos2(500.0, 150.0)));
    }

    #[test]
    fn all_that_shows_is_gathered_as_far_as_it_is_in_sight() {
        let (_, [drums, ..]) = song();
        let ctx = egui::Context::default();
        let mut people = People::default();
        // Beats are 40 points apart, and the row reaches past where it can be seen, on both sides.
        let axis = TimeAxis::at(100.0, 4.0, 40.0);
        let (row, within) = (Rect::from_min_max(pos2(0.0, 50.0), pos2(900.0, 110.0)), Rect::from_min_max(pos2(100.0, 50.0), pos2(500.0, 80.0)));
        let show = |ui: &mut Ui, people: &mut People| people.place_in_time(ui, On::Track(drums), row, within, &axis);
        frame(&ctx, &mut people, None, show);
        assert!(people.gathered().is_none(), "unless it is asked for");
        people.gather();
        frame(&ctx, &mut people, None, show);
        let shown = people.gathered().unwrap();
        let spot = |x, y| Spot { on: On::Track(drums), x, y };
        assert_eq!((shown.len(), shown[0].view, shown[0].rect, shown[0].from, shown[0].to), (1, Some(View::Arranger), within, spot(4.0, 0.0), spot(14.0, 0.5)));
        let part = shown[0].within(Rect::from_min_max(pos2(180.0, 0.0), pos2(260.0, 65.0))).unwrap();
        assert_eq!((part.from, part.to), (spot(6.0, 0.0), spot(8.0, 0.25)));
        assert!(shown[0].within(Rect::from_min_max(pos2(600.0, 0.0), pos2(700.0, 600.0))).is_none());
    }

    #[test]
    fn looking_for_someone_scrolls_to_what_they_point_at() {
        let mut project = Project::empty();
        let tracks: Vec<Uid> = (0..30).map(|i| project.add_track(format!("Track {i}"))).collect();
        let ctx = egui::Context::default();
        let mut people = People::default();
        let spot = Spot { on: On::Strip(tracks[25]), x: 0.5, y: 0.5 };
        people.set(ben(Cursor { view: Some(View::Mixer), spot: Some(spot), ..Default::default() }), &project);
        // A mixer of which ten strips fit.
        let mixer = |ui: &mut Ui, people: &mut People| {
            people.enter(ui, View::Mixer, SCREEN);
            egui::ScrollArea::horizontal().show(ui, |ui| {
                let (area, _) = ui.allocate_exact_size(vec2(3000.0, 500.0), egui::Sense::hover());
                for (i, track) in tracks.iter().enumerate() {
                    people.place_whole(ui, On::Strip(*track), Rect::from_min_size(area.min + vec2(i as f32 * 100.0, 0.0), vec2(100.0, 500.0)), SCREEN);
                }
            });
        };
        let rank = |people: &People| people.others[0].drawn.as_ref().map(|d| d.to.rank);
        frame(&ctx, &mut people, None, mixer);
        assert!(rank(&people).is_some_and(|r| r > 1), "it is out of sight, at the edge");
        people.look_for(View::Mixer, spot);
        let found = (0..60).find(|_| {
            frame(&ctx, &mut people, None, mixer);
            rank(&people) == Some(0)
        });
        assert!(found.is_some());
        // What never comes up isn't scrolled to whenever it does.
        people.look_for(View::Devices, spot);
        for _ in 0..6 {
            frame(&ctx, &mut people, None, |_, _| {});
        }
        people.enter(&Ui::new(ctx.clone(), egui::Id::new("later"), egui::UiBuilder::new()), View::Devices, SCREEN);
        assert_eq!(people.sought(), None);
    }
}
