# Advanced use

Routing, fallback chains, per-project settings, background probing and shell
integration. Account ids such as `claude-work` are placeholders.

- [How an account is chosen](#how-an-account-is-chosen)
- [Routing policies](#routing-policies)
- [Quota buckets](#quota-buckets)
- [Fallback chains](#fallback-chains)
- [Per-project settings](#per-project-settings)
- [Routing in the dashboard](#routing-in-the-dashboard)
- [Failover after a rate limit](#failover-after-a-rate-limit)
- [Requiring measured quota](#requiring-measured-quota)
- [Automatic routing](#automatic-routing)
- [Background probing](#background-probing)
- [Shell integration](#shell-integration)
- [Manual cooldowns](#manual-cooldowns)
- [Custom providers](#custom-providers)
- [OpenCode specifics](#opencode-specifics)

## How an account is chosen

1. An account you name (`run claude-work` or `--account claude-work`) is used as
   is. Cooldowns, quota and the `enabled` flag do not block it.
2. With a [fallback chain](#fallback-chains), the chain targets are tried in
   order. Resume and project preferences are ignored.
3. If the agent arguments resume a conversation, toly reuses the account last
   started in this directory for that provider, even if it is disabled or in
   cooldown (a warning is logged for a cooldown). With `--require-quota` the
   command fails instead when that account has no confirmed quota. **Unreleased:**
   resuming is read as each CLI words it:

   | Provider | Resumes with |
   | --- | --- |
   | `claude` | `-c`, `--continue`, `-r`, `--resume`, `--from-pr`, `--teleport` |
   | `codex` | the `resume` and `fork` subcommands, also after `exec` |
   | `copilot` | `--continue`, `-r`, `--resume` |
   | `agy` | `-c`, `--continue`, `-r`, `--resume`, `--conversation` |
   | `opencode` | `-c`, `--continue`, `-s`, `--session` |
   | `custom` | `-c`, `--continue`, `-r`, `--resume`, `--conversation` |

   Version 0.6.1 and earlier use the last row for every provider, so they also take
   the `-c` setting option of Codex for a resume.
4. The account preferred in `.toly.toml` is used if it is enabled and
   eligible.
5. Otherwise the [policy](#routing-policies) ranks the eligible accounts.

Without `--require-quota`, an account is eligible when it is enabled, is not
known to need a login, and has no active cooldown or exhausted quota window for
the requested bucket. An account that was never probed is eligible, and so is one
whose last probe failed for a reason other than authentication.

**Unreleased:** when no account is eligible and one has used up its included
limit but could go on with [paid usage](everyday-use.md#paid-usage), toly offers
that one and asks before running it. An account you name or resume is also asked
about before it spends.

`toly run <provider> --dry-run` and `toly where <provider>` print the chosen
account, the reason, notes on the other accounts, the executable and the
environment variables that would be set.

## Routing policies

| Policy | Ranks by, in this order |
| --- | --- |
| `most-quota` (default) | most quota left, fewer running sessions, lower priority number |
| `priority` | lower priority number, fewer running sessions, most quota left |
| `soonest-reset` | window that resets first, fewer running sessions, lower priority number |

Accounts without a known percentage or reset time rank after those with one, and
an unlimited plan ranks above any percentage. Remaining ties are broken by account
id.

The policy comes from the first of: `--policy`, `default_policy` in
`.toly.toml`, `default_policy` in `config.toml`.

```bash
toly run claude --policy soonest-reset
toly config set default-policy priority
toly use --policy most-quota               # this project only
toly use --policy most-quota --global      # all projects, in config.toml
```

## Quota buckets

Some providers have separate limits per model family. A bucket names one of
them; `default` is the general one. Choose it with `--model`:

```bash
toly run agy --model gemini --dry-run
toly ls agy --model gemini
```

For `toly run`, `--model` selects which limit is checked; it is not passed to
the provider CLI, except as described in
[requiring measured quota](#requiring-measured-quota). To choose the CLI's model
yourself, pass its own flag after `--`.

For an `agy` account asked for `default`, toly looks at the measured `claude`
and `gemini` families, when it has them, and picks the eligible one with more
quota left.

## Fallback chains

A chain is an ordered list of `provider:bucket` targets, which may cross
providers. Define it in `config.toml` or, **Unreleased**, on the
[routing screen](#routing-in-the-dashboard); there is no command that edits chains. A
target without `:bucket` means `default`.

```toml
[fallback_chains]
claude-first = ["claude:default", "agy:claude"]
coding = ["codex:default", "claude:default"]
```

See the [full configuration example](configuration.md#configtoml).

```bash
toly run --chain claude-first --dry-run
toly run --chain coding
```

Targets are tried in order. The first one with an eligible account wins, and the
policy ranks the accounts inside that target. **Unreleased:** write the arguments
after `--` for the CLI of the chain's first target. When the run starts on, or
[fails over to](#arguments-on-another-provider), another provider, toly rewrites
them. Version 0.6.1 and earlier pass them as written to whichever CLI wins.

### Built-in chains

**Unreleased:** two chains need no configuration. Each has one target, in the
`default` bucket, for every provider with an enabled account:

| Chain | Order of the providers |
| --- | --- |
| `all-priority` | By the lowest priority number among their enabled accounts. Equal numbers keep the order of the accounts in `config.toml`. |
| `all-quota` | By the most quota left on one of their accounts at the last reading, an unlimited plan first and a provider without a reading last. Ties keep the order of `all-priority`. |

```bash
toly run --chain all-quota --dry-run
toly use --chain all-priority      # default chain of this project
```

toly does not probe to order them: use [`--require-quota`](#requiring-measured-quota)
to measure first. The policy still chooses among the accounts of a target. For
both chains, arguments are taken as written for the first provider of
`all-priority`, since the order of `all-quota` moves. A chain you configure under
one of these names replaces the built-in one.

## Per-project settings

Put `.toly.toml` in a project to override routing there:

```toml
default_policy = "most-quota"
fallback_chain = "claude-first"

[preferred_accounts]
claude = "claude-work"
agy = "agy-student"
```

`toly use` writes this file for you:

```bash
toly use claude-work               # prefer this account for its provider
toly use --chain claude-first      # default chain; must exist in config.toml
toly use --policy priority
```

`use` updates the file that applies to the current directory, or creates one
there. It rewrites the whole file, so comments are not kept.

`fallback_chain` applies only when `run` or `where` gets no provider: a bare
`toly run` uses the project chain, while `toly run claude` does not.

toly searches from the current directory upwards and uses the first
`.toly.toml` it finds. The search stops after a directory that contains
`.git`. For safety, it also stops at a directory that is writable by everyone or
not owned by you, and ignores a file with those properties.

## Routing in the dashboard

**Unreleased:** `/routing` on the home opens the routing screen, with two tabs
(`tab` switches):

- **settings:** this project's policy, saying whether it is its own or the global
  one, its default chain, the preferred account of each provider, and the global
  policy. `enter` lists the values; picking one saves it. A project setting can
  also be cleared, which `toly use` cannot do.
- **chains:** every chain and its targets, with the present order of the built-in
  ones. `enter` edits one of yours, `n` creates one and `d` deletes one after
  asking, starting on cancel. In the editor `a` adds a target after the selected
  one, `d` removes it, `K` and `J` move it, `enter` saves and `esc` discards.
  The targets offered are the `default` limit of each provider that has an account
  and every other limit or model a probe of those accounts showed. A new name has
  up to 32 letters, digits, hyphens or underscores. Built-in chains cannot be
  changed. Deleting a chain does not edit the projects that name it; the screen
  warns only about the current one.

A project change goes to the `.toly.toml` that covers the directory, creating one
there if there is none. Like `toly use`, it rewrites the file, so comments are
lost. **Unreleased:** neither writes over a `.toly.toml` that toly ignores: a
link, a file anybody can write, or one of another user.

## Failover after a rate limit

Failover is on by default for `toly run`. It happens when all of these are
true:

- the provider CLI exits with a non-zero status;
- the last 64 KiB of its **standard error** look like a rate limit (HTTP 429 or
  phrases such as "rate limit", "usage limit" or "quota exceeded" in an error
  context);
- the account was chosen by routing: you did not name it and it was not reused
  to resume a conversation;
- `--no-failover` was not given.

toly then records a cooldown and starts **one** other eligible account, with
the same arguments: at most two attempts in total. The new account does not
continue the failed conversation. The cooldown lasts as long as the message says,
or 5 hours if toly cannot read a duration. The cooldown is recorded even when
no retry follows.

A later quota reading removes a detected cooldown when the quota windows that
cover it all have quota left. **Unreleased:** for `agy` on its default model, no
window covers the cooldown, because toly cannot tell whether that model is a
Claude or a Gemini one. It is removed when all the windows of either family have
quota left; a family that is used up stays blocked.

**Unreleased:** toly keeps the model the agent's arguments asked for, and the one
`--require-quota` adds, with the cooldown. When an OpenCode run named none, toly
finds the session of that run with `opencode session list` and reads the model of
the message that failed with `opencode session export`. The export holds the
conversation: toly takes only the model from it and saves and logs nothing else.
The model stays unknown unless exactly one session of the directory changed
during the run, for example when you use two at once.

For an OpenCode cooldown on `default`, a reading removes it when the integration
serving that model reports quota and all its windows have some left. The cooldown
stays until it ends when the model is unknown or not in the account's catalog, or
when its integration reports no quota. A cooldown saved before this change has no
model.

Limits worth knowing: detection reads only standard error, so a limit that a CLI
shows only on standard output or inside its interactive screen is not seen; a CLI
that exits successfully never triggers it; and
[`toly auto run`](#automatic-routing) never fails over.

```bash
toly run claude --no-failover
```

`--no-failover` and `--require-quota` cannot be combined with a named account.

### Arguments on another provider

**Unreleased:** the arguments are taken as written for the provider you named or,
with a chain, for its first target. When the run starts on another provider or
fails over to one, they are rewritten. That also holds for the temporary chain of
`auto run`, whose first provider is the one with the best account priority. A
named account gets the arguments as you wrote them. Only four things are carried:
the prompt, answering without the interface (such as `claude -p` or
`codex exec`), plan mode, and a model, which needs
[a name configured](configuration.md#model-names-on-other-providers) for the
target. Without one the model counts as left behind. The interface of OpenCode
takes no model, so one is carried to it only for `opencode run`.

- When everything is carried, the run goes on as usual; at launch toly prints the
  rewritten command.
- When something is not, toly lists each item and what leaving it out does, shows
  the command, and goes on only if you type `y` and press Enter. It warns when
  the next CLI may be allowed to do more, because a restriction or an option toly
  does not know is among them. Without a terminal that account is not launched.
- Permission and sandbox options are never carried. The next CLI uses its own
  settings and defaults.
- Conversations stay with their provider, and the arguments of a `custom` CLI are
  never carried.

`--dry-run` shows what each other provider of the targets would be given. The
option names come from Claude Code 2.1.332, Codex CLI 0.172.0, GitHub Copilot CLI
1.0.117, `agy` 1.5.20 and OpenCode 2.4.2. Only two rewritten commands have been
run against a real CLI, each with a prompt that starts with `--` after the `--`
separator. OpenCode 2.4.2 answered `opencode run --model <model> -- <prompt>`.
Claude Code 2.1.332 read `claude -p --model haiku --permission-mode plan --
<prompt>` without an argument error, but its login had expired, so no model
answered. Both runs had extra options that only limited what the test did. The
interactive forms and the other CLIs have not been run.

## Requiring measured quota

```bash
toly run claude --require-quota
toly run --chain claude-first --require-quota
```

toly first probes the enabled accounts of the target providers and waits for
all results. It then selects only an account whose last probe succeeded and that
has a percentage above zero, or an unlimited plan. If none qualifies, the command
fails and explains why.

**Unreleased:** quota is fetched before the first launch and again before every
failover launch, because the previous agent may have run for hours. (tayassu 0.6.1
fetched once, before the first launch.) With this:

- Each fetch reloads the account list from `config.toml` and probes the accounts
  routing could still pick, leaving out those that already failed in this run.
- Selection uses only what that fetch measured. A recorded reading is never
  accepted, however recent, including one that a background probe saves while the
  fetch is running. Rate limits recorded by other sessions still apply.
- An account whose probe fails is not selected.
- Resuming a conversation probes its account even if it is disabled.
- If the fetch as a whole fails (for example, a result cannot be saved), nothing
  is launched. During a failover, toly then exits with the status of the agent
  that already ran, as when there is no fallback account.
- If toly receives `Ctrl-C` before a launch, during the fetch or earlier in
  the run, it launches nothing more and exits with status 130.

When the selected bucket is one of these, toly also adds `--model` to the CLI
arguments:

| Provider | When | Model passed |
| --- | --- | --- |
| `agy` | bucket is `claude` or `gemini` | a model id built into toly for that family |
| `claude` | bucket is `sonnet`, `opus` or `haiku` | the bucket name |
| `opencode` | always | the selected `provider/model` id |

In those cases, passing `--model` or `-m` after `--` is an error. With
`--dry-run`, no probe runs: the last recorded measurement is used, and the output
says so.

An account that reports only its login state (no percentage and no unlimited
plan) never qualifies. See [quota sources](configuration.md#quota-sources).

## Automatic routing

```bash
toly auto run --dry-run
toly auto run
```

`auto run` picks the first of these chains: `--chain`, `fallback_chain` in
`.toly.toml`, a chain named `auto` in `config.toml`, or a temporary chain with
the `default` bucket of every provider that has an enabled account, ordered by
each provider's best account priority. It always requires measured quota.

**`auto run` has no failover.** If the agent hits a limit, the command ends. Use
`toly run` if you want the retry.

`toly auto probe` probes **all** accounts, including disabled ones, then makes
sure the [probe timer](#background-probing) is enabled and started.

## Background probing

A `systemd` user timer can run `toly probe --notify` periodically.

The quickest way, with the default 15-minute interval:

```bash
toly auto probe
```

If probe units are already installed, `auto probe` keeps them and makes sure the
timer is enabled and started.

To choose the interval, install the units and then enable the timer, because
`setup` alone **does not enable it**:

```bash
toly setup --interval-minutes 30
systemctl --user daemon-reload
systemctl --user enable --now toly-probe.timer
systemctl --user status toly-probe.timer
journalctl --user -u toly-probe.service     # output of past probes
```

The first run happens 2 minutes after the timer starts, then once per interval.

> **Warning:** every `toly setup` run without `--interval-minutes` applies
> **15 minutes**, replacing a custom interval. When the units differ from what it
> would generate, it rewrites both files, which discards hand edits.

`--no-systemd` skips the units. Without a `systemd` user session, run
`toly probe` by hand or from your own scheduler.

**Unreleased:** when `setup` rewrites the units, it also restarts the timer if it
is active, so a new interval applies at once. In tayassu 0.6.1, after changing the
interval, run `systemctl --user restart toly-probe.timer`.

With `--notify`, `notify-send` reports a cooldown that has cleared.

### Updates and the probe timer

**Unreleased:** after replacing the binary, `update` refreshes the installed
units. It keeps your interval, leaves hand-edited or unreadable files unchanged
and reports them (the exception is an executable path broken by an earlier
update, which it corrects), and applies changes with `daemon-reload` and
`try-restart`, so a stopped timer stays stopped.

An update is performed by the binary being replaced. tayassu 0.6.1 cannot update
to Toly: [migrate](getting-started.md#coming-from-tayassu) instead.

## Shell integration

Completion only (the install script already does this):

```bash
toly setup completion
```

Wrappers make `agy`, `claude`, `codex`, `copilot` and `opencode` go through
`toly run`. Try them in the current shell first. For bash (for zsh, replace
`bash` with `zsh`):

```bash
eval "$(toly activate bash)"
```

For fish:

```fish
toly activate fish | source
```

To make them permanent:

```bash
toly setup shell
```

This appends to `~/.bashrc` and `.zshrc` (in `$ZDOTDIR` if set) when those files
exist, and writes `conf.d/toly.fish` when a fish configuration directory
exists. The activation includes completion.

| Need | How |
| --- | --- |
| Run the real CLI once | `command claude` |
| Wrap only some providers | `toly activate bash --provider claude --provider codex` |
| Wrappers without failover | `toly activate bash --no-failover` |

When a provider has no account, or toly is no longer installed, its wrapper
runs the CLI directly. The wrapper passes **all** your arguments to the provider
CLI, so toly flags such as `--account` cannot be given through it.
`toly setup shell` writes the default wrappers; to keep the options above,
put your own `activate` line in your shell startup file instead.

## Manual cooldowns

`cooldown` is hidden from `--help`. Use it to park an account for a while or to
correct a wrong cooldown.

```bash
toly cooldown ls
toly cooldown set claude-work --minutes 90 --reason "keep for tomorrow"
toly cooldown clear claude-work
```

**Unreleased:** a limit toly detects on the same bucket is recorded next to your
cooldown instead of replacing it, so a later reading cannot lift yours.

`set` defaults to 300 minutes. `set` and `clear` act on the `default` bucket
unless you pass `--model`; a `default` cooldown blocks every bucket of the
account.

## Custom providers

```bash
toly add custom my-agent --binary /opt/my-agent/bin/my-agent --no-login
toly run custom my-agent
```

A custom account runs with its own `HOME`, but toly does not know where your
tool keeps its login.

**Unreleased:** a new custom account shares your home with the tool, except the
places where it keeps its login. Name each of them, relative to your home, and
log in once per account:

```bash
toly add custom my-agent --binary /opt/my-agent/bin/my-agent \
  --login-path .config/my-agent/auth.json
```

**Check where your tool really stores its login.** Anything you do not name is
[shared](safety.md#what-is-shared). If the tool replaces its login file in ways
you cannot predict, name its whole directory. A login in the system keyring, at a
fixed path outside `HOME` or in an environment variable is
[not separated](safety.md#what-is-not-separated). To share almost nothing, use
[`--isolate-tools`](safety.md#isolating-tooling) and declare what the tool needs
with `--share`.

> **Warning:** in tayassu 0.6.0 and 0.6.1, and in accounts created with them, your real
> home is linked into the profile, so **custom accounts can share one login**.
> See [older accounts](safety.md#older-accounts).

toly also has no other knowledge of the tool:

- `login` just starts the binary with no arguments;
- it cannot be probed, so a probe records an `ERROR` state, and `--require-quota`
  and `auto run` never select it;
- rate-limit detection and failover work as described above;
- `import` and `providers update` have nothing built in for it.

`--binary` also works for built-in providers installed in unusual places.

## OpenCode specifics

- With no `opencode` account configured, `toly run opencode` (without
  `--chain` or `--require-quota`) starts your normal OpenCode installation with
  its own configuration.
- `toly ls opencode --list-models` lists the models found by the last probe
  and the quota that applies to each.
- If you know that the GitHub Copilot connection of an OpenCode account uses the
  same GitHub account as a toly `copilot` account, you can link them with
  `opencode_copilot_account` in `config.toml`. The probe then shows that
  account's Copilot quota for the connection. Add the key to the existing
  OpenCode account entry:

  ```toml
  [[accounts]]
  id = "opencode-work"
  provider = "opencode"
  label = "OpenCode work"
  opencode_copilot_account = "copilot-work"
  ```

  toly does not verify that the two identities match.
