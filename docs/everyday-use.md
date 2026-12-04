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
toly add claude claude-work --label "Work plan" --priority 10
```

This creates an isolated profile with no login, saves the account and starts the
provider's login. It does not copy your host credentials. Only
[selected entries](safety.md#what-is-shared) such as skills, MCP configuration
and developer tooling come from your home. Some logins
[cannot be separated](safety.md#what-is-not-separated). Without an id, the
account is named `claude`, then `claude-2`, and so on. A lower priority number is
preferred (default 50).

Add `--no-login` to register now and run `toly login claude-work` later.

In the dashboard, press `a` on the accounts screens, or choose
"Add an account" (`/add`) on the home. Everything has a default: choose the
provider with the arrows and press `enter`. `tab` or the up and down arrows change
line, and `esc` cancels. A `custom` account also asks for its login paths and
binary; label, priority, binary and extra paths are under "advanced". The account
is signed in right after, unless you set "log in" to "later". It does what
`toly add` does: when the name has a login left from a removed account, nothing is
added until you pick another name or change the "old login" line to delete it.

To reuse a login that a CLI already has, [import it](getting-started.md#bring-in-your-existing-logins)
instead.

To import in the dashboard, press `i` on the accounts screens, or
choose `/import` on the home. It lists the installed CLIs: mark them with `space`
and press `enter`. Those that bring a login start marked. One that would write over
a login left in a kept profile says so and starts unmarked; marking it writes over
that login. Otherwise it imports as `toly import` does, keeping the original
logins; `--refresh` and `--move-auth` are only on the command line.

> **Warning:** if you removed an account without `--purge`, its login stays in the
> profile. Adding the same id again for the same provider is
> refused unless you pass `--replace-login`, which deletes that login so that the
> new account starts logged out. Version 0.6.1 and earlier delete it without
> asking.

## Connect two accounts from the same provider

```bash
toly add claude claude-personal
toly add claude claude-work
toly ls claude
```

Sign in with a different subscription in each login flow. Check which identity an
account uses in the provider's own interface:

```bash
toly run claude claude-work
```

The same steps work for the other built-in providers. For Antigravity, each
profile asks for its own Google sign-in, and the active identity appears in the
Antigravity banner.

## Sign in again

```bash
toly login claude-work
```

If an account is known to need authentication and you start it with `run` from a
terminal, toly starts the login first.

## Read the account table

```bash
toly              # same as `toly ls`
toly ls claude
toly ls --json
```

| `STATE` | Meaning |
| --- | --- |
| `READY` | Nothing recorded blocks the default quota bucket. It also appears for accounts never probed, or when only a sub-model is blocked. |
| `COOLDOWN (<time left>)` | Blocked until the countdown ends. |
| `EXHAUSTED` | A recorded quota window has nothing left. |
| `AUTH` | The last probe said a login is needed. |
| `ERROR` | The last probe failed for another reason. |
| `DISABLED` | Excluded from automatic routing. |

`LOGIN` is `ok`, `required` or `unverified`.

| Quota text | Meaning |
| --- | --- |
| `43%` | Measured less than 15 minutes ago. |
| `~43%` | Older measurement. |
| `reset` | The recorded reset time has passed, so the quota is presumed restored. tayassu 0.6.1 followed it with a check mark. |
| `unknown` | The table has no percentage to show. |
| `(stale)` | The last probe failed; this is the previous value. |

A failed probe does not discard the cached quota. When the last probe failed,
`ls` prints the reason and a suggested next command under the account. How much
each provider reports is listed under
[quota sources](configuration.md#quota-sources).

## Refresh quota

```bash
toly probe                # every enabled account
toly probe claude         # enabled accounts of one provider
toly probe claude-work    # one account
```

Accounts are probed in parallel.

Each result is saved and printed as soon as its provider answers,
so lines follow completion order, not configuration order. If one result cannot
be saved, the others are still saved and the command fails at the end. `Ctrl-C`
keeps the results already printed, and probes stopped by it are not recorded as
account failures.

## Use the dashboard

```bash
toly            # or toly dash
```

Without a command, `toly` opens the dashboard when standard input
and output are a terminal (and `TERM` is not `dumb`). In a pipe or a script it
lists the accounts, as `toly ls` does.

It opens on the [home](#home). The account table described after
it is reached from there.

### Home

With full motion, ready armadillos take a few steps on arrival and then settle.
Each enabled account is one armadillo. The first account you connected is the main
one and always stays; the others show five at a time. Its posture gives the
state: open is ready, a ball is cooling down or out of quota, peeking needs a
login, trotting is being probed. Under it are the account's name and, only when
it needs attention, the state in words.

`h` / `l` or left / right select an armadillo, marked by a bar under it, and the
page follows. The line below shows its name, provider, state and quota; `<` and
`>` beside it mean there are more pages.

- **The selection starts on the recommended account** and follows it. There the
  suggestions are the general ones described below.
- **On any other account** the lines are about it: run its agent on that account,
  which never fails over, or log it in; then its details, the run options aimed
  at it, probe and accounts. `Esc` goes back to the recommendation.

The balloon names one problem at a time: a login, then a failed probe, then quota
running out, then a newer release. Under the prompt are up to four suggestions.
The first one runs the recommended agent when an account is ready for it, and
otherwise offers the fix.

- **The recommended agent** is the project's fallback chain, when `.toly.toml`
  sets one. Otherwise it is the first of: providers the project pins an account
  for, providers already run in this directory, and the rest, each in the order
  you connected the accounts. The account is the one
  [`toly where`](#run-an-agent) names for that agent.
- **Running an agent or logging in** gives the whole terminal to the same
  `toly run <provider>` (or `--chain <name>`) and `toly login <id>` you would
  type. The dashboard comes back when the command ends. See
  [Running from the dashboard](#running-from-the-dashboard).

| Key | Action |
| --- | --- |
| `j` / `k` or up / down | Choose a line. |
| `Enter` | Do the chosen line. |
| `o` | Run options, on the selected account when it is not the recommended one. |
| `h` / `l` or left / right | Select an account. |
| `/` | Open the command list. `Tab` completes a command. |
| Any other letter | Search accounts and actions. |
| `Tab` | Move to the prompt, to search for text starting with `h`, `j`, `k` or `l`. |
| `Esc` | Clear the prompt or a message, and go back to the recommended account. |
| `?` | Show or close the list of keys. |
| `Ctrl-C` | Quit. `/quit` does too. |

`/setup`, which the dashboard does not have, shows the command line that does the
same.

### Accounts

Choose **Accounts**, `/accounts`, or an account found by searching, which opens
its detail.

The list shows problems first. For each account it has the state, what is left of
the five hour and weekly quota, when each comes back, and how long ago it was
checked. A `~` marks an old reading. When a provider has several such windows, the
one of the whole account is shown, or else the one that limits most. The lines
under the list describe the selected account, with every quota bucket, active
cooldown and OpenRouter budget.

| Key | Action |
| --- | --- |
| `j` / `k` or arrows | Select an account. |
| `Home` / `End` | Select the first or last account. |
| `Enter` | Open the detail. |
| `l` | Log in, then come back to this screen. |
| `Space` | Enable or disable the account. This is saved at once. |
| `r` | Probe every account, including disabled ones, and show the progress. |
| `s` | Cycle the sort order: state, configuration, priority, provider. |
| `f` | Cycle the filter: all, problems, ready. |
| `p` | Cycle the provider filter. |
| `a` | [Add an account](#add-an-account). |
| `i` | [Import installed CLIs](#add-an-account). |
| `?` | Show or close the list of keys. |
| `q`, `Esc` | Go back to the home. |
| `Ctrl-C` | Quit. |

The detail shows the profile directory, what the account
[shares](safety.md), its quota windows, active cooldowns and the last probe
error. Its menu runs the agent on that account, as `toly run --account <id>`
does, logs in again, enables or disables it,
[edits](#pause-edit-or-remove-an-account) its label and priority, and
[removes](#removing-an-account) it.

| Key in the detail | Action |
| --- | --- |
| `j` / `k` and `Enter` | Choose from the menu. |
| `e` | Edit the label and priority. |
| `m` | Switch between quota windows and OpenCode models. |
| `g` | Cycle the model scope. |
| `PgUp` / `PgDn` | Page through the quota or model lines. |
| `Esc` | Go back to the list. |

### Running from the dashboard

`Enter` on a run line starts it with the defaults. `o`, with the focus on the
list, opens the options first, on the agent of the selected line or on the
recommended one:

| Line | Choices |
| --- | --- |
| Agent | Providers with an enabled account. |
| Target | Automatic routing, one account, or a fallback chain from `config.toml`. |
| Model | The default bucket, or another one measured on those accounts. |
| Policy | The default, shown with where it comes from, or one policy for this run. |
| Arguments | Passed to the agent, quoted as in a shell. `Ctrl-U` clears the line. |
| Failover, Quota | The same as leaving out `--no-failover` and adding `--require-quota`. |

Lines that do not apply to the target say why. The screen shows the account that
would run and the `toly run` command that asks for the same run. **Dry run** shows
what `--dry-run` prints: the account and why, the skipped accounts, the
executable, environment and arguments. It fetches, writes and launches nothing,
so with required quota it uses the last recorded measurement.

A short handoff screen names the agent and the account, unless animations are off.
The agent then has the terminal exactly as with `toly run`, and `Ctrl-C` goes to
it without closing the dashboard.

When the agent stops at a usage limit and another account can take over, the
dashboard counts down 3 seconds before starting it again with the same arguments.
It is a new run of the agent, not a continued conversation. `Esc` stops it;
`Ctrl-C` does too. Other keys do nothing. Accounts named explicitly and resumed
conversations never fail over, as on the command line.

Every run ends on a summary: how the agent exited and for how long it ran, the
accounts used, any cooldown, why nothing else was tried, and the quota of the last
account, which is read again while the summary is open. **Back to home** is
selected first, and `Esc` does the same. You can also run it again or open the
accounts. Output printed by the agent stays on the shell screen, which you see
after quitting.

The dashboard does not clear cooldowns; see
[manual cooldowns](advanced.md#manual-cooldowns) for the command.

The dashboard needs a terminal of at least 80x24 and shows a notice
below that. It uses the Mata theme, dark or light according to the
[`theme` setting](configuration.md#top-level-keys). It uses 256 colours when the
terminal does not announce 24-bit colour, and none when `NO_COLOR` is set. It
needs no special font. `animations` controls the armadillos, which stay still over
SSH unless you ask for movement, and `mouse` lets the wheel move the selection.

During a probe you ask for, each account is refreshed as soon as
its provider answers, and the dashboard shows how many have finished.

### Automatic refresh

While it is open, the dashboard probes each enabled account again
when its last reading gets old, so you do not have to press anything. This runs
the same probes as `toly probe`, one account at a time each, without a status
message. They wait while a probe you asked for is running, and no new one starts
while an agent has the terminal.

| Provider | Starting interval |
| --- | --- |
| `agy`, `codex`, `copilot`, `opencode` | 5 minutes |
| `claude` | 10 minutes |

The intervals are deliberately long, to reduce the chance of a provider
rejecting frequent requests. For a reading right away, choose Probe quotas, or
press `r` on the accounts screens. An account read recently, by any
command, is not read again when the dashboard opens. After a failed probe the
wait doubles each time, up to 30 minutes, and a success restores it. A failed
refresh is recorded like any failed probe: the last quota is kept.
[`[refresh]`](configuration.md#refresh) changes the intervals or turns this off.

### Quota from Claude Code sessions

Claude Code tells its status line how much of your plan is used.
toly can take that reading from the sessions it launches, which costs no extra
query. It is off by default:

```bash
toly config set statusline-enabled on
```

With it on, `toly run` passes `--settings` to `claude` with a status line that
runs toly, for that session only. No file of yours is changed.

- Your own status line still runs, with the same input, and shows its output as
  before, along with its other options such as `padding`. toly looks for it in
  the project's `.claude/settings.local.json` and `.claude/settings.json`, then
  the account's profile, then `~/.claude/settings.json` (not for accounts with
  `isolate_tools`). Without one, toly shows the account and what is left.
- If you pass `--settings` yourself, toly leaves the session alone. `--dry-run`
  does not list the added option.
- Only the 5-hour and weekly limits arrive, only for Claude Pro, Max and Ultra
  plans, and only after the first response of a session
  ([Claude Code docs](https://code.claude.com/docs/en/statusline)). Per-model
  limits still come from probes.
- The reading has no time of its own and may be old, so toly saves it only when
  it moved forward: the limit reset since, or more of it is used. The periodic
  probe stays, and is delayed only when the reading covers every limit recorded
  for the account.
- A reading removes a [detected cooldown](advanced.md#failover-after-a-rate-limit) only
  when it includes every window the cooldown is judged by and at least one of
  them moved forward.
- Claude Code runs a status line only in trusted folders and in interactive
  sessions, and not at all with `disableAllHooks`. Sessions started without
  `toly run` report nothing.

An open dashboard in another terminal picks the saved reading up right away.

### Quota from agy sessions

The same setting also covers `agy`, which sends its quota to its
status line. `agy` has no option to set one for a single session, so toly edits
`.gemini/antigravity-cli/settings.json` **in the account's toly profile**, never
the one in your home. Other settings are kept, and a file that is a link or not
plain JSON is left alone.

- If the profile has an enabled status line, it still runs with the same input and
  shows its output. Without one, the built-in line stays and toly adds a line
  with what is left below it
  ([`agy` docs](https://antigravity.google/docs/cli/statusline/)).
- toly keeps the entry it replaced. After you turn the setting off, the next
  `toly run` of that account puts it back. A status line you changed meanwhile
  stays.
- The input also holds your account email. toly reads only the quota and saves
  nothing else.
- Readings follow the same rule as for Claude: saved only when they moved
  forward. A reading may arrive only after a prompt finishes.
- The documentation shows only one of the limit names toly reads, and this
  bridge has not been tried with a signed-in account yet. Unknown names are
  ignored, and probes keep working.

### Status bar across providers

With `statusline-enabled` on, toly renders the same unified status bar in
Claude Code, `agy`, Codex (MCP footer), and `OpenCode` (TUI plugin); GitHub
Copilot CLI has no status bar hook.

- Every quota style (`percent`, `ascii`, `blocks`, `compact`) labels whether the
  percentage is `left` or `used` and, with `statusline-reset on`, shows
  `(resets in ...)`.
- Optional session telemetry (`statusline-telemetry on`) uses plain labels:
  `cache`, `context`, `turns`, and `cost`.
- When `autocompact` is `observe` or `adaptive`, all status bar providers show
  only plain actionable compaction advice (`consider compacting` / `compact advised`)
  backed by conservative evidence; marginal, insufficient-history, and
  speculative-payback cases are suppressed by default.
- Diagnostics (`statusline-compact-diagnostics`), qualified estimated savings
  (`statusline-compact-savings`), break-even estimates
  (`statusline-compact-break-even`), token breakdown (`statusline-metric-tokens`),
  and TTFT latency (`statusline-metric-ttft`) are explicit opt-ins. See
  [`[statusline]`](configuration.md#statusline).

## Run an agent

```bash
toly run claude                                # let toly pick the account
toly run claude -- "explain this repository"   # arguments for the CLI go after --
toly run claude-work                           # a specific account
toly run claude claude-work                    # the same, naming the provider
toly run claude --dry-run                      # explain the choice, start nothing
toly where claude                              # the same explanation
```

`r` and `x` are short aliases of `run`. How an account is chosen is described in
[routing](advanced.md#how-an-account-is-chosen). When the provider CLI exits with
an error, `toly run` exits with the same status (unless
[failover](advanced.md#failover-after-a-rate-limit) starts another account).

### Paid usage

Some plans can go on past their limit at your cost. When a probe
finds that an account's included limit is used up and paid usage could cover it,
toly asks before running it. Spending takes typing `y` and pressing Enter; `Esc`,
`Ctrl-C` or just Enter mean no, and the answer is not remembered.

- When toly chooses the account, it asks only if no other account has included
  quota left. The first such account by priority is offered.
- It also asks for an account you name or whose conversation you resume.
- Without a terminal, such as in a script, the account is not run.
- `--require-quota` never offers paid usage, and neither does a cooldown you set
  with `toly cooldown`.
- Claude and Codex accounts report paid usage to toly. For Codex it is the account's
  credits; they count as unable to pay while a spend control or a workspace limit is
  reached. **Codex spends existing credits by itself** once the included usage runs
  out, so a session that reaches the limit while running goes on with them without
  toly asking.

toly decides from the last probe. It does not ask when it has no such reading, for
example after the usage screen fallback, or when a session reaches its limit while
it runs. It cannot cap what a session spends: set a spend limit with the
provider.

## First run of the dashboard

When no account is configured, `toly dash` opens a setup of three
steps: whether the armadillo looks right (answering no uses text instead), the
import checklist and a summary. `s` skips a step and `esc`
leaves the setup. Finishing or leaving it is remembered, so it does not open
again; quitting with `Ctrl-C` is not. It never opens when there is an account.

## Settings in the dashboard

`/settings` on the home opens the global preferences, in four tabs
(`tab` or the left and right arrows switch). `enter` lists the values of the
selected one; picking another saves it to `config.toml`.

| Tab | Settings |
| --- | --- |
| interface | animations, theme, mouse, whether the armadillo is drawn |
| quota | automatic refresh, the interval of each provider, the status line bridge |
| updates | checking for new versions |
| routing | the default policy |

Theme, animations, mouse and refresh apply at once. The check for new versions
applies the next time toly starts. Environment variables such as `NO_COLOR` still
count. The screen also says when accounts still
[share as when they were added](safety.md#what-is-shared).

## Doctor in the dashboard

`/doctor` on the home runs the checks of
[`toly doctor`](commands.md#doctor) and lists what they find, errors first, then
warnings. Under the list the selected finding is shown in full, with what can be
done about it when there is a sure answer. `r` checks again. The screen changes
nothing.

## Update and uninstall in the dashboard

`/update` or `/uninstall` on the home opens one screen. It looks
for a newer release only when you ask, in the background. When there is one,
"update now" asks first, starting on "Cancel", and installs the release it showed
the way [`toly update`](commands.md#update) does. If the program was replaced the
dashboard closes, so start `toly` again.

The dashboard does not uninstall. It lists what `toly uninstall` would remove,
and what `--purge` would delete besides; to uninstall, run the command. Agent CLIs
are updated with `toly providers update`.

## Pause, edit or remove an account

```bash
toly disable claude-work        # keep it, but skip it in automatic routing
toly enable claude-work
toly edit claude-work --label "Work" --priority 5
```

`toly run claude-work` still starts a disabled account, because naming it
overrides routing.

In the dashboard, open an account and press `e` to edit its label
and priority there. `tab` changes field, `enter` saves and `esc` discards. It
changes the same configuration as `toly edit`.

### Removing an account

> **Warning:** `--purge` permanently deletes the account's profile directory,
> including its login and anything the provider CLI stored there, such as session
> history.

```bash
toly rm claude-work             # forget the account, keep the profile files
toly rm claude-work --purge     # or: forget it and delete the profile directory
```

Run only one of these two. `toly rm` asks for no confirmation. If you already
removed an account without `--purge`, `toly doctor` lists the leftover profile
as orphaned.

`rm`, with or without `--purge`, is refused while a
`toly run` session (including the shell wrappers) is using the account. Close
the agent first; there is no override flag. Records left by processes that have
exited do not block. In tayassu 0.6.1, `rm` does not check for sessions.

Even with that check, only `run` sessions are tracked. Before removing an
account, close these yourself: `toly login` (including the login started by
`add`), probes, a provider CLI started directly against the profile directory,
background processes an agent left behind, and an agent that outlived a killed
`toly` process.

In the dashboard, open an account and choose "Remove..." in its
detail. It starts on "Cancel". You can keep the profile folder, or delete it after
typing the account's name; its path and size are shown. Both do what `toly rm`
does, with and without `--purge`.

## Update

```bash
toly update --check     # only report whether a newer release exists
toly update             # download, verify the SHA-256 checksum, replace the binary
```

`toly update` updates toly only. To run the provider CLIs' own updaters:

```bash
toly providers update --dry-run
toly providers update
```

If you use background probing, read
[updates and the probe timer](advanced.md#updates-and-the-probe-timer).

## Uninstall

```bash
toly uninstall --dry-run     # list what would be removed
toly uninstall               # remove shell hooks, systemd units and the binary
```

Configuration, state and profiles are kept. The command asks for confirmation;
`--yes` skips it.

> **Warning:** `toly uninstall --purge` also deletes the configuration, the
> state and **every account profile, with its credentials**. Close every agent
> first and read the [safety notes](safety.md#commands-that-delete-data).

`--purge` is refused while any `toly run` session (including
the shell wrappers) is live. The error names each affected account and nothing is
removed. `--yes` only skips the confirmation, and there is no override flag.
Records left by processes that have exited do not block. The check is repeated
after the confirmation, and a `run` started during the deletion does not launch
an agent. `uninstall` without `--purge` keeps your profiles and does not check.
In tayassu 0.6.1, `--purge` does not check for sessions.

The check has the same limits as the one in
[removing an account](#removing-an-account): close everything listed there
yourself, and do not start a `login` or a probe while purging.

Restart your shell afterwards to drop wrapper functions that are already loaded.
