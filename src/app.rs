use eframe::egui::{self, Frame, Key, Margin, Modifiers};

use crate::history::History;
use crate::model::Project;
use crate::session::{MainView, Session};
use crate::ui::arranger::Arranger;
use crate::ui::detail::Detail;
use crate::ui::{inspector, mixer, theme, transport};

pub struct App {
    project: Project,
    session: Session,
    history: History,
    arranger: Arranger,
    detail: Detail,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);
        let project = Project::demo();
        let history = History::new(&project);
        let mut session = Session::default();
        session.selection.track = project.tracks.first().map(|t| t.id);
        if let Some(clip) = project.tracks.get(1).and_then(|t| t.clips.first()) {
            session.open_clip(&project, clip.id);
            session.selection.clips.insert(clip.id);
        }
        Self {
            project,
            session,
            history,
            arranger: Arranger::default(),
            detail: Detail::default(),
        }
    }

    fn global_keys(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let (play, undo, redo, view) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::Space),
                i.consume_key(Modifiers::COMMAND, Key::Z),
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                    || i.consume_key(Modifiers::COMMAND, Key::Y),
                i.consume_key(Modifiers::NONE, Key::Tab),
            )
        });
        if play {
            self.session.transport.toggle();
        }
        if undo {
            self.history.undo(&mut self.project);
            self.session.selection.prune(&self.project);
        }
        if redo {
            self.history.redo(&mut self.project);
            self.session.selection.prune(&self.project);
        }
        if view {
            self.session.main_view = match self.session.main_view {
                MainView::Arrange => MainView::Mix,
                MainView::Mix => MainView::Arrange,
            };
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.global_keys(ctx);
        self.session
            .transport
            .tick(self.project.tempo, self.project.loop_range);
        if self.session.transport.playing {
            ctx.request_repaint();
        }

        let Self {
            project,
            session,
            history,
            arranger,
            detail,
        } = self;

        egui::TopBottomPanel::top("transport")
            .exact_height(36.0)
            .frame(Frame::new().fill(theme::HEADER).inner_margin(Margin::symmetric(10, 4)))
            .show(ctx, |ui| transport::show(ui, project, session, history));

        if session.show_inspector {
            egui::SidePanel::left("inspector")
                .resizable(true)
                .default_width(230.0)
                .width_range(180.0..=360.0)
                .frame(Frame::new().fill(theme::PANEL).inner_margin(Margin::same(10)))
                .show(ctx, |ui| inspector::show(ui, project, session));
        }

        if session.show_detail {
            egui::TopBottomPanel::bottom("detail")
                .resizable(true)
                .default_height(320.0)
                .height_range(140.0..=800.0)
                .frame(Frame::new().fill(theme::PANEL).inner_margin(Margin::symmetric(0, 4)))
                .show(ctx, |ui| detail.show(ui, project, session, arranger));
        }

        egui::CentralPanel::default()
            .frame(Frame::new().fill(theme::BG))
            .show(ctx, |ui| match session.main_view {
                MainView::Arrange => arranger.show(ui, project, session),
                MainView::Mix => mixer::show(ui, project, session),
            });

        session.selection.prune(project);
        let interacting = ctx.input(|i| i.pointer.any_down()) || ctx.wants_keyboard_input();
        history.commit(project, interacting);
    }
}
