# State keys

**Status:** fork feature (ab-sitedev/omadeck), not in upstream · builds on
[live keys](live-keys.md) and [key art](key-art.md) · **Done:** `[key.states]`, re-reading after
an action, mute / microphone / night light watchers · **Next:** a "State" section in the
configurator's key editor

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
type = "script"
path = "live/mute-toggle.sh"    # unmutes both sinks if either is muted, else Omarchy's toggle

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
block, and are dropped if the pipe is full. An interval command is run at once instead, or
straight after the run in progress if there is one (several requests during a run make one
more run). Native sources ignore the request.

The scripts also run under an older omadeckd, where stdin is `/dev/null`: a read that hits
end-of-file falls back to sleeping.

### Shipped watchers

| Script | State | How it knows |
|--------|-------|--------------|
| `live/mute-watch.sh` | `on` while the output the volume keys control is muted (the sink `omarchy-audio-output-sink` resolves, or the default sink, if either is muted) | `pactl subscribe`: sink and server events |
| `live/mute-watch.sh input` | `on` while the default microphone is muted | `pactl subscribe`: source and server events |
| `live/nightlight-watch.sh [SECONDS]` | `on` while hyprsunset's temperature is below 6000 K (Omarchy's test) | polls `hyprctl hyprsunset temperature` every `SECONDS` (default 1) |

And one action:

| Script | Does |
|--------|------|
| `live/mute-toggle.sh` (a `script` action) | If either sink `mute-watch.sh` looks at is muted, unmutes both (with Omarchy's OSD); otherwise runs `omarchy-audio-output-volume mute-toggle`. Without it, a key showing muted because of the default sink couldn't unmute it: Omarchy's toggle only touches the sink it controls. |

Each watcher prints its state once at start, again on every change, and on every newline on stdin.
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
- With `RUST_LOG=omadeckd=debug`, each time a state key shows a new state the journal says how
  long after its source reported it, and after a press, how long after the press and after
  the action finished. That's where the manual check's numbers come from.

## Departures from the brief

- **No implicit background for a state.** The brief suggested a state's `background` default
  to the theme's alert/accent colour. A default like that would also colour `off` (and every
  other state) unless each one opted out, and singling out a state named `on` wouldn't be
  generic. Instead a state names a theme colour (`background = "error"`), and unset settings
  keep the key's own. No hex is hardcoded anywhere: the Home keys use `error` and `warning`.
- **The mute watcher reads the sink the key toggles,** not `@DEFAULT_AUDIO_SINK@` as in the
  brief's example: Omarchy's mute toggles the sink `omarchy-audio-output-sink` resolves. It
  also counts a muted default sink as muted, since either one silences the output.
- **The Home Mute key runs `live/mute-toggle.sh`,** not Omarchy's toggle directly, so a press
  undoes whichever mute the key is showing.
- **One script for output and microphone:** `mute-watch.sh input` instead of a second script.
- **Long-running commands' stdin is now a pipe**, not `/dev/null`. That's how "re-read now"
  reaches a script, and it applies to every long-running command source (`nvidia-smi` for
  `gpu` keeps `/dev/null`).
- **Night light has only an `on` table on the deck.** Off is the key as configured (the moon in
  the accent colour), which also exercises rule 2.
- **Outside changes still wait for the loop's tick** (rule 10): up to 100 ms after the source
  reports, since a face can't wake the button read. Setting `max_fps = 15` on a state key's
  source makes the loop look every 33 ms instead.
- **The watcher tests run `bash`** (the scripts need `read -t`) and stand-in `pactl`/`hyprctl`
  shell scripts, beyond `docs/TESTING.md`'s "`sh`, `true`, `sleep`". The stand-ins only read
  files the test writes, so nothing real is touched.

## Tests

| Test | Rule |
|------|------|
| core `live/state`: `a_key_without_states_has_none`, `each_state_table_is_read_by_name`, `a_state_overlays_only_what_it_sets`, `a_state_icon_wins_over_its_glyph_and_a_glyph_replaces_the_keys_icon`, `a_state_label_is_shown_even_if_the_key_hides_its_own` | 1, 3 |
| core `live/state`: `state_colours_can_name_the_theme_or_be_hex`, `a_coloured_state_without_a_label_colour_gets_one_that_reads` | 4 |
| core `live/state`: `a_malformed_state_table_is_an_error_that_names_the_setting`, `settings_a_state_does_not_know_are_ignored` | 5 |
| core `live`: `a_line_can_name_a_state_alone_or_with_other_fields`, `a_sources_states_are_read_from_the_key` | line protocol, 1 |
| core `live`: `states_survive_a_save_unchanged`, `a_malformed_states_table_makes_the_key_draw_as_configured` | 5 |
| core `live`: `changing_only_the_states_keeps_the_same_feed` | 6 |
| core `art`: `a_state_key_is_drawn_as_upstream_draws_the_key_in_that_state`, `the_rest_of_a_live_face_is_drawn_over_its_state` | 1 |
| core `art`: `an_unknown_or_missing_state_draws_the_key_as_configured` | 2 |
| core `art`: `state_colours_follow_the_theme_or_its_absence` | 4 |
| core `action/then`: `done_is_called_when_the_started_process_exits_not_when_run_returns`, `an_action_that_starts_nothing_is_done_at_once`, `an_action_that_fails_is_still_done`, `a_spawn_outside_run_then_has_no_done` | 8 |
| `worker`: `a_queued_action_says_when_it_has_run` | 8 (Hyprland) |
| `live`: `only_a_state_keys_action_is_followed_up`, `when_a_state_keys_action_finishes_its_source_is_asked_to_report`, `an_action_that_finishes_after_its_source_was_replaced_asks_nothing` | 8 |
| `live`: `a_state_keys_answer_to_a_press_is_painted_at_once_whatever_its_cap`, `the_loop_looks_often_while_a_state_key_waits_for_its_answer_then_settles`, `an_action_that_never_finishes_stops_hurrying_the_loop` | 7, 9 |
| `live`: `changing_only_a_keys_states_does_not_restart_its_source` | 6 |
| `sched`: `a_hurried_key_is_painted_at_once_whatever_its_cap`, `hurrying_an_up_to_date_key_does_not_spin_the_loop` | 9 |
| `live/command`: `a_long_running_command_is_asked_to_report_with_a_line_on_stdin`, `an_interval_command_asked_to_report_runs_at_once`, `an_interval_command_asked_during_a_run_runs_again_when_it_ends`, `an_interval_command_gets_no_requests_on_stdin` | asking a source |
| `live/command`: `asking_a_command_that_never_reads_its_stdin_does_not_block` | 11 |
| `live/watchers`: `the_night_light_watcher_says_on_below_6000_k`, `the_night_light_watcher_reads_a_failed_query_as_off`, `the_night_light_watcher_reports_only_changes_unless_asked`, `the_night_light_watcher_answers_a_request_at_once`, `the_night_light_watcher_still_polls_with_no_one_to_ask_it` | night light watcher, 10 |
| `live/watchers`: `the_mute_watcher_follows_the_sink_omarchy_controls_by_its_events`, `the_mute_watcher_counts_a_muted_default_sink_as_muted`, `the_mute_watcher_ignores_events_that_are_not_about_sinks`, `the_mute_watcher_answers_a_request_even_without_a_change`, `the_mute_watcher_says_unknown_when_it_cannot_tell` | mute watcher, 10 |
| `live/watchers`: `the_microphone_watcher_follows_the_default_source` | microphone watcher |
| `live/watchers`: `the_mute_action_unmutes_both_sinks_when_either_is_muted`, `the_mute_action_mutes_the_omarchy_way_when_nothing_is_muted`, `a_key_muted_by_its_default_sink_is_unmuted_by_a_press` | mute action |

## Manual checks

Run on a Stream Deck MK.2 (2026-11-30), theme Starship, with the Home config in "What it looks
like" (night light: `on` only, `background = "warning"`). Times come from the daemon's debug
log ("key N: shows … after the press") and, for changes made outside the deck, from
`date +%s.%3N` before the command against the journal's timestamp of that line.

- **From the deck** ✅ (four presses on the hardware):

  | Key | Press → pressed ring | Press → new state on the key | Action finished → new state |
  |-----|----------------------|------------------------------|-----------------------------|
  | Mute, on | 0.75 ms | **61 ms** | before it finished (the `pactl` event came first) |
  | Mute, off | 0.62 ms | **51 ms** | before it finished |
  | Night light, on | 0.75 ms | **130 ms** | 10 ms |
  | Night light, off | 0.74 ms | **141 ms** | 11 ms |

  Night light's 120–130 ms is `omarchy-toggle-nightlight` itself. Every new face was painted
  1–6 ms after the source reported it.
- **From outside the deck** ✅ (`omarchy-audio-output-volume mute-toggle`, which is what the
  keyboard's mute key runs, and `omarchy-toggle-nightlight`), command start → new state on
  the key:

  | Key | Took | Of which waiting for the loop's tick |
  |-----|------|--------------------------------------|
  | Mute, on | **112 ms** | 82 ms |
  | Mute, off | **67 ms** | 37 ms |
  | Night light, on | **660 ms** | 84 ms (the rest: the 1 s poll) |
  | Night light, off | **917 ms** | 71 ms |

- `omadeckd snapshot` of Home with mute and night light on: a crossed-out speaker on the
  theme's red, the moon on its yellow, both glyphs drawn dark so they read. Both off: the
  speaker and the configured moon in the accent colour. ✅
- The watchers start with the page ("key 10: live, command `live/mute-watch.sh`" in the
  journal), and run as one `pactl subscribe` and one 1 s `hyprctl` poll. ✅
- Unplug the deck, toggle mute with the keyboard, plug it back in: the key shows the new state.
  (not yet run)
- Upstream omadeck 0.3.0 keeps everything on save (run headless, 2026-11-30): in a scratch
  worktree at `v0.3.0`, a throwaway example loaded the real config with its `Config::parse`
  and saved it with `save_to`. All 8 `[key.source]` tables, the 3 `[key.states.*]` tables,
  and a key-level `max_fps` added for the check came back, and the saved file parses to the
  same TOML as the original. The only diff is order: 0.3.0 keeps unknown settings in a sorted
  table, so inside `[key.source]` and `[key.states.*]` they're saved alphabetically, and
  `[key.states.off]` comes before `[key.states.on]`. ✅ (The configurator's GUI wasn't
  opened; it saves through the same `save_to`.)
