use super::Scale;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Section {
    pub start: f64,
    pub beats_per_bar: u32,
    /// How late every second `swing_unit` comes, from 0 (straight) to 1 (a triplet feel).
    pub swing: f64,
    /// The note value that swings, in beats: a 16th swings 16ths.
    pub swing_unit: f64,
    pub scale: Option<Scale>,
}

/// The swing unit a section starts with: 16ths.
pub const SWING_UNIT: f64 = 0.25;

/// How a section swings, from `origin` on: every second `unit` comes late, the one before it
/// stretched and the one it starts squeezed, so the beats in between stay where they are.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Groove {
    pub origin: f64,
    pub unit: f64,
    pub amount: f64,
}

impl Default for Groove {
    fn default() -> Self {
        Self { origin: 0.0, unit: SWING_UNIT, amount: 0.0 }
    }
}

impl Groove {
    /// How late the second unit of a pair comes, in beats: a third of a unit at full swing (a
    /// triplet's feel), half of one at 1.5 (a dotted one's); early, below none.
    fn late(&self) -> f64 {
        self.amount.clamp(-1.0, 1.5) * self.unit / 3.0
    }

    pub fn straight(&self) -> bool {
        self.late().abs() <= 1e-12 || self.unit <= 0.0
    }

    /// The step of a `grid` written straight nearest `t`, heard as this swings it.
    pub fn snap(&self, t: f64, grid: f64) -> f64 {
        self.heard((self.written(t) / grid).round() * grid)
    }

    /// Where `beat` as written is heard.
    pub fn heard(&self, beat: f64) -> f64 {
        if self.straight() {
            return beat;
        }
        let (g, d) = (self.unit, self.late());
        let rel = beat - self.origin;
        let pair = (rel / (2.0 * g)).floor() * 2.0 * g;
        let x = rel - pair;
        let y = if x < g { x * (g + d) / g } else { g + d + (x - g) * (g - d) / g };
        self.origin + pair + y
    }

    /// Where a beat heard at `beat` is written: the way back from `heard`.
    pub fn written(&self, beat: f64) -> f64 {
        if self.straight() {
            return beat;
        }
        let (g, d) = (self.unit, self.late());
        let rel = beat - self.origin;
        let pair = (rel / (2.0 * g)).floor() * 2.0 * g;
        let y = rel - pair;
        let x = if y < g + d { y * g / (g + d) } else { g + (y - g - d) * g / (g - d) };
        self.origin + pair + x
    }
}

/// The song's swing: each section's groove from where it starts. Everything on the grid plays
/// through it: what is written at a beat is heard at `heard` of it.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Swing {
    sections: Vec<Groove>,
    /// A swing of what plays through it, before the song's own: an arpeggio's.
    own: Groove,
}

impl Swing {
    pub fn new(sections: &[Section]) -> Self {
        Self { sections: sections.iter().map(|s| Groove { origin: s.start, unit: s.swing_unit, amount: s.swing }).collect(), own: Groove::default() }
    }

    pub fn straight(&self) -> bool {
        self.own.straight() && self.sections.iter().all(Groove::straight)
    }

    /// One groove throughout: a pattern's, swinging from its first step.
    pub fn only(groove: Groove) -> Self {
        Self { sections: vec![groove], own: Groove::default() }
    }

    /// The same for something that swings by itself as `own` first.
    pub fn after(self, own: Groove) -> Self {
        Self { own, ..self }
    }

    /// The groove of the section `beat` is in (a section starts at the same beat written or heard).
    pub fn at(&self, beat: f64) -> Groove {
        let i = self.sections.partition_point(|g| g.origin <= beat + 1e-9);
        self.sections.get(i.saturating_sub(1)).copied().unwrap_or_default()
    }

    pub fn heard(&self, beat: f64) -> f64 {
        let beat = self.own.heard(beat);
        self.at(beat).heard(beat)
    }

    pub fn written(&self, beat: f64) -> f64 {
        self.own.written(self.at(beat).written(beat))
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Span {
    start: f64,
    bpb: f64,
    bar: i64,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Bars {
    spans: Vec<Span>,
}

impl Bars {
    pub fn new(sections: &[Section]) -> Self {
        let mut spans: Vec<Span> = Vec::with_capacity(sections.len().max(1));
        for s in sections {
            let bpb = s.beats_per_bar.max(1) as f64;
            let bar = match spans.last() {
                Some(prev) if s.start > prev.start => prev.bar + ((s.start - prev.start) / prev.bpb - 1e-9).ceil() as i64,
                Some(_) => continue,
                None => 0,
            };
            spans.push(Span { start: s.start, bpb, bar });
        }
        if spans.is_empty() {
            spans.push(Span { start: 0.0, bpb: 4.0, bar: 0 });
        }
        Self { spans }
    }

    /// Bars of four with room for `sections` sections, to `copy` a song's into without allocating.
    pub fn with_room(sections: usize) -> Self {
        let mut spans = Vec::with_capacity(sections.max(1));
        spans.push(Span { start: 0.0, bpb: 4.0, bar: 0 });
        Self { spans }
    }

    /// Becomes `other`, with as many of its sections as there is room for.
    pub fn copy(&mut self, other: &Bars) {
        if self != other {
            let room = self.spans.capacity();
            self.spans.clear();
            self.spans.extend(other.spans.iter().take(room));
        }
    }

    fn span(&self, beat: f64) -> &Span {
        let i = self.spans.partition_point(|s| s.start <= beat + 1e-9);
        &self.spans[i.saturating_sub(1)]
    }

    pub fn beats_per_bar(&self, beat: f64) -> f64 {
        self.span(beat).bpb
    }

    pub fn bar_at(&self, beat: f64) -> (i64, f64, f64) {
        let s = self.span(beat);
        let n = ((beat - s.start) / s.bpb + 1e-9).floor();
        (s.bar + n as i64, s.start + n * s.bpb, s.bpb)
    }

    /// Where the group of `bars` bars `beat` is in starts and ends, counted from where its section
    /// starts and cut short where the next one does.
    pub fn group_at(&self, beat: f64, bars: i64) -> (f64, f64) {
        let s = self.span(beat);
        let long = bars.max(1) as f64 * s.bpb;
        let start = s.start + ((beat - s.start) / long + 1e-9).floor() * long;
        let next = self.spans.iter().map(|s| s.start).find(|n| *n > s.start + 1e-9).unwrap_or(f64::INFINITY);
        (start, (start + long).min(next))
    }

    pub fn is_bar_line(&self, beat: f64) -> bool {
        let (_, start, bpb) = self.bar_at(beat);
        (beat - start).abs() < 1e-6 || (start + bpb - beat).abs() < 1e-6
    }

    pub fn bar_end(&self, beat: f64) -> f64 {
        let (_, start, bpb) = self.bar_at(beat);
        let next = self.spans.iter().map(|s| s.start).find(|s| *s > start + 1e-9).unwrap_or(f64::INFINITY);
        (start + bpb).min(next)
    }

    pub fn bar_lines(&self, from: f64, to: f64) -> Vec<(i64, f64)> {
        let mut out = Vec::new();
        let (mut bar, mut start, _) = self.bar_at(from);
        while start <= to && out.len() < 100_000 {
            out.push((bar, start));
            start = self.bar_end(start);
            bar = self.bar_at(start).0;
            if !start.is_finite() {
                break;
            }
        }
        out
    }

    pub fn snap_to_bar(&self, beat: f64) -> f64 {
        let (_, start, _) = self.bar_at(beat);
        let end = self.bar_end(beat);
        if beat - start <= end - beat { start } else { end }
    }

    pub fn format_position(&self, beat: f64) -> String {
        let (bar, start, _) = self.bar_at(beat);
        let in_bar = (beat - start).max(0.0);
        let b = in_bar.floor();
        let sixteenth = ((in_bar - b) * 4.0).floor();
        let ticks = (((in_bar - b) * 4.0 - sixteenth) * 100.0).floor();
        format!("{:>3}.{}.{}.{:02}", bar + 1, b as i64 + 1, sixteenth as i64 + 1, ticks as i64)
    }

    pub fn format_bar(&self, beat: f64) -> String {
        format!("{}", self.bar_at(beat).0 + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section(start: f64, beats_per_bar: u32) -> Section {
        Section { start, beats_per_bar, swing: 0.0, swing_unit: SWING_UNIT, scale: None }
    }

    #[test]
    fn bars_follow_time_signature_changes() {
        let bars = Bars::new(&[section(0.0, 4), section(8.0, 3), section(14.0, 4)]);
        assert_eq!(bars.bar_at(0.0), (0, 0.0, 4.0));
        assert_eq!(bars.bar_at(7.5), (1, 4.0, 4.0));
        assert_eq!(bars.bar_at(8.0), (2, 8.0, 3.0));
        assert_eq!(bars.bar_at(12.0), (3, 11.0, 3.0));
        assert_eq!(bars.bar_at(14.0), (4, 14.0, 4.0));
        assert_eq!(bars.format_position(12.5).trim(), "4.2.3.00");
        let lines: Vec<f64> = bars.bar_lines(0.0, 18.0).into_iter().map(|l| l.1).collect();
        assert_eq!(lines, vec![0.0, 4.0, 8.0, 11.0, 14.0, 18.0]);
        assert!(bars.is_bar_line(11.0));
        assert!(!bars.is_bar_line(12.0));
        assert_eq!(bars.snap_to_bar(12.0), 11.0);
    }

    #[test]
    fn a_change_inside_a_bar_cuts_that_bar_short() {
        let bars = Bars::new(&[section(0.0, 4), section(6.0, 3)]);
        let lines: Vec<(i64, f64)> = bars.bar_lines(0.0, 9.0);
        assert_eq!(lines, vec![(0, 0.0), (1, 4.0), (2, 6.0), (3, 9.0)]);
    }

    #[test]
    fn swing_delays_every_second_unit_and_undoes() {
        let g = Groove { origin: 0.0, unit: 0.5, amount: 1.0 };
        assert!((g.heard(0.5) - 2.0 / 3.0).abs() < 1e-9, "a full swing of 8ths is a triplet feel");
        assert!((g.heard(1.0) - 1.0).abs() < 1e-9 && (g.heard(0.0)).abs() < 1e-9, "beats stay");
        assert!((g.heard(0.25) - 1.0 / 3.0).abs() < 1e-9, "the first 8th stretches");
        for k in 0..40 {
            let b = k as f64 * 0.137;
            assert!((g.written(g.heard(b)) - b).abs() < 1e-9, "{b}");
        }
        let swing = Swing::new(&[Section { swing: 0.5, ..section(0.0, 4) }, section(8.0, 4)]);
        assert!(swing.heard(0.25) > 0.25 && (swing.heard(8.25) - 8.25).abs() < 1e-12, "only the swung section");
    }
}
