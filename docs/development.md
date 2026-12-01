# Development

Project conventions, including the Git flow and Rust rules, are in
[AGENTS.md](../AGENTS.md). Open pull requests against `develop`.

## Setup and checks

The Rust toolchain is pinned in [rust-toolchain.toml](../rust-toolchain.toml).
Tests use [cargo-nextest](https://nexte.st/).

```bash
git config core.hooksPath .githooks
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo nextest run --locked --workspace
```

CI also runs `shellcheck` on the installer and packaging scripts, and
`bash tools/test-install.sh`.

## Workspace layout

| Path | Contents |
| --- | --- |
| `apps/toly` | Command-line application. |
| `crates/toly-core` | Domain model, cooldown tracking and account selection. |
| `crates/toly-macros` | Derive macro used by the domain types. |
| `crates/toly-mascot` | The armadillo mascot: sprites, colours, animation and the widget the dashboard draws. |
| `crates/toly-providers` | Provider adapters, their optional capabilities, and Linux profile isolation. |
| `crates/toly-store` | Configuration, state and XDG paths. |
| `crates/toly-usage` | Reading how much of each account's plan is left. |
| `tools` | Packaging, installer tests and asset generators. |
| `tools/mascot-preview` | Developer-only preview of the mascot, never shipped. See [AGENTS.md](../AGENTS.md#mascot-preview) to run it. |

## Screen snapshots

Whole dashboard screens are compared with the text files in
`apps/toly/src/tui/snapshots/`. After an intended change, rewrite them and
review the difference:

```bash
UPDATE_SNAPSHOTS=1 cargo nextest run --locked -p toly snapshots
```

## Documentation

User documentation lives in [docs](README.md). Check flags against the `--help`
output of a binary built from your branch, and mark behaviour that is not in the
latest release as **Unreleased**. At release time, remove those marks, update
the version in the [documentation index](README.md#versions), and, for the first
release under the Toly name, drop the notes in the
[README](../README.md#install), [getting started](getting-started.md#install) and
[troubleshooting](troubleshooting.md#updates) that say the install script and the
default branch are still tayassu.

The README animation is generated, not edited by hand. It needs Python 3 and
`ffmpeg`:

```bash
tools/generate-mascot-gif.py
```

## CI

CI runs for pushes to `develop` and `main` and for pull requests against them.
A draft pull request skips its jobs; marking it ready runs them. GitHub counts a
skipped job as a passed required check, so before merging, wait until the run that
started when the pull request became ready has finished. A branch pushed without a
pull request runs nothing.

## Releases

After promoting `develop` to `main` through a pull request, tag the release
commit. The tag must match the workspace version in `Cargo.toml`, and the lockfile
must be up to date. The tag workflow reruns CI, builds and smoke-tests Linux
binaries for x86_64 and ARM64, then publishes both archives with their SHA-256
checksums to GitHub Releases.
