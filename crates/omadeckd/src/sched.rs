//! Decides which live keys need repainting: only keys whose face changed, and no key more
//! often than its own cap. Pure bookkeeping; the deck loop does the painting.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use omadeck_core::live::LiveFace;

#[derive(Debug, Default)]
pub struct Scheduler {
    keys: BTreeMap<u8, Slot>,
}

#[derive(Debug)]
struct Slot {
    latest: LiveFace,
    /// Bumped when something drawn beside the face changed (a spark's history).
    rev: u64,
    painted: Option<(LiveFace, u64)>,
    painted_at: Option<Instant>,
    min_gap: Duration,
}

impl Scheduler {
    /// A source reported `face` for key `i`, which may be repainted at most once per `min_gap`.
    #[cfg(test)]
    pub fn offer(&mut self, i: u8, face: LiveFace, min_gap: Duration) {
        self.offer_rev(i, face, 0, min_gap);
    }

    /// [`Scheduler::offer`], where `rev` counts changes to what's drawn beside the face (a
    /// spark's history): a new `rev` needs a repaint even if the face is the same.
    pub fn offer_rev(&mut self, i: u8, face: LiveFace, rev: u64, min_gap: Duration) {
        let slot = self.keys.entry(i).or_insert_with(|| Slot {
            latest: LiveFace::default(),
            rev: 0,
            painted: None,
            painted_at: None,
            min_gap,
        });
        slot.latest = face;
        slot.rev = rev;
        slot.min_gap = min_gap;
    }

    /// The face key `i` should be drawn with now, if its source has reported.
    pub fn face(&self, i: u8) -> Option<&LiveFace> {
        self.keys.get(&i).map(|s| &s.latest)
    }

    /// Key `i` was just drawn (for any reason) with its current face.
    pub fn painted(&mut self, i: u8, now: Instant) {
        if let Some(s) = self.keys.get_mut(&i) {
            s.painted = Some((s.latest.clone(), s.rev));
            s.painted_at = Some(now);
        }
    }

    /// Let key `i`'s next face be painted as soon as it's offered, whatever its cap: a state
    /// key answering a press.
    pub fn hurry(&mut self, i: u8, now: Instant) {
        if let Some(s) = self.keys.get_mut(&i)
            && let (Some(t), Some(early)) = (s.painted_at, now.checked_sub(s.min_gap))
        {
            s.painted_at = Some(t.min(early));
        }
    }

    /// Keys whose face changed since they were last drawn and whose cap allows a repaint.
    pub fn due(&self, now: Instant) -> Vec<u8> {
        self.keys
            .iter()
            .filter(|(_, s)| s.changed())
            .filter(|(_, s)| s.painted_at.is_none_or(|t| now.saturating_duration_since(t) >= s.min_gap))
            .map(|(i, _)| *i)
            .collect()
    }

    /// How long the deck loop may wait before it should look again, at most `cap`.
    ///
    /// A key holding back a changed face needs a look the moment its cap allows. A key that's
    /// up to date may get a new face at any time, and the loop can't be woken for it, so it's
    /// looked at every half gap: frequent enough that a fast key (`max_fps` up to 15) really
    /// gets its rate, while keys at the default 4 fps leave the wait at `cap`.
    pub fn wait(&self, now: Instant, cap: Duration) -> Duration {
        self.keys
            .values()
            .map(|s| match s.painted_at {
                Some(t) if s.changed() => (t + s.min_gap).saturating_duration_since(now),
                None => Duration::ZERO,
                Some(_) => s.min_gap / 2,
            })
            .fold(cap, Duration::min)
    }

    /// Count every key as never drawn, so each is due at once: a configurator window just
    /// asked for the faces (`docs/design/live-editor.md`).
    pub fn unpaint(&mut self) {
        for s in self.keys.values_mut() {
            s.painted = None;
            s.painted_at = None;
        }
    }

    /// Forget keys for which `keep` is false (their source stopped).
    pub fn retain(&mut self, mut keep: impl FnMut(u8) -> bool) {
        self.keys.retain(|i, _| keep(*i));
    }
}

impl Slot {
    fn changed(&self) -> bool {
        self.painted.as_ref().is_none_or(|(f, rev)| *f != self.latest || *rev != self.rev)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAP: Duration = Duration::from_millis(250);

    fn text(t: &str) -> LiveFace {
        LiveFace { text: Some(t.into()), ..Default::default() }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_new_face_is_painted_straight_away() {
        let mut s = Scheduler::default();
        let t0 = Instant::now();
        s.offer(3, text("10%"), GAP);
        assert_eq!(s.due(t0), vec![3]);
        assert_eq!(s.face(3), Some(&text("10%")));
        s.painted(3, t0);
        assert!(s.due(t0).is_empty());
    }

    #[test]
    fn an_unchanged_face_is_not_repainted() {
        let mut s = Scheduler::default();
        let t0 = Instant::now();
        s.offer(3, text("10%"), GAP);
        s.painted(3, t0);
        s.offer(3, text("10%"), GAP);
        assert!(s.due(t0 + ms(10_000)).is_empty());
    }

    #[test]
    fn a_key_is_not_repainted_faster_than_its_cap() {
        let mut s = Scheduler::default();
        let t0 = Instant::now();
        s.offer(3, text("10%"), GAP);
        s.painted(3, t0);
        s.offer(3, text("11%"), GAP);
        assert!(s.due(t0 + ms(50)).is_empty());
        assert!(s.due(t0 + ms(249)).is_empty());
        assert_eq!(s.due(t0 + ms(250)), vec![3]);
    }

    #[test]
    fn the_latest_face_is_painted_when_the_cap_allows() {
        let mut s = Scheduler::default();
        let t0 = Instant::now();
        s.offer(3, text("10%"), GAP);
        s.painted(3, t0);
        for n in 11..20 {
            s.offer(3, text(&format!("{n}%")), GAP);
        }
        assert_eq!(s.due(t0 + GAP), vec![3]);
        assert_eq!(s.face(3), Some(&text("19%")));
    }

    #[test]
    fn a_change_that_reverts_within_the_cap_is_not_painted() {
        let mut s = Scheduler::default();
        let t0 = Instant::now();
        s.offer(3, text("10%"), GAP);
        s.painted(3, t0);
        s.offer(3, text("90%"), GAP);
        s.offer(3, text("10%"), GAP);
        assert!(s.due(t0 + GAP).is_empty());
    }

    #[test]
    fn keys_have_their_own_caps() {
        let mut s = Scheduler::default();
        let t0 = Instant::now();
        s.offer(1, text("a"), ms(100));
        s.offer(2, text("a"), ms(1000));
        s.painted(1, t0);
        s.painted(2, t0);
        s.offer(1, text("b"), ms(100));
        s.offer(2, text("b"), ms(1000));
        assert_eq!(s.due(t0 + ms(100)), vec![1]);
        assert_eq!(s.due(t0 + ms(1000)), vec![1, 2]);
    }

    #[test]
    fn any_repaint_counts_toward_the_cap() {
        let mut s = Scheduler::default();
        let t0 = Instant::now();
        s.offer(3, text("10%"), GAP);
        s.painted(3, t0);
        s.offer(3, text("11%"), GAP);
        // A press repaints the key at t0+300 with the newest face …
        s.painted(3, t0 + ms(300));
        assert!(s.due(t0 + ms(300)).is_empty());
        // … so the next change waits a full gap from then.
        s.offer(3, text("12%"), GAP);
        assert!(s.due(t0 + ms(400)).is_empty());
        assert_eq!(s.due(t0 + ms(550)), vec![3]);
    }

    const TICK: Duration = Duration::from_millis(100);

    #[test]
    fn with_nothing_live_the_loop_waits_a_full_tick() {
        assert_eq!(Scheduler::default().wait(Instant::now(), TICK), TICK);
    }

    #[test]
    fn the_loop_wakes_when_a_held_face_is_allowed() {
        let mut s = Scheduler::default();
        let t0 = Instant::now();
        let gap = Duration::from_secs_f32(1.0 / 15.0);
        s.offer(3, text("1"), gap);
        s.painted(3, t0);
        s.offer(3, text("2"), gap);
        assert_eq!(s.wait(t0 + ms(10), TICK), (t0 + gap) - (t0 + ms(10)));
        assert_eq!(s.wait(t0 + ms(200), TICK), Duration::ZERO, "it's overdue");
    }

    #[test]
    fn a_face_never_painted_means_no_wait() {
        let mut s = Scheduler::default();
        s.offer(3, text("1"), GAP);
        assert_eq!(s.wait(Instant::now(), TICK), Duration::ZERO);
    }

    #[test]
    fn a_fast_key_that_is_up_to_date_is_looked_at_every_half_gap() {
        let mut s = Scheduler::default();
        let t0 = Instant::now();
        let gap = Duration::from_secs_f32(1.0 / 15.0);
        s.offer(3, text("1"), gap);
        s.painted(3, t0);
        assert_eq!(s.wait(t0, TICK), gap / 2);
    }

    #[test]
    fn keys_at_the_default_rate_keep_the_full_tick() {
        let mut s = Scheduler::default();
        let t0 = Instant::now();
        s.offer(3, text("1"), GAP);
        s.painted(3, t0);
        assert_eq!(s.wait(t0, TICK), TICK);
    }

    #[test]
    fn the_soonest_key_sets_the_wait() {
        let mut s = Scheduler::default();
        let t0 = Instant::now();
        s.offer(1, text("1"), GAP);
        s.offer(2, text("1"), ms(1000));
        s.painted(1, t0);
        s.painted(2, t0);
        s.offer(1, text("2"), GAP);
        s.offer(2, text("2"), ms(1000));
        assert_eq!(s.wait(t0 + ms(200), TICK), ms(50));
    }

    #[test]
    fn a_moved_graph_is_repainted_even_if_the_face_is_the_same() {
        let mut s = Scheduler::default();
        let t0 = Instant::now();
        s.offer_rev(3, text("3%"), 1, GAP);
        s.painted(3, t0);
        s.offer_rev(3, text("3%"), 1, GAP);
        assert!(s.due(t0 + GAP).is_empty());
        s.offer_rev(3, text("3%"), 2, GAP);
        assert_eq!(s.due(t0 + GAP), vec![3]);
    }

    #[test]
    fn forgotten_keys_are_not_due() {
        let mut s = Scheduler::default();
        s.offer(3, text("10%"), GAP);
        s.offer(4, text("10%"), GAP);
        s.retain(|i| i == 4);
        assert_eq!(s.due(Instant::now()), vec![4]);
        assert_eq!(s.face(3), None);
    }

    #[test]
    fn a_hurried_key_is_painted_at_once_whatever_its_cap() {
        let mut s = Scheduler::default();
        let t0 = Instant::now();
        s.offer(3, text("off"), GAP);
        s.painted(3, t0);
        s.offer(3, text("on"), GAP);
        assert!(s.due(t0 + ms(10)).is_empty());
        s.hurry(3, t0 + ms(10));
        assert_eq!(s.due(t0 + ms(10)), vec![3]);
    }

    #[test]
    fn hurrying_an_up_to_date_key_does_not_spin_the_loop() {
        let mut s = Scheduler::default();
        let t0 = Instant::now();
        s.offer(3, text("off"), GAP);
        s.painted(3, t0);
        s.hurry(3, t0 + ms(10));
        assert!(s.due(t0 + ms(10)).is_empty());
        assert_eq!(s.wait(t0 + ms(10), TICK), TICK.min(GAP / 2));
        s.hurry(4, t0);
        assert!(s.due(t0).is_empty(), "a key with no face yet is left alone");
    }
}
