//! The configurator's form for live keys, and the key's TOML it reads and writes: the
//! `[key.source]` table and the `[key.states.NAME]` tables.
//!
//! Fork feature; see `docs/design/live-editor.md`. Pure: every change is made to a copy of the
//! key, checked with the daemon's own parser ([`LiveSource::of`]), and only then written, so
//! an invalid value never reaches the config. The form only touches the setting it changes;
//! everything else, including settings from a newer omadeck, is kept as it was.

use anyhow::{Result, anyhow, bail};
/// The TOML types the form reads and writes, for callers without a `toml` dependency.
pub use toml::{Table, Value};

use super::LiveSource;
use crate::config::{Config, KeyConfig};

/// The source types the form offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Cpu,
    Ram,
    Gpu,
    Clock,
    Command,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Cpu, Kind::Ram, Kind::Gpu, Kind::Clock, Kind::Command];

    /// The `type` it's written as.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Cpu => "cpu",
            Kind::Ram => "ram",
            Kind::Gpu => "gpu",
            Kind::Clock => "clock",
            Kind::Command => "command",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Kind::Cpu => "CPU usage",
            Kind::Ram => "Memory",
            Kind::Gpu => "NVIDIA GPU",
            Kind::Clock => "Clock",
            Kind::Command => "Command",
        }
    }

    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.word() == word)
    }

    /// The options that belong to this type (besides `type`), in the order they're written.
    pub fn fields(self) -> &'static [Field] {
        match self {
            Kind::Cpu => &[Field::IntervalMs],
            Kind::Ram => &[Field::Show, Field::IntervalMs],
            Kind::Gpu => &[Field::Show, Field::Gpu, Field::IntervalMs],
            Kind::Clock => &[Field::Format],
            Kind::Command => &[Field::Command, Field::IntervalMs],
        }
    }

    /// `interval_ms` when the source doesn't say (`None`: no schedule, or a command that keeps
    /// running).
    pub fn default_interval_ms(self) -> Option<i64> {
        match self {
            Kind::Cpu => Some(super::CPU_INTERVAL_MS),
            Kind::Ram => Some(super::RAM_INTERVAL_MS),
            Kind::Gpu => Some(super::GPU_INTERVAL_MS),
            Kind::Clock | Kind::Command => None,
        }
    }

    /// The `show` words this type takes, the default first (empty if it has no `show`).
    pub fn show_words(self) -> Vec<&'static str> {
        match self {
            Kind::Ram => super::RAM_SHOW.iter().map(|(w, _)| *w).collect(),
            Kind::Gpu => super::GPU_SHOW.iter().map(|(w, _)| *w).collect(),
            _ => Vec::new(),
        }
    }
}

/// What a command source starts with when it's chosen in the form: a source needs a command
/// to be valid, and this one shows how the line protocol works.
pub const STARTER_COMMAND: &str = "date +%H:%M";
/// `interval_ms` the form suggests for a command run on a schedule. The daemon has no default:
/// without `interval_ms` a command keeps running.
pub const COMMAND_INTERVAL_MS: i64 = 60_000;

/// One setting in `[key.source]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Type,
    Command,
    Format,
    Show,
    Gpu,
    IntervalMs,
    Display,
    Caption,
    Warn,
    Crit,
    TintValue,
    MaxFps,
}

impl Field {
    /// The natural order of a source table: `type`, the type's options, then the look.
    pub const ORDER: [Field; 12] = [
        Field::Type,
        Field::Command,
        Field::Format,
        Field::Show,
        Field::Gpu,
        Field::IntervalMs,
        Field::Display,
        Field::Caption,
        Field::Warn,
        Field::Crit,
        Field::TintValue,
        Field::MaxFps,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Field::Type => "type",
            Field::Command => "command",
            Field::Format => "format",
            Field::Show => "show",
            Field::Gpu => "gpu",
            Field::IntervalMs => "interval_ms",
            Field::Display => "display",
            Field::Caption => "caption",
            Field::Warn => "warn",
            Field::Crit => "crit",
            Field::TintValue => "tint_value",
            Field::MaxFps => "max_fps",
        }
    }

    /// Only changes how the key is drawn: changing it never restarts the source.
    pub fn is_look(self) -> bool {
        matches!(self, Field::Display | Field::Caption | Field::Warn | Field::Crit | Field::TintValue | Field::MaxFps)
    }
}

/// One setting in a `[key.states.NAME]` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateField {
    Glyph,
    Icon,
    Label,
    Background,
    LabelColor,
}

impl StateField {
    pub const ORDER: [StateField; 5] =
        [StateField::Glyph, StateField::Icon, StateField::Label, StateField::Background, StateField::LabelColor];

    pub fn name(self) -> &'static str {
        match self {
            StateField::Glyph => "glyph",
            StateField::Icon => "icon",
            StateField::Label => "label",
            StateField::Background => "background",
            StateField::LabelColor => "label_color",
        }
    }
}

/// What a key's live settings are, as the form shows them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Current {
    /// Not a live key.
    None,
    Kind(Kind),
    /// A `type` this version doesn't offer (a newer omadeck's), or none at all: kept as is.
    Other(String),
}

pub fn current(key: &KeyConfig) -> Current {
    let Some(t) = source(key) else { return Current::None };
    match t.get("type").and_then(Value::as_str) {
        Some(w) => Kind::from_word(w).map_or_else(|| Current::Other(w.to_string()), Current::Kind),
        None => Current::Other(String::new()),
    }
}

/// The key's `[key.source]` table, if it has one.
pub fn source(key: &KeyConfig) -> Option<&Table> {
    key.extra.get("source").and_then(Value::as_table)
}

/// A setting as written in the key's source table (not its default).
pub fn get(key: &KeyConfig, field: Field) -> Option<&Value> {
    source(key)?.get(field.name())
}

/// Why the key's live settings can't be used, if they can't (the deck draws it as configured).
pub fn problem(key: &KeyConfig) -> Option<String> {
    LiveSource::of(key).and_then(Result::err).map(|e| format!("{e:#}"))
}

/// The live settings taken off a key, to put back with Undo.
#[derive(Debug, Clone, PartialEq)]
pub struct Removed {
    source: Option<Value>,
    states: Option<Value>,
}

impl Removed {
    pub fn is_empty(&self) -> bool {
        self.source.is_none() && self.states.is_none()
    }

    /// Put the settings back on `key`.
    pub fn restore(self, key: &mut KeyConfig) {
        if let Some(s) = self.source {
            key.extra.insert("source".into(), s);
        }
        if let Some(s) = self.states {
            key.extra.insert("states".into(), s);
        }
        tidy_key(key);
    }
}

/// Make `key` not live: take away its source and states.
pub fn remove(key: &mut KeyConfig) -> Removed {
    Removed { source: key.extra.remove("source"), states: key.extra.remove("states") }
}

/// Make the key's source a `kind`. Look settings (and settings this version doesn't know) are
/// kept; the old type's options are dropped, except `interval_ms` if the new type has one.
pub fn set_kind(key: &mut KeyConfig, kind: Kind) -> Result<()> {
    let mut next = key.clone();
    let old = source(key).cloned().unwrap_or_default();
    let mut t = Table::new();
    t.insert("type".into(), Value::String(kind.word().into()));
    let any_feed = |name: &str| Kind::ALL.iter().any(|k| k.fields().iter().any(|f| f.name() == name));
    for (name, v) in &old {
        let keep = match Field::ORDER.iter().find(|f| f.name() == name) {
            Some(Field::Type) => false,
            Some(f) if f.is_look() => true,
            Some(Field::IntervalMs) => kind.fields().contains(&Field::IntervalMs),
            Some(_) => false,
            None => !any_feed(name),
        };
        if keep {
            t.insert(name.clone(), v.clone());
        }
    }
    if kind == Kind::Command {
        t.insert("command".into(), Value::String(STARTER_COMMAND.into()));
        if !t.contains_key("interval_ms") {
            t.insert("interval_ms".into(), Value::Integer(COMMAND_INTERVAL_MS));
        }
    }
    tidy(&mut t);
    next.extra.insert("source".into(), Value::Table(t));
    commit(key, next)
}

/// Set (or, with `None`, remove) one setting of the key's source. Not `type`: use
/// [`set_kind`]. Fails, changing nothing, if the result isn't a valid source.
pub fn set(key: &mut KeyConfig, field: Field, value: Option<Value>) -> Result<()> {
    if field == Field::Type {
        bail!("the source type is set with set_kind");
    }
    let mut next = key.clone();
    let Some(t) = next.extra.get_mut("source").and_then(Value::as_table_mut) else {
        bail!("this key has no live source");
    };
    match value {
        Some(v) => {
            t.insert(field.name().into(), v);
        }
        None => {
            t.remove(field.name());
        }
    }
    tidy(t);
    commit(key, next)
}

/// A number for `max_fps`: whole numbers are written as integers (`4`, not `4.0`).
pub fn number(x: f64) -> Value {
    if x.fract() == 0.0 && x.abs() < 1e9 { Value::Integer(x as i64) } else { Value::Float(x) }
}

/// A `warn`/`crit` value from a whole percentage (or °C, for a GPU temperature): `80` → `0.8`.
pub fn fraction(percent: f64) -> Value {
    Value::Float(percent.round() / 100.0)
}

// --- states ----------------------------------------------------------------------------------

fn states(key: &KeyConfig) -> Option<&Table> {
    key.extra.get("states").and_then(Value::as_table)
}

/// The key's state names, in the order they're written.
pub fn state_names(key: &KeyConfig) -> Vec<String> {
    states(key).map(|t| t.keys().cloned().collect()).unwrap_or_default()
}

/// A setting of state `name`, as written.
pub fn state_get<'a>(key: &'a KeyConfig, name: &str, field: StateField) -> Option<&'a str> {
    states(key)?.get(name)?.as_table()?.get(field.name())?.as_str()
}

/// Add a state, named `on`, `off` or `state N` (the first that's free). Returns its name.
pub fn add_state(key: &mut KeyConfig) -> Result<String> {
    let names = state_names(key);
    let name = ["on".to_string(), "off".to_string()]
        .into_iter()
        .chain((names.len() + 1..).map(|n| format!("state {n}")))
        .find(|n| !names.contains(n))
        .expect("an unused name");
    insert_state(key, &name, usize::MAX, Value::Table(Table::new()))?;
    Ok(name)
}

/// Put state `name` back at `pos` (Undo of [`remove_state`]).
pub fn insert_state(key: &mut KeyConfig, name: &str, pos: usize, face: Value) -> Result<()> {
    let mut next = key.clone();
    let all = next.extra.entry("states").or_insert_with(|| Value::Table(Table::new()));
    let Some(all) = all.as_table_mut() else { bail!("`states` isn't a table") };
    if all.contains_key(name) {
        bail!("there's already a state named “{name}”");
    }
    place(all, name.to_string(), face, pos);
    tidy_key(&mut next);
    commit(key, next)
}

/// Take state `name` off the key: where it was and what it was, for Undo. The `states` table
/// goes too when it's left empty.
pub fn remove_state(key: &mut KeyConfig, name: &str) -> Option<(usize, Value)> {
    let all = key.extra.get_mut("states")?.as_table_mut()?;
    let pos = all.keys().position(|n| n == name)?;
    let face = all.remove(name)?;
    if all.is_empty() {
        key.extra.remove("states");
    }
    Some((pos, face))
}

/// Rename a state, keeping its place and face.
pub fn rename_state(key: &mut KeyConfig, old: &str, new: &str) -> Result<()> {
    let new = new.trim();
    if new.is_empty() {
        bail!("a state needs a name");
    }
    if new == old {
        return Ok(());
    }
    if state_names(key).iter().any(|n| n == new) {
        bail!("there's already a state named “{new}”");
    }
    let mut next = key.clone();
    let all = next.extra.get_mut("states").and_then(Value::as_table_mut).ok_or_else(|| anyhow!("no states"))?;
    let pos = all.keys().position(|n| n == old).ok_or_else(|| anyhow!("no state named “{old}”"))?;
    let face = all.remove(old).expect("it was just found");
    place(all, new.to_string(), face, pos);
    commit(key, next)
}

/// Set (or, with `None` or blank text, remove) one setting of state `name`.
pub fn set_state(key: &mut KeyConfig, name: &str, field: StateField, value: Option<&str>) -> Result<()> {
    let mut next = key.clone();
    let face = next
        .extra
        .get_mut("states")
        .and_then(Value::as_table_mut)
        .and_then(|t| t.get_mut(name))
        .and_then(Value::as_table_mut)
        .ok_or_else(|| anyhow!("no state named “{name}”"))?;
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => {
            face.insert(field.name().into(), Value::String(v.to_string()));
        }
        None => {
            face.remove(field.name());
        }
    }
    tidy_state(face);
    commit(key, next)
}

// --- order and checking ----------------------------------------------------------------------

/// Put a source table in natural order: [`Field::ORDER`], then anything else as it was.
pub fn tidy(t: &mut Table) {
    reorder(t, |name| Field::ORDER.iter().position(|f| f.name() == name).unwrap_or(Field::ORDER.len()));
}

fn tidy_state(t: &mut Table) {
    reorder(t, |name| StateField::ORDER.iter().position(|f| f.name() == name).unwrap_or(StateField::ORDER.len()));
}

/// Sort `t` by `rank`, keeping the order of settings with the same rank.
fn reorder(t: &mut Table, rank: impl Fn(&str) -> usize) {
    let mut all: Vec<(String, Value)> = std::mem::take(t).into_iter().collect();
    all.sort_by_key(|(name, _)| rank(name));
    t.extend(all);
}

/// Insert `name` at position `pos` (or last).
fn place(t: &mut Table, name: String, v: Value, pos: usize) {
    let mut all: Vec<(String, Value)> = std::mem::take(t).into_iter().collect();
    all.insert(pos.min(all.len()), (name, v));
    t.extend(all);
}

/// Natural order for a key's live tables: its source's settings and each state's. States keep
/// their own order.
pub fn tidy_key(key: &mut KeyConfig) {
    if let Some(t) = key.extra.get_mut("source").and_then(Value::as_table_mut) {
        tidy(t);
    }
    if let Some(all) = key.extra.get_mut("states").and_then(Value::as_table_mut) {
        for face in all.iter_mut().filter_map(|(_, v)| v.as_table_mut()) {
            tidy_state(face);
        }
    }
    // `source` before `states`, the rest of the key's extra settings as they were.
    let rank = |name: &str| match name {
        "source" => 1,
        "states" => 2,
        _ => 0,
    };
    reorder(&mut key.extra, rank);
}

/// [`tidy_key`] for every key of every page: called when the config is saved.
pub fn tidy_config(cfg: &mut Config) {
    for key in cfg.keys.0.iter_mut() {
        tidy_key(key);
    }
    for page in &mut cfg.pages {
        for key in page.keys.0.iter_mut() {
            tidy_key(key);
        }
    }
}

/// Write `next` over `key` if its live settings are valid, or no worse than they were.
fn commit(key: &mut KeyConfig, next: KeyConfig) -> Result<()> {
    if let Some(Err(e)) = LiveSource::of(&next) {
        let before = LiveSource::of(key).and_then(Result::err).map(|b| b.to_string());
        if before.as_deref() != Some(e.to_string().as_str()) {
            return Err(e);
        }
    }
    *key = next;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::{Display, LiveSource, SourceKind};

    fn key(src: &str) -> KeyConfig {
        let cfg = Config::parse(&format!("[[key]]\nindex = 3\nlabel = \"K\"\n{src}")).unwrap();
        cfg.keys.get(3).unwrap().clone()
    }

    fn live(k: &KeyConfig) -> LiveSource {
        LiveSource::of(k).expect("live").expect("valid")
    }

    /// The key's source table as TOML text.
    fn text(k: &KeyConfig) -> String {
        toml::to_string(source(k).unwrap()).unwrap()
    }

    #[test]
    fn each_type_offers_only_its_own_options_with_the_daemons_defaults() {
        assert_eq!(Kind::Cpu.fields(), &[Field::IntervalMs]);
        assert_eq!(Kind::Clock.fields(), &[Field::Format]);
        assert_eq!(Kind::Gpu.show_words(), ["util", "mem", "temp"]);
        assert_eq!(Kind::Ram.show_words(), ["percent", "used"]);
        assert!(Kind::Cpu.show_words().is_empty());
        for kind in Kind::ALL {
            let mut k = KeyConfig::new(0);
            set_kind(&mut k, kind).unwrap();
            let parsed = live(&k);
            let want = kind.default_interval_ms().map(|ms| std::time::Duration::from_millis(ms as u64));
            match kind {
                Kind::Command => assert_eq!(parsed.interval().map(|d| d.as_millis() as i64), Some(COMMAND_INTERVAL_MS)),
                _ => assert_eq!(parsed.interval(), want, "{kind:?}"),
            }
        }
    }

    #[test]
    fn choosing_a_type_writes_only_the_type() {
        let mut k = KeyConfig::new(0);
        set_kind(&mut k, Kind::Cpu).unwrap();
        assert_eq!(text(&k), "type = \"cpu\"\n");
        assert_eq!(current(&k), Current::Kind(Kind::Cpu));
    }

    #[test]
    fn a_command_source_starts_valid() {
        let mut k = KeyConfig::new(0);
        set_kind(&mut k, Kind::Command).unwrap();
        assert_eq!(
            live(&k).kind,
            SourceKind::Command {
                command: STARTER_COMMAND.into(),
                interval: Some(std::time::Duration::from_millis(COMMAND_INTERVAL_MS as u64))
            }
        );
    }

    #[test]
    fn changing_the_type_keeps_the_look_and_drops_the_old_types_options() {
        let mut k =
            key("[key.source]\ntype = \"gpu\"\nshow = \"temp\"\ngpu = 1\ninterval_ms = 500\ndisplay = \"gauge\"\n\
             caption = \"T\"\nwarn = 0.8\nfuture = \"kept\"\n");
        set_kind(&mut k, Kind::Ram).unwrap();
        assert_eq!(
            text(&k),
            "type = \"ram\"\ninterval_ms = 500\ndisplay = \"gauge\"\ncaption = \"T\"\nwarn = 0.8\nfuture = \"kept\"\n"
        );
        set_kind(&mut k, Kind::Clock).unwrap();
        assert_eq!(text(&k), "type = \"clock\"\ndisplay = \"gauge\"\ncaption = \"T\"\nwarn = 0.8\nfuture = \"kept\"\n");
    }

    #[test]
    fn a_setting_is_written_in_its_natural_place_and_nothing_else_is_added() {
        let mut k = key("[key.source]\ncaption = \"CPU\"\ndisplay = \"spark\"\ntype = \"cpu\"\n");
        set(&mut k, Field::MaxFps, Some(number(8.0))).unwrap();
        set(&mut k, Field::IntervalMs, Some(Value::Integer(500))).unwrap();
        assert_eq!(
            text(&k),
            "type = \"cpu\"\ninterval_ms = 500\ndisplay = \"spark\"\ncaption = \"CPU\"\nmax_fps = 8\n"
        );
        set(&mut k, Field::Caption, None).unwrap();
        assert!(!text(&k).contains("caption"));
    }

    #[test]
    fn an_invalid_value_is_refused_and_nothing_is_written() {
        let mut k = key("[key.source]\ntype = \"clock\"\nwarn = 0.8\n");
        let before = k.clone();
        for (field, v, says) in [
            (Field::Format, Value::String("%Z".into()), "%Z"),
            (Field::Format, Value::String("".into()), "blank"),
            (Field::Crit, fraction(70.0), "at least `warn`"),
            (Field::Display, Value::String("pie".into()), "`display`"),
        ] {
            let e = set(&mut k, field, Some(v)).unwrap_err().to_string();
            assert!(e.contains(says), "{field:?}: {e}");
            assert_eq!(k, before, "{field:?} was written");
        }
        let mut cpu = key("[key.source]\ntype = \"cpu\"\n");
        assert!(
            set(&mut cpu, Field::IntervalMs, Some(Value::Integer(5))).unwrap_err().to_string().contains("interval_ms")
        );
        let mut c = key("[key.source]\ntype = \"command\"\ncommand = \"x\"\n");
        assert!(set(&mut c, Field::Command, Some(Value::String("  ".into()))).is_err());
        assert!(set(&mut c, Field::Command, None).is_err());
    }

    #[test]
    fn a_key_that_was_already_broken_can_still_be_edited_without_making_it_worse() {
        let mut k = key("[key.source]\ntype = \"cpu\"\nwarn = 0.9\ncrit = 0.8\n");
        assert!(problem(&k).unwrap().contains("at least `warn`"));
        set(&mut k, Field::Caption, Some(Value::String("CPU".into()))).unwrap();
        set(&mut k, Field::Crit, Some(fraction(95.0))).unwrap();
        assert_eq!(problem(&k), None);
        assert!(set(&mut k, Field::Display, Some(Value::String("pie".into()))).is_err());
    }

    #[test]
    fn editing_any_look_setting_keeps_the_same_feed() {
        let base = key("[key.source]\ntype = \"gpu\"\nshow = \"temp\"\n\n[key.states.on]\nglyph = \"f0594\"\n");
        let edits: [(Field, Value); 6] = [
            (Field::Display, Value::String("gauge".into())),
            (Field::Caption, Value::String("GPU".into())),
            (Field::Warn, fraction(80.0)),
            (Field::Crit, fraction(92.0)),
            (Field::TintValue, Value::Boolean(true)),
            (Field::MaxFps, number(2.5)),
        ];
        for (field, v) in edits {
            assert!(field.is_look());
            let mut k = base.clone();
            set(&mut k, field, Some(v)).unwrap();
            assert!(live(&k).same_feed(&live(&base)), "{field:?}");
        }
        let mut k = base.clone();
        set_state(&mut k, "on", StateField::Background, Some("warning")).unwrap();
        add_state(&mut k).unwrap();
        assert!(live(&k).same_feed(&live(&base)), "states");
        let mut k = base.clone();
        set(&mut k, Field::Gpu, Some(Value::Integer(1))).unwrap();
        assert!(!live(&k).same_feed(&live(&base)), "the GPU index is the feed");
    }

    #[test]
    fn none_removes_the_live_settings_and_undo_puts_them_back() {
        let src = "[key.source]\ntype = \"command\"\ncommand = \"live/mute-watch.sh\"\n\n[key.states.on]\n\
                   glyph = \"f075f\"\nbackground = \"error\"\n\n[key.states.off]\nglyph = \"f057e\"\n";
        let mut k = key(src);
        let before = k.clone();
        let removed = remove(&mut k);
        assert!(!removed.is_empty());
        assert!(k.extra.is_empty() && current(&k) == Current::None);
        removed.restore(&mut k);
        assert_eq!(k, before);
        assert_eq!(state_names(&k), ["on", "off"], "the states keep their order");
    }

    #[test]
    fn a_newer_omadecks_source_type_is_shown_and_kept() {
        let k = key("[key.source]\ntype = \"weather\"\ncity = \"Austin\"\n");
        assert_eq!(current(&k), Current::Other("weather".into()));
        let mut k2 = k.clone();
        set(&mut k2, Field::Caption, Some(Value::String("W".into()))).unwrap();
        assert_eq!(text(&k2), "type = \"weather\"\ncaption = \"W\"\ncity = \"Austin\"\n");
    }

    #[test]
    fn states_are_added_named_renamed_and_removed_in_place() {
        let mut k = key("[key.source]\ntype = \"command\"\ncommand = \"x\"\n");
        assert_eq!(add_state(&mut k).unwrap(), "on");
        assert_eq!(add_state(&mut k).unwrap(), "off");
        assert_eq!(add_state(&mut k).unwrap(), "state 3");
        set_state(&mut k, "off", StateField::Glyph, Some("f057e")).unwrap();
        rename_state(&mut k, "off", "unmuted").unwrap();
        assert_eq!(state_names(&k), ["on", "unmuted", "state 3"]);
        assert_eq!(state_get(&k, "unmuted", StateField::Glyph), Some("f057e"));
        assert!(rename_state(&mut k, "on", "unmuted").unwrap_err().to_string().contains("already"));
        assert!(rename_state(&mut k, "on", " ").is_err());
        let (pos, face) = remove_state(&mut k, "unmuted").unwrap();
        assert_eq!(state_names(&k), ["on", "state 3"]);
        insert_state(&mut k, "unmuted", pos, face).unwrap();
        assert_eq!(state_names(&k), ["on", "unmuted", "state 3"]);
        for n in state_names(&k) {
            remove_state(&mut k, &n);
        }
        assert!(!k.extra.contains_key("states"), "no empty [key.states] left behind");
    }

    #[test]
    fn a_state_colour_is_a_theme_name_or_hex_and_anything_else_is_refused() {
        let mut k = key("[key.source]\ntype = \"command\"\ncommand = \"x\"\n\n[key.states.on]\nglyph = \"f075f\"\n");
        set_state(&mut k, "on", StateField::Background, Some("error")).unwrap();
        set_state(&mut k, "on", StateField::LabelColor, Some("#ffffff")).unwrap();
        let e = set_state(&mut k, "on", StateField::Background, Some("reddish")).unwrap_err();
        assert!(e.to_string().contains("states.on.background"), "{e}");
        assert_eq!(state_get(&k, "on", StateField::Background), Some("error"));
        set_state(&mut k, "on", StateField::LabelColor, None).unwrap();
        assert_eq!(state_get(&k, "on", StateField::LabelColor), None);
        assert_eq!(
            live(&k).states.get(Some("on")).unwrap().background,
            Some(crate::live::state::Colour::Theme(crate::live::state::Role::Error))
        );
    }

    #[test]
    fn settings_a_state_does_not_know_are_kept() {
        let mut k = key("[key.source]\ntype = \"cpu\"\n\n[key.states.on]\nsound = \"ding\"\nglyph = \"a\"\n");
        set_state(&mut k, "on", StateField::Label, Some("On")).unwrap();
        let face = toml::to_string(states(&k).unwrap()).unwrap();
        assert_eq!(face, "[on]\nglyph = \"a\"\nlabel = \"On\"\nsound = \"ding\"\n");
    }

    #[test]
    fn saving_writes_live_tables_in_natural_order_and_they_read_back_the_same() {
        let src = "[[key]]\nindex = 1\nlabel = \"GPU temp\"\n\n[key.action]\ntype = \"none\"\n\n[key.source]\n\
                   caption = \"GPU temp\"\ncrit = 0.92\ndisplay = \"gauge\"\nshow = \"temp\"\ntype = \"gpu\"\n\
                   warn = 0.8\n\n[key.states.on]\nbackground = \"error\"\nglyph = \"x\"\n";
        let cfg = Config::parse(src).unwrap();
        let path = std::env::temp_dir().join(format!("omadeck-test-{}-form-order.toml", std::process::id()));
        let saved = cfg.save_to(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(
            saved.contains(
                "[key.source]\ntype = \"gpu\"\nshow = \"temp\"\ndisplay = \"gauge\"\ncaption = \"GPU temp\"\n\
                 warn = 0.8\ncrit = 0.92\n\n[key.states.on]\nglyph = \"x\"\nbackground = \"error\"\n"
            ),
            "{saved}"
        );
        assert_eq!(Config::parse(&saved).unwrap(), cfg, "the same settings, only reordered");
        let k = Config::parse(&saved).unwrap().keys.get(1).unwrap().clone();
        assert_eq!(live(&k).look.display, Display::Gauge);
    }
}
