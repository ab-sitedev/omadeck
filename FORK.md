# Fork notes

This is a fork of [thewizster/omadeck](https://github.com/thewizster/omadeck) (`upstream`),
kept at [ab-sitedev/omadeck](https://github.com/ab-sitedev/omadeck) (`origin`).

Fork features are kept **additive** so the fork rebases cleanly on upstream: new code lives in
new files, and changes to upstream files are small hooks. User-facing fork changes are recorded
here, not in `CHANGELOG.md` (that file follows upstream's releases).

## Rebasing

```bash
git fetch upstream
git rebase upstream/master          # on each fork branch
cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings && cargo test --locked
```

## Unreleased

### Added
- **Live keys** (`live-keys` branch; design in `docs/design/live-keys.md`): a key with a
  `[key.source]` table updates its face over time. Only changed keys are repainted, each no
  more often than its `max_fps`.
  - `cpu` source: total CPU busy %, with a bar along the bottom edge.
  - `ram` source: memory in use as a percent or in GiB, with a bar.
  - `gpu` source: NVIDIA utilisation, VRAM or temperature, from one long-running
    `nvidia-smi -lms` per key; a missing or failing `nvidia-smi` is logged once.
  - `clock` source: local time in a small strftime subset, repainted on the minute (or the
    second, if the format shows seconds).
  - `command` source: a shell command whose output lines (JSON or plain text) set the key's
    text, caption, glyph or icon, colours and progress bar. Long-running, or re-run every
    `interval_ms`. Example: `examples/live/weather.sh`.
  - `caption`: small text under the live value, so monitor keys stay identifiable.
  - Each key's last face is remembered per page and shown at once when you come back (or
    reconnect the deck); interval commands aren't re-run while their last result is fresh.
  - Sources run only while a deck is connected, and only for the page it shows.
  - The deck loop wakes when the next live key is due, so `max_fps` up to 15 is really reached.
- **Key art** (`live-keys` branch; design in `docs/design/key-art.md`):
  - `display = "number" | "bar" | "spark" | "gauge"` for live keys: a history sparkline (time
    on the x axis, gaps left empty, fixed 0–1 scale) or a 270° arc gauge.
  - `warn`/`crit` (0–1) colour the bar, spark columns or gauge in the theme's `yellow`/`red`
    (fallbacks when a theme has none); `tint_value = true` colours the value too.
  - Animated GIF icons play on the deck (frame delays, loop count, key-level `max_fps`, default
    15), decoded once in the background. Live repaints and frames share a write budget of 120
    key writes/s, 4 per loop turn, so presses never wait on animation.
  - The still parts of live and animated keys (background, picture, caption, gauge track) are
    cached, so a repaint only draws what moved (a gauge: 0.19 → 0.016 ms).
  - Fix: a live key whose index is past the deck's last key no longer keeps the loop spinning.
  - Changing only how a live key looks (caption, display, max_fps) no longer restarts its
    source or loses its history.
  - `omadeckd snapshot` asks the running daemon to draw the page it's showing (history and
    all), falling back to sampling once.
  - `examples/frame-budget.rs` measures key-write cost on the attached deck;
    `examples/key-art.rs` renders every display style to a PNG.

- **State keys** (`live-keys` branch; design in `docs/design/state-keys.md`): a live key whose
  source names a state (`{"state": "on"}`) draws that state's `[key.states.NAME]` face
  (`glyph`, `icon`, `label`, `background`, `label_color`) over its configured one; an
  unknown or missing state draws the key as configured.
  - State colours can name the theme's: `accent`, `foreground`, `background`, `muted`,
    `warning`, `error`. A coloured state without a `label_color` gets a readable one.
  - When a state key's action finishes (the process `uwsm-app` runs, or `hyprctl`), its
    source is asked to report at once, and the answer is painted without waiting for
    `max_fps`: mute shows its new state ~55 ms after the press, night light ~135 ms.
  - Long-running command sources get a pipe on stdin: a newline asks them to report now.
    Interval commands are run at once instead.
  - `examples/live/mute-watch.sh` (sound output, or `input` for the microphone; event-driven
    via `pactl subscribe`) and `examples/live/nightlight-watch.sh` (polls hyprsunset every
    1 s; it has no events), and `examples/live/mute-toggle.sh`, a Mute action that unmutes
    both sinks the watcher looks at when either is muted.

- **Live editor** (`live-keys` branch; design in `docs/design/live-editor.md`): live keys are
  edited in the app, not by hand.
  - A **Live** section in the key editor: the source (CPU, memory, NVIDIA GPU, clock, command)
    with only its own options, the look (display, caption, warning and error colours,
    `tint_value`, repaints per second) and a group per state (glyph, icon, label, and colours
    by theme name), with a thumbnail of the key in each state. Defaults and limits come from
    the daemon's parser; every edit is checked with it, and an invalid value is shown inline
    and never written. Command, Format and a state's Name apply on Enter or focus-out.
    Source "None" removes the live settings, with Undo.
  - **Add live key…**: CPU and GPU sparklines, GPU temperature and RAM gauges, clock, weather,
    mute and night light toggles, each the key as configured by hand. The GPU temperature
    gauge's warning and error colours come from `nvidia-smi -q -d TEMPERATURE`; a preset copies
    the scripts it runs into `~/.config/omadeck/live/` if they aren't there.
  - **Live previews**: the app's deck shows live keys as the deck does (values, graphs,
    gauges, state faces), drawn by the same `KeyArt` from faces the daemon sends on the event
    socket to windows that ask (`watch_faces`), at most 4 per key per second.
  - Saving writes `[key.source]` and `[key.states.*]` settings in a natural order (`type`
    first) instead of alphabetically.
  - `examples/preview-check.rs` compares the previews with `omadeckd snapshot`, pixel by pixel.

## Where the fork touches upstream files

Keep this list current; it's what to look at when a rebase conflicts.

| File | Change |
|------|--------|
| `crates/omadeck-core/src/lib.rs` | `pub mod live;`, `pub mod art;` |
| `crates/omadeck-core/src/render.rs` | `pressed`, `icon`, `glyph`, `draw_line`, `draw_block` and `solid` are `pub(crate)` (visibility only); a `#[cfg(test)] Renderer::bare()` |
| `crates/omadeck-core/src/ipc.rs` | `Command::Snapshot { path, page }` and `Command::WatchFaces { page }` (older daemons skip them); `Event::KeyFace(Box<KeyFace>)` (sent only to windows that ask) |
| `crates/omadeck-core/src/config.rs` | `save_to` calls `live::form::tidy_config` (natural order for live tables) |
| `Cargo.toml` | toml's `preserve_order` feature (indexmap was already in the lock), so tables can be written in order |
| `crates/omadeckd/src/hub.rs` | `mod faces;`; `Client` has a `faces` watch, passed to `Client::open` and set by the reader thread (`faces::note`); the test helpers `socket` and `wait_for_clients` are `pub(super)` |
| `crates/omadeck-gui/src/app.rs` | a `previews` field; `refresh_key` draws through it; `live_preview::watch` on connect and page change, `forget` when the daemon or deck goes away, `received` for `KeyFace`; `send` and `toast_undo` are `pub(crate)` |
| `crates/omadeck-gui/src/editor.rs` | one call, `live_edit::add`, after Appearance |
| `crates/omadeck-gui/src/main.rs` | `mod live_edit; mod live_preview; mod presets;` |
| `crates/omadeckd/src/main.rs` | `mod anim; mod live; mod sched; mod shot;`; the `Snapshot` command; the `WatchFaces` command calls `live.resend_faces()`, and `live::feed::publish` runs each turn; `snapshot` asks the daemon first and lays keys out with `shot::compose`; `set_deck` on connect; debug logs of press-to-paint latency and live-repaint time; a `Live` passed to the paint functions; `fire` takes a `then` from `live.after(i, …)` for press, missed-release and release actions; `reconcile` on reload and page change; `set_active` on connect/disconnect; `pump` + `paint_due` each turn; the button read waits `live.wait(…)` instead of a fixed 100 ms; a `pressed` set; live faces in `snapshot` |
| `crates/omadeck-core/src/action.rs` | `mod then; pub use then::{Done, run_then};`; `spawn` takes `then::take()` after starting the child and calls it when the child exits |
| `crates/omadeckd/src/worker.rs` | a job carries an optional `action::Done` (`Worker::run_then`), run with `action::run_then` |
| `crates/omadeckd/Cargo.toml`, `Cargo.lock` | `libc` (already in the lock; used to signal a command's process group); dev-dependency `elgato-streamdeck` (already in the lock; `examples/frame-budget.rs`) |

Fork-only files: `FORK.md`, `CLAUDE.md`, `docs/design/live-keys.md`, `docs/design/live-editor.md`,
`crates/omadeck-gui/src/live_edit.rs`, `crates/omadeck-gui/src/live_preview.rs`, `crates/omadeck-gui/src/presets.rs`,
`crates/omadeckd/src/hub/`,
`docs/design/key-art.md`, `docs/design/state-keys.md`, `crates/omadeck-core/src/action/`, `crates/omadeck-core/src/live.rs`, `crates/omadeck-core/src/live/`,
`crates/omadeck-core/src/art.rs`, `crates/omadeck-core/src/art/`, `crates/omadeckd/src/sched.rs`, `crates/omadeckd/src/anim.rs`,
`crates/omadeckd/src/shot.rs`, `crates/omadeckd/src/live/`, `crates/omadeckd/examples/`, `examples/live/`.
