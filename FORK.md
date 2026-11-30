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

## Where the fork touches upstream files

Keep this list current; it's what to look at when a rebase conflicts.

| File | Change |
|------|--------|
| `crates/omadeck-core/src/lib.rs` | `pub mod live;`, `pub mod art;` |
| `crates/omadeck-core/src/render.rs` | `pressed`, `icon`, `glyph`, `draw_line`, `draw_block` and `solid` are `pub(crate)` (visibility only); a `#[cfg(test)] Renderer::bare()` |
| `crates/omadeck-core/src/ipc.rs` | `Command::Snapshot { path, page }` (older daemons skip it) |
| `crates/omadeckd/src/main.rs` | `mod anim; mod live; mod sched; mod shot;`; the `Snapshot` command; `snapshot` asks the daemon first and lays keys out with `shot::compose`; `set_deck` on connect; debug logs of press-to-paint latency and live-repaint time; a `Live` passed to the paint functions; `reconcile` on reload and page change; `set_active` on connect/disconnect; `pump` + `paint_due` each turn; the button read waits `live.wait(…)` instead of a fixed 100 ms; a `pressed` set; live faces in `snapshot` |
| `crates/omadeckd/Cargo.toml`, `Cargo.lock` | `libc` (already in the lock; used to signal a command's process group); dev-dependency `elgato-streamdeck` (already in the lock; `examples/frame-budget.rs`) |

Fork-only files: `FORK.md`, `CLAUDE.md`, `docs/design/live-keys.md`,
`docs/design/key-art.md`, `crates/omadeck-core/src/live.rs`, `crates/omadeck-core/src/live/`,
`crates/omadeck-core/src/art.rs`, `crates/omadeck-core/src/art/`, `crates/omadeckd/src/sched.rs`, `crates/omadeckd/src/anim.rs`,
`crates/omadeckd/src/shot.rs`, `crates/omadeckd/src/live/`, `crates/omadeckd/examples/`, `examples/live/`.
