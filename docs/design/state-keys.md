# State keys

**Status:** fork feature (ab-sitedev/omadeck), not in upstream · builds on
[live keys](live-keys.md) and [key art](key-art.md) · **Done:** (in progress)

## Why

Some keys toggle something: mute, night light, the microphone, Do Not Disturb. A static face
can't say which way the toggle is set, so you press it and look at the screen to find out. A
state key draws a different face for each state (muted: a crossed-out speaker on red;
unmuted: a speaker), and keeps it right whichever way the state was changed: from the deck,
a keyboard shortcut, Waybar or another app.

## What the Home keys run today (investigated 2026-11-30)

### Mute: `omarchy audio output volume mute-toggle`

`/usr/share/omarchy/bin/omarchy-audio-output-volume` resolves the sink with
`omarchy-audio-output-sink` and runs `pactl set-sink-mute "$sink" toggle` (debounced: a second
toggle within 250 ms is ignored), then shows the OSD. `omarchy-audio-output-sink` follows a DSP
sink (a speaker-tuning filter chain, EasyEffects) down to the physical sink it feeds, because
that's where loudness lives. So the key mutes **the resolved physical sink**, which isn't
always `@DEFAULT_AUDIO_SINK@`. On this machine the default is a Bluetooth sink with no DSP in
front, so the two are the same.

- **Reading the state:** `LC_ALL=C pactl get-sink-mute "$sink"` → `Mute: yes` / `Mute: no`
  (4.5 ms). `wpctl get-volume @DEFAULT_AUDIO_SINK@` → `Volume: 0.22 [MUTED]` also works, but
  only for the default sink. Resolving the sink takes 12 ms.
- **Events:** `pactl subscribe` prints `Event 'change' on sink #N` for every mute or volume
  change on a sink (checked: one line per toggle), `… on server` when the default sink
  changes, and `'new'`/`'remove' on sink` when a device comes or goes. That's an event
  stream, so **no polling**.

### Microphone: `omarchy-audio-input-mute`

`wpctl set-mute @DEFAULT_AUDIO_SOURCE@ toggle`, then the keyboard mic LED and the OSD. Read
with `pactl get-source-mute @DEFAULT_SOURCE@` (the same default source); events are
`… on source #N` and `… on server`. The same watcher covers it with an argument.

### Night light: `omarchy toggle nightlight`

`/usr/share/omarchy/bin/omarchy-toggle-nightlight` starts `hyprsunset` if it isn't running,
then sets the temperature with `hyprctl hyprsunset temperature 4000` (on) or `6500` plus
`hyprctl hyprsunset identity` (off). It resends for up to 2 s while a fresh hyprsunset is
starting. It finishes with `omarchy-shell -q nightlight refresh`, which tells Omarchy's bar
to look again.

- **Reading the state:** `hyprctl hyprsunset temperature` prints the temperature (`6000`;
  3.7 ms). Omarchy counts night light as **on below 6000 K** (`IDENTITY_TEMP` in the script,
  `IDENTITY_TEMPERATURE` in the bar's `NightlightModel.js`), and as off if hyprsunset isn't
  running. `omarchy-toggle-nightlight --status` prints `{"enabled":false,"temperature":6000}`
  but costs a bash, a `hyprctl` and a `jq` per look.
- **Events: none.** hyprsunset 0.4.0's IPC (`$XDG_RUNTIME_DIR/hypr/$HIS/.hyprsunset.sock`) is
  request/response only, and Hyprland's event socket says nothing about it. Omarchy's own bar
  doesn't watch either: it probes once at start and again when the toggle script or its own
  menu pokes it. hyprsunset's `profile { time = … }` blocks also change the temperature on a
  schedule without telling anyone. So night light **has to be polled**: every 1 s (one
  `hyprctl`, ≈4 ms of CPU a second).

### Scripts, not native sources

Both watchers ship as scripts in `examples/live/` (copy them to `~/.config/omadeck/live/`). A
native source wasn't clearly better. Mute would need a PulseAudio client library (a new
dependency) to replace one `pactl subscribe` process. Night light could talk to hyprsunset's
socket instead of running `hyprctl`, but that saves about 4 ms of CPU a second. And the
scripts keep Omarchy's own rules (which sink, which temperature counts as on) where a user can
read and change them.

## What it looks like in the config

```toml
[[key]]
index = 10
glyph = "f075f"                 # the configured face: shown until the source reports, and
                                # for a state with no table below
[key.action]
type = "app"
command = "omarchy audio output volume mute-toggle"

[key.source]
type = "command"
command = "live/mute-watch.sh"  # prints {"state":"on"} / {"state":"off"}

[key.states.on]                 # muted
glyph = "f075f"
background = "error"            # the theme's red
[key.states.off]
glyph = "f057e"
```

A state table takes the key's own face settings, with the same names: `glyph`, `icon`,
`label`, `background`, `label_color`. A setting the state leaves out keeps the key's value.

**Theme colours.** `background` and `label_color` in a state take `#rrggbb` or a theme colour
by role: `accent`, `foreground`, `background`, `muted` (from the theme's `colors.toml`), and
`warning`, `error` (its `yellow` and `red`, chosen as for [thresholds](key-art.md), with the
same fallbacks). They follow theme changes live. With `follow_theme = false` they're the
default theme's colours.

**Readable on a coloured background.** A state that sets `background` but not `label_color`
gets a glyph and label colour that reads on it: the theme's background colour, or near-black
or near-white if that's too close in brightness. Otherwise the glyph would be drawn in the
accent colour, invisible on an `accent` background.

**`[key.states]`, not `[key.source.states]`.** The source says *which* state; the key says
*how each state looks*. The tables use the key's own setting names, so they read as
"this key, when on". Swapping a script for a native source later, or the configurator
editing one, doesn't touch the faces.

### The line protocol gains `state`

```json
{"state": "on"}
```

`state` is one more optional field of a [command source's](live-keys.md#command-source-)
JSON line. It can come with any of the others: `{"state": "on", "text": "42%"}` draws the
`on` face with `42%` as its label. Each line is a whole face, so a source repeats `state` on
every line that should keep it. Native sources can set it too.

### Asking a source to look again

Every long-running command now gets a pipe on **stdin** (it used to be `/dev/null`). The
daemon writes a newline to it when it wants a fresh reading: after a state key's action
finishes. A watcher answers by printing its state, even if it hasn't changed, so the daemon
knows the answer arrived. A command that never reads stdin is unaffected: the writes don't
block, and are dropped if the pipe is full. An interval command is run at once instead
(unless a run is in progress). Native sources ignore the request.

The scripts also run under an older omadeckd, where stdin is `/dev/null`: a read that hits
end-of-file falls back to sleeping.

### Shipped watchers

| Script | State | How it knows |
|--------|-------|--------------|
| `live/mute-watch.sh` | `on` while the output the volume keys control is muted (the sink `omarchy-audio-output-sink` resolves, or the default sink, if either is muted) | `pactl subscribe`: sink and server events |
| `live/mute-watch.sh input` | `on` while the default microphone is muted | `pactl subscribe`: source and server events |
| `live/nightlight-watch.sh [SECONDS]` | `on` while hyprsunset's temperature is below 6000 K (Omarchy's test) | polls `hyprctl hyprsunset temperature` every `SECONDS` (default 1) |

Each prints its state once at start, again on every change, and on every newline on stdin.
Each prints `{"state":"unknown"}` if it can't read the state (no sink, no `pactl`), which
draws the configured face.

## Rules

1. **A source names a state; the key's config says how it looks.** The `[key.states.NAME]`
   table for the face's `state` is drawn over the key's configured face, then the rest of the
   live face (text, caption, colours, progress) on top.
2. **An unknown or missing state draws the key as configured.** No `state` in the face, a
   state with no table, or a key with no `states` at all: the configured face (plus any other
   fields the live face sets).
3. **A setting a state leaves out keeps the key's.** `glyph`/`icon`/`label`/`background`/
   `label_color` only.
4. **State colours can name the theme's** (`accent`, `foreground`, `background`, `muted`,
   `warning`, `error`) and follow theme changes. A `background` without a `label_color` gets a
   readable one.
5. **Configs stay compatible both ways.** `states` lives in the key's flattened `extra`, like
   `source`, so upstream omadeck, the configurator and older fork builds keep it through a
   save and draw the key as configured. A malformed `states` table is logged and the key is
   drawn as configured, like a malformed source.
6. **Changing only a key's states doesn't restart its source.**
7. **A key's face is never guessed.** It shows a new state only when its source reports one.
   A toggle that fails leaves the face as it was.
8. **When a state key's action finishes, its source is asked to look again,** whether the
   action worked or not. This covers the press action and the release action. "Finishes" is
   when the process the daemon started exits: through `uwsm-app` that's the command itself,
   since `uwsm-app` ends by `exec`ing it in its scope. A Hyprland dispatch finishes when
   `hyprctl` answers.
9. **A press is answered at once.** From the press until 1 s after the action finishes (10 s
   at most, for an action that hangs), the key's new faces are painted the moment the loop
   sees them, without waiting for `max_fps`, and the loop looks every 10 ms instead of every
   100 ms.
10. **Changes made elsewhere show too**, as fast as the source notices them (an event: at
    once; night light: within its poll) plus at most the loop's 100 ms tick.
11. **Asking never blocks the deck.** The newline is written without blocking and is dropped
    if the command's stdin is full or closed.

## How

```
 press ─▶ fire(action, then = live.after(i)) ─▶ action::run_then ─ spawn thread waits ─┐
          (urgent window opens for key i)       (Hyprland: worker runs it, then done) │
                                                                                       ▼
 Live::pump ◀── refresh rx ◀── done() sends (source id, key) ◀─────────────────────────┘
   └─▶ handle.refresh(): long-running command → "\n" on stdin; interval command → run now
 watcher prints {"state":…} ─▶ Sink ─▶ Live::pump ─▶ Scheduler (hurried while urgent) ─▶ paint
                                                          └─ KeyArt applies key.states[state]
```

### omadeck-core

- `live/state.rs` (new): `States` (state name → `StateFace`), parsed from `extra["states"]`;
  `StateFace { glyph, icon, label, background, label_color }`, colours as `Colour::{Hex,
  Theme(Role)}`. `StateFace::apply(&mut KeyConfig, resolve)` overlays a state, with `resolve`
  turning a role into a colour (so it's tested without a theme).
- `LiveSource` gains `states: States`, read by `LiveSource::of(key)` (not part of `same_feed`).
  `LiveFace` gains `state: Option<String>`.
- `KeyArt::render_at` applies the state before the rest of the face, resolving roles from the
  renderer's theme and the threshold colours.
- `action.rs` hook: `spawn` takes an "on exit" callback a fork function left for it
  (`action/then.rs`: `run_then(action, done)`), and the thread that already reaps the child
  calls it. Anything that doesn't spawn (or fails to) calls `done` right away.

### omadeckd

- `worker.rs` hook: a job can carry a `done`, called after the action ran.
- `live/mod.rs`: `Handle` is a `Source` trait object with a `refresh()` (a no-op by default).
  `Live::after(i)` returns the `done` for a state key (and opens its urgent window); `pump`
  turns finished actions into `refresh()` calls; while a key is urgent its faces are offered
  with `Scheduler::hurry` and `wait` is at most 10 ms.
- `live/command.rs`: a long-running command's stdin is a non-blocking pipe; `refresh` writes
  a newline. An interval command's supervisor wakes on a refresh and runs at once.
- `main.rs` hook: `fire` takes the `done` from `live.after(i)` for press and release actions.

## Tests

| Test | Rule |
|------|------|
| (filled in as they're written) | |

## Manual checks

(Filled in when run on the deck.)
