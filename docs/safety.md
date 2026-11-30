# Safety

Use tayassu only with accounts that you are entitled to use, within each
provider's terms.

## What is isolated

Each account has its own profile directory, so logging in to one account does not
replace another.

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

For Antigravity, tayassu asks the CLI to store its token in a file inside the
profile (`AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1`) instead of the desktop keyring.

## What isolation does not do

**A profile is not a sandbox.** It keeps accounts apart for normal use. It does
not protect against code running as your Linux user: such code, including an
agent and the commands it runs, has your user's access to your files and to every
profile.

## What is shared

- **Your home directory (`agy`, `opencode`, `custom`):** by default, tayassu
  links the rest of your real home into the profile, so tools find your files. It
  leaves out the directories where supported providers keep their credentials and
  state, tayassu's own data and configuration, `~/.cache` and `~/.local/state`.
  Writing or deleting through a link changes **your real files**.
  `mirror_home = false` turns this off for an account; a shorter list of built-in
  links remains, including `.gitconfig`, `.ssh`, `.config/gh`, `.cargo`,
  `.rustup` and some provider tool and skill directories.
- **Agent settings:** items such as skills, instruction files, plugins and MCP
  server definitions are linked or merged from your normal provider
  configuration. For Claude this includes hooks and permission rules. A change to
  a linked item is seen by every account that links it.
- **GitHub token for `agy`:** if neither `GH_TOKEN` nor `GITHUB_TOKEN` is set and
  `gh` is signed in, tayassu passes your `gh` token to interactive `agy`
  processes (`run` and `login`) as `GH_TOKEN`. The agent can use it.

## Commands that delete data

| Command | What is deleted | Confirmation | Checks running sessions |
| --- | --- | --- | --- |
| `tayassu rm <id> --purge` | That account's profile directory. | No | **Unreleased:** `run` sessions only. 0.6.1: no. |
| `tayassu add <provider> <id>` | Login files left in a profile with the same provider and id. | No | No |
| `tayassu import --move-auth` | Certain files in your real home. | No | No |
| `tayassu uninstall --purge` | `~/.config/tayassu`, `~/.local/state/tayassu` and `~/.local/share/tayassu`, including every profile and credential. | Yes, unless `--yes` | **No** |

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
