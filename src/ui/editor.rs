//! The Editor view: the focused clip on its own, or every clip of the selected tracks at its place in the song.

use eframe::egui::{self, Ui};

use super::clip_editor::{self, ClipEditor};
use crate::keymap::Scope;
use crate::media_cache::MediaCache;
use crate::model::{ClipKind, Project};
use crate::session::{ClipView, Session};

#[derive(Default)]
pub struct Editor {
    clip: ClipEditor,
    timeline: ClipEditor,
}

impl Editor {
    /// With no clip to edit on its own, the timeline shows.
    fn timeline(project: &Project, session: &Session) -> bool {
        session.clip_view == ClipView::Timeline || no_clip(project, session)
    }

    /// The shortcuts that apply: the note editor's, or the audio editor's for an audio or video clip.
    pub fn scope(&self, project: &Project, session: &Session) -> Option<Scope> {
        // Picked slices' shortcuts while there are any.
        if session.slices.as_ref().is_some_and(|(_, ids)| !ids.is_empty()) {
            return Some(Scope::Slices);
        }
        if Self::timeline(project, session) {
            return Some(Scope::NoteEditor);
        }
        match session.selection.editor_clip.and_then(|id| project.clip(id)).map(|c| c.kind()) {
            Some(ClipKind::Midi) => Some(Scope::NoteEditor),
            Some(_) => Some(Scope::AudioEditor),
            None => None,
        }
    }

    /// The header row after the panel's tabs: what is being edited, then the switch between one
    /// clip and the timeline at the right end.
    pub fn header(&mut self, ui: &mut Ui, project: &Project, session: &mut Session) {
        let no_clip = no_clip(project, session);
        let context = if Self::timeline(project, session) {
            let n = clip_editor::timeline_clips(project, session).len();
            let clips = format!("{n} clip{}", if n == 1 { "" } else { "s" });
            match &session.selection.selected_tracks()[..] {
                [] => Some("Timeline".to_string()),
                [one] => Some(format!("Timeline · {} · {clips}", project.track(*one).map_or("", |t| &t.name))),
                many => Some(format!("Timeline · {} tracks · {clips}", many.len())),
            }
        } else {
            session.selection.editor_clip.and_then(|id| project.clip(id)).map(|c| format!("{} · {}", c.kind().label(), c.name))
        };
        // The switches go at the right end; the text gives way to them.
        const RESERVE: f32 = 236.0;
        if let Some(text) = context {
            ui.scope(|ui| {
                ui.set_max_width((ui.available_width() - RESERVE).max(0.0));
                super::widgets::bar_label(ui, text);
            });
        }
        // In a panel too narrow for it, the switch is left out rather than drawn over the tabs.
        if ui.available_width() < RESERVE - 10.0 {
            return;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (mode, label, tip) in [
                (ClipView::Timeline, "Timeline", "Edit every clip of the selected tracks at its place in the song"),
                (ClipView::Clip, "Clip", "Edit the focused clip on its own"),
            ] {
                let on = if no_clip { mode == ClipView::Timeline } else { session.clip_view == mode };
                let enabled = !(no_clip && mode == ClipView::Clip);
                let tip = if enabled { tip } else { "Click a clip to edit it on its own" };
                let clicked = ui.add_enabled_ui(enabled, |ui| super::widgets::bar_button(ui, on, label).on_hover_text(tip).on_disabled_hover_text(tip).clicked()).inner;
                if clicked && !on {
                    session.clip_view = mode;
                    session.selection.notes.clear();
                }
            }
            let midi = Self::timeline(project, session) || session.selection.editor_clip.and_then(|id| project.clip(id)).is_some_and(|c| c.kind() == crate::model::ClipKind::Midi);
            if midi {
                ui.add_space(8.0);
                let tip = format!(
                    "Show only the rows that matter: the notes the instrument names (a drum machine's pads and patterns), else the scale's notes, and always the notes there are. {}",
                    crate::keymap::hint(crate::keymap::Action::NoteFold)
                );
                if super::widgets::bar_button(ui, session.fold, "Fold").on_hover_text(tip).clicked() {
                    session.fold = !session.fold;
                }
                let tip = format!(
                    "Edit the notes' expression curves (MPE): clicks on the notes add, move and shape the shown curve's points while the notes hold still. {}",
                    crate::keymap::hint(crate::keymap::Action::ExpressionEdit)
                );
                if super::widgets::bar_button(ui, session.expression_edit, "MPE").on_hover_text(tip).clicked() {
                    session.expression_edit = !session.expression_edit;
                    session.focus = crate::session::Focus::Editor;
                }
            }
        });
    }

    /// `arranger`: the arranger's time, which the timeline mode follows.
    pub fn show(&mut self, ui: &mut Ui, project: &mut Project, session: &mut Session, media: &mut MediaCache, arranger: &mut super::axis::TimeAxis) {
        if Self::timeline(project, session) {
            self.timeline.show_timeline(ui, project, session, media, arranger);
            return;
        }
        if let Some(id) = session.selection.editor_clip {
            self.clip.show_clip(ui, project, session, media, id);
        }
    }
}

fn no_clip(project: &Project, session: &Session) -> bool {
    session.selection.editor_clip.and_then(|id| project.clip(id)).is_none()
}
