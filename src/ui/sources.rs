//! Picking where sound is taken from in the project, as a tree: each track, what is on it, the outputs
//! of that and what is on those. A track's input and a device's sidechain are picked from the same one.

use eframe::egui::Ui;

use super::widgets;
use crate::model::{AudioSource, Outlet};

/// The rows of a menu for `outlets`, each to be picked with what is further in beside it. Gives the
/// one picked.
pub fn rows(ui: &mut Ui, outlets: &[Outlet], chosen: Option<AudioSource>) -> Option<AudioSource> {
    let mut picked = None;
    for outlet in outlets {
        let is = chosen == Some(outlet.source);
        let clicked = if outlet.within.is_empty() {
            widgets::menu_choice(ui, is, &outlet.name).clicked()
        } else {
            let holds = chosen.is_some_and(|c| outlet.holds(c));
            widgets::menu_choice_into(ui, is, holds, &outlet.name, |ui| {
                widgets::long_list(ui, |ui| picked = picked.or(rows(ui, &outlet.within, chosen)));
            })
            .clicked()
        };
        if clicked {
            picked = Some(outlet.source);
        }
    }
    picked
}

/// What a source with these names leading to it goes by where there is little room: its track, and
/// what it is there.
pub fn short(names: &[String]) -> String {
    match names {
        [] => "Gone".into(),
        [track] => track.clone(),
        [track, .., last] => format!("{track} › {last}"),
    }
}
