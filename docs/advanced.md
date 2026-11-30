# Advanced use

Routing, fallback chains, per-project settings, background probing and shell
integration. Account ids such as `claude-work` are placeholders.

- [How an account is chosen](#how-an-account-is-chosen)
- [Routing policies](#routing-policies)
- [Quota buckets](#quota-buckets)
- [Fallback chains](#fallback-chains)
- [Per-project settings](#per-project-settings)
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
3. If the agent arguments contain `-c`, `--continue`, `-r`, `--resume` or
   `--conversation`, tayassu reuses the account last started in this directory for
   that provider, even if it is disabled or in cooldown (a warning is logged for
   a cooldown). With `--require-quota` the command fails instead when that
   account has no confirmed quota.
4. The account preferred in `.tayassu.toml` is used if it is enabled and
   eligible.
5. Otherwise the [policy](#routing-policies) ranks the eligible accounts.

Without `--require-quota`, an account is eligible when it is enabled, is not
known to need a login, and has no active cooldown or exhausted quota window for
the requested bucket. An account that was never probed is eligible, and so is one
whose last probe failed for a reason other than authentication.

`tayassu run <provider> --dry-run` and `tayassu where <provider>` print the chosen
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
`.tayassu.toml`, `default_policy` in `config.toml`.

```bash
tayassu run claude --policy soonest-reset
tayassu config set default-policy priority
tayassu use --policy most-quota               # this project only
tayassu use --policy most-quota --global      # all projects, in config.toml
```

## Quota buckets

Some providers have separate limits per model family. A bucket names one of
them; `default` is the general one. Choose it with `--model`:

```bash
tayassu run agy --model gemini --dry-run
tayassu ls agy --model gemini
```

For `tayassu run`, `--model` selects which limit is checked; it is not passed to
the provider CLI, except as described in
[requiring measured quota](#requiring-measured-quota). To choose the CLI's model
yourself, pass its own flag after `--`.

For an `agy` account asked for `default`, tayassu looks at the measured `claude`
and `gemini` families, when it has them, and picks the eligible one with more
quota left.

## Fallback chains

A chain is an ordered list of `provider:bucket` targets, which may cross
providers. Define it in `config.toml`; there is no command that edits chains. A
target without `:bucket` means `default`.

```toml
[fallback_chains]
claude-first = ["claude:default", "agy:claude"]
coding = ["codex:default", "claude:default"]
```

See the [full configuration example](configuration.md#configtoml).

```bash
tayassu run --chain claude-first --dry-run
tayassu run --chain coding
```

Targets are tried in order. The first one with an eligible account wins, and the
policy ranks the accounts inside that target. The arguments after `--` are passed
to whichever CLI wins, so only use arguments that every CLI in the chain
understands.

## Per-project settings

Put `.tayassu.toml` in a project to override routing there:

```toml
default_policy = "most-quota"
fallback_chain = "claude-first"

[preferred_accounts]
claude = "claude-work"
agy = "agy-student"
```

`tayassu use` writes this file for you:

```bash
tayassu use claude-work               # prefer this account for its provider
tayassu use --chain claude-first      # default chain; must exist in config.toml
tayassu use --policy priority
```

`use` updates the file that applies to the current directory, or creates one
there. It rewrites the whole file, so comments are not kept.

`fallback_chain` applies only when `run` or `where` gets no provider: a bare
`tayassu run` uses the project chain, while `tayassu run claude` does not.

tayassu searches from the current directory upwards and uses the first
`.tayassu.toml` it finds. The search stops after a directory that contains
`.git`. For safety, it also stops at a directory that is writable by everyone or
not owned by you, and ignores a file with those properties.

## Failover after a rate limit

Failover is on by default for `tayassu run`. It happens when all of these are
true:

- the provider CLI exits with a non-zero status;
- the last 64 KiB of its **standard error** look like a rate limit (HTTP 429 or
  phrases such as "rate limit", "usage limit" or "quota exceeded" in an error
  context);
- the account was chosen by routing: you did not name it and it was not reused
  to resume a conversation;
- `--no-failover` was not given.

tayassu then records a cooldown and starts **one** other eligible account, with
the same arguments: at most two attempts in total. The new account does not
continue the failed conversation. The cooldown lasts as long as the message says,
or 5 hours if tayassu cannot read a duration. The cooldown is recorded even when
no retry follows.

Limits worth knowing: detection reads only standard error, so a limit that a CLI
shows only on standard output or inside its interactive screen is not seen; a CLI
that exits successfully never triggers it; and
[`tayassu auto run`](#automatic-routing) never fails over.

```bash
tayassu run claude --no-failover
```

`--no-failover` and `--require-quota` cannot be combined with a named account.

## Requiring measured quota

```bash
tayassu run claude --require-quota
tayassu run --chain claude-first --require-quota
```

tayassu first probes the enabled accounts of the target providers and waits for
all results. It then selects only an account whose last probe succeeded and that
has a percentage above zero, or an unlimited plan. If none qualifies, the command
fails and explains why.

**Unreleased:** quota is fetched before the first launch and again before every
failover launch, because the previous agent may have run for hours. (0.6.1
fetches once, before the first launch.) With this:

- Each fetch reloads the account list from `config.toml` and probes the accounts
  routing could still pick, leaving out those that already failed in this run.
- Selection uses only what that fetch measured. A recorded reading is never
  accepted, however recent, including one that a background probe saves while the
  fetch is running. Rate limits recorded by other sessions still apply.
- An account whose probe fails is not selected.
- Resuming a conversation probes its account even if it is disabled.
- If the fetch as a whole fails (for example, a result cannot be saved), nothing
  is launched. During a failover, tayassu then exits with the status of the agent
  that already ran, as when there is no fallback account.
- If tayassu receives `Ctrl-C` before a launch, during the fetch or earlier in
  the run, it launches nothing more and exits with status 130.

When the selected bucket is one of these, tayassu also adds `--model` to the CLI
arguments:

| Provider | When | Model passed |
| --- | --- | --- |
| `agy` | bucket is `claude` or `gemini` | a model id built into tayassu for that family |
| `claude` | bucket is `sonnet`, `opus` or `haiku` | the bucket name |
| `opencode` | always | the selected `provider/model` id |

In those cases, passing `--model` or `-m` after `--` is an error. With
`--dry-run`, no probe runs: the last recorded measurement is used, and the output
says so.

An account that reports only its login state (no percentage and no unlimited
plan) never qualifies. See [quota sources](configuration.md#quota-sources).

## Automatic routing

```bash
tayassu auto run --dry-run
tayassu auto run
```

`auto run` picks the first of these chains: `--chain`, `fallback_chain` in
`.tayassu.toml`, a chain named `auto` in `config.toml`, or a temporary chain with
the `default` bucket of every provider that has an enabled account, ordered by
each provider's best account priority. It always requires measured quota.

**`auto run` has no failover.** If the agent hits a limit, the command ends. Use
`tayassu run` if you want the retry.

`tayassu auto probe` probes **all** accounts, including disabled ones, then makes
sure the [probe timer](#background-probing) is enabled and started.

## Background probing

A `systemd` user timer can run `tayassu probe --notify` periodically.

The quickest way, with the default 15-minute interval:

```bash
tayassu auto probe
```

If probe units are already installed, `auto probe` keeps them and makes sure the
timer is enabled and started.

To choose the interval, install the units and then enable the timer, because
`setup` alone **does not enable it**:

```bash
tayassu setup --interval-minutes 30
systemctl --user daemon-reload
systemctl --user enable --now tayassu-probe.timer
systemctl --user status tayassu-probe.timer
journalctl --user -u tayassu-probe.service     # output of past probes
```

The first run happens 2 minutes after the timer starts, then once per interval.

> **Warning:** every `tayassu setup` run without `--interval-minutes` applies
> **15 minutes**, replacing a custom interval. When the units differ from what it
> would generate, it rewrites both files, which discards hand edits.

`--no-systemd` skips the units. Without a `systemd` user session, run
`tayassu probe` by hand or from your own scheduler.

**Unreleased:** when `setup` rewrites the units, it also restarts the timer if it
is active, so a new interval applies at once. In 0.6.1, after changing the
interval, run `systemctl --user restart tayassu-probe.timer`.

With `--notify`, `notify-send` reports a cooldown that has cleared.

### Updates and the probe timer

**Unreleased:** after replacing the binary, `update` refreshes the installed
units. It keeps your interval, leaves hand-edited or unreadable files unchanged
and reports them (the exception is an executable path broken by an earlier
update, which it corrects), and applies changes with `daemon-reload` and
`try-restart`, so a stopped timer stays stopped.

An update is performed by the binary being replaced, so updating **from** an
older version still has the old behaviour:

- Updating from 0.6.1 or earlier leaves the service pointing at
  `tayassu (deleted)` and resets the interval to 15 minutes, so background probes
  stop working.
- If the new release contains the fix, the next tayassu command you run (for
  example `tayassu ls`) repairs the path and restarts an active timer.
- The lost interval cannot be recovered automatically.
- 0.6.1 does not contain the fix.

In both cases, after such an update, set your interval again and restart the
timer (replace `30` with your own number of minutes):

```bash
tayassu setup --interval-minutes 30
systemctl --user daemon-reload
systemctl --user restart tayassu-probe.timer
```

## Shell integration

Completion only (the install script already does this):

```bash
tayassu setup completion
```

Wrappers make `agy`, `claude`, `codex`, `copilot` and `opencode` go through
`tayassu run`. Try them in the current shell first. For bash (for zsh, replace
`bash` with `zsh`):

```bash
eval "$(tayassu activate bash)"
```

For fish:

```fish
tayassu activate fish | source
```

To make them permanent:

```bash
tayassu setup shell
```

This appends to `~/.bashrc` and `.zshrc` (in `$ZDOTDIR` if set) when those files
exist, and writes `conf.d/tayassu.fish` when a fish configuration directory
exists. The activation includes completion.

| Need | How |
| --- | --- |
| Run the real CLI once | `command claude` |
| Wrap only some providers | `tayassu activate bash --provider claude --provider codex` |
| Wrappers without failover | `tayassu activate bash --no-failover` |

When a provider has no account, or tayassu is no longer installed, its wrapper
runs the CLI directly. The wrapper passes **all** your arguments to the provider
CLI, so tayassu flags such as `--account` cannot be given through it.
`tayassu setup shell` writes the default wrappers; to keep the options above,
put your own `activate` line in your shell startup file instead.

## Manual cooldowns

`cooldown` is hidden from `--help`. Use it to park an account for a while or to
correct a wrong cooldown.

```bash
tayassu cooldown ls
tayassu cooldown set claude-work --minutes 90 --reason "keep for tomorrow"
tayassu cooldown clear claude-work
```

`set` defaults to 300 minutes. `set` and `clear` act on the `default` bucket
unless you pass `--model`; a `default` cooldown blocks every bucket of the
account.

## Custom providers

```bash
tayassu add custom my-agent --binary /opt/my-agent/bin/my-agent --no-login
tayassu run custom my-agent
```

A custom account runs with its own `HOME`, but tayassu does not know where your
tool keeps its login.

**Unreleased:** a new custom account shares your home with the tool, except the
places where it keeps its login. Name each of them, relative to your home, and
log in once per account:

```bash
tayassu add custom my-agent --binary /opt/my-agent/bin/my-agent \
  --login-path .config/my-agent/auth.json
```

**Check where your tool really stores its login.** Anything you do not name is
[shared](safety.md#what-is-shared). If the tool replaces its login file in ways
you cannot predict, name its whole directory. A login in the system keyring, at a
fixed path outside `HOME` or in an environment variable is
[not separated](safety.md#what-is-not-separated). To share almost nothing, use
[`--isolate-tools`](safety.md#isolating-tooling) and declare what the tool needs
with `--share`.

> **Warning:** in 0.6.0 and 0.6.1, and in accounts created with them, your real
> home is linked into the profile, so **custom accounts can share one login**.
> See [older accounts](safety.md#older-accounts).

tayassu also has no other knowledge of the tool:

- `login` just starts the binary with no arguments;
- it cannot be probed, so a probe records an `ERROR` state, and `--require-quota`
  and `auto run` never select it;
- rate-limit detection and failover work as described above;
- `import` and `providers update` have nothing built in for it.

`--binary` also works for built-in providers installed in unusual places.

## OpenCode specifics

- With no `opencode` account configured, `tayassu run opencode` (without
  `--chain` or `--require-quota`) starts your normal OpenCode installation with
  its own configuration.
- `tayassu ls opencode --list-models` lists the models found by the last probe
  and the quota that applies to each.
- If you know that the GitHub Copilot connection of an OpenCode account uses the
  same GitHub account as a tayassu `copilot` account, you can link them with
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

  tayassu does not verify that the two identities match.
