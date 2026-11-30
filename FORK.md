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

## Where the fork touches upstream files

Keep this list current; it's what to look at when a rebase conflicts.

| File | Change |
|------|--------|
| `crates/omadeck-core/src/lib.rs` | `pub mod live;` |
| `crates/omadeck-core/src/render.rs` | `pressed` is `pub(crate)` |
| `crates/omadeckd/src/main.rs` | `mod live; mod sched;`; a `Live` passed to the paint functions; `reconcile` on reload and page change; `pump` + `paint_due` each turn; a `pressed` set; live faces in `snapshot` |

Fork-only files: `FORK.md`, `CLAUDE.md`, `docs/design/live-keys.md`,
`crates/omadeck-core/src/live.rs`, `crates/omadeckd/src/sched.rs`, `crates/omadeckd/src/live/`.
