# omadeck: notes for working in this repo

Rust Stream Deck daemon (`omadeckd`) plus a GTK4/libadwaita configurator (`omadeck`) for
Omarchy (Arch + Hyprland). This checkout is a **fork** (`origin` = ab-sitedev/omadeck,
`upstream` = thewizster/omadeck). Keep fork features **additive** so we can keep rebasing on
upstream: new code goes in new files/modules, and edits to upstream files stay small hooks
(a call, a field, a `pub(crate)`), not rewrites.
See `FORK.md` for fork features, rebasing, and every upstream file the fork touches.

## Workspace

| Crate | Role |
|-------|------|
| `crates/omadeck-core` | No GTK. Config format (`config.rs`), Omarchy theme (`theme.rs`), key renderer (`render.rs`), actions (`action.rs`), device discovery (`device.rs`), IPC types (`ipc.rs`), XDG paths (`paths.rs`). |
| `crates/omadeckd` | The daemon. `main.rs` is the single-threaded deck loop; logic lives in small tested modules: `nav.rs` (page history), `hold.rs` (release actions), `worker.rs` (Hyprland actions off-thread, in order), `hub.rs` (Unix-socket event broadcast), `scan.rs` (log a scan problem once), `status.rs` (`omadeckd status`). |
| `crates/omadeck-gui` | The configurator (binary name `omadeck`). `app.rs` window/state, `editor.rs` key editor, `media.rs` icon import, `bar.rs` Omarchy bar widget, `starter.rs` first-run layout. |

### How the daemon works (`crates/omadeckd/src/main.rs`)

- One loop on the main thread. The `StreamDeck` handle isn't `Send`, so **all device writes
  happen on this thread**; other threads talk to it through `mpsc` channels drained each turn.
- Each turn: coalesce file-watch events (150 ms debounce) → stat-check config/font every 1 s →
  reload + `paint_all` if needed → drain IPC commands (`ShowPage`) → drain worker failures →
  if no deck, rescan every 2 s → otherwise `reader.read(100 ms)` for button events.
  The 100 ms read timeout is the loop's tick, so anything fed in by channel is picked up
  within ~100 ms.
- Painting: `write_key` → `Renderer::render(key, style, size, pressed)` → `set_button_image`,
  then `flush()`. `paint` repaints one key; `paint_all` repaints the page.
- Config reloads keep the last good config on a parse error. Theme follows
  `~/.local/state/omarchy/current/theme*`.
- `Page`/`Back` actions are handled in the loop (`nav`); `Hyprland` goes to the worker; the
  rest go through `action::run` (detached, via `uwsm-app` when present).

### Config (`crates/omadeck-core/src/config.rs`)

- `~/.config/omadeck/config.toml`: top-level `[[key]]` is the Home page, `[[page]]` tables
  hold more pages. Relative icon paths resolve against the config dir.
- **Forward compatibility is a hard rule** (`docs/design/forward-compat.md`): `Config`,
  `Style`, `Page` and `KeyConfig` all have a `#[serde(flatten)] extra: toml::Table`, and
  unknown action types load as `Action::Unknown`. Unknown settings survive a GUI save, and a
  config with nothing unknown must save byte-for-byte as 0.2.0 did
  (`known_configs_save_exactly_as_before`). This is also how fork-only key settings can live
  in `KeyConfig.extra` without touching upstream's struct.
- `Config::save_to` is atomic (temp + rename) and writes through symlinks.

### Rendering (`crates/omadeck-core/src/render.rs`)

The same `Renderer` draws the deck and the configurator's previews, so **drawing logic stays in
omadeck-core**. Background → icon (file) or glyph (Nerd Font char, accent colour) → label
(one line under an icon, or a wrapped block without one). Icons are cached by path+size with a
file stamp; `clear_cache` drops only changed files.

## Build

```bash
cargo build                      # debug, all crates
cargo build --release --locked   # what install.sh builds
```

Build deps on Arch/Omarchy: `gtk4 libadwaita systemd-libs`. MSRV 1.85, edition 2024.
`rustfmt.toml`: `max_width = 120`, `use_small_heuristics = "Max"`.

Before committing (CI runs exactly these in an Arch container with no display and no deck):

```bash
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
bash -n scripts/*.sh
```

## Install / run on this machine

The deck (Stream Deck MK.2, 15 keys, 72 px) is driven by the `omadeckd` **systemd user
service**, running `~/.local/bin/omadeckd`.

```bash
SKIP_BUILD=1 scripts/install.sh   # after `cargo build --release --locked`; or omit SKIP_BUILD
                                  # to build too. Installs both binaries to ~/.local/bin,
                                  # rewrites the unit, and restarts omadeckd.
```

**Config backups**: before changing the real `~/.config/omadeck/config.toml`, copy it to
`~/.local/state/omadeck/backups/config-<UTC timestamp>[-<what-comes-next>].toml`, e.g.
`config-2026-11-30T045821Z-before-gpu-ram-clock.toml` (`date -u +%Y-%m-%dT%H%M%SZ`). Never
leave a backup in `/tmp` or a scratchpad; they get wiped.

Only one program can own the deck. To run a dev build in the foreground:

```bash
systemctl --user stop omadeckd
RUST_LOG=debug cargo run -p omadeckd
systemctl --user start omadeckd   # when done
```

## Testing

Unit tests: rules are in `docs/TESTING.md`. The short version:

- Tests sit in `#[cfg(test)] mod tests` at the bottom of each file and are named as sentences
  (`a_window_that_stops_reading_cannot_hold_up_the_deck`).
- Keep decisions out of hardware/GTK code: put them in plain structs/functions and unit-test
  those (`nav.rs`, `worker.rs` are the pattern).
- Tests never touch the real world: no deck, no network, no `~/.config/omadeck`, no real
  Hyprland. Parse functions take strings (fixtures via `include_str!`); code that runs a
  program takes the runner as a parameter. Spawned processes are only `sh`, `true`, `sleep`.
- Wait on deadlines, never fixed sleeps. Bug fixes start with a failing test.

Against the real deck and desktop:

```bash
omadeckd snapshot out.png [PAGE]   # render a page to PNG exactly as the deck would; safe while
                                   # the service runs (doesn't open the device). Uses the
                                   # detected deck's layout, 144 px keys.
omadeckd press 3 [PAGE]            # run key 3's action (and its release action) without pressing
omadeckd list                      # attached decks: model, serial, layout, key size
omadeckd status [--follow]         # Waybar-style JSON from the running daemon's socket
journalctl --user -u omadeckd -f   # daemon log (key presses, reloads, failures, connects)
```

A throwaway config for snapshots or the app, without touching the real one:

```bash
XDG_CONFIG_HOME=/path/to/tmp omadeckd snapshot out.png   # reads /path/to/tmp/omadeck/config.toml
XDG_CONFIG_HOME=/path/to/tmp cargo run -p omadeck-gui
OMADECK_SELECT=3 omadeck                                 # open the app with key 3 selected
```

Anything a test can't reach (hardware, hot-plug, GTK, Omarchy) goes on the feature's manual
checklist in its design note under `docs/design/`.

## Conventions

- Fork features are recorded in `FORK.md` (its **Unreleased** section and the table of
  upstream files the fork touches), **not** in `CHANGELOG.md`, which follows upstream.
- New features get a design note in `docs/design/` (why, rules, how, tests table, manual
  checks), like `forward-compat.md` and `bar-widget.md`.
- Log with `log::{info,warn,error}`; the daemon's default filter is `info`. Something that can
  repeat every tick must be logged once (see `scan.rs`), not every time.
