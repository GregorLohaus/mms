//! What a track sends to the returns, as rows its strip in the mixer and its card among its devices
//! show: the same knobs in both.

use super::widgets::{self, Table};
use super::{devices, theme};
use crate::model::{ParamTarget, Track, Uid};
use crate::session::Session;

/// A row for each of the returns `to`: a knob for how much `track` sends there, and a P lit where
/// that is taken before its fader. It is empty for one the track can't send to, as what it sent would
/// come back to it.
pub fn rows(table: &mut Table<'_>, track: &mut Track, to: &[Uid], session: &mut Session) {
    for to in to {
        table.line(|ui| {
            let Some(send) = track.send_mut(*to) else { return };
            let tip = if send.pre { "Taken before the fader, so as loud whatever that does. Click for after it" } else { "Taken after the fader, so turned down with it. Click for before it" };
            widgets::at_end(ui, |ui| {
                ui.add_space(3.0);
                widgets::chip(ui, &mut send.pre, "P", theme::accent()).on_hover_text(tip);
            });
            devices::param_control(ui, track, ParamTarget::Send(*to), session, |ui, param, automated, mods, editable| widgets::knob_cell(ui, param, automated, theme::accent(), mods, editable));
        });
    }
}
