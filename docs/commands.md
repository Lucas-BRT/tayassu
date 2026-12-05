# Command reference

`toly [COMMAND]`. Without a command it runs `dash` in an
interactive terminal and `ls` otherwise; tayassu 0.6.1 always ran `ls`. Every
command accepts
`-h`/`--help`; `-V`/`--version` prints the version.

Providers are `agy`, `claude`, `codex`, `copilot`, `opencode` and `custom`
(`antigravity`, `claude-code` and `github-copilot` are accepted aliases). Account
ids use ASCII letters, digits, `-` and `_`, up to 64 characters, and are stored in
lower case.

| Command | Purpose |
| --- | --- |
| [`ls`](#ls) | Show accounts, quota and cooldowns. |
| [`dash`](#dash) | Interactive dashboard. |
| [`probe`](#probe) | Refresh quota and login state. |
| [`add`](#add), [`import`](#import), [`login`](#login) | Create and authenticate accounts. |
| [`edit`, `enable`, `disable`](#edit-enable-disable), [`rm`](#rm) | Change or remove accounts. |
| [`run`](#run), [`where`](#where), [`auto`](#auto), [`use`](#use) | Route and start agents. |
| [`setup`](#setup), [`activate`](#activate) | Probe timer, completion and wrappers. |
| [`config`](#config), [`cooldown`](#cooldown) | Settings and manual cooldowns. |
| [`doctor`](#doctor) | Diagnose problems. |
| [`update`](#update), [`providers update`](#providers-update), [`migrate`](#migrate), [`uninstall`](#uninstall) | Maintenance. |

## ls

`toly ls [PROVIDER] [--model <BUCKET>] [--list-models] [--json]`

| Option | Effect |
| --- | --- |
| `--model <BUCKET>` | Evaluate state and quota for one bucket. |
| `--list-models` | List discovered OpenCode models and their quota. Cannot be used with `--model`. |
| `--json` | Print accounts, statuses and quota windows as JSON. |

Reads saved data only. See
[reading the account table](everyday-use.md#read-the-account-table).

## dash

`toly dash` (alias `dashboard`), or just `toly` in an interactive terminal.
It opens on a home that can run
an agent or log an account in. Screens and keys are described in
[everyday use](everyday-use.md#use-the-dashboard).

## probe

`toly probe [ACCOUNT|PROVIDER] [--notify]`

Without a target, probes every enabled account. A provider name selects its
enabled accounts; an account id selects that account even if disabled. `--notify`
uses `notify-send` when a previously recorded cooldown has cleared.

Results are saved and printed one by one as they finish.

## add

`toly add <PROVIDER> [ID] [options]`

| Option | Default | Effect |
| --- | --- | --- |
| `--label <TEXT>` | `<provider> (<id>)` | Label shown in tables. |
| `--priority <0-255>` | `50` | Lower is preferred. |
| `--binary <BINARY>` | provider's command | Executable name or path to run for this account. |
| `--isolate-tools` | off | [Turn off the default sharing](safety.md#isolating-tooling) of your tools with this account. |
| `--isolate-keyring` | off | [Block desktop keyring / D-Bus access](safety.md#what-is-not-separated) (`DBUS_SESSION_BUS_ADDRESS=disabled:` and stripped `GNOME_KEYRING_CONTROL`). |
| `--share <PATH>` | none | Also link this path, relative to your home, into the profile; repeatable. For `agy` and `opencode`. |
| `--replace-login` | off | Delete the login saved in a profile folder left from before under this name. |
| `--no-login` | off | Do not start the login. |

The account is created with `sharing = "allowlist"`: it
[shares your tools](safety.md#what-is-shared) and needs its own provider login. For providers where toly
[cannot separate every login](safety.md#what-is-not-separated), `add` prints a
note.

Fails if the id exists. It also fails when the profile directory
for this provider and id, left from before, holds a login, unless
`--replace-login` is given to delete it. Version 0.6.1 and earlier delete such a
login without asking.

## import

`toly import [options]` (alias `discover`)

Looks for the built-in provider CLIs on `PATH`, in `~/.local/bin` and in
`~/.opencode/bin`, and creates `<provider>-host` accounts. Accounts that already
exist are skipped.

| Option | Default | Effect |
| --- | --- | --- |
| `--provider <P>` | all found | Import only this provider; repeatable. |
| `--exclude <P>` | none | Skip this provider; repeatable. |
| `--dry-run` | off | Show the plan and change nothing. |
| `--refresh` | off | Copy files again for accounts already registered, overwriting the copies in the profile. |
| `--move-auth` | off | Delete certain host files after copying. **Read the [warning](safety.md#import---move-auth) first.** |
| `--replace-login` | off | Write over a login saved in a profile folder left from an earlier account. |
| `--priority <0-255>` | `50` | Priority for newly created accounts. |

A CLI whose account was removed without `--purge`, so that its
profile still holds a login, is skipped unless `--replace-login` is given.
`--dry-run` says so too. Version 0.6.1 and earlier write over that login without
asking.

## login

`toly login <ID>`

Starts the provider's login inside the account profile, then probes the account.

## edit, enable, disable

- `toly edit <ID> [--label <TEXT>] [--priority <0-255>]`; at least one option
  is required.
- `toly enable <ID>` and `toly disable <ID>` include or exclude the account
  from automatic routing.

## rm

`toly rm <ID> [--purge]`

Removes the account from the configuration and state. Without `--purge`, the
profile directory is kept; with it, the directory is deleted. No confirmation is
asked.

Refused while the account has a live `toly run` session. See
[removing an account](everyday-use.md#removing-an-account) for what is not
tracked.

## run

`toly run [PROVIDER|ACCOUNT] [ACCOUNT] [options] [-- ARGS...]`
(aliases `r`, `x`)

| Option | Default | Effect |
| --- | --- | --- |
| `--account <ID>` | routed | Use this account. |
| `--chain <NAME>` | project chain, if no provider is given | Use a [fallback chain](advanced.md#fallback-chains). |
| `--model <BUCKET>` | `default` | [Bucket](advanced.md#quota-buckets) whose limits are checked. |
| `--policy <NAME>` | project, then global | `priority`, `most-quota` or `soonest-reset`. |
| `--dry-run` | off | Explain the selection and do not start the agent. |
| `--require-quota` | off | Probe first and [require measured quota](advanced.md#requiring-measured-quota). Not with a named account. |
| `--no-failover` | failover on | Do not retry after a [rate limit](advanced.md#failover-after-a-rate-limit). Not with a named account. |
| `--autocompact <MODE>` | from config | Override autocompact mode (`native`, `observe`, `adaptive`) for this run. |

In `adaptive` mode, Toly requests live Codex compaction over the local app-server
control socket when BRT recommends it. Telemetry counts a successful trigger
only after Codex confirms compaction for the requested thread.

`ARGS` after `--` go to the provider CLI. Without a named account, you need a
provider, `--chain` or a project chain.

With `--require-quota`, quota is fetched again before every
failover launch.

## where

`toly where [PROVIDER|ACCOUNT] [ACCOUNT] [--account <ID>] [--chain <NAME>]
[--model <BUCKET>] [--policy <NAME>]`

The same explanation as `run --dry-run`.

## use

`toly use [ACCOUNT] [--chain <NAME>] [--policy <POLICY>] [--global]`

Writes [per-project settings](advanced.md#per-project-settings). At least one of
account, `--chain` or `--policy` is required. `--global` writes the policy to
`config.toml` and accepts only `--policy`.

## auto

- `toly auto run [--chain <CHAIN>] [--dry-run] [-- ARGS...]`: start an agent on
  a target with measured quota. **No failover.** `--dry-run` uses the last
  recorded quota. See [automatic routing](advanced.md#automatic-routing).
- `toly auto probe`: probe all accounts and enable and start the probe timer.
  If no units exist, they are created with a 15-minute interval.

## setup

`toly setup [--interval-minutes <N>] [--no-systemd]`

Writes the probe service and timer; it does not enable the timer. The interval
is at least 1 and defaults to `15` **every time the flag is omitted**.

- `toly setup shell`: add provider wrappers and completion to shell startup
  files.
- `toly setup completion`: add or repair completion only.

See [background probing](advanced.md#background-probing) and
[shell integration](advanced.md#shell-integration).

## activate

`toly activate <bash|zsh|fish> [--provider <PROVIDER>]... [--no-failover]`

Prints wrapper functions and completion code to standard output.

## config

| Command | Effect |
| --- | --- |
| `toly config ls` | List settings. |
| `toly config get <KEY>` | Print one. |
| `toly config set <KEY> <VALUE>` | Change one. |

Keys: `default-policy` (`priority`, `most-quota`, `soonest-reset`),
`autocompact` (`native`, `observe`, `adaptive`), and
`update-check` (`on`/`off`; also `true`/`false`, `yes`/`no`, `1`/`0`).
`statusline-enabled` (`on`/`off`), `statusline-direction` (`remaining`/`used`),
`statusline-style` (`percent`/`ascii`/`blocks`/`compact`),
`statusline-color` (`mascot`/`theme`/`fixed`/`none`),
`statusline-reset` (`on`/`off`), and per-provider switches
`statusline-agy`, `statusline-claude`, `statusline-codex`, `statusline-opencode`
control the unified status bar; see
[quota from Claude Code sessions](everyday-use.md#quota-from-claude-code-sessions)
and [from agy sessions](everyday-use.md#quota-from-agy-sessions).
`statusline-telemetry` (`on`/`off`) appends readable live `cache` and `context`
telemetry from the active session, tuned by
`statusline-telemetry-detail` (`compact`, `standard`, `full` for `+ turns` and `cost`)
and `statusline-telemetry-style` (`inherit`, `percent`, `ascii`, `blocks`, `compact`).
Advanced explicit opt-ins stay off by default:
`statusline-compact-diagnostics` (`on`/`off`, cache state and suppression reasons),
`statusline-compact-savings` (`on`/`off`, qualified `est. ~...` savings),
`statusline-compact-break-even` (`on`/`off`, `break-even ~... turns`),
`statusline-metric-tokens` (`inherit`/`on`/`off`, token breakdown), and
`statusline-metric-ttft` (`inherit`/`on`/`off`, TTFT latency diagnostic).
Per-metric overrides (`inherit`/`on`/`off` plus `*-style`) also cover
`statusline-metric-hit` (alias `statusline-metric-cache`),
`statusline-metric-ctx` (alias `statusline-metric-context`),
`statusline-metric-cost`, `statusline-metric-turns`, and
`statusline-metric-compact-warning` (alias `statusline-metric-compact-advice`),
which defaults to plain actionable advice backed by conservative evidence when
`autocompact` is `observe` or `adaptive`.

`adaptive` lets Codex and Claude Code compact natively. Toly can pass a
calibrated threshold when a launch has enough confirmed post-compaction
readings for the same model, CLI version, and context window. User thresholds
and already-loaded Codex sessions take precedence. Antigravity, Copilot CLI,
and OpenCode use their native thresholds. `observe` records advice and leaves
the provider configuration to the user.

## telemetry

`toly telemetry [--account <ID>] [--sessions] [--session <PREFIX>] [--history] [--report] [--group-by <DIM>] [--limit <N>] [--json]`

Reads local token, cache-hit, context-occupancy, and compaction telemetry
across accounts (`--sessions` lists per-session totals; `--session <PREFIX>`
prints turn-by-turn history and BRT compaction advice when `autocompact` is
`observe` or `adaptive`; `--history` shows stored history in `telemetry.json`;
`--report` compares theoretical vs. observed windows, session turn medians,
and BRT compaction triggers per model; `--group-by <provider|account|model|day|month|mode>`
aggregates captured tokens, cost, and cache/BRT savings by dimension).

## cooldown

Hidden from `toly --help`.

- `toly cooldown ls`
- `toly cooldown set <ID> [--minutes <N>] [--model <BUCKET>] [--reason <TEXT>]`
  (defaults: `300`, `default`, `manual`)
- `toly cooldown clear <ID> [--model <BUCKET>]`

## doctor

`toly doctor [--strict]`

Checks that each account's executable exists, that configured shared links are
safe and not broken, and that known credential files are not accessible to other
users. It also reports entries moved aside by home mirroring and orphaned
profiles. It warns about each
[older account](safety.md#older-accounts), so `--strict` fails while one
exists. It exits non-zero on errors; with `--strict`, on warnings too. It does
not probe providers.

## update

`toly update [--check] [--version <VERSION>] [--pre] [--dry-run]`

| Option | Effect |
| --- | --- |
| `--check` | Report whether a newer release exists. |
| `--version <VERSION>` | Install that release tag, including an older one. |
| `--pre` | Consider pre-releases. |
| `--dry-run` | Show what would be updated without replacing the binary. |

The download is verified against its SHA-256 checksum before the binary is
replaced. Binaries installed by Cargo are not replaced. Installed shell wrappers
and probe units are refreshed afterwards; see
[updates and the probe timer](advanced.md#updates-and-the-probe-timer).

Set `TOLY_MIRROR_URL` to a release mirror base URL to try its archive first in
`install.sh` and `toly update`. Both use GitHub release metadata and checksums.
If the mirror request fails or its archive differs from the selected GitHub
release, they download the archive from GitHub.

## providers update

`toly providers update [PROVIDER] [--dry-run]`

Runs each installed CLI's own updater with your real home directory: `agy
update`, `claude update`, `copilot update` and `opencode upgrade`, including the
executables set as `binary_override`. toly has no updater command for Codex or
custom CLIs; update them the way you installed them.

## migrate

`toly migrate [--dry-run] [-y|--yes]`

Moves the data of tayassu, the former name, and replaces its
probe timer and shell hooks. See
[coming from tayassu](getting-started.md#coming-from-tayassu).

## uninstall

`toly uninstall [--dry-run] [-y|--yes] [--purge]`

Removes shell hooks, completion, probe units and the binary. `--purge` also
deletes all configuration, state and profiles. It asks for confirmation unless
`--yes` is given.

`--purge` is refused while any account has a live `toly run`
session, even with `--yes`. In tayassu 0.6.1 it does not check. See
[uninstall](everyday-use.md#uninstall) for what is not tracked.
