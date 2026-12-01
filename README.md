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
- **Unreleased:** runs agents and manages accounts, routing and settings from the
  dashboard.

How much quota information is available
[depends on the provider](docs/configuration.md#quota-sources).

## Install

There is no release under the Toly name yet, so build it from source. You need
`cargo` and [`just`](https://github.com/casey/just); the code described here is on
the `develop` branch:

```bash
git clone --branch develop https://github.com/Lucas-BRT/toly.git
cd toly
just install
```

`just` alone lists the other recipes. See
[getting started](docs/getting-started.md) for requirements and for building
without `just`.

> **The install script does not install Toly yet.** The one on the `main` branch
> installs the latest release, which is still tayassu 0.6.1.

## Quick start

You need at least one supported CLI installed. This example uses Claude Code.

**Unreleased:** in a terminal, `toly` alone opens the dashboard.

```bash
toly import --dry-run        # preview: changes nothing
toly import                  # copy existing logins into isolated profiles
```

If `import` prints `next: run toly login <id>`, run that command. Then:

```bash
toly probe                   # ask the providers for their current state
toly ls                      # show accounts, quota and cooldowns
toly run claude --dry-run    # see which account would be used
toly run claude              # start the agent
```

To add another account of the same provider:

```bash
toly add claude claude-work  # creates the profile and starts the login
```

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

The pages follow `develop` and mark **Unreleased** behaviour.

## Safety

- **Profiles separate accounts; they are not a sandbox.** An agent runs as your
  user, and [some of your settings and tooling are
  shared](docs/safety.md#what-is-shared) with each profile. **Unreleased:** new
  accounts share only a per-provider list;
  [older accounts](docs/safety.md#older-accounts), and tayassu 0.6.x, can share logins
  with your home.
- `toly rm <id> --purge` deletes that account's profile, without
  confirmation.
- `toly uninstall --purge` deletes **all** profiles and credentials.
  **Unreleased:** it is refused while a `toly run` session is live; tayassu 0.6.1
  did not check. [Not every process is
  tracked](docs/everyday-use.md#uninstall).
- `toly import --move-auth` deletes
  [files from your real home](docs/safety.md#import---move-auth).

Read the [safety notes](docs/safety.md) before using these.

## Contributing

Open pull requests against `develop`. See [development](docs/development.md) for
checks, layout and releases, and [AGENTS.md](AGENTS.md) for project conventions.
