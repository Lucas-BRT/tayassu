# Getting started

This tutorial installs toly, brings your existing logins into isolated
profiles and starts an agent through it. It uses Claude Code as the example;
replace `claude` with another provider if you use a different one.

## Requirements

- Linux on x86_64 or ARM64.
- At least one provider CLI already installed: `agy` (Antigravity), `claude`
  (Claude Code), `codex`, `copilot` (GitHub Copilot) or `opencode`.
- For the install script: `bash`, `curl`, `tar` and `sha256sum`.
- Optional: a `systemd` user session for background probing, and `notify-send`
  for desktop notifications.

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/Lucas-BRT/toly/main/install.sh | bash
```

The script:

- downloads the release archive for your architecture, verifies its SHA-256
  checksum and installs the binary into `~/.local/bin`;
- if the archive cannot be downloaded, builds that tag from source with `cargo`
  using the same release channel (`stable` or `preview`);
- checks whether the install directory is in `PATH` (and whether another `toly`
  binary shadows it) and prints shell-specific instructions if needed;
- sets up shell tab completion;
- does **not** wrap your provider commands. That is
  [opt-in](advanced.md#shell-integration).

Restart your shell to load completion. If you re-run the script when the
requested stable version is already installed, it skips re-downloading, prints
`PATH` guidance if needed, and retries `toly setup completion` without enabling
provider wrappers.

To choose another channel, version or directory, set one of these variables on
the `bash` side of the pipe:

| Variable | Meaning |
| --- | --- |
| `TOLY_CHANNEL` | Release channel: `stable` (default) or `preview` (rolling builds from `develop`; `dev` is accepted as an alias). |
| `TOLY_VERSION` | Release tag to install, for example `vX.Y.Z` or `preview`. Takes precedence over `TOLY_CHANNEL`. |
| `TOLY_INSTALL_DIR` | Destination directory. Default `$HOME/.local/bin`. |

```bash
curl -fsSL https://raw.githubusercontent.com/Lucas-BRT/toly/main/install.sh |
  TOLY_VERSION=vX.Y.Z bash

curl -fsSL https://raw.githubusercontent.com/Lucas-BRT/toly/main/install.sh |
  TOLY_CHANNEL=preview bash
```

### Build from source

You need `cargo`; with `rustup`, the toolchain pinned in `rust-toolchain.toml` is
selected automatically.

```bash
git clone https://github.com/Lucas-BRT/toly.git
cd toly
just install
```

`just install` builds the branch you have checked out, installs it with Cargo into
`~/.cargo/bin` (or `CARGO_INSTALL_ROOT`) and sets up shell completion. It needs
[`just`](https://github.com/casey/just); without it, run
`cargo install --locked --path apps/toly` and then `toly setup completion`.
`toly update` will not replace a binary installed by Cargo.

Run `just` alone to list every recipe. The ones for an installation are:

| Recipe | What it does |
| --- | --- |
| `just install` | Build and install, also over an earlier installation. |
| `just update` | Pull the current branch, fast-forward only, and install it. |
| `just uninstall-preview` | List what uninstalling would remove. |
| `just uninstall` | Remove the binary, shell hooks, timer and Cargo's record, after a confirmation. Accounts and logins are kept. |
| `just purge` | The same, and delete configuration, state, profiles and their logins, after a confirmation. |
| `just shell-wrappers` | Turn on the [shell wrappers](advanced.md#shell-integration). |
| `just probe-timer` | Install the systemd timer that probes in the background. |

## Coming from tayassu

Toly is the new name of tayassu. `tayassu update` cannot upgrade
to it: it stops because the release has no file under the old name, and changes
nothing. Install `toly` as described above. Then close every tayassu session and
run this from a normal shell, **outside any account session**:

```bash
toly migrate --dry-run   # preview: changes nothing
toly migrate
```

- The `tayassu` configuration, state and data directories are **moved** to
  `toly`, and a link stays at each old path. Nothing is copied, so there is still
  one copy of each login, and paths that the provider CLIs saved keep working.
- It changes nothing while a session started by `tayassu run` is open, when a
  `toly` directory already has content, or when it is run from inside a profile.
  It cannot see CLIs started in a profile without `run`: close those too.
- The probe timer is replaced, keeping the interval, and the new one is enabled
  if the old one was. Shell hooks are renamed in place.
- Until you migrate, every other `toly` command stops and says so.
- Variables are now `TOLY_*`. Update any that you set yourself.
- Project files are not moved, because toly cannot know where your projects are.
  A `.tayassu.toml` is still read in a directory that has no `.toly.toml`, so
  rename each one when you can. When toly changes such a project, it writes a
  `.toly.toml` with the old content and your change, and leaves the old file.
- Delete the old `tayassu` binary afterwards. Running it against the migrated
  data can drop settings that it does not know.

## Bring in your existing logins

Preview first. This lists the CLIs found and the files that would be copied, and
changes nothing:

```bash
toly import --dry-run
```

Then import:

```bash
toly import
```

Each CLI found becomes an account named `<provider>-host`, so Claude Code becomes
`claude-host`. Your original files stay where they are.

If you removed such an account without `--purge`, its login is
still in the profile, and importing again would write over it. `import` then skips
that CLI and says so. Pass `--replace-login` to write over the saved login. In the
dashboard, such a CLI starts unmarked and says what marking it does. Version
0.6.1 and earlier write over it without asking. `--refresh`, which copies the
logins of accounts that are still registered again, is not affected.

Importing is how you reuse a login on purpose. An account created with
[`add`](everyday-use.md#add-an-account) asks for its own login instead.

Some accounts need a fresh login inside their new profile. When `import` prints
`next: run ...`, run that command, for example:

```bash
toly login claude-host
```

Antigravity accounts always need this step.

## Check your accounts

```bash
toly probe
toly ls
```

`probe` asks each provider for its current state and saves it. `ls` shows the
saved state and works offline. See
[reading the account table](everyday-use.md#read-the-account-table).

## Run an agent

First see which account would be used, without starting anything:

```bash
toly run claude --dry-run
```

Then start the agent. Everything after `--` goes to the provider CLI:

```bash
toly run claude -- --help
toly run claude
```

The agent runs in your current directory with the selected account's profile.

## Next steps

- [Add a second account](everyday-use.md#connect-two-accounts-from-the-same-provider)
  from the same provider.
- [Turn on background probing](advanced.md#background-probing).
- Read the [safety notes](safety.md), especially before removing anything.
