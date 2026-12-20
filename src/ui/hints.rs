//! The shortcuts that apply, listed along the bottom of the window and of the panels that have their
//! own, and the cell a shortcut is changed in.

use eframe::egui::{self, Rect, Ui, vec2};

use super::{theme, widgets};
use crate::keymap::{self, Action, Scope};

/// What a shortcut's cell shows: its keys, or what to do while it waits for new ones.
fn keys(action: Action) -> String {
    if keymap::capturing() == Some(action) {
        return if keymap::spec(action).gesture.is_some() { "Hold modifiers…".into() } else { "Press keys…".into() };
    }
    let keys = keymap::text(action);
    if keys.is_empty() { "Unbound".into() } else { keys }
}

/// A shortcut's keys in a cell of their own: click to change it, right-click to reset it.
pub fn keycap(ui: &mut Ui, action: Action) -> egui::Response {
    let spec = keymap::spec(action);
    let capturing = keymap::capturing() == Some(action);
    let response = widgets::key_cell(ui, &format!("Change {}'s shortcut", spec.label), &keys(action), capturing);
    if response.clicked() {
        if capturing {
            keymap::cancel_capture();
        } else {
            keymap::begin_capture(action);
        }
    }
    response.context_menu(|ui| {
        if widgets::menu_item(ui, "Reset to Default").clicked() {
            keymap::reset(Some(action));
            ui.close();
        }
    });
    let all = keymap::bindings(action);
    let mut tip = format!("{} · click to change · right-click to reset", spec.label);
    if all.len() > 1 {
        let rest: Vec<String> = all[1..].iter().map(|b| keymap::describe(b, spec.gesture)).collect();
        tip.push_str(&format!("\nAlso {}", rest.join(", ")));
    }
    if capturing {
        tip = if spec.gesture.is_some() {
            "Hold the modifiers to use, then release · Backspace for none · Esc to cancel".into()
        } else {
            "Press the new shortcut · Esc to cancel".into()
        };
    }
    response.on_hover_text(tip)
}

/// Puts cells of these `widths` in rows of `width`, one after another, in `most` rows at most. Where
/// that is too few for all, the last keeps `end` free, even if no cell fits in it then. One wider
/// than a row has that to itself, cut off. Says how many are in each.
fn fill_rows(widths: &[f32], width: f32, most: usize, end: f32) -> Vec<usize> {
    let fill = |end: f32| {
        let (mut rows, mut count, mut x) = (Vec::new(), 0, 0.0);
        for cell in widths {
            if rows.len() + 1 < most && count > 0 && x + cell > width {
                rows.push(count);
                (count, x) = (0, 0.0);
            }
            if rows.len() + 1 == most && x + cell > width - end && (count > 0 || end > 0.0) {
                break;
            }
            count += 1;
            x += cell;
        }
        rows.push(count);
        rows
    };
    let rows = fill(0.0);
    if rows.iter().sum::<usize>() == widths.len() { rows } else { fill(end) }
}

/// The shortcuts of `scope` in the rows of a bar `width` wide, `most` at most, and then those there
/// is no room for.
fn rows(ui: &Ui, scope: Scope, width: f32, most: usize) -> (Vec<Vec<Action>>, Vec<Action>) {
    let mut all = keymap::specs().iter().filter(|s| s.scopes.contains(&scope) && s.works()).map(|s| s.action).collect::<Vec<_>>().into_iter();
    let widths: Vec<f32> = all.clone().map(|a| widgets::shortcut_width(ui, &keys(a), keymap::spec(a).label)).collect();
    let room = width - widgets::heading_width(ui, scope.label());
    let rows = fill_rows(&widths, room, most, widgets::aside_width(ui, &more(widths.len())));
    (rows.into_iter().map(|n| all.by_ref().take(n).collect()).collect(), all.collect())
}

fn more(count: usize) -> String {
    format!("+{count} more")
}

/// How tall the bar of `scope`'s shortcuts is where it is `width` wide and has `most` rows at most.
pub fn height(ui: &Ui, scope: Scope, width: f32, most: usize) -> f32 {
    widgets::rows_height(rows(ui, scope, width, most.max(1)).0.len())
}

/// Parts what is in `rect` from the bar of its shortcuts under it, if they are to show.
pub fn split(ui: &Ui, rect: Rect, scope: Scope) -> (Rect, Option<Rect>) {
    if !keymap::hints() {
        return (rect, None);
    }
    let most = ((rect.height() * 0.2) / theme::ROW_H).floor().clamp(1.0, 3.0) as usize;
    let (above, bar) = rect.split_top_bottom_at_y(rect.bottom() - height(ui, scope, rect.width(), most));
    (above, Some(bar))
}

/// The shortcuts of `scope` in the bar `rect`: the scope's name in a column at the left, then each
/// one's keys and what it does, in as many rows as it is tall.
pub fn bar(ui: &mut Ui, rect: Rect, scope: Scope) {
    let most = (rect.height() / widgets::rows_height(1)).round().max(1.0) as usize;
    let (rows, hidden) = rows(ui, scope, rect.width(), most);
    ui.painter().rect_filled(rect, 0.0, theme::panel_dark());
    // The lines at its sides are those of what it is in, as a bar's are.
    widgets::table_in(ui, ("shortcuts", scope), rect.expand2(vec2(1.0, 0.0)), |table| {
        table.name(&format!("{} shortcuts", scope.label()));
        let title = widgets::heading_width(table.ui(), scope.label());
        table.blocks(2, |row| {
            row.block_of(title, |table| table.heading(scope.label()));
            row.block(|table| {
                for (i, shortcuts) in rows.iter().enumerate() {
                    table.line(|ui| {
                        if i + 1 == rows.len() && !hidden.is_empty() {
                            let list: Vec<String> = hidden.iter().map(|a| format!("{}   {}", keymap::text(*a), keymap::spec(*a).label)).collect();
                            let tip = format!("{}\n\nAll shortcuts are listed and editable in Settings", list.join("\n"));
                            widgets::at_end(ui, |ui| widgets::aside_cell(ui, more(hidden.len())).on_hover_text(tip));
                        }
                        for action in shortcuts {
                            keycap(ui, *action);
                            widgets::aside_cell(ui, keymap::spec(*action).label);
                        }
                    });
                }
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_fill_the_rows_and_leave_room_for_how_many_more_there_are() {
        let widths = [40.0, 40.0, 40.0, 40.0, 40.0];
        assert_eq!(fill_rows(&widths, 200.0, 3, 30.0), [5]);
        assert_eq!(fill_rows(&widths, 100.0, 3, 30.0), [2, 2, 1], "all fit, so nothing is kept free");
        assert_eq!(fill_rows(&widths, 100.0, 2, 30.0), [2, 1]);
        assert_eq!(fill_rows(&widths, 100.0, 1, 10.0), [2]);
        // One wider than a row has that to itself, unless it is the last there is.
        assert_eq!(fill_rows(&[40.0, 300.0, 40.0], 100.0, 3, 30.0), [1, 1, 1]);
        assert_eq!(fill_rows(&[300.0, 300.0, 300.0], 100.0, 2, 30.0), [1, 0]);
        assert_eq!(fill_rows(&[300.0], 100.0, 2, 30.0), [1]);
        assert_eq!(fill_rows(&[], 100.0, 3, 30.0), [0]);
    }
}
