//! Presets for the configurator's "Add live key…" menu: whole keys (face, action, source and
//! states) in one click, and the scripts they run.
//!
//! Fork feature; see `docs/design/live-editor.md`. Each preset is a key as it was configured
//! by hand on the Home and Stats pages (`fixtures/live-keys.toml`), so it reproduces that key.

use std::path::Path;

use anyhow::{Context, Result};

use super::form;
use crate::config::{Action, KeyConfig};

/// A key the menu can fill in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preset {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    /// The key, without its `index`.
    toml: &'static str,
    /// Scripts in `live/` it runs.
    pub scripts: &'static [&'static str],
    /// Its `warn`/`crit` come from the GPU's temperature limits.
    pub gpu_temp: bool,
}

pub const PRESETS: [Preset; 8] = [
    Preset {
        id: "cpu",
        title: "CPU sparkline",
        subtitle: "CPU usage over time; opens btop",
        toml: "label = \"CPU\"\n\n[action]\ntype = \"app\"\ncommand = \"omarchy launch or focus tui btop\"\n\n\
               [source]\ntype = \"cpu\"\ndisplay = \"spark\"\ncaption = \"CPU\"\n",
        scripts: &[],
        gpu_temp: false,
    },
    Preset {
        id: "gpu-util",
        title: "GPU util sparkline",
        subtitle: "NVIDIA GPU utilisation over time",
        toml: "label = \"GPU\"\n\n[source]\ntype = \"gpu\"\nshow = \"util\"\ndisplay = \"spark\"\ncaption = \"GPU\"\n",
        scripts: &[],
        gpu_temp: false,
    },
    Preset {
        id: "gpu-temp",
        title: "GPU temp gauge",
        subtitle: "Turns yellow and red at your GPU's own limits",
        toml: "label = \"GPU temp\"\n\n[source]\ntype = \"gpu\"\nshow = \"temp\"\ndisplay = \"gauge\"\n\
               caption = \"GPU temp\"\n",
        scripts: &[],
        gpu_temp: true,
    },
    Preset {
        id: "ram",
        title: "RAM gauge",
        subtitle: "Memory in use",
        toml: "label = \"RAM\"\n\n[source]\ntype = \"ram\"\ndisplay = \"gauge\"\ncaption = \"RAM\"\n",
        scripts: &[],
        gpu_temp: false,
    },
    Preset {
        id: "clock",
        title: "Clock",
        subtitle: "The time, 24-hour",
        toml: "label = \"Clock\"\n\n[source]\ntype = \"clock\"\nformat = \"%H:%M\"\ncaption = \"Time\"\n",
        scripts: &[],
        gpu_temp: false,
    },
    Preset {
        id: "weather",
        title: "Weather",
        subtitle: "Temperature and sky from wttr.in, every 15 minutes",
        toml: "label = \"Weather\"\n\n[source]\ntype = \"command\"\ncommand = \"WEATHER_UNITS=u live/weather.sh\"\n\
               interval_ms = 900000\ncaption = \"Weather\"\n",
        scripts: &["weather.sh"],
        gpu_temp: false,
    },
    Preset {
        id: "mute",
        title: "Mute toggle",
        subtitle: "Mutes sound; red while muted",
        toml: "glyph = \"\u{f075f}\"\n\n[action]\ntype = \"script\"\npath = \"live/mute-toggle.sh\"\n\n\
               [source]\ntype = \"command\"\ncommand = \"live/mute-watch.sh\"\n\n\
               [states.on]\nglyph = \"f075f\"\nbackground = \"error\"\n\n[states.off]\nglyph = \"f057e\"\n",
        scripts: &["mute-toggle.sh", "mute-watch.sh"],
        gpu_temp: false,
    },
    Preset {
        id: "nightlight",
        title: "Night light toggle",
        subtitle: "Omarchy's night light; yellow while on",
        toml: "glyph = \"\u{f0594}\"\n\n[action]\ntype = \"app\"\ncommand = \"omarchy toggle nightlight\"\n\n\
               [source]\ntype = \"command\"\ncommand = \"live/nightlight-watch.sh\"\n\n\
               [states.on]\nglyph = \"f0594\"\nbackground = \"warning\"\n",
        scripts: &["nightlight-watch.sh"],
        gpu_temp: false,
    },
];

/// The scripts presets copy, as shipped in `examples/live/`.
const SCRIPTS: [(&str, &str); 4] = [
    ("weather.sh", include_str!("../../../../examples/live/weather.sh")),
    ("mute-toggle.sh", include_str!("../../../../examples/live/mute-toggle.sh")),
    ("mute-watch.sh", include_str!("../../../../examples/live/mute-watch.sh")),
    ("nightlight-watch.sh", include_str!("../../../../examples/live/nightlight-watch.sh")),
];

/// `warn`/`crit` when the GPU's limits can't be read: what the rule gives for a typical NVIDIA
/// card (target 83 °C, max operating 93 °C).
pub const FALLBACK_THRESHOLDS: (f64, f64) = (0.8, 0.92);

impl Preset {
    pub fn by_id(id: &str) -> Option<&'static Preset> {
        PRESETS.iter().find(|p| p.id == id)
    }

    /// The preset as key `index`, with `thresholds` (`warn`, `crit`) for a GPU temperature.
    pub fn key(&self, index: u8, thresholds: (f64, f64)) -> KeyConfig {
        let mut key: KeyConfig =
            toml::from_str(&format!("index = {index}\n{}", self.toml)).expect("presets are valid keys");
        if self.gpu_temp {
            let (warn, crit) = thresholds;
            form::set(&mut key, form::Field::Warn, Some(toml::Value::Float(warn))).expect("valid warn");
            form::set(&mut key, form::Field::Crit, Some(toml::Value::Float(crit))).expect("valid crit");
        }
        key
    }

    /// Make `key` this preset: its face, source and states, and its action unless the preset's
    /// is *Nothing* (then the key keeps its own).
    pub fn apply(&self, key: &mut KeyConfig, thresholds: (f64, f64)) {
        let mut new = self.key(key.index, thresholds);
        if new.action == Action::None {
            new.action = key.action.clone();
            new.on_release = key.on_release.clone();
        }
        *key = new;
    }

    /// Copy the preset's scripts into `dir` (`~/.config/omadeck/live`), executable, if a file of
    /// that name isn't there yet. Returns the names it copied.
    pub fn install_scripts(&self, dir: &Path) -> Result<Vec<&'static str>> {
        use std::os::unix::fs::PermissionsExt;
        let mut copied = Vec::new();
        for name in self.scripts {
            let path = dir.join(name);
            if path.exists() || path.is_symlink() {
                continue;
            }
            let body = SCRIPTS.iter().find(|(n, _)| n == name).map(|(_, b)| *b).expect("a shipped script");
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
            std::fs::write(&path, body).with_context(|| format!("writing {}", path.display()))?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
            copied.push(*name);
        }
        Ok(copied)
    }
}

/// A GPU's temperature limits, from `nvidia-smi -q -d TEMPERATURE`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TempLimits {
    /// "GPU Target Temperature Specification"
    pub target: Option<u32>,
    /// "GPU Max Operating Temp"
    pub max_operating: Option<u32>,
    /// "GPU Slowdown Temp"
    pub slowdown: Option<u32>,
}

impl TempLimits {
    /// Read the limits from `nvidia-smi -q -d TEMPERATURE`'s output (one GPU's).
    pub fn parse(out: &str) -> Self {
        let mut l = Self::default();
        for line in out.lines() {
            let Some((name, value)) = line.split_once(':') else { continue };
            let c = value.trim().strip_suffix(" C").and_then(|n| n.trim().parse::<u32>().ok());
            match name.trim() {
                "GPU Target Temperature Specification" => l.target = c,
                "GPU Max Operating Temp" => l.max_operating = c,
                "GPU Slowdown Temp" => l.slowdown = c,
                _ => {}
            }
        }
        l
    }

    /// `warn` at the target temperature rounded down to 5 °C; `crit` 1 °C under the lower of
    /// max operating and slowdown. `None` without a target or either upper limit.
    pub fn thresholds(&self) -> Option<(f64, f64)> {
        let target = self.target?;
        let top = match (self.max_operating, self.slowdown) {
            (Some(a), Some(b)) => a.min(b),
            (a, b) => a.or(b)?,
        };
        let warn = (target / 5 * 5) as f64;
        let crit = (top.saturating_sub(1)) as f64;
        (warn < crit && crit <= 100.0).then(|| (warn / 100.0, crit / 100.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    const MINE: &str = include_str!("fixtures/live-keys.toml");

    /// Which configured key each preset was made from: (page, index).
    const MADE_FROM: [(&str, Option<&str>, u8); 8] = [
        ("cpu", Some("Stats"), 1),
        ("weather", Some("Stats"), 2),
        ("gpu-util", Some("Stats"), 3),
        ("gpu-temp", Some("Stats"), 4),
        ("ram", Some("Stats"), 5),
        ("clock", Some("Stats"), 6),
        ("mute", None, 10),
        ("nightlight", None, 11),
    ];

    const RTX_3060_TI: &str = "Attached GPUs                                          : 1\n\
        GPU 00000000:06:00.0\n    Temperature\n\
        GPU Current Temp                               : 47 C\n\
        GPU Current Max Temp                           : N/A\n\
        GPU Shutdown Temp                              : 98 C\n\
        GPU Slowdown Temp                              : 95 C\n\
        GPU Max Operating Temp                         : 93 C\n\
        GPU Target Temperature Specification           : 83 C\n\
        Memory Current Temp                            : N/A\n";

    fn thresholds() -> (f64, f64) {
        TempLimits::parse(RTX_3060_TI).thresholds().unwrap()
    }

    #[test]
    fn every_preset_reproduces_the_key_it_was_made_from() {
        let mine = Config::parse(MINE).unwrap();
        assert_eq!(MADE_FROM.len(), PRESETS.len());
        for (id, page, index) in MADE_FROM {
            let want = mine.key(page, index).unwrap();
            let mut got = KeyConfig::new(index);
            Preset::by_id(id).unwrap().apply(&mut got, thresholds());
            assert_eq!(&got, want, "{id}");
            assert_eq!(toml::Value::try_from(&got).unwrap(), toml::Value::try_from(want).unwrap(), "{id}");
        }
    }

    #[test]
    fn every_preset_round_trips_through_a_save() {
        let mut cfg = Config::default();
        let mut page = crate::config::Page::new("Scratch");
        for (n, p) in PRESETS.iter().enumerate() {
            p.apply(page.keys.get_mut(n as u8), thresholds());
        }
        cfg.pages.push(page);
        let path = std::env::temp_dir().join(format!("omadeck-test-{}-presets.toml", std::process::id()));
        let saved = cfg.save_to(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let back = Config::parse(&saved).unwrap();
        assert_eq!(back, cfg);
        for (n, p) in PRESETS.iter().enumerate() {
            let k = back.key(Some("Scratch"), n as u8).unwrap();
            assert!(crate::live::LiveSource::of(k).unwrap().is_ok(), "{}", p.id);
            assert_eq!(form::problem(k), None, "{}", p.id);
        }
        assert!(saved.contains("[page.key.source]\ntype = \"gpu\"\nshow = \"temp\"\ndisplay = \"gauge\"\n"), "{saved}");
    }

    #[test]
    fn gpu_temperature_thresholds_come_from_its_limits() {
        assert_eq!(
            TempLimits::parse(RTX_3060_TI),
            TempLimits { target: Some(83), max_operating: Some(93), slowdown: Some(95) }
        );
        assert_eq!(thresholds(), (0.8, 0.92));
        assert_eq!(thresholds(), FALLBACK_THRESHOLDS, "the fallback is what the rule gives a typical card");
        let other = TempLimits { target: Some(87), max_operating: None, slowdown: Some(91) };
        assert_eq!(other.thresholds(), Some((0.85, 0.90)));
        assert_eq!(TempLimits::parse("No devices were found").thresholds(), None);
        assert_eq!(TempLimits { target: Some(83), ..Default::default() }.thresholds(), None);
    }

    #[test]
    fn a_preset_keeps_the_keys_action_when_it_has_none_of_its_own() {
        let mut k = KeyConfig::new(2);
        k.action = Action::App { command: "nvidia-settings".into() };
        Preset::by_id("gpu-util").unwrap().apply(&mut k, thresholds());
        assert_eq!(k.action, Action::App { command: "nvidia-settings".into() });
        Preset::by_id("nightlight").unwrap().apply(&mut k, thresholds());
        assert_eq!(k.action, Action::App { command: "omarchy toggle nightlight".into() });
        assert_eq!(k.index, 2);
    }

    #[test]
    fn a_preset_copies_its_scripts_only_if_they_are_missing() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("omadeck-test-{}-preset-scripts", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("mute-toggle.sh"), "# mine\n").unwrap();
        let mute = Preset::by_id("mute").unwrap();
        assert_eq!(mute.install_scripts(&dir).unwrap(), ["mute-watch.sh"]);
        assert_eq!(std::fs::read_to_string(dir.join("mute-toggle.sh")).unwrap(), "# mine\n", "never overwritten");
        let watch = dir.join("mute-watch.sh");
        assert_eq!(std::fs::read_to_string(&watch).unwrap(), include_str!("../../../../examples/live/mute-watch.sh"));
        assert_eq!(std::fs::metadata(&watch).unwrap().permissions().mode() & 0o777, 0o755);
        assert!(mute.install_scripts(&dir).unwrap().is_empty());
        assert!(Preset::by_id("cpu").unwrap().install_scripts(&dir.join("nope")).unwrap().is_empty());
        assert!(!dir.join("nope").exists(), "nothing to copy makes no directory");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_script_a_preset_names_is_shipped() {
        for p in PRESETS {
            for s in p.scripts {
                assert!(SCRIPTS.iter().any(|(n, _)| n == s), "{}: {s}", p.id);
            }
        }
    }
}
