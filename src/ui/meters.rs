//! The Meters panel: live meters of the master's sound (or a track's), a strip of sections that
//! reads well short and wide (docked at the top or bottom) and tall and narrow (at a side): the
//! level of each side, its loudness, its spectrum, a scrolling waveform and the stereo picture.
//! The engine copies the metered track's sound out after its fader while the panel shows
//! (`AudioEngine::meter`), and `crate::audio::meter::Analyzer` measures it as it comes in.

use eframe::egui::{self, Align2, Rect, Sense, Ui, pos2, vec2};

use super::{spectrum, theme, widgets};
use crate::audio::meter::{Analyzer, CROSSOVERS, Reading};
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

    /// How much room it takes along the panel: what it wants, the least it can do with when
    /// there is too little (what the others give up first), and its share of what is over (none
    /// for the sections of a set size).
    fn room(self, lying: bool, across: f32) -> Room {
        let (wants, least, grows) = match (self, lying) {
            (Section::Levels, true) => (72.0f32, 72.0f32, 0.0f32),
            (Section::Levels, false) => (52.0, 52.0, 0.0),
            (Section::Loudness, true) => (250.0, 200.0, 0.0),
            (Section::Loudness, false) => (150.0, 76.0, 0.0),
            // Square, but no larger than its half of the panel.
            (Section::Stereo, _) => (across.min(260.0), 60.0, 0.0),
            (Section::Spectrum, _) => (120.0, 40.0, 3.0),
            (Section::Waveform, _) => (120.0, 40.0, 2.0),
            (Section::Spectrogram, _) => (120.0, 40.0, 2.0),
        };
        Room { wants, least: least.min(wants), grows }
    }
}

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

impl Section {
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
    /// Whether it measured in the last frame, for the socket to say.
    pub measuring_now: bool,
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

    /// Its readings as the socket gives them, of what it measured last frame (a new source is
    /// measured from the next): levels in dBFS, loudness in LUFS and LU.
    pub fn describe(&self, project: &Project) -> String {
        let r = self.reading();
        let measured = self.measuring.filter(|id| *id != project.master.id).and_then(|id| project.track(id)).map_or_else(|| "Master".into(), |t| t.name.clone());
        let db = |level: f32| widgets::db_text(level);
        let lufs = |v: Option<f64>| v.filter(|v| *v > -70.0).map_or("none".into(), |v| format!("{v:.1}"));
        format!(
            "source={} peak={},{} rms={},{} momentary={} short-term={} integrated={} range={} true-peak={} sample-peak={} correlation={}",
            measured,
            db(self.peak[0]),
            db(self.peak[1]),
            db(r.rms[0]),
            db(r.rms[1]),
            lufs(r.momentary),
            lufs(r.short_term),
            lufs(r.integrated),
            r.range.map_or("none".into(), |v| format!("{v:.1}")),
            db(r.true_peak),
            db(r.sample_peak),
            r.correlation.map_or("none".into(), |k| format!("{k:+.2}")),
        )
    }
}

pub fn show(ui: &mut Ui, project: &Project, session: &mut Session) {
    let rect = ui.available_rect_before_wrap();
    ui.allocate_rect(rect, Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme::separator());
    session.meters_panel.shown = true;
    let sections = Section::shown();
    if sections.is_empty() {
        ui.painter().rect_filled(rect, 0.0, theme::panel());
        widgets::placeholder(ui.painter(), rect, "Every section is hidden · show some with ⚙");
    }
    // Lying along a wide strip, or stacked in a tall one.
    let lying = rect.width() >= rect.height() * 1.6;
    let length = if lying { rect.width() } else { rect.height() };
    let across = if lying { rect.height() } else { rect.width() };
    let gap = 1.0;
    let rooms: Vec<Room> = sections.iter().map(|s| s.room(lying, across)).collect();
    let sizes = lengths(&rooms, length, gap);
    let mut at = if lying { rect.left() } else { rect.top() };
    let panel = &mut session.meters_panel;
    let reading = panel.reading();
    for (section, size) in sections.iter().zip(sizes) {
        let area = if lying { Rect::from_min_max(pos2(at, rect.top()), pos2(at + size, rect.bottom())) } else { Rect::from_min_max(pos2(rect.left(), at), pos2(rect.right(), at + size)) };
        at += size + gap;
        let area = area.intersect(rect);
        if area.width() < 4.0 || area.height() < 4.0 {
            continue;
        }
        ui.painter().rect_filled(area, 0.0, theme::panel_dark());
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area).id_salt(section.key()));
        child.set_clip_rect(area.intersect(ui.clip_rect()));
        widgets::name(&child, area, section.label());
        match section {
            Section::Levels => levels(&mut child, area, panel, &reading),
            Section::Loudness => {
                let history = panel.analyzer.as_ref().map(Analyzer::loudness_history).cloned().unwrap_or_default();
                if widgets::loudness(&mut child, area, egui::Id::new("meters_loudness"), &reading, &history).clicked() {
                    panel.reset();
                }
            }
            Section::Spectrum => spectrum(&mut child, area, panel),
            Section::Spectrogram => {
                let plot = area.shrink2(vec2(0.0, 4.0));
                let rate = panel.analyzer.as_ref().map_or(48000.0, |a| a.rate);
                let fresh: Vec<f32> = panel.incoming.iter().map(|[l, r]| (l + r) * 0.5).collect();
                let mut inner = child.new_child(egui::UiBuilder::new().max_rect(plot));
                widgets::spectrogram(&mut inner, egui::Id::new("meters_spectrogram"), rate, &fresh);
                caption(&child, area, "Spectrogram");
            }
            Section::Waveform => {
                let plot = area.shrink2(vec2(0.0, 4.0));
                match &panel.analyzer {
                    Some(analyzer) => widgets::band_waveform(child.painter(), plot, analyzer.waveform()),
                    None => widgets::band_waveform(child.painter(), plot, &Default::default()),
                }
                caption(&child, area, "Waveform");
            }
            Section::Stereo => {
                let side = area.width().min(area.height()) - 8.0;
                let square = Rect::from_center_size(area.center(), vec2(side, side).max(vec2(8.0, 8.0)));
                match &panel.analyzer {
                    Some(analyzer) => widgets::stereo_scope(&mut child, square, analyzer.goniometer()),
                    None => widgets::stereo_scope(&mut child, square, &Default::default()),
                }
            }
        }
    }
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
fn levels(ui: &mut Ui, area: Rect, panel: &MetersPanel, reading: &Reading) {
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
    if area.height() >= area.width() {
        // Standing: the bars, the scale right of them, and the figures under both where there's room.
        let room_for_figures = inner.height() >= 110.0;
        let bars_h = if room_for_figures { inner.height() - 26.0 } else { inner.height() };
        let meter = Rect::from_min_size(inner.min, vec2(26.0, bars_h));
        widgets::level_meter(ui, meter, id, level);
        widgets::meter_scale(ui.painter(), Rect::from_min_max(pos2(meter.right() + 4.0, meter.top()), pos2(inner.right(), meter.bottom())));
        if room_for_figures {
            figures(ui, pos2(inner.left(), meter.bottom() + 4.0), Align2::LEFT_TOP);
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

/// The spectrum through the GPU path the EQ's analyser draws by: the latest, smoothed, in the
/// waveform's colours by band, over its peaks held (falling slowly) as a faint fill.
fn spectrum(ui: &mut Ui, area: Rect, panel: &MetersPanel) {
    let plot = area.shrink2(vec2(0.0, 4.0));
    ui.painter().rect_filled(plot, 0.0, theme::bg());
    spectrum::frequency_grid(ui.painter(), plot);
    caption(ui, area, "Spectrum");
    let Some(analyzer) = &panel.analyzer else { return };
    let freqs = spectrum::frequencies(plot);
    let Some(fresh) = spectrum::levels(analyzer.spectrum(), analyzer.rate, &freqs) else { return };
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
    let across = |hz: f32| (spectrum::log_x(plot, hz) - plot.left()) / plot.width();
    spectrum::draw(ui.painter(), plot, [held, now], theme::text_dim(), [theme::wave_low(), theme::wave_mid(), theme::wave_high()], CROSSOVERS.map(across));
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
            if table.button("Reset Loudness and Peaks", true).clicked() {
                panel.reset();
            }
            table.note("Click the loudness to reset it too. Which sections show is kept in config.toml.");
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_share_the_panel_by_what_they_want_and_can_spare() {
        let rooms: Vec<Room> = Section::ALL.into_iter().map(|s| s.room(true, 140.0)).collect();
        let wide = lengths(&rooms, 1600.0, 1.0);
        assert!((wide.iter().sum::<f32>() + 5.0 - 1600.0).abs() < 0.01, "they fill it: {wide:?}");
        assert_eq!([wide[0], wide[1], wide[5]], [72.0, 250.0, 140.0], "the levels, loudness and stereo keep their size");
        assert!((wide[3] / wide[2] - 1.5).abs() < 0.2, "the spectrum grows more than the waveform: {wide:?}");
        let rooms: Vec<Room> = Section::ALL.into_iter().map(|s| s.room(false, 340.0)).collect();
        let short = lengths(&rooms, 400.0, 1.0);
        assert!((short.iter().sum::<f32>() + 5.0 - 400.0).abs() < 0.01, "{short:?}");
        assert_eq!(short[0], 52.0, "the levels give up nothing while others can: {short:?}");
        assert!(short.iter().zip(&rooms).all(|(l, r)| *l >= r.least - 0.01), "nothing under its least: {short:?}");
        let tiny = lengths(&rooms, 100.0, 1.0);
        assert!((tiny.iter().sum::<f32>() + 5.0 - 100.0).abs() < 0.01 && tiny.iter().all(|l| *l > 0.0), "{tiny:?}");
    }
}
