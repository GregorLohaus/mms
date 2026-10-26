//! A clip's slices: the parts of the original clip a sliced clip is made of. Each slice sits
//! somewhere in the clip's content and plays a part of the original there, forwards or
//! backwards; the original itself stays as it is, so an edit to it shows in every slice playing
//! that part. Where no slice is, nothing plays; where two overlap, they crossfade. A clip without
//! slices plays its original as it is. Every kind of clip has them: a file's moments, a MIDI
//! clip's notes and a drawing's frames all play through them alike. Positions are in beats:
//! `start` of the clip's content, `source` of the original's.

use super::Note;

/// The shortest a slice gets.
pub const MIN_LENGTH: f64 = 1.0 / 64.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Slice {
    pub id: u32,
    /// Where it starts in the clip's content, and for how long it plays.
    pub start: f64,
    pub length: f64,
    /// Where the part of the original it plays starts; it plays `length` of it.
    pub source: f64,
    /// Plays its part backwards: its last moment first.
    pub reversed: bool,
    pub fade_in: f64,
    pub fade_out: f64,
}

impl Slice {
    pub fn end(&self) -> f64 {
        self.start + self.length
    }

    pub fn source_end(&self) -> f64 {
        self.source + self.length
    }

    /// The moment of the original played at `c` of the content.
    pub fn play(&self, c: f64) -> f64 {
        if self.reversed { self.source_end() - (c - self.start) } else { self.source + (c - self.start) }
    }

    fn covers(&self, c: f64) -> bool {
        c >= self.start - 1e-9 && c < self.end() - 1e-9
    }

    /// The part of it from `a` to `b` of the content, if any.
    pub fn segment(&self, a: f64, b: f64) -> Option<Segment> {
        let (s, e) = (self.start.max(a), self.end().min(b));
        (e - s > 1e-9).then(|| Segment { start: s, end: e, base: self.play(s), reversed: self.reversed })
    }
}

/// A stretch of the content that plays on from one moment of the original: from `start` to `end`
/// it plays from `base` on, or back from it when `reversed`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub base: f64,
    pub reversed: bool,
}

impl Segment {
    /// The stretch of the original it plays, low end first.
    pub fn source(&self) -> (f64, f64) {
        let len = self.end - self.start;
        if self.reversed { (self.base - len, self.base) } else { (self.base, self.base + len) }
    }

    /// Where in the content it plays `p` of the original.
    pub fn content_of(&self, p: f64) -> f64 {
        if self.reversed { self.start + (self.base - p) } else { self.start + (p - self.base) }
    }
}

/// A clip's slices, in order of where they start.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Slices {
    list: Vec<Slice>,
    /// The part of the original the slices play from: the clip's content when it was first cut.
    pub extent: (f64, f64),
    next: u32,
    /// Where reversing cut along the way: those cuts go again once nothing comes of them.
    auto: Vec<f64>,
}

impl std::ops::Deref for Slices {
    type Target = [Slice];
    fn deref(&self) -> &[Slice] {
        &self.list
    }
}

impl Slices {
    /// Slices read back as they were saved, with the cuts reversing made (see `reversed_cuts`).
    pub fn from_saved(mut list: Vec<Slice>, extent: (f64, f64), auto: Vec<f64>) -> Self {
        list.sort_by(|a, b| a.start.total_cmp(&b.start));
        let next = list.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        Self { list, extent, next, auto }
    }

    /// Where reversing cut along the way, which go again once nothing comes of them.
    pub fn reversed_cuts(&self) -> &[f64] {
        &self.auto
    }

    fn sort(&mut self) {
        self.list.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.id.cmp(&b.id)));
    }

    fn fresh(&mut self) -> u32 {
        self.next = self.next.max(self.list.iter().map(|s| s.id).max().unwrap_or(0) + 1);
        let id = self.next;
        self.next += 1;
        id
    }

    pub fn get(&self, id: u32) -> Option<&Slice> {
        self.list.iter().find(|s| s.id == id)
    }

    fn get_mut(&mut self, id: u32) -> Option<&mut Slice> {
        self.list.iter_mut().find(|s| s.id == id)
    }

    /// Takes every slice away: the clip plays its original as it is again.
    pub fn clear(&mut self) {
        self.list.clear();
    }

    /// Starts slicing a clip whose content runs over `extent`: one slice playing all of it.
    pub fn begin(&mut self, extent: (f64, f64)) {
        if self.list.is_empty() && extent.1 - extent.0 > MIN_LENGTH {
            self.extent = extent;
            let id = self.fresh();
            self.list.push(Slice { id, start: extent.0, length: extent.1 - extent.0, source: extent.0, reversed: false, fade_in: 0.0, fade_out: 0.0 });
        }
    }

    /// The slice playing at `c`: the later one where two overlap.
    pub fn at(&self, c: f64) -> Option<&Slice> {
        self.list.iter().rev().find(|s| s.covers(c))
    }

    /// The moment of the original played at `c` of the content; none where no slice is.
    pub fn play(&self, c: f64) -> Option<f64> {
        if self.list.is_empty() { Some(c) } else { self.at(c).map(|s| s.play(c)) }
    }

    pub fn reversed_at(&self, c: f64) -> bool {
        self.at(c).is_some_and(|s| s.reversed)
    }

    /// What plays from `a` to `b` of the content: the slices there, cut to it (overlapping where
    /// they crossfade), or the original itself when there are none.
    pub fn parts(&self, a: f64, b: f64) -> Vec<(Segment, Option<&Slice>)> {
        if self.list.is_empty() {
            return if b > a { vec![(Segment { start: a, end: b, base: a, reversed: false }, None)] } else { Vec::new() };
        }
        self.list.iter().filter_map(|s| s.segment(a, b).map(|g| (g, Some(s)))).collect()
    }

    /// What shows from `a` to `b`, one thing at a time: where slices overlap, the later one.
    /// Stretches no slice covers are left out.
    pub fn shown(&self, a: f64, b: f64) -> Vec<Segment> {
        if self.list.is_empty() {
            return self.parts(a, b).into_iter().map(|p| p.0).collect();
        }
        let mut edges: Vec<f64> = self.list.iter().flat_map(|s| [s.start, s.end()]).chain([a, b]).filter(|t| *t >= a && *t <= b).collect();
        edges.sort_by(f64::total_cmp);
        edges.dedup_by(|x, y| (*x - *y).abs() < 1e-9);
        let mut out: Vec<Segment> = Vec::new();
        for w in edges.windows(2) {
            let Some(s) = self.at((w[0] + w[1]) / 2.0) else { continue };
            let Some(g) = s.segment(w[0], w[1]) else { continue };
            match out.last_mut() {
                Some(last) if last.reversed == g.reversed && (last.end - g.start).abs() < 1e-9 && (last.content_of(g.base) - g.start).abs() < 1e-6 => last.end = g.end,
                _ => out.push(g),
            }
        }
        out
    }

    /// How a slice fades in and out: its own fades, or the length it overlaps its neighbours
    /// where that is longer, so overlapping slices crossfade.
    pub fn fades(&self, id: u32) -> (f64, f64) {
        let Some(s) = self.get(id) else { return (0.0, 0.0) };
        let mut fin = s.fade_in;
        let mut fout = s.fade_out;
        for o in self.list.iter().filter(|o| o.id != id) {
            let overlap = s.end().min(o.end()) - s.start.max(o.start);
            if overlap <= 1e-9 {
                continue;
            }
            if o.start < s.start || (o.start == s.start && o.id < s.id) {
                fin = fin.max(overlap);
            } else {
                fout = fout.max(overlap);
            }
        }
        (fin.min(s.length), fout.min(s.length))
    }

    /// Cuts the slice playing at `c` in two there, starting the slices first if there are none
    /// (the clip's content running over `extent`). Gives the slice after the cut.
    pub fn cut(&mut self, c: f64, extent: (f64, f64)) -> Option<u32> {
        // A cut asked for stays, even where reversing made one.
        self.auto.retain(|p| (p - c).abs() > 1e-9);
        self.split(c, extent)
    }

    fn split(&mut self, c: f64, extent: (f64, f64)) -> Option<u32> {
        self.begin(extent);
        let s = *self.at(c)?;
        if c - s.start < MIN_LENGTH || s.end() - c < MIN_LENGTH {
            return None;
        }
        let id = self.fresh();
        let head = c - s.start;
        let (left_source, right_source) = if s.reversed { (s.source_end() - head, s.source) } else { (s.source, s.source + head) };
        let left = self.get_mut(s.id)?;
        *left = Slice { length: head, source: left_source, fade_out: 0.0, ..s };
        self.list.push(Slice { id, start: c, length: s.end() - c, source: right_source, fade_in: 0.0, ..s });
        self.sort();
        Some(id)
    }

    /// Takes a slice away, leaving nothing in its place.
    pub fn remove(&mut self, id: u32) -> bool {
        let before = self.list.len();
        self.list.retain(|s| s.id != id);
        self.list.len() != before
    }

    /// Moves a slice to start at `start`.
    pub fn move_to(&mut self, id: u32, start: f64) -> bool {
        let Some(s) = self.get_mut(id) else { return false };
        s.start = start;
        self.sort();
        true
    }

    /// How far a slice can grow at its start and at its end, from the original around its part.
    fn room(&self, s: &Slice) -> (f64, f64) {
        let (before, after) = (s.source - self.extent.0, self.extent.1 - s.source_end());
        if s.reversed { (after, before) } else { (before, after) }
    }

    /// Moves a slice's start to `to`, its end staying: it plays more or less of its part.
    pub fn trim_start(&mut self, id: u32, to: f64) -> Option<f64> {
        let s = *self.get(id)?;
        let grow = (s.start - to).clamp(-(s.length - MIN_LENGTH), self.room(&s).0.max(0.0));
        let slice = self.get_mut(id)?;
        slice.start -= grow;
        slice.length += grow;
        if !s.reversed {
            slice.source -= grow;
        }
        let start = slice.start;
        self.sort();
        Some(start)
    }

    /// Moves a slice's end to `to`, its start staying.
    pub fn trim_end(&mut self, id: u32, to: f64) -> Option<f64> {
        let s = *self.get(id)?;
        let grow = (to - s.end()).clamp(-(s.length - MIN_LENGTH), self.room(&s).1.max(0.0));
        let slice = self.get_mut(id)?;
        slice.length += grow;
        if s.reversed {
            slice.source -= grow;
        }
        Some(slice.end())
    }

    /// Makes a slice play the part of the original from `source`, where it is.
    pub fn slip(&mut self, id: u32, source: f64) -> Option<f64> {
        let extent = self.extent;
        let s = self.get_mut(id)?;
        s.source = source.clamp(extent.0, (extent.1 - s.length).max(extent.0));
        Some(s.source)
    }

    /// Plays a slice's part the other way.
    pub fn flip(&mut self, id: u32) -> bool {
        let Some(s) = self.get_mut(id) else { return false };
        s.reversed = !s.reversed;
        std::mem::swap(&mut s.fade_in, &mut s.fade_out);
        true
    }

    pub fn set_fades(&mut self, id: u32, fade_in: Option<f64>, fade_out: Option<f64>) -> bool {
        let Some(s) = self.get_mut(id) else { return false };
        if let Some(f) = fade_in {
            s.fade_in = f.clamp(0.0, s.length);
        }
        if let Some(f) = fade_out {
            s.fade_out = f.clamp(0.0, s.length);
        }
        true
    }

    /// Copies of `slices` starting `at` on, as far apart as they were. Gives their ids.
    pub fn paste(&mut self, slices: &[Slice], at: f64) -> Vec<u32> {
        let Some(first) = slices.iter().map(|s| s.start).min_by(f64::total_cmp) else { return Vec::new() };
        let mut ids = Vec::new();
        for s in slices {
            let id = self.fresh();
            self.list.push(Slice { id, start: at + s.start - first, ..*s });
            ids.push(id);
        }
        self.sort();
        ids
    }

    /// A copy of a slice starting at `at`.
    pub fn duplicate(&mut self, id: u32, at: f64) -> Option<u32> {
        let s = *self.get(id)?;
        self.paste(&[s], at).first().copied()
    }

    /// Makes the slices `left` and `right`, which meet, crossfade over `length`: each grows across
    /// where they meet by half of it, as far as the original has more to play on that side. Gives
    /// the crossfade made, none when either has nothing more (the left one ends where the original
    /// does, or the right one starts where it starts).
    pub fn crossfade(&mut self, left: u32, right: u32, length: f64) -> Option<f64> {
        let (l, r) = (*self.get(left)?, *self.get(right)?);
        // Only slices that meet or already overlap.
        if r.start > l.end() + 1e-9 || r.start < l.start {
            return None;
        }
        let meet = (l.end().min(r.end()) + r.start.max(l.start)) / 2.0;
        // Back to just meeting, then out again by what both sides have.
        let (l_room, r_room) = (self.room(&l).1 + (l.end() - meet), self.room(&r).0 + (meet - r.start));
        let half = (length / 2.0).min(l_room).min(r_room).max(0.0);
        self.trim_end(left, meet + half)?;
        self.trim_start(right, meet - half)?;
        (half > 1e-9).then_some(half * 2.0)
    }

    /// Stretches the slices with the content by `k`.
    pub fn scale(&mut self, k: f64) {
        for s in &mut self.list {
            s.start *= k;
            s.length *= k;
            s.source *= k;
            s.fade_in *= k;
            s.fade_out *= k;
        }
        self.extent = (self.extent.0 * k, self.extent.1 * k);
    }

    /// Changes where every slice's start, end and part fall, through `f` (from the old beats to the
    /// new), as when the original's timing changes.
    pub fn remap(&mut self, f: &dyn Fn(f64) -> f64) {
        for s in &mut self.list {
            let (start, end) = (f(s.start), f(s.end()));
            *s = Slice { start, length: (end - start).max(MIN_LENGTH), source: f(s.source), ..*s };
        }
        self.extent = (f(self.extent.0), f(self.extent.1));
        self.sort();
    }

    /// Plays the content from `a` to `b` backwards, its last moment first: the slices there turn
    /// around and swap places. The cuts it needs at `a` and `b` go again where nothing came of them.
    pub fn reverse(&mut self, a: f64, b: f64, extent: (f64, f64)) {
        if b - a <= 1e-6 {
            return;
        }
        for edge in [a, b] {
            if self.split(edge, extent).is_some() {
                self.auto.push(edge);
            }
        }
        for s in self.list.iter_mut().filter(|s| s.start >= a - 1e-9 && s.end() <= b + 1e-9) {
            s.start = a + b - s.end();
            s.reversed = !s.reversed;
            std::mem::swap(&mut s.fade_in, &mut s.fade_out);
        }
        for p in self.auto.iter_mut().filter(|p| **p > a + 1e-9 && **p < b - 1e-9) {
            *p = a + b - *p;
        }
        self.sort();
        let auto = std::mem::take(&mut self.auto);
        self.auto = auto.into_iter().filter(|p| !self.heal(*p)).collect();
        // Turned around and back: as it was before it was sliced.
        if let [s] = &self.list[..]
            && !s.reversed
            && (s.start - s.source).abs() < 1e-9
            && (s.start - self.extent.0).abs() < 1e-9
            && (s.end() - self.extent.1).abs() < 1e-9
            && s.fade_in == 0.0
            && s.fade_out == 0.0
        {
            self.list.clear();
        }
    }

    /// Joins the slices that meet at `at` back into one when they play on from each other. Says
    /// whether the cut there is gone.
    fn heal(&mut self, at: f64) -> bool {
        let left = self.list.iter().position(|s| (s.end() - at).abs() < 1e-9);
        let right = self.list.iter().position(|s| (s.start - at).abs() < 1e-9);
        let (Some(l), Some(r)) = (left, right) else { return true };
        let (ls, rs) = (self.list[l], self.list[r]);
        let continues = ls.reversed == rs.reversed && ls.fade_out == 0.0 && rs.fade_in == 0.0 && if ls.reversed { (rs.source_end() - ls.source).abs() < 1e-6 } else { (ls.source_end() - rs.source).abs() < 1e-6 };
        if !continues {
            return false;
        }
        let source = if ls.reversed { rs.source } else { ls.source };
        self.list[l] = Slice { length: ls.length + rs.length, source, fade_out: rs.fade_out, ..ls };
        self.list.remove(r);
        true
    }

    /// The notes as the slices play them from `a` to `b` of the content: each slice plays the
    /// notes of its part, cut to it (a note held into it starting with it), backwards where it runs
    /// backwards. With each, the slice it comes from.
    pub fn heard_notes(&self, notes: &[Note], a: f64, b: f64) -> Vec<(Note, Option<u32>)> {
        let mut out = Vec::new();
        for (g, slice) in self.parts(a, b) {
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
                out.push((part, slice.map(|s| s.id)));
            }
        }
        out.sort_by(|x, y| x.0.start.total_cmp(&y.0.start).then(x.0.pitch.cmp(&y.0.pitch)));
        out
    }

    /// The notes as the slices play them from `a` to `b` (see `heard_notes`).
    pub fn notes(&self, notes: &[Note], a: f64, b: f64) -> Vec<Note> {
        if self.list.is_empty() {
            return notes.to_vec();
        }
        self.heard_notes(notes, a, b).into_iter().map(|n| n.0).collect()
    }

    /// Where each of a drawing's frames shows from `a` to `b` of the content, given where each
    /// starts in the original (in order): the content's beat each change comes at and the frame
    /// then, none before the first frame and where no slice is.
    pub fn frames(&self, starts: &[f64], a: f64, b: f64) -> Vec<(f64, Option<usize>)> {
        let shown = |p: f64| starts.iter().rposition(|s| *s <= p + 1e-9);
        let mut out: Vec<(f64, Option<usize>)> = Vec::new();
        let mut cursor = a;
        for g in self.shown(a, b) {
            if g.start > cursor + 1e-9 {
                out.push((cursor, None));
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
            cursor = g.end;
        }
        if cursor < b - 1e-9 && !self.list.is_empty() {
            out.push((cursor, None));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sliced(extent: (f64, f64), cuts: &[f64]) -> Slices {
        let mut s = Slices::default();
        s.begin(extent);
        for c in cuts {
            s.cut(*c, extent);
        }
        s
    }

    #[test]
    fn cutting_changes_nothing_heard_and_reversing_twice_restores() {
        let mut s = Slices::default();
        s.reverse(2.0, 6.0, (0.0, 8.0));
        assert_eq!((s.play(2.0), s.play(5.0), s.play(7.0)), (Some(6.0), Some(3.0), Some(7.0)));
        assert!(s.reversed_at(3.0) && !s.reversed_at(6.5));
        s.reverse(2.0, 6.0, (0.0, 8.0));
        assert!(s.is_empty(), "back to playing the original as it is: {:?}", &s[..]);
        assert_eq!(s.play(5.0), Some(5.0));
        let mut fresh = Slices::default();
        fresh.reverse(0.0, 8.0, (0.0, 8.0));
        fresh.reverse(0.0, 8.0, (0.0, 8.0));
        assert!(fresh.is_empty(), "the whole clip turned twice is as it was");
        let before: Vec<_> = (0..16).map(|k| s.play(k as f64 * 0.5)).collect();
        s.cut(3.0, (0.0, 8.0));
        assert_eq!(before, (0..16).map(|k| s.play(k as f64 * 0.5)).collect::<Vec<_>>());
    }

    #[test]
    fn slices_move_trim_slip_and_duplicate_and_leave_gaps() {
        let mut s = sliced((0.0, 8.0), &[2.0, 4.0]);
        let b = s.at(3.0).unwrap().id;
        s.move_to(b, 6.0);
        assert_eq!((s.play(3.0), s.play(6.5)), (None, Some(2.5)), "a gap where it was, its part where it went");
        assert_eq!(s.trim_start(b, 5.0), Some(5.0));
        assert_eq!(s.play(5.0), Some(1.0), "growing at its start plays more of the part before");
        assert_eq!(s.slip(b, 7.0), Some(5.0), "a part ends with the original");
        let copy = s.duplicate(b, 9.0).unwrap();
        assert_eq!(s.get(copy).unwrap().source, 5.0);
        assert_eq!(s.play(9.5), Some(5.5));
        assert_eq!(s.trim_end(copy, 4.0).unwrap(), 9.0 + MIN_LENGTH, "no shorter than the shortest");
    }

    #[test]
    fn reversed_slices_cut_trim_and_play_backwards() {
        let mut s = sliced((0.0, 8.0), &[4.0]);
        let first = s.at(1.0).unwrap().id;
        s.flip(first);
        assert_eq!(s.play(0.0), Some(4.0));
        let right = s.cut(1.0, (0.0, 8.0)).unwrap();
        assert_eq!((s.play(0.5), s.play(1.0), s.play(3.5)), (Some(3.5), Some(3.0), Some(0.5)));
        s.trim_end(right, 5.0);
        assert_eq!(s.get(right).unwrap().source, 0.0, "the original starts there: no more to play");
    }

    #[test]
    fn meeting_slices_crossfade_only_with_more_to_play() {
        let mut s = sliced((0.0, 8.0), &[4.0]);
        let (l, r) = (s.at(1.0).unwrap().id, s.at(5.0).unwrap().id);
        assert_eq!(s.crossfade(l, r, 1.0), Some(1.0));
        assert_eq!((s.get(l).unwrap().end(), s.get(r).unwrap().start), (4.5, 3.5));
        assert_eq!((s.fades(l).1, s.fades(r).0), (1.0, 1.0));
        assert_eq!(s.play(4.25), Some(4.25), "where they overlap the later one shows");
        // Moved apart in the original: the right one starts where the original does.
        let mut t = sliced((0.0, 8.0), &[4.0]);
        let (l, r) = (t.at(1.0).unwrap().id, t.at(5.0).unwrap().id);
        t.slip(r, 0.0);
        assert_eq!(t.crossfade(l, r, 1.0), None);
        let mut apart = sliced((0.0, 8.0), &[4.0]);
        let (l, r) = (apart.at(1.0).unwrap().id, apart.at(5.0).unwrap().id);
        apart.move_to(r, 6.0);
        assert_eq!(apart.crossfade(l, r, 1.0), None, "only slices that meet");
    }

    #[test]
    fn reversed_runs_play_their_notes_backwards_and_gaps_none() {
        let notes: Vec<Note> = [(60, 0.0, 1.0), (62, 1.0, 0.5), (64, 2.5, 1.0)].iter().map(|&(p, s, l)| Note::new(p, s, l, 0.8)).collect();
        let mut slices = Slices::default();
        assert_eq!(slices.notes(&notes, 0.0, 4.0), notes);
        slices.cut(2.0, (0.0, 4.0));
        assert_eq!(slices.notes(&notes, 0.0, 4.0), notes, "a cut alone changes nothing");
        slices.reverse(0.0, 2.0, (0.0, 4.0));
        let heard: Vec<_> = slices.notes(&notes, 0.0, 4.0).iter().map(|n| (n.pitch, n.start, n.length)).collect();
        assert_eq!(heard, vec![(62, 0.5, 0.5), (60, 1.0, 1.0), (64, 2.5, 1.0)]);
        let after = slices.at(3.0).unwrap().id;
        slices.remove(after);
        assert_eq!(slices.notes(&notes, 0.0, 4.0).len(), 2, "after 2 nothing plays");
    }

    #[test]
    fn frames_show_through_the_slices() {
        let starts = [0.0, 1.0, 2.0, 3.0];
        let mut slices = Slices::default();
        assert_eq!(slices.frames(&starts, 0.0, 4.0), vec![(0.0, Some(0)), (1.0, Some(1)), (2.0, Some(2)), (3.0, Some(3))]);
        slices.reverse(0.0, 2.0, (0.0, 4.0));
        assert_eq!(slices.frames(&starts, 0.0, 4.0), vec![(0.0, Some(1)), (1.0, Some(0)), (2.0, Some(2)), (3.0, Some(3))]);
        let last = slices.at(3.0).unwrap().id;
        slices.remove(last);
        assert_eq!(slices.frames(&starts, 0.0, 4.0).last(), Some(&(2.0, None)));
    }
}
