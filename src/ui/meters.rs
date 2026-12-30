//! The Meters panel: live meters of the master's sound (or a track's), a strip of sections that
//! reads well short and wide (docked at the top or bottom) and tall and narrow (at a side): the
//! level of each side, its loudness, its spectrum, a scrolling waveform and the stereo picture.
//! The engine copies the metered track's sound out after its fader while the panel shows
//! (`AudioEngine::meter`), and `crate::audio::meter::Analyzer` measures it as it comes in.

use eframe::egui::{self, Align2, Rect, Sense, Ui, pos2, vec2};

use super::{spectrum, theme, widgets};
use crate::audio::meter::{Analyzer, Reading};
use crate::model::{Project, Uid};
use crate::session::Session;

/// What the panel can show, each a section of it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Levels,
    Loudness,
    Spectrum,
    Spectrogram,
    Waveform,
    Stereo,
}

impl Section {
    pub const ALL: [Section; 6] = [Section::Levels, Section::Loudness, Section::Waveform, Section::Spectrum, Section::Spectrogram, Section::Stereo];

    pub fn key(self) -> &'static str {
        match self {
            Section::Levels => "levels",
            Section::Loudness => "loudness",
            Section::Spectrum => "spectrum",
            Section::Spectrogram => "spectrogram",
            Section::Waveform => "waveform",
            Section::Stereo => "stereo",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Section::Levels => "Levels",
            Section::Loudness => "Loudness",
            Section::Spectrum => "Spectrum",
            Section::Spectrogram => "Spectrogram",
            Section::Waveform => "Waveform",
            Section::Stereo => "Stereo",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.key() == key)
    }

    fn tip(self) -> &'static str {
        match self {
            Section::Levels => "The peak and RMS level of each side, the peak held and a light for going over full scale",
            Section::Loudness => "Momentary, short-term and integrated loudness, loudness range and true peak (EBU R 128)",
            Section::Spectrum => "The spectrum, its peaks held, coloured by band",
            Section::Spectrogram => "The spectrum over the last seconds, its level in colour: right-click it for how long and how loud",
            Section::Waveform => "The latest seconds of the sound, left up and right down, coloured by how its bass, mids and highs mix",
            Section::Stereo => "The goniometer (mid up, the sides across) and how alike the two sides are",
        }
    }

    /// Those the settings show: those left out are in `config.toml` (`hidden_meter_sections`).
    pub fn shown() -> Vec<Section> {
        let hidden = crate::config::settings().hidden_meter_sections;
        Self::ALL.into_iter().filter(|s| !hidden.iter().any(|k| k == s.key())).collect()
    }

    pub fn set_shown(self, on: bool) {
        crate::config::edit_settings(|s| {
            s.hidden_meter_sections.retain(|k| k != self.key());
            if !on {
                s.hidden_meter_sections.push(self.key().into());
            }
        });
    }

    /// How much room it takes along the panel, `size` of it where it was resized.
    fn room(self, lying: bool, across: f32, size: Option<f32>) -> Room {
        let (wants, least, grows) = match (self, lying) {
            // Lying low there is no room for the figures under the meter: they are beside it.
            (Section::Levels, true) if across < LEVELS_LOW => (96.0f32, 52.0f32, false),
            (Section::Levels, true) => (62.0, 52.0, false),
            (Section::Levels, false) => (52.0, 52.0, false),
            (Section::Loudness, true) => (250.0, 90.0, false),
            (Section::Loudness, false) => (150.0, 76.0, false),
            // Square, but no larger than its half of the panel.
            (Section::Stereo, _) => (across.min(260.0), 60.0, false),
            (Section::Spectrum, _) => (300.0, 40.0, true),
            (Section::Waveform | Section::Spectrogram, _) => (200.0, 40.0, true),
        };
        let size = size.unwrap_or(wants);
        let least = least.min(size);
        // What grows wants no more than its least, and shares what is over in proportion to its size.
        if grows { Room { wants: least, least, grows: (size - least).max(0.01) } } else { Room { wants: size, least, grows: 0.0 } }
    }
}

/// How tall a strip is at least for the levels' figures to be under their meter.
const LEVELS_LOW: f32 = 122.0;
/// How thick the line between two sections is.
const SPLIT: f32 = 1.0;

/// How much room a section wants along the panel, the least it can do with when there is too little (what
/// the others give up first), and its share of what is over (none for the sections of a set size).
struct Room {
    wants: f32,
    least: f32,
    grows: f32,
}

/// How long each section is along `length`, with `gap` between them: what each wants, what is
/// over shared out among those that grow (or all alike when none does); short of room, they give
/// up what they can spare toward their least alike, and past that all shrink alike.
fn lengths(rooms: &[Room], length: f32, gap: f32) -> Vec<f32> {
    let room = (length - gap * rooms.len().saturating_sub(1) as f32).max(0.0);
    let wants: f32 = rooms.iter().map(|r| r.wants).sum();
    let over = room - wants;
    if over >= 0.0 {
        let grows: f32 = rooms.iter().map(|r| r.grows).sum();
        return rooms.iter().map(|r| r.wants + if grows > 0.0 { over * r.grows / grows } else { over / rooms.len() as f32 }).collect();
    }
    let spare: f32 = rooms.iter().map(|r| r.wants - r.least).sum();
    if spare >= -over {
        return rooms.iter().map(|r| r.wants + over * (r.wants - r.least) / spare.max(1e-3)).collect();
    }
    let least: f32 = rooms.iter().map(|r| r.least).sum();
    rooms.iter().map(|r| r.least * room / least.max(1e-3)).collect()
}

/// The sections as they were last laid out along the panel.
#[derive(Clone, Default)]
struct Laid {
    lying: bool,
    across: f32,
    sizes: Vec<(Section, f32)>,
}

impl Laid {
    fn new(area: egui::Vec2) -> Self {
        // Lying along a wide strip, or stacked in a tall one.
        let lying = area.x >= area.y * 1.6;
        let (length, across) = if lying { (area.x, area.y) } else { (area.y, area.x) };
        let settings = crate::config::settings();
        let resized = if lying { &settings.meter_section_widths } else { &settings.meter_section_heights };
        let sections = Section::shown();
        let rooms: Vec<Room> = sections.iter().map(|s| s.room(lying, across, resized.get(s.key()).copied())).collect();
        let sizes = sections.into_iter().zip(lengths(&rooms, length, SPLIT)).collect();
        Self { lying, across, sizes }
    }

    /// Moves the line after section `k` by `by`: what one side of it gains the other loses, down to the
    /// least each can do with.
    fn part(&mut self, k: usize, by: f32) {
        let Some([(a, long), (b, other)]) = self.sizes.get_mut(k..k + 2).and_then(|pair| pair.as_mut_array::<2>()) else { return };
        let spare = |section: &Section, size: f32| (size - section.room(self.lying, self.across, None).least).max(0.0);
        let by = by.clamp(-spare(a, *long), spare(b, *other));
        *long += by;
        *other -= by;
    }

    /// Keeps the sizes in `config.toml`: those of all that show, so the rest stay as they are.
    fn keep(&self) {
        crate::config::edit_settings(|s| {
            let sizes = if self.lying { &mut s.meter_section_widths } else { &mut s.meter_section_heights };
            sizes.extend(self.sizes.iter().map(|(section, size)| (section.key().to_string(), (size * 10.0).round() / 10.0)));
        });
    }
}

/// The panel's own state, the session's: what it measures, and whether it showed.
#[derive(Default)]
pub struct MetersPanel {
    /// The track it meters; none for the master.
    pub source: Option<Uid>,
    pub analyzer: Option<Analyzer>,
    /// The track the analyzer measures.
    measuring: Option<Uid>,
    /// Each side's peak as shown, falling after it.
    pub peak: [f32; 2],
    /// Whether the panel showed in the last frame: only then does the engine send it anything.
    pub shown: bool,
    /// Whether it measured in the last frame, for agents to be told.
    pub measuring_now: bool,
    laid: Laid,
    incoming: Vec<[f32; 2]>,
}

/// How fast a shown peak falls, in dB a second.
const FALL: f32 = 24.0;

impl MetersPanel {
    /// Has the engine send the sound of the track to meter while the panel showed in the last frame,
    /// and measures what came since. `dt` is the time since the last frame, in seconds.
    pub fn update(&mut self, project: &Project, audio: &mut crate::audio::AudioEngine, dt: f32) {
        let track = self.source.filter(|id| project.track(*id).is_some()).unwrap_or(project.master.id);
        if self.source.is_some_and(|id| id != track) {
            self.source = None;
        }
        audio.meter(self.shown.then_some(track));
        self.measuring_now = self.shown;
        self.shown = false;
        self.incoming.clear();
        audio.take_metered(&mut self.incoming);
        let Some(rate) = audio.running_rate() else { return };
        if self.analyzer.as_ref().is_none_or(|a| a.rate != rate) || self.measuring != Some(track) {
            self.analyzer = Some(Analyzer::new(rate));
            self.measuring = Some(track);
            self.peak = [0.0; 2];
        }
        let Some(analyzer) = &mut self.analyzer else { return };
        analyzer.feed(&self.incoming);
        let fresh = analyzer.take_peak();
        let fall = 10f32.powf(-FALL * dt / 20.0);
        for (shown, fresh) in self.peak.iter_mut().zip(fresh) {
            *shown = fresh.max(*shown * fall);
        }
    }

    pub fn reading(&self) -> Reading {
        self.analyzer.as_ref().map(Analyzer::reading).unwrap_or_default()
    }

    /// Starts the loudness and the highest peaks afresh.
    pub fn reset(&mut self) {
        if let Some(analyzer) = &mut self.analyzer {
            analyzer.reset();
        }
    }

    /// Makes `section` `size` points long along the panel, as a drag of the line after it does (or, of the
    /// last, before it).
    pub fn resize(&mut self, section: Section, size: f32) -> Result<(), &'static str> {
        let sizes = &self.laid.sizes;
        let k = sizes.iter().position(|(s, _)| *s == section).filter(|_| self.measuring_now).ok_or("that section doesn't show")?;
        let by = size - sizes[k].1;
        if k + 1 < sizes.len() { self.laid.part(k, by) } else if k > 0 { self.laid.part(k - 1, -by) }
        self.laid.keep();
        Ok(())
    }

    /// Its readings as agents get them, of what it measured last frame (a new source is
    /// measured from the next): levels in dBFS, loudness in LUFS and LU.
    pub fn told(&self, project: &Project) -> serde_json::Value {
        let r = self.reading();
        let db = |level: f32| widgets::db_text(level);
        let lufs = |v: Option<f64>| v.filter(|v| *v > -70.0).map(|v| (v * 10.0).round() / 10.0);
        serde_json::json!({
            "track": self.measuring.unwrap_or(project.master.id).0,
            "peak": self.peak.map(db),
            "rms": r.rms.map(db),
            "momentary": lufs(r.momentary),
            "short_term": lufs(r.short_term),
            "integrated": lufs(r.integrated),
            "range": lufs(r.range),
            "true_peak": db(r.true_peak),
            "sample_peak": db(r.sample_peak),
            "sizes": self.laid.sizes.iter().map(|(section, size)| (section.key().to_string(), serde_json::json!(size.round()))).collect::<serde_json::Map<_, _>>(),
            "correlation": r.correlation.map(|k| (f64::from(k) * 100.0).round() / 100.0),
        })
    }
}

pub fn show(ui: &mut Ui, project: &Project, session: &mut Session) {
    let rect = ui.available_rect_before_wrap();
    ui.allocate_rect(rect, Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme::separator());
    session.meters_panel.shown = true;
    // While a line is dragged the sizes are the panel's; let go of, they are the settings'.
    let dragged = ui.data(|d| d.get_temp::<bool>(egui::Id::new("meters_parting"))).unwrap_or(false);
    if !dragged {
        session.meters_panel.laid = Laid::new(rect.size());
    }
    let laid = session.meters_panel.laid.clone();
    if laid.sizes.is_empty() {
        ui.painter().rect_filled(rect, 0.0, theme::panel());
        widgets::placeholder(ui.painter(), rect, "Every section is hidden · show some with ⚙");
    }
    // Each on whole points, so the lines between are sharp.
    let mut at = if laid.lying { rect.left() } else { rect.top() };
    let mut areas = Vec::with_capacity(laid.sizes.len());
    for (_, size) in &laid.sizes {
        let (from, to) = (at.round(), (at + size).round());
        areas.push(if laid.lying { Rect::from_x_y_ranges(from..=to, rect.y_range()) } else { Rect::from_x_y_ranges(rect.x_range(), from..=to) }.intersect(rect));
        at += size + SPLIT;
    }
    let panel = &mut session.meters_panel;
    let reading = panel.reading();
    for ((section, _), &area) in laid.sizes.iter().zip(&areas) {
        if area.width() < 4.0 || area.height() < 4.0 {
            continue;
        }
        ui.painter().rect_filled(area, 0.0, theme::panel_dark());
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area).id_salt(section.key()));
        child.set_clip_rect(area.intersect(ui.clip_rect()));
        widgets::name(&child, area, section.label());
        match section {
            Section::Levels => levels(&mut child, area, laid.lying, panel, &reading),
            Section::Loudness => {
                let history = panel.analyzer.as_ref().map(Analyzer::loudness_history).cloned().unwrap_or_default();
                if widgets::loudness(&mut child, area, egui::Id::new("meters_loudness"), &reading, &history).clicked() {
                    panel.reset();
                }
            }
            Section::Spectrum => spectrum(&mut child, area, panel),
            Section::Spectrogram => {
                let rate = panel.analyzer.as_ref().map_or(48000.0, |a| a.rate);
                let fresh: Vec<f32> = panel.incoming.iter().map(|[l, r]| (l + r) * 0.5).collect();
                let mut inner = child.new_child(egui::UiBuilder::new().max_rect(area));
                widgets::spectrogram(&mut inner, egui::Id::new("meters_spectrogram"), rate, &fresh);
                caption(&child, area, "Spectrogram");
            }
            Section::Waveform => {
                match &panel.analyzer {
                    Some(analyzer) => widgets::band_waveform(child.painter(), area, analyzer.waveform()),
                    None => widgets::band_waveform(child.painter(), area, &Default::default()),
                }
                caption(&child, area, "Waveform");
            }
            Section::Stereo => {
                match &panel.analyzer {
                    Some(analyzer) => widgets::stereo_scope(&child, area, &[], analyzer.goniometer()),
                    None => widgets::stereo_scope(&child, area, &[], &[]),
                };
            }
        }
    }
    let mut parting = false;
    for (k, pair) in areas.windows(2).enumerate() {
        let gap = if laid.lying { Rect::from_x_y_ranges(pair[0].right()..=pair[1].left(), rect.y_range()) } else { Rect::from_x_y_ranges(rect.x_range(), pair[0].bottom()..=pair[1].top()) };
        let line = widgets::splitter(ui, egui::Id::new(("meters_line", k)), gap, !laid.lying, &format!("Line between {} and {}", laid.sizes[k].0.label(), laid.sizes[k + 1].0.label()));
        if line.dragged() {
            parting = true;
            panel.laid.part(k, if laid.lying { line.drag_delta().x } else { line.drag_delta().y });
        }
        if line.drag_stopped() {
            panel.laid.keep();
        }
    }
    ui.data_mut(|d| d.insert_temp(egui::Id::new("meters_parting"), parting));
    settings(ui, rect, project, session);
    // It moves while anything comes in.
    if session.meters_panel.measuring_now {
        ui.ctx().request_repaint();
    }
}

/// A section's name, small in its corner, where there is room for it.
fn caption(ui: &Ui, area: Rect, text: &str) {
    if area.height() >= 60.0 && area.width() >= 90.0 {
        let font = egui::TextStyle::Small.resolve(ui.style());
        ui.painter().text(area.min + vec2(6.0, 4.0), Align2::LEFT_TOP, text.to_uppercase(), font, theme::text_dim().gamma_multiply(0.8));
    }
}

/// The level meter, its scale and the levels in figures, standing in a strip and lying in a column.
fn levels(ui: &mut Ui, area: Rect, standing: bool, panel: &MetersPanel, reading: &Reading) {
    let level = widgets::Level { peak: panel.peak, rms: Some(reading.rms) };
    let id = egui::Id::new("meters_level");
    let inner = area.shrink(6.0);
    let figures = |ui: &Ui, at: egui::Pos2, align: Align2| {
        let font = egui::FontId::monospace(9.5);
        let top = panel.peak[0].max(panel.peak[1]);
        let rms = reading.rms[0].max(reading.rms[1]);
        ui.painter().text(at, align, widgets::db_text(top), font.clone(), widgets::db_color(top));
        ui.painter().text(at + vec2(0.0, 11.0), align, widgets::db_text(rms), font, theme::text_dim());
    };
    if standing {
        // The bars, the scale right of them, and the figures under both where there's room, else right of them.
        const SCALE_W: f32 = 18.0;
        const FIGURES_W: f32 = 32.0;
        let under = area.height() >= LEVELS_LOW;
        let beside = !under && inner.width() >= 26.0 + SCALE_W + FIGURES_W;
        let height = if under { inner.height() - 26.0 } else { inner.height() };
        // Taller than wide, or it would lie.
        let bars = vec2((inner.width() - SCALE_W - if beside { FIGURES_W } else { 0.0 }).min(height), height);
        let meter = Rect::from_min_size(inner.min, bars.max(vec2(8.0, 8.0)));
        widgets::level_meter(ui, meter, id, level);
        widgets::meter_scale(ui.painter(), Rect::from_min_size(pos2(meter.right() + 4.0, meter.top()), vec2(SCALE_W - 4.0, meter.height())));
        if under {
            figures(ui, pos2(inner.left(), meter.bottom() + 4.0), Align2::LEFT_TOP);
        } else if beside {
            figures(ui, inner.right_top(), Align2::RIGHT_TOP);
        }
    } else {
        // Lying: the bars across, the scale under them, the figures at their right, short of the
        // panel's ⚙ in the corner.
        let figures_w = 40.0 + 26.0;
        let meter = Rect::from_min_max(inner.min, pos2(inner.right() - figures_w, inner.top() + 18.0));
        widgets::level_meter(ui, meter, id, level);
        widgets::meter_scale(ui.painter(), Rect::from_min_max(pos2(meter.left(), meter.bottom() + 2.0), pos2(meter.right(), inner.bottom())));
        figures(ui, pos2(inner.right() - 26.0, meter.top() - 1.0), Align2::RIGHT_TOP);
    }
}

/// The spectrum through the GPU path the EQ's analyser draws by: the latest, smoothed, over its
/// peaks held (falling slowly) as a faint fill.
fn spectrum(ui: &mut Ui, area: Rect, panel: &MetersPanel) {
    let plot = area;
    ui.painter().rect_filled(plot, 0.0, theme::bg());
    spectrum::frequency_grid(ui.painter(), plot);
    caption(ui, area, "Spectrum");
    let Some(analyzer) = &panel.analyzer else { return };
    let freqs = spectrum::frequencies(plot);
    let Some(fresh) = spectrum::curve(analyzer.spectrum(), analyzer.rate, &freqs) else { return };
    let id = egui::Id::new("meters_spectrum");
    let now = spectrum::smoothed(ui, id, fresh).into_iter().map(spectrum::height).collect::<Vec<f32>>();
    // The peaks: held a second, then falling at 12 dB a second.
    let dt = ui.input(|i| i.stable_dt).min(0.1);
    let time = ui.input(|i| i.time);
    let key = id.with("held");
    let (mut held, mut since): (Vec<f32>, Vec<f64>) = ui.data(|d| d.get_temp(key)).filter(|(h, _): &(Vec<f32>, Vec<f64>)| h.len() == now.len()).unwrap_or_else(|| (now.clone(), vec![time; now.len()]));
    let fall = 12.0 * dt / (spectrum::db_at(1.0) - spectrum::db_at(0.0));
    for ((h, s), n) in held.iter_mut().zip(&mut since).zip(&now) {
        if *n >= *h {
            *h = *n;
            *s = time;
        } else if time - *s > 1.0 {
            *h = (*h - fall).max(*n);
        }
    }
    ui.data_mut(|d| d.insert_temp(key, (held.clone(), since)));
    spectrum::draw(ui.painter(), plot, [held, now], theme::text_dim(), [theme::accent(); 3], [1.0; 2]);
}

/// The ⚙ in the panel's corner, and the settings it opens: what it meters and which sections show.
fn settings(ui: &mut Ui, rect: Rect, project: &Project, session: &mut Session) {
    let corner = Rect::from_min_max(pos2(rect.right() - 80.0, rect.top()), pos2(rect.right(), rect.top() + 22.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(corner).layout(egui::Layout::right_to_left(egui::Align::Center)));
    let button = widgets::segment(&mut child, false, "⚙").on_hover_text("What the meters show");
    let panel = &mut session.meters_panel;
    widgets::panel(&button, button.id.with("meters_settings"), widgets::Opener::Below, |ui| {
        widgets::table(ui, |table| {
            table.heading("Meters");
            table.row("Meter", |ui| {
                let choices = std::iter::once((None, "Master".to_string())).chain(project.tracks.iter().map(|t| (Some(t.id), t.name.clone())));
                widgets::Dropdown::new("meters_source").show_value(ui, &mut panel.source, choices).on_hover_text("Whose sound the meters show, after its fader");
            });
            let shown = Section::shown();
            for section in Section::ALL {
                let mut on = shown.contains(&section);
                if table.switch(section.label(), &mut on).on_hover_text(section.tip()).changed() {
                    section.set_shown(on);
                }
            }
            if table.button("Reset Loudness and Peaks", true).on_hover_text("A click on the loudness does too").clicked() {
                panel.reset();
            }
            let kept = crate::config::settings();
            if table.button("Reset Sizes", !kept.meter_section_widths.is_empty() || !kept.meter_section_heights.is_empty()).on_hover_text("Drag the lines between the sections to resize them").clicked() {
                crate::config::edit_settings(|s| {
                    s.meter_section_widths.clear();
                    s.meter_section_heights.clear();
                });
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Event, Modifiers, PointerButton, Pos2, Shape};

    #[test]
    fn sections_share_the_panel_by_what_they_want_and_can_spare() {
        let rooms: Vec<Room> = Section::ALL.into_iter().map(|s| s.room(true, 140.0, None)).collect();
        let wide = lengths(&rooms, 1600.0, 1.0);
        assert!((wide.iter().sum::<f32>() + 5.0 - 1600.0).abs() < 0.01, "they fill it: {wide:?}");
        assert_eq!([wide[0], wide[1], wide[5]], [62.0, 250.0, 140.0], "the levels, loudness and stereo keep their size");
        assert!((wide[3] / wide[2] - 1.5).abs() < 0.2, "the spectrum grows more than the waveform: {wide:?}");
        let rooms: Vec<Room> = Section::ALL.into_iter().map(|s| s.room(false, 340.0, None)).collect();
        let short = lengths(&rooms, 400.0, 1.0);
        assert!((short.iter().sum::<f32>() + 5.0 - 400.0).abs() < 0.01, "{short:?}");
        assert_eq!(short[0], 52.0, "the levels give up nothing while others can: {short:?}");
        assert!(short.iter().zip(&rooms).all(|(l, r)| *l >= r.least - 0.01), "nothing under its least: {short:?}");
        let tiny = lengths(&rooms, 100.0, 1.0);
        assert!((tiny.iter().sum::<f32>() + 5.0 - 100.0).abs() < 0.01 && tiny.iter().all(|l| *l > 0.0), "{tiny:?}");
    }

        /// The panel alone in a window of `size` with these `events`, and every text there with its place.
    fn drawn(ctx: &egui::Context, session: &mut Session, size: egui::Vec2, events: Vec<Event>) -> Vec<(String, Rect)> {
        let project = Project::empty();
        let input = egui::RawInput { events, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), ..Default::default() };
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| show(ui, &project, session));
        });
        fn texts(shape: &Shape, out: &mut Vec<(String, Rect)>) {
            match shape {
                Shape::Vec(shapes) => shapes.iter().for_each(|s| texts(s, out)),
                Shape::Text(t) => out.push((t.galley.text().to_string(), t.galley.mesh_bounds.translate(t.pos.to_vec2()))),
                _ => {}
            }
        }
        let mut out = Vec::new();
        output.shapes.iter().for_each(|s| texts(&s.shape, &mut out));
        out
    }

    #[test]
    fn no_text_lies_over_another_however_low_or_narrow_the_panel_is() {
        for size in [vec2(1100.0, 61.0), vec2(1100.0, 46.0), vec2(1100.0, 90.0), vec2(1600.0, 121.0), vec2(1600.0, 200.0), vec2(230.0, 900.0), vec2(380.0, 700.0)] {
            let (ctx, mut session) = (egui::Context::default(), Session::default());
            drawn(&ctx, &mut session, size, vec![]);
            let texts = drawn(&ctx, &mut session, size, vec![]);
            assert!(texts.iter().any(|t| t.0 == "⚙") && texts.iter().any(|t| t.0 == "M"), "{texts:?}");
            for (k, (a, at)) in texts.iter().enumerate() {
                for (b, other) in &texts[k + 1..] {
                    assert!(!at.shrink(0.5).intersects(other.shrink(0.5)), "{size:?}: {a} lies over {b}: {at:?} {other:?}");
                }
            }
        }
    }

    #[test]
    fn a_line_between_sections_is_dragged_and_stays_where_it_is_put() {
        let (ctx, mut session) = (egui::Context::default(), Session::default());
        let size = vec2(1400.0, 100.0);
        drawn(&ctx, &mut session, size, vec![]);
        let sizes = |session: &Session| session.meters_panel.laid.sizes.iter().map(|s| s.1).collect::<Vec<_>>();
        let before = sizes(&session);
        let line = pos2(before[..3].iter().sum::<f32>() + 2.5, 50.0);
        let button = |pos: Pos2, pressed: bool| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let mut to = line;
        drawn(&ctx, &mut session, size, vec![Event::PointerMoved(line)]);
        drawn(&ctx, &mut session, size, vec![button(line, true)]);
        for _ in 0..10 {
            to.x += 10.0;
            drawn(&ctx, &mut session, size, vec![Event::PointerMoved(to)]);
        }
        drawn(&ctx, &mut session, size, vec![button(to, false)]);
        drawn(&ctx, &mut session, size, vec![]);
        let after = sizes(&session);
        let kept = crate::config::settings();
        crate::config::edit_settings(|s| s.meter_section_widths.clear());
        for (k, by) in [0.0, 0.0, 100.0, -100.0, 0.0, 0.0].into_iter().enumerate() {
            assert!((after[k] - before[k] - by).abs() < 0.5, "section {k}: {before:?} to {after:?}");
        }
        assert!((kept.meter_section_widths["waveform"] - after[2]).abs() < 0.1 && kept.meter_section_heights.is_empty(), "it is in the settings");
    }

    #[test]
    fn a_section_gives_up_no_more_than_it_can() {
        let mut laid = Laid { lying: true, across: 100.0, sizes: Section::ALL.into_iter().map(|s| (s, 200.0)).collect() };
        laid.part(2, 1000.0);
        assert_eq!((laid.sizes[2].1, laid.sizes[3].1), (360.0, 40.0));
        laid.part(2, -1000.0);
        assert_eq!((laid.sizes[2].1, laid.sizes[3].1), (40.0, 360.0));
        laid.part(5, 10.0);
        assert_eq!(laid.sizes[5].1, 200.0, "there is no line after the last");
    }

    #[test]
    fn resized_sections_keep_their_proportions_in_a_wider_panel() {
        let sizes = [(Section::Levels, 100.0), (Section::Waveform, 300.0), (Section::Spectrum, 100.0)];
        let lay = |length: f32| lengths(&sizes.map(|(s, size)| s.room(true, 100.0, Some(size))), length, 1.0);
        let (same, wider) = (lay(502.0), lay(1002.0));
        assert!(same.iter().zip(sizes).all(|(l, (_, size))| (l - size).abs() < 0.1), "{same:?}");
        assert!((wider[0] - 100.0).abs() < 0.1 && wider[1] > wider[2] * 3.0, "{wider:?}");
    }
}
