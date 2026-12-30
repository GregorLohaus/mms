//! A clip's slices: the parts of the original clip a sliced clip is made of. Each slice sits
//! somewhere in the clip's content and plays a part of the original there, forwards or
//! backwards; the original itself stays as it is, so an edit to it shows in every slice playing
//! that part. Where no slice is, nothing plays. Slices never overlap: where two meet they can
//! crossfade, each playing on past the cut into the other's time as the original allows. A clip
//! without slices plays its original as it is. Every kind of clip has them: a file's moments, a MIDI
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
    /// Fades into and out of silence at its edges.
    pub fade_in: f64,
    pub fade_out: f64,
    /// How long it crossfades with the slice that ends where it starts (see `Slices::crossing`).
    pub crossfade: f64,
    /// What its sound is multiplied by, on top of the clip's gain (see `gain`).
    pub gain: f32,
}

/// What plays at a moment: a moment of the original, played backwards or not, and how much of it
/// (all of it but where two slices crossfade).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Voice {
    pub source: f64,
    pub reversed: bool,
    /// From 0 to 1, rising evenly over a crossfade.
    pub weight: f32,
}

/// A stretch one slice plays, past its own edges where it crossfades, with its gain and how it fades
/// in and out: from `from` and to `to`, which are its own ends however little of it the stretch is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Stretch {
    pub segment: Segment,
    pub from: f64,
    pub to: f64,
    pub fade_in: f64,
    pub fade_out: f64,
    pub gain: f32,
}

impl Stretch {
    /// How loud its gain and fades leave `c` of the content.
    fn gain_at(&self, c: f64) -> f64 {
        let rise = |at: f64, length: f64| if length > 1e-9 { super::fade_curve((at / length).clamp(0.0, 1.0)) } else { 1.0 };
        self.gain as f64 * rise(c - self.from, self.fade_in) * rise(self.to - c, self.fade_out)
    }
}

/// Where what plays for `length` starts when it is to start at `source`: no further than it can and
/// still play only what lies in `extent`.
pub fn slipped(source: f64, length: f64, extent: (f64, f64)) -> f64 {
    source.clamp(extent.0, (extent.1 - length).max(extent.0))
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

    /// Where in the content `p` of the original plays.
    pub fn content_of(&self, p: f64) -> f64 {
        if self.reversed { self.start + (self.source_end() - p) } else { self.start + (p - self.source) }
    }

    pub fn followed(&self, c: f64, shift: &dyn Fn(f64) -> f64) -> f64 {
        let by = shift(self.play(c));
        if self.reversed { c - by } else { c + by }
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
    /// `n`, heard in it, as it is in the original: the other way round where it plays backwards.
    pub fn source_note(&self, n: Note) -> Note {
        let from = |c: f64| if self.reversed { self.base - (c - self.start) } else { self.base + (c - self.start) };
        if self.reversed { Note { start: from(n.end()), ..n.backwards() } } else { Note { start: from(n.start), ..n } }
    }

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

/// A stretch of time that gives way when another is placed over it, cut back or split: a slice, a
/// MIDI clip's comp segment.
pub trait Span: Copy {
    fn span(&self) -> (f64, f64);
    /// The part of it from `from` to `to`, playing what it played there.
    fn part(&self, from: f64, to: f64) -> Self;
}

/// Makes room from `a` to `b` among `list`, leaving the ones `keep` says alone: every other there is
/// cut back to either side, or taken away when no more than `min` of it is left outside. Gives the
/// parts before the room (and those untouched), then the parts after it, a span cut in two having
/// one in each.
pub fn make_room<T: Span>(list: Vec<T>, (a, b): (f64, f64), keep: impl Fn(&T) -> bool, min: f64) -> (Vec<T>, Vec<T>) {
    let (mut kept, mut tails) = (Vec::new(), Vec::new());
    for o in list {
        let (start, end) = o.span();
        if keep(&o) || end <= a + 1e-9 || start >= b - 1e-9 {
            kept.push(o);
            continue;
        }
        if start < a - min {
            kept.push(o.part(start, a));
        }
        if end > b + min {
            tails.push(o.part(b, end));
        }
    }
    (kept, tails)
}

/// Puts `list` in order and cuts back each where the next begins: what two people cut at the same
/// time lies over one another, and cut back that way has both their cuts.
pub fn untangle<T: Span>(list: &mut Vec<T>) {
    list.sort_by(|a, b| a.span().0.total_cmp(&b.span().0));
    let starts: Vec<f64> = list.iter().skip(1).map(|s| s.span().0).chain([f64::INFINITY]).collect();
    for (s, next) in list.iter_mut().zip(starts) {
        let (start, end) = s.span();
        if end > next {
            *s = s.part(start, next);
        }
    }
    list.retain(|s| s.span().1 > s.span().0);
}

/// Joins neighbours in `list` (in order) that meet and that `join` makes one of.
pub fn merge<T: Span>(list: &mut Vec<T>, join: impl Fn(&T, &T) -> Option<T>) {
    let mut out: Vec<T> = Vec::with_capacity(list.len());
    for s in list.drain(..) {
        match out.last_mut() {
            Some(last) if (last.span().1 - s.span().0).abs() < 1e-9 => match join(last, &s) {
                Some(joined) => *last = joined,
                None => out.push(s),
            },
            _ => out.push(s),
        }
    }
    *list = out;
}

impl Span for Slice {
    fn span(&self) -> (f64, f64) {
        (self.start, self.end())
    }

    /// Its fades and crossfade stay only at edges it keeps.
    fn part(&self, from: f64, to: f64) -> Self {
        let source = if self.reversed { self.source + (self.end() - to) } else { self.source + (from - self.start) };
        let mut part = Slice { start: from, length: to - from, source, ..*self };
        if from > self.start + 1e-9 {
            part.fade_in = 0.0;
            part.crossfade = 0.0;
        }
        if to < self.end() - 1e-9 {
            part.fade_out = 0.0;
        }
        part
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
        untangle(&mut list);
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
        let id = super::ids::next_inside(self.next.max(self.list.iter().map(|s| s.id).max().unwrap_or(0) + 1));
        self.next = id + 1;
        id
    }

    pub fn get(&self, id: u32) -> Option<&Slice> {
        self.list.iter().find(|s| s.id == id)
    }

    fn get_mut(&mut self, id: u32) -> Option<&mut Slice> {
        self.list.iter_mut().find(|s| s.id == id)
    }

    /// Leaves the content from `a` to `b` silent: the slices there are cut back to either side, or
    /// taken away, what they play staying as it is. The content runs over `extent` when it isn't
    /// sliced yet. Says whether any slice is left: with none, the clip would play its original again.
    pub fn open(&mut self, a: f64, b: f64, extent: (f64, f64)) -> bool {
        self.begin(extent);
        self.make_gap(a, b, None);
        // One that crossfaded with what played there has nothing to crossfade with any more.
        for s in self.list.iter_mut().filter(|s| (s.start - b).abs() < 1e-9) {
            s.crossfade = 0.0;
        }
        !self.list.is_empty()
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
            self.list.push(Slice { id, start: extent.0, length: extent.1 - extent.0, source: extent.0, reversed: false, fade_in: 0.0, fade_out: 0.0, crossfade: 0.0, gain: 1.0 });
        }
    }

    /// The slice playing at `c`.
    pub fn at(&self, c: f64) -> Option<&Slice> {
        self.list.iter().find(|s| s.covers(c))
    }

    pub fn nearest(&self, p: f64) -> Option<&Slice> {
        let off = |s: &Slice| (s.source - p).max(p - s.source_end()).max(0.0);
        self.list.iter().min_by(|a, b| off(a).total_cmp(&off(b)))
    }

    /// The slice ending where `s` starts, which it can crossfade with.
    fn before(&self, s: &Slice) -> Option<&Slice> {
        self.list.iter().find(|o| (o.end() - s.start).abs() < 1e-9)
    }

    fn after(&self, s: &Slice) -> Option<&Slice> {
        self.list.iter().find(|o| (o.start - s.end()).abs() < 1e-9)
    }

    /// How far before and after the cut `l` and `s`, which meet there, can crossfade at most: `s` from as
    /// long before it as the original has more to play there, and `l` on as long after it.
    fn most(&self, l: &Slice, s: &Slice) -> (f64, f64) {
        (self.room(s).0.min(l.length).max(0.0), self.room(l).1.min(s.length).max(0.0))
    }

    /// How long before and after its start slice `id` crossfades with the one before it: as long on
    /// both sides, but where one of them has no more to play there, which the other side makes up for.
    pub fn crossing(&self, id: u32) -> (f64, f64) {
        let Some(s) = self.get(id) else { return (0.0, 0.0) };
        let Some(l) = self.before(s) else { return (0.0, 0.0) };
        let most = self.most(l, s);
        let after = (s.crossfade - (s.crossfade / 2.0).min(most.0)).min(most.1);
        ((s.crossfade - after).min(most.0), after)
    }

    /// How long slice `id` crossfades with the one before it: not at all without one, or where neither
    /// has more to play past the cut.
    pub fn crossfade_in(&self, id: u32) -> f64 {
        let (before, after) = self.crossing(id);
        before + after
    }

    /// How long slice `id` crossfades with the one after it.
    pub fn crossfade_out(&self, id: u32) -> f64 {
        self.get(id).and_then(|s| self.after(s)).map_or(0.0, |r| self.crossfade_in(r.id))
    }

    /// What plays at `c`: the slice there, or the two crossfading there; the original itself when
    /// there are no slices.
    pub fn voices(&self, c: f64) -> Vec<Voice> {
        if self.list.is_empty() {
            return vec![Voice { source: c, reversed: false, weight: 1.0 }];
        }
        let Some(s) = self.at(c) else { return Vec::new() };
        let voice = |x: &Slice, weight: f64| Voice { source: x.play(c), reversed: x.reversed, weight: weight.clamp(0.0, 1.0) as f32 };
        let (before, after) = self.crossing(s.id);
        if after > 0.0 && c < s.start + after {
            let l = self.before(s).expect("a crossfade has a slice before");
            let t = (c - (s.start - before)) / (before + after);
            return vec![voice(l, 1.0 - t), voice(s, t)];
        }
        if let Some(r) = self.after(s) {
            let (before, after) = self.crossing(r.id);
            if before > 0.0 && c >= s.end() - before {
                let t = (c - (s.end() - before)) / (before + after);
                return vec![voice(s, 1.0 - t), voice(r, t)];
            }
        }
        vec![voice(s, 1.0)]
    }

    /// The slices that start and end at `edges`, a clip's own, and don't crossfade there: how they
    /// fade there is how the clip does (see `Clip::fades`).
    pub fn at_edges(&self, edges: (f64, f64)) -> (Option<&Slice>, Option<&Slice>) {
        let first = self.list.iter().find(|s| (s.start - edges.0).abs() < 1e-9 && self.crossfade_in(s.id) <= 0.0);
        let last = self.list.iter().find(|s| (s.end() - edges.1).abs() < 1e-9 && self.crossfade_out(s.id) <= 0.0);
        (first, last)
    }

    /// What each slice plays from `a` to `b` of the content, past its edges where it crossfades,
    /// with how it fades in and out, but for the fades at the clip's own `edges`, which are the
    /// clip's; the original itself when there are no slices.
    pub fn stretches(&self, a: f64, b: f64, edges: (f64, f64)) -> Vec<(Stretch, Option<&Slice>)> {
        if self.list.is_empty() {
            return self.parts(a, b).into_iter().map(|(segment, _)| (Stretch { segment, from: a, to: b, fade_in: 0.0, fade_out: 0.0, gain: 1.0 }, None)).collect();
        }
        let (first, last) = self.at_edges(edges);
        let is = |edge: Option<&Slice>, s: &Slice| edge.is_some_and(|e| e.id == s.id);
        let mut out = Vec::new();
        for s in &self.list {
            let (into, out_of) = (self.crossing(s.id), self.after(s).map_or((0.0, 0.0), |r| self.crossing(r.id)));
            let (x_in, x_out) = (into.0 + into.1, out_of.0 + out_of.1);
            let (from, to) = (s.start - into.0, s.end() + out_of.1);
            let (start, end) = (from.max(a), to.min(b));
            if end - start <= 1e-9 {
                continue;
            }
            let segment = Segment { start, end, base: s.play(start), reversed: s.reversed };
            let fade_in = if x_in > 0.0 { x_in } else if is(first, s) { 0.0 } else { s.fade_in };
            let fade_out = if x_out > 0.0 { x_out } else if is(last, s) { 0.0 } else { s.fade_out };
            out.push((Stretch { segment, from, to, fade_in, fade_out, gain: s.gain }, Some(s)));
        }
        out
    }

    /// What sounds at `c` of the content: each slice playing there (two where slices crossfade), as
    /// the moment of the original it plays and its gain from its own, its fades and crossfades, as the audio
    /// plays them (see `stretches`, and there for `edges`).
    pub fn sounding(&self, c: f64, edges: (f64, f64)) -> Vec<(f64, f32)> {
        if self.list.is_empty() {
            return vec![(c, 1.0)];
        }
        let there = |t: &Stretch| c >= t.from - 1e-9 && c < t.to - 1e-9;
        self.stretches(f64::NEG_INFINITY, f64::INFINITY, edges).into_iter().filter(|(t, _)| there(t)).filter_map(|(t, s)| Some((s?.play(c), t.gain_at(c) as f32))).collect()
    }

    /// Where in the content `p` of the original plays: in every slice playing it, with the slice;
    /// where it is when there are no slices.
    pub fn heard_at(&self, p: f64) -> Vec<(f64, Option<u32>)> {
        if self.list.is_empty() {
            return vec![(p, None)];
        }
        self.list.iter().filter(|s| p >= s.source - 1e-9 && p <= s.source_end() + 1e-9).map(|s| (s.content_of(p), Some(s.id))).collect()
    }

    /// The moment of the original played at `c` of the content; none where no slice is.
    pub fn play(&self, c: f64) -> Option<f64> {
        if self.list.is_empty() { Some(c) } else { self.at(c).map(|s| s.play(c)) }
    }

    pub fn reversed_at(&self, c: f64) -> bool {
        self.at(c).is_some_and(|s| s.reversed)
    }

    /// What plays from `a` to `b` of the content: the slices there, cut to it, or the original
    /// itself when there are none.
    pub fn parts(&self, a: f64, b: f64) -> Vec<(Segment, Option<&Slice>)> {
        if self.list.is_empty() {
            return if b > a { vec![(Segment { start: a, end: b, base: a, reversed: false }, None)] } else { Vec::new() };
        }
        self.list.iter().filter_map(|s| s.segment(a, b).map(|g| (g, Some(s)))).collect()
    }

    /// What plays from `a` to `b`, the slices that play on from each other as one. Stretches no
    /// slice covers are left out.
    pub fn shown(&self, a: f64, b: f64) -> Vec<Segment> {
        let mut out: Vec<Segment> = Vec::new();
        for (g, _) in self.parts(a, b) {
            match out.last_mut() {
                Some(last) if last.reversed == g.reversed && (last.end - g.start).abs() < 1e-9 && (last.content_of(g.base) - g.start).abs() < 1e-6 => last.end = g.end,
                _ => out.push(g),
            }
        }
        out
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
        self.list.push(Slice { id, start: c, length: s.end() - c, source: right_source, fade_in: 0.0, crossfade: 0.0, ..s });
        self.sort();
        Some(id)
    }

    /// Sets aside `length` of new material past `past` and everything the slices play from, for a
    /// slice of its own: gives where it starts.
    pub fn fresh_material(&mut self, length: f64, past: f64) -> f64 {
        let start = self.extent.1.max(past).max(self.list.iter().map(|s| s.source_end()).fold(f64::MIN, f64::max)).ceil();
        self.extent.1 = start + length;
        start
    }

    /// A new slice from `start` for `length`, playing the material from `source`, over what was
    /// there. Gives its id.
    pub fn insert(&mut self, start: f64, length: f64, source: f64) -> u32 {
        let id = self.fresh();
        self.list.push(Slice { id, start, length, source, reversed: false, fade_in: 0.0, fade_out: 0.0, crossfade: 0.0, gain: 1.0 });
        self.place(id, start);
        id
    }

    /// Where what is written at `c` of the content goes: the stretch played on from there as one
    /// (over cuts that change nothing), a gap there first filled as `fill_gap` does. None outside
    /// `bounds` where no slice is.
    pub fn home(&mut self, c: f64, bounds: (f64, f64), past: f64) -> Option<Segment> {
        if self.at(c).is_none() {
            self.fill_gap(c, bounds, past)?;
        }
        self.shown(c, f64::INFINITY).into_iter().next()
    }

    /// Makes a slice fill the gap at `c` of the content, from the slice before it to the one after
    /// (none further than `bounds`), playing material set aside for it past `past`. Gives its id;
    /// none where a slice already plays or there is no room.
    pub fn fill_gap(&mut self, c: f64, bounds: (f64, f64), past: f64) -> Option<u32> {
        if self.at(c).is_some() || c < bounds.0 - 1e-9 || c >= bounds.1 {
            return None;
        }
        let from = self.list.iter().map(|s| s.end()).filter(|e| *e <= c + 1e-9).fold(bounds.0, f64::max);
        let to = self.list.iter().map(|s| s.start).filter(|b| *b >= c - 1e-9).fold(bounds.1, f64::min);
        if to - from < MIN_LENGTH {
            return None;
        }
        let source = self.fresh_material(to - from, past);
        Some(self.insert(from, to - from, source))
    }

    /// Makes slices `ids` play what slice `to` plays, sharing its material from then on: each as
    /// long as it was and the way round it was. Says whether any changed.
    pub fn link(&mut self, to: u32, ids: &[u32]) -> bool {
        let Some(t) = self.get(to).copied() else { return false };
        let mut any = false;
        for id in ids.iter().filter(|id| **id != to) {
            if let Some(s) = self.get_mut(*id) {
                any |= s.source != t.source;
                s.source = t.source;
            }
        }
        any
    }

    /// Joins slices `ids` into one from the first's start to the last's end, keeping the first's id;
    /// slices between them go. Slices that play on from each other (each the next stretch of the
    /// same material, the same way) join as they are; others only given `source`, where material
    /// set down for the joined slice starts. Gives its id: none for fewer than two, or slices that
    /// don't play on from each other without a `source`.
    pub fn join(&mut self, ids: &[u32], source: Option<f64>) -> Option<u32> {
        let mut picked: Vec<Slice> = self.list.iter().filter(|s| ids.contains(&s.id)).copied().collect();
        if picked.len() < 2 {
            return None;
        }
        picked.sort_by(|a, b| a.start.total_cmp(&b.start));
        let (first, last) = (picked[0], picked[picked.len() - 1]);
        let on = |a: &Slice, b: &Slice| {
            (a.end() - b.start).abs() < 1e-9 && a.reversed == b.reversed && a.gain == b.gain && if a.reversed { (b.source_end() - a.source).abs() < 1e-9 } else { (a.source_end() - b.source).abs() < 1e-9 }
        };
        let length = last.end() - first.start;
        let joined = if picked.windows(2).all(|w| on(&w[0], &w[1])) {
            Slice { length, source: if first.reversed { last.source } else { first.source }, fade_out: last.fade_out, ..first }
        } else {
            Slice { length, source: source?, reversed: false, fade_out: last.fade_out, ..first }
        };
        self.list.retain(|s| !ids.contains(&s.id) || s.id == first.id);
        *self.get_mut(first.id)? = joined;
        self.make_gap(joined.start, joined.end(), Some(first.id));
        Some(first.id)
    }

    /// Takes a slice away, leaving nothing in its place.
    pub fn remove(&mut self, id: u32) -> bool {
        let before = self.list.len();
        self.list.retain(|s| s.id != id);
        self.list.len() != before
    }

    /// Puts a slice to start at `start`, over what was there: the slices under it give way, cut
    /// back or taken away, so none overlap.
    pub fn place(&mut self, id: u32, start: f64) -> bool {
        let Some(s) = self.get_mut(id) else { return false };
        s.start = start;
        let (a, b) = (s.start, s.end());
        self.make_gap(a, b, Some(id));
        true
    }

    /// Makes room from `a` to `b`, for slice `keep` if one is given: the others there are cut back to
    /// either side.
    fn make_gap(&mut self, a: f64, b: f64, keep: Option<u32>) {
        let (kept, tails) = make_room(std::mem::take(&mut self.list), (a, b), |o| Some(o.id) == keep, MIN_LENGTH);
        self.list = kept;
        for mut t in tails {
            // The one tail keeps its slice's id; a slice cut in two by it gives the after part a new one.
            if self.list.iter().any(|s| s.id == t.id) {
                t.id = self.fresh();
            }
            self.list.push(t);
        }
        self.sort();
    }

    /// How far a slice can play on past its start and its end, from the original around its part.
    fn room(&self, s: &Slice) -> (f64, f64) {
        let (before, after) = (s.source - self.extent.0, self.extent.1 - s.source_end());
        if s.reversed { (after, before) } else { (before, after) }
    }

    /// Moves a slice's start to `to`, its end staying: it plays more or less of its part, over the
    /// slices before it, which give way. Grown past where the original starts or ends, it plays
    /// what lies there: more of the file, or silence.
    pub fn trim_start(&mut self, id: u32, to: f64) -> Option<f64> {
        let s = *self.get(id)?;
        let grow = (s.start - to).max(-(s.length - MIN_LENGTH));
        let slice = self.get_mut(id)?;
        slice.start -= grow;
        slice.length += grow;
        if !s.reversed {
            slice.source -= grow;
        }
        let grown = *slice;
        self.reach(&grown);
        self.make_gap(grown.start, grown.end(), Some(id));
        Some(grown.start)
    }

    /// Moves a slice's end to `to`, its start staying, over the slices after it, which give way (see
    /// `trim_start`).
    pub fn trim_end(&mut self, id: u32, to: f64) -> Option<f64> {
        let s = *self.get(id)?;
        let grow = (to - s.end()).max(-(s.length - MIN_LENGTH));
        let slice = self.get_mut(id)?;
        slice.length += grow;
        if s.reversed {
            slice.source -= grow;
        }
        let grown = *slice;
        self.reach(&grown);
        self.make_gap(grown.start, grown.end(), Some(id));
        Some(grown.end())
    }

    /// Widens what the slices play from to take in what `s` plays.
    fn reach(&mut self, s: &Slice) {
        self.extent = (self.extent.0.min(s.source), self.extent.1.max(s.source_end()));
    }

    /// Moves where slice `left` meets slice `right` to `to`: one grows as much as the other gives,
    /// both keeping their far edges and playing on from where they did. Dragged past the other's
    /// far edge, the growing one goes on over it and the slices beyond, which give way.
    pub fn move_meeting(&mut self, left: u32, right: u32, to: f64) -> Option<f64> {
        let (l, r) = (*self.get(left)?, *self.get(right)?);
        let meet = r.start;
        if (l.end() - meet).abs() > 1e-9 {
            return None;
        }
        // The one giving way first, as long as it lasts, so the other grows into room made.
        if to > meet {
            if to < r.end() - MIN_LENGTH {
                self.trim_start(right, to);
            }
            self.trim_end(left, to)
        } else {
            if to > l.start + MIN_LENGTH {
                self.trim_end(left, to);
            }
            self.trim_start(right, to)
        }
    }

    /// Makes a slice play the part of the original from `source`, where it is.
    pub fn slip(&mut self, id: u32, source: f64) -> Option<f64> {
        let extent = self.extent;
        let s = self.get_mut(id)?;
        s.source = slipped(source, s.length, extent);
        Some(s.source)
    }

    /// Makes slice `id` play from `source` of the material, past where the slices could slip it to:
    /// for material set down for it alone.
    pub fn slip_to(&mut self, id: u32, source: f64) -> bool {
        let Some(s) = self.get_mut(id) else { return false };
        s.source = source;
        let end = source + s.length;
        self.extent.1 = self.extent.1.max(end);
        true
    }

    /// Plays a slice's part the other way.
    pub fn flip(&mut self, id: u32) -> bool {
        let Some(s) = self.get_mut(id) else { return false };
        s.reversed = !s.reversed;
        std::mem::swap(&mut s.fade_in, &mut s.fade_out);
        true
    }

    /// Sets how loud a slice is, on top of its clip.
    pub fn set_gain(&mut self, id: u32, gain: f32) -> bool {
        let Some(s) = self.get_mut(id) else { return false };
        s.gain = gain;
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

    /// Copies of `slices` starting `at` on, as far apart as they were, over what was there.
    /// Gives their ids.
    pub fn paste(&mut self, slices: &[Slice], at: f64) -> Vec<u32> {
        let Some(first) = slices.iter().map(|s| s.start).min_by(f64::total_cmp) else { return Vec::new() };
        self.paste_from(slices, at, first)
    }

    /// Copies of `slices` placed so that `origin` lands at `at`, over what was there. Gives their ids.
    pub fn paste_from(&mut self, slices: &[Slice], at: f64, origin: f64) -> Vec<u32> {
        let mut ids = Vec::new();
        for s in slices {
            let id = self.fresh();
            self.list.push(Slice { id, start: at + s.start - origin, ..*s });
            ids.push(id);
            self.place(id, at + s.start - origin);
        }
        ids
    }

    /// A copy of a slice starting at `at`.
    pub fn duplicate(&mut self, id: u32, at: f64) -> Option<u32> {
        let s = *self.get(id)?;
        self.paste(&[s], at).first().copied()
    }

    /// Makes the slices `left` and `right`, which meet, crossfade over `length` around the cut (see
    /// `crossing`): each plays on past it into the other's time, as far as the original has more to play
    /// on that side. Gives the crossfade made, none when neither has more or they don't meet.
    pub fn crossfade(&mut self, left: u32, right: u32, length: f64) -> Option<f64> {
        let (l, r) = (*self.get(left)?, *self.get(right)?);
        if (l.end() - r.start).abs() > 1e-9 {
            return None;
        }
        self.get_mut(right)?.crossfade = length.max(0.0);
        let made = self.crossfade_in(right);
        self.get_mut(right)?.crossfade = made;
        (made > 1e-9).then_some(made)
    }

    /// How long `left` and `right`, which meet, crossfade when that is to end `reach` from the cut.
    pub fn crossfade_reaching(&self, left: u32, right: u32, reach: f64) -> f64 {
        let (Some(l), Some(r)) = (self.get(left), self.get(right)) else { return 0.0 };
        let most = self.most(l, r);
        most.0.min(reach) + most.1.min(reach)
    }

    /// Stretches the slices with the content by `k`.
    pub fn scale(&mut self, k: f64) {
        for s in &mut self.list {
            s.start *= k;
            s.length *= k;
            s.source *= k;
            s.fade_in *= k;
            s.fade_out *= k;
            s.crossfade *= k;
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

    pub fn follow(&mut self, shift: &dyn Fn(f64) -> f64) {
        let before = std::mem::take(&mut self.list);
        let starts: Vec<f64> = before.iter().map(|s| s.followed(s.start, shift)).collect();
        self.list = before
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let own = s.followed(s.end(), shift);
                let end = match (before.get(i + 1), starts.get(i + 1)) {
                    (Some(next), Some(at)) if (s.end() - next.start).abs() < 1e-9 => *at,
                    (_, Some(at)) => own.min(*at),
                    _ => own,
                };
                let length = (end - starts[i]).max(MIN_LENGTH);
                let source = if s.reversed { s.source_end() + shift(s.source_end()) - length } else { s.source + shift(s.source) };
                Slice { start: starts[i], length, source, ..*s }
            })
            .collect();
        untangle(&mut self.list);
        self.extent = (self.extent.0 + shift(self.extent.0), self.extent.1 + shift(self.extent.1));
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
        // A crossfade belongs to its cut, which turns around with the rest.
        let mirror = |p: f64| if p > a + 1e-9 && p < b - 1e-9 { a + b - p } else { p };
        let crossfades: Vec<(f64, f64)> = self.list.iter().map(|s| (mirror(s.start), s.crossfade)).collect();
        for s in self.list.iter_mut().filter(|s| s.start >= a - 1e-9 && s.end() <= b + 1e-9) {
            s.start = a + b - s.end();
            s.reversed = !s.reversed;
            std::mem::swap(&mut s.fade_in, &mut s.fade_out);
        }
        for s in &mut self.list {
            s.crossfade = crossfades.iter().find(|c| (c.0 - s.start).abs() < 1e-9).map_or(0.0, |c| c.1);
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
            && s.gain == 1.0
        {
            self.list.clear();
        }
    }

    /// Joins all slices that play on from each other (see `heal`).
    pub fn heal_all(&mut self) {
        let meet: Vec<f64> = self.list.iter().map(|s| s.end()).collect();
        meet.into_iter().for_each(|at| {
            self.heal(at);
        });
    }

    /// Joins the slices that meet at `at` back into one when they play on from each other. Says
    /// whether the cut there is gone.
    fn heal(&mut self, at: f64) -> bool {
        let left = self.list.iter().position(|s| (s.end() - at).abs() < 1e-9);
        let right = self.list.iter().position(|s| (s.start - at).abs() < 1e-9);
        let (Some(l), Some(r)) = (left, right) else { return true };
        let (ls, rs) = (self.list[l], self.list[r]);
        let continues = ls.reversed == rs.reversed && ls.gain == rs.gain && ls.fade_out == 0.0 && rs.fade_in == 0.0 && rs.crossfade == 0.0 && if ls.reversed { (rs.source_end() - ls.source).abs() < 1e-6 } else { (ls.source_end() - rs.source).abs() < 1e-6 };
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
    /// backwards. With each, the slice it comes from. Notes don't crossfade.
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
                    part = Note { start: g.content_of(part.end()), ..part.backwards() };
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
    fn slices_move_over_others_and_never_overlap() {
        let mut s = sliced((0.0, 8.0), &[2.0, 4.0]);
        let (a, b, c) = (s.at(1.0).unwrap().id, s.at(3.0).unwrap().id, s.at(5.0).unwrap().id);
        s.place(b, 6.0);
        assert_eq!((s.play(3.0), s.play(6.5), s.play(5.0)), (None, Some(2.5), Some(5.0)), "a gap where it was; the slice under it cut back");
        s.trim_end(c, 5.0);
        assert_eq!(s.trim_start(b, 5.5), Some(5.5));
        assert_eq!(s.play(5.5), Some(1.5), "growing at its start plays more of the part before");
        assert_eq!(s.slip(b, 7.0), Some(5.5), "a part ends with the original");
        let copy = s.duplicate(b, 9.0).unwrap();
        assert_eq!(s.play(9.5), Some(6.0));
        assert_eq!(s.trim_end(copy, 4.0).unwrap(), 9.0 + MIN_LENGTH, "no shorter than the shortest");
        // Pasted into the middle of one, it cuts that one in two around it.
        s.paste(&[*s.get(c).unwrap()], 0.5);
        let spans: Vec<(f64, f64)> = s.iter().filter(|x| x.end() <= 2.0 + 1e-9).map(|x| (x.start, x.end())).collect();
        assert_eq!(spans, vec![(0.0, 0.5), (0.5, 1.5), (1.5, 2.0)]);
        assert_eq!(s.play(1.75), Some(1.75), "the part after it plays on as it did");
        assert!(s.get(a).is_some());
        for w in s.windows(2) {
            assert!(w[0].end() <= w[1].start + 1e-9, "no overlaps: {:?}", &s[..]);
        }
    }

    #[test]
    fn trims_go_over_the_slices_there_and_meetings_move_both() {
        let mut s = sliced((0.0, 8.0), &[2.0, 4.0, 6.0]);
        let (a, b, c, d) = (s.at(1.0).unwrap().id, s.at(3.0).unwrap().id, s.at(5.0).unwrap().id, s.at(7.0).unwrap().id);
        // The meeting of the first two, moved: the first grows into the second, which plays on.
        assert_eq!(s.move_meeting(a, b, 2.5), Some(2.5));
        assert_eq!((s.get(a).unwrap().end(), s.get(b).unwrap().start, s.get(b).unwrap().end()), (2.5, 2.5, 4.0));
        assert_eq!((s.play(2.25), s.play(3.0)), (Some(2.25), Some(3.0)), "each plays what it played there");
        assert_eq!(s.move_meeting(a, b, 1.0), Some(1.0));
        assert_eq!(s.play(1.5), Some(1.5), "the second plays more of its part before");
        assert_eq!(s.move_meeting(a, c, 3.0), None, "only slices that meet");
        // Past the other's far edge the growing one goes on, over it and what follows.
        let mut past = s.clone();
        assert_eq!(past.move_meeting(a, b, 5.0), Some(5.0));
        assert!(past.get(b).is_none(), "the one it went over is gone: {:?}", &past[..]);
        assert_eq!(past.get(c).map(|x| (x.start, x.end())), Some((5.0, 6.0)), "the next one is cut back");
        assert_eq!(past.get(a).map(|x| x.end()), Some(5.0));
        // A slice's end dragged over the next ones: they give way, cut back or gone.
        s.trim_end(b, 0.0);
        s.trim_start(d, 6.0);
        assert_eq!(s.trim_end(a, 6.5), Some(6.5));
        assert!(s.get(b).is_none() && s.get(c).is_none(), "the slices it covers are gone: {:?}", &s[..]);
        assert_eq!(s.get(d).map(|x| (x.start, x.source)), Some((6.5, 6.5)), "the one it reaches is cut back");
        assert_eq!(s.trim_start(d, 1.0), Some(1.0));
        assert_eq!(s.get(a).map(|x| x.end()), Some(1.0));
        for w in s.windows(2) {
            assert!(w[0].end() <= w[1].start + 1e-9, "no overlaps: {:?}", &s[..]);
        }
    }

    #[test]
    fn slices_playing_on_from_each_other_join_as_they_are() {
        let mut s = sliced((0.0, 8.0), &[2.0, 4.0]);
        let (a, b, c) = (s.at(1.0).unwrap().id, s.at(3.0).unwrap().id, s.at(5.0).unwrap().id);
        assert_eq!(s.join(&[a, b], None), Some(a));
        assert_eq!(s.get(a).map(|x| (x.start, x.length, x.source)), Some((0.0, 4.0, 0.0)));
        assert!(s.get(b).is_none());
        // Moved apart in the original, they no longer play on from each other: only with material set down.
        s.slip(c, 0.0);
        assert_eq!(s.join(&[a, c], None), None);
        assert_eq!(s.join(&[a, c], Some(20.0)), Some(a));
        assert_eq!(s.get(a).map(|x| (x.start, x.length, x.source)), Some((0.0, 8.0, 20.0)));
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn reversed_slices_cut_trim_and_play_backwards() {
        let mut s = sliced((0.0, 8.0), &[4.0]);
        let first = s.at(1.0).unwrap().id;
        s.flip(first);
        assert_eq!(s.play(0.0), Some(4.0));
        let right = s.cut(1.0, (0.0, 8.0)).unwrap();
        assert_eq!((s.play(0.5), s.play(1.0), s.play(3.5)), (Some(3.5), Some(3.0), Some(0.5)));
        // Longer than it has to play, as one was reported to stop short: past where the original
        // starts it goes on, silent.
        assert_eq!(s.trim_end(right, 6.0), Some(6.0));
        assert_eq!((s.get(right).unwrap().source, s.play(4.0), s.play(5.0)), (-2.0, Some(0.0), Some(-1.0)));
        assert_eq!(s.extent, (-2.0, 8.0));
        let next = s.at(7.0).unwrap().id;
        assert_eq!(s.move_meeting(right, next, 7.0), Some(7.0), "and where it meets the next one");
        assert_eq!((s.get(right).unwrap().end(), s.get(next).unwrap().start, s.play(7.5)), (7.0, 7.0, Some(7.5)));
    }

    #[test]
    fn a_stretch_opened_is_silent_and_the_rest_plays_as_it_did() {
        let mut s = Slices::default();
        assert!(s.open(2.0, 4.0, (0.0, 8.0)));
        assert_eq!((s.play(1.0), s.play(2.0), s.play(3.5), s.play(4.0)), (Some(1.0), None, None, Some(4.0)));
        assert_eq!(s.len(), 2);
        assert!(s.open(6.0, 9.0, (0.0, 8.0)));
        assert_eq!((s.play(5.0), s.play(7.0)), (Some(5.0), None));
        assert!(!s.open(0.0, 6.0, (0.0, 8.0)), "nothing left to play");
    }

    #[test]
    fn meeting_slices_crossfade_across_the_cut_only_with_more_to_play() {
        let mut s = sliced((0.0, 8.0), &[4.0]);
        let (l, r) = (s.at(1.0).unwrap().id, s.at(5.0).unwrap().id);
        assert_eq!(s.crossfade(l, r, 1.0), Some(1.0));
        assert_eq!((s.get(l).unwrap().end(), s.get(r).unwrap().start), (4.0, 4.0), "they still only meet");
        let mix = |c: f64| s.voices(c).iter().map(|v| (v.source, v.weight)).collect::<Vec<_>>();
        assert_eq!(mix(3.75), vec![(3.75, 0.75), (3.75, 0.25)], "the right one plays from before its start");
        assert_eq!(mix(2.0), vec![(2.0, 1.0)]);
        let stretches: Vec<(f64, f64, f64, f64)> = s.stretches(0.0, 8.0, (0.0, 8.0)).iter().map(|(x, _)| (x.segment.start, x.segment.end, x.fade_in, x.fade_out)).collect();
        assert_eq!(stretches, vec![(0.0, 4.5, 0.0, 1.0), (3.5, 8.0, 1.0, 0.0)]);
        // Re-pointed to where the original starts: nothing before it to play, so the left one plays on longer.
        let mut t = sliced((0.0, 8.0), &[4.0]);
        let (l, r) = (t.at(1.0).unwrap().id, t.at(5.0).unwrap().id);
        t.slip(r, 0.0);
        assert_eq!((t.crossfade_reaching(l, r, 1.0), t.crossfade(l, r, 1.0), t.crossing(r)), (1.0, Some(1.0), (0.0, 1.0)));
        let mix = |t: &Slices, c: f64| t.voices(c).iter().map(|v| (v.source, v.weight)).collect::<Vec<_>>();
        assert_eq!((mix(&t, 3.9), mix(&t, 4.25)), (vec![(3.9, 1.0)], vec![(4.25, 0.75), (0.25, 0.25)]));
        let stretches = |t: &Slices| t.stretches(0.0, 8.0, (0.0, 8.0)).iter().map(|(x, _)| (x.segment.start, x.segment.end, x.fade_in, x.fade_out)).collect::<Vec<_>>();
        assert_eq!(stretches(&t), vec![(0.0, 5.0, 0.0, 1.0), (4.0, 8.0, 1.0, 0.0)]);
        // Turned around, it is before the cut.
        t.reverse(0.0, 8.0, (0.0, 8.0));
        assert_eq!((t.crossing(l), stretches(&t)), ((1.0, 0.0), vec![(0.0, 4.0, 0.0, 1.0), (3.0, 8.0, 1.0, 0.0)]));
        // Hardly anything before it: as far as that goes, and the rest after.
        let mut some = sliced((0.0, 8.0), &[4.0]);
        some.slip(r, 0.25);
        let length = some.crossfade_reaching(l, r, 1.0);
        assert_eq!((length, some.crossfade(l, r, length), some.crossing(r)), (1.25, Some(1.25), (0.25, 1.0)));
        // Neither has more to play.
        some.slip(r, 0.0);
        some.slip(l, 4.0);
        assert_eq!((some.crossfade_reaching(l, r, 1.0), some.crossfade(l, r, 1.0)), (0.0, None));
        let mut apart = sliced((0.0, 8.0), &[4.0]);
        let (l, r) = (apart.at(1.0).unwrap().id, apart.at(5.0).unwrap().id);
        apart.trim_start(r, 5.0);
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

    #[test]
    fn the_fade_at_a_clips_edge_is_set_whichever_of_the_two_is_asked() {
        let mut p = crate::model::Project::empty();
        let mut clip = p.new_clip(crate::model::ClipKind::Audio, 0.0, 8.0);
        let second = clip.content.slices_mut().cut(4.0, (0.0, 8.0)).unwrap();
        let first = clip.content.slices().at(1.0).unwrap().id;
        clip.content.slices_mut().set_fades(first, Some(0.5), Some(0.25));
        clip.fade_in = 1.0;
        assert_eq!(clip.fades(), (1.0, 0.0), "one at each edge");
        clip.set_fades(Some(0.25), None);
        assert_eq!(clip.fades(), (0.25, 0.0), "and none under it that is longer");
        assert!(clip.set_slice_fades(first, Some(2.0), Some(1.0)) && clip.set_slice_fades(second, Some(0.5), Some(3.0)));
        assert_eq!(clip.fades(), (2.0, 3.0), "a slice's at the clip's edge is the clip's");
        let own = |id: u32| clip.content.slices().get(id).map(|s| (s.fade_in, s.fade_out)).unwrap();
        assert_eq!((own(first), own(second)), ((0.0, 1.0), (0.5, 0.0)), "at its other edge its own");
    }

    #[test]
    fn a_clip_slips_as_far_as_there_is_something_to_play_and_goes_round_its_loop() {
        let mut p = crate::model::Project::empty();
        let mut clip = p.new_clip(crate::model::ClipKind::Audio, 4.0, 4.0);
        clip.offset = 2.0;
        let at = |clip: &mut crate::model::Clip, offset: f64| {
            clip.slip(offset, Some(10.0), 1.0);
            assert_eq!((clip.start, clip.length), (4.0, 4.0));
            clip.offset
        };
        assert_eq!((at(&mut clip, 5.0), at(&mut clip, 9.0), at(&mut clip, -1.0)), (5.0, 6.0, 0.0));
        // Its slices all go along, and are what there is to play.
        clip.content.slices_mut().cut(3.0, (1.0, 7.0)).unwrap();
        clip.offset = 2.0;
        let slices = clip.content.slices().clone();
        assert_eq!((at(&mut clip, 0.0), at(&mut clip, 5.0)), (1.0, 3.0));
        assert_eq!(*clip.content.slices(), slices);
        clip.loop_region = Some((1.0, 3.0));
        assert_eq!((at(&mut clip, 2.5), at(&mut clip, 3.5), at(&mut clip, 0.5)), (2.5, 1.5, 2.5));
        assert_eq!(clip.loop_region, Some((1.0, 3.0)));
        // Warped, a file ends where its markers have it end.
        let mut clip = p.new_clip(crate::model::ClipKind::Audio, 4.0, 4.0);
        if let crate::model::ClipContent::Audio(m) = &mut clip.content {
            m.tempo = Some(120.0);
        }
        clip.slip(100.0, Some(10.0), 1.0);
        assert_eq!(clip.offset, 16.0, "ten seconds at 120 are twenty beats");
    }

    #[test]
    fn a_clip_has_fades_at_its_ends_and_others_in_its_loop() {
        let mut p = crate::model::Project::empty();
        let t = p.add_track("A");
        let mut clip = p.new_clip(crate::model::ClipKind::Audio, 0.0, 8.0);
        clip.set_end_fades(Some(1.0), Some(2.0));
        assert_eq!((clip.fades(), clip.end_fades()), ((1.0, 2.0), (1.0, 2.0)), "without a loop there is one at each edge");
        clip.set_fades(Some(7.0), None);
        assert_eq!(clip.fades(), (6.0, 2.0), "neither goes into the other");
        clip.set_fades(Some(1.0), None);
        // Looped, they stay where they are; its passes have others.
        clip.set_loop(Some((0.0, 2.0)));
        assert_eq!((clip.fades(), clip.end_fades()), ((0.0, 0.0), (1.0, 2.0)));
        clip.set_fades(Some(0.5), Some(0.25));
        clip.set_end_fades(Some(5.0), Some(4.0));
        assert_eq!((clip.fades(), clip.end_fades()), ((0.5, 0.25), (5.0, 3.0)));
        let whole = clip.clone();
        let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
        assert!(near(whole.fade_gain(1.0), crate::model::fade_curve(0.2) as f32) && near(whole.fade_gain(2.0), 0.0));
        // Not looped any more, it has the loop's where it has none itself.
        let mut off = clip.clone();
        off.fade_in = 0.0;
        off.set_loop(None);
        assert_eq!((off.fades(), off.loop_fades), ((0.5, 3.0), (0.0, 0.0)));
        // One linked to it does the same.
        let mut linked = whole.clone();
        linked.set_shared(&off.shared());
        assert_eq!(linked.fades(), (5.0, 3.0));

        // Split, each part keeps the fade at the end it has, and none is at the cut.
        let id = clip.id;
        p.track_mut(t).unwrap().clips.push(clip.clone());
        let right = p.split_clip(id, 3.0).unwrap();
        let ends = |p: &crate::model::Project, id| p.clip(id).map(|c| (c.end_fades(), c.loop_fades)).unwrap();
        assert_eq!((ends(&p, id), ends(&p, right)), (((3.0, 0.0), (0.5, 0.25)), ((0.0, 3.0), (0.5, 0.25))));

        // Joined, it sounds as it did: fades longer than a pass go over the whole. (At its very ends it
        // has that one fade and not its first and last passes' under it.)
        p.track_mut(t).unwrap().clips = vec![clip];
        let made = p.join_range(0.0, 8.0, &[t]).unwrap();
        let joined = p.clip(made[0]).unwrap();
        let level = |c: &crate::model::Clip, b: f64| c.fade_gain(b) * c.content.slices().sounding(c.content_at(b - c.start), c.visible_content()).iter().map(|s| s.1).sum::<f32>();
        for b in (6..77).map(|b| b as f64 / 10.0 + 0.01) {
            assert!(near(level(joined, b), level(&whole, b)), "at {b}: {} for {}", level(joined, b), level(&whole, b));
        }
        // Stretched they stretch along; the launcher goes round without an end.
        let mut long = whole.clone();
        long.stretch_to(16.0, 0.5);
        assert_eq!((long.end_fades(), long.loop_fades), ((10.0, 6.0), (1.0, 0.5)));
        let round = crate::model::launcher::looped(&whole, 4.0, 0.0, 0.0, 20.0);
        assert_eq!((round.end_fades(), round.fades()), ((5.0, 0.0), (0.5, 0.25)));
    }
}
