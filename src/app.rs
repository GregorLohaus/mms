use std::path::{Path, PathBuf};

use eframe::egui::{self, Frame, Key, Margin, ViewportCommand};

#[cfg(test)]
mod click_tests;
mod multiplayer;
pub mod presets;
mod preview;
mod projects;
mod report;
mod tools;

use crate::audio::AudioEngine;
use crate::bounce::Bounce;
use crate::file;
use crate::history::History;
use crate::keymap::{Action, Scope, Taken};
use crate::model::Project;
use crate::plugin::PluginEvent;
use crate::plugin::scan::Scanner;
use crate::session::{FileAction, Focus, Keyboard, Session, TransportCommand};
use crate::ui::arranger::Arranger;
use crate::ui::editor::Editor;
use crate::ui::{audio_settings, cursor, hints, inspector, mixer, theme, transport, widgets};

pub struct App {
    /// What linked clips shared last frame, to spot which clone was edited.
    links: std::collections::HashMap<crate::model::Uid, crate::model::Shared>,
    project: Project,
    session: Session,
    history: History,
    arranger: Arranger,
    editor: Editor,
    audio: AudioEngine,
    midi: crate::midi_input::MidiInputs,
    recorder: Option<(crate::recorder::Recorder, crate::session::Selection)>,
    /// Recording what comes in to armed tracks.
    audio_recorder: Option<crate::audio_recorder::AudioRecorder>,
    placed: std::collections::HashMap<crate::model::Uid, (usize, f64, f64)>,
    seen_jumps: u64,
    /// The project as the Clip Launcher has it heard, while it plays.
    heard: crate::launch::Heard,
    scanner: Scanner,
    video: crate::media_cache::MediaCache,
    browser: crate::ui::browser::Browser,
    nebula: crate::ui::nebula::Panel,
    exports: Vec<crate::export::Job>,
    previewer: preview::Previewer,
    render: Option<crate::render::Job>,
    bounce: Option<(crate::bounce::Job, Bounced)>,
    clip_samples: Vec<ClipSamples>,
    render_pending: Option<crate::render::Spec>,
    /// The song as it is rendered, while its plugins load for that.
    render_loading: Option<(Project, crate::plugin::Apart)>,
    /// What an agent waits for a plugin to be loaded for, by its device.
    landing: Vec<(crate::model::Uid, crate::mcp::server::Call)>,
    clip_renders: Vec<crate::render::ClipRender>,
    samplings: Vec<crate::sampling::Loading>,
    waker: crate::plugin::Waker,
    /// What agents reach mms at, while that is on in the settings.
    server: Option<crate::mcp::server::Server>,
    /// What agents asked for and wasn't done yet.
    asked: std::collections::VecDeque<crate::mcp::server::Call>,
    /// What to do with the picture of the window that was asked for, once it is there.
    looks: Vec<Box<dyn FnOnce(std::sync::Arc<egui::ColorImage>)>>,
    input_queue: std::collections::VecDeque<(egui::Modifiers, Vec<egui::Event>)>,
    withheld: Vec<egui::Event>,
    paste_key: crate::keymap::PasteKey,
    /// What to do once the input queue is empty.
    input_done: Vec<Box<dyn FnOnce()>>,
    path: Option<PathBuf>,
    /// What the project is called while it has no file: its host's name for it.
    name: Option<String>,
    /// The session the project in front is shared in.
    multiplayer: Option<Box<multiplayer::Multiplayer>>,
    /// The session being joined, until its project is there.
    joining: Option<crate::multiplayer::Line>,
    /// When the status message was last one of a session's.
    news_at: Option<std::time::Instant>,
    /// The plugins that aren't on this computer that were told of already.
    warned: std::collections::HashSet<String>,
    /// What the missing plugins were last looked for in.
    missing_for: Option<(usize, u64, u64, usize)>,
    saved: Project,
    pending: Option<FileAction>,
    file_error: Option<String>,
    allow_close: bool,
    title: String,
    title_bar: crate::ui::title_bar::TitleBar,
    /// The pattern note held for the drum machine editor's Play, as sent: its track, its note,
    /// and whether the song was playing.
    pattern_note: Option<(crate::model::Uid, u8, bool)>,
    /// The key held down on a device editor's keyboard, as sent: the track and the pitch.
    key_note: Option<(crate::model::Uid, u8)>,
    /// One slot per project tab, in order: the projects behind the front one, and `None` where
    /// the front one is (its state is in the fields above).
    parked: Vec<Option<Box<projects::Parked>>>,
    front: usize,
    reporter: report::Reporter,
    /// The plugin last put into a preset, until it has settled in it.
    settling: Option<presets::Settling>,
}

pub fn new_project() -> (Project, crate::session::Selection) {
    let mut project = Project::empty();
    project.add_track("Track 1");
    project.add_track("Track 2");
    let selection = crate::session::Selection { track: project.tracks.first().map(|t| t.id), ..Default::default() };
    (project, selection)
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, path: Option<PathBuf>) -> Self {
        crate::platform::opened(cc);
        crate::keymap::load();
        theme::load(&cc.egui_ctx);
        let waker: crate::plugin::Waker = {
            let ctx = cc.egui_ctx.clone();
            std::sync::Arc::new(move || ctx.request_repaint())
        };
        let (project, selection) = crate::demo::open();
        let audio = AudioEngine::new(waker.clone());
        let midi = crate::midi_input::MidiInputs::new(audio.live_sender(), waker.clone());
        let mut app = Self {
            links: Default::default(),
            history: History::start(&project, &selection, "Demo Project"),
            saved: project.clone(),
            project,
            session: Session { layouts: crate::ui::layout::Layouts::load(), tabbed_panels: crate::ui::layout::TabbedPanel::load(), ..Session::default() },
            arranger: Arranger::default(),
            editor: Editor::default(),
            audio,
            midi,
            recorder: None,
            audio_recorder: None,
            placed: Default::default(),
            seen_jumps: 0,
            heard: Default::default(),
            scanner: Scanner::start(waker.clone(), false),
            video: {
                let mut video = crate::media_cache::MediaCache::new(waker.clone());
                if let Some(render) = &cc.wgpu_render_state {
                    crate::ui::waveform::install(render);
                    crate::ui::wavetable::install(render);
                    crate::ui::spectrum::install(render);
                    crate::ui::spectrogram::install(render);
                    crate::ui::nebula::install(render);
                }
                video.screen = cc.wgpu_render_state.clone().map(crate::compositor::Screen::new);
                video
            },
            browser: Default::default(),
            nebula: crate::ui::nebula::Panel::new(crate::nebula::Nebula::new(waker.clone())),
            exports: Vec::new(),
            previewer: Default::default(),
            render: None,
            bounce: None,
            clip_samples: Vec::new(),
            render_pending: None,
            render_loading: None,
            landing: Vec::new(),
            clip_renders: Vec::new(),
            samplings: Vec::new(),
            waker: waker.clone(),
            server: None,
            asked: Default::default(),
            looks: Vec::new(),
            input_queue: Default::default(),
            withheld: Vec::new(),
            paste_key: Default::default(),
            input_done: Vec::new(),
            path: None,
            name: Some(crate::demo::NAME.into()),
            multiplayer: None,
            joining: None,
            news_at: None,
            warned: Default::default(),
            missing_for: None,
            pending: None,
            file_error: None,
            allow_close: false,
            pattern_note: None,
            key_note: None,
            title: String::new(),
            title_bar: crate::ui::title_bar::TitleBar::new(cc),
            parked: vec![None],
            front: 0,
            reporter: Default::default(),
            settling: None,
        };
        app.session.selection = selection;
        app.placed = app.project.placement();
        if let Some(path) = path {
            app.open_path(&path);
        }
        app
    }

    /// Whether closing it loses something: a project joined is its host's as long as that lasts.
    fn dirty(&self) -> bool {
        let kept = self.path.is_none() && self.multiplayer.as_ref().is_some_and(|m| m.is_kept());
        !kept && self.project != self.saved
    }

    fn replace_project(&mut self, project: Project, selection: crate::session::Selection, history: History, path: Option<PathBuf>) {
        if self.session.transport.playing {
            self.session.transport.pause();
        }
        self.session.transport.seek(0.0);
        self.multiplayer = None;
        self.take_seat();
        self.name = None;
        self.warned.clear();
        self.missing_for = None;
        self.history = history;
        self.saved = project.clone();
        self.project = project;
        self.placed = self.project.placement();
        self.seen_jumps = self.history.jumps();
        self.path = path;
        self.session.selection = selection;
        self.session.selection.prune(&self.project);
    }

    fn new_document(&mut self) {
        let (project, selection) = new_project();
        let history = History::start(&project, &selection, "New Project");
        self.replace_project(project, selection, history, None);
    }

    /// Opens the project at `path` in a tab of its own, or shows its tab if it is open already.
    fn open_path(&mut self, path: &Path) {
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if let Some(index) = self.tab_of(&path) {
            if let Err(e) = self.show_project(index) {
                self.file_error = Some(e);
            }
            return;
        }
        match file::load(&path) {
            Ok(loaded) => {
                if let Err(e) = self.make_room() {
                    self.file_error = Some(e);
                    return;
                }
                let history = match loaded.history {
                    Some(saved) => History::restore(saved, &loaded.project, &loaded.selection),
                    None => History::start(&loaded.project, &loaded.selection, "Open Project"),
                };
                self.replace_project(loaded.project, loaded.selection, history, Some(path));
                self.file_error = None;
            }
            Err(e) => self.file_error = Some(format!("Could not open project: {e}")),
        }
    }

    /// Makes a new project in a tab of its own.
    fn new_tab(&mut self) {
        match self.add_tab() {
            Ok(()) => self.new_document(),
            Err(e) => self.file_error = Some(e),
        }
    }

    fn save_to(&mut self, path: PathBuf) -> bool {
        self.settle_preset();
        let path = if path.extension().is_some_and(|e| e == file::EXTENSION) {
            path
        } else {
            path.with_extension(file::EXTENSION)
        };
        let project = self.audio.plugins.with_states(&self.project);
        match file::save(&project, &self.session.selection, Some(&self.history), &path) {
            Ok(()) => {
                crate::sandbox::keep(&path);
                // Not all of it is, where a plugin didn't say how it is set.
                if !self.audio.plugins.hangs() {
                    self.saved = self.project.clone();
                }
                self.path = Some(path);
                self.file_error = None;
                true
            }
            Err(e) => {
                self.file_error = Some(format!("Could not save project: {e}"));
                false
            }
        }
    }

    fn file_dialog(&self) -> rfd::FileDialog {
        let dialog = crate::platform::file_dialog().add_filter("mms project", &[file::EXTENSION]);
        match self.path.as_ref().and_then(|p| p.parent()) {
            Some(dir) => dialog.set_directory(dir),
            None => dialog,
        }
    }

    fn save(&mut self, choose: bool) -> bool {
        match (&self.path, choose) {
            (Some(path), false) => self.save_to(path.clone()),
            _ => {
                let name = format!("{}.{}", self.display_name(), file::EXTENSION);
                match self.file_dialog().set_file_name(name).save_file() {
                    Some(path) => self.save_to(path),
                    None => false,
                }
            }
        }
    }

    fn perform(&mut self, ctx: &egui::Context, action: FileAction) {
        match action {
            FileAction::New => self.new_tab(),
            FileAction::Open => {
                if let Some(path) = self.file_dialog().pick_file() {
                    crate::sandbox::keep(&path);
                    self.open_path(&path);
                }
            }
            FileAction::Save => {
                self.save(false);
            }
            FileAction::SaveAs => {
                self.save(true);
            }
            FileAction::Close => self.close_front(),
            // Asked about (or saved) the project in front: it goes, and Quit moves on to the next
            // with unsaved changes until there are none.
            FileAction::Quit if self.any_unfinished() => {
                self.close_front();
                self.request(ctx, FileAction::Quit);
            }
            FileAction::Quit => {
                self.allow_close = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    fn request(&mut self, ctx: &egui::Context, action: FileAction) {
        if action == FileAction::Quit {
            self.show_first_unfinished();
        }
        let discards = matches!(action, FileAction::Close | FileAction::Quit);
        if discards && (self.dirty() || !self.guests().is_empty()) {
            self.pending = Some(action);
        } else {
            self.perform(ctx, action);
        }
    }

    fn file_ui(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close && self.any_unfinished() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.request(ctx, FileAction::Quit);
        }
        if let Some(action) = self.session.file_request.take() {
            self.request(ctx, action);
        }
        if let Some(action) = self.pending {
            let (name, dirty, guests) = (self.display_name(), self.dirty(), self.guests().join(", "));
            let mut choice = None;
            egui::Modal::new(egui::Id::new("unsaved")).frame(modal_frame(ctx)).show(ctx, |ui| {
                ui.set_width(360.0);
                widgets::table(ui, |table| {
                    table.heading(if dirty { "Unsaved changes" } else { "Shared project" });
                    table.paragraph(if dirty { format!("Save changes to \"{name}\"?") } else { format!("Close \"{name}\"?") });
                    if dirty {
                        table.note("Your changes will be lost if you don't save them.");
                    }
                    if !guests.is_empty() {
                        table.note(format!("Closing it ends the session for those in it: {guests}."));
                    }
                    let answers: &[(&str, Option<bool>)] = match dirty {
                        true => &[("Save", Some(true)), ("Don't Save", Some(false)), ("Cancel", None)],
                        false => &[("Close", Some(false)), ("Cancel", None)],
                    };
                    if let Some(picked) = table.buttons(&answers.iter().map(|a| a.0).collect::<Vec<_>>()) {
                        choice = answers[picked].1;
                        if choice.is_none() {
                            self.pending = None;
                        }
                    }
                });
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    choice = Some(dirty);
                }
                if ui.input(|i| i.key_pressed(Key::Escape)) {
                    self.pending = None;
                }
            });
            if let Some(save) = choice {
                self.pending = None;
                if !save || self.save(false) {
                    self.perform(ctx, action);
                }
            }
        }
        if let Some(error) = self.session.plugin_error.take() {
            self.file_error = Some(error);
        }
        if let Some(error) = self.file_error.clone() {
            egui::Modal::new(egui::Id::new("file_error")).frame(modal_frame(ctx)).show(ctx, |ui| {
                ui.set_width(380.0);
                widgets::table(ui, |table| {
                    table.heading("Error");
                    table.warning(error);
                    if table.buttons(&["OK"]).is_some() {
                        self.file_error = None;
                    }
                });
                if ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Escape)) {
                    self.file_error = None;
                }
            });
        }
        let title = format!("{}{} — mms", self.display_name(), if self.dirty() { " •" } else { "" });
        if title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    fn display_name(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|n| n.to_string_lossy().into_owned())
            .or_else(|| self.name.clone())
            .unwrap_or("Untitled".into())
    }

    pub(crate) fn render_spec(&self, path: PathBuf) -> Result<crate::render::Spec, String> {
        let s = &self.project.settings;
        let format = crate::render::Format::from_path(&path)
            .or_else(|| crate::render::Format::from_key(&s.render_format))
            .ok_or("unknown render format")?;
        let path = if crate::render::Format::from_path(&path).is_some() { path } else { path.with_extension(format.ext()) };
        let (start, end) = if s.render_loop { self.project.loop_range } else { (0.0, self.project.end_beat()) };
        if end <= start {
            return Err("Nothing to render: the song is empty".into());
        }
        let height = s.render_height.clamp(144, 4320) & !1;
        Ok(crate::render::Spec {
            clip: None,
            path,
            format,
            start,
            end,
            tail: s.render_tail.clamp(0.0, 30.0) as f64,
            width: ((height as f64 * 16.0 / 9.0).round() as u32) & !1,
            height,
            fps: s.render_fps.clamp(1, 120),
            crf: crate::config::settings().video_quality.clamp(0, 51),
            sound: None,
        })
    }

    pub(crate) fn begin_render(&mut self, path: PathBuf) -> Result<PathBuf, String> {
        if self.render.is_some() || self.render_pending.is_some() {
            return Err("A render is already running".into());
        }
        let spec = self.render_spec(path)?;
        let target = spec.path.clone();
        self.render_pending = Some(spec);
        Ok(target)
    }

    /// Duplicates tracks with their live plugin state, selects the copies and returns them.
    pub fn duplicate_tracks(&mut self, ids: &[crate::model::Uid]) -> Vec<crate::model::Uid> {
        let synced = self.audio.plugins.with_states(&self.project);
        for (track, live) in self.project.tracks.iter_mut().zip(&synced.tracks) {
            for (device, live) in track.devices.iter_mut().zip(&live.devices) {
                if let (Some(plugin), Some(state)) = (&mut device.plugin, live.plugin.as_ref().map(|p| p.state.clone())) {
                    plugin.state = state;
                }
            }
        }
        let made = self.project.duplicate_tracks(ids);
        if let Some(first) = made.first() {
            self.session.selection.track = Some(*first);
            self.session.selection.tracks = made.iter().copied().collect();
            self.session.selection.clips.clear();
            self.session.action_label = Some(if made.len() == 1 { "Duplicate Track" } else { "Duplicate Tracks" }.into());
        }
        made
    }

    /// The stretch of the song a note effect's notes are asked for over: `range`, or the time selected,
    /// the song's loop while it is on, or the four bars at the playhead.
    pub fn notes_range(&self, range: Option<(f64, f64)>) -> (f64, f64) {
        let selected = self.session.selection.time.map(|t| (t.start, t.end));
        let round = self.session.transport.looping.then_some(self.project.loop_range);
        range.or(selected).or(round).filter(|(start, end)| end > start).unwrap_or_else(|| {
            let bars = self.project.bars();
            let (_, start, _) = bars.bar_at(self.session.transport.playhead.max(0.0));
            (start, (0..4).fold(start, |at, _| bars.bar_end(at)))
        })
    }

    /// Writes what a note effect plays into a clip on its track, and turns it off, over the
    /// `notes_range` of `range`. Selects the clip and returns it.
    pub fn write_notes(&mut self, device: crate::model::Uid, range: Option<(f64, f64)>) -> Result<crate::model::Uid, String> {
        let (start, end) = self.notes_range(range);
        let clip = crate::bounce::note_clip(&mut self.project, device, start, end)?;
        self.session.selection.clips = [clip].into();
        self.session.action_label = Some("Notes to Clip".into());
        Ok(clip)
    }

    fn run_bounce(&mut self, ctx: &egui::Context) {
        let now = std::time::Instant::now;
        if let Some(join) = self.session.join_request.take() {
            match join.pieces(&self.project) {
                _ if self.bounce.is_some() => self.session.status = Some(("Wait for the bounce to finish first".into(), now())),
                Ok((pending, pieces)) => {
                    self.session.status = Some(("Joining…".into(), now()));
                    self.bounce = Some((crate::bounce::Job::new(pieces), Bounced::Join(pending)));
                }
                Err(e) => self.session.status = Some((format!("Can't join: {e}"), now())),
            }
        }
        if let Some(bounce) = self.session.bounce_request.take() {
            let targets = crate::bounce::targets(&self.project, &self.session.selection, bounce);
            match crate::bounce::pieces(&self.project, &targets, bounce) {
                _ if self.bounce.is_some() => self.session.status = Some(("Wait for the bounce to finish first".into(), now())),
                Ok(pieces) => {
                    self.session.status = Some((format!("Bouncing {}…", crate::bounce::counted(targets.len())), now()));
                    self.bounce = Some((crate::bounce::Job::new(pieces), Bounced::Clips(bounce, targets)));
                }
                Err(e) => self.session.status = Some((e, now())),
            }
        }
        let Some((job, _)) = &mut self.bounce else { return };
        let Some(result) = job.poll(&mut self.audio.plugins, &mut self.video, &self.waker) else {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return;
        };
        let Some((_, what)) = self.bounce.take() else { return };
        match (result, what) {
            (Ok(files), Bounced::Join(pending)) => {
                let open = self.session.selection.editor_clip.is_some_and(|c| pending.joins(&self.project, c));
                match pending.finish(&mut self.project, &files) {
                    Ok(made) => {
                        let selection = &mut self.session.selection;
                        // One of the clips joined open on its own: the one made of it is.
                        if open {
                            selection.editor_clip = made.first().copied();
                        }
                        selection.clips = made.into_iter().filter(|id| self.project.slot_of(*id).is_none()).collect();
                        selection.prune(&self.project);
                        self.session.slices = None;
                        self.session.action_label = Some("Join Slices".into());
                        self.session.status = Some(("Joined into a new file".into(), now()));
                        ctx.request_repaint();
                    }
                    Err(e) => self.session.status = Some((format!("Can't join: {e}"), now())),
                }
            }
            (Ok(files), Bounced::Clips(bounce, targets)) => {
                let count = targets.len();
                let (made, said) = match bounce {
                    Bounce::PreFx => {
                        let done: Vec<_> = targets.into_iter().zip(files.into_iter().map(|f| f.path)).collect();
                        (crate::bounce::apply(&mut self.project, &done), Vec::new())
                    }
                    Bounce::PostFx => crate::bounce::apply_after(&mut self.project, &targets, &files),
                };
                self.session.selection.time = None;
                self.session.selection.clips = made.iter().copied().collect();
                self.session.selection.prune(&self.project);
                self.session.action_label = Some(bounce.label().into());
                let said = std::iter::once(format!("Bounced {}", crate::bounce::counted(count))).chain(said).collect::<Vec<_>>();
                self.session.status = Some((said.join("; "), now()));
            }
            (Err(e), Bounced::Clips(..)) => self.session.status = Some((format!("Bounce failed: {e}"), now())),
            (Err(e), Bounced::Join(_)) => self.session.status = Some((format!("Can't join: {e}"), now())),
        }
    }

    /// Clips on their way to where they were dropped as samples.
    fn run_clip_samples(&mut self, ctx: &egui::Context) {
        use crate::ui::clip_drop;
        let mut said = clip_drop::untaken(ctx).then(|| "Where the clip was dropped has gone: drop it again".to_string());
        let mut asked: Vec<(ToSample, Vec<crate::model::Uid>)> = clip_drop::asked(ctx).into_iter().map(|(to, clips)| (ToSample::Dropped(to), clips)).collect();
        asked.extend(std::mem::take(&mut self.session.sample_requests).into_iter().map(|clip| (ToSample::Told, vec![clip])));
        for (to, clips) in asked {
            let started: Result<Vec<_>, _> = clips.into_iter().map(|clip| crate::clip_sample::Sample::start(&self.project, clip, &mut self.video)).collect();
            match started {
                Ok(samples) => self.clip_samples.push(ClipSamples { to, waiting: samples.into(), files: Vec::new() }),
                Err(e) => said = Some(format!("Can't take the clip as a sample: {e}")),
            }
        }
        self.clip_samples.retain_mut(|making| {
            while let Some(sample) = making.waiting.front_mut() {
                match sample.poll(&mut self.audio.plugins, &mut self.video, &self.waker) {
                    None => {
                        ctx.request_repaint_after(std::time::Duration::from_millis(100));
                        return true;
                    }
                    Some(Ok(file)) => {
                        making.files.push(file);
                        making.waiting.pop_front();
                    }
                    Some(Err(e)) => {
                        said = Some(format!("Can't take the clip as a sample: {e}"));
                        return false;
                    }
                }
            }
            let files = std::mem::take(&mut making.files);
            match making.to {
                ToSample::Dropped(area) => clip_drop::give(ctx, area, files),
                ToSample::Told => said = files.first().map(|f| format!("Sample made: {}", f.display())),
            }
            false
        });
        if let Some(said) = said {
            self.session.status = Some((said, std::time::Instant::now()));
        }
    }

    /// Files on their way into Samplers.
    fn run_samplings(&mut self, ctx: &egui::Context) {
        for asked in std::mem::take(&mut self.session.sampler_asked) {
            asked.paths.iter().for_each(|path| crate::sandbox::keep(path));
            self.samplings.push(crate::sampling::start(asked, self.waker.clone()));
        }
        // One a frame, so each is a step of its own.
        let done = self.samplings.iter().enumerate().find_map(|(i, loading)| Some((i, loading.poll()?)));
        if let Some((i, found)) = done {
            let asked = self.samplings.remove(i).asked;
            let device = self.project.tracks.iter_mut().flat_map(|t| &mut t.devices).find(|d| d.id == asked.device);
            let said = match (found, device) {
                (Ok(found), Some(device)) => {
                    let (label, said) = crate::sampling::put(device, &asked, found);
                    self.session.action_label = Some(label);
                    // It becomes a step in the next frame.
                    ctx.request_repaint();
                    said
                }
                (Err(e), _) => e,
                _ => String::new(),
            };
            if !said.is_empty() {
                self.session.status = Some((said, std::time::Instant::now()));
            }
        }
        self.session.sampler_loading = self.samplings.iter().map(|loading| loading.asked.clone()).collect();
    }

    fn run_render(&mut self, ctx: &egui::Context) {
        if let Some(path) = self.session.render_request.take()
            && let Err(e) = self.begin_render(path)
        {
            self.session.status = Some((format!("Render failed: {e}"), std::time::Instant::now()));
        }
        if std::mem::take(&mut self.session.render_cancel) {
            if let Some(job) = &self.render {
                job.cancel();
            }
            self.render_loading = None;
            if self.render_pending.take().is_some() {
                self.session.status = Some(("Render cancelled".into(), std::time::Instant::now()));
            }
        }
        if self.render_pending.is_some() {
            let waiting = crate::render::decoding(&self.project, &mut self.video);
            if waiting > 0 {
                self.session.render_status = Some((0.0, format!("Decoding {waiting} media file{}", if waiting == 1 { "" } else { "s" })));
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
                return;
            }
            // As it is now, whatever is changed while its plugins load.
            let (project, apart) = self.render_loading.take().unwrap_or_else(|| (self.project.clone(), self.audio.plugins.apart(&self.project, crate::render::SAMPLE_RATE)));
            let left = apart.left();
            if left > 0 {
                self.session.render_status = Some((0.0, format!("Loading {left} plugin{}", if left == 1 { "" } else { "s" })));
                self.render_loading = Some((project, apart));
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
                return;
            }
            let spec = self.render_pending.take().unwrap();
            match crate::render::start(spec, &project, apart, &mut self.audio.plugins, &mut self.video, self.waker.clone()) {
                Ok(job) => self.render = Some(job),
                Err(e) => self.session.status = Some((format!("Render failed: {e}"), std::time::Instant::now())),
            }
        }
        let Some(job) = &mut self.render else {
            self.session.render_status = None;
            return;
        };
        match job.poll() {
            None => {
                self.session.render_status = Some((job.progress(), job.stage()));
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            Some(result) => {
                let message = match result {
                    Ok(path) => {
                        if let Some(dir) = path.parent() {
                            self.browser.refresh(Some(dir));
                        }
                        format!("Rendered {}", path.display())
                    }
                    Err(e) => format!("Render failed: {e}"),
                };
                self.session.status = Some((message, std::time::Instant::now()));
                self.session.render_status = None;
                self.render = None;
            }
        }
    }

    fn run_exports(&mut self) {
        for (ids, dir) in std::mem::take(&mut self.session.export_requests) {
            for id in ids {
                // An animation clip has no file of its own: it renders, keeping what it leaves see-through.
                if let Some(clip) = self.project.clip(id).filter(|c| c.kind() == crate::model::ClipKind::Animation) {
                    let spec = crate::render::Spec {
                        clip: Some(id),
                        path: crate::export::unique_path(&dir, &clip.name, "mov"),
                        format: crate::render::Format::Mov,
                        start: clip.start,
                        end: clip.end(),
                        tail: 0.0,
                        width: 1920,
                        height: 1080,
                        fps: self.project.settings.render_fps.clamp(1, 120),
                        crf: crate::config::settings().video_quality,
                        sound: None,
                    };
                    self.session.status = Some((format!("Rendering {}…", clip.name), std::time::Instant::now()));
                    self.clip_renders.push(crate::render::ClipRender { pending: Some((spec, crate::render::clip_project(&self.project, id))), apart: None, job: None, dir: dir.clone() });
                    continue;
                }
                if crate::render::clip_has_effects(&self.project, id)
                    && let Some(clip) = self.project.clip(id)
                {
                    let path = crate::export::unique_path(&dir, &clip.name, "mp4");
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    self.session.status = Some((format!("Rendering {name} with effects…"), std::time::Instant::now()));
                    self.clip_renders.push(crate::render::ClipRender::film(crate::render::clip_project(&self.project, id), clip, path, &mut self.video));
                    continue;
                }
                match crate::export::export_clip(&self.project, id, &dir) {
                    Ok(crate::export::Export::Done(path)) => {
                        self.browser.refresh(Some(&dir));
                        self.browser.expand(&dir);
                        self.session.status = Some((format!("Exported {}", path.display()), std::time::Instant::now()));
                    }
                    Ok(crate::export::Export::Pending(job)) => {
                        self.session.status = Some((format!("Exporting {}…", job.name), std::time::Instant::now()));
                        self.exports.push(job);
                    }
                    Err(e) => self.session.status = Some((format!("Export failed: {e}"), std::time::Instant::now())),
                }
            }
        }
        let mut renders = std::mem::take(&mut self.clip_renders);
        renders.retain_mut(|render| {
            match render.poll(&mut self.audio.plugins, &mut self.video, &self.waker) {
                None => true,
                Some(result) => {
                    self.browser.refresh(Some(&render.dir));
                    self.browser.expand(&render.dir);
                    self.session.status = Some((
                        match result {
                            Ok(path) => format!("Exported {}", path.display()),
                            Err(e) => format!("Export failed: {e}"),
                        },
                        std::time::Instant::now(),
                    ));
                    false
                }
            }
        });
        self.clip_renders = renders;
        let mut finished = Vec::new();
        self.exports.retain(|job| match job.poll() {
            Some(result) => {
                finished.push((job.dir.clone(), result));
                false
            }
            None => true,
        });
        for (dir, result) in finished {
            self.browser.refresh(Some(&dir));
            self.browser.expand(&dir);
            self.session.status = Some((
                match result {
                    Ok(path) => format!("Exported {}", path.display()),
                    Err(e) => format!("Export failed: {e}"),
                },
                std::time::Instant::now(),
            ));
        }
    }

    /// Stretches imported clips to the song's tempo once their own is found.
    fn auto_stretch(&mut self) {
        let pending = std::mem::take(&mut self.session.auto_stretch);
        for id in pending {
            let path = match self.project.clip(id).map(|c| &c.content) {
                Some(crate::model::ClipContent::Audio(m) | crate::model::ClipContent::Video(m)) if m.markers.is_empty() && m.tempo.is_none() => m.path.clone(),
                _ => None,
            };
            let Some(path) = path else { continue };
            let Some(grid) = self.video.beat_grid(&path) else {
                self.session.auto_stretch.push(id);
                continue;
            };
            let Some(found) = crate::model::tempo_of(grid.map(|g| g.bpm), crate::model::named_tempo(&path)) else {
                self.session.status = Some(("No tempo found to stretch to".into(), std::time::Instant::now()));
                continue;
            };
            let duration = self.video.audio(&path).map_or(0.0, |b| b.duration());
            let song = self.project.tempo;
            let tempo = crate::model::fit_tempo(found, duration, song);
            let Some(clip) = self.project.clip_mut(id) else { continue };
            clip.retime(crate::model::seconds_per_beat(song), |m, _| {
                m.tempo = Some(tempo);
                if m.stretch == crate::model::StretchMode::Off {
                    m.stretch = crate::model::StretchMode::Tonal;
                }
            });
            let shown = crate::model::format_tempo(tempo);
            self.session.action_label = Some(format!("Stretch ({shown} BPM)"));
            self.session.status = Some((format!("Stretched {} from {shown} BPM", clip.name), std::time::Instant::now()));
        }
    }

    /// Has mms's window go on as the one in front while a plugin's editor in it has the keyboard, which to the
    /// system isn't its own: the keys that play notes play on, those held down too.
    #[cfg(editors_inside)]
    fn keep_focus(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        self.audio.plugins.keep_keys(self.session.keys.on);
        #[cfg(windows)]
        Self::keep_focused(input, self.session.keys.on, crate::platform::guest_has_keyboard());
        #[cfg(target_os = "linux")]
        {
            Self::keep_focused(input, self.session.keys.on, self.audio.plugins.guest_has_keyboard());
            if let Some((modifiers, typed)) = self.audio.plugins.typed()
                && !typed.is_empty()
            {
                input.modifiers = modifiers;
                input.events.extend(typed);
            }
            if ctx.input(|i| i.pointer.any_down()) {
                input.events.retain(|e| !matches!(e, egui::Event::PointerGone));
            }
        }
        // The pointer is mms's only where a plugin isn't what one sees, or while it drags something of mms's.
        #[cfg(target_os = "macos")]
        if !ctx.input(|i| i.pointer.any_down()) {
            let scale = ctx.pixels_per_point();
            let plugin_at = |at: egui::Pos2| self.audio.plugins.editor_at(at.x * scale, at.y * scale);
            // One has come to where it was.
            if ctx.input(|i| i.pointer.latest_pos()).is_some_and(plugin_at) {
                input.events.insert(0, egui::Event::PointerGone);
            }
            for event in &mut input.events {
                match event {
                    egui::Event::PointerMoved(at) if plugin_at(*at) => *event = egui::Event::PointerGone,
                    egui::Event::PointerButton { pressed: true, .. } => break,
                    _ => {}
                }
            }
        }
        #[cfg(windows)]
        let _ = ctx;
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn keep_focused(input: &mut egui::RawInput, keys: bool, guest: bool) {
        if !guest {
            return;
        }
        input.focused = true;
        // As it goes the keys count as let go of, which they aren't: the plugins' thread hands them on.
        if input.events.iter().any(|e| matches!(e, egui::Event::WindowFocused(false))) {
            input.events.retain(|e| !matches!(e, egui::Event::WindowFocused(_)) && !(keys && matches!(e, egui::Event::Key { pressed: false, .. })));
        }
    }

    fn sync_plugins(&mut self, ctx: &egui::Context) {
        if self.session.rescan_plugins {
            self.session.rescan_plugins = false;
            self.scanner = Scanner::start(
                {
                    let ctx = ctx.clone();
                    std::sync::Arc::new(move || ctx.request_repaint())
                },
                true,
            );
        }
        if self.scanner.poll() {
            self.session.plugin_list = self.scanner.plugins.clone();
            crate::plugin::set_known(self.scanner.plugins.clone());
            self.audio.resync();
        }
        self.session.scanning_plugins = self.scanner.scanning();
        self.session.plugin_error = self.audio.plugins.take_failed().pop().or(self.session.plugin_error.take());
        let (events, wait) = self.audio.plugins.idle();
        for (device_id, event) in events {
            let Some(device) = self
                .project
                .tracks
                .iter_mut()
                .chain(std::iter::once(&mut self.project.master))
                .flat_map(|t| t.devices.iter_mut())
                .find(|d| d.id == device_id)
            else {
                continue;
            };
            match event {
                PluginEvent::Value { id, plain } => {
                    if let Some(param) = device.params.iter_mut().find(|p| p.id == id) {
                        let value = param.normalize(plain as f32);
                        if (value - param.value).abs() > 1e-5 {
                            param.value = value;
                        }
                    }
                }
                PluginEvent::Restart => {}
                // Which one it says it went to isn't always among those it offers.
                PluginEvent::Preset(Some(origin)) => {
                    let all = crate::presets::listed(&crate::presets::Owner::of(device));
                    if let Some(preset) = all.iter().find(|p| p.origin.as_ref().is_some_and(|o| o.is(&origin))) {
                        device.preset = Some(preset.name.clone());
                    }
                }
                PluginEvent::Preset(None) => device.preset = None,
                PluginEvent::Rescan => {
                    if let Some(infos) = self.audio.plugins.rescan_params(device_id) {
                        crate::plugin::follow(device, &infos);
                    }
                }
            }
        }
        if let Some(wait) = wait {
            ctx.request_repaint_after(wait);
        }
    }

    /// Live MIDI goes to the track of the device editor last opened or clicked while one is open,
    /// and otherwise to the selected track.
    fn midi_target(&mut self) -> Option<crate::model::Uid> {
        // Not those on the master, which takes no notes.
        let master = |id: &crate::model::Uid| self.project.master.devices.iter().any(|d| d.id == *id);
        let mut open: Vec<crate::model::Uid> = self.session.synth_editors.iter().copied().filter(|id| !master(id)).collect();
        for track in &self.project.tracks {
            open.extend(track.devices.iter().filter(|d| d.plugin.is_some() && self.audio.plugins.editor_open(d.id)).map(|d| d.id));
        }
        if let Some(new) = open.iter().find(|id| !self.session.editors_seen.contains(id)) {
            self.session.editor_focus = Some(*new);
        }
        self.session.editors_seen = open.iter().copied().collect();
        let device = self.session.editor_focus.filter(|f| open.contains(f)).or_else(|| open.first().copied());
        self.session.midi_device = device;
        device.and_then(|d| self.project.tracks.iter().find(|t| t.devices.iter().any(|x| x.id == d)).map(|t| t.id)).or(self.session.selection.track)
    }

    /// Plays the pattern Play is on in a drum machine's editor as a key held down plays it: a live
    /// note on its track, through the track's devices. It stops with the song, when the editor
    /// closes or when live notes go to another track, and starts again from its first step when
    /// the song starts, as the machine does.
    fn sync_pattern_play(&mut self, target: Option<crate::model::Uid>) {
        let song_stopped = self.pattern_note.is_some_and(|(_, _, playing)| playing) && !self.session.transport.playing;
        let wanted = self.session.pattern_play.filter(|_| !song_stopped).and_then(|(device, pattern)| {
            if !self.session.synth_editors.contains(&device) {
                return None;
            }
            let track = self.project.tracks.iter().find(|t| t.devices.iter().any(|d| d.id == device))?;
            let note = track.devices.iter().find(|d| d.id == device)?.kit.as_ref()?.patterns.get(pattern)?.note;
            (target == Some(track.id)).then_some((track.id, note, self.session.transport.playing))
        });
        if wanted.is_none() {
            self.session.pattern_play = None;
        }
        if wanted == self.pattern_note {
            return;
        }
        let live = self.audio.live_sender();
        match (self.pattern_note, wanted) {
            // The same note, the song started: the machine starts the pattern again itself.
            (Some((t, a, _)), Some((u, b, _))) if t == u && a == b => {}
            (sent, _) => {
                if let Some((_, pitch, _)) = sent {
                    live.send(crate::audio::LiveEvent::Note { channel: 0, pitch, velocity: 0.0 });
                }
                if let Some((_, pitch, _)) = wanted {
                    live.send(crate::audio::LiveEvent::Note { channel: 0, pitch, velocity: 1.0 });
                }
            }
        }
        self.session.pattern_play_since = wanted.map(|_| std::time::Instant::now());
        self.pattern_note = wanted;
    }

    /// The pattern that plays along when the song starts: the one shown in the editor of the drum
    /// machine live MIDI plays, if it is one.
    fn pattern_in_focus(&self, ctx: &egui::Context) -> Option<(crate::model::Uid, usize)> {
        let device = self.session.midi_device?;
        let kit = self.project.tracks.iter().flat_map(|t| &t.devices).find(|d| d.id == device)?.kit.as_ref()?;
        let last = kit.patterns.len().checked_sub(1)?;
        Some((device, crate::ui::drum_machine_editor::chosen_pattern(ctx, device).min(last)))
    }

    /// Sends live notes where they go now, and the pattern played from its editor with them. While a
    /// note is played on a piano roll, that is its track, whichever device's editor is open.
    fn sync_live(&mut self) {
        let target = self.midi_target();
        let target = match self.session.key_play {
            Some((Keyboard::Track(track), ..)) => Some(track),
            _ => target,
        };
        self.audio.set_live_target(target);
        self.sync_pattern_play(target);
        self.sync_key_play(target);
    }

    /// Plays the key the mouse holds down in a device's editor or on a piano roll, or the note it
    /// draws or drags there, as a live note on its track, through the track's devices.
    fn sync_key_play(&mut self, target: Option<crate::model::Uid>) {
        let wanted = self.session.key_play.and_then(|(on, pitch, velocity)| {
            let track = match on {
                Keyboard::Device(device) => {
                    let open = self.session.synth_editors.contains(&device);
                    self.project.tracks.iter().find(|t| open && t.devices.iter().any(|d| d.id == device))?.id
                }
                Keyboard::Track(track) => self.project.track(track)?.id,
            };
            (target == Some(track)).then_some((track, pitch, velocity))
        });
        let key = wanted.map(|(track, pitch, _)| (track, pitch));
        if key == self.key_note {
            return;
        }
        let live = self.audio.live_sender();
        // Where live notes went to another track, theirs ended with that.
        if let Some((track, pitch)) = self.key_note
            && target == Some(track)
        {
            live.send(crate::audio::LiveEvent::Note { channel: 0, pitch, velocity: 0.0 });
        }
        if let Some((_, pitch, velocity)) = wanted {
            live.send(crate::audio::LiveEvent::Note { channel: 0, pitch, velocity });
        }
        self.key_note = key;
    }

    fn sync_recording(&mut self) {
        self.midi.poll();
        let activity = self.midi.activity();
        if activity != self.session.midi_activity.0 {
            self.session.midi_activity = (activity, Some(std::time::Instant::now()));
        }
        self.sync_live();
        let played = self.audio.take_played();
        let transport = &mut self.session.transport;
        transport.counting = self.audio.counting_in();
        let request = std::mem::take(&mut transport.record_request);
        let stopped = !transport.playing;
        let recording_audio = self.audio_recorder.as_ref().is_some_and(|r| !r.stopping);
        self.sync_audio_recording(request || stopped);
        if let Some((rec, _)) = &mut self.recorder {
            rec.feed(&played, self.audio.lap());
            if request || stopped || self.project.track(rec.track).is_none() || self.project.clip(rec.clip).is_none() {
                let (rec, before) = self.recorder.take().unwrap();
                let quantize = match (self.project.settings.input_quantize, self.session.snap()) {
                    (true, crate::session::Snap::Grid(g)) => Some(g),
                    _ => None,
                };
                let playhead = self.session.transport.playhead;
                match rec.finish(&mut self.project, playhead, quantize) {
                    Some(label) => self.session.action_label = Some(label),
                    None => self.session.selection = before,
                }
                self.session.transport.recording = false;
                self.session.transport.recording_clip = None;
                self.audio.silent = None;
                self.session.selection.prune(&self.project);
            } else {
                rec.update(&mut self.project, self.session.transport.playhead);
            }
            return;
        }
        // Recording only what comes in, or what the Clip Launcher plays: it ends as the song stops
        // or Record is pressed again.
        if recording_audio || self.audio_recorder.is_some() {
            return;
        }
        if self.session.transport.recording {
            if request || stopped {
                self.session.transport.recording = false;
            }
            return;
        }
        if !request {
            return;
        }
        let was_playing = self.session.transport.playing;
        let playhead = self.session.transport.playhead;
        // Every armed track with an input records what comes in.
        let armed = crate::audio_recorder::armed(&self.project);
        if !armed.is_empty() {
            match self.audio.recording_progress() {
                Some(progress) => {
                    let (looping, comping) = (self.session.transport.looping, self.project.settings.comping);
                    match crate::audio_recorder::AudioRecorder::start(&mut self.project, &armed, playhead, looping, comping, progress, &mut self.video.captures) {
                        Ok((rec, specs)) => {
                            if let Some(problem) = rec.problems.first() {
                                self.session.status = Some((problem.clone(), std::time::Instant::now()));
                            }
                            self.audio.begin_recording(specs);
                            self.audio_recorder = Some(rec);
                            self.session.transport.recording = true;
                        }
                        Err(e) => self.session.status = Some((e, std::time::Instant::now())),
                    }
                }
                None => self.session.status = Some(("Audio is off: nothing to record from".into(), std::time::Instant::now())),
            }
        }
        // Notes go into the selected track, unless it records what comes in.
        let selected = self.session.selection.track.filter(|t| !armed.contains(t) && self.project.track(*t).is_some_and(|t| t.takes_clips()) && self.project.track_index(*t).is_some());
        match selected {
            Some(track) => {
                let options = crate::recorder::Options { playhead, looping: self.session.transport.looping, comping: self.project.settings.comping, lap_base: self.audio.lap() };
                let before = self.session.selection.clone();
                if let Some(rec) = crate::recorder::Recorder::start(&mut self.project, track, options) {
                    self.audio.silent = Some((rec.clip, std::sync::Arc::new(rec.kept_notes())));
                    self.project.settle(&[rec.clip]);
                    self.session.selection.select_clip(rec.clip, false);
                    self.session.open_clip(&self.project, rec.clip, None);
                    self.session.transport.recording = true;
                    self.session.transport.recording_clip = Some(rec.clip);
                    self.recorder = Some((rec, before));
                }
            }
            // With no track to record notes into, what the launcher plays is recorded.
            None if self.audio_recorder.is_none() && !self.project.slots.is_empty() => self.session.transport.recording = true,
            None if self.audio_recorder.is_none() => {
                self.session.status = Some(("Select a track (not a group or a return) or arm one with an input to record into".into(), std::time::Instant::now()));
                return;
            }
            None => {}
        }
        if self.session.transport.recording && !was_playing {
            let count_in = self.project.settings.count_in as f64 * self.project.bars().beats_per_bar(self.session.transport.playhead);
            self.session.transport.play_with(count_in);
        }
    }

    /// Keeps what comes in laid into the clips recorded into, ends recording when `stop` (Record
    /// pressed again, the song stopped), and once the files are closed puts it in the history.
    fn sync_audio_recording(&mut self, stop: bool) {
        let Some(rec) = &mut self.audio_recorder else { return };
        let gone = rec.tracks().iter().any(|t| self.project.track(*t).is_none());
        if !rec.stopping && (stop || gone || !self.audio.is_running()) {
            self.audio.end_recording();
            rec.stopping = true;
            if self.recorder.is_none() {
                self.session.transport.recording = false;
            }
        }
        rec.update(&mut self.project, &mut self.video, self.audio.heard());
        if !rec.done() && self.audio.is_running() {
            return;
        }
        let rec = self.audio_recorder.take().unwrap();
        let clips = rec.clips();
        match rec.finish(&mut self.project, &mut self.video) {
            Ok(label) => {
                self.session.action_label = Some(if self.session.action_label.is_some() { "Record".into() } else { label });
                self.session.selection.clips = clips.into_iter().filter(|c| self.project.clip(*c).is_some()).collect();
            }
            Err(e) => self.session.status = Some((e, std::time::Instant::now())),
        }
        self.session.selection.prune(&self.project);
    }

    /// Brings the Clip Launcher up to where the song is, and once a recording ends writes what its
    /// slots played meanwhile into the timeline, in the same step of the history as what else was
    /// recorded.
    fn sync_launcher(&mut self) {
        self.session.launch.advance(&self.project, &mut self.session.transport);
        if self.session.transport.recording || self.session.launch.taken.is_empty() {
            return;
        }
        let taken = std::mem::take(&mut self.session.launch.taken);
        let ids = crate::launch::write(&mut self.project, taken);
        if !ids.is_empty() && self.session.action_label.is_none() {
            self.session.action_label = Some("Record Clip Launcher".into());
        }
    }

    /// Gives the engine what is to be heard: what the launcher plays, laid out over the project (in
    /// `heard`, for the picture too). While recording, the clips recorded into play as they were: the
    /// project with those is given back.
    fn sync_heard(&mut self) -> Option<Project> {
        let transport = &self.session.transport;
        let heard = self.heard.update(&self.project, &self.session.launch, transport).unwrap_or(&self.project);
        let before_recording = self.audio_recorder.as_ref().map(|rec| rec.engine_view(heard));
        self.audio.sync(before_recording.as_ref().unwrap_or(heard), transport.looping, &mut self.video);
        before_recording
    }

    fn sync_audio(&mut self, ctx: &egui::Context) {
        let mut commands = std::mem::take(&mut self.session.transport.commands);
        // What plays the song has only just been opened: it starts where the song is by now.
        if self.audio.take_arrived() {
            let transport = &self.session.transport;
            commands = vec![TransportCommand::Seek(transport.playhead)];
            commands.extend(transport.playing.then_some(TransportCommand::Play(0.0)));
        }
        if commands.contains(&TransportCommand::Pause) {
            // Before the song stops, or the pattern's first step would sound once more.
            self.sync_live();
        }
        let mut started = false;
        for command in commands {
            match command {
                TransportCommand::Play(count_in) => {
                    // What it is to play first, or what was there would be heard until that came: the
                    // timeline, where the launcher started it.
                    self.sync_heard();
                    self.audio.play(count_in);
                    started = true;
                }
                TransportCommand::Pause => {
                    self.audio.pause();
                    started = false;
                }
                TransportCommand::Seek(beat) => self.audio.seek(beat),
            }
        }
        // Right after the song starts, so both start on the same sample. Not into a recording.
        if started && !self.session.transport.recording {
            self.session.pattern_play = self.session.pattern_play.or_else(|| self.pattern_in_focus(ctx));
            self.sync_live();
        }
        // What follows a sound goes where the one now heard has it, for the picture, the plugins and
        // the panels; one played while the song is stopped moves it too.
        if self.video.heard.update(&self.project, &mut self.audio, self.session.transport.playing) {
            ctx.request_repaint();
        }
        self.project.hear(self.video.heard.followed());
        self.heard.hear(self.video.heard.followed());
        self.video.poll_audio();
        let before_recording = self.sync_heard();
        let heard = before_recording.as_ref().or(self.heard.get()).unwrap_or(&self.project);
        let transport = &mut self.session.transport;
        if !transport.playing || !self.audio.is_running() {
            let mut listening = std::mem::take(&mut self.video.heard);
            listening.stand(heard, transport.playhead, self.audio.running_rate().unwrap_or(48000.0), &self.audio.silent, &mut self.video);
            self.video.heard = listening;
        }
        self.video.ofx.retain(&self.project);
        self.video.ofx.schedule(heard, transport.playhead);
        // Where the launcher plays, the timeline's automation doesn't move the plugins either.
        self.audio.plugins.push_params(heard, transport.playhead);
        if self.audio.is_running() {
            if transport.playing
                && let Some(beat) = self.audio.playhead()
            {
                transport.playhead = beat;
            }
        } else {
            transport.tick(self.project.tempo, self.project.loop_range);
        }
        let dt = ctx.input(|i| i.stable_dt).min(0.1);
        self.audio.decay_meters((-dt * 6.0).exp());
        self.session.meters.clone_from(&self.audio.meters);
        self.audio.take_scope(&mut self.session.scope, 2048);
        // The Scope devices' sound reaches the Scope panel only while it showed last frame.
        let panel = &mut self.session.scope_panel;
        self.audio.show_scopes(if panel.shown { panel.beats(self.project.beats_per_bar) } else { 0.0 }, panel.buckets);
        panel.shown = false;
        self.audio.take_scopes(&mut panel.traces);
        // The metered track's sound reaches the Meters panel only while it showed last frame.
        self.session.meters_panel.update(&self.project, &mut self.audio, dt);
        let probes = self.session.probes_seen.values().sum::<u64>();
        self.audio.take_probes(&mut self.session.probes, &mut self.session.probes_seen, &mut self.session.probes_heard, crate::audio::PROBE_HISTORY);
        // A device heard while the song is stopped keeps its views moving.
        if self.session.probes_seen.values().sum::<u64>() != probes {
            ctx.request_repaint();
        }
        if self.audio.take_rests(&mut self.session.resting) {
            ctx.request_repaint();
        }
        // Devices whose editors show what they hear (a spectrum), their grains (a Polysynth, a Sampler), their
        // bands or the notes that go through them (a note effect).
        let watched: Vec<crate::model::Uid> = self
            .session
            .synth_editors
            .iter()
            .copied()
            .filter(|id| self.project.with_master().flat_map(|t| &t.devices).any(|d| d.id == *id && d.plugin.is_none() && (crate::ui::spectrum::shown_for(&d.name) || matches!(d.name.as_str(), "Polysynth" | "Sampler" | "Vocoder" | "Shaper") || d.kind == crate::model::DeviceKind::NoteFx)))
            .collect();
        self.audio.watch(&watched);
        self.session.taps.retain(|id, _| watched.contains(id));
        self.audio.take_taps(&mut self.session.taps, crate::ui::spectrum::SIZE);
        self.session.grains.retain(|(id, _), (_, when)| watched.contains(id) && when.elapsed().as_secs_f32() < 1.0);
        self.audio.take_grains(&mut self.session.grains);
        self.session.bands.retain(|id, _| watched.contains(id));
        self.audio.take_bands(&mut self.session.bands);
        self.session.flows.retain(|id, _| watched.contains(id));
        self.audio.take_flows(&mut self.session.flows);
        // Notes move on while any are to be seen, the song stopped too.
        if self.session.flows.values().any(|f| f.live() && !f.notes.is_empty()) {
            ctx.request_repaint();
        }
        // Grains move while they play.
        if self.session.grains.values().any(|(_, when)| when.elapsed().as_secs_f32() < 0.3) {
            ctx.request_repaint();
        }
        self.session.tap_rate = self.audio.running_rate().unwrap_or(self.session.tap_rate);
        if self.session.latency != self.audio.latency {
            self.session.latency.clone_from(&self.audio.latency);
        }
        self.session.mix_latency = self.audio.mix_latency;
        let mut inputs = self.audio.inputs();
        inputs.video = self.video.captures.offered();
        if self.session.inputs.as_ref() != Some(&inputs) {
            self.session.inputs = Some(inputs);
        }
        if transport.playing || self.session.meters.values().any(|m| m[0] > 0.001 || m[1] > 0.001) {
            ctx.request_repaint();
        }
    }

    fn global_keys(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let pressed = |action| ctx.input_mut(|i| crate::keymap::pressed(i, action));
        let file = [
            (Action::SaveAs, FileAction::SaveAs),
            (Action::Save, FileAction::Save),
            (Action::Open, FileAction::Open),
            (Action::New, FileAction::New),
            (Action::CloseProject, FileAction::Close),
            (Action::Quit, FileAction::Quit),
        ]
        .into_iter()
        .find(|(action, _)| pressed(*action))
        .map(|(_, file)| file);
        if file.is_some() {
            self.session.file_request = file;
        }
        if let Some((tool, _)) = crate::session::Tool::ALL.into_iter().find(|(tool, _)| pressed(tool.action())) {
            self.session.tool = tool;
        }
        let (play, undo, redo, view) = (pressed(Action::Play), pressed(Action::Undo), pressed(Action::Redo), pressed(Action::SwitchView));
        if pressed(Action::PlayOn) {
            self.session.transport.toggle();
        }
        let tabbed = &self.session.tabbed_panels;
        let window = crate::ui::layout::Panel::all(tabbed).into_iter().find(|p| crate::ui::layout::shortcut(p, tabbed).is_some_and(pressed));
        if let Some(panel) = window {
            self.session.toggle_window(&panel);
        }
        if pressed(Action::NextTab) {
            self.session.next_tab();
        }
        if pressed(Action::KeyboardMidi) {
            self.session.keys.on = !self.session.keys.on;
        }
        let count = self.parked.len();
        if pressed(Action::NextProject) && count > 1 {
            self.session.project_request = Some(crate::session::ProjectRequest::Show((self.front + 1) % count));
        }
        if pressed(Action::PreviousProject) && count > 1 {
            self.session.project_request = Some(crate::session::ProjectRequest::Show((self.front + count - 1) % count));
        }
        if play {
            self.session.transport.toggle_from_cue();
        }
        if pressed(Action::Render) {
            self.session.show_render = true;
        }
        if pressed(Action::Record) {
            self.session.transport.toggle_record();
        }
        if pressed(Action::Hints) {
            crate::keymap::set_hints(!crate::keymap::hints());
        }
        let grid = self.session.grid;
        let last = self.session.last_grid;
        if pressed(Action::ToggleLayers) {
            self.session.show_layers = !self.session.show_layers;
        }
        if pressed(Action::ToggleExpression) {
            self.session.show_expression = !self.session.show_expression;
        }
        if pressed(Action::ToggleAutomation) {
            self.session.show_automation = !self.session.show_automation;
        }
        if pressed(Action::GridFiner) {
            self.session.grid = grid.finer(last);
        }
        if pressed(Action::GridCoarser) {
            self.session.grid = grid.coarser(last);
        }
        if pressed(Action::GridToggle) {
            self.session.grid = if grid == crate::session::Grid::Off { last } else { crate::session::Grid::Off };
        }
        if self.session.grid != crate::session::Grid::Off {
            self.session.last_grid = self.session.grid;
        }
        if undo {
            self.undo();
        }
        if redo {
            self.redo();
        }
        if view {
            self.session.layouts.cycle();
        }
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        #[cfg(editors_inside)]
        self.keep_focus(ctx, raw_input);
        self.title_bar.release(raw_input);
        if let Some((modifiers, events)) = self.input_queue.pop_front() {
            raw_input.modifiers = modifiers;
            raw_input.events.extend(events);
        }
        self.paste_key.restore(&mut raw_input.events);
        let typing = crate::ui::widgets::typed_in(ctx).is_some();
        self.report_input(ctx, &mut raw_input.events, typing);
        let leaves = typing || crate::ui::widgets::popup_open(ctx);
        let taken = if crate::ui::widgets::question_open(ctx) {
            Taken::All
        } else if crate::ui::widgets::list_open(ctx) {
            Taken::List
        } else if leaves {
            Taken::Escape
        } else {
            Taken::Nothing
        };
        crate::keymap::set_taken(taken);
        if !typing {
            let (tab, rest) = std::mem::take(&mut raw_input.events).into_iter().partition(|e| matches!(e, egui::Event::Key { key: egui::Key::Tab, .. }));
            raw_input.events = rest;
            self.withheld = tab;
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.serve_agents(ctx);
        let withheld = std::mem::take(&mut self.withheld);
        if !withheld.is_empty() {
            ctx.input_mut(|i| i.events.extend(withheld));
        }
        crate::keymap::process_capture(ctx);
        let zoom = crate::keymap::modifiers(Action::Zoom);
        if ctx.options(|o| o.input_options.zoom_modifier) != zoom {
            ctx.options_mut(|o| o.input_options.zoom_modifier = zoom);
        }
        crate::ui::launcher::keys(ctx, &self.project, &mut self.session);
        if self.session.keys.handle(ctx, &self.audio.live_sender()) {
            self.session.midi_activity.1 = Some(std::time::Instant::now());
        }
        if std::mem::take(&mut self.session.keys.changed) {
            self.session.status = Some((self.session.keys.describe(), std::time::Instant::now()));
        }
        self.global_keys(ctx);
        self.project_requests(ctx);
        let filming = self.audio_recorder.as_ref().map(|r| r.filming()).unwrap_or_default();
        let transport = &self.session.transport;
        self.video.captures.sync(&self.project, transport.playing, transport.recording, &filming);
        self.sync_recording();
        // A piano roll asks anew below, unless it is no longer in sight.
        self.session.key_play = self.session.key_play.filter(|(on, ..)| matches!(on, Keyboard::Device(_)));
        self.sync_launcher();
        let name = self.display_name();

        let Self {
            links,
            project,
            session,
            history,
            arranger,
            editor,
            audio,
            video,
            browser,
            nebula,
            midi,
            recorder,
            audio_recorder,
            placed,
            seen_jumps,
            title_bar,
            heard,
            ..
        } = self;
        arranger.follow_playhead(session, ctx.pixels_per_point());

        egui::TopBottomPanel::top("transport")
            .exact_height(transport::HEIGHT)
            .frame(Frame::new().fill(theme::header()).inner_margin(0))
            .show(ctx, |ui| {
                crate::ui::widgets::name(ui, ui.max_rect(), "Top bar");
                transport::show(ui, title_bar, project, session, history, audio);
            });

        if crate::keymap::hints() {
            egui::TopBottomPanel::bottom("global_hints")
                .resizable(false)
                .frame(Frame::NONE)
                .show_separator_line(false)
                .show(ctx, |ui| {
                    // While the keyboard plays notes, its own shortcuts.
                    let scope = [if session.keys.on { Scope::KeyboardMidi } else { Scope::Global }];
                    let height = hints::height(ui, &scope, ui.available_width(), 2);
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::hover());
                    crate::ui::widgets::name(ui, rect, "Shortcuts");
                    hints::bar(ui, rect, &scope);
                });
        }

        audio_settings::show(ctx, session, audio, midi);

        crate::ui::settings::show(ctx, session);
        crate::ui::synth_editor::show(ctx, project, session, video);
        #[cfg(editors_inside)]
        let plugin_windows = crate::ui::plugin_window::show(ctx, project, session, &mut audio.plugins);
        crate::ui::render_dialog::show(ctx, project, session, &name);
        crate::ui::multiplayer::show(ctx, session);
        let mut browser_actions = Vec::new();

        use crate::ui::layout::{self, Panel};
        let tabbed = session.tabbed_panels.clone();
        let shown = |p: &Panel| p.shown(&tabbed);
        let index = session.layouts.current;
        let generation = session.layouts.generation;
        let mut layout = session.layouts.current().clone();
        let homes = session.view_homes();
        let mut panels = Panels {
            project: &mut *project,
            session: &mut *session,
            history: &*history,
            arranger: &mut *arranger,
            editor: &mut *editor,
            audio: &mut *audio,
            video: &mut *video,
            browser: &mut *browser,
            nebula: &mut *nebula,
            browser_actions: &mut browser_actions,
            homes,
            heard: heard.get(),
            clicked: None,
        };
        let mut draw = |ui: &mut egui::Ui, rect: egui::Rect, panel: &Panel| panels.draw(ui, rect, panel);
        let dock_id = |name: &str| egui::Id::new(("dock", name, index, generation));
        let any = |slots: &[layout::Slot]| slots.iter().any(|s| shown(&s.panel));
        let dock_frame = Frame::new().fill(theme::panel());
        let (at_left, at_right) = (any(&layout.left), any(&layout.right));

        if at_left {
            let response = egui::SidePanel::left(dock_id("left"))
                .resizable(true)
                .default_width(layout.left_width)
                .width_range(160.0..=900.0)
                .frame(dock_frame)
                .show(ctx, |ui| {
                    let rect = ui.available_rect_before_wrap();
                    layout::stack(ui, dock_id("left"), rect, &mut layout.left, true, &shown, &mut draw);
                    ui.allocate_rect(rect, egui::Sense::hover());
                });
            layout.left_width = response.response.rect.width();
        }
        if at_right {
            let response = egui::SidePanel::right(dock_id("right"))
                .resizable(true)
                .default_width(layout.right_width)
                .width_range(200.0..=1000.0)
                .frame(dock_frame)
                .show(ctx, |ui| {
                    let rect = ui.available_rect_before_wrap();
                    layout::stack(ui, dock_id("right"), rect, &mut layout.right, true, &shown, &mut draw);
                    ui.allocate_rect(rect, egui::Sense::hover());
                });
            layout.right_width = response.response.rect.width();
        }
        // The docks above and below the main area, alike but for their side.
        for dock in layout::Dock::ACROSS {
            let key = dock.key();
            let height = layout.height(dock);
            let Some(slots) = layout.dock_mut(dock).filter(|slots| any(slots)) else { continue };
            let side = if dock == layout::Dock::Top { egui::TopBottomPanel::top(dock_id(key)) } else { egui::TopBottomPanel::bottom(dock_id(key)) };
            let response = side.resizable(true).default_height(height).height_range(60.0..=900.0).frame(dock_frame).show(ctx, |ui| {
                let rect = ui.available_rect_before_wrap();
                layout::stack(ui, dock_id(key), layout::between(rect, at_left, at_right), slots, false, &shown, &mut draw);
                ui.allocate_rect(rect, egui::Sense::hover());
            });
            *layout.height_mut(dock) = response.response.rect.height();
        }
        egui::CentralPanel::default()
            .frame(Frame::new().fill(theme::panel()))
            .show(ctx, |ui| {
                let rect = ui.available_rect_before_wrap();
                layout::stack(ui, dock_id("center"), layout::between(rect, at_left, at_right), &mut layout.center, true, &shown, &mut draw);
                ui.advance_cursor_after_rect(rect);
            });

        // Their edges, to resize them by, are egui's, which has no names for them.
        for (dock, edge) in [("left", "Edge of the left panels"), ("right", "Edge of the right panels"), ("top", "Edge of the top panels"), ("bottom", "Edge of the bottom panels")] {
            if let Some(response) = ctx.read_response(dock_id(dock).with("__resize")) {
                crate::ui::widgets::name_line(&response, edge);
            }
        }

        let mut requests = Vec::new();
        for floating in layout.windows.iter_mut().filter(|w| !w.hidden && shown(&w.panel)) {
            let panel = floating.panel.clone();
            let [x, y, w, h] = floating.rect;
            let collapsed = floating.standing.collapsed;
            let response = crate::ui::window::standing(ctx, egui::Id::new(("panel_window", &panel, index, generation)), &panel.label(), floating.standing)
                .default_rect(egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h)))
                .min_size(egui::vec2(200.0, 120.0))
                .frame(crate::ui::window::frame(ctx).fill(theme::panel()))
                .show(ctx, |ui| {
                    if let Some(request) = layout::window_header(ui, &panel, floating.standing, panel.home(&tabbed)) {
                        requests.push(request);
                    }
                    if collapsed {
                        return;
                    }
                    // The panel starts on the header's line, which a table's first row shares as
                    // the rows of a table do; drawn again over a panel that fills its top.
                    let header = ui.min_rect();
                    let rect = egui::Rect::from_min_max(egui::pos2(header.left(), header.bottom() - 1.0), ui.available_rect_before_wrap().max);
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                    child.set_clip_rect(rect.intersect(ui.clip_rect()));
                    draw(&mut child, rect, &panel);
                    crate::ui::widgets::outline(ui.painter(), header);
                    ui.allocate_rect(rect, egui::Sense::hover());
                });
            if let Some(r) = response {
                // The response includes the frame's stroke, which the default rect doesn't.
                let r = r.response.rect.shrink(ctx.style().visuals.window_stroke.width);
                let [.., w, h] = floating.rect;
                // Collapsed, it keeps the size it has when it isn't.
                let size = if collapsed { egui::vec2(w, h) } else { r.size() };
                floating.rect = [r.left(), r.top(), size.x, size.y];
            }
        }
        let clicked = panels.clicked.take();
        panels.arranger.keys(ctx, panels.project, panels.session);
        let asked = std::mem::take(&mut session.layouts.asked);
        if let Some(clicked) = &clicked {
            session.close_unpinned_editors(clicked);
            if session.closes_editors(clicked) {
                audio.plugins.close_editors(|device| session.editor_stays((device, None)));
            }
        }
        if session.layouts.current == index && session.layouts.generation == generation && session.layouts.list.get(index).is_some_and(|l| l.name == layout.name) {
            let now = session.layouts.current_mut();
            now.take_sizes(&layout);
            // A click in a panel hides the windows that aren't pinned, but its own and those it asked for.
            if let Some(clicked) = clicked {
                now.hide_unpinned(&[asked.clone(), vec![clicked]].concat());
            }
        }
        for panel in asked {
            ctx.move_to_top(egui::LayerId::new(egui::Order::Middle, egui::Id::new(("panel_window", &panel, index, generation))));
            ctx.request_repaint();
        }
        for request in requests {
            crate::ui::transport::apply_layout_request(session, request, egui::pos2(160.0, 140.0));
        }
        if !ctx.input(|i| i.pointer.any_down()) {
            session.layouts.save_if_changed();
        }

        for action in browser_actions {
            match action {
                crate::ui::browser::Action::Preview(path) => {
                    if session.preview_file.as_ref().is_some_and(|p| p.playing()) {
                        session.preview_command = Some(crate::session::PreviewCommand::Stop);
                    }
                    let mut preview = crate::session::FilePreview::new(path);
                    if crate::config::settings().preview_autoplay {
                        session.preview_command = Some(preview.play());
                    }
                    session.preview_file = Some(preview);
                }
                crate::ui::browser::Action::Insert(path) => {
                    let track = session.selection.track.and_then(|t| project.track_index(t));
                    match crate::ui::media::import_file(project, video, track, session.transport.playhead, &path) {
                        Ok(id) => {
                            crate::ui::media::queue_auto_stretch(project, session, id);
                            session.selection.select_clip(id, false);
                            session.selection.track = project.clip_track(id).map(|t| t.id);
                            let name = path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
                            session.action_label = Some(format!("Import {name}"));
                        }
                        Err(e) => session.status = Some((e, std::time::Instant::now())),
                    }
                }
                crate::ui::browser::Action::Export(ids, dir) => session.export_requests.push((ids, dir)),
            }
        }
        if history.jumps() != *seen_jumps {
            *seen_jumps = history.jumps();
            *placed = project.placement();
        } else if !ctx.input(|i| i.pointer.any_down()) && recorder.is_none() && audio_recorder.is_none() {
            let now = project.placement();
            let moved = |a: &(usize, f64, f64), b: &(usize, f64, f64)| a.0 != b.0 || (a.1 - b.1).abs() > 1e-9 || (a.2 - b.2).abs() > 1e-9;
            let winners: Vec<crate::model::Uid> = now.iter().filter(|(id, p)| placed.get(id).is_none_or(|q| moved(p, q))).map(|(id, _)| *id).collect();
            if !winners.is_empty() {
                project.settle(&winners);
            }
            *placed = project.placement();
        }
        session.selection.prune(project);
        if let Some((device, color)) = session.picked_key.take()
            && let Some(d) = project.with_master_mut().flat_map(|t| &mut t.devices).find(|d| d.id == device)
        {
            d.set_key_color(color);
            session.action_label = Some("Pick Key Colour".into());
        }
        if video.ofx.apply(project) && session.action_label.is_none() {
            session.action_label = Some("Plugin Update".into());
        }
        if session.plugin_disabled != video.ofx.disabled {
            session.plugin_disabled = video.ofx.disabled.clone();
        }
        *links = project.sync_links(links);
        project.fit_routing();
        // A script is written for longer than a name is: each time that rests it is a step.
        let rested = session.script_written.is_some_and(|at| at.elapsed() >= SCRIPT_RESTS);
        if rested {
            session.script_written = None;
        } else if session.script_written.is_some() {
            ctx.request_repaint_after(SCRIPT_RESTS);
        }
        let interacting = ctx.input(|i| i.pointer.any_down()) || ctx.wants_keyboard_input() && !rested || recorder.is_some() || audio_recorder.is_some();
        let jump = session.history_jump.take();
        // One in a frame, and not amid something else, as each is a step of its own.
        if !ctx.input(|i| i.pointer.any_down()) && self.session.action_label.is_none() && self.land_plugin() {
            ctx.request_repaint();
        }
        self.preset_requests();
        // Whatever is pressed next isn't part of loading a preset any more.
        if ctx.input(|i| i.pointer.any_pressed()) {
            self.settle_preset();
        }
        let settles = self.preset_settles();
        if let Some(left) = settles {
            ctx.request_repaint_after(left);
        }
        let interacting = interacting || settles.is_some();
        let label = if interacting { None } else { self.session.action_label.take() };
        self.history.commit(&mut self.project, &self.session.selection, interacting, label);
        if let Some(target) = jump {
            let _ = self.go_to_step(target);
        }
        self.sync_multiplayer(ctx);
        self.file_ui(ctx);
        self.run_exports();
        self.run_render(ctx);
        let duplicate = std::mem::take(&mut self.session.duplicate_tracks);
        if !duplicate.is_empty() {
            self.duplicate_tracks(&duplicate);
        }
        if let Some(device) = self.session.notes_to_clip.take()
            && let Err(e) = self.write_notes(device, None)
        {
            self.session.status = Some((e, std::time::Instant::now()));
        }
        self.run_bounce(ctx);
        self.run_clip_samples(ctx);
        self.run_samplings(ctx);
        self.auto_stretch();
        self.sync_preview();
        self.sync_plugins(ctx);
        self.video.collect();
        self.sync_audio(ctx);
        self.report(ctx);
        #[cfg(editors_inside)]
        crate::ui::plugin_window::put(ctx, plugin_windows, &mut self.audio.plugins);
        self.session.people.paint(ctx);
        cursor::paint(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.leave_all();
        // Before mms's window goes, and with it those the plugins have in it.
        self.audio.plugins.close_editors(|_| false);
        let ended = self.audio.end();
        if !self.audio.plugins.settle() || !ended {
            // One hangs, and would have mms hang with it as its window goes. All else is done.
            crate::platform::end();
        }
    }
}

/// Clips being made samples, for where they were dropped or to tell the files of.
struct ClipSamples {
    to: ToSample,
    waiting: std::collections::VecDeque<crate::clip_sample::Sample>,
    files: Vec<PathBuf>,
}

enum ToSample {
    Dropped(egui::Id),
    Told,
}

/// What the files being written are for.
enum Bounced {
    Clips(Bounce, Vec<crate::bounce::Target>),
    Join(crate::joining::Pending),
}

/// How long nothing is typed in a script before what was is a step of the history.
const SCRIPT_RESTS: std::time::Duration = std::time::Duration::from_secs(1);

/// Everything the panels draw from, so a layout can put any panel anywhere.
struct Panels<'a> {
    project: &'a mut Project,
    session: &'a mut Session,
    history: &'a crate::history::History,
    arranger: &'a mut crate::ui::arranger::Arranger,
    editor: &'a mut Editor,
    audio: &'a mut crate::audio::AudioEngine,
    video: &'a mut crate::media_cache::MediaCache,
    browser: &'a mut crate::ui::browser::Browser,
    nebula: &'a mut crate::ui::nebula::Panel,
    browser_actions: &'a mut Vec<crate::ui::browser::Action>,
    /// The project as heard while the Clip Launcher plays: what the Preview shows.
    heard: Option<&'a Project>,
    /// The panel (by key) each view shows in this frame: one at a time, since its widgets and
    /// state are one of each. See `Session::view_homes`.
    homes: std::collections::HashMap<crate::ui::layout::View, String>,
    /// The panel clicked in this frame.
    clicked: Option<crate::ui::layout::Panel>,
}

/// How tall the bar of tabs across the top of a panel is.
const TAB_BAR_H: f32 = 26.0;

impl Panels<'_> {
    /// Draws a panel: its view, or for a tabbed panel the open tab under a row of tabs. Views
    /// that edit the selection put what they are editing in that row too.
    fn draw(&mut self, ui: &mut egui::Ui, rect: egui::Rect, panel: &crate::ui::layout::Panel) {
        use crate::ui::layout::{Panel, View};
        let (view, tabs) = match panel {
            Panel::View(view) => (*view, Vec::new()),
            Panel::Tabs(name) => {
                let Some(def) = self.session.tabbed_panels.iter().find(|t| t.name == *name) else { return };
                let Some(open) = self.session.open_tab(def) else { return };
                (open, def.tabs.clone())
            }
        };
        let key = panel.key();
        if ui.rect_contains_pointer(rect) {
            let (pressed, clicked, primary) = ui.input(|i| (i.pointer.any_pressed(), i.pointer.any_click(), i.pointer.primary_clicked()));
            if primary {
                self.clicked = Some(panel.clone());
            }
            // A click anywhere in a panel makes it the one that shows its view, from the next frame on.
            if clicked {
                self.session.view_owners.insert(view, key.clone());
            }
            if pressed && let Panel::Tabs(name) = panel {
                self.session.recent_tabbed = Some(name.clone());
            }
        }
        let header = tabs.len() > 1 || view.edits_selection();
        let mut area = rect;
        if header {
            // A bar across the top: the tabs, then what the view edits.
            let bar = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), TAB_BAR_H));
            crate::ui::widgets::panel_bar(ui, ("tabs", &key), bar, |ui| {
                crate::ui::widgets::name(ui, bar, &format!("{} bar", panel.label()));
                if let Panel::Tabs(name) = panel
                    && tabs.len() > 1
                {
                    for tab in &tabs {
                        if crate::ui::widgets::tab_button(ui, *tab == view, tab.label()).clicked() {
                            self.session.tabs.insert(name.clone(), *tab);
                            self.session.view_owners.insert(*tab, key.clone());
                        }
                    }
                }
                if view == View::Editor {
                    self.editor.header(ui, self.project, self.session);
                } else if view.edits_selection()
                    && let Some(track) = self.session.selection.track.and_then(|id| self.project.track(id))
                {
                    crate::ui::widgets::text_cell(ui, &track.name);
                }
            });
            // The device panel's cards, and the panels that start with a table's row, start on the
            // bar's line, sharing it as table rows do.
            let gap = match view {
                View::Devices | View::Bank | View::Launcher | View::Browser | View::Nebula | View::History | View::Scope => -1.0,
                _ => 2.0,
            };
            area = egui::Rect::from_min_max(egui::pos2(rect.left(), bar.bottom() + gap), rect.max);
        }
        let margin = match view {
            View::Arranger | View::Mixer | View::Inspector | View::Browser | View::Nebula | View::History | View::Bank | View::Launcher | View::Preview | View::Paint | View::Scope | View::Meters => Margin::ZERO,
            v if v.edits_selection() => Margin::ZERO,
            _ => Margin::same(10),
        };
        if let Some(there) = self.homes.get(&view).filter(|home| **home != key) {
            let text = format!("{} is showing in {} · click to show it here", view.label(), Panel::from(there.clone()).label());
            ui.painter().text(area.center(), egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(12.0), theme::text_dim());
            return;
        }
        let inner = egui::Rect::from_min_max(area.min + egui::vec2(margin.left as f32, margin.top as f32), area.max - egui::vec2(margin.right as f32, margin.bottom as f32));
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(inner).id_salt(view));
        let ui = &mut ui;
        crate::ui::widgets::name(ui, area, view.label());
        self.session.people.enter(ui, view, rect);
        // Clicking the views that edit the selection takes the keyboard from the arranger.
        if view.edits_selection() && ui.rect_contains_pointer(inner) && ui.input(|i| i.pointer.any_pressed()) {
            self.session.focus = if view == View::Devices { Focus::Devices } else { Focus::Editor };
        }
        // The views with shortcuts of their own list them in a bar along their bottom.
        let scopes: &[Scope] = match view {
            View::Arranger => &[Scope::Arranger],
            View::Mixer => &[Scope::Mixer],
            View::Editor => self.editor.scopes(self.project, self.session),
            View::Devices => &[Scope::Devices],
            View::Automation => &[Scope::Automation],
            View::Paint => &[Scope::Paint],
            View::Launcher => &[Scope::Slots],
            View::Scope => &[Scope::Waves],
            View::Inspector | View::Preview | View::Browser | View::Nebula | View::History | View::Bank | View::Meters => &[],
        };
        let (main, bar) = if scopes.is_empty() { (inner, None) } else { hints::split(ui, inner, scopes) };
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(main).layout(*ui.layout()));
        let view_ui = &mut child;
        match view {
            View::Arranger => self.arranger.show(view_ui, self.project, self.session, self.video),
            View::Mixer => mixer::show(view_ui, self.project, self.session),
            View::Inspector => inspector::show(view_ui, self.project, self.session),
            View::Editor => self.editor.show(view_ui, self.project, self.session, self.video, self.arranger),
            View::Devices => crate::ui::devices::show(view_ui, self.project, self.session, &mut self.audio.plugins, &self.video.heard),
            View::Automation => crate::ui::automation::view(view_ui, self.project, self.session, self.arranger),
            View::Preview => crate::ui::preview::panel(view_ui, self.project, self.heard, self.session, self.video),
            View::Browser => self.browser_actions.extend(self.browser.show(view_ui, self.session)),
            View::Nebula => self.browser_actions.extend(self.nebula.show(view_ui, self.session, self.browser)),
            View::History => crate::ui::history_panel::show(view_ui, self.session, self.history),
            View::Paint => crate::ui::paint::show(view_ui, self.project, self.session, self.video),
            View::Scope => crate::ui::scope::show(view_ui, self.project, self.session),
            View::Bank => crate::ui::bank::show(view_ui, self.project, self.session, self.video),
            View::Launcher => crate::ui::launcher::show(view_ui, self.project, self.session, self.video),
            View::Meters => crate::ui::meters::show(view_ui, self.project, self.session),
        }
        if let Some(bar) = bar {
            hints::bar(ui, bar, scopes);
        }
    }
}

/// A dialog's frame: a window's, with its table reaching the edges.
fn modal_frame(ctx: &egui::Context) -> Frame {
    crate::ui::window::frame(ctx)
}
