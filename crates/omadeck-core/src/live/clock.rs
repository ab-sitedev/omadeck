//! The `clock` source's `format`: a small strftime subset, formatted from a plain [`Tm`] so it
//! can be tested without the system clock or time zone.
//!
//! `%H %I %M %S %p %P %a %A %b %B %d %e %m %y %Y %j %R %T %%`. A `-` after the `%` drops the
//! padding of a number (`%-I` is `9`, not `09`).

use anyhow::{Result, bail};

pub const DEFAULT_FORMAT: &str = "%H:%M";
pub const SUPPORTED: &str = "%H %I %M %S %p %P %a %A %b %B %d %e %m %y %Y %j %R %T %%";

const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// A broken-down local time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tm {
    pub year: i32,
    /// 1–12.
    pub month: u32,
    /// 1–31.
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// 0 is Sunday.
    pub weekday: u32,
    /// Day of the year, 0 is 1 January.
    pub yday: u32,
}

enum Piece<'a> {
    Text(&'a str),
    /// A specifier, and whether `-` asked for no padding.
    Spec(char, bool),
}

fn pieces(format: &str) -> impl Iterator<Item = Result<Piece<'_>>> {
    let mut rest = format;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let Some(stripped) = rest.strip_prefix('%') else {
            let end = rest.find('%').unwrap_or(rest.len());
            let (text, tail) = rest.split_at(end);
            rest = tail;
            return Some(Ok(Piece::Text(text)));
        };
        let (bare, after) = match stripped.strip_prefix('-') {
            Some(a) => (true, a),
            None => (false, stripped),
        };
        let Some(c) = after.chars().next() else {
            rest = "";
            return Some(Err(anyhow::anyhow!("the clock `format` ends with a lone `%`")));
        };
        rest = &after[c.len_utf8()..];
        if !"HIMSpPaAbBdemyYjRT%".contains(c) {
            return Some(Err(anyhow::anyhow!("the clock `format` has %{c}, which isn't supported (use {SUPPORTED})")));
        }
        Some(Ok(Piece::Spec(c, bare)))
    })
}

/// Whether `format` can be shown: not blank, and only supported specifiers.
pub fn check(format: &str) -> Result<()> {
    if format.trim().is_empty() {
        bail!("the clock `format` is blank");
    }
    pieces(format).try_for_each(|p| p.map(drop))
}

/// Whether the time shown changes every second (otherwise it changes on the minute).
pub fn has_seconds(format: &str) -> bool {
    pieces(format).any(|p| matches!(p, Ok(Piece::Spec('S' | 'T', _))))
}

/// `t` in `format`. Unsupported specifiers (which [`check`] rejects) are dropped.
pub fn format(format: &str, t: &Tm) -> String {
    let mut out = String::new();
    let num = |out: &mut String, n: u32, width: usize, pad: char, bare: bool| {
        let s = n.to_string();
        if !bare {
            out.extend(std::iter::repeat_n(pad, width.saturating_sub(s.len())));
        }
        out.push_str(&s);
    };
    let hour12 = match t.hour % 12 {
        0 => 12,
        h => h,
    };
    let day = DAYS[t.weekday as usize % 7];
    let month = MONTHS[(t.month.clamp(1, 12) - 1) as usize];
    for p in pieces(format) {
        match p {
            Ok(Piece::Text(s)) => out.push_str(s),
            Ok(Piece::Spec(c, bare)) => match c {
                'H' => num(&mut out, t.hour, 2, '0', bare),
                'I' => num(&mut out, hour12, 2, '0', bare),
                'M' => num(&mut out, t.minute, 2, '0', bare),
                'S' => num(&mut out, t.second, 2, '0', bare),
                'p' => out.push_str(if t.hour < 12 { "AM" } else { "PM" }),
                'P' => out.push_str(if t.hour < 12 { "am" } else { "pm" }),
                'a' => out.push_str(&day[..3]),
                'A' => out.push_str(day),
                'b' => out.push_str(&month[..3]),
                'B' => out.push_str(month),
                'd' => num(&mut out, t.day, 2, '0', bare),
                'e' => num(&mut out, t.day, 2, ' ', bare),
                'm' => num(&mut out, t.month, 2, '0', bare),
                'y' => num(&mut out, t.year.rem_euclid(100) as u32, 2, '0', bare),
                'Y' => out.push_str(&t.year.to_string()),
                'j' => num(&mut out, t.yday + 1, 3, '0', bare),
                'R' => out.push_str(&format!("{:02}:{:02}", t.hour, t.minute)),
                'T' => out.push_str(&format!("{:02}:{:02}:{:02}", t.hour, t.minute, t.second)),
                _ => out.push('%'),
            },
            Err(_) => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sunday 29 November 2026, 09:05:07.
    const T: Tm = Tm { year: 2026, month: 11, day: 29, hour: 9, minute: 5, second: 7, weekday: 0, yday: 332 };

    #[test]
    fn the_default_format_is_hours_and_minutes() {
        assert_eq!(format(DEFAULT_FORMAT, &T), "09:05");
        assert_eq!(format("%R", &T), "09:05");
        assert_eq!(format("%T", &T), "09:05:07");
    }

    #[test]
    fn twelve_hour_time_has_no_hour_zero() {
        assert_eq!(format("%I:%M %p", &T), "09:05 AM");
        assert_eq!(format("%-I:%M%P", &Tm { hour: 0, ..T }), "12:05am");
        assert_eq!(format("%-I %p", &Tm { hour: 12, ..T }), "12 PM");
        assert_eq!(format("%-I %p", &Tm { hour: 23, ..T }), "11 PM");
    }

    #[test]
    fn dates_and_names_are_formatted() {
        assert_eq!(format("%a %-d %b", &T), "Sun 29 Nov");
        assert_eq!(format("%A, %B %e", &Tm { day: 3, weekday: 4, month: 1, ..T }), "Thursday, January  3");
        assert_eq!(format("%Y-%m-%d %y %j", &T), "2026-11-29 26 333");
        assert_eq!(format("100%%", &T), "100%");
    }

    #[test]
    fn a_dash_drops_the_padding() {
        assert_eq!(format("%-H:%M", &T), "9:05");
        assert_eq!(format("%-m/%-d %-j", &Tm { month: 2, day: 1, yday: 31, ..T }), "2/1 32");
        assert_eq!(format("%-e", &Tm { day: 3, ..T }), "3");
    }

    #[test]
    fn an_unsupported_or_broken_format_is_an_error() {
        assert!(check("%H:%M").is_ok());
        assert!(check("Now %-I:%M %p ✓").is_ok());
        for bad in ["%Z", "%H %", "", "  ", "%-"] {
            assert!(check(bad).is_err(), "{bad:?} should be rejected");
        }
        assert!(check("%Z").unwrap_err().to_string().contains("%Z"));
    }

    #[test]
    fn only_formats_with_seconds_tick_every_second() {
        assert!(!has_seconds("%H:%M"));
        assert!(!has_seconds("%a %d %b"));
        assert!(!has_seconds("%%S"), "an escaped percent isn't a specifier");
        assert!(has_seconds("%H:%M:%S"));
        assert!(has_seconds("%T"));
        assert!(has_seconds("%-S"));
    }
}
