//! How sound goes from track to track: each one's output into its group or the master, what it
//! sends to returns, what it takes of another's for its input, what keys its devices and what those
//! follow or draw. It is all one graph, so in what order the tracks play, what is heard of each and
//! how long each waits for the others are worked out in one place, for every way one feeds another:
//! another way is another `Flow`.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// Which way sound goes along an edge.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Flow {
    /// A track's output into its group or the master.
    Output,
    /// What a track sends to a return: which of its sends.
    Send(usize),
    /// What a track has of another for its input.
    Input,
    /// What keys a device: which of those of the track it goes to. It can be something on that track
    /// itself, which plays before the device then (see `Track::turns`).
    Key(usize),
    /// What an Audio modulator follows or a Visualizer draws: which of those on the track it goes to
    /// (see `Track::ears`). It can be something on that track itself.
    Ear(usize),
}

impl Flow {
    /// Whether it listens in on a node, which is heard or isn't by where it goes itself.
    fn listens(self) -> bool {
        matches!(self, Flow::Input | Flow::Key(_) | Flow::Ear(_))
    }
}

/// Sound going from one node to another.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub flow: Flow,
    /// Whether what comes along it is mixed into what the node plays, so it has to be there first,
    /// lines up with the rest and may not go round in a loop. A loose one comes first only where
    /// that makes no loop; else what comes along it is a slice late.
    pub firm: bool,
    /// How many samples later it leaves `from` than what comes into that: by all of a track's
    /// devices for its output, by those before it for what is taken further up.
    pub late: u32,
    /// How many samples later than what comes into `to` it is wanted there: by the devices before
    /// the one it keys.
    pub wanted: u32,
    /// Whether what goes into `to` waits for what comes along it later than that, though it isn't mixed
    /// with it: a key that has to meet it to the sample.
    pub met: bool,
}

impl Edge {
    pub fn new(from: usize, to: usize, flow: Flow) -> Self {
        Self { from, to, flow, firm: true, late: 0, wanted: 0, met: false }
    }
}

/// The nodes, by number, and what goes from one to another.
#[derive(Clone, Default, Debug)]
pub struct Graph {
    nodes: usize,
    pub edges: Vec<Edge>,
}

/// How a graph's paths are lined up, in samples.
pub struct Timing {
    /// How late what comes into each node is, once lined up: as its slowest path.
    pub input: Vec<u32>,
    /// How long what goes along each edge is held back to line up with what else comes to where it
    /// goes. What is wanted there before it comes can't be, and isn't held back, unless it is met.
    pub wait: Vec<u32>,
}

impl Graph {
    pub fn new(nodes: usize) -> Self {
        Self { nodes, edges: Vec::new() }
    }

    /// The nodes sound gets to from one along firm edges, itself among them.
    pub fn reached(&self, from: usize) -> Vec<bool> {
        reached(self.nodes, &self.edges, |e| e.firm, from)
    }

    /// Adds a firm edge unless it would close a loop. Says whether it did.
    pub fn join(&mut self, edge: Edge) -> bool {
        let fits = !self.reached(edge.to)[edge.from];
        if fits {
            self.edges.push(edge);
        }
        fits
    }

    /// The nodes in an order to play them in: each after all that feed it, as they come otherwise.
    pub fn order(&self) -> Vec<usize> {
        if let Some(order) = sorted(self.nodes, &self.edges) {
            return order;
        }
        // Somewhere it goes round: with as many of the loose edges as close no loop.
        let (mut kept, loose): (Vec<Edge>, Vec<Edge>) = self.edges.iter().partition(|e| e.firm);
        for edge in loose {
            if !reached(self.nodes, &kept, |_| true, edge.to)[edge.from] {
                kept.push(edge);
            }
        }
        sorted(self.nodes, &kept).unwrap_or_else(|| (0..self.nodes).collect())
    }

    /// What is heard along each edge: nothing of a node that is `muted`; with any `soloed`, only what
    /// one of those plays or is fed on its way out. A node that is listened in on goes on being fed
    /// all it was while a solo elsewhere silences it, so what listens to it hears it as before.
    pub fn heard(&self, muted: &[bool], soloed: &[bool]) -> Vec<bool> {
        let any = soloed.contains(&true);
        let order = self.order();
        // Whether what a node plays has come through one soloed, and whether it goes on into one.
        let (mut comes, mut goes) = (soloed.to_vec(), soloed.to_vec());
        // Whether something listens to it, or to what it goes on into.
        let mut taken = vec![false; self.nodes];
        let of = |n: usize| self.edges.iter().filter(move |e| e.from == n);
        for &n in order.iter().filter(|_| any) {
            if comes[n] {
                of(n).filter(|e| e.firm && !e.flow.listens()).for_each(|e| comes[e.to] = true);
            }
        }
        for &n in order.iter().rev().filter(|_| any) {
            goes[n] |= of(n).any(|e| e.firm && goes[e.to]);
            taken[n] = of(n).any(|e| e.flow.listens() || (e.firm && taken[e.to]));
        }
        let open = |e: &Edge| comes[e.from] || goes[e.to] || (taken[e.to] && !comes[e.to]);
        self.edges.iter().map(|e| e.flow.listens() || (!muted[e.from] && (!any || open(e)))).collect()
    }

    pub fn timing(&self) -> Timing {
        let mut input = vec![0; self.nodes];
        let mut played = vec![false; self.nodes];
        for n in self.order() {
            played[n] = true;
            for e in self.edges.iter().filter(|e| e.from == n) {
                if e.firm {
                    input[e.to] = input[e.to].max(input[n] + e.late);
                } else if e.met && !played[e.to] {
                    input[e.to] = input[e.to].max((input[n] + e.late).saturating_sub(e.wanted));
                }
            }
        }
        let wait = self.edges.iter().map(|e| (input[e.to] + e.wanted).saturating_sub(input[e.from] + e.late)).collect();
        Timing { input, wait }
    }
}

/// Which nodes one gets to from one along the edges that `count`.
fn reached(nodes: usize, edges: &[Edge], count: impl Fn(&Edge) -> bool, from: usize) -> Vec<bool> {
    let mut seen = vec![false; nodes];
    let mut next = vec![from];
    while let Some(n) = next.pop() {
        if !std::mem::replace(&mut seen[n], true) {
            next.extend(edges.iter().filter(|e| e.from == n && count(e)).map(|e| e.to));
        }
    }
    seen
}

/// Each node after all that `edges` lead to it from, the first of those that can come next; None
/// where they go round in a loop.
fn sorted(nodes: usize, edges: &[Edge]) -> Option<Vec<usize>> {
    // What it takes of itself it waits for by itself.
    let edges = || edges.iter().filter(|e| e.from != e.to);
    let mut waits = vec![0; nodes];
    edges().for_each(|e| waits[e.to] += 1);
    let mut ready: BinaryHeap<Reverse<usize>> = (0..nodes).filter(|n| waits[*n] == 0).map(Reverse).collect();
    let mut order = Vec::with_capacity(nodes);
    while let Some(Reverse(n)) = ready.pop() {
        order.push(n);
        for e in edges().filter(|e| e.from == n) {
            waits[e.to] -= 1;
            if waits[e.to] == 0 {
                ready.push(Reverse(e.to));
            }
        }
    }
    (order.len() == nodes).then_some(order)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(nodes: usize, edges: &[(usize, usize)]) -> Graph {
        Graph { nodes, edges: edges.iter().map(|&(from, to)| Edge::new(from, to, Flow::Output)).collect() }
    }

    #[test]
    fn each_node_plays_after_all_that_feed_it() {
        // Two tracks, the group they are in, a return both and the group send to, the master.
        let g = graph(5, &[(0, 2), (1, 2), (0, 3), (1, 3), (2, 3), (2, 4), (3, 4)]);
        assert_eq!(g.order(), [0, 1, 2, 3, 4]);
        // The return first in the list: it still waits for what comes into it.
        let g = graph(4, &[(1, 0), (2, 0), (0, 3), (1, 3), (2, 3)]);
        assert_eq!(g.order(), [1, 2, 0, 3]);
    }

    #[test]
    fn what_closes_a_loop_isnt_joined_and_a_loose_edge_in_one_is_left_out_of_the_order() {
        let mut g = graph(4, &[(0, 3), (1, 3), (2, 3)]);
        assert!(g.join(Edge::new(0, 1, Flow::Send(0))) && g.join(Edge::new(1, 2, Flow::Send(0))));
        assert!(!g.join(Edge::new(2, 0, Flow::Send(0))) && !g.join(Edge::new(1, 1, Flow::Send(0))), "back round, or into itself");
        assert!(g.reached(0)[2] && !g.reached(2)[0]);
        // Keys both ways between two: the first comes first, the other is a slice late.
        let mut g = graph(3, &[(0, 2), (1, 2)]);
        let key = |from, to| Edge { firm: false, ..Edge::new(from, to, Flow::Key(0)) };
        g.edges.extend([key(1, 0), key(0, 1)]);
        assert_eq!(g.order(), [1, 0, 2]);
    }

    #[test]
    fn soloed_is_heard_what_it_plays_goes_into_and_what_feeds_it() {
        // A drum and a bass in a group, a lead, a reverb all three send to and a delay the lead
        // sends to, which sends on to the reverb; the master.
        let (drum, bass, group, lead, reverb, delay, master) = (0, 1, 2, 3, 4, 5, 6);
        let g = graph(7, &[(drum, group), (bass, group), (group, master), (lead, master), (reverb, master), (delay, master), (drum, reverb), (bass, reverb), (lead, reverb), (lead, delay), (delay, reverb)]);
        let heard = |soloed: &[usize], muted: &[usize]| -> Vec<(usize, usize)> {
            let marked = |of: &[usize]| (0..7).map(|n| of.contains(&n)).collect::<Vec<_>>();
            g.heard(&marked(muted), &marked(soloed)).iter().zip(&g.edges).filter(|(h, _)| **h).map(|(_, e)| (e.from, e.to)).collect()
        };
        assert_eq!(heard(&[], &[]).len(), g.edges.len());
        assert_eq!(heard(&[drum], &[]), [(drum, group), (group, master), (reverb, master), (drum, reverb)], "a track with its group and its return");
        assert_eq!(heard(&[lead], &[]), [(lead, master), (reverb, master), (delay, master), (lead, reverb), (lead, delay), (delay, reverb)], "with those its return sends on to");
        assert_eq!(heard(&[reverb], &[]), [(reverb, master), (drum, reverb), (bass, reverb), (lead, reverb), (lead, delay), (delay, reverb)], "a return with what is sent to it, and nothing beside");
        assert_eq!(heard(&[lead], &[lead]), [(reverb, master), (delay, master), (delay, reverb)], "muted, it is silent everywhere");
        assert_eq!(heard(&[], &[reverb]).len(), g.edges.len() - 1);
    }

    #[test]
    fn every_path_lines_up_where_it_is_summed() {
        // 0: kick (no plugins), 1: group, 2: bass in the group with a 64-sample plugin,
        // 3: pad in the group, 4: vocal with a 256-sample limiter, 5: a return with a 100-sample
        // plugin the kick and the bass send to, 6: the master.
        let own = [0, 32, 64, 0, 256, 100, 0];
        let mut g = graph(7, &[(0, 6), (1, 6), (2, 1), (3, 1), (4, 6), (5, 6), (0, 5), (2, 5)]);
        g.edges.iter_mut().for_each(|e| e.late = own[e.from]);
        // The kick keys the bass's second device, 64 samples in, and the vocal the pad's first.
        g.edges.push(Edge { firm: false, wanted: 64, ..Edge::new(0, 2, Flow::Key(1)) });
        g.edges.push(Edge { firm: false, late: 256, ..Edge::new(4, 3, Flow::Key(0)) });
        let Timing { input, wait } = g.timing();
        assert_eq!(input[6], 256, "the mix is as late as its slowest path");
        assert_eq!(input[1], 64, "a group is as late as its slowest member");
        assert_eq!((wait[3], wait[2]), (64, 0), "the pad waits for the bass inside the group");
        assert_eq!(wait[1], 256 - (32 + 64), "the group waits for the vocal at the master");
        assert_eq!((wait[0], wait[4]), (256, 0));
        assert_eq!((wait[6], wait[7]), (64, 0), "the kick waits for the bass at the return");
        assert_eq!(wait[5], 256 - (64 + 100), "and the return for the vocal");
        assert_eq!((wait[8], wait[9]), (64, 0), "a key waits for the signal at its device, one that comes later can't be");
        // One that is met is waited for: the pad is held back to it, and the group with it.
        g.edges[9].met = true;
        let Timing { input, wait } = g.timing();
        assert_eq!((input[3], wait[9], input[1], wait[2]), (256, 0, 256, 192));
        g.edges[9].met = false;
        // The return's plugin 200 samples late: now its is the slowest path, and all else waits.
        g.edges[5].late = 200;
        let Timing { input, wait } = g.timing();
        assert_eq!((input[6], wait[5], wait[4], wait[0]), (264, 0, 8, 264));
    }
}
