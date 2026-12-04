![Pixel-art animation titled Toly: a large tan armadillo and three smaller teal, blue and purple ones walk through a dark forest](docs/assets/armadillos.gif)

[![CI](https://github.com/Lucas-BRT/toly/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Lucas-BRT/toly/actions/workflows/ci.yml?query=branch%3Amain)
[![Latest release](https://img.shields.io/github/v/release/Lucas-BRT/toly)](https://github.com/Lucas-BRT/toly/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)
[![Platform: Linux x86_64 and ARM64](https://img.shields.io/badge/platform-linux%20x86__64%20%7C%20arm64-lightgrey)](docs/getting-started.md#requirements)

toly keeps several subscription accounts of AI coding CLIs side by side on
Linux, tracks their quota and cooldowns, and runs the CLI with an account that is
available. It supports `agy` (Antigravity), `claude` (Claude Code), `codex`,
`copilot`, `opencode` and custom CLIs.

It is for people who legitimately hold more than one account, each with its own
usage limits, and do not want to log out and back in to switch.

<sub>The Toly mascot is the <a href="https://pt.wikipedia.org/wiki/Tatu-bola-do-nordeste">tatu-bola-do-nordeste</a>, the Brazilian three-banded armadillo (<i>Tolypeutes tricinctus</i>). In the dashboard, each account is one of them. Toly was formerly called tayassu: see <a href="docs/getting-started.md#coming-from-tayassu">migrating</a>.</sub>

## What it does

- Gives each account its own profile, so you can stay logged in to several.
  ([Some logins cannot be separated](docs/safety.md#what-is-not-separated).)
- Shows quota, cooldowns and login state in a table or a terminal dashboard.
- Picks an account by policy, with fallback chains and per-project preferences.
- Retries once on another account when it detects a rate limit.
- Runs agents and manages accounts, routing and settings from the
  dashboard.

How much quota information is available
[depends on the provider](docs/configuration.md#quota-sources).

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/Lucas-BRT/toly/main/install.sh | bash
```

This downloads the latest stable release into `~/.local/bin`, verifies its
SHA-256 checksum (falling back to a source build with `cargo` if no archive is
available), and configures shell tab completion without enabling provider
wrappers. Restart your shell afterwards.

If `~/.local/bin` is not in your `PATH` or tab completion needs repair, re-run
the same install command: when the requested version is already installed, it
skips re-downloading, prints shell-specific `PATH` instructions, and retries
`toly setup completion` while keeping provider wrappers opt-in.

To track rolling preview builds from `develop` instead of stable releases:

```bash
curl -fsSL https://raw.githubusercontent.com/Lucas-BRT/toly/main/install.sh |
  TOLY_CHANNEL=preview bash
```

See [getting started](docs/getting-started.md) for requirements, installer
variables, and building from source.

Coming from tayassu? [Migrate](docs/getting-started.md#coming-from-tayassu) after
installing: `tayassu update` cannot upgrade to Toly.

## Quick start

Day zero: bring your existing logins into isolated profiles, check quota, and
start your first agent. You need at least one supported CLI installed. The
examples below use Claude Code; replace `claude` with `agy`, `codex`, `copilot`,
or `opencode` as needed.

1. Bring existing logins into isolated profiles (your original files stay where
   they are):

   ```bash
   toly import --dry-run        # preview: changes nothing
   toly import                  # copy existing logins into isolated profiles
   ```

   If `import` prints `next: run toly login <id>`, run that command (Antigravity
   accounts always need this step).

2. Probe current state, inspect accounts, and verify your setup:

   ```bash
   toly probe                   # ask providers for current quota and login state
   toly ls                      # show accounts, quota, and cooldowns
   toly doctor                  # check binaries, shared links, and credential permissions
   ```

3. Preview routing and start your first agent:

   ```bash
   toly run claude --dry-run    # see which account would be picked (same as `toly where claude`)
   toly run claude              # start the agent with that profile
   ```

   In an interactive terminal, running `toly` alone opens the live dashboard
   (`toly dash`).

4. Add a second account for the same provider so toly can route and fail over
   between them:

   ```bash
   toly add claude claude-work  # creates an isolated profile and starts login
   ```

## First week (daily workflow and routing)

Once two or more accounts are working, settle into a low-friction routine:

- **Pick dashboard or CLI for the moment:** run `toly` for the interactive
  dashboard (overview, account management, and launching agents) or `toly ls`
  for a fast offline table in scripts and terminals.
- **Keep quota fresh in the background:** enable the optional `systemd --user`
  probe timer so quota windows stay current between sessions:

  ```bash
  toly auto probe              # probe now and enable the 15-minute background timer
  ```

  To inspect or customize the interval before enabling it, use
  `toly setup --interval-minutes <N>` (see
  [background probing](docs/advanced.md#background-probing)).
- **Tune routing per project or globally:** pin a repository to a specific
  account, fallback chain, or policy (`priority`, `most-quota`, `soonest-reset`)
  by writing `.toly.toml`, or set a global default policy:

  ```bash
  toly use claude-work                       # prefer one account in this repo
  toly use --chain claude-then-codex         # fall back across providers in this repo
  toly use --global --policy most-quota      # set the default selection policy
  ```

  See [routing policies](docs/advanced.md#routing-policies),
  [fallback chains](docs/advanced.md#fallback-chains), and
  [failover after a rate limit](docs/advanced.md#failover-after-a-rate-limit).
- **Resume work across accounts:** list or continue recent sessions from the
  current folder without remembering which account started them:

  ```bash
  toly resume --list           # list saved and active sessions for this folder
  toly resume --last           # resume the most recent session here
  ```
- **Opt in to shell wrappers (optional):** if you want typing `claude` or
  `codex` directly to go through `toly run`, enable wrappers explicitly:

  ```bash
  toly setup shell             # opt in to provider wrappers (bypass with `command claude`)
  ```

  See [shell integration](docs/advanced.md#shell-integration).

## First month (telemetry and maintenance)

Over longer stretches, use toly's local diagnostics and maintenance commands to
keep accounts healthy and understand usage patterns:

- **Inspect local token, cache, and context telemetry:** `toly telemetry` reads
  local session logs without making extra provider calls:

  ```bash
  toly telemetry               # overview across accounts
  toly telemetry --sessions    # per-session totals
  toly telemetry --report      # compare context windows and compaction triggers per model
  toly telemetry --group-by month
  ```
- **Tune autocompact and status-line output (optional):** configure
  `autocompact` (`native`, `observe`, or `adaptive`) and status-line metrics in
  global settings (`toly config ls` and `toly config set <key> <value>`). See
  [config](docs/commands.md#config) and
  [quota from Claude Code sessions](docs/everyday-use.md#quota-from-claude-code-sessions).
- **Run periodic health checks:** `toly doctor` (or `toly doctor --strict`)
  checks binaries, shared links, orphaned profiles, and credential permissions.
- **Keep toly and provider CLIs updated:**

  ```bash
  toly update --check          # check for a newer toly release
  toly update                  # download, verify SHA-256, and replace the binary
  toly providers update --dry-run
  toly providers update        # run supported provider CLIs' own updaters
  ```

  (`toly providers update` runs the updaters for `agy`, `claude`, `copilot`, and
  `opencode`; update Codex or custom CLIs the way you installed them.)
- **Pause or retire accounts cleanly:** use `toly disable <id>` and
  `toly enable <id>` to temporarily pause routing without touching credentials,
  or `toly rm <id>` to unregister while keeping the profile on disk. Add
  `--purge` only when you intentionally want to delete stored credentials (see
  [Safety](#safety)).

## Documentation

The [documentation index](docs/README.md) links everything.

| Page                                             | Contents                                                       |
| ------------------------------------------------ | -------------------------------------------------------------- |
| [Getting started](docs/getting-started.md)       | Install and first run.                                         |
| [Everyday use](docs/everyday-use.md)             | Accounts, quota, dashboard, update, uninstall.                 |
| [Advanced use](docs/advanced.md)                 | Routing, chains, failover, background probing, shell wrappers. |
| [Command reference](docs/commands.md)            | Every command and flag.                                        |
| [Configuration and files](docs/configuration.md) | Settings, variables, paths, quota sources.                     |
| [Troubleshooting](docs/troubleshooting.md)       | Common problems.                                               |
| [Safety](docs/safety.md)                         | Isolation limits and destructive commands.                     |

The pages follow `develop`, where behaviour that is not in the latest release is
marked **Unreleased**.

## Safety

- **Profiles separate accounts; they are not a sandbox.** An agent runs as your
  user, and [some of your settings and tooling are
  shared](docs/safety.md#what-is-shared) with each profile. New
  accounts share only a per-provider list;
  [older accounts](docs/safety.md#older-accounts), and tayassu 0.6.x, can share logins
  with your home.
- `toly rm <id> --purge` deletes that account's profile, without
  confirmation.
- `toly uninstall --purge` deletes **all** profiles and credentials.
  It is refused while a `toly run` session is live; tayassu 0.6.1
  did not check. [Not every process is
  tracked](docs/everyday-use.md#uninstall).
- `toly import --move-auth` deletes
  [files from your real home](docs/safety.md#import---move-auth).

Read the [safety notes](docs/safety.md) before using these.

## Contributing

Open pull requests against `develop`. See [development](docs/development.md) for
checks, layout and releases, and [AGENTS.md](AGENTS.md) for project conventions.
