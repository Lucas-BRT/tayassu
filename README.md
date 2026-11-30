# tayassu

[![CI](https://github.com/Lucas-BRT/tayassu/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Lucas-BRT/tayassu/actions/workflows/ci.yml?query=branch%3Amain)
[![Latest release](https://img.shields.io/github/v/release/Lucas-BRT/tayassu)](https://github.com/Lucas-BRT/tayassu/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)
[![Platform: Linux x86_64 and ARM64](https://img.shields.io/badge/platform-linux%20x86__64%20%7C%20arm64-lightgrey)](docs/getting-started.md#requirements)

tayassu keeps several subscription accounts of AI coding CLIs side by side on
Linux, tracks their quota and cooldowns, and runs the CLI with an account that is
available. It supports `agy` (Antigravity), `claude` (Claude Code), `codex`,
`copilot`, `opencode` and custom CLIs.

It is for people who legitimately hold more than one account, each with its own
usage limits, and do not want to log out and back in to switch.

![Pixel-art animation titled Toly, the planned new name of tayassu: a large tan armadillo and three smaller teal, blue and purple ones walk through a dark forest](docs/assets/armadillos.gif)

<sub>Toly is the planned new name and interface. This is a preview of its mascot: the current CLI is still tayassu and does not look like this.</sub>

## What it does

- Gives each account its own profile, so you can stay logged in to several.
  ([Some logins cannot be separated](docs/safety.md#what-is-not-separated).)
- Shows quota, cooldowns and login state in a table or a terminal dashboard.
- Picks an account by policy, with fallback chains and per-project preferences.
- Retries once on another account when it detects a rate limit.

How much quota information is available
[depends on the provider](docs/configuration.md#quota-sources).

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/Lucas-BRT/tayassu/main/install.sh | bash
```

This installs the latest release into `~/.local/bin` after verifying its
checksum, and sets up tab completion. Restart your shell afterwards. See
[getting started](docs/getting-started.md) for requirements, options and building
from source.

## Quick start

You need at least one supported CLI installed. This example uses Claude Code.

```bash
tayassu import --dry-run        # preview: changes nothing
tayassu import                  # copy existing logins into isolated profiles
```

If `import` prints `next: run tayassu login <id>`, run that command. Then:

```bash
tayassu probe                   # ask the providers for their current state
tayassu ls                      # show accounts, quota and cooldowns
tayassu run claude --dry-run    # see which account would be used
tayassu run claude              # start the agent
```

To add another account of the same provider:

```bash
tayassu add claude claude-work  # creates the profile and starts the login
```

## Documentation

The [documentation index](docs/README.md) links everything.

| Page | Contents |
| --- | --- |
| [Getting started](docs/getting-started.md) | Install and first run. |
| [Everyday use](docs/everyday-use.md) | Accounts, quota, dashboard, update, uninstall. |
| [Advanced use](docs/advanced.md) | Routing, chains, failover, background probing, shell wrappers. |
| [Command reference](docs/commands.md) | Every command and flag. |
| [Configuration and files](docs/configuration.md) | Settings, variables, paths, quota sources. |
| [Troubleshooting](docs/troubleshooting.md) | Common problems. |
| [Safety](docs/safety.md) | Isolation limits and destructive commands. |

The pages follow `develop` and mark **Unreleased** behaviour.

## Safety

- **Profiles separate accounts; they are not a sandbox.** An agent runs as your
  user, and [some of your settings and tooling are
  shared](docs/safety.md#what-is-shared) with each profile. **Unreleased:** new
  accounts share only a per-provider list;
  [older accounts](docs/safety.md#older-accounts), and 0.6.x, can share logins
  with your home.
- `tayassu rm <id> --purge` deletes that account's profile, without
  confirmation.
- `tayassu uninstall --purge` deletes **all** profiles and credentials.
  **Unreleased:** it is refused while a `tayassu run` session is live; 0.6.1
  does not check. [Not every process is
  tracked](docs/everyday-use.md#uninstall).
- `tayassu import --move-auth` deletes
  [files from your real home](docs/safety.md#import---move-auth).

Read the [safety notes](docs/safety.md) before using these.

## Contributing

Open pull requests against `develop`. See [development](docs/development.md) for
checks, layout and releases, and [AGENTS.md](AGENTS.md) for project conventions.
