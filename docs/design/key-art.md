# Key art: display styles, thresholds, animated GIFs

**Status:** fork feature (ab-sitedev/omadeck), not in upstream · builds on
[live keys](live-keys.md) · **Done:** frame budget, display styles, thresholds, GIF animation,
render caching

## Why

Live keys show a number and a bar. A number says *now*; a short history says whether *now* is
normal, and a gauge reads at a glance from across the desk. A colour change at a threshold
(GPU hot, RAM nearly full) is the thing you actually want to notice. Animated GIF icons
already load, but only their first frame is shown.

All of this repaints keys more often, and the deck has one USB link that key presses share. So
the first step was measuring what a key write costs, and every rate below comes from that.

## Frame budget (measured)

`cargo run --release -p omadeckd --example frame-budget` (with the service stopped), on the
Stream Deck MK.2 (15 keys, 72 px, JPEG), 2026-11-29:

| What | Time |
|------|------|
| Render a static key (glyph + label) | 0.030 ms |
| Render a live key (glyph + value + caption + bar) | 0.023 ms |
| … pressed (shrunk inside the accent ring) | 0.10 ms |
| Encode to the deck's JPEG (`set_button_image`), 72 px live face (2.6–2.8 KB) | 0.11 ms |
| HID write of one key (`flush`) | 0.39 ms p50, 0.42 ms p95 |
| One key, end to end (encode + write) | 0.50 ms p50, 0.62 ms p95 |
| One key, worst-case image (noise, 10 KB JPEG) | 1.6 ms p50 |
| Burst of 4 / 8 / 15 keys after idling | 2.1 / 4.1 / 7.5 ms |
| Flat out, back to back (round-robin over 15 keys) | 563 writes/s |

The deck stalls: written flat out, about one write in 40 takes **37–44 ms** instead of 0.5,
and the average per write rises to 1.8 ms. Paced writes never stall. At 15, 60, 120, 240, 360,
420, 480 and 540 writes/s, spread evenly, the slowest write in 3 s was 2.1 ms. A whole-deck
repaint every 50 ms (300 writes/s in bursts of 15) is still fine (max 8.7 ms); every 25 ms it
stalls (max 44 ms). So the link has room, and the danger is saturating it in bursts.

Render cost is noise next to the write (≈5 %), so caching (step 5) is about not wasting
the CPU, not about the deck.

### Render cost before and after caching

`frame-budget --render-only` (safe while the daemon runs), 72 px keys, mean of 300 renders.
"Before" is the commit before caching (`7f33df1`); "after" caches each key's still parts and
the gauge's ring geometry.

| Live key | Before | After |
|----------|--------|-------|
| `number`, no caption (glyph + value) | 0.022 ms | 0.009 ms |
| `bar` (glyph + value + caption + bar) | 0.023 ms | 0.010 ms |
| `spark` (caption + 72-column graph + value) | 0.045 ms | 0.037 ms |
| `gauge` (track + fill + value + caption) | 0.189 ms | 0.016 ms |

The spark barely moves because the graph *is* the moving part (it now skips the rows above
its line). The gauge did three passes of `atan2` over every pixel; its ring is now worked out
once per key size. Against the 0.5 ms key write, every style is now at most 7 % of the cost.

### Limits that follow

- **Background budget: 120 key writes/s** in total for live repaints and animation frames
  together. That's ~6 % of the link's time (120 × 0.5 ms), a fifth of the stall-free rate, and
  leaves room for GIF frames that encode 3× larger than a live face.
- **At most 4 background writes per loop turn** (~2 ms, ~6 ms worst case). A press that arrives
  while they're written waits at most that long. Presses and page changes are never held back
  by the budget (they're the user's), but they spend from it, so animation yields after them.
- **Per key: at most 15 fps** (the existing `max_fps` ceiling).
- So **8 keys can animate at 15 fps at once**, or all 15 at 8 fps. Past the budget nothing is
  dropped or starved: due keys are painted least-recently-painted first, so every key slows
  down evenly.

## What it looks like in the config

```toml
[[page.key]]
index = 3
label = "GPU"

[page.key.source]
type = "gpu"
caption = "GPU"
display = "spark"      # "number" | "bar" (default) | "spark" | "gauge"
warn = 0.75            # 0–1: from here on, the bar/spark/gauge uses the warning colour
crit = 0.9             # 0–1: … the error colour
tint_value = true      # also colour the value (default false)

[[page.key]]
index = 7
icon = "icons/cat.gif" # animated GIFs play on the deck
max_fps = 10           # key-level cap on animation frames (default 15)
```

### `display`

| `display` | Looks like |
|-----------|------------|
| `number` | The value, picture and caption as today, no bar even when the source sends `progress`. |
| `bar` (default) | Today's look: `number` plus a bar along the bottom edge when there's `progress`. |
| `spark` | A history graph of `progress` filling the key, oldest on the left, the current value on top and the caption under it. No picture. |
| `gauge` | A 270° arc gauge open at the bottom, filled to `progress`, the value in the middle, the caption in the gap. No picture. |

Command sources get every style through `progress`; no protocol change. A source that never
sends `progress` draws `spark` and `gauge` as an empty graph/track with the value on it.

### `warn` and `crit`

Numbers 0–1, compared with `progress`. At or above `warn` the bar, gauge fill, or a spark
column uses the **warning** colour; at or above `crit` the **error** colour. Either may be
left out. `crit` below `warn` is an error. With `tint_value = true` the value text takes the
same colour. Threshold colours win over a command line's `progress_color`, since the thresholds
are in the user's config.

Colours come from the Omarchy theme's `colors.toml`: warning = `yellow`, error = `red`. Every
theme shipped with Omarchy has both (checked: 23 in `/usr/share/omarchy/themes`, 3 user themes).
If a theme lacks them, or the style doesn't follow the theme, the fallbacks are Tokyo Night's
`#e0af68` and `#f7768e` (the same family as the default theme). A warning colour too close to
the accent to tell apart (RGB distance < 48) is swapped for the theme's `orange`, then the
fallback.

### Animated GIFs

A key whose picture is a GIF with more than one frame plays it on the deck, on the page that's
showing. The same goes for a live key's icon, including one a command line sets.

- **Frame delays are honoured**, timed from when the page was shown; a delay of 10 ms or less
  means 100 ms, as browsers treat it. The GIF's loop count is honoured too: a GIF that loops
  N times stops on its last frame.
- **Capped by the key's `max_fps`** (a top-level key setting, 0.2–15, default 15) and the
  budget above. Frames shorter than the cap are skipped by time, so a GIF plays at its own
  speed, just less smoothly.
- **Decoded and resized once**, on a background thread; until it's ready the key shows the
  first frame (what upstream draws). Frames are cached per file and size, kept across reloads
  while the file is unchanged. Limits: 300 frames and a 2048×2048 canvas; a bigger GIF shows
  its first frame and that's logged once.

## History while a page isn't showing

Sources stop when their page isn't showing (live-keys rule 4), so the history has holes.
Joining the samples on either side of a hole would draw a line through time nobody measured,
and a 10-minute absence would look like one second. So:

- **The graph's x axis is time.** One column per sampling interval (the source's `interval_ms`,
  or its default), so a 72-column graph on a 1 s CPU key covers 72 s.
- **Time without samples is drawn as empty columns,** never interpolated: the page not showing,
  the deck unplugged, a stalled `nvidia-smi`. When the page comes back the gap is inserted at
  once, before the first new sample, so a stale graph is never shown as current.
- **After a key-width of missing time the graph is empty,** because everything in it would
  have scrolled off.
- A long-running command has no interval, so its graph is one column per line that carries
  `progress`. There a pause shows as a single empty column, a visible break.
- The scale is fixed at 0–1 (`progress` is a fraction). No auto-scaling, so a flat 3 % never
  looks like a mountain range.

History is kept with each key's last face (per page and key, live-keys rule 6) and forgotten
when the key's source changes. Its size is the deck's key width in pixels (72 on the MK.2),
one sample per pixel column.

## Rules

1. **Animation never makes a press feel slow.** At most 4 background writes per loop turn,
   120 per second in all, at most 15 fps per key. Presses and page changes aren't held back.
2. **Past the budget, keys slow down evenly**: the least recently painted due key goes first.
3. **`display` and thresholds change only the drawing.** `bar` without `progress` looks exactly
   like today's key; `number` never draws a bar.
4. **Changing how a key looks doesn't restart its source.** A source keeps running (and keeps
   its history and last face) when only `caption`, `display`, `warn`, `crit`, `tint_value` or
   `max_fps` changed. *(Departure from live-keys rule 4, where any change to `[key.source]`
   restarted it.)*
5. **The history graph is honest**: time on the x axis, gaps left empty, fixed 0–1 scale
   (above).
6. **A spark key is repainted when a sample arrives,** even if the value is the same, because
   the graph moved. Other displays repaint only when the face changed (live-keys rule 2).
7. **Threshold colours** apply at or above `warn`/`crit`, from the theme, with fallbacks.
8. **Animated GIFs play only on the page that's showing,** honouring frame delays and loop
   count, capped by the key's `max_fps` and the budget.
9. **Frames are decoded once, off the deck's thread,** and cached while the file is unchanged.
10. **A repaint redraws only what moved.** The parts of a key that don't change (background,
    picture, caption, gauge track) are cached as a base layer.
11. **`omadeckd snapshot` matches the deck,** history and all: it asks the running daemon to
    draw the page it's showing. If no daemon answers (or it shows another page) the snapshot
    samples once, as before, and a spark has a single column. *(Departure: live-keys rule 10
    only sampled; a one-sample sparkline isn't what the deck shows.)*
12. **Configs stay compatible both ways.** Everything new lives in `[key.source]` or the key's
    flattened `extra` (`max_fps`), so upstream and older fork builds keep it on save and draw
    the key as before.

## How

```
 sampler threads ──faces──▶ Live::pump ──▶ Scheduler (faces)  ┐
                                 └──▶ History (per page, key) │
 GIF decode thread ──frames──▶ KeyArt (core) ────────────────┤
                                                              ▼
            Live::due(now) = changed faces ∪ due animation frames, through the Budget,
            least recently painted first ──▶ write_key ──▶ KeyArt::render ──▶ deck
```

### omadeck-core (`src/art.rs` and `src/art/`, new)

- `LiveSource` gains `display`, `warn`, `crit`, `tint_value` (parsed in `live.rs` with the
  rest); `LiveSource::same_feed` compares only what the source *runs* (its `kind`).
- `art/history.rs`: `History`, a ring buffer of `Option<f32>` (None = gap) with the time of its
  right edge. `push(at, value)`, `catch_up(now)` (insert the gap when a page comes back).
- `art/alert.rs`: `Alerts` (warning/error colours) parsed from `colors.toml` text, with the
  fallbacks and the too-close-to-accent swap; `level(progress, warn, crit)`.
- `art/draw.rs`: the bar (today's `draw_progress`), the spark graph, the gauge arc.
- `art/gif.rs`: `decode(path, box_px) -> Frames` (composited frames, resized like
  `load_icon`, delays, loop count, limits) and `Frames::at(clock) -> (frame, time left)`.
- `KeyArt`: renders a key through upstream's `Renderer` (font, glyph, icon, theme), adding the
  live face, display style, threshold colours and GIF frame. A key with nothing of this draws
  exactly as `Renderer::render` does. `render_at(…, clock) -> (image, Next)`, where `Next`
  says when the picture changes by itself (`Still`, `Frame(after)`, `Decoding`). It owns the
  GIF frame cache (decoded on a thread, `poll` collects them, `refresh` drops changed files),
  the base-layer cache (keyed by everything drawn into it, at most 256 looks, cleared by
  `refresh` on every reload) and a `draw::GaugeRing` per key size. A GIF frame goes on top of
  a base drawn without the picture. `key_max_fps` reads a key's own `max_fps`.
- `render.rs` hooks: `draw_block` becomes `pub(crate)` like the other helpers, and a
  `#[cfg(test)]` constructor that doesn't read the machine's fonts or theme.

### omadeckd

- `anim.rs` (new, pure): `Anim`, per key when its picture next changes (capped by its
  `max_fps`), reset when the page changes. `Budget`, a token bucket (120/s, 4 per turn).
- `live/mod.rs`: `Live` keeps a `History` beside each remembered face, owns the `KeyArt`,
  `Anim` and `Budget`, and its `due`/`wait` cover both faces and frames. `render` is what
  `write_key` calls. `set_key_size` sizes the history to the deck.
- `shot.rs` (new): draws a page to a PNG from the daemon's own state, for `snapshot`.
- `ipc.rs` hook: one `Command::Snapshot { path, page }`. An older daemon ignores it (unknown
  commands are skipped), and the client falls back after 2 s.
- `main.rs` hooks: debug logs of each press's paint latency (with how long the loop was busy
  before reading it) and of each live repaint's duration; `set_deck` on connect (also skips live keys past the deck's last key), the art refresh on reload, the `Snapshot` command,
  and `snapshot` asking the daemon first.

## Tests

| Test | Rule |
|------|------|
| core `art/draw`: `a_progress_bar_fills_the_bottom_edge_in_proportion`, `a_spark_is_right_aligned_one_column_per_sample`, `a_spark_on_a_bigger_key_uses_wider_columns`, `a_step_in_the_history_is_joined_by_the_line`, `the_area_under_the_line_is_the_line_colour_faded`, `a_gauge_fills_its_arc_in_proportion`, `an_empty_or_full_gauge_is_all_track_or_all_fill` | display styles |
| core `art/draw`: `a_gap_in_the_history_is_left_empty_and_not_joined`, `spark_columns_are_coloured_by_their_own_value` | 5, 7 |
| core `art/history`: `samples_fill_from_the_right_and_the_oldest_scroll_off`, `sampling_jitter_does_not_make_gaps`, `missed_intervals_are_empty_columns_not_joined_up`, `coming_back_to_a_page_inserts_the_time_away_before_any_new_sample`, `a_short_pause_inserts_nothing`, `after_a_key_width_of_missing_time_the_graph_is_empty`, `old_samples_scroll_off_behind_a_gap`, `without_an_interval_a_pause_is_one_empty_column`, `values_are_kept_to_the_fixed_scale`, `a_smaller_key_keeps_the_newest_columns` | 5 |
| core `art`: `a_key_with_nothing_live_is_drawn_exactly_as_upstream_draws_it`, `the_bar_display_is_the_default_and_draws_the_bar`, `the_number_display_never_draws_a_bar` | 3 |
| core `art`: `a_spark_fills_the_key_with_its_history`, `a_spark_with_no_history_shows_only_the_current_sample`, `a_gauge_shows_progress_round_an_arc`, `spark_and_gauge_keys_still_show_the_pressed_ring` | display styles, 11 |
| core `live`: `a_display_style_is_read_and_checked`, `only_what_a_source_runs_decides_whether_it_is_the_same_feed` | config, 4 |
| `sched`: `a_moved_graph_is_repainted_even_if_the_face_is_the_same` | 6 |
| `live`: `changing_how_a_key_looks_does_not_restart_its_source`, `a_keys_history_is_forgotten_when_its_source_changes` | 4 |
| `live`: `each_sample_with_progress_goes_into_the_keys_history`, `returning_to_a_page_shows_its_history_with_the_time_away_as_a_gap`, `the_history_holds_one_sample_per_pixel_of_the_decks_keys` | 5 |
| `live`: `a_spark_key_is_repainted_on_every_sample_even_if_the_value_is_the_same` | 6 |
| core `live`: `warn_and_crit_are_read_and_checked` | config, 7 |
| core `art/alert`: `levels_start_at_the_threshold`, `either_threshold_may_be_left_out`, `the_themes_yellow_and_red_are_the_warning_and_error_colours`, `a_theme_without_them_falls_back`, `a_warning_colour_like_the_accent_is_swapped_for_orange` | 7 |
| core `art`: `a_bar_past_warn_or_crit_takes_the_alert_colour`, `a_gauge_past_crit_is_filled_in_the_error_colour`, `spark_columns_past_a_threshold_take_its_colour`, `threshold_colours_win_over_a_commands_progress_color`, `tint_value_colours_the_value_as_well`, `without_follow_theme_the_fallback_colours_are_used` | 7 |
| core `art`: `a_live_key_without_a_caption_is_laid_out_as_upstream_lays_out_a_label`; core `art/draw`: `a_gauge_filled_over_its_empty_track_is_the_same_gauge` | 3, 10 |
| core `art/gif`: `frames_play_for_their_own_delays_and_loop`, `a_delay_of_ten_ms_or_less_means_a_tenth_of_a_second`, `a_gif_that_loops_n_times_stops_on_its_last_frame`, `frames_are_fitted_like_a_still_icon`, `a_single_frame_gif_is_not_animated`, `too_many_frames_or_a_missing_file_is_an_error` | 8, 9 |
| core `art`: `a_gif_icon_plays_its_frames_by_the_clock`, `a_gif_is_decoded_in_the_background_and_shown_still_meanwhile`, `a_still_or_broken_gif_is_drawn_by_upstream_and_never_changes`, `a_changed_gif_file_is_decoded_again`, `a_live_keys_gif_icon_animates_too_but_not_under_a_graph` | 8, 9 |
| `anim`: `a_frame_is_due_when_its_delay_is_up`, `frames_faster_than_max_fps_wait_for_the_cap`, `the_clock_runs_from_the_first_animated_draw_and_restarts_with_the_page`, `a_still_picture_stops_animating`, `a_key_waiting_for_its_gif_is_drawn_once_it_is_decoded` | 8 |
| `anim`: `the_budget_allows_a_burst_then_its_rate`, `over_a_second_background_writes_stay_within_the_rate`, `presses_and_page_changes_use_up_the_budget_without_waiting_for_it` | 1 |
| `live`: `live_faces_and_animation_frames_share_the_write_budget`, `due_keys_go_least_recently_painted_first`, `a_press_or_page_change_is_never_held_back_but_animation_yields_to_it`, `a_new_page_restarts_animation_and_stops_the_old_pages` | 1, 2, 8 |
| `live`: `a_live_key_past_the_decks_last_key_is_not_started` | bug fix (the loop spun for a live key past the deck's last key) |
| core `art`: `a_cached_key_looks_exactly_like_one_drawn_from_scratch`, `the_still_parts_are_drawn_once_per_look`, `a_reload_drops_the_cached_still_parts` | 10 |
| `shot`: `the_running_daemon_draws_the_page_it_shows`, `a_daemon_showing_another_page_or_without_a_deck_is_not_asked`, `without_a_daemon_or_an_answer_the_snapshot_is_drawn_here`, `a_snapshot_lays_the_keys_out_like_the_deck` | 11 |

## Manual checks

- Frame budget numbers above. ✅ (2026-11-29)
- `cargo run -p omadeckd --example key-art -- out.png 72`: every display style with this
  machine's font and theme; the spark's value stays readable over the graph at 72 px. ✅
- With the daemon running a CPU spark (250 ms) and a RAM gauge on the deck, `omadeckd snapshot`
  after 7 s shows ~28 columns of history: the daemon drew it. ✅
- `examples/key-art.rs` with the Starship theme: warn is its yellow `#ffc27a` (pale against the
  orange accent), crit its red `#ff5f4a`; spark columns past a threshold are coloured, earlier
  ones keep the accent; `tint_value` colours the value. ✅
- Installed build, Stats page with CPU and GPU util as `spark`, RAM and GPU temp as `gauge`
  (temp `warn = 0.75`, `crit = 0.9`), under a CUDA load (`ffmpeg … bilateral_cuda` on 4K
  frames): after 76 s the daemon-drawn snapshot (102 ms) shows a full GPU graph at 99 % and
  71 °C (below warn, so the accent). 12 s after the load stopped: the graph steps down to 0 % at
  the right edge, 53 °C. Weather and time keys unchanged. ✅ (2026-11-30)
- GPU temp limits from `nvidia-smi -q -d TEMPERATURE` (RTX 3060 Ti): target 83 °C, max
  operating 93 °C, slowdown 95 °C, shutdown 98 °C. The Stats gauge now uses `warn = 0.8`
  (80 °C, under the target) and `crit = 0.92` (92 °C, under max operating and slowdown). ✅
  (2026-11-30)
- Both alert colours on the deck: the CPU spark set to `warn = 0.02`, `crit = 0.05` for a
  minute of CPU bursts. The daemon-drawn snapshot has 938 pixels of the theme's red
  `#ff5f4a` and 108 of its yellow `#ffc27a` in that key; config restored byte for byte. ✅
- A GIF on the deck (`icons/orbit.gif`, 8 frames: 600 ms then 7 × 100 ms) on Stats key 7, with
  `RUST_LOG=omadeckd=debug`: over 10 s, 64 repaints of key 7, gaps 99–101 ms (56) and
  600–601 ms (7), i.e. its own delays. After switching to Home: no repaint of it after the
  `page: Home` line. ✅
- Press latency with 8 keys animating (the same GIF on keys 0–7 of a scratch page, frames all
  due together): the budget spreads each frame's 8 writes as 4 at once then one per 8.3 ms;
  the longest repaint turn was 1.23 ms. Over 77 real presses on all 8 keys, the debug log's
  bound (loop busy before the read + paint after it) was median 1.02 ms, p95 1.38 ms,
  **worst 2.84 ms** from press to painted ring. ✅
- Not yet run: the GPU temp gauge crossing 80 °C on the deck.
