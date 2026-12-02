# AGENTS.md

Operational conventions for `toly`.

## Language

- Code, comments, documentation, commits, and error messages are written in English.

## Workspace layout

- `apps/toly`: CLI binary (`anyhow`, `clap`, `tracing`, `tracing-subscriber`). Under `src/`: `run/` chooses, launches and follows agents; `integrations/` is what toly installs into the shell, the system and the CLIs; `release/` and `legacy/` are what their names say. What the command line and the dashboard both do lives in `src/ops/`. Only the command line uses `commands/`, and only the dashboard command (`commands/dash.rs` and `commands/dash/`) uses `tui/`; `src/layers.rs` tests it.
- `crates/toly-core`: domain types, quota/cooldown state machine, account selection policy (`thiserror`).
- `crates/toly-mascot`: quadrant armadillo sprites, coats, postures, animation schedule, and ratatui widget; the home of `toly dash` draws it (`apps/toly/src/tui/home/`). Motion and color fallback behaviour is documented in the crate docs. A fingerprint test pins every cell of every frame to the approved prototype; change it only together with an approved art change.
- `crates/toly-providers`: `ProviderAdapter` trait on top of the small `Provider` base, whose optional capabilities (`AuthFlow`, `LaunchRules`) hold where a provider departs from running its CLI in a profile; Linux profile isolation (native env var or symlinked fake `HOME`); and provider implementations (`agy`, `claude`, `codex`, `copilot`, `opencode`). Put a new provider-specific behaviour in a capability, not in a `ProviderKind` check in the application, and never make one provider refer to another.
- `crates/toly-store`: XDG config (`config.toml`) and atomic state persistence (`state.json`).
- `crates/toly-usage`: one reading of one account's quota (`read_account`) and every parser of what a provider reports. Each provider implements `QuotaSource` on its own type, found with `quota_source(kind)`; a provider never refers to another, so what several share goes in a common module such as `text`. It depends on `toly-providers`, never the other way round. It saves nothing; the application runs readings together and records them. Everything in it fails with `UsageError`. A variant's message names its own step and keeps the cause as its source, because the application records the whole chain; where a cause could quote a credential it is dropped. `anyhow` is only a development dependency, used by tests to read that chain. A wait for a CLI goes through `wait::receive` or `run_bounded_output`, so that it ends when the user asks to stop, and an interrupted failure is passed on at once: no other way of reading is tried.
- `tools/`: development utilities (never `xtask/`).
- `tools/mascot-preview`: developer preview of `toly-mascot`. It has `publish = false` and is never packaged or installed for end users: release packaging and `install.sh` take only the `toly` binary.

## Recipes

The `justfile` holds the recurring commands; `just` lists them. `just check` runs what
CI checks, and `just hooks` enables the Git hooks. `just install` builds this checkout
into `$CARGO_HOME/bin`: run it before every push, so the branch can be tried with the
installed binary. Its `install` and `uninstall` recipes
are for people installing from source: never run them against a real installation to try
a change; use a temporary `HOME` and `CARGO_INSTALL_ROOT`.

## Mascot preview

Run it in a real terminal of at least 80x24 (`q` quits, `r` replays the roll-in):

```bash
cargo run --locked --release -p toly-mascot-preview
```

- `--scene gallery` (default: every posture, a row, the roll-in), `coats` (companion postures and every provider shade), `idle` (`--count 1` to `6` ready armadillos), or `roll` (continuous roll-in).
- `--motion full|reduced|off` and `--color truecolor|256|none` override detection (SSH variables, `NO_COLOR`, `COLORTERM`, `TERM`).
- `--text-only` shows states in words; `--still` prints the scene once, without taking over the terminal.
- `--exit-after <SECONDS>` quits by itself. On exit it reports how many frames it drew.

## Rust rules

- Toolchain is pinned in `rust-toolchain.toml` (`1.99.1`, `minimal` profile with `rustfmt` and `clippy`).
- Workspace lints live in root `Cargo.toml` (`clippy::pedantic`, `unsafe_code = "forbid"`); every crate inherits `[lints] workspace = true`.
- Behaviour lives on the domain type that owns it (methods, `FromStr`, `Display`, `From`/`TryFrom`), not loose free functions over primitives.
- Use the newtype pattern for a domain value with a rule (format, range, unit) or one that could be swapped with another value of the same primitive type: a private field, checked where the value is created, with serde going through the same check (`AccountId`, `ModelName`, `RelativeLink`, `ChainName`, `RefreshInterval`). A broken value in `config.toml` or `.toly.toml` is refused when read; what toly writes itself, such as `state.json`, is mended instead (`Sessions`).
- Never leave bare magic literals: declare documented `const` values in the file that uses them and build limit messages from those constants.
- Use `thiserror` in library crates, `anyhow` with `.context(...)` in binaries, and `tracing` for logging. No `Box<dyn Error>` plumbing and no `println!` logging.
- Always pass `--locked` to `cargo` commands in hooks and CI.

## Git flow and hooks

- Branch `feat/<slug>` or `fix/<slug>` from `develop`. Open a PR to `develop`, then promote `develop` to `main` via PR. Never push directly to `main`.
- Enable versioned hooks once per clone:
  ```bash
  git config core.hooksPath .githooks
  ```
- Make atomic commits: one cohesive logical change per commit, never mixing unrelated edits.
- `commit-msg` enforces Conventional Commits (`feat|fix|chore|docs|refactor|test|ci|build|perf|style|revert`).
- `pre-push` runs `cargo fmt --check` and `cargo clippy --locked --workspace --all-targets -- -D warnings`.
- CodeRabbit reviews pull requests into `develop` and `main` (`.coderabbit.yaml`).

## Former name

The application was `tayassu`. The old name may appear only where existing installations are handled: `apps/toly/src/legacy.rs` and `apps/toly/src/legacy/`, the profile manifest, backup and data root names in `toly-providers`, `LEGACY_APP_DIR_NAME`, the former project file name in `toly-store`, the installer notice and its test, the migration tests and documentation about migrating or about tayassu releases.
