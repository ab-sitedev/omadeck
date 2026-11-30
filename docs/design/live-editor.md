# Live editor

**Status:** fork feature (ab-sitedev/omadeck), not in upstream · builds on
[live keys](live-keys.md), [key art](key-art.md) and [state keys](state-keys.md) · **Done:**
the Live section, presets, live previews · **Next:** —

## Why

Live keys, display styles and state keys are all set in `[key.source]` and `[key.states.NAME]`
tables written by hand. Getting one right means knowing the option names, which values each
takes, which options belong to which source, and that `warn` is a fraction while the key shows
°C. The configurator showed none of it: a live key looked like its configured face, and the
only way to change one was a text editor. This puts live keys in the app: a form for every
setting, presets for the keys people actually use, and previews that show what the deck shows.

## What it looks like

In the key editor, under Appearance:

- **Live** (group). Header: **Add live key…**, a menu of presets. Rows:
  - **Source**: None, CPU usage, Memory, NVIDIA GPU, Clock, Command. A source type from a newer
    omadeck is listed too, with a note that it's kept as is (like an unknown action).
  - The type's own options, and only those: *Sample every (ms)* (`interval_ms`) for cpu, ram
    and gpu; *Show* for ram (percent / amount used) and gpu (utilisation / VRAM / temperature);
    *GPU* (index) for gpu; *Format* for clock; *Command* and *Run again on a schedule* (with
    *Every (ms)*) for command.
- **Live look** (group, when there's a source): *Display* (number / bar / spark / gauge),
  *Caption*, *Warning colour from* and *Error colour from* (each with a switch; in °C for a GPU
  temperature, % otherwise), *Colour the value too* (`tint_value`), *Repaints per second*
  (`max_fps`).
- **State “NAME”** (a group per state, when there's a source). Header: remove. Rows: *Name*,
  *Symbol* (glyph), *Icon*, *Label*, *Background* and *Label colour* chosen from **Key's own**
  and the theme's colour names (*Accent*, *Foreground*, *Background*, *Muted*, *Warning*,
  *Error*). A `#rrggbb` written by hand is listed as *Custom (#rrggbb)* and kept. An **Add
  state** button below adds `on`, then `off`, then `state 3`, ….
- If the key's live settings don't parse (a hand-edited mistake), the Live group says why at
  the top; the deck draws the key as configured until it's fixed.

Defaults, limits and choices all come from omadeck-core (`live::form`), which takes them from
the parser the daemon uses: interval at least `MIN_INTERVAL_MS`, `max_fps` within
`MAX_FPS_LIMITS`, the per-type default interval, the `show` and `display` words, the state
colour roles.

### Presets

**Add live key…** fills the key in one click. Each preset is the key as it is in the Home and
Stats pages of the config this was built against (2026-11-30), so a preset reproduces it
exactly:

| Preset | Key | Script copied |
|--------|-----|---------------|
| CPU sparkline | `label = "CPU"`, opens btop; `cpu`, `display = "spark"`, `caption = "CPU"` | |
| GPU util sparkline | `label = "GPU"`; `gpu`, `show = "util"`, `spark`, `caption = "GPU"` | |
| GPU temp gauge | `label = "GPU temp"`; `gpu`, `show = "temp"`, `gauge`, `caption = "GPU temp"`, `warn`/`crit` from `nvidia-smi` (below) | |
| RAM gauge | `label = "RAM"`; `ram`, `gauge`, `caption = "RAM"` | |
| Clock | `label = "Clock"`; `clock`, `format = "%H:%M"`, `caption = "Time"` | |
| Weather | `label = "Weather"`; `command = "WEATHER_UNITS=u live/weather.sh"`, every 15 min, `caption = "Weather"` | `weather.sh` |
| Mute toggle | glyph 󰝟, runs `live/mute-toggle.sh`; `live/mute-watch.sh`; `on`: `f075f` on `error`, `off`: `f057e` | `mute-toggle.sh`, `mute-watch.sh` |
| Night light toggle | glyph 󰖔, runs `omarchy toggle nightlight`; `live/nightlight-watch.sh`; `on`: `f0594` on `warning` | `nightlight-watch.sh` |

**GPU temperature thresholds.** The preset runs `nvidia-smi -q -d TEMPERATURE -i N` (off the
UI thread) and sets `warn` to the *GPU Target Temperature* rounded down to 5 °C, and `crit` to
1 °C under the lower of *GPU Max Operating Temp* and *GPU Slowdown Temp*: the rule used by hand
in [key art](key-art.md)'s manual checks, which gives `warn = 0.8`, `crit = 0.92` on an RTX
3060 Ti (target 83, max operating 93, slowdown 95). Without `nvidia-smi`, or without those
lines, it uses the same 0.8 / 0.92 and says so.

**Scripts.** The scripts live in the binary (`include_str!` of `examples/live/`). A preset that
needs one copies it to `~/.config/omadeck/live/` (mode 755) only if no file of that name is
there, so a script you changed is never overwritten. The toast says which it copied.

**On a key that isn't blank**, a preset replaces the key's face, source and states. It replaces
the action too, unless the preset's action is *Nothing* (then the key keeps its own). The toast
offers Undo, which puts the whole key back.

### Live previews

The deck grid in the app shows live keys as the deck does: the value, the graph, the gauge, the
state's face. Each preview is drawn by the same `KeyArt` the daemon uses, from the face (and
history) the daemon sends, with **the app's own config**, so a change to the look (display,
caption, thresholds, states) shows at once, before the daemon has even reloaded.

## Rules

1. **Each source type shows only its own options**, with the daemon's defaults and limits,
   read from omadeck-core.
2. **The form writes only what you set.** An option you don't touch isn't added at its default;
   one already in the file stays. Settings the form doesn't know (a newer omadeck's) are kept,
   in the source table and in each state.
3. **Invalid values are never written.** Every edit is checked by parsing the result with the
   daemon's parser; one that fails shows an inline error and leaves the config as it was. (An
   edit to a key that was already broken is allowed if it doesn't add a new error.)
4. **Free text applies on Enter or focus-out:** *Command*, *Format* and a state's *Name*. So
   typing a command doesn't restart it on every character. Everything else applies as you
   change it, like the rest of the editor.
5. **Changing only the look never restarts the source** (key-art rule 4): display, caption,
   thresholds, `tint_value`, `max_fps` and states are look; the type and its options are the
   feed. The form only ever rewrites the setting you changed.
6. **Source "None" removes the live settings** (`source` and `states`), with Undo. So does
   replacing a newer omadeck's source type.
7. **Presets reproduce the configured keys exactly** (the TOML parses to the same tables), and
   copy a script only if it's missing.
8. **A preview is pixel-identical to the deck** for the same face, history, size and theme:
   it's the same renderer, fed the same values.
9. **Faces are sent only to windows that ask, only for the page the deck shows and the window
   watches,** at most 4 per key per second (the latest face wins). A window that never asks
   (the Waybar `status --follow` client, `snapshot`) gets none.
10. **A window that falls behind is disconnected,** as upstream does for every event: faces
    share the 256-event queue, and the window reconnects and asks again.
11. **A face is only drawn for the source it came from.** The daemon sends its `[key.source]`
    table with the face; the app draws it only if that runs the same thing as the key's source
    in the app's config. Change the type or a feed option and the key shows its configured face
    until the daemon's new source reports.
12. **Saving writes source and state tables in a natural order**: `type`, the type's options,
    then the look (`display`, `caption`, `warn`, `crit`, `tint_value`, `max_fps`), then
    anything else in the order it was. Upstream reads them unchanged, and (sorting its tables)
    saves them alphabetically again.

## How

```
 app: show page P ──watch_faces{P}──▶ hub (window watches P) ──▶ deck loop: resend all faces
 source ─▶ Live::pump ─▶ deck Scheduler (max_fps)            ─▶ paint
                    └──▶ feed Scheduler (250 ms per key) ─▶ faces_due ─▶ hub.publish_faces(P)
                                                            key_face{page, index, face,
                                                              history, source} ─▶ windows on P
 app: KeyFace ─▶ Previews (if same feed as the app's key) ─▶ KeyArt::render ─▶ grid image
```

### omadeck-core

- `live/form.rs` (new): the form ↔ TOML mapping, pure. `Kind` (the types the form offers, with
  their options and default intervals), `Field` (one setting, its TOML name, whether it's
  look), `get`/`set`/`set_kind`, and states: `state_names`, `add_state`, `rename_state`,
  `remove_state`, `set_state`. Every change is applied to a copy, parsed with
  `LiveSource::of`, and only then written; the table is put in natural order (`tidy`).
- `live/preset.rs` (new): the presets as TOML, applied with `apply`; `install_scripts(dir)`;
  `TempLimits::parse(nvidia-smi output)` and `TempLimits::thresholds`.
- `live/feed.rs` (new): `KeyFace { page, index, face, history, source }`, the event payload, and
  `KeyFace::view(&LiveSource)` to draw it. `History::from_columns` rebuilds a graph from what
  was sent. `LiveFace` is now `Serialize` too.
- `live.rs`: the per-type default intervals, the `show`/`display` word lists and the state
  colour roles are public constants, used by the parser and the form alike.
- Hooks in upstream files: `ipc.rs` gains `Event::KeyFace` and `Command::WatchFaces` (older
  apps never ask, so never get faces; older daemons ignore the command); `config.rs`
  `save_to` calls `live::form::tidy_config`; the workspace `Cargo.toml` turns on toml's
  `preserve_order` (indexmap was already in the lock), without which a table can only be
  written sorted.

### omadeckd

- `live/feed.rs` (new): `Live` keeps a second `Scheduler`, offered every face with a 250 ms
  gap and the history's revision. `faces_due` turns due keys into `KeyFace`s; `resend_faces`
  forgets what was sent, for a window that just asked.
- `hub/faces.rs` (new): each window's watched page (set by its reader thread when it sends
  `watch_faces`), `wants_faces(page)` and `publish_faces(page, event)`.
- `hub.rs` hook: a `faces` field on `Client`, set from the reader thread.
- `main.rs` hook: `watch_faces` calls `live.resend_faces()`; each turn, after painting,
  `live::feed::publish(&hub, &mut live, &cfg)`.

### omadeck-gui

- `live_edit.rs` (new): the Live, Live look and State groups, built from `live::form`;
  `presets.rs` (new): the Add live key… menu, `nvidia-smi` off the UI thread, script copying.
- `live_preview.rs` (new): `Previews` (faces by key for the page shown, a `KeyArt`), drawing a
  key with its face when it has one and upstream's `Renderer` otherwise.
- Hooks in `app.rs`: a `previews` field; `refresh_key` draws through it; `handle` passes
  `KeyFace` to it, and clears it when the daemon or deck goes away; `watch_faces` on connect and
  page change; `send` and `toast_undo` are `pub(crate)`. In `editor.rs`: one call that adds the
  live groups.

## Departures from the brief

- **Faces are opt-in per window** (`watch_faces`), not broadcast on the event socket: the
  Waybar module follows the same socket and would otherwise wake up to 60 times a second.
- **The face carries its source table** so the app can tell a stale face from a live one
  (rule 11); the brief didn't mention it.
- **History is sent with every face of a key that has one,** whatever its display, so switching
  a key to `spark` in the app shows its graph at once.
- **A state's *Name* applies on Enter/focus-out** too, not only *Command* and *Format*.
- **The editor's default schedule for a command is 60 s** when *Run again on a schedule* is
  turned on. The daemon has no default (no `interval_ms` means long-running).
- **Natural order applies to every source and state table on save** (rule 12), not just the ones
  the form wrote. It needed two one-line hooks in upstream files (`Cargo.toml`, `config.rs`).
- **The weather preset keeps `WEATHER_UNITS=u`** (°F), as in the config it reproduces.

## Tests

| Test | Rule |
|------|------|
| core `live/form`: … | 1–6, 12 |
| core `live/preset`: … | 7 |
| core `live/feed`: … | 8, 11 |
| `hub`: … | 9, 10 |
| `live` (daemon): … | 9 |
| gui `live_preview`: … | 11 |

## Manual checks

(to do)
