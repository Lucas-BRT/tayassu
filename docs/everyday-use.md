# Everyday use

Short recipes for common tasks. Account ids such as `claude-work` are
placeholders. For every flag, see the [command reference](commands.md).

- [Add an account](#add-an-account)
- [Connect two accounts from the same provider](#connect-two-accounts-from-the-same-provider)
- [Sign in again](#sign-in-again)
- [Read the account table](#read-the-account-table)
- [Refresh quota](#refresh-quota)
- [Use the dashboard](#use-the-dashboard)
- [Run an agent](#run-an-agent)
- [Pause, edit or remove an account](#pause-edit-or-remove-an-account)
- [Update](#update)
- [Uninstall](#uninstall)

## Add an account

```bash
tayassu add claude claude-work --label "Work plan" --priority 10
```

This creates an isolated profile with no login, saves the account and starts the
provider's login. It does not copy your host credentials. **Unreleased:** only
[selected entries](safety.md#what-is-shared) such as skills, MCP configuration
and developer tooling come from your home. Some logins
[cannot be separated](safety.md#what-is-not-separated). Without an id, the
account is named `claude`, then `claude-2`, and so on. A lower priority number is
preferred (default 50).

Add `--no-login` to register now and run `tayassu login claude-work` later.

> **Warning:** if you removed an account without `--purge` and add the same id
> again for the same provider, `add` deletes the login files left in that profile
> so that the new account starts logged out.

## Connect two accounts from the same provider

```bash
tayassu add claude claude-personal
tayassu add claude claude-work
tayassu ls claude
```

Sign in with a different subscription in each login flow. Check which identity an
account uses in the provider's own interface:

```bash
tayassu run claude claude-work
```

The same steps work for the other built-in providers. For Antigravity, each
profile asks for its own Google sign-in, and the active identity appears in the
Antigravity banner.

## Sign in again

```bash
tayassu login claude-work
```

If an account is known to need authentication and you start it with `run` from a
terminal, tayassu starts the login first.

## Read the account table

```bash
tayassu              # same as `tayassu ls`
tayassu ls claude
tayassu ls --json
```

| `STATE` | Meaning |
| --- | --- |
| `READY` | Nothing recorded blocks the default quota bucket. It also appears for accounts never probed, or when only a sub-model is blocked. |
| `COOLDOWN (…)` | Blocked until the countdown ends. |
| `EXHAUSTED` | A recorded quota window has nothing left. |
| `AUTH` | The last probe said a login is needed. |
| `ERROR` | The last probe failed for another reason. |
| `DISABLED` | Excluded from automatic routing. |

`LOGIN` is `ok`, `required` or `unverified`.

| Quota text | Meaning |
| --- | --- |
| `43%` | Measured less than 15 minutes ago. |
| `~43%` | Older measurement. |
| `reset✓` | The recorded reset time has passed, so the quota is presumed restored. |
| `unknown` | The table has no percentage to show. |
| `(stale)` | The last probe failed; this is the previous value. |

A failed probe does not discard the cached quota. When the last probe failed,
`ls` prints the reason and a suggested next command under the account. How much
each provider reports is listed under
[quota sources](configuration.md#quota-sources).

## Refresh quota

```bash
tayassu probe                # every enabled account
tayassu probe claude         # enabled accounts of one provider
tayassu probe claude-work    # one account
```

Accounts are probed in parallel.

**Unreleased:** each result is saved and printed as soon as its provider answers,
so lines follow completion order, not configuration order. If one result cannot
be saved, the others are still saved and the command fails at the end. `Ctrl-C`
keeps the results already printed, and probes stopped by it are not recorded as
account failures.

## Use the dashboard

```bash
tayassu dash
```

| Key | Action |
| --- | --- |
| `j` / `k` or arrows | Select an account. |
| `p` | Cycle the provider filter. |
| `s` | Cycle the sort order: configuration, priority, provider, state. |
| `f` | Cycle the filter: all, problems, ready. |
| `m` | Switch between quota windows and models. |
| `g` | Cycle the model scope. |
| `Home` / `End` | **Unreleased.** Select the first or last account. |
| `?` | **Unreleased.** Show or close the list of keys. |
| `PgUp` / `PgDn` | Page through the details of the selected account. |
| `r` | Probe every account, including disabled ones. |
| `c` | Clear all cooldowns of the selected account. |
| `q`, `Esc`, `Ctrl-C` | Quit. With the list of keys open, `q` and `Esc` only close it. |

**Unreleased:** the dashboard needs a terminal of at least 80x24 and shows a notice
below that. It uses the Mata theme, dark or light according to the
[`theme` setting](configuration.md#top-level-keys). It uses 256 colours when the
terminal does not announce 24-bit colour, and none when `NO_COLOR` is set. It
needs no special font. `animations` controls the mascot, and `mouse` lets the
wheel move the selection.

**Unreleased:** during a probe, each account is refreshed as soon as its provider
answers, and the footer shows how many have finished.

## Run an agent

```bash
tayassu run claude                                # let tayassu pick the account
tayassu run claude -- "explain this repository"   # arguments for the CLI go after --
tayassu run claude-work                           # a specific account
tayassu run claude claude-work                    # the same, naming the provider
tayassu run claude --dry-run                      # explain the choice, start nothing
tayassu where claude                              # the same explanation
```

`r` and `x` are short aliases of `run`. How an account is chosen is described in
[routing](advanced.md#how-an-account-is-chosen). When the provider CLI exits with
an error, `tayassu run` exits with the same status (unless
[failover](advanced.md#failover-after-a-rate-limit) starts another account).

## Pause, edit or remove an account

```bash
tayassu disable claude-work        # keep it, but skip it in automatic routing
tayassu enable claude-work
tayassu edit claude-work --label "Work" --priority 5
```

`tayassu run claude-work` still starts a disabled account, because naming it
overrides routing.

### Removing an account

> **Warning:** `--purge` permanently deletes the account's profile directory,
> including its login and anything the provider CLI stored there, such as session
> history.

```bash
tayassu rm claude-work             # forget the account, keep the profile files
tayassu rm claude-work --purge     # or: forget it and delete the profile directory
```

Run only one of these two. There is no confirmation prompt. If you already
removed an account without `--purge`, `tayassu doctor` lists the leftover profile
as orphaned.

**Unreleased:** `rm`, with or without `--purge`, is refused while a
`tayassu run` session (including the shell wrappers) is using the account. Close
the agent first; there is no override flag. Records left by processes that have
exited do not block. In 0.6.1, `rm` does not check for sessions.

Even with that check, only `run` sessions are tracked. Before removing an
account, close these yourself: `tayassu login` (including the login started by
`add`), probes, a provider CLI started directly against the profile directory,
background processes an agent left behind, and an agent that outlived a killed
`tayassu` process.

## Update

```bash
tayassu update --check     # only report whether a newer release exists
tayassu update             # download, verify the SHA-256 checksum, replace the binary
```

`tayassu update` updates tayassu only. To run the provider CLIs' own updaters:

```bash
tayassu providers update --dry-run
tayassu providers update
```

If you use background probing, read
[updates and the probe timer](advanced.md#updates-and-the-probe-timer).

## Uninstall

```bash
tayassu uninstall --dry-run     # list what would be removed
tayassu uninstall               # remove shell hooks, systemd units and the binary
```

Configuration, state and profiles are kept. The command asks for confirmation;
`--yes` skips it.

> **Warning:** `tayassu uninstall --purge` also deletes the configuration, the
> state and **every account profile, with its credentials**. Close every agent
> first and read the [safety notes](safety.md#commands-that-delete-data).

**Unreleased:** `--purge` is refused while any `tayassu run` session (including
the shell wrappers) is live. The error names each affected account and nothing is
removed. `--yes` only skips the confirmation, and there is no override flag.
Records left by processes that have exited do not block. The check is repeated
after the confirmation, and a `run` started during the deletion does not launch
an agent. `uninstall` without `--purge` keeps your profiles and does not check.
In 0.6.1, `--purge` does not check for sessions.

The check has the same limits as the one in
[removing an account](#removing-an-account): close everything listed there
yourself, and do not start a `login` or a probe while purging.

Restart your shell afterwards to drop wrapper functions that are already loaded.
