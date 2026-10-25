//! A clip's slices: cuts through its content where it plays on from another moment of what it
//! plays, forwards or backwards, or plays nothing. Every kind of clip has them: a file's moments,
//! a MIDI clip's notes and a drawing's frames all play through them alike.

use super::Note;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Slice {
    pub at: f64,
    pub base: f64,
    pub reversed: bool,
    pub auto: bool,
    pub fade_in: f64,
    pub fade_out: f64,
    /// Plays nothing up to the next slice: a gap between the clips joined into this one.
    pub gap: bool,
}

impl Slice {
    pub fn faded(&self) -> bool {
        self.fade_in > 1e-9 || self.fade_out > 1e-9
    }

    pub fn play(&self, c: f64) -> f64 {
        if self.reversed { self.base - (c - self.at) } else { self.base + (c - self.at) }
    }
}

/// A stretch of the content between two cuts: from `start` to `end` it plays from `base` on, or
/// back from it when `reversed`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub base: f64,
    pub reversed: bool,
    pub gap: bool,
}

impl Segment {
    /// The stretch of what is played that it plays, low end first.
    pub fn source(&self) -> (f64, f64) {
        let len = self.end - self.start;
        if self.reversed { (self.base - len, self.base) } else { (self.base, self.base + len) }
    }

    /// Where in the content it plays `p` of what is played.
    pub fn content_of(&self, p: f64) -> f64 {
        if self.reversed { self.start + (self.base - p) } else { self.start + (p - self.base) }
    }
}

/// A clip's slices, in order of where they cut.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Slices(pub Vec<Slice>);

impl std::ops::Deref for Slices {
    type Target = Vec<Slice>;
    fn deref(&self) -> &Vec<Slice> {
        &self.0
    }
}

impl std::ops::DerefMut for Slices {
    fn deref_mut(&mut self) -> &mut Vec<Slice> {
        &mut self.0
    }
}

impl Slices {
    fn before(&self, c: f64) -> Option<&Slice> {
        let i = self.partition_point(|s| s.at <= c + 1e-9);
        i.checked_sub(1).map(|i| &self.0[i])
    }

    /// The moment played at `c` of the content.
    pub fn play(&self, c: f64) -> f64 {
        self.before(c).map_or(c, |s| s.play(c))
    }

    pub fn reversed_at(&self, c: f64) -> bool {
        self.before(c).is_some_and(|s| s.reversed)
    }

    /// Whether `c` of the content falls in a gap, where nothing plays.
    pub fn gap_at(&self, c: f64) -> bool {
        self.before(c).is_some_and(|s| s.gap)
    }

    pub fn index(&self, c: f64) -> Option<usize> {
        self.iter().position(|s| (s.at - c).abs() < 1e-6)
    }

    /// Cuts at `c`, playing on as before; false when there is a cut there already (which an
    /// `auto` cut leaves as it is, and any other makes the user's).
    pub fn cut(&mut self, c: f64, auto: bool) -> bool {
        if let Some(i) = self.index(c) {
            if !auto {
                self.0[i].auto = false;
            }
            return false;
        }
        let slice = Slice { at: c, base: self.play(c), reversed: self.reversed_at(c), auto, fade_in: 0.0, fade_out: 0.0, gap: self.gap_at(c) };
        let i = self.partition_point(|s| s.at < c);
        self.insert(i, slice);
        true
    }

    pub fn remove_cut(&mut self, c: f64) -> bool {
        match self.index(c) {
            Some(i) => {
                self.remove(i);
                true
            }
            None => false,
        }
    }

    /// Moves the cut at `from` to `to`, between its neighbours, the content around it playing as
    /// it did. Gives where it went.
    pub fn move_cut(&mut self, from: f64, to: f64) -> Option<f64> {
        let i = self.index(from)?;
        let lo = if i > 0 { self.0[i - 1].at + 1e-3 } else { f64::MIN };
        let hi = self.get(i + 1).map_or(f64::MAX, |s| s.at - 1e-3);
        let to = to.clamp(lo, hi.max(lo));
        let s = &mut self.0[i];
        s.base = s.play(to);
        s.at = to;
        Some(to)
    }

    pub fn segments(&self, a: f64, b: f64) -> Vec<Segment> {
        let mut out = Vec::new();
        let mut t = a;
        while t < b - 1e-9 {
            let next = self.iter().map(|s| s.at).find(|at| *at > t + 1e-9).unwrap_or(f64::MAX).min(b);
            out.push(Segment { start: t, end: next, base: self.play(t), reversed: self.reversed_at(t), gap: self.gap_at(t) });
            t = next;
        }
        out
    }

    /// The segments from `a` to `b`, those that play on from each other as one.
    pub fn runs(&self, a: f64, b: f64) -> Vec<Segment> {
        let mut out: Vec<Segment> = Vec::new();
        for g in self.segments(a, b) {
            match out.last_mut() {
                Some(last) if last.reversed == g.reversed && last.gap == g.gap && (last.content_of(g.base) - g.start).abs() < 1e-6 => last.end = g.end,
                _ => out.push(g),
            }
        }
        out
    }

    pub fn segment_around(&self, c: f64, a: f64, b: f64) -> (f64, f64) {
        let start = self.iter().map(|s| s.at).filter(|at| *at <= c + 1e-9 && *at > a).fold(a, f64::max);
        let end = self.iter().map(|s| s.at).filter(|at| *at > c + 1e-9 && *at < b).fold(b, f64::min);
        (start, end)
    }

    fn continuous(&self, i: usize) -> bool {
        let s = self.0[i];
        let (expected, reversed, gap) = match i.checked_sub(1).map(|j| self.0[j]) {
            Some(prev) => (prev.play(s.at), prev.reversed, prev.gap),
            None => (s.at, false, false),
        };
        reversed == s.reversed && gap == s.gap && (expected - s.base).abs() < 1e-6 && !s.faded()
    }

    /// Takes away the cuts made along the way that no longer change anything.
    pub fn tidy(&mut self) {
        let mut i = 0;
        while i < self.len() {
            if self.0[i].auto && self.continuous(i) {
                self.remove(i);
            } else {
                i += 1;
            }
        }
    }

    /// Plays the content from `a` to `b` backwards: its last moment first.
    pub fn reverse(&mut self, a: f64, b: f64) {
        if b - a <= 1e-6 {
            return;
        }
        self.cut(a, true);
        self.cut(b, true);
        let at = |m: &Slices, c: f64| m.index(c).map(|i| m.0[i]);
        let (first, last) = (at(self, a), at(self, b));
        let mirrored: Vec<Slice> = self
            .segments(a, b)
            .into_iter()
            .map(|g| {
                let edge = (g.end - b).abs() < 1e-9;
                let old = if edge { first } else { at(self, g.end) };
                let (fade_in, fade_out) = match (edge, old) {
                    (true, _) => (last.map_or(0.0, |s| s.fade_out), first.map_or(0.0, |s| s.fade_out)),
                    (false, Some(o)) => (o.fade_out, o.fade_in),
                    (false, None) => (0.0, 0.0),
                };
                Slice {
                    at: a + b - g.end,
                    base: if g.reversed { g.base - (g.end - g.start) } else { g.base + (g.end - g.start) },
                    reversed: !g.reversed,
                    auto: old.is_none_or(|s| s.auto),
                    fade_in,
                    fade_out,
                    gap: g.gap,
                }
            })
            .collect();
        self.retain(|s| s.at < a - 1e-9 || s.at > b - 1e-9);
        self.extend(mirrored);
        self.sort_by(|x, y| x.at.total_cmp(&y.at));
        if let Some(i) = self.index(b) {
            self.0[i].fade_out = first.map_or(0.0, |s| s.fade_in);
        }
        self.tidy();
    }

    /// Stretches the slices with the content by `k`.
    pub fn scale(&mut self, k: f64) {
        for s in self.iter_mut() {
            s.at *= k;
            s.base *= k;
            s.fade_in *= k;
            s.fade_out *= k;
        }
    }

    /// The notes as the slices play them from `a` to `b` of the content: each run plays the notes
    /// of the stretch it plays, cut to it (a note held into it starting with it), backwards where
    /// it runs backwards; a gap plays none.
    pub fn notes(&self, notes: &[Note], a: f64, b: f64) -> Vec<Note> {
        let runs = self.runs(a, b);
        if runs.iter().all(|g| !g.gap && !g.reversed && (g.base - g.start).abs() < 1e-9) {
            return notes.to_vec();
        }
        let mut out = Vec::new();
        for g in runs.iter().filter(|g| !g.gap) {
            let (lo, hi) = g.source();
            for n in notes.iter().filter(|n| n.start < hi - 1e-9 && n.end() > lo + 1e-9) {
                let mut part = if n.start < lo { n.split_at(lo).1 } else { n.clone() };
                if part.end() > hi {
                    part = part.split_at(hi).0;
                }
                if g.reversed {
                    part.start = g.content_of(part.end());
                    for kind in super::ExpressionKind::ALL {
                        let curve = part.curve_mut(kind);
                        curve.reverse();
                        for p in curve.iter_mut() {
                            p.beat = 1.0 - p.beat;
                        }
                    }
                } else {
                    part.start = g.content_of(part.start);
                }
                out.push(part);
            }
        }
        out.sort_by(|x, y| x.start.total_cmp(&y.start).then(x.pitch.cmp(&y.pitch)));
        out
    }

    /// Where each of a drawing's frames shows from `a` to `b` of the content, given where each
    /// starts before the slices (in order): the content's beat each change comes at and the frame
    /// then, none before the first frame and in a gap.
    pub fn frames(&self, starts: &[f64], a: f64, b: f64) -> Vec<(f64, Option<usize>)> {
        let shown = |p: f64| starts.iter().rposition(|s| *s <= p + 1e-9);
        let mut out = Vec::new();
        for g in self.runs(a, b) {
            if g.gap {
                out.push((g.start, None));
                continue;
            }
            let (lo, hi) = g.source();
            let inside = (0..starts.len()).filter(|&i| starts[i] > lo + 1e-9 && starts[i] < hi - 1e-9);
            if g.reversed {
                out.push((g.start, starts.iter().rposition(|s| *s < hi - 1e-9)));
                out.extend(inside.rev().map(|i| (g.content_of(starts[i]), i.checked_sub(1))));
            } else {
                out.push((g.start, shown(lo)));
                out.extend(inside.map(|i| (g.content_of(starts[i]), Some(i))));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reversed_runs_play_their_notes_backwards_and_gaps_none() {
        let notes: Vec<Note> = [(60, 0.0, 1.0), (62, 1.0, 0.5), (64, 2.5, 1.0)].iter().map(|&(p, s, l)| Note::new(p, s, l, 0.8)).collect();
        let mut slices = Slices::default();
        slices.cut(2.0, false);
        assert_eq!(slices.notes(&notes, 0.0, 4.0), notes, "a cut alone changes nothing");
        slices.reverse(0.0, 2.0);
        let heard: Vec<_> = slices.notes(&notes, 0.0, 4.0).iter().map(|n| (n.pitch, n.start, n.length)).collect();
        assert_eq!(heard, vec![(62, 0.5, 0.5), (60, 1.0, 1.0), (64, 2.5, 1.0)]);
        slices.0[1].gap = true;
        assert_eq!(slices.notes(&notes, 0.0, 4.0).len(), 2, "after the cut at 2 nothing plays");
    }

    #[test]
    fn frames_show_through_the_slices() {
        let starts = [0.0, 1.0, 2.0, 3.0];
        let mut slices = Slices::default();
        assert_eq!(slices.frames(&starts, 0.0, 4.0), vec![(0.0, Some(0)), (1.0, Some(1)), (2.0, Some(2)), (3.0, Some(3))]);
        slices.reverse(0.0, 2.0);
        assert_eq!(slices.frames(&starts, 0.0, 4.0), vec![(0.0, Some(1)), (1.0, Some(0)), (2.0, Some(2)), (3.0, Some(3))]);
    }
}
