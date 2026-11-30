//! Live keys: a key with a `[key.source]` whose face is updated over time (CPU %, a script's
//! output, …). A source only changes how a key looks, never what it does.
//!
//! Fork feature; see `docs/design/live-keys.md`. The `source` table lives in the key's
//! flattened `extra`, so `KeyConfig` is untouched and other omadeck versions keep it on save.

use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use image::Rgba;
use serde::Deserialize;

use crate::config::{KeyConfig, Style};
use crate::render::{Renderer, RgbaImage};
use crate::theme::Rgb;

/// Repaints per second when a source doesn't say.
pub const DEFAULT_MAX_FPS: f32 = 4.0;
/// `max_fps` is kept within this range.
pub const MAX_FPS_LIMITS: (f32, f32) = (0.2, 15.0);
/// The shortest `interval_ms` a source may ask for.
pub const MIN_INTERVAL_MS: i64 = 100;

/// What makes a key live, read from its `[key.source]` table.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveSource {
    pub kind: SourceKind,
    /// Cap on how often the key is repainted.
    pub max_fps: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SourceKind {
    /// Total CPU busy percentage.
    Cpu { interval: Duration },
    /// A source type this version doesn't know. The key is drawn as configured.
    Unknown { kind: String },
}

impl LiveSource {
    /// The key's source: `None` if it has none, an error if its table is malformed.
    pub fn of(key: &KeyConfig) -> Option<Result<Self>> {
        key.extra.get("source").map(Self::parse)
    }

    pub fn parse(v: &toml::Value) -> Result<Self> {
        let t = v.as_table().ok_or_else(|| anyhow!("`source` should be a table, like [key.source]"))?;
        let kind = match t.get("type") {
            None => bail!("the live source has no `type`"),
            Some(v) => v.as_str().ok_or_else(|| anyhow!("the live source's `type` should be text"))?,
        };
        let max_fps = match t.get("max_fps") {
            None => DEFAULT_MAX_FPS,
            Some(v) => number(v)
                .filter(|n| n.is_finite())
                .ok_or_else(|| anyhow!("`max_fps` should be a number"))?
                .clamp(MAX_FPS_LIMITS.0, MAX_FPS_LIMITS.1),
        };
        let kind = match kind {
            "cpu" => SourceKind::Cpu { interval: interval(t, 1000)? },
            other => SourceKind::Unknown { kind: other.to_string() },
        };
        Ok(Self { kind, max_fps })
    }

    /// The shortest time between two repaints of the key.
    pub fn min_gap(&self) -> Duration {
        Duration::from_secs_f32(1.0 / self.max_fps)
    }

    /// The glyph drawn when the key has no icon or glyph of its own.
    pub fn default_glyph(&self) -> Option<&'static str> {
        match self.kind {
            SourceKind::Cpu { .. } => Some("f4bc"),
            SourceKind::Unknown { .. } => None,
        }
    }

    pub fn summary(&self) -> String {
        match &self.kind {
            SourceKind::Cpu { interval } => format!("CPU every {} ms", interval.as_millis()),
            SourceKind::Unknown { kind } => format!("“{kind}” (not supported by this version)"),
        }
    }
}

fn number(v: &toml::Value) -> Option<f32> {
    v.as_float().map(|f| f as f32).or_else(|| v.as_integer().map(|i| i as f32))
}

fn interval(t: &toml::Table, default_ms: u64) -> Result<Duration> {
    match t.get("interval_ms") {
        None => Ok(Duration::from_millis(default_ms)),
        Some(v) => {
            v.as_integer().filter(|n| *n >= MIN_INTERVAL_MS).map(|n| Duration::from_millis(n as u64)).ok_or_else(|| {
                anyhow!("`interval_ms` should be a whole number of milliseconds, at least {MIN_INTERVAL_MS}")
            })
        }
    }
}

/// One update from a source. Every field is optional; a missing one keeps the key's own
/// setting. Command sources send these as JSON lines, so unknown fields are ignored.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LiveFace {
    /// Replaces the label.
    pub text: Option<String>,
    pub glyph: Option<String>,
    pub icon: Option<String>,
    pub background: Option<String>,
    /// Label colour.
    pub color: Option<String>,
    /// 0–1: a bar along the bottom edge.
    pub progress: Option<f32>,
    pub progress_color: Option<String>,
}

impl LiveFace {
    /// Round progress to 1 % (and drop a non-number), so a source's jitter doesn't count as a
    /// change worth repainting.
    pub fn rounded(mut self) -> Self {
        self.progress = self.progress.filter(|p| p.is_finite()).map(|p| (p.clamp(0.0, 1.0) * 100.0).round() / 100.0);
        self
    }

    /// The key as it should be drawn with this face on it.
    pub fn apply(&self, key: &KeyConfig, default_glyph: Option<&str>) -> KeyConfig {
        let mut k = key.clone();
        if let Some(t) = &self.text {
            k.label = t.clone();
            k.show_label = true;
        }
        if let Some(icon) = &self.icon {
            k.icon = Some(icon.clone());
        } else if let Some(g) = &self.glyph {
            k.icon = None;
            k.glyph = Some(g.clone());
        } else if k.icon.is_none() && k.glyph.as_deref().is_none_or(|g| g.trim().is_empty()) {
            k.glyph = default_glyph.map(str::to_string);
        }
        if let Some(bg) = &self.background {
            k.background = Some(bg.clone());
        }
        if let Some(c) = &self.color {
            k.label_color = Some(c.clone());
        }
        k
    }
}

impl Renderer {
    /// [`Renderer::render`], with a live face drawn over the key when there is one.
    pub fn render_live(
        &mut self,
        key: Option<&KeyConfig>,
        face: Option<&LiveFace>,
        default_glyph: Option<&str>,
        style: &Style,
        size: u32,
        pressed: bool,
    ) -> RgbaImage {
        let (Some(key), Some(face)) = (key, face) else { return self.render(key, style, size, pressed) };
        let key = face.apply(key, default_glyph);
        let mut img = self.render(Some(&key), style, size, false);
        let bg = self.background(Some(&key), style);
        if let Some(p) = face.progress {
            let fg = self.label_color(Some(&key), style, bg);
            let fill = face.progress_color.as_deref().and_then(Rgb::parse).unwrap_or(if style.follow_theme {
                self.theme.accent
            } else {
                fg
            });
            draw_progress(&mut img, p, bg.mix(fg, 0.18), fill);
        }
        if pressed { self.pressed(img, bg, size) } else { img }
    }
}

/// A bar across the bottom edge: `fill` for the first `progress` of its width, `track` after.
pub fn draw_progress(img: &mut RgbaImage, progress: f32, track: Rgb, fill: Rgb) {
    let (w, h) = img.dimensions();
    let bar = (h / 18).max(3).min(h);
    let filled = (w as f32 * progress.clamp(0.0, 1.0)).round() as u32;
    for y in h - bar..h {
        for x in 0..w {
            let c = if x < filled { fill } else { track };
            img.put_pixel(x, y, Rgba([c.0, c.1, c.2, 255]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;

    fn key_with(source: &str) -> KeyConfig {
        let cfg = Config::parse(&format!("[[key]]\nindex = 3\nlabel = \"CPU\"\n\n[key.source]\n{source}\n")).unwrap();
        cfg.keys.get(3).unwrap().clone()
    }

    fn source(src: &str) -> Result<LiveSource> {
        LiveSource::of(&key_with(src)).expect("the key has a source")
    }

    #[test]
    fn a_key_without_a_source_is_not_live() {
        assert!(LiveSource::of(&KeyConfig::new(0)).is_none());
    }

    #[test]
    fn a_cpu_source_parses_with_defaults() {
        let s = source("type = \"cpu\"").unwrap();
        assert_eq!(s, LiveSource { kind: SourceKind::Cpu { interval: Duration::from_secs(1) }, max_fps: 4.0 });
        assert_eq!(s.min_gap(), Duration::from_millis(250));
        let s = source("type = \"cpu\"\ninterval_ms = 500\nmax_fps = 2").unwrap();
        assert_eq!(s, LiveSource { kind: SourceKind::Cpu { interval: Duration::from_millis(500) }, max_fps: 2.0 });
    }

    #[test]
    fn max_fps_is_kept_within_limits() {
        assert_eq!(source("type = \"cpu\"\nmax_fps = 1000").unwrap().max_fps, MAX_FPS_LIMITS.1);
        assert_eq!(source("type = \"cpu\"\nmax_fps = 0").unwrap().max_fps, MAX_FPS_LIMITS.0);
        assert!(source("type = \"cpu\"\nmax_fps = \"fast\"").is_err());
    }

    #[test]
    fn an_unknown_source_type_loads_and_is_reported_by_name() {
        let s = source("type = \"weather\"\ncity = \"Austin\"").unwrap();
        assert_eq!(s.kind, SourceKind::Unknown { kind: "weather".into() });
        assert!(s.summary().contains("weather"), "{}", s.summary());
        assert_eq!(s.default_glyph(), None);
    }

    #[test]
    fn a_bad_interval_is_an_error() {
        for bad in ["interval_ms = 5", "interval_ms = -1", "interval_ms = \"1s\"", "interval_ms = 1.5"] {
            let e = source(&format!("type = \"cpu\"\n{bad}")).unwrap_err();
            assert!(format!("{e}").contains("interval_ms"), "{bad}: {e}");
        }
        assert!(source("interval_ms = 1000").unwrap_err().to_string().contains("type"));
    }

    #[test]
    fn a_source_survives_a_save_unchanged() {
        let src = "[[key]]\nindex = 3\nlabel = \"CPU\"\n\n[key.source]\ntype = \"cpu\"\ninterval_ms = 500\n";
        let cfg = Config::parse(src).unwrap();
        let path = std::env::temp_dir().join(format!("omadeck-test-{}-live-save.toml", std::process::id()));
        let saved = cfg.save_to(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let again = Config::parse(&saved).unwrap();
        assert_eq!(again, cfg);
        assert_eq!(
            LiveSource::of(again.keys.get(3).unwrap()).unwrap().unwrap(),
            source("type = \"cpu\"\ninterval_ms = 500").unwrap()
        );
    }

    #[test]
    fn live_text_replaces_the_label_and_keeps_the_rest() {
        let mut key = key_with("type = \"cpu\"");
        key.show_label = false;
        key.background = Some("#112233".into());
        let face = LiveFace { text: Some("42%".into()), ..Default::default() };
        let drawn = face.apply(&key, None);
        assert_eq!(drawn.label, "42%");
        assert!(drawn.show_label, "live text should show even when the label is hidden");
        assert_eq!(drawn.background.as_deref(), Some("#112233"));
        assert_eq!(drawn.action, key.action);
        assert_eq!(drawn.extra, key.extra);

        let face = LiveFace { background: Some("#ff0000".into()), color: Some("#00ff00".into()), ..Default::default() };
        let drawn = face.apply(&key, None);
        assert_eq!((drawn.background.as_deref(), drawn.label_color.as_deref()), (Some("#ff0000"), Some("#00ff00")));
        assert_eq!(drawn.label, "CPU");
    }

    #[test]
    fn the_default_glyph_is_used_only_when_the_key_has_no_picture() {
        let face = LiveFace { text: Some("1%".into()), ..Default::default() };
        let bare = key_with("type = \"cpu\"");
        assert_eq!(face.apply(&bare, Some("f4bc")).glyph.as_deref(), Some("f4bc"));

        let mut own = bare.clone();
        own.glyph = Some("f0ee0".into());
        assert_eq!(face.apply(&own, Some("f4bc")).glyph.as_deref(), Some("f0ee0"));

        let mut icon = bare.clone();
        icon.icon = Some("icons/cpu.png".into());
        let drawn = face.apply(&icon, Some("f4bc"));
        assert_eq!((drawn.icon.as_deref(), drawn.glyph.as_deref()), (Some("icons/cpu.png"), None));

        let face = LiveFace { glyph: Some("f0599".into()), ..Default::default() };
        let drawn = face.apply(&icon, Some("f4bc"));
        assert_eq!((drawn.icon.as_deref(), drawn.glyph.as_deref()), (None, Some("f0599")), "the face's glyph wins");
    }

    #[test]
    fn progress_is_rounded_so_jitter_does_not_repaint() {
        let a = LiveFace { progress: Some(0.4213), ..Default::default() }.rounded();
        let b = LiveFace { progress: Some(0.4189), ..Default::default() }.rounded();
        assert_eq!(a, b);
        assert_eq!(a.progress, Some(0.42));
        assert_eq!(LiveFace { progress: Some(7.0), ..Default::default() }.rounded().progress, Some(1.0));
        assert_eq!(LiveFace { progress: Some(f32::NAN), ..Default::default() }.rounded().progress, None);
    }

    #[test]
    fn a_progress_bar_fills_the_bottom_edge_in_proportion() {
        let (fill, track, bg) = (Rgb(255, 0, 0), Rgb(0, 0, 255), Rgba([9, 9, 9, 255]));
        let mut img = RgbaImage::from_pixel(72, 72, bg);
        draw_progress(&mut img, 0.25, track, fill);
        let px = |x, y| *img.get_pixel(x, y);
        let (red, blue) = (Rgba([255, 0, 0, 255]), Rgba([0, 0, 255, 255]));
        assert_eq!(px(0, 71), red);
        assert_eq!(px(17, 71), red);
        assert_eq!(px(18, 71), blue);
        assert_eq!(px(71, 71), blue);
        assert_eq!(px(0, 68), red, "the bar is 4 px tall on a 72 px key");
        assert_eq!(px(0, 67), bg, "nothing above the bar is touched");
        assert_eq!(px(40, 10), bg);
    }
}
