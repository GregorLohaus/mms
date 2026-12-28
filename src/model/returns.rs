//! Return tracks, and what is sent to them. A return has effects and a fader but no clips, notes or
//! input: it plays what the other tracks send to it, each as much as it likes, so one reverb does
//! for all of them. The returns come after all other tracks in the project's list, outside its
//! groups, and are mixed into the master.

use super::{Edge, Flow, Graph, PALETTE, Param, ParamTarget, Project, Track, TrackInput, Uid};

/// How much of a track goes to a return.
#[derive(Clone, PartialEq, Debug)]
pub struct TrackSend {
    /// The return.
    pub to: Uid,
    /// How loud, down to off. It goes by the return's name.
    pub amount: Param,
    /// Taken before the track's fader rather than after it.
    pub pre: bool,
}

impl TrackSend {
    /// As every track has one for each return: off, after the fader.
    pub fn new(to: Uid, name: &str) -> Self {
        Self { to, amount: Param::level(name, Param::OFF), pre: false }
    }

    /// Whether it is as made, so a file needn't tell of it.
    pub fn untouched(&self) -> bool {
        !self.pre && self.amount.value == self.amount.default
    }
}

impl Track {
    /// A return, under the tracks and before the master.
    pub fn new_return(id: Uid, name: impl Into<String>, color: eframe::egui::Color32) -> Self {
        Self { is_return: true, height: 44.0, ..Self::new(id, name, color) }
    }

    /// Whether clips and notes go on it, and it records: not on a group, whose tracks do, nor on a
    /// return.
    pub fn takes_clips(&self) -> bool {
        !self.group && !self.is_return
    }

    /// Why it doesn't, for one that `takes_clips` says no of.
    pub fn no_clips(&self) -> &'static str {
        if self.is_return { "a return takes no clips, notes or input: it plays what is sent to it" } else { "a group takes no clips, notes or input: the tracks in it do" }
    }

    pub fn send(&self, to: Uid) -> Option<&TrackSend> {
        self.sends.iter().find(|s| s.to == to)
    }

    pub fn send_mut(&mut self, to: Uid) -> Option<&mut TrackSend> {
        self.sends.iter_mut().find(|s| s.to == to)
    }

    /// Whether anything can go to the return `to`: its send is up, or something can move it up.
    pub fn sends_to(&self, to: Uid) -> bool {
        let target = ParamTarget::Send(to);
        self.send(to).is_some_and(|s| s.amount.value > 0.0)
            || self.automation.iter().any(|l| l.target == target && !l.points.is_empty())
            || self.modulations(target).next().is_some()
    }
}

impl Project {
    /// Where among the tracks the returns start, or the end where there are none.
    pub fn first_return(&self) -> usize {
        self.tracks.iter().position(|t| t.is_return).unwrap_or(self.tracks.len())
    }

    /// What a new track is called when nobody says.
    pub fn next_track_name(&self) -> String {
        format!("Track {}", self.first_return() + 1)
    }

    /// Which track a clip dropped on the one at `track` goes on: that, or a new one called `name`,
    /// in a group dropped on and else at the end of the tracks.
    pub fn track_for_clip(&mut self, track: Option<usize>, name: &str) -> usize {
        let on = track.and_then(|t| self.tracks.get(t));
        match (track, on) {
            (Some(index), Some(t)) if t.takes_clips() => index,
            (_, on) => {
                let group = on.filter(|t| t.group).map(|t| t.id);
                let id = self.add_track_in(name, group);
                self.track_index(id).unwrap_or(0)
            }
        }
    }

    pub fn returns(&self) -> &[Track] {
        &self.tracks[self.first_return()..]
    }

    /// Adds a return after those there are; without a name, called by its number among them.
    pub fn add_return(&mut self, name: Option<String>) -> Uid {
        let id = self.new_id();
        let count = self.returns().len();
        let color = PALETTE[self.tracks.len() % PALETTE.len()];
        self.tracks.push(Track::new_return(id, name.unwrap_or_else(|| format!("Return {}", count + 1)), color));
        self.fit_routing();
        id
    }

    /// Which tracks feed which: each one's output into its group or the master, which come first
    /// and in the tracks' order, then the sends, and what is taken of a track for another's input, a
    /// key or to follow or draw. The nodes are the tracks by index, and after them the master. A send
    /// that is off is loose, as nothing goes along it, and so is an input that isn't let through.
    pub fn graph(&self) -> Graph {
        let mut graph = self.outputs();
        for (i, t) in self.tracks.iter().enumerate() {
            for (k, send) in t.sends.iter().enumerate() {
                let Some(to) = self.track_index(send.to) else { continue };
                graph.edges.push(Edge { firm: t.sends_to(send.to), ..Edge::new(i, to, Flow::Send(k)) });
            }
        }
        for (i, t) in self.tracks.iter().enumerate() {
            if let TrackInput::Source(source) = t.input
                && let Some(from) = self.source_track(source)
            {
                graph.edges.push(Edge { firm: t.monitor.hears(t.arm, false, false), ..Edge::new(from, i, Flow::Input) });
            }
            for (k, d) in t.devices.iter().enumerate().filter(|(_, d)| !d.draws_sound()) {
                let Some(from) = d.sidechain.and_then(|key| self.source_track(key)).filter(|from| *from != i) else { continue };
                graph.edges.push(Edge { firm: false, met: t.devices[k].meets_key(), ..Edge::new(from, i, Flow::Key(k)) });
            }
        }
        for (i, t) in self.tracks.iter().chain(std::iter::once(&self.master)).enumerate() {
            for (k, (.., from)) in t.ears().enumerate() {
                let Some(from) = from.and_then(|source| self.source_track(source)) else { continue };
                graph.edges.push(Edge { firm: false, ..Edge::new(from, i, Flow::Ear(k)) });
            }
        }
        graph
    }

    fn outputs(&self) -> Graph {
        let mut graph = Graph::new(self.tracks.len() + 1);
        graph.edges = (0..self.tracks.len()).map(|i| Edge::new(i, self.group_of(i).unwrap_or(self.tracks.len()), Flow::Output)).collect();
        graph
    }

    /// Where among the tracks the group is that the one at `index` is in.
    fn group_of(&self, index: usize) -> Option<usize> {
        let parent = self.tracks[index].parent?;
        self.track_index(parent).filter(|g| *g != index && self.tracks[*g].group)
    }

    /// What is heard along each edge of `graph`, which is this project's: by which tracks are muted
    /// or soloed, a group with all that is in it. A track in a muted group plays on into that, which
    /// itself goes nowhere: so what listens in on the group hears it as it does a muted track.
    pub fn heard_along(&self, graph: &Graph) -> Vec<bool> {
        let ways = self.ways_out();
        // The master is neither.
        let within = |is: fn(&Track) -> bool| -> Vec<bool> { ways.iter().map(|way| way.iter().any(|i| is(&self.tracks[*i]))).chain([false]).collect() };
        let own: Vec<bool> = self.tracks.iter().map(|t| t.mute).chain([false]).collect();
        let muted = within(|t| t.mute);
        let mut heard = graph.heard(&own, &within(|t| t.solo));
        heard.iter_mut().zip(&graph.edges).for_each(|(heard, e)| *heard &= e.flow == Flow::Output || !muted[e.from]);
        heard
    }

    /// Of each track, itself and the groups it goes through to the master.
    fn ways_out(&self) -> Vec<Vec<usize>> {
        let groups: Vec<Option<usize>> = (0..self.tracks.len()).map(|i| self.group_of(i)).collect();
        (0..self.tracks.len()).map(|i| std::iter::successors(Some(i), |i| groups[*i]).take(self.tracks.len()).collect()).collect()
    }

    /// Whether each track's output is heard in the mix.
    pub fn audible(&self) -> Vec<bool> {
        let heard = self.heard_along(&self.graph());
        self.ways_out().iter().map(|way| way.iter().all(|i| heard[*i])).collect()
    }

    /// Sees to it that every track has a send for each return, in their order and by their names,
    /// but where what it sends would come back to it: with that go its lanes and what modulators
    /// moved it. And that no input or key is of something gone, or comes round (see `fit_sources`).
    /// Done after every change, so nothing can go round in a loop.
    pub fn fit_routing(&mut self) {
        let first = self.first_return();
        let returns: Vec<(Uid, String)> = self.returns().iter().map(|t| (t.id, t.name.clone())).collect();
        // What is sent goes on being, the first of any that make a loop.
        let mut graph = self.outputs();
        for (i, t) in self.tracks.iter().enumerate() {
            for k in (0..returns.len()).filter(|k| t.sends_to(returns[*k].0)) {
                graph.join(Edge::new(i, first + k, Flow::Send(k)));
            }
        }
        self.fit_sources(&mut graph);
        let feeds: Vec<Vec<bool>> = (0..returns.len()).map(|k| graph.reached(first + k)).collect();
        let fitting: Vec<Vec<usize>> = (0..self.tracks.len()).map(|i| (0..returns.len()).filter(|k| !feeds[*k][i]).collect()).collect();
        for (t, fitting) in self.tracks.iter_mut().zip(fitting) {
            let wanted = || fitting.iter().map(|k| &returns[*k]);
            if !t.sends.iter().map(|s| (s.to, &s.amount.name)).eq(wanted().map(|(id, name)| (*id, name))) {
                let mut had = std::mem::take(&mut t.sends);
                t.sends = wanted()
                    .map(|(id, name)| match had.iter().position(|s| s.to == *id) {
                        Some(k) => {
                            let mut send = had.swap_remove(k);
                            send.amount.name.clone_from(name);
                            send
                        }
                        None => TrackSend::new(*id, name),
                    })
                    .collect();
            }
            let there = |target: ParamTarget| !matches!(target, ParamTarget::Send(to) if !t.sends.iter().any(|s| s.to == to));
            t.automation.retain(|l| there(l.target));
            t.devices.iter_mut().flat_map(|d| &mut d.modulators).for_each(|m| m.targets.retain(|t| there(t.target)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::model::{AudioSource, AutomationPoint, Device, Modulator};
    use crate::session::Selection;

    fn names(p: &Project) -> String {
        p.tracks.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(" ")
    }

    /// Two tracks, the one in a group, and two returns.
    fn project() -> (Project, [Uid; 5]) {
        let mut p = Project::empty();
        let drums = p.add_track("Drums");
        let keys = p.add_track("Keys");
        let group = p.group_tracks(&[drums]).unwrap();
        let reverb = p.add_return(Some("Reverb".into()));
        let delay = p.add_return(Some("Delay".into()));
        (p, [drums, keys, group, reverb, delay])
    }

    fn send(p: &mut Project, from: Uid, to: Uid, db: f32) {
        let send = p.track_mut(from).unwrap().send_mut(to).expect("there is a send");
        send.amount.value = send.amount.normalize(db);
        p.fit_routing();
    }

    #[test]
    fn returns_stay_after_the_tracks_whatever_is_done_to_them() {
        let (mut p, [drums, keys, group, reverb, delay]) = project();
        assert_eq!(names(&p), "Group 1 Drums Keys Reverb Delay");
        p.add_track("Bass");
        assert_eq!((names(&p).as_str(), p.next_track_name().as_str()), ("Group 1 Drums Keys Bass Reverb Delay", "Track 5"));
        p.add_group("Synths", None);
        assert_eq!(p.first_return(), 5);
        // They aren't grouped, nor put between tracks; a track dropped among them is the last one.
        assert!(!p.move_into(reverb, Some(group)) && !p.move_tracks(&[reverb], Some(keys), None) && !p.move_tracks(&[reverb], None, Some(group)));
        assert_eq!(p.group_tracks(&[reverb, delay]), None);
        assert!(p.move_tracks(&[drums], Some(delay), None));
        assert_eq!(names(&p), "Group 1 Keys Bass Synths Drums Reverb Delay");
        assert!(!p.shift_track(drums, false) && !p.shift_track(reverb, true), "neither goes past where they meet");
        // Among themselves they move, and each track's sends with them.
        assert!(p.shift_track(delay, true) && p.track(keys).unwrap().sends.iter().map(|s| s.to).eq([delay, reverb]));
        assert!(p.move_tracks(&[delay], None, None));
        assert_eq!(names(&p), "Group 1 Keys Bass Synths Drums Reverb Delay");
        // As one put together with someone else's comes in.
        p.tracks.rotate_right(1);
        p.tidy();
        assert_eq!(p.returns().iter().map(|t| t.id).collect::<Vec<_>>(), [delay, reverb]);
        // A clip dropped on one goes on a new track.
        let at = p.track_for_clip(p.track_index(reverb), "Loop");
        assert_eq!((at, p.tracks[at].name.as_str(), p.tracks[at].takes_clips()), (5, "Loop", true));
    }

    #[test]
    fn every_track_has_a_send_for_each_return_but_where_it_would_come_back() {
        let (mut p, [drums, keys, group, reverb, delay]) = project();
        let to = |p: &Project, from: Uid| p.track(from).unwrap().sends.iter().map(|s| s.to).collect::<Vec<_>>();
        for t in [drums, keys, group] {
            assert_eq!(to(&p, t), [reverb, delay]);
            assert!(p.track(t).unwrap().sends.iter().all(TrackSend::untouched));
        }
        assert_eq!((to(&p, reverb), to(&p, delay)), (vec![delay], vec![reverb]), "either may send to the other");
        send(&mut p, delay, reverb, -6.0);
        assert_eq!((to(&p, reverb), to(&p, delay)), (vec![], vec![reverb]), "but not both");
        // Through a third it comes back too; automation alone sends as well.
        let chorus = p.add_return(Some("Chorus".into()));
        let lane = p.track_mut(reverb).unwrap().ensure_lane(ParamTarget::Send(chorus));
        p.track_mut(reverb).unwrap().automation[lane].points.push(AutomationPoint::new(0.0, 0.5));
        p.fit_routing();
        assert_eq!((to(&p, chorus), to(&p, delay), to(&p, reverb)), (vec![], vec![reverb, chorus], vec![chorus]));
        // Off again, the way is free.
        p.track_mut(reverb).unwrap().automation.clear();
        send(&mut p, delay, reverb, Param::OFF);
        assert_eq!((to(&p, reverb), to(&p, chorus)), (vec![delay, chorus], vec![reverb, delay]));
        // Each goes by its return's name.
        p.track_mut(delay).unwrap().name = "Echo".into();
        p.fit_routing();
        assert_eq!(p.track(keys).unwrap().param_label(ParamTarget::Send(delay)), "Send · Echo");
        // Two people who made one each: the first in the tracks' order counts, for everyone.
        for (from, to) in [(delay, reverb), (reverb, delay)] {
            let t = p.track_mut(from).unwrap();
            t.sends = vec![TrackSend { amount: Param::level("", 0.0), ..TrackSend::new(to, "") }];
        }
        p.fit_routing();
        assert_eq!((to(&p, reverb), to(&p, delay)), (vec![delay, chorus], vec![chorus]));
        let fitted = p.clone();
        p.fit_routing();
        assert!(p == fitted, "done again, it changes nothing");
    }

    #[test]
    fn a_return_goes_with_what_is_sent_to_it_and_comes_back_with_it_in_one_step() {
        let (mut p, [drums, keys, _, reverb, delay]) = project();
        let mut selection = Selection::default();
        let id = p.new_id();
        p.track_mut(keys).unwrap().insert_device(Device::create("EQ", id).unwrap());
        let mut history = History::start(&p, &selection, "Start");
        send(&mut p, drums, reverb, -12.0);
        history.commit(&mut p, &selection, false, None);
        p.track_mut(drums).unwrap().send_mut(reverb).unwrap().pre = true;
        send(&mut p, keys, delay, -3.0);
        history.commit(&mut p, &selection, false, None);
        let t = p.track_mut(keys).unwrap();
        for to in [reverb, delay] {
            let lane = t.ensure_lane(ParamTarget::Send(to));
            t.automation[lane].points.push(AutomationPoint::new(4.0, 0.75));
        }
        let mut modulator = Modulator::new(4.0);
        modulator.set_amount(ParamTarget::Send(reverb), 0.5);
        modulator.set_amount(ParamTarget::Volume, 0.25);
        t.devices[0].add_modulator(modulator);
        history.commit(&mut p, &selection, false, None);
        let before = p.clone();
        p.remove_track(reverb);
        let t = p.track(keys).unwrap();
        assert_eq!(t.automation.iter().map(|l| l.target).collect::<Vec<_>>(), [ParamTarget::Send(delay)]);
        assert_eq!(t.devices[0].modulators.last().unwrap().targets.iter().map(|t| t.target).collect::<Vec<_>>(), [ParamTarget::Volume]);
        assert!(p.tracks.iter().all(|t| t.send(reverb).is_none()));
        let steps = history.entries().len();
        history.commit(&mut p, &selection, false, None);
        assert_eq!(history.entries().len(), steps + 1);
        history.undo(&mut p, &mut selection);
        assert!(p == before, "all of it is back");
        history.redo(&mut p, &mut selection);
        assert!(p.track(reverb).is_none() && p.track(keys).unwrap().send(reverb).is_none());
        let labels: Vec<&str> = history.entries().iter().map(|e| e.label.as_str()).collect();
        assert_eq!(labels[1..3], ["Send", "Send Before or After Fader"], "{labels:?}");
        let id = p.add_return(None);
        history.commit(&mut p, &selection, false, None);
        assert_eq!(history.entries().last().unwrap().label, "Add Return");
        p.remove_track(id);
        history.commit(&mut p, &selection, false, None);
        assert_eq!(history.entries().last().unwrap().label, "Delete Return");
    }

    #[test]
    fn a_duplicated_track_sends_as_its_original_does() {
        let (mut p, [drums, _, _, reverb, delay]) = project();
        send(&mut p, drums, reverb, -12.0);
        p.track_mut(drums).unwrap().send_mut(reverb).unwrap().pre = true;
        p.track_mut(drums).unwrap().ensure_lane(ParamTarget::Send(delay));
        let copy = p.duplicate_tracks(&[drums])[0];
        let (a, b) = (p.track(drums).unwrap(), p.track(copy).unwrap());
        assert!(a.sends == b.sends && b.automation[0].target == ParamTarget::Send(delay));
        // A return's copy is one more return, sending on as it does, with nothing sent to it yet.
        send(&mut p, reverb, delay, -6.0);
        let copy = p.duplicate_tracks(&[reverb])[0];
        assert_eq!(p.returns().iter().map(|t| t.id).collect::<Vec<_>>(), [reverb, copy, delay]);
        assert!(p.track(copy).unwrap().sends_to(delay) && p.track(drums).unwrap().send(copy).unwrap().untouched());
    }

    #[test]
    fn a_return_takes_audio_effects_only() {
        let (mut p, [_, keys, _, reverb, _]) = project();
        let names = ["Polysynth", "EQ", "Compressor"];
        for name in names {
            let id = p.new_id();
            p.track_mut(keys).unwrap().insert_device(Device::create(name, id).unwrap());
        }
        let ids = p.track(keys).unwrap().devices.iter().map(|d| d.id).collect();
        let board = p.track(keys).unwrap().copy_devices(&ids).unwrap();
        assert_eq!(p.paste_devices(reverb, &board, None).len(), 2, "the synth stays behind");
        assert_eq!(p.track(reverb).unwrap().devices.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), names[1..]);
        assert!(!p.track(reverb).unwrap().takes_clips());
    }

    #[test]
    fn a_soloed_track_is_heard_with_its_returns() {
        let (mut p, [drums, keys, group, reverb, delay]) = project();
        send(&mut p, drums, reverb, 0.0);
        send(&mut p, reverb, delay, 0.0);
        let heard = |p: &Project| p.tracks.iter().zip(p.audible()).filter(|(_, heard)| *heard).map(|(t, _)| t.id).collect::<Vec<_>>();
        assert_eq!(heard(&p).len(), 5);
        p.track_mut(drums).unwrap().solo = true;
        assert_eq!(heard(&p), [group, drums, reverb, delay]);
        p.track_mut(drums).unwrap().solo = false;
        p.track_mut(group).unwrap().solo = true;
        assert_eq!(heard(&p), [group, drums, reverb, delay], "a group with what is in it");
        p.track_mut(group).unwrap().solo = false;
        p.track_mut(delay).unwrap().solo = true;
        assert_eq!(heard(&p), [delay], "a return alone, though what feeds it still does");
        let graph = p.graph();
        let along = p.heard_along(&graph);
        let open: Vec<_> = graph.edges.iter().zip(along).filter(|(e, open)| *open && e.firm && matches!(e.flow, Flow::Send(_))).map(|(e, _)| (p.tracks[e.from].id, p.tracks[e.to].id)).collect();
        assert_eq!(open, [(drums, reverb), (reverb, delay)]);
        p.track_mut(delay).unwrap().solo = false;
        p.track_mut(group).unwrap().mute = true;
        assert_eq!(heard(&p), [keys, reverb, delay]);
        // What keys a device is no way to hear one.
        let id = p.new_id();
        let mut ducker = Device::create("Ducker", id).unwrap();
        ducker.sidechain = Some(AudioSource::Track(drums));
        p.track_mut(keys).unwrap().insert_device(ducker);
        assert_eq!(heard(&p), [keys, reverb, delay]);
    }
}
