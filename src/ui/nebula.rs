//! The Nebula panel: every sample and video in the browser's folders as a point, those alike close
//! together (`crate::nebula`), to go through by ear instead of by name. What is done with a point is
//! what the browser does with a file (`Browser::file`).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Rgba, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};
use eframe::{egui_wgpu, wgpu};

use super::browser::{Action, Browser, NO_FOLDERS};
use super::{theme, widgets};
use crate::nebula::{Cloud, Kind, Known, Nebula};
use crate::session::{ClipDrag, Session};

/// How near a point the pointer is on it, in points of the screen.
const NEAR: f32 = 11.0;
/// Sweeping, how long after one file the next is played at the soonest.
const SWEEP: Duration = Duration::from_millis(90);
/// How long the points take to where they lie now.
const MOVES: Duration = Duration::from_millis(900);
/// How far it can be zoomed in.
const CLOSEST: f32 = 80.0;
/// The room round the whole of it.
const ROOM: f32 = 22.0;
/// How many of the files most like the one picked it is joined to.
const JOINED: usize = 6;
/// Up to how many points in sight have their names beside them.
const NAMED: usize = 60;
/// Closer than this, the kinds are not called by their names any more.
const KINDS_UP_TO: f32 = 3.0;
/// How many files a search finds at most for each to have a light about it.
const LIT: usize = 300;
/// How far a light reaches, in points of the screen.
const REACH: f32 = 9.0;

/// The colour of a kind of sound: the theme's own for this and that, which it keeps well apart, and
/// what is between two of them.
fn color(kind: Kind) -> Color32 {
    let p = theme::current();
    match kind {
        Kind::Kick => p.arm,
        Kind::Percussion => p.arm.lerp_to_gamma(p.mute, 0.5),
        Kind::Snare => p.mute,
        Kind::Hat => p.solo,
        Kind::Bass => p.arm.lerp_to_gamma(p.violet, 0.55),
        Kind::Note => p.solo.lerp_to_gamma(p.live, 0.5),
        Kind::Texture => p.violet,
        Kind::Loop => p.live,
        Kind::Video => p.text,
    }
}

/// Which part of it is seen: what lies in the middle, and how many times larger than the whole.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Sight {
    middle: [f32; 2],
    zoom: f32,
}

impl Sight {
    /// The same, moved so that the edge of the whole is no further in than the panel's.
    fn within(self, [low, high]: [[f32; 2]; 2]) -> Sight {
        let middle = [0, 1].map(|c| {
            let whole = (low[c] + high[c]) / 2.0;
            let off = ((high[c] - low[c]) / 2.0 * (1.0 - 1.0 / self.zoom)).max(0.0);
            whole + (self.middle[c] - whole).clamp(-off, off)
        });
        Sight { middle, ..self }
    }
}

/// Where what lies somewhere is seen in the panel.
#[derive(Clone, Copy)]
struct Lens {
    middle: Pos2,
    of: [f32; 2],
    /// Points of the screen for one across and one up.
    scale: Vec2,
}

impl Lens {
    fn new(rect: Rect, [low, high]: [[f32; 2]; 2], sight: Option<Sight>) -> Lens {
        let size = [high[0] - low[0], high[1] - low[1]];
        let sight = sight.unwrap_or(Sight { middle: [0, 1].map(|c| (low[c] + high[c]) / 2.0), zoom: 1.0 });
        let room = (rect.size() - Vec2::splat(ROOM * 2.0)).max(Vec2::splat(20.0));
        Lens { middle: rect.center(), of: sight.middle, scale: vec2(room.x / size[0], room.y / size[1]) * sight.zoom }
    }

    fn see(&self, at: [f32; 2]) -> Pos2 {
        self.middle + vec2(at[0] - self.of[0], self.of[1] - at[1]) * self.scale
    }

    fn at(&self, p: Pos2) -> [f32; 2] {
        let off = (p - self.middle) / self.scale;
        [self.of[0] + off.x, self.of[1] - off.y]
    }
}

/// What the points were last drawn from; other than that, they have to be made anew.
#[derive(Clone, PartialEq)]
struct Drawn {
    cloud: u64,
    filter: String,
    hidden: Vec<Kind>,
    palette: theme::Palette,
}

pub struct Panel {
    pub nebula: Nebula,
    cloud: Arc<Cloud>,
    filter: String,
    hidden: HashSet<Kind>,
    /// Whether what the pointer comes over plays.
    sweep: bool,
    swept: Option<Instant>,
    sight: Option<Sight>,
    /// The file taken hold of, while the pointer drags.
    held: Option<Arc<Known>>,
    /// Which points of the cloud there are to see, and whether the filter has them.
    lit: Vec<(usize, bool)>,
    drawn: Option<Drawn>,
    points: Arc<Points>,
    moved: Option<Instant>,
    /// Those most like the one picked, and the cloud and file that is of.
    joined: (u64, Option<usize>, Vec<usize>),
    /// When it was last shown, and what it last knew of the files.
    pass: u64,
    seen: u64,
    focused: bool,
    /// Where it was last drawn.
    #[cfg(test)]
    lens: Option<Lens>,
    #[cfg(test)]
    graph: Rect,
}

impl Panel {
    pub fn new(nebula: Nebula) -> Self {
        Self {
            nebula,
            cloud: Default::default(),
            filter: String::new(),
            hidden: HashSet::new(),
            sweep: false,
            swept: None,
            sight: None,
            held: None,
            lit: Vec::new(),
            drawn: None,
            points: Default::default(),
            moved: None,
            joined: (0, None, Vec::new()),
            pass: 0,
            seen: 0,
            focused: true,
            #[cfg(test)]
            lens: None,
            #[cfg(test)]
            graph: Rect::NOTHING,
        }
    }

    /// Where the point of the file at `path` was last seen.
    #[cfg(test)]
    pub fn seen_at(&self, path: &Path) -> Option<Pos2> {
        Some(self.lens?.see(self.cloud.stars[self.cloud.find(path)?].at))
    }

    /// Where the points are drawn.
    #[cfg(test)]
    pub fn graph(&self) -> Rect {
        self.graph
    }

    /// Has the files looked for where the settings say, when they may be others than the last time:
    /// each time it comes into sight, mms to the front or the browser is told of a change.
    fn keep_up(&mut self, ctx: &egui::Context, browser: &Browser) -> Vec<std::path::PathBuf> {
        let folders = crate::config::settings().browser_folders;
        let (pass, focused) = (ctx.cumulative_pass_nr(), ctx.input(|i| i.focused));
        let back = pass > self.pass + 1 || (focused && !self.focused) || browser.refreshed() != self.seen;
        (self.pass, self.focused, self.seen) = (pass, focused, browser.refreshed());
        if back || !self.nebula.looks_in(&folders) {
            self.nebula.look(&folders);
        }
        self.cloud = self.nebula.cloud();
        folders
    }

    pub fn show(&mut self, ui: &mut Ui, session: &mut Session, browser: &mut Browser) -> Vec<Action> {
        let mut actions = Vec::new();
        let folders = self.keep_up(ui.ctx(), browser);
        let cloud = self.cloud.clone();
        let (painter, graph) = widgets::table(ui, |table| {
            let there = cloud.stars.len();
            let detail = match cloud.left {
                0 => there.to_string(),
                left => format!("{there} of {}", there + left),
            };
            let title = table.title_with("Nebula", &detail, |ui| {
                if widgets::segment(ui, self.sweep, "Sweep").on_hover_text("Plays each file the pointer comes over; without it, hold Shift for that").clicked() {
                    self.sweep = !self.sweep;
                }
                if ui.add_enabled_ui(self.sight.is_some(), |ui| widgets::segment(ui, false, "Fit")).inner.on_hover_text("Shows all of it, as a double-click beside the points does").clicked() {
                    self.sight = None;
                }
                browser.buttons(ui, session);
            });
            if !cloud.unread.is_empty() {
                let list: Vec<String> = cloud.unread.iter().take(12).map(|(path, why)| format!("{}: {why}", path.display())).collect();
                title.on_hover_text(format!("{} can't be read:\n{}", cloud.unread.len(), list.join("\n")));
            }
            table.line(|ui| widgets::text_field(ui, &mut self.filter, "Filter files"));
            let kinds: Vec<Kind> = Kind::ALL.into_iter().filter(|k| cloud.stars.iter().any(|s| s.of.kind == *k)).collect();
            if !kinds.is_empty() {
                let show = |ui: &mut Ui| {
                    for kind in &kinds {
                        let on = !self.hidden.contains(kind);
                        let tip = format!("{}\nClick to show or hide them, Alt-click to show them alone", kind.about());
                        if widgets::segment_in(ui, on, kind.label(), color(*kind)).on_hover_text(tip).clicked() {
                            if ui.input(|i| i.modifiers.alt) {
                                self.hidden = Kind::ALL.into_iter().filter(|k| k != kind).collect();
                            } else if !self.hidden.remove(kind) {
                                self.hidden.insert(*kind);
                            }
                        }
                    }
                };
                table.area(|ui| widgets::segments(ui, show));
            }
            table.graph("Nebula", table.room(), Sense::click_and_drag())
        });
        if cloud.stars.is_empty() {
            let text = match (folders.is_empty(), cloud.looking || cloud.left > 0) {
                (true, _) => NO_FOLDERS,
                (_, true) => "Listening to your files…",
                _ => "No samples or videos in the browser's folders",
            };
            widgets::placeholder(&painter, graph.rect, text);
            return actions;
        }
        self.remake(ui.ctx());
        self.steer(ui, &graph);
        let lens = Lens::new(graph.rect, cloud.corners, self.sight);
        #[cfg(test)]
        {
            (self.lens, self.graph) = (Some(lens), graph.rect);
        }
        let on = self.point(ui, &graph, lens, session, browser, &mut actions);
        self.paint(ui, &painter, graph.rect, lens, on, session, browser.selected.as_deref());
        actions
    }

    /// Makes the points anew where what they show has changed.
    fn remake(&mut self, ctx: &egui::Context) {
        let hidden = Kind::ALL.into_iter().filter(|k| self.hidden.contains(k)).collect();
        let drawn = Drawn { cloud: self.cloud.made, filter: self.filter.to_lowercase(), hidden, palette: theme::current() };
        if self.drawn.as_ref() == Some(&drawn) {
            return;
        }
        let stars = &self.cloud.stars;
        self.lit = (0..stars.len()).filter(|i| !self.hidden.contains(&stars[*i].of.kind)).map(|i| (i, stars[i].of.entry.has(&drawn.filter))).collect();
        if self.drawn.as_ref().is_none_or(|d| d.cloud != drawn.cloud) {
            self.moved = Some(Instant::now());
        }
        // From where each was last headed; one that wasn't there comes up where it lies.
        let before: HashMap<*const Known, ([f32; 2], f32)> = self.points.stars.iter().map(|s| (Arc::as_ptr(&s.of), (s.at, s.sizes[1]))).collect();
        let dim = theme::text_dim();
        let light = if !drawn.filter.is_empty() && self.lit.iter().filter(|l| l.1).count() <= LIT { 0.35 } else { 0.0 };
        let points = self.lit.iter().map(|(i, has)| {
            let star = &stars[*i];
            // A few bright ones among many faint: how loud it is.
            let bright = star.of.brightness;
            let (color, size, light) = match has {
                true => (color(star.of.kind).gamma_multiply(0.55 + 0.45 * bright), 0.75 + 1.15 * bright, light),
                false => (dim.gamma_multiply(0.3), 0.6, 0.0),
            };
            let (from, was) = before.get(&Arc::as_ptr(&star.of)).copied().unwrap_or((star.at, 0.0));
            Point { of: star.of.clone(), before: from, at: star.at, color, sizes: [was, size], light }
        });
        let mut points: Vec<Point> = points.collect();
        // The bright ones, and those searched for, over the others.
        points.sort_by(|a, b| a.sizes[1].total_cmp(&b.sizes[1]));
        self.points = Arc::new(Points { made: self.points.made + 1, stars: points });
        self.drawn = Some(drawn);
        ctx.request_repaint();
    }

    /// Zooms and moves what is seen as timelines do: pinched or scrolled with Cmd, scrolled, and dragged
    /// beside the points.
    fn steer(&mut self, ui: &Ui, graph: &egui::Response) {
        let [low, high] = self.cloud.corners;
        let lens = Lens::new(graph.rect, [low, high], self.sight);
        let now = self.sight.unwrap_or(Sight { middle: lens.of, zoom: 1.0 });
        let mut next = now;
        if graph.contains_pointer() {
            let (scroll, zoom, pointer) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.pointer.hover_pos()));
            if zoom != 1.0
                && let Some(p) = pointer
            {
                next.zoom = (now.zoom * zoom).clamp(1.0, CLOSEST);
                // What is under the pointer stays there.
                let (under, by) = (lens.at(p), now.zoom / next.zoom);
                next.middle = [0, 1].map(|c| under[c] + (now.middle[c] - under[c]) * by);
            }
            next.middle = [next.middle[0] - scroll.x / lens.scale.x, next.middle[1] + scroll.y / lens.scale.y];
        }
        if graph.drag_started() {
            let pressed = ui.input(|i| i.pointer.press_origin());
            self.held = pressed.and_then(|p| self.nearest(lens, p)).map(|i| self.cloud.stars[i].of.clone());
        }
        if graph.dragged() && self.held.is_none() {
            let by = graph.drag_delta();
            next.middle = [next.middle[0] - by.x / lens.scale.x, next.middle[1] + by.y / lens.scale.y];
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        if next != now {
            self.sight = Some(next.within([low, high])).filter(|s| s.zoom > 1.0);
        }
    }

    /// The point nearest to `p` that there is to pick, if one is near.
    fn nearest(&self, lens: Lens, p: Pos2) -> Option<usize> {
        let near = self.lit.iter().filter(|l| l.1).map(|(i, _)| (*i, lens.see(self.cloud.stars[*i].at).distance_sq(p))).filter(|n| n.1 < NEAR * NEAR);
        near.min_by(|a, b| a.1.total_cmp(&b.1)).map(|n| n.0)
    }

    /// What the pointer does, as the browser does it. Gives the point it is on.
    fn point(&mut self, ui: &Ui, graph: &egui::Response, lens: Lens, session: &mut Session, browser: &mut Browser, actions: &mut Vec<Action>) -> Option<usize> {
        let dragging = graph.dragged() || graph.drag_stopped();
        // Of what is dragged here from elsewhere, only clips are for a file.
        let from_elsewhere = !dragging && egui::DragAndDrop::has_any_payload(ui.ctx()) && !egui::DragAndDrop::has_payload_of_type::<ClipDrag>(ui.ctx());
        let on = match dragging {
            true => self.held.as_ref().and_then(|k| self.cloud.find(&k.entry.path)),
            false if graph.contains_pointer() && !from_elsewhere => ui.input(|i| i.pointer.latest_pos()).and_then(|p| self.nearest(lens, p)),
            false => None,
        };
        let Some(index) = on else {
            if graph.double_clicked() {
                self.sight = None;
            } else if graph.clicked()
                && let Some(preview) = session.preview_file.as_mut().filter(|p| p.playing())
            {
                session.preview_command = Some(preview.pause());
            }
            return None;
        };
        let file = self.cloud.stars[index].of.clone();
        browser.file(graph, &file.entry, file.file_kind, actions);
        let sweeps = (self.sweep || ui.input(|i| i.modifiers.shift)) && graph.hovered() && !dragging;
        if sweeps && browser.selected.as_ref() != Some(&file.entry.path) {
            match self.swept.map(|s| s.elapsed()).filter(|since| *since < SWEEP) {
                Some(since) => ui.ctx().request_repaint_after(SWEEP - since),
                None => {
                    self.swept = Some(Instant::now());
                    browser.pick(&file.entry, file.file_kind, actions);
                }
            }
        }
        if !dragging {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        Some(index)
    }

    fn paint(&mut self, ui: &Ui, painter: &egui::Painter, rect: Rect, lens: Lens, on: Option<usize>, session: &Session, selected: Option<&Path>) {
        let ppp = ui.ctx().pixels_per_point();
        let zoom = self.sight.map_or(1.0, |s| s.zoom);
        let stars = &self.cloud.stars;
        let way = self.moved.map_or(1.0, |m| m.elapsed().as_secs_f32() / MOVES.as_secs_f32()).min(1.0);
        if way < 1.0 {
            ui.ctx().request_repaint();
        } else {
            self.moved = None;
        }
        // As large as the room each has allows.
        let room = (rect.area() / self.lit.len().max(1) as f32).sqrt() * zoom;
        let radius = ((room / zoom * 0.1).clamp(0.55, 2.0) * zoom.sqrt()).min(4.0);
        let playing = session.preview_file.as_ref().filter(|p| p.playing()).and_then(|p| self.cloud.find(&p.path));
        let number = |star: Option<usize>| star.and_then(|i| self.points.stars.iter().position(|p| Arc::ptr_eq(&p.of, &stars[i].of)));
        painter.add(egui_wgpu::Callback::new_paint_callback(
            painter.clip_rect(),
            Sky { points: self.points.clone(), lens, rect: painter.clip_rect(), ppp, radius: radius * ppp, way, pointed: number(on), playing: number(playing) },
        ));

        let picked = selected.and_then(|p| self.cloud.find(p)).filter(|i| self.lit.iter().any(|l| l.0 == *i));
        if (self.joined.0, self.joined.1) != (self.cloud.made, picked) {
            let alike = picked.map_or(Vec::new(), |i| self.cloud.alike(i, JOINED).into_iter().map(|a| a.0).collect());
            self.joined = (self.cloud.made, picked, alike);
        }
        let mut taken: Vec<Rect> = Vec::new();
        if let Some(picked) = picked {
            let from = lens.see(stars[picked].at);
            for other in self.joined.2.iter().filter(|i| !self.hidden.contains(&stars[**i].of.kind)) {
                painter.line_segment([from, lens.see(stars[*other].at)], Stroke::new(1.0_f32, theme::select().gamma_multiply(0.35)));
            }
            painter.circle_stroke(from, radius + 4.0, Stroke::new(1.5_f32, theme::select()));
        }
        if let Some(on) = on {
            painter.circle_stroke(lens.see(stars[on].at), radius + 3.0, Stroke::new(1.5_f32, color(stars[on].of.kind)));
        }
        // The name of what is pointed at before all others, then that of the one picked.
        let first = on.into_iter().chain(picked.filter(|p| Some(*p) != on));
        for i in first {
            name(painter, rect, lens.see(stars[i].at), &stars[i].of.entry.name, theme::text(), true, &mut taken);
        }
        let in_sight: Vec<usize> = self.lit.iter().filter(|l| l.1).map(|l| l.0).filter(|i| rect.contains(lens.see(stars[*i].at))).take(NAMED + 1).collect();
        if in_sight.len() <= NAMED {
            for i in in_sight.into_iter().filter(|i| Some(*i) != on && Some(*i) != picked) {
                name(painter, rect, lens.see(stars[i].at), &stars[i].of.entry.name, theme::text_dim(), false, &mut taken);
            }
        } else if zoom < KINDS_UP_TO {
            self.name_kinds(painter, rect, lens, &mut taken);
        }
    }

    /// Calls each kind by its name in the middle of where most of it lies.
    fn name_kinds(&self, painter: &egui::Painter, rect: Rect, lens: Lens, taken: &mut Vec<Rect>) {
        let mut of: HashMap<Kind, Vec<[f32; 2]>> = HashMap::new();
        for (i, _) in self.lit.iter().filter(|l| l.1) {
            of.entry(self.cloud.stars[*i].of.kind).or_default().push(self.cloud.stars[*i].at);
        }
        let mut kinds: Vec<(Kind, Vec<[f32; 2]>)> = of.into_iter().collect();
        kinds.sort_by_key(|(kind, at)| (std::cmp::Reverse(at.len()), kind.key()));
        for (kind, mut at) in kinds {
            let middle = [0, 1].map(|c| {
                let half = at.len() / 2;
                at.select_nth_unstable_by(half, |a, b| a[c].total_cmp(&b[c])).1[c]
            });
            let text = painter.layout_no_wrap(kind.label().to_uppercase(), FontId::proportional(10.0), theme::text());
            let place = Align2::CENTER_CENTER.anchor_size(lens.see(middle), text.size());
            if !rect.contains_rect(place) || taken.iter().any(|t| t.intersects(place.expand(2.0))) {
                continue;
            }
            taken.push(place);
            // Edged with what is behind it, to be read over the points without hiding them.
            for off in [vec2(-1.0, 0.0), vec2(1.0, 0.0), vec2(0.0, -1.0), vec2(0.0, 1.0)] {
                painter.galley_with_override_text_color(place.min + off, text.clone(), theme::bg());
            }
            painter.galley(place.min, text, theme::text());
        }
    }
}

/// Writes a name beside a point, on the side there is room on, or above it where neither has any, unless
/// one is there already.
fn name(painter: &egui::Painter, rect: Rect, at: Pos2, text: &str, color: Color32, always: bool, taken: &mut Vec<Rect>) {
    let galley = painter.layout_no_wrap(text.to_string(), FontId::proportional(if always { 12.0 } else { 10.0 }), color);
    let size = galley.size();
    let (right, left) = (at.x + 16.0, at.x - 16.0 - size.x);
    let (left, top) = if right + size.x < rect.right() {
        (right, at.y - size.y / 2.0)
    } else if left > rect.left() + 4.0 {
        (left, at.y - size.y / 2.0)
    } else {
        let above = at.y - 14.0 - size.y;
        (((rect.left() + rect.right() - size.x) / 2.0).max(rect.left() + 4.0), if above > rect.top() { above } else { at.y + 14.0 })
    };
    let top = top.clamp(rect.top() + 3.0, (rect.bottom() - size.y - 3.0).max(rect.top() + 3.0));
    let place = Rect::from_min_size(pos2(left, top), size);
    if !always && taken.iter().any(|t| t.intersects(place)) {
        return;
    }
    if always {
        painter.rect_filled(place.expand2(vec2(5.0, 2.0)), 0.0, theme::panel().gamma_multiply(0.9));
    }
    taken.push(place.expand(1.0));
    painter.add(Shape::galley(place.min, galley, color));
}

/// A point as it is drawn, and the file it is of.
struct Point {
    of: Arc<Known>,
    before: [f32; 2],
    at: [f32; 2],
    color: Color32,
    sizes: [f32; 2],
    light: f32,
}

#[derive(Default)]
struct Points {
    /// Another number for each, by which the GPU's copy is known.
    made: u64,
    stars: Vec<Point>,
}

/// What the GPU draws: see `nebula.wgsl`.
struct Sky {
    points: Arc<Points>,
    lens: Lens,
    rect: Rect,
    ppp: f32,
    /// In pixels.
    radius: f32,
    way: f32,
    /// Which of the points the pointer is on, and which plays.
    pointed: Option<usize>,
    playing: Option<usize>,
}

struct Pipeline {
    stars: wgpu::RenderPipeline,
    group: wgpu::BindGroup,
    uniform: wgpu::Buffer,
    srgb: bool,
    /// The points on the GPU, how many, and which they are.
    held: Option<(u64, wgpu::Buffer, u32)>,
}

/// Builds the pipeline for the window's framebuffer; call once with egui's render state.
pub fn install(render: &egui_wgpu::RenderState) {
    let device = &render.device;
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("nebula"), source: wgpu::ShaderSource::Wgsl(include_str!("nebula.wgsl").into()) });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("nebula"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        }],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("nebula"), bind_group_layouts: &[&layout], push_constant_ranges: &[] });
    let over = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
    let star = wgpu::VertexBufferLayout { array_stride: STAR_BYTES as u64, step_mode: wgpu::VertexStepMode::Instance, attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32x3] };
    let stars = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("nebula"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_star"), compilation_options: Default::default(), buffers: &[star] },
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_star"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState { format: render.target_format, blend: Some(wgpu::BlendState { color: over, alpha: over }), write_mask: wgpu::ColorWrites::ALL })],
        }),
        multiview: None,
        cache: None,
    });
    let uniform = device.create_buffer(&wgpu::BufferDescriptor { label: Some("nebula"), size: 48, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("nebula"), layout: &layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }] });
    render.renderer.write().callback_resources.insert(Pipeline { stars, group, uniform, srgb: render.target_format.is_srgb(), held: None });
}

/// Two places, a colour, two sizes and a light, as `vs_star` takes them.
const STAR_BYTES: usize = 11 * 4;

fn bytes(values: impl IntoIterator<Item = f32>) -> Vec<u8> {
    values.into_iter().flat_map(f32::to_ne_bytes).collect()
}

impl Pipeline {
    /// Puts `points` on the GPU, if they aren't those there.
    fn hold(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, points: &Points) {
        if self.held.as_ref().is_some_and(|h| h.0 == points.made) {
            return;
        }
        let encode = |c: Color32| if self.srgb { Rgba::from(c).to_array() } else { c.to_array().map(|v| v as f32 / 255.0) };
        let stars = bytes(points.stars.iter().flat_map(|s| s.before.into_iter().chain(s.at).chain(encode(s.color)).chain(s.sizes).chain([s.light])));
        let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some("nebula"), size: stars.len().max(STAR_BYTES) as u64, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        queue.write_buffer(&buffer, 0, &stars);
        self.held = Some((points.made, buffer, points.stars.len() as u32));
    }
}

impl egui_wgpu::CallbackTrait for Sky {
    fn prepare(&self, device: &wgpu::Device, queue: &wgpu::Queue, _screen: &egui_wgpu::ScreenDescriptor, _encoder: &mut wgpu::CommandEncoder, resources: &mut egui_wgpu::CallbackResources) -> Vec<wgpu::CommandBuffer> {
        let Some(p) = resources.get_mut::<Pipeline>() else { return Vec::new() };
        p.hold(device, queue, &self.points);
        let scale = self.lens.scale / self.rect.size() * 2.0;
        let middle = (self.lens.middle - self.rect.min) / self.rect.size();
        let offset = [middle.x * 2.0 - 1.0 - self.lens.of[0] * scale.x, 1.0 - middle.y * 2.0 - self.lens.of[1] * scale.y];
        let pixels = self.rect.size() * self.ppp;
        let number = |n: Option<usize>| n.map_or(-1.0, |n| n as f32);
        let values = [scale.x, scale.y, offset[0], offset[1], pixels.x, pixels.y, self.radius, self.way, number(self.pointed), number(self.playing), REACH * self.ppp, 0.0];
        queue.write_buffer(&p.uniform, 0, &bytes(values));
        Vec::new()
    }

    fn paint(&self, _info: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &egui_wgpu::CallbackResources) {
        let Some(p) = resources.get::<Pipeline>() else { return };
        let Some((_, stars, count)) = &p.held else { return };
        pass.set_pipeline(&p.stars);
        pass.set_bind_group(0, &p.group, &[]);
        pass.set_vertex_buffer(0, stars.slice(..));
        pass.draw(0..4, 0..*count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn however_far_it_is_moved_it_stays_in_sight() {
        for i in 1..2000 {
            let (low, size) = (i as f32 * 0.000317 - 0.3, i as f32 * 0.00071);
            let corners = [[low, -low], [low + size, size - low]];
            for zoom in [1.0, 1.0000001, 1.7, CLOSEST] {
                for by in [-9.0, 0.0, 9.0] {
                    let sight = Sight { middle: [by, -by], zoom }.within(corners);
                    let (room, middle) = (size / 2.0 / zoom, sight.middle[0]);
                    assert!(middle - room > low - 1e-5 && middle + room < low + size + 1e-5, "{corners:?} {sight:?}");
                }
            }
        }
    }
}
