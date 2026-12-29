//! The windows that plugins' editors are in: mms's own, with the header the editors of mms's devices have.
//! What the plugin draws is a window of the system's inside mms's, which is always on top of what mms
//! draws. So whatever of mms's is over it, another window, a menu or a tip, is cut out of it (`put`).

use eframe::egui::{self, LayerId, Order, Rect, Sense, vec2};

use super::{theme, widgets, window};
use crate::model::{Project, Uid};
use crate::plugin::{Place, Plugins};
use crate::session::Session;

/// What is left free around what the plugin draws, for the window's own lines.
const LINE: f32 = 1.0;

/// Where a plugin's editor goes, as the windows were drawn.
pub struct Drawn {
    device: Uid,
    layer: LayerId,
    /// All of it, and what of that is in sight; none while its window is collapsed.
    at: Option<(Rect, Rect)>,
}

fn id_of(device: Uid) -> egui::Id {
    egui::Id::new(("plugin_window", device))
}

/// Whether an edge or a corner of the window in `layer` is being dragged, to resize it.
fn resizing(ctx: &egui::Context, layer: LayerId) -> bool {
    // As egui names them.
    let edges = egui::Id::new(layer).with("edge_drag");
    let names = ["left", "right", "top", "bottom", "left_top", "right_top", "left_bottom", "right_bottom"];
    ctx.dragged_id().is_some_and(|dragged| names.iter().any(|name| edges.with(name) == dragged))
}

/// Draws the windows. What the plugins draw is only put into them once all else is drawn, by `put`.
pub fn show(ctx: &egui::Context, project: &mut Project, session: &mut Session, plugins: &mut Plugins) -> Vec<Drawn> {
    // A press that egui hears of was on what mms draws.
    if ctx.input(|i| i.pointer.any_pressed()) {
        plugins.take_keyboard();
    }
    if let Some(device) = plugins.take_clicked() {
        ctx.move_to_top(LayerId::new(Order::Middle, id_of(device)));
        session.editor_focus = Some(device);
        widgets::leave(ctx);
    }
    let scale = ctx.pixels_per_point();
    let mut drawn = Vec::new();
    for (device, (w, h), resizable) in plugins.editors_inside() {
        let found = project.track_of_device(device).and_then(|t| t.devices.iter().find(|d| d.id == device).map(|d| (t.id, format!("{} · {}", d.name, t.name))));
        let Some((on, title)) = found else {
            plugins.close_editor(device);
            continue;
        };
        let (id, layer) = (id_of(device), LayerId::new(Order::Middle, id_of(device)));
        let size = vec2(w as f32, h as f32) / scale + 2.0 * vec2(LINE, LINE);
        let midi = session.midi_device == Some(device);
        let mut standing = session.standing.get(&(device, None)).copied().unwrap_or_default();
        let resizing = resizable && !standing.collapsed && resizing(ctx, layer);
        let (mut keep, mut at, mut asked) = (true, None, None);
        let mut shown = window::fitted(ctx, id, &title, standing).default_pos(ctx.content_rect().center() - size / 2.0);
        if resizing {
            // Larger than it is too: the plugin follows.
            shown = shown.max_size(window::room(ctx).size());
        }
        shown.show(ctx, |ui| {
            widgets::table(ui, |table| {
                let close = window::header(table, &title, Some(&mut standing), |ui| {
                    let tip = if midi { "Live MIDI plays this device" } else { "Click to play this device from MIDI, as clicking the window does" };
                    // The master takes no notes.
                    if on != project.master.id && widgets::segment_in(ui, midi, "MIDI", theme::accent()).on_hover_text(tip).clicked() {
                        session.editor_focus = Some(device);
                    }
                    // Where it leaves room for the title.
                    if ui.available_width() > 340.0
                        && let Some(track) = project.track_mut(on)
                    {
                        super::presets::cycler(ui, track, device, session);
                    }
                });
                keep = !close;
                let ui = table.ui();
                if ui.rect_contains_pointer(ui.max_rect()) && ui.input(|i| i.pointer.any_pressed()) {
                    session.editor_focus = Some(device);
                }
                if standing.collapsed {
                    return;
                }
                asked = resizing.then(|| ui.available_rect_before_wrap().size());
                let inner = ui.max_rect().shrink(LINE);
                // The bars of one larger than its window are beside it, as over it they would be under what the
                // plugin draws. It is only scrolled by those: the wheel is the plugin's.
                if (ui.available_rect_before_wrap().size() - size).min_elem() < -0.5 {
                    ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                }
                window::fitted_body(table, id, |table| {
                    let (rect, _) = table.ui().allocate_exact_size(size, Sense::hover());
                    at = Some((rect.shrink(LINE), rect.shrink(LINE).intersect(table.ui().clip_rect()).intersect(inner)));
                });
            });
        });
        // Asked for once: the plugin may have made it another size, which it keeps then.
        let key = id.with("asked");
        let before = ctx.data(|d| d.get_temp::<(u32, u32)>(key));
        match asked.map(|size| ((size - 2.0 * vec2(LINE, LINE)) * scale).max(vec2(1.0, 1.0)).round()) {
            Some(size) => {
                let size = (size.x as u32, size.y as u32);
                if before.unwrap_or((w, h)) != size {
                    plugins.resize_editor(device, size.0, size.1);
                }
                ctx.data_mut(|d| d.insert_temp(key, size));
            }
            None if before.is_some() => ctx.data_mut(|d| d.remove::<(u32, u32)>(key)),
            None => {}
        }
        session.stand_editor(device, None, standing);
        if keep {
            drawn.push(Drawn { device, layer, at });
        } else {
            plugins.close_editor(device);
        }
    }
    drawn
}

/// What is drawn over the layer `under`: the windows, menus and tips in the layers above it.
fn over(ctx: &egui::Context, under: LayerId) -> Vec<Rect> {
    ctx.memory(|m| {
        // Within an order from the back to the front; the orders themselves are only sorted between frames.
        let rank = |layer: LayerId| m.layer_ids().position(|l| l == layer).map(|i| (layer.order, i));
        let below = rank(under);
        let areas = m.areas();
        m.layer_ids().filter(|l| *l != under && rank(*l) > below && areas.is_visible(l)).filter_map(|l| m.area_rect(l.id)).filter(|r| r.is_positive()).collect()
    })
}

/// Puts the plugins' editors where the windows were `drawn`, and cuts out of them what is over them.
pub fn put(ctx: &egui::Context, drawn: Vec<Drawn>, plugins: &mut Plugins) {
    let scale = ctx.pixels_per_point();
    let pixels = |r: Rect| [r.left(), r.top(), r.right(), r.bottom()].map(|v| (v * scale).round() as i32);
    for Drawn { device, layer, at } in drawn {
        let place = at.filter(|(_, shown)| shown.is_positive()).map(|(all, shown)| {
            let over: Vec<Rect> = over(ctx, layer).into_iter().filter(|r| r.intersects(shown)).collect();
            if !over.is_empty() {
                // egui doesn't tell this frame that one of them has gone, only the next.
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
            let [left, top, ..] = pixels(all);
            Place { at: (left, top), shown: pixels(shown), over: over.into_iter().map(pixels).collect() }
        });
        plugins.place_editor(device, place);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    fn area(ctx: &egui::Context, order: Order, name: &str, at: Rect) -> LayerId {
        let id = egui::Id::new(name);
        egui::Area::new(id).order(order).fixed_pos(at.min).show(ctx, |ui| ui.allocate_exact_size(at.size(), Sense::hover()));
        LayerId::new(order, id)
    }

    #[test]
    fn a_click_on_a_plugin_closes_what_is_open_over_the_window() {
        let ctx = egui::Context::default();
        let frame = |events: Vec<egui::Event>, leave: bool| {
            let mut open = false;
            let _ = ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let opener = ui.button("Settings");
                    open = widgets::panel(&opener, egui::Id::new("settings"), widgets::Opener::Below, |ui| ui.label("In it")).is_some();
                });
                if leave {
                    widgets::leave(ctx);
                }
            });
            open
        };
        let at = pos2(20.0, 15.0);
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(vec![egui::Event::PointerMoved(at)], false);
        frame(vec![button(true)], false);
        frame(vec![button(false)], false);
        assert!(frame(Vec::new(), false), "it stays open by itself");
        frame(Vec::new(), true);
        frame(Vec::new(), false);
        assert!(!frame(Vec::new(), false));
    }

    #[test]
    fn what_is_over_a_plugins_window_is_cut_out_of_it_and_what_is_under_it_is_not() {
        let ctx = egui::Context::default();
        let at = |x: f32| Rect::from_min_size(pos2(x, 10.0), vec2(50.0, 40.0));
        let mut found = Vec::new();
        // The first frames find their places.
        for raise in [None, None, Some("under"), None, None] {
            let _ = ctx.run(Default::default(), |ctx| {
                // Drawn first, and still over the rest.
                let menu = area(ctx, Order::Foreground, "menu", at(300.0));
                let under = area(ctx, Order::Middle, "under", at(0.0));
                let window = area(ctx, Order::Middle, "window", at(100.0));
                area(ctx, Order::Middle, "above", at(200.0));
                if raise.is_some() {
                    ctx.move_to_top(under);
                }
                let mut over = over(ctx, window);
                over.sort_by(|a, b| a.left().total_cmp(&b.left()));
                found.push(over);
                assert!(super::over(ctx, menu).is_empty());
            });
        }
        assert_eq!(found[1], [at(200.0), at(300.0)]);
        assert_eq!(found[4], [at(0.0), at(200.0), at(300.0)], "the one brought to the front is over it now");
        // One that has gone is not over it any more.
        let mut left = Vec::new();
        for _ in 0..3 {
            let _ = ctx.run(Default::default(), |ctx| {
                let window = area(ctx, Order::Middle, "window", at(100.0));
                left = over(ctx, window);
            });
        }
        assert!(left.is_empty(), "{left:?}");
    }
}
