//! The `clock` source: local time in the key's `format`.
//!
//! It wakes on the boundary where the shown text can change (the next second if the format
//! shows seconds, else the next minute) and sends a face only when the text changed. A wait
//! is never longer than `MAX_WAIT`: the waits run on the monotonic clock, which stands still
//! during suspend, so after a resume (or a wall-clock jump) the key catches up within that.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use omadeck_core::live::LiveFace;
use omadeck_core::live::clock::{self, Tm};

use super::Sink;
use super::ticker::{self, Ticker};

/// Wake this long after a boundary, so the time read is past it.
const SLACK: Duration = Duration::from_millis(20);
/// The longest wait between two looks at the clock.
const MAX_WAIT: Duration = Duration::from_secs(15);

/// How long from `since_epoch` until just after the next multiple of `step`, capped at
/// `MAX_WAIT`. UTC offsets are whole minutes, so minute boundaries are the same in local time.
pub fn until_next(since_epoch: Duration, step: Duration) -> Duration {
    let step_ns = step.as_nanos().max(1);
    let into = Duration::from_nanos((since_epoch.as_nanos() % step_ns) as u64);
    (step - into + SLACK).min(MAX_WAIT)
}

fn since_epoch() -> Duration {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default()
}

/// The local time `t` seconds after the epoch, in the system's time zone.
fn local(t: Duration) -> Option<Tm> {
    let secs = libc::time_t::try_from(t.as_secs()).ok()?;
    // SAFETY: localtime_r only writes the `tm` it's given; an all-zero `tm` is a valid value
    // (its `tm_zone` pointer is overwritten, never read, by the call).
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&secs, &mut tm).is_null() {
            return None;
        }
        tm
    };
    Some(Tm {
        year: tm.tm_year + 1900,
        month: (tm.tm_mon + 1) as u32,
        day: tm.tm_mday as u32,
        hour: tm.tm_hour as u32,
        minute: tm.tm_min as u32,
        // A leap second (60) shows as 59.
        second: tm.tm_sec.min(59) as u32,
        weekday: tm.tm_wday as u32,
        yday: tm.tm_yday as u32,
    })
}

fn face(text: String) -> LiveFace {
    LiveFace { text: Some(text), ..Default::default() }
}

pub fn start(format: &str, sink: Sink) -> Result<Ticker, String> {
    let format = format.to_string();
    let step = Duration::from_secs(if clock::has_seconds(&format) { 1 } else { 60 });
    let mut last: Option<String> = None;
    let tick = move || {
        let now = since_epoch();
        let text = local(now).map(|t| clock::format(&format, &t));
        let changed = text.is_some() && text != last;
        if changed {
            last.clone_from(&text);
        }
        (text.filter(|_| changed).map(face), until_next(since_epoch(), step))
    };
    ticker::spawn_paced("live-clock", Duration::ZERO, tick, sink).map_err(|e| e.to_string())
}

pub fn sample_once(format: &str) -> Option<LiveFace> {
    local(since_epoch()).map(|t| face(clock::format(format, &t)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);
    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_clock_without_seconds_waits_for_the_next_minute() {
        // 12:00:50.5 → just after 12:01:00.
        let t = Duration::from_millis(1_764_417_600_000 + 50_500);
        assert_eq!(until_next(t, MINUTE), Duration::from_millis(9_500) + SLACK);
        // Just after a boundary, the next is a whole minute off, but no wait is that long.
        assert_eq!(until_next(t + Duration::from_millis(9_520), MINUTE), MAX_WAIT);
    }

    #[test]
    fn a_clock_with_seconds_wakes_every_second() {
        let t = Duration::from_millis(1_764_417_600_000 + 250);
        assert_eq!(until_next(t, SECOND), Duration::from_millis(750) + SLACK);
        assert_eq!(until_next(Duration::from_secs(5), SECOND), SECOND + SLACK);
    }

    #[test]
    fn the_wait_is_capped_so_a_resume_is_caught_up_quickly() {
        for ms in [0, 1, 30_000, 44_000, 59_999] {
            assert!(until_next(Duration::from_millis(ms), MINUTE) <= MAX_WAIT, "{ms}");
        }
        assert!(MAX_WAIT < MINUTE);
    }
}
