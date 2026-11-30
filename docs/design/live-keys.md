# Live keys

**Status:** fork feature (ab-sitedev/omadeck), not in upstream · **Done:** `cpu`, `ram`, `gpu`,
`clock`, `command`, captions · **Next:** `workspace`

## Why

Every key face is static today: it changes only when the config, theme or font changes. A
deck sitting next to the keyboard is a good place for small, glanceable numbers (CPU, RAM, GPU,
the time, which workspace is active) and for anything a user can compute with a script
(weather, build status, unread mail, a timer).

## What it looks like in the config

A key gets an optional `[key.source]` table. Everything else about the key (action, release
action, label, icon, colours) works as before; the source only changes what's drawn.

```toml
[[key]]
index = 10
label = "CPU"                 # shown until the first sample arrives

[key.source]
type = "cpu"
interval_ms = 1000            # how often to sample (default depends on the type)
max_fps = 4                   # cap on how often this key is repainted (default 4, 0.2–15)
caption = "CPU"               # small text under the live value (optional)

[key.action]
type = "app"
command = "omarchy launch or focus btop"
```

Every source takes `max_fps` and `caption`. The live value replaces the label, so a monitor key
uses `caption` to stay identifiable: picture on top, value under it, caption at the bottom in a
dimmer colour. Without a picture the value is drawn large with the caption under it.

### Native sources

| `type` | Shows | Options | Default glyph |
|--------|-------|---------|---------------|
| `cpu` ✅ | Total CPU busy %, with a bar | `interval_ms` (1000) | `f4bc` |
| `ram` ✅ | Used memory (`MemTotal − MemAvailable`) as `58%` or `9.0G`, with a bar | `interval_ms` (2000), `show = "percent" \| "used"` | `efc5` (a RAM stick; `f035b` looked like the CPU chip) |
| `gpu` ✅ | NVIDIA utilisation `37%`, VRAM used `1.4G` or temperature `46°C`, with a bar (VRAM share; °C / 100) | `interval_ms` (1000), `show = "util" \| "mem" \| "temp"`, `gpu = 0` | `f08ae`; `f050f` (thermometer) for `temp` |
| `clock` ✅ | Local time | `format` (`"%H:%M"`; a small strftime subset, below) | `f0954` |
| `workspace` | Active Hyprland workspace | `workspace = N`: instead of the name, light this key's background in the accent colour while N is active | none |

`show`, `gpu` and `format` are checked when the config loads: a word that isn't one of the
choices, a negative `gpu`, or a format with an unsupported specifier logs why and draws the key
as configured.

**`gpu`.** Each key runs one long-running
`nvidia-smi --query-gpu=utilization.gpu,memory.used,memory.total,temperature.gpu
--format=csv,noheader,nounits --id=N -lms=INTERVAL` and reads a CSV line per sample, so no
process is spawned per sample. It's supervised like a long-running command (own process group,
restarted with backoff, killed when the key stops being live). If `nvidia-smi` is missing,
exits (`No devices were found` for a bad `gpu`), or prints something that isn't a sample, that
is logged once and the key keeps the face it has (its configured face if it never reported).
A field the GPU doesn't report (`[N/A]`, `[Not Supported]`) gives no face for that `show`.
Two GPU keys run two `nvidia-smi`s (sharing one is under Later).

**`clock`.** `format` takes `%H %I %M %S %p %P %a %A %b %B %d %e %m %y %Y %j %R %T %%`
(English names), and `-` after `%` drops a number's padding: `"%-I:%M %p"` is `9:05 PM`. The
source wakes on the boundary where the text can change: every second if the format has `%S` or
`%T`, otherwise on the minute, and sends a face only when the text changed. No wait is longer
than 15 s, because waits run on the monotonic clock (which stands still during suspend), so
after a resume or a clock change the key catches up within 15 s. The time zone is read once
(`localtime_r`); a change shows after the daemon restarts.

### Command source ✅

```toml
[key.source]
type = "command"
command = "live/weather.sh London"   # run with sh -c in ~/.config/omadeck
interval_ms = 900000                 # optional, see below
caption = "Weather"                  # optional; a line's own "caption" wins
```

- **No `interval_ms`:** the command is long-running and prints a line whenever it has
  something new. If it exits, it's restarted with backoff (1 s, doubling to 60 s; back to 1 s
  after a run of a minute or more), and the exit is logged once.
- **With `interval_ms`:** the command prints a line and exits; it's run again `interval_ms`
  after the previous run started. A run that's still going when the next is due is left alone
  (no overlap). A failing run (non-zero exit) is logged once until a run succeeds.
- Coming back to the page re-runs an interval command only if its last result is older than
  `interval_ms`; otherwise the last result is shown and the next run waits out the interval.

Each line on stdout is one update. A JSON object, every field optional:

```json
{"text": "23°", "caption": "Lisbon", "glyph": "f0599", "icon": "icons/sun.png",
 "background": "#1e3a5f", "color": "#ffffff", "progress": 0.42, "progress_color": "#f5a97f"}
```

- `text` replaces the label; `caption` overrides the source's caption (`""` hides it);
  `glyph`/`icon` replace the key's picture; `background`/`color` override its colours;
  `progress` (0–1) draws a bar along the bottom edge.
- A field that's missing or `null` falls back to the key's configured value. `{}` puts the
  configured face back.
- A line that isn't a JSON object is shown as `text`, so `date +%H:%M` works. A blank line
  says nothing.
- Unknown fields are ignored, so newer scripts keep working on older daemons.
- Lines are cut at 64 KiB. stderr goes to the journal. The command runs in its own process
  group. When the key stops being live the group gets SIGTERM, and whatever is still in it
  2 s later (a script that ignores SIGTERM) gets SIGKILL. `omadeckd snapshot` kills at once.
- **Environment.** Commands inherit the daemon's environment, which under the systemd user
  service is the user manager's, not your shell's. `PATH` may not include `~/.local/bin` or
  anything your shell profile adds, so use full paths (or `~/…`, which `sh` expands) for your
  own tools, or `systemctl --user set-environment PATH=…` / `environment.d`. Running the
  command by hand in a terminal is not a faithful test; `systemctl --user show-environment`
  shows what it will get.
- **No timeout yet.** An interval run that hangs is never killed: the key keeps its last face
  and no further runs start until it exits (or the key stops being live). A per-run timeout
  (`timeout_ms`, default a little under `interval_ms`) is planned.

`examples/live/weather.sh` is a complete example (wttr.in temperature and sky glyph, the city
as caption).

## Rules

1. **A source never changes what a key does,** only how it looks. Pressing a live key runs its
   action as before, and the pressed look (accent ring) is drawn over the live face.
2. **Only changed keys are repainted.** A new face that equals the last one painted costs
   nothing. Progress is rounded to 1 % first, so jitter doesn't repaint.
3. **Each key has its own repaint cap** (`max_fps`). Faces that arrive faster are held, and the
   latest one is painted when the cap allows. A change that reverts within the cap isn't
   painted at all.
4. **Only the page on the deck is live.** Sources for other pages aren't running. A source that
   is the same before and after a reload or page change keeps running (a config save doesn't
   restart every script).
5. **Nothing runs while no deck is connected.** Sources stop on unplug and start on connect.
6. **Each key's last face is remembered,** per page, with when it was sampled. Coming back to a
   page, or reconnecting the deck, shows it at once. Changing a key's source forgets it.
   Interval commands aren't re-run while their last result is fresh.
7. **A key whose source has never reported shows its configured face.**
8. **Configs stay compatible both ways.** `source` lives in the key's flattened `extra` table,
   so upstream omadeck (and the configurator) keep it through a save and simply draw the key
   statically. An unknown `type` loads, draws statically, and is logged.
9. **A source that fails is logged once, not every run,** and its key keeps its last face.
10. **`omadeckd snapshot` shows live keys** by taking one sample of each (a CPU reading over
    250 ms; a command's or `nvidia-smi`'s first line, waiting up to 3 s), so the PNG matches
    the deck.
11. **A key gets the rate it asks for.** The deck loop waits for button presses only until the
    next live key is due (at most 100 ms), so `max_fps` up to 15 is really reached.

## How

```
 sampler threads ──(source id, key, LiveFace, sampled at)──▶ mpsc ──▶ main loop
   cpu, ram: ticker thread; clock: paced ticker                     │ Live::pump → Scheduler::offer
   command: supervisor thread + child process (own process group)   │   (+ remembered per page)
   gpu: the same supervisor around nvidia-smi -lms                  │ Scheduler::due(now) → paint those keys
   later — workspace: Hyprland socket2 reader                       │ write_key → Live::render → KeyArt
                                                                    │ reader.read(Live::wait(now, 100 ms))
                                                                    ▼
                                                         StreamDeck (main thread only)
```

### omadeck-core (`src/live.rs`, new)

- `LiveSource::of(&KeyConfig) -> Option<Result<LiveSource>>` parses `extra["source"]`.
  `LiveSource { kind, max_fps, caption }`; `SourceKind::{Cpu, Ram { interval, show }, Gpu
  { interval, show, gpu }, Clock { format }, Command { command, interval }, Unknown { kind }}`.
- `live/clock.rs`: the `format` subset, formatted from a plain `Tm` (no system clock), plus
  `check` (used when parsing) and `has_seconds`.
- `LiveFace` (Deserialize, PartialEq): the line protocol above. `LiveFace::from_line` parses one
  line; `apply(&key, default_glyph)` overlays the face on a copy of the key; `caption(&source)`
  picks the caption.
- `Renderer::render_live(key, Some((face, source)), style, size, pressed)` (now `KeyArt::render`,
  see [key-art.md](key-art.md)) renders the merged
  key (with the captioned layout when there's a caption), draws the progress bar, then the
  pressed ring. `render.rs` only changes visibility: `pressed`, `icon`, `glyph`, `draw_line`
  and `solid` are `pub(crate)`.

### omadeckd

- `sched.rs` (new): `Scheduler`, pure and unit-tested. Per key: latest face, last painted face,
  when it was painted, min gap (`1 / max_fps`). `offer`, `face`, `painted`, `due(now)`, and
  `wait(now, cap)`: until a held face is allowed; half the gap for an up-to-date key (the loop
  can't be woken when a face arrives, so a fast key is looked at twice per gap); at most `cap`.
  Every repaint (press, page change, reload) goes through `painted`, so it counts toward the
  cap too.
- `live/mod.rs` (new): `Live` owns the running sources, the scheduler, and the memory of last
  faces by `(page, key)`. `reconcile(&cfg, page)` diffs wanted `(key, LiveSource)` pairs against
  running ones, starting and stopping only what changed, and seeds the scheduler from memory.
  `set_active(bool, …)` follows the deck connecting and going away. Each start gets a fresh id;
  faces from an id that's no longer running (a race with a page change) are dropped. The
  starter is a parameter (it's told when the key last reported), so tests use a fake one.
- `live/cpu.rs`, `live/ram.rs`, `live/clock.rs`, `live/gpu.rs`, `live/ticker.rs`,
  `live/command.rs`: the samplers. Parsing (`/proc/stat`, `/proc/meminfo`, `nvidia-smi` CSV,
  the line protocol) is in plain functions tested against fixture strings; command tests spawn
  only `sh`, `echo` and `sleep`. `ticker::spawn_paced` lets a tick say how long until the
  next (the clock). `command::Spec` (a program, its arguments and a line parser) is what the
  supervisor runs: `sh -c` with the line protocol for a command source, `nvidia-smi` with the
  CSV reader for `gpu`.
- `main.rs` hooks, kept small: `reconcile` after a reload and in `show_page`; `set_active` on
  connect and disconnect; once per turn `pump`, then paint `due` keys (one flush); the button
  read waits `Live::wait`; `write_key` renders through `Live::render`; a `pressed` set so a live
  repaint during a hold keeps the ring.

### Later

- The configurator: a "Live" section in the key editor, and an IPC `KeyFace` event so the
  app's previews mirror the deck.
- AMD/Intel GPU via `/sys/class/drm/card*/device/gpu_busy_percent`.
- Sharing one `nvidia-smi` between several GPU keys.
- A per-run timeout for interval commands.

## Tests

| Test | Rule |
|------|------|
| core `live`: `a_key_without_a_source_is_not_live`, `a_cpu_source_parses_with_defaults`, `max_fps_is_kept_within_limits`, `an_unknown_source_type_loads_and_is_reported_by_name`, `a_bad_interval_is_an_error`, `a_source_survives_a_save_unchanged`, `a_command_source_parses_with_and_without_an_interval`, `a_command_source_without_a_command_is_an_error` | 8 |
| core `live`: `live_text_replaces_the_label_and_keeps_the_rest`, `the_default_glyph_is_used_only_when_the_key_has_no_picture`, `progress_is_rounded_so_jitter_does_not_repaint`, `a_progress_bar_fills_the_bottom_edge_in_proportion` | 1, 2 |
| core `live`: `a_caption_is_read_from_the_source`, `the_face_caption_wins_and_a_blank_one_hides_it` | captions |
| core `live`: `a_json_line_sets_only_the_fields_it_names`, `unknown_fields_and_nulls_in_a_line_are_ignored`, `an_empty_object_puts_the_configured_face_back`, `a_line_that_is_not_a_json_object_is_shown_as_text`, `a_blank_line_says_nothing` | line protocol, 7 |
| `sched`: `a_new_face_is_painted_straight_away`, `an_unchanged_face_is_not_repainted`, `a_key_is_not_repainted_faster_than_its_cap`, `the_latest_face_is_painted_when_the_cap_allows`, `a_change_that_reverts_within_the_cap_is_not_painted`, `keys_have_their_own_caps`, `any_repaint_counts_toward_the_cap`, `forgotten_keys_are_not_due` | 2, 3 |
| `sched`: `with_nothing_live_the_loop_waits_a_full_tick`, `the_loop_wakes_when_a_held_face_is_allowed`, `a_face_never_painted_means_no_wait`, `a_fast_key_that_is_up_to_date_is_looked_at_every_half_gap`, `keys_at_the_default_rate_keep_the_full_tick`, `the_soonest_key_sets_the_wait` | 11 |
| `live`: `an_unrelated_config_change_does_not_restart_a_source`, `a_changed_source_is_restarted`, `leaving_a_page_stops_its_sources`, `faces_from_a_stopped_source_are_ignored`, `a_key_whose_source_is_removed_goes_back_to_its_configured_face`, `an_unknown_or_broken_source_is_not_started`, `faces_respect_the_source_cap` | 3, 4, 7, 8 |
| `live`: `nothing_runs_without_a_deck` | 5 |
| `live`: `returning_to_a_page_shows_its_last_face_at_once`, `a_source_is_told_when_its_key_last_reported`, `a_reconnected_deck_shows_the_last_faces_at_once`, `the_last_face_is_forgotten_when_the_source_changes`, `a_key_on_another_page_does_not_get_this_pages_face` | 6 |
| `live/command`: `a_long_running_command_sends_each_line`, `an_interval_command_is_run_again`, `a_long_running_command_that_exits_is_restarted`, `stopping_a_command_kills_its_whole_process_group`, `a_source_waiting_between_runs_stops_at_once`, `an_overlong_line_is_cut_and_the_next_line_still_read` | command source, 4 |
| `live/command`: `a_fresh_result_is_not_fetched_again_on_page_entry` | 6 |
| `live/command`: `a_command_that_ignores_sigterm_is_killed` | command source |
| `live/cpu`: `cpu_usage_is_busy_time_over_total_time`, `iowait_counts_as_idle`, `guest_time_is_not_counted_twice`, `counters_that_go_backwards_read_as_idle`, `a_stat_file_without_a_cpu_line_is_not_read`, `the_cpu_face_shows_a_whole_percent_and_a_bar` | cpu source |
| `live/ticker`: `a_ticker_sends_what_it_samples`, `a_ticker_stops_when_its_handle_is_dropped` | 4 |
| core `live`: `ram_gpu_and_clock_sources_parse_with_defaults`, `ram_gpu_and_clock_options_are_read`, `a_bad_show_gpu_or_format_is_an_error` | ram, gpu, clock options |
| `live/ram`: `used_memory_is_total_minus_available`, `a_meminfo_without_total_or_available_is_not_read`, `the_ram_face_shows_a_percent_or_the_amount_used_with_a_bar`, `sizes_are_short_enough_for_a_key` | ram source |
| `live/gpu`: `each_nvidia_smi_line_is_one_sample`, `the_gpu_face_shows_util_vram_or_temperature_with_a_bar`, `a_field_the_gpu_does_not_report_gives_no_face`, `nvidia_smi_errors_are_not_samples`, `a_reader_turns_lines_into_faces_and_skips_the_rest`, `nvidia_smi_is_asked_for_one_gpu_on_the_interval` | gpu source, 9 |
| `live/command`: `a_spec_reads_its_lines_with_its_own_parser` | gpu source |
| core `live/clock`: `the_default_format_is_hours_and_minutes`, `twelve_hour_time_has_no_hour_zero`, `dates_and_names_are_formatted`, `a_dash_drops_the_padding`, `an_unsupported_or_broken_format_is_an_error`, `only_formats_with_seconds_tick_every_second` | clock format |
| `live/clock`: `a_clock_without_seconds_waits_for_the_next_minute`, `a_clock_with_seconds_wakes_every_second`, `the_wait_is_capped_so_a_resume_is_caught_up_quickly` | clock ticking |

## Manual checks

Each was run on a Stream Deck MK.2 (2026-11-29) unless marked otherwise.

- Add the CPU key above to a page and open it on the deck. Within ~1 s the label becomes a
  percentage and a bar appears; load every core and watch it climb. ✅ (snapshot: 4% idle,
  100% loaded)
- `omadeckd snapshot out.png PAGE` shows live values, captions, and `weather.sh`'s glyphs. ✅
- A long-running command printing ~30 lines/s with `max_fps = 15`: `RUST_LOG=omadeckd=debug`
  shows the key repainted 15 times a second. ✅ (60 repaints in 4.0 s)
- Leave the page: `journalctl --user -u omadeckd` shows the sources stopping; come back and
  they start again, with the last values shown at once. Save an unrelated change in the app:
  the source isn't restarted. ✅ (stop/start seen in the log)
- An interval command (6 s) whose page is left and re-entered 2.5 s after its last run isn't
  run on return; its next run is 6 s after the last. ✅
- GPU util and temp keys under a CUDA load (`ffmpeg … bilateral_cuda` on 4K frames): the
  snapshot shows `99%` and `72°C`; `pgrep -a nvidia-smi` shows one `-lms=1000` child per
  GPU key while Stats is shown and none after leaving it. ✅
- `gpu = 5` (no such GPU): "nvidia-smi said: No devices were found" and the exit are each
  logged once across restarts; the key keeps its configured face. With `nvidia-smi` off
  `PATH`: "couldn't be started" logged once per key, configured face kept. ✅
- `ram` with `show = "used"` (`9.2G`), `gpu` with `show = "mem"` (`1.8G`), and clock
  `"%-I:%M %p"` (`11:05 PM`) render as expected in a snapshot. ✅
- The clock key on the deck changes on the minute, not before. (not yet watched with
  `RUST_LOG=omadeckd=debug`)
- Unplug the deck: the journal says live keys are paused and no command keeps running (`pgrep`
  for it). Plug it back in: the last faces appear at once, then update. (not yet run)
- Hold a live key: the accent ring stays while the number updates. (not yet run)
- Open the config in upstream omadeck 0.3.0, change another key, save: `[key.source]` is still
  there. ✅ headless (2026-11-30): upstream 0.3.0's `Config::parse` + `save_to` kept all 8
  sources; they come back with their settings in alphabetical order. See
  [state-keys.md](state-keys.md#manual-checks).
