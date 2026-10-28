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
    /// How late the second unit of a pair comes, in beats: a third of a unit at full swing.
    fn late(&self) -> f64 {
        self.amount.clamp(0.0, 1.0) * self.unit / 3.0
    }

    pub fn straight(&self) -> bool {
        self.late() <= 1e-12 || self.unit <= 0.0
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
pub struct Swing(Vec<Groove>);

impl Swing {
    pub fn new(sections: &[Section]) -> Self {
        Self(sections.iter().map(|s| Groove { origin: s.start, unit: s.swing_unit, amount: s.swing }).collect())
    }

    pub fn straight(&self) -> bool {
        self.0.iter().all(Groove::straight)
    }

    /// The groove of the section `beat` is in (a section starts at the same beat written or heard).
    pub fn at(&self, beat: f64) -> Groove {
        let i = self.0.partition_point(|g| g.origin <= beat + 1e-9);
        self.0.get(i.saturating_sub(1)).copied().unwrap_or_default()
    }

    pub fn heard(&self, beat: f64) -> f64 {
        self.at(beat).heard(beat)
    }

    pub fn written(&self, beat: f64) -> f64 {
        self.at(beat).written(beat)
    }

    /// The steps the swing moves, from `a` to `b` as written: the second of each pair of its
    /// steps in a swung section, as written and as heard, none closer together than `min` beats.
    pub fn off_steps(&self, a: f64, b: f64, min: f64) -> Vec<(f64, f64)> {
        let mut out = Vec::new();
        for (i, g) in self.0.iter().enumerate() {
            if g.straight() || 2.0 * g.unit < min {
                continue;
            }
            let end = self.0.get(i + 1).map_or(b, |n| n.origin.min(b));
            let from = a.max(g.origin);
            let mut k = ((from - g.origin - g.unit) / (2.0 * g.unit)).ceil().max(0.0);
            loop {
                let beat = g.origin + g.unit + k * 2.0 * g.unit;
                if beat >= end {
                    break;
                }
                out.push((beat, g.heard(beat)));
                k += 1.0;
            }
        }
        out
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
    fn the_steps_swing_moves_are_the_second_of_each_pair_in_swung_sections() {
        let swing = Swing::new(&[Section { swing: 0.6, swing_unit: 0.5, ..section(0.0, 4) }, section(4.0, 4)]);
        let steps = swing.off_steps(0.0, 8.0, 0.1);
        assert_eq!(steps.iter().map(|s| s.0).collect::<Vec<_>>(), vec![0.5, 1.5, 2.5, 3.5], "only in the swung section");
        assert!(steps.iter().all(|(w, h)| *h > *w), "heard late");
        assert!(swing.off_steps(0.0, 8.0, 2.0).is_empty(), "too close together to show");
        assert_eq!(swing.off_steps(1.0, 2.2, 0.1).iter().map(|s| s.0).collect::<Vec<_>>(), vec![1.5]);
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
