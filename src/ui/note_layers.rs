use std::collections::BTreeSet;

use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Rect, Sense, Stroke, Ui, pos2};

use super::axis::TimeAxis;
use super::theme;
use crate::keymap::{self, Action};
use crate::model::{ExpressionKind, Note};
use crate::model::note_ops::{self, LayerKind, LayerResult, NoteLayer};
use crate::model::Uid;
use crate::session::Session;

pub const BAND_H: f32 = 13.0;
const EDGE: f32 = 5.0;

#[derive(Clone, Copy)]
enum Grab {
    Move(f64),
    Start,
    End,
}

pub fn color(kind: LayerKind) -> Color32 {
    match kind {
        LayerKind::Quantize => theme::solo(),
        LayerKind::Arpeggiate => theme::violet(),
        LayerKind::Legato => theme::live(),
        LayerKind::Slide => theme::accent(),
        LayerKind::Strum => theme::clip_loop(),
        LayerKind::Humanize => theme::arm(),
        LayerKind::Slice => theme::select(),
    }
}

/// How many rows a clip's layers take: one each, top to bottom in the order they apply.
pub fn rows(layers: &[NoteLayer]) -> usize {
    layers.len().max(1)
}

/// The selected time range, when it covers this track: applying a layer writes only that part.
pub fn time_range(session: &Session, track: Uid) -> Option<(f64, f64)> {
    let selection = &session.selection;
    selection.time.filter(|_| selection.time_tracks.is_empty() || selection.time_tracks.contains(&track)).map(|t| (t.start.min(t.end), t.start.max(t.end)))
}

/// The part of the selected time range a layer of a clip on `track` is applied in, in the clip's
/// content (song beats less `origin`), when the range overlaps the layer; otherwise the whole layer is.
pub fn apply_range(session: &Session, track: Uid, origin: f64, layer: &NoteLayer) -> Option<(f64, f64)> {
    time_range(session, track).map(|(a, b)| (a - origin, b - origin)).filter(|(a, b)| *a < layer.end - 1e-9 && *b > layer.start + 1e-9)
}

/// Draws a clip's note layers along `band`, one row each in the order they apply, clipped to
/// `visible`, the clip's content starting at `origin` on `axis`; lets them be moved, resized,
/// reordered (dragged up or down), switched off and deleted. A click opens the layer's settings.
/// Returns the layer the user asked to apply to the notes, which the caller does with `apply`.
#[allow(clippy::too_many_arguments)]
pub fn band(ui: &mut Ui, band: Rect, visible: Rect, axis: &TimeAxis, layers: &mut Vec<NoteLayer>, origin: f64, track: Uid, session: &mut Session) -> Option<usize> {
    let bypass = keymap::active(ui, Action::SnapBypass);
    let snap = session.grid.snap(axis.px_per_beat);
    let painter = ui.painter_at(visible);
    let grab_key = ui.id().with("note_layer_grab");
    let mut apply = None;
    let mut remove = None;
    let mut order = None;
    let count = rows(layers);
    let row_h = band.height() / count as f32;
    for k in 0..layers.len() {
        let layer = layers[k].clone();
        let top = band.top() + k as f32 * row_h;
        let full = Rect::from_x_y_ranges(axis.x(origin + layer.start)..=axis.x(origin + layer.end), top..=top + row_h - if count > 1 { 1.0 } else { 0.0 });
        let r = full.intersect(visible);
        if r.width() <= 0.0 || r.height() <= 0.0 {
            continue;
        }
        let id = ui.id().with(("note_layer", layer.id));
        let response = ui.interact(r, id, Sense::click_and_drag());
        super::widgets::name_area(&response, &format!("{} layer", layer.kind.label()));
        let edge_at = |x: f32| if (x - full.left()).abs() <= EDGE { Some(Grab::Start) } else if (x - full.right()).abs() <= EDGE { Some(Grab::End) } else { None };
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(press) = ui.input(|i| i.pointer.press_origin())
        {
            let grab = edge_at(press.x).unwrap_or(Grab::Move(axis.beat(press.x) - layer.start));
            ui.data_mut(|d| d.insert_temp(grab_key, (layer.id, grab)));
        }
        if response.dragged()
            && let Some(pos) = response.interact_pointer_pos()
            && let Some((grabbed, grab)) = ui.data(|d| d.get_temp::<(Uid, Grab)>(grab_key))
            && grabbed == layer.id
        {
            let beat = axis.beat(pos.x);
            let min = snap.min_length();
            let l = &mut layers[k];
            // Snapped in song time, kept in the clip's content.
            match grab {
                Grab::Move(offset) => {
                    let length = l.end - l.start;
                    l.start = (snap.apply(beat - offset, bypass) - origin).max(0.0);
                    l.end = l.start + length;
                    let row = (((pos.y - band.top()) / row_h).floor().max(0.0) as usize).min(count - 1);
                    if row != k {
                        order = Some((k, row));
                    }
                }
                Grab::Start => l.start = (snap.apply(beat, bypass) - origin).clamp(0.0, l.end - min),
                Grab::End => l.end = (snap.apply(beat, bypass) - origin).max(l.start + min),
            }
            session.action_label = Some("Move Layer".into());
        }
        if response.drag_stopped() {
            ui.data_mut(|d| d.remove::<(Uid, Grab)>(grab_key));
        }
        if let Some(pos) = response.hover_pos() {
            match edge_at(pos.x) {
                Some(_) => ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal),
                None => ui.ctx().set_cursor_icon(if response.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab }),
            }
        }
        let color = color(layer.kind);
        let shade = if layer.enabled { 1.0 } else { 0.35 };
        // One colour, dimmer when off; a line's gap before it parts it from one it meets.
        let shown = Rect::from_x_y_ranges((r.left() + 1.0).min(r.right())..=r.right(), r.y_range());
        painter.rect_filled(shown, 0.0, color.gamma_multiply(0.75 * shade));
        let grid = crate::session::Snap::Grid(layer.grid).label();
        let mut text = if layer.kind.gridded() { format!("{} {grid}", layer.kind.label()) } else { layer.kind.label().to_string() };
        let summary = layer.settings.summary(layer.kind);
        if !summary.is_empty() {
            text = format!("{text} · {summary}");
        }
        painter.with_clip_rect(r).text(pos2(r.left() + 4.0, r.center().y), Align2::LEFT_CENTER, text, FontId::proportional(9.0), theme::contrast_text(color));
        let response = response.on_hover_text(format!("{} layer: changes how notes starting here play, without editing them. Click for its settings.", layer.kind.label()));
        let within = apply_range(session, track, origin, &layer);
        let range = within.map_or((layer.start, layer.end), |(a, b)| (a.max(layer.start), b.min(layer.end)));
        let above = crate::model::note_ops::layers_above(layers, k, range).len();
        let last = layers.len() - 1;
        let mut menu = |ui: &mut Ui| {
            if let Some(action) = settings(ui, &mut layers[k], session, within, above, (k > 0, k < last)) {
                match action {
                    Request::Apply => apply = Some(k),
                    Request::Delete => remove = Some(k),
                    Request::Up => order = Some((k, k - 1)),
                    Request::Down => order = Some((k, k + 1)),
                }
                ui.close();
            }
        };
        // A click opens its settings under it; a right-click, where the pointer is.
        super::widgets::panel(&response, id.with("settings"), super::widgets::Opener::Below, &mut menu);
        super::widgets::panel(&response, id.with("settings_here"), super::widgets::Opener::AtPointer(egui::PointerButton::Secondary), &mut menu);
    }
    if let Some(k) = remove {
        layers.remove(k);
        session.action_label = Some("Delete Layer".into());
    } else if let Some((from, to)) = order {
        let layer = layers.remove(from);
        layers.insert(to, layer);
        session.action_label = Some("Reorder Layers".into());
    }
    apply
}

/// Writes layer `k` of a clip into what it plays, with the layers above it that it builds on,
/// inside the selected time range when there is one.
pub fn apply(project: &mut crate::model::Project, clip: Uid, k: usize, session: &mut Session) {
    let spares: Vec<Uid> = (0..=k).map(|_| project.new_id()).collect();
    let Some(track) = project.clip_track(clip).map(|t| t.id) else { return };
    let Some(c) = project.clip_mut(clip) else { return };
    let origin = c.start - c.offset;
    let crate::model::ClipContent::Midi(midi) = &mut c.content else { return };
    let within = midi.layers.get(k).and_then(|l| apply_range(session, track, origin, l));
    if crate::model::note_ops::bake_layer(midi, k, within, &spares) {
        session.action_label = Some("Apply Layer".into());
    }
}

/// How wide the settings are, of a layer and of an edit alike.
const SETTINGS_W: f32 = 470.0;

/// What a key asks to have done to notes: to have a layer put over them, or it done to them at once.
pub struct Asked {
    pub kind: LayerKind,
    pub layer: bool,
    /// From where to where a layer over them goes, in the editor's beats.
    pub span: (f64, f64),
    pub grid: f64,
    pub notes: BTreeSet<u32>,
    /// Whether the notes were picked, and whether a time range was.
    pub picked: bool,
    pub ranged: bool,
}

/// What a layer does, done to notes at once: its settings are open, the same as a layer's, and what comes
/// of them shows over the notes. Once the settings are closed it is written.
pub struct Edit {
    asked: Asked,
    /// How it is done: a layer that is in no clip.
    how: NoteLayer,
}

/// How an edit's settings were left.
pub enum Done {
    Apply,
    Cancel,
    /// A layer is to do it instead.
    Layer,
}

impl Edit {
    fn id() -> egui::Id {
        egui::Id::new("note_edit")
    }

    /// Opens the settings at `at`, as they were when that was last done to notes. The grid is the
    /// editor's, unless another was picked on that one before.
    pub fn open(ctx: &egui::Context, asked: Asked, at: egui::Pos2, session: &Session) -> Self {
        let mut how = NoteLayer::new(Uid(0), asked.kind, asked.span.0, asked.span.1, asked.grid);
        if let Some((on, grid, settings)) = session.note_edits.get(&asked.kind) {
            how.settings = settings.clone();
            if *on == asked.grid {
                how.grid = *grid;
            }
        }
        super::widgets::open_panel(ctx, Self::id(), at);
        Self { asked, how }
    }

    pub fn kind(&self) -> LayerKind {
        self.asked.kind
    }

    /// Whether any of its notes are still there.
    pub fn stands(&self, notes: &[Note]) -> bool {
        notes.iter().any(|n| self.asked.notes.contains(&n.id))
    }

    /// Shows the settings over `under`. Says how they were left, once they are: by a click elsewhere or
    /// Enter it is done, by Escape it isn't.
    pub fn show(&mut self, under: &egui::Response, session: &mut Session) -> Option<Done> {
        use super::widgets::{Opener, menu_heading, menu_item, panel, panel_open, table, typed_in};
        let ctx = under.ctx.clone();
        let enter = typed_in(&ctx).is_none() && ctx.input(|i| i.key_pressed(egui::Key::Enter));
        // Nothing of the project changes by them yet.
        let label = session.action_label.take();
        let picked = panel(under, Self::id(), Opener::Asked, |ui| {
            ui.set_width(SETTINGS_W);
            menu_heading(ui, self.kind().label());
            table(ui, |table| how(table, &mut self.how, session));
            let count = self.asked.notes.len();
            let apply = menu_item(ui, format!("Apply to {count} Note{}", if count == 1 { "" } else { "s" })).on_hover_text("So does Enter, or a click elsewhere; Escape leaves the notes as they are").clicked();
            let layer = menu_item(ui, "Make It a Layer").on_hover_text("Changes how the notes play and leaves them as they are written").clicked();
            if apply { Some(Done::Apply) } else { layer.then_some(Done::Layer) }
        });
        session.action_label = label;
        picked.flatten().or(enter.then_some(Done::Apply)).or_else(|| (!panel_open(&ctx, Self::id())).then(|| if ctx.input(|i| i.key_pressed(egui::Key::Escape)) { Done::Cancel } else { Done::Apply }))
    }

    /// Does it to `notes`. Says which there are for those it was done to.
    fn write(&self, notes: &mut Vec<Note>) -> BTreeSet<u32> {
        let window = if self.asked.ranged { self.asked.span } else { (0.0, f64::INFINITY) };
        note_ops::apply_in(self.how.kind, notes, Some(&self.asked.notes), window, self.how.grid, &self.how.settings)
    }

    /// What it would make of `notes`, to show over them.
    pub fn results(&self, notes: &[Note]) -> Vec<(LayerResult, Color32)> {
        let mut laid = notes.to_vec();
        self.write(&mut laid);
        let mut before = notes.to_vec();
        before.sort_by(|a, b| a.start.total_cmp(&b.start));
        note_ops::changed(&before, laid).map(|(note, moved)| (LayerResult { note, layer: 0, moved }, color(self.kind()))).collect()
    }

    /// Does it to `notes` for good, and has it be set the same next time. Gives the notes to pick, if those
    /// it was done to were.
    pub fn apply(mut self, notes: &mut Vec<Note>, session: &mut Session) -> Option<BTreeSet<u32>> {
        let made = self.write(notes);
        // Done again, it varies them another way.
        if self.kind() == LayerKind::Humanize {
            self.how.settings.seed = self.how.settings.seed.wrapping_add(1);
        }
        session.action_label = Some(format!("{} Notes", self.kind().label()));
        session.note_edits.insert(self.asked.kind, (self.asked.grid, self.how.grid, self.how.settings));
        self.asked.picked.then_some(made)
    }

    /// The layer that does it instead, in the editor's beats.
    pub fn layer(self) -> NoteLayer {
        self.how
    }
}

enum Request {
    Apply,
    Delete,
    Up,
    Down,
}

/// A row choosing the layer's grid from the snap values, dotted or a triplet, as segments: a
/// dropdown would open a popup of its own, and a click in it would count as outside the settings
/// and close them.
fn grid_row(table: &mut super::widgets::Table<'_>, label: &str, grid: &mut f64, session: &mut Session) {
    if table.row(label, |ui| super::widgets::division_segments(ui, grid, &crate::session::Grid::values())) {
        session.action_label = Some("Layer Settings".into());
    }
}

/// A row with a slider over a fraction, shown in percent.
fn percent_row(table: &mut super::widgets::Table<'_>, label: &str, value: &mut f64, range: std::ops::RangeInclusive<f64>, session: &mut Session) {
    let slider = egui::Slider::new(value, range).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)).custom_parser(|t| t.trim_end_matches('%').trim().parse::<f64>().ok().map(|v| v / 100.0));
    if table.row(label, |ui| super::widgets::fill_slider(ui, slider)).changed() {
        session.action_label = Some("Layer Settings".into());
    }
}

/// The rows for how a layer, or an edit made at once, does what it does: the settings its kind uses.
fn how(table: &mut super::widgets::Table<'_>, layer: &mut NoteLayer, session: &mut Session) {
    use crate::model::note_ops::{Direction, Pattern, beats};
    let changed = |session: &mut Session| session.action_label = Some("Layer Settings".into());
    let s = &mut layer.settings;
    match layer.kind {
        LayerKind::Quantize => {
            grid_row(table, "Grid", &mut layer.grid, session);
            let before = s.pattern;
            table.row("Pattern", |ui| super::widgets::Dropdown::new(("quantize_pattern", layer.id)).show_value(ui, &mut s.pattern, Pattern::ALL.map(|p| (p, p.label()))))
                .on_hover_text("The feel notes are pulled to on the grid: straight, its triplets, every second step late (Swing, Shuffle, Dotted) or early (Push)");
            if s.pattern != before {
                changed(session);
            }
            percent_row(table, "Strength", &mut s.strength, 0.0..=1.0, session);
            if table.switch("Note ends", &mut s.ends).changed() {
                changed(session);
            }
            percent_row(table, "Velocity", &mut s.accent, 0.0..=1.0, session);
        }
        LayerKind::Arpeggiate => {
            grid_row(table, "Rate", &mut layer.grid, session);
            table.row("Direction", |ui| {
                for d in Direction::ALL {
                    if super::widgets::segment(ui, s.direction == d, d.label()).clicked() && s.direction != d {
                        s.direction = d;
                        changed(session);
                    }
                }
            });
            if table.row("Octaves", |ui| super::widgets::fill_slider(ui, egui::Slider::new(&mut s.octaves, 1..=4))).changed() {
                changed(session);
            }
            percent_row(table, "Gate", &mut s.gate, 0.05..=1.0, session);
        }
        LayerKind::Slice => {
            grid_row(table, "Into", &mut layer.grid, session);
            percent_row(table, "Gate", &mut s.gate, 0.05..=1.0, session);
        }
        LayerKind::Legato => {
            let slider = egui::Slider::new(&mut s.gap, -0.25..=0.25).step_by(1.0 / 64.0).custom_formatter(|v, _| match v {
                v if v > 1e-9 => format!("{} gap", beats(v)),
                v if v < -1e-9 => format!("{} overlap", beats(-v)),
                _ => "none".into(),
            });
            if table.row("Gap", |ui| super::widgets::fill_slider(ui, slider)).on_hover_text("Space left before the next note; to the left the notes overlap it").changed() {
                changed(session);
            }
        }
        LayerKind::Slide => {
            percent_row(table, "Glide", &mut s.glide, 0.05..=1.0, session);
        }
        LayerKind::Strum => {
            let slider = egui::Slider::new(&mut s.spread, 0.0..=0.25).step_by(1.0 / 96.0).custom_formatter(|v, _| if v > 1e-9 { beats(v) } else { "none".into() });
            if table.row("Spread", |ui| super::widgets::fill_slider(ui, slider)).on_hover_text("Time from one note of a chord to the next").changed() {
                changed(session);
            }
            table.row("Direction", |ui| {
                for d in Direction::ALL {
                    if super::widgets::segment(ui, s.direction == d, d.strum_label()).clicked() && s.direction != d {
                        s.direction = d;
                        changed(session);
                    }
                }
            });
            let slider = egui::Slider::new(&mut s.ramp, -0.5..=0.5).step_by(0.01).custom_formatter(|v, _| match v {
                v if v > 1e-9 => format!("+{:.0}% louder", v * 100.0),
                v if v < -1e-9 => format!("{:.0}% softer", v * 100.0),
                _ => "even".into(),
            });
            if table.row("Velocity", |ui| super::widgets::fill_slider(ui, slider)).on_hover_text("How much louder (right) or softer (left) each later note of a strum comes, up to this by the last").changed() {
                changed(session);
            }
        }
        LayerKind::Humanize => {
            percent_row(table, "Velocity", &mut s.velocity, 0.0..=0.5, session);
            percent_row(table, "Pan", &mut s.pan, 0.0..=0.5, session);
            percent_row(table, "Pressure", &mut s.pressure, 0.0..=0.5, session);
            percent_row(table, "Timbre", &mut s.timbre, 0.0..=0.5, session);
            if table.row("Variation", |ui| super::widgets::segment(ui, false, format!("{} · Another", s.seed + 1))).on_hover_text("Vary the notes another way").clicked() {
                s.seed = s.seed.wrapping_add(1);
                changed(session);
            }
        }
    }
}

/// A layer's settings, the ones its kind uses, as a table, and the actions on it as rows.
fn settings(ui: &mut Ui, layer: &mut NoteLayer, session: &mut Session, within: Option<(f64, f64)>, above: usize, (up, down): (bool, bool)) -> Option<Request> {
    use super::widgets::{table, menu_heading, menu_item};
    ui.set_width(SETTINGS_W);
    menu_heading(ui, &format!("{} layer", layer.kind.label()));
    table(ui, |table| {
        if table.switch("On", &mut layer.enabled).changed() {
            session.action_label = Some("Toggle Layer".into());
        }
        how(table, layer, session);
    });
    let label = if within.is_some() { "Apply to Notes in Time Selection" } else { "Apply to Notes" };
    let mut hint = if within.is_some() { "Write the layer into the notes inside the selected time range; the rest of the layer stays" } else { "Write the layer into the notes and remove it" }.to_string();
    if above > 0 {
        hint += &format!(". The {above} layer{} above it that {} under it {} written too, since this layer works on what they make", if above == 1 { "" } else { "s" }, if above == 1 { "lies" } else { "lie" }, if above == 1 { "is" } else { "are" });
    }
    let label = if above > 0 { format!("{label} (with {above} above)") } else { label.to_string() };
    if menu_item(ui, label).on_hover_text(hint).clicked() {
        return Some(Request::Apply);
    }
    if ui.add_enabled_ui(up, |ui| menu_item(ui, "Move Up").on_hover_text("Apply this layer earlier")).inner.clicked() {
        return Some(Request::Up);
    }
    if ui.add_enabled_ui(down, |ui| menu_item(ui, "Move Down").on_hover_text("Apply this layer later, to what the layers above make")).inner.clicked() {
        return Some(Request::Down);
    }
    if menu_item(ui, "Delete Layer").clicked() {
        return Some(Request::Delete);
    }
    None
}

/// Paints what a track's layers make of its notes, faintly, as they will play once every layer has
/// had its turn: the notes they move, lengthen, add or slide where they play; the ones they only
/// vary outlined, with the varied curve of `expression` when one is shown.
pub fn paint_results(painter: &egui::Painter, grid: Rect, roll: &super::piano_roll::PianoRoll, results: &[(LayerResult, Color32)], expression: Option<ExpressionKind>) {
    for (result, color) in results {
        let note = &result.note;
        let r = roll.note_rect(grid, note);
        if !r.intersects(grid) {
            continue;
        }
        // Faintly where they play; those a layer moves stronger.
        painter.rect_filled(r, 0.0, color.gamma_multiply(if result.moved { 0.45 } else { 0.2 }));
        // Where each starts, as those of a sliced note follow each other without a gap.
        if result.moved {
            painter.vline(r.left() + 0.5, r.y_range().intersection(grid.y_range()), Stroke::new(1.0_f32, theme::panel_dark()));
        }
        let kinds = [ExpressionKind::Pitch].into_iter().chain(expression.filter(|k| *k != ExpressionKind::Pitch));
        for kind in kinds {
            if !note.curve(kind).is_empty() && (kind != ExpressionKind::Pitch || result.moved) {
                let line = roll.curve_line(grid, note, kind);
                painter.add(egui::Shape::dashed_line(&line, Stroke::new(1.5_f32, *color), 4.0, 3.0));
            }
        }
    }
}

/// Paints, in a note lane, the values layers play: a ring at each result's `value`, where `y`
/// puts it, over the note's own bar.
pub fn paint_lane_results(painter: &egui::Painter, rect: Rect, axis: &TimeAxis, results: &[(LayerResult, Color32)], y: &dyn Fn(&Note) -> f32) {
    for (result, color) in results {
        let x = axis.x(result.note.start) + 1.5;
        if x < rect.left() - 4.0 || x > rect.right() + 4.0 {
            continue;
        }
        painter.circle(pos2(x, y(&result.note)), 3.5, theme::panel_dark(), Stroke::new(1.5_f32, *color));
    }
}
