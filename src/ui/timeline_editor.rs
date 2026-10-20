use std::collections::{BTreeSet, HashMap};

use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};

use super::axis::{self, TimeAxis};
use super::piano_roll::PianoRoll;
use super::theme;
use crate::keymap::{self, Action};
use crate::media_cache::MediaCache;
use crate::model::{ClipContent, ClipKind, Note, Project, Uid, fresh_note_id};
use crate::session::{Focus, Session, Tool};

const GUTTER: f32 = 56.0;
const RULER_H: f32 = 20.0;
const STRIP_H: f32 = 16.0;
const VELOCITY_H: f32 = 40.0;
const HANDLE_H: f32 = 10.0;
const HEADER_H: f32 = 14.0;
const HIT: f32 = 6.0;
const SLOT_BITS: u32 = 20;

struct Source {
    track: Uid,
    pitches: Vec<u8>,
    origin: f64,
    start: f64,
    end: f64,
    color: Color32,
    name: String,
}

#[derive(Default)]
pub struct TimelineEditor {
    roll: PianoRoll,
    clips: Vec<Uid>,
    rank: HashMap<u32, usize>,
    marker: Option<(Uid, u32, f64)>,
    moving: Option<(Uid, f64)>,
    move_from: Option<Uid>,
    fitted: bool,
    pitch_fit: Option<f32>,
    target: Option<Uid>,
    refit_pitch: bool,
    time_anchor: Option<(f64, f32)>,
}

pub fn nothing_selected(session: &Session) -> bool {
    session.selection.clips.is_empty() && session.selection.time.is_none()
}

pub fn track_clips(project: &Project, track: Uid) -> Vec<Uid> {
    let Some(index) = project.track_index(track) else { return Vec::new() };
    let end = if project.tracks[index].group { project.block_end(index) } else { index + 1 };
    ordered(project, project.tracks[index..end].iter().flat_map(|t| t.clips.iter().map(|c| c.id)))
}

pub fn selected_clips(project: &Project, session: &Session) -> Vec<Uid> {
    if nothing_selected(session)
        && let Some(track) = session.selection.track
    {
        return track_clips(project, track);
    }
    let mut ids: BTreeSet<Uid> = session.selection.clips.clone();
    if let Some(t) = session.selection.time {
        for track in project.tracks.iter().filter(|t| session.selection.time_tracks.contains(&t.id)) {
            ids.extend(track.clips.iter().filter(|c| c.start < t.end && c.end() > t.start).map(|c| c.id));
        }
    }
    ordered(project, ids.into_iter())
}

fn ordered(project: &Project, ids: impl Iterator<Item = Uid>) -> Vec<Uid> {
    let mut placed: Vec<(usize, f64, Uid)> = ids.filter_map(|id| project.locate_clip(id).map(|(t, c)| (t, project.tracks[t].clips[c].start, id))).collect();
    placed.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    placed.dedup_by_key(|p| p.2);
    placed.into_iter().map(|p| p.2).collect()
}

fn vid(slot: usize, id: u32) -> u32 {
    ((slot as u32 + 1) << SLOT_BITS) | (id & ((1 << SLOT_BITS) - 1))
}

fn home(sources: &[Source], target: Option<Uid>, note: &Note) -> usize {
    let covers = |s: &Source| note.start >= s.start && note.start < s.end;
    if let Some(i) = sources.iter().position(|s| Some(s.track) == target && covers(s)) {
        return i;
    }
    let distance = |s: &Source| s.pitches.iter().map(|p| (*p as i32 - note.pitch as i32).abs()).min().unwrap_or(i32::MAX);
    sources
        .iter()
        .enumerate()
        .filter(|(_, s)| covers(s))
        .min_by_key(|(_, s)| distance(s))
        .map_or_else(|| nearest(sources, note.start), |(i, _)| i)
}

fn nearest(sources: &[Source], beat: f64) -> usize {
    sources
        .iter()
        .enumerate()
        .min_by(|a, b| {
            let d = |s: &Source| if beat < s.start { s.start - beat } else if beat >= s.end { beat - s.end } else { 0.0 };
            d(a.1).total_cmp(&d(b.1))
        })
        .map_or(0, |(i, _)| i)
}

fn scatter(project: &mut Project, ids: &[Uid], sources: &[Source], owner: &HashMap<u32, (usize, u32)>, combined: &[Note], target: Option<Uid>) -> HashMap<u32, u32> {
    let mut per: Vec<Vec<Note>> = vec![Vec::new(); sources.len()];
    let mut fresh = Vec::new();
    for (i, n) in combined.iter().enumerate() {
        match owner.get(&n.id) {
            Some(&(slot, local)) => per[slot].push(Note { id: local, start: n.start - sources[slot].origin, ..n.clone() }),
            None => fresh.push(i),
        }
    }
    let mut renames = HashMap::new();
    for i in fresh {
        let n = &combined[i];
        let slot = home(sources, target, n);
        let local = fresh_note_id(&per[slot]);
        per[slot].push(Note { id: local, start: n.start - sources[slot].origin, ..n.clone() });
        renames.insert(n.id, vid(slot, local));
    }
    for (slot, notes) in per.into_iter().enumerate() {
        if let Some(clip) = project.clip_mut(ids[slot])
            && let ClipContent::Midi(m) = &mut clip.content
            && m.notes != notes
        {
            m.notes = notes;
        }
    }
    renames
}

impl TimelineEditor {
    pub fn count(&self) -> usize {
        self.clips.len()
    }

    fn fit(&mut self, project: &Project, clips: &[Uid], width: f32) {
        let spans: Vec<(f64, f64)> = clips.iter().filter_map(|id| project.clip(*id)).map(|c| (c.start, c.end())).collect();
        let a = spans.iter().map(|s| s.0).fold(f64::MAX, f64::min);
        let b = spans.iter().map(|s| s.1).fold(f64::MIN, f64::max);
        if a < b {
            self.roll.axis.px_per_beat = ((width - 24.0) / (b - a) as f32).clamp(TimeAxis::MIN_ZOOM, TimeAxis::MAX_ZOOM);
            self.roll.axis.scroll = a - 8.0 / self.roll.axis.px_per_beat as f64;
        }
    }

    pub fn show(&mut self, ui: &mut Ui, project: &mut Project, session: &mut Session, media: &mut MediaCache) {
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        let fresh = selected_clips(project, session);
        let sticky = session.focus == Focus::Detail && !self.clips.is_empty();
        let clips = if sticky { ordered(project, self.clips.iter().copied().chain(fresh)) } else { fresh };
        if clips.is_empty() {
            self.clips.clear();
            let text = if nothing_selected(session) && session.selection.track.is_some() {
                "This track has no clips yet"
            } else {
                "Select clips or a time range in the arranger to edit them together"
            };
            ui.painter().text(full.center(), Align2::CENTER_CENTER, text, FontId::proportional(12.0), theme::TEXT_DIM);
            return;
        }
        if clips != self.clips {
            if !sticky {
                self.target = None;
                self.fitted = false;
                self.refit_pitch = true;
            }
            self.clips = clips.clone();
            self.rank.clear();
            self.marker = None;
            self.roll.selected.clear();
            session.selection.notes.clear();
        }
        if let Some(op) = super::time_tools::time_op(ui, session, Action::NoteDelete, Action::NoteDuplicate) {
            super::time_tools::apply(project, session, &clips, op);
        }
        let targets: Vec<Uid> = if session.selection.time.is_some() { clips.clone() } else { clips.iter().copied().filter(|c| session.selection.clips.contains(c)).collect() };
        super::time_tools::reverse(ui, project, session, &targets);
        let kind = |id: &Uid| project.clip(*id).map(|c| c.kind());
        let midi: Vec<Uid> = clips.iter().copied().filter(|id| kind(id) == Some(ClipKind::Midi)).collect();
        let lanes: Vec<Uid> = clips.iter().copied().filter(|id| kind(id).is_some_and(|k| k != ClipKind::Midi)).collect();
        let mut groups: Vec<(Uid, Vec<Uid>)> = Vec::new();
        for id in &lanes {
            let Some(track) = project.clip_track(*id).map(|t| t.id) else { continue };
            match groups.iter_mut().find(|g| g.0 == track) {
                Some(g) => g.1.push(*id),
                None => groups.push((track, vec![*id])),
            }
        }
        if let Some(from) = self.move_from.filter(|t| !groups.iter().any(|g| g.0 == *t)) {
            groups.push((from, Vec::new()));
        }
        groups.sort_by_key(|g| project.track_index(g.0).unwrap_or(usize::MAX));

        let ruler = Rect::from_min_max(pos2(full.left() + GUTTER, full.top()), pos2(full.right(), full.top() + RULER_H));
        let body = Rect::from_min_max(pos2(full.left(), ruler.bottom()), full.max);
        let lanes_h = match (midi.is_empty(), lanes.is_empty()) {
            (_, true) => 0.0,
            (true, false) => body.height(),
            (false, false) => (groups.len() as f32 * 64.0).min(body.height() * 0.45),
        };
        let midi_area = Rect::from_min_max(body.min, pos2(body.right(), body.bottom() - lanes_h));
        let lanes_area = Rect::from_min_max(pos2(body.left(), midi_area.bottom()), body.max);

        if !self.fitted {
            self.fitted = true;
            self.fit(project, &clips, ruler.width());
        }
        self.roll.axis.left = ruler.left();
        let content = Rect::from_min_max(pos2(ruler.left(), ruler.top()), full.max);
        let in_midi = ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| midi_area.contains(p));
        let mut dummy = 0.0;
        let grid_top = midi_area.top() + STRIP_H;
        let zoomed = !midi.is_empty() && axis::alt_zoom(ui, midi_area, grid_top, &mut self.roll.scroll_y, &mut self.roll.note_h, 4.0, 40.0);
        if zoomed {
            self.pitch_fit = None;
        } else {
            axis::wheel(ui, content, &mut self.roll.axis, if in_midi { &mut self.roll.scroll_y } else { &mut dummy });
        }
        axis::middle_pan(ui, full, &mut self.roll.axis, &mut self.roll.scroll_y, &mut self.roll.panning);

        let mut rows: Vec<(Rect, Vec<Uid>)> = Vec::new();
        if !midi.is_empty() {
            rows.push((midi_area, midi.iter().filter_map(|id| project.clip_track(*id).map(|t| t.id)).collect()));
        }
        if !groups.is_empty() {
            let lane_h = lanes_area.height() / groups.len() as f32;
            for (k, (track, _)) in groups.iter().enumerate() {
                let r = Rect::from_min_size(pos2(lanes_area.left(), lanes_area.top() + k as f32 * lane_h), vec2(lanes_area.width(), lane_h));
                rows.push((r, vec![*track]));
            }
        }
        let tracks_in = move |top: f32, bottom: f32| -> BTreeSet<Uid> { rows.iter().filter(|(r, _)| r.bottom() > top - 0.5 && r.top() < bottom + 0.5).flat_map(|(_, t)| t.iter().copied()).collect() };
        if !midi.is_empty() {
            self.midi_section(ui, midi_area, project, session, &midi, &tracks_in);
        }
        if !groups.is_empty() {
            self.lanes(ui, lanes_area, project, session, media, &groups, &tracks_in);
        }

        let bars = project.bars();
        let painter = ui.painter_at(full);
        axis::draw_ruler(&painter, ruler, &self.roll.axis, &bars, None, false);
        let corner = Rect::from_min_max(full.min, pos2(ruler.left(), ruler.bottom()));
        painter.rect_filled(corner, 0.0, theme::HEADER);
        painter.text(pos2(corner.left() + 6.0, corner.center().y), Align2::LEFT_CENTER, format!("{} clips", clips.len()), FontId::proportional(10.0), theme::TEXT_DIM);
        let ruler_response = ui.interact(ruler, ui.id().with("timeline_ruler"), Sense::click_and_drag());
        if (ruler_response.clicked() || ruler_response.dragged())
            && let Some(pos) = ruler_response.interact_pointer_pos()
        {
            let bypass = keymap::active(ui, Action::SnapBypass);
            session.transport.locate(session.snap.apply(self.roll.axis.beat(pos.x), bypass).max(0.0));
        }
        axis::draw_playhead(&ui.painter_at(content), content, &self.roll.axis, session.transport.playhead);
    }

    fn midi_section(&mut self, ui: &mut Ui, area: Rect, project: &mut Project, session: &mut Session, ids: &[Uid], tracks_in: &dyn Fn(f32, f32) -> BTreeSet<Uid>) {
        let track_rows = {
            let mut seen: Vec<Uid> = Vec::new();
            for id in ids {
                if let Some(t) = project.clip_track(*id).map(|t| t.id)
                    && !seen.contains(&t)
                {
                    seen.push(t);
                }
            }
            seen.len().max(1)
        };
        let strip_h = (track_rows as f32 * 11.0 + 2.0).clamp(STRIP_H, 36.0);
        let strip = Rect::from_min_max(pos2(area.left() + GUTTER, area.top()), pos2(area.right(), area.top() + strip_h));
        let velocity = Rect::from_min_max(pos2(strip.left(), area.bottom() - VELOCITY_H), area.right_bottom());
        let grid = Rect::from_min_max(pos2(strip.left(), strip.bottom()), pos2(area.right(), velocity.top() - 1.0));
        let keys = Rect::from_min_max(pos2(area.left(), grid.top()), pos2(grid.left(), grid.bottom()));

        let mut sources = Vec::new();
        let mut owner: HashMap<u32, (usize, u32)> = HashMap::new();
        let mut combined = Vec::new();
        let mut ghosts: Vec<(usize, Note)> = Vec::new();
        for (slot, id) in ids.iter().enumerate() {
            let Some(clip) = project.clip(*id) else { continue };
            let ClipContent::Midi(m) = &clip.content else { continue };
            let origin = clip.start - clip.offset;
            for n in &m.notes {
                let v = vid(slot, n.id);
                owner.insert(v, (slot, n.id));
                combined.push(Note { id: v, start: n.start + origin, ..n.clone() });
            }
            for piece in clip.pieces() {
                if (piece.start - piece.content - origin).abs() < 1e-9 {
                    continue;
                }
                let len = piece.end - piece.start;
                for n in m.notes.iter().filter(|n| n.start >= piece.content && n.start < piece.content + len) {
                    ghosts.push((slot, Note { start: piece.start + n.start - piece.content, length: n.length.min(piece.content + len - n.start), ..n.clone() }));
                }
            }
            let color = clip.tint(project.clip_track(*id).map_or(theme::ACCENT, |t| t.color));
            let track = project.clip_track(*id).map_or(Uid(0), |t| t.id);
            sources.push(Source { track, pitches: m.notes.iter().map(|n| n.pitch).collect(), origin, start: clip.start, end: clip.end(), color, name: clip.name.clone() });
        }
        if sources.len() != ids.len() {
            return;
        }
        combined.sort_by_key(|n| self.rank.get(&n.id).copied().unwrap_or(usize::MAX));
        let refit = self.refit_pitch || self.pitch_fit.is_some_and(|h| (h - grid.height()).abs() > 8.0);
        if refit && !combined.is_empty() {
            self.refit_pitch = false;
            self.pitch_fit = Some(grid.height());
            let lo = combined.iter().map(|n| n.pitch).min().unwrap_or(60) as f32;
            let hi = combined.iter().map(|n| n.pitch).max().unwrap_or(60) as f32;
            self.roll.note_h = (grid.height() / (hi - lo + 3.0)).clamp(4.0, 16.0);
            self.roll.scroll_y = (127.0 - hi - 1.0) * self.roll.note_h - ((grid.height() - (hi - lo + 3.0) * self.roll.note_h) / 2.0).max(0.0);
        }
        self.roll.scroll_y = self.roll.scroll_y.clamp(0.0, (128.0 * self.roll.note_h - grid.height()).max(0.0));
        self.roll.selected = combined.iter().enumerate().filter(|(_, n)| session.selection.notes.contains(&n.id)).map(|(i, _)| i).collect();

        let response = ui.interact(grid, ui.id().with("timeline_grid"), Sense::click_and_drag());
        if response.is_pointer_button_down_on() || response.clicked() {
            session.focus = Focus::Detail;
        }
        let bypass = keymap::active(ui, Action::SnapBypass);
        axis::click_locate(ui, &response, &self.roll.axis, session, |b| b);
        let before = combined.clone();
        self.roll.interact(ui, &response, grid, &mut combined, session, bypass);
        super::time_tools::time_drag(ui, &response, &self.roll.axis, session, 0.0, &mut self.time_anchor, tracks_in);
        let target = self.target;
        let slot_of = |n: &Note| owner.get(&n.id).map_or_else(|| home(&sources, target, n), |o| o.0);

        let meters = project.meters();
        let bars = project.bars();
        let painter = ui.painter_at(grid);
        self.roll.paint_rows(&painter, grid, &meters, 0.0);
        axis::draw_grid(&painter, grid, &self.roll.axis, &bars);
        let (view_a, view_b) = self.roll.axis.visible(grid);
        let mut covered: Vec<(f64, f64)> = sources.iter().map(|s| (s.start, s.end)).collect();
        covered.sort_by(|a, b| a.0.total_cmp(&b.0));
        let outside = Color32::from_black_alpha(90);
        let mut at = view_a;
        for (a, b) in covered.iter().copied().chain([(view_b, view_b)]) {
            if a > at {
                painter.rect_filled(Rect::from_x_y_ranges(self.roll.axis.x(at)..=self.roll.axis.x(a), grid.y_range()), 0.0, outside);
            }
            at = at.max(b);
        }
        for s in &sources {
            for x in [self.roll.axis.x(s.start), self.roll.axis.x(s.end)] {
                painter.line_segment([pos2(x, grid.top()), pos2(x, grid.bottom())], Stroke::new(1.0, s.color.gamma_multiply(0.5)));
            }
        }
        for (slot, n) in &ghosts {
            let r = self.roll.note_rect(grid, n);
            if r.intersects(grid) {
                painter.rect_filled(r, 2.0, sources[*slot].color.gamma_multiply(0.28));
            }
        }
        let colors: Vec<Color32> = combined.iter().map(|n| sources[slot_of(n)].color).collect();
        self.roll.paint_notes(&painter, grid, &combined, &|i| colors.get(i).copied().unwrap_or(theme::ACCENT));
        if sources.iter().any(|s| session.selection.time_tracks.contains(&s.track)) {
            super::time_tools::paint_band(&painter, grid, &self.roll.axis, session.selection.time, 0.0);
        }
        self.roll.paint_marquee(&painter, response.interact_pointer_pos().or(response.hover_pos()));

        let painter = ui.painter_at(strip);
        painter.rect_filled(strip, 0.0, theme::PANEL_DARK);
        let mut tracks: Vec<Uid> = Vec::new();
        for s in &sources {
            if !tracks.contains(&s.track) {
                tracks.push(s.track);
            }
        }
        let row_h = (strip.height() - 2.0) / tracks.len() as f32;
        let row_at = |y: f32| (((y - strip.top() - 1.0) / row_h).floor().max(0.0) as usize).min(tracks.len() - 1);
        for (k, track) in tracks.iter().enumerate() {
            let top = strip.top() + 1.0 + k as f32 * row_h;
            let row = Rect::from_x_y_ranges(strip.x_range(), top..=top + (row_h - 1.0).max(1.0));
            let chosen = Some(*track) == self.target;
            if chosen {
                painter.rect_filled(row, 0.0, theme::SELECT.gamma_multiply(0.08));
            }
            for s in sources.iter().filter(|s| s.track == *track) {
                let r = Rect::from_x_y_ranges(self.roll.axis.x(s.start)..=self.roll.axis.x(s.end), row.y_range());
                painter.rect_filled(r, 1.0, s.color.gamma_multiply(if chosen { 1.0 } else { 0.6 }));
                if chosen {
                    painter.rect_stroke(r, 1.0, Stroke::new(1.0, theme::SELECT), egui::StrokeKind::Inside);
                }
                if row_h >= 11.0 {
                    painter.with_clip_rect(r.intersect(strip)).text(pos2(r.left() + 4.0, r.center().y), Align2::LEFT_CENTER, &s.name, FontId::proportional(9.5), theme::contrast_text(s.color));
                }
            }
        }
        let tags = ui.interact(strip, ui.id().with("timeline_tags"), Sense::click());
        if tags.clicked()
            && let Some(pos) = tags.interact_pointer_pos()
        {
            let track = tracks[row_at(pos.y)];
            self.target = if self.target == Some(track) { None } else { Some(track) };
        }
        if let Some(pos) = tags.hover_pos() {
            let track = tracks[row_at(pos.y)];
            let name = project.track(track).map_or(String::new(), |t| t.name.clone());
            tags.on_hover_text(format!("{name} · click to draw new notes into this track"));
        }
        let corner = Rect::from_min_max(area.min, pos2(strip.left(), strip.bottom()));
        ui.painter().rect_filled(corner, 0.0, theme::PANEL);

        let playhead = session.transport.playhead;
        let scale = meters[meters.partition_point(|m| m.start <= playhead + 1e-9).saturating_sub(1)].scale;
        self.roll.keyboard(ui, keys, grid, scale);
        self.roll.velocity_lane(ui, velocity, &mut combined, &|i| colors.get(i).copied().unwrap_or(theme::ACCENT));
        let vcorner = Rect::from_min_max(pos2(area.left(), velocity.top()), pos2(velocity.left(), area.bottom()));
        let painter = ui.painter();
        painter.rect_filled(vcorner, 0.0, theme::PANEL);
        painter.text(pos2(vcorner.left() + 6.0, vcorner.top() + 10.0), Align2::LEFT_CENTER, "Velocity", FontId::proportional(10.0), theme::TEXT_DIM);

        let selected: BTreeSet<u32> = self.roll.selected.iter().filter_map(|i| combined.get(*i)).map(|n| n.id).collect();
        let renames = if combined != before { scatter(project, ids, &sources, &owner, &combined, self.target) } else { HashMap::new() };
        let renamed = |v: u32| renames.get(&v).copied().unwrap_or(v);
        self.rank = combined.iter().enumerate().map(|(i, n)| (renamed(n.id), i)).collect();
        session.selection.notes = selected.into_iter().map(renamed).collect();
    }

    #[allow(clippy::too_many_arguments)]
    fn lanes(&mut self, ui: &mut Ui, area: Rect, project: &mut Project, session: &mut Session, media: &mut MediaCache, groups: &[(Uid, Vec<Uid>)], tracks_in: &dyn Fn(f32, f32) -> BTreeSet<Uid>) {
        struct Lane {
            id: Uid,
            start: f64,
            end: f64,
            color: Color32,
            name: String,
            pieces: Vec<crate::model::Piece>,
            markers: Vec<(u32, f32, f64)>,
        }
        let spb = 60.0 / project.tempo;
        let bars = project.bars();
        let lane_h = area.height() / groups.len() as f32;
        let bypass = keymap::active(ui, Action::SnapBypass);
        let axis = self.roll.axis;
        let lane_at = |y: f32| -> Option<usize> {
            let k = ((y - area.top()) / lane_h).floor();
            (k >= 0.0 && (k as usize) < groups.len()).then_some(k as usize)
        };
        let mut label: Option<&'static str> = None;
        let mut slice_at: Option<(Uid, f64)> = None;
        for (k, (track_id, ids)) in groups.iter().enumerate() {
            let rect = Rect::from_min_size(pos2(area.left(), area.top() + k as f32 * lane_h), vec2(area.width(), lane_h));
            let gutter = Rect::from_min_max(rect.min, pos2(rect.left() + GUTTER, rect.bottom()));
            let canvas = Rect::from_min_max(pos2(gutter.right(), rect.top()), rect.max);
            let header = Rect::from_min_max(canvas.min, pos2(canvas.right(), canvas.top() + HEADER_H));
            let handles = Rect::from_min_max(pos2(canvas.left(), header.bottom()), pos2(canvas.right(), header.bottom() + HANDLE_H));
            let wave = Rect::from_min_max(pos2(canvas.left(), handles.bottom()), pos2(canvas.right(), canvas.bottom() - 1.0));
            let (track_name, track_color) = project.track(*track_id).map_or((String::new(), theme::ACCENT), |t| (t.name.clone(), t.color));
            let infos: Vec<Lane> = ids
                .iter()
                .filter_map(|id| {
                    let clip = project.clip(*id)?;
                    let (ClipContent::Audio(m) | ClipContent::Video(m)) = &clip.content else { return None };
                    let pieces = clip.pieces();
                    let markers = if m.warped() {
                        pieces
                            .iter()
                            .flat_map(|p| {
                                let len = p.end - p.start;
                                m.markers.iter().filter(move |w| w.beat >= p.content - 1e-9 && w.beat <= p.content + len + 1e-9).map(move |w| (w.id, axis.x(w.beat + p.start - p.content), p.start - p.content))
                            })
                            .collect()
                    } else {
                        Vec::new()
                    };
                    Some(Lane { id: *id, start: clip.start, end: clip.end(), color: clip.tint(track_color), name: clip.name.clone(), pieces, markers })
                })
                .collect();
            let hit = |x: f32| {
                let beat = axis.beat(x);
                infos.iter().rev().find(|c| beat >= c.start && beat < c.end)
            };
            let near = |x: f32| {
                infos
                    .iter()
                    .flat_map(|c| c.markers.iter().map(move |w| (c.id, *w)))
                    .filter(|(_, w)| (w.1 - x).abs() <= HIT)
                    .min_by(|a, b| (a.1.1 - x).abs().total_cmp(&(b.1.1 - x).abs()))
                    .map(|(c, w)| (c, w.0, w.2))
            };
            let to_content = |c: &Lane, beat: f64| c.pieces.iter().find(|p| beat >= p.start && beat < p.end).map(|p| (p.content + beat - p.start, p.start - p.content));

            let response = ui.interact(canvas, ui.id().with(("timeline_lane", *track_id)), Sense::click_and_drag());
            if response.is_pointer_button_down_on() || response.clicked() {
                session.focus = Focus::Detail;
            }
            axis::click_locate(ui, &response, &axis, session, |b| b);
            super::time_tools::time_drag(ui, &response, &axis, session, 0.0, &mut self.time_anchor, tracks_in);
            let editing = matches!(session.tool, Tool::Pointer | Tool::Pen);
            let mut slice_x = None;
            if session.tool == Tool::Slice
                && let Some(pos) = response.hover_pos()
                && let Some(c) = hit(pos.x)
            {
                let at = session.snap.apply(axis.beat(pos.x), bypass);
                if at > c.start && at < c.end {
                    slice_x = Some(axis.x(at));
                    ui.ctx().set_cursor_icon(CursorIcon::Cell);
                    if response.clicked() {
                        slice_at = Some((c.id, at));
                    }
                }
            }
            if editing
                && response.drag_started_by(egui::PointerButton::Primary)
                && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            {
                let target = hit(origin.x);
                if origin.y < header.bottom()
                    && let Some(c) = target
                {
                    self.moving = Some((c.id, axis.beat(origin.x) - c.start));
                    self.move_from = Some(*track_id);
                    label = Some("Move Clip");
                } else {
                    self.marker = near(origin.x);
                    if self.marker.is_none()
                        && let Some(c) = target
                        && let Some((content, shift)) = to_content(c, axis.beat(origin.x))
                        && let Some(clip) = project.clip_mut(c.id)
                    {
                        let length = clip.offset + clip.length;
                        if let ClipContent::Audio(m) | ClipContent::Video(m) = &mut clip.content {
                            m.enable_warp(length, spb);
                            self.marker = m.add_marker(content, spb).map(|wid| (c.id, wid, shift));
                        }
                    }
                    label = Some("Warp");
                }
            }
            if response.dragged()
                && let Some(pos) = response.interact_pointer_pos()
            {
                if let Some((cid, grab)) = self.moving {
                    let start = session.snap.apply(axis.beat(pos.x) - grab, bypass).max(0.0);
                    if let Some(clip) = project.clip_mut(cid) {
                        clip.start = start;
                    }
                    if let Some(lane) = lane_at(pos.y)
                        && project.clip_track(cid).map(|t| t.id) != Some(groups[lane].0)
                        && let Some(index) = project.track_index(groups[lane].0)
                    {
                        project.move_clip_to_track(cid, index);
                    }
                    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                    label = Some("Move Clip");
                } else if let Some((cid, wid, shift)) = self.marker
                    && let Some(ClipContent::Audio(m) | ClipContent::Video(m)) = project.clip_mut(cid).map(|c| &mut c.content)
                {
                    m.move_marker(wid, session.snap.apply(axis.beat(pos.x), bypass) - shift);
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                    label = Some("Warp");
                }
            }
            if response.drag_stopped() {
                self.marker = None;
                self.moving = None;
                self.move_from = None;
            }
            if editing
                && response.double_clicked()
                && let Some(pos) = response.interact_pointer_pos()
                && pos.y >= header.bottom()
                && near(pos.x).is_none()
                && let Some(c) = hit(pos.x)
                && let Some((content, _)) = to_content(c, axis.beat(pos.x))
                && let Some(clip) = project.clip_mut(c.id)
            {
                let length = clip.offset + clip.length;
                if let ClipContent::Audio(m) | ClipContent::Video(m) = &mut clip.content {
                    m.enable_warp(length, spb);
                    m.add_marker(content, spb);
                    label = Some("Add Stretch Marker");
                }
            }
            if editing
                && response.secondary_clicked()
                && let Some(pos) = response.interact_pointer_pos()
                && let Some((cid, wid, _)) = near(pos.x)
                && let Some(ClipContent::Audio(m) | ClipContent::Video(m)) = project.clip_mut(cid).map(|c| &mut c.content)
                && m.markers.len() > 2
            {
                m.markers.retain(|w| w.id != wid);
                label = Some("Remove Stretch Marker");
            }
            if editing
                && self.marker.is_none()
                && self.moving.is_none()
                && let Some(pos) = response.hover_pos()
            {
                if pos.y < header.bottom() && hit(pos.x).is_some() {
                    ui.ctx().set_cursor_icon(CursorIcon::Grab);
                } else if near(pos.x).is_some() {
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                }
            }

            let painter = ui.painter_at(rect);
            painter.rect_filled(canvas, 0.0, theme::BG);
            painter.rect_filled(Rect::from_min_max(header.min, handles.max), 0.0, theme::PANEL_DARK);
            axis::draw_grid(&painter, wave, &axis, &bars);
            let mut covered: Vec<(f64, f64)> = infos.iter().map(|c| (c.start, c.end)).collect();
            covered.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (view_a, view_b) = axis.visible(wave);
            let mut at = view_a;
            for (a, b) in covered.iter().copied().chain([(view_b, view_b)]) {
                if a > at {
                    painter.rect_filled(Rect::from_x_y_ranges(axis.x(at).max(wave.left())..=axis.x(a).min(wave.right()), wave.y_range()), 0.0, Color32::from_black_alpha(110));
                }
                at = at.max(b);
            }
            for info in &infos {
                let x0 = axis.x(info.start).max(canvas.left());
                let x1 = axis.x(info.end).min(canvas.right());
                if x1 <= x0 {
                    continue;
                }
                let span = Rect::from_x_y_ranges(x0..=x1, wave.y_range());
                painter.rect_filled(span, 0.0, info.color.gamma_multiply(0.12));
                let moving = self.moving.is_some_and(|(c, _)| c == info.id);
                let bar = Rect::from_x_y_ranges(x0..=x1, header.top() + 1.0..=header.bottom() - 1.0);
                painter.rect_filled(bar, 2.0, if moving { info.color } else { info.color.gamma_multiply(0.8) });
                painter.with_clip_rect(bar).text(pos2(bar.left() + 4.0, bar.center().y), Align2::LEFT_CENTER, &info.name, FontId::proportional(9.5), theme::contrast_text(info.color));
                painter.line_segment([pos2(x0, header.top()), pos2(x0, wave.bottom())], Stroke::new(1.0, Color32::from_black_alpha(140)));
                let Some(clip) = project.clip(info.id) else { continue };
                let (ClipContent::Audio(m) | ClipContent::Video(m)) = &clip.content else { continue };
                let video = matches!(clip.content, ClipContent::Video(_));
                let path = m.path.clone();
                let film = if video { path.as_deref().and_then(|p| media.thumbnails(ui.ctx(), p)) } else { None };
                let has_audio = path.as_deref().and_then(|p| media.info(p)).is_none_or(|i| i.has_audio);
                let buffer = if has_audio { path.as_deref().and_then(|p| media.audio(p)) } else { None };
                let inside = painter.with_clip_rect(span.intersect(rect));
                let mut wave_rect = wave;
                if let Some((frames, interval, aspect)) = film.as_ref().filter(|f| !f.0.is_empty()) {
                    let strip_h = if buffer.is_some() { (wave.height() * 0.5).min(46.0) } else { wave.height() };
                    let strip = Rect::from_min_max(wave.min, pos2(wave.right(), wave.top() + strip_h));
                    wave_rect = Rect::from_min_max(pos2(wave.left(), strip.bottom() + 1.0), wave.max);
                    let w = (strip.height() * aspect).max(8.0);
                    let mut x = axis.x(info.start);
                    while x < span.right() {
                        if x + w >= span.left() {
                            let beat = axis.beat(x + w * 0.5);
                            let source = m.source_of(clip.content_at(beat - info.start), spb);
                            if source >= 0.0 {
                                let index = ((source / interval).floor() as usize).min(frames.len() - 1);
                                inside.image(frames[index], Rect::from_min_size(pos2(x, strip.top()), vec2(w - 1.0, strip.height())), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                            }
                        }
                        x += w;
                    }
                }
                let ink = Color32::from_rgb((info.color.r() as u16 / 2 + 110) as u8, (info.color.g() as u16 / 2 + 110) as u8, (info.color.b() as u16 / 2 + 110) as u8);
                if let Some(b) = &buffer
                    && wave_rect.height() > 6.0
                {
                    let rate = b.rate as f64;
                    let pos_at = |x: f32| m.source_of(clip.content_at(axis.beat(x) - info.start), spb) * rate;
                    super::preview::paint_samples(&inside, wave_rect.shrink2(vec2(0.0, 3.0)), b, &pos_at, ink);
                }
                for piece in clip.pieces() {
                    let len = piece.end - piece.start;
                    super::slices::paint_segments(&inside, wave, m, piece.content, piece.content + len, &|c| axis.x(piece.start + c - piece.content), ink.gamma_multiply(0.9));
                }
                super::slices::paint_fades(&inside, wave, clip, &|b| axis.x(b), &|b| axis.x(b), ink);
                for (wid, x, _) in &info.markers {
                    if *x < canvas.left() - 8.0 || *x > canvas.right() + 8.0 {
                        continue;
                    }
                    let active = self.marker.is_some_and(|(c, w, _)| c == info.id && w == *wid);
                    let c = if active { theme::SELECT } else { theme::MUTE };
                    painter.line_segment([pos2(*x, handles.top()), pos2(*x, wave.bottom())], Stroke::new(if active { 1.5 } else { 1.0 }, c.gamma_multiply(0.8)));
                    painter.add(Shape::convex_polygon(vec![pos2(x - 4.0, handles.top() + 1.0), pos2(x + 4.0, handles.top() + 1.0), pos2(*x, handles.bottom() - 1.0)], c, Stroke::NONE));
                }
            }
            if session.selection.time_tracks.contains(track_id) {
                super::time_tools::paint_band(&painter, canvas, &axis, session.selection.time, 0.0);
            }
            if let Some(x) = slice_x {
                super::time_tools::paint_slice(&painter, x, canvas.top(), canvas.bottom());
            }
            painter.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, theme::SEPARATOR));
            painter.rect_filled(gutter, 0.0, theme::PANEL);
            painter.rect_filled(Rect::from_min_size(gutter.min, vec2(3.0, gutter.height())), 0.0, track_color);
            let text = painter.with_clip_rect(gutter.shrink2(vec2(4.0, 0.0)));
            text.text(pos2(gutter.left() + 7.0, gutter.top() + 10.0), Align2::LEFT_CENTER, &track_name, FontId::proportional(10.5), theme::TEXT);
            if lane_h > 30.0 {
                text.text(pos2(gutter.left() + 7.0, gutter.top() + 24.0), Align2::LEFT_CENTER, format!("{} clip{}", infos.len(), if infos.len() == 1 { "" } else { "s" }), FontId::proportional(9.5), theme::TEXT_DIM);
            }
        }
        if let Some((id, at)) = slice_at
            && let Some(done) = crate::ops::slice(project, &mut session.selection, Some(id), at, keymap::active(ui, Action::SliceAll))
        {
            label = Some(done);
        }
        if let Some(label) = label {
            session.action_label = Some(label.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(project: &Project, id: Uid) -> Source {
        let clip = project.clip(id).unwrap();
        let ClipContent::Midi(m) = &clip.content else { unreachable!() };
        Source { track: project.clip_track(id).map_or(Uid(0), |t| t.id), pitches: m.notes.iter().map(|n| n.pitch).collect(), origin: clip.start - clip.offset, start: clip.start, end: clip.end(), color: Color32::WHITE, name: clip.name.clone() }
    }

    #[test]
    fn edits_in_song_time_land_in_each_clip() {
        let mut project = Project::empty();
        let track = project.add_track("A");
        let other = project.add_track("B");
        let mut low = project.new_clip(ClipKind::Midi, 8.0, 8.0);
        low.offset = 2.0;
        let high = project.new_clip(ClipKind::Midi, 8.0, 8.0);
        let ids = [low.id, high.id];
        if let ClipContent::Midi(m) = &mut low.content {
            m.add(Note::new(36, 3.0, 1.0, 0.8));
        }
        project.track_mut(track).unwrap().clips.push(low);
        let mut high = high;
        if let ClipContent::Midi(m) = &mut high.content {
            m.add(Note::new(72, 0.0, 1.0, 0.8));
        }
        project.track_mut(other).unwrap().clips.push(high);
        let sources: Vec<Source> = ids.iter().map(|id| source(&project, *id)).collect();
        let local = |p: &Project, id: Uid| match &p.clip(id).unwrap().content {
            ClipContent::Midi(m) => m.notes.clone(),
            _ => unreachable!(),
        };
        let first = local(&project, ids[0])[0].id;
        let mut owner = HashMap::new();
        owner.insert(vid(0, first), (0usize, first));
        let mut combined = vec![Note { id: vid(0, first), ..Note::new(36, 11.0, 1.0, 0.8) }];
        combined.push(Note { id: 999, ..Note::new(71, 12.0, 0.5, 0.8) });
        combined.push(Note { id: 1000, ..Note::new(38, 13.0, 0.5, 0.8) });
        let renames = scatter(&mut project, &ids, &sources[..], &owner, &combined, None);
        let low_notes = local(&project, ids[0]);
        let high_notes = local(&project, ids[1]);
        assert_eq!(low_notes.iter().map(|n| (n.pitch, n.start)).collect::<Vec<_>>(), vec![(36, 5.0), (38, 7.0)]);
        assert_eq!(high_notes.iter().map(|n| (n.pitch, n.start)).collect::<Vec<_>>(), vec![(71, 4.0)]);
        assert_eq!(renames.len(), 2);
        let targeted = vec![Note { id: 5000, ..Note::new(37, 14.0, 0.5, 0.8) }];
        scatter(&mut project, &ids, &sources[..], &HashMap::new(), &targeted, Some(other));
        assert_eq!(local(&project, ids[1]).iter().map(|n| (n.pitch, n.start)).collect::<Vec<_>>(), vec![(37, 6.0)]);
    }
}
