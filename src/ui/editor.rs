//! The Editor view: the focused clip on its own, or every selected clip at its place in the song.

use eframe::egui::{self, RichText, Ui};

use super::clip_editor::{self, ClipEditor};
use super::theme;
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
    fn timeline(session: &Session) -> bool {
        session.clip_view == ClipView::Timeline || clip_editor::nothing_selected(session)
    }

    /// The shortcuts that apply: the note editor's, or the audio editor's for an audio or video clip.
    pub fn scope(&self, project: &Project, session: &Session) -> Option<Scope> {
        // Picked slices' shortcuts while there are any.
        if session.slices.as_ref().is_some_and(|(_, ids)| !ids.is_empty()) {
            return Some(Scope::Slices);
        }
        if Self::timeline(session) {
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
        let whole_track = clip_editor::nothing_selected(session);
        let context = if Self::timeline(session) {
            let n = match self.timeline.count() {
                0 => clip_editor::selected_clips(project, session).len(),
                n => n,
            };
            let clips = format!("{n} clip{}", if n == 1 { "" } else { "s" });
            match session.selection.track.and_then(|id| project.track(id)).filter(|_| whole_track) {
                Some(track) => Some(format!("Timeline · {} · {clips}", track.name)),
                None => Some(format!("Timeline · {clips}")),
            }
        } else {
            session.selection.editor_clip.and_then(|id| project.clip(id)).map(|c| format!("{} · {}", c.kind().label(), c.name))
        };
        // The switches go at the right end; the text gives way to them.
        const RESERVE: f32 = 236.0;
        if let Some(text) = context {
            ui.scope(|ui| {
                ui.set_max_width((ui.available_width() - RESERVE).max(0.0));
                ui.add(egui::Label::new(RichText::new(text).color(theme::text())).truncate());
            });
        }
        // In a panel too narrow for it, the switch is left out rather than drawn over the tabs.
        if ui.available_width() < RESERVE - 10.0 {
            return;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (mode, label, tip) in [
                (ClipView::Timeline, "Timeline", "Edit every selected clip at its place in the song"),
                (ClipView::Clip, "Clip", "Edit the focused clip on its own"),
            ] {
                let on = if whole_track { mode == ClipView::Timeline } else { session.clip_view == mode };
                let enabled = !(whole_track && mode == ClipView::Clip);
                let tip = if enabled { tip } else { "Select a clip to edit it on its own" };
                let clicked = ui.add_enabled_ui(enabled, |ui| super::widgets::bar_button(ui, on, RichText::new(label).size(11.0)).on_hover_text(tip).on_disabled_hover_text(tip).clicked()).inner;
                if clicked && !on {
                    session.clip_view = mode;
                    session.selection.notes.clear();
                }
            }
            let midi = Self::timeline(session) || session.selection.editor_clip.and_then(|id| project.clip(id)).is_some_and(|c| c.kind() == crate::model::ClipKind::Midi);
            if midi {
                ui.add_space(8.0);
                let tip = format!(
                    "Show only the rows that matter: the notes the instrument names (a drum machine's pads and patterns), else the scale's notes, and always the notes there are. {}",
                    crate::keymap::hint(crate::keymap::Action::NoteFold)
                );
                if super::widgets::bar_button(ui, session.fold, RichText::new("Fold").size(11.0)).on_hover_text(tip).clicked() {
                    session.fold = !session.fold;
                }
                let tip = format!(
                    "Edit the notes' expression curves (MPE): clicks on the notes add, move and shape the shown curve's points while the notes hold still. {}",
                    crate::keymap::hint(crate::keymap::Action::ExpressionEdit)
                );
                if super::widgets::bar_button(ui, session.expression_edit, RichText::new("MPE").size(11.0)).on_hover_text(tip).clicked() {
                    session.expression_edit = !session.expression_edit;
                    session.focus = crate::session::Focus::Editor;
                }
            }
        });
    }

    /// `arranger`: the arranger's time, which the timeline mode follows.
    pub fn show(&mut self, ui: &mut Ui, project: &mut Project, session: &mut Session, media: &mut MediaCache, arranger: &mut super::axis::TimeAxis) {
        if Self::timeline(session) {
            self.timeline.show_timeline(ui, project, session, media, arranger);
            return;
        }
        let Some(id) = session.selection.editor_clip else {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new("Click a clip to edit it here").color(theme::text_dim()));
            });
            return;
        };
        if project.clip(id).is_some() {
            self.clip.show_clip(ui, project, session, media, id);
        }
    }
}
