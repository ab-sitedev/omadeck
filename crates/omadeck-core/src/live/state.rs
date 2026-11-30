//! State keys: a live key whose source names a state ("on", "off", …) and whose config says
//! how each state looks, in `[key.states.NAME]` tables.
//!
//! Fork feature; see `docs/design/state-keys.md`. `states` lives in the key's flattened
//! `extra`, like `source`, so other omadeck versions keep it on save.

use std::collections::BTreeMap;

use anyhow::{Result, anyhow, bail};

use crate::config::KeyConfig;
use crate::theme::Rgb;

/// How far apart in brightness a label and its background must be to read (as upstream's
/// `Renderer::label_color` decides).
const READABLE: f32 = 0.35;

/// A key's faces by state name. Empty for a key without `states`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct States(BTreeMap<String, StateFace>);

/// How a key looks in one state. Anything left out keeps the key's own setting.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StateFace {
    pub glyph: Option<String>,
    pub icon: Option<String>,
    pub label: Option<String>,
    pub background: Option<Colour>,
    pub label_color: Option<Colour>,
}

/// A colour in a state table: `#rrggbb`, or one of the theme's by role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Colour {
    Hex(Rgb),
    Theme(Role),
}

/// The theme colours a state can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Accent,
    Foreground,
    Background,
    Muted,
    /// The threshold warning colour (the theme's yellow, see `art::alert`).
    Warning,
    /// The threshold error colour (the theme's red).
    Error,
}

/// The theme colour names a state colour can use.
pub const ROLES: [(&str, Role); 6] = [
    ("accent", Role::Accent),
    ("foreground", Role::Foreground),
    ("background", Role::Background),
    ("muted", Role::Muted),
    ("warning", Role::Warning),
    ("error", Role::Error),
];

impl States {
    /// The key's `states` table; empty if it has none.
    pub fn of(key: &KeyConfig) -> Result<Self> {
        key.extra.get("states").map(Self::parse).unwrap_or_else(|| Ok(Self::default()))
    }

    pub fn parse(v: &toml::Value) -> Result<Self> {
        let t = v.as_table().ok_or_else(|| anyhow!("`states` should be tables, like [key.states.on]"))?;
        let mut states = BTreeMap::new();
        for (name, v) in t {
            states.insert(name.clone(), StateFace::parse(name, v)?);
        }
        Ok(Self(states))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The face for `state`, if the key has one for it.
    pub fn get(&self, state: Option<&str>) -> Option<&StateFace> {
        self.0.get(state?)
    }
}

impl StateFace {
    fn parse(name: &str, v: &toml::Value) -> Result<Self> {
        let t = v.as_table().ok_or_else(|| anyhow!("`states.{name}` should be a table, like [key.states.{name}]"))?;
        let text = |field: &str| -> Result<Option<String>> {
            t.get(field)
                .map(|v| {
                    v.as_str().map(str::to_string).ok_or_else(|| anyhow!("`states.{name}.{field}` should be text"))
                })
                .transpose()
        };
        let colour = |field: &str| -> Result<Option<Colour>> {
            let Some(s) = text(field)? else { return Ok(None) };
            Colour::parse(&s).map(Some).ok_or_else(|| {
                let roles: Vec<_> = ROLES.iter().map(|(w, _)| format!("\"{w}\"")).collect();
                anyhow!("`states.{name}.{field}` should be \"#rrggbb\" or one of {}", roles.join(", "))
            })
        };
        // Settings this version doesn't know are left alone, so a newer config still loads.
        let face = Self {
            glyph: text("glyph")?,
            icon: text("icon")?,
            label: text("label")?,
            background: colour("background")?,
            label_color: colour("label_color")?,
        };
        if face.glyph.as_deref().is_some_and(|g| g.trim().is_empty()) {
            bail!("`states.{name}.glyph` is empty");
        }
        Ok(face)
    }

    /// `key` as it looks in this state. `theme` gives the colour for a role.
    pub fn applied(&self, key: &KeyConfig, theme: impl Fn(Role) -> Rgb) -> KeyConfig {
        let mut k = key.clone();
        if let Some(icon) = &self.icon {
            k.icon = Some(icon.clone());
        } else if let Some(g) = &self.glyph {
            k.icon = None;
            k.glyph = Some(g.clone());
        }
        if let Some(l) = &self.label {
            k.label = l.clone();
            k.show_label = true;
        }
        let resolve = |c: Colour| match c {
            Colour::Hex(rgb) => rgb,
            Colour::Theme(role) => theme(role),
        };
        let bg = self.background.map(resolve);
        if let Some(bg) = bg {
            k.background = Some(bg.hex());
        }
        match (self.label_color.map(resolve), bg) {
            (Some(c), _) => k.label_color = Some(c.hex()),
            // The key's label colour (or the accent, for a glyph) was picked for its own
            // background, and may vanish on this one.
            (None, Some(bg)) => k.label_color = Some(readable_on(bg, theme(Role::Background)).hex()),
            (None, None) => {}
        }
        k
    }
}

impl Colour {
    fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        ROLES.iter().find(|(w, _)| *w == s).map(|(_, r)| Colour::Theme(*r)).or_else(|| Rgb::parse(s).map(Colour::Hex))
    }
}

/// A label colour that reads on `bg`: the theme's background colour if it's far enough from it
/// in brightness, else near-black or near-white.
pub fn readable_on(bg: Rgb, theme_bg: Rgb) -> Rgb {
    if (theme_bg.luminance() - bg.luminance()).abs() >= READABLE {
        theme_bg
    } else if bg.luminance() > 0.5 {
        Rgb(16, 16, 16)
    } else {
        Rgb(245, 245, 245)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;

    fn key(extra: &str) -> KeyConfig {
        let src = format!("[[key]]\nindex = 10\nglyph = \"f075f\"\nlabel_color = \"#ffffff\"\n{extra}\n");
        Config::parse(&src).unwrap().keys.get(10).unwrap().clone()
    }

    const MUTE: &str = "[key.states.on]\nglyph = \"f075f\"\nbackground = \"error\"\n\
                        [key.states.off]\nglyph = \"f057e\"\n";

    const RED: Rgb = Rgb(0xf7, 0x76, 0x8e);
    const THEME_BG: Rgb = Rgb(0x1a, 0x1b, 0x26);

    fn table(src: &str) -> toml::Value {
        toml::Value::Table(src.parse::<toml::Table>().unwrap())
    }

    fn theme(role: Role) -> Rgb {
        match role {
            Role::Error => RED,
            Role::Background => THEME_BG,
            Role::Accent => Rgb(0x7a, 0xa2, 0xf7),
            Role::Warning => Rgb(0xe0, 0xaf, 0x68),
            Role::Foreground => Rgb(0xc0, 0xca, 0xf5),
            Role::Muted => Rgb(0x41, 0x48, 0x68),
        }
    }

    #[test]
    fn a_key_without_states_has_none() {
        let s = States::of(&key("")).unwrap();
        assert!(s.is_empty());
        assert_eq!(s.get(Some("on")), None);
    }

    #[test]
    fn each_state_table_is_read_by_name() {
        let s = States::of(&key(MUTE)).unwrap();
        let on = s.get(Some("on")).unwrap();
        assert_eq!(on.glyph.as_deref(), Some("f075f"));
        assert_eq!(on.background, Some(Colour::Theme(Role::Error)));
        assert_eq!(s.get(Some("off")).unwrap().glyph.as_deref(), Some("f057e"));
        assert_eq!(s.get(Some("unknown")), None, "a state without a table");
        assert_eq!(s.get(None), None, "no state at all");
    }

    #[test]
    fn a_state_overlays_only_what_it_sets() {
        let k = key("label = \"Vol\"\nbackground = \"#202020\"");
        let s = States::of(&key("[key.states.off]\nglyph = \"f057e\"")).unwrap();
        let drawn = s.get(Some("off")).unwrap().applied(&k, theme);
        assert_eq!(drawn.glyph.as_deref(), Some("f057e"));
        assert_eq!(drawn.label, "Vol");
        assert_eq!(drawn.background.as_deref(), Some("#202020"));
        assert_eq!(drawn.label_color.as_deref(), Some("#ffffff"));
        assert_eq!(drawn.action, k.action);
    }

    #[test]
    fn a_state_icon_wins_over_its_glyph_and_a_glyph_replaces_the_keys_icon() {
        let mut k = key("");
        k.icon = Some("icons/speaker.png".into());
        let s = States::parse(&table("[a]\nglyph = \"f057e\"\n[b]\nglyph = \"f057e\"\nicon = \"icons/muted.png\"\n"))
            .unwrap();
        let a = s.get(Some("a")).unwrap().applied(&k, theme);
        assert_eq!((a.icon, a.glyph.as_deref()), (None, Some("f057e")));
        let b = s.get(Some("b")).unwrap().applied(&k, theme);
        assert_eq!(b.icon.as_deref(), Some("icons/muted.png"));
    }

    #[test]
    fn a_state_label_is_shown_even_if_the_key_hides_its_own() {
        let mut k = key("");
        k.show_label = false;
        let s = States::parse(&table("[on]\nlabel = \"Muted\"")).unwrap();
        let drawn = s.get(Some("on")).unwrap().applied(&k, theme);
        assert_eq!((drawn.label.as_str(), drawn.show_label), ("Muted", true));
    }

    #[test]
    fn state_colours_can_name_the_theme_or_be_hex() {
        let s = States::parse(&table(
            "[a]\nbackground = \"error\"\nlabel_color = \"background\"\n\
             [b]\nbackground = \"#123456\"\nlabel_color = \"#abcdef\"\n[c]\nbackground = \" accent \"",
        ))
        .unwrap();
        let a = s.get(Some("a")).unwrap().applied(&key(""), theme);
        assert_eq!((a.background.as_deref(), a.label_color.as_deref()), (Some("#f7768e"), Some("#1a1b26")));
        let b = s.get(Some("b")).unwrap().applied(&key(""), theme);
        assert_eq!((b.background.as_deref(), b.label_color.as_deref()), (Some("#123456"), Some("#abcdef")));
        let c = s.get(Some("c")).unwrap().applied(&key(""), theme);
        assert_eq!(c.background.as_deref(), Some("#7aa2f7"));
    }

    #[test]
    fn a_coloured_state_without_a_label_colour_gets_one_that_reads() {
        // The key's own #ffffff would vanish on a light background.
        let s = States::parse(&table("[on]\nbackground = \"#f0f0f0\"")).unwrap();
        let drawn = s.get(Some("on")).unwrap().applied(&key(""), theme);
        assert_eq!(drawn.label_color.as_deref(), Some("#1a1b26"), "the theme's dark background reads on it");
        // A mid-grey background is too close to both the theme's background and white.
        let grey = Rgb(0x30, 0x30, 0x40);
        assert_eq!(readable_on(grey, THEME_BG), Rgb(245, 245, 245));
        assert_eq!(readable_on(Rgb(0xc0, 0xc0, 0xc0), Rgb(0xb0, 0xb0, 0xb0)), Rgb(16, 16, 16));
    }

    #[test]
    fn a_malformed_state_table_is_an_error_that_names_the_setting() {
        for (bad, says) in [
            ("states = \"on\"", "`states`"),
            ("[key.states]\non = 1", "`states.on`"),
            ("[key.states.on]\nglyph = 5", "`states.on.glyph`"),
            ("[key.states.on]\nglyph = \" \"", "`states.on.glyph`"),
            ("[key.states.on]\nbackground = \"reddish\"", "`states.on.background`"),
            ("[key.states.on]\nlabel_color = \"#12\"", "`states.on.label_color`"),
        ] {
            let e = States::of(&key(bad)).unwrap_err().to_string();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    #[test]
    fn settings_a_state_does_not_know_are_ignored() {
        let s = States::of(&key("[key.states.on]\nglyph = \"f075f\"\nblink = true")).unwrap();
        assert_eq!(s.get(Some("on")).unwrap().glyph.as_deref(), Some("f075f"));
    }
}
