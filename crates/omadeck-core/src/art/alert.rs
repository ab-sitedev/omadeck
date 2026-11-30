//! Threshold colours for live keys: the theme's warning and error colours, and which one a
//! value calls for. See `docs/design/key-art.md`, "`warn` and `crit`".

use std::fs;

use crate::paths;
use crate::theme::Rgb;

/// Tokyo Night's yellow and red, for themes that have none (the default theme is Tokyo Night).
pub const FALLBACK_WARN: Rgb = Rgb(0xe0, 0xaf, 0x68);
pub const FALLBACK_CRIT: Rgb = Rgb(0xf7, 0x76, 0x8e);
/// Tokyo Night's orange: the warning colour when everything else looks like the accent.
const FALLBACK_ORANGE: Rgb = Rgb(0xff, 0x9e, 0x64);
/// A warning colour closer than this (RGB distance) to the accent couldn't be told from a key's
/// normal fill.
const TOO_CLOSE: f32 = 48.0;

/// How alarming a value is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Normal,
    Warn,
    Crit,
}

/// The level of `progress` against the thresholds: at or above `crit` is `Crit`, at or above
/// `warn` is `Warn`. Either may be missing.
pub fn level(progress: f32, warn: Option<f32>, crit: Option<f32>) -> Level {
    if crit.is_some_and(|c| progress >= c) {
        Level::Crit
    } else if warn.is_some_and(|w| progress >= w) {
        Level::Warn
    } else {
        Level::Normal
    }
}

/// The colours a theme offers for warnings and errors.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Alerts {
    yellow: Option<Rgb>,
    orange: Option<Rgb>,
    red: Option<Rgb>,
}

impl Alerts {
    /// Read the current Omarchy theme's `colors.toml`; nothing (so the fallbacks) if there's none.
    pub fn load_omarchy() -> Self {
        fs::read_to_string(paths::omarchy_current_dir().join("theme/colors.toml"))
            .map(|src| Self::from_colors(&src))
            .unwrap_or_default()
    }

    /// From the text of an Omarchy `colors.toml`.
    pub fn from_colors(src: &str) -> Self {
        let Ok(table) = src.parse::<toml::Table>() else { return Self::default() };
        let get = |k: &str| table.get(k).and_then(|v| v.as_str()).and_then(Rgb::parse);
        Self { yellow: get("yellow"), orange: get("orange"), red: get("red") }
    }

    /// The warning colour on a key whose normal fill is `normal` (usually the accent): the
    /// theme's yellow, or its orange if the yellow is too like it, or the fallback (yellow, else
    /// orange; failing all that, whichever differs from it most).
    pub fn warn(&self, normal: Rgb) -> Rgb {
        let candidates = [self.yellow, self.orange, Some(FALLBACK_WARN), Some(FALLBACK_ORANGE)];
        let candidates = candidates.into_iter().flatten();
        candidates.clone().find(|c| distance(*c, normal) >= TOO_CLOSE).unwrap_or_else(|| {
            // Nothing stands out enough: the one that stands out most.
            candidates.max_by(|a, b| distance(*a, normal).total_cmp(&distance(*b, normal))).unwrap_or(FALLBACK_WARN)
        })
    }

    /// The error colour: the theme's red, or the fallback.
    pub fn crit(&self) -> Rgb {
        self.red.unwrap_or(FALLBACK_CRIT)
    }

    /// The colour for `level`, or `normal` for `Level::Normal`.
    pub fn color(&self, level: Level, normal: Rgb) -> Rgb {
        match level {
            Level::Normal => normal,
            Level::Warn => self.warn(normal),
            Level::Crit => self.crit(),
        }
    }
}

fn distance(a: Rgb, b: Rgb) -> f32 {
    let d = |x: u8, y: u8| (x as f32 - y as f32).powi(2);
    (d(a.0, b.0) + d(a.1, b.1) + d(a.2, b.2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCENT: Rgb = Rgb(0x7a, 0xa2, 0xf7);

    #[test]
    fn levels_start_at_the_threshold() {
        assert_eq!(level(0.74, Some(0.75), Some(0.9)), Level::Normal);
        assert_eq!(level(0.75, Some(0.75), Some(0.9)), Level::Warn);
        assert_eq!(level(0.9, Some(0.75), Some(0.9)), Level::Crit);
        assert_eq!(level(1.0, Some(0.75), Some(0.9)), Level::Crit);
    }

    #[test]
    fn either_threshold_may_be_left_out() {
        assert_eq!(level(0.99, None, None), Level::Normal);
        assert_eq!(level(0.99, Some(0.5), None), Level::Warn);
        assert_eq!(level(0.4, None, Some(0.5)), Level::Normal);
        assert_eq!(level(0.6, None, Some(0.5)), Level::Crit);
    }

    #[test]
    fn the_themes_yellow_and_red_are_the_warning_and_error_colours() {
        let a = Alerts::from_colors(
            "accent = \"#7aa2f7\"\nyellow = \"#ffc27a\"\nred = \"#ff5f4a\"\norange = \"#ff6a3d\"\n",
        );
        assert_eq!(a.warn(ACCENT), Rgb(0xff, 0xc2, 0x7a));
        assert_eq!(a.crit(), Rgb(0xff, 0x5f, 0x4a));
        assert_eq!(a.color(Level::Normal, ACCENT), ACCENT);
        assert_eq!(a.color(Level::Warn, ACCENT), a.warn(ACCENT));
        assert_eq!(a.color(Level::Crit, ACCENT), a.crit());
    }

    #[test]
    fn a_theme_without_them_falls_back() {
        for src in ["", "background = \"#000000\"", "not toml [", "yellow = \"nope\""] {
            let a = Alerts::from_colors(src);
            assert_eq!((a.warn(ACCENT), a.crit()), (FALLBACK_WARN, FALLBACK_CRIT), "{src:?}");
        }
    }

    #[test]
    fn a_warning_colour_like_the_accent_is_swapped_for_orange() {
        let a = Alerts::from_colors("yellow = \"#ffff00\"\norange = \"#ff8000\"\nred = \"#ff0000\"");
        assert_eq!(a.warn(Rgb(0xff, 0xf0, 0x00)), Rgb(0xff, 0x80, 0x00), "yellow accent: orange warns");
        assert_eq!(a.warn(ACCENT), Rgb(0xff, 0xff, 0x00), "blue accent: yellow warns");
        let only_yellow = Alerts::from_colors("yellow = \"#e0af68\"");
        assert_eq!(only_yellow.warn(Rgb(0xe0, 0xaf, 0x68)), FALLBACK_ORANGE, "never the accent itself");
    }
}
