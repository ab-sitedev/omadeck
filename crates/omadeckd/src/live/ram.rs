//! The `ram` source: memory in use (`MemTotal − MemAvailable`) from `/proc/meminfo`.

use std::time::Duration;

use omadeck_core::live::{LiveFace, RamShow};

use super::Sink;
use super::ticker::{self, Ticker};

/// The two lines of `/proc/meminfo` the source needs, in KiB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemInfo {
    total_kib: u64,
    available_kib: u64,
}

impl MemInfo {
    pub fn parse(meminfo: &str) -> Option<Self> {
        let field = |name: &str| {
            meminfo
                .lines()
                .find_map(|l| l.strip_prefix(name)?.strip_prefix(':')?.split_whitespace().next()?.parse().ok())
        };
        let total_kib = field("MemTotal").filter(|t| *t > 0)?;
        Some(Self { total_kib, available_kib: field("MemAvailable")? })
    }

    fn read() -> Option<Self> {
        Self::parse(&std::fs::read_to_string("/proc/meminfo").ok()?)
    }

    pub fn used_kib(self) -> u64 {
        self.total_kib.saturating_sub(self.available_kib)
    }

    /// The fraction (0–1) in use.
    pub fn used(self) -> f32 {
        self.used_kib() as f32 / self.total_kib as f32
    }
}

/// A size given in MiB, short enough for a key: `820M`, `1.5G`, `15.6G`, `128G`.
pub fn size_text(mib: f64) -> String {
    let gib = mib / 1024.0;
    if mib < 999.5 {
        format!("{mib:.0}M")
    } else if gib < 99.95 {
        format!("{gib:.1}G")
    } else {
        format!("{gib:.0}G")
    }
}

pub fn face(mem: MemInfo, show: RamShow) -> LiveFace {
    let used = mem.used().clamp(0.0, 1.0);
    let text = match show {
        RamShow::Percent => format!("{:.0}%", used * 100.0),
        RamShow::Used => size_text(mem.used_kib() as f64 / 1024.0),
    };
    LiveFace { text: Some(text), progress: Some(used), ..Default::default() }
}

pub fn start(interval: Duration, show: RamShow, sink: Sink) -> Result<Ticker, String> {
    if MemInfo::read().is_none() {
        return Err("can't read MemTotal and MemAvailable from /proc/meminfo".into());
    }
    let tick = move || MemInfo::read().map(|m| face(m, show));
    // Memory needs no second reading, so the first sample is straight away.
    ticker::spawn("live-ram", Duration::ZERO, interval, tick, sink).map_err(|e| e.to_string())
}

pub fn sample_once(show: RamShow) -> Option<LiveFace> {
    MemInfo::read().map(|m| face(m, show))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEMINFO: &str = include_str!("fixtures/meminfo.txt");

    #[test]
    fn used_memory_is_total_minus_available() {
        let m = MemInfo::parse(MEMINFO).unwrap();
        assert_eq!(m, MemInfo { total_kib: 16_307_304, available_kib: 6_884_280 });
        assert_eq!(m.used_kib(), 9_423_024);
        assert!((m.used() - 0.5778).abs() < 1e-3, "{}", m.used());
    }

    #[test]
    fn a_meminfo_without_total_or_available_is_not_read() {
        assert_eq!(MemInfo::parse("MemTotal: 100 kB\nMemFree: 50 kB\n"), None);
        assert_eq!(MemInfo::parse("MemAvailable: 100 kB\n"), None);
        assert_eq!(MemInfo::parse("MemTotal: 0 kB\nMemAvailable: 0 kB\n"), None);
        assert_eq!(
            MemInfo::parse("MemTotalX: 9 kB\nMemTotal: 100 kB\nMemAvailable: 25 kB\n").map(MemInfo::used),
            Some(0.75)
        );
    }

    #[test]
    fn the_ram_face_shows_a_percent_or_the_amount_used_with_a_bar() {
        let m = MemInfo::parse(MEMINFO).unwrap();
        let pct = face(m, RamShow::Percent);
        assert_eq!(pct.text.as_deref(), Some("58%"));
        assert_eq!(pct.clone().rounded().progress, Some(0.58));
        let used = face(m, RamShow::Used);
        assert_eq!(used.text.as_deref(), Some("9.0G"));
        assert_eq!(used.progress, pct.progress);
    }

    #[test]
    fn sizes_are_short_enough_for_a_key() {
        assert_eq!(size_text(820.0), "820M");
        assert_eq!(size_text(1482.0), "1.4G");
        assert_eq!(size_text(15.6 * 1024.0), "15.6G");
        assert_eq!(size_text(128.0 * 1024.0), "128G");
        assert_eq!(size_text(999.7), "1.0G", "never \"1000M\"");
    }
}
