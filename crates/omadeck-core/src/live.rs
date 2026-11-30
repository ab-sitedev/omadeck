//! Live keys: a key with a `[key.source]` whose face is updated over time (CPU %, a script's
//! output, …). A source only changes how a key looks, never what it does.
//!
//! Fork feature; see `docs/design/live-keys.md`. The `source` table lives in the key's
//! flattened `extra`, so `KeyConfig` is untouched and other omadeck versions keep it on save.

pub mod clock;
pub mod feed;
pub mod form;
pub mod preset;
pub mod state;

use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::config::KeyConfig;

pub use state::States;

/// Repaints per second when a source doesn't say.
pub const DEFAULT_MAX_FPS: f32 = 4.0;
/// `max_fps` is kept within this range.
pub const MAX_FPS_LIMITS: (f32, f32) = (0.2, 15.0);
/// The shortest `interval_ms` a source may ask for.
pub const MIN_INTERVAL_MS: i64 = 100;
/// `interval_ms` when a `cpu` source doesn't say.
pub const CPU_INTERVAL_MS: i64 = 1000;
/// `interval_ms` when a `ram` source doesn't say.
pub const RAM_INTERVAL_MS: i64 = 2000;
/// `interval_ms` when a `gpu` source doesn't say.
pub const GPU_INTERVAL_MS: i64 = 1000;
/// The words `show` takes for a `ram` source; the first is the default.
pub const RAM_SHOW: [(&str, RamShow); 2] = [("percent", RamShow::Percent), ("used", RamShow::Used)];
/// The words `show` takes for a `gpu` source; the first is the default.
pub const GPU_SHOW: [(&str, GpuShow); 3] = [("util", GpuShow::Util), ("mem", GpuShow::Mem), ("temp", GpuShow::Temp)];
/// The words `display` takes; the first is the default.
pub const DISPLAYS: [(&str, Display); 4] =
    [("bar", Display::Bar), ("number", Display::Number), ("spark", Display::Spark), ("gauge", Display::Gauge)];

/// What makes a key live, read from its `[key.source]` table.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveSource {
    pub kind: SourceKind,
    /// Cap on how often the key is repainted.
    pub max_fps: f32,
    /// Small text under the live value, so the key stays identifiable ("CPU", "Austin").
    pub caption: Option<String>,
    /// How the face is drawn (see `docs/design/key-art.md`). Changing it doesn't restart the
    /// source.
    pub look: Look,
    /// The key's faces by state (`[key.states.NAME]`, see `docs/design/state-keys.md`). Not part
    /// of the source's feed: changing them doesn't restart it.
    pub states: States,
}

/// How a live face is drawn: options that don't change what the source runs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Look {
    pub display: Display,
    /// 0–1: from here on the bar, spark or gauge takes the theme's warning colour.
    pub warn: Option<f32>,
    /// 0–1: … its error colour.
    pub crit: Option<f32>,
    /// Colour the value text by the thresholds too.
    pub tint_value: bool,
}

/// What a live key draws with its value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Display {
    /// The value (with picture and caption), never a bar.
    Number,
    /// `Number` plus a bar along the bottom edge when the face has `progress`.
    #[default]
    Bar,
    /// A history graph of `progress` filling the key, the value on top.
    Spark,
    /// A round arc gauge filled to `progress`, the value in the middle.
    Gauge,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SourceKind {
    /// Total CPU busy percentage.
    Cpu { interval: Duration },
    /// Memory in use (`MemTotal − MemAvailable`).
    Ram { interval: Duration, show: RamShow },
    /// An NVIDIA GPU's utilisation, VRAM or temperature, from `nvidia-smi`.
    Gpu { interval: Duration, show: GpuShow, gpu: u32 },
    /// Local time in a small strftime subset (see [`clock`]).
    Clock { format: String },
    /// A shell command that prints faces, one line each. With an interval it's run again every
    /// `interval`; without one it keeps running and is restarted if it exits.
    Command { command: String, interval: Option<Duration> },
    /// A source type this version doesn't know. The key is drawn as configured.
    Unknown { kind: String },
}

impl LiveSource {
    /// The key's source: `None` if it has none, an error if its table is malformed.
    pub fn of(key: &KeyConfig) -> Option<Result<Self>> {
        key.extra.get("source").map(|v| {
            let mut source = Self::parse(v)?;
            source.states = States::of(key)?;
            Ok(source)
        })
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
        let caption = match t.get("caption") {
            None => None,
            Some(v) => Some(v.as_str().ok_or_else(|| anyhow!("`caption` should be text"))?.to_string()),
        };
        let kind = match kind {
            "cpu" => SourceKind::Cpu { interval: interval(t)?.unwrap_or(ms(CPU_INTERVAL_MS)) },
            "command" => {
                let command = t
                    .get("command")
                    .and_then(toml::Value::as_str)
                    .map(str::trim)
                    .filter(|c| !c.is_empty())
                    .ok_or_else(|| anyhow!("a command source needs a `command`"))?;
                SourceKind::Command { command: command.to_string(), interval: interval(t)? }
            }
            "ram" => SourceKind::Ram {
                interval: interval(t)?.unwrap_or(ms(RAM_INTERVAL_MS)),
                show: choice(t, "show", &RAM_SHOW)?,
            },
            "gpu" => SourceKind::Gpu {
                interval: interval(t)?.unwrap_or(ms(GPU_INTERVAL_MS)),
                show: choice(t, "show", &GPU_SHOW)?,
                gpu: match t.get("gpu") {
                    None => 0,
                    Some(v) => v
                        .as_integer()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| anyhow!("`gpu` should be a GPU index, like 0"))?,
                },
            },
            "clock" => {
                let format = match t.get("format") {
                    None => clock::DEFAULT_FORMAT.to_string(),
                    Some(v) => {
                        v.as_str().ok_or_else(|| anyhow!("`format` should be text, like \"%H:%M\""))?.to_string()
                    }
                };
                clock::check(&format)?;
                SourceKind::Clock { format }
            }
            other => SourceKind::Unknown { kind: other.to_string() },
        };
        let display = choice(t, "display", &DISPLAYS)?;
        let (warn, crit) = (fraction(t, "warn")?, fraction(t, "crit")?);
        if let (Some(w), Some(c)) = (warn, crit)
            && c < w
        {
            bail!("`crit` ({c}) should be at least `warn` ({w})");
        }
        let tint_value = match t.get("tint_value") {
            None => false,
            Some(v) => v.as_bool().ok_or_else(|| anyhow!("`tint_value` should be true or false"))?,
        };
        Ok(Self { kind, max_fps, caption, look: Look { display, warn, crit, tint_value }, states: States::default() })
    }

    /// Whether `other` runs the same thing (and so can keep running, with its history), even
    /// if it's drawn differently.
    pub fn same_feed(&self, other: &LiveSource) -> bool {
        self.kind == other.kind
    }

    /// The shortest time between two repaints of the key.
    pub fn min_gap(&self) -> Duration {
        Duration::from_secs_f32(1.0 / self.max_fps)
    }

    /// How often the source samples, if it samples on a schedule.
    pub fn interval(&self) -> Option<Duration> {
        match &self.kind {
            SourceKind::Cpu { interval } | SourceKind::Ram { interval, .. } | SourceKind::Gpu { interval, .. } => {
                Some(*interval)
            }
            SourceKind::Command { interval, .. } => *interval,
            SourceKind::Clock { .. } | SourceKind::Unknown { .. } => None,
        }
    }

    /// The glyph drawn when the key has no icon or glyph of its own.
    pub fn default_glyph(&self) -> Option<&'static str> {
        match self.kind {
            SourceKind::Cpu { .. } => Some("f4bc"),
            // A memory stick, so it doesn't look like the CPU's chip.
            SourceKind::Ram { .. } => Some("efc5"),
            SourceKind::Gpu { show: GpuShow::Temp, .. } => Some("f050f"),
            SourceKind::Gpu { .. } => Some("f08ae"),
            SourceKind::Clock { .. } => Some("f0954"),
            SourceKind::Command { .. } | SourceKind::Unknown { .. } => None,
        }
    }

    pub fn summary(&self) -> String {
        match &self.kind {
            SourceKind::Cpu { interval } => format!("CPU every {} ms", interval.as_millis()),
            SourceKind::Ram { interval, show } => format!("RAM ({show:?}) every {} ms", interval.as_millis()),
            SourceKind::Gpu { interval, show, gpu } => {
                format!("GPU {gpu} ({show:?}) every {} ms", interval.as_millis())
            }
            SourceKind::Clock { format } => format!("clock “{format}”"),
            SourceKind::Command { command, interval: Some(i) } => {
                format!("command `{command}` every {} ms", i.as_millis())
            }
            SourceKind::Command { command, interval: None } => format!("command `{command}` (keeps running)"),
            SourceKind::Unknown { kind } => format!("“{kind}” (not supported by this version)"),
        }
    }
}

/// What a `ram` key shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RamShow {
    /// Percent of memory in use.
    Percent,
    /// Memory in use, in GiB.
    Used,
}

/// What a `gpu` key shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuShow {
    /// Utilisation %.
    Util,
    /// VRAM in use.
    Mem,
    /// Temperature, °C.
    Temp,
}

/// One of a fixed set of words; the first is the default.
fn choice<T: Copy>(t: &toml::Table, name: &str, options: &[(&str, T)]) -> Result<T> {
    let Some(v) = t.get(name) else { return Ok(options[0].1) };
    let words: Vec<_> = options.iter().map(|(w, _)| format!("\"{w}\"")).collect();
    v.as_str()
        .and_then(|s| options.iter().find(|(w, _)| *w == s))
        .map(|(_, o)| *o)
        .ok_or_else(|| anyhow!("`{name}` should be one of {}", words.join(", ")))
}

/// A threshold between 0 and 1, if it's set.
fn fraction(t: &toml::Table, name: &str) -> Result<Option<f32>> {
    t.get(name)
        .map(|v| {
            number(v)
                .filter(|n| (0.0..=1.0).contains(n))
                .ok_or_else(|| anyhow!("`{name}` should be a number from 0 to 1, like 0.75"))
        })
        .transpose()
}

fn number(v: &toml::Value) -> Option<f32> {
    v.as_float().map(|f| f as f32).or_else(|| v.as_integer().map(|i| i as f32))
}

fn ms(n: i64) -> Duration {
    Duration::from_millis(n as u64)
}

/// `interval_ms`, if it's set.
fn interval(t: &toml::Table) -> Result<Option<Duration>> {
    match t.get("interval_ms") {
        None => Ok(None),
        Some(v) => {
            v.as_integer().filter(|n| *n >= MIN_INTERVAL_MS).map(|n| Some(Duration::from_millis(n as u64))).ok_or_else(
                || anyhow!("`interval_ms` should be a whole number of milliseconds, at least {MIN_INTERVAL_MS}"),
            )
        }
    }
}

/// One update from a source. Every field is optional; a missing one keeps the key's own
/// setting. Command sources send these as JSON lines, so unknown fields are ignored.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveFace {
    /// Replaces the label.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Small text under the value; overrides the source's `caption` (`""` hides it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub glyph: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    /// Label colour.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// 0–1: a bar along the bottom edge.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress_color: Option<String>,
    /// The state a state key is in: picks its `[key.states.NAME]` face.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

impl LiveFace {
    /// One line of a command source's output: a JSON object, or anything else as plain text.
    /// A blank line says nothing.
    pub fn from_line(line: &str) -> Option<Self> {
        let line = line.trim();
        if line.is_empty() {
            return None;
        }
        if line.starts_with('{')
            && let Ok(face) = serde_json::from_str::<LiveFace>(line)
        {
            return Some(face);
        }
        Some(LiveFace { text: Some(line.to_string()), ..Default::default() })
    }

    /// Round progress to 1 % (and drop a non-number), so a source's jitter doesn't count as a
    /// change worth repainting.
    pub fn rounded(mut self) -> Self {
        self.progress = self.progress.filter(|p| p.is_finite()).map(|p| (p.clamp(0.0, 1.0) * 100.0).round() / 100.0);
        self
    }

    /// The caption to draw: the face's own, else the source's. Blank means none.
    pub fn caption<'a>(&'a self, source: &'a LiveSource) -> Option<&'a str> {
        self.caption.as_deref().or(source.caption.as_deref()).map(str::trim).filter(|c| !c.is_empty())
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
        assert_eq!(
            s,
            LiveSource {
                kind: SourceKind::Cpu { interval: Duration::from_secs(1) },
                max_fps: 4.0,
                caption: None,
                look: Look::default(),
                states: States::default()
            }
        );
        assert_eq!(s.min_gap(), Duration::from_millis(250));
        let s = source("type = \"cpu\"\ninterval_ms = 500\nmax_fps = 2").unwrap();
        assert_eq!(
            s,
            LiveSource {
                kind: SourceKind::Cpu { interval: Duration::from_millis(500) },
                max_fps: 2.0,
                caption: None,
                look: Look::default(),
                states: States::default()
            }
        );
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
    fn a_command_source_parses_with_and_without_an_interval() {
        let s = source("type = \"command\"\ncommand = \" ~/bin/weather.sh \"").unwrap();
        assert_eq!(s.kind, SourceKind::Command { command: "~/bin/weather.sh".into(), interval: None });
        assert_eq!(s.interval(), None);
        let s = source("type = \"command\"\ncommand = \"date\"\ninterval_ms = 60000").unwrap();
        assert_eq!(s.kind, SourceKind::Command { command: "date".into(), interval: Some(Duration::from_secs(60)) });
        assert!(s.summary().contains("every 60000 ms"), "{}", s.summary());
    }

    #[test]
    fn a_command_source_without_a_command_is_an_error() {
        for bad in ["", "command = \"  \"", "command = 3"] {
            let e = source(&format!("type = \"command\"\n{bad}")).unwrap_err();
            assert!(e.to_string().contains("`command`"), "{bad}: {e}");
        }
    }

    #[test]
    fn ram_gpu_and_clock_sources_parse_with_defaults() {
        let ram = source("type = \"ram\"").unwrap();
        assert_eq!(ram.kind, SourceKind::Ram { interval: Duration::from_secs(2), show: RamShow::Percent });
        assert_eq!(ram.default_glyph(), Some("efc5"));
        let gpu = source("type = \"gpu\"").unwrap();
        assert_eq!(gpu.kind, SourceKind::Gpu { interval: Duration::from_secs(1), show: GpuShow::Util, gpu: 0 });
        assert_eq!(gpu.default_glyph(), Some("f08ae"));
        let clock = source("type = \"clock\"").unwrap();
        assert_eq!(clock.kind, SourceKind::Clock { format: "%H:%M".into() });
        assert_eq!((clock.interval(), clock.default_glyph()), (None, Some("f0954")));
    }

    #[test]
    fn ram_gpu_and_clock_options_are_read() {
        let ram = source("type = \"ram\"\nshow = \"used\"\ninterval_ms = 500").unwrap();
        assert_eq!(ram.kind, SourceKind::Ram { interval: Duration::from_millis(500), show: RamShow::Used });
        let gpu = source("type = \"gpu\"\nshow = \"temp\"\ngpu = 1\ninterval_ms = 2000").unwrap();
        assert_eq!(gpu.kind, SourceKind::Gpu { interval: Duration::from_secs(2), show: GpuShow::Temp, gpu: 1 });
        assert_eq!(gpu.default_glyph(), Some("f050f"), "a thermometer for temperature");
        assert_eq!(source("type = \"gpu\"\nshow = \"mem\"").unwrap().interval(), Some(Duration::from_secs(1)));
        let clock = source("type = \"clock\"\nformat = \"%-I:%M %p\"").unwrap();
        assert_eq!(clock.kind, SourceKind::Clock { format: "%-I:%M %p".into() });
    }

    #[test]
    fn a_bad_show_gpu_or_format_is_an_error() {
        for (src, says) in [
            ("type = \"ram\"\nshow = \"free\"", "\"percent\", \"used\""),
            ("type = \"gpu\"\nshow = \"fan\"", "\"util\", \"mem\", \"temp\""),
            ("type = \"gpu\"\nshow = 1", "`show`"),
            ("type = \"gpu\"\ngpu = -1", "`gpu`"),
            ("type = \"gpu\"\ngpu = \"0\"", "`gpu`"),
            ("type = \"clock\"\nformat = \"%Z\"", "%Z"),
            ("type = \"clock\"\nformat = \"\"", "blank"),
            ("type = \"clock\"\nformat = 12", "`format`"),
        ] {
            let e = source(src).unwrap_err().to_string();
            assert!(e.contains(says), "{src}: {e}");
        }
    }

    #[test]
    fn a_display_style_is_read_and_checked() {
        assert_eq!(source("type = \"cpu\"").unwrap().look.display, Display::Bar, "bar is the default");
        for (word, d) in
            [("number", Display::Number), ("bar", Display::Bar), ("spark", Display::Spark), ("gauge", Display::Gauge)]
        {
            assert_eq!(source(&format!("type = \"cpu\"\ndisplay = \"{word}\"")).unwrap().look.display, d);
        }
        let e = source("type = \"cpu\"\ndisplay = \"pie\"").unwrap_err().to_string();
        assert!(e.contains("`display`") && e.contains("\"spark\""), "{e}");
    }

    #[test]
    fn warn_and_crit_are_read_and_checked() {
        let s = source("type = \"gpu\"\nwarn = 0.75\ncrit = 0.9\ntint_value = true").unwrap();
        assert_eq!((s.look.warn, s.look.crit, s.look.tint_value), (Some(0.75), Some(0.9), true));
        let s = source("type = \"gpu\"\ncrit = 1").unwrap();
        assert_eq!((s.look.warn, s.look.crit, s.look.tint_value), (None, Some(1.0), false));
        for (bad, says) in [
            ("warn = 75", "`warn`"),
            ("crit = -0.1", "`crit`"),
            ("warn = \"high\"", "`warn`"),
            ("warn = 0.9\ncrit = 0.8", "at least `warn`"),
            ("tint_value = \"yes\"", "`tint_value`"),
        ] {
            let e = source(&format!("type = \"cpu\"\n{bad}")).unwrap_err().to_string();
            assert!(e.contains(says), "{bad}: {e}");
        }
        assert!(s.same_feed(&source("type = \"gpu\"").unwrap()), "thresholds are only looks");
    }

    #[test]
    fn only_what_a_source_runs_decides_whether_it_is_the_same_feed() {
        let a = source("type = \"cpu\"\ncaption = \"CPU\"").unwrap();
        let b = source("type = \"cpu\"\ndisplay = \"spark\"\nmax_fps = 9").unwrap();
        assert!(a.same_feed(&b));
        assert!(!a.same_feed(&source("type = \"cpu\"\ninterval_ms = 500").unwrap()));
    }

    #[test]
    fn a_caption_is_read_from_the_source() {
        assert_eq!(source("type = \"cpu\"\ncaption = \"CPU\"").unwrap().caption.as_deref(), Some("CPU"));
        assert!(source("type = \"cpu\"\ncaption = 1").is_err());
    }

    #[test]
    fn the_face_caption_wins_and_a_blank_one_hides_it() {
        let src = source("type = \"cpu\"\ncaption = \"CPU\"").unwrap();
        let plain = LiveFace::default();
        assert_eq!(plain.caption(&src), Some("CPU"));
        let own = LiveFace { caption: Some("Core 3".into()), ..Default::default() };
        assert_eq!(own.caption(&src), Some("Core 3"));
        let blank = LiveFace { caption: Some(" ".into()), ..Default::default() };
        assert_eq!(blank.caption(&src), None);
        assert_eq!(plain.caption(&source("type = \"cpu\"").unwrap()), None);
    }

    #[test]
    fn a_json_line_sets_only_the_fields_it_names() {
        let f = LiveFace::from_line(r##"{"text": "23°", "progress": 0.5, "background": "#102030"}"##).unwrap();
        assert_eq!(
            f,
            LiveFace {
                text: Some("23°".into()),
                progress: Some(0.5),
                background: Some("#102030".into()),
                ..Default::default()
            }
        );
    }

    #[test]
    fn a_line_can_name_a_state_alone_or_with_other_fields() {
        let f = LiveFace::from_line(r#"{"state": "on"}"#).unwrap();
        assert_eq!(f, LiveFace { state: Some("on".into()), ..Default::default() });
        let f = LiveFace::from_line(r#"{"state": "off", "text": "42%"}"#).unwrap();
        assert_eq!((f.state.as_deref(), f.text.as_deref()), (Some("off"), Some("42%")));
    }

    const STATE_KEY: &str = "[[key]]\nindex = 10\nglyph = \"f075f\"\n\n[key.action]\ntype = \"app\"\n\
                             command = \"omarchy audio output volume mute-toggle\"\n\n[key.source]\n\
                             type = \"command\"\ncommand = \"live/mute-watch.sh\"\n\n[key.states.on]\n\
                             glyph = \"f075f\"\nbackground = \"error\"\n\n[key.states.off]\nglyph = \"f057e\"\n";

    #[test]
    fn a_sources_states_are_read_from_the_key() {
        let cfg = Config::parse(STATE_KEY).unwrap();
        let s = LiveSource::of(cfg.keys.get(10).unwrap()).unwrap().unwrap();
        assert_eq!(s.states.get(Some("off")).unwrap().glyph.as_deref(), Some("f057e"));
        assert!(source("type = \"cpu\"").unwrap().states.is_empty());
    }

    #[test]
    fn states_survive_a_save_unchanged() {
        let cfg = Config::parse(STATE_KEY).unwrap();
        let path = std::env::temp_dir().join(format!("omadeck-test-{}-states-save.toml", std::process::id()));
        let saved = cfg.save_to(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let again = Config::parse(&saved).unwrap();
        assert_eq!(again, cfg);
        assert_eq!(again.keys.get(10).unwrap().extra.get("states"), cfg.keys.get(10).unwrap().extra.get("states"));
    }

    #[test]
    fn a_malformed_states_table_makes_the_key_draw_as_configured() {
        let cfg = Config::parse(&STATE_KEY.replace("background = \"error\"", "background = \"reddish\"")).unwrap();
        let e = LiveSource::of(cfg.keys.get(10).unwrap()).unwrap().unwrap_err();
        assert!(e.to_string().contains("states.on.background"), "{e}");
    }

    #[test]
    fn changing_only_the_states_keeps_the_same_feed() {
        let a = Config::parse(STATE_KEY).unwrap();
        let b = Config::parse(&STATE_KEY.replace("\"f057e\"", "\"f0581\"")).unwrap();
        let (a, b) = (LiveSource::of(a.keys.get(10).unwrap()), LiveSource::of(b.keys.get(10).unwrap()));
        let (a, b) = (a.unwrap().unwrap(), b.unwrap().unwrap());
        assert_ne!(a, b);
        assert!(a.same_feed(&b));
    }

    #[test]
    fn unknown_fields_and_nulls_in_a_line_are_ignored() {
        let f = LiveFace::from_line(r#"{"text": "1", "glyph": null, "sparkline": [1, 2, 3]}"#).unwrap();
        assert_eq!(f, LiveFace { text: Some("1".into()), ..Default::default() });
    }

    #[test]
    fn an_empty_object_puts_the_configured_face_back() {
        let f = LiveFace::from_line("{}").unwrap();
        assert_eq!(f, LiveFace::default());
        let key = key_with("type = \"command\"\ncommand = \"x\"");
        assert_eq!(f.apply(&key, None), key);
    }

    #[test]
    fn a_line_that_is_not_a_json_object_is_shown_as_text() {
        for line in ["12:45", "42", "\"quoted\"", "{\"text\": \"unfinished", "[1, 2]"] {
            assert_eq!(LiveFace::from_line(line).unwrap().text.as_deref(), Some(line), "{line}");
        }
        assert_eq!(LiveFace::from_line("  padded \n").unwrap().text.as_deref(), Some("padded"));
    }

    #[test]
    fn a_blank_line_says_nothing() {
        assert_eq!(LiveFace::from_line(""), None);
        assert_eq!(LiveFace::from_line("   \r"), None);
    }
}
