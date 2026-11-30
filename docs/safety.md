# Safety

Use tayassu only with accounts that you are entitled to use, within each
provider's terms.

## What is isolated

Each account has its own profile directory, and tayassu points the provider CLI
at it, so that the CLI keeps each account's login there. Where a CLI actually
stores secrets is decided by the CLI; tayassu cannot control a CLI that uses a
system-wide store. [Custom CLIs](advanced.md#custom-providers) need extra care.

| Provider | How its profile is selected |
| --- | --- |
| `claude` | `CLAUDE_CONFIG_DIR` points to the profile. |
| `codex` | `CODEX_HOME` points to the profile. |
| `copilot` | `COPILOT_HOME` points to the profile. |
| `agy`, `opencode`, `custom` | `HOME` and the XDG directories point inside the profile's `home/` directory. |

tayassu creates new profile directories with owner-only permissions. It also
removes some variables that could override the selected login, such as
`ANTHROPIC_API_KEY` and `CLAUDE_CODE_OAUTH_TOKEN` for Claude, `OPENAI_API_KEY`
for Codex, and `GH_TOKEN` and `GITHUB_TOKEN` for Copilot and OpenCode.

For Antigravity, tayassu sets `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1` to ask the
CLI to store its token in a file inside the profile
([limits](#what-is-not-separated)).

## What isolation does not do

**A profile is not a sandbox.** It keeps accounts apart for normal use. It does
not protect against code running as your Linux user: such code, including an
agent and the commands it runs, has your user's access to your files and to every
profile.

**It does not separate every login.** See
[what is not separated](#what-is-not-separated).

## What is shared

**Unreleased:** the rules in this section apply to accounts created by `add` or
`import`, which are stored with `sharing = "allowlist"`. A new account made with
`add` starts logged out and needs its own login, with the exceptions listed under
[what is not separated](#what-is-not-separated). `import` is different: it adopts
your existing login on purpose and copies the files it lists in `--dry-run`
whole, including settings files that can hold tokens. For accounts without the setting, see
[older accounts](#older-accounts).

tayassu brings only the entries below from your real home into the profile. For
`agy`, `opencode` and `custom`, everything else in your home is absent from the
profile's `HOME`. `claude`, `codex` and `copilot` still run with your real
`HOME`, so they and their tools can read other files in it.

| Provider | Shared with a new account |
| --- | --- |
| `claude` | Skills, commands, agents, plugins, rules, output styles, workflows and `CLAUDE.md`. From `settings.json`, only `mcpServers`, `hooks`, `permissions` and `enabledPlugins`. From `~/.claude.json`, only `mcpServers`. |
| `codex` | Skills, `AGENTS.md` and `instructions.md`. From `config.toml`, copied once: settings such as the model, approvals, sandbox, trusted projects and MCP servers. Model providers and login settings are left out. If the file cannot be parsed, it is not copied. |
| `copilot` | Skills, instructions, `copilot-instructions.md` and agents. From `mcp-config.json`, only `mcpServers`. |
| `agy` | The tooling list below, `~/.local/bin`, `~/.agents`, and under `~/.gemini`: `GEMINI.md`, `skills`, `antigravity-cli/skills` and `config/{mcp_config.json,hooks.json,plugins,skills}`. From the `settings.json` files, only MCP keys. |
| `opencode` | The tooling list below, `~/.opencode/bin`, `~/.agents`, `~/.claude/skills`, and under `~/.config/opencode`: `AGENTS.md`, `skills`, `plugins`, `commands`, `agent` and `agents`. From `opencode.json`, only `mcp`, `plugin` and `instructions`. |
| `custom` | The tooling list below. |

The tooling list is `~/.gitconfig`, `~/.ssh`, `~/.config/gh`, `~/.cargo` and
`~/.rustup`. For `agy`, `opencode` and `custom`, you can add paths with
`add --share <PATH>` or [`shared_home_links`](configuration.md#account-keys). For
`agy` and `opencode`, a path that would expose a known login location is
rejected. For `custom`, tayassu cannot tell which paths hold a login.

- **Linked entries are your real files.** Writing or deleting through a link
  changes them, and every account that links an entry sees the change.
- **MCP configuration can contain tokens**, for example in headers, environment
  values or OAuth client secrets. Sharing it shares whatever it contains. The
  same is true of hooks, plugins and other settings you put secrets in.
- **Tooling carries its own logins.** An agent can use your SSH keys, your
  Cargo registry token and, except for `copilot`, your `gh` configuration.
- **GitHub token for `agy`:** if neither `GH_TOKEN` nor `GITHUB_TOKEN` is set and
  `gh` is signed in, tayassu passes your `gh` token to interactive `agy`
  processes (`run` and `login`) as `GH_TOKEN`. The agent can use it.

For new accounts, tayassu also keeps other login sources out:

- `claude` gets its own `ANTHROPIC_CONFIG_DIR`, so that it does not use the
  Anthropic profiles in `~/.config/anthropic`. Profile, federation and
  cloud-provider variables are removed.
- `copilot` gets its own empty `GH_CONFIG_DIR`, because Copilot falls back to the
  `gh` login. `gh` commands run by that agent therefore do not see your `gh`
  configuration.
- `codex` also drops `CODEX_ACCESS_TOKEN`; `agy` and `opencode` drop variables
  that point at cloud credentials, and `opencode` those that point at another
  configuration or database.

Other environment variables reach the agent unchanged.

## What is not separated

The system keyring (Secret Service) is reachable from every profile, and tayassu
does not block it. Check which identity a new account actually uses.

| Provider | Limit |
| --- | --- |
| `copilot` | `gh` falls back to its keyring entry even with an empty configuration, so a new account can start signed in with your `gh` login. A Copilot login in the keyring may be reachable too. |
| `agy` | Antigravity uses the keyring by default. Separate logins depend on `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1`, which tayassu sets. We found no official documentation for that variable. |
| `opencode` | tayassu cannot stop the CLI or its plugins from using the keyring, or from using a provider's API key variable that tayassu does not remove. |
| `custom` | tayassu does not know where the tool keeps its login. A login in the keyring, at a fixed path outside `HOME`, in an environment variable, or under a shared or declared path is not separated. |

## Older accounts

An account without `sharing = "allowlist"` in `config.toml` keeps the behaviour
it had when it was created, so that an update does not log it out. `doctor` warns
about each one. For such an account:

- `claude`, `codex` and `copilot` get none of the extra measures above; `codex`
  copies your whole `config.toml` when the profile has none;
- for `agy`, `opencode` and `custom`, while `mirror_home` is `true`, tayassu
  links the rest of your real home into the profile. It leaves out the
  directories where the supported providers keep credentials and state, tayassu's
  own data and configuration, `~/.cache` and `~/.local/state`. **A login that a
  custom CLI keeps elsewhere in your home is shared**, and logging in through the
  profile can overwrite your real one;
- if the profile has its own entry where such a link belongs, it is renamed with
  a `.tayassu-backup` suffix. This can replace the profile's login with the one
  from your home.

To move to the new behaviour, close its agents and create the account again:

```bash
tayassu rm claude-work --purge        # deletes the profile and its login
tayassu add claude claude-work        # asks for a new login
```

`--purge` also deletes backups in the profile; copy anything you need first.
Deleting the profile does not change files in your real home. A login that was
written through a link stays there.

## Commands that delete data

| Command | What is deleted | Confirmation | Checks running sessions |
| --- | --- | --- | --- |
| `tayassu rm <id> --purge` | That account's profile directory. | No | **Unreleased:** `run` sessions only. 0.6.1: no. |
| `tayassu add <provider> <id>` | Login files left in a profile with the same provider and id. | No | No |
| `tayassu import --move-auth` | Certain files in your real home. | No | No |
| `tayassu uninstall --purge` | `~/.config/tayassu`, `~/.local/state/tayassu` and `~/.local/share/tayassu`, including every profile and credential. | Yes, unless `--yes` | **Unreleased:** `run` sessions only. 0.6.1: no. |

`import` and `uninstall` have `--dry-run`; use it first. Close all agents before
removing accounts or purging.

### `import --move-auth`

> **Warning:** this removes files that your provider CLI uses outside tayassu.
> Afterwards, running the CLI directly will usually ask you to log in again.

| Provider | Host files removed after a verified copy |
| --- | --- |
| `claude` | `~/.claude/.credentials.json` and `~/.claude.json`. The second file holds more than login data, such as MCP server settings. |
| `codex` | `~/.codex/auth.json` |
| `copilot` | `~/.copilot/config.json` and `~/.copilot/hosts.json` |
| `opencode` | `~/.local/share/opencode/auth.json` |

Each copy is compared with its source before that provider's originals are
deleted. An error during removal can leave only some of them removed. Binaries and
updater directories are never removed. Without `--move-auth`, `import` only
copies.

## Network access

Probes run the provider CLIs, which contact their services. For OpenCode Go and
OpenRouter connections, tayassu itself sends the connection's API key to that
service's usage endpoint. `update`, `providers update` and the update notice also
use the network.

## Reporting problems

Never put tokens, credential files, sign-in URLs or unredacted profile files in
an issue.
