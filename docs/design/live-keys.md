# Live keys

**Status:** fork feature (ab-sitedev/omadeck), not in upstream · **First cut:** CPU source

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

[key.action]
type = "app"
command = "omarchy launch or focus btop"
```

### Native sources

| `type` | Shows | Options | Default glyph |
|--------|-------|---------|---------------|
| `cpu` | Total CPU busy %, with a bar | `interval_ms` (1000) | `f4bc` |
| `ram` | Used memory % (`MemTotal − MemAvailable`), with a bar | `interval_ms` (2000), `show = "percent" \| "used"` | `f035b` |
| `gpu` | NVIDIA utilisation %, VRAM or temperature, with a bar | `interval_ms` (1000), `show = "util" \| "mem" \| "temp"`, `gpu = 0` | `f08ae` |
| `clock` | Local time | `format` (`"%H:%M"`; a small strftime subset) | `f0954` |
| `workspace` | Active Hyprland workspace | `workspace = N`: instead of the name, light this key's background in the accent colour while N is active | none |

### Command source

```toml
[key.source]
type = "command"
command = "~/.config/omadeck/live/weather.sh"   # run with sh -c, cwd = config dir
interval_ms = 600000    # optional, see below
```

- **No `interval_ms`:** the command is long-running and prints a line whenever it has
  something new. If it exits, it's restarted with backoff (1 s, doubling to 60 s), and the exit
  is logged once.
- **With `interval_ms`:** the command prints a line and exits; it's run again every
  `interval_ms`. A run that's still going when the next is due is left alone (no overlap).

Each line on stdout is one update. A JSON object, every field optional:

```json
{"text": "23°", "glyph": "f0599", "icon": "icons/sun.png",
 "background": "#1e3a5f", "color": "#ffffff", "progress": 0.42, "progress_color": "#f5a97f"}
```

- `text` replaces the label; `glyph`/`icon` replace the key's picture; `background`/`color`
  override its colours; `progress` (0–1) draws a bar along the bottom edge.
- A field that's missing or `null` falls back to the key's configured value. `{}` puts the
  configured face back.
- A line that isn't JSON is shown as `text`, so `echo "$(date +%H:%M)"` works.
- Unknown fields are ignored, so newer scripts keep working on older daemons.
- stderr goes to the journal. The process group is killed when the key stops being live.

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
5. **A key whose source hasn't reported yet shows its configured face.**
6. **Configs stay compatible both ways.** `source` lives in the key's flattened `extra` table,
   so upstream omadeck (and the configurator) keep it through a save and simply draw the key
   statically. An unknown `type` loads, draws statically, and is logged.
7. **A source that fails is logged once, not every tick,** and its key keeps its last face.
8. **`omadeckd snapshot` shows live keys** by taking one sample of each (waiting up to ~1 s), so
   the PNG matches the deck.

## How

```
 sampler threads ──(source id, key, LiveFace)──▶ mpsc ──▶ main loop
   cpu / ram / clock: ticker thread                       │ Live::pump → Scheduler::offer
   gpu: nvidia-smi -lms child                             │ Scheduler::due(now) → paint those keys
   workspace: Hyprland socket2 reader                     │ write_key → Renderer::render_live
   command: child process + stdout reader                 ▼
                                                     StreamDeck (main thread only)
```

### omadeck-core (`src/live.rs`, new)

- `LiveSource::of(&KeyConfig) -> Option<Result<LiveSource>>` parses `extra["source"]`.
  `LiveSource { kind: SourceKind, max_fps }`; `SourceKind::{Cpu, …, Unknown { kind }}`.
- `LiveFace` (Deserialize, PartialEq): the line protocol above. `LiveFace::apply(&key,
  default_glyph) -> KeyConfig` overlays it on a copy of the key.
- `Renderer::render_live(key, face, default_glyph, style, size, pressed)` renders the merged
  key with the existing renderer, draws the progress bar, then the pressed ring. The only
  change to `render.rs` is making `pressed` `pub(crate)`.

### omadeckd

- `sched.rs` (new): `Scheduler`, pure and unit-tested. Per key: latest face, last painted face,
  when it was painted, min gap (`1 / max_fps`). `offer`, `face`, `painted`, `due(now)`.
  Every repaint (press, page change, reload) goes through `painted`, so it counts toward the
  cap too.
- `live/` (new): `Live` owns the running sources and the scheduler.
  `reconcile(&cfg, page)` diffs wanted `(key, LiveSource)` pairs against running ones,
  starting and stopping only what changed. Each start gets a fresh id; faces from an id that's
  no longer running (a race with a page change) are dropped. The thing that starts a source is
  a parameter, so tests can use a fake one.
  `live/cpu.rs`, `live/ram.rs`, … hold the samplers; parsing (`/proc/stat`, `/proc/meminfo`,
  `nvidia-smi` CSV, Hyprland events) is in plain functions tested against fixture strings.
- `main.rs` hooks, kept small: `reconcile` after a reload and in `show_page`; once per turn
  `pump`, then paint `due` keys (one flush); `write_key` renders through `render_live`; a
  `pressed` set so a live repaint during a hold keeps the ring.

The loop's 100 ms read timeout is the tick, so a face reaches the deck at most ~100 ms after
its cap allows. No new threads touch the device.

### Later

- The configurator: a "Live" section in the key editor, and an IPC `KeyFace` event so the
  app's previews mirror the deck.
- AMD/Intel GPU via `/sys/class/drm/card*/device/gpu_busy_percent`.
- Sharing one `nvidia-smi` between several GPU keys.

## Tests

| Test | Rule |
|------|------|
| core `live`: `a_key_without_a_source_is_not_live`, `a_cpu_source_parses_with_defaults`, `max_fps_is_kept_within_limits`, `an_unknown_source_type_loads_and_is_reported_by_name`, `a_bad_interval_is_an_error`, `a_source_survives_a_save_unchanged` | 6 |
| core `live`: `live_text_replaces_the_label_and_keeps_the_rest`, `the_default_glyph_is_used_only_when_the_key_has_no_picture`, `progress_is_rounded_so_jitter_does_not_repaint`, `a_progress_bar_fills_the_bottom_edge_in_proportion` | 1, 2 |
| `sched`: `a_new_face_is_painted_straight_away`, `an_unchanged_face_is_not_repainted`, `a_key_is_not_repainted_faster_than_its_cap`, `the_latest_face_is_painted_when_the_cap_allows`, `a_change_that_reverts_within_the_cap_is_not_painted`, `keys_have_their_own_caps`, `any_repaint_counts_toward_the_cap` | 2, 3 |
| `live`: `an_unrelated_config_change_does_not_restart_a_source`, `a_changed_source_is_restarted`, `leaving_a_page_stops_its_sources`, `faces_from_a_stopped_source_are_ignored`, `a_key_whose_source_is_removed_goes_back_to_its_configured_face` | 4, 5 |
| `live/cpu`: `cpu_usage_is_busy_time_over_total_time`, `iowait_counts_as_idle`, `counters_that_go_backwards_read_as_idle`, `the_cpu_face_shows_a_whole_percent_and_a_bar`, `a_ticker_stops_when_its_handle_is_dropped` | — |

## Manual checks

- Add the CPU key above to a page and open it on the deck. Within ~1 s the label becomes a
  percentage and a bar appears; run `stress -c 8` (or `yes > /dev/null` ×N) and watch it climb.
- `omadeckd snapshot out.png PAGE` shows a percentage on that key, not "CPU".
- Leave the page: `journalctl --user -u omadeckd` shows the source stopping; come back and it
  starts again. Save an unrelated change in the app: the source isn't restarted.
- Hold the live key: the accent ring stays while the number updates.
- Open the config in upstream omadeck 0.3.0, change another key, save: `[key.source]` is still
  there.
