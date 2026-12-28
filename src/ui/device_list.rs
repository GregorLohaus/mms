//! The list a device is added from, where a chain's + is clicked, or put in another's place from, where
//! that one's name is: the devices that fit there, mms's own and the plugins, by kind. What is typed
//! finds them; a click, or Enter, picks one.

use eframe::egui::{self, Key, Ui};

use super::devices::Slot;
use super::widgets;
use crate::config::DeviceSort;
use crate::model::{ChainKind, Device, DeviceKind, PluginFormat, Uid, fits};
use crate::plugin::PluginInfo;
use crate::session::Session;

const WIDTH: f32 = 400.0;
/// How tall the list grows before it scrolls.
const LIST_H: f32 = 420.0;

/// Where a device would go: the kinds in its chain, what that takes, and its place in it.
pub struct Offer<'a> {
    pub kinds: &'a [DeviceKind],
    pub chain: ChainKind,
    pub slot: Slot,
    /// The device it would take the place of, one of its kind.
    pub instead: Option<&'a Device>,
    /// Whether it is on the master, whose picture no plugin works on.
    pub master: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Choice {
    Own(&'static str),
    Plugin(PluginInfo),
}

impl Choice {
    fn name(&self) -> &str {
        match self {
            Choice::Own(name) => name,
            Choice::Plugin(info) => &info.name,
        }
    }

    fn maker(&self) -> &str {
        match self {
            Choice::Own(_) => "",
            Choice::Plugin(info) => &info.vendor,
        }
    }

    fn format(&self) -> &'static str {
        match self {
            Choice::Own(_) => "",
            Choice::Plugin(info) => info.format.label(),
        }
    }

    /// Whether each word typed is in its name, its maker's or its format's.
    fn found_by(&self, typed: &str) -> bool {
        let text = format!("{} {} {}", self.name(), self.maker(), self.format()).to_lowercase();
        typed.to_lowercase().split_whitespace().all(|word| text.contains(word))
    }
}

/// Whose devices are listed.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum Whose {
    #[default]
    All,
    Own,
    Plugins,
}

/// What the list was narrowed down to, kept while mms runs but for what was typed.
#[derive(Clone, Default)]
struct Narrowed {
    typed: String,
    whose: Whose,
    kind: Option<DeviceKind>,
    /// Which of those found the arrow keys are on.
    at: usize,
    /// Whether the search field has yet to take the keyboard, which it can't while the list opens.
    focus: bool,
}

/// The devices that fit, a group for each kind and for mms's own and the plugins, in the order `sort`
/// says within it.
fn groups(offer: &Offer<'_>, plugins: &[PluginInfo], sort: DeviceSort) -> Vec<(DeviceKind, bool, Vec<Choice>)> {
    let mut groups = Vec::new();
    let goes = |kind: &DeviceKind| match offer.instead {
        Some(device) => device.kind == *kind,
        None => fits(offer.kinds, offer.chain, offer.slot.1, *kind, None),
    };
    for kind in DeviceKind::ALL.into_iter().filter(goes) {
        // A parallel chain can't hold a device with chains of its own.
        let nests = |name: &str| offer.slot.0.is_some() && Device::create(name, Uid(0)).is_some_and(|d| d.output_capacity() > 0);
        let own = Device::catalog(kind).iter().filter(|n| !nests(n)).map(|n| Choice::Own(n)).collect();
        let runs = |p: &&PluginInfo| p.kind() == kind && !(offer.master && p.format == PluginFormat::Ofx);
        let external = plugins.iter().filter(runs).cloned().map(Choice::Plugin).collect();
        groups.extend([(kind, false, own), (kind, true, external)]);
    }
    for (_, _, list) in &mut groups {
        let list: &mut Vec<Choice> = list;
        list.sort_by_cached_key(|c| {
            let first = match sort {
                DeviceSort::Name => String::new(),
                DeviceSort::Maker => c.maker().to_lowercase(),
                DeviceSort::Format => c.format().to_string(),
            };
            (first, c.name().to_lowercase(), c.format())
        });
    }
    groups
}

enum Row<'a> {
    Heading(String),
    Choice(&'a Choice),
}

/// Lists what can go where `offer` says, `opened` as it opens. Gives what was picked.
pub fn show(ui: &mut Ui, offer: &Offer<'_>, opened: bool, session: &mut Session) -> Option<Choice> {
    let key = egui::Id::new("device_list");
    let mut now: Narrowed = ui.data(|d| d.get_temp(key)).unwrap_or_default();
    if opened {
        (now.typed, now.at, now.focus) = (String::new(), 0, true);
    }
    let sort = crate::config::settings().device_sort;
    let groups = groups(offer, &session.plugin_list, sort);
    let mut kinds: Vec<DeviceKind> = groups.iter().map(|g| g.0).collect();
    kinds.dedup();
    let kind = now.kind.filter(|k| kinds.contains(k));
    let mut picked = None;
    ui.set_width(WIDTH);
    widgets::table(ui, |table| {
        match offer.instead {
            Some(device) => {
                table.name("Devices to put in its place");
                table.heading(&format!("In place of {}", device.name));
            }
            None => table.name("Devices to add"),
        }
        table.line(|ui| {
            let field = widgets::text_field(ui, &mut now.typed, "Search devices");
            now.focus &= !field.has_focus();
            if now.focus {
                field.request_focus();
            }
            if field.changed() {
                now.at = 0;
            }
        });
        table.line(|ui| {
            widgets::columns(ui, 3, |ui, k| {
                let (whose, label) = [(Whose::All, "All"), (Whose::Own, "Built-in"), (Whose::Plugins, "External")][k];
                if widgets::fill_segment(ui, now.whose == whose, label).clicked() {
                    (now.whose, now.at) = (whose, 0);
                }
            });
        });
        if kinds.len() > 1 {
            table.line(|ui| {
                widgets::columns(ui, kinds.len() + 1, |ui, k| {
                    let this = k.checked_sub(1).map(|k| kinds[k]);
                    if widgets::fill_segment(ui, kind == this, this.map_or("Every kind", DeviceKind::label)).clicked() {
                        (now.kind, now.at) = (this, 0);
                    }
                });
            });
        }
        table.row("Sort by", |ui| {
            widgets::columns(ui, DeviceSort::ALL.len(), |ui, k| {
                let this = DeviceSort::ALL[k];
                if widgets::fill_segment(ui, sort == this, this.label()).clicked() {
                    crate::config::edit_settings(|c| c.device_sort = this);
                }
            });
        });
        let mut rows = Vec::new();
        let mut found = Vec::new();
        for (of, external, list) in &groups {
            let listed = kind.is_none_or(|k| k == *of) && now.whose != if *external { Whose::Own } else { Whose::Plugins };
            let list: Vec<&Choice> = list.iter().filter(|c| listed && c.found_by(&now.typed)).collect();
            if !list.is_empty() {
                rows.push(Row::Heading(format!("{} · {}", of.label(), if *external { "External" } else { "Built-in" })));
                rows.extend(list.iter().map(|c| Row::Choice(c)));
                found.extend(list);
            }
        }
        let (up, down, enter) = table.ui().input(|i| (i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown), i.key_pressed(Key::Enter)));
        let last = found.len().saturating_sub(1);
        now.at = if down { now.at + 1 } else if up { now.at.saturating_sub(1) } else { now.at }.min(last);
        if enter {
            picked = found.get(now.at).map(|c| (*c).clone());
        }
        let on = found.get(now.at).copied();
        if rows.is_empty() {
            table.note(if now.typed.is_empty() { "Nothing fits here" } else { "No device is called that" });
        }
        widgets::List::new("devices").up_to(LIST_H).show(table, |table| {
            for row in &rows {
                match row {
                    Row::Heading(text) => table.heading(text),
                    Row::Choice(choice) => {
                        let about: Vec<&str> = [choice.maker(), choice.format()].into_iter().filter(|t| !t.is_empty()).collect();
                        let lit = on.is_some_and(|o| std::ptr::eq(o, *choice));
                        let response = widgets::ListRow::new(choice.name()).detail(about.join(" · ")).selected(lit).show(table);
                        if lit && (up || down) {
                            response.scroll_to_me(None);
                        }
                        if response.clicked() {
                            picked = Some((*choice).clone());
                        }
                    }
                }
            }
        });
        let scanning = session.scanning_plugins;
        if table.button(if scanning { "Scanning plugins…" } else { "Rescan Plugins" }, !scanning).clicked() {
            session.rescan_plugins = true;
        }
    });
    ui.data_mut(|d| d.insert_temp(key, now));
    if picked.is_some() {
        ui.close();
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(name: &str, vendor: &str, format: PluginFormat, instrument: bool) -> PluginInfo {
        PluginInfo { format, id: name.into(), name: name.into(), vendor: vendor.into(), path: Default::default(), instrument }
    }

    #[test]
    fn devices_are_listed_by_kind_then_built_in_and_external_and_sorted() {
        let plugins = [
            plugin("Zebra", "Aaa", PluginFormat::Vst3, true),
            plugin("Dexed", "Digital Suburban", PluginFormat::Vst3, true),
            plugin("Dexed", "Digital Suburban", PluginFormat::Clap, true),
            plugin("Comp", "Bbb", PluginFormat::Clap, false),
            plugin("Look", "Ccc", PluginFormat::Ofx, false),
        ];
        let names = |groups: &[(DeviceKind, bool, Vec<Choice>)], kind, external| -> Vec<String> {
            groups.iter().find(|g| g.0 == kind && g.1 == external).map_or(Vec::new(), |g| g.2.iter().map(|c| format!("{} {}", c.name(), c.format()).trim().to_string()).collect())
        };
        let offer = Offer { kinds: &[], chain: ChainKind::Track, slot: (None, 0), instead: None, master: false };
        let by_name = groups(&offer, &plugins, DeviceSort::Name);
        assert_eq!(names(&by_name, DeviceKind::Instrument, true), ["Dexed CLAP", "Dexed VST3", "Zebra VST3"]);
        assert_eq!(names(&groups(&offer, &plugins, DeviceSort::Maker), DeviceKind::Instrument, true)[0], "Zebra VST3");
        let own = names(&by_name, DeviceKind::Instrument, false);
        assert!(own.is_sorted_by_key(|n| n.to_lowercase()) && own.contains(&"Polysynth".to_string()), "{own:?}");
        assert_eq!(names(&by_name, DeviceKind::VideoFx, true), ["Look OFX"]);
        let master = Offer { master: true, ..offer };
        assert!(names(&groups(&master, &plugins, DeviceSort::Name), DeviceKind::VideoFx, true).is_empty(), "no plugin works on the master's picture");
        let layer = Offer { kinds: &[], chain: ChainKind::Instruments, slot: (Some(crate::model::Branch { source: Uid(1), output: 0 }), 0), instead: None, master: false };
        assert!(!names(&groups(&layer, &plugins, DeviceSort::Name), DeviceKind::Instrument, false).contains(&"Instrument Layer".to_string()), "no layers in a layer");
    }

    #[test]
    fn what_is_typed_finds_a_device_by_its_name_maker_and_format() {
        let dexed = Choice::Plugin(plugin("Dexed", "Digital Suburban", PluginFormat::Clap, true));
        for typed in ["", "dex", "suburban clap", "CLAP dexed"] {
            assert!(dexed.found_by(typed), "{typed}");
        }
        assert!(!dexed.found_by("dexed vst3") && Choice::Own("FM Synth").found_by("fm"));
    }
}
