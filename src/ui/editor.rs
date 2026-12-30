//! The Editor view: the focused clip on its own, or every clip of the selected tracks at its place in the song.

use eframe::egui::Ui;

use super::clip_editor::{self, ClipEditor};
use super::widgets;
use crate::keymap::Scope;
use crate::media_cache::MediaCache;
use crate::model::{ClipKind, Project};
use crate::session::{ClipView, Session};

#[derive(Default)]
pub struct Editor {
    pub clip: ClipEditor,
    timeline: ClipEditor,
}

impl Editor {
    /// With no clip to edit on its own, the timeline shows.
    fn timeline(project: &Project, session: &Session) -> bool {
        session.clip_view == ClipView::Timeline || no_clip(project, session)
    }

    /// The shortcuts that apply: the timeline view's, with the note editor's where it shows notes, or
    /// for a clip on its own the note editor's or the audio editor's.
    pub fn scopes(&self, project: &Project, session: &Session) -> &'static [Scope] {
        // Picked slices' shortcuts while there are any.
        if session.slices.as_ref().is_some_and(|(_, ids)| !ids.is_empty()) {
            return &[Scope::Slices];
        }
        let kind = |id| project.clip(id).map(|c| c.kind());
        if Self::timeline(project, session) {
            let notes = clip_editor::timeline_clips(project, session).into_iter().any(|id| kind(id) == Some(ClipKind::Midi));
            return if notes { &[Scope::Timeline, Scope::NoteEditor] } else { &[Scope::Timeline] };
        }
        if clip_editor::pitched(project, session).is_some() {
            return &[Scope::PitchEditor];
        }
        match session.selection.editor_clip.and_then(kind) {
            Some(ClipKind::Midi) => &[Scope::NoteEditor],
            Some(_) => &[Scope::AudioEditor],
            None => &[],
        }
    }

    /// What the bar over the panel has after its tabs: what is being edited, and at its end the
    /// switches for how.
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
        widgets::at_end(ui, |ui| {
            let sings = session.selection.editor_clip.and_then(|id| project.clip(id)).is_some_and(|c| matches!(c.kind(), ClipKind::Audio | ClipKind::Video));
            let view = match session.clip_view {
                _ if no_clip => ClipView::Timeline,
                ClipView::Pitch if !sings => ClipView::Clip,
                view => view,
            };
            for (mode, label, tip, without) in [
                (ClipView::Timeline, "Timeline", "Edit every clip of the selected tracks at its place in the song", ""),
                (ClipView::Pitch, "Pitch", "Edit the notes sung or played in the focused audio clip, for one voice at a time", "Click an audio clip to edit the notes sung in it"),
                (ClipView::Clip, "Clip", "Edit the focused clip on its own", "Click a clip to edit it on its own"),
            ] {
                let on = view == mode;
                let enabled = match mode {
                    ClipView::Timeline => true,
                    ClipView::Pitch => sings,
                    ClipView::Clip => !no_clip,
                };
                let tip = if enabled { tip } else { without };
                let clicked = ui.add_enabled_ui(enabled, |ui| widgets::segment(ui, on, label).on_hover_text(tip).on_disabled_hover_text(tip).clicked()).inner;
                if clicked && !on {
                    session.clip_view = mode;
                    session.selection.notes.clear();
                }
            }
            let midi = Self::timeline(project, session) || session.selection.editor_clip.and_then(|id| project.clip(id)).is_some_and(|c| c.kind() == crate::model::ClipKind::Midi);
            if midi {
                let tip = format!(
                    "Show only the rows that matter: the notes the instrument names (a drum machine's pads and patterns), else the scale's notes, and always the notes there are. {}",
                    crate::keymap::hint(crate::keymap::Action::NoteFold)
                );
                if widgets::segment(ui, session.fold, "Fold").on_hover_text(tip).clicked() {
                    session.fold = !session.fold;
                }
                let tip = format!(
                    "Edit the notes' expression curves (MPE): clicks on the notes add, move and shape the shown curve's points while the notes hold still. {}",
                    crate::keymap::hint(crate::keymap::Action::ExpressionEdit)
                );
                if widgets::segment(ui, session.expression_edit, "MPE").on_hover_text(tip).clicked() {
                    session.expression_edit = !session.expression_edit;
                    session.focus = crate::session::Focus::Editor;
                }
            }
        });
        if let Some(context) = context {
            widgets::text_cell(ui, context);
        }
    }

    /// The time across the timeline mode.
    #[cfg(test)]
    pub fn timeline_axis(&self) -> &super::axis::TimeAxis {
        self.timeline.axis()
    }

    /// The time across the clip that is open on its own.
    #[cfg(test)]
    pub fn clip_axis(&self) -> &super::axis::TimeAxis {
        self.clip.axis()
    }

    /// `arranger`: the arranger's time, which the timeline mode follows.
    pub fn show(&mut self, ui: &mut Ui, project: &mut Project, session: &mut Session, media: &mut MediaCache, arranger: &mut super::arranger::Arranger) {
        if Self::timeline(project, session) {
            self.timeline.show_timeline(ui, project, session, media, &mut arranger.axis, arranger.content_rect);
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
