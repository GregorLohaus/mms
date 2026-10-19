use super::Scale;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Section {
    pub start: f64,
    pub beats_per_bar: u32,
    pub swing: f64,
    pub scale: Option<Scale>,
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
    origin: f64,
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
        Self { spans, origin: 0.0 }
    }

    pub fn shifted(&self, origin: f64) -> Self {
        Self { spans: self.spans.clone(), origin }
    }

    fn span(&self, beat: f64) -> &Span {
        let t = beat + self.origin;
        let i = self.spans.partition_point(|s| s.start <= t + 1e-9);
        &self.spans[i.saturating_sub(1)]
    }

    pub fn beats_per_bar(&self, beat: f64) -> f64 {
        self.span(beat).bpb
    }

    pub fn bar_at(&self, beat: f64) -> (i64, f64, f64) {
        let t = beat + self.origin;
        let s = self.span(beat);
        let n = ((t - s.start) / s.bpb + 1e-9).floor();
        (s.bar + n as i64, s.start + n * s.bpb - self.origin, s.bpb)
    }

    pub fn is_bar_line(&self, beat: f64) -> bool {
        let (_, start, bpb) = self.bar_at(beat);
        (beat - start).abs() < 1e-6 || (start + bpb - beat).abs() < 1e-6
    }

    pub fn bar_end(&self, beat: f64) -> f64 {
        let (_, start, bpb) = self.bar_at(beat);
        let t = start + self.origin;
        let next = self.spans.iter().map(|s| s.start).find(|s| *s > t + 1e-9).unwrap_or(f64::INFINITY);
        (start + bpb).min(next - self.origin)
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
        Section { start, beats_per_bar, swing: 0.0, scale: None }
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
        let local = bars.shifted(8.0);
        assert_eq!(local.bar_at(0.0), (2, 0.0, 3.0));
    }

    #[test]
    fn a_change_inside_a_bar_cuts_that_bar_short() {
        let bars = Bars::new(&[section(0.0, 4), section(6.0, 3)]);
        let lines: Vec<(i64, f64)> = bars.bar_lines(0.0, 9.0);
        assert_eq!(lines, vec![(0, 0.0), (1, 4.0), (2, 6.0), (3, 9.0)]);
    }
}
