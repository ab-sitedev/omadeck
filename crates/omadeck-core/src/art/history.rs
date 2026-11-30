//! A live key's recent `progress` values, for the `spark` display.
//!
//! The x axis is time: one column per sampling interval. Time without samples (the page not
//! showing, the deck unplugged, a stalled source) is kept as empty columns, never joined up,
//! and after a key-width of missing time the history is empty. A source without an interval (a
//! long-running command) gets one column per sample, and a pause shows as one empty column.
//! See `docs/design/key-art.md`, "History while a page isn't showing".

use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub struct History {
    cap: usize,
    /// Oldest first; `None` is a column with no sample.
    columns: VecDeque<Option<f32>>,
    /// When the rightmost column was (or, for a gap, would have been) sampled.
    edge: Option<Instant>,
    /// Time per column, if the source samples on a schedule.
    interval: Option<Duration>,
    /// Bumped whenever the columns change, so a graph knows to repaint.
    rev: u64,
}

impl History {
    /// Room for `cap` columns (the key's width in pixels), for a source sampling every
    /// `interval` (`None` for one that reports whenever it likes).
    pub fn new(cap: usize, interval: Option<Duration>) -> Self {
        Self { cap: cap.max(1), columns: VecDeque::new(), edge: None, interval, rev: 0 }
    }

    /// A graph of `columns` (oldest first) in `cap` columns, as another process drew it: the
    /// configurator's copy of the daemon's history. It can't be added to.
    pub fn from_columns(cap: usize, columns: impl IntoIterator<Item = Option<f32>>) -> Self {
        let mut h = Self::new(cap, None);
        h.columns = columns.into_iter().map(|c| c.filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 1.0))).collect();
        h.trim();
        h.rev = 1;
        h
    }

    /// A sample taken at `at`. Intervals that went by without one become empty columns.
    pub fn push(&mut self, at: Instant, value: f32) {
        if let (Some(edge), Some(iv)) = (self.edge, self.interval) {
            let steps = (at.saturating_duration_since(edge).as_secs_f64() / iv.as_secs_f64()).round() as usize;
            self.gap(steps.saturating_sub(1));
        }
        self.columns.push_back(value.is_finite().then(|| value.clamp(0.0, 1.0)));
        self.edge = Some(at);
        self.trim();
        self.rev += 1;
    }

    /// The source is running again after a pause (its page came back, the deck reconnected):
    /// put in the time that went by, so the graph isn't shown as if it were current.
    pub fn catch_up(&mut self, now: Instant) {
        let Some(edge) = self.edge else { return };
        match self.interval {
            Some(iv) => {
                let steps = (now.saturating_duration_since(edge).as_secs_f64() / iv.as_secs_f64()).floor() as usize;
                let missing = steps.saturating_sub(1);
                if missing > 0 {
                    self.gap(missing);
                    self.edge = Some(edge + iv * missing.min(u32::MAX as usize) as u32);
                    self.rev += 1;
                }
            }
            // No schedule to measure the pause by: one empty column marks the break.
            None => {
                if self.columns.back().is_some_and(Option::is_some) {
                    self.columns.push_back(None);
                    self.trim();
                    self.rev += 1;
                }
            }
        }
    }

    fn gap(&mut self, missing: usize) {
        if missing >= self.cap {
            self.columns.clear();
        } else {
            self.columns.extend(std::iter::repeat_n(None, missing));
            self.trim();
        }
    }

    fn trim(&mut self) {
        while self.columns.len() > self.cap {
            self.columns.pop_front();
        }
        // Nothing but gaps is the same as nothing.
        if self.columns.iter().all(Option::is_none) {
            self.columns.clear();
        }
    }

    /// Change the number of columns (a deck with another key size), keeping the newest.
    pub fn resize(&mut self, cap: usize) {
        self.cap = cap.max(1);
        self.trim();
        self.rev += 1;
    }

    /// The columns, oldest first, right-aligned in [`History::cap`] columns.
    pub fn columns(&self) -> impl ExactSizeIterator<Item = Option<f32>> + '_ {
        self.columns.iter().copied()
    }

    pub fn cap(&self) -> usize {
        self.cap
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEC: Duration = Duration::from_secs(1);

    fn cols(h: &History) -> Vec<Option<f32>> {
        h.columns().collect()
    }

    fn every_second(cap: usize) -> (History, Instant) {
        (History::new(cap, Some(SEC)), Instant::now())
    }

    #[test]
    fn samples_fill_from_the_right_and_the_oldest_scroll_off() {
        let (mut h, t0) = every_second(3);
        for (n, v) in [0.1, 0.2, 0.3, 0.4].into_iter().enumerate() {
            h.push(t0 + SEC * n as u32, v);
        }
        assert_eq!(cols(&h), vec![Some(0.2), Some(0.3), Some(0.4)]);
        assert_eq!(h.cap(), 3);
    }

    #[test]
    fn sampling_jitter_does_not_make_gaps() {
        let (mut h, t0) = every_second(10);
        h.push(t0, 0.1);
        h.push(t0 + Duration::from_millis(1400), 0.2);
        h.push(t0 + Duration::from_millis(2300), 0.3);
        assert_eq!(cols(&h), vec![Some(0.1), Some(0.2), Some(0.3)]);
    }

    #[test]
    fn missed_intervals_are_empty_columns_not_joined_up() {
        let (mut h, t0) = every_second(10);
        h.push(t0, 0.1);
        h.push(t0 + SEC * 4, 0.5);
        assert_eq!(cols(&h), vec![Some(0.1), None, None, None, Some(0.5)]);
    }

    #[test]
    fn coming_back_to_a_page_inserts_the_time_away_before_any_new_sample() {
        let (mut h, t0) = every_second(72);
        h.push(t0, 0.1);
        h.push(t0 + SEC, 0.2);
        // Away from t0+1 to t0+31: the graph is shown at once with the gap in it.
        let rev = h.rev();
        h.catch_up(t0 + SEC * 31);
        assert!(h.rev() > rev, "the graph moved, so it repaints");
        assert_eq!(h.columns().len(), 2 + 29);
        // The first sample after the return lands where the clock says, not next to the old ones.
        h.push(t0 + SEC * 32, 0.9);
        let c = cols(&h);
        assert_eq!(c.len(), 2 + 30 + 1, "one column per second from t0 to t0+32");
        assert_eq!((c[0], c[1], c[32]), (Some(0.1), Some(0.2), Some(0.9)));
        assert!(c[2..32].iter().all(Option::is_none));
    }

    #[test]
    fn a_short_pause_inserts_nothing() {
        let (mut h, t0) = every_second(72);
        h.push(t0, 0.1);
        h.catch_up(t0 + Duration::from_millis(1900));
        assert_eq!(cols(&h), vec![Some(0.1)]);
    }

    #[test]
    fn after_a_key_width_of_missing_time_the_graph_is_empty() {
        let (mut h, t0) = every_second(72);
        h.push(t0, 0.4);
        h.catch_up(t0 + SEC * 200);
        assert_eq!(h.columns().len(), 0);
        h.push(t0 + SEC * 201, 0.5);
        assert_eq!(cols(&h), vec![Some(0.5)]);
        // Long gaps between samples do the same.
        h.push(t0 + SEC * 900, 0.6);
        assert_eq!(cols(&h), vec![Some(0.6)]);
    }

    #[test]
    fn old_samples_scroll_off_behind_a_gap() {
        let (mut h, t0) = every_second(5);
        h.push(t0, 0.1);
        h.push(t0 + SEC, 0.2);
        h.push(t0 + SEC * 5, 0.3);
        assert_eq!(cols(&h), vec![Some(0.2), None, None, None, Some(0.3)]);
    }

    #[test]
    fn without_an_interval_a_pause_is_one_empty_column() {
        let t0 = Instant::now();
        let mut h = History::new(72, None);
        h.push(t0, 0.1);
        h.push(t0 + SEC * 60, 0.2);
        assert_eq!(cols(&h), vec![Some(0.1), Some(0.2)], "no schedule, so no gaps from spacing");
        h.catch_up(t0 + SEC * 600);
        h.catch_up(t0 + SEC * 700);
        h.push(t0 + SEC * 701, 0.3);
        assert_eq!(cols(&h), vec![Some(0.1), Some(0.2), None, Some(0.3)], "one break, however often");
    }

    #[test]
    fn values_are_kept_to_the_fixed_scale() {
        let (mut h, t0) = every_second(5);
        h.push(t0, 1.7);
        h.push(t0 + SEC, -0.2);
        h.push(t0 + SEC * 2, f32::NAN);
        assert_eq!(cols(&h), vec![Some(1.0), Some(0.0), None]);
    }

    #[test]
    fn a_smaller_key_keeps_the_newest_columns() {
        let (mut h, t0) = every_second(5);
        for n in 0..5 {
            h.push(t0 + SEC * n, n as f32 / 10.0);
        }
        h.resize(2);
        assert_eq!(cols(&h), vec![Some(0.3), Some(0.4)]);
    }
}
