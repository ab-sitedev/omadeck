//! The `cpu` source: total CPU busy percentage from `/proc/stat`.

use std::time::Duration;

use omadeck_core::live::LiveFace;

use super::Sink;
use super::ticker::{self, Ticker};

/// The first sample comes this soon after the source starts, so a page opens with a number
/// instead of waiting a whole interval.
const FIRST_SAMPLE: Duration = Duration::from_millis(250);

/// Cumulative CPU time in jiffies, from the aggregate `cpu` line of `/proc/stat`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CpuTimes {
    busy: u64,
    total: u64,
}

impl CpuTimes {
    pub fn parse(stat: &str) -> Option<Self> {
        let line = stat.lines().find(|l| l.starts_with("cpu "))?;
        let f: Vec<u64> = line.split_whitespace().skip(1).map_while(|v| v.parse().ok()).collect();
        if f.len() < 4 {
            return None;
        }
        // user nice system idle iowait irq softirq steal; guest time is already in user/nice.
        let total: u64 = f.iter().take(8).sum();
        let idle = f[3] + f.get(4).copied().unwrap_or(0);
        Some(Self { busy: total - idle, total })
    }

    fn read() -> Option<Self> {
        Self::parse(&std::fs::read_to_string("/proc/stat").ok()?)
    }

    /// The busy fraction (0–1) between `earlier` and `self`.
    pub fn usage_since(self, earlier: Self) -> f32 {
        let total = self.total.saturating_sub(earlier.total);
        if total == 0 {
            return 0.0;
        }
        let busy = self.busy.saturating_sub(earlier.busy).min(total);
        busy as f32 / total as f32
    }
}

pub fn face(usage: f32) -> LiveFace {
    let usage = usage.clamp(0.0, 1.0);
    LiveFace { text: Some(format!("{:.0}%", usage * 100.0)), progress: Some(usage), ..Default::default() }
}

pub fn start(interval: Duration, sink: Sink) -> Result<Ticker, String> {
    let mut prev = CpuTimes::read();
    if prev.is_none() {
        return Err("can't read /proc/stat".into());
    }
    let tick = move || {
        let now = CpuTimes::read()?;
        let f = prev.map(|p| face(now.usage_since(p)));
        prev = Some(now);
        f
    };
    ticker::spawn("live-cpu", FIRST_SAMPLE.min(interval), interval, tick, sink).map_err(|e| e.to_string())
}

pub fn sample_once() -> Option<LiveFace> {
    let a = CpuTimes::read()?;
    std::thread::sleep(FIRST_SAMPLE);
    Some(face(CpuTimes::read()?.usage_since(a)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT_A: &str = include_str!("fixtures/proc-stat-a.txt");
    const STAT_B: &str = include_str!("fixtures/proc-stat-b.txt");

    #[test]
    fn cpu_usage_is_busy_time_over_total_time() {
        let a = CpuTimes::parse(STAT_A).unwrap();
        let b = CpuTimes::parse(STAT_B).unwrap();
        // Between the two: user +300, nice 0, system +100, idle +550, iowait +50 (1000 in all).
        assert_eq!(b.total - a.total, 1000);
        assert!((b.usage_since(a) - 0.40).abs() < 1e-6, "{}", b.usage_since(a));
    }

    #[test]
    fn iowait_counts_as_idle() {
        let a = CpuTimes::parse("cpu  0 0 0 0 0 0 0 0 0 0\n").unwrap();
        let b = CpuTimes::parse("cpu  0 0 0 50 50 0 0 0 0 0\n").unwrap();
        assert_eq!(b.usage_since(a), 0.0);
    }

    #[test]
    fn guest_time_is_not_counted_twice() {
        let a = CpuTimes::parse("cpu  0 0 0 0 0 0 0 0 0 0\n").unwrap();
        let b = CpuTimes::parse("cpu  50 0 0 50 0 0 0 0 50 0\n").unwrap();
        assert_eq!(b.usage_since(a), 0.5);
    }

    #[test]
    fn counters_that_go_backwards_read_as_idle() {
        let a = CpuTimes::parse(STAT_B).unwrap();
        let b = CpuTimes::parse(STAT_A).unwrap();
        assert_eq!(b.usage_since(a), 0.0);
        assert_eq!(a.usage_since(a), 0.0);
    }

    #[test]
    fn a_stat_file_without_a_cpu_line_is_not_read() {
        assert_eq!(CpuTimes::parse("intr 1 2 3\nctxt 4\n"), None);
        assert_eq!(CpuTimes::parse("cpu  1 2\n"), None);
    }

    #[test]
    fn the_cpu_face_shows_a_whole_percent_and_a_bar() {
        let f = face(0.374);
        assert_eq!(f.text.as_deref(), Some("37%"));
        assert_eq!(f.rounded().progress, Some(0.37));
        assert_eq!(face(1.5).text.as_deref(), Some("100%"));
    }
}
