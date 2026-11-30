//! Animation timing and the deck's write budget. Pure bookkeeping; see
//! `docs/design/key-art.md`, "Frame budget" and "Animated GIFs".
//!
//! `Anim` knows when each animated key's picture changes next, capped by the key's `max_fps`.
//! `Budget` keeps background repaints (live faces and frames together) within what the deck
//! can take without making a key press wait: 120 writes a second, at most 4 per loop turn.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use omadeck_core::art::Next;

/// Background key writes per second, live and animated together (≈6 % of the link).
pub const WRITES_PER_SEC: f32 = 120.0;
/// Background key writes per loop turn (≈2 ms of USB time).
pub const WRITES_PER_TURN: f32 = 4.0;
/// Animation frame rate when a key doesn't set `max_fps`, and the most it may set.
pub const MAX_ANIM_FPS: f32 = 15.0;
/// The least a key may set.
pub const MIN_ANIM_FPS: f32 = 0.2;

#[derive(Debug, Default)]
pub struct Anim {
    keys: BTreeMap<u8, Slot>,
}

#[derive(Debug)]
struct Slot {
    /// When its animation started: the clock its frames are picked by.
    started: Instant,
    /// When it should be drawn again; `None` while its GIF decodes.
    next: Option<Instant>,
}

impl Anim {
    /// The page changed (or the deck went away): every animation starts over.
    pub fn reset(&mut self) {
        self.keys.clear();
    }

    /// How far into its animation key `i` is at `now`.
    pub fn clock(&self, i: u8, now: Instant) -> Duration {
        self.keys.get(&i).map_or(Duration::ZERO, |s| now.saturating_duration_since(s.started))
    }

    /// Key `i` was drawn at `now`; `next` is when its picture changes by itself, and it may be
    /// drawn at most once per `min_gap`.
    pub fn drawn(&mut self, i: u8, now: Instant, next: Next, min_gap: Duration) {
        match next {
            Next::Still => {
                self.keys.remove(&i);
            }
            Next::Decoding => {
                self.keys.entry(i).or_insert(Slot { started: now, next: None }).next = None;
            }
            Next::Frame(after) => {
                let slot = self.keys.entry(i).or_insert(Slot { started: now, next: None });
                slot.next = Some(now + after.max(min_gap));
            }
        }
    }

    /// GIFs finished decoding: keys waiting on one are due now, and start from their first frame.
    pub fn decoded(&mut self, now: Instant) {
        for s in self.keys.values_mut().filter(|s| s.next.is_none()) {
            s.started = now;
            s.next = Some(now);
        }
    }

    /// Animated keys due for their next frame.
    pub fn due(&self, now: Instant) -> Vec<u8> {
        self.keys.iter().filter(|(_, s)| s.next.is_some_and(|t| t <= now)).map(|(i, _)| *i).collect()
    }

    /// How long until the next frame is due, at most `cap`.
    pub fn wait(&self, now: Instant, cap: Duration) -> Duration {
        self.keys.values().filter_map(|s| s.next).map(|t| t.saturating_duration_since(now)).fold(cap, Duration::min)
    }
}

/// The shortest gap between a key's animation frames, from its `max_fps`.
pub fn frame_gap(max_fps: Option<f32>) -> Duration {
    Duration::from_secs_f32(1.0 / max_fps.unwrap_or(MAX_ANIM_FPS).clamp(MIN_ANIM_FPS, MAX_ANIM_FPS))
}

/// A token bucket for background key writes.
#[derive(Debug)]
pub struct Budget {
    per_sec: f32,
    burst: f32,
    tokens: f32,
    at: Option<Instant>,
}

impl Default for Budget {
    fn default() -> Self {
        Self::new(WRITES_PER_SEC, WRITES_PER_TURN)
    }
}

impl Budget {
    pub fn new(per_sec: f32, burst: f32) -> Self {
        Self { per_sec, burst, tokens: burst, at: None }
    }

    fn refill(&mut self, now: Instant) {
        if let Some(at) = self.at {
            self.tokens =
                (self.tokens + now.saturating_duration_since(at).as_secs_f32() * self.per_sec).min(self.burst);
        }
        self.at = Some(now);
    }

    /// How many of `wanted` background writes may happen now; those are taken from the budget.
    pub fn take(&mut self, now: Instant, wanted: usize) -> usize {
        self.refill(now);
        let n = (self.tokens.floor() as usize).min(wanted);
        self.tokens -= n as f32;
        n
    }

    /// A write that wasn't asked for (a press, a page change) still used the deck.
    pub fn spend(&mut self, now: Instant) {
        self.refill(now);
        self.tokens = (self.tokens - 1.0).max(0.0);
    }

    /// How long until one background write is allowed.
    pub fn wait(&self, now: Instant) -> Duration {
        let tokens = match self.at {
            Some(at) => (self.tokens + now.saturating_duration_since(at).as_secs_f32() * self.per_sec).min(self.burst),
            None => self.tokens,
        };
        if tokens >= 1.0 { Duration::ZERO } else { Duration::from_secs_f32((1.0 - tokens) / self.per_sec) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    const GAP: Duration = Duration::from_millis(66);

    #[test]
    fn a_frame_is_due_when_its_delay_is_up() {
        let mut a = Anim::default();
        let t0 = Instant::now();
        a.drawn(3, t0, Next::Frame(ms(100)), GAP);
        assert!(a.due(t0 + ms(99)).is_empty());
        assert_eq!(a.due(t0 + ms(100)), vec![3]);
        assert_eq!(a.wait(t0 + ms(40), ms(100)), ms(60));
    }

    #[test]
    fn frames_faster_than_max_fps_wait_for_the_cap() {
        let mut a = Anim::default();
        let t0 = Instant::now();
        a.drawn(3, t0, Next::Frame(ms(10)), GAP);
        assert!(a.due(t0 + ms(65)).is_empty());
        assert_eq!(a.due(t0 + GAP), vec![3]);
        assert_eq!(frame_gap(Some(2.0)), ms(500));
        assert_eq!(frame_gap(None), Duration::from_secs_f32(1.0 / 15.0), "15 fps unless the key says");
        assert_eq!(frame_gap(Some(60.0)), frame_gap(None), "and never faster");
        assert_eq!(frame_gap(Some(0.0)), ms(5000));
    }

    #[test]
    fn the_clock_runs_from_the_first_animated_draw_and_restarts_with_the_page() {
        let mut a = Anim::default();
        let t0 = Instant::now();
        assert_eq!(a.clock(3, t0), Duration::ZERO);
        a.drawn(3, t0, Next::Frame(ms(100)), GAP);
        a.drawn(3, t0 + ms(100), Next::Frame(ms(100)), GAP);
        assert_eq!(a.clock(3, t0 + ms(250)), ms(250), "redrawing doesn't restart it");
        a.reset();
        assert_eq!(a.clock(3, t0 + ms(250)), Duration::ZERO);
        assert!(a.due(t0 + ms(1000)).is_empty(), "nothing from the old page is due");
    }

    #[test]
    fn a_still_picture_stops_animating() {
        let mut a = Anim::default();
        let t0 = Instant::now();
        a.drawn(3, t0, Next::Frame(ms(100)), GAP);
        a.drawn(3, t0 + ms(100), Next::Still, GAP);
        assert!(a.due(t0 + ms(1000)).is_empty());
        assert_eq!(a.wait(t0, ms(100)), ms(100));
    }

    #[test]
    fn a_key_waiting_for_its_gif_is_drawn_once_it_is_decoded() {
        let mut a = Anim::default();
        let t0 = Instant::now();
        a.drawn(3, t0, Next::Decoding, GAP);
        assert!(a.due(t0 + ms(5000)).is_empty());
        a.decoded(t0 + ms(300));
        assert_eq!(a.due(t0 + ms(300)), vec![3]);
        assert_eq!(a.clock(3, t0 + ms(300)), Duration::ZERO, "it starts at its first frame");
    }

    #[test]
    fn the_budget_allows_a_burst_then_its_rate() {
        let mut b = Budget::new(120.0, 4.0);
        let t0 = Instant::now();
        assert_eq!(b.take(t0, 10), 4, "at most 4 in one turn");
        assert_eq!(b.take(t0, 10), 0);
        assert_eq!(b.wait(t0), Duration::from_secs_f32(1.0 / 120.0));
        assert_eq!(b.take(t0 + ms(17), 10), 2, "120 a second");
        assert_eq!(b.take(t0 + ms(10_000), 10), 4, "never more than a turn's worth saved up");
    }

    #[test]
    fn over_a_second_background_writes_stay_within_the_rate() {
        let mut b = Budget::default();
        let t0 = Instant::now();
        // A loop turn every 5 ms, each wanting all 15 keys.
        let written: usize = (0..=200).map(|n| b.take(t0 + ms(5 * n), 15)).sum();
        assert!((120..=125).contains(&written), "{written} writes in 1 s");
    }

    #[test]
    fn presses_and_page_changes_use_up_the_budget_without_waiting_for_it() {
        let mut b = Budget::new(120.0, 4.0);
        let t0 = Instant::now();
        for _ in 0..15 {
            b.spend(t0);
        }
        assert_eq!(b.take(t0, 4), 0, "animation yields right after a page change");
        assert_eq!(b.take(t0 + ms(9), 4), 1);
    }
}
