//! Picking where sound is taken from in the project, as a tree: each track, what is on it, the outputs
//! of that and what is on those. A track's input, a device's sidechain and what a modulator follows are
//! picked from the same one.

use eframe::egui::{Response, Ui};

use super::widgets;
use crate::model::{AudioSource, Outlet};

/// The rows of a menu for `outlets`, each to be picked with what is further in beside it. Gives the
/// one picked.
pub fn rows<'a>(ui: &mut Ui, outlets: impl IntoIterator<Item = &'a Outlet>, chosen: Option<AudioSource>) -> Option<AudioSource> {
    let mut picked = None;
    for outlet in outlets {
        let is = chosen == Some(outlet.source);
        let within = |ui: &mut Ui| widgets::long_list(ui, |ui| rows(ui, &outlet.within, chosen));
        let holds = chosen.is_some_and(|c| outlet.holds(c));
        let clicked = if !outlet.offered {
            picked = picked.or(widgets::submenu_holding(ui, holds, &outlet.name, within).flatten());
            false
        } else if outlet.within.is_empty() {
            widgets::menu_choice(ui, is, &outlet.name).clicked()
        } else {
            widgets::menu_choice_into(ui, is, holds, &outlet.name, |ui| picked = picked.or(within(ui)))
            .clicked()
        };
        if clicked {
            picked = Some(outlet.source);
        }
    }
    picked
}

/// Picks what listens to `from`: one of `outlets`, or none, which is called `none`. `hint` says what it
/// is for.
pub fn picker<'a>(ui: &mut Ui, id_salt: impl std::hash::Hash, from: &mut Option<AudioSource>, none: &str, hint: &str, outlets: impl IntoIterator<Item = &'a Outlet> + Clone) -> Response {
    let before = *from;
    let names = from.map(|from| outlets.clone().into_iter().map(|o| o.names_to(from)).find(|names| !names.is_empty()).unwrap_or_default());
    let text = names.as_ref().map_or(none.into(), |names| short(names));
    let mut response = widgets::Dropdown::new(id_salt).show(ui, text, |ui| {
        widgets::menu_value(ui, from, None, none);
        if let Some(picked) = rows(ui, outlets, *from) {
            *from = Some(picked);
        }
    });
    if *from != before {
        response.mark_changed();
    }
    let place = names.map_or(String::new(), |names| format!("\nFrom {}", names.join(" › ")));
    response.on_hover_text(format!("{hint}{place}"))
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
