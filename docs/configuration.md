# Configuration and files

Reference for settings, environment variables, files and quota sources.

## config.toml

Location: `$XDG_CONFIG_HOME/toly/config.toml`, by default
`~/.config/toly/config.toml`. `add` and `import` create accounts in it, and
you can edit it by hand. Commands that change it rewrite the file, so comments
are not kept.

**Unreleased:** values are checked as the file is read. If one breaks its rule,
toly does not start, and the error names the field, the value and the reason.
For example, `shared_home_links` and `login_paths` take paths relative to your
home, without `..`, a leading `./` or a leading `/`. A chain name cannot be
empty, start with `-`, start or end with a space, or have control characters;
the same applies to `fallback_chain` in `.toly.toml`. A chain created in the
dashboard keeps to up to 32 letters, digits, hyphens or underscores. An account
`label` takes any text without control characters.

```toml
default_policy = "most-quota"
update_check = true

[fallback_chains]
claude-first = ["claude:default", "agy:claude"]
auto = ["claude:default", "codex:default"]

[[accounts]]
id = "claude-work"
provider = "claude"
label = "Work plan"
priority = 10
binary_override = "/opt/claude/bin/claude"

[[accounts]]
id = "agy-student"
provider = "agy"
label = "Student plan"
enabled = false
shared_home_links = [".config/example-tool"]
mirror_home = false
sharing = "allowlist"
```

### Top-level keys

| Key | Default | Meaning |
| --- | --- | --- |
| `default_policy` | `"most-quota"` | [Routing policy](advanced.md#routing-policies). |
| `update_check` | `true` | Daily background release check and notice. |
| `animations` | `"auto"` | **Unreleased:** `auto`, `full`, `reduced` or `off`, for the terminal interface; `auto` means reduced over SSH. |
| `theme` | `"auto"` | **Unreleased:** `auto`, `dark` or `light`. `auto` is light only when the terminal reports a light background in `COLORFGBG`. |
| `statusline_bridge` | `false` | **Unreleased:** [read quota from the status line](everyday-use.md#quota-from-claude-code-sessions) of the Claude Code and `agy` sessions toly launches. |
| `mascot` | `armadillo` | **Unreleased.** `text` shows the state of each account in words instead of drawing the armadillo. |
| `setup` | `pending` | **Unreleased.** `done` once the first run setup of the dashboard was finished or left. |
| `mouse` | `false` | **Unreleased:** let the mouse wheel move the selection in the dashboard. Capturing the mouse takes over the terminal's own text selection. |
| `model_equivalents` | none | **Unreleased.** [Names of one model in each CLI](#model-names-on-other-providers). |
| `fallback_chains` | none | Named lists of `provider:bucket` targets. A chain called `auto` is used by [`auto run`](advanced.md#automatic-routing). |

### refresh

**Unreleased:** how often the dashboard
[refreshes by itself](everyday-use.md#automatic-refresh).

```toml
[refresh]
claude = 1800  # seconds
opencode = 0   # never refresh this provider
```

| Key | Default | Meaning |
| --- | --- | --- |
| `enabled` | `true` | `false` turns automatic refresh off. |
| `claude` | `600` | Seconds between readings of a `claude` account. Frequent requests to its usage endpoint may be rejected. |
| `agy`, `codex`, `copilot`, `opencode` | `300` | The same for these providers. |

`0` turns a provider off. Any other value is at least `60`: a shorter one is
refused when the file is read. An unknown key in this table is an error. Each reading starts the provider CLI, so shorter
intervals use more CPU, battery and network.

### Account keys

| Key | Default | Meaning |
| --- | --- | --- |
| `id` | required | Unique account id. |
| `provider` | required | `agy`, `claude`, `codex`, `copilot`, `opencode` or `custom`. |
| `label` | required | Text shown in tables. |
| `priority` | `50` | Lower is preferred. |
| `enabled` | `true` | Whether automatic routing may use the account. |
| `binary_override` | none | Executable name or path to run instead of the provider's command. |
| `sharing` | none | **Unreleased.** `"allowlist"` [shares your tools](safety.md#what-is-shared) and keeps the provider login in the profile. `add` and `import` set it. Without it, the account behaves as an [older account](safety.md#older-accounts). Include it in entries you write by hand. |
| `mirror_home` | `true` | For `agy`, `opencode` and `custom` accounts without `sharing`: [link your home directory into the profile](safety.md#older-accounts). Ignored with `sharing = "allowlist"`; new accounts store `false`. |
| `shared_home_links` | `[]` | For `agy`, `opencode` and `custom`: extra paths, relative to your home, to link into the profile. They are added to the built-in ones. |
| `isolate_tools` | `false` | **Unreleased.** [Turn off the default sharing](safety.md#isolating-tooling) of your tools with this account. Ignored without `sharing = "allowlist"`. |
| `login_paths` | `[]` | **Unreleased.** For `custom`: where the CLI keeps its login, relative to your home. These paths stay private to the account. |
| `opencode_copilot_account` | none | [Link an OpenCode account to a Copilot account](advanced.md#opencode-specifics). |
| `connected_at` | set by `add` and `import` | **Unreleased:** when the account was registered. Accounts are ordered by it and the first one is the main one. Accounts without it come first, in file order. |
| `shade` | assigned by toly | **Unreleased:** which colour shade of its provider the account's armadillo wears in the dashboard. The first connected account keeps the natural colour. |

### Model names on other providers

**Unreleased:** each CLI names models its own way. To keep the model when
arguments are [rewritten for another provider](advanced.md#arguments-on-another-provider),
list the names of one model in each CLI, one `[[model_equivalents]]` entry per
model. Replace the names below with the ones your CLIs accept:

```toml
[[model_equivalents]]
claude = "name-in-claude"
codex = "name-in-codex"
```

An entry works in both directions and may name any of `agy`, `claude`, `codex`,
`copilot` and `opencode`. Names must match what you pass, letter for letter.
When several entries name the model, the first that also names the target is
used. An empty name, or one that starts with `-` and would be read as an option,
is refused when the file is read. toly does not check that the target accepts the
name. This setting is only in `config.toml`, not in `.toly.toml`, and
there is no command that edits it.

## .toly.toml

[Per-project overrides](advanced.md#per-project-settings). **Unreleased:** a
`.tayassu.toml`, the former name, is still read in a directory that has no
`.toly.toml`.

| Key | Meaning |
| --- | --- |
| `default_policy` | Routing policy in this project. |
| `fallback_chain` | Chain used when no provider or account is given. |
| `[preferred_accounts]` | `provider = "account-id"` pairs. |

## Environment variables

| Variable | Meaning |
| --- | --- |
| `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, `XDG_DATA_HOME` | Move toly's configuration, state and profiles. |
| `ZDOTDIR` | Where the shell setup and uninstall commands look for `.zshrc`. |
| `TOLY_NO_UPDATE_CHECK` | `1` or `true` disables the release check and notice. |
| `TOLY_GITHUB_TOKEN` | Optional token for the GitHub release metadata requests made by toly. |
| `RUST_LOG` | Turns on the log on standard error, which is off when unset. Try `warn`, `info` or `debug`. `toly dash` never writes it, because it would be drawn over the interface. **Unreleased:** before, the default was `warn`. |
| `TOLY_VERSION`, `TOLY_INSTALL_DIR` | [Install script only](getting-started.md#install). |

When toly starts an agent it also sets internal `TOLY_HOST_*` variables, so
that a `toly` command run inside the agent still finds your real files.

### Update notice

At most once every 24 hours, toly checks for a new release in the background.
When a newer one is known and standard error is a terminal, a command that
succeeds prints a one-line notice. `run`, `activate`, `update` and `uninstall`
neither check nor print it. Turn it off with
`toly config set update-check off`.

## Files and directories

Paths below use the default XDG locations.

| Path | Contents |
| --- | --- |
| `~/.config/toly/config.toml` | Accounts, policy and chains. |
| `~/.local/state/toly/state.json` | Quota, cooldowns, running sessions, last account per directory. |
| `~/.local/state/toly/update-check.json` | Cached release check. |
| `~/.local/share/toly/profiles/<provider>/<id>/` | One profile per account, with its credentials. For `agy`, `opencode` and `custom`, the profile's home is its `home/` subdirectory. |
| `.toly.toml` | Optional per-project settings. |
| `~/.config/systemd/user/toly-probe.service` and `.timer` | Probe units, if installed. |
| `~/.local/bin/toly` | Binary, when installed by the script. |

Small `*.lock` files sit next to some of these. Configuration and state are
written atomically, and updates take a file lock, so concurrent runs and
background probes can share them.

## Quota sources

What a probe can report differs by provider. It depends on the provider CLI's
output and interfaces, which can change between their versions.

| Provider | Source | When that fails or is missing |
| --- | --- | --- |
| `agy` | Percentages and reset times from the CLI's `/usage` command. **Unreleased:** asked for with `--output-format json` and read from its typed fields; this needs an `agy` that accepts that option. | The probe fails. |
| `claude` | Login state from `claude auth status`; **Unreleased:** plan usage is asked for as data (the `get_usage` control request of `claude -p`; no message is sent to a model). When that fails or cannot be trusted, it is read from the interactive usage screen, as before. Both run in a temporary directory. **Unreleased:** the data answer also says what was spent on paid usage this month and whether it could pay now; toly saves that in its state and uses it only to [ask before paid usage](everyday-use.md#paid-usage). The screen gives no such reading. | Login confirmed without quota. |
| `codex` | Rate limits from the CLI's app server. **Unreleased:** also the account's credits, used to [ask before paid usage](everyday-use.md#paid-usage), and its individual spend limit, which toly saves. | Login state from `codex login status`. |
| `copilot` | Quota from the CLI's server interface, including unlimited plans. | Only checks for stored credential files: the probe records an error, either "login required" (no file) or "unverified". |
| `opencode` | Connections and model list from the CLI. For OpenCode Go and OpenRouter connections, toly reads the connection's API key from the profile and queries that service's usage endpoint. | The connections are listed without quota. |
| `custom` | None. | The probe records an error. |

An OpenRouter key budget is shown separately as an amount of money; it is not a
request quota.
