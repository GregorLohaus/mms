//! What was on the screen, in words: the windows, panels and controls a frame showed and what each
//! was called, stood at and was in. It is read from the tree egui makes of them for screen readers,
//! which the widgets name themselves in (`widgets::name`, `Response::widget_info`). As that takes
//! egui time, only a frame that is to be read makes one (`ask`).
//!
//! What stands in text fields is never in here, only that there is one, nor what is to be kept out of
//! reports (`hide`).

use eframe::egui::accesskit::{Node, Role, Toggled};
use eframe::egui::{self, Id, IdMap, LayerId, Order, Pos2, Rect, Response, pos2};

/// How much of something is to be in an area, each way across, for it to be one of those in it.
const MOSTLY: f32 = 0.5;

/// How long the list of what is in an area gets at most, and the text of one thing in it.
const LETTERS: usize = 12_000;
const TEXT: usize = 80;

/// How many things one in another are looked through for one with a name.
const DEEP: usize = 64;

/// Who has egui make the tree, kept in its memory.
#[derive(Clone, Default)]
struct Tree {
    /// This frame's is to be read.
    asked: bool,
    /// A screen reader reads each frame's.
    reader: bool,
    /// Where this frame shows what isn't to be read.
    hidden: Vec<Rect>,
}

impl Tree {
    fn of<R>(ctx: &egui::Context, with: impl FnOnce(&mut Self) -> R) -> R {
        ctx.data_mut(|d| with(d.get_temp_mut_or_default(Id::new("report_tree"))))
    }
}

/// Has the frame about to begin make the tree, for `Screen::read` at its end.
pub fn ask(ctx: &egui::Context) {
    Tree::of(ctx, |t| t.asked = true);
    ctx.enable_accesskit();
}

/// Keeps what `shown` says out of reports, also out of their pictures of this frame: what lets
/// someone into a session is for nobody else.
pub fn hide(shown: &Response) {
    Tree::of(&shown.ctx, |t| t.hidden.push(shown.rect.expand(1.0)));
}

/// Whether `rect` is mostly in `area`, or `area` in it, each way across.
pub fn mostly_in(rect: Rect, area: Rect) -> bool {
    let inside = rect.intersect(area);
    let most = rect.size().min(area.size()) * MOSTLY;
    inside.is_positive() && inside.width() >= most.x && inside.height() >= most.y
}

/// Something on the screen that is called something, or that can be worked.
struct Part {
    id: Id,
    /// What it is in, by its place in the list: that comes before it.
    parent: Option<usize>,
    layer: LayerId,
    /// The part of the screen it has, as far as it isn't scrolled out of sight.
    rect: Rect,
    /// It has others in it: a window, a panel, a device's card, a table.
    holds: bool,
    /// What it is, unless its name says it.
    kind: &'static str,
    name: String,
    /// What it stands at.
    value: String,
    on: bool,
    disabled: bool,
    /// Where what can be seen is listed, it is too: not what has no name and is no kind of control (a
    /// scroll area), nor what is only there to be dragged (a window's edges, the lines between panels).
    listed: bool,
}

impl Part {
    /// `slider "Cutoff" = 1.2 kHz`, `button "Mute" (on)`, `Devices`.
    fn text(&self) -> String {
        let name = match self.name.as_str() {
            "" if self.kind.is_empty() => "a control without a name".to_string(),
            "" => String::new(),
            name if self.kind.is_empty() => name.to_string(),
            name => format!("\"{name}\""),
        };
        let mut out = [self.kind, &name].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
        if !self.value.is_empty() {
            out += &format!(" = {}", self.value);
        }
        for (is, word) in [(self.on, " (on)"), (self.disabled, " (disabled)")] {
            if is {
                out += word;
            }
        }
        out
    }
}

/// What a frame showed.
pub struct Screen {
    parts: Vec<Part>,
    /// The panels' layer, then each window, menu and hover text, the front one last.
    layers: Vec<(LayerId, Rect)>,
    /// What had the keyboard.
    focused: Option<Id>,
    pointer: Option<Pos2>,
    /// Where it showed what isn't for reports.
    pub hidden: Vec<Rect>,
}

/// How large `rect` is, in points.
pub fn size(rect: Rect) -> String {
    format!("{:.0}×{:.0}", rect.width(), rect.height())
}

/// Where in the window `rect` is, in points.
pub fn place(rect: Rect) -> String {
    format!("at {:.0},{:.0}, {}", rect.left(), rect.top(), size(rect))
}

fn word(role: Role) -> &'static str {
    match role {
        Role::Button => "button",
        Role::Slider => "slider",
        Role::SpinButton => "number",
        Role::ComboBox => "drop-down",
        Role::TextInput | Role::MultilineTextInput | Role::PasswordInput => "text field",
        Role::CheckBox => "checkbox",
        Role::RadioButton => "choice",
        Role::ColorWell => "colour",
        Role::Link => "link",
        Role::Label => "text",
        Role::Image => "picture",
        Role::Window => "window",
        _ => "",
    }
}

/// Which edge or corner of the window in `layer` is dragged by `id`, if it is one: egui makes those,
/// and has no names for them.
fn edge(layer: LayerId, id: Id) -> Option<&'static str> {
    let edges = Id::new(layer).with("edge_drag");
    let parts = [
        ("left", "left edge"),
        ("right", "right edge"),
        ("top", "top edge"),
        ("bottom", "bottom edge"),
        ("left_top", "top left corner"),
        ("right_top", "top right corner"),
        ("left_bottom", "bottom left corner"),
        ("right_bottom", "bottom right corner"),
    ];
    parts.into_iter().find(|(part, _)| edges.with(part) == id).map(|(_, name)| name)
}

/// What `node` is called, and what it stands at.
fn name_and_value(node: &Node) -> (String, String) {
    let text = |t: Option<&str>| {
        let text = t.unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
        text.char_indices().nth(TEXT).map(|(end, _)| format!("{}…", &text[..end])).unwrap_or(text)
    };
    match node.role() {
        Role::Label => (text(node.value()), String::new()),
        Role::TextInput | Role::MultilineTextInput | Role::PasswordInput => (text(node.label().or(node.placeholder())), String::new()),
        _ => {
            let value = text(node.value());
            let value = if value.is_empty() { node.numeric_value().map_or(value, |v| v.to_string()) } else { value };
            (text(node.label()), value)
        }
    }
}

impl Screen {
    /// What this frame showed, if it was asked for. Call it in every frame, once all is drawn: the
    /// tree is made for screen readers too, and goes on being made where one reads it.
    pub fn read(ctx: &egui::Context) -> Option<Self> {
        let made = ctx.viewport(|v| v.this_pass.accesskit_state.is_some());
        let Tree { asked, reader, hidden } = Tree::of(ctx, |t| {
            if !t.asked {
                t.reader = made;
            }
            let reader = t.reader;
            std::mem::replace(t, Tree { reader, ..Default::default() })
        });
        if !asked {
            return None;
        }
        if !reader {
            ctx.disable_accesskit();
        }
        let (areas, focused) = ctx.memory(|m| (m.layer_ids().filter_map(|l| Some((l, m.area_rect(l.id)?))).collect::<Vec<_>>(), m.focused()));
        let pointer = ctx.input(|i| i.pointer.latest_pos().filter(|_| i.pointer.has_pointer()));
        ctx.viewport(|v| {
            let tree = v.this_pass.accesskit_state.as_ref()?;
            let widgets = &v.this_pass.widgets;
            // Areas are remembered after they have gone: those that are there have drawn something.
            let layers: Vec<_> = areas.into_iter().filter(|(l, _)| widgets.get_layer(*l).next().is_some()).collect();
            let mut parts: Vec<Part> = Vec::new();
            let mut holders: IdMap<usize> = IdMap::default();
            for (layer, _) in &layers {
                let area = layer.id.with("move");
                for w in widgets.get_layer(*layer) {
                    let Some(node) = tree.nodes.get(&w.id) else { continue };
                    let (name, value) = name_and_value(node);
                    let is_area = w.id == area;
                    let holds = is_area || matches!(node.role(), Role::Group | Role::Row | Role::GenericContainer | Role::Pane);
                    if holds && !is_area && name.is_empty() {
                        continue;
                    }
                    let up = std::iter::successors(tree.parent_map.get(&w.id), |id| tree.parent_map.get(id)).take(DEEP);
                    let parent = up.chain([&area]).find_map(|id| holders.get(id).copied()).filter(|p| parts[*p].layer == *layer);
                    // A table that is all there is in a panel, and called what that is: they are one.
                    if let Some(p) = parent.filter(|p| holds && parts[*p].name == name) {
                        holders.insert(w.id, p);
                        continue;
                    }
                    let bounds = node.bounds().filter(|_| holds).map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)));
                    let rect = bounds.unwrap_or(w.interact_rect);
                    let rect = parent.map_or(rect, |p| rect.intersect(parts[p].rect));
                    if !rect.is_positive() {
                        continue;
                    }
                    let kind = match (is_area && name.is_empty(), layer.order) {
                        (true, Order::Foreground) => "menu",
                        (true, Order::Tooltip) => "hover text",
                        (true, _) => "window",
                        _ => word(node.role()),
                    };
                    if holds {
                        holders.insert(w.id, parts.len());
                    }
                    let name = if kind == "text" && hidden.iter().any(|h| h.contains(rect.center())) { "(kept out of reports)".into() } else { name };
                    let edge = edge(*layer, w.id);
                    let listed = edge.is_none() && node.role() != Role::Splitter && (holds || !kind.is_empty() || !name.is_empty());
                    let name = edge.map_or(name, String::from);
                    let on = node.toggled() == Some(Toggled::True);
                    parts.push(Part { id: w.id, parent, layer: *layer, rect, holds, kind, name, value, on, disabled: node.is_disabled(), listed });
                }
            }
            Some(Self { parts, layers, focused, pointer, hidden })
        })
    }

    /// The smallest thing at `at` that `fits`, of what is in front there. Text is part of what it is in.
    fn at(&self, at: Pos2, fits: impl Fn(&Part) -> bool) -> Option<usize> {
        let (layer, _) = self.layers.iter().rev().find(|(l, rect)| l.order != Order::Tooltip && rect.contains(at))?;
        let there = self.parts.iter().enumerate().filter(|(_, p)| p.layer == *layer && p.rect.contains(at) && p.kind != "text" && fits(p));
        // Of two as large, what is drawn last.
        there.min_by(|(i, a), (j, b)| a.rect.area().total_cmp(&b.rect.area()).then(j.cmp(i))).map(|(i, _)| i)
    }

    /// The smallest thing there is to see at `at` that has a name: where it is, and what it is called.
    pub fn named_at(&self, at: Pos2) -> Option<(Rect, String)> {
        let i = self.at(at, |p| p.listed && (!p.name.is_empty() || p.holds))?;
        Some((self.parts[i].rect, self.describe(i)))
    }

    /// What `i` is in, from the outside in.
    fn path(&self, i: usize) -> Vec<usize> {
        let mut path: Vec<usize> = std::iter::successors(self.parts[i].parent, |i| self.parts[*i].parent).collect();
        path.reverse();
        path
    }

    /// What `i` is, and where: `slider "Cutoff" = 1.2 kHz in Devices › Polysynth`.
    fn describe(&self, i: usize) -> String {
        let within: Vec<String> = self.path(i).into_iter().map(|p| self.parts[p].text()).collect();
        let what = self.parts[i].text();
        if within.is_empty() { what } else { format!("{what} in {}", within.join(" › ")) }
    }

    /// What was worked: the widget `id` if one was, else what is at `at`, where there was none to
    /// work.
    pub fn worked(&self, id: Option<Id>, at: Pos2) -> Option<String> {
        let widget = id.and_then(|id| self.parts.iter().position(|p| p.id == id && !p.holds));
        widget.or_else(|| self.at(at, |p| p.holds)).map(|i| self.describe(i))
    }

    /// Whether any of `rect` in `layer` can be seen, rather than being under a window.
    pub fn in_sight(&self, layer: LayerId, rect: Rect) -> bool {
        let Some(depth) = self.layers.iter().position(|(l, _)| *l == layer) else { return false };
        let over = &self.layers[depth + 1..];
        let inner = rect.shrink2(rect.size() * 0.1);
        let points = [inner.center(), inner.left_top(), inner.right_top(), inner.left_bottom(), inner.right_bottom()];
        points.iter().any(|p| over.iter().all(|(_, r)| !r.contains(*p)))
    }

    /// What can be seen in `area`: the windows in front of one another, then the panels, each with the
    /// controls in it on its line and what else has some in it on lines of their own below.
    pub fn list(&self, area: Rect) -> String {
        let mut kept = vec![false; self.parts.len()];
        for (i, part) in self.parts.iter().enumerate() {
            // A title in what is called that would only say it again, in capitals or not.
            let again = part.kind == "text" && part.parent.is_some_and(|p| self.parts[p].name.eq_ignore_ascii_case(&part.name));
            if part.listed && !again && mostly_in(part.rect, area) && self.in_sight(part.layer, part.rect.intersect(area)) {
                kept[i] = true;
                self.path(i).into_iter().for_each(|p| kept[p] = true);
            }
        }
        let mut lines = Vec::new();
        for (layer, _) in self.layers.iter().rev() {
            for i in (0..kept.len()).filter(|i| kept[*i] && self.parts[*i].layer == *layer && self.parts[*i].parent.is_none()) {
                self.add_lines(&mut lines, i, 0, &kept);
            }
        }
        let mut room = LETTERS;
        let fit = lines.iter().take_while(|line| {
            room = room.saturating_sub(line.len());
            room > 0
        });
        let fit = fit.count().max(1);
        let more = lines.len().saturating_sub(fit);
        lines.truncate(fit);
        if more > 0 {
            lines.push(format!("… and {more} lines more"));
        }
        lines.join("\n")
    }

    /// A line for the part `i`, `depth` deep in others, and the controls in it, then those for what else
    /// is in it; of both only the `kept`.
    fn add_lines(&self, lines: &mut Vec<String>, i: usize, depth: usize, kept: &[bool]) {
        let within = (i + 1..kept.len()).filter(|c| kept[*c] && self.parts[*c].parent == Some(i));
        let (holders, controls): (Vec<usize>, Vec<usize>) = within.partition(|c| self.parts[*c].holds);
        let controls: Vec<String> = controls.into_iter().map(|c| self.parts[c].text()).collect();
        lines.push(format!("{}{}{}{}", "  ".repeat(depth), self.parts[i].text(), if controls.is_empty() { "" } else { ": " }, controls.join(", ")));
        for holder in holders {
            self.add_lines(lines, holder, depth + 1, kept);
        }
    }

    /// The whole window: the windows and menus in it, the front one first, then the panels behind
    /// them, each with what it has in it; what had the keyboard, and what the pointer was on.
    pub fn overview(&self) -> String {
        let mut lines = Vec::new();
        for (layer, _) in self.layers.iter().rev() {
            for (i, part) in self.parts.iter().enumerate().filter(|(_, p)| p.layer == *layer && p.holds && p.parent.is_none()) {
                let kind = if layer.order == Order::Background { "panel " } else { "" };
                // A menu's rows; of the others, only what has more in it.
                let within: Vec<String> = self.parts.iter().filter(|p| p.parent == Some(i) && (p.holds || part.kind == "menu")).map(Part::text).collect();
                lines.push(format!("{kind}{} {}{}{}", part.text(), place(part.rect), if within.is_empty() { "" } else { ": " }, within.join(", ")));
            }
        }
        let focused = self.focused.and_then(|id| self.parts.iter().position(|p| p.id == id));
        lines.push(format!("typing goes to: {}", focused.map_or("no field or control, so keys are shortcuts".into(), |i| self.describe(i))));
        lines.push(match self.pointer {
            Some(at) => format!("the pointer is at {:.0},{:.0}, on {}", at.x, at.y, self.at(at, |_| true).map_or("nothing".into(), |i| self.describe(i))),
            None => "the pointer is outside the window".into(),
        });
        lines.join("\n")
    }

    pub fn pointer(&self) -> Option<Pos2> {
        self.pointer
    }

    /// The whole window.
    pub fn rect(&self) -> Rect {
        self.layers.iter().find(|(l, _)| l.order == Order::Background).map_or(Rect::NOTHING, |l| l.1)
    }
}

#[cfg(test)]
pub mod tests {
    use eframe::egui::{Event, RawInput, Sense, Ui, UiBuilder, vec2};

    use super::*;
    use crate::model::{Device, Param, Uid};
    use crate::ui::widgets;

    pub const WINDOW: Rect = Rect { min: Pos2::ZERO, max: pos2(800.0, 600.0) };

    /// Where the panel's card is, and the window over the panel's right half.
    pub const CARD: Rect = Rect { min: pos2(20.0, 100.0), max: pos2(220.0, 300.0) };
    const OVER: Rect = Rect { min: pos2(400.0, 100.0), max: pos2(700.0, 170.0) };

    /// A panel with a card, whose first rows are a parameter and a switch, and a window.
    pub struct App {
        param: Param,
        on: bool,
        secret: String,
        line: Option<Id>,
        /// What was read of the last frame.
        pub screen: Option<Screen>,
    }

    impl App {
        pub fn new() -> Self {
            let mut param = Device::create("Polysynth", Uid(1)).unwrap().params.into_iter().find(|p| p.labels.is_empty()).unwrap();
            param.name = "Cutoff".into();
            Self { param, on: false, secret: "hunter2".into(), line: None, screen: None }
        }

        fn draw(&mut self, ctx: &egui::Context) {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                let child = |ui: &mut Ui, rect: Rect, name: &str| {
                    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
                    child.spacing_mut().item_spacing.y = 0.0;
                    widgets::name(&child, rect, name);
                    child
                };
                let mut panel = child(ui, WINDOW, "Devices");
                // All that is in the panel, called what that is.
                widgets::table_in(&mut panel, "all", WINDOW, |table| {
                    table.title("Devices", "");
                    widgets::table_in(table.ui(), "card", CARD, |table| {
                        table.name("Polysynth");
                        widgets::param_row(table, &mut self.param, None, Color32::RED, &[], true);
                        let ui = table.ui();
                        if widgets::segment(ui, self.on, "Mute").clicked() {
                            self.on = !self.on;
                        }
                        // This isn't called anything, and the line under it is only there to be dragged.
                        ui.allocate_exact_size(vec2(200.0, 20.0), Sense::click());
                        let line = ui.allocate_exact_size(vec2(200.0, 6.0), Sense::drag()).1;
                        widgets::name_line(&line, "Line between rows");
                        self.line = Some(line.id);
                    });
                    table.ui().put(Rect::from_min_size(OVER.center(), vec2(80.0, 20.0)), egui::Button::new("Under the window"));
                });
            });
            egui::Window::new("Render").title_bar(false).default_rect(OVER).show(ctx, |ui| {
                widgets::table(ui, |table| {
                    table.heading("Output");
                    table.row("File", |ui| widgets::text_field(ui, &mut self.secret, "a name"));
                    table.row("Format", |ui| widgets::Dropdown::new("format").show_value(ui, &mut 1, [(1, "WAV".to_string()), (2, "MP4".to_string())]));
                });
            });
        }

        /// Draws a frame with `events`, which is read if it is to be `asked` for.
        pub fn frame(&mut self, ctx: &egui::Context, events: &[Event], asked: bool) {
            if asked {
                ask(ctx);
            }
            let input = RawInput { screen_rect: Some(WINDOW), events: events.to_vec(), ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                self.draw(ctx);
                self.screen = Screen::read(ctx);
            });
        }

        /// What it shows once all has its place.
        pub fn seen(ctx: &egui::Context) -> Screen {
            let mut app = Self::new();
            (0..3).for_each(|_| app.frame(ctx, &[], false));
            app.frame(ctx, &[], true);
            app.screen.unwrap()
        }
    }

    use eframe::egui::Color32;

    #[test]
    fn only_a_frame_that_was_asked_for_is_read() {
        let (ctx, mut app) = (egui::Context::default(), App::new());
        for asked in [false, true, false, true, true, false] {
            app.frame(&ctx, &[], asked);
            assert_eq!(app.screen.is_some(), asked);
            let goes_on = ctx.viewport(|v| v.prev_pass.accesskit_state.is_some() || v.this_pass.accesskit_state.is_some());
            assert!(!goes_on);
        }
        // Where a screen reader has the trees made, they go on being made.
        ctx.enable_accesskit();
        for asked in [false, true, false, true] {
            app.frame(&ctx, &[], asked);
            assert_eq!(app.screen.is_some(), asked);
        }
        let made = ctx.run(RawInput::default(), |_| {}).platform_output.accesskit_update.is_some();
        assert!(made);
    }

    #[test]
    fn an_area_tells_what_can_be_seen_in_it() {
        let screen = App::seen(&egui::Context::default());
        let card = screen.list(CARD);
        assert!(card.starts_with("Devices\n  Polysynth: slider \"Cutoff\" = "), "{card}");
        assert!(card.ends_with(", button \"Mute\""), "nothing of what has no name: {card}");
        // The panel is told of once, not its table and that one's title as well.
        let all = screen.list(WINDOW);
        assert_eq!(all.to_lowercase().matches("devices").count(), 1, "{all}");
        // Only what is mostly in it, under what that is in.
        let row = screen.list(Rect::from_min_size(CARD.min + vec2(0.0, 2.0), vec2(150.0, 18.0)));
        assert!(row.starts_with("Devices\n  Polysynth: slider \"Cutoff\" = ") && !row.contains("Mute"), "{row}");
        // The window hides what is under it, and tells of its fields, but not what stands in them.
        let window = screen.list(OVER);
        assert!(window.starts_with("window \"Render\"\n  Output\n    File: text field \"a name\"\n    Format: drop-down = WAV"), "{window}");
        assert!(!window.contains("hunter2") && !window.contains("Under the window"), "{window}");
    }

    #[test]
    fn what_is_pointed_at_is_the_smallest_with_a_name() {
        let screen = App::seen(&egui::Context::default());
        let (rect, name) = screen.named_at(CARD.min + vec2(10.0, 10.0)).unwrap();
        assert!(name.starts_with("slider \"Cutoff\" = ") && name.ends_with(" in Devices › Polysynth"), "{name}");
        assert_eq!(rect.min, CARD.min);
        assert_eq!(screen.named_at(CARD.max - vec2(10.0, 10.0)), Some((CARD, "Polysynth in Devices".into())));
        assert_eq!(screen.named_at(pos2(10.0, 500.0)), Some((WINDOW, "Devices".into())));
        assert!(screen.named_at(OVER.center() + vec2(5.0, 5.0)).unwrap().1.contains("window \"Render\""), "not the button under it");
        // The window's edge is there to be dragged, not to be seen.
        let (window, rect) = *screen.layers.iter().find(|(l, _)| l.order == Order::Middle).unwrap();
        let edge = Id::new(window).with("edge_drag").with("right");
        assert_eq!(screen.worked(Some(edge), rect.right_center()).as_deref(), Some("right edge in window \"Render\""));
        let there = screen.named_at(rect.right_center() - vec2(1.0, 0.0)).unwrap().1;
        assert!(there.contains("window \"Render\"") && !there.contains("edge"), "{there}");
        assert!(!screen.list(WINDOW).contains("edge"));
    }

    #[test]
    fn a_click_is_known_by_what_it_worked() {
        let (ctx, mut app) = (egui::Context::default(), App::new());
        let row = crate::ui::theme::ROW_H;
        let at = CARD.min + vec2(15.0, row + 10.0);
        let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for events in [vec![], vec![Event::PointerMoved(at)], vec![button(true)]] {
            app.frame(&ctx, &events, false);
        }
        app.frame(&ctx, &[button(false)], true);
        let clicked = ctx.interaction_snapshot(|s| s.clicked);
        assert!(clicked.is_some() && app.on);
        let screen = app.screen.as_ref().unwrap();
        assert_eq!(screen.worked(clicked, at).as_deref(), Some("button \"Mute\" in Devices › Polysynth"));
        assert_eq!(screen.worked(None, at).as_deref(), Some("Polysynth in Devices"));
        // A line that is dragged has a name for this only: pointed at, it is the card that shows.
        let line = CARD.min + vec2(15.0, 2.0 * row + 23.0);
        assert_eq!(screen.worked(app.line, line).as_deref(), Some("Line between rows in Devices › Polysynth"));
        assert_eq!(screen.named_at(line), Some((CARD, "Polysynth in Devices".into())));
        // From the next frame on it is on.
        app.frame(&ctx, &[], true);
        assert_eq!(app.screen.as_ref().unwrap().worked(clicked, at).as_deref(), Some("button \"Mute\" (on) in Devices › Polysynth"));
    }

    #[test]
    fn the_overview_has_the_windows_the_keyboard_and_the_pointer() {
        let (ctx, mut app) = (egui::Context::default(), App::new());
        app.frame(&ctx, &[], false);
        app.frame(&ctx, &[], true);
        let field = app.screen.as_ref().unwrap().parts.iter().find(|p| p.kind == "text field").unwrap().id;
        ctx.memory_mut(|m| m.request_focus(field));
        app.frame(&ctx, &[Event::PointerMoved(CARD.max - vec2(10.0, 10.0))], true);
        let text = app.screen.as_ref().unwrap().overview();
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].starts_with("window \"Render\" at 400,100, ") && lines[0].ends_with(": Output"), "{text}");
        assert_eq!(lines[1], "panel Devices at 0,0, 800×600: Polysynth");
        assert_eq!(lines[2], "typing goes to: text field \"a name\" in window \"Render\" › Output › File");
        assert_eq!(lines[3], "the pointer is at 210,290, on Polysynth in Devices");
    }
}
